//! Dispatch-side predicates: superseded-branch gating and orchestrator deferral.

use super::*;

/// Whether a quark worktree's superseded branch (`old_assignment`) should be run through
/// `merge_gate` before cutting the next assignment's branch.
///
/// Returns `true` ONLY when `old_assignment` belongs to the active session (after the
/// most recent `/clear` command in `events`), was NOT superseded by a `Kind::Reboot` of
/// `target`, and did NOT terminate in `QuarkState::Error` (which only holds a failed turn's
/// WIP error checkpoint, not a completed assignment). Stale pre-`/clear` or errored branches
/// are archived (`archive/quark-...`) and detached at `base` instead of gating the new turn.
pub fn should_gate_superseded_branch(
    events: &[Event],
    target: &QuarkId,
    old_assignment: Option<ulid::Ulid>,
) -> bool {
    let Some(old_id) = old_assignment else {
        return false;
    };
    let active_slice = match events.iter().rposition(|e| {
        matches!(&e.kind, Kind::Command { cmd, .. } if cmd.trim() == "/clear")
    }) {
        Some(clear_idx) => &events[clear_idx + 1..],
        None => events,
    };

    let Some(last_relevant_idx) = active_slice
        .iter()
        .rposition(|e| e.id == old_id || e.answers == Some(old_id))
    else {
        return false;
    };

    // If `target` was rebooted after `old_id`, the session was explicitly reset.
    if active_slice[last_relevant_idx + 1..]
        .iter()
        .any(|e| matches!(e.kind, Kind::Reboot) && e.to.as_ref() == Some(target))
    {
        return false;
    }

    // If the last status recorded for `target` on `old_id` was `Error`, its commit is an
    // automatic error WIP checkpoint (`run.rs`), not a completed turn ready to land.
    let last_status = active_slice.iter().rev().find_map(|e| {
        if e.from == Actor::Quark(target.clone())
            && (e.answers == Some(old_id) || e.id == old_id)
        {
            if let Kind::Status { state } = &e.kind {
                return Some(*state);
            }
        }
        None
    });
    !matches!(last_status, Some(QuarkState::Error))
}

/// True when `@orchestrator` is pending on a non-conversational human `@team` broadcast
/// AND at least one enabled non-orchestrator worker is either already executing
/// (in flight: turn or merge-gate phase) OR also pending on this tick.
///
/// Deferring `@orchestrator` until the worker broadcast wave settles avoids wasting an
/// initial orchestrator turn that immediately gets interrupted when workers report back.
/// Casual greetings (`@team goodnight`), direct `@orchestrator` tasks, and broadcasts with
/// zero enabled workers wake `@orchestrator` immediately.
pub(in crate::engine) fn should_defer_orchestrator_on_broadcast<'a>(
    is_orchestrator: bool,
    orchestrator: &QuarkId,
    events: &[Event],
    driver: Option<&Driver>,
    active: impl IntoIterator<Item = &'a (QuarkId, Lane)>,
    pending_enabled_workers: &[QuarkId],
) -> bool {
    if !is_orchestrator {
        return false;
    }
    let Some(d) = driver else {
        return false;
    };
    let Some(driving_ev) = events.iter().find(|e| e.id == d.assignment) else {
        return false;
    };
    if driving_ev.from != Actor::Human {
        return false;
    }
    let driving_body = match &driving_ev.kind {
        Kind::Message { body } => body.as_str(),
        _ => d.task.as_str(),
    };
    if !crate::router::is_broadcast_turn(driving_body)
        || hadron_lattice::is_conversational_human_turn(driving_body)
    {
        return false;
    }
    let has_pending_worker = pending_enabled_workers.iter().any(|w| w != orchestrator);
    has_pending_worker || has_active_sibling_workers(active, orchestrator)
}

/// True when `event` is a worker `Kind::Message` that is asking a question or escalating
/// for a decision (with no landed/committed files) rather than reporting completed work.
///
/// Shared between `defer_interrupt` and [`should_defer_orchestrator_fan_in`] so worker
/// escalations are never starved behind slow sibling workers (Rule 3).
pub(in crate::engine) fn is_worker_escalation_or_question(event: &Event, orchestrator: &QuarkId) -> bool {
    let Actor::Quark(sender) = &event.from else {
        return false;
    };
    if sender == orchestrator {
        return false;
    }
    let Kind::Message { body } = &event.kind else {
        return false;
    };
    if let Some(receipt) = event.receipt.as_ref() {
        let has_work_or_passed = receipt.has_changes() || receipt.gate.is_passed();
        if has_work_or_passed {
            return false;
        }
    }
    let clean = crate::router::strip_markdown_code(body);
    let trimmed = clean.trim();
    if trimmed.is_empty() {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.contains("**done**:") {
        return false;
    }
    if clean.contains('?') {
        return true;
    }
    const ESCALATION_PHRASES: &[&str] = &[
        "please decide",
        "please assist",
        "need a decision",
        "needs a decision",
        "waiting on a decision",
        "waiting for a decision",
        "need guidance",
        "needs guidance",
        "need clarification",
        "blocked on",
        "i am blocked",
        "i'm blocked",
        "cannot proceed",
        "can't proceed",
        "cannot run",
        "escalat",
        "which option",
        "- [1]",
    ];
    ESCALATION_PHRASES.iter().any(|p| lower.contains(p))
}

/// True when at least one non-orchestrator worker is currently executing a turn or
/// running its post-turn merge gate.
pub(in crate::engine) fn has_active_sibling_workers<'a>(
    active: impl IntoIterator<Item = &'a (QuarkId, Lane)>,
    orchestrator: &QuarkId,
) -> bool {
    // A slot in its merge-gate phase is still in `active` (see `InFlight`).
    active.into_iter().any(|(id, _)| id != orchestrator)
}

/// True when the orchestrator should defer waking on an intermediate worker completion
/// because sibling workers are still in flight (turn or merge-gate phase).
/// Human prompts, Gluon system messages, and worker questions/escalations NEVER defer.
pub(in crate::engine) fn should_defer_orchestrator_fan_in<'a>(
    is_orchestrator: bool,
    orchestrator: &QuarkId,
    events: &[Event],
    driver: Option<&Driver>,
    active: impl IntoIterator<Item = &'a (QuarkId, Lane)>,
) -> bool {
    if !is_orchestrator || !has_active_sibling_workers(active, orchestrator) {
        return false;
    }
    let Some(d) = driver else {
        return false;
    };
    let has_unanswered_escalation = events.iter().enumerate().any(|(idx, e)| {
        e.to.as_ref() == Some(orchestrator)
            && is_worker_escalation_or_question(e, orchestrator)
            && !crate::router::is_request_answered(&events[idx + 1..], e, orchestrator)
    });
    if has_unanswered_escalation {
        return false;
    }
    let has_unanswered_gluon_error = events.iter().enumerate().any(|(idx, e)| {
        e.from == Actor::Gluon
            && e.severity == Some(hadron_lattice::Severity::Error)
            && e.to.as_ref() == Some(orchestrator)
            && !crate::router::is_request_answered(&events[idx + 1..], e, orchestrator)
    });
    if has_unanswered_gluon_error {
        return false;
    }
    events.iter().any(|e| {
        e.id == d.assignment
            && matches!(&e.from, Actor::Quark(sender) if sender != orchestrator)
            && !is_worker_escalation_or_question(e, orchestrator)
    })
}

/// Explicit per-turn human override flag allowing a single direct human prompt to run
/// even when the session USD cost budget cap has been reached.
pub(in crate::engine) const HUMAN_BUDGET_OVERRIDE_FLAG: &str = "--override-budget";

const BUDGET_WARNING_PREFIX: &str = "Session cost budget warning:";
const BUDGET_CAP_PREFIX: &str = "Session cost budget reached:";

/// Slice `events` to the active budget-notification window: strictly after both the most
/// recent `/clear` command and any subsequent mutating `/budget` command or Chamber
/// `/budget` mutation confirmation (excluding read-only `/budget` / `/budget status`).
pub(in crate::engine) fn budget_notice_window(events: &[Event]) -> &[Event] {
    let active = hadron_lattice::active_session_events(events);
    match active.iter().rposition(|e| {
        if let Kind::Command { cmd, .. } = &e.kind {
            let trimmed = cmd.trim();
            if let Some(rest) = trimmed.strip_prefix("/budget") {
                let arg = rest.trim();
                return !arg.is_empty() && !arg.eq_ignore_ascii_case("status");
            }
        }
        if e.from == Actor::Gluon {
            if let Kind::Message { body } = &e.kind {
                return body.starts_with("Session cost budget cap set to ")
                    || body.starts_with("Session cost budget warning threshold set to ")
                    || body.starts_with("Session cost budget cap cleared");
            }
        }
        false
    }) {
        Some(idx) => &active[idx + 1..],
        None => active,
    }
}

/// Format the non-waking `Severity::Warning` notice emitted once when session USD spend
/// crosses `warning_pct` of `limit_usd`.
pub(in crate::engine) fn format_budget_warning_notice(
    spent_usd: f64,
    limit_usd: f64,
    warning_pct: u8,
    used_pct: f64,
) -> String {
    format!(
        "{BUDGET_WARNING_PREFIX} ${spent_usd:.2} / ${limit_usd:.2} ({used_pct:.0}% spent, {warning_pct}% alert threshold). Adjust with `/budget <usd>`, `/budget warn <pct>`, or `/budget clear`."
    )
}

/// Format the non-waking `Severity::Error` notice emitted once when session USD spend
/// reaches or exceeds `limit_usd` and pauses new non-human-override dispatches.
pub(in crate::engine) fn format_budget_cap_notice(
    spent_usd: f64,
    limit_usd: f64,
    used_pct: f64,
) -> String {
    format!(
        "{BUDGET_CAP_PREFIX} ${spent_usd:.2} / ${limit_usd:.2} ({used_pct:.0}%). New quark dispatches are paused — run `/budget <new_usd>` to raise the cap, `/budget clear` to disable it, or include `{HUMAN_BUDGET_OVERRIDE_FLAG}` in a direct human message to force one turn."
    )
}

/// True if a warning notice for `(limit_usd, warning_pct)` has already been emitted in
/// the current session/budget window.
pub(in crate::engine) fn budget_warning_already_emitted(
    events: &[Event],
    limit_usd: f64,
    warning_pct: u8,
) -> bool {
    let cap_marker = format!("/ ${limit_usd:.2} (");
    let warn_marker = format!("{warning_pct}% alert threshold)");
    budget_notice_window(events).iter().any(|e| {
        e.from == Actor::Gluon
            && e.severity == Some(hadron_lattice::Severity::Warning)
            && matches!(
                &e.kind,
                Kind::Message { body }
                    if body.starts_with(BUDGET_WARNING_PREFIX)
                        && body.contains(&cap_marker)
                        && body.contains(&warn_marker)
            )
    })
}

/// True if a budget-cap pause notice for `limit_usd` has already been emitted in the
/// current session/budget window.
pub(in crate::engine) fn budget_cap_already_emitted(events: &[Event], limit_usd: f64) -> bool {
    let cap_marker = format!("/ ${limit_usd:.2} (");
    budget_notice_window(events).iter().any(|e| {
        e.from == Actor::Gluon
            && e.severity == Some(hadron_lattice::Severity::Error)
            && matches!(
                &e.kind,
                Kind::Message { body }
                    if body.starts_with(BUDGET_CAP_PREFIX) && body.contains(&cap_marker)
            )
    })
}

/// True when `driver` is backed by a direct `Actor::Human` message that explicitly
/// includes [`HUMAN_BUDGET_OVERRIDE_FLAG`] (`--override-budget`) outside markdown code.
pub(in crate::engine) fn is_human_budget_override(
    events: &[Event],
    driver: Option<&Driver>,
) -> bool {
    let Some(d) = driver else {
        return false;
    };
    let Some(ev) = events.iter().find(|e| e.id == d.assignment) else {
        return false;
    };
    if ev.from != Actor::Human {
        return false;
    }
    let body = match &ev.kind {
        Kind::Message { body } => body.as_str(),
        _ => d.task.as_str(),
    };
    let clean = crate::router::strip_markdown_code(body);
    clean
        .split_whitespace()
        .any(|tok| tok.eq_ignore_ascii_case(HUMAN_BUDGET_OVERRIDE_FLAG))
}

#[cfg(test)]
mod budget_tests {
    use super::*;
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    };

    struct CountingCostQuark {
        id: QuarkId,
        flavor: Flavor,
        calls: Arc<AtomicUsize>,
        reply: String,
        usage: hadron_lattice::Usage,
    }

    #[async_trait::async_trait]
    impl crate::quark::Quark for CountingCostQuark {
        fn id(&self) -> QuarkId {
            self.id.clone()
        }
        fn flavor(&self) -> Flavor {
            self.flavor.clone()
        }
        fn energy(&self) -> hadron_lattice::EnergyState {
            hadron_lattice::EnergyState::Available
        }
        async fn excite(
            &mut self,
            _p: hadron_lattice::Projection,
        ) -> anyhow::Result<TurnOutcome> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            Ok(TurnOutcome {
                message: Some(self.reply.clone()),
                usage: self.usage.clone(),
                ..Default::default()
            })
        }
    }

    fn sonnet_usage_usd(usd: f64) -> hadron_lattice::Usage {
        // Sonnet input is $3.00 / 1M tokens -> 1M tokens = $3.00.
        let input_tokens = ((usd / 3.0) * 1_000_000.0).round() as u32;
        hadron_lattice::Usage {
            model: Some("claude-sonnet-4-5".into()),
            spend: hadron_lattice::TokenSpend {
                input: Some(input_tokens),
                ..Default::default()
            },
            ..Default::default()
        }
    }

    #[test]
    fn human_budget_override_only_honors_human_flag_outside_code() {
        let mut ev = Event::new(
            Actor::Human,
            Some(QuarkId::new("a")),
            Kind::Message {
                body: "@a --override-budget finish final step".into(),
            },
        );
        let d = Driver {
            assignment: ev.id,
            task: "@a --override-budget finish final step".into(),
            invariants: vec![],
        };
        assert!(is_human_budget_override(std::slice::from_ref(&ev), Some(&d)));

        // Code-wrapped flag is ignored.
        ev.kind = Kind::Message {
            body: "@a do not run `--override-budget` here".into(),
        };
        assert!(!is_human_budget_override(std::slice::from_ref(&ev), Some(&d)));

        // Quark-authored flag is ignored.
        ev.from = Actor::Quark(QuarkId::new("orch"));
        ev.kind = Kind::Message {
            body: "@a --override-budget keep going".into(),
        };
        assert!(!is_human_budget_override(std::slice::from_ref(&ev), Some(&d)));
    }

    #[tokio::test]
    async fn engine_emits_single_warning_pauses_at_cap_and_resumes_when_raised_or_overridden() {
        let dir = tempfile::tempdir().unwrap();
        let field = dir.path().join("field.jsonl");
        let calls_a = Arc::new(AtomicUsize::new(0));
        let calls_b = Arc::new(AtomicUsize::new(0));

        // Turn 1 (`@a`) costs $4.20 (>= 80% of $5.00 cap) and delegates to `@b`.
        // Turn 2 (`@b`) costs $1.20 (total $5.40 >= $5.00 cap) and delegates back to `@a`.
        // Turn 3 (`@a`) must be PAUSED with a single non-waking Severity::Error cap notice.
        let qa: Box<dyn crate::quark::Quark> = Box::new(CountingCostQuark {
            id: QuarkId::new("a"),
            flavor: Flavor::Orchestrator,
            calls: calls_a.clone(),
            reply: "@b step 2".into(),
            usage: sonnet_usage_usd(4.20),
        });
        let qb: Box<dyn crate::quark::Quark> = Box::new(CountingCostQuark {
            id: QuarkId::new("b"),
            flavor: Flavor::Worker,
            calls: calls_b.clone(),
            reply: "@a step 3".into(),
            usage: sonnet_usage_usd(1.20),
        });

        let mut engine = Engine::new(field.clone(), vec![qa, qb], 12)
            .with_session_cost_budget(Some(5.00), Some(80));

        crate::field::append_event(
            &field,
            &Event::new(
                Actor::Human,
                Some(QuarkId::new("a")),
                Kind::Message {
                    body: "@a start".into(),
                },
            ),
        )
        .unwrap();

        engine.run_until_quiesce().await.unwrap();
        assert_eq!(calls_a.load(Ordering::SeqCst), 1, "a ran once before cap");
        assert_eq!(calls_b.load(Ordering::SeqCst), 1, "b ran once pushing spend over cap");

        // Re-running quiesce while still over cap must stay paused and NOT duplicate notices.
        engine.run_until_quiesce().await.unwrap();
        assert_eq!(calls_a.load(Ordering::SeqCst), 1);

        let events = crate::field::read_events(&field).unwrap();
        let warnings: Vec<&Event> = events
            .iter()
            .filter(|e| {
                e.from == Actor::Gluon
                    && e.severity == Some(hadron_lattice::Severity::Warning)
                    && matches!(&e.kind, Kind::Message { body } if body.starts_with(BUDGET_WARNING_PREFIX))
            })
            .collect();
        let cap_errors: Vec<&Event> = events
            .iter()
            .filter(|e| {
                e.from == Actor::Gluon
                    && e.severity == Some(hadron_lattice::Severity::Error)
                    && matches!(&e.kind, Kind::Message { body } if body.starts_with(BUDGET_CAP_PREFIX))
            })
            .collect();
        assert_eq!(warnings.len(), 1, "expected exactly 1 warning notice");
        assert_eq!(cap_errors.len(), 1, "expected exactly 1 cap error notice");
        assert_eq!(warnings[0].to, None, "warning must be non-waking");
        assert_eq!(cap_errors[0].to, None, "cap error must be non-waking");
        if let Kind::Message { body } = &cap_errors[0].kind {
            assert!(body.contains("/budget <new_usd>"));
            assert!(body.contains("/budget clear"));
        }

        // Raising the cap via live-reload seam unblocks the paused turn cleanly.
        engine.set_session_cost_budget(Some(10.00), Some(80));
        engine.run_until_quiesce().await.unwrap();
        assert_eq!(
            calls_a.load(Ordering::SeqCst),
            2,
            "raising the cap must resume paused dispatches"
        );
    }

    #[tokio::test]
    async fn human_override_flag_allows_single_turn_above_budget_cap() {
        let dir = tempfile::tempdir().unwrap();
        let field = dir.path().join("field.jsonl");
        let calls_a = Arc::new(AtomicUsize::new(0));
        let qa: Box<dyn crate::quark::Quark> = Box::new(CountingCostQuark {
            id: QuarkId::new("a"),
            flavor: Flavor::Orchestrator,
            calls: calls_a.clone(),
            reply: "done".into(),
            usage: sonnet_usage_usd(0.50),
        });
        let mut engine = Engine::new(field.clone(), vec![qa], 12)
            .with_session_cost_budget(Some(2.00), Some(80));

        // Seed prior spend of $2.50 (already exceeded).
        crate::field::append_event(
            &field,
            &Event::new(
                Actor::Quark(QuarkId::new("a")),
                None,
                Kind::Message { body: "earlier".into() },
            )
            .with_usage(sonnet_usage_usd(2.50)),
        )
        .unwrap();
        // Direct human message with explicit `--override-budget` must execute.
        crate::field::append_event(
            &field,
            &Event::new(
                Actor::Human,
                Some(QuarkId::new("a")),
                Kind::Message {
                    body: "@a --override-budget ship hotfix".into(),
                },
            ),
        )
        .unwrap();

        engine.run_until_quiesce().await.unwrap();
        assert_eq!(calls_a.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn budget_notice_window_resets_after_chamber_budget_mutation_notice() {
        let mut warn = Event::new(
            Actor::Gluon,
            None,
            Kind::Message {
                body: format_budget_warning_notice(4.20, 5.00, 80, 84.0),
            },
        );
        warn.severity = Some(hadron_lattice::Severity::Warning);
        let events_before = vec![warn.clone()];
        assert!(budget_warning_already_emitted(&events_before, 5.00, 80));

        // Chamber `/budget 10` / `/budget 5` posts an Actor::Gluon confirmation message
        // (not a Kind::Command event); reverting to $5.00 must re-allow the alert.
        let mut events_after = vec![
            warn,
            Event::new(
                Actor::Gluon,
                None,
                Kind::Message {
                    body: "Session cost budget cap set to `$5.00`.\nActive session spend: `$4.20`."
                        .into(),
                },
            ),
        ];
        assert!(!budget_warning_already_emitted(&events_after, 5.00, 80));

        // Read-only status notices must NOT reset the dedup window.
        let mut warn2 = Event::new(
            Actor::Gluon,
            None,
            Kind::Message {
                body: format_budget_warning_notice(4.20, 5.00, 80, 84.0),
            },
        );
        warn2.severity = Some(hadron_lattice::Severity::Warning);
        events_after.push(warn2);
        events_after.push(Event::new(
            Actor::Gluon,
            None,
            Kind::Message {
                body: "Session cost budget: `$4.20` / `$5.00` (`84%`, warn at `80%`).".into(),
            },
        ));
        assert!(budget_warning_already_emitted(&events_after, 5.00, 80));
    }
}
