//! Turn-join helpers: auto-retry bookkeeping and failure-notice formatting.

use super::*;

/// Engine auto-retries allowed per `(quark, assignment)`.
pub(super) const MAX_TURN_AUTO_RETRIES: usize = 2;

/// Bounded crash recoveries allowed per `(orchestrator, assignment)` when an
/// orchestrator turn fails with [`crate::adapter::cli::TurnFailureClass::Unknown`].
pub(super) const MAX_ORCHESTRATOR_RECOVERY_RETRIES: usize = 1;

/// A retried attempt that fails again with the SAME normalized reason inside this
/// window is deterministic, not transient: retrying it again only burns another
/// session and floods the field. Widened to 180s to span `agy`'s internal 45–90s
/// retry backoff so slow identical `503`/stream failures still abort via
/// [`AutoRetryDecision::RapidIdentical`]. Genuine stalls take longer than 180s
/// (or hit a different reason), so they stay retryable.
pub(super) const IDENTICAL_FAILURE_WINDOW: std::time::Duration = std::time::Duration::from_secs(180);

pub(super) fn is_stream_error_steps(err_str: &str) -> bool {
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
pub(super) fn should_auto_retry_turn_error(has_tree: bool, is_orchestrator: bool, err_str: &str) -> bool {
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
pub(super) struct ErrorRecoveryContext {
    pub(super) err_summary: String,
    pub(super) attempt: usize,
    pub(super) max_attempts: usize,
    pub(super) is_timeout: bool,
}

/// Auto-retry bookkeeping for one `(quark, assignment)`.
#[derive(Debug, Default)]
pub(super) struct AutoRetryState {
    pub(super) attempts: usize,
    pub(super) last_failure: Option<(String, std::time::Instant)>,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum AutoRetryDecision {
    /// Retry; carries the 1-based attempt number.
    Retry(usize),
    /// [`MAX_TURN_AUTO_RETRIES`] already spent.
    Exhausted,
    /// Same reason as the previous failure, inside [`IDENTICAL_FAILURE_WINDOW`].
    RapidIdentical,
}

/// Whether `bytes[i..]` begins a canonical 36-byte UUID (`8-4-4-4-12` hex) on token boundaries.
pub(super) fn is_uuid_at(bytes: &[u8], i: usize) -> bool {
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
pub(super) fn hex_token_len_at(bytes: &[u8], i: usize) -> Option<usize> {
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
pub(super) fn normalize_retry_reason(err: &str) -> String {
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
    pub(super) fn decide(&mut self, err: &str, now: std::time::Instant) -> AutoRetryDecision {
        self.decide_with_limit(err, now, MAX_TURN_AUTO_RETRIES)
    }

    pub(super) fn decide_with_limit(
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

pub(super) fn format_cooldown_duration_label(secs: u64) -> String {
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

impl crate::engine::Engine {
    /// A turn or merge-gate task panicked. Its `JoinError` id names the one slot it
    /// ran for, so only that quark is removed from `in_flight` and marked `Error`;
    /// sibling turns keep running and report normally. If the id matches no slot
    /// (it should always match), fall back to erroring every in-flight quark rather
    /// than strand one `Excited`. Returns the error the run should surface.
    pub(super) async fn handle_task_panic(
        &self,
        in_flight: &mut InFlight,
        join_err: &tokio::task::JoinError,
        what: &str,
    ) -> anyhow::Error {
        let errored: Vec<QuarkId> = match in_flight.key_for_task(join_err.id()) {
            Some(key) => {
                in_flight.remove(&key);
                vec![key.0]
            }
            None => in_flight.drain_keys().into_iter().map(|(id, _)| id).collect(),
        };
        for target in &errored {
            let status = Event::new(Actor::Quark(target.clone()), None, Kind::Status { state: QuarkState::Error });
            if let Err(e) = self.append(status).await {
                term::warn(
                    Source::Gluon,
                    &format!("failed to append Error status for {} after a {what} panic: {e:#}", target.as_str()),
                );
            }
        }
        let who = errored.iter().map(|q| format!("`{}`", q.as_str())).collect::<Vec<_>>().join(", ");
        let detail = format!("A quark {what} panicked: {join_err} (errored: {who})");
        let body = if self.roster.iter().any(|c| c.flavor == Flavor::Orchestrator) {
            format!("@{} {detail}", crate::router::ORCHESTRATOR_ALIAS)
        } else {
            detail
        };
        let notice = Event::new(Actor::Gluon, None, Kind::Message { body }).with_severity(hadron_lattice::Severity::Error);
        if let Err(e) = self.append(notice).await {
            term::warn(Source::Gluon, &format!("failed to append {what} panic notice: {e:#}"));
        }
        anyhow::anyhow!("a quark {what} panicked: {join_err}")
    }
}

/// What a pre-retry / pre-error checkpoint actually did, phrased for a field notice.
/// Never claims a checkpoint that did not happen.
pub(super) fn checkpoint_phrase(result: Option<&anyhow::Result<Option<String>>>) -> String {
    match result {
        None => "no worktree to checkpoint".to_string(),
        Some(Ok(Some(_))) => "worktree checkpointed".to_string(),
        Some(Ok(None)) => "worktree clean (nothing to checkpoint)".to_string(),
        Some(Err(e)) => format!("worktree checkpoint FAILED ({e:#}; uncommitted changes left in place)"),
    }
}

/// Checkpoint `tree`'s worktree as `summary`, warning on failure, and return the
/// [`checkpoint_phrase`] a notice may truthfully use.
pub(super) fn checkpoint_before(tree: Option<&TurnTree>, target: &QuarkId, summary: &str) -> String {
    let result = tree.map(|t| crate::worktree::checkpoint_atomic_step(&t.wt.path, target, summary));
    if let Some(Err(e)) = &result {
        term::warn(
            Source::Gluon,
            &format!("{} failed to checkpoint its worktree ({summary}): {e:#}", target.as_str()),
        );
    }
    checkpoint_phrase(result.as_ref())
}

/// Snapshot a superseded branch's dirty worktree, detach it at `base`, and archive +
/// prune the branch. Stops at the first failure and says which step failed, so the
/// caller can warn instead of silently stranding the branch. A failed snapshot leaves
/// the tree dirty, and `detach_at_base` independently refuses a dirty tree — keep both.
pub(super) fn archive_superseded_branch(
    root: &std::path::Path,
    old_wt: &crate::worktree::Worktree,
    base: &str,
) -> anyhow::Result<String> {
    use anyhow::Context as _;
    if crate::worktree::is_dirty(&old_wt.path).context("checking worktree for uncommitted work")? {
        let msg = format!(
            "{}: WIP snapshot before archiving superseded branch {}",
            old_wt.quark.as_str(),
            old_wt.branch
        );
        crate::worktree::commit_turn(old_wt, &msg).context("WIP snapshot commit failed; work left uncommitted")?;
    }
    crate::worktree::detach_at_base(old_wt, base).context("detaching worktree failed")?;
    crate::worktree::archive_and_prune_branch(root, &old_wt.branch).context("archiving branch failed")
}
