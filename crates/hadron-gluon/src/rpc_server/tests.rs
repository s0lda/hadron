use std::sync::Arc;
use super::dispatcher::*;
use super::server::RpcServer;
use crate::actor::bus::ActorBus;
use hadron_lattice::wire::*;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::{mpsc, watch};

#[tokio::test]
async fn test_rpc_dispatcher_engine_status_and_roster() {
    let bus = ActorBus::new(16);
    bus.register_quark("orchestrator").await.unwrap();
    bus.register_quark("agy").await.unwrap();

    let dispatcher = RpcDispatcher::new(bus);

    // Call engine/status
    let req = JsonRpcRequest::new("engine/status", serde_json::json!({}));
    let res = dispatcher.dispatch(req).await;
    assert!(res.error.is_none());
    let result = res.result.expect("status result");
    assert_eq!(result["status"], "running");
    assert_eq!(result["active_quarks"].as_array().unwrap().len(), 2);
    assert_eq!(result["event_count"], 0);
    assert_eq!(
        result["build_stamp"].as_str(),
        Some(crate::adapter::prompt::daemon_build_stamp().as_str())
    );

    // Call unknown method
    let bad_req = JsonRpcRequest::new("invalid/method", serde_json::json!({}));
    let bad_res = dispatcher.dispatch(bad_req).await;
    assert!(bad_res.error.is_some());
    assert_eq!(bad_res.error.unwrap().code, -32601); // Method not found
}

#[tokio::test]
async fn test_rpc_dispatcher_wake_and_poll() {
    let bus = ActorBus::new(16);
    let tmp = tempfile::tempdir().unwrap();
    let field_path = tmp.path().join("field.jsonl");

    let ev1 = hadron_lattice::Event::new(
        hadron_lattice::Actor::Human,
        None,
        hadron_lattice::Kind::Message { body: "hello 1".into() },
    );
    hadron_lattice::io::append_event(&field_path, &ev1).unwrap();

    let (wake_tx, mut wake_rx) = mpsc::channel(1);
    let dispatcher = RpcDispatcher::new(bus).with_field_and_wake(field_path.clone(), wake_tx);

    // Test daemon/wake
    let wake_req = JsonRpcRequest::new("daemon/wake", serde_json::json!({}));
    let wake_res = dispatcher.dispatch(wake_req).await;
    assert!(wake_res.error.is_none());
    assert_eq!(wake_res.result.unwrap()["woken"], true);
    assert!(wake_rx.try_recv().is_ok());

    // Test field/poll
    let poll_req = JsonRpcRequest::new("field/poll", serde_json::json!({ "offset": 0 }));
    let poll_res = dispatcher.dispatch(poll_req).await;
    assert!(poll_res.error.is_none());
    let poll_result = poll_res.result.unwrap();
    assert_eq!(poll_result["total_count"], 1);
    let events = poll_result["events"].as_array().unwrap();
    assert_eq!(events.len(), 1);
    let next_off = poll_result["next_offset"].as_u64().unwrap();
    assert!(next_off > 0);

    // Poll at next_offset should yield 0 new events
    let poll2_req = JsonRpcRequest::new("field/poll", serde_json::json!({ "offset": next_off }));
    let poll2_res = dispatcher.dispatch(poll2_req).await;
    assert_eq!(poll2_res.result.unwrap()["events"].as_array().unwrap().len(), 0);
}

#[tokio::test]
async fn test_rpc_dispatcher_field_poll_count_pagination_preserves_unread_events() {
    let bus = ActorBus::new(16);
    let tmp = tempfile::tempdir().unwrap();
    let field_path = tmp.path().join("field.jsonl");

    let ev1 = hadron_lattice::Event::new(
        hadron_lattice::Actor::Human,
        None,
        hadron_lattice::Kind::Message { body: "msg 1".into() },
    );
    let ev2 = hadron_lattice::Event::new(
        hadron_lattice::Actor::Human,
        None,
        hadron_lattice::Kind::Message { body: "msg 2".into() },
    );
    let ev3 = hadron_lattice::Event::new(
        hadron_lattice::Actor::Human,
        None,
        hadron_lattice::Kind::Message { body: "msg 3".into() },
    );
    hadron_lattice::io::append_events(&field_path, &[ev1.clone(), ev2.clone(), ev3.clone()]).unwrap();

    let dispatcher = RpcDispatcher::new(bus).with_field_and_wake(field_path, mpsc::channel(1).0);

    // count=0 returns no events and does not advance offset
    let p0 = dispatcher
        .dispatch(JsonRpcRequest::new(
            "field/poll",
            serde_json::json!({ "offset": 0, "count": 0 }),
        ))
        .await
        .result
        .unwrap();
    assert_eq!(p0["events"].as_array().unwrap().len(), 0);
    assert_eq!(p0["next_offset"], 0);
    assert_eq!(p0["total_count"], 3);

    // Page 1: count=2 returns [ev1, ev2] and advances only past ev2
    let p1 = dispatcher
        .dispatch(JsonRpcRequest::new(
            "field/poll",
            serde_json::json!({ "offset": 0, "count": 2 }),
        ))
        .await
        .result
        .unwrap();
    let p1_events: Vec<hadron_lattice::Event> =
        serde_json::from_value(p1["events"].clone()).unwrap();
    assert_eq!(p1_events, vec![ev1, ev2]);
    assert_eq!(p1["total_count"], 3);
    let off1 = p1["next_offset"].as_u64().unwrap();
    assert!(off1 > 0);

    // Page 2: count=2 from off1 returns [ev3] without skipping
    let p2 = dispatcher
        .dispatch(JsonRpcRequest::new(
            "field/poll",
            serde_json::json!({ "offset": off1, "count": 2 }),
        ))
        .await
        .result
        .unwrap();
    let p2_events: Vec<hadron_lattice::Event> =
        serde_json::from_value(p2["events"].clone()).unwrap();
    assert_eq!(p2_events, vec![ev3]);
    assert_eq!(p2["total_count"], 3);
    let off2 = p2["next_offset"].as_u64().unwrap();
    assert!(off2 > off1);

    // Page 3: at EOF returns empty
    let p3 = dispatcher
        .dispatch(JsonRpcRequest::new(
            "field/poll",
            serde_json::json!({ "offset": off2, "count": 2 }),
        ))
        .await
        .result
        .unwrap();
    assert_eq!(p3["events"].as_array().unwrap().len(), 0);
    assert_eq!(p3["next_offset"], off2);
    assert_eq!(p3["total_count"], 3);
}

#[tokio::test]
async fn test_rpc_dispatcher_swarm_turn_dispatch_appends_and_wakes() {
    let bus = ActorBus::new(16);
    bus.register_quark("agy").await.unwrap();

    let tmp = tempfile::tempdir().unwrap();
    let field_path = tmp.path().join("field.jsonl");
    let (wake_tx, mut wake_rx) = mpsc::channel(4);
    let wake_notify = Arc::new(tokio::sync::Notify::new());
    let notified = wake_notify.notified();

    let dispatcher = RpcDispatcher::new(bus)
        .with_field_and_wake(field_path.clone(), wake_tx)
        .with_wake_notify(Arc::clone(&wake_notify));

    let req = JsonRpcRequest::new(
        "swarm/turn/dispatch",
        serde_json::json!({
            "quark": "agy",
            "prompt": "inspect dispatch path",
        }),
    );
    let res = dispatcher.dispatch(req).await;
    assert!(res.error.is_none(), "unexpected error: {:?}", res.error);
    let result = res.result.unwrap();
    assert_eq!(result["dispatched"], true);
    assert_eq!(result["quark"], "agy");
    let event_id = result["assignment_id"].as_str().unwrap();
    assert_eq!(result["event_id"].as_str().unwrap(), event_id);

    // Both wake_tx and wake_notify must fire.
    assert!(wake_rx.try_recv().is_ok());
    tokio::time::timeout(std::time::Duration::from_millis(200), notified)
        .await
        .expect("wake_notify should fire");

    let events = hadron_lattice::io::read_events(&field_path).unwrap();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].id.to_string(), event_id);
    assert_eq!(events[0].from, hadron_lattice::Actor::Human);
    assert_eq!(events[0].to, Some(hadron_lattice::QuarkId::new("agy")));
    assert_eq!(
        events[0].kind,
        hadron_lattice::Kind::Message {
            body: "inspect dispatch path".to_string(),
        }
    );
}

#[tokio::test]
async fn test_rpc_dispatcher_swarm_turn_dispatch_rejects_invalid_params() {
    let bus = ActorBus::new(16);
    bus.register_quark("agy").await.unwrap();

    let tmp = tempfile::tempdir().unwrap();
    let field_path = tmp.path().join("field.jsonl");
    let (wake_tx, mut wake_rx) = mpsc::channel(4);
    let dispatcher = RpcDispatcher::new(bus).with_field_and_wake(field_path.clone(), wake_tx);

    for (label, params, expected_code) in [
        ("empty quark", serde_json::json!({"quark": "  ", "prompt": "hi"}), -32602),
        ("whitespace in quark", serde_json::json!({"quark": "a b", "prompt": "hi"}), -32602),
        ("missing prompt", serde_json::json!({"quark": "agy"}), -32602),
        ("empty prompt", serde_json::json!({"quark": "agy", "prompt": "   \n"}), -32602),
        ("unknown quark", serde_json::json!({"quark": "ghost", "prompt": "hi"}), -32602),
    ] {
        let req = JsonRpcRequest::new("swarm/turn/dispatch", params);
        let res = dispatcher.dispatch(req).await;
        assert_eq!(
            res.error.as_ref().map(|e| e.code),
            Some(expected_code),
            "{label}: got {res:?}"
        );
    }

    assert!(wake_rx.try_recv().is_err(), "rejected requests must not wake daemon");
    assert!(hadron_lattice::io::read_events(&field_path).unwrap().is_empty());

    // Missing field_path returns -32000.
    let bus2 = ActorBus::new(16);
    bus2.register_quark("agy").await.unwrap();
    let no_field_disp = RpcDispatcher::new(bus2);
    let res = no_field_disp
        .dispatch(JsonRpcRequest::new(
            "swarm/turn/dispatch",
            serde_json::json!({"quark": "agy", "prompt": "hi"}),
        ))
        .await;
    assert_eq!(res.error.as_ref().map(|e| e.code), Some(-32000));
}

#[tokio::test]
async fn test_rpc_dispatcher_swarm_turn_dispatch_rejects_disabled_seat() {
    let bus = ActorBus::new(16);
    bus.register_quark("agy").await.unwrap();

    let tmp = tempfile::tempdir().unwrap();
    let hadron_dir = tmp.path().join(".hadron");
    std::fs::create_dir_all(&hadron_dir).unwrap();
    let field_path = hadron_dir.join("field.jsonl");

    let mut seat = hadron_lattice::Seat::cli(
        hadron_lattice::QuarkId::new("agy"),
        "agy",
        "gemini-4-carbon-medium",
        hadron_lattice::Flavor::Worker,
    );
    seat.enabled = false;
    let mut team = hadron_lattice::Team::default();
    team.quarks.push(seat);
    hadron_lattice::save_team(&hadron_dir.join("team.json"), &team).unwrap();

    let (wake_tx, mut wake_rx) = mpsc::channel(4);
    let dispatcher = RpcDispatcher::new(bus).with_field_and_wake(field_path.clone(), wake_tx);

    let res = dispatcher
        .dispatch(JsonRpcRequest::new(
            "swarm/turn/dispatch",
            serde_json::json!({ "quark": "agy", "prompt": "do work" }),
        ))
        .await;
    let err = res.error.expect("disabled seat must return JSON-RPC error");
    assert_eq!(err.code, -32000);
    assert!(err.message.contains("disabled"), "unexpected error: {}", err.message);
    assert!(wake_rx.try_recv().is_err(), "disabled rejection must not wake daemon");
    assert!(!field_path.exists() || hadron_lattice::io::read_events(&field_path).unwrap().is_empty());
}

#[tokio::test]
async fn test_rpc_dispatcher_swarm_turn_dispatch_rejects_cooldown_and_quota_depleted_seat() {
    let bus = ActorBus::new(16);
    bus.register_quark("agy").await.unwrap();
    bus.register_quark("claude").await.unwrap();

    let tmp = tempfile::tempdir().unwrap();
    let hadron_dir = tmp.path().join(".hadron");
    std::fs::create_dir_all(&hadron_dir).unwrap();
    let field_path = hadron_dir.join("field.jsonl");

    let mut team = hadron_lattice::Team::default();
    team.quarks.push(hadron_lattice::Seat::cli(
        hadron_lattice::QuarkId::new("agy"),
        "agy",
        "gemini-4-carbon-medium",
        hadron_lattice::Flavor::Worker,
    ));
    team.quarks.push(hadron_lattice::Seat::cli(
        hadron_lattice::QuarkId::new("claude"),
        "claude",
        "claude-opus-4-6",
        hadron_lattice::Flavor::Worker,
    ));
    hadron_lattice::save_team(&hadron_dir.join("team.json"), &team).unwrap();

    let quota_dir = hadron_lattice::quota::quota_dir(&field_path);
    let future = chrono::Utc::now() + chrono::Duration::hours(2);
    // 1. Active cooldown on `agy`
    hadron_lattice::quota::set_cooldown(
        &quota_dir,
        &hadron_lattice::QuarkId::new("agy"),
        future,
        "manual bench",
    )
    .unwrap();
    // 2. Depleted live quota bucket on `claude` matching its model family
    hadron_lattice::quota::save(
        &quota_dir,
        &hadron_lattice::QuarkId::new("claude"),
        &[hadron_lattice::QuotaBucket {
            key: "claude-five_hour".to_string(),
            remaining_fraction: 0.0,
            reset_time: Some(future),
        }],
    )
    .unwrap();

    let (wake_tx, mut wake_rx) = mpsc::channel(4);
    let dispatcher = RpcDispatcher::new(bus).with_field_and_wake(field_path.clone(), wake_tx);

    let agy_res = dispatcher
        .dispatch(JsonRpcRequest::new(
            "swarm/turn/dispatch",
            serde_json::json!({ "quark": "agy", "prompt": "do work" }),
        ))
        .await;
    let agy_err = agy_res.error.expect("cooldown seat must return JSON-RPC error");
    assert_eq!(agy_err.code, -32000);
    assert!(
        agy_err.message.contains("manual bench") || agy_err.message.contains("depleted"),
        "unexpected error: {}",
        agy_err.message
    );

    let claude_res = dispatcher
        .dispatch(JsonRpcRequest::new(
            "swarm/turn/dispatch",
            serde_json::json!({ "quark": "claude", "prompt": "do work" }),
        ))
        .await;
    let claude_err = claude_res.error.expect("quota-depleted seat must return JSON-RPC error");
    assert_eq!(claude_err.code, -32000);
    assert!(
        claude_err.message.contains("claude-five_hour"),
        "unexpected error: {}",
        claude_err.message
    );

    assert!(wake_rx.try_recv().is_err(), "depleted rejections must not wake daemon");
    assert!(!field_path.exists() || hadron_lattice::io::read_events(&field_path).unwrap().is_empty());
}

#[test]
fn test_empty_repo_team_falls_back_to_global_for_disabled_and_model_scoping() {
    let tmp = tempfile::tempdir().unwrap();
    let hadron_dir = tmp.path().join(".hadron");
    std::fs::create_dir_all(&hadron_dir).unwrap();
    let field_path = hadron_dir.join("field.jsonl");

    // Empty repo `.hadron/team.json` (both `roster` and `quarks` empty).
    let empty_repo = hadron_lattice::Team::default();
    hadron_lattice::save_team(&hadron_dir.join("team.json"), &empty_repo).unwrap();

    let mut disabled_seat = hadron_lattice::Seat::cli(
        hadron_lattice::QuarkId::new("disabled-global"),
        "agy",
        "gemini-4-carbon-medium",
        hadron_lattice::Flavor::Worker,
    );
    disabled_seat.enabled = false;
    let enabled_agy = hadron_lattice::Seat::cli(
        hadron_lattice::QuarkId::new("agy"),
        "agy",
        "gemini-4-carbon-medium",
        hadron_lattice::Flavor::Worker,
    );
    let mut global_team = hadron_lattice::Team::default();
    global_team.quarks.push(disabled_seat);
    global_team.quarks.push(enabled_agy);

    // `resolve_seat_with_global` falls back to global catalogue when repo team has empty roster & quarks.
    let (resolved_disabled, override_disabled) =
        resolve_seat_with_global(Some(&empty_repo), "disabled-global", || global_team.clone());
    assert!(!override_disabled);
    assert_eq!(resolved_disabled.as_ref().map(|s| s.enabled), Some(false));

    let (resolved_agy, _) =
        resolve_seat_with_global(Some(&empty_repo), "agy", || global_team.clone());
    assert_eq!(
        resolved_agy.as_ref().map(|s| s.model.as_str()),
        Some("gemini-4-carbon-medium")
    );

    // 1. Global `enabled = false` must still reject dispatch when repo `team.json` is empty.
    let disabled_err = check_quark_dispatch_eligibility_with_global(
        &field_path,
        "disabled-global",
        || global_team.clone(),
    )
    .expect_err("globally disabled seat must be rejected");
    assert!(
        disabled_err.contains("disabled"),
        "unexpected disabled error: {disabled_err}"
    );

    // 2. Global `seat.model` family scoping prevents false-positive rejection from an unrelated
    //    depleted family bucket (`3p-weekly` at 0.0 when `gemini-5h` is healthy at 0.8).
    let quota_dir = hadron_lattice::quota::quota_dir(&field_path);
    let future = chrono::Utc::now() + chrono::Duration::hours(2);
    hadron_lattice::quota::save(
        &quota_dir,
        &hadron_lattice::QuarkId::new("agy"),
        &[
            hadron_lattice::QuotaBucket {
                key: "3p-weekly".to_string(),
                remaining_fraction: 0.0,
                reset_time: Some(future),
            },
            hadron_lattice::QuotaBucket {
                key: "gemini-5h".to_string(),
                remaining_fraction: 0.8,
                reset_time: Some(future),
            },
        ],
    )
    .unwrap();

    check_quark_dispatch_eligibility_with_global(&field_path, "agy", || global_team.clone())
        .expect("unrelated model family bucket must not falsely block healthy global seat");

    // 3. Matching model-family bucket still rejects dispatch.
    hadron_lattice::quota::save(
        &quota_dir,
        &hadron_lattice::QuarkId::new("agy"),
        &[hadron_lattice::QuotaBucket {
            key: "gemini-5h".to_string(),
            remaining_fraction: 0.0,
            reset_time: Some(future),
        }],
    )
    .unwrap();
    let depleted_err =
        check_quark_dispatch_eligibility_with_global(&field_path, "agy", || global_team.clone())
            .expect_err("matching model family bucket must reject dispatch");
    assert!(
        depleted_err.contains("gemini-5h"),
        "unexpected depleted error: {depleted_err}"
    );
}

#[tokio::test]
async fn test_rpc_server_live_tcp_loopback() {
    let bus = ActorBus::new(16);
    bus.register_quark("orchestrator").await.unwrap();

    let tmp = tempfile::tempdir().unwrap();
    let field_dir = tmp.path().to_path_buf();
    let field_path = field_dir.join("field.jsonl");
    let (wake_tx, mut wake_rx) = mpsc::channel(1);

    let dispatcher = Arc::new(RpcDispatcher::new(bus).with_field_and_wake(field_path, wake_tx));
    let (shutdown_tx, shutdown_rx) = watch::channel(false);

    let (addr, server_handle) = RpcServer::bind_and_serve(&field_dir, dispatcher, shutdown_rx)
        .await
        .expect("bind_and_serve");

    // Verify gluon.rpc metadata file written
    let meta = read_rpc_metadata(&field_dir).expect("metadata should exist");
    assert_eq!(meta.addr, addr.to_string());
    assert_eq!(meta.pid, std::process::id());

    // Connect via TCP client
    let mut stream = tokio::net::TcpStream::connect(addr).await.expect("connect");
    let (reader, mut writer) = stream.split();
    let mut buf_reader = BufReader::new(reader);

    // Send engine/status request
    let req = JsonRpcRequest::new("engine/status", serde_json::json!({}));
    let req_line = format!("{}\n", serde_json::to_string(&req).unwrap());
    writer.write_all(req_line.as_bytes()).await.unwrap();

    let mut response_line = String::new();
    buf_reader.read_line(&mut response_line).await.unwrap();
    let res: JsonRpcResponse = serde_json::from_str(response_line.trim()).unwrap();
    assert_eq!(res.id, req.id);
    assert_eq!(res.result.unwrap()["status"], "running");

    // Send daemon/wake request
    let wake_req = JsonRpcRequest::new("daemon/wake", serde_json::json!({}));
    let wake_line = format!("{}\n", serde_json::to_string(&wake_req).unwrap());
    writer.write_all(wake_line.as_bytes()).await.unwrap();

    response_line.clear();
    buf_reader.read_line(&mut response_line).await.unwrap();
    let wake_res: JsonRpcResponse = serde_json::from_str(response_line.trim()).unwrap();
    assert_eq!(wake_res.id, wake_req.id);
    assert_eq!(wake_res.result.unwrap()["woken"], true);
    assert!(wake_rx.try_recv().is_ok());

    // Trigger shutdown
    shutdown_tx.send(true).unwrap();
    let _ = server_handle.await;

    // Verify metadata removed
    assert!(read_rpc_metadata(&field_dir).is_none());
}

#[tokio::test]
async fn test_rpc_server_daemon_subscribe_push_stream_and_disconnect() {
    let bus = ActorBus::new(16);
    bus.register_quark("orchestrator").await.unwrap();

    let tmp = tempfile::tempdir().unwrap();
    let field_dir = tmp.path().to_path_buf();
    let field_path = field_dir.join("field.jsonl");
    let (wake_tx, _wake_rx) = mpsc::channel(4);

    let dispatcher = Arc::new(RpcDispatcher::new(bus).with_field_and_wake(field_path, wake_tx));
    let (shutdown_tx, shutdown_rx) = watch::channel(false);

    let (addr, server_handle) =
        RpcServer::bind_and_serve(&field_dir, Arc::clone(&dispatcher), shutdown_rx)
            .await
            .expect("bind_and_serve");

    let mut stream = tokio::net::TcpStream::connect(addr).await.expect("connect");
    let (reader, mut writer) = stream.split();
    let mut buf_reader = BufReader::new(reader);

    // 1. Send daemon/subscribe request and verify initial success ack
    let sub_req = JsonRpcRequest::new(DAEMON_SUBSCRIBE_METHOD, serde_json::json!({}));
    let sub_line = format!("{}\n", serde_json::to_string(&sub_req).unwrap());
    writer.write_all(sub_line.as_bytes()).await.unwrap();
    writer.flush().await.unwrap();

    let mut line = String::new();
    tokio::time::timeout(
        std::time::Duration::from_secs(2),
        buf_reader.read_line(&mut line),
    )
    .await
    .expect("subscribe ack timeout")
    .expect("read subscribe ack");
    let ack: JsonRpcResponse = serde_json::from_str(line.trim()).unwrap();
    assert_eq!(ack.id, sub_req.id);
    assert_eq!(ack.result.unwrap()["subscribed"], true);

    // 2. Publish push events on dispatcher and verify NDJSON notifications arrive immediately
    let pushed = vec![
        RpcPushEvent::FieldAppended {
            next_offset: 512,
            count: 2,
        },
        RpcPushEvent::LiveUpdated {
            quark: "acp-agy".to_string(),
        },
        RpcPushEvent::GateUpdated {
            quark: "cli-agy-2".to_string(),
            passed: Some(false),
        },
    ];
    for ev in &pushed {
        dispatcher.publish(ev.clone());
    }

    for expected in &pushed {
        line.clear();
        tokio::time::timeout(
            std::time::Duration::from_secs(2),
            buf_reader.read_line(&mut line),
        )
        .await
        .expect("push event timeout")
        .expect("read push event");
        let decoded = JsonRpcCodec::decode_push_event(&line).expect("decode daemon/event");
        assert_eq!(&decoded, expected);
    }

    // 3. Clean client disconnect must not break subsequent publishes or server shutdown
    drop(buf_reader);
    drop(stream);
    tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    dispatcher.publish(RpcPushEvent::FieldAppended {
        next_offset: 1024,
        count: 1,
    });

    shutdown_tx.send(true).unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(2), server_handle)
        .await
        .expect("server shutdown timeout")
        .expect("server join");
}

#[test]
fn test_poll_field_page_bounded_paginates_across_cap_and_rejects_oversized_line() {
    let tmp = tempfile::tempdir().unwrap();
    let field_path = tmp.path().join("field.jsonl");

    let ev1 = hadron_lattice::Event::new(
        hadron_lattice::Actor::Human,
        None,
        hadron_lattice::Kind::Message { body: "alpha payload 1".into() },
    );
    let ev2 = hadron_lattice::Event::new(
        hadron_lattice::Actor::Human,
        None,
        hadron_lattice::Kind::Message { body: "beta payload 2".into() },
    );
    let ev3 = hadron_lattice::Event::new(
        hadron_lattice::Actor::Human,
        None,
        hadron_lattice::Kind::Message { body: "gamma payload 3".into() },
    );
    hadron_lattice::io::append_events(&field_path, &[ev1.clone(), ev2.clone(), ev3.clone()]).unwrap();

    let line1_len = serde_json::to_string(&ev1).unwrap().len() as u64 + 1;
    let line2_len = serde_json::to_string(&ev2).unwrap().len() as u64 + 1;
    // Cap fits ev1 and part of ev2, forcing pagination across the cap boundary.
    let cap = line1_len + (line2_len / 2);

    let (p1, off1, hint1) = poll_field_page_bounded(&field_path, 0, None, cap).unwrap();
    assert_eq!(p1.len(), 1);
    assert_eq!(p1[0].id, ev1.id);
    assert_eq!(off1, line1_len);
    assert_eq!(hint1, None, "cap-truncated page must not claim total_count");

    let (p2, off2, hint2) = poll_field_page_bounded(&field_path, off1, None, cap).unwrap();
    assert_eq!(p2.len(), 1);
    assert_eq!(p2[0].id, ev2.id);
    assert_eq!(off2, line1_len + line2_len);
    assert_eq!(hint2, None);

    let (p3, off3, hint3) = poll_field_page_bounded(&field_path, off2, None, cap).unwrap();
    assert_eq!(p3.len(), 1);
    assert_eq!(p3[0].id, ev3.id);
    assert!(off3 > off2);
    assert_eq!(hint3, None);

    // A single event line exceeding the cap returns InvalidData instead of looping at offset 0.
    let err = poll_field_page_bounded(&field_path, 0, None, line1_len - 5).unwrap_err();
    assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);
    assert!(err.to_string().contains("exceeds"), "got: {err}");
}

#[tokio::test]
async fn test_count_field_events_parity_missing_and_error_propagation() {
    let tmp = tempfile::tempdir().unwrap();
    let missing = tmp.path().join("missing.jsonl");
    assert_eq!(count_field_events(&missing).unwrap(), 0);

    let field_path = tmp.path().join("field.jsonl");
    let ev1 = hadron_lattice::Event::new(
        hadron_lattice::Actor::Human,
        None,
        hadron_lattice::Kind::Message { body: "one".into() },
    );
    let ev2 = hadron_lattice::Event::new(
        hadron_lattice::Actor::Human,
        None,
        hadron_lattice::Kind::Message { body: "two".into() },
    );
    let ev3 = hadron_lattice::Event::new(
        hadron_lattice::Actor::Human,
        None,
        hadron_lattice::Kind::Message { body: "three".into() },
    );
    let mut raw = String::new();
    raw.push_str(&serde_json::to_string(&ev1).unwrap());
    raw.push('\n');
    raw.push_str("not valid json\n");
    // Concatenated objects on one line (matches poll_field_page fallback).
    raw.push_str(&serde_json::to_string(&ev2).unwrap());
    raw.push_str(&serde_json::to_string(&ev3).unwrap());
    raw.push('\n');
    std::fs::write(&field_path, raw).unwrap();

    assert_eq!(count_field_events(&field_path).unwrap(), 3);

    // Calling count_field_events on a directory returns Err rather than swallowing to 0.
    let dir_path = tmp.path().join("as_dir");
    std::fs::create_dir(&dir_path).unwrap();
    assert!(count_field_events(&dir_path).is_err());

    // Passing offset > 0 forces the dispatcher to call count_field_events and surface errors as -32000.
    let bus = ActorBus::new(4);
    let dispatcher = RpcDispatcher::new(bus).with_field_and_wake(field_path.clone(), mpsc::channel(1).0);
    let line1_len = serde_json::to_string(&ev1).unwrap().len() as u64 + 1;
    let res = dispatcher
        .dispatch(JsonRpcRequest::new(
            "field/poll",
            serde_json::json!({ "offset": line1_len }),
        ))
        .await;
    assert!(res.error.is_none());
    let val = res.result.unwrap();
    assert_eq!(val["total_count"], 3);
    assert_eq!(val["events"].as_array().unwrap().len(), 2);

    // Triggering error on a directory field_path surfaces JSON-RPC -32000.
    let bad_dispatcher = RpcDispatcher::new(ActorBus::new(4)).with_field_and_wake(dir_path, mpsc::channel(1).0);
    let bad_res = bad_dispatcher
        .dispatch(JsonRpcRequest::new(
            "field/poll",
            serde_json::json!({ "offset": 0 }),
        ))
        .await;
    assert_eq!(bad_res.error.expect("expected RPC error").code, -32000);
}

#[tokio::test]
async fn test_rpc_dispatcher_field_react_appends_non_waking_and_validates() {
    let bus = ActorBus::new(8);
    let tmp = tempfile::tempdir().unwrap();
    let field_path = tmp.path().join("field.jsonl");
    let seed = hadron_lattice::Event::new(
        hadron_lattice::Actor::Human,
        None,
        hadron_lattice::Kind::Message { body: "ship it".into() },
    );
    hadron_lattice::io::append_event(&field_path, &seed).unwrap();

    let (wake_tx, mut wake_rx) = mpsc::channel(4);
    let dispatcher = RpcDispatcher::new(bus).with_field_and_wake(field_path.clone(), wake_tx);
    let mut sub = dispatcher.subscribe();

    let res = dispatcher
        .dispatch(JsonRpcRequest::new(
            "field/react",
            serde_json::json!({
                "quark_id": "cli-agy",
                "target_event_id": seed.id.to_string(),
                "emoji": "🔥",
            }),
        ))
        .await;
    assert!(res.error.is_none(), "unexpected RPC error: {:?}", res.error);
    let result = res.result.unwrap();
    assert_eq!(result["reacted"], true);
    assert_eq!(result["quark_id"], "cli-agy");

    // Strictly non-waking: daemon wake channel must NOT fire.
    assert!(wake_rx.try_recv().is_err(), "field/react must not wake daemon");
    // Subscribers get a FieldAppended push hint for immediate UI refresh.
    let pushed = sub.try_recv().expect("expected FieldAppended push");
    assert!(matches!(pushed, hadron_lattice::wire::RpcPushEvent::FieldAppended { count: 1, .. }));

    let events = hadron_lattice::io::read_events(&field_path).unwrap();
    assert_eq!(events.len(), 2);
    assert_eq!(
        events[1].kind,
        hadron_lattice::Kind::Reaction {
            target: seed.id,
            emoji: "🔥".into(),
        }
    );

    // Invalid params rejected with -32602 without mutating field.
    for (label, params) in [
        ("bad quark_id", serde_json::json!({ "quark_id": "../evil", "target_event_id": seed.id.to_string(), "emoji": "🔥" })),
        ("bad ulid", serde_json::json!({ "quark_id": "cli-agy", "target_event_id": "nope", "emoji": "🔥" })),
        ("bad emoji", serde_json::json!({ "quark_id": "cli-agy", "target_event_id": seed.id.to_string(), "emoji": "two words" })),
    ] {
        let err = dispatcher
            .dispatch(JsonRpcRequest::new("field/react", params))
            .await
            .error
            .unwrap_or_else(|| panic!("{label}: expected error"));
        assert_eq!(err.code, -32602, "{label}: {err:?}");
    }
    assert_eq!(hadron_lattice::io::read_events(&field_path).unwrap().len(), 2);
}

