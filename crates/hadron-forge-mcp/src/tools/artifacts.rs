//! The **artifacts** family: shared typed artifact bus (`hadron_lattice::artifacts`).
//!
//! Allows quarks across isolated git worktrees to publish, read, list, and delete
//! typed artifacts (`markdown`, `mermaid`, `openapi`, `diff`) in `<repo>/.hadron/artifacts/`
//! so Chamber's `Mission > Artifacts` rail can render them interactively.

use super::{ForgeMcpServer, ToolResponse};
use hadron_lattice::artifacts::{
    delete_artifact, list_artifacts, publish_artifact, read_artifact_full, validate_artifact_id,
    ArtifactPayload,
};
use rmcp::handler::server::wrapper::{Json, Parameters};
use rmcp::schemars::JsonSchema;
use rmcp::{tool, tool_router};
use serde::Deserialize;
use std::path::{Path, PathBuf};

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ArtifactPublishArgs {
    /// Unique artifact identifier (`[a-zA-Z0-9_-]`, 1..=128 chars, e.g. "auth-flow-diagram")
    pub id: String,
    /// Author identifier (e.g. "@orchestrator", "cli-agy", or "human")
    #[serde(default)]
    pub author: Option<String>,
    /// Artifact kind: "markdown", "mermaid", "openapi", or "diff"
    pub kind: String,
    /// Full artifact content (Markdown, Mermaid syntax, JSON string for openapi, or unified diff)
    pub content: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ArtifactReadArgs {
    /// Artifact identifier to read
    pub id: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ArtifactListArgs {}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ArtifactDeleteArgs {
    /// Artifact identifier to delete
    pub id: String,
}

/// Resolve the shared `<repo_root>` for `.hadron/artifacts/` so worktree-scoped MCP
/// servers publish into `<repo_root>/.hadron/artifacts/` rather than a worktree-local
/// `<worktree>/.hadron/` directory.
fn shared_repo_root(server: &ForgeMcpServer) -> PathBuf {
    let hadron_dir = server.hadron_dir();
    let default_local = server.root.path().join(".hadron");
    if hadron_dir != default_local {
        if let Some(parent) = hadron_dir.parent() {
            return parent.to_path_buf();
        }
    }
    hadron_forge::nucleus::derive_shared_hadron_dir(server.root.path())
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| server.root.path().to_path_buf())
}

#[tool_router(router = artifacts_router, vis = "pub(super)")]
impl ForgeMcpServer {
    #[tool(
        name = "hadron_forge_artifact_publish",
        description = "Publish or update a typed artifact (markdown, mermaid, openapi, diff) in the shared .hadron/artifacts/ bus"
    )]
    pub async fn artifact_publish(
        &self,
        Parameters(args): Parameters<ArtifactPublishArgs>,
    ) -> Json<ToolResponse> {
        if let Err(e) = validate_artifact_id(&args.id) {
            return Json(ToolResponse::error(format!("Invalid artifact id: {e}")));
        }

        let kind_norm = args.kind.trim().to_ascii_lowercase();
        let payload = match kind_norm.as_str() {
            "markdown" => ArtifactPayload::Markdown(args.content),
            "mermaid" => ArtifactPayload::DiagramMermaid(args.content),
            "diff" => ArtifactPayload::UnifiedDiff(args.content),
            "openapi" => match serde_json::from_str::<serde_json::Value>(&args.content) {
                Ok(v) => ArtifactPayload::OpenApiJson(v),
                Err(e) => {
                    return Json(ToolResponse::error(format!(
                        "Invalid OpenAPI JSON content: {e}"
                    )));
                }
            },
            other => {
                return Json(ToolResponse::error(format!(
                    "Invalid artifact kind `{other}`; expected one of: markdown, mermaid, openapi, diff"
                )));
            }
        };

        let repo_root = shared_repo_root(self);
        let id = args.id;
        let author = args
            .author
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("quark")
            .to_string();

        let res = tokio::task::spawn_blocking(move || {
            let path = publish_artifact(&repo_root, &id, &author, payload)?;
            Ok::<_, anyhow::Error>((id, kind_norm, author, path))
        })
        .await;

        match res {
            Ok(Ok((id, kind, author, path))) => {
                let body = serde_json::json!({
                    "id": id,
                    "kind": kind,
                    "author": author,
                    "path": path.display().to_string(),
                });
                Json(ToolResponse::success(Some(
                    serde_json::to_string_pretty(&body)
                        .unwrap_or_else(|_| format!("Published artifact `{}`", body["id"])),
                )))
            }
            Ok(Err(e)) => Json(ToolResponse::error(format!("Failed to publish artifact: {e}"))),
            Err(e) => Json(ToolResponse::error(format!("Artifact publish task failed: {e}"))),
        }
    }

    #[tool(
        name = "hadron_forge_artifact_read",
        description = "Read metadata and payload for a typed artifact from the shared .hadron/artifacts/ bus"
    )]
    pub async fn artifact_read(
        &self,
        Parameters(args): Parameters<ArtifactReadArgs>,
    ) -> Json<ToolResponse> {
        if let Err(e) = validate_artifact_id(&args.id) {
            return Json(ToolResponse::error(format!("Invalid artifact id: {e}")));
        }

        let repo_root = shared_repo_root(self);
        let id = args.id;
        let res = tokio::task::spawn_blocking(move || read_artifact_full(&repo_root, &id)).await;

        match res {
            Ok(Ok((meta, payload))) => {
                let out = serde_json::json!({
                    "meta": meta,
                    "payload": payload,
                });
                let json = serde_json::to_string_pretty(&out).unwrap_or_default();
                Json(ToolResponse::success(Some(json)))
            }
            Ok(Err(e)) => Json(ToolResponse::error(format!("Failed to read artifact: {e}"))),
            Err(e) => Json(ToolResponse::error(format!("Artifact read task failed: {e}"))),
        }
    }

    #[tool(
        name = "hadron_forge_artifact_list",
        description = "List all typed artifacts stored in the shared .hadron/artifacts/ bus"
    )]
    pub async fn artifact_list(
        &self,
        Parameters(_args): Parameters<ArtifactListArgs>,
    ) -> Json<ToolResponse> {
        let repo_root = shared_repo_root(self);
        let res = tokio::task::spawn_blocking(move || list_artifacts(&repo_root)).await;

        match res {
            Ok(Ok(entries)) => {
                let json =
                    serde_json::to_string_pretty(&entries).unwrap_or_else(|_| "[]".to_string());
                Json(ToolResponse::success(Some(json)))
            }
            Ok(Err(e)) => Json(ToolResponse::error(format!("Failed to list artifacts: {e}"))),
            Err(e) => Json(ToolResponse::error(format!("Artifact list task failed: {e}"))),
        }
    }

    #[tool(
        name = "hadron_forge_artifact_delete",
        description = "Delete a typed artifact by id from the shared .hadron/artifacts/ bus"
    )]
    pub async fn artifact_delete(
        &self,
        Parameters(args): Parameters<ArtifactDeleteArgs>,
    ) -> Json<ToolResponse> {
        if let Err(e) = validate_artifact_id(&args.id) {
            return Json(ToolResponse::error(format!("Invalid artifact id: {e}")));
        }

        let repo_root = shared_repo_root(self);
        let id_for_task = args.id.clone();
        let res =
            tokio::task::spawn_blocking(move || delete_artifact(&repo_root, &id_for_task)).await;

        match res {
            Ok(Ok(true)) => Json(ToolResponse::success(Some(format!(
                "Deleted artifact `{}`",
                args.id
            )))),
            Ok(Ok(false)) => Json(ToolResponse::error(format!(
                "Artifact `{}` not found",
                args.id
            ))),
            Ok(Err(e)) => Json(ToolResponse::error(format!("Failed to delete artifact: {e}"))),
            Err(e) => Json(ToolResponse::error(format!("Artifact delete task failed: {e}"))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;
    use tempfile::tempdir;

    #[tokio::test]
    async fn artifact_mcp_tools_round_trip_lifecycle() {
        let dir = tempdir().unwrap();
        let server = ForgeMcpServer::new(dir.path());

        let pub_md = server
            .artifact_publish(Parameters(ArtifactPublishArgs {
                id: "arch-notes".into(),
                author: Some("@acp-agy".into()),
                kind: "markdown".into(),
                content: "# Architecture\nDetails.".into(),
            }))
            .await;
        assert!(pub_md.0.ok, "publish markdown failed: {:?}", pub_md.0.reason);

        let pub_api = server
            .artifact_publish(Parameters(ArtifactPublishArgs {
                id: "users-openapi".into(),
                author: Some("@architect".into()),
                kind: "openapi".into(),
                content: r#"{"openapi":"3.1.0","info":{"title":"Users","version":"1.0"}}"#.into(),
            }))
            .await;
        assert!(pub_api.0.ok, "publish openapi failed: {:?}", pub_api.0.reason);

        let list_res = server.artifact_list(Parameters(ArtifactListArgs {})).await;
        assert!(list_res.0.ok);
        let list_body = list_res.0.blocks.unwrap();
        assert!(list_body.contains("arch-notes"));
        assert!(list_body.contains("users-openapi"));

        let read_res = server
            .artifact_read(Parameters(ArtifactReadArgs {
                id: "users-openapi".into(),
            }))
            .await;
        assert!(read_res.0.ok);
        let read_json: serde_json::Value =
            serde_json::from_str(read_res.0.blocks.as_deref().unwrap()).unwrap();
        assert_eq!(read_json["meta"]["kind"], "openapi");
        assert_eq!(read_json["payload"]["OpenApiJson"]["info"]["title"], "Users");

        let del_res = server
            .artifact_delete(Parameters(ArtifactDeleteArgs {
                id: "arch-notes".into(),
            }))
            .await;
        assert!(del_res.0.ok);

        let del_missing = server
            .artifact_delete(Parameters(ArtifactDeleteArgs {
                id: "arch-notes".into(),
            }))
            .await;
        assert!(!del_missing.0.ok);
    }

    #[tokio::test]
    async fn artifact_mcp_tools_reject_invalid_kind_openapi_json_and_traversal_id() {
        let dir = tempdir().unwrap();
        let server = ForgeMcpServer::new(dir.path());

        let bad_kind = server
            .artifact_publish(Parameters(ArtifactPublishArgs {
                id: "bad-kind".into(),
                author: None,
                kind: "png".into(),
                content: "binary".into(),
            }))
            .await;
        assert!(!bad_kind.0.ok);

        let bad_json = server
            .artifact_publish(Parameters(ArtifactPublishArgs {
                id: "bad-openapi".into(),
                author: None,
                kind: "openapi".into(),
                content: "{not valid json".into(),
            }))
            .await;
        assert!(!bad_json.0.ok);

        for bad_id in ["../escape", "sub/dir", "sub\\dir", "", "bad\0id"] {
            let pub_bad = server
                .artifact_publish(Parameters(ArtifactPublishArgs {
                    id: bad_id.into(),
                    author: None,
                    kind: "markdown".into(),
                    content: "hi".into(),
                }))
                .await;
            assert!(!pub_bad.0.ok, "publish should reject {bad_id:?}");

            let read_bad = server
                .artifact_read(Parameters(ArtifactReadArgs { id: bad_id.into() }))
                .await;
            assert!(!read_bad.0.ok, "read should reject {bad_id:?}");

            let del_bad = server
                .artifact_delete(Parameters(ArtifactDeleteArgs { id: bad_id.into() }))
                .await;
            assert!(!del_bad.0.ok, "delete should reject {bad_id:?}");
        }
    }

    #[tokio::test]
    async fn artifact_mcp_tools_resolve_shared_repo_root_from_quark_worktree() {
        let tmp = tempdir().unwrap();
        let main = tmp.path().join("main-repo");
        std::fs::create_dir_all(&main).unwrap();

        let git = |args: &[&str], cwd: &Path| {
            assert!(
                Command::new("git")
                    .args(args)
                    .current_dir(cwd)
                    .status()
                    .unwrap()
                    .success(),
                "git {args:?} failed"
            );
        };
        git(&["init", "-q"], &main);
        git(&["config", "user.email", "t@t"], &main);
        git(&["config", "user.name", "t"], &main);
        std::fs::write(main.join("README.md"), "hi\n").unwrap();
        git(&["add", "README.md"], &main);
        git(&["commit", "-qm", "init"], &main);

        let wt = main.join(".hadron").join("trees").join("acp-agy");
        std::fs::create_dir_all(wt.parent().unwrap()).unwrap();
        git(&["worktree", "add", "-q", wt.to_str().unwrap()], &main);

        let server = ForgeMcpServer::new(&wt);
        let pub_res = server
            .artifact_publish(Parameters(ArtifactPublishArgs {
                id: "wt-mermaid".into(),
                author: Some("@acp-agy".into()),
                kind: "mermaid".into(),
                content: "flowchart LR; A-->B;".into(),
            }))
            .await;
        assert!(pub_res.0.ok, "worktree publish failed: {:?}", pub_res.0.reason);

        assert!(
            main.join(".hadron/artifacts/wt-mermaid.json").is_file(),
            "artifact must land in shared main repo .hadron/artifacts/"
        );
        assert!(
            !wt.join(".hadron/artifacts").exists(),
            "artifact must not be created inside worktree-local .hadron/"
        );
    }
}
