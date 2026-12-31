//! Worktree discipline: **one worktree per quark, one branch per assignment.**
//!
//! ```text
//! <repo>/                    ← the human's tree. No quark ever writes here.
//!   .hadron/                 ← gitignored, so the trees never dirty `git status`
//!     trees/
//!       opus/                ← git worktree, HEAD = quark/opus/<assignment-ulid>
//!       agy/                 ← git worktree, HEAD = quark/agy/<assignment-ulid>
//! ```
//!
//! The path is stable per quark (bounding disk cost at N *quarks*, not N
//! assignments, and keeping a resumed `claude --resume` session's project
//! directory from moving under it); the branch inside it changes per assignment.
//!
//! **Nothing here ever runs `git reset --hard`.** On a quark's 2nd assignment its
//! worktree still sits on the *previous* assignment's branch — a reset would drag
//! that branch's pointer to main and orphan every commit on it that the merge gate
//! has not landed yet. `checkout -b <new> <default>` branches from the default
//! branch *without touching* the old one. A crashed quark's half-finished work is
//! evidence, not garbage: it is reclaimed by a startup scan ([`reclaim`]), which
//! reports dirty trees and prunes only what git has already lost.

use std::path::{Path, PathBuf};

use anyhow::{bail, Context};
use hadron_lattice::QuarkId;

use crate::snapshot::{git, git_ok};

pub mod port_mesh;
pub use port_mesh::*;
pub mod build_cache;
pub use build_cache::*;
pub mod sccache_guard;
pub use sccache_guard::*;

/// Where a quark works. Stable per quark; the branch inside it changes per assignment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Worktree {
    pub quark: QuarkId,
    pub path: PathBuf,
    pub branch: String,
}

/// What a startup scan found in a surviving worktree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reclaimed {
    pub quark: QuarkId,
    pub path: PathBuf,
    pub branch: String,
    /// Uncommitted work left behind by a crashed quark or a killed daemon.
    /// Reported, never destroyed.
    pub dirty: bool,
}

/// `.hadron/trees` — inside the repo, but gitignored, so a worktree checked out
/// `.hadron/trees` — inside the repo, but gitignored, so a worktree checked out
/// here contains no `.hadron/` of its own (the dir is in no commit) and cannot
/// recurse.
pub fn trees_dir(repo_root: &Path) -> PathBuf {
    repo_root.join(".hadron").join("trees")
}

const MAX_GIT_REF_FILE_BYTES: usize = 64 * 1024;
const MAX_PACKED_REFS_BYTES: usize = 16 * 1024 * 1024;

/// The branch a quark's assignment branches *from*, and the branch it may never
/// sit on. Resolved, not hardcoded: `origin/HEAD` if a remote names one, else
/// whichever of `main`/`master` actually exists, else `init.defaultBranch`.
pub fn default_branch(repo_root: &Path) -> String {
    let dot_git = repo_root.join(".git");
    if dot_git.is_dir() {
        let origin_head = dot_git.join("refs").join("remotes").join("origin").join("HEAD");
        if let Ok(content) =
            hadron_lattice::json_store::read_bounded_utf8(&origin_head, MAX_GIT_REF_FILE_BYTES)
        {
            if let Some(name) = content.trim().strip_prefix("ref: refs/remotes/origin/") {
                if !name.is_empty() {
                    return name.to_string();
                }
            }
        }
        let packed = hadron_lattice::json_store::read_bounded_utf8(
            &dot_git.join("packed-refs"),
            MAX_PACKED_REFS_BYTES,
        )
        .unwrap_or_default();
        if !origin_head.is_file() && !packed.contains("refs/remotes/origin/HEAD") {
            for candidate in ["main", "master"] {
                let ref_file = dot_git.join("refs").join("heads").join(candidate);
                let target_ref = format!("refs/heads/{candidate}");
                if ref_file.is_file()
                    || packed.lines().any(|l| {
                        !l.starts_with('#')
                            && !l.starts_with('^')
                            && l.split_whitespace().nth(1) == Some(target_ref.as_str())
                    })
                {
                    return candidate.to_string();
                }
            }
        }
    }

    if let Some(sym) = git_ok(repo_root, &["symbolic-ref", "--short", "refs/remotes/origin/HEAD"]).ok().flatten() {
        if let Some(name) = sym.trim().strip_prefix("origin/") {
            if !name.is_empty() {
                return name.to_string();
            }
        }
    }
    for candidate in ["main", "master"] {
        let refname = format!("refs/heads/{candidate}");
        if git_ok(repo_root, &["show-ref", "--verify", "--quiet", &refname]).ok().flatten().is_some() {
            return candidate.to_string();
        }
    }
    git_ok(repo_root, &["config", "init.defaultBranch"])
        .ok()
        .flatten()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "main".to_string())
}

/// The branch name for one assignment: `quark/<id>/<assignment-ulid>`.
/// ULID-named, so two assignments can never collide — even across restarts.
pub fn branch_name(quark: &QuarkId, assignment: &str) -> String {
    format!("quark/{}/{}", quark.as_str(), assignment)
}

/// Parse assignment ULID from a branch name (`quark/<id>/<ulid>`).
pub fn parse_assignment_from_branch(branch: &str) -> Option<ulid::Ulid> {
    let parts: Vec<&str> = branch.split('/').collect();
    if parts.len() >= 3 {
        ulid::Ulid::from_string(parts[parts.len() - 1]).ok()
    } else {
        None
    }
}

/// Uncommitted changes (tracked or not) in a worktree.
pub fn is_dirty(path: &Path) -> anyhow::Result<bool> {
    Ok(!git(path, &["status", "--porcelain"])?.trim().is_empty())
}

fn resolve_git_dir_fast(path: &Path) -> Option<PathBuf> {
    let dot_git = path.join(".git");
    let meta = std::fs::symlink_metadata(&dot_git).ok()?;
    if meta.is_dir() {
        return Some(dot_git);
    }
    if meta.is_file() {
        let content =
            hadron_lattice::json_store::read_bounded_utf8(&dot_git, MAX_GIT_REF_FILE_BYTES).ok()?;
        let raw = content.trim().strip_prefix("gitdir:")?.trim();
        if let Some((distro, _)) = hadron_lattice::wsl::parse_wsl_unc_path(path) {
            if raw.starts_with('/') {
                return Some(hadron_lattice::wsl::format_wsl_unc_path(&distro, Path::new(raw)));
            }
        }
        let gitdir = PathBuf::from(raw);
        return Some(if gitdir.is_absolute() {
            gitdir
        } else {
            path.join(gitdir)
        });
    }
    None
}

/// The branch HEAD points at, or `None` when HEAD is detached.
pub fn current_branch(path: &Path) -> Option<String> {
    if let Some(gitdir) = resolve_git_dir_fast(path) {
        if let Ok(head_content) = hadron_lattice::json_store::read_bounded_utf8(
            &gitdir.join("HEAD"),
            MAX_GIT_REF_FILE_BYTES,
        ) {
            let trimmed = head_content.trim();
            if let Some(branch) = trimmed.strip_prefix("ref: refs/heads/") {
                if !branch.is_empty() {
                    return Some(branch.to_string());
                }
            } else if !trimmed.starts_with("ref:") && !trimmed.is_empty() {
                return None;
            }
        }
    }
    git_ok(path, &["symbolic-ref", "--short", "HEAD"])
        .ok()
        .flatten()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// The post-condition every path into [`ensure`] must satisfy: a quark works on
/// its own branch, never on the default branch and never on a detached HEAD (a
/// commit there is unreachable garbage). Checked *after* the work, so it also
/// catches a human — or a Bypass-mode CLI — who checked out `main` inside a
/// quark's tree behind the engine's back.
#[cfg(test)]
fn assert_not_default_branch(path: &Path, repo_root: &Path) -> anyhow::Result<String> {
    let default = default_branch(repo_root);
    assert_not_default_branch_with_base(path, &default)
}

fn assert_not_default_branch_with_base(path: &Path, default: &str) -> anyhow::Result<String> {
    match current_branch(path) {
        None => bail!(
            "worktree {} is on a detached HEAD — a quark's commits there would be unreachable",
            path.display()
        ),
        Some(b) if b == default => bail!(
            "worktree {} is on the default branch `{default}` — a quark must never work on it",
            path.display()
        ),
        Some(b) => Ok(b),
    }
}

/// Serializes `git worktree add` across concurrent threads in the same process so
/// parallel worktree provisioning on 50+ quarks never contends on `.git/config.lock`
/// or `.git/worktrees/` admin directory creation. Once `.hadron/trees/<quark>/`
/// exists, per-worktree operations (`is_dirty`, `checkout`, `snapshot::create`,
/// `branch_diff`) touch only `.git/worktrees/<quark>/index` and the quark's own
/// `refs/heads/quark/<quark>/<ulid>` ref and run concurrently.
static WORKTREE_ADD_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Ensure `.hadron/trees/<quark>/` exists as a worktree, checked out on
/// `quark/<id>/<assignment>` branched from the default branch.
///
/// **Idempotent for the same assignment**: called twice it is a no-op returning the
/// same path and branch. That is the load-bearing case — a quark paused for a
/// permission grant must resume in the *same* tree on the *same* branch, or the
/// half-finished work it left uncommitted vanishes.
pub fn ensure(repo_root: &Path, quark: &QuarkId, assignment: &str) -> anyhow::Result<Worktree> {
    let base = default_branch(repo_root);
    ensure_with_base(repo_root, quark, assignment, &base)
}

/// Like [`ensure`], reusing an already-resolved `base` default branch to avoid
/// redundant `git` subprocess calls during pre-turn provisioning.
pub fn ensure_with_base(
    repo_root: &Path,
    quark: &QuarkId,
    assignment: &str,
    base: &str,
) -> anyhow::Result<Worktree> {
    ensure_with_base_and_carry(repo_root, quark, assignment, base, false)
}

/// Like [`ensure_with_base`], but when `carry_current_branch` is true and the
/// worktree currently sits on a previous assignment branch with unlanded WIP
/// commits ahead of `base`, cuts the new assignment branch from the current
/// `HEAD` (`git checkout -q -b <branch>`) instead of resetting to `base`.
///
/// This preserves both the interrupted branch's ref AND its WIP commits on the
/// resumed turn's branch without running a synchronous `merge_gate` mid-interrupt.
pub fn ensure_with_base_and_carry(
    repo_root: &Path,
    quark: &QuarkId,
    assignment: &str,
    base: &str,
    carry_current_branch: bool,
) -> anyhow::Result<Worktree> {
    if assignment.trim().is_empty() {
        bail!("refusing to cut a branch for {}: no assignment", quark.as_str());
    }
    let path = trees_dir(repo_root).join(quark.as_str());
    let branch = branch_name(quark, assignment);

    if !path.exists() {
        let _guard = WORKTREE_ADD_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if !path.exists() {
            let path_clean = hadron_lattice::sys::paths::simplified(&path);
            let path_s = path_clean.to_string_lossy().to_string();
            let branch_exists = git_ok(
                repo_root,
                &["show-ref", "--verify", "--quiet", &format!("refs/heads/{branch}")],
            )?
            .is_some();

            if !branch_exists {
                // Single-step worktree creation + branch cut from `base`. Only run
                // `git worktree prune` on retry if `worktree add` refuses a stale
                // admin record, avoiding an extra git subprocess on every fresh quark.
                let added = git(repo_root, &["worktree", "add", "-q", "-b", &branch, &path_s, base])
                    .or_else(|_| {
                        let _ = git(repo_root, &["worktree", "prune"]);
                        git(repo_root, &["worktree", "add", "-q", "-b", &branch, &path_s, base])
                    });
                if added.is_ok() {
                    drop(_guard);
                    assert_not_default_branch_with_base(&path, base)?;
                    return Ok(Worktree { quark: quark.clone(), path, branch });
                }
            }

            // Fallback when `branch` already existed (or was held elsewhere): add
            // detached at `base` and let the branch-checkout path below land on it.
            git(repo_root, &["worktree", "add", "--detach", &path_s, base])
                .or_else(|_| {
                    let _ = git(repo_root, &["worktree", "prune"]);
                    git(repo_root, &["worktree", "add", "--detach", &path_s, base])
                })
                .with_context(|| format!("git worktree add {path_s}"))?;
        }
    }

    // Already on this assignment's branch → the resume / hand-off case. No-op.
    if current_branch(&path).as_deref() == Some(branch.as_str()) {
        assert_not_default_branch_with_base(&path, base)?;
        return Ok(Worktree { quark: quark.clone(), path, branch });
    }

    // A NEW assignment. A dirty tree here means the previous assignment's
    // uncommitted edits would be carried onto the new branch — silent
    // cross-assignment contamination. Snapshot the dirty tree on its existing
    // branch first so the work is preserved and the worktree becomes clean.
    if is_dirty(&path)? {
        let current_b = match current_branch(&path) {
            Some(existing) if !existing.is_empty() => existing,
            _ => {
                // Detached HEAD with dirty edits: attach a named WIP branch at HEAD
                // before committing so the snapshot is never orphaned when we cut the
                // next assignment branch from `base`.
                let wip_branch = branch_name(quark, &format!("wip-{}", ulid::Ulid::new()));
                git(&path, &["checkout", "-q", "-b", &wip_branch]).with_context(|| {
                    format!(
                        "creating WIP rescue branch {} from detached HEAD in {}",
                        wip_branch,
                        path.display()
                    )
                })?;
                wip_branch
            }
        };
        let prev_wt = Worktree {
            quark: quark.clone(),
            path: path.clone(),
            branch: current_b,
        };
        let msg = format!("{}: WIP snapshot before cutting branch {}", quark.as_str(), branch);
        commit_turn(&prev_wt, &msg).with_context(|| {
            format!(
                "snapshotting dirty worktree {} before cutting branch {}",
                path.display(),
                branch
            )
        })?;
    }

    let branch_exists = git_ok(
        repo_root,
        &["show-ref", "--verify", "--quiet", &format!("refs/heads/{branch}")],
    )?
    .is_some();
    if branch_exists {
        // The same assignment, whose worktree had been checked out elsewhere (or
        // detached by a fresh `worktree add`). Land back on it — do not re-cut it.
        git(&path, &["checkout", "-q", &branch])?;
    } else if carry_current_branch
        && current_branch(&path)
            .as_deref()
            .is_some_and(|b| b != base)
        && commits_ahead(
            &Worktree {
                quark: quark.clone(),
                path: path.clone(),
                branch: current_branch(&path).unwrap_or_default(),
            },
            base,
        )? > 0
    {
        // Interrupted turn carry-forward: branch from the current WIP HEAD so the
        // resumed turn sees its in-progress edits on the new assignment branch while
        // the interrupted branch ref remains intact.
        git(&path, &["checkout", "-q", "-b", &branch])?;
    } else {
        // NOT `reset --hard`: that would move the PREVIOUS branch's pointer to the
        // default branch and orphan its unmerged commits. Branch from the default
        // branch instead, leaving the old branch exactly where it is.
        git(&path, &["checkout", "-q", "-b", &branch, base])?;
    }

    assert_not_default_branch_with_base(&path, base)?;
    Ok(Worktree { quark: quark.clone(), path, branch })
}

/// Every `.hadron/trees/*` worktree git currently knows about.
pub fn list(repo_root: &Path) -> anyhow::Result<Vec<Worktree>> {
    let out = git(repo_root, &["worktree", "list", "--porcelain"])?;
    let trees = trees_dir(repo_root);
    let canon_trees = hadron_lattice::sys::paths::canonicalize(&trees).ok();
    let wsl_distro = hadron_lattice::wsl::parse_wsl_unc_path(repo_root).map(|(d, _)| d);
    let mut found = Vec::new();
    let mut path: Option<PathBuf> = None;
    let mut branch = String::new();
    let flush = |path: &mut Option<PathBuf>, branch: &mut String, found: &mut Vec<Worktree>| {
        if let Some(p) = path.take() {
            let in_trees = p.parent().is_some_and(|parent| {
                parent == trees.as_path()
                    || canon_trees.as_deref().is_some_and(|ct| {
                        parent == ct
                            || hadron_lattice::sys::paths::canonicalize(parent)
                                .ok()
                                .as_deref()
                                == Some(ct)
                    })
            });
            if in_trees {
                if let Some(name) = p.file_name().and_then(|n| n.to_str()) {
                    found.push(Worktree {
                        quark: QuarkId::new(name),
                        path: p.clone(),
                        branch: std::mem::take(branch),
                    });
                }
            }
        }
        branch.clear();
    };
    for line in out.lines() {
        if let Some(p) = line.strip_prefix("worktree ") {
            flush(&mut path, &mut branch, &mut found);
            let resolved_p = match (&wsl_distro, p.starts_with('/')) {
                (Some(distro), true) => hadron_lattice::wsl::format_wsl_unc_path(distro, Path::new(p)),
                _ => PathBuf::from(p),
            };
            path = Some(resolved_p);
        } else if let Some(b) = line.strip_prefix("branch ") {
            branch = b.strip_prefix("refs/heads/").unwrap_or(b).to_string();
        }
    }
    flush(&mut path, &mut branch, &mut found);
    Ok(found)
}

/// The build environment every quark subprocess and the merge gate share.
///
/// **This is the whole disk story.** A worktree is a fresh checkout with no
/// `target/` of its own, so an unqualified `cargo` there does a cold build *and*
/// grows a duplicate artifact tree per quark. Measured on this repo before the fix:
/// the main checkout's `target/` was 105 GB and three worktrees had grown 32–37 GB
/// each — 210 GB total, none of it ever pruned. Pointing every worktree at the main
/// checkout's `target/` makes them share one warm cache instead (the gate measured
/// 13s in a fresh worktree against a cold build's minutes).
///
/// `CARGO_INCREMENTAL=0` rides along because a quark gets a *fresh branch every
/// turn*, so incremental state is rebuilt more often than it is reused — and it was
/// 40 GB of the 105. The human's own interactive builds are untouched: this is a
/// spawn-time env, not a checked-in `.cargo/config.toml`.
///
/// Safe under concurrency: cargo takes a file lock on the target dir, so two quarks
/// queue rather than corrupt each other. Best-effort — if git cannot name the main
/// root (not a repo), the target dir is simply left to cargo's default.
pub fn shared_build_env(cwd: &Path) -> Vec<(String, String)> {
    let mut env = vec![("CARGO_INCREMENTAL".to_string(), "0".to_string())];
    if let Ok(root) = crate::snapshot::main_repo_root(cwd) {
        env.push((
            "CARGO_TARGET_DIR".to_string(),
            root.join("target").to_string_lossy().to_string(),
        ));
        let team = hadron_lattice::load_team_for_repo(&root);
        hadron_lattice::sys::apply_team_resource_limits(&team, &mut env);
    }
    CompilerAccelerator::detect().apply_to_env(&mut env);
    env
}

fn prepend_cargo_bin_if_missing(
    home_dir: Option<&Path>,
    current_path: Option<&std::ffi::OsStr>,
) -> Option<String> {
    let home = home_dir?;
    let cargo_bin = home.join(".cargo").join("bin");
    if !cargo_bin.is_dir() {
        return None;
    }
    let existing = current_path.unwrap_or_default();
    if std::env::split_paths(existing).any(|p| p == cargo_bin) {
        return None;
    }
    let mut paths = vec![cargo_bin];
    paths.extend(std::env::split_paths(existing).filter(|p| !p.as_os_str().is_empty()));
    std::env::join_paths(paths)
        .ok()
        .map(|s| s.to_string_lossy().into_owned())
}

/// Configures compiler environment for a specific quark worktree.
/// When `sccache` is available, partitions the target directory under `target/quarks/<quark_id>`
/// using [`SccacheGuard`], eliminating file lock serialization on `target/` between concurrent quarks
/// while sharing the compilation cache via `SCCACHE_DIR`.
/// When `sccache` is not present, falls back to the shared `target/` directory per Standard Model invariant.
pub fn shared_build_env_for_quark(cwd: &Path, quark_id: &str) -> Vec<(String, String)> {
    let mut env = vec![("CARGO_INCREMENTAL".to_string(), "0".to_string())];
    let main_root = crate::snapshot::main_repo_root(cwd).ok();
    if let Some(ref root) = main_root {
        if crate::env::is_sccache_available() {
            let guard = sccache_guard::SccacheGuard::new(root);
            for (k, v) in guard.build_env_for_quark(quark_id) {
                env.retain(|(ek, _)| ek != &k);
                env.push((k, v));
            }
            let sccache_dir = hadron_lattice::user_hadron_dir()
                .map(|d| d.join("sccache"))
                .unwrap_or_else(|| std::path::PathBuf::from("/tmp/hadron-sccache"));
            env.push(("SCCACHE_DIR".to_string(), sccache_dir.to_string_lossy().to_string()));
        } else {
            env.push((
                "CARGO_TARGET_DIR".to_string(),
                root.join("target").to_string_lossy().to_string(),
            ));
        }
        let resolved_target = env
            .iter()
            .find(|(k, _)| k == "CARGO_TARGET_DIR")
            .map(|(_, v)| PathBuf::from(v))
            .unwrap_or_else(|| root.join("target"));
        if root.join(".hadron").is_dir() && !quark_id.trim().is_empty() {
            let cache_mesh = build_cache::BuildCacheMesh::for_repo(root);
            let mesh_wt_dir = if cache_mesh.read_worktree_binding(quark_id).is_some() {
                Ok(cache_mesh.worktrees_root().join(quark_id))
            } else {
                cache_mesh.record_worktree_binding(quark_id, &resolved_target)
            };
            if let Ok(wt_cache_dir) = mesh_wt_dir {
                env.push((
                    "HADRON_BUILD_CACHE_MESH".to_string(),
                    wt_cache_dir.to_string_lossy().to_string(),
                ));
            }
        }
    }
    CompilerAccelerator::detect().apply_to_env(&mut env);

    // Allocate non-conflicting ephemeral ports for worktree services via PortMesh
    let mesh = port_mesh::PortMesh::new(30000..32000);
    if let Ok(alloc) = mesh.allocate(quark_id, &["HTTP", "DEBUG"]) {
        for (name, port) in alloc.bindings {
            env.push((format!("HADRON_PORT_{name}"), port.to_string()));
        }
    }

    if let Some(ref root) = main_root {
        let team = hadron_lattice::load_team_for_repo(root);
        hadron_lattice::sys::apply_team_resource_limits(&team, &mut env);
        if let Some(name) = team.git_author_name.as_deref().filter(|s| !s.trim().is_empty()) {
            env.push(("GIT_AUTHOR_NAME".to_string(), name.to_string()));
            env.push(("GIT_COMMITTER_NAME".to_string(), name.to_string()));
        }
        if let Some(email) = team.git_author_email.as_deref().filter(|s| !s.trim().is_empty()) {
            env.push(("GIT_AUTHOR_EMAIL".to_string(), email.to_string()));
            env.push(("GIT_COMMITTER_EMAIL".to_string(), email.to_string()));
        }
    }

    let home = hadron_lattice::user_home_dir();
    let current_path = std::env::var_os("PATH");
    if let Some(new_path) = prepend_cargo_bin_if_missing(home.as_deref(), current_path.as_deref()) {
        env.push(("PATH".to_string(), new_path));
    }

    env
}

/// How long a build artifact must sit unused before [`reap_build_artifacts`]
/// reclaims it.
///
/// **3 days, chosen from the measured distribution — 7 days reclaimed literally
/// nothing.** Measured 2026-07-25 on the live 107G `target/debug`, counting the
/// file atimes the sweep actually reads:
///
/// | | >1d | >3d | >5d | >7d |
/// |---|---|---|---|---|
/// | `deps/` | 44G | 35G | 22G | **0** |
/// | `incremental/` | 41G | 28G | 17G | **0** |
///
/// Nothing in the tree is older than ~6 days, because this box rebuilds
/// constantly — so any threshold at or above 6 days is a sweep that never fires.
/// 3 days reclaims ~64G today and costs one cold rebuild only for someone
/// returning to a branch they have not built in three days. A wrongly-deleted
/// artifact is never lost work, only a slower next build, which is what lets the
/// threshold be this aggressive.
pub const ARTIFACT_REAP_MIN_AGE: std::time::Duration = std::time::Duration::from_secs(3 * 24 * 60 * 60);

/// What one artifact sweep reclaimed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ArtifactReap {
    pub files_removed: u64,
    pub bytes_removed: u64,
}

/// Sweep stale entries out of `<repo_root>/target/debug/{incremental,deps,
/// .fingerprint,build}` (swept in that order — `incremental/` first, it is the
/// single largest reclaimable slice). Nothing has ever swept this dir: cargo has
/// no target-dir GC of its own (`-Zgc` is the `~/.cargo` *registry* cache, a
/// different thing entirely), so it only grows. Measured on this box before this
/// existed: **107G**, none of it older than 14 days, 22G untouched for >7 days.
///
/// **This is not primarily quark cleanup — it is ordinary build accumulation that
/// nothing collects, and most of it is not the quarks' doing.** `incremental/` is
/// 40G of the 107G and is **entirely human-origin**: [`shared_build_env`] sets
/// `CARGO_INCREMENTAL=0` for every quark subprocess and the merge gate, so neither
/// has ever written an incremental dir — only the human's own interactive builds
/// have. Of the rest (`deps/`, `.fingerprint/`, `build/`), attribution by the
/// object paths a `.d` file's dependencies name puts quark-worktree artifacts at
/// roughly 4% of attributable bytes; the remainder is the main checkout's own
/// accumulated builds. So the fix here is a general debug-artifact GC that cargo
/// itself lacks, not a per-quark cleanup — worth knowing before re-diagnosing this
/// as a quark-turn cost, which is the wrong story and cost real effort to correct.
///
/// Keyed on **access time, not modification time**. A fingerprint or rlib that a
/// build is still reusing has an old mtime (it was written once) but a fresh
/// atime (cargo reads it on every build to decide whether to reuse it) — an
/// mtime sweep would delete exactly the artifacts that are actively working.
/// This assumes the filesystem updates atime at all (a `relatime` mount, verified
/// on this box, does so at day granularity, which is the granularity this sweep
/// needs); a `noatime` mount would make every entry look permanently stale, and
/// this function does not defend against that.
///
/// **Safety here is structural, not measured**, unlike [`reap_idle_worktrees`]:
/// a build artifact has no unique content, so the worst outcome of deleting a
/// live one is a slower next build, not lost work. There is nothing to preserve,
/// so this does not reuse `is_dirty`/`commits_ahead`-style guards.
///
/// Takes `target/debug/.cargo-lock` **non-blocking** before touching anything: if
/// cargo already holds it, a build is in flight, and deleting artifacts out from
/// under a live build could delete a file mid-link. Returns `Ok(None)` in that
/// case — the whole sweep is skipped, not retried; the next daemon restart tries
/// again. Returns `Ok(Some(ArtifactReap::default()))` when there is nothing to
/// sweep (no `target/debug` yet, or nothing older than `min_age`).
pub fn reap_build_artifacts(repo_root: &Path, min_age: std::time::Duration) -> anyhow::Result<Option<ArtifactReap>> {
    reap_build_artifacts_maybe_dry(repo_root, min_age, false)
}

/// Subdirectories inside a Cargo profile target directory (`target/debug`, `target/release`)
/// that accumulate stale build artifacts over time.
const ARTIFACT_SWEEP_SUBDIRS: [&str; 5] = ["incremental", "deps", ".fingerprint", "build", "examples"];

/// [`reap_build_artifacts`], with `dry_run: true` reporting exactly what it would
/// reclaim (same walk, same staleness check) without deleting anything — the way
/// to get a trustworthy number off a production `target/debug` before letting the
/// deleting form run unattended. Both forms share this one implementation, so a
/// dry-run number can never diverge from what a real run actually does.
pub fn reap_build_artifacts_maybe_dry(
    repo_root: &Path,
    min_age: std::time::Duration,
    dry_run: bool,
) -> anyhow::Result<Option<ArtifactReap>> {
    // Windows 9P (`\\wsl.localhost\...`) rejects Win32 `LockFileEx` with `ERROR_INVALID_FUNCTION`
    // (`os error 1`) and makes walking `target/debug` across the VM boundary prohibitively slow.
    // Route WSL UNC paths through a native in-distro sweep using Linux `flock -n` and ext4 traversal.
    if let Some((distro, linux_root)) = hadron_lattice::wsl::parse_wsl_unc_path(repo_root) {
        return reap_build_artifacts_wsl(&distro, &linux_root, min_age, dry_run);
    }

    let cutoff = std::time::SystemTime::now()
        .checked_sub(min_age)
        .context("min_age is larger than the current time")?;
    let mut reap = ArtifactReap::default();

    for profile in ["debug", "release"] {
        let profile_dir = repo_root.join("target").join(profile);
        if !profile_dir.is_dir() {
            continue;
        }
        let lock_path = profile_dir.join(".cargo-lock");
        let _lock_file = match hold_target_lock(&lock_path)? {
            Some(held) => held,
            None => return Ok(None),
        };
        for sub in ARTIFACT_SWEEP_SUBDIRS {
            sweep_stale_entries(&profile_dir.join(sub), cutoff, dry_run, &mut reap)?;
        }
    }

    sweep_orphaned_worktree_targets(repo_root, dry_run, &mut reap)?;

    Ok(Some(reap))
}

/// Remove any orphaned `.hadron/trees/*/target` directories whose `.cargo-lock`
/// is not actively held by a running build.
///
/// Every quark worktree shares `<repo_root>/target` via `CARGO_TARGET_DIR`
/// ([`shared_build_env`]); a `<worktree>/target` directory only appears when an
/// un-isolated command or legacy session built locally inside the worktree,
/// stranding tens of GB of duplicate build artifacts per quark.
fn sweep_orphaned_worktree_targets(
    repo_root: &Path,
    dry_run: bool,
    reap: &mut ArtifactReap,
) -> anyhow::Result<()> {
    let trees = trees_dir(repo_root);
    let entries = match std::fs::read_dir(&trees) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e).with_context(|| format!("reading {}", trees.display())),
    };
    for entry in entries {
        let entry = entry.with_context(|| format!("reading an entry of {}", trees.display()))?;
        let wt_path = entry.path();
        if !wt_path.is_dir() {
            continue;
        }
        let wt_target = wt_path.join("target");
        if !wt_target.is_dir() {
            continue;
        }
        let mut locked = false;
        for profile in ["debug", "release"] {
            let lock_path = wt_target.join(profile).join(".cargo-lock");
            if lock_path.exists() {
                match hold_target_lock(&lock_path)? {
                    Some(held) => drop(held),
                    None => {
                        locked = true;
                        break;
                    }
                }
            }
        }
        if locked {
            continue;
        }
        let bytes = dir_size(&wt_target)?;
        if !dry_run {
            std::fs::remove_dir_all(&wt_target)
                .with_context(|| format!("removing orphaned worktree target {}", wt_target.display()))?;
        }
        reap.files_removed += 1;
        reap.bytes_removed += bytes;
    }
    Ok(())
}

/// Native Linux shell + `flock -n` + `python3` / `find` sweep executed inside WSL when
/// `repo_root` is a Windows WSL UNC path (`\\wsl.localhost\<distro>\<linux_root>`).
const WSL_ARTIFACT_REAP_SCRIPT: &str = r#"
set -e
cutoff="$1"
dry_run="$2"

try_lock_fd9() {
    lock_file="$1"
    i=0
    while [ "$i" -lt 20 ]; do
        exec 9>>"$lock_file"
        if flock -n 9; then
            return 0
        fi
        exec 9>&-
        sleep 0.025 2>/dev/null || sleep 1
        i=$((i + 1))
    done
    return 1
}

try_lock_fd8() {
    lock_file="$1"
    i=0
    while [ "$i" -lt 20 ]; do
        exec 8>>"$lock_file"
        if flock -n 8; then
            return 0
        fi
        exec 8>&-
        sleep 0.025 2>/dev/null || sleep 1
        i=$((i + 1))
    done
    return 1
}

if [ -d "target/debug" ]; then
    if ! try_lock_fd9 "target/debug/.cargo-lock"; then
        echo "LOCKED"
        exit 0
    fi
fi

if [ -d "target/release" ]; then
    if ! try_lock_fd8 "target/release/.cargo-lock"; then
        echo "LOCKED"
        exit 0
    fi
fi

python3 - "$cutoff" "$dry_run" << 'PYEOF'
import os, shutil, subprocess, sys

cutoff = float(sys.argv[1])
dry_run = sys.argv[2] == "1"
files_removed = 0
bytes_removed = 0

def newest_atime_and_size(path, is_dir):
    if not is_dir:
        st = os.lstat(path)
        return float(st.st_atime), int(st.st_size)
    newest = 0.0
    total = 0
    stack = [path]
    while stack:
        cur = stack.pop()
        try:
            with os.scandir(cur) as it:
                for child in it:
                    if child.is_dir(follow_symlinks=False):
                        stack.append(child.path)
                    else:
                        st = child.stat(follow_symlinks=False)
                        if st.st_atime > newest:
                            newest = float(st.st_atime)
                        total += int(st.st_size)
        except FileNotFoundError:
            pass
    return newest, total

def dir_size_only(path):
    if not os.path.isdir(path):
        try:
            return int(os.lstat(path).st_size)
        except FileNotFoundError:
            return 0
    total = 0
    stack = [path]
    while stack:
        cur = stack.pop()
        try:
            with os.scandir(cur) as it:
                for child in it:
                    if child.is_dir(follow_symlinks=False):
                        stack.append(child.path)
                    else:
                        total += int(child.stat(follow_symlinks=False).st_size)
        except FileNotFoundError:
            pass
    return total

for profile in ("target/debug", "target/release"):
    if not os.path.isdir(profile):
        continue
    for sub in ("incremental", "deps", ".fingerprint", "build", "examples"):
        cat_dir = os.path.join(profile, sub)
        if not os.path.isdir(cat_dir):
            continue
        with os.scandir(cat_dir) as it:
            for entry in it:
                is_dir = entry.is_dir(follow_symlinks=False)
                atime, sz = newest_atime_and_size(entry.path, is_dir)
                if atime >= cutoff:
                    continue
                if not dry_run:
                    if is_dir:
                        shutil.rmtree(entry.path)
                    else:
                        os.unlink(entry.path)
                files_removed += 1
                bytes_removed += sz

trees_dir = ".hadron/trees"
if os.path.isdir(trees_dir):
    with os.scandir(trees_dir) as it:
        for entry in it:
            if not entry.is_dir(follow_symlinks=False):
                continue
            wt_target = os.path.join(entry.path, "target")
            if not os.path.isdir(wt_target):
                continue
            locked = False
            for prof in ("debug", "release"):
                lock_path = os.path.join(wt_target, prof, ".cargo-lock")
                if os.path.exists(lock_path):
                    res = subprocess.run(["flock", "-n", lock_path, "true"])
                    if res.returncode != 0:
                        locked = True
                        break
            if locked:
                continue
            sz = dir_size_only(wt_target)
            if not dry_run:
                shutil.rmtree(wt_target)
            files_removed += 1
            bytes_removed += sz

print(f"OK {files_removed} {bytes_removed}")
PYEOF
"#;

fn reap_build_artifacts_wsl(
    distro: &str,
    linux_root: &Path,
    min_age: std::time::Duration,
    dry_run: bool,
) -> anyhow::Result<Option<ArtifactReap>> {
    let cutoff = std::time::SystemTime::now()
        .checked_sub(min_age)
        .context("min_age is larger than the current time")?;
    let cutoff_secs = cutoff
        .duration_since(std::time::SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs_f64();
    let cutoff_arg = format!("{cutoff_secs:.6}");
    let dry_arg = if dry_run { "1" } else { "0" };

    #[cfg(not(windows))]
    if !linux_root.is_dir() {
        let _ = distro;
        return Ok(Some(ArtifactReap::default()));
    }

    let cmd = hadron_lattice::wsl::wsl_sh_script_command(
        distro,
        linux_root,
        WSL_ARTIFACT_REAP_SCRIPT,
        &[&cutoff_arg, dry_arg],
    );

    let output = hadron_lattice::sys::process::run_bounded(
        cmd,
        std::time::Duration::from_secs(60),
        "WSL artifact sweep",
    )
    .with_context(|| format!("spawning WSL artifact sweep in {}", linux_root.display()))?;
    if output.timed_out {
        bail!(
            "WSL artifact sweep in {} timed out after 60s",
            linux_root.display(),
        );
    }
    let stdout = hadron_lattice::wsl::strip_wsl_noise(&String::from_utf8_lossy(&output.stdout));
    let stderr = hadron_lattice::wsl::strip_wsl_noise(&String::from_utf8_lossy(&output.stderr));
    if !output.success() {
        bail!(
            "WSL artifact sweep in {} failed: {}",
            linux_root.display(),
            stderr.trim()
        );
    }

    for line in stdout.lines().map(str::trim) {
        if line == "LOCKED" {
            return Ok(None);
        }
        if let Some(rest) = line.strip_prefix("OK ") {
            let mut parts = rest.split_whitespace();
            let files_removed: u64 = parts
                .next()
                .and_then(|s| s.parse().ok())
                .unwrap_or(0);
            let bytes_removed: u64 = parts
                .next()
                .and_then(|s| s.parse().ok())
                .unwrap_or(0);
            return Ok(Some(ArtifactReap {
                files_removed,
                bytes_removed,
            }));
        }
    }

    Ok(Some(ArtifactReap::default()))
}

/// How long the sweep keeps asking for `target/debug/.cargo-lock` before it
/// accepts that a build really is in flight: `LOCK_ATTEMPTS × LOCK_RETRY_PAUSE`.
///
/// **A single `try_lock` is not a reliable answer to "is cargo building?"** —
/// measured on this box, it reports `WouldBlock` with no holder at all. Reproduced
/// 2 runs in 12 of `cargo test -p hadron-gluon --lib`, 0 in 30 runs of the same
/// test alone and 0 in 8 single-threaded suite runs, so it needs concurrent load;
/// at the moment of failure `/proc/self/fd` held exactly ONE descriptor on that
/// inode — the one we had just opened ourselves. Root cause not established; what
/// is established is that one attempt is not enough. Waiting turns a false
/// "cargo is building" (which silently skips the whole sweep until the next
/// daemon start) into a real answer, and costs at most this long, once, at startup.
const LOCK_ATTEMPTS: u32 = 20;
const LOCK_RETRY_PAUSE: std::time::Duration = std::time::Duration::from_millis(25);

/// Take the same lock file cargo itself holds around the target dir, retrying for
/// up to [`LOCK_ATTEMPTS`] × [`LOCK_RETRY_PAUSE`]. `Ok(None)` means a build really
/// does hold it and the caller must not touch the directory.
///
/// Each attempt **re-opens** the path so it gets its own open file description.
/// That is load-bearing, not tidiness: hoisting the `open` out of the loop and
/// retrying `try_lock` on the same `File` fails 3 runs in 24 — and it fails
/// `a_briefly_held_lock_is_waited_out_rather_than_skipping_the_sweep`, i.e. a
/// description whose first `try_lock` failed does not reliably observe another
/// holder releasing the lock. Re-opening per attempt: 0 in 24.
fn hold_target_lock(lock_path: &Path) -> anyhow::Result<Option<std::fs::File>> {
    for attempt in 0..LOCK_ATTEMPTS {
        let file = std::fs::OpenOptions::new()
            .create(true)
            .write(true)
            .open(lock_path)
            .with_context(|| format!("opening {}", lock_path.display()))?;
        match file.try_lock() {
            Ok(()) => return Ok(Some(file)),
            Err(std::fs::TryLockError::WouldBlock) => {
                if attempt + 1 < LOCK_ATTEMPTS {
                    std::thread::sleep(LOCK_RETRY_PAUSE);
                }
            }
            Err(std::fs::TryLockError::Error(e)) => {
                // Network redirectors (e.g. Windows 9P `os error 1` / `ERROR_INVALID_FUNCTION`)
                // do not support advisory file locking; skip the sweep instead of erroring.
                if e.raw_os_error() == Some(1) || e.kind() == std::io::ErrorKind::Unsupported {
                    return Ok(None);
                }
                return Err(e).with_context(|| format!("locking {}", lock_path.display()));
            }
        }
    }
    Ok(None)
}

/// Where [`record_artifact_sweep`] appends, relative to the `.hadron/` dir.
pub const ARTIFACT_SWEEP_LOG: &str = "artifact-sweeps.log";

/// Append one line describing what a sweep reclaimed to
/// `<hadron_dir>/`[`ARTIFACT_SWEEP_LOG`].
///
/// The sweep deletes tens of GB, runs unattended on every daemon start, and its
/// only report was an `eprintln!` to whatever terminal launched the daemon —
/// `/dev/pts/0` on this box. So an hour after the first real run took
/// `target/debug` from 107G to 48G, the figure it printed was unrecoverable and
/// the run had to be reconstructed from surviving-sibling forensics. A run that
/// reclaimed nothing is recorded too: "it swept and found nothing" and "it never
/// ran" were indistinguishable, and telling them apart is half the value.
///
/// Append-only, and never read back by the daemon — this is an audit trail for
/// the human, not state.
pub fn record_artifact_sweep(hadron_dir: &Path, reap: &ArtifactReap) -> std::io::Result<()> {
    use std::io::Write;
    std::fs::create_dir_all(hadron_dir)?;
    let mut log = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(hadron_dir.join(ARTIFACT_SWEEP_LOG))?;
    let line = format!(
        "{} swept files={} bytes={}\n",
        chrono::Utc::now().to_rfc3339(),
        reap.files_removed,
        reap.bytes_removed,
    );
    log.write_all(line.as_bytes())
}

/// Remove every immediate child of `dir` whose **newest atime anywhere inside
/// it** is older than `cutoff` — a file is removed directly, a directory (e.g.
/// one `.fingerprint/<crate>-<hash>/` entry) is removed with everything inside
/// it. A missing `dir` (one of the four categories simply does not exist yet)
/// is not an error — there is nothing to sweep.
///
/// Deliberately NOT the entry's own atime for a directory. Confirmed live on a
/// real box (`touch -a` a `.fingerprint/<crate>-<hash>/` dir 8 days stale, then
/// run a cargo build that hits it as a pure cache hit): cargo reads one marker
/// file inside to verify the recorded hash, refreshing THAT file's atime, but
/// never touches the directory's own atime. A sweep keyed on the directory
/// entry alone would delete a fingerprint being reused every day.
fn sweep_stale_entries(
    dir: &Path,
    cutoff: std::time::SystemTime,
    dry_run: bool,
    reap: &mut ArtifactReap,
) -> anyhow::Result<()> {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e).with_context(|| format!("reading {}", dir.display())),
    };
    for entry in entries {
        let entry = entry.with_context(|| format!("reading an entry of {}", dir.display()))?;
        let path = entry.path();
        let atime = newest_atime(&path)?;
        if atime >= cutoff {
            continue;
        }
        let meta = entry.metadata().with_context(|| format!("stat-ing {}", path.display()))?;
        let bytes = dir_size(&path)?;
        if !dry_run {
            if meta.is_dir() {
                std::fs::remove_dir_all(&path).with_context(|| format!("removing {}", path.display()))?;
            } else {
                std::fs::remove_file(&path).with_context(|| format!("removing {}", path.display()))?;
            }
        }
        reap.files_removed += 1;
        reap.bytes_removed += bytes;
    }
    Ok(())
}

/// The most recent access time anywhere under `path` — `path`'s own atime for a
/// file, or the max of every entry's `newest_atime` (recursively) for a
/// directory, EXCLUDING the directory's own (see below — it is not signal, it is
/// noise this function's own traversal would otherwise inject). One live file
/// anywhere inside is enough to keep the whole directory looking used.
///
/// Safe to call repeatedly, including once as a dry run and again for real:
/// `symlink_metadata(..).accessed()` is a `stat`, not an `open`+read, and `stat`
/// does not update atime (confirmed on this box — probed a file's atime before
/// and after a bare `stat`, unchanged) — so measuring a file never changes what
/// the next measurement of it will see.
fn newest_atime(path: &Path) -> anyhow::Result<std::time::SystemTime> {
    let meta = std::fs::symlink_metadata(path).with_context(|| format!("stat-ing {}", path.display()))?;
    if !meta.is_dir() {
        return meta.accessed().with_context(|| format!("reading atime of {}", path.display()));
    }
    // A DIRECTORY'S OWN ATIME IS MEANINGLESS HERE and must not be part of the max.
    // Merely listing a directory bumps its atime — proven on this box: `touch -a -d
    // "8 days ago" dir; ls dir` moved the directory eight days forward while the
    // file inside stayed stale. `read_dir` below does exactly that, so seeding from
    // the directory made the sweep refresh the very timestamps it was about to
    // judge, and `.fingerprint/`, `incremental/` and `build/` became permanently
    // un-collectable — three of four categories, 41G of the 107G, measured.
    //
    // An empty directory therefore reports the epoch, i.e. maximally stale. That is
    // the right answer: a unit directory with no files left in it is dead.
    let mut newest = std::time::SystemTime::UNIX_EPOCH;
    for entry in std::fs::read_dir(path).with_context(|| format!("reading {}", path.display()))? {
        newest = newest.max(newest_atime(&entry?.path())?);
    }
    Ok(newest)
}

/// Total size in bytes of `path` — its own size if a file, or the recursive sum
/// of everything under it if a directory.
fn dir_size(path: &Path) -> anyhow::Result<u64> {
    let meta = std::fs::symlink_metadata(path).with_context(|| format!("stat-ing {}", path.display()))?;
    if !meta.is_dir() {
        return Ok(meta.len());
    }
    let mut total = 0u64;
    for entry in std::fs::read_dir(path).with_context(|| format!("reading {}", path.display()))? {
        total += dir_size(&entry?.path())?;
    }
    Ok(total)
}

/// Delete every `quark/*` branch already merged into `base`, and report the names.
///
/// **`-d`, never `-D`.** Lowercase refuses a branch whose commits are not in `base`,
/// which is exactly the guard we want: an errored turn's branch never reaches the
/// merge gate, and deleting it would silently destroy the only copy of that work.
/// Git also refuses a branch a worktree currently has checked out, so a live quark's
/// branch is safe by construction — which is why this runs at startup, not at land
/// time. Errors are swallowed per branch: a refusal is the guard doing its job, not
/// a failure of the sweep.
pub fn prune_merged_branches(repo_root: &Path, base: &str) -> anyhow::Result<Vec<String>> {
    let listed = git(
        repo_root,
        &["branch", "--list", "quark/*", "--merged", base, "--format=%(refname:short)"],
    )?;
    let mut pruned = Vec::new();
    for name in listed.lines().map(str::trim).filter(|l| !l.is_empty()) {
        // `git`, NOT `git_ok`: the latter maps a nonzero exit onto `Ok(None)`, so
        // `.is_ok()` on it is always true and this reported every refusal as a
        // deletion. Caught by `the_prune_skips_a_branch_a_worktree_has_checked_out`.
        if git(repo_root, &["branch", "-d", name]).is_ok() {
            pruned.push(name.to_string());
        }
    }
    Ok(pruned)
}

/// Sweep all merged `quark/*` branches into `base` using safe `-d` deletion.
pub fn sweep_merged_branches(repo_root: &Path, base: &str) -> anyhow::Result<Vec<String>> {
    prune_merged_branches(repo_root, base)
}

/// Archive an abandoned or unmerged branch with a permanent tag (`archive/<slug>`) before safe deletion.
pub fn archive_and_prune_branch(repo_root: &Path, branch: &str) -> anyhow::Result<String> {
    if !hadron_gatekeeper::is_safe_git_ref(branch) {
        anyhow::bail!("refusing unsafe git ref for archive_and_prune_branch: {branch:?}");
    }
    let sha = git(repo_root, &["rev-parse", "--verify", branch])?.trim().to_string();
    let slug = branch.trim_start_matches("refs/heads/").replace('/', "-");
    let tag_name = format!("archive/{}", slug);
    if !hadron_gatekeeper::is_safe_git_ref(&tag_name) {
        anyhow::bail!("refusing unsafe archive tag name: {tag_name:?}");
    }

    git(repo_root, &["tag", "-f", &tag_name, &sha])?;
    git(repo_root, &["branch", "-D", branch])?;

    Ok(tag_name)
}

/// Detach `wt`'s HEAD onto `base` after its branch has landed on `base`, releasing
/// the `quark/<id>/<ulid>` branch ref so [`prune_merged_branches`] (or squash branch
/// cleanup) can delete the landed branch immediately on the same turn rather than
/// stranding it until the quark receives a future assignment.
///
/// Refuses to detach if `wt` has uncommitted changes (`is_dirty`) so uncommitted work
/// is never disturbed.
pub fn detach_at_base(wt: &Worktree, base: &str) -> anyhow::Result<()> {
    if !hadron_gatekeeper::is_safe_git_ref(base) {
        anyhow::bail!("refusing unsafe git ref for detach_at_base: {base:?}");
    }
    if is_dirty(&wt.path)? {
        bail!(
            "refusing to detach dirty worktree {} at {base}",
            wt.path.display()
        );
    }
    git(&wt.path, &["checkout", "-q", "--detach", base])
        .with_context(|| format!("detaching worktree {} at {base}", wt.path.display()))?;
    Ok(())
}

/// Reset all quark worktrees onto `base` (detached HEAD) and archive+prune any
/// pre-clear `quark/*` branches when `/clear` starts a new session.
///
/// Any uncommitted edits in a worktree are snapshotted onto its current branch
/// before detaching, and unmerged `quark/*` branches are tagged under `archive/quark-...`
/// before deletion so no work is ever lost while ensuring the fresh session starts
/// without stale pre-clear branches triggering superseded-assignment merge gates.
pub fn reset_worktrees_on_clear(repo_root: &Path) -> anyhow::Result<Vec<String>> {
    let base = default_branch(repo_root);
    let mut archived = Vec::new();
    for wt in list(repo_root)? {
        let _ = git(&wt.path, &["rebase", "--abort"]);
        if is_dirty(&wt.path).unwrap_or(false) {
            let msg = format!(
                "{}: WIP snapshot before /clear session reset",
                wt.quark.as_str()
            );
            let _ = commit_turn(&wt, &msg);
        }
        let branch = wt.branch.clone();
        if detach_at_base(&wt, &base).is_ok() && !branch.is_empty() && branch != base {
            if let Ok(tag) = archive_and_prune_branch(repo_root, &branch) {
                archived.push(tag);
            }
        }
    }
    let _ = prune_merged_branches(repo_root, &base);
    Ok(archived)
}

/// Where a reap parks anything it had to move out of a tree before removing it.
/// Gitignored like the rest of `.hadron/`, so it never dirties the human's status.
pub fn reaped_dir(repo_root: &Path) -> PathBuf {
    repo_root.join(".hadron").join("reaped")
}

/// Ignored files `git worktree remove` would silently destroy, moved out to
/// [`reaped_dir`] first. Returns one note per rescued path.
///
/// `status --porcelain` — what [`is_dirty`] runs — EXCLUDES ignored paths, and
/// `worktree remove` does not check them either: an ignored file in a tree with an
/// empty porcelain status is simply gone, exit 0. **Untracked** files are already
/// safe (git refuses to remove a tree holding them), so ignored files are exactly
/// the gap. Sparing on their presence instead would make the reap a permanent no-op
/// — every live tree holds some, and among the junk are plan documents a quark wrote
/// into its own tree by mistake. Moving is a rename on the same filesystem, so a
/// large ignored directory costs nothing.
fn preserve_ignored(repo_root: &Path, wt: &Worktree) -> anyhow::Result<Vec<String>> {
    let listed = git(&wt.path, &["status", "--porcelain", "--ignored"])?;
    let mut moved = Vec::new();
    for rel in listed.lines().filter_map(|l| l.strip_prefix("!! ")).map(str::trim) {
        if rel.is_empty() {
            continue;
        }
        let to = reaped_dir(repo_root).join(wt.quark.as_str()).join(rel);
        if let Some(parent) = to.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::rename(wt.path.join(rel), &to)
            .with_context(|| format!("rescuing ignored {rel} to {}", to.display()))?;
        moved.push(format!("kept ignored {rel} in {}", to.display()));
    }
    Ok(moved)
}

/// Commits the tree's own reflog can still reach that `base` cannot, pinned under
/// `refs/reaped/<quark>/` so gc cannot take them. Returns one note per archived commit.
///
/// The containment guard proves the CURRENT head is safe and says nothing about a
/// commit orphaned by `--amend` or `reset` *inside* the tree. Its only holder is
/// `.git/worktrees/<id>/logs/HEAD`, which is per-worktree and which `worktree remove`
/// deletes — after which `gc` destroys the object. A Bypass quark drives git directly,
/// so this is reachable in normal operation, not a contrivance.
fn archive_orphans(repo_root: &Path, wt: &Worktree, base: &str) -> anyhow::Result<Vec<String>> {
    let Ok(log) = git(&wt.path, &["reflog", "show", "HEAD", "--format=%H"]) else {
        // No reflog to read is not proof of safety, but it is also not something we
        // can act on; the containment guard has already passed for HEAD.
        return Ok(Vec::new());
    };
    let mut archived: Vec<String> = Vec::new();
    for sha in log.lines().map(str::trim).filter(|s| !s.is_empty()) {
        if archived.iter().any(|note| note.contains(sha)) {
            continue;
        }
        if git(&wt.path, &["merge-base", "--is-ancestor", sha, base]).is_ok() {
            continue;
        }
        let refname = format!("refs/reaped/{}/{sha}", wt.quark.as_str());
        git(repo_root, &["update-ref", &refname, sha])
            .with_context(|| format!("archiving orphaned commit {sha} as {refname}"))?;
        archived.push(format!("archived orphaned commit {sha} as {refname}"));
    }
    Ok(archived)
}

/// What a reap did with one worktree whose quark is no longer taking turns.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reap {
    /// The directory is gone. Its branch held nothing the default branch does not
    /// already have, and no worktree holds the ref any more, so the merged-branch
    /// sweep that runs next deletes it too. `preserved` names everything that had to
    /// be moved or pinned first — empty for a tree that held only tracked, landed work.
    Removed { quark: QuarkId, path: PathBuf, preserved: Vec<String> },
    /// Left exactly where it is, with the reason — always because it holds something
    /// the default branch does not.
    Spared { quark: QuarkId, path: PathBuf, why: String },
}

/// Remove the worktrees of quarks that are not taking turns — **only** when the tree
/// holds nothing `base` does not already have.
///
/// This is the disk story at scale. A worktree is stable per quark, so N seats cost N
/// checkouts of the repo, and until this existed *nothing ever removed one*: [`ensure`]
/// creates, [`reclaim`] prunes only what git had already lost. Switch a seat off, or
/// delete it from the roster, and its checkout stays forever. Twenty seats in a
/// monorepo is twenty working trees, most of them for quarks nobody is using.
///
/// **Losslessness is the whole contract**, and it is two checks: a dirty tree is a
/// crashed quark's evidence, and a branch ahead of `base` is work the merge gate never
/// landed. Either one and the tree is SPARED and reported — this never trades work for
/// disk. What it removes is by construction recoverable: `ensure` recreates the tree on
/// the quark's next turn, and every commit in it is already on `base`.
pub fn reap_idle_worktrees(
    repo_root: &Path,
    keep: &[QuarkId],
    base: &str,
) -> anyhow::Result<Vec<Reap>> {
    let mut out = Vec::new();
    for wt in list(repo_root)? {
        if keep.contains(&wt.quark) {
            continue;
        }
        // Nothing here is swallowed: a check that cannot be answered spares the tree
        // and says why, because "I could not tell" must never read as "safe to delete".
        let why = match is_dirty(&wt.path) {
            Err(e) => Some(format!("cannot read its status: {e:#}")),
            Ok(true) => Some("uncommitted work".to_string()),
            // POSITIVE proof, and deliberately not `commits_ahead`: that one is built on
            // `git_ok`, which maps a nonzero exit onto `Ok(None)` → `0` → "nothing to
            // land", so a git failure would read as permission to delete. `merge-base
            // --is-ancestor` succeeds only when HEAD is genuinely contained in `base`;
            // "not an ancestor" and "git broke" both land in the Err arm and both spare.
            // It reads HEAD, not the branch name, so a detached tree is measured too.
            Ok(false) => match git(&wt.path, &["merge-base", "--is-ancestor", "HEAD", base]) {
                Ok(_) => None,
                Err(_) => Some(format!("cannot prove its HEAD is already on {base}")),
            },
        };
        // Rescue what `worktree remove` would take with it — ignored files it deletes
        // in silence, and commits held only by the per-worktree reflog it unlinks.
        // Both run BEFORE the removal, and a failure in either spares the tree.
        let mut preserved = Vec::new();
        let why = match why {
            Some(why) => Some(why),
            None => archive_orphans(repo_root, &wt, base)
                .and_then(|notes| {
                    preserved.extend(notes);
                    preserve_ignored(repo_root, &wt)
                })
                .and_then(|notes| {
                    preserved.extend(notes);
                    git(repo_root, &["worktree", "remove", &wt.path.to_string_lossy()])
                })
                .err()
                .map(|e| format!("nothing was removed — {e:#}")),
        };
        out.push(match why {
            Some(why) => Reap::Spared { quark: wt.quark, path: wt.path, why },
            None => Reap::Removed { quark: wt.quark, path: wt.path, preserved },
        });
    }
    if out.iter().any(|r| matches!(r, Reap::Removed { .. })) {
        if let Ok(surviving) = list(repo_root) {
            let active_ids: Vec<String> = surviving
                .into_iter()
                .map(|w| w.quark.as_str().to_string())
                .collect();
            if let Err(e) = build_cache::BuildCacheMesh::for_repo(repo_root).prune_stale_caches(&active_ids) {
                hadron_lattice::term::warn(
                    hadron_lattice::term::Source::Gluon,
                    &format!("pruning stale build_mesh caches failed (non-fatal): {e:#}"),
                );
            }
        }
    }
    Ok(out)
}

/// Startup reclamation. Prunes worktrees git has lost track of (the dir was deleted
/// behind its back), then REPORTS what survives — including any dirty tree left by
/// a crashed quark or a killed daemon.
///
/// It deliberately does not clean, reset, or delete: the engine cannot even name the
/// quark that panicked (a `JoinError` doesn't carry it), so cleanup can't ride the
/// crash path — and a half-finished turn's edits are evidence the human may want.
/// The next `ensure` for a *new* assignment will refuse a dirty tree loudly, which
/// is the right place for that decision.
pub fn reclaim(repo_root: &Path) -> anyhow::Result<Vec<Reclaimed>> {
    let _ = git(repo_root, &["worktree", "prune"]);
    let mut out = Vec::new();
    for wt in list(repo_root)? {
        let dirty = is_dirty(&wt.path).unwrap_or(false);
        out.push(Reclaimed { quark: wt.quark, path: wt.path, branch: wt.branch, dirty });
    }
    Ok(out)
}

/// This worktree's HEAD commit, or `None` in a repo with no commits.
pub fn head(path: &Path) -> Option<String> {
    git_ok(path, &["rev-parse", "--verify", "HEAD"]).ok().flatten()
}

fn copy_dir_recursive(src: &Path, dst: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dst)?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let ty = entry.file_type()?;
        if ty.is_symlink() {
            continue;
        }
        let target = dst.join(entry.file_name());
        if ty.is_dir() {
            copy_dir_recursive(&entry.path(), &target)?;
        } else if ty.is_file() {
            std::fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

/// If a quark running inside `<repo_root>/.hadron/trees/<id>` wrote to a worktree-local
/// `.hadron/{nucleus,docs,skills,preons,screenshots,scratch,artifacts}` path instead of `<repo_root>/.hadron/`,
/// rescue those shared artifacts up into `<repo_root>/.hadron/` and remove the nested
/// `<worktree>/.hadron/` directory so it is neither stranded nor committed to git.
pub fn reconcile_worktree_dot_hadron(wt_path: &Path) -> anyhow::Result<()> {
    let nested_hadron = wt_path.join(".hadron");
    let meta = match std::fs::symlink_metadata(&nested_hadron) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e).with_context(|| format!("stat-ing {}", nested_hadron.display())),
    };
    if meta.file_type().is_symlink() {
        std::fs::remove_file(&nested_hadron)
            .with_context(|| format!("removing symlink {}", nested_hadron.display()))?;
        return Ok(());
    }
    let Some(repo_root) = wt_path
        .parent()
        .filter(|p| p.file_name().and_then(|n| n.to_str()) == Some("trees"))
        .and_then(|p| p.parent())
        .filter(|p| p.file_name().and_then(|n| n.to_str()) == Some(".hadron"))
        .and_then(|p| p.parent())
    else {
        return Ok(());
    };
    let shared_hadron = repo_root.join(".hadron");
    for sub in ["nucleus", "docs", "skills", "preons", "screenshots", "scratch", "artifacts", "notebooks"] {
        let src = nested_hadron.join(sub);
        if let Ok(sub_meta) = std::fs::symlink_metadata(&src) {
            if sub_meta.file_type().is_dir() {
                copy_dir_recursive(&src, &shared_hadron.join(sub)).with_context(|| {
                    format!("reconciling {} into {}", src.display(), shared_hadron.display())
                })?;
            }
        }
    }
    std::fs::remove_dir_all(&nested_hadron)
        .with_context(|| format!("removing reconciled {}", nested_hadron.display()))?;
    Ok(())
}

/// End the turn on a commit. `Ok(None)` = nothing to commit — a pure-conversation
/// turn, a read-only `Ask`-posture turn, or a `Bypass` quark that already committed
/// its own work. Callers must therefore compare HEAD rather than assume *we* were
/// the ones who committed.
pub fn commit_turn(wt: &Worktree, message: &str) -> anyhow::Result<Option<String>> {
    commit_turn_with_author(wt, message, None, None)
}

/// Like [`commit_turn`], but applies optional Git author and committer name/email overrides.
pub fn commit_turn_with_author(
    wt: &Worktree,
    message: &str,
    author_name: Option<&str>,
    author_email: Option<&str>,
) -> anyhow::Result<Option<String>> {
    reconcile_worktree_dot_hadron(&wt.path)?;
    if !is_dirty(&wt.path)? {
        if !wt.branch.is_empty() && current_branch(&wt.path).as_deref() != Some(wt.branch.as_str()) {
            let _ = git(&wt.path, &["checkout", "-q", "-B", &wt.branch, "HEAD"]);
        }
        return Ok(None);
    }
    git(&wt.path, &["add", "-A"])?;
    let mut envs = Vec::new();
    if let Some(name) = author_name.filter(|s| !s.trim().is_empty()) {
        envs.push(("GIT_AUTHOR_NAME", name));
        envs.push(("GIT_COMMITTER_NAME", name));
    }
    if let Some(email) = author_email.filter(|s| !s.trim().is_empty()) {
        envs.push(("GIT_AUTHOR_EMAIL", email));
        envs.push(("GIT_COMMITTER_EMAIL", email));
    }
    crate::snapshot::git_with_env(&wt.path, &["commit", "-q", "-m", message], &envs)?;
    if !wt.branch.is_empty() && current_branch(&wt.path).as_deref() != Some(wt.branch.as_str()) {
        let _ = git(&wt.path, &["checkout", "-q", "-B", &wt.branch, "HEAD"]);
    }
    Ok(head(&wt.path))
}

/// Commit any dirty worktree changes as an atomic step checkpoint so multi-step
/// or interrupted autonomous turns never lose intermediate file progress.
/// Returns `Ok(Some(head_sha))` when a checkpoint commit was created, or `Ok(None)`
/// when the worktree was already clean.
pub fn checkpoint_atomic_step(
    worktree_path: &Path,
    quark: &QuarkId,
    summary: &str,
) -> anyhow::Result<Option<String>> {
    reconcile_worktree_dot_hadron(worktree_path)?;
    if !is_dirty(worktree_path)? {
        return Ok(None);
    }
    let clean_summary: String = summary
        .lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("atomic step checkpoint")
        .trim()
        .chars()
        .take(72)
        .collect();
    let msg = format!("chore({}): checkpoint — {}", quark.as_str(), clean_summary);
    git(worktree_path, &["add", "-A"])?;
    git(worktree_path, &["commit", "-q", "-m", &msg])?;
    Ok(head(worktree_path))
}

/// `git diff <base>...HEAD` — by construction exactly and only this quark's work on
/// this assignment. This is the authoritative attribution, and what the projection
/// shows the quark ("everything you have done so far"). The old `git diff HEAD`
/// (uncommitted changes) is empty once a turn ends on a commit, and under
/// concurrency it could show a *sibling's* edits.
pub fn branch_diff(wt: &Worktree, base: &str) -> anyhow::Result<String> {
    if !hadron_gatekeeper::is_safe_git_ref(base) {
        anyhow::bail!("refusing unsafe git ref for branch_diff: {base:?}");
    }
    if head(&wt.path).is_none() {
        return Ok(String::new());
    }
    let range = format!("{base}...HEAD");
    Ok(git_ok(&wt.path, &["diff", &range, "--"])?.unwrap_or_default())
}

/// How many commits this branch is ahead of `base` — the merge gate's "is there
/// anything to land?" question.
///
/// Propagates git failures and unparseable output as `Err` rather than collapsing
/// to `0`, so callers fail closed instead of assuming an unmeasurable branch has
/// no unlanded work.
pub fn commits_ahead(wt: &Worktree, base: &str) -> anyhow::Result<usize> {
    if !hadron_gatekeeper::is_safe_git_ref(base) {
        anyhow::bail!("refusing unsafe git ref for commits_ahead: {base:?}");
    }
    let range = format!("{base}..HEAD");
    let out = git(&wt.path, &["rev-list", "--count", &range])?;
    out.trim().parse::<usize>().with_context(|| {
        format!(
            "could not parse `git rev-list --count {range}` output {:?} in {}",
            out.trim(),
            wt.path.display()
        )
    })
}

/// The files this branch touched, relative to `base` — the `Kind::Edit` event's paths.
pub fn changed_paths(wt: &Worktree, base: &str) -> anyhow::Result<Vec<String>> {
    changed_files(&wt.path, base)
}

/// The files touched by a working tree path relative to `base`.
pub fn changed_files(path: &Path, base: &str) -> anyhow::Result<Vec<String>> {
    if !hadron_gatekeeper::is_safe_git_ref(base) {
        anyhow::bail!("refusing unsafe git ref for changed_files: {base:?}");
    }
    let range = format!("{base}...HEAD");
    let out = git_ok(path, &["diff", "--name-only", &range, "--"])?.unwrap_or_default();
    Ok(out.lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect())
}

/// Result of an in-flight background worktree rebase operation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RebaseOutcome {
    CleanFastForward { tree: PathBuf, new_head: String },
    AlreadyCurrent { tree: PathBuf },
    ConflictDetected { tree: PathBuf, conflicted_files: Vec<PathBuf> },
}

/// Stream background rebases across all active quark worktrees after a commit lands on base.
pub fn stream_rebase_to_active_worktrees(
    _repo_root: &Path,
    active_trees: &[PathBuf],
    base_branch: &str,
) -> Vec<RebaseOutcome> {
    let mut outcomes = Vec::new();

    for tree in active_trees {
        if !tree.exists() {
            continue;
        }

        // Get current branch in the worktree
        let current_branch = git_ok(tree, &["rev-parse", "--abbrev-ref", "HEAD"])
            .ok()
            .flatten()
            .map(|s| s.trim().to_string())
            .unwrap_or_default();

        if current_branch.is_empty() || current_branch == base_branch {
            continue;
        }

        let old_head = head(tree).unwrap_or_default();

        // Attempt rebase onto base_branch with autostash
        let rebase_res = git(tree, &["rebase", "--autostash", base_branch]);

        match rebase_res {
            Ok(_) => {
                let new_head = head(tree).unwrap_or_default();
                if new_head == old_head {
                    outcomes.push(RebaseOutcome::AlreadyCurrent {
                        tree: tree.clone(),
                    });
                } else {
                    outcomes.push(RebaseOutcome::CleanFastForward {
                        tree: tree.clone(),
                        new_head,
                    });
                }
            }
            Err(_) => {
                // Collect conflicted files
                let diff_out = git_ok(tree, &["diff", "--name-only", "--diff-filter=U"])
                    .ok()
                    .flatten()
                    .unwrap_or_default();

                let conflicted_files: Vec<PathBuf> = diff_out
                    .lines()
                    .map(|l| tree.join(l.trim()))
                    .filter(|p| !p.as_os_str().is_empty())
                    .collect();

                // Abort rebase to leave worktree in clean pre-rebase state
                let _ = git(tree, &["rebase", "--abort"]);

                outcomes.push(RebaseOutcome::ConflictDetected {
                    tree: tree.clone(),
                    conflicted_files,
                });
            }
        }
    }

    outcomes
}

/// Maximum number of touched file paths reported per sibling worktree in prompts.
pub const MAX_SIBLING_FILES_PER_PEER: usize = 12;

/// Collect active uncommitted and unmerged-ahead file paths across sibling quark
/// worktrees under `<repo_root>/.hadron/trees/*`, excluding `self_quark`.
/// Read-only and best-effort: git failures on individual sibling trees are skipped.
pub fn collect_sibling_touched_files(
    repo_root: &Path,
    self_quark: &QuarkId,
    base: &str,
) -> Vec<(String, Vec<String>)> {
    let dir = trees_dir(repo_root);
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut results: Vec<(String, Vec<String>)> = Vec::new();
    for entry in entries.flatten() {
        let peer_dir = entry.path();
        if !peer_dir.is_dir() || !peer_dir.join(".git").exists() {
            continue;
        }
        let Some(peer_name) = entry.file_name().to_str().map(|s| s.to_string()) else {
            continue;
        };
        if peer_name == self_quark.as_str() {
            continue;
        }
        let mut files: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();

        // 1. Uncommitted / untracked files in sibling working tree.
        if let Ok(Some(status_out)) = git_ok(&peer_dir, &["status", "--porcelain"]) {
            for line in status_out.lines() {
                if line.len() < 4 {
                    continue;
                }
                let raw_path = line[3..].trim();
                let path = raw_path
                    .rsplit_once(" -> ")
                    .map(|(_, new)| new)
                    .unwrap_or(raw_path)
                    .trim_matches('"');
                if !path.is_empty() && !path.starts_with(".hadron/") && path != ".hadron" {
                    files.insert(path.to_string());
                }
            }
        }

        // 2. Unmerged committed files ahead of `base` on the sibling's active branch.
        if hadron_gatekeeper::is_safe_git_ref(base) {
            if let Some(branch) = current_branch(&peer_dir) {
                if branch != base {
                    let range = format!("{base}...HEAD");
                    if let Ok(Some(diff_out)) = git_ok(&peer_dir, &["diff", "--name-only", &range, "--"]) {
                        for line in diff_out.lines() {
                            let path = line.trim();
                            if !path.is_empty() && !path.starts_with(".hadron/") && path != ".hadron" {
                                files.insert(path.to_string());
                            }
                        }
                    }
                }
            }
        }

        if !files.is_empty() {
            let total = files.len();
            let mut list: Vec<String> = files.into_iter().take(MAX_SIBLING_FILES_PER_PEER).collect();
            if total > MAX_SIBLING_FILES_PER_PEER {
                list.push(format!("… (+{} more)", total - MAX_SIBLING_FILES_PER_PEER));
            }
            results.push((peer_name, list));
        }
    }
    results.sort_by(|a, b| a.0.cmp(&b.0));
    results
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use tempfile::TempDir;

    /// A temp git repo with one commit on `main`, so HEAD and a default branch exist.
    pub(crate) fn git_repo() -> TempDir {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        git(root, &["init", "-q", "-b", "main"]).unwrap();
        std::fs::write(root.join("f.txt"), "x\n").unwrap();
        git(root, &["add", "."]).unwrap();
        git(root, &["commit", "-q", "-m", "init"]).unwrap();
        dir
    }

    fn q(id: &str) -> QuarkId {
        QuarkId::new(id)
    }

    /// The disk fix: a worktree's build env points at the MAIN checkout's `target/`,
    /// not at one of its own. Without this every quark grows a duplicate artifact
    /// tree (measured: 32–37 GB each, three of them).
    #[test]
    fn a_worktree_builds_into_the_main_checkouts_target() {
        let repo = git_repo();
        let wt = ensure(repo.path(), &q("opus"), "01AAA").unwrap();
        let env = shared_build_env(&wt.path);

        let target = env.iter().find(|(k, _)| k == "CARGO_TARGET_DIR").expect("target dir is set");
        // The main root is what git reports, so compare against the canonicalized
        // repo dir (stripping Windows `\\?\` verbatim prefixes and expanding 8.3 short names).
        let expected = hadron_lattice::sys::paths::canonicalize(repo.path())
            .unwrap()
            .join("target");
        let got_path = PathBuf::from(&target.1);
        let got_normalized = got_path
            .parent()
            .and_then(|p| hadron_lattice::sys::paths::canonicalize(p).ok())
            .map(|p| p.join(got_path.file_name().unwrap_or_default()))
            .unwrap_or(got_path);
        assert_eq!(
            got_normalized,
            expected,
            "the worktree must build into the main checkout's target, not {:?}",
            wt.path.join("target"),
        );
        assert!(
            !target.1.contains(".hadron/trees"),
            "a target under the worktree is exactly the 37 GB duplicate this prevents",
        );
        assert_eq!(
            env.iter().find(|(k, _)| k == "CARGO_INCREMENTAL").map(|(_, v)| v.as_str()),
            Some("0"),
            "a fresh branch per turn rebuilds incremental state more often than it reuses it",
        );
    }

    /// Outside a repo there is no main root to name, so we set no target dir at all
    /// and let cargo do what it always did — rather than inventing a path.
    #[test]
    fn shared_build_env_names_no_target_outside_a_repo() {
        let dir = tempfile::tempdir().unwrap();
        let env = shared_build_env(dir.path());
        assert!(env.iter().all(|(k, _)| k != "CARGO_TARGET_DIR"));
    }

    #[test]
    fn shared_build_env_for_quark_sets_valid_target_and_incremental_flags() {
        let repo = git_repo();
        let wt = ensure(repo.path(), &q("opus"), "01AAA").unwrap();
        let env = shared_build_env_for_quark(&wt.path, "opus");
        let target = env.iter().find(|(k, _)| k == "CARGO_TARGET_DIR").expect("target dir is set");
        assert!(target.1.contains("target"));
        assert_eq!(
            env.iter().find(|(k, _)| k == "CARGO_INCREMENTAL").map(|(_, v)| v.as_str()),
            Some("0")
        );
        let mesh_var = env
            .iter()
            .find(|(k, _)| k == "HADRON_BUILD_CACHE_MESH")
            .expect("HADRON_BUILD_CACHE_MESH is set for ensured quark worktree");
        assert!(mesh_var.1.contains("build_mesh"));
        let mesh = build_cache::BuildCacheMesh::for_repo(repo.path());
        let binding = mesh
            .read_worktree_binding("opus")
            .expect("BuildCacheMesh binding recorded on disk");
        assert_eq!(binding["worktree_id"], "opus");
    }

    #[test]
    fn shared_build_env_applies_team_cpu_thread_cap_and_low_priority() {
        let repo = git_repo();
        let wt = ensure(repo.path(), &q("opus"), "01CPU").unwrap();

        let find = |env: &[(String, String)], key: &str| {
            env.iter().find(|(k, _)| k == key).map(|(_, v)| v.clone())
        };

        // Default team: low priority enabled ("1"), Auto resolves to the bounded cap.
        let default_env = shared_build_env(&wt.path);
        let auto = hadron_lattice::default_auto_test_max_threads().to_string();
        assert_eq!(find(&default_env, "HADRON_TEST_LOW_PRIORITY").as_deref(), Some("1"));
        assert_eq!(find(&default_env, "CARGO_BUILD_JOBS"), Some(auto.clone()));
        assert_eq!(find(&default_env, "RUST_TEST_THREADS"), Some(auto));

        // Explicit `Some(0)` means uncapped: no thread vars at all.
        let mut uncapped = hadron_lattice::Team::default();
        uncapped.test_max_threads = Some(0);
        hadron_lattice::save_team(&repo.path().join(".hadron/team.json"), &uncapped).unwrap();
        let uncapped_env = shared_build_env(&wt.path);
        assert!(uncapped_env.iter().all(|(k, _)| k != "CARGO_BUILD_JOBS"));
        assert!(uncapped_env.iter().all(|(k, _)| k != "RUST_TEST_THREADS"));

        // Configure explicit thread cap and disable low priority in .hadron/team.json.
        let mut team = hadron_lattice::Team::default();
        team.test_low_priority = Some(false);
        team.test_max_threads = Some(4);
        hadron_lattice::save_team(&repo.path().join(".hadron/team.json"), &team).unwrap();

        for env in [
            shared_build_env(&wt.path),
            shared_build_env_for_quark(&wt.path, "opus"),
        ] {
            assert_eq!(
                env.iter()
                    .find(|(k, _)| k == "HADRON_TEST_LOW_PRIORITY")
                    .map(|(_, v)| v.as_str()),
                Some("0")
            );
            assert_eq!(
                env.iter()
                    .find(|(k, _)| k == "CARGO_BUILD_JOBS")
                    .map(|(_, v)| v.as_str()),
                Some("4")
            );
            assert_eq!(
                env.iter()
                    .find(|(k, _)| k == "RUST_TEST_THREADS")
                    .map(|(_, v)| v.as_str()),
                Some("4")
            );
            assert_eq!(
                env.iter()
                    .find(|(k, _)| k == "RAYON_NUM_THREADS")
                    .map(|(_, v)| v.as_str()),
                Some("4")
            );
        }
    }

    #[test]
    fn prepend_cargo_bin_if_missing_injects_only_when_existing_and_absent() {
        let home = tempfile::tempdir().unwrap();
        // Missing `.cargo/bin` -> returns None.
        assert_eq!(
            prepend_cargo_bin_if_missing(Some(home.path()), Some(std::ffi::OsStr::new("/usr/bin"))),
            None
        );

        let cargo_bin = home.path().join(".cargo").join("bin");
        std::fs::create_dir_all(&cargo_bin).unwrap();

        // Present on disk and absent from PATH -> prepended first.
        let existing_path = std::env::join_paths(["/usr/local/bin", "/usr/bin"]).unwrap();
        let updated = prepend_cargo_bin_if_missing(
            Some(home.path()),
            Some(existing_path.as_os_str()),
        )
        .expect("should prepend cargo bin");
        let parsed: Vec<PathBuf> = std::env::split_paths(&updated).collect();
        assert_eq!(parsed.first(), Some(&cargo_bin));
        assert!(parsed.contains(&PathBuf::from("/usr/bin")));

        // Empty PATH -> yields just `.cargo/bin`.
        let from_empty =
            prepend_cargo_bin_if_missing(Some(home.path()), None).expect("handles empty PATH");
        assert_eq!(PathBuf::from(from_empty), cargo_bin);

        // Already present in PATH -> returns None (no duplicate).
        assert_eq!(
            prepend_cargo_bin_if_missing(
                Some(home.path()),
                Some(std::ffi::OsString::from(&updated).as_os_str()),
            ),
            None
        );
    }

    /// A merged branch is swept; an unmerged one SURVIVES. The second half is the
    /// point: an errored turn never reaches the merge gate, and `-d` refusing it is
    /// the only thing standing between that work and deletion.
    #[test]
    fn the_prune_takes_merged_branches_and_spares_unmerged_work() {
        let repo = git_repo();
        let root = repo.path();

        // A merged branch: branch, then fast-forward main onto it.
        git(root, &["checkout", "-q", "-b", "quark/opus/01MERGED"]).unwrap();
        std::fs::write(root.join("merged.txt"), "landed\n").unwrap();
        git(root, &["add", "."]).unwrap();
        git(root, &["commit", "-q", "-m", "landed work"]).unwrap();
        git(root, &["checkout", "-q", "main"]).unwrap();
        git(root, &["merge", "-q", "--ff-only", "quark/opus/01MERGED"]).unwrap();

        // An unmerged branch: a turn that errored before the gate ever saw it.
        git(root, &["checkout", "-q", "-b", "quark/agy/01STRANDED"]).unwrap();
        std::fs::write(root.join("stranded.txt"), "never landed\n").unwrap();
        git(root, &["add", "."]).unwrap();
        git(root, &["commit", "-q", "-m", "work the gate never saw"]).unwrap();
        git(root, &["checkout", "-q", "main"]).unwrap();

        let pruned = prune_merged_branches(root, "main").unwrap();

        assert_eq!(pruned, vec!["quark/opus/01MERGED".to_string()]);
        let left = git(root, &["branch", "--list", "quark/*", "--format=%(refname:short)"]).unwrap();
        assert!(left.contains("quark/agy/01STRANDED"), "unmerged work must survive the sweep");
        assert!(!left.contains("quark/opus/01MERGED"));
    }

    /// A live quark's branch is checked out in its worktree, so git refuses to delete
    /// it even once it has landed — the sweep must survive that refusal, not abort on it.
    #[test]
    fn the_prune_skips_a_branch_a_worktree_has_checked_out() {
        let repo = git_repo();
        let wt = ensure(repo.path(), &q("opus"), "01LIVE").unwrap();
        // Branched from main with no commits of its own, so it counts as merged.
        let pruned = prune_merged_branches(repo.path(), "main").unwrap();

        assert!(pruned.is_empty(), "git refuses a checked-out branch; the sweep reports none");
        assert_eq!(current_branch(&wt.path).as_deref(), Some("quark/opus/01LIVE"));
    }

    /// The disk story at scale: a quark that is no longer taking turns keeps a full
    /// checkout of the repo forever. Reaping it also un-holds its branch, so the
    /// merged-branch sweep that runs next can finally delete the ref — one mechanism,
    /// not two.
    #[test]
    fn reap_removes_an_idle_tree_and_the_sweep_then_takes_its_branch() {
        let repo = git_repo();
        let root = repo.path();
        let live = ensure(root, &q("opus"), "01LIVE").unwrap();
        let idle = ensure(root, &q("codex"), "01IDLE").unwrap();
        // Canonicalize before reaping (while the directory exists) so Windows 8.3
        // short paths (`RUNNER~1`) and macOS `/var` symlinks match `git worktree list`.
        let expected_idle_path = hadron_lattice::sys::paths::canonicalize(&idle.path).unwrap();

        let reaped = reap_idle_worktrees(root, &[q("opus")], "main").unwrap();

        assert_eq!(reaped.len(), 1, "expected exactly one reaped tree, got {reaped:?}");
        match &reaped[0] {
            Reap::Removed { quark, path, preserved } => {
                assert_eq!(quark, &q("codex"));
                assert!(
                    preserved.is_empty(),
                    "a tree holding only tracked, landed work needs nothing rescued"
                );
                let got = path.to_string_lossy().replace('\\', "/");
                let want = expected_idle_path.to_string_lossy().replace('\\', "/");
                #[cfg(windows)]
                assert!(
                    got.eq_ignore_ascii_case(&want),
                    "reaped path mismatch: left={got:?} right={want:?}"
                );
                #[cfg(not(windows))]
                assert_eq!(got, want, "reaped path mismatch");
            }
            other => panic!("expected Reap::Removed, got {other:?}"),
        }
        assert!(!idle.path.exists(), "the idle tree is gone from disk");
        assert!(live.path.is_dir(), "a quark still taking turns keeps its tree");

        let pruned = prune_merged_branches(root, "main").unwrap();
        assert_eq!(
            pruned,
            vec!["quark/codex/01IDLE".to_string()],
            "no worktree holds the branch now, so the existing sweep takes it",
        );
    }

    /// Losslessness, half one: a crashed quark's uncommitted edits are evidence. The
    /// tree is spared and named, never removed to save disk.
    #[test]
    fn reap_spares_an_idle_tree_with_uncommitted_work() {
        let repo = git_repo();
        let idle = ensure(repo.path(), &q("codex"), "01IDLE").unwrap();
        std::fs::write(idle.path.join("half-done.txt"), "mid-turn\n").unwrap();

        let reaped = reap_idle_worktrees(repo.path(), &[], "main").unwrap();

        assert!(idle.path.is_dir(), "uncommitted work is never destroyed to reclaim disk");
        assert!(
            matches!(reaped.as_slice(), [Reap::Spared { why, .. }] if why.contains("uncommitted")),
            "expected a spared-with-reason, got {reaped:?}",
        );
    }

    /// Losslessness, half two: a branch ahead of the default branch is work the merge
    /// gate never landed. Removing the tree would un-hold the ref, and `-d` would then
    /// be the only thing standing between that work and the next sweep.
    #[test]
    fn reap_spares_an_idle_tree_whose_branch_has_not_landed() {
        let repo = git_repo();
        let idle = ensure(repo.path(), &q("codex"), "01IDLE").unwrap();
        std::fs::write(idle.path.join("work.txt"), "never landed\n").unwrap();
        commit_turn(&idle, "codex: work the gate never saw").unwrap().unwrap();

        let reaped = reap_idle_worktrees(repo.path(), &[], "main").unwrap();

        assert!(idle.path.is_dir(), "unlanded commits keep their tree");
        assert!(
            matches!(reaped.as_slice(), [Reap::Spared { why, .. }] if why.contains("not")),
            "expected a spared-with-reason, got {reaped:?}",
        );
    }

    /// `status --porcelain` — what `is_dirty` runs — EXCLUDES ignored paths, and
    /// `git worktree remove` deletes them without a word. Proven in a scratch repo: an
    /// ignored `secret.log` in a tree whose porcelain status is empty is gone after a
    /// clean `worktree remove`, exit 0. Sparing on ignored files instead would make the
    /// reap a permanent no-op — every live tree here holds some (`.hadron/*.lock`,
    /// `.remember/`, and plan docs a quark wrote into its own tree by mistake).
    #[test]
    fn reap_preserves_ignored_files_before_removing_the_tree() {
        let repo = git_repo();
        let root = repo.path();
        std::fs::write(root.join(".gitignore"), "*.log\n").unwrap();
        git(root, &["add", "."]).unwrap();
        git(root, &["commit", "-q", "-m", "ignore logs"]).unwrap();
        let idle = ensure(root, &q("codex"), "01IDLE").unwrap();
        std::fs::write(idle.path.join("secret.log"), "irreplaceable\n").unwrap();

        let reaped = reap_idle_worktrees(root, &[], "main").unwrap();

        assert!(!idle.path.exists(), "the tree is still reaped");
        let kept = reaped_dir(root).join("codex").join("secret.log");
        assert_eq!(
            std::fs::read_to_string(&kept).ok().as_deref(),
            Some("irreplaceable\n"),
            "the ignored file must survive at {}, got {reaped:?}",
            kept.display(),
        );
    }

    /// `merge-base --is-ancestor HEAD base` proves the CURRENT head is safe and says
    /// nothing about a commit orphaned by `--amend`/`reset` inside the tree. Its only
    /// holder is `.git/worktrees/<id>/logs/HEAD`, which is per-worktree and which
    /// `git worktree remove` deletes — proven end-to-end in a scratch repo: amend, land
    /// the new HEAD, remove the tree, `gc --prune=now`, and `cat-file -e <orphan>` fails.
    #[test]
    fn reap_archives_a_commit_orphaned_inside_the_tree() {
        let repo = git_repo();
        let root = repo.path();
        let idle = ensure(root, &q("codex"), "01IDLE").unwrap();
        std::fs::write(idle.path.join("w.txt"), "v1\n").unwrap();
        commit_turn(&idle, "codex: v1").unwrap().unwrap();
        let orphan = git(&idle.path, &["rev-parse", "HEAD"]).unwrap().trim().to_string();
        std::fs::write(idle.path.join("w.txt"), "v2\n").unwrap();
        git(&idle.path, &["add", "."]).unwrap();
        git(&idle.path, &["commit", "-q", "--amend", "-m", "codex: v2"]).unwrap();
        // The amended HEAD lands, so the reap's containment guard passes.
        git(root, &["merge", "-q", "--no-ff", "-m", "merge", &idle.branch]).unwrap();

        let reaped = reap_idle_worktrees(root, &[], "main").unwrap();

        assert!(!idle.path.exists(), "the tree is still reaped, got {reaped:?}");
        git(root, &["reflog", "expire", "--expire=now", "--all"]).unwrap();
        let _ = git(root, &["gc", "--prune=now"]);
        assert!(
            git(root, &["cat-file", "-e", &orphan]).is_ok(),
            "the orphaned commit {orphan} must survive gc via an archive ref",
        );
    }

    /// The one that discriminates. `commits_ahead` is built on `git_ok`, which maps a
    /// nonzero exit onto `Ok(None)` → `0` → "nothing to land" — so a measurement that
    /// FAILS reads as permission to delete. Give it a base no git command can resolve:
    /// the positive `merge-base --is-ancestor` proof spares the tree, the counting one
    /// removes it. Same family as `git_ok-makes-is_ok-always-true`.
    #[test]
    fn reap_spares_a_tree_it_cannot_measure_against_base() {
        let repo = git_repo();
        let idle = ensure(repo.path(), &q("codex"), "01IDLE").unwrap();

        let reaped = reap_idle_worktrees(repo.path(), &[], "no-such-base").unwrap();

        assert!(idle.path.is_dir(), "a tree nobody could measure is never removed");
        assert!(
            matches!(reaped.as_slice(), [Reap::Spared { .. }]),
            "expected a spared tree, got {reaped:?}",
        );
    }

    /// The measurement reads HEAD, not the branch name. A detached tree reports an
    /// empty branch from [`list`], so anything keyed on the branch would measure
    /// nothing and read it as landed — and a commit on a detached HEAD is precisely
    /// the work nothing else can find.
    #[test]
    fn reap_spares_an_idle_tree_holding_a_commit_on_a_detached_head() {
        let repo = git_repo();
        let idle = ensure(repo.path(), &q("codex"), "01IDLE").unwrap();
        std::fs::write(idle.path.join("work.txt"), "unreachable\n").unwrap();
        commit_turn(&idle, "codex: work on a branch it is about to leave").unwrap().unwrap();
        git(&idle.path, &["checkout", "-q", "--detach"]).unwrap();

        let reaped = reap_idle_worktrees(repo.path(), &[], "main").unwrap();

        assert!(idle.path.is_dir(), "a detached HEAD's commit is still work");
        assert!(
            matches!(reaped.as_slice(), [Reap::Spared { .. }]),
            "expected a spared tree, got {reaped:?}",
        );
    }

    #[test]
    fn ensure_creates_a_worktree_on_a_new_branch() {
        let repo = git_repo();
        let wt = ensure(repo.path(), &q("opus"), "01AAA").unwrap();
        assert!(wt.path.is_dir(), "the worktree exists on disk");
        assert_eq!(wt.path, repo.path().join(".hadron/trees/opus"));
        assert_eq!(wt.branch, "quark/opus/01AAA");
        assert_eq!(current_branch(&wt.path).as_deref(), Some("quark/opus/01AAA"));
        // The default branch is untouched by the quark's checkout.
        assert_eq!(current_branch(repo.path()).as_deref(), Some("main"));
    }

    /// A worktree checked out inside the (gitignored) `.hadron/` does NOT contain a
    /// `.hadron/` of its own — the dir is in no commit — so there is no recursion.
    /// Flagged as risk-to-verify in the plan; verified here.
    #[test]
    fn a_worktree_under_dot_hadron_does_not_recurse() {
        let repo = git_repo();
        std::fs::create_dir_all(repo.path().join(".hadron")).unwrap();
        std::fs::write(repo.path().join(".hadron/field.jsonl"), "{}\n").unwrap();
        let wt = ensure(repo.path(), &q("opus"), "01AAA").unwrap();
        assert!(!wt.path.join(".hadron").exists(), "no nested .hadron in the checkout");
        // …and the quark's tree is clean: the parent's .hadron is not visible in it.
        assert!(!is_dirty(&wt.path).unwrap());
    }

    /// THE idempotency case: a quark paused for a permission grant must resume in the
    /// same tree, on the same branch, with its uncommitted work still there.
    #[test]
    fn ensure_is_idempotent_for_the_same_assignment() {
        let repo = git_repo();
        let a = ensure(repo.path(), &q("opus"), "01AAA").unwrap();
        std::fs::write(a.path.join("half-done.txt"), "mid-turn\n").unwrap();

        let b = ensure(repo.path(), &q("opus"), "01AAA").unwrap();
        assert_eq!(a, b, "same path, same branch, no error");
        assert!(b.path.join("half-done.txt").exists(), "the paused work survived");
    }

    #[test]
    fn ensure_snapshots_a_dirty_tree_instead_of_refusing_the_new_assignment() {
        let repo = git_repo();
        let a = ensure(repo.path(), &q("opus"), "01AAA").unwrap();
        std::fs::write(a.path.join("uncommitted.txt"), "stray\n").unwrap();

        let b = ensure(repo.path(), &q("opus"), "01BBB").expect("snapshots dirty tree and cuts new branch");
        assert_eq!(b.branch, "quark/opus/01BBB");
        assert_eq!(b.path, a.path);

        // The dirty file was committed on the previous branch `01AAA`…
        let show = git(repo.path(), &["show", "quark/opus/01AAA:uncommitted.txt"]).unwrap();
        assert_eq!(show.trim(), "stray");

        // …and is NOT present on the new branch `01BBB` (which branched clean from main).
        assert!(!b.path.join("uncommitted.txt").exists());
        assert_eq!(current_branch(&b.path).as_deref(), Some("quark/opus/01BBB"));
    }

    #[test]
    fn ensure_refuses_a_turn_with_no_assignment() {
        let repo = git_repo();
        assert!(ensure(repo.path(), &q("opus"), "").is_err());
    }

    #[test]
    fn two_quarks_get_distinct_worktrees() {
        let repo = git_repo();
        let a = ensure(repo.path(), &q("opus"), "01AAA").unwrap();
        let b = ensure(repo.path(), &q("agy"), "01BBB").unwrap();
        assert_ne!(a.path, b.path);
        assert_ne!(a.branch, b.branch);

        std::fs::write(a.path.join("a.txt"), "from a\n").unwrap();
        assert!(!b.path.join("a.txt").exists(), "an edit in one is invisible in the other");
    }

    /// The anti-`reset --hard` test. Assignment A commits and is NOT merged; a new
    /// assignment B then runs. A's branch must still resolve, and still contain A's
    /// commit — otherwise the merge gate's "denied merge? the branch stays" promise
    /// is a lie.
    #[test]
    fn a_new_assignment_does_not_destroy_the_previous_branch() {
        let repo = git_repo();
        let a = ensure(repo.path(), &q("opus"), "01AAA").unwrap();
        std::fs::write(a.path.join("a.txt"), "work\n").unwrap();
        let sha = commit_turn(&a, "opus: did A").unwrap().expect("committed");

        let b = ensure(repo.path(), &q("opus"), "01BBB").unwrap();
        assert_eq!(b.branch, "quark/opus/01BBB");
        assert_eq!(b.path, a.path, "same stable path");

        // A's branch still points at A's commit…
        let a_head = git(repo.path(), &["rev-parse", "quark/opus/01AAA"]).unwrap();
        assert_eq!(a_head, sha);
        // …and B branched from main, so it does not carry A's file.
        assert!(!b.path.join("a.txt").exists());
        assert_eq!(commits_ahead(&b, "main").unwrap(), 0);
    }

    /// Git gives us the first line of defence for free: `main` is already checked out
    /// in the parent worktree, so a plain `git checkout main` inside a quark's tree is
    /// *refused by git itself*. Forcing it takes `--ignore-other-worktrees`, which is
    /// exactly what a determined human — or a Bypass-mode CLI — would have to do.
    ///
    /// `ensure` then RECOVERS rather than erroring: it checks the quark back onto its
    /// own branch. That is strictly better than refusing to run — the post-condition
    /// (a quark never works on the default branch) holds either way, which is what
    /// `assert_not_default_branch` exists to guarantee.
    #[test]
    fn a_quark_forced_onto_the_default_branch_is_put_back_on_its_own() {
        let repo = git_repo();
        let wt = ensure(repo.path(), &q("opus"), "01AAA").unwrap();

        // Git refuses the plain checkout on its own.
        assert!(git(&wt.path, &["checkout", "-q", "main"]).is_err(), "git blocks it first");

        // Force past git, as a Bypass CLI could.
        git(&wt.path, &["checkout", "-q", "--ignore-other-worktrees", "main"]).unwrap();
        assert_eq!(current_branch(&wt.path).as_deref(), Some("main"), "it really is on main");

        // The next turn puts it back where it belongs, and never works on main.
        let again = ensure(repo.path(), &q("opus"), "01AAA").unwrap();
        assert_eq!(again.branch, "quark/opus/01AAA");
        assert_eq!(current_branch(&wt.path).as_deref(), Some("quark/opus/01AAA"));
    }

    /// The post-condition itself, exercised directly: a quark sitting on the default
    /// branch is a hard error, because a commit there lands in the human's history.
    #[test]
    fn the_guard_refuses_the_default_branch() {
        let repo = git_repo();
        let wt = ensure(repo.path(), &q("opus"), "01AAA").unwrap();
        git(&wt.path, &["checkout", "-q", "--ignore-other-worktrees", "main"]).unwrap();
        let err = assert_not_default_branch(&wt.path, repo.path()).unwrap_err().to_string();
        assert!(err.contains("default branch"), "refused: {err}");
    }

    #[test]
    fn detached_head_is_refused() {
        let repo = git_repo();
        let wt = ensure(repo.path(), &q("opus"), "01AAA").unwrap();
        let sha = head(&wt.path).unwrap();
        git(&wt.path, &["checkout", "-q", "--detach", &sha]).unwrap();
        let err = assert_not_default_branch(&wt.path, repo.path()).unwrap_err().to_string();
        assert!(err.contains("detached"), "refused: {err}");
    }

    #[test]
    fn reclaim_prunes_an_orphaned_worktree() {
        let repo = git_repo();
        let wt = ensure(repo.path(), &q("opus"), "01AAA").unwrap();
        // Kill the tree behind git's back, as a crashed machine would.
        std::fs::remove_dir_all(&wt.path).unwrap();
        assert_eq!(list(repo.path()).unwrap().len(), 1, "git still records it");

        let reclaimed = reclaim(repo.path()).unwrap();
        assert!(reclaimed.is_empty(), "the orphan is gone");
        assert!(list(repo.path()).unwrap().is_empty(), "git's worktree list is clean");
    }

    #[test]
    fn reclaim_reports_but_does_not_destroy_a_dirty_tree() {
        let repo = git_repo();
        let wt = ensure(repo.path(), &q("opus"), "01AAA").unwrap();
        std::fs::write(wt.path.join("half.txt"), "crashed mid-turn\n").unwrap();

        let reclaimed = reclaim(repo.path()).unwrap();
        assert_eq!(reclaimed.len(), 1);
        assert!(reclaimed[0].dirty, "the dirty tree is REPORTED");
        assert_eq!(reclaimed[0].branch, "quark/opus/01AAA");
        assert!(wt.path.join("half.txt").exists(), "and NOT destroyed");
    }

    #[test]
    fn commit_turn_is_none_when_there_is_nothing_to_commit() {
        let repo = git_repo();
        let wt = ensure(repo.path(), &q("opus"), "01AAA").unwrap();
        assert_eq!(commit_turn(&wt, "opus: said hello").unwrap(), None);
        assert_eq!(commits_ahead(&wt, "main").unwrap(), 0);
    }

    #[test]
    fn branch_diff_is_the_whole_assignment_not_the_working_diff() {
        let repo = git_repo();
        let wt = ensure(repo.path(), &q("opus"), "01AAA").unwrap();
        std::fs::write(wt.path.join("a.txt"), "one\n").unwrap();
        commit_turn(&wt, "opus: turn 1").unwrap().unwrap();

        // Committed, so `git diff HEAD` (the old working_diff) is empty…
        assert_eq!(crate::snapshot::working_diff(&wt.path).unwrap(), "");
        // …but the branch diff still shows the whole assignment.
        let diff = branch_diff(&wt, "main").unwrap();
        assert!(diff.contains("a.txt"), "branch diff carries turn 1: {diff}");
        assert!(diff.contains("+one"));
        assert_eq!(changed_paths(&wt, "main").unwrap(), vec!["a.txt".to_string()]);
        assert_eq!(commits_ahead(&wt, "main").unwrap(), 1);
    }

    // ---- reap_build_artifacts ----

    use std::fs::{File, FileTimes};
    use std::time::{Duration, SystemTime};

    /// Write `path` (creating parent dirs) with `contents`, then back-date its
    /// access time by `age` — the only way to make a freshly-created test fixture
    /// look like a stale build artifact.
    fn write_aged(path: &Path, contents: &[u8], age: Duration) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, contents).unwrap();
        let f = File::options().write(true).open(path).unwrap();
        let when = SystemTime::now() - age;
        f.set_times(FileTimes::new().set_accessed(when).set_modified(when)).unwrap();
    }

    /// Update a directory's access and modified timestamps portably, closing the
    /// directory handle before returning so Windows `remove_dir_all` can delete it.
    fn set_dir_times(dir: &Path, when: SystemTime) {
        #[cfg(windows)]
        let dir_handle = {
            use std::os::windows::fs::OpenOptionsExt;
            const FILE_WRITE_ATTRIBUTES: u32 = 0x0000_0100;
            const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
            std::fs::OpenOptions::new()
                .access_mode(FILE_WRITE_ATTRIBUTES)
                .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
                .open(dir)
                .unwrap()
        };
        #[cfg(not(windows))]
        let dir_handle = File::open(dir).unwrap();
        dir_handle
            .set_times(FileTimes::new().set_accessed(when).set_modified(when))
            .unwrap();
    }

    #[test]
    fn a_missing_target_dir_is_nothing_to_sweep() {
        let repo = tempfile::tempdir().unwrap();
        let reap = reap_build_artifacts(repo.path(), ARTIFACT_REAP_MIN_AGE).unwrap();
        assert_eq!(reap, Some(ArtifactReap::default()));
    }

    #[test]
    fn a_stale_file_is_removed_and_counted() {
        let repo = tempfile::tempdir().unwrap();
        let debug = repo.path().join("target").join("debug");
        write_aged(&debug.join("deps").join("stale.rlib"), b"0123456789", Duration::from_secs(10 * 86400));

        let reap = reap_build_artifacts(repo.path(), Duration::from_secs(7 * 86400)).unwrap().unwrap();
        assert_eq!(reap, ArtifactReap { files_removed: 1, bytes_removed: 10 });
        assert!(!debug.join("deps").join("stale.rlib").exists());
    }

    #[test]
    fn a_fresh_file_is_spared() {
        let repo = tempfile::tempdir().unwrap();
        let debug = repo.path().join("target").join("debug");
        // 1 day old, well inside the 7-day threshold — must survive.
        write_aged(&debug.join("deps").join("fresh.rlib"), b"x", Duration::from_secs(86400));

        let reap = reap_build_artifacts(repo.path(), Duration::from_secs(7 * 86400)).unwrap().unwrap();
        assert_eq!(reap, ArtifactReap::default(), "a fresh entry must not be swept");
        assert!(debug.join("deps").join("fresh.rlib").exists());
    }

    #[test]
    fn a_stale_fingerprint_directory_is_removed_wholesale_and_its_bytes_summed() {
        let repo = tempfile::tempdir().unwrap();
        let debug = repo.path().join("target").join("debug");
        let fp = debug.join(".fingerprint").join("hadron-gluon-abcd1234");
        // Every file inside, and the directory itself, uniformly 10 days stale.
        write_aged(&fp.join("lib-hadron_gluon.json"), b"12345", Duration::from_secs(10 * 86400));
        write_aged(&fp.join("invoked.timestamp"), b"12", Duration::from_secs(10 * 86400));
        let old = SystemTime::now() - Duration::from_secs(10 * 86400);
        set_dir_times(&fp, old);

        let reap = reap_build_artifacts(repo.path(), Duration::from_secs(7 * 86400)).unwrap().unwrap();
        assert_eq!(reap, ArtifactReap { files_removed: 1, bytes_removed: 7 });
        assert!(!fp.exists());
    }

    /// The bug found live on the real box: `cargo build`ing a crate whose
    /// fingerprint is already up to date touches ONE file inside its
    /// `.fingerprint/<crate>-<hash>/` directory (verifying the recorded hash) but
    /// never the directory's own atime — confirmed with `touch -a` + a real cargo
    /// build against this box's actual target dir. A sweep keyed on the
    /// directory's own atime would therefore delete a fingerprint a crate is
    /// being rebuilt against every day, forcing a full rebuild it never needed.
    /// The mirror of the test below, and the one that was missing: a directory
    /// whose OWN atime is fresh but whose every file is stale must still be swept.
    ///
    /// A directory's atime is bumped by merely listing it — proven on this box:
    /// `touch -a -d "8 days ago" dir; ls dir` moved the directory's atime eight
    /// days forward while the file inside stayed stale. `read_dir` does the same,
    /// so **the sweep's own walk refreshes every directory it inspects**, as does
    /// any `ls`, `du`, or backup. Seeding the staleness check with the directory's
    /// own atime therefore made `.fingerprint/`, `incremental/` and `build/`
    /// permanently un-collectable — three of the four categories, and 41G of the
    /// 107G. Only the atimes of FILES mean anything here.
    #[test]
    fn a_directory_touched_by_a_mere_listing_is_still_swept_if_its_contents_are_stale() {
        let repo = tempfile::tempdir().unwrap();
        let debug = repo.path().join("target").join("debug");
        let unit = debug.join("incremental").join("hadron_lattice-abcd1234");
        write_aged(&unit.join("dep-graph.bin"), b"stale", Duration::from_secs(10 * 86400));
        write_aged(&unit.join("query-cache.bin"), b"stale", Duration::from_secs(10 * 86400));
        // The directory itself looks brand new — exactly what a `read_dir`/`ls` leaves behind.
        let now = SystemTime::now();
        set_dir_times(&unit, now);

        let reap = reap_build_artifacts(repo.path(), Duration::from_secs(3 * 86400))
            .unwrap()
            .unwrap();
        assert!(
            reap.files_removed > 0,
            "a dir whose files are all stale must be swept even though listing it \
             refreshed the dir's own atime; reclaimed {reap:?}"
        );
        assert!(!unit.exists(), "the stale unit should be gone");
    }

    #[test]
    fn a_fingerprint_directory_with_one_fresh_file_inside_is_not_swept() {
        let repo = tempfile::tempdir().unwrap();
        let debug = repo.path().join("target").join("debug");
        let fp = debug.join(".fingerprint").join("hadron-lattice-abcd1234");
        write_aged(&fp.join("lib-hadron_lattice.json"), b"stale", Duration::from_secs(10 * 86400));
        // The directory itself is stale...
        let old = SystemTime::now() - Duration::from_secs(10 * 86400);
        set_dir_times(&fp, old);
        // ...but one file inside was read moments ago, matching a real cache hit.
        write_aged(&fp.join("lib-hadron_lattice"), b"fresh", Duration::ZERO);

        let reap = reap_build_artifacts(repo.path(), Duration::from_secs(7 * 86400)).unwrap().unwrap();
        assert_eq!(reap, ArtifactReap::default(), "a directory holding one live file must survive");
        assert!(fp.exists());
    }

    #[test]
    fn a_held_lock_skips_the_whole_sweep() {
        let repo = tempfile::tempdir().unwrap();
        let debug = repo.path().join("target").join("debug");
        write_aged(&debug.join("deps").join("stale.rlib"), b"x", Duration::from_secs(10 * 86400));
        std::fs::create_dir_all(&debug).unwrap();
        let lock_path = debug.join(".cargo-lock");
        let held = File::options().create(true).write(true).open(&lock_path).unwrap();
        held.lock().unwrap(); // simulates a live cargo build holding the lock

        let reap = reap_build_artifacts(repo.path(), Duration::from_secs(7 * 86400)).unwrap();
        assert_eq!(reap, None, "a held lock must skip the sweep entirely, not wait for it");
        assert!(debug.join("deps").join("stale.rlib").exists(), "nothing may be removed while the lock is held");
    }

    /// `.cargo-lock` is a file that PERSISTS across builds — cargo leaves it on
    /// disk once created, and only locks it while a build runs. A real one on
    /// this box was 0 bytes, dated weeks old, with nothing building. If this
    /// sweep only checked whether the file *exists*, it would refuse to run
    /// forever; it must actually attempt (and release) the advisory lock.
    #[test]
    fn a_present_but_unlocked_lock_file_does_not_skip_the_sweep() {
        let repo = tempfile::tempdir().unwrap();
        let debug = repo.path().join("target").join("debug");
        write_aged(&debug.join("deps").join("stale.rlib"), b"x", Duration::from_secs(10 * 86400));
        // A stale lock file, present but held by nobody — exactly what a
        // completed build leaves behind, weeks after the fact.
        let lock_path = debug.join(".cargo-lock");
        std::fs::write(&lock_path, b"").unwrap();

        let reap = reap_build_artifacts(repo.path(), Duration::from_secs(7 * 86400)).unwrap();
        assert!(reap.is_some(), "an existing-but-unlocked lock file must not be mistaken for a live build");
        assert_eq!(reap.unwrap().files_removed, 1);
        assert!(!debug.join("deps").join("stale.rlib").exists(), "the sweep must actually run");
    }

    #[test]
    fn all_four_categories_are_swept() {
        let repo = tempfile::tempdir().unwrap();
        let debug = repo.path().join("target").join("debug");
        let old = Duration::from_secs(10 * 86400);
        write_aged(&debug.join("deps").join("a.rlib"), b"1", old);
        write_aged(&debug.join(".fingerprint").join("a-hash").join("f"), b"1", old);
        write_aged(&debug.join("incremental").join("a-hash").join("f"), b"1", old);
        write_aged(&debug.join("build").join("a-hash").join("f"), b"1", old);
        for sub in [".fingerprint", "incremental", "build"] {
            let d = debug.join(sub).join("a-hash");
            let t = SystemTime::now() - old;
            set_dir_times(&d, t);
        }

        let reap = reap_build_artifacts(repo.path(), Duration::from_secs(7 * 86400)).unwrap().unwrap();
        assert_eq!(reap.files_removed, 4, "one stale entry per category, all four swept");
    }

    /// `dry_run` must report exactly what a real sweep would reclaim, without
    /// touching the filesystem — the way to get a trustworthy number off a
    /// production box before the first real (deleting) run.
    #[test]
    fn dry_run_reports_the_reclaim_without_deleting_anything() {
        let repo = tempfile::tempdir().unwrap();
        let debug = repo.path().join("target").join("debug");
        write_aged(&debug.join("deps").join("stale.rlib"), b"0123456789", Duration::from_secs(10 * 86400));
        write_aged(&debug.join("deps").join("fresh.rlib"), b"x", Duration::from_secs(86400));

        let reap = reap_build_artifacts_maybe_dry(repo.path(), Duration::from_secs(7 * 86400), true)
            .unwrap()
            .unwrap();
        assert_eq!(reap, ArtifactReap { files_removed: 1, bytes_removed: 10 }, "counts the stale entry only");
        assert!(debug.join("deps").join("stale.rlib").exists(), "dry_run must not delete the stale file");
        assert!(debug.join("deps").join("fresh.rlib").exists());
    }

    /// The number a dry run reports and the number a real run reclaims must
    /// agree exactly, on the same fixture — proves dry_run isn't a second,
    /// possibly-diverging code path.
    #[test]
    fn dry_run_and_a_real_run_agree_on_the_same_fixture() {
        let repo = tempfile::tempdir().unwrap();
        let debug = repo.path().join("target").join("debug");
        write_aged(&debug.join("deps").join("a.rlib"), b"12345", Duration::from_secs(10 * 86400));
        write_aged(&debug.join("incremental").join("a-hash").join("f"), b"1234567", Duration::from_secs(10 * 86400));
        let old = SystemTime::now() - Duration::from_secs(10 * 86400);
        set_dir_times(&debug.join("incremental").join("a-hash"), old);

        let dry = reap_build_artifacts_maybe_dry(repo.path(), Duration::from_secs(7 * 86400), true)
            .unwrap()
            .unwrap();
        let real = reap_build_artifacts(repo.path(), Duration::from_secs(7 * 86400)).unwrap().unwrap();
        assert_eq!(dry, real, "a dry run must predict exactly what the real run reclaims");
    }

    /// A lock held only briefly must NOT skip the sweep: one `try_lock` reported
    /// `WouldBlock` with no holder under concurrent load, which silently skipped
    /// the entire sweep until the next daemon start. The retry has to outlast a
    /// short hold, or it buys nothing.
    #[test]
    fn a_briefly_held_lock_is_waited_out_rather_than_skipping_the_sweep() {
        let repo = tempfile::tempdir().unwrap();
        let debug = repo.path().join("target").join("debug");
        write_aged(&debug.join("deps").join("stale.rlib"), b"0123456789", Duration::from_secs(10 * 86400));
        let lock_path = debug.join(".cargo-lock");

        let (locked_tx, locked_rx) = std::sync::mpsc::channel();
        let holder = std::thread::spawn(move || {
            let f = File::options().create(true).write(true).open(&lock_path).unwrap();
            f.lock().unwrap();
            locked_tx.send(()).unwrap();
            std::thread::sleep(Duration::from_millis(25));
            // `f` drops here, releasing well inside LOCK_ATTEMPTS * LOCK_RETRY_PAUSE.
        });
        locked_rx.recv().unwrap();

        let reap = reap_build_artifacts(repo.path(), Duration::from_secs(7 * 86400)).unwrap();
        holder.join().unwrap();
        assert_eq!(
            reap,
            Some(ArtifactReap { files_removed: 1, bytes_removed: 10 }),
            "a lock released mid-retry must not read as \"cargo is building\""
        );
    }

    /// The sweep's only report was an `eprintln!` to the daemon's terminal, so an
    /// hour after it deleted 59G nobody could say what it had taken. Every run
    /// must leave one auditable line behind, including a run that took nothing —
    /// "it swept and found nothing" and "it never ran" were indistinguishable.
    #[test]
    fn every_sweep_appends_one_auditable_line() {
        let dir = tempfile::tempdir().unwrap();
        record_artifact_sweep(
            dir.path(),
            &ArtifactReap { files_removed: 6366, bytes_removed: 69_635_695_497 },
        )
        .unwrap();
        record_artifact_sweep(dir.path(), &ArtifactReap::default()).unwrap();

        let log = std::fs::read_to_string(dir.path().join(ARTIFACT_SWEEP_LOG)).unwrap();
        let lines: Vec<&str> = log.lines().collect();
        assert_eq!(lines.len(), 2, "one line per run, appended not overwritten: {log}");
        assert!(
            lines[0].contains("files=6366") && lines[0].contains("bytes=69635695497"),
            "the exact figures are the whole point: {}",
            lines[0]
        );
        assert!(lines[1].contains("files=0"), "a zero sweep is still recorded: {}", lines[1]);
    }

    #[test]
    fn concurrent_record_artifact_sweep_writes_complete_uninterleaved_lines() {
        let dir = tempfile::tempdir().unwrap();
        let threads = 16usize;
        let per_thread = 10usize;
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(threads));
        let handles: Vec<_> = (0..threads)
            .map(|t| {
                let path = dir.path().to_path_buf();
                let barrier = barrier.clone();
                std::thread::spawn(move || {
                    barrier.wait();
                    for i in 0..per_thread {
                        record_artifact_sweep(
                            &path,
                            &ArtifactReap {
                                files_removed: (t * 100 + i) as u64,
                                bytes_removed: (t * 1000 + i) as u64,
                            },
                        )
                        .unwrap();
                    }
                })
            })
            .collect();
        for h in handles {
            h.join().unwrap();
        }
        let log = std::fs::read_to_string(dir.path().join(ARTIFACT_SWEEP_LOG)).unwrap();
        assert!(log.ends_with('\n'), "log must end with newline");
        let lines: Vec<&str> = log.lines().collect();
        assert_eq!(lines.len(), threads * per_thread, "lost or merged line: {log}");
        for line in lines {
            let parts: Vec<&str> = line.split_whitespace().collect();
            assert_eq!(parts.len(), 4, "interleaved or malformed sweep line: {line:?}");
            assert_eq!(parts[1], "swept");
            assert!(parts[2].starts_with("files="), "bad files field: {line:?}");
            assert!(parts[3].starts_with("bytes="), "bad bytes field: {line:?}");
        }
    }

    #[test]
    fn orphaned_worktree_target_dirs_are_reaped_unless_locked() {
        let repo = tempfile::tempdir().unwrap();
        let wt_unlocked = repo.path().join(".hadron/trees/cli-agy/target/debug/deps");
        let wt_locked = repo.path().join(".hadron/trees/acp-agy/target/debug/deps");
        write_aged(&wt_unlocked.join("dup.rlib"), b"0123456789abcdef", Duration::from_secs(60));
        write_aged(&wt_locked.join("active.rlib"), b"01234", Duration::from_secs(60));

        let lock_path = repo.path().join(".hadron/trees/acp-agy/target/debug/.cargo-lock");
        let held = File::options().create(true).write(true).open(&lock_path).unwrap();
        held.lock().unwrap();

        let dry = reap_build_artifacts_maybe_dry(repo.path(), ARTIFACT_REAP_MIN_AGE, true)
            .unwrap()
            .unwrap();
        assert_eq!(dry, ArtifactReap { files_removed: 1, bytes_removed: 16 });
        assert!(repo.path().join(".hadron/trees/cli-agy/target").exists());

        let reap = reap_build_artifacts(repo.path(), ARTIFACT_REAP_MIN_AGE).unwrap().unwrap();
        assert_eq!(reap, ArtifactReap { files_removed: 1, bytes_removed: 16 });
        assert!(
            !repo.path().join(".hadron/trees/cli-agy/target").exists(),
            "unlocked orphaned worktree target dir must be removed wholesale"
        );
        assert!(
            repo.path().join(".hadron/trees/acp-agy/target").exists(),
            "locked worktree target dir must be spared while a build holds .cargo-lock"
        );

        drop(held);
        let reap2 = reap_build_artifacts(repo.path(), ARTIFACT_REAP_MIN_AGE).unwrap().unwrap();
        assert_eq!(reap2, ArtifactReap { files_removed: 1, bytes_removed: 5 });
        assert!(!repo.path().join(".hadron/trees/acp-agy/target").exists());
    }

    #[cfg(not(windows))]
    #[test]
    fn wsl_unc_repo_root_sweeps_stale_artifacts_and_honors_cargo_lock() {
        let repo = tempfile::tempdir().unwrap();
        let unc_root = hadron_lattice::wsl::format_wsl_unc_path("Ubuntu", repo.path());
        let debug = repo.path().join("target").join("debug");
        write_aged(&debug.join("deps").join("stale.rlib"), b"0123456789", Duration::from_secs(10 * 86400));
        write_aged(&debug.join("deps").join("fresh.rlib"), b"x", Duration::from_secs(86400));
        write_aged(
            &repo.path().join(".hadron/trees/cli-agy/target/debug/deps/orphan.rlib"),
            b"12345",
            Duration::from_secs(60),
        );

        // Held lock on target/debug/.cargo-lock skips the WSL sweep via flock -n
        let lock_path = debug.join(".cargo-lock");
        let held = File::options().create(true).write(true).open(&lock_path).unwrap();
        held.lock().unwrap();
        let locked_reap = reap_build_artifacts(&unc_root, Duration::from_secs(7 * 86400)).unwrap();
        assert_eq!(locked_reap, None, "held lock must skip WSL sweep");
        drop(held);

        let dry = reap_build_artifacts_maybe_dry(&unc_root, Duration::from_secs(7 * 86400), true)
            .unwrap()
            .unwrap();
        assert_eq!(dry, ArtifactReap { files_removed: 2, bytes_removed: 15 });
        assert!(debug.join("deps").join("stale.rlib").exists());
        assert!(repo.path().join(".hadron/trees/cli-agy/target").exists());

        let real = reap_build_artifacts(&unc_root, Duration::from_secs(7 * 86400))
            .unwrap()
            .unwrap();
        assert_eq!(real, dry);
        assert!(!debug.join("deps").join("stale.rlib").exists());
        assert!(debug.join("deps").join("fresh.rlib").exists());
        assert!(!repo.path().join(".hadron/trees/cli-agy/target").exists());
    }

    #[test]
    fn commit_turn_reconciles_worktree_dot_hadron_into_shared_repo_root() {
        let repo = git_repo();
        let wt = ensure(repo.path(), &q("cli-agy"), "01ABSORB").unwrap();
        let wt_skill_dir = wt.path.join(".hadron/skills/my-skill");
        let wt_preons_dir = wt.path.join(".hadron/preons");
        let wt_screenshots_dir = wt.path.join(".hadron/screenshots");
        let wt_scratch_dir = wt.path.join(".hadron/scratch");
        let wt_artifacts_dir = wt.path.join(".hadron/artifacts");
        std::fs::create_dir_all(&wt_skill_dir).unwrap();
        std::fs::create_dir_all(&wt_preons_dir).unwrap();
        std::fs::create_dir_all(&wt_screenshots_dir).unwrap();
        std::fs::create_dir_all(&wt_scratch_dir).unwrap();
        std::fs::create_dir_all(&wt_artifacts_dir).unwrap();
        std::fs::write(wt_skill_dir.join("SKILL.md"), "---\nname: my-skill\n---\n").unwrap();
        std::fs::write(wt_preons_dir.join("auditor.md"), "---\nname: auditor\n---\n").unwrap();
        std::fs::write(wt_screenshots_dir.join("shot.png"), b"png").unwrap();
        std::fs::write(wt_scratch_dir.join("test_output_1.log"), "ok\n").unwrap();
        std::fs::write(wt_artifacts_dir.join("arch.json"), "{}\n").unwrap();

        assert_eq!(commit_turn(&wt, "cli-agy: absorb").unwrap(), None);
        assert!(
            !wt.path.join(".hadron").exists(),
            "nested .hadron in worktree must be cleaned up after reconciliation"
        );
        assert!(
            repo.path().join(".hadron/skills/my-skill/SKILL.md").is_file(),
            "skills written to worktree .hadron must be rescued into shared repo_root/.hadron/skills"
        );
        assert!(
            repo.path().join(".hadron/preons/auditor.md").is_file(),
            "preons written to worktree .hadron must be rescued into shared repo_root/.hadron/preons"
        );
        assert!(
            repo.path().join(".hadron/screenshots/shot.png").is_file(),
            "screenshots written to worktree .hadron must be rescued into shared repo_root/.hadron/screenshots"
        );
        assert!(
            repo.path().join(".hadron/scratch/test_output_1.log").is_file(),
            "scratch logs written to worktree .hadron must be rescued into shared repo_root/.hadron/scratch"
        );
        assert!(
            repo.path().join(".hadron/artifacts/arch.json").is_file(),
            "artifacts written to worktree .hadron must be rescued into shared repo_root/.hadron/artifacts"
        );
        assert!(!is_dirty(&wt.path).unwrap());
    }

    #[test]
    fn checkpoint_atomic_step_commits_dirty_worktree_and_noops_when_clean() {
        let repo = git_repo();
        let wt = ensure(repo.path(), &q("cli-agy"), "01CHECKPOINT").unwrap();
        let head_before = head(&wt.path);
        assert_eq!(
            checkpoint_atomic_step(&wt.path, &q("cli-agy"), "nothing changed").unwrap(),
            None
        );
        std::fs::write(wt.path.join("step1.txt"), "atomic progress\n").unwrap();
        let sha = checkpoint_atomic_step(&wt.path, &q("cli-agy"), "Step 1 verified\nextra line")
            .unwrap()
            .expect("dirty worktree must produce a checkpoint commit");
        assert_ne!(Some(sha), head_before);
        assert!(!is_dirty(&wt.path).unwrap());
        let log_msg = git(&wt.path, &["log", "-1", "--pretty=%s"]).unwrap();
        assert_eq!(log_msg.trim(), "chore(cli-agy): checkpoint — Step 1 verified");
    }

    #[test]
    fn commit_turn_with_author_applies_overrides() {
        let repo = git_repo();
        let wt = ensure(repo.path(), &q("opus"), "01AUTHOR").unwrap();
        std::fs::write(wt.path.join("custom_author.txt"), "hello\n").unwrap();

        let sha = commit_turn_with_author(
            &wt,
            "custom author commit",
            Some("Custom Swarm Agent"),
            Some("swarm-agent@hadron.dev"),
        )
        .unwrap()
        .expect("must produce commit");

        assert_eq!(Some(sha), head(&wt.path));
        let author_str = git(&wt.path, &["log", "-1", "--pretty=format:%an <%ae>"]).unwrap();
        assert_eq!(author_str.trim(), "Custom Swarm Agent <swarm-agent@hadron.dev>");

        let committer_str = git(&wt.path, &["log", "-1", "--pretty=format:%cn <%ce>"]).unwrap();
        assert_eq!(committer_str.trim(), "Custom Swarm Agent <swarm-agent@hadron.dev>");
    }

    #[test]
    fn fast_git_dir_and_current_branch_resolve_main_and_worktree_branches() {
        let repo = git_repo();
        assert_eq!(default_branch(repo.path()), "main");
        assert_eq!(current_branch(repo.path()).as_deref(), Some("main"));

        let wt = ensure_with_base(repo.path(), &q("cli-agy"), "01FAST", "main").unwrap();
        assert_eq!(
            current_branch(&wt.path).as_deref(),
            Some("quark/cli-agy/01FAST")
        );

        // Detached HEAD in worktree returns None from fast-path current_branch.
        git(&wt.path, &["checkout", "-q", "--detach", "HEAD"]).unwrap();
        assert_eq!(current_branch(&wt.path), None);
    }

    #[test]
    fn collect_sibling_touched_files_reports_dirty_and_ahead_siblings_excluding_self() {
        let repo = git_repo();
        let wt_self = ensure_with_base(repo.path(), &q("agy"), "01SELF", "main").unwrap();
        let wt_peer = ensure_with_base(repo.path(), &q("opus"), "01PEER", "main").unwrap();

        std::fs::write(wt_self.path.join("mine.txt"), "self edit").unwrap();
        std::fs::write(wt_peer.path.join("committed.rs"), "pub fn a() {}").unwrap();
        commit_turn(&wt_peer, "peer commit").unwrap();
        std::fs::write(wt_peer.path.join("uncommitted.rs"), "pub fn b() {}").unwrap();

        let peers = collect_sibling_touched_files(repo.path(), &q("agy"), "main");
        assert_eq!(peers.len(), 1);
        assert_eq!(peers[0].0, "opus");
        assert!(peers[0].1.contains(&"committed.rs".to_string()));
        assert!(peers[0].1.contains(&"uncommitted.rs".to_string()));
        assert!(!peers[0].1.contains(&"mine.txt".to_string()));
    }

    #[test]
    fn dirty_detached_head_is_rescued_onto_named_wip_branch_before_cutting_new_branch() {
        let repo = git_repo();
        let wt = ensure_with_base(repo.path(), &q("agy"), "01FIRST", "main").unwrap();

        // Simulate a detached-HEAD worktree with uncommitted WIP edits.
        git(&wt.path, &["checkout", "-q", "--detach", "HEAD"]).unwrap();
        assert_eq!(current_branch(&wt.path), None);
        std::fs::write(wt.path.join("rescued_wip.txt"), "do not lose me\n").unwrap();

        // Next assignment cuts a fresh branch from `main`; dirty detached-HEAD edits must
        // be committed onto a reachable `quark/agy/wip-*` branch rather than orphaned.
        let wt2 = ensure_with_base(repo.path(), &q("agy"), "02SECOND", "main").unwrap();
        assert_eq!(wt2.branch, "quark/agy/02SECOND");
        assert_eq!(current_branch(&wt2.path).as_deref(), Some("quark/agy/02SECOND"));
        assert!(!wt2.path.join("rescued_wip.txt").exists(), "new branch must be clean from main");

        let wip_branches = git(repo.path(), &["branch", "--list", "quark/agy/wip-*"]).unwrap();
        let wip_branch = wip_branches
            .lines()
            .map(|l| l.trim().trim_start_matches("* ").trim())
            .find(|l| !l.is_empty())
            .expect("must create a named quark/agy/wip-* rescue branch");
        let saved_body = git(repo.path(), &["show", &format!("{wip_branch}:rescued_wip.txt")]).unwrap();
        assert_eq!(saved_body.trim(), "do not lose me");
    }

    #[test]
    fn commits_ahead_returns_err_when_base_ref_cannot_be_measured() {
        let repo = git_repo();
        let wt = ensure(repo.path(), &q("opus"), "01ERR").unwrap();
        let err = commits_ahead(&wt, "no-such-base")
            .expect_err("unresolvable base ref must return Err, not Ok(0)");
        assert!(
            err.to_string().contains("rev-list") || err.to_string().contains("no-such-base"),
            "unexpected error message: {err}"
        );
    }

    #[test]
    fn worktree_git_range_helpers_reject_unsafe_git_refs() {
        let repo = git_repo();
        let wt = ensure_with_base(repo.path(), &q("agy"), "01SAFE", "main").unwrap();
        let marker = repo.path().join("pwned.txt");
        let unsafe_ref = format!("--output={}", marker.display());

        assert!(branch_diff(&wt, &unsafe_ref).is_err());
        assert!(commits_ahead(&wt, &unsafe_ref).is_err());
        assert!(changed_files(&wt.path, &unsafe_ref).is_err());
        assert!(archive_and_prune_branch(repo.path(), &unsafe_ref).is_err());
        assert!(detach_at_base(&wt, &unsafe_ref).is_err());
        assert!(!marker.exists(), "unsafe git ref must never invoke git diff");
    }
}
