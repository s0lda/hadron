//! Local/remote branch listing, worktree collision detection, and branch lifecycle actions.

use std::path::Path;

use super::{
    FETCH_REMOTES_DEADLINE, GIT_QUERY_DEADLINE, run_git, run_git_ok_bounded,
    run_git_stdout_bounded, run_vcs_bounded,
};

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

pub(super) fn list_worktrees_raw(repo_root: &Path) -> Vec<WorktreeInfo> {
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
                    short_sha(&sha)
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

fn short_sha(sha: &str) -> String {
    sha.chars().take(8).collect()
}

#[cfg(test)]
mod tests {
    use super::short_sha;

    #[test]
    fn short_sha_is_utf8_safe() {
        assert_eq!(short_sha("0123456789abcdef"), "01234567");
        assert_eq!(short_sha("🚀é🚀é🚀é🚀é🚀"), "🚀é🚀é🚀é🚀é");
        assert_eq!(short_sha("short"), "short");
    }
}
