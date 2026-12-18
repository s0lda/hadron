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
