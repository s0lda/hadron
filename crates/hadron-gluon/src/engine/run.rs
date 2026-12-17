use std::collections::{HashMap, HashSet};

use hadron_lattice::term::{self, Source};
use hadron_lattice::{
    Actor, Event, Flavor, Kind, Mode, QuarkId, QuarkState,
    TurnOutcome,
};
use tokio::task::{AbortHandle, JoinSet};

use crate::field::read_events;

use super::*;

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
    let mut in_error_detail = false;
    loop {
        let tick = (effective_deadline / 4)
            .min(std::time::Duration::from_secs(5))
            .max(std::time::Duration::from_millis(10));
        tokio::time::sleep(tick).await;
        if let Some(activity) = hadron_lattice::live::read(live_dir, quark, chrono::Utc::now()) {
            let is_error_detail = activity.is_error_state();
            if is_error_detail {
                in_error_detail = true;
                // Start/refresh the error grace window from when each error step arrived
                // rather than retroactively counting healthy work or earlier attempts.
                if newest_seen.is_none_or(|seen| activity.at > seen) {
                    newest_seen = Some(activity.at);
                    last_sign = std::time::Instant::now();
                }
                effective_deadline = deadline.min(error_grace);
            } else {
                in_error_detail = false;
                effective_deadline = deadline;
                if newest_seen.is_none_or(|seen| activity.at > seen) {
                    newest_seen = Some(activity.at);
                    last_sign = std::time::Instant::now();
                }
            }
        } else if let Some(age) = hadron_lattice::live::last_heartbeat_age(live_dir, quark) {
            if !in_error_detail && age < last_sign.elapsed() {
                last_sign = std::time::Instant::now()
                    .checked_sub(age)
                    .unwrap_or_else(std::time::Instant::now);
            }
        } else if in_error_detail {
            // The live file was removed (`clear_live` between retry attempts): restore the
            // normal turn deadline so the fresh retry attempt is not clamped to error_grace.
            in_error_detail = false;
            effective_deadline = deadline;
        }
        let silent_for = last_sign.elapsed();
        if silent_for >= effective_deadline {
            return silent_for;
        }
    }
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

/// Engine auto-retries allowed per `(quark, assignment)`.
const MAX_TURN_AUTO_RETRIES: usize = 2;

/// Bounded crash recoveries allowed per `(orchestrator, assignment)` when an
/// orchestrator turn fails with [`crate::adapter::cli::TurnFailureClass::Unknown`].
const MAX_ORCHESTRATOR_RECOVERY_RETRIES: usize = 1;

/// A retried attempt that fails again with the SAME normalized reason inside this
/// window is deterministic, not transient: retrying it again only burns another
/// session and floods the field. Widened to 180s to span `agy`'s internal 45–90s
/// retry backoff so slow identical `503`/stream failures still abort via
/// [`AutoRetryDecision::RapidIdentical`]. Genuine stalls take longer than 180s
/// (or hit a different reason), so they stay retryable.
const IDENTICAL_FAILURE_WINDOW: std::time::Duration = std::time::Duration::from_secs(180);

fn is_stream_error_steps(err_str: &str) -> bool {
    err_str
        .to_ascii_lowercase()
        .contains("quark stream failed with error steps")
}

/// Whether a failed turn is eligible for standard engine auto-retry.
///
/// Worktree-backed turns and orchestrator turns (even without a git tree) retry
/// `TurnTimeout` (`agy --print-timeout` / `DEADLINE_EXCEEDED`), `TransientRetryable`,
/// and unrecognized `"quark stream failed with error steps"` envelopes, while
/// excluding `HardQuota`, `ModelCapacity`, and explicit non-timeout `NonRetryable`.
fn should_auto_retry_turn_error(has_tree: bool, is_orchestrator: bool, err_str: &str) -> bool {
    if !(has_tree || is_orchestrator) {
        return false;
    }
    match crate::adapter::cli::classify_turn_failure(err_str) {
        crate::adapter::cli::TurnFailureClass::TurnTimeout
        | crate::adapter::cli::TurnFailureClass::TransientRetryable => true,
        crate::adapter::cli::TurnFailureClass::Unknown => is_stream_error_steps(err_str),
        crate::adapter::cli::TurnFailureClass::HardQuota(_)
        | crate::adapter::cli::TurnFailureClass::ModelCapacity
        | crate::adapter::cli::TurnFailureClass::NonRetryable => false,
    }
}

/// Context carried across an engine auto-retry or orchestrator crash recovery
/// until the retry dispatch commits to spawning a turn.
#[derive(Debug, Clone)]
struct ErrorRecoveryContext {
    err_summary: String,
    attempt: usize,
    max_attempts: usize,
    is_timeout: bool,
}

/// Auto-retry bookkeeping for one `(quark, assignment)`.
#[derive(Debug, Default)]
struct AutoRetryState {
    attempts: usize,
    last_failure: Option<(String, std::time::Instant)>,
}

#[derive(Debug, PartialEq, Eq)]
enum AutoRetryDecision {
    /// Retry; carries the 1-based attempt number.
    Retry(usize),
    /// [`MAX_TURN_AUTO_RETRIES`] already spent.
    Exhausted,
    /// Same reason as the previous failure, inside [`IDENTICAL_FAILURE_WINDOW`].
    RapidIdentical,
}

/// Whether `bytes[i..]` begins a canonical 36-byte UUID (`8-4-4-4-12` hex) on token boundaries.
fn is_uuid_at(bytes: &[u8], i: usize) -> bool {
    if i + 36 > bytes.len() {
        return false;
    }
    if i > 0 && bytes[i - 1].is_ascii_alphanumeric() {
        return false;
    }
    if i + 36 < bytes.len() && bytes[i + 36].is_ascii_alphanumeric() {
        return false;
    }
    for (offset, &b) in bytes[i..i + 36].iter().enumerate() {
        if matches!(offset, 8 | 13 | 18 | 23) {
            if b != b'-' {
                return false;
            }
        } else if !b.is_ascii_hexdigit() {
            return false;
        }
    }
    true
}

/// If `bytes[i..]` begins a standalone hex token (`>= 8` hex chars containing at least one digit)
/// on alphanumeric boundaries, return its byte length.
fn hex_token_len_at(bytes: &[u8], i: usize) -> Option<usize> {
    if i > 0 && bytes[i - 1].is_ascii_alphanumeric() {
        return None;
    }
    let mut j = i;
    let mut has_digit = false;
    while j < bytes.len() && bytes[j].is_ascii_hexdigit() {
        if bytes[j].is_ascii_digit() {
            has_digit = true;
        }
        j += 1;
    }
    let len = j - i;
    if len >= 8 && has_digit && (j == bytes.len() || !bytes[j].is_ascii_alphanumeric()) {
        Some(len)
    } else {
        None
    }
}

/// An error's reason with its volatile parts (UUIDs, hex IDs, durations, counts) folded away,
/// so "silent for 183s" / "silent for 191s" and two `agy` `error_message` envelopes carrying
/// distinct `conversation_id` UUIDs compare equal.
fn normalize_retry_reason(err: &str) -> String {
    let mut folded = String::with_capacity(err.len().min(320));
    let bytes = err.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if is_uuid_at(bytes, i) {
            folded.push_str("<uuid>");
            i += 36;
        } else if let Some(len) = hex_token_len_at(bytes, i) {
            folded.push_str("<hex>");
            i += len;
        } else if let Some(ch) = err[i..].chars().next() {
            folded.push(ch);
            i += ch.len_utf8();
        } else {
            break;
        }
        if folded.len() >= 320 {
            break;
        }
    }

    let mut out = String::with_capacity(folded.len().min(256));
    let mut prev_digit = false;
    let mut prev_space = false;
    for ch in folded.chars().flat_map(char::to_lowercase) {
        if ch.is_ascii_digit() {
            if !prev_digit {
                out.push('#');
            }
            prev_digit = true;
            prev_space = false;
        } else if ch.is_whitespace() {
            if !prev_space {
                out.push(' ');
            }
            prev_space = true;
            prev_digit = false;
        } else {
            out.push(ch);
            prev_digit = false;
            prev_space = false;
        }
        if out.len() >= 256 {
            break;
        }
    }
    out.trim().to_string()
}

impl AutoRetryState {
    fn decide(&mut self, err: &str, now: std::time::Instant) -> AutoRetryDecision {
        self.decide_with_limit(err, now, MAX_TURN_AUTO_RETRIES)
    }

    fn decide_with_limit(
        &mut self,
        err: &str,
        now: std::time::Instant,
        max_attempts: usize,
    ) -> AutoRetryDecision {
        let reason = normalize_retry_reason(err);
        if self.attempts >= max_attempts {
            return AutoRetryDecision::Exhausted;
        }
        let rapid_identical = self.last_failure.as_ref().is_some_and(|(prev, at)| {
            *prev == reason && now.saturating_duration_since(*at) < IDENTICAL_FAILURE_WINDOW
        });
        if rapid_identical {
            return AutoRetryDecision::RapidIdentical;
        }
        self.attempts += 1;
        self.last_failure = Some((reason, now));
        AutoRetryDecision::Retry(self.attempts)
    }
}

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

fn format_cooldown_duration_label(secs: u64) -> String {
    let days = secs / 86_400;
    let hours = (secs % 86_400) / 3_600;
    let mins = (secs % 3_600) / 60;
    if days > 0 {
        match (hours, mins) {
            (0, 0) => format!("{days}d"),
            (h, 0) => format!("{days}d {h}h"),
            (0, m) => format!("{days}d {m}m"),
            (h, m) => format!("{days}d {h}h {m}m"),
        }
    } else if hours > 0 {
        if mins > 0 {
            format!("{hours}h {mins}m")
        } else {
            format!("{hours}h")
        }
    } else {
        format!("{}m", mins.max(1))
    }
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
            let ahead = crate::worktree::commits_ahead(&t.wt, &t.base).unwrap_or(0);
            if ahead > 0 {
                let sha = crate::worktree::head(&t.wt.path)
                    .map(|s| s.chars().take(8).collect::<String>())
                    .unwrap_or_else(|| "unknown".to_string());
                body.push_str(&format!(
                    "\n\nUnlanded commits: {ahead} commit(s) ahead of `{}` on branch `{}` (HEAD `{sha}`).",
                    t.base, t.wt.branch
                ));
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
        // Keyed by (seat, lane), not bare `QuarkId`: a seat with a chat lane can have
        // its `Work` and `Chat` slots in flight at once — that concurrency is Task 6's
        // whole point. Every non-orchestrator seat only ever inserts `Work`, so this is
        // byte-for-byte the old single-lane behaviour for every seat without a chat lane.
        let mut in_flight: HashSet<(QuarkId, Lane)> = HashSet::new();
        // The abort handle for each in-flight turn, so the human's force-restart
        // ([`Kind::Reboot`]) can kill a wedged quark's turn *now* instead of waiting
        // out the 30-minute deadline. Kept in lockstep with `in_flight`: inserted at
        // spawn, removed the instant a turn joins or is rebooted.
        let mut abort_handles: HashMap<(QuarkId, Lane), AbortHandle> = HashMap::new();
        // When a graceful cancel was requested for an in-flight turn, and when — so a
        // second poll tick does not re-request it (the point of the slot is ONE
        // cancel per interruption, not a cancel every 150ms until it resolves), and
        // so a request that never resolves can be bounded against `CANCEL_DEADLINE`
        // rather than left to wait out `TURN_DEADLINE`. Cleared wherever the matching
        // `in_flight` entry is: both `join_next` arms below, and the deadline
        // fallback itself.
        let mut cancel_requested: HashMap<(QuarkId, Lane), std::time::Instant> = HashMap::new();
        // How many events existed when each in-flight turn was dispatched — the
        // boundary `message_arrived_since` measures "new" against. Without it, a
        // turn's own dispatch record (`pending_targets` legitimately still calls it
        // pending every pass it runs) would look identical to a fresh interrupting
        // message. Kept in lockstep with `in_flight`, same as `cancel_requested`.
        let mut dispatched_at_len: HashMap<(QuarkId, Lane), usize> = HashMap::new();
        // Which assignment each in-flight turn was dispatched for, and the task text
        // it was carrying — so the CANCEL_DEADLINE fallback's `ground` call (Task 9,
        // Defect 2) can stamp `answers` on the abandoned turn's OWN assignment, not
        // leave it unstamped. An unstamped Ground falls into `has_answered`'s
        // "legacy: it spoke after the message" arm, which reads as answering EVERY
        // earlier unaddressed message — including the very message that caused the
        // interrupt, silently swallowing it. The task text rides along so an
        // abandoned turn's work can be handed to `interrupted_task` below instead of
        // dropped (Task 3 of `.hadron/docs/plans/2026-08-02-fonts-tools-
        // orchestrator.md`). Kept in lockstep with `in_flight`, same as
        // `cancel_requested`.
        let mut dispatched_assignment: HashMap<(QuarkId, Lane), Option<(ulid::Ulid, String)>> =
            HashMap::new();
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
        let mut gates: JoinSet<(
            QuarkId,
            Lane,
            TurnTree,
            Option<ulid::Ulid>,
            TurnOutcome,
            Option<(Vec<String>, String)>,
            super::merge::GateHeartbeat,
            anyhow::Result<super::merge::PreGateOutcome>,
        )> = JoinSet::new();
        let mut in_gate: HashSet<(QuarkId, Lane)> = HashSet::new();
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

                // The human's force-restart, serviced on the same re-read the poll
                // tick loops back to — so a *solo* wedged quark (nothing else pending,
                // `join_next` blocked forever on its hung turn) is still rescued: the
                // FIELD_POLL arm fires, we loop, re-read, and abort it here.
                let rebooted = self
                    .service_reboots(&events, &mut in_flight, &mut abort_handles)
                    .await?;
                // A force-restarted seat's turn is gone whether or not a cancel was
                // pending for it — drop the bookkeeping so it cannot outlive the
                // `in_flight` entry it described.
                for target in &rebooted {
                    in_gate.remove(&(target.clone(), Lane::Work));
                    in_gate.remove(&(target.clone(), Lane::Chat));
                    cancel_requested.remove(&(target.clone(), Lane::Work));
                    cancel_requested.remove(&(target.clone(), Lane::Chat));
                    dispatched_at_len.remove(&(target.clone(), Lane::Work));
                    dispatched_at_len.remove(&(target.clone(), Lane::Chat));
                    dispatched_assignment.remove(&(target.clone(), Lane::Work));
                    dispatched_assignment.remove(&(target.clone(), Lane::Chat));
                    mid_turn_dispatched.remove(target);
                    // A force-restart is a deliberate human reset of this quark; an
                    // interrupted task or recovery context queued up before it must
                    // not silently resurface on some unrelated later turn.
                    interrupted_task.remove(target);
                    error_recovery_context.remove(target);
                    turn_auto_retries.retain(|(id, _), _| id != target);
                    orchestrator_crash_retries.retain(|(id, _), _| id != target);
                }

                // Mid-turn live delegation: if an in-flight orchestrator streamed
                // line-leading `@<worker>` delegations in `activity.full` and has now
                // transitioned to tool execution (`Doing::Working`) without ending its
                // turn first, dispatch those workers immediately so they execute in
                // parallel rather than waiting out the orchestrator's tool steps.
                if let Some(orch_id) = self.orchestrator_id() {
                    if in_flight.iter().any(|(id, _)| id == &orch_id) {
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

                for (target, fallback_task) in pending {
                    // Resolved once, up front, so the in_flight check below and the
                    // worktree/branch logic further down (which used to call
                    // `driver_for` a second time) always agree on the same driver.
                    let mut driver =
                        self.driver_for(&events, &target, fallback_task.as_ref().map(|t| t.task.as_str()));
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
                        if in_flight.contains(&key) && !in_gate.contains(&key) {
                            if let Some(requested_at) = cancel_requested.get(&key).copied() {
                                // Already asked once — bound the wait. A transport
                                // that ignores `session/cancel` (or has none) must
                                // not wedge this seat for the message's sake; fall
                                // through to the same destructive abort-and-reset
                                // `service_reboots` already uses for a human force-
                                // restart, so the still-unanswered message gets a
                                // fresh turn on the next pass instead of waiting out
                                // `TURN_DEADLINE`.
                                if requested_at.elapsed() >= self.cancel_deadline {
                                    let abandoned = dispatched_assignment.get(&key).cloned().flatten();
                                    let abandoned_assignment = abandoned.as_ref().map(|(a, _)| *a);
                                    Self::abort_in_flight(&key, &mut in_flight, &mut abort_handles);
                                    cancel_requested.remove(&key);
                                    dispatched_at_len.remove(&key);
                                    dispatched_assignment.remove(&key);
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
                                let since = dispatched_at_len.get(&key).copied().unwrap_or(0);
                                // Fan-in guard: do not interrupt an in-flight orchestrator on an
                                // intermediate worker completion while sibling workers are still active
                                // in `in_flight` or `in_gate`. Human messages and worker questions /
                                // escalations (no commits / waiting on a decision) ALWAYS interrupt.
                                let defer_interrupt = self.is_orchestrator(&target)
                                    && has_active_sibling_workers(&in_flight, &in_gate, &target)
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
                                            cancel_requested.insert(key, std::time::Instant::now());
                                        } else {
                                            dispatched_at_len.insert(key, events.len());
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
                        &in_flight,
                        &in_gate,
                    ) || should_defer_orchestrator_on_broadcast(
                        self.is_orchestrator(&target),
                        &target,
                        &events,
                        driver.as_ref(),
                        &in_flight,
                        &in_gate,
                        &pending_enabled_workers,
                    ) {
                        continue;
                    }

                    if self.max_concurrent_turns.is_some_and(|cap| in_flight.len() >= cap) {
                        continue;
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

                    // Worktree discipline (on iff `with_git`): the quark works in its
                    // own checkout, on its own branch, and never in the human's tree.
                    let mut branch_assignment: Option<ulid::Ulid> = None;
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
                        // Exception: when resuming an interrupted turn (`resuming_interrupted`),
                        // the previous branch holds half-finished WIP commits from the turn we just
                        // interrupted. Running `merge_gate` on a half-finished branch would block
                        // the interrupting message for minutes and likely fail tests; instead,
                        // `provision_one` carries the WIP branch commits forward onto the new
                        // assignment branch and gates once when the resumed work completes.
                        let wt_dir = crate::worktree::trees_dir(&root).join(target.as_str());
                        if !resuming_interrupted && !resuming_error_recovery && wt_dir.exists() {
                            if let Some(old_branch) = crate::worktree::current_branch(&wt_dir) {
                                let new_branch = crate::worktree::branch_name(&target, &driver.assignment.to_string());
                                if old_branch != new_branch {
                                    let base = crate::worktree::default_branch(&root);
                                    let old_wt = crate::worktree::Worktree {
                                        quark: target.clone(),
                                        path: wt_dir.clone(),
                                        branch: old_branch.clone(),
                                    };
                                    if crate::worktree::commits_ahead(&old_wt, &base).unwrap_or(0) > 0 {
                                        let parsed_old = crate::worktree::parse_assignment_from_branch(&old_branch);
                                        if should_gate_superseded_branch(&events, &target, parsed_old) {
                                            let old_assignment = parsed_old.unwrap_or(driver.assignment);
                                            let old_turn_tree = TurnTree {
                                                head_before: crate::worktree::head(&wt_dir),
                                                wt: old_wt,
                                                base,
                                                assignment: old_assignment,
                                            };
                                            if self.merge.is_some() {
                                                self.append(Event::new(
                                                    Actor::Gluon,
                                                    None,
                                                    Kind::Message {
                                                        body: format!(
                                                            "gating `{old_branch}` (a previous assignment of `{}`) \
                                                             before its next turn — this can take minutes.",
                                                            target.as_str(),
                                                        ),
                                                    },
                                                ))
                                                .await?;
                                                match self.merge_gate(&target, &old_turn_tree).await {
                                                    Ok(true) => {
                                                        events = read_events(&self.field_path)?;
                                                        let has_pending_handback_or_waiting = events
                                                            .iter()
                                                            .rev()
                                                            .find_map(|e| {
                                                                if e.from == Actor::Quark(target.clone()) {
                                                                    if let Kind::Status { state } = &e.kind {
                                                                        return Some(*state == QuarkState::Waiting);
                                                                    }
                                                                }
                                                                if Self::is_gate_handback(e, &target, old_assignment) {
                                                                    return Some(true);
                                                                }
                                                                None
                                                            })
                                                            .unwrap_or(false);
                                                        if has_pending_handback_or_waiting {
                                                            spawned_any = true;
                                                            continue;
                                                        }
                                                        branch_assignment = Some(old_assignment);
                                                    }
                                                    Ok(false) => {
                                                        events = read_events(&self.field_path)?;
                                                    }
                                                    Err(e) => {
                                                        self.reroute_blocked_with_severity(
                                                            &target,
                                                            &format!(
                                                                "gating `{old_branch}` (a previous assignment of `{}`) failed: {e:#}",
                                                                target.as_str()
                                                            ),
                                                            hadron_lattice::Severity::Error,
                                                        )
                                                        .await?;
                                                        spawned_any = true;
                                                        continue;
                                                    }
                                                }
                                            }
                                        } else {
                                            let _ = crate::snapshot::git(&wt_dir, &["rebase", "--abort"]);
                                            if crate::worktree::is_dirty(&wt_dir).unwrap_or(false) {
                                                let msg = format!(
                                                    "{}: WIP snapshot before archiving superseded branch {}",
                                                    target.as_str(),
                                                    old_branch
                                                );
                                                let _ = crate::worktree::commit_turn(&old_wt, &msg);
                                            }
                                            if crate::worktree::detach_at_base(&old_wt, &base).is_ok() {
                                                let _ = crate::worktree::archive_and_prune_branch(&root, &old_branch);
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
                        // when multiple quarks are active concurrently, avoiding 4xN git spawns on solo turns).
                        if in_flight.len() + provisioned.len() > 1 {
                            let root_for_conflicts = root.clone();
                            if let Ok(Ok(conflicts)) = tokio::task::spawn_blocking(move || {
                                let root_obj = hadron_forge::file::Root::new(root_for_conflicts);
                                hadron_forge::peers::detect_cross_worktree_conflicts(&root_obj)
                            })
                            .await
                            {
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
                        }
                        let locks_path = root.join(".hadron").join("locks.json");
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
                    dispatched_at_len.insert((target.clone(), lane), events.len());
                    dispatched_assignment.insert(
                        (target.clone(), lane),
                        driver.as_ref().map(|d| (d.assignment, d.task.clone())),
                    );
                    abort_handles.insert((target.clone(), lane), abort);
                    // Consumed here, not at the merge point above: this is the first
                    // moment a dispatch for `target` is actually committed to (the
                    // turn is spawned, `in_flight` is about to gain the key) rather
                    // than merely attempted — a target that fell through the merge
                    // but then hit an unrelated gate (exclusivity, energy, disabled)
                    // this same pass must keep its interrupted task for the next one.
                    interrupted_task.remove(&target);
                    error_recovery_context.remove(&target);
                    in_flight.insert((target, lane));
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
                Gate(
                    Result<
                        (
                            QuarkId,
                            Lane,
                            TurnTree,
                            Option<ulid::Ulid>,
                            TurnOutcome,
                            Option<(Vec<String>, String)>,
                            super::merge::GateHeartbeat,
                            anyhow::Result<super::merge::PreGateOutcome>,
                        ),
                        tokio::task::JoinError,
                    >,
                ),
                Tick,
            }

            let step = tokio::select! {
                Some(joined) = turns.join_next(), if !turns.is_empty() => StepEvent::Turn(joined),
                Some(gated) = gates.join_next(), if !gates.is_empty() => StepEvent::Gate(gated),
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
                        abort_handles.remove(&(target.clone(), lane));
                        cancel_requested.remove(&(target.clone(), lane));
                        dispatched_at_len.remove(&(target.clone(), lane));
                        turn_auto_retries.remove(&(target.clone(), assignment));
                        orchestrator_crash_retries.remove(&(target.clone(), assignment));
                        error_recovery_context.remove(&target);
                        let dispatched = dispatched_assignment.remove(&(target.clone(), lane)).flatten();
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
                                in_gate.insert(key.clone());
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
                                    (
                                        target,
                                        lane,
                                        t,
                                        assignment,
                                        outcome,
                                        edit_info,
                                        heartbeat,
                                        pre_res,
                                    )
                                });
                                abort_handles.insert(key, gate_abort);
                            }
                            Ok(None) => {
                                in_flight.remove(&(target.clone(), lane));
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
                                in_flight.remove(&(target.clone(), lane));
                                mid_turn_dispatched.remove(&target);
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
                        abort_handles.remove(&(target.clone(), lane));
                        cancel_requested.remove(&(target.clone(), lane));
                        dispatched_at_len.remove(&(target.clone(), lane));
                        dispatched_assignment.remove(&(target.clone(), lane));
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
                                if let Some(t) = tree.as_ref() {
                                    let _ = crate::worktree::checkpoint_atomic_step(
                                        &t.wt.path,
                                        &target,
                                        &format!(
                                            "WIP checkpoint before auto-retry {attempt_num}/{MAX_TURN_AUTO_RETRIES}"
                                        ),
                                    );
                                }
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
                                        "Orchestrator `{}` hit a {kind_label} ({}); worktree checkpointed, session reset, and auto-retrying assignment (orchestrator recovery {attempt_num}/{MAX_TURN_AUTO_RETRIES})…",
                                        target.as_str(),
                                        super::quote_paths(&err_str),
                                    )
                                } else {
                                    format!(
                                        "Quark `{}` hit a {kind_label} ({}); worktree checkpointed, session reset, and auto-retrying assignment (attempt {attempt_num}/{MAX_TURN_AUTO_RETRIES})…",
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
                                if let Some(t) = tree.as_ref() {
                                    let _ = crate::worktree::checkpoint_atomic_step(
                                        &t.wt.path,
                                        &target,
                                        &format!(
                                            "WIP checkpoint before orchestrator crash recovery {attempt_num}/{MAX_ORCHESTRATOR_RECOVERY_RETRIES}"
                                        ),
                                    );
                                }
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
                                    "Orchestrator `{}` crashed unexpectedly ({}); worktree checkpointed, session reset, and recovering assignment (orchestrator recovery {attempt_num}/{MAX_ORCHESTRATOR_RECOVERY_RETRIES})…",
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
                        if let Some(t) = tree.as_ref() {
                            let _ = crate::worktree::checkpoint_atomic_step(
                                &t.wt.path,
                                &target,
                                "WIP checkpoint before turn error",
                            );
                        }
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
                        // A panicking turn: we cannot tell which quark it was from the
                        // JoinError alone, so ground every quark still in flight rather than
                        // strand one Excited, and abort.
                        abort_handles.clear();
                        in_gate.clear();
                        cancel_requested.clear();
                        dispatched_at_len.clear();
                        dispatched_assignment.clear();
                        for (target, _lane) in std::mem::take(&mut in_flight) {
                            let _ = self
                                .append(Event::new(
                                    Actor::Quark(target),
                                    None,
                                    Kind::Status { state: QuarkState::Error },
                                ))
                                .await;
                        }
                        let orchestrator = self.roster.iter().find(|c| c.flavor == Flavor::Orchestrator);
                        let panic_msg = match orchestrator {
                            Some(_orch) => format!(
                                "@{} A quark turn panicked: {join_err}",
                                crate::router::ORCHESTRATOR_ALIAS
                            ),
                            None => format!("A quark turn panicked: {join_err}"),
                        };
                        let _ = self
                            .append(Event::new(Actor::Gluon, None, Kind::Message { body: panic_msg }).with_severity(hadron_lattice::Severity::Error))
                            .await;
                        if first_err.is_none() {
                            first_err = Some(anyhow::anyhow!("a quark turn panicked: {join_err}"));
                        }
                    }
                },
                StepEvent::Gate(gated) => match gated {
                    Ok((target, lane, t, assignment, outcome, edit_info, heartbeat, pre_res)) => {
                        let key = (target.clone(), lane);
                        in_flight.remove(&key);
                        in_gate.remove(&key);
                        abort_handles.remove(&key);
                        let already_dispatched =
                            mid_turn_dispatched.remove(&target).unwrap_or_default();
                        let rotate_session = should_rotate_session(&outcome.usage);
                        let rotation_gate_note = match &pre_res {
                            Ok(super::merge::PreGateOutcome::Ready { passed: false, tail, .. }) => {
                                Some(format!("merge gate FAILED: {tail}"))
                            }
                            Ok(super::merge::PreGateOutcome::Conflicted { err, .. }) => {
                                Some(format!("merge gate conflicted: {err}"))
                            }
                            Ok(super::merge::PreGateOutcome::AuditRejected { reason, .. }) => {
                                Some(format!("merge gate audit rejected: {reason}"))
                            }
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
                                    if first_err.is_none() {
                                        first_err = Some(err);
                                    }
                                }
                            }
                            Err(err) => {
                                drop(heartbeat);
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
                    Err(join_err) if join_err.is_cancelled() => {
                        continue;
                    }
                    Err(join_err) => {
                        abort_handles.clear();
                        in_gate.clear();
                        cancel_requested.clear();
                        dispatched_at_len.clear();
                        dispatched_assignment.clear();
                        for (target, _lane) in std::mem::take(&mut in_flight) {
                            let _ = self
                                .append(Event::new(
                                    Actor::Quark(target),
                                    None,
                                    Kind::Status { state: QuarkState::Error },
                                ))
                                .await;
                        }
                        let orchestrator = self.roster.iter().find(|c| c.flavor == Flavor::Orchestrator);
                        let panic_msg = match orchestrator {
                            Some(_orch) => format!(
                                "@{} A quark merge gate panicked: {join_err}",
                                crate::router::ORCHESTRATOR_ALIAS
                            ),
                            None => format!("A quark merge gate panicked: {join_err}"),
                        };
                        let _ = self
                            .append(Event::new(Actor::Gluon, None, Kind::Message { body: panic_msg }).with_severity(hadron_lattice::Severity::Error))
                            .await;
                        if first_err.is_none() {
                            first_err = Some(anyhow::anyhow!("a quark merge gate panicked: {join_err}"));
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

    /// Persist a compact one-shot [`hadron_lattice::quark_state::RotationHandoff`] right
    /// before rotating a quark's session at the 70% / 150k context threshold, so its next
    /// fresh session wakes warm with its active branch, modified files, task excerpt, and
    /// any recent gate failure.
    async fn persist_rotation_handoff(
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
        let handoff = hadron_lattice::quark_state::RotationHandoff {
            schema_version: hadron_lattice::quark_state::QUARK_STATE_SCHEMA_VERSION,
            quark: target.as_str().to_string(),
            branch,
            modified_files,
            last_task_excerpt,
            last_error_or_gate,
            scratchpad: None,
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

/// True when `@orchestrator` is pending on a non-conversational human `@team` broadcast
/// AND at least one enabled non-orchestrator worker is either already executing
/// (`in_flight` / `in_gate`) OR also pending on this tick.
///
/// Deferring `@orchestrator` until the worker broadcast wave settles avoids wasting an
/// initial orchestrator turn that immediately gets interrupted when workers report back.
/// Casual greetings (`@team goodnight`), direct `@orchestrator` tasks, and broadcasts with
/// zero enabled workers wake `@orchestrator` immediately.
pub(super) fn should_defer_orchestrator_on_broadcast(
    is_orchestrator: bool,
    orchestrator: &QuarkId,
    events: &[Event],
    driver: Option<&Driver>,
    in_flight: &HashSet<(QuarkId, Lane)>,
    in_gate: &HashSet<(QuarkId, Lane)>,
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
    has_pending_worker || has_active_sibling_workers(in_flight, in_gate, orchestrator)
}

/// True when `event` is a worker `Kind::Message` that is asking a question or escalating
/// for a decision (with no landed/committed files) rather than reporting completed work.
///
/// Shared between `defer_interrupt` and [`should_defer_orchestrator_fan_in`] so worker
/// escalations are never starved behind slow sibling workers (Rule 3).
pub(super) fn is_worker_escalation_or_question(event: &Event, orchestrator: &QuarkId) -> bool {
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
pub(super) fn has_active_sibling_workers(
    in_flight: &HashSet<(QuarkId, Lane)>,
    in_gate: &HashSet<(QuarkId, Lane)>,
    orchestrator: &QuarkId,
) -> bool {
    in_flight
        .iter()
        .chain(in_gate.iter())
        .any(|(id, _)| id != orchestrator)
}

/// True when the orchestrator should defer waking on an intermediate worker completion
/// because sibling workers are still executing in `in_flight` or `in_gate`.
/// Human prompts, Gluon system messages, and worker questions/escalations NEVER defer.
pub(super) fn should_defer_orchestrator_fan_in(
    is_orchestrator: bool,
    orchestrator: &QuarkId,
    events: &[Event],
    driver: Option<&Driver>,
    in_flight: &HashSet<(QuarkId, Lane)>,
    in_gate: &HashSet<(QuarkId, Lane)>,
) -> bool {
    if !is_orchestrator || !has_active_sibling_workers(in_flight, in_gate, orchestrator) {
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

#[cfg(test)]
mod tests {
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
        let in_gate: HashSet<(QuarkId, Lane)> = HashSet::new();

        // No sibling workers active -> never defer.
        assert!(!should_defer_orchestrator_fan_in(
            true, &orch, &events, Some(&worker_driver), &in_flight, &in_gate
        ));

        // Sibling worker w2 is still in flight -> defer worker reply, NEVER defer human reply.
        in_flight.insert((w2.clone(), Lane::Work));
        assert!(should_defer_orchestrator_fan_in(
            true, &orch, &events, Some(&worker_driver), &in_flight, &in_gate
        ));
        assert!(!should_defer_orchestrator_fan_in(
            true, &orch, &events, Some(&human_driver), &in_flight, &in_gate
        ));
        // Non-orchestrator target never defers.
        assert!(!should_defer_orchestrator_fan_in(
            false, &w1, &events, Some(&worker_driver), &in_flight, &in_gate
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
        let in_gate: HashSet<(QuarkId, Lane)> = HashSet::new();

        // Pending enabled worker on same tick -> defer orchestrator.
        assert!(should_defer_orchestrator_on_broadcast(
            true,
            &orch,
            &events,
            Some(&broadcast_driver),
            &in_flight,
            &in_gate,
            &[w1.clone()],
        ));
        // Casual greeting -> never defer.
        assert!(!should_defer_orchestrator_on_broadcast(
            true,
            &orch,
            &events,
            Some(&casual_driver),
            &in_flight,
            &in_gate,
            &[w1.clone()],
        ));
        // Direct orchestrator task -> never defer.
        assert!(!should_defer_orchestrator_on_broadcast(
            true,
            &orch,
            &events,
            Some(&direct_driver),
            &in_flight,
            &in_gate,
            &[w1.clone()],
        ));
        // Non-orchestrator worker on broadcast -> never defer.
        assert!(!should_defer_orchestrator_on_broadcast(
            false,
            &w1,
            &events,
            Some(&broadcast_driver),
            &in_flight,
            &in_gate,
            &[w1.clone()],
        ));
        // Zero pending/active workers -> wake orchestrator immediately.
        assert!(!should_defer_orchestrator_on_broadcast(
            true,
            &orch,
            &events,
            Some(&broadcast_driver),
            &in_flight,
            &in_gate,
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
            &in_gate,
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
        let in_gate: HashSet<(QuarkId, Lane)> = HashSet::new();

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
            &in_gate,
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
            &in_gate,
        ));

        // Normal completion alone with active sibling w2 still defers for fan-in.
        let comp_only_events = vec![completion_ev];
        assert!(should_defer_orchestrator_fan_in(
            true,
            &orch,
            &comp_only_events,
            Some(&comp_driver),
            &in_flight,
            &in_gate,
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
}
