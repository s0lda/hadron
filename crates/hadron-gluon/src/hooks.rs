//! Managed Git audit hook installer, uninstaller, and status inspector (`hadron hook`).
//!
//! Installs marker-delimited (`# >>> hadron-audit-hook` / `# <<< hadron-audit-hook`)
//! shell snippets into `pre-commit` / `pre-push` hooks so `hadron audit-diff` runs
//! automatically without clobbering existing user-authored hook scripts.

use std::path::{Component, Path, PathBuf};

use hadron_lattice::term::{self, Source};
use serde::Serialize;

/// Opening delimiter for Hadron's managed block inside a Git hook file.
pub const HOOK_BLOCK_START: &str = "# >>> hadron-audit-hook";

/// Closing delimiter for Hadron's managed block inside a Git hook file.
pub const HOOK_BLOCK_END: &str = "# <<< hadron-audit-hook";

const DEFAULT_HOOK_SHEBANG: &str = "#!/usr/bin/env sh";

pub(crate) const HOOK_USAGE: &str = "usage: hadron-gluon hook [install [--pre-commit | --pre-push | --all] [--strict] [--force] | uninstall [--pre-commit | --pre-push | --all] | status [--json]] [--repo <path>]";

const HOOK_HELP: &str = "Manage Git audit hooks that run `hadron audit-diff` on commit or push.\n\
  install              install or update marker-delimited hook blocks (default: pre-commit)\n\
    --pre-commit       target the `pre-commit` hook (`hadron audit-diff --staged`)\n\
    --pre-push         target the `pre-push` hook (each pushed ref: `audit-diff --base <remote> --head <local>`)\n\
    --all              target both `pre-commit` and `pre-push`\n\
    --strict           add `--strict` so warnings also abort the hook\n\
    --force            replace incompatible non-shell or malformed hooks\n\
  uninstall            remove only Hadron's managed block from hooks (default: all)\n\
    --pre-commit       remove only from `pre-commit`\n\
    --pre-push         remove only from `pre-push`\n\
    --all              remove from both `pre-commit` and `pre-push`\n\
  status               inspect installed Hadron hook blocks (default action)\n\
    --json             emit machine-readable JSON status\n\
  --repo <path>        repository or worktree path (default: current directory)\n\
  -h, --help           print help information\n\
Exit status: 0 success, 1 repository/hook/security error, 2 usage error.";

/// Git hook kind managed by `hadron hook`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum GitHookKind {
    PreCommit,
    PrePush,
}

impl GitHookKind {
    /// Standard Git hook filename under the hooks directory.
    pub fn filename(self) -> &'static str {
        match self {
            Self::PreCommit => "pre-commit",
            Self::PrePush => "pre-push",
        }
    }

}

/// Install state of one Git hook file, as reported by `hadron hook status`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum HookInstallState {
    Installed,
    InstalledNotExecutable,
    UnmanagedHookPresent,
    Malformed,
    NotInstalled,
}

/// Parsed action for `hadron hook`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HookAction {
    Install {
        targets: Vec<GitHookKind>,
        strict: bool,
        force: bool,
    },
    Uninstall {
        targets: Vec<GitHookKind>,
    },
    Status,
}

/// Parsed CLI options for `hadron hook`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HookArgs {
    pub action: HookAction,
    pub repo: Option<PathBuf>,
    pub json: bool,
    pub help: bool,
}

/// Status of an individual Git hook file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SingleHookStatus {
    pub hook: GitHookKind,
    pub path: String,
    pub installed: bool,
    pub strict: bool,
    pub executable: bool,
    pub has_user_hook: bool,
    pub state: HookInstallState,
}

/// Full status report returned by `hadron hook status --json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct HookStatusReport {
    pub ok: bool,
    pub repo_root: String,
    pub hooks_dir: String,
    pub hooks: Vec<SingleHookStatus>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Returns `true` when `args` starts with `"hook"`.
pub(crate) fn is_hook_invocation<I: IntoIterator<Item = String>>(args: I) -> bool {
    args.into_iter().next().as_deref() == Some("hook")
}

/// Parses `hook` CLI arguments (expecting `"hook"` as the first element, matching `std::env::args().skip(1)`).
pub fn parse_hook_args<I: IntoIterator<Item = String>>(args: I) -> Result<HookArgs, String> {
    let mut it = args.into_iter();
    let _subcmd = it.next();
    let mut repo: Option<PathBuf> = None;
    let mut pre_commit = false;
    let mut pre_push = false;
    let mut all = false;
    let mut strict = false;
    let mut force = false;
    let mut json = false;
    let mut help = false;
    let mut positionals: Vec<String> = Vec::new();

    while let Some(arg) = it.next() {
        let (flag, inline) = match arg.split_once('=') {
            Some((f, v)) if f.starts_with("--") => (f.to_string(), Some(v.to_string())),
            _ => (arg.clone(), None),
        };
        match flag.as_str() {
            "-h" | "--help" => {
                if inline.is_some() {
                    return Err(format!("{flag} does not take a value"));
                }
                help = true;
            }
            "--pre-commit" => {
                if inline.is_some() {
                    return Err("--pre-commit does not take a value".to_string());
                }
                pre_commit = true;
            }
            "--pre-push" => {
                if inline.is_some() {
                    return Err("--pre-push does not take a value".to_string());
                }
                pre_push = true;
            }
            "--all" => {
                if inline.is_some() {
                    return Err("--all does not take a value".to_string());
                }
                all = true;
            }
            "--strict" => {
                if inline.is_some() {
                    return Err("--strict does not take a value".to_string());
                }
                strict = true;
            }
            "--force" => {
                if inline.is_some() {
                    return Err("--force does not take a value".to_string());
                }
                force = true;
            }
            "--json" => {
                if inline.is_some() {
                    return Err("--json does not take a value".to_string());
                }
                json = true;
            }
            "--repo" => {
                let value = match inline {
                    Some(v) => {
                        if v.trim().is_empty() {
                            return Err("--repo requires a path".to_string());
                        }
                        v
                    }
                    None => {
                        let Some(v) = it.next() else {
                            return Err("--repo requires a path".to_string());
                        };
                        if v.trim().is_empty() || v.starts_with('-') {
                            return Err("--repo requires a valid path".to_string());
                        }
                        v
                    }
                };
                repo = Some(PathBuf::from(value));
            }
            other if other.starts_with('-') => {
                return Err(format!("unexpected flag for hook: {other}"));
            }
            positional => positionals.push(positional.to_string()),
        }
    }

    if help {
        return Ok(HookArgs {
            action: HookAction::Status,
            repo,
            json,
            help: true,
        });
    }

    if positionals.len() > 1 {
        return Err(format!(
            "unexpected extra argument for hook: {}",
            positionals[1]
        ));
    }

    let select_targets = |default_all: bool| -> Vec<GitHookKind> {
        if all {
            return vec![GitHookKind::PreCommit, GitHookKind::PrePush];
        }
        let mut out = Vec::new();
        if pre_commit {
            out.push(GitHookKind::PreCommit);
        }
        if pre_push {
            out.push(GitHookKind::PrePush);
        }
        if out.is_empty() {
            if default_all {
                vec![GitHookKind::PreCommit, GitHookKind::PrePush]
            } else {
                vec![GitHookKind::PreCommit]
            }
        } else {
            out
        }
    };

    let action = match positionals.first().map(String::as_str) {
        Some("install") => {
            if json {
                return Err("--json is only valid with `hook status`".to_string());
            }
            HookAction::Install {
                targets: select_targets(false),
                strict,
                force,
            }
        }
        Some("uninstall") => {
            if strict {
                return Err("--strict is only valid with `hook install`".to_string());
            }
            if force {
                return Err("--force is only valid with `hook install`".to_string());
            }
            if json {
                return Err("--json is only valid with `hook status`".to_string());
            }
            HookAction::Uninstall {
                targets: select_targets(true),
            }
        }
        None | Some("status") => {
            if strict {
                return Err("--strict is only valid with `hook install`".to_string());
            }
            if force {
                return Err("--force is only valid with `hook install`".to_string());
            }
            if pre_commit || pre_push || all {
                return Err(
                    "--pre-commit, --pre-push, and --all are only valid with `install` or `uninstall`"
                        .to_string(),
                );
            }
            HookAction::Status
        }
        Some(other) => {
            return Err(format!(
                "unknown hook action {other:?} (expected install, uninstall, or status)"
            ));
        }
    };

    Ok(HookArgs {
        action,
        repo,
        json,
        help: false,
    })
}

/// Executes the `hadron hook` / `hadron-gluon hook` CLI subcommand, returning exit code `0`/`1`/`2`.
///
/// Expects `args` to start with `"hook"` (matching `std::env::args().skip(1)`).
/// Shared as SSOT by `hadron` and `hadron-gluon`.
pub fn run_hook_cli<I: IntoIterator<Item = String>>(args: I) -> i32 {
    let parsed = match parse_hook_args(args) {
        Ok(p) => p,
        Err(err) => {
            term::error(Source::Gluon, &format!("hook: {err}"));
            term::error(Source::Gluon, HOOK_USAGE);
            return 2;
        }
    };
    if parsed.help {
        println!("{HOOK_USAGE}\n{HOOK_HELP}");
        return 0;
    }
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let (code, output) = execute_hook_cli(&parsed, &cwd);
    if !output.is_empty() {
        if code == 0 {
            println!("{output}");
        } else if parsed.json {
            println!("{output}");
        } else {
            eprintln!("{output}");
        }
    }
    code
}

/// Pure testable executor for [`HookArgs`], returning `(exit_code, output)`.
pub fn execute_hook_cli(parsed: &HookArgs, cwd: &Path) -> (i32, String) {
    let repo = parsed.repo.as_deref().unwrap_or(cwd);
    let resolved = match resolve_hooks_location(repo) {
        Ok(loc) => loc,
        Err(err) => {
            if parsed.json {
                let payload = HookStatusReport {
                    ok: false,
                    repo_root: repo.display().to_string(),
                    hooks_dir: String::new(),
                    hooks: Vec::new(),
                    error: Some(err),
                };
                let body = serde_json::to_string_pretty(&payload).unwrap_or_else(|e| {
                    format!("{{\"ok\":false,\"error\":\"json serialization failed: {e}\"}}")
                });
                return (1, body);
            }
            return (1, format!("hook: {err}"));
        }
    };

    match &parsed.action {
        HookAction::Install {
            targets,
            strict,
            force,
        } => {
            let mut outcomes = Vec::new();
            for &kind in targets {
                match install_single_hook(&resolved, kind, *strict, *force) {
                    Ok(line) => outcomes.push(line),
                    Err(err) => return (1, format!("hook install ({}): {err}", kind.filename())),
                }
            }
            (0, outcomes.join("\n"))
        }
        HookAction::Uninstall { targets } => {
            let mut outcomes = Vec::new();
            for &kind in targets {
                match uninstall_single_hook(&resolved, kind) {
                    Ok(line) => outcomes.push(line),
                    Err(err) => return (1, format!("hook uninstall ({}): {err}", kind.filename())),
                }
            }
            (0, outcomes.join("\n"))
        }
        HookAction::Status => {
            let mut statuses = Vec::with_capacity(2);
            for kind in [GitHookKind::PreCommit, GitHookKind::PrePush] {
                match inspect_single_hook(&resolved, kind) {
                    Ok(st) => statuses.push(st),
                    Err(err) => {
                        if parsed.json {
                            let payload = HookStatusReport {
                                ok: false,
                                repo_root: resolved.toplevel.display().to_string(),
                                hooks_dir: resolved.hooks_dir.display().to_string(),
                                hooks: statuses,
                                error: Some(err),
                            };
                            let body = serde_json::to_string_pretty(&payload).unwrap_or_else(|e| {
                                format!(
                                    "{{\"ok\":false,\"error\":\"json serialization failed: {e}\"}}"
                                )
                            });
                            return (1, body);
                        }
                        return (1, format!("hook status ({}): {err}", kind.filename()));
                    }
                }
            }
            if parsed.json {
                let payload = HookStatusReport {
                    ok: true,
                    repo_root: resolved.toplevel.display().to_string(),
                    hooks_dir: resolved.hooks_dir.display().to_string(),
                    hooks: statuses,
                    error: None,
                };
                let body = serde_json::to_string_pretty(&payload).unwrap_or_else(|e| {
                    format!("{{\"ok\":false,\"error\":\"json serialization failed: {e}\"}}")
                });
                (0, body)
            } else {
                let mut lines = vec![format!(
                    "Git hooks directory: {}",
                    resolved.hooks_dir.display()
                )];
                for st in statuses {
                    let detail = match st.state {
                        HookInstallState::Installed => {
                            let mode = if st.strict { "strict" } else { "standard" };
                            let user = if st.has_user_hook {
                                ", preserves user hook"
                            } else {
                                ""
                            };
                            format!("installed ({mode}, executable{user})")
                        }
                        HookInstallState::InstalledNotExecutable => {
                            let mode = if st.strict { "strict" } else { "standard" };
                            format!("installed ({mode}, NOT executable — run `hadron hook install` to fix)")
                        }
                        HookInstallState::UnmanagedHookPresent => {
                            "not installed (existing user hook present)".to_string()
                        }
                        HookInstallState::Malformed => {
                            "malformed hadron-audit-hook markers (run `hadron hook install --force`)"
                                .to_string()
                        }
                        HookInstallState::NotInstalled => "not installed".to_string(),
                    };
                    lines.push(format!("- {}: {detail}", st.hook.filename()));
                }
                (0, lines.join("\n"))
            }
        }
    }
}

#[derive(Debug, Clone)]
struct ResolvedHooksLocation {
    toplevel: PathBuf,
    hooks_dir: PathBuf,
}

fn lexical_clean(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                if !matches!(
                    out.components().next_back(),
                    None | Some(Component::RootDir | Component::Prefix(_))
                ) {
                    out.pop();
                }
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

fn reject_symlink_components_under(root: &Path, target: &Path) -> Result<(), String> {
    let Ok(rel) = target.strip_prefix(root) else {
        return Ok(());
    };
    let mut cur = root.to_path_buf();
    for comp in rel.components() {
        cur.push(comp.as_os_str());
        match std::fs::symlink_metadata(&cur) {
            Ok(meta) => {
                if meta.file_type().is_symlink() {
                    return Err(format!(
                        "refusing symlink in hooks directory path: {}",
                        cur.display()
                    ));
                }
                if !meta.file_type().is_dir() {
                    return Err(format!(
                        "hooks path component is not a directory: {}",
                        cur.display()
                    ));
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => break,
            Err(e) => {
                return Err(format!("cannot inspect hooks path {}: {e}", cur.display()));
            }
        }
    }
    Ok(())
}

/// Anchors a lexically cleaned `hooks_dir` under `canon_toplevel` or `canon_common`
/// by walking ancestors top-down (shallowest first) and matching canonicalized prefixes.
///
/// This handles platform path aliases above the repository root (such as Windows 8.3
/// short paths like `C:\Users\RUNNER~1\...` vs `C:\Users\runneradmin\...`, drive-letter
/// casing, or macOS `/var` -> `/private/var` symlinks) even when the leaf hooks directory
/// does not exist yet on disk, while matching shallowest-first so symlinks *inside* the
/// repository or common git dir are preserved in the returned tail for symlink rejection.
fn anchor_hooks_dir_under_allowed_roots(
    clean_hooks: &Path,
    canon_toplevel: &Path,
    canon_common: &Path,
) -> Option<PathBuf> {
    let comps: Vec<Component<'_>> = clean_hooks.components().collect();
    let mut prefix = PathBuf::new();
    for (idx, comp) in comps.iter().enumerate() {
        prefix.push(comp.as_os_str());
        // Never canonicalize a bare Windows drive/UNC prefix (e.g. `C:` without `\`),
        // which resolves relative to that drive's current working directory.
        if matches!(comp, Component::Prefix(_)) {
            continue;
        }
        match std::fs::symlink_metadata(&prefix) {
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => break,
            Err(_) => continue,
        }
        if let Ok(canon_prefix) = hadron_lattice::sys::paths::canonicalize(&prefix) {
            if canon_prefix == canon_toplevel || canon_prefix == canon_common {
                let mut anchored = canon_prefix;
                for tail_comp in &comps[idx + 1..] {
                    anchored.push(tail_comp.as_os_str());
                }
                return Some(anchored);
            }
        }
    }
    None
}

fn resolve_hooks_location(repo: &Path) -> Result<ResolvedHooksLocation, String> {
    let repo_meta = std::fs::metadata(repo)
        .map_err(|e| format!("cannot access repository path {}: {e}", repo.display()))?;
    if !repo_meta.is_dir() {
        return Err(format!(
            "repository path is not a directory: {}",
            repo.display()
        ));
    }

    // Keep `--git-path hooks` BEFORE `--path-format=absolute`: under
    // `--path-format=absolute`, git resolves symlinks (`realpath`), which would
    // hide symlinked `.git/hooks` or `core.hooksPath` components inside the repo.
    // Relative output is anchored against canonicalized `repo` (`clean_repo`) so
    // Windows 8.3 short paths (`RUNNER~1`) match canonical `--show-toplevel`.
    let stdout = crate::snapshot::git(
        repo,
        &[
            "rev-parse",
            "--git-path",
            "hooks",
            "--path-format=absolute",
            "--show-toplevel",
            "--git-common-dir",
        ],
    )
    .map_err(|e| format!("not a git repository ({e})"))?;
    let lines: Vec<&str> = stdout
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    if lines.len() < 3 {
        return Err("git rev-parse returned incomplete repository metadata".to_string());
    }

    let clean_repo = hadron_lattice::sys::paths::canonicalize(repo)
        .unwrap_or_else(|_| hadron_lattice::sys::paths::simplified(repo).to_path_buf());
    let toplevel = crate::snapshot::resolve_git_output_path(repo, lines[1], &clean_repo);
    let common_dir = crate::snapshot::resolve_git_output_path(repo, lines[2], &toplevel);
    let hooks_dir = crate::snapshot::resolve_git_output_path(repo, lines[0], &clean_repo);

    let canon_toplevel = hadron_lattice::sys::paths::canonicalize(&toplevel)
        .map_err(|e| format!("cannot canonicalize repo root {}: {e}", toplevel.display()))?;
    let canon_common = hadron_lattice::sys::paths::canonicalize(&common_dir).map_err(|e| {
        format!(
            "cannot canonicalize git common dir {}: {e}",
            common_dir.display()
        )
    })?;

    let clean_toplevel = lexical_clean(&toplevel);
    let clean_common = lexical_clean(&common_dir);
    let clean_hooks = lexical_clean(&hooks_dir);

    let anchored_hooks =
        anchor_hooks_dir_under_allowed_roots(&clean_hooks, &canon_toplevel, &canon_common)
            .ok_or_else(|| {
                format!(
                    "refusing hooks directory outside repository or git common dir: {}",
                    hooks_dir.display()
                )
            })?;

    for base in [&clean_toplevel, &clean_common, &canon_toplevel, &canon_common] {
        reject_symlink_components_under(base, &clean_hooks)?;
        reject_symlink_components_under(base, &anchored_hooks)?;
    }

    match std::fs::symlink_metadata(&anchored_hooks) {
        Ok(meta) => {
            if meta.file_type().is_symlink() {
                return Err(format!(
                    "refusing symlink hooks directory: {}",
                    anchored_hooks.display()
                ));
            }
            if !meta.file_type().is_dir() {
                return Err(format!(
                    "hooks path is not a directory: {}",
                    anchored_hooks.display()
                ));
            }
            let canon_hooks =
                hadron_lattice::sys::paths::canonicalize(&anchored_hooks).map_err(|e| {
                    format!(
                        "cannot canonicalize hooks directory {}: {e}",
                        anchored_hooks.display()
                    )
                })?;
            if !canon_hooks.starts_with(&canon_toplevel) && !canon_hooks.starts_with(&canon_common)
            {
                return Err(format!(
                    "refusing hooks directory resolving outside repository: {}",
                    canon_hooks.display()
                ));
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => {
            return Err(format!(
                "cannot inspect hooks directory {}: {e}",
                anchored_hooks.display()
            ));
        }
    }

    Ok(ResolvedHooksLocation {
        toplevel: canon_toplevel,
        hooks_dir: anchored_hooks,
    })
}

fn validate_hook_file_target(hook_path: &Path) -> Result<Option<std::fs::Metadata>, String> {
    match std::fs::symlink_metadata(hook_path) {
        Ok(meta) => {
            if meta.file_type().is_symlink() {
                return Err(format!(
                    "refusing symlink hook file: {}",
                    hook_path.display()
                ));
            }
            if !meta.file_type().is_file() {
                return Err(format!(
                    "hook path is not a regular file: {}",
                    hook_path.display()
                ));
            }
            Ok(Some(meta))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!(
            "cannot inspect hook file {}: {e}",
            hook_path.display()
        )),
    }
}

fn is_posix_shell_shebang(content: &str) -> bool {
    let Some(first_line) = content.lines().next() else {
        return true;
    };
    let trimmed = first_line.trim_end_matches('\r').trim();
    let Some(rest) = trimmed.strip_prefix("#!") else {
        return true;
    };
    let mut parts = rest.split_whitespace();
    let Some(first) = parts.next() else {
        return false;
    };
    let first_name = Path::new(first)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(first);
    let interp = if first_name == "env" {
        let mut candidate = None;
        for tok in parts {
            if tok.starts_with('-') || tok.contains('=') {
                continue;
            }
            candidate = Some(tok);
            break;
        }
        let Some(tok) = candidate else {
            return false;
        };
        Path::new(tok)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(tok)
    } else {
        first_name
    };
    matches!(
        interp,
        "sh" | "bash" | "dash" | "ash" | "zsh" | "ksh" | "mksh"
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ManagedBlockSpan {
    start_line: usize,
    end_line: usize,
}

fn find_managed_block(content: &str) -> Result<Option<ManagedBlockSpan>, String> {
    let mut starts = Vec::new();
    let mut ends = Vec::new();
    for (idx, line) in content.lines().enumerate() {
        let clean = line.trim_end_matches('\r').trim();
        if clean == HOOK_BLOCK_START {
            starts.push(idx);
        } else if clean == HOOK_BLOCK_END {
            ends.push(idx);
        }
    }
    match (starts.len(), ends.len()) {
        (0, 0) => Ok(None),
        (1, 1) if starts[0] < ends[0] => Ok(Some(ManagedBlockSpan {
            start_line: starts[0],
            end_line: ends[0],
        })),
        _ => Err(
            "malformed hadron-audit-hook marker block; fix manually or pass --force to replace"
                .to_string(),
        ),
    }
}

/// Shell function shared by every managed block: runs `audit-diff` via `hadron`, else
/// `hadron-gluon`, failing closed when neither is on `PATH`.
const HOOK_AUDIT_FN: &str = r#"hadron_audit() {
    if command -v hadron >/dev/null 2>&1; then
        hadron audit-diff "$@"
    elif command -v hadron-gluon >/dev/null 2>&1; then
        hadron-gluon audit-diff "$@"
    else
        echo "error: hadron binary not found on PATH (run 'hadron hook uninstall' to remove)" >&2
        return 1
    fi
}
"#;

/// Audits every pushed ref git lists on stdin (`<local_ref> <local_oid> <remote_ref>
/// <remote_oid>`), not `HEAD`: `git push origin other` must audit `other`. Deletes (all-zero
/// `local_oid`) are skipped. Base: `remote_oid` when present locally, else the local ref's
/// upstream, else `refs/remotes/$1/<branch>`, else (new branch) `audit-diff`'s default
/// branch. Stdin is buffered in a variable and re-attached via a here-doc so a user hook
/// below the block still reads git's exact lines — no temp file, so nothing can leak. The
/// audit runs with `</dev/null` so it cannot consume the remaining ref lines.
/// `|| var=` and `if` (not trailing `&&`) keep `sh -e` safe. `@@STRICT@@` is substituted.
const PRE_PUSH_AUDIT: &str = r#"hadron_refs=$(cat)
while read -r hadron_lref hadron_loid hadron_rref hadron_roid; do
    case $hadron_loid in *[!0]*) ;; *) continue ;; esac
    hadron_base=
    case $hadron_roid in *[!0]*)
        if git cat-file -e "$hadron_roid^{commit}" 2>/dev/null; then hadron_base=$hadron_roid; fi ;;
    esac
    if [ -z "$hadron_base" ]; then
        hadron_base=$(git rev-parse --verify -q "${hadron_lref#refs/heads/}@{upstream}^{commit}" 2>/dev/null) || hadron_base=
    fi
    if [ -z "$hadron_base" ] && [ -n "${1:-}" ]; then
        hadron_base=$(git rev-parse --verify -q "refs/remotes/$1/${hadron_rref#refs/heads/}^{commit}" 2>/dev/null) || hadron_base=
    fi
    hadron_audit ${hadron_base:+--base "$hadron_base"} --head "$hadron_loid"@@STRICT@@ </dev/null || exit $?
done <<HADRON_PRE_PUSH_REFS || exit $?
$hadron_refs
HADRON_PRE_PUSH_REFS
if [ -n "$hadron_refs" ]; then
    exec <<HADRON_PRE_PUSH_STDIN
$hadron_refs
HADRON_PRE_PUSH_STDIN
else
    exec </dev/null
fi"#;

fn render_managed_block(kind: GitHookKind, strict: bool) -> String {
    let strict_flag = if strict { " --strict" } else { "" };
    let invocation = match kind {
        GitHookKind::PreCommit => format!("hadron_audit --staged{strict_flag} || exit $?"),
        GitHookKind::PrePush => PRE_PUSH_AUDIT.replace("@@STRICT@@", strict_flag),
    };
    format!("{HOOK_BLOCK_START}\n{HOOK_AUDIT_FN}{invocation}\n{HOOK_BLOCK_END}")
}

fn apply_install_to_content(
    existing: Option<&str>,
    kind: GitHookKind,
    strict: bool,
    force: bool,
) -> Result<String, String> {
    let block = render_managed_block(kind, strict);
    let Some(raw) = existing else {
        return Ok(format!("{DEFAULT_HOOK_SHEBANG}\n\n{block}\n"));
    };
    if raw.trim().is_empty() {
        return Ok(format!("{DEFAULT_HOOK_SHEBANG}\n\n{block}\n"));
    }
    if !is_posix_shell_shebang(raw) {
        if force {
            return Ok(format!("{DEFAULT_HOOK_SHEBANG}\n\n{block}\n"));
        }
        let shebang = raw.lines().next().unwrap_or("").trim_end_matches('\r');
        return Err(format!(
            "existing {} hook uses non-shell interpreter ({shebang}); pass --force to replace",
            kind.filename()
        ));
    }

    let lines: Vec<&str> = raw.lines().map(|l| l.trim_end_matches('\r')).collect();
    match find_managed_block(raw) {
        Ok(Some(span)) => {
            let mut out_lines: Vec<String> = Vec::new();
            for l in &lines[..span.start_line] {
                out_lines.push((*l).to_string());
            }
            for l in block.lines() {
                out_lines.push(l.to_string());
            }
            for l in &lines[span.end_line + 1..] {
                out_lines.push((*l).to_string());
            }
            let mut joined = out_lines.join("\n");
            if !joined.ends_with('\n') {
                joined.push('\n');
            }
            Ok(joined)
        }
        Ok(None) => {
            // Insert right after the shebang (or first, without one) so a user hook that
            // ends in `exit 0` cannot skip the audit.
            let split = usize::from(lines.first().is_some_and(|l| l.starts_with("#!")));
            let mut out_lines: Vec<&str> = lines[..split].to_vec();
            out_lines.extend(block.lines());
            out_lines.extend_from_slice(&lines[split..]);
            let mut joined = out_lines.join("\n");
            joined.push('\n');
            Ok(joined)
        }
        Err(err) => {
            if force {
                Ok(format!("{DEFAULT_HOOK_SHEBANG}\n\n{block}\n"))
            } else {
                Err(err)
            }
        }
    }
}

enum UninstallContentResult {
    NotInstalled,
    DeleteFile,
    Rewrite(String),
}

fn strip_managed_block(content: &str) -> Result<UninstallContentResult, String> {
    let Some(span) = find_managed_block(content)? else {
        return Ok(UninstallContentResult::NotInstalled);
    };
    let lines: Vec<&str> = content.lines().map(|l| l.trim_end_matches('\r')).collect();
    let mut remaining: Vec<&str> = lines[..span.start_line].to_vec();
    let after = &lines[span.end_line + 1..];
    if after.is_empty() {
        // EOF block (fresh hook or legacy append): drop the separator blank lines.
        while remaining.last().is_some_and(|l| l.trim().is_empty()) {
            remaining.pop();
        }
    }
    remaining.extend_from_slice(after);

    let non_empty: Vec<&str> = remaining
        .iter()
        .copied()
        .filter(|l| !l.trim().is_empty())
        .collect();

    if non_empty.is_empty()
        || (non_empty.len() == 1 && non_empty[0].trim_start().starts_with("#!"))
    {
        return Ok(UninstallContentResult::DeleteFile);
    }

    let mut out = remaining.join("\n");
    out.push('\n');
    Ok(UninstallContentResult::Rewrite(out))
}

fn is_executable_meta(meta: &std::fs::Metadata) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        let _ = meta;
        true
    }
}

/// Makes the hook executable: `0o755` for a new hook, else the existing mode plus
/// execute bits (never widening a user's read/write permissions).
fn ensure_executable(hook_path: &Path, existing: Option<&std::fs::Metadata>) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = existing.map_or(0o755, |m| (m.permissions().mode() & 0o777) | 0o111);
        std::fs::set_permissions(hook_path, std::fs::Permissions::from_mode(mode))
            .map_err(|e| format!("failed to chmod {mode:o} {}: {e}", hook_path.display()))?;
    }
    #[cfg(not(unix))]
    {
        let _ = (hook_path, existing);
    }
    Ok(())
}

/// Maximum byte size accepted when reading a git hook script (`1 MiB`).
const MAX_GIT_HOOK_BYTES: usize = 1024 * 1024;

fn read_hook_file_bounded(hook_path: &Path, max_bytes: usize) -> Result<String, String> {
    hadron_lattice::json_store::read_bounded_utf8(hook_path, max_bytes)
        .map_err(|e| format!("failed to read {}: {e}", hook_path.display()))
}

fn install_single_hook(
    loc: &ResolvedHooksLocation,
    kind: GitHookKind,
    strict: bool,
    force: bool,
) -> Result<String, String> {
    let hook_path = loc.hooks_dir.join(kind.filename());
    let existing_meta = validate_hook_file_target(&hook_path)?;
    let existing_content = match &existing_meta {
        Some(_) => Some(read_hook_file_bounded(&hook_path, MAX_GIT_HOOK_BYTES)?),
        None => None,
    };

    let had_block = existing_content
        .as_deref()
        .and_then(|c| find_managed_block(c).ok().flatten())
        .is_some();

    let updated = apply_install_to_content(existing_content.as_deref(), kind, strict, force)?;
    let unchanged = existing_content.as_deref() == Some(updated.as_str());

    if !unchanged {
        hadron_lattice::json_store::write_text_atomic(&hook_path, &updated)?;
    }
    ensure_executable(&hook_path, existing_meta.as_ref())?;

    let mode = if strict { "--strict" } else { "standard" };
    let verb = if unchanged {
        "up-to-date"
    } else if had_block {
        "updated"
    } else if existing_content.is_some() {
        "installed (preserved existing user hook)"
    } else {
        "installed"
    };
    Ok(format!(
        "{}: {verb} ({mode}) at {}",
        kind.filename(),
        hook_path.display()
    ))
}

fn uninstall_single_hook(loc: &ResolvedHooksLocation, kind: GitHookKind) -> Result<String, String> {
    let hook_path = loc.hooks_dir.join(kind.filename());
    let Some(existing_meta) = validate_hook_file_target(&hook_path)? else {
        return Ok(format!("{}: not installed", kind.filename()));
    };
    let existing_perms = existing_meta.permissions();
    let content = read_hook_file_bounded(&hook_path, MAX_GIT_HOOK_BYTES)?;

    match strip_managed_block(&content)? {
        UninstallContentResult::NotInstalled => Ok(format!("{}: not installed", kind.filename())),
        UninstallContentResult::DeleteFile => {
            std::fs::remove_file(&hook_path)
                .map_err(|e| format!("failed to remove {}: {e}", hook_path.display()))?;
            Ok(format!(
                "{}: uninstalled (removed {})",
                kind.filename(),
                hook_path.display()
            ))
        }
        UninstallContentResult::Rewrite(restored) => {
            hadron_lattice::json_store::write_text_atomic(&hook_path, &restored)?;
            std::fs::set_permissions(&hook_path, existing_perms).map_err(|e| {
                format!(
                    "failed to restore permissions on {}: {e}",
                    hook_path.display()
                )
            })?;
            Ok(format!(
                "{}: uninstalled managed block (preserved user hook at {})",
                kind.filename(),
                hook_path.display()
            ))
        }
    }
}

fn block_has_strict(content: &str, span: ManagedBlockSpan) -> bool {
    content
        .lines()
        .skip(span.start_line)
        .take(span.end_line - span.start_line + 1)
        .any(|line| line.split_whitespace().any(|tok| tok == "--strict"))
}

fn inspect_single_hook(
    loc: &ResolvedHooksLocation,
    kind: GitHookKind,
) -> Result<SingleHookStatus, String> {
    let hook_path = loc.hooks_dir.join(kind.filename());
    let Some(meta) = validate_hook_file_target(&hook_path)? else {
        return Ok(SingleHookStatus {
            hook: kind,
            path: hook_path.display().to_string(),
            installed: false,
            strict: false,
            executable: false,
            has_user_hook: false,
            state: HookInstallState::NotInstalled,
        });
    };
    let executable = is_executable_meta(&meta);
    let content = read_hook_file_bounded(&hook_path, MAX_GIT_HOOK_BYTES)?;

    match find_managed_block(&content) {
        Ok(Some(span)) => {
            let strict = block_has_strict(&content, span);
            let has_user_hook = matches!(
                strip_managed_block(&content),
                Ok(UninstallContentResult::Rewrite(_))
            );
            Ok(SingleHookStatus {
                hook: kind,
                path: hook_path.display().to_string(),
                installed: true,
                strict,
                executable,
                has_user_hook,
                state: if executable {
                    HookInstallState::Installed
                } else {
                    HookInstallState::InstalledNotExecutable
                },
            })
        }
        Ok(None) => {
            let has_user_hook = !content.trim().is_empty();
            Ok(SingleHookStatus {
                hook: kind,
                path: hook_path.display().to_string(),
                installed: false,
                strict: false,
                executable,
                has_user_hook,
                state: if has_user_hook {
                    HookInstallState::UnmanagedHookPresent
                } else {
                    HookInstallState::NotInstalled
                },
            })
        }
        Err(_) => Ok(SingleHookStatus {
            hook: kind,
            path: hook_path.display().to_string(),
            installed: false,
            strict: false,
            executable,
            has_user_hook: true,
            state: HookInstallState::Malformed,
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    use tempfile::tempdir;

    fn argv(parts: &[&str]) -> Vec<String> {
        parts.iter().map(|s| s.to_string()).collect()
    }

    fn init_git_repo(dir: &Path) {
        let mut init = std::process::Command::new("git");
        init.args(["init", "-q"]).current_dir(dir);
        let out = hadron_lattice::sys::process::run_bounded(
            init,
            Duration::from_secs(10),
            "git init",
        )
        .unwrap();
        assert!(out.success(), "git init failed");

        for args in [
            ["config", "user.name", "Test User"].as_slice(),
            ["config", "user.email", "test@example.com"].as_slice(),
        ] {
            let mut cfg = std::process::Command::new("git");
            cfg.args(args).current_dir(dir);
            let out = hadron_lattice::sys::process::run_bounded(
                cfg,
                Duration::from_secs(10),
                "git config",
            )
            .unwrap();
            assert!(out.success(), "git config failed");
        }
    }

    #[test]
    fn parse_hook_args_covers_valid_flags_defaults_and_rejections() {
        assert!(is_hook_invocation(argv(&["hook", "status"])));
        assert!(!is_hook_invocation(argv(&["rules", "hook"])));

        assert_eq!(
            parse_hook_args(argv(&["hook"])).unwrap(),
            HookArgs {
                action: HookAction::Status,
                repo: None,
                json: false,
                help: false,
            }
        );
        assert_eq!(
            parse_hook_args(argv(&["hook", "status", "--json", "--repo=/tmp/r"])).unwrap(),
            HookArgs {
                action: HookAction::Status,
                repo: Some(PathBuf::from("/tmp/r")),
                json: true,
                help: false,
            }
        );
        assert_eq!(
            parse_hook_args(argv(&["hook", "install"])).unwrap(),
            HookArgs {
                action: HookAction::Install {
                    targets: vec![GitHookKind::PreCommit],
                    strict: false,
                    force: false,
                },
                repo: None,
                json: false,
                help: false,
            }
        );
        assert_eq!(
            parse_hook_args(argv(&[
                "hook",
                "install",
                "--all",
                "--strict",
                "--force",
                "--repo",
                "/tmp/repo",
            ]))
            .unwrap(),
            HookArgs {
                action: HookAction::Install {
                    targets: vec![GitHookKind::PreCommit, GitHookKind::PrePush],
                    strict: true,
                    force: true,
                },
                repo: Some(PathBuf::from("/tmp/repo")),
                json: false,
                help: false,
            }
        );
        assert_eq!(
            parse_hook_args(argv(&["hook", "uninstall", "--pre-push"])).unwrap(),
            HookArgs {
                action: HookAction::Uninstall {
                    targets: vec![GitHookKind::PrePush],
                },
                repo: None,
                json: false,
                help: false,
            }
        );
        assert!(parse_hook_args(argv(&["hook", "install", "--help"])).unwrap().help);
        assert!(parse_hook_args(argv(&["hook", "-h"])).unwrap().help);

        // Usage errors (mapped to exit 2).
        assert!(parse_hook_args(argv(&["hook", "--bogus"])).is_err());
        assert!(parse_hook_args(argv(&["hook", "bogus"])).is_err());
        assert!(parse_hook_args(argv(&["hook", "status", "extra"])).is_err());
        assert!(parse_hook_args(argv(&["hook", "status", "--strict"])).is_err());
        assert!(parse_hook_args(argv(&["hook", "status", "--pre-commit"])).is_err());
        assert!(parse_hook_args(argv(&["hook", "uninstall", "--strict"])).is_err());
        assert!(parse_hook_args(argv(&["hook", "uninstall", "--force"])).is_err());
        assert!(parse_hook_args(argv(&["hook", "install", "--json"])).is_err());
        assert!(parse_hook_args(argv(&["hook", "status", "--repo"])).is_err());
        assert!(parse_hook_args(argv(&["hook", "status", "--repo="])).is_err());
        assert!(parse_hook_args(argv(&["hook", "status", "--repo", "--json"])).is_err());
    }

    #[test]
    fn hook_install_idempotency_update_strict_and_uninstall_lifecycle() {
        let dir = tempdir().unwrap();
        init_git_repo(dir.path());

        // Initial status: not installed.
        let (code, out) =
            execute_hook_cli(&parse_hook_args(argv(&["hook", "status", "--json"])).unwrap(), dir.path());
        assert_eq!(code, 0, "{out}");
        let st: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(st["ok"], true);
        assert_eq!(st["hooks"][0]["installed"], false);
        assert_eq!(st["hooks"][1]["installed"], false);

        // Install default (pre-commit).
        let (code, out) =
            execute_hook_cli(&parse_hook_args(argv(&["hook", "install"])).unwrap(), dir.path());
        assert_eq!(code, 0, "{out}");
        assert!(out.contains("installed"), "{out}");

        let pre_commit = dir.path().join(".git/hooks/pre-commit");
        let body = std::fs::read_to_string(&pre_commit).unwrap();
        assert!(body.starts_with("#!/usr/bin/env sh\n"), "{body}");
        assert!(body.contains(HOOK_BLOCK_START), "{body}");
        assert!(body.contains("hadron_audit --staged || exit $?"), "{body}");
        assert!(!body.contains("--strict"), "{body}");
        assert!(body.contains(HOOK_BLOCK_END), "{body}");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&pre_commit).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o755);
        }

        // Idempotent re-install reports up-to-date and does not duplicate blocks.
        let (code, out) =
            execute_hook_cli(&parse_hook_args(argv(&["hook", "install"])).unwrap(), dir.path());
        assert_eq!(code, 0, "{out}");
        assert!(out.contains("up-to-date"), "{out}");
        let body2 = std::fs::read_to_string(&pre_commit).unwrap();
        assert_eq!(body2.matches(HOOK_BLOCK_START).count(), 1);

        // Update in-place with --strict and --all.
        let (code, out) = execute_hook_cli(
            &parse_hook_args(argv(&["hook", "install", "--all", "--strict"])).unwrap(),
            dir.path(),
        );
        assert_eq!(code, 0, "{out}");
        assert!(out.contains("updated"), "{out}");

        let body_strict = std::fs::read_to_string(&pre_commit).unwrap();
        assert!(body_strict.contains("hadron_audit --staged --strict"), "{body_strict}");
        assert_eq!(body_strict.matches(HOOK_BLOCK_START).count(), 1);

        let pre_push = dir.path().join(".git/hooks/pre-push");
        let push_body = std::fs::read_to_string(&pre_push).unwrap();
        assert!(push_body.contains("--head \"$hadron_loid\" --strict"), "{push_body}");
        assert!(!push_body.contains("--staged"), "{push_body}");

        // Status --json reports both installed + strict + executable.
        let (code, out) =
            execute_hook_cli(&parse_hook_args(argv(&["hook", "status", "--json"])).unwrap(), dir.path());
        assert_eq!(code, 0, "{out}");
        let st: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(st["hooks"][0]["installed"], true);
        assert_eq!(st["hooks"][0]["strict"], true);
        assert_eq!(st["hooks"][0]["executable"], true);
        assert_eq!(st["hooks"][1]["installed"], true);
        assert_eq!(st["hooks"][1]["strict"], true);

        // Uninstall removes both clean newly-created hooks since only shebang + whitespace remain.
        let (code, out) =
            execute_hook_cli(&parse_hook_args(argv(&["hook", "uninstall"])).unwrap(), dir.path());
        assert_eq!(code, 0, "{out}");
        assert!(!pre_commit.exists(), "empty shebang hook should be removed");
        assert!(!pre_push.exists(), "empty shebang hook should be removed");
    }

    #[test]
    fn preserves_existing_user_hook_on_install_update_and_uninstall() {
        let dir = tempdir().unwrap();
        init_git_repo(dir.path());
        let hooks_dir = dir.path().join(".git/hooks");
        std::fs::create_dir_all(&hooks_dir).unwrap();
        let pre_commit = hooks_dir.join("pre-commit");
        let original = "#!/bin/sh\necho \"custom user check\"\n";
        std::fs::write(&pre_commit, original).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&pre_commit, std::fs::Permissions::from_mode(0o750)).unwrap();
        }

        // Install appends managed block without clobbering user script.
        let (code, out) = execute_hook_cli(
            &parse_hook_args(argv(&["hook", "install", "--pre-commit"])).unwrap(),
            dir.path(),
        );
        assert_eq!(code, 0, "{out}");
        assert!(out.contains("preserved existing user hook"), "{out}");

        let with_block = std::fs::read_to_string(&pre_commit).unwrap();
        assert!(with_block.contains("echo \"custom user check\""), "{with_block}");
        assert!(with_block.contains(HOOK_BLOCK_START), "{with_block}");

        // Status reflects has_user_hook = true.
        let (code, out) =
            execute_hook_cli(&parse_hook_args(argv(&["hook", "status", "--json"])).unwrap(), dir.path());
        assert_eq!(code, 0, "{out}");
        let st: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(st["hooks"][0]["has_user_hook"], true);

        // Uninstall strips only managed block and keeps user script intact.
        let (code, out) = execute_hook_cli(
            &parse_hook_args(argv(&["hook", "uninstall", "--pre-commit"])).unwrap(),
            dir.path(),
        );
        assert_eq!(code, 0, "{out}");
        assert!(out.contains("preserved user hook"), "{out}");
        assert_eq!(std::fs::read_to_string(&pre_commit).unwrap(), original);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&pre_commit).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o751, "user's 0o750 is kept, plus execute bits");
        }
    }

    #[test]
    fn respects_custom_repo_local_hooks_path_and_blocks_traversal_and_symlinks() {
        let dir = tempdir().unwrap();
        init_git_repo(dir.path());

        // Repo-local `.githooks` works cleanly even before directory exists.
        let mut cfg = std::process::Command::new("git");
        cfg.args(["config", "core.hooksPath", ".githooks"])
            .current_dir(dir.path());
        assert!(hadron_lattice::sys::process::run_bounded(
            cfg,
            Duration::from_secs(10),
            "git config core.hooksPath",
        )
        .unwrap()
        .success());

        let (code, out) =
            execute_hook_cli(&parse_hook_args(argv(&["hook", "install"])).unwrap(), dir.path());
        assert_eq!(code, 0, "{out}");
        assert!(dir.path().join(".githooks/pre-commit").is_file());

        // Traversal outside repository is rejected fail-closed.
        let mut bad_cfg = std::process::Command::new("git");
        bad_cfg
            .args(["config", "core.hooksPath", "../outside-hooks"])
            .current_dir(dir.path());
        assert!(hadron_lattice::sys::process::run_bounded(
            bad_cfg,
            Duration::from_secs(10),
            "git config bad hooksPath",
        )
        .unwrap()
        .success());

        let (code, out) =
            execute_hook_cli(&parse_hook_args(argv(&["hook", "install"])).unwrap(), dir.path());
        assert_eq!(code, 1, "{out}");
        assert!(out.contains("outside repository"), "{out}");

        // Reset core.hooksPath and test symlink hazards.
        let mut unset_cfg = std::process::Command::new("git");
        unset_cfg
            .args(["config", "--unset", "core.hooksPath"])
            .current_dir(dir.path());
        assert!(hadron_lattice::sys::process::run_bounded(
            unset_cfg,
            Duration::from_secs(10),
            "git config unset",
        )
        .unwrap()
        .success());

        #[cfg(unix)]
        {
            let target = dir.path().join("outside-target.sh");
            std::fs::write(&target, "#!/bin/sh\n").unwrap();
            let hook_file = dir.path().join(".git/hooks/pre-commit");
            std::fs::create_dir_all(hook_file.parent().unwrap()).unwrap();
            std::os::unix::fs::symlink(&target, &hook_file).unwrap();

            let (code, out) =
                execute_hook_cli(&parse_hook_args(argv(&["hook", "install"])).unwrap(), dir.path());
            assert_eq!(code, 1, "{out}");
            assert!(out.contains("symlink"), "{out}");

            std::fs::remove_file(&hook_file).unwrap();
            let hooks_dir = dir.path().join(".git/hooks");
            std::fs::remove_dir_all(&hooks_dir).unwrap();
            let outside_dir = dir.path().join("sym-hooks");
            std::fs::create_dir_all(&outside_dir).unwrap();
            std::os::unix::fs::symlink(&outside_dir, &hooks_dir).unwrap();

            let (code, out) =
                execute_hook_cli(&parse_hook_args(argv(&["hook", "status"])).unwrap(), dir.path());
            assert_eq!(code, 1, "{out}");
            assert!(out.contains("symlink"), "{out}");
        }
    }

    #[test]
    fn non_shell_and_malformed_hooks_require_force() {
        let dir = tempdir().unwrap();
        init_git_repo(dir.path());
        let pre_commit = dir.path().join(".git/hooks/pre-commit");
        std::fs::create_dir_all(pre_commit.parent().unwrap()).unwrap();
        std::fs::write(&pre_commit, "#!/usr/bin/env python3\nprint('hi')\n").unwrap();

        let (code, out) =
            execute_hook_cli(&parse_hook_args(argv(&["hook", "install"])).unwrap(), dir.path());
        assert_eq!(code, 1, "{out}");
        assert!(out.contains("non-shell"), "{out}");

        let (code, out) = execute_hook_cli(
            &parse_hook_args(argv(&["hook", "install", "--force"])).unwrap(),
            dir.path(),
        );
        assert_eq!(code, 0, "{out}");
        let replaced = std::fs::read_to_string(&pre_commit).unwrap();
        assert!(replaced.starts_with("#!/usr/bin/env sh\n"), "{replaced}");
        assert!(replaced.contains(HOOK_BLOCK_START), "{replaced}");

        // Malformed marker requires --force and blocks uninstall safely.
        std::fs::write(&pre_commit, "#!/bin/sh\n# >>> hadron-audit-hook\necho broken\n").unwrap();
        let (code, out) =
            execute_hook_cli(&parse_hook_args(argv(&["hook", "uninstall"])).unwrap(), dir.path());
        assert_eq!(code, 1, "{out}");
        assert!(out.contains("malformed"), "{out}");

        let (code, out) =
            execute_hook_cli(&parse_hook_args(argv(&["hook", "install"])).unwrap(), dir.path());
        assert_eq!(code, 1, "{out}");

        let (code, out) = execute_hook_cli(
            &parse_hook_args(argv(&["hook", "install", "--force"])).unwrap(),
            dir.path(),
        );
        assert_eq!(code, 0, "{out}");
    }

    #[cfg(unix)]
    #[test]
    fn installed_pre_commit_hook_executes_under_real_git_commit() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempdir().unwrap();
        init_git_repo(dir.path());

        let (code, out) =
            execute_hook_cli(&parse_hook_args(argv(&["hook", "install"])).unwrap(), dir.path());
        assert_eq!(code, 0, "{out}");

        // Place a tiny mock `hadron` binary on PATH that records its args and returns exit code from STUB_CODE.
        let bin_dir = dir.path().join(".mock-bin");
        std::fs::create_dir_all(&bin_dir).unwrap();
        let log_file = dir.path().join("hook-args.log");
        let stub = bin_dir.join("hadron");
        std::fs::write(
            &stub,
            format!(
                "#!/usr/bin/env sh\nprintf '%s\\n' \"$*\" >> \"{}\"\nexit \"${{STUB_CODE:-0}}\"\n",
                log_file.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();

        let existing_path = std::env::var("PATH").unwrap_or_default();
        let test_path = format!("{}:{existing_path}", bin_dir.display());

        std::fs::write(dir.path().join("hello.txt"), "hello\n").unwrap();
        let mut add = std::process::Command::new("git");
        add.args(["add", "hello.txt"]).current_dir(dir.path());
        assert!(hadron_lattice::sys::process::run_bounded(
            add,
            Duration::from_secs(10),
            "git add",
        )
        .unwrap()
        .success());

        // Failing audit blocks git commit.
        let mut commit_fail = std::process::Command::new("git");
        commit_fail
            .args(["commit", "-m", "blocked"])
            .current_dir(dir.path())
            .env("PATH", &test_path)
            .env("STUB_CODE", "1");
        let out_fail = hadron_lattice::sys::process::run_bounded(
            commit_fail,
            Duration::from_secs(10),
            "git commit blocked",
        )
        .unwrap();
        assert!(!out_fail.success(), "hook should abort commit when hadron exits 1");

        // Passing audit allows git commit.
        let mut commit_ok = std::process::Command::new("git");
        commit_ok
            .args(["commit", "-m", "allowed"])
            .current_dir(dir.path())
            .env("PATH", &test_path)
            .env("STUB_CODE", "0");
        let out_ok = hadron_lattice::sys::process::run_bounded(
            commit_ok,
            Duration::from_secs(10),
            "git commit allowed",
        )
        .unwrap();
        assert!(
            out_ok.success(),
            "hook should allow commit when hadron exits 0: {}",
            String::from_utf8_lossy(&out_ok.stderr)
        );

        let recorded = std::fs::read_to_string(&log_file).unwrap();
        assert!(recorded.contains("audit-diff --staged"), "{recorded}");
    }

    fn git_ok(dir: &Path, args: &[&str]) {
        let mut cmd = std::process::Command::new("git");
        cmd.args(args).current_dir(dir);
        let out = hadron_lattice::sys::process::run_bounded(cmd, Duration::from_secs(30), "git")
            .unwrap();
        assert!(
            out.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    #[cfg(unix)]
    fn git_stdout(dir: &Path, args: &[&str]) -> String {
        let mut cmd = std::process::Command::new("git");
        cmd.args(args).current_dir(dir);
        let out = hadron_lattice::sys::process::run_bounded(cmd, Duration::from_secs(30), "git")
            .unwrap();
        assert!(out.success(), "git {args:?} failed");
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    /// Re-entry point for [`installed_pre_push_hook_audits_outgoing_commits_from_main`]:
    /// the hook's stub `hadron` re-executes this test binary filtered to this test, so the
    /// hook drives the REAL `audit-diff` CLI end-to-end. A no-op in normal test runs.
    #[test]
    fn audit_diff_hook_shim() {
        let Ok(args) = std::env::var("HADRON_HOOK_SHIM_ARGS") else {
            return;
        };
        let argv = std::iter::once("audit-diff".to_string())
            .chain(args.split_whitespace().map(str::to_string));
        std::process::exit(crate::cli::run_audit_diff_cli(argv));
    }

    #[test]
    fn install_inserts_block_after_shebang_and_uninstall_restores_exactly() {
        let user = "#!/bin/sh\necho user-check\nexit 0\n";
        let installed =
            apply_install_to_content(Some(user), GitHookKind::PreCommit, false, false).unwrap();
        let lines: Vec<&str> = installed.lines().collect();
        assert_eq!(lines[0], "#!/bin/sh", "{installed}");
        assert_eq!(lines[1], HOOK_BLOCK_START, "{installed}");
        assert!(installed.ends_with("echo user-check\nexit 0\n"), "{installed}");
        match strip_managed_block(&installed).unwrap() {
            UninstallContentResult::Rewrite(restored) => assert_eq!(restored, user),
            _ => panic!("user hook must be preserved"),
        }

        // No shebang: block goes first, content untouched after it.
        let bare = "echo no-shebang\n";
        let installed =
            apply_install_to_content(Some(bare), GitHookKind::PrePush, true, false).unwrap();
        assert!(installed.starts_with(HOOK_BLOCK_START), "{installed}");
        match strip_managed_block(&installed).unwrap() {
            UninstallContentResult::Rewrite(restored) => assert_eq!(restored, bare),
            _ => panic!("user hook must be preserved"),
        }

        // Legacy EOF-appended block still strips cleanly and updates in place.
        let legacy = format!("#!/bin/sh\necho legacy\n\n{}\n", render_managed_block(GitHookKind::PreCommit, false));
        match strip_managed_block(&legacy).unwrap() {
            UninstallContentResult::Rewrite(restored) => assert_eq!(restored, "#!/bin/sh\necho legacy\n"),
            _ => panic!("legacy user hook must be preserved"),
        }
        let updated =
            apply_install_to_content(Some(&legacy), GitHookKind::PreCommit, true, false).unwrap();
        assert_eq!(updated.matches(HOOK_BLOCK_START).count(), 1, "{updated}");
        assert!(updated.contains("hadron_audit --staged --strict"), "{updated}");
    }

    #[test]
    fn hook_install_state_serializes_to_stable_snake_case_strings() {
        for (state, expected) in [
            (HookInstallState::Installed, "installed"),
            (HookInstallState::InstalledNotExecutable, "installed_not_executable"),
            (HookInstallState::UnmanagedHookPresent, "unmanaged_hook_present"),
            (HookInstallState::Malformed, "malformed"),
            (HookInstallState::NotInstalled, "not_installed"),
        ] {
            assert_eq!(serde_json::to_value(state).unwrap(), expected);
        }
    }

    #[cfg(unix)]
    fn write_recording_stub(bin_dir: &Path, log_file: &Path) {
        use std::os::unix::fs::PermissionsExt;
        std::fs::create_dir_all(bin_dir).unwrap();
        let stub = bin_dir.join("hadron");
        std::fs::write(
            &stub,
            format!(
                "#!/usr/bin/env sh\nprintf '%s\\n' \"$*\" >> \"{}\"\nexit \"${{STUB_CODE:-0}}\"\n",
                log_file.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn user_hook_ending_in_exit_0_still_runs_audit_and_keeps_mode() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempdir().unwrap();
        init_git_repo(dir.path());
        let pre_commit = dir.path().join(".git/hooks/pre-commit");
        std::fs::create_dir_all(pre_commit.parent().unwrap()).unwrap();
        std::fs::write(&pre_commit, "#!/bin/sh\necho user-check\nexit 0\n").unwrap();
        std::fs::set_permissions(&pre_commit, std::fs::Permissions::from_mode(0o700)).unwrap();

        let (code, out) =
            execute_hook_cli(&parse_hook_args(argv(&["hook", "install"])).unwrap(), dir.path());
        assert_eq!(code, 0, "{out}");
        let mode = std::fs::metadata(&pre_commit).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o711, "existing mode must be preserved plus execute bits");

        let bin_dir = dir.path().join(".mock-bin");
        let log_file = dir.path().join("hook-args.log");
        write_recording_stub(&bin_dir, &log_file);
        let test_path = format!("{}:{}", bin_dir.display(), std::env::var("PATH").unwrap_or_default());

        std::fs::write(dir.path().join("hello.txt"), "hello\n").unwrap();
        git_ok(dir.path(), &["add", "hello.txt"]);
        let mut commit = std::process::Command::new("git");
        commit
            .args(["commit", "-m", "blocked"])
            .current_dir(dir.path())
            .env("PATH", &test_path)
            .env("STUB_CODE", "1");
        let out = hadron_lattice::sys::process::run_bounded(commit, Duration::from_secs(30), "git commit")
            .unwrap();
        assert!(
            !out.success(),
            "audit must run (and block) even though the user hook ends in `exit 0`"
        );
        let recorded = std::fs::read_to_string(&log_file).unwrap_or_default();
        assert!(recorded.contains("audit-diff --staged"), "{recorded:?}");
    }

    /// Bare `remote.git` + `repo` with one commit on `main` pushed (no upstream set).
    /// Returns `(remote, repo, pushed_main_oid)`.
    #[cfg(unix)]
    fn init_repo_with_pushed_main(root: &Path) -> (PathBuf, PathBuf, String) {
        let remote = root.join("remote.git");
        let repo = root.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        git_ok(root, &["init", "-q", "--bare", remote.to_str().unwrap()]);
        init_git_repo(&repo);
        git_ok(&repo, &["checkout", "-q", "-b", "main"]);
        std::fs::write(repo.join("README.md"), "init\n").unwrap();
        git_ok(&repo, &["add", "README.md"]);
        git_ok(&repo, &["commit", "-q", "-m", "init"]);
        git_ok(&repo, &["remote", "add", "origin", remote.to_str().unwrap()]);
        git_ok(&repo, &["push", "-q", "origin", "main"]);
        let pushed = git_stdout(&repo, &["rev-parse", "refs/remotes/origin/main"]);
        (remote, repo, pushed)
    }

    #[cfg(unix)]
    fn commit_fake_secret(repo: &Path) {
        let fake_secret = concat!("sk-", "ant-neverleak9876543210abcdef");
        std::fs::create_dir_all(repo.join("src")).unwrap();
        std::fs::write(
            repo.join("src/lib.rs"),
            format!("pub fn key() -> &'static str {{ \"{fake_secret}\" }}\n"),
        )
        .unwrap();
        git_ok(repo, &["add", "src/lib.rs"]);
        git_ok(repo, &["commit", "-q", "-m", "leak"]);
    }

    /// Stub `hadron` that logs its args, then runs the REAL audit-diff via the shim test.
    /// Returns the `PATH` to run git under.
    #[cfg(unix)]
    fn write_real_audit_stub(bin_dir: &Path, log_file: &Path) -> String {
        use std::os::unix::fs::PermissionsExt;
        std::fs::create_dir_all(bin_dir).unwrap();
        let exe = std::env::current_exe().unwrap();
        let stub = bin_dir.join("hadron");
        std::fs::write(
            &stub,
            format!(
                "#!/usr/bin/env sh\nprintf '%s\\n' \"$*\" >> \"{log}\"\n[ \"$1\" = audit-diff ] && shift\nHADRON_HOOK_SHIM_ARGS=\"$*\" \"{exe}\" hooks::tests::audit_diff_hook_shim --exact --test-threads=1 --nocapture\nrc=$?\necho \"rc=$rc\" >> \"{log}\"\nexit $rc\n",
                log = log_file.display(),
                exe = exe.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();
        format!("{}:{}", bin_dir.display(), std::env::var("PATH").unwrap_or_default())
    }

    #[cfg(unix)]
    fn run_git_push(repo: &Path, path_env: &str, args: &[&str]) -> hadron_lattice::sys::process::BoundedOutput {
        let mut cmd = std::process::Command::new("git");
        cmd.arg("push")
            .args(args)
            .current_dir(repo)
            .env("PATH", path_env)
            .env_remove("HADRON_HOOK_SHIM_ARGS");
        hadron_lattice::sys::process::run_bounded(cmd, Duration::from_secs(60), "git push").unwrap()
    }

    #[cfg(unix)]
    #[test]
    fn installed_pre_push_hook_audits_outgoing_commits_from_main() {
        let dir = tempdir().unwrap();
        // No `-u`: the first push exercises the `remote_oid` base.
        let (remote, repo, pushed) = init_repo_with_pushed_main(dir.path());

        let (code, out) = execute_hook_cli(
            &parse_hook_args(argv(&["hook", "install", "--pre-push"])).unwrap(),
            &repo,
        );
        assert_eq!(code, 0, "{out}");
        commit_fake_secret(&repo);

        let log_file = dir.path().join("push-args.log");
        let test_path = write_real_audit_stub(&dir.path().join(".mock-bin"), &log_file);

        let push = |label: &str| {
            let out = run_git_push(&repo, &test_path, &["origin", "main"]);
            assert!(
                !out.success(),
                "{label}: pre-push audit must reject the outgoing secret commit\nstdout: {}\nstderr: {}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
            assert_eq!(
                git_stdout(&remote, &["rev-parse", "refs/heads/main"]),
                pushed,
                "{label}: remote main must not advance"
            );
        };

        push("remote_oid base");
        let recorded = std::fs::read_to_string(&log_file).unwrap();
        assert!(recorded.contains(&format!("audit-diff --base {pushed}")), "{recorded}");
        // Exit 1 = real audit rejection (not 3 = un-auditable, nor a shim/harness failure).
        assert!(recorded.contains("rc=1"), "{recorded}");

        git_ok(&repo, &["branch", "-q", "--set-upstream-to=origin/main"]);
        push("@{upstream}");
        let recorded = std::fs::read_to_string(&log_file).unwrap();
        assert_eq!(recorded.matches(&format!("audit-diff --base {pushed}")).count(), 2, "{recorded}");
        assert_eq!(recorded.matches("rc=1").count(), 2, "{recorded}");
    }

    /// `git push origin other` audits `other`, not the (clean) checked-out `main`.
    #[cfg(unix)]
    #[test]
    fn pre_push_audits_the_pushed_ref_not_head() {
        let dir = tempdir().unwrap();
        let (remote, repo, _pushed) = init_repo_with_pushed_main(dir.path());
        let (code, out) = execute_hook_cli(
            &parse_hook_args(argv(&["hook", "install", "--pre-push"])).unwrap(),
            &repo,
        );
        assert_eq!(code, 0, "{out}");

        git_ok(&repo, &["checkout", "-q", "-b", "other-branch"]);
        commit_fake_secret(&repo);
        let other = git_stdout(&repo, &["rev-parse", "other-branch"]);
        git_ok(&repo, &["checkout", "-q", "main"]);

        let log_file = dir.path().join("push-args.log");
        let test_path = write_real_audit_stub(&dir.path().join(".mock-bin"), &log_file);
        let out = run_git_push(&repo, &test_path, &["origin", "other-branch"]);
        let recorded = std::fs::read_to_string(&log_file).unwrap_or_default();
        assert!(
            !out.success(),
            "secret on other-branch must block its push\nlog: {recorded}\nstderr: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        // New remote branch: no remote_oid/upstream/tracking ref -> default-branch base.
        assert!(recorded.contains(&format!("audit-diff --head {other}")), "{recorded}");
        assert!(recorded.contains("rc=1"), "real rejection, not un-auditable: {recorded}");
        let mut ls = std::process::Command::new("git");
        ls.args(["rev-parse", "--verify", "-q", "refs/heads/other-branch"]).current_dir(&remote);
        let ls = hadron_lattice::sys::process::run_bounded(ls, Duration::from_secs(30), "git").unwrap();
        assert!(!ls.success(), "remote must not receive other-branch");
    }

    /// A user `pre-push` hook (under `sh -e`) below the managed block still reads git's
    /// exact stdin ref lines, and every non-delete ref is audited with `--head`.
    #[cfg(unix)]
    #[test]
    fn pre_push_preserves_stdin_for_user_hook() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempdir().unwrap();
        let (_remote, repo, pushed) = init_repo_with_pushed_main(dir.path());
        git_ok(&repo, &["branch", "-q", "doomed"]);
        git_ok(&repo, &["push", "-q", "origin", "doomed"]);

        let captured = dir.path().join("user-stdin.txt");
        let user_hook = repo.join(".git/hooks/pre-push");
        std::fs::create_dir_all(user_hook.parent().unwrap()).unwrap();
        std::fs::write(
            &user_hook,
            format!("#!/bin/sh -e\ncat > \"{}\"\n", captured.display()),
        )
        .unwrap();
        std::fs::set_permissions(&user_hook, std::fs::Permissions::from_mode(0o755)).unwrap();
        let (code, out) = execute_hook_cli(
            &parse_hook_args(argv(&["hook", "install", "--pre-push", "--strict"])).unwrap(),
            &repo,
        );
        assert_eq!(code, 0, "{out}");

        std::fs::write(repo.join("clean.txt"), "clean\n").unwrap();
        git_ok(&repo, &["add", "clean.txt"]);
        git_ok(&repo, &["commit", "-q", "-m", "clean"]);
        let head = git_stdout(&repo, &["rev-parse", "HEAD"]);

        let bin_dir = dir.path().join(".mock-bin");
        let log_file = dir.path().join("push-args.log");
        write_recording_stub(&bin_dir, &log_file);
        let test_path = format!("{}:{}", bin_dir.display(), std::env::var("PATH").unwrap_or_default());
        let out = run_git_push(&repo, &test_path, &["origin", "main", ":doomed"]);
        assert!(out.success(), "stderr: {}", String::from_utf8_lossy(&out.stderr));

        let zero = "0".repeat(pushed.len());
        let mut expected = [
            format!("refs/heads/main {head} refs/heads/main {pushed}\n"),
            format!("(delete) {zero} refs/heads/doomed {pushed}\n"),
        ];
        let mut got: Vec<String> = std::fs::read_to_string(&captured)
            .unwrap()
            .split_inclusive('\n')
            .map(str::to_string)
            .collect();
        expected.sort();
        got.sort();
        assert_eq!(got, expected, "user hook must receive git's exact ref lines");

        let recorded = std::fs::read_to_string(&log_file).unwrap();
        assert_eq!(
            recorded,
            format!("audit-diff --base {pushed} --head {head} --strict\n"),
            "one audit for main; the delete is skipped"
        );
    }

    #[test]
    fn resolves_hooks_in_linked_git_worktree() {
        let dir = tempdir().unwrap();
        init_git_repo(dir.path());
        std::fs::write(dir.path().join("README.md"), "init\n").unwrap();

        let mut add = std::process::Command::new("git");
        add.args(["add", "README.md"]).current_dir(dir.path());
        assert!(hadron_lattice::sys::process::run_bounded(add, Duration::from_secs(10), "git add")
            .unwrap()
            .success());

        let mut commit = std::process::Command::new("git");
        commit
            .args(["commit", "-m", "init"])
            .current_dir(dir.path());
        assert!(
            hadron_lattice::sys::process::run_bounded(commit, Duration::from_secs(10), "git commit")
                .unwrap()
                .success()
        );

        let wt_dir = dir.path().join("wt-1");
        let mut wt_add = std::process::Command::new("git");
        wt_add
            .args(["worktree", "add", "-b", "wt-branch"])
            .arg(&wt_dir)
            .current_dir(dir.path());
        assert!(
            hadron_lattice::sys::process::run_bounded(wt_add, Duration::from_secs(10), "git wt")
                .unwrap()
                .success()
        );

        let (code, out) =
            execute_hook_cli(&parse_hook_args(argv(&["hook", "install"])).unwrap(), &wt_dir);
        assert_eq!(code, 0, "{out}");
        assert!(dir.path().join(".git/hooks/pre-commit").is_file());
    }

    #[test]
    fn resolves_hooks_from_nested_subdirectory_for_default_and_custom_hooks_path() {
        let dir = tempdir().unwrap();
        init_git_repo(dir.path());
        let nested = dir.path().join("crates/nested");
        std::fs::create_dir_all(&nested).unwrap();

        let (code, out) =
            execute_hook_cli(&parse_hook_args(argv(&["hook", "install"])).unwrap(), &nested);
        assert_eq!(code, 0, "{out}");
        assert!(dir.path().join(".git/hooks/pre-commit").is_file());

        git_ok(dir.path(), &["config", "core.hooksPath", ".githooks"]);
        let (code, out) =
            execute_hook_cli(&parse_hook_args(argv(&["hook", "install"])).unwrap(), &nested);
        assert_eq!(code, 0, "{out}");
        assert!(dir.path().join(".githooks/pre-commit").is_file());
    }

    #[cfg(unix)]
    #[test]
    fn anchor_hooks_dir_handles_aliased_root_and_rejects_outside_and_inner_loops() {
        let dir = tempdir().unwrap();
        let real_repo = dir.path().join("real-repo");
        std::fs::create_dir_all(&real_repo).unwrap();
        init_git_repo(&real_repo);

        // Symlinked parent alias simulates platform path aliases above the repo root
        // (such as Windows 8.3 short paths `RUNNER~1` vs `runneradmin` or macOS `/var`).
        let alias_repo = dir.path().join("alias-repo");
        std::os::unix::fs::symlink(&real_repo, &alias_repo).unwrap();

        let canon_toplevel = hadron_lattice::sys::paths::canonicalize(&real_repo).unwrap();
        let canon_common =
            hadron_lattice::sys::paths::canonicalize(real_repo.join(".git")).unwrap();

        // Non-existent hooks subdir addressed via the aliased root anchors under canonical root.
        let uncreated_via_alias = lexical_clean(&alias_repo.join(".githooks/nested"));
        assert_eq!(
            anchor_hooks_dir_under_allowed_roots(
                &uncreated_via_alias,
                &canon_toplevel,
                &canon_common
            ),
            Some(canon_toplevel.join(".githooks/nested"))
        );

        // Traversal outside the aliased root is rejected.
        let outside_via_alias = lexical_clean(&alias_repo.join("../outside-hooks"));
        assert_eq!(
            anchor_hooks_dir_under_allowed_roots(
                &outside_via_alias,
                &canon_toplevel,
                &canon_common
            ),
            None
        );

        // End-to-end hook install through the aliased repo path succeeds.
        let (code, out) = execute_hook_cli(
            &parse_hook_args(argv(&["hook", "install"])).unwrap(),
            &alias_repo,
        );
        assert_eq!(code, 0, "{out}");
        assert!(real_repo.join(".git/hooks/pre-commit").is_file());

        // An inner symlink pointing back to the repo root must NOT bypass symlink rejection.
        let inner_loop = real_repo.join("inner-loop");
        std::os::unix::fs::symlink(&real_repo, &inner_loop).unwrap();
        let loop_hooks = lexical_clean(&inner_loop.join("custom-hooks"));
        let anchored_loop = anchor_hooks_dir_under_allowed_roots(
            &loop_hooks,
            &canon_toplevel,
            &canon_common,
        )
        .expect("anchors at shallowest repo root");
        assert_eq!(anchored_loop, canon_toplevel.join("inner-loop/custom-hooks"));
        let err = reject_symlink_components_under(&canon_toplevel, &anchored_loop)
            .expect_err("inner symlink loop must be rejected");
        assert!(err.contains("symlink"), "{err}");

        git_ok(&real_repo, &["config", "core.hooksPath", "inner-loop/custom-hooks"]);
        let (code, out) = execute_hook_cli(
            &parse_hook_args(argv(&["hook", "install"])).unwrap(),
            &alias_repo,
        );
        assert_eq!(code, 1, "{out}");
        assert!(out.contains("symlink"), "{out}");
    }

    #[test]
    fn read_hook_file_bounded_rejects_oversized_hook_without_clobbering() {
        let dir = tempfile::tempdir().unwrap();
        init_git_repo(dir.path());
        let pre_commit = dir.path().join(".git/hooks/pre-commit");
        let small = "#!/bin/sh\necho ok\n";
        std::fs::write(&pre_commit, small).unwrap();
        assert_eq!(
            read_hook_file_bounded(&pre_commit, small.len()).unwrap(),
            small
        );
        let err = read_hook_file_bounded(&pre_commit, small.len() - 1)
            .expect_err("hook exceeding cap must fail");
        assert!(err.contains("exceeds"), "unexpected error: {err}");

        // Exceeding MAX_GIT_HOOK_BYTES fails install cleanly without clobbering the existing hook.
        let oversized = vec![b'#'; MAX_GIT_HOOK_BYTES + 16];
        std::fs::write(&pre_commit, &oversized).unwrap();
        let (code, out) = execute_hook_cli(
            &parse_hook_args(argv(&["hook", "install"])).unwrap(),
            dir.path(),
        );
        assert_eq!(code, 1, "oversized hook must fail install: {out}");
        assert!(
            out.contains("exceeds"),
            "install error must report byte ceiling: {out}"
        );
        assert_eq!(
            std::fs::metadata(&pre_commit).unwrap().len() as usize,
            oversized.len(),
            "failed bounded read must not clobber existing hook file"
        );
    }
}
