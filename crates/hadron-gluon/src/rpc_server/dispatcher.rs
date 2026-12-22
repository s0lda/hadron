use std::path::{Path, PathBuf};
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
                        "build_stamp": crate::adapter::prompt::daemon_build_stamp(),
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
                if let Err(reason) = check_quark_dispatch_eligibility(field, quark) {
                    return JsonRpcResponse::error(&request.id, -32000, reason, None);
                }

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

                match poll_field_page(field, offset, count) {
                    Ok((events, next_offset, total_hint)) => {
                        let total_count = match total_hint {
                            Some(total) => total,
                            None => match count_field_events(field) {
                                Ok(total) => total,
                                Err(e) => {
                                    return JsonRpcResponse::error(
                                        &request.id,
                                        -32000,
                                        e.to_string(),
                                        None,
                                    );
                                }
                            },
                        };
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
            "field/react" => {
                let Some(field) = &self.field_path else {
                    return JsonRpcResponse::error(
                        &request.id,
                        -32000,
                        "No field_path configured on dispatcher",
                        None,
                    );
                };
                let raw_quark = request
                    .params
                    .get("quark_id")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .unwrap_or("");
                let safe_id = match hadron_lattice::quark_state::sanitize_state_key(raw_quark) {
                    Ok(id) => id.to_string(),
                    Err(reason) => {
                        return JsonRpcResponse::error(&request.id, -32602, reason, None);
                    }
                };
                let target_event_id = request
                    .params
                    .get("target_event_id")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .unwrap_or("");
                let emoji = request
                    .params
                    .get("emoji")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let ev = match hadron_lattice::Event::new_reaction(
                    hadron_lattice::Actor::Quark(hadron_lattice::QuarkId::new(safe_id.clone())),
                    target_event_id,
                    emoji,
                ) {
                    Ok(ev) => ev,
                    Err(reason) => {
                        return JsonRpcResponse::error(&request.id, -32602, reason, None);
                    }
                };
                let event_id = ev.id.to_string();
                if let Err(e) = hadron_lattice::io::append_event(field, &ev) {
                    return JsonRpcResponse::error(
                        &request.id,
                        -32000,
                        format!("Failed to append reaction event to field: {e}"),
                        None,
                    );
                }
                // Strictly non-waking: never notify `wake_tx`/`wake_notify`, only publish
                // a push hint so subscribed Chamber UIs refresh immediately.
                let next_offset = std::fs::metadata(field).map(|m| m.len()).unwrap_or(0);
                self.publish(RpcPushEvent::FieldAppended {
                    next_offset,
                    count: 1,
                });
                JsonRpcResponse::success(
                    &request.id,
                    serde_json::json!({
                        "reacted": true,
                        "event_id": event_id,
                        "quark_id": safe_id,
                        "target_event_id": target_event_id,
                    }),
                )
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

/// Maximum bytes read from `field.jsonl` per `field/poll` RPC request (and max single line length).
pub(super) const MAX_FIELD_POLL_READ_BYTES: u64 = 8 * 1024 * 1024;

/// Count complete JSONL events in `field` by streaming one line at a time without
/// allocating a whole-file `Vec<Event>`. Returns `Ok(0)` when the file does not exist.
pub(super) fn count_field_events(field: &std::path::Path) -> std::io::Result<usize> {
    use std::io::{BufRead, BufReader, Read};

    let file = match std::fs::File::open(field) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(0),
        Err(e) => return Err(e),
    };
    let mut reader = BufReader::new(file);
    let mut line_bytes = Vec::new();
    let mut count = 0usize;
    loop {
        line_bytes.clear();
        let n = (&mut reader)
            .take(MAX_FIELD_POLL_READ_BYTES.saturating_add(1))
            .read_until(b'\n', &mut line_bytes)?;
        if n == 0 {
            break;
        }
        if line_bytes.len() as u64 > MAX_FIELD_POLL_READ_BYTES && !line_bytes.ends_with(b"\n") {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("field event line exceeds {MAX_FIELD_POLL_READ_BYTES} byte read cap"),
            ));
        }
        if !line_bytes.ends_with(b"\n") {
            break;
        }
        let Ok(raw) = std::str::from_utf8(&line_bytes) else {
            continue;
        };
        let text = raw.trim();
        if text.is_empty() {
            continue;
        }
        if serde_json::from_str::<hadron_lattice::Event>(text).is_ok() {
            count += 1;
        } else {
            let iter =
                serde_json::Deserializer::from_str(text).into_iter::<hadron_lattice::Event>();
            for item in iter {
                if item.is_ok() {
                    count += 1;
                }
            }
        }
    }
    Ok(count)
}

/// Read a page of complete events from `field` starting at byte `offset`, returning
/// `(events, next_offset, total_count_hint)`.
///
/// When `limit` or `MAX_FIELD_POLL_READ_BYTES` truncates the slice, `next_offset`
/// advances only to the byte offset immediately after the last returned complete event
/// so subsequent polls never skip unread events. When `offset == 0` and EOF was reached
/// within the read cap, `total_count_hint` is computed in the same pass to avoid a
/// redundant scan.
fn poll_field_page(
    field: &std::path::Path,
    offset: u64,
    limit: Option<usize>,
) -> std::io::Result<(Vec<hadron_lattice::Event>, u64, Option<usize>)> {
    poll_field_page_bounded(field, offset, limit, MAX_FIELD_POLL_READ_BYTES)
}

pub(super) fn poll_field_page_bounded(
    field: &std::path::Path,
    offset: u64,
    limit: Option<usize>,
    max_read_bytes: u64,
) -> std::io::Result<(Vec<hadron_lattice::Event>, u64, Option<usize>)> {
    use std::io::{Read, Seek, SeekFrom};

    let mut file = match std::fs::File::open(field) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Ok((Vec::new(), offset, Some(0)));
        }
        Err(e) => return Err(e),
    };
    file.seek(SeekFrom::Start(offset))?;
    let mut buf = Vec::new();
    file.take(max_read_bytes.saturating_add(1))
        .read_to_end(&mut buf)?;
    let hit_read_cap = buf.len() as u64 > max_read_bytes;
    if hit_read_cap {
        buf.truncate(max_read_bytes as usize);
    }

    let Some(last_nl) = buf.iter().rposition(|&b| b == b'\n') else {
        if hit_read_cap {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("field event line at offset {offset} exceeds {max_read_bytes} byte poll read cap"),
            ));
        }
        let total_hint = if offset == 0 { Some(0) } else { None };
        return Ok((Vec::new(), offset, total_hint));
    };
    let complete = &buf[..=last_nl];
    let mut events = Vec::new();
    let mut page_end = 0usize;
    let mut truncated = false;
    let mut total_in_slice = 0usize;

    let mut line_start = 0usize;
    while line_start <= last_nl {
        let Some(rel_nl) = complete[line_start..].iter().position(|&b| b == b'\n') else {
            break;
        };
        let line_end_excl = line_start + rel_nl;
        let next_line_start = line_end_excl + 1;
        let line = &complete[line_start..line_end_excl];

        if let Ok(raw) = std::str::from_utf8(line) {
            let trimmed_start_ws = raw.len() - raw.trim_start().len();
            let text = raw.trim();
            if !text.is_empty() {
                if let Ok(ev) = serde_json::from_str::<hadron_lattice::Event>(text) {
                    total_in_slice += 1;
                    if limit.is_none_or(|max| events.len() < max) {
                        events.push(ev);
                        page_end = next_line_start;
                    } else {
                        truncated = true;
                    }
                } else {
                    let mut iter = serde_json::Deserializer::from_str(text)
                        .into_iter::<hadron_lattice::Event>();
                    let mut line_truncated = false;
                    while let Some(Ok(ev)) = iter.next() {
                        total_in_slice += 1;
                        if limit.is_none_or(|max| events.len() < max) {
                            events.push(ev);
                            page_end = line_start + trimmed_start_ws + iter.byte_offset();
                        } else {
                            truncated = true;
                            line_truncated = true;
                        }
                    }
                    if !line_truncated && !truncated {
                        page_end = next_line_start;
                    }
                }
            }
        }

        line_start = next_line_start;
    }

    let next_offset = if limit == Some(0) {
        offset
    } else if truncated {
        offset + page_end as u64
    } else {
        offset + complete.len() as u64
    };
    let total_hint = if offset == 0 && !hit_read_cap {
        Some(total_in_slice)
    } else {
        None
    };

    Ok((events, next_offset, total_hint))
}

fn load_global_team(field: &Path) -> hadron_lattice::Team {
    #[cfg(not(test))]
    {
        let mut global = hadron_lattice::team_config_path()
            .map(|p| hadron_lattice::load_team(&p))
            .unwrap_or_default();
        hadron_lattice::merge_wsl_catalogue(&mut global, field);
        global
    }
    #[cfg(test)]
    {
        let _ = field;
        hadron_lattice::Team::default()
    }
}

pub(super) fn resolve_seat_with_global(
    repo_team: Option<&hadron_lattice::Team>,
    quark: &str,
    load_global: impl FnOnce() -> hadron_lattice::Team,
) -> (Option<hadron_lattice::Seat>, bool) {
    let override_disabled = repo_team.is_some_and(|repo| {
        repo.roster
            .iter()
            .any(|ov| ov.id.as_str() == quark && ov.enabled == Some(false))
    });
    let resolved = match repo_team {
        Some(repo) if !repo.roster.is_empty() => {
            let global = load_global();
            hadron_lattice::resolve_team(repo, &global)
        }
        Some(repo) if !repo.quarks.is_empty() => repo.clone(),
        _ => load_global(),
    };
    let seat = resolved
        .quarks
        .into_iter()
        .find(|seat| seat.id.as_str() == quark);
    (seat, override_disabled)
}

pub(super) fn check_quark_dispatch_eligibility_with_global(
    field: &Path,
    quark: &str,
    load_global: impl FnOnce() -> hadron_lattice::Team,
) -> Result<(), String> {
    let repo_team = hadron_lattice::repo_team_for_field(field).map(|p| hadron_lattice::load_team(&p));
    let (seat, override_disabled) =
        resolve_seat_with_global(repo_team.as_ref(), quark, load_global);
    if seat.as_ref().is_some_and(|s| !s.enabled) || (seat.is_none() && override_disabled) {
        return Err(format!("Quark '{quark}' is disabled"));
    }

    let quota_dir = hadron_lattice::quota::quota_dir(field);
    let now = chrono::Utc::now();
    if let Ok(store) = hadron_lattice::quota::load_cooldowns(&quota_dir) {
        if let Some(cooldown) = store.cooldowns.get(quark).filter(|entry| entry.is_active(now)) {
            let reason_suffix = if cooldown.reason.trim().is_empty() {
                String::new()
            } else {
                format!(": {}", cooldown.reason.trim())
            };
            if cooldown.sticky {
                return Err(format!(
                    "Quark '{quark}' is quota-depleted/benched (sticky until /unbench){reason_suffix}"
                ));
            }
            return Err(format!(
                "Quark '{quark}' is quota-depleted/benched until {}{}",
                cooldown.until.to_rfc3339(),
                reason_suffix
            ));
        }
    }

    let quark_id = hadron_lattice::QuarkId::new(quark);
    let buckets = hadron_lattice::quota::load(&quota_dir, &quark_id);
    let model = seat.as_ref().map(|s| s.model.as_str()).unwrap_or("");
    if let Some(bucket) = hadron_lattice::quota::depleted_bucket_for_model(&buckets, model, now) {
        let reset_suffix = bucket
            .reset_time
            .map(|t| format!(" (resets {})", t.to_rfc3339()))
            .unwrap_or_default();
        return Err(format!(
            "Quark '{quark}' is quota-depleted (bucket `{}` exhausted{reset_suffix})",
            bucket.key
        ));
    }

    Ok(())
}

fn check_quark_dispatch_eligibility(field: &Path, quark: &str) -> Result<(), String> {
    check_quark_dispatch_eligibility_with_global(field, quark, || load_global_team(field))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dispatch_eligibility_blocks_sticky_cooldown_even_with_past_until() {
        let dir = tempfile::tempdir().unwrap();
        let hadron_dir = dir.path().join(".hadron");
        std::fs::create_dir_all(&hadron_dir).unwrap();
        let field = hadron_dir.join("field.jsonl");
        std::fs::write(&field, "").unwrap();

        let mut team = hadron_lattice::Team::default();
        team.quarks.push(hadron_lattice::Seat::cli(
            hadron_lattice::QuarkId::new("cli-agy-2"),
            "agy",
            "claude-opus-4-6-high",
            hadron_lattice::Flavor::Worker,
        ));
        let quota_dir = hadron_lattice::quota::quota_dir(&field);
        hadron_lattice::quota::set_sticky_cooldown(
            &quota_dir,
            &hadron_lattice::QuarkId::new("cli-agy-2"),
            "credits exhausted",
        )
        .unwrap();

        let err = check_quark_dispatch_eligibility_with_global(&field, "cli-agy-2", || team)
            .expect_err("sticky cooldown must reject dispatch");
        assert!(err.contains("sticky until /unbench"), "got: {err}");
        assert!(err.contains("credits exhausted"), "got: {err}");
    }
}

