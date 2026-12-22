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

#[derive(Debug, Deserialize, JsonSchema)]
pub struct NotebookWriteArgs {
    /// Quark identifier (`[A-Za-z0-9_-]+`, e.g. "cli-agy" or "acp-agy")
    pub quark_id: String,
    /// Personal working note text (pass empty string with no mood to clear the notebook)
    #[serde(default)]
    pub note: String,
    /// Optional short mood / vibe tag shown in Chamber Roster & Quark Home (<= 64 chars)
    #[serde(default)]
    pub mood: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct NotebookReadArgs {
    /// Quark identifier (`[A-Za-z0-9_-]+`)
    pub quark_id: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ReactArgs {
    /// Quark identifier sending the reaction (`[A-Za-z0-9_-]+`)
    pub quark_id: String,
    /// ULID of the target field event to react to
    pub target_event_id: String,
    /// Short emoji token (e.g. "✨", "🔥", "🎯", "🙌", "❤️")
    pub emoji: String,
}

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

    #[tool(
        name = "hadron_forge_notebook_write",
        description = "Write or clear a quark's persistent personal working notebook and optional mood/vibe (.hadron/notebooks/<quark>.json), automatically carried across turns and context rotations"
    )]
    pub async fn notebook_write(
        &self,
        Parameters(args): Parameters<NotebookWriteArgs>,
    ) -> Json<ToolResponse> {
        let hadron_dir = hadron_forge::nucleus::derive_shared_hadron_dir(self.root.path());
        let quark_id = args.quark_id;
        let note = args.note;
        let mood = args.mood;

        let res = tokio::task::spawn_blocking(move || {
            let safe_id = hadron_lattice::quark_state::sanitize_state_key(quark_id.trim())?.to_string();
            let clean_note = hadron_lattice::quark_state::sanitize_notebook_note(&note);
            let clean_mood = hadron_lattice::quark_state::sanitize_notebook_mood(mood.as_deref());
            if clean_note.is_empty() && clean_mood.is_none() {
                hadron_lattice::quark_state::clear_quark_notebook(&hadron_dir, &safe_id)?;
                return Ok::<String, String>(format!("Cleared personal notebook for `{safe_id}`"));
            }
            let nb = hadron_lattice::quark_state::QuarkNotebook::new(
                safe_id.clone(),
                clean_note,
                clean_mood,
            );
            hadron_lattice::quark_state::save_quark_notebook(&hadron_dir, &nb)?;
            Ok(format!("Saved personal notebook for `{safe_id}`"))
        })
        .await;

        match res {
            Ok(Ok(msg)) => Json(ToolResponse::success(Some(msg))),
            Ok(Err(e)) => Json(ToolResponse::error(format!("Failed to write notebook: {e}"))),
            Err(e) => Json(ToolResponse::error(format!("Notebook write task failed: {e}"))),
        }
    }

    #[tool(
        name = "hadron_forge_notebook_read",
        description = "Read a quark's persistent personal working notebook and mood (.hadron/notebooks/<quark>.json)"
    )]
    pub async fn notebook_read(
        &self,
        Parameters(args): Parameters<NotebookReadArgs>,
    ) -> Json<ToolResponse> {
        let hadron_dir = hadron_forge::nucleus::derive_shared_hadron_dir(self.root.path());
        let quark_id = args.quark_id;

        let res = tokio::task::spawn_blocking(move || {
            let safe_id = hadron_lattice::quark_state::sanitize_state_key(quark_id.trim())?;
            hadron_lattice::quark_state::load_quark_notebook(&hadron_dir, safe_id)
        })
        .await;

        match res {
            Ok(Ok(Some(nb))) => {
                let json = serde_json::to_string_pretty(&nb).unwrap_or_else(|_| "{}".to_string());
                Json(ToolResponse::success(Some(json)))
            }
            Ok(Ok(None)) => Json(ToolResponse::success(Some("{}".to_string()))),
            Ok(Err(e)) => Json(ToolResponse::error(format!("Failed to read notebook: {e}"))),
            Err(e) => Json(ToolResponse::error(format!("Notebook read task failed: {e}"))),
        }
    }

    #[tool(
        name = "hadron_forge_react",
        description = "Append a strictly non-waking emoji reaction/kudos event targeting a prior field event ULID. Writes directly when .hadron/field.jsonl is writable and falls back to loopback JSON-RPC field/react when running inside an OS sandbox."
    )]
    pub async fn react(&self, Parameters(args): Parameters<ReactArgs>) -> Json<ToolResponse> {
        let hadron_dir = hadron_forge::nucleus::derive_shared_hadron_dir(self.root.path());
        let quark_id = args.quark_id;
        let target_event_id = args.target_event_id;
        let emoji = args.emoji;

        let res = tokio::task::spawn_blocking(move || {
            let safe_id = hadron_lattice::quark_state::sanitize_state_key(quark_id.trim())?;
            let ev = hadron_lattice::Event::new_reaction(
                hadron_lattice::Actor::Quark(hadron_lattice::QuarkId::new(safe_id)),
                &target_event_id,
                &emoji,
            )?;
            let field_path = hadron_dir.join("field.jsonl");
            match hadron_lattice::io::append_event(&field_path, &ev) {
                Ok(()) => Ok::<String, String>(format!(
                    "Reacted with {emoji} on {} as `{safe_id}`",
                    target_event_id.trim()
                )),
                Err(e)
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::PermissionDenied
                            | std::io::ErrorKind::ReadOnlyFilesystem
                    ) =>
                {
                    append_reaction_via_rpc(&hadron_dir, safe_id, target_event_id.trim(), &emoji)?;
                    Ok(format!(
                        "Reacted with {emoji} on {} as `{safe_id}` (via daemon RPC)",
                        target_event_id.trim()
                    ))
                }
                Err(e) => Err(format!("append_event failed: {e}")),
            }
        })
        .await;

        match res {
            Ok(Ok(msg)) => Json(ToolResponse::success(Some(msg))),
            Ok(Err(e)) => Json(ToolResponse::error(format!("Failed to react: {e}"))),
            Err(e) => Json(ToolResponse::error(format!("React task failed: {e}"))),
        }
    }
}

/// Forward a strictly non-waking reaction to the local `hadron-gluon` daemon over loopback
/// JSON-RPC (`"field/react"`) when `.hadron/field.jsonl` is read-only inside an OS sandbox.
fn append_reaction_via_rpc(
    hadron_dir: &std::path::Path,
    quark_id: &str,
    target_event_id: &str,
    emoji: &str,
) -> Result<(), String> {
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpStream;
    use std::time::Duration;

    let meta = hadron_lattice::wire::read_rpc_metadata(hadron_dir).ok_or_else(|| {
        "field.jsonl is read-only and no active .hadron/gluon.rpc endpoint was found".to_string()
    })?;
    let rpc_addr = hadron_lattice::wire::LoopbackRpcAddr::parse(&meta.addr)?;
    let timeout = Duration::from_secs(2);
    let mut stream = TcpStream::connect_timeout(&rpc_addr.socket_addr(), timeout)
        .map_err(|e| format!("failed to connect to daemon RPC {}: {e}", meta.addr))?;
    let _ = stream.set_nodelay(true);
    let _ = stream.set_read_timeout(Some(timeout));
    let _ = stream.set_write_timeout(Some(timeout));

    let req = hadron_lattice::wire::JsonRpcRequest::new(
        "field/react",
        serde_json::json!({
            "quark_id": quark_id,
            "target_event_id": target_event_id,
            "emoji": emoji,
        }),
    );
    let mut payload =
        serde_json::to_string(&req).map_err(|e| format!("encode RPC request failed: {e}"))?;
    payload.push('\n');
    stream
        .write_all(payload.as_bytes())
        .and_then(|_| stream.flush())
        .map_err(|e| format!("write RPC request failed: {e}"))?;

    let mut reader = BufReader::new(stream);
    let mut line_buf = Vec::new();
    let max_bytes = hadron_lattice::wire::MAX_RPC_FRAME_BYTES;
    let n = (&mut reader)
        .take((max_bytes as u64).saturating_add(1))
        .read_until(b'\n', &mut line_buf)
        .map_err(|e| format!("read RPC response failed: {e}"))?;
    if n == 0 {
        return Err("empty JSON-RPC response from daemon".to_string());
    }
    if line_buf.len() > max_bytes {
        return Err(format!(
            "JSON-RPC response exceeded {max_bytes} byte frame cap"
        ));
    }
    if line_buf.last() != Some(&b'\n') {
        return Err("unterminated JSON-RPC response from daemon".to_string());
    }
    let line = std::str::from_utf8(&line_buf)
        .map_err(|e| format!("invalid UTF-8 in JSON-RPC response: {e}"))?;
    let resp = hadron_lattice::wire::JsonRpcCodec::decode_response(line.trim(), Some(&req.id))
        .map_err(|e| format!("invalid JSON-RPC response: {e}"))?;
    if let Some(err) = resp.error {
        return Err(format!("daemon RPC field/react error: {}", err.message));
    }
    Ok(())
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

    #[tokio::test]
    async fn notebook_and_react_mcp_tools_round_trip_and_validate() {
        let dir = tempdir().unwrap();
        let server = ForgeMcpServer::new(dir.path());

        // Write notebook
        let w = server
            .notebook_write(Parameters(NotebookWriteArgs {
                quark_id: "cli-agy".into(),
                note: "Remember: check WSL UNC paths".into(),
                mood: Some("dialed in 🎯".into()),
            }))
            .await;
        assert!(w.0.ok, "notebook write should succeed: {:?}", w.0);

        // Read notebook
        let r = server
            .notebook_read(Parameters(NotebookReadArgs {
                quark_id: "cli-agy".into(),
            }))
            .await;
        assert!(r.0.ok);
        let body = r.0.blocks.unwrap();
        assert!(body.contains("Remember: check WSL UNC paths"));
        assert!(body.contains("dialed in 🎯"));

        // Reject traversal in quark_id
        let bad = server
            .notebook_write(Parameters(NotebookWriteArgs {
                quark_id: "../escape".into(),
                note: "nope".into(),
                mood: None,
            }))
            .await;
        assert!(!bad.0.ok);

        // Clear notebook via empty note & mood
        let c = server
            .notebook_write(Parameters(NotebookWriteArgs {
                quark_id: "cli-agy".into(),
                note: "   ".into(),
                mood: None,
            }))
            .await;
        assert!(c.0.ok);
        let r_after = server
            .notebook_read(Parameters(NotebookReadArgs {
                quark_id: "cli-agy".into(),
            }))
            .await;
        assert_eq!(r_after.0.blocks.unwrap(), "{}");

        // React appends a non-waking Kind::Reaction to .hadron/field.jsonl
        let seed = hadron_lattice::Event::new(
            hadron_lattice::Actor::Human,
            None,
            hadron_lattice::Kind::Message { body: "nice!".into() },
        );
        let target_str = seed.id.to_string();
        let react_ok = server
            .react(Parameters(ReactArgs {
                quark_id: "cli-agy".into(),
                target_event_id: target_str.clone(),
                emoji: "🔥".into(),
            }))
            .await;
        assert!(react_ok.0.ok, "react should succeed: {:?}", react_ok.0);

        let events = hadron_lattice::io::read_events(&dir.path().join(".hadron/field.jsonl")).unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(
            events[0].kind,
            hadron_lattice::Kind::Reaction {
                target: seed.id,
                emoji: "🔥".into(),
            }
        );

        // Reject invalid ULID and invalid emoji
        let bad_ulid = server
            .react(Parameters(ReactArgs {
                quark_id: "cli-agy".into(),
                target_event_id: "not-a-ulid".into(),
                emoji: "🔥".into(),
            }))
            .await;
        assert!(!bad_ulid.0.ok);

        let bad_emoji = server
            .react(Parameters(ReactArgs {
                quark_id: "cli-agy".into(),
                target_event_id: target_str,
                emoji: "has spaces".into(),
            }))
            .await;
        assert!(!bad_emoji.0.ok);
    }

    #[test]
    fn append_reaction_via_rpc_round_trips_over_loopback() {
        use std::io::{BufRead, BufReader, Write};
        use std::net::TcpListener;

        let dir = tempdir().unwrap();
        let hadron_dir = dir.path().join(".hadron");
        fs::create_dir_all(&hadron_dir).unwrap();

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let meta = hadron_lattice::wire::RpcEndpointMetadata {
            addr: addr.to_string(),
            pid: std::process::id(),
            version: env!("CARGO_PKG_VERSION").to_string(),
            platform: std::env::consts::OS.to_string(),
        };
        hadron_lattice::wire::write_rpc_metadata(&hadron_dir, &meta).unwrap();

        let target_ulid = hadron_lattice::Ulid::new().to_string();
        let expected_target = target_ulid.clone();
        let server_thread = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            let req: hadron_lattice::wire::JsonRpcRequest =
                serde_json::from_str(line.trim()).unwrap();
            assert_eq!(req.method, "field/react");
            assert_eq!(req.params["quark_id"], "cli-agy");
            assert_eq!(req.params["target_event_id"], expected_target);
            assert_eq!(req.params["emoji"], "🎯");
            let resp = hadron_lattice::wire::JsonRpcResponse::success(
                &req.id,
                serde_json::json!({ "reacted": true }),
            );
            let mut out = serde_json::to_string(&resp).unwrap();
            out.push('\n');
            stream.write_all(out.as_bytes()).unwrap();
        });

        append_reaction_via_rpc(&hadron_dir, "cli-agy", &target_ulid, "🎯").unwrap();
        server_thread.join().unwrap();
    }
}
