//! The **scratch** family: shared cross-worktree scratch bus tools.
//!
//! Allows quarks working in isolated git worktrees to write, read, and list
//! shared ephemeral plans, specs, execution traces, and coordination notes.

use super::{ForgeMcpServer, ToolResponse};
use rmcp::handler::server::wrapper::{Json, Parameters};
use rmcp::schemars::JsonSchema;
use rmcp::{tool, tool_router};
use serde::Deserialize;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ScratchWriteArgs {
    /// Relative filename or key in the scratch directory (e.g. "plan-draft.md")
    pub name: String,
    /// Content string to write
    pub content: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ScratchReadArgs {
    /// Relative filename or key to read
    pub name: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ScratchListArgs {}

/// Hard cap on a single shared scratch entry read into memory (`16 MiB`).
const MAX_SCRATCH_FILE_BYTES: usize = 16 * 1024 * 1024;

fn read_scratch_bounded(path: &Path, max_bytes: usize) -> Result<Option<String>, String> {
    match hadron_lattice::json_store::read_bounded_utf8(path, max_bytes) {
        Ok(content) => Ok(Some(content)),
        Err(e) if e.is_not_found() => Ok(None),
        Err(e) => Err(format!("Failed to read scratch: {}", e.into_io_error())),
    }
}

fn scratch_dir_for_root(root: &Path) -> PathBuf {
    hadron_forge::nucleus::derive_shared_hadron_dir(root).join("scratch")
}

/// Validate and jail a scratch entry name strictly inside `dir`.
///
/// Rejects empty names, null bytes, backslashes, absolute/drive-prefixed paths,
/// `.` / `..` segments, and symlink escapes via `hadron_forge::file::Root`.
fn resolve_scratch_path(dir: &Path, name: &str, for_write: bool) -> Result<PathBuf, String> {
    let clean_name = name.trim();
    if clean_name.is_empty()
        || clean_name.contains('\0')
        || clean_name.contains('\\')
        || clean_name.starts_with('/')
    {
        return Err("Invalid scratch name".to_string());
    }
    let rel = Path::new(clean_name);
    if rel.is_absolute() {
        return Err("Invalid scratch name".to_string());
    }
    let mut has_normal = false;
    for comp in rel.components() {
        match comp {
            std::path::Component::Normal(s) => {
                // Reject Windows drive-letter style prefixes (e.g. `C:foo`) even on Unix
                if s.to_str().is_some_and(|st| st.contains(':')) {
                    return Err("Invalid scratch name".to_string());
                }
                has_normal = true;
            }
            _ => return Err("Invalid scratch name".to_string()),
        }
    }
    if !has_normal {
        return Err("Invalid scratch name".to_string());
    }

    if for_write {
        fs::create_dir_all(dir).map_err(|e| format!("Failed to prepare scratch dir: {e}"))?;
        let root = hadron_forge::file::Root::new(dir);
        hadron_forge::file::resolve_jailed_path_for_write(&root, clean_name)
            .map_err(|e| format!("Invalid scratch name: {e}"))
    } else if !dir.is_dir() {
        Ok(dir.join(rel))
    } else {
        let root = hadron_forge::file::Root::new(dir);
        hadron_forge::file::resolve_jailed_path(&root, clean_name)
            .map_err(|e| format!("Invalid scratch name: {e}"))
    }
}

#[tool_router(router = scratch_router, vis = "pub(super)")]
impl ForgeMcpServer {
    #[tool(
        name = "hadron_forge_scratch_write",
        description = "Write an ephemeral note, plan draft, or trace to the shared cross-worktree scratch bus (.hadron/scratch/)"
    )]
    pub async fn scratch_write(
        &self,
        Parameters(args): Parameters<ScratchWriteArgs>,
    ) -> Json<ToolResponse> {
        let dir = scratch_dir_for_root(self.root.path());
        let name = args.name;
        let content = args.content;

        let res = tokio::task::spawn_blocking(move || {
            let file_path = resolve_scratch_path(&dir, &name, true)?;
            hadron_lattice::json_store::write_text_atomic(&file_path, &content)?;
            Ok::<PathBuf, String>(file_path)
        })
        .await;

        match res {
            Ok(Ok(p)) => Json(ToolResponse::success(Some(format!(
                "Saved to shared scratch bus: {}",
                p.display()
            )))),
            Ok(Err(e)) => Json(ToolResponse::error(format!("Failed to write scratch: {e}"))),
            Err(e) => Json(ToolResponse::error(format!("Scratch write task failed: {e}"))),
        }
    }

    #[tool(
        name = "hadron_forge_scratch_read",
        description = "Read an entry from the shared cross-worktree scratch bus (.hadron/scratch/)"
    )]
    pub async fn scratch_read(
        &self,
        Parameters(args): Parameters<ScratchReadArgs>,
    ) -> Json<ToolResponse> {
        let dir = scratch_dir_for_root(self.root.path());
        let clean_name = args.name.trim().to_string();

        let res = tokio::task::spawn_blocking(move || {
            let file_path = resolve_scratch_path(&dir, &clean_name, false)?;
            if !file_path.is_file() {
                return Ok::<Option<String>, String>(None);
            }
            read_scratch_bounded(&file_path, MAX_SCRATCH_FILE_BYTES)
        })
        .await;

        match res {
            Ok(Ok(Some(content))) => Json(ToolResponse::success(Some(content))),
            Ok(Ok(None)) => Json(ToolResponse::error(format!(
                "Scratch entry `{}` not found",
                args.name.trim()
            ))),
            Ok(Err(e)) => Json(ToolResponse::error(e)),
            Err(e) => Json(ToolResponse::error(format!("Scratch read task failed: {e}"))),
        }
    }

    #[tool(
        name = "hadron_forge_scratch_list",
        description = "List all active entries in the shared cross-worktree scratch bus"
    )]
    pub async fn scratch_list(
        &self,
        Parameters(_args): Parameters<ScratchListArgs>,
    ) -> Json<ToolResponse> {
        let dir = scratch_dir_for_root(self.root.path());

        let res = tokio::task::spawn_blocking(move || {
            if !dir.is_dir() {
                return Ok::<Vec<String>, std::io::Error>(Vec::new());
            }
            let mut entries = Vec::new();
            for entry in fs::read_dir(&dir)? {
                let entry = entry?;
                if let Some(name) = entry.file_name().to_str() {
                    entries.push(name.to_string());
                }
            }
            entries.sort();
            Ok(entries)
        })
        .await;

        match res {
            Ok(Ok(entries)) => {
                let json = serde_json::to_string_pretty(&entries).unwrap_or_else(|_| "[]".to_string());
                Json(ToolResponse::success(Some(json)))
            }
            Ok(Err(e)) => Json(ToolResponse::error(format!("Failed to list scratch: {e}"))),
            Err(e) => Json(ToolResponse::error(format!("Scratch list task failed: {e}"))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[tokio::test]
    async fn scratch_bus_tools_lifecycle() {
        let dir = tempdir().unwrap();
        let server = ForgeMcpServer::new(dir.path());

        // 1. Write
        let w_res = server
            .scratch_write(Parameters(ScratchWriteArgs {
                name: "notes.txt".into(),
                content: "shared notes between quarks".into(),
            }))
            .await;
        assert!(w_res.0.ok);

        // 2. Read
        let r_res = server
            .scratch_read(Parameters(ScratchReadArgs {
                name: "notes.txt".into(),
            }))
            .await;
        assert!(r_res.0.ok);
        assert_eq!(r_res.0.blocks.unwrap(), "shared notes between quarks");

        // 3. List
        let l_res = server
            .scratch_list(Parameters(ScratchListArgs {}))
            .await;
        assert!(l_res.0.ok);
        assert!(l_res.0.blocks.unwrap().contains("notes.txt"));
    }

    #[tokio::test]
    async fn scratch_bus_rejects_absolute_and_traversal_paths() {
        let parent = tempdir().unwrap();
        let repo = parent.path().join("repo");
        fs::create_dir_all(&repo).unwrap();
        let outside = parent.path().join("outside_secret.txt");
        fs::write(&outside, "secret-value").unwrap();

        let server = ForgeMcpServer::new(&repo);
        let abs_str = outside.to_string_lossy().into_owned();

        for bad_name in [
            abs_str.as_str(),
            "/etc/passwd",
            "../outside_secret.txt",
            "nested/../outside_secret.txt",
            "..",
            r"..\outside_secret.txt",
            "C:/Windows/win.ini",
            ".",
            "",
        ] {
            let w = server
                .scratch_write(Parameters(ScratchWriteArgs {
                    name: bad_name.into(),
                    content: "overwrite".into(),
                }))
                .await;
            assert!(!w.0.ok, "scratch_write must reject `{bad_name}`");

            let r = server
                .scratch_read(Parameters(ScratchReadArgs {
                    name: bad_name.into(),
                }))
                .await;
            assert!(!r.0.ok, "scratch_read must reject `{bad_name}`");
        }
        assert_eq!(fs::read_to_string(&outside).unwrap(), "secret-value");

        // Benign filenames containing `..` inside a normal segment (e.g. `v1..v2.md`) remain allowed.
        let ok_w = server
            .scratch_write(Parameters(ScratchWriteArgs {
                name: "v1..v2.md".into(),
                content: "range diff notes".into(),
            }))
            .await;
        assert!(ok_w.0.ok, "benign double-dot filename should be allowed");
        let ok_r = server
            .scratch_read(Parameters(ScratchReadArgs {
                name: "v1..v2.md".into(),
            }))
            .await;
        assert!(ok_r.0.ok);
        assert_eq!(ok_r.0.blocks.unwrap(), "range diff notes");
    }

    #[test]
    fn read_scratch_bounded_rejects_oversized_and_handles_missing() {
        let dir = tempdir().unwrap();
        let file = dir.path().join("entry.md");
        fs::write(&file, "0123456789").unwrap();

        assert_eq!(read_scratch_bounded(&file, 10).unwrap().as_deref(), Some("0123456789"));
        assert_eq!(read_scratch_bounded(&dir.path().join("missing.md"), 10).unwrap(), None);
        let err = read_scratch_bounded(&file, 9).unwrap_err();
        assert!(err.contains("exceeds 9 byte limit"), "unexpected error: {err}");
    }
}
