use super::latest_context;
use crate::model::MessageRow;
use hadron_lattice::{ContextUsage, QuotaBucket, Usage};

fn row(from: &str, ctx: Option<u32>) -> MessageRow {
    MessageRow {
        from: from.into(),
        to: None,
        body: String::new(),
        kind_label: "status",
        usage: ctx.map(|pct| Usage {
            context: Some(ContextUsage {
                used_tokens: pct * 100,
                context_window_size: 200_000,
                used_percentage: pct as f64,
            }),
            ..Default::default()
        }),
        ts: chrono::DateTime::from_timestamp(0, 0).unwrap(),
        legacy_used_tokens: None,
        turn: None,
        severity: None,
        receipt: None,
    }
}

fn bucket(key: &str, remaining_fraction: f64, reset_time: Option<chrono::DateTime<chrono::Utc>>) -> QuotaBucket {
    QuotaBucket { key: key.into(), remaining_fraction, reset_time }
}

fn quota_row(from: &str, buckets: Vec<QuotaBucket>) -> MessageRow {
    MessageRow {
        from: from.into(),
        to: None,
        body: String::new(),
        kind_label: "status",
        usage: Some(Usage { quota: buckets, ..Default::default() }),
        ts: chrono::DateTime::from_timestamp(0, 0).unwrap(),
        legacy_used_tokens: None,
        turn: None,
        severity: None,
        receipt: None,
    }
}

#[test]
fn latest_context_skips_trailing_statusless_rows() {
    // A context-bearing turn row, then trailing status pings with no usage — the
    // exact real-field shape that hid Claude's gauge. The gauge must still find the
    // earlier reading rather than the last (context-less) row.
    let msgs = vec![
        row("acp-claude", Some(16)),
        row("acp-claude", None),
        row("acp-claude", None),
    ];
    assert_eq!(latest_context(&msgs, "acp-claude").map(|c| c.used_percentage), Some(16.0));
    // Most-recent reading wins when several exist.
    let msgs = vec![row("acp-claude", Some(9)), row("acp-claude", Some(16))];
    assert_eq!(latest_context(&msgs, "acp-claude").map(|c| c.used_percentage), Some(16.0));
    // A quark that never reported context has no gauge.
    assert!(latest_context(&[row("acp-claude", None)], "acp-claude").is_none());
}

#[test]
fn context_history_collects_the_oscillating_series_in_order() {
    use super::context_history;
    // Real shape: context rises and falls, interleaved with status-less pings and
    // another quark's rows. Only this quark's context-bearing rows, oldest first.
    let msgs = vec![
        row("acp-claude", Some(5)),
        row("acp-agy", Some(40)),
        row("acp-claude", None),
        row("acp-claude", Some(8)),
        row("acp-claude", Some(5)),
    ];
    assert_eq!(context_history(&msgs, "acp-claude"), vec![5.0, 8.0, 5.0]);
    // Fewer than two points cannot draw a line (caller falls back to the meter).
    assert_eq!(context_history(&[row("acp-claude", Some(7))], "acp-claude"), vec![7.0]);
}

#[test]
fn quota_is_live_drops_expired_buckets_only() {
    use hadron_lattice::quota::is_bucket_live;
    let now = chrono::DateTime::from_timestamp(1000, 0).unwrap();
    assert!(is_bucket_live(&bucket("claude-five_hour", 0.06, Some(now + chrono::Duration::hours(1))), now));
    assert!(!is_bucket_live(&bucket("claude-five_hour", 0.06, Some(now - chrono::Duration::hours(1))), now));
    // No reset_time at all: the provider didn't say, so there's nothing to have expired.
    assert!(is_bucket_live(&bucket("claude-five_hour", 0.06, None), now));
}

#[test]
fn quota_countdown_formats_hours_and_minutes() {
    use super::quota_countdown;
    let now = chrono::DateTime::from_timestamp(0, 0).unwrap();
    assert_eq!(quota_countdown(now + chrono::Duration::minutes(134), now), "2h 14m");
    assert_eq!(quota_countdown(now + chrono::Duration::minutes(38), now), "38m");
    // A reset time in the past never renders a negative countdown (defensive floor;
    // `latest_quota`/`quota_with_fallback` already filter these out beforehand).
    assert_eq!(quota_countdown(now - chrono::Duration::minutes(5), now), "0m");
}

#[test]
fn latest_quota_drops_a_reading_whose_reset_time_has_passed() {
    use super::latest_quota;
    let now = chrono::DateTime::from_timestamp(10_000, 0).unwrap();
    // The fossil: yesterday's reset_time, asserted as current the next day.
    let msgs = vec![quota_row(
        "acp-claude-2",
        vec![bucket("claude-five_hour", 0.06, Some(now - chrono::Duration::hours(1)))],
    )];
    assert_eq!(latest_quota(&msgs, "acp-claude-2", now), Vec::<QuotaBucket>::new());
    // A live bucket survives.
    let msgs = vec![quota_row(
        "acp-claude-2",
        vec![bucket("claude-five_hour", 0.06, Some(now + chrono::Duration::hours(1)))],
    )];
    assert_eq!(latest_quota(&msgs, "acp-claude-2", now).len(), 1);
}

#[test]
fn quota_with_fallback_prefers_own_reading_over_a_peers() {
    use super::quota_with_fallback;
    let now = chrono::DateTime::from_timestamp(10_000, 0).unwrap();
    let live = Some(now + chrono::Duration::hours(1));
    let msgs = vec![
        quota_row("acp-claude", vec![bucket("claude-five_hour", 0.40, live)]),
        quota_row("acp-claude-2", vec![bucket("claude-five_hour", 0.06, live)]),
    ];
    let same_vendor = |id: &str| id == "acp-claude" || id == "acp-claude-2";
    let (own, shared) = quota_with_fallback(&msgs, same_vendor, "acp-claude-2", now);
    assert_eq!(own.first().map(|b| b.remaining_fraction), Some(0.06));
    assert!(!shared);
}

#[test]
fn quota_with_fallback_uses_a_same_vendor_peer_when_qid_has_none() {
    use super::quota_with_fallback;
    let now = chrono::DateTime::from_timestamp(10_000, 0).unwrap();
    let live = Some(now + chrono::Duration::hours(1));
    // Only "acp-claude" ever reported quota; "acp-claude-2" never has.
    let msgs = vec![quota_row("acp-claude", vec![bucket("claude-five_hour", 0.40, live)])];
    let same_vendor = |id: &str| id == "acp-claude" || id == "acp-claude-2";
    let (fallback, shared) = quota_with_fallback(&msgs, same_vendor, "acp-claude-2", now);
    assert_eq!(fallback.first().map(|b| b.remaining_fraction), Some(0.40));
    assert!(shared);
    // A quark with no same-vendor peers at all gets nothing, not a crash.
    let (none, shared) = quota_with_fallback(&msgs, |_| false, "acp-agy", now);
    assert!(none.is_empty());
    assert!(!shared);
}

#[test]
fn quota_with_fallback_never_surfaces_a_peers_stale_reading() {
    use super::quota_with_fallback;
    let now = chrono::DateTime::from_timestamp(10_000, 0).unwrap();
    let expired = Some(now - chrono::Duration::hours(1));
    let msgs = vec![quota_row("acp-claude", vec![bucket("claude-five_hour", 0.40, expired)])];
    let same_vendor = |id: &str| id == "acp-claude" || id == "acp-claude-2";
    let (fallback, shared) = quota_with_fallback(&msgs, same_vendor, "acp-claude-2", now);
    assert!(fallback.is_empty());
    assert!(!shared);
}

#[test]
fn eval_card_formatting_and_health_badge_helpers() {
    use super::{
        actionable_dream_issue_count, dream_health_advisories, eval_cache_hit_label,
        eval_events_fingerprint, eval_gate_pass_rate_label, eval_health_badge,
        eval_roster_fingerprint, EvalHealthLevel,
    };
    use hadron_gluon::eval::{GateSummary, SpendTotals, TrajectoryEvalReport, EVAL_SCHEMA_VERSION};
    use hadron_lattice::{dream::DreamSummary, Actor, Event, Flavor, Kind, QuarkId, Seat, Team};

    assert_eq!(
        eval_gate_pass_rate_label(&GateSummary {
            passed: 0,
            blocked: 0,
            pass_rate: None,
            ..Default::default()
        }),
        "n/a (0/0)"
    );
    assert_eq!(
        eval_gate_pass_rate_label(&GateSummary {
            passed: 3,
            blocked: 1,
            pass_rate: Some(0.75),
            ..Default::default()
        }),
        "75% (3/4)"
    );
    assert_eq!(eval_cache_hit_label(None), "n/a");
    assert_eq!(eval_cache_hit_label(Some(0.625)), "62.5%");

    let mut report = TrajectoryEvalReport {
        schema_version: EVAL_SCHEMA_VERSION,
        total_events: 5,
        total_turns: 2,
        human_messages: 1,
        broadcast_count: 0,
        double_wake_incidents: vec![],
        skill_histogram: std::collections::BTreeMap::new(),
        turns_without_skill: 0,
        skill_misfires: vec![],
        selector_version_drift: vec![],
        legacy_misfires_prevented: 1,
        spend: SpendTotals::default(),
        cache_hit_ratio: Some(0.5),
        gate: GateSummary::default(),
        reliability: hadron_gluon::eval::RuntimeReliabilitySummary::default(),
        turn_latency: Default::default(),
        gate_latency: Default::default(),
        per_quark: Default::default(),
        binary_drift: None,
    };

    assert_eq!(
        eval_health_badge(None, None),
        ("Evaluating…".to_string(), EvalHealthLevel::Evaluating)
    );
    assert_eq!(
        eval_health_badge(Some(&report), None),
        ("Healthy".to_string(), EvalHealthLevel::Healthy)
    );

    let missing_dream = dream_health_advisories(None);
    assert!(missing_dream.header.contains("No maintenance summary"));
    assert!(!missing_dream.lines.is_empty());
    assert!(!missing_dream.lines[0].0);

    let clean_dream = DreamSummary {
        schema_version: hadron_lattice::dream::DREAM_SUMMARY_SCHEMA_VERSION,
        notes_scanned: 10,
        notes_cleaned: 0,
        stale_worktrees_found: 0,
        orphan_notes: vec![],
        dead_index_links: vec![],
        duplicate_index_slugs: vec![],
        cold_notes: vec![],
        oversized_feature_rows: vec![],
        timestamp: 1_700_000_000,
    };
    let clean_display = dream_health_advisories(Some(&clean_dream));
    assert!(clean_display.header.contains("10 notes scanned"));
    assert!(clean_display.header.contains("0 actionable"));
    assert_eq!(clean_display.lines.len(), 1);
    assert!(!clean_display.lines[0].0);
    assert!(clean_display.lines[0].1.contains("healthy"));

    // Cold notes alone (MCP-untracked / direct file reads) must stay Healthy and
    // never drown out the healthy status line.
    let cold_only_dream = DreamSummary {
        cold_notes: (0..239).map(|i| format!("note-{i}")).collect(),
        ..clean_dream.clone()
    };
    assert_eq!(actionable_dream_issue_count(&cold_only_dream), 0);
    assert_eq!(
        eval_health_badge(Some(&report), Some(&cold_only_dream)),
        ("Healthy".to_string(), EvalHealthLevel::Healthy)
    );
    let cold_only_display = dream_health_advisories(Some(&cold_only_dream));
    assert!(cold_only_display.header.contains("0 actionable"));
    assert_eq!(cold_only_display.lines.len(), 2);
    assert!(
        !cold_only_display.lines[0].0 && cold_only_display.lines[0].1.contains("healthy"),
        "healthy status must remain visible when only cold_notes are present"
    );
    assert!(
        !cold_only_display.lines[1].0
            && cold_only_display.lines[1].1.contains("MCP-untracked")
            && cold_only_display.lines[1].1.contains("239 note(s)"),
        "cold_notes must be labeled truthfully as MCP-untracked / low tool reads: {:?}",
        cold_only_display.lines[1]
    );

    // Orphan notes are actionable and must be highlighted and counted in badge.
    let orphan_only_dream = DreamSummary {
        orphan_notes: vec!["unindexed-note".into()],
        ..clean_dream.clone()
    };
    assert_eq!(actionable_dream_issue_count(&orphan_only_dream), 1);
    assert_eq!(
        eval_health_badge(Some(&report), Some(&orphan_only_dream)),
        ("1 advisory".to_string(), EvalHealthLevel::Warning)
    );
    let orphan_display = dream_health_advisories(Some(&orphan_only_dream));
    assert!(orphan_display.header.contains("1 actionable"));
    assert!(orphan_display
        .lines
        .iter()
        .any(|(act, txt)| *act && txt.contains("Orphan notes (unindexed)") && txt.contains("unindexed-note")));

    let dirty_dream = DreamSummary {
        stale_worktrees_found: 2,
        dead_index_links: vec!["a".into(), "b".into(), "c".into(), "d".into()],
        duplicate_index_slugs: vec!["dup".into()],
        orphan_notes: vec!["orph".into()],
        oversized_feature_rows: vec!["Chamber GUI (12100 chars)".into()],
        cold_notes: vec!["cold".into()],
        ..clean_dream
    };
    assert_eq!(actionable_dream_issue_count(&dirty_dream), 9);
    let dirty_display = dream_health_advisories(Some(&dirty_dream));
    assert!(dirty_display.header.contains("9 actionable"));
    assert!(dirty_display.lines.iter().any(|(act, txt)| *act && txt.contains("(+1 more)")));
    assert!(dirty_display.lines.iter().any(|(act, txt)| *act && txt.contains("Duplicate index slugs")));
    assert!(dirty_display.lines.iter().any(|(act, txt)| *act && txt.contains("Orphan notes (unindexed)")));
    assert!(dirty_display
        .lines
        .iter()
        .any(|(act, txt)| *act && txt.contains("Oversized features.md rows") && txt.contains("Chamber GUI")));
    assert!(dirty_display.lines.iter().any(|(act, txt)| *act && txt.contains("Stale worktrees found: 2")));
    assert!(dirty_display
        .lines
        .last()
        .is_some_and(|(act, txt)| !*act && txt.contains("MCP-untracked")));
    assert_eq!(
        eval_health_badge(Some(&report), Some(&dirty_dream)),
        ("9 advisory".to_string(), EvalHealthLevel::Warning)
    );

    report.double_wake_incidents.push(hadron_gluon::eval::DoubleWakeIncident {
        actor: QuarkId::new("acp-agy"),
        root_event_id: Event::new(Actor::Human, None, Kind::Message { body: "hi".into() }).id,
        reason: "dup".into(),
        wake_event_ids: vec![],
    });
    assert_eq!(
        eval_health_badge(Some(&report), Some(&dirty_dream)),
        ("10 alert(s)".to_string(), EvalHealthLevel::Alert)
    );

    let e1 = Event::new(Actor::Human, None, Kind::Message { body: "hi".into() });
    let e2 = Event::new(Actor::Human, None, Kind::Message { body: "there".into() });
    assert_ne!(eval_events_fingerprint(&[e1.clone()]), eval_events_fingerprint(&[e1, e2]));

    let mut t1 = Team::default();
    t1.quarks.push(Seat::cli(
        QuarkId::new("acp-agy"),
        "antigravity",
        "gemini-4-hydrogen",
        Flavor::Worker,
    ));
    let mut t2 = t1.clone();
    t2.quarks[0].flavor = Flavor::Orchestrator;
    assert_ne!(eval_roster_fingerprint(&t1), eval_roster_fingerprint(&t2));
}

#[test]
fn eval_reliability_display_and_badge_factor_in_all_six_counters() {
    use super::{
        eval_health_badge, eval_reliability_display, has_severe_reliability_error,
        reliability_issue_count, EvalHealthLevel,
    };
    use hadron_gluon::eval::{
        GateSummary, RuntimeReliabilitySummary, SpendTotals, TrajectoryEvalReport,
        EVAL_SCHEMA_VERSION,
    };

    let mut report = TrajectoryEvalReport {
        schema_version: EVAL_SCHEMA_VERSION,
        total_events: 10,
        total_turns: 4,
        human_messages: 2,
        broadcast_count: 0,
        double_wake_incidents: vec![],
        skill_histogram: std::collections::BTreeMap::new(),
        turns_without_skill: 0,
        skill_misfires: vec![],
        selector_version_drift: vec![],
        legacy_misfires_prevented: 0,
        spend: SpendTotals::default(),
        cache_hit_ratio: Some(0.9),
        gate: GateSummary::default(),
        reliability: RuntimeReliabilitySummary::default(),
        turn_latency: Default::default(),
        gate_latency: Default::default(),
        per_quark: Default::default(),
        binary_drift: None,
    };

    let clean = eval_reliability_display(&report.reliability);
    assert_eq!(reliability_issue_count(&report.reliability), 0);
    assert!(!has_severe_reliability_error(&report.reliability));
    assert!(clean.items.is_empty());
    assert!(clean.summary.contains("0 turn err"));
    assert!(clean.summary.contains("0 stream retries"));
    assert!(clean.summary.contains("0 quota skips"));
    assert!(clean.summary.contains("0 worktree err"));
    assert!(clean.summary.contains("0 liveness adv"));
    assert!(clean.summary.contains("0 evidence adv"));
    assert_eq!(
        eval_health_badge(Some(&report), None),
        ("Healthy".to_string(), EvalHealthLevel::Healthy)
    );

    // Non-severe reliability signals (retries, quota skips, advisories) elevate to Warning.
    report.reliability = RuntimeReliabilitySummary {
        turn_errors: 0,
        stream_error_retries: 2,
        quota_depleted_skips: 1,
        worktree_errors: 0,
        liveness_advisories: 3,
        evidence_claim_advisories: 1,
        ..Default::default()
    };
    assert_eq!(reliability_issue_count(&report.reliability), 7);
    assert!(!has_severe_reliability_error(&report.reliability));
    assert_eq!(
        eval_health_badge(Some(&report), None),
        ("7 advisory".to_string(), EvalHealthLevel::Warning)
    );
    let warn_display = eval_reliability_display(&report.reliability);
    assert_eq!(warn_display.items.len(), 4);
    assert!(warn_display.items.iter().all(|(lvl, _)| *lvl == EvalHealthLevel::Warning));

    // Severe reliability signals (turn_errors / worktree_errors) elevate to Alert.
    report.reliability.turn_errors = 2;
    report.reliability.worktree_errors = 1;
    assert_eq!(reliability_issue_count(&report.reliability), 10);
    assert!(has_severe_reliability_error(&report.reliability));
    assert_eq!(
        eval_health_badge(Some(&report), None),
        ("10 alert(s)".to_string(), EvalHealthLevel::Alert)
    );
    let alert_display = eval_reliability_display(&report.reliability);
    assert_eq!(alert_display.items.len(), 6);
    assert_eq!(
        alert_display.items[0],
        (EvalHealthLevel::Alert, "• Turn errors: 2".to_string())
    );
    assert_eq!(
        alert_display.items[1],
        (EvalHealthLevel::Alert, "• Worktree errors: 1".to_string())
    );
    assert!(alert_display.summary.contains("2 turn err"));
    assert!(alert_display.summary.contains("2 stream retries"));
    assert!(alert_display.summary.contains("1 quota skips"));
    assert!(alert_display.summary.contains("1 worktree err"));
    assert!(alert_display.summary.contains("3 liveness adv"));
    assert!(alert_display.summary.contains("1 evidence adv"));
}

#[test]
fn eval_reliability_display_surfaces_breakdowns_and_uses_theme_tokens() {
    use super::{
        eval_health_level_color, eval_reliability_display, format_reliability_breakdown,
        EvalHealthLevel,
    };
    use crate::theme;
    use hadron_gluon::eval::RuntimeReliabilitySummary;
    use std::collections::BTreeMap;

    let reliability = RuntimeReliabilitySummary {
        turn_errors: 4,
        liveness_advisories: 3,
        evidence_claim_advisories: 2,
        turn_errors_by_class: BTreeMap::from([
            ("TurnTimeout".to_string(), 1),
            ("HardQuota(CreditsExhausted)".to_string(), 2),
            ("NonRetryable".to_string(), 1),
        ]),
        liveness_advisory_symbols: BTreeMap::from([
            ("zeta_fn".to_string(), 1),
            ("alpha_fn".to_string(), 2),
        ]),
        evidence_advisory_reasons: BTreeMap::from([
            ("missing_command_output".to_string(), 2),
            ("zero_count_ignored".to_string(), 0),
        ]),
        ..Default::default()
    };

    let display = eval_reliability_display(&reliability);
    assert_eq!(
        display.items,
        vec![
            (
                EvalHealthLevel::Alert,
                "• Turn errors: 4 (HardQuota(CreditsExhausted): 2, NonRetryable: 1, TurnTimeout: 1)".to_string(),
            ),
            (
                EvalHealthLevel::Warning,
                "• Rule 1 liveness advisories: 3 (alpha_fn: 2, zeta_fn: 1)".to_string(),
            ),
            (
                EvalHealthLevel::Warning,
                "• Evidence claim advisories: 2 (missing_command_output: 2)".to_string(),
            ),
        ]
    );

    let many = BTreeMap::from([
        ("a".to_string(), 1),
        ("b".to_string(), 2),
        ("c".to_string(), 3),
        ("d".to_string(), 4),
        ("e".to_string(), 5),
        ("f".to_string(), 6),
        ("g".to_string(), 7),
    ]);
    assert_eq!(
        format_reliability_breakdown(&many, 6).as_deref(),
        Some("g: 7, f: 6, e: 5, d: 4, c: 3, b: 2 (+1 more)")
    );
    assert_eq!(format_reliability_breakdown(&many, 0), None);

    // Verify breakdown colors resolve via theme tokens under both dark and light presets.
    let _guard = theme::lock_obsidian_theme();
    let dark_alert = eval_health_level_color(display.items[0].0);
    let dark_warn = eval_health_level_color(display.items[1].0);
    assert_eq!(dark_alert, theme::error());
    assert_eq!(dark_warn, theme::warning());

    theme::set_active_preset(crate::config::ThemePreset::Daylight);
    let light_alert = eval_health_level_color(display.items[0].0);
    let light_warn = eval_health_level_color(display.items[1].0);
    assert_eq!(light_alert, theme::error());
    assert_eq!(light_warn, theme::warning());
    assert_ne!(light_alert, dark_alert);
    assert_ne!(light_warn, dark_warn);
}

#[test]
fn eval_reliability_surfaces_orchestrator_recoveries_and_halts_with_theme_tokens() {
    use super::{
        eval_health_badge, eval_health_level_color, eval_reliability_display,
        has_severe_reliability_error, reliability_issue_count, reliability_warning_count,
        EvalHealthLevel,
    };
    use crate::theme;
    use hadron_gluon::eval::{
        GateSummary, RuntimeReliabilitySummary, SpendTotals, TrajectoryEvalReport,
        EVAL_SCHEMA_VERSION,
    };

    let mut report = TrajectoryEvalReport {
        schema_version: EVAL_SCHEMA_VERSION,
        total_events: 12,
        total_turns: 4,
        human_messages: 2,
        broadcast_count: 0,
        double_wake_incidents: vec![],
        skill_histogram: std::collections::BTreeMap::new(),
        turns_without_skill: 0,
        skill_misfires: vec![],
        selector_version_drift: vec![],
        legacy_misfires_prevented: 0,
        spend: SpendTotals::default(),
        cache_hit_ratio: Some(0.85),
        gate: GateSummary::default(),
        reliability: RuntimeReliabilitySummary {
            orchestrator_recoveries: 2,
            ..Default::default()
        },
        turn_latency: Default::default(),
        gate_latency: Default::default(),
        per_quark: Default::default(),
        binary_drift: None,
    };

    // Recoveries alone are Warning-level advisories (never severe alerts).
    assert_eq!(reliability_warning_count(&report.reliability), 2);
    assert_eq!(reliability_issue_count(&report.reliability), 2);
    assert!(!has_severe_reliability_error(&report.reliability));
    assert_eq!(
        eval_health_badge(Some(&report), None),
        ("2 advisory".to_string(), EvalHealthLevel::Warning)
    );
    let rec_display = eval_reliability_display(&report.reliability);
    assert!(rec_display.summary.contains("2 orch recoveries"));
    assert!(rec_display.summary.contains("0 orch halts"));
    assert_eq!(
        rec_display.items,
        vec![(
            EvalHealthLevel::Warning,
            "• Orchestrator recoveries: 2".to_string(),
        )]
    );

    // Orchestrator halts elevate reliability and badge severity to Alert.
    report.reliability.orchestrator_halts = 1;
    assert_eq!(reliability_warning_count(&report.reliability), 2);
    assert_eq!(reliability_issue_count(&report.reliability), 3);
    assert!(has_severe_reliability_error(&report.reliability));
    assert_eq!(
        eval_health_badge(Some(&report), None),
        ("3 alert(s)".to_string(), EvalHealthLevel::Alert)
    );
    let halt_display = eval_reliability_display(&report.reliability);
    assert!(halt_display.summary.contains("2 orch recoveries"));
    assert!(halt_display.summary.contains("1 orch halts"));
    assert_eq!(
        halt_display.items,
        vec![
            (
                EvalHealthLevel::Alert,
                "• Orchestrator halts: 1".to_string(),
            ),
            (
                EvalHealthLevel::Warning,
                "• Orchestrator recoveries: 2".to_string(),
            ),
        ]
    );

    // Verify Alert/Warning tokens resolve via theme::error()/theme::warning() across dark & light presets.
    let _guard = theme::lock_obsidian_theme();
    let dark_halt = eval_health_level_color(halt_display.items[0].0);
    let dark_rec = eval_health_level_color(halt_display.items[1].0);
    assert_eq!(dark_halt, theme::error());
    assert_eq!(dark_rec, theme::warning());
    assert_ne!(dark_halt, theme::danger());

    theme::set_active_preset(crate::config::ThemePreset::Daylight);
    let light_halt = eval_health_level_color(halt_display.items[0].0);
    let light_rec = eval_health_level_color(halt_display.items[1].0);
    assert_eq!(light_halt, theme::error());
    assert_eq!(light_rec, theme::warning());
    assert_ne!(light_halt, dark_halt);
    assert_ne!(light_rec, dark_rec);
}

#[test]
fn eval_health_level_color_uses_theme_error_not_danger() {
    use super::{eval_health_level_color, EvalHealthLevel};
    use crate::theme;

    let _guard = theme::lock_obsidian_theme();
    let evaluating = eval_health_level_color(EvalHealthLevel::Evaluating);
    let healthy = eval_health_level_color(EvalHealthLevel::Healthy);
    let warning = eval_health_level_color(EvalHealthLevel::Warning);
    let alert = eval_health_level_color(EvalHealthLevel::Alert);

    assert_eq!(evaluating, theme::text_muted());
    assert_eq!(healthy, theme::success());
    assert_eq!(warning, theme::warning());
    assert_eq!(alert, theme::error());
    assert_ne!(
        alert,
        theme::danger(),
        "Stats alerts must use theme::error(), never window-close theme::danger()"
    );
}

#[test]
fn eval_scope_labels_archives_and_cache_invalidation() {
    use super::{eval_roster_fingerprint, eval_scope_fingerprint};
    use crate::app::{CachedEvalReport, EvalScope};
    use crate::model::SessionInfo;
    use hadron_gluon::eval::{
        GateSummary, RuntimeReliabilitySummary, SpendTotals, TrajectoryEvalReport,
        EVAL_SCHEMA_VERSION,
    };
    use hadron_lattice::{Actor, Event, Kind, Team};

    assert_eq!(
        EvalScope::ALL.map(EvalScope::label),
        ["Current", "Last 5", "Last 10"]
    );
    assert_eq!(
        EvalScope::ALL.map(EvalScope::recent_archives),
        [0, 5, 10]
    );

    let e1 = Event::new(Actor::Human, None, Kind::Message { body: "hi".into() });
    let e2 = Event::new(Actor::Human, None, Kind::Message { body: "next".into() });
    let s1 = SessionInfo {
        id: "20261206_100000".into(),
        name: None,
    };
    let s2 = SessionInfo {
        id: "20261206_090000".into(),
        name: Some("Sprint 1".into()),
    };

    let fp_cur = eval_scope_fingerprint(&[e1.clone()], &[s1.clone()], 10, EvalScope::Current);
    let fp_cur_with_extra_archive = eval_scope_fingerprint(
        &[e1.clone()],
        &[s1.clone(), s2.clone()],
        18,
        EvalScope::Current,
    );
    assert_eq!(
        fp_cur, fp_cur_with_extra_archive,
        "Current scope must ignore archive list changes"
    );

    let fp_r5_one = eval_scope_fingerprint(&[e1.clone()], &[s1.clone()], 10, EvalScope::Recent5);
    let fp_r5_two =
        eval_scope_fingerprint(&[e1.clone()], &[s1.clone(), s2], 18, EvalScope::Recent5);
    assert_ne!(fp_cur, fp_r5_one, "Scope must separate cache keys");
    assert_ne!(
        fp_r5_one, fp_r5_two,
        "Recent5 fingerprint must invalidate when recent archived sessions change"
    );
    assert_ne!(
        fp_r5_one,
        eval_scope_fingerprint(&[e1, e2], &[s1], 10, EvalScope::Recent5),
        "Recent5 fingerprint must invalidate when active events change"
    );

    let roster_fp = eval_roster_fingerprint(&Team::default());
    let cached = CachedEvalReport {
        scope: EvalScope::Recent5,
        events_fingerprint: fp_r5_one,
        roster_fingerprint: roster_fp,
        report: TrajectoryEvalReport {
            schema_version: EVAL_SCHEMA_VERSION,
            total_events: 1,
            total_turns: 1,
            human_messages: 1,
            broadcast_count: 0,
            double_wake_incidents: vec![],
            skill_histogram: std::collections::BTreeMap::new(),
            turns_without_skill: 0,
            skill_misfires: vec![],
            selector_version_drift: vec![],
            legacy_misfires_prevented: 0,
            spend: SpendTotals::default(),
            cache_hit_ratio: None,
            gate: GateSummary::default(),
            reliability: RuntimeReliabilitySummary::default(),
            turn_latency: Default::default(),
            gate_latency: Default::default(),
            per_quark: Default::default(),
            binary_drift: None,
        },
        baseline_delta: None,
    };
    assert!(cached.matches(EvalScope::Recent5, fp_r5_one, roster_fp));
    assert!(!cached.matches(EvalScope::Current, fp_r5_one, roster_fp));
    assert!(!cached.matches(EvalScope::Recent10, fp_r5_one, roster_fp));
    assert!(!cached.matches(EvalScope::Recent5, fp_r5_two, roster_fp));
    assert!(!cached.matches(EvalScope::Recent5, fp_r5_one, roster_fp.wrapping_add(1)));
}

#[test]
fn eval_trend_pills_formatting_polarity_and_tokens() {
    use super::{
        eval_current_vs_archive_baseline, eval_trend_pills, eval_trend_tone_color,
        EvalTrendPill, EvalTrendTone,
    };
    use crate::theme;
    use hadron_gluon::eval::{
        GateSummary, RuntimeReliabilitySummary, SkillMisfire, SpendTotals,
        TrajectoryEvalReport, EVAL_SCHEMA_VERSION,
    };
    use hadron_lattice::{Actor, Event, Kind, QuarkId};

    let make_report = |events: usize,
                       turns: usize,
                       gate_rate: Option<f64>,
                       cache_rate: Option<f64>,
                       misfires: usize,
                       reliability: RuntimeReliabilitySummary| {
        let misfire_vec = (0..misfires)
            .map(|i| SkillMisfire {
                actor: QuarkId::new("acp-agy"),
                event_id: Event::new(Actor::Human, None, Kind::Message { body: format!("m{i}") })
                    .id,
                skill_id: "brainstorming".into(),
                reason: "misfire".into(),
            })
            .collect();
        TrajectoryEvalReport {
            schema_version: EVAL_SCHEMA_VERSION,
            total_events: events,
            total_turns: turns,
            human_messages: 1,
            broadcast_count: 0,
            double_wake_incidents: vec![],
            skill_histogram: std::collections::BTreeMap::new(),
            turns_without_skill: 0,
            skill_misfires: misfire_vec,
            selector_version_drift: vec![],
            legacy_misfires_prevented: 0,
            spend: SpendTotals::default(),
            cache_hit_ratio: cache_rate,
            gate: GateSummary {
                passed: 0,
                blocked: 0,
                pass_rate: gate_rate,
                ..Default::default()
            },
            reliability,
            turn_latency: Default::default(),
            gate_latency: Default::default(),
            per_quark: Default::default(),
            binary_drift: None,
        }
    };

    // Empty current turns, zero archived sessions, or empty archives -> None.
    let empty_cur = make_report(0, 0, None, None, 0, RuntimeReliabilitySummary::default());
    let empty_hist = make_report(0, 0, None, None, 0, RuntimeReliabilitySummary::default());
    let hist_1 = make_report(
        50,
        10,
        Some(0.80),
        Some(0.70),
        2,
        RuntimeReliabilitySummary {
            liveness_advisories: 3,
            ..Default::default()
        },
    );
    let nz = |n| std::num::NonZeroUsize::new(n).unwrap();
    assert!(eval_current_vs_archive_baseline(nz(1), &hist_1, &empty_cur).is_none());
    assert!(eval_current_vs_archive_baseline(nz(2), &empty_hist, &hist_1).is_none());

    // Improved current vs 1 archived session: higher rates + fewer misfires & reliability issues.
    let improved_cur = make_report(
        20,
        5,
        Some(0.95),
        Some(0.825),
        0,
        RuntimeReliabilitySummary {
            liveness_advisories: 1,
            ..Default::default()
        },
    );
    let improved_delta = eval_current_vs_archive_baseline(nz(1), &hist_1, &improved_cur)
        .expect("archived history must yield baseline comparison");
    assert_eq!(
        eval_trend_pills(&improved_delta),
        vec![
            EvalTrendPill {
                label: "Gate +15.0 pp".into(),
                tone: EvalTrendTone::Improved,
            },
            EvalTrendPill {
                label: "Cache +12.5 pp".into(),
                tone: EvalTrendTone::Improved,
            },
            EvalTrendPill {
                label: "Misfires -2".into(),
                tone: EvalTrendTone::Improved,
            },
            EvalTrendPill {
                label: "Reliability -2".into(),
                tone: EvalTrendTone::Improved,
            },
        ]
    );

    // Apples-to-apples multi-session archive average:
    // 5 archived sessions with 10 misfires total (2.0/session) and 5 turn errors (1.0/session),
    // compared against 1 current session with 3 misfires (+1 vs avg) and 2 turn errors (+1 vs avg).
    // Comparing against the raw 5-session sum would falsely show Misfires -7 / Reliability -3!
    let hist_5 = make_report(
        250,
        50,
        Some(0.80),
        Some(0.70),
        10,
        RuntimeReliabilitySummary {
            turn_errors: 5,
            liveness_advisories: 15,
            ..Default::default()
        },
    );
    let regressed_cur = make_report(
        15,
        4,
        Some(0.65),
        Some(0.66),
        3,
        RuntimeReliabilitySummary {
            turn_errors: 2,
            liveness_advisories: 3,
            ..Default::default()
        },
    );
    let regressed_delta = eval_current_vs_archive_baseline(nz(5), &hist_5, &regressed_cur)
        .expect("5 archived sessions must yield per-session comparison");
    assert_eq!(
        eval_trend_pills(&regressed_delta),
        vec![
            EvalTrendPill {
                label: "Gate -15.0 pp".into(),
                tone: EvalTrendTone::Regressed,
            },
            EvalTrendPill {
                label: "Cache -4.0 pp".into(),
                tone: EvalTrendTone::Warning,
            },
            EvalTrendPill {
                label: "Misfires +1".into(),
                tone: EvalTrendTone::Warning,
            },
            EvalTrendPill {
                label: "Reliability +1".into(),
                tone: EvalTrendTone::Regressed,
            },
        ]
    );

    // Fractional per-session average: 5 archives with 2 total misfires (0.4/session) and
    // 2 total turn errors (0.4/session) vs current with 1 misfire (+0.6) and 1 turn error (+0.6).
    let hist_5_frac = make_report(
        100,
        25,
        Some(1.0),
        None,
        2,
        RuntimeReliabilitySummary {
            turn_errors: 2,
            ..Default::default()
        },
    );
    let cur_frac = make_report(
        20,
        5,
        Some(1.0),
        None,
        1,
        RuntimeReliabilitySummary {
            turn_errors: 1,
            ..Default::default()
        },
    );
    let frac_delta = eval_current_vs_archive_baseline(nz(5), &hist_5_frac, &cur_frac).unwrap();
    assert_eq!(
        eval_trend_pills(&frac_delta),
        vec![
            EvalTrendPill {
                label: "Gate 0.0 pp".into(),
                tone: EvalTrendTone::Neutral,
            },
            EvalTrendPill {
                label: "Misfires +0.6".into(),
                tone: EvalTrendTone::Warning,
            },
            EvalTrendPill {
                label: "Reliability +0.6".into(),
                tone: EvalTrendTone::Regressed,
            },
        ]
    );

    // Deadband near-zero rates normalize to Neutral 0.0 pp without "-0.0 pp", non-finite rates
    // are skipped, and severe turn error rise is never masked when net reliability delta is 0.
    let mut edge_delta = eval_current_vs_archive_baseline(nz(1), &hist_1, &hist_1).unwrap();
    edge_delta.rate_delta.gate_pass_rate_delta = Some(-0.0001);
    edge_delta.rate_delta.cache_hit_ratio_delta = Some(f64::NAN);
    edge_delta.turn_errors_per_session_delta = 1.0;
    edge_delta.reliability_per_session_delta = 0.0;
    assert_eq!(
        eval_trend_pills(&edge_delta),
        vec![
            EvalTrendPill {
                label: "Gate 0.0 pp".into(),
                tone: EvalTrendTone::Neutral,
            },
            EvalTrendPill {
                label: "Misfires 0".into(),
                tone: EvalTrendTone::Neutral,
            },
            EvalTrendPill {
                label: "Reliability 0".into(),
                tone: EvalTrendTone::Regressed,
            },
        ]
    );

    // Soft reliability increase (advisories only) maps to Warning, not Regressed.
    let mut soft_delta = eval_current_vs_archive_baseline(nz(1), &hist_1, &hist_1).unwrap();
    soft_delta.rate_delta.gate_pass_rate_delta = None;
    soft_delta.rate_delta.cache_hit_ratio_delta = None;
    soft_delta.reliability_per_session_delta = 2.0;
    assert_eq!(
        eval_trend_pills(&soft_delta),
        vec![
            EvalTrendPill {
                label: "Misfires 0".into(),
                tone: EvalTrendTone::Neutral,
            },
            EvalTrendPill {
                label: "Reliability +2".into(),
                tone: EvalTrendTone::Warning,
            },
        ]
    );

    // Color tokens must match theme::success / warning / error / text_muted (never danger).
    let _guard = theme::lock_obsidian_theme();
    assert_eq!(eval_trend_tone_color(EvalTrendTone::Neutral), theme::text_muted());
    assert_eq!(eval_trend_tone_color(EvalTrendTone::Improved), theme::success());
    assert_eq!(eval_trend_tone_color(EvalTrendTone::Warning), theme::warning());
    assert_eq!(eval_trend_tone_color(EvalTrendTone::Regressed), theme::error());
    assert_ne!(
        eval_trend_tone_color(EvalTrendTone::Regressed),
        theme::danger(),
        "Eval trend regression pills must use theme::error(), never theme::danger()"
    );
}

#[test]
fn eval_current_vs_archive_baseline_temp_repo_never_self_cancels_or_dilutes() {
    use super::{
        eval_current_vs_archive_baseline, eval_trend_pills, EvalTrendPill, EvalTrendTone,
    };
    use hadron_gluon::eval::{evaluate_field_file, evaluate_recent_archives_only};
    use hadron_lattice::{Actor, Event, Kind, QuarkId, QuarkState};

    let tmp = tempfile::tempdir().unwrap();
    let hadron_dir = tmp.path().join(".hadron");
    let sessions_dir = hadron_dir.join("sessions");
    std::fs::create_dir_all(&hadron_dir).unwrap();

    let write_session = |path: &std::path::Path, passed_gates: usize, blocked_gates: usize, turn_errors: usize| {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let ask = Event::new(
            Actor::Human,
            None,
            Kind::Message {
                body: "@opus run task".into(),
            },
        );
        hadron_lattice::io::append_event(path, &ask).unwrap();
        for i in 0..passed_gates {
            let reply = Event::new(
                Actor::Quark(QuarkId::new("opus")),
                Some(QuarkId::new("orch")),
                Kind::Message {
                    body: format!("@orchestrator ok {i}"),
                },
            )
            .with_answers(ask.id)
            .with_receipt(format!(
                "branch: `quark/opus/01PASS{i}` | head: `1111111{i}` | files (1): `a.rs` | gate: `passed`"
            ).into());
            hadron_lattice::io::append_event(path, &reply).unwrap();
        }
        for i in 0..blocked_gates {
            let reply = Event::new(
                Actor::Quark(QuarkId::new("opus")),
                Some(QuarkId::new("orch")),
                Kind::Message {
                    body: format!("@orchestrator fail {i}"),
                },
            )
            .with_answers(ask.id)
            .with_receipt(format!(
                "branch: `quark/opus/01FAIL{i}` | head: `2222222{i}` | files (1): `b.rs` | gate: `failed`"
            ).into());
            hadron_lattice::io::append_event(path, &reply).unwrap();
        }
        for _ in 0..turn_errors {
            let err = Event::new(
                Actor::Quark(QuarkId::new("opus")),
                None,
                Kind::Status {
                    state: QuarkState::Error,
                },
            );
            hadron_lattice::io::append_event(path, &err).unwrap();
        }
    };

    // 5 archived sessions: each had 100% gate pass rate (2 passed, 0 blocked) and 1 turn error (avg 1.0/session).
    for idx in 1..=5 {
        let arch = sessions_dir
            .join(format!("2026120{idx}_100000"))
            .join("field.jsonl");
        write_session(&arch, 2, 0, 1);
    }

    // Active session regresses: 50% gate pass rate (1 passed, 1 blocked) and 3 turn errors (+2 vs archive avg).
    let active_field = hadron_dir.join("field.jsonl");
    write_session(&active_field, 1, 1, 3);

    let current = evaluate_field_file(&active_field, None).unwrap();
    assert_eq!(current.gate.pass_rate, Some(0.5));
    let (archived_count, archives) = evaluate_recent_archives_only(&active_field, None, 5)
        .unwrap()
        .expect("5 archived sessions must be discovered");
    assert_eq!(archived_count.get(), 5);
    assert_eq!(archives.gate.pass_rate, Some(1.0));
    assert_eq!(archives.reliability.turn_errors, 5);

    let baseline = eval_current_vs_archive_baseline(archived_count, &archives, &current)
        .expect("regression against 5 archived sessions must yield comparison");
    assert_eq!(
        eval_trend_pills(&baseline),
        vec![
            EvalTrendPill {
                label: "Gate -50.0 pp".into(),
                tone: EvalTrendTone::Regressed,
            },
            EvalTrendPill {
                label: "Misfires 0".into(),
                tone: EvalTrendTone::Neutral,
            },
            EvalTrendPill {
                label: "Reliability +2".into(),
                tone: EvalTrendTone::Regressed,
            },
        ],
        "Gate rate must not be diluted by active session, and Reliability must compare 3 against 5/5=1.0 (+2 Regressed), never 3-(5+3)=-5"
    );
}

#[test]
fn eval_latency_tiles_and_trend_pills_format_correctly() {
    use super::{
        eval_latency_note_and_tooltip, eval_latency_p50_label, eval_trend_pills,
        EvalTrendPill, EvalTrendTone,
    };
    use hadron_gluon::eval::{
        EvalDelta, GateSummary, LatencySummary, RuntimeReliabilitySummary, SpendTotals,
        TrajectoryEvalReport, EVAL_SCHEMA_VERSION,
    };

    let empty = LatencySummary::default();
    assert_eq!(eval_latency_p50_label(&empty), "n/a");
    assert_eq!(eval_latency_note_and_tooltip("Turn", &empty), (None, None));

    let non_finite = LatencySummary {
        samples: 2,
        p50_secs: Some(f64::NAN),
        p90_secs: Some(1.0),
        max_secs: Some(2.0),
    };
    assert_eq!(eval_latency_p50_label(&non_finite), "n/a");
    assert_eq!(eval_latency_note_and_tooltip("Gate", &non_finite), (None, None));

    let sample = LatencySummary {
        samples: 6,
        p50_secs: Some(3.42),
        p90_secs: Some(8.25),
        max_secs: Some(12.1),
    };
    assert_eq!(eval_latency_p50_label(&sample), "3.4s");
    let (note, tip) = eval_latency_note_and_tooltip("Turn", &sample);
    assert_eq!(note.as_deref(), Some("p90 8.2s / 12.1s (6)"));
    assert_eq!(
        tip.as_deref(),
        Some("Turn latency — p50: 3.4s · p90: 8.2s · max: 12.1s (n = 6)")
    );

    let arch = TrajectoryEvalReport {
        schema_version: EVAL_SCHEMA_VERSION,
        total_events: 10,
        total_turns: 3,
        human_messages: 1,
        broadcast_count: 0,
        double_wake_incidents: vec![],
        skill_histogram: std::collections::BTreeMap::new(),
        turns_without_skill: 0,
        skill_misfires: vec![],
        selector_version_drift: vec![],
        legacy_misfires_prevented: 0,
        spend: SpendTotals::default(),
        cache_hit_ratio: None,
        gate: GateSummary::default(),
        reliability: RuntimeReliabilitySummary::default(),
        turn_latency: LatencySummary {
            samples: 4,
            p50_secs: Some(10.0),
            p90_secs: Some(15.0),
            max_secs: Some(20.0),
        },
        gate_latency: LatencySummary {
            samples: 3,
            p50_secs: Some(2.0),
            p90_secs: Some(4.0),
            max_secs: Some(6.0),
        },
        per_quark: Default::default(),
        binary_drift: None,
    };
    let mut cur = arch.clone();
    cur.turn_latency.p50_secs = Some(7.5); // -2.5s Improved
    cur.gate_latency.p50_secs = Some(7.5); // +5.5s Regressed
    let mut rate_delta = EvalDelta::diff(&arch, &cur);
    rate_delta.turn_latency_p50_delta = Some(-2.5);
    rate_delta.gate_latency_p50_delta = Some(5.5);

    let baseline = super::super::EvalBaselineComparison {
        archived_sessions: std::num::NonZeroUsize::new(1).unwrap(),
        rate_delta,
        misfires_per_session_delta: 0.0,
        reliability_per_session_delta: 0.0,
        turn_errors_per_session_delta: 0.0,
        worktree_errors_per_session_delta: 0.0,
        orchestrator_halts_per_session_delta: 0.0,
        audit_blocks_per_session_delta: 0.0,
    };
    let pills = eval_trend_pills(&baseline);
    assert!(pills.contains(&EvalTrendPill {
        label: "Turn p50 -2.5s".into(),
        tone: EvalTrendTone::Improved,
    }));
    assert!(pills.contains(&EvalTrendPill {
        label: "Gate p50 +5.5s".into(),
        tone: EvalTrendTone::Regressed,
    }));

    let mut deadband = baseline.clone();
    deadband.rate_delta.turn_latency_p50_delta = Some(-0.02);
    deadband.rate_delta.gate_latency_p50_delta = Some(1.4);
    let deadband_pills = eval_trend_pills(&deadband);
    assert!(deadband_pills.contains(&EvalTrendPill {
        label: "Turn p50 0.0s".into(),
        tone: EvalTrendTone::Neutral,
    }));
    assert!(deadband_pills.contains(&EvalTrendPill {
        label: "Gate p50 +1.4s".into(),
        tone: EvalTrendTone::Warning,
    }));
}

#[test]
fn eval_trend_pills_escalate_orchestrator_halts_and_surface_audit_blocks_with_theme_tokens() {
    use super::{
        eval_current_vs_archive_baseline, eval_trend_pills, eval_trend_tone_color,
        EvalTrendPill, EvalTrendTone,
    };
    use crate::theme;
    use hadron_gluon::eval::{
        GateSummary, RuntimeReliabilitySummary, SpendTotals, TrajectoryEvalReport,
        EVAL_SCHEMA_VERSION,
    };

    let make_report = |audit_blocks: usize, reliability: RuntimeReliabilitySummary| {
        TrajectoryEvalReport {
            schema_version: EVAL_SCHEMA_VERSION,
            total_events: 20,
            total_turns: 4,
            human_messages: 1,
            broadcast_count: 0,
            double_wake_incidents: vec![],
            skill_histogram: std::collections::BTreeMap::new(),
            turns_without_skill: 0,
            skill_misfires: vec![],
            selector_version_drift: vec![],
            legacy_misfires_prevented: 0,
            spend: SpendTotals::default(),
            cache_hit_ratio: Some(0.8),
            gate: GateSummary {
                passed: 2,
                blocked: audit_blocks,
                audit_blocks,
                pass_rate: Some(1.0),
                ..Default::default()
            },
            reliability,
            turn_latency: Default::default(),
            gate_latency: Default::default(),
            per_quark: Default::default(),
            binary_drift: None,
        }
    };

    let nz = |n| std::num::NonZeroUsize::new(n).unwrap();

    // 1. Flat total reliability count (1 soft advisory -> 1 orchestrator halt) must escalate to Regressed,
    //    and an increase in audit blocks per session must surface an Audit Regressed pill.
    let hist = make_report(
        1, // 0.5/session across 2 archives
        RuntimeReliabilitySummary {
            liveness_advisories: 2, // 1.0/session
            orchestrator_halts: 0,
            ..Default::default()
        },
    );
    let cur_halt_and_audit = make_report(
        2, // +1.5 vs 0.5/session
        RuntimeReliabilitySummary {
            liveness_advisories: 0,
            orchestrator_halts: 1, // +1.0/session, total rel delta = 0
            ..Default::default()
        },
    );
    let cmp = eval_current_vs_archive_baseline(nz(2), &hist, &cur_halt_and_audit)
        .expect("baseline must be computed");
    assert!((cmp.orchestrator_halts_per_session_delta - 1.0).abs() < 1e-6);
    assert!((cmp.audit_blocks_per_session_delta - 1.5).abs() < 1e-6);
    let pills = eval_trend_pills(&cmp);
    assert!(
        pills.contains(&EvalTrendPill {
            label: "Reliability 0".into(),
            tone: EvalTrendTone::Regressed,
        }),
        "flat reliability count with increased orchestrator_halts must be Regressed: {pills:?}"
    );
    assert!(
        pills.contains(&EvalTrendPill {
            label: "Audit +1.5".into(),
            tone: EvalTrendTone::Regressed,
        }),
        "audit block increase must surface Regressed Audit pill: {pills:?}"
    );

    // 2. Lower total reliability count (5 advisories -> 1 halt) must cap tone at Warning (never Improved),
    //    while fewer audit blocks surfaces an Improved Audit pill.
    let hist_many = make_report(
        4, // 2.0/session across 2 archives
        RuntimeReliabilitySummary {
            liveness_advisories: 10, // 5.0/session
            orchestrator_halts: 0,
            ..Default::default()
        },
    );
    let cur_fewer_rel_with_halt = make_report(
        0, // -2.0/session
        RuntimeReliabilitySummary {
            liveness_advisories: 0,
            orchestrator_halts: 1, // +1.0/session, total rel delta = -4
            ..Default::default()
        },
    );
    let cmp_mixed = eval_current_vs_archive_baseline(nz(2), &hist_many, &cur_fewer_rel_with_halt)
        .expect("baseline must be computed");
    let mixed_pills = eval_trend_pills(&cmp_mixed);
    assert!(
        mixed_pills.contains(&EvalTrendPill {
            label: "Reliability -4".into(),
            tone: EvalTrendTone::Warning,
        }),
        "lower total reliability with increased orchestrator_halts must be Warning: {mixed_pills:?}"
    );
    assert!(
        mixed_pills.contains(&EvalTrendPill {
            label: "Audit -2".into(),
            tone: EvalTrendTone::Improved,
        }),
        "fewer audit blocks must surface Improved Audit pill: {mixed_pills:?}"
    );

    // 3. Zero/deadband audit delta omits Audit pill cleanly, and dark/light theme tokens resolve properly.
    let cur_zero_audit = make_report(0, RuntimeReliabilitySummary::default());
    let hist_zero_audit = make_report(0, RuntimeReliabilitySummary::default());
    let cmp_zero = eval_current_vs_archive_baseline(nz(1), &hist_zero_audit, &cur_zero_audit)
        .expect("baseline must be computed");
    assert!(
        eval_trend_pills(&cmp_zero)
            .iter()
            .all(|p| !p.label.starts_with("Audit ")),
        "zero audit delta must omit Audit pill"
    );

    let _guard = theme::lock_obsidian_theme();
    assert!(theme::is_dark());
    let dark_regressed = eval_trend_tone_color(EvalTrendTone::Regressed);
    let dark_warning = eval_trend_tone_color(EvalTrendTone::Warning);
    let dark_improved = eval_trend_tone_color(EvalTrendTone::Improved);
    assert_eq!(dark_regressed, theme::error());
    assert_eq!(dark_warning, theme::warning());
    assert_eq!(dark_improved, theme::success());

    theme::set_active_preset(crate::config::ThemePreset::Daylight);
    assert!(!theme::is_dark());
    assert_eq!(eval_trend_tone_color(EvalTrendTone::Regressed), theme::error());
    assert_eq!(eval_trend_tone_color(EvalTrendTone::Warning), theme::warning());
    assert_eq!(eval_trend_tone_color(EvalTrendTone::Improved), theme::success());
    assert_ne!(
        dark_improved,
        eval_trend_tone_color(EvalTrendTone::Improved),
        "light mode trend colors must follow light-mode theme::* polarity"
    );
}

#[test]
fn per_quark_eval_rows_sort_by_turns_desc_then_id_asc_and_format_metrics() {
    use super::per_quark_eval_rows;
    use hadron_gluon::eval::{LatencySummary, QuarkEvalSummary, SpendTotals};
    use std::collections::BTreeMap;

    let mut per_quark = BTreeMap::new();
    per_quark.insert(
        "zeta".to_string(),
        QuarkEvalSummary {
            turns: 4,
            turn_errors: 0,
            gate_passed: 2,
            gate_blocked: 0,
            spend: SpendTotals::default(),
            cache_hit_ratio: Some(0.5),
            turn_latency: LatencySummary {
                samples: 2,
                p50_secs: Some(9.25),
                p90_secs: Some(12.0),
                max_secs: Some(12.0),
            },
        },
    );
    per_quark.insert(
        "alpha".to_string(),
        QuarkEvalSummary {
            turns: 4,
            turn_errors: 2,
            gate_passed: 1,
            gate_blocked: 1,
            spend: SpendTotals::default(),
            cache_hit_ratio: None,
            turn_latency: LatencySummary::default(),
        },
    );
    per_quark.insert(
        "cli-agy".to_string(),
        QuarkEvalSummary {
            turns: 11,
            turn_errors: 0,
            gate_passed: 5,
            gate_blocked: 0,
            spend: SpendTotals::default(),
            cache_hit_ratio: Some(0.842),
            turn_latency: LatencySummary {
                samples: 6,
                p50_secs: Some(14.5),
                p90_secs: Some(25.0),
                max_secs: Some(40.0),
            },
        },
    );

    let rows = per_quark_eval_rows(&per_quark);
    assert_eq!(rows.len(), 3);
    assert_eq!(
        rows.iter().map(|r| r.quark_id.as_str()).collect::<Vec<_>>(),
        vec!["cli-agy", "alpha", "zeta"]
    );

    assert_eq!(rows[0].turns, 11);
    assert_eq!(rows[0].turn_errors, 0);
    assert_eq!(rows[0].gate_passed, 5);
    assert_eq!(rows[0].gate_blocked, 0);
    assert_eq!(rows[0].cache_hit_label, "84.2%");
    assert_eq!(rows[0].turn_p50_label, "14.5s");

    assert_eq!(rows[1].turns, 4);
    assert_eq!(rows[1].turn_errors, 2);
    assert_eq!(rows[1].gate_passed, 1);
    assert_eq!(rows[1].gate_blocked, 1);
    assert_eq!(rows[1].cache_hit_label, "n/a");
    assert_eq!(rows[1].turn_p50_label, "n/a");

    assert_eq!(rows[2].cache_hit_label, "50.0%");
    assert_eq!(rows[2].turn_p50_label, "9.2s");
}

#[test]
fn stats_kpi_tokens_and_active_quark_partitioning_stay_distinct_and_sorted() {
    use super::{compare_active_stats_quarks, is_stats_quark_active};
    use crate::config::ThemePreset;
    use crate::model::QuarkStats;
    use crate::theme;

    // 1. Fresh (info), Cached (success), and Cost (accent) stay distinct across dark/light presets.
    let _guard = theme::lock_obsidian_theme();
    for preset in [ThemePreset::Obsidian, ThemePreset::Oled, ThemePreset::Daylight] {
        theme::set_active_preset(preset);
        let fresh = theme::info();
        let cached = theme::success();
        let cost = theme::accent();
        assert_ne!(fresh, cached, "{preset:?}: Fresh and Cached KPI colors must differ");
        assert_ne!(fresh, cost, "{preset:?}: Fresh and Cost KPI colors must differ");
        assert_ne!(cached, cost, "{preset:?}: Cached and Cost KPI colors must differ");
    }

    // 2. Active vs idle partitioning respects turns, spend, live context, and live quota.
    let idle = QuarkStats::default();
    assert!(!is_stats_quark_active(&idle, false, false));
    assert!(is_stats_quark_active(&idle, true, false));
    assert!(is_stats_quark_active(&idle, false, true));

    let with_turns = QuarkStats {
        turns: 3,
        fresh: 500,
        cached: 100,
        ..Default::default()
    };
    let more_turns = QuarkStats {
        turns: 5,
        fresh: 200,
        cached: 0,
        ..Default::default()
    };
    let same_turns_more_spend = QuarkStats {
        turns: 3,
        fresh: 900,
        cached: 100,
        ..Default::default()
    };
    assert!(is_stats_quark_active(&with_turns, false, false));

    let mut items = vec![
        ("Beta", "beta", &idle),
        ("Agy", "agy", &with_turns),
        ("Opus", "opus", &more_turns),
        ("Codex", "codex", &same_turns_more_spend),
    ];
    items.sort_by(|a, b| compare_active_stats_quarks(a.0, a.1, a.2, b.0, b.1, b.2));
    let ordered: Vec<_> = items.into_iter().map(|(_, id, _)| id).collect();
    assert_eq!(ordered, vec!["opus", "codex", "agy", "beta"]);
}

#[test]
fn stats_and_flamechart_ssot_tokens_and_polarity_guards() {
    let stats_sources = [include_str!("mod.rs"), include_str!("eval.rs")];
    let stats_prod = stats_sources
        .into_iter()
        .map(crate::app::widgets::prod_code_only)
        .collect::<Vec<_>>()
        .join("\n");
    let stats_with_strings = stats_sources
        .into_iter()
        .map(crate::app::widgets::prod_code_with_strings)
        .collect::<Vec<_>>()
        .join("\n");
    let flame_prod = crate::app::widgets::prod_code_only(include_str!("../flamechart.rs"));

    assert!(
        stats_prod.contains("widgets::empty_state(") && stats_prod.contains(".min_w(px(108.0))"),
        "stats.rs must use SSOT widgets::empty_state and 108px min-width on KPI tiles"
    );
    assert!(
        stats_with_strings.contains("\"Reliability & Incident Details\""),
        "stats.rs must render non-zero reliability details inside a bordered callout box"
    );
    assert!(
        flame_prod.contains("widgets::session_card()")
            && !flame_prod.contains("0xc778dd")
            && !flame_prod.contains("0xa87ffb")
            && !flame_prod.contains("0x62c073")
            && !flame_prod.contains("0xe5c07b"),
        "flamechart.rs must wrap in widgets::session_card() with zero hardcoded hex colors"
    );
}

#[gpui::test]
fn swarm_eval_tiles_and_boxes_fit_within_narrow_inspector_bounds(
    cx: &mut gpui::TestAppContext,
) {
    use super::{
        PerQuarkEvalRow, swarm_eval_dream_box, swarm_eval_kpi_grid, swarm_eval_per_quark_row,
        swarm_eval_reliability_box,
    };
    use crate::app::widgets::{session_card, stat_tile, stat_tile_with_note};
    use gpui::{
        AppContext as _, Context, InteractiveElement as _, ParentElement as _, Render,
        Styled as _, Window, px,
    };
    use gpui_component::{Root, h_flex, v_flex};
    use hadron_gluon::eval::{
        EVAL_SCHEMA_VERSION, GateSummary, LatencySummary, RuntimeReliabilitySummary,
        SpendTotals, TrajectoryEvalReport,
    };
    use hadron_lattice::dream::{DREAM_SUMMARY_SCHEMA_VERSION, DreamSummary};

    struct EvalLayoutHarness {
        width: f32,
        report: TrajectoryEvalReport,
        dream: DreamSummary,
    }

    impl Render for EvalLayoutHarness {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl gpui::IntoElement {
            let incident_lines = vec![
                (
                    super::EvalHealthLevel::Alert,
                    "• Gate audit blocks (fail-closed): 2 across long worktree branch quark/acp-agy/01MA24EAJK4EV48TP81DSCZ7YK".to_string(),
                ),
                (
                    super::EvalHealthLevel::Warning,
                    "• Turn retries: 3 transient provider capacity errors recovered cleanly".to_string(),
                ),
            ];

            let per_quark_clean = PerQuarkEvalRow {
                quark_id: "quark-a".to_string(),
                turns: 12,
                turn_errors: 0,
                gate_passed: 4,
                gate_blocked: 0,
                cache_hit_label: "94.5%".to_string(),
                turn_p50_label: "14.2s".to_string(),
            };
            let per_quark_errored = PerQuarkEvalRow {
                quark_id: "quark-b".to_string(),
                turns: 9,
                turn_errors: 2,
                gate_passed: 2,
                gate_blocked: 1,
                cache_hit_label: "88.0%".to_string(),
                turn_p50_label: "19.5s".to_string(),
            };

            v_flex()
                .w(px(self.width))
                .min_w_0()
                .debug_selector(|| "eval-harness-root".into())
                .child(
                    session_card()
                        .w_full()
                        .min_w_0()
                        .gap_3()
                        .child(swarm_eval_kpi_grid(&self.report))
                        .child(swarm_eval_reliability_box(incident_lines))
                        .child(
                            v_flex()
                                .w_full()
                                .min_w_0()
                                .gap_1p5()
                                .child(swarm_eval_per_quark_row(
                                    0,
                                    &per_quark_clean,
                                    "@Alpha".to_string(),
                                    crate::theme::info().into(),
                                ))
                                .child(swarm_eval_per_quark_row(
                                    1,
                                    &per_quark_errored,
                                    "@Beta".to_string(),
                                    crate::theme::warning().into(),
                                )),
                        )
                        .child(swarm_eval_dream_box(Some(&self.dream))),
                )
                .child(
                    h_flex()
                        .w_full()
                        .min_w_0()
                        .items_stretch()
                        .flex_wrap()
                        .gap_3()
                        .child(
                            stat_tile("Turns", "42".to_string(), crate::theme::text())
                                .min_w(px(108.0)),
                        )
                        .child(
                            stat_tile_with_note(
                                "Cost",
                                "$123.45".to_string(),
                                crate::theme::accent(),
                                Some("!"),
                                Some("Partial provider reporting"),
                            )
                            .min_w(px(108.0)),
                        ),
                )
        }
    }

    let _guard = crate::theme::lock_obsidian_theme();
    cx.update(gpui_component::init);

    let report = TrajectoryEvalReport {
        schema_version: EVAL_SCHEMA_VERSION,
        total_events: 120,
        total_turns: 42,
        human_messages: 7,
        broadcast_count: 2,
        double_wake_incidents: Vec::new(),
        skill_histogram: Default::default(),
        turns_without_skill: 0,
        skill_misfires: Vec::new(),
        selector_version_drift: Vec::new(),
        legacy_misfires_prevented: 12,
        spend: SpendTotals::default(),
        cache_hit_ratio: Some(0.945),
        gate: GateSummary {
            passed: 17,
            blocked: 1,
            pass_rate: Some(17.0 / 18.0),
            audit_blocks: 2,
            ..Default::default()
        },
        reliability: RuntimeReliabilitySummary {
            turn_errors: 3,
            liveness_advisories: 2,
            ..Default::default()
        },
        turn_latency: LatencySummary {
            samples: 18,
            p50_secs: Some(14.2),
            p90_secs: Some(38.6),
            max_secs: Some(61.0),
        },
        gate_latency: LatencySummary {
            samples: 18,
            p50_secs: Some(8.4),
            p90_secs: Some(19.1),
            max_secs: Some(27.3),
        },
        per_quark: Default::default(),
        binary_drift: None,
    };
    let dream = DreamSummary {
        schema_version: DREAM_SUMMARY_SCHEMA_VERSION,
        notes_scanned: 220,
        notes_cleaned: 0,
        stale_worktrees_found: 0,
        orphan_notes: Vec::new(),
        dead_index_links: Vec::new(),
        duplicate_index_slugs: Vec::new(),
        cold_notes: Vec::new(),
        oversized_feature_rows: Vec::new(),
        timestamp: 0,
    };

    for width in [360.0_f32, 440.0_f32, 760.0_f32] {
        let report = report.clone();
        let dream = dream.clone();
        let (_, vcx) = cx.add_window_view(move |window, app| {
            let prefs = crate::config::ChamberPrefs::default();
            crate::app::Chamber::apply_theme_and_typography(app, &prefs);
            let view = app.new(|_| EvalLayoutHarness {
                width,
                report,
                dream,
            });
            Root::new(view, window, app)
        });
        vcx.run_until_parked();
        vcx.update(|window, app| {
            let _ = window.draw(app);
        });
        vcx.run_until_parked();

        let container = vcx
            .debug_bounds("eval-harness-root")
            .expect("eval-harness-root bounds");
        let grid = vcx
            .debug_bounds("swarm-eval-kpi-grid")
            .expect("swarm-eval-kpi-grid bounds");
        let rel_box = vcx
            .debug_bounds("swarm-eval-reliability-box")
            .expect("swarm-eval-reliability-box bounds");
        let dream_box = vcx
            .debug_bounds("swarm-eval-dream-box")
            .expect("swarm-eval-dream-box bounds");

        assert!(
            grid.right() <= container.right() && grid.left() >= container.left(),
            "width={width}: grid {grid:?} overflowed container {container:?}"
        );
        assert!(
            rel_box.right() <= container.right() && rel_box.left() >= container.left(),
            "width={width}: reliability_box {rel_box:?} overflowed container {container:?}"
        );
        assert!(
            dream_box.right() <= container.right() && dream_box.left() >= container.left(),
            "width={width}: dream_box {dream_box:?} overflowed container {container:?}"
        );

        let mut kpi_tile_heights: Vec<(&str, f32)> = Vec::new();
        for (tile_sel, val_sel, badge_sel, label_sel) in [
            (
                "stat-tile-Double-Wakes",
                "stat-tile-value-Double-Wakes",
                None,
                "stat-tile-label-Double-Wakes",
            ),
            (
                "stat-tile-Skill Misfires",
                "stat-tile-value-Skill Misfires",
                Some("stat-tile-badge-Skill Misfires"),
                "stat-tile-label-Skill Misfires",
            ),
            (
                "stat-tile-Gate Pass Rate",
                "stat-tile-value-Gate Pass Rate",
                Some("stat-tile-badge-Gate Pass Rate"),
                "stat-tile-label-Gate Pass Rate",
            ),
            (
                "stat-tile-Eval Cache Hit",
                "stat-tile-value-Eval Cache Hit",
                None,
                "stat-tile-label-Eval Cache Hit",
            ),
            (
                "stat-tile-Turn p50",
                "stat-tile-value-Turn p50",
                Some("stat-tile-badge-Turn p50"),
                "stat-tile-label-Turn p50",
            ),
            (
                "stat-tile-Gate p50",
                "stat-tile-value-Gate p50",
                Some("stat-tile-badge-Gate p50"),
                "stat-tile-label-Gate p50",
            ),
            (
                "stat-tile-Reliability",
                "stat-tile-value-Reliability",
                Some("stat-tile-badge-Reliability"),
                "stat-tile-label-Reliability",
            ),
            (
                "stat-tile-Turns",
                "stat-tile-value-Turns",
                None,
                "stat-tile-label-Turns",
            ),
            (
                "stat-tile-Cost",
                "stat-tile-value-Cost",
                Some("stat-tile-badge-Cost"),
                "stat-tile-label-Cost",
            ),
        ] {
            let tile = vcx.debug_bounds(tile_sel).unwrap_or_else(|| panic!("missing {tile_sel}"));
            let val = vcx.debug_bounds(val_sel).unwrap_or_else(|| panic!("missing {val_sel}"));
            let label = vcx.debug_bounds(label_sel).unwrap_or_else(|| panic!("missing {label_sel}"));
            kpi_tile_heights.push((tile_sel, f32::from(tile.size.height)));

            assert!(
                tile.right() <= container.right() && tile.left() >= container.left(),
                "width={width}: {tile_sel} {tile:?} overflowed container {container:?}"
            );
            assert!(
                val.right() <= tile.right() && val.left() >= tile.left(),
                "width={width}: {val_sel} {val:?} overflowed tile {tile:?}"
            );
            assert!(
                label.right() <= tile.right() && label.left() >= tile.left(),
                "width={width}: {label_sel} {label:?} overflowed tile {tile:?}"
            );
            if let Some(bsel) = badge_sel {
                let badge = vcx.debug_bounds(bsel).unwrap_or_else(|| panic!("missing {bsel}"));
                assert!(
                    badge.right() <= tile.right() && badge.left() >= tile.left(),
                    "width={width}: {bsel} {badge:?} overflowed tile {tile:?}"
                );
                assert!(
                    badge.top() >= val.bottom(),
                    "width={width}: {bsel} {badge:?} must sit below value {val:?}"
                );
                assert!(
                    label.top() >= badge.bottom(),
                    "width={width}: {label_sel} {label:?} must sit below badge {badge:?}"
                );
            } else {
                assert!(
                    label.top() >= val.bottom(),
                    "width={width}: {label_sel} {label:?} must sit below value {val:?}"
                );
            }
        }

        let expected_h = kpi_tile_heights[0].1;
        for (tile_sel, h) in &kpi_tile_heights {
            assert!(
                (*h - expected_h).abs() <= 0.5,
                "width={width}: {tile_sel} height {h} != expected {expected_h}; all={kpi_tile_heights:?}"
            );
        }

        let pq0 = vcx
            .debug_bounds("swarm-eval-per-quark-row-0")
            .expect("swarm-eval-per-quark-row-0 bounds");
        let pq1 = vcx
            .debug_bounds("swarm-eval-per-quark-row-1")
            .expect("swarm-eval-per-quark-row-1 bounds");
        assert!(
            pq0.right() <= container.right() && pq0.left() >= container.left(),
            "width={width}: per-quark row 0 {pq0:?} overflowed container {container:?}"
        );
        assert!(
            pq1.right() <= container.right() && pq1.left() >= container.left(),
            "width={width}: per-quark row 1 {pq1:?} overflowed container {container:?}"
        );
        if width >= 760.0 {
            assert!(
                (f32::from(pq0.size.height) - f32::from(pq1.size.height)).abs() <= 0.5,
                "width={width}: per-quark rows should match height (clean={:?} vs err_badge={:?})",
                pq0.size.height,
                pq1.size.height
            );
        }
    }
}

#[test]
fn eval_trend_ui_helpers_sparkline_table_delta_cache_and_theme_polarity() {
    use super::{
        eval_trend_delta_summary_pills, eval_trend_gate_tone, eval_trend_short_label,
        eval_trend_spark_bars, eval_trend_table_rows, eval_trend_tone_color, CachedEvalTrend,
        EvalTrendTone,
    };
    use crate::theme;
    use hadron_gluon::eval::{
        GateSummary, LatencySummary, RuntimeReliabilitySummary, SpendTotals,
        TrajectoryEvalReport, TrajectoryTrendReport, TrendDelta, TrendSessionSummary,
        EVAL_SCHEMA_VERSION,
    };

    assert_eq!(eval_trend_short_label("20261219_152816", true), "active");
    assert_eq!(eval_trend_short_label("active", false), "active");
    assert_eq!(eval_trend_short_label("20261219_152816", false), "12-19 15:28");
    assert_eq!(eval_trend_short_label("short", false), "short");
    assert_eq!(eval_trend_short_label("verylongsessionname", false), "verylongses…");

    assert_eq!(eval_trend_gate_tone(Some(0.95)), EvalTrendTone::Improved);
    assert_eq!(eval_trend_gate_tone(Some(0.75)), EvalTrendTone::Warning);
    assert_eq!(eval_trend_gate_tone(Some(0.40)), EvalTrendTone::Regressed);
    assert_eq!(eval_trend_gate_tone(None), EvalTrendTone::Neutral);
    assert_eq!(eval_trend_gate_tone(Some(f64::NAN)), EvalTrendTone::Neutral);

    let make_report = |turns: usize,
                       passed: usize,
                       blocked: usize,
                       errs: usize,
                       liveness: usize,
                       evidence: usize,
                       gate_p50: Option<f64>| {
        let total = passed + blocked;
        TrajectoryEvalReport {
            schema_version: EVAL_SCHEMA_VERSION,
            total_events: turns * 2,
            total_turns: turns,
            human_messages: 1,
            broadcast_count: 0,
            double_wake_incidents: vec![],
            skill_histogram: std::collections::BTreeMap::new(),
            turns_without_skill: 0,
            skill_misfires: vec![],
            selector_version_drift: vec![],
            legacy_misfires_prevented: 0,
            spend: SpendTotals::default(),
            cache_hit_ratio: None,
            gate: GateSummary {
                passed,
                blocked,
                pass_rate: (total > 0).then(|| passed as f64 / total as f64),
                ..Default::default()
            },
            reliability: RuntimeReliabilitySummary {
                turn_errors: errs,
                liveness_advisories: liveness,
                evidence_claim_advisories: evidence,
                ..Default::default()
            },
            turn_latency: LatencySummary::default(),
            gate_latency: LatencySummary {
                samples: usize::from(gate_p50.is_some()),
                p50_secs: gate_p50,
                p90_secs: gate_p50,
                max_secs: gate_p50,
            },
            per_quark: std::collections::BTreeMap::new(),
            binary_drift: None,
        }
    };

    let s1 = make_report(10, 5, 5, 2, 1, 2, Some(70.0));
    let s2 = make_report(12, 10, 0, 0, 0, 1, Some(55.0));
    let s3 = make_report(2, 0, 0, 0, 0, 0, None);
    let delta = TrendDelta::diff("20261217_100000", &s1, "20261218_110000", &s2);
    let trend = TrajectoryTrendReport {
        schema_version: EVAL_SCHEMA_VERSION,
        requested_sessions: 8,
        sessions: vec![
            TrendSessionSummary {
                session_id: "20261217_100000".into(),
                field_path: "/tmp/s1.jsonl".into(),
                is_active: false,
                report: s1,
            },
            TrendSessionSummary {
                session_id: "20261218_110000".into(),
                field_path: "/tmp/s2.jsonl".into(),
                is_active: false,
                report: s2,
            },
            TrendSessionSummary {
                session_id: "active".into(),
                field_path: "/tmp/active.jsonl".into(),
                is_active: true,
                report: s3,
            },
        ],
        latest_vs_previous: Some(delta.clone()),
        binary_drift: None,
    };

    // Sparkline bars stay oldest -> newest with bounded pixel heights.
    let bars = eval_trend_spark_bars(&trend);
    assert_eq!(bars.len(), 3);
    assert_eq!(bars[0].session_id, "20261217_100000");
    assert_eq!(bars[0].tone, EvalTrendTone::Regressed);
    assert!((bars[0].bar_height_px - 16.0).abs() < 0.01);
    assert!(bars[0].tooltip.contains("gate 5/10 (50%)"));
    assert_eq!(bars[1].tone, EvalTrendTone::Improved);
    assert!((bars[1].bar_height_px - 28.0).abs() < 0.01);
    assert_eq!(bars[2].short_label, "active");
    assert_eq!(bars[2].tone, EvalTrendTone::Neutral);
    assert!((bars[2].bar_height_px - 3.0).abs() < 0.01);

    // Table rows are newest -> oldest.
    let rows = eval_trend_table_rows(&trend);
    assert_eq!(rows.len(), 3);
    assert!(rows[0].is_active);
    assert_eq!(rows[0].gate_label, "n/a (0/0)");
    assert_eq!(rows[1].session_id, "20261218_110000");
    assert_eq!(rows[1].gate_p50_label, "55.0s");
    assert_eq!(rows[1].advisories, 1);
    assert_eq!(rows[2].session_id, "20261217_100000");
    assert_eq!(rows[2].turn_errors, 2);
    assert_eq!(rows[2].advisories, 3);

    // Delta pills summarize rate, gate p50, and error count.
    let pills = eval_trend_delta_summary_pills(&delta);
    assert_eq!(pills.len(), 3);
    assert_eq!(pills[0].label, "Gate +50.0 pp");
    assert_eq!(pills[0].tone, EvalTrendTone::Improved);
    assert_eq!(pills[1].label, "Gate p50 -15.0s");
    assert_eq!(pills[1].tone, EvalTrendTone::Improved);
    assert_eq!(pills[2].label, "Err -2");
    assert_eq!(pills[2].tone, EvalTrendTone::Improved);

    // Cache invalidation check.
    let fp_path = std::path::PathBuf::from("/tmp/field.jsonl");
    let cached = CachedEvalTrend {
        field_path: fp_path.clone(),
        sessions_fingerprint: 11,
        roster_fingerprint: 22,
        trend: Some(trend),
    };
    assert!(cached.matches(&fp_path, 11, 22));
    assert!(!cached.matches(&std::path::PathBuf::from("/tmp/other.jsonl"), 11, 22));
    assert!(!cached.matches(&fp_path, 99, 22));
    assert!(!cached.matches(&fp_path, 11, 99));

    // Theme polarity check across dark and light presets.
    let _guard = theme::lock_obsidian_theme();
    let dark_ok = eval_trend_tone_color(EvalTrendTone::Improved);
    let dark_warn = eval_trend_tone_color(EvalTrendTone::Warning);
    let dark_bad = eval_trend_tone_color(EvalTrendTone::Regressed);
    assert_eq!(dark_ok, theme::success());
    assert_eq!(dark_warn, theme::warning());
    assert_eq!(dark_bad, theme::error());

    theme::set_active_preset(crate::config::ThemePreset::Daylight);
    assert_ne!(eval_trend_tone_color(EvalTrendTone::Improved), dark_ok);
    assert_ne!(eval_trend_tone_color(EvalTrendTone::Warning), dark_warn);
    assert_ne!(eval_trend_tone_color(EvalTrendTone::Regressed), dark_bad);
}

#[test]
fn session_cost_budget_meter_view_covers_all_states_and_theme_polarity() {
    use super::{budget_meter_tone_color, budget_meter_view, BudgetMeterTone};
    use crate::theme;

    let unconf = budget_meter_view(hadron_lattice::evaluate_session_cost_budget(
        1.75, None, None,
    ));
    assert_eq!(unconf.badge, "Uncapped");
    assert_eq!(unconf.fill_fraction, None);
    assert_eq!(unconf.tone, BudgetMeterTone::Muted);
    assert!(unconf.headline.contains("$1.75"));

    let ok = budget_meter_view(hadron_lattice::evaluate_session_cost_budget(
        2.50,
        Some(10.0),
        Some(80),
    ));
    assert_eq!(ok.badge, "Active");
    assert_eq!(ok.tone, BudgetMeterTone::Healthy);
    assert!((ok.fill_fraction.unwrap() - 0.25).abs() < 1e-4);
    assert!(ok.detail.contains("$7.50 remaining"));

    let warn = budget_meter_view(hadron_lattice::evaluate_session_cost_budget(
        8.50,
        Some(10.0),
        Some(80),
    ));
    assert_eq!(warn.badge, "Warning");
    assert_eq!(warn.tone, BudgetMeterTone::Warning);
    assert!((warn.fill_fraction.unwrap() - 0.85).abs() < 1e-4);

    let exceeded = budget_meter_view(hadron_lattice::evaluate_session_cost_budget(
        14.0,
        Some(10.0),
        Some(80),
    ));
    assert_eq!(exceeded.badge, "Paused");
    assert_eq!(exceeded.tone, BudgetMeterTone::Exceeded);
    assert_eq!(exceeded.fill_fraction, Some(1.0));
    assert!(exceeded.detail.contains("/budget <new_usd>"));

    // Theme polarity check across dark and light presets.
    let _guard = theme::lock_obsidian_theme();
    let dark_ok = budget_meter_tone_color(BudgetMeterTone::Healthy);
    let dark_warn = budget_meter_tone_color(BudgetMeterTone::Warning);
    let dark_err = budget_meter_tone_color(BudgetMeterTone::Exceeded);
    assert_eq!(dark_ok, theme::success());
    assert_eq!(dark_warn, theme::warning());
    assert_eq!(dark_err, theme::error());

    theme::set_active_preset(crate::config::ThemePreset::Daylight);
    assert_ne!(budget_meter_tone_color(BudgetMeterTone::Healthy), dark_ok);
    assert_ne!(budget_meter_tone_color(BudgetMeterTone::Warning), dark_warn);
    assert_ne!(budget_meter_tone_color(BudgetMeterTone::Exceeded), dark_err);
}

#[test]
fn quark_pride_helpers_format_pass_rate_streak_and_receipt_activity() {
    use super::{format_quark_gate_pass_rate, format_quark_green_streak, is_stats_quark_active};
    use crate::model::QuarkStats;

    assert_eq!(format_quark_gate_pass_rate(None, 0, 0), "n/a (0/0)");
    assert_eq!(format_quark_gate_pass_rate(Some(75.0), 3, 4), "75% (3/4)");
    assert_eq!(format_quark_green_streak(0), "0");
    assert_eq!(format_quark_green_streak(1), "1");
    assert_eq!(format_quark_green_streak(2), "🔥 2");
    assert_eq!(format_quark_green_streak(9), "🔥 9");

    let empty = QuarkStats::default();
    assert!(!is_stats_quark_active(&empty, false, false));

    let receipt_only = QuarkStats {
        gate_attempts: 1,
        ..Default::default()
    };
    assert!(is_stats_quark_active(&receipt_only, false, false));

    let landed_only = QuarkStats {
        landed_commits: 1,
        ..Default::default()
    };
    assert!(is_stats_quark_active(&landed_only, false, false));

    let kudos_only = QuarkStats {
        kudos_received: 2,
        ..Default::default()
    };
    assert!(is_stats_quark_active(&kudos_only, false, false));
}

#[test]
fn swarm_leaderboard_ranks_by_landed_kudos_streak_turns_and_formats_badges() {
    use super::{
        build_swarm_leaderboard, format_achievement_badge, format_kudos_badge,
        format_kudos_tooltip, format_kudos_value,
    };
    use crate::model::{QuarkAchievement, QuarkStats};

    assert_eq!(format_kudos_value(0), "0");
    assert_eq!(format_kudos_value(3), "✨ 3");
    assert_eq!(format_kudos_badge(0), None);
    assert_eq!(format_kudos_badge(1).as_deref(), Some("✨ 1"));
    assert_eq!(format_kudos_tooltip(1), "1 kudos reaction received");
    assert_eq!(format_kudos_tooltip(4), "4 kudos reactions received");
    assert_eq!(
        format_achievement_badge(QuarkAchievement::FirstLand),
        "🚀 First Land"
    );
    assert_eq!(
        format_achievement_badge(QuarkAchievement::HotStreak),
        "🔥 Hot Streak"
    );
    assert_eq!(
        format_achievement_badge(QuarkAchievement::IronGate),
        "🛡️ Iron Gate"
    );
    assert_eq!(
        format_achievement_badge(QuarkAchievement::CrowdFavorite),
        "✨ Crowd Favorite"
    );

    let per_quark = vec![
        ("idle".into(), "Idle".into(), QuarkStats::default()),
        (
            "b".into(),
            "Bravo".into(),
            QuarkStats {
                landed_commits: 2,
                kudos_received: 5,
                best_green_streak: 2,
                turns: 4,
                ..Default::default()
            },
        ),
        (
            "a".into(),
            "Alpha".into(),
            QuarkStats {
                landed_commits: 3,
                gate_attempts: 3,
                gate_passes: 3,
                green_streak: 3,
                best_green_streak: 3,
                kudos_received: 1,
                turns: 5,
                achievements: vec![QuarkAchievement::FirstLand, QuarkAchievement::HotStreak],
                ..Default::default()
            },
        ),
        (
            "c".into(),
            "Charlie".into(),
            QuarkStats {
                landed_commits: 2,
                kudos_received: 2,
                best_green_streak: 2,
                turns: 9,
                ..Default::default()
            },
        ),
    ];

    let board = build_swarm_leaderboard(&per_quark);
    let ids: Vec<&str> = board.iter().map(|e| e.id.as_str()).collect();
    assert_eq!(ids, vec!["a", "b", "c"]);
    assert_eq!(board[0].rank, 1);
    assert_eq!(board[0].gate_pass_rate_pct, Some(100.0));
    assert_eq!(board[1].rank, 2);
    assert_eq!(board[2].rank, 3);
}
