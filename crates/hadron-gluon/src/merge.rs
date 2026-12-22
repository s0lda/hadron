//! The merge gate's **effects**: running the workspace tests, and landing a branch.
//!
//! The split is forced by `hadron-gatekeeper`'s own contract — that crate is
//! "intentionally offline and side-effect-free", so it cannot shell out to `cargo
//! test` or `git merge`. It keeps the *decision* ([`hadron_gatekeeper::merge_decision`],
//! a truth table); this module keeps everything that touches the world.
//!
//! Everything here is behind the [`MergeRunner`] trait, and the engine's gate is
//! `None` by default. That is not fastidiousness: the production runner spawns
//! `cargo test --workspace`, and a unit test that reached it would recurse into the
//! very suite it is running from. Tests inject a fake; only the daemon seats
//! [`CargoMergeRunner`].

use std::path::Path;

use async_trait::async_trait;
use hadron_lattice::MergeStrategy;

use crate::snapshot::{git, git_ok};
use crate::worktree::Worktree;

pub mod ast_healer;
pub use ast_healer::*;

/// How a branch was brought up to date with `base` **before** the gate tested it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Synced {
    /// `base` had not moved since the branch was cut — nothing to replay.
    AlreadyCurrent,
    /// `base` moved; the branch was replayed on top of it. It may now be EMPTY —
    /// every commit already applied upstream by another route — which is a no-op
    /// land, not a failure.
    Rebased,
    /// The rebase hit conflicts a machine must not resolve. It was aborted; the
    /// branch is exactly where the quark left it.
    Conflicted(String),
}

/// How a branch reached the default branch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Landed {
    /// Every commit was already on `base` — the work arrived by another route (a
    /// cherry-pick, a sibling branch), so nothing was merged. Reporting this as a
    /// fast-forward would tell the human a merge happened that did not.
    AlreadyLanded,
    /// The clean case: the default branch had not moved, so history stays linear.
    FastForward,
    /// The default branch moved while the quark worked (another quark landed
    /// first) — the branch was rebased onto it and then fast-forwarded. Under
    /// concurrency this is the *common* case, not the edge case.
    RebasedThenFastForward,
    /// Multi-commit branch collapsed into a single squash commit on base.
    SquashAndMerge,
    /// Branch pushed to remote origin and PR opened/updated.
    GitHubPrOpened(String),
    /// The rebase hit conflicts a machine must not resolve. Nothing was landed and
    /// nothing was lost: the branch is exactly where the quark left it.
    Conflicted(String),
    /// Static diff audit (`RedTeamAuditor`, `InvariantLinter`, `ProjectRules`, or
    /// fail-closed diff computation) rejected the branch before landing.
    AuditRejected(String),
}

impl Landed {
    pub fn describe(&self, branch: &str, base: &str) -> String {
        match self {
            Landed::AlreadyLanded => format!(
                "nothing to merge: every commit on `{branch}` is already on `{base}`."
            ),
            Landed::FastForward => format!("merged `{branch}` → `{base}` (fast-forward)."),
            Landed::RebasedThenFastForward => format!(
                "merged `{branch}` → `{base}` (`{base}` had moved, so the branch was rebased \
                 onto it and re-tested first)."
            ),
            Landed::SquashAndMerge => format!("merged `{branch}` → `{base}` (squash commit)."),
            Landed::GitHubPrOpened(detail) => format!("mirrored `{branch}` → origin ({detail})."),
            Landed::Conflicted(err) => format!(
                "could not merge `{branch}` → `{base}`: rebasing onto `{base}` conflicts, and \
                 a machine must not guess at a resolution. The branch is untouched.\n\n{err}"
            ),
            Landed::AuditRejected(reason) => {
                format!("could not merge `{branch}` → `{base}`:\n\n{reason}")
            }
        }
    }
}

/// Live line callback invoked by [`run_tests_within_streaming`] as stdout/stderr
/// lines arrive from the merge-gate test runner: `(stream, line)` where `stream`
/// is `"stdout"` or `"stderr"`.
pub type GateLineSink = std::sync::Arc<dyn Fn(&str, &str) + Send + Sync>;

/// The seam. `tests` is async (a real one takes minutes); `land` is not (git is
/// fast, and it must be serialized against the default branch anyway).
#[async_trait]
pub trait MergeRunner: Send + Sync {
    /// Run the workspace tests **in the quark's worktree**, on the branch as it now
    /// stands. Returns (passed, a tail of the output for the human).
    async fn tests(&self, wt: &Worktree) -> anyhow::Result<(bool, String)>;

    /// Run workspace tests while streaming stdout/stderr lines to `sink` as they
    /// arrive. Defaults to [`Self::tests`] so fake runners in unit tests need no
    /// extra boilerplate.
    async fn tests_streaming(
        &self,
        wt: &Worktree,
        _sink: Option<GateLineSink>,
    ) -> anyhow::Result<(bool, String)> {
        self.tests(wt).await
    }

    /// Replay the branch on top of `base`, **before** `tests` runs. Defaults to the
    /// real git rebase: a fake runner exists to stub the expensive `tests`, and a
    /// fake that also skipped the rebase would stop testing the thing that lands.
    fn sync(&self, wt: &Worktree, base: &str) -> Synced {
        sync(wt, base)
    }

    /// Land the branch on `base`, in `repo_root`.
    fn land(&self, repo_root: &Path, wt: &Worktree, base: &str) -> anyhow::Result<Landed>;

    /// Land the branch using the specified [`MergeStrategy`].
    fn land_with_strategy(
        &self,
        repo_root: &Path,
        wt: &Worktree,
        base: &str,
        strategy: MergeStrategy,
    ) -> anyhow::Result<Landed> {
        match strategy {
            MergeStrategy::FastForward => self.land(repo_root, wt, base),
            MergeStrategy::Squash => land_squash(repo_root, wt, base),
            MergeStrategy::GitHubPr => land_github_pr(repo_root, wt, base),
        }
    }
}

/// True when the repo has any remote configured. FALSE for hadron today (`git
/// remote -v` is empty), which is why the local `--ff-only` path is the live one
/// and `git push` + `gh pr create` is the dormant branch.
pub fn has_remote(repo_root: &Path) -> bool {
    git_ok(repo_root, &["remote"])
        .ok()
        .flatten()
        .is_some_and(|out| !out.trim().is_empty())
}

/// Pick the test command from the worktree's own manifest. Checked in a fixed
/// order because a repo can carry more than one manifest (a Rust workspace with
/// a `package.json` for its docs site is the common case), and Cargo is checked
/// FIRST: a `Cargo.toml` beside a `package.json` used to resolve to `npm test`,
/// which would have run the wrong suite on Hadron's own repo the day anyone added
/// a docs site. Cargo is also the fallback when no manifest is recognised at all —
/// a wrong-but-loud `cargo` failure beats silently gating on nothing.
pub fn detect_runner(worktree_path: &Path) -> (&'static str, &'static [&'static str]) {
    if worktree_path.join("Cargo.toml").is_file() {
        ("cargo", &["test", "--workspace"])
    } else if worktree_path.join("package.json").is_file() {
        ("npm", &["test"])
    } else if worktree_path.join("pyproject.toml").is_file()
        || worktree_path.join("setup.py").is_file()
    {
        ("pytest", &[])
    } else if worktree_path.join("go.mod").is_file() {
        ("go", &["test", "./..."])
    } else {
        ("cargo", &["test", "--workspace"])
    }
}

/// Whether the gate test runner scoped execution to specific crates or fell back workspace-wide.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AffectedScope {
    Specific(Vec<String>),
    WorkspaceWide(String),
}

impl AffectedScope {
    /// Concise single-token summary for gate timing notices (e.g. `specific(hadron-gluon)`).
    pub fn compact_label(&self) -> String {
        match self {
            Self::Specific(crates) => format!("specific({})", crates.join(",")),
            Self::WorkspaceWide(reason) => {
                if reason.is_empty() {
                    "workspace-wide".to_string()
                } else {
                    format!("workspace-wide({reason})")
                }
            }
        }
    }
}

/// Slices the test command down to the transitive closure of affected workspace
/// crates (`direct ∪ downstream` via zero-subprocess manifest parsing), failing
/// closed to `cargo test --workspace` on root/member manifest edits, lockfile,
/// CI/cargo config, non-member files, or when every member is affected.
pub fn detect_affected_runner(worktree_path: &Path, base: &str) -> (&'static str, Vec<String>) {
    let (program, args, _) = detect_affected_runner_with_scope(worktree_path, base);
    (program, args)
}

/// Same as [`detect_affected_runner`], also returning the [`AffectedScope`] reason
/// for gate timing telemetry.
pub fn detect_affected_runner_with_scope(
    worktree_path: &Path,
    base: &str,
) -> (&'static str, Vec<String>, AffectedScope) {
    if !worktree_path.join("Cargo.toml").is_file() {
        let (p, args) = detect_runner(worktree_path);
        return (
            p,
            args.iter().map(|s| s.to_string()).collect(),
            AffectedScope::WorkspaceWide("non-cargo".to_string()),
        );
    }
    if !hadron_gatekeeper::is_safe_git_ref(base) {
        return (
            "cargo",
            vec!["test".to_string(), "--workspace".to_string()],
            AffectedScope::WorkspaceWide("unsafe-base-ref".to_string()),
        );
    }
    let diff_files = match git_ok(
        worktree_path,
        &["diff", "--name-only", &format!("{base}...HEAD"), "--"],
    ) {
        Ok(Some(out)) => out
            .lines()
            .map(|l| l.trim().to_string())
            .filter(|l| !l.is_empty())
            .collect::<Vec<_>>(),
        _ => Vec::new(),
    };
    let file_refs: Vec<&str> = diff_files.iter().map(|s| s.as_str()).collect();
    match hadron_forge::ast_blast_radius::resolve_affected_workspace_crates(worktree_path, &file_refs) {
        hadron_forge::ast_blast_radius::AffectedCratesResult::Specific(crates) => {
            let mut args = vec!["test".to_string()];
            for c in &crates {
                args.push("-p".to_string());
                args.push(c.clone());
            }
            ("cargo", args, AffectedScope::Specific(crates))
        }
        hadron_forge::ast_blast_radius::AffectedCratesResult::WorkspaceWide(reason) => (
            "cargo",
            vec!["test".to_string(), "--workspace".to_string()],
            AffectedScope::WorkspaceWide(reason),
        ),
    }
}

/// The production runner: `cargo test --workspace` (or affected slice) and a local `--ff-only` merge.
pub struct CargoMergeRunner;

#[async_trait]
impl MergeRunner for CargoMergeRunner {
    async fn tests(&self, wt: &Worktree) -> anyhow::Result<(bool, String)> {
        self.tests_streaming(wt, None).await
    }

    async fn tests_streaming(
        &self,
        wt: &Worktree,
        sink: Option<GateLineSink>,
    ) -> anyhow::Result<(bool, String)> {
        let base = crate::snapshot::main_repo_root(&wt.path)
            .map(|r| crate::worktree::default_branch(&r))
            .unwrap_or_else(|_| "main".to_string());
        let (program, args) = detect_affected_runner(&wt.path, &base);
        let arg_refs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
        run_tests_within_streaming(wt, program, &arg_refs, GATE_TEST_DEADLINE, sink).await
    }

    fn land(&self, repo_root: &Path, wt: &Worktree, base: &str) -> anyhow::Result<Landed> {
        land(repo_root, wt, base)
    }
}

/// How many bytes of test output to carry back to the human. The tail, not the
/// head: a failure's cause is at the end.
const TAIL_BYTES: usize = 4000;
const MAX_TAIL_LINE_BYTES: usize = 512;

fn tail(s: &str) -> String {
    tail_str(s, TAIL_BYTES).to_string()
}

fn floor_char_boundary(s: &str, max_bytes: usize) -> usize {
    let mut idx = max_bytes.min(s.len());
    while idx > 0 && !s.is_char_boundary(idx) {
        idx -= 1;
    }
    idx
}

fn ceil_char_boundary(s: &str, min_bytes: usize) -> usize {
    let mut idx = min_bytes.min(s.len());
    while idx < s.len() && !s.is_char_boundary(idx) {
        idx += 1;
    }
    idx
}

fn tail_str(s: &str, max_bytes: usize) -> &str {
    let start = ceil_char_boundary(s, s.len().saturating_sub(max_bytes));
    &s[start..]
}

fn compact_overlong_line(line: &str) -> std::borrow::Cow<'_, str> {
    if line.len() <= MAX_TAIL_LINE_BYTES {
        return std::borrow::Cow::Borrowed(line);
    }
    let head_end = floor_char_boundary(line, 200);
    let tail_start = ceil_char_boundary(line, line.len().saturating_sub(120));
    let omitted = tail_start.saturating_sub(head_end);
    std::borrow::Cow::Owned(format!(
        "{} ... [truncated {omitted} bytes] ... {}",
        &line[..head_end],
        &line[tail_start..],
    ))
}

fn compact_long_lines(s: &str) -> String {
    let mut out = String::with_capacity(s.len().min(TAIL_BYTES * 2));
    for (idx, line) in s.lines().enumerate() {
        if idx > 0 {
            out.push('\n');
        }
        out.push_str(&compact_overlong_line(line));
    }
    if s.ends_with('\n') && !out.is_empty() {
        out.push('\n');
    }
    out
}

fn is_passing_test_line(line: &str) -> bool {
    let trimmed = line.trim();
    trimmed.starts_with("test ") && trimmed.ends_with(" ... ok")
}

fn strip_passing_test_lines(s: &str) -> String {
    let mut out = String::with_capacity(s.len().min(TAIL_BYTES * 2));
    let mut wrote = false;
    for line in s.lines() {
        if is_passing_test_line(line) {
            continue;
        }
        if wrote {
            out.push('\n');
        }
        out.push_str(line);
        wrote = true;
    }
    if s.ends_with('\n') && wrote {
        out.push('\n');
    }
    out
}

fn is_abnormal_exit_header(line: &str) -> bool {
    let trimmed = line.trim();
    trimmed.starts_with("process didn't exit successfully")
        || trimmed.starts_with("note: test exited abnormally")
        || trimmed.starts_with("test failed, to rerun pass")
        || trimmed.starts_with("signal:")
        || trimmed.starts_with("status: exit status:")
        || line.contains("(exit status:")
        || line.contains("(signal:")
}

fn extract_failure_sections(s: &str) -> Vec<String> {
    let lines: Vec<&str> = s.lines().collect();
    let mut sections = Vec::new();
    let mut i = 0;

    while i < lines.len() {
        let line = lines[i];
        let trimmed = line.trim();

        if trimmed.starts_with("---- ") && trimmed.ends_with(" stdout ----") {
            let mut end = i + 1;
            while end < lines.len() && end < i + 25 {
                let next = lines[end].trim();
                if (next.starts_with("---- ") && next.ends_with(" stdout ----"))
                    || next == "failures:"
                    || next.starts_with("test result:")
                    || next.starts_with("note: run with `RUST_BACKTRACE")
                {
                    break;
                }
                end += 1;
            }
            sections.push(lines[i..end].join("\n"));
            i = end;
            continue;
        }

        if trimmed == "failures:" {
            let mut end = i + 1;
            while end < lines.len() && end < i + 40 {
                let raw_next = lines[end];
                let next = raw_next.trim();
                if next.is_empty()
                    || raw_next.starts_with(' ')
                    || raw_next.starts_with('\t')
                    || next.starts_with("test result:")
                {
                    end += 1;
                    if next.starts_with("test result:") {
                        break;
                    }
                } else {
                    break;
                }
            }
            sections.push(lines[i..end].join("\n"));
            i = end;
            continue;
        }

        if line.contains("panicked at") {
            let mut end = i + 1;
            while end < lines.len() && end < i + 6 {
                let next = lines[end].trim();
                if next.is_empty()
                    || next.starts_with("test ")
                    || next == "failures:"
                    || next.starts_with("---- ")
                    || next.starts_with("note: run with `RUST_BACKTRACE")
                {
                    break;
                }
                end += 1;
            }
            sections.push(lines[i..end].join("\n"));
            i = end;
            continue;
        }

        if line.contains("error[E") || trimmed.starts_with("error:") {
            let mut end = i + 1;
            while end < lines.len() && end < i + 12 {
                let next = lines[end].trim();
                if next.starts_with("--> ")
                    || next.starts_with('|')
                    || next.starts_with(":::")
                    || next.starts_with("= ")
                    || next.chars().next().is_some_and(|c| c.is_ascii_digit())
                        && next.contains('|')
                {
                    end += 1;
                } else {
                    break;
                }
            }
            sections.push(lines[i..end].join("\n"));
            i = end;
            continue;
        }

        if trimmed.starts_with("Caused by:") {
            let mut end = i + 1;
            while end < lines.len() && end < i + 6 {
                let raw_next = lines[end];
                if raw_next.starts_with(' ') || raw_next.starts_with('\t') {
                    end += 1;
                } else {
                    break;
                }
            }
            sections.push(lines[i..end].join("\n"));
            i = end;
            continue;
        }

        if is_abnormal_exit_header(line) {
            let mut end = i + 1;
            while end < lines.len() && end < i + 5 {
                let raw_next = lines[end];
                let next = raw_next.trim();
                if next.is_empty()
                    || is_passing_test_line(raw_next)
                    || next.starts_with("---- ")
                    || next == "failures:"
                    || next.starts_with("test result:")
                    || next.starts_with("error[E")
                    || next.starts_with("error:")
                    || next.starts_with("Caused by:")
                {
                    break;
                }
                if raw_next.starts_with(' ')
                    || raw_next.starts_with('\t')
                    || next.starts_with("note:")
                    || next.starts_with("signal:")
                    || next.starts_with("status:")
                    || next.starts_with("test failed, to rerun pass")
                {
                    end += 1;
                } else {
                    break;
                }
            }
            sections.push(lines[i..end].join("\n"));
            i = end;
            continue;
        }

        if trimmed.starts_with("test result: FAILED") {
            sections.push(line.to_string());
        }

        i += 1;
    }

    sections
}

fn combine_raw_tails(stdout: &str, stderr: &str, max_bytes: usize) -> String {
    let stdout_budget = if stderr.len() < max_bytes / 2 {
        max_bytes.saturating_sub(stderr.len())
    } else {
        max_bytes / 2
    };
    let stdout_tail = tail_str(stdout, stdout_budget);
    let stderr_budget = max_bytes.saturating_sub(stdout_tail.len());
    let stderr_tail = tail_str(stderr, stderr_budget);
    let mut text = String::with_capacity(stdout_tail.len() + stderr_tail.len() + 1);
    text.push_str(stdout_tail);
    if !stdout_tail.is_empty() && !stderr_tail.is_empty() && !stdout_tail.ends_with('\n') {
        text.push('\n');
    }
    text.push_str(stderr_tail);
    tail_str(&text, max_bytes).to_string()
}

fn combine_output_tails_for_status(stdout: &str, stderr: &str, passed: bool) -> String {
    let stdout_compact = compact_long_lines(stdout);
    let stderr_compact = compact_long_lines(stderr);
    let stdout_c = if passed {
        stdout_compact
    } else {
        strip_passing_test_lines(&stdout_compact)
    };
    let stderr_c = if passed {
        stderr_compact
    } else {
        strip_passing_test_lines(&stderr_compact)
    };

    let sep_len = usize::from(!stdout_c.is_empty() && !stderr_c.is_empty() && !stdout_c.ends_with('\n'));
    if stdout_c.len() + stderr_c.len() + sep_len <= TAIL_BYTES {
        let mut combined = String::with_capacity(stdout_c.len() + stderr_c.len() + sep_len);
        combined.push_str(&stdout_c);
        if sep_len > 0 {
            combined.push('\n');
        }
        combined.push_str(&stderr_c);
        return combined;
    }

    let mut sections = extract_failure_sections(&stdout_c);
    sections.extend(extract_failure_sections(&stderr_c));

    if sections.is_empty() {
        return combine_raw_tails(&stdout_c, &stderr_c, TAIL_BYTES);
    }

    let mut preserved = String::new();
    for sec in sections {
        let sep = if preserved.is_empty() { "" } else { "\n" };
        if preserved.len() + sep.len() + sec.len() <= TAIL_BYTES {
            preserved.push_str(sep);
            preserved.push_str(&sec);
        } else {
            let room = TAIL_BYTES.saturating_sub(preserved.len() + sep.len());
            if room > 32 {
                preserved.push_str(sep);
                let cut = floor_char_boundary(&sec, room);
                preserved.push_str(&sec[..cut]);
            }
            break;
        }
    }

    let remaining = TAIL_BYTES.saturating_sub(preserved.len());
    if remaining > 64 {
        let tail_sep = "\n";
        let raw_tail = combine_raw_tails(&stdout_c, &stderr_c, remaining - tail_sep.len());
        if !raw_tail.is_empty() && !preserved.contains(&raw_tail) {
            preserved.push_str(tail_sep);
            preserved.push_str(&raw_tail);
        }
    }

    tail(&preserved)
}

#[cfg(test)]
fn combine_output_tails(stdout: &str, stderr: &str) -> String {
    combine_output_tails_for_status(stdout, stderr, false)
}

/// Formats completed gate runner output, running [`hadron_gatekeeper::TestFailureMinimizer`]
/// over the FULL untruncated output when `!passed` so clustered root causes survive
/// `TAIL_BYTES` truncation, while preserving raw tail fallback when 0 clusters are found.
pub(crate) fn format_gate_output(passed: bool, stdout: &str, stderr: &str) -> String {
    let raw_tail = combine_output_tails_for_status(stdout, stderr, passed);
    if passed {
        return raw_tail;
    }
    let mut full = String::with_capacity(stdout.len() + stderr.len() + 1);
    full.push_str(stdout);
    if !stdout.is_empty() && !stderr.is_empty() && !stdout.ends_with('\n') {
        full.push('\n');
    }
    full.push_str(stderr);
    let (clusters, minimized_md) = hadron_gatekeeper::TestFailureMinimizer::minimize(&full);
    if clusters.is_empty() {
        return raw_tail;
    }
    let minimized = minimized_md.trim();
    // Reserve up to ~half the budget for the minimized root-cause summary so
    // both clustered failures and the raw tail remain visible.
    let min_cap = TAIL_BYTES / 2;
    let min_slice = if minimized.len() > min_cap {
        let cut = floor_char_boundary(minimized, min_cap);
        &minimized[..cut]
    } else {
        minimized
    };
    let tail_budget = TAIL_BYTES.saturating_sub(min_slice.len() + 2);
    if tail_budget > 64 && !raw_tail.is_empty() {
        let kept_tail = tail_str(&raw_tail, tail_budget);
        format!("{min_slice}\n\n{kept_tail}")
    } else {
        min_slice.to_string()
    }
}

/// How long the gate will wait for a project's test suite before cutting it off.
///
/// **The gate runs a command nobody in this repo wrote.** `detect_runner` picks it
/// from the target project's own manifest, so a hung test in the human's project is
/// a hung `await` in the daemon — and the gate sits in the dispatch path *ahead* of
/// `worktree::ensure`, the snapshot and the `Status{Excited}` append, so a wedge here
/// writes no field event at all: every quark reads as "working…" forever with an
/// empty field and nothing to point at. `TURN_DEADLINE` does not cover this; it wraps
/// `quark.excite`, and the gate is outside it. Deliberately under that 30 minutes, so
/// a wedged gate stays inside the turn budget the human already expects.
///
/// Measured cause: a `cargo test --workspace` in a project whose own suite spun
/// forever kept a daemon from dispatching anything for hours.
pub const GATE_TEST_DEADLINE: std::time::Duration = std::time::Duration::from_secs(15 * 60);

/// Run an arbitrary command as "the tests", in the worktree, under
/// [`GATE_TEST_DEADLINE`].
///
/// The command is a parameter so this is testable without spawning a real `cargo
/// test` (which, inside this workspace's own suite, would recurse). The production
/// call site pins `cargo test --workspace`.
pub async fn run_tests_with(
    wt: &Worktree,
    program: &str,
    args: &[&str],
) -> anyhow::Result<(bool, String)> {
    run_tests_within(wt, program, args, GATE_TEST_DEADLINE).await
}

/// Per-stream rolling tail ceiling during live line streaming (4× [`TAIL_BYTES`])
/// so noisy test runs stay O(1) in heap memory while preserving full tail fidelity.
const STREAM_TAIL_LIMIT: usize = TAIL_BYTES * 4;
const STREAM_TAIL_KEEP: usize = TAIL_BYTES * 2;
/// Maximum bytes read per single line chunk before emitting (prevents OOM on
/// newline-less binary floods).
const MAX_STREAM_LINE_BYTES: usize = 64 * 1024;

async fn drain_pipe_lines<R: tokio::io::AsyncRead + Unpin>(
    pipe: R,
    stream_name: &'static str,
    sink: Option<GateLineSink>,
) -> String {
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader};

    let mut reader = BufReader::new(pipe);
    let mut raw = Vec::new();
    let mut tail_buf = String::new();
    loop {
        raw.clear();
        let read_res = (&mut reader)
            .take(MAX_STREAM_LINE_BYTES as u64)
            .read_until(b'\n', &mut raw)
            .await;
        match read_res {
            Ok(0) | Err(_) => break,
            Ok(_) => {
                let text = String::from_utf8_lossy(&raw);
                tail_buf.push_str(&text);
                if tail_buf.len() > STREAM_TAIL_LIMIT {
                    let mut cut = tail_buf.len().saturating_sub(STREAM_TAIL_KEEP);
                    while cut < tail_buf.len() && !tail_buf.is_char_boundary(cut) {
                        cut += 1;
                    }
                    tail_buf.drain(..cut);
                }
                if let Some(ref cb) = sink {
                    let clean = text.trim_end_matches(&['\r', '\n'][..]);
                    cb(stream_name, clean);
                }
            }
        }
    }
    tail_buf
}

/// [`run_tests_with`] with the deadline as a parameter. Tests use a tiny one.
pub async fn run_tests_within(
    wt: &Worktree,
    program: &str,
    args: &[&str],
    deadline: std::time::Duration,
) -> anyhow::Result<(bool, String)> {
    run_tests_within_streaming(wt, program, args, deadline, None).await
}

fn is_cargo_program(program: &str) -> bool {
    Path::new(program)
        .file_stem()
        .and_then(|s| s.to_str())
        .is_some_and(|stem| stem.eq_ignore_ascii_case("cargo"))
}

/// Returns `true` when explicit per-worktree Cargo `-C metadata` cache isolation is enabled.
pub(crate) fn is_gate_cache_isolation_enabled() -> bool {
    std::env::var("HADRON_GATE_CACHE_ISOLATION")
        .ok()
        .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"))
}

/// Resolve the safe merge-gate semaphore permit count.
///
/// When multiple Cargo merge gates share the same `CARGO_TARGET_DIR` without per-worktree
/// `-C metadata` isolation (`HADRON_GATE_CACHE_ISOLATION=1`), concurrent `cargo test` / `rustdoc`
/// invocations race over `.rlib` files in `target/debug/deps/`. Serialize those runs to `1` permit
/// while preserving configured concurrency for isolated or non-Cargo repos.
pub(crate) fn resolve_gate_concurrency(
    configured: usize,
    uses_shared_cargo_target: bool,
    cache_isolation_enabled: bool,
) -> usize {
    let configured = configured.max(1);
    if uses_shared_cargo_target && !cache_isolation_enabled {
        1
    } else {
        configured
    }
}

/// Effective merge-gate concurrency for `repo_root`, accounting for shared Cargo `target/`.
pub(crate) fn effective_gate_concurrency_for_repo(configured: usize, repo_root: &Path) -> usize {
    let uses_shared_cargo_target = repo_root.join("Cargo.toml").is_file();
    resolve_gate_concurrency(
        configured,
        uses_shared_cargo_target,
        is_gate_cache_isolation_enabled(),
    )
}

fn should_inject_cache_isolation(program: &str, build_env: &[(String, String)]) -> bool {
    if !is_cargo_program(program) {
        return false;
    }
    is_gate_cache_isolation_enabled() || !build_env.iter().any(|(k, _)| k == "CARGO_TARGET_DIR")
}

/// Refresh mtimes of workspace crate entrypoints (`src/lib.rs`, `src/main.rs`,
/// `build.rs`) and modified `.rs` files in any crate touched relative to `base`.
///
/// Prevents Cargo from linking a stale `.rlib` written into the shared `target/`
/// directory by a sibling worktree without injecting per-worktree `-C metadata`
/// `RUSTFLAGS` that would rebuild all third-party dependencies. Updating mtimes
/// leaves `git status` clean.
fn touch_changed_crate_entrypoints(wt_path: &Path, base: &str) {
    let mut changed_files = Vec::new();
    if hadron_gatekeeper::is_safe_git_ref(base) {
        if let Ok(Some(out)) = git_ok(wt_path, &["diff", "--name-only", &format!("{base}...HEAD"), "--"]) {
            changed_files.extend(
                out.lines()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string),
            );
        }
    }
    if let Ok(Some(out)) = git_ok(wt_path, &["diff", "--name-only", "HEAD", "--"]) {
        changed_files.extend(
            out.lines()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string),
        );
    }
    if changed_files.is_empty() {
        return;
    }

    let mut crate_roots = std::collections::BTreeSet::new();
    let mut files_to_touch = std::collections::BTreeSet::new();

    for rel in &changed_files {
        let abs = wt_path.join(rel);
        if abs.is_file() && abs.extension().and_then(|e| e.to_str()) == Some("rs") {
            files_to_touch.insert(abs.clone());
        }
        let mut cursor = if abs.is_dir() {
            Some(abs.as_path())
        } else {
            abs.parent()
        };
        while let Some(dir) = cursor {
            if dir.join("Cargo.toml").is_file() {
                crate_roots.insert(dir.to_path_buf());
                break;
            }
            if dir == wt_path {
                break;
            }
            cursor = dir.parent();
        }
    }

    for crate_root in crate_roots {
        collect_crate_entrypoint_files(&crate_root, &mut files_to_touch);
    }
    touch_files_now(files_to_touch);
}

fn collect_crate_entrypoint_files(
    crate_root: &Path,
    files_to_touch: &mut std::collections::BTreeSet<std::path::PathBuf>,
) {
    for rel_entry in ["src/lib.rs", "src/main.rs", "build.rs"] {
        let p = crate_root.join(rel_entry);
        if p.is_file() {
            files_to_touch.insert(p);
        }
    }
}

fn touch_files_now(files_to_touch: impl IntoIterator<Item = std::path::PathBuf>) {
    let now = std::time::SystemTime::now();
    for path in files_to_touch {
        if let Ok(file) = std::fs::OpenOptions::new().write(true).open(&path) {
            let _ = file.set_modified(now);
        }
    }
}

/// Returns `true` when Cargo or `rustdoc` failed because a concurrent run replaced
/// a `.rlib` in the shared `target/` directory mid-build (`extern location for ... does not exist`).
pub(crate) fn is_shared_target_extern_location_race(output: &str) -> bool {
    output.lines().any(|line| {
        let lower = line.to_ascii_lowercase();
        lower.contains("extern location for ") && lower.contains("does not exist")
    })
}

/// Refresh mtimes of all workspace crate entrypoints (`src/lib.rs`, `src/main.rs`,
/// `build.rs` at the workspace root and under `crates/*`) without dirtying git.
pub(crate) fn touch_workspace_crate_entrypoints(wt_path: &Path) {
    let mut files_to_touch = std::collections::BTreeSet::new();
    if wt_path.join("Cargo.toml").is_file() {
        collect_crate_entrypoint_files(wt_path, &mut files_to_touch);
    }
    let crates_dir = wt_path.join("crates");
    if let Ok(entries) = std::fs::read_dir(&crates_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                collect_crate_entrypoint_files(&path, &mut files_to_touch);
            }
        }
    }
    touch_files_now(files_to_touch);
}

fn configure_gate_test_env(
    cmd: &mut std::process::Command,
    wt_path: &Path,
    program: &str,
    build_env: Vec<(String, String)>,
    isolate_cache: bool,
) {
    let mut merged_env = build_env;
    if isolate_cache {
        let existing_rustflags = merged_env
            .iter()
            .find(|(k, _)| k == "RUSTFLAGS")
            .map(|(_, v)| v.clone());
        hadron_gatekeeper::cache_guard::inject_cache_isolation_flags(cmd, program, wt_path);
        if let Some(salt_flags) = cmd
            .get_envs()
            .find(|(k, _)| *k == std::ffi::OsStr::new("RUSTFLAGS"))
            .and_then(|(_, v)| v)
            .map(|v| v.to_string_lossy().into_owned())
        {
            let combined = match existing_rustflags {
                Some(prev) if !prev.trim().is_empty() && !salt_flags.contains(prev.trim()) => {
                    format!("{} {}", prev.trim(), salt_flags.trim())
                }
                _ => salt_flags,
            };
            merged_env.retain(|(k, _)| k != "RUSTFLAGS");
            merged_env.push(("RUSTFLAGS".to_string(), combined));
        }
    }

    if let Some((distro, _)) = hadron_lattice::wsl::parse_wsl_unc_path(wt_path) {
        let mut keys = Vec::with_capacity(merged_env.len());
        for (k, v) in merged_env {
            let translated = hadron_lattice::wsl::translate_arg_for_wsl(&distro, &v);
            cmd.env(&k, translated);
            keys.push(k);
        }
        let wslenv = hadron_lattice::wsl::wslenv_for_keys(keys.iter().map(String::as_str));
        if !wslenv.is_empty() {
            cmd.env("WSLENV", wslenv);
        }
    } else {
        cmd.envs(merged_env);
    }
}

/// The gate's argv. A WSL UNC tree runs inside its distro via `wsl.exe`, under
/// `nice`/`ionice` when `low_priority` — the host-side `BELOW_NORMAL` on `wsl.exe`
/// never reaches the Linux processes doing the work.
fn gate_command(path: &Path, program: &str, args: &[&str], low_priority: bool) -> (String, Vec<String>) {
    let string_args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
    match hadron_lattice::wsl::parse_wsl_unc_path(path) {
        Some((distro, linux_cwd)) => hadron_lattice::wsl::wrap_wsl_command_with_priority(
            &distro,
            &linux_cwd,
            program,
            &string_args,
            low_priority,
        ),
        None => (program.to_string(), string_args),
    }
}

/// Line-streaming variant of [`run_tests_within`]. Streams stdout and stderr lines
/// incrementally to `sink` while preserving bounded tail accumulation, process-group
/// isolation, `kill_on_drop`, `QuarkProbe` timeout dumps, and hard deadline killing.
pub async fn run_tests_within_streaming(
    wt: &Worktree,
    program: &str,
    args: &[&str],
    deadline: std::time::Duration,
    sink: Option<GateLineSink>,
) -> anyhow::Result<(bool, String)> {
    const EXTERN_RACE_MIN_RETRY_DEADLINE: std::time::Duration = std::time::Duration::from_secs(30);

    // **The gate's cost lives or dies on this line** — and so does the disk. See
    // `worktree::shared_build_env` for why; the quark's own subprocess gets the very
    // same env, which is the point of it living in one place. Resolved before the
    // argv, which needs `low_priority` to wrap WSL runs in `nice`/`ionice`.
    let build_env = crate::worktree::shared_build_env(&wt.path);
    let low_priority = crate::adapter::runner::env_low_priority(&build_env);
    let (actual_prog, actual_args) = gate_command(&wt.path, program, args, low_priority);
    let is_wsl = hadron_lattice::wsl::is_wsl_unc_path(&wt.path);

    if is_cargo_program(program) {
        let base = crate::snapshot::main_repo_root(&wt.path)
            .map(|r| crate::worktree::default_branch(&r))
            .unwrap_or_else(|_| "main".to_string());
        touch_changed_crate_entrypoints(&wt.path, &base);
    }

    let started_at = std::time::Instant::now();
    let (passed, out) = run_tests_once_streaming(
        wt,
        program,
        &actual_prog,
        &actual_args,
        &build_env,
        low_priority,
        is_wsl,
        deadline,
        sink.as_ref(),
    )
    .await?;

    if !passed && is_cargo_program(program) && is_shared_target_extern_location_race(&out) {
        let remaining = deadline.saturating_sub(started_at.elapsed());
        if remaining > EXTERN_RACE_MIN_RETRY_DEADLINE {
            if let Some(ref cb) = sink {
                cb(
                    "stderr",
                    "[hadron-gate] detected shared-target extern location race; refreshing workspace crate entrypoints and retrying once",
                );
            }
            touch_workspace_crate_entrypoints(&wt.path);
            return run_tests_once_streaming(
                wt,
                program,
                &actual_prog,
                &actual_args,
                &build_env,
                low_priority,
                is_wsl,
                remaining,
                sink.as_ref(),
            )
            .await;
        }
    }

    Ok((passed, out))
}

#[allow(clippy::too_many_arguments)]
async fn run_tests_once_streaming(
    wt: &Worktree,
    program: &str,
    actual_prog: &str,
    actual_args: &[String],
    build_env: &[(String, String)],
    low_priority: bool,
    is_wsl: bool,
    deadline: std::time::Duration,
    sink: Option<&GateLineSink>,
) -> anyhow::Result<(bool, String)> {
    let mut cmd = tokio::process::Command::new(actual_prog);
    cmd.args(actual_args)
        .current_dir(if is_wsl { std::env::temp_dir() } else { wt.path.clone() })
        // A test runner that reads stdin would otherwise block on the daemon's own
        // terminal, which is the same wedge by another route.
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        // The deadline arm below kills the group explicitly, but that is not the only
        // way this future dies: cancel the surrounding turn (a reboot, a shutdown) and
        // `child` is dropped with the child still running. Same guarantee
        // `ProcessRunner` relies on (`engine/run.rs`'s watchdog comment).
        .kill_on_drop(true);

    // Ephemeral scrubbed environment from IsolatedSandbox for secure isolation
    let sandbox = hadron_gatekeeper::IsolatedSandbox::new(&wt.path, Default::default());
    for (k, v) in sandbox.scrub_environment() {
        cmd.env(k, v);
    }

    let isolate_cache = should_inject_cache_isolation(program, build_env);
    configure_gate_test_env(cmd.as_std_mut(), &wt.path, program, build_env.to_vec(), isolate_cache);

    // Its own process group, so the deadline can kill the whole tree rather than just
    // the launcher. `cargo test` is a launcher: killing it orphans the test binary,
    // which is exactly the process that was still burning four CPU-hours after the
    // daemon that started it had given up on it.
    use hadron_lattice::sys::ConfigureProcessGroup;
    cmd.as_std_mut().set_process_group_with_priority(low_priority);

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            return Ok((
                false,
                format!("failed to run the gate's tests ({program}): {e}"),
            ));
        }
    };
    let pid = child.id();
    if let Some(pid) = pid {
        if low_priority {
            hadron_lattice::sys::lower_process_group_priority(pid);
        }
        crate::proc::register(pid);
    }

    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();
    let stdout_sink = sink.cloned();
    let stderr_sink = sink.cloned();

    let timed = tokio::time::timeout(deadline, async {
        let stdout_fut = async {
            match stdout_pipe {
                Some(pipe) => drain_pipe_lines(pipe, "stdout", stdout_sink).await,
                None => String::new(),
            }
        };
        let stderr_fut = async {
            match stderr_pipe {
                Some(pipe) => drain_pipe_lines(pipe, "stderr", stderr_sink).await,
                None => String::new(),
            }
        };
        tokio::join!(stdout_fut, stderr_fut, child.wait())
    })
    .await;

    let (stdout, stderr, status) = match timed {
        Ok((stdout, stderr, status_res)) => {
            if let Some(pid) = pid {
                crate::proc::unregister(pid);
            }
            match status_res {
                Ok(status) => (stdout, stderr, status),
                Err(e) => {
                    return Ok((
                        false,
                        format!("failed to run the gate's tests ({program}): {e}"),
                    ));
                }
            }
        }
        // **Red, not `Err`.** An `Err` propagates out of `merge_gate` through
        // `run_until_quiesce`'s `?` into the daemon's "excite error (continuing)" arm,
        // which loops straight back onto the same branch and hangs again — a wedge
        // traded for a slow loop. A red gate is a state the engine already handles:
        // `Status{Blocked}` with a reason, the branch untouched, the quark excitable.
        Err(_) => {
            let mut forensic_info = String::new();
            if let Some(pid) = pid {
                if let Some(dump) = crate::quark_probe::QuarkProbe::capture_dump(pid) {
                    forensic_info = format!("\n\n{}", crate::quark_probe::QuarkProbe::format_dump(&dump));
                }
                crate::proc::unregister(pid);
                kill_process_group(pid);
            }
            let _ = child.start_kill();
            return Ok((
                false,
                format!(
                    "the gate's tests ({program}) did not finish within {}s and were killed. \
                     The branch is untouched and nothing was landed. A suite that hangs here \
                     stops the daemon dispatching ANY quark, so fix or exclude the hanging \
                     test before the next turn.{forensic_info}",
                    deadline.as_secs(),
                ),
            ));
        }
    };

    Ok((status.success(), format_gate_output(status.success(), &stdout, &stderr)))
}

/// SIGKILL the whole process group led by `pid` — the launcher *and* everything it
/// spawned. Best-effort: a group that has already exited is not an error.
///
/// Re-exported, not reimplemented: `hadron_lattice::sys` runs process management under the
/// same rule, and two copies of a kill is one copy that stops matching.
pub(crate) use hadron_lattice::sys::kill_process_group;


/// Verdict of the static diff audit ([`audit_branch_diff`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiffAudit {
    /// Neither auditor found anything blocking (or the branch has no diff).
    Clean,
    /// No blocking issues, though non-blocking project gate rule warnings fired.
    CleanWithWarnings(Vec<hadron_gatekeeper::InvariantViolation>),
    /// [`hadron_gatekeeper::RedTeamAuditor`] or the invariant linter rejected the diff.
    Rejected(String),
    /// The diff could not be computed, so nothing was audited. Callers must treat
    /// this as a rejection (fail closed): an audit that silently passes whenever
    /// `git diff` errors is an audit that can be skipped by breaking `git`.
    Unavailable(String),
}

impl DiffAudit {
    /// The gate's rejection reason, or `None` when clean. Every reason opens with
    /// `Merge gate rejected` and is routed to [`Landed::AuditRejected`] or
    /// [`PreGateOutcome::AuditRejected`], never as a rebase conflict.
    pub fn rejection(self) -> Option<String> {
        match self {
            DiffAudit::Clean | DiffAudit::CleanWithWarnings(_) => None,
            DiffAudit::Rejected(reason) => Some(reason),
            DiffAudit::Unavailable(err) => Some(format!(
                "Merge gate rejected: the branch diff could not be computed, so it was not \
                 audited (fail-closed).\n\n{err}"
            )),
        }
    }

    /// Non-blocking project gate rule warnings produced by [`audit_branch_diff`].
    pub fn warnings(&self) -> &[hadron_gatekeeper::InvariantViolation] {
        match self {
            DiffAudit::CleanWithWarnings(warnings) => warnings.as_slice(),
            _ => &[],
        }
    }
}

/// Format non-blocking project gate rule warnings into concise bullet lines.
pub(crate) fn format_project_rule_warning_bullets(
    warnings: &[hadron_gatekeeper::InvariantViolation],
    max_items: usize,
) -> Vec<String> {
    warnings
        .iter()
        .take(max_items)
        .map(|w| {
            format!(
                "- Rule `{}` in `{}:{}`: {}",
                w.rule_name, w.file_path, w.line_number, w.snippet
            )
        })
        .collect()
}

/// Which git diff scope [`audit_diff_with_scope`] inspects (SSOT in `hadron_forge::git`).
pub use hadron_forge::git::DiffScope;

/// Structured result of [`audit_diff_with_scope`], preserving the typed
/// [`hadron_gatekeeper::DiffAuditReport`] alongside fail-closed error states.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StructuredDiffAudit {
    /// Audit completed and produced a typed [`hadron_gatekeeper::DiffAuditReport`].
    Report(hadron_gatekeeper::DiffAuditReport),
    /// Project rules failed to load or compile before a report could be produced.
    RuleError(String),
    /// The git diff could not be computed or a ref failed safety validation (fail closed).
    Unavailable(String),
}

fn audit_diff_text_for_repo_structured(
    repo: &Path,
    diff: &str,
    include_liveness: bool,
) -> StructuredDiffAudit {
    match hadron_gatekeeper::audit_diff_report_for_repo(repo, diff, "Merge gate") {
        Ok(mut report) => {
            if include_liveness {
                report.liveness = Some(hadron_gatekeeper::audit_diff_liveness(
                    repo,
                    diff,
                    Some(&hadron_forge::ast_symbols::ast_reference_lines),
                ));
            }
            StructuredDiffAudit::Report(report)
        }
        Err(reason) => StructuredDiffAudit::RuleError(reason),
    }
}

/// Run the static diff audit over `scope` in `repo` via
/// [`hadron_gatekeeper::audit_diff_report_for_repo`], enforcing built-in guards and
/// `.hadron/rules.json` and failing closed when the diff cannot be computed.
pub fn audit_diff_with_scope(repo: &Path, scope: &DiffScope) -> StructuredDiffAudit {
    audit_diff_with_scope_with_liveness(repo, scope, false)
}

/// Run [`audit_diff_with_scope`] with optional opt-in Rule 1 liveness analysis
/// (`hadron_gatekeeper::audit_diff_liveness` using Tree-sitter caller detection).
///
/// The diff itself comes from [`hadron_forge::git::collect_scoped_diff`], which rejects
/// unsafe refs and fails closed on any git error.
pub fn audit_diff_with_scope_with_liveness(
    repo: &Path,
    scope: &DiffScope,
    include_liveness: bool,
) -> StructuredDiffAudit {
    match hadron_forge::git::collect_scoped_diff(repo, scope) {
        Ok(diff) => audit_diff_text_for_repo_structured(repo, &diff, include_liveness),
        Err(e) => StructuredDiffAudit::Unavailable(format!("{} audit failed: {e}", scope.describe())),
    }
}

/// The single static diff audit, shared by the pre-gate (before tests), every
/// [`MergeStrategy`] land path, and `hadron-gluon audit-diff`: audits
/// `git diff <base>...<head>` in `repo` via [`hadron_gatekeeper::audit_diff_report_for_repo`],
/// enforcing both built-in guards and `.hadron/rules.json`, and failing closed when the
/// diff or rules cannot be loaded — including when `base` or `head` is not a
/// [`hadron_gatekeeper::is_safe_git_ref`] (`--output=<path>` would make `git diff` write a
/// file instead of auditing anything).
pub fn audit_branch_diff(repo: &Path, base: &str, head: &str) -> DiffAudit {
    let scope = DiffScope::Range {
        base: base.to_string(),
        head: head.to_string(),
    };
    match audit_diff_with_scope(repo, &scope) {
        StructuredDiffAudit::Report(report) => {
            if let Some(reason) = report.rejection("Merge gate") {
                DiffAudit::Rejected(reason)
            } else if report.warnings.is_empty() {
                DiffAudit::Clean
            } else {
                DiffAudit::CleanWithWarnings(report.warnings)
            }
        }
        StructuredDiffAudit::RuleError(reason) => DiffAudit::Rejected(reason),
        StructuredDiffAudit::Unavailable(err) => DiffAudit::Unavailable(err),
    }
}

/// Pre-landing audit of `wt.branch` against `base`; `Some(reason)` rejects.
///
/// Runs twice per gate on purpose (Rule 4): once in `run_pre_gate` before the test
/// suite, so a rejection costs milliseconds instead of a full workspace test run,
/// and again in every land path, because `land` may rebase onto a `base` that moved.
pub(crate) fn audit_pre_land_diff(wt: &Worktree, base: &str) -> Option<String> {
    audit_branch_diff(&wt.path, base, &wt.branch).rejection()
}

/// Aggregate libtest totals of one gate run.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct GateTotals {
    pub passed: usize,
    pub failed: usize,
    pub ignored: usize,
}

/// Running libtest tally over a WHOLE gate run, fed line by line.
///
/// Exists because the output the gate keeps is a 4 KB tail ([`TAIL_BYTES`]): a
/// `cargo test --workspace` tail only holds the LAST test binary's `test result:`
/// line, so counting from it recorded `304 passed` (one crate) for a ~2265-test
/// workspace. Fed from the streaming sink, it sees every binary's summary.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GateTestTally {
    /// `None` until a `test result:` line is seen — "no summary" is not "0 passed".
    totals: Option<GateTotals>,
    failures: Vec<String>,
}

impl GateTestTally {
    /// Fold one output line in (non-libtest lines are ignored).
    pub fn observe_line(&mut self, line: &str) {
        use hadron_lattice::wire::{parse_cargo_test_line, GateTestEvent, GateTestOutcome};
        match parse_cargo_test_line(line) {
            Some(GateTestEvent::Summary { passed, failed, ignored }) => {
                let t = self.totals.get_or_insert_with(GateTotals::default);
                t.passed += passed;
                t.failed += failed;
                t.ignored += ignored;
            }
            Some(GateTestEvent::Case { name, outcome: GateTestOutcome::Failed }) => {
                if !self.failures.contains(&name) {
                    self.failures.push(name);
                }
            }
            _ => {}
        }
    }

    /// Tally a complete (or tail-only) block of output.
    pub fn from_output(text: &str) -> Self {
        let mut tally = Self::default();
        text.lines().for_each(|l| tally.observe_line(l));
        tally
    }

    /// Summed totals, or `None` when no `test result:` line was seen.
    pub fn totals(&self) -> Option<GateTotals> {
        self.totals
    }

    /// Names of failed test cases, first-seen order, deduplicated.
    pub fn failures(&self) -> &[String] {
        &self.failures
    }
}

fn validate_git_refs(op: &str, refs: &[&str]) -> anyhow::Result<()> {
    if let Some(bad) = refs
        .iter()
        .copied()
        .find(|r| !hadron_gatekeeper::is_safe_git_ref(r))
    {
        anyhow::bail!("refusing unsafe git ref for {op}: {bad:?}");
    }
    Ok(())
}

/// Land `wt.branch` on `base` in the parent repo.
///
/// **`--ff-only`, never a merge commit.** The gate's whole value is that the
/// default branch only ever contains tested, approved, linear work; a merge commit
/// would let two individually-green branches combine into something nobody ran. If
/// `base` has moved, the branch is rebased onto it — in the quark's own worktree,
/// so the parent checkout is never touched — and the fast-forward is retried.
///
/// A conflicting rebase is aborted and reported. Nothing is deleted: the branch
/// still points at exactly the commits the quark made.
pub fn land(repo_root: &Path, wt: &Worktree, base: &str) -> anyhow::Result<Landed> {
    validate_git_refs("land", &[&wt.branch, base])?;

    // Every commit already on `base`. `--ff-only` succeeds here ("Already up to
    // date") and would report a merge that never happened — the case a branch is in
    // after `sync` replayed it onto a `base` that had already absorbed its work.
    if git(repo_root, &["merge-base", "--is-ancestor", &wt.branch, base]).is_ok() {
        return Ok(Landed::AlreadyLanded);
    }

    if let Some(reason) = audit_pre_land_diff(wt, base) {
        return Ok(Landed::AuditRejected(reason));
    }

    if let Ok(()) = ff_only(repo_root, &wt.branch) {
        return Ok(Landed::FastForward);
    }

    // `base` moved under us. Rebase the quark's branch onto it, in the quark's tree.
    if let Err(e) = git(&wt.path, &["rebase", base]) {
        // Attempt AST-aware rebase healing (matching `sync`) before aborting.
        if !matches!(ast_healer::heal_rebase_conflicts(&wt.path), Ok(true)) {
            // Leave no half-rebase behind for the next turn to trip over.
            let _ = git(&wt.path, &["rebase", "--abort"]);
            return Ok(Landed::Conflicted(format!("{e:#}")));
        }
    }

    ff_only(repo_root, &wt.branch)?;
    Ok(Landed::RebasedThenFastForward)
}

/// Land `wt.branch` on `base` in the parent repo using the specified strategy.
pub fn land_with_strategy(
    repo_root: &Path,
    wt: &Worktree,
    base: &str,
    strategy: MergeStrategy,
) -> anyhow::Result<Landed> {
    match strategy {
        MergeStrategy::FastForward => land(repo_root, wt, base),
        MergeStrategy::Squash => land_squash(repo_root, wt, base),
        MergeStrategy::GitHubPr => land_github_pr(repo_root, wt, base),
    }
}

fn land_squash(repo_root: &Path, wt: &Worktree, base: &str) -> anyhow::Result<Landed> {
    validate_git_refs("land_squash", &[&wt.branch, base])?;
    if git(repo_root, &["merge-base", "--is-ancestor", &wt.branch, base]).is_ok() {
        return Ok(Landed::AlreadyLanded);
    }
    if let Some(reason) = audit_pre_land_diff(wt, base) {
        return Ok(Landed::AuditRejected(reason));
    }
    if let Err(e) = git(&wt.path, &["rebase", base]) {
        if !matches!(ast_healer::heal_rebase_conflicts(&wt.path), Ok(true)) {
            let _ = git(&wt.path, &["rebase", "--abort"]);
            return Ok(Landed::Conflicted(format!("{e:#}")));
        }
    }
    let commit_msg = format!("squash: merge branch '{}' into '{}'", wt.branch, base);
    git(repo_root, &["merge", "--squash", &wt.branch])?;
    git(repo_root, &["commit", "-m", &commit_msg])?;
    Ok(Landed::SquashAndMerge)
}

fn land_github_pr(_repo_root: &Path, wt: &Worktree, base: &str) -> anyhow::Result<Landed> {
    validate_git_refs("land_github_pr", &[&wt.branch, base])?;
    if let Some(reason) = audit_pre_land_diff(wt, base) {
        return Ok(Landed::AuditRejected(reason));
    }
    if !has_remote(&wt.path) {
        return Ok(Landed::GitHubPrOpened(format!("No remote origin configured for branch {}", wt.branch)));
    }
    git(&wt.path, &["push", "-u", "origin", &wt.branch])?;
    let pr_url = match git_ok(&wt.path, &["config", "--get", "remote.origin.url"]) {
        Ok(Some(url)) => format!("Branch {} pushed to origin ({url})", wt.branch),
        _ => format!("Pushed branch {} to origin", wt.branch),
    };
    Ok(Landed::GitHubPrOpened(pr_url))
}

/// Bring `wt`'s branch up to date with `base` **before** the gate tests it.
///
/// **Why before, and not only inside [`land`].** The gate used to test the branch
/// exactly as the quark left it and rebase only after the tests passed. Two things
/// fell out of that order, both observed live:
///
/// - A branch cut *before* a fix landed on `base` was tested WITHOUT that fix, so it
///   was reported red on every retry and could never heal: the fix was on `base` and
///   the branch was never shown it. (`quark/acp-agy/01KYC48…` burned two identical
///   gate cycles on a `mod nucleus is private` error already fixed on `main`.)
/// - The reverse: a rebase inside `land` produced a tree nobody had run, while
///   `Landed::RebasedThenFastForward`'s message told the human it had been
///   "re-tested first". Rebasing first is what makes that sentence true.
///
/// Result of dry-running a rebase or merge against a base branch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RebasePreview {
    /// Already up-to-date with base branch.
    AlreadyUpToDate,
    /// Can rebase or fast-forward cleanly onto base.
    Clean {
        commits_ahead: usize,
        commits_behind: usize,
    },
    /// Conflicts detected when dry-running rebase against base.
    Conflicts {
        conflicting_files: Vec<String>,
        details: String,
    },
}

/// Dry-run rebase inspection of `wt_path` against `base` using `git merge-tree`.
/// Leaves zero repository state behind and produces no file modifications.
pub fn preview_rebase(wt_path: &Path, base: &str) -> RebasePreview {
    if !hadron_gatekeeper::is_safe_git_ref(base) {
        return RebasePreview::Conflicts {
            conflicting_files: Vec::new(),
            details: format!("refusing unsafe git ref for preview_rebase: {base:?}"),
        };
    }
    // 1. Base is already an ancestor of HEAD
    if git(wt_path, &["merge-base", "--is-ancestor", base, "HEAD"]).is_ok() {
        return RebasePreview::AlreadyUpToDate;
    }

    // 2. Count commits ahead and behind
    let commits_ahead = git(wt_path, &["rev-list", "--count", &format!("{base}..HEAD")])
        .ok()
        .and_then(|s| s.trim().parse::<usize>().ok())
        .unwrap_or(0);
    let commits_behind = git(wt_path, &["rev-list", "--count", &format!("HEAD..{base}")])
        .ok()
        .and_then(|s| s.trim().parse::<usize>().ok())
        .unwrap_or(0);

    // 3. Dry-run merge check via git merge-tree --write-tree
    match git(wt_path, &["merge-tree", "--write-tree", base, "HEAD"]) {
        Ok(_) => RebasePreview::Clean {
            commits_ahead,
            commits_behind,
        },
        Err(e) => {
            let err_str = e.to_string();
            let mut conflicting_files = Vec::new();
            for line in err_str.lines() {
                if let Some(rest) = line.strip_prefix("CONFLICT (content): Merge conflict in ") {
                    conflicting_files.push(rest.trim().to_string());
                } else if line.contains("CONFLICT") {
                    conflicting_files.push(line.trim().to_string());
                }
            }
            conflicting_files.sort();
            conflicting_files.dedup();
            RebasePreview::Conflicts {
                conflicting_files,
                details: err_str,
            }
        }
    }
}

/// A conflict is aborted and reported — a machine must not guess at a resolution —
/// and nothing is ever deleted: the branch still points at the quark's own commits.
pub fn sync(wt: &Worktree, base: &str) -> Synced {
    if let Err(e) = validate_git_refs("sync", &[base]) {
        return Synced::Conflicted(e.to_string());
    }
    // `base` is already an ancestor of the branch ⇒ it has not moved under us.
    if git(&wt.path, &["merge-base", "--is-ancestor", base, "HEAD"]).is_ok() {
        return Synced::AlreadyCurrent;
    }
    if let Err(e) = git(&wt.path, &["rebase", base]) {
        // Attempt AST-aware rebase healing before aborting
        if let Ok(true) = ast_healer::heal_rebase_conflicts(&wt.path) {
            return Synced::Rebased;
        }
        // Leave no half-rebase behind for the next turn to trip over.
        let _ = git(&wt.path, &["rebase", "--abort"]);
        return Synced::Conflicted(format!("{e:#}"));
    }
    Synced::Rebased
}

/// Discard local uncommitted changes to `Cargo.lock` in `repo_root` ONLY if
/// `Cargo.lock` is the only modified file. `Cargo.lock` is derived from workspace
/// `Cargo.toml`s and local rust-analyzer/cargo execution frequently mutates it in the
/// target checkout, blocking fast-forward merges.
pub fn discard_local_lockfile_drift(repo_root: &Path) {
    if let Ok(Some(status)) = git_ok(repo_root, &["status", "--porcelain"]) {
        let lines: Vec<&str> = status
            .lines()
            .map(|l| l.trim())
            .filter(|l| !l.is_empty() && !l.ends_with(".hadron") && !l.contains(".hadron/"))
            .collect();
        if lines.len() == 1 {
            let path_part = lines[0].split_whitespace().last().unwrap_or("");
            if path_part == "Cargo.lock" {
                if git(repo_root, &["checkout", "HEAD", "--", "Cargo.lock"]).is_err() {
                    let _ = std::fs::remove_file(repo_root.join("Cargo.lock"));
                }
            }
        }
    }
}

fn ff_only(repo_root: &Path, branch: &str) -> anyhow::Result<()> {
    validate_git_refs("ff_only", &[branch])?;
    discard_local_lockfile_drift(repo_root);
    git(repo_root, &["merge", "--ff-only", branch])?;
    Ok(())
}

/// Result of an atomic multi-branch coupled merge gate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CoupledLanded {
    /// All branches combined cleanly and landed on base.
    Landed {
        total_branches: usize,
        strategy: MergeStrategy,
    },
    /// A branch could not be integrated due to merge/rebase conflict.
    Conflicted {
        failing_branch: String,
        details: String,
    },
    /// The combined test suite failed on the integrated tree.
    TestsFailed {
        output_tail: String,
    },
}

/// Atomically gate and land multiple coupled branches together.
///
/// 1. Creates a temporary integration branch off `base`.
/// 2. Merges all constituent branches sequentially onto the staging branch.
/// 3. Executes workspace tests on the combined tree.
/// 4. Fast-forwards `base` to the integration branch if green, and deletes the temporary ref.
pub async fn land_coupled_branches(
    repo_root: &Path,
    branches: &[&str],
    base: &str,
    runner: &dyn MergeRunner,
    strategy: MergeStrategy,
) -> anyhow::Result<CoupledLanded> {
    if branches.is_empty() {
        return Ok(CoupledLanded::Landed {
            total_branches: 0,
            strategy,
        });
    }
    validate_git_refs("land_coupled_branches", &[base])?;
    validate_git_refs("land_coupled_branches", branches)?;

    let staging_tag = ulid::Ulid::new().to_string();
    let staging_branch = format!("quark/staging-coupled-{staging_tag}");

    // Validate UTF-8 staging path before creating branches or directories.
    let staging_path = std::env::temp_dir().join(format!("hadron-staging-{staging_tag}"));
    let staging_path_str = staging_path.to_str().ok_or_else(|| {
        anyhow::anyhow!("staging worktree path is not valid UTF-8: {}", staging_path.display())
    })?;

    // Create staging branch off base
    git(repo_root, &["branch", &staging_branch, base])?;

    // Create a temporary staging worktree directory
    let _ = std::fs::create_dir_all(&staging_path);

    if let Err(e) = git(
        repo_root,
        &["worktree", "add", "-q", staging_path_str, &staging_branch],
    ) {
        let _ = git(repo_root, &["branch", "-D", &staging_branch]);
        let _ = std::fs::remove_dir_all(&staging_path);
        return Err(anyhow::anyhow!("failed to create staging worktree: {e:#}"));
    }

    // Merge each branch sequentially
    for branch in branches {
        if let Err(e) = git(&staging_path, &["merge", "--no-edit", branch]) {
            // Abort merge, cleanup worktree and branch
            let _ = git(&staging_path, &["merge", "--abort"]);
            let _ = git(repo_root, &["worktree", "remove", "-f", staging_path_str]);
            let _ = git(repo_root, &["branch", "-D", &staging_branch]);
            let _ = std::fs::remove_dir_all(&staging_path);
            return Ok(CoupledLanded::Conflicted {
                failing_branch: branch.to_string(),
                details: format!("{e:#}"),
            });
        }
    }

    // Run tests on the combined tree
    let wt = Worktree {
        quark: hadron_lattice::QuarkId::new("coupled-gate"),
        path: staging_path.clone(),
        branch: staging_branch.clone(),
    };

    let (tests_passed, out) = runner.tests(&wt).await?;

    // Remove worktree
    let _ = git(repo_root, &["worktree", "remove", "-f", staging_path_str]);
    let _ = std::fs::remove_dir_all(&staging_path);

    if !tests_passed {
        let _ = git(repo_root, &["branch", "-D", &staging_branch]);
        return Ok(CoupledLanded::TestsFailed { output_tail: out });
    }

    // Atomically land staging branch onto base
    let land_res = match strategy {
        MergeStrategy::FastForward => {
            ff_only(repo_root, &staging_branch)
        }
        MergeStrategy::Squash => {
            let commit_msg = format!("squash: coupled merge of {} branches into '{}'", branches.len(), base);
            git(repo_root, &["merge", "--squash", &staging_branch])?;
            git(repo_root, &["commit", "-m", &commit_msg])?;
            Ok(())
        }
        MergeStrategy::GitHubPr => {
            ff_only(repo_root, &staging_branch)
        }
    };

    let _ = git(repo_root, &["branch", "-D", &staging_branch]);

    land_res?;
    Ok(CoupledLanded::Landed {
        total_branches: branches.len(),
        strategy,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::worktree::{self, tests::git_repo};
    use hadron_lattice::QuarkId;

    fn q(id: &str) -> QuarkId {
        QuarkId::new(id)
    }

    #[test]
    fn has_remote_is_false_for_a_bare_local_repo() {
        let repo = git_repo();
        assert!(!has_remote(repo.path()), "a fresh local repo has no remote");
    }

    /// The live path today: no remote, so a completed branch is fast-forwarded onto
    /// the default branch locally, and history stays linear.
    #[test]
    fn land_ff_merges_locally_when_there_is_no_remote() {
        let repo = git_repo();
        let wt = worktree::ensure(repo.path(), &q("opus"), "01AAA").unwrap();
        std::fs::write(wt.path.join("a.txt"), "work\n").unwrap();
        let sha = worktree::commit_turn(&wt, "opus: did the work").unwrap().unwrap();

        assert_eq!(land(repo.path(), &wt, "main").unwrap(), Landed::FastForward);

        // main now IS the quark's commit — a fast-forward, so history is linear.
        assert_eq!(git(repo.path(), &["rev-parse", "main"]).unwrap(), sha);
        assert!(repo.path().join("a.txt").exists(), "the work reached the human's tree");
        let merges = git(repo.path(), &["log", "--merges", "--oneline"]).unwrap();
        assert!(merges.is_empty(), "no merge commit: {merges}");
    }

    /// The COMMON case under concurrency: a sibling landed first, so `main` moved and
    /// `--ff-only` refuses. The gate rebases onto the new `main` and retries — it does
    /// NOT fall back to a merge commit, and it does not lose the quark's work.
    #[test]
    fn land_rebases_and_retries_when_the_default_branch_moved() {
        let repo = git_repo();
        let wt = worktree::ensure(repo.path(), &q("opus"), "01AAA").unwrap();
        std::fs::write(wt.path.join("a.txt"), "opus work\n").unwrap();
        worktree::commit_turn(&wt, "opus: work").unwrap().unwrap();

        // A sibling lands on main first (a different file — no conflict).
        std::fs::write(repo.path().join("sibling.txt"), "agy work\n").unwrap();
        git(repo.path(), &["add", "-A"]).unwrap();
        git(repo.path(), &["commit", "-q", "-m", "agy: landed first"]).unwrap();

        assert_eq!(
            land(repo.path(), &wt, "main").unwrap(),
            Landed::RebasedThenFastForward,
            "a plain --ff-only would have failed here"
        );

        // Both quarks' work is on main, and history is still linear.
        assert!(repo.path().join("a.txt").exists());
        assert!(repo.path().join("sibling.txt").exists());
        assert!(git(repo.path(), &["log", "--merges", "--oneline"]).unwrap().is_empty());
    }

    /// **The reason `sync` exists.** A branch cut before a fix landed on `base` must
    /// be shown that fix BEFORE the gate tests it — otherwise it is tested against a
    /// tree that no longer exists, reported red, and can never heal itself: the fix is
    /// on `base` and the branch is never given it. Live cost: two identical gate cycles
    /// on `quark/acp-agy/01KYC48…` for an error `main` had already fixed.
    #[test]
    fn sync_replays_the_branch_onto_a_base_that_moved_so_the_tests_see_the_fix() {
        let repo = git_repo();
        let wt = worktree::ensure(repo.path(), &q("opus"), "01AAA").unwrap();
        std::fs::write(wt.path.join("a.txt"), "opus work\n").unwrap();
        worktree::commit_turn(&wt, "opus: work").unwrap().unwrap();

        // The fix lands on main AFTER the branch was cut.
        std::fs::write(repo.path().join("fix.txt"), "the fix\n").unwrap();
        git(repo.path(), &["add", "-A"]).unwrap();
        git(repo.path(), &["commit", "-q", "-m", "the fix"]).unwrap();
        assert!(!wt.path.join("fix.txt").exists(), "the branch cannot see it yet");

        assert_eq!(sync(&wt, "main"), Synced::Rebased);
        assert!(wt.path.join("fix.txt").exists(), "the gate now tests the fixed tree");
        assert!(wt.path.join("a.txt").exists(), "and the quark's own work survives");
    }

    /// `base` has not moved: no rebase, no churn, and the branch is left alone.
    #[test]
    fn sync_is_a_no_op_when_the_base_has_not_moved() {
        let repo = git_repo();
        let wt = worktree::ensure(repo.path(), &q("opus"), "01AAA").unwrap();
        std::fs::write(wt.path.join("a.txt"), "opus work\n").unwrap();
        let sha = worktree::commit_turn(&wt, "opus: work").unwrap().unwrap();

        assert_eq!(sync(&wt, "main"), Synced::AlreadyCurrent);
        assert_eq!(worktree::head(&wt.path).unwrap(), sha, "no commits were rewritten");
    }

    /// The work reached `base` by another route (someone cherry-picked it forward).
    /// The rebase empties the branch, and `land` must say so instead of reporting a
    /// fast-forward that never happened — `--ff-only` succeeds here ("Already up to
    /// date"), so without this the gate reports a merge it did not perform.
    #[test]
    fn a_branch_whose_work_already_landed_syncs_empty_and_lands_as_a_no_op() {
        let repo = git_repo();
        let wt = worktree::ensure(repo.path(), &q("opus"), "01AAA").unwrap();
        std::fs::write(wt.path.join("a.txt"), "opus work\n").unwrap();
        let sha = worktree::commit_turn(&wt, "opus: work").unwrap().unwrap();

        // main moves on its own AND absorbs the same patch by cherry-pick, so the
        // copy on main is a different commit carrying an identical diff.
        std::fs::write(repo.path().join("other.txt"), "meanwhile\n").unwrap();
        git(repo.path(), &["add", "-A"]).unwrap();
        git(repo.path(), &["commit", "-q", "-m", "meanwhile, on main"]).unwrap();
        git(repo.path(), &["cherry-pick", &sha]).unwrap();
        assert_ne!(
            git(repo.path(), &["rev-parse", "main"]).unwrap(),
            sha,
            "the copy on main must be a DIFFERENT commit, or this proves nothing"
        );

        assert_eq!(sync(&wt, "main"), Synced::Rebased);
        assert_eq!(
            worktree::commits_ahead(&wt, "main").unwrap(),
            0,
            "the rebase drops a patch already upstream"
        );
        assert_eq!(land(repo.path(), &wt, "main").unwrap(), Landed::AlreadyLanded);
    }

    #[test]
    fn land_with_strategy_squash_collapses_commits() {
        let repo = git_repo();
        let wt = worktree::ensure(repo.path(), &q("opus"), "01AAA").unwrap();
        std::fs::write(wt.path.join("a.txt"), "commit 1\n").unwrap();
        worktree::commit_turn(&wt, "opus: commit 1").unwrap();
        std::fs::write(wt.path.join("b.txt"), "commit 2\n").unwrap();
        worktree::commit_turn(&wt, "opus: commit 2").unwrap();

        let landed = land_with_strategy(repo.path(), &wt, "main", hadron_lattice::MergeStrategy::Squash).unwrap();
        assert_eq!(landed, Landed::SquashAndMerge);

        let log = git(repo.path(), &["log", "--oneline", "main"]).unwrap();
        assert!(log.contains("squash: merge branch"));
    }

    #[test]
    fn land_with_strategy_github_pr_mirrors_branch() {
        let repo = git_repo();
        let wt = worktree::ensure(repo.path(), &q("opus"), "01AAA").unwrap();
        std::fs::write(wt.path.join("a.txt"), "commit 1\n").unwrap();
        worktree::commit_turn(&wt, "opus: commit 1").unwrap();

        let landed = land_with_strategy(repo.path(), &wt, "main", hadron_lattice::MergeStrategy::GitHubPr).unwrap();
        assert!(matches!(landed, Landed::GitHubPrOpened(_)));
    }

    /// A rebase a machine must not resolve. Report it; preserve the branch.
    #[test]
    fn sync_reports_a_conflict_and_leaves_no_half_rebase() {
        let repo = git_repo();
        let wt = worktree::ensure(repo.path(), &q("opus"), "01AAA").unwrap();
        std::fs::write(wt.path.join("f.txt"), "opus version\n").unwrap();
        let sha = worktree::commit_turn(&wt, "opus: edit f").unwrap().unwrap();

        std::fs::write(repo.path().join("f.txt"), "human version\n").unwrap();
        git(repo.path(), &["add", "-A"]).unwrap();
        git(repo.path(), &["commit", "-q", "-m", "human: edit f"]).unwrap();

        assert!(matches!(sync(&wt, "main"), Synced::Conflicted(_)));
        assert_eq!(worktree::head(&wt.path).unwrap(), sha, "the branch is untouched");
        let gitdir = crate::snapshot::git_dir(&wt.path).unwrap();
        assert!(!gitdir.join("rebase-merge").exists(), "no half-rebase left behind");
        assert!(!gitdir.join("rebase-apply").exists(), "no half-rebase left behind");
    }

    /// A rebase a machine must not resolve. Report it; preserve the branch.
    #[test]
    fn a_conflicting_rebase_is_reported_and_the_branch_is_preserved() {
        let repo = git_repo();
        let wt = worktree::ensure(repo.path(), &q("opus"), "01AAA").unwrap();
        std::fs::write(wt.path.join("f.txt"), "opus version\n").unwrap();
        let sha = worktree::commit_turn(&wt, "opus: edit f").unwrap().unwrap();

        // main edits the SAME file, differently.
        std::fs::write(repo.path().join("f.txt"), "human version\n").unwrap();
        git(repo.path(), &["add", "-A"]).unwrap();
        git(repo.path(), &["commit", "-q", "-m", "human: edit f"]).unwrap();

        let landed = land(repo.path(), &wt, "main").unwrap();
        assert!(matches!(landed, Landed::Conflicted(_)), "got {landed:?}");

        // NOTHING was destroyed: the branch still points at the quark's commit, and
        // the tree is not left mid-rebase.
        assert_eq!(git(repo.path(), &["rev-parse", "quark/opus/01AAA"]).unwrap(), sha);
        // The worktree's real git dir — NOT `<path>/.git`, which in a linked worktree
        // is a file, so joining onto it would make this assertion vacuously true.
        let gitdir = crate::snapshot::git_dir(&wt.path).unwrap();
        assert!(!gitdir.join("rebase-merge").exists(), "no half-rebase left behind");
        assert!(!gitdir.join("rebase-apply").exists(), "no half-rebase left behind");
        // And the human's own file is untouched.
        assert_eq!(
            std::fs::read_to_string(repo.path().join("f.txt")).unwrap(),
            "human version\n"
        );
    }

    /// The gate's tests run **in the quark's worktree** — not in the daemon's cwd,
    /// and not in the human's checkout. Proven with a command that reports where it
    /// ran, so no real `cargo test` is spawned (that would recurse into this suite).
    #[tokio::test]
    async fn the_gate_runs_its_tests_inside_the_quarks_worktree() {
        let repo = git_repo();
        let wt = worktree::ensure(repo.path(), &q("opus"), "01AAA").unwrap();

        #[cfg(windows)]
        let (passed, out) = run_tests_with(&wt, "cmd", &["/C", "cd"]).await.unwrap();
        #[cfg(not(windows))]
        let (passed, out) = run_tests_with(&wt, "pwd", &[]).await.unwrap();
        assert!(passed);
        let ran_in = std::path::PathBuf::from(out.trim());
        assert_eq!(
            hadron_lattice::sys::paths::canonicalize(&ran_in).unwrap(),
            hadron_lattice::sys::paths::canonicalize(&wt.path).unwrap(),
            "the gate must test the quark's branch, in the quark's tree"
        );
    }

    /// **The gate's cost.** A quark's worktree has no `target/` of its own, so without
    /// this the first `cargo test` in each quark's tree is a full cold build of the
    /// workspace — minutes each, and a duplicate 41 GB artifact tree per quark. The gate
    /// must point every worktree at the MAIN checkout's `target/`, or the enforcement it
    /// exists to provide costs more than it is worth.
    ///
    /// Asserted by having "the tests" print the variable, so no real cargo is spawned.
    #[tokio::test]
    async fn the_gate_reuses_the_main_checkouts_target_dir() {
        let repo = git_repo();
        let wt = worktree::ensure(repo.path(), &q("opus"), "01AAA").unwrap();
        // Both sides get canonicalized, so the dir has to exist to be resolved.
        std::fs::create_dir_all(repo.path().join("target")).unwrap();

        #[cfg(windows)]
        let (passed, out) = run_tests_with(&wt, "cmd", &["/C", "echo %CARGO_TARGET_DIR%"])
            .await
            .unwrap();
        #[cfg(not(windows))]
        let (passed, out) = run_tests_with(&wt, "sh", &["-c", "echo $CARGO_TARGET_DIR"])
            .await
            .unwrap();
        assert!(passed);

        let got = std::path::PathBuf::from(out.trim());
        assert_eq!(
            hadron_lattice::sys::paths::canonicalize(&got).unwrap(),
            hadron_lattice::sys::paths::canonicalize(&repo.path().join("target")).unwrap(),
            "the gate must build into the main checkout's target, not the worktree's"
        );
        // And emphatically NOT the worktree's own (cold, duplicated) target dir.
        assert_ne!(got, wt.path.join("target"));
    }

    /// **A hung suite must not wedge the daemon.** The gate runs a command chosen from
    /// the *target project's* manifest, on the dispatch path and ahead of every field
    /// append — so a suite that never returns stops the daemon dispatching anything at
    /// all, with no event written to point at. Measured live: a project whose own
    /// `cargo test` spun forever kept a daemon silent for hours.
    ///
    /// Two claims, and the second is the one that costs real machines: the gate gives
    /// up, and it kills the whole process TREE. `cargo test` is a launcher — killing
    /// only the launcher orphans the test binary, which is the process that was still
    /// burning CPU long after the daemon stopped waiting for it.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_hung_suite_is_cut_at_the_deadline_and_its_whole_tree_killed() {
        let repo = git_repo();
        let wt = worktree::ensure(repo.path(), &q("opus"), "01AAA").unwrap();
        let marker = wt.path.join("still-alive");

        // A launcher that outlives nothing of its own but spawns a grandchild which
        // keeps touching a file — the shape of `cargo test` and its test binary.
        let script = format!(
            "sh -c 'while true; do date +%s%N > {}; sleep 0.05; done' & wait",
            marker.display()
        );
        let (passed, out) = run_tests_within(
            &wt,
            "sh",
            &["-c", &script],
            std::time::Duration::from_millis(400),
        )
        .await
        .unwrap();

        assert!(!passed, "a suite that never finishes is red, not green");
        assert!(
            out.contains("did not finish within"),
            "the human is told what happened: {out}"
        );

        // The grandchild must be dead: the marker stops moving.
        let first = std::fs::read_to_string(&marker).unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(400)).await;
        let second = std::fs::read_to_string(&marker).unwrap();
        assert_eq!(
            first, second,
            "the grandchild outlived the deadline — killing only the launcher orphans it"
        );
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn a_hung_suite_is_cut_at_the_deadline_on_windows() {
        let repo = git_repo();
        let wt = worktree::ensure(repo.path(), &q("opus"), "01AAA").unwrap();

        let (passed, out) = run_tests_within(
            &wt,
            "ping",
            &["-n", "31", "127.0.0.1"],
            std::time::Duration::from_millis(400),
        )
        .await
        .unwrap();

        assert!(!passed, "a suite that never finishes is red, not green");
        assert!(
            out.contains("did not finish within"),
            "the human is told what happened: {out}"
        );
    }

    #[test]
    fn gate_command_wraps_wsl_trees_in_nice_ionice_only_when_low_priority() {
        let wsl = Path::new(r"\\wsl.localhost\Ubuntu\home\u\repo");
        let (prog, low) = gate_command(wsl, "/bin/cargo", &["test", "--workspace"], true);
        assert_eq!(prog, "wsl.exe");
        assert_eq!(&low[0..5], ["-d", "Ubuntu", "--cd", "/home/u/repo", "--exec"]);
        // Off-Windows `resolve_wsl_program_path` echoes its input, so both tools "resolve".
        // On Windows without an `Ubuntu` distro, probes return `None` and pass through directly.
        #[cfg(not(windows))]
        assert_eq!(
            &low[4..],
            ["--exec", "nice", "-n", "10", "ionice", "-c3", "/bin/cargo", "test", "--workspace"]
        );
        #[cfg(windows)]
        assert!(
            low.ends_with(&[
                "/bin/cargo".to_string(),
                "test".to_string(),
                "--workspace".to_string()
            ]),
            "unexpected WSL command args: {low:?}"
        );

        let (_, plain) = gate_command(wsl, "/bin/cargo", &["test", "--workspace"], false);
        assert_eq!(&plain[4..], ["--exec", "/bin/cargo", "test", "--workspace"]);

        // A native tree is never wrapped; its priority is lowered at spawn instead.
        let (prog, args) = gate_command(Path::new("/tmp/repo"), "cargo", &["test"], true);
        assert_eq!((prog.as_str(), args), ("cargo", vec!["test".to_string()]));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn run_tests_within_streaming_delivers_live_lines_and_enforces_timeout() {
        let repo = git_repo();
        let wt = worktree::ensure(repo.path(), &q("opus"), "01STR").unwrap();

        let captured = std::sync::Arc::new(std::sync::Mutex::new(Vec::<(String, String)>::new()));
        let captured_sink = std::sync::Arc::clone(&captured);
        let sink: GateLineSink = std::sync::Arc::new(move |stream, line| {
            captured_sink
                .lock()
                .unwrap()
                .push((stream.to_string(), line.to_string()));
        });

        let (passed, tail) = run_tests_within_streaming(
            &wt,
            "sh",
            &[
                "-c",
                "echo 'test alpha ... ok'; echo 'warn stderr' >&2; echo 'test beta ... ok'",
            ],
            std::time::Duration::from_secs(5),
            Some(sink),
        )
        .await
        .unwrap();

        assert!(passed);
        assert!(tail.contains("test alpha ... ok"));
        assert!(tail.contains("warn stderr"));
        let lines = captured.lock().unwrap().clone();
        let stdout_lines: Vec<String> = lines
            .iter()
            .filter(|(s, _)| s == "stdout")
            .map(|(_, l)| l.clone())
            .collect();
        let stderr_lines: Vec<String> = lines
            .iter()
            .filter(|(s, _)| s == "stderr")
            .map(|(_, l)| l.clone())
            .collect();
        assert_eq!(stdout_lines, vec!["test alpha ... ok", "test beta ... ok"]);
        assert_eq!(stderr_lines, vec!["warn stderr"]);

        // Streaming runner must also enforce timeout + process-group kill.
        let marker = wt.path.join("stream-hung-alive");
        let hung_lines = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let hung_sink_buf = std::sync::Arc::clone(&hung_lines);
        let hung_sink: GateLineSink = std::sync::Arc::new(move |_, line| {
            hung_sink_buf.lock().unwrap().push(line.to_string());
        });
        let script = format!(
            "echo 'starting hung test'; sh -c 'while true; do date +%s%N > {}; sleep 0.05; done' & wait",
            marker.display()
        );
        let (hung_passed, hung_out) = run_tests_within_streaming(
            &wt,
            "sh",
            &["-c", &script],
            std::time::Duration::from_millis(400),
            Some(hung_sink),
        )
        .await
        .unwrap();
        assert!(!hung_passed);
        assert!(hung_out.contains("did not finish within"));
        assert!(
            hung_lines
                .lock()
                .unwrap()
                .iter()
                .any(|l| l.contains("starting hung test")),
            "line emitted before hang must reach sink live"
        );
        let first = std::fs::read_to_string(&marker).unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(400)).await;
        let second = std::fs::read_to_string(&marker).unwrap();
        assert_eq!(first, second, "grandchild must be killed on streaming timeout");
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn run_tests_within_streaming_delivers_live_lines_and_enforces_timeout_on_windows() {
        let repo = git_repo();
        let wt = worktree::ensure(repo.path(), &q("opus"), "01STR").unwrap();

        let captured = std::sync::Arc::new(std::sync::Mutex::new(Vec::<(String, String)>::new()));
        let captured_sink = std::sync::Arc::clone(&captured);
        let sink: GateLineSink = std::sync::Arc::new(move |stream, line| {
            captured_sink
                .lock()
                .unwrap()
                .push((stream.to_string(), line.to_string()));
        });

        let (passed, tail) = run_tests_within_streaming(
            &wt,
            "cmd",
            &[
                "/C",
                "echo test alpha ... ok& echo warn stderr 1>&2& echo test beta ... ok",
            ],
            std::time::Duration::from_secs(5),
            Some(sink),
        )
        .await
        .unwrap();

        assert!(passed);
        assert!(tail.contains("test alpha ... ok"), "{tail}");
        assert!(tail.contains("warn stderr"), "{tail}");
        let lines = captured.lock().unwrap().clone();
        assert!(lines.iter().any(|(s, l)| s == "stdout" && l.contains("test alpha ... ok")));
        assert!(lines.iter().any(|(s, l)| s == "stdout" && l.contains("test beta ... ok")));
        assert!(lines.iter().any(|(s, l)| s == "stderr" && l.contains("warn stderr")));

        let (hung_passed, hung_out) = run_tests_within_streaming(
            &wt,
            "ping",
            &["-n", "31", "127.0.0.1"],
            std::time::Duration::from_millis(400),
            None,
        )
        .await
        .unwrap();
        assert!(!hung_passed);
        assert!(hung_out.contains("did not finish within"), "{hung_out}");
    }

    #[tokio::test]
    async fn red_tests_are_reported_as_failure_with_their_output() {
        let repo = git_repo();
        let wt = worktree::ensure(repo.path(), &q("opus"), "01AAA").unwrap();

        #[cfg(windows)]
        let (passed, out) = run_tests_with(&wt, "cmd", &["/C", "echo boom 1>&2 & exit /b 1"])
            .await
            .unwrap();
        #[cfg(not(windows))]
        let (passed, out) = run_tests_with(&wt, "sh", &["-c", "echo boom >&2; exit 1"])
            .await
            .unwrap();
        assert!(!passed, "a nonzero exit is a red suite");
        assert!(out.contains("boom"), "the human gets the output: {out}");
    }

    #[tokio::test]
    async fn missing_test_runner_binary_returns_red_instead_of_err_so_gate_never_loops() {
        let repo = git_repo();
        let wt = worktree::ensure(repo.path(), &q("opus"), "01AAA").unwrap();

        let (passed, out) = run_tests_with(&wt, "hadron-nonexistent-test-runner-xyz", &[])
            .await
            .expect("missing test runner binary must return Ok((false, ...)), not Err");
        assert!(!passed, "missing test runner must be treated as a red gate");
        assert!(
            out.contains("failed to run the gate's tests (hadron-nonexistent-test-runner-xyz)"),
            "diagnostic must name the missing runner: {out}"
        );
    }

    #[test]
    fn combine_output_tails_preserves_stdout_failure_summary_when_stderr_is_verbose() {
        let stdout = format!(
            "{}\nfailures:\n    pty::tests::test_pty_resource_cleanup_under_load\ntest result: FAILED. 572 passed; 1 failed\n",
            "ok line\n".repeat(400)
        );
        let stderr = format!(
            "{}error: test failed, to rerun pass `-p hadron --bin hadron`\n",
            "14:37:37  chamber  pty: reader thread EOF → '/bin/bash'\n".repeat(150)
        );
        let combined = combine_output_tails(&stdout, &stderr);
        assert!(combined.len() <= TAIL_BYTES);
        assert!(
            combined.contains("pty::tests::test_pty_resource_cleanup_under_load"),
            "stdout failure summary must not be pushed out by verbose stderr logs: {combined}"
        );
        assert!(
            combined.contains("error: test failed, to rerun pass `-p hadron --bin hadron`"),
            "stderr tail must also be preserved: {combined}"
        );
    }

    #[test]
    fn detect_runner_picks_cargo_for_a_rust_manifest() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("Cargo.toml"), "[package]\nname=\"x\"").unwrap();
        assert_eq!(detect_runner(dir.path()), ("cargo", &["test", "--workspace"][..]));
    }

    #[test]
    fn detect_runner_picks_npm_for_a_package_json() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("package.json"), "{}").unwrap();
        assert_eq!(detect_runner(dir.path()), ("npm", &["test"][..]));
    }

    #[test]
    fn detect_runner_picks_pytest_for_a_pyproject() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("pyproject.toml"), "").unwrap();
        assert_eq!(detect_runner(dir.path()), ("pytest", &[][..]));
    }

    #[test]
    fn detect_runner_picks_go_test_for_a_go_mod() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("go.mod"), "module x").unwrap();
        assert_eq!(detect_runner(dir.path()), ("go", &["test", "./..."][..]));
    }

    #[test]
    fn detect_runner_defaults_to_cargo_when_no_manifest_is_recognised() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(detect_runner(dir.path()), ("cargo", &["test", "--workspace"][..]));
    }

    /// The order matters, and it used to be wrong: `package.json` was checked before
    /// `Cargo.toml`, so a Rust workspace that also carries a JS docs site would have
    /// gated on `npm test` instead of its own suite.
    #[test]
    fn detect_runner_prefers_cargo_over_a_sibling_package_json() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("Cargo.toml"), "[workspace]").unwrap();
        std::fs::write(dir.path().join("package.json"), "{}").unwrap();
        assert_eq!(detect_runner(dir.path()), ("cargo", &["test", "--workspace"][..]));
    }

    fn init_multi_crate_workspace(repo: &Path) {
        std::fs::write(
            repo.join("Cargo.toml"),
            "[workspace]\nmembers = [\"crates/hadron-lattice\", \"crates/hadron-chamber\", \"crates/hadron-leaf\"]\n",
        )
        .unwrap();
        std::fs::create_dir_all(repo.join("crates/hadron-lattice/src")).unwrap();
        std::fs::write(
            repo.join("crates/hadron-lattice/Cargo.toml"),
            "[package]\nname = \"hadron-lattice\"\nversion = \"0.1.0\"\n",
        )
        .unwrap();
        std::fs::create_dir_all(repo.join("crates/hadron-chamber/src")).unwrap();
        std::fs::write(
            repo.join("crates/hadron-chamber/Cargo.toml"),
            "[package]\nname = \"hadron\"\nversion = \"0.1.0\"\n[dependencies]\nhadron-lattice = { path = \"../hadron-lattice\" }\n",
        )
        .unwrap();
        std::fs::create_dir_all(repo.join("crates/hadron-leaf/src")).unwrap();
        std::fs::write(
            repo.join("crates/hadron-leaf/Cargo.toml"),
            "[package]\nname = \"hadron-leaf\"\nversion = \"0.1.0\"\n",
        )
        .unwrap();
        git(repo, &["add", "-A"]).unwrap();
        git(repo, &["commit", "-q", "-m", "init workspace"]).unwrap();
    }

    #[test]
    fn test_detect_affected_runner_slicing() {
        let repo = git_repo();
        init_multi_crate_workspace(repo.path());

        let wt = worktree::ensure(repo.path(), &q("opus"), "01AFF").unwrap();
        let crate_dir = wt.path.join("crates").join("hadron-chamber").join("src");
        std::fs::create_dir_all(&crate_dir).unwrap();
        std::fs::write(crate_dir.join("main.rs"), "fn main() {}\n").unwrap();
        worktree::commit_turn(&wt, "opus: touched chamber").unwrap();

        let (program, args) = detect_affected_runner(&wt.path, "main");
        assert_eq!(program, "cargo");
        assert_eq!(args, vec!["test".to_string(), "-p".to_string(), "hadron".to_string()]);
    }

    #[test]
    fn land_discards_a_locally_regenerated_cargo_lock_before_merging() {
        let repo = git_repo();
        std::fs::write(repo.path().join("Cargo.lock"), "lock v1\n").unwrap();
        git(repo.path(), &["add", "-A"]).unwrap();
        git(repo.path(), &["commit", "-q", "-m", "init Cargo.lock"]).unwrap();

        let wt = worktree::ensure(repo.path(), &q("opus"), "01AAA").unwrap();
        std::fs::write(wt.path.join("Cargo.lock"), "lock v2 by opus\n").unwrap();
        worktree::commit_turn(&wt, "opus: update Cargo.lock").unwrap().unwrap();

        // Local drift in repo_root (only Cargo.lock is dirty)
        std::fs::write(repo.path().join("Cargo.lock"), "lock v1 mutated locally\n").unwrap();

        assert_eq!(land(repo.path(), &wt, "main").unwrap(), Landed::FastForward);
        assert_eq!(
            std::fs::read_to_string(repo.path().join("Cargo.lock"))
                .unwrap()
                .replace("\r\n", "\n"),
            "lock v2 by opus\n"
        );
    }

    #[test]
    fn land_still_refuses_when_a_real_file_is_dirty_in_repo_root() {
        let repo = git_repo();
        std::fs::write(repo.path().join("Cargo.lock"), "lock v1\n").unwrap();
        std::fs::write(repo.path().join("real.txt"), "real v1\n").unwrap();
        git(repo.path(), &["add", "-A"]).unwrap();
        git(repo.path(), &["commit", "-q", "-m", "init repo"]).unwrap();

        let wt = worktree::ensure(repo.path(), &q("opus"), "01AAA").unwrap();
        std::fs::write(wt.path.join("real.txt"), "real v2 by opus\n").unwrap();
        worktree::commit_turn(&wt, "opus: work on real.txt").unwrap().unwrap();

        // Dirty real file in repo_root
        std::fs::write(repo.path().join("real.txt"), "real v1 dirty\n").unwrap();

        assert!(land(repo.path(), &wt, "main").is_err());
    }

    struct FakeCoupledRunner(bool);

    #[async_trait]
    impl MergeRunner for FakeCoupledRunner {
        async fn tests(&self, _wt: &Worktree) -> anyhow::Result<(bool, String)> {
            Ok((self.0, if self.0 { "ok".into() } else { "tests failed".into() }))
        }
        fn land(&self, repo_root: &Path, wt: &Worktree, base: &str) -> anyhow::Result<Landed> {
            land(repo_root, wt, base)
        }
    }

    #[tokio::test]
    async fn land_coupled_branches_integrates_multiple_branches_atomically() {
        let repo = git_repo();
        let wt1 = worktree::ensure(repo.path(), &q("quark1"), "01A1").unwrap();
        std::fs::write(wt1.path.join("file1.txt"), "content1\n").unwrap();
        worktree::commit_turn(&wt1, "quark1: work").unwrap();

        let wt2 = worktree::ensure(repo.path(), &q("quark2"), "01A2").unwrap();
        std::fs::write(wt2.path.join("file2.txt"), "content2\n").unwrap();
        worktree::commit_turn(&wt2, "quark2: work").unwrap();

        let runner = FakeCoupledRunner(true);
        let res = land_coupled_branches(
            repo.path(),
            &[&wt1.branch, &wt2.branch],
            "main",
            &runner,
            MergeStrategy::FastForward,
        )
        .await
        .unwrap();

        assert_eq!(
            res,
            CoupledLanded::Landed {
                total_branches: 2,
                strategy: MergeStrategy::FastForward
            }
        );
        assert!(repo.path().join("file1.txt").exists());
        assert!(repo.path().join("file2.txt").exists());
    }

    #[tokio::test]
    async fn land_coupled_branches_aborts_on_conflict() {
        let repo = git_repo();
        let wt1 = worktree::ensure(repo.path(), &q("quark1"), "01A1").unwrap();
        std::fs::write(wt1.path.join("shared.txt"), "version1\n").unwrap();
        worktree::commit_turn(&wt1, "quark1: shared").unwrap();

        let wt2 = worktree::ensure(repo.path(), &q("quark2"), "01A2").unwrap();
        std::fs::write(wt2.path.join("shared.txt"), "version2\n").unwrap();
        worktree::commit_turn(&wt2, "quark2: shared").unwrap();

        let runner = FakeCoupledRunner(true);
        let res = land_coupled_branches(
            repo.path(),
            &[&wt1.branch, &wt2.branch],
            "main",
            &runner,
            MergeStrategy::FastForward,
        )
        .await
        .unwrap();

        assert!(matches!(res, CoupledLanded::Conflicted { .. }));
        assert!(!repo.path().join("shared.txt").exists());
    }

    #[test]
    fn preview_rebase_detects_up_to_date_and_clean_states() {
        let repo = git_repo();
        let wt = worktree::ensure(repo.path(), &q("opus"), "01AAA").unwrap();

        // 1. Fresh worktree right on base -> AlreadyUpToDate
        let preview = preview_rebase(&wt.path, "main");
        assert_eq!(preview, RebasePreview::AlreadyUpToDate);

        // 2. Commit on worktree, base has not moved -> Still up to date ancestor check
        std::fs::write(wt.path.join("file.txt"), "change\n").unwrap();
        worktree::commit_turn(&wt, "opus: change").unwrap();
        let preview2 = preview_rebase(&wt.path, "main");
        assert_eq!(preview2, RebasePreview::AlreadyUpToDate);

        // 3. Move main ahead with orthogonal commit -> Clean preview
        std::fs::write(repo.path().join("other.txt"), "main commit\n").unwrap();
        let _ = git(repo.path(), &["add", "other.txt"]);
        let _ = git(repo.path(), &["commit", "-m", "main: other"]);

        let preview3 = preview_rebase(&wt.path, "main");
        match preview3 {
            RebasePreview::Clean { commits_ahead, commits_behind } => {
                assert_eq!(commits_ahead, 1);
                assert_eq!(commits_behind, 1);
            }
            _ => panic!("Expected RebasePreview::Clean, got {:?}", preview3),
        }
    }

    #[test]
    fn detect_affected_runner_includes_transitive_downstream_dependents() {
        let repo = git_repo();
        let base = worktree::default_branch(repo.path());
        init_multi_crate_workspace(repo.path());

        let wt = worktree::ensure(repo.path(), &q("tia-quark"), "01TIA").unwrap();
        let crate_dir = wt.path.join("crates").join("hadron-lattice").join("src");
        std::fs::create_dir_all(&crate_dir).unwrap();
        std::fs::write(crate_dir.join("nucleus.rs"), "pub fn fact() {}\n").unwrap();
        worktree::commit_turn(&wt, "tia-quark: nucleus fact").unwrap();

        let (prog, args) = detect_affected_runner(&wt.path, &base);
        assert_eq!(prog, "cargo");
        assert_eq!(
            args,
            vec!["test", "-p", "hadron", "-p", "hadron-lattice"]
                .into_iter()
                .map(String::from)
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn detect_affected_runner_multi_file_leaf_and_manifest_fallback() {
        let repo = git_repo();
        let base = worktree::default_branch(repo.path());
        init_multi_crate_workspace(repo.path());

        let wt = worktree::ensure(repo.path(), &q("tia-multi"), "01TIAM").unwrap();
        let crate_dir = wt.path.join("crates").join("hadron-chamber").join("src");
        std::fs::create_dir_all(&crate_dir).unwrap();
        std::fs::write(crate_dir.join("widgets.rs"), "pub fn w() {}\n").unwrap();
        std::fs::write(crate_dir.join("tests.rs"), "pub fn t() {}\n").unwrap();
        worktree::commit_turn(&wt, "tia-multi: widgets and tests").unwrap();

        let (prog, args) = detect_affected_runner(&wt.path, &base);
        assert_eq!(prog, "cargo");
        assert_eq!(args, vec!["test", "-p", "hadron"]);

        // Editing Cargo.toml must fail closed to full workspace.
        std::fs::write(
            wt.path.join("Cargo.toml"),
            "[workspace]\nmembers = [\"crates/hadron-lattice\", \"crates/hadron-chamber\", \"crates/hadron-leaf\"]\n# touched\n",
        )
        .unwrap();
        worktree::commit_turn(&wt, "tia-multi: root manifest").unwrap();
        let (prog2, args2) = detect_affected_runner(&wt.path, &base);
        assert_eq!(prog2, "cargo");
        assert_eq!(args2, vec!["test", "--workspace"]);
    }

    /// A multi-crate `cargo test --workspace` run, larger than [`TAIL_BYTES`]: the
    /// streamed tally must sum EVERY binary's `test result:` line, whereas the
    /// gate's bounded tail only keeps the last one (the `304 passed` bug).
    #[test]
    fn gate_test_tally_sums_every_crate_beyond_the_tail_window() {
        let mut out = String::new();
        for (krate, passed, failed, ignored) in
            [("alpha", 700usize, 0usize, 3usize), ("beta", 850, 1, 15), ("gamma", 304, 0, 0)]
        {
            out.push_str(&format!("     Running unittests src/lib.rs ({krate})\n"));
            out.push_str(&format!("running {} tests\n", passed + failed + ignored));
            for i in 0..passed {
                out.push_str(&format!("test {krate}::case_{i} ... ok\n"));
            }
            if failed > 0 {
                out.push_str(&format!("test {krate}::broken ... FAILED\n"));
            }
            out.push_str(&format!(
                "test result: {}. {passed} passed; {failed} failed; {ignored} ignored; 0 measured; 0 filtered out\n\n",
                if failed > 0 { "FAILED" } else { "ok" }
            ));
        }
        assert!(out.len() > TAIL_BYTES * 10, "fixture must dwarf the tail window");

        let mut streamed = GateTestTally::default();
        out.lines().for_each(|l| streamed.observe_line(l));
        assert_eq!(
            streamed.totals(),
            Some(GateTotals { passed: 1854, failed: 1, ignored: 18 })
        );
        assert_eq!(streamed.failures(), ["beta::broken".to_string()]);
        assert_eq!(GateTestTally::from_output(&out), streamed);

        // A raw bounded tail loses earlier crates' summaries — the regression this replaces.
        let tail_only = GateTestTally::from_output(&tail(&out));
        let tail_passed = tail_only.totals().map_or(0, |t| t.passed);
        assert!(tail_passed < 1854, "tail must undercount (got {tail_passed}); else the fixture is too small");

        assert_eq!(GateTestTally::from_output("compiling...\nno summary\n").totals(), None);
    }

    #[test]
    fn audit_branch_diff_refuses_leading_dash_base_without_writing_a_file() {
        let repo = git_repo();
        let out = tempfile::tempdir().unwrap();
        let target = out.path().join("escape");
        let base = format!("--output={}", target.display());
        let audit = audit_branch_diff(repo.path(), &base, "HEAD");
        assert!(matches!(audit, DiffAudit::Unavailable(ref e) if e.contains("unsafe git ref")), "got {audit:?}");
        assert!(audit.rejection().is_some(), "an injected base must fail closed");
        assert!(!target.exists(), "git diff must never run with an option-shaped base");
        assert!(!out.path().join("escape...HEAD").exists());
        assert!(matches!(audit_branch_diff(repo.path(), "main", "--output=x"), DiffAudit::Unavailable(_)));
    }

    #[test]
    fn audit_branch_diff_fails_closed_when_the_diff_cannot_be_computed() {
        let repo = git_repo();
        let audit = audit_branch_diff(repo.path(), "no-such-base-ref", "HEAD");
        assert!(matches!(audit, DiffAudit::Unavailable(_)), "got {audit:?}");
        let reason = audit.rejection().expect("an un-auditable diff must reject");
        assert!(reason.starts_with("Merge gate rejected"), "got: {reason}");
        let audit_desc = Landed::AuditRejected(reason.clone()).describe("b", "main");
        assert!(
            audit_desc.contains("could not be computed"),
            "must read as a rejection, not a rebase conflict: {audit_desc}"
        );
        assert!(
            !audit_desc.contains("rebasing onto"),
            "AuditRejected must never claim a rebase conflict: {audit_desc}"
        );
        let conflict_desc = Landed::Conflicted(reason).describe("b", "main");
        assert!(
            conflict_desc.contains("rebasing onto `main` conflicts"),
            "Conflicted must remain strictly git/merge conflict state: {conflict_desc}"
        );

        let wt = worktree::ensure(repo.path(), &q("opus"), "01FAILCLOSED").unwrap();
        let broken = Worktree { branch: "quark/does-not-exist".into(), ..wt };
        assert!(audit_pre_land_diff(&broken, "main").is_some(), "fail closed, never `.ok()?`");
    }

    #[test]
    fn audit_branch_diff_passes_clean_work_and_rejects_a_leaked_secret() {
        let repo = git_repo();
        let wt = worktree::ensure(repo.path(), &q("opus"), "01AUDCLEAN").unwrap();
        std::fs::create_dir_all(wt.path.join("src")).unwrap();
        std::fs::write(wt.path.join("src/lib.rs"), "pub fn answer() -> u32 { 42 }\n").unwrap();
        worktree::commit_turn(&wt, "opus: clean").unwrap();
        assert_eq!(audit_branch_diff(&wt.path, "main", "HEAD"), DiffAudit::Clean);
        assert_eq!(audit_pre_land_diff(&wt, "main"), None);

        let fake_secret = concat!("sk-", "ant-neverleak9876543210abcdef");
        std::fs::write(
            wt.path.join("src/key.rs"),
            format!("pub fn key() -> &'static str {{ \"{fake_secret}\" }}\n"),
        )
        .unwrap();
        worktree::commit_turn(&wt, "opus: secret").unwrap();
        match audit_branch_diff(&wt.path, "main", "HEAD") {
            DiffAudit::Rejected(msg) => {
                assert!(msg.starts_with("Merge gate rejected by RedTeamAuditor"), "got: {msg}");
                assert!(!msg.contains(fake_secret), "findings must stay redacted");
            }
            other => panic!("expected rejection, got {other:?}"),
        }
    }

    #[test]
    fn land_with_strategy_enforces_red_team_and_invariant_audits_across_all_strategies() {
        let fake_secret = concat!("sk-", "ant-neverleak9876543210abcdef");
        for strategy in [
            MergeStrategy::FastForward,
            MergeStrategy::Squash,
            MergeStrategy::GitHubPr,
        ] {
            let repo = git_repo();
            let wt = worktree::ensure(repo.path(), &q("opus"), "01AUD").unwrap();
            std::fs::create_dir_all(wt.path.join("src")).unwrap();
            std::fs::write(
                wt.path.join("src/lib.rs"),
                format!("pub fn key() -> &'static str {{ \"{fake_secret}\" }}\n"),
            )
            .unwrap();
            worktree::commit_turn(&wt, "opus: secret").unwrap();

            let landed = land_with_strategy(repo.path(), &wt, "main", strategy).unwrap();
            match landed {
                Landed::AuditRejected(msg) => {
                    assert!(msg.starts_with("Merge gate rejected by RedTeamAuditor"), "got: {msg}");
                    assert!(msg.contains("src/lib.rs:1"), "expected file:line in {msg}");
                    assert!(msg.contains("SecretLeak"), "expected category in {msg}");
                    assert!(msg.contains("KeyringStore"), "expected remediation in {msg}");
                    assert!(
                        !msg.contains("neverleak9876543210abcdef"),
                        "raw secret must never leak into rejection message: {msg}"
                    );
                }
                other => panic!("expected rejection for {strategy:?}, got {other:?}"),
            }

            // Also verify InvariantLinter enforcement on a fresh branch for each strategy.
            let wt2 = worktree::ensure(repo.path(), &q("opus2"), "01INV").unwrap();
            std::fs::create_dir_all(wt2.path.join("crates/hadron-chamber/src")).unwrap();
            std::fs::write(
                wt2.path.join("crates/hadron-chamber/src/ui.rs"),
                "pub fn f() { let font_family = \"Inter, sans-serif\"; }\n",
            )
            .unwrap();
            worktree::commit_turn(&wt2, "opus2: font stack").unwrap();

            let landed2 = land_with_strategy(repo.path(), &wt2, "main", strategy).unwrap();
            match landed2 {
                Landed::AuditRejected(msg) => {
                    assert!(msg.starts_with("Merge gate rejected by InvariantLinter"), "got: {msg}");
                    assert!(msg.contains("One Font Family"), "got: {msg}");
                }
                other => panic!("expected invariant rejection for {strategy:?}, got {other:?}"),
            }
        }
    }

    #[test]
    fn combine_output_tails_preserves_failure_sections_ahead_of_giant_rustdoc_and_ok_tail() {
        let stdout = format!(
            "running 301 tests\n\
             ---- my_mod::failing_test stdout ----\n\
             thread 'my_mod::failing_test' panicked at crates/x/src/lib.rs:12:5:\n\
             assertion `left == right` failed\n\
               left: 1\n\
              right: 2\n\
             {}\n\
             failures:\n\
                 my_mod::failing_test\n\
             test result: FAILED. 300 passed; 1 failed\n",
            "test ok_case ... ok\n".repeat(300)
        );
        let giant_rustdoc = format!(
            "  process didn't exit successfully: `rustdoc --edition=2021 {}` (exit status: 101)\n",
            "--extern dep=/target/debug/deps/libdep.rlib ".repeat(140)
        );
        let stderr = format!(
            "{}Caused by:\n{giant_rustdoc}error: doctest failed, to rerun pass `-p x --doc`\n",
            "   Compiling x v0.1.0\n".repeat(40)
        );

        let combined = combine_output_tails(&stdout, &stderr);
        assert!(combined.len() <= TAIL_BYTES, "len {} exceeded {TAIL_BYTES}", combined.len());
        assert!(combined.contains("---- my_mod::failing_test stdout ----"), "{combined}");
        assert!(combined.contains("panicked at crates/x/src/lib.rs:12:5"), "{combined}");
        assert!(combined.contains("Caused by:"), "{combined}");
        assert!(combined.contains("[truncated"), "expected giant rustdoc line to be truncated: {combined}");
        assert!(combined.contains("error: doctest failed"), "{combined}");
    }

    #[test]
    fn configure_gate_test_env_forwards_rustflags_in_wslenv_when_isolated_and_avoids_salt_on_shared_target() {
        let wsl_wt = Path::new(r"\\wsl.localhost\Ubuntu\home\dev\repo\.hadron\trees\q1");
        let build_env = vec![
            ("CARGO_TARGET_DIR".to_string(), r"\\wsl.localhost\Ubuntu\home\dev\repo\target".to_string()),
            ("RUSTFLAGS".to_string(), "-C link-arg=-fuse-ld=mold".to_string()),
        ];

        assert!(!should_inject_cache_isolation("npm", &[]));
        assert!(should_inject_cache_isolation("cargo", &[]));
        if std::env::var_os("HADRON_GATE_CACHE_ISOLATION").is_none() {
            assert!(
                !should_inject_cache_isolation("cargo", &build_env),
                "shared CARGO_TARGET_DIR must not salt RUSTFLAGS across all 3p deps by default"
            );
        }

        // When cache isolation IS enabled on a WSL UNC worktree, RUSTFLAGS must contain both
        // the existing accelerator flags and the `-C metadata=` salt, AND appear in WSLENV.
        let mut isolated_cmd = std::process::Command::new("wsl.exe");
        configure_gate_test_env(&mut isolated_cmd, wsl_wt, "cargo", build_env.clone(), true);
        let envs: std::collections::HashMap<String, String> = isolated_cmd
            .get_envs()
            .filter_map(|(k, v)| Some((k.to_string_lossy().into_owned(), v?.to_string_lossy().into_owned())))
            .collect();
        let rustflags = envs.get("RUSTFLAGS").expect("RUSTFLAGS set");
        assert!(rustflags.contains("-fuse-ld=mold"), "lost build_env RUSTFLAGS: {rustflags}");
        assert!(rustflags.contains("-C metadata="), "missing cache salt: {rustflags}");
        let wslenv = envs.get("WSLENV").expect("WSLENV set");
        assert!(
            wslenv.split(':').any(|e| e == "RUSTFLAGS/u"),
            "WSLENV must forward RUSTFLAGS/u, got: {wslenv}"
        );

        // When cache isolation is disabled (default shared target), no `-C metadata=` salt is added.
        let mut shared_cmd = std::process::Command::new("wsl.exe");
        configure_gate_test_env(&mut shared_cmd, wsl_wt, "cargo", build_env, false);
        let shared_rustflags = shared_cmd
            .get_envs()
            .find(|(k, _)| *k == std::ffi::OsStr::new("RUSTFLAGS"))
            .and_then(|(_, v)| v)
            .map(|v| v.to_string_lossy().into_owned())
            .unwrap_or_default();
        assert!(!shared_rustflags.contains("-C metadata="), "{shared_rustflags}");
        assert!(shared_rustflags.contains("-fuse-ld=mold"), "{shared_rustflags}");
    }

    #[test]
    fn touch_changed_crate_entrypoints_refreshes_only_changed_crate_without_dirtying_git() {
        let repo = git_repo();
        init_multi_crate_workspace(repo.path());
        std::fs::write(repo.path().join("crates/hadron-lattice/src/lib.rs"), "pub fn base() {}\n").unwrap();
        std::fs::write(repo.path().join("crates/hadron-leaf/src/lib.rs"), "pub fn leaf() {}\n").unwrap();
        git(repo.path(), &["add", "-A"]).unwrap();
        git(repo.path(), &["commit", "-q", "-m", "add lib entrypoints"]).unwrap();

        let wt = worktree::ensure(repo.path(), &q("opus"), "01TCH").unwrap();
        std::fs::write(wt.path.join("crates/hadron-lattice/src/extra.rs"), "pub fn extra() {}\n").unwrap();
        worktree::commit_turn(&wt, "opus: touch lattice").unwrap();

        let lattice_lib = wt.path.join("crates/hadron-lattice/src/lib.rs");
        let leaf_lib = wt.path.join("crates/hadron-leaf/src/lib.rs");
        let stale_time = std::time::SystemTime::now() - std::time::Duration::from_secs(60);
        std::fs::OpenOptions::new().write(true).open(&lattice_lib).unwrap().set_modified(stale_time).unwrap();
        std::fs::OpenOptions::new().write(true).open(&leaf_lib).unwrap().set_modified(stale_time).unwrap();

        touch_changed_crate_entrypoints(&wt.path, "main");

        let lattice_mtime = std::fs::metadata(&lattice_lib).unwrap().modified().unwrap();
        let leaf_mtime = std::fs::metadata(&leaf_lib).unwrap().modified().unwrap();
        assert!(lattice_mtime > stale_time, "changed crate entrypoint mtime must advance");
        assert_eq!(leaf_mtime, stale_time, "untouched crate entrypoint mtime must remain untouched");
        assert!(
            git(&wt.path, &["status", "--porcelain"]).unwrap().trim().is_empty(),
            "touching mtimes must leave git status clean"
        );
    }

    #[test]
    fn is_shared_target_extern_location_race_matches_rustdoc_and_rustc_errors() {
        assert!(is_shared_target_extern_location_race(
            "error: extern location for hadron_gluon does not exist: /home/Jake/dev/hadron/target/debug/deps/libhadron_gluon-abcdef123456.rlib"
        ));
        assert!(is_shared_target_extern_location_race(
            "   Compiling hadron v0.33.69\nerror[E0463]: can't find crate\nerror: Extern location for hadron_lattice does not exist: target/debug/deps/libhadron_lattice.rmeta\n"
        ));
        assert!(!is_shared_target_extern_location_race(
            "error[E0425]: cannot find value `foo` in this scope"
        ));
        assert!(!is_shared_target_extern_location_race(
            "extern location for foo\nsome unrelated file does not exist"
        ));
    }

    #[test]
    fn touch_workspace_crate_entrypoints_refreshes_all_crates_without_dirtying_git() {
        let repo = git_repo();
        init_multi_crate_workspace(repo.path());
        std::fs::write(repo.path().join("crates/hadron-lattice/src/lib.rs"), "pub fn base() {}\n").unwrap();
        std::fs::write(repo.path().join("crates/hadron-chamber/src/main.rs"), "fn main() {}\n").unwrap();
        std::fs::write(repo.path().join("crates/hadron-leaf/src/lib.rs"), "pub fn leaf() {}\n").unwrap();
        std::fs::write(repo.path().join("crates/hadron-leaf/build.rs"), "fn main() {}\n").unwrap();
        git(repo.path(), &["add", "-A"]).unwrap();
        git(repo.path(), &["commit", "-q", "-m", "add workspace entrypoints"]).unwrap();

        let wt = worktree::ensure(repo.path(), &q("opus"), "01WSP").unwrap();
        let targets = [
            wt.path.join("crates/hadron-lattice/src/lib.rs"),
            wt.path.join("crates/hadron-chamber/src/main.rs"),
            wt.path.join("crates/hadron-leaf/src/lib.rs"),
            wt.path.join("crates/hadron-leaf/build.rs"),
        ];
        let stale_time = std::time::SystemTime::now() - std::time::Duration::from_secs(60);
        for target in &targets {
            std::fs::OpenOptions::new()
                .write(true)
                .open(target)
                .unwrap()
                .set_modified(stale_time)
                .unwrap();
        }

        touch_workspace_crate_entrypoints(&wt.path);

        for target in &targets {
            let mtime = std::fs::metadata(target).unwrap().modified().unwrap();
            assert!(
                mtime > stale_time,
                "workspace crate entrypoint {} mtime must advance",
                target.display()
            );
        }
        assert!(
            git(&wt.path, &["status", "--porcelain"]).unwrap().trim().is_empty(),
            "touching workspace mtimes must leave git status clean"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn run_tests_within_streaming_retries_once_on_extern_location_race() {
        use std::os::unix::fs::PermissionsExt;

        let repo = git_repo();
        init_multi_crate_workspace(repo.path());
        std::fs::write(repo.path().join("crates/hadron-leaf/src/lib.rs"), "pub fn leaf() {}\n").unwrap();
        git(repo.path(), &["add", "-A"]).unwrap();
        git(repo.path(), &["commit", "-q", "-m", "add leaf"]).unwrap();

        let wt = worktree::ensure(repo.path(), &q("opus"), "01EXT").unwrap();
        let leaf_lib = wt.path.join("crates/hadron-leaf/src/lib.rs");
        let stale_time = std::time::SystemTime::now() - std::time::Duration::from_secs(60);
        std::fs::OpenOptions::new()
            .write(true)
            .open(&leaf_lib)
            .unwrap()
            .set_modified(stale_time)
            .unwrap();

        let bin_dir = tempfile::tempdir().unwrap();
        let fake_cargo = bin_dir.path().join("cargo");
        let count_file = bin_dir.path().join("count");
        let script = format!(
            "#!/bin/sh\nCOUNT=$(cat \"{count}\" 2>/dev/null || echo 0)\nCOUNT=$((COUNT + 1))\necho \"$COUNT\" > \"{count}\"\nif [ \"$COUNT\" -eq 1 ]; then\n  echo \"error: extern location for hadron_gluon does not exist: /tmp/target/debug/deps/libhadron_gluon-123.rlib\" >&2\n  exit 1\nfi\necho \"test result: ok. 1 passed; 0 failed\"\nexit 0\n",
            count = count_file.display()
        );
        std::fs::write(&fake_cargo, script).unwrap();
        let mut perms = std::fs::metadata(&fake_cargo).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&fake_cargo, perms).unwrap();

        let captured = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let captured_sink = std::sync::Arc::clone(&captured);
        let sink: GateLineSink = std::sync::Arc::new(move |_, line| {
            captured_sink.lock().unwrap().push(line.to_string());
        });

        let (passed, out) = run_tests_within_streaming(
            &wt,
            fake_cargo.to_str().unwrap(),
            &["test", "--workspace"],
            std::time::Duration::from_secs(60),
            Some(sink),
        )
        .await
        .unwrap();

        assert!(passed, "retry after extern location race should pass: {out}");
        assert!(out.contains("test result: ok"), "{out}");
        assert_eq!(std::fs::read_to_string(&count_file).unwrap().trim(), "2");
        assert!(std::fs::metadata(&leaf_lib).unwrap().modified().unwrap() > stale_time);
        assert!(
            captured
                .lock()
                .unwrap()
                .iter()
                .any(|l| l.contains("extern location race")),
            "retry diagnostic line must reach sink"
        );

        // Short remaining deadline (<=30s) must NOT retry.
        std::fs::remove_file(&count_file).unwrap();
        let (short_passed, _) = run_tests_within_streaming(
            &wt,
            fake_cargo.to_str().unwrap(),
            &["test", "--workspace"],
            std::time::Duration::from_secs(20),
            None,
        )
        .await
        .unwrap();
        assert!(!short_passed);
        assert_eq!(std::fs::read_to_string(&count_file).unwrap().trim(), "1");
    }

    #[test]
    fn resolve_gate_concurrency_serializes_shared_cargo_target_unless_isolated() {
        assert_eq!(resolve_gate_concurrency(2, true, false), 1);
        assert_eq!(resolve_gate_concurrency(8, true, false), 1);
        assert_eq!(resolve_gate_concurrency(0, true, false), 1);
        assert_eq!(resolve_gate_concurrency(2, true, true), 2);
        assert_eq!(resolve_gate_concurrency(8, true, true), 8);
        assert_eq!(resolve_gate_concurrency(4, false, false), 4);
        assert_eq!(resolve_gate_concurrency(0, false, false), 1);
    }

    #[test]
    fn effective_gate_concurrency_for_repo_detects_cargo_workspace() {
        let cargo_dir = tempfile::tempdir().unwrap();
        std::fs::write(cargo_dir.path().join("Cargo.toml"), "[workspace]\n").unwrap();
        let non_cargo_dir = tempfile::tempdir().unwrap();

        if !is_gate_cache_isolation_enabled() {
            assert_eq!(effective_gate_concurrency_for_repo(4, cargo_dir.path()), 1);
        }
        assert_eq!(effective_gate_concurrency_for_repo(4, non_cargo_dir.path()), 4);
    }

    #[test]
    fn detect_affected_runner_fails_closed_on_unsafe_git_ref() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("Cargo.toml"), "[workspace]\n").unwrap();
        let marker = dir.path().join("injected.txt");
        let unsafe_base = format!("--output={}", marker.display());
        let (prog, args) = detect_affected_runner(dir.path(), &unsafe_base);
        assert_eq!(prog, "cargo");
        assert_eq!(args, vec!["test".to_string(), "--workspace".to_string()]);
        assert!(matches!(
            preview_rebase(dir.path(), &unsafe_base),
            RebasePreview::Conflicts { details, .. } if details.contains("refusing unsafe git ref")
        ));
        assert!(!marker.exists(), "unsafe git ref must never be handed to git");
    }

    #[test]
    fn audit_branch_diff_enforces_project_rules_in_worktree_for_warn_block_and_corrupt() {
        use hadron_lattice::gate_rules::{
            save_project_rules, ProjectGateRule, ProjectRulesFile, RuleSeverity, RULES_SCHEMA_VERSION,
        };

        let repo = git_repo();
        let rules = ProjectRulesFile {
            schema_version: RULES_SCHEMA_VERSION,
            rules: vec![
                ProjectGateRule {
                    id: "no-console".into(),
                    name: "No console.log".into(),
                    enabled: true,
                    pattern: r"console\.log\(".into(),
                    path_globs: vec!["**/*.ts".into()],
                    exclude_globs: vec![],
                    skip_tests: true,
                    severity: RuleSeverity::Warn,
                    message: "Use structured logger".into(),
                },
                ProjectGateRule {
                    id: "no-todo".into(),
                    name: "No todo!".into(),
                    enabled: true,
                    pattern: r"\btodo!\(".into(),
                    path_globs: vec!["**/*.rs".into()],
                    exclude_globs: vec![],
                    skip_tests: true,
                    severity: RuleSeverity::Block,
                    message: "Implement before landing".into(),
                },
            ],
        };
        save_project_rules(repo.path(), &rules).unwrap();

        let wt = worktree::ensure(repo.path(), &q("opus"), "01PRJRULES").unwrap();
        std::fs::create_dir_all(wt.path.join("src")).unwrap();
        std::fs::write(wt.path.join("src/ui.ts"), "console.log('hi');\n").unwrap();
        worktree::commit_turn(&wt, "opus: warn rule").unwrap();

        let audit_warn = audit_branch_diff(&wt.path, "main", "HEAD");
        assert!(matches!(audit_warn, DiffAudit::CleanWithWarnings(ref w) if w.len() == 1 && w[0].rule_name == "No console.log"), "got: {audit_warn:?}");
        assert_eq!(audit_warn.warnings().len(), 1);
        assert_eq!(audit_warn.rejection(), None);
        assert_eq!(audit_pre_land_diff(&wt, "main"), None);

        std::fs::write(wt.path.join("src/lib.rs"), "pub fn work() { todo!(); }\n").unwrap();
        worktree::commit_turn(&wt, "opus: block rule").unwrap();

        let audit_block = audit_branch_diff(&wt.path, "main", "HEAD");
        match audit_block {
            DiffAudit::Rejected(msg) => {
                assert!(msg.contains("Merge gate rejected by InvariantLinter"), "got: {msg}");
                assert!(msg.contains("No todo!"), "got: {msg}");
            }
            other => panic!("expected Rejected, got {other:?}"),
        }
        assert!(audit_pre_land_diff(&wt, "main").is_some());

        // Corrupt .hadron/rules.json must fail closed.
        std::fs::write(repo.path().join(".hadron").join("rules.json"), "{bad json").unwrap();
        let audit_corrupt = audit_branch_diff(&wt.path, "main", "HEAD");
        match audit_corrupt {
            DiffAudit::Rejected(msg) => {
                assert!(msg.contains("ProjectRules"), "got: {msg}");
            }
            other => panic!("corrupt rules.json must fail closed, got {other:?}"),
        }
    }

    #[test]
    fn merge_entrypoints_reject_unsafe_git_refs_before_running_git() {
        let repo = git_repo();
        let wt = worktree::ensure(repo.path(), &q("opus"), "01UNSAFEREF").unwrap();
        let hostile_ref = "--output=/tmp/hadron-never-create";

        let err = land(repo.path(), &wt, hostile_ref).unwrap_err();
        assert!(err.to_string().contains("refusing unsafe git ref"), "got: {err:#}");

        let err = land_with_strategy(repo.path(), &wt, hostile_ref, MergeStrategy::Squash)
            .unwrap_err();
        assert!(err.to_string().contains("refusing unsafe git ref"), "got: {err:#}");

        let err = land_with_strategy(repo.path(), &wt, hostile_ref, MergeStrategy::GitHubPr)
            .unwrap_err();
        assert!(err.to_string().contains("refusing unsafe git ref"), "got: {err:#}");

        let bad_wt = Worktree {
            quark: q("opus"),
            path: wt.path.clone(),
            branch: "-c".to_string(),
        };
        let err = land(repo.path(), &bad_wt, "main").unwrap_err();
        assert!(err.to_string().contains("refusing unsafe git ref"), "got: {err:#}");

        match sync(&wt, hostile_ref) {
            Synced::Conflicted(msg) => {
                assert!(msg.contains("refusing unsafe git ref"), "got: {msg}");
            }
            other => panic!("expected Synced::Conflicted, got {other:?}"),
        }

        let err = ff_only(repo.path(), hostile_ref).unwrap_err();
        assert!(err.to_string().contains("refusing unsafe git ref"), "got: {err:#}");
    }

    #[test]
    fn audit_diff_with_scope_handles_staged_working_tree_unborn_head_and_non_git_fail_closed() {
        let repo = git_repo();

        // Working tree change on repo with HEAD.
        let fake_secret = concat!("sk-", "ant-workingtreesecret1234567890");
        std::fs::write(repo.path().join("f.txt"), format!("secret = \"{fake_secret}\"\n")).unwrap();
        match audit_diff_with_scope(repo.path(), &DiffScope::WorkingTree) {
            StructuredDiffAudit::Report(report) => {
                assert!(!report.passed);
                assert!(!report.red_team.passed);
            }
            other => panic!("expected WorkingTree Report rejection, got {other:?}"),
        }

        // Staged change (git add) shows up in Staged scope while unstaged edit was cleared.
        std::fs::write(repo.path().join("staged.rs"), "pub fn staged_ok() -> u8 { 1 }\n").unwrap();
        git(repo.path(), &["checkout", "--", "f.txt"]).unwrap();
        git(repo.path(), &["add", "staged.rs"]).unwrap();
        match audit_diff_with_scope(repo.path(), &DiffScope::Staged) {
            StructuredDiffAudit::Report(report) => {
                assert!(report.passed);
                assert!(report.red_team.files_audited >= 1);
            }
            other => panic!("expected Staged Report clean, got {other:?}"),
        }

        // Unborn HEAD repository: Staged audits `git diff --cached --`, WorkingTree falls back to `git diff --`.
        let unborn = tempfile::tempdir().unwrap();
        git(unborn.path(), &["init"]).unwrap();
        std::fs::write(unborn.path().join("init.rs"), "pub fn init() {}\n").unwrap();
        git(unborn.path(), &["add", "init.rs"]).unwrap();
        match audit_diff_with_scope(unborn.path(), &DiffScope::Staged) {
            StructuredDiffAudit::Report(report) => assert!(report.passed),
            other => panic!("expected unborn Staged Report, got {other:?}"),
        }
        std::fs::write(
            unborn.path().join("init.rs"),
            format!("pub const K: &str = \"{fake_secret}\";\n"),
        )
        .unwrap();
        match audit_diff_with_scope(unborn.path(), &DiffScope::WorkingTree) {
            StructuredDiffAudit::Report(report) => {
                assert!(!report.passed);
                assert!(!report.red_team.passed);
            }
            other => panic!("expected unborn WorkingTree Report rejection, got {other:?}"),
        }

        // Non-git directory fails closed with Unavailable for both Staged and WorkingTree.
        let non_git = tempfile::tempdir().unwrap();
        assert!(matches!(
            audit_diff_with_scope(non_git.path(), &DiffScope::Staged),
            StructuredDiffAudit::Unavailable(_)
        ));
        assert!(matches!(
            audit_diff_with_scope(non_git.path(), &DiffScope::WorkingTree),
            StructuredDiffAudit::Unavailable(_)
        ));
    }

    #[test]
    fn audit_diff_working_tree_audits_untracked_files_and_skips_ignored_binary_and_oversized() {
        use hadron_lattice::gate_rules::{
            save_project_rules, ProjectGateRule, ProjectRulesFile, RuleSeverity,
            RULES_SCHEMA_VERSION,
        };

        let repo = git_repo();
        std::fs::write(repo.path().join(".gitignore"), ".hadron/\nignored.rs\n").unwrap();
        git(repo.path(), &["add", ".gitignore"]).unwrap();
        git(repo.path(), &["commit", "-m", "ignore hadron and ignored.rs"]).unwrap();

        save_project_rules(
            repo.path(),
            &ProjectRulesFile {
                schema_version: RULES_SCHEMA_VERSION,
                rules: vec![ProjectGateRule {
                    id: "block-todo".into(),
                    name: "No todo!".into(),
                    enabled: true,
                    pattern: r"\btodo!\(".into(),
                    path_globs: vec!["**/*.rs".into()],
                    exclude_globs: vec![],
                    skip_tests: true,
                    severity: RuleSeverity::Block,
                    message: "Finish it".into(),
                }],
            },
        )
        .unwrap();

        let fake_secret = concat!("sk-", "ant-untrackedsecret1234567890ab");

        // Ignored file with secret + rule violation must be skipped cleanly.
        std::fs::write(
            repo.path().join("ignored.rs"),
            format!("pub fn x() {{ let _k = \"{fake_secret}\"; todo!(); }}\n"),
        )
        .unwrap();
        // Binary file containing NUL bytes must be skipped safely.
        std::fs::write(
            repo.path().join("blob.bin"),
            format!("\0binary\0{fake_secret}\0"),
        )
        .unwrap();
        // Oversized file (> 1 MiB) must be skipped safely.
        std::fs::write(
            repo.path().join("huge.txt"),
            vec![b'a'; (hadron_gatekeeper::MAX_UNTRACKED_AUDIT_FILE_BYTES as usize) + 64],
        )
        .unwrap();

        #[cfg(unix)]
        std::os::unix::fs::symlink(repo.path().join("ignored.rs"), repo.path().join("link.rs"))
            .unwrap();

        match audit_diff_with_scope(repo.path(), &DiffScope::WorkingTree) {
            StructuredDiffAudit::Report(report) => {
                assert!(report.passed, "ignored/binary/oversized/symlink must not trigger: {report:?}");
            }
            other => panic!("expected clean WorkingTree Report, got {other:?}"),
        }

        // Untracked source file violating `.hadron/rules.json` must be caught.
        std::fs::create_dir_all(repo.path().join("sub")).unwrap();
        let rule_target = repo.path().join("sub").join("untracked_rule.rs");
        std::fs::write(&rule_target, "pub fn unfinished() { todo!(); }\n").unwrap();
        match audit_diff_with_scope(repo.path(), &DiffScope::WorkingTree) {
            StructuredDiffAudit::Report(report) => {
                assert!(!report.passed);
                assert!(
                    report
                        .invariant_blocks
                        .iter()
                        .any(|v| v.file_path == "sub/untracked_rule.rs" && v.rule_name == "No todo!"),
                    "expected block on sub/untracked_rule.rs, got: {:?}",
                    report.invariant_blocks
                );
            }
            other => panic!("expected WorkingTree rule violation, got {other:?}"),
        }
        std::fs::remove_file(&rule_target).unwrap();

        // Untracked file leaking a secret must be caught by RedTeamAuditor.
        let leak_target = repo.path().join("sub").join("leak.txt");
        std::fs::write(&leak_target, format!("API_KEY=\"{fake_secret}\"\n")).unwrap();
        match audit_diff_with_scope(repo.path(), &DiffScope::WorkingTree) {
            StructuredDiffAudit::Report(report) => {
                assert!(!report.passed);
                assert!(!report.red_team.passed);
                assert!(
                    report
                        .red_team
                        .findings
                        .iter()
                        .any(|f| f.file == "sub/leak.txt"),
                    "expected finding on sub/leak.txt, got: {:?}",
                    report.red_team.findings
                );
            }
            other => panic!("expected WorkingTree secret rejection, got {other:?}"),
        }
    }

    #[test]
    fn audit_diff_with_scope_commit_audits_single_commit_and_fails_closed() {
        let repo = git_repo();

        // Clean commit on main.
        std::fs::write(repo.path().join("clean.rs"), "pub fn ok() -> u8 { 1 }\n").unwrap();
        git(repo.path(), &["add", "clean.rs"]).unwrap();
        git(repo.path(), &["commit", "-q", "-m", "clean commit"]).unwrap();
        let clean_sha = git(repo.path(), &["rev-parse", "HEAD"])
            .unwrap()
            .trim()
            .to_string();

        // Bad commit on main (with a secret) followed by another clean commit so HEAD moved past bad_sha.
        let fake_secret = concat!("sk-", "ant-commitonlysecret1234567890");
        std::fs::write(
            repo.path().join("secret.rs"),
            format!("pub const K: &str = \"{fake_secret}\";\n"),
        )
        .unwrap();
        git(repo.path(), &["add", "secret.rs"]).unwrap();
        git(repo.path(), &["commit", "-q", "-m", "secret commit"]).unwrap();
        let bad_sha = git(repo.path(), &["rev-parse", "HEAD"])
            .unwrap()
            .trim()
            .to_string();

        std::fs::write(repo.path().join("later.rs"), "pub fn later() -> u8 { 2 }\n").unwrap();
        git(repo.path(), &["add", "later.rs"]).unwrap();
        git(repo.path(), &["commit", "-q", "-m", "later clean commit"]).unwrap();

        match audit_diff_with_scope(repo.path(), &DiffScope::Commit { rev: clean_sha }) {
            StructuredDiffAudit::Report(report) => assert!(report.passed),
            other => panic!("expected clean commit Report, got {other:?}"),
        }

        match audit_diff_with_scope(repo.path(), &DiffScope::Commit { rev: bad_sha }) {
            StructuredDiffAudit::Report(report) => {
                assert!(!report.passed);
                assert!(!report.red_team.passed);
                assert!(report.red_team.findings.iter().any(|f| f.file == "secret.rs"));
            }
            other => panic!("expected secret commit rejection, got {other:?}"),
        }

        match audit_diff_with_scope(repo.path(), &DiffScope::Commit { rev: "HEAD".into() }) {
            StructuredDiffAudit::Report(report) => assert!(report.passed),
            other => panic!("expected HEAD clean commit Report, got {other:?}"),
        }

        // Unsafe git ref and unknown commit fail closed with Unavailable.
        assert!(matches!(
            audit_diff_with_scope(
                repo.path(),
                &DiffScope::Commit {
                    rev: "--output=/tmp/evil".into()
                }
            ),
            StructuredDiffAudit::Unavailable(msg) if msg.contains("refusing unsafe git ref")
        ));
        assert!(matches!(
            audit_diff_with_scope(
                repo.path(),
                &DiffScope::Commit {
                    rev: "deadbeefdeadbeef".into()
                }
            ),
            StructuredDiffAudit::Unavailable(_)
        ));
    }

    #[test]
    fn format_gate_output_prepends_minimizer_clusters_before_truncation_and_falls_back() {
        let noise = "test ok_case ... ok\n".repeat(400);
        let stdout = format!(
            "---- tests::early_fail stdout ----\n\
             thread 'tests::early_fail' panicked at crates/foo/src/lib.rs:12:5:\n\
             assertion `left == right` failed\n\
             left: 1\n\
             right: 2\n\
             {noise}\
             test result: FAILED. 400 passed; 1 failed; 0 ignored\n"
        );
        let formatted = format_gate_output(false, &stdout, "");
        assert!(formatted.contains("Test Failure Minimizer (1 failed)"), "{formatted}");
        assert!(formatted.contains("crates/foo/src/lib.rs:12:5"), "{formatted}");
        assert!(formatted.len() <= TAIL_BYTES, "len={}", formatted.len());

        // Passing output skips minimizer completely.
        assert!(!format_gate_output(true, &stdout, "").contains("Test Failure Minimizer"));

        // Unrecognized failure output falls back cleanly to raw tail.
        let fallback = format_gate_output(false, "custom runner exploded\n", "boom");
        assert!(fallback.contains("custom runner exploded"), "{fallback}");
        assert!(fallback.contains("boom"), "{fallback}");
        assert!(!fallback.contains("Test Failure Minimizer"), "{fallback}");
    }

    #[test]
    fn format_gate_output_preserves_abnormal_exit_and_strips_passing_noise() {
        let ok_lines = (0..40)
            .map(|n| format!("test worktree::tests::case_{n} ... ok\n"))
            .collect::<String>();
        let stdout = format!("{ok_lines}test result: ok. 40 passed; 0 failed; 0 ignored\n");
        let giant_cmd = format!(
            "process didn't exit successfully: `rustc --crate-name hadron {}` (exit status: 1)\n",
            "-L dependency=/home/dev/hadron/target/debug/deps/foo ".repeat(150)
        );
        let stderr = format!(
            "{giant_cmd}note: test exited abnormally; to see the full output pass --no-capture to the harness.\n"
        );

        let failed_out = format_gate_output(false, &stdout, &stderr);
        assert!(failed_out.len() <= TAIL_BYTES, "len={}", failed_out.len());
        assert!(!failed_out.contains("worktree::tests::case_0 ... ok"), "{failed_out}");
        assert!(failed_out.contains("process didn't exit successfully"), "{failed_out}");
        assert!(failed_out.contains("(exit status: 1)"), "{failed_out}");
        assert!(failed_out.contains("note: test exited abnormally"), "{failed_out}");
        assert!(failed_out.contains("Test Failure Minimizer"), "{failed_out}");

        // Passing runs keep passing test lines intact.
        let passed_out = format_gate_output(true, &stdout, "");
        assert!(passed_out.contains("worktree::tests::case_39 ... ok"), "{passed_out}");

        // Raw fallback with unrecognized failure also strips passing `test ... ok` lines.
        let raw_fallback = format_gate_output(
            false,
            &format!("{ok_lines}signal: 11 (SIGSEGV)\n"),
            "",
        );
        assert!(!raw_fallback.contains("worktree::tests::case_0 ... ok"), "{raw_fallback}");
        assert!(raw_fallback.contains("signal: 11 (SIGSEGV)"), "{raw_fallback}");
    }

    #[test]
    fn affected_scope_compact_label_formats_specific_and_workspace_wide() {
        assert_eq!(
            AffectedScope::Specific(vec!["hadron-gluon".into(), "hadron-gatekeeper".into()])
                .compact_label(),
            "specific(hadron-gluon,hadron-gatekeeper)"
        );
        assert_eq!(
            AffectedScope::WorkspaceWide("Cargo.lock changed".into()).compact_label(),
            "workspace-wide(Cargo.lock changed)"
        );
        assert_eq!(
            AffectedScope::WorkspaceWide(String::new()).compact_label(),
            "workspace-wide"
        );
    }
}

