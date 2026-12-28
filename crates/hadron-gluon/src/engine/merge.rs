
use serde::{Deserialize, Serialize};

use hadron_lattice::term::{self, Source};
use hadron_lattice::{
    Actor, Event, Kind, QuarkId, QuarkState,
};

use crate::field::read_events;

use super::*;

/// Does this text read like a turn that had to debug something?
///
/// The three markers are the vocabulary the nucleus lesson
/// `grepping-a-test-run-throws-away-the-only-diagnostic` already names: a panic line, a
/// failed test, or a rustc error code. Deliberately a dumb substring check — deciding
/// whether a lesson was *learned* is a model judgment, not something the engine can
/// observe, so this only spots the evidence and leaves the judgment to whoever reads it.
pub(super) fn looks_like_a_debugging_turn(text: &str) -> bool {
    text.contains("panicked") || text.contains("FAILED") || text.contains("error[E")
}

/// How far back the nudge looks for that evidence. The field is one long log, so this is
/// an approximation of "this turn" — generous enough to catch a debugging pass, short
/// enough that yesterday's red suite does not nag forever.
const NUDGE_LOOKBACK: usize = 20;

/// Opening sentence of the debugging-pass `/learn` nudge emitted upon landing a
/// branch whose turn history showed a red test / compiler error / panic. Used to
/// bound lookback so a single debugging pass never triggers repeat nudges on later
/// green merges or re-triggers itself on the distillation turn.
pub(super) const DEBUGGING_PASS_NUDGE_MARKER: &str =
    "This turn's transcript shows a debugging pass.";

/// Re-exported from `hadron_lattice` (SSOT) so `hadron-gluon` and `hadron-chamber`
/// share one definition of the merge-gate hand-back opening sentence.
pub(crate) use hadron_lattice::GATE_HANDBACK_MARKER;

/// How many repair turns ONE assignment gets before the gate stops handing the branch
/// back and asks a human instead. Each one costs a full test run plus a model turn, so
/// this is deliberately small: a branch that cannot heal itself in two passes is not
/// going to heal itself in five, and the loop is the expensive failure mode here.
const MAX_GATE_HANDBACKS: usize = 2;

/// Categorization of failure causes encountered at the merge gate.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum DiagnosticErrorKind {
    CompilerError,
    TestFailure,
    MergeConflict,
    UncommittedChanges,
    Unknown,
}

/// Classification of static diff-audit rejections at the pre-landing gate.
///
/// Separate from [`PreGateOutcome::Conflicted`] (rebase merge conflicts) so
/// engine receipts, telemetry, and `hadron-gluon eval` never conflate security/
/// invariant/project-rule blocks with git rebase conflicts (Standard Model Rule 8).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum AuditRejectionKind {
    RedTeam,
    InvariantLint,
    ProjectRule,
    Audit,
}

impl AuditRejectionKind {
    pub(super) fn from_reason(reason: &str) -> Self {
        if reason.contains("Merge gate rejected by RedTeamAuditor") {
            Self::RedTeam
        } else if reason.contains("Merge gate rejected by InvariantLinter") {
            Self::InvariantLint
        } else if reason.contains("Merge gate rejected by ProjectRules") {
            Self::ProjectRule
        } else {
            Self::Audit
        }
    }

    pub(super) fn gate_verdict(self) -> hadron_lattice::GateVerdict {
        let reason = match self {
            Self::RedTeam => "red-team",
            Self::InvariantLint => "invariant",
            Self::ProjectRule => "rule",
            Self::Audit => "audit",
        };
        hadron_lattice::GateVerdict::Rejected {
            reason: reason.to_string(),
        }
    }

    #[cfg(test)]
    pub(super) fn receipt_verdict(self) -> String {
        self.gate_verdict().display_label().into_owned()
    }
}

/// Outcome of the asynchronous pre-landing gate stages (`sync` + `audit` + `tests`),
/// executed off the main dispatch loop so sibling quarks and `@orchestrator`
/// remain responsive while a quark's test suite runs.
pub(super) enum PreGateOutcome {
    NoCommits,
    Conflicted {
        err: String,
        gate_secs: f64,
    },
    AuditRejected {
        kind: AuditRejectionKind,
        reason: String,
        gate_secs: f64,
    },
    Emptied {
        gate_secs: f64,
    },
    Ready {
        state: hadron_gatekeeper::BranchState,
        passed: bool,
        tail: String,
        /// Libtest tally over the FULL streamed output (or the cached run's). `None`
        /// when no lines were streamed (fast path, non-streaming runners), in which
        /// case baseline counts fall back to parsing `tail`.
        tally: Option<crate::merge::GateTestTally>,
        /// Non-blocking `Warn` project gate rule violations from `.hadron/rules.json`.
        rule_warnings: Vec<hadron_gatekeeper::InvariantViolation>,
        permit: Option<tokio::sync::OwnedSemaphorePermit>,
        gate_secs: f64,
    },
}

impl PreGateOutcome {
    /// Active pre-gate wall-clock duration in seconds (`None` when no commits ran the gate).
    pub(super) fn gate_secs(&self) -> Option<f64> {
        match self {
            Self::NoCommits => None,
            Self::Conflicted { gate_secs, .. }
            | Self::AuditRejected { gate_secs, .. }
            | Self::Emptied { gate_secs }
            | Self::Ready { gate_secs, .. } => Some(*gate_secs),
        }
    }
}

/// A specific diagnostic fault point extracted from compiler/test/git output.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiagnosticItem {
    pub kind: DiagnosticErrorKind,
    pub location: Option<String>,
    pub message: String,
    pub code_snippet: Option<String>,
}

/// Structured failure diagnostics providing root-cause analysis and remediation steps.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StructuredDiagnostics {
    pub primary_kind: DiagnosticErrorKind,
    pub items: Vec<DiagnosticItem>,
    pub summary: String,
    pub suggested_remediation: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub minimized_summary: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub synthesized_invariant: Option<hadron_gatekeeper::SynthesizedInvariant>,
}

fn is_cargo_summary_error_line(line: &str) -> bool {
    let trimmed = line.trim();
    if trimmed.contains("could not compile") {
        return true;
    }
    let Some(rest) = trimmed.strip_prefix("error:") else {
        return false;
    };
    let rest = rest.trim();
    rest.starts_with("test failed")
        || rest.starts_with("doctest failed")
        || rest.starts_with("bench failed")
        || rest.contains("target failed")
        || rest.contains("targets failed")
        || rest.starts_with("process didn't exit successfully")
}

/// Parse unstructured compiler, test, or rebase error logs into structured actionable diagnostics.
pub fn extract_structured_diagnostics(output: &str) -> StructuredDiagnostics {
    let mut items = Vec::new();
    let mut primary_kind = DiagnosticErrorKind::Unknown;

    let lines: Vec<&str> = output.lines().collect();
    let mut i = 0;

    while i < lines.len() {
        let line = lines[i];

        // 1. Rustc compiler error (excluding cargo runner summary lines such as `error: test failed`)
        if (line.contains("error[E") || line.starts_with("error:")) && !is_cargo_summary_error_line(line) {
            primary_kind = DiagnosticErrorKind::CompilerError;
            let msg = line.trim().to_string();
            let mut location = None;
            let mut snippet_lines = Vec::new();

            let mut j = i + 1;
            while j < lines.len() && j < i + 10 {
                let next_line = lines[j];
                if next_line.trim().starts_with("--> ") {
                    location = Some(next_line.trim().trim_start_matches("--> ").trim().to_string());
                } else if next_line.trim().starts_with('|') || next_line.trim().starts_with(":::") {
                    snippet_lines.push(next_line.to_string());
                } else if next_line.starts_with("error[E") || next_line.starts_with("error:") {
                    break;
                }
                j += 1;
            }

            let code_snippet = if snippet_lines.is_empty() {
                None
            } else {
                Some(snippet_lines.join("\n"))
            };

            items.push(DiagnosticItem {
                kind: DiagnosticErrorKind::CompilerError,
                location,
                message: msg,
                code_snippet,
            });
            i = j;
            continue;
        }

        // 2. Test assertion failure or panic
        if line.contains("panicked at") {
            if primary_kind == DiagnosticErrorKind::Unknown {
                primary_kind = DiagnosticErrorKind::TestFailure;
            }
            let msg = line.trim().to_string();
            let location = if let Some(idx) = line.find("panicked at") {
                let tail = line[idx + 11..].trim();
                let loc_cand = tail.split(['\'', '"', ',']).last().unwrap_or("").trim().trim_end_matches(':');
                if loc_cand.contains(".rs:") {
                    Some(loc_cand.to_string())
                } else {
                    None
                }
            } else {
                None
            };

            let mut snippet_lines = Vec::new();
            let mut j = i + 1;
            while j < lines.len() && j < i + 6 {
                let next_line = lines[j];
                if next_line.starts_with("test ") || next_line.starts_with("failures:") || next_line.starts_with("----") {
                    break;
                }
                snippet_lines.push(next_line.to_string());
                j += 1;
            }

            let full_msg = if snippet_lines.is_empty() {
                msg
            } else {
                format!("{}\n{}", msg, snippet_lines.join("\n"))
            };

            items.push(DiagnosticItem {
                kind: DiagnosticErrorKind::TestFailure,
                location,
                message: full_msg,
                code_snippet: None,
            });
            i = j;
            continue;
        }

        // 3. Merge conflict
        if (line.contains("CONFLICT") && line.contains("Merge conflict in"))
            || line.contains("AST block conflict detected")
        {
            primary_kind = DiagnosticErrorKind::MergeConflict;
            let file = line
                .split("Merge conflict in")
                .nth(1)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            items.push(DiagnosticItem {
                kind: DiagnosticErrorKind::MergeConflict,
                location: file,
                message: line.trim().to_string(),
                code_snippet: None,
            });
        }

        i += 1;
    }

    let mut minimized_summary = None;
    if output.contains("FAILED") || output.contains("---- ") || output.contains("error[E") {
        let (minimized_failures, minimized_md) = hadron_gatekeeper::TestFailureMinimizer::minimize(output);
        if !minimized_failures.is_empty() {
            if primary_kind == DiagnosticErrorKind::Unknown {
                primary_kind = DiagnosticErrorKind::TestFailure;
            }
            minimized_summary = Some(minimized_md.trim().to_string());
            for f in minimized_failures {
                if f.test_name.starts_with("error[E") && primary_kind == DiagnosticErrorKind::CompilerError {
                    continue;
                }
                let f_clean_loc = f.panic_location.trim().trim_end_matches(':');
                if !items.iter().any(|it| {
                    it.location.as_deref().unwrap_or("").trim_end_matches(':') == f_clean_loc
                        || it.message.contains(&f.test_name)
                }) {
                    items.push(DiagnosticItem {
                        kind: DiagnosticErrorKind::TestFailure,
                        location: Some(f_clean_loc.to_string()),
                        message: format!("{} (assertion: {})", f.test_name, f.assertion_diff),
                        code_snippet: None,
                    });
                }
            }
        } else if output.contains("FAILED") && primary_kind == DiagnosticErrorKind::Unknown {
            primary_kind = DiagnosticErrorKind::TestFailure;
        }
    }

    let invariant_category = match primary_kind {
        DiagnosticErrorKind::CompilerError => {
            if output.contains("cannot borrow")
                || output.contains("already borrowed")
                || output.contains("E0502")
                || output.contains("E0499")
                || output.contains("E0505")
            {
                Some(hadron_gatekeeper::InvariantCategory::BorrowChecker)
            } else {
                Some(hadron_gatekeeper::InvariantCategory::CompileError)
            }
        }
        DiagnosticErrorKind::TestFailure => Some(hadron_gatekeeper::InvariantCategory::TestFailure),
        DiagnosticErrorKind::MergeConflict => Some(hadron_gatekeeper::InvariantCategory::MergeConflict),
        DiagnosticErrorKind::UncommittedChanges | DiagnosticErrorKind::Unknown => None,
    };
    let synthesized_invariant =
        invariant_category.map(|cat| hadron_gatekeeper::synthesize_invariant(output, cat));

    let summary = match primary_kind {
        DiagnosticErrorKind::CompilerError => format!("Compilation failed with {} error(s)", items.len()),
        DiagnosticErrorKind::TestFailure => format!("Test suite failed with {} failure(s)", items.len()),
        DiagnosticErrorKind::MergeConflict => format!("Rebase merge conflict across {} file(s)", items.len()),
        DiagnosticErrorKind::UncommittedChanges => "Uncommitted changes detected in worktree".to_string(),
        DiagnosticErrorKind::Unknown => "Merge gate verification stopped".to_string(),
    };

    let suggested_remediation = match primary_kind {
        DiagnosticErrorKind::CompilerError => {
            "Fix compilation errors in the files listed above. Touch the crate entrypoint (src/lib.rs) and verify with `cargo check` before finishing turn.".to_string()
        }
        DiagnosticErrorKind::TestFailure => {
            "Fix failing tests and assertions listed above. Run `cargo test` locally in your worktree to verify pass before finishing turn.".to_string()
        }
        DiagnosticErrorKind::MergeConflict => {
            "Resolve git conflict markers (`<<<<<<<`, `=======`, `>>>>>>>`) in conflicting files and commit the resolution.".to_string()
        }
        DiagnosticErrorKind::UncommittedChanges => {
            "Commit or clean up untracked/unstaged changes in your worktree before resubmitting.".to_string()
        }
        DiagnosticErrorKind::Unknown => {
            "Inspect the error log output above, apply necessary fixes in your worktree, and verify tests pass.".to_string()
        }
    };

    StructuredDiagnostics {
        primary_kind,
        items,
        summary,
        suggested_remediation,
        minimized_summary,
        synthesized_invariant,
    }
}

/// Format structured diagnostics into a concise, actionable markdown section.
pub fn format_remediation_instructions(diag: &StructuredDiagnostics) -> String {
    let mut out = format!("### Remediation Guidance: {}\n\n", diag.summary);
    if !diag.items.is_empty() {
        out.push_str("**Specific Fault Points:**\n");
        for (idx, item) in diag.items.iter().enumerate() {
            let loc_str = item.location.as_deref().unwrap_or("unknown location");
            out.push_str(&format!(
                "{}. [{}] `{}`\n",
                idx + 1,
                loc_str,
                item.message.lines().next().unwrap_or("")
            ));
        }
        out.push('\n');
    }
    if let Some(ref min_md) = diag.minimized_summary {
        out.push_str(min_md);
        out.push_str("\n\n");
    }
    if let Some(ref inv) = diag.synthesized_invariant {
        out.push_str(&format!(
            "**Invariant Prevention Hint (`{}`):** {}\n",
            inv.slug, inv.description
        ));
        if let Some(how_line) = inv
            .rule_markdown
            .lines()
            .find(|l| l.starts_with("**How to apply:**"))
        {
            out.push_str(how_line);
            out.push('\n');
        }
        out.push('\n');
    }
    out.push_str(&format!("**Action Required:**\n{}\n", diag.suggested_remediation));
    out
}

/// Returns `true` for high-signal cargo test/compiler lines that should bypass
/// per-line stream throttling so test outcomes and failures are never dropped.
pub(super) fn is_priority_gate_line(line: &str) -> bool {
    if hadron_lattice::wire::parse_cargo_test_line(line).is_some() {
        return true;
    }
    let trimmed = line.trim();
    trimmed.starts_with("error[")
        || trimmed.starts_with("error:")
        || trimmed.contains("panicked at")
        || trimmed == "failures:"
}

/// Minimum spacing between non-priority verbose compiler/log lines forwarded from
/// the merge-gate test runner, preventing broadcast channel lag (`PUSH_CHANNEL_CAPACITY = 256`).
const GATE_STREAM_THROTTLE: std::time::Duration = std::time::Duration::from_millis(50);

/// Build a throttled [`crate::merge::GateLineSink`] bound to `dispatcher` for `quark`.
///
/// Priority test/error lines pass immediately; verbose non-priority lines are rate-limited
/// to at most once per [`GATE_STREAM_THROTTLE`]. Parses running pass/fail totals via
/// [`hadron_lattice::wire::parse_cargo_test_line`] (SSOT Rule 3) and broadcasts
/// [`hadron_lattice::wire::RpcPushEvent::GateOutput`].
/// Wrap `inner` (the optional RPC push sink) so every streamed gate line is also
/// folded into `tally` — the only place that sees the whole run, not the 4 KB tail.
fn tallying_gate_sink(
    tally: Arc<std::sync::Mutex<crate::merge::GateTestTally>>,
    inner: Option<crate::merge::GateLineSink>,
) -> crate::merge::GateLineSink {
    Arc::new(move |stream: &str, line: &str| {
        tally.lock().unwrap_or_else(|e| e.into_inner()).observe_line(line);
        if let Some(inner) = &inner {
            inner(stream, line);
        }
    })
}

pub(super) fn build_gate_line_sink(
    quark: String,
    dispatcher: Arc<crate::rpc_server::RpcDispatcher>,
) -> crate::merge::GateLineSink {
    use hadron_lattice::wire::{
        GateStream, GateTestEvent, GateTestOutcome, RpcPushEvent, parse_cargo_test_line,
    };

    let last_verbose_emit = std::sync::Mutex::new(Option::<std::time::Instant>::None);
    let running_counts = std::sync::Mutex::new((0usize, 0usize));

    Arc::new(move |stream: &str, line: &str| {
        let parsed = parse_cargo_test_line(line);
        let (passed, failed) = {
            let mut counts = running_counts
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if let Some(ref ev) = parsed {
                match ev {
                    GateTestEvent::Case { outcome, .. } => match outcome {
                        GateTestOutcome::Ok => counts.0 += 1,
                        GateTestOutcome::Failed => counts.1 += 1,
                        GateTestOutcome::Ignored => {}
                    },
                    GateTestEvent::Summary {
                        passed: p,
                        failed: f,
                        ..
                    } => {
                        counts.0 = counts.0.max(*p);
                        counts.1 = counts.1.max(*f);
                    }
                }
            }
            *counts
        };

        let priority = parsed.is_some() || is_priority_gate_line(line);
        if !priority {
            let mut guard = last_verbose_emit
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let now = std::time::Instant::now();
            if let Some(prev) = *guard {
                if now.duration_since(prev) < GATE_STREAM_THROTTLE {
                    return;
                }
            }
            *guard = Some(now);
        }

        let gate_stream = if stream.eq_ignore_ascii_case("stderr") {
            GateStream::Stderr
        } else {
            GateStream::Stdout
        };

        dispatcher.publish(RpcPushEvent::GateOutput {
            quark: quark.clone(),
            stream: gate_stream,
            line: line.to_string(),
            passed: Some(passed),
            failed: Some(failed),
        });
    })
}

/// Build a non-waking `Actor::Gluon` warning event (`to: None`, `Severity::Warning`) for a
/// non-fatal `.hadron/{gates,state,evidence}` I/O error so failures are visible in the field
/// rather than hidden in daemon stderr.
fn state_io_warning_event(msg: &str) -> Event {
    Event::new(
        Actor::Gluon,
        None,
        Kind::Message {
            body: format!("state-file warning: {msg}"),
        },
    )
    .with_severity(hadron_lattice::Severity::Warning)
}

/// Sync helper for non-async callers (such as `Engine::project`): logs to daemon stderr and
/// appends a non-waking `Actor::Gluon` warning event to `field_path`.
pub(super) fn warn_state_io_failure_sync(field_path: &std::path::Path, msg: &str) {
    term::warn(Source::Gluon, msg);
    let ev = state_io_warning_event(msg);
    if let Err(append_err) = hadron_lattice::io::append_event(field_path, &ev) {
        term::warn(
            Source::Gluon,
            &format!("failed to emit state-file warning to field: {append_err:#}"),
        );
    }
}

impl Engine {
    /// Emit a non-fatal state-file I/O warning to BOTH daemon stderr (`term::warn`) and the
    /// live field as a non-waking `Actor::Gluon` warning event (`to: None`, `Severity::Warning`)
    /// so quarks and humans can see state write/read failures instead of silent console logs.
    pub(super) async fn warn_state_io_failure(&self, msg: &str) {
        term::warn(Source::Gluon, msg);
        let ev = state_io_warning_event(msg);
        if let Err(append_err) = self.append(ev).await {
            term::warn(
                Source::Gluon,
                &format!("failed to emit state-file warning to field: {append_err:#}"),
            );
        }
    }
}

/// Persist the quark's latest terminal turn verdict to `<hadron_dir>/state/outcomes/<quark>.json`
/// so its next turn prompt surfaces what happened to its previous branch.
pub(super) async fn record_quark_turn_outcome(
    engine: &Engine,
    hadron_dir: &std::path::Path,
    target: &QuarkId,
    commit_sha: Option<&str>,
    branch: Option<&str>,
    verdict: hadron_lattice::quark_state::TurnVerdict,
    summary: &str,
) {
    let now_secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let record = hadron_lattice::quark_state::TurnOutcomeRecord {
        schema_version: hadron_lattice::quark_state::QUARK_STATE_SCHEMA_VERSION,
        quark: target.as_str().to_string(),
        commit_sha: commit_sha.map(str::to_string),
        branch: branch.map(str::to_string),
        verdict,
        summary: summary.to_string(),
        recorded_at_epoch_secs: now_secs,
    };
    if let Err(e) = hadron_lattice::quark_state::save_turn_outcome(hadron_dir, &record) {
        engine
            .warn_state_io_failure(&format!(
                "saving turn outcome for {} failed (non-fatal): {e}",
                target.as_str()
            ))
            .await;
    }
}

/// Baseline counts for a green gate run: the full-run streamed `tally` when one
/// saw a `test result:` line, else (fast path / non-streaming runner / old cache
/// entry) whatever the bounded `tail` holds.
fn gate_baseline_counts(
    tally: Option<&crate::merge::GateTestTally>,
    tail: &str,
) -> (Option<usize>, Option<usize>, Option<usize>, Vec<String>) {
    let tally = match tally {
        Some(t) if t.totals().is_some() => t.clone(),
        _ => crate::merge::GateTestTally::from_output(tail),
    };
    let totals = tally.totals();
    (
        totals.map(|t| t.passed),
        totals.map(|t| t.failed),
        totals.map(|t| t.ignored),
        tally.failures().to_vec(),
    )
}

/// Find the latest chat message authored by `target` for `assignment` to audit for
/// evidence claims. Prefers explicitly answered replies (`e.answers == Some(assignment)`)
/// and only falls back to unaddressed messages strictly after `assignment` (preventing
/// stale pre-assignment messages or concurrent-gate later unaddressed messages from
/// shadowing this turn's reply).
pub(super) fn find_turn_claim_message<'a>(
    events: &'a [Event],
    target: &QuarkId,
    assignment: ulid::Ulid,
) -> Option<&'a str> {
    if let Some(explicit) = events.iter().rev().find_map(|e| {
        if e.from == Actor::Quark(target.clone()) && e.answers == Some(assignment) {
            if let Kind::Message { body } = &e.kind {
                return Some(body.as_str());
            }
        }
        None
    }) {
        return Some(explicit);
    }
    let assign_idx = events.iter().position(|e| e.id == assignment);
    events.iter().enumerate().rev().find_map(|(idx, e)| {
        if e.from != Actor::Quark(target.clone()) || e.answers.is_some() {
            return None;
        }
        if assign_idx.map_or_else(|| e.id > assignment, |a_idx| idx > a_idx) {
            if let Kind::Message { body } = &e.kind {
                return Some(body.as_str());
            }
        }
        None
    })
}

/// Format non-blocking Rule 1 Liveness, Evidence Claim, and Project Gate Rule
/// advisories for a merge-gate run. Returns `None` when none found anything actionable.
pub(super) fn format_gate_advisory(
    quark: &str,
    liveness: Option<&hadron_gatekeeper::LivenessReport>,
    claim: Option<&hadron_gatekeeper::ClaimAuditReport>,
    project_rule_warnings: &[hadron_gatekeeper::InvariantViolation],
) -> Option<String> {
    let mut notes = Vec::new();
    if let Some(liv) = liveness {
        if !liv.unwired.is_empty() {
            const MAX_LISTED: usize = 8;
            let items: Vec<String> = liv
                .unwired
                .iter()
                .take(MAX_LISTED)
                .map(|u| {
                    let suffix = if u.reexport_only { " (re-exported only)" } else { "" };
                    format!("`{}` ({} at `{}:{}`){}", u.symbol, u.kind, u.file_path, u.line_number, suffix)
                })
                .collect();
            let extra = if liv.unwired.len() > MAX_LISTED {
                format!(" (+{} more)", liv.unwired.len() - MAX_LISTED)
            } else {
                String::new()
            };
            notes.push(format!(
                "- **Rule 1 Liveness Advisory**: {}/{} new `pub` symbol(s) have no detected production caller: {}{extra}.",
                liv.unwired.len(),
                liv.checked_symbols,
                items.join(", ")
            ));
        }
    }
    if let Some(clm) = claim {
        match clm.verdict {
            hadron_gatekeeper::ClaimVerdict::Contradicted => {
                notes.push(format!(
                    "- **Evidence Claim Advisory**: {} (non-blocking).",
                    clm.detail
                ));
            }
            hadron_gatekeeper::ClaimVerdict::StaleEvidence => {
                notes.push(format!(
                    "- **Evidence Claim Advisory (StaleEvidence)**: {} (non-blocking).",
                    clm.detail
                ));
            }
            hadron_gatekeeper::ClaimVerdict::Verified
            | hadron_gatekeeper::ClaimVerdict::Unverified => {}
        }
    }
    if !project_rule_warnings.is_empty() {
        const MAX_LISTED: usize = 8;
        let items: Vec<String> = project_rule_warnings
            .iter()
            .take(MAX_LISTED)
            .map(|w| {
                format!(
                    "`{}` at `{}:{}` ({})",
                    w.rule_name, w.file_path, w.line_number, w.snippet
                )
            })
            .collect();
        let extra = if project_rule_warnings.len() > MAX_LISTED {
            format!(" (+{} more)", project_rule_warnings.len() - MAX_LISTED)
        } else {
            String::new()
        };
        notes.push(format!(
            "- **Project Gate Rule Advisory** (non-blocking): {} warning(s): {}{extra}.",
            project_rule_warnings.len(),
            items.join("; ")
        ));
    }
    if notes.is_empty() {
        None
    } else {
        Some(format!(
            "Merge-gate advisory for `@{quark}`:\n{}",
            notes.join("\n")
        ))
    }
}

/// Read the worktree's `HEAD` commit author timestamp (Unix epoch seconds) via bounded `snapshot::git`.
/// Uses `%at` (author time) rather than `%ct` (committer time) so rebasing onto `main` at the merge
/// gate does not rewrite the timestamp and trigger false-positive `StaleEvidence` advisories.
fn head_commit_epoch_secs(wt_path: &std::path::Path) -> Option<u64> {
    crate::snapshot::git(wt_path, &["show", "-s", "--format=%at", "HEAD"])
        .ok()
        .and_then(|raw| raw.trim().parse::<u64>().ok())
}

/// Format an actionable remediation block when a failing merge gate (`tests_passed == false`)
/// saw a narrowed or filtered test claim (`NarrowedScope`) from `ClaimAuditor` against a
/// broader failing gate command. Returns `None` when no narrow-scope mismatch is present or
/// `gate_cmd` is empty.
pub(super) fn format_scope_mismatch_remediation(
    claim: Option<&hadron_gatekeeper::ClaimAuditReport>,
    gate_cmd: &str,
) -> Option<String> {
    use hadron_gatekeeper::NarrowedScope;

    let claim = claim?;
    let gate_cmd = gate_cmd.trim();
    if gate_cmd.is_empty() {
        return None;
    }
    let scope = claim.narrowed_scope?;
    let omission_reason = match scope {
        NarrowedScope::BinOnly => {
            "omits lib/doc/integration tests that may have failed at the merge gate"
        }
        NarrowedScope::LibOnly => {
            "omits doc/integration tests that may have failed at the merge gate"
        }
        NarrowedScope::TestTargetOnly => {
            "omits lib/bin/doc and other integration test targets that failed at the merge gate"
        }
        NarrowedScope::PositionalFilter => {
            "runs only a filtered subset of tests while the full suite failed at the merge gate"
        }
        NarrowedScope::NoFailFast => {
            "uses non-gate `--no-fail-fast` execution instead of the exact merge-gate command"
        }
    };
    let claimed_suffix = claim
        .claimed_command
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|cmd| format!(" (`{cmd}`)"))
        .unwrap_or_default();
    Some(format!(
        "### Test Scope Mismatch (Action Required)\n\
         Your previous verification ran a {} command{claimed_suffix}, which {omission_reason}.\n\
         - **Mismatch**: {}\n\
         - **Run the exact full gate command before ending your turn**: `{gate_cmd}`",
        scope.label(),
        claim.detail
    ))
}

impl super::Engine {
    /// Whether `e` is a merge-gate hand-back already issued to `target` for `assignment`.
    pub(super) fn is_gate_handback(e: &Event, target: &QuarkId, assignment: ulid::Ulid) -> bool {
        e.from == Actor::Gluon
            && e.to.as_ref() == Some(target)
            && e.answers == Some(assignment)
            && matches!(&e.kind, Kind::Message { body } if body.contains(GATE_HANDBACK_MARKER))
    }

    /// Stop the merge, but let the quark keep working on it.
    ///
    /// The gate refuses for two very different kinds of reason, and they need two very
    /// different routes:
    ///
    /// - Something wrong INSIDE the quark's own worktree — a rebase that conflicts, a
    ///   block conflict, red tests, uncommitted work. The quark is the only party that
    ///   can fix it, it is sitting in the tree that needs fixing, and asking a human is
    ///   just latency. That is this function.
    /// - Something wrong in the TARGET checkout — `git merge --ff-only` refusing because
    ///   the human's tree has uncommitted changes to a file the branch rewrites. The
    ///   quark cannot fix that, and must not try: it works in the human's own checkout
    ///   (see the `live-swarm-shares-the-checkout` hazard), so a quark told "fix the
    ///   merge" would `stash`/`add` work the human never committed. Those stay on
    ///   [`reroute_blocked_with_severity`], addressed to the human/orchestrator.
    ///
    /// The shape here is the merge refusal's, not a new mechanism: the finished turn
    /// still ends on a terminal `Blocked` — appended FIRST, so nothing dangles and so
    /// `next_pending` reads the hand-back below as unanswered rather than as already
    /// completed — and the hand-back is then an ordinary addressed `Message`, which the
    /// existing dispatch loop picks up with no new wiring.
    ///
    /// It is stamped `answers = assignment`, which is what keeps the quark on its OWN
    /// branch (see [`Engine::continued_assignment`]). Without that the re-excited quark
    /// resolves a fresh assignment ULID, `worktree::ensure` cuts a new branch off `base`,
    /// and the failed branch is left behind for `run.rs`'s superseded-branch check to
    /// re-gate and re-fail on every pass — the quark frozen forever, which is exactly
    /// the bug this exists to fix.
    ///
    /// Bounded by [`MAX_GATE_HANDBACKS`] per assignment: a branch that will not heal
    /// escalates to a human rather than burning a test run and a turn per pass.
    pub(super) async fn hand_back_to_quark(
        &self,
        target: &QuarkId,
        assignment: ulid::Ulid,
        why: &str,
        extra_remediation: Option<&str>,
    ) -> anyhow::Result<()> {
        // Re-read rather than take the caller's snapshot: the gate's test run takes
        // minutes, and a concurrent sibling may have moved the field since.
        let events = read_events(&self.field_path)?;
        let prior = events
            .iter()
            .filter(|e| Self::is_gate_handback(e, target, assignment))
            .count();

        let extra_section = extra_remediation
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| format!("\n\n{s}"))
            .unwrap_or_default();

        if prior >= MAX_GATE_HANDBACKS {
            return self
                .reroute_blocked_with_severity(
                    target,
                    &format!(
                        "{why}{extra_section}\n\n`@{}` has already had {prior} repair turn(s) on this branch and it \
                         still cannot land, so the gate is escalating rather than spending another. \
                         The branch is preserved — it needs a human.",
                        target.as_str()
                    ),
                    hadron_lattice::Severity::Error,
                )
                .await;
        }

        self.park_blocked(target).await?;
        let quoted_why = super::quote_paths(why);
        let diag = extract_structured_diagnostics(why);
        let remediation_section = if diag.primary_kind != DiagnosticErrorKind::Unknown {
            format!("\n\n{}", format_remediation_instructions(&diag))
        } else {
            String::new()
        };

        let id_str = if self.is_orchestrator(target) {
            crate::router::ORCHESTRATOR_ALIAS
        } else {
            target.as_str()
        };

        self.append(
            Event::new(
                Actor::Gluon,
                Some(target.clone()),
                Kind::Message {
                    body: format!(
                        "@{id} {GATE_HANDBACK_MARKER} Nothing was merged and nothing was lost.\n\n\
                         {quoted_why}{remediation_section}{extra_section}\n\n\
                         You are still on your own branch in your own worktree — fix it THERE and \
                         end your turn as you normally would; the gate retries the merge on its own. \
                         Do not touch the main checkout, and do not start new work until this lands. \
                         If you cannot fix it, say so and hand back to a human rather than forcing it.",
                        id = id_str,
                    ),
                },
            )
            .with_severity(hadron_lattice::Severity::Error)
            .with_answers(assignment),
        )
        .await
    }

    /// The merge gate, fired when an assignment completes. Returns `true` if it parked
    /// the quark (Waiting on a human, or Blocked on red tests), in which case the
    /// caller must NOT append `Ground`.
    ///
    /// **Wraps [`Engine::merge_gate_body`] with a live heartbeat.** Both call sites
    /// (`run.rs` and `turn.rs::finish_turn`) go through this one function, so the
    /// heartbeat can't drift between them — see the Flight Recorder plan's Task A1.
    /// The `_heartbeat` guard's `Drop` clears the gate's `live/gates/` file and aborts
    /// the republishing task on EVERY exit path of the body below, including the `?`
    /// early-returns and the error path — there is no explicit cleanup call to forget.
    pub(super) async fn merge_gate(&self, target: &QuarkId, t: &TurnTree) -> anyhow::Result<bool> {
        let heartbeat = self.start_gate_heartbeat(target, &t.wt.branch);
        self.merge_gate_body(target, t, None, &heartbeat).await
    }

    /// Execute the slow pre-landing gate stages (`sync` + `runner.tests`) inside a
    /// concurrent `gates` task so `run_until_quiesce` can continue polling the field
    /// and dispatching sibling quarks while `cargo test` runs on `t.wt`.
    ///
    /// Acquires `gate_semaphore` before `sync` + `tests` and holds the permit in
    /// [`PreGateOutcome::Ready`] until `merge_gate_body` finishes landing onto `base`.
    /// That guarantees 50+ concurrent finishing branches queue cleanly without
    /// stampeding `.cargo-lock`, `GATE_TEST_DEADLINE` only measures active test
    /// execution (never queue wait), and each branch rebases onto the true latest
    /// `base` (including earlier siblings that just landed) right before testing.
    pub(super) async fn run_pre_gate(
        runner: Arc<dyn crate::merge::MergeRunner>,
        t: &TurnTree,
        heartbeat: &GateHeartbeat,
        shadow_gate: &tokio::sync::Mutex<crate::engine::shadow_gate::ShadowGate>,
        gate_semaphore: &Arc<tokio::sync::Semaphore>,
        fast_path_docs_only: bool,
        rpc_dispatcher: Option<Arc<crate::rpc_server::RpcDispatcher>>,
    ) -> anyhow::Result<PreGateOutcome> {
        use hadron_gatekeeper::BranchState;
        let initial_commits = crate::worktree::commits_ahead(&t.wt, &t.base)?;
        if initial_commits == 0 {
            return Ok(PreGateOutcome::NoCommits);
        }

        if gate_semaphore.available_permits() == 0 {
            heartbeat.set_stage("queued for merge gate");
        }
        let permit = gate_semaphore.clone().acquire_owned().await.ok();

        let state = BranchState {
            commits: crate::worktree::commits_ahead(&t.wt, &t.base)?,
            dirty: crate::worktree::is_dirty(&t.wt.path)?,
            is_default_branch: t.wt.branch == t.base,
        };
        if state.commits == 0 {
            return Ok(PreGateOutcome::NoCommits);
        }
        let gate_started = std::time::Instant::now();
        let elapsed_secs = || {
            (gate_started.elapsed().as_secs_f64() * 1000.0).round() / 1000.0
        };

        let state = if state.dirty {
            state
        } else {
            heartbeat.set_stage(&format!("syncing branch onto {}", t.base));
            let rebase_started = std::time::Instant::now();
            let runner_sync = Arc::clone(&runner);
            let wt_sync = t.wt.clone();
            let base_sync = t.base.clone();
            let synced = tokio::task::spawn_blocking(move || runner_sync.sync(&wt_sync, &base_sync))
                .await
                .unwrap_or_else(|e| crate::merge::Synced::Conflicted(format!("sync task panicked: {e}")));
            heartbeat.record_rebase_ms(rebase_started.elapsed().as_millis() as u64);
            match synced {
                crate::merge::Synced::Conflicted(err) => {
                    return Ok(PreGateOutcome::Conflicted {
                        err,
                        gate_secs: elapsed_secs(),
                    });
                }
                crate::merge::Synced::AlreadyCurrent => state,
                crate::merge::Synced::Rebased => BranchState {
                    commits: crate::worktree::commits_ahead(&t.wt, &t.base)?,
                    ..state
                },
            }
        };
        if state.commits == 0 {
            return Ok(PreGateOutcome::Emptied {
                gate_secs: elapsed_secs(),
            });
        }

        // Fail fast: the static diff audit takes milliseconds, the suite takes minutes.
        // `land` audits again (Rule 4) in case `base` moves before landing.
        heartbeat.set_stage("auditing branch diff");
        let audit_started = std::time::Instant::now();
        let audit_path = t.wt.path.clone();
        let audit_base = t.base.clone();
        let audit_branch = t.wt.branch.clone();
        let audit_result = tokio::task::spawn_blocking(move || {
            crate::merge::audit_branch_diff(&audit_path, &audit_base, &audit_branch)
        })
        .await
        .unwrap_or_else(|e| crate::merge::DiffAudit::Unavailable(format!("audit task panicked: {e}")));
        heartbeat.record_audit_ms(audit_started.elapsed().as_millis() as u64);
        let rule_warnings = match audit_result {
            crate::merge::DiffAudit::Clean => Vec::new(),
            crate::merge::DiffAudit::CleanWithWarnings(warnings) => warnings,
            other => {
                if let Some(reason) = other.rejection() {
                    let kind = AuditRejectionKind::from_reason(&reason);
                    return Ok(PreGateOutcome::AuditRejected {
                        kind,
                        reason,
                        gate_secs: elapsed_secs(),
                    });
                }
                Vec::new()
            }
        };

        let (_, _, affected_scope) = crate::merge::detect_affected_runner_with_scope(&t.wt.path, &t.base);
        heartbeat.record_scope(affected_scope.compact_label());

        let head_sha = crate::worktree::head(&t.wt.path).unwrap_or_default();
        let cached_result = {
            let gate = shadow_gate.lock().await;
            gate.get_speculative_result(&t.wt.branch, &head_sha).cloned()
        };

        // Defence in depth (Rule 4): only short-circuit on cached green results (`spec.passed`).
        let (passed, tail, tally) = if let Some(spec) = cached_result.filter(|s| s.passed) {
            heartbeat.set_stage("using cached speculative test result");
            heartbeat.record_test_ms(0);
            heartbeat.record_scope("cached".to_string());
            (spec.passed, spec.tail, spec.tally)
        } else if fast_path_docs_only
            && matches!(
                crate::worktree::changed_files(&t.wt.path, &t.base),
                Ok(ref files) if crate::engine::shadow_gate::ShadowGate::is_docs_or_asset_only_paths(files)
            )
        {
            heartbeat.set_stage("fast-path: docs/asset verification");
            heartbeat.record_test_ms(0);
            heartbeat.record_scope("docs-fast-path".to_string());
            (
                true,
                "fast-path: documentation/asset-only changes verified without full test suite"
                    .to_string(),
                None,
            )
        } else {
            heartbeat.set_stage("running test suite");
            let rpc_sink = rpc_dispatcher
                .as_ref()
                .map(|disp| build_gate_line_sink(t.wt.quark.as_str().to_string(), Arc::clone(disp)));
            let streamed = Arc::new(std::sync::Mutex::new(crate::merge::GateTestTally::default()));
            let sink = tallying_gate_sink(Arc::clone(&streamed), rpc_sink);
            let test_started = std::time::Instant::now();
            let (passed, tail) = runner.tests_streaming(&t.wt, Some(sink)).await?;
            heartbeat.record_test_ms(test_started.elapsed().as_millis() as u64);
            let tally = Some(streamed.lock().unwrap_or_else(|e| e.into_inner()).clone())
                .filter(|t| t.totals().is_some());
            if let Some(ref disp) = rpc_dispatcher {
                disp.publish(hadron_lattice::wire::RpcPushEvent::GateUpdated {
                    quark: t.wt.quark.as_str().to_string(),
                    passed: Some(passed),
                });
            }
            let mut gate = shadow_gate.lock().await;
            gate.record_speculative_result(&t.wt.branch, &head_sha, passed, &tail, tally.clone());
            (passed, tail, tally)
        };

        Ok(PreGateOutcome::Ready {
            state,
            passed,
            tail,
            tally,
            rule_warnings,
            permit,
            gate_secs: elapsed_secs(),
        })
    }

    /// The decision + effects the gate actually performs. See [`Engine::merge_gate`]
    /// for the heartbeat wrapper every caller goes through instead of this directly.
    ///
    /// The DECISION is pure and lives in `hadron-gatekeeper` (that crate is
    /// side-effect-free by contract). Only the EFFECTS — `cargo test`, `git merge` —
    /// live here, behind the [`MergeRunner`](crate::merge::MergeRunner) seam.
    ///
    /// Human approval reuses the EXISTING permission channel: a `PermissionReq` from
    /// the quark, surfaced by `gatekeeper::pending_permission`, rendered by the chamber
    /// the human already has, answered by the same `PermissionGrant`. No second
    /// approval mechanism.
    pub(super) async fn merge_gate_body(
        &self,
        target: &QuarkId,
        t: &TurnTree,
        pre_gate: Option<PreGateOutcome>,
        heartbeat: &GateHeartbeat,
    ) -> anyhow::Result<bool> {
        use hadron_gatekeeper::{BlockReason, MergeVerdict};
        let Some(runner) = &self.merge else { return Ok(false) };
        let Some(root) = &self.repo_root else { return Ok(false) };

        let outcome = match pre_gate {
            Some(pre) => pre,
            None => {
                Self::run_pre_gate(
                    Arc::clone(runner),
                    t,
                    heartbeat,
                    &self.shadow_gate,
                    &self.gate_semaphore,
                    self.fast_path_docs_only,
                    self.rpc_dispatcher.clone(),
                )
                .await?
            }
        };

        let hadron_dir = hadron_lattice::hadron_dir_of(&self.field_path);
        let (state, tests_passed, tail, tally, rule_warnings, _gate_permit) = match outcome {
            // Nothing to land (a pure-conversation turn): quiesce normally, silently.
            PreGateOutcome::NoCommits => return Ok(false),
            PreGateOutcome::AuditRejected { reason, .. } => {
                record_quark_turn_outcome(
                    self,
                    &hadron_dir,
                    target,
                    crate::worktree::head(&t.wt.path).as_deref(),
                    Some(&t.wt.branch),
                    hadron_lattice::quark_state::TurnVerdict::Blocked,
                    &reason,
                )
                .await;
                self.hand_back_to_quark(
                    target,
                    t.assignment,
                    &heartbeat.append_timing_note(
                        crate::merge::Landed::AuditRejected(reason).describe(&t.wt.branch, &t.base),
                    ),
                    None,
                )
                .await?;
                return Ok(true);
            }
            PreGateOutcome::Conflicted { err, .. } => {
                // A conflict a machine must not resolve *unattended* — but the quark
                // whose branch it is may absolutely resolve it, in its own tree, with
                // its own judgment. Hand it back rather than freezing it.
                record_quark_turn_outcome(
                    self,
                    &hadron_dir,
                    target,
                    crate::worktree::head(&t.wt.path).as_deref(),
                    Some(&t.wt.branch),
                    hadron_lattice::quark_state::TurnVerdict::Conflicted,
                    &err,
                )
                .await;
                self.hand_back_to_quark(
                    target,
                    t.assignment,
                    &heartbeat.append_timing_note(
                        crate::merge::Landed::Conflicted(err).describe(&t.wt.branch, &t.base),
                    ),
                    None,
                )
                .await?;
                return Ok(true);
            }
            // The rebase emptied the branch: every commit was already on `base` by another
            // route (a cherry-pick, a sibling branch). There is nothing to test and nothing
            // to land — falling through here is what made an already-landed branch fail the
            // gate on every single retry. It is NOT silent, unlike the pure-conversation
            // early-out above: this branch has been visibly failing, and going quiet is
            // indistinguishable from the gate breaking. `Actor::Gluon` + `to: None` + no
            // line starting with `@` prints without waking a seat.
            PreGateOutcome::Emptied { .. } => {
                record_quark_turn_outcome(
                    self,
                    &hadron_dir,
                    target,
                    crate::worktree::head(root).as_deref(),
                    Some(&t.wt.branch),
                    hadron_lattice::quark_state::TurnVerdict::Landed,
                    &format!("already on {}", t.base),
                )
                .await;
                self.append(
                    Event::new(
                        Actor::Gluon,
                        None,
                        Kind::Message {
                            body: heartbeat.append_timing_note(
                                crate::merge::Landed::AlreadyLanded
                                    .describe(&t.wt.branch, &t.base),
                            ),
                        },
                    )
                    .with_severity(hadron_lattice::Severity::Info),
                )
                .await?;
                let _ = crate::worktree::detach_at_base(&t.wt, &t.base);
                if self.git_auto_prune_worktrees {
                    let _ = crate::worktree::prune_merged_branches(root, &t.base);
                }
                return Ok(false);
            }
            PreGateOutcome::Ready {
                state,
                passed,
                tail,
                tally,
                rule_warnings,
                permit,
                ..
            } => (state, passed, tail, tally, rule_warnings, permit),
        };

        if crate::bakeoff::BakeOffManager::active_path(&hadron_dir).is_file() {
            let duration_ms = chrono::Utc::now()
                .signed_duration_since(heartbeat.started)
                .num_milliseconds()
                .max(0) as u64;
            let diff_range = safe_branch_diff_range(&t.base, &t.wt.branch);
            let (lines_added, lines_removed) = if let Some(ref range) = diff_range {
                crate::snapshot::git_ok(&t.wt.path, &["diff", "--numstat", range, "--"])
                    .ok()
                    .flatten()
                    .map(|numstat| {
                        let mut added = 0usize;
                        let mut removed = 0usize;
                        for line in numstat.lines() {
                            let mut cols = line.split_whitespace();
                            if let (Some(a), Some(r)) = (cols.next(), cols.next()) {
                                added += a.parse::<usize>().unwrap_or(0);
                                removed += r.parse::<usize>().unwrap_or(0);
                            }
                        }
                        (added, removed)
                    })
                    .unwrap_or((0, 0))
            } else {
                (0, 0)
            };
            let tests_added = if let Some(ref range) = diff_range {
                crate::snapshot::git_ok(&t.wt.path, &["diff", "-U0", range, "--"])
                    .ok()
                    .flatten()
                    .map(|patch| {
                        patch
                            .lines()
                            .filter(|l| {
                                l.starts_with('+')
                                    && !l.starts_with("+++")
                                    && (l.contains("#[test]") || l.contains("#[tokio::test]"))
                            })
                            .count()
                    })
                    .unwrap_or(0)
            } else {
                0
            };

            match crate::bakeoff::BakeOffManager::record_turn_if_active(
                &hadron_dir,
                target.as_str(),
                &t.wt.branch,
                lines_added,
                lines_removed,
                tests_added,
                duration_ms,
                tests_passed,
            ) {
                Ok(Some(summary_md)) => {
                    self.append(
                        Event::new(Actor::Gluon, None, Kind::Message { body: summary_md })
                            .with_severity(hadron_lattice::Severity::Info),
                    )
                    .await?;
                }
                Ok(None) => {}
                Err(e) => {
                    term::warn(
                        Source::Gluon,
                        &format!("recording active bakeoff outcome failed (non-fatal): {e:#}"),
                    );
                }
            }
        }

        let events = read_events(&self.field_path)?;

        // Non-blocking Rule 1 Liveness & Evidence Claim advisories.
        let (gate_prog, gate_args) = crate::merge::detect_affected_runner(&t.wt.path, &t.base);
        let gate_cmd = if gate_args.is_empty() {
            gate_prog.to_string()
        } else {
            format!("{gate_prog} {}", gate_args.join(" "))
        };
        if let Err(e) = hadron_lattice::evidence::append_evidence(
            &hadron_dir,
            "gate",
            Some(target.as_str()),
            gate_prog,
            &gate_args,
            if tests_passed { Some(0) } else { Some(1) },
            tail.contains("timed out"),
            &tail,
        ) {
            self.warn_state_io_failure(&format!(
                "recording merge-gate evidence failed (non-fatal): {e}"
            ))
            .await;
        }

        let mut evidence_entries: Vec<hadron_lattice::evidence::EvidenceEntry> = Vec::new();
        for scope in [target.as_str(), "exec", "gate"] {
            match hadron_lattice::evidence::load_evidence_ledger(&hadron_dir, scope) {
                Ok(ledger) => evidence_entries.extend(ledger.entries),
                Err(e) => {
                    self.warn_state_io_failure(&format!(
                        "loading evidence ledger `{scope}` failed (non-fatal): {e}"
                    ))
                    .await;
                }
            }
        }

        let advisory_diff_range = safe_branch_diff_range(&t.base, &t.wt.branch);
        let wt_path = t.wt.path.clone();
        let (liveness_report, head_commit_ts) = match tokio::task::spawn_blocking(move || {
            let head_ts = head_commit_epoch_secs(&wt_path);
            let liveness = advisory_diff_range.and_then(|range| {
                crate::snapshot::git(&wt_path, &["diff", &range, "--"])
                    .ok()
                    .filter(|d| !d.is_empty())
                    .map(|diff_str| {
                        hadron_gatekeeper::audit_diff_liveness(
                            &wt_path,
                            &diff_str,
                            Some(&hadron_forge::ast_symbols::ast_reference_lines),
                        )
                    })
            });
            (liveness, head_ts)
        })
        .await
        {
            Ok(res) => res,
            Err(e) => {
                self.warn_state_io_failure(&format!(
                    "Rule 1 liveness / HEAD timestamp audit task failed (non-fatal): {e}"
                ))
                .await;
                (None, None)
            }
        };
        let claim_report = find_turn_claim_message(&events, target, t.assignment).map(|body| {
            hadron_gatekeeper::claim_auditor::audit_evidence_claims_with_ledger_and_head(
                body,
                tests_passed,
                &gate_cmd,
                &evidence_entries,
                head_commit_ts,
            )
        });
        let op = hadron_gatekeeper::merge_op(&t.wt.branch, &t.base);

        // Approval: an explicit human grant for THIS branch, or the mode ladder saying
        // the human already delegated it. A merge is BashExec-class, so `decide` gives
        // Bypass ⇒ auto-merge for free, and Ask/Write/Auto ⇒ ask. (Auto never remembers
        // a merge: the op string contains the assignment ULID, so it is never the same
        // op twice — which is the right answer. You should not blanket-trust merges.)
        let mode =
            hadron_gatekeeper::effective_mode(&events, target, self.no_human, self.is_orchestrator(target));
        let global = hadron_gatekeeper::global_mode(&events);
        let rules = hadron_gatekeeper::allow_rules(&events);
        // Per-seat `commands` allow/deny is deliberately NOT folded here (review I1).
        // The merge-gate `op` is a synthetic merge sentence carrying the assignment
        // ULID (see the comment above), never a shell command — so a command-shaped
        // `not_allowed` is dead against a merge, and a broad command `allowed`
        // (e.g. `*`) must not silently auto-land one. Command authority governs
        // BashExec, not merges; the merge stays on the base ladder + field grants.
        let deny = hadron_gatekeeper::DenyRules::new();
        // Under No-Human-Mode a non-delegated merge falls to `MergeVerdict::Block
        // (NotApproved)` below, which parks the SAME PermissionReq/Waiting the
        // permission-ask gate does — so a merge that escalates to AskOrchestrator
        // is picked up by the very same auto-scheduler, with no separate wiring.
        let delegated = matches!(
            hadron_gatekeeper::decide(
                mode,
                global,
                self.no_human,
                hadron_gatekeeper::Risk::BashExec,
                &op,
                target,
                &rules,
                &deny
            ),
            hadron_gatekeeper::Decision::AutoApprove
        );
        let approved = delegated || hadron_gatekeeper::merge_approved(&events, target, &op);

        if let Some(advisory) = format_gate_advisory(
            target.as_str(),
            liveness_report.as_ref(),
            claim_report.as_ref(),
            if tests_passed && approved { &rule_warnings } else { &[] },
        ) {
            self.append(
                Event::new(Actor::Gluon, None, Kind::Message { body: advisory })
                    .with_severity(hadron_lattice::Severity::Warning),
            )
            .await?;
        }

        match hadron_gatekeeper::merge_decision(tests_passed, approved, &state) {
            MergeVerdict::Merge => {
                if delegated {
                    // Bypass: record req + grant for audit, exactly as the existing
                    // permission path does, then land without asking.
                    self.append(Event::new(
                        Actor::Quark(target.clone()),
                        None,
                        Kind::PermissionReq {
                            risk: hadron_gatekeeper::Risk::BashExec,
                            description: op.clone(),
                        },
                    ))
                    .await?;
                    self.append(Event::new(
                        Actor::Gluon,
                        Some(target.clone()),
                        Kind::PermissionGrant { approved: true, remember: false },
                    ))
                    .await?;
                }
                // A `land` FAILURE is a git error, not a rebase conflict (that comes
                // back as `Landed::Conflicted`, an `Ok`). The realistic cause is the
                // target checkout being unmergeable — e.g. an uncommitted local change
                // to a file this branch rewrites, so `git merge --ff-only` refuses. It
                // MUST NOT propagate: the audit `PermissionReq`/`PermissionGrant` above
                // are already in the field, and an `Err` here returns out of
                // `run_until_quiesce` with no terminal status for the quark — so the
                // daemon's re-invoke loop re-reads that dangling `PermissionGrant{→quark}`
                // as an unanswered turn-request and re-dispatches the quark forever (a
                // live hot loop: many `Excited`, never a `Ground`). Reroute it to
                // `Blocked` instead — a turn-completion, which answers the grant and
                // closes the loop — exactly as every other merge refusal already does.
                heartbeat.set_stage("checking AST conflicts");
                let root_for_ast = root.clone();
                let wt_for_ast = t.wt.path.clone();
                let conflicts = tokio::task::spawn_blocking(move || {
                    forge_block_conflicts(&root_for_ast, &wt_for_ast, &root_for_ast)
                })
                .await
                .unwrap_or_else(|e| {
                    term::warn(
                        Source::Gluon,
                        &format!("AST conflict check task panicked (non-fatal): {e}"),
                    );
                    Vec::new()
                });
                if !conflicts.is_empty() {
                    let details = conflicts
                        .iter()
                        .map(|c| format!("- `{}` block `{}` [hash: {}]", c.file, c.block_name, c.base_hash))
                        .collect::<Vec<_>>()
                        .join("\n");
                    record_quark_turn_outcome(
                        self,
                        &hadron_dir,
                        target,
                        crate::worktree::head(&t.wt.path).as_deref(),
                        Some(&t.wt.branch),
                        hadron_lattice::quark_state::TurnVerdict::Conflicted,
                        &format!("AST block conflict across {} block(s)", conflicts.len()),
                    )
                    .await;
                    self.hand_back_to_quark(
                        target,
                        t.assignment,
                        &format!(
                            "AST block conflict detected landing `{}` onto `{}`:\n{}\n\nResolve block conflicts before merging.",
                            t.wt.branch, t.base, details
                        ),
                        None,
                    )
                    .await?;
                    return Ok(true);
                }

                heartbeat.set_stage(&format!("landing branch onto {}", t.base));
                let strategy = hadron_lattice::team_for_field(&self.field_path)
                    .map(|p| hadron_lattice::load_team(&p).merge_strategy())
                    .unwrap_or_default();
                let runner_land = Arc::clone(runner);
                let root_land = root.clone();
                let wt_land = t.wt.clone();
                let base_land = t.base.clone();
                let land_res = tokio::task::spawn_blocking(move || {
                    runner_land.land_with_strategy(&root_land, &wt_land, &base_land, strategy)
                })
                .await
                .unwrap_or_else(|e| Err(anyhow::anyhow!("merge land task panicked: {e}")));
                let landed = match land_res {
                    Ok(landed) => landed,
                    Err(e) => {
                        record_quark_turn_outcome(
                            self,
                            &hadron_dir,
                            target,
                            crate::worktree::head(&t.wt.path).as_deref(),
                            Some(&t.wt.branch),
                            hadron_lattice::quark_state::TurnVerdict::Blocked,
                            &format!("target checkout merge error: {e:#}"),
                        )
                        .await;
                        // **Deliberately NOT a hand-back.** This failure is in the TARGET
                        // checkout, not the quark's worktree — the realistic cause is the
                        // human's own tree carrying an uncommitted change to a file this
                        // branch rewrites. The quark cannot fix that from its worktree, and
                        // must not be invited to try: quarks run git in the human's actual
                        // checkout, so one told "fix the merge" would `stash` or `add` work
                        // the human never committed. A human resolves this one.
                        self.reroute_blocked_with_severity(
                            target,
                            &format!(
                                "`{}` could not be merged → `{}`: {e:#}. This is in the TARGET checkout, not `@{}`'s worktree, so the quark is not being asked to fix it — commit or stash the conflicting local changes there and the branch lands on this quark's next turn. The branch is preserved at `{}`.",
                                t.wt.branch,
                                t.base,
                                target.as_str(),
                                t.wt.path.display()
                            ),
                            hadron_lattice::Severity::Error,
                        )
                        .await?;
                        return Ok(true);
                    }
                };

                if let Some(verdict) = match &landed {
                    crate::merge::Landed::Conflicted(_) => {
                        Some(hadron_lattice::quark_state::TurnVerdict::Conflicted)
                    }
                    crate::merge::Landed::AuditRejected(_) => {
                        Some(hadron_lattice::quark_state::TurnVerdict::Blocked)
                    }
                    crate::merge::Landed::AlreadyLanded
                    | crate::merge::Landed::FastForward
                    | crate::merge::Landed::RebasedThenFastForward
                    | crate::merge::Landed::SquashAndMerge
                    | crate::merge::Landed::GitHubPrOpened(_) => None,
                } {
                    let desc = landed.describe(&t.wt.branch, &t.base);
                    record_quark_turn_outcome(
                        self,
                        &hadron_dir,
                        target,
                        crate::worktree::head(&t.wt.path).as_deref(),
                        Some(&t.wt.branch),
                        verdict,
                        &desc,
                    )
                    .await;
                    self.hand_back_to_quark(target, t.assignment, &desc, None).await?;
                    return Ok(true);
                }

                let body = heartbeat.append_timing_note(landed.describe(&t.wt.branch, &t.base));
                let landed_head = crate::worktree::head(root)
                    .or_else(|| crate::worktree::head(&t.wt.path));
                record_quark_turn_outcome(
                    self,
                    &hadron_dir,
                    target,
                    landed_head.as_deref(),
                    Some(&t.wt.branch),
                    hadron_lattice::quark_state::TurnVerdict::Landed,
                    &body,
                )
                .await;
                if tests_passed && !tail.starts_with("fast-path:") {
                    if let Some(ref commit_sha) = landed_head {
                        let (passed_count, failed_count, ignored_count, pre_existing_failures) =
                            gate_baseline_counts(tally.as_ref(), &tail);
                        let now_secs = std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .map(|d| d.as_secs())
                            .unwrap_or(0);
                        let baseline_entry = hadron_lattice::gate_baseline::GateBaselineEntry {
                            commit_sha: commit_sha.clone(),
                            branch: t.base.clone(),
                            command: gate_cmd.clone(),
                            passed: tests_passed,
                            passed_count,
                            failed_count,
                            ignored_count,
                            pre_existing_failures,
                            recorded_at_epoch_secs: now_secs,
                            summary_tail: tail.lines().rev().take(6).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join("\n"),
                        };
                        if let Err(e) = hadron_lattice::gate_baseline::record_gate_baseline(
                            &hadron_dir,
                            baseline_entry,
                        ) {
                            self.warn_state_io_failure(&format!(
                                "recording gate baseline cache failed (non-fatal): {e}"
                            ))
                            .await;
                        }
                    }
                }
                self.append(
                    Event::new(Actor::Gluon, None, Kind::Message { body })
                        .with_severity(hadron_lattice::Severity::Info),
                )
                .await?;

                // Release the gate semaphore as soon as `base` has been updated so the
                // next queued branch can immediately start `sync` + `tests` against the
                // newly-landed `base`.
                drop(_gate_permit);

                // A turn that visibly debugged something is the turn most likely to have
                // learned something, and the moment it lands is the last moment anyone is
                // still holding the context.
                //
                // Look back at most `NUDGE_LOOKBACK` events, stopping at the most recent
                // `DEBUGGING_PASS_NUDGE_MARKER` so an earlier debugging pass that was
                // already nudged cannot re-trigger on subsequent green merges, and never
                // fire if this assignment itself was driven by a debugging-pass nudge.
                let is_nudge_turn = events.iter().any(|e| {
                    (e.id == t.assignment || e.answers == Some(t.assignment))
                        && matches!(
                            &e.kind,
                            Kind::Message { body } | Kind::Assign { task: body, .. }
                                if body.contains(DEBUGGING_PASS_NUDGE_MARKER)
                        )
                });
                let saw_debugging_pass = !is_nudge_turn
                    && (looks_like_a_debugging_turn(&tail)
                        || events
                            .iter()
                            .rev()
                            .take(NUDGE_LOOKBACK)
                            .take_while(|e| {
                                !matches!(
                                    &e.kind,
                                    Kind::Message { body } if body.contains(DEBUGGING_PASS_NUDGE_MARKER)
                                )
                            })
                            .any(|e| {
                                matches!(&e.kind, Kind::Message { body } if looks_like_a_debugging_turn(body))
                            }));
                if saw_debugging_pass {
                    if let Some(diff_range) = safe_branch_diff_range(&t.base, &t.wt.branch) {
                        if let Ok(diff_str) =
                            crate::snapshot::git(&t.wt.path, &["diff", &diff_range, "--"])
                        {
                            if !diff_str.is_empty() {
                                if let Some((lesson, path)) =
                                    hadron_gatekeeper::distill_failure_recovery_lesson(
                                        root, &tail, &diff_str,
                                    )
                                {
                                    term::info(
                                        Source::Gluon,
                                        &format!(
                                            "Distilled failure recovery lesson `{}` to `{}`",
                                            lesson.slug,
                                            path.display()
                                        ),
                                    );
                                    let existing =
                                        crate::engine::nucleus::read_nucleus_lesson(
                                            root,
                                            &lesson.slug,
                                        )
                                        .await;
                                    if existing.is_err() {
                                        if let Err(e) =
                                            crate::engine::nucleus::write_nucleus_lesson(
                                                root,
                                                &lesson.slug,
                                                &lesson.fact_markdown,
                                                &lesson.description,
                                                "Apply fix pattern when compiler error pattern matches",
                                            )
                                            .await
                                        {
                                            term::warn(
                                                Source::Gluon,
                                                &format!(
                                                    "writing distilled nucleus lesson `{}` failed (non-fatal): {e:#}",
                                                    lesson.slug
                                                ),
                                            );
                                        }
                                    }
                                }
                            }
                        }
                    }

                    // When an orchestrator is seated and operating in Auto or Bypass mode
                    // (or No-Human-Mode), an unaddressed `to: None` message is ignored by
                    // the swarm and the lesson is lost. Route the nudge to `@orchestrator`
                    // so it evaluates and distills any non-obvious lesson into
                    // `.hadron/nucleus/`; otherwise emit the passive human `/learn` hint.
                    let auto_orch = self.orchestrator_id().filter(|orch_id| {
                        self.is_enabled(orch_id)
                            && (self.no_human
                                || matches!(
                                    hadron_gatekeeper::effective_mode(
                                        &events,
                                        orch_id,
                                        self.no_human,
                                        true,
                                    ),
                                    hadron_gatekeeper::Mode::Auto
                                        | hadron_gatekeeper::Mode::Bypass
                                ))
                    });
                    let (nudge_to, nudge_body) = match auto_orch {
                        Some(orch_id) => (
                            Some(orch_id),
                            format!(
                                "@{} {DEBUGGING_PASS_NUDGE_MARKER} If `{}`'s debugging pass \
                                 taught a non-obvious lesson the swarm should not pay for twice, \
                                 distill it directly into `.hadron/nucleus/notes/<slug>.md` and \
                                 `.hadron/nucleus/index.md` (or use `/learn <lesson>`) and end \
                                 your turn with no `@mention`; if nothing non-obvious was \
                                 learned, reply briefly with no `@mention`.",
                                crate::router::ORCHESTRATOR_ALIAS,
                                target.as_str(),
                            ),
                        ),
                        None => (
                            None,
                            format!(
                                "{DEBUGGING_PASS_NUDGE_MARKER} If it taught something the swarm \
                                 should not pay for twice, `/learn <lesson>` writes it to the \
                                 nucleus without spending a turn."
                            ),
                        ),
                    };

                    self.append(
                        Event::new(
                            Actor::Gluon,
                            nudge_to,
                            Kind::Message { body: nudge_body },
                        )
                        .with_severity(hadron_lattice::Severity::Info),
                    )
                    .await?;
                }

                // Detach `t.wt` onto `t.base` immediately upon landing so `t.wt.branch`
                // is no longer held checked out by `t.wt`. That allows `prune_merged_branches`
                // (or `archive_and_prune_branch` for squash merges) to delete this turn's
                // `quark/<id>/<ulid>` branch on the very turn it lands, as well as any
                // previously merged branches across the repo.
                heartbeat.set_stage("pruning merged branches");
                if let Err(e) = crate::worktree::detach_at_base(&t.wt, &t.base) {
                    term::warn(
                        Source::Gluon,
                        &format!("detaching worktree after land failed (non-fatal): {e:#}"),
                    );
                }
                if self.git_auto_prune_worktrees {
                    if strategy == hadron_lattice::MergeStrategy::Squash {
                        if let Err(e) = crate::worktree::archive_and_prune_branch(root, &t.wt.branch) {
                            term::warn(
                                Source::Gluon,
                                &format!("squash branch archive-prune after land failed (non-fatal): {e:#}"),
                            );
                        }
                    }
                    if let Err(e) = crate::worktree::prune_merged_branches(root, &t.base) {
                        term::warn(Source::Gluon, &format!("branch prune after land failed (non-fatal): {e:#}"));
                    }
                }

                Ok(false) // landed → the quark grounds normally
            }
            MergeVerdict::Block(BlockReason::NotApproved) => {
                record_quark_turn_outcome(
                    self,
                    &hadron_dir,
                    target,
                    crate::worktree::head(&t.wt.path).as_deref(),
                    Some(&t.wt.branch),
                    hadron_lattice::quark_state::TurnVerdict::Blocked,
                    "awaiting merge approval",
                )
                .await;
                // Idempotent: if the ask is already outstanding for this branch, stay
                // Waiting rather than appending a second request.
                let already_asked = hadron_gatekeeper::pending_permission(&events, target)
                    .is_some_and(|p| p.description == op);
                if !already_asked {
                    self.append(Event::new(
                        Actor::Quark(target.clone()),
                        None,
                        Kind::PermissionReq {
                            risk: hadron_gatekeeper::Risk::BashExec,
                            description: op,
                        },
                    ))
                    .await?;
                }
                self.append(Event::new(
                    Actor::Quark(target.clone()),
                    None,
                    Kind::Status { state: QuarkState::Waiting },
                ))
                .await?;
                Ok(true)
            }
            MergeVerdict::Block(reason) => {
                let verdict = match reason {
                    BlockReason::TestsFailed => hadron_lattice::quark_state::TurnVerdict::GateFailed,
                    _ => hadron_lattice::quark_state::TurnVerdict::Blocked,
                };
                record_quark_turn_outcome(
                    self,
                    &hadron_dir,
                    target,
                    crate::worktree::head(&t.wt.path).as_deref(),
                    Some(&t.wt.branch),
                    verdict,
                    reason.describe(),
                )
                .await;
                // Red tests / a dirty tree / a branch that is somehow the default one.
                // The branch STAYS. Nothing is deleted — the work is evidence.
                let why = heartbeat.append_timing_note(format!(
                    "merge of `{}` blocked: {}. The branch is preserved at `{}`.\n\n{tail}",
                    t.wt.branch,
                    reason.describe(),
                    t.wt.path.display()
                ));
                match reason {
                    // Both live entirely inside the quark's own worktree: red tests are
                    // its code, and an uncommitted tree is its uncommitted work. It is
                    // already standing in the right place to fix them.
                    BlockReason::TestsFailed | BlockReason::DirtyWorktree => {
                        let scope_remediation = if !tests_passed
                            && matches!(reason, BlockReason::TestsFailed)
                        {
                            format_scope_mismatch_remediation(claim_report.as_ref(), &gate_cmd)
                        } else {
                            None
                        };
                        self.hand_back_to_quark(
                            target,
                            t.assignment,
                            &why,
                            scope_remediation.as_deref(),
                        )
                        .await?;
                    }
                    // `BranchIsDefault` is a discipline violation the quark cannot undo
                    // from inside (it is standing ON the branch it must never be on), and
                    // `NoCommits` is unreachable here — the `commits == 0` early-outs above
                    // catch it. Neither is a repair a quark should be handed.
                    BlockReason::BranchIsDefault
                    | BlockReason::NoCommits
                    | BlockReason::NotApproved => {
                        self.reroute_blocked_with_severity(
                            target,
                            &why,
                            hadron_lattice::Severity::Error,
                        )
                        .await?;
                    }
                }
                Ok(true)
            }
        }
    }

    /// Start republishing `Doing::Gating` to `live::gates_dir` every
    /// [`GATE_HEARTBEAT_INTERVAL`] for as long as the returned guard lives. Keyed by
    /// `branch`, never by `target` — see `live::gates_dir`'s own doc for why a gate
    /// must not share a quark's `<id>.json`.
    pub(super) fn start_gate_heartbeat(&self, target: &QuarkId, branch: &str) -> GateHeartbeat {
        let dir = hadron_lattice::live::gates_dir(&self.field_path);
        let quark = target.clone();
        let branch = branch.to_string();
        let started = chrono::Utc::now();
        let stage = Arc::new(std::sync::Mutex::new("evaluating branch".to_string()));

        let initial_detail = format!("evaluating branch · {branch}");
        let initial_activity = hadron_lattice::Activity::gating(quark.clone(), &initial_detail, started);
        let _ = hadron_lattice::live::publish_gate(&dir, &branch, &initial_activity);

        let task_dir = dir.clone();
        let task_branch = branch.clone();
        let task_quark = quark.clone();
        let task_stage = stage.clone();
        let handle = tokio::spawn(async move {
            loop {
                tokio::time::sleep(GATE_HEARTBEAT_INTERVAL).await;
                let detail = {
                    let s = task_stage.lock().unwrap_or_else(|e| e.into_inner());
                    if s.is_empty() {
                        task_branch.clone()
                    } else {
                        format!("{} · {}", *s, task_branch)
                    }
                };
                let activity = hadron_lattice::Activity::gating(task_quark.clone(), &detail, started);
                let _ = hadron_lattice::live::publish_gate(&task_dir, &task_branch, &activity);
            }
        });
        GateHeartbeat {
            dir,
            branch,
            quark,
            started,
            stage,
            timing: Arc::new(std::sync::Mutex::new(GateStageTiming::default())),
            handle,
        }
    }
}

/// Per-stage wall-clock timing breakdown collected during a single merge gate run.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct GateStageTiming {
    pub rebase_ms: Option<u64>,
    pub audit_ms: Option<u64>,
    pub test_ms: Option<u64>,
    pub scope: Option<String>,
}

impl GateStageTiming {
    fn format_ms(ms: u64) -> String {
        if ms >= 1000 {
            format!("{:.1}s", ms as f64 / 1000.0)
        } else {
            format!("{ms}ms")
        }
    }

    pub(super) fn format_compact(&self) -> Option<String> {
        let mut parts = Vec::with_capacity(4);
        if let Some(ms) = self.rebase_ms {
            parts.push(format!("rebase {}", Self::format_ms(ms)));
        }
        if let Some(ms) = self.audit_ms {
            parts.push(format!("audit {}", Self::format_ms(ms)));
        }
        if let Some(ms) = self.test_ms {
            parts.push(format!("test {}", Self::format_ms(ms)));
        }
        if let Some(ref scope) = self.scope {
            if !scope.is_empty() {
                parts.push(format!("scope: {scope}"));
            }
        }
        if parts.is_empty() {
            None
        } else {
            Some(parts.join(" · "))
        }
    }
}

/// Well inside `live::STALE_AFTER_SECS` (120s) — same reasoning as `run.rs`'s
/// `until_silent` poll: a single publish would read as stale long before a gate
/// bounded by `GATE_TEST_DEADLINE` finishes.
const GATE_HEARTBEAT_INTERVAL: std::time::Duration = std::time::Duration::from_secs(30);

/// RAII guard for a running gate's heartbeat. Dropping it — on every return path of
/// [`Engine::merge_gate_body`], `?` early-returns included — aborts the republishing
/// task and removes the `live/gates/` file, so a gate never leaves behind a stale
/// "still running" row.
pub(super) struct GateHeartbeat {
    dir: std::path::PathBuf,
    branch: String,
    quark: QuarkId,
    started: chrono::DateTime<chrono::Utc>,
    stage: Arc<std::sync::Mutex<String>>,
    timing: Arc<std::sync::Mutex<GateStageTiming>>,
    handle: tokio::task::JoinHandle<()>,
}

impl GateHeartbeat {
    pub fn record_rebase_ms(&self, ms: u64) {
        self.timing.lock().unwrap_or_else(|e| e.into_inner()).rebase_ms = Some(ms);
    }

    pub fn record_audit_ms(&self, ms: u64) {
        self.timing.lock().unwrap_or_else(|e| e.into_inner()).audit_ms = Some(ms);
    }

    pub fn record_test_ms(&self, ms: u64) {
        self.timing.lock().unwrap_or_else(|e| e.into_inner()).test_ms = Some(ms);
    }

    pub fn record_scope(&self, scope: String) {
        self.timing.lock().unwrap_or_else(|e| e.into_inner()).scope = Some(scope);
    }

    pub fn timing_snapshot(&self) -> GateStageTiming {
        self.timing.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Append a concise italic timing footer without altering leading verdict text.
    pub fn append_timing_note(&self, mut body: String) -> String {
        if let Some(compact) = self.timing_snapshot().format_compact() {
            body.push_str("\n\n_Gate timing: ");
            body.push_str(&compact);
            body.push('_');
        }
        body
    }

    pub fn set_stage(&self, stage_text: &str) {
        *self.stage.lock().unwrap_or_else(|e| e.into_inner()) = stage_text.to_string();
        let detail = if stage_text.is_empty() {
            self.branch.clone()
        } else {
            format!("{stage_text} · {}", self.branch)
        };
        let activity = hadron_lattice::Activity::gating(
            self.quark.clone(),
            &detail,
            self.started,
        );
        let _ = hadron_lattice::live::publish_gate(&self.dir, &self.branch, &activity);
    }
}

impl Drop for GateHeartbeat {
    fn drop(&mut self) {
        self.handle.abort();
        let _ = hadron_lattice::live::clear_gate(&self.dir, &self.branch);
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlockConflict {
    pub file: String,
    pub block_name: String,
    pub base_hash: String,
}

fn collect_code_files(dir: &std::path::Path, rel: &std::path::Path, acc: &mut Vec<std::path::PathBuf>) {
    let current = if rel.as_os_str().is_empty() {
        dir.to_path_buf()
    } else {
        dir.join(rel)
    };
    let Ok(entries) = std::fs::read_dir(&current) else { return; };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if name_str.starts_with('.') || name_str == "target" || name_str == "node_modules" {
            continue;
        }
        let child_rel = if rel.as_os_str().is_empty() {
            std::path::PathBuf::from(&name)
        } else {
            rel.join(&name)
        };
        if let Ok(ft) = entry.file_type() {
            if ft.is_dir() {
                collect_code_files(dir, &child_rel, acc);
            } else if ft.is_file() {
                let rel_str = child_rel.to_str().unwrap_or("");
                if hadron_forge::lang::lang_for_path(rel_str) != hadron_forge::lang::Lang::Opaque {
                    acc.push(child_rel);
                }
            }
        }
    }
}

const MAX_BLOCK_CONFLICT_FILE_BYTES: usize = 16 * 1024 * 1024;

fn read_bounded_block_conflict_source(path: &std::path::Path, max_bytes: usize) -> Option<String> {
    match hadron_lattice::json_store::read_bounded_utf8(path, max_bytes) {
        Ok(src) => Some(src),
        Err(e) if e.is_not_found() => None,
        Err(e) => {
            if e.is_too_large() {
                term::warn(
                    Source::Gluon,
                    &format!(
                        "forge_block_conflicts: skipping oversized file {} ({e})",
                        path.display()
                    ),
                );
            }
            None
        }
    }
}

pub fn forge_block_conflicts(
    base_wt: &std::path::Path,
    branch_wt: &std::path::Path,
    target_wt: &std::path::Path,
) -> Vec<BlockConflict> {
    let mut files = Vec::new();
    collect_code_files(branch_wt, std::path::Path::new(""), &mut files);
    collect_code_files(target_wt, std::path::Path::new(""), &mut files);
    files.sort();
    files.dedup();

    let mut conflicts = Vec::new();

    for rel in files {
        let base_p = base_wt.join(&rel);
        let branch_p = branch_wt.join(&rel);
        let target_p = target_wt.join(&rel);

        let rel_str = rel.to_str().unwrap_or("");
        let lang = hadron_forge::lang::lang_for_path(rel_str);

        let Some(base_src) = read_bounded_block_conflict_source(&base_p, MAX_BLOCK_CONFLICT_FILE_BYTES) else { continue; };
        let Some(branch_src) = read_bounded_block_conflict_source(&branch_p, MAX_BLOCK_CONFLICT_FILE_BYTES) else { continue; };
        let Some(target_src) = read_bounded_block_conflict_source(&target_p, MAX_BLOCK_CONFLICT_FILE_BYTES) else { continue; };

        let base_blocks = hadron_forge::block::parse_blocks_lang(&base_src, lang);
        let branch_blocks = hadron_forge::block::parse_blocks_lang(&branch_src, lang);
        let target_blocks = hadron_forge::block::parse_blocks_lang(&target_src, lang);

        for b_block in &base_blocks {
            let h = &b_block.hash;
            let in_branch = branch_blocks.iter().any(|b| &b.hash == h);
            let in_target = target_blocks.iter().any(|b| &b.hash == h);

            if !in_branch && !in_target {
                let br_match = branch_blocks.iter().find(|b| b.name == b_block.name);
                let tg_match = target_blocks.iter().find(|b| b.name == b_block.name);

                let br_hash = br_match.map(|b| &b.hash);
                let tg_hash = tg_match.map(|b| &b.hash);

                if br_hash != tg_hash {
                    conflicts.push(BlockConflict {
                        file: rel.to_string_lossy().to_string(),
                        block_name: b_block.name.clone(),
                        base_hash: h.clone(),
                    });
                }
            }
        }
    }

    conflicts
}

/// Build a `<base>...<branch>` diff range only when both refs pass
/// [`hadron_gatekeeper::is_safe_git_ref`], preventing leading-dash option injection.
fn safe_branch_diff_range(base: &str, branch: &str) -> Option<String> {
    if hadron_gatekeeper::is_safe_git_ref(base) && hadron_gatekeeper::is_safe_git_ref(branch) {
        Some(format!("{base}...{branch}"))
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ast_liveness_flags_symbols_named_only_in_strings_or_comments() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("src")).unwrap();
        let lib = "pub fn quoted_only() {}\npub fn really_called() {}\n";
        std::fs::write(root.join("src/lib.rs"), lib).unwrap();
        std::fs::write(
            root.join("src/main.rs"),
            "fn main() {\n    let _ = \"quoted_only\"; // quoted_only\n    crate::lib::really_called();\n}\n",
        )
        .unwrap();
        let diff = format!(
            "--- /dev/null\n+++ b/src/lib.rs\n@@ -0,0 +1,2 @@\n+{}",
            lib.lines().collect::<Vec<_>>().join("\n+")
        );

        let text = hadron_gatekeeper::audit_diff_liveness(root, &diff, None);
        assert!(text.unwired.is_empty(), "word matching is fooled by the string: {text:?}");

        let ast = hadron_gatekeeper::audit_diff_liveness(
            root,
            &diff,
            Some(&hadron_forge::ast_symbols::ast_reference_lines),
        );
        let names: Vec<&str> = ast.unwired.iter().map(|u| u.symbol.as_str()).collect();
        assert_eq!(names, vec!["quoted_only"], "{ast:?}");
        assert_eq!(ast.checked_symbols, 2);
    }

    #[test]
    fn forge_block_conflicts_detects_conflicting_edits_to_same_block() {
        let base_dir = tempfile::tempdir().unwrap();
        let branch_dir = tempfile::tempdir().unwrap();
        let target_dir = tempfile::tempdir().unwrap();

        let base_code = "pub fn foo() -> i32 { 1 }\npub fn bar() -> i32 { 2 }\n";
        let branch_code = "pub fn foo() -> i32 { 10 }\npub fn bar() -> i32 { 2 }\n";
        let target_code = "pub fn foo() -> i32 { 20 }\npub fn bar() -> i32 { 2 }\n";

        std::fs::write(base_dir.path().join("main.rs"), base_code).unwrap();
        std::fs::write(branch_dir.path().join("main.rs"), branch_code).unwrap();
        std::fs::write(target_dir.path().join("main.rs"), target_code).unwrap();

        let conflicts = forge_block_conflicts(base_dir.path(), branch_dir.path(), target_dir.path());
        assert_eq!(conflicts.len(), 1);
        assert_eq!(conflicts[0].file, "main.rs");
        assert_eq!(conflicts[0].block_name, "foo");
    }

    #[test]
    fn forge_block_conflicts_allows_disjoint_edits_to_different_blocks() {
        let base_dir = tempfile::tempdir().unwrap();
        let branch_dir = tempfile::tempdir().unwrap();
        let target_dir = tempfile::tempdir().unwrap();

        let base_code = "pub fn foo() -> i32 { 1 }\npub fn bar() -> i32 { 2 }\n";
        let branch_code = "pub fn foo() -> i32 { 10 }\npub fn bar() -> i32 { 2 }\n";
        let target_code = "pub fn foo() -> i32 { 1 }\npub fn bar() -> i32 { 20 }\n";

        std::fs::write(base_dir.path().join("main.rs"), base_code).unwrap();
        std::fs::write(branch_dir.path().join("main.rs"), branch_code).unwrap();
        std::fs::write(target_dir.path().join("main.rs"), target_code).unwrap();

        let conflicts = forge_block_conflicts(base_dir.path(), branch_dir.path(), target_dir.path());
        assert_eq!(conflicts.len(), 0);
    }

    #[test]
    fn extracts_structured_diagnostics_for_compiler_and_test_failures() {
        let rustc_error = r#"
error[E0425]: cannot find function `calculate_sum` in this scope
  --> crates/hadron-gluon/src/engine/calc.rs:42:15
   |
42 |     let res = calculate_sum(1, 2);
   |               ^^^^^^^^^^^^^ not found in this scope
"#;

        let diag = extract_structured_diagnostics(rustc_error);
        assert_eq!(diag.primary_kind, DiagnosticErrorKind::CompilerError);
        assert_eq!(diag.items.len(), 1);
        assert_eq!(
            diag.items[0].location.as_deref(),
            Some("crates/hadron-gluon/src/engine/calc.rs:42:15")
        );
        assert!(diag.items[0].message.contains("cannot find function `calculate_sum`"));
        assert!(diag.suggested_remediation.contains("cargo check"));

        let test_error = r#"
running 1 test
test engine::dag::tests::sample_test ... FAILED

failures:

---- engine::dag::tests::sample_test stdout ----
thread 'engine::dag::tests::sample_test' panicked at crates/hadron-gluon/src/engine/dag.rs:100:9:
assertion `left == right` failed
  left: 1
 right: 2
"#;

        let diag_test = extract_structured_diagnostics(test_error);
        assert_eq!(diag_test.primary_kind, DiagnosticErrorKind::TestFailure);
        assert_eq!(diag_test.items.len(), 1);
        assert_eq!(
            diag_test.items[0].location.as_deref(),
            Some("crates/hadron-gluon/src/engine/dag.rs:100:9")
        );
        assert!(diag_test.items[0].message.contains("assertion `left == right` failed"));
        assert!(diag_test.suggested_remediation.contains("cargo test"));
        assert!(
            diag_test
                .minimized_summary
                .as_deref()
                .unwrap_or("")
                .contains("Test Failure Minimizer (1 failed)")
        );
        assert_eq!(
            diag_test.synthesized_invariant.as_ref().map(|inv| inv.slug.as_str()),
            Some("prevent-test-assertion-regression")
        );

        let formatted = format_remediation_instructions(&diag_test);
        assert!(formatted.contains("Test Failure Minimizer (1 failed)"));
        assert!(formatted.contains("Invariant Prevention Hint (`prevent-test-assertion-regression`)"));
        assert!(formatted.contains("**How to apply:**"));
    }

    #[test]
    fn extracts_borrow_checker_and_conflict_synthesized_invariants() {
        let borrow_err = r#"
error[E0502]: cannot borrow `self.view` as mutable because it is also borrowed as immutable
  --> crates/hadron-chamber/src/app/mod.rs:212:9
   |
212 |         self.view.messages.clear();
   |         ^^^^^^^^^^^^^^^^^^^^^^^^^^ mutable borrow occurs here
"#;
        let diag_borrow = extract_structured_diagnostics(borrow_err);
        assert_eq!(diag_borrow.primary_kind, DiagnosticErrorKind::CompilerError);
        let inv = diag_borrow
            .synthesized_invariant
            .as_ref()
            .expect("borrow checker invariant synthesized");
        assert_eq!(inv.slug, "prevent-concurrent-mutable-borrow");
        assert_eq!(
            inv.category,
            hadron_gatekeeper::InvariantCategory::BorrowChecker
        );
        let formatted = format_remediation_instructions(&diag_borrow);
        assert!(formatted.contains("prevent-concurrent-mutable-borrow"));

        let conflict_err = "CONFLICT (content): Merge conflict in crates/hadron-gluon/src/daemon.rs\n";
        let diag_conflict = extract_structured_diagnostics(conflict_err);
        assert_eq!(diag_conflict.primary_kind, DiagnosticErrorKind::MergeConflict);
        assert_eq!(
            diag_conflict
                .synthesized_invariant
                .as_ref()
                .map(|i| i.category),
            Some(hadron_gatekeeper::InvariantCategory::MergeConflict)
        );
    }

    #[test]
    fn priority_gate_lines_and_dispatcher_sink_publish_gate_output() {
        use hadron_lattice::wire::{GateStream, RpcPushEvent};

        assert!(is_priority_gate_line("test foo::bar ... ok"));
        assert!(is_priority_gate_line("test foo::baz ... FAILED"));
        assert!(is_priority_gate_line("test foo::ign ... ignored"));
        assert!(is_priority_gate_line("test result: ok. 5 passed; 0 failed; 0 ignored;"));
        assert!(is_priority_gate_line("error[E0425]: cannot find value"));
        assert!(!is_priority_gate_line("   Compiling hadron-gluon v0.33.54"));

        let bus = crate::actor::bus::ActorBus::new(8);
        let dispatcher = Arc::new(crate::rpc_server::RpcDispatcher::new(bus));
        let mut rx = dispatcher.subscribe();
        let sink = build_gate_line_sink("cli-agy".to_string(), Arc::clone(&dispatcher));

        // First verbose line passes; immediate second verbose line is throttled.
        sink("stderr", "   Compiling hadron-gluon v0.33.54");
        sink("stderr", "   Compiling hadron-chamber v0.33.54");
        let first = rx.try_recv().expect("first verbose line should emit GateOutput");
        assert_eq!(
            first,
            RpcPushEvent::GateOutput {
                quark: "cli-agy".to_string(),
                stream: GateStream::Stderr,
                line: "   Compiling hadron-gluon v0.33.54".to_string(),
                passed: Some(0),
                failed: Some(0),
            }
        );
        assert!(rx.try_recv().is_err(), "immediate second verbose line must be throttled");

        // Priority test lines bypass throttling and update running pass/fail counters.
        sink("stdout", "test foo::bar ... ok");
        sink("stdout", "test foo::baz ... FAILED");
        sink("stdout", "test result: FAILED. 10 passed; 2 failed; 0 ignored;");

        let ev1 = rx.try_recv().expect("case ok should emit GateOutput");
        assert_eq!(
            ev1,
            RpcPushEvent::GateOutput {
                quark: "cli-agy".to_string(),
                stream: GateStream::Stdout,
                line: "test foo::bar ... ok".to_string(),
                passed: Some(1),
                failed: Some(0),
            }
        );
        let ev2 = rx.try_recv().expect("case failed should emit GateOutput");
        assert_eq!(
            ev2,
            RpcPushEvent::GateOutput {
                quark: "cli-agy".to_string(),
                stream: GateStream::Stdout,
                line: "test foo::baz ... FAILED".to_string(),
                passed: Some(1),
                failed: Some(1),
            }
        );
        let ev3 = rx.try_recv().expect("summary line should emit GateOutput");
        assert_eq!(
            ev3,
            RpcPushEvent::GateOutput {
                quark: "cli-agy".to_string(),
                stream: GateStream::Stdout,
                line: "test result: FAILED. 10 passed; 2 failed; 0 ignored;".to_string(),
                passed: Some(10),
                failed: Some(2),
            }
        );
    }

    #[test]
    fn format_gate_advisory_reports_unwired_and_contradicted_claims_only() {
        let clean_liv = hadron_gatekeeper::LivenessReport {
            checked_symbols: 2,
            unwired: Vec::new(),
        };
        let verified_claim = hadron_gatekeeper::ClaimAuditReport {
            verdict: hadron_gatekeeper::ClaimVerdict::Verified,
            claimed_command: Some("cargo test".into()),
            narrowed_scope: None,
            detail: "report claims a pass; gate passed".into(),
        };
        assert!(format_gate_advisory("q", Some(&clean_liv), Some(&verified_claim), &[]).is_none());

        let unwired_liv = hadron_gatekeeper::LivenessReport {
            checked_symbols: 3,
            unwired: vec![hadron_gatekeeper::UnwiredSymbol {
                symbol: "dead_helper".into(),
                kind: "fn".into(),
                file_path: "crates/x/src/lib.rs".into(),
                line_number: 42,
                reexport_only: true,
            }],
        };
        let bad_claim = hadron_gatekeeper::ClaimAuditReport {
            verdict: hadron_gatekeeper::ClaimVerdict::Contradicted,
            claimed_command: Some("cargo test -p x".into()),
            narrowed_scope: None,
            detail: "report claims a pass but the gate FAILED".into(),
        };
        let rule_warn = vec![hadron_gatekeeper::InvariantViolation {
            rule_name: "Flag FIXME".into(),
            file_path: "src/lib.rs".into(),
            line_number: 9,
            snippet: "// FIXME: fix — Track FIXME".into(),
        }];
        let msg = format_gate_advisory("q", Some(&unwired_liv), Some(&bad_claim), &rule_warn)
            .expect("advisory expected");
        assert!(msg.contains("Rule 1 Liveness Advisory"));
        assert!(msg.contains("dead_helper"));
        assert!(msg.contains("(re-exported only)"));
        assert!(msg.contains("Evidence Claim Advisory"));
        assert!(msg.contains("gate FAILED"));
        assert!(msg.contains("Project Gate Rule Advisory"));
        assert!(msg.contains("Flag FIXME"));

        let stale_claim = hadron_gatekeeper::ClaimAuditReport {
            verdict: hadron_gatekeeper::ClaimVerdict::StaleEvidence,
            claimed_command: Some("cargo test --workspace".into()),
            narrowed_scope: None,
            detail: "evidence [ev-1] predates HEAD commit (100s < 200s)".into(),
        };
        let stale_msg = format_gate_advisory("q", Some(&clean_liv), Some(&stale_claim), &[])
            .expect("stale evidence advisory expected");
        assert!(stale_msg.contains("Evidence Claim Advisory (StaleEvidence)"));
        assert!(stale_msg.contains("evidence [ev-1] predates HEAD commit"));
    }

    #[test]
    fn extract_structured_diagnostics_does_not_classify_cargo_summary_as_compiler_error() {
        let test_output = "\
running 1 test
test worktree::tests::some_test ... FAILED

failures:

---- worktree::tests::some_test stdout ----
thread 'worktree::tests::some_test' panicked at crates/hadron-gluon/src/worktree.rs:2418:9:
assertion `left == right` failed
  left: 1
 right: 2

failures:
    worktree::tests::some_test

test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out

error: test failed, to rerun pass `-p hadron-gluon --lib`
error: 1 target failed:
error: doctest failed, to rerun pass `-p hadron-gluon --doc`
";
        let diag = extract_structured_diagnostics(test_output);
        assert_eq!(diag.primary_kind, DiagnosticErrorKind::TestFailure);
        assert!(
            diag.suggested_remediation.contains("cargo test"),
            "expected test remediation, got: {}",
            diag.suggested_remediation
        );
        assert!(
            !diag.items.iter().any(|it| it.kind == DiagnosticErrorKind::CompilerError),
            "cargo summary lines must not produce CompilerError items: {:?}",
            diag.items
        );
    }

    struct CountingRunner {
        calls: std::sync::atomic::AtomicUsize,
        pass_on_call: usize,
    }

    #[async_trait::async_trait]
    impl crate::merge::MergeRunner for CountingRunner {
        async fn tests(&self, _wt: &crate::worktree::Worktree) -> anyhow::Result<(bool, String)> {
            let n = self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
            if n >= self.pass_on_call {
                Ok((true, "test result: ok. 1 passed; 0 failed".into()))
            } else {
                Ok((false, "test result: FAILED. 0 passed; 1 failed".into()))
            }
        }
        fn land(
            &self,
            _repo_root: &std::path::Path,
            _wt: &crate::worktree::Worktree,
            _base: &str,
        ) -> anyhow::Result<crate::merge::Landed> {
            Ok(crate::merge::Landed::FastForward)
        }
    }

    #[tokio::test]
    async fn run_pre_gate_ignores_failed_cache_and_retries_fresh() {
        let repo = crate::worktree::tests::git_repo();
        let q = QuarkId::new("opus");
        let wt = crate::worktree::ensure(repo.path(), &q, "01SHAD").unwrap();
        std::fs::write(wt.path.join("work.txt"), "v1\n").unwrap();
        let sha = crate::worktree::commit_turn(&wt, "opus: work").unwrap().unwrap();

        let tree = TurnTree {
            wt: wt.clone(),
            base: "main".to_string(),
            head_before: None,
            assignment: ulid::Ulid::new(),
        };
        let runner = Arc::new(CountingRunner {
            calls: std::sync::atomic::AtomicUsize::new(0),
            pass_on_call: 2,
        });
        let shadow = tokio::sync::Mutex::new(crate::engine::shadow_gate::ShadowGate::new("main"));
        let sem = Arc::new(tokio::sync::Semaphore::new(1));
        let hb_dir = repo.path().join(".hadron").join("live").join("gates");
        std::fs::create_dir_all(&hb_dir).unwrap();
        let hb = GateHeartbeat {
            dir: hb_dir,
            branch: wt.branch.clone(),
            quark: q.clone(),
            started: chrono::Utc::now(),
            stage: Arc::new(std::sync::Mutex::new(String::new())),
            timing: Arc::new(std::sync::Mutex::new(GateStageTiming::default())),
            handle: tokio::spawn(async {}),
        };

        // 1st run fails: must NOT poison ShadowGate cache for (branch, sha).
        let out1 = Engine::run_pre_gate(runner.clone(), &tree, &hb, &shadow, &sem, false, None)
            .await
            .unwrap();
        assert!(matches!(out1, PreGateOutcome::Ready { passed: false, .. }));
        drop(out1);
        assert!(shadow.lock().await.get_speculative_result(&wt.branch, &sha).is_none());

        // Defence in depth: even if a failed entry is injected into ShadowGate,
        // `run_pre_gate` must ignore it and invoke the test runner.
        let out2 = Engine::run_pre_gate(runner.clone(), &tree, &hb, &shadow, &sem, false, None)
            .await
            .unwrap();
        assert!(matches!(out2, PreGateOutcome::Ready { passed: true, .. }));
        drop(out2);
        assert_eq!(runner.calls.load(std::sync::atomic::Ordering::SeqCst), 2);

        // 3rd run hits the green cache without re-running tests.
        let out3 = Engine::run_pre_gate(runner.clone(), &tree, &hb, &shadow, &sem, false, None)
            .await
            .unwrap();
        assert!(matches!(out3, PreGateOutcome::Ready { passed: true, .. }));
        drop(out3);
        assert_eq!(runner.calls.load(std::sync::atomic::Ordering::SeqCst), 2);
    }

    fn test_heartbeat(repo: &std::path::Path, wt: &crate::worktree::Worktree) -> GateHeartbeat {
        let hb_dir = repo.join(".hadron").join("live").join("gates");
        std::fs::create_dir_all(&hb_dir).unwrap();
        GateHeartbeat {
            dir: hb_dir,
            branch: wt.branch.clone(),
            quark: wt.quark.clone(),
            started: chrono::Utc::now(),
            stage: Arc::new(std::sync::Mutex::new(String::new())),
            timing: Arc::new(std::sync::Mutex::new(GateStageTiming::default())),
            handle: tokio::spawn(async {}),
        }
    }

    #[tokio::test]
    async fn run_pre_gate_rejects_an_audit_violation_before_running_the_suite() {
        let repo = crate::worktree::tests::git_repo();
        let wt = crate::worktree::ensure(repo.path(), &QuarkId::new("opus"), "01AUDFAST").unwrap();
        let fake_secret = concat!("sk-", "ant-neverleak9876543210abcdef");
        std::fs::write(wt.path.join("key.rs"), format!("pub const K: &str = \"{fake_secret}\";\n")).unwrap();
        crate::worktree::commit_turn(&wt, "opus: secret").unwrap();

        let tree = TurnTree { wt: wt.clone(), base: "main".into(), head_before: None, assignment: ulid::Ulid::new() };
        let runner = Arc::new(CountingRunner { calls: std::sync::atomic::AtomicUsize::new(0), pass_on_call: 1 });
        let shadow = tokio::sync::Mutex::new(crate::engine::shadow_gate::ShadowGate::new("main"));
        let sem = Arc::new(tokio::sync::Semaphore::new(1));
        let hb = test_heartbeat(repo.path(), &wt);

        let out = Engine::run_pre_gate(runner.clone(), &tree, &hb, &shadow, &sem, false, None)
            .await
            .unwrap();
        match out {
            PreGateOutcome::AuditRejected { kind, reason, gate_secs } => {
                assert_eq!(kind, AuditRejectionKind::RedTeam);
                assert!(reason.starts_with("Merge gate rejected by RedTeamAuditor"), "got: {reason}");
                assert!(gate_secs >= 0.0 && gate_secs.is_finite());
            }
            _ => panic!("an audit violation must reject at the pre-gate as AuditRejected"),
        }
        assert_eq!(
            runner.calls.load(std::sync::atomic::Ordering::SeqCst),
            0,
            "the audit must fail fast, before paying for a test run"
        );
    }

    #[tokio::test]
    async fn merge_gate_blocks_custom_block_rule_and_surfaces_warn_rule_advisory_on_land() {
        use hadron_lattice::gate_rules::{
            save_project_rules, ProjectGateRule, ProjectRulesFile, RuleSeverity, RULES_SCHEMA_VERSION,
        };

        let repo = crate::worktree::tests::git_repo();
        save_project_rules(
            repo.path(),
            &ProjectRulesFile {
                schema_version: RULES_SCHEMA_VERSION,
                rules: vec![
                    ProjectGateRule {
                        id: "warn-fixme".into(),
                        name: "Flag FIXME".into(),
                        enabled: true,
                        pattern: r"\bFIXME\b".into(),
                        path_globs: vec!["**/*.rs".into()],
                        exclude_globs: vec![],
                        skip_tests: true,
                        severity: RuleSeverity::Warn,
                        message: "Track FIXME".into(),
                    },
                    ProjectGateRule {
                        id: "block-todo".into(),
                        name: "No todo!".into(),
                        enabled: true,
                        pattern: r"\btodo!\(".into(),
                        path_globs: vec!["**/*.rs".into()],
                        exclude_globs: vec![],
                        skip_tests: true,
                        severity: RuleSeverity::Block,
                        message: "Finish implementation".into(),
                    },
                ],
            },
        )
        .unwrap();

        let field_path = repo.path().join(".hadron").join("field.jsonl");
        std::fs::create_dir_all(field_path.parent().unwrap()).unwrap();
        let q = QuarkId::new("opus");
        let assign_ev = Event::new(
            Actor::Human,
            Some(q.clone()),
            Kind::Assign {
                task: "Add helper".into(),
                invariants: vec![],
            },
        );
        let mode_ev = Event::new(
            Actor::Human,
            Some(q.clone()),
            Kind::ModeSet {
                mode: hadron_gatekeeper::Mode::Bypass,
            },
        );
        hadron_lattice::io::append_event(&field_path, &assign_ev).unwrap();
        hadron_lattice::io::append_event(&field_path, &mode_ev).unwrap();

        let wt_warn = crate::worktree::ensure(repo.path(), &q, "01GATEWARN").unwrap();
        std::fs::create_dir_all(wt_warn.path.join("src")).unwrap();
        std::fs::write(wt_warn.path.join("src/warn.rs"), "// FIXME: later\npub fn ok() -> u8 { 1 }\n").unwrap();
        crate::worktree::commit_turn(&wt_warn, "opus: warn").unwrap();

        let runner = Arc::new(CountingRunner { calls: std::sync::atomic::AtomicUsize::new(0), pass_on_call: 1 });
        let engine = Engine::new(field_path.clone(), vec![], 10)
            .with_git(repo.path().to_path_buf())
            .with_merge_gate(runner.clone());

        let tree_warn = TurnTree {
            wt: wt_warn.clone(),
            base: "main".into(),
            head_before: None,
            assignment: assign_ev.id,
        };
        let parked = engine.merge_gate(&q, &tree_warn).await.unwrap();
        assert!(!parked, "Warn rule must allow clean land");

        let events = crate::field::read_events(&field_path).unwrap();
        assert!(
            events.iter().any(|e| {
                e.severity == Some(hadron_lattice::Severity::Warning)
                    && matches!(&e.kind, Kind::Message { body } if body.contains("Project Gate Rule Advisory") && body.contains("Flag FIXME"))
            }),
            "expected Project Gate Rule Advisory warning event in field, got: {events:?}"
        );

        // Now a Block rule must stop at run_pre_gate before invoking tests.
        let wt_block = crate::worktree::ensure(repo.path(), &q, "01GATEBLK").unwrap();
        std::fs::create_dir_all(wt_block.path.join("src")).unwrap();
        std::fs::write(wt_block.path.join("src/block.rs"), "pub fn bad() { todo!(); }\n").unwrap();
        crate::worktree::commit_turn(&wt_block, "opus: block").unwrap();

        let tree_block = TurnTree {
            wt: wt_block.clone(),
            base: "main".into(),
            head_before: None,
            assignment: assign_ev.id,
        };
        let calls_before = runner.calls.load(std::sync::atomic::Ordering::SeqCst);
        let parked_block = engine.merge_gate(&q, &tree_block).await.unwrap();
        assert!(parked_block, "Block rule must park/hand back the branch");
        assert_eq!(
            runner.calls.load(std::sync::atomic::Ordering::SeqCst),
            calls_before,
            "Block rule must reject before running tests"
        );
        let after_events = hadron_lattice::io::read_events(&field_path).unwrap();
        let handback_msg = after_events
            .iter()
            .rev()
            .find_map(|ev| match &ev.kind {
                Kind::Message { body } if body.contains(GATE_HANDBACK_MARKER) => Some(body.as_str()),
                _ => None,
            })
            .expect("Block rule must emit a quark hand-back message");
        assert!(handback_msg.contains("No todo!"), "{handback_msg}");
        assert!(
            !handback_msg.contains("rebasing onto"),
            "AuditRejected hand-back must not read as a rebase conflict: {handback_msg}"
        );
    }

    #[tokio::test]
    async fn land_audit_rejected_records_blocked_outcome_and_formats_without_rebase_conflict() {
        struct AuditRejectingLandRunner;

        #[async_trait::async_trait]
        impl crate::merge::MergeRunner for AuditRejectingLandRunner {
            async fn tests(&self, _wt: &crate::worktree::Worktree) -> anyhow::Result<(bool, String)> {
                Ok((true, "ok".into()))
            }
            fn land(
                &self,
                _repo_root: &std::path::Path,
                _wt: &crate::worktree::Worktree,
                _base: &str,
            ) -> anyhow::Result<crate::merge::Landed> {
                Ok(crate::merge::Landed::AuditRejected(
                    "Merge gate rejected by InvariantLinter:\n- Invariant `Test` violated".into(),
                ))
            }
        }

        let repo = crate::worktree::tests::git_repo();
        let field_path = repo.path().join(".hadron").join("field.jsonl");
        std::fs::create_dir_all(field_path.parent().unwrap()).unwrap();
        let q = QuarkId::new("opus");
        hadron_lattice::io::append_event(
            &field_path,
            &Event::new(
                Actor::Human,
                Some(q.clone()),
                Kind::ModeSet { mode: hadron_gatekeeper::Mode::Bypass },
            ),
        )
        .unwrap();
        let wt = crate::worktree::ensure(repo.path(), &q, "01LANDAUD").unwrap();
        std::fs::write(wt.path.join("clean.txt"), "ok\n").unwrap();
        crate::worktree::commit_turn(&wt, "opus: clean").unwrap();

        let tree = TurnTree { wt: wt.clone(), base: "main".into(), head_before: None, assignment: ulid::Ulid::new() };
        let engine = Engine::new(field_path.clone(), vec![], 5)
            .with_git(repo.path().to_path_buf())
            .with_merge_gate(Arc::new(AuditRejectingLandRunner));

        let parked = engine.merge_gate(&q, &tree).await.unwrap();
        assert!(parked);
        let outcome = hadron_lattice::quark_state::load_turn_outcome(
            &hadron_lattice::hadron_dir_of(&field_path),
            q.as_str(),
        )
        .unwrap()
        .expect("outcome recorded");
        assert_eq!(outcome.verdict, hadron_lattice::quark_state::TurnVerdict::Blocked);
        assert!(!outcome.summary.contains("rebasing onto"), "{}", outcome.summary);
        assert!(outcome.summary.contains("Merge gate rejected by InvariantLinter"), "{}", outcome.summary);
    }

    /// Streams a multi-crate run line by line, then (like the real runner) returns
    /// only a short tail holding the LAST crate's summary.
    struct StreamingRunner {
        calls: std::sync::atomic::AtomicUsize,
    }

    #[async_trait::async_trait]
    impl crate::merge::MergeRunner for StreamingRunner {
        async fn tests(&self, _wt: &crate::worktree::Worktree) -> anyhow::Result<(bool, String)> {
            unreachable!("the gate always streams")
        }
        async fn tests_streaming(
            &self,
            _wt: &crate::worktree::Worktree,
            sink: Option<crate::merge::GateLineSink>,
        ) -> anyhow::Result<(bool, String)> {
            self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let sink = sink.expect("run_pre_gate must always pass a tallying sink");
            for (passed, ignored) in [(724usize, 1usize), (871, 15), (304, 0)] {
                for i in 0..passed {
                    sink("stdout", &format!("test case_{i} ... ok"));
                }
                sink(
                    "stdout",
                    &format!("test result: ok. {passed} passed; 0 failed; {ignored} ignored; 0 measured; 0 filtered out"),
                );
            }
            Ok((true, "test result: ok. 304 passed; 0 failed; 0 ignored; 0 measured".into()))
        }
        fn land(
            &self,
            _repo_root: &std::path::Path,
            _wt: &crate::worktree::Worktree,
            _base: &str,
        ) -> anyhow::Result<crate::merge::Landed> {
            Ok(crate::merge::Landed::FastForward)
        }
    }

    #[tokio::test]
    async fn run_pre_gate_tallies_the_full_stream_and_keeps_it_through_the_cache() {
        let repo = crate::worktree::tests::git_repo();
        let wt = crate::worktree::ensure(repo.path(), &QuarkId::new("opus"), "01TALLY").unwrap();
        std::fs::write(wt.path.join("work.txt"), "v1\n").unwrap();
        crate::worktree::commit_turn(&wt, "opus: work").unwrap();

        let tree = TurnTree { wt: wt.clone(), base: "main".into(), head_before: None, assignment: ulid::Ulid::new() };
        let runner = Arc::new(StreamingRunner { calls: std::sync::atomic::AtomicUsize::new(0) });
        let shadow = tokio::sync::Mutex::new(crate::engine::shadow_gate::ShadowGate::new("main"));
        let sem = Arc::new(tokio::sync::Semaphore::new(1));
        let hb = test_heartbeat(repo.path(), &wt);

        for run in 1..=2 {
            let out = Engine::run_pre_gate(runner.clone(), &tree, &hb, &shadow, &sem, false, None)
                .await
                .unwrap();
            let PreGateOutcome::Ready { passed: true, tail, tally, .. } = out else {
                panic!("run {run}: expected a green Ready");
            };
            assert_eq!(
                gate_baseline_counts(tally.as_ref(), &tail),
                (Some(1899), Some(0), Some(16), vec![]),
                "run {run}: counts must cover every crate, not the 304-test tail"
            );
        }
        assert_eq!(runner.calls.load(std::sync::atomic::Ordering::SeqCst), 1, "2nd run is the cache");
    }

    #[test]
    fn gate_baseline_counts_falls_back_to_the_tail_without_a_streamed_summary() {
        let tail = "test bad ... FAILED\ntest result: FAILED. 3 passed; 1 failed; 2 ignored; 0 measured";
        let expected = (Some(3), Some(1), Some(2), vec!["bad".to_string()]);
        assert_eq!(gate_baseline_counts(None, tail), expected);
        let empty = crate::merge::GateTestTally::default();
        assert_eq!(gate_baseline_counts(Some(&empty), tail), expected);
        assert_eq!(gate_baseline_counts(None, "no summary"), (None, None, None, vec![]));
    }

    #[test]
    fn find_turn_claim_message_ignores_stale_unaddressed_messages_before_assignment() {
        let q = QuarkId::new("opus");
        let stale = Event::new(
            Actor::Quark(q.clone()),
            None,
            Kind::Message {
                body: "old turn claimed cargo test passed".into(),
            },
        );
        let assign = Event::new(
            Actor::Gluon,
            Some(q.clone()),
            Kind::Assign {
                task: "new turn".into(),
                invariants: vec![],
            },
        );
        // No post-assignment reply yet: stale unaddressed message must NOT be audited.
        assert_eq!(
            find_turn_claim_message(&[stale.clone(), assign.clone()], &q, assign.id),
            None
        );

        // An unaddressed message AFTER the assignment still matches.
        let post_unaddressed = Event::new(
            Actor::Quark(q.clone()),
            None,
            Kind::Message {
                body: "post-assign unaddressed reply".into(),
            },
        );
        assert_eq!(
            find_turn_claim_message(
                &[stale.clone(), assign.clone(), post_unaddressed.clone()],
                &q,
                assign.id
            ),
            Some("post-assign unaddressed reply")
        );

        // An explicitly answered message matches directly and takes priority over
        // any later unaddressed message (e.g. under concurrent gate JoinSet).
        let answered = Event::new(
            Actor::Quark(q.clone()),
            None,
            Kind::Message {
                body: "explicitly answered reply".into(),
            },
        )
        .with_answers(assign.id);
        let later_unaddressed = Event::new(
            Actor::Quark(q.clone()),
            None,
            Kind::Message {
                body: "later unaddressed message".into(),
            },
        );
        assert_eq!(
            find_turn_claim_message(
                &[stale, assign.clone(), post_unaddressed, answered, later_unaddressed],
                &q,
                assign.id
            ),
            Some("explicitly answered reply")
        );
    }

    #[test]
    fn safe_branch_diff_range_rejects_option_injection_and_accepts_valid_refs() {
        assert_eq!(
            safe_branch_diff_range("main", "quark/cli-agy/01ABC"),
            Some("main...quark/cli-agy/01ABC".to_string())
        );
        assert_eq!(safe_branch_diff_range("--output=/tmp/pwn", "HEAD"), None);
        assert_eq!(safe_branch_diff_range("main", "--output=/tmp/pwn"), None);
        assert_eq!(safe_branch_diff_range("main", ""), None);
    }

    #[test]
    fn format_scope_mismatch_remediation_detects_lib_and_bin_only_mismatches() {
        let gate_cmd = "cargo test -p hadron -p hadron-gluon";
        let lib_claim = hadron_gatekeeper::audit_evidence_claims(
            "- **Evidence**: `cargo test -p hadron --lib` -> test result: ok. 10 passed; 0 failed",
            false,
            gate_cmd,
        );
        let lib_note = format_scope_mismatch_remediation(Some(&lib_claim), gate_cmd)
            .expect("expected --lib scope mismatch remediation");
        assert!(lib_note.contains("### Test Scope Mismatch (Action Required)"));
        assert!(lib_note.contains("`--lib`-only"));
        assert!(lib_note.contains("`cargo test -p hadron --lib`"));
        assert!(lib_note.contains(&format!("`{gate_cmd}`")));

        let bin_claim = hadron_gatekeeper::audit_evidence_claims(
            "- **Evidence**: `cargo test -p hadron --bin hadron` -> test result: ok. 2 passed; 0 failed",
            false,
            gate_cmd,
        );
        let bin_note = format_scope_mismatch_remediation(Some(&bin_claim), gate_cmd)
            .expect("expected --bin scope mismatch remediation");
        assert!(bin_note.contains("`--bin`-only"));
        assert!(bin_note.contains(&format!("`{gate_cmd}`")));

        let full_claim = hadron_gatekeeper::audit_evidence_claims(
            "- **Evidence**: `cargo test -p hadron -p hadron-gluon` -> test result: ok. 10 passed; 0 failed",
            false,
            gate_cmd,
        );
        assert_eq!(
            format_scope_mismatch_remediation(Some(&full_claim), gate_cmd),
            None
        );
        assert_eq!(
            format_scope_mismatch_remediation(Some(&lib_claim), "   "),
            None
        );
        assert_eq!(format_scope_mismatch_remediation(None, gate_cmd), None);
    }

    #[test]
    fn format_scope_mismatch_remediation_covers_all_five_narrowed_scope_variants() {
        use hadron_gatekeeper::NarrowedScope;

        let gate_cmd = "cargo test --workspace";
        let cases = [
            (
                "`cargo test -p hadron --bin hadron` -> test result: ok",
                NarrowedScope::BinOnly,
                "`--bin`-only",
            ),
            (
                "`cargo test -p hadron --lib` -> test result: ok",
                NarrowedScope::LibOnly,
                "`--lib`-only",
            ),
            (
                "`cargo test -p hadron --test smoke` -> test result: ok",
                NarrowedScope::TestTargetOnly,
                "`--test`-scoped",
            ),
            (
                "`cargo test -p hadron my_filter` -> test result: ok",
                NarrowedScope::PositionalFilter,
                "filtered",
            ),
            (
                "`cargo test --workspace --no-fail-fast` -> test result: ok",
                NarrowedScope::NoFailFast,
                "`--no-fail-fast`",
            ),
        ];
        for (ev_line, expected_scope, expected_label) in cases {
            let claim = hadron_gatekeeper::audit_evidence_claims(
                &format!("- **Evidence**: {ev_line}"),
                false,
                gate_cmd,
            );
            assert_eq!(claim.narrowed_scope, Some(expected_scope));
            let remediation = format_scope_mismatch_remediation(Some(&claim), gate_cmd)
                .expect("expected remediation for narrowed scope");
            assert!(
                remediation.contains(expected_label),
                "missing {expected_label} in {remediation}"
            );
            assert!(remediation.contains(&format!("`{gate_cmd}`")));
        }

        // Typed field drives remediation directly without brittle prose substring checks.
        let typed_only = hadron_gatekeeper::ClaimAuditReport {
            verdict: hadron_gatekeeper::ClaimVerdict::Contradicted,
            claimed_command: Some("cargo test -p a --test t".into()),
            narrowed_scope: Some(NarrowedScope::TestTargetOnly),
            detail: "synthetic mismatch".into(),
        };
        let typed_note = format_scope_mismatch_remediation(Some(&typed_only), gate_cmd)
            .expect("typed narrowed_scope must produce remediation");
        assert!(typed_note.contains("`--test`-scoped"));
    }

    #[tokio::test]
    async fn merge_gate_injects_scope_mismatch_remediation_into_tests_failed_handback() {
        let repo = crate::worktree::tests::git_repo();
        // Add a Cargo.toml so `detect_affected_runner` selects `cargo test`.
        std::fs::write(
            repo.path().join("Cargo.toml"),
            "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
        )
        .unwrap();
        let _ = crate::snapshot::git(repo.path(), &["add", "Cargo.toml"]).unwrap();
        let _ = crate::snapshot::git(repo.path(), &["commit", "-m", "add manifest"]).unwrap();

        let field_path = repo.path().join(".hadron").join("field.jsonl");
        std::fs::create_dir_all(field_path.parent().unwrap()).unwrap();
        let q = QuarkId::new("opus");
        let assign_ev = Event::new(
            Actor::Human,
            Some(q.clone()),
            Kind::Assign {
                task: "Fix integration test".into(),
                invariants: vec![],
            },
        );
        let mode_ev = Event::new(
            Actor::Human,
            Some(q.clone()),
            Kind::ModeSet {
                mode: hadron_gatekeeper::Mode::Bypass,
            },
        );
        let reply_ev = Event::new(
            Actor::Quark(q.clone()),
            None,
            Kind::Message {
                body: "**Done**: updated code\n\n- **Evidence**: `cargo test -p demo --lib` -> test result: ok. 3 passed; 0 failed".into(),
            },
        )
        .with_answers(assign_ev.id);
        hadron_lattice::io::append_event(&field_path, &assign_ev).unwrap();
        hadron_lattice::io::append_event(&field_path, &mode_ev).unwrap();
        hadron_lattice::io::append_event(&field_path, &reply_ev).unwrap();

        let wt = crate::worktree::ensure(repo.path(), &q, "01SCOPEMIS").unwrap();
        std::fs::create_dir_all(wt.path.join("src")).unwrap();
        std::fs::write(wt.path.join("src/lib.rs"), "pub fn demo() -> u8 { 1 }\n").unwrap();
        crate::worktree::commit_turn(&wt, "opus: lib change").unwrap();

        let (gate_prog, gate_args) = crate::merge::detect_affected_runner(&wt.path, "main");
        let expected_gate_cmd = if gate_args.is_empty() {
            gate_prog.to_string()
        } else {
            format!("{gate_prog} {}", gate_args.join(" "))
        };

        let runner = Arc::new(CountingRunner {
            calls: std::sync::atomic::AtomicUsize::new(0),
            pass_on_call: 99, // always fail
        });
        let engine = Engine::new(field_path.clone(), vec![], 10)
            .with_git(repo.path().to_path_buf())
            .with_merge_gate(runner);

        let tree = TurnTree {
            wt,
            base: "main".into(),
            head_before: None,
            assignment: assign_ev.id,
        };
        let parked = engine.merge_gate(&q, &tree).await.unwrap();
        assert!(parked, "failing tests must park/hand back the branch");

        let events = crate::field::read_events(&field_path).unwrap();
        let handback_body = events
            .iter()
            .rev()
            .find_map(|e| {
                if Engine::is_gate_handback(e, &q, assign_ev.id) {
                    if let Kind::Message { body } = &e.kind {
                        return Some(body.as_str());
                    }
                }
                None
            })
            .expect("expected gate hand-back event in field");
        assert!(
            handback_body.contains("### Test Scope Mismatch (Action Required)"),
            "expected scope mismatch section in hand-back: {handback_body}"
        );
        assert!(
            handback_body.contains("`--lib`-only"),
            "expected --lib-only diagnostic in hand-back: {handback_body}"
        );
        assert!(
            handback_body.contains(&format!("`{expected_gate_cmd}`")),
            "expected full failing gate command `{expected_gate_cmd}` in hand-back: {handback_body}"
        );
    }

    #[test]
    fn gate_stage_timing_formats_compact_footer_and_preserves_leading_line() {
        let empty = GateStageTiming::default();
        assert_eq!(empty.format_compact(), None);

        let timing = GateStageTiming {
            rebase_ms: Some(12),
            audit_ms: Some(38),
            test_ms: Some(84_230),
            scope: Some("specific(hadron-gluon)".to_string()),
        };
        assert_eq!(
            timing.format_compact().as_deref(),
            Some("rebase 12ms · audit 38ms · test 84.2s · scope: specific(hadron-gluon)")
        );

        let diag = extract_structured_diagnostics(
            "error[E0308]: mismatched types\n  --> src/lib.rs:4:5\n",
        );
        assert_eq!(diag.primary_kind, DiagnosticErrorKind::CompilerError);
        assert!(
            diag.minimized_summary
                .as_deref()
                .is_some_and(|s| s.contains("error[E0308]")),
            "expected compiler error in minimized summary: {:?}",
            diag.minimized_summary
        );
        assert!(
            !diag.items.iter().any(|it| it.kind == DiagnosticErrorKind::TestFailure),
            "compiler error must not be duplicated as TestFailure: {:?}",
            diag.items
        );
    }

    #[test]
    fn read_bounded_block_conflict_source_enforces_size_cap() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("sample.rs");
        std::fs::write(&file, "fn ok() {}\n").unwrap();

        assert_eq!(
            read_bounded_block_conflict_source(&file, 64).as_deref(),
            Some("fn ok() {}\n")
        );
        assert_eq!(read_bounded_block_conflict_source(&file, 4), None);
        assert_eq!(
            read_bounded_block_conflict_source(&dir.path().join("missing.rs"), 64),
            None
        );
    }
}

