use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::broadcast;
use tokio::sync::mpsc::Sender;
use tokio::sync::Notify;
use crate::actor::bus::ActorBus;
use hadron_lattice::wire::{
    JsonRpcRequest, JsonRpcResponse, RpcPushEvent, DAEMON_SUBSCRIBE_METHOD,
};

pub const PUSH_CHANNEL_CAPACITY: usize = 256;

pub struct RpcDispatcher {
    actor_bus: ActorBus,
    field_path: Option<PathBuf>,
    wake_tx: Option<Sender<()>>,
    wake_notify: Option<Arc<Notify>>,
    push_tx: broadcast::Sender<RpcPushEvent>,
}

impl RpcDispatcher {
    pub fn new(actor_bus: ActorBus) -> Self {
        let (push_tx, _) = broadcast::channel(PUSH_CHANNEL_CAPACITY);
        Self {
            actor_bus,
            field_path: None,
            wake_tx: None,
            wake_notify: None,
            push_tx,
        }
    }

    pub fn with_field_and_wake(mut self, field_path: PathBuf, wake_tx: Sender<()>) -> Self {
        self.field_path = Some(field_path);
        self.wake_tx = Some(wake_tx);
        self
    }

    pub fn with_wake_notify(mut self, wake_notify: Arc<Notify>) -> Self {
        self.wake_notify = Some(wake_notify);
        self
    }

    /// Broadcast a push event to all active `"daemon/subscribe"` stream clients.
    pub fn publish(&self, event: RpcPushEvent) {
        if self.push_tx.receiver_count() > 0 {
            let _ = self.push_tx.send(event);
        }
    }

    /// Subscribe to server-pushed daemon events.
    pub fn subscribe(&self) -> broadcast::Receiver<RpcPushEvent> {
        self.push_tx.subscribe()
    }

    pub async fn dispatch(&self, request: JsonRpcRequest) -> JsonRpcResponse {
        match request.method.as_str() {
            DAEMON_SUBSCRIBE_METHOD => JsonRpcResponse::success(
                &request.id,
                serde_json::json!({
                    "subscribed": true,
                }),
            ),
            "engine/status" => {
                let quarks = self.actor_bus.active_quarks().await;
                let event_count = self.field_path.as_ref()
                    .and_then(|p| hadron_lattice::io::read_events(p).ok())
                    .map(|e| e.len())
                    .unwrap_or(0);
                JsonRpcResponse::success(
                    &request.id,
                    serde_json::json!({
                        "status": "running",
                        "active_quarks": quarks,
                        "engine": "hadron-gluon-headless",
                        "version": env!("CARGO_PKG_VERSION"),
                        "pid": std::process::id(),
                        "event_count": event_count,
                    }),
                )
            }
            "swarm/roster/list" => {
                let quarks = self.actor_bus.active_quarks().await;
                JsonRpcResponse::success(
                    &request.id,
                    serde_json::json!({
                        "quarks": quarks,
                    }),
                )
            }
            "daemon/wake" => {
                if let Some(ref tx) = self.wake_tx {
                    let _ = tx.try_send(());
                }
                if let Some(ref notify) = self.wake_notify {
                    notify.notify_one();
                }
                JsonRpcResponse::success(
                    &request.id,
                    serde_json::json!({
                        "woken": true,
                    }),
                )
            }
            "swarm/turn/dispatch" => {
                let quark = request
                    .params
                    .get("quark")
                    .and_then(|q| q.as_str())
                    .map(str::trim)
                    .unwrap_or("");
                if quark.is_empty() || quark.chars().any(|c| c.is_whitespace() || c.is_control()) {
                    return JsonRpcResponse::error(
                        &request.id,
                        -32602,
                        "Invalid 'quark' param: expected non-empty quark id without whitespace",
                        None,
                    );
                }
                let Some(prompt) = request.params.get("prompt").and_then(|p| p.as_str()) else {
                    return JsonRpcResponse::error(&request.id, -32602, "Missing 'prompt' param", None);
                };
                if prompt.trim().is_empty() {
                    return JsonRpcResponse::error(&request.id, -32602, "Empty 'prompt' param", None);
                }
                if !self.actor_bus.has_quark(quark).await {
                    return JsonRpcResponse::error(
                        &request.id,
                        -32602,
                        format!("Unknown or unseated quark '{quark}'"),
                        None,
                    );
                }
                let Some(field) = &self.field_path else {
                    return JsonRpcResponse::error(
                        &request.id,
                        -32000,
                        "No field_path configured on dispatcher",
                        None,
                    );
                };

                let event = hadron_lattice::Event::new(
                    hadron_lattice::Actor::Human,
                    Some(hadron_lattice::QuarkId::new(quark)),
                    hadron_lattice::Kind::Message {
                        body: prompt.to_string(),
                    },
                );
                let assignment_id = event.id.to_string();
                if let Err(e) = hadron_lattice::io::append_event(field, &event) {
                    return JsonRpcResponse::error(
                        &request.id,
                        -32000,
                        format!("Failed to append dispatch event to field: {e}"),
                        None,
                    );
                }

                if let Some(ref tx) = self.wake_tx {
                    let _ = tx.try_send(());
                }
                if let Some(ref notify) = self.wake_notify {
                    notify.notify_one();
                }

                JsonRpcResponse::success(
                    &request.id,
                    serde_json::json!({
                        "dispatched": true,
                        "assignment_id": assignment_id,
                        "event_id": assignment_id,
                        "quark": quark,
                    }),
                )
            }
            "field/poll" => {
                let field = match &self.field_path {
                    Some(f) => f.as_path(),
                    None => return JsonRpcResponse::error(&request.id, -32000, "No field_path configured on dispatcher", None),
                };
                let offset = request.params.get("offset").and_then(|o| o.as_u64()).unwrap_or(0);
                let count = request.params.get("count").and_then(|c| c.as_u64()).map(|c| c as usize);

                match hadron_lattice::io::read_new(field, offset) {
                    Ok((mut events, next_offset)) => {
                        let total_count = hadron_lattice::io::read_events(field).map(|e| e.len()).unwrap_or(0);
                        if let Some(limit) = count {
                            if limit < events.len() {
                                events.truncate(limit);
                            }
                        }
                        JsonRpcResponse::success(
                            &request.id,
                            serde_json::json!({
                                "events": events,
                                "next_offset": next_offset,
                                "total_count": total_count,
                            }),
                        )
                    }
                    Err(e) => JsonRpcResponse::error(&request.id, -32000, e.to_string(), None),
                }
            }
            _ => JsonRpcResponse::error(
                &request.id,
                -32601,
                format!("Method not found: {}", request.method),
                None,
            ),
        }
    }
}

