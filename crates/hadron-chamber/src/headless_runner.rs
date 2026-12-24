use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use hadron_lattice::io::{append_event, read_events};
use hadron_lattice::term::{self, Source};
use hadron_lattice::{Actor, AttentionUrgency, Event, Kind, Severity, Ulid};
use serde::Serialize;

/// High-level actions parsed from CLI arguments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CliAction {
    Version,
    Help,
    Init,
    Update { version: Option<String> },
    Batch(HeadlessCommand),
    AuditDiff(Vec<String>),
    Rules(Vec<String>),
    Hook(Vec<String>),
    Eval(Vec<String>),
    Cli(Vec<String>),
    Mcp(Vec<String>),
    LaunchChamber,
}

/// Parses CLI arguments into a `CliAction`.
pub fn parse_cli_action(args: &[String]) -> CliAction {
    if args.len() < 2 {
        return CliAction::LaunchChamber;
    }
    match args[1].as_str() {
        "-V" | "--version" => CliAction::Version,
        "-h" | "--help" => CliAction::Help,
        "init" | "--init" => CliAction::Init,
        "update" => {
            let mut version = None;
            let mut iter = args[2..].iter();
            while let Some(arg) = iter.next() {
                if arg == "--version" || arg == "-v" {
                    if let Some(val) = iter.next() {
                        version = Some(val.trim_start_matches('v').to_string());
                    }
                } else if arg == "--latest" {
                    version = None;
                } else if !arg.starts_with("--") {
                    version = Some(arg.trim_start_matches('v').to_string());
                }
            }
            CliAction::Update { version }
        }
        "run" | "ci" => {
            if let Some(cmd) = parse_headless_command(args) {
                CliAction::Batch(cmd)
            } else {
                CliAction::Help
            }
        }
        "audit-diff" => CliAction::AuditDiff(args[2..].to_vec()),
        "rules" => CliAction::Rules(args[2..].to_vec()),
        "hook" => CliAction::Hook(args[2..].to_vec()),
        "eval" => CliAction::Eval(args[2..].to_vec()),
        "cli" => CliAction::Cli(args[2..].to_vec()),
        "mcp" => CliAction::Mcp(args[2..].to_vec()),
        _ => CliAction::LaunchChamber,
    }
}

/// Formats top-level CLI help text.
pub fn format_help() -> String {
    let version = env!("CARGO_PKG_VERSION");
    format!(
        "Hadron {version}\n\
         A desktop chamber for orchestrating a swarm of AI coding agents across isolated git worktrees\n\n\
         USAGE:\n\
         \x20   hadron [OPTIONS] [FIELD_PATH]\n\
         \x20   hadron <SUBCOMMAND>\n\n\
         OPTIONS:\n\
         \x20   -h, --help       Print help information\n\
         \x20   -V, --version    Print version information\n\
         \x20   --no-daemon      Attach to an already-running gluon daemon without auto-spawning one\n\n\
         SUBCOMMANDS:\n\
         \x20   init                        Initialize Git repository and auto-discover Quark roster\n\
         \x20   run [FLAGS] <prompt>        Submit a headless swarm turn (`--wait`, `--timeout <secs>`, `--repo <path>`, `--json`)\n\
         \x20   ci [FLAGS] <plan>           Run autonomous headless CI plan (`--plan <path>`, `--wait`, `--timeout <secs>`, `--repo <path>`, `--json`)\n\
         \x20   audit-diff [FLAGS]          Run fail-closed static diff audit (`--base <ref>`, `--staged`, `--working-tree`, `--commit <rev>`, `--format <markdown|json|github|sarif>`, `--strict`, `--repo <path>`)\n\
         \x20   rules [ACTION] [FLAGS]      Manage and test `.hadron/rules.json` gate rules (`list`, `init <preset>`, `validate`, `test`, `--strict`, `--repo <path>`, `--json`)\n\
         \x20   hook <ACTION> [FLAGS]       Manage Git audit hooks (`install`, `uninstall`, `status`, `--pre-commit`, `--pre-push`, `--all`, `--strict`, `--force`, `--repo <path>`, `--json`)\n\
         \x20   eval [FIELD] [FLAGS]        Evaluate trajectory metrics from `field.jsonl` (`--recent <N>`, `--baseline <path>`, `--team <path>`, `--json`)\n\
         \x20   cli [ACTION] [FLAGS]        Check or update CLI quark binaries (`status`, `update [<id>|all]`, `--repo <path>`, `--team <path>`, `--json`)\n\
         \x20   mcp [FIELD] [FLAGS]         Run stdio MCP bridge to the running gluon daemon (`--field <path>`)\n\
         \x20   update [--version <v>]      Self-update to latest or specific release version\n"
    )
}

/// Prints top-level CLI help text.
pub fn print_help() {
    print!("{}", format_help());
}

/// The numeric components of a `v`-prefixed release tag, or `None` for anything else.
///
/// **This repo's tags are not all releases.** `/abandon` writes an archive ref for every
/// branch it discards (`archive/<slug>`, see the branch-deletion invariant), and there
/// are several already. Without this filter, one `git push --tags` would make the update
/// pill offer "update to version archive/cli-agy-auto-update-20260727" and a click would
/// run `cargo install` against whatever `main` happened to be.
///
/// Returning the components rather than the string is what lets the caller order them
/// NUMERICALLY: `git ls-remote` sorts its output lexicographically, under which
/// `v0.10.0` sorts before `v0.9.0`, so "the last line" is not "the newest release".
pub(crate) fn release_version(tag: &str) -> Option<Vec<u64>> {
    // `git ls-remote` emits a peeled `refs/tags/v1.0^{}` line beside each annotated tag.
    let tag = tag.strip_suffix("^{}").unwrap_or(tag);
    let rest = tag.strip_prefix('v')?;
    let parts: Vec<u64> = rest.split('.').map(|p| p.parse().ok()).collect::<Option<_>>()?;
    (!parts.is_empty()).then_some(parts)
}

/// Validates that a version string contains only safe semver characters.
pub fn validate_version_string(v: &str) -> Result<&str, String> {
    let clean = v.trim_start_matches('v');
    if clean.is_empty() || clean.len() > 64 {
        return Err("Version string must not be empty or excessively long".into());
    }
    if !clean
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')
    {
        return Err(format!("Invalid characters in version string: '{v}'"));
    }
    Ok(v)
}

/// Base `cargo install` command vector (SSOT shared with `app::update`).
pub const CARGO_INSTALL_ARGV: &[&str] = &[
    "cargo",
    "install",
    "--locked",
    "--git",
    "https://github.com/s0lda/hadron.git",
    "hadron",
];

const _: () = assert!(CARGO_INSTALL_ARGV.len() >= 2);

/// Disk-backed update directory (`~/.hadron/update/`), off tmpfs.
pub fn update_dir() -> Option<PathBuf> {
    Some(hadron_lattice::user_hadron_dir()?.join("update"))
}

/// Disk-backed Cargo build directory (`~/.hadron/update/build`), preventing tmpfs exhaustion.
pub fn update_build_dir() -> Option<PathBuf> {
    Some(update_dir()?.join("build"))
}

/// Builds the full `cargo install` argument vector with optional `--tag` and `--target-dir`
/// placed strictly before the final package spec (SSOT shared between CLI and GUI updaters).
pub fn cargo_install_argv(tag: Option<&str>, build_dir: Option<&Path>) -> Vec<String> {
    let mut argv: Vec<String> = Vec::with_capacity(CARGO_INSTALL_ARGV.len() + 4);
    if let Some((pkg, head)) = CARGO_INSTALL_ARGV.split_last() {
        argv.extend(head.iter().map(|s| (*s).to_string()));
        if let Some(t) = tag {
            argv.push("--tag".into());
            argv.push(t.into());
        }
        if let Some(dir) = build_dir {
            argv.push("--target-dir".into());
            argv.push(dir.to_string_lossy().into_owned());
        }
        argv.push((*pkg).to_string());
    }
    argv
}

/// Builds `(tag_pinned_url, main_fallback_url)` for fetching `install.sh` / `install.ps1`.
pub fn installer_script_urls(clean_version: &str, script_filename: &str) -> (String, String) {
    let clean = clean_version.trim_start_matches('v');
    (
        format!("https://raw.githubusercontent.com/s0lda/hadron/v{clean}/{script_filename}"),
        installer_main_url(script_filename),
    )
}

/// Builds the default `main` raw URL for fetching `install.sh` / `install.ps1`.
pub fn installer_main_url(script_filename: &str) -> String {
    format!("https://raw.githubusercontent.com/s0lda/hadron/main/{script_filename}")
}

/// Suppresses the transient console window on Windows for background subprocesses.
pub(crate) fn hide_console_window(cmd: &mut std::process::Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000); // CREATE_NO_WINDOW
    }
    #[cfg(not(windows))]
    {
        let _ = cmd;
    }
}

/// Builds the base bounded `curl` command with null stdin and hidden Windows console.
fn base_curl_command() -> std::process::Command {
    let mut cmd = std::process::Command::new("curl");
    cmd.stdin(std::process::Stdio::null());
    hide_console_window(&mut cmd);
    cmd
}

/// Hard wall-clock deadline for GitHub Release asset `curl -fsIL` readiness probes
/// (SSOT shared with `app::update`).
pub(crate) const RELEASE_READY_PROBE_DEADLINE: Duration = Duration::from_secs(20);

/// Builds the bounded, retrying `curl` command used to download `install.sh` / `install.ps1`.
pub fn build_installer_curl_command(url: &str, script_path: &Path) -> std::process::Command {
    let mut curl_cmd = base_curl_command();
    curl_cmd
        .args([
            "-fsSL",
            "--retry",
            "2",
            "--connect-timeout",
            "10",
            "--max-time",
            "30",
            "-w",
            "%{http_code}",
            url,
            "-o",
        ])
        .arg(script_path);
    curl_cmd
}

/// Builds the bounded `curl -fsIL` HEAD probe command used to check GitHub Release asset
/// readiness (SSOT shared with `app::update`).
pub(crate) fn build_curl_head_probe_command(url: &str) -> std::process::Command {
    let mut cmd = base_curl_command();
    cmd.args([
        "-fsIL",
        "--connect-timeout",
        "10",
        "--max-time",
        "15",
        url,
    ]);
    cmd
}

/// Probes `url` with a bounded `curl -fsIL` HEAD request, returning `true` only on success.
pub(crate) fn probe_url_head_ready(url: &str, deadline: Duration) -> bool {
    let cmd = build_curl_head_probe_command(url);
    hadron_forge::exec::run_bounded(cmd, deadline, "curl release probe")
        .is_ok_and(|o| !o.timed_out && o.success())
}

/// Returns `true` when `curl -w %{http_code}` reported HTTP 404.
pub fn is_curl_404(out: &std::process::Output) -> bool {
    let code = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    code.trim() == "404" || stderr.contains("404")
}

const INSTALLER_FETCH_DEADLINE: std::time::Duration = std::time::Duration::from_secs(30);

pub(crate) fn bounded_output_to_process_output(
    out: hadron_forge::exec::BoundedOutput,
) -> std::process::Output {
    #[cfg(unix)]
    let status = {
        use std::os::unix::process::ExitStatusExt;
        match out.code {
            Some(c) if !out.timed_out => std::process::ExitStatus::from_raw((c & 0xff) << 8),
            _ => std::process::ExitStatus::from_raw(9),
        }
    };
    #[cfg(windows)]
    let status = {
        use std::os::windows::process::ExitStatusExt;
        let code = if out.timed_out { 1 } else { out.code.unwrap_or(1) };
        std::process::ExitStatus::from_raw(code as u32)
    };
    std::process::Output {
        status,
        stdout: out.stdout,
        stderr: out.stderr,
    }
}

/// Detected installation method of the running Hadron process (SSOT shared by CLI and GUI updaters).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstallMethod {
    Cargo,
    Homebrew,
    Binary,
}

/// Guidance message returned when Hadron is managed by Homebrew.
pub const HOMEBREW_UPDATE_GUIDANCE: &str =
    "Hadron was installed via Homebrew. Run `brew upgrade hadron` to update.";

/// Detects how Hadron was installed based on executable path.
pub fn detect_install_method_from_path(path: &Path) -> InstallMethod {
    let path_str = path.to_string_lossy();
    if path_str.contains(".cargo") {
        InstallMethod::Cargo
    } else if path_str.contains("/opt/homebrew/") || path_str.contains("/usr/local/Cellar/") {
        InstallMethod::Homebrew
    } else {
        InstallMethod::Binary
    }
}

#[cfg(any(windows, test))]
const WINDOWS_BINARIES: &[&str] = &[
    "hadron.exe",
    "hadron-chamber.exe",
    "hadron-gluon.exe",
    "hadron-forge-mcp.exe",
];

/// Renames running Windows executables to `*.old` before an in-place update so NTFS
/// file locks do not block overwriting binaries (`Windows In-Place Executable Replacement`).
#[cfg(any(windows, test))]
pub(crate) fn prepare_windows_bin_overwrite_in(bin_dir: &Path) {
    for name in WINDOWS_BINARIES {
        let bin_path = bin_dir.join(name);
        if bin_path.exists() {
            let mut old_path = bin_dir.join(format!("{name}.old"));
            if old_path.exists() && std::fs::remove_file(&old_path).is_err() {
                old_path = bin_dir.join(format!("{name}.old.{}", std::process::id()));
                if old_path.exists() {
                    if let Err(err) = std::fs::remove_file(&old_path) {
                        eprintln!(
                            "Warning: could not remove stale backup {}: {err}",
                            old_path.display()
                        );
                    }
                }
            }
            if let Err(err) = std::fs::rename(&bin_path, &old_path) {
                eprintln!(
                    "Warning: could not rename {} to {}: {err}",
                    bin_path.display(),
                    old_path.display()
                );
            }
        }
    }
}

/// Rolls back renamed `*.old` Windows executables if an update failed before writing replacements.
#[cfg(any(windows, test))]
pub(crate) fn restore_windows_bin_if_missing_in(bin_dir: &Path) {
    for name in WINDOWS_BINARIES {
        let bin_path = bin_dir.join(name);
        if !bin_path.exists() {
            let pid_old = bin_dir.join(format!("{name}.old.{}", std::process::id()));
            let plain_old = bin_dir.join(format!("{name}.old"));
            let restore_src = if pid_old.exists() {
                Some(pid_old)
            } else if plain_old.exists() {
                Some(plain_old)
            } else {
                None
            };
            if let Some(src) = restore_src {
                if let Err(err) = std::fs::rename(&src, &bin_path) {
                    eprintln!(
                        "Warning: could not restore {} from {}: {err}",
                        bin_path.display(),
                        src.display()
                    );
                }
            }
        }
    }
}

#[cfg(windows)]
pub(crate) fn prepare_windows_cargo_bin_overwrite() -> Option<PathBuf> {
    let cargo_bin = std::env::var("CARGO_HOME")
        .map(PathBuf::from)
        .ok()
        .or_else(|| {
            std::env::var("USERPROFILE")
                .map(PathBuf::from)
                .ok()
                .map(|p| p.join(".cargo"))
        })
        .map(|p| p.join("bin"));

    if let Some(ref dir) = cargo_bin {
        prepare_windows_bin_overwrite_in(dir);
    }
    cargo_bin
}

/// Structured failure details returned when downloading the installer script fails.
pub(crate) struct InstallerFetchFailure {
    pub command: String,
    pub output: std::process::Output,
    pub fallback_note: Option<String>,
}

/// Error returned by [`download_installer_script`].
pub(crate) enum FetchInstallerError {
    Io(std::io::Error),
    CommandFailed(InstallerFetchFailure),
}

/// Downloads an installer script using the shared bounded/retrying `curl` command.
pub fn fetch_installer_script(
    url: &str,
    script_path: &Path,
) -> std::io::Result<(String, std::process::Output)> {
    let curl_cmd = build_installer_curl_command(url, script_path);
    let shown = format!("{curl_cmd:?}");
    let out = hadron_forge::exec::run_bounded(curl_cmd, INSTALLER_FETCH_DEADLINE, "curl installer")?;
    Ok((shown, bounded_output_to_process_output(out)))
}

/// Downloads `install.sh` / `install.ps1` pinned to `target_version` (with 404 fallback to
/// `main`) or directly from `main` when `target_version` is `None`.
/// Returns an optional fallback note when the tagged fetch returned 404 and fell back to `main`.
pub(crate) fn download_installer_script(
    target_version: Option<&str>,
    script_filename: &str,
    script_path: &Path,
) -> Result<Option<String>, FetchInstallerError> {
    if let Some(v) = target_version {
        let (tagged_url, fallback_url) =
            installer_script_urls(v.trim_start_matches('v'), script_filename);
        match fetch_installer_script(&tagged_url, script_path) {
            Ok((_, ref o)) if o.status.success() => Ok(None),
            Ok((_, o)) if is_curl_404(&o) => {
                let note = format!(
                    "Note: tag-pinned installer {tagged_url} returned 404; falling back to {fallback_url}"
                );
                eprintln!("hadron-chamber: {note}");
                match fetch_installer_script(&fallback_url, script_path) {
                    Ok((_, ref fb_out)) if fb_out.status.success() => Ok(Some(note)),
                    Ok((fb_shown, fb_out)) => Err(FetchInstallerError::CommandFailed(
                        InstallerFetchFailure {
                            command: fb_shown,
                            output: fb_out,
                            fallback_note: Some(note),
                        },
                    )),
                    Err(e) => Err(FetchInstallerError::Io(e)),
                }
            }
            Ok((curl_shown, o)) => Err(FetchInstallerError::CommandFailed(
                InstallerFetchFailure {
                    command: curl_shown,
                    output: o,
                    fallback_note: None,
                },
            )),
            Err(e) => Err(FetchInstallerError::Io(e)),
        }
    } else {
        let url = installer_main_url(script_filename);
        match fetch_installer_script(&url, script_path) {
            Ok((_, ref o)) if o.status.success() => Ok(None),
            Ok((curl_shown, o)) => Err(FetchInstallerError::CommandFailed(
                InstallerFetchFailure {
                    command: curl_shown,
                    output: o,
                    fallback_note: None,
                },
            )),
            Err(e) => Err(FetchInstallerError::Io(e)),
        }
    }
}

/// Builds the platform installer execution command (`powershell.exe` on Windows, `sh` on Unix)
/// with nulled stdin and hidden Windows console (SSOT shared by CLI and GUI updaters).
pub(crate) fn build_installer_exec_command(
    script_path: &Path,
    target_version: Option<&str>,
    install_dir: &Path,
) -> std::process::Command {
    let mut cmd = if cfg!(windows) {
        let mut c = crate::sys::hidden_powershell_base_command();
        c.args(["-ExecutionPolicy", "Bypass", "-File"]);
        c.arg(script_path);
        if let Some(v) = target_version {
            c.args(["-Version", v]);
        }
        c.args(["-InstallDir", &install_dir.to_string_lossy(), "-NoShortcut"]);
        c
    } else {
        let mut c = std::process::Command::new("sh");
        c.arg(script_path);
        if let Some(v) = target_version {
            c.args(["--version", v]);
        }
        c.args(["-b", &install_dir.to_string_lossy()]);
        c
    };
    cmd.stdin(std::process::Stdio::null());
    hide_console_window(&mut cmd);
    cmd
}

/// Hard wall-clock deadline for `cargo install` self-updates (SSOT shared with `app::update`).
pub(crate) const CARGO_INSTALL_DEADLINE: Duration = Duration::from_secs(30 * 60);

/// Hard wall-clock deadline for running `install.sh` / `install.ps1` binary self-updates
/// (SSOT shared with `app::update`).
pub(crate) const BINARY_INSTALL_DEADLINE: Duration = Duration::from_secs(5 * 60);

/// Formats the outcome of a `run_bounded` CLI self-update subprocess into `Result<(), String>`.
pub(crate) fn format_bounded_update_outcome(
    label: &str,
    out: &hadron_forge::exec::BoundedOutput,
) -> Result<(), String> {
    if !out.timed_out && out.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&out.stderr);
    let tail: Vec<&str> = stderr
        .lines()
        .rev()
        .take(5)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    let tail_str = tail.join("\n");
    if out.timed_out {
        if tail_str.trim().is_empty() {
            Err(format!("{label} timed out"))
        } else {
            Err(format!("{label} timed out: {}", tail_str.trim()))
        }
    } else {
        let code_str = out
            .code
            .map(|c| format!("exit code {c}"))
            .unwrap_or_else(|| "terminated by signal".to_string());
        if tail_str.trim().is_empty() {
            Err(format!("{label} failed with {code_str}"))
        } else {
            Err(format!("{label} failed with {code_str}:\n{}", tail_str.trim()))
        }
    }
}

/// Runs self-update from the CLI.
pub fn run_cli_update(target_version: Option<&str>) -> Result<(), String> {
    if let Some(v) = target_version {
        validate_version_string(v)?;
    }
    term::info(
        Source::Chamber,
        &format!(
            "Hadron Updater: Preparing update (target: {})...",
            target_version.unwrap_or("latest")
        ),
    );

    let exe = std::env::current_exe().map_err(|e| format!("Cannot locate current binary: {e}"))?;
    match detect_install_method_from_path(&exe) {
        InstallMethod::Homebrew => Err(HOMEBREW_UPDATE_GUIDANCE.into()),
        InstallMethod::Cargo => {
            #[cfg(windows)]
            let cargo_bin = prepare_windows_cargo_bin_overwrite();

            let tag = target_version.map(|v| format!("v{}", v.trim_start_matches('v')));
            let argv = cargo_install_argv(tag.as_deref(), update_build_dir().as_deref());
            let mut cmd = std::process::Command::new(&argv[0]);
            cmd.args(&argv[1..])
                .stdin(std::process::Stdio::null())
                .env("GIT_TERMINAL_PROMPT", "0");
            term::info(Source::Chamber, &format!("Executing cargo: {:?}", cmd));
            let res = hadron_forge::exec::run_bounded(cmd, CARGO_INSTALL_DEADLINE, "cargo install");

            #[cfg(windows)]
            if !matches!(&res, Ok(o) if !o.timed_out && o.success()) {
                if let Some(ref dir) = cargo_bin {
                    restore_windows_bin_if_missing_in(dir);
                }
            }

            let out = res.map_err(|e| format!("Failed to run cargo: {e}"))?;
            format_bounded_update_outcome("Cargo install", &out)?;
            term::info(Source::Chamber, "Hadron updated successfully via Cargo.");
            Ok(())
        }
        InstallMethod::Binary => {
            let parent = exe
                .parent()
                .ok_or_else(|| "Failed to resolve binary directory".to_string())?;
            let update_dir =
                update_dir().unwrap_or_else(|| std::env::temp_dir().join("hadron-update"));
            std::fs::create_dir_all(&update_dir)
                .map_err(|e| format!("Failed to create update directory: {e}"))?;

            let script_filename = if cfg!(windows) {
                "install.ps1"
            } else {
                "install.sh"
            };
            let script_path = update_dir.join(script_filename);

            term::info(Source::Chamber, "Downloading installer script...");
            match download_installer_script(target_version, script_filename, &script_path) {
                Ok(Some(note)) => term::warn(Source::Chamber, &note),
                Ok(None) => {}
                Err(FetchInstallerError::Io(e)) => {
                    return Err(format!("Failed to invoke curl: {e}"));
                }
                Err(FetchInstallerError::CommandFailed(fail)) => {
                    return Err(format!(
                        "Failed to download installer: {}",
                        String::from_utf8_lossy(&fail.output.stderr)
                    ));
                }
            }

            #[cfg(windows)]
            prepare_windows_bin_overwrite_in(parent);

            let cmd = build_installer_exec_command(&script_path, target_version, parent);
            term::info(Source::Chamber, &format!("Executing installer: {:?}", cmd));
            let res = hadron_forge::exec::run_bounded(cmd, BINARY_INSTALL_DEADLINE, "installer");

            #[cfg(windows)]
            if !matches!(&res, Ok(o) if !o.timed_out && o.success()) {
                restore_windows_bin_if_missing_in(parent);
            }

            let out = res.map_err(|e| format!("Failed to run installer: {e}"))?;
            format_bounded_update_outcome("Installer", &out)?;
            term::info(Source::Chamber, "Hadron updated successfully.");
            Ok(())
        }
    }
}

/// Default wall-clock wait timeout (seconds) for `hadron run --wait` / `hadron ci --wait`.
pub const DEFAULT_HEADLESS_TIMEOUT_SECS: u64 = 600;

/// Usage string for `hadron cli`.
pub const CLI_USAGE: &str =
    "usage: hadron cli [status [<id>|all] | update (<id>|all)] [--repo <path>] [--team <path>] [--json]";

const CLI_HELP: &str = "Inspect installed vs latest CLI quark binary versions and run user-requested CLI updates.\n\
  status [<id>|all]    Probe CLI quark binary versions concurrently (default)\n\
  update (<id>|all)    Run the configured update command for one CLI quark or all adopted CLI quarks\n\
  --repo <path>        Repository root to inspect (default: current directory)\n\
  --team <path>        Explicit team.json path (overrides repo team discovery)\n\
  --json               Emit structured JSON output\n\
  -h, --help           Print help information";

/// Target for `hadron cli update`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CliUpdateTarget {
    All,
    Single(String),
}

/// Parsed action for `hadron cli`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CliSubcommandAction {
    Status { target: Option<String> },
    Update(CliUpdateTarget),
}

/// Parsed CLI arguments for `hadron cli`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CliSubcommandArgs {
    pub action: CliSubcommandAction,
    pub repo: Option<PathBuf>,
    pub team: Option<PathBuf>,
    pub json: bool,
    pub help: bool,
}

/// Per-quark row in `hadron cli status --json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CliStatusRowReport {
    pub id: String,
    pub display_name: String,
    pub adopted: bool,
    #[serde(flatten)]
    pub report: hadron_gluon::adapter::cli_version::CliVersionReport,
}

/// Top-level JSON output for `hadron cli status --json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CliStatusCliOutput {
    pub ok: bool,
    pub action: &'static str,
    pub repo_root: String,
    pub results: Vec<CliStatusRowReport>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Per-quark row in `hadron cli update --json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CliUpdateRowReport {
    pub id: String,
    pub display_name: String,
    pub adopted: bool,
    #[serde(flatten)]
    pub result: hadron_gluon::adapter::cli_version::CliUpdateResult,
}

/// Top-level JSON output for `hadron cli update --json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CliUpdateCliOutput {
    pub ok: bool,
    pub action: &'static str,
    pub repo_root: String,
    pub results: Vec<CliUpdateRowReport>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Parse arguments passed after `hadron cli`.
pub fn parse_cli_subcommand_args(args: &[String]) -> Result<CliSubcommandArgs, String> {
    let mut repo: Option<PathBuf> = None;
    let mut team: Option<PathBuf> = None;
    let mut json = false;
    let mut help = false;
    let mut positionals: Vec<String> = Vec::new();
    let mut it = args.iter();

    while let Some(arg) = it.next() {
        if arg == "-h" || arg == "--help" {
            help = true;
            continue;
        }
        if arg == "--json" {
            json = true;
            continue;
        }
        if let Some(val) = arg.strip_prefix("--repo=") {
            if val.trim().is_empty() {
                return Err("--repo requires a non-empty path".to_string());
            }
            if repo.is_some() {
                return Err("unexpected duplicate `--repo` flag".to_string());
            }
            repo = Some(PathBuf::from(val));
            continue;
        }
        if arg == "--repo" {
            let Some(val) = it.next() else {
                return Err("--repo requires a path".to_string());
            };
            if val.trim().is_empty() || val.starts_with('-') {
                return Err("--repo requires a valid path".to_string());
            }
            if repo.is_some() {
                return Err("unexpected duplicate `--repo` flag".to_string());
            }
            repo = Some(PathBuf::from(val));
            continue;
        }
        if let Some(val) = arg.strip_prefix("--team=") {
            if val.trim().is_empty() {
                return Err("--team requires a non-empty path".to_string());
            }
            if team.is_some() {
                return Err("unexpected duplicate `--team` flag".to_string());
            }
            team = Some(PathBuf::from(val));
            continue;
        }
        if arg == "--team" {
            let Some(val) = it.next() else {
                return Err("--team requires a path".to_string());
            };
            if val.trim().is_empty() || val.starts_with('-') {
                return Err("--team requires a valid path".to_string());
            }
            if team.is_some() {
                return Err("unexpected duplicate `--team` flag".to_string());
            }
            team = Some(PathBuf::from(val));
            continue;
        }
        if arg.starts_with('-') {
            return Err(format!("unknown flag `{arg}`"));
        }
        positionals.push(arg.clone());
    }

    if help {
        return Ok(CliSubcommandArgs {
            action: CliSubcommandAction::Status { target: None },
            repo,
            team,
            json,
            help: true,
        });
    }

    let action = match positionals.as_slice() {
        [] => CliSubcommandAction::Status { target: None },
        [sub] if sub.eq_ignore_ascii_case("status") => CliSubcommandAction::Status { target: None },
        [sub, target] if sub.eq_ignore_ascii_case("status") => {
            if target.eq_ignore_ascii_case("all") {
                CliSubcommandAction::Status { target: None }
            } else {
                CliSubcommandAction::Status {
                    target: Some(target.clone()),
                }
            }
        }
        [sub] if sub.eq_ignore_ascii_case("update") || sub.eq_ignore_ascii_case("upgrade") => {
            return Err("`update` requires a quark `<id>` or `all`".to_string());
        }
        [sub, target]
            if sub.eq_ignore_ascii_case("update") || sub.eq_ignore_ascii_case("upgrade") =>
        {
            if target.eq_ignore_ascii_case("all") {
                CliSubcommandAction::Update(CliUpdateTarget::All)
            } else {
                CliSubcommandAction::Update(CliUpdateTarget::Single(target.clone()))
            }
        }
        [target] if target.starts_with('@') => CliSubcommandAction::Status {
            target: Some(target.clone()),
        },
        [other, ..] => {
            return Err(format!("unknown action or unexpected argument `{other}`"));
        }
    };

    Ok(CliSubcommandArgs {
        action,
        repo,
        team,
        json,
        help: false,
    })
}

const MAX_HEADLESS_TEXT_FILE_BYTES: usize = 8 * 1024 * 1024;

fn read_headless_text_bounded(path: &Path, max_bytes: usize, label: &str) -> Result<String, String> {
    hadron_lattice::json_store::read_bounded_utf8(path, max_bytes)
        .map_err(|e| format!("Failed to read {label} {}: {e}", path.display()))
}

fn load_cli_teams(
    repo_root: &Path,
    explicit_team: Option<&Path>,
) -> Result<(hadron_lattice::Team, hadron_lattice::Team), String> {
    let anchor_field = repo_root.join(".hadron").join("field.jsonl");
    if let Some(team_path) = explicit_team {
        let text = read_headless_text_bounded(team_path, MAX_HEADLESS_TEXT_FILE_BYTES, "team file")?;
        let repo_team = hadron_lattice::parse_team(&text).map_err(|e| {
            format!("Failed to parse team file {}: {e}", team_path.display())
        })?;
        let global_team = if repo_team.roster.is_empty() {
            hadron_lattice::Team::default()
        } else {
            let global_path = hadron_lattice::team_config_path()
                .filter(|g| g.as_path() != team_path);
            let mut g = global_path
                .as_deref()
                .map(hadron_lattice::load_team)
                .unwrap_or_default();
            hadron_lattice::merge_wsl_catalogue(&mut g, &anchor_field);
            g
        };
        return Ok((repo_team, global_team));
    }

    let team_path = hadron_lattice::repo_team_for_field(&anchor_field);
    let global_path = hadron_lattice::team_config_path()
        .filter(|g| Some(g.as_path()) != team_path.as_deref());
    let repo_team = team_path
        .as_deref()
        .map(hadron_lattice::load_team)
        .unwrap_or_default();
    let mut global_team = global_path
        .as_deref()
        .map(hadron_lattice::load_team)
        .unwrap_or_default();
    hadron_lattice::merge_wsl_catalogue(&mut global_team, &anchor_field);
    Ok((repo_team, global_team))
}

fn seat_display_name(seat: &hadron_lattice::Seat) -> String {
    seat.display_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| seat.id.as_str().to_string())
}

fn resolve_cli_targets_from_teams(
    repo_team: &hadron_lattice::Team,
    global_team: &hadron_lattice::Team,
    target: Option<&str>,
    require_adopted_for_all: bool,
) -> Result<Vec<(String, String, bool, hadron_lattice::CliSpec)>, String> {
    let resolved = hadron_lattice::resolve_team(repo_team, global_team);

    if let Some(raw_target) = target {
        let needle = raw_target.trim().strip_prefix('@').unwrap_or(raw_target.trim());
        let mut candidates: Vec<(&hadron_lattice::Seat, bool)> = resolved
            .quarks
            .iter()
            .map(|s| (s, true))
            .collect();
        for g in &global_team.quarks {
            if resolved.get(&g.id).is_none() {
                candidates.push((g, false));
            }
        }

        let matched = candidates
            .iter()
            .copied()
            .find(|(s, _)| s.id.as_str() == needle)
            .or_else(|| {
                candidates
                    .iter()
                    .copied()
                    .find(|(s, _)| s.id.as_str().eq_ignore_ascii_case(needle))
            });

        let (seat, adopted) = if let Some(hit) = matched {
            hit
        } else {
            let name_hits: Vec<(&hadron_lattice::Seat, bool)> = candidates
                .into_iter()
                .filter(|(s, _)| seat_display_name(s).eq_ignore_ascii_case(needle))
                .collect();
            match name_hits.as_slice() {
                [] => {
                    let safe = crate::text::sanitize_cli_code_token(raw_target);
                    return Err(format!("Quark `{safe}` not found in the roster."));
                }
                [only] => *only,
                many => {
                    let ids: Vec<&str> = many.iter().map(|(s, _)| s.id.as_str()).collect();
                    let safe = crate::text::sanitize_cli_code_token(raw_target);
                    return Err(format!(
                        "Multiple quarks match `{safe}` ({}); pass a specific quark ID.",
                        ids.join(", ")
                    ));
                }
            }
        };

        let display_name = seat_display_name(seat);
        let Some(spec) = hadron_gluon::adapter::cli_version::effective_cli_spec_for_seat(seat) else {
            let safe_name = crate::text::sanitize_cli_code_token(&display_name);
            let safe_id = crate::text::sanitize_cli_code_token(seat.id.as_str());
            return Err(format!("`{safe_name}` (`{safe_id}`) does not use a CLI transport."));
        };
        return Ok(vec![(
            seat.id.as_str().to_string(),
            display_name,
            adopted,
            spec,
        )]);
    }

    let collect = |only_adopted: bool| -> Vec<(String, String, bool, hadron_lattice::CliSpec)> {
        let mut out = Vec::new();
        for seat in &resolved.quarks {
            if let Some(spec) = hadron_gluon::adapter::cli_version::effective_cli_spec_for_seat(seat)
            {
                out.push((
                    seat.id.as_str().to_string(),
                    seat_display_name(seat),
                    true,
                    spec,
                ));
            }
        }
        if !only_adopted {
            for seat in &global_team.quarks {
                if resolved.get(&seat.id).is_some() {
                    continue;
                }
                if let Some(spec) =
                    hadron_gluon::adapter::cli_version::effective_cli_spec_for_seat(seat)
                {
                    out.push((
                        seat.id.as_str().to_string(),
                        seat_display_name(seat),
                        false,
                        spec,
                    ));
                }
            }
        }
        out.sort_by(|a, b| {
            a.1.to_lowercase()
                .cmp(&b.1.to_lowercase())
                .then_with(|| a.0.to_lowercase().cmp(&b.0.to_lowercase()))
        });
        out
    };

    let mut targets = collect(true);
    if targets.is_empty() && !require_adopted_for_all {
        targets = collect(false);
    }
    Ok(targets)
}

fn format_cli_error_output(
    action: &'static str,
    repo_root: &Path,
    json: bool,
    err: String,
) -> (i32, String) {
    if !json {
        return (1, format!("cli: {err}"));
    }
    let serialized = if action == "update" {
        serde_json::to_string_pretty(&CliUpdateCliOutput {
            ok: false,
            action,
            repo_root: repo_root.display().to_string(),
            results: Vec::new(),
            error: Some(err),
        })
    } else {
        serde_json::to_string_pretty(&CliStatusCliOutput {
            ok: false,
            action,
            repo_root: repo_root.display().to_string(),
            results: Vec::new(),
            error: Some(err),
        })
    };
    let body = serialized.unwrap_or_else(|e| {
        format!("{{\"ok\":false,\"error\":\"json serialization failed: {e}\"}}")
    });
    (1, body)
}

/// Pure testable executor for `hadron cli` given pre-loaded teams.
pub fn execute_cli_subcommand_with_teams(
    parsed: &CliSubcommandArgs,
    repo_root: &Path,
    repo_team: &hadron_lattice::Team,
    global_team: &hadron_lattice::Team,
) -> (i32, String) {
    match &parsed.action {
        CliSubcommandAction::Status { target } => {
            let targets = match resolve_cli_targets_from_teams(
                repo_team,
                global_team,
                target.as_deref(),
                false,
            ) {
                Ok(t) => t,
                Err(err) => return format_cli_error_output("status", repo_root, parsed.json, err),
            };
            let specs: Vec<hadron_lattice::CliSpec> =
                targets.iter().map(|(_, _, _, spec)| spec.clone()).collect();
            let reports =
                hadron_gluon::adapter::cli_version::probe_cli_versions_concurrent(&specs, repo_root);
            let results: Vec<CliStatusRowReport> = targets
                .into_iter()
                .zip(reports)
                .map(|((id, display_name, adopted, _), report)| CliStatusRowReport {
                    id,
                    display_name,
                    adopted,
                    report,
                })
                .collect();
            if parsed.json {
                let payload = CliStatusCliOutput {
                    ok: true,
                    action: "status",
                    repo_root: repo_root.display().to_string(),
                    results,
                    error: None,
                };
                match serde_json::to_string_pretty(&payload) {
                    Ok(body) => (0, body),
                    Err(e) => format_cli_error_output(
                        "status",
                        repo_root,
                        true,
                        format!("json serialization failed: {e}"),
                    ),
                }
            } else {
                let rows: Vec<crate::text::CliStatusNoticeRow<'_>> = results
                    .iter()
                    .map(|r| crate::text::CliStatusNoticeRow {
                        display_name: r.display_name.as_str(),
                        seat_id: r.id.as_str(),
                        report: &r.report,
                    })
                    .collect();
                (0, crate::text::format_cli_status_notice(&rows))
            }
        }
        CliSubcommandAction::Update(update_target) => {
            let target_ref = match update_target {
                CliUpdateTarget::All => None,
                CliUpdateTarget::Single(id) => Some(id.as_str()),
            };
            let targets = match resolve_cli_targets_from_teams(
                repo_team,
                global_team,
                target_ref,
                true,
            ) {
                Ok(t) => t,
                Err(err) => return format_cli_error_output("update", repo_root, parsed.json, err),
            };
            if targets.is_empty() {
                return format_cli_error_output(
                    "update",
                    repo_root,
                    parsed.json,
                    "CLI Quark Binary Updates: no adopted CLI quarks found (pass `<id>` explicitly to update a catalogue entry).".to_string(),
                );
            }
            let results: Vec<CliUpdateRowReport> = targets
                .into_iter()
                .map(|(id, display_name, adopted, spec)| {
                    let result =
                        hadron_gluon::adapter::cli_version::run_cli_update(&spec, repo_root);
                    CliUpdateRowReport {
                        id,
                        display_name,
                        adopted,
                        result,
                    }
                })
                .collect();
            let ok = results.iter().all(|r| r.result.ok);
            let exit_code = if ok { 0 } else { 1 };
            if parsed.json {
                let payload = CliUpdateCliOutput {
                    ok,
                    action: "update",
                    repo_root: repo_root.display().to_string(),
                    results,
                    error: None,
                };
                match serde_json::to_string_pretty(&payload) {
                    Ok(body) => (exit_code, body),
                    Err(e) => format_cli_error_output(
                        "update",
                        repo_root,
                        true,
                        format!("json serialization failed: {e}"),
                    ),
                }
            } else {
                let rows: Vec<crate::text::CliUpdateNoticeRow<'_>> = results
                    .iter()
                    .map(|r| crate::text::CliUpdateNoticeRow {
                        display_name: r.display_name.as_str(),
                        seat_id: r.id.as_str(),
                        result: &r.result,
                    })
                    .collect();
                (exit_code, crate::text::format_cli_update_notice(&rows))
            }
        }
    }
}

/// Pure testable executor for `hadron cli` resolving repo/team files from disk.
pub fn execute_cli_subcommand(parsed: &CliSubcommandArgs, cwd: &Path) -> (i32, String) {
    let action_name = match parsed.action {
        CliSubcommandAction::Status { .. } => "status",
        CliSubcommandAction::Update { .. } => "update",
    };
    let repo_root = parsed.repo.as_deref().unwrap_or(cwd);
    if parsed.repo.is_some() && !repo_root.is_dir() {
        return format_cli_error_output(
            action_name,
            repo_root,
            parsed.json,
            format!("Repository path is not a directory: {}", repo_root.display()),
        );
    }
    let (repo_team, global_team) = match load_cli_teams(repo_root, parsed.team.as_deref()) {
        Ok(teams) => teams,
        Err(err) => return format_cli_error_output(action_name, repo_root, parsed.json, err),
    };
    execute_cli_subcommand_with_teams(parsed, repo_root, &repo_team, &global_team)
}

/// Entrypoint for `hadron cli ...`, returning process exit code `0`/`1`/`2`.
pub fn run_cli_subcommand_cli(args: &[String], cwd: &Path) -> i32 {
    let parsed = match parse_cli_subcommand_args(args) {
        Ok(p) => p,
        Err(err) => {
            term::error(Source::Chamber, &format!("cli: {err}"));
            term::error(Source::Chamber, CLI_USAGE);
            return 2;
        }
    };
    if parsed.help {
        println!("{CLI_USAGE}\n{CLI_HELP}");
        return 0;
    }
    let (code, output) = execute_cli_subcommand(&parsed, cwd);
    if !output.is_empty() {
        if code == 0 || parsed.json {
            println!("{output}");
        } else {
            eprintln!("{output}");
        }
    }
    code
}

/// Options controlling headless `hadron run` and `hadron ci` execution.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeadlessOptions {
    pub repo: Option<PathBuf>,
    pub wait: bool,
    pub timeout_secs: u64,
    pub json: bool,
}

impl Default for HeadlessOptions {
    fn default() -> Self {
        Self {
            repo: None,
            wait: false,
            timeout_secs: DEFAULT_HEADLESS_TIMEOUT_SECS,
            json: false,
        }
    }
}

/// Subcommands supported by Hadron in headless runner mode.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HeadlessCommand {
    Run {
        prompt: String,
        options: HeadlessOptions,
    },
    Ci {
        plan_path: PathBuf,
        options: HeadlessOptions,
    },
    InvalidArgs(String),
}

/// Pure outcome of scanning `field.jsonl` events after a headless submission.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HeadlessWaitOutcome {
    Pending,
    Completed {
        reply_id: Ulid,
        from: String,
        body: String,
    },
    Failed {
        from: String,
        error: String,
    },
}

/// Structured result emitted by `run_headless_batch_report` (and serialized under `--json`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct HeadlessBatchReport {
    pub command: &'static str,
    pub submission_id: String,
    pub field_path: String,
    pub daemon_running: bool,
    pub daemon_woken: bool,
    pub status: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply_from: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply: Option<String>,
}

fn parse_positive_timeout(raw: &str) -> Result<u64, String> {
    let secs = raw
        .parse::<u64>()
        .map_err(|_| format!("Invalid `--timeout` value '{raw}': expected positive integer seconds"))?;
    if secs == 0 {
        return Err("Invalid `--timeout` value '0': expected positive integer seconds".into());
    }
    Ok(secs)
}

/// Parses CLI arguments into a `HeadlessCommand` if matching `run` or `ci`.
/// Returns `None` for non-headless commands or explicit help requests (`hadron run`, `-h`/`--help`).
pub fn parse_headless_command(args: &[String]) -> Option<HeadlessCommand> {
    if args.len() < 2 {
        return None;
    }
    let sub = args[1].as_str();
    if sub != "run" && sub != "ci" {
        return None;
    }
    let tail = &args[2..];
    if tail.is_empty() {
        return None;
    }

    let mut options = HeadlessOptions::default();
    let mut prompt_parts: Vec<String> = Vec::new();
    let mut plan_path: Option<PathBuf> = None;
    let mut parsing_flags = true;
    let mut idx = 0usize;

    while idx < tail.len() {
        let arg = tail[idx].as_str();
        if parsing_flags {
            match arg {
                "-h" | "--help" => return None,
                "--" => {
                    parsing_flags = false;
                    idx += 1;
                    continue;
                }
                "--wait" => {
                    options.wait = true;
                    idx += 1;
                    continue;
                }
                "--json" => {
                    options.json = true;
                    idx += 1;
                    continue;
                }
                "--repo" => {
                    let Some(val) = tail.get(idx + 1).filter(|s| !s.is_empty()) else {
                        return Some(HeadlessCommand::InvalidArgs(
                            "Missing path after `--repo`".into(),
                        ));
                    };
                    options.repo = Some(PathBuf::from(val));
                    idx += 2;
                    continue;
                }
                "--timeout" => {
                    let Some(val) = tail.get(idx + 1) else {
                        return Some(HeadlessCommand::InvalidArgs(
                            "Missing seconds value after `--timeout`".into(),
                        ));
                    };
                    match parse_positive_timeout(val) {
                        Ok(secs) => {
                            options.timeout_secs = secs;
                            options.wait = true;
                        }
                        Err(e) => return Some(HeadlessCommand::InvalidArgs(e)),
                    }
                    idx += 2;
                    continue;
                }
                "--plan" if sub == "ci" => {
                    let Some(val) = tail.get(idx + 1).filter(|s| !s.is_empty()) else {
                        return Some(HeadlessCommand::InvalidArgs(
                            "Missing path after `--plan`".into(),
                        ));
                    };
                    plan_path = Some(PathBuf::from(val));
                    idx += 2;
                    continue;
                }
                _ if arg.starts_with("--repo=") => {
                    let val = &arg["--repo=".len()..];
                    if val.is_empty() {
                        return Some(HeadlessCommand::InvalidArgs(
                            "Missing path after `--repo=`".into(),
                        ));
                    }
                    options.repo = Some(PathBuf::from(val));
                    idx += 1;
                    continue;
                }
                _ if arg.starts_with("--timeout=") => {
                    let val = &arg["--timeout=".len()..];
                    match parse_positive_timeout(val) {
                        Ok(secs) => {
                            options.timeout_secs = secs;
                            options.wait = true;
                        }
                        Err(e) => return Some(HeadlessCommand::InvalidArgs(e)),
                    }
                    idx += 1;
                    continue;
                }
                _ if sub == "ci" && arg.starts_with("--plan=") => {
                    let val = &arg["--plan=".len()..];
                    if val.is_empty() {
                        return Some(HeadlessCommand::InvalidArgs(
                            "Missing path after `--plan=`".into(),
                        ));
                    }
                    plan_path = Some(PathBuf::from(val));
                    idx += 1;
                    continue;
                }
                _ if arg.starts_with('-') => {
                    return Some(HeadlessCommand::InvalidArgs(format!(
                        "Unknown option '{arg}' for `hadron {sub}`"
                    )));
                }
                _ => {}
            }
        }

        if sub == "run" {
            prompt_parts.push(tail[idx].clone());
        } else if plan_path.is_none() {
            plan_path = Some(PathBuf::from(arg));
        } else {
            return Some(HeadlessCommand::InvalidArgs(format!(
                "Unexpected extra argument '{arg}' for `hadron ci`"
            )));
        }
        idx += 1;
    }

    match sub {
        "run" => {
            let prompt = prompt_parts.join(" ");
            if prompt.trim().is_empty() {
                Some(HeadlessCommand::InvalidArgs(
                    "Missing prompt for `hadron run`".into(),
                ))
            } else {
                Some(HeadlessCommand::Run { prompt, options })
            }
        }
        "ci" => match plan_path {
            Some(p) => Some(HeadlessCommand::Ci {
                plan_path: p,
                options,
            }),
            None => Some(HeadlessCommand::InvalidArgs(
                "Missing plan path for `hadron ci` (pass `--plan <path>` or `<path>`)".into(),
            )),
        },
        _ => None,
    }
}

/// Returns `true` if a live `hadron-gluon` daemon holds `gluon.lock` for `field_dir`.
pub(crate) fn is_gluon_running(field_dir: &Path) -> bool {
    crate::sys::probe_gluon_running(field_dir)
}

/// Evaluates `field.jsonl` events after `submission_id` to determine whether the swarm has
/// handed control back to the human, failed terminally, or is still working.
///
/// Internal worker traffic (`to: Some(_)`) and orchestrator delegations (line-start `@<quark>`
/// mentions outside code fences) keep the state [`HeadlessWaitOutcome::Pending`].
pub fn evaluate_headless_wait_events(submission_id: Ulid, events: &[Event]) -> HeadlessWaitOutcome {
    let Some(pos) = events.iter().position(|e| e.id == submission_id) else {
        return HeadlessWaitOutcome::Pending;
    };

    let mut outcome = HeadlessWaitOutcome::Pending;
    for ev in &events[pos + 1..] {
        match (&ev.from, &ev.to, &ev.kind) {
            (Actor::Quark(q), None, Kind::Message { body }) => {
                if body.trim().is_empty() {
                    continue;
                }
                let routes_to_quark = crate::text::line_start_mentions(body)
                    .iter()
                    .any(|m| !m.eq_ignore_ascii_case("human"));
                if !routes_to_quark {
                    outcome = HeadlessWaitOutcome::Completed {
                        reply_id: ev.id,
                        from: q.as_str().to_string(),
                        body: body.clone(),
                    };
                }
            }
            (Actor::Gluon, None, Kind::Message { body })
                if ev.severity == Some(Severity::Error) =>
            {
                outcome = HeadlessWaitOutcome::Failed {
                    from: "gluon".to_string(),
                    error: body.clone(),
                };
            }
            (_, None, Kind::AttentionRequired {
                urgency: AttentionUrgency::Blocker | AttentionUrgency::Critical,
                summary,
                action_needed,
            }) => {
                let error = match action_needed.as_deref().map(str::trim) {
                    Some(action) if !action.is_empty() => format!("{summary} ({action})"),
                    _ => summary.clone(),
                };
                let from = match &ev.from {
                    Actor::Quark(q) => q.as_str().to_string(),
                    Actor::Gluon => "gluon".to_string(),
                    Actor::Human => "human".to_string(),
                };
                outcome = HeadlessWaitOutcome::Failed { from, error };
            }
            _ => {}
        }
    }
    outcome
}

fn wait_for_headless_completion(
    field_path: &Path,
    field_dir: &Path,
    submission_id: Ulid,
    timeout: Duration,
) -> Result<HeadlessWaitOutcome, String> {
    let deadline = Instant::now() + timeout;
    let mut rpc_offset: u64 = 0;
    let mut cached_events: Vec<Event> = Vec::new();
    let mut used_rpc = false;

    loop {
        if let Some((chunk, next_offset)) =
            crate::rpc_client::poll_field_via_rpc(field_dir, rpc_offset, 500)
        {
            if !used_rpc {
                cached_events.clear();
                used_rpc = true;
            }
            cached_events.extend(chunk);
            rpc_offset = next_offset;
        } else {
            used_rpc = false;
            rpc_offset = 0;
            cached_events = read_events(field_path)
                .map_err(|e| format!("Failed to read {}: {e}", field_path.display()))?;
        }

        match evaluate_headless_wait_events(submission_id, &cached_events) {
            HeadlessWaitOutcome::Pending => {}
            terminal => return Ok(terminal),
        }

        let now = Instant::now();
        if now >= deadline {
            return Err(format!(
                "Timed out after {}s waiting for swarm response (submission {})",
                timeout.as_secs(),
                submission_id
            ));
        }
        std::thread::sleep(Duration::from_millis(200).min(deadline - now));
    }
}

/// Executes a headless batch command, returning a structured [`HeadlessBatchReport`].
pub fn run_headless_batch_report(
    cmd: HeadlessCommand,
    repo_root: &Path,
) -> Result<HeadlessBatchReport, String> {
    let (command_name, options, body) = match cmd {
        HeadlessCommand::InvalidArgs(msg) => return Err(msg),
        HeadlessCommand::Run { prompt, options } => ("run", options, prompt),
        HeadlessCommand::Ci { plan_path, options } => {
            let target_repo = options.repo.as_deref().unwrap_or(repo_root);
            let resolved_plan = if plan_path.is_absolute() {
                plan_path
            } else {
                target_repo.join(plan_path)
            };
            if !resolved_plan.exists() {
                return Err(format!("Plan file not found: {}", resolved_plan.display()));
            }
            let content = read_headless_text_bounded(
                &resolved_plan,
                MAX_HEADLESS_TEXT_FILE_BYTES,
                "plan",
            )?;
            let prompt = format!(
                "Execute CI plan: {}\n\nContent:\n{}",
                resolved_plan.display(),
                content
            );
            ("ci", options, prompt)
        }
    };

    let target_repo = options.repo.as_deref().unwrap_or(repo_root);
    let field_dir = target_repo.join(".hadron");
    let field_path = field_dir.join("field.jsonl");

    if options.wait {
        let daemon_alive =
            is_gluon_running(&field_dir) || crate::rpc_client::notify_daemon_wake(&field_dir);
        if !daemon_alive {
            return Err(format!(
                "hadron-gluon is not running for {} — start the daemon (`hadron-gluon {}`) before using `--wait`",
                target_repo.display(),
                field_path.display()
            ));
        }
    }

    if let Some(parent) = field_path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("Failed to create {}: {e}", parent.display()))?;
    }

    if !options.json {
        if command_name == "run" {
            term::info(
                Source::Chamber,
                &format!("Headless Runner: Submitting prompt to swarm: \"{}\"", body),
            );
        } else {
            term::info(
                Source::Chamber,
                &format!("Headless CI: Submitting plan to {}", field_path.display()),
            );
        }
    }

    let ev = Event::new(Actor::Human, None, Kind::Message { body });
    let submission_id = ev.id;
    append_event(&field_path, &ev).map_err(|e| format!("Failed to append event: {e}"))?;

    let daemon_woken = crate::rpc_client::notify_daemon_wake(&field_dir);
    let daemon_running = daemon_woken || is_gluon_running(&field_dir);

    if options.wait {
        match wait_for_headless_completion(
            &field_path,
            &field_dir,
            submission_id,
            Duration::from_secs(options.timeout_secs),
        )? {
            HeadlessWaitOutcome::Completed {
                reply_id,
                from,
                body,
            } => Ok(HeadlessBatchReport {
                command: command_name,
                submission_id: submission_id.to_string(),
                field_path: field_path.display().to_string(),
                daemon_running,
                daemon_woken,
                status: "completed",
                reply_id: Some(reply_id.to_string()),
                reply_from: Some(from),
                reply: Some(body),
            }),
            HeadlessWaitOutcome::Failed { from, error } => {
                Err(format!("Swarm failed ({from}): {error}"))
            }
            HeadlessWaitOutcome::Pending => Err("Wait ended without a terminal event".into()),
        }
    } else {
        if !options.json {
            if daemon_running {
                term::info(
                    Source::Chamber,
                    &format!("Turn submitted to field ({submission_id}); daemon notified."),
                );
            } else {
                term::warn(
                    Source::Chamber,
                    &format!(
                        "Turn submitted to field ({submission_id}), but hadron-gluon is not running. Start `hadron-gluon {}` or launch `hadron` to execute it.",
                        field_path.display()
                    ),
                );
            }
        }
        Ok(HeadlessBatchReport {
            command: command_name,
            submission_id: submission_id.to_string(),
            field_path: field_path.display().to_string(),
            daemon_running,
            daemon_woken,
            status: "submitted",
            reply_id: None,
            reply_from: None,
            reply: None,
        })
    }
}

/// Executes a headless batch command, appending a turn event to the field and optionally
/// waiting for swarm completion.
pub fn run_headless_batch(cmd: HeadlessCommand, repo_root: &Path) -> Result<(), String> {
    let json = match &cmd {
        HeadlessCommand::Run { options, .. } | HeadlessCommand::Ci { options, .. } => options.json,
        HeadlessCommand::InvalidArgs(_) => false,
    };
    let report = run_headless_batch_report(cmd, repo_root)?;
    if json {
        let out = serde_json::to_string_pretty(&report)
            .map_err(|e| format!("Failed to serialize headless report: {e}"))?;
        println!("{out}");
    } else if let Some(reply) = &report.reply {
        println!("{reply}");
    }
    Ok(())
}

/// Check whether `program` exists as an executable file on `PATH`.
pub fn which_binary_exists(program: &str) -> bool {
    let Some(path_os) = std::env::var_os("PATH") else {
        return false;
    };
    for dir in std::env::split_paths(&path_os) {
        let candidate = dir.join(program);
        if candidate.is_file() {
            return true;
        }
        #[cfg(windows)]
        {
            for ext in ["exe", "cmd", "bat"] {
                if dir.join(format!("{program}.{ext}")).is_file() {
                    return true;
                }
            }
        }
    }
    false
}

/// Pure, testable builder for zero-config NUX Quark discovery (SSOT shared by CLI `hadron init`
/// and GPUI `auto_detect_and_seed_quarks`).
/// Probes CLI binaries (`claude`, `agy`, `gemini`, `codex`) and standard API-key env vars,
/// enforcing the SSOT invariant that the first seated Quark is `Flavor::Orchestrator`
/// when `existing_has_orchestrator` is `false`.
pub fn discover_default_seats(
    has_binary: &dyn Fn(&str) -> bool,
    env_vars: &[(String, String)],
    existing_has_orchestrator: bool,
) -> Vec<hadron_lattice::Seat> {
    let mut seats = Vec::new();
    let mut has_orch = existing_has_orchestrator;
    let mut next_flavor = || {
        if !has_orch {
            has_orch = true;
            hadron_lattice::Flavor::Orchestrator
        } else {
            hadron_lattice::Flavor::Worker
        }
    };

    let cli_candidates = [
        ("claude", "cli-claude", "claude", "claude-opus-4-8"),
        ("agy", "cli-agy", "agy", "gemini-3-pro"),
        ("gemini", "cli-gemini", "gemini", "gemini-2.5-pro"),
        ("codex", "cli-codex", "codex", "gpt-5"),
    ];

    for (bin, id, vendor, model) in cli_candidates {
        if has_binary(bin) {
            seats.push(hadron_lattice::Seat::cli(
                hadron_lattice::QuarkId::new(id),
                vendor,
                model,
                next_flavor(),
            ));
        }
    }

    if seats.is_empty() {
        let map: std::collections::HashMap<&str, &str> = env_vars
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect();
        let env_pick = if map.get("ANTHROPIC_API_KEY").copied().is_some_and(|v| !v.trim().is_empty()) {
            Some(("cli-claude", "claude", "claude-opus-4-8", "ANTHROPIC_API_KEY"))
        } else if map.get("OPENAI_API_KEY").copied().is_some_and(|v| !v.trim().is_empty()) {
            Some(("cli-codex", "codex", "gpt-5", "OPENAI_API_KEY"))
        } else if map.get("GEMINI_API_KEY").copied().is_some_and(|v| !v.trim().is_empty()) {
            Some(("cli-gemini", "gemini", "gemini-2.5-pro", "GEMINI_API_KEY"))
        } else {
            None
        };
        if let Some((id, vendor, model, env_var)) = env_pick {
            let mut seat = hadron_lattice::Seat::cli(
                hadron_lattice::QuarkId::new(id),
                vendor,
                model,
                next_flavor(),
            );
            seat.secret_env = vec![env_var.to_string()];
            seats.push(seat);
        }
    }

    seats
}

/// Initializes a repository for Hadron from the CLI (`hadron init` / `hadron --init`):
/// 1. Ensures Git repository + `.gitignore` + root commit on `main` via `crate::vcs::init_repository`.
/// 2. Auto-discovers installed CLI agents & API keys and seeds `.hadron/team.json` with the first
///    Quark promoted to `Flavor::Orchestrator`.
pub fn run_cli_init(repo_root: &Path) -> Result<String, String> {
    let git_msg = crate::vcs::init_repository(repo_root)
        .map_err(|e| format!("Git initialization failed: {e}"))?;
    term::info(Source::Chamber, &git_msg);

    let hadron_dir = repo_root.join(".hadron");
    std::fs::create_dir_all(&hadron_dir)
        .map_err(|e| format!("Failed to create .hadron directory: {e}"))?;
    let team_path = hadron_dir.join("team.json");
    let mut team = if team_path.exists() {
        hadron_lattice::load_team(&team_path)
    } else {
        hadron_lattice::Team::default()
    };

    let has_orchestrator = team
        .quarks
        .iter()
        .any(|s| s.flavor == hadron_lattice::Flavor::Orchestrator);
    let env_vars: Vec<(String, String)> = std::env::vars().collect();
    let discovered = discover_default_seats(&which_binary_exists, &env_vars, has_orchestrator);

    let mut added = 0usize;
    for seat in discovered {
        if !team.quarks.iter().any(|s| s.id == seat.id)
            && !team.roster.iter().any(|o| o.id == seat.id)
        {
            team.quarks.push(seat);
            added += 1;
        }
    }

    hadron_lattice::save_team(&team_path, &team)
        .map_err(|e| format!("Failed to save {}: {e}", team_path.display()))?;

    let summary = format!(
        "{git_msg} Seated {added} new Quark(s) in {} (total: {}).",
        team_path.display(),
        team.quarks.len()
    );
    term::info(Source::Chamber, &summary);
    Ok(summary)
}

#[cfg(test)]
mod tests {
    use super::*;
    use hadron_lattice::io::read_events;
    use tempfile::tempdir;

    #[test]
    fn test_parse_headless_command_run() {
        let args = vec!["hadron".into(), "run".into(), "Fix".into(), "the".into(), "bug".into()];
        let cmd = parse_headless_command(&args);
        assert_eq!(
            cmd,
            Some(HeadlessCommand::Run {
                prompt: "Fix the bug".into(),
                options: HeadlessOptions::default(),
            })
        );
    }

    #[test]
    fn test_parse_headless_command_run_flags_and_double_dash() {
        let args = vec![
            "hadron".into(),
            "run".into(),
            "--repo".into(),
            "/tmp/proj".into(),
            "--timeout".into(),
            "45".into(),
            "--json".into(),
            "--".into(),
            "--literal-flag".into(),
            "prompt".into(),
        ];
        assert_eq!(
            parse_headless_command(&args),
            Some(HeadlessCommand::Run {
                prompt: "--literal-flag prompt".into(),
                options: HeadlessOptions {
                    repo: Some(PathBuf::from("/tmp/proj")),
                    wait: true,
                    timeout_secs: 45,
                    json: true,
                },
            })
        );
    }

    #[test]
    fn test_parse_headless_command_rejects_unknown_and_invalid_flags() {
        let unknown = vec!["hadron".into(), "run".into(), "--bogus".into(), "hi".into()];
        assert!(matches!(
            parse_headless_command(&unknown),
            Some(HeadlessCommand::InvalidArgs(msg)) if msg.contains("--bogus")
        ));

        let bad_timeout = vec![
            "hadron".into(),
            "run".into(),
            "--timeout".into(),
            "0".into(),
            "hi".into(),
        ];
        assert!(matches!(
            parse_headless_command(&bad_timeout),
            Some(HeadlessCommand::InvalidArgs(msg)) if msg.contains("--timeout")
        ));

        let missing_prompt = vec!["hadron".into(), "run".into(), "--wait".into()];
        assert!(matches!(
            parse_headless_command(&missing_prompt),
            Some(HeadlessCommand::InvalidArgs(msg)) if msg.contains("Missing prompt")
        ));

        let help = vec!["hadron".into(), "run".into(), "--help".into()];
        assert_eq!(parse_headless_command(&help), None);
    }

    #[test]
    fn test_parse_headless_command_ci_flag() {
        let args = vec![
            "hadron".into(),
            "ci".into(),
            "--plan".into(),
            ".hadron/docs/plans/task.md".into(),
            "--wait".into(),
            "--json".into(),
        ];
        let cmd = parse_headless_command(&args);
        assert_eq!(
            cmd,
            Some(HeadlessCommand::Ci {
                plan_path: PathBuf::from(".hadron/docs/plans/task.md"),
                options: HeadlessOptions {
                    wait: true,
                    json: true,
                    ..HeadlessOptions::default()
                },
            })
        );
    }

    #[test]
    fn test_parse_headless_command_ci_positional() {
        let args = vec![
            "hadron".into(),
            "ci".into(),
            ".hadron/docs/plans/task.md".into(),
        ];
        let cmd = parse_headless_command(&args);
        assert_eq!(
            cmd,
            Some(HeadlessCommand::Ci {
                plan_path: PathBuf::from(".hadron/docs/plans/task.md"),
                options: HeadlessOptions::default(),
            })
        );
    }

    #[test]
    fn test_parse_headless_command_none() {
        let args = vec!["hadron".into(), "--no-daemon".into()];
        assert_eq!(parse_headless_command(&args), None);

        let args_empty = vec!["hadron".into()];
        assert_eq!(parse_headless_command(&args_empty), None);
    }

    #[test]
    fn test_run_headless_batch_run_appends_event() {
        let dir = tempdir().unwrap();
        let repo_root = dir.path();

        let cmd = HeadlessCommand::Run {
            prompt: "Refactor router".into(),
            options: HeadlessOptions::default(),
        };
        let report = run_headless_batch_report(cmd, repo_root).unwrap();
        assert_eq!(report.command, "run");
        assert_eq!(report.status, "submitted");
        assert!(!report.daemon_running);
        assert!(!report.daemon_woken);

        let field_path = repo_root.join(".hadron").join("field.jsonl");
        assert!(field_path.exists());

        let events = read_events(&field_path).unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].id.to_string(), report.submission_id);
        match &events[0].kind {
            Kind::Message { body } => assert_eq!(body, "Refactor router"),
            _ => panic!("Expected Message event"),
        }
    }

    #[test]
    fn test_run_headless_batch_wait_fails_fast_when_daemon_offline_without_polluting_field() {
        let dir = tempdir().unwrap();
        let repo_root = dir.path();

        let cmd = HeadlessCommand::Run {
            prompt: "Run checks".into(),
            options: HeadlessOptions {
                wait: true,
                timeout_secs: 5,
                ..HeadlessOptions::default()
            },
        };
        let err = run_headless_batch_report(cmd, repo_root).unwrap_err();
        assert!(err.contains("hadron-gluon is not running"));
        assert!(!repo_root.join(".hadron").join("field.jsonl").exists());
    }

    #[test]
    fn test_wait_for_headless_completion_polls_until_reply_or_timeout() {
        use hadron_lattice::QuarkId;

        let dir = tempdir().unwrap();
        let field_dir = dir.path().join(".hadron");
        std::fs::create_dir_all(&field_dir).unwrap();
        let field_path = field_dir.join("field.jsonl");

        let submission = Event::new(
            Actor::Human,
            None,
            Kind::Message {
                body: "Summarize status".into(),
            },
        );
        append_event(&field_path, &submission).unwrap();

        // Short timeout with no reply must fail cleanly.
        let timeout_err = wait_for_headless_completion(
            &field_path,
            &field_dir,
            submission.id,
            Duration::from_millis(60),
        )
        .unwrap_err();
        assert!(timeout_err.contains("Timed out"));

        // Appending a human-facing reply from another thread resolves the wait loop.
        let writer_path = field_path.clone();
        let reply = Event::new(
            Actor::Quark(QuarkId::new("cli-agy")),
            None,
            Kind::Message {
                body: "Status: all green".into(),
            },
        );
        let expected_id = reply.id;
        let handle = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(40));
            append_event(&writer_path, &reply).unwrap();
        });

        let outcome = wait_for_headless_completion(
            &field_path,
            &field_dir,
            submission.id,
            Duration::from_secs(3),
        )
        .unwrap();
        handle.join().unwrap();
        assert_eq!(
            outcome,
            HeadlessWaitOutcome::Completed {
                reply_id: expected_id,
                from: "cli-agy".into(),
                body: "Status: all green".into(),
            }
        );
    }

    #[test]
    fn test_evaluate_headless_wait_events_state_machine() {
        use hadron_lattice::QuarkId;

        let pre_reply = Event::new(
            Actor::Quark(QuarkId::new("cli-agy")),
            None,
            Kind::Message {
                body: "Older completed turn".into(),
            },
        );
        let submission = Event::new(
            Actor::Human,
            None,
            Kind::Message {
                body: "Add parser tests".into(),
            },
        );
        let dispatch = Event::new(
            Actor::Quark(QuarkId::new("cli-agy")),
            None,
            Kind::Message {
                body: "Dispatching worker.\n\n@Antigravity Add parser tests.".into(),
            },
        );
        let mut worker_err = Event::new(
            Actor::Gluon,
            Some(QuarkId::new("cli-agy")),
            Kind::Message {
                body: "Worker failed; orchestrator recovering".into(),
            },
        );
        worker_err.severity = Some(Severity::Error);
        let worker_reply = Event::new(
            Actor::Quark(QuarkId::new("acp-agy")),
            Some(QuarkId::new("cli-agy")),
            Kind::Message {
                body: "Done: added tests".into(),
            },
        );

        // Pre-submission replies, orchestrator delegations, worker-addressed errors, and
        // worker-to-orchestrator replies all stay Pending.
        assert_eq!(
            evaluate_headless_wait_events(
                submission.id,
                &[pre_reply.clone(), submission.clone(), dispatch.clone(), worker_err.clone(), worker_reply.clone()]
            ),
            HeadlessWaitOutcome::Pending
        );

        // Terminal unaddressed Gluon error fails.
        let mut terminal_err = Event::new(
            Actor::Gluon,
            None,
            Kind::Message {
                body: "Orchestrator quota exhausted".into(),
            },
        );
        terminal_err.severity = Some(Severity::Error);
        assert_eq!(
            evaluate_headless_wait_events(
                submission.id,
                &[submission.clone(), terminal_err.clone()]
            ),
            HeadlessWaitOutcome::Failed {
                from: "gluon".into(),
                error: "Orchestrator quota exhausted".into(),
            }
        );

        // Blocker attention event fails.
        let blocker = Event::new(
            Actor::Quark(QuarkId::new("cli-agy")),
            None,
            Kind::AttentionRequired {
                urgency: AttentionUrgency::Blocker,
                summary: "Missing credentials".into(),
                action_needed: Some("Set API key".into()),
            },
        );
        assert_eq!(
            evaluate_headless_wait_events(submission.id, &[submission.clone(), blocker]),
            HeadlessWaitOutcome::Failed {
                from: "cli-agy".into(),
                error: "Missing credentials (Set API key)".into(),
            }
        );

        // Unaddressed orchestrator reply without line-start quark mention completes
        // (even if inline code mentions `@worker`).
        let final_reply = Event::new(
            Actor::Quark(QuarkId::new("cli-agy")),
            None,
            Kind::Message {
                body: "All tests pass (`@Antigravity` verified).".into(),
            },
        );
        assert_eq!(
            evaluate_headless_wait_events(
                submission.id,
                &[
                    pre_reply,
                    submission.clone(),
                    dispatch,
                    worker_err,
                    worker_reply,
                    final_reply.clone(),
                ]
            ),
            HeadlessWaitOutcome::Completed {
                reply_id: final_reply.id,
                from: "cli-agy".into(),
                body: "All tests pass (`@Antigravity` verified).".into(),
            }
        );
    }

    #[test]
    fn test_run_headless_batch_ci_missing_plan() {
        let dir = tempdir().unwrap();
        let repo_root = dir.path();

        let cmd = HeadlessCommand::Ci {
            plan_path: PathBuf::from("non_existent_plan.md"),
            options: HeadlessOptions::default(),
        };
        let res = run_headless_batch(cmd, repo_root);
        assert!(res.is_err());
        assert!(res.unwrap_err().contains("Plan file not found"));
    }

    #[test]
    fn test_run_headless_batch_ci_valid_plan() {
        let dir = tempdir().unwrap();
        let repo_root = dir.path();
        let plan_file = repo_root.join("plan.md");
        std::fs::write(&plan_file, "# CI Plan\n- [ ] Task 1").unwrap();

        let cmd = HeadlessCommand::Ci {
            plan_path: PathBuf::from("plan.md"),
            options: HeadlessOptions {
                json: true,
                ..HeadlessOptions::default()
            },
        };
        let report = run_headless_batch_report(cmd, repo_root).unwrap();
        assert_eq!(report.command, "ci");
        assert_eq!(report.status, "submitted");

        let field_path = repo_root.join(".hadron").join("field.jsonl");
        let events = read_events(&field_path).unwrap();
        assert_eq!(events.len(), 1);
        match &events[0].kind {
            Kind::Message { body } => {
                assert!(body.contains("Execute CI plan:"));
                assert!(body.contains("# CI Plan\n- [ ] Task 1"));
            }
            _ => panic!("Expected Message event"),
        }
    }

    #[test]
    fn test_parse_cli_actions() {
        assert_eq!(
            parse_cli_action(&["hadron".into(), "-V".into()]),
            CliAction::Version
        );
        assert_eq!(
            parse_cli_action(&["hadron".into(), "--version".into()]),
            CliAction::Version
        );
        assert_eq!(
            parse_cli_action(&["hadron".into(), "-h".into()]),
            CliAction::Help
        );
        assert_eq!(
            parse_cli_action(&["hadron".into(), "--help".into()]),
            CliAction::Help
        );
        assert_eq!(
            parse_cli_action(&["hadron".into(), "update".into()]),
            CliAction::Update { version: None }
        );
        assert_eq!(
            parse_cli_action(&["hadron".into(), "update".into(), "--version".into(), "0.32.0".into()]),
            CliAction::Update { version: Some("0.32.0".into()) }
        );
        assert_eq!(
            parse_cli_action(&["hadron".into(), "run".into(), "test prompt".into()]),
            CliAction::Batch(HeadlessCommand::Run {
                prompt: "test prompt".into(),
                options: HeadlessOptions::default(),
            })
        );
        assert_eq!(
            parse_cli_action(&["hadron".into(), "init".into()]),
            CliAction::Init
        );
        assert_eq!(
            parse_cli_action(&["hadron".into(), "--init".into()]),
            CliAction::Init
        );
        assert_eq!(
            parse_cli_action(&["hadron".into(), "audit-diff".into()]),
            CliAction::AuditDiff(Vec::new())
        );
        assert_eq!(
            parse_cli_action(&[
                "hadron".into(),
                "audit-diff".into(),
                "--staged".into(),
                "--strict".into(),
            ]),
            CliAction::AuditDiff(vec!["--staged".into(), "--strict".into()])
        );
        assert_eq!(
            parse_cli_action(&[
                "hadron".into(),
                "rules".into(),
                "init".into(),
                "rust".into(),
                "--force".into(),
            ]),
            CliAction::Rules(vec!["init".into(), "rust".into(), "--force".into()])
        );
        assert_eq!(
            parse_cli_action(&[
                "hadron".into(),
                "hook".into(),
                "install".into(),
                "--all".into(),
                "--strict".into(),
            ]),
            CliAction::Hook(vec!["install".into(), "--all".into(), "--strict".into()])
        );
        assert_eq!(
            parse_cli_action(&[
                "hadron".into(),
                "eval".into(),
                "--recent".into(),
                "5".into(),
                "--json".into(),
            ]),
            CliAction::Eval(vec!["--recent".into(), "5".into(), "--json".into()])
        );
        assert_eq!(
            parse_cli_action(&["hadron".into(), "cli".into()]),
            CliAction::Cli(Vec::new())
        );
        assert_eq!(
            parse_cli_action(&[
                "hadron".into(),
                "cli".into(),
                "status".into(),
                "--json".into(),
            ]),
            CliAction::Cli(vec!["status".into(), "--json".into()])
        );
        assert_eq!(
            parse_cli_action(&["hadron".into(), "mcp".into()]),
            CliAction::Mcp(Vec::new())
        );
        assert_eq!(
            parse_cli_action(&[
                "hadron".into(),
                "mcp".into(),
                "--field".into(),
                ".hadron/field.jsonl".into(),
            ]),
            CliAction::Mcp(vec!["--field".into(), ".hadron/field.jsonl".into()])
        );
        assert_eq!(
            parse_cli_action(&["hadron".into(), "mcp".into(), "--help".into()]),
            CliAction::Mcp(vec!["--help".into()])
        );
        assert_eq!(
            parse_cli_action(&["hadron".into()]),
            CliAction::LaunchChamber
        );
    }

    #[test]
    fn test_print_help_parity_with_subcommands() {
        let help = format_help();
        for sub in ["init", "run ", "ci ", "audit-diff", "rules", "hook ", "eval", "cli ", "mcp ", "update"] {
            assert!(help.contains(sub), "help output missing `{sub}`:\n{help}");
        }
        assert!(help.contains("--pre-commit"));
        assert!(help.contains("--pre-push"));
        assert!(help.contains("--all"));
        assert!(help.contains("--staged"));
        assert!(help.contains("--working-tree"));
        assert!(help.contains("--commit"));
        assert!(help.contains("sarif"));
        assert!(help.contains("test"));
        assert!(help.contains("--strict"));
        assert!(help.contains("--recent"));
    }

    #[test]
    fn test_discover_default_seats_promotes_first_to_orchestrator() {
        let seats = discover_default_seats(
            &|bin| bin == "claude" || bin == "gemini",
            &[],
            false,
        );
        assert_eq!(seats.len(), 2);
        assert_eq!(seats[0].id.as_str(), "cli-claude");
        assert_eq!(seats[0].flavor, hadron_lattice::Flavor::Orchestrator);
        assert_eq!(seats[1].id.as_str(), "cli-gemini");
        assert_eq!(seats[1].flavor, hadron_lattice::Flavor::Worker);
    }

    #[test]
    fn test_run_cli_init_initializes_git_and_writes_team_json() {
        let dir = tempdir().unwrap();
        let repo_root = dir.path();

        let summary = run_cli_init(repo_root).expect("run_cli_init should succeed");
        assert!(summary.contains("Initialized Git repository"));
        assert!(crate::vcs::is_git_repo(repo_root));
        assert!(crate::vcs::has_commits(repo_root));
        assert!(repo_root.join(".hadron").join("team.json").exists());
    }

    #[test]
    fn test_validate_version_string() {
        assert!(validate_version_string("0.31.1").is_ok());
        assert!(validate_version_string("v0.31.1").is_ok());
        assert!(validate_version_string("1.0.0-alpha.1").is_ok());

        assert!(validate_version_string("").is_err());
        assert!(validate_version_string("v").is_err());
        assert!(validate_version_string("0.31.1; rm -rf /").is_err());
        assert!(validate_version_string("0.31.1 | sh").is_err());
        assert!(validate_version_string("0.31.1`whoami`").is_err());
        assert!(validate_version_string("0.31.1$(id)").is_err());
    }

    #[test]
    fn test_cargo_install_argv_places_tag_and_target_dir_before_package() {
        let build_dir = PathBuf::from("/home/user/.hadron/update/build");
        let argv = cargo_install_argv(Some("v0.33.74"), Some(&build_dir));
        assert_eq!(argv.last().map(String::as_str), Some("hadron"));
        let tag_pos = argv.iter().position(|a| a == "--tag").expect("--tag present");
        assert_eq!(argv.get(tag_pos + 1).map(String::as_str), Some("v0.33.74"));
        let dir_pos = argv
            .iter()
            .position(|a| a == "--target-dir")
            .expect("--target-dir present");
        assert_eq!(
            argv.get(dir_pos + 1).map(String::as_str),
            Some("/home/user/.hadron/update/build")
        );
        assert!(dir_pos + 1 < argv.len() - 1);
    }

    #[test]
    fn test_cargo_install_argv_without_tag_still_builds_off_tmpfs() {
        let build_dir = PathBuf::from("/home/user/.hadron/update/build");
        let argv = cargo_install_argv(None, Some(&build_dir));
        assert!(!argv.iter().any(|a| a == "--tag"));
        assert!(argv.windows(2).any(|w| w[0] == "--target-dir" && w[1] == "/home/user/.hadron/update/build"));
        assert_eq!(argv.last().map(String::as_str), Some("hadron"));
    }

    #[test]
    fn test_build_installer_curl_command_sets_timeouts_retries_and_output() {
        let url = "https://raw.githubusercontent.com/s0lda/hadron/v0.33.74/install.sh";
        let out = PathBuf::from("/tmp/hadron-install.sh");
        let cmd = build_installer_curl_command(url, &out);
        let args: Vec<String> = cmd
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(cmd.get_program().to_string_lossy(), "curl");
        assert!(args.windows(2).any(|w| w[0] == "--retry" && w[1] == "2"));
        assert!(args.windows(2).any(|w| w[0] == "--connect-timeout" && w[1] == "10"));
        assert!(args.windows(2).any(|w| w[0] == "--max-time" && w[1] == "30"));
        assert!(args.windows(2).any(|w| w[0] == "-w" && w[1] == "%{http_code}"));
        assert!(args.contains(&url.to_string()));
        assert!(args.windows(2).any(|w| w[0] == "-o" && w[1] == "/tmp/hadron-install.sh"));
    }

    #[test]
    fn test_build_curl_head_probe_command_sets_head_and_timeouts() {
        let url = "https://github.com/s0lda/hadron/releases/download/v0.33.84/hadron-v0.33.84-x86_64-unknown-linux-gnu.tar.gz";
        let cmd = build_curl_head_probe_command(url);
        let args: Vec<String> = cmd
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(cmd.get_program().to_string_lossy(), "curl");
        assert!(args.contains(&"-fsIL".to_string()));
        assert!(args.windows(2).any(|w| w[0] == "--connect-timeout" && w[1] == "10"));
        assert!(args.windows(2).any(|w| w[0] == "--max-time" && w[1] == "15"));
        assert_eq!(args.last().map(String::as_str), Some(url));
    }

    #[test]
    fn test_bounded_output_to_process_output_preserves_exit_and_timeout_status() {
        let ok = bounded_output_to_process_output(hadron_forge::exec::BoundedOutput {
            code: Some(0),
            stdout: b"200".to_vec(),
            stderr: Vec::new(),
            timed_out: false,
        });
        assert!(ok.status.success());
        assert_eq!(ok.stdout, b"200");

        let err = bounded_output_to_process_output(hadron_forge::exec::BoundedOutput {
            code: Some(22),
            stdout: Vec::new(),
            stderr: b"404".to_vec(),
            timed_out: false,
        });
        assert!(!err.status.success());
        assert_eq!(err.status.code(), Some(22));
        assert!(is_curl_404(&err));

        let timed_out = bounded_output_to_process_output(hadron_forge::exec::BoundedOutput {
            code: None,
            stdout: Vec::new(),
            stderr: b"curl installer timed out after 30s".to_vec(),
            timed_out: true,
        });
        assert!(!timed_out.status.success());
        assert!(!is_curl_404(&timed_out));
        assert!(String::from_utf8_lossy(&timed_out.stderr).contains("timed out"));
    }

    #[test]
    fn test_build_installer_exec_command_sets_version_and_install_dir() {
        let script = PathBuf::from("/tmp/install.sh");
        let dir = PathBuf::from("/home/user/.local/bin");

        let pinned = build_installer_exec_command(&script, Some("0.33.80"), &dir);
        let pinned_args: Vec<String> = pinned
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        if cfg!(windows) {
            assert!(pinned_args.windows(2).any(|w| w[0] == "-Version" && w[1] == "0.33.80"));
            assert!(pinned_args.windows(2).any(|w| w[0] == "-InstallDir" && w[1] == "/home/user/.local/bin"));
            assert!(pinned_args.iter().any(|a| a == "-NoShortcut"));
        } else {
            assert_eq!(pinned.get_program().to_string_lossy(), "sh");
            assert_eq!(pinned_args.first().map(String::as_str), Some("/tmp/install.sh"));
            assert!(pinned_args.windows(2).any(|w| w[0] == "--version" && w[1] == "0.33.80"));
            assert!(pinned_args.windows(2).any(|w| w[0] == "-b" && w[1] == "/home/user/.local/bin"));
        }

        let latest = build_installer_exec_command(&script, None, &dir);
        let latest_args: Vec<String> = latest
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert!(!latest_args.iter().any(|a| a == "--version" || a == "-Version"));
    }

    #[test]
    fn test_format_bounded_update_outcome_handles_success_failure_and_timeout() {
        let ok = hadron_forge::exec::BoundedOutput {
            code: Some(0),
            stdout: Vec::new(),
            stderr: Vec::new(),
            timed_out: false,
        };
        assert_eq!(format_bounded_update_outcome("Cargo install", &ok), Ok(()));

        let failed = hadron_forge::exec::BoundedOutput {
            code: Some(101),
            stdout: Vec::new(),
            stderr: b"line1\nerror: failed to compile\n".to_vec(),
            timed_out: false,
        };
        let err = format_bounded_update_outcome("Cargo install", &failed).unwrap_err();
        assert!(err.contains("exit code 101"), "{err}");
        assert!(err.contains("failed to compile"), "{err}");

        let timed_out = hadron_forge::exec::BoundedOutput {
            code: None,
            stdout: Vec::new(),
            stderr: b"installer timed out after 300s".to_vec(),
            timed_out: true,
        };
        let err = format_bounded_update_outcome("Installer", &timed_out).unwrap_err();
        assert!(err.contains("Installer timed out"), "{err}");
        assert!(err.contains("300s"), "{err}");
    }

    #[test]
    fn test_parse_cli_subcommand_args_handles_status_update_flags_and_errors() {
        let to_vec = |items: &[&str]| -> Vec<String> { items.iter().map(|s| s.to_string()).collect() };

        assert_eq!(
            parse_cli_subcommand_args(&to_vec(&[])).unwrap(),
            CliSubcommandArgs {
                action: CliSubcommandAction::Status { target: None },
                repo: None,
                team: None,
                json: false,
                help: false,
            }
        );
        assert_eq!(
            parse_cli_subcommand_args(&to_vec(&[
                "status",
                "cli-agy",
                "--repo",
                "/tmp/repo",
                "--team=/tmp/team.json",
                "--json",
            ]))
            .unwrap(),
            CliSubcommandArgs {
                action: CliSubcommandAction::Status {
                    target: Some("cli-agy".to_string()),
                },
                repo: Some(PathBuf::from("/tmp/repo")),
                team: Some(PathBuf::from("/tmp/team.json")),
                json: true,
                help: false,
            }
        );
        assert_eq!(
            parse_cli_subcommand_args(&to_vec(&["status", "all"])).unwrap().action,
            CliSubcommandAction::Status { target: None }
        );
        assert_eq!(
            parse_cli_subcommand_args(&to_vec(&["@Agy"])).unwrap().action,
            CliSubcommandAction::Status {
                target: Some("@Agy".to_string()),
            }
        );
        assert_eq!(
            parse_cli_subcommand_args(&to_vec(&["update", "all"])).unwrap().action,
            CliSubcommandAction::Update(CliUpdateTarget::All)
        );
        assert_eq!(
            parse_cli_subcommand_args(&to_vec(&["update", "cli-codex"])).unwrap().action,
            CliSubcommandAction::Update(CliUpdateTarget::Single("cli-codex".to_string()))
        );
        assert!(parse_cli_subcommand_args(&to_vec(&["--help"])).unwrap().help);
        assert!(parse_cli_subcommand_args(&to_vec(&["update"])).is_err());
        assert!(parse_cli_subcommand_args(&to_vec(&["bogus"])).is_err());
        assert!(parse_cli_subcommand_args(&to_vec(&["--bogus"])).is_err());
        assert!(parse_cli_subcommand_args(&to_vec(&["--repo"])).is_err());
        assert!(parse_cli_subcommand_args(&to_vec(&["--team="])).is_err());
    }

    #[test]
    fn test_execute_cli_subcommand_status_and_update_json_and_errors() {
        use hadron_lattice::{CliSpec, CliUpdateCommand, Flavor, QuarkId, Seat, Team, Transport};

        let dir = tempdir().unwrap();
        let mut echo_spec = CliSpec::generic("echo".into(), vec![]);
        echo_spec.version_args = Some(vec!["v2.3.4".into()]);
        echo_spec.update_cmd = Some(CliUpdateCommand::SelfSubcommand {
            args: vec!["updated".into()],
        });

        let mut seat_a = Seat::cli(QuarkId::new("cli-echo"), "custom", "m1", Flavor::Orchestrator);
        seat_a.display_name = Some("Echo".into());
        seat_a.cli = Some(echo_spec);

        let mut seat_b = Seat::cli(
            QuarkId::new("cli-missing"),
            "custom",
            "m2",
            Flavor::Worker,
        );
        seat_b.display_name = Some("Missing".into());
        seat_b.cli = Some(CliSpec::generic("hadron-nonexistent-cli-xyz".into(), vec![]));

        let mut acp_seat = Seat::cli(QuarkId::new("acp-only"), "claude", "opus", Flavor::Worker);
        acp_seat.transport = Transport::Acp;
        acp_seat.display_name = Some("AcpOnly".into());

        let team = Team {
            quarks: vec![seat_a, seat_b, acp_seat],
            ..Team::default()
        };
        let team_path = dir.path().join("team.json");
        hadron_lattice::save_team(&team_path, &team).unwrap();

        let status_args = parse_cli_subcommand_args(&[
            "status".into(),
            "--repo".into(),
            dir.path().to_string_lossy().to_string(),
            "--team".into(),
            team_path.to_string_lossy().to_string(),
            "--json".into(),
        ])
        .unwrap();
        let (code, body) = execute_cli_subcommand(&status_args, dir.path());
        assert_eq!(code, 0, "status output: {body}");
        let json: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(json["ok"], true);
        assert_eq!(json["action"], "status");
        let results = json["results"].as_array().unwrap();
        assert_eq!(results.len(), 2);
        assert_eq!(results[0]["id"], "cli-echo");
        assert_eq!(results[1]["id"], "cli-missing");
        assert_eq!(results[1]["status"], "not_found");

        #[cfg(unix)]
        {
            assert_eq!(results[0]["status"], "installed_only");

            // Targeted update for cli-echo succeeds (`echo updated` -> exit 0).
            let update_args = parse_cli_subcommand_args(&[
                "update".into(),
                "cli-echo".into(),
                "--repo".into(),
                dir.path().to_string_lossy().to_string(),
                "--team".into(),
                team_path.to_string_lossy().to_string(),
                "--json".into(),
            ])
            .unwrap();
            let (ucode, ubody) = execute_cli_subcommand(&update_args, dir.path());
            assert_eq!(ucode, 0, "update output: {ubody}");
            let ujson: serde_json::Value = serde_json::from_str(&ubody).unwrap();
            assert_eq!(ujson["ok"], true);
            assert_eq!(ujson["results"][0]["id"], "cli-echo");
            assert_eq!(ujson["results"][0]["ok"], true);
        }

        // Non-CLI target returns exit 1.
        let non_cli_args = parse_cli_subcommand_args(&[
            "status".into(),
            "acp-only".into(),
            "--team".into(),
            team_path.to_string_lossy().to_string(),
        ])
        .unwrap();
        let (ncode, nbody) = execute_cli_subcommand(&non_cli_args, dir.path());
        assert_eq!(ncode, 1);
        assert!(nbody.contains("does not use a CLI transport"), "{nbody}");

        // Invalid usage returns exit 2.
        assert_eq!(run_cli_subcommand_cli(&["update".into()], dir.path()), 2);
        assert_eq!(run_cli_subcommand_cli(&["--help".into()], dir.path()), 0);
    }

    #[test]
    fn headless_bounded_reads_reject_oversized_team_and_plan_files() {
        let dir = tempfile::tempdir().unwrap();
        let oversized_team = dir.path().join("huge-team.json");
        let oversized_plan = dir.path().join("huge-plan.md");
        let payload = vec![b'x'; MAX_HEADLESS_TEXT_FILE_BYTES + 1];
        std::fs::write(&oversized_team, &payload).unwrap();
        std::fs::write(&oversized_plan, &payload).unwrap();

        let team_err = load_cli_teams(dir.path(), Some(&oversized_team)).unwrap_err();
        assert!(
            team_err.contains("exceeds") && team_err.contains("byte limit"),
            "oversized team file must fail with bounded-read error, got: {team_err}"
        );

        let ci_cmd = HeadlessCommand::Ci {
            plan_path: oversized_plan,
            options: HeadlessOptions {
                wait: false,
                timeout_secs: 5,
                repo: Some(dir.path().to_path_buf()),
                json: false,
            },
        };
        let plan_err = run_headless_batch(ci_cmd, dir.path()).unwrap_err();
        assert!(
            plan_err.contains("exceeds") && plan_err.contains("byte limit"),
            "oversized CI plan must fail with bounded-read error, got: {plan_err}"
        );
    }
}

