use std::path::{Path, PathBuf};
use hadron_lattice::io::append_event;
use hadron_lattice::term::{self, Source};
use hadron_lattice::{Actor, Event, Kind};

/// High-level actions parsed from CLI arguments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CliAction {
    Version,
    Help,
    Init,
    Update { version: Option<String> },
    Batch(HeadlessCommand),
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
        _ => CliAction::LaunchChamber,
    }
}

/// Prints top-level CLI help text.
pub fn print_help() {
    let version = env!("CARGO_PKG_VERSION");
    println!("Hadron {version}");
    println!("A desktop chamber for orchestrating a swarm of AI coding agents across isolated git worktrees\n");
    println!("USAGE:");
    println!("    hadron [OPTIONS] [FIELD_PATH]");
    println!("    hadron <SUBCOMMAND>\n");
    println!("OPTIONS:");
    println!("    -h, --help       Print help information");
    println!("    -V, --version    Print version information");
    println!("    --no-daemon      Attach to an already-running gluon daemon without auto-spawning one\n");
    println!("SUBCOMMANDS:");
    println!("    init                    Initialize Git repository and auto-discover Quark roster");
    println!("    run <prompt>            Run a single headless swarm turn");
    println!("    ci [--plan <path>]      Run autonomous headless CI execution");
    println!("    update [--version <v>]  Self-update to latest or specific release version");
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
    let (pkg, head) = CARGO_INSTALL_ARGV
        .split_last()
        .expect("CARGO_INSTALL_ARGV carries at least a program and a package");
    let mut argv: Vec<String> = head.iter().map(|s| s.to_string()).collect();
    if let Some(t) = tag {
        argv.push("--tag".into());
        argv.push(t.into());
    }
    if let Some(dir) = build_dir {
        argv.push("--target-dir".into());
        argv.push(dir.to_string_lossy().into_owned());
    }
    argv.push(pkg.to_string());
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

/// Builds the bounded, retrying `curl` command used to download `install.sh` / `install.ps1`.
pub fn build_installer_curl_command(url: &str, script_path: &Path) -> std::process::Command {
    let mut curl_cmd = std::process::Command::new("curl");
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
        .arg(script_path)
        .stdin(std::process::Stdio::null());
    hide_console_window(&mut curl_cmd);
    curl_cmd
}

/// Returns `true` when `curl -w %{http_code}` reported HTTP 404.
pub fn is_curl_404(out: &std::process::Output) -> bool {
    let code = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    code.trim() == "404" || stderr.contains("404")
}

const INSTALLER_FETCH_DEADLINE: std::time::Duration = std::time::Duration::from_secs(30);

fn bounded_output_to_process_output(out: hadron_forge::exec::BoundedOutput) -> std::process::Output {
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
    let path_str = exe.to_string_lossy();
    if path_str.contains(".cargo") {
        let tag = target_version.map(|v| format!("v{}", v.trim_start_matches('v')));
        let argv = cargo_install_argv(tag.as_deref(), update_build_dir().as_deref());
        let mut cmd = std::process::Command::new(&argv[0]);
        cmd.args(&argv[1..])
            .stdin(std::process::Stdio::null())
            .env("GIT_TERMINAL_PROMPT", "0");
        term::info(Source::Chamber, &format!("Executing cargo: {:?}", cmd));
        let status = cmd.status().map_err(|e| format!("Failed to run cargo: {e}"))?;
        if status.success() {
            term::info(Source::Chamber, "Hadron updated successfully via Cargo.");
            Ok(())
        } else {
            Err(format!("Cargo install failed with status: {status}"))
        }
    } else {
        let parent = exe.parent().ok_or_else(|| "Failed to resolve binary directory".to_string())?;
        let update_dir = update_dir()
            .unwrap_or_else(|| std::env::temp_dir().join("hadron-update"));
        std::fs::create_dir_all(&update_dir)
            .map_err(|e| format!("Failed to create update directory: {e}"))?;

        let is_windows = cfg!(windows);
        let script_filename = if is_windows { "install.ps1" } else { "install.sh" };
        let script_path = update_dir.join(script_filename);

        term::info(Source::Chamber, "Downloading installer script...");
        if let Some(v) = target_version {
            let (tagged_url, fallback_url) =
                installer_script_urls(v.trim_start_matches('v'), script_filename);
            match fetch_installer_script(&tagged_url, &script_path) {
                Ok((_, ref o)) if o.status.success() => {}
                Ok((_, o)) if is_curl_404(&o) => {
                    term::warn(
                        Source::Chamber,
                        &format!(
                            "Tag-pinned installer {tagged_url} returned 404; falling back to {fallback_url}"
                        ),
                    );
                    let (_, fb_out) = fetch_installer_script(&fallback_url, &script_path)
                        .map_err(|e| format!("Failed to invoke curl: {e}"))?;
                    if !fb_out.status.success() {
                        return Err(format!(
                            "Failed to download installer: {}",
                            String::from_utf8_lossy(&fb_out.stderr)
                        ));
                    }
                }
                Ok((_, o)) => {
                    return Err(format!(
                        "Failed to download installer: {}",
                        String::from_utf8_lossy(&o.stderr)
                    ));
                }
                Err(e) => return Err(format!("Failed to invoke curl: {e}")),
            }
        } else {
            let url = installer_main_url(script_filename);
            let (_, curl_out) = fetch_installer_script(&url, &script_path)
                .map_err(|e| format!("Failed to invoke curl: {e}"))?;
            if !curl_out.status.success() {
                return Err(format!(
                    "Failed to download installer: {}",
                    String::from_utf8_lossy(&curl_out.stderr)
                ));
            }
        }

        let mut cmd = if is_windows {
            let mut c = crate::sys::hidden_powershell_base_command();
            c.args([
                "-ExecutionPolicy",
                "Bypass",
                "-File",
            ]);
            c.arg(&script_path);
            if let Some(v) = target_version {
                c.args(["-Version", v]);
            }
            c.args(["-InstallDir", &parent.to_string_lossy(), "-NoShortcut"]);
            c
        } else {
            let mut c = std::process::Command::new("sh");
            c.arg(&script_path);
            if let Some(v) = target_version {
                c.args(["--version", v]);
            }
            c.args(["-b", &parent.to_string_lossy()]);
            c
        };
        cmd.stdin(std::process::Stdio::null());
        hide_console_window(&mut cmd);
        term::info(Source::Chamber, &format!("Executing installer: {:?}", cmd));
        let status = cmd.status().map_err(|e| format!("Failed to run installer: {e}"))?;
        if status.success() {
            term::info(Source::Chamber, "Hadron updated successfully.");
            Ok(())
        } else {
            Err(format!("Installer failed with status: {status}"))
        }
    }
}

/// Subcommands supported by Hadron in headless runner mode.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HeadlessCommand {
    Run { prompt: String },
    Ci { plan_path: PathBuf },
}

/// Parses CLI arguments into a `HeadlessCommand` if matching `run` or `ci`.
pub fn parse_headless_command(args: &[String]) -> Option<HeadlessCommand> {
    if args.len() < 2 {
        return None;
    }
    match args[1].as_str() {
        "run" => {
            if args.len() >= 3 {
                Some(HeadlessCommand::Run {
                    prompt: args[2..].join(" "),
                })
            } else {
                None
            }
        }
        "ci" => {
            let mut plan_path = None;
            let mut iter = args[2..].iter();
            while let Some(arg) = iter.next() {
                if arg == "--plan" {
                    if let Some(val) = iter.next() {
                        plan_path = Some(PathBuf::from(val));
                    }
                } else if !arg.starts_with("--") {
                    plan_path = Some(PathBuf::from(arg));
                }
            }
            plan_path.map(|p| HeadlessCommand::Ci { plan_path: p })
        }
        _ => None,
    }
}

/// Executes a headless batch command, appending a turn event to the field.
pub fn run_headless_batch(cmd: HeadlessCommand, repo_root: &Path) -> Result<(), String> {
    let field_path = repo_root.join(".hadron").join("field.jsonl");
    if let Some(parent) = field_path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }

    match cmd {
        HeadlessCommand::Run { prompt } => {
            term::info(
                Source::Chamber,
                &format!("Headless Runner: Submitting prompt to swarm: \"{}\"", prompt),
            );
            let ev = Event::new(Actor::Human, None, Kind::Message { body: prompt });
            append_event(&field_path, &ev).map_err(|e| format!("Failed to append event: {e}"))?;
            term::info(Source::Chamber, "Turn submitted successfully to field.");
            Ok(())
        }
        HeadlessCommand::Ci { plan_path } => {
            let resolved_plan = if plan_path.is_absolute() {
                plan_path
            } else {
                repo_root.join(plan_path)
            };

            if !resolved_plan.exists() {
                return Err(format!("Plan file not found: {}", resolved_plan.display()));
            }

            term::info(
                Source::Chamber,
                &format!("Headless CI: Executing plan at {}", resolved_plan.display()),
            );
            let content = std::fs::read_to_string(&resolved_plan)
                .map_err(|e| format!("Failed to read plan: {e}"))?;
            let prompt = format!(
                "Execute CI plan: {}\n\nContent:\n{}",
                resolved_plan.display(),
                content
            );
            let ev = Event::new(Actor::Human, None, Kind::Message { body: prompt });
            append_event(&field_path, &ev).map_err(|e| format!("Failed to append event: {e}"))?;
            term::info(Source::Chamber, "CI plan submitted successfully to field.");
            Ok(())
        }
    }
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
                prompt: "Fix the bug".into()
            })
        );
    }

    #[test]
    fn test_parse_headless_command_ci_flag() {
        let args = vec![
            "hadron".into(),
            "ci".into(),
            "--plan".into(),
            ".hadron/docs/plans/task.md".into(),
        ];
        let cmd = parse_headless_command(&args);
        assert_eq!(
            cmd,
            Some(HeadlessCommand::Ci {
                plan_path: PathBuf::from(".hadron/docs/plans/task.md")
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
                plan_path: PathBuf::from(".hadron/docs/plans/task.md")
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
        };
        let res = run_headless_batch(cmd, repo_root);
        assert!(res.is_ok());

        let field_path = repo_root.join(".hadron").join("field.jsonl");
        assert!(field_path.exists());

        let events = read_events(&field_path).unwrap();
        assert_eq!(events.len(), 1);
        match &events[0].kind {
            Kind::Message { body } => assert_eq!(body, "Refactor router"),
            _ => panic!("Expected Message event"),
        }
    }

    #[test]
    fn test_run_headless_batch_ci_missing_plan() {
        let dir = tempdir().unwrap();
        let repo_root = dir.path();

        let cmd = HeadlessCommand::Ci {
            plan_path: PathBuf::from("non_existent_plan.md"),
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
        };
        let res = run_headless_batch(cmd, repo_root);
        assert!(res.is_ok());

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
            CliAction::Batch(HeadlessCommand::Run { prompt: "test prompt".into() })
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
            parse_cli_action(&["hadron".into()]),
            CliAction::LaunchChamber
        );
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
}

