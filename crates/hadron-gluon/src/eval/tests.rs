use super::*;
use crate::skills::builtins;
use hadron_lattice::{TokenSpend, Usage};

fn test_roster() -> Vec<QuarkCard> {
    vec![
        QuarkCard {
            id: QuarkId::new("orch"),
            display_name: Some("Agy".to_string()),
            motto: None,
            flavor: Flavor::Orchestrator,
            energy: EnergyState::Available,
            provider: "agy".to_string(),
            model: "gemini".to_string(),
            commands: Default::default(),
            energy_limit: None,
            deny_skills: vec![],
            has_forge_tools: false,
        },
        QuarkCard {
            id: QuarkId::new("opus"),
            display_name: Some("Opus".to_string()),
            motto: None,
            flavor: Flavor::Worker,
            energy: EnergyState::Available,
            provider: "claude".to_string(),
            model: "opus".to_string(),
            commands: Default::default(),
            energy_limit: None,
            deny_skills: vec![],
            has_forge_tools: false,
        },
    ]
}

fn usage_event(
    from: &str,
    turn: Ulid,
    answers: Ulid,
    input: Option<u32>,
    output: Option<u32>,
    cache_read: Option<u32>,
    cache_write: Option<u32>,
) -> Event {
    let usage = Usage {
        spend: TokenSpend {
            input,
            output,
            cache_read,
            cache_write,
        },
        context: None,
        model: Some("claude-opus".to_string()),
        quota: vec![],
    };
    Event::new(
        Actor::Quark(QuarkId::new(from)),
        None,
        Kind::EnergyReport {
            used_tokens: usage.spend.fresh().unwrap_or(0),
        },
    )
    .with_usage(usage)
    .with_turn(turn)
    .with_answers(answers)
}

#[test]
fn replay_clean_broadcast_fan_in_has_zero_misfires_and_zero_double_wakes() {
    let roster = test_roster();
    let skills = builtins();
    let broadcast = Event::new(
        Actor::Human,
        None,
        Kind::Message {
            body: "@team Let's brainstorm the update button".to_string(),
        },
    )
    .with_skill("team-brainstorm");

    let t1 = Ulid::new();
    let assign_opus = Event::new(
        Actor::Gluon,
        Some(QuarkId::new("opus")),
        Kind::Assign {
            task: "@team Let's brainstorm the update button".to_string(),
            invariants: vec![],
        },
    )
    .with_answers(broadcast.id);
    let opus_reply = Event::new(
        Actor::Quark(QuarkId::new("opus")),
        Some(QuarkId::new("orch")),
        Kind::Message {
            body: "@orchestrator We should brainstorm X and write a plan for Y".to_string(),
        },
    )
    .with_turn(t1)
    .with_answers(broadcast.id);
    let opus_usage = usage_event("opus", t1, broadcast.id, Some(200), Some(50), Some(800), Some(100));

    let t2 = Ulid::new();
    let assign_orch = Event::new(
        Actor::Gluon,
        Some(QuarkId::new("orch")),
        Kind::Assign {
            task: "@orchestrator We should brainstorm X and write a plan for Y".to_string(),
            invariants: vec![],
        },
    )
    .with_answers(opus_reply.id);
    let orch_reply = Event::new(
        Actor::Quark(QuarkId::new("orch")),
        None,
        Kind::Message {
            body: "Synthesis complete.".to_string(),
        },
    )
    .with_turn(t2)
    .with_answers(opus_reply.id);
    let orch_usage = usage_event("orch", t2, opus_reply.id, Some(300), Some(100), Some(700), None);

    let events = vec![
        broadcast,
        assign_opus,
        opus_reply,
        opus_usage,
        assign_orch,
        orch_reply,
        orch_usage,
    ];
    let report = evaluate_field_events(&events, &roster, &skills);

    assert_eq!(report.total_events, 7);
    assert_eq!(report.total_turns, 2);
    assert_eq!(report.human_messages, 1);
    assert_eq!(report.broadcast_count, 1);
    assert!(report.double_wake_incidents.is_empty());
    assert!(report.skill_misfires.is_empty());
    assert_eq!(report.skill_histogram.get("team-brainstorm"), Some(&2));
    assert_eq!(report.spend.input_tokens, 500);
    assert_eq!(report.spend.output_tokens, 150);
    assert_eq!(report.spend.cache_read_tokens, 1500);
    assert_eq!(report.spend.cache_write_tokens, 100);
    let ratio = report.cache_hit_ratio.expect("cache ratio present");
    assert!((ratio - 0.75).abs() < 1e-9, "1500 / (500 + 1500) = 0.75, got {ratio}");
}

#[test]
fn detects_broadcast_fan_in_double_wake_and_legacy_misfire_prevention() {
    let roster = test_roster();
    let skills = builtins();
    let broadcast = Event::new(
        Actor::Human,
        None,
        Kind::Message {
            body: "@team audit our prompts".to_string(),
        },
    );
    let assign_opus = Event::new(
        Actor::Gluon,
        Some(QuarkId::new("opus")),
        Kind::Assign {
            task: "@team audit our prompts".to_string(),
            invariants: vec![],
        },
    )
    .with_answers(broadcast.id);
    let opus_reply = Event::new(
        Actor::Quark(QuarkId::new("opus")),
        Some(QuarkId::new("orch")),
        Kind::Message {
            body: "@orchestrator I found bugs in brainstorming and suggest we write a plan".to_string(),
        },
    )
    .with_answers(broadcast.id);
    let assign_orch_fan_in = Event::new(
        Actor::Gluon,
        Some(QuarkId::new("orch")),
        Kind::Assign {
            task: "@orchestrator I found bugs in brainstorming and suggest we write a plan".to_string(),
            invariants: vec![],
        },
    )
    .with_answers(opus_reply.id);
    let assign_orch_double_wake = Event::new(
        Actor::Gluon,
        Some(QuarkId::new("orch")),
        Kind::Assign {
            task: "@team audit our prompts".to_string(),
            invariants: vec![],
        },
    )
    .with_answers(broadcast.id);

    let events = vec![
        broadcast.clone(),
        assign_opus,
        opus_reply,
        assign_orch_fan_in,
        assign_orch_double_wake,
    ];
    let report = evaluate_field_events(&events, &roster, &skills);

    assert_eq!(report.double_wake_incidents.len(), 1);
    assert_eq!(report.double_wake_incidents[0].actor, QuarkId::new("orch"));
    assert_eq!(report.double_wake_incidents[0].root_event_id, broadcast.id);
    assert!(report.skill_misfires.is_empty());
    assert_eq!(
        report.legacy_misfires_prevented, 1,
        "fan-in worker prose naming brainstorming/write-a-plan must be counted as prevented"
    );
}

#[test]
fn detects_recorded_skill_misfire_and_gate_outcomes_and_computes_delta() {
    let roster = test_roster();
    let skills = builtins();
    let broadcast = Event::new(
        Actor::Human,
        None,
        Kind::Message {
            body: "@team check everything".to_string(),
        },
    );
    let bad_assign = Event::new(
        Actor::Gluon,
        Some(QuarkId::new("orch")),
        Kind::Assign {
            task: "@team check everything\n\n# Skill for this turn: brainstorming\n".to_string(),
            invariants: vec![],
        },
    )
    .with_answers(broadcast.id);
    let gate_blocked = Event::new(
        Actor::Gluon,
        None,
        Kind::Message {
            body: format!("@opus {GATE_HANDBACK_MARKER} Tests failed."),
        },
    );
    let gate_passed = Event::new(
        Actor::Gluon,
        None,
        Kind::Message {
            body: "merged `quark/opus/01K` → `main` (fast-forward).".to_string(),
        },
    );

    let baseline = evaluate_field_events(
        &[broadcast.clone(), bad_assign, gate_blocked, gate_passed.clone()],
        &roster,
        &skills,
    );
    assert_eq!(baseline.skill_misfires.len(), 1);
    assert_eq!(baseline.skill_misfires[0].skill_id, "brainstorming");
    assert_eq!(baseline.gate.passed, 1);
    assert_eq!(baseline.gate.blocked, 1);
    assert!((baseline.gate.pass_rate.unwrap() - 0.5).abs() < 1e-9);

    let clean_assign = Event::new(
        Actor::Gluon,
        Some(QuarkId::new("orch")),
        Kind::Assign {
            task: "@team check everything".to_string(),
            invariants: vec![],
        },
    )
    .with_answers(broadcast.id);
    let candidate = evaluate_field_events(
        &[broadcast, clean_assign, gate_passed],
        &roster,
        &skills,
    );
    assert_eq!(candidate.skill_misfires.len(), 0);
    assert_eq!(candidate.gate.passed, 1);
    assert_eq!(candidate.gate.blocked, 0);
    assert!((candidate.gate.pass_rate.unwrap() - 1.0).abs() < 1e-9);

    let delta = EvalDelta::diff(&baseline, &candidate);
    assert_eq!(delta.skill_misfires_delta, -1);
    assert_eq!(delta.gate_blocked_delta, -1);
    assert!((delta.gate_pass_rate_delta.unwrap() - 0.5).abs() < 1e-9);

    let md = candidate.to_markdown() + &delta.to_markdown();
    assert!(md.contains("# Trajectory Evaluation Report"));
    assert!(md.contains("## Baseline Delta"));
    let json = candidate.to_json_pretty().unwrap();
    let parsed: TrajectoryEvalReport = serde_json::from_str(&json).unwrap();
    assert_eq!(parsed, candidate);
}

#[test]
fn absent_cache_telemetry_reports_none_rather_than_zero() {
    let roster = test_roster();
    let skills = builtins();
    let t1 = Ulid::new();
    let ev = usage_event("orch", t1, Ulid::new(), Some(400), Some(100), None, None);
    let report = evaluate_field_events(&[ev], &roster, &skills);
    assert_eq!(report.spend.input_tokens, 400);
    assert_eq!(report.spend.output_tokens, 100);
    assert_eq!(report.spend.turns_with_cache_telemetry, 0);
    assert_eq!(report.cache_hit_ratio, None);
}

#[test]
fn evaluate_skills_prefers_recorded_assign_skill_over_resimulation() {
    let roster = test_roster();
    let skills = builtins();

    // 1. Clean ground-truth match: Assign.skill agrees with selector.
    let h1 = Event::new(
        Actor::Human,
        None,
        Kind::Message {
            body: "@opus write a plan for task X".to_string(),
        },
    );
    let a1 = Event::new(
        Actor::Gluon,
        Some(QuarkId::new("opus")),
        Kind::Assign {
            task: "@opus write a plan for task X".to_string(),
            invariants: vec![],
        },
    )
    .with_answers(h1.id)
    .with_skill("writing-plans");

    // 2. Historical selector misfire recorded on Assign.skill (`release` on a benign task)
    //    must appear in both histogram (`release`) and misfires even when today's selector
    //    returns None.
    let h2 = Event::new(
        Actor::Human,
        None,
        Kind::Message {
            body: "@opus investigate released binary crash".to_string(),
        },
    );
    let a2 = Event::new(
        Actor::Gluon,
        Some(QuarkId::new("opus")),
        Kind::Assign {
            task: "@opus investigate released binary crash".to_string(),
            invariants: vec![],
        },
    )
    .with_answers(h2.id)
    .with_skill("release");

    // 3. Explicit annotation mismatch: human asked for `/debate`, Assign recorded `brainstorming`.
    let h3 = Event::new(
        Actor::Human,
        None,
        Kind::Message {
            body: "@opus compare option A and B".to_string(),
        },
    )
    .with_skill("debate");
    let a3 = Event::new(
        Actor::Gluon,
        Some(QuarkId::new("opus")),
        Kind::Assign {
            task: "@opus compare option A and B".to_string(),
            invariants: vec![],
        },
    )
    .with_answers(h3.id)
    .with_skill("brainstorming");

    let report = evaluate_field_events(&[h1, a1, h2, a2, h3, a3], &roster, &skills);
    assert_eq!(report.skill_histogram.get("writing-plans"), Some(&1));
    assert_eq!(report.skill_histogram.get("release"), Some(&1));
    assert_eq!(report.skill_histogram.get("brainstorming"), Some(&1));
    assert_eq!(report.skill_misfires.len(), 1);
    assert_eq!(report.skill_misfires[0].skill_id, "brainstorming");
    assert!(report.skill_misfires[0]
        .reason
        .contains("explicit annotation `debate`"));
    assert_eq!(report.selector_version_drift.len(), 1);
    assert_eq!(report.selector_version_drift[0].skill_id, "release");
    assert!(report.selector_version_drift[0]
        .reason
        .contains("differs from current selector"));
    let md = report.to_markdown();
    assert!(md.contains("| Selector version drift | 1 |"));
    assert!(md.contains("## Selector Version Drift"));
}

#[test]
fn evaluate_gate_outcomes_prefers_structured_receipt_without_double_counting() {
    let roster = test_roster();
    let skills = builtins();

    let branch_a = "quark/opus/01AAA";
    // Turn 1 on branch_a: pre-gate FAILED receipt + Gluon handback prose (same turn).
    let worker_fail = Event::new(
        Actor::Quark(QuarkId::new("opus")),
        Some(QuarkId::new("orch")),
        Kind::Message {
            body: "@orchestrator attempt 1".to_string(),
        },
    )
    .with_receipt(format!(
        "branch: `{branch_a}` | head: `11111111` | files (1): `a.rs` | gate: `FAILED`"
    ).into());
    let gluon_handback = Event::new(
        Actor::Gluon,
        Some(QuarkId::new("opus")),
        Kind::Message {
            body: format!(
                "@opus {GATE_HANDBACK_MARKER} merge of `{branch_a}` blocked: tests failed."
            ),
        },
    );
    // Turn 2 on branch_a (retry): pre-gate passed receipt + Gluon merged prose.
    let worker_pass = Event::new(
        Actor::Quark(QuarkId::new("opus")),
        Some(QuarkId::new("orch")),
        Kind::Message {
            body: "@orchestrator fixed".to_string(),
        },
    )
    .with_receipt(format!(
        "branch: `{branch_a}` | head: `22222222` | files (1): `a.rs` | gate: `passed`"
    ).into());
    let gluon_merged_a = Event::new(
        Actor::Gluon,
        None,
        Kind::Message {
            body: format!("merged `{branch_a}` → `main` (fast-forward)."),
        },
    );
    // Read-only turn (`no commits`) must NOT count as passed or blocked.
    let worker_readonly = Event::new(
        Actor::Quark(QuarkId::new("opus")),
        Some(QuarkId::new("orch")),
        Kind::Message {
            body: "@orchestrator read-only audit".to_string(),
        },
    )
    .with_receipt(
        "branch: `quark/opus/01RO` | head: `33333333` | changes: `none` | gate: `no commits`"
            .into(),
    );
    // Orchestrator / legacy turn with no receipt falls back to Gluon prose.
    let gluon_merged_orch = Event::new(
        Actor::Gluon,
        None,
        Kind::Message {
            body: "merged `quark/orch/01BBB` → `main` (fast-forward).".to_string(),
        },
    );

    let report = evaluate_field_events(
        &[
            worker_fail,
            gluon_handback,
            worker_pass,
            gluon_merged_a,
            worker_readonly,
            gluon_merged_orch,
        ],
        &roster,
        &skills,
    );
    assert_eq!(report.gate.passed, 2);
    assert_eq!(report.gate.blocked, 1);
    let rate = report.gate.pass_rate.expect("gate pass rate");
    assert!((rate - (2.0 / 3.0)).abs() < 1e-9, "got {rate}");
}

#[test]
fn evaluate_gate_outcomes_and_latency_counts_orchestrator_receipts_without_double_counting() {
    let roster = test_roster();
    let skills = builtins();

    let branch_orch = "quark/orch/01SELF";
    let orch_pass = Event::new(
        Actor::Quark(QuarkId::new("orch")),
        None,
        Kind::Message {
            body: "**Done**: landed self slice".to_string(),
        },
    )
    .with_receipt(hadron_lattice::WorkerReceipt::from_parts(
        branch_orch,
        Some("deadbeef"),
        &["crates/hadron-gluon/src/engine/turn.rs".to_string()],
        hadron_lattice::GateVerdict::Passed,
        Some(42.5),
    ));
    let gluon_merged = Event::new(
        Actor::Gluon,
        None,
        Kind::Message {
            body: format!("merged `{branch_orch}` → `main` (fast-forward)."),
        },
    );

    let report = evaluate_field_events(&[orch_pass, gluon_merged], &roster, &skills);
    assert_eq!(report.gate.passed, 1, "must not double-count receipt + Gluon prose");
    assert_eq!(report.gate.blocked, 0);
    assert_eq!(report.gate_latency.samples, 1);
    let p50 = report
        .gate_latency
        .p50_secs
        .expect("orchestrator receipt gate_secs must populate gate_latency");
    assert!((p50 - 42.5).abs() < 1e-6, "got {p50}");
}

#[test]
fn evaluates_runtime_reliability_counters_deltas_and_markdown() {
    let roster = test_roster();
    let skills = builtins();

    let events = vec![
        // 1. Two failed turns (`Kind::Status { state: QuarkState::Error }`).
        Event::new(
            Actor::Quark(QuarkId::new("opus")),
            None,
            Kind::Status {
                state: QuarkState::Error,
            },
        ),
        Event::new(
            Actor::Quark(QuarkId::new("opus")),
            None,
            Kind::Status {
                state: QuarkState::Error,
            },
        ),
        // 2. Stream error auto-retry + rapid-identical notice.
        Event::new(
            Actor::Gluon,
            None,
            Kind::Message {
                body: "Quark `opus` hit a transient turn stall/error (quark stream failed with error steps); worktree checkpointed, session reset, and auto-retrying assignment (attempt 1/2)…".to_string(),
            },
        ),
        Event::new(
            Actor::Gluon,
            None,
            Kind::Message {
                body: "not auto-retrying opus: identical failure within 120s of the last attempt — deterministic, not transient".to_string(),
            },
        ),
        // 3. Quota depleted/benched skips (both cooldown and token-limit forms).
        Event::new(
            Actor::Gluon,
            Some(QuarkId::new("orch")),
            Kind::Message {
                body: "Quark `@opus` is depleted/benched (benched until 2026-12-02 17:03Z); skipping dispatch — available peers: @Agy.".to_string(),
            },
        ),
        Event::new(
            Actor::Gluon,
            None,
            Kind::Message {
                body: "Quark opus is depleted (exceeded 500000 tokens).".to_string(),
            },
        ),
        // 4. Worktree refusal on detached HEAD (must count once even though both phrases appear).
        Event::new(
            Actor::Gluon,
            None,
            Kind::Message {
                body: "refusing to excite cli-agy: its worktree is not usable — worktree /repo/.hadron/trees/cli-agy is on a detached HEAD — a quark's commits there would be unreachable".to_string(),
            },
        ),
        // 5. Combined Rule 1 Liveness + Evidence Claim advisory (must increment both).
        Event::new(
            Actor::Gluon,
            None,
            Kind::Message {
                body: "Merge-gate advisory for `@opus`:\n- **Rule 1 Liveness Advisory**: 1/3 new `pub` symbol(s) have no detected production caller: `foo`.\n- **Evidence Claim Advisory**: report claims a pass but the gate FAILED (non-blocking).".to_string(),
            },
        ),
        // 6. Standalone Rule 1 Liveness advisory.
        Event::new(
            Actor::Gluon,
            None,
            Kind::Message {
                body: "Merge-gate advisory for `@orch`:\n- **Rule 1 Liveness Advisory**: 2/4 new `pub` symbol(s) have no detected production caller: `bar`.".to_string(),
            },
        ),
        // Negative controls: non-Gluon prose and gate-handback test logs must NOT count.
        Event::new(
            Actor::Human,
            None,
            Kind::Message {
                body: "Rule 1 Liveness Advisory and Evidence Claim Advisory and is depleted/benched and its worktree is not usable".to_string(),
            },
        ),
        Event::new(
            Actor::Quark(QuarkId::new("opus")),
            Some(QuarkId::new("orch")),
            Kind::Message {
                body: "Discussing auto-retrying assignment and worktree is on a detached HEAD".to_string(),
            },
        ),
        Event::new(
            Actor::Gluon,
            Some(QuarkId::new("opus")),
            Kind::Message {
                body: format!(
                    "@opus {GATE_HANDBACK_MARKER}\nfailed test output: Rule 1 Liveness Advisory / Evidence Claim Advisory / its worktree is not usable"
                ),
            },
        ),
    ];

    let baseline = evaluate_field_events(&events, &roster, &skills);
    assert_eq!(
        baseline.reliability,
        RuntimeReliabilitySummary {
            turn_errors: 2,
            stream_error_retries: 2,
            quota_depleted_skips: 2,
            worktree_errors: 1,
            liveness_advisories: 2,
            evidence_claim_advisories: 1,
            orchestrator_recoveries: 0,
            orchestrator_halts: 0,
            turn_errors_by_class: BTreeMap::new(),
            liveness_advisory_symbols: BTreeMap::from([
                ("bar".to_string(), 1),
                ("foo".to_string(), 1),
            ]),
            evidence_advisory_reasons: BTreeMap::from([(
                "report claims a pass but the gate FAILED".to_string(),
                1,
            )]),
        }
    );

    let candidate = evaluate_field_events(&events[..1], &roster, &skills);
    assert_eq!(candidate.reliability.turn_errors, 1);
    assert_eq!(candidate.reliability.stream_error_retries, 0);

    let delta = EvalDelta::diff(&baseline, &candidate);
    assert_eq!(delta.turn_errors_delta, -1);
    assert_eq!(delta.stream_error_retries_delta, -2);
    assert_eq!(delta.quota_depleted_skips_delta, -2);
    assert_eq!(delta.worktree_errors_delta, -1);
    assert_eq!(delta.liveness_advisories_delta, -2);
    assert_eq!(delta.evidence_claim_advisories_delta, -1);

    let report_md = baseline.to_markdown();
    assert!(report_md.contains("| Turn errors / stream retries | 2 / 2 |"));
    assert!(report_md.contains("| Quota-depleted skips / worktree errors | 2 / 1 |"));
    assert!(report_md.contains("| Advisories (Rule 1 liveness / evidence claim) | 2 / 1 |"));

    let delta_md = delta.to_markdown();
    assert!(delta_md.contains("| Turn errors / stream retries | -1 / -2 |"));
    assert!(delta_md.contains("| Quota-depleted skips / worktree errors | -2 / -1 |"));
    assert!(delta_md.contains("| Advisories (Rule 1 liveness / evidence claim) | -2 / -1 |"));
}

#[test]
fn eval_counts_both_direct_and_broadcast_quota_depleted_skips() {
    let roster = test_roster();
    let skills = builtins();
    let events = vec![
        Event::new(
            Actor::Gluon,
            None,
            Kind::Message {
                body: "Skipped depleted/benched `@cli-agy-2` on `@team` broadcast (benched (sticky): credits exhausted)."
                    .to_string(),
            },
        )
        .with_severity(hadron_lattice::Severity::Info),
        Event::new(
            Actor::Gluon,
            Some(QuarkId::new("orch")),
            Kind::Message {
                body: "Quark `@opus` is depleted/benched (benched until 2026-12-02 17:03Z); skipping dispatch — available peers: @Agy."
                    .to_string(),
            },
        )
        .with_severity(hadron_lattice::Severity::Warning),
        // Negative control: non-Gluon prose mentioning the marker must not count.
        Event::new(
            Actor::Human,
            None,
            Kind::Message {
                body: "Skipped depleted/benched `@cli-agy-2` on `@team` broadcast".to_string(),
            },
        ),
    ];

    let report = evaluate_field_events(&events, &roster, &skills);
    assert_eq!(report.reliability.quota_depleted_skips, 2);
}

#[test]
fn eval_counts_orchestrator_recoveries_and_halts_and_merges_reports() {
    let roster = test_roster();
    let skills = builtins();
    let events = vec![
        Event::new(
            Actor::Gluon,
            None,
            Kind::Message {
                body: "Orchestrator `orch` hit a turn timeout/stall (print_timeout); worktree checkpointed, session reset, and auto-retrying assignment (orchestrator recovery 1/2)…".to_string(),
            },
        )
        .with_severity(hadron_lattice::Severity::Warning),
        Event::new(
            Actor::Gluon,
            None,
            Kind::Message {
                body: "Orchestrator `orch` crashed unexpectedly (exit 137); worktree checkpointed, session reset, and recovering assignment (orchestrator recovery 1/1)…".to_string(),
            },
        )
        .with_severity(hadron_lattice::Severity::Warning),
        Event::new(
            Actor::Gluon,
            None,
            Kind::Message {
                body: "ORCHESTRATOR HALTED — SWARM STOPPED\nOrchestrator `orch` hit an unrecoverable `HardQuota(CreditsExhausted)` failure".to_string(),
            },
        )
        .with_severity(hadron_lattice::Severity::Error),
        // Negative controls: non-Gluon prose and gate handback logs must not count.
        Event::new(
            Actor::Human,
            None,
            Kind::Message {
                body: "ORCHESTRATOR HALTED — SWARM STOPPED (orchestrator recovery 1/1)".to_string(),
            },
        ),
        Event::new(
            Actor::Gluon,
            Some(QuarkId::new("opus")),
            Kind::Message {
                body: format!(
                    "@opus {GATE_HANDBACK_MARKER}\ntest output: ORCHESTRATOR HALTED — SWARM STOPPED"
                ),
            },
        ),
    ];

    let r1 = evaluate_field_events(&events, &roster, &skills);
    assert_eq!(r1.reliability.stream_error_retries, 1);
    assert_eq!(r1.reliability.orchestrator_recoveries, 2);
    assert_eq!(r1.reliability.orchestrator_halts, 1);

    let r2 = evaluate_field_events(&events[..1], &roster, &skills);
    let merged = merge_reports(&[r1.clone(), r2.clone()]);
    assert_eq!(merged.reliability.orchestrator_recoveries, 3);
    assert_eq!(merged.reliability.orchestrator_halts, 1);

    let delta = EvalDelta::diff(&r2, &r1);
    assert_eq!(delta.orchestrator_recoveries_delta, 1);
    assert_eq!(delta.orchestrator_halts_delta, 1);
    assert!(r1.to_markdown().contains("| Orchestrator (recoveries / halts) | 2 / 1 |"));
    assert!(delta.to_markdown().contains("| Orchestrator (recoveries / halts) | +1 / +1 |"));
}

#[test]
fn deserializes_legacy_v1_report_without_reliability_field() {
    let legacy_json = r#"{
        "schema_version": 1,
        "total_events": 10,
        "total_turns": 2,
        "human_messages": 1,
        "broadcast_count": 0,
        "double_wake_incidents": [],
        "skill_histogram": {},
        "turns_without_skill": 0,
        "skill_misfires": [],
        "legacy_misfires_prevented": 0,
        "spend": {
            "input_tokens": 100,
            "output_tokens": 50,
            "cache_read_tokens": 0,
            "cache_write_tokens": 0,
            "turns_with_usage": 1,
            "turns_with_cache_telemetry": 0
        },
        "cache_hit_ratio": null,
        "gate": {
            "passed": 1,
            "blocked": 0,
            "pass_rate": 1.0
        }
    }"#;

    let parsed: TrajectoryEvalReport =
        serde_json::from_str(legacy_json).expect("legacy v1 JSON must deserialize");
    assert_eq!(parsed.schema_version, EVAL_SCHEMA_VERSION);
    assert_eq!(parsed.reliability, RuntimeReliabilitySummary::default());
    assert_eq!(parsed.gate.red_team_blocks, 0);
    assert_eq!(parsed.gate.invariant_lint_blocks, 0);
    assert_eq!(parsed.gate.rebase_conflicts, 0);
    assert_eq!(parsed.gate.test_failures, 0);
    assert!(
        parsed
            .to_markdown()
            .contains(&crate::adapter::prompt::daemon_build_stamp()),
        "eval Markdown output must surface daemon_build_stamp()"
    );
}

#[test]
fn evaluate_gate_outcomes_breaks_down_block_causes_without_double_counting() {
    let roster = test_roster();
    let skills = builtins();

    let branch_test = "quark/opus/01TEST";
    let branch_rebase = "quark/opus/01REBASE";
    let branch_redteam = "quark/opus/01REDTEAM";
    let branch_inv = "quark/opus/01INV";

    let events = vec![
        // 1. Test failure receipt + matching Gluon handback (must count once as test_failures).
        Event::new(
            Actor::Quark(QuarkId::new("opus")),
            Some(QuarkId::new("orch")),
            Kind::Message {
                body: "@orchestrator test attempt".to_string(),
            },
        )
        .with_receipt(format!(
            "branch: `{branch_test}` | head: `11111111` | files (1): `a.rs` | gate: `FAILED`"
        ).into()),
        Event::new(
            Actor::Gluon,
            Some(QuarkId::new("opus")),
            Kind::Message {
                body: format!(
                    "@opus {GATE_HANDBACK_MARKER}\n\nmerge of `{branch_test}` blocked: the workspace tests are red on this branch."
                ),
            },
        ),
        // 2. Pre-gate rebase conflict receipt + matching Gluon handback (must count once as rebase_conflicts).
        Event::new(
            Actor::Quark(QuarkId::new("opus")),
            Some(QuarkId::new("orch")),
            Kind::Message {
                body: "@orchestrator conflict attempt".to_string(),
            },
        )
        .with_receipt(format!(
            "branch: `{branch_rebase}` | head: `22222222` | files (1): `b.rs` | gate: `conflicted`"
        ).into()),
        Event::new(
            Actor::Gluon,
            Some(QuarkId::new("opus")),
            Kind::Message {
                body: format!(
                    "@opus {GATE_HANDBACK_MARKER}\n\ncould not merge `{branch_rebase}` → `main`: rebasing onto `main` conflicts."
                ),
            },
        ),
        // 3. RedTeamAuditor rejection after pre-gate passed receipt.
        Event::new(
            Actor::Quark(QuarkId::new("opus")),
            Some(QuarkId::new("orch")),
            Kind::Message {
                body: "@orchestrator redteam attempt".to_string(),
            },
        )
        .with_receipt(format!(
            "branch: `{branch_redteam}` | head: `33333333` | files (1): `c.rs` | gate: `passed`"
        ).into()),
        Event::new(
            Actor::Gluon,
            Some(QuarkId::new("opus")),
            Kind::Message {
                body: format!(
                    "@opus {GATE_HANDBACK_MARKER}\n\ncould not merge `{branch_redteam}` → `main`:\n\nMerge gate rejected by RedTeamAuditor: 1 critical, 0 high security vulnerability(ies) found."
                ),
            },
        ),
        // 4. InvariantLinter rejection in Gluon prose.
        Event::new(
            Actor::Gluon,
            Some(QuarkId::new("opus")),
            Kind::Message {
                body: format!(
                    "@opus {GATE_HANDBACK_MARKER}\n\ncould not merge `{branch_inv}` → `main`:\n\nMerge gate rejected by InvariantLinter:\n- Invariant `SSOT Atomic Write Guard` violated"
                ),
            },
        ),
    ];

    let report = evaluate_field_events(&events, &roster, &skills);
    assert_eq!(report.gate.passed, 1);
    assert_eq!(report.gate.blocked, 4);
    assert_eq!(report.gate.red_team_blocks, 1);
    assert_eq!(report.gate.invariant_lint_blocks, 1);
    assert_eq!(report.gate.rebase_conflicts, 1);
    assert_eq!(report.gate.test_failures, 1);
    let md = report.to_markdown();
    assert!(
        md.contains("| Gate blocks (red-team / invariant / rebase / test) | 1 / 1 / 1 / 1 |"),
        "{md}"
    );
}

#[test]
fn independent_workflow_contradiction_flags_non_worktree_using_git_worktrees() {
    let roster = test_roster();
    let skills = builtins();

    // 1. Contradiction: `using-git-worktrees` assigned on an `executing-plans` turn without `/using-git-worktrees`.
    let h1 = Event::new(
        Actor::Human,
        None,
        Kind::Message {
            body: "@opus execute Task 1 of .hadron/docs/plans/plan.md (`executing-plans`)"
                .to_string(),
        },
    );
    let a1 = Event::new(
        Actor::Gluon,
        Some(QuarkId::new("opus")),
        Kind::Assign {
            task: "@opus execute Task 1 of .hadron/docs/plans/plan.md (executing-plans) in isolated workspace".to_string(),
            invariants: vec![],
        },
    )
    .with_answers(h1.id)
    .with_skill("using-git-worktrees");

    // 2. Explicit `/using-git-worktrees` is allowed and NOT flagged.
    let h2 = Event::new(
        Actor::Human,
        None,
        Kind::Message {
            body: "@opus /using-git-worktrees isolate feature".to_string(),
        },
    );
    let a2 = Event::new(
        Actor::Gluon,
        Some(QuarkId::new("opus")),
        Kind::Assign {
            task: "@opus /using-git-worktrees isolate feature".to_string(),
            invariants: vec![],
        },
    )
    .with_answers(h2.id)
    .with_skill("using-git-worktrees");

    // 3. Genuine worktree provisioning phrasing without conflicting workflow is NOT flagged.
    let h3 = Event::new(
        Actor::Human,
        None,
        Kind::Message {
            body: "@opus create a worktree for spike".to_string(),
        },
    );
    let a3 = Event::new(
        Actor::Gluon,
        Some(QuarkId::new("opus")),
        Kind::Assign {
            task: "@opus create a worktree for spike".to_string(),
            invariants: vec![],
        },
    )
    .with_answers(h3.id)
    .with_skill("using-git-worktrees");

    let report = evaluate_field_events(&[h1, a1, h2, a2, h3, a3], &roster, &skills);
    assert_eq!(report.skill_misfires.len(), 1, "{:?}", report.skill_misfires);
    assert_eq!(report.skill_misfires[0].skill_id, "using-git-worktrees");
    assert!(
        report.skill_misfires[0]
            .reason
            .contains("workflow contradiction"),
        "{}",
        report.skill_misfires[0].reason
    );
}

#[test]
fn evaluate_field_with_recent_aggregates_newest_n_archives_plus_active() {
    let dir = tempfile::tempdir().unwrap();
    let hadron_dir = dir.path().join(".hadron");
    let sessions_dir = hadron_dir.join("sessions");
    std::fs::create_dir_all(sessions_dir.join("20261130_100000")).unwrap();
    std::fs::create_dir_all(sessions_dir.join("20261201_100000")).unwrap();
    std::fs::create_dir_all(sessions_dir.join("20261202_100000")).unwrap();

    let write_one = |path: &Path, body: &str, err: bool| {
        let h = Event::new(
            Actor::Human,
            None,
            Kind::Message {
                body: body.to_string(),
            },
        );
        hadron_lattice::io::append_event(path, &h).unwrap();
        if err {
            let st = Event::new(
                Actor::Quark(QuarkId::new("opus")),
                None,
                Kind::Status {
                    state: QuarkState::Error,
                },
            );
            hadron_lattice::io::append_event(path, &st).unwrap();
        }
    };

    // Oldest archive (excluded when --recent 2)
    write_one(
        &sessions_dir.join("20261130_100000").join("field.jsonl"),
        "@team oldest ignored",
        true,
    );
    // Two newest archives (included)
    write_one(
        &sessions_dir.join("20261201_100000").join("field.jsonl"),
        "@opus recent one",
        true,
    );
    write_one(
        &sessions_dir.join("20261202_100000").join("field.jsonl"),
        "@team recent two",
        false,
    );
    // Active field (always included)
    let active_field = hadron_dir.join("field.jsonl");
    write_one(&active_field, "@opus active message", false);

    let report = evaluate_field_with_recent(&active_field, None, 2).unwrap();
    assert_eq!(report.human_messages, 3);
    assert_eq!(report.broadcast_count, 1);
    assert_eq!(report.reliability.turn_errors, 1);
    assert_eq!(report.total_events, 4);

    let zero_recent = evaluate_field_with_recent(&active_field, None, 0).unwrap();
    assert_eq!(zero_recent.human_messages, 1);
    assert_eq!(zero_recent.total_events, 1);
}

#[test]
fn evaluate_recent_archives_only_excludes_active_field_and_returns_count() {
    let tmp = tempfile::tempdir().unwrap();
    let hadron_dir = tmp.path().join(".hadron");
    let sessions_dir = hadron_dir.join("sessions");
    std::fs::create_dir_all(&hadron_dir).unwrap();

    let write_session = |path: &Path, msg: &str, turn_errors: usize| {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let ev = Event::new(
            Actor::Human,
            None,
            Kind::Message {
                body: msg.to_string(),
            },
        );
        hadron_lattice::io::append_event(path, &ev).unwrap();
        for _ in 0..turn_errors {
            let st = Event::new(
                Actor::Quark(QuarkId::new("opus")),
                None,
                Kind::Status {
                    state: QuarkState::Error,
                },
            );
            hadron_lattice::io::append_event(path, &st).unwrap();
        }
    };

    let active_field = hadron_dir.join("field.jsonl");
    // Active session has 4 turn errors — must NEVER leak into the archived baseline.
    write_session(&active_field, "@opus active regression", 4);

    // No sessions directory yet -> Ok(None).
    assert!(evaluate_recent_archives_only(&active_field, None, 5)
        .unwrap()
        .is_none());

    // Add 3 archives (oldest has 5 errors, 2 newest have 1 error each).
    write_session(
        &sessions_dir.join("20261130_100000").join("field.jsonl"),
        "@opus oldest",
        5,
    );
    write_session(
        &sessions_dir.join("20261201_100000").join("field.jsonl"),
        "@opus recent one",
        1,
    );
    write_session(
        &sessions_dir.join("20261202_100000").join("field.jsonl"),
        "@opus recent two",
        1,
    );

    assert!(evaluate_recent_archives_only(&active_field, None, 0)
        .unwrap()
        .is_none());

    let (count_2, rep_2) = evaluate_recent_archives_only(&active_field, None, 2)
        .unwrap()
        .expect("2 newest archives expected");
    assert_eq!(count_2.get(), 2);
    assert_eq!(rep_2.human_messages, 2);
    assert_eq!(
        rep_2.reliability.turn_errors, 2,
        "active session's 4 turn errors and oldest archive's 5 errors must be excluded"
    );

    let (count_5, rep_5) = evaluate_recent_archives_only(&active_field, None, 5)
        .unwrap()
        .expect("all 3 archives expected");
    assert_eq!(count_5.get(), 3);
    assert_eq!(rep_5.human_messages, 3);
    assert_eq!(
        rep_5.reliability.turn_errors, 7,
        "sum across 3 archives only (5 + 1 + 1), strictly excluding active session"
    );
}

#[test]
fn evaluate_skills_flags_worker_reply_skill_hijack_and_allows_clean_reply() {
    let roster = test_roster();
    let skills = builtins();

    let dispatch = Event::new(
        Actor::Quark(QuarkId::new("orch")),
        Some(QuarkId::new("opus")),
        Kind::Message {
            body: "@opus execute Task 1".to_string(),
        },
    );
    let worker_report = Event::new(
        Actor::Quark(QuarkId::new("opus")),
        Some(QuarkId::new("orch")),
        Kind::Message {
            body: "@orchestrator Done.\n- **Risks**: fixed merge gate security audit bug.".to_string(),
        },
    )
    .with_answers(dispatch.id);

    // Historical hijacked Assign (recorded `security-review` from worker prose) must be flagged as misfire.
    let hijacked_assign = Event::new(
        Actor::Gluon,
        Some(QuarkId::new("orch")),
        Kind::Assign {
            task: "@orchestrator Done.\n- **Risks**: fixed merge gate security audit bug.".to_string(),
            invariants: vec![],
        },
    )
    .with_answers(worker_report.id)
    .with_skill("security-review");

    let hijacked_report = evaluate_field_events(
        &[dispatch.clone(), worker_report.clone(), hijacked_assign],
        &roster,
        &skills,
    );
    assert_eq!(hijacked_report.skill_misfires.len(), 1);
    assert_eq!(hijacked_report.skill_misfires[0].skill_id, "security-review");

    // Clean Assign (no skill) on the same worker report must yield 0 misfires and 0 skills selected.
    let clean_assign = Event::new(
        Actor::Gluon,
        Some(QuarkId::new("orch")),
        Kind::Assign {
            task: "@orchestrator Done.\n- **Risks**: fixed merge gate security audit bug.".to_string(),
            invariants: vec![],
        },
    )
    .with_answers(worker_report.id);

    let clean_report = evaluate_field_events(
        &[dispatch, worker_report, clean_assign],
        &roster,
        &skills,
    );
    assert!(clean_report.skill_misfires.is_empty(), "{:?}", clean_report.skill_misfires);
    assert!(clean_report.skill_histogram.is_empty(), "{:?}", clean_report.skill_histogram);
}

#[test]
fn evaluate_gate_outcomes_classifies_audit_rejected_receipts_and_upgrades_legacy_conflicted() {
    let roster = test_roster();
    let skills = builtins();
    let events = vec![
        // 1. New typed RedTeam receipt (plus matching Gluon handback — counted once as red_team_blocks).
        Event::new(
            Actor::Quark(QuarkId::new("opus")),
            Some(QuarkId::new("orch")),
            Kind::Message { body: "@orchestrator secret attempt".to_string() },
        )
        .with_receipt("branch: `quark/opus/01RT1` | head: `11111111` | files (1): `k.rs` | gate: `rejected (red-team)`".into()),
        Event::new(
            Actor::Gluon,
            Some(QuarkId::new("opus")),
            Kind::Message {
                body: format!(
                    "@opus {GATE_HANDBACK_MARKER}\n\ncould not merge `quark/opus/01RT1` → `main`:\n\nMerge gate rejected by RedTeamAuditor: 1 high"
                ),
            },
        ),
        // 2. New typed InvariantLinter & ProjectRules receipts.
        Event::new(
            Actor::Quark(QuarkId::new("opus")),
            Some(QuarkId::new("orch")),
            Kind::Message { body: "@orchestrator lint attempt".to_string() },
        )
        .with_receipt("branch: `quark/opus/01INV1` | head: `22222222` | files (1): `a.rs` | gate: `rejected (invariant)`".into()),
        Event::new(
            Actor::Quark(QuarkId::new("opus")),
            Some(QuarkId::new("orch")),
            Kind::Message { body: "@orchestrator rule attempt".to_string() },
        )
        .with_receipt("branch: `quark/opus/01RULE1` | head: `33333333` | files (1): `b.rs` | gate: `rejected (rule)`".into()),
        // 3. Legacy pre-split receipt (`gate: conflicted`) paired with RedTeamAuditor handback.
        Event::new(
            Actor::Quark(QuarkId::new("opus")),
            Some(QuarkId::new("orch")),
            Kind::Message { body: "@orchestrator legacy redteam".to_string() },
        )
        .with_receipt("branch: `quark/opus/01LEG1` | head: `44444444` | files (1): `c.rs` | gate: `conflicted`".into()),
        Event::new(
            Actor::Gluon,
            Some(QuarkId::new("opus")),
            Kind::Message {
                body: format!(
                    "@opus {GATE_HANDBACK_MARKER}\n\ncould not merge `quark/opus/01LEG1` → `main`:\n\nMerge gate rejected by RedTeamAuditor: 0 critical, 1 high"
                ),
            },
        ),
        // 4. Genuine rebase conflict remains counted as rebase_conflicts.
        Event::new(
            Actor::Quark(QuarkId::new("opus")),
            Some(QuarkId::new("orch")),
            Kind::Message { body: "@orchestrator genuine conflict".to_string() },
        )
        .with_receipt("branch: `quark/opus/01CONF1` | head: `55555555` | files (1): `d.rs` | gate: `conflicted`".into()),
        Event::new(
            Actor::Gluon,
            Some(QuarkId::new("opus")),
            Kind::Message {
                body: format!(
                    "@opus {GATE_HANDBACK_MARKER}\n\ncould not merge `quark/opus/01CONF1` → `main`:\n\nrebasing onto `main` conflicts in `d.rs`"
                ),
            },
        ),
    ];

    let report = evaluate_field_events(&events, &roster, &skills);
    assert_eq!(report.gate.blocked, 5);
    assert_eq!(report.gate.red_team_blocks, 2);
    assert_eq!(report.gate.invariant_lint_blocks, 2);
    assert_eq!(report.gate.rebase_conflicts, 1);
    assert_eq!(report.gate.test_failures, 0);
}

#[test]
fn evaluate_gate_outcomes_classifies_rejected_audit_and_already_on_base() {
    let roster = test_roster();
    let skills = builtins();
    let events = vec![
        Event::new(
            Actor::Quark(QuarkId::new("opus")),
            Some(QuarkId::new("orch")),
            Kind::Message {
                body: "@orchestrator audit unavailable".to_string(),
            },
        )
        .with_receipt(WorkerReceipt::from_parts(
            "quark/opus/01AUD",
            Some("aaaa1111"),
            &["a.rs".to_string()],
            GateVerdict::Rejected {
                reason: "audit".to_string(),
            },
            Some(0.4),
        )),
        Event::new(
            Actor::Quark(QuarkId::new("opus")),
            Some(QuarkId::new("orch")),
            Kind::Message {
                body: "@orchestrator already landed".to_string(),
            },
        )
        .with_receipt(WorkerReceipt::from_parts(
            "quark/opus/01BASE",
            Some("bbbb2222"),
            &[],
            GateVerdict::AlreadyOnBase,
            Some(1.2),
        )),
    ];

    let report = evaluate_field_events(&events, &roster, &skills);
    assert_eq!(report.gate.passed, 1);
    assert_eq!(report.gate.blocked, 1);
    assert_eq!(report.gate.audit_blocks, 1);
    assert_eq!(report.gate.red_team_blocks, 0);
    assert_eq!(report.gate.invariant_lint_blocks, 0);
    assert_eq!(report.gate_latency.samples, 2);
    let md = report.to_markdown();
    assert!(md.contains("| Gate audit blocks (fail-closed) | 1 |"), "{md}");
}

#[test]
fn evaluate_latency_summary_computes_turn_and_gate_percentiles_and_markdown() {
    let roster = test_roster();
    let skills = builtins();
    let base = chrono::DateTime::parse_from_rfc3339("2026-12-11T15:00:00Z")
        .unwrap()
        .with_timezone(&chrono::Utc);

    let mut events = Vec::new();
    // 3 turns lasting 10s, 20s, and 50s, with gate durations 2.0s, 4.0s, 10.0s.
    for (idx, (turn_secs, gate_secs)) in [(10i64, 2.0f64), (20, 4.0), (50, 10.0)]
        .into_iter()
        .enumerate()
    {
        let turn_id = Ulid::new();
        let start = base + chrono::Duration::seconds(idx as i64 * 100);
        let end = start + chrono::Duration::seconds(turn_secs);

        let mut excited = Event::new(
            Actor::Quark(QuarkId::new("opus")),
            None,
            Kind::Status {
                state: QuarkState::Excited,
            },
        );
        excited.ts = start;
        events.push(excited);

        let mut reply = Event::new(
            Actor::Quark(QuarkId::new("opus")),
            Some(QuarkId::new("orch")),
            Kind::Message {
                body: format!("@orchestrator task {idx} done"),
            },
        )
        .with_turn(turn_id)
        .with_receipt(WorkerReceipt::from_parts(
            format!("quark/opus/01T{idx}"),
            Some("12345678"),
            &["src/lib.rs".to_string()],
            GateVerdict::Passed,
            Some(gate_secs),
        ));
        reply.ts = end - chrono::Duration::seconds(1);
        events.push(reply);

        let mut ground = Event::new(
            Actor::Quark(QuarkId::new("opus")),
            None,
            Kind::Status {
                state: QuarkState::Ground,
            },
        )
        .with_turn(turn_id);
        ground.ts = end;
        events.push(ground);
    }

    let report = evaluate_field_events(&events, &roster, &skills);
    assert_eq!(report.schema_version, EVAL_SCHEMA_VERSION);
    assert_eq!(report.turn_latency.samples, 3);
    assert!((report.turn_latency.p50_secs.unwrap() - 20.0).abs() < 1e-6);
    assert!((report.turn_latency.p90_secs.unwrap() - 44.0).abs() < 1e-6);
    assert!((report.turn_latency.max_secs.unwrap() - 50.0).abs() < 1e-6);

    assert_eq!(report.gate_latency.samples, 3);
    assert!((report.gate_latency.p50_secs.unwrap() - 4.0).abs() < 1e-6);
    assert!((report.gate_latency.p90_secs.unwrap() - 8.8).abs() < 1e-6);
    assert!((report.gate_latency.max_secs.unwrap() - 10.0).abs() < 1e-6);

    let md = report.to_markdown();
    assert!(
        md.contains("| Turn latency (p50 / p90 / max, n) | 20.0s / 44.0s / 50.0s (3) |"),
        "{md}"
    );
    assert!(
        md.contains("| Gate latency (p50 / p90 / max, n) | 4.0s / 8.8s / 10.0s (3) |"),
        "{md}"
    );

    // v1 baseline compatibility: omitting latency fields defaults cleanly.
    let mut raw: serde_json::Value = serde_json::to_value(&report).unwrap();
    let obj = raw.as_object_mut().unwrap();
    obj.remove("turn_latency");
    obj.remove("gate_latency");
    let parsed: TrajectoryEvalReport = serde_json::from_value(raw).unwrap();
    assert_eq!(parsed.turn_latency, LatencySummary::default());
    assert_eq!(parsed.gate_latency, LatencySummary::default());
}

#[test]
fn extract_turn_latency_isolates_blocked_turns_without_fifo_desync() {
    let roster = test_roster();
    let skills = builtins();
    let base = chrono::DateTime::parse_from_rfc3339("2026-12-11T15:00:00Z")
        .unwrap()
        .with_timezone(&chrono::Utc);

    let turn1 = Ulid::new();
    let turn2 = Ulid::new();

    let mk_status = |state: QuarkState, offset_secs: i64, turn: Option<Ulid>| {
        let mut ev = Event::new(
            Actor::Quark(QuarkId::new("opus")),
            None,
            Kind::Status { state },
        );
        if let Some(tid) = turn {
            ev = ev.with_turn(tid);
        }
        ev.ts = base + chrono::Duration::seconds(offset_secs);
        ev
    };

    let events = vec![
        // Turn 1: red-gate blocked after 12s (previously leaked Excited in FIFO).
        mk_status(QuarkState::Excited, 0, None),
        mk_status(QuarkState::Blocked, 12, Some(turn1)),
        // Turn 2: intermediate Thinking must NOT pop Excited; finishes Ground after 18s.
        mk_status(QuarkState::Excited, 100, None),
        mk_status(QuarkState::Thinking, 105, Some(turn2)),
        mk_status(QuarkState::Ground, 118, Some(turn2)),
    ];

    let report = evaluate_field_events(&events, &roster, &skills);
    assert_eq!(report.turn_latency.samples, 2);
    assert!(
        (report.turn_latency.p50_secs.unwrap() - 15.0).abs() < 1e-6,
        "expected exact midpoint of [12.0, 18.0], got {:?}",
        report.turn_latency
    );
    assert!(
        (report.turn_latency.max_secs.unwrap() - 18.0).abs() < 1e-6,
        "Blocked turn must not leak Excited into Turn 2 (would yield 118.0s), got {:?}",
        report.turn_latency
    );
}

#[test]
fn evaluate_recent_archives_only_computes_exact_pooled_latency_percentiles() {
    let tmp = tempfile::tempdir().unwrap();
    let hadron_dir = tmp.path().join(".hadron");
    let sessions_dir = hadron_dir.join("sessions");
    std::fs::create_dir_all(&hadron_dir).unwrap();

    let base = chrono::DateTime::parse_from_rfc3339("2026-12-11T15:00:00Z")
        .unwrap()
        .with_timezone(&chrono::Utc);

    let write_latency_session = |path: &Path, turns: &[(i64, f64)]| {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        for (idx, &(turn_secs, gate_secs)) in turns.iter().enumerate() {
            let turn_id = Ulid::new();
            let start = base + chrono::Duration::seconds(idx as i64 * 1000);
            let end = start + chrono::Duration::seconds(turn_secs);

            let mut excited = Event::new(
                Actor::Quark(QuarkId::new("opus")),
                None,
                Kind::Status {
                    state: QuarkState::Excited,
                },
            );
            excited.ts = start;
            hadron_lattice::io::append_event(path, &excited).unwrap();

            let mut reply = Event::new(
                Actor::Quark(QuarkId::new("opus")),
                Some(QuarkId::new("orch")),
                Kind::Message {
                    body: format!("@orchestrator turn {idx}"),
                },
            )
            .with_turn(turn_id)
            .with_receipt(WorkerReceipt::from_parts(
                format!("quark/opus/01POOL{idx}"),
                Some("12345678"),
                &["src/lib.rs".to_string()],
                GateVerdict::Passed,
                Some(gate_secs),
            ));
            reply.ts = end - chrono::Duration::seconds(1);
            hadron_lattice::io::append_event(path, &reply).unwrap();

            let mut ground = Event::new(
                Actor::Quark(QuarkId::new("opus")),
                None,
                Kind::Status {
                    state: QuarkState::Ground,
                },
            )
            .with_turn(turn_id);
            ground.ts = end;
            hadron_lattice::io::append_event(path, &ground).unwrap();
        }
    };

    let active_field = hadron_dir.join("field.jsonl");
    // Active session outlier must be strictly excluded from archive evaluation.
    write_latency_session(&active_field, &[(500, 99.0)]);

    // Archive 1: 3 fast turns (10s, gate 2.0s).
    write_latency_session(
        &sessions_dir.join("20261201_100000").join("field.jsonl"),
        &[(10, 2.0), (10, 2.0), (10, 2.0)],
    );
    // Archive 2: 1 slow turn (90s, gate 20.0s).
    write_latency_session(
        &sessions_dir.join("20261202_100000").join("field.jsonl"),
        &[(90, 20.0)],
    );

    let (count, report) = evaluate_recent_archives_only(&active_field, None, 5)
        .unwrap()
        .expect("2 archives expected");
    assert_eq!(count.get(), 2);

    // Pooled turns: [10, 10, 10, 90] -> p50 = 10.0 (weighted average would be 30.0), p90 = 66.0, max = 90.0.
    assert_eq!(report.turn_latency.samples, 4);
    assert!((report.turn_latency.p50_secs.unwrap() - 10.0).abs() < 1e-6);
    assert!((report.turn_latency.p90_secs.unwrap() - 66.0).abs() < 1e-6);
    assert!((report.turn_latency.max_secs.unwrap() - 90.0).abs() < 1e-6);

    // Pooled gates: [2, 2, 2, 20] -> p50 = 2.0, p90 = 14.6, max = 20.0.
    assert_eq!(report.gate_latency.samples, 4);
    assert!((report.gate_latency.p50_secs.unwrap() - 2.0).abs() < 1e-6);
    assert!((report.gate_latency.p90_secs.unwrap() - 14.6).abs() < 1e-6);
    assert!((report.gate_latency.max_secs.unwrap() - 20.0).abs() < 1e-6);
}

#[test]
fn evaluate_legacy_conflicted_refines_audit_unavailable_and_eval_delta_tracks_audit_blocks() {
    let roster = test_roster();
    let skills = builtins();

    let baseline_events = vec![
        Event::new(
            Actor::Quark(QuarkId::new("opus")),
            Some(QuarkId::new("orch")),
            Kind::Message {
                body: "@orchestrator legacy fail-closed audit".to_string(),
            },
        )
        .with_receipt(
            "branch: `quark/opus/01LAUD` | head: `aaaa1111` | files (1): `a.rs` | gate: `conflicted`"
                .into(),
        ),
        Event::new(
            Actor::Gluon,
            Some(QuarkId::new("opus")),
            Kind::Message {
                body: format!(
                    "@opus {GATE_HANDBACK_MARKER}\n\ncould not merge `quark/opus/01LAUD` → `main`:\n\nMerge gate rejected: failed to compute diff against main"
                ),
            },
        ),
    ];

    let baseline = evaluate_field_events(&baseline_events, &roster, &skills);
    assert_eq!(baseline.gate.blocked, 1);
    assert_eq!(baseline.gate.rebase_conflicts, 0);
    assert_eq!(baseline.gate.audit_blocks, 1);

    let candidate_events = vec![
        Event::new(
            Actor::Quark(QuarkId::new("opus")),
            Some(QuarkId::new("orch")),
            Kind::Message {
                body: "@orchestrator audit block 1".to_string(),
            },
        )
        .with_receipt(WorkerReceipt::from_parts(
            "quark/opus/01AUD1",
            Some("bbbb1111"),
            &["a.rs".to_string()],
            GateVerdict::Rejected {
                reason: "audit".to_string(),
            },
            Some(0.5),
        )),
        Event::new(
            Actor::Quark(QuarkId::new("opus")),
            Some(QuarkId::new("orch")),
            Kind::Message {
                body: "@orchestrator audit block 2".to_string(),
            },
        )
        .with_receipt(WorkerReceipt::from_parts(
            "quark/opus/01AUD2",
            Some("cccc2222"),
            &["b.rs".to_string()],
            GateVerdict::Rejected {
                reason: "audit".to_string(),
            },
            Some(0.7),
        )),
        Event::new(
            Actor::Quark(QuarkId::new("opus")),
            Some(QuarkId::new("orch")),
            Kind::Message {
                body: "@orchestrator audit block 3".to_string(),
            },
        )
        .with_receipt(WorkerReceipt::from_parts(
            "quark/opus/01AUD3",
            Some("dddd3333"),
            &["c.rs".to_string()],
            GateVerdict::Rejected {
                reason: "audit".to_string(),
            },
            Some(0.9),
        )),
    ];
    let candidate = evaluate_field_events(&candidate_events, &roster, &skills);
    assert_eq!(candidate.gate.audit_blocks, 3);

    let delta = EvalDelta::diff(&baseline, &candidate);
    assert_eq!(delta.audit_blocks_delta, 2);
    let md = delta.to_markdown();
    assert!(md.contains("| Gate audit blocks (fail-closed) | +2 |"), "{md}");

    // Zero delta omits the audit-blocks row from Markdown.
    let zero_delta = EvalDelta::diff(&baseline, &baseline);
    assert_eq!(zero_delta.audit_blocks_delta, 0);
    assert!(!zero_delta.to_markdown().contains("Gate audit blocks (fail-closed)"));

    // v1 compatibility: EvalDelta JSON without `audit_blocks_delta` defaults to 0.
    let mut raw = serde_json::to_value(&delta).unwrap();
    raw.as_object_mut().unwrap().remove("audit_blocks_delta");
    let parsed: EvalDelta = serde_json::from_value(raw).unwrap();
    assert_eq!(parsed.audit_blocks_delta, 0);
}

#[test]
fn extract_turn_latency_recovers_from_orphaned_excited_and_matches_turn_id_first() {
    let roster = test_roster();
    let skills = builtins();
    let base = chrono::DateTime::parse_from_rfc3339("2026-12-12T10:00:00Z")
        .unwrap()
        .with_timezone(&chrono::Utc);

    let mk_status = |state: QuarkState, offset_secs: i64, turn: Option<Ulid>| {
        let mut ev = Event::new(
            Actor::Quark(QuarkId::new("opus")),
            None,
            Kind::Status { state },
        );
        if let Some(tid) = turn {
            ev = ev.with_turn(tid);
        }
        ev.ts = base + chrono::Duration::seconds(offset_secs);
        ev
    };

    let turn_after_crash = Ulid::new();
    let turn_tagged_a = Ulid::new();
    let turn_tagged_b = Ulid::new();

    let mut reboot = Event::new(Actor::Human, Some(QuarkId::new("opus")), Kind::Reboot);
    reboot.ts = base + chrono::Duration::seconds(500);

    let events = vec![
        // Orphaned untagged Excited (daemon died before Ground) — 10 hours before next turn!
        mk_status(QuarkState::Excited, 0, None),
        // Another orphaned untagged Excited cleared by explicit Reboot.
        mk_status(QuarkState::Excited, 400, None),
        reboot,
        // Stray terminal status after reboot must not pair with pre-reboot Excited.
        mk_status(QuarkState::Ground, 510, None),
        // Real turn 10 hours later: must measure 25s, not 36025s.
        mk_status(QuarkState::Excited, 36_000, None),
        mk_status(QuarkState::Ground, 36_025, Some(turn_after_crash)),
        // Tagged turns out of order: turn_tagged_b completes before turn_tagged_a.
        mk_status(QuarkState::Excited, 37_000, Some(turn_tagged_a)),
        mk_status(QuarkState::Excited, 37_010, Some(turn_tagged_b)),
        mk_status(QuarkState::Ground, 37_015, Some(turn_tagged_b)), // 5s
        mk_status(QuarkState::Ground, 37_040, Some(turn_tagged_a)), // 40s
    ];

    let report = evaluate_field_events(&events, &roster, &skills);
    assert_eq!(report.turn_latency.samples, 3, "{:?}", report.turn_latency);
    // Sorted samples: [5.0, 25.0, 40.0] -> p50 = 25.0, max = 40.0.
    assert!((report.turn_latency.p50_secs.unwrap() - 25.0).abs() < 1e-6);
    assert!((report.turn_latency.max_secs.unwrap() - 40.0).abs() < 1e-6);
}

#[test]
fn per_quark_breakdown_attributes_turns_errors_gates_spend_latency_and_v1_compat() {
    let roster = test_roster();
    let skills = builtins();
    let base = chrono::DateTime::parse_from_rfc3339("2026-12-13T10:00:00Z")
        .unwrap()
        .with_timezone(&chrono::Utc);

    let human = Event::new(
        Actor::Human,
        None,
        Kind::Message {
            body: "@orch ship it".into(),
        },
    );
    let t_orch = Ulid::new();
    let t_opus_1 = Ulid::new();
    let t_opus_2 = Ulid::new();

    let mut orch_exc = Event::new(
        Actor::Quark(QuarkId::new("orch")),
        None,
        Kind::Status {
            state: QuarkState::Excited,
        },
    )
    .with_turn(t_orch);
    orch_exc.ts = base;

    let mut orch_msg = usage_event("orch", t_orch, human.id, Some(200), Some(50), Some(800), None);
    orch_msg.receipt = Some(WorkerReceipt {
        branch: "quark/orch/01A".into(),
        head: Some("aaaa1111".into()),
        files: vec!["src/a.rs".into()],
        extra_files: 0,
        gate: GateVerdict::Passed,
        gate_secs: Some(4.2),
    });
    orch_msg.ts = base + chrono::Duration::seconds(10);

    let mut orch_ground = Event::new(
        Actor::Quark(QuarkId::new("orch")),
        None,
        Kind::Status {
            state: QuarkState::Ground,
        },
    )
    .with_turn(t_orch);
    orch_ground.ts = base + chrono::Duration::seconds(10);

    // Matching Gluon ack for orch must not double-count orch's gate.
    let gluon_ack_orch = Event::new(
        Actor::Gluon,
        None,
        Kind::Message {
            body: "merged `quark/orch/01A` -> `main` (fast-forward).".into(),
        },
    );

    let mut opus_exc_1 = Event::new(
        Actor::Quark(QuarkId::new("opus")),
        None,
        Kind::Status {
            state: QuarkState::Excited,
        },
    )
    .with_turn(t_opus_1);
    opus_exc_1.ts = base + chrono::Duration::seconds(20);

    let mut opus_msg_1 = usage_event("opus", t_opus_1, human.id, Some(100), Some(40), Some(300), None);
    opus_msg_1.receipt = Some(WorkerReceipt {
        branch: "quark/opus/01B".into(),
        head: Some("bbbb2222".into()),
        files: vec!["src/b.rs".into()],
        extra_files: 0,
        gate: GateVerdict::Red,
        gate_secs: Some(9.5),
    });
    opus_msg_1.ts = base + chrono::Duration::seconds(50);

    let mut opus_ground_1 = Event::new(
        Actor::Quark(QuarkId::new("opus")),
        None,
        Kind::Status {
            state: QuarkState::Ground,
        },
    )
    .with_turn(t_opus_1);
    opus_ground_1.ts = base + chrono::Duration::seconds(50);

    // Second opus turn errors out after 20s and has a legacy prose-only merge line.
    let mut opus_exc_2 = Event::new(
        Actor::Quark(QuarkId::new("opus")),
        None,
        Kind::Status {
            state: QuarkState::Excited,
        },
    )
    .with_turn(t_opus_2);
    opus_exc_2.ts = base + chrono::Duration::seconds(60);

    let mut opus_err_2 = Event::new(
        Actor::Quark(QuarkId::new("opus")),
        None,
        Kind::Status {
            state: QuarkState::Error,
        },
    )
    .with_turn(t_opus_2);
    opus_err_2.ts = base + chrono::Duration::seconds(80);

    let legacy_opus_merge = Event::new(
        Actor::Gluon,
        None,
        Kind::Message {
            body: "merged `quark/opus/01C` -> `main` (fast-forward).".into(),
        },
    );

    let events = vec![
        human,
        orch_exc,
        orch_msg,
        orch_ground,
        gluon_ack_orch,
        opus_exc_1,
        opus_msg_1,
        opus_ground_1,
        opus_exc_2,
        opus_err_2,
        legacy_opus_merge,
    ];

    let report = evaluate_field_events(&events, &roster, &skills);
    assert_eq!(report.per_quark.len(), 2);

    let orch = report.per_quark.get("orch").expect("orch breakdown");
    assert_eq!(orch.turns, 1);
    assert_eq!(orch.turn_errors, 0);
    assert_eq!(orch.gate_passed, 1);
    assert_eq!(orch.gate_blocked, 0);
    assert_eq!(orch.spend.input_tokens, 200);
    assert_eq!(orch.spend.output_tokens, 50);
    assert_eq!(orch.spend.cache_read_tokens, 800);
    assert!((orch.cache_hit_ratio.unwrap() - 0.8).abs() < 1e-6);
    assert!((orch.turn_latency.p50_secs.unwrap() - 10.0).abs() < 1e-6);

    let opus = report.per_quark.get("opus").expect("opus breakdown");
    assert_eq!(opus.turns, 2);
    assert_eq!(opus.turn_errors, 1);
    assert_eq!(opus.gate_passed, 1);
    assert_eq!(opus.gate_blocked, 1);
    assert_eq!(opus.spend.input_tokens, 100);
    assert_eq!(opus.spend.output_tokens, 40);
    assert!((opus.cache_hit_ratio.unwrap() - 0.75).abs() < 1e-6);
    // Samples [20.0, 30.0] -> p50 = 25.0
    assert!((opus.turn_latency.p50_secs.unwrap() - 25.0).abs() < 1e-6);

    let md = report.to_markdown();
    assert!(md.contains("## Per-Quark Breakdown"), "{md}");
    assert!(md.contains("| `orch` | 1 | 0 | 1 / 0 | 80.0% | 10.0s | 200 / 50 |"), "{md}");
    assert!(md.contains("| `opus` | 2 | 1 | 1 / 1 | 75.0% | 25.0s | 100 / 40 |"), "{md}");

    // v1 schema compatibility: JSON missing `per_quark` deserializes cleanly.
    let mut raw = serde_json::to_value(&report).unwrap();
    raw.as_object_mut().unwrap().remove("per_quark");
    let parsed: TrajectoryEvalReport = serde_json::from_value(raw).unwrap();
    assert!(parsed.per_quark.is_empty());
}

#[test]
fn evaluate_field_with_recent_merges_per_quark_breakdown_with_exact_latency() {
    let dir = tempfile::tempdir().unwrap();
    let hadron_dir = dir.path().join(".hadron");
    let sess_dir = hadron_dir.join("sessions").join("20261213_090000");
    std::fs::create_dir_all(&sess_dir).unwrap();
    let archived_field = sess_dir.join("field.jsonl");
    let active_field = hadron_dir.join("field.jsonl");

    let base = chrono::DateTime::parse_from_rfc3339("2026-12-13T09:00:00Z")
        .unwrap()
        .with_timezone(&chrono::Utc);

    let mk_turn = |quark: &str, start_off: i64, dur_secs: i64, inp: u32, cr: u32, passed: bool| {
        let tid = Ulid::new();
        let mut exc = Event::new(
            Actor::Quark(QuarkId::new(quark)),
            None,
            Kind::Status {
                state: QuarkState::Excited,
            },
        )
        .with_turn(tid);
        exc.ts = base + chrono::Duration::seconds(start_off);

        let mut msg = usage_event(quark, tid, Ulid::new(), Some(inp), Some(10), Some(cr), None);
        msg.receipt = Some(WorkerReceipt {
            branch: format!("quark/{quark}/{tid}"),
            head: Some("deadbeef".into()),
            files: vec!["src/lib.rs".into()],
            extra_files: 0,
            gate: if passed { GateVerdict::Passed } else { GateVerdict::Red },
            gate_secs: Some(2.0),
        });
        msg.ts = base + chrono::Duration::seconds(start_off + dur_secs);

        let mut gnd = Event::new(
            Actor::Quark(QuarkId::new(quark)),
            None,
            Kind::Status {
                state: QuarkState::Ground,
            },
        )
        .with_turn(tid);
        gnd.ts = base + chrono::Duration::seconds(start_off + dur_secs);

        vec![exc, msg, gnd]
    };

    // Session 1: opus has 10s & 20s turns; orch has 5s turn.
    let mut s1 = Vec::new();
    s1.extend(mk_turn("opus", 0, 10, 100, 300, true));
    s1.extend(mk_turn("opus", 30, 20, 100, 300, false));
    s1.extend(mk_turn("orch", 60, 5, 50, 150, true));
    for ev in &s1 {
        hadron_lattice::io::append_event(&archived_field, ev).unwrap();
    }

    // Session 2 (active): opus has 90s turn (combined sorted samples [10, 20, 90] -> exact p50 = 20.0, max = 90.0).
    let s2 = mk_turn("opus", 200, 90, 200, 600, true);
    for ev in &s2 {
        hadron_lattice::io::append_event(&active_field, ev).unwrap();
    }

    let report = evaluate_field_with_recent(&active_field, None, 1).unwrap();
    let opus = report.per_quark.get("opus").expect("opus merged");
    assert_eq!(opus.turns, 3);
    assert_eq!(opus.gate_passed, 2);
    assert_eq!(opus.gate_blocked, 1);
    assert_eq!(opus.spend.input_tokens, 400);
    assert_eq!(opus.spend.cache_read_tokens, 1200);
    assert!((opus.cache_hit_ratio.unwrap() - 0.75).abs() < 1e-6);
    assert_eq!(opus.turn_latency.samples, 3);
    // True combined median of [10.0, 20.0, 90.0] is 20.0 (weighted average of [15.0 (n=2), 90.0 (n=1)] would be 40.0!).
    assert!(
        (opus.turn_latency.p50_secs.unwrap() - 20.0).abs() < 1e-6,
        "expected exact combined median 20.0, got {:?}",
        opus.turn_latency
    );
    assert!((opus.turn_latency.max_secs.unwrap() - 90.0).abs() < 1e-6);

    let orch = report.per_quark.get("orch").expect("orch merged");
    assert_eq!(orch.turns, 1);
    assert_eq!(orch.gate_passed, 1);
    assert!((orch.turn_latency.p50_secs.unwrap() - 5.0).abs() < 1e-6);
}

#[test]
fn evaluate_reliability_groups_turn_errors_and_advisories_and_merges() {
    let roster = test_roster();
    let skills = builtins();

    let s1 = vec![
        Event::new(
            Actor::Gluon,
            None,
            Kind::Message {
                body: "Quark `cli-agy` turn errored: quark stream failed with error steps: agy exited with 3: error: NOT_FOUND (code 404): Requested entity was not found.\nAGY_ERROR: {\"status\":\"NOT_FOUND\",\"error_code\":404,\"retryable\":false}".to_string(),
            },
        ),
        Event::new(
            Actor::Gluon,
            None,
            Kind::Message {
                body: "@orchestrator Quark `cli-agy-2` turn errored: Your AI credits balance is too low to continue.\n\nAuto-benched `cli-agy-2`.".to_string(),
            },
        ),
        Event::new(
            Actor::Gluon,
            None,
            Kind::Message {
                body: "Merge-gate advisory for `@opus`:\n- **Rule 1 Liveness Advisory**: 2/6 new `pub` symbol(s) have no detected production caller: `alpha_fn` (fn at `crates/a/src/lib.rs:10`), `BetaStruct` (struct at `crates/b/src/lib.rs:20`) (re-exported only) (+1 more).\n- **Evidence Claim Advisory**: report claims a pass but the gate FAILED; report ran `cargo test -p hadron-lattice`, gate ran `cargo test --workspace` (non-blocking).".to_string(),
            },
        ),
    ];

    let s2 = vec![
        Event::new(
            Actor::Gluon,
            None,
            Kind::Message {
                body: "ORCHESTRATOR HALTED — SWARM STOPPED\nOrchestrator `cli-agy` hit an unrecoverable `TurnTimeout` failure: AGY_ERROR: {\"status\":\"DEADLINE_EXCEEDED\",\"reason\":\"print_timeout\",\"retryable\":false}\n\nRecovery: run `/reboot cli-agy`.".to_string(),
            },
        ),
        Event::new(
            Actor::Gluon,
            None,
            Kind::Message {
                body: "Quark `cli-agy-2` turn errored: UNAVAILABLE (code 503): No capacity available".to_string(),
            },
        ),
        Event::new(
            Actor::Gluon,
            None,
            Kind::Message {
                body: "Merge-gate advisory for `@orch`:\n- **Rule 1 Liveness Advisory**: 1/2 new `pub` symbol(s) have no detected production caller: `alpha_fn` (fn at `crates/a/src/lib.rs:10`).\n- **Evidence Claim Advisory (StaleEvidence)**: evidence [ev-4] predates HEAD commit (100s < 500s); report claims a pass; gate passed (non-blocking).".to_string(),
            },
        ),
    ];

    let r1 = evaluate_field_events(&s1, &roster, &skills);
    assert_eq!(
        r1.reliability.turn_errors_by_class,
        BTreeMap::from([
            ("HardQuota(CreditsExhausted)".to_string(), 1),
            ("NonRetryable".to_string(), 1),
        ])
    );
    assert_eq!(
        r1.reliability.liveness_advisory_symbols,
        BTreeMap::from([
            ("BetaStruct".to_string(), 1),
            ("alpha_fn".to_string(), 1),
        ])
    );
    assert_eq!(
        r1.reliability.evidence_advisory_reasons,
        BTreeMap::from([(
            "report claims a pass but the gate FAILED".to_string(),
            1,
        )])
    );

    let r2 = evaluate_field_events(&s2, &roster, &skills);
    let merged = merge_reports(&[r1, r2]);
    assert_eq!(
        merged.reliability.turn_errors_by_class,
        BTreeMap::from([
            ("HardQuota(CreditsExhausted)".to_string(), 1),
            ("ModelCapacity".to_string(), 1),
            ("NonRetryable".to_string(), 1),
            ("TurnTimeout".to_string(), 1),
        ])
    );
    assert_eq!(
        merged.reliability.liveness_advisory_symbols,
        BTreeMap::from([
            ("BetaStruct".to_string(), 1),
            ("alpha_fn".to_string(), 2),
        ])
    );
    assert_eq!(
        merged.reliability.evidence_advisory_reasons,
        BTreeMap::from([
            ("report claims a pass but the gate FAILED".to_string(), 1),
            ("stale evidence (predates HEAD commit)".to_string(), 1),
        ])
    );

    let md = merged.to_markdown();
    assert!(md.contains("| Turn errors by class |"));
    assert!(md.contains("`HardQuota(CreditsExhausted)`: 1"));
    assert!(md.contains("`NonRetryable`: 1"));
    assert!(md.contains("`TurnTimeout`: 1"));
    assert!(md.contains("| Liveness advisory symbols | `alpha_fn`: 2, `BetaStruct`: 1 |"));
    assert!(md.contains("| Evidence advisory reasons |"));
    assert!(md.contains("`stale evidence (predates HEAD commit)`: 1"));

    let empty = evaluate_field_events(&[], &roster, &skills);
    let empty_md = empty.to_markdown();
    assert!(!empty_md.contains("Turn errors by class"));
    assert!(!empty_md.contains("Liveness advisory symbols"));
    assert!(!empty_md.contains("Evidence advisory reasons"));
}

#[test]
fn deserializes_legacy_v1_report_without_breakdown_maps() {
    let v1_json = serde_json::json!({
        "schema_version": 1,
        "total_events": 12,
        "total_turns": 3,
        "human_messages": 1,
        "broadcast_count": 0,
        "double_wake_incidents": [],
        "skill_histogram": {},
        "turns_without_skill": 0,
        "skill_misfires": [],
        "legacy_misfires_prevented": 0,
        "spend": {
            "input_tokens": 100,
            "output_tokens": 50,
            "cache_read_tokens": 0,
            "cache_write_tokens": 0,
            "turns_with_usage": 1,
            "turns_with_cache_telemetry": 0
        },
        "cache_hit_ratio": null,
        "gate": {
            "passed": 1,
            "blocked": 0,
            "pass_rate": 1.0
        },
        "reliability": {
            "turn_errors": 2,
            "stream_error_retries": 1,
            "quota_depleted_skips": 0,
            "worktree_errors": 0,
            "liveness_advisories": 1,
            "evidence_claim_advisories": 1
        }
    });

    let parsed: TrajectoryEvalReport =
        serde_json::from_value(v1_json).expect("v1 report with reliability must deserialize");
    assert_eq!(parsed.reliability.turn_errors, 2);
    assert!(parsed.reliability.turn_errors_by_class.is_empty());
    assert!(parsed.reliability.liveness_advisory_symbols.is_empty());
    assert!(parsed.reliability.evidence_advisory_reasons.is_empty());

    let serialized = parsed.to_json_pretty().unwrap();
    assert!(!serialized.contains("turn_errors_by_class"));
    assert!(!serialized.contains("liveness_advisory_symbols"));
    assert!(!serialized.contains("evidence_advisory_reasons"));
}

#[test]
fn check_binary_drift_handles_alignment_mismatch_and_unknown_inputs() {
    // Aligned version and SHA -> None.
    assert_eq!(
        check_binary_drift(Some("d97bdce3"), Some("d97bdce3"), "0.34.11", Some("0.34.11")),
        None
    );
    // Short vs full SHA prefix match (case-insensitive) -> None.
    assert_eq!(
        check_binary_drift(
            Some("d97bdce3"),
            Some("D97BDCE3abcdef123456"),
            "0.34.11",
            Some("v0.34.11")
        ),
        None
    );
    // Unknown SHA or unavailable git with matching versions -> graceful None.
    assert_eq!(
        check_binary_drift(Some("unknown"), Some("d97bdce3"), "0.34.11", Some("0.34.11")),
        None
    );
    assert_eq!(
        check_binary_drift(Some("d97bdce3"), None, "0.34.11", None),
        None
    );
    assert_eq!(check_binary_drift(None, None, "0.34.11", None), None);

    // SHA mismatch only -> Some with rebuild hint.
    let sha_drift =
        check_binary_drift(Some("d208e30f"), Some("d97bdce3"), "0.34.11", Some("0.34.11"))
            .expect("sha drift must be reported");
    assert!(sha_drift.sha_mismatch);
    assert!(!sha_drift.version_mismatch);
    let warn = sha_drift.to_markdown_warning();
    assert!(warn.contains("v0.34.11 @ d208e30f"));
    assert!(warn.contains("v0.34.11 @ d97bdce3"));
    assert!(warn.contains(BINARY_DRIFT_REBUILD_HINT));

    // Version + SHA mismatch -> Some flagging both.
    let both = check_binary_drift(Some("d208e30f"), Some("d97bdce3"), "0.34.8", Some("0.34.11"))
        .expect("version and sha drift must be reported");
    assert!(both.sha_mismatch);
    assert!(both.version_mismatch);
    assert!(both.to_markdown_warning().contains("v0.34.8 @ d208e30f"));
    assert!(both.to_markdown_warning().contains("v0.34.11 @ d97bdce3"));

    // Version mismatch with git unavailable -> Some flagging version_mismatch only.
    let ver_only = check_binary_drift(Some("unknown"), None, "0.34.8", Some("0.34.11"))
        .expect("version drift must be reported");
    assert!(!ver_only.sha_mismatch);
    assert!(ver_only.version_mismatch);
    assert!(ver_only.to_markdown_warning().contains(BINARY_DRIFT_REBUILD_HINT));
}

#[test]
fn parse_workspace_version_reads_only_workspace_package_section() {
    let toml = r#"
[package]
name = "other"
version = "9.9.9"

[workspace.package]
edition = "2021"
version = "0.34.11" # release version

[workspace.dependencies]
version = "1.2.3"
"#;
    assert_eq!(parse_workspace_version(toml).as_deref(), Some("0.34.11"));
    assert_eq!(parse_workspace_version("[package]\nversion = \"1.0.0\"\n"), None);
}

#[test]
fn read_workspace_version_bounded_rejects_oversized_cargo_toml() {
    let dir = tempfile::tempdir().unwrap();
    let cargo_toml = dir.path().join("Cargo.toml");
    std::fs::write(&cargo_toml, "[workspace.package]\nversion = \"1.2.3\"\n").unwrap();
    assert_eq!(read_workspace_version_bounded(dir.path()).as_deref(), Some("1.2.3"));

    let padding = "#".repeat(MAX_WORKSPACE_CARGO_TOML_BYTES + 16);
    std::fs::write(
        &cargo_toml,
        format!("[workspace.package]\nversion = \"1.2.3\"\n{padding}\n"),
    )
    .unwrap();
    assert_eq!(read_workspace_version_bounded(dir.path()), None);
}

#[test]
fn detect_binary_drift_is_graceful_outside_git_repo() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(detect_binary_drift(dir.path()), None);
}

#[test]
fn detect_binary_drift_skips_unrelated_git_repos() {
    let dir = tempfile::tempdir().unwrap();
    let run_git = |args: &[&str]| {
        let mut cmd = hadron_lattice::wsl::git_command(dir.path());
        cmd.args(args);
        let out = hadron_lattice::sys::process::run_bounded(
            cmd,
            std::time::Duration::from_secs(5),
            "test git",
        )
        .expect("git command should run");
        assert!(out.success(), "git {:?} failed: {}", args, String::from_utf8_lossy(&out.stderr));
    };
    run_git(&["init", "-q"]);
    run_git(&["config", "user.email", "test@example.com"]);
    run_git(&["config", "user.name", "Test"]);
    std::fs::write(dir.path().join("README.md"), "hello\n").unwrap();
    run_git(&["add", "README.md"]);
    run_git(&["commit", "-q", "-m", "initial"]);

    // Even with a real HEAD SHA that differs from HADRON_GLUON_BUILD_SHA, a
    // non-Hadron repository must never report stale Hadron binary drift.
    assert_eq!(detect_binary_drift(dir.path()), None);
}

#[test]
fn eval_and_trend_reports_render_and_serialize_binary_drift_purely() {
    let mut report = evaluate_field_events(&[], &[], &[]);
    assert_eq!(report.binary_drift, None);

    // Pure to_markdown() must NOT shell out to git or emit drift when binary_drift is None.
    let clean_md = report.to_markdown();
    assert!(!clean_md.contains("Stale `hadron-gluon` binary"));

    // skip_serializing_if = "Option::is_none" omits binary_drift from baseline JSON.
    let clean_json = report.to_json_pretty().expect("serialize eval report");
    assert!(!clean_json.contains("binary_drift"));

    // Backwards-compatible deserialization of legacy JSON without binary_drift.
    let parsed_legacy: TrajectoryEvalReport =
        serde_json::from_str(&clean_json).expect("deserialize legacy eval JSON");
    assert_eq!(parsed_legacy.binary_drift, None);

    // When attached, drift renders in Markdown and serializes in JSON.
    let drift = check_binary_drift(Some("d208e30f"), Some("cd996d6e"), "0.34.8", Some("0.34.12"))
        .expect("drift must be constructed");
    report.binary_drift = Some(drift.clone());
    let drift_md = report.to_markdown();
    assert!(drift_md.contains("Stale `hadron-gluon` binary"));
    assert!(drift_md.contains(BINARY_DRIFT_REBUILD_HINT));
    let drift_json = report.to_json_pretty().expect("serialize eval report with drift");
    let roundtrip: TrajectoryEvalReport =
        serde_json::from_str(&drift_json).expect("roundtrip eval JSON with drift");
    assert_eq!(roundtrip.binary_drift.as_ref(), Some(&drift));

    // Same guarantees for TrajectoryTrendReport.
    let mut trend = TrajectoryTrendReport {
        schema_version: EVAL_SCHEMA_VERSION,
        requested_sessions: 3,
        sessions: vec![],
        latest_vs_previous: None,
        binary_drift: None,
    };
    assert!(!trend.to_markdown().contains("Stale `hadron-gluon` binary"));
    let clean_trend_json = trend.to_json_pretty().expect("serialize trend report");
    assert!(!clean_trend_json.contains("binary_drift"));
    let parsed_trend_legacy: TrajectoryTrendReport =
        serde_json::from_str(&clean_trend_json).expect("deserialize legacy trend JSON");
    assert_eq!(parsed_trend_legacy.binary_drift, None);

    trend.binary_drift = Some(drift.clone());
    assert!(trend.to_markdown().contains(BINARY_DRIFT_REBUILD_HINT));
    let drift_trend_json = trend.to_json_pretty().expect("serialize trend report with drift");
    let trend_roundtrip: TrajectoryTrendReport =
        serde_json::from_str(&drift_trend_json).expect("roundtrip trend JSON with drift");
    assert_eq!(trend_roundtrip.binary_drift.as_ref(), Some(&drift));
}
