//! Cross-worktree peer inspector MCP tool.

use super::{ForgeMcpServer, ToolResponse};
use rmcp::handler::server::wrapper::{Json, Parameters};
use rmcp::schemars::JsonSchema;
use rmcp::{tool, tool_router};
use serde::Deserialize;

#[derive(Debug, Deserialize, JsonSchema)]
pub struct PeerInspectArgs {
    /// Specific peer id to inspect (e.g. "acp-claude" or "cli-agy"). If omitted, lists all sibling worktrees.
    pub peer_id: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct PeerAcquireLeaseArgs {
    /// Quark or seat identifier (e.g. "cli-agy" or "acp-claude")
    pub quark_id: String,
    /// Target file paths to lock exclusively for editing
    pub paths: Vec<String>,
    /// Lease duration in seconds (defaults to 1800 / 30m)
    pub ttl_secs: Option<u64>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct PeerReleaseLeaseArgs {
    /// Quark or seat identifier holding the lease
    pub quark_id: String,
    /// Ulid string of the lease to release
    pub lease_id: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct PeerConflictsArgs {}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct PeerListLeasesArgs {}

fn lock_file_path(root: &std::path::Path) -> std::path::PathBuf {
    hadron_forge::nucleus::derive_shared_hadron_dir(root)
        .join("locks")
        .join("intent_locks.json")
}

#[tool_router(router = peers_router, vis = "pub(super)")]
impl ForgeMcpServer {
    #[tool(
        name = "hadron_forge_peer_inspect",
        description = "Inspect sibling quark worktrees across .hadron/trees/* (branch, latest commit, dirty files, commits ahead)"
    )]
    pub async fn peer_inspect(&self, Parameters(args): Parameters<PeerInspectArgs>) -> Json<ToolResponse> {
        let root = self.root.clone();
        let peer_id = args.peer_id;

        let res = tokio::task::spawn_blocking(move || {
            if let Some(id) = peer_id {
                hadron_forge::peers::inspect_peer_worktree(&root, &id)
                    .map(|info| serde_json::to_string_pretty(&info).unwrap_or_default())
            } else {
                hadron_forge::peers::list_peer_worktrees(&root)
                    .map(|list| serde_json::to_string_pretty(&list).unwrap_or_default())
            }
        })
        .await;

        match res {
            Ok(Ok(json)) => Json(ToolResponse::success(Some(json))),
            Ok(Err(e)) => Json(ToolResponse::error(e.to_string())),
            Err(e) => Json(ToolResponse::error(format!("Peer inspection task failed: {e}"))),
        }
    }

    #[tool(
        name = "hadron_forge_peers_detect_conflicts",
        description = "Proactively scan sibling quark worktrees in .hadron/trees/* for overlapping file edits and merge collision risks"
    )]
    pub async fn peers_detect_conflicts(&self, Parameters(_args): Parameters<PeerConflictsArgs>) -> Json<ToolResponse> {
        let root = self.root.clone();
        let lock_file = lock_file_path(self.root.path());

        let res = tokio::task::spawn_blocking(move || {
            let mut report = hadron_forge::peers::detect_cross_worktree_conflicts(&root)?;
            match hadron_lattice::locks::IntentLockTable::try_load_from_file(&lock_file) {
                Ok(table) if !table.active_leases().is_empty() => {
                    if let Ok(peers) = hadron_forge::peers::list_peer_worktrees(&root) {
                        for peer in peers {
                            let peer_quark = hadron_lattice::QuarkId::new(&peer.peer_id);
                            for file in peer.modified_files {
                                if table.is_locked_by_other(std::path::Path::new(&file), &peer_quark)
                                    && !report.conflicts.iter().any(|c| c.file_path == file)
                                {
                                    let holders: Vec<String> = table
                                        .active_leases()
                                        .into_iter()
                                        .filter(|l| {
                                            l.quark != peer_quark
                                                && l.paths.iter().any(|p| p == std::path::Path::new(&file))
                                        })
                                        .map(|l| l.quark.as_str().to_string())
                                        .collect();
                                    let mut conflicting_peers = vec![peer.peer_id.clone()];
                                    conflicting_peers.extend(holders.iter().cloned());
                                    report.conflicts.push(hadron_forge::peers::WorktreeConflict {
                                        file_path: file.clone(),
                                        conflicting_peers,
                                        branches: vec![peer.branch.clone()],
                                        severity: hadron_forge::peers::ConflictSeverity::Warning,
                                        description: format!(
                                            "File '{}' modified by '{}' while leased by sibling quark(s): {}",
                                            file,
                                            peer.peer_id,
                                            holders.join(", ")
                                        ),
                                    });
                                }
                            }
                        }
                        if report.conflicts.len() != report.conflicts_detected {
                            report.conflicts.sort_by(|a, b| a.file_path.cmp(&b.file_path));
                            report.conflicts_detected = report.conflicts.len();
                            report.summary = format!(
                                "Cross-worktree collision WARNING: {} file(s) concurrently modified or lease-conflicted across {} active peer trees",
                                report.conflicts_detected, report.total_peers_inspected
                            );
                        }
                    }
                }
                Ok(_) => {}
                Err(err) => {
                    hadron_lattice::term::warn(
                        hadron_lattice::term::Source::Gluon,
                        &format!("peers_detect_conflicts skipped unreadable intent locks: {err}"),
                    );
                }
            }
            Ok::<_, hadron_forge::file::ForgeError>(report)
        })
        .await;

        match res {
            Ok(Ok(report)) => {
                let json = serde_json::to_string_pretty(&report).unwrap_or_else(|_| report.summary.clone());
                if report.conflicts_detected == 0 {
                    Json(ToolResponse::success(Some(json)))
                } else {
                    let mut resp = ToolResponse::error(report.summary);
                    resp.blocks = Some(json);
                    Json(resp)
                }
            }
            Ok(Err(e)) => Json(ToolResponse::error(e.to_string())),
            Err(e) => Json(ToolResponse::error(format!("Cross-worktree conflict detection task failed: {e}"))),
        }
    }

    #[tool(
        name = "hadron_forge_peers_acquire_lease",
        description = "Acquire an advisory exclusive write lease for target file paths across worker quarks"
    )]
    pub async fn peers_acquire_lease(
        &self,
        Parameters(args): Parameters<PeerAcquireLeaseArgs>,
    ) -> Json<ToolResponse> {
        let lock_file = lock_file_path(self.root.path());
        let quark = hadron_lattice::QuarkId::new(&args.quark_id);
        let paths: Vec<std::path::PathBuf> = args.paths.into_iter().map(std::path::PathBuf::from).collect();
        let ttl = std::time::Duration::from_secs(args.ttl_secs.unwrap_or(1800));

        let res = tokio::task::spawn_blocking(move || {
            hadron_lattice::locks::IntentLockTable::update_file(&lock_file, |table| {
                match table.try_acquire(quark, &paths, ttl) {
                    Ok(lease) => Ok((serde_json::to_string_pretty(&lease).unwrap_or_default(), true)),
                    Err(conflicts) => {
                        let conflict_strs: Vec<String> = conflicts
                            .iter()
                            .map(|p| p.to_string_lossy().to_string())
                            .collect();
                        Err(format!(
                            "Conflict: paths already leased by sibling quarks: {:?}",
                            conflict_strs
                        ))
                    }
                }
            })
        })
        .await;

        match res {
            Ok(Ok(json)) => Json(ToolResponse::success(Some(json))),
            Ok(Err(e)) => Json(ToolResponse::error(e)),
            Err(e) => Json(ToolResponse::error(format!("Acquire lease task failed: {e}"))),
        }
    }

    #[tool(
        name = "hadron_forge_peers_release_lease",
        description = "Release an advisory write lease by its lease ID"
    )]
    pub async fn peers_release_lease(
        &self,
        Parameters(args): Parameters<PeerReleaseLeaseArgs>,
    ) -> Json<ToolResponse> {
        let lock_file = lock_file_path(self.root.path());
        let quark = hadron_lattice::QuarkId::new(&args.quark_id);
        let lease_id = match hadron_lattice::Ulid::from_string(&args.lease_id) {
            Ok(id) => id,
            Err(e) => return Json(ToolResponse::error(format!("Invalid lease ULID: {e}"))),
        };

        let res = tokio::task::spawn_blocking(move || -> Result<bool, String> {
            hadron_lattice::locks::IntentLockTable::update_file(&lock_file, |table| {
                let released = table.release_by_id(&quark, lease_id);
                Ok((released, released))
            })
        })
        .await;

        match res {
            Ok(Ok(true)) => Json(ToolResponse::success(Some(format!("Lease {} released", args.lease_id)))),
            Ok(Ok(false)) => Json(ToolResponse::error(format!("No active lease matching ID {} for quark {}", args.lease_id, args.quark_id))),
            Ok(Err(e)) => Json(ToolResponse::error(e)),
            Err(e) => Json(ToolResponse::error(format!("Release lease task failed: {e}"))),
        }
    }

    #[tool(
        name = "hadron_forge_peers_list_leases",
        description = "List all active cross-quark advisory file write leases"
    )]
    pub async fn peers_list_leases(
        &self,
        Parameters(_args): Parameters<PeerListLeasesArgs>,
    ) -> Json<ToolResponse> {
        let lock_file = lock_file_path(self.root.path());
        let res = tokio::task::spawn_blocking(move || {
            let table = hadron_lattice::locks::IntentLockTable::try_load_from_file(&lock_file)
                .map_err(|e| format!("Failed to load intent locks: {e}"))?;
            let leases = table.active_leases();
            Ok::<String, String>(serde_json::to_string_pretty(&leases).unwrap_or_else(|_| "[]".to_string()))
        })
        .await;

        match res {
            Ok(Ok(json)) => Json(ToolResponse::success(Some(json))),
            Ok(Err(e)) => Json(ToolResponse::error(e)),
            Err(e) => Json(ToolResponse::error(format!("List leases task failed: {e}"))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::process::Command;

    fn fixture_multitree_repo() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let tmp = tempfile::tempdir().unwrap();
        let main = tmp.path().join("main-repo");
        std::fs::create_dir_all(&main).unwrap();

        let run = |args: &[&str], cwd: &std::path::Path| {
            let status = Command::new("git")
                .args(args)
                .current_dir(cwd)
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

        (tmp, main, peer_a)
    }

    #[tokio::test]
    async fn peer_inspect_tool_executes() {
        let (_tmp, _main, peer_a) = fixture_multitree_repo();
        let server = ForgeMcpServer::new(&peer_a);

        let res = server
            .peer_inspect(Parameters(PeerInspectArgs { peer_id: None }))
            .await;
        assert!(res.0.ok);
        assert!(res.0.blocks.unwrap().contains("peer-alpha"));
    }

    #[tokio::test]
    async fn peers_detect_conflicts_tool_executes() {
        let (_tmp, _main, peer_a) = fixture_multitree_repo();
        let server = ForgeMcpServer::new(&peer_a);

        let res = server
            .peers_detect_conflicts(Parameters(PeerConflictsArgs {}))
            .await;
        assert!(res.0.ok);
        assert!(res.0.blocks.unwrap().contains("Cross-worktree check CLEAN"));
    }

    #[tokio::test]
    async fn peers_lease_lifecycle_tools_execute() {
        let (_tmp, _main, peer_a) = fixture_multitree_repo();
        let server = ForgeMcpServer::new(&peer_a);

        // 1. Acquire lease
        let acq_res = server
            .peers_acquire_lease(Parameters(PeerAcquireLeaseArgs {
                quark_id: "worker-alpha".to_string(),
                paths: vec!["crates/lib.rs".to_string()],
                ttl_secs: Some(60),
            }))
            .await;
        assert!(acq_res.0.ok);
        let val: serde_json::Value = serde_json::from_str(acq_res.0.blocks.as_ref().unwrap()).unwrap();
        let lease_id = val["id"].as_str().unwrap().to_string();

        // 2. Conflicting acquire by another worker should fail
        let conflict_res = server
            .peers_acquire_lease(Parameters(PeerAcquireLeaseArgs {
                quark_id: "worker-beta".to_string(),
                paths: vec!["crates/lib.rs".to_string()],
                ttl_secs: Some(60),
            }))
            .await;
        assert!(!conflict_res.0.ok);

        // 3. List leases
        let list_res = server.peers_list_leases(Parameters(PeerListLeasesArgs {})).await;
        assert!(list_res.0.ok);
        assert!(list_res.0.blocks.unwrap().contains(&lease_id));

        // 4. Release lease
        let rel_res = server
            .peers_release_lease(Parameters(PeerReleaseLeaseArgs {
                quark_id: "worker-alpha".to_string(),
                lease_id: lease_id.clone(),
            }))
            .await;
        assert!(rel_res.0.ok);

        // 5. Worker beta can now acquire
        let acq_beta = server
            .peers_acquire_lease(Parameters(PeerAcquireLeaseArgs {
                quark_id: "worker-beta".to_string(),
                paths: vec!["crates/lib.rs".to_string()],
                ttl_secs: Some(60),
            }))
            .await;
        assert!(acq_beta.0.ok);
    }

    #[tokio::test]
    async fn peers_acquire_lease_surfaces_persistence_error() {
        let (_tmp, _main, peer_a) = fixture_multitree_repo();
        let server = ForgeMcpServer::new(&peer_a);
        // Block the lock file path with a directory so load/persist fails cleanly on every OS.
        let lock_path = lock_file_path(server.root.path());
        std::fs::create_dir_all(&lock_path).unwrap();

        let acq_res = server
            .peers_acquire_lease(Parameters(PeerAcquireLeaseArgs {
                quark_id: "worker-alpha".to_string(),
                paths: vec!["crates/lib.rs".to_string()],
                ttl_secs: Some(60),
            }))
            .await;
        assert!(
            !acq_res.0.ok,
            "acquire_lease must return an error when intent-locks I/O fails"
        );
        let reason = acq_res.0.reason.as_deref().unwrap_or("");
        assert!(
            reason.contains("Failed to load intent locks") || reason.contains("Failed to persist lease"),
            "expected lock table I/O error message, got: {reason:?}"
        );
    }

    #[tokio::test]
    async fn peers_reject_corrupt_lock_table_without_wiping_it() {
        let (_tmp, _main, peer_a) = fixture_multitree_repo();
        let server = ForgeMcpServer::new(&peer_a);
        let lock_path = lock_file_path(server.root.path());
        std::fs::create_dir_all(lock_path.parent().unwrap()).unwrap();
        let corrupt = "{corrupt-leases-payload";
        std::fs::write(&lock_path, corrupt).unwrap();

        let acq_res = server
            .peers_acquire_lease(Parameters(PeerAcquireLeaseArgs {
                quark_id: "worker-alpha".to_string(),
                paths: vec!["crates/lib.rs".to_string()],
                ttl_secs: Some(60),
            }))
            .await;
        assert!(!acq_res.0.ok, "acquire must fail on corrupt lock table");
        assert_eq!(
            std::fs::read_to_string(&lock_path).unwrap(),
            corrupt,
            "corrupt lock table must not be overwritten"
        );

        let list_res = server.peers_list_leases(Parameters(PeerListLeasesArgs {})).await;
        assert!(!list_res.0.ok, "list_leases must surface corrupt lock table error");
    }

    #[tokio::test]
    async fn peers_detect_conflicts_flags_edits_violating_other_quark_lease() {
        let (_tmp, _main, peer_a) = fixture_multitree_repo();
        let server = ForgeMcpServer::new(&peer_a);

        // Sibling worker-beta holds a lease on leased.rs while peer-alpha edits it locally.
        let acq_res = server
            .peers_acquire_lease(Parameters(PeerAcquireLeaseArgs {
                quark_id: "worker-beta".to_string(),
                paths: vec!["leased.rs".to_string()],
                ttl_secs: Some(60),
            }))
            .await;
        assert!(acq_res.0.ok);
        std::fs::write(peer_a.join("leased.rs"), "pub fn edit() {}\n").unwrap();

        let res = server
            .peers_detect_conflicts(Parameters(PeerConflictsArgs {}))
            .await;
        assert!(!res.0.ok, "editing a file leased by another quark must flag a conflict");
        let blocks = res.0.blocks.as_deref().unwrap_or("");
        assert!(blocks.contains("leased.rs"), "expected leased.rs in report: {blocks}");
        assert!(blocks.contains("worker-beta"), "expected lease holder in report: {blocks}");
    }

    #[tokio::test]
    async fn peers_acquire_lease_serializes_concurrent_mcp_calls() {
        let (_tmp, _main, peer_a) = fixture_multitree_repo();
        let server = std::sync::Arc::new(ForgeMcpServer::new(&peer_a));

        let mut handles = Vec::new();
        for i in 0..6 {
            let srv = std::sync::Arc::clone(&server);
            handles.push(tokio::spawn(async move {
                srv.peers_acquire_lease(Parameters(PeerAcquireLeaseArgs {
                    quark_id: format!("worker-{i}"),
                    paths: vec!["crates/shared.rs".to_string()],
                    ttl_secs: Some(60),
                }))
                .await
                .0
                .ok
            }));
        }

        let mut winners = 0;
        for h in handles {
            if h.await.unwrap() {
                winners += 1;
            }
        }
        assert_eq!(winners, 1, "exactly one concurrent MCP acquire call may win the shared path");
    }
}

