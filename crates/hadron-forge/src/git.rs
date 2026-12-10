//! Pure logic for the `git` tool family: uncommitted diff and file history.
//!
//! Both go through `exec`, which already runs every argument through
//! `arg_is_jailed` — a path argument here is jailed by the same guard `exec`
//! itself relies on, not a second copy of it.

use std::path::Path;
use std::time::Duration;

use crate::exec::{exec, Program, EXEC_DEADLINE};
use crate::file::{ForgeError, Root};

/// One commit touching a path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitEntry {
    pub hash: String,
    pub author: String,
    pub date: String,
    pub subject: String,
}

// Record/field separators unlikely to appear in a commit subject, so a log
// entry can be split back apart without ambiguity.
const FIELD_SEP: &str = "\x1f";
const RECORD_SEP: &str = "\x1e";

/// The diff of uncommitted changes, optionally scoped to one path.
pub fn git_diff(root: &Root, path: Option<&str>) -> Result<String, ForgeError> {
    let mut args = vec!["diff".to_string()];
    if let Some(p) = path {
        args.push("--".to_string());
        args.push(p.to_string());
    }
    let out = exec(root, Program::Git, &args, EXEC_DEADLINE)?;
    Ok(out.stdout)
}

fn parse_log(raw: &str) -> Vec<CommitEntry> {
    raw.split(RECORD_SEP)
        .map(str::trim)
        .filter(|record| !record.is_empty())
        .filter_map(|record| {
            let mut fields = record.splitn(4, FIELD_SEP);
            Some(CommitEntry {
                hash: fields.next()?.to_string(),
                author: fields.next()?.to_string(),
                date: fields.next()?.to_string(),
                subject: fields.next()?.to_string(),
            })
        })
        .collect()
}

/// Recent commits touching `path` (or the whole tree when absent), newest first.
pub fn git_log(
    root: &Root,
    path: Option<&str>,
    limit: Option<usize>,
) -> Result<Vec<CommitEntry>, ForgeError> {
    let n = limit.unwrap_or(20).clamp(1, 200);
    let mut args = vec![
        "log".to_string(),
        format!("-n{n}"),
        "--date=short".to_string(),
        format!("--format=%H{FIELD_SEP}%an{FIELD_SEP}%ad{FIELD_SEP}%s{RECORD_SEP}"),
    ];
    if let Some(p) = path {
        args.push("--".to_string());
        args.push(p.to_string());
    }
    let out = exec(root, Program::Git, &args, EXEC_DEADLINE)?;
    Ok(parse_log(&out.stdout))
}

/// Which git diff a static diff audit inspects — the one definition shared by the
/// merge gate, `hadron audit-diff`, and the `hadron_forge_audit_diff` MCP tool.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiffScope {
    /// Committed branch diff `git diff <base>...HEAD --`.
    Branch { base: String },
    /// Committed range diff `git diff <base>...<head> --`.
    Range { base: String, head: String },
    /// Index-staged diff `git diff --cached --`.
    Staged,
    /// Uncommitted working-tree diff `git diff HEAD --` (or `git diff --` when `HEAD` is
    /// unborn) plus synthesized diffs for untracked, non-ignored files.
    WorkingTree,
    /// Single commit diff `git show --format= --patch --first-parent <rev> --`.
    Commit { rev: String },
}

impl DiffScope {
    /// Human-readable label for reports (`` `main...HEAD` ``, `commit `abc``, ...).
    pub fn describe(&self) -> String {
        match self {
            DiffScope::Branch { base } => format!("`{base}...HEAD`"),
            DiffScope::Range { base, head } => format!("`{base}...{head}`"),
            DiffScope::Staged => "staged changes (`--cached`)".to_string(),
            DiffScope::WorkingTree => "working tree changes".to_string(),
            DiffScope::Commit { rev } => format!("commit `{rev}`"),
        }
    }
}

/// Why a scoped diff could not be collected. Every variant means "fail closed".
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScopedDiffError {
    /// A ref failed [`hadron_gatekeeper::is_safe_git_ref`] (e.g. `--output=<path>`).
    UnsafeRef(String),
    /// A git invocation failed to spawn, timed out, or exited nonzero.
    Git(String),
}

impl std::fmt::Display for ScopedDiffError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ScopedDiffError::UnsafeRef(r) => write!(f, "refusing unsafe git ref {r:?}"),
            ScopedDiffError::Git(msg) => f.write_str(msg),
        }
    }
}

impl std::error::Error for ScopedDiffError {}

/// Wall-clock cap on any single git call made while collecting a scoped diff.
pub const SCOPED_DIFF_DEADLINE: Duration = Duration::from_secs(120);

/// Run `git <args>` in `repo` (WSL-aware), bounded, with WSL launcher noise stripped.
fn run_scoped_git(repo: &Path, args: &[&str]) -> Result<String, ScopedDiffError> {
    let label = format!("git {}", args.join(" "));
    let clean_repo = hadron_lattice::sys::paths::simplified(repo);
    let mut cmd = hadron_lattice::wsl::git_command(&clean_repo);
    cmd.args(args);
    cmd.env("GIT_TERMINAL_PROMPT", "0");
    let out = crate::exec::run_bounded(cmd, SCOPED_DIFF_DEADLINE, &label)
        .map_err(|e| ScopedDiffError::Git(format!("failed to execute `{label}`: {e}")))?;
    if out.timed_out {
        return Err(ScopedDiffError::Git(format!(
            "`{label}` timed out after {SCOPED_DIFF_DEADLINE:?}"
        )));
    }
    if out.code != Some(0) {
        let stderr = hadron_lattice::wsl::strip_wsl_noise(&String::from_utf8_lossy(&out.stderr));
        return Err(ScopedDiffError::Git(format!("`{label}` failed: {}", stderr.trim())));
    }
    Ok(hadron_lattice::wsl::strip_wsl_noise(&String::from_utf8_lossy(&out.stdout)))
}

fn ensure_safe_refs(refs: &[&str]) -> Result<(), ScopedDiffError> {
    match refs.iter().find(|r| !hadron_gatekeeper::is_safe_git_ref(r)) {
        Some(bad) => Err(ScopedDiffError::UnsafeRef((*bad).to_string())),
        None => Ok(()),
    }
}

fn append_diff_segment(buf: &mut String, segment: &str) {
    if segment.trim().is_empty() {
        return;
    }
    if !buf.is_empty() && !buf.ends_with('\n') {
        buf.push('\n');
    }
    buf.push_str(segment);
}

/// `true` when `repo` has a born `HEAD`, `false` when `HEAD` is unborn, and `Err` when
/// `repo` is not a git repository (or git cannot run).
pub fn repo_has_head(repo: &Path) -> Result<bool, ScopedDiffError> {
    if run_scoped_git(repo, &["rev-parse", "--verify", "-q", "HEAD"]).is_ok() {
        return Ok(true);
    }
    run_scoped_git(repo, &["rev-parse", "--git-dir"])?;
    Ok(false)
}

/// Uncommitted tracked changes relative to `HEAD` (or the empty tree when unborn)
/// followed by synthesized diffs for untracked, non-ignored files.
fn working_tree_diff_from(repo: &Path, from: Option<&str>) -> Result<String, ScopedDiffError> {
    let mut diff = match from {
        Some(rev) => run_scoped_git(repo, &["diff", rev, "--"])?,
        None => run_scoped_git(repo, &["diff", "--"])?,
    };
    let raw_untracked =
        run_scoped_git(repo, &["ls-files", "--others", "--exclude-standard", "-z"])?;
    let untracked = hadron_gatekeeper::synthesize_untracked_files_diff(repo, &raw_untracked);
    append_diff_segment(&mut diff, &untracked);
    Ok(diff)
}

/// Collect the unified diff text for `scope` in `repo`, failing closed on unsafe refs
/// or any git failure.
pub fn collect_scoped_diff(repo: &Path, scope: &DiffScope) -> Result<String, ScopedDiffError> {
    match scope {
        DiffScope::Branch { base } => collect_range_diff(repo, base, "HEAD"),
        DiffScope::Range { base, head } => collect_range_diff(repo, base, head),
        DiffScope::Staged => run_scoped_git(repo, &["diff", "--cached", "--"]),
        DiffScope::WorkingTree => {
            let from = repo_has_head(repo)?.then_some("HEAD");
            working_tree_diff_from(repo, from)
        }
        DiffScope::Commit { rev } => {
            ensure_safe_refs(&[rev])?;
            run_scoped_git(repo, &["show", "--format=", "--patch", "--first-parent", rev, "--"])
        }
    }
}

fn collect_range_diff(repo: &Path, base: &str, head: &str) -> Result<String, ScopedDiffError> {
    ensure_safe_refs(&[base, head])?;
    run_scoped_git(repo, &["diff", &format!("{base}...{head}"), "--"])
}

/// Committed branch changes (`git diff <base>...HEAD`) followed by uncommitted
/// working-tree changes (`git diff HEAD` plus untracked files), as two segments.
///
/// Deliberately NOT one netted `git diff <merge-base>` diff: a secret committed on the
/// branch and then deleted in the working tree is still in the pushed history, and a
/// netted diff would hide it. A file touched in both appears in both segments, and each
/// is audited. Requires a born `HEAD`.
pub fn collect_branch_with_working_tree_diff(
    repo: &Path,
    base: &str,
) -> Result<String, ScopedDiffError> {
    let mut diff = collect_range_diff(repo, base, "HEAD")?;
    let working_tree = working_tree_diff_from(repo, Some("HEAD"))?;
    append_diff_segment(&mut diff, &working_tree);
    Ok(diff)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    /// A real one-commit repo with an uncommitted change on top, so both
    /// `git_diff` and `git_log` have something real to see.
    fn fixture_repo() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let run = |args: &[&str]| {
            let status = Command::new("git")
                .args(args)
                .env_remove("GIT_AUTHOR_NAME")
                .env_remove("GIT_AUTHOR_EMAIL")
                .env_remove("GIT_COMMITTER_NAME")
                .env_remove("GIT_COMMITTER_EMAIL")
                .current_dir(dir.path())
                .status()
                .unwrap();
            assert!(status.success(), "git {args:?} failed");
        };
        run(&["init", "-q"]);
        run(&["config", "user.email", "test@example.com"]);
        run(&["config", "user.name", "Test"]);
        std::fs::write(dir.path().join("a.txt"), "one\n").unwrap();
        run(&["add", "a.txt"]);
        run(&["commit", "-q", "-m", "add a.txt"]);
        std::fs::write(dir.path().join("a.txt"), "one\ntwo\n").unwrap();
        dir
    }

    #[test]
    fn git_diff_shows_the_uncommitted_change() {
        let dir = fixture_repo();
        let root = Root::new(dir.path());
        let diff = git_diff(&root, None).unwrap();
        assert!(diff.contains("+two"), "diff was: {diff:?}");
    }

    #[test]
    fn git_diff_scopes_to_the_given_path() {
        let dir = fixture_repo();
        let root = Root::new(dir.path());
        std::fs::write(dir.path().join("untouched.txt"), "x\n").unwrap();
        let diff = git_diff(&root, Some("a.txt")).unwrap();
        assert!(diff.contains("+two"));
        assert!(!diff.contains("untouched.txt"));
    }

    #[test]
    fn git_diff_refuses_a_path_escaping_the_worktree() {
        let dir = fixture_repo();
        let root = Root::new(dir.path());
        let err = git_diff(&root, Some("../../etc/passwd"));
        assert!(matches!(err, Err(ForgeError::Rejected(_))), "got {err:?}");
    }

    #[test]
    fn git_log_lists_hash_author_date_and_subject() {
        let dir = fixture_repo();
        let root = Root::new(dir.path());
        let log = git_log(&root, None, None).unwrap();
        assert_eq!(log.len(), 1);
        assert_eq!(log[0].author, "Test");
        assert_eq!(log[0].subject, "add a.txt");
        assert_eq!(log[0].hash.len(), 40, "a full commit hash: {:?}", log[0].hash);
    }

    #[test]
    fn git_log_respects_the_limit() {
        let dir = fixture_repo();
        let root = Root::new(dir.path());
        let log = git_log(&root, None, Some(0)).unwrap();
        // clamp(1, 200): 0 becomes 1, not "no commits".
        assert_eq!(log.len(), 1);
    }

    fn git_in(dir: &Path, args: &[&str]) -> String {
        let out = Command::new("git")
            .args(args)
            .env("GIT_AUTHOR_NAME", "Test")
            .env("GIT_AUTHOR_EMAIL", "test@example.com")
            .env("GIT_COMMITTER_NAME", "Test")
            .env("GIT_COMMITTER_EMAIL", "test@example.com")
            .current_dir(dir)
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?} failed: {out:?}");
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    /// `main` has `a.txt`; `feature` commits `+branch` to it; the working tree then adds
    /// `+wip` to the same file, stages `staged.txt`, and leaves `untracked.txt` untracked.
    fn scoped_fixture() -> (tempfile::TempDir, String) {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path();
        git_in(p, &["init", "-q", "-b", "main"]);
        std::fs::write(p.join("a.txt"), "one\n").unwrap();
        git_in(p, &["add", "a.txt"]);
        git_in(p, &["commit", "-q", "-m", "base"]);
        git_in(p, &["checkout", "-q", "-b", "feature"]);
        std::fs::write(p.join("a.txt"), "one\nbranch\n").unwrap();
        git_in(p, &["commit", "-q", "-am", "feature work"]);
        let feature_sha = git_in(p, &["rev-parse", "HEAD"]);
        std::fs::write(p.join("a.txt"), "one\nbranch\nwip\n").unwrap();
        std::fs::write(p.join("staged.txt"), "staged\n").unwrap();
        git_in(p, &["add", "staged.txt"]);
        std::fs::write(p.join("untracked.txt"), "fresh\n").unwrap();
        (dir, feature_sha)
    }

    fn file_sections(diff: &str, file: &str) -> usize {
        diff.matches(&format!("diff --git a/{file} b/{file}")).count()
    }

    #[test]
    fn collect_scoped_diff_covers_all_five_scopes() {
        let (dir, feature_sha) = scoped_fixture();
        let p = dir.path();
        let branch = collect_scoped_diff(p, &DiffScope::Branch { base: "main".into() }).unwrap();
        assert!(branch.contains("+branch") && !branch.contains("+wip"), "{branch}");
        assert!(!branch.contains("untracked.txt") && !branch.contains("staged.txt"), "{branch}");

        let range = collect_scoped_diff(
            p,
            &DiffScope::Range { base: "main".into(), head: feature_sha.clone() },
        )
        .unwrap();
        assert_eq!(range, branch);

        let staged = collect_scoped_diff(p, &DiffScope::Staged).unwrap();
        assert!(staged.contains("+staged") && !staged.contains("+wip"), "{staged}");

        let wt = collect_scoped_diff(p, &DiffScope::WorkingTree).unwrap();
        assert!(wt.contains("+wip") && !wt.contains("+branch"), "{wt}");
        assert!(wt.contains("+staged") && wt.contains("+fresh"), "untracked file synthesized: {wt}");

        let commit = collect_scoped_diff(p, &DiffScope::Commit { rev: feature_sha }).unwrap();
        assert!(commit.contains("+branch") && !commit.contains("+wip"), "{commit}");
    }

    #[test]
    fn branch_with_working_tree_never_nets_out_committed_lines() {
        let (dir, _) = scoped_fixture();
        let p = dir.path();
        let combined = collect_branch_with_working_tree_diff(p, "main").unwrap();
        assert!(combined.contains("+branch") && combined.contains("+wip"), "{combined}");
        assert!(combined.contains("+fresh") && combined.contains("+staged"), "{combined}");

        // A line committed on the branch and then deleted in the working tree is still in
        // the pushed history: the combined diff must keep showing it as added.
        std::fs::write(p.join("a.txt"), "one\n").unwrap();
        let reverted = collect_branch_with_working_tree_diff(p, "main").unwrap();
        assert!(reverted.contains("+branch"), "committed line hidden: {reverted}");
        assert_eq!(file_sections(&reverted, "a.txt"), 2, "{reverted}");
    }

    #[test]
    fn collect_scoped_diff_rejects_unsafe_refs_and_fails_closed() {
        let (dir, _) = scoped_fixture();
        let p = dir.path();
        for scope in [
            DiffScope::Branch { base: "--output=/tmp/evil".into() },
            DiffScope::Range { base: "main".into(), head: "-p".into() },
            DiffScope::Commit { rev: "a..b".into() },
        ] {
            assert!(
                matches!(collect_scoped_diff(p, &scope), Err(ScopedDiffError::UnsafeRef(_))),
                "{scope:?}"
            );
        }
        assert!(matches!(
            collect_branch_with_working_tree_diff(p, "/etc/passwd"),
            Err(ScopedDiffError::UnsafeRef(_))
        ));
        assert!(matches!(
            collect_scoped_diff(p, &DiffScope::Commit { rev: "deadbeefdeadbeef".into() }),
            Err(ScopedDiffError::Git(_))
        ));
        let non_git = tempfile::tempdir().unwrap();
        assert!(collect_scoped_diff(non_git.path(), &DiffScope::WorkingTree).is_err());
        assert!(repo_has_head(non_git.path()).is_err());
    }

    #[test]
    fn working_tree_scope_handles_unborn_head() {
        let dir = tempfile::tempdir().unwrap();
        git_in(dir.path(), &["init", "-q"]);
        std::fs::write(dir.path().join("new.txt"), "hello\n").unwrap();
        assert!(!repo_has_head(dir.path()).unwrap());
        let wt = collect_scoped_diff(dir.path(), &DiffScope::WorkingTree).unwrap();
        assert!(wt.contains("+hello"), "{wt}");
    }

    #[test]
    fn git_log_refuses_a_path_escaping_the_worktree() {
        let dir = fixture_repo();
        let root = Root::new(dir.path());
        let err = git_log(&root, Some("/etc/passwd"), None);
        assert!(matches!(err, Err(ForgeError::Rejected(_))), "got {err:?}");
    }
}
