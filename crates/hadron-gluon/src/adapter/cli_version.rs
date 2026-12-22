use hadron_lattice::{CliLatestSource, CliSpec, CliUpdateCommand};
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;
use std::fmt;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

const VERSION_PROBE_TIMEOUT: Duration = Duration::from_secs(8);
const LATEST_HTTP_TIMEOUT: Duration = Duration::from_secs(6);
const CLI_UPDATE_TIMEOUT: Duration = Duration::from_secs(120);
const MAX_LATEST_BODY_BYTES: usize = 1024 * 1024;
const CLI_VERSION_USER_AGENT: &str = concat!("hadron-gluon/", env!("CARGO_PKG_VERSION"));

/// Parsed semantic version (`MAJOR.MINOR.PATCH[-PRERELEASE]`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SemVer {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prerelease: Option<String>,
}

impl fmt::Display for SemVer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.prerelease {
            Some(pre) => write!(f, "{}.{}.{}-{pre}", self.major, self.minor, self.patch),
            None => write!(f, "{}.{}.{}", self.major, self.minor, self.patch),
        }
    }
}

impl Ord for SemVer {
    fn cmp(&self, other: &Self) -> Ordering {
        compare_semver(self, other)
    }
}

impl PartialOrd for SemVer {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// Compare two [`SemVer`] values according to SemVer 2.0.0 precedence rules.
pub fn compare_semver(a: &SemVer, b: &SemVer) -> Ordering {
    let core = (a.major, a.minor, a.patch).cmp(&(b.major, b.minor, b.patch));
    if core != Ordering::Equal {
        return core;
    }
    match (&a.prerelease, &b.prerelease) {
        (None, None) => Ordering::Equal,
        (None, Some(_)) => Ordering::Greater,
        (Some(_), None) => Ordering::Less,
        (Some(pa), Some(pb)) => compare_prerelease(pa, pb),
    }
}

fn compare_prerelease(a: &str, b: &str) -> Ordering {
    let mut ia = a.split('.');
    let mut ib = b.split('.');
    loop {
        match (ia.next(), ib.next()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(sa), Some(sb)) => {
                let ord = compare_prerelease_ident(sa, sb);
                if ord != Ordering::Equal {
                    return ord;
                }
            }
        }
    }
}

fn compare_prerelease_ident(a: &str, b: &str) -> Ordering {
    let a_num = !a.is_empty() && a.bytes().all(|c| c.is_ascii_digit());
    let b_num = !b.is_empty() && b.bytes().all(|c| c.is_ascii_digit());
    match (a_num, b_num) {
        (true, true) => {
            let ta = a.trim_start_matches('0');
            let tb = b.trim_start_matches('0');
            ta.len().cmp(&tb.len()).then_with(|| ta.cmp(tb))
        }
        // SemVer 2.0.0 §11.4.3: numeric identifiers always have lower precedence than non-numeric.
        (true, false) => Ordering::Less,
        (false, true) => Ordering::Greater,
        (false, false) => a.cmp(b),
    }
}

/// Freshness status of a CLI binary relative to its upstream source.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CliVersionStatus {
    UpToDate,
    UpdateAvailable,
    InstalledOnly,
    NotFound,
}

/// Result of probing a CLI quark's installed version and optional upstream latest version.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CliVersionReport {
    pub program: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub installed: Option<SemVer>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub installed_raw: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest: Option<SemVer>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest_raw: Option<String>,
    pub status: CliVersionStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub update_command_display: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Result of running a user-triggered CLI update command followed by re-probing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CliUpdateResult {
    pub ok: bool,
    pub summary: String,
    pub report_after: CliVersionReport,
}

/// Classify version freshness from parsed installed and latest [`SemVer`] values.
pub fn classify_version_status(
    installed: Option<&SemVer>,
    latest: Option<&SemVer>,
) -> CliVersionStatus {
    let Some(cur) = installed else {
        return CliVersionStatus::NotFound;
    };
    let Some(upstream) = latest else {
        return CliVersionStatus::InstalledOnly;
    };
    if compare_semver(upstream, cur) == Ordering::Greater {
        CliVersionStatus::UpdateAvailable
    } else {
        CliVersionStatus::UpToDate
    }
}

fn strip_ansi_sequences(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == 0x1B {
            i += 1;
            if i < bytes.len() && bytes[i] == b'[' {
                i += 1;
                while i < bytes.len() && !(0x40..=0x7E).contains(&bytes[i]) {
                    i += 1;
                }
                if i < bytes.len() {
                    i += 1;
                }
                continue;
            }
            if i < bytes.len() && bytes[i] == b']' {
                i += 1;
                while i < bytes.len() {
                    if bytes[i] == 0x07 {
                        i += 1;
                        break;
                    }
                    if bytes[i] == 0x1B && i + 1 < bytes.len() && bytes[i + 1] == b'\\' {
                        i += 2;
                        break;
                    }
                    i += 1;
                }
                continue;
            }
            continue;
        }
        let Some(ch) = input[i..].chars().next() else {
            break;
        };
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn is_valid_semver_prefix_char(b: u8) -> bool {
    b.is_ascii_whitespace() || matches!(b, b'/' | b'=' | b':' | b'(' | b'[' | b'"' | b'\'')
}

fn is_valid_semver_suffix_char(b: u8) -> bool {
    b.is_ascii_whitespace() || matches!(b, b')' | b']' | b',' | b';' | b'"' | b'\'')
}

fn parse_u64_digits(slice: &[u8]) -> Option<u64> {
    if slice.is_empty() || slice.len() > 16 || !slice.iter().all(|b| b.is_ascii_digit()) {
        return None;
    }
    std::str::from_utf8(slice).ok()?.parse::<u64>().ok()
}

fn try_extract_semver_at(bytes: &[u8], start: usize) -> Option<SemVer> {
    let mut idx = start;
    if idx > 0 {
        let prev = bytes[idx - 1];
        if !is_valid_semver_prefix_char(prev) {
            return None;
        }
    }
    if idx < bytes.len() && matches!(bytes[idx], b'v' | b'V') {
        idx += 1;
    }

    let major_start = idx;
    while idx < bytes.len() && bytes[idx].is_ascii_digit() {
        idx += 1;
    }
    let major = parse_u64_digits(&bytes[major_start..idx])?;
    if idx >= bytes.len() || bytes[idx] != b'.' {
        return None;
    }
    idx += 1;

    let minor_start = idx;
    while idx < bytes.len() && bytes[idx].is_ascii_digit() {
        idx += 1;
    }
    let minor = parse_u64_digits(&bytes[minor_start..idx])?;
    if idx >= bytes.len() || bytes[idx] != b'.' {
        return None;
    }
    idx += 1;

    let patch_start = idx;
    while idx < bytes.len() && bytes[idx].is_ascii_digit() {
        idx += 1;
    }
    let patch = parse_u64_digits(&bytes[patch_start..idx])?;

    // Reject 4-part dotted tokens such as IPv4 addresses (`127.0.0.1`).
    if idx < bytes.len() && bytes[idx] == b'.' {
        return None;
    }

    let mut prerelease = None;
    if idx < bytes.len() && bytes[idx] == b'-' {
        let pre_start = idx + 1;
        let mut pre_end = pre_start;
        while pre_end < bytes.len()
            && (bytes[pre_end].is_ascii_alphanumeric()
                || bytes[pre_end] == b'.'
                || bytes[pre_end] == b'-')
        {
            pre_end += 1;
        }
        let raw_pre = std::str::from_utf8(&bytes[pre_start..pre_end]).ok()?;
        let trimmed_pre = raw_pre.trim_end_matches(['.', '-']);
        if trimmed_pre.is_empty() || trimmed_pre.split('.').any(|seg| seg.is_empty()) {
            return None;
        }
        prerelease = Some(trimmed_pre.to_string());
        idx = pre_start + trimmed_pre.len();
    }

    if idx < bytes.len() && bytes[idx] == b'+' {
        let build_start = idx + 1;
        let mut build_end = build_start;
        while build_end < bytes.len()
            && (bytes[build_end].is_ascii_alphanumeric()
                || bytes[build_end] == b'.'
                || bytes[build_end] == b'-')
        {
            build_end += 1;
        }
        if build_end == build_start {
            return None;
        }
        idx = build_end;
    }

    if idx < bytes.len() && !is_valid_semver_suffix_char(bytes[idx]) {
        return None;
    }

    Some(SemVer {
        major,
        minor,
        patch,
        prerelease,
    })
}

/// Extract the first [`SemVer`] from a CLI `--version` output string (stripping
/// WSL noise and ANSI color escapes).
pub fn parse_semver_from_output(raw: &str) -> Option<SemVer> {
    let no_wsl = hadron_lattice::wsl::strip_wsl_noise(raw);
    let clean = strip_ansi_sequences(&no_wsl);
    let bytes = clean.as_bytes();
    for i in 0..bytes.len() {
        if bytes[i].is_ascii_digit() || matches!(bytes[i], b'v' | b'V') {
            if let Some(sv) = try_extract_semver_at(bytes, i) {
                return Some(sv);
            }
        }
    }
    None
}

fn validate_slug_segment(seg: &str, allow_dot_and_underscore: bool) -> bool {
    if seg.is_empty() || seg == "." || seg == ".." || seg.contains("..") {
        return false;
    }
    seg.bytes().all(|b| {
        b.is_ascii_alphanumeric()
            || b == b'-'
            || (allow_dot_and_underscore && (b == b'.' || b == b'_'))
    })
}

/// Validate an npm package name (`pkg` or `@scope/pkg`) and build its `latest` registry URL.
pub fn build_npm_latest_url(package: &str) -> Result<String, String> {
    if package.is_empty() || package.len() > 214 {
        return Err("invalid npm package name length".to_string());
    }
    if package.bytes().any(|b| b <= 0x20 || b == 0x7F)
        || package.contains(['?', '#', '\\'])
        || package.contains("..")
    {
        return Err("npm package name contains disallowed characters".to_string());
    }
    if let Some(rest) = package.strip_prefix('@') {
        let mut parts = rest.split('/');
        let scope = parts.next().unwrap_or("");
        let name = parts.next().unwrap_or("");
        if parts.next().is_some()
            || !validate_slug_segment(scope, true)
            || !validate_slug_segment(name, true)
        {
            return Err(format!("invalid scoped npm package name '{package}'"));
        }
        Ok(format!("https://registry.npmjs.org/@{scope}/{name}/latest"))
    } else {
        if package.contains('/') || !validate_slug_segment(package, true) {
            return Err(format!("invalid npm package name '{package}'"));
        }
        Ok(format!("https://registry.npmjs.org/{package}/latest"))
    }
}

/// Validate a GitHub `owner/repo` slug and build its latest-release API URL.
pub fn build_github_latest_url(repo: &str) -> Result<String, String> {
    if repo.is_empty()
        || repo.len() > 200
        || repo.bytes().any(|b| b <= 0x20 || b == 0x7F)
        || repo.contains(['?', '#', '\\'])
        || repo.contains("..")
    {
        return Err("GitHub repository slug contains disallowed characters".to_string());
    }
    let mut parts = repo.split('/');
    let owner = parts.next().unwrap_or("");
    let name = parts.next().unwrap_or("");
    if parts.next().is_some()
        || !validate_slug_segment(owner, true)
        || !validate_slug_segment(name, true)
    {
        return Err(format!("invalid GitHub repository slug '{repo}'"));
    }
    Ok(format!("https://api.github.com/repos/{owner}/{name}/releases/latest"))
}

pub fn build_latest_url(source: &CliLatestSource) -> Result<String, String> {
    match source {
        CliLatestSource::Npm { package } => build_npm_latest_url(package),
        CliLatestSource::GitHubRelease { repo } => build_github_latest_url(repo),
    }
}

#[derive(Deserialize)]
struct NpmLatestResponse {
    version: String,
}

#[derive(Deserialize)]
struct GitHubReleaseResponse {
    tag_name: String,
    #[serde(default)]
    name: Option<String>,
}

/// Parse an npm `/latest` JSON payload into `(SemVer, raw_version)`.
pub fn parse_npm_latest_json(body: &str) -> Result<(SemVer, String), String> {
    let parsed: NpmLatestResponse =
        serde_json::from_str(body).map_err(|e| format!("invalid npm JSON: {e}"))?;
    let ver = parse_semver_from_output(&parsed.version)
        .ok_or_else(|| format!("unparseable npm version '{}'", parsed.version))?;
    Ok((ver, parsed.version))
}

/// Parse a GitHub `/releases/latest` JSON payload into `(SemVer, raw_tag)`.
pub fn parse_github_latest_json(body: &str) -> Result<(SemVer, String), String> {
    let parsed: GitHubReleaseResponse =
        serde_json::from_str(body).map_err(|e| format!("invalid GitHub release JSON: {e}"))?;
    if let Some(ver) = parse_semver_from_output(&parsed.tag_name) {
        return Ok((ver, parsed.tag_name));
    }
    if let Some(name) = &parsed.name {
        if let Some(ver) = parse_semver_from_output(name) {
            return Ok((ver, parsed.tag_name));
        }
    }
    Err(format!(
        "unparseable GitHub release tag '{}'",
        parsed.tag_name
    ))
}

fn fetch_latest_from_source(source: &CliLatestSource) -> Result<(SemVer, String), String> {
    let url = build_latest_url(source)?;
    let client = reqwest::blocking::Client::builder()
        .timeout(LATEST_HTTP_TIMEOUT)
        .user_agent(CLI_VERSION_USER_AGENT)
        .build()
        .map_err(|e| format!("failed to build HTTP client: {e}"))?;
    let accept = match source {
        CliLatestSource::Npm { .. } => "application/json",
        CliLatestSource::GitHubRelease { .. } => "application/vnd.github+json",
    };
    let resp = client
        .get(&url)
        .header(reqwest::header::ACCEPT, accept)
        .send()
        .map_err(|e| format!("request failed: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("HTTP {}", resp.status()));
    }
    if let Some(len) = resp.content_length() {
        if len > MAX_LATEST_BODY_BYTES as u64 {
            return Err(format!("response content-length {len} exceeds 1 MiB cap"));
        }
    }
    let mut buf = Vec::new();
    resp.take((MAX_LATEST_BODY_BYTES + 1) as u64)
        .read_to_end(&mut buf)
        .map_err(|e| format!("failed reading response body: {e}"))?;
    if buf.len() > MAX_LATEST_BODY_BYTES {
        return Err("response exceeded 1 MiB cap".to_string());
    }
    let body =
        std::str::from_utf8(&buf).map_err(|_| "response was not valid UTF-8".to_string())?;
    match source {
        CliLatestSource::Npm { .. } => parse_npm_latest_json(body),
        CliLatestSource::GitHubRelease { .. } => parse_github_latest_json(body),
    }
}

fn validate_exec_program(program: &str) -> Result<(), String> {
    if program.trim().is_empty() {
        return Err("program name is empty".to_string());
    }
    if program.contains(['\0', '\r', '\n']) {
        return Err("program name contains control characters".to_string());
    }
    Ok(())
}

/// Build an optional `/usr/bin/env PATH=...` wrapper prefix when an in-WSL resolved
/// binary lives under a non-system user toolchain directory (e.g. `.nvm`, `.volta`),
/// ensuring `#!/usr/bin/env node` resolves without invoking `sh -c`.
#[cfg(any(windows, test))]
fn wsl_env_path_override(resolved_prog: &str, linux_cwd: &Path) -> Option<String> {
    let parent = Path::new(resolved_prog).parent()?;
    let parent_str = parent.to_string_lossy().replace('\\', "/");
    if parent_str.starts_with("/usr/") || parent_str == "/bin" || parent_str == "/sbin" {
        return None;
    }
    let home = hadron_lattice::wsl::infer_linux_home_from_path(linux_cwd)
        .or_else(|| hadron_lattice::wsl::infer_linux_home_from_path(Path::new(resolved_prog)))?;
    let base_path = hadron_lattice::wsl::wsl_path_env_for_home(&home);
    if base_path.split(':').any(|p| p == parent_str) {
        Some(base_path)
    } else {
        Some(format!("{parent_str}:{base_path}"))
    }
}

fn build_host_command(program: &str, args: &[String], work_dir: &Path) -> Command {
    let mut cmd = Command::new(program);
    cmd.args(args);
    cmd.stdin(Stdio::null());
    let safe_cwd = if hadron_lattice::wsl::is_wsl_unc_path(work_dir) {
        std::env::temp_dir()
    } else {
        let stripped = PathBuf::from(hadron_lattice::sys::paths::strip_unc_prefix(
            &work_dir.to_string_lossy(),
        ));
        if stripped.is_dir() {
            stripped
        } else {
            std::env::temp_dir()
        }
    };
    cmd.current_dir(safe_cwd);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    cmd
}

#[cfg(windows)]
fn build_wsl_exec_command(
    distro: &str,
    linux_cwd: &Path,
    program: &str,
    args: &[String],
) -> Command {
    let resolved = hadron_lattice::wsl::resolve_wsl_program_path(distro, program)
        .unwrap_or_else(|| program.to_string());
    let (exec_prog, exec_args) =
        if let Some(path_override) = wsl_env_path_override(&resolved, linux_cwd) {
            let mut full = Vec::with_capacity(args.len() + 2);
            full.push(format!("PATH={path_override}"));
            full.push(resolved);
            full.extend(args.iter().cloned());
            ("/usr/bin/env".to_string(), full)
        } else {
            (resolved, args.to_vec())
        };
    let (wsl_prog, wsl_args) =
        hadron_lattice::wsl::wrap_wsl_command(distro, linux_cwd, &exec_prog, &exec_args);
    let mut cmd = Command::new(wsl_prog);
    cmd.args(&wsl_args);
    cmd.stdin(Stdio::null());
    cmd.current_dir(std::env::temp_dir());
    use std::os::windows::process::CommandExt;
    cmd.creation_flags(0x0800_0000);
    cmd
}

fn run_cli_tool_bounded(
    wsl_target_program: &str,
    program: &str,
    args: &[String],
    work_dir: &Path,
    timeout: Duration,
    label: &str,
) -> std::io::Result<hadron_lattice::sys::process::BoundedOutput> {
    if let Err(msg) = validate_exec_program(program) {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, msg));
    }
    #[cfg(windows)]
    {
        if let Some((distro, linux_cwd)) = hadron_lattice::wsl::parse_wsl_unc_path(work_dir) {
            if hadron_lattice::wsl::should_run_in_wsl(&distro, wsl_target_program) {
                let cmd = build_wsl_exec_command(&distro, &linux_cwd, program, args);
                return hadron_lattice::sys::process::run_bounded(cmd, timeout, label);
            }
        }
        let cmd = build_host_command(program, args, work_dir);
        match hadron_lattice::sys::process::run_bounded(cmd, timeout, label) {
            Err(e)
                if e.kind() == std::io::ErrorKind::NotFound
                    && !program.contains(['/', '\\', '.']) =>
            {
                let cmd_shim = format!("{program}.cmd");
                let retry = build_host_command(&cmd_shim, args, work_dir);
                hadron_lattice::sys::process::run_bounded(retry, timeout, label)
            }
            other => other,
        }
    }
    #[cfg(not(windows))]
    {
        let _ = wsl_target_program;
        let cmd = build_host_command(program, args, work_dir);
        hadron_lattice::sys::process::run_bounded(cmd, timeout, label)
    }
}

fn first_clean_line(raw: &str) -> Option<String> {
    let clean = strip_ansi_sequences(&hadron_lattice::wsl::strip_wsl_noise(raw));
    clean
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(|line| {
            const MAX_RAW_CHARS: usize = 200;
            if line.chars().count() > MAX_RAW_CHARS {
                let end = line
                    .char_indices()
                    .nth(MAX_RAW_CHARS)
                    .map(|(idx, _)| idx)
                    .unwrap_or(line.len());
                format!("{}...", &line[..end])
            } else {
                line.to_string()
            }
        })
}

pub const MAX_CONCURRENT_VERSION_PROBES: usize = 6;

/// Resolve the effective [`CliSpec`] for a `Transport::Cli` seat, matching
/// `QuarkKind::from_seat` resolution (`seat.cli` -> `CliSpec::preset` ->
/// `seat.command` generic spec). Returns `None` for non-CLI seats or seats with
/// no executable configured.
pub fn effective_cli_spec_for_seat(seat: &hadron_lattice::Seat) -> Option<CliSpec> {
    if seat.transport != hadron_lattice::Transport::Cli {
        return None;
    }
    let spec = seat.cli.clone().or_else(|| {
        CliSpec::preset(&seat.vendor).or_else(|| {
            seat.command
                .as_ref()
                .map(|cmd| CliSpec::generic(cmd.program.clone(), cmd.args.clone()))
        })
    })?;
    (!spec.program.trim().is_empty()).then_some(spec)
}

/// Probe a CLI quark's installed version (host or WSL, bounded to 8s) and check
/// its upstream [`CliLatestSource`] (bounded to 6s / 1 MiB) if configured.
pub fn probe_cli_version(spec: &CliSpec, work_dir: &Path) -> CliVersionReport {
    probe_cli_version_with_timeout(spec, work_dir, VERSION_PROBE_TIMEOUT)
}

/// Probe multiple CLI specs concurrently using a bounded worker pool
/// (at most [`MAX_CONCURRENT_VERSION_PROBES`] worker threads), preserving each
/// seat's bounded timeout and deterministic input order.
pub fn probe_cli_versions_concurrent(
    specs: &[CliSpec],
    work_dir: &Path,
) -> Vec<CliVersionReport> {
    probe_cli_versions_concurrent_with_timeout(
        specs,
        work_dir,
        VERSION_PROBE_TIMEOUT,
        MAX_CONCURRENT_VERSION_PROBES,
    )
}

fn probe_cli_versions_concurrent_with_timeout(
    specs: &[CliSpec],
    work_dir: &Path,
    timeout: Duration,
    max_workers: usize,
) -> Vec<CliVersionReport> {
    probe_cli_versions_concurrent_with(specs, max_workers, |spec| {
        probe_cli_version_with_timeout(spec, work_dir, timeout)
    })
}

fn probe_cli_versions_concurrent_with<F>(
    specs: &[CliSpec],
    max_workers: usize,
    probe_one: F,
) -> Vec<CliVersionReport>
where
    F: Fn(&CliSpec) -> CliVersionReport + Sync,
{
    if specs.is_empty() {
        return Vec::new();
    }
    let worker_count = max_workers.clamp(1, MAX_CONCURRENT_VERSION_PROBES).min(specs.len());
    if worker_count <= 1 {
        return specs.iter().map(&probe_one).collect();
    }

    let next_idx = std::sync::atomic::AtomicUsize::new(0);
    let slots: std::sync::Mutex<Vec<Option<CliVersionReport>>> =
        std::sync::Mutex::new(vec![None; specs.len()]);

    std::thread::scope(|scope| {
        let mut handles = Vec::with_capacity(worker_count);
        for _ in 0..worker_count {
            handles.push(scope.spawn(|| loop {
                let idx = next_idx.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                if idx >= specs.len() {
                    break;
                }
                let report = probe_one(&specs[idx]);
                let mut guard = slots
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                if let Some(slot) = guard.get_mut(idx) {
                    *slot = Some(report);
                }
            }));
        }
        for handle in handles {
            let _ = handle.join();
        }
    });

    let slots = slots
        .into_inner()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    specs
        .iter()
        .zip(slots)
        .map(|(spec, slot)| {
            slot.unwrap_or_else(|| CliVersionReport {
                program: spec.program.clone(),
                installed: None,
                installed_raw: None,
                latest: None,
                latest_raw: None,
                status: CliVersionStatus::NotFound,
                update_command_display: spec.effective_update_command_display(),
                note: None,
                error: Some(format!("version probe worker panicked for '{}'", spec.program)),
            })
        })
        .collect()
}

fn probe_cli_version_with_timeout(
    spec: &CliSpec,
    work_dir: &Path,
    timeout: Duration,
) -> CliVersionReport {
    let version_args = spec.effective_version_args();
    let update_command_display = spec.effective_update_command_display();
    let label = format!("version probe {}", spec.program);

    let (installed, installed_raw, mut note, error) = match run_cli_tool_bounded(
        &spec.program,
        &spec.program,
        &version_args,
        work_dir,
        timeout,
        &label,
    ) {
        Err(e) => (
            None,
            None,
            None,
            Some(format!("failed to run '{}': {e}", spec.program)),
        ),
        Ok(out) if out.timed_out => (
            None,
            None,
            None,
            Some(format!(
                "version probe for '{}' timed out after {timeout:?}",
                spec.program
            )),
        ),
        Ok(out) => {
            let stdout = String::from_utf8_lossy(&out.stdout);
            let stderr = String::from_utf8_lossy(&out.stderr);
            let parsed_stdout = parse_semver_from_output(&stdout);
            let parsed = parsed_stdout.or_else(|| parse_semver_from_output(&stderr));
            let raw_line = first_clean_line(&stdout).or_else(|| first_clean_line(&stderr));

            if out.success() {
                let parse_note = if parsed.is_none() {
                    Some(format!(
                        "could not parse semantic version from '{}' output",
                        spec.program
                    ))
                } else {
                    None
                };
                (parsed, raw_line, parse_note, None)
            } else if parsed.is_some() {
                (parsed, raw_line, None, None)
            } else {
                let code_desc = out
                    .code
                    .map(|c| format!("exit code {c}"))
                    .unwrap_or_else(|| "signal".to_string());
                let detail = raw_line
                    .as_deref()
                    .map(|l| format!(" ({l})"))
                    .unwrap_or_default();
                (
                    None,
                    raw_line,
                    None,
                    Some(format!("'{}' exited with {code_desc}{detail}", spec.program)),
                )
            }
        }
    };

    let (latest, latest_raw) = if installed.is_some() {
        if let Some(source) = spec.effective_latest_source() {
            match fetch_latest_from_source(&source) {
                Ok((ver, raw)) => (Some(ver), Some(raw)),
                Err(err) => {
                    note = Some(format!("latest check unavailable: {err}"));
                    (None, None)
                }
            }
        } else {
            (None, None)
        }
    } else {
        (None, None)
    };

    let status = classify_version_status(installed.as_ref(), latest.as_ref());
    CliVersionReport {
        program: spec.program.clone(),
        installed,
        installed_raw,
        latest,
        latest_raw,
        status,
        update_command_display,
        note,
        error,
    }
}

/// Run the user-requested update command for `spec` (strictly bounded to 120s,
/// never executing shell strings via `sh -c`) and re-probe the installed version.
pub fn run_cli_update(spec: &CliSpec, work_dir: &Path) -> CliUpdateResult {
    run_cli_update_with_timeout(spec, work_dir, CLI_UPDATE_TIMEOUT)
}

fn run_cli_update_with_timeout(
    spec: &CliSpec,
    work_dir: &Path,
    timeout: Duration,
) -> CliUpdateResult {
    let Some(update_cmd) = spec.effective_update_cmd() else {
        let report_after = probe_cli_version(spec, work_dir);
        return CliUpdateResult {
            ok: false,
            summary: format!("No automatic update command configured for '{}'", spec.program),
            report_after,
        };
    };

    let display = update_cmd.display_for_program(&spec.program);
    let (prog, args) = match &update_cmd {
        CliUpdateCommand::SelfSubcommand { args } => (spec.program.as_str(), args.as_slice()),
        CliUpdateCommand::External { program, args } => (program.as_str(), args.as_slice()),
    };

    let (ok, summary) = match run_cli_tool_bounded(
        &spec.program,
        prog,
        args,
        work_dir,
        timeout,
        &format!("cli update {display}"),
    ) {
        Err(e) => (false, format!("Failed to run '{display}': {e}")),
        Ok(out) if out.timed_out => (
            false,
            format!("Update command '{display}' timed out after {timeout:?}"),
        ),
        Ok(out) if out.success() => {
            let detail = first_clean_line(&String::from_utf8_lossy(&out.stdout))
                .or_else(|| first_clean_line(&String::from_utf8_lossy(&out.stderr)))
                .map(|line| format!(" ({line})"))
                .unwrap_or_default();
            (true, format!("Update command '{display}' completed{detail}"))
        }
        Ok(out) => {
            let code_desc = out
                .code
                .map(|c| format!("exit code {c}"))
                .unwrap_or_else(|| "signal".to_string());
            let detail = first_clean_line(&String::from_utf8_lossy(&out.stderr))
                .or_else(|| first_clean_line(&String::from_utf8_lossy(&out.stdout)))
                .map(|line| format!(": {line}"))
                .unwrap_or_default();
            (false, format!("'{display}' failed with {code_desc}{detail}"))
        }
    };

    let report_after = probe_cli_version(spec, work_dir);
    CliUpdateResult {
        ok,
        summary,
        report_after,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sv(major: u64, minor: u64, patch: u64, pre: Option<&str>) -> SemVer {
        SemVer {
            major,
            minor,
            patch,
            prerelease: pre.map(str::to_string),
        }
    }

    #[test]
    fn parse_semver_handles_known_cli_outputs_and_noise() {
        assert_eq!(parse_semver_from_output("1.2.3\n"), Some(sv(1, 2, 3, None)));
        assert_eq!(
            parse_semver_from_output("Antigravity CLI v1.4.2 (commit abc123)"),
            Some(sv(1, 4, 2, None))
        );
        assert_eq!(
            parse_semver_from_output("2.1.45 (Claude Code)\n"),
            Some(sv(2, 1, 45, None))
        );
        assert_eq!(
            parse_semver_from_output("0.0.412\n"),
            Some(sv(0, 0, 412, None))
        );
        assert_eq!(
            parse_semver_from_output("codex-cli 0.34.0-alpha.2+build.9\n"),
            Some(sv(0, 34, 0, Some("alpha.2")))
        );
        assert_eq!(
            parse_semver_from_output("gemini-cli v0.1.18\n"),
            Some(sv(0, 1, 18, None))
        );
        assert_eq!(
            parse_semver_from_output("\x1b[32mv2.0.0-rc.1\x1b[0m"),
            Some(sv(2, 0, 0, Some("rc.1")))
        );
        assert_eq!(
            parse_semver_from_output(
                "wsl: Failed to mount Z:\\, see dmesg for more details.\nclaude-code/2.2.0\n"
            ),
            Some(sv(2, 2, 0, None))
        );
        assert_eq!(parse_semver_from_output("127.0.0.1"), None);
        assert_eq!(parse_semver_from_output("no version here"), None);
        assert_eq!(parse_semver_from_output(""), None);
    }

    #[test]
    fn semver_ordering_follows_prerelease_precedence() {
        assert!(sv(1, 0, 0, Some("alpha")) < sv(1, 0, 0, Some("alpha.1")));
        assert!(sv(1, 0, 0, Some("alpha.2")) < sv(1, 0, 0, Some("alpha.10")));
        assert!(sv(1, 0, 0, Some("1")) < sv(1, 0, 0, Some("alpha")));
        assert!(sv(1, 0, 0, Some("rc.1")) < sv(1, 0, 0, None));
        assert!(sv(1, 2, 3, None) < sv(1, 2, 4, None));
        assert!(sv(1, 2, 3, None) < sv(1, 10, 0, None));
        assert!(sv(1, 9, 9, None) < sv(2, 0, 0, None));
        assert_eq!(
            compare_semver(&sv(1, 2, 3, None), &sv(1, 2, 3, None)),
            Ordering::Equal
        );
    }

    #[test]
    fn classify_version_status_covers_all_states() {
        let v1 = sv(1, 0, 0, None);
        let v2 = sv(1, 1, 0, None);
        assert_eq!(classify_version_status(None, None), CliVersionStatus::NotFound);
        assert_eq!(
            classify_version_status(None, Some(&v2)),
            CliVersionStatus::NotFound
        );
        assert_eq!(
            classify_version_status(Some(&v1), None),
            CliVersionStatus::InstalledOnly
        );
        assert_eq!(
            classify_version_status(Some(&v1), Some(&v2)),
            CliVersionStatus::UpdateAvailable
        );
        assert_eq!(
            classify_version_status(Some(&v2), Some(&v2)),
            CliVersionStatus::UpToDate
        );
        assert_eq!(
            classify_version_status(Some(&v2), Some(&v1)),
            CliVersionStatus::UpToDate
        );
    }

    #[test]
    fn slug_validation_builds_safe_urls_and_rejects_traversal() {
        assert_eq!(
            build_npm_latest_url("@anthropic-ai/claude-code").unwrap(),
            "https://registry.npmjs.org/@anthropic-ai/claude-code/latest"
        );
        assert_eq!(
            build_npm_latest_url("opencode-ai").unwrap(),
            "https://registry.npmjs.org/opencode-ai/latest"
        );
        assert_eq!(
            build_github_latest_url("openai/codex").unwrap(),
            "https://api.github.com/repos/openai/codex/releases/latest"
        );

        for bad_npm in [
            "",
            "../evil",
            "@scope/../evil",
            "@scope/pkg/extra",
            "@scope/",
            "pkg?token=1",
            "pkg#frag",
            "pkg name",
            "pkg\n",
            "..",
        ] {
            assert!(
                build_npm_latest_url(bad_npm).is_err(),
                "must reject npm package '{bad_npm}'"
            );
        }

        for bad_gh in [
            "",
            "owner",
            "owner/",
            "/repo",
            "owner/repo/extra",
            "../repo",
            "owner/..",
            "owner/repo?a=1",
            "owner/repo\x00",
        ] {
            assert!(
                build_github_latest_url(bad_gh).is_err(),
                "must reject GitHub repo '{bad_gh}'"
            );
        }
    }

    #[test]
    fn parse_npm_and_github_latest_json_responses() {
        let npm = parse_npm_latest_json(r#"{"name":"@openai/codex","version":"0.35.1"}"#).unwrap();
        assert_eq!(npm, (sv(0, 35, 1, None), "0.35.1".to_string()));
        assert!(parse_npm_latest_json(r#"{"version":"not-a-version"}"#).is_err());

        let gh = parse_github_latest_json(r#"{"tag_name":"v2.3.4","name":"Release 2.3.4"}"#).unwrap();
        assert_eq!(gh, (sv(2, 3, 4, None), "v2.3.4".to_string()));

        let gh_fallback =
            parse_github_latest_json(r#"{"tag_name":"latest","name":"v0.9.1-rc.2"}"#).unwrap();
        assert_eq!(gh_fallback, (sv(0, 9, 1, Some("rc.2")), "latest".to_string()));
        assert!(parse_github_latest_json(r#"{"tag_name":"none"}"#).is_err());
    }

    #[test]
    fn wsl_env_path_override_includes_nvm_bin_without_shell() {
        let p = wsl_env_path_override(
            "/home/jake/.nvm/versions/node/v22.12.0/bin/npm",
            Path::new("/home/jake/dev/hadron"),
        )
        .expect("nvm path must produce override");
        assert!(p.starts_with("/home/jake/.nvm/versions/node/v22.12.0/bin:"));
        assert!(p.contains("/usr/bin"));
        assert_eq!(
            wsl_env_path_override("/usr/bin/claude", Path::new("/home/jake/dev/hadron")),
            None
        );
    }

    #[test]
    fn probe_cli_version_parses_local_output_and_handles_missing_binary() {
        let missing = CliSpec::generic("hadron-nonexistent-cli-binary-xyz".into(), vec![]);
        let report = probe_cli_version(&missing, Path::new("."));
        assert_eq!(report.status, CliVersionStatus::NotFound);
        assert!(report.installed.is_none());
        assert!(report.error.is_some());

        #[cfg(unix)]
        {
            let mut echo_spec = CliSpec::generic("echo".into(), vec![]);
            echo_spec.version_args = Some(vec!["codex-cli 0.34.0".into()]);
            let ok_report = probe_cli_version(&echo_spec, Path::new("."));
            assert_eq!(ok_report.status, CliVersionStatus::InstalledOnly);
            assert_eq!(ok_report.installed, Some(sv(0, 34, 0, None)));
            assert_eq!(ok_report.installed_raw.as_deref(), Some("codex-cli 0.34.0"));
            assert!(ok_report.error.is_none());
        }
    }

    #[cfg(unix)]
    #[test]
    fn probe_cli_version_enforces_bounded_timeout() {
        let mut spec = CliSpec::generic("sleep".into(), vec![]);
        spec.version_args = Some(vec!["30".into()]);
        let started = std::time::Instant::now();
        let report = probe_cli_version_with_timeout(&spec, Path::new("."), Duration::from_millis(500));
        assert_eq!(report.status, CliVersionStatus::NotFound);
        assert!(
            report
                .error
                .as_deref()
                .is_some_and(|e| e.contains("timed out")),
            "expected timeout error, got: {:?}",
            report.error
        );
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn run_cli_update_handles_unconfigured_and_bounded_self_command() {
        let unconfigured = CliSpec::generic("hadron-nonexistent-cli-binary-xyz".into(), vec![]);
        let res = run_cli_update(&unconfigured, Path::new("."));
        assert!(!res.ok);
        assert!(res.summary.contains("No automatic update command"));

        #[cfg(unix)]
        {
            let mut echo_spec = CliSpec::generic("echo".into(), vec![]);
            echo_spec.version_args = Some(vec!["v1.2.3".into()]);
            echo_spec.update_cmd = Some(CliUpdateCommand::SelfSubcommand {
                args: vec!["updated".into()],
            });
            let ok_res = run_cli_update(&echo_spec, Path::new("."));
            assert!(ok_res.ok, "expected ok update result: {:?}", ok_res);
            assert!(ok_res.summary.contains("echo updated"));
            assert_eq!(ok_res.report_after.installed, Some(sv(1, 2, 3, None)));
        }
    }

    #[test]
    fn effective_cli_spec_for_seat_resolves_cli_and_skips_non_cli() {
        use hadron_lattice::{AcpCommand, Flavor, QuarkId, Seat, Transport};

        let preset_seat = Seat::cli(QuarkId::new("cli-agy"), "agy", "gemini", Flavor::Worker);
        assert_eq!(
            effective_cli_spec_for_seat(&preset_seat).map(|s| s.program),
            Some("agy".to_string())
        );

        let mut custom_seat =
            Seat::cli(QuarkId::new("cli-custom"), "custom", "model", Flavor::Worker);
        custom_seat.command = Some(AcpCommand {
            program: "my-cli".to_string(),
            args: vec!["--print".to_string()],
        });
        assert_eq!(
            effective_cli_spec_for_seat(&custom_seat).map(|s| s.program),
            Some("my-cli".to_string())
        );

        let mut acp_seat = preset_seat;
        acp_seat.transport = Transport::Acp;
        assert!(effective_cli_spec_for_seat(&acp_seat).is_none());
    }

    #[test]
    fn probe_cli_versions_concurrent_bounds_workers_and_preserves_order() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let empty: Vec<CliVersionReport> = probe_cli_versions_concurrent(&[], Path::new("."));
        assert!(empty.is_empty());

        let specs: Vec<CliSpec> = (0..12)
            .map(|i| CliSpec::generic(format!("cli-{i:02}"), vec![]))
            .collect();
        let active = AtomicUsize::new(0);
        let peak = AtomicUsize::new(0);

        let reports = probe_cli_versions_concurrent_with(&specs, 99, |spec| {
            let now_active = active.fetch_add(1, Ordering::SeqCst) + 1;
            peak.fetch_max(now_active, Ordering::SeqCst);

            let idx: usize = spec
                .program
                .strip_prefix("cli-")
                .and_then(|s| s.parse().ok())
                .unwrap_or(0);
            // Reverse sleep skew so earlier indices finish slower than later ones,
            // proving output order follows input order rather than completion order.
            let sleep_ms = if idx < 4 { 25 } else { 5 };
            std::thread::sleep(Duration::from_millis(sleep_ms));

            active.fetch_sub(1, Ordering::SeqCst);
            CliVersionReport {
                program: spec.program.clone(),
                installed: Some(sv(1, 0, idx as u64, None)),
                installed_raw: Some(format!("1.0.{idx}")),
                latest: None,
                latest_raw: None,
                status: CliVersionStatus::InstalledOnly,
                update_command_display: None,
                note: None,
                error: None,
            }
        });

        let observed_peak = peak.load(Ordering::SeqCst);
        assert!(
            observed_peak <= MAX_CONCURRENT_VERSION_PROBES,
            "worker count {observed_peak} exceeded cap {MAX_CONCURRENT_VERSION_PROBES}"
        );
        assert!(
            observed_peak > 1,
            "expected concurrent execution across multiple workers, got peak={observed_peak}"
        );
        assert_eq!(reports.len(), specs.len());
        for (idx, (spec, report)) in specs.iter().zip(reports.iter()).enumerate() {
            assert_eq!(report.program, spec.program, "order mismatch at {idx}");
            assert_eq!(report.installed, Some(sv(1, 0, idx as u64, None)));
        }
    }

    #[cfg(unix)]
    #[test]
    fn probe_cli_versions_concurrent_executes_real_probes_and_bounded_timeouts() {
        let mut echo_a = CliSpec::generic("echo".into(), vec![]);
        echo_a.version_args = Some(vec!["1.2.3".into()]);
        let missing = CliSpec::generic("hadron-nonexistent-cli-binary-xyz".into(), vec![]);
        let mut slow = CliSpec::generic("sleep".into(), vec![]);
        slow.version_args = Some(vec!["30".into()]);
        let mut echo_b = CliSpec::generic("echo".into(), vec![]);
        echo_b.version_args = Some(vec!["4.5.6".into()]);

        let specs = vec![echo_a, missing, slow, echo_b];
        let started = std::time::Instant::now();
        // Use a generous 2s budget: `echo` runs at lowered process-group priority
        // (`nice +10`) and can exceed 120ms under parallel `cargo test` + sibling
        // worktree builds, while `sleep 30` still proves bounded timeout enforcement.
        let reports = probe_cli_versions_concurrent_with_timeout(
            &specs,
            Path::new("."),
            Duration::from_secs(2),
            MAX_CONCURRENT_VERSION_PROBES,
        );
        assert_eq!(reports.len(), 4);
        assert_eq!(
            reports[0].installed,
            Some(sv(1, 2, 3, None)),
            "echo_a failed: {:?}",
            reports[0]
        );
        assert_eq!(reports[1].status, CliVersionStatus::NotFound);
        assert!(
            reports[2]
                .error
                .as_deref()
                .is_some_and(|e| e.contains("timed out")),
            "expected timeout for sleep probe, got: {:?}",
            reports[2]
        );
        assert_eq!(
            reports[3].installed,
            Some(sv(4, 5, 6, None)),
            "echo_b failed: {:?}",
            reports[3]
        );
        assert!(
            started.elapsed() < Duration::from_secs(15),
            "bounded timeout took too long: {:?}",
            started.elapsed()
        );
    }

    #[test]
    fn probe_cli_versions_concurrent_preserves_completed_siblings_if_worker_panics() {
        let specs: Vec<CliSpec> = vec![
            CliSpec::generic("cli-ok-0".into(), vec![]),
            CliSpec::generic("cli-ok-1".into(), vec![]),
            CliSpec::generic("cli-panic-2".into(), vec![]),
            CliSpec::generic("cli-ok-3".into(), vec![]),
        ];
        // Use 2 workers so the worker that completes cli-ok-0/cli-ok-1 before hitting cli-panic-2
        // does not discard those already-completed sibling reports.
        let reports = probe_cli_versions_concurrent_with(&specs, 2, |spec| {
            if spec.program == "cli-panic-2" {
                panic!("simulated worker panic");
            }
            if spec.program == "cli-ok-3" {
                std::thread::sleep(Duration::from_millis(20));
            }
            CliVersionReport {
                program: spec.program.clone(),
                installed: Some(sv(1, 0, 0, None)),
                installed_raw: Some("1.0.0".to_string()),
                latest: None,
                latest_raw: None,
                status: CliVersionStatus::InstalledOnly,
                update_command_display: None,
                note: None,
                error: None,
            }
        });
        assert_eq!(reports.len(), 4);
        assert_eq!(reports[0].installed, Some(sv(1, 0, 0, None)));
        assert_eq!(reports[1].installed, Some(sv(1, 0, 0, None)));
        assert!(reports[2]
            .error
            .as_deref()
            .is_some_and(|e| e.contains("worker panicked")));
        assert_eq!(reports[3].installed, Some(sv(1, 0, 0, None)));
    }
}
