//! Pure and async logic for the `vcr` (HTTP/RPC record-replay) tool family.
//! Transparent cassette recording and deterministic offline replay proxy jailed under `.hadron/cassettes/`.

use std::collections::BTreeMap;
use std::fs;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{oneshot, RwLock};

use crate::file::{resolve_jailed_path, ForgeError, Root};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum VcrMode {
    Record,
    Replay,
    Verify,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct VcrInteraction {
    pub request_method: String,
    pub request_path: String,
    pub request_headers: BTreeMap<String, String>,
    pub request_body: String,
    pub response_status: u16,
    pub response_headers: BTreeMap<String, String>,
    pub response_body: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct VcrCassette {
    pub name: String,
    pub created_at_ms: u64,
    pub interactions: Vec<VcrInteraction>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct VcrCassetteSummary {
    pub name: String,
    pub interactions_count: usize,
    pub created_at_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VcrProxySummary {
    pub port: u16,
    pub url: String,
    pub cassette_name: String,
    pub mode: VcrMode,
    pub interactions_recorded: usize,
    pub running: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VcrReport {
    pub action: String,
    pub proxy: Option<VcrProxySummary>,
    pub cassettes: Vec<VcrCassetteSummary>,
    pub cassette: Option<VcrCassette>,
    pub summary: String,
}

struct VcrInstance {
    shutdown_tx: Option<oneshot::Sender<()>>,
}

#[derive(Clone, Default)]
pub struct VcrProxyManager {
    proxies: Arc<RwLock<BTreeMap<u16, Arc<RwLock<VcrInstance>>>>>,
}

/// The upstream a `Record` proxy forwards to, parsed from `http://host[:port][/prefix]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VcrUpstream {
    pub host: String,
    pub port: u16,
    /// Path prefix prepended to every proxied request path (no trailing `/`).
    pub prefix: String,
}

impl VcrUpstream {
    /// Parse a plain-HTTP local-origin upstream URL.
    ///
    /// Rejects `https://` (the proxy speaks no TLS) and any non-local origin
    /// (enforced via SSOT [`crate::browser_bridge::is_allowed_local_origin`]) so
    /// the VCR recording proxy cannot be used as an SSRF relay.
    pub fn parse(url: &str) -> Result<Self, ForgeError> {
        let trimmed = url.trim();
        let rest = trimmed.strip_prefix("http://").ok_or_else(|| {
            ForgeError::Rejected(format!(
                "target_url {url:?} must start with http:// (the VCR proxy does not speak TLS)"
            ))
        })?;
        if !crate::browser_bridge::is_allowed_local_origin(trimmed) {
            return Err(ForgeError::Rejected(format!(
                "target_url {url:?} must target a local loopback origin (localhost, 127.0.0.1, [::1], or 0.0.0.0)"
            )));
        }
        let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
        let authority = &rest[..authority_end];
        let tail = &rest[authority_end..];
        if tail.contains(['?', '#']) {
            return Err(ForgeError::Rejected(format!(
                "target_url {url:?} must not include a query (?) or fragment (#) component"
            )));
        }
        let (host, port) = parse_authority(authority, url)?;
        if host.is_empty() {
            return Err(ForgeError::Rejected(format!("target_url {url:?} has no host")));
        }
        let path = tail.strip_prefix('/').unwrap_or(tail);
        let prefix = path.trim_end_matches('/');
        Ok(Self {
            host: host.to_string(),
            port,
            prefix: if prefix.is_empty() { String::new() } else { format!("/{prefix}") },
        })
    }

    fn host_header(&self) -> String {
        let host = if self.host.contains(':') {
            format!("[{}]", self.host)
        } else {
            self.host.clone()
        };
        if self.port == 80 {
            host
        } else {
            format!("{host}:{}", self.port)
        }
    }
}

fn parse_authority<'a>(authority: &'a str, url: &str) -> Result<(&'a str, u16), ForgeError> {
    if let Some(after_open) = authority.strip_prefix('[') {
        let Some((host, after_close)) = after_open.split_once(']') else {
            return Err(ForgeError::Rejected(format!(
                "unclosed IPv6 bracket in target_url {url:?}"
            )));
        };
        if after_close.is_empty() {
            return Ok((host, 80));
        }
        let Some(port_str) = after_close.strip_prefix(':') else {
            return Err(ForgeError::Rejected(format!("bad authority in target_url {url:?}")));
        };
        let port = port_str
            .parse::<u16>()
            .map_err(|_| ForgeError::Rejected(format!("bad port in target_url {url:?}")))?;
        return Ok((host, port));
    }
    match authority.rsplit_once(':') {
        Some((h, p)) => Ok((
            h,
            p.parse::<u16>()
                .map_err(|_| ForgeError::Rejected(format!("bad port in target_url {url:?}")))?,
        )),
        None => Ok((authority, 80)),
    }
}

/// A cassette name becomes a file name under `.hadron/cassettes/`, so it may not carry
/// path separators or `..` — that would write outside the cassettes directory.
fn validate_cassette_name(name: &str) -> Result<(), ForgeError> {
    let ok = !name.is_empty()
        && !name.starts_with('.')
        && name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'));
    if ok {
        Ok(())
    } else {
        Err(ForgeError::Rejected(format!(
            "invalid cassette name {name:?}: use letters, digits, '-', '_' or '.', not starting with '.'"
        )))
    }
}

/// Maximum on-disk cassette JSON size accepted by `load_cassette` / `list_cassettes`.
const MAX_CASSETTE_BYTES: usize = 32 * 1024 * 1024;

fn read_bounded_cassette_json(path: &std::path::Path, name: &str, max_bytes: usize) -> Result<String, ForgeError> {
    use hadron_lattice::json_store::BoundedReadError;
    hadron_lattice::json_store::read_bounded_utf8(path, max_bytes).map_err(|err| match err {
        BoundedReadError::TooLarge { .. } => {
            ForgeError::Rejected(format!("Cassette '{name}' exceeds {max_bytes} byte limit"))
        }
        BoundedReadError::InvalidUtf8 { source, .. } => {
            ForgeError::Rejected(format!("Cassette '{name}' is not valid UTF-8: {source}"))
        }
        BoundedReadError::Io { source, .. } => {
            ForgeError::Io(format!("Failed reading cassette {name}: {source}"))
        }
    })
}

fn canonical_cassette_file(
    canon_dir: &std::path::Path,
    candidate: &std::path::Path,
) -> Option<std::path::PathBuf> {
    let canon_file = hadron_lattice::sys::paths::canonicalize(candidate).ok()?;
    if canon_file.starts_with(canon_dir) && canon_file != canon_dir && canon_file.is_file() {
        Some(canon_file)
    } else {
        None
    }
}

pub fn load_cassette(root: &Root, name: &str) -> Result<VcrCassette, ForgeError> {
    validate_cassette_name(name)?;
    let cassettes_dir = resolve_jailed_path(root, ".hadron/cassettes")?;
    let path = cassettes_dir.join(format!("{}.json", name));
    if path.symlink_metadata().is_err() {
        return Err(ForgeError::Rejected(format!("Cassette '{}' not found", name)));
    }
    let canon_dir = hadron_lattice::sys::paths::canonicalize(&cassettes_dir)
        .map_err(|e| ForgeError::Io(format!("Failed resolving cassettes dir: {e}")))?;
    let canon_file = hadron_lattice::sys::paths::canonicalize(&path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            ForgeError::Rejected(format!("Cassette '{}' not found or dangling symlink", name))
        } else {
            ForgeError::Io(format!("Failed resolving cassette {name}: {e}"))
        }
    })?;
    if !canon_file.starts_with(&canon_dir) || canon_file == canon_dir || !canon_file.is_file() {
        return Err(ForgeError::OutsideRoot);
    }
    let content = read_bounded_cassette_json(&canon_file, name, MAX_CASSETTE_BYTES)?;
    serde_json::from_str::<VcrCassette>(&content)
        .map_err(|e| ForgeError::Rejected(format!("Failed parsing cassette {name}: {e}")))
}

pub fn save_cassette(root: &Root, cassette: &VcrCassette) -> Result<(), ForgeError> {
    validate_cassette_name(&cassette.name)?;
    let cassettes_dir = resolve_jailed_path(root, ".hadron/cassettes")?;
    let path = cassettes_dir.join(format!("{}.json", cassette.name));
    hadron_lattice::json_store::write_json_atomic(&path, cassette)
        .map_err(|e| ForgeError::Io(format!("Failed writing cassette: {e}")))?;
    Ok(())
}

pub fn list_cassettes(root: &Root) -> Result<Vec<VcrCassetteSummary>, ForgeError> {
    let cassettes_dir = resolve_jailed_path(root, ".hadron/cassettes")?;
    if !cassettes_dir.exists() {
        return Ok(Vec::new());
    }
    let Ok(canon_dir) = hadron_lattice::sys::paths::canonicalize(&cassettes_dir) else {
        return Ok(Vec::new());
    };
    let mut list = Vec::new();
    let Ok(entries) = fs::read_dir(&canon_dir) else {
        return Ok(Vec::new());
    };
    for entry in entries.flatten() {
        let p = entry.path();
        if p.extension().and_then(|ext| ext.to_str()) != Some("json") {
            continue;
        }
        let Some(canon_file) = canonical_cassette_file(&canon_dir, &p) else {
            continue;
        };
        let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or("cassette");
        if let Ok(content) = read_bounded_cassette_json(&canon_file, stem, MAX_CASSETTE_BYTES) {
            if let Ok(c) = serde_json::from_str::<VcrCassette>(&content) {
                list.push(VcrCassetteSummary {
                    name: c.name,
                    interactions_count: c.interactions.len(),
                    created_at_ms: c.created_at_ms,
                });
            }
        }
    }
    list.sort_by(|a, b| b.created_at_ms.cmp(&a.created_at_ms).then_with(|| a.name.cmp(&b.name)));
    Ok(list)
}

impl VcrProxyManager {
    pub fn new() -> Self {
        Self {
            proxies: Arc::new(RwLock::new(BTreeMap::new())),
        }
    }

    /// Start a proxy on `127.0.0.1`. `Record` forwards every request to `target_url`
    /// (required, `http://host[:port][/prefix]`) and records the real exchange;
    /// `Replay`/`Verify` answer from the saved cassette and ignore `target_url`.
    pub async fn start_proxy(
        &self,
        root: Root,
        cassette_name: String,
        mode: VcrMode,
        requested_port: Option<u16>,
        target_url: Option<String>,
    ) -> Result<VcrProxySummary, ForgeError> {
        validate_cassette_name(&cassette_name)?;
        let upstream = match (mode, target_url.as_deref()) {
            (VcrMode::Record, Some(url)) => Some(VcrUpstream::parse(url)?),
            (VcrMode::Record, None) => {
                return Err(ForgeError::Rejected(
                    "record mode needs target_url (http://host[:port][/prefix]) to forward requests to".into(),
                ))
            }
            _ => None,
        };

        let port = requested_port.unwrap_or(0);
        let bind_addr = format!("127.0.0.1:{port}");

        let listener = TcpListener::bind(&bind_addr).await.map_err(|e| {
            ForgeError::Io(format!("Failed to bind VCR proxy to {bind_addr}: {e}"))
        })?;

        let actual_port = listener.local_addr().map_err(|e| {
            ForgeError::Io(format!("Failed to determine VCR proxy port: {e}"))
        })?.port();

        // Load existing cassette if replay/verify or recording onto existing
        let initial_interactions = if mode == VcrMode::Replay || mode == VcrMode::Verify {
            load_cassette(&root, &cassette_name)?.interactions
        } else {
            load_cassette(&root, &cassette_name)
                .map(|c| c.interactions)
                .unwrap_or_default()
        };

        let interactions = Arc::new(RwLock::new(initial_interactions));
        let (shutdown_tx, mut shutdown_rx) = oneshot::channel::<()>();

        let interactions_clone = Arc::clone(&interactions);
        let root_clone = root.clone();
        let name_clone = cassette_name.clone();

        tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = &mut shutdown_rx => {
                        break;
                    }
                    Ok((stream, _)) = listener.accept() => {
                        let inter_clone = Arc::clone(&interactions_clone);
                        let r_clone = root_clone.clone();
                        let n_clone = name_clone.clone();
                        let up_clone = upstream.clone();
                        tokio::spawn(async move {
                            let _ = handle_vcr_client(stream, up_clone, inter_clone, r_clone, n_clone).await;
                        });
                    }
                }
            }
        });

        let instance = Arc::new(RwLock::new(VcrInstance {
            shutdown_tx: Some(shutdown_tx),
        }));

        let mut map = self.proxies.write().await;
        map.insert(actual_port, instance);

        Ok(VcrProxySummary {
            port: actual_port,
            url: format!("http://127.0.0.1:{actual_port}"),
            cassette_name,
            mode,
            interactions_recorded: 0,
            running: true,
        })
    }

    pub async fn stop_proxy(&self, port: u16) -> Result<bool, ForgeError> {
        let mut map = self.proxies.write().await;
        if let Some(inst_lock) = map.remove(&port) {
            let mut inst = inst_lock.write().await;
            if let Some(tx) = inst.shutdown_tx.take() {
                let _ = tx.send(());
            }
            Ok(true)
        } else {
            Ok(false)
        }
    }
}

/// Upper bound on a proxied request or response, so a client cannot exhaust memory.
const MAX_HTTP_MESSAGE: usize = 32 * 1024 * 1024;

/// Read one HTTP/1.x request from `stream`: the head (up to `\r\n\r\n`) plus a body of
/// `Content-Length` bytes. Returns `(start_line, lowercased headers, body)`.
async fn read_http_request(
    stream: &mut TcpStream,
) -> std::io::Result<Option<(String, BTreeMap<String, String>, Vec<u8>)>> {
    read_http_request_bounded(stream, MAX_HTTP_MESSAGE).await
}

async fn read_http_request_bounded(
    stream: &mut TcpStream,
    max_message: usize,
) -> std::io::Result<Option<(String, BTreeMap<String, String>, Vec<u8>)>> {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 8192];
    let head_end = loop {
        if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break i;
        }
        let max_head_buf = max_message.saturating_add(1);
        let remaining = max_head_buf.saturating_sub(buf.len());
        if remaining == 0 {
            return Err(std::io::Error::other("request head too large"));
        }
        let to_read = remaining.min(chunk.len());
        let n = stream.read(&mut chunk[..to_read]).await?;
        if n == 0 {
            return Ok(None);
        }
        buf.extend_from_slice(&chunk[..n]);
        if buf.len() > max_message && buf.windows(4).position(|w| w == b"\r\n\r\n").is_none() {
            return Err(std::io::Error::other("request head too large"));
        }
    };
    let (start_line, headers) = parse_head(&String::from_utf8_lossy(&buf[..head_end]));
    let body_len = headers
        .get("content-length")
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(0)
        .min(max_message);
    let initial_body = &buf[head_end + 4..];
    let mut body = initial_body[..initial_body.len().min(body_len)].to_vec();
    while body.len() < body_len {
        let to_read = (body_len - body.len()).min(chunk.len());
        let n = stream.read(&mut chunk[..to_read]).await?;
        if n == 0 {
            break;
        }
        body.extend_from_slice(&chunk[..n]);
    }
    Ok(Some((start_line, headers, body)))
}

/// Split an HTTP head into its start line and lowercased header map.
fn parse_head(head: &str) -> (String, BTreeMap<String, String>) {
    let mut lines = head.split("\r\n");
    let start_line = lines.next().unwrap_or("").to_string();
    let headers = lines
        .filter_map(|l| l.split_once(':'))
        .map(|(k, v)| (k.trim().to_lowercase(), v.trim().to_string()))
        .collect();
    (start_line, headers)
}

/// Headers that describe one hop, not the message: never forwarded or recorded.
fn is_hop_header(name: &str) -> bool {
    matches!(
        name,
        "host" | "connection" | "content-length" | "transfer-encoding" | "keep-alive"
            | "proxy-connection" | "proxy-authorization" | "upgrade" | "te" | "trailer"
    )
}

const VCR_IO_TIMEOUT: Duration = Duration::from_secs(15);

fn reject_crlf(label: &str, value: &str) -> std::io::Result<()> {
    if value.contains(['\r', '\n']) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("CRLF injection rejected in {label}"),
        ));
    }
    Ok(())
}

/// Prefer an exact `(method, request_path)` match before falling back to a prefix match.
fn find_replay_interaction<'a>(
    interactions: &'a [VcrInteraction],
    method: &str,
    path: &str,
) -> Option<&'a VcrInteraction> {
    interactions
        .iter()
        .find(|i| i.request_method.eq_ignore_ascii_case(method) && i.request_path == path)
        .or_else(|| {
            interactions.iter().find(|i| {
                i.request_method.eq_ignore_ascii_case(method) && path.starts_with(&i.request_path)
            })
        })
}

/// Forward one request to `upstream` and return its `(status, headers, body)`.
///
/// Sent as HTTP/1.0 with `Connection: close`, so the upstream answers with a plain
/// (never chunked) body that ends at EOF — the body we read is the body we record.
async fn forward_upstream(
    upstream: &VcrUpstream,
    method: &str,
    path: &str,
    headers: &BTreeMap<String, String>,
    body: &[u8],
) -> std::io::Result<(u16, BTreeMap<String, String>, String)> {
    forward_upstream_with_timeout(upstream, method, path, headers, body, VCR_IO_TIMEOUT).await
}

async fn forward_upstream_with_timeout(
    upstream: &VcrUpstream,
    method: &str,
    path: &str,
    headers: &BTreeMap<String, String>,
    body: &[u8],
    io_timeout: Duration,
) -> std::io::Result<(u16, BTreeMap<String, String>, String)> {
    reject_crlf("HTTP method", method)?;
    reject_crlf("HTTP path", path)?;
    let mut req = format!(
        "{method} {}{path} HTTP/1.0\r\nHost: {}\r\n",
        upstream.prefix,
        upstream.host_header()
    );
    for (k, v) in headers.iter().filter(|(k, _)| !is_hop_header(k)) {
        reject_crlf("header name", k)?;
        reject_crlf("header value", v)?;
        req.push_str(&format!("{k}: {v}\r\n"));
    }
    req.push_str(&format!("Content-Length: {}\r\nConnection: close\r\n\r\n", body.len()));
    let mut wire = req.into_bytes();
    wire.extend_from_slice(body);

    let mut conn = tokio::time::timeout(
        io_timeout,
        TcpStream::connect((upstream.host.as_str(), upstream.port)),
    )
    .await
    .map_err(|_| std::io::Error::new(std::io::ErrorKind::TimedOut, "upstream connect timed out"))??;

    tokio::time::timeout(io_timeout, async {
        conn.write_all(&wire).await?;
        conn.flush().await
    })
    .await
    .map_err(|_| std::io::Error::new(std::io::ErrorKind::TimedOut, "upstream write timed out"))??;

    let mut raw = Vec::new();
    tokio::time::timeout(io_timeout, (&mut conn).take(MAX_HTTP_MESSAGE as u64).read_to_end(&mut raw))
        .await
        .map_err(|_| std::io::Error::new(std::io::ErrorKind::TimedOut, "upstream read timed out"))??;

    let head_end = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or_else(|| std::io::Error::other("upstream sent no complete HTTP head"))?;
    let (status_line, mut resp_headers) = parse_head(&String::from_utf8_lossy(&raw[..head_end]));
    let status = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse::<u16>().ok())
        .ok_or_else(|| std::io::Error::other(format!("bad upstream status line {status_line:?}")))?;
    let mut resp_body = raw[head_end + 4..].to_vec();
    if let Some(len) = resp_headers.get("content-length").and_then(|v| v.parse::<usize>().ok()) {
        resp_body.truncate(len);
    }
    resp_headers.retain(|k, _| !is_hop_header(k));
    Ok((status, resp_headers, String::from_utf8_lossy(&resp_body).into_owned()))
}

async fn handle_vcr_client(
    mut stream: TcpStream,
    upstream: Option<VcrUpstream>,
    interactions: Arc<RwLock<Vec<VcrInteraction>>>,
    root: Root,
    cassette_name: String,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let Some((first_line, headers, body)) =
        tokio::time::timeout(VCR_IO_TIMEOUT, read_http_request(&mut stream))
            .await
            .map_err(|_| std::io::Error::new(std::io::ErrorKind::TimedOut, "client HTTP read timed out"))??
    else {
        return Ok(());
    };
    let mut parts = first_line.split_whitespace();
    let method = parts.next().unwrap_or("GET").to_string();
    let path = parts.next().unwrap_or("/").to_string();
    let body = String::from_utf8_lossy(&body).into_owned();

    let (status, mut resp_headers, resp_body) = match &upstream {
        None => {
            let list = interactions.read().await;
            if let Some(found) = find_replay_interaction(&list, &method, &path) {
                (found.response_status, found.response_headers.clone(), found.response_body.clone())
            } else {
                (
                    404,
                    BTreeMap::new(),
                    format!("{{\"error\":\"VCR cassette '{}' has no matching interaction for {} {}\"}}", cassette_name, method, path),
                )
            }
        }
        Some(up) => match forward_upstream(up, &method, &path, &headers, body.as_bytes()).await {
            Err(e) => {
                let mut h = BTreeMap::new();
                h.insert("content-type".to_string(), "application/json".to_string());
                let msg = serde_json::json!({ "error": format!("VCR upstream {}:{} failed: {e}", up.host, up.port) });
                (502, h, msg.to_string())
            }
            Ok((status, resp_headers, resp_body)) => {
                let interaction = VcrInteraction {
                    request_method: method.clone(),
                    request_path: path.clone(),
                    request_headers: headers.into_iter().filter(|(k, _)| !is_hop_header(k)).collect(),
                    request_body: body,
                    response_status: status,
                    response_headers: resp_headers.clone(),
                    response_body: resp_body.clone(),
                };
                let mut out_headers = resp_headers;
                let mut list = interactions.write().await;
                list.push(interaction);
                let now_ms = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_millis() as u64;
                let cassette = VcrCassette {
                    name: cassette_name.clone(),
                    created_at_ms: now_ms,
                    interactions: list.clone(),
                };
                // The client still gets the real upstream answer, but a cassette that
                // failed to save must not look recorded.
                if let Err(e) = save_cassette(&root, &cassette) {
                    out_headers.insert("x-vcr-record-error".to_string(), e.to_string());
                }
                (status, out_headers, resp_body)
            }
        },
    };
    resp_headers.retain(|k, _| !is_hop_header(k));

    let status_text = match status {
        200 => "OK",
        201 => "Created",
        204 => "No Content",
        400 => "Bad Request",
        404 => "Not Found",
        500 => "Internal Server Error",
        502 => "Bad Gateway",
        _ => "Status",
    };

    let body_bytes = resp_body.as_bytes();
    let mut response = format!(
        "HTTP/1.1 {status} {status_text}\r\nContent-Length: {}\r\nConnection: close\r\n",
        body_bytes.len()
    );

    for (k, v) in resp_headers {
        response.push_str(&format!("{k}: {v}\r\n"));
    }
    response.push_str("\r\n");
    response.push_str(&resp_body);

    stream.write_all(response.as_bytes()).await?;
    stream.flush().await?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A one-shot loopback HTTP upstream: answers each connection with `body` and
    /// hands the raw request it received back through the channel.
    async fn spawn_upstream(body: &'static str) -> (u16, tokio::sync::mpsc::Receiver<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let (tx, rx) = tokio::sync::mpsc::channel(4);
        tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                let mut buf = vec![0u8; 8192];
                let n = s.read(&mut buf).await.unwrap();
                let _ = tx.send(String::from_utf8_lossy(&buf[..n]).into_owned()).await;
                let resp = format!(
                    "HTTP/1.0 201 Created\r\nContent-Type: application/json\r\nX-Upstream: real\r\nContent-Length: {}\r\n\r\n{body}",
                    body.len()
                );
                s.write_all(resp.as_bytes()).await.unwrap();
            }
        });
        (port, rx)
    }

    async fn roundtrip(port: u16, req: &str) -> String {
        let mut client = TcpStream::connect(format!("127.0.0.1:{port}")).await.unwrap();
        client.write_all(req.as_bytes()).await.unwrap();
        let mut resp = Vec::new();
        client.read_to_end(&mut resp).await.unwrap();
        String::from_utf8_lossy(&resp).into_owned()
    }

    #[tokio::test]
    async fn test_vcr_record_forwards_to_upstream_then_replays_offline() {
        let temp = tempfile::tempdir().unwrap();
        let root = Root::new(temp.path());
        let manager = VcrProxyManager::new();
        let (up_port, mut seen) = spawn_upstream(r#"{"users":["ada"]}"#).await;

        // 1. Record: the request reaches the real upstream (with the prefix and a
        //    rewritten Host) and the client gets the upstream's real answer.
        let proxy = manager
            .start_proxy(
                root.clone(),
                "test_api".to_string(),
                VcrMode::Record,
                None,
                Some(format!("http://127.0.0.1:{up_port}/api")),
            )
            .await
            .unwrap();
        let req = "POST /v1/users HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: 5\r\nConnection: close\r\n\r\nhello";
        let resp = roundtrip(proxy.port, req).await;
        assert!(resp.contains("201 Created"), "{resp}");
        assert!(resp.contains(r#"{"users":["ada"]}"#), "{resp}");
        assert!(resp.contains("x-upstream: real"), "{resp}");
        let upstream_req = seen.recv().await.unwrap();
        assert!(upstream_req.starts_with("POST /api/v1/users HTTP/1.0\r\n"), "{upstream_req}");
        assert!(upstream_req.contains(&format!("Host: 127.0.0.1:{up_port}\r\n")), "{upstream_req}");
        assert!(upstream_req.ends_with("hello"), "{upstream_req}");
        manager.stop_proxy(proxy.port).await.unwrap();

        let cassette = load_cassette(&root, "test_api").unwrap();
        assert_eq!(cassette.interactions.len(), 1);
        let rec = &cassette.interactions[0];
        assert_eq!((rec.request_method.as_str(), rec.request_path.as_str()), ("POST", "/v1/users"));
        assert_eq!(rec.request_body, "hello");
        assert_eq!(rec.response_status, 201);
        assert_eq!(rec.response_body, r#"{"users":["ada"]}"#);

        // 2. Replay: answered from the cassette with no upstream involved.
        let replay_proxy = manager
            .start_proxy(root.clone(), "test_api".to_string(), VcrMode::Replay, None, None)
            .await
            .unwrap();
        let replayed = roundtrip(replay_proxy.port, req).await;
        assert!(replayed.contains("201 Created"), "{replayed}");
        assert!(replayed.contains(r#"{"users":["ada"]}"#), "{replayed}");
        assert!(seen.try_recv().is_err(), "replay must not touch the upstream");
        manager.stop_proxy(replay_proxy.port).await.unwrap();
    }

    #[tokio::test]
    async fn test_vcr_record_requires_target_and_reports_dead_upstream() {
        let temp = tempfile::tempdir().unwrap();
        let root = Root::new(temp.path());
        let manager = VcrProxyManager::new();
        assert!(manager
            .start_proxy(root.clone(), "x".into(), VcrMode::Record, None, None)
            .await
            .is_err());

        // A port nobody listens on: 502, and nothing is recorded.
        let dead = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let dead_port = dead.local_addr().unwrap().port();
        drop(dead);
        let proxy = manager
            .start_proxy(root.clone(), "x".into(), VcrMode::Record, None, Some(format!("http://127.0.0.1:{dead_port}")))
            .await
            .unwrap();
        let resp = roundtrip(proxy.port, "GET / HTTP/1.1\r\nHost: a\r\n\r\n").await;
        assert!(resp.contains("502 Bad Gateway"), "{resp}");
        assert!(load_cassette(&root, "x").is_err());
    }

    #[test]
    fn vcr_upstream_parse_and_cassette_names() {
        assert_eq!(
            VcrUpstream::parse("http://localhost:8080/api/").unwrap(),
            VcrUpstream { host: "localhost".into(), port: 8080, prefix: "/api".into() }
        );
        assert_eq!(
            VcrUpstream::parse("http://127.0.0.1:9000").unwrap(),
            VcrUpstream { host: "127.0.0.1".into(), port: 9000, prefix: String::new() }
        );
        assert_eq!(
            VcrUpstream::parse("http://[::1]:8080/api/").unwrap(),
            VcrUpstream { host: "::1".into(), port: 8080, prefix: "/api".into() }
        );
        let ipv6_default = VcrUpstream::parse("http://[::1]").unwrap();
        assert_eq!(ipv6_default, VcrUpstream { host: "::1".into(), port: 80, prefix: String::new() });
        assert_eq!(ipv6_default.host_header(), "[::1]");
        assert_eq!(
            VcrUpstream { host: "::1".into(), port: 8080, prefix: String::new() }.host_header(),
            "[::1]:8080"
        );
        // External / SSRF / query-or-fragment origins must be rejected.
        for ssrf in [
            "http://example.com",
            "http://169.254.169.254/latest/meta-data",
            "http://127.0.0.1:80@evil.com/api",
            "http://localhost\\@evil.com/api",
            "http://localhost.evil.com/api",
            "http://127.0.0.1:8080?x=1",
            "http://localhost?x=1",
            "http://localhost#frag",
            "http://127.0.0.1:8080/api?x=1",
            "https://localhost:8080",
            "file:///etc/passwd",
        ] {
            assert!(VcrUpstream::parse(ssrf).is_err(), "{ssrf:?} must be rejected");
        }
        assert!(VcrUpstream::parse("http://:80").is_err());
        assert!(VcrUpstream::parse("http://[::1").is_err());
        assert!(VcrUpstream::parse("http://[::1]:notaport").is_err());
        assert!(VcrUpstream::parse("http://h:notaport").is_err());

        assert!(validate_cassette_name("api_v1.2-x").is_ok());
        for bad in ["", "../escape", "a/b", r"a\b", ".hidden"] {
            assert!(validate_cassette_name(bad).is_err(), "{bad:?} must be rejected");
        }
    }

    #[test]
    fn save_cassette_is_atomic_and_read_is_bounded() {
        let temp = tempfile::tempdir().unwrap();
        let root = Root::new(temp.path());
        let cassette = VcrCassette {
            name: "atomic_roundtrip".into(),
            created_at_ms: 42,
            interactions: Vec::new(),
        };
        save_cassette(&root, &cassette).unwrap();
        let loaded = load_cassette(&root, "atomic_roundtrip").unwrap();
        assert_eq!(loaded, cassette);

        let dir = temp.path().join(".hadron/cassettes");
        let stray_tmp = fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .any(|e| e.path().extension().and_then(|s| s.to_str()) == Some("tmp"));
        assert!(!stray_tmp, "save_cassette must not leave .tmp files behind");

        let oversized_path = dir.join("atomic_roundtrip.json");
        let err = read_bounded_cassette_json(&oversized_path, "atomic_roundtrip", 8)
            .expect_err("cassette exceeding max_bytes must be rejected");
        assert!(matches!(err, ForgeError::Rejected(_)), "got {err:?}");
    }

    #[tokio::test]
    async fn vcr_forwarding_rejects_crlf_and_times_out_on_stalled_upstream() {
        let up = VcrUpstream::parse("http://127.0.0.1:9999").unwrap();
        let err = forward_upstream(&up, "GET\r\nInjected: 1", "/", &BTreeMap::new(), b"")
            .await
            .unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::InvalidInput);

        let err = forward_upstream(&up, "GET", "/ok\nHTTP/1.1", &BTreeMap::new(), b"")
            .await
            .unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::InvalidInput);

        let mut bad_headers = BTreeMap::new();
        bad_headers.insert("x-test".into(), "val\r\nEvil: 1".into());
        let err = forward_upstream(&up, "GET", "/", &bad_headers, b"").await.unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::InvalidInput);

        // Stalled upstream accepts connection and never responds -> TimedOut.
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let _server = tokio::spawn(async move {
            let (_sock, _) = listener.accept().await.unwrap();
            tokio::time::sleep(Duration::from_secs(5)).await;
        });
        let stalled = VcrUpstream { host: "127.0.0.1".into(), port, prefix: String::new() };
        let err = forward_upstream_with_timeout(
            &stalled,
            "GET",
            "/slow",
            &BTreeMap::new(),
            b"",
            Duration::from_millis(50),
        )
        .await
        .unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::TimedOut);
    }

    #[test]
    fn replay_prefers_exact_method_and_path_before_prefix_fallback() {
        let make = |path: &str, body: &str| VcrInteraction {
            request_method: "GET".into(),
            request_path: path.into(),
            request_headers: BTreeMap::new(),
            request_body: String::new(),
            response_status: 200,
            response_headers: BTreeMap::new(),
            response_body: body.into(),
        };
        let list = vec![make("/v1", "prefix-hit"), make("/v1/users", "exact-hit")];

        assert_eq!(
            find_replay_interaction(&list, "get", "/v1/users").unwrap().response_body,
            "exact-hit"
        );
        assert_eq!(
            find_replay_interaction(&list, "GET", "/v1/other").unwrap().response_body,
            "prefix-hit"
        );
        assert!(find_replay_interaction(&list, "POST", "/v1/users").is_none());
    }

    #[cfg(unix)]
    #[test]
    fn load_and_list_cassettes_reject_external_symlinks() {
        let outside = tempfile::tempdir().unwrap();
        let outside_file = outside.path().join("secret.json");
        let secret_cassette = VcrCassette {
            name: "escape".into(),
            created_at_ms: 99,
            interactions: Vec::new(),
        };
        fs::write(&outside_file, serde_json::to_string(&secret_cassette).unwrap()).unwrap();

        let temp = tempfile::tempdir().unwrap();
        let root = Root::new(temp.path());
        save_cassette(
            &root,
            &VcrCassette {
                name: "valid_b".into(),
                created_at_ms: 10,
                interactions: Vec::new(),
            },
        )
        .unwrap();
        save_cassette(
            &root,
            &VcrCassette {
                name: "valid_a".into(),
                created_at_ms: 10,
                interactions: Vec::new(),
            },
        )
        .unwrap();
        let cassettes_dir = temp.path().join(".hadron/cassettes");
        std::os::unix::fs::symlink(&outside_file, cassettes_dir.join("escape.json")).unwrap();
        std::os::unix::fs::symlink(
            outside.path().join("missing.json"),
            cassettes_dir.join("dangling.json"),
        )
        .unwrap();

        assert_eq!(load_cassette(&root, "escape").unwrap_err(), ForgeError::OutsideRoot);
        assert!(matches!(
            load_cassette(&root, "dangling"),
            Err(ForgeError::Rejected(_))
        ));
        let listed = list_cassettes(&root).unwrap();
        let names: Vec<&str> = listed.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, vec!["valid_a", "valid_b"]);
    }

    #[tokio::test]
    async fn read_http_request_bounded_caps_body_and_rejects_oversized_head() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        // 1. Body larger than max_message is strictly capped without overshooting.
        let mut client = TcpStream::connect(addr).await.unwrap();
        let (mut server, _) = listener.accept().await.unwrap();
        let payload = "POST /cap HTTP/1.1\r\nContent-Length: 500\r\n\r\n";
        let body_bytes = vec![b'x'; 500];
        client.write_all(payload.as_bytes()).await.unwrap();
        client.write_all(&body_bytes).await.unwrap();
        client.shutdown().await.unwrap();

        let (start_line, _headers, body) = read_http_request_bounded(&mut server, 64)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(start_line, "POST /cap HTTP/1.1");
        assert_eq!(body.len(), 64);

        // 2. Oversized head without CRLFCRLF is rejected.
        let mut client2 = TcpStream::connect(addr).await.unwrap();
        let (mut server2, _) = listener.accept().await.unwrap();
        client2.write_all(&vec![b'A'; 128]).await.unwrap();
        client2.shutdown().await.unwrap();

        let err = read_http_request_bounded(&mut server2, 64)
            .await
            .expect_err("oversized head must be rejected");
        assert!(err.to_string().contains("request head too large"));
    }
}
