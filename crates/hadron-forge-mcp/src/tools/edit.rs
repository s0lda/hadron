//! The **edit** family: change a file, or ask what its addressable blocks are.
//!
//! Every one of these is hash-checked — an edit names the block it believes it
//! is replacing, and a stale hash is refused rather than silently overwriting
//! whatever landed there in the meantime.

use super::{ForgeMcpServer, ToolResponse};
use hadron_forge::file::{
    apply_block_edit, create_file, delete_file_cas, read_blocks, replace_in_file,
    resolve_jailed_path_for_write, write_file_cas,
};
use rmcp::handler::server::wrapper::{Json, Parameters};
use rmcp::schemars::JsonSchema;
use rmcp::{tool, tool_router};
use serde::Deserialize;

#[derive(Debug, Deserialize, JsonSchema)]
pub struct EditArgs {
    pub path: String,
    pub target_hash: String,
    pub new_text: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct WriteFileArgs {
    pub path: String,
    pub content: String,
    pub expected_hash: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct CreateFileArgs {
    pub path: String,
    pub content: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct DeleteFileArgs {
    pub path: String,
    pub expected_hash: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ReadBlocksArgs {
    pub path: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct BatchEditItem {
    pub path: String,
    #[serde(default)]
    pub expected_hash: Option<String>,
    /// Full replacement file content (mutually exclusive with `old_text`/`new_text`).
    #[serde(default)]
    pub new_content: Option<String>,
    /// Exact substring to replace (must be paired with `new_text`).
    #[serde(default)]
    pub old_text: Option<String>,
    /// Replacement substring paired with `old_text`.
    #[serde(default)]
    pub new_text: Option<String>,
    /// Replace all occurrences of `old_text` instead of requiring a unique match.
    #[serde(default)]
    pub replace_all: Option<bool>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct BatchEditArgs {
    pub operations: Vec<BatchEditItem>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ReplaceArgs {
    pub path: String,
    pub old_text: String,
    pub new_text: String,
    #[serde(default)]
    pub expected_digest: Option<String>,
    #[serde(default)]
    pub replace_all: Option<bool>,
}

impl ForgeMcpServer {
    fn publish_file_touch(&self, path: &str) {
        let hadron_dir = hadron_forge::nucleus::derive_shared_hadron_dir(self.root.path());
        if let Ok(bus) = hadron_lattice::GossipBus::new(&hadron_dir) {
            let msg = hadron_lattice::GossipMessage {
                quark: "mcp-forge".to_string(),
                timestamp: chrono::Utc::now(),
                payload: hadron_lattice::GossipPayload::FileTouch {
                    path: path.to_string(),
                    is_edit: true,
                },
            };
            let _ = bus.publish(&msg);
        }
    }
}

#[tool_router(router = edit_router, vis = "pub(super)")]
impl ForgeMcpServer {
    #[tool(
        name = "hadron_forge_edit",
        description = "Replace a specific AST block in a source file by its 8-hex content hash"
    )]
    pub async fn edit(&self, Parameters(args): Parameters<EditArgs>) -> Json<ToolResponse> {
        let res = apply_block_edit(&self.root, &args.path, &args.target_hash, &args.new_text);
        if res.is_ok() {
            self.publish_file_touch(&args.path);
        }
        match res {
            Ok(rep) => Json(ToolResponse::success(Some(rep.blocks))),
            Err(e) => Json(ToolResponse::error(e.to_string())),
        }
    }

    #[tool(
        name = "hadron_forge_write_file",
        description = "Write whole file content under optimistic concurrency (Compare-And-Swap on file hash)"
    )]
    pub async fn write_file(&self, Parameters(args): Parameters<WriteFileArgs>) -> Json<ToolResponse> {
        let full_path = match resolve_jailed_path_for_write(&self.root, &args.path) {
            Ok(p) => p,
            Err(e) => return Json(ToolResponse::error(e.to_string())),
        };
        let mut guard = hadron_forge::tree_guard::TreeGuard::new();
        if full_path.exists() {
            if let Ok(hash) = guard.watch_file(&full_path) {
                if let Some(expected) = &args.expected_hash {
                    if !hadron_forge::cas_digest_matches(expected, &hash) {
                        return Json(ToolResponse::error(format!(
                            "TreeGuard detected stale buffer conflict on {}: expected hash {} but disk has {}",
                            args.path, expected, hash
                        )));
                    }
                }
            }
        }

        let res = write_file_cas(&self.root, &args.path, &args.content, args.expected_hash.as_deref());
        if res.is_ok() {
            self.publish_file_touch(&args.path);
        }
        match res {
            Ok(rep) => Json(ToolResponse::success(Some(rep.blocks))),
            Err(e) => Json(ToolResponse::error(e.to_string())),
        }
    }

    #[tool(
        name = "hadron_forge_batch_edit",
        description = "Execute an atomic multi-file batch edit transaction with rollback on failure. Each operation accepts either full-file new_content or surgical old_text + new_text (optional replace_all)."
    )]
    pub async fn batch_edit(&self, Parameters(args): Parameters<BatchEditArgs>) -> Json<ToolResponse> {
        let mut guard = hadron_forge::tree_guard::TreeGuard::new();
        let mut tx = hadron_forge::transaction::BatchEditTransaction::new();
        let mut touched_paths = Vec::with_capacity(args.operations.len());

        for op in args.operations {
            let full_path = match resolve_jailed_path_for_write(&self.root, &op.path) {
                Ok(p) => p,
                Err(e) => {
                    return Json(ToolResponse::error(format!(
                        "Path `{}` rejected: {e}",
                        op.path
                    )));
                }
            };
            let has_full = op.new_content.is_some();
            let has_surgical =
                op.old_text.is_some() || op.new_text.is_some() || op.replace_all.is_some();
            if has_full && has_surgical {
                return Json(ToolResponse::error(format!(
                    "Operation on `{}` rejected: specify either new_content or old_text+new_text, not both",
                    op.path
                )));
            }
            if !has_full && (op.old_text.is_none() || op.new_text.is_none()) {
                return Json(ToolResponse::error(format!(
                    "Operation on `{}` rejected: specify either new_content or both old_text and new_text",
                    op.path
                )));
            }

            if full_path.exists() {
                if let Ok(hash) = guard.watch_file(&full_path) {
                    if let Some(expected) = &op.expected_hash {
                        if !hadron_forge::cas_digest_matches(expected, &hash) {
                            return Json(ToolResponse::error(format!(
                                "TreeGuard detected stale buffer conflict on {}: expected hash {} but disk has {}",
                                op.path, expected, hash
                            )));
                        }
                    }
                }
            }

            let resolved_content = match (op.new_content, op.old_text, op.new_text) {
                (Some(content), None, None) => content,
                (None, Some(old_text), Some(new_text)) => {
                    let current = match hadron_lattice::json_store::read_bounded_utf8(
                        &full_path,
                        16 * 1024 * 1024,
                    ) {
                        Ok(c) => c,
                        Err(e) => {
                            return Json(ToolResponse::error(format!(
                                "Operation on `{}` failed to read file: {}",
                                op.path,
                                e.into_io_error()
                            )));
                        }
                    };
                    match hadron_forge::file::apply_substring_replacement(
                        &current,
                        &old_text,
                        &new_text,
                        op.replace_all.unwrap_or(false),
                    ) {
                        Ok((updated, _count)) => updated,
                        Err(e) => {
                            return Json(ToolResponse::error(format!(
                                "Operation on `{}` rejected: {e}",
                                op.path
                            )));
                        }
                    }
                }
                _ => unreachable!("validated above"),
            };

            touched_paths.push(op.path);
            tx.add_edit(hadron_forge::transaction::FileEditOp {
                path: full_path,
                expected_hash: op.expected_hash,
                new_content: resolved_content,
            });
        }

        match tx.validate_and_apply() {
            Ok(report) => {
                for rel in &touched_paths {
                    self.publish_file_touch(rel);
                }
                Json(ToolResponse::success(Some(format!(
                    "Committed batch transaction: {} file(s) modified, {} bytes written",
                    report.files_modified.len(),
                    report.total_bytes_written
                ))))
            }
            Err(e) => Json(ToolResponse::error(format!(
                "Batch transaction rolled back: {e}"
            ))),
        }
    }

    #[tool(
        name = "hadron_forge_create_file",
        description = "Create a new file, failing if the file already exists"
    )]
    pub async fn create_file(&self, Parameters(args): Parameters<CreateFileArgs>) -> Json<ToolResponse> {
        match create_file(&self.root, &args.path, &args.content) {
            Ok(rep) => Json(ToolResponse::success(Some(rep.blocks))),
            Err(e) => Json(ToolResponse::error(e.to_string())),
        }
    }

    #[tool(
        name = "hadron_forge_delete_file",
        description = "Delete a file safely, optionally verifying its content hash first"
    )]
    pub async fn delete_file(&self, Parameters(args): Parameters<DeleteFileArgs>) -> Json<ToolResponse> {
        match delete_file_cas(&self.root, &args.path, args.expected_hash.as_deref()) {
            Ok(()) => Json(ToolResponse::success(None)),
            Err(e) => Json(ToolResponse::error(e.to_string())),
        }
    }

    #[tool(
        name = "hadron_forge_replace",
        description = "Surgically replace an exact substring inside a jailed file under optional CAS digest check. Rejects empty, missing, or ambiguous multiple matches unless replace_all is true."
    )]
    pub async fn replace(&self, Parameters(args): Parameters<ReplaceArgs>) -> Json<ToolResponse> {
        let replace_all = args.replace_all.unwrap_or(false);
        let res = replace_in_file(
            &self.root,
            &args.path,
            &args.old_text,
            &args.new_text,
            args.expected_digest.as_deref(),
            replace_all,
        );
        if res.is_ok() {
            self.publish_file_touch(&args.path);
        }
        match res {
            Ok(rep) => Json(ToolResponse::success(Some(format!(
                "Replaced {} occurrence(s) in {} (digest: {}, full_digest: {})",
                rep.replacements, args.path, rep.digest, rep.full_digest
            )))),
            Err(e) => Json(ToolResponse::error(e.to_string())),
        }
    }

    #[tool(
        name = "hadron_forge_read_blocks",
        description = "Inspect addressable AST block hashes and line ranges for a source file"
    )]
    pub async fn read_blocks(&self, Parameters(args): Parameters<ReadBlocksArgs>) -> Json<ToolResponse> {
        match read_blocks(&self.root, &args.path) {
            Ok(rep) => Json(ToolResponse::success(Some(rep.blocks))),
            Err(e) => Json(ToolResponse::error(e.to_string())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn tool_handlers_operate_on_jailed_root() {
        let dir = tempfile::tempdir().unwrap();
        let server = ForgeMcpServer::new(dir.path());

        // Create
        let res = server.create_file(Parameters(CreateFileArgs {
            path: "foo.rs".into(),
            content: "pub fn foo() {}\n".into(),
        })).await;
        assert_eq!(res.0.ok, true);
        assert!(res.0.blocks.as_ref().unwrap().contains("fn foo"));

        // Read blocks
        let res = server.read_blocks(Parameters(ReadBlocksArgs {
            path: "foo.rs".into(),
        })).await;
        assert_eq!(res.0.ok, true);
        let blocks = res.0.blocks.as_ref().unwrap();
        let hash = blocks.split("Hash: ").nth(1).unwrap().split(']').next().unwrap();

        // Edit
        let res = server.edit(Parameters(EditArgs {
            path: "foo.rs".into(),
            target_hash: hash.into(),
            new_text: "pub fn foo() { println!(\"hi\"); }\n".into(),
        })).await;
        assert_eq!(res.0.ok, true);
        assert!(std::fs::read_to_string(dir.path().join("foo.rs")).unwrap().contains("println!"));

        // Write CAS
        let cur_hash = hadron_forge::block::short_hash(&std::fs::read_to_string(dir.path().join("foo.rs")).unwrap());
        let res = server.write_file(Parameters(WriteFileArgs {
            path: "foo.rs".into(),
            content: "pub fn foo() { println!(\"bye\"); }\n".into(),
            expected_hash: Some(cur_hash),
        })).await;
        assert_eq!(res.0.ok, true);

        // Delete
        let cur_hash = hadron_forge::block::short_hash(&std::fs::read_to_string(dir.path().join("foo.rs")).unwrap());
        let res = server.delete_file(Parameters(DeleteFileArgs {
            path: "foo.rs".into(),
            expected_hash: Some(cur_hash),
        })).await;
        assert_eq!(res.0.ok, true);
        assert!(!dir.path().join("foo.rs").exists());

        // Batch Edit
        let res = server.batch_edit(Parameters(BatchEditArgs {
            operations: vec![
                BatchEditItem {
                    path: "batch_a.rs".into(),
                    expected_hash: None,
                    new_content: Some("pub fn a() {}".into()),
                    old_text: None,
                    new_text: None,
                    replace_all: None,
                },
                BatchEditItem {
                    path: "batch_b.rs".into(),
                    expected_hash: None,
                    new_content: Some("pub fn b() {}".into()),
                    old_text: None,
                    new_text: None,
                    replace_all: None,
                },
            ],
        })).await;
        assert!(res.0.ok);
        assert!(dir.path().join("batch_a.rs").exists());
        assert!(dir.path().join("batch_b.rs").exists());
    }

    #[tokio::test]
    async fn worktree_edit_and_write_publish_gossip_to_shared_repo_hadron() {
        let repo = tempfile::tempdir().unwrap();
        let wt = repo.path().join(".hadron").join("trees").join("cli-agy");
        std::fs::create_dir_all(&wt).unwrap();
        let server = ForgeMcpServer::new(&wt);

        let res = server
            .write_file(Parameters(WriteFileArgs {
                path: "lib.rs".into(),
                content: "pub fn hello() {}\n".into(),
                expected_hash: None,
            }))
            .await;
        assert!(res.0.ok);
        assert!(
            !wt.join(".hadron").exists(),
            "worktree must not grow a nested .hadron from GossipBus"
        );
        assert!(
            repo.path().join(".hadron").join("gossip").join("bus.ndjson").is_file(),
            "GossipBus must publish to shared <repo_root>/.hadron/gossip/bus.ndjson"
        );
    }

    #[tokio::test]
    async fn batch_edit_and_write_file_reject_path_traversal_and_absolute_escapes() {
        let parent = tempfile::tempdir().unwrap();
        let jail = parent.path().join("jail");
        std::fs::create_dir_all(&jail).unwrap();
        let outside_file = parent.path().join("secret.txt");
        std::fs::write(&outside_file, "untouched").unwrap();

        let server = ForgeMcpServer::new(&jail);

        // 1. batch_edit relative traversal (`../secret.txt`) must be rejected before writing
        let res = server
            .batch_edit(Parameters(BatchEditArgs {
                operations: vec![BatchEditItem {
                    path: "../secret.txt".into(),
                    expected_hash: None,
                    new_content: Some("pwned".into()),
                    old_text: None,
                    new_text: None,
                    replace_all: None,
                }],
            }))
            .await;
        assert!(!res.0.ok, "batch_edit must reject ../ traversal");
        assert_eq!(std::fs::read_to_string(&outside_file).unwrap(), "untouched");

        // 2. batch_edit absolute path outside root must be rejected
        let res_abs = server
            .batch_edit(Parameters(BatchEditArgs {
                operations: vec![BatchEditItem {
                    path: outside_file.to_string_lossy().into_owned(),
                    expected_hash: None,
                    new_content: Some("pwned".into()),
                    old_text: None,
                    new_text: None,
                    replace_all: None,
                }],
            }))
            .await;
        assert!(!res_abs.0.ok, "batch_edit must reject absolute outside paths");
        assert_eq!(std::fs::read_to_string(&outside_file).unwrap(), "untouched");

        // 3. write_file must reject outside path BEFORE TreeGuard exposes a hash mismatch oracle
        let res_wf = server
            .write_file(Parameters(WriteFileArgs {
                path: "../secret.txt".into(),
                content: "pwned".into(),
                expected_hash: Some("00000000".into()),
            }))
            .await;
        assert!(!res_wf.0.ok);
        let err_msg = res_wf.0.reason.unwrap_or_default();
        assert!(
            !err_msg.contains("TreeGuard"),
            "write_file must reject escaped path before probing file hash, got: {err_msg}"
        );
        assert_eq!(std::fs::read_to_string(&outside_file).unwrap(), "untouched");
    }

    #[tokio::test]
    async fn batch_edit_accepts_short_hash_and_rolls_back_atomically_on_mid_batch_failure() {
        let dir = tempfile::tempdir().unwrap();
        let server = ForgeMcpServer::new(dir.path());
        std::fs::write(dir.path().join("a.rs"), "pub fn a() -> i32 { 1 }\n").unwrap();
        std::fs::write(dir.path().join("b.rs"), "pub fn b() -> i32 { 2 }\n").unwrap();
        std::fs::write(dir.path().join("blocker"), "not a directory").unwrap();

        let short_a = hadron_forge::block::short_hash("pub fn a() -> i32 { 1 }\n");
        let full_b = hadron_forge::transaction::BatchEditTransaction::hash_content(
            "pub fn b() -> i32 { 2 }\n",
        );

        // 1. Empty / partial prefix hash must be rejected on an existing file.
        let bad = server
            .batch_edit(Parameters(BatchEditArgs {
                operations: vec![BatchEditItem {
                    path: "a.rs".into(),
                    expected_hash: Some(String::new()),
                    new_content: Some("bad".into()),
                    old_text: None,
                    new_text: None,
                    replace_all: None,
                }],
            }))
            .await;
        assert!(!bad.0.ok, "empty expected_hash on existing file must fail");
        assert_eq!(
            std::fs::read_to_string(dir.path().join("a.rs")).unwrap(),
            "pub fn a() -> i32 { 1 }\n"
        );

        // 2. Both 8-hex short_hash and 64-hex full blake3 hash succeed atomically.
        let ok = server
            .batch_edit(Parameters(BatchEditArgs {
                operations: vec![
                    BatchEditItem {
                        path: "a.rs".into(),
                        expected_hash: Some(short_a),
                        new_content: Some("pub fn a() -> i32 { 10 }\n".into()),
                        old_text: None,
                        new_text: None,
                        replace_all: None,
                    },
                    BatchEditItem {
                        path: "b.rs".into(),
                        expected_hash: Some(full_b),
                        new_content: Some("pub fn b() -> i32 { 20 }\n".into()),
                        old_text: None,
                        new_text: None,
                        replace_all: None,
                    },
                ],
            }))
            .await;
        assert!(ok.0.ok, "batch_edit with short_hash + full hash failed: {:?}", ok.0.reason);
        assert_eq!(
            std::fs::read_to_string(dir.path().join("a.rs")).unwrap(),
            "pub fn a() -> i32 { 10 }\n"
        );
        assert_eq!(
            std::fs::read_to_string(dir.path().join("b.rs")).unwrap(),
            "pub fn b() -> i32 { 20 }\n"
        );

        // 3. Mid-batch write failure rolls back both modified and newly created files cleanly.
        let short_a2 = hadron_forge::block::short_hash("pub fn a() -> i32 { 10 }\n");
        let rb = server
            .batch_edit(Parameters(BatchEditArgs {
                operations: vec![
                    BatchEditItem {
                        path: "a.rs".into(),
                        expected_hash: Some(short_a2),
                        new_content: Some("pub fn a() -> i32 { 999 }\n".into()),
                        old_text: None,
                        new_text: None,
                        replace_all: None,
                    },
                    BatchEditItem {
                        path: "new_temp.rs".into(),
                        expected_hash: None,
                        new_content: Some("pub fn temp() {}\n".into()),
                        old_text: None,
                        new_text: None,
                        replace_all: None,
                    },
                    BatchEditItem {
                        path: "blocker/child.rs".into(),
                        expected_hash: None,
                        new_content: Some("fails mkdir".into()),
                        old_text: None,
                        new_text: None,
                        replace_all: None,
                    },
                ],
            }))
            .await;
        assert!(!rb.0.ok, "mid-batch mkdir failure must fail");
        assert_eq!(
            std::fs::read_to_string(dir.path().join("a.rs")).unwrap(),
            "pub fn a() -> i32 { 10 }\n",
            "a.rs must be restored to its pre-batch content"
        );
        assert!(
            !dir.path().join("new_temp.rs").exists(),
            "newly created file in failed batch must be removed on rollback"
        );
    }

    #[tokio::test]
    async fn write_file_and_delete_file_accept_short_and_full_hash_and_reject_empty_or_mismatch() {
        let dir = tempfile::tempdir().unwrap();
        let server = ForgeMcpServer::new(dir.path());
        std::fs::write(dir.path().join("cas.rs"), "pub fn v() -> i32 { 1 }\n").unwrap();

        let short1 = hadron_forge::block::short_hash("pub fn v() -> i32 { 1 }\n");
        let full1 = hadron_forge::transaction::BatchEditTransaction::hash_content(
            "pub fn v() -> i32 { 1 }\n",
        );

        // Reject empty, partial, and stale hashes on write_file.
        for bad in ["", &short1[..4], &full1[..12], "00000000"] {
            let err = server
                .write_file(Parameters(WriteFileArgs {
                    path: "cas.rs".into(),
                    content: "pub fn v() -> i32 { 99 }\n".into(),
                    expected_hash: Some(bad.to_string()),
                }))
                .await;
            assert!(!err.0.ok, "write_file must reject bad expected_hash {bad:?}");
        }

        // Accept full 64-hex blake3 hash on write_file.
        let ok_full = server
            .write_file(Parameters(WriteFileArgs {
                path: "cas.rs".into(),
                content: "pub fn v() -> i32 { 2 }\n".into(),
                expected_hash: Some(full1),
            }))
            .await;
        assert!(ok_full.0.ok, "write_file with full hash failed: {:?}", ok_full.0.reason);

        // Accept 8-hex short_hash on write_file.
        let short2 = hadron_forge::block::short_hash("pub fn v() -> i32 { 2 }\n");
        let ok_short = server
            .write_file(Parameters(WriteFileArgs {
                path: "cas.rs".into(),
                content: "pub fn v() -> i32 { 3 }\n".into(),
                expected_hash: Some(short2),
            }))
            .await;
        assert!(ok_short.0.ok, "write_file with short_hash failed: {:?}", ok_short.0.reason);

        // Reject empty, partial, and stale hashes on delete_file.
        let short3 = hadron_forge::block::short_hash("pub fn v() -> i32 { 3 }\n");
        let full3 = hadron_forge::transaction::BatchEditTransaction::hash_content(
            "pub fn v() -> i32 { 3 }\n",
        );
        for bad in ["", &short3[..4], &full3[..12], "00000000"] {
            let err = server
                .delete_file(Parameters(DeleteFileArgs {
                    path: "cas.rs".into(),
                    expected_hash: Some(bad.to_string()),
                }))
                .await;
            assert!(!err.0.ok, "delete_file must reject bad expected_hash {bad:?}");
            assert!(dir.path().join("cas.rs").exists());
        }

        // Accept full 64-hex blake3 hash on delete_file, then short_hash on a second file.
        let del_full = server
            .delete_file(Parameters(DeleteFileArgs {
                path: "cas.rs".into(),
                expected_hash: Some(full3),
            }))
            .await;
        assert!(del_full.0.ok, "delete_file with full hash failed: {:?}", del_full.0.reason);
        assert!(!dir.path().join("cas.rs").exists());

        std::fs::write(dir.path().join("cas2.rs"), "pub fn w() {}\n").unwrap();
        let del_short = server
            .delete_file(Parameters(DeleteFileArgs {
                path: "cas2.rs".into(),
                expected_hash: Some(hadron_forge::block::short_hash("pub fn w() {}\n")),
            }))
            .await;
        assert!(del_short.0.ok, "delete_file with short_hash failed: {:?}", del_short.0.reason);
        assert!(!dir.path().join("cas2.rs").exists());
    }

    #[tokio::test]
    async fn replace_tool_applies_cas_publishes_gossip_and_rejects_bad_calls() {
        let repo = tempfile::tempdir().unwrap();
        let wt = repo.path().join(".hadron").join("trees").join("acp-agy");
        std::fs::create_dir_all(&wt).unwrap();
        std::fs::write(wt.join("lib.rs"), "pub fn v() -> i32 { 1 }\npub fn w() -> i32 { 1 }\n").unwrap();
        let server = ForgeMcpServer::new(&wt);

        // Ambiguous rejected
        let amb = server
            .replace(Parameters(ReplaceArgs {
                path: "lib.rs".into(),
                old_text: "-> i32 { 1 }".into(),
                new_text: "-> i32 { 2 }".into(),
                expected_digest: None,
                replace_all: Some(false),
            }))
            .await;
        assert!(!amb.0.ok);
        assert!(amb.0.reason.unwrap_or_default().contains("ambiguous"));

        // Escape rejected before hash oracle
        let esc = server
            .replace(Parameters(ReplaceArgs {
                path: "../evil.rs".into(),
                old_text: "a".into(),
                new_text: "b".into(),
                expected_digest: Some("00000000".into()),
                replace_all: None,
            }))
            .await;
        assert!(!esc.0.ok);
        assert!(esc.0.reason.unwrap_or_default().contains("escapes root"));

        // Unique CAS replace succeeds and publishes gossip to shared repo .hadron
        let digest = hadron_forge::block::short_hash(&std::fs::read_to_string(wt.join("lib.rs")).unwrap());
        let ok = server
            .replace(Parameters(ReplaceArgs {
                path: "lib.rs".into(),
                old_text: "pub fn v() -> i32 { 1 }".into(),
                new_text: "pub fn v() -> i32 { 9 }".into(),
                expected_digest: Some(digest),
                replace_all: None,
            }))
            .await;
        assert!(ok.0.ok, "replace failed: {:?}", ok.0.reason);
        let msg = ok.0.blocks.unwrap();
        assert!(msg.contains("Replaced 1 occurrence(s)"));
        assert!(msg.contains("digest:"));
        assert!(repo.path().join(".hadron/gossip/bus.ndjson").is_file());
        assert!(!wt.join(".hadron").exists());
    }

    #[tokio::test]
    async fn batch_edit_supports_surgical_ops_validation_rollback_and_gossip() {
        let repo = tempfile::tempdir().unwrap();
        let wt = repo.path().join(".hadron").join("trees").join("acp-agy");
        std::fs::create_dir_all(&wt).unwrap();
        std::fs::write(wt.join("a.rs"), "pub fn a() -> i32 { 1 }\npub fn a2() -> i32 { 1 }\n").unwrap();
        std::fs::write(wt.join("b.rs"), "pub fn b() -> i32 { 2 }\n").unwrap();
        std::fs::write(wt.join("blocker"), "not a dir").unwrap();
        let server = ForgeMcpServer::new(&wt);

        // Reject neither
        let neither = server
            .batch_edit(Parameters(BatchEditArgs {
                operations: vec![BatchEditItem {
                    path: "b.rs".into(),
                    expected_hash: None,
                    new_content: None,
                    old_text: None,
                    new_text: None,
                    replace_all: None,
                }],
            }))
            .await;
        assert!(!neither.0.ok);
        assert!(neither.0.reason.unwrap_or_default().contains("either new_content or both"));

        // Reject both
        let both = server
            .batch_edit(Parameters(BatchEditArgs {
                operations: vec![BatchEditItem {
                    path: "b.rs".into(),
                    expected_hash: None,
                    new_content: Some("full".into()),
                    old_text: Some("2".into()),
                    new_text: Some("3".into()),
                    replace_all: None,
                }],
            }))
            .await;
        assert!(!both.0.ok);
        assert!(both.0.reason.unwrap_or_default().contains("not both"));

        // Reject ambiguous surgical match without modifying b.rs
        let amb = server
            .batch_edit(Parameters(BatchEditArgs {
                operations: vec![
                    BatchEditItem {
                        path: "b.rs".into(),
                        expected_hash: None,
                        new_content: None,
                        old_text: Some("-> i32 { 2 }".into()),
                        new_text: Some("-> i32 { 9 }".into()),
                        replace_all: None,
                    },
                    BatchEditItem {
                        path: "a.rs".into(),
                        expected_hash: None,
                        new_content: None,
                        old_text: Some("-> i32 { 1 }".into()),
                        new_text: Some("-> i32 { 8 }".into()),
                        replace_all: Some(false),
                    },
                ],
            }))
            .await;
        assert!(!amb.0.ok);
        assert!(amb.0.reason.unwrap_or_default().contains("ambiguous"));
        assert_eq!(
            std::fs::read_to_string(wt.join("b.rs")).unwrap(),
            "pub fn b() -> i32 { 2 }\n"
        );

        // Surgical rollback on later mkdir failure
        let rb = server
            .batch_edit(Parameters(BatchEditArgs {
                operations: vec![
                    BatchEditItem {
                        path: "b.rs".into(),
                        expected_hash: None,
                        new_content: None,
                        old_text: Some("-> i32 { 2 }".into()),
                        new_text: Some("-> i32 { 99 }".into()),
                        replace_all: None,
                    },
                    BatchEditItem {
                        path: "blocker/child.rs".into(),
                        expected_hash: None,
                        new_content: Some("boom".into()),
                        old_text: None,
                        new_text: None,
                        replace_all: None,
                    },
                ],
            }))
            .await;
        assert!(!rb.0.ok);
        assert_eq!(
            std::fs::read_to_string(wt.join("b.rs")).unwrap(),
            "pub fn b() -> i32 { 2 }\n"
        );

        // Mixed surgical (replace_all) + full-file commit publishes GossipBus FileTouch for all files
        let ok = server
            .batch_edit(Parameters(BatchEditArgs {
                operations: vec![
                    BatchEditItem {
                        path: "a.rs".into(),
                        expected_hash: None,
                        new_content: None,
                        old_text: Some("-> i32 { 1 }".into()),
                        new_text: Some("-> i32 { 7 }".into()),
                        replace_all: Some(true),
                    },
                    BatchEditItem {
                        path: "c.rs".into(),
                        expected_hash: None,
                        new_content: Some("pub fn c() {}\n".into()),
                        old_text: None,
                        new_text: None,
                        replace_all: None,
                    },
                ],
            }))
            .await;
        assert!(ok.0.ok, "surgical batch_edit failed: {:?}", ok.0.reason);
        assert_eq!(
            std::fs::read_to_string(wt.join("a.rs")).unwrap(),
            "pub fn a() -> i32 { 7 }\npub fn a2() -> i32 { 7 }\n"
        );
        let bus = std::fs::read_to_string(repo.path().join(".hadron/gossip/bus.ndjson")).unwrap();
        assert!(bus.contains("\"a.rs\""), "{bus}");
        assert!(bus.contains("\"c.rs\""), "{bus}");
        assert!(!wt.join(".hadron").exists());
    }
}
