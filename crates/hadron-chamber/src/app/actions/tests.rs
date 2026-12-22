use super::*;
use super::eval_cmd::*;
use super::git_hooks::*;


#[test]
fn test_select_chat_tab_and_inspector_tab() {
    // `set_chat_tab_index` / `set_inspector_tab_index` are thin wrappers over
    // `ChatTab::from_index` / `RightRailTab::from_index`. A `Chamber` can only be
    // built with a live `Window` + `Context`, so we assert the index→tab mapping
    // the setters delegate to rather than standing up a headless GUI app.
    assert!(ChatTab::from_index(2) == ChatTab::Stats);
    assert!(RightRailTab::from_index(1) == RightRailTab::FileTree);
    // Out-of-range clamps to the default tab, so the setters never panic.
    assert!(ChatTab::from_index(99) == ChatTab::Chat);
    assert!(RightRailTab::from_index(99) == RightRailTab::Terminal);
}

#[test]
fn toggle_focus_targets_terminal_when_terminal_tab_active() {
    let (target, switch_rail) = toggle_focus_target(RightRailTab::Terminal);
    assert_eq!(target, FocusTarget::Terminal);
    assert!(!switch_rail, "already on the Terminal tab, no rail switch needed");
}

#[test]
fn toggle_focus_else_case_switches_rail_to_terminal() {
    let (target, switch_rail) = toggle_focus_target(RightRailTab::FileTree);
    assert_eq!(target, FocusTarget::Terminal);
    assert!(switch_rail, "on FileTree tab, must switch rail to Terminal");
}

#[test]
fn toggle_process_manager_open_flips_state() {
    assert!(toggle_process_manager_open(false));
    assert!(!toggle_process_manager_open(true));
}

#[test]
fn shortcuts_overlay_toggle_and_escape_dismiss_transitions() {
    let mut open = false;
    assert!(!dismiss_shortcuts_overlay(&mut open));
    assert!(!open);

    open = toggle_shortcuts_open(open);
    assert!(open);
    assert!(dismiss_shortcuts_overlay(&mut open));
    assert!(!open);

    open = toggle_shortcuts_open(open);
    assert!(open);
    open = toggle_shortcuts_open(open);
    assert!(!open);
}

#[test]
fn orchestrator_exclusivity_demotes_other_orchestrators() {
    use hadron_lattice::{Flavor, QuarkId, Seat, SeatOverride, Team};

    let mut team = Team {
        quarks: vec![
            Seat::cli(
                QuarkId::new("cli-agy"),
                "agy",
                "gemini",
                Flavor::Orchestrator,
            ),
            Seat::cli(QuarkId::new("cli-opus"), "opus", "claude", Flavor::Worker),
        ],
        roster: vec![
            SeatOverride {
                flavor: Some(Flavor::Orchestrator),
                ..SeatOverride::role(QuarkId::new("override-one"))
            },
            SeatOverride {
                flavor: None, // inherits Orchestrator from global default
                ..SeatOverride::role(QuarkId::new("override-two"))
            },
        ],
        max_exchanges: None,
        nucleus_index_budget_kb: None,
        merge_strategy: None,
        ..Default::default()
    };

    let global = Team {
        quarks: vec![
            Seat::cli(
                QuarkId::new("override-two"),
                "two",
                "m2",
                Flavor::Orchestrator,
            ),
        ],
        roster: vec![],
        max_exchanges: None,
        nucleus_index_budget_kb: None,
        merge_strategy: None,
        ..Default::default()
    };

    apply_orchestrator_exclusivity(&mut team, &global, &QuarkId::new("override-one"));

    // cli-agy was Orchestrator, should be demoted to Worker
    assert_eq!(team.quarks[0].flavor, Flavor::Worker);
    // cli-opus was Worker, should stay Worker
    assert_eq!(team.quarks[1].flavor, Flavor::Worker);
    // override-two resolved to Orchestrator by default, should be overridden to Worker
    assert_eq!(team.roster[1].flavor, Some(Flavor::Worker));
}

#[test]
fn remove_quark_from_teams_removes_from_both_repo_and_global() {
    use hadron_lattice::SeatOverride;
    use hadron_lattice::{resolve_team, Flavor, QuarkId, Seat, Team};

    let target_id = QuarkId::new("acp-claude-3");
    let other_id = QuarkId::new("cli-agy");

    let mut repo = Team {
        quarks: vec![],
        roster: vec![
            SeatOverride {
                flavor: Some(Flavor::Worker),
                ..SeatOverride::role(target_id.clone())
            },
            SeatOverride {
                flavor: Some(Flavor::Orchestrator),
                ..SeatOverride::role(other_id.clone())
            },
        ],
        max_exchanges: None,
        nucleus_index_budget_kb: None,
        merge_strategy: None,
        ..Default::default()
    };

    let mut global = Team {
        quarks: vec![
            Seat::cli(target_id.clone(), "claude", "opus", Flavor::Worker),
            Seat::cli(other_id.clone(), "agy", "gemini", Flavor::Orchestrator),
        ],
        roster: vec![],
        max_exchanges: None,
        nucleus_index_budget_kb: None,
        merge_strategy: None,
        ..Default::default()
    };

    // Before removal: target_id is present and resolved in the repo
    let before = resolve_team(&repo, &global);
    assert_eq!(before.quarks.len(), 2);
    assert!(before.get(&target_id).is_some());

    remove_quark_from_teams(&mut repo, &mut global, &target_id);

    // After removal: target_id is purged from repo.roster, repo.quarks, and global.quarks
    assert!(repo.roster.iter().all(|o| o.id != target_id));
    assert!(repo.quarks.iter().all(|s| s.id != target_id));
    assert!(global.quarks.iter().all(|s| s.id != target_id));

    let after = resolve_team(&repo, &global);
    assert_eq!(after.quarks.len(), 1);
    assert!(after.get(&target_id).is_none());
    assert_eq!(after.quarks[0].id, other_id);
}

#[test]
fn remove_quark_secret_cleanup_captures_vars_before_erasure_and_surfaces_errors() {
    use hadron_lattice::secrets::{MemoryStore, SecretStore};
    use hadron_lattice::{Flavor, QuarkId, Seat, Team};

    struct FailingDeleteStore;
    impl SecretStore for FailingDeleteStore {
        fn get(&self, _seat: &QuarkId, _var: &str) -> anyhow::Result<Option<String>> {
            Ok(None)
        }
        fn set(&self, _seat: &QuarkId, _var: &str, _value: &str) -> anyhow::Result<()> {
            Ok(())
        }
        fn delete(&self, _seat: &QuarkId, var: &str) -> anyhow::Result<()> {
            anyhow::bail!("keyring locked for {var}")
        }
    }

    let target_id = QuarkId::new("http-cloud");
    let mut seat = Seat::cli(target_id.clone(), "claude", "opus", Flavor::Worker);
    seat.secret_env = vec!["ANTHROPIC_API_KEY".to_string(), "EXTRA_TOKEN".to_string()];

    let mut repo = Team::default();
    let mut global = Team {
        quarks: vec![seat],
        ..Default::default()
    };

    let store = MemoryStore::new();
    store.set(&target_id, "ANTHROPIC_API_KEY", "sk-secret").unwrap();
    store.set(&target_id, "EXTRA_TOKEN", "tok-123").unwrap();

    let vars = collect_seat_secret_env(&repo, &global, &target_id);
    assert_eq!(vars, vec!["ANTHROPIC_API_KEY", "EXTRA_TOKEN"]);

    remove_quark_from_teams(&mut repo, &mut global, &target_id);
    assert!(collect_seat_secret_env(&repo, &global, &target_id).is_empty());

    let errors = delete_seat_secrets(&store, &target_id, &vars);
    assert!(errors.is_empty());
    assert_eq!(store.get(&target_id, "ANTHROPIC_API_KEY").unwrap(), None);
    assert_eq!(store.get(&target_id, "EXTRA_TOKEN").unwrap(), None);

    let failing_errors = delete_seat_secrets(&FailingDeleteStore, &target_id, &vars);
    assert_eq!(failing_errors.len(), 2);
    assert!(failing_errors[0].contains("ANTHROPIC_API_KEY"));
    assert!(failing_errors[0].contains("keyring locked"));
}

#[test]
fn remove_quark_from_teams_promotes_remaining_quark_when_orchestrator_removed() {
    use hadron_lattice::SeatOverride;
    use hadron_lattice::{resolve_team, Flavor, QuarkId, Seat, Team};

    let orch_id = QuarkId::new("acp-claude-3");
    let worker_id = QuarkId::new("cli-agy");

    let mut repo = Team {
        quarks: vec![],
        roster: vec![
            SeatOverride {
                flavor: Some(Flavor::Orchestrator),
                ..SeatOverride::role(orch_id.clone())
            },
            SeatOverride {
                flavor: Some(Flavor::Worker),
                ..SeatOverride::role(worker_id.clone())
            },
        ],
        max_exchanges: None,
        nucleus_index_budget_kb: None,
        merge_strategy: None,
        ..Default::default()
    };

    let mut global = Team {
        quarks: vec![
            Seat::cli(orch_id.clone(), "claude", "opus", Flavor::Orchestrator),
            Seat::cli(worker_id.clone(), "agy", "gemini", Flavor::Worker),
        ],
        roster: vec![],
        max_exchanges: None,
        nucleus_index_budget_kb: None,
        merge_strategy: None,
        ..Default::default()
    };

    remove_quark_from_teams(&mut repo, &mut global, &orch_id);

    let after = resolve_team(&repo, &global);
    assert_eq!(after.quarks.len(), 1);
    assert_eq!(after.quarks[0].id, worker_id);
    assert_eq!(
        after.quarks[0].flavor,
        Flavor::Orchestrator,
        "Remaining worker must be promoted to Orchestrator when sole orchestrator is removed"
    );
}

#[test]
fn removing_quark_from_global_drops_orphan_overrides_and_not_visible() {
    use hadron_lattice::{resolve_team, Flavor, QuarkId, Seat, Team};
    use crate::model::project_with_team;

    let target_id = QuarkId::new("acp-claude-3");
    let remaining_id = QuarkId::new("cli-agy");

    let repo = Team {
        quarks: vec![],
        roster: vec![
            hadron_lattice::SeatOverride::role(target_id.clone()),
            hadron_lattice::SeatOverride::role(remaining_id.clone()),
        ],
        max_exchanges: None,
        nucleus_index_budget_kb: None,
        merge_strategy: None,
        ..Default::default()
    };

    // When target_id is removed from global catalogue:
    let global_without_target = Team {
        quarks: vec![
            Seat::cli(remaining_id.clone(), "agy", "gemini", Flavor::Orchestrator),
        ],
        roster: vec![],
        max_exchanges: None,
        nucleus_index_budget_kb: None,
        merge_strategy: None,
        ..Default::default()
    };

    // target_id is not in global catalogue so resolve_team drops both legacy seats and overrides for it
    let resolved = resolve_team(&repo, &global_without_target);
    assert_eq!(resolved.quarks.len(), 1);
    assert_eq!(resolved.quarks[0].id, remaining_id);
    assert!(resolved.get(&target_id).is_none());

    // Even with historical field events mentioning target_id
    let events = vec![
        hadron_lattice::Event::new(
            hadron_lattice::Actor::Quark(target_id.clone()),
            Some(remaining_id.clone()),
            hadron_lattice::Kind::Message { body: "hello".into() },
        )
    ];
    let view = project_with_team(&events, &resolved, &global_without_target);
    assert!(
        view.roster.iter().all(|r| r.id != target_id.as_str()),
        "Quark removed from global catalogue must NOT appear on the roster"
    );
}

fn row_at(ts_secs: i64, from: &str) -> MessageRow {
    use chrono::TimeZone;
    MessageRow {
        from: from.to_string(),
        to: None,
        body: String::new(),
        kind_label: "message",
        usage: None,
        ts: chrono::Utc.timestamp_opt(ts_secs, 0).unwrap(),
        legacy_used_tokens: None,
        turn: None,
        severity: None,
        receipt: None,
    }
}

// Test 2 (spec): a pure append — same leading row, strictly more rows — is safe
// to splice.
#[test]
fn sync_view_splices_on_pure_append() {
    let old = [row_at(1, "Human"), row_at(2, "Sonnet"), row_at(3, "Human")];
    let old_first_ts = old.first().map(|m| m.ts);
    let grown = [old[0].clone(), old[1].clone(), old[2].clone(), row_at(4, "Sonnet")];
    assert!(is_pure_append(old_first_ts, old.len(), &grown));
}

// Test 1 (spec): a wholesale field swap that happens to keep the SAME row count
// must NOT be read as a pure append — it needs a full resync, or row 0 renders
// under the old field's author while `chat_message_ixs`/`view.messages` have
// already moved on to the new one (the "your message came as mine" shape).
#[test]
fn sync_view_resyncs_when_the_field_is_swapped_at_equal_length() {
    let old = [row_at(1, "Human"), row_at(2, "Sonnet"), row_at(3, "Human")];
    let old_first_ts = old.first().map(|m| m.ts);
    let swapped = [row_at(10, "Human"), row_at(11, "Antigravity"), row_at(12, "Human")];
    assert_eq!(swapped.len(), old.len(), "must be equal-length to reproduce the bug");
    assert!(!is_pure_append(old_first_ts, old.len(), &swapped));
}

#[test]
fn sync_view_resyncs_on_shrink() {
    let old = [row_at(1, "Human"), row_at(2, "Sonnet"), row_at(3, "Human")];
    let old_first_ts = old.first().map(|m| m.ts);
    let cleared: [crate::model::MessageRow; 0] = [];
    assert!(!is_pure_append(old_first_ts, old.len(), &cleared));
}

#[test]
fn sync_view_treats_first_population_as_append() {
    // Empty → non-empty: no prior row to disagree with, so the growth branch is
    // fine (it degenerates to the same splice-from-0 a resync would do).
    let grown = [row_at(1, "Human")];
    assert!(is_pure_append(None, 0, &grown));
}

#[test]
fn dismiss_does_not_steal_focus_from_active_terminal() {
    // Verify toggle_focus_target properly targets Terminal when on Terminal tab
    let (target, _) = toggle_focus_target(RightRailTab::Terminal);
    assert_eq!(target, FocusTarget::Terminal);
}

#[test]
fn test_git_subtab_indexing_and_cycling() {
    assert_eq!(GitSubtab::from_index(0), GitSubtab::Branches);
    assert_eq!(GitSubtab::from_index(1), GitSubtab::Worktrees);
    assert_eq!(GitSubtab::from_index(2), GitSubtab::Changes);
    assert_eq!(GitSubtab::from_index(3), GitSubtab::Graph);
    assert_eq!(GitSubtab::from_index(4), GitSubtab::Diff3Way);
    assert_eq!(GitSubtab::from_index(5), GitSubtab::Remote);
    assert_eq!(GitSubtab::from_index(99), GitSubtab::Branches);

    let n = GitSubtab::ALL.len() as isize;
    let next = (0isize + 1).rem_euclid(n) as usize;
    assert_eq!(GitSubtab::from_index(next), GitSubtab::Worktrees);
    let prev = (0isize - 1).rem_euclid(n) as usize;
    assert_eq!(GitSubtab::from_index(prev), GitSubtab::Remote);
}

#[test]
fn test_roster_tab_indexing_and_cycling() {
    assert_eq!(RosterTab::from_index(0), RosterTab::Active);
    assert_eq!(RosterTab::from_index(1), RosterTab::All);
    assert_eq!(RosterTab::from_index(99), RosterTab::Active);

    let n = RosterTab::ALL.len() as isize;
    let next = (0isize + 1).rem_euclid(n) as usize;
    assert_eq!(RosterTab::from_index(next), RosterTab::All);
    let prev = (0isize - 1).rem_euclid(n) as usize;
    assert_eq!(RosterTab::from_index(prev), RosterTab::All);
}

#[test]
fn test_perform_clear_field_logs_pre_and_post_clear_events() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let field_path = tmp.path().join("field.jsonl");
    let session_dir = tmp.path().join("sessions").join("20261009_120000");

    let initial_ev = Event::new(
        Actor::Human,
        None,
        Kind::Message {
            body: "hello swarm".to_string(),
        },
    );
    io::append_event(&field_path, &initial_ev).expect("write initial event");

    let roster = vec![
        crate::model::RosterRow {
            id: "acp-agy".to_string(),
            display_name: Some("agy".to_string()),
            state: hadron_lattice::QuarkState::Ground,
            mode: hadron_lattice::Mode::Bypass,
            mode_is_override: false,
            vendor: "google".to_string(),
            model: "gemini-2.5-pro".to_string(),
            flavor: None,
            transport: hadron_lattice::Transport::Acp,
            effort: None,
            enabled: true,
            adopted: true,
            tokens: 0,
            unknown_turns: 0,
        },
    ];

    perform_clear_field(
        &field_path,
        &session_dir,
        "20261009_120000",
        hadron_lattice::Mode::Bypass,
        &roster,
        None,
    )
    .expect("perform_clear_field must succeed");

    let archive_path = session_dir.join("field.jsonl");
    let archived_events = io::read_events(&archive_path).expect("read archived events");
    assert_eq!(archived_events.len(), 3);
    assert!(matches!(archived_events[0].kind, Kind::Message { .. }));
    assert!(matches!(
        (&archived_events[1].from, &archived_events[1].to, &archived_events[1].kind),
        (Actor::Gluon, None, Kind::SessionName { name }) if name == "hello swarm"
    ));
    match &archived_events[2].kind {
        Kind::Command { cmd, exit, out_summary } => {
            assert_eq!(cmd, "/clear");
            assert_eq!(*exit, 0);
            assert_eq!(out_summary, "Archiving session to 20261009_120000");
        }
        other => panic!("expected Kind::Command, got {other:?}"),
    }

    let active_events = io::read_events(&field_path).expect("read active events");
    assert!(active_events.len() >= 3);
    match &active_events[0].kind {
        Kind::Command { cmd, exit, out_summary } => {
            assert_eq!(cmd, "/clear");
            assert_eq!(*exit, 0);
            assert_eq!(out_summary, "Session reset (archived 20261009_120000)");
        }
        other => panic!("expected Kind::Command for first event, got {other:?}"),
    }
    match &active_events[1].kind {
        Kind::ModeSet { mode } => {
            assert_eq!(*mode, hadron_lattice::Mode::Bypass);
        }
        other => panic!("expected Kind::ModeSet for second event, got {other:?}"),
    }
    match &active_events[2].kind {
        Kind::Reboot => {
            assert_eq!(active_events[2].to.as_ref().map(|q| q.as_str()), Some("acp-agy"));
        }
        other => panic!("expected Kind::Reboot for third event, got {other:?}"),
    }
}

#[test]
fn toggle_or_adopt_quark_in_team_adopts_unadopted_and_flips_adopted() {
    let q1 = QuarkId::new("acp-claude");
    let q2 = QuarkId::new("cli-agy");
    let global = hadron_lattice::Team {
        quarks: vec![
            hadron_lattice::Seat::cli(
                q1.clone(),
                "claude",
                "claude-opus-4-8",
                hadron_lattice::Flavor::Worker,
            ),
            hadron_lattice::Seat::cli(
                q2.clone(),
                "agy",
                "gemini-3.8-flash",
                hadron_lattice::Flavor::Orchestrator,
            ),
        ],
        ..Default::default()
    };
    let mut repo = hadron_lattice::Team::default();

    // Clicking "Enable" on an unadopted catalogue quark in an empty repo adopts it
    // as enabled and promotes it to Orchestrator (since the repo has no orchestrator yet).
    assert_eq!(toggle_or_adopt_quark_in_team(&mut repo, &global, &q1), Some(true));
    let resolved = resolve_team(&repo, &global);
    let s1 = resolved.get(&q1).expect("q1 must be adopted");
    assert!(s1.enabled);
    assert_eq!(s1.flavor, hadron_lattice::Flavor::Orchestrator);

    // Enabling a second unadopted quark adopts it as enabled without clobbering the orchestrator.
    assert_eq!(toggle_or_adopt_quark_in_team(&mut repo, &global, &q2), Some(true));
    let resolved = resolve_team(&repo, &global);
    let s2 = resolved.get(&q2).expect("q2 must be adopted");
    assert!(s2.enabled);
    assert_eq!(s2.flavor, hadron_lattice::Flavor::Worker);

    // Toggling an already-adopted enabled quark disables it, and toggling again re-enables it.
    assert_eq!(toggle_or_adopt_quark_in_team(&mut repo, &global, &q2), Some(false));
    assert!(!resolve_team(&repo, &global).get(&q2).unwrap().enabled);
    assert_eq!(toggle_or_adopt_quark_in_team(&mut repo, &global, &q2), Some(true));
    assert!(resolve_team(&repo, &global).get(&q2).unwrap().enabled);

    // Unknown quark id returns None and leaves the repo untouched.
    assert_eq!(
        toggle_or_adopt_quark_in_team(&mut repo, &global, &QuarkId::new("ghost")),
        None
    );
}

#[test]
fn test_parse_schedule_add_args_supports_macros_quotes_and_five_fields() {
    let (id, cron, prompt) =
        parse_schedule_add_args("daily-sec @daily Run security audit").unwrap();
    assert_eq!(id, "daily-sec");
    assert_eq!(cron, "@daily");
    assert_eq!(prompt, "Run security audit");

    let (id2, cron2, prompt2) =
        parse_schedule_add_args("weekday-check \"0 9 * * 1-5\" Check open PRs").unwrap();
    assert_eq!(id2, "weekday-check");
    assert_eq!(cron2, "0 9 * * 1-5");
    assert_eq!(prompt2, "Check open PRs");

    let (id3, cron3, prompt3) =
        parse_schedule_add_args("unquoted-job 30 14 * * * Run afternoon summary").unwrap();
    assert_eq!(id3, "unquoted-job");
    assert_eq!(cron3, "30 14 * * *");
    assert_eq!(prompt3, "Run afternoon summary");

    assert!(parse_schedule_add_args("").is_err());
    assert!(parse_schedule_add_args("only-id").is_err());
}

#[test]
fn test_wsl_skills_dir_resolution_for_unc_path() {
    let unc_path = std::path::Path::new(r"\\wsl.localhost\Ubuntu\home\user\project\.hadron\field.jsonl");
    let wsl_skills = hadron_lattice::wsl::wsl_skills_dir_for_field(unc_path);
    assert!(wsl_skills.is_some());
    let s = wsl_skills.unwrap().to_string_lossy().to_string();
    assert!(s.contains("skills"));
    assert!(s.contains("Ubuntu"));
}

#[test]
fn build_onboarding_seats_promotes_first_quark_to_orchestrator_and_rest_to_worker() {
    let seats = build_onboarding_seats(
        &|bin| bin == "claude" || bin == "agy",
        &[],
        false,
    );
    assert_eq!(seats.len(), 2);
    assert_eq!(seats[0].id.as_str(), "cli-claude");
    assert_eq!(seats[0].flavor, hadron_lattice::Flavor::Orchestrator);
    assert_eq!(seats[1].id.as_str(), "cli-agy");
    assert_eq!(seats[1].flavor, hadron_lattice::Flavor::Worker);

    // When an orchestrator already exists, all newly discovered seats are workers.
    let seats_with_existing = build_onboarding_seats(
        &|bin| bin == "claude" || bin == "agy",
        &[],
        true,
    );
    assert_eq!(seats_with_existing.len(), 2);
    assert_eq!(seats_with_existing[0].flavor, hadron_lattice::Flavor::Worker);
    assert_eq!(seats_with_existing[1].flavor, hadron_lattice::Flavor::Worker);
}

#[test]
fn build_onboarding_seats_falls_back_to_env_api_key_when_no_binaries_found() {
    let env = vec![("GEMINI_API_KEY".to_string(), "AIza-test-key".to_string())];
    let seats = build_onboarding_seats(&|_| false, &env, false);
    assert_eq!(seats.len(), 1);
    assert_eq!(seats[0].id.as_str(), "cli-gemini");
    assert_eq!(seats[0].flavor, hadron_lattice::Flavor::Orchestrator);
    assert_eq!(seats[0].secret_env, vec!["GEMINI_API_KEY".to_string()]);
}

#[test]
fn format_eval_command_summary_is_non_waking_and_includes_metrics_and_dream() {
    let mut skill_histogram = std::collections::BTreeMap::new();
    skill_histogram.insert("executing-plans".to_string(), 4);
    let report = hadron_gluon::eval::TrajectoryEvalReport {
        schema_version: hadron_gluon::eval::EVAL_SCHEMA_VERSION,
        total_events: 42,
        total_turns: 9,
        human_messages: 3,
        broadcast_count: 1,
        double_wake_incidents: vec![hadron_gluon::eval::DoubleWakeIncident {
            actor: QuarkId::new("acp-agy"),
            root_event_id: hadron_lattice::Event::new(
                Actor::Human,
                None,
                Kind::Message { body: "hi".into() },
            )
            .id,
            reason: "woken twice".into(),
            wake_event_ids: vec![],
        }],
        skill_histogram,
        turns_without_skill: 2,
        skill_misfires: vec![],
        selector_version_drift: vec![],
        legacy_misfires_prevented: 2,
        spend: hadron_gluon::eval::SpendTotals::default(),
        cache_hit_ratio: Some(0.75),
        gate: hadron_gluon::eval::GateSummary {
            passed: 3,
            blocked: 1,
            pass_rate: Some(0.75),
            ..Default::default()
        },
        reliability: hadron_gluon::eval::RuntimeReliabilitySummary {
            turn_errors: 2,
            stream_error_retries: 4,
            quota_depleted_skips: 1,
            worktree_errors: 1,
            liveness_advisories: 3,
            evidence_claim_advisories: 5,
            ..Default::default()
        },
        turn_latency: Default::default(),
        gate_latency: Default::default(),
        per_quark: Default::default(),
        binary_drift: None,
    };

    let without_dream = format_eval_command_summary_with_scope(&report, None, None);
    assert!(!without_dream.trim_start().starts_with('@'));
    assert!(without_dream.contains("9 turn(s) · 42 event(s)"));
    assert!(without_dream.contains("1 double-wake(s) · 0 skill misfire(s) · 2 legacy misfire(s) prevented"));
    assert!(without_dream.contains("3/4 passed (75.0%) · cache hit ratio 75.0%"));
    assert!(without_dream.contains("2 turn error(s) · 4 stream retr(ies) · 1 quota skip(s) · 1 worktree error(s) · 3 Rule 1 / 5 evidence advisor(ies)"));
    assert!(without_dream.contains("`executing-plans` (4)"));
    assert!(without_dream.contains("no persisted summary yet"));

    let dream = hadron_lattice::dream::DreamSummary {
        schema_version: hadron_lattice::dream::DREAM_SUMMARY_SCHEMA_VERSION,
        notes_scanned: 18,
        notes_cleaned: 1,
        stale_worktrees_found: 2,
        orphan_notes: vec!["old-note".into()],
        dead_index_links: vec!["missing-note".into()],
        duplicate_index_slugs: vec![],
        cold_notes: vec![],
        oversized_feature_rows: vec![],
        timestamp: 1_700_000_000,
    };
    let with_dream = format_eval_command_summary_with_scope(&report, Some(&dream), None);
    assert!(!with_dream.trim_start().starts_with('@'));
    assert!(with_dream.contains("18 notes scanned · 1 dead link(s) · 0 duplicate slug(s) · 2 stale worktree(s) · 1 orphan(s)"));

    let scoped = format_eval_command_summary_with_scope(&report, None, Some(5));
    assert!(!scoped.trim_start().starts_with('@'));
    assert!(scoped.starts_with("Trajectory Evaluation (active + up to 5 recent archive(s)): 9 turn(s)"));
    assert!(scoped.contains("- **Latency**: turn n/a (0) · gate n/a (0)"));
    assert!(!scoped.contains("audit block(s)"));

    let mut timed_report = report.clone();
    timed_report.gate.audit_blocks = 2;
    timed_report.turn_latency = hadron_gluon::eval::LatencySummary {
        samples: 4,
        p50_secs: Some(3.4),
        p90_secs: Some(8.2),
        max_secs: Some(12.1),
    };
    timed_report.gate_latency = hadron_gluon::eval::LatencySummary {
        samples: 3,
        p50_secs: Some(1.5),
        p90_secs: Some(4.0),
        max_secs: Some(6.25),
    };
    timed_report.per_quark.insert(
        "acp-agy".to_string(),
        hadron_gluon::eval::QuarkEvalSummary {
            turns: 5,
            turn_errors: 1,
            gate_passed: 3,
            gate_blocked: 1,
            spend: hadron_gluon::eval::SpendTotals::default(),
            cache_hit_ratio: Some(0.92),
            turn_latency: hadron_gluon::eval::LatencySummary {
                samples: 5,
                p50_secs: Some(12.5),
                p90_secs: Some(25.0),
                max_secs: Some(30.0),
            },
        },
    );
    let timed_summary = format_eval_command_summary_with_scope(&timed_report, None, None);
    assert!(!timed_summary.trim_start().starts_with('@'));
    assert!(timed_summary.contains("3/4 passed (75.0%) · 2 audit block(s) · cache hit ratio 75.0%"));
    assert!(timed_summary.contains("- **Latency**: turn 3.4s/8.2s/12.1s (4) · gate 1.5s/4.0s/6.2s (3)"));
    assert!(timed_summary.contains("- **Per-Quark**: `acp-agy` (5t · 1 err · 3/4 gate · 92.0% cache · p50 12.5s)"));
}

#[test]
fn parse_eval_args_handles_current_recent_and_invalid_inputs() {
    assert_eq!(parse_eval_args(""), Ok(EvalCommandArgs::Current));
    assert_eq!(parse_eval_args("   "), Ok(EvalCommandArgs::Current));
    assert_eq!(parse_eval_args("1"), Ok(EvalCommandArgs::Recent(1)));
    assert_eq!(parse_eval_args("5"), Ok(EvalCommandArgs::Recent(5)));
    assert_eq!(parse_eval_args("50"), Ok(EvalCommandArgs::Recent(50)));
    assert_eq!(parse_eval_args("--recent 5"), Ok(EvalCommandArgs::Recent(5)));
    assert_eq!(parse_eval_args("--recent=10"), Ok(EvalCommandArgs::Recent(10)));
    assert_eq!(parse_eval_args("-r 3"), Ok(EvalCommandArgs::Recent(3)));

    for bad in ["0", "51", "-1", "--recent", "-r", "--recent 0", "--recent 51", "--recent=abc", "--foo 5", "abc", "5 10"] {
        let err = parse_eval_args(bad).expect_err(&format!("expected usage error for `{bad}`"));
        assert!(!err.trim_start().starts_with('@'), "usage notice must never wake quarks: {err}");
        assert!(err.contains("Usage: `/eval`"), "missing usage hint for `{bad}`: {err}");
    }
}

#[test]
fn format_eval_command_summary_surfaces_orchestrator_and_reliability_breakdowns() {
    use std::collections::BTreeMap;

    let base_report = hadron_gluon::eval::TrajectoryEvalReport {
        schema_version: hadron_gluon::eval::EVAL_SCHEMA_VERSION,
        total_events: 20,
        total_turns: 6,
        human_messages: 2,
        broadcast_count: 0,
        double_wake_incidents: vec![],
        skill_histogram: BTreeMap::new(),
        turns_without_skill: 0,
        skill_misfires: vec![],
        selector_version_drift: vec![],
        legacy_misfires_prevented: 0,
        spend: hadron_gluon::eval::SpendTotals::default(),
        cache_hit_ratio: Some(0.8),
        gate: hadron_gluon::eval::GateSummary::default(),
        reliability: hadron_gluon::eval::RuntimeReliabilitySummary::default(),
        turn_latency: Default::default(),
        gate_latency: Default::default(),
        per_quark: Default::default(),
        binary_drift: None,
    };

    // Empty breakdowns must be omitted while orchestrator counters still render cleanly.
    let clean = format_eval_command_summary_with_scope(&base_report, None, None);
    assert!(clean.contains("0 orch recover(ies) / 0 halt(s)"));
    assert!(!clean.contains("Turn errors by class"));
    assert!(!clean.contains("Liveness advisory symbols"));
    assert!(!clean.contains("Evidence advisory reasons"));

    // Populated breakdowns sort descending by count then key ascending, omit zero counts,
    // sanitize backticks/newlines, and truncate beyond 6 items.
    let mut populated = base_report;
    populated.reliability.turn_errors = 4;
    populated.reliability.liveness_advisories = 3;
    populated.reliability.evidence_claim_advisories = 2;
    populated.reliability.orchestrator_recoveries = 2;
    populated.reliability.orchestrator_halts = 1;
    populated.reliability.turn_errors_by_class = BTreeMap::from([
        ("TurnTimeout".to_string(), 1),
        ("HardQuota(CreditsExhausted)".to_string(), 2),
        ("NonRetryable".to_string(), 1),
    ]);
    populated.reliability.liveness_advisory_symbols = BTreeMap::from([
        ("zeta_fn".to_string(), 1),
        ("alpha_fn".to_string(), 2),
        ("@mention`break\nline".to_string(), 1),
        ("zero_ignored".to_string(), 0),
    ]);
    populated.reliability.evidence_advisory_reasons = BTreeMap::from([
        ("reason_g".to_string(), 7),
        ("reason_f".to_string(), 6),
        ("reason_e".to_string(), 5),
        ("reason_d".to_string(), 4),
        ("reason_c".to_string(), 3),
        ("reason_b".to_string(), 2),
        ("reason_a".to_string(), 1),
    ]);

    let summary = format_eval_command_summary_with_scope(&populated, None, None);
    assert!(!summary.trim_start().starts_with('@'));
    assert!(summary.contains("2 orch recover(ies) / 1 halt(s)"));
    assert!(summary.contains(
        "- **Turn errors by class**: `HardQuota(CreditsExhausted)`: 2, `NonRetryable`: 1, `TurnTimeout`: 1"
    ));
    assert!(summary.contains(
        "- **Liveness advisory symbols**: `alpha_fn`: 2, `@mention'break line`: 1, `zeta_fn`: 1"
    ));
    assert!(!summary.contains("zero_ignored"));
    assert!(summary.contains(
        "- **Evidence advisory reasons**: `reason_g`: 7, `reason_f`: 6, `reason_e`: 5, `reason_d`: 4, `reason_c`: 3, `reason_b`: 2 (+1 more)"
    ));
    // Every line must stay non-waking (never start with `@`).
    for line in summary.lines() {
        assert!(
            !line.trim_start().starts_with('@'),
            "eval summary line must never start with `@`: {line}"
        );
    }
    assert_eq!(
        format_eval_reliability_breakdown(&populated.reliability.turn_errors_by_class, 0),
        None
    );

    // Multi-line double-wake and skill-misfire reasons with embedded `\n@mention` must be
    // flattened onto their bullet line so `/eval` output stays strictly non-waking.
    let mut with_incidents = populated;
    let dummy_id = Event::new(Actor::Human, None, Kind::Message { body: "hi".into() }).id;
    with_incidents.double_wake_incidents.push(
        hadron_gluon::eval::DoubleWakeIncident {
            actor: QuarkId::new("acp-agy"),
            root_event_id: dummy_id.clone(),
            wake_event_ids: vec![dummy_id.clone()],
            reason: "duplicate wake\n@Antigravity do not wake\r\n@orchestrator either".into(),
        },
    );
    with_incidents
        .skill_misfires
        .push(hadron_gluon::eval::SkillMisfire {
            actor: QuarkId::new("cli-agy"),
            event_id: dummy_id,
            skill_id: "release\n@bad".into(),
            reason: "path segment match\n@Antigravity run release".into(),
        });
    let incident_summary = format_eval_command_summary_with_scope(&with_incidents, None, None);
    assert!(incident_summary.contains(
        "- **Double-wake**: `acp-agy` — duplicate wake @Antigravity do not wake  @orchestrator either"
    ));
    assert!(incident_summary.contains(
        "- **Skill misfire**: `cli-agy` (`release @bad`) — path segment match @Antigravity run release"
    ));
    for line in incident_summary.lines() {
        assert!(
            !line.trim_start().starts_with('@'),
            "incident/misfire summary line must never start with `@`: {line}"
        );
    }
}

#[test]
fn roster_cards_from_team_preserves_flavor_and_deny_skills() {
    let mut team = Team::default();
    let mut seat = Seat::cli(
        QuarkId::new("cli-agy"),
        "antigravity",
        "gemini-4-hydrogen-high",
        hadron_lattice::Flavor::Orchestrator,
    );
    seat.display_name = Some("Agy".to_string());
    seat.deny_skills = vec!["release".to_string()];
    team.quarks.push(seat);

    let cards = roster_cards_from_team(&team);
    assert_eq!(cards.len(), 1);
    assert_eq!(cards[0].id.as_str(), "cli-agy");
    assert_eq!(cards[0].display_name.as_deref(), Some("Agy"));
    assert_eq!(cards[0].flavor, hadron_lattice::Flavor::Orchestrator);
    assert_eq!(cards[0].deny_skills, vec!["release".to_string()]);
}

#[test]
fn write_settle_adr_writes_file_on_success_and_reports_error_on_failure() {
    let tmp = tempfile::tempdir().unwrap();
    let (actor, msg) = write_settle_adr(tmp.path(), "2026-11-29", "Adopt SQLite for metadata");
    assert_eq!(actor, Actor::Human);
    assert!(msg.contains("Debate Settled"));
    assert!(msg.contains(".hadron/docs/adr/2026-11-29-adopt-sqlite-for-metadata.md"));
    let written = std::fs::read_to_string(
        tmp.path().join(".hadron/docs/adr/2026-11-29-adopt-sqlite-for-metadata.md"),
    )
    .expect("ADR file should be created");
    assert!(written.contains("Adopt SQLite for metadata"));

    // Block `.hadron/docs/adr` with a regular file so directory creation fails.
    let blocked = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(blocked.path().join(".hadron/docs")).unwrap();
    std::fs::write(blocked.path().join(".hadron/docs/adr"), "not a dir").unwrap();
    let (err_actor, err_msg) = write_settle_adr(blocked.path(), "2026-11-29", "Blocked Verdict");
    assert_eq!(err_actor, Actor::Gluon);
    assert!(err_msg.contains("Failed to save Architectural Decision Record"));
    assert!(!err_msg.contains("Debate Settled"));
}

#[test]
fn newest_new_chat_row_ignores_trailing_status_row() {
    let now = chrono::Utc::now();
    let old_msg = crate::model::MessageRow {
        from: "human".into(),
        to: None,
        body: "do work".into(),
        kind_label: "message",
        usage: None,
        ts: now,
        legacy_used_tokens: None,
        turn: None,
        severity: None,
        receipt: None,
    };
    let gluon_err = crate::model::MessageRow {
        from: "gluon".into(),
        to: Some("orch".into()),
        body: "@orchestrator Quark `w2` turn errored: stream failed".into(),
        kind_label: "message",
        usage: None,
        ts: now,
        legacy_used_tokens: None,
        turn: None,
        severity: Some(hadron_lattice::Severity::Error),
        receipt: None,
    };
    let trailing_status = crate::model::MessageRow {
        from: "w2".into(),
        to: None,
        body: "error".into(),
        kind_label: "status",
        usage: None,
        ts: now,
        legacy_used_tokens: None,
        turn: None,
        severity: Some(hadron_lattice::Severity::Error),
        receipt: None,
    };
    let rows = vec![old_msg, gluon_err.clone(), trailing_status.clone()];
    let picked = newest_new_chat_row(&rows, 1).expect("must find newly-appended chat row");
    assert_eq!(picked, &gluon_err);

    let status_only = vec![rows[0].clone(), trailing_status];
    assert_eq!(newest_new_chat_row(&status_only, 1), None);
}

#[test]
fn classify_chat_alert_treats_error_severity_as_urgent_error() {
    let now = chrono::Utc::now();
    let base_row = crate::model::MessageRow {
        from: "gluon".into(),
        to: Some("orch".into()),
        body: "@orchestrator Quark `w2` turn errored: boom".into(),
        kind_label: "message",
        usage: None,
        ts: now,
        legacy_used_tokens: None,
        turn: None,
        severity: Some(hadron_lattice::Severity::Error),
        receipt: None,
    };
    assert_eq!(
        classify_chat_alert(&base_row, false, &[]),
        Some(ChatAlert::Error {
            title: "Quark error".to_string()
        })
    );

    let mut quark_err = base_row.clone();
    quark_err.from = "opus".into();
    assert_eq!(
        classify_chat_alert(&quark_err, false, &[]),
        Some(ChatAlert::Error {
            title: "opus error".to_string()
        })
    );

    let mut normal_quark = base_row.clone();
    normal_quark.from = "opus".into();
    normal_quark.severity = None;
    normal_quark.body = "done".into();
    assert_eq!(
        classify_chat_alert(&normal_quark, false, &[]),
        Some(ChatAlert::TurnFinish {
            title: "opus finished turn".to_string()
        })
    );
    assert_eq!(
        classify_chat_alert(&normal_quark, true, &[]),
        Some(ChatAlert::Blocked {
            title: "opus needs approval".to_string()
        })
    );

    let mut human = base_row;
    human.from = "human".into();
    human.severity = None;
    assert_eq!(classify_chat_alert(&human, false, &[]), None);
}

#[test]
fn gather_health_summary_counts_worktrees_and_reports_daemon_state() {
    let tmp = tempfile::tempdir().unwrap();
    let hadron_dir = tmp.path().join(".hadron");
    let field_path = hadron_dir.join("field.jsonl");
    let trees_dir = hadron_gluon::worktree::trees_dir(tmp.path());
    std::fs::create_dir_all(trees_dir.join("wt-alpha")).unwrap();
    std::fs::create_dir_all(trees_dir.join("wt-beta")).unwrap();
    std::fs::write(trees_dir.join("not-a-dir.txt"), "ignored").unwrap();
    std::fs::write(hadron_dir.join("gluon.lock"), "999999999").unwrap();

    let summary = gather_health_summary(&field_path, tmp.path());
    assert!(summary.contains("999999999"));
    assert!(summary.contains("2"));
}

#[test]
fn clear_archived_sessions_handles_missing_happy_and_error_paths() {
    let tmp = tempfile::tempdir().unwrap();
    let missing = tmp.path().join("no-such-sessions");
    assert_eq!(clear_archived_sessions(&missing), Ok(0));

    let sessions_dir = tmp.path().join("sessions");
    std::fs::create_dir_all(sessions_dir.join("20261130_100000")).unwrap();
    std::fs::create_dir_all(sessions_dir.join("20261130_110000")).unwrap();
    std::fs::write(sessions_dir.join("keep-file.txt"), "not a dir").unwrap();

    assert_eq!(clear_archived_sessions(&sessions_dir), Ok(2));
    assert!(!sessions_dir.join("20261130_100000").exists());
    assert!(!sessions_dir.join("20261130_110000").exists());
    assert!(sessions_dir.join("keep-file.txt").exists());

    // Passing a regular file as sessions_dir propagates read_dir error.
    let blocked = sessions_dir.join("keep-file.txt");
    let err = clear_archived_sessions(&blocked).unwrap_err();
    assert!(err.contains("Failed to read sessions directory"));
}

#[test]
fn export_session_markdown_writes_file_and_surfaces_io_errors() {
    let tmp = tempfile::tempdir().unwrap();
    let hadron_dir = tmp.path().join(".hadron");
    let sessions_dir = hadron_dir.join("sessions");
    let archived_dir = sessions_dir.join("20261130_090000");
    std::fs::create_dir_all(&archived_dir).unwrap();
    io::append_event(
        &archived_dir.join("field.jsonl"),
        &Event::new(
            Actor::Human,
            None,
            Kind::Message {
                body: "hello export".to_string(),
            },
        ),
    )
    .unwrap();

    let ok = export_session_markdown(
        &hadron_dir,
        &sessions_dir,
        "20261130_090000",
        None,
        "20261130120000",
    )
    .expect("archived export should succeed");
    assert!(ok.contains("Exported"));
    let exported = hadron_dir
        .join("exports")
        .join("20261130_090000-20261130120000.md");
    let content = std::fs::read_to_string(&exported).unwrap();
    assert!(content.contains("hello export"));

    // Empty session surfaces clean error.
    let empty_err = export_session_markdown(
        &hadron_dir,
        &sessions_dir,
        "missing-session",
        None,
        "20261130120000",
    )
    .unwrap_err();
    assert!(empty_err.contains("No chat messages found"));

    // Blocking `exports` with a regular file surfaces create_dir_all error.
    let blocked_hadron = tmp.path().join("blocked-hadron");
    std::fs::create_dir_all(&blocked_hadron).unwrap();
    std::fs::write(blocked_hadron.join("exports"), "not a dir").unwrap();
    let row = crate::model::MessageRow {
        from: "human".into(),
        to: None,
        body: "msg".into(),
        kind_label: "message",
        usage: None,
        ts: chrono::Utc::now(),
        legacy_used_tokens: None,
        turn: None,
        severity: None,
        receipt: None,
    };
    let io_err = export_session_markdown(
        &blocked_hadron,
        &sessions_dir,
        "",
        Some(&[row]),
        "20261130120000",
    )
    .unwrap_err();
    assert!(io_err.contains("Failed to create exports directory"));
}

#[test]
fn add_skill_to_repo_handles_inline_path_and_errors() {
    let tmp = tempfile::tempdir().unwrap();
    let ok = add_skill_to_repo(
        tmp.path(),
        crate::text::AddSkillSource::Inline {
            name: "quick-check".to_string(),
            content: "Always run tests first.".to_string(),
        },
    )
    .expect("inline skill write should succeed");
    assert!(ok.contains("quick-check.md"));
    let written = std::fs::read_to_string(tmp.path().join(".hadron/skills/quick-check.md")).unwrap();
    assert!(written.contains("name: quick-check"));
    assert!(written.contains("Always run tests first."));

    // Missing source file surfaces read error.
    let read_err = add_skill_to_repo(
        tmp.path(),
        crate::text::AddSkillSource::Path("nonexistent.md".to_string()),
    )
    .unwrap_err();
    assert!(read_err.contains("could not read"));

    // Blocked `.hadron/skills` surfaces create_dir_all error.
    let blocked = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(blocked.path().join(".hadron")).unwrap();
    std::fs::write(blocked.path().join(".hadron/skills"), "not a dir").unwrap();
    let dir_err = add_skill_to_repo(
        blocked.path(),
        crate::text::AddSkillSource::Inline {
            name: "my-skill".to_string(),
            content: "body".to_string(),
        },
    )
    .unwrap_err();
    assert!(dir_err.contains("Failed to create skills directory"));
}

#[test]
fn learn_into_nucleus_writes_laws_notes_and_enforces_budget() {
    let tmp = tempfile::tempdir().unwrap();
    let hadron_dir = tmp.path().join(".hadron");

    let law_msg = learn_into_nucleus(
        &hadron_dir,
        "learn-std-model",
        "Always verify baseline first",
        4096,
    )
    .expect("learn-std-model should succeed");
    assert!(law_msg.contains("laws.md"));
    let laws = std::fs::read_to_string(hadron_dir.join("nucleus/laws.md")).unwrap();
    assert!(laws.contains("- Always verify baseline first"));

    let note_msg = learn_into_nucleus(
        &hadron_dir,
        "learn",
        "Keep UI render methods disk-free",
        4096,
    )
    .expect("learn should succeed");
    assert!(note_msg.contains("Pinned lesson"));
    let index = std::fs::read_to_string(hadron_dir.join("nucleus/index.md")).unwrap();
    assert!(index.contains("Keep UI render methods disk-free"));

    // Tiny budget refuses before writing note.
    let budget_err = learn_into_nucleus(
        &hadron_dir,
        "learn",
        "Another lesson that overflows budget",
        10,
    )
    .unwrap_err();
    assert!(budget_err.contains("refused"));
    assert!(budget_err.contains("10-byte budget"));
}

#[test]
fn resume_archived_session_swaps_fields_and_surfaces_errors() {
    let tmp = tempfile::tempdir().unwrap();
    let hadron_dir = tmp.path().join(".hadron");
    let field_path = hadron_dir.join("field.jsonl");
    let sessions_dir = hadron_dir.join("sessions");
    let chosen_dir = sessions_dir.join("20261129_080000");
    std::fs::create_dir_all(&chosen_dir).unwrap();

    io::append_event(
        &field_path,
        &Event::new(
            Actor::Human,
            None,
            Kind::Message {
                body: "current session message".to_string(),
            },
        ),
    )
    .unwrap();
    io::append_event(
        &chosen_dir.join("field.jsonl"),
        &Event::new(
            Actor::Human,
            None,
            Kind::Message {
                body: "archived session message".to_string(),
            },
        ),
    )
    .unwrap();

    let roster = vec![crate::model::RosterRow {
        id: "acp-agy".to_string(),
        display_name: Some("agy".to_string()),
        state: hadron_lattice::QuarkState::Ground,
        mode: hadron_lattice::Mode::Bypass,
        mode_is_override: false,
        vendor: "google".to_string(),
        model: "gemini-2.5-pro".to_string(),
        flavor: None,
        transport: hadron_lattice::Transport::Acp,
        effort: None,
        enabled: true,
        adopted: true,
        tokens: 0,
        unknown_turns: 0,
    }];

    let outcome = resume_archived_session(
        &field_path,
        &sessions_dir,
        "20261129_080000",
        &roster,
        "20261130_180000",
    )
    .expect("resume should succeed");
    assert!(outcome.warning.is_none());
    assert!(!chosen_dir.exists(), "resumed archive dir should be removed");
    assert!(sessions_dir.join("20261130_180000/field.jsonl").exists());

    let live_events = io::read_events(&field_path).unwrap();
    assert!(live_events.iter().any(|e| matches!(
        &e.kind,
        Kind::Message { body } if body == "archived session message"
    )));
    assert!(live_events.iter().any(|e| matches!(&e.kind, Kind::Reboot)));

    // Unknown target surfaces clean error.
    let missing_err = resume_archived_session(
        &field_path,
        &sessions_dir,
        "does-not-exist",
        &roster,
        "20261130_180001",
    )
    .unwrap_err();
    assert!(missing_err.contains("No archived session matches"));
}

#[test]
fn clear_session_in_order_resets_worktrees_before_field_write_and_daemon_wake() {
    let tmp = tempfile::tempdir().unwrap();
    let hadron_dir = tmp.path().join(".hadron");
    std::fs::create_dir_all(&hadron_dir).unwrap();
    let field_path = hadron_dir.join("field.jsonl");
    let session_id = "20261201_154500";
    let session_dir = hadron_dir.join("sessions").join(session_id);

    io::append_event(
        &field_path,
        &Event::new(
            Actor::Human,
            None,
            Kind::Message {
                body: "pre-clear message".to_string(),
            },
        ),
    )
    .unwrap();

    let post_events = build_post_clear_events(session_id, hadron_lattice::Mode::Bypass, &[], None);
    let order = std::cell::RefCell::new(Vec::<&'static str>::new());

    let res = clear_session_in_order(
        &field_path,
        &session_dir,
        session_id,
        &post_events,
        || {
            // During worktree reset, neither archive nor replacement has occurred yet.
            assert!(
                !session_dir.join("field.jsonl").exists(),
                "field must not be archived before worktree reset completes"
            );
            let pre = io::read_events(&field_path).unwrap();
            assert_eq!(pre.len(), 1);
            order.borrow_mut().push("reset");
        },
        |path| {
            assert_eq!(path, field_path.as_path());
            assert!(
                session_dir.join("field.jsonl").exists(),
                "field must be archived before daemon wake"
            );
            let live = io::read_events(&field_path).unwrap();
            assert!(live.iter().any(|e| matches!(
                &e.kind,
                Kind::Command { cmd, .. } if cmd == "/clear"
            )));
            order.borrow_mut().push("wake");
        },
    );

    assert!(res.is_ok(), "expected clean clear, got: {res:?}");
    assert_eq!(*order.borrow(), vec!["reset", "wake"]);

    // Failure path: colliding session_dir path makes clear fail, skipping wake and returning concrete error.
    let blocked_session_dir = hadron_dir.join("blocked-session-file");
    std::fs::write(&blocked_session_dir, "not a dir").unwrap();
    let fail_order = std::cell::RefCell::new(Vec::<&'static str>::new());
    let err_fail = clear_session_in_order(
        &field_path,
        &blocked_session_dir,
        "20261201_154501",
        &post_events,
        || fail_order.borrow_mut().push("reset"),
        |_| fail_order.borrow_mut().push("wake"),
    )
    .expect_err("colliding session_dir must fail clear");
    assert!(
        err_fail.contains("Failed to archive and clear field on disk:"),
        "unexpected clear error diagnostic: {err_fail}"
    );
    assert_eq!(*fail_order.borrow(), vec!["reset"]);
}

#[test]
fn sync_nucleus_notes_persists_bidirectionally_and_preserves_existing() {
    let tmp = tempfile::tempdir().unwrap();
    let local_dir = tmp.path().join("local").join("notes");
    let global_dir = tmp.path().join("global").join("notes");
    std::fs::create_dir_all(&local_dir).unwrap();
    std::fs::create_dir_all(&global_dir).unwrap();

    // Shared note exists in both with differing content — both must remain intact.
    std::fs::write(local_dir.join("shared.md"), "local shared body").unwrap();
    std::fs::write(global_dir.join("shared.md"), "global shared body").unwrap();
    // Local-only and global-only notes.
    std::fs::write(local_dir.join("local-only.md"), "from local").unwrap();
    std::fs::write(global_dir.join("global-only.md"), "from global").unwrap();
    // Subdirectories and non-.md files must be ignored.
    std::fs::create_dir_all(local_dir.join("nested.md")).unwrap();
    std::fs::write(local_dir.join("scratch.txt"), "ignore me").unwrap();
    std::fs::write(global_dir.join("stale.tmp"), "ignore tmp").unwrap();

    let outcome = sync_nucleus_notes(&local_dir, &global_dir);
    assert!(outcome.errors.is_empty(), "unexpected errors: {:?}", outcome.errors);
    assert_eq!(outcome.merged_count, 3);
    assert_eq!(outcome.new_local, 1);
    assert_eq!(outcome.new_global, 1);
    assert_eq!(outcome.written_local, 1);
    assert_eq!(outcome.written_global, 1);

    assert_eq!(
        std::fs::read_to_string(local_dir.join("global-only.md")).unwrap(),
        "from global"
    );
    assert_eq!(
        std::fs::read_to_string(global_dir.join("local-only.md")).unwrap(),
        "from local"
    );
    assert_eq!(
        std::fs::read_to_string(local_dir.join("shared.md")).unwrap(),
        "local shared body"
    );
    assert_eq!(
        std::fs::read_to_string(global_dir.join("shared.md")).unwrap(),
        "global shared body"
    );
    assert!(!global_dir.join("scratch.txt").exists());
    assert!(!global_dir.join("nested.md").exists());
    assert!(!local_dir.join("stale.tmp").exists());

    // Missing destination dir is created automatically, and zero leftover .tmp files remain.
    let fresh_global = tmp.path().join("fresh-global").join("notes");
    let second = sync_nucleus_notes(&local_dir, &fresh_global);
    assert!(second.errors.is_empty(), "unexpected errors: {:?}", second.errors);
    assert_eq!(second.written_global, 3);
    assert!(fresh_global.join("local-only.md").exists());
    for dir in [&local_dir, &global_dir, &fresh_global] {
        let tmps: Vec<_> = std::fs::read_dir(dir)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|e| {
                let name = e.file_name().to_string_lossy().to_string();
                name.ends_with(".tmp") && name != "stale.tmp"
            })
            .collect();
        assert!(tmps.is_empty(), "leftover temp files in {}: {tmps:?}", dir.display());
    }

    // Error path: target directory is an existing regular file.
    let blocked_global = tmp.path().join("not-a-dir");
    std::fs::write(&blocked_global, "blocker").unwrap();
    let err_outcome = sync_nucleus_notes(&local_dir, &blocked_global);
    assert!(!err_outcome.errors.is_empty());
    let report = format_nucleus_sync_report(&err_outcome);
    assert!(report.contains("Errors ("));
}

#[test]
fn resolve_replay_target_handles_live_full_prefix_and_missing_ids() {
    let ev1 = Event::new(Actor::Human, None, Kind::Message { body: "one".into() });
    let ev2 = Event::new(Actor::Gluon, None, Kind::Message { body: "two".into() });
    let events = vec![ev1.clone(), ev2.clone()];

    assert_eq!(resolve_replay_target(&events, "").unwrap(), None);
    assert_eq!(resolve_replay_target(&events, "live").unwrap(), None);
    assert_eq!(resolve_replay_target(&events, "LIVE").unwrap(), None);

    let full = ev1.id.to_string();
    assert_eq!(
        resolve_replay_target(&events, &full).unwrap(),
        Some((full.clone(), ev1.ts))
    );

    let prefix_len = (0..full.len())
        .find(|&n| n >= 4 && !ev2.id.to_string().starts_with(&full[..n]))
        .unwrap_or(full.len());
    let lower_prefix = full[..prefix_len].to_ascii_lowercase();
    assert_eq!(
        resolve_replay_target(&events, &lower_prefix).unwrap(),
        Some((full, ev1.ts))
    );

    let missing = resolve_replay_target(&events, "00000000000000000000000000").unwrap_err();
    assert!(missing.contains("not found"));
}

#[test]
fn fork_field_session_writes_resumable_archive_and_rejects_missing_event() {
    let tmp = tempfile::tempdir().unwrap();
    let sessions_dir = tmp.path().join("sessions");
    let ev1 = Event::new(Actor::Human, None, Kind::Message { body: "first".into() });
    let ev2 = Event::new(Actor::Human, None, Kind::Message { body: "second".into() });
    let ev3 = Event::new(Actor::Human, None, Kind::Message { body: "third".into() });
    let ev3_id = ev3.id.to_string();
    let events = vec![ev1.clone(), ev2.clone(), ev3];

    let missing = fork_field_session(&sessions_dir, &events, "00000000").unwrap_err();
    assert!(missing.contains("not found"));

    let ev2_id = ev2.id.to_string();
    let unique_len = (1..=ev2_id.len())
        .find(|&n| {
            !ev1.id.to_string().starts_with(&ev2_id[..n])
                && !ev3_id.starts_with(&ev2_id[..n])
        })
        .unwrap_or(ev2_id.len());
    let fork = fork_field_session(&sessions_dir, &events, &ev2_id[..unique_len]).unwrap();
    assert_eq!(fork.event_count, 2);
    let fork_field = sessions_dir.join(&fork.fork_id).join("field.jsonl");
    assert!(fork_field.exists());

    let persisted = io::read_events(&fork_field).unwrap();
    assert_eq!(persisted.len(), 3);
    assert_eq!(persisted[0].id, ev1.id);
    assert_eq!(persisted[1].id, ev2.id);
    assert!(matches!(
        (&persisted[2].from, &persisted[2].to, &persisted[2].kind),
        (Actor::Gluon, None, Kind::SessionName { name }) if name == &fork.name
    ));

    let listed = crate::model::list_sessions(&sessions_dir);
    assert!(listed
        .iter()
        .any(|s| s.id == fork.fork_id && s.name.as_deref() == Some(fork.name.as_str())));
}

#[test]
fn execute_clip_command_round_trips_and_clears() {
    let tmp = tempfile::tempdir().unwrap();
    assert!(execute_clip_command(tmp.path(), "list").contains("empty"));
    assert!(execute_clip_command(tmp.path(), "put api_url https://example.test").contains("Stored clip `api_url`"));
    assert!(execute_clip_command(tmp.path(), "get api_url").contains("https://example.test"));
    assert!(execute_clip_command(tmp.path(), "list").contains("`api_url`"));
    assert!(execute_clip_command(tmp.path(), "clear").contains("Cleared 1 clip"));
}

#[test]
fn execute_schedule_command_and_run_skip_round_trip() {
    let tmp = tempfile::tempdir().unwrap();
    let add_out = execute_schedule_command(tmp.path(), "add nightly @daily Run nightly check");
    assert!(add_out.contains("Scheduled task `nightly` saved"));

    let list_out = execute_schedule_command(tmp.path(), "list");
    assert!(list_out.contains("`nightly`"));

    let dis_out = execute_schedule_command(tmp.path(), "disable nightly");
    assert!(dis_out.contains("disabled"));

    let run_out = execute_run_scheduled_job(tmp.path(), "nightly");
    assert_eq!(run_out.cleared_overdue_id.as_deref(), Some("nightly"));
    assert!(run_out.message.contains("Run nightly check"));

    let skip_out = execute_skip_scheduled_job(tmp.path(), "nightly");
    assert_eq!(skip_out.cleared_overdue_id.as_deref(), Some("nightly"));
    assert!(skip_out.message.contains("skipped"));

    let rm_out = execute_schedule_command(tmp.path(), "remove nightly");
    assert!(rm_out.contains("removed"));
}

#[test]
fn format_baseline_outcome_reports_spawn_error_as_failure() {
    let msg = format_baseline_outcome(Err("No such file or directory".to_string()));
    assert!(msg.contains("FAILED"), "spawn error must report FAILED: {msg}");
    assert!(msg.contains("No such file or directory"));
    assert!(
        !msg.contains("0 failing tests"),
        "spawn error must never report false-green 0 failing tests: {msg}"
    );
}

#[test]
fn format_baseline_outcome_reports_compile_error_nonzero_exit_as_failure() {
    let stderr = "\
   Compiling hadron-chamber v0.33.65
error[E0425]: cannot find value `missing_ident` in this scope
  --> crates/hadron-chamber/src/app/actions.rs:10:5
error: could not compile `hadron` (lib test) due to 1 previous error
";
    let msg = format_baseline_outcome(Ok((false, Some(101), stderr.to_string())));
    assert!(msg.contains("FAILED"), "compile error must report FAILED: {msg}");
    assert!(msg.contains("exit 101"), "exit code should be surfaced: {msg}");
    assert!(
        msg.contains("error[E0425]"),
        "compiler diagnostic line should be surfaced: {msg}"
    );
    assert!(
        !msg.contains("Workspace baseline verified"),
        "compile error must never claim baseline verified: {msg}"
    );
}

#[test]
fn format_baseline_outcome_reports_passing_and_known_failures() {
    let pass_msg = format_baseline_outcome(Ok((
        true,
        Some(0),
        "test a::ok ... ok\ntest result: ok. 1 passed; 0 failed;\n".to_string(),
    )));
    assert!(pass_msg.contains("Workspace baseline verified: 0 failing tests."));

    let fail_msg = format_baseline_outcome(Ok((
        false,
        Some(101),
        "test legacy::broken ... FAILED\ntest result: FAILED. 0 passed; 1 failed;\n"
            .to_string(),
    )));
    assert!(fail_msg.contains("Known failing tests: 1"));
    assert!(fail_msg.contains("Workspace baseline contains pre-existing failures"));
}

#[test]
fn build_baseline_command_spec_applies_limits_wsl_wrapping_and_test_threads() {
    let env_val = |spec: &BaselineCommandSpec, key: &str| -> Option<String> {
        spec.env
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.clone())
    };

    let wsl_repo = std::path::Path::new(r"\\wsl.localhost\Ubuntu\home\dev\hadron");
    let wsl_target = std::path::Path::new(r"\\wsl.localhost\Ubuntu\home\dev\hadron\target");
    let auto_team = Team::default();
    let auto_threads = hadron_lattice::default_auto_test_max_threads().to_string();
    let wsl_spec = build_baseline_command_spec(wsl_repo, Some(wsl_target), &auto_team);
    assert_eq!(wsl_spec.program, "wsl.exe");
    assert!(wsl_spec.low_priority);
    assert!(wsl_spec.args.contains(&"--exec".to_string()));
    assert!(wsl_spec.args.contains(&format!("--test-threads={auto_threads}")));
    assert_eq!(env_val(&wsl_spec, "CARGO_INCREMENTAL").as_deref(), Some("0"));
    assert_eq!(
        env_val(&wsl_spec, "HADRON_TEST_LOW_PRIORITY").as_deref(),
        Some("1")
    );
    assert_eq!(
        env_val(&wsl_spec, "CARGO_BUILD_JOBS").as_deref(),
        Some(auto_threads.as_str())
    );
    assert_eq!(
        env_val(&wsl_spec, "RUST_TEST_THREADS").as_deref(),
        Some(auto_threads.as_str())
    );
    assert_eq!(
        env_val(&wsl_spec, "RAYON_NUM_THREADS").as_deref(),
        Some(auto_threads.as_str())
    );
    assert_eq!(
        env_val(&wsl_spec, "CARGO_TARGET_DIR").as_deref(),
        Some("/home/dev/hadron/target")
    );
    let wslenv = wsl_spec
        .wslenv
        .expect("WSLENV must be set when running under WSL");
    for key in [
        "CARGO_INCREMENTAL/u",
        "HADRON_TEST_LOW_PRIORITY/u",
        "CARGO_BUILD_JOBS/u",
        "RUST_TEST_THREADS/u",
        "RAYON_NUM_THREADS/u",
        "CARGO_TARGET_DIR/u",
    ] {
        assert!(wslenv.contains(key), "WSLENV missing {key}: {wslenv}");
    }

    let native_repo = std::path::Path::new("/home/dev/hadron");
    let native_target = std::path::Path::new("/home/dev/hadron/target");
    let mut uncapped_team = Team::default();
    uncapped_team.test_low_priority = Some(false);
    uncapped_team.test_max_threads = Some(0);
    let uncapped_spec =
        build_baseline_command_spec(native_repo, Some(native_target), &uncapped_team);
    assert_eq!(uncapped_spec.program, "cargo");
    assert!(!uncapped_spec.low_priority);
    assert_eq!(uncapped_spec.wslenv, None);
    assert_eq!(uncapped_spec.args, vec!["test", "--workspace"]);
    assert_eq!(
        env_val(&uncapped_spec, "CARGO_INCREMENTAL").as_deref(),
        Some("0")
    );
    assert_eq!(
        env_val(&uncapped_spec, "HADRON_TEST_LOW_PRIORITY").as_deref(),
        Some("0")
    );
    assert_eq!(env_val(&uncapped_spec, "CARGO_BUILD_JOBS"), None);
    assert_eq!(env_val(&uncapped_spec, "RUST_TEST_THREADS"), None);
    assert_eq!(env_val(&uncapped_spec, "RAYON_NUM_THREADS"), None);
    assert_eq!(
        env_val(&uncapped_spec, "CARGO_TARGET_DIR").as_deref(),
        Some("/home/dev/hadron/target")
    );
}

#[test]
fn reset_energy_ledger_clears_rows_and_surfaces_sqlite_errors() {
    let tmp = tempfile::tempdir().unwrap();
    let missing_dir_db = tmp.path().join("nonexistent-dir").join("ledger.db");
    let open_err = reset_energy_ledger(&missing_dir_db, None, "all seats").unwrap_err();
    assert!(
        open_err.contains("Failed to open token usage ledger"),
        "open failure must be surfaced: {open_err}"
    );

    let no_table_db = tmp.path().join("empty.db");
    {
        let _conn = rusqlite::Connection::open(&no_table_db).unwrap();
    }
    let exec_err = reset_energy_ledger(&no_table_db, Some("acp-agy"), "`acp-agy`").unwrap_err();
    assert!(
        exec_err.contains("Failed to reset token usage ledger"),
        "missing table error must be surfaced: {exec_err}"
    );

    let db_path = tmp.path().join("ledger.db");
    let conn = rusqlite::Connection::open(&db_path).unwrap();
    conn.execute(
        "CREATE TABLE usage (quark_id TEXT PRIMARY KEY, used_tokens INTEGER NOT NULL)",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO usage (quark_id, used_tokens) VALUES (?1, ?2), (?3, ?4)",
        rusqlite::params!["acp-agy", 1000_i64, "cli-claude", 2000_i64],
    )
    .unwrap();
    drop(conn);

    let single_ok = reset_energy_ledger(&db_path, Some("acp-agy"), "`acp-agy`").unwrap();
    assert!(single_ok.contains("Reset token usage ledger for `acp-agy`"));
    assert!(single_ok.contains("1 record(s) cleared"));

    let conn = rusqlite::Connection::open(&db_path).unwrap();
    let remaining: i64 = conn
        .query_row("SELECT COUNT(*) FROM usage", [], |r| r.get(0))
        .unwrap();
    assert_eq!(remaining, 1);
    drop(conn);

    let all_ok = reset_energy_ledger(&db_path, None, "all seats").unwrap();
    assert!(all_ok.contains("Reset token usage ledger for all seats"));
    assert!(all_ok.contains("1 record(s) cleared"));

    let conn = rusqlite::Connection::open(&db_path).unwrap();
    let remaining_after: i64 = conn
        .query_row("SELECT COUNT(*) FROM usage", [], |r| r.get(0))
        .unwrap();
    assert_eq!(remaining_after, 0);
}

#[test]
fn perform_clear_field_with_events_surfaces_pre_clear_append_error() {
    let tmp = tempfile::tempdir().unwrap();
    let missing_parent_field = tmp.path().join("missing").join("field.jsonl");
    let session_dir = tmp.path().join("sessions").join("20261203_000000");
    let err = perform_clear_field_with_events(
        &missing_parent_field,
        &session_dir,
        "20261203_000000",
        &[],
    )
    .unwrap_err();
    assert_eq!(err.kind(), std::io::ErrorKind::NotFound);
}

#[test]
fn chamber_gluon_chat_and_post_clear_messages_stamp_info_severity() {
    let gluon_ev = build_chat_message_event(Actor::Gluon, "notice".into());
    assert_eq!(gluon_ev.severity, Some(hadron_lattice::Severity::Info));

    let human_ev = build_chat_message_event(Actor::Human, "hello".into());
    assert_eq!(human_ev.severity, None);

    let quark_ev = build_chat_message_event(Actor::Quark(QuarkId::new("agy")), "done".into());
    assert_eq!(quark_ev.severity, None);

    let post_events = build_post_clear_events(
        "20261222_205000",
        hadron_lattice::Mode::Bypass,
        &[],
        Some("plan.md".to_string()),
    );
    let preserved = post_events
        .iter()
        .find(|e| {
            e.from == Actor::Gluon
                && matches!(&e.kind, Kind::Message { body } if body.contains("Mission context preserved"))
        })
        .expect("expected preserved-plan Gluon notice");
    assert_eq!(preserved.severity, Some(hadron_lattice::Severity::Info));
}

#[test]
fn perform_clear_field_with_events_stamps_inferred_name_without_overwriting_explicit() {
    let tmp = tempfile::tempdir().unwrap();
    let hadron_dir = tmp.path().join(".hadron");
    std::fs::create_dir_all(&hadron_dir).unwrap();

    // 1. Unnamed substantive session gets an inferred Gluon SessionName stamped before archive.
    let field_unnamed = hadron_dir.join("field_unnamed.jsonl");
    io::append_event(
        &field_unnamed,
        &Event::new(
            Actor::Human,
            None,
            Kind::Message {
                body: "@orchestrator Fix session naming across chamber archives".to_string(),
            },
        ),
    )
    .unwrap();
    let session_unnamed = hadron_dir.join("sessions").join("20261206_070000");
    perform_clear_field_with_events(&field_unnamed, &session_unnamed, "20261206_070000", &[])
        .unwrap();
    let archived = io::read_events(&session_unnamed.join("field.jsonl")).unwrap();
    let stamped: Vec<&Event> = archived
        .iter()
        .filter(|e| matches!(e.kind, Kind::SessionName { .. }))
        .collect();
    assert_eq!(stamped.len(), 1);
    assert_eq!(stamped[0].from, Actor::Gluon);
    assert_eq!(stamped[0].to, None);
    assert_eq!(
        hadron_lattice::explicit_session_name(&archived).as_deref(),
        Some("Fix session naming across chamber archives")
    );

    // 2. Explicitly named session keeps its existing SessionName with no extra event appended.
    let field_named = hadron_dir.join("field_named.jsonl");
    io::append_event(
        &field_named,
        &Event::new(
            Actor::Human,
            None,
            Kind::Message {
                body: "@orchestrator Fix session naming across chamber archives".to_string(),
            },
        ),
    )
    .unwrap();
    io::append_event(
        &field_named,
        &Event::new(
            Actor::Human,
            None,
            Kind::SessionName {
                name: "Manual Custom Title".to_string(),
            },
        ),
    )
    .unwrap();
    let session_named = hadron_dir.join("sessions").join("20261206_080000");
    perform_clear_field_with_events(&field_named, &session_named, "20261206_080000", &[])
        .unwrap();
    let archived_named = io::read_events(&session_named.join("field.jsonl")).unwrap();
    let named_events: Vec<&Event> = archived_named
        .iter()
        .filter(|e| matches!(e.kind, Kind::SessionName { .. }))
        .collect();
    assert_eq!(named_events.len(), 1);
    assert_eq!(
        hadron_lattice::explicit_session_name(&archived_named).as_deref(),
        Some("Manual Custom Title")
    );
}

#[test]
fn read_nucleus_note_for_command_rejects_traversal_and_reads_valid_note() {
    let tmp = tempfile::tempdir().unwrap();
    let nucleus_dir = tmp.path().join(".hadron").join("nucleus");
    std::fs::create_dir_all(nucleus_dir.join("notes")).unwrap();
    std::fs::write(nucleus_dir.join("secret.md"), "TOP SECRET").unwrap();
    std::fs::write(nucleus_dir.join("notes").join("valid-note.md"), "Valid lesson body")
        .unwrap();

    for bad in ["../secret", "a/b", ".hidden", "", "foo..bar"] {
        let msg = read_nucleus_note_for_command(tmp.path(), bad);
        assert!(
            msg.contains("could not be read"),
            "expected rejection message for {bad:?}, got: {msg}"
        );
        assert!(
            !msg.contains("TOP SECRET"),
            "traversal slug {bad:?} leaked file outside notes/: {msg}"
        );
    }

    let ok = read_nucleus_note_for_command(tmp.path(), "valid-note");
    assert_eq!(ok, "Valid lesson body");
}

#[test]
fn radar_helpers_reject_unsafe_git_refs_and_traversal_quark_ids() {
    let tmp = tempfile::tempdir().unwrap();
    for bad_ref in ["", "--output=/tmp/pwn", "main:HEAD", "bad ref", "a..b", "-flag", "/abs"] {
        let err = collect_drift_diff_for_radar(tmp.path(), bad_ref).unwrap_err();
        assert!(
            err.contains("unsafe base git ref"),
            "expected unsafe base git ref rejection for {bad_ref:?}, got: {err}"
        );
    }

    for bad_quark in ["", "../escape", "a/b", ".hidden", "foo..bar"] {
        let err = resolve_radar_check_path(tmp.path(), bad_quark).unwrap_err();
        assert!(
            err.contains("invalid quark id"),
            "expected invalid quark id rejection for {bad_quark:?}, got: {err}"
        );
    }

    let fallback = resolve_radar_check_path(tmp.path(), "acp-agy").unwrap();
    assert_eq!(fallback, tmp.path());
}

#[test]
fn prefs_save_coordinator_skips_stale_generations_and_coalesces_concurrent_writes() {
    let tmp = tempfile::tempdir().unwrap();
    let prefs_path = tmp.path().join("chamber.json");
    let coord = PrefsSaveCoordinator::new();

    // Out-of-order execution: newer generation finishes first; older generation must skip.
    let mut stale = ChamberPrefs::default();
    stale.roster_width = 200.0;
    let mut newer = ChamberPrefs::default();
    newer.roster_width = 340.0;

    let gen1 = coord.next_generation();
    let gen2 = coord.next_generation();
    assert!(coord
        .save_if_latest(gen2, || config::save_to(&prefs_path, &newer))
        .unwrap());

    let mut stale_invoked = false;
    let stale_wrote = coord
        .save_if_latest(gen1, || {
            stale_invoked = true;
            config::save_to(&prefs_path, &stale)
        })
        .unwrap();
    assert!(!stale_wrote);
    assert!(!stale_invoked, "superseded generation must be skipped before touching disk");
    assert_eq!(config::load_from(&prefs_path).roster_width, 340.0);

    // Concurrent serialization & coalescing: gen3 holds write_lock while gen4 and gen5 arrive.
    let coord = std::sync::Arc::new(PrefsSaveCoordinator::new());
    let (entered_tx, entered_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();

    let mut p3 = ChamberPrefs::default();
    p3.roster_width = 210.0;
    let mut p4 = ChamberPrefs::default();
    p4.roster_width = 220.0;
    let mut p5 = ChamberPrefs::default();
    p5.roster_width = 390.0;

    let gen3 = coord.next_generation();
    let c3 = std::sync::Arc::clone(&coord);
    let path3 = prefs_path.clone();
    let t3 = std::thread::spawn(move || {
        c3.save_if_latest(gen3, || {
            entered_tx.send(()).unwrap();
            release_rx.recv().unwrap();
            config::save_to(&path3, &p3)
        })
        .unwrap()
    });

    entered_rx.recv().unwrap();

    let gen4 = coord.next_generation();
    let gen5 = coord.next_generation();
    let c4 = std::sync::Arc::clone(&coord);
    let path4 = prefs_path.clone();
    let t4 = std::thread::spawn(move || {
        c4.save_if_latest(gen4, || config::save_to(&path4, &p4))
            .unwrap()
    });
    let c5 = std::sync::Arc::clone(&coord);
    let path5 = prefs_path.clone();
    let t5 = std::thread::spawn(move || {
        c5.save_if_latest(gen5, || config::save_to(&path5, &p5))
            .unwrap()
    });

    release_tx.send(()).unwrap();
    assert!(t3.join().unwrap(), "gen3 was latest when it acquired the write lock");
    assert!(!t4.join().unwrap(), "gen4 was superseded by gen5 and must coalesce");
    assert!(t5.join().unwrap(), "gen5 must serialize after gen3 and persist last");
    assert_eq!(config::load_from(&prefs_path).roster_width, 390.0);
}

#[test]
fn team_save_coordinator_isolates_lanes_coalesces_and_propagates_errors() {
    let tmp = tempfile::tempdir().unwrap();
    let repo_path = tmp.path().join("repo-team.json");
    let global_path = tmp.path().join("global-team.json");
    let coord = std::sync::Arc::new(TeamSaveCoordinator::new());

    let mut repo_stale = hadron_lattice::Team::default();
    repo_stale.quarks.push(hadron_lattice::Seat::cli(
        QuarkId::new("stale-worker"),
        "claude",
        "claude-sonnet-4-6",
        hadron_lattice::Flavor::Worker,
    ));
    let mut repo_newer = hadron_lattice::Team::default();
    repo_newer.quarks.push(hadron_lattice::Seat::cli(
        QuarkId::new("newer-worker"),
        "claude",
        "claude-opus-4-6",
        hadron_lattice::Flavor::Worker,
    ));
    let mut global_team = hadron_lattice::Team::default();
    global_team.quarks.push(hadron_lattice::Seat::cli(
        QuarkId::new("global-worker"),
        "agy",
        "gemini-4-carbon",
        hadron_lattice::Flavor::Worker,
    ));

    // Advancing repo lane must not skip or block global lane, and stale repo gen must skip.
    let r_gen1 = coord.next_generation(TeamSaveLane::Repo);
    let r_gen2 = coord.next_generation(TeamSaveLane::Repo);
    let g_gen1 = coord.next_generation(TeamSaveLane::Global);

    assert!(coord
        .save_if_latest(TeamSaveLane::Repo, r_gen2, || {
            hadron_lattice::save_team(&repo_path, &repo_newer)
        })
        .unwrap());
    let mut r_stale_invoked = false;
    assert!(!coord
        .save_if_latest(TeamSaveLane::Repo, r_gen1, || {
            r_stale_invoked = true;
            hadron_lattice::save_team(&repo_path, &repo_stale)
        })
        .unwrap());
    assert!(!r_stale_invoked, "superseded repo write must be skipped");
    assert!(coord
        .save_if_latest(TeamSaveLane::Global, g_gen1, || {
            hadron_lattice::save_team(&global_path, &global_team)
        })
        .unwrap());

    assert_eq!(
        hadron_lattice::load_team(&repo_path).quarks[0].id.as_str(),
        "newer-worker"
    );
    assert_eq!(
        hadron_lattice::load_team(&global_path).quarks[0].id.as_str(),
        "global-worker"
    );

    // Concurrent coalescing while repo lane write lock is held (global lane stays unblocked).
    let (entered_tx, entered_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    let r_gen3 = coord.next_generation(TeamSaveLane::Repo);
    let c3 = std::sync::Arc::clone(&coord);
    let p3 = repo_path.clone();
    let t3_team = repo_stale.clone();
    let t3 = std::thread::spawn(move || {
        c3.save_if_latest(TeamSaveLane::Repo, r_gen3, || {
            entered_tx.send(()).unwrap();
            release_rx.recv().unwrap();
            hadron_lattice::save_team(&p3, &t3_team)
        })
        .unwrap()
    });
    entered_rx.recv().unwrap();

    let r_gen4 = coord.next_generation(TeamSaveLane::Repo);
    let r_gen5 = coord.next_generation(TeamSaveLane::Repo);
    let c4 = std::sync::Arc::clone(&coord);
    let p4 = repo_path.clone();
    let t4_team = repo_stale;
    let t4 = std::thread::spawn(move || {
        c4.save_if_latest(TeamSaveLane::Repo, r_gen4, || {
            hadron_lattice::save_team(&p4, &t4_team)
        })
        .unwrap()
    });
    let c5 = std::sync::Arc::clone(&coord);
    let p5 = repo_path.clone();
    let t5_team = repo_newer.clone();
    let t5 = std::thread::spawn(move || {
        c5.save_if_latest(TeamSaveLane::Repo, r_gen5, || {
            hadron_lattice::save_team(&p5, &t5_team)
        })
        .unwrap()
    });
    // Independent global lane writes immediately even while repo lane holds write_lock.
    let g_gen2 = coord.next_generation(TeamSaveLane::Global);
    assert!(coord
        .save_if_latest(TeamSaveLane::Global, g_gen2, || {
            hadron_lattice::save_team(&global_path, &global_team)
        })
        .unwrap());

    release_tx.send(()).unwrap();
    assert!(t3.join().unwrap());
    assert!(!t4.join().unwrap(), "r_gen4 superseded by r_gen5");
    assert!(t5.join().unwrap());
    assert_eq!(
        hadron_lattice::load_team(&repo_path).quarks[0].id.as_str(),
        "newer-worker"
    );

    // Error propagation: failing write returns Err and does not consume later retries.
    let err_gen = coord.next_generation(TeamSaveLane::Repo);
    let err = coord
        .save_if_latest(TeamSaveLane::Repo, err_gen, || {
            Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "disk full",
            ))
        })
        .unwrap_err();
    assert_eq!(err.kind(), std::io::ErrorKind::PermissionDenied);

    let retry_gen = coord.next_generation(TeamSaveLane::Repo);
    assert!(coord
        .save_if_latest(TeamSaveLane::Repo, retry_gen, || {
            hadron_lattice::save_team(&repo_path, &repo_newer)
        })
        .unwrap());
}

#[test]
fn schedule_add_command_refuses_to_overwrite_corrupt_schedules_json() {
    let tmp = tempfile::tempdir().unwrap();
    let sched_dir = tmp.path().join(".hadron").join("schedules");
    std::fs::create_dir_all(&sched_dir).unwrap();
    let corrupt = "{not valid json";
    let sched_file = sched_dir.join("schedules.json");
    std::fs::write(&sched_file, corrupt).unwrap();

    let msg = execute_schedule_command(
        tmp.path(),
        "add daily \"0 9 * * *\" \"Run daily audit\"",
    );
    assert!(
        msg.contains("Failed to load schedules.json"),
        "unexpected message: {msg}"
    );
    assert_eq!(std::fs::read_to_string(&sched_file).unwrap(), corrupt);
    assert!(
        !sched_dir.join("tasks").join("daily").join("TASK.md").exists(),
        "corrupt schedules.json must abort before writing TASK.md"
    );
}

#[test]
fn format_repl_result_renders_each_variant_concisely() {
    assert_eq!(format_repl_result(crate::model::ReplResult::Empty), None);
    assert_eq!(
        format_repl_result(crate::model::ReplResult::NucleusQuery(vec![])),
        Some("No matching nucleus notes found.".to_string())
    );
    assert_eq!(
        format_repl_result(crate::model::ReplResult::NucleusQuery(vec![
            "a.md".into(),
            "b.md".into(),
        ])),
        Some("Matching notes (2):\na.md\nb.md".to_string())
    );
    assert_eq!(
        format_repl_result(crate::model::ReplResult::ToolCall {
            tool: "grep".into(),
            output: "OK".into(),
        }),
        Some("[grep]: OK".to_string())
    );
}

#[test]
fn upsert_custom_theme_in_cache_disambiguates_and_updates_without_disk_io() {
    let mut cache = Vec::new();
    let mut t1 = config::ThemeDefinition::preset_obsidian();
    t1.id = "custom-1".to_string();
    t1.name = theme::next_available_theme_name("Custom Obsidian Neutral", &cache);
    assert_eq!(t1.name, "Custom Obsidian Neutral");
    assert!(upsert_custom_theme_in_cache(&mut cache, t1.clone()));
    assert!(!upsert_custom_theme_in_cache(&mut cache, t1.clone()));

    let mut t2 = config::ThemeDefinition::preset_obsidian();
    t2.id = "custom-2".to_string();
    t2.name = theme::next_available_theme_name("Custom Obsidian Neutral", &cache);
    assert_eq!(t2.name, "Custom Obsidian Neutral 2");
    assert!(upsert_custom_theme_in_cache(&mut cache, t2));
    assert_eq!(cache.len(), 2);

    let mut renamed = t1;
    renamed.name = "Alpha Theme".to_string();
    assert!(upsert_custom_theme_in_cache(&mut cache, renamed));
    assert_eq!(cache[0].name, "Alpha Theme");
    assert_eq!(cache[1].name, "Custom Obsidian Neutral 2");
}

#[test]
fn normalize_open_file_path_strips_anchors_and_line_suffixes_preserving_windows_drives() {
    assert_eq!(
        normalize_open_file_path("  `crates/hadron-chamber/src/lib.rs:42:10` "),
        "crates/hadron-chamber/src/lib.rs"
    );
    assert_eq!(
        normalize_open_file_path("docs/README.md#L12-L20"),
        "docs/README.md"
    );
    assert_eq!(
        normalize_open_file_path(r"C:\dev\hadron\Cargo.toml:15"),
        r"C:\dev\hadron\Cargo.toml"
    );
    assert_eq!(
        normalize_open_file_path(r"C:\dev\hadron\Cargo.toml"),
        r"C:\dev\hadron\Cargo.toml"
    );
}

#[test]
fn should_apply_file_tree_open_rejects_stale_seq_or_project_switch() {
    let repo_a = std::path::Path::new("/tmp/repo-a");
    let repo_b = std::path::Path::new("/tmp/repo-b");
    assert!(should_apply_file_tree_open(3, 3, repo_a, repo_a));
    assert!(
        !should_apply_file_tree_open(4, 3, repo_a, repo_a),
        "newer click/close/delete must drop stale in-flight read"
    );
    assert!(
        !should_apply_file_tree_open(3, 3, repo_b, repo_a),
        "project switch must drop read from previous repo"
    );
}

#[test]
fn should_apply_file_tree_rename_rejects_mid_rename_open_or_project_switch() {
    let repo_a = std::path::Path::new("/tmp/repo-a");
    let repo_b = std::path::Path::new("/tmp/repo-b");
    assert!(should_apply_file_tree_rename(5, 5, repo_a, repo_a));
    assert!(
        !should_apply_file_tree_rename(6, 5, repo_a, repo_a),
        "in-flight open started during rename must prevent rename from remapping/bumping open_seq"
    );
    assert!(
        !should_apply_file_tree_rename(5, 5, repo_b, repo_a),
        "project switch must drop rename open-file remap from previous repo"
    );
}

#[test]
fn should_apply_github_refresh_rejects_stale_seq_or_project_switch() {
    let repo_a = std::path::Path::new("/tmp/repo-a");
    let repo_b = std::path::Path::new("/tmp/repo-b");
    assert!(should_apply_github_refresh(2, 2, repo_a, repo_a));
    assert!(
        !should_apply_github_refresh(3, 2, repo_a, repo_a),
        "newer github refresh must drop stale response"
    );
    assert!(
        !should_apply_github_refresh(2, 2, repo_b, repo_a),
        "project switch must drop github response from previous repo"
    );
}

#[test]
fn apply_github_refresh_results_preserves_cached_data_on_transient_errors() {
    let cached_issue = crate::vcs::GitHubIssueInfo {
        number: 10,
        title: "Cached issue".into(),
        author: "alice".into(),
        state: "OPEN".into(),
        url: "https://example.invalid/issues/10".into(),
        created_at: "2026-12-10".into(),
    };
    let cached_pr = crate::vcs::GitHubPrInfo {
        number: 20,
        title: "Cached PR".into(),
        author: "bob".into(),
        state: "OPEN".into(),
        url: "https://example.invalid/pull/20".into(),
        head_branch: "feat/x".into(),
    };
    let cached_run = crate::vcs::GitHubWorkflowRunInfo {
        id: 30,
        title: "CI".into(),
        workflow_name: "Test".into(),
        head_branch: "main".into(),
        status: "completed".into(),
        conclusion: Some("success".into()),
        event: "push".into(),
        url: "https://example.invalid/actions/runs/30".into(),
        created_at: "2026-12-10".into(),
    };
    let cached_alert = crate::vcs::GitHubSecurityAlertInfo {
        source: "Dependabot".into(),
        number: 40,
        severity: "high".into(),
        rule_id: "RUSTSEC-0001".into(),
        summary: "Cached alert".into(),
        location: Some("Cargo.lock".into()),
        state: "open".into(),
        url: "https://example.invalid/security/40".into(),
        created_at: "2026-12-10".into(),
    };

    let mut issues = Some(vec![cached_issue.clone()]);
    let mut prs = Some(vec![cached_pr.clone()]);
    let mut actions = Some(vec![cached_run.clone()]);
    let mut alerts = Some(vec![cached_alert.clone()]);
    let mut status = Some("Refreshing remote & GitHub...".to_string());

    apply_github_refresh_results(
        &mut issues,
        &mut prs,
        &mut actions,
        &mut alerts,
        &mut status,
        Err("gh timeout".into()),
        Err("rate limit".into()),
        Err("503".into()),
        Err("gateway error".into()),
    );

    assert_eq!(issues.as_ref().map(Vec::len), Some(1));
    assert_eq!(prs.as_ref().map(Vec::len), Some(1));
    assert_eq!(actions.as_ref().map(Vec::len), Some(1));
    assert_eq!(alerts.as_ref().map(Vec::len), Some(1));
    let msg = status.as_deref().expect("error status recorded");
    assert!(msg.contains("Issues: gh timeout"), "{msg}");
    assert!(msg.contains("PRs: rate limit"), "{msg}");
    assert!(msg.contains("Actions: 503"), "{msg}");
    assert!(msg.contains("Security alerts: gateway error"), "{msg}");

    // Partial success updates successful slices while preserving failing slices.
    let new_pr = crate::vcs::GitHubPrInfo {
        number: 21,
        title: "Fresh PR".into(),
        author: "carol".into(),
        state: "OPEN".into(),
        url: "https://example.invalid/pull/21".into(),
        head_branch: "feat/y".into(),
    };
    apply_github_refresh_results(
        &mut issues,
        &mut prs,
        &mut actions,
        &mut alerts,
        &mut status,
        Ok(vec![]),
        Ok(vec![new_pr]),
        Err("actions still down".into()),
        Ok(vec![]),
    );
    assert_eq!(issues.as_ref().map(Vec::len), Some(0));
    assert_eq!(prs.as_ref().map(|v| v[0].number), Some(21));
    assert_eq!(actions.as_ref().map(Vec::len), Some(1));
    assert_eq!(alerts.as_ref().map(Vec::len), Some(0));
    assert_eq!(status.as_deref(), Some("Actions: actions still down"));

    // Full success clears error status.
    apply_github_refresh_results(
        &mut issues,
        &mut prs,
        &mut actions,
        &mut alerts,
        &mut status,
        Ok(vec![cached_issue]),
        Ok(vec![cached_pr]),
        Ok(vec![cached_run]),
        Ok(vec![cached_alert]),
    );
    assert_eq!(status, None);
}

#[test]
fn should_auto_refresh_github_handles_startup_cadence_and_guards() {
    let now = std::time::Instant::now();
    let github_remote = crate::vcs::RemoteTrackingInfo {
        remote_name: "origin".into(),
        remote_url: "https://github.com/org/repo.git".into(),
        repo_slug: Some("org/repo".into()),
        current_branch: "main".into(),
        tracking_branch: Some("origin/main".into()),
        ahead: 0,
        behind: 0,
        is_github: true,
    };
    let non_github_remote = crate::vcs::RemoteTrackingInfo {
        is_github: false,
        remote_url: "https://gitlab.example/org/repo.git".into(),
        repo_slug: None,
        ..github_remote.clone()
    };

    // Startup: triggers immediately once git_remote_info identifies a GitHub remote.
    assert!(should_auto_refresh_github(
        true,
        super::WorkspaceMode::Chamber,
        Some(&github_remote),
        None,
        None,
        300,
        now,
    ));

    // Selector mode, disabled monitor, missing remote, non-GitHub remote, and in-flight guard all block.
    assert!(!should_auto_refresh_github(
        false,
        super::WorkspaceMode::Chamber,
        Some(&github_remote),
        None,
        None,
        300,
        now,
    ));
    assert!(!should_auto_refresh_github(
        true,
        super::WorkspaceMode::Selector,
        Some(&github_remote),
        None,
        None,
        300,
        now,
    ));
    assert!(!should_auto_refresh_github(
        true,
        super::WorkspaceMode::Chamber,
        None,
        None,
        None,
        300,
        now,
    ));
    assert!(!should_auto_refresh_github(
        true,
        super::WorkspaceMode::Chamber,
        Some(&non_github_remote),
        None,
        None,
        300,
        now,
    ));
    assert!(!should_auto_refresh_github(
        true,
        super::WorkspaceMode::Chamber,
        Some(&github_remote),
        Some(1),
        None,
        300,
        now,
    ));

    // Backoff / periodic cadence: refuses to spin-loop immediately after attempt (including errors).
    let five_secs_ago = now - std::time::Duration::from_secs(5);
    assert!(!should_auto_refresh_github(
        true,
        super::WorkspaceMode::Chamber,
        Some(&github_remote),
        None,
        Some(five_secs_ago),
        1, // clamped to min 10s
        now,
    ));

    let ten_secs_ago = now - std::time::Duration::from_secs(10);
    assert!(should_auto_refresh_github(
        true,
        super::WorkspaceMode::Chamber,
        Some(&github_remote),
        None,
        Some(ten_secs_ago),
        1, // clamped to min 10s
        now,
    ));

    assert!(!should_auto_refresh_github(
        true,
        super::WorkspaceMode::Chamber,
        Some(&github_remote),
        None,
        Some(now - std::time::Duration::from_secs(299)),
        300,
        now,
    ));
    assert!(should_auto_refresh_github(
        true,
        super::WorkspaceMode::Chamber,
        Some(&github_remote),
        None,
        Some(now - std::time::Duration::from_secs(300)),
        300,
        now,
    ));
}

#[test]
fn clear_github_monitor_fields_resets_all_cached_state_on_workspace_switch() {
    let mut remote = Some(crate::vcs::RemoteTrackingInfo {
        remote_name: "origin".into(),
        remote_url: "https://github.com/org/repo.git".into(),
        repo_slug: Some("org/repo".into()),
        current_branch: "main".into(),
        tracking_branch: Some("origin/main".into()),
        ahead: 1,
        behind: 0,
        is_github: true,
    });
    let mut issues = Some(vec![]);
    let mut prs = Some(vec![]);
    let mut actions = Some(vec![]);
    let mut alerts = Some(vec![]);
    let mut status = Some("Refreshing".to_string());
    let mut in_flight_seq = Some(7);
    let mut last_refresh = Some(std::time::Instant::now());

    clear_github_monitor_fields(
        &mut remote,
        &mut issues,
        &mut prs,
        &mut actions,
        &mut alerts,
        &mut status,
        &mut in_flight_seq,
        &mut last_refresh,
    );

    assert!(remote.is_none());
    assert!(issues.is_none());
    assert!(prs.is_none());
    assert!(actions.is_none());
    assert!(alerts.is_none());
    assert!(status.is_none());
    assert!(in_flight_seq.is_none());
    assert!(last_refresh.is_none());
}

#[test]
fn should_apply_git_hooks_refresh_rejects_stale_seq_or_project_switch() {
    let repo_a = std::path::Path::new("/tmp/repo-a");
    let repo_b = std::path::Path::new("/tmp/repo-b");
    assert!(should_apply_git_hooks_refresh(4, 4, repo_a, repo_a));
    assert!(
        !should_apply_git_hooks_refresh(5, 4, repo_a, repo_a),
        "newer hook refresh or action must drop stale status snapshot"
    );
    assert!(
        !should_apply_git_hooks_refresh(4, 4, repo_b, repo_a),
        "project switch must drop hook status from previous repo"
    );
}

#[test]
fn parse_hook_status_report_json_parses_all_states_and_errors() {
    let json = r#"{
        "ok": true,
        "repo_root": "/tmp/repo",
        "hooks_dir": "/tmp/repo/.git/hooks",
        "hooks": [
            {
                "hook": "pre-commit",
                "path": "/tmp/repo/.git/hooks/pre-commit",
                "installed": true,
                "strict": true,
                "executable": true,
                "has_user_hook": true,
                "state": "installed"
            },
            {
                "hook": "pre-push",
                "path": "/tmp/repo/.git/hooks/pre-push",
                "installed": true,
                "strict": false,
                "executable": false,
                "has_user_hook": false,
                "state": "installed_not_executable"
            }
        ]
    }"#;
    let report = parse_hook_status_report_json(json).expect("valid status JSON");
    assert!(report.ok);
    assert_eq!(report.hooks.len(), 2);
    assert_eq!(report.hooks[0].hook, hadron_gluon::hooks::GitHookKind::PreCommit);
    assert_eq!(
        report.hooks[0].state,
        hadron_gluon::hooks::HookInstallState::Installed
    );
    assert!(report.hooks[0].strict);
    assert!(report.hooks[0].has_user_hook);
    assert_eq!(report.hooks[1].hook, hadron_gluon::hooks::GitHookKind::PrePush);
    assert_eq!(
        report.hooks[1].state,
        hadron_gluon::hooks::HookInstallState::InstalledNotExecutable
    );

    for (raw_state, expected) in [
        ("unmanaged_hook_present", hadron_gluon::hooks::HookInstallState::UnmanagedHookPresent),
        ("malformed", hadron_gluon::hooks::HookInstallState::Malformed),
        ("not_installed", hadron_gluon::hooks::HookInstallState::NotInstalled),
    ] {
        let single = format!(
            r#"{{"ok":true,"repo_root":"/r","hooks_dir":"/r/.git/hooks","hooks":[{{"hook":"pre-commit","path":"/r/.git/hooks/pre-commit","installed":false,"strict":false,"executable":false,"has_user_hook":false,"state":"{raw_state}"}}]}}"#
        );
        let parsed = parse_hook_status_report_json(&single).expect("parse variant");
        assert_eq!(parsed.hooks[0].state, expected);
    }

    let err_json = r#"{"ok":false,"repo_root":"/tmp/nope","hooks_dir":"","hooks":[],"error":"not a git repository"}"#;
    let err = parse_hook_status_report_json(err_json).expect_err("ok=false must surface error");
    assert!(err.contains("not a git repository"), "{err}");
}

#[test]
fn run_git_hook_action_with_status_round_trips_install_strict_and_uninstall() {
    let tmp = tempfile::tempdir().unwrap();
    let init_out = hadron_lattice::wsl::git_command(tmp.path())
        .arg("init")
        .output()
        .expect("git init");
    assert!(init_out.status.success());

    let initial = load_git_hooks_status_report(tmp.path()).expect("initial status");
    assert_eq!(initial.hooks.len(), 2);
    assert_eq!(
        initial.hooks[0].state,
        hadron_gluon::hooks::HookInstallState::NotInstalled
    );

    let (install_res, after_install) = run_git_hook_action_with_status(
        tmp.path(),
        hadron_gluon::hooks::GitHookKind::PreCommit,
        GitHookUiAction::Install { strict: true },
    );
    assert!(install_res.is_ok(), "{install_res:?}");
    let report = after_install.expect("status after install");
    assert_eq!(
        report.hooks[0].state,
        hadron_gluon::hooks::HookInstallState::Installed
    );
    assert!(report.hooks[0].strict);

    let (uninstall_res, after_uninstall) = run_git_hook_action_with_status(
        tmp.path(),
        hadron_gluon::hooks::GitHookKind::PreCommit,
        GitHookUiAction::Uninstall,
    );
    assert!(uninstall_res.is_ok(), "{uninstall_res:?}");
    let report = after_uninstall.expect("status after uninstall");
    assert_eq!(
        report.hooks[0].state,
        hadron_gluon::hooks::HookInstallState::NotInstalled
    );
}

mod theme_polarity_tests {
    use super::*;
    use crate::config::ThemePreset;

    #[test]
    fn next_theme_polarity_preset_toggles_between_daylight_and_last_dark() {
        assert_eq!(
            next_theme_polarity_preset(true, ThemePreset::Tokyo),
            ThemePreset::Daylight
        );
        assert_eq!(
            next_theme_polarity_preset(false, ThemePreset::Tokyo),
            ThemePreset::Tokyo
        );
        assert_eq!(
            next_theme_polarity_preset(false, ThemePreset::Daylight),
            ThemePreset::Obsidian
        );
    }

    #[test]
    fn resolve_open_in_folder_target_handles_relative_and_wsl_paths() {
        let linux_repo = std::path::Path::new("/home/user/repo");
        assert_eq!(
            resolve_open_in_folder_target(linux_repo, "src/lib.rs"),
            PathBuf::from("/home/user/repo/src/lib.rs")
        );
        assert_eq!(
            resolve_open_in_folder_target(linux_repo, "/home/user/repo/.hadron/trees/a"),
            PathBuf::from("/home/user/repo/.hadron/trees/a")
        );

        let wsl_repo = std::path::Path::new(r"\\wsl.localhost\Ubuntu\home\user\repo");
        let resolved_wsl = resolve_open_in_folder_target(wsl_repo, "/home/user/repo/.hadron/trees/a");
        let expected = hadron_lattice::wsl::format_wsl_unc_path(
            "Ubuntu",
            std::path::Path::new("/home/user/repo/.hadron/trees/a"),
        );
        assert_eq!(resolved_wsl, expected);
    }

    #[test]
    fn find_in_view_resolves_inspector_rail_targets_and_fallbacks() {
        // Terminal always passes Ctrl+F through to the shell.
        assert_eq!(
            resolve_find_target(
                true,
                false,
                true,
                ChatTab::Chat,
                RightRailTab::Terminal,
                GitSubtab::Branches,
                MissionSubtab::Artifacts,
                VisualizerMode::NucleusGraph,
                false,
            ),
            FindTarget::TerminalPassthrough
        );

        // When focus is outside Inspector (or Inspector is collapsed), preserve Chat/Log behavior.
        assert_eq!(
            resolve_find_target(
                false,
                false,
                false,
                ChatTab::Chat,
                RightRailTab::FileTree,
                GitSubtab::Branches,
                MissionSubtab::Artifacts,
                VisualizerMode::CratesAndModules,
                false,
            ),
            FindTarget::Chat
        );
        assert_eq!(
            resolve_find_target(
                false,
                true,
                true,
                ChatTab::Log,
                RightRailTab::FileTree,
                GitSubtab::Branches,
                MissionSubtab::Artifacts,
                VisualizerMode::CratesAndModules,
                false,
            ),
            FindTarget::Log
        );

        // File Tree focuses its filter when browsing, falls back when file preview is open.
        assert_eq!(
            resolve_find_target(
                false,
                false,
                true,
                ChatTab::Chat,
                RightRailTab::FileTree,
                GitSubtab::Branches,
                MissionSubtab::Plan,
                VisualizerMode::Swarm3D,
                false,
            ),
            FindTarget::InspectorFileTree
        );
        assert_eq!(
            resolve_find_target(
                false,
                false,
                true,
                ChatTab::Chat,
                RightRailTab::FileTree,
                GitSubtab::Branches,
                MissionSubtab::Plan,
                VisualizerMode::Swarm3D,
                true,
            ),
            FindTarget::Chat
        );

        // Git subtabs with search inputs route to their respective filter inputs; others fall back.
        for (subtab, expected) in [
            (GitSubtab::Branches, FindTarget::InspectorGitBranches),
            (GitSubtab::Changes, FindTarget::InspectorGitChanges),
            (GitSubtab::Graph, FindTarget::InspectorGitGraph),
            (GitSubtab::Diff3Way, FindTarget::InspectorGitDiff3Way),
            (GitSubtab::Worktrees, FindTarget::Log),
            (GitSubtab::Remote, FindTarget::Log),
        ] {
            assert_eq!(
                resolve_find_target(
                    false,
                    false,
                    true,
                    ChatTab::Log,
                    RightRailTab::Git,
                    subtab,
                    MissionSubtab::Plan,
                    VisualizerMode::Swarm3D,
                    false,
                ),
                expected,
                "Git subtab {subtab:?}"
            );
        }

        // Mission -> Artifacts routes to artifact filter; other Mission subtabs fall back.
        assert_eq!(
            resolve_find_target(
                false,
                false,
                true,
                ChatTab::Chat,
                RightRailTab::Mission,
                GitSubtab::Branches,
                MissionSubtab::Artifacts,
                VisualizerMode::Swarm3D,
                false,
            ),
            FindTarget::InspectorArtifacts
        );
        assert_eq!(
            resolve_find_target(
                false,
                false,
                true,
                ChatTab::Chat,
                RightRailTab::Mission,
                GitSubtab::Branches,
                MissionSubtab::Plan,
                VisualizerMode::Swarm3D,
                false,
            ),
            FindTarget::Chat
        );

        // Visualizer searchable modes route to their search inputs; Swarm3D falls back.
        for (mode, expected) in [
            (VisualizerMode::CratesAndModules, FindTarget::InspectorVisualizerDependencies),
            (VisualizerMode::Features, FindTarget::InspectorVisualizerFeatures),
            (VisualizerMode::NucleusGraph, FindTarget::InspectorVisualizerNucleus),
            (VisualizerMode::Swarm3D, FindTarget::Chat),
        ] {
            assert_eq!(
                resolve_find_target(
                    false,
                    false,
                    true,
                    ChatTab::Chat,
                    RightRailTab::Visualizer,
                    GitSubtab::Branches,
                    MissionSubtab::Plan,
                    mode,
                    false,
                ),
                expected,
                "Visualizer mode {mode:?}"
            );
        }
    }
}

#[test]
fn cli_version_probes_state_transitions_and_seat_resolution() {
    use crate::app::settings::{
        begin_cli_update, begin_cli_version_probe, effective_cli_spec_for_id,
        effective_cli_spec_for_seat, finish_cli_update, finish_cli_version_probe,
        should_auto_probe_cli_version, CliVersionProbeState,
    };
    use hadron_gluon::adapter::cli_version::{
        CliUpdateResult, CliVersionReport, CliVersionStatus, SemVer,
    };
    use hadron_lattice::{AcpCommand, Flavor, QuarkId, Seat, Transport};
    use std::collections::HashMap;

    let mut probes: HashMap<String, CliVersionProbeState> = HashMap::new();
    assert!(should_auto_probe_cli_version(&probes, "cli-agy", "agy"));

    // Probing prevents duplicate concurrent probes or updates.
    assert!(begin_cli_version_probe(&mut probes, "cli-agy"));
    assert_eq!(probes.get("cli-agy"), Some(&CliVersionProbeState::Probing));
    assert!(!begin_cli_version_probe(&mut probes, "cli-agy"));
    assert!(!begin_cli_update(&mut probes, "cli-agy"));
    assert!(!should_auto_probe_cli_version(&probes, "cli-agy", "agy"));

    let report_v1 = CliVersionReport {
        program: "agy".to_string(),
        installed: Some(SemVer {
            major: 1,
            minor: 0,
            patch: 0,
            prerelease: None,
        }),
        installed_raw: Some("1.0.0".to_string()),
        latest: None,
        latest_raw: None,
        status: CliVersionStatus::InstalledOnly,
        update_command_display: Some("agy update".to_string()),
        note: None,
        error: None,
    };
    finish_cli_version_probe(&mut probes, "cli-agy", report_v1.clone());
    assert_eq!(
        probes.get("cli-agy"),
        Some(&CliVersionProbeState::Ready(report_v1))
    );
    // Same executable already Ready skips auto-probe; different executable re-probes.
    assert!(!should_auto_probe_cli_version(&probes, "cli-agy", "agy"));
    assert!(should_auto_probe_cli_version(&probes, "cli-agy", "claude"));

    // Explicit update transitions Ready -> Updating -> Error on failure, then Ready on success.
    assert!(begin_cli_update(&mut probes, "cli-agy"));
    assert_eq!(probes.get("cli-agy"), Some(&CliVersionProbeState::Updating));
    assert!(!begin_cli_version_probe(&mut probes, "cli-agy"));
    assert!(!begin_cli_update(&mut probes, "cli-agy"));

    let failed_update = CliUpdateResult {
        ok: false,
        summary: "network timeout".to_string(),
        report_after: CliVersionReport {
            program: "agy".to_string(),
            installed: None,
            installed_raw: None,
            latest: None,
            latest_raw: None,
            status: CliVersionStatus::NotFound,
            update_command_display: Some("agy update".to_string()),
            note: None,
            error: Some("failed".to_string()),
        },
    };
    finish_cli_update(&mut probes, "cli-agy", &failed_update);
    assert_eq!(
        probes.get("cli-agy"),
        Some(&CliVersionProbeState::Error("network timeout".to_string()))
    );
    assert!(should_auto_probe_cli_version(&probes, "cli-agy", "agy"));

    assert!(begin_cli_update(&mut probes, "cli-agy"));
    let ok_report = CliVersionReport {
        program: "agy".to_string(),
        installed: Some(SemVer {
            major: 1,
            minor: 1,
            patch: 0,
            prerelease: None,
        }),
        installed_raw: Some("1.1.0".to_string()),
        latest: None,
        latest_raw: None,
        status: CliVersionStatus::InstalledOnly,
        update_command_display: Some("agy update".to_string()),
        note: None,
        error: None,
    };
    let ok_update = CliUpdateResult {
        ok: true,
        summary: "Update command 'agy update' completed".to_string(),
        report_after: ok_report.clone(),
    };
    finish_cli_update(&mut probes, "cli-agy", &ok_update);
    assert_eq!(
        probes.get("cli-agy"),
        Some(&CliVersionProbeState::Ready(ok_report))
    );

    // Seat CliSpec resolution: preset CLI, custom command CLI, non-CLI ACP.
    let cli_agy = Seat::cli(QuarkId::new("cli-agy"), "agy", "gemini", Flavor::Worker);
    assert_eq!(
        effective_cli_spec_for_seat(&cli_agy).map(|s| s.program),
        Some("agy".to_string())
    );

    let mut custom_cli =
        Seat::cli(QuarkId::new("cli-codex"), "codex", "gpt-5", Flavor::Worker);
    custom_cli.command = Some(AcpCommand {
        program: "codex".to_string(),
        args: vec![],
    });
    assert_eq!(
        effective_cli_spec_for_seat(&custom_cli)
            .and_then(|s| s.effective_update_command_display()),
        Some("npm install -g @openai/codex@latest".to_string())
    );

    let mut acp_seat = cli_agy.clone();
    acp_seat.transport = Transport::Acp;
    assert!(effective_cli_spec_for_seat(&acp_seat).is_none());

    // Catalogue fallback: un-adopted global CLI seats must also resolve for Settings and /cli.
    let mut repo_team = hadron_lattice::Team::default();
    repo_team.quarks.push(cli_agy.clone());
    let mut global_team = hadron_lattice::Team::default();
    global_team.quarks.push(custom_cli.clone());
    assert_eq!(
        effective_cli_spec_for_id(&repo_team, &global_team, "cli-agy").map(|s| s.program),
        Some("agy".to_string())
    );
    assert_eq!(
        effective_cli_spec_for_id(&repo_team, &global_team, "cli-codex").map(|s| s.program),
        Some("codex".to_string())
    );
    assert!(effective_cli_spec_for_id(&repo_team, &global_team, "unknown-seat").is_none());
}

#[test]
fn probe_cli_targets_concurrent_preserves_target_order_and_updates_probe_map() {
    use crate::app::actions::commands::probe_cli_targets_concurrent;
    use crate::app::settings::{
        begin_cli_version_probe, finish_cli_version_probe, CliVersionProbeState,
    };
    use hadron_gluon::adapter::cli_version::CliVersionStatus;
    use hadron_lattice::CliSpec;
    use std::collections::HashMap;

    let mut targets = Vec::new();
    #[cfg(unix)]
    {
        let mut echo_a = CliSpec::generic("echo".into(), vec![]);
        echo_a.version_args = Some(vec!["1.2.3".into()]);
        targets.push(("cli-a".to_string(), "Alpha".to_string(), echo_a));
    }
    targets.push((
        "cli-missing".to_string(),
        "Missing".to_string(),
        CliSpec::generic("hadron-nonexistent-cli-binary-xyz".into(), vec![]),
    ));
    #[cfg(unix)]
    {
        let mut echo_b = CliSpec::generic("echo".into(), vec![]);
        echo_b.version_args = Some(vec!["4.5.6".into()]);
        targets.push(("cli-b".to_string(), "Beta".to_string(), echo_b));
    }

    let mut probes: HashMap<String, CliVersionProbeState> = HashMap::new();
    for (id, _, _) in &targets {
        assert!(begin_cli_version_probe(&mut probes, id));
    }

    let results = probe_cli_targets_concurrent(targets, std::path::Path::new("."));
    for (id, _, report) in &results {
        finish_cli_version_probe(&mut probes, id, report.clone());
    }

    #[cfg(unix)]
    {
        assert_eq!(results.len(), 3);
        assert_eq!(results[0].0, "cli-a");
        assert_eq!(results[0].2.status, CliVersionStatus::InstalledOnly);
        assert_eq!(results[1].0, "cli-missing");
        assert_eq!(results[1].2.status, CliVersionStatus::NotFound);
        assert_eq!(results[2].0, "cli-b");
        assert_eq!(results[2].2.status, CliVersionStatus::InstalledOnly);
    }
    #[cfg(not(unix))]
    {
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].0, "cli-missing");
        assert_eq!(results[0].2.status, CliVersionStatus::NotFound);
    }

    assert!(matches!(
        probes.get("cli-missing"),
        Some(CliVersionProbeState::Ready(r)) if r.status == CliVersionStatus::NotFound
    ));
}
