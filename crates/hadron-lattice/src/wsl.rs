//! Windows Subsystem for Linux (WSL) UNC path translation, distro discovery,
//! and cross-boundary command execution wrapping.

use std::path::{Path, PathBuf};

/// Check if a given path is a Windows WSL UNC path (`\\wsl.localhost\...` or `\\wsl$\...`).
pub fn is_wsl_unc_path(path: &Path) -> bool {
    parse_wsl_unc_path(path).is_some()
}

/// Parse a Windows WSL UNC path into its target Linux distribution name and
/// the in-distro Linux path (with forward slashes).
///
/// Supported UNC formats:
/// - `\\wsl.localhost\<distro>\<linux_path>`
/// - `\\wsl$\<distro>\<linux_path>`
/// - Verbatim UNC variants: `\\?\UNC\wsl.localhost\<distro>\...`, `\\?\UNC\wsl$\<distro>\...`
/// - Forward-slash variants: `//wsl.localhost/...`, `//wsl$/...`, `//?/UNC/wsl.localhost/...`
pub fn parse_wsl_unc_path(path: &Path) -> Option<(String, PathBuf)> {
    let s = path.to_str()?;
    let normalized = s.replace('/', "\\");

    // Strip optional Windows verbatim prefixes (`\\?\UNC\` or `\\?\`) before matching WSL host.
    let without_verbatim = if let Some(s) = normalized
        .strip_prefix(r"\\?\UNC\")
        .or_else(|| normalized.strip_prefix(r"\\?\unc\"))
    {
        format!(r"\\{s}")
    } else if let Some(s) = normalized.strip_prefix(r"\\?\") {
        if s.starts_with(r"\\") {
            s.to_string()
        } else {
            format!(r"\\{s}")
        }
    } else {
        normalized
    };

    let rest = if let Some(stripped) = without_verbatim.strip_prefix(r"\\wsl.localhost\") {
        stripped
    } else if let Some(stripped) = without_verbatim.strip_prefix(r"\\wsl$\") {
        stripped
    } else {
        return None;
    };

    if rest.is_empty() {
        return None;
    }

    // Split on first backslash after the prefix to extract the distribution name
    let (distro, linux_part) = match rest.find('\\') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, ""),
    };

    if distro.is_empty() {
        return None;
    }

    let mut linux_path_str = linux_part.replace('\\', "/");
    if !linux_path_str.starts_with('/') {
        linux_path_str.insert(0, '/');
    }

    Some((distro.to_string(), PathBuf::from(linux_path_str)))
}

/// Format a distribution name and in-distro Linux path into a canonical Windows WSL UNC path:
/// `\\wsl.localhost\<distro>\<linux_path>`
pub fn format_wsl_unc_path(distro: &str, linux_path: &Path) -> PathBuf {
    let s = linux_path.to_string_lossy();
    let clean = s.trim_start_matches('/').replace('/', "\\");
    if clean.is_empty() {
        PathBuf::from(format!(r"\\wsl.localhost\{distro}\"))
    } else {
        PathBuf::from(format!(r"\\wsl.localhost\{distro}\{clean}"))
    }
}

/// Parse raw stdout from `wsl.exe -d <distro> -- sh -c 'printf %s "$HOME"'` into a
/// Windows WSL UNC path (`\\wsl.localhost\<distro>\<home>`), falling back to `/home`.
pub fn parse_wsl_home_output(distro: &str, bytes: &[u8]) -> PathBuf {
    if let Some(first) = decode_wsl_output(bytes).into_iter().next() {
        let trimmed = first.trim();
        if trimmed.starts_with('/') && trimmed.len() > 1 {
            return format_wsl_unc_path(distro, Path::new(trimmed));
        }
    }
    format_wsl_unc_path(distro, Path::new("/home"))
}

/// Deadline for `wsl.exe` discovery/path probes (accommodates cold WSL2 VM boot).
#[cfg(windows)]
const WSL_PROBE_DEADLINE: std::time::Duration = std::time::Duration::from_secs(15);
/// Deadline for local host probes (`where.exe`, `/usr/bin/bwrap`).
const LOCAL_PROBE_DEADLINE: std::time::Duration = std::time::Duration::from_secs(5);

/// Resolve the default user's `$HOME` inside `distro` as a Windows WSL UNC path
/// (e.g. `\\wsl.localhost\Ubuntu\home\user`), falling back to `\\wsl.localhost\<distro>\home`.
pub fn resolve_wsl_home_unc_path(distro: &str) -> PathBuf {
    #[cfg(windows)]
    {
        use std::process::Command;
        let mut cmd = Command::new("wsl.exe");
        cmd.args(["-d", distro, "--exec", "sh", "-c", "printf %s \"$HOME\""]);
        if let Ok(output) =
            crate::sys::process::run_bounded(cmd, WSL_PROBE_DEADLINE, "wsl-home-probe")
        {
            if output.success() {
                return parse_wsl_home_output(distro, &output.stdout);
            }
        }
    }
    let _ = distro;
    parse_wsl_home_output(distro, b"")
}

/// Given a workspace or field path on Windows WSL UNC (`\\wsl.localhost\<distro>\home\<user>\...`),
/// infer the in-distro user's `~/.hadron` directory UNC path
/// (`\\wsl.localhost\<distro>\home\<user>\.hadron`).
fn wsl_user_subpath_for_field(field_path: &Path, sub: &str) -> Option<PathBuf> {
    let (distro, linux_path) = parse_wsl_unc_path(field_path)?;
    let path_str = linux_path.to_string_lossy();
    let mut parts = path_str.split('/').filter(|p| !p.is_empty());
    let first = parts.next()?;
    let linux_sub = match first {
        "home" => {
            let user = parts.next()?;
            if sub.is_empty() {
                format!("/home/{user}/.hadron")
            } else {
                format!("/home/{user}/.hadron/{sub}")
            }
        }
        "root" => {
            if sub.is_empty() {
                "/root/.hadron".to_string()
            } else {
                format!("/root/.hadron/{sub}")
            }
        }
        _ => return None,
    };
    Some(format_wsl_unc_path(&distro, Path::new(&linux_sub)))
}

/// Given a workspace or field path on Windows WSL UNC (`\\wsl.localhost\<distro>\home\<user>\...`),
/// infer the in-distro user's `~/.hadron` directory UNC path
/// (`\\wsl.localhost\<distro>\home\<user>\.hadron`).
pub fn wsl_user_hadron_dir_for_field(field_path: &Path) -> Option<PathBuf> {
    wsl_user_subpath_for_field(field_path, "")
}

/// Given a workspace or field path on Windows WSL UNC (`\\wsl.localhost\<distro>\home\<user>\...`),
/// infer the in-distro user's `~/.hadron/team.json` UNC path
/// (`\\wsl.localhost\<distro>\home\<user>\.hadron\team.json`).
pub fn wsl_catalogue_path_for_field(field_path: &Path) -> Option<PathBuf> {
    wsl_user_subpath_for_field(field_path, "team.json")
}

/// Given a workspace or field path on Windows WSL UNC (`\\wsl.localhost\<distro>\home\<user>\...`),
/// infer the in-distro user's `~/.hadron/themes` directory UNC path
/// (`\\wsl.localhost\<distro>\home\<user>\.hadron\themes`).
pub fn wsl_themes_dir_for_field(field_path: &Path) -> Option<PathBuf> {
    wsl_user_subpath_for_field(field_path, "themes")
}

/// Given a workspace or field path on Windows WSL UNC (`\\wsl.localhost\<distro>\home\<user>\...`),
/// infer the in-distro user's `~/.hadron/skills` directory UNC path
/// (`\\wsl.localhost\<distro>\home\<user>\.hadron\skills`).
pub fn wsl_skills_dir_for_field(field_path: &Path) -> Option<PathBuf> {
    wsl_user_subpath_for_field(field_path, "skills")
}

/// Decode raw bytes from CLI command output (e.g. `wsl.exe -l -q`) into strings,
/// handling UTF-8, UTF-16LE (with or without BOM), and stripping null characters / carriage returns.
pub fn decode_wsl_output(bytes: &[u8]) -> Vec<String> {
    let decoded = if bytes.len() >= 2 && bytes[0] == 0xFF && bytes[1] == 0xFE {
        // UTF-16LE BOM
        let u16_chars: Vec<u16> = bytes[2..]
            .chunks_exact(2)
            .map(|chunk| u16::from_le_bytes([chunk[0], chunk[1]]))
            .collect();
        String::from_utf16_lossy(&u16_chars)
    } else if bytes.iter().filter(|&&b| b == 0).count() > bytes.len() / 4 {
        // Likely UTF-16LE without BOM
        let u16_chars: Vec<u16> = bytes
            .chunks_exact(2)
            .map(|chunk| u16::from_le_bytes([chunk[0], chunk[1]]))
            .collect();
        String::from_utf16_lossy(&u16_chars)
    } else {
        String::from_utf8_lossy(bytes).into_owned()
    };

    decoded
        .lines()
        .map(|line| line.trim_matches(|c: char| c == '\r' || c == '\0' || c.is_whitespace()).to_string())
        .filter(|line| {
            !line.is_empty()
                && !line.starts_with("wsl: ")
                && !line.starts_with("WSL: ")
                && !line.starts_with('<')
        })
        .collect()
}

/// Standard user-relative bin directories searched inside a WSL distribution (relative to `$HOME`).
pub const WSL_USER_BIN_DIRS: &[&str] = &[
    ".hadron/bin",
    ".local/bin",
    ".cargo/bin",
    ".gemini/antigravity-cli/bin",
    ".grok/bin",
    ".bun/bin",
    ".deno/bin",
    ".volta/bin",
];

/// Standard system bin directories searched inside a WSL distribution.
pub const WSL_SYSTEM_BIN_DIRS: &[&str] = &[
    "/usr/local/sbin",
    "/usr/local/bin",
    "/usr/sbin",
    "/usr/bin",
    "/sbin",
    "/bin",
    "/snap/bin",
];

/// Build the POSIX shell preamble that resolves the newest NVM node `bin` directory
/// (if present) and exports `PATH` containing [`WSL_USER_BIN_DIRS`] and
/// [`WSL_SYSTEM_BIN_DIRS`] ahead of any existing `$PATH`.
pub fn wsl_shell_path_export() -> String {
    let mut path_parts: Vec<String> = WSL_USER_BIN_DIRS
        .iter()
        .map(|dir| format!("$HOME/{dir}"))
        .collect();
    path_parts.extend(WSL_SYSTEM_BIN_DIRS.iter().map(|dir| (*dir).to_string()));
    format!(
        "NVM_BIN=$(ls -d \"$HOME\"/.nvm/versions/node/*/bin 2>/dev/null | sort -V | tail -n 1); \
         export PATH=\"${{NVM_BIN:+$NVM_BIN:}}{}:$PATH\"",
        path_parts.join(":")
    )
}

/// Build the `sh -c` probe script that searches [`WSL_USER_BIN_DIRS`] and
/// [`WSL_SYSTEM_BIN_DIRS`] (plus the newest NVM node `bin` dir, if present).
pub fn wsl_program_probe_script() -> String {
    format!("{}; command -v \"$1\"", wsl_shell_path_export())
}

/// Read a cached value from a poison-resilient slot or run `probe() -> (value, timed_out)`,
/// persisting the result only when `!timed_out`.
#[cfg(any(windows, test))]
fn get_or_probe_slot<T: Clone>(
    cache: &std::sync::Mutex<Option<T>>,
    probe: impl FnOnce() -> (T, bool),
) -> T {
    if let Some(cached) = cache.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
        return cached.clone();
    }
    let (value, timed_out) = probe();
    if !timed_out {
        *cache.lock().unwrap_or_else(|e| e.into_inner()) = Some(value.clone());
    }
    value
}

/// Read a cached value for `key` from a poison-resilient map or run
/// `probe() -> (value, timed_out)`, persisting the result only when `!timed_out`.
#[cfg(any(windows, test))]
fn get_or_probe_map<K, V>(
    cache: &std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<K, V>>>,
    key: K,
    probe: impl FnOnce() -> (V, bool),
) -> (V, bool)
where
    K: Eq + std::hash::Hash,
    V: Clone,
{
    let map = cache.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()));
    if let Some(cached) = map.lock().unwrap_or_else(|e| e.into_inner()).get(&key) {
        return (cached.clone(), false);
    }
    let (value, timed_out) = probe();
    if !timed_out {
        map.lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(key, value.clone());
    }
    (value, timed_out)
}

/// Query installed WSL distributions on the local machine.
///
/// Runs `wsl.exe --list --quiet` on Windows (cached once per process; timeouts are not cached),
/// safely decoding UTF-16LE / UTF-8 output. Returns an empty vector on non-Windows platforms or
/// if `wsl.exe` is unavailable.
pub fn list_installed_wsl_distros() -> Vec<String> {
    #[cfg(windows)]
    {
        use std::process::Command;
        use std::sync::Mutex;
        static DISTROS: Mutex<Option<Vec<String>>> = Mutex::new(None);
        get_or_probe_slot(&DISTROS, || {
            let mut cmd = Command::new("wsl.exe");
            cmd.args(["--list", "--quiet"]);
            match crate::sys::process::run_bounded(cmd, WSL_PROBE_DEADLINE, "wsl-list-distros") {
                Ok(output) if output.timed_out => (Vec::new(), true),
                Ok(output) if output.success() => (decode_wsl_output(&output.stdout), false),
                _ => (Vec::new(), false),
            }
        })
    }
    #[cfg(not(windows))]
    {
        Vec::new()
    }
}

/// Translate a command argument or environment variable value when executing inside `distro`:
/// if `val` is a WSL UNC path belonging to `distro`, returns its in-distro Linux path (`/home/...`);
/// otherwise strips any extended-length UNC prefix.
pub fn translate_arg_for_wsl(distro: &str, val: &str) -> String {
    if let Some((arg_distro, linux_path)) = parse_wsl_unc_path(Path::new(val)) {
        if arg_distro.eq_ignore_ascii_case(distro) {
            return linux_path.to_string_lossy().replace('\\', "/");
        }
    }
    crate::sys::paths::strip_unc_prefix(val)
}

/// Strip `wsl: ...` host diagnostic lines (such as `wsl: Failed to mount Z:\, see dmesg for more details.`)
/// and carriage returns / null bytes from command output captured via `wsl.exe`.
pub fn strip_wsl_noise(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for line in raw.lines() {
        let clean = line.trim_end_matches(['\r', '\0']);
        let trimmed_start = clean.trim_start_matches('\0');
        if trimmed_start.starts_with("wsl: ")
            || trimmed_start.starts_with("WSL: ")
            || trimmed_start.starts_with("<3>WSL")
        {
            continue;
        }
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(trimmed_start);
    }
    out
}

/// Return `true` when `linux_path` exists inside `distro` via the Windows WSL UNC share
/// (`\\wsl.localhost\<distro>\<linux_path>`), checking both `exists()` and `symlink_metadata()`
/// so in-distro symlinks pointing to absolute Linux targets (e.g. `venv/bin/python -> /usr/bin/python3`)
/// are detected accurately from Windows.
pub fn wsl_unc_entry_exists(distro: &str, linux_path: &Path) -> bool {
    let unc = format_wsl_unc_path(distro, linux_path);
    unc.exists() || std::fs::symlink_metadata(&unc).is_ok()
}

/// Resolve the full path of `program` inside `distro` using the user's login `PATH`
/// (including `$HOME/.nvm/versions/node/*/bin`, [`WSL_USER_BIN_DIRS`], and
/// [`WSL_SYSTEM_BIN_DIRS`]), or return `None` if `program` is not installed inside `distro`.
///
/// Non-timeout results are cached per `(distro, program)` for the lifetime of the process.
pub fn resolve_wsl_program_path(distro: &str, program: &str) -> Option<String> {
    resolve_wsl_program_path_probe(distro, program).0
}

/// Internal probe returning `(resolved_path, timed_out)` so callers like [`should_run_in_wsl`]
/// can avoid caching transient decisions when a `wsl.exe` probe hits its deadline.
fn resolve_wsl_program_path_probe(distro: &str, program: &str) -> (Option<String>, bool) {
    if program.starts_with('/') {
        return (Some(program.to_string()), false);
    }
    if is_windows_host_path(program) {
        return (None, false);
    }
    #[cfg(windows)]
    {
        use std::collections::HashMap;
        use std::process::Command;
        use std::sync::{Mutex, OnceLock};

        static CACHE: OnceLock<Mutex<HashMap<(String, String), Option<String>>>> = OnceLock::new();
        let key = (distro.to_string(), program.to_string());
        get_or_probe_map(&CACHE, key, || {
            // Fast-path: probe standard user and system bin directories directly via the WSL UNC
            // filesystem before spawning `wsl.exe`.
            let home_unc = resolve_wsl_home_unc_path(distro);
            if let Some((_, home_linux)) = parse_wsl_unc_path(&home_unc) {
                let home_str = home_linux.to_string_lossy().replace('\\', "/");
                if home_str.starts_with("/home/") || home_str == "/root" {
                    let nvm_unc = format_wsl_unc_path(
                        distro,
                        Path::new(&format!("{home_str}/.nvm/versions/node")),
                    );
                    if let Ok(entries) = std::fs::read_dir(&nvm_unc) {
                        let mut versions: Vec<PathBuf> =
                            entries.filter_map(|e| e.ok().map(|e| e.path())).collect();
                        versions.sort();
                        for v in versions.into_iter().rev() {
                            if let Some(ver_name) = v.file_name().and_then(|n| n.to_str()) {
                                let linux_candidate = format!(
                                    "{home_str}/.nvm/versions/node/{ver_name}/bin/{program}"
                                );
                                if wsl_unc_entry_exists(distro, Path::new(&linux_candidate)) {
                                    return (Some(linux_candidate), false);
                                }
                            }
                        }
                    }
                    for rel_dir in WSL_USER_BIN_DIRS {
                        let linux_candidate = format!("{home_str}/{rel_dir}/{program}");
                        if wsl_unc_entry_exists(distro, Path::new(&linux_candidate)) {
                            return (Some(linux_candidate), false);
                        }
                    }
                }
            }
            for sys_dir in WSL_SYSTEM_BIN_DIRS {
                let linux_candidate = format!("{sys_dir}/{program}");
                if wsl_unc_entry_exists(distro, Path::new(&linux_candidate)) {
                    return (Some(linux_candidate), false);
                }
            }

            let probe_script = wsl_program_probe_script();
            let mut cmd = Command::new("wsl.exe");
            cmd.args(["-d", distro, "--exec", "sh", "-c", &probe_script, "sh", program]);
            let probe =
                crate::sys::process::run_bounded(cmd, WSL_PROBE_DEADLINE, "wsl-program-probe");
            let timed_out = matches!(&probe, Ok(o) if o.timed_out);
            let resolved = probe
                .ok()
                .filter(|o| o.success())
                .and_then(|o| {
                    decode_wsl_output(&o.stdout)
                        .into_iter()
                        .find(|s| s.starts_with('/') && !s.starts_with("/mnt/"))
                });
            (resolved, timed_out)
        })
    }
    #[cfg(not(windows))]
    {
        let _ = distro;
        (Some(program.to_string()), false)
    }
}

/// Check whether Bubblewrap (`bwrap`) is installed and functional inside `distro`.
///
/// Non-timeout results (both available and absent) are cached per `distro` for the
/// lifetime of the process; transient probe timeouts are retried on the next call.
pub fn is_wsl_bwrap_available(distro: &str) -> bool {
    #[cfg(windows)]
    {
        use std::collections::HashMap;
        use std::process::Command;
        use std::sync::{Mutex, OnceLock};

        static CACHE: OnceLock<Mutex<HashMap<String, bool>>> = OnceLock::new();
        let (ok, _timed_out) = get_or_probe_map(&CACHE, distro.to_string(), || {
            let (bwrap_opt, resolve_timed_out) = resolve_wsl_program_path_probe(distro, "bwrap");
            let Some(bwrap_path) = bwrap_opt else {
                return (false, resolve_timed_out);
            };

            let mut cmd = Command::new("wsl.exe");
            cmd.args([
                "-d",
                distro,
                "--exec",
                &bwrap_path,
                "--ro-bind",
                "/",
                "/",
                "true",
            ]);
            match crate::sys::process::run_bounded(cmd, WSL_PROBE_DEADLINE, "wsl-bwrap-probe") {
                Ok(out) => (out.success(), out.timed_out),
                Err(_) => (false, false),
            }
        });
        ok
    }
    #[cfg(not(windows))]
    {
        let _ = distro;
        use std::process::Command;
        use std::sync::OnceLock;
        static AVAILABLE: OnceLock<bool> = OnceLock::new();
        *AVAILABLE.get_or_init(|| {
            if !Path::new("/usr/bin/bwrap").exists() {
                return false;
            }
            let mut cmd = Command::new("/usr/bin/bwrap");
            cmd.args(["--ro-bind", "/", "/", "true"]);
            crate::sys::process::run_bounded(cmd, LOCAL_PROBE_DEADLINE, "bwrap-probe")
                .map(|o| o.success())
                .unwrap_or(false)
        })
    }
}

/// Whether `program` is an explicit Windows host path (drive-letter `C:\...` / `C:/...`,
/// UNC `\\...`, or a Windows executable extension `.exe`/`.cmd`/`.bat`). Such paths
/// always live on the Windows host and can never be `execvpe`'d verbatim inside a Linux
/// WSL distribution.
pub fn is_windows_host_path(program: &str) -> bool {
    let bytes = program.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return true;
    }
    if program.starts_with(r"\\") {
        return true;
    }
    let lower = program.to_ascii_lowercase();
    lower.ends_with(".exe") || lower.ends_with(".cmd") || lower.ends_with(".bat")
}

/// Convert a Windows drive-letter path (`C:\Users\...\hadron-forge-mcp.exe` or `\\?\C:\...`)
/// into its in-distro WSL automount path (`/mnt/c/Users/.../hadron-forge-mcp.exe`) so a
/// Linux process running inside WSL can invoke a Windows host binary via WSL interop.
pub fn windows_drive_to_wsl_mnt(path: &Path) -> Option<PathBuf> {
    let stripped = crate::sys::paths::strip_unc_prefix(&path.to_string_lossy());
    let bytes = stripped.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        let drive = (bytes[0] as char).to_ascii_lowercase();
        let rest = stripped[2..].replace('\\', "/");
        let rest = rest.trim_start_matches('/');
        if rest.is_empty() {
            Some(PathBuf::from(format!("/mnt/{drive}")))
        } else {
            Some(PathBuf::from(format!("/mnt/{drive}/{rest}")))
        }
    } else {
        None
    }
}

/// Check whether `program` exists inside `distro` (checking standard system and user bin directories)
/// or on the Windows host, and return `true` if `program` should be executed via `wsl.exe` inside `distro`,
/// or `false` if it is only installed on the Windows host (e.g. `agy.exe` on Windows when opening a WSL repo,
/// or a Windows-host venv interpreter like `C:\Users\...\.hadron\bridges\agy\venv\Scripts\python.exe`).
///
/// Results are cached per `(distro, program)` for the lifetime of the process.
pub fn should_run_in_wsl(distro: &str, program: &str) -> bool {
    if is_windows_host_path(program) {
        return false;
    }
    #[cfg(windows)]
    {
        use std::collections::HashMap;
        use std::process::Command;
        use std::sync::{Mutex, OnceLock};

        static WSL_ROUTE_CACHE: OnceLock<Mutex<HashMap<(String, String), bool>>> = OnceLock::new();
        let key = (distro.to_string(), program.to_string());
        let (decision, _timed_out) = get_or_probe_map(&WSL_ROUTE_CACHE, key, || {
            let (wsl_path, wsl_timed_out) = resolve_wsl_program_path_probe(distro, program);
            let in_wsl = wsl_path.is_some();
            let (on_host, host_timed_out) = if in_wsl {
                (false, false)
            } else if Path::new(program).exists() {
                (true, false)
            } else {
                let mut cmd = Command::new("where.exe");
                cmd.arg(program);
                match crate::sys::process::run_bounded(cmd, LOCAL_PROBE_DEADLINE, "where-probe") {
                    Ok(out) => (out.success(), out.timed_out),
                    Err(_) => (false, false),
                }
            };
            let decision = decide_wsl_vs_host(in_wsl, on_host);
            (decision, wsl_timed_out || host_timed_out)
        });
        decision
    }
    #[cfg(not(windows))]
    {
        let _ = (distro, program);
        true
    }
}

/// Pure decision helper for unit tests: given whether a binary exists in WSL and whether it
/// exists on the Windows host, returns `true` when execution should route through `wsl.exe`.
pub fn decide_wsl_vs_host(in_wsl: bool, on_host: bool) -> bool {
    if in_wsl {
        true
    } else {
        !on_host
    }
}

/// Resolve the in-distro user home directory (e.g. `/home/user` or `/root`) from a Linux path,
/// falling back to `None` if `linux_path` is not under `/home/<user>` or `/root`.
pub fn infer_linux_home_from_path(linux_path: &Path) -> Option<String> {
    let s = linux_path.to_string_lossy();
    let mut parts = s.split('/').filter(|p| !p.is_empty());
    match parts.next()? {
        "home" => {
            let user = parts.next()?;
            Some(format!("/home/{user}"))
        }
        "root" => Some("/root".to_string()),
        _ => None,
    }
}

/// Build an augmented Linux `PATH` string for a known in-distro `home` directory
/// (e.g. `/home/user`), prepending discoverable `~/.nvm/versions/node/*/bin`
/// directories, [`WSL_USER_BIN_DIRS`], and [`WSL_SYSTEM_BIN_DIRS`].
pub fn wsl_path_env_for_home(home: &str) -> String {
    let home = home.trim_end_matches('/');
    let mut dirs = Vec::new();
    let nvm_nodes = Path::new(home).join(".nvm/versions/node");
    if let Ok(entries) = std::fs::read_dir(&nvm_nodes) {
        let mut versions: Vec<PathBuf> = entries
            .filter_map(|e| e.ok().map(|e| e.path().join("bin")))
            .filter(|p| p.is_dir())
            .collect();
        versions.sort();
        for v in versions.into_iter().rev() {
            dirs.push(v.to_string_lossy().replace('\\', "/"));
        }
    }
    dirs.extend(WSL_USER_BIN_DIRS.iter().map(|rel| format!("{home}/{rel}")));
    dirs.extend(WSL_SYSTEM_BIN_DIRS.iter().map(|sys| (*sys).to_string()));
    dirs.join(":")
}

/// Build an augmented Linux `PATH` string that prepends the user's `~/.nvm/versions/node/*/bin`
/// (when discoverable), [`WSL_USER_BIN_DIRS`], and [`WSL_SYSTEM_BIN_DIRS`] so
/// `wsl.exe --exec` and `bwrap` can find user-installed tools (like `agy`, `cargo`,
/// `claude`, `codex`, `copilot`, `node`, `npx`) without invoking a shell that mangles arguments.
pub fn wsl_user_path_env(linux_cwd: &Path) -> Option<String> {
    let home = infer_linux_home_from_path(linux_cwd)?;
    Some(wsl_path_env_for_home(&home))
}

/// Build a `WSLENV` value that instructs `wsl.exe` on Windows to forward the given
/// environment variable names into the Linux subprocess environment without exposing
/// their values on the command line.
pub fn wslenv_for_keys<'a>(keys: impl IntoIterator<Item = &'a str>) -> String {
    let mut entries: Vec<String> = std::env::var("WSLENV")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .into_iter()
        .collect();
    for k in keys {
        let k = k.trim();
        if !k.is_empty() && k != "WSLENV" && k != "PATH" {
            entries.push(format!("{k}/u"));
        }
    }
    entries.join(":")
}

/// Wrap a command and its arguments for execution inside a WSL distribution via `wsl.exe`.
///
/// Uses `--exec` (rather than `--`) so `wsl.exe` invokes `execvp` directly with the
/// discrete argument vector instead of concatenating arguments into `/bin/bash -c`,
/// which would fail on parentheses (`%(refname:short)`), pipes (`|`), globs (`quark/*`),
/// or multi-line prompt strings.
///
/// Returns `(program, args)` where `program` is `"wsl.exe"` and args are:
/// `["-d", <distro>, "--cd", <linux_cwd>, "--exec", <program>, ...<args>]`
pub fn wrap_wsl_command(
    distro: &str,
    linux_cwd: &Path,
    program: &str,
    args: &[String],
) -> (String, Vec<String>) {
    let resolved_prog = resolve_wsl_program_path(distro, program).unwrap_or_else(|| program.to_string());
    let mut wsl_args = vec![
        "-d".to_string(),
        distro.to_string(),
        "--cd".to_string(),
        linux_cwd.to_string_lossy().replace('\\', "/"),
        "--exec".to_string(),
        resolved_prog,
    ];
    wsl_args.extend(args.iter().map(|a| translate_arg_for_wsl(distro, a)));
    ("wsl.exe".to_string(), wsl_args)
}

/// Build the in-distro argv for `program args…`, prefixed with `nice -n 10` and
/// `ionice -c3` for whichever of the two is available (`None` = not installed).
///
/// Both tools `exec` the next argument, so the target inherits the lowered CPU and I/O
/// priority and so does every child it spawns (`cargo` → `rustc`, test binaries).
pub fn prepend_linux_low_priority_args(
    nice: Option<&str>,
    ionice: Option<&str>,
    program: &str,
    args: &[String],
) -> Vec<String> {
    let mut argv = Vec::with_capacity(args.len() + 6);
    if let Some(nice) = nice {
        argv.extend([nice.to_string(), "-n".to_string(), "10".to_string()]);
    }
    if let Some(ionice) = ionice {
        argv.extend([ionice.to_string(), "-c3".to_string()]);
    }
    argv.push(program.to_string());
    argv.extend(args.iter().cloned());
    argv
}

/// [`wrap_wsl_command`], optionally running the target at lowered Linux priority.
///
/// Needed because a Windows-host spawn of `wsl.exe` can only lower the priority of
/// `wsl.exe` itself (`BELOW_NORMAL_PRIORITY_CLASS`); the Linux process tree inside the VM
/// never sees it. With `low_priority`, `nice`/`ionice` run *inside* the distro instead.
/// The target is resolved to its full path first, since `nice` searches only the
/// distro's default `PATH`, which lacks `~/.cargo/bin`.
pub fn wrap_wsl_command_with_priority(
    distro: &str,
    linux_cwd: &Path,
    program: &str,
    args: &[String],
    low_priority: bool,
) -> (String, Vec<String>) {
    if !low_priority {
        return wrap_wsl_command(distro, linux_cwd, program, args);
    }
    let resolved_prog = resolve_wsl_program_path(distro, program).unwrap_or_else(|| program.to_string());
    let nice = resolve_wsl_program_path(distro, "nice");
    let ionice = resolve_wsl_program_path(distro, "ionice");
    let argv = prepend_linux_low_priority_args(nice.as_deref(), ionice.as_deref(), &resolved_prog, args);
    wrap_wsl_command(distro, linux_cwd, &argv[0], &argv[1..])
}

/// Whether `.wslconfig` caps the WSL2 VM's vCPUs (`[wsl2] processors=`).
///
/// Without that cap the VM may claim every logical CPU, and the host schedules its vCPUs
/// at normal priority no matter how the guest `nice`s its builds — so a full-parallel
/// `cargo test` competes head-on with foreground Windows apps (games stutter).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WslConfigAdvisory {
    /// `[wsl2] processors=<n>` is set.
    Capped { processors: usize },
    /// No `processors=` cap (or no `.wslconfig` at all).
    Uncapped { logical_cpus: usize, suggested_processors: usize },
}

impl WslConfigAdvisory {
    /// Human-facing hint for the uncapped case; `None` when already capped.
    pub fn hint(&self) -> Option<String> {
        match self {
            Self::Capped { .. } => None,
            Self::Uncapped { logical_cpus, suggested_processors } => Some(format!(
                "WSL2 may use all {logical_cpus} logical CPUs. To keep headroom for Windows apps, \
                 add `processors={suggested_processors}` under `[wsl2]` in %USERPROFILE%\\.wslconfig \
                 and run `wsl --shutdown`."
            )),
        }
    }
}

/// Parse `.wslconfig` text (`None` = file absent) into a [`WslConfigAdvisory`].
/// Only `processors` inside the `[wsl2]` section counts; `#`/`;` comments are ignored.
pub fn parse_wslconfig_advisory(content: Option<&str>, logical_cpus: usize) -> WslConfigAdvisory {
    let mut in_wsl2 = false;
    for raw in content.unwrap_or_default().lines() {
        let line = raw.split(['#', ';']).next().unwrap_or_default().trim();
        if let Some(section) = line.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            in_wsl2 = section.trim().eq_ignore_ascii_case("wsl2");
            continue;
        }
        if !in_wsl2 {
            continue;
        }
        if let Some((key, value)) = line.split_once('=') {
            if key.trim().eq_ignore_ascii_case("processors") {
                if let Ok(processors @ 1..) = value.trim().parse::<usize>() {
                    return WslConfigAdvisory::Capped { processors };
                }
            }
        }
    }
    let logical_cpus = logical_cpus.max(1);
    WslConfigAdvisory::Uncapped {
        logical_cpus,
        suggested_processors: (logical_cpus * 3 / 4).max(1),
    }
}

/// Read-only `.wslconfig` check for a workspace whose builds run inside WSL2: a WSL UNC
/// `repo_root` on Windows (`%USERPROFILE%\.wslconfig`), or any repo when running inside
/// WSL (`/mnt/c/Users/*/.wslconfig`). Returns `None` when builds don't run in WSL or the
/// Windows profile can't be located. Pure filesystem reads: never spawns, never writes.
pub fn detect_wslconfig_advisory(repo_root: &Path) -> Option<WslConfigAdvisory> {
    let logical_cpus = crate::team::logical_cpus();
    #[cfg(windows)]
    {
        if !is_wsl_unc_path(repo_root) {
            return None;
        }
        let profile = PathBuf::from(std::env::var_os("USERPROFILE")?);
        let content = crate::json_store::read_bounded_utf8(&profile.join(".wslconfig"), 8 * 1024 * 1024).ok();
        Some(parse_wslconfig_advisory(content.as_deref(), logical_cpus))
    }
    #[cfg(not(windows))]
    {
        let _ = repo_root;
        static CACHED: std::sync::OnceLock<Option<WslConfigAdvisory>> = std::sync::OnceLock::new();
        CACHED
            .get_or_init(|| {
                let in_wsl = std::env::var_os("WSL_DISTRO_NAME").is_some()
                    || std::fs::read_to_string("/proc/sys/kernel/osrelease")
                        .is_ok_and(|v| v.to_ascii_lowercase().contains("microsoft"));
                if !in_wsl {
                    return None;
                }
                // Multi-user hosts: any profile that caps counts, else report the uncapped state.
                // Changing `.wslconfig` requires `wsl --shutdown`, so caching once per process
                // avoids repeated slow `/mnt/c/Users/*` 9P directory scans.
                let capped = std::fs::read_dir("/mnt/c/Users")
                    .ok()?
                    .filter_map(|e| {
                        crate::json_store::read_bounded_utf8(
                            &e.ok()?.path().join(".wslconfig"),
                            8 * 1024 * 1024,
                        )
                        .ok()
                    })
                    .map(|content| parse_wslconfig_advisory(Some(&content), logical_cpus))
                    .find(|a| matches!(a, WslConfigAdvisory::Capped { .. }));
                Some(capped.unwrap_or_else(|| parse_wslconfig_advisory(None, logical_cpus)))
            })
            .clone()
    }
}

/// Construct a `std::process::Command` for `program` in `cwd` that automatically routes
/// through `wsl.exe -d <distro> --cd <linux_cwd> --exec <program>` when `cwd` is a Windows
/// WSL UNC path (`\\wsl.localhost\<distro>\...` or `\\wsl$\<distro>\...`).
pub fn wsl_aware_command(cwd: &Path, program: &str) -> std::process::Command {
    if let Some((distro, linux_cwd)) = parse_wsl_unc_path(cwd) {
        let resolved_prog = resolve_wsl_program_path(&distro, program).unwrap_or_else(|| program.to_string());
        let mut c = std::process::Command::new("wsl.exe");
        c.args([
            "-d",
            &distro,
            "--cd",
            &linux_cwd.to_string_lossy().replace('\\', "/"),
            "--exec",
            &resolved_prog,
        ]);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            c.creation_flags(0x08000000); // CREATE_NO_WINDOW
        }
        c
    } else {
        let mut c = std::process::Command::new(program);
        c.current_dir(cwd);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            c.creation_flags(0x08000000); // CREATE_NO_WINDOW
        }
        c
    }
}

/// Construct a `std::process::Command` for `git` in `cwd`, routing through `wsl.exe` when
/// `cwd` is a Windows WSL UNC path so git runs natively on ext4 instead of across 9P.
pub fn git_command(cwd: &Path) -> std::process::Command {
    wsl_aware_command(cwd, "git")
}

/// Build a `std::process::Command` that runs a POSIX `sh -c <script> sh <args...>`
/// inside `linux_cwd` for a WSL distribution.
///
/// On Windows, wraps via `wsl.exe -d <distro> --cd <linux_cwd> --exec sh -c ...`
/// with `CREATE_NO_WINDOW`. On non-Windows hosts (including Linux unit tests that
/// exercise WSL UNC flows locally), runs `sh` directly in `linux_cwd`.
pub fn wsl_sh_script_command(
    distro: &str,
    linux_cwd: &Path,
    script: &str,
    args: &[&str],
) -> std::process::Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let mut c = std::process::Command::new("wsl.exe");
        c.args([
            "-d",
            distro,
            "--cd",
            &linux_cwd.to_string_lossy().replace('\\', "/"),
            "--exec",
            "sh",
            "-c",
            script,
            "sh",
        ]);
        c.args(args);
        c.creation_flags(0x08000000); // CREATE_NO_WINDOW
        c
    }
    #[cfg(not(windows))]
    {
        let _ = distro;
        let mut c = std::process::Command::new("sh");
        c.current_dir(linux_cwd).args(["-c", script, "sh"]);
        c.args(args);
        c
    }
}

/// Build the `wsl.exe` command and argument vector to launch a Linux-native `hadron-gluon`
/// daemon inside `distro` on `linux_field_path`.
pub fn build_wsl_gluon_command(
    distro: &str,
    linux_field_path: &Path,
    linux_gluon_bin: &str,
) -> (String, Vec<String>) {
    (
        "wsl.exe".to_string(),
        vec![
            "-d".to_string(),
            distro.to_string(),
            "--".to_string(),
            linux_gluon_bin.to_string(),
            linux_field_path.to_string_lossy().replace('\\', "/"),
        ],
    )
}

/// Probe whether a Linux-native `hadron-gluon` binary is installed inside `distro` and
/// opted into via `HADRON_WSL_GLUON=1` (`true`).
///
/// By default on Windows, `hadron.exe` runs its own shipped sibling `hadron-gluon.exe`
/// so it uses the Windows Credential Manager keyring, Windows host CLIs, and the exact
/// same release version as `hadron.exe` rather than an unauthenticated or stale Linux
/// binary inside WSL.
pub fn probe_wsl_gluon_binary(distro: &str) -> Option<String> {
    if !matches!(
        std::env::var("HADRON_WSL_GLUON").as_deref(),
        Ok("1" | "true" | "TRUE")
    ) {
        let _ = distro;
        return None;
    }
    #[cfg(windows)]
    {
        resolve_wsl_program_path(distro, "hadron-gluon")
            .filter(|p| p.starts_with('/') && !p.starts_with("/mnt/"))
    }
    #[cfg(not(windows))]
    {
        let _ = distro;
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prepend_linux_low_priority_args_handles_each_tool_combination() {
        let args = vec!["test".to_string(), "--workspace".to_string()];
        assert_eq!(
            prepend_linux_low_priority_args(Some("/usr/bin/nice"), Some("/usr/bin/ionice"), "/c/cargo", &args),
            ["/usr/bin/nice", "-n", "10", "/usr/bin/ionice", "-c3", "/c/cargo", "test", "--workspace"]
        );
        assert_eq!(
            prepend_linux_low_priority_args(Some("nice"), None, "cargo", &args),
            ["nice", "-n", "10", "cargo", "test", "--workspace"]
        );
        assert_eq!(
            prepend_linux_low_priority_args(None, Some("ionice"), "cargo", &[]),
            ["ionice", "-c3", "cargo"]
        );
        assert_eq!(prepend_linux_low_priority_args(None, None, "cargo", &args), ["cargo", "test", "--workspace"]);
    }

    #[test]
    #[cfg(not(windows))] // on Windows `nice`/`ionice` are probed in a real distro
    fn wrap_wsl_command_with_priority_prefixes_only_when_low_priority() {
        let cwd = Path::new("/home/u/repo");
        let args = vec!["test".to_string()];
        let (prog, plain) = wrap_wsl_command_with_priority("Ubuntu", cwd, "/bin/cargo", &args, false);
        assert_eq!(prog, "wsl.exe");
        assert_eq!(plain, wrap_wsl_command("Ubuntu", cwd, "/bin/cargo", &args).1);

        let (prog, low) = wrap_wsl_command_with_priority("Ubuntu", cwd, "/bin/cargo", &args, true);
        assert_eq!(prog, "wsl.exe");
        let exec_at = low.iter().position(|a| a == "--exec").expect("--exec present");
        let tail = &low[exec_at + 1..];
        assert!(tail[0].ends_with("nice"), "nice runs first: {low:?}");
        assert_eq!(&tail[1..3], ["-n", "10"]);
        assert!(tail[3].ends_with("ionice"), "then ionice: {low:?}");
        assert_eq!(&tail[4..], ["-c3", "/bin/cargo", "test"]);
    }

    #[test]
    fn parse_wslconfig_advisory_reads_wsl2_processors_only() {
        assert_eq!(
            parse_wslconfig_advisory(Some("[wsl2]\nmemory=24GB\nprocessors = 12 # cap\n"), 32),
            WslConfigAdvisory::Capped { processors: 12 }
        );
        assert_eq!(
            parse_wslconfig_advisory(Some("[WSL2]\r\nProcessors=4\r\n"), 32),
            WslConfigAdvisory::Capped { processors: 4 }
        );
        let uncapped = WslConfigAdvisory::Uncapped { logical_cpus: 32, suggested_processors: 24 };
        // The real host config this was found on: memory/swap only.
        assert_eq!(
            parse_wslconfig_advisory(Some("[wsl2]\nmemory=24GB\nswap=8GB\n\n[experimental]\nhostAddressLoopback=true\n"), 32),
            uncapped
        );
        assert_eq!(parse_wslconfig_advisory(None, 32), uncapped);
        assert_eq!(parse_wslconfig_advisory(Some("[experimental]\nprocessors=4\n"), 32), uncapped);
        assert_eq!(parse_wslconfig_advisory(Some("[wsl2]\n# processors=4\nprocessors=0\n"), 32), uncapped);
        assert_eq!(
            parse_wslconfig_advisory(None, 0),
            WslConfigAdvisory::Uncapped { logical_cpus: 1, suggested_processors: 1 }
        );
        assert!(uncapped.hint().is_some_and(|h| h.contains("processors=24")));
        assert_eq!(WslConfigAdvisory::Capped { processors: 4 }.hint(), None);
    }

    #[test]
    fn test_parse_wsl_unc_path_localhost() {
        let path = Path::new(r"\\wsl.localhost\Ubuntu\home\user\repo");
        let parsed = parse_wsl_unc_path(path);
        assert_eq!(
            parsed,
            Some(("Ubuntu".to_string(), PathBuf::from("/home/user/repo")))
        );

        // Forward-slash variant
        let forward = Path::new("//wsl.localhost/Ubuntu/home/user/repo");
        assert_eq!(
            parse_wsl_unc_path(forward),
            Some(("Ubuntu".to_string(), PathBuf::from("/home/user/repo")))
        );

        // Windows canonicalized verbatim UNC variants (`\\?\UNC\...`)
        let verbatim = Path::new(r"\\?\UNC\wsl.localhost\Ubuntu\home\user\repo");
        assert_eq!(
            parse_wsl_unc_path(verbatim),
            Some(("Ubuntu".to_string(), PathBuf::from("/home/user/repo")))
        );
        let verbatim_dollar = Path::new(r"\\?\UNC\wsl$\Debian\var\log");
        assert_eq!(
            parse_wsl_unc_path(verbatim_dollar),
            Some(("Debian".to_string(), PathBuf::from("/var/log")))
        );
    }

    #[test]
    fn test_parse_wsl_unc_dollar() {
        let path = Path::new(r"\\wsl$\Debian\var\log");
        let parsed = parse_wsl_unc_path(path);
        assert_eq!(
            parsed,
            Some(("Debian".to_string(), PathBuf::from("/var/log")))
        );

        // Forward-slash variant
        let forward = Path::new("//wsl$/Debian/var/log");
        assert_eq!(
            parse_wsl_unc_path(forward),
            Some(("Debian".to_string(), PathBuf::from("/var/log")))
        );
    }

    #[test]
    fn test_parse_non_wsl_paths() {
        assert_eq!(parse_wsl_unc_path(Path::new(r"C:\Users\user")), None);
        assert_eq!(parse_wsl_unc_path(Path::new("/home/user")), None);
        assert_eq!(parse_wsl_unc_path(Path::new(r"\\server\share\folder")), None);
        assert_eq!(parse_wsl_unc_path(Path::new(".")), None);

        assert!(!is_wsl_unc_path(Path::new(r"C:\Users\user")));
        assert!(is_wsl_unc_path(Path::new(r"\\wsl.localhost\Ubuntu\home\user")));
        assert!(is_wsl_unc_path(Path::new(r"\\?\UNC\wsl.localhost\Ubuntu\home\user")));
        assert!(is_wsl_unc_path(Path::new(r"\\wsl$\Debian\var\log")));

        // Verify list_installed_wsl_distros executes safely without panicking
        let _ = list_installed_wsl_distros();
    }

    #[test]
    fn test_parse_wsl_home_and_catalogue_path() {
        assert_eq!(
            parse_wsl_home_output("Ubuntu", b"/home/user\n"),
            PathBuf::from(r"\\wsl.localhost\Ubuntu\home\user")
        );
        assert_eq!(
            parse_wsl_home_output("Ubuntu", b""),
            PathBuf::from(r"\\wsl.localhost\Ubuntu\home")
        );
        assert_eq!(
            resolve_wsl_home_unc_path("NonExistentTestDistro"),
            PathBuf::from(r"\\wsl.localhost\NonExistentTestDistro\home")
        );

        let field = Path::new(r"\\wsl.localhost\Ubuntu\home\user\project");
        assert_eq!(
            wsl_catalogue_path_for_field(field),
            Some(PathBuf::from(
                r"\\wsl.localhost\Ubuntu\home\user\.hadron\team.json"
            ))
        );
        assert_eq!(
            wsl_themes_dir_for_field(field),
            Some(PathBuf::from(
                r"\\wsl.localhost\Ubuntu\home\user\.hadron\themes"
            ))
        );
        assert_eq!(
            wsl_skills_dir_for_field(field),
            Some(PathBuf::from(
                r"\\wsl.localhost\Ubuntu\home\user\.hadron\skills"
            ))
        );
        let verbatim_field = Path::new(r"\\?\UNC\wsl.localhost\Ubuntu\home\user\project");
        assert_eq!(
            wsl_catalogue_path_for_field(verbatim_field),
            Some(PathBuf::from(
                r"\\wsl.localhost\Ubuntu\home\user\.hadron\team.json"
            ))
        );
        assert_eq!(
            wsl_themes_dir_for_field(verbatim_field),
            Some(PathBuf::from(
                r"\\wsl.localhost\Ubuntu\home\user\.hadron\themes"
            ))
        );
        assert_eq!(
            wsl_skills_dir_for_field(verbatim_field),
            Some(PathBuf::from(
                r"\\wsl.localhost\Ubuntu\home\user\.hadron\skills"
            ))
        );
        assert_eq!(
            wsl_catalogue_path_for_field(Path::new(r"C:\Users\user\project")),
            None
        );
        assert_eq!(
            wsl_themes_dir_for_field(Path::new(r"C:\Users\user\project")),
            None
        );
        assert_eq!(
            wsl_skills_dir_for_field(Path::new(r"C:\Users\user\project")),
            None
        );
    }

    #[test]
    fn test_format_wsl_unc_path() {
        let formatted = format_wsl_unc_path("Ubuntu", Path::new("/home/user/repo"));
        assert_eq!(
            formatted,
            PathBuf::from(r"\\wsl.localhost\Ubuntu\home\user\repo")
        );

        // Round trip
        let parsed = parse_wsl_unc_path(&formatted).unwrap();
        assert_eq!(parsed.0, "Ubuntu");
        assert_eq!(parsed.1, PathBuf::from("/home/user/repo"));
    }

    #[test]
    fn test_wrap_wsl_command() {
        let (prog, args) = wrap_wsl_command(
            "Ubuntu",
            Path::new("/home/user"),
            "cargo",
            &["test".to_string()],
        );
        assert_eq!(prog, "wsl.exe");
        assert_eq!(
            args,
            vec![
                "-d".to_string(),
                "Ubuntu".to_string(),
                "--cd".to_string(),
                "/home/user".to_string(),
                "--exec".to_string(),
                "cargo".to_string(),
                "test".to_string(),
            ]
        );
    }

    #[test]
    fn test_strip_wsl_noise() {
        let noisy = "origin/main\r\nwsl: Failed to mount Z:\\, see dmesg for more details.\r\n";
        assert_eq!(strip_wsl_noise(noisy), "origin/main");

        let only_noise = "wsl: Failed to mount Z:\\, see dmesg for more details.\n";
        assert_eq!(strip_wsl_noise(only_noise), "");

        let status = " M src/main.rs\r\nwsl: Failed to mount Z:\\\r\n?? new.txt\n";
        assert_eq!(strip_wsl_noise(status), " M src/main.rs\n?? new.txt");

        let relay_noise = "<3>WSL (1234) ERROR: CreateProcessParseCommon:711: Failed to translate Z:\\\r\n/home/user/.local/bin/agy\r\n";
        assert_eq!(strip_wsl_noise(relay_noise), "/home/user/.local/bin/agy");
        assert_eq!(
            decode_wsl_output(relay_noise.as_bytes()),
            vec!["/home/user/.local/bin/agy"]
        );
    }

    #[test]
    fn test_decode_wsl_output_utf8_and_utf16le() {
        // UTF-8 sample
        let utf8_bytes = b"Ubuntu\r\nDebian\r\ndocker-desktop\r\n";
        let distros = decode_wsl_output(utf8_bytes);
        assert_eq!(distros, vec!["Ubuntu", "Debian", "docker-desktop"]);

        // UTF-16LE without BOM
        let utf16_str = "Ubuntu\r\nDebian\r\n";
        let mut utf16_bytes = Vec::new();
        for c in utf16_str.encode_utf16() {
            utf16_bytes.extend_from_slice(&c.to_le_bytes());
        }
        let distros_u16 = decode_wsl_output(&utf16_bytes);
        assert_eq!(distros_u16, vec!["Ubuntu", "Debian"]);
    }

    #[test]
    fn test_git_command_routes_wsl_unc_to_wsl_exe() {
        let unc = Path::new(r"\\wsl.localhost\Ubuntu\home\user\project");
        let cmd = git_command(unc);
        assert_eq!(cmd.get_program(), "wsl.exe");
        let args: Vec<_> = cmd.get_args().map(|a| a.to_string_lossy().into_owned()).collect();
        assert_eq!(
            args,
            vec!["-d", "Ubuntu", "--cd", "/home/user/project", "--exec", "git"]
        );

        let local = Path::new("/home/user/project");
        let local_cmd = git_command(local);
        assert_eq!(local_cmd.get_program(), "git");
        assert_eq!(local_cmd.get_current_dir(), Some(local));
    }

    #[test]
    fn test_decide_wsl_vs_host_and_user_path() {
        // When present in WSL, run in WSL
        assert!(decide_wsl_vs_host(true, true));
        assert!(decide_wsl_vs_host(true, false));
        // When NOT in WSL, but present on Windows host, run on Windows host
        assert!(!decide_wsl_vs_host(false, true));
        // When neither has it, default to WSL so the WSL error surfaces cleanly
        assert!(decide_wsl_vs_host(false, false));

        assert_eq!(
            infer_linux_home_from_path(Path::new("/home/user/project")),
            Some("/home/user".to_string())
        );
        assert_eq!(
            infer_linux_home_from_path(Path::new("/root/project")),
            Some("/root".to_string())
        );
        assert_eq!(infer_linux_home_from_path(Path::new("/var/log")), None);

        let path_env = wsl_user_path_env(Path::new("/home/user/project")).unwrap();
        assert!(path_env.contains("/home/user/.local/bin"));
        assert!(path_env.contains("/home/user/.cargo/bin"));
        assert!(path_env.contains("/home/user/.gemini/antigravity-cli/bin"));

        assert!(is_windows_host_path(
            r"C:\Users\Komputer\.hadron/bridges/agy/venv/Scripts/python.exe"
        ));
        assert!(is_windows_host_path(r"\\server\share\tool.exe"));
        assert!(is_windows_host_path("powershell.exe"));
        assert!(is_windows_host_path("cmd.exe"));
        assert!(!is_windows_host_path("npx"));
        assert!(!is_windows_host_path("agy"));
        assert!(!is_windows_host_path("/home/user/.hadron/bridges/agy/venv/bin/python"));
        assert!(!should_run_in_wsl(
            "Ubuntu-24.04",
            r"C:\Users\Komputer\.hadron/bridges/agy/venv/Scripts/python.exe"
        ));
        assert!(should_run_in_wsl("Ubuntu", "agy"));
        assert!(should_run_in_wsl("Ubuntu", "claude"));
    }

    #[test]
    fn test_build_wsl_gluon_command_and_parse_which() {
        let (prog, args) = build_wsl_gluon_command(
            "Ubuntu-24.04",
            Path::new("/home/jake/dev/hadron/.hadron/field.jsonl"),
            "/home/jake/.local/bin/hadron-gluon",
        );
        assert_eq!(prog, "wsl.exe");
        assert_eq!(
            args,
            vec![
                "-d",
                "Ubuntu-24.04",
                "--",
                "/home/jake/.local/bin/hadron-gluon",
                "/home/jake/dev/hadron/.hadron/field.jsonl",
            ]
        );

        assert_eq!(
            windows_drive_to_wsl_mnt(Path::new(
                r"C:\Users\Komputer\AppData\Local\Programs\Hadron\hadron-forge-mcp.exe"
            )),
            Some(PathBuf::from(
                "/mnt/c/Users/Komputer/AppData/Local/Programs/Hadron/hadron-forge-mcp.exe"
            ))
        );
        assert_eq!(
            windows_drive_to_wsl_mnt(Path::new("/home/jake/.local/bin/hadron-forge-mcp")),
            None
        );
    }

    #[test]
    fn wsl_probe_caches_skip_persistence_on_timeout_and_recover_from_poison() {
        use std::collections::HashMap;
        use std::sync::{Mutex, OnceLock};

        // Slot cache (`list_installed_wsl_distros`): timeout does not poison cache with empty list.
        let slot: Mutex<Option<Vec<String>>> = Mutex::new(None);
        let mut calls = 0usize;
        let first = get_or_probe_slot(&slot, || {
            calls += 1;
            (Vec::new(), true)
        });
        assert!(first.is_empty());
        assert_eq!(calls, 1);

        let second = get_or_probe_slot(&slot, || {
            calls += 1;
            (vec!["Ubuntu".to_string()], false)
        });
        assert_eq!(second, vec!["Ubuntu"]);
        assert_eq!(calls, 2);

        let third = get_or_probe_slot(&slot, || {
            calls += 1;
            (vec!["ShouldNotRun".to_string()], false)
        });
        assert_eq!(third, vec!["Ubuntu"]);
        assert_eq!(calls, 2);

        // Poison resilience on the slot cache.
        let poisoned_slot: Mutex<Option<Vec<String>>> = Mutex::new(None);
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            if let Ok(_guard) = poisoned_slot.lock() {
                panic!("simulate mutex poison");
            }
        }));
        assert!(poisoned_slot.is_poisoned());
        let recovered = get_or_probe_slot(&poisoned_slot, || (vec!["Debian".to_string()], false));
        assert_eq!(recovered, vec!["Debian"]);

        // Map cache (`resolve_wsl_program_path_probe` / `should_run_in_wsl`): timeout does not cache.
        let map: OnceLock<Mutex<HashMap<(String, String), bool>>> = OnceLock::new();
        let key = ("Ubuntu".to_string(), "agy".to_string());
        let mut route_calls = 0usize;
        let (r1, t1) = get_or_probe_map(&map, key.clone(), || {
            route_calls += 1;
            (false, true)
        });
        assert_eq!((r1, t1), (false, true));
        assert_eq!(route_calls, 1);

        let (r2, t2) = get_or_probe_map(&map, key.clone(), || {
            route_calls += 1;
            (true, false)
        });
        assert_eq!((r2, t2), (true, false));
        assert_eq!(route_calls, 2);

        let (r3, t3) = get_or_probe_map(&map, key, || {
            route_calls += 1;
            (false, false)
        });
        assert_eq!((r3, t3), (true, false));
        assert_eq!(route_calls, 2);

        // Definitive negative results (`(false, false)`) are cached too so absent tools
        // like `bwrap` do not repeatedly spawn `wsl.exe`.
        let bwrap_map: OnceLock<Mutex<HashMap<String, bool>>> = OnceLock::new();
        let mut bwrap_calls = 0usize;
        let (b1, bt1) = get_or_probe_map(&bwrap_map, "Ubuntu".to_string(), || {
            bwrap_calls += 1;
            (false, false)
        });
        assert_eq!((b1, bt1), (false, false));
        assert_eq!(bwrap_calls, 1);

        let (b2, bt2) = get_or_probe_map(&bwrap_map, "Ubuntu".to_string(), || {
            bwrap_calls += 1;
            (true, false)
        });
        assert_eq!((b2, bt2), (false, false));
        assert_eq!(bwrap_calls, 1);
    }

    #[test]
    fn wsl_bin_dirs_are_ssot_across_probe_script_and_path_env() {
        let export = wsl_shell_path_export();
        let script = wsl_program_probe_script();
        let expected_path = WSL_USER_BIN_DIRS
            .iter()
            .map(|dir| format!("$HOME/{dir}"))
            .chain(WSL_SYSTEM_BIN_DIRS.iter().map(|dir| (*dir).to_string()))
            .collect::<Vec<_>>()
            .join(":");
        assert!(
            export.contains(&format!("export PATH=\"${{NVM_BIN:+$NVM_BIN:}}{expected_path}:$PATH\"")),
            "shell path export drifted from WSL_USER_BIN_DIRS/WSL_SYSTEM_BIN_DIRS: {export}"
        );
        assert_eq!(script, format!("{export}; command -v \"$1\""));

        let path_env = wsl_user_path_env(Path::new("/home/user/project")).unwrap();
        assert_eq!(path_env, wsl_path_env_for_home("/home/user"));
        assert_eq!(path_env, wsl_path_env_for_home("/home/user/"));
        let expected_env_suffix = WSL_USER_BIN_DIRS
            .iter()
            .map(|dir| format!("/home/user/{dir}"))
            .chain(WSL_SYSTEM_BIN_DIRS.iter().map(|dir| (*dir).to_string()))
            .collect::<Vec<_>>()
            .join(":");
        assert!(
            path_env.ends_with(&expected_env_suffix),
            "wsl_user_path_env drifted from WSL_USER_BIN_DIRS: {path_env}"
        );
    }

    #[test]
    fn test_wsl_sh_script_command_builds_expected_invocation() {
        let dir = tempfile::tempdir().unwrap();
        let script = r#"printf '%s:%s' "$1" "$2""#;
        let cmd = wsl_sh_script_command("Ubuntu", dir.path(), script, &["alpha", "beta"]);
        let args: Vec<String> = cmd
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        #[cfg(windows)]
        {
            assert_eq!(cmd.get_program(), "wsl.exe");
            let cwd_fwd = dir.path().to_string_lossy().replace('\\', "/");
            assert_eq!(
                args,
                vec![
                    "-d",
                    "Ubuntu",
                    "--cd",
                    &cwd_fwd,
                    "--exec",
                    "sh",
                    "-c",
                    script,
                    "sh",
                    "alpha",
                    "beta",
                ]
            );
        }
        #[cfg(not(windows))]
        {
            assert_eq!(cmd.get_program(), "sh");
            assert_eq!(cmd.get_current_dir(), Some(dir.path()));
            assert_eq!(args, vec!["-c", script, "sh", "alpha", "beta"]);
            let out = crate::sys::process::run_bounded(
                cmd,
                std::time::Duration::from_secs(5),
                "test-wsl-sh-script",
            )
            .unwrap();
            assert!(out.success());
            assert_eq!(String::from_utf8_lossy(&out.stdout), "alpha:beta");
        }
    }
}
