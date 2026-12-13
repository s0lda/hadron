//! The chamber's read-only view of git.
//!
//! Deliberately NOT `hadron_gluon::snapshot`. That module lives in the engine crate,
//! which links bundled SQLite, the tokio runtime, the file watcher and the CLI process
//! adapters — none of which the UI has any business carrying just to read a diff. The
//! chamber renders the field; it does not drive the swarm, so it must not depend on the
//! crate that does. Shelling out to git is the whole implementation.

use std::path::Path;

/// The project root that owns a field path — one rule, defined in the lattice.
pub use hadron_lattice::repo_root_of;
pub use hadron_lattice::sys::paths::strip_unc_prefix;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileDiff {
    pub path: String,
    pub added: usize,
    pub removed: usize,
    pub hunks: Vec<Hunk>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hunk {
    pub header: String,
    pub lines: Vec<DiffLine>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiffLine {
    Context(String),
    Added(String),
    Removed(String),
}

const GIT_QUERY_DEADLINE: std::time::Duration = std::time::Duration::from_secs(30);

fn run_git_cmd_bounded(
    mut cmd: std::process::Command,
    label: &str,
) -> Option<hadron_forge::exec::BoundedOutput> {
    cmd.stdin(std::process::Stdio::null());
    let out = hadron_forge::exec::run_bounded(cmd, GIT_QUERY_DEADLINE, label).ok()?;
    if out.timed_out {
        return None;
    }
    Some(out)
}

fn run_git_raw_stdout_bounded(repo_root: &Path, args: &[&str]) -> Option<String> {
    let mut cmd = hadron_lattice::wsl::git_command(repo_root);
    cmd.args(args);
    let label = format!("git {}", args.first().copied().unwrap_or(""));
    let out = run_git_cmd_bounded(cmd, &label)?;
    if !out.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn run_git_stdout_bounded(repo_root: &Path, args: &[&str]) -> Option<String> {
    run_git_raw_stdout_bounded(repo_root, args)
        .map(|raw| hadron_lattice::wsl::strip_wsl_noise(&raw))
}

fn run_git_ok_bounded(repo_root: &Path, args: &[&str]) -> bool {
    let mut cmd = hadron_lattice::wsl::git_command(repo_root);
    cmd.args(args);
    let label = format!("git {}", args.first().copied().unwrap_or(""));
    run_git_cmd_bounded(cmd, &label).is_some_and(|o| o.success())
}

/// `git diff HEAD` for the working tree — what the Changes rail shows.
///
/// A repository with no commits yet has no HEAD to diff against, so it has no changes
/// to show rather than an error to report.
pub fn working_diff(repo_root: &Path) -> Option<Vec<FileDiff>> {
    let raw = run_git_raw_stdout_bounded(repo_root, &["diff", "HEAD", "--"])?;
    Some(parse_diff(&raw))
}

/// What a branch adds over its merge-base with `base` (`git diff base...branch`,
/// three-dot) — the "what would land if this merged" view, not the raw two-endpoint
/// delta. When `branch` (other than `base`) is checked out in a worktree, includes
/// uncommitted working-tree changes and untracked files in that worktree so in-flight
/// quark edits appear in `Git > Worktrees` before the turn commits.
pub fn branch_diff(repo_root: &Path, base: &str, branch: &str) -> Option<Vec<FileDiff>> {
    if !hadron_gatekeeper::is_safe_git_ref(base) || !hadron_gatekeeper::is_safe_git_ref(branch) {
        return None;
    }
    if branch != base {
        if let Some(wt) = list_worktrees_raw(repo_root)
            .into_iter()
            .find(|wt| wt.branch.as_deref() == Some(branch))
        {
            if let Some(diffs) = worktree_diff(repo_root, &wt.path, base) {
                return Some(diffs);
            }
        }
    }
    let range = format!("{base}...{branch}");
    let raw = run_git_raw_stdout_bounded(repo_root, &["diff", &range, "--"])?;
    Some(parse_diff(&raw))
}

/// Diff a worktree at `wt_path` against its merge-base with `base`, combining
/// committed branch changes, staged/unstaged working-tree edits, and untracked files.
pub fn worktree_diff(repo_root: &Path, wt_path: &str, base: &str) -> Option<Vec<FileDiff>> {
    if !hadron_gatekeeper::is_safe_git_ref(base) {
        return None;
    }
    let mb_raw = run_git_stdout_bounded(repo_root, &["-C", wt_path, "merge-base", base, "HEAD"])?;
    let merge_base = {
        let mb = mb_raw.trim().to_string();
        if mb.is_empty() || !hadron_gatekeeper::is_safe_git_ref(&mb) {
            base.to_string()
        } else {
            mb
        }
    };

    let diff_raw = run_git_raw_stdout_bounded(repo_root, &["-C", wt_path, "diff", &merge_base, "--"])?;
    let mut diffs = parse_diff(&diff_raw);

    if let Some(untracked_raw) =
        run_git_stdout_bounded(repo_root, &["-C", wt_path, "ls-files", "--others", "--exclude-standard"])
    {
        for rel in untracked_raw.lines().map(str::trim).filter(|s| !s.is_empty()) {
            if rel == ".hadron" || rel.starts_with(".hadron/") || rel.starts_with(".hadron\\") {
                continue;
            }
            if diffs.iter().any(|d| d.path == rel) {
                continue;
            }
            let mut no_idx_cmd = hadron_lattice::wsl::git_command(repo_root);
            no_idx_cmd.args(["-C", wt_path, "diff", "--no-index", "--", "/dev/null", rel]);
            if let Some(no_idx) = run_git_cmd_bounded(no_idx_cmd, "git diff --no-index") {
                if matches!(no_idx.code, Some(0) | Some(1)) {
                    for mut fd in parse_diff(&String::from_utf8_lossy(&no_idx.stdout)) {
                        fd.path = rel.to_string();
                        diffs.push(fd);
                    }
                }
            }
        }
    }

    Some(diffs)
}

/// How many commits the branch/worktree at `wt_path` is ahead of `base`.
pub fn commits_ahead(wt_path: &Path, base: &str) -> Option<usize> {
    if !hadron_gatekeeper::is_safe_git_ref(base) {
        return None;
    }
    let range = format!("{base}..HEAD");
    run_git_stdout_bounded(wt_path, &["rev-list", "--count", &range])?
        .trim()
        .parse()
        .ok()
}

/// The patch diff for a single commit (`git show --patch <commit>`).
pub fn commit_diff(repo_root: &Path, commit: &str) -> Option<Vec<FileDiff>> {
    if !hadron_gatekeeper::is_safe_git_ref(commit) {
        return None;
    }
    let raw = run_git_raw_stdout_bounded(repo_root, &["show", "--patch", commit])?;
    Some(parse_diff(&raw))
}

type MergeCacheKey = (std::path::PathBuf, String, String);
static MERGED_CACHE: std::sync::OnceLock<
    std::sync::Mutex<std::collections::HashMap<MergeCacheKey, (bool, std::time::Instant)>>,
> = std::sync::OnceLock::new();

/// Clear cached `false` (unmerged) entries from [`is_commit_merged`] so newly landed
/// commits are re-checked immediately when branch refs or plan DAG caches update,
/// while preserving already-merged (`true`) entries.
pub fn clear_unmerged_commit_cache() {
    if let Some(cache) = MERGED_CACHE.get() {
        if let Ok(mut guard) = cache.lock() {
            guard.retain(|_, (merged, _)| *merged);
        }
    }
}

/// Checks if a commit hash (or comma/space-separated list of commit hashes from a plan
/// annotation such as `5e2f4101, e6daff91` or `ceb7243c on main`) is merged into /
/// reachable from `target_branch` (e.g. "main").
pub fn is_commit_merged(repo_root: &Path, commit: &str, target_branch: &str) -> bool {
    let hex_tokens: Vec<&str> = commit
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|t| t.len() >= 7 && t.chars().all(|c| c.is_ascii_hexdigit()))
        .collect();
    if !hex_tokens.is_empty() {
        return hex_tokens
            .into_iter()
            .all(|h| is_single_commit_merged(repo_root, h, target_branch));
    }
    let clean_commit = commit.trim().trim_matches(|c: char| !c.is_ascii_alphanumeric());
    if clean_commit.is_empty() {
        return false;
    }
    is_single_commit_merged(repo_root, clean_commit, target_branch)
}

fn is_single_commit_merged(repo_root: &Path, clean_commit: &str, target_branch: &str) -> bool {
    if !hadron_gatekeeper::is_safe_git_ref(clean_commit)
        || !hadron_gatekeeper::is_safe_git_ref(target_branch)
    {
        return false;
    }
    use std::collections::HashMap;
    use std::sync::Mutex;
    use std::time::{Duration, Instant};

    let cache = MERGED_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let key = (
        repo_root.to_path_buf(),
        clean_commit.to_string(),
        target_branch.to_string(),
    );
    let now = Instant::now();
    if let Ok(guard) = cache.lock() {
        if let Some(&(merged, ts)) = guard.get(&key) {
            if merged || now.duration_since(ts) < Duration::from_secs(5) {
                return merged;
            }
        }
    }

    let merged = run_git_ok_bounded(
        repo_root,
        &["merge-base", "--is-ancestor", clean_commit, target_branch],
    );
    if let Ok(mut guard) = cache.lock() {
        guard.insert(key, (merged, now));
    }
    merged
}

/// The full raw commit message for a single commit (`git show -s --format=%B <commit>`).
pub fn commit_message(repo_root: &Path, commit: &str) -> Option<String> {
    if !hadron_gatekeeper::is_safe_git_ref(commit) {
        return None;
    }
    run_git_raw_stdout_bounded(repo_root, &["show", "-s", "--format=%B", commit])
        .map(|s| s.trim_end().to_string())
}

/// Read a file's content at a specific git ref (`git show <ref>:<path>`).
pub fn show_file_at_ref(repo_root: &Path, git_ref: &str, file_path: &str) -> Option<String> {
    if !hadron_gatekeeper::is_safe_git_ref(git_ref)
        || file_path.is_empty()
        || file_path.starts_with('-')
        || file_path.contains('\0')
    {
        return None;
    }
    let spec = format!("{git_ref}:{file_path}");
    run_git_raw_stdout_bounded(repo_root, &["show", &spec])
}

/// Check out an existing local branch in `repo_root`.
pub fn checkout_branch(repo_root: &Path, branch: &str) -> Result<String, String> {
    if !hadron_gatekeeper::is_safe_git_ref(branch) {
        return Err(format!("Unsafe branch ref `{branch}`."));
    }
    let mut cmd = hadron_lattice::wsl::git_command(repo_root);
    cmd.args(["checkout", branch]);
    cmd.stdin(std::process::Stdio::null());
    let out = hadron_forge::exec::run_bounded(cmd, GIT_QUERY_DEADLINE, "git checkout")
        .map_err(|e| format!("Failed to run git checkout: {e}"))?;
    if out.timed_out {
        return Err(format!("Timed out checking out `{branch}`."));
    }
    if out.success() {
        Ok(format!("Checked out branch `{branch}`."))
    } else {
        let stderr = hadron_lattice::wsl::strip_wsl_noise(&String::from_utf8_lossy(&out.stderr));
        let msg = stderr.trim();
        if msg.is_empty() {
            Err(format!("Failed to checkout `{branch}`."))
        } else {
            Err(msg.to_string())
        }
    }
}

pub fn parse_diff(raw: &str) -> Vec<FileDiff> {
    let mut files = Vec::new();
    let mut current_file: Option<FileDiff> = None;
    let mut current_hunk: Option<Hunk> = None;

    for line in raw.lines() {
        if line.starts_with("diff --git ") {
            if let Some(mut file) = current_file.take() {
                if let Some(hunk) = current_hunk.take() {
                    file.hunks.push(hunk);
                }
                files.push(file);
            }

            // For cases where there are spaces, we will fallback to parsing +++ and ---,
            // but we can try to extract path from diff --git a/path b/path
            let path = if let Some(b_part) = line.split(" b/").last() {
                b_part.to_string()
            } else {
                String::new()
            };

            current_file = Some(FileDiff {
                path,
                added: 0,
                removed: 0,
                hunks: Vec::new(),
            });
        } else if line.starts_with("@@ ") {
            if let Some(file) = current_file.as_mut() {
                if let Some(hunk) = current_hunk.take() {
                    file.hunks.push(hunk);
                }
                current_hunk = Some(Hunk {
                    header: line.to_string(),
                    lines: Vec::new(),
                });
            }
        } else if line.starts_with("+++ b/") {
            if let Some(file) = current_file.as_mut() {
                file.path = line["+++ b/".len()..].to_string();
            }
        } else if line.starts_with("--- a/") {
            if let Some(file) = current_file.as_mut() {
                if file.path.is_empty() {
                    file.path = line["--- a/".len()..].to_string();
                }
            }
        } else if line.starts_with("--- ") || line.starts_with("+++ ") || line.starts_with("index ")
        {
            // skip other header lines
        } else if let Some(hunk) = current_hunk.as_mut() {
            if let Some(content) = line.strip_prefix('+') {
                hunk.lines.push(DiffLine::Added(content.to_string()));
                if let Some(file) = current_file.as_mut() {
                    file.added += 1;
                }
            } else if let Some(content) = line.strip_prefix('-') {
                hunk.lines.push(DiffLine::Removed(content.to_string()));
                if let Some(file) = current_file.as_mut() {
                    file.removed += 1;
                }
            } else if let Some(content) = line.strip_prefix(' ') {
                hunk.lines.push(DiffLine::Context(content.to_string()));
            }
            // we ignore \ No newline at end of file and similar lines
        }
    }

    if let Some(mut file) = current_file.take() {
        if let Some(hunk) = current_hunk.take() {
            file.hunks.push(hunk);
        }
        files.push(file);
    }

    files
}


/// Formats a repository root path for display in the UI (e.g. `~/dev/project/`),
/// normalizing WSL UNC paths (`\\wsl.localhost\<distro>\home\<user>\...`) and
/// Windows backslashes to forward slashes with a trailing `/`.
pub fn format_repo_root_display(root: &Path, home_override: Option<&str>) -> String {
    if let Some((_distro, linux_path)) = hadron_lattice::wsl::parse_wsl_unc_path(root) {
        let clean = linux_path.to_string_lossy().replace('\\', "/");
        let clean_trimmed = clean.trim_end_matches('/');
        let formatted = if let Some(rest) = clean_trimmed.strip_prefix("/home/") {
            if let Some((_user, after_user)) = rest.split_once('/') {
                if after_user.is_empty() {
                    "~".to_string()
                } else {
                    format!("~/{after_user}")
                }
            } else {
                "~".to_string()
            }
        } else if clean_trimmed == "/root" {
            "~".to_string()
        } else if let Some(after_root) = clean_trimmed.strip_prefix("/root/") {
            if after_root.is_empty() {
                "~".to_string()
            } else {
                format!("~/{after_root}")
            }
        } else if clean_trimmed.is_empty() {
            "/".to_string()
        } else {
            clean_trimmed.to_string()
        };
        return if formatted.ends_with('/') {
            formatted
        } else {
            format!("{formatted}/")
        };
    }

    let abs_str = strip_unc_prefix(&root.to_string_lossy()).replace('\\', "/");
    let path_str = if let Some(home) = home_override {
        let home_clean = strip_unc_prefix(home).replace('\\', "/");
        let home_trimmed = home_clean.trim_end_matches('/');
        if !home_trimmed.is_empty() && abs_str.trim_end_matches('/') == home_trimmed {
            "~".to_string()
        } else if !home_trimmed.is_empty()
            && abs_str.starts_with(home_trimmed)
            && abs_str.as_bytes().get(home_trimmed.len()) == Some(&b'/')
        {
            let rel = abs_str[home_trimmed.len() + 1..].trim_end_matches('/');
            if rel.is_empty() {
                "~".to_string()
            } else {
                format!("~/{rel}")
            }
        } else {
            abs_str
        }
    } else {
        abs_str
    };

    if path_str.ends_with('/') {
        path_str
    } else {
        format!("{path_str}/")
    }
}

/// Formats the repository working directory for display in the UI (e.g. `~/dev/project/`).
pub fn format_working_dir(field_path: &Path) -> String {
    let abs_path = if let Some((distro, linux_path)) = hadron_lattice::wsl::parse_wsl_unc_path(field_path) {
        let linux_root = repo_root_of(&linux_path);
        hadron_lattice::wsl::format_wsl_unc_path(&distro, linux_root)
    } else {
        let root = repo_root_of(field_path);
        root.canonicalize()
            .unwrap_or_else(|_| std::env::current_dir().unwrap_or_else(|_| root.to_path_buf()))
    };
    let home_var = std::env::var("HOME")
        .or_else(|_| std::env::var("USERPROFILE"))
        .ok();
    format_repo_root_display(&abs_path, home_var.as_deref())
}


#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GitStatus {
    Modified,
    Added,
    Deleted,
}

/// A local branch and whether it has landed in the target branch (`main`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BranchInfo {
    pub name: String,
    pub head: String,
    pub is_current: bool,
    pub merged: bool,
}

/// Parse `git for-each-ref --format='%(refname:short) %(objectname:short)' refs/heads/`
/// output against a precomputed set of names already merged into the target branch
/// (one `git branch --merged` call covers every branch, instead of a
/// `merge-base --is-ancestor` subprocess per branch).
pub fn parse_branches(
    raw: &str,
    current: &str,
    merged: &std::collections::HashSet<String>,
) -> Vec<BranchInfo> {
    raw.lines()
        .filter_map(|line| {
            let mut parts = line.splitn(2, ' ');
            let name = parts.next()?.to_string();
            if name.is_empty() {
                return None;
            }
            let head = parts.next().unwrap_or("").trim().to_string();
            Some(BranchInfo {
                is_current: name == current,
                merged: merged.contains(&name),
                name,
                head,
            })
        })
        .collect()
}

/// Raw ref and worktree fingerprint for local/remote branch heads and worktree checkouts.
pub fn branch_fingerprint(repo_root: &Path) -> String {
    let refs = run_git(
        repo_root,
        &[
            "for-each-ref",
            "--format=%(refname:short) %(objectname:short)",
            "refs/heads/",
            "refs/remotes/",
        ],
    );
    let wts = run_git(repo_root, &["worktree", "list", "--porcelain"]);
    format!("{refs}\n---\n{wts}")
}

/// Every local branch, with `merged` set against `target` (e.g. `"main"`).
pub fn list_branches(repo_root: &Path, target: &str) -> Vec<BranchInfo> {
    if !hadron_gatekeeper::is_safe_git_ref(target) {
        return Vec::new();
    }
    let current = run_git(
        repo_root,
        &["rev-parse", "--abbrev-ref", "HEAD"],
    )
    .trim()
    .to_string();
    let refs = run_git(
        repo_root,
        &["for-each-ref", "--format=%(refname:short) %(objectname:short)", "refs/heads/"],
    );
    let merged_raw = run_git(
        repo_root,
        &["branch", "--merged", target, "--format=%(refname:short)"],
    );
    let merged: std::collections::HashSet<String> =
        merged_raw.lines().map(|s| s.trim().to_string()).collect();
    parse_branches(&refs, &current, &merged)
}

/// Parse `git for-each-ref --format='%(refname:short) %(objectname:short) %(symref)' refs/remotes/`
/// output against a precomputed set of remote branch names already merged into `target`.
/// Symbolic refs (such as `origin/HEAD`, which `%(refname:short)` formats as `origin` with a
/// non-empty `%(symref)`) are skipped so only concrete remote-tracking branches are returned.
pub fn parse_remote_branches(
    raw: &str,
    merged: &std::collections::HashSet<String>,
) -> Vec<BranchInfo> {
    raw.lines()
        .filter_map(|line| {
            let mut parts = line.split_whitespace();
            let name = parts.next()?.trim();
            if name.is_empty() || !name.contains('/') || name.ends_with("/HEAD") {
                return None;
            }
            let head = parts.next().unwrap_or("").trim().to_string();
            let symref = parts.next().unwrap_or("").trim();
            if !symref.is_empty() {
                return None;
            }
            Some(BranchInfo {
                is_current: false,
                merged: merged.contains(name),
                name: name.to_string(),
                head,
            })
        })
        .collect()
}

/// Every remote-tracking branch (`refs/remotes/*`), with `merged` set against `target` (e.g. `"main"`).
pub fn list_remote_branches(repo_root: &Path, target: &str) -> Vec<BranchInfo> {
    if !hadron_gatekeeper::is_safe_git_ref(target) {
        return Vec::new();
    }
    let refs = run_git(
        repo_root,
        &[
            "for-each-ref",
            "--format=%(refname:short) %(objectname:short) %(symref)",
            "refs/remotes/",
        ],
    );
    let merged_raw = run_git(
        repo_root,
        &["branch", "-r", "--merged", target, "--format=%(refname:short)"],
    );
    let merged: std::collections::HashSet<String> =
        merged_raw.lines().map(|s| s.trim().to_string()).collect();
    parse_remote_branches(&refs, &merged)
}

const FETCH_REMOTES_DEADLINE: std::time::Duration = std::time::Duration::from_secs(45);
const GH_COMMAND_DEADLINE: std::time::Duration = std::time::Duration::from_secs(30);

fn interpret_bounded_vcs_output(
    out: &hadron_forge::exec::BoundedOutput,
    default_fail_msg: &str,
) -> Result<String, String> {
    if out.timed_out || !out.success() {
        let stderr = hadron_lattice::wsl::strip_wsl_noise(&out.stderr_lossy())
            .trim()
            .to_string();
        return Err(if stderr.is_empty() {
            default_fail_msg.to_string()
        } else {
            stderr
        });
    }
    Ok(hadron_lattice::wsl::strip_wsl_noise(
        &String::from_utf8_lossy(&out.stdout),
    ))
}

fn run_vcs_bounded(
    mut cmd: std::process::Command,
    deadline: std::time::Duration,
    label: &str,
    invoke_err_prefix: &str,
    default_fail_msg: &str,
) -> Result<String, String> {
    cmd.stdin(std::process::Stdio::null());
    let out = hadron_forge::exec::run_bounded(cmd, deadline, label)
        .map_err(|e| format!("{invoke_err_prefix}: {e}"))?;
    interpret_bounded_vcs_output(&out, default_fail_msg)
}

fn run_gh_bounded(
    repo_root: &Path,
    args: &[&str],
    label: &str,
    default_fail_msg: &str,
) -> Result<String, String> {
    let mut cmd = hadron_lattice::wsl::wsl_aware_command(repo_root, "gh");
    cmd.env("GH_PROMPT_DISABLED", "1").args(args);
    run_vcs_bounded(
        cmd,
        GH_COMMAND_DEADLINE,
        label,
        "GitHub CLI (`gh`) execution failed",
        default_fail_msg,
    )
}

/// Fetch and prune remote-tracking branches (`git fetch --all --prune`).
pub fn fetch_remotes(repo_root: &Path) -> Result<String, String> {
    let mut cmd = hadron_lattice::wsl::git_command(repo_root);
    cmd.env("GIT_TERMINAL_PROMPT", "0")
        .args(["fetch", "--all", "--prune"]);
    run_vcs_bounded(
        cmd,
        FETCH_REMOTES_DEADLINE,
        "git fetch --all --prune",
        "Failed to invoke git fetch",
        "git fetch --all --prune exited with non-zero status",
    )?;
    Ok("Fetched and pruned remote-tracking branches.".to_string())
}

/// A repo-relative file actively modified (uncommitted or ahead of the base branch)
/// in this worktree AND at least one peer live worktree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorktreeFileCollision {
    pub path: String,
    /// Sorted, deduplicated display labels of sibling live worktrees touching `path`.
    pub peer_worktrees: Vec<String>,
}

/// One `git worktree list --porcelain` entry — a checkout of this repo living
/// somewhere on disk, e.g. a quark's isolated `.hadron/trees/<id>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorktreeInfo {
    pub path: String,
    pub head: String,
    /// `None` for a detached-HEAD worktree.
    pub branch: Option<String>,
    /// Active cross-worktree file overlaps detected against sibling live worktrees.
    pub colliding_files: Vec<WorktreeFileCollision>,
}

/// Compact display label for a worktree used in collision radar summaries
/// (`quark/<seat>/<ulid>` -> `<seat>`, other branches verbatim, detached -> dir basename).
pub fn worktree_display_label(wt: &WorktreeInfo) -> String {
    if let Some(branch) = wt.branch.as_deref().filter(|b| !b.is_empty()) {
        if let Some(rest) = branch.strip_prefix("quark/") {
            if let Some((seat, _)) = rest.split_once('/') {
                if !seat.is_empty() {
                    return seat.to_string();
                }
            }
        }
        return branch.to_string();
    }
    wt.path
        .rsplit(['/', '\\'])
        .find(|s| !s.is_empty())
        .unwrap_or(&wt.path)
        .to_string()
}

/// Normalize a repo-relative path for cross-worktree comparison, returning `None`
/// for empty entries or untracked `.hadron/` internal workspace paths.
fn normalize_collision_path(raw: &str) -> Option<String> {
    let trimmed = raw.trim().trim_matches('"');
    if trimmed.is_empty() {
        return None;
    }
    let norm = trimmed.replace('\\', "/");
    let norm = norm.trim_start_matches("./");
    if norm.is_empty() || norm == ".hadron" || norm.starts_with(".hadron/") {
        return None;
    }
    Some(norm.to_string())
}

/// Compute per-worktree cross-worktree file collisions from `(label, touched_files)` pairs.
///
/// Output vector matches `worktree_files` order 1:1. Duplicate paths within the same worktree
/// are deduplicated (a worktree never collides with itself), `.hadron/` paths are excluded,
/// and both collision paths and `peer_worktrees` are deterministically sorted.
pub fn compute_worktree_collisions(
    worktree_files: &[(String, Vec<String>)],
) -> Vec<Vec<WorktreeFileCollision>> {
    if worktree_files.len() < 2 {
        return vec![Vec::new(); worktree_files.len()];
    }

    let per_wt_sets: Vec<std::collections::BTreeSet<String>> = worktree_files
        .iter()
        .map(|(_, files)| {
            files
                .iter()
                .filter_map(|f| normalize_collision_path(f))
                .collect()
        })
        .collect();

    let mut owners: std::collections::BTreeMap<String, Vec<(usize, &str)>> =
        std::collections::BTreeMap::new();
    for (idx, ((label, _), files)) in worktree_files.iter().zip(&per_wt_sets).enumerate() {
        for path in files {
            owners.entry(path.clone()).or_default().push((idx, label.as_str()));
        }
    }

    per_wt_sets
        .iter()
        .enumerate()
        .map(|(idx, files)| {
            let mut collisions = Vec::new();
            for path in files {
                if let Some(touchers) = owners.get(path) {
                    let peers: std::collections::BTreeSet<String> = touchers
                        .iter()
                        .filter(|(peer_idx, _)| *peer_idx != idx)
                        .map(|(_, label)| (*label).to_string())
                        .collect();
                    if !peers.is_empty() {
                        collisions.push(WorktreeFileCollision {
                            path: path.clone(),
                            peer_worktrees: peers.into_iter().collect(),
                        });
                    }
                }
            }
            collisions
        })
        .collect()
}

/// Collect repo-relative paths actively touched by `wt` (uncommitted tracked/untracked edits
/// plus commits ahead of its merge-base with `base`). Runs strictly via bounded git calls.
fn collect_worktree_touched_files(repo_root: &Path, wt: &WorktreeInfo, base: &str) -> Vec<String> {
    let mut files = Vec::new();

    let diff_target = if wt.branch.as_deref() != Some(base) && hadron_gatekeeper::is_safe_git_ref(base) {
        run_git_stdout_bounded(repo_root, &["-C", &wt.path, "merge-base", base, "HEAD"])
            .map(|s| s.trim().to_string())
            .filter(|mb| !mb.is_empty() && hadron_gatekeeper::is_safe_git_ref(mb))
            .unwrap_or_else(|| "HEAD".to_string())
    } else {
        "HEAD".to_string()
    };

    if let Some(raw) = run_git_stdout_bounded(
        repo_root,
        &[
            "-c",
            "core.quotepath=false",
            "-C",
            &wt.path,
            "diff",
            "--name-only",
            &diff_target,
            "--",
        ],
    ) {
        for line in raw.lines() {
            if let Some(norm) = normalize_collision_path(line) {
                files.push(norm);
            }
        }
    }

    if let Some(raw) = run_git_stdout_bounded(
        repo_root,
        &[
            "-c",
            "core.quotepath=false",
            "-C",
            &wt.path,
            "ls-files",
            "--others",
            "--exclude-standard",
        ],
    ) {
        for line in raw.lines() {
            if let Some(norm) = normalize_collision_path(line) {
                files.push(norm);
            }
        }
    }

    files
}

/// Parse `git worktree list --porcelain` output — blank-line-separated blocks of
/// `worktree <path>` / `HEAD <sha>` / `branch refs/heads/<name>` (or `detached`).
pub fn parse_worktrees(raw: &str) -> Vec<WorktreeInfo> {
    let mut out = Vec::new();
    let mut current: Option<WorktreeInfo> = None;

    for line in raw.lines() {
        if line.is_empty() {
            out.extend(current.take());
            continue;
        }
        if let Some(p) = line.strip_prefix("worktree ") {
            out.extend(current.take());
            current = Some(WorktreeInfo {
                path: p.to_string(),
                head: String::new(),
                branch: None,
                colliding_files: Vec::new(),
            });
        } else if let Some(h) = line.strip_prefix("HEAD ") {
            if let Some(entry) = current.as_mut() {
                entry.head = h.chars().take(8).collect();
            }
        } else if let Some(b) = line.strip_prefix("branch refs/heads/") {
            if let Some(entry) = current.as_mut() {
                entry.branch = Some(b.to_string());
            }
        }
        // "detached" / "bare" / "locked" lines carry no data we render — skipped.
    }
    out.extend(current.take());
    out
}

fn list_worktrees_raw(repo_root: &Path) -> Vec<WorktreeInfo> {
    let raw = run_git(repo_root, &["worktree", "list", "--porcelain"]);
    parse_worktrees(&raw)
}

/// Every worktree of this repo (the human's checkout plus every quark's),
/// enriched with cross-worktree file collision warnings when 2+ live worktrees exist.
pub fn list_worktrees(repo_root: &Path) -> Vec<WorktreeInfo> {
    let mut worktrees = list_worktrees_raw(repo_root);
    if worktrees.len() >= 2 {
        let base = hadron_gluon::worktree::default_branch(repo_root);
        let touched: Vec<(String, Vec<String>)> = worktrees
            .iter()
            .map(|wt| {
                (
                    worktree_display_label(wt),
                    collect_worktree_touched_files(repo_root, wt, &base),
                )
            })
            .collect();
        let collisions = compute_worktree_collisions(&touched);
        for (wt, wt_collisions) in worktrees.iter_mut().zip(collisions) {
            wt.colliding_files = wt_collisions;
        }
    }
    worktrees
}

/// Which branch `/abandon @quark` should act on, and where to look for it when
/// the worktree isn't sitting on a branch at all.
///
/// The obvious source is `hadron_gluon::worktree::current_branch(wt_path)` — but
/// `abandon_branch` detaches the worktree as its FIRST step, on every call,
/// including the one that only tags-and-refuses an unmerged branch. So a human
/// who types `/abandon @quark` (refused, unmerged) then `/abandon @quark confirm`
/// hits a worktree that is already detached on the second call, and
/// `current_branch` would report `None` — reading as "nothing to abandon" for the
/// exact branch the first call just tagged. Falling back to the one surviving
/// `quark/<id>/*` ref (there is normally at most one — old ones are pruned on
/// land) closes that gap; more than one is a real ambiguity this reports rather
/// than guesses at.
pub fn quark_branch_to_abandon(repo_root: &Path, wt_path: &Path, quark_id: &str) -> Result<String, String> {
    if let Some(b) = hadron_gluon::worktree::current_branch(wt_path) {
        return Ok(b);
    }
    let raw = run_git(
        repo_root,
        &["for-each-ref", "--format=%(refname:short)", &format!("refs/heads/quark/{quark_id}/")],
    );
    let mut candidates: Vec<String> =
        raw.lines().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string).collect();
    match candidates.len() {
        0 => Err(format!(
            "`{quark_id}`'s worktree is detached and no `quark/{quark_id}/*` branch remains — nothing to abandon."
        )),
        1 => Ok(candidates.remove(0)),
        _ => Err(format!(
            "`{quark_id}` has {} pending branches ({}) and its worktree is detached — ambiguous; \
             delete the right one with `git branch -D <name>` directly.",
            candidates.len(),
            candidates.join(", ")
        )),
    }
}

/// A short kebab-case-ish tag name for an archived branch: `quark/acp-claude/01K`
/// → `archive/acp-claude-01K`. Not `text::slugify` — that trims prose to five
/// words and lowercases it, which would mangle a ULID; this only strips the
/// `quark/` prefix every branch carries and joins what's left with `-` so the
/// result is a single valid ref path segment.
fn archive_tag_name(branch: &str) -> String {
    format!("archive/{}", branch.trim_start_matches("quark/").replace('/', "-"))
}

/// Discard `branch`, currently checked out (or previously checked out — see
/// [`quark_branch_to_abandon`]) in a quark's worktree at `wt_path`.
///
/// Three steps, always in this order so an interrupted run never loses work:
/// 1. **Archive-tag it first** (`archive/<slug>` at its current HEAD) — idempotent,
///    so calling this twice for the same branch (the confirm re-invocation) does
///    not fail on "tag already exists".
/// 2. **Detach the worktree.** `git branch -d/-D` refuses a branch checked out in
///    ANY worktree, and this is the one it's checked out in; detaching to the
///    same commit changes no files, so it is safe regardless of a dirty tree.
/// 3. **`-d`.** Only when `force` (the human's explicit `/abandon @quark confirm`,
///    the in-chat authorisation the `Branch Deletion Uses -d` invariant asks for)
///    does a refused `-d` retry as `-D` — never on the first, unconfirmed call.
pub fn abandon_branch(repo_root: &Path, wt_path: &Path, branch: &str, force: bool) -> String {
    let sha = run_git(wt_path, &["rev-parse", "HEAD"]).trim().to_string();
    if sha.is_empty() {
        return format!("`{branch}` — could not resolve its HEAD commit; nothing touched.");
    }

    let tag = archive_tag_name(branch);
    let existing = run_git(repo_root, &["rev-parse", "--verify", "-q", &tag]).trim().to_string();
    if existing.is_empty() {
        let ok = run_git_ok_bounded(repo_root, &["tag", &tag, &sha]);
        if !ok {
            return format!("`{branch}` — could not create archive tag `{tag}`; nothing deleted.");
        }
    } else if existing != sha {
        return format!(
            "`{branch}` — archive tag `{tag}` already exists but points elsewhere ({existing}); \
             refusing to overwrite it. Resolve manually with `git tag -d {tag}` if that's stale."
        );
    }

    let detached = run_git_ok_bounded(wt_path, &["checkout", "--detach", "-q"]);
    if !detached {
        return format!(
            "`{branch}` — tagged `{tag}` ({sha}), but could not detach its worktree; branch left in place."
        );
    }

    let deleted_d = run_git_ok_bounded(repo_root, &["branch", "-d", branch]);
    if deleted_d {
        return format!("`{branch}` abandoned — tagged `{tag}` ({sha}), then deleted (`-d`, already merged).");
    }

    if !force {
        let reattach_note = reattach(wt_path, branch);
        return format!(
            "`{branch}` has unmerged commits — tagged `{tag}` ({sha}) but NOT deleted. Re-run \
             `/abandon @<quark> confirm` to force it (`-D`); restore any time with \
             `git branch {branch} {tag}`.{reattach_note}"
        );
    }

    let deleted_big_d = run_git_ok_bounded(repo_root, &["branch", "-D", branch]);
    if deleted_big_d {
        format!(
            "`{branch}` force-abandoned — tagged `{tag}` ({sha}), then deleted (`-D`, confirmed). \
             Restore any time with `git branch {branch} {tag}`."
        )
    } else {
        let reattach_note = reattach(wt_path, branch);
        format!("`{branch}` — tagged `{tag}` ({sha}), but `-D` still failed; branch left in place.{reattach_note}")
    }
}

/// Put the worktree back on `branch` after a refused delete — every path that
/// leaves the branch alive must also leave the worktree exactly where it found
/// it, or the daemon refuses to dispatch that quark at all (a detached HEAD is
/// treated as an unusable worktree — see `worktree::assert_not_default_branch`
/// in `hadron-gluon`). This was the actual cause of a live "all quarks stuck"
/// incident: `abandon_branch` detached first, `-d` correctly refused the
/// unmerged branch, and nothing ever re-attached it.
///
/// Returns a trailing note ONLY on failure (empty string on success), so callers
/// can append it to their message without adding noise to the common case.
fn reattach(wt_path: &Path, branch: &str) -> String {
    let ok = run_git_ok_bounded(wt_path, &["checkout", branch, "-q"]);
    if ok {
        String::new()
    } else {
        format!(
            " Its worktree could not be re-attached to `{branch}` — it is left on a detached \
             HEAD; re-attach manually with `git -C {} checkout {branch}`.",
            wt_path.display()
        )
    }
}

/// A short ASCII commit graph (`git log --graph --oneline --decorate`) — rendered
/// verbatim in a monospace font rather than parsed, since git already draws the
/// graph characters and decorations (branch/tag labels) correctly.
/// A short ASCII commit graph — rendered verbatim or parsed for UI representation.
///
/// **No `-n` cap**: the Graph tab walks every commit on every ref. That is only
/// affordable because the tab parses this string *once* (on load / on the snapshot
/// toggle) and renders the rows through a virtualized `gpui::list`, so the cost is
/// one subprocess plus one parse — not one element per commit. Re-introducing a
/// limit here would silently hide history again; cap what is *rendered*, never what
/// is walked.
pub fn commit_graph(repo_root: &Path) -> Option<String> {
    run_git_stdout_bounded(
        repo_root,
        &[
            "log",
            "--graph",
            "--all",
            "--pretty=format:%h|%H|%p|%an|%ar|%D|%s",
        ],
    )
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaneSeg {
    pub from_col: usize,
    pub to_col: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RefKind {
    Head,
    LocalBranch,
    RemoteBranch,
    Tag,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RefDecoration {
    pub name: String,
    pub kind: RefKind,
}

/// One rendered line of `git log --graph`. Git already computes the lane layout and
/// draws the ASCII rails; we only re-style it. A *commit* row carries commit metadata
/// (`hash`, `full_hash`, `parents`, `author`, `relative_date`, `decorations`, `subject`);
/// a *connector* row (`|/`, `| |`) carries only `rail` and joins commits across lanes.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct GraphRow {
    /// The leading graph-character prefix, up to and including this row's `*` marker
    /// on a commit row (e.g. `"* "`, `"| * "`), or the whole run on a connector row.
    pub rail: String,
    /// 7-char abbreviated sha — `None` on a connector row.
    pub hash: Option<String>,
    pub full_hash: Option<String>,
    pub parents: Vec<String>,
    pub author: Option<String>,
    pub relative_date: Option<String>,
    pub subject: String,
    pub decorations: Vec<RefDecoration>,
    pub lanes: Vec<LaneSeg>,
    pub node_col: Option<usize>,
}

/// Parse a rail string into lane segment connections and commit node column.
pub fn parse_rail_lanes(rail: &str) -> (Vec<LaneSeg>, Option<usize>) {
    let mut lanes = Vec::new();
    let mut node_col = None;
    for (i, ch) in rail.chars().enumerate() {
        match ch {
            '*' | 'o' => {
                let col = i / 2;
                node_col = Some(col);
                lanes.push(LaneSeg { from_col: col, to_col: col });
            }
            '|' => {
                let col = i / 2;
                lanes.push(LaneSeg { from_col: col, to_col: col });
            }
            '/' => {
                let from_col = (i + 1) / 2;
                let to_col = from_col.saturating_sub(1);
                lanes.push(LaneSeg { from_col, to_col });
            }
            '\\' => {
                let from_col = i / 2;
                let to_col = from_col + 1;
                lanes.push(LaneSeg { from_col, to_col });
            }
            '_' | '-' => {
                let from_col = i / 2;
                let to_col = from_col;
                lanes.push(LaneSeg { from_col, to_col });
            }
            _ => {}
        }
    }
    (lanes, node_col)
}

/// Parse `git log --graph --pretty=format:%h|%H|%p|%an|%ar|%D|%s` output into structured
/// rows so the chamber can style the rails, dots, hashes, metadata and ref decorations.
pub fn parse_graph(raw: &str) -> Vec<GraphRow> {
    raw.lines()
        .filter(|l| !l.trim().is_empty())
        .map(|line| {
            let Some(star) = line.find('*') else {
                let rail = line.trim_end().to_string();
                let (lanes, node_col) = parse_rail_lanes(&rail);
                return GraphRow {
                    rail,
                    lanes,
                    node_col,
                    ..Default::default()
                };
            };
            // The rail runs past the `*` whenever other lanes continue to its right
            // (`* | | abc1234 …`); cutting at the `*` would read the next `|` as the sha.
            let end = line[star..]
                .find(|c: char| !matches!(c, '*' | '|' | '/' | '\\' | '_' | ' '))
                .map_or(line.len(), |off| star + off);
            let rail = line[..end].trim_end().to_string();
            let (lanes, node_col) = parse_rail_lanes(&rail);
            let rest = line[end..].trim_start();

            let parts: Vec<&str> = rest.splitn(7, '|').collect();
            let hash = parts.first().copied().filter(|s| !s.is_empty()).map(|s| s.to_string());
            let full_hash = parts.get(1).copied().filter(|s| !s.is_empty()).map(|s| s.to_string());
            let parents = parts
                .get(2)
                .map_or(Vec::new(), |s| s.split_whitespace().map(|p| p.to_string()).collect());
            let author = parts.get(3).copied().filter(|s| !s.is_empty()).map(|s| s.to_string());
            let relative_date = parts.get(4).copied().filter(|s| !s.is_empty()).map(|s| s.to_string());
            let raw_decorations = parts.get(5).copied().unwrap_or("");
            let subject = parts.get(6).copied().unwrap_or("").to_string();

            let mut decorations = Vec::new();
            if !raw_decorations.trim().is_empty() {
                for item in raw_decorations.split(", ") {
                    let item = item.trim();
                    if item.is_empty() {
                        continue;
                    }
                    let (kind, name) = if let Some(target) = item.strip_prefix("HEAD -> ") {
                        (RefKind::Head, target.to_string())
                    } else if item == "HEAD" {
                        (RefKind::Head, "HEAD".to_string())
                    } else if let Some(tag_name) = item.strip_prefix("tag: ") {
                        (RefKind::Tag, tag_name.to_string())
                    } else if item.starts_with("origin/") || item.starts_with("upstream/") {
                        (RefKind::RemoteBranch, item.to_string())
                    } else {
                        (RefKind::LocalBranch, item.to_string())
                    };
                    decorations.push(RefDecoration { name, kind });
                }
            }

            GraphRow {
                rail,
                hash,
                full_hash,
                parents,
                author,
                relative_date,
                subject,
                decorations,
                lanes,
                node_col,
            }
        })
        .collect()
}

/// Run a git subcommand in `repo_root`, returning stdout (empty on any failure —
/// callers treat "nothing" the same as "git couldn't answer", never an error to
/// surface, matching [`get_git_statuses`]'s existing best-effort convention).
fn run_git(repo_root: &Path, args: &[&str]) -> String {
    run_git_stdout_bounded(repo_root, args).unwrap_or_default()
}

pub fn get_git_statuses(repo_root: &Path) -> std::collections::HashMap<String, GitStatus> {
    let mut statuses = std::collections::HashMap::new();
    if let Some(cleaned) = run_git_stdout_bounded(repo_root, &["status", "--porcelain"]) {
        for line in cleaned.lines() {
            if line.len() < 4 {
                continue;
            }
            let code = &line[0..2];
            let path_part = &line[3..];
            let path = if code.starts_with('R') {
                if let Some(pos) = path_part.find(" -> ") {
                    &path_part[pos + 4..]
                } else {
                    path_part
                }
            } else {
                path_part
            };
            let path = path.trim_matches('"').to_string();

            let status = if code.contains('D') {
                GitStatus::Deleted
            } else if code.contains('A') || code.contains('?') {
                GitStatus::Added
            } else if code.contains('M') || code.contains('R') || code.contains('T') {
                GitStatus::Modified
            } else {
                continue;
            };
            statuses.insert(path, status);
        }
    }
    statuses
}

/// Operational mode for `/prune`, enforcing the `-d`-by-default branch deletion invariant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PruneMode {
    /// Read-only preview of merged, patch-equivalent, active, and unmerged `quark/*` branches.
    Preview,
    /// Prune stale worktree admin metadata and archive-tag + `git branch -d` merged `quark/*` branches only.
    ConfirmMergedOnly,
    /// Additionally archive-tag (`archive/<slug>`) and `git branch -D` `git cherry`-proven
    /// patch-equivalent `quark/*` branches (zero unique `+` commits not on the default branch).
    ConfirmPatchEquivalent,
}

/// Parse `/prune` command arguments into a typed [`PruneMode`].
pub fn parse_prune_args(args: &str) -> Result<PruneMode, String> {
    let tokens: Vec<String> = args
        .split_whitespace()
        .map(|t| t.to_ascii_lowercase())
        .collect();
    match tokens.as_slice() {
        [] => Ok(PruneMode::Preview),
        [a] if a == "confirm" => Ok(PruneMode::ConfirmMergedOnly),
        [a, b]
            if (a == "confirm" && b == "--patch-equivalent")
                || (a == "--patch-equivalent" && b == "confirm") =>
        {
            Ok(PruneMode::ConfirmPatchEquivalent)
        }
        _ => Err(
            "Unknown `/prune` arguments. Usage: `/prune` (preview), `/prune confirm` (delete merged branches with `git branch -d` + `git worktree prune`), or `/prune confirm --patch-equivalent` (also archive-tag and remove `git cherry`-verified already-landed branches)."
                .to_string(),
        ),
    }
}

/// Counts commits on `branch` whose patch-id is not yet on `base` via `git cherry <base> <branch>`.
/// Returns `Some(0)` when every commit on `branch` is already patch-equivalent on `base`,
/// `Some(n)` when `n` unique commits remain, or `None` if `git cherry` fails (fail closed).
fn count_unpicked_cherry_commits(repo_root: &Path, base: &str, branch: &str) -> Option<usize> {
    if !hadron_gatekeeper::is_safe_git_ref(base) || !hadron_gatekeeper::is_safe_git_ref(branch) {
        return None;
    }
    let cleaned = run_git_stdout_bounded(repo_root, &["cherry", base, branch])?;
    let unpicked = cleaned
        .lines()
        .filter(|line| line.trim_start().starts_with('+'))
        .count();
    Some(unpicked)
}

/// Preview or perform safe cleanup of merged and `git cherry`-proven patch-equivalent quark branches.
///
/// Strictly upholds the `Branch Deletion Uses -d` invariant:
/// - Active branches checked out in live worktrees are never tagged or deleted.
/// - Plain `/prune confirm` deletes strictly via `git branch -d` (plus `git worktree prune`).
/// - `/prune confirm --patch-equivalent` requires explicit human authorization, re-verifies
///   `git cherry <base> <branch>` has zero unpicked `+` commits, creates and verifies an
///   `archive/<slug>` tag, and only then runs `git branch -D`.
/// - Unmerged `quark/*` branches with unique commits are always spared and reported with guidance.
pub fn prune_worktrees_and_branches(repo_root: &Path, mode: PruneMode) -> String {
    let base = hadron_gluon::worktree::default_branch(repo_root);
    let branches = list_branches(repo_root, &base);
    let checked_out: std::collections::HashSet<String> = list_worktrees_raw(repo_root)
        .into_iter()
        .filter_map(|w| w.branch)
        .collect();

    let mut active_quark: Vec<&BranchInfo> = Vec::new();
    let mut merged_branches: Vec<&BranchInfo> = Vec::new();
    let mut patch_equivalent: Vec<&BranchInfo> = Vec::new();
    let mut unmerged_quark: Vec<(&BranchInfo, Option<usize>)> = Vec::new();
    let mut unmerged_non_quark: Vec<&BranchInfo> = Vec::new();

    for b in &branches {
        if b.name.starts_with("quark/") {
            if checked_out.contains(&b.name) {
                active_quark.push(b);
            } else if b.merged {
                merged_branches.push(b);
            } else {
                match count_unpicked_cherry_commits(repo_root, &base, &b.name) {
                    Some(0) => patch_equivalent.push(b),
                    other => unmerged_quark.push((b, other)),
                }
            }
        } else if !b.merged && b.name != base {
            unmerged_non_quark.push(b);
        }
    }

    if mode == PruneMode::Preview {
        if merged_branches.is_empty()
            && patch_equivalent.is_empty()
            && unmerged_quark.is_empty()
            && active_quark.is_empty()
        {
            return if unmerged_non_quark.is_empty() {
                "No `quark/*` branches found to prune.".to_string()
            } else {
                format!(
                    "No `quark/*` branches found to prune ({} non-quark unmerged branch(es) untouched).",
                    unmerged_non_quark.len()
                )
            };
        }

        let mut msg = format!(
            "**`/prune` Preview against `{base}`** — {} merged (`-d` safe), {} patch-equivalent (`git cherry` landed), {} unmerged stale (spared), {} active in worktrees\n",
            merged_branches.len(),
            patch_equivalent.len(),
            unmerged_quark.len(),
            active_quark.len()
        );

        if !merged_branches.is_empty() {
            msg.push_str(&format!("\n**Merged into `{base}` (`git branch -d` safe):**\n"));
            for b in merged_branches.iter().take(15) {
                msg.push_str(&format!("- `{}`\n", b.name));
            }
            if merged_branches.len() > 15 {
                msg.push_str(&format!("- … and {} more\n", merged_branches.len() - 15));
            }
        }

        if !patch_equivalent.is_empty() {
            msg.push_str(&format!(
                "\n**Patch-equivalent (already landed on `{base}` via rebase/cherry-pick, 0 unique commits; shown red in `Git > Branches`):**\n"
            ));
            for b in patch_equivalent.iter().take(15) {
                msg.push_str(&format!("- `{}`\n", b.name));
            }
            if patch_equivalent.len() > 15 {
                msg.push_str(&format!("- … and {} more\n", patch_equivalent.len() - 15));
            }
        }

        if !unmerged_quark.is_empty() {
            msg.push_str(&format!(
                "\n**Unmerged stale `quark/*` branches (spared by `-d` safety guard — contain unique commits not on `{base}`):**\n"
            ));
            for (b, unpicked) in unmerged_quark.iter().take(10) {
                let detail = match unpicked {
                    Some(n) => format!("+{n} unique commit(s)"),
                    None => "unverified commits".to_string(),
                };
                msg.push_str(&format!("- `{}` ({detail})\n", b.name));
            }
            if unmerged_quark.len() > 10 {
                msg.push_str(&format!("- … and {} more\n", unmerged_quark.len() - 10));
            }
        }

        if !active_quark.is_empty() || !unmerged_non_quark.is_empty() {
            let mut notes = Vec::new();
            if !active_quark.is_empty() {
                notes.push(format!("{} active worktree branch(es) skipped", active_quark.len()));
            }
            if !unmerged_non_quark.is_empty() {
                notes.push(format!(
                    "{} non-quark unmerged branch(es) untouched",
                    unmerged_non_quark.len()
                ));
            }
            msg.push_str(&format!("\n_{}._\n", notes.join(" · ")));
        }

        let mut next_steps = Vec::new();
        if !merged_branches.is_empty() {
            next_steps.push(
                "- Run `/prune confirm` to prune stale worktree metadata, archive-tag, and delete merged branches (`git branch -d`).",
            );
        }
        if !patch_equivalent.is_empty() {
            next_steps.push(
                "- Run `/prune confirm --patch-equivalent` to also archive-tag (`archive/<slug>`) and remove `git cherry`-verified patch-equivalent branches (`-D`).",
            );
        }
        if !unmerged_quark.is_empty() {
            next_steps.push(
                "- Inspect unmerged branches in `Git > Branches` or archive-discard via `/abandon @Quark` (or `git tag archive/<slug> <branch> && git branch -D <branch>`).",
            );
        }
        if !next_steps.is_empty() {
            msg.push_str("\n");
            msg.push_str(&next_steps.join("\n"));
        }
        return msg;
    }

    let worktree_pruned = run_git_ok_bounded(repo_root, &["worktree", "prune"]);

    let mut pruned_count = 0usize;
    let mut details = Vec::new();
    let total_targets = merged_branches.len()
        + if mode == PruneMode::ConfirmPatchEquivalent {
            patch_equivalent.len()
        } else {
            0
        };

    for b in &merged_branches {
        if !hadron_gatekeeper::is_safe_git_ref(&b.name) {
            details.push(format!("- `{}` -> skipped (unsafe git ref)", b.name));
            continue;
        }
        let tag = archive_tag_name(&b.name);
        let sha = run_git(repo_root, &["rev-parse", "--verify", "-q", &b.name])
            .trim()
            .to_string();
        if !sha.is_empty() {
            let _ = run_git_ok_bounded(repo_root, &["tag", &tag, &sha]);
        }
        if run_git_ok_bounded(repo_root, &["branch", "-d", &b.name]) {
            pruned_count += 1;
            details.push(format!("- `{}` -> archived as `{tag}` & deleted (`-d`)", b.name));
        } else {
            details.push(format!("- `{}` -> skipped/could not delete (`-d`)", b.name));
        }
    }

    if mode == PruneMode::ConfirmPatchEquivalent {
        for b in &patch_equivalent {
            if !hadron_gatekeeper::is_safe_git_ref(&b.name) {
                details.push(format!("- `{}` -> skipped (unsafe git ref)", b.name));
                continue;
            }
            // Defence in depth: re-verify patch equivalence right before archive-tag + `-D`.
            if count_unpicked_cherry_commits(repo_root, &base, &b.name) != Some(0) {
                details.push(format!(
                    "- `{}` -> skipped (`git cherry` no longer proves 0 unique commits)",
                    b.name
                ));
                continue;
            }
            let tag = archive_tag_name(&b.name);
            let sha = run_git(repo_root, &["rev-parse", "--verify", "-q", &b.name])
                .trim()
                .to_string();
            if sha.is_empty() {
                details.push(format!("- `{}` -> skipped (could not resolve commit SHA)", b.name));
                continue;
            }
            let _ = run_git_ok_bounded(repo_root, &["tag", &tag, &sha]);
            let tag_commit_ref = format!("refs/tags/{tag}^{{commit}}");
            let verified_tag = run_git(repo_root, &["rev-parse", "--verify", "-q", &tag_commit_ref])
                .trim()
                .to_string();
            if verified_tag != sha {
                details.push(format!(
                    "- `{}` -> skipped (archive tag `{tag}` missing or points to a different commit than `{}`)",
                    b.name,
                    &sha[..sha.len().min(8)]
                ));
                continue;
            }
            if run_git_ok_bounded(repo_root, &["branch", "-D", &b.name]) {
                pruned_count += 1;
                details.push(format!(
                    "- `{}` -> archived as `{tag}` & deleted (`-D`, `git cherry` patch-equivalent)",
                    b.name
                ));
            } else {
                details.push(format!("- `{}` -> skipped/could not delete (`-D`)", b.name));
            }
        }
    }

    let mut summary = format!(
        "**Prune Complete ({pruned_count}/{total_targets} branches cleaned; `git worktree prune`: {})**",
        if worktree_pruned { "ok" } else { "skipped" }
    );
    if !details.is_empty() {
        summary.push_str("\n\n");
        summary.push_str(&details.join("\n"));
    } else {
        summary.push_str("\n\nNo eligible branches deleted.");
    }
    if mode == PruneMode::ConfirmMergedOnly && !patch_equivalent.is_empty() {
        summary.push_str(&format!(
            "\n\n_{} patch-equivalent branch(es) remain — run `/prune confirm --patch-equivalent` to archive and remove them._",
            patch_equivalent.len()
        ));
    }
    if !unmerged_quark.is_empty() {
        summary.push_str(&format!(
            "\n_{} unmerged `quark/*` branch(es) with unique commits were spared by the `-d` guard._",
            unmerged_quark.len()
        ));
    }
    summary
}

/// Reverts the latest landed commit on HEAD via git revert.
pub fn revert_last_landed_commit(repo_root: &Path) -> String {
    let last_sha = run_git(repo_root, &["log", "-1", "--format=%h", "HEAD"]).trim().to_string();
    if last_sha.is_empty() {
        return "No commit found on HEAD to revert.".to_string();
    }
    if run_git_ok_bounded(repo_root, &["revert", "--no-edit", &last_sha]) {
        format!("Successfully created revert commit for `{last_sha}`.")
    } else {
        format!("`git revert` failed for `{last_sha}` — resolve merge conflicts manually.")
    }
}

/// Reconstruct a canonical `quark/...` branch name from a user `/unabandon` argument and
/// its matched `archive/<slug>` tag without double-prefixing `quark/quark-...`.
fn resolve_unabandon_branch_name(raw_input: &str, matched_tag: &str) -> String {
    let raw = raw_input.trim();
    if !raw.starts_with("archive/") && raw.contains('/') {
        return raw.to_string();
    }
    let tag_slug = matched_tag.strip_prefix("archive/").unwrap_or(matched_tag);
    let body = tag_slug.strip_prefix("quark-").unwrap_or(tag_slug);
    if let Some((seat, tail)) = body.rsplit_once('-') {
        let looks_like_ulid =
            tail.len() == 26 && tail.chars().all(|c| c.is_ascii_alphanumeric());
        if !seat.is_empty() && looks_like_ulid {
            if let Some(real_seat) = seat.strip_suffix("-wip") {
                if !real_seat.is_empty() {
                    return format!("quark/{real_seat}/wip-{tail}");
                }
            }
            return format!("quark/{seat}/{tail}");
        }
    }
    format!("quark/{body}")
}

/// Restores an archived branch from its `archive/<slug>` tag.
pub fn unabandon_branch(repo_root: &Path, slug: &str) -> String {
    let raw = slug.trim();
    if raw.is_empty() {
        return "`/unabandon` needs a branch or archive tag name (e.g. `/unabandon quark/<seat>/<id>` or `/unabandon archive/<slug>`).".to_string();
    }
    if !hadron_gatekeeper::is_safe_git_ref(raw) {
        return format!("Refused unsafe git ref `{raw}`.");
    }

    let stripped = raw.strip_prefix("archive/").unwrap_or(raw);
    if stripped.is_empty() {
        return "`/unabandon` needs a branch or archive tag name (e.g. `/unabandon quark/<seat>/<id>` or `/unabandon archive/<slug>`).".to_string();
    }

    let mut tag_candidates = Vec::new();
    tag_candidates.push(format!("archive/{stripped}"));
    let normalized_vcs = archive_tag_name(stripped);
    if !tag_candidates.contains(&normalized_vcs) {
        tag_candidates.push(normalized_vcs);
    }
    let normalized_flat = format!("archive/{}", stripped.replace('/', "-"));
    if !tag_candidates.contains(&normalized_flat) {
        tag_candidates.push(normalized_flat);
    }

    let mut found: Option<(String, String)> = None;
    for candidate in &tag_candidates {
        if !hadron_gatekeeper::is_safe_git_ref(candidate) {
            continue;
        }
        let sha = run_git(repo_root, &["rev-parse", "--verify", "-q", candidate])
            .trim()
            .to_string();
        if !sha.is_empty() {
            found = Some((candidate.clone(), sha));
            break;
        }
    }

    let Some((tag, tag_sha)) = found else {
        return format!("No archive tag found matching `{}`.", tag_candidates[0]);
    };

    let branch_name = resolve_unabandon_branch_name(raw, &tag);
    if !hadron_gatekeeper::is_safe_git_ref(&branch_name) {
        return format!("Refused unsafe restored branch name `{branch_name}`.");
    }
    if run_git_ok_bounded(repo_root, &["branch", &branch_name, &tag]) {
        format!("Restored branch `{branch_name}` at `{tag}` ({tag_sha}).")
    } else {
        format!("Could not create branch `{branch_name}` from `{tag}` — branch may already exist.")
    }
}

/// True if the given directory is inside a valid git working tree.
pub fn is_git_repo(repo_root: &Path) -> bool {
    if repo_root.join(".git").exists() {
        return true;
    }
    run_git_stdout_bounded(repo_root, &["rev-parse", "--is-inside-work-tree"])
        .is_some_and(|s| s.trim() == "true")
}

/// True if HEAD points to a valid commit (repository has at least one commit).
pub fn has_commits(repo_root: &Path) -> bool {
    run_git_ok_bounded(repo_root, &["rev-parse", "--verify", "HEAD"])
}

/// Initialize a git repository in `repo_root` if not already initialized, seed a `.gitignore`,
/// and ensure an initial commit exists on `main`.
pub fn init_repository(repo_root: &Path) -> anyhow::Result<String> {
    if !repo_root.exists() {
        std::fs::create_dir_all(repo_root)?;
    }

    let is_repo = is_git_repo(repo_root);
    if !is_repo {
        let init_ok = run_git_ok_bounded(repo_root, &["init", "-b", "main"])
            || run_git_ok_bounded(repo_root, &["init"]);
        if !init_ok {
            anyhow::bail!("`git init` failed in {}", repo_root.display());
        }
    }

    // Ensure .gitignore exists with .hadron/trees/ and .hadron/gluon.lock
    let gitignore_path = repo_root.join(".gitignore");
    if gitignore_path.exists() {
        let existing = std::fs::read_to_string(&gitignore_path).unwrap_or_default();
        let mut to_append = Vec::new();
        if !existing.contains(".hadron/trees") {
            to_append.push(".hadron/trees/");
        }
        if !existing.contains(".hadron/gluon.lock") {
            to_append.push(".hadron/gluon.lock");
        }
        if !to_append.is_empty() {
            let mut updated = existing;
            if !updated.ends_with('\n') && !updated.is_empty() {
                updated.push('\n');
            }
            for item in to_append {
                updated.push_str(item);
                updated.push('\n');
            }
            std::fs::write(&gitignore_path, updated)?;
        }
    } else {
        let content = "# Hadron worktrees and daemon runtime lock\n.hadron/trees/\n.hadron/gluon.lock\n";
        std::fs::write(&gitignore_path, content)?;
    }

    if !has_commits(repo_root) {
        let _ = run_git_ok_bounded(repo_root, &["checkout", "-B", "main"]);
        let _ = run_git_ok_bounded(repo_root, &["add", ".gitignore"]);

        let mut commit_cmd = hadron_lattice::wsl::git_command(repo_root);
        commit_cmd
            .env("GIT_AUTHOR_NAME", "hadron")
            .env("GIT_AUTHOR_EMAIL", "hadron@localhost")
            .env("GIT_COMMITTER_NAME", "hadron")
            .env("GIT_COMMITTER_EMAIL", "hadron@localhost")
            .args(["commit", "-m", "chore: initialize repository for Hadron"]);
        let commit_ok = run_git_cmd_bounded(commit_cmd, "git commit").is_some_and(|o| o.success());

        if !commit_ok {
            let mut empty_cmd = hadron_lattice::wsl::git_command(repo_root);
            empty_cmd
                .env("GIT_AUTHOR_NAME", "hadron")
                .env("GIT_AUTHOR_EMAIL", "hadron@localhost")
                .env("GIT_COMMITTER_NAME", "hadron")
                .env("GIT_COMMITTER_EMAIL", "hadron@localhost")
                .args(["commit", "--allow-empty", "-m", "chore: initialize repository for Hadron"]);
            let _ = run_git_cmd_bounded(empty_cmd, "git commit --allow-empty");
        }
        Ok("Initialized Git repository on branch `main` with `.gitignore` and initial commit.".to_string())
    } else if !is_repo {
        Ok("Initialized Git repository on branch `main` with `.gitignore`.".to_string())
    } else {
        Ok("Git repository is already initialized.".to_string())
    }
}

/// Detailed tracking of the local repo against its remote upstream.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct RemoteTrackingInfo {
    pub remote_name: String,
    pub remote_url: String,
    pub repo_slug: Option<String>,
    pub current_branch: String,
    pub tracking_branch: Option<String>,
    pub ahead: usize,
    pub behind: usize,
    pub is_github: bool,
}

/// Metadata for an open GitHub issue.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct GitHubIssueInfo {
    pub number: u64,
    pub title: String,
    pub author: String,
    pub state: String,
    pub url: String,
    pub created_at: String,
}

/// Metadata for an open GitHub pull request.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct GitHubPrInfo {
    pub number: u64,
    pub title: String,
    pub author: String,
    pub state: String,
    pub url: String,
    pub head_branch: String,
}

/// Detailed view of a GitHub issue for one-click swarm dispatch.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct GitHubIssueDetail {
    pub number: u64,
    pub title: String,
    pub body: String,
    pub url: String,
    pub labels: Vec<String>,
}

/// Detailed view of a GitHub PR including review feedback and failing checks.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct GitHubPrReviewContext {
    pub number: u64,
    pub title: String,
    pub body: String,
    pub url: String,
    pub head_ref: String,
    pub review_comments: Vec<String>,
    pub failing_checks: Vec<String>,
}

/// Metadata for a GitHub Actions workflow run.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct GitHubWorkflowRunInfo {
    pub id: u64,
    pub title: String,
    pub workflow_name: String,
    pub head_branch: String,
    pub status: String,
    pub conclusion: Option<String>,
    pub event: String,
    pub url: String,
    pub created_at: String,
}

impl GitHubWorkflowRunInfo {
    /// Returns `true` when the workflow run concluded with a failure/cancelled/timed_out state.
    pub fn is_failed(&self) -> bool {
        matches!(
            self.conclusion.as_deref(),
            Some("failure" | "timed_out" | "startup_failure" | "action_required")
        )
    }

    /// Returns `true` when the workflow run is still queued or in progress.
    pub fn is_in_progress(&self) -> bool {
        !self.status.eq_ignore_ascii_case("completed")
    }
}

/// Metadata for an open GitHub security alert (CodeQL code scanning or Dependabot).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct GitHubSecurityAlertInfo {
    pub number: u64,
    /// `"CodeQL"` or `"Dependabot"`
    pub source: String,
    pub rule_id: String,
    pub severity: String,
    pub summary: String,
    pub location: Option<String>,
    pub state: String,
    pub url: String,
    pub created_at: String,
}

impl GitHubSecurityAlertInfo {
    /// Returns the `gh api --method PATCH` command to close/dismiss this alert on GitHub once fixed.
    pub fn close_gh_command(&self) -> String {
        if self.source.eq_ignore_ascii_case("Dependabot") {
            format!(
                "gh api --method PATCH repos/{{owner}}/{{repo}}/dependabot/alerts/{} -f state=dismissed -f dismissed_reason=fix_started -f dismissed_comment=\"Remediated in repository\"",
                self.number
            )
        } else {
            format!(
                "gh api --method PATCH repos/{{owner}}/{{repo}}/code-scanning/alerts/{} -f state=dismissed -f dismissed_reason=\"won't fix\" -f dismissed_comment=\"Remediated in repository\"",
                self.number
            )
        }
    }

    /// Formats an individual remediation prompt for this security alert.
    pub fn remediation_prompt(&self) -> String {
        let loc = self.location.as_deref().unwrap_or("repository");
        let close_cmd = self.close_gh_command();
        format!(
            "@orchestrator Remediate {} security alert #{} (`{}`: {}) at `{}` ({}). Once the fix is implemented and verified, close the alert on GitHub via `{}`.",
            self.source, self.number, self.rule_id, self.summary, loc, self.url, close_cmd
        )
    }

    /// Formats a bullet-item line for multi-alert remediation.
    pub fn remediation_item(&self) -> String {
        let loc = self.location.as_deref().unwrap_or("repository");
        let close_cmd = self.close_gh_command();
        format!(
            "- {} security alert #{} (`{}`: {}) at `{}` ({}) — close once fixed via `{}`",
            self.source, self.number, self.rule_id, self.summary, loc, self.url, close_cmd
        )
    }
}

/// Formats a single chat message dispatching remediation for all provided security alerts.
/// When given 1 alert, returns a direct single-line remediation prompt.
/// When given multiple alerts, packs them into a single structured list message.
pub fn format_security_alerts_remediation_message(alerts: &[GitHubSecurityAlertInfo]) -> String {
    match alerts.len() {
        0 => "@orchestrator Check and remediate open security alerts.".to_string(),
        1 => alerts[0].remediation_prompt(),
        n => {
            let mut msg = format!(
                "@orchestrator Remediate the following {n} security alerts and close each on GitHub once fixed:\n"
            );
            for alert in alerts {
                msg.push_str(&alert.remediation_item());
                msg.push('\n');
            }
            msg.trim_end().to_string()
        }
    }
}

/// Extracts repository slug (owner/repo) from an HTTP, SSH, or git remote URL.
pub fn parse_repo_slug_from_url(url: &str) -> Option<String> {
    let trimmed = url.trim();
    if trimmed.is_empty() {
        return None;
    }
    // Handle SSH format: git@github.com:owner/repo.git or user@host:owner/repo.git
    if let Some((_host, path)) = trimmed.split_once(':') {
        if !trimmed.contains("://") {
            let clean_path = path.trim_end_matches(".git").trim_start_matches('/');
            let parts: Vec<&str> = clean_path.split('/').filter(|s| !s.is_empty()).collect();
            if parts.len() >= 2 {
                return Some(format!("{}/{}", parts[parts.len() - 2], parts[parts.len() - 1]));
            }
        }
    }
    // Handle URL format: https://github.com/owner/repo.git or ssh://git@github.com/owner/repo.git
    if let Some(pos) = trimmed.find("://") {
        let after_scheme = &trimmed[pos + 3..];
        if let Some((_host, path)) = after_scheme.split_once('/') {
            let clean_path = path.trim_end_matches(".git").trim_start_matches('/');
            let parts: Vec<&str> = clean_path.split('/').filter(|s| !s.is_empty()).collect();
            if parts.len() >= 2 {
                return Some(format!("{}/{}", parts[parts.len() - 2], parts[parts.len() - 1]));
            }
        }
    }
    None
}

/// Parse ahead and behind numbers from `git rev-list --left-right --count A...B`.
pub fn parse_ahead_behind(output: &str) -> (usize, usize) {
    let parts: Vec<&str> = output.split_whitespace().collect();
    if parts.len() >= 2 {
        let ahead = parts[0].parse().unwrap_or(0);
        let behind = parts[1].parse().unwrap_or(0);
        (ahead, behind)
    } else {
        (0, 0)
    }
}

/// Query local git configuration and rev-list to get upstream tracking info for `repo_root`.
pub fn get_remote_tracking_info(repo_root: &Path) -> RemoteTrackingInfo {
    let mut remote_url = run_git(repo_root, &["remote", "get-url", "origin"]).trim().to_string();
    let mut remote_name = if remote_url.is_empty() {
        String::new()
    } else {
        "origin".to_string()
    };
    if remote_url.is_empty() {
        let remotes = run_git(repo_root, &["remote"]);
        if let Some(first) = remotes.lines().next() {
            let first = first.trim();
            if !first.is_empty() {
                remote_name = first.to_string();
                remote_url = run_git(repo_root, &["remote", "get-url", first]).trim().to_string();
            }
        }
    }

    let repo_slug = parse_repo_slug_from_url(&remote_url);
    let is_github = remote_url.contains("github.com");

    let current_branch = run_git(repo_root, &["rev-parse", "--abbrev-ref", "HEAD"]).trim().to_string();
    let mut tracking_branch = if remote_url.is_empty() {
        String::new()
    } else {
        run_git(repo_root, &["rev-parse", "--abbrev-ref", "@{u}"]).trim().to_string()
    };
    if !remote_url.is_empty() && (tracking_branch.is_empty() || tracking_branch.contains("@{u}")) {
        let candidate_main = format!("{remote_name}/main");
        let check_remote_main = run_git(repo_root, &["rev-parse", "--verify", &candidate_main]);
        if !check_remote_main.trim().is_empty() {
            tracking_branch = candidate_main;
        } else {
            let candidate_master = format!("{remote_name}/master");
            let check_remote_master = run_git(repo_root, &["rev-parse", "--verify", &candidate_master]);
            if !check_remote_master.trim().is_empty() {
                tracking_branch = candidate_master;
            } else {
                tracking_branch = String::new();
            }
        }
    }

    let (ahead, behind) =
        if !tracking_branch.is_empty() && hadron_gatekeeper::is_safe_git_ref(&tracking_branch) {
            let rev_list = run_git(
                repo_root,
                &["rev-list", "--left-right", "--count", &format!("HEAD...{tracking_branch}")],
            );
            parse_ahead_behind(&rev_list)
        } else {
            (0, 0)
        };

    RemoteTrackingInfo {
        remote_name,
        remote_url,
        repo_slug,
        current_branch,
        tracking_branch: if tracking_branch.is_empty() { None } else { Some(tracking_branch) },
        ahead,
        behind,
        is_github,
    }
}

/// Parse `gh issue list --json number,title,author,state,url,createdAt` JSON into [`GitHubIssueInfo`] rows.
pub fn parse_github_issues_json(bytes: &[u8]) -> Result<Vec<GitHubIssueInfo>, String> {
    #[derive(serde::Deserialize)]
    struct RawAuthor {
        login: Option<String>,
    }
    #[derive(serde::Deserialize)]
    struct RawIssue {
        number: u64,
        title: String,
        author: Option<RawAuthor>,
        state: Option<String>,
        url: Option<String>,
        #[serde(rename = "createdAt")]
        created_at: Option<String>,
    }

    let raw: Vec<RawIssue> = serde_json::from_slice(bytes)
        .map_err(|e| format!("Failed to parse gh output: {e}"))?;

    Ok(raw
        .into_iter()
        .map(|i| GitHubIssueInfo {
            number: i.number,
            title: i.title,
            author: i.author.and_then(|a| a.login).unwrap_or_else(|| "ghost".to_string()),
            state: i.state.unwrap_or_else(|| "OPEN".to_string()),
            url: i.url.unwrap_or_default(),
            created_at: i
                .created_at
                .map(|d| d.chars().take(10).collect())
                .unwrap_or_default(),
        })
        .collect())
}

/// Fetch open GitHub issues via the `gh` CLI in `repo_root`.
pub fn fetch_github_issues(repo_root: &Path) -> Result<Vec<GitHubIssueInfo>, String> {
    let cleaned = run_gh_bounded(
        repo_root,
        &[
            "issue",
            "list",
            "--limit",
            "25",
            "--json",
            "number,title,author,state,url,createdAt",
        ],
        "gh issue list",
        "gh returned non-zero exit status",
    )?;
    parse_github_issues_json(cleaned.as_bytes())
}

/// Parse `gh pr list --json number,title,author,state,url,headRefName` JSON into [`GitHubPrInfo`] rows.
pub fn parse_github_prs_json(bytes: &[u8]) -> Result<Vec<GitHubPrInfo>, String> {
    #[derive(serde::Deserialize)]
    struct RawAuthor {
        login: Option<String>,
    }
    #[derive(serde::Deserialize)]
    struct RawPr {
        number: u64,
        title: String,
        author: Option<RawAuthor>,
        state: Option<String>,
        url: Option<String>,
        #[serde(rename = "headRefName")]
        head_ref_name: Option<String>,
    }

    let raw: Vec<RawPr> = serde_json::from_slice(bytes)
        .map_err(|e| format!("Failed to parse gh output: {e}"))?;

    Ok(raw
        .into_iter()
        .map(|p| GitHubPrInfo {
            number: p.number,
            title: p.title,
            author: p.author.and_then(|a| a.login).unwrap_or_else(|| "ghost".to_string()),
            state: p.state.unwrap_or_else(|| "OPEN".to_string()),
            url: p.url.unwrap_or_default(),
            head_branch: p.head_ref_name.unwrap_or_default(),
        })
        .collect())
}

/// Fetch open GitHub pull requests via the `gh` CLI in `repo_root`.
pub fn fetch_github_prs(repo_root: &Path) -> Result<Vec<GitHubPrInfo>, String> {
    let cleaned = run_gh_bounded(
        repo_root,
        &[
            "pr",
            "list",
            "--limit",
            "25",
            "--json",
            "number,title,author,state,url,headRefName",
        ],
        "gh pr list",
        "gh returned non-zero exit status",
    )?;
    parse_github_prs_json(cleaned.as_bytes())
}

pub(crate) fn truncate_utf8_bytes(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        return s;
    }
    let mut idx = max_bytes;
    while idx > 0 && !s.is_char_boundary(idx) {
        idx -= 1;
    }
    &s[..idx]
}

/// Parse `gh issue view <num> --json number,title,body,url,labels` JSON into [`GitHubIssueDetail`].
pub fn parse_github_issue_detail_json(bytes: &[u8]) -> Result<GitHubIssueDetail, String> {
    #[derive(serde::Deserialize)]
    struct RawLabel {
        name: Option<String>,
    }
    #[derive(serde::Deserialize)]
    struct RawIssueDetail {
        number: u64,
        title: String,
        body: Option<String>,
        url: Option<String>,
        #[serde(default)]
        labels: Vec<RawLabel>,
    }

    let raw: RawIssueDetail = serde_json::from_slice(bytes)
        .map_err(|e| format!("Failed to parse gh issue view output: {e}"))?;

    Ok(GitHubIssueDetail {
        number: raw.number,
        title: raw.title,
        body: raw.body.unwrap_or_default(),
        url: raw.url.unwrap_or_default(),
        labels: raw
            .labels
            .into_iter()
            .filter_map(|l| l.name.filter(|n| !n.trim().is_empty()))
            .collect(),
    })
}

/// Fetch full GitHub issue details for `number` via `gh issue view`.
pub fn fetch_github_issue_detail(
    repo_root: &Path,
    number: u64,
) -> Result<GitHubIssueDetail, String> {
    let num_arg = number.to_string();
    let cleaned = run_gh_bounded(
        repo_root,
        &[
            "issue",
            "view",
            &num_arg,
            "--json",
            "number,title,body,url,labels",
        ],
        "gh issue view",
        &format!("gh issue view #{number} returned non-zero exit status"),
    )?;
    parse_github_issue_detail_json(cleaned.as_bytes())
}

/// Parse `gh pr view <num> --json number,title,body,url,headRefName,reviews,comments,statusCheckRollup` JSON.
pub fn parse_github_pr_review_context_json(
    bytes: &[u8],
) -> Result<GitHubPrReviewContext, String> {
    #[derive(serde::Deserialize)]
    struct RawAuthor {
        login: Option<String>,
    }
    #[derive(serde::Deserialize)]
    struct RawReview {
        author: Option<RawAuthor>,
        state: Option<String>,
        body: Option<String>,
    }
    #[derive(serde::Deserialize)]
    struct RawComment {
        author: Option<RawAuthor>,
        body: Option<String>,
    }
    #[derive(serde::Deserialize)]
    struct RawCheck {
        name: Option<String>,
        context: Option<String>,
        state: Option<String>,
        conclusion: Option<String>,
        #[serde(rename = "detailsUrl")]
        details_url: Option<String>,
    }
    #[derive(serde::Deserialize)]
    struct RawPrDetail {
        number: u64,
        title: String,
        body: Option<String>,
        url: Option<String>,
        #[serde(rename = "headRefName")]
        head_ref_name: Option<String>,
        #[serde(default)]
        reviews: Vec<RawReview>,
        #[serde(default)]
        comments: Vec<RawComment>,
        #[serde(rename = "statusCheckRollup", default)]
        status_check_rollup: Vec<RawCheck>,
    }

    let raw: RawPrDetail = serde_json::from_slice(bytes)
        .map_err(|e| format!("Failed to parse gh pr view output: {e}"))?;

    let mut review_comments = Vec::new();
    for rev in raw.reviews {
        let author = rev
            .author
            .and_then(|a| a.login)
            .unwrap_or_else(|| "reviewer".to_string());
        let state = rev.state.unwrap_or_default();
        let body = rev.body.unwrap_or_default();
        let body_trimmed = body.trim();
        if !body_trimmed.is_empty() || state.eq_ignore_ascii_case("CHANGES_REQUESTED") {
            let excerpt = truncate_utf8_bytes(body_trimmed, 300);
            if state.is_empty() {
                review_comments.push(format!("@{author}: {excerpt}"));
            } else if excerpt.is_empty() {
                review_comments.push(format!("@{author} ({state})"));
            } else {
                review_comments.push(format!("@{author} ({state}): {excerpt}"));
            }
        }
    }
    for comment in raw.comments {
        let author = comment
            .author
            .and_then(|a| a.login)
            .unwrap_or_else(|| "commenter".to_string());
        let body = comment.body.unwrap_or_default();
        let body_trimmed = body.trim();
        if !body_trimmed.is_empty() {
            let excerpt = truncate_utf8_bytes(body_trimmed, 300);
            review_comments.push(format!("@{author}: {excerpt}"));
        }
    }
    if review_comments.len() > 10 {
        let start = review_comments.len() - 10;
        review_comments.drain(..start);
    }

    let mut failing_checks = Vec::new();
    for chk in raw.status_check_rollup {
        let outcome = chk
            .conclusion
            .as_deref()
            .filter(|s| !s.is_empty())
            .or(chk.state.as_deref())
            .unwrap_or_default();
        let is_fail = matches!(
            outcome.to_ascii_uppercase().as_str(),
            "FAILURE" | "TIMED_OUT" | "ACTION_REQUIRED" | "ERROR" | "STARTUP_FAILURE"
        );
        if is_fail {
            let name = chk
                .name
                .or(chk.context)
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| "unnamed-check".to_string());
            let detail = match chk.details_url.filter(|u| !u.is_empty()) {
                Some(url) => format!("{name} ({outcome}) — {url}"),
                None => format!("{name} ({outcome})"),
            };
            failing_checks.push(detail);
        }
    }

    Ok(GitHubPrReviewContext {
        number: raw.number,
        title: raw.title,
        body: raw.body.unwrap_or_default(),
        url: raw.url.unwrap_or_default(),
        head_ref: raw.head_ref_name.unwrap_or_default(),
        review_comments,
        failing_checks,
    })
}

/// Fetch PR review feedback and failing checks for `number` via `gh pr view`.
pub fn fetch_github_pr_review_context(
    repo_root: &Path,
    number: u64,
) -> Result<GitHubPrReviewContext, String> {
    let num_arg = number.to_string();
    let cleaned = run_gh_bounded(
        repo_root,
        &[
            "pr",
            "view",
            &num_arg,
            "--json",
            "number,title,body,url,headRefName,reviews,comments,statusCheckRollup",
        ],
        "gh pr view",
        &format!("gh pr view #{number} returned non-zero exit status"),
    )?;
    parse_github_pr_review_context_json(cleaned.as_bytes())
}

/// Format a structured `@orchestrator` dispatch message for a GitHub issue.
pub fn format_issue_dispatch_prompt(detail: &GitHubIssueDetail) -> String {
    let mut msg = format!(
        "@orchestrator Implement GitHub issue #{}: {}",
        detail.number,
        detail.title.trim()
    );
    if !detail.url.trim().is_empty() {
        msg.push_str(&format!(" ({})", detail.url.trim()));
    }
    if !detail.labels.is_empty() {
        msg.push_str(&format!("\nLabels: {}", detail.labels.join(", ")));
    }
    let body = detail.body.trim();
    if !body.is_empty() {
        let bounded = truncate_utf8_bytes(body, 2000);
        msg.push_str("\n\nIssue description:\n");
        msg.push_str(bounded);
        if bounded.len() < body.len() {
            msg.push_str("\n…");
        }
    }
    msg
}

/// Format a structured `@orchestrator` remediation message for a GitHub PR's review feedback & checks.
pub fn format_pr_review_dispatch_prompt(ctx: &GitHubPrReviewContext) -> String {
    let branch_note = if ctx.head_ref.trim().is_empty() {
        String::new()
    } else {
        format!(" on branch `{}`", ctx.head_ref.trim())
    };
    let mut msg = format!(
        "@orchestrator Fix review feedback and failing checks for PR #{}{branch_note}: {}",
        ctx.number,
        ctx.title.trim()
    );
    if !ctx.url.trim().is_empty() {
        msg.push_str(&format!(" ({})", ctx.url.trim()));
    }
    if !ctx.failing_checks.is_empty() {
        msg.push_str("\n\nFailing checks:");
        for chk in &ctx.failing_checks {
            msg.push_str(&format!("\n- {chk}"));
        }
    }
    if !ctx.review_comments.is_empty() {
        msg.push_str("\n\nReview comments:");
        for c in &ctx.review_comments {
            msg.push_str(&format!("\n- {c}"));
        }
    }
    let body = ctx.body.trim();
    if !body.is_empty() && ctx.failing_checks.is_empty() && ctx.review_comments.is_empty() {
        let bounded = truncate_utf8_bytes(body, 1200);
        msg.push_str("\n\nPR summary:\n");
        msg.push_str(bounded);
        if bounded.len() < body.len() {
            msg.push_str("\n…");
        }
    }
    msg
}

/// Parse `gh run list --json ...` output into [`GitHubWorkflowRunInfo`] rows.
pub fn parse_github_actions_json(bytes: &[u8]) -> Result<Vec<GitHubWorkflowRunInfo>, String> {
    #[derive(serde::Deserialize)]
    struct RawRun {
        #[serde(rename = "databaseId", default)]
        database_id: u64,
        #[serde(rename = "displayTitle", default)]
        display_title: String,
        #[serde(default)]
        name: String,
        #[serde(rename = "workflowName", default)]
        workflow_name: String,
        #[serde(rename = "headBranch", default)]
        head_branch: String,
        #[serde(default)]
        status: String,
        conclusion: Option<String>,
        #[serde(default)]
        event: String,
        #[serde(default)]
        url: String,
        #[serde(rename = "createdAt")]
        created_at: Option<String>,
    }

    let raw: Vec<RawRun> = serde_json::from_slice(bytes)
        .map_err(|e| format!("Failed to parse gh run list output: {e}"))?;

    Ok(raw
        .into_iter()
        .map(|r| {
            let title = if !r.display_title.is_empty() {
                r.display_title
            } else if !r.name.is_empty() {
                r.name
            } else {
                r.workflow_name.clone()
            };
            GitHubWorkflowRunInfo {
                id: r.database_id,
                title,
                workflow_name: r.workflow_name,
                head_branch: r.head_branch,
                status: if r.status.is_empty() {
                    "completed".to_string()
                } else {
                    r.status
                },
                conclusion: r.conclusion.filter(|s| !s.is_empty()),
                event: r.event,
                url: r.url,
                created_at: r
                    .created_at
                    .map(|d| d.chars().take(10).collect())
                    .unwrap_or_default(),
            }
        })
        .collect())
}

/// Fetch recent GitHub Actions workflow runs via the `gh` CLI in `repo_root`.
pub fn fetch_github_actions(repo_root: &Path) -> Result<Vec<GitHubWorkflowRunInfo>, String> {
    let cleaned = run_gh_bounded(
        repo_root,
        &[
            "run",
            "list",
            "--limit",
            "10",
            "--json",
            "databaseId,displayTitle,workflowName,headBranch,status,conclusion,event,url,createdAt",
        ],
        "gh run list",
        "gh run list returned non-zero exit status",
    )?;
    parse_github_actions_json(cleaned.as_bytes())
}

/// Parse GitHub Code Scanning (`code-scanning/alerts`) JSON array into [`GitHubSecurityAlertInfo`] rows.
pub fn parse_code_scanning_alerts_json(bytes: &[u8]) -> Result<Vec<GitHubSecurityAlertInfo>, String> {
    #[derive(serde::Deserialize)]
    struct RawRule {
        #[serde(default)]
        id: String,
        #[serde(default)]
        description: String,
        security_severity_level: Option<String>,
        severity: Option<String>,
    }
    #[derive(serde::Deserialize)]
    struct RawLocation {
        path: Option<String>,
        start_line: Option<u64>,
    }
    #[derive(serde::Deserialize)]
    struct RawMessage {
        text: Option<String>,
    }
    #[derive(serde::Deserialize)]
    struct RawInstance {
        location: Option<RawLocation>,
        message: Option<RawMessage>,
    }
    #[derive(serde::Deserialize)]
    struct RawTool {
        name: Option<String>,
    }
    #[derive(serde::Deserialize)]
    struct RawAlert {
        number: u64,
        #[serde(default)]
        state: String,
        #[serde(default)]
        html_url: String,
        created_at: Option<String>,
        rule: Option<RawRule>,
        tool: Option<RawTool>,
        most_recent_instance: Option<RawInstance>,
    }

    let raw: Vec<RawAlert> = serde_json::from_slice(bytes)
        .map_err(|e| format!("Failed to parse code-scanning alerts: {e}"))?;

    Ok(raw
        .into_iter()
        .filter(|a| a.state.is_empty() || a.state.eq_ignore_ascii_case("open"))
        .map(|a| {
            let source = a
                .tool
                .and_then(|t| t.name)
                .filter(|n| !n.is_empty())
                .unwrap_or_else(|| "CodeQL".to_string());
            let (rule_id, rule_desc, severity) = match a.rule {
                Some(r) => {
                    let sev = r
                        .security_severity_level
                        .or(r.severity)
                        .unwrap_or_else(|| "warning".to_string());
                    (r.id, r.description, sev)
                }
                None => (String::new(), String::new(), "warning".to_string()),
            };
            let (location, inst_msg) = match a.most_recent_instance {
                Some(inst) => {
                    let loc = inst.location.and_then(|l| match (l.path, l.start_line) {
                        (Some(p), Some(line)) => Some(format!("{p}:{line}")),
                        (Some(p), None) => Some(p),
                        _ => None,
                    });
                    let msg = inst.message.and_then(|m| m.text);
                    (loc, msg)
                }
                None => (None, None),
            };
            let summary = if !rule_desc.is_empty() {
                rule_desc
            } else if let Some(m) = inst_msg {
                m
            } else {
                rule_id.clone()
            };
            GitHubSecurityAlertInfo {
                number: a.number,
                source,
                rule_id,
                severity,
                summary,
                location,
                state: if a.state.is_empty() {
                    "open".to_string()
                } else {
                    a.state
                },
                url: a.html_url,
                created_at: a
                    .created_at
                    .map(|d| d.chars().take(10).collect())
                    .unwrap_or_default(),
            }
        })
        .collect())
}

fn parse_cargo_lock_versions(lock_content: &str, pkg_name: &str) -> Vec<String> {
    let mut versions = Vec::new();
    for block in lock_content.split("[[package]]").skip(1) {
        let mut name = None;
        let mut version = None;
        for line in block.lines() {
            let trimmed = line.trim();
            if let Some(rest) = trimmed.strip_prefix("name = ") {
                name = Some(rest.trim_matches('"'));
            } else if let Some(rest) = trimmed.strip_prefix("version = ") {
                version = Some(rest.trim_matches('"'));
            }
            if name.is_some() && version.is_some() {
                break;
            }
        }
        if name == Some(pkg_name) {
            if let Some(v) = version {
                versions.push(v.to_string());
            }
        }
    }
    versions
}

fn parse_semver_key(v: &str) -> Option<(u64, u64, u64, bool, &str)> {
    let trimmed = v
        .trim()
        .trim_start_matches('=')
        .trim()
        .trim_start_matches('v');
    let without_build = trimmed.split('+').next().unwrap_or(trimmed);
    let (core, pre) = match without_build.split_once('-') {
        Some((c, p)) => (c, p),
        None => (without_build, ""),
    };
    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next()?.parse::<u64>().ok()?;
    let patch = parts.next()?.parse::<u64>().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some((major, minor, patch, pre.is_empty(), pre))
}

fn is_cargo_lock_alert_remediated(
    repo_root: &Path,
    manifest_path: &str,
    pkg_name: &str,
    version_requirement: Option<&str>,
    first_patched_version: Option<&str>,
) -> bool {
    let rel = Path::new(manifest_path);
    if rel.is_absolute()
        || rel.file_name().and_then(|f| f.to_str()) != Some("Cargo.lock")
        || rel
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return false;
    }
    let Ok(lock_content) = std::fs::read_to_string(repo_root.join(rel)) else {
        return false;
    };
    let versions = parse_cargo_lock_versions(&lock_content, pkg_name);
    if versions.is_empty() {
        return false;
    }

    let vuln_ver = version_requirement
        .map(|r| r.trim().trim_start_matches('=').trim())
        .filter(|r| !r.is_empty() && !r.contains(['<', '>', ',', '^', '~', '*']));
    if let Some(vv) = vuln_ver {
        if versions.iter().any(|v| v == vv) {
            return false;
        }
    }

    if let Some(patched_str) = first_patched_version.map(str::trim).filter(|s| !s.is_empty()) {
        let Some(patched_sv) = parse_semver_key(patched_str) else {
            return false;
        };
        let parsed_versions: Option<Vec<_>> = versions.iter().map(|v| parse_semver_key(v)).collect();
        let Some(parsed_versions) = parsed_versions else {
            return false;
        };
        let same_series: Vec<_> = parsed_versions
            .iter()
            .copied()
            .filter(|v| v.0 == patched_sv.0 && (patched_sv.0 > 0 || v.1 == patched_sv.1))
            .collect();
        if !same_series.is_empty() {
            return same_series.iter().all(|v| *v >= patched_sv);
        }
        return parsed_versions.iter().all(|v| *v >= patched_sv);
    }

    if let Some(vv) = vuln_ver {
        let Some(vuln_sv) = parse_semver_key(vv) else {
            return false;
        };
        let parsed_versions: Option<Vec<_>> = versions.iter().map(|v| parse_semver_key(v)).collect();
        let Some(parsed_versions) = parsed_versions else {
            return false;
        };
        let same_series: Vec<_> = parsed_versions
            .iter()
            .copied()
            .filter(|v| v.0 == vuln_sv.0 && (vuln_sv.0 > 0 || v.1 == vuln_sv.1))
            .collect();
        return !same_series.is_empty() && same_series.iter().all(|v| *v > vuln_sv);
    }

    false
}

/// Parse GitHub Dependabot (`dependabot/alerts`) JSON array into [`GitHubSecurityAlertInfo`] rows.
pub fn parse_dependabot_alerts_json(bytes: &[u8]) -> Result<Vec<GitHubSecurityAlertInfo>, String> {
    parse_dependabot_alerts_json_for_repo(bytes, None)
}

/// Parse GitHub Dependabot (`dependabot/alerts`) JSON array into [`GitHubSecurityAlertInfo`] rows,
/// filtering out `Cargo.lock` alerts that have already been remediated in `repo_root`.
pub fn parse_dependabot_alerts_json_for_repo(
    bytes: &[u8],
    repo_root: Option<&Path>,
) -> Result<Vec<GitHubSecurityAlertInfo>, String> {
    #[derive(serde::Deserialize)]
    struct RawPkg {
        name: Option<String>,
    }
    #[derive(serde::Deserialize)]
    struct RawDep {
        package: Option<RawPkg>,
        manifest_path: Option<String>,
        version_requirement: Option<String>,
    }
    #[derive(serde::Deserialize)]
    struct RawAdvisory {
        ghsa_id: Option<String>,
        cve_id: Option<String>,
        summary: Option<String>,
        severity: Option<String>,
    }
    #[derive(serde::Deserialize)]
    struct RawPatchedVersion {
        identifier: Option<String>,
    }
    #[derive(serde::Deserialize)]
    struct RawVulnerability {
        first_patched_version: Option<RawPatchedVersion>,
    }
    #[derive(serde::Deserialize)]
    struct RawDepAlert {
        number: u64,
        #[serde(default)]
        state: String,
        #[serde(default)]
        html_url: String,
        created_at: Option<String>,
        dependency: Option<RawDep>,
        security_advisory: Option<RawAdvisory>,
        security_vulnerability: Option<RawVulnerability>,
    }

    let raw: Vec<RawDepAlert> = serde_json::from_slice(bytes)
        .map_err(|e| format!("Failed to parse dependabot alerts: {e}"))?;

    Ok(raw
        .into_iter()
        .filter(|a| a.state.is_empty() || a.state.eq_ignore_ascii_case("open"))
        .filter(|a| {
            let Some(root) = repo_root else {
                return true;
            };
            let Some(dep) = a.dependency.as_ref() else {
                return true;
            };
            let Some(manifest) = dep.manifest_path.as_deref() else {
                return true;
            };
            let Some(pkg) = dep.package.as_ref().and_then(|p| p.name.as_deref()) else {
                return true;
            };
            let first_patched = a
                .security_vulnerability
                .as_ref()
                .and_then(|v| v.first_patched_version.as_ref())
                .and_then(|p| p.identifier.as_deref());
            !is_cargo_lock_alert_remediated(
                root,
                manifest,
                pkg,
                dep.version_requirement.as_deref(),
                first_patched,
            )
        })
        .map(|a| {
            let (pkg_name, manifest) = match a.dependency {
                Some(d) => (d.package.and_then(|p| p.name), d.manifest_path),
                None => (None, None),
            };
            let (rule_id, summary, severity) = match a.security_advisory {
                Some(adv) => {
                    let id = adv
                        .cve_id
                        .or(adv.ghsa_id)
                        .or(pkg_name.clone())
                        .unwrap_or_else(|| "dependabot".to_string());
                    let sum = match (&pkg_name, adv.summary) {
                        (Some(pkg), Some(s)) => format!("{pkg}: {s}"),
                        (None, Some(s)) => s,
                        (Some(pkg), None) => pkg.clone(),
                        (None, None) => id.clone(),
                    };
                    let sev = adv.severity.unwrap_or_else(|| "medium".to_string());
                    (id, sum, sev)
                }
                None => (
                    pkg_name.clone().unwrap_or_else(|| "dependabot".to_string()),
                    pkg_name.unwrap_or_else(|| "Dependabot alert".to_string()),
                    "medium".to_string(),
                ),
            };
            GitHubSecurityAlertInfo {
                number: a.number,
                source: "Dependabot".to_string(),
                rule_id,
                severity,
                summary,
                location: manifest,
                state: if a.state.is_empty() {
                    "open".to_string()
                } else {
                    a.state
                },
                url: a.html_url,
                created_at: a
                    .created_at
                    .map(|d| d.chars().take(10).collect())
                    .unwrap_or_default(),
            }
        })
        .collect())
}

/// Return alert numbers of open Dependabot alerts in `bytes` that have already been remediated in `repo_root`'s `Cargo.lock`.
pub fn remediated_dependabot_alert_numbers(bytes: &[u8], repo_root: &Path) -> Vec<u64> {
    #[derive(serde::Deserialize)]
    struct RawPkg {
        name: Option<String>,
    }
    #[derive(serde::Deserialize)]
    struct RawDep {
        package: Option<RawPkg>,
        manifest_path: Option<String>,
        version_requirement: Option<String>,
    }
    #[derive(serde::Deserialize)]
    struct RawPatchedVersion {
        identifier: Option<String>,
    }
    #[derive(serde::Deserialize)]
    struct RawVulnerability {
        first_patched_version: Option<RawPatchedVersion>,
    }
    #[derive(serde::Deserialize)]
    struct RawDepAlert {
        number: u64,
        #[serde(default)]
        state: String,
        dependency: Option<RawDep>,
        security_vulnerability: Option<RawVulnerability>,
    }

    let Ok(raw) = serde_json::from_slice::<Vec<RawDepAlert>>(bytes) else {
        return Vec::new();
    };

    raw.into_iter()
        .filter(|a| a.state.is_empty() || a.state.eq_ignore_ascii_case("open"))
        .filter(|a| {
            let Some(dep) = a.dependency.as_ref() else {
                return false;
            };
            let Some(manifest) = dep.manifest_path.as_deref() else {
                return false;
            };
            let Some(pkg) = dep.package.as_ref().and_then(|p| p.name.as_deref()) else {
                return false;
            };
            let first_patched = a
                .security_vulnerability
                .as_ref()
                .and_then(|v| v.first_patched_version.as_ref())
                .and_then(|p| p.identifier.as_deref());
            is_cargo_lock_alert_remediated(
                repo_root,
                manifest,
                pkg,
                dep.version_requirement.as_deref(),
                first_patched,
            )
        })
        .map(|a| a.number)
        .collect()
}

/// Close (dismiss) a security alert on GitHub via `gh api --method PATCH`.
pub fn close_github_security_alert(
    repo_root: &Path,
    repo_slug: Option<&str>,
    source: &str,
    alert_number: u64,
    comment: &str,
) -> Result<(), String> {
    let slug = match repo_slug.filter(|s| !s.trim().is_empty()) {
        Some(s) => s.to_string(),
        None => get_remote_tracking_info(repo_root)
            .repo_slug
            .unwrap_or_else(|| "{owner}/{repo}".to_string()),
    };

    let (endpoint, reason) = if source.eq_ignore_ascii_case("Dependabot") {
        (
            format!("repos/{slug}/dependabot/alerts/{alert_number}"),
            "fix_started",
        )
    } else {
        (
            format!("repos/{slug}/code-scanning/alerts/{alert_number}"),
            "won't fix",
        )
    };

    let reason_arg = format!("dismissed_reason={reason}");
    let comment_arg = format!("dismissed_comment={comment}");
    let mut cmd = hadron_lattice::wsl::wsl_aware_command(repo_root, "gh");
    cmd.env("GH_PROMPT_DISABLED", "1").args([
        "api",
        "--method",
        "PATCH",
        &endpoint,
        "-f",
        "state=dismissed",
        "-f",
        &reason_arg,
        "-f",
        &comment_arg,
    ]);
    run_vcs_bounded(
        cmd,
        GH_COMMAND_DEADLINE,
        "gh api security alert dismiss",
        &format!("Failed to invoke gh api to close alert #{alert_number}"),
        &format!("gh api PATCH {endpoint} returned non-zero exit status"),
    )
    .map(|_| ())
    .map_err(|err| format!("gh api PATCH {endpoint} failed: {err}"))
}

fn fold_security_alert_responses(
    cs_res: Result<String, String>,
    dep_res: Result<String, String>,
    repo_root: Option<&Path>,
    mut on_remediated_dependabot: impl FnMut(u64),
) -> Result<Vec<GitHubSecurityAlertInfo>, String> {
    let mut alerts = Vec::new();
    let mut any_ok = false;
    let mut errors = Vec::new();

    match cs_res {
        Ok(cleaned) => match parse_code_scanning_alerts_json(cleaned.as_bytes()) {
            Ok(mut cs) => {
                any_ok = true;
                alerts.append(&mut cs);
            }
            Err(e) => errors.push(e),
        },
        Err(e) => errors.push(e),
    }

    match dep_res {
        Ok(cleaned) => match parse_dependabot_alerts_json_for_repo(cleaned.as_bytes(), repo_root) {
            Ok(mut dep) => {
                any_ok = true;
                if let Some(root) = repo_root {
                    for num in remediated_dependabot_alert_numbers(cleaned.as_bytes(), root) {
                        on_remediated_dependabot(num);
                    }
                }
                alerts.append(&mut dep);
            }
            Err(e) => errors.push(e),
        },
        Err(e) => errors.push(e),
    }

    if !any_ok && !errors.is_empty() {
        return Err(errors.join("; "));
    }

    Ok(alerts)
}

/// Fetch open GitHub security warnings (CodeQL code-scanning + Dependabot alerts) via `gh api`.
pub fn fetch_github_security_alerts(
    repo_root: &Path,
    repo_slug: Option<&str>,
) -> Result<Vec<GitHubSecurityAlertInfo>, String> {
    let slug = match repo_slug.filter(|s| !s.trim().is_empty()) {
        Some(s) => s.to_string(),
        None => get_remote_tracking_info(repo_root)
            .repo_slug
            .ok_or_else(|| "No GitHub repository slug resolved for workspace".to_string())?,
    };

    let cs_res = run_gh_bounded(
        repo_root,
        &[
            "api",
            &format!("repos/{slug}/code-scanning/alerts?state=open"),
        ],
        "gh api code-scanning alerts",
        "gh api code-scanning alerts returned non-zero exit status",
    );
    let dep_res = run_gh_bounded(
        repo_root,
        &["api", &format!("repos/{slug}/dependabot/alerts?state=open")],
        "gh api dependabot alerts",
        "gh api dependabot alerts returned non-zero exit status",
    );

    fold_security_alert_responses(cs_res, dep_res, Some(repo_root), |num| {
        if let Err(e) = close_github_security_alert(
            repo_root,
            Some(&slug),
            "Dependabot",
            num,
            "Remediated in local Cargo.lock (upgraded to patched version).",
        ) {
            eprintln!("chamber: failed to auto-close remediated Dependabot alert #{num}: {e}");
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn the_repo_root_is_the_parent_of_the_hadron_dir() {
        let field = PathBuf::from("/home/user/project/.hadron/field.jsonl");
        assert_eq!(repo_root_of(&field), Path::new("/home/user/project"));
    }

    #[test]
    fn a_field_outside_a_hadron_dir_is_already_in_the_root() {
        let field = PathBuf::from("/tmp/scratch/field.jsonl");
        assert_eq!(repo_root_of(&field), Path::new("/tmp/scratch"));
    }

    #[test]
    fn format_working_dir_formats_with_tilde_and_trailing_slash() {
        let field = PathBuf::from(".hadron/field.jsonl");
        let formatted = format_working_dir(&field);
        assert!(formatted.ends_with('/'));
        assert!(!formatted.contains('\\'), "no mixed slashes: {formatted}");
        if let Ok(home) = std::env::var("HOME") {
            let current = std::env::current_dir().unwrap();
            if current.starts_with(&home) {
                assert!(formatted.starts_with("~/"));
            }
        }
    }

    #[test]
    fn format_repo_root_display_normalizes_wsl_unc_and_windows_paths() {
        let wsl_home_repo = Path::new(r"\\wsl.localhost\Ubuntu\home\user\dev\project");
        assert_eq!(
            format_repo_root_display(wsl_home_repo, Some(r"C:\Users\user")),
            "~/dev/project/"
        );

        let wsl_field = Path::new(r"\\wsl.localhost\Ubuntu\home\user\dev\project\.hadron\field.jsonl");
        assert_eq!(format_working_dir(wsl_field), "~/dev/project/");

        let wsl_opt_repo = Path::new(r"\\wsl$\Ubuntu\opt\workspace\app");
        assert_eq!(
            format_repo_root_display(wsl_opt_repo, Some(r"C:\Users\user")),
            "/opt/workspace/app/"
        );

        let win_home_repo = Path::new(r"C:\Users\user\dev\project");
        assert_eq!(
            format_repo_root_display(win_home_repo, Some(r"C:\Users\user")),
            "~/dev/project/"
        );

        let win_other_repo = Path::new(r"D:\projects\hadron");
        assert_eq!(
            format_repo_root_display(win_other_repo, Some(r"C:\Users\user")),
            "D:/projects/hadron/"
        );
    }

    #[test]
    fn test_parse_repo_slug_from_url_various_formats() {
        assert_eq!(
            parse_repo_slug_from_url("https://github.com/s0lda/hadron.git"),
            Some("s0lda/hadron".to_string())
        );
        assert_eq!(
            parse_repo_slug_from_url("https://github.com/s0lda/hadron"),
            Some("s0lda/hadron".to_string())
        );
        assert_eq!(
            parse_repo_slug_from_url("git@github.com:s0lda/hadron.git"),
            Some("s0lda/hadron".to_string())
        );
        assert_eq!(
            parse_repo_slug_from_url("ssh://git@github.com/s0lda/hadron.git"),
            Some("s0lda/hadron".to_string())
        );
        assert_eq!(
            parse_repo_slug_from_url("https://gitlab.com/group/project.git"),
            Some("group/project".to_string())
        );
        assert_eq!(parse_repo_slug_from_url(""), None);
        assert_eq!(parse_repo_slug_from_url("   "), None);
    }

    #[test]
    fn test_parse_ahead_behind_formatting() {
        assert_eq!(parse_ahead_behind("94\t82\n"), (94, 82));
        assert_eq!(parse_ahead_behind("0 0"), (0, 0));
        assert_eq!(parse_ahead_behind("12 0"), (12, 0));
        assert_eq!(parse_ahead_behind("invalid"), (0, 0));
    }

    #[test]
    fn parse_branches_flags_current_and_merged() {
        let raw = "\
main abc1234
quark/acp-claude-2/01K feed00d
quark/acp-agy/01K dead000";
        let merged: std::collections::HashSet<String> =
            ["main".to_string(), "quark/acp-agy/01K".to_string()].into_iter().collect();
        let branches = parse_branches(raw, "quark/acp-claude-2/01K", &merged);

        assert_eq!(branches.len(), 3);
        assert_eq!(branches[0], BranchInfo {
            name: "main".into(), head: "abc1234".into(), is_current: false, merged: true,
        });
        assert_eq!(branches[1], BranchInfo {
            name: "quark/acp-claude-2/01K".into(), head: "feed00d".into(), is_current: true, merged: false,
        });
        assert_eq!(branches[2], BranchInfo {
            name: "quark/acp-agy/01K".into(), head: "dead000".into(), is_current: false, merged: true,
        });
    }

    #[test]
    fn parse_remote_branches_skips_symrefs_and_flags_merged() {
        let raw = "\
origin c32c1a49 refs/remotes/origin/main
origin/HEAD c32c1a49 refs/remotes/origin/main
origin/main c32c1a49 
origin/feat/remote-view 99aabbcc 
upstream/release 11223344 ";
        let merged: std::collections::HashSet<String> =
            ["origin".to_string(), "origin/main".to_string(), "upstream/release".to_string()]
                .into_iter()
                .collect();
        let remotes = parse_remote_branches(raw, &merged);

        assert_eq!(remotes.len(), 3);
        assert_eq!(remotes[0], BranchInfo {
            name: "origin/main".into(), head: "c32c1a49".into(), is_current: false, merged: true,
        });
        assert_eq!(remotes[1], BranchInfo {
            name: "origin/feat/remote-view".into(), head: "99aabbcc".into(), is_current: false, merged: false,
        });
        assert_eq!(remotes[2], BranchInfo {
            name: "upstream/release".into(), head: "11223344".into(), is_current: false, merged: true,
        });
    }

    #[test]
    fn clear_unmerged_commit_cache_drops_false_and_keeps_true() {
        let cache = MERGED_CACHE.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()));
        let k_merged = (PathBuf::from("/tmp/repo-test"), "aaa1111".to_string(), "main".to_string());
        let k_unmerged = (PathBuf::from("/tmp/repo-test"), "bbb2222".to_string(), "main".to_string());
        {
            let mut guard = cache.lock().unwrap();
            guard.insert(k_merged.clone(), (true, std::time::Instant::now()));
            guard.insert(k_unmerged.clone(), (false, std::time::Instant::now()));
        }
        clear_unmerged_commit_cache();
        let guard = cache.lock().unwrap();
        assert_eq!(guard.get(&k_merged).map(|(m, _)| *m), Some(true));
        assert!(!guard.contains_key(&k_unmerged));
    }

    #[test]
    fn parse_worktrees_splits_blank_line_separated_blocks() {
        let raw = "\
worktree /home/user/project
HEAD f33de6e1234567890
branch refs/heads/main

worktree /home/user/project/.hadron/trees/acp-claude-2
HEAD abcdef0123456789
branch refs/heads/quark/acp-claude-2/01K

worktree /home/user/project/.hadron/trees/detached-scratch
HEAD 0011223344556677
detached
";
        let worktrees = parse_worktrees(raw);
        assert_eq!(worktrees.len(), 3);
        assert_eq!(worktrees[0], WorktreeInfo {
            path: "/home/user/project".into(),
            head: "f33de6e1".into(),
            branch: Some("main".into()),
            colliding_files: Vec::new(),
        });
        assert_eq!(worktrees[1], WorktreeInfo {
            path: "/home/user/project/.hadron/trees/acp-claude-2".into(),
            head: "abcdef01".into(),
            branch: Some("quark/acp-claude-2/01K".into()),
            colliding_files: Vec::new(),
        });
        assert_eq!(worktrees[2], WorktreeInfo {
            path: "/home/user/project/.hadron/trees/detached-scratch".into(),
            head: "00112233".into(),
            branch: None,
            colliding_files: Vec::new(),
        });
    }

    #[test]
    fn parse_worktrees_of_empty_input_is_empty() {
        assert_eq!(parse_worktrees(""), Vec::new());
    }

    #[test]
    fn compute_worktree_collisions_handles_empty_single_and_disjoint() {
        assert!(compute_worktree_collisions(&[]).is_empty());
        assert_eq!(
            compute_worktree_collisions(&[("main".into(), vec!["src/lib.rs".into()])]),
            vec![Vec::new()]
        );
        let disjoint = compute_worktree_collisions(&[
            ("main".into(), vec![]),
            ("quark-a".into(), vec!["src/a.rs".into(), ".hadron/field.jsonl".into()]),
            ("quark-b".into(), vec!["src/b.rs".into(), ".hadron/field.jsonl".into()]),
        ]);
        assert_eq!(disjoint, vec![Vec::new(), Vec::new(), Vec::new()]);
    }

    #[test]
    fn compute_worktree_collisions_detects_two_way_and_three_way_overlaps() {
        let input = vec![
            (
                "main".into(),
                vec!["src/shared.rs".into(), "src/only_main.rs".into()],
            ),
            (
                "acp-agy".into(),
                vec![
                    r"src\shared.rs".into(),
                    "src/pair.rs".into(),
                    "src/pair.rs".into(), // duplicate within same worktree
                ],
            ),
            (
                "cli-agy".into(),
                vec!["./src/shared.rs".into(), "src/pair.rs".into()],
            ),
        ];
        let out = compute_worktree_collisions(&input);
        assert_eq!(out.len(), 3);
        assert_eq!(
            out[0],
            vec![WorktreeFileCollision {
                path: "src/shared.rs".into(),
                peer_worktrees: vec!["acp-agy".into(), "cli-agy".into()],
            }]
        );
        assert_eq!(
            out[1],
            vec![
                WorktreeFileCollision {
                    path: "src/pair.rs".into(),
                    peer_worktrees: vec!["cli-agy".into()],
                },
                WorktreeFileCollision {
                    path: "src/shared.rs".into(),
                    peer_worktrees: vec!["cli-agy".into(), "main".into()],
                },
            ]
        );
        assert_eq!(
            out[2],
            vec![
                WorktreeFileCollision {
                    path: "src/pair.rs".into(),
                    peer_worktrees: vec!["acp-agy".into()],
                },
                WorktreeFileCollision {
                    path: "src/shared.rs".into(),
                    peer_worktrees: vec!["acp-agy".into(), "main".into()],
                },
            ]
        );
    }

    #[test]
    fn worktree_display_label_elides_quark_branch_and_handles_detached() {
        let quark_wt = WorktreeInfo {
            path: "/repo/.hadron/trees/acp-agy".into(),
            head: "12345678".into(),
            branch: Some("quark/acp-agy/01M9BH".into()),
            colliding_files: Vec::new(),
        };
        assert_eq!(worktree_display_label(&quark_wt), "acp-agy");

        let detached_wt = WorktreeInfo {
            path: "/repo/.hadron/trees/scratch".into(),
            head: "12345678".into(),
            branch: None,
            colliding_files: Vec::new(),
        };
        assert_eq!(worktree_display_label(&detached_wt), "scratch");
    }

    /// `/abandon`'s git plumbing, run against a REAL repo — not just parsed
    /// fixtures — because it drives three destructive-adjacent git subcommands
    /// (`checkout --detach`, `tag`, `branch -d`/`-D`) and rule 1 asks for a caller
    /// that actually executes, not just a parser that compiles.
    mod abandon {
        use super::*;
        use std::process::Command;

        fn git_id(dir: &Path, args: &[&str]) -> std::process::Output {
            Command::new("git")
                .current_dir(dir)
                .env("GIT_AUTHOR_NAME", "hadron-test")
                .env("GIT_AUTHOR_EMAIL", "hadron-test@localhost")
                .env("GIT_COMMITTER_NAME", "hadron-test")
                .env("GIT_COMMITTER_EMAIL", "hadron-test@localhost")
                .args(args)
                .output()
                .expect("git must run")
        }

        /// A repo with one commit on `main` and a quark worktree one unmerged
        /// commit ahead of it on `quark/testq/01ABC` — the exact shape `/abandon`
        /// is meant to act on.
        fn repo_with_unmerged_quark_branch() -> (tempfile::TempDir, PathBuf, PathBuf, String) {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path().to_path_buf();
            assert!(git_id(&root, &["init", "-q", "-b", "main"]).status.success());
            std::fs::write(root.join("f.txt"), "x\n").unwrap();
            assert!(git_id(&root, &["add", "."]).status.success());
            assert!(git_id(&root, &["commit", "-q", "-m", "init"]).status.success());

            let branch = "quark/testq/01ABC".to_string();
            let wt = root.join(".hadron").join("trees").join("testq");
            assert!(git_id(&root, &["worktree", "add", "-q", "--detach", wt.to_str().unwrap()])
                .status
                .success());
            assert!(git_id(&wt, &["checkout", "-q", "-b", &branch]).status.success());
            std::fs::write(wt.join("g.txt"), "y\n").unwrap();
            assert!(git_id(&wt, &["add", "."]).status.success());
            assert!(git_id(&wt, &["commit", "-q", "-m", "unmerged work"]).status.success());

            (dir, root, wt, branch)
        }

        #[test]
        fn an_unconfirmed_abandon_tags_and_refuses_to_delete() {
            let (_dir, root, wt, branch) = repo_with_unmerged_quark_branch();
            let msg = abandon_branch(&root, &wt, &branch, false);
            assert!(msg.contains("unmerged commits"), "{msg}");
            assert!(msg.contains("tagged"), "{msg}");

            let tags = run_git(&root, &["tag", "-l", "archive/testq-01ABC"]);
            assert!(tags.contains("archive/testq-01ABC"), "tag not created: {tags:?}");
            let branches = run_git(&root, &["branch", "--list", &branch]);
            assert!(branches.contains("testq"), "branch was deleted without confirm: {branches:?}");
        }

        /// The live incident this guards: `abandon_branch` used to detach the
        /// worktree and never re-attach it when `-d` was refused, so the daemon
        /// permanently refused to dispatch that quark — "all quarks stuck" from a
        /// single unconfirmed `/abandon` on an unmerged branch.
        #[test]
        fn a_refused_delete_reattaches_the_worktree_to_the_branch() {
            let (_dir, root, wt, branch) = repo_with_unmerged_quark_branch();
            let msg = abandon_branch(&root, &wt, &branch, false);
            assert!(
                !msg.contains("could not be re-attached"),
                "reattach itself should not fail here: {msg}"
            );
            assert_eq!(
                hadron_gluon::worktree::current_branch(&wt),
                Some(branch),
                "worktree must end back on the branch it started on, not detached"
            );
        }

        #[test]
        fn a_confirmed_abandon_force_deletes_and_the_tag_survives() {
            let (_dir, root, wt, branch) = repo_with_unmerged_quark_branch();
            let first = abandon_branch(&root, &wt, &branch, false);
            assert!(first.contains("unmerged"), "{first}");

            let second = abandon_branch(&root, &wt, &branch, true);
            assert!(second.contains("force-abandoned"), "{second}");

            let branches = run_git(&root, &["branch", "--list", &branch]);
            assert!(branches.trim().is_empty(), "branch should be gone: {branches:?}");
            let tags = run_git(&root, &["tag", "-l", "archive/testq-01ABC"]);
            assert!(tags.contains("archive/testq-01ABC"), "archive tag must survive -D");
        }

        #[test]
        fn an_already_merged_branch_deletes_on_the_first_call() {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path().to_path_buf();
            assert!(git_id(&root, &["init", "-q", "-b", "main"]).status.success());
            std::fs::write(root.join("f.txt"), "x\n").unwrap();
            assert!(git_id(&root, &["add", "."]).status.success());
            assert!(git_id(&root, &["commit", "-q", "-m", "init"]).status.success());

            let branch = "quark/testq/01MERGED".to_string();
            let wt = root.join(".hadron").join("trees").join("testq");
            assert!(git_id(&root, &["worktree", "add", "-q", "--detach", wt.to_str().unwrap()])
                .status
                .success());
            // Branch cut but never advanced past `main` — trivially "merged".
            assert!(git_id(&wt, &["checkout", "-q", "-b", &branch]).status.success());

            let msg = abandon_branch(&root, &wt, &branch, false);
            assert!(msg.contains("already merged"), "{msg}");
            let branches = run_git(&root, &["branch", "--list", &branch]);
            assert!(branches.trim().is_empty(), "a merged branch should go on the first call: {branches:?}");
        }

        #[test]
        fn resolution_survives_the_worktree_going_detached_between_calls() {
            let (_dir, root, wt, branch) = repo_with_unmerged_quark_branch();
            assert_eq!(quark_branch_to_abandon(&root, &wt, "testq"), Ok(branch.clone()));

            // Simulate the unconfirmed call's detach step directly, without going
            // through `abandon_branch`, to isolate the resolution fallback.
            assert!(git_id(&wt, &["checkout", "--detach", "-q"]).status.success());
            assert_eq!(
                quark_branch_to_abandon(&root, &wt, "testq"),
                Ok(branch),
                "must fall back to the surviving quark/testq/* ref once detached"
            );
        }
    }

    #[test]
    fn parse_rail_lanes_extracts_segments_and_nodes() {
        let (lanes, node_col) = parse_rail_lanes("* | |");
        assert_eq!(node_col, Some(0));
        assert_eq!(lanes, vec![LaneSeg { from_col: 0, to_col: 0 }, LaneSeg { from_col: 1, to_col: 1 }, LaneSeg { from_col: 2, to_col: 2 }]);

        let (lanes_conn, node_col_conn) = parse_rail_lanes("|/");
        assert_eq!(node_col_conn, None);
        assert_eq!(lanes_conn, vec![LaneSeg { from_col: 0, to_col: 0 }, LaneSeg { from_col: 1, to_col: 0 }]);
    }

    #[test]
    fn parse_graph_reads_commit_and_connector_rows() {
        let raw = "\
* 3aee5bb|3aee5bb1234567890abcdef1234567890abcdef|p1|Alice|2 hours ago|HEAD -> main, origin/main|fix the gate
| * abc1234|abc1234567890abcdef1234567890abcdef1234|p2|Alice|1 hour ago|quark/acp-claude/01K|wip on branch
|/
* def5678|def5678567890abcdef1234567890abcdef1234|p3|Bob|3 hours ago||earlier commit";
        let rows = parse_graph(raw);
        assert_eq!(rows.len(), 4);

        assert_eq!(rows[0], GraphRow {
            rail: "*".into(),
            hash: Some("3aee5bb".into()),
            full_hash: Some("3aee5bb1234567890abcdef1234567890abcdef".into()),
            parents: vec!["p1".into()],
            author: Some("Alice".into()),
            relative_date: Some("2 hours ago".into()),
            decorations: vec![
                RefDecoration { name: "main".into(), kind: RefKind::Head },
                RefDecoration { name: "origin/main".into(), kind: RefKind::RemoteBranch },
            ],
            subject: "fix the gate".into(),
            lanes: vec![LaneSeg { from_col: 0, to_col: 0 }],
            node_col: Some(0),
        });
        // Commit in a non-first lane: rail keeps the leading connectors up to the `*`.
        assert_eq!(rows[1], GraphRow {
            rail: "| *".into(),
            hash: Some("abc1234".into()),
            full_hash: Some("abc1234567890abcdef1234567890abcdef1234".into()),
            parents: vec!["p2".into()],
            author: Some("Alice".into()),
            relative_date: Some("1 hour ago".into()),
            decorations: vec![RefDecoration { name: "quark/acp-claude/01K".into(), kind: RefKind::LocalBranch }],
            subject: "wip on branch".into(),
            lanes: vec![LaneSeg { from_col: 0, to_col: 0 }, LaneSeg { from_col: 1, to_col: 1 }],
            node_col: Some(1),
        });
        // Pure connector row — rail only, no commit.
        assert_eq!(rows[2], GraphRow {
            rail: "|/".into(),
            lanes: vec![LaneSeg { from_col: 0, to_col: 0 }, LaneSeg { from_col: 1, to_col: 0 }],
            node_col: None,
            ..Default::default()
        });
        assert_eq!(rows[3].hash.as_deref(), Some("def5678"));
        assert!(rows[3].decorations.is_empty());
        assert_eq!(rows[3].subject, "earlier commit");
        assert_eq!(rows[3].node_col, Some(0));
    }

    #[test]
    fn parse_graph_keeps_the_lanes_that_continue_past_the_commit() {
        // `* | |` — cutting the rail at the `*` would read the next `|` as the sha.
        let rows = parse_graph("* | | 1234abc|1234abc1234567890abcdef1234567890abcdef|p1 p2|Alice|1 hour ago||a merge point");
        assert_eq!(rows[0], GraphRow {
            rail: "* | |".into(),
            hash: Some("1234abc".into()),
            full_hash: Some("1234abc1234567890abcdef1234567890abcdef".into()),
            parents: vec!["p1".into(), "p2".into()],
            author: Some("Alice".into()),
            relative_date: Some("1 hour ago".into()),
            decorations: vec![],
            subject: "a merge point".into(),
            lanes: vec![LaneSeg { from_col: 0, to_col: 0 }, LaneSeg { from_col: 1, to_col: 1 }, LaneSeg { from_col: 2, to_col: 2 }],
            node_col: Some(0),
        });
    }

    #[test]
    fn parse_graph_rich_metadata() {
        let raw = "\
* 3aee5bb|3aee5bb1234567890abcdef1234567890abcdef|abc1234 def5678|Jane Doe|2 hours ago|HEAD -> main, tag: v1.0.0, origin/main, quark/cli-agy/01KY8CCE|feat: rich graph
| * c1d2e3f|c1d2e3f4567890abcdef1234567890abcdef12|parent1|John Smith|3 days ago||fix: bug (Task 3)
|/";
        let rows = parse_graph(raw);
        assert_eq!(rows.len(), 3);

        let r0 = &rows[0];
        assert_eq!(r0.rail, "*");
        assert_eq!(r0.hash.as_deref(), Some("3aee5bb"));
        assert_eq!(
            r0.full_hash.as_deref(),
            Some("3aee5bb1234567890abcdef1234567890abcdef")
        );
        assert_eq!(r0.parents, vec!["abc1234", "def5678"]);
        assert_eq!(r0.author.as_deref(), Some("Jane Doe"));
        assert_eq!(r0.relative_date.as_deref(), Some("2 hours ago"));
        assert_eq!(r0.subject, "feat: rich graph");
        assert_eq!(
            r0.decorations,
            vec![
                RefDecoration {
                    name: "main".into(),
                    kind: RefKind::Head,
                },
                RefDecoration {
                    name: "v1.0.0".into(),
                    kind: RefKind::Tag,
                },
                RefDecoration {
                    name: "origin/main".into(),
                    kind: RefKind::RemoteBranch,
                },
                RefDecoration {
                    name: "quark/cli-agy/01KY8CCE".into(),
                    kind: RefKind::LocalBranch,
                },
            ]
        );

        let r1 = &rows[1];
        assert_eq!(r1.rail, "| *");
        assert_eq!(r1.hash.as_deref(), Some("c1d2e3f"));
        assert_eq!(
            r1.full_hash.as_deref(),
            Some("c1d2e3f4567890abcdef1234567890abcdef12")
        );
        assert_eq!(r1.parents, vec!["parent1"]);
        assert_eq!(r1.author.as_deref(), Some("John Smith"));
        assert_eq!(r1.relative_date.as_deref(), Some("3 days ago"));
        assert_eq!(r1.subject, "fix: bug (Task 3)");
        assert!(r1.decorations.is_empty());

        let r2 = &rows[2];
        assert_eq!(r2.rail, "|/");
        assert!(r2.hash.is_none());
        assert!(r2.full_hash.is_none());
        assert!(r2.parents.is_empty());
        assert!(r2.author.is_none());
        assert!(r2.relative_date.is_none());
        assert_eq!(r2.subject, "");
        assert!(r2.decorations.is_empty());
    }

    #[test]
    fn test_parse_diff() {
        let raw = "\
diff --git a/crates/ui/src/table/table.rs b/crates/ui/src/table/table.rs
index a1b2c3d..e4f5g6h 100644
--- a/crates/ui/src/table/table.rs
+++ b/crates/ui/src/table/table.rs
@@ -10,3 +10,4 @@
 fn foo() {
-    println!(\"old\");
+    println!(\"new\");
+    println!(\"added\");
 }";
        let files = parse_diff(raw);
        assert_eq!(files.len(), 1);
        let file = &files[0];
        assert_eq!(file.path, "crates/ui/src/table/table.rs");
        assert_eq!(file.added, 2);
        assert_eq!(file.removed, 1);
        assert_eq!(file.hunks.len(), 1);

        let hunk = &file.hunks[0];
        assert_eq!(hunk.header, "@@ -10,3 +10,4 @@");
        assert_eq!(hunk.lines.len(), 5);
        assert_eq!(hunk.lines[0], DiffLine::Context("fn foo() {".to_string()));
        assert_eq!(
            hunk.lines[1],
            DiffLine::Removed("    println!(\"old\");".to_string())
        );
        assert_eq!(
            hunk.lines[2],
            DiffLine::Added("    println!(\"new\");".to_string())
        );
        assert_eq!(
            hunk.lines[3],
            DiffLine::Added("    println!(\"added\");".to_string())
        );
    }

    #[test]
    fn commit_diff_parses_patch() {
        let raw_patch = "\
commit 3aee5bb1234567890abcdef1234567890abcdef
Author: Alice <alice@orch.dev>
Date:   Thu Jul 23 22:00:00 2026 -0400

    feat: example commit

diff --git a/src/lib.rs b/src/lib.rs
index a1b2c3d..e4f5g6h 100644
--- a/src/lib.rs
+++ b/src/lib.rs
@@ -1,2 +1,3 @@
 context
-old
+new
";
        let parsed = parse_diff(raw_patch);
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].path, "src/lib.rs");

        let diffs = commit_diff(Path::new("."), "HEAD");
        assert!(diffs.is_some());
    }

    #[test]
    fn test_revert_and_unabandon() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let run_git_cmd = |args: &[&str]| {
            std::process::Command::new("git")
                .current_dir(root)
                .env("GIT_AUTHOR_NAME", "Test")
                .env("GIT_AUTHOR_EMAIL", "test@example.com")
                .env("GIT_COMMITTER_NAME", "Test")
                .env("GIT_COMMITTER_EMAIL", "test@example.com")
                .args(args)
                .output()
                .unwrap()
        };
        assert!(run_git_cmd(&["init", "-q", "-b", "main"]).status.success());
        assert!(run_git_cmd(&["config", "user.name", "Test"]).status.success());
        assert!(run_git_cmd(&["config", "user.email", "test@example.com"]).status.success());
        std::fs::write(root.join("file1.txt"), "1\n").unwrap();
        assert!(run_git_cmd(&["add", "."]).status.success());
        assert!(run_git_cmd(&["commit", "-q", "-m", "init"]).status.success());
        std::fs::write(root.join("file2.txt"), "2\n").unwrap();
        assert!(run_git_cmd(&["add", "."]).status.success());
        assert!(run_git_cmd(&["commit", "-q", "-m", "second"]).status.success());

        let res_revert = revert_last_landed_commit(root);
        assert!(res_revert.contains("Successfully created revert commit"), "res_revert: {res_revert}");

        let res_unabandon = unabandon_branch(root, "nonexistent-slug");
        assert!(res_unabandon.contains("No archive tag found"));
    }

    #[test]
    fn test_commit_message() {
        let msg = commit_message(Path::new("."), "HEAD");
        assert!(msg.is_some());
        assert!(!msg.unwrap().is_empty());
    }

    #[test]
    fn test_is_git_repo_and_init_repository() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();

        // Non-git directory initially
        assert!(!is_git_repo(root));
        assert!(!has_commits(root));

        // Initialize repository
        let res = init_repository(root).unwrap();
        assert!(res.contains("Initialized Git repository"), "res: {res}");
        assert!(is_git_repo(root));
        assert!(has_commits(root));

        // .gitignore created and contains .hadron/trees/
        let gitignore = std::fs::read_to_string(root.join(".gitignore")).unwrap();
        assert!(gitignore.contains(".hadron/trees/"));
        assert!(gitignore.contains(".hadron/gluon.lock"));

        // Idempotent re-initialization
        let res2 = init_repository(root).unwrap();
        assert!(res2.contains("already initialized"), "res2: {res2}");
    }

    #[test]
    fn test_parse_github_actions_and_security_alerts_json() {
        let actions_json = br#"[
            {
                "databaseId": 24942254835,
                "displayTitle": "fix(chamber): demo models",
                "workflowName": "CodeQL",
                "headBranch": "main",
                "status": "completed",
                "conclusion": "success",
                "event": "push",
                "url": "https://github.com/s0lda/hadron/actions/runs/24942254835",
                "createdAt": "2026-10-26T16:40:00Z"
            },
            {
                "databaseId": 24942254900,
                "displayTitle": "chore(release): v0.33.14",
                "workflowName": "Release",
                "headBranch": "main",
                "status": "completed",
                "conclusion": "failure",
                "event": "push",
                "url": "https://github.com/s0lda/hadron/actions/runs/24942254900",
                "createdAt": "2026-10-26T16:45:00Z"
            }
        ]"#;
        let runs = parse_github_actions_json(actions_json).unwrap();
        assert_eq!(runs.len(), 2);
        assert!(!runs[0].is_failed());
        assert!(runs[1].is_failed());
        assert_eq!(runs[1].workflow_name, "Release");
        assert_eq!(runs[1].created_at, "2026-10-26");

        let codeql_json = br#"[
            {
                "number": 1,
                "state": "open",
                "html_url": "https://github.com/s0lda/hadron/security/code-scanning/1",
                "created_at": "2026-04-21T20:43:39Z",
                "rule": {
                    "id": "rust/cleartext-logging",
                    "description": "Cleartext logging of sensitive information",
                    "security_severity_level": "high"
                },
                "tool": { "name": "CodeQL" },
                "most_recent_instance": {
                    "location": {
                        "path": "crates/hadron-gluon/examples/acp_probe.rs",
                        "start_line": 69
                    },
                    "message": { "text": "This operation writes session_id to a log file." }
                }
            }
        ]"#;
        let cs_alerts = parse_code_scanning_alerts_json(codeql_json).unwrap();
        assert_eq!(cs_alerts.len(), 1);
        assert_eq!(cs_alerts[0].source, "CodeQL");
        assert_eq!(cs_alerts[0].rule_id, "rust/cleartext-logging");
        assert_eq!(cs_alerts[0].severity, "high");
        assert_eq!(
            cs_alerts[0].location.as_deref(),
            Some("crates/hadron-gluon/examples/acp_probe.rs:69")
        );

        let dependabot_json = br#"[
            {
                "number": 2,
                "state": "open",
                "html_url": "https://github.com/s0lda/hadron/security/dependabot/2",
                "created_at": "2026-10-25T10:00:00Z",
                "dependency": {
                    "package": { "name": "rustls-webpki" },
                    "manifest_path": "Cargo.lock"
                },
                "security_advisory": {
                    "cve_id": "CVE-2026-39863",
                    "summary": "URI name constraint validation bypass",
                    "severity": "medium"
                }
            }
        ]"#;
        let dep_alerts = parse_dependabot_alerts_json(dependabot_json).unwrap();
        assert_eq!(dep_alerts.len(), 1);
        assert_eq!(dep_alerts[0].source, "Dependabot");
        assert_eq!(dep_alerts[0].rule_id, "CVE-2026-39863");
        assert_eq!(dep_alerts[0].location.as_deref(), Some("Cargo.lock"));
    }

    #[test]
    fn test_format_security_alerts_remediation_message() {
        let alert1 = GitHubSecurityAlertInfo {
            number: 1,
            source: "CodeQL".to_string(),
            rule_id: "rust/cleartext-logging".to_string(),
            severity: "high".to_string(),
            summary: "Cleartext logging of sensitive information".to_string(),
            location: Some("crates/hadron-gluon/examples/acp_probe.rs:69".to_string()),
            state: "open".to_string(),
            url: "https://github.com/s0lda/hadron/security/code-scanning/1".to_string(),
            created_at: "2026-04-21T20:43:39Z".to_string(),
        };

        let alert2 = GitHubSecurityAlertInfo {
            number: 2,
            source: "Dependabot".to_string(),
            rule_id: "CVE-2026-39863".to_string(),
            severity: "medium".to_string(),
            summary: "URI name constraint validation bypass".to_string(),
            location: Some("Cargo.lock".to_string()),
            state: "open".to_string(),
            url: "https://github.com/s0lda/hadron/security/dependabot/2".to_string(),
            created_at: "2026-10-25T10:00:00Z".to_string(),
        };

        let alert_no_loc = GitHubSecurityAlertInfo {
            number: 3,
            source: "Dependabot".to_string(),
            rule_id: "GHSA-1234".to_string(),
            severity: "critical".to_string(),
            summary: "Remote code execution".to_string(),
            location: None,
            state: "open".to_string(),
            url: "https://github.com/s0lda/hadron/security/dependabot/3".to_string(),
            created_at: "2026-10-26T10:00:00Z".to_string(),
        };

        // Empty alerts fallback
        assert_eq!(
            format_security_alerts_remediation_message(&[]),
            "@orchestrator Check and remediate open security alerts."
        );

        // Single alert formatting with location
        assert_eq!(
            format_security_alerts_remediation_message(&[alert1.clone()]),
            "@orchestrator Remediate CodeQL security alert #1 (`rust/cleartext-logging`: Cleartext logging of sensitive information) at `crates/hadron-gluon/examples/acp_probe.rs:69` (https://github.com/s0lda/hadron/security/code-scanning/1). Once the fix is implemented and verified, close the alert on GitHub via `gh api --method PATCH repos/{owner}/{repo}/code-scanning/alerts/1 -f state=dismissed -f dismissed_reason=\"won't fix\" -f dismissed_comment=\"Remediated in repository\"`."
        );

        // Single alert formatting without location (defaults to "repository")
        assert_eq!(
            format_security_alerts_remediation_message(&[alert_no_loc.clone()]),
            "@orchestrator Remediate Dependabot security alert #3 (`GHSA-1234`: Remote code execution) at `repository` (https://github.com/s0lda/hadron/security/dependabot/3). Once the fix is implemented and verified, close the alert on GitHub via `gh api --method PATCH repos/{owner}/{repo}/dependabot/alerts/3 -f state=dismissed -f dismissed_reason=fix_started -f dismissed_comment=\"Remediated in repository\"`."
        );

        // Multiple alerts formatting packed into a single message
        let packed = format_security_alerts_remediation_message(&[alert1, alert2, alert_no_loc]);
        assert_eq!(
            packed,
            "@orchestrator Remediate the following 3 security alerts and close each on GitHub once fixed:\n\
            - CodeQL security alert #1 (`rust/cleartext-logging`: Cleartext logging of sensitive information) at `crates/hadron-gluon/examples/acp_probe.rs:69` (https://github.com/s0lda/hadron/security/code-scanning/1) — close once fixed via `gh api --method PATCH repos/{owner}/{repo}/code-scanning/alerts/1 -f state=dismissed -f dismissed_reason=\"won't fix\" -f dismissed_comment=\"Remediated in repository\"`\n\
            - Dependabot security alert #2 (`CVE-2026-39863`: URI name constraint validation bypass) at `Cargo.lock` (https://github.com/s0lda/hadron/security/dependabot/2) — close once fixed via `gh api --method PATCH repos/{owner}/{repo}/dependabot/alerts/2 -f state=dismissed -f dismissed_reason=fix_started -f dismissed_comment=\"Remediated in repository\"`\n\
            - Dependabot security alert #3 (`GHSA-1234`: Remote code execution) at `repository` (https://github.com/s0lda/hadron/security/dependabot/3) — close once fixed via `gh api --method PATCH repos/{owner}/{repo}/dependabot/alerts/3 -f state=dismissed -f dismissed_reason=fix_started -f dismissed_comment=\"Remediated in repository\"`"
        );
    }

    #[test]
    fn test_parse_dependabot_alerts_reconciles_local_cargo_lock() {
        let rustls_alerts_json = br#"[
            {
                "number": 5,
                "state": "open",
                "html_url": "https://github.com/s0lda/hadron/security/dependabot/5",
                "created_at": "2026-10-27T20:12:47Z",
                "dependency": {
                    "package": { "ecosystem": "rust", "name": "rustls" },
                    "manifest_path": "Cargo.lock",
                    "version_requirement": "= 0.23.45"
                },
                "security_advisory": {
                    "ghsa_id": "GHSA-vp88-798v-h67f",
                    "summary": "rustls: ECH rejection can expose buffered application data to authenticated outer server before `ech_required` alert",
                    "severity": "low"
                },
                "security_vulnerability": {
                    "vulnerable_version_range": ">= 0.23.44, < 0.23.46",
                    "first_patched_version": { "identifier": "0.23.46" }
                }
            },
            {
                "number": 4,
                "state": "open",
                "html_url": "https://github.com/s0lda/hadron/security/dependabot/4",
                "created_at": "2026-10-27T20:12:46Z",
                "dependency": {
                    "package": { "ecosystem": "rust", "name": "rustls" },
                    "manifest_path": "Cargo.lock",
                    "version_requirement": "= 0.23.45"
                },
                "security_advisory": {
                    "ghsa_id": "GHSA-w44r-93j7-qv28",
                    "summary": "rustls: An unauthenticated ServerHello poisons the per-name key-exchange record, so later ClientHellos carry only a classical X25519 share",
                    "severity": "low"
                },
                "security_vulnerability": {
                    "vulnerable_version_range": "< 0.23.46",
                    "first_patched_version": { "identifier": "0.23.46" }
                }
            },
            {
                "number": 3,
                "state": "open",
                "html_url": "https://github.com/s0lda/hadron/security/dependabot/3",
                "created_at": "2026-10-27T20:12:46Z",
                "dependency": {
                    "package": { "ecosystem": "rust", "name": "rustls" },
                    "manifest_path": "Cargo.lock",
                    "version_requirement": "= 0.23.45"
                },
                "security_advisory": {
                    "ghsa_id": "GHSA-c8m5-c952-6cm4",
                    "summary": "Rustls: Session Debug formatting exposes TLS master secrets and resumption PSKs",
                    "severity": "medium"
                },
                "security_vulnerability": {
                    "vulnerable_version_range": "< 0.23.46",
                    "first_patched_version": { "identifier": "0.23.46" }
                }
            },
            {
                "number": 2,
                "state": "open",
                "html_url": "https://github.com/s0lda/hadron/security/dependabot/2",
                "created_at": "2026-10-27T20:12:46Z",
                "dependency": {
                    "package": { "ecosystem": "rust", "name": "rustls" },
                    "manifest_path": "Cargo.lock",
                    "version_requirement": "= 0.23.45"
                },
                "security_advisory": {
                    "ghsa_id": "GHSA-h2v8-394m-p7vv",
                    "summary": "Rustls: Brotli certificate decompression can allocate an attacker-controlled amount of memory up to 1 GiB before authentication.",
                    "severity": "low"
                },
                "security_vulnerability": {
                    "vulnerable_version_range": "< 0.23.46",
                    "first_patched_version": { "identifier": "0.23.46" }
                }
            }
        ]"#;

        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(
            tmp.path().join("Cargo.lock"),
            "version = 4\n\n[[package]]\nname = \"rustls\"\nversion = \"0.23.45\"\n",
        )
        .unwrap();
        let unpatched =
            parse_dependabot_alerts_json_for_repo(rustls_alerts_json, Some(tmp.path())).unwrap();
        assert_eq!(unpatched.len(), 4);

        std::fs::write(
            tmp.path().join("Cargo.lock"),
            "version = 4\n\n[[package]]\nname = \"rustls\"\nversion = \"0.23.46\"\n",
        )
        .unwrap();
        let patched =
            parse_dependabot_alerts_json_for_repo(rustls_alerts_json, Some(tmp.path())).unwrap();
        assert!(patched.is_empty());
        assert_eq!(
            remediated_dependabot_alert_numbers(rustls_alerts_json, tmp.path()),
            vec![5, 4, 3, 2]
        );

        // Verify against the actual workspace Cargo.lock
        let workspace_root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .and_then(|p| p.parent())
            .unwrap();
        let workspace_alerts =
            parse_dependabot_alerts_json_for_repo(rustls_alerts_json, Some(workspace_root))
                .unwrap();
        assert!(
            workspace_alerts.is_empty(),
            "workspace Cargo.lock must remediate all 4 rustls Dependabot alerts (#2, #3, #4, #5)"
        );

        // Reject path traversal in manifest_path
        assert!(!is_cargo_lock_alert_remediated(
            tmp.path(),
            "../Cargo.lock",
            "rustls",
            Some("= 0.23.45"),
            Some("0.23.46"),
        ));
    }

    #[test]
    fn branch_diff_includes_uncommitted_and_untracked_worktree_changes() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path();
        run_git(repo, &["init", "-b", "main"]);
        run_git(repo, &["config", "user.name", "Test"]);
        run_git(repo, &["config", "user.email", "test@example.com"]);
        std::fs::write(repo.join("tracked.txt"), "line1\n").unwrap();
        run_git(repo, &["add", "tracked.txt"]);
        run_git(repo, &["commit", "-m", "init"]);

        let wt_dir = repo.join(".hadron").join("trees").join("worker");
        std::fs::create_dir_all(wt_dir.parent().unwrap()).unwrap();
        let branch = "quark/worker/01TEST";
        run_git(
            repo,
            &[
                "worktree",
                "add",
                "-b",
                branch,
                &wt_dir.to_string_lossy(),
                "main",
            ],
        );

        // Make uncommitted edit + untracked file in the worktree (no commit yet)
        std::fs::write(wt_dir.join("tracked.txt"), "line1\nline2\n").unwrap();
        std::fs::write(wt_dir.join("new_file.rs"), "pub fn work() {}\n").unwrap();

        let diffs = branch_diff(repo, "main", branch).expect("branch_diff should succeed");
        let paths: Vec<&str> = diffs.iter().map(|d| d.path.as_str()).collect();
        assert!(
            paths.contains(&"tracked.txt"),
            "uncommitted tracked file edit in worktree must appear in branch_diff: {paths:?}"
        );
        assert!(
            paths.contains(&"new_file.rs"),
            "untracked file in worktree must appear in branch_diff: {paths:?}"
        );
    }

    #[test]
    fn test_parse_github_issue_detail_and_prompt() {
        let json = br#"{
            "number": 42,
            "title": "Stream merge gate logs live",
            "body": "Users cannot see cargo test progress until 15m timeout.",
            "url": "https://github.com/s0lda/hadron/issues/42",
            "labels": [{"name": "enhancement"}, {"name": "ui"}]
        }"#;
        let detail = parse_github_issue_detail_json(json).expect("issue json parses");
        assert_eq!(detail.number, 42);
        assert_eq!(detail.labels, vec!["enhancement", "ui"]);

        let prompt = format_issue_dispatch_prompt(&detail);
        assert!(prompt.starts_with("@orchestrator Implement GitHub issue #42: Stream merge gate logs live"));
        assert!(prompt.contains("Labels: enhancement, ui"));
        assert!(prompt.contains("Users cannot see cargo test progress"));
        assert!(prompt.contains("https://github.com/s0lda/hadron/issues/42"));
    }

    #[test]
    fn test_parse_github_pr_review_context_and_prompt() {
        let json = br#"{
            "number": 99,
            "title": "feat(gate): live output stream",
            "body": "Adds RPC gate streaming.",
            "url": "https://github.com/s0lda/hadron/pull/99",
            "headRefName": "feat/gate-stream",
            "reviews": [
                {"author": {"login": "reviewer1"}, "state": "CHANGES_REQUESTED", "body": "Handle stderr throttling"},
                {"author": {"login": "bot"}, "state": "COMMENTED", "body": ""}
            ],
            "comments": [
                {"author": {"login": "alice"}, "body": "Check windows build"}
            ],
            "statusCheckRollup": [
                {"name": "rust-tests", "conclusion": "FAILURE", "detailsUrl": "https://github.com/s0lda/hadron/runs/1"},
                {"name": "fmt", "conclusion": "SUCCESS"}
            ]
        }"#;
        let ctx = parse_github_pr_review_context_json(json).expect("pr json parses");
        assert_eq!(ctx.number, 99);
        assert_eq!(ctx.head_ref, "feat/gate-stream");
        assert_eq!(ctx.failing_checks.len(), 1);
        assert!(ctx.failing_checks[0].contains("rust-tests (FAILURE)"));
        assert_eq!(ctx.review_comments.len(), 2);

        let prompt = format_pr_review_dispatch_prompt(&ctx);
        assert!(prompt.starts_with("@orchestrator Fix review feedback and failing checks for PR #99 on branch `feat/gate-stream`: feat(gate): live output stream"));
        assert!(prompt.contains("Failing checks:"));
        assert!(prompt.contains("Review comments:"));
        assert!(prompt.contains("@reviewer1 (CHANGES_REQUESTED): Handle stderr throttling"));
        assert!(prompt.contains("@alice: Check windows build"));
    }

    #[test]
    fn branch_diff_and_worktree_diff_reject_unsafe_git_refs() {
        let dir = tempfile::tempdir().unwrap();
        let marker = dir.path().join("pwned.txt");
        let unsafe_ref = format!("--output={}", marker.display());
        assert!(branch_diff(dir.path(), &unsafe_ref, "main").is_none());
        assert!(branch_diff(dir.path(), "main", &unsafe_ref).is_none());
        assert!(worktree_diff(dir.path(), &dir.path().to_string_lossy(), &unsafe_ref).is_none());
        assert!(commits_ahead(dir.path(), &unsafe_ref).is_none());
        assert!(commit_diff(dir.path(), &unsafe_ref).is_none());
        assert!(commit_message(dir.path(), &unsafe_ref).is_none());
        assert!(show_file_at_ref(dir.path(), &unsafe_ref, "Cargo.toml").is_none());
        assert!(!is_commit_merged(dir.path(), "abcdef0", &unsafe_ref));
        assert!(!marker.exists(), "unsafe git ref must never invoke git");
    }

    #[test]
    fn parse_prune_args_handles_valid_and_invalid_modes() {
        assert_eq!(parse_prune_args(""), Ok(PruneMode::Preview));
        assert_eq!(parse_prune_args("  confirm "), Ok(PruneMode::ConfirmMergedOnly));
        assert_eq!(
            parse_prune_args("confirm --patch-equivalent"),
            Ok(PruneMode::ConfirmPatchEquivalent)
        );
        assert_eq!(
            parse_prune_args("--patch-equivalent CONFIRM"),
            Ok(PruneMode::ConfirmPatchEquivalent)
        );
        assert!(parse_prune_args("--force").is_err());
    }

    #[test]
    fn prune_classifies_merged_patch_equivalent_active_and_unmerged_branches() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let git = |args: &[&str]| {
            hadron_lattice::wsl::git_command(root)
                .env("GIT_AUTHOR_NAME", "Test")
                .env("GIT_AUTHOR_EMAIL", "test@example.com")
                .env("GIT_COMMITTER_NAME", "Test")
                .env("GIT_COMMITTER_EMAIL", "test@example.com")
                .args(args)
                .output()
                .unwrap()
        };
        assert!(git(&["init", "-q", "-b", "main"]).status.success());
        std::fs::write(root.join("base.txt"), "base\n").unwrap();
        assert!(git(&["add", "."]).status.success());
        assert!(git(&["commit", "-q", "-m", "init"]).status.success());

        // 1. Merged quark branch (same commit as main)
        assert!(git(&["branch", "quark/a/01MERGED000000000000000000"]).status.success());

        // 2. Patch-equivalent quark branch (same patch cherry-picked onto main with different SHA)
        assert!(git(&["checkout", "-q", "-b", "quark/b/01PATCHEQ00000000000000000"]).status.success());
        std::fs::write(root.join("patch.txt"), "same patch\n").unwrap();
        assert!(git(&["add", "."]).status.success());
        assert!(git(&["commit", "-q", "-m", "add patch"]).status.success());
        let patch_sha = String::from_utf8_lossy(&git(&["rev-parse", "HEAD"]).stdout)
            .trim()
            .to_string();

        // 3. Unmerged stale quark branch (unique commit not on main)
        assert!(git(&["checkout", "-q", "main"]).status.success());
        assert!(git(&["checkout", "-q", "-b", "quark/c/01UNMERGED0000000000000000"]).status.success());
        std::fs::write(root.join("unique.txt"), "unique work\n").unwrap();
        assert!(git(&["add", "."]).status.success());
        assert!(git(&["commit", "-q", "-m", "unique"]).status.success());

        // Advance main with a different commit + cherry-pick of patch_sha
        assert!(git(&["checkout", "-q", "main"]).status.success());
        std::fs::write(root.join("main_only.txt"), "main\n").unwrap();
        assert!(git(&["add", "."]).status.success());
        assert!(git(&["commit", "-q", "-m", "main advance"]).status.success());
        assert!(git(&["cherry-pick", "-x", &patch_sha]).status.success());

        // 4. Active branch checked out in a live worktree
        let wt_dir = root.join(".hadron").join("trees").join("live-q");
        std::fs::create_dir_all(wt_dir.parent().unwrap()).unwrap();
        assert!(git(&[
            "worktree",
            "add",
            "-q",
            "-b",
            "quark/live-q/01ACTIVE000000000000000000",
            &wt_dir.to_string_lossy(),
            "main"
        ])
        .status
        .success());

        let preview = prune_worktrees_and_branches(root, PruneMode::Preview);
        assert!(preview.contains("1 merged"), "preview:\n{preview}");
        assert!(preview.contains("1 patch-equivalent"), "preview:\n{preview}");
        assert!(preview.contains("1 unmerged stale"), "preview:\n{preview}");
        assert!(preview.contains("1 active in worktrees"), "preview:\n{preview}");
        assert!(preview.contains("quark/a/01MERGED000000000000000000"), "preview:\n{preview}");
        assert!(preview.contains("quark/b/01PATCHEQ00000000000000000"), "preview:\n{preview}");
        assert!(preview.contains("quark/c/01UNMERGED0000000000000000"), "preview:\n{preview}");

        // Plain confirm deletes ONLY merged (`-d`), sparing patch-equivalent, unmerged, and active
        let confirm_merged = prune_worktrees_and_branches(root, PruneMode::ConfirmMergedOnly);
        assert!(confirm_merged.contains("1/1 branches cleaned"), "confirm:\n{confirm_merged}");
        assert!(confirm_merged.contains("1 patch-equivalent branch(es) remain"), "confirm:\n{confirm_merged}");
        let remaining = list_branches(root, "main");
        let names: Vec<&str> = remaining.iter().map(|b| b.name.as_str()).collect();
        assert!(!names.contains(&"quark/a/01MERGED000000000000000000"));
        assert!(names.contains(&"quark/b/01PATCHEQ00000000000000000"));
        assert!(names.contains(&"quark/c/01UNMERGED0000000000000000"));
        assert!(names.contains(&"quark/live-q/01ACTIVE000000000000000000"));

        // Explicit --patch-equivalent archives & deletes patch-equivalent, still sparing unmerged & active
        let confirm_pe = prune_worktrees_and_branches(root, PruneMode::ConfirmPatchEquivalent);
        assert!(confirm_pe.contains("1/1 branches cleaned"), "pe:\n{confirm_pe}");
        assert!(confirm_pe.contains("git cherry"), "pe:\n{confirm_pe}");
        let remaining2 = list_branches(root, "main");
        let names2: Vec<&str> = remaining2.iter().map(|b| b.name.as_str()).collect();
        assert!(!names2.contains(&"quark/b/01PATCHEQ00000000000000000"));
        assert!(names2.contains(&"quark/c/01UNMERGED0000000000000000"));
        assert!(names2.contains(&"quark/live-q/01ACTIVE000000000000000000"));

        // Archive tag was created before -D
        let tag_check = git(&["rev-parse", "--verify", "-q", "archive/b-01PATCHEQ00000000000000000"]);
        assert!(tag_check.status.success());
    }

    #[test]
    fn unabandon_branch_restores_without_double_quark_prefix_and_rejects_unsafe_ref() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let git = |args: &[&str]| {
            hadron_lattice::wsl::git_command(root)
                .env("GIT_AUTHOR_NAME", "Test")
                .env("GIT_AUTHOR_EMAIL", "test@example.com")
                .env("GIT_COMMITTER_NAME", "Test")
                .env("GIT_COMMITTER_EMAIL", "test@example.com")
                .args(args)
                .output()
                .unwrap()
        };
        assert!(git(&["init", "-q", "-b", "main"]).status.success());
        std::fs::write(root.join("a.txt"), "hello\n").unwrap();
        assert!(git(&["add", "."]).status.success());
        assert!(git(&["commit", "-q", "-m", "init"]).status.success());

        // Tag in worktree::archive_and_prune_branch format: archive/quark-acp-agy-<26-char-ulid>
        assert!(git(&["tag", "archive/quark-acp-agy-01M90XC407H3E3A3ZS2NKKD0SY", "HEAD"]).status.success());
        let restored = unabandon_branch(root, "quark-acp-agy-01M90XC407H3E3A3ZS2NKKD0SY");
        assert!(
            restored.contains("Restored branch `quark/acp-agy/01M90XC407H3E3A3ZS2NKKD0SY`"),
            "must not double-prefix quark/quark-*: {restored}"
        );

        // Tag in vcs::archive_tag_name format: archive/cli-agy-<26-char-ulid>, invoked with full branch name
        assert!(git(&["tag", "archive/cli-agy-01M90XC407H3E3A3ZS2NKKD0SZ", "HEAD"]).status.success());
        let restored2 = unabandon_branch(root, "quark/cli-agy/01M90XC407H3E3A3ZS2NKKD0SZ");
        assert!(
            restored2.contains("Restored branch `quark/cli-agy/01M90XC407H3E3A3ZS2NKKD0SZ`"),
            "must resolve full quark/... branch input: {restored2}"
        );

        // Tag in wip rescue format: archive/quark-<seat>-wip-<26-char-ulid>
        assert!(git(&["tag", "archive/quark-cli-agy-wip-01M90XC407H3E3A3ZS2NKKD0SA", "HEAD"]).status.success());
        let restored3 = unabandon_branch(root, "archive/quark-cli-agy-wip-01M90XC407H3E3A3ZS2NKKD0SA");
        assert!(
            restored3.contains("Restored branch `quark/cli-agy/wip-01M90XC407H3E3A3ZS2NKKD0SA`"),
            "must preserve wip-<ULID> segment: {restored3}"
        );

        // Unsafe ref rejected
        let bad = unabandon_branch(root, "--delete");
        assert!(bad.contains("Refused unsafe git ref"), "bad: {bad}");
        assert!(list_branches(root, "--all").is_empty());
        assert!(list_remote_branches(root, "--all").is_empty());
    }

    #[test]
    fn prune_patch_equivalent_refuses_delete_when_archive_tag_points_to_different_sha() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let git = |args: &[&str]| {
            hadron_lattice::wsl::git_command(root)
                .env("GIT_AUTHOR_NAME", "Test")
                .env("GIT_AUTHOR_EMAIL", "test@example.com")
                .env("GIT_COMMITTER_NAME", "Test")
                .env("GIT_COMMITTER_EMAIL", "test@example.com")
                .args(args)
                .output()
                .unwrap()
        };
        assert!(git(&["init", "-q", "-b", "main"]).status.success());
        std::fs::write(root.join("base.txt"), "base\n").unwrap();
        assert!(git(&["add", "."]).status.success());
        assert!(git(&["commit", "-q", "-m", "base"]).status.success());
        let base_sha = String::from_utf8_lossy(&git(&["rev-parse", "HEAD"]).stdout)
            .trim()
            .to_string();

        // Create patch-equivalent branch whose patch is cherry-picked onto main
        assert!(git(&["checkout", "-q", "-b", "quark/b/01COLLIDE00000000000000000"]).status.success());
        std::fs::write(root.join("pe.txt"), "pe\n").unwrap();
        assert!(git(&["add", "."]).status.success());
        assert!(git(&["commit", "-q", "-m", "pe change"]).status.success());
        let pe_sha = String::from_utf8_lossy(&git(&["rev-parse", "HEAD"]).stdout)
            .trim()
            .to_string();
        assert!(git(&["checkout", "-q", "main"]).status.success());
        // Advance main so cherry-pick creates a distinct commit hash (unmerged in git branch --merged,
        // patch-equivalent in git cherry).
        std::fs::write(root.join("other.txt"), "other\n").unwrap();
        assert!(git(&["add", "."]).status.success());
        assert!(git(&["commit", "-q", "-m", "advance main"]).status.success());
        assert!(git(&["cherry-pick", &pe_sha]).status.success());

        // Pre-create a colliding archive tag pointing to base_sha (NOT pe_sha)
        assert!(git(&["tag", "archive/b-01COLLIDE00000000000000000", &base_sha]).status.success());

        let res = prune_worktrees_and_branches(root, PruneMode::ConfirmPatchEquivalent);
        assert!(
            res.contains("0/1 branches cleaned") && res.contains("different commit"),
            "must refuse -D when archive tag points to a different commit: {res}"
        );
        let remaining = list_branches(root, "main");
        assert!(
            remaining.iter().any(|b| b.name == "quark/b/01COLLIDE00000000000000000"),
            "branch must remain intact when archive tag SHA mismatches"
        );
    }

    #[test]
    fn interpret_bounded_vcs_output_strips_wsl_noise_and_surfaces_timeouts_and_errors() {
        let noisy_ok = hadron_forge::exec::BoundedOutput {
            code: Some(0),
            stdout: b"wsl: Failed to mount D:\\\n[{\"number\":42,\"title\":\"Fix crash\",\"author\":{\"login\":\"alice\"},\"state\":\"OPEN\",\"url\":\"https://example.com/42\",\"createdAt\":\"2026-12-05T10:00:00Z\"}]\n".to_vec(),
            stderr: Vec::new(),
            timed_out: false,
        };
        let cleaned = interpret_bounded_vcs_output(&noisy_ok, "fallback").unwrap();
        let issues = parse_github_issues_json(cleaned.as_bytes()).unwrap();
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].number, 42);
        assert_eq!(issues[0].author, "alice");

        let noisy_prs = hadron_forge::exec::BoundedOutput {
            code: Some(0),
            stdout: b"wsl: Unknown key in /etc/wsl.conf\n[{\"number\":7,\"title\":\"Hardening\",\"author\":{\"login\":\"bob\"},\"state\":\"OPEN\",\"url\":\"https://example.com/7\",\"headRefName\":\"fix/hardening\"}]\n".to_vec(),
            stderr: Vec::new(),
            timed_out: false,
        };
        let cleaned_prs = interpret_bounded_vcs_output(&noisy_prs, "fallback").unwrap();
        let prs = parse_github_prs_json(cleaned_prs.as_bytes()).unwrap();
        assert_eq!(prs.len(), 1);
        assert_eq!(prs[0].head_branch, "fix/hardening");

        let timed_out = hadron_forge::exec::BoundedOutput {
            code: None,
            stdout: Vec::new(),
            stderr: b"gh issue list timed out after 30s and its process group was killed".to_vec(),
            timed_out: true,
        };
        let err = interpret_bounded_vcs_output(&timed_out, "default err").unwrap_err();
        assert!(err.contains("timed out"), "err: {err}");

        let empty_err = hadron_forge::exec::BoundedOutput {
            code: Some(1),
            stdout: Vec::new(),
            stderr: b"wsl: Failed to mount C:\\\n".to_vec(),
            timed_out: false,
        };
        assert_eq!(
            interpret_bounded_vcs_output(&empty_err, "default err").unwrap_err(),
            "default err"
        );
    }

    #[cfg(unix)]
    #[test]
    fn run_vcs_bounded_kills_stalled_subprocess_on_deadline() {
        let mut cmd = std::process::Command::new("sh");
        cmd.args(["-c", "sleep 5"]);
        let err = run_vcs_bounded(
            cmd,
            std::time::Duration::from_millis(50),
            "test sleep",
            "invoke failed",
            "default fail",
        )
        .unwrap_err();
        assert!(err.contains("timed out"), "expected timeout error, got: {err}");
    }

    #[test]
    fn fetch_github_security_alerts_requires_repo_slug_and_errors_without_gh_success() {
        let dir = tempfile::tempdir().unwrap();
        // No git remote -> explicit slug error.
        let no_slug = fetch_github_security_alerts(dir.path(), None).unwrap_err();
        assert!(no_slug.contains("No GitHub repository slug"), "{no_slug}");

        // Explicit fake slug in empty dir -> `gh` fails (unauthenticated / missing / non-repo)
        // and both endpoints fail, so error is surfaced instead of silently returning Ok([]).
        let err = fetch_github_security_alerts(dir.path(), Some("nonexistent-owner/nonexistent-repo"))
            .unwrap_err();
        assert!(!err.is_empty());
    }

    #[test]
    fn fold_security_alert_responses_sets_any_ok_only_after_json_parse_succeeds() {
        let mut closed = Vec::new();
        let err = fold_security_alert_responses(
            Ok("<html>not json</html>".to_string()),
            Err("403 forbidden".to_string()),
            None,
            |num| closed.push(num),
        )
        .unwrap_err();
        assert!(err.contains("403 forbidden"), "got: {err}");
        assert!(closed.is_empty());

        let err_both_malformed = fold_security_alert_responses(
            Ok("bad1".to_string()),
            Ok("bad2".to_string()),
            None,
            |num| closed.push(num),
        )
        .unwrap_err();
        assert!(!err_both_malformed.is_empty());

        let ok_one_parse_one_fail = fold_security_alert_responses(
            Ok("[]".to_string()),
            Err("dependabot disabled".to_string()),
            None,
            |num| closed.push(num),
        )
        .unwrap();
        assert!(ok_one_parse_one_fail.is_empty());
    }

    #[test]
    fn list_worktrees_populates_live_collisions_for_dirty_and_ahead_worktrees() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        std::fs::create_dir_all(&repo).unwrap();

        let git = |cwd: &Path, args: &[&str]| {
            let out = std::process::Command::new("git")
                .current_dir(cwd)
                .env("GIT_AUTHOR_NAME", "Test")
                .env("GIT_AUTHOR_EMAIL", "test@example.com")
                .env("GIT_COMMITTER_NAME", "Test")
                .env("GIT_COMMITTER_EMAIL", "test@example.com")
                .args(args)
                .output()
                .expect("git invocation");
            assert!(
                out.status.success(),
                "git {:?} failed: {}",
                args,
                String::from_utf8_lossy(&out.stderr)
            );
        };

        git(&repo, &["init", "-b", "main"]);
        std::fs::write(repo.join("shared.txt"), "base\n").unwrap();
        std::fs::write(repo.join("only_a.txt"), "a\n").unwrap();
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "-m", "init"]);

        let wt_a = dir.path().join("wt-alpha");
        let wt_b = dir.path().join("wt-beta");
        git(
            &repo,
            &[
                "worktree",
                "add",
                "-b",
                "quark/alpha/01A",
                wt_a.to_str().unwrap(),
            ],
        );
        git(
            &repo,
            &[
                "worktree",
                "add",
                "-b",
                "quark/beta/01B",
                wt_b.to_str().unwrap(),
            ],
        );

        // wt-alpha commits changes ahead of main to shared.txt and only_a.txt
        std::fs::write(wt_a.join("shared.txt"), "alpha\n").unwrap();
        std::fs::write(wt_a.join("only_a.txt"), "alpha-only\n").unwrap();
        git(&wt_a, &["add", "."]);
        git(&wt_a, &["commit", "-m", "alpha edits"]);

        // wt-beta leaves uncommitted edit on shared.txt plus an untracked disjoint file
        std::fs::write(wt_b.join("shared.txt"), "beta\n").unwrap();
        std::fs::write(wt_b.join("beta_new.txt"), "new\n").unwrap();

        let wts = list_worktrees(&repo);
        assert_eq!(wts.len(), 3);

        let main_wt = wts
            .iter()
            .find(|w| w.branch.as_deref() == Some("main"))
            .expect("main worktree");
        let alpha_wt = wts
            .iter()
            .find(|w| w.branch.as_deref() == Some("quark/alpha/01A"))
            .expect("alpha worktree");
        let beta_wt = wts
            .iter()
            .find(|w| w.branch.as_deref() == Some("quark/beta/01B"))
            .expect("beta worktree");

        assert!(main_wt.colliding_files.is_empty());
        assert_eq!(
            alpha_wt.colliding_files,
            vec![WorktreeFileCollision {
                path: "shared.txt".into(),
                peer_worktrees: vec!["beta".into()],
            }]
        );
        assert_eq!(
            beta_wt.colliding_files,
            vec![WorktreeFileCollision {
                path: "shared.txt".into(),
                peer_worktrees: vec!["alpha".into()],
            }]
        );
    }

    #[test]
    fn checkout_branch_switches_local_branch_and_rejects_unsafe_ref() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().to_path_buf();
        let git = |args: &[&str]| {
            let status = std::process::Command::new("git")
                .args(args)
                .current_dir(&repo)
                .status()
                .unwrap();
            assert!(status.success(), "git {args:?} failed");
        };
        git(&["init", "-b", "main"]);
        git(&["config", "user.name", "Test"]);
        git(&["config", "user.email", "test@example.com"]);
        std::fs::write(repo.join("a.txt"), "hello\n").unwrap();
        git(&["add", "."]);
        git(&["commit", "-m", "init"]);
        git(&["branch", "feat/demo"]);

        assert!(checkout_branch(&repo, "--orphan=evil").is_err());
        let msg = checkout_branch(&repo, "feat/demo").expect("checkout feat/demo");
        assert!(msg.contains("feat/demo"));
        let branches = list_branches(&repo, "main");
        assert!(branches.iter().any(|b| b.name == "feat/demo" && b.is_current));
    }
}


