//! The swarm loop: run the engine as a persistent daemon that sleeps at ~0% CPU
//! and wakes to process new field appends until told to shut down.

use std::time::Duration;

use hadron_lattice::term::{self, Source};
use tokio::sync::watch;

use crate::engine::Engine;
use crate::watch::FieldWatcher;

/// How often the daemon re-checks the field even if notify never fires.
/// notify (via [`FieldWatcher`]) wakes it sooner; this is the liveness floor.
pub const SAFETY_POLL: Duration = Duration::from_millis(500);

/// Safe-point lifecycle maintenance hook executed by [`Engine::serve_with_hooks`]
/// after every quiescence pass while the swarm holds no active turns.
pub trait DaemonHook: Send {
    fn on_safe_point<'a>(
        &'a mut self,
        engine: &'a mut Engine,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = anyhow::Result<()>> + Send + 'a>>;
}

struct NoopDaemonHook;
impl DaemonHook for NoopDaemonHook {
    fn on_safe_point<'a>(
        &'a mut self,
        _engine: &'a mut Engine,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = anyhow::Result<()>> + Send + 'a>> {
        Box::pin(async { Ok(()) })
    }
}

/// Advance `last_offset` after a watcher notification, resetting to `0` if
/// `field.jsonl` shrank below `last_offset` OR its bounded leading-line
/// fingerprint changed (e.g. `/clear`, truncation, or same-or-larger
/// `replace_events` rewrite) so `RpcPushEvent::FieldAppended` push
/// notifications never stall or seek into the middle of a replaced file.
fn poll_field_append_for_bridge(
    field_path: &std::path::Path,
    last_offset: &mut u64,
    last_first_line: &mut Vec<u8>,
) -> Option<(Vec<hadron_lattice::Event>, u64)> {
    let mut reset = false;
    let current_first_line = hadron_lattice::io::read_first_line_fingerprint(field_path).ok();
    if let Ok(meta) = std::fs::metadata(field_path) {
        if meta.len() < *last_offset {
            *last_offset = 0;
            reset = true;
        }
    }
    if let Some(ref cur_fp) = current_first_line {
        if !last_first_line.is_empty() && cur_fp != last_first_line {
            *last_offset = 0;
            reset = true;
        }
    }
    let (events, next_offset) = hadron_lattice::io::read_new(field_path, *last_offset).ok()?;
    if reset || next_offset != *last_offset || !events.is_empty() {
        *last_offset = next_offset;
        if let Some(cur_fp) = current_first_line {
            *last_first_line = cur_fp;
        } else {
            last_first_line.clear();
        }
        return Some((events, next_offset));
    }
    if last_first_line.is_empty() {
        if let Some(cur_fp) = current_first_line {
            *last_first_line = cur_fp;
        }
    }
    None
}

impl Engine {
    /// Run as a persistent daemon: process the field to quiescence, then sleep
    /// until the field changes (notify) or `SAFETY_POLL` elapses, then process
    /// again. Returns when `shutdown` observes `true`.
    ///
    /// 0-CPU class: the process is asleep in `select!` between wakes. notify is
    /// a latency optimization; the safety-poll arm is the liveness guarantee, so
    /// the daemon still progresses where inotify never fires (WSL2 `/mnt/c`) and
    /// never busy-spins if the watcher bridge dies.
    pub async fn serve(&mut self, shutdown: watch::Receiver<bool>) -> anyhow::Result<()> {
        let mut noop = NoopDaemonHook;
        self.serve_with_hooks(shutdown, SAFETY_POLL, &mut noop).await
    }

    /// Run as a persistent daemon with a configurable safety-poll interval and safe-point
    /// maintenance hook executed after each quiescence pass.
    pub async fn serve_with_hooks<H: DaemonHook + ?Sized>(
        &mut self,
        mut shutdown: watch::Receiver<bool>,
        safety_poll: Duration,
        hook: &mut H,
    ) -> anyhow::Result<()> {
        // Bridge the blocking notify watcher into an async change signal. A
        // bounded(1) channel coalesces bursts: one pending "something changed"
        // is all the loop needs.
        let (change_tx, mut change_rx) = tokio::sync::mpsc::channel::<()>(1);
        let field_path = self.field_path().to_path_buf();
        let hadron_dir = hadron_lattice::hadron_dir_of(self.field_path());
        let bus = crate::actor::bus::ActorBus::new(64);
        for card in self.roster() {
            let _ = bus.register_quark(card.id.as_str()).await;
        }
        let dispatcher = std::sync::Arc::new(
            crate::rpc_server::RpcDispatcher::new(bus.clone())
                .with_field_and_wake(self.field_path().to_path_buf(), change_tx.clone())
                .with_wake_notify(self.wake_notifier()),
        );
        self.set_rpc_dispatcher(std::sync::Arc::clone(&dispatcher));

        let bridge_shutdown = shutdown.clone();
        let bridge_change_tx = change_tx.clone();
        let bridge_wake_notify = self.wake_notifier();
        let bridge_dispatcher = std::sync::Arc::clone(&dispatcher);
        let bridge_field_path = field_path.clone();
        let bridge = tokio::task::spawn_blocking(move || {
            // If the watcher can't be created (e.g. dir missing), drop the
            // sender and let the daemon fall back to pure safety-polling.
            let watcher = match FieldWatcher::new(&bridge_field_path) {
                Ok(w) => w,
                Err(_) => return,
            };
            let mut last_offset = std::fs::metadata(&bridge_field_path)
                .map(|m| m.len())
                .unwrap_or(0);
            let mut last_first_line =
                hadron_lattice::io::read_first_line_fingerprint(&bridge_field_path)
                    .unwrap_or_default();
            while !*bridge_shutdown.borrow() && bridge_shutdown.has_changed().is_ok() {
                if watcher.wait(Duration::from_millis(200)) {
                    let _ = bridge_change_tx.try_send(());
                    bridge_wake_notify.notify_one();
                    if let Some((events, next_offset)) = poll_field_append_for_bridge(
                        &bridge_field_path,
                        &mut last_offset,
                        &mut last_first_line,
                    ) {
                        bridge_dispatcher.publish(
                            hadron_lattice::wire::RpcPushEvent::FieldAppended {
                                next_offset,
                                count: events.len(),
                            },
                        );
                    }
                }
            }
        });

        let live_dir = hadron_lattice::live::live_dir(&field_path);
        let gates_dir = hadron_lattice::live::gates_dir(&field_path);
        let live_dispatcher = std::sync::Arc::clone(&dispatcher);
        let mut live_shutdown = shutdown.clone();
        let live_watch_task = tokio::spawn(async move {
            let mut seen_live: std::collections::HashMap<String, std::time::SystemTime> =
                std::collections::HashMap::new();
            let mut seen_gates: std::collections::HashMap<String, std::time::SystemTime> =
                std::collections::HashMap::new();
            loop {
                tokio::select! {
                    res = live_shutdown.changed() => {
                        if res.is_err() || *live_shutdown.borrow() {
                            break;
                        }
                    }
                    _ = tokio::time::sleep(Duration::from_millis(75)) => {
                        let mut cur_live = std::collections::HashMap::new();
                        if let Ok(entries) = std::fs::read_dir(&live_dir) {
                            for entry in entries.flatten() {
                                let path = entry.path();
                                if path.extension().and_then(|e| e.to_str()) != Some("json") {
                                    continue;
                                }
                                let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
                                    continue;
                                };
                                if let Ok(mtime) = entry.metadata().and_then(|m| m.modified()) {
                                    let quark = stem.to_string();
                                    if seen_live.get(&quark) != Some(&mtime) {
                                        live_dispatcher.publish(
                                            hadron_lattice::wire::RpcPushEvent::LiveUpdated {
                                                quark: quark.clone(),
                                            },
                                        );
                                    }
                                    cur_live.insert(quark, mtime);
                                }
                            }
                        }
                        for removed_quark in seen_live.keys() {
                            if !cur_live.contains_key(removed_quark) {
                                live_dispatcher.publish(
                                    hadron_lattice::wire::RpcPushEvent::LiveUpdated {
                                        quark: removed_quark.clone(),
                                    },
                                );
                            }
                        }
                        seen_live = cur_live;

                        let mut cur_gates = std::collections::HashMap::new();
                        if let Ok(entries) = std::fs::read_dir(&gates_dir) {
                            for entry in entries.flatten() {
                                let path = entry.path();
                                if path.extension().and_then(|e| e.to_str()) != Some("json") {
                                    continue;
                                }
                                let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
                                    continue;
                                };
                                if let Ok(mtime) = entry.metadata().and_then(|m| m.modified()) {
                                    let key = stem.to_string();
                                    if seen_gates.get(&key) != Some(&mtime) {
                                        const MAX_GATE_ACTIVITY_BYTES: usize = 256 * 1024;
                                        let quark = hadron_lattice::json_store::read_bounded_utf8(
                                            &path,
                                            MAX_GATE_ACTIVITY_BYTES,
                                        )
                                        .ok()
                                        .and_then(|raw| serde_json::from_str::<hadron_lattice::Activity>(&raw).ok())
                                        .map(|a| a.quark.as_str().to_string())
                                        .unwrap_or_else(|| key.clone());
                                        live_dispatcher.publish(
                                            hadron_lattice::wire::RpcPushEvent::GateUpdated {
                                                quark,
                                                passed: None,
                                            },
                                        );
                                    }
                                    cur_gates.insert(key, mtime);
                                }
                            }
                        }
                        for removed_gate in seen_gates.keys() {
                            if !cur_gates.contains_key(removed_gate) {
                                live_dispatcher.publish(
                                    hadron_lattice::wire::RpcPushEvent::GateUpdated {
                                        quark: removed_gate.clone(),
                                        passed: None,
                                    },
                                );
                            }
                        }
                        seen_gates = cur_gates;
                    }
                }
            }
        });

        let rpc_server_task = match crate::rpc_server::RpcServer::bind_and_serve(&hadron_dir, std::sync::Arc::clone(&dispatcher), shutdown.clone()).await {
            Ok((addr, handle)) => {
                term::info(Source::Gluon, &format!("serving JSON-RPC on {addr} ({})", hadron_dir.display()));
                Some(handle)
            }
            Err(e) => {
                term::warn(Source::Gluon, &format!("unable to bind JSON-RPC server (continuing): {e:#}"));
                None
            }
        };

        // Once the change channel closes (bridge exited / watcher failed) we
        // stop selecting on it so a ready-`None` can't starve the sleep arm and
        // spin the loop. The safety-poll keeps the daemon live regardless.
        let mut change_open = true;
        loop {
            if *shutdown.borrow() {
                break;
            }

            let before = hadron_lattice::io::read_event_count(self.field_path()).unwrap_or(0);
            if let Err(e) = self.run_until_quiesce().await {
                term::error(Source::Gluon, &format!("excite error in daemon (continuing): {e:#}"));
                let events_after = hadron_lattice::io::read_event_count(self.field_path()).unwrap_or(0);
                if events_after == before {
                    let orch_exists = self.roster().iter().any(|c| c.flavor == hadron_lattice::Flavor::Orchestrator);
                    let body = if orch_exists {
                        format!("@{} Gluon excite error: {e:#}", crate::router::ORCHESTRATOR_ALIAS)
                    } else {
                        format!("Gluon excite error: {e:#}")
                    };
                    let _ = self
                        .append(
                            hadron_lattice::Event::new(
                                hadron_lattice::Actor::Gluon,
                                None,
                                hadron_lattice::Kind::Message { body },
                            )
                            .with_severity(hadron_lattice::Severity::Error),
                        )
                        .await;
                }
            }
            let after = hadron_lattice::io::read_event_count(self.field_path()).unwrap_or(0);
            if after > before {
                term::info(Source::Gluon, &format!("appended {} event(s) → {after} total", after - before));
                let next_offset = std::fs::metadata(self.field_path())
                    .map(|m| m.len())
                    .unwrap_or(0);
                dispatcher.publish(hadron_lattice::wire::RpcPushEvent::FieldAppended {
                    next_offset,
                    count: after - before,
                });
            }

            // Safe point maintenance hook
            if let Err(e) = hook.on_safe_point(self).await {
                term::warn(Source::Gluon, &format!("daemon safe-point maintenance error: {e:#}"));
            }

            // Keep RPC roster in sync with live team.json reloads.
            let roster_ids: std::collections::HashSet<String> = self
                .roster()
                .iter()
                .map(|c| c.id.as_str().to_string())
                .collect();
            for existing in bus.active_quarks().await {
                if !roster_ids.contains(&existing) {
                    bus.unregister_quark(&existing).await;
                }
            }
            let active: std::collections::HashSet<String> =
                bus.active_quarks().await.into_iter().collect();
            for id in &roster_ids {
                if !active.contains(id) {
                    let _ = bus.register_quark(id).await;
                }
            }

            tokio::select! {
                res = shutdown.changed() => {
                    if res.is_err() || *shutdown.borrow() {
                        break;
                    }
                }
                recv = change_rx.recv(), if change_open => {
                    if recv.is_none() {
                        change_open = false;
                    }
                }
                _ = tokio::time::sleep(safety_poll) => {}
            }
        }

        if let Err(e) = hadron_lattice::wire::remove_rpc_metadata(&hadron_dir) {
            term::warn(Source::Gluon, &format!("unable to clean up rpc metadata: {e:#}"));
        }
        let _ = live_watch_task.await;
        if let Some(task) = rpc_server_task {
            let _ = task.await;
        }
        let _ = bridge.await;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    use crate::field::{append_event, read_events};
    use crate::mock::MockQuark;
    use hadron_lattice::{Actor, Event, Flavor, Kind, QuarkId};
    use tempfile::tempdir;

    fn human_msg(to: &str, body: &str) -> Event {
        Event::new(
            Actor::Human,
            Some(QuarkId::new(to)),
            Kind::Message { body: body.into() },
        )
    }

    fn engine_with_quark(field: &Path, id: &str, reply: &str) -> Engine {
        let quark = MockQuark::repeating(QuarkId::new(id), Flavor::Orchestrator, reply);
        Engine::new(field.to_path_buf(), vec![Box::new(quark)], 8)
    }

    /// Poll the field for up to ~4s waiting for a `body` message to appear.
    async fn wait_for_message(field: &Path, body: &str) -> bool {
        for _ in 0..40 {
            tokio::time::sleep(Duration::from_millis(100)).await;
            let events = read_events(field).unwrap();
            if events
                .iter()
                .any(|e| matches!(&e.kind, Kind::Message { body: b } if b == body))
            {
                return true;
            }
        }
        false
    }

    /// Startup pass: a message already in the field is processed by the first
    /// `run_until_quiesce` before the daemon ever idles. (Does NOT exercise the
    /// wake path — see `daemon_wakes_from_idle_...` for that.)
    #[tokio::test]
    async fn daemon_processes_a_preexisting_message_on_startup() {
        let dir = tempdir().unwrap();
        let field = dir.path().join("field.jsonl");
        append_event(&field, &human_msg("agy", "hello")).unwrap();

        let mut engine = engine_with_quark(&field, "agy", "pong");
        let (tx, rx) = watch::channel(false);

        let handle = tokio::spawn(async move { engine.serve(rx).await });

        assert!(
            wait_for_message(&field, "pong").await,
            "daemon should have processed the pre-existing message and appended a reply"
        );

        tx.send(true).unwrap();
        let joined = tokio::time::timeout(Duration::from_secs(3), handle).await;
        assert!(joined.is_ok(), "serve() should return promptly after shutdown");
        joined.unwrap().unwrap().unwrap();
    }

    /// The headline Phase 4 behavior: the daemon idles at ~0% CPU on a quiesced
    /// field, and when an append arrives it wakes (notify, or the safety-poll
    /// floor) and processes it — no interaction, no restart.
    #[tokio::test]
    async fn daemon_wakes_from_idle_when_the_field_grows() {
        let dir = tempdir().unwrap();
        let field = dir.path().join("field.jsonl");
        // Start on an EMPTY field: the startup pass quiesces immediately, so the
        // daemon is genuinely idle in `select!` when the message lands.
        let mut engine = engine_with_quark(&field, "agy", "pong");
        let (tx, rx) = watch::channel(false);
        let handle = tokio::spawn(async move { engine.serve(rx).await });

        // Let it reach the idle select, THEN inject the message.
        tokio::time::sleep(Duration::from_millis(150)).await;
        append_event(&field, &human_msg("agy", "hello")).unwrap();

        assert!(
            wait_for_message(&field, "pong").await,
            "daemon should have woken from idle and processed the appended message"
        );

        tx.send(true).unwrap();
        let joined = tokio::time::timeout(Duration::from_secs(3), handle).await;
        assert!(joined.is_ok(), "serve() should return promptly after shutdown");
        joined.unwrap().unwrap().unwrap();
    }

    /// Even if the watcher bridge never starts (its parent dir doesn't exist, so
    /// `FieldWatcher::new` fails), the daemon must not busy-spin: the `change_open`
    /// guard drops the dead channel arm and the safety-poll carries the loop. It
    /// still shuts down promptly.
    #[tokio::test]
    async fn daemon_does_not_spin_when_the_watcher_bridge_dies() {
        // Nonexistent parent dir → FieldWatcher::new errs → bridge returns →
        // change_tx drops. run_until_quiesce reads a missing file as empty → quiesce.
        let field = Path::new("/nonexistent-hadron-dir-xyz/field.jsonl").to_path_buf();
        let mut engine = engine_with_quark(&field, "agy", "pong");
        let (tx, rx) = watch::channel(false);
        let handle = tokio::spawn(async move { engine.serve(rx).await });

        // Give the dead-channel path time to run several loop turns; if it spun,
        // this window would peg a core but still not hang the test.
        tokio::time::sleep(Duration::from_millis(200)).await;
        tx.send(true).unwrap();
        let joined = tokio::time::timeout(Duration::from_secs(3), handle).await;
        assert!(
            joined.is_ok(),
            "serve() should shut down promptly even with a dead watcher bridge"
        );
        joined.unwrap().unwrap().unwrap();
    }

    #[tokio::test]
    async fn daemon_shuts_down_promptly_when_idle() {
        let dir = tempdir().unwrap();
        let field = dir.path().join("field.jsonl");
        append_event(&field, &human_msg("agy", "hello")).unwrap();

        let mut engine = engine_with_quark(&field, "agy", "pong");
        let (tx, rx) = watch::channel(false);
        let handle = tokio::spawn(async move { engine.serve(rx).await });

        // Let it reach the idle select, then shut down.
        tokio::time::sleep(Duration::from_millis(200)).await;
        tx.send(true).unwrap();
        let joined = tokio::time::timeout(Duration::from_secs(3), handle).await;
        assert!(
            joined.is_ok(),
            "idle serve() should return promptly after shutdown"
        );
        joined.unwrap().unwrap().unwrap();
    }

    #[tokio::test]
    async fn daemon_pushes_field_appended_to_subscribed_rpc_client() {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

        let dir = tempdir().unwrap();
        let field = dir.path().join("field.jsonl");
        let mut engine = engine_with_quark(&field, "agy", "pong");
        let (tx, rx) = watch::channel(false);
        let handle = tokio::spawn(async move { engine.serve(rx).await });

        // Wait for gluon.rpc metadata to appear in hadron_dir_of(&field)
        let hadron_dir = hadron_lattice::hadron_dir_of(&field);
        let mut rpc_meta = None;
        for _ in 0..30 {
            if let Some(m) = hadron_lattice::wire::read_rpc_metadata(&hadron_dir) {
                rpc_meta = Some(m);
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let meta = rpc_meta.expect("daemon should publish gluon.rpc");

        let mut stream = tokio::net::TcpStream::connect(&meta.addr).await.unwrap();
        let (reader, mut writer) = stream.split();
        let mut buf_reader = BufReader::new(reader);

        let sub = hadron_lattice::wire::JsonRpcRequest::new(
            hadron_lattice::wire::DAEMON_SUBSCRIBE_METHOD,
            serde_json::json!({}),
        );
        writer
            .write_all(format!("{}\n", serde_json::to_string(&sub).unwrap()).as_bytes())
            .await
            .unwrap();
        writer.flush().await.unwrap();

        let mut ack_line = String::new();
        tokio::time::timeout(Duration::from_secs(2), buf_reader.read_line(&mut ack_line))
            .await
            .unwrap()
            .unwrap();
        let ack: hadron_lattice::wire::JsonRpcResponse =
            serde_json::from_str(ack_line.trim()).unwrap();
        assert_eq!(ack.result.unwrap()["subscribed"], true);

        // Append a message and verify a FieldAppended push notification arrives over TCP
        append_event(&field, &human_msg("agy", "ping")).unwrap();

        let mut push_line = String::new();
        tokio::time::timeout(Duration::from_secs(3), buf_reader.read_line(&mut push_line))
            .await
            .expect("daemon should push FieldAppended notification")
            .unwrap();
        let push_ev =
            hadron_lattice::wire::JsonRpcCodec::decode_push_event(&push_line).expect("decode push");
        assert!(matches!(
            push_ev,
            hadron_lattice::wire::RpcPushEvent::FieldAppended { next_offset, count }
                if next_offset > 0 && count >= 1
        ));

        drop(buf_reader);
        drop(stream);
        tx.send(true).unwrap();
        tokio::time::timeout(Duration::from_secs(3), handle)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
    }

    #[tokio::test]
    async fn daemon_swarm_turn_dispatch_appends_field_event_and_wakes_engine_from_idle() {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

        let dir = tempdir().unwrap();
        let field = dir.path().join("field.jsonl");
        let mut engine = engine_with_quark(&field, "agy", "dispatched-pong");
        let (tx, rx) = watch::channel(false);
        // Use a 60s safety poll so only wake_tx / wake_notify can wake the idle loop promptly.
        let handle = tokio::spawn(async move {
            let mut hook = NoopDaemonHook;
            engine
                .serve_with_hooks(rx, Duration::from_secs(60), &mut hook)
                .await
        });

        let hadron_dir = hadron_lattice::hadron_dir_of(&field);
        let mut rpc_meta = None;
        for _ in 0..30 {
            if let Some(m) = hadron_lattice::wire::read_rpc_metadata(&hadron_dir) {
                rpc_meta = Some(m);
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let meta = rpc_meta.expect("daemon should publish gluon.rpc");

        let mut stream = tokio::net::TcpStream::connect(&meta.addr).await.unwrap();
        let (reader, mut writer) = stream.split();
        let mut buf_reader = BufReader::new(reader);

        let req = hadron_lattice::wire::JsonRpcRequest::new(
            "swarm/turn/dispatch",
            serde_json::json!({
                "quark": "agy",
                "prompt": "run rpc dispatch task",
            }),
        );
        writer
            .write_all(format!("{}\n", serde_json::to_string(&req).unwrap()).as_bytes())
            .await
            .unwrap();
        writer.flush().await.unwrap();

        let mut resp_line = String::new();
        tokio::time::timeout(Duration::from_secs(2), buf_reader.read_line(&mut resp_line))
            .await
            .unwrap()
            .unwrap();
        let resp: hadron_lattice::wire::JsonRpcResponse =
            serde_json::from_str(resp_line.trim()).unwrap();
        assert!(resp.error.is_none(), "unexpected error: {:?}", resp.error);
        let result = resp.result.expect("dispatch result");
        assert_eq!(result["dispatched"], true);
        assert_eq!(result["quark"], "agy");
        let assignment_id = result["assignment_id"].as_str().unwrap().to_string();

        assert!(
            wait_for_message(&field, "dispatched-pong").await,
            "daemon should wake immediately and execute the dispatched turn"
        );

        let events = read_events(&field).unwrap();
        assert!(
            events.iter().any(|e| {
                e.id.to_string() == assignment_id
                    && e.from == Actor::Human
                    && e.to == Some(QuarkId::new("agy"))
                    && matches!(&e.kind, Kind::Message { body } if body == "run rpc dispatch task")
            }),
            "field.jsonl must contain the validated Kind::Message dispatch event: {events:?}"
        );

        drop(buf_reader);
        drop(stream);
        tx.send(true).unwrap();
        tokio::time::timeout(Duration::from_secs(3), handle)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
    }

    #[test]
    fn poll_field_append_for_bridge_resets_offset_after_truncation() {
        let dir = tempfile::tempdir().unwrap();
        let field = dir.path().join("field.jsonl");
        let e1 = Event::new(
            Actor::Human,
            None,
            Kind::Message { body: "first long message that makes the file bigger".into() },
        );
        let e2 = Event::new(
            Actor::Human,
            None,
            Kind::Message { body: "second long message that keeps the file big".into() },
        );
        hadron_lattice::io::append_events(&field, &[e1, e2]).unwrap();
        let mut offset = std::fs::metadata(&field).unwrap().len();
        let mut first_line =
            hadron_lattice::io::read_first_line_fingerprint(&field).unwrap_or_default();
        assert!(offset > 0);
        assert!(poll_field_append_for_bridge(&field, &mut offset, &mut first_line).is_none());

        // Truncate to empty (/clear): offset resets to 0 and notification fires.
        std::fs::OpenOptions::new()
            .write(true)
            .truncate(true)
            .open(&field)
            .unwrap();
        let (evs, next) = poll_field_append_for_bridge(&field, &mut offset, &mut first_line)
            .expect("truncation to 0 must reset and notify");
        assert!(evs.is_empty());
        assert_eq!(next, 0);
        assert_eq!(offset, 0);

        // Append a smaller event after a larger offset (truncate + append between polls).
        let big = Event::new(
            Actor::Human,
            None,
            Kind::Message { body: "x".repeat(400) },
        );
        hadron_lattice::io::append_event(&field, &big).unwrap();
        let (evs, next) = poll_field_append_for_bridge(&field, &mut offset, &mut first_line).unwrap();
        assert_eq!(evs.len(), 1);
        assert!(next > 400);

        std::fs::OpenOptions::new()
            .write(true)
            .truncate(true)
            .open(&field)
            .unwrap();
        let small = Event::new(
            Actor::Human,
            None,
            Kind::Message { body: "ok".into() },
        );
        hadron_lattice::io::append_event(&field, &small).unwrap();
        let small_len = std::fs::metadata(&field).unwrap().len();
        assert!(small_len < offset);
        let (evs, next) = poll_field_append_for_bridge(&field, &mut offset, &mut first_line)
            .expect("smaller rewritten file must reset offset and yield new event");
        assert_eq!(evs.len(), 1);
        assert_eq!(next, small_len);
        assert_eq!(offset, small_len);

        // Same-or-larger replace_events rewrite changes first_line fingerprint and must reset to 0.
        let replacement = Event::new(
            Actor::Human,
            None,
            Kind::Message { body: "y".repeat(600) },
        );
        hadron_lattice::io::replace_events(&field, &[replacement]).unwrap();
        let replaced_len = std::fs::metadata(&field).unwrap().len();
        assert!(replaced_len >= offset);
        let (evs, next) = poll_field_append_for_bridge(&field, &mut offset, &mut first_line)
            .expect("larger rewrite with new first_line must reset offset and yield new event");
        assert_eq!(evs.len(), 1);
        assert_eq!(next, replaced_len);
        assert_eq!(offset, replaced_len);
    }
}
