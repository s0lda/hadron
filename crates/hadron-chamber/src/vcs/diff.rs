//! Working-tree, branch, worktree, and commit diff queries plus merge-ancestry cache.

use std::path::Path;

use super::branches::list_worktrees_raw;
use super::{
    run_git_cmd_bounded, run_git_ok_bounded, run_git_raw_stdout_bounded, run_git_stdout_bounded,
};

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
pub(super) const MAX_MERGED_CACHE_ENTRIES: usize = 2048;
const UNMERGED_CACHE_TTL: std::time::Duration = std::time::Duration::from_secs(5);
pub(super) static MERGED_CACHE: std::sync::OnceLock<
    std::sync::Mutex<std::collections::HashMap<MergeCacheKey, (bool, std::time::Instant)>>,
> = std::sync::OnceLock::new();

fn insert_merged_cache_entry(
    map: &mut std::collections::HashMap<MergeCacheKey, (bool, std::time::Instant)>,
    key: MergeCacheKey,
    merged: bool,
    now: std::time::Instant,
) {
    if !map.contains_key(&key) && map.len() >= MAX_MERGED_CACHE_ENTRIES {
        // First evict expired unmerged entries so valid merged entries stay cached.
        map.retain(|_, (is_merged, ts)| *is_merged || now.duration_since(*ts) < UNMERGED_CACHE_TTL);

        // If still at capacity, evict the oldest entries (preferring unmerged before merged)
        // down to 75% capacity to amortize eviction cost.
        if map.len() >= MAX_MERGED_CACHE_ENTRIES {
            let target_len = MAX_MERGED_CACHE_ENTRIES * 3 / 4;
            let to_remove = map.len().saturating_sub(target_len).max(1);
            let mut entries: Vec<(MergeCacheKey, bool, std::time::Instant)> = map
                .iter()
                .map(|(k, &(m, ts))| (k.clone(), m, ts))
                .collect();
            entries.sort_by_key(|(_, is_merged, ts)| (*is_merged, *ts));
            for (evict_key, _, _) in entries.into_iter().take(to_remove) {
                map.remove(&evict_key);
            }
        }
    }
    map.insert(key, (merged, now));
}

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
    use std::time::Instant;

    let cache = MERGED_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let key = (
        repo_root.to_path_buf(),
        clean_commit.to_string(),
        target_branch.to_string(),
    );
    let now = Instant::now();
    if let Ok(guard) = cache.lock() {
        if let Some(&(merged, ts)) = guard.get(&key) {
            if merged || now.duration_since(ts) < UNMERGED_CACHE_TTL {
                return merged;
            }
        }
    }

    let merged = run_git_ok_bounded(
        repo_root,
        &["merge-base", "--is-ancestor", clean_commit, target_branch],
    );
    if let Ok(mut guard) = cache.lock() {
        insert_merged_cache_entry(&mut guard, key, merged, now);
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::path::PathBuf;
    use std::time::{Duration, Instant};

    #[test]
    fn merged_cache_evicts_expired_unmerged_entries_before_valid_merged_entries() {
        let mut map: HashMap<MergeCacheKey, (bool, Instant)> = HashMap::new();
        let now = Instant::now();
        let expired = now
            .checked_sub(UNMERGED_CACHE_TTL + Duration::from_secs(10))
            .unwrap_or(now);

        // Fill cache with half valid merged entries and half expired unmerged entries.
        let half = MAX_MERGED_CACHE_ENTRIES / 2;
        for i in 0..half {
            map.insert(
                (PathBuf::from("/repo"), format!("merged{i:04}"), "main".into()),
                (true, expired),
            );
            map.insert(
                (PathBuf::from("/repo"), format!("stale{i:04}"), "main".into()),
                (false, expired),
            );
        }
        assert_eq!(map.len(), MAX_MERGED_CACHE_ENTRIES);

        let fresh_key = (PathBuf::from("/repo"), "newcommit".into(), "main".into());
        insert_merged_cache_entry(&mut map, fresh_key.clone(), true, now);

        assert!(map.contains_key(&fresh_key));
        assert!(map.len() <= MAX_MERGED_CACHE_ENTRIES);
        // If `checked_sub` succeeded (non-zero monotonic uptime), all expired unmerged entries
        // were evicted and all valid merged entries were preserved.
        if now.duration_since(expired) >= UNMERGED_CACHE_TTL {
            assert_eq!(map.len(), half + 1);
            assert!(map.contains_key(&(PathBuf::from("/repo"), "merged0000".into(), "main".into())));
            assert!(!map.contains_key(&(PathBuf::from("/repo"), "stale0000".into(), "main".into())));
        }
    }

    #[test]
    fn merged_cache_caps_size_and_evicts_oldest_when_full_of_merged_entries() {
        let mut map: HashMap<MergeCacheKey, (bool, Instant)> = HashMap::new();
        let base = Instant::now();

        for i in 0..(MAX_MERGED_CACHE_ENTRIES + 100) {
            let ts = base + Duration::from_millis(i as u64);
            let key = (PathBuf::from("/repo"), format!("c{i:06}"), "main".into());
            insert_merged_cache_entry(&mut map, key, true, ts);
            assert!(
                map.len() <= MAX_MERGED_CACHE_ENTRIES,
                "cache exceeded cap: {} > {}",
                map.len(),
                MAX_MERGED_CACHE_ENTRIES
            );
        }

        let oldest = (PathBuf::from("/repo"), "c000000".into(), "main".into());
        let newest = (
            PathBuf::from("/repo"),
            format!("c{:06}", MAX_MERGED_CACHE_ENTRIES + 99),
            "main".into(),
        );
        assert!(!map.contains_key(&oldest), "oldest entry should have been evicted");
        assert!(map.contains_key(&newest), "newest entry must be retained");
    }
}
