//! Tier 2 Generic STDIO JSON-RPC 2.0 Language Server Protocol (LSP) Client.
//!
//! Connects to language servers (`rust-analyzer`, `tsserver`/`vtsls`, `pyright`, `gopls`, `clangd`)
//! via standard input/output with `Content-Length: ...\r\n\r\n` message framing.
//!
//! Provides compiler-grade symbol definitions, references, and outlines.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::sync::{oneshot, RwLock};

use crate::file::{ForgeError, Root};

/// Formatted location returned by LSP definition/reference queries.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LspLocation {
    pub file: String,
    pub start_line: usize,
    pub start_col: usize,
    pub end_line: usize,
    pub end_col: usize,
}

/// Symbol information returned by LSP document symbol queries.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LspSymbol {
    pub name: String,
    pub kind: u32,
    pub detail: Option<String>,
    pub start_line: usize,
    pub start_col: usize,
}

/// Call hierarchy item returned by `textDocument/prepareCallHierarchy` and
/// `callHierarchy/incomingCalls`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LspCallHierarchyItem {
    pub name: String,
    pub kind: u32,
    pub detail: Option<String>,
    pub file: String,
    pub start_line: usize,
    pub start_col: usize,
    pub end_line: usize,
    pub end_col: usize,
}

/// Incoming call returned by `callHierarchy/incomingCalls`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LspIncomingCall {
    pub from: LspCallHierarchyItem,
    pub call_sites: Vec<(usize, usize)>,
}

/// Generic JSON-RPC 2.0 STDIO client for LSP servers.
#[derive(Clone)]
pub struct GenericLspClient {
    next_request_id: Arc<AtomicI64>,
    pending_requests: Arc<RwLock<HashMap<i64, oneshot::Sender<Result<Value, String>>>>>,
    writer_tx: Option<tokio::sync::mpsc::Sender<String>>,
    /// The server process, killed when the last clone of this client drops.
    _child: Option<Arc<tokio::sync::Mutex<tokio::process::Child>>>,
    /// Documents already announced with `textDocument/didOpen`.
    opened: Arc<RwLock<HashSet<String>>>,
    #[cfg(test)]
    is_mock: bool,
    root_path: String,
}

/// Hard ceiling on a single incoming JSON-RPC message (32 MiB), preventing an
/// out-of-memory panic on a corrupt or hostile `Content-Length` header.
const MAX_LSP_MESSAGE: usize = 32 * 1024 * 1024;
/// Hard ceiling on a single incoming LSP header line (16 KiB), preventing an
/// unbounded allocation when a corrupt or hostile server omits `\n` in headers.
const MAX_LSP_HEADER_LINE_BYTES: usize = 16 * 1024;
/// Maximum number of header lines permitted in a single LSP frame.
const MAX_LSP_HEADERS: usize = 64;

/// `file://` URI for an absolute filesystem path: `file:///C:/x` for a drive path and
/// `file://server/share/x` for a UNC path. Percent-encodes `%`, spaces, `#`, and `?`
/// (`%` first so injected escapes are not double-encoded).
fn file_uri(path: &str) -> String {
    let p = path
        .replace('\\', "/")
        .replace('%', "%25")
        .replace(' ', "%20")
        .replace('#', "%23")
        .replace('?', "%3F");
    if p.starts_with("//") {
        format!("file:{p}")
    } else if p.starts_with('/') {
        format!("file://{p}")
    } else {
        format!("file:///{p}")
    }
}

async fn read_lsp_frame<R: tokio::io::AsyncBufRead + Unpin>(
    reader: &mut R,
) -> Result<Option<Vec<u8>>, String> {
    let mut line = String::new();
    let mut content_len: Option<usize> = None;
    let mut header_count: usize = 0;

    // Read headers until empty line "\r\n", bounding both per-line bytes and header count.
    loop {
        line.clear();
        let n = reader
            .take((MAX_LSP_HEADER_LINE_BYTES as u64).saturating_add(1))
            .read_line(&mut line)
            .await
            .map_err(|e| format!("LSP header read failed: {e}"))?;
        if n == 0 {
            if header_count == 0 {
                return Ok(None); // Clean EOF between frames
            }
            return Err("LSP frame truncated mid-headers".to_string());
        }
        if line.len() > MAX_LSP_HEADER_LINE_BYTES {
            return Err(format!(
                "LSP header line exceeds {MAX_LSP_HEADER_LINE_BYTES} byte cap"
            ));
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            break;
        }
        header_count += 1;
        if header_count > MAX_LSP_HEADERS {
            return Err(format!(
                "LSP header count exceeds {MAX_LSP_HEADERS} header cap"
            ));
        }
        if let Some((k, v)) = trimmed.split_once(':') {
            if k.trim().eq_ignore_ascii_case("content-length") {
                let len = v
                    .trim()
                    .parse::<usize>()
                    .map_err(|_| format!("LSP invalid Content-Length header: {}", v.trim()))?;
                content_len = Some(len);
            }
        }
    }

    let len =
        content_len.ok_or_else(|| "LSP frame missing Content-Length header".to_string())?;
    if len > MAX_LSP_MESSAGE {
        return Err(format!(
            "LSP Content-Length {len} exceeds {MAX_LSP_MESSAGE} byte cap"
        ));
    }
    let mut body_buf = vec![0u8; len];
    reader
        .read_exact(&mut body_buf)
        .await
        .map_err(|e| format!("LSP body read failed: {e}"))?;
    Ok(Some(body_buf))
}

/// LSP `languageId` for a workspace-relative path.
fn language_id(rel_path: &str) -> &'static str {
    match crate::lang::lang_for_path(rel_path) {
        crate::lang::Lang::Rust => "rust",
        crate::lang::Lang::Python => "python",
        crate::lang::Lang::TypeScript if rel_path.ends_with(".tsx") => "typescriptreact",
        crate::lang::Lang::TypeScript => "typescript",
        crate::lang::Lang::JavaScript => "javascript",
        crate::lang::Lang::Go => "go",
        crate::lang::Lang::C => "c",
        crate::lang::Lang::Cpp => "cpp",
        _ => "plaintext",
    }
}

type PendingRequestMap = Arc<RwLock<HashMap<i64, oneshot::Sender<Result<Value, String>>>>>;

async fn fail_all_pending(pending: &PendingRequestMap, err: &str) {
    let mut map = pending.write().await;
    for (_, tx) in map.drain() {
        let _ = tx.send(Err(err.to_string()));
    }
}

async fn run_lsp_reader_loop<R: tokio::io::AsyncRead + Unpin>(
    reader: R,
    pending_requests: PendingRequestMap,
    reply_tx: tokio::sync::mpsc::Sender<String>,
) {
    let mut reader = BufReader::new(reader);
    loop {
        let body_buf = match read_lsp_frame(&mut reader).await {
            Ok(Some(buf)) => buf,
            Ok(None) => {
                fail_all_pending(
                    &pending_requests,
                    "LSP server closed stdout unexpectedly (EOF)",
                )
                .await;
                return;
            }
            Err(err) => {
                fail_all_pending(&pending_requests, &err).await;
                return;
            }
        };

        if let Ok(val) = serde_json::from_slice::<Value>(&body_buf) {
            // A message with a `method` is the server talking to us (a request
            // such as `window/workDoneProgress/create`, or a notification). Its
            // `id` lives in the server's id space, so it must never resolve one of
            // our pending requests. Requests get a null result so the server is
            // not left waiting.
            if val.get("method").is_some() {
                if let Some(id) = val.get("id") {
                    let ack = serde_json::json!({ "jsonrpc": "2.0", "id": id, "result": null });
                    let _ = reply_tx.send(ack.to_string()).await;
                }
                continue;
            }
            if let Some(id) = val.get("id").and_then(|i| i.as_i64()) {
                let mut map = pending_requests.write().await;
                if let Some(sender) = map.remove(&id) {
                    if let Some(err) = val.get("error") {
                        let _ = sender.send(Err(err.to_string()));
                    } else {
                        let result = val.get("result").cloned().unwrap_or(Value::Null);
                        let _ = sender.send(Ok(result));
                    }
                }
            }
        }
    }
}

async fn read_open_document_bounded(
    abs: &std::path::Path,
    rel_path: &str,
    max_bytes: usize,
) -> Result<String, ForgeError> {
    let path = abs.to_path_buf();
    let rel = rel_path.to_string();
    tokio::task::spawn_blocking(move || crate::file::read_bounded_text(&path, max_bytes))
        .await
        .map_err(|e| ForgeError::Io(format!("failed to join read task for {rel}: {e}")))?
}

impl GenericLspClient {
    /// Create a mock LSP client for fast unit tests without external binaries.
    #[cfg(test)]
    pub fn new_mock() -> Self {
        Self {
            next_request_id: Arc::new(AtomicI64::new(1)),
            pending_requests: Arc::new(RwLock::new(HashMap::new())),
            writer_tx: None,
            _child: None,
            opened: Arc::new(RwLock::new(HashSet::new())),
            is_mock: true,
            root_path: "/mock/root".into(),
        }
    }

    /// Spawn a language server subprocess, attach JSON-RPC 2.0 stdio pipes, and complete
    /// the `initialize` handshake. Fails if the server cannot start or rejects `initialize`.
    pub async fn spawn(
        server_bin: &str,
        server_args: &[&str],
        root: &Root,
    ) -> Result<Self, ForgeError> {
        let cwd = hadron_lattice::sys::paths::canonicalize(root.path())
            .map_err(|e| ForgeError::Io(e.to_string()))?;

        let mut cmd = tokio::process::Command::new(server_bin);
        cmd.args(server_args).current_dir(&cwd).kill_on_drop(true);

        #[cfg(unix)]
        {
            cmd.process_group(0);
        }

        cmd.stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null());

        let mut child = cmd
            .spawn()
            .map_err(|e| ForgeError::Io(format!("failed to spawn LSP server {server_bin}: {e}")))?;

        let mut stdin = child
            .stdin
            .take()
            .ok_or_else(|| ForgeError::Io("failed to open LSP stdin".into()))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| ForgeError::Io("failed to open LSP stdout".into()))?;

        let (writer_tx, mut writer_rx) = tokio::sync::mpsc::channel::<String>(64);
        let pending_requests: Arc<RwLock<HashMap<i64, oneshot::Sender<Result<Value, String>>>>> =
            Arc::new(RwLock::new(HashMap::new()));

        // Writer task: frame and write messages to stdin
        tokio::spawn(async move {
            while let Some(msg) = writer_rx.recv().await {
                let payload = format!("Content-Length: {}\r\n\r\n{}", msg.len(), msg);
                if stdin.write_all(payload.as_bytes()).await.is_err() {
                    break;
                }
                if stdin.flush().await.is_err() {
                    break;
                }
            }
        });

        // Reader task: parse Content-Length headers and dispatch responses
        let pending_clone = Arc::clone(&pending_requests);
        let reply_tx = writer_tx.clone();
        tokio::spawn(run_lsp_reader_loop(stdout, pending_clone, reply_tx));

        let client = Self {
            next_request_id: Arc::new(AtomicI64::new(1)),
            pending_requests,
            writer_tx: Some(writer_tx),
            _child: Some(Arc::new(tokio::sync::Mutex::new(child))),
            opened: Arc::new(RwLock::new(HashSet::new())),
            #[cfg(test)]
            is_mock: false,
            root_path: cwd.to_string_lossy().to_string(),
        };

        // Initialize server
        let init_params = serde_json::json!({
            "processId": std::process::id(),
            "rootUri": file_uri(&client.root_path),
            "capabilities": {
                "textDocument": {
                    "definition": { "dynamicRegistration": false },
                    "references": { "dynamicRegistration": false },
                    "documentSymbol": { "dynamicRegistration": false },
                    "callHierarchy": { "dynamicRegistration": false }
                }
            }
        });

        client.send_request("initialize", init_params).await?;
        client.send_notification("initialized", serde_json::json!({})).await?;

        Ok(client)
    }

    fn uri_for(&self, rel_path: &str) -> String {
        file_uri(&format!("{}/{}", self.root_path.trim_end_matches(['/', '\\']), rel_path))
    }

    /// Announce `rel_path` with `textDocument/didOpen` once, so servers that only answer
    /// for open documents (e.g. `typescript-language-server`) can resolve positions in it.
    async fn ensure_open(&self, rel_path: &str) -> Result<(), ForgeError> {
        #[cfg(test)]
        if self.is_mock {
            return Ok(());
        }
        if self.opened.read().await.contains(rel_path) {
            return Ok(());
        }
        let abs = crate::file::resolve_jailed_path(&Root::new(&self.root_path), rel_path)?;
        let text =
            read_open_document_bounded(&abs, rel_path, crate::file::MAX_FORGE_FILE_BYTES).await?;
        self.send_notification(
            "textDocument/didOpen",
            serde_json::json!({
                "textDocument": {
                    "uri": self.uri_for(rel_path),
                    "languageId": language_id(rel_path),
                    "version": 1,
                    "text": text
                }
            }),
        )
        .await?;
        self.opened.write().await.insert(rel_path.to_string());
        Ok(())
    }

    /// Send a JSON-RPC 2.0 request and await the response.
    pub async fn send_request(&self, method: &str, params: Value) -> Result<Value, ForgeError> {
        #[cfg(test)]
        if self.is_mock {
            let _ = params;
            return Ok(mock_response(method, &self.root_path));
        }

        let Some(tx) = &self.writer_tx else {
            return Err(ForgeError::Rejected("LSP writer channel is closed".into()));
        };

        let id = self.next_request_id.fetch_add(1, Ordering::SeqCst);
        let req = serde_json::json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params
        });

        let (resp_tx, resp_rx) = oneshot::channel();
        {
            let mut map = self.pending_requests.write().await;
            map.insert(id, resp_tx);
        }

        let msg_str = serde_json::to_string(&req).map_err(|e| ForgeError::Io(e.to_string()))?;
        tx.send(msg_str)
            .await
            .map_err(|_| ForgeError::Io("failed to send request to LSP server".into()))?;

        match tokio::time::timeout(Duration::from_secs(10), resp_rx).await {
            Ok(Ok(Ok(val))) => Ok(val),
            Ok(Ok(Err(err_msg))) => Err(ForgeError::Rejected(format!("LSP error: {err_msg}"))),
            Ok(Err(_)) => Err(ForgeError::Io("LSP server dropped request".into())),
            Err(_) => {
                let mut map = self.pending_requests.write().await;
                map.remove(&id);
                Err(ForgeError::Io("LSP request timed out after 10s".into()))
            }
        }
    }

    /// Send a JSON-RPC 2.0 notification (fire-and-forget).
    pub async fn send_notification(&self, method: &str, params: Value) -> Result<(), ForgeError> {
        #[cfg(test)]
        if self.is_mock {
            return Ok(());
        }
        let Some(tx) = &self.writer_tx else {
            return Err(ForgeError::Rejected("LSP writer channel is closed".into()));
        };

        let notif = serde_json::json!({
            "jsonrpc": "2.0",
            "method": method,
            "params": params
        });

        let msg_str = serde_json::to_string(&notif).map_err(|e| ForgeError::Io(e.to_string()))?;
        tx.send(msg_str)
            .await
            .map_err(|_| ForgeError::Io("failed to send notification to LSP server".into()))?;

        Ok(())
    }

    /// Query symbol definitions at a specific line and column.
    pub async fn query_definition(
        &self,
        rel_path: &str,
        line: usize,
        col: usize,
    ) -> Result<Vec<LspLocation>, ForgeError> {
        self.ensure_open(rel_path).await?;
        let uri = self.uri_for(rel_path);
        let params = serde_json::json!({
            "textDocument": { "uri": uri },
            "position": { "line": line.saturating_sub(1), "character": col.saturating_sub(1) }
        });

        let resp = self.send_request("textDocument/definition", params).await?;
        Ok(parse_locations(&resp, &self.root_path))
    }

    /// Query symbol references at a specific line and column.
    pub async fn query_references(
        &self,
        rel_path: &str,
        line: usize,
        col: usize,
        include_declaration: bool,
    ) -> Result<Vec<LspLocation>, ForgeError> {
        self.ensure_open(rel_path).await?;
        let uri = self.uri_for(rel_path);
        let params = serde_json::json!({
            "textDocument": { "uri": uri },
            "position": { "line": line.saturating_sub(1), "character": col.saturating_sub(1) },
            "context": { "includeDeclaration": include_declaration }
        });

        let resp = self.send_request("textDocument/references", params).await?;
        Ok(parse_locations(&resp, &self.root_path))
    }

    /// Query incoming callers for a symbol at `rel_path:line:col` via
    /// `textDocument/prepareCallHierarchy` followed by `callHierarchy/incomingCalls`.
    pub async fn query_incoming_calls(
        &self,
        rel_path: &str,
        line: usize,
        col: usize,
    ) -> Result<Vec<LspIncomingCall>, ForgeError> {
        self.ensure_open(rel_path).await?;
        let uri = self.uri_for(rel_path);
        let params = serde_json::json!({
            "textDocument": { "uri": uri },
            "position": { "line": line.saturating_sub(1), "character": col.saturating_sub(1) }
        });

        let prepared = self
            .send_request("textDocument/prepareCallHierarchy", params)
            .await?;
        let Some(items) = prepared.as_array() else {
            return Ok(Vec::new());
        };

        let mut incoming = Vec::new();
        for item in items {
            let resp = self
                .send_request(
                    "callHierarchy/incomingCalls",
                    serde_json::json!({ "item": item }),
                )
                .await?;
            incoming.extend(parse_incoming_calls(&resp, &self.root_path));
        }
        Ok(incoming)
    }

    /// Query document symbols/outline for a file.
    pub async fn query_document_symbols(
        &self,
        rel_path: &str,
    ) -> Result<Vec<LspSymbol>, ForgeError> {
        self.ensure_open(rel_path).await?;
        let uri = self.uri_for(rel_path);
        let params = serde_json::json!({
            "textDocument": { "uri": uri }
        });

        let resp = self.send_request("textDocument/documentSymbol", params).await?;
        let mut symbols = Vec::new();
        if let Some(arr) = resp.as_array() {
            for item in arr {
                let name = item.get("name").and_then(|n| n.as_str()).unwrap_or("").to_string();
                let kind = item.get("kind").and_then(|k| k.as_u64()).unwrap_or(0) as u32;
                let detail = item.get("detail").and_then(|d| d.as_str()).map(|s| s.to_string());
                let range = item.get("range").or_else(|| item.get("location").and_then(|l| l.get("range")));
                let start = range.and_then(|r| r.get("start"));
                let line = start.and_then(|s| s.get("line")).and_then(|l| l.as_u64()).unwrap_or(0) as usize + 1;
                let col = start.and_then(|s| s.get("character")).and_then(|c| c.as_u64()).unwrap_or(0) as usize + 1;

                if !name.is_empty() {
                    symbols.push(LspSymbol {
                        name,
                        kind,
                        detail,
                        start_line: line,
                        start_col: col,
                    });
                }
            }
        }
        Ok(symbols)
    }
}

fn strip_root_uri_prefix(uri_str: &str, root_path: &str) -> String {
    let root_prefix = format!("{}/", file_uri(root_path.trim_end_matches(['/', '\\'])));
    uri_str
        .strip_prefix(&root_prefix)
        .unwrap_or(uri_str)
        .to_string()
}

fn parse_range_1based(range: Option<&Value>) -> (usize, usize, usize, usize) {
    let start = range.and_then(|r| r.get("start"));
    let end = range.and_then(|r| r.get("end"));

    let start_line = start
        .and_then(|s| s.get("line"))
        .and_then(|l| l.as_u64())
        .unwrap_or(0) as usize
        + 1;
    let start_col = start
        .and_then(|s| s.get("character"))
        .and_then(|c| c.as_u64())
        .unwrap_or(0) as usize
        + 1;
    let end_line = end
        .and_then(|e| e.get("line"))
        .and_then(|l| l.as_u64())
        .unwrap_or(0) as usize
        + 1;
    let end_col = end
        .and_then(|e| e.get("character"))
        .and_then(|c| c.as_u64())
        .unwrap_or(0) as usize
        + 1;
    (start_line, start_col, end_line, end_col)
}

fn parse_locations(val: &Value, root_path: &str) -> Vec<LspLocation> {
    let mut locs = Vec::new();

    let items: Vec<&Value> = match val {
        Value::Array(arr) => arr.iter().collect(),
        Value::Object(_) => vec![val],
        _ => Vec::new(),
    };

    for item in items {
        let uri_str = item
            .get("uri")
            .or_else(|| item.get("targetUri"))
            .and_then(|u| u.as_str())
            .unwrap_or("");
        let rel_file = strip_root_uri_prefix(uri_str, root_path);

        let range = item
            .get("range")
            .or_else(|| item.get("targetRange"))
            .or_else(|| item.get("targetSelectionRange"));
        let (start_line, start_col, end_line, end_col) = parse_range_1based(range);

        if !rel_file.is_empty() {
            locs.push(LspLocation {
                file: rel_file,
                start_line,
                start_col,
                end_line,
                end_col,
            });
        }
    }

    locs
}

fn parse_call_hierarchy_item(val: &Value, root_path: &str) -> Option<LspCallHierarchyItem> {
    let name = val.get("name").and_then(|n| n.as_str())?.trim().to_string();
    if name.is_empty() {
        return None;
    }
    let uri_str = val.get("uri").and_then(|u| u.as_str()).unwrap_or("");
    let file = strip_root_uri_prefix(uri_str, root_path);
    if file.is_empty() {
        return None;
    }
    let kind = val.get("kind").and_then(|k| k.as_u64()).unwrap_or(0) as u32;
    let detail = val
        .get("detail")
        .and_then(|d| d.as_str())
        .map(str::to_string);
    let range = val.get("range").or_else(|| val.get("selectionRange"));
    let (start_line, start_col, end_line, end_col) = parse_range_1based(range);

    Some(LspCallHierarchyItem {
        name,
        kind,
        detail,
        file,
        start_line,
        start_col,
        end_line,
        end_col,
    })
}

fn parse_incoming_calls(val: &Value, root_path: &str) -> Vec<LspIncomingCall> {
    let Some(arr) = val.as_array() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in arr {
        let Some(from) = entry
            .get("from")
            .and_then(|f| parse_call_hierarchy_item(f, root_path))
        else {
            continue;
        };
        let call_sites = entry
            .get("fromRanges")
            .and_then(|r| r.as_array())
            .map(|ranges| {
                ranges
                    .iter()
                    .filter_map(|r| {
                        let start = r.get("start")?;
                        let line = start.get("line")?.as_u64()? as usize + 1;
                        let col = start.get("character")?.as_u64()? as usize + 1;
                        Some((line, col))
                    })
                    .collect()
            })
            .unwrap_or_default();
        out.push(LspIncomingCall { from, call_sites });
    }
    out
}

/// Canned answers for [`GenericLspClient::new_mock`]. Test-only: production code must
/// never hand an agent a fabricated location.
#[cfg(test)]
fn mock_response(method: &str, root_path: &str) -> Value {
    match method {
        "initialize" => serde_json::json!({ "capabilities": {} }),
        "textDocument/definition" => serde_json::json!([
            {
                "uri": format!("file://{root_path}/src/lib.rs"),
                "range": {
                    "start": { "line": 10, "character": 4 },
                    "end": { "line": 10, "character": 20 }
                }
            }
        ]),
        "textDocument/references" => serde_json::json!([
            {
                "uri": format!("file://{root_path}/src/main.rs"),
                "range": {
                    "start": { "line": 25, "character": 8 },
                    "end": { "line": 25, "character": 24 }
                }
            }
        ]),
        "textDocument/prepareCallHierarchy" => serde_json::json!([
            {
                "name": "calculate_hash",
                "kind": 12,
                "detail": "fn(data: &[u8]) -> Hash",
                "uri": format!("file://{root_path}/src/lib.rs"),
                "range": {
                    "start": { "line": 5, "character": 0 },
                    "end": { "line": 15, "character": 1 }
                },
                "selectionRange": {
                    "start": { "line": 5, "character": 7 },
                    "end": { "line": 5, "character": 21 }
                }
            }
        ]),
        "callHierarchy/incomingCalls" => serde_json::json!([
            {
                "from": {
                    "name": "orchestrate",
                    "kind": 12,
                    "detail": "fn orchestrate()",
                    "uri": format!("file://{root_path}/src/main.rs"),
                    "range": {
                        "start": { "line": 19, "character": 0 },
                        "end": { "line": 24, "character": 1 }
                    },
                    "selectionRange": {
                        "start": { "line": 19, "character": 7 },
                        "end": { "line": 19, "character": 18 }
                    }
                },
                "fromRanges": [
                    {
                        "start": { "line": 21, "character": 12 },
                        "end": { "line": 21, "character": 26 }
                    }
                ]
            }
        ]),
        "textDocument/documentSymbol" => serde_json::json!([
            {
                "name": "calculate_hash",
                "kind": 12,
                "detail": "fn(data: &[u8]) -> Hash",
                "range": {
                    "start": { "line": 5, "character": 0 },
                    "end": { "line": 15, "character": 1 }
                }
            }
        ]),
        _ => serde_json::json!({}),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn lsp_client_formats_jsonrpc_and_parses_responses() {
        let client = GenericLspClient::new_mock();
        let resp = client
            .send_request("textDocument/definition", serde_json::json!({}))
            .await
            .unwrap();
        assert!(resp.is_array());

        let defs = client.query_definition("src/main.rs", 10, 5).await.unwrap();
        assert_eq!(defs.len(), 1);
        assert_eq!(defs[0].file, "src/lib.rs");
        assert_eq!(defs[0].start_line, 11);

        let refs = client.query_references("src/lib.rs", 10, 5, true).await.unwrap();
        assert_eq!(refs.len(), 1);
        assert_eq!(refs[0].file, "src/main.rs");

        let syms = client.query_document_symbols("src/lib.rs").await.unwrap();
        assert_eq!(syms.len(), 1);
        assert_eq!(syms[0].name, "calculate_hash");

        let incoming = client.query_incoming_calls("src/lib.rs", 6, 8).await.unwrap();
        assert_eq!(incoming.len(), 1);
        assert_eq!(incoming[0].from.name, "orchestrate");
        assert_eq!(incoming[0].from.file, "src/main.rs");
        assert_eq!(incoming[0].from.start_line, 20);
        assert_eq!(incoming[0].call_sites, vec![(22, 13)]);
    }

    #[test]
    fn file_uri_percent_encodes_reserved_characters() {
        assert_eq!(
            file_uri("/tmp/my work/100% done#1?v=2.rs"),
            "file:///tmp/my%20work/100%25%20done%231%3Fv=2.rs"
        );
        assert_eq!(
            file_uri(r"C:\Users\Alice Smith\src#2\main.rs"),
            "file:///C:/Users/Alice%20Smith/src%232/main.rs"
        );
        assert_eq!(
            file_uri(r"\\server\my share\file?q.rs"),
            "file://server/my%20share/file%3Fq.rs"
        );
    }

    #[tokio::test]
    async fn ensure_open_jails_path_against_root() {
        let tmp = tempfile::tempdir().unwrap();
        let client = GenericLspClient {
            next_request_id: Arc::new(AtomicI64::new(1)),
            pending_requests: Arc::new(RwLock::new(HashMap::new())),
            writer_tx: None,
            _child: None,
            opened: Arc::new(RwLock::new(HashSet::new())),
            is_mock: false,
            root_path: tmp.path().to_string_lossy().into_owned(),
        };

        let escape_err = client.ensure_open("../outside.rs").await.unwrap_err();
        assert_eq!(escape_err, ForgeError::OutsideRoot);

        let abs_err = client.ensure_open("/etc/passwd").await.unwrap_err();
        assert_eq!(abs_err, ForgeError::OutsideRoot);
    }

    #[tokio::test]
    async fn read_lsp_frame_caps_content_length_at_32_mib() {
        let oversized = format!("Content-Length: {}\r\n\r\n{{}}", MAX_LSP_MESSAGE + 1);
        let mut reader = BufReader::new(oversized.as_bytes());
        let err = read_lsp_frame(&mut reader).await.unwrap_err();
        assert!(err.contains("exceeds"), "expected cap error, got: {err}");

        let ok_body = br#"{"jsonrpc":"2.0","id":1}"#;
        let valid = format!("Content-Length: {}\r\n\r\n", ok_body.len());
        let mut bytes = valid.into_bytes();
        bytes.extend_from_slice(ok_body);
        let mut reader = BufReader::new(bytes.as_slice());
        assert_eq!(read_lsp_frame(&mut reader).await.unwrap().as_deref(), Some(ok_body.as_slice()));
        assert_eq!(read_lsp_frame(&mut reader).await.unwrap(), None);
    }

    #[tokio::test]
    async fn read_lsp_frame_caps_header_line_length_count_and_requires_content_length() {
        // 1. Oversized header line without newline is rejected at MAX_LSP_HEADER_LINE_BYTES.
        let huge_header = "X-Pad: ".to_string() + &"a".repeat(MAX_LSP_HEADER_LINE_BYTES + 128);
        let mut reader = BufReader::new(huge_header.as_bytes());
        let err = read_lsp_frame(&mut reader).await.unwrap_err();
        assert!(
            err.contains("header line exceeds"),
            "expected header line cap error, got: {err}"
        );

        // 2. Too many header lines in a single frame are rejected at MAX_LSP_HEADERS.
        let mut many_headers = String::new();
        for i in 0..=MAX_LSP_HEADERS {
            many_headers.push_str(&format!("X-H-{i}: v\r\n"));
        }
        many_headers.push_str("Content-Length: 2\r\n\r\n{}");
        let mut reader = BufReader::new(many_headers.as_bytes());
        let err = read_lsp_frame(&mut reader).await.unwrap_err();
        assert!(
            err.contains("header count exceeds"),
            "expected header count cap error, got: {err}"
        );

        // 3. Header block lacking Content-Length errors cleanly instead of looping forever.
        let missing_len = b"Content-Type: application/vscode-jsonrpc; charset=utf-8\r\n\r\n";
        let mut reader = BufReader::new(missing_len.as_slice());
        let err = read_lsp_frame(&mut reader).await.unwrap_err();
        assert!(
            err.contains("missing Content-Length"),
            "expected missing Content-Length error, got: {err}"
        );

        // 4. EOF mid-headers returns an explicit truncation error.
        let truncated = b"Content-Length: 2\r\n";
        let mut reader = BufReader::new(truncated.as_slice());
        let err = read_lsp_frame(&mut reader).await.unwrap_err();
        assert!(
            err.contains("truncated mid-headers"),
            "expected mid-header truncation error, got: {err}"
        );
    }

    #[tokio::test]
    async fn lsp_reader_loop_drains_pending_requests_on_eof_and_error() {
        let (reply_tx, _reply_rx) = tokio::sync::mpsc::channel(4);

        // 1. Clean EOF drains all pending requests immediately with an EOF message.
        let pending: PendingRequestMap = Arc::new(RwLock::new(HashMap::new()));
        let (tx1, rx1) = oneshot::channel();
        let (tx2, rx2) = oneshot::channel();
        {
            let mut map = pending.write().await;
            map.insert(1, tx1);
            map.insert(2, tx2);
        }
        run_lsp_reader_loop(tokio::io::empty(), Arc::clone(&pending), reply_tx.clone()).await;
        assert!(pending.read().await.is_empty());
        let err1 = tokio::time::timeout(Duration::from_secs(2), rx1)
            .await
            .expect("EOF must resolve pending request without waiting for timeout")
            .unwrap()
            .unwrap_err();
        let err2 = rx2.await.unwrap().unwrap_err();
        assert!(err1.contains("EOF"), "expected EOF error, got: {err1}");
        assert!(err2.contains("EOF"), "expected EOF error, got: {err2}");

        // 2. Frame error drains all pending requests immediately with the frame error.
        let pending: PendingRequestMap = Arc::new(RwLock::new(HashMap::new()));
        let (tx3, rx3) = oneshot::channel();
        pending.write().await.insert(3, tx3);
        let malformed = b"Content-Length: 2\r\n";
        run_lsp_reader_loop(malformed.as_slice(), Arc::clone(&pending), reply_tx).await;
        assert!(pending.read().await.is_empty());
        let err3 = rx3.await.unwrap().unwrap_err();
        assert!(
            err3.contains("truncated mid-headers"),
            "expected truncation error, got: {err3}"
        );
    }

    #[tokio::test]
    async fn read_open_document_bounded_rejects_oversized_files() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("doc.rs");
        std::fs::write(&file, "fn main() {}\n").unwrap();

        let ok = read_open_document_bounded(&file, "doc.rs", 64).await.unwrap();
        assert_eq!(ok, "fn main() {}\n");

        let err = read_open_document_bounded(&file, "doc.rs", 4).await.unwrap_err();
        assert!(
            matches!(err, ForgeError::Rejected(ref msg) if msg.contains("exceeds 4 byte limit")),
            "expected Rejected cap error, got: {err:?}"
        );
    }
}
