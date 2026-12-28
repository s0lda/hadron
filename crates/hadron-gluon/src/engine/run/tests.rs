use super::*;

#[test]
fn auto_retry_aborts_a_rapid_identical_failure() {
    let t0 = std::time::Instant::now();
    let err = "quark stream failed with error steps: quark stream entered error state";
    let mut s = AutoRetryState::default();
    assert_eq!(s.decide(err, t0), AutoRetryDecision::Retry(1));
    // The retried attempt fails the same way 14s later: deterministic → stop.
    let t1 = t0 + std::time::Duration::from_secs(14);
    assert_eq!(s.decide(err, t1), AutoRetryDecision::RapidIdentical);
}

#[test]
fn auto_retry_keeps_retrying_distinct_or_slow_failures() {
    let t0 = std::time::Instant::now();
    let mut s = AutoRetryState::default();
    assert_eq!(s.decide("gRPC EOF from upstream", t0), AutoRetryDecision::Retry(1));
    // A DIFFERENT reason, fast: still transient-looking → retry.
    let t1 = t0 + std::time::Duration::from_secs(5);
    assert_eq!(s.decide("503 service unavailable", t1), AutoRetryDecision::Retry(2));
    // Budget spent.
    assert_eq!(s.decide("anything", t1), AutoRetryDecision::Exhausted);

    // Same reason but after a genuine multi-minute stall → retry; volatile numbers
    // ("183s" vs "191s") normalize to the same reason.
    let mut s = AutoRetryState::default();
    assert_eq!(s.decide("quark went silent for 183s", t0), AutoRetryDecision::Retry(1));
    let later = t0 + std::time::Duration::from_secs(200);
    assert_eq!(s.decide("quark went silent for 191s", later), AutoRetryDecision::Retry(2));
    assert_eq!(normalize_retry_reason("Silent  for 183s"), normalize_retry_reason("silent for 9s"));
}

#[tokio::test]
async fn until_silent_triggers_fast_error_deadline_on_error_activity() {
    assert_eq!(
        ERROR_GRACE_DEADLINE,
        std::time::Duration::from_secs(180),
        "production error grace deadline must be 180s to accommodate agy's ~64s-85s EOF retry backoff plus next-step generation"
    );
    let temp = tempfile::tempdir().unwrap();
    let qid = QuarkId::new("test-quark");
    let live_dir = temp.path().to_path_buf();

    let activity = hadron_lattice::live::Activity::new(
        qid.clone(),
        hadron_lattice::live::Doing::Working,
        "error message",
    );
    crate::adapter::telemetry::TurnTelemetrySink::publish_activity(&live_dir, &mut activity.clone());

    let start = std::time::Instant::now();
    let silent_duration = until_silent_with_error_grace(
        &live_dir,
        &qid,
        std::time::Duration::from_secs(600),
        std::time::Duration::from_millis(80),
    )
    .await;

    assert!(
        silent_duration < std::time::Duration::from_secs(6),
        "until_silent_with_error_grace must clamp 600s deadline to error_grace after the initial 5s poll tick when activity.detail is 'error message', took {:?}",
        start.elapsed()
    );
}

#[tokio::test]
async fn until_silent_clamps_deadline_on_typed_is_error_activity() {
    let temp = tempfile::tempdir().unwrap();
    let qid = QuarkId::new("test-quark-typed-err");
    let live_dir = temp.path().to_path_buf();

    let mut activity = hadron_lattice::live::Activity::new(
        qid.clone(),
        hadron_lattice::live::Doing::Working,
        "retrying upstream EOF",
    )
    .with_error(true);
    crate::adapter::telemetry::TurnTelemetrySink::publish_activity(&live_dir, &mut activity);

    let start = std::time::Instant::now();
    let silent_duration = until_silent_with_error_grace(
        &live_dir,
        &qid,
        std::time::Duration::from_secs(600),
        std::time::Duration::from_millis(80),
    )
    .await;

    assert!(
        silent_duration < std::time::Duration::from_secs(6),
        "until_silent_with_error_grace must clamp deadline when Activity.is_error is true regardless of detail string, took {:?}",
        start.elapsed()
    );
}

#[tokio::test]
async fn until_silent_repeating_error_updates_do_not_extend_error_grace() {
    let temp = tempfile::tempdir().unwrap();
    let qid = QuarkId::new("test-quark-repeat-err");
    let live_dir = temp.path().to_path_buf();

    let mut initial = hadron_lattice::live::Activity::new(
        qid.clone(),
        hadron_lattice::live::Doing::Working,
        "error message",
    );
    crate::adapter::telemetry::TurnTelemetrySink::publish_activity(&live_dir, &mut initial);

    // Continuously publish brand-new error-state updates with strictly newer timestamps
    // well inside `error_grace` (every 25ms vs 120ms grace). Under the old bug, each
    // update reset `last_sign`, extending the grace window indefinitely up to `deadline`.
    let live_bg = live_dir.clone();
    let qid_bg = qid.clone();
    let emitter = tokio::spawn(async move {
        for _ in 0..80 {
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
            let mut next = hadron_lattice::live::Activity::new(
                qid_bg.clone(),
                hadron_lattice::live::Doing::Working,
                "error message",
            );
            crate::adapter::telemetry::TurnTelemetrySink::publish_activity(&live_bg, &mut next);
        }
    });

    let start = std::time::Instant::now();
    let _silent = tokio::time::timeout(
        std::time::Duration::from_secs(3),
        until_silent_with_error_grace(
            &live_dir,
            &qid,
            std::time::Duration::from_secs(2),
            std::time::Duration::from_millis(120),
        ),
    )
    .await
    .expect("repeating error updates must NOT stall until_silent_with_error_grace past error_grace");
    emitter.abort();

    assert!(
        start.elapsed() < std::time::Duration::from_millis(1200),
        "repeating error updates must trip error_grace (~620ms with 500ms initial tick) well before the 2s deadline, took {:?}",
        start.elapsed()
    );
}

#[tokio::test]
async fn until_silent_restores_deadline_when_error_recovers() {
    let temp = tempfile::tempdir().unwrap();
    let qid = QuarkId::new("test-quark");
    let live_dir = temp.path().to_path_buf();

    let mut err_act = hadron_lattice::live::Activity::new(
        qid.clone(),
        hadron_lattice::live::Doing::Working,
        "error message",
    );
    crate::adapter::telemetry::TurnTelemetrySink::publish_activity(&live_dir, &mut err_act);

    let live_clone = live_dir.clone();
    let qid_clone = qid.clone();
    let excite_fut = async move {
        tokio::time::sleep(std::time::Duration::from_millis(30)).await;
        let mut rec_act = hadron_lattice::live::Activity::new(
            qid_clone,
            hadron_lattice::live::Doing::Thinking,
            "thinking: retrying step",
        );
        crate::adapter::telemetry::TurnTelemetrySink::publish_activity(&live_clone, &mut rec_act);
        tokio::time::sleep(std::time::Duration::from_millis(60)).await;
        Ok(TurnOutcome {
            message: Some("recovered".to_string()),
            ..Default::default()
        })
    };

    let out = excite_with_liveness_watchdog(
        excite_fut,
        &live_dir,
        &qid,
        std::time::Duration::from_millis(120),
        std::time::Duration::from_secs(5),
    )
    .await
    .expect("turn that recovers from error message must not be killed");
    assert_eq!(out.message.as_deref(), Some("recovered"));
}

#[test]
fn orchestrator_fan_in_defers_worker_reply_while_sibling_active_but_never_human() {
    let orch = QuarkId::new("agy");
    let w1 = QuarkId::new("opus");
    let w2 = QuarkId::new("antigravity");

    let worker_ev = Event::new(
        Actor::Quark(w1.clone()),
        Some(orch.clone()),
        Kind::Message { body: "@orchestrator done".to_string() },
    );
    let human_ev = Event::new(
        Actor::Human,
        Some(orch.clone()),
        Kind::Message { body: "stop and check".to_string() },
    );
    let events = vec![worker_ev.clone(), human_ev.clone()];

    let worker_driver = Driver {
        assignment: worker_ev.id,
        task: "@orchestrator done".to_string(),
        invariants: vec![],
    };
    let human_driver = Driver {
        assignment: human_ev.id,
        task: "stop and check".to_string(),
        invariants: vec![],
    };

    let mut in_flight: HashSet<(QuarkId, Lane)> = HashSet::new();

    // No sibling workers active -> never defer.
    assert!(!should_defer_orchestrator_fan_in(
        true, &orch, &events, Some(&worker_driver), &in_flight
    ));

    // Sibling worker w2 is still in flight -> defer worker reply, NEVER defer human reply.
    in_flight.insert((w2.clone(), Lane::Work));
    assert!(should_defer_orchestrator_fan_in(
        true, &orch, &events, Some(&worker_driver), &in_flight
    ));
    assert!(!should_defer_orchestrator_fan_in(
        true, &orch, &events, Some(&human_driver), &in_flight
    ));
    // Non-orchestrator target never defers.
    assert!(!should_defer_orchestrator_fan_in(
        false, &w1, &events, Some(&worker_driver), &in_flight
    ));
}

#[test]
fn orchestrator_broadcast_defers_while_workers_pending_or_active_and_wakes_when_empty() {
    let orch = QuarkId::new("agy");
    let w1 = QuarkId::new("opus");

    let broadcast_ev = Event::new(
        Actor::Human,
        None,
        Kind::Message { body: "@team Let's brainstorm improvements".to_string() },
    );
    let casual_ev = Event::new(
        Actor::Human,
        None,
        Kind::Message { body: "@team goodnight".to_string() },
    );
    let direct_ev = Event::new(
        Actor::Human,
        Some(orch.clone()),
        Kind::Message { body: "@orchestrator fix the bug".to_string() },
    );
    let events = vec![broadcast_ev.clone(), casual_ev.clone(), direct_ev.clone()];

    let broadcast_driver = Driver {
        assignment: broadcast_ev.id,
        task: "@team Let's brainstorm improvements".to_string(),
        invariants: vec![],
    };
    let casual_driver = Driver {
        assignment: casual_ev.id,
        task: "@team goodnight".to_string(),
        invariants: vec![],
    };
    let direct_driver = Driver {
        assignment: direct_ev.id,
        task: "@orchestrator fix the bug".to_string(),
        invariants: vec![],
    };

    let mut in_flight: HashSet<(QuarkId, Lane)> = HashSet::new();

    // Pending enabled worker on same tick -> defer orchestrator.
    assert!(should_defer_orchestrator_on_broadcast(
        true,
        &orch,
        &events,
        Some(&broadcast_driver),
        &in_flight,
        &[w1.clone()],
    ));
    // Casual greeting -> never defer.
    assert!(!should_defer_orchestrator_on_broadcast(
        true,
        &orch,
        &events,
        Some(&casual_driver),
        &in_flight,
        &[w1.clone()],
    ));
    // Direct orchestrator task -> never defer.
    assert!(!should_defer_orchestrator_on_broadcast(
        true,
        &orch,
        &events,
        Some(&direct_driver),
        &in_flight,
        &[w1.clone()],
    ));
    // Non-orchestrator worker on broadcast -> never defer.
    assert!(!should_defer_orchestrator_on_broadcast(
        false,
        &w1,
        &events,
        Some(&broadcast_driver),
        &in_flight,
        &[w1.clone()],
    ));
    // Zero pending/active workers -> wake orchestrator immediately.
    assert!(!should_defer_orchestrator_on_broadcast(
        true,
        &orch,
        &events,
        Some(&broadcast_driver),
        &in_flight,
        &[],
    ));
    // Active worker still in_flight -> continue deferring orchestrator.
    in_flight.insert((w1.clone(), Lane::Work));
    assert!(should_defer_orchestrator_on_broadcast(
        true,
        &orch,
        &events,
        Some(&broadcast_driver),
        &in_flight,
        &[],
    ));
}

/// A two-seat swarm (orchestrator `orch`, worker `opus`) and a human `@team`
/// broadcast the worker has answered with an `@orchestrator`-addressed report.
fn broadcast_fan_in_fixture(skill: Option<&str>) -> (Engine, Vec<Event>, Event, Event) {
    let dir = tempfile::tempdir().unwrap();
    let engine = Engine::new(
        dir.path().join("field.jsonl"),
        vec![
            Box::new(crate::mock::MockQuark::repeating(QuarkId::new("orch"), Flavor::Orchestrator, "ok")),
            Box::new(crate::mock::MockQuark::repeating(QuarkId::new("opus"), Flavor::Worker, "ok")),
        ],
        8,
    );
    let mut broadcast = Event::new(
        Actor::Human,
        None,
        Kind::Message { body: "@team Let's brainstorm the update button".to_string() },
    );
    if let Some(id) = skill {
        broadcast = broadcast.with_skill(id);
    }
    let report = Event::new(
        Actor::Quark(QuarkId::new("opus")),
        Some(QuarkId::new("orch")),
        Kind::Message {
            body: "@orchestrator I would brainstorm X and write a plan for Y".to_string(),
        },
    )
    .with_answers(broadcast.id);
    let events = vec![broadcast.clone(), report.clone()];
    (engine, events, broadcast, report)
}

#[test]
fn orchestrator_fan_in_on_a_broadcast_is_think_not_do_and_inherits_its_skill() {
    let (engine, events, _broadcast, report) = broadcast_fan_in_fixture(Some("team-brainstorm"));
    let orch = QuarkId::new("orch");
    let driver = Driver { assignment: report.id, task: "@orchestrator I would brainstorm X".into(), invariants: vec![] };

    let facts = engine.turn_facts(&events, &orch, Some(&driver));
    assert!(facts.broadcast_fan_in, "a worker reply to a human @team broadcast is a fan-in");
    assert!(!facts.from_human_directly);
    assert_eq!(facts.explicit_skill.as_deref(), Some("team-brainstorm"));

    let m = crate::skills::select_for_turn_with_explicit(
        &driver.task,
        &orch,
        &engine.roster,
        &crate::skills::builtins(),
        false,
        facts.posture(),
    )
    .expect("the inherited explicit skill is selected");
    assert_eq!(m.id, "team-brainstorm");

    // Without an explicit skill, the worker's prose must not hand the
    // orchestrator the spec-and-plan hard gate.
    let (engine, events, _b, report) = broadcast_fan_in_fixture(None);
    let task = "@orchestrator write a plan for the poller";
    let driver = Driver { assignment: report.id, task: task.into(), invariants: vec![] };
    let facts = engine.turn_facts(&events, &orch, Some(&driver));
    assert!(facts.broadcast_fan_in);
    assert_eq!(facts.explicit_skill, None);
    assert!(crate::skills::select_for_turn_with_explicit(
        task,
        &orch,
        &engine.roster,
        &crate::skills::builtins(),
        false,
        facts.posture(),
    )
    .is_none());

    // The worker itself, driven by the broadcast, is not a fan-in.
    let opus = QuarkId::new("opus");
    let (engine, events, broadcast, _r) = broadcast_fan_in_fixture(Some("team-brainstorm"));
    let driver = Driver { assignment: broadcast.id, task: "@team x".into(), invariants: vec![] };
    let facts = engine.turn_facts(&events, &opus, Some(&driver));
    assert!(!facts.broadcast_fan_in);
    assert!(facts.from_human_directly);
    assert_eq!(facts.explicit_skill.as_deref(), Some("team-brainstorm"));
}

#[test]
fn worker_completion_prose_cannot_hijack_orchestrator_skill() {
    let dir = tempfile::tempdir().unwrap();
    let orch = QuarkId::new("orch");
    let worker = QuarkId::new("worker");
    let engine = Engine::new(
        dir.path().join("field.jsonl"),
        vec![
            Box::new(crate::mock::MockQuark::repeating(
                orch.clone(),
                Flavor::Orchestrator,
                "ok",
            )),
            Box::new(crate::mock::MockQuark::repeating(
                worker.clone(),
                Flavor::Worker,
                "ok",
            )),
        ],
        8,
    );
    let dispatch = Event::new(
        Actor::Quark(orch.clone()),
        Some(worker.clone()),
        Kind::Message {
            body: "@worker execute Task 1".into(),
        },
    );
    let report = Event::new(
        Actor::Quark(worker.clone()),
        Some(orch.clone()),
        Kind::Message {
            body: "@orchestrator **Done**: fixed gate.\n- **Risks**: closes fail-open path in security audit; ready for reviewing work.".into(),
        },
    )
    .with_answers(dispatch.id);
    let events = vec![dispatch.clone(), report.clone()];
    let driver = Driver {
        assignment: report.id,
        task: match &report.kind {
            Kind::Message { body } => body.clone(),
            _ => unreachable!(),
        },
        invariants: vec![],
    };
    let facts = engine.turn_facts(&events, &orch, Some(&driver));
    assert!(
        crate::skills::select_for_turn_with_explicit(
            &driver.task,
            &orch,
            &engine.roster,
            &crate::skills::builtins(),
            false,
            facts.posture(),
        )
        .is_none(),
        "worker completion report prose must not select a skill for @orchestrator"
    );

    // Orchestrator -> worker dispatch still selects the requested skill normally.
    let worker_dispatch = Event::new(
        Actor::Quark(orch.clone()),
        Some(worker.clone()),
        Kind::Message {
            body: "@worker perform a security audit on auth.rs".into(),
        },
    );
    let w_events = vec![worker_dispatch.clone()];
    let w_driver = Driver {
        assignment: worker_dispatch.id,
        task: "@worker perform a security audit on auth.rs".into(),
        invariants: vec![],
    };
    let w_facts = engine.turn_facts(&w_events, &worker, Some(&w_driver));
    let w_skill = crate::skills::select_for_turn_with_explicit(
        &w_driver.task,
        &worker,
        &engine.roster,
        &crate::skills::builtins(),
        true,
        w_facts.posture(),
    )
    .expect("worker dispatch selects skill normally");
    assert_eq!(w_skill.id, "security-review");
}

#[test]
fn orchestrator_is_not_woken_twice_for_a_broadcast_it_already_synthesized() {
    let (engine, mut events, broadcast, report) = broadcast_fan_in_fixture(None);
    let orch = QuarkId::new("orch");

    // Before the orchestrator answers anything, the broadcast is still its to serve.
    assert!(
        engine.unaddressed_message_targets(&events).iter().any(|(q, _)| q == &orch),
        "an unanswered broadcast still wakes the orchestrator"
    );

    // The orchestrator's fan-in turn answers the worker's report, not the broadcast.
    events.push(
        Event::new(Actor::Quark(orch.clone()), None, Kind::Message { body: "Synthesis: ...".into() })
            .with_answers(report.id),
    );
    assert!(
        !engine.unaddressed_message_targets(&events).iter().any(|(q, _)| q == &orch),
        "the parent @team broadcast must not wake the orchestrator a second time"
    );

    // A reply to some unrelated message is not an answer to the broadcast.
    let (engine, mut events, _b, _r) = broadcast_fan_in_fixture(None);
    events.push(
        Event::new(Actor::Quark(orch.clone()), None, Kind::Message { body: "unrelated".into() })
            .with_answers(ulid::Ulid::new()),
    );
    assert!(engine.unaddressed_message_targets(&events).iter().any(|(q, _)| q == &orch));
    let _ = broadcast;
}

#[test]
fn worker_escalation_never_defers_behind_slow_sibling_while_completion_does() {
    let orch = QuarkId::new("agy");
    let w1 = QuarkId::new("antigravity");
    let w2 = QuarkId::new("opus");

    let escalation_ev = Event::new(
        Actor::Quark(w1.clone()),
        Some(orch.clone()),
        Kind::Message {
            body: "@orchestrator For Track A, how should silent polls behave?\n- [1] Option A".into(),
        },
    )
    .with_receipt("branch: `quark/antigravity/01` | head: `2a1d0409` | changes: `none` | gate: `no commits`".into());

    let completion_ev = Event::new(
        Actor::Quark(w1.clone()),
        Some(orch.clone()),
        Kind::Message {
            body: "@orchestrator\n**Done**: Task 1 complete (commit bf9de705)".into(),
        },
    )
    .with_receipt("branch: `quark/antigravity/02` | head: `bf9de705` | files (2): `a.rs`, `b.rs` | gate: `passed`".into());

    assert!(is_worker_escalation_or_question(&escalation_ev, &orch));
    assert!(!is_worker_escalation_or_question(&completion_ev, &orch));

    let mut in_flight: HashSet<(QuarkId, Lane)> = HashSet::new();
    in_flight.insert((w2.clone(), Lane::Work));

    // Worker escalation must NOT defer behind active sibling w2.
    let esc_events = vec![escalation_ev.clone()];
    let esc_driver = Driver {
        assignment: escalation_ev.id,
        task: "escalation".into(),
        invariants: vec![],
    };
    assert!(!should_defer_orchestrator_fan_in(
        true,
        &orch,
        &esc_events,
        Some(&esc_driver),
        &in_flight,
    ));

    // Even if a normal completion arrived after an unanswered escalation, do not defer.
    let mixed_events = vec![escalation_ev.clone(), completion_ev.clone()];
    let comp_driver = Driver {
        assignment: completion_ev.id,
        task: "completion".into(),
        invariants: vec![],
    };
    assert!(!should_defer_orchestrator_fan_in(
        true,
        &orch,
        &mixed_events,
        Some(&comp_driver),
        &in_flight,
    ));

    // Normal completion alone with active sibling w2 still defers for fan-in.
    let comp_only_events = vec![completion_ev];
    assert!(should_defer_orchestrator_fan_in(
        true,
        &orch,
        &comp_only_events,
        Some(&comp_driver),
        &in_flight,
    ));
}

#[tokio::test]
async fn assign_event_records_actually_injected_skill_on_dispatch() {
    let dir = tempfile::tempdir().unwrap();
    let field = dir.path().join("field.jsonl");
    let w = QuarkId::new("worker");
    crate::field::append_event(
        &field,
        &Event::new(
            Actor::Human,
            None,
            Kind::ModeSet {
                mode: hadron_lattice::Mode::Bypass,
            },
        ),
    )
    .unwrap();
    let m1 = Event::new(
        Actor::Human,
        None,
        Kind::Message {
            body: "@worker write a plan for the new config loader".to_string(),
        },
    );
    crate::field::append_event(&field, &m1).unwrap();
    let mut engine = Engine::new(
        field.clone(),
        vec![Box::new(crate::mock::MockQuark::repeating(
            w.clone(),
            Flavor::Worker,
            "done",
        ))],
        8,
    );
    engine.run_until_quiesce().await.unwrap();

    let m2 = Event::new(
        Actor::Human,
        None,
        Kind::Message {
            body: "@worker check the README typo".to_string(),
        },
    );
    crate::field::append_event(&field, &m2).unwrap();
    engine.run_until_quiesce().await.unwrap();

    let assigns: Vec<Event> = read_events(&field)
        .unwrap()
        .into_iter()
        .filter(|e| matches!(e.kind, Kind::Assign { .. }))
        .collect();
    assert_eq!(assigns.len(), 2);
    assert_eq!(assigns[0].answers, Some(m1.id));
    assert_eq!(assigns[0].skill.as_deref(), Some("writing-plans"));
    assert_eq!(assigns[1].answers, Some(m2.id));
    assert_eq!(assigns[1].skill, None);
}

#[test]
fn refresh_roster_energy_flips_depleted_and_recovers_on_expiry() {
    let dir = tempfile::tempdir().unwrap();
    let field = dir.path().join(".hadron").join("field.jsonl");
    std::fs::create_dir_all(field.parent().unwrap()).unwrap();
    let quota_dir = hadron_lattice::quota::quota_dir(&field);
    let q1 = QuarkId::new("w1");
    let q2 = QuarkId::new("w2");

    let mut engine = Engine::new(
        field.clone(),
        vec![
            Box::new(crate::mock::MockQuark::repeating(q1.clone(), Flavor::Worker, "ok")),
            Box::new(crate::mock::MockQuark::repeating(q2.clone(), Flavor::Worker, "ok")),
        ],
        4,
    );
    engine.roster[0].model = "claude-opus-5-5-high".to_string();
    engine.roster[1].model = "gemini-4-hydrogen".to_string();

    // Active cooldown benches q1; depleted 3p-weekly in q2's file does NOT deplete gemini model.
    let future = chrono::Utc::now() + chrono::Duration::hours(6);
    hadron_lattice::quota::set_cooldown(&quota_dir, &q1, future, "Opus limit").unwrap();
    hadron_lattice::quota::save(
        &quota_dir,
        &q2,
        &[
            hadron_lattice::QuotaBucket {
                key: "3p-weekly".to_string(),
                remaining_fraction: 0.0,
                reset_time: Some(future),
            },
            hadron_lattice::QuotaBucket {
                key: "gemini-weekly".to_string(),
                remaining_fraction: 0.5,
                reset_time: Some(future),
            },
        ],
    )
    .unwrap();

    engine.refresh_roster_energy();
    assert_eq!(engine.roster[0].energy, hadron_lattice::EnergyState::Depleted);
    assert_eq!(engine.roster[1].energy, hadron_lattice::EnergyState::Available);
    assert!(engine.depletion_reasons.contains_key(&q1));

    // Expired cooldown + depleted gemini bucket flips q1 Available and q2 Depleted.
    let past = chrono::Utc::now() - chrono::Duration::minutes(5);
    hadron_lattice::quota::set_cooldown(&quota_dir, &q1, past, "expired").unwrap();
    hadron_lattice::quota::save(
        &quota_dir,
        &q2,
        &[hadron_lattice::QuotaBucket {
            key: "gemini-weekly".to_string(),
            remaining_fraction: 0.0,
            reset_time: Some(future),
        }],
    )
    .unwrap();

    engine.refresh_roster_energy();
    assert_eq!(engine.roster[0].energy, hadron_lattice::EnergyState::Available);
    assert_eq!(engine.roster[1].energy, hadron_lattice::EnergyState::Depleted);
    assert!(!engine.depletion_reasons.contains_key(&q1));
    assert!(engine.depletion_reasons.contains_key(&q2));

    // Clearing / expiring q2's bucket flips q2 back to Available.
    hadron_lattice::quota::save(
        &quota_dir,
        &q2,
        &[hadron_lattice::QuotaBucket {
            key: "gemini-weekly".to_string(),
            remaining_fraction: 0.0,
            reset_time: Some(past),
        }],
    )
    .unwrap();
    engine.refresh_roster_energy();
    assert_eq!(engine.roster[1].energy, hadron_lattice::EnergyState::Available);
}

#[tokio::test]
async fn dispatch_skips_depleted_worker_notifies_orchestrator_and_excludes_from_handoff_peers() {
    let dir = tempfile::tempdir().unwrap();
    let field = dir.path().join(".hadron").join("field.jsonl");
    std::fs::create_dir_all(field.parent().unwrap()).unwrap();
    let quota_dir = hadron_lattice::quota::quota_dir(&field);

    let orch = QuarkId::new("orch");
    let w_dep = QuarkId::new("cli-agy-2");
    let w_ok = QuarkId::new("acp-agy");

    let future = chrono::Utc::now() + chrono::Duration::hours(24);
    hadron_lattice::quota::set_cooldown(&quota_dir, &w_dep, future, "Opus limit").unwrap();

    let dep_calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    struct CountingQuark {
        id: QuarkId,
        calls: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    }
    #[async_trait::async_trait]
    impl crate::quark::Quark for CountingQuark {
        fn id(&self) -> QuarkId {
            self.id.clone()
        }
        fn flavor(&self) -> Flavor {
            Flavor::Worker
        }
        fn energy(&self) -> hadron_lattice::EnergyState {
            hadron_lattice::EnergyState::Available
        }
        async fn excite(
            &mut self,
            _turn: hadron_lattice::Projection,
        ) -> anyhow::Result<TurnOutcome> {
            self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(TurnOutcome::default())
        }
    }

    // Orchestrator dispatches to the depleted worker on turn 1, then sees the Gluon
    // warning on turn 2 and hands back to the human.
    let orch_dispatch = Event::new(
        Actor::Quark(orch.clone()),
        Some(w_dep.clone()),
        Kind::Message {
            body: "@cli-agy-2 implement task".to_string(),
        },
    );
    crate::field::append_event(&field, &orch_dispatch).unwrap();

    let mut engine = Engine::new(
        field.clone(),
        vec![
            Box::new(crate::mock::MockQuark::repeating(
                orch.clone(),
                Flavor::Orchestrator,
                "Noted, rerouting to @acp-agy.",
            )),
            Box::new(CountingQuark {
                id: w_dep.clone(),
                calls: dep_calls.clone(),
            }),
            Box::new(crate::mock::MockQuark::repeating(
                w_ok.clone(),
                Flavor::Worker,
                "ok",
            )),
        ],
        8,
    );

    engine.run_until_quiesce().await.unwrap();

    assert_eq!(
        dep_calls.load(std::sync::atomic::Ordering::SeqCst),
        0,
        "depleted worker must never be excited"
    );

    let events = read_events(&field).unwrap();
    let warn = events
        .iter()
        .find(|e| {
            e.from == Actor::Gluon
                && e.severity == Some(hadron_lattice::Severity::Warning)
                && e.answers == Some(orch_dispatch.id)
        })
        .expect("Gluon warning answering the orchestrator dispatch");
    assert_eq!(warn.to.as_ref(), Some(&orch));
    if let Kind::Message { body } = &warn.kind {
        assert!(body.contains("cli-agy-2"), "{body}");
        assert!(body.contains("acp-agy"), "should list available peers: {body}");
    } else {
        panic!("expected Kind::Message warning");
    }

    // Handoff.peers in projection_for excludes the depleted worker.
    let handoff_driver = Driver {
        assignment: ulid::Ulid::new(),
        task: "write a plan for auth".into(),
        invariants: vec![],
    };
    let proj = engine.projection_for(&events, &orch, Some(&handoff_driver), String::new(), None);
    let skill = proj.active_skill.unwrap_or_default();
    assert!(!skill.contains("`@cli-agy-2`"), "depleted peer must not be in Handoff.peers: {skill}");
    assert!(skill.contains("`@acp-agy`"), "available peer should be in Handoff.peers: {skill}");

    // Direct human dispatch to the depleted worker emits `to: None` (non-orchestrator wake).
    let human_dispatch = Event::new(
        Actor::Human,
        None,
        Kind::Message {
            body: "@cli-agy-2 try again".to_string(),
        },
    );
    crate::field::append_event(&field, &human_dispatch).unwrap();
    engine.run_until_quiesce().await.unwrap();
    assert_eq!(dep_calls.load(std::sync::atomic::Ordering::SeqCst), 0);
    let events_after = read_events(&field).unwrap();
    let human_warn = events_after
        .iter()
        .find(|e| {
            e.from == Actor::Gluon
                && e.severity == Some(hadron_lattice::Severity::Warning)
                && e.answers == Some(human_dispatch.id)
        })
        .expect("Gluon warning answering the human dispatch");
    assert_eq!(human_warn.to, None);
}

#[test]
fn auto_retry_aborts_rapid_identical_failure_across_distinct_uuids() {
    let t0 = std::time::Instant::now();
    let err1 = r#"quark stream failed with error steps: {"event":"step_update","step_update":{"conversation_id":"438f29d7-d9e8-4f56-b8d2-524a56444fe9","step_index":1,"state":"DONE","step_type":"error_message"}}"#;
    let err2 = r#"quark stream failed with error steps: {"event":"step_update","step_update":{"conversation_id":"2a451ccc-1402-44fb-a14f-8664624b7a45","step_index":1,"state":"DONE","step_type":"error_message"}}"#;
    assert_eq!(normalize_retry_reason(err1), normalize_retry_reason(err2));
    // Long hex IDs fold when they contain a digit, while plain alpha words ("feedback") stay intact.
    assert_eq!(
        normalize_retry_reason("request deadbeef01 failed"),
        normalize_retry_reason("request 98765432ab failed")
    );
    assert!(normalize_retry_reason("feedback loop").contains("feedback"));

    let mut s = AutoRetryState::default();
    assert_eq!(s.decide(err1, t0), AutoRetryDecision::Retry(1));
    let t1 = t0 + std::time::Duration::from_secs(9);
    assert_eq!(s.decide(err2, t1), AutoRetryDecision::RapidIdentical);

    // Slow-backoff identical errors (e.g. agy's internal 45-90s retry cycle) within
    // the widened 180s window must also abort via RapidIdentical.
    let mut slow = AutoRetryState::default();
    assert_eq!(slow.decide(err1, t0), AutoRetryDecision::Retry(1));
    let t_slow = t0 + std::time::Duration::from_secs(90);
    assert_eq!(slow.decide(err2, t_slow), AutoRetryDecision::RapidIdentical);
}

#[test]
fn should_auto_retry_turn_error_excludes_model_capacity_errors() {
    let cap_stream_err = "quark stream failed with error steps: API error (attempt 3): transport error (Unavailable, HTTP 503): No capacity available for model gemini-4-neon-high on the server: UNAVAILABLE (code 503): No capacity available for model gemini-4-neon-high on the server";
    assert!(!should_auto_retry_turn_error(true, false, cap_stream_err));
    assert!(!should_auto_retry_turn_error(true, true, "model overloaded"));
    assert!(!should_auto_retry_turn_error(true, true, "Quota exceeded for model"));
    assert!(should_auto_retry_turn_error(
        true,
        false,
        "quark stream failed with error steps: gRPC EOF"
    ));
    assert!(should_auto_retry_turn_error(true, false, "429 Too Many Requests"));
    assert!(!should_auto_retry_turn_error(false, false, "429 Too Many Requests"));
    assert!(should_auto_retry_turn_error(false, true, "429 Too Many Requests"));

    let agy_print_timeout = r#"agy exited with 3: [agy] print timeout after 29m0s with 1 background task(s) still running; terminating them
AGY_ERROR: {"short_error":"print timeout after 29m0s while the agent was waiting on 1 background task(s)","status":"DEADLINE_EXCEEDED","retryable":false,"reason":"print_timeout"}"#;
    assert!(should_auto_retry_turn_error(false, true, agy_print_timeout));
    assert!(should_auto_retry_turn_error(true, false, agy_print_timeout));

    let agy_credit_err = "quark stream failed with error steps: agy exited with 3: error: Your AI credits balance is too low to continue.\nAGY_ERROR: {\"status\":\"RESOURCE_EXHAUSTED\",\"error_code\":429,\"retryable\":false}";
    assert!(!should_auto_retry_turn_error(true, true, agy_credit_err));
    let non_retryable_stream_err = "quark stream failed with error steps: AGY_ERROR: {\"status\":\"INVALID_ARGUMENT\",\"retryable\":false}";
    assert!(!should_auto_retry_turn_error(true, true, non_retryable_stream_err));
}

#[test]
fn projection_excludes_disabled_seats_and_uses_display_names_in_handoff_peers() {
    let dir = tempfile::tempdir().unwrap();
    let field = dir.path().join(".hadron").join("field.jsonl");
    std::fs::create_dir_all(field.parent().unwrap()).unwrap();

    let orch = QuarkId::new("cli-agy");
    let active_worker = QuarkId::new("acp-agy");
    let disabled_worker = QuarkId::new("acp-claude-2");
    let depleted_worker = QuarkId::new("cli-agy-2");

    let mut engine = Engine::new(
        field.clone(),
        vec![
            Box::new(crate::mock::MockQuark::repeating(
                orch.clone(),
                Flavor::Orchestrator,
                "ok",
            )),
            Box::new(crate::mock::MockQuark::repeating(
                active_worker.clone(),
                Flavor::Worker,
                "ok",
            )),
            Box::new(crate::mock::MockQuark::repeating(
                disabled_worker.clone(),
                Flavor::Worker,
                "ok",
            )),
            Box::new(crate::mock::MockQuark::repeating(
                depleted_worker.clone(),
                Flavor::Worker,
                "ok",
            )),
        ],
        8,
    );
    for card in &mut engine.roster {
        match card.id.as_str() {
            "cli-agy" => {
                card.display_name = Some("Agy".into());
                card.model = "gemini-4-neon-high".into();
            }
            "acp-agy" => {
                card.display_name = Some("Antigravity".into());
                card.model = "gemini-4-hydrogen".into();
            }
            "acp-claude-2" => {
                card.display_name = Some("Sonnet".into());
                card.model = "sonnet".into();
            }
            "cli-agy-2" => {
                card.display_name = Some("Opus".into());
                card.model = "claude-opus-5-5-high".into();
                card.energy = hadron_lattice::EnergyState::Depleted;
            }
            _ => {}
        }
    }
    engine.set_enabled(&disabled_worker, false);

    let driver = Driver {
        assignment: ulid::Ulid::new(),
        task: "write a plan for auth".into(),
        invariants: vec![],
    };
    let proj = engine.projection_for(&[], &orch, Some(&driver), String::new(), None);
    let prompt = crate::adapter::prompt::build(&proj, &orch);

    assert!(
        !prompt.contains("@Sonnet"),
        "disabled seat must not be advertised as available in # Roster:\n{prompt}"
    );
    assert!(
        prompt.contains("- `@Antigravity` (worker, gemini-4-hydrogen) — available"),
        "enabled available worker must render in # Roster:\n{prompt}"
    );
    assert!(
        prompt.contains("- `@Opus` (worker, claude-opus-5-5-high) — (depleted)"),
        "enabled depleted worker must render as (depleted) in # Roster:\n{prompt}"
    );
    let skill = proj.active_skill.unwrap_or_default();
    assert!(
        skill.contains("`@Antigravity`"),
        "Who can take the next step must use display name `@Antigravity`: {skill}"
    );
    assert!(
        !skill.contains("`@acp-agy`"),
        "Who can take the next step must not fall back to raw id when display_name is set: {skill}"
    );
}

#[tokio::test]
async fn team_broadcast_skips_disabled_and_depleted_seats_silently_while_direct_mention_warns() {
    let dir = tempfile::tempdir().unwrap();
    let field = dir.path().join(".hadron").join("field.jsonl");
    std::fs::create_dir_all(field.parent().unwrap()).unwrap();
    let quota_dir = hadron_lattice::quota::quota_dir(&field);

    let orch = QuarkId::new("orch");
    let w_ok = QuarkId::new("worker-ok");
    let w_dis = QuarkId::new("worker-disabled");
    let w_dep = QuarkId::new("worker-depleted");

    let future = chrono::Utc::now() + chrono::Duration::hours(24);
    hadron_lattice::quota::set_cooldown(&quota_dir, &w_dep, future, "Opus limit").unwrap();

    let broadcast = Event::new(
        Actor::Human,
        None,
        Kind::Message {
            body: "@team status check".to_string(),
        },
    );
    crate::field::append_event(&field, &broadcast).unwrap();

    let mut engine = Engine::new(
        field.clone(),
        vec![
            Box::new(crate::mock::MockQuark::repeating(
                orch.clone(),
                Flavor::Orchestrator,
                "All set.",
            )),
            Box::new(crate::mock::MockQuark::repeating(
                w_ok.clone(),
                Flavor::Worker,
                "@orchestrator worker-ok ready.",
            )),
            Box::new(crate::mock::MockQuark::repeating(
                w_dis.clone(),
                Flavor::Worker,
                "should not run",
            )),
            Box::new(crate::mock::MockQuark::repeating(
                w_dep.clone(),
                Flavor::Worker,
                "should not run",
            )),
        ],
        8,
    );
    engine.set_enabled(&w_dis, false);
    engine.run_until_quiesce().await.unwrap();

    let events = read_events(&field).unwrap();
    assert!(
        !events.iter().any(|e| {
            (e.from == Actor::Quark(w_dis.clone()) || e.from == Actor::Quark(w_dep.clone()))
                && matches!(e.kind, Kind::Status { state: QuarkState::Blocked })
        }),
        "@team broadcast must not emit Status{{Blocked}} for skipped disabled/depleted seats: {events:?}"
    );
    assert!(
        !events.iter().any(|e| {
            e.from == Actor::Gluon
                && e.severity == Some(hadron_lattice::Severity::Warning)
                && matches!(&e.kind, Kind::Message { body } if body.contains("is depleted/benched"))
        }),
        "@team broadcast must not emit Warning quota_depleted_skips alert: {events:?}"
    );
    assert!(
        events.iter().any(|e| {
            e.from == Actor::Gluon
                && e.severity == Some(hadron_lattice::Severity::Info)
                && e.answers == Some(broadcast.id)
                && matches!(&e.kind, Kind::Message { body } if body.contains("Skipped depleted/benched") && body.contains("`@worker-depleted`"))
        }),
        "@team broadcast must emit passive Info skip marker for eval telemetry: {events:?}"
    );
    assert_eq!(
        crate::eval::evaluate_field_events(&events, &engine.roster, &[])
            .reliability
            .quota_depleted_skips,
        1
    );

    // Directly naming a disabled or depleted seat (even alongside @team) preserves Blocked + warning.
    let direct = Event::new(
        Actor::Human,
        None,
        Kind::Message {
            body: "@team including @worker-disabled and @worker-depleted check in".to_string(),
        },
    );
    crate::field::append_event(&field, &direct).unwrap();
    engine.run_until_quiesce().await.unwrap();

    let events_after = read_events(&field).unwrap();
    assert!(
        events_after.iter().any(|e| {
            e.from == Actor::Quark(w_dis.clone())
                && matches!(e.kind, Kind::Status { state: QuarkState::Blocked })
        }),
        "directly naming a disabled seat must still record Status{{Blocked}}"
    );
    assert!(
        events_after.iter().any(|e| {
            e.from == Actor::Quark(w_dep.clone())
                && matches!(e.kind, Kind::Status { state: QuarkState::Blocked })
        }),
        "directly naming a depleted seat must still record Status{{Blocked}}"
    );
    assert!(
        events_after.iter().any(|e| {
            e.from == Actor::Gluon
                && e.severity == Some(hadron_lattice::Severity::Warning)
                && e.answers == Some(direct.id)
                && matches!(&e.kind, Kind::Message { body } if body.contains("worker-depleted") && body.contains("is depleted/benched"))
        }),
        "directly naming a depleted seat must still emit Gluon warning"
    );
    assert_eq!(
        crate::eval::evaluate_field_events(&events_after, &engine.roster, &[])
            .reliability
            .quota_depleted_skips,
        2
    );
}

#[tokio::test]
async fn hard_quota_error_auto_benches_while_transient_429_tpm_and_503_do_not() {
    struct ErrorQuark {
        id: QuarkId,
        calls: std::sync::Arc<std::sync::atomic::AtomicUsize>,
        error_msg: String,
    }
    #[async_trait::async_trait]
    impl crate::quark::Quark for ErrorQuark {
        fn id(&self) -> QuarkId {
            self.id.clone()
        }
        fn flavor(&self) -> Flavor {
            Flavor::Worker
        }
        fn energy(&self) -> hadron_lattice::EnergyState {
            hadron_lattice::EnergyState::Available
        }
        async fn excite(
            &mut self,
            _turn: hadron_lattice::Projection,
        ) -> anyhow::Result<TurnOutcome> {
            self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            anyhow::bail!("{}", self.error_msg);
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let field = dir.path().join(".hadron").join("field.jsonl");
    std::fs::create_dir_all(field.parent().unwrap()).unwrap();
    let quota_dir = hadron_lattice::quota::quota_dir(&field);

    let orch = QuarkId::new("orch");
    let w_hard = QuarkId::new("cli-agy-2");
    let w_default_dur = QuarkId::new("cli-agy-3");
    let w_credits = QuarkId::new("cli-agy-credits");
    let w_429 = QuarkId::new("w-429");
    let w_tpm = QuarkId::new("w-tpm");
    let w_503 = QuarkId::new("w-503");

    let hard_calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let default_calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let credits_calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let c429 = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let ctpm = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let c503 = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));

    let mut engine = Engine::new(
        field.clone(),
        vec![
            Box::new(crate::mock::MockQuark::repeating(
                orch.clone(),
                Flavor::Orchestrator,
                "Acknowledged.",
            )),
            Box::new(ErrorQuark {
                id: w_hard.clone(),
                calls: hard_calls.clone(),
                error_msg: "You've hit your weekly limit. Resets in 6 days and 30 min.".to_string(),
            }),
            Box::new(ErrorQuark {
                id: w_default_dur.clone(),
                calls: default_calls.clone(),
                error_msg: "Usage limit exceeded.".to_string(),
            }),
            Box::new(ErrorQuark {
                id: w_credits.clone(),
                calls: credits_calls.clone(),
                error_msg: "Your AI credits balance is too low to continue.".to_string(),
            }),
            Box::new(ErrorQuark {
                id: w_429.clone(),
                calls: c429,
                error_msg: "429 Too Many Requests".to_string(),
            }),
            Box::new(ErrorQuark {
                id: w_tpm.clone(),
                calls: ctpm,
                error_msg: "RESOURCE_EXHAUSTED: tokens per minute".to_string(),
            }),
            Box::new(ErrorQuark {
                id: w_503.clone(),
                calls: c503,
                error_msg: "transport error (Unavailable, HTTP 503): No capacity available for model".to_string(),
            }),
        ],
        16,
    );

    for target in [&w_hard, &w_default_dur, &w_credits, &w_429, &w_tpm, &w_503] {
        crate::field::append_event(
            &field,
            &Event::new(
                Actor::Human,
                None,
                Kind::Message {
                    body: format!("@{} run check", target.as_str()),
                },
            ),
        )
        .unwrap();
    }
    assert!(
        engine.run_until_quiesce().await.is_err(),
        "turn errors should return first_err from run_until_quiesce"
    );

    let now = chrono::Utc::now();
    let cd_hard = hadron_lattice::quota::active_cooldown(&quota_dir, &w_hard, now)
        .expect("hard quota error must auto-bench");
    assert!(!cd_hard.sticky);
    let rem_hard = (cd_hard.until - now).num_seconds();
    assert!(
        (6 * 86_400 + 29 * 60..=6 * 86_400 + 31 * 60).contains(&rem_hard),
        "expected ~6d 30m cooldown, got {rem_hard}s"
    );

    let cd_default = hadron_lattice::quota::active_cooldown(&quota_dir, &w_default_dur, now)
        .expect("rolling hard quota without reset window must auto-bench with 6h default");
    assert!(!cd_default.sticky);
    let rem_default = (cd_default.until - now).num_seconds();
    let expected_default = hadron_lattice::quota::DEFAULT_HARD_QUOTA_COOLDOWN_SECS as i64;
    assert!(
        (expected_default - 60..=expected_default + 60).contains(&rem_default),
        "expected ~6h default cooldown, got {rem_default}s"
    );

    // Credit exhaustion must produce a sticky cooldown that remains active past any window.
    let cd_credits = hadron_lattice::quota::active_cooldown(
        &quota_dir,
        &w_credits,
        now + chrono::Duration::days(365),
    )
    .expect("credit exhaustion must create a sticky cooldown");
    assert!(cd_credits.sticky);

    // Transient 429, TPM, and 503 capacity errors must NEVER auto-bench.
    for transient in [&w_429, &w_tpm, &w_503] {
        assert_eq!(
            hadron_lattice::quota::active_cooldown(&quota_dir, transient, now),
            None,
            "transient error must not auto-bench {}",
            transient.as_str()
        );
        assert_eq!(
            engine.roster.iter().find(|c| &c.id == transient).unwrap().energy,
            hadron_lattice::EnergyState::Available
        );
    }

    for benched in [&w_hard, &w_default_dur, &w_credits] {
        assert_eq!(
            engine.roster.iter().find(|c| &c.id == benched).unwrap().energy,
            hadron_lattice::EnergyState::Depleted
        );
    }

    let events = read_events(&field).unwrap();
    let hard_notice = events
        .iter()
        .find_map(|e| match (&e.from, e.severity, &e.kind) {
            (Actor::Gluon, Some(hadron_lattice::Severity::Error), Kind::Message { body })
                if body.contains("cli-agy-2") =>
            {
                Some(body.as_str())
            }
            _ => None,
        })
        .expect("error notice for cli-agy-2");
    assert!(hard_notice.contains("Auto-benched"), "{hard_notice}");
    assert!(hard_notice.contains("6d 30m"), "{hard_notice}");
    assert!(hard_notice.contains("/unbench cli-agy-2"), "{hard_notice}");

    let credits_notice = events
        .iter()
        .find_map(|e| match (&e.from, e.severity, &e.kind) {
            (Actor::Gluon, Some(hadron_lattice::Severity::Error), Kind::Message { body })
                if body.contains("cli-agy-credits") =>
            {
                Some(body.as_str())
            }
            _ => None,
        })
        .expect("error notice for cli-agy-credits");
    assert!(credits_notice.contains("sticky"), "{credits_notice}");
    assert!(credits_notice.contains("/unbench cli-agy-credits"), "{credits_notice}");

    // Subsequent @team broadcast skips the auto-benched seats without exciting them again.
    let before_hard_calls = hard_calls.load(std::sync::atomic::Ordering::SeqCst);
    let before_default_calls = default_calls.load(std::sync::atomic::Ordering::SeqCst);
    let before_credits_calls = credits_calls.load(std::sync::atomic::Ordering::SeqCst);
    crate::field::append_event(
        &field,
        &Event::new(
            Actor::Human,
            None,
            Kind::Message {
                body: "@team quick status".to_string(),
            },
        ),
    )
    .unwrap();
    assert!(
        engine.run_until_quiesce().await.is_err(),
        "turn errors should return first_err from run_until_quiesce"
    );
    assert_eq!(
        hard_calls.load(std::sync::atomic::Ordering::SeqCst),
        before_hard_calls
    );
    assert_eq!(
        default_calls.load(std::sync::atomic::Ordering::SeqCst),
        before_default_calls
    );
    assert_eq!(
        credits_calls.load(std::sync::atomic::Ordering::SeqCst),
        before_credits_calls
    );
}

fn init_temp_git_repo() -> tempfile::TempDir {
    let repo = tempfile::tempdir().unwrap();
    let root = repo.path();
    for args in [
        ["init", "-b", "main"].as_slice(),
        ["config", "user.email", "test@hadron.dev"].as_slice(),
        ["config", "user.name", "Test"].as_slice(),
    ] {
        assert!(hadron_lattice::wsl::git_command(root)
            .args(args)
            .status()
            .unwrap()
            .success());
    }
    std::fs::write(root.join("README.md"), "init\n").unwrap();
    for args in [
        ["add", "README.md"].as_slice(),
        ["commit", "-m", "init"].as_slice(),
    ] {
        assert!(hadron_lattice::wsl::git_command(root)
            .args(args)
            .status()
            .unwrap()
            .success());
    }
    repo
}

#[tokio::test]
async fn orchestrator_print_timeout_auto_retries_with_resumption_and_succeeds() {
    struct PrintTimeoutOnceOrch {
        id: QuarkId,
        calls: usize,
        resets: Arc<std::sync::atomic::AtomicUsize>,
        tasks: Arc<std::sync::Mutex<Vec<String>>>,
    }

    #[async_trait::async_trait]
    impl Quark for PrintTimeoutOnceOrch {
        fn id(&self) -> QuarkId {
            self.id.clone()
        }
        fn flavor(&self) -> Flavor {
            Flavor::Orchestrator
        }
        fn energy(&self) -> hadron_lattice::EnergyState {
            hadron_lattice::EnergyState::Available
        }
        fn reset_session(&mut self) {
            self.resets
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }
        async fn excite(
            &mut self,
            turn: hadron_lattice::Projection,
        ) -> anyhow::Result<TurnOutcome> {
            self.calls += 1;
            self.tasks.lock().unwrap().push(turn.task.clone());
            if self.calls == 1 {
                std::fs::write(turn.cwd.join("wip.txt"), "before print timeout").unwrap();
                anyhow::bail!(
                    "agy exited with 3: [agy] print timeout after 29m0s with 1 background task(s) still running\n\
                     AGY_ERROR: {{\"short_error\":\"print timeout after 29m0s while the agent was waiting on 1 background task(s)\",\"status\":\"DEADLINE_EXCEEDED\",\"retryable\":false,\"reason\":\"print_timeout\"}}"
                );
            }
            assert!(
                turn.cwd.join("wip.txt").exists(),
                "WIP checkpoint must survive print_timeout auto-retry"
            );
            std::fs::write(turn.cwd.join("final.txt"), "done after resume").unwrap();
            Ok(TurnOutcome {
                message: Some("Completed after print_timeout recovery".into()),
                ..Default::default()
            })
        }
    }

    let repo = init_temp_git_repo();
    let root = repo.path().to_path_buf();

    std::fs::create_dir_all(root.join(".hadron")).unwrap();
    let field = root.join(".hadron").join("field.jsonl");
    let orch = QuarkId::new("cli-agy");
    crate::field::append_event(
        &field,
        &Event::new(
            Actor::Human,
            None,
            Kind::Message {
                body: "@cli-agy ship release".to_string(),
            },
        ),
    )
    .unwrap();

    let resets = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let tasks = Arc::new(std::sync::Mutex::new(Vec::new()));
    let mut engine = Engine::new(
        field.clone(),
        vec![Box::new(PrintTimeoutOnceOrch {
            id: orch.clone(),
            calls: 0,
            resets: Arc::clone(&resets),
            tasks: Arc::clone(&tasks),
        })],
        8,
    )
    .with_git(root.clone());

    engine
        .run_until_quiesce()
        .await
        .expect("print_timeout on orchestrator must auto-retry and succeed");

    assert!(resets.load(std::sync::atomic::Ordering::SeqCst) >= 1);
    let recorded = tasks.lock().unwrap().clone();
    assert_eq!(recorded.len(), 2, "expected initial + 1 retry turn: {recorded:?}");
    assert!(
        recorded[1].contains("timed out (recovery attempt 1/2)"),
        "resumed turn must carry timeout recovery framing: {}",
        recorded[1]
    );
    assert!(
        recorded[1].contains("gh run watch"),
        "resumed turn must warn against blocking gh run watch: {}",
        recorded[1]
    );
    assert!(recorded[1].contains("ship release"));

    let events = read_events(&field).unwrap();
    let report = crate::eval::evaluate_field_events(&events, &engine.roster, &[]);
    assert_eq!(report.reliability.orchestrator_recoveries, 1);
    assert_eq!(report.reliability.orchestrator_halts, 0);
    assert_eq!(report.reliability.stream_error_retries, 1);
}

#[tokio::test]
async fn orchestrator_print_timeout_auto_retries_even_without_git_tree() {
    struct NoTreeTimeoutOrch {
        id: QuarkId,
        calls: usize,
        tasks: Arc<std::sync::Mutex<Vec<String>>>,
    }

    #[async_trait::async_trait]
    impl Quark for NoTreeTimeoutOrch {
        fn id(&self) -> QuarkId {
            self.id.clone()
        }
        fn flavor(&self) -> Flavor {
            Flavor::Orchestrator
        }
        fn energy(&self) -> hadron_lattice::EnergyState {
            hadron_lattice::EnergyState::Available
        }
        async fn excite(
            &mut self,
            turn: hadron_lattice::Projection,
        ) -> anyhow::Result<TurnOutcome> {
            self.calls += 1;
            self.tasks.lock().unwrap().push(turn.task);
            if self.calls == 1 {
                anyhow::bail!(
                    "AGY_ERROR: {{\"status\":\"DEADLINE_EXCEEDED\",\"retryable\":false,\"reason\":\"print_timeout\",\"short_error\":\"print timeout after 29m0s\"}}"
                );
            }
            Ok(TurnOutcome {
                message: Some("Recovered without git tree".into()),
                ..Default::default()
            })
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let field = dir.path().join("field.jsonl");
    let orch = QuarkId::new("cli-agy");
    crate::field::append_event(
        &field,
        &Event::new(
            Actor::Human,
            None,
            Kind::Message {
                body: "@cli-agy summarize status".to_string(),
            },
        ),
    )
    .unwrap();

    let tasks = Arc::new(std::sync::Mutex::new(Vec::new()));
    let mut engine = Engine::new(
        field.clone(),
        vec![Box::new(NoTreeTimeoutOrch {
            id: orch,
            calls: 0,
            tasks: Arc::clone(&tasks),
        })],
        8,
    );
    engine
        .run_until_quiesce()
        .await
        .expect("orchestrator without git tree must still auto-retry print_timeout");
    let recorded = tasks.lock().unwrap();
    assert_eq!(recorded.len(), 2);
    assert!(recorded[1].contains("timed out (recovery attempt 1/2)"));
}

#[tokio::test]
async fn orchestrator_unknown_crash_recovers_once_then_halts_with_unlanded_commits_and_commands() {
    struct AlwaysCrashOrch {
        id: QuarkId,
        calls: Arc<std::sync::atomic::AtomicUsize>,
        tasks: Arc<std::sync::Mutex<Vec<String>>>,
    }

    #[async_trait::async_trait]
    impl Quark for AlwaysCrashOrch {
        fn id(&self) -> QuarkId {
            self.id.clone()
        }
        fn flavor(&self) -> Flavor {
            Flavor::Orchestrator
        }
        fn energy(&self) -> hadron_lattice::EnergyState {
            hadron_lattice::EnergyState::Available
        }
        async fn excite(
            &mut self,
            turn: hadron_lattice::Projection,
        ) -> anyhow::Result<TurnOutcome> {
            let n = self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
            self.tasks.lock().unwrap().push(turn.task);
            if n == 1 {
                std::fs::write(turn.cwd.join("stranded.txt"), "unlanded work").unwrap();
                anyhow::bail!("unexpected signal 11 crash");
            }
            anyhow::bail!("second distinct crash: exit code 137");
        }
    }

    let repo = init_temp_git_repo();
    let root = repo.path().to_path_buf();

    std::fs::create_dir_all(root.join(".hadron")).unwrap();
    let field = root.join(".hadron").join("field.jsonl");
    let orch = QuarkId::new("cli-agy");
    crate::field::append_event(
        &field,
        &Event::new(
            Actor::Human,
            None,
            Kind::Message {
                body: "@cli-agy coordinate wave".to_string(),
            },
        ),
    )
    .unwrap();

    let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let tasks = Arc::new(std::sync::Mutex::new(Vec::new()));
    let mut engine = Engine::new(
        field.clone(),
        vec![Box::new(AlwaysCrashOrch {
            id: orch.clone(),
            calls: Arc::clone(&calls),
            tasks: Arc::clone(&tasks),
        })],
        8,
    )
    .with_git(root);

    assert!(
        engine.run_until_quiesce().await.is_err(),
        "second crash after MAX_ORCHESTRATOR_RECOVERY_RETRIES=1 must halt"
    );
    assert_eq!(
        calls.load(std::sync::atomic::Ordering::SeqCst),
        2,
        "expected initial attempt + 1 bounded crash recovery"
    );
    let recorded = tasks.lock().unwrap().clone();
    assert!(
        recorded[1].contains("failed unexpectedly (recovery attempt 1/1)"),
        "recovered attempt must inject crash recovery framing: {}",
        recorded[1]
    );

    let events = read_events(&field).unwrap();
    let halt_notice = events
        .iter()
        .find_map(|e| match (&e.from, e.severity, &e.kind) {
            (Actor::Gluon, Some(hadron_lattice::Severity::Error), Kind::Message { body })
                if body.contains("ORCHESTRATOR HALTED — SWARM STOPPED") =>
            {
                Some(body.as_str())
            }
            _ => None,
        })
        .expect("must emit ORCHESTRATOR HALTED — SWARM STOPPED notice");
    assert!(halt_notice.contains("Exhausted (Unknown)"), "{halt_notice}");
    assert!(halt_notice.contains("Unlanded commits: 1 commit(s) ahead of `main`"), "{halt_notice}");
    assert!(halt_notice.contains("/reboot cli-agy"), "{halt_notice}");

    let report = crate::eval::evaluate_field_events(&events, &engine.roster, &[]);
    assert_eq!(report.reliability.orchestrator_recoveries, 1);
    assert_eq!(report.reliability.orchestrator_halts, 1);
}

#[tokio::test]
async fn orchestrator_hard_quota_halts_immediately_with_sticky_bench_and_halt_notice() {
    struct CreditsOrch {
        id: QuarkId,
        calls: Arc<std::sync::atomic::AtomicUsize>,
    }

    #[async_trait::async_trait]
    impl Quark for CreditsOrch {
        fn id(&self) -> QuarkId {
            self.id.clone()
        }
        fn flavor(&self) -> Flavor {
            Flavor::Orchestrator
        }
        fn energy(&self) -> hadron_lattice::EnergyState {
            hadron_lattice::EnergyState::Available
        }
        async fn excite(
            &mut self,
            _turn: hadron_lattice::Projection,
        ) -> anyhow::Result<TurnOutcome> {
            self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            anyhow::bail!("Your AI credits balance is too low to continue.")
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let field = dir.path().join(".hadron").join("field.jsonl");
    std::fs::create_dir_all(field.parent().unwrap()).unwrap();
    let orch = QuarkId::new("cli-agy");
    crate::field::append_event(
        &field,
        &Event::new(
            Actor::Human,
            None,
            Kind::Message {
                body: "@cli-agy start".to_string(),
            },
        ),
    )
    .unwrap();

    let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let mut engine = Engine::new(
        field.clone(),
        vec![Box::new(CreditsOrch {
            id: orch,
            calls: Arc::clone(&calls),
        })],
        8,
    );

    assert!(engine.run_until_quiesce().await.is_err());
    assert_eq!(
        calls.load(std::sync::atomic::Ordering::SeqCst),
        1,
        "hard quota on orchestrator must never retry"
    );

    let events = read_events(&field).unwrap();
    let halt_notice = events
        .iter()
        .find_map(|e| match (&e.from, e.severity, &e.kind) {
            (Actor::Gluon, Some(hadron_lattice::Severity::Error), Kind::Message { body })
                if body.contains("ORCHESTRATOR HALTED — SWARM STOPPED") =>
            {
                Some(body.as_str())
            }
            _ => None,
        })
        .expect("must emit ORCHESTRATOR HALTED notice");
    assert!(halt_notice.contains("HardQuota(CreditsExhausted)"), "{halt_notice}");
    assert!(halt_notice.contains("/unbench cli-agy"), "{halt_notice}");
    assert!(halt_notice.contains("/reboot cli-agy"), "{halt_notice}");

    let report = crate::eval::evaluate_field_events(&events, &engine.roster, &[]);
    assert_eq!(report.reliability.orchestrator_recoveries, 0);
    assert_eq!(report.reliability.orchestrator_halts, 1);
}

#[test]
fn checkpoint_phrase_never_claims_a_checkpoint_that_did_not_happen() {
    assert_eq!(checkpoint_phrase(None), "no worktree to checkpoint");
    assert_eq!(checkpoint_phrase(Some(&Ok(Some("abc123".into())))), "worktree checkpointed");
    assert_eq!(checkpoint_phrase(Some(&Ok(None))), "worktree clean (nothing to checkpoint)");
    let failed = checkpoint_phrase(Some(&Err(anyhow::anyhow!("index.lock exists"))));
    assert!(failed.contains("FAILED") && failed.contains("index.lock exists"), "{failed}");
    assert!(!failed.contains("worktree checkpointed"), "{failed}");
}

#[test]
fn checkpoint_before_reports_a_real_checkpoint_failure() {
    // Not a git repository: `checkpoint_atomic_step` fails, and the phrase must say so.
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("dirty.txt"), "x").unwrap();
    let target = QuarkId::new("q");
    let tree = TurnTree {
        wt: crate::worktree::Worktree { quark: target.clone(), path: dir.path().to_path_buf(), branch: "b".into() },
        base: "main".into(),
        head_before: None,
        assignment: ulid::Ulid::new(),
    };
    let phrase = checkpoint_before(Some(&tree), &target, "WIP checkpoint before auto-retry 1/2");
    assert!(phrase.contains("FAILED"), "{phrase}");
    assert_eq!(checkpoint_before(None, &target, "x"), "no worktree to checkpoint");
}

#[test]
fn archive_superseded_branch_surfaces_failure_instead_of_swallowing_it() {
    let dir = tempfile::tempdir().unwrap();
    let wt = crate::worktree::Worktree { quark: QuarkId::new("q"), path: dir.path().to_path_buf(), branch: "quark/q/x".into() };
    assert!(archive_superseded_branch(dir.path(), &wt, "main").is_err());
}

/// A panicking turn is attributed (by task id) to its own quark only: a sibling
/// still running when it panics must finish normally, never be marked `Error`.
#[tokio::test]
async fn a_panicking_turn_errors_only_its_own_quark() {
    use hadron_lattice::{EnergyState, Projection};

    struct Boom;
    #[async_trait::async_trait]
    impl crate::quark::Quark for Boom {
        fn id(&self) -> QuarkId {
            QuarkId::new("boom")
        }
        fn flavor(&self) -> Flavor {
            Flavor::Worker
        }
        fn energy(&self) -> EnergyState {
            EnergyState::Available
        }
        async fn excite(&mut self, _turn: Projection) -> anyhow::Result<TurnOutcome> {
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            panic!("boom quark exploded");
        }
    }
    struct Slow;
    #[async_trait::async_trait]
    impl crate::quark::Quark for Slow {
        fn id(&self) -> QuarkId {
            QuarkId::new("slow")
        }
        fn flavor(&self) -> Flavor {
            Flavor::Worker
        }
        fn energy(&self) -> EnergyState {
            EnergyState::Available
        }
        async fn excite(&mut self, _turn: Projection) -> anyhow::Result<TurnOutcome> {
            tokio::time::sleep(std::time::Duration::from_millis(400)).await;
            Ok(TurnOutcome { message: Some("slow done".into()), ..Default::default() })
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let field = dir.path().join("field.jsonl");
    // One message naming both, so the two turns are dispatched concurrently.
    crate::field::append_event(
        &field,
        &Event::new(Actor::Human, None, Kind::Message { body: "@boom do X and @slow do Y".into() }),
    )
    .unwrap();
    let mut engine = Engine::new(field.clone(), vec![Box::new(Boom), Box::new(Slow)], 8);
    let err = engine.run_until_quiesce().await.expect_err("the panic surfaces");
    assert!(format!("{err:#}").contains("panicked"), "{err:#}");

    let events = read_events(&field).unwrap();
    let statuses = |id: &str| -> Vec<QuarkState> {
        events
            .iter()
            .filter(|e| e.from == Actor::Quark(QuarkId::new(id)))
            .filter_map(|e| match &e.kind {
                Kind::Status { state } => Some(*state),
                _ => None,
            })
            .collect()
    };
    assert_eq!(statuses("boom").last(), Some(&QuarkState::Error), "the panicked quark ends Error");
    assert!(!statuses("slow").contains(&QuarkState::Error), "sibling never marked Error: {:?}", statuses("slow"));
    assert!(
        events.iter().any(|e| matches!(&e.kind, Kind::Message { body } if body == "slow done")),
        "the sibling's turn still completed and reported"
    );
    assert!(
        events.iter().any(|e| matches!(&e.kind, Kind::Message { body } if body.contains("panicked") && body.contains("`boom`") && !body.contains("`slow`"))),
        "the panic notice names only the panicked quark"
    );
}
