use std::collections::{HashMap, HashSet};

use hadron_lattice::term::{self, Source};
use hadron_lattice::{
    Actor, Event, Flavor, Kind, Mode, QuarkId, QuarkState,
    TurnOutcome,
};
use tokio::task::JoinSet;

use crate::field::read_events;

use super::*;

mod dispatch;
mod in_flight;
mod join;

pub use dispatch::should_gate_superseded_branch;
pub(in crate::engine) use dispatch::{
    budget_cap_already_emitted, budget_warning_already_emitted, format_budget_cap_notice,
    format_budget_warning_notice, has_active_sibling_workers, is_human_budget_override,
    is_worker_escalation_or_question, should_defer_orchestrator_fan_in,
    should_defer_orchestrator_on_broadcast,
};
pub(in crate::engine) use in_flight::InFlight;
use join::*;

/// Resolve once `quark` has gone quiet for `deadline`, and never before — the
/// watchdog's clock, and the whole reason [`TURN_DEADLINE`] is not a wall-clock cap.
///
/// A "sign of life" is a fresh entry in `<field-dir>/live/<quark>.json`, the file the
/// adapter already overwrites on every thought chunk and tool call
/// (`hadron_lattice::live`) — this reuses the swarm's existing liveness signal rather
/// than inventing a second one, so anything the chamber's Live card can see, the
/// watchdog can see.
///
/// **The start of the turn counts as a sign of life.** A transport that publishes
/// nothing at all — a CLI seat whose `CliSpec.stream` is `None`, the only shape
/// `build_seat_watched` leaves unwatched — therefore expires at exactly `deadline`, bit-identical to the
/// flat timeout this replaced. The change can only ever *extend* a turn, never shorten
/// one, which is what makes it safe to land on the dispatch path.
///
/// Returns how long the silence lasted, so the error can say it.
/// Grace window after a single `"error"` / `"error message"` step before the silence
/// watchdog reaps the turn. `agy` CLI retries transient upstream stream `EOF` errors
/// with a ~64s–85s backoff before `attempt 2` fires and another ~20s–80s to stream the
/// next `PLANNER_RESPONSE` step, so 180s accommodates backoff + recovery generation while
/// 3 consecutive error steps still abort immediately in `cli.rs`.
const ERROR_GRACE_DEADLINE: std::time::Duration = std::time::Duration::from_secs(180);

async fn until_silent(
    live_dir: &std::path::Path,
    quark: &QuarkId,
    deadline: std::time::Duration,
) -> std::time::Duration {
    until_silent_with_error_grace(live_dir, quark, deadline, ERROR_GRACE_DEADLINE).await
}

async fn until_silent_with_error_grace(
    live_dir: &std::path::Path,
    quark: &QuarkId,
    deadline: std::time::Duration,
    error_grace: std::time::Duration,
) -> std::time::Duration {
    // Poll well inside `live::STALE_AFTER_SECS`, or a write could go stale between
    // two ticks and never be seen. Derived from the deadline so a test with a tiny
    // one exercises this same path rather than a code branch of its own.
    let mut effective_deadline = deadline;
    let mut last_sign = std::time::Instant::now();
    let mut newest_seen: Option<chrono::DateTime<chrono::Utc>> = None;
    // Track when the quark FIRST entered an error state separately from `last_sign`.
    // Repeated error-state updates MUST NOT reset `last_sign` or `error_started`
    // (otherwise a loop emitting error updates every <180s defeats the error grace
    // window until the 4h wall-clock ceiling). Only healthy non-error activity or
    // `live::clear` (between retry attempts) clears `error_started`.
    let mut error_started: Option<std::time::Instant> = None;
    loop {
        let tick = (effective_deadline / 4)
            .min(std::time::Duration::from_secs(5))
            .max(std::time::Duration::from_millis(10));
        tokio::time::sleep(tick).await;
        if let Some(activity) = hadron_lattice::live::read(live_dir, quark, chrono::Utc::now()) {
            if activity.is_error_state() {
                error_started.get_or_insert_with(std::time::Instant::now);
                effective_deadline = deadline.min(error_grace);
            } else if newest_seen.is_none_or(|seen| activity.at > seen) {
                error_started = None;
                effective_deadline = deadline;
                newest_seen = Some(activity.at);
                last_sign = std::time::Instant::now();
            }
        } else if let Some(age) = hadron_lattice::live::last_heartbeat_age(live_dir, quark) {
            if error_started.is_none() && age < last_sign.elapsed() {
                last_sign = std::time::Instant::now()
                    .checked_sub(age)
                    .unwrap_or_else(std::time::Instant::now);
            }
        } else if error_started.is_some() {
            // The live file was removed (`clear_live` between retry attempts): restore the
            // normal turn deadline so the fresh retry attempt is not clamped to error_grace.
            error_started = None;
            effective_deadline = deadline;
        }
        let silent_for = last_sign.elapsed();
        if silent_for >= deadline {
            return silent_for;
        }
        if let Some(err_since) = error_started {
            if err_since.elapsed() >= error_grace {
                return silent_for;
            }
        }
    }
}

/// Upper bound on the pre-turn cross-worktree conflict radar so a slow/wedged
/// `git` subprocess in a sibling worktree can never stall dispatch.
const CROSS_WORKTREE_CONFLICT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(15);

/// Differentiates async merge-gate tasks running in `run_until_quiesce`'s
/// `gates: JoinSet`. Both normal turn completions and superseded-branch gates
/// MUST run inside `gates` so the dispatch loop never awaits `gate_semaphore`
/// inline (which deadlocks on a 1-permit semaphore whenever a finished sibling
/// `PreGateOutcome::Ready { permit }` is waiting unread in `gates`).
enum GateTaskKind {
    TurnCompletion {
        assignment: Option<ulid::Ulid>,
        outcome: TurnOutcome,
        edit_info: Option<(Vec<String>, String)>,
    },
    Superseded {
        pending_driver: Driver,
    },
}

struct GateTaskResult {
    target: QuarkId,
    lane: Lane,
    tree: TurnTree,
    heartbeat: super::merge::GateHeartbeat,
    pre_res: anyhow::Result<super::merge::PreGateOutcome>,
    kind: GateTaskKind,
}

/// Run a quark excitation future guarded by both a silence/liveness watchdog (`stall_deadline`)
/// and a maximum wall-clock safety ceiling (`max_wall_clock`).
///
/// Any stdout line (CLI) or `session/update` notification (ACP) refreshes `<live_dir>/<quark>.json`,
/// resetting the silence timer so multi-hour turns that actively emit progress are never killed
/// until `max_wall_clock`, while genuinely stalled/silent turns are reaped after `stall_deadline`.
pub async fn excite_with_liveness_watchdog<F>(
    excite_fut: F,
    live_dir: &std::path::Path,
    quark: &QuarkId,
    stall_deadline: std::time::Duration,
    max_wall_clock: std::time::Duration,
) -> anyhow::Result<TurnOutcome>
where
    F: std::future::Future<Output = anyhow::Result<TurnOutcome>>,
{
    tokio::select! {
        biased;
        outcome = excite_fut => outcome,
        silent_for = until_silent(live_dir, quark, stall_deadline) => Err(
            anyhow::anyhow!(
                "turn hit the silence deadline with no terminal status: {} \
                 produced no sign of life for {}s (process gone, or hung with \
                 no outcome); the engine is ending the turn on its behalf. A \
                 turn that is still working publishes activity and is never \
                 reaped — if this fired on healthy work, that quark's \
                 transport publishes nothing (CLI seats do not).",
                quark.as_str(),
                if silent_for >= stall_deadline {
                    silent_for.as_secs().max(stall_deadline.as_secs())
                } else {
                    silent_for.as_secs()
                },
            )
        ),
        _ = tokio::time::sleep(max_wall_clock) => Err(
            anyhow::anyhow!(
                "turn exceeded maximum wall-clock ceiling ({}s) for {}; aborting turn.",
                max_wall_clock.as_secs(),
                quark.as_str(),
            )
        ),
    }
}

/// Maximum resident context tokens before automatic session rotation (`reset_session`),
/// regardless of `context_window_size`. On 2M-token models (`gemini-3.8-flash`, `gemini-4-argon`),
/// 70% of the window is 1.4M tokens — far above the ~150k per-request context where a 10-step
/// tool-calling turn exceeds 2,000,000 input tokens/minute (429 RESOURCE_EXHAUSTED).
pub const MAX_RESIDENT_CONTEXT_TOKENS: u32 = 150_000;

/// Returns `true` when post-turn context window occupancy reaches or exceeds 70% OR
/// [`MAX_RESIDENT_CONTEXT_TOKENS`], triggering an automatic session rotation (`reset_session`)
/// before the next turn so long-running sessions do not suffer context degradation or TPM rate limits.
pub fn should_rotate_session(usage: &hadron_lattice::Usage) -> bool {
    usage.context.as_ref().is_some_and(|c| {
        c.used_percentage >= 70.0 || c.used_tokens >= MAX_RESIDENT_CONTEXT_TOKENS
    })
}

impl super::Engine {
    fn auto_bench_on_hard_quota(&mut self, target: &QuarkId, err_str: &str) -> Option<String> {
        let kind = crate::adapter::cli::classify_hard_quota_error(err_str)?;
        let now = chrono::Utc::now();
        let quota_dir = hadron_lattice::quota::quota_dir(&self.field_path);
        match kind {
            crate::adapter::cli::HardQuotaKind::CreditsExhausted => {
                match hadron_lattice::quota::set_sticky_cooldown(
                    &quota_dir,
                    target,
                    "auto-benched: credits exhausted (sticky until /unbench)",
                ) {
                    Ok(()) => {
                        self.refresh_roster_energy();
                        Some(format!(
                            "Auto-benched `{id}` (sticky: AI credits/billing exhausted). Restore credits and run `/unbench {id}` to re-enable.",
                            id = target.as_str(),
                        ))
                    }
                    Err(persist_err) => {
                        term::warn(
                            Source::Gluon,
                            &format!(
                                "failed to persist sticky auto-bench cooldown for {}: {persist_err}",
                                target.as_str()
                            ),
                        );
                        None
                    }
                }
            }
            crate::adapter::cli::HardQuotaKind::RollingWindow => {
                let cooldown_secs =
                    hadron_lattice::quota::parse_quota_reset_duration_at(err_str, now)
                        .unwrap_or(hadron_lattice::quota::DEFAULT_HARD_QUOTA_COOLDOWN_SECS);
                let until = now + chrono::Duration::seconds(cooldown_secs as i64);
                match hadron_lattice::quota::set_cooldown(
                    &quota_dir,
                    target,
                    until,
                    "auto-benched: hard quota limit reached",
                ) {
                    Ok(()) => {
                        self.refresh_roster_energy();
                        let dur_label = format_cooldown_duration_label(cooldown_secs);
                        let eta = super::format_reset_eta(until, now);
                        Some(format!(
                            "Auto-benched `{id}` for {dur_label} (resets {eta}). Run `/unbench {id}` to clear early.",
                            id = target.as_str(),
                        ))
                    }
                    Err(persist_err) => {
                        term::warn(
                            Source::Gluon,
                            &format!(
                                "failed to persist auto-bench cooldown for {}: {persist_err}",
                                target.as_str()
                            ),
                        );
                        None
                    }
                }
            }
        }
    }

    fn format_error_message(&self, quark_id: &QuarkId, err: &anyhow::Error) -> String {
        let err_text = super::quote_paths(&format!("{err:#}"));
        let orchestrator = self.roster.iter().find(|c| c.flavor == Flavor::Orchestrator);
        if let Some(orch) = orchestrator {
            if &orch.id != quark_id {
                return format!(
                    "@{} Quark `{}` turn errored: {err_text}",
                    crate::router::ORCHESTRATOR_ALIAS,
                    quark_id.as_str()
                );
            }
        }
        format!("Quark `{}` turn errored: {err_text}", quark_id.as_str())
    }

    fn format_orchestrator_halt_message(
        &self,
        quark_id: &QuarkId,
        failure_class: crate::adapter::cli::TurnFailureClass,
        retry_stop: Option<&AutoRetryDecision>,
        err_str: &str,
        tree: Option<&TurnTree>,
        auto_bench_note: Option<&str>,
    ) -> String {
        let reason_label = match retry_stop {
            Some(AutoRetryDecision::Exhausted) => {
                format!("Exhausted ({failure_class})")
            }
            Some(AutoRetryDecision::RapidIdentical) => {
                format!("RapidIdentical ({failure_class})")
            }
            _ => failure_class.to_string(),
        };
        let mut body = format!(
            "ORCHESTRATOR HALTED — SWARM STOPPED\n\
             Orchestrator `{id}` hit an unrecoverable `{reason_label}` failure: {err_text}",
            id = quark_id.as_str(),
            err_text = super::quote_paths(err_str),
        );
        if let Some(t) = tree {
            match crate::worktree::commits_ahead(&t.wt, &t.base) {
                Ok(ahead) if ahead > 0 => {
                    let sha = crate::worktree::head(&t.wt.path)
                        .map(|s| s.chars().take(8).collect::<String>())
                        .unwrap_or_else(|| "unknown".to_string());
                    body.push_str(&format!(
                        "\n\nUnlanded commits: {ahead} commit(s) ahead of `{}` on branch `{}` (HEAD `{sha}`).",
                        t.base, t.wt.branch
                    ));
                }
                Ok(_) => {}
                Err(e) => {
                    let sha = crate::worktree::head(&t.wt.path)
                        .map(|s| s.chars().take(8).collect::<String>())
                        .unwrap_or_else(|| "unknown".to_string());
                    body.push_str(&format!(
                        "\n\nUnlanded commits: unknown (could not measure `{}` against `{}`: {e}; HEAD `{sha}`).",
                        t.wt.branch, t.base
                    ));
                }
            }
        }
        if let Some(note) = auto_bench_note {
            body.push_str("\n\n");
            body.push_str(note);
        }
        let id = quark_id.as_str();
        let recovery_hint = match failure_class {
            crate::adapter::cli::TurnFailureClass::HardQuota(_) => {
                format!("Recovery: run `/unbench {id}` once quota/credits are restored, or `/reboot {id}` to restart the orchestrator.")
            }
            _ => {
                format!("Recovery: run `/reboot {id}` to restart the orchestrator (or `/unbench {id}` if quota-benched).")
            }
        };
        body.push_str("\n\n");
        body.push_str(&recovery_hint);
        body
    }

    /// Dispatch every pending quark turn CONCURRENTLY until the field has no pending
    /// work **and** no turn is still in flight (quiesce), or the exchange budget is
    /// exhausted (backstop).
    ///
    /// Each pass re-reads the field, computes every pending target, and spawns a turn
    /// for each one that is not already running — so "@a do X and @b do Y" excites a
    /// and b at the same time instead of making b wait out a's whole turn. A quark
    /// only ever runs one turn at a time (`in_flight` + its own `Mutex`); a target
    /// that is already running is simply left for a later pass.
    ///
    /// Quiesce is the *conjunction*: an engine that has nothing pending but is still
    /// waiting on a running turn must not return, or the daemon would report the team
    /// idle while it is mid-thought.
    pub async fn run_until_quiesce(&mut self) -> anyhow::Result<()> {
        let mut exchanges = 0usize;
        // Every running (seat, lane) slot — keyed by lane, not bare `QuarkId`, so a seat
        // with a chat lane can have its `Work` and `Chat` slots in flight at once. One
        // table holds each slot's abort handle (so a force-restart can kill a wedged
        // turn *now*), its graceful-cancel stamp (ONE cancel per interruption, bounded
        // against `cancel_deadline`), its dispatch boundary for `message_arrived_since`,
        // and the assignment + task text it carries (so an abandoned turn's `Ground` is
        // stamped with its OWN assignment and its task can be resumed). See
        // `in_flight.rs`: these used to be six maps kept in lockstep by hand.
        let mut in_flight = InFlight::default();
        // A task abandoned mid-turn by a graceful interrupt — keyed by quark only
        // (not lane: the resumed dispatch may land on a different lane than the one
        // that was interrupted, and the point is "this quark still owes this work",
        // not "this lane does"). Populated at BOTH places a turn can end on an
        // interrupt: the ordinary path (the transport honours `session/cancel`, the
        // turn resolves normally with `outcome.cancelled == true`, handled in the
        // `join_next` arm below) and the CANCEL_DEADLINE fallback (the transport
        // never resolves the request at all, so the turn is aborted destructively).
        // Either way `finish_turn`/the fallback's own `ground` call terminates the
        // assignment unconditionally, so without this map the abandoned task is gone
        // the instant it grounds. Consumed (removed) only once a real dispatch
        // actually merges it into that quark's next `Driver::task` via
        // `prompt::frame_interrupted_resumption` — peeked, not removed, on every pass
        // a merge is attempted, so a target blocked this pass by an unrelated gate
        // (exclusivity, energy, disabled) does not lose the interrupted task before
        // it ever reaches a real dispatch.
        let mut interrupted_task: HashMap<QuarkId, String> = HashMap::new();
        // The assignment rides along with the turn so that `finish_turn` can stamp
        // `answers` on what the turn emits. Without it, "has this quark answered the
        // human?" degenerates into "has it said anything since?", which silently eats
        // any message the human sends while the quark is already working.
        let mut turns: JoinSet<(
            QuarkId,
            Lane,
            Option<TurnTree>,
            Option<ulid::Ulid>,
            anyhow::Result<TurnOutcome>,
        )> = JoinSet::new();
        let mut gates: JoinSet<GateTaskResult> = JoinSet::new();
        // Tracks workers already dispatched mid-turn from an in-flight orchestrator's
        // live draft stream so `finish_turn_with_gate` does not re-dispatch them when
        // the orchestrator's turn eventually completes.
        let mut mid_turn_dispatched: HashMap<QuarkId, HashSet<QuarkId>> = HashMap::new();
        // Tracks engine-level auto-retries per (quark, assignment) when a worktree-backed
        // or orchestrator turn hits a turn timeout, transient error, or stream error,
        // preserving branch commits and continuing work without stranding the run.
        let mut turn_auto_retries: HashMap<(QuarkId, Option<ulid::Ulid>), AutoRetryState> = HashMap::new();
        // Tracks bounded crash recoveries per (orchestrator, assignment) for unexpected
        // `TurnFailureClass::Unknown` crashes (`MAX_ORCHESTRATOR_RECOVERY_RETRIES = 1`).
        let mut orchestrator_crash_retries: HashMap<(QuarkId, Option<ulid::Ulid>), AutoRetryState> =
            HashMap::new();
        // Resumption context for an auto-retried or recovered turn, peeked during prompt
        // preparation and consumed only once the retry dispatch commits.
        let mut error_recovery_context: HashMap<QuarkId, ErrorRecoveryContext> = HashMap::new();
        // Tracks disabled/depleted seats already skipped silently for a `@team` broadcast
        // assignment so repeated poll ticks within the same run do not spam daemon logs.
        let mut skipped_broadcast_seats: HashSet<(QuarkId, ulid::Ulid)> = HashSet::new();
        // When an async superseded-branch gate parks without a handback or `Waiting`
        // (e.g., target checkout is dirty so `merge::land` blocked the merge), preserve
        // the pending follow-up driver so the next loop pass still dispatches it on the
        // existing unmerged branch (`old_assignment`) rather than swallowing the message.
        let mut superseded_continuations: HashMap<(QuarkId, Lane), (Driver, ulid::Ulid)> =
            HashMap::new();
        // The first turn error wins; siblings still run to completion (and still get
        // their terminal status) so a single failure can't strand the rest as
        // forever-Excited in the field.
        let mut first_err: Option<anyhow::Error> = None;
        let mut backstop = false;

        loop {
            let mut spawned_any = false;

            // Stop *starting* work once we're aborting or out of budget — but keep
            // looping, so already-running turns are drained rather than dropped.
            if first_err.is_none() && !backstop {
                self.refresh_roster_energy();
                let mut events = read_events(&self.field_path)?;

                // Evaluate live session USD cost budget (SSOT in hadron-lattice). When
                // spend crosses `cost_warning_pct`, emit a single non-waking warning
                // notice; when `max_session_cost_usd` is reached, pause new
                // non-human-override dispatches below.
                let budget_status = hadron_lattice::evaluate_session_cost_budget(
                    hadron_lattice::active_session_cost_usd(&events),
                    self.max_session_cost_usd,
                    self.cost_warning_pct,
                );
                if let hadron_lattice::SessionCostBudgetStatus::Warning {
                    spent_usd,
                    limit_usd,
                    warning_pct,
                    used_pct,
                } = budget_status
                {
                    if !budget_warning_already_emitted(&events, limit_usd, warning_pct) {
                        let body = format_budget_warning_notice(
                            spent_usd,
                            limit_usd,
                            warning_pct,
                            used_pct,
                        );
                        self.append(
                            Event::new(Actor::Gluon, None, Kind::Message { body })
                                .with_severity(hadron_lattice::Severity::Warning),
                        )
                        .await?;
                        events = read_events(&self.field_path)?;
                    }
                }

                // The human's force-restart, serviced on the same re-read the poll
                // tick loops back to — so a *solo* wedged quark (nothing else pending,
                // `join_next` blocked forever on its hung turn) is still rescued: the
                // FIELD_POLL arm fires, we loop, re-read, and abort it here.
                let rebooted = self
                    .service_reboots(&events, &mut in_flight)
                    .await?;
                // A force-restarted seat's slot (and all its cancel/dispatch
                // bookkeeping) left `in_flight` in `service_reboots`; drop the
                // per-quark state that lives outside it.
                for target in &rebooted {
                    mid_turn_dispatched.remove(target);
                    // A force-restart is a deliberate human reset of this quark; an
                    // interrupted task or recovery context queued up before it must
                    // not silently resurface on some unrelated later turn.
                    interrupted_task.remove(target);
                    error_recovery_context.remove(target);
                    turn_auto_retries.retain(|(id, _), _| id != target);
                    orchestrator_crash_retries.retain(|(id, _), _| id != target);
                    superseded_continuations.retain(|(id, _), _| id != target);
                }

                // Mid-turn live delegation: if an in-flight orchestrator streamed
                // line-leading `@<worker>` delegations in `activity.full` and has now
                // transitioned to tool execution (`Doing::Working`) without ending its
                // turn first, dispatch those workers immediately so they execute in
                // parallel rather than waiting out the orchestrator's tool steps.
                if let Some(orch_id) = self.orchestrator_id() {
                    if in_flight.has_quark(&orch_id) {
                        let live_dir = hadron_lattice::live::live_dir(&self.field_path);
                        if let Some(activity) =
                            hadron_lattice::live::read(&live_dir, &orch_id, chrono::Utc::now())
                        {
                            if activity.doing == hadron_lattice::live::Doing::Working {
                                if let Some(draft) = activity.full.as_deref() {
                                    let preons = self.loaded_preons();
                                    let mentioned = crate::router::parse_all_addressees(
                                        draft,
                                        &self.roster,
                                        Some(&orch_id),
                                        &preons,
                                    );
                                    let mut newly_delegated = false;
                                    for worker_id in mentioned {
                                        if worker_id == orch_id {
                                            continue;
                                        }
                                        let already = mid_turn_dispatched
                                            .entry(orch_id.clone())
                                            .or_default();
                                        if already.insert(worker_id.clone()) {
                                            self.append(Event::new(
                                                Actor::Quark(orch_id.clone()),
                                                Some(worker_id),
                                                Kind::Message {
                                                    body: draft.to_string(),
                                                },
                                            ))
                                            .await?;
                                            newly_delegated = true;
                                        }
                                    }
                                    if newly_delegated {
                                        continue;
                                    }
                                }
                            }
                        }
                    }
                }

                struct ReadyCandidate {
                    target: QuarkId,
                    lane: Lane,
                    quark: SharedQuark,
                    driver: Option<Driver>,
                    branch_assignment: Option<ulid::Ulid>,
                    resuming_interrupted: bool,
                    resuming_error_recovery: bool,
                }
                let mut ready_candidates: Vec<ReadyCandidate> = Vec::new();
                let pending = self.pending_targets(&events);
                let pending_enabled_workers: Vec<QuarkId> = pending
                    .iter()
                    .filter_map(|(id, _)| {
                        let is_eligible_worker = !self.is_orchestrator(id)
                            && self.is_enabled(id)
                            && !rebooted.contains(id)
                            && self.quarks.contains_key(id)
                            && self.roster.iter().any(|c| {
                                c.id == *id && c.energy != hadron_lattice::EnergyState::Depleted
                            });
                        is_eligible_worker.then(|| id.clone())
                    })
                    .collect();

                // Feed any parked superseded-branch continuations through the exact same
                // candidate loop as normal `pending_targets` so they obey every dispatch
                // guard (`max_concurrent_turns`, `budget_status`, `max_exchanges`/backstop,
                // `is_enabled`, `EnergyState::Depleted`, `deny_skills`/`min_mode`,
                // `ledger.is_depleted`, and orchestrator fan-in/broadcast deferral).
                let mut candidate_inputs: Vec<_> = pending
                    .into_iter()
                    .map(|(target, fallback_task)| (target, fallback_task, None))
                    .collect();
                for ((target, _lane), (cont_driver, _old_assignment)) in &superseded_continuations {
                    if !candidate_inputs.iter().any(|(t, _, _)| t == target) {
                        candidate_inputs.push((target.clone(), None, Some(cont_driver.clone())));
                    }
                }

                for (target, fallback_task, continuation_driver) in candidate_inputs {
                    // Resolved once, up front, so the in_flight check below and the
                    // worktree/branch logic further down (which used to call
                    // `driver_for` a second time) always agree on the same driver.
                    let mut driver = continuation_driver.or_else(|| {
                        self.driver_for(&events, &target, fallback_task.as_ref().map(|t| t.task.as_str()))
                    });
                    let resuming_interrupted = interrupted_task.contains_key(&target);
                    let resuming_error_recovery = error_recovery_context.contains_key(&target);
                    // A message arrived mid-turn ADDS work, it does not replace it
                    // (Task 3 of `.hadron/docs/plans/2026-08-02-fonts-tools-
                    // orchestrator.md`): if this quark still owes an interrupted task,
                    // fold it into whatever is driving this dispatch instead of
                    // letting the grounded assignment (and the message that
                    // interrupted it) read as the *only* task. Peeked, not removed —
                    // see `interrupted_task`'s own doc comment for why the actual
                    // consume happens only once a dispatch is committed to, below.
                    if let (Some(d), Some(old_task)) =
                        (driver.as_mut(), interrupted_task.get(&target))
                    {
                        d.task = crate::adapter::prompt::frame_interrupted_resumption(old_task, &d.task);
                    }
                    if let (Some(d), Some(ctx)) =
                        (driver.as_mut(), error_recovery_context.get(&target))
                    {
                        d.task = crate::adapter::prompt::frame_error_recovery_resumption(
                            &d.task,
                            &ctx.err_summary,
                            ctx.attempt,
                            ctx.max_attempts,
                            ctx.is_timeout,
                        );
                    }
                    let lane = self.lane_for(&events, &target, driver.as_ref());

                    // One turn per (quark, lane) at a time. A quark that becomes
                    // pending again while its lane is running is picked up on a later
                    // pass (its reply, or the event that re-addressed it, is still in
                    // the field).
                    //
                    // `rebooted` guards the just-force-restarted quarks: their `Ground`
                    // was appended after this `events` snapshot, so on THIS snapshot the
                    // answered message still reads as pending — dispatching now would
                    // re-excite the very turn we just aborted. Next read sees the Ground.
                    let key = (target.clone(), lane);
                    if in_flight.contains(&key) || rebooted.contains(&target) {
                        // A newly-pending message for a seat that is already working:
                        // interrupt it instead of leaving the message queued behind a
                        // turn that may run for a long time (Task 4 of
                        // `.hadron/docs/plans/2026-07-31-responsive-orchestrator.md`).
                        // Only reachable when `in_flight` itself holds `key` (and is not
                        // already in the post-turn merge gate `in_gate`) — a seat caught
                        // by the `rebooted` half of the condition was already cleared
                        // from `in_flight` by `service_reboots` on THIS pass, so there
                        // is nothing here left to cancel.
                        if in_flight.contains(&key) && !in_flight.is_in_gate(&key) {
                            if let Some(requested_at) = in_flight.cancel_requested_at(&key) {
                                // Already asked once — bound the wait. A transport
                                // that ignores `session/cancel` (or has none) must
                                // not wedge this seat for the message's sake; fall
                                // through to the same destructive abort-and-reset
                                // `service_reboots` already uses for a human force-
                                // restart, so the still-unanswered message gets a
                                // fresh turn on the next pass instead of waiting out
                                // `TURN_DEADLINE`.
                                if requested_at.elapsed() >= self.cancel_deadline {
                                    let abandoned = in_flight.assignment(&key);
                                    let abandoned_assignment = abandoned.as_ref().map(|(a, _)| *a);
                                    in_flight.abort(&key);
                                    let live_dir = hadron_lattice::live::live_dir(&self.field_path);
                                    let _ = hadron_lattice::live::clear(&live_dir, &target);
                                    // The abandoned task is not gone — it is handed to
                                    // the next dispatch for this quark, which merges it
                                    // with whatever interrupted it (Task 3 of
                                    // `.hadron/docs/plans/2026-08-02-fonts-tools-
                                    // orchestrator.md`): "adds work, does not replace
                                    // it". A blank task (no task-bearing driver at
                                    // dispatch time) has nothing worth resuming.
                                    if let Some((_, task)) = abandoned {
                                        if !task.trim().is_empty() {
                                            interrupted_task.insert(target.clone(), task);
                                        }
                                    }
                                    // Grounds the abandoned assignment BEFORE
                                    // taking the quark's lock below — Defect 2 of
                                    // Task 9 (`.hadron/docs/plans/2026-07-31-
                                    // responsive-orchestrator.md`): without this,
                                    // `next_pending` kept finding the old
                                    // dispatch record unanswered and re-excited
                                    // the quark onto the STALE task instead of
                                    // the message that interrupted it. Stamped
                                    // with the abandoned assignment specifically
                                    // (not left unanswered/None) — an unstamped
                                    // Ground reads as answering EVERY earlier
                                    // message via `has_answered`'s legacy
                                    // fallback, which silently swallowed the very
                                    // message that caused the interrupt.
                                    self.ground(&target, abandoned_assignment).await?;
                                    // `quark.lock().await` right after an abort,
                                    // exactly like `service_reboots` already
                                    // does and documents: `abort()` only marks
                                    // the task, it does not synchronously drop
                                    // its `MutexGuard`, but this task's own
                                    // `.await` here cooperatively yields until
                                    // the aborted task is next polled and drops
                                    // it — bounded by the runtime's own
                                    // scheduling, not a deadlock (Task 9 Step 4;
                                    // confirmed, not just assumed, by this
                                    // task's own passing test).
                                    let quark =
                                        self.quarks.get(&target).and_then(|lanes| lanes.get(lane)).cloned();
                                    if let Some(quark) = quark {
                                        quark.lock().await.reset_session();
                                    }
                                }
                            } else {
                                // `pending_targets` resurfaces THIS turn's own still-
                                // open dispatch record every pass it runs — that is
                                // exactly what the plain `in_flight` skip has always
                                // absorbed as a no-op, and is not a reason to cancel
                                // anything. Only a genuinely new `Message` appended
                                // since dispatch (`message_arrived_since`) is.
                                let since = in_flight.dispatched_at_len(&key).unwrap_or(0);
                                // Fan-in guard: do not interrupt an in-flight orchestrator on an
                                // intermediate worker completion while sibling workers are still active
                                // in `in_flight` or `in_gate`. Human messages and worker questions /
                                // escalations (no commits / waiting on a decision) ALWAYS interrupt.
                                let defer_interrupt = self.is_orchestrator(&target)
                                    && has_active_sibling_workers(in_flight.keys(), &target)
                                    && !self.human_message_arrived_since(&events, &target, since)
                                    && !self.worker_escalation_arrived_since(&events, &target, since);
                                let slot = self.cancel_slots.get(&key).cloned();
                                if !defer_interrupt {
                                if let Some(slot) = slot {
                                    if slot.is_filled()
                                        && self.message_arrived_since(&events, &target, since)
                                    {
                                        // Commit whatever this turn has written but not
                                        // yet committed BEFORE asking it to stop (Task 5
                                        // of `.hadron/docs/plans/2026-07-31-responsive-
                                        // orchestrator.md`): a cancel that never resolves
                                        // and falls through to the deadline abort above
                                        // never reaches `finish_turn`'s own commit, so an
                                        // interrupted turn with dirty, unversioned work
                                        // would otherwise strand its branch behind
                                        // `BlockReason::DirtyWorktree` forever — nothing
                                        // else in the dispatch loop commits on a quark's
                                        // behalf. Best-effort: a commit failure here must
                                        // not stop the cancel itself from being requested.
                                        if let Some(root) = self.repo_root.clone() {
                                            let wt_dir =
                                                crate::worktree::trees_dir(&root).join(target.as_str());
                                            if let Some(branch) =
                                                crate::worktree::current_branch(&wt_dir)
                                            {
                                                let wt = crate::worktree::Worktree {
                                                    quark: target.clone(),
                                                    path: wt_dir,
                                                    branch,
                                                };
                                                if crate::worktree::is_dirty(&wt.path).unwrap_or(false) {
                                                    let msg = format!(
                                                        "{}: WIP snapshot before graceful interrupt",
                                                        target.as_str()
                                                    );
                                                    if let Err(e) = crate::worktree::commit_turn_with_author(
                                                        &wt,
                                                        &msg,
                                                        self.git_author_name.as_deref(),
                                                        self.git_author_email.as_deref(),
                                                    ) {
                                                        term::warn(
                                                            Source::Gluon,
                                                            &format!(
                                                                "{} failed to snapshot its dirty worktree \
                                                                 before interrupt: {e:#}",
                                                                target.as_str()
                                                            ),
                                                        );
                                                    }
                                                }
                                            }
                                        }
                                        if slot.request_cancel() {
                                            in_flight.mark_cancel_requested(&key, std::time::Instant::now());
                                        } else {
                                            in_flight.rebaseline(&key, events.len());
                                        }
                                    }
                                }
                                }
                            }
                        }
                        continue;
                    }

                    // Orchestrator fan-in batching: when a worker replies to an idle orchestrator
                    // while sibling workers are still executing in `in_flight` or `in_gate`, hold
                    // the wake until those siblings finish so the orchestrator wakes once with all
                    // parallel replies. Also defer waking `@orchestrator` on non-conversational
                    // `@team` broadcasts when enabled workers are active or queued in this tick
                    // so `@orchestrator` doesn't waste an initial turn only to be interrupted on
                    // fan-in. Direct human assignments and Gluon alerts never defer.
                    if should_defer_orchestrator_fan_in(
                        self.is_orchestrator(&target),
                        &target,
                        &events,
                        driver.as_ref(),
                        in_flight.keys(),
                    ) || should_defer_orchestrator_on_broadcast(
                        self.is_orchestrator(&target),
                        &target,
                        &events,
                        driver.as_ref(),
                        in_flight.keys(),
                        &pending_enabled_workers,
                    ) {
                        continue;
                    }

                    if self
                        .max_concurrent_turns
                        .is_some_and(|cap| in_flight.len() + ready_candidates.len() >= cap)
                    {
                        continue;
                    }

                    // Session USD cost budget cap guardrail: pause any new dispatch
                    // once `max_session_cost_usd` is reached unless the driving event
                    // is a direct human override (`--override-budget`). Leaving the
                    // assignment pending (rather than `park_blocked`) allows raising
                    // or clearing `/budget` to resume paused work seamlessly.
                    if let hadron_lattice::SessionCostBudgetStatus::Exceeded {
                        spent_usd,
                        limit_usd,
                        used_pct,
                        ..
                    } = budget_status
                    {
                        if !is_human_budget_override(&events, driver.as_ref()) {
                            if !budget_cap_already_emitted(&events, limit_usd) {
                                let body = format_budget_cap_notice(spent_usd, limit_usd, used_pct);
                                self.append(
                                    Event::new(Actor::Gluon, None, Kind::Message { body })
                                        .with_severity(hadron_lattice::Severity::Error),
                                )
                                .await?;
                                events = read_events(&self.field_path)?;
                            }
                            continue;
                        }
                    }

                    // `effective_mode`, not `resolve_mode`: a worker clamped to
                    // `Auto` under No-Human-Mode must not get the Bypass seat's
                    // free pass on the exchange backstop either.
                    let turn_mode =
                        hadron_gatekeeper::effective_mode(&events, &target, self.no_human, self.is_orchestrator(&target));
                    if turn_mode != Mode::Bypass
                        && exchanges + ready_candidates.len() >= self.max_exchanges
                    {
                        backstop = true;
                        break;
                    }

                    // A `@team` broadcast fans out across the whole roster; disabled or
                    // depleted seats that were NOT named explicitly must not emit
                    // `Status{Blocked}` or wake any quark. For depleted/benched seats,
                    // emit a passive `Severity::Info` skip notice (backtick-wrapped so
                    // `parse_all_addressees` wakes nobody) so `eval/mod.rs` counts broadcast
                    // skips accurately. Direct mentions keep explicit `Blocked` + warning.
                    let broadcast_assignment = driver.as_ref().and_then(|d| {
                        let is_human_broadcast = events.iter().any(|e| {
                            e.id == d.assignment && e.from == Actor::Human && e.to.is_none()
                        }) && crate::router::is_broadcast_turn(&d.task);
                        if !is_human_broadcast {
                            return None;
                        }
                        let preons = self.loaded_preons();
                        let named_specifically = self
                            .roster
                            .iter()
                            .find(|c| c.id == target)
                            .is_some_and(|card| {
                                crate::router::task_names_card_specifically(&d.task, card, &preons)
                            });
                        (!named_specifically).then_some(d.assignment)
                    });

                    // Switched off by the human — the ONE refusal that gets no chat
                    // message. Every other reroute tells the human something they did
                    // not already know; this one restates a switch they flipped
                    // themselves, and it fires once per disabled seat on every `@team`
                    // broadcast, which is pure noise.
                    //
                    // It is NOT a silent drop when directly named: `park_blocked` still
                    // writes `Status{Blocked}`, so the field records the refusal and
                    // the roster shows the seat blocked rather than forever-Excited.
                    if !self.is_enabled(&target) {
                        superseded_continuations.remove(&key);
                        if let Some(assign_id) = broadcast_assignment {
                            if skipped_broadcast_seats.insert((target.clone(), assign_id)) {
                                term::warn(
                                    Source::Gluon,
                                    &format!(
                                        "{} is disabled — skipping @team broadcast silently",
                                        target.as_str()
                                    ),
                                );
                            }
                            continue;
                        }
                        term::warn(
                            Source::Gluon,
                            &format!("{} is disabled — skipping the turn addressed to it", target.as_str()),
                        );
                        self.park_blocked(&target).await?;
                        continue;
                    }

                    if self.roster.iter().any(|c| {
                        c.id == target && c.energy == hadron_lattice::EnergyState::Depleted
                    }) {
                        superseded_continuations.remove(&key);
                        let reason = self
                            .depletion_reasons
                            .get(&target)
                            .map(String::as_str)
                            .unwrap_or("quota exhausted or cooldown active");
                        if let Some(assign_id) = broadcast_assignment {
                            if skipped_broadcast_seats.insert((target.clone(), assign_id)) {
                                term::warn(
                                    Source::Gluon,
                                    &format!(
                                        "{} is depleted/benched ({reason}) — skipping @team broadcast silently",
                                        target.as_str()
                                    ),
                                );
                                let target_tag = format!("`@{}`", target.as_str());
                                let already_logged = events.iter().any(|e| {
                                    e.from == Actor::Gluon
                                        && e.answers == Some(assign_id)
                                        && matches!(&e.kind, Kind::Message { body } if body.contains(&target_tag) && body.contains("Skipped depleted/benched"))
                                });
                                if !already_logged {
                                    let body = format!(
                                        "Skipped depleted/benched `@{}` on `@team` broadcast ({reason}).",
                                        target.as_str(),
                                    );
                                    self.append(
                                        Event::new(Actor::Gluon, None, Kind::Message { body })
                                            .with_severity(hadron_lattice::Severity::Info)
                                            .answering(Some(assign_id)),
                                    )
                                    .await?;
                                }
                            }
                            continue;
                        }
                        let trigger_id = driver.as_ref().map(|d| d.assignment);
                        let orch_id = self.orchestrator_id().filter(|o| o != &target);
                        let dispatched_by_orch =
                            orch_id.as_ref().zip(trigger_id).is_some_and(|(o, tid)| {
                                events
                                    .iter()
                                    .any(|e| e.id == tid && e.from == Actor::Quark(o.clone()))
                            });
                        let notice_to = if dispatched_by_orch { orch_id } else { None };
                        let available_peers: Vec<String> = self
                            .roster
                            .iter()
                            .filter(|c| {
                                c.id != target
                                    && c.energy != hadron_lattice::EnergyState::Depleted
                                    && self.is_enabled(&c.id)
                            })
                            .map(|c| {
                                let name = c.display_name.as_deref().unwrap_or(c.id.as_str());
                                format!("@{name}")
                            })
                            .collect();
                        let peers_note = if available_peers.is_empty() {
                            "no other enabled available peers".to_string()
                        } else {
                            format!("available peers: {}", available_peers.join(", "))
                        };
                        term::warn(
                            Source::Gluon,
                            &format!("{} is depleted/benched ({reason}) — skipping turn", target.as_str()),
                        );
                        let target_tag = format!("`@{}`", target.as_str());
                        let already_notified = trigger_id.is_some_and(|tid| {
                            events.iter().any(|e| {
                                e.from == Actor::Gluon
                                    && e.severity == Some(hadron_lattice::Severity::Warning)
                                    && e.answers == Some(tid)
                                    && matches!(&e.kind, Kind::Message { body } if body.contains(&target_tag))
                            })
                        });
                        if !already_notified {
                            let body = format!(
                                "Quark `@{}` is depleted/benched ({reason}); skipping dispatch — {peers_note}.",
                                target.as_str(),
                            );
                            self.append(
                                Event::new(Actor::Gluon, notice_to, Kind::Message { body })
                                    .with_severity(hadron_lattice::Severity::Warning)
                                    .answering(trigger_id),
                            )
                            .await?;
                        }
                        if let Some(tid) = trigger_id {
                            self.append(
                                Event::new(
                                    Actor::Quark(target.clone()),
                                    None,
                                    Kind::Status {
                                        state: QuarkState::Blocked,
                                    },
                                )
                                .answering(Some(tid)),
                            )
                            .await?;
                        } else {
                            self.park_blocked(&target).await?;
                        }
                        continue;
                    }

                    if let Some(card) = self.roster.iter().find(|c| c.id == target) {
                        let human_task = fallback_task.as_ref().map(|t| t.task.as_str());
                        let task_driver = self.driver_for(&events, &target, human_task);
                        let task_text = task_driver
                            .as_ref()
                            .map(|d| d.task.clone())
                            .unwrap_or_else(|| human_task.unwrap_or_default().to_string());
                        let preons = self.loaded_preons();
                        let named_specifically =
                            crate::router::task_names_card_specifically(&task_text, card, &preons);
                        let turn_facts = self.turn_facts(&events, &target, task_driver.as_ref());
                        let base = std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."));
                        let workspace_root = workspace_root_of(&self.field_path, &base);
                        let repo_skills_dir = workspace_root.join(".hadron").join("skills");
                        let skill_corpus = crate::skills::load_skills(self.global_skills_dir.as_deref(), Some(&repo_skills_dir));
                        if let Some(m) = crate::skills::select_for_turn_with_explicit(
                            &task_text,
                            &target,
                            &self.roster,
                            &skill_corpus,
                            named_specifically,
                            turn_facts.posture(),
                        ) {
                            if card.deny_skills.iter().any(|d| d.eq_ignore_ascii_case(&m.id)) {
                                superseded_continuations.remove(&key);
                                let msg = format!(
                                    "@{} does not have skill '{}' enabled (deny_skills); skipping.",
                                    target.as_str(),
                                    m.id
                                );
                                self.reroute_blocked(&target, &msg).await?;
                                continue;
                            }
                            let turn_mode = hadron_gatekeeper::effective_mode(
                                &events,
                                &target,
                                self.no_human,
                                self.is_orchestrator(&target),
                            );
                            if turn_mode < m.min_mode {
                                superseded_continuations.remove(&key);
                                let msg = format!(
                                    "@{} is in {} mode and cannot run '{}' (requires {} mode); skipping.",
                                    target.as_str(),
                                    turn_mode.as_str(),
                                    m.id,
                                    m.min_mode.as_str()
                                );
                                self.reroute_blocked(&target, &msg).await?;
                                continue;
                            }
                        }
                    }

                    // The depletion gate is opt-in. A seat is only cut off by a limit
                    // somebody set — its own `energy_limit` from Settings, or an
                    // explicit swarm-wide default. With neither, the ledger still
                    // records the spend; it just does not stop the turn.
                    if let Some(ledger) = &self.ledger {
                        let limit = self.roster.iter()
                            .find(|c| c.id == target)
                            .and_then(|c| c.energy_limit)
                            .or(self.default_energy_limit);
                        if let Some(limit) = limit {
                            if ledger.is_depleted(&target, limit)? {
                                superseded_continuations.remove(&key);
                                if let Some(assign_id) = broadcast_assignment {
                                    if skipped_broadcast_seats.insert((target.clone(), assign_id)) {
                                        term::warn(
                                            Source::Gluon,
                                            &format!(
                                                "{} is depleted (exceeded {} tokens) — skipping @team broadcast silently",
                                                target.as_str(),
                                                limit
                                            ),
                                        );
                                    }
                                    continue;
                                }
                                let msg = format!("Quark {} is depleted (exceeded {} tokens).", target.as_str(), limit);
                                self.reroute_blocked(&target, &msg).await?;
                                continue;
                            }
                        }
                    }

                    // `driver` was already resolved above (for the lane check) — reused
                    // here so the branch/worktree logic below agrees with it.
                    let Some(quark) = self.quarks.get(&target).and_then(|lanes| lanes.get(lane)).cloned() else {
                        first_err = Some(anyhow::anyhow!(
                            "no such quark/lane on roster: {} ({lane:?})",
                            target.as_str()
                        ));
                        break;
                    };

                    // Consume any parked superseded-branch continuation now that this
                    // candidate passed every dispatch guard. Carrying `branch_assignment`
                    // tells `provision_one` to reuse the already-gated branch rather than
                    // re-triggering the superseded-branch gate check below.
                    let branch_assignment = superseded_continuations
                        .remove(&key)
                        .map(|(_, old_assignment)| old_assignment);

                    // Worktree discipline (on iff `with_git`): the quark works in its
                    // own checkout, on its own branch, and never in the human's tree.
                    if let Some(root) = self.repo_root.clone() {
                        // No task-bearing driver ⇒ no assignment ⇒ no branch to cut.
                        // Refuse rather than commit a quark's work to an unnamed branch.
                        let Some(driver) = driver.as_ref() else {
                            self.reroute_blocked_with_severity(
                                &target,
                                &format!(
                                    "{} has no assignment to work on (no task-bearing event drives this turn); refusing to excite it.",
                                    target.as_str()
                                ),
                                hadron_lattice::Severity::Error,
                            )
                            .await?;
                            continue;
                        };

                        // Gate a superseded assignment branch: if this quark's worktree is sitting
                        // on a branch from a PREVIOUS assignment that has unlanded commits, gate and
                        // land that previous branch before cutting the new assignment branch.
                        //
                        // MUST run asynchronously inside `gates: JoinSet` (never inline via
                        // `self.merge_gate(...).await`): on a 1-permit `gate_semaphore`, awaiting
                        // `gate_semaphore.acquire_owned()` on the main `run_until_quiesce` task
                        // permanently self-deadlocks whenever a finished sibling gate's
                        // `PreGateOutcome::Ready { permit }` is waiting unread in `gates`.
                        //
                        // Exception: when resuming an interrupted turn (`resuming_interrupted`),
                        // the previous branch holds half-finished WIP commits from the turn we just
                        // interrupted. Running `merge_gate` on a half-finished branch would block
                        // the interrupting message for minutes and likely fail tests; instead,
                        // `provision_one` carries the WIP branch commits forward onto the new
                        // assignment branch and gates once when the resumed work completes.
                        let wt_dir = crate::worktree::trees_dir(&root).join(target.as_str());
                        if branch_assignment.is_none()
                            && !resuming_interrupted
                            && !resuming_error_recovery
                            && wt_dir.exists()
                        {
                            if let Some(old_branch) = crate::worktree::current_branch(&wt_dir) {
                                let new_branch = crate::worktree::branch_name(&target, &driver.assignment.to_string());
                                if old_branch != new_branch {
                                    let base = crate::worktree::default_branch(&root);
                                    let old_wt = crate::worktree::Worktree {
                                        quark: target.clone(),
                                        path: wt_dir.clone(),
                                        branch: old_branch.clone(),
                                    };
                                    let old_ahead = crate::worktree::commits_ahead(&old_wt, &base);
                                    let should_gate_old = match old_ahead {
                                        Ok(n) => n > 0,
                                        Err(e) => {
                                            term::warn(
                                                Source::Gluon,
                                                &format!(
                                                    "{}: could not measure superseded branch `{old_branch}` against `{base}`: {e:#}; failing closed",
                                                    target.as_str()
                                                ),
                                            );
                                            self.append(
                                                Event::new(
                                                    Actor::Gluon,
                                                    None,
                                                    Kind::Message {
                                                        body: format!(
                                                            "Warning: could not measure superseded branch `{old_branch}` of `{}` against `{base}` ({e}); preserving branch instead of assuming 0 commits.",
                                                            target.as_str(),
                                                        ),
                                                    },
                                                )
                                                .with_severity(hadron_lattice::Severity::Warning),
                                            )
                                            .await?;
                                            true
                                        }
                                    };
                                    if should_gate_old {
                                        let parsed_old = crate::worktree::parse_assignment_from_branch(&old_branch);
                                        if should_gate_superseded_branch(&events, &target, parsed_old) {
                                            let old_assignment = parsed_old.unwrap_or(driver.assignment);
                                            let old_turn_tree = TurnTree {
                                                head_before: crate::worktree::head(&wt_dir),
                                                wt: old_wt,
                                                base,
                                                assignment: old_assignment,
                                            };
                                            if let Some(runner) = self.merge.clone() {
                                                self.append(
                                                    Event::new(
                                                        Actor::Gluon,
                                                        None,
                                                        Kind::Message {
                                                            body: format!(
                                                                "gating `{old_branch}` (a previous assignment of `{}`) \
                                                                 before its next turn — this can take minutes.",
                                                                target.as_str(),
                                                            ),
                                                        },
                                                    )
                                                    .with_severity(hadron_lattice::Severity::Info),
                                                )
                                                .await?;
                                                let heartbeat = self
                                                    .start_gate_heartbeat(&target, &old_turn_tree.wt.branch);
                                                let key = (target.clone(), lane);
                                                let target_c = target.clone();
                                                let shadow_gate = Arc::clone(&self.shadow_gate);
                                                let gate_semaphore = Arc::clone(&self.gate_semaphore);
                                                let fast_path_docs_only = self.fast_path_docs_only;
                                                let rpc_dispatcher = self.rpc_dispatcher.clone();
                                                let pending_driver = driver.clone();
                                                let gate_abort = gates.spawn(async move {
                                                    let pre_res = Self::run_pre_gate(
                                                        runner,
                                                        &old_turn_tree,
                                                        &heartbeat,
                                                        &shadow_gate,
                                                        &gate_semaphore,
                                                        fast_path_docs_only,
                                                        rpc_dispatcher,
                                                    )
                                                    .await;
                                                    GateTaskResult {
                                                        target: target_c,
                                                        lane,
                                                        tree: old_turn_tree,
                                                        heartbeat,
                                                        pre_res,
                                                        kind: GateTaskKind::Superseded {
                                                            pending_driver,
                                                        },
                                                    }
                                                });
                                                in_flight.enter_gate(key, gate_abort);
                                                spawned_any = true;
                                                continue;
                                            }
                                        } else {
                                            // Fails harmlessly when no rebase is in progress.
                                            let wt_for_archive = wt_dir.clone();
                                            let root_for_archive = root.clone();
                                            let target_name = target.as_str().to_string();
                                            let old_branch_c = old_branch.clone();
                                            let archive_res = tokio::task::spawn_blocking(move || {
                                                let _ = crate::snapshot::git(
                                                    &wt_for_archive,
                                                    &["rebase", "--abort"],
                                                );
                                                archive_superseded_branch(&root_for_archive, &old_wt, &base)
                                            })
                                            .await
                                            .unwrap_or_else(|e| {
                                                Err(anyhow::anyhow!(
                                                    "archive superseded branch task panicked: {e}"
                                                ))
                                            });
                                            if let Err(e) = archive_res {
                                                term::warn(
                                                    Source::Gluon,
                                                    &format!(
                                                        "{target_name}: superseded branch `{old_branch_c}` left unarchived: {e:#}",
                                                    ),
                                                );
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }

                    ready_candidates.push(ReadyCandidate {
                        target,
                        lane,
                        quark,
                        driver,
                        branch_assignment,
                        resuming_interrupted,
                        resuming_error_recovery,
                    });
                }

                // Provision worktrees for all ready candidates in the batch. When
                // multiple quarks fan out simultaneously (e.g. `@team` across 50+
                // seats, or orchestrator + workers in parallel), provisioning runs
                // concurrently across `spawn_blocking` workers while results are
                // harvested in deterministic candidate order.
                type ProvisionedTree = (
                    TurnTree,
                    hadron_lattice::SnapshotRef,
                    String,
                );
                let mut provisioned: Vec<(ReadyCandidate, Option<anyhow::Result<ProvisionedTree>>)> =
                    Vec::with_capacity(ready_candidates.len());

                if let Some(root) = self.repo_root.clone() {
                    if !ready_candidates.is_empty() {
                        let live_dir = hadron_lattice::live::live_dir(&self.field_path);
                        let provision_one = |root: PathBuf,
                                             field_path: PathBuf,
                                             target: QuarkId,
                                             assignment: ulid::Ulid,
                                             carry_current_branch: bool|
                         -> anyhow::Result<ProvisionedTree> {
                            let _ = hadron_lattice::live::write(
                                &field_path,
                                &target,
                                hadron_lattice::live::Doing::Thinking,
                                "provisioning worktree…",
                            );
                            let base = crate::worktree::default_branch(&root);
                            let wt = crate::worktree::ensure_with_base_and_carry(
                                &root,
                                &target,
                                &assignment.to_string(),
                                &base,
                                carry_current_branch,
                            )?;
                            let snap = crate::snapshot::create(
                                &wt.path,
                                &format!("before {}", target.as_str()),
                            )?;
                            let head_before = crate::worktree::head(&wt.path);
                            let git_diff = if head_before.is_some() {
                                if !hadron_gatekeeper::is_safe_git_ref(&base) {
                                    anyhow::bail!("refusing unsafe git ref for turn diff: {base:?}");
                                }
                                let range = format!("{base}...HEAD");
                                crate::snapshot::git_ok(&wt.path, &["diff", &range, "--"])?
                                    .unwrap_or_default()
                            } else {
                                String::new()
                            };
                            let _ = hadron_lattice::live::write(
                                &field_path,
                                &target,
                                hadron_lattice::live::Doing::Thinking,
                                "building context…",
                            );
                            Ok((
                                TurnTree {
                                    head_before,
                                    wt,
                                    base,
                                    assignment,
                                },
                                snap,
                                git_diff,
                            ))
                        };

                        if ready_candidates.len() == 1 {
                            if let Some(cand) = ready_candidates.into_iter().next() {
                                let assignment = cand
                                    .branch_assignment
                                    .or_else(|| cand.driver.as_ref().map(|d| d.assignment));
                                let res = if let Some(assignment) = assignment {
                                    let _ = hadron_lattice::live::publish(
                                        &live_dir,
                                        &hadron_lattice::Activity::new(
                                            QuarkId::new("gluon"),
                                            hadron_lattice::live::Doing::Working,
                                            &format!(
                                                "provisioning worktree for @{}",
                                                cand.target.as_str()
                                            ),
                                        ),
                                    );
                                    let root_c = root.clone();
                                    let field_c = self.field_path.clone();
                                    let target_c = cand.target.clone();
                                    let carry =
                                        cand.resuming_interrupted || cand.resuming_error_recovery;
                                    let res = tokio::task::spawn_blocking(move || {
                                        provision_one(root_c, field_c, target_c, assignment, carry)
                                    })
                                    .await
                                    .unwrap_or_else(|e| {
                                        Err(anyhow::anyhow!(
                                            "worktree provisioning task panicked: {e}"
                                        ))
                                    });
                                    let _ =
                                        hadron_lattice::live::clear(&live_dir, &QuarkId::new("gluon"));
                                    res
                                } else {
                                    Err(anyhow::anyhow!(
                                        "missing turn assignment while provisioning worktree for @{}",
                                        cand.target.as_str()
                                    ))
                                };
                                provisioned.push((cand, Some(res)));
                            }
                        } else {
                            let _ = hadron_lattice::live::publish(
                                &live_dir,
                                &hadron_lattice::Activity::new(
                                    QuarkId::new("gluon"),
                                    hadron_lattice::live::Doing::Working,
                                    &format!(
                                        "provisioning {} worktrees in parallel…",
                                        ready_candidates.len()
                                    ),
                                ),
                            );
                            let mut handles = Vec::with_capacity(ready_candidates.len());
                            for cand in &ready_candidates {
                                let assignment = cand
                                    .branch_assignment
                                    .or_else(|| cand.driver.as_ref().map(|d| d.assignment));
                                let Some(assignment) = assignment else {
                                    let target_name = cand.target.as_str().to_string();
                                    handles.push(tokio::task::spawn_blocking(move || {
                                        Err(anyhow::anyhow!(
                                            "missing turn assignment while provisioning worktree for @{target_name}"
                                        ))
                                    }));
                                    continue;
                                };
                                let root_c = root.clone();
                                let field_c = self.field_path.clone();
                                let target_c = cand.target.clone();
                                let carry = cand.resuming_interrupted || cand.resuming_error_recovery;
                                handles.push(tokio::task::spawn_blocking(move || {
                                    provision_one(root_c, field_c, target_c, assignment, carry)
                                }));
                            }
                            for (cand, handle) in ready_candidates.into_iter().zip(handles) {
                                let res = handle
                                    .await
                                    .unwrap_or_else(|e| Err(anyhow::anyhow!("worktree provisioning task panicked: {e}")));
                                provisioned.push((cand, Some(res)));
                            }
                            let _ = hadron_lattice::live::clear(&live_dir, &QuarkId::new("gluon"));
                        }

                        // Pre-turn peer conflict radar (run asynchronously on blocking pool only
                        // when multiple quarks are active concurrently, avoiding 4xN git spawns on solo turns,
                        // and bounded so a wedged sibling git subprocess can never stall dispatch).
                        if in_flight.len() + provisioned.len() > 1 {
                            let root_for_conflicts = root.clone();
                            match tokio::time::timeout(
                                CROSS_WORKTREE_CONFLICT_TIMEOUT,
                                tokio::task::spawn_blocking(move || {
                                    let root_obj = hadron_forge::file::Root::new(root_for_conflicts);
                                    hadron_forge::peers::detect_cross_worktree_conflicts(&root_obj)
                                }),
                            )
                            .await
                            {
                                Ok(Ok(Ok(conflicts))) => {
                                    if conflicts.conflicts_detected > 0 {
                                        term::info(
                                            Source::Gluon,
                                            &format!(
                                                "cross-worktree conflict radar: {} conflicting file entries detected across active peers",
                                                conflicts.conflicts.len()
                                            ),
                                        );
                                    }
                                }
                                Ok(Ok(Err(_))) | Ok(Err(_)) => {}
                                Err(_) => {
                                    term::warn(
                                        Source::Gluon,
                                        &format!(
                                            "cross-worktree conflict radar timed out after {}s; continuing dispatch",
                                            CROSS_WORKTREE_CONFLICT_TIMEOUT.as_secs()
                                        ),
                                    );
                                }
                            }
                        }
                        let locks_path = root
                            .join(".hadron")
                            .join("locks")
                            .join("intent_locks.json");
                        if locks_path.exists() {
                            let lock_table =
                                hadron_lattice::locks::IntentLockTable::load_from_file(&locks_path);
                            let active = lock_table.active_leases();
                            if !active.is_empty() {
                                term::info(
                                    Source::Gluon,
                                    &format!(
                                        "pre-turn lease radar: {} active intent leases held",
                                        active.len()
                                    ),
                                );
                            }
                        }
                    }
                } else {
                    for cand in ready_candidates {
                        provisioned.push((cand, None));
                    }
                }

                for (cand, prov) in provisioned {
                    let ReadyCandidate {
                        target,
                        lane,
                        quark,
                        driver,
                        branch_assignment: _,
                        resuming_interrupted: _,
                        resuming_error_recovery: _,
                    } = cand;
                    let mut tree: Option<TurnTree> = None;
                    let mut git_diff = String::new();
                    if let Some(prov_res) = prov {
                        match prov_res {
                            Ok((turn_tree, snap, diff)) => {
                                self.append(Event::new(
                                    Actor::Gluon,
                                    None,
                                    Kind::Snapshot {
                                        git: snap.commit.clone(),
                                        label: snap.label.clone(),
                                    },
                                ))
                                .await?;
                                git_diff = diff;
                                tree = Some(turn_tree);
                            }
                            Err(e) => {
                                let live_dir = hadron_lattice::live::live_dir(&self.field_path);
                                let _ = hadron_lattice::live::clear(&live_dir, &target);
                                self.reroute_blocked_with_severity(
                                    &target,
                                    &format!(
                                        "refusing to excite {}: its worktree is not usable — {e:#}",
                                        target.as_str()
                                    ),
                                    hadron_lattice::Severity::Error,
                                )
                                .await?;
                                continue;
                            }
                        }
                    }

                    let projection = self.build_projection(
                        &events,
                        &target,
                        driver.as_ref(),
                        git_diff,
                        tree.as_ref().map(|t| t.wt.path.clone()),
                    );

                    // The DISPATCH RECORD. Who was asked to do what was, until now, only
                    // ever re-derived from message text on each pass
                    // (`unaddressed_message_targets`) and never written down, so a brief
                    // and its result were two unrelated `Message`s with nothing linking
                    // them. `Kind::Assign` already existed and was constructed nowhere.
                    //
                    // Written by `Actor::Gluon` with `answers` = the assignment, so
                    // `continued_assignment` reads it as a CONTINUATION: `driver_for`
                    // finds it as the newest task-bearing event addressed to the quark,
                    // and without that stamp the next turn would take the record's own
                    // ULID as a new assignment and cut a fresh branch over the live one.
                    //
                    // One per assignment, never one per pass: an `Assign` is itself an
                    // `is_turn_request`, so a duplicate would be a dispatch record that
                    // re-dispatches. Appended after the projection is built, so the quark
                    // never reads its own record back as a second instruction.
                    let mut dispatch_batch = Vec::with_capacity(2);
                    if let Some(driver) = driver.as_ref() {
                        let already_recorded = events.iter().any(|e| {
                            e.to.as_ref() == Some(&target)
                                && matches!(e.kind, Kind::Assign { .. })
                                && e.answers == Some(driver.assignment)
                        });
                        if !already_recorded {
                            let mut assign_ev = Event::new(
                                Actor::Gluon,
                                Some(target.clone()),
                                Kind::Assign {
                                    task: driver.task.clone(),
                                    invariants: driver.invariants.clone(),
                                },
                            )
                            .with_answers(driver.assignment);
                            if let Some(skill_id) = projection
                                .active_skill
                                .as_deref()
                                .and_then(crate::eval::extract_recorded_skill_header)
                            {
                                assign_ev = assign_ev.with_skill(skill_id);
                            }
                            dispatch_batch.push(assign_ev);
                        }
                    }

                    // Announce the excitation *before* the turn runs, so the chamber can
                    // show the quark working while it works. The adapter only returns at
                    // the end of a turn, so without this the field is silent for the whole
                    // duration and the quark reads as ignoring the human. Appended after
                    // the projection is built, so the quark never sees its own status.
                    // It doubles as the in-flight marker in the field itself: `next_pending`
                    // and `human_message_targets` both count it as the quark having
                    // "authored since", so a running quark is never re-selected.
                    dispatch_batch.push(Event::new(
                        Actor::Quark(target.clone()),
                        None,
                        Kind::Status { state: QuarkState::Excited },
                    ));
                    self.append_batch(&dispatch_batch).await?;

                    let turn_id = target.clone();
                    let turn_tree = tree.clone();
                    let assignment = driver.as_ref().map(|d| d.assignment);
                    let deadline = self.turn_deadline;
                    let max_wall_clock = self.max_turn_wall_clock;
                    let live_dir = hadron_lattice::live::live_dir(&self.field_path);
                    let abort = turns.spawn(async move {
                        let mut quark = quark.lock().await;
                        // THE WATCHDOG. A turn that never resolves — its CLI process
                        // died, or orphaned its stdout pipe to a grandchild so the
                        // adapter waits forever on an EOF that will never come — would
                        // otherwise keep this quark in `in_flight` for good: no terminal
                        // status, no quiesce, no re-dispatch, the quark simply gone.
                        // On expiry we DROP the turn future (which drops the adapter's
                        // `Child`, killing a still-live process — see `ProcessRunner`'s
                        // `kill_on_drop`) and return an error, which lands in the
                        // existing failed-turn arm below: `Status{Error}`, out of
                        // `in_flight`, excitable again by the next message.
                        //
                        // The lock is acquired OUTSIDE the deadline on purpose: it
                        // measures the turn, not the wait for a turn slot. And it
                        // measures SILENCE, not elapsed time — see `excite_with_liveness_watchdog`.
                        let outcome = excite_with_liveness_watchdog(
                            quark.excite(projection),
                            &live_dir,
                            &turn_id,
                            deadline,
                            max_wall_clock,
                        )
                        .await;
                        (turn_id, lane, turn_tree, assignment, outcome)
                    });
                    in_flight.start_turn(
                        (target.clone(), lane),
                        abort,
                        events.len(),
                        driver.as_ref().map(|d| (d.assignment, d.task.clone())),
                    );
                    // Consumed here, not at the merge point above: this is the first
                    // moment a dispatch for `target` is actually committed to (the
                    // turn is spawned, `in_flight` is about to gain the key) rather
                    // than merely attempted — a target that fell through the merge
                    // but then hit an unrelated gate (exclusivity, energy, disabled)
                    // this same pass must keep its interrupted task for the next one.
                    interrupted_task.remove(&target);
                    error_recovery_context.remove(&target);
                    exchanges += 1;
                    spawned_any = true;
                }

                // No-Human-Mode auto-scheduler (spec §2 D). Nothing else is pending
                // and nothing is in flight — the swarm is *about* to quiesce (the
                // exact condition the break below checks). Before conceding that,
                // check whether it is only quiesced because a worker is parked
                // waiting on the ORCHESTRATOR (not a human) to adjudicate: if so,
                // put the pending request in front of the orchestrator instead of
                // stopping. `orchestrator_adjudication_message` is idempotent (at
                // most one ask per still-pending request), so a real orchestrator
                // that has no grant tool wired up yet — or a fake/mock quark whose
                // reply is just a message — fails CLOSED: the ask goes out once,
                // nothing resumes the worker, and the *next* pass around this same
                // check sees the ask already made and lets the loop quiesce for a
                // human, exactly as if the toggle were off. It never spins.
                if turns.is_empty() && gates.is_empty() && !spawned_any && self.no_human {
                    if let Some(msg) = self.orchestrator_adjudication_message(&events) {
                        self.append(msg).await?;
                        spawned_any = true; // re-loop; the next pass dispatches it
                    }
                }
            }

            // Quiesce is the conjunction: nothing new to start AND nothing running.
            if turns.is_empty() && gates.is_empty() && !spawned_any {
                break;
            }

            // Something is running. Wait for the next turn or merge gate to land — but do
            // NOT wait only on that: a message can arrive in the field *while* a turn or
            // merge gate grinds, addressed to a quark that is free. Blocking solely on
            // `join_next` would queue it behind the running turn or slow test suite, so
            // handing one quark a long task or `cargo test` would freeze the conversation
            // with every other quark. So we race `turns.join_next()`, `gates.join_next()`,
            // and a poll tick, and on a tick we loop back to re-read the field and dispatch
            // anything newly pending.
            enum StepEvent {
                Turn(
                    Result<
                        (
                            QuarkId,
                            Lane,
                            Option<TurnTree>,
                            Option<ulid::Ulid>,
                            anyhow::Result<TurnOutcome>,
                        ),
                        tokio::task::JoinError,
                    >,
                ),
                Gate(Result<GateTaskResult, tokio::task::JoinError>),
                Tick,
            }

            let step = tokio::select! {
                // `_with_id` so a task's id stays at hand; a panic's `JoinError::id`
                // is what `handle_task_panic` attributes to a single slot.
                Some(joined) = turns.join_next_with_id(), if !turns.is_empty() => {
                    StepEvent::Turn(joined.map(|(_id, out)| out))
                }
                Some(gated) = gates.join_next_with_id(), if !gates.is_empty() => {
                    StepEvent::Gate(gated.map(|(_id, out)| out))
                }
                _ = self.wake_notify.notified() => StepEvent::Tick,
                _ = tokio::time::sleep(FIELD_POLL) => StepEvent::Tick,
            };

            match step {
                StepEvent::Tick => continue,
                StepEvent::Turn(joined) => match joined {
                    Ok((target, lane, tree, assignment, Ok(mut outcome))) => {
                        outcome.message = outcome
                            .message
                            .map(|m| crate::adapter::telemetry::deduplicate_turn_message(&m))
                            .filter(|m| !m.trim().is_empty());
                        // The turn joined: its slot (and turn-phase bookkeeping) goes; a
                        // gate re-enters it below with the gate task's handle.
                        let dispatched = in_flight
                            .remove(&(target.clone(), lane))
                            .and_then(in_flight::Slot::into_assignment);
                        turn_auto_retries.remove(&(target.clone(), assignment));
                        orchestrator_crash_retries.remove(&(target.clone(), assignment));
                        error_recovery_context.remove(&target);
                        // The graceful cancel's ordinary resolution: the transport honoured
                        // `session/cancel` and the turn returned normally with
                        // `outcome.cancelled == true` — this is the common path, NOT the
                        // CANCEL_DEADLINE fallback above, which only fires when a transport
                        // never resolves the request at all. `finish_turn` grounds this
                        // turn's assignment unconditionally (a cancelled turn is still a
                        // terminal one), so without this the interrupted task is gone the
                        // instant it grounds. Task 3 of `.hadron/docs/plans/2026-08-02-
                        // fonts-tools-orchestrator.md`: hand it to `interrupted_task`
                        // instead, the same as the fallback path does.
                        if outcome.cancelled {
                            if let Some((_, task)) = dispatched {
                                if !task.trim().is_empty() {
                                    interrupted_task.insert(target.clone(), task);
                                }
                            }
                        }

                        match self.prepare_async_gate(&target, &outcome, tree.as_ref()) {
                            Ok(Some((t, edit_info, runner, heartbeat))) => {
                                let key = (target.clone(), lane);
                                let shadow_gate = Arc::clone(&self.shadow_gate);
                                let gate_semaphore = Arc::clone(&self.gate_semaphore);
                                let fast_path_docs_only = self.fast_path_docs_only;
                                let rpc_dispatcher = self.rpc_dispatcher.clone();
                                let gate_abort = gates.spawn(async move {
                                    let pre_res = Self::run_pre_gate(
                                        runner,
                                        &t,
                                        &heartbeat,
                                        &shadow_gate,
                                        &gate_semaphore,
                                        fast_path_docs_only,
                                        rpc_dispatcher,
                                    )
                                    .await;
                                    GateTaskResult {
                                        target,
                                        lane,
                                        tree: t,
                                        heartbeat,
                                        pre_res,
                                        kind: GateTaskKind::TurnCompletion {
                                            assignment,
                                            outcome,
                                            edit_info,
                                        },
                                    }
                                });
                                in_flight.enter_gate(key, gate_abort);
                            }
                            Ok(None) => {
                                let already_dispatched =
                                    mid_turn_dispatched.remove(&target).unwrap_or_default();
                                let rotate_session = should_rotate_session(&outcome.usage);
                                if let Err(err) = self
                                    .finish_turn_with_gate(
                                        &target,
                                        outcome,
                                        tree.as_ref(),
                                        assignment,
                                        None,
                                        None,
                                        &already_dispatched,
                                    )
                                    .await
                                {
                                    if first_err.is_none() {
                                        first_err = Some(err);
                                    }
                                }
                                if rotate_session {
                                    self.persist_rotation_handoff(
                                        &target,
                                        tree.as_ref(),
                                        assignment,
                                        None,
                                    )
                                    .await;
                                    if let Some(quark) =
                                        self.quarks.get(&target).and_then(|lanes| lanes.get(lane)).cloned()
                                    {
                                        term::info(
                                            Source::Gluon,
                                            &format!(
                                                "rotating session for {} (post-turn context >= 70%)",
                                                target.as_str()
                                            ),
                                        );
                                        quark.lock().await.reset_session();
                                    }
                                }
                            }
                            Err(err) => {
                                mid_turn_dispatched.remove(&target);
                                self.emit_terminal_gate_error(
                                    &target,
                                    assignment,
                                    "merge gate preparation",
                                    &err,
                                )
                                .await;
                                if first_err.is_none() {
                                    first_err = Some(err);
                                }
                            }
                        }
                    }
                    Ok((target, lane, tree, assignment, Err(err))) => {
                        // A failed turn must still leave a terminal status behind, or the
                        // quark reads as forever-working. Its siblings keep running.
                        in_flight.remove(&(target.clone(), lane));
                        mid_turn_dispatched.remove(&target);
                        // Always reset the quark's session after a turn error or watchdog abort
                        // so the next turn never tries to `--resume` a dead/corrupted session.
                        if let Some(quark) =
                            self.quarks.get(&target).and_then(|lanes| lanes.get(lane)).cloned()
                        {
                            quark.lock().await.reset_session();
                        }
                        let err_str = format!("{err:#}");
                        let failure_class = crate::adapter::cli::classify_turn_failure(&err_str);
                        let is_orch = self.is_orchestrator(&target);
                        let mut retry_stop: Option<AutoRetryDecision> = None;

                        if should_auto_retry_turn_error(tree.is_some(), is_orch, &err_str) {
                            let decision = turn_auto_retries
                                .entry((target.clone(), assignment))
                                .or_default()
                                .decide(&err_str, std::time::Instant::now());
                            if decision == AutoRetryDecision::RapidIdentical {
                                term::warn(
                                    Source::Gluon,
                                    &format!(
                                        "not auto-retrying {}: identical failure within {}s of the last attempt — deterministic, not transient",
                                        target.as_str(),
                                        IDENTICAL_FAILURE_WINDOW.as_secs()
                                    ),
                                );
                            }
                            if let AutoRetryDecision::Retry(attempt_num) = decision {
                                exchanges = exchanges.saturating_sub(1);
                                let checkpoint = checkpoint_before(
                                    tree.as_ref(),
                                    &target,
                                    &format!("WIP checkpoint before auto-retry {attempt_num}/{MAX_TURN_AUTO_RETRIES}"),
                                );
                                let is_timeout = failure_class
                                    == crate::adapter::cli::TurnFailureClass::TurnTimeout;
                                error_recovery_context.insert(
                                    target.clone(),
                                    ErrorRecoveryContext {
                                        err_summary: err_str.clone(),
                                        attempt: attempt_num,
                                        max_attempts: MAX_TURN_AUTO_RETRIES,
                                        is_timeout,
                                    },
                                );
                                let kind_label = if is_timeout {
                                    "turn timeout/stall"
                                } else {
                                    "transient turn stall/error"
                                };
                                let retry_notice = if is_orch {
                                    format!(
                                        "Orchestrator `{}` hit a {kind_label} ({}); {checkpoint}, session reset, and auto-retrying assignment (orchestrator recovery {attempt_num}/{MAX_TURN_AUTO_RETRIES})…",
                                        target.as_str(),
                                        super::quote_paths(&err_str),
                                    )
                                } else {
                                    format!(
                                        "Quark `{}` hit a {kind_label} ({}); {checkpoint}, session reset, and auto-retrying assignment (attempt {attempt_num}/{MAX_TURN_AUTO_RETRIES})…",
                                        target.as_str(),
                                        super::quote_paths(&err_str),
                                    )
                                };
                                let _ = self
                                    .append(
                                        Event::new(
                                            Actor::Gluon,
                                            None,
                                            Kind::Message { body: retry_notice },
                                        )
                                        .with_severity(hadron_lattice::Severity::Warning),
                                    )
                                    .await;
                                continue;
                            }
                            retry_stop = Some(decision);
                        } else if is_orch
                            && failure_class == crate::adapter::cli::TurnFailureClass::Unknown
                        {
                            let decision = orchestrator_crash_retries
                                .entry((target.clone(), assignment))
                                .or_default()
                                .decide_with_limit(
                                    &err_str,
                                    std::time::Instant::now(),
                                    MAX_ORCHESTRATOR_RECOVERY_RETRIES,
                                );
                            if let AutoRetryDecision::Retry(attempt_num) = decision {
                                exchanges = exchanges.saturating_sub(1);
                                let checkpoint = checkpoint_before(
                                    tree.as_ref(),
                                    &target,
                                    &format!(
                                        "WIP checkpoint before orchestrator crash recovery {attempt_num}/{MAX_ORCHESTRATOR_RECOVERY_RETRIES}"
                                    ),
                                );
                                error_recovery_context.insert(
                                    target.clone(),
                                    ErrorRecoveryContext {
                                        err_summary: err_str.clone(),
                                        attempt: attempt_num,
                                        max_attempts: MAX_ORCHESTRATOR_RECOVERY_RETRIES,
                                        is_timeout: false,
                                    },
                                );
                                let recovery_notice = format!(
                                    "Orchestrator `{}` crashed unexpectedly ({}); {checkpoint}, session reset, and recovering assignment (orchestrator recovery {attempt_num}/{MAX_ORCHESTRATOR_RECOVERY_RETRIES})…",
                                    target.as_str(),
                                    super::quote_paths(&err_str),
                                );
                                let _ = self
                                    .append(
                                        Event::new(
                                            Actor::Gluon,
                                            None,
                                            Kind::Message { body: recovery_notice },
                                        )
                                        .with_severity(hadron_lattice::Severity::Warning),
                                    )
                                    .await;
                                continue;
                            }
                            retry_stop = Some(decision);
                        }

                        error_recovery_context.remove(&target);
                        // No notice quotes this one; `checkpoint_before` warns on failure.
                        checkpoint_before(tree.as_ref(), &target, "WIP checkpoint before turn error");
                        let auto_bench_note = self.auto_bench_on_hard_quota(&target, &err_str);
                        let err_to = self.orchestrator_id().filter(|orch_id| orch_id != &target);
                        let err_msg = if is_orch {
                            self.format_orchestrator_halt_message(
                                &target,
                                failure_class,
                                retry_stop.as_ref(),
                                &err_str,
                                tree.as_ref(),
                                auto_bench_note.as_deref(),
                            )
                        } else {
                            let mut msg = self.format_error_message(&target, &err);
                            if let Some(note) = auto_bench_note {
                                msg.push_str("\n\n");
                                msg.push_str(&note);
                            }
                            msg
                        };
                        if let Err(io_err) = self
                            .append(
                                Event::new(Actor::Gluon, err_to, Kind::Message { body: err_msg })
                                    .with_severity(hadron_lattice::Severity::Error),
                            )
                            .await
                        {
                            term::warn(
                                Source::Gluon,
                                &format!(
                                    "failed to append turn error notice for {}: {io_err:#}",
                                    target.as_str()
                                ),
                            );
                        }
                        let grounded = self
                            .append(
                                Event::new(
                                    Actor::Quark(target.clone()),
                                    None,
                                    Kind::Status { state: QuarkState::Error },
                                )
                                .answering(assignment),
                            )
                            .await;
                        if first_err.is_none() {
                            first_err = Some(err);
                            if let Err(io_err) = grounded {
                                first_err = Some(io_err);
                            }
                        }
                    }
                    Err(join_err) if join_err.is_cancelled() => {
                        // A turn we aborted on purpose — the human's force-restart. Its
                        // cleanup (out of `in_flight`, terminal `Ground`, session reset)
                        // already happened in `service_reboots`; the corpse joining here is
                        // expected, not a panic. Discard it and keep the siblings running.
                        // (Distinguishing on `is_cancelled` is what keeps a targeted reboot
                        // from tripping the ground-everyone path below.)
                        continue;
                    }
                    Err(join_err) => {
                        // A panicking turn: attributed by task id to its one slot, so
                        // only that quark is marked Error; siblings keep running.
                        let err = self.handle_task_panic(&mut in_flight, &join_err, "turn").await;
                        if first_err.is_none() {
                            first_err = Some(err);
                        }
                    }
                },
                StepEvent::Gate(gated) => match gated {
                    Ok(GateTaskResult {
                        target,
                        lane,
                        tree: t,
                        heartbeat,
                        pre_res,
                        kind,
                    }) => {
                        let key = (target.clone(), lane);
                        in_flight.remove(&key);
                        match kind {
                            GateTaskKind::TurnCompletion {
                                assignment,
                                outcome,
                                edit_info,
                            } => {
                                let already_dispatched =
                                    mid_turn_dispatched.remove(&target).unwrap_or_default();
                                let rotate_session = should_rotate_session(&outcome.usage);
                                let rotation_gate_note = match &pre_res {
                                    Ok(super::merge::PreGateOutcome::Ready {
                                        passed: false,
                                        tail,
                                        ..
                                    }) => Some(format!("merge gate FAILED: {tail}")),
                                    Ok(super::merge::PreGateOutcome::Conflicted { err, .. }) => {
                                        Some(format!("merge gate conflicted: {err}"))
                                    }
                                    Ok(super::merge::PreGateOutcome::AuditRejected {
                                        reason,
                                        ..
                                    }) => Some(format!("merge gate audit rejected: {reason}")),
                                    Err(err) => Some(format!("merge gate error: {err:#}")),
                                    _ => None,
                                };
                                match pre_res {
                                    Ok(pre_outcome) => {
                                        if let Err(err) = self
                                            .finish_turn_with_gate(
                                                &target,
                                                outcome,
                                                Some(&t),
                                                assignment,
                                                Some(edit_info),
                                                Some((pre_outcome, heartbeat)),
                                                &already_dispatched,
                                            )
                                            .await
                                        {
                                            self.emit_terminal_gate_error(
                                                &target,
                                                assignment,
                                                "finish turn",
                                                &err,
                                            )
                                            .await;
                                            if first_err.is_none() {
                                                first_err = Some(err);
                                            }
                                        }
                                    }
                                    Err(err) => {
                                        drop(heartbeat);
                                        self.emit_terminal_gate_error(
                                            &target,
                                            assignment,
                                            "merge gate",
                                            &err,
                                        )
                                        .await;
                                        if first_err.is_none() {
                                            first_err = Some(err);
                                        }
                                    }
                                }
                                if rotate_session {
                                    self.persist_rotation_handoff(
                                        &target,
                                        Some(&t),
                                        assignment,
                                        rotation_gate_note,
                                    )
                                    .await;
                                    if let Some(quark) = self
                                        .quarks
                                        .get(&target)
                                        .and_then(|lanes| lanes.get(lane))
                                        .cloned()
                                    {
                                        term::info(
                                            Source::Gluon,
                                            &format!(
                                                "rotating session for {} (post-turn context >= 70%)",
                                                target.as_str()
                                            ),
                                        );
                                        quark.lock().await.reset_session();
                                    }
                                }
                            }
                            GateTaskKind::Superseded { pending_driver } => {
                                let gate_res = match pre_res {
                                    Ok(pre_outcome) => {
                                        self.merge_gate_body(&target, &t, Some(pre_outcome), &heartbeat)
                                            .await
                                    }
                                    Err(err) => Err(err),
                                };
                                drop(heartbeat);
                                match gate_res {
                                    Ok(true) => {
                                        let fresh_events =
                                            read_events(&self.field_path).unwrap_or_default();
                                        let has_pending_handback_or_waiting = fresh_events
                                            .iter()
                                            .rev()
                                            .find_map(|e| {
                                                if e.from == Actor::Quark(target.clone()) {
                                                    if let Kind::Status { state } = &e.kind {
                                                        return Some(*state == QuarkState::Waiting);
                                                    }
                                                }
                                                if Self::is_gate_handback(e, &target, t.assignment) {
                                                    return Some(true);
                                                }
                                                None
                                            })
                                            .unwrap_or(false);
                                        if !has_pending_handback_or_waiting {
                                            superseded_continuations.insert(
                                                (target.clone(), lane),
                                                (pending_driver, t.assignment),
                                            );
                                        }
                                    }
                                    Ok(false) => {}
                                    Err(err) => {
                                        let live_dir = hadron_lattice::live::live_dir(&self.field_path);
                                        let _ = hadron_lattice::live::clear(&live_dir, &target);
                                        if let Err(reroute_err) = self
                                            .reroute_blocked_with_severity(
                                                &target,
                                                &format!(
                                                    "gating `{}` (a previous assignment of `{}`) failed: {err:#}",
                                                    t.wt.branch,
                                                    target.as_str()
                                                ),
                                                hadron_lattice::Severity::Error,
                                            )
                                            .await
                                        {
                                            if first_err.is_none() {
                                                first_err = Some(reroute_err);
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                    Err(join_err) if join_err.is_cancelled() => {
                        continue;
                    }
                    Err(join_err) => {
                        // A panicking merge gate: attributed by task id to its one slot, so
                        // only that quark is marked Error; siblings keep running.
                        let err = self.handle_task_panic(&mut in_flight, &join_err, "merge gate").await;
                        if first_err.is_none() {
                            first_err = Some(err);
                        }
                    }
                },
            }
        }

        let _ = hadron_lattice::live::clear(
            &hadron_lattice::live::live_dir(&self.field_path),
            &QuarkId::new("gluon"),
        );

        if let Some(err) = first_err {
            return Err(err);
        }

        if backstop {
            self.append(Event::new(
                Actor::Gluon,
                None,
                Kind::Message {
                    body: format!(
                        "backstop reached ({} exchanges); returning control to the human.",
                        self.max_exchanges
                    ),
                },
            ).with_severity(hadron_lattice::Severity::Warning))
            .await?;
        }

        Ok(())
    }

    /// Emit a terminal `QuarkState::Error` status, a `Severity::Error` Gluon notice
    /// (addressed to `@orchestrator` when a worker failed), and clear the quark's
    /// live activity file when `prepare_async_gate` or `StepEvent::Gate` fails,
    /// preventing the quark from staying stranded as `Excited` in the field.
    async fn emit_terminal_gate_error(
        &self,
        target: &QuarkId,
        assignment: Option<ulid::Ulid>,
        stage: &str,
        err: &anyhow::Error,
    ) {
        let live_dir = hadron_lattice::live::live_dir(&self.field_path);
        let _ = hadron_lattice::live::clear(&live_dir, target);
        let err_to = self.orchestrator_id().filter(|orch_id| orch_id != target);
        let body = format!(
            "Quark `{}` {stage} failed: {}",
            target.as_str(),
            super::quote_paths(&format!("{err:#}")),
        );
        if let Err(io_err) = self
            .append(
                Event::new(Actor::Gluon, err_to, Kind::Message { body })
                    .with_severity(hadron_lattice::Severity::Error),
            )
            .await
        {
            term::warn(
                Source::Gluon,
                &format!(
                    "failed to append {stage} error notice for {}: {io_err:#}",
                    target.as_str()
                ),
            );
        }
        if let Err(io_err) = self
            .append(
                Event::new(
                    Actor::Quark(target.clone()),
                    None,
                    Kind::Status { state: QuarkState::Error },
                )
                .answering(assignment),
            )
            .await
        {
            term::warn(
                Source::Gluon,
                &format!(
                    "failed to append terminal Error status for {} after {stage} failure: {io_err:#}",
                    target.as_str()
                ),
            );
        }
    }

    /// Persist a compact one-shot [`hadron_lattice::quark_state::RotationHandoff`] right
    /// before rotating a quark's session at the 70% / 150k context threshold, so its next
    /// fresh session wakes warm with its active branch, modified files, task excerpt, and
    /// any recent gate failure.
    pub(super) async fn persist_rotation_handoff(
        &self,
        target: &QuarkId,
        tree: Option<&TurnTree>,
        assignment: Option<ulid::Ulid>,
        last_error_or_gate: Option<String>,
    ) {
        let hadron_dir = hadron_lattice::hadron_dir_of(&self.field_path);
        let branch = tree.map(|t| t.wt.branch.clone());
        let modified_files = tree
            .and_then(|t| crate::worktree::changed_paths(&t.wt, &t.base).ok())
            .unwrap_or_default();
        let last_task_excerpt = assignment
            .and_then(|asgn| {
                read_events(&self.field_path).ok().and_then(|events| {
                    events.into_iter().rev().find_map(|e| {
                        if e.id == asgn {
                            match e.kind {
                                Kind::Message { body } | Kind::Assign { task: body, .. } => Some(body),
                                _ => None,
                            }
                        } else {
                            None
                        }
                    })
                })
            })
            .unwrap_or_default();
        let now_secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let scratchpad = hadron_lattice::quark_state::load_quark_notebook(&hadron_dir, target.as_str())
            .ok()
            .flatten()
            .and_then(|nb| {
                let mut parts = Vec::new();
                if let Some(mood) = nb.mood.as_deref().map(str::trim).filter(|m| !m.is_empty()) {
                    parts.push(format!("[mood: {mood}]"));
                }
                let note = nb.note.trim();
                if !note.is_empty() {
                    parts.push(note.to_string());
                }
                (!parts.is_empty()).then(|| parts.join(" "))
            });
        let handoff = hadron_lattice::quark_state::RotationHandoff {
            schema_version: hadron_lattice::quark_state::QUARK_STATE_SCHEMA_VERSION,
            quark: target.as_str().to_string(),
            branch,
            modified_files,
            last_task_excerpt,
            last_error_or_gate,
            scratchpad,
            created_at_epoch_secs: now_secs,
        };
        if let Err(e) = hadron_lattice::quark_state::save_rotation_handoff(&hadron_dir, &handoff) {
            self.warn_state_io_failure(&format!(
                "saving rotation handoff for {} failed (non-fatal): {e}",
                target.as_str()
            ))
            .await;
        }
    }
}

#[cfg(test)]
mod tests;
