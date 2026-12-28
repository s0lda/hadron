use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::{watch, Semaphore};
use tokio::task::JoinHandle;

use hadron_lattice::wire::{
    remove_rpc_metadata, write_rpc_metadata, JsonRpcCodec, JsonRpcResponse, RpcEndpointMetadata,
    RpcPushEvent, DAEMON_SUBSCRIBE_METHOD, MAX_RPC_FRAME_BYTES,
};
use super::dispatcher::RpcDispatcher;

/// Maximum concurrent client connections accepted by [`RpcServer`].
pub const MAX_RPC_CONNECTIONS: usize = 64;
const IDLE_READ_TIMEOUT: Duration = Duration::from_secs(60);
const WRITE_TIMEOUT: Duration = Duration::from_secs(10);
const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(15);

async fn write_frame_bounded<W: AsyncWriteExt + Unpin>(
    writer: &mut W,
    payload: &[u8],
    timeout: Duration,
) -> bool {
    tokio::time::timeout(timeout, async {
        writer.write_all(payload).await?;
        writer.flush().await
    })
    .await
    .is_ok_and(|res| res.is_ok())
}

pub struct RpcServer;

impl RpcServer {
    pub async fn bind_and_serve(
        field_dir: &Path,
        dispatcher: Arc<RpcDispatcher>,
        shutdown: watch::Receiver<bool>,
    ) -> anyhow::Result<(SocketAddr, JoinHandle<()>)> {
        Self::bind_and_serve_with_limits(
            field_dir,
            dispatcher,
            shutdown,
            MAX_RPC_CONNECTIONS,
            IDLE_READ_TIMEOUT,
            WRITE_TIMEOUT,
            HEARTBEAT_INTERVAL,
        )
        .await
    }

    async fn bind_and_serve_with_limits(
        field_dir: &Path,
        dispatcher: Arc<RpcDispatcher>,
        mut shutdown: watch::Receiver<bool>,
        max_connections: usize,
        idle_read_timeout: Duration,
        write_timeout: Duration,
        heartbeat_interval: Duration,
    ) -> anyhow::Result<(SocketAddr, JoinHandle<()>)> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let addr = listener.local_addr()?;
        let meta = RpcEndpointMetadata {
            addr: addr.to_string(),
            pid: std::process::id(),
            version: env!("CARGO_PKG_VERSION").to_string(),
            platform: std::env::consts::OS.to_string(),
        };
        write_rpc_metadata(field_dir, &meta)?;

        let conn_semaphore = Arc::new(Semaphore::new(max_connections));
        let field_dir_buf: PathBuf = field_dir.to_path_buf();
        let handle = tokio::spawn(async move {
            loop {
                tokio::select! {
                    res = shutdown.changed() => {
                        if res.is_err() || *shutdown.borrow() {
                            break;
                        }
                    }
                    accept_res = listener.accept() => {
                        match accept_res {
                            Ok((stream, _)) => {
                                let Ok(permit) = Arc::clone(&conn_semaphore).try_acquire_owned() else {
                                    drop(stream);
                                    continue;
                                };
                                let _ = stream.set_nodelay(true);
                                let disp = dispatcher.clone();
                                let mut client_shutdown = shutdown.clone();
                                tokio::spawn(async move {
                                    let _permit = permit;
                                    let (reader, mut writer) = stream.into_split();
                                    let mut buf_reader = BufReader::new(reader);
                                    let mut buf = Vec::new();
                                    let mut push_rx: Option<tokio::sync::broadcast::Receiver<RpcPushEvent>> = None;
                                    let mut heartbeat = tokio::time::interval(heartbeat_interval);
                                    // Consume the immediate first tick so heartbeats fire after subscribe.
                                    heartbeat.tick().await;
                                    let idle_deadline = tokio::time::sleep(idle_read_timeout);
                                    tokio::pin!(idle_deadline);

                                    loop {
                                        let remaining = (MAX_RPC_FRAME_BYTES + 1).saturating_sub(buf.len()) as u64;
                                        let mut bounded = (&mut buf_reader).take(remaining);
                                        tokio::select! {
                                            res = client_shutdown.changed() => {
                                                if res.is_err() || *client_shutdown.borrow() {
                                                    break;
                                                }
                                            }
                                            _ = &mut idle_deadline, if push_rx.is_none() => {
                                                break;
                                            }
                                            read_res = bounded.read_until(b'\n', &mut buf) => {
                                                match read_res {
                                                    Ok(0) => break, // EOF
                                                    Ok(_) if buf.len() > MAX_RPC_FRAME_BYTES || buf.last() != Some(&b'\n') => break,
                                                    Ok(_) => {
                                                        let Ok(line) = std::str::from_utf8(&buf) else {
                                                            break;
                                                        };
                                                        let trimmed = line.trim().to_owned();
                                                        buf.clear();
                                                        if trimmed.is_empty() {
                                                            continue;
                                                        }
                                                        let resp = match JsonRpcCodec::decode_request(&trimmed) {
                                                            Ok(req) => {
                                                                if req.method == DAEMON_SUBSCRIBE_METHOD {
                                                                    if push_rx.is_none() {
                                                                        push_rx = Some(disp.subscribe());
                                                                    }
                                                                    JsonRpcResponse::success(
                                                                        &req.id,
                                                                        serde_json::json!({ "subscribed": true }),
                                                                    )
                                                                } else {
                                                                    disp.dispatch(req).await
                                                                }
                                                            }
                                                            Err(e) => JsonRpcResponse::error(
                                                                "null",
                                                                -32700,
                                                                format!("Parse error: {e}"),
                                                                None,
                                                            ),
                                                        };
                                                        if let Ok(encoded) = JsonRpcCodec::encode_response(&resp) {
                                                            if !write_frame_bounded(&mut writer, encoded.as_bytes(), write_timeout).await {
                                                                break;
                                                            }
                                                        }
                                                        idle_deadline.as_mut().reset(tokio::time::Instant::now() + idle_read_timeout);
                                                    }
                                                    Err(_) => break,
                                                }
                                            }
                                            recv_res = async {
                                                match push_rx.as_mut() {
                                                    Some(rx) => rx.recv().await,
                                                    None => std::future::pending().await,
                                                }
                                            } => {
                                                match recv_res {
                                                    Ok(ev) => {
                                                        if let Ok(encoded) = JsonRpcCodec::encode_push_event(&ev) {
                                                            if !write_frame_bounded(&mut writer, encoded.as_bytes(), write_timeout).await {
                                                                break;
                                                            }
                                                        }
                                                    }
                                                    Err(RecvError::Lagged(_)) => continue,
                                                    Err(RecvError::Closed) => break,
                                                }
                                            }
                                            _ = heartbeat.tick(), if push_rx.is_some() => {
                                                let hb = RpcPushEvent::Heartbeat { pid: std::process::id() };
                                                if let Ok(encoded) = JsonRpcCodec::encode_push_event(&hb) {
                                                    if !write_frame_bounded(&mut writer, encoded.as_bytes(), write_timeout).await {
                                                        break;
                                                    }
                                                }
                                            }
                                        }
                                    }
                                });
                            }
                            Err(_) => break,
                        }
                    }
                }
            }
            if let Err(e) = remove_rpc_metadata(&field_dir_buf) {
                hadron_lattice::term::warn(
                    hadron_lattice::term::Source::Gluon,
                    &format!("unable to clean up rpc metadata: {e:#}"),
                );
            }
        });

        Ok((addr, handle))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::actor::bus::ActorBus;
    use hadron_lattice::wire::JsonRpcRequest;
    use tokio::net::TcpStream;

    async fn try_send_and_read_line(
        stream: &mut TcpStream,
        req: &JsonRpcRequest,
    ) -> std::io::Result<String> {
        let (reader, mut writer) = stream.split();
        let encoded = format!("{}\n", serde_json::to_string(req).unwrap());
        writer.write_all(encoded.as_bytes()).await?;
        writer.flush().await?;
        let mut buf_reader = BufReader::new(reader);
        let mut line = String::new();
        tokio::time::timeout(Duration::from_secs(2), buf_reader.read_line(&mut line))
            .await
            .map_err(|_| std::io::Error::new(std::io::ErrorKind::TimedOut, "rpc test read timeout"))??;
        Ok(line)
    }

    async fn send_and_read_line(stream: &mut TcpStream, req: &JsonRpcRequest) -> String {
        try_send_and_read_line(stream, req).await.unwrap()
    }

    #[tokio::test]
    async fn enforces_connection_cap_and_releases_permits() {
        assert_eq!(MAX_RPC_CONNECTIONS, 64);
        let tmp = tempfile::tempdir().unwrap();
        let disp = Arc::new(RpcDispatcher::new(ActorBus::new(4)));
        let (tx, rx) = watch::channel(false);
        let (addr, handle) = RpcServer::bind_and_serve_with_limits(
            tmp.path(),
            disp,
            rx,
            2,
            Duration::from_secs(5),
            Duration::from_secs(2),
            Duration::from_secs(10),
        )
        .await
        .unwrap();

        let status_req = JsonRpcRequest::new("engine/status", serde_json::json!({}));
        let mut c1 = TcpStream::connect(addr).await.unwrap();
        let mut c2 = TcpStream::connect(addr).await.unwrap();
        assert!(!send_and_read_line(&mut c1, &status_req).await.is_empty());
        assert!(!send_and_read_line(&mut c2, &status_req).await.is_empty());

        // 3rd concurrent connection is rejected cleanly (closed immediately or reset).
        let mut c3 = TcpStream::connect(addr).await.unwrap();
        let mut byte = [0u8; 1];
        let rejected = match tokio::time::timeout(Duration::from_secs(2), c3.read(&mut byte))
            .await
            .unwrap()
        {
            Ok(0) => true,
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::ConnectionReset | std::io::ErrorKind::BrokenPipe
                ) =>
            {
                true
            }
            other => panic!("expected rejected connection over cap, got {other:?}"),
        };
        assert!(rejected, "connection over cap must be closed");

        // Dropping one active client frees a slot for a new connection.
        drop(c1);
        let mut c4 = None;
        for _ in 0..40 {
            let Ok(mut candidate) = TcpStream::connect(addr).await else {
                tokio::time::sleep(Duration::from_millis(15)).await;
                continue;
            };
            match try_send_and_read_line(&mut candidate, &status_req).await {
                Ok(line) if !line.is_empty() => {
                    c4 = Some(candidate);
                    break;
                }
                Ok(_) | Err(_) => {
                    tokio::time::sleep(Duration::from_millis(15)).await;
                }
            }
        }
        assert!(c4.is_some(), "slot must be released after client disconnects");

        tx.send(true).unwrap();
        let _ = handle.await;
    }

    #[tokio::test]
    async fn idle_timeout_closes_unsubscribed_but_keeps_subscribed_alive() {
        let tmp = tempfile::tempdir().unwrap();
        let disp = Arc::new(RpcDispatcher::new(ActorBus::new(4)));
        let (tx, rx) = watch::channel(false);
        let (addr, handle) = RpcServer::bind_and_serve_with_limits(
            tmp.path(),
            disp,
            rx,
            8,
            Duration::from_millis(120),
            Duration::from_secs(2),
            Duration::from_millis(60),
        )
        .await
        .unwrap();

        // Unsubscribed idle client is closed after idle timeout.
        let mut idle = TcpStream::connect(addr).await.unwrap();
        let mut byte = [0u8; 1];
        let n = tokio::time::timeout(Duration::from_secs(2), idle.read(&mut byte))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(n, 0, "unsubscribed idle client must be closed on timeout");

        // Subscribed client stays alive past idle timeout and receives heartbeats.
        let mut sub = TcpStream::connect(addr).await.unwrap();
        let sub_req = JsonRpcRequest::new(DAEMON_SUBSCRIBE_METHOD, serde_json::json!({}));
        let ack = send_and_read_line(&mut sub, &sub_req).await;
        assert!(ack.contains("subscribed"), "unexpected ack: {ack}");

        let (reader, _writer) = sub.split();
        let mut buf_reader = BufReader::new(reader);
        let mut hb_line = String::new();
        // Wait longer than idle timeout (120ms); heartbeat arrives every 60ms.
        tokio::time::sleep(Duration::from_millis(160)).await;
        tokio::time::timeout(Duration::from_secs(2), buf_reader.read_line(&mut hb_line))
            .await
            .unwrap()
            .unwrap();
        assert!(
            hb_line.contains("heartbeat"),
            "subscribed client must stay alive and receive heartbeat: {hb_line:?}"
        );

        tx.send(true).unwrap();
        let _ = handle.await;
    }

    #[tokio::test]
    async fn write_frame_bounded_times_out_when_peer_stalls() {
        let (mut writer, _unpolled_reader) = tokio::io::duplex(4);
        let payload = vec![b'x'; 64];
        let ok = write_frame_bounded(&mut writer, &payload, Duration::from_millis(50)).await;
        assert!(!ok, "stalled write must time out");
    }
}
