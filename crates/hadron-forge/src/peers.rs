//! Cross-worktree peer inspector.
//!
//! Provides read-only visibility into sibling quark worktrees located in
//! `.hadron/trees/<peer-id>`. Allows querying peer branch names, latest commit
//! metadata, dirty file status, and commits ahead of base.

use std::path::{Path, PathBuf};
use serde::{Deserialize, Serialize};

use crate::file::{ForgeError, Root};

/// Summary of a peer quark's worktree state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PeerWorktreeInfo {
    pub peer_id: String,
    pub worktree_path: String,
    pub branch: String,
    pub latest_commit_hash: Option<String>,
    pub latest_commit_subject: Option<String>,
    pub latest_commit_author: Option<String>,
    pub is_dirty: bool,
    pub modified_files: Vec<String>,
    pub commits_ahead_base: usize,
}

/// Conflict severity between concurrent worktrees.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ConflictSeverity {
    Warning,
    DirectCollision,
}

/// Description of a cross-worktree file or symbol conflict.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorktreeConflict {
    pub file_path: String,
    pub conflicting_peers: Vec<String>,
    pub branches: Vec<String>,
    pub severity: ConflictSeverity,
    pub description: String,
}

/// Comprehensive cross-worktree collision report across .hadron/trees/*.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PeerConflictReport {
    pub total_peers_inspected: usize,
    pub conflicts_detected: usize,
    pub conflicts: Vec<WorktreeConflict>,
    pub summary: String,
}


const PEER_GIT_DEADLINE: std::time::Duration = std::time::Duration::from_secs(15);

fn run_peer_git(dir: &Path, args: &[&str]) -> Result<crate::exec::BoundedOutput, ForgeError> {
    let mut cmd = crate::nucleus::git_in_dir(dir);
    cmd.args(args)
        .stdin(std::process::Stdio::null())
        .env("GIT_TERMINAL_PROMPT", "0");
    #[cfg(windows)]
    if hadron_lattice::wsl::is_wsl_unc_path(dir) {
        cmd.env(
            "WSLENV",
            hadron_lattice::wsl::wslenv_for_keys(["GIT_TERMINAL_PROMPT"]),
        );
    }
    let label = format!("git {}", args.join(" "));
    let out = crate::exec::run_bounded(cmd, PEER_GIT_DEADLINE, &label)
        .map_err(|e| ForgeError::Io(e.to_string()))?;
    if out.timed_out {
        return Err(ForgeError::Io(format!(
            "{label} timed out after {PEER_GIT_DEADLINE:?} and its process group was killed"
        )));
    }
    Ok(out)
}

/// Detect the repository default branch (`origin/HEAD` -> `main` -> `master`, fallback `"main"`).
pub fn detect_default_branch(dir: &Path) -> String {
    if let Ok(out) = run_peer_git(dir, &["symbolic-ref", "--short", "refs/remotes/origin/HEAD"]) {
        if out.success() {
            let cleaned = hadron_lattice::wsl::strip_wsl_noise(&String::from_utf8_lossy(&out.stdout));
            if let Some(name) = cleaned.trim().strip_prefix("origin/") {
                if !name.is_empty() && hadron_gatekeeper::is_safe_git_ref(name) {
                    return name.to_string();
                }
            }
        }
    }
    for candidate in ["main", "master"] {
        let refname = format!("refs/heads/{candidate}");
        if let Ok(out) = run_peer_git(dir, &["show-ref", "--verify", "--quiet", &refname]) {
            if out.success() && hadron_gatekeeper::is_safe_git_ref(candidate) {
                return candidate.to_string();
            }
        }
    }
    "main".to_string()
}

/// Derive the `.hadron/trees` directory from any worktree or project path.
pub fn derive_trees_dir(project: &Path) -> Result<PathBuf, ForgeError> {
    let repo_root = crate::nucleus::derive_repo_root(project)?;
    Ok(repo_root.join(".hadron").join("trees"))
}

fn host_accessible_dir(path: &Path) -> PathBuf {
    #[cfg(not(windows))]
    if let Some((_distro, linux_path)) = hadron_lattice::wsl::parse_wsl_unc_path(path) {
        return linux_path;
    }
    path.to_path_buf()
}

/// Inspect a specific peer worktree by its peer_id.
pub fn inspect_peer_worktree(project_root: &Root, peer_id: &str) -> Result<PeerWorktreeInfo, ForgeError> {
    let clean_id = peer_id.trim();
    if clean_id.is_empty() || clean_id.contains('/') || clean_id.contains('\\') || clean_id.contains("..") {
        return Err(ForgeError::Rejected(format!("invalid peer_id: {peer_id:?}")));
    }

    let trees_dir = host_accessible_dir(&derive_trees_dir(project_root.path())?);
    let peer_dir = trees_dir.join(clean_id);

    if !peer_dir.is_dir() {
        return Err(ForgeError::Io(format!("peer worktree not found at {}", peer_dir.display())));
    }

    inspect_single_peer_dir(clean_id, &peer_dir)
}

/// List and inspect all sibling peer worktrees under `.hadron/trees/`.
pub fn list_peer_worktrees(project_root: &Root) -> Result<Vec<PeerWorktreeInfo>, ForgeError> {
    let trees_dir = match derive_trees_dir(project_root.path()) {
        Ok(dir) => host_accessible_dir(&dir),
        Err(_) => return Ok(Vec::new()),
    };

    if !trees_dir.is_dir() {
        return Ok(Vec::new());
    }

    let entries = std::fs::read_dir(&trees_dir).map_err(|e| ForgeError::Io(e.to_string()))?;
    let mut peers = Vec::new();

    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            let id = entry.file_name().to_string_lossy().to_string();
            if let Ok(info) = inspect_single_peer_dir(&id, &path) {
                peers.push(info);
            }
        }
    }

    peers.sort_by(|a, b| a.peer_id.cmp(&b.peer_id));
    Ok(peers)
}

/// Detect conflicting and overlapping file edits across all sibling worktrees.
pub fn detect_cross_worktree_conflicts(project_root: &Root) -> Result<PeerConflictReport, ForgeError> {
    let peers = list_peer_worktrees(project_root)?;
    let mut file_to_peers: std::collections::HashMap<String, Vec<(String, String)>> = std::collections::HashMap::new();

    for peer in &peers {
        // Collect dirty modified files
        for file in &peer.modified_files {
            file_to_peers
                .entry(file.clone())
                .or_default()
                .push((peer.peer_id.clone(), peer.branch.clone()));
        }

        // Check committed files ahead of base if commits_ahead_base > 0
        if peer.commits_ahead_base > 0 {
            let peer_path = Path::new(&peer.worktree_path);
            let base = detect_default_branch(peer_path);
            if hadron_gatekeeper::is_safe_git_ref(&base) {
                let range = format!("{base}..HEAD");
                if let Ok(out) = run_peer_git(peer_path, &["diff", "--name-only", &range, "--"]) {
                    if out.success() {
                        let cleaned =
                            hadron_lattice::wsl::strip_wsl_noise(&String::from_utf8_lossy(&out.stdout));
                        for line in cleaned.lines() {
                            let f = line.trim();
                            if !f.is_empty() {
                                let entry = file_to_peers.entry(f.to_string()).or_default();
                                if !entry.iter().any(|(p, _)| p == &peer.peer_id) {
                                    entry.push((peer.peer_id.clone(), peer.branch.clone()));
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    let mut conflicts = Vec::new();
    for (file_path, peer_list) in file_to_peers {
        if peer_list.len() >= 2 {
            let conflicting_peers: Vec<String> = peer_list.iter().map(|(p, _)| p.clone()).collect();
            let branches: Vec<String> = peer_list.iter().map(|(_, b)| b.clone()).collect();
            conflicts.push(WorktreeConflict {
                file_path: file_path.clone(),
                conflicting_peers: conflicting_peers.clone(),
                branches,
                severity: ConflictSeverity::DirectCollision,
                description: format!(
                    "File '{}' modified concurrently across {} peer worktree(s): {}",
                    file_path,
                    conflicting_peers.len(),
                    conflicting_peers.join(", ")
                ),
            });
        }
    }

    conflicts.sort_by(|a, b| a.file_path.cmp(&b.file_path));

    let conflicts_detected = conflicts.len();
    let total_peers_inspected = peers.len();
    let summary = if conflicts_detected > 0 {
        format!("Cross-worktree collision WARNING: {conflicts_detected} file(s) concurrently modified across {total_peers_inspected} active peer trees")
    } else {
        format!("Cross-worktree check CLEAN: 0 file collisions across {total_peers_inspected} active peer trees")
    };

    Ok(PeerConflictReport {
        total_peers_inspected,
        conflicts_detected,
        conflicts,
        summary,
    })
}


fn inspect_single_peer_dir(peer_id: &str, peer_dir: &Path) -> Result<PeerWorktreeInfo, ForgeError> {
    // 1. Branch name
    let branch_out = run_peer_git(peer_dir, &["rev-parse", "--abbrev-ref", "HEAD"])?;

    let branch = hadron_lattice::wsl::strip_wsl_noise(&String::from_utf8_lossy(&branch_out.stdout))
        .trim()
        .to_string();

    // 2. Latest commit
    let log_out = run_peer_git(peer_dir, &["log", "-1", "--format=%H%x1f%s%x1f%an"]);

    let (latest_commit_hash, latest_commit_subject, latest_commit_author) = match log_out {
        Ok(out) if out.success() => {
            let s = hadron_lattice::wsl::strip_wsl_noise(&String::from_utf8_lossy(&out.stdout));
            let mut parts = s.trim().split('\x1f');
            let hash = parts.next().filter(|h| !h.is_empty()).map(ToString::to_string);
            let subj = parts.next().map(ToString::to_string);
            let auth = parts.next().map(ToString::to_string);
            (hash, subj, auth)
        }
        _ => (None, None, None),
    };

    // 3. Status & dirty files
    let status_out = run_peer_git(peer_dir, &["status", "--porcelain"]);

    let (is_dirty, modified_files) = match status_out {
        Ok(out) if out.success() => {
            let s = hadron_lattice::wsl::strip_wsl_noise(&String::from_utf8_lossy(&out.stdout));
            let files: Vec<String> = s
                .lines()
                .filter(|l| !l.trim().is_empty())
                .map(|l| l.chars().skip(3).collect::<String>().trim().to_string())
                .collect();
            let dirty = !files.is_empty();
            (dirty, files)
        }
        _ => (false, Vec::new()),
    };

    // 4. Commits ahead of base
    let base = detect_default_branch(peer_dir);
    let commits_ahead_base = if hadron_gatekeeper::is_safe_git_ref(&base) {
        let range = format!("{base}..HEAD");
        match run_peer_git(peer_dir, &["rev-list", "--count", &range]) {
            Ok(out) if out.success() => {
                hadron_lattice::wsl::strip_wsl_noise(&String::from_utf8_lossy(&out.stdout))
                    .trim()
                    .parse()
                    .unwrap_or(0)
            }
            _ => 0,
        }
    } else {
        0
    };

    Ok(PeerWorktreeInfo {
        peer_id: peer_id.to_string(),
        worktree_path: peer_dir.display().to_string(),
        branch,
        latest_commit_hash,
        latest_commit_subject,
        latest_commit_author,
        is_dirty,
        modified_files,
        commits_ahead_base,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture_multitree_repo() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let tmp = tempfile::tempdir().unwrap();
        let main = tmp.path().join("main-repo");
        std::fs::create_dir_all(&main).unwrap();

        let run = |args: &[&str], cwd: &Path| {
            let status = crate::nucleus::git_in_dir(cwd)
                .args(args)
                .status()
                .unwrap();
            assert!(status.success(), "git {args:?} failed in {}", cwd.display());
        };

        run(&["init", "-q"], &main);
        run(&["config", "user.email", "test@test.com"], &main);
        run(&["config", "user.name", "Tester"], &main);
        std::fs::write(main.join("file.txt"), "hello\n").unwrap();
        run(&["add", "file.txt"], &main);
        run(&["commit", "-q", "-m", "initial commit"], &main);

        let trees = main.join(".hadron").join("trees");
        std::fs::create_dir_all(&trees).unwrap();

        let peer_a = trees.join("peer-alpha");
        run(&["worktree", "add", "-q", "-b", "quark/peer-alpha/feat1", peer_a.to_str().unwrap()], &main);
        std::fs::write(peer_a.join("peer_a.txt"), "work from alpha\n").unwrap();

        let peer_b = trees.join("peer-beta");
        run(&["worktree", "add", "-q", "-b", "quark/peer-beta/feat2", peer_b.to_str().unwrap()], &main);

        (tmp, main, peer_a)
    }

    #[test]
    fn inspect_peer_worktree_reads_peer_status() {
        let (_tmp, _main, peer_a) = fixture_multitree_repo();
        let root = Root::new(&peer_a);

        let peer_info = inspect_peer_worktree(&root, "peer-alpha").unwrap();
        assert_eq!(peer_info.peer_id, "peer-alpha");
        assert_eq!(peer_info.branch, "quark/peer-alpha/feat1");
        assert!(peer_info.is_dirty);
        assert!(peer_info.modified_files.contains(&"peer_a.txt".to_string()));
    }

    #[test]
    fn list_peer_worktrees_finds_all_siblings() {
        let (_tmp, _main, peer_a) = fixture_multitree_repo();
        let root = Root::new(&peer_a);

        let peers = list_peer_worktrees(&root).unwrap();
        assert_eq!(peers.len(), 2);
        assert_eq!(peers[0].peer_id, "peer-alpha");
        assert_eq!(peers[1].peer_id, "peer-beta");
    }

    #[test]
    fn inspect_peer_rejects_path_traversal() {
        let (_tmp, _main, peer_a) = fixture_multitree_repo();
        let root = Root::new(&peer_a);

        let err = inspect_peer_worktree(&root, "../peer-alpha");
        assert!(matches!(err, Err(ForgeError::Rejected(_))));
    }

    #[test]
    fn detects_overlapping_modified_files_across_peer_worktrees() {
        let (_tmp, main, peer_a) = fixture_multitree_repo();
        let peer_b = main.join(".hadron").join("trees").join("peer-beta");

        // Both peer-alpha and peer-beta edit shared.rs
        std::fs::write(peer_a.join("shared.rs"), "pub fn shared_fn() -> i32 { 1 }\n").unwrap();
        std::fs::write(peer_b.join("shared.rs"), "pub fn shared_fn() -> i32 { 2 }\n").unwrap();

        let root = Root::new(&peer_a);
        let report = detect_cross_worktree_conflicts(&root).expect("conflict detection should run");

        assert_eq!(report.conflicts_detected, 1);
        assert_eq!(report.conflicts[0].file_path, "shared.rs");
        assert_eq!(report.conflicts[0].conflicting_peers.len(), 2);
        assert!(report.conflicts[0].conflicting_peers.contains(&"peer-alpha".to_string()));
        assert!(report.conflicts[0].conflicting_peers.contains(&"peer-beta".to_string()));
    }

    #[test]
    fn wsl_unc_project_root_lists_and_inspects_peer_worktrees() {
        // Pure WSL UNC path/command routing uses POSIX Linux paths so Windows CI never
        // constructs `\\wsl.localhost\Ubuntu\C:\...` or spawns `wsl.exe` without a distro.
        let synth_unc_peer_a = hadron_lattice::wsl::format_wsl_unc_path(
            "Ubuntu",
            Path::new("/home/dev/main-repo/.hadron/trees/peer-alpha"),
        );
        assert!(hadron_lattice::wsl::is_wsl_unc_path(&synth_unc_peer_a));
        assert_eq!(
            crate::nucleus::derive_shared_hadron_dir(&synth_unc_peer_a),
            hadron_lattice::wsl::format_wsl_unc_path(
                "Ubuntu",
                Path::new("/home/dev/main-repo/.hadron")
            )
        );

        #[cfg(windows)]
        {
            let cmd = crate::nucleus::git_in_dir(&synth_unc_peer_a);
            assert_eq!(cmd.get_program(), "wsl.exe");
            let args: Vec<_> = cmd
                .get_args()
                .map(|a| a.to_string_lossy().into_owned())
                .collect();
            assert_eq!(
                args,
                vec![
                    "-d",
                    "Ubuntu",
                    "--cd",
                    "/home/dev/main-repo/.hadron/trees/peer-alpha",
                    "--exec",
                    "git",
                ]
            );
        }

        #[cfg(not(windows))]
        {
            let (_tmp, main, peer_a) = fixture_multitree_repo();
            let peer_b = main.join(".hadron").join("trees").join("peer-beta");
            std::fs::write(peer_a.join("shared.rs"), "pub fn shared_fn() -> i32 { 1 }\n").unwrap();
            std::fs::write(peer_b.join("shared.rs"), "pub fn shared_fn() -> i32 { 2 }\n").unwrap();

            let unc_peer_a = hadron_lattice::wsl::format_wsl_unc_path("Ubuntu", &peer_a);
            let root = Root::new(&unc_peer_a);

            let peer_info = inspect_peer_worktree(&root, "peer-alpha").unwrap();
            assert_eq!(peer_info.peer_id, "peer-alpha");
            assert_eq!(peer_info.branch, "quark/peer-alpha/feat1");
            assert!(peer_info.is_dirty);

            let report = detect_cross_worktree_conflicts(&root).unwrap();
            assert_eq!(report.conflicts_detected, 1);
            assert_eq!(report.conflicts[0].file_path, "shared.rs");
        }
    }

    #[test]
    fn master_default_branch_inspects_commits_ahead_and_collisions() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("master-repo");
        std::fs::create_dir_all(&repo).unwrap();

        let run = |args: &[&str], cwd: &Path| {
            let status = crate::nucleus::git_in_dir(cwd)
                .args(args)
                .status()
                .unwrap();
            assert!(status.success(), "git {args:?} failed in {}", cwd.display());
        };

        run(&["init", "-q"], &repo);
        run(&["config", "user.email", "test@test.com"], &repo);
        run(&["config", "user.name", "Tester"], &repo);
        std::fs::write(repo.join("file.txt"), "hello\n").unwrap();
        run(&["add", "file.txt"], &repo);
        run(&["commit", "-q", "-m", "initial commit"], &repo);
        run(&["branch", "-M", "master"], &repo);

        let trees = repo.join(".hadron").join("trees");
        std::fs::create_dir_all(&trees).unwrap();

        let peer_a = trees.join("peer-alpha");
        run(
            &["worktree", "add", "-q", "-b", "quark/peer-alpha/feat1", peer_a.to_str().unwrap()],
            &repo,
        );
        std::fs::write(peer_a.join("shared.rs"), "pub fn a() -> i32 { 1 }\n").unwrap();
        run(&["add", "shared.rs"], &peer_a);
        run(&["commit", "-q", "-m", "alpha commit"], &peer_a);

        let peer_b = trees.join("peer-beta");
        run(
            &["worktree", "add", "-q", "-b", "quark/peer-beta/feat2", peer_b.to_str().unwrap()],
            &repo,
        );
        std::fs::write(peer_b.join("shared.rs"), "pub fn b() -> i32 { 2 }\n").unwrap();
        run(&["add", "shared.rs"], &peer_b);
        run(&["commit", "-q", "-m", "beta commit"], &peer_b);

        let root = Root::new(&peer_a);
        let peer_info = inspect_peer_worktree(&root, "peer-alpha").unwrap();
        assert_eq!(peer_info.commits_ahead_base, 1);
        assert!(!peer_info.is_dirty);

        let report = detect_cross_worktree_conflicts(&root).unwrap();
        assert_eq!(report.conflicts_detected, 1);
        assert_eq!(report.conflicts[0].file_path, "shared.rs");
        assert_eq!(
            report.conflicts[0].conflicting_peers,
            vec!["peer-alpha".to_string(), "peer-beta".to_string()]
        );
    }
}

