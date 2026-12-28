//! Chamber binary launcher: CLI argument dispatch, field-path resolution,
//! daemon auto-spawn / shutdown lifecycle, and update relaunch.
//!
//! Lives inside the `hadron` library target (`src/lib.rs`) so `src/main.rs` stays
//! a thin entrypoint and `--lib` / `--bin hadron` share a single compilation unit.

use hadron_lattice::term::{self, Source};

#[cfg(any(feature = "gui", test))]
use crate::sys::read_lock_pid;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GluonSubcommand {
    AuditDiff,
    Rules,
    Hook,
    Eval,
    Mcp,
}

impl GluonSubcommand {
    fn as_str(self) -> &'static str {
        match self {
            Self::AuditDiff => "audit-diff",
            Self::Rules => "rules",
            Self::Hook => "hook",
            Self::Eval => "eval",
            Self::Mcp => "mcp",
        }
    }
}

const MCP_USAGE: &str = "usage: hadron mcp [<field.jsonl> | --field <field.jsonl>]";

const MCP_HELP: &str = "Run the headless Swarm MCP server over stdio, bridging tool calls to hadron-gluon.\n\
  <field.jsonl>        Optional path to field.jsonl (or repo directory containing .hadron/field.jsonl)\n\
  --field <path>       Explicit path to field.jsonl (default: ./.hadron/field.jsonl)\n\
  -h, --help           Print help information";

#[derive(Debug, Clone, PartialEq, Eq)]
enum McpCliAction {
    Help,
    Run(std::path::PathBuf),
}

fn resolve_mcp_field_target(raw: &str) -> std::path::PathBuf {
    let p = std::path::PathBuf::from(raw);
    if p.is_dir() {
        if p.file_name() == Some(std::ffi::OsStr::new(".hadron")) {
            p.join("field.jsonl")
        } else {
            p.join(".hadron").join("field.jsonl")
        }
    } else {
        p
    }
}

fn parse_mcp_args(args: &[String], cwd: &std::path::Path) -> Result<McpCliAction, String> {
    let mut field_path: Option<std::path::PathBuf> = None;
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        if arg == "-h" || arg == "--help" {
            return Ok(McpCliAction::Help);
        }
        if let Some(val) = arg.strip_prefix("--field=") {
            if val.trim().is_empty() {
                return Err("--field requires a non-empty path".to_string());
            }
            if field_path.is_some() {
                return Err("unexpected duplicate field path argument".to_string());
            }
            field_path = Some(resolve_mcp_field_target(val));
            continue;
        }
        if arg == "--field" {
            let Some(val) = it.next() else {
                return Err("--field requires a path".to_string());
            };
            if val.trim().is_empty() || val.starts_with('-') {
                return Err("--field requires a valid path".to_string());
            }
            if field_path.is_some() {
                return Err("unexpected duplicate field path argument".to_string());
            }
            field_path = Some(resolve_mcp_field_target(val));
            continue;
        }
        if arg.starts_with('-') {
            return Err(format!("unknown flag `{arg}`"));
        }
        if field_path.is_some() {
            return Err(format!("unexpected positional argument `{arg}`"));
        }
        field_path = Some(resolve_mcp_field_target(arg));
    }
    Ok(McpCliAction::Run(
        field_path.unwrap_or_else(|| cwd.join(".hadron").join("field.jsonl")),
    ))
}

/// Forwards a standalone CLI subcommand from `hadron` to `hadron_gluon`'s SSOT entrypoint,
/// returning the exact exit code (`0`/`1`/`2`/`3`).
fn dispatch_gluon_subcommand(sub: GluonSubcommand, args: Vec<String>) -> i32 {
    if sub == GluonSubcommand::Mcp {
        let cwd = std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."));
        return match parse_mcp_args(&args, &cwd) {
            Ok(McpCliAction::Help) => {
                println!("{MCP_USAGE}\n{MCP_HELP}");
                0
            }
            Ok(McpCliAction::Run(field_path)) => {
                let rt = match tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                {
                    Ok(rt) => rt,
                    Err(e) => {
                        term::error(Source::Gluon, &format!("MCP runtime error: {e:#}"));
                        return 1;
                    }
                };
                match rt.block_on(hadron_gluon::mcp_bridge::run_stdio(&field_path)) {
                    Ok(()) => 0,
                    Err(e) => {
                        term::error(Source::Gluon, &format!("MCP bridge error: {e:#}"));
                        1
                    }
                }
            }
            Err(err) => {
                term::error(Source::Gluon, &format!("mcp: {err}"));
                term::error(Source::Gluon, MCP_USAGE);
                2
            }
        };
    }
    let forwarded = std::iter::once(sub.as_str().to_string()).chain(args);
    match sub {
        GluonSubcommand::AuditDiff => hadron_gluon::cli::run_audit_diff_cli(forwarded),
        GluonSubcommand::Rules => hadron_gluon::cli::run_rules_cli(forwarded),
        GluonSubcommand::Hook => hadron_gluon::cli::run_hook_cli(forwarded),
        GluonSubcommand::Eval => match hadron_gluon::cli::run_eval_cli(forwarded) {
            Ok(code) => code,
            Err(e) => {
                term::error(Source::Gluon, &format!("eval error: {e:#}"));
                2
            }
        },
        GluonSubcommand::Mcp => unreachable!("handled above"),
    }
}

/// Main entrypoint invoked by the `hadron` binary (`src/main.rs`).
pub fn run_cli() {
    // `--no-daemon` attaches to an already-running gluon without auto-spawning one;
    // the field path is the first non-flag argument (so flag order does not matter).
    let args: Vec<String> = std::env::args().collect();

    match crate::headless_runner::parse_cli_action(&args) {
        crate::headless_runner::CliAction::Version => {
            println!("hadron {}", env!("CARGO_PKG_VERSION"));
            std::process::exit(0);
        }
        crate::headless_runner::CliAction::Help => {
            crate::headless_runner::print_help();
            std::process::exit(0);
        }
        crate::headless_runner::CliAction::Init => {
            let repo_root =
                std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."));
            match crate::headless_runner::run_cli_init(&repo_root) {
                Ok(_) => std::process::exit(0),
                Err(e) => {
                    eprintln!("Error: {e}");
                    std::process::exit(1);
                }
            }
        }
        crate::headless_runner::CliAction::Update { version } => {
            match crate::headless_runner::run_cli_update(version.as_deref()) {
                Ok(()) => std::process::exit(0),
                Err(e) => {
                    eprintln!("Error: {e}");
                    std::process::exit(1);
                }
            }
        }
        crate::headless_runner::CliAction::Batch(cmd) => {
            let repo_root =
                std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."));
            match crate::headless_runner::run_headless_batch(cmd, &repo_root) {
                Ok(()) => std::process::exit(0),
                Err(e) => {
                    eprintln!("Error: {e}");
                    std::process::exit(1);
                }
            }
        }
        crate::headless_runner::CliAction::AuditDiff(sub_args) => {
            std::process::exit(dispatch_gluon_subcommand(GluonSubcommand::AuditDiff, sub_args));
        }
        crate::headless_runner::CliAction::Rules(sub_args) => {
            std::process::exit(dispatch_gluon_subcommand(GluonSubcommand::Rules, sub_args));
        }
        crate::headless_runner::CliAction::Hook(sub_args) => {
            std::process::exit(dispatch_gluon_subcommand(GluonSubcommand::Hook, sub_args));
        }
        crate::headless_runner::CliAction::Eval(sub_args) => {
            std::process::exit(dispatch_gluon_subcommand(GluonSubcommand::Eval, sub_args));
        }
        crate::headless_runner::CliAction::Cli(sub_args) => {
            let repo_root =
                std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."));
            std::process::exit(crate::headless_runner::run_cli_subcommand_cli(
                &sub_args,
                &repo_root,
            ));
        }
        crate::headless_runner::CliAction::Mcp(sub_args) => {
            std::process::exit(dispatch_gluon_subcommand(GluonSubcommand::Mcp, sub_args));
        }
        crate::headless_runner::CliAction::LaunchChamber => {
            #[cfg(feature = "gui")]
            crate::sys::set_windows_console_visible(crate::config::load().show_console_window);
        }
    }

    let no_daemon = args.iter().any(|a| a == "--no-daemon");
    let path = resolve_field_path(&args);

    // Read BEFORE an update can run. `cargo install` replaces the binary by rename, which
    // unlinks the inode this process is executing, and `/proc/self/exe` then reads back as
    // `<path> (deleted)` — a path that does not exist. Captured here it is just the path,
    // and by the time the restart uses it the new binary is sitting at it.
    #[cfg(feature = "gui")]
    let own_exe = std::env::current_exe();

    let mut chamber_lock_file = None;
    // The gluon child we spawn ourselves (gui only), kept only so we can reap it on
    // exit — the kill itself goes by PID, uniformly, whether we spawned the daemon or
    // attached to an existing one.
    #[cfg(feature = "gui")]
    let mut spawned_gluon: Option<std::process::Child> = None;
    // The daemon's PID, read from `gluon.lock` when it was already running, or taken
    // from the child we spawned. Populated in BOTH cases so close-on-exit can target
    // it either way.
    #[cfg(feature = "gui")]
    let mut gluon_pid: Option<u32> = None;
    // A gluon holds the lock but wrote no PID (a daemon from a build predating PID
    // tracking). Lets the exit path warn instead of silently no-op'ing.
    #[cfg(feature = "gui")]
    let mut gluon_running_no_pid = false;
    if let Some(p) = &path {
        let field_path = std::path::Path::new(p);
        let field_dir = hadron_lattice::hadron_dir_of(field_path);
        let _ = std::fs::create_dir_all(&field_dir);

        // Check second chamber instance
        let chamber_lock_path = field_dir.join("chamber.lock");
        match std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .open(&chamber_lock_path)
        {
            Ok(file) => {
                #[cfg(unix)]
                {
                    use std::os::unix::io::AsRawFd;
                    let fd = file.as_raw_fd();
                    let lock_res = unsafe { libc::flock(fd, libc::LOCK_EX | libc::LOCK_NB) };
                    if lock_res == 0 {
                        chamber_lock_file = Some(file);
                    } else {
                        term::warn(
                            Source::Chamber,
                            "warning: another instance of chamber is already running.",
                        );
                    }
                }
                #[cfg(not(unix))]
                {
                    chamber_lock_file = Some(file);
                }
            }
            Err(e) => {
                term::warn(
                    Source::Chamber,
                    &format!("warning: failed to open chamber lock file: {e}"),
                );
            }
        }

        // Check if gluon is running
        let gluon_running = crate::sys::probe_gluon_running(&field_dir);

        if gluon_running {
            term::info(Source::Chamber, "gluon is running.");
            #[cfg(feature = "gui")]
            {
                gluon_pid = read_lock_pid(&field_dir.join("gluon.lock"));
                gluon_running_no_pid = gluon_pid.is_none();
            }
        } else {
            term::info(Source::Chamber, "gluon is not running.");
            // Single-command launch: bring the daemon up ourselves so the user only
            // runs the chamber. Headless (no gui) stays side-effect-free by design.
            #[cfg(feature = "gui")]
            if !no_daemon {
                let (gluon_bin, gluon_args) = crate::sys::resolve_gluon_spawn_target(field_path);
                term::info(
                    Source::Chamber,
                    &format!(
                        "auto-spawning daemon {:?} on field {:?}",
                        gluon_bin, gluon_args
                    ),
                );
                match crate::sys::spawn_gluon_for_field(
                    field_path,
                    crate::config::load().show_console_window,
                ) {
                    Ok(child) => {
                        // Record the PID up front (same value the daemon writes to
                        // gluon.lock, without the read-back race) so the exit path can
                        // terminate it exactly as it would an already-running daemon.
                        gluon_pid = Some(child.id());
                        spawned_gluon = Some(child);
                    }
                    Err(e) => term::error(
                        Source::Chamber,
                        &format!("failed to spawn hadron-gluon: {e}"),
                    ),
                }
            }
        }
    }

    #[cfg(feature = "gui")]
    {
        // Blocks until the window closes.
        crate::app::run(path.clone(), chamber_lock_file);

        let restarting = crate::app::update::restart_after_update_requested();

        // On exit, honour the user's preference: kill the daemon when enabled. We
        // terminate by PID either way — spawned-by-us or attached-to-existing — so the
        // toggle behaves identically. SIGTERM (not SIGKILL) lets gluon flush the field
        // and drop its lock cleanly before it exits.
        if should_close_gluon(crate::config::load().close_gluon_on_exit, restarting) {
            let field_dir = path
                .as_ref()
                .map(|p| hadron_lattice::hadron_dir_of(std::path::Path::new(p)))
                .unwrap_or_else(|| std::path::PathBuf::from("."));
            let spawned_pid = spawned_gluon.as_ref().map(|c| c.id());
            if path.is_some() {
                let lock_pid = read_lock_pid(&field_dir.join("gluon.lock"));
                if lock_pid.is_some() {
                    gluon_pid = lock_pid;
                }
            }
            if let Some(pid) = gluon_pid {
                // The PID may have come out of `gluon.lock`, which outlives the daemon
                // that wrote it — so check the kernel still calls that process a
                // `hadron-gluon` before signalling it.
                if hadron_lattice::sys::inspect::is_process_alive_in_dir(pid, &field_dir) {
                    term::info(
                        Source::Chamber,
                        &format!("closing hadron-gluon (PID {}) on exit...", pid),
                    );
                    hadron_lattice::sys::process::terminate_gluon_in_dir(pid, &field_dir);
                } else {
                    term::warn(
                        Source::Chamber,
                        &format!(
                            "leaving PID {} alone on exit — it is not a live \
                             hadron-gluon, so gluon.lock is stale and that PID may now belong \
                             to an unrelated process.",
                            pid
                        ),
                    );
                }
            } else if gluon_running_no_pid && spawned_gluon.is_none() {
                // A gluon holds the lock but recorded no PID, so we cannot target it.
                // This is an older daemon build predating PID tracking — surface it
                // instead of silently doing nothing.
                term::warn(
                    Source::Chamber,
                    "hadron-chamber: 'close gluon on exit' is set, but the running hadron-gluon \
                     wrote no PID to gluon.lock (likely a daemon from an older build). \
                     Rebuild and restart hadron-gluon so it records its PID.",
                );
            }
            // Always terminate and reap the child process tree if we spawned it ourselves
            // (including when `spawned_pid` was a Windows `wsl.exe` relay whose PID differs
            // from the Linux namespace `lock_pid`, or when an older daemon wrote no PID to
            // `gluon.lock`).
            if let Some(mut child) = spawned_gluon {
                if let Some(spid) = spawned_pid {
                    if Some(spid) != gluon_pid {
                        hadron_lattice::sys::process::kill_process_group(spid);
                    }
                }
                if !hadron_lattice::sys::reap_child_bounded(
                    &mut child,
                    std::time::Duration::from_secs(2),
                    "spawned hadron-gluon",
                ) {
                    term::warn(
                        Source::Chamber,
                        &format!(
                            "spawned hadron-gluon child (PID {}) did not exit within 2s after kill; skipping blocking wait.",
                            child.id()
                        ),
                    );
                }
            }
        }

        if restarting {
            // The successor decides whether to spawn a daemon by trying `gluon.lock`'s
            // flock, and the kernel only drops that when the old daemon's process is
            // gone. Relaunching straight after the SIGTERM would race it: the new
            // chamber would see the lock still held, attach to a daemon that is on its
            // way out, and come up with no swarm at all.
            #[cfg(unix)]
            if let Some(pid) = gluon_pid {
                if !wait_for_process_exit(std::path::Path::new(PROC_ROOT), pid, GLUON_EXIT_WAIT) {
                    term::warn(
                        Source::Chamber,
                        &format!(
                            "hadron-gluon (PID {}) is still running after {:?}; \
                             restarting anyway — the new chamber will attach to it rather than \
                             spawn a daemon on the new build.",
                            pid, GLUON_EXIT_WAIT
                        ),
                    );
                }
            }
            #[cfg(not(unix))]
            if let Some(pid) = gluon_pid {
                let field_dir = path
                    .as_ref()
                    .and_then(|p| std::path::Path::new(p).parent())
                    .unwrap_or(std::path::Path::new("."));
                let start = std::time::Instant::now();
                while hadron_lattice::sys::inspect::is_process_alive_in_dir(pid, field_dir) {
                    if start.elapsed() >= std::time::Duration::from_secs(10) {
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(100));
                }
            }
            match &own_exe {
                Ok(exe) => relaunch(exe, &args[1..]),
                Err(e) => term::error(
                    Source::Chamber,
                    &format!(
                        "update installed, but this process could not find its own \
                         executable to restart into ({e}). Start Hadron again by hand."
                    ),
                ),
            }
        }
    }

    #[cfg(not(feature = "gui"))]
    {
        let _ = (chamber_lock_file, no_daemon);
        run_headless(path);
    }
}

/// The name the kernel reports for the daemon in `<proc_root>/<pid>/comm`: the basename
/// of the binary `resolve_gluon_binary` runs, comfortably inside `comm`'s 15-char limit.
#[cfg(all(unix, any(feature = "gui", test)))]
const GLUON_COMM: &str = "hadron-gluon";

#[cfg(all(unix, any(feature = "gui", test)))]
const PROC_ROOT: &str = "/proc";

/// Whether `pid` may be signalled as the daemon when the chamber exits.
///
/// `gluon.lock` outlives the daemon that wrote it, so the PID read from it may name a
/// dead process whose number the OS has since handed to something else — and
/// `close_gluon_on_exit` would then SIGTERM a stranger. `<proc_root>/<pid>/comm` is the
/// kernel's own name for the process, so it settles the question. Where `/proc` is
/// absent (a non-Linux unix) there is nothing to check against and the signal goes out
/// exactly as it did before.
///
/// A `hadron-gluon` serving a DIFFERENT field still matches — `comm` carries no
/// arguments — so this bounds the blast radius to the daemon family, not to one field.
#[cfg(all(unix, any(feature = "gui", test)))]
fn pid_names_a_live_gluon(proc_root: &std::path::Path, pid: u32) -> bool {
    if !proc_root.is_dir() {
        return true;
    }
    match hadron_lattice::json_store::read_bounded_utf8(
        &proc_root.join(pid.to_string()).join("comm"),
        4 * 1024,
    ) {
        Ok(comm) => comm.trim() == GLUON_COMM,
        Err(_) => false,
    }
}

/// Whether the daemon is stopped as the chamber exits.
///
/// `close_gluon_on_exit` is the human's standing preference for an ordinary close, and it
/// is off by default — but a restart-after-update is not an ordinary close. The daemon is
/// the binary that was just replaced, and leaving it up would mean an updated chamber
/// talking to a daemon from the previous release, which is the one arrangement the
/// update was supposed to end.
#[cfg(any(feature = "gui", test))]
fn should_close_gluon(preference: bool, restarting_after_update: bool) -> bool {
    preference || restarting_after_update
}

/// How long the restart waits for the daemon it just SIGTERMed to actually be gone.
#[cfg(all(unix, any(feature = "gui", test)))]
const GLUON_EXIT_WAIT: std::time::Duration = std::time::Duration::from_secs(10);

/// Block until `pid` is no longer a live `hadron-gluon`, or the deadline passes.
/// `true` means it is gone. Bounded, because a daemon that ignores SIGTERM must delay
/// the restart, never cancel it.
#[cfg(all(unix, any(feature = "gui", test)))]
fn wait_for_process_exit(
    proc_root: &std::path::Path,
    pid: u32,
    deadline: std::time::Duration,
) -> bool {
    let start = std::time::Instant::now();
    loop {
        if !pid_names_a_live_gluon(proc_root, pid) {
            return true;
        }
        if start.elapsed() >= deadline {
            return false;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
}

/// Become the newly-installed binary, with the arguments this process was given.
///
/// `exec` rather than spawn-and-exit: it keeps the PID and hands the successor a machine
/// with no second chamber on it, so `chamber.lock` cannot be contended by our own corpse.
/// That lock was moved into `app::run` and dropped when it returned, which is what
/// released it — not the exec.
#[cfg(feature = "gui")]
fn relaunch(exe: &std::path::Path, args: &[String]) {
    term::info(
        Source::Chamber,
        &format!("restarting into the updated binary at {exe:?}..."),
    );
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        let mut cmd = std::process::Command::new(exe);
        cmd.args(args);
        // Only returns on failure.
        let e = cmd.exec();
        term::error(
            Source::Chamber,
            &format!("could not restart into {exe:?}: {e}. Start Hadron again by hand."),
        );
    }
    #[cfg(not(unix))]
    if let Err(e) =
        crate::sys::spawn_with_console_pref(exe, args, crate::config::load().show_console_window)
    {
        term::error(
            Source::Chamber,
            &format!("could not restart into {exe:?}: {e}. Start Hadron again by hand."),
        );
    }
}

#[cfg(not(feature = "gui"))]
fn run_headless(path: Option<String>) {
    match path {
        Some(p) => {
            let events =
                hadron_lattice::io::read_events(std::path::Path::new(&p)).unwrap_or_default();
            let view = crate::model::project(&events);
            term::out(
                Source::Chamber,
                &format!(
                    "{} chat row(s), {} quark(s) on roster",
                    view.messages.len(),
                    view.roster.len()
                ),
            );
        }
        None => term::info(Source::Chamber, "usage: hadron-chamber <field.jsonl>"),
    }
}

/// Resolve the field path from command line arguments.
///
/// Skips flag arguments (starting with `-`) and binary/crate names (e.g. `hadron-chamber`,
/// `hadron-gluon`), so `cargo run hadron-chamber` or `cargo run --bin hadron-chamber` does
/// not misinterpret the binary name as the field path. If an explicit path argument is given
/// that is a directory, resolves to `.hadron/field.jsonl` (or `field.jsonl`) inside that directory.
/// Otherwise defaults to `.hadron/field.jsonl` in the current directory, unless `cwd` is the
/// user's home directory under `StartupBehavior::ProjectSelector`, which returns `None` to prevent
/// polluting `~` and signals Selector mode.
pub fn resolve_field_path(args: &[String]) -> Option<String> {
    let cwd = std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."));
    let home = hadron_lattice::user_home_dir();
    let res = resolve_field_path_with_home(&cwd, args, home.as_deref());
    if let Some(ref field_file) = res {
        let repo_root = crate::vcs::repo_root_of(std::path::Path::new(field_file));
        let display_name = repo_root
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| repo_root.display().to_string());
        let mut recent =
            crate::config::RecentProject::new(repo_root.display().to_string(), display_name);
        if let Some(branch) = hadron_gluon::worktree::current_branch(repo_root) {
            recent = recent.with_branch(branch);
        }
        if let Some((distro, linux_path)) = crate::wsl::parse_wsl_unc_path(repo_root) {
            recent = recent.with_remote(crate::config::ProjectRemote::Wsl {
                distro,
                linux_path: linux_path.display().to_string(),
            });
        }
        let mut prefs = crate::config::load();
        prefs.record_project(recent);
        if let Err(e) = crate::config::save(&prefs) {
            eprintln!("chamber: failed to save recent project preferences: {e}");
        }
    }
    res
}

/// [`resolve_field_path`] with the current directory injected.
#[cfg(test)]
fn resolve_field_path_in(cwd: &std::path::Path, args: &[String]) -> Option<String> {
    resolve_field_path_with_home(cwd, args, hadron_lattice::user_home_dir().as_deref())
}

/// Joins a user-supplied relative subpath onto `base`, splitting on both `/` and `\`
/// so tilde-expanded paths always use the host OS's native path separator.
fn join_normalized_subpath(base: &std::path::Path, subpath: &str) -> std::path::PathBuf {
    let mut path = base.to_path_buf();
    for segment in subpath.split(['/', '\\']) {
        if !segment.is_empty() && segment != "." {
            path.push(segment);
        }
    }
    path
}

/// [`resolve_field_path`] with explicit `home` directory parameter for testability.
fn resolve_field_path_with_home(
    cwd: &std::path::Path,
    args: &[String],
    home: Option<&std::path::Path>,
) -> Option<String> {
    if args
        .iter()
        .any(|a| a == "--selector" || a == "--welcome" || a == "--projects")
    {
        return None;
    }

    let current_exe_name = std::env::current_exe()
        .ok()
        .and_then(|p| p.file_name().map(|s| s.to_string_lossy().to_string()));

    let explicit_arg = args.iter().skip(1).find(|a| {
        if a.starts_with('-') {
            return false;
        }
        let is_bin_name = a.as_str() == "hadron-chamber"
            || a.as_str() == "hadron-gluon"
            || a.as_str() == "hadron"
            || current_exe_name.as_deref() == Some(a.as_str());
        !is_bin_name
    });

    match explicit_arg {
        Some(raw_arg) => {
            let trimmed = raw_arg.trim().trim_matches(|c| c == '\'' || c == '"');
            if trimmed.ends_with(".jsonl") {
                return Some(trimmed.to_string());
            }

            let path_buf = if trimmed == "~" {
                home.map(|h| h.to_path_buf())
                    .unwrap_or_else(|| std::path::PathBuf::from(trimmed))
            } else if let Some(stripped) = trimmed
                .strip_prefix("~/")
                .or_else(|| trimmed.strip_prefix("~\\"))
            {
                if let Some(h) = home {
                    join_normalized_subpath(h, stripped)
                } else {
                    std::path::PathBuf::from(trimmed)
                }
            } else {
                std::path::PathBuf::from(trimmed)
            };

            let abs_path = if path_buf.is_absolute() || crate::wsl::is_wsl_unc_path(&path_buf) {
                path_buf
            } else {
                cwd.join(&path_buf)
            };

            if abs_path.is_dir() {
                let hadron_field = abs_path.join(".hadron").join("field.jsonl");
                let direct_field = abs_path.join("field.jsonl");
                if direct_field.exists() && !hadron_field.exists() {
                    Some(direct_field.to_string_lossy().to_string())
                } else {
                    let hadron_dir = abs_path.join(".hadron");
                    if !hadron_dir.exists() {
                        let _ = std::fs::create_dir_all(&hadron_dir);
                    }
                    let _ = ensure_field_file_exists(&hadron_field);
                    Some(hadron_field.to_string_lossy().to_string())
                }
            } else {
                Some(raw_arg.to_string())
            }
        }
        None => {
            let exe_dir = std::env::current_exe()
                .ok()
                .and_then(|p| p.parent().map(|d| d.to_path_buf()));
            let is_home = home.is_some_and(|h| {
                cwd == h || cwd.canonicalize().ok() == h.canonicalize().ok()
            });
            let is_install_dir = crate::config::is_install_or_system_dir(cwd, exe_dir.as_deref());

            if is_home || is_install_dir {
                let prefs = crate::config::load();
                match prefs.startup_behavior {
                    crate::config::StartupBehavior::ReopenLast => {
                        if let Some(last) = prefs.last_project() {
                            let p = std::path::Path::new(&last.path);
                            if p.is_dir()
                                && !crate::config::is_install_or_system_dir(p, exe_dir.as_deref())
                            {
                                let hadron_field = p.join(".hadron").join("field.jsonl");
                                if hadron_field.exists() {
                                    return Some(hadron_field.to_string_lossy().to_string());
                                }
                            }
                        }
                        None
                    }
                    crate::config::StartupBehavior::CurrentDir if !is_install_dir => {
                        let hadron_dir = cwd.join(".hadron");
                        if !hadron_dir.exists() {
                            let _ = std::fs::create_dir_all(&hadron_dir);
                        }
                        let default_field = hadron_dir.join("field.jsonl");
                        let _ = ensure_field_file_exists(&default_field);
                        Some(default_field.to_string_lossy().to_string())
                    }
                    crate::config::StartupBehavior::CurrentDir
                    | crate::config::StartupBehavior::ProjectSelector => None,
                }
            } else {
                let hadron_dir = cwd.join(".hadron");
                let hadron_dir = hadron_dir.as_path();
                if !hadron_dir.exists() {
                    let _ = std::fs::create_dir_all(hadron_dir);
                }
                let default_field = hadron_dir.join("field.jsonl");
                let _ = ensure_field_file_exists(&default_field);
                Some(default_field.to_string_lossy().to_string())
            }
        }
    }
}

/// Creates `path` atomically only when it does not yet exist, preventing concurrent
/// startup races from truncating an already-populated `field.jsonl` to zero bytes.
fn ensure_field_file_exists(path: &std::path::Path) -> std::io::Result<()> {
    match std::fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(path)
    {
        Ok(_) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
        Err(err) => Err(err),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The cwd's own field, as a string — what the bare arm must resolve to.
    fn field_in(dir: &std::path::Path) -> String {
        dir.join(".hadron")
            .join("field.jsonl")
            .to_string_lossy()
            .to_string()
    }

    #[test]
    fn main_rs_is_single_root_entrypoint_with_no_mod_declarations() {
        let main_src =
            std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/src/main.rs"))
                .expect("src/main.rs is readable");
        let mod_lines: Vec<&str> = main_src
            .lines()
            .map(str::trim)
            .filter(|l| l.starts_with("mod ") || l.starts_with("pub mod "))
            .collect();
        assert!(
            mod_lines.is_empty(),
            "src/main.rs must not declare crate modules (declare them in src/lib.rs only): {mod_lines:?}"
        );
    }

    #[test]
    fn test_resolve_field_path_ignores_binary_names() {
        let tmp = tempfile::tempdir().unwrap();
        let args = vec![
            "target/debug/hadron".to_string(),
            "hadron-chamber".to_string(),
        ];
        let path = resolve_field_path_in(tmp.path(), &args).unwrap();
        assert_eq!(path, field_in(tmp.path()));

        let args_gluon = vec!["target/debug/hadron".to_string(), "hadron-gluon".to_string()];
        let path_gluon = resolve_field_path_in(tmp.path(), &args_gluon).unwrap();
        assert_eq!(path_gluon, field_in(tmp.path()));
    }

    #[test]
    fn test_resolve_field_path_ignores_flags() {
        let tmp = tempfile::tempdir().unwrap();
        let args = vec![
            "target/debug/hadron".to_string(),
            "--no-daemon".to_string(),
            "hadron-chamber".to_string(),
        ];
        let path = resolve_field_path_in(tmp.path(), &args).unwrap();
        assert_eq!(path, field_in(tmp.path()));
    }

    /// The product contract: `cd /some/dir && hadron` makes `/some/dir` the workspace,
    /// creating `.hadron/field.jsonl` there. A directory with no workspace is not an
    /// error — it is a new workspace. This test exists because an earlier draft of the
    /// shipping plan proposed making a bare run REFUSE here; the cwd is the answer,
    /// always, and that must not be refactored away by accident.
    #[test]
    fn a_bare_invocation_roots_the_workspace_at_the_cwd() {
        let tmp = tempfile::tempdir().unwrap();
        let args = vec!["hadron".to_string()];
        assert_eq!(
            resolve_field_path_in(tmp.path(), &args),
            Some(field_in(tmp.path()))
        );
        assert!(
            tmp.path().join(".hadron").join("field.jsonl").exists(),
            "a bare run creates the field it resolves to"
        );
    }

    #[test]
    fn ensure_field_file_exists_creates_missing_without_truncating_existing() {
        let tmp = tempfile::tempdir().unwrap();
        let field = tmp.path().join("field.jsonl");

        ensure_field_file_exists(&field).unwrap();
        assert_eq!(std::fs::metadata(&field).unwrap().len(), 0);

        let sentinel = "{\"kind\":\"status\"}\n";
        std::fs::write(&field, sentinel).unwrap();

        ensure_field_file_exists(&field).unwrap();
        assert_eq!(std::fs::read_to_string(&field).unwrap(), sentinel);

        // Also confirm resolve_field_path_in preserves an existing field.jsonl for both
        // explicit directory arguments and bare cwd resolution.
        let repo = tmp.path().join("repo");
        let hadron_dir = repo.join(".hadron");
        std::fs::create_dir_all(&hadron_dir).unwrap();
        let repo_field = hadron_dir.join("field.jsonl");
        std::fs::write(&repo_field, sentinel).unwrap();

        let repo_arg = repo.to_string_lossy().to_string();
        assert_eq!(
            resolve_field_path_in(tmp.path(), &["hadron".into(), repo_arg]),
            Some(repo_field.to_string_lossy().to_string())
        );
        assert_eq!(std::fs::read_to_string(&repo_field).unwrap(), sentinel);

        assert_eq!(
            resolve_field_path_in(&repo, &["hadron".into()]),
            Some(repo_field.to_string_lossy().to_string())
        );
        assert_eq!(std::fs::read_to_string(&repo_field).unwrap(), sentinel);
    }

    /// Two different directories are two different swarms. Nothing is shared between
    /// them, and neither resolves back to the directory `hadron` was installed from.
    #[test]
    fn two_directories_are_two_workspaces() {
        let tmp = tempfile::tempdir().unwrap();
        let one = tmp.path().join("project_1");
        let two = tmp.path().join("project_2");
        std::fs::create_dir_all(&one).unwrap();
        std::fs::create_dir_all(&two).unwrap();

        let bare = vec!["hadron".to_string()];
        assert_eq!(resolve_field_path_in(&one, &bare), Some(field_in(&one)));
        assert_eq!(resolve_field_path_in(&two, &bare), Some(field_in(&two)));
        assert_ne!(
            resolve_field_path_in(&one, &bare),
            resolve_field_path_in(&two, &bare)
        );
    }

    /// `cargo install` places one PACKAGE's bins in one directory, and this package is
    /// the only one in the workspace that has any — because the chamber resolves
    /// `hadron-gluon` as a sibling of its own `current_exe` (`launcher.rs`) and the
    /// daemon resolves `hadron-forge-mcp` as a sibling of ITS own (`session.rs:494`).
    /// Split them across packages and two of the three fall back to a bare PATH name,
    /// silently miss, and nothing ever names a path. The manifest is the source of
    /// truth for what an install produces, and it is readable without installing.
    #[test]
    fn the_package_carries_every_binary_the_sibling_chain_needs() {
        let manifest =
            std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml"))
                .expect("own manifest is readable");
        let declared: Vec<&str> = manifest
            .split("[[bin]]")
            .skip(1)
            .filter_map(|section| {
                section
                    .lines()
                    .find_map(|l| l.trim().strip_prefix("name = "))
                    .map(|n| n.trim().trim_matches('"'))
            })
            .collect();
        for expected in ["hadron", "hadron-gluon", "hadron-forge-mcp"] {
            assert!(
                declared.contains(&expected),
                "this package must declare a [[bin]] named {expected}; without it \
                 `cargo install` leaves the sibling chain broken. Declared: {declared:?}"
            );
        }
    }

    #[test]
    fn test_resolve_field_path_accepts_explicit_jsonl_file() {
        let args = vec![
            "target/debug/hadron-chamber".to_string(),
            "custom/path/field.jsonl".to_string(),
        ];
        let path = resolve_field_path(&args).unwrap();
        assert_eq!(path, "custom/path/field.jsonl");
    }

    #[test]
    fn read_lock_pid_parses_valid_and_rejects_empty() {
        let dir = tempfile::tempdir().unwrap();

        // A valid PID line (as hadron-gluon writes it: `writeln!(f, "{}", pid)`).
        let valid = dir.path().join("valid.lock");
        std::fs::write(&valid, "213779\n").unwrap();
        assert_eq!(read_lock_pid(&valid), Some(213779));

        // The bug's root cause: a daemon predating PID tracking holds the lock but
        // leaves it empty — must read as None, not a bogus PID.
        let empty = dir.path().join("empty.lock");
        std::fs::write(&empty, "").unwrap();
        assert_eq!(read_lock_pid(&empty), None);

        // Whitespace-only and garbage are equally unusable.
        let blank = dir.path().join("blank.lock");
        std::fs::write(&blank, "  \n").unwrap();
        assert_eq!(read_lock_pid(&blank), None);

        // A missing file is None, not a panic.
        assert_eq!(read_lock_pid(&dir.path().join("nope.lock")), None);
    }

    /// `close_gluon_on_exit` SIGTERMs a PID read out of `gluon.lock`, which outlives the
    /// daemon that wrote it — so a stale lock plus a recycled PID means killing a
    /// stranger. Only a process the kernel still calls `hadron-gluon` may be signalled.
    #[cfg(unix)]
    #[test]
    fn only_a_live_hadron_gluon_may_be_signalled_on_exit() {
        let proc_root = tempfile::tempdir().unwrap();
        let comm = |pid: u32, name: &str| {
            let dir = proc_root.path().join(pid.to_string());
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("comm"), format!("{}\n", name)).unwrap();
        };

        comm(1001, "hadron-gluon");
        assert!(pid_names_a_live_gluon(proc_root.path(), 1001));

        // The hazard: the daemon died, the OS reused its number for something else.
        comm(1002, "sshd");
        assert!(!pid_names_a_live_gluon(proc_root.path(), 1002));

        // A PID with no process at all — the stale-lock case.
        assert!(!pid_names_a_live_gluon(proc_root.path(), 1003));

        // No `/proc` to consult (non-Linux unix): behave as before and signal.
        assert!(pid_names_a_live_gluon(
            &proc_root.path().join("no-such-proc"),
            1002
        ));

        // The real kernel agrees on the name this checks for.
        if std::path::Path::new("/proc/self/comm").exists() {
            let me = std::fs::read_to_string("/proc/self/comm").unwrap();
            assert!(!me.trim().is_empty());
            assert!(!pid_names_a_live_gluon(
                std::path::Path::new(PROC_ROOT),
                std::process::id()
            ));
        }
    }

    /// `close_gluon_on_exit` is off by default, and under that preference an
    /// update-restart would have left the *old* daemon running against a new chamber —
    /// exactly the split the update exists to end. A restart overrides the preference;
    /// nothing else does.
    #[test]
    fn a_restart_after_an_update_closes_the_daemon_whatever_the_preference_says() {
        assert!(
            should_close_gluon(false, true),
            "a restart must stop the old daemon"
        );
        assert!(should_close_gluon(true, true));
        assert!(
            should_close_gluon(true, false),
            "the preference still holds on its own"
        );
        assert!(
            !should_close_gluon(false, false),
            "an ordinary close with the preference off must leave the daemon alone"
        );
    }

    /// The successor decides whether to spawn a daemon from `gluon.lock`'s flock, which
    /// the kernel holds until the old daemon's process is really gone — so the restart
    /// waits for it. Bounded: a daemon that ignores SIGTERM delays the relaunch, it may
    /// never cancel it.
    #[cfg(unix)]
    #[test]
    fn the_restart_waits_for_the_daemon_to_go_but_never_forever() {
        let proc_root = tempfile::tempdir().unwrap();
        let dir = proc_root.path().join("2001");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("comm"), "hadron-gluon\n").unwrap();

        let start = std::time::Instant::now();
        assert!(
            !wait_for_process_exit(
                proc_root.path(),
                2001,
                std::time::Duration::from_millis(300)
            ),
            "a daemon that never exits must be reported as still running"
        );
        assert!(
            start.elapsed() >= std::time::Duration::from_millis(300),
            "it must actually wait"
        );
        assert!(
            start.elapsed() < std::time::Duration::from_secs(5),
            "and must not hang"
        );

        // Gone: returns at once.
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(wait_for_process_exit(proc_root.path(), 2001, GLUON_EXIT_WAIT));
    }

    #[test]
    fn test_bare_launch_in_home_dir_returns_none_under_selector_mode() {
        let home = tempfile::tempdir().unwrap();
        let bare = vec!["hadron".to_string()];
        // When cwd is home directory and no explicit path, returns None (Selector mode)
        assert_eq!(
            resolve_field_path_with_home(home.path(), &bare, Some(home.path())),
            None
        );
        // And it MUST NOT create .hadron/field.jsonl in home
        assert!(
            !home.path().join(".hadron").join("field.jsonl").exists(),
            "bare launch in home directory must not pollute home with .hadron/field.jsonl"
        );
    }

    #[test]
    fn test_bare_launch_in_install_dir_returns_none_under_selector_mode() {
        let root = tempfile::tempdir().unwrap();
        let win_install_dir = root
            .path()
            .join("Users")
            .join("User")
            .join("AppData")
            .join("Local")
            .join("Programs")
            .join("Hadron");
        std::fs::create_dir_all(&win_install_dir).unwrap();
        let bare = vec!["hadron.exe".to_string()];

        assert_eq!(
            resolve_field_path_with_home(&win_install_dir, &bare, None),
            None,
            "Start Menu launch from AppData\\Local\\Programs\\Hadron must open Project Selector"
        );
        assert!(
            !win_install_dir.join(".hadron").join("field.jsonl").exists(),
            "Start Menu launch must not create .hadron/field.jsonl in install directory"
        );

        let local_bin = root.path().join(".local").join("bin");
        std::fs::create_dir_all(&local_bin).unwrap();
        assert_eq!(
            resolve_field_path_with_home(&local_bin, &bare, None),
            None,
            "bare launch in ~/.local/bin must open Project Selector"
        );
    }

    #[test]
    fn test_selector_flags_return_none() {
        let tmp = tempfile::tempdir().unwrap();
        for flag in ["--selector", "--welcome", "--projects"] {
            let args = vec!["hadron".to_string(), flag.to_string()];
            assert_eq!(
                resolve_field_path_with_home(tmp.path(), &args, None),
                None,
                "flag {flag} must signal selector mode"
            );
        }
    }

    #[test]
    fn test_explicit_dir_arg_in_home_dir_resolves() {
        let home = tempfile::tempdir().unwrap();
        let project = home.path().join("my_project");
        std::fs::create_dir_all(&project).unwrap();

        let args = vec!["hadron".to_string(), project.to_string_lossy().to_string()];
        assert_eq!(
            resolve_field_path_with_home(home.path(), &args, Some(home.path())),
            Some(field_in(&project))
        );
    }

    #[test]
    fn test_quoted_path_args_resolve() {
        let tmp = tempfile::tempdir().unwrap();
        let folder = tmp.path().join("quoted folder");
        std::fs::create_dir_all(&folder).unwrap();

        let args_quoted = vec!["hadron".to_string(), "\"quoted folder\"".to_string()];
        let resolved_quoted =
            resolve_field_path_with_home(tmp.path(), &args_quoted, None).unwrap();
        let expected_quoted = folder.join(".hadron").join("field.jsonl");
        assert_eq!(
            resolved_quoted,
            expected_quoted.to_string_lossy().to_string()
        );
    }

    #[test]
    fn test_tilde_path_expansion() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tempfile::tempdir().unwrap();
        let repo = home.path().join("dev").join("my_repo");
        std::fs::create_dir_all(&repo).unwrap();
        let expected = repo.join(".hadron").join("field.jsonl").to_string_lossy().to_string();

        for input in ["~/dev/my_repo", r"~\dev\my_repo", r"~/dev\my_repo"] {
            let args = vec!["hadron".to_string(), input.to_string()];
            let resolved =
                resolve_field_path_with_home(tmp.path(), &args, Some(home.path())).unwrap();
            assert_eq!(resolved, expected, "tilde expansion failed for input `{input}`");
        }
    }

    #[test]
    fn test_join_normalized_subpath_normalizes_separators() {
        let base = std::path::Path::new("home_root");
        let expected = base.join("dev").join("my_repo");
        assert_eq!(join_normalized_subpath(base, "dev/my_repo"), expected);
        assert_eq!(join_normalized_subpath(base, r"dev\my_repo"), expected);
        assert_eq!(join_normalized_subpath(base, r"dev/./my_repo\"), expected);
        assert_eq!(join_normalized_subpath(base, ""), base.to_path_buf());
    }

    #[test]
    fn test_dispatch_gluon_subcommand_forwards_help_and_usage_errors() {
        assert_eq!(
            dispatch_gluon_subcommand(GluonSubcommand::AuditDiff, vec!["--help".into()]),
            0
        );
        assert_eq!(
            dispatch_gluon_subcommand(GluonSubcommand::AuditDiff, vec!["--bogus".into()]),
            2
        );
        assert_eq!(
            dispatch_gluon_subcommand(GluonSubcommand::Rules, vec!["--help".into()]),
            0
        );
        assert_eq!(
            dispatch_gluon_subcommand(GluonSubcommand::Rules, vec!["init".into()]),
            2
        );
        assert_eq!(
            dispatch_gluon_subcommand(GluonSubcommand::Hook, vec!["--help".into()]),
            0
        );
        assert_eq!(
            dispatch_gluon_subcommand(GluonSubcommand::Hook, vec!["--bogus".into()]),
            2
        );
        assert_eq!(
            dispatch_gluon_subcommand(GluonSubcommand::Eval, vec!["--help".into()]),
            0
        );
        assert_eq!(
            dispatch_gluon_subcommand(GluonSubcommand::Eval, vec!["--bogus".into()]),
            2
        );

        let missing = tempfile::tempdir().unwrap();
        let missing_field = missing.path().join("missing-field.jsonl");
        assert_eq!(
            dispatch_gluon_subcommand(
                GluonSubcommand::Eval,
                vec![missing_field.to_string_lossy().to_string()],
            ),
            2
        );
        assert_eq!(
            dispatch_gluon_subcommand(GluonSubcommand::Mcp, vec!["--help".into()]),
            0
        );
        assert_eq!(
            dispatch_gluon_subcommand(GluonSubcommand::Mcp, vec!["-h".into()]),
            0
        );
        assert_eq!(
            dispatch_gluon_subcommand(GluonSubcommand::Mcp, vec!["--bogus".into()]),
            2
        );
        assert_eq!(
            dispatch_gluon_subcommand(GluonSubcommand::Mcp, vec!["--field".into()]),
            2
        );

        let tmp = tempfile::tempdir().unwrap();
        assert_eq!(
            crate::headless_runner::run_cli_subcommand_cli(&["--help".into()], tmp.path()),
            0
        );
        assert_eq!(
            crate::headless_runner::run_cli_subcommand_cli(&["--bogus".into()], tmp.path()),
            2
        );
    }

    #[test]
    fn test_parse_mcp_args_resolves_default_flag_and_dir_targets() {
        let tmp = tempfile::tempdir().unwrap();
        let cwd = tmp.path();

        assert_eq!(
            parse_mcp_args(&[], cwd).unwrap(),
            McpCliAction::Run(cwd.join(".hadron").join("field.jsonl"))
        );
        assert_eq!(
            parse_mcp_args(&["--help".into()], cwd).unwrap(),
            McpCliAction::Help
        );
        assert_eq!(
            parse_mcp_args(&["-h".into()], cwd).unwrap(),
            McpCliAction::Help
        );
        assert_eq!(
            parse_mcp_args(&["custom/field.jsonl".into()], cwd).unwrap(),
            McpCliAction::Run(std::path::PathBuf::from("custom/field.jsonl"))
        );
        assert_eq!(
            parse_mcp_args(&["--field".into(), "alt/field.jsonl".into()], cwd).unwrap(),
            McpCliAction::Run(std::path::PathBuf::from("alt/field.jsonl"))
        );
        assert_eq!(
            parse_mcp_args(&["--field=eq/field.jsonl".into()], cwd).unwrap(),
            McpCliAction::Run(std::path::PathBuf::from("eq/field.jsonl"))
        );

        let repo_dir = tmp.path().join("repo");
        let hadron_dir = repo_dir.join(".hadron");
        std::fs::create_dir_all(&hadron_dir).unwrap();
        assert_eq!(
            parse_mcp_args(&[repo_dir.to_string_lossy().to_string()], cwd).unwrap(),
            McpCliAction::Run(hadron_dir.join("field.jsonl"))
        );
        assert_eq!(
            parse_mcp_args(&[hadron_dir.to_string_lossy().to_string()], cwd).unwrap(),
            McpCliAction::Run(hadron_dir.join("field.jsonl"))
        );

        assert!(parse_mcp_args(&["--bogus".into()], cwd).is_err());
        assert!(parse_mcp_args(&["--field".into()], cwd).is_err());
        assert!(parse_mcp_args(&["--field=".into()], cwd).is_err());
        assert!(parse_mcp_args(&["a.jsonl".into(), "b.jsonl".into()], cwd).is_err());
    }
}
