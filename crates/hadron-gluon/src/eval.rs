//! Deterministic trajectory evaluation harness for `field.jsonl` transcripts.
//!
//! Replays recorded field events offline (zero LLM calls) to compute routing,
//! skill selection, prompt-cache efficiency, and merge-gate metrics, and supports
//! comparing a candidate transcript against a saved baseline report.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

use anyhow::Context;
use hadron_lattice::{
    Actor, EnergyState, Event, Flavor, GateVerdict, Kind, QuarkCard, QuarkId, QuarkState, Team,
    WorkerReceipt,
};
use serde::{Deserialize, Serialize};
use ulid::Ulid;

use crate::engine::GATE_HANDBACK_MARKER;
use crate::router::{
    human_mentions, is_broadcast_turn, parse_all_addressees, task_names_card_specifically,
};
use crate::skills::{
    has_explicit_worktree_skill, is_implementation_gated_skill, is_non_worktree_turn, load_skills,
    select, select_for_turn_with_explicit, ResolvedSkill, TurnPosture,
};

/// Schema version for serialized [`TrajectoryEvalReport`] JSON baselines.
pub const EVAL_SCHEMA_VERSION: u32 = 1;

/// A detected duplicate wake where the same actor was assigned/woken more than once
/// for the same underlying human message or `@team` broadcast.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DoubleWakeIncident {
    pub actor: QuarkId,
    pub root_event_id: Ulid,
    pub reason: String,
    pub wake_event_ids: Vec<Ulid>,
}

/// A detected skill selection misfire during transcript replay.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillMisfire {
    pub actor: QuarkId,
    pub event_id: Ulid,
    pub skill_id: String,
    pub reason: String,
}

/// Aggregate token spend totals extracted from `Event.usage` across the transcript.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpendTotals {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_write_tokens: u64,
    pub turns_with_usage: usize,
    pub turns_with_cache_telemetry: usize,
}

/// Aggregate merge-gate verdict counts across the transcript.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct GateSummary {
    pub passed: usize,
    pub blocked: usize,
    pub pass_rate: Option<f64>,
    #[serde(default)]
    pub red_team_blocks: usize,
    #[serde(default)]
    pub invariant_lint_blocks: usize,
    #[serde(default)]
    pub rebase_conflicts: usize,
    #[serde(default)]
    pub test_failures: usize,
    #[serde(default)]
    pub audit_blocks: usize,
}

/// Percentile latency summary (in seconds) computed from field event telemetry.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct LatencySummary {
    pub samples: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub p50_secs: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub p90_secs: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_secs: Option<f64>,
}

impl LatencySummary {
    /// Compute deterministic linear-interpolated `p50`, `p90`, and `max` latency
    /// statistics (in seconds) from finite non-negative samples.
    pub fn from_samples(raw: &[f64]) -> Self {
        let mut sorted: Vec<f64> = raw
            .iter()
            .copied()
            .filter(|v| v.is_finite() && *v >= 0.0)
            .collect();
        if sorted.is_empty() {
            return Self::default();
        }
        sorted.sort_by(f64::total_cmp);
        let max_secs = sorted.last().copied();
        Self {
            samples: sorted.len(),
            p50_secs: percentile_sorted(&sorted, 0.50),
            p90_secs: percentile_sorted(&sorted, 0.90),
            max_secs,
        }
    }
}

fn percentile_sorted(sorted: &[f64], p: f64) -> Option<f64> {
    if sorted.is_empty() {
        return None;
    }
    if sorted.len() == 1 {
        return Some(sorted[0]);
    }
    let pos = p.clamp(0.0, 1.0) * (sorted.len() - 1) as f64;
    let lo = pos.floor() as usize;
    let hi = pos.ceil() as usize;
    let frac = pos - lo as f64;
    Some(sorted[lo] + frac * (sorted[hi] - sorted[lo]))
}

fn format_latency_summary(summary: &LatencySummary) -> String {
    match (summary.p50_secs, summary.p90_secs, summary.max_secs) {
        (Some(p50), Some(p90), Some(max)) if summary.samples > 0 => {
            format!("{p50:.1}s / {p90:.1}s / {max:.1}s ({})", summary.samples)
        }
        _ => format!("n/a ({})", summary.samples),
    }
}

fn format_reliability_breakdown(counts: &BTreeMap<String, usize>, limit: usize) -> String {
    let mut entries: Vec<(&str, usize)> = counts.iter().map(|(k, &v)| (k.as_str(), v)).collect();
    entries.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(b.0)));
    let shown: Vec<String> = entries
        .iter()
        .take(limit)
        .map(|(k, v)| format!("`{k}`: {v}"))
        .collect();
    let extra = entries
        .len()
        .saturating_sub(limit);
    if extra > 0 {
        format!("{} (+{extra} more)", shown.join(", "))
    } else {
        shown.join(", ")
    }
}

/// Aggregate runtime reliability and advisory counters across the transcript.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuntimeReliabilitySummary {
    pub turn_errors: usize,
    pub stream_error_retries: usize,
    pub quota_depleted_skips: usize,
    pub worktree_errors: usize,
    pub liveness_advisories: usize,
    pub evidence_claim_advisories: usize,
    #[serde(default)]
    pub orchestrator_recoveries: usize,
    #[serde(default)]
    pub orchestrator_halts: usize,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub turn_errors_by_class: BTreeMap<String, usize>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub liveness_advisory_symbols: BTreeMap<String, usize>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub evidence_advisory_reasons: BTreeMap<String, usize>,
}

/// Per-quark trajectory breakdown metrics extracted from `field.jsonl`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct QuarkEvalSummary {
    pub turns: usize,
    pub turn_errors: usize,
    pub gate_passed: usize,
    pub gate_blocked: usize,
    pub spend: SpendTotals,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_hit_ratio: Option<f64>,
    #[serde(default)]
    pub turn_latency: LatencySummary,
}

/// Deterministic evaluation summary for a `field.jsonl` trajectory.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TrajectoryEvalReport {
    pub schema_version: u32,
    pub total_events: usize,
    pub total_turns: usize,
    pub human_messages: usize,
    pub broadcast_count: usize,
    pub double_wake_incidents: Vec<DoubleWakeIncident>,
    pub skill_histogram: BTreeMap<String, usize>,
    pub turns_without_skill: usize,
    pub skill_misfires: Vec<SkillMisfire>,
    #[serde(default)]
    pub selector_version_drift: Vec<SkillMisfire>,
    pub legacy_misfires_prevented: usize,
    pub spend: SpendTotals,
    pub cache_hit_ratio: Option<f64>,
    pub gate: GateSummary,
    #[serde(default)]
    pub reliability: RuntimeReliabilitySummary,
    #[serde(default)]
    pub turn_latency: LatencySummary,
    #[serde(default)]
    pub gate_latency: LatencySummary,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub per_quark: BTreeMap<String, QuarkEvalSummary>,
}

/// Signed metric delta between a baseline [`TrajectoryEvalReport`] and a candidate report.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EvalDelta {
    pub total_events_delta: isize,
    pub total_turns_delta: isize,
    pub human_messages_delta: isize,
    pub broadcast_count_delta: isize,
    pub double_wake_delta: isize,
    pub skill_misfires_delta: isize,
    #[serde(default)]
    pub selector_version_drift_delta: isize,
    pub legacy_misfires_prevented_delta: isize,
    pub input_tokens_delta: i64,
    pub output_tokens_delta: i64,
    pub cache_read_tokens_delta: i64,
    pub cache_write_tokens_delta: i64,
    pub cache_hit_ratio_delta: Option<f64>,
    pub gate_passed_delta: isize,
    pub gate_blocked_delta: isize,
    #[serde(default)]
    pub audit_blocks_delta: isize,
    pub gate_pass_rate_delta: Option<f64>,
    #[serde(default)]
    pub turn_errors_delta: isize,
    #[serde(default)]
    pub stream_error_retries_delta: isize,
    #[serde(default)]
    pub quota_depleted_skips_delta: isize,
    #[serde(default)]
    pub worktree_errors_delta: isize,
    #[serde(default)]
    pub liveness_advisories_delta: isize,
    #[serde(default)]
    pub evidence_claim_advisories_delta: isize,
    #[serde(default)]
    pub orchestrator_recoveries_delta: isize,
    #[serde(default)]
    pub orchestrator_halts_delta: isize,
    #[serde(default)]
    pub turn_latency_p50_delta: Option<f64>,
    #[serde(default)]
    pub gate_latency_p50_delta: Option<f64>,
    pub skill_histogram_delta: BTreeMap<String, isize>,
}

/// Combined JSON output when `--baseline` and `--json` are both supplied.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EvalComparisonOutput {
    pub report: TrajectoryEvalReport,
    pub delta: EvalDelta,
}

impl TrajectoryEvalReport {
    /// Serialize this report to pretty-printed JSON.
    pub fn to_json_pretty(&self) -> anyhow::Result<String> {
        serde_json::to_string_pretty(self).context("serializing TrajectoryEvalReport")
    }

    /// Format this report as a concise Markdown summary.
    pub fn to_markdown(&self) -> String {
        let mut out = format!(
            "# Trajectory Evaluation Report ({})\n\n",
            crate::adapter::prompt::daemon_build_stamp()
        );
        out.push_str("| Metric | Value |\n|---|---|\n");
        out.push_str(&format!("| Events | {} |\n", self.total_events));
        out.push_str(&format!("| Turns | {} |\n", self.total_turns));
        out.push_str(&format!("| Human messages | {} |\n", self.human_messages));
        out.push_str(&format!("| `@team` broadcasts | {} |\n", self.broadcast_count));
        out.push_str(&format!("| Double-wake incidents | {} |\n", self.double_wake_incidents.len()));
        out.push_str(&format!("| Skill misfires | {} |\n", self.skill_misfires.len()));
        out.push_str(&format!(
            "| Selector version drift | {} |\n",
            self.selector_version_drift.len()
        ));
        out.push_str(&format!(
            "| Legacy broadcast misfires prevented | {} |\n",
            self.legacy_misfires_prevented
        ));
        out.push_str(&format!(
            "| Spend (in / out / cache_read / cache_write) | {} / {} / {} / {} |\n",
            self.spend.input_tokens,
            self.spend.output_tokens,
            self.spend.cache_read_tokens,
            self.spend.cache_write_tokens,
        ));
        let cache_str = self
            .cache_hit_ratio
            .map(|r| format!("{:.1}%", r * 100.0))
            .unwrap_or_else(|| "n/a".to_string());
        out.push_str(&format!("| Provider cache hit ratio | {cache_str} |\n"));
        let gate_rate = self
            .gate
            .pass_rate
            .map(|r| format!("{:.1}%", r * 100.0))
            .unwrap_or_else(|| "n/a".to_string());
        out.push_str(&format!(
            "| Merge gate (passed / blocked / rate) | {} / {} / {} |\n",
            self.gate.passed, self.gate.blocked, gate_rate
        ));
        out.push_str(&format!(
            "| Gate blocks (red-team / invariant / rebase / test) | {} / {} / {} / {} |\n",
            self.gate.red_team_blocks,
            self.gate.invariant_lint_blocks,
            self.gate.rebase_conflicts,
            self.gate.test_failures
        ));
        if self.gate.audit_blocks > 0 {
            out.push_str(&format!(
                "| Gate audit blocks (fail-closed) | {} |\n",
                self.gate.audit_blocks
            ));
        }
        out.push_str(&format!(
            "| Turn latency (p50 / p90 / max, n) | {} |\n",
            format_latency_summary(&self.turn_latency)
        ));
        out.push_str(&format!(
            "| Gate latency (p50 / p90 / max, n) | {} |\n",
            format_latency_summary(&self.gate_latency)
        ));
        out.push_str(&format!(
            "| Turn errors / stream retries | {} / {} |\n",
            self.reliability.turn_errors, self.reliability.stream_error_retries
        ));
        if !self.reliability.turn_errors_by_class.is_empty() {
            out.push_str(&format!(
                "| Turn errors by class | {} |\n",
                format_reliability_breakdown(&self.reliability.turn_errors_by_class, 8)
            ));
        }
        out.push_str(&format!(
            "| Quota-depleted skips / worktree errors | {} / {} |\n",
            self.reliability.quota_depleted_skips, self.reliability.worktree_errors
        ));
        out.push_str(&format!(
            "| Advisories (Rule 1 liveness / evidence claim) | {} / {} |\n",
            self.reliability.liveness_advisories, self.reliability.evidence_claim_advisories
        ));
        if !self.reliability.liveness_advisory_symbols.is_empty() {
            out.push_str(&format!(
                "| Liveness advisory symbols | {} |\n",
                format_reliability_breakdown(&self.reliability.liveness_advisory_symbols, 8)
            ));
        }
        if !self.reliability.evidence_advisory_reasons.is_empty() {
            out.push_str(&format!(
                "| Evidence advisory reasons | {} |\n",
                format_reliability_breakdown(&self.reliability.evidence_advisory_reasons, 8)
            ));
        }
        out.push_str(&format!(
            "| Orchestrator (recoveries / halts) | {} / {} |\n",
            self.reliability.orchestrator_recoveries, self.reliability.orchestrator_halts
        ));

        if !self.per_quark.is_empty() {
            out.push_str("\n## Per-Quark Breakdown\n\n");
            out.push_str(
                "| Quark | Turns | Errors | Gate (P / B) | Cache Hit | Turn p50 | Spend (in / out) |\n",
            );
            out.push_str("|---|---|---|---|---|---|---|\n");
            for (quark_id, q) in &self.per_quark {
                let q_cache = q
                    .cache_hit_ratio
                    .map(|r| format!("{:.1}%", r * 100.0))
                    .unwrap_or_else(|| "n/a".to_string());
                let q_p50 = q
                    .turn_latency
                    .p50_secs
                    .map(|s| format!("{s:.1}s"))
                    .unwrap_or_else(|| "n/a".to_string());
                out.push_str(&format!(
                    "| `{quark_id}` | {} | {} | {} / {} | {q_cache} | {q_p50} | {} / {} |\n",
                    q.turns,
                    q.turn_errors,
                    q.gate_passed,
                    q.gate_blocked,
                    q.spend.input_tokens,
                    q.spend.output_tokens,
                ));
            }
        }

        out.push_str("\n## Skill Histogram\n\n");
        if self.skill_histogram.is_empty() {
            out.push_str("- _None_ (no skills selected)\n");
        } else {
            for (skill, count) in &self.skill_histogram {
                out.push_str(&format!("- `{skill}`: {count}\n"));
            }
        }
        if self.turns_without_skill > 0 {
            out.push_str(&format!("- _No skill_: {}\n", self.turns_without_skill));
        }

        if !self.double_wake_incidents.is_empty() {
            out.push_str("\n## Double-Wake Incidents\n\n");
            for inc in &self.double_wake_incidents {
                let ids: Vec<String> = inc.wake_event_ids.iter().map(ToString::to_string).collect();
                out.push_str(&format!(
                    "- `{}` on `{}`: {} (wakes: {})\n",
                    inc.actor.as_str(),
                    inc.root_event_id,
                    inc.reason,
                    ids.join(", ")
                ));
            }
        }

        if !self.skill_misfires.is_empty() {
            out.push_str("\n## Skill Misfires\n\n");
            for mis in &self.skill_misfires {
                out.push_str(&format!(
                    "- `{}` (`{}`) selected `{}`: {}\n",
                    mis.actor.as_str(),
                    mis.event_id,
                    mis.skill_id,
                    mis.reason
                ));
            }
        }

        if !self.selector_version_drift.is_empty() {
            out.push_str("\n## Selector Version Drift\n\n");
            for drift in &self.selector_version_drift {
                out.push_str(&format!(
                    "- `{}` (`{}`) recorded `{}`: {}\n",
                    drift.actor.as_str(),
                    drift.event_id,
                    drift.skill_id,
                    drift.reason
                ));
            }
        }

        out
    }
}

impl EvalDelta {
    /// Compute the signed delta from `baseline` to `candidate` (`candidate - baseline`).
    pub fn diff(baseline: &TrajectoryEvalReport, candidate: &TrajectoryEvalReport) -> Self {
        let mut skill_histogram_delta = BTreeMap::new();
        let all_skills: HashSet<&str> = baseline
            .skill_histogram
            .keys()
            .chain(candidate.skill_histogram.keys())
            .map(String::as_str)
            .collect();
        for skill in all_skills {
            let b = baseline.skill_histogram.get(skill).copied().unwrap_or(0) as isize;
            let c = candidate.skill_histogram.get(skill).copied().unwrap_or(0) as isize;
            let d = c - b;
            if d != 0 {
                skill_histogram_delta.insert(skill.to_string(), d);
            }
        }

        Self {
            total_events_delta: candidate.total_events as isize - baseline.total_events as isize,
            total_turns_delta: candidate.total_turns as isize - baseline.total_turns as isize,
            human_messages_delta: candidate.human_messages as isize
                - baseline.human_messages as isize,
            broadcast_count_delta: candidate.broadcast_count as isize
                - baseline.broadcast_count as isize,
            double_wake_delta: candidate.double_wake_incidents.len() as isize
                - baseline.double_wake_incidents.len() as isize,
            skill_misfires_delta: candidate.skill_misfires.len() as isize
                - baseline.skill_misfires.len() as isize,
            selector_version_drift_delta: candidate.selector_version_drift.len() as isize
                - baseline.selector_version_drift.len() as isize,
            legacy_misfires_prevented_delta: candidate.legacy_misfires_prevented as isize
                - baseline.legacy_misfires_prevented as isize,
            input_tokens_delta: candidate.spend.input_tokens as i64
                - baseline.spend.input_tokens as i64,
            output_tokens_delta: candidate.spend.output_tokens as i64
                - baseline.spend.output_tokens as i64,
            cache_read_tokens_delta: candidate.spend.cache_read_tokens as i64
                - baseline.spend.cache_read_tokens as i64,
            cache_write_tokens_delta: candidate.spend.cache_write_tokens as i64
                - baseline.spend.cache_write_tokens as i64,
            cache_hit_ratio_delta: match (baseline.cache_hit_ratio, candidate.cache_hit_ratio) {
                (Some(b), Some(c)) => Some(c - b),
                _ => None,
            },
            gate_passed_delta: candidate.gate.passed as isize - baseline.gate.passed as isize,
            gate_blocked_delta: candidate.gate.blocked as isize - baseline.gate.blocked as isize,
            audit_blocks_delta: candidate.gate.audit_blocks as isize
                - baseline.gate.audit_blocks as isize,
            gate_pass_rate_delta: match (baseline.gate.pass_rate, candidate.gate.pass_rate) {
                (Some(b), Some(c)) => Some(c - b),
                _ => None,
            },
            turn_errors_delta: candidate.reliability.turn_errors as isize
                - baseline.reliability.turn_errors as isize,
            stream_error_retries_delta: candidate.reliability.stream_error_retries as isize
                - baseline.reliability.stream_error_retries as isize,
            quota_depleted_skips_delta: candidate.reliability.quota_depleted_skips as isize
                - baseline.reliability.quota_depleted_skips as isize,
            worktree_errors_delta: candidate.reliability.worktree_errors as isize
                - baseline.reliability.worktree_errors as isize,
            liveness_advisories_delta: candidate.reliability.liveness_advisories as isize
                - baseline.reliability.liveness_advisories as isize,
            evidence_claim_advisories_delta: candidate.reliability.evidence_claim_advisories
                as isize
                - baseline.reliability.evidence_claim_advisories as isize,
            orchestrator_recoveries_delta: candidate.reliability.orchestrator_recoveries as isize
                - baseline.reliability.orchestrator_recoveries as isize,
            orchestrator_halts_delta: candidate.reliability.orchestrator_halts as isize
                - baseline.reliability.orchestrator_halts as isize,
            turn_latency_p50_delta: match (
                baseline.turn_latency.p50_secs,
                candidate.turn_latency.p50_secs,
            ) {
                (Some(b), Some(c)) => Some(c - b),
                _ => None,
            },
            gate_latency_p50_delta: match (
                baseline.gate_latency.p50_secs,
                candidate.gate_latency.p50_secs,
            ) {
                (Some(b), Some(c)) => Some(c - b),
                _ => None,
            },
            skill_histogram_delta,
        }
    }

    /// Format this delta as a concise Markdown comparison section.
    pub fn to_markdown(&self) -> String {
        let mut out = String::from("\n## Baseline Delta\n\n| Metric | Delta |\n|---|---|\n");
        out.push_str(&format!("| Events | {:+} |\n", self.total_events_delta));
        out.push_str(&format!("| Turns | {:+} |\n", self.total_turns_delta));
        out.push_str(&format!("| Double-wake incidents | {:+} |\n", self.double_wake_delta));
        out.push_str(&format!("| Skill misfires | {:+} |\n", self.skill_misfires_delta));
        out.push_str(&format!(
            "| Selector version drift | {:+} |\n",
            self.selector_version_drift_delta
        ));
        out.push_str(&format!(
            "| Legacy misfires prevented | {:+} |\n",
            self.legacy_misfires_prevented_delta
        ));
        out.push_str(&format!(
            "| Input / Output / Cache Read tokens | {:+} / {:+} / {:+} |\n",
            self.input_tokens_delta, self.output_tokens_delta, self.cache_read_tokens_delta
        ));
        if let Some(d) = self.cache_hit_ratio_delta {
            out.push_str(&format!("| Cache hit ratio | {:+.1} pp |\n", d * 100.0));
        }
        out.push_str(&format!(
            "| Gate passed / blocked | {:+} / {:+} |\n",
            self.gate_passed_delta, self.gate_blocked_delta
        ));
        if self.audit_blocks_delta != 0 {
            out.push_str(&format!(
                "| Gate audit blocks (fail-closed) | {:+} |\n",
                self.audit_blocks_delta
            ));
        }
        if let Some(d) = self.gate_pass_rate_delta {
            out.push_str(&format!("| Gate pass rate | {:+.1} pp |\n", d * 100.0));
        }
        out.push_str(&format!(
            "| Turn errors / stream retries | {:+} / {:+} |\n",
            self.turn_errors_delta, self.stream_error_retries_delta
        ));
        out.push_str(&format!(
            "| Quota-depleted skips / worktree errors | {:+} / {:+} |\n",
            self.quota_depleted_skips_delta, self.worktree_errors_delta
        ));
        out.push_str(&format!(
            "| Advisories (Rule 1 liveness / evidence claim) | {:+} / {:+} |\n",
            self.liveness_advisories_delta, self.evidence_claim_advisories_delta
        ));
        out.push_str(&format!(
            "| Orchestrator (recoveries / halts) | {:+} / {:+} |\n",
            self.orchestrator_recoveries_delta, self.orchestrator_halts_delta
        ));
        if let Some(d) = self.turn_latency_p50_delta {
            out.push_str(&format!("| Turn latency p50 | {:+.1}s |\n", d));
        }
        if let Some(d) = self.gate_latency_p50_delta {
            out.push_str(&format!("| Gate latency p50 | {:+.1}s |\n", d));
        }
        if !self.skill_histogram_delta.is_empty() {
            out.push_str("\n### Skill Histogram Delta\n\n");
            for (skill, delta) in &self.skill_histogram_delta {
                out.push_str(&format!("- `{skill}`: {delta:+}\n"));
            }
        }
        out
    }
}

/// Replay `events` deterministically against `roster` and `skills` and produce a
/// [`TrajectoryEvalReport`].
pub fn evaluate_field_events(
    events: &[Event],
    roster: &[QuarkCard],
    skills: &[ResolvedSkill],
) -> TrajectoryEvalReport {
    let by_id: HashMap<Ulid, &Event> = events.iter().map(|e| (e.id, e)).collect();
    let mut broadcast_ids: HashSet<Ulid> = HashSet::new();
    let mut human_messages = 0usize;
    let mut unique_turns: HashSet<Ulid> = HashSet::new();
    let mut excited_count = 0usize;
    let mut assign_count = 0usize;
    let mut quark_message_count = 0usize;
    let mut quark_unique_turns: BTreeMap<String, HashSet<Ulid>> = BTreeMap::new();
    let mut quark_excited: BTreeMap<String, usize> = BTreeMap::new();
    let mut quark_assigns: BTreeMap<String, usize> = BTreeMap::new();
    let mut quark_messages: BTreeMap<String, usize> = BTreeMap::new();
    let mut quark_errors: BTreeMap<String, usize> = BTreeMap::new();

    for e in events {
        if let Some(turn_id) = e.turn {
            unique_turns.insert(turn_id);
            if let Actor::Quark(q) = &e.from {
                quark_unique_turns
                    .entry(q.as_str().to_string())
                    .or_default()
                    .insert(turn_id);
            }
        }
        match &e.kind {
            Kind::Message { body } => {
                if e.from == Actor::Human {
                    human_messages += 1;
                    if is_broadcast_turn(body) {
                        broadcast_ids.insert(e.id);
                    }
                } else if let Actor::Quark(q) = &e.from {
                    quark_message_count += 1;
                    *quark_messages.entry(q.as_str().to_string()).or_insert(0) += 1;
                }
            }
            Kind::Status { state } => match state {
                QuarkState::Excited => {
                    excited_count += 1;
                    if let Actor::Quark(q) = &e.from {
                        *quark_excited.entry(q.as_str().to_string()).or_insert(0) += 1;
                    }
                }
                QuarkState::Error => {
                    if let Actor::Quark(q) = &e.from {
                        *quark_errors.entry(q.as_str().to_string()).or_insert(0) += 1;
                    }
                }
                _ => {}
            },
            Kind::Assign { .. } => {
                assign_count += 1;
                if let Some(target) = &e.to {
                    *quark_assigns.entry(target.as_str().to_string()).or_insert(0) += 1;
                }
            }
            _ => {}
        }
    }

    let total_turns = if !unique_turns.is_empty() || excited_count > 0 {
        unique_turns.len().max(excited_count)
    } else {
        assign_count.max(quark_message_count)
    };

    let double_wake_incidents = detect_double_wakes(events, &by_id, &broadcast_ids);
    let (
        skill_histogram,
        turns_without_skill,
        skill_misfires,
        selector_version_drift,
        legacy_misfires_prevented,
    ) = evaluate_skills(events, &by_id, &broadcast_ids, roster, skills);
    let (spend, per_quark_spend) = aggregate_spend_with_per_quark(events);
    let cache_hit_ratio = compute_cache_hit_ratio(&spend);
    let (gate, per_quark_gates) = evaluate_gate_outcomes_with_per_quark(events);
    let reliability = evaluate_reliability(events);
    let (turn_samples, per_quark_turn_samples) = extract_turn_latency_samples_by_quark(events);
    let turn_latency = LatencySummary::from_samples(&turn_samples);
    let gate_latency = LatencySummary::from_samples(&extract_gate_latency_samples(events));

    let mut quark_ids: BTreeMap<String, ()> = BTreeMap::new();
    for id in quark_unique_turns
        .keys()
        .chain(quark_excited.keys())
        .chain(quark_assigns.keys())
        .chain(quark_messages.keys())
        .chain(quark_errors.keys())
        .chain(per_quark_spend.keys())
        .chain(per_quark_gates.keys())
        .chain(per_quark_turn_samples.keys())
    {
        quark_ids.entry(id.clone()).or_insert(());
    }

    let mut per_quark = BTreeMap::new();
    for id in quark_ids.into_keys() {
        let u_turns = quark_unique_turns.get(&id).map_or(0, HashSet::len);
        let q_exc = quark_excited.get(&id).copied().unwrap_or(0);
        let q_ass = quark_assigns.get(&id).copied().unwrap_or(0);
        let q_msg = quark_messages.get(&id).copied().unwrap_or(0);
        let turns = if u_turns > 0 || q_exc > 0 {
            u_turns.max(q_exc)
        } else {
            q_ass.max(q_msg)
        };
        let turn_errors = quark_errors.get(&id).copied().unwrap_or(0);
        let (gate_passed, gate_blocked) = per_quark_gates.get(&id).copied().unwrap_or((0, 0));
        let q_spend = per_quark_spend.get(&id).cloned().unwrap_or_default();
        let q_cache_hit_ratio = compute_cache_hit_ratio(&q_spend);
        let q_turn_latency = per_quark_turn_samples
            .get(&id)
            .map(|samples| LatencySummary::from_samples(samples))
            .unwrap_or_default();
        per_quark.insert(
            id,
            QuarkEvalSummary {
                turns,
                turn_errors,
                gate_passed,
                gate_blocked,
                spend: q_spend,
                cache_hit_ratio: q_cache_hit_ratio,
                turn_latency: q_turn_latency,
            },
        );
    }

    TrajectoryEvalReport {
        schema_version: EVAL_SCHEMA_VERSION,
        total_events: events.len(),
        total_turns,
        human_messages,
        broadcast_count: broadcast_ids.len(),
        double_wake_incidents,
        skill_histogram,
        turns_without_skill,
        skill_misfires,
        selector_version_drift,
        legacy_misfires_prevented,
        spend,
        cache_hit_ratio,
        gate,
        reliability,
        turn_latency,
        gate_latency,
        per_quark,
    }
}

/// Evaluate a `field.jsonl` file on disk using the resolved team roster and skill corpus.
pub fn evaluate_field_file(
    field_path: &Path,
    explicit_team: Option<&Path>,
) -> anyhow::Result<TrajectoryEvalReport> {
    if !field_path.is_file() {
        anyhow::bail!("field file not found: {}", field_path.display());
    }
    evaluate_field_files(&[field_path.to_path_buf()], field_path, explicit_team)
}

/// Evaluate the active `field_path` plus up to `recent_archives` newest archived
/// `.hadron/sessions/*/field.jsonl` files, aggregating all metrics into one report.
pub fn evaluate_field_with_recent(
    field_path: &Path,
    explicit_team: Option<&Path>,
    recent_archives: usize,
) -> anyhow::Result<TrajectoryEvalReport> {
    let paths = collect_recent_field_paths(field_path, recent_archives);
    if paths.is_empty() {
        anyhow::bail!("field file not found: {}", field_path.display());
    }
    evaluate_field_files(&paths, field_path, explicit_team)
}

/// Evaluate up to `recent_archives` newest archived `.hadron/sessions/*/field.jsonl`
/// files strictly excluding the active `field_path`.
///
/// Returns `Ok(None)` when `recent_archives == 0` or no archived session files exist.
/// When archives exist, returns `Ok(Some((archived_session_count, report)))` where
/// `archived_session_count` is guaranteed non-zero by [`std::num::NonZeroUsize`].
pub fn evaluate_recent_archives_only(
    field_path: &Path,
    explicit_team: Option<&Path>,
    recent_archives: usize,
) -> anyhow::Result<Option<(std::num::NonZeroUsize, TrajectoryEvalReport)>> {
    let paths = collect_recent_archive_paths(field_path, recent_archives);
    let Some(count) = std::num::NonZeroUsize::new(paths.len()) else {
        return Ok(None);
    };
    let report = evaluate_field_files(&paths, field_path, explicit_team)?;
    Ok(Some((count, report)))
}

/// Discover up to `recent_archives` newest `.hadron/sessions/*/field.jsonl` files
/// (ordered oldest-to-newest), strictly excluding `field_path` itself.
pub(crate) fn collect_recent_archive_paths(
    field_path: &Path,
    recent_archives: usize,
) -> Vec<PathBuf> {
    if recent_archives == 0 {
        return Vec::new();
    }
    let active_canon = std::fs::canonicalize(field_path).ok();
    let hadron_dir = hadron_lattice::hadron_dir_of(field_path);
    let sessions_dir = hadron_dir.join("sessions");
    let mut archived: Vec<(String, PathBuf)> = Vec::new();
    if let Ok(entries) = std::fs::read_dir(&sessions_dir) {
        for entry in entries.flatten() {
            let dir = entry.path();
            if !dir.is_dir() {
                continue;
            }
            let archived_field = dir.join("field.jsonl");
            if !archived_field.is_file() {
                continue;
            }
            let is_active = archived_field == field_path
                || (active_canon.is_some()
                    && std::fs::canonicalize(&archived_field).ok() == active_canon);
            if is_active {
                continue;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            archived.push((name, archived_field));
        }
    }
    archived.sort_by(|a, b| b.0.cmp(&a.0));
    archived.truncate(recent_archives);
    archived.reverse();
    archived.into_iter().map(|(_, p)| p).collect()
}

/// Discover up to `recent_archives` newest `.hadron/sessions/*/field.jsonl` files
/// (ordered oldest-to-newest) followed by `field_path` itself if present.
pub(crate) fn collect_recent_field_paths(
    field_path: &Path,
    recent_archives: usize,
) -> Vec<PathBuf> {
    let mut paths = collect_recent_archive_paths(field_path, recent_archives);
    if field_path.is_file() {
        paths.push(field_path.to_path_buf());
    }
    paths
}

fn evaluate_field_files(
    field_paths: &[PathBuf],
    anchor_field_path: &Path,
    explicit_team: Option<&Path>,
) -> anyhow::Result<TrajectoryEvalReport> {
    let mut session_events: Vec<Vec<Event>> = Vec::with_capacity(field_paths.len());
    for path in field_paths {
        let events = crate::field::read_events(path)
            .with_context(|| format!("reading field events from {}", path.display()))?;
        session_events.push(events);
    }

    let team_path = explicit_team
        .map(PathBuf::from)
        .or_else(|| hadron_lattice::repo_team_for_field(anchor_field_path))
        .or_else(|| {
            hadron_lattice::team_config_path()
                .filter(|p| p.exists())
                .or_else(|| {
                    hadron_lattice::wsl::wsl_catalogue_path_for_field(anchor_field_path)
                        .filter(|p| p.exists())
                })
        });
    let global_path = hadron_lattice::team_config_path()
        .filter(|g| Some(g.as_path()) != team_path.as_deref());
    let repo_team = team_path
        .as_deref()
        .map(hadron_lattice::load_team)
        .unwrap_or_default();
    let mut global_team = global_path
        .as_deref()
        .map(hadron_lattice::load_team)
        .unwrap_or_default();
    hadron_lattice::merge_wsl_catalogue(&mut global_team, anchor_field_path);
    let team = hadron_lattice::resolve_team(&repo_team, &global_team);
    let mut roster = roster_from_team(&team);
    if roster.is_empty() {
        let combined: Vec<Event> = session_events.iter().flatten().cloned().collect();
        roster = infer_roster_from_events(&combined);
    }

    let workspace_root = hadron_lattice::repo_root_of(anchor_field_path);
    let repo_skills_dir = workspace_root.join(".hadron").join("skills");
    let global_skills_dir = hadron_lattice::user_hadron_dir().map(|d| d.join("skills"));
    let skills = load_skills(global_skills_dir.as_deref(), Some(&repo_skills_dir));

    let reports: Vec<TrajectoryEvalReport> = session_events
        .iter()
        .map(|events| evaluate_field_events(events, &roster, &skills))
        .collect();
    let mut merged = merge_reports(&reports);
    if session_events.len() > 1 {
        let mut all_turn_samples = Vec::new();
        let mut all_per_quark_turn_samples: BTreeMap<String, Vec<f64>> = BTreeMap::new();
        let mut all_gate_samples = Vec::new();
        for events in &session_events {
            let (turn_samples, by_quark) = extract_turn_latency_samples_by_quark(events);
            all_turn_samples.extend(turn_samples);
            for (quark_id, q_samples) in by_quark {
                all_per_quark_turn_samples
                    .entry(quark_id)
                    .or_default()
                    .extend(q_samples);
            }
            all_gate_samples.extend(extract_gate_latency_samples(events));
        }
        merged.turn_latency = LatencySummary::from_samples(&all_turn_samples);
        merged.gate_latency = LatencySummary::from_samples(&all_gate_samples);
        for (quark_id, summary) in &mut merged.per_quark {
            summary.turn_latency = all_per_quark_turn_samples
                .get(quark_id)
                .map(|samples| LatencySummary::from_samples(samples))
                .unwrap_or_default();
        }
    }
    Ok(merged)
}

fn compute_cache_hit_ratio(spend: &SpendTotals) -> Option<f64> {
    if spend.turns_with_cache_telemetry > 0 {
        let denom = spend.input_tokens + spend.cache_read_tokens;
        (denom > 0).then(|| spend.cache_read_tokens as f64 / denom as f64)
    } else {
        None
    }
}

fn add_spend_totals(dst: &mut SpendTotals, src: &SpendTotals) {
    dst.input_tokens += src.input_tokens;
    dst.output_tokens += src.output_tokens;
    dst.cache_read_tokens += src.cache_read_tokens;
    dst.cache_write_tokens += src.cache_write_tokens;
    dst.turns_with_usage += src.turns_with_usage;
    dst.turns_with_cache_telemetry += src.turns_with_cache_telemetry;
}

fn merge_reports(reports: &[TrajectoryEvalReport]) -> TrajectoryEvalReport {
    if reports.len() == 1 {
        return reports[0].clone();
    }
    let mut merged = TrajectoryEvalReport {
        schema_version: EVAL_SCHEMA_VERSION,
        total_events: 0,
        total_turns: 0,
        human_messages: 0,
        broadcast_count: 0,
        double_wake_incidents: Vec::new(),
        skill_histogram: BTreeMap::new(),
        turns_without_skill: 0,
        skill_misfires: Vec::new(),
        selector_version_drift: Vec::new(),
        legacy_misfires_prevented: 0,
        spend: SpendTotals::default(),
        cache_hit_ratio: None,
        gate: GateSummary::default(),
        reliability: RuntimeReliabilitySummary::default(),
        turn_latency: LatencySummary::default(),
        gate_latency: LatencySummary::default(),
        per_quark: BTreeMap::new(),
    };
    let mut per_quark_latencies: BTreeMap<String, Vec<&LatencySummary>> = BTreeMap::new();

    for r in reports {
        merged.total_events += r.total_events;
        merged.total_turns += r.total_turns;
        merged.human_messages += r.human_messages;
        merged.broadcast_count += r.broadcast_count;
        merged
            .double_wake_incidents
            .extend(r.double_wake_incidents.iter().cloned());
        for (skill, count) in &r.skill_histogram {
            *merged.skill_histogram.entry(skill.clone()).or_insert(0) += count;
        }
        merged.turns_without_skill += r.turns_without_skill;
        merged.skill_misfires.extend(r.skill_misfires.iter().cloned());
        merged
            .selector_version_drift
            .extend(r.selector_version_drift.iter().cloned());
        merged.legacy_misfires_prevented += r.legacy_misfires_prevented;
        add_spend_totals(&mut merged.spend, &r.spend);
        merged.gate.passed += r.gate.passed;
        merged.gate.blocked += r.gate.blocked;
        merged.gate.red_team_blocks += r.gate.red_team_blocks;
        merged.gate.invariant_lint_blocks += r.gate.invariant_lint_blocks;
        merged.gate.rebase_conflicts += r.gate.rebase_conflicts;
        merged.gate.test_failures += r.gate.test_failures;
        merged.gate.audit_blocks += r.gate.audit_blocks;
        merged.reliability.turn_errors += r.reliability.turn_errors;
        merged.reliability.stream_error_retries += r.reliability.stream_error_retries;
        merged.reliability.quota_depleted_skips += r.reliability.quota_depleted_skips;
        merged.reliability.worktree_errors += r.reliability.worktree_errors;
        merged.reliability.liveness_advisories += r.reliability.liveness_advisories;
        merged.reliability.evidence_claim_advisories += r.reliability.evidence_claim_advisories;
        merged.reliability.orchestrator_recoveries += r.reliability.orchestrator_recoveries;
        merged.reliability.orchestrator_halts += r.reliability.orchestrator_halts;
        for (class, count) in &r.reliability.turn_errors_by_class {
            *merged
                .reliability
                .turn_errors_by_class
                .entry(class.clone())
                .or_insert(0) += count;
        }
        for (sym, count) in &r.reliability.liveness_advisory_symbols {
            *merged
                .reliability
                .liveness_advisory_symbols
                .entry(sym.clone())
                .or_insert(0) += count;
        }
        for (reason, count) in &r.reliability.evidence_advisory_reasons {
            *merged
                .reliability
                .evidence_advisory_reasons
                .entry(reason.clone())
                .or_insert(0) += count;
        }

        for (quark_id, q) in &r.per_quark {
            let dst = merged.per_quark.entry(quark_id.clone()).or_default();
            dst.turns += q.turns;
            dst.turn_errors += q.turn_errors;
            dst.gate_passed += q.gate_passed;
            dst.gate_blocked += q.gate_blocked;
            add_spend_totals(&mut dst.spend, &q.spend);
            per_quark_latencies
                .entry(quark_id.clone())
                .or_default()
                .push(&q.turn_latency);
        }
    }

    merged.cache_hit_ratio = compute_cache_hit_ratio(&merged.spend);
    let gate_total = merged.gate.passed + merged.gate.blocked;
    merged.gate.pass_rate = (gate_total > 0).then(|| merged.gate.passed as f64 / gate_total as f64);
    merged.turn_latency = merge_latency_summaries(reports.iter().map(|r| &r.turn_latency));
    merged.gate_latency = merge_latency_summaries(reports.iter().map(|r| &r.gate_latency));
    for (quark_id, summary) in &mut merged.per_quark {
        summary.cache_hit_ratio = compute_cache_hit_ratio(&summary.spend);
        if let Some(lats) = per_quark_latencies.get(quark_id) {
            summary.turn_latency = merge_latency_summaries(lats.iter().copied());
        }
    }
    merged
}

fn merge_latency_summaries<'a>(
    summaries: impl Iterator<Item = &'a LatencySummary>,
) -> LatencySummary {
    let mut total_samples = 0usize;
    let mut max_secs: Option<f64> = None;
    let mut p50_weighted = 0.0f64;
    let mut p90_weighted = 0.0f64;
    let mut weighted_samples = 0usize;
    for s in summaries {
        if s.samples == 0 {
            continue;
        }
        total_samples += s.samples;
        if let Some(m) = s.max_secs {
            max_secs = Some(max_secs.map_or(m, |cur| cur.max(m)));
        }
        if let (Some(p50), Some(p90)) = (s.p50_secs, s.p90_secs) {
            p50_weighted += p50 * s.samples as f64;
            p90_weighted += p90 * s.samples as f64;
            weighted_samples += s.samples;
        }
    }
    if total_samples == 0 {
        return LatencySummary::default();
    }
    LatencySummary {
        samples: total_samples,
        p50_secs: (weighted_samples > 0).then(|| p50_weighted / weighted_samples as f64),
        p90_secs: (weighted_samples > 0).then(|| p90_weighted / weighted_samples as f64),
        max_secs,
    }
}

fn roster_from_team(team: &Team) -> Vec<QuarkCard> {
    team.quarks
        .iter()
        .map(|s| QuarkCard {
            id: s.id.clone(),
            display_name: s.display_name.clone(),
            flavor: s.flavor.clone(),
            energy: EnergyState::Available,
            provider: s.vendor.clone(),
            model: s.model.clone(),
            commands: s.commands.clone(),
            energy_limit: s.energy_limit,
            deny_skills: s.deny_skills.clone(),
            has_forge_tools: false,
        })
        .collect()
}

fn infer_roster_from_events(events: &[Event]) -> Vec<QuarkCard> {
    let mut seen: BTreeMap<String, Flavor> = BTreeMap::new();
    for e in events {
        if let Actor::Quark(id) = &e.from {
            seen.entry(id.as_str().to_string()).or_insert_with(|| {
                let lower = id.as_str().to_ascii_lowercase();
                if lower == "orch" || lower.contains("orchestrator") {
                    Flavor::Orchestrator
                } else {
                    Flavor::Worker
                }
            });
        }
        if let Some(to) = &e.to {
            let points_to_orch = matches!(
                &e.kind,
                Kind::Message { body }
                    if matches!(e.from, Actor::Quark(_))
                        && body.trim_start().to_ascii_lowercase().starts_with("@orchestrator")
            );
            let entry = seen
                .entry(to.as_str().to_string())
                .or_insert(Flavor::Worker);
            if points_to_orch {
                *entry = Flavor::Orchestrator;
            }
        }
    }
    seen.into_iter()
        .map(|(id, flavor)| QuarkCard {
            id: QuarkId::new(id),
            display_name: None,
            flavor,
            energy: EnergyState::Available,
            provider: String::new(),
            model: String::new(),
            commands: Default::default(),
            energy_limit: None,
            deny_skills: Vec::new(),
            has_forge_tools: false,
        })
        .collect()
}

#[derive(Default)]
struct BroadcastWakeTrace {
    direct_wakes: Vec<Ulid>,
    fan_in_wakes: Vec<Ulid>,
}

fn resolve_parent_broadcast(
    ans: Ulid,
    by_id: &HashMap<Ulid, &Event>,
    broadcast_ids: &HashSet<Ulid>,
) -> Option<(Ulid, bool)> {
    if broadcast_ids.contains(&ans) {
        return Some((ans, true));
    }
    let trigger = by_id.get(&ans)?;
    if matches!(trigger.from, Actor::Quark(_)) {
        if let Some(parent) = trigger.answers {
            if broadcast_ids.contains(&parent) {
                return Some((parent, false));
            }
        }
    }
    None
}

fn detect_double_wakes(
    events: &[Event],
    by_id: &HashMap<Ulid, &Event>,
    broadcast_ids: &HashSet<Ulid>,
) -> Vec<DoubleWakeIncident> {
    let mut assigns_by_target_ans: BTreeMap<(String, Ulid), Vec<Ulid>> = BTreeMap::new();
    let mut assigned_pairs: HashSet<(String, Ulid)> = HashSet::new();
    let mut broadcast_wakes: BTreeMap<(String, Ulid), BroadcastWakeTrace> = BTreeMap::new();

    for e in events {
        if matches!(e.kind, Kind::Assign { .. }) {
            if let (Some(target), Some(ans)) = (&e.to, e.answers) {
                let key = (target.as_str().to_string(), ans);
                assigned_pairs.insert(key.clone());
                assigns_by_target_ans.entry(key).or_default().push(e.id);
                if let Some((b_id, is_direct)) = resolve_parent_broadcast(ans, by_id, broadcast_ids)
                {
                    let trace = broadcast_wakes
                        .entry((target.as_str().to_string(), b_id))
                        .or_default();
                    if is_direct {
                        trace.direct_wakes.push(e.id);
                    } else {
                        trace.fan_in_wakes.push(e.id);
                    }
                }
            }
        }
    }

    // Fallback for synthetic or legacy transcripts without `Kind::Assign` records:
    // inspect `Quark` reply messages whose `(actor, answers)` pair had no `Assign`
    // and no intervening gate-handback / permission-grant continuation.
    let mut fallback_replies: BTreeMap<(String, Ulid), Vec<Ulid>> = BTreeMap::new();
    let mut allowed_continuation: HashSet<(String, Ulid)> = HashSet::new();
    for e in events {
        match (&e.from, &e.to, &e.kind) {
            (Actor::Gluon, Some(target), Kind::PermissionGrant { .. }) => {
                if let Some(ans) = e.answers {
                    allowed_continuation.insert((target.as_str().to_string(), ans));
                }
            }
            (Actor::Gluon, Some(target), Kind::Message { body })
                if body.contains(GATE_HANDBACK_MARKER) =>
            {
                if let Some(ans) = e.answers {
                    allowed_continuation.insert((target.as_str().to_string(), ans));
                }
            }
            (Actor::Quark(actor), _, Kind::Message { .. }) => {
                if let Some(ans) = e.answers {
                    let key = (actor.as_str().to_string(), ans);
                    if assigned_pairs.contains(&key) {
                        continue;
                    }
                    if let Some((b_id, is_direct)) =
                        resolve_parent_broadcast(ans, by_id, broadcast_ids)
                    {
                        let trace = broadcast_wakes
                            .entry((actor.as_str().to_string(), b_id))
                            .or_default();
                        if is_direct {
                            trace.direct_wakes.push(e.id);
                        } else {
                            trace.fan_in_wakes.push(e.id);
                        }
                    }
                    if !allowed_continuation.remove(&key) {
                        fallback_replies.entry(key).or_default().push(e.id);
                    }
                }
            }
            _ => {}
        }
    }

    let mut incidents = Vec::new();
    for ((actor, ans), ids) in assigns_by_target_ans
        .into_iter()
        .chain(fallback_replies.into_iter())
    {
        if ids.len() > 1 {
            incidents.push(DoubleWakeIncident {
                actor: QuarkId::new(actor),
                root_event_id: ans,
                reason: format!("actor woken {} times for the same assignment", ids.len()),
                wake_event_ids: ids,
            });
        }
    }

    for ((actor, b_id), trace) in broadcast_wakes {
        if !trace.direct_wakes.is_empty() && !trace.fan_in_wakes.is_empty() {
            let mut wake_event_ids = trace.fan_in_wakes;
            wake_event_ids.extend(trace.direct_wakes);
            incidents.push(DoubleWakeIncident {
                actor: QuarkId::new(actor),
                root_event_id: b_id,
                reason: "orchestrator woken for both fan-in reply and parent @team broadcast"
                    .to_string(),
                wake_event_ids,
            });
        }
    }

    incidents
}

fn is_orchestrator_in_roster(id: &QuarkId, roster: &[QuarkCard]) -> bool {
    roster
        .iter()
        .find(|c| &c.id == id)
        .map(|c| c.flavor == Flavor::Orchestrator)
        .unwrap_or_else(|| {
            let lower = id.as_str().to_ascii_lowercase();
            lower == "orch" || lower.contains("orchestrator")
        })
}

struct SkillEvalCase {
    ev_id: Ulid,
    target: QuarkId,
    task: String,
    trigger_id: Option<Ulid>,
    recorded_skill: Option<String>,
}

fn expected_explicit_skill<'a>(
    explicit_skill: Option<&'a str>,
    think_not_do: bool,
    skills: &'a [ResolvedSkill],
) -> Option<&'a str> {
    let exp = explicit_skill?;
    let matched = skills.iter().find(|s| s.id.eq_ignore_ascii_case(exp))?;
    if !think_not_do || !is_implementation_gated_skill(&matched.id) {
        return Some(matched.id.as_str());
    }
    if matched.id == "brainstorming" {
        return skills
            .iter()
            .find(|s| s.id == "team-brainstorm")
            .map(|s| s.id.as_str());
    }
    None
}

fn evaluate_skills(
    events: &[Event],
    by_id: &HashMap<Ulid, &Event>,
    broadcast_ids: &HashSet<Ulid>,
    roster: &[QuarkCard],
    skills: &[ResolvedSkill],
) -> (
    BTreeMap<String, usize>,
    usize,
    Vec<SkillMisfire>,
    Vec<SkillMisfire>,
    usize,
) {
    let mut histogram: BTreeMap<String, usize> = BTreeMap::new();
    let mut turns_without_skill = 0usize;
    let mut misfires = Vec::new();
    let mut selector_version_drift = Vec::new();
    let mut legacy_misfires_prevented = 0usize;

    let mut eval_cases: Vec<SkillEvalCase> = Vec::new();
    let mut assigned_triggers: HashSet<(String, Ulid)> = HashSet::new();

    for e in events {
        if let (Some(target), Kind::Assign { task, .. }) = (&e.to, &e.kind) {
            if let Some(ans) = e.answers {
                assigned_triggers.insert((target.as_str().to_string(), ans));
            }
            eval_cases.push(SkillEvalCase {
                ev_id: e.id,
                target: target.clone(),
                task: task.clone(),
                trigger_id: e.answers,
                recorded_skill: e.skill.clone(),
            });
        }
    }

    if eval_cases.is_empty() {
        for e in events {
            if let Kind::Message { body } = &e.kind {
                match &e.from {
                    Actor::Human => {
                        let mut targets = human_mentions(body, roster, &[]);
                        if targets.is_empty() {
                            if let Some(orch) =
                                roster.iter().find(|c| c.flavor == Flavor::Orchestrator)
                            {
                                targets.push(orch.id.clone());
                            }
                        }
                        for target in targets {
                            if !assigned_triggers.contains(&(target.as_str().to_string(), e.id)) {
                                eval_cases.push(SkillEvalCase {
                                    ev_id: e.id,
                                    target,
                                    task: body.clone(),
                                    trigger_id: Some(e.id),
                                    recorded_skill: None,
                                });
                            }
                        }
                    }
                    Actor::Quark(sender) => {
                        let targets = if let Some(to) = &e.to {
                            vec![to.clone()]
                        } else {
                            parse_all_addressees(body, roster, Some(sender), &[])
                        };
                        for target in targets {
                            if !assigned_triggers.contains(&(target.as_str().to_string(), e.id)) {
                                eval_cases.push(SkillEvalCase {
                                    ev_id: e.id,
                                    target,
                                    task: body.clone(),
                                    trigger_id: Some(e.id),
                                    recorded_skill: None,
                                });
                            }
                        }
                    }
                    Actor::Gluon => {}
                }
            }
        }
    }

    for case in eval_cases {
        let SkillEvalCase {
            ev_id,
            target,
            task,
            trigger_id,
            recorded_skill,
        } = case;
        let trigger_ev = trigger_id.and_then(|id| by_id.get(&id).copied());
        let trigger_body = trigger_ev.and_then(|t| match &t.kind {
            Kind::Message { body } => Some(body.as_str()),
            Kind::Assign { task, .. } => Some(task.as_str()),
            _ => None,
        });
        let from_human_directly = trigger_ev.is_some_and(|t| t.from == Actor::Human);
        let from_worker_reply = is_orchestrator_in_roster(&target, roster)
            && trigger_ev
                .is_some_and(|t| matches!(&t.from, Actor::Quark(sender) if sender != &target));
        let parent_broadcast = trigger_ev
            .filter(|_| is_orchestrator_in_roster(&target, roster))
            .filter(|t| matches!(t.from, Actor::Quark(_)))
            .and_then(|t| t.answers)
            .and_then(|p| by_id.get(&p).copied())
            .filter(|p| broadcast_ids.contains(&p.id));
        let explicit_skill = trigger_ev
            .and_then(|t| t.skill.as_deref())
            .or_else(|| parent_broadcast.and_then(|p| p.skill.as_deref()));
        let broadcast_fan_in = parent_broadcast.is_some();
        let posture = TurnPosture {
            from_human_directly,
            explicit_skill,
            broadcast_fan_in,
            from_worker_reply,
        };
        let card = roster.iter().find(|c| c.id == target);
        let named_specifically =
            card.is_some_and(|c| task_names_card_specifically(&task, c, &[]));

        let think_not_do = broadcast_fan_in || is_broadcast_turn(&task);

        if let Some(recorded_id) = recorded_skill {
            *histogram.entry(recorded_id.clone()).or_insert(0) += 1;
            if think_not_do
                && !is_implementation_gated_skill(&recorded_id)
                && select(&task, skills)
                    .is_some_and(|legacy| is_implementation_gated_skill(&legacy.id))
            {
                legacy_misfires_prevented += 1;
            }

            if think_not_do && is_implementation_gated_skill(&recorded_id) {
                misfires.push(SkillMisfire {
                    actor: target.clone(),
                    event_id: ev_id,
                    skill_id: recorded_id,
                    reason: "recorded skill is implementation-gated on broadcast or fan-in"
                        .to_string(),
                });
            } else if card.is_some_and(|c| {
                c.deny_skills
                    .iter()
                    .any(|d| d.eq_ignore_ascii_case(&recorded_id))
            }) {
                misfires.push(SkillMisfire {
                    actor: target.clone(),
                    event_id: ev_id,
                    skill_id: recorded_id,
                    reason: "recorded skill is listed in seat's deny_skills".to_string(),
                });
            } else if let Some(exp_raw) = explicit_skill
                .filter(|exp| skills.iter().any(|s| s.id.eq_ignore_ascii_case(exp)))
            {
                let expected = expected_explicit_skill(Some(exp_raw), think_not_do, skills);
                if expected.is_none_or(|exp_id| !recorded_id.eq_ignore_ascii_case(exp_id)) {
                    misfires.push(SkillMisfire {
                        actor: target.clone(),
                        event_id: ev_id,
                        skill_id: recorded_id,
                        reason: format!(
                            "recorded skill diverged from explicit annotation `{exp_raw}`"
                        ),
                    });
                }
            } else if recorded_id.eq_ignore_ascii_case("using-git-worktrees")
                && !has_explicit_worktree_skill(&task, trigger_body, explicit_skill)
                && is_non_worktree_turn(&task, &target, roster)
            {
                misfires.push(SkillMisfire {
                    actor: target.clone(),
                    event_id: ev_id,
                    skill_id: recorded_id,
                    reason: "workflow contradiction: `using-git-worktrees` assigned on non-worktree turn without explicit `/using-git-worktrees`".to_string(),
                });
            } else if posture.from_worker_reply && explicit_skill.is_none() {
                misfires.push(SkillMisfire {
                    actor: target.clone(),
                    event_id: ev_id,
                    skill_id: recorded_id,
                    reason: "recorded skill hijacked orchestrator turn from worker reply prose"
                        .to_string(),
                });
            } else if skills.iter().any(|s| s.id.eq_ignore_ascii_case(&recorded_id)) {
                let deny = card.map(|c| c.deny_skills.as_slice()).unwrap_or(&[]);
                let allowed_skills: Vec<ResolvedSkill> = skills
                    .iter()
                    .filter(|s| !deny.iter().any(|d| d.eq_ignore_ascii_case(&s.id)))
                    .cloned()
                    .collect();
                let selector_match = select_for_turn_with_explicit(
                    &task,
                    &target,
                    roster,
                    &allowed_skills,
                    named_specifically,
                    posture,
                );
                if selector_match
                    .as_ref()
                    .is_none_or(|m| !m.id.eq_ignore_ascii_case(&recorded_id))
                {
                    let expected_desc = selector_match
                        .as_ref()
                        .map(|m| format!("`{}`", m.id))
                        .unwrap_or_else(|| "none".to_string());
                    selector_version_drift.push(SkillMisfire {
                        actor: target.clone(),
                        event_id: ev_id,
                        skill_id: recorded_id,
                        reason: format!(
                            "recorded skill differs from current selector (expected {expected_desc})"
                        ),
                    });
                }
            }
            continue;
        }

        let selected = select_for_turn_with_explicit(
            &task,
            &target,
            roster,
            skills,
            named_specifically,
            posture,
        );

        let prevented_legacy = think_not_do
            && selected
                .as_ref()
                .is_none_or(|m| !is_implementation_gated_skill(&m.id))
            && select(&task, skills).is_some_and(|legacy| is_implementation_gated_skill(&legacy.id));
        if prevented_legacy {
            legacy_misfires_prevented += 1;
        }

        match selected {
            Some(m) => {
                *histogram.entry(m.id.clone()).or_insert(0) += 1;
                if think_not_do && is_implementation_gated_skill(&m.id) {
                    misfires.push(SkillMisfire {
                        actor: target.clone(),
                        event_id: ev_id,
                        skill_id: m.id.clone(),
                        reason: "implementation-gated skill selected on broadcast or fan-in"
                            .to_string(),
                    });
                } else if card
                    .is_some_and(|c| c.deny_skills.iter().any(|d| d.eq_ignore_ascii_case(&m.id)))
                {
                    misfires.push(SkillMisfire {
                        actor: target.clone(),
                        event_id: ev_id,
                        skill_id: m.id.clone(),
                        reason: "selected skill is listed in seat's deny_skills".to_string(),
                    });
                } else if m.id.eq_ignore_ascii_case("using-git-worktrees")
                    && !has_explicit_worktree_skill(&task, trigger_body, explicit_skill)
                    && is_non_worktree_turn(&task, &target, roster)
                {
                    misfires.push(SkillMisfire {
                        actor: target.clone(),
                        event_id: ev_id,
                        skill_id: m.id.clone(),
                        reason: "workflow contradiction: `using-git-worktrees` selected on non-worktree turn without explicit `/using-git-worktrees`".to_string(),
                    });
                }
            }
            None => {
                turns_without_skill += 1;
            }
        }

        // Also detect recorded historical skill misfires embedded in task/reply headers
        // (e.g. `# Skill for this turn: brainstorming` on a broadcast or broadcast fan-in).
        if think_not_do {
            if let Some(recorded_id) = extract_recorded_skill_header(&task) {
                if is_implementation_gated_skill(recorded_id) {
                    misfires.push(SkillMisfire {
                        actor: target.clone(),
                        event_id: ev_id,
                        skill_id: recorded_id.to_string(),
                        reason: "recorded broadcast/fan-in trace injected implementation-gated skill"
                            .to_string(),
                    });
                }
            }
        }
    }

    (
        histogram,
        turns_without_skill,
        misfires,
        selector_version_drift,
        legacy_misfires_prevented,
    )
}

pub(crate) fn extract_recorded_skill_header(text: &str) -> Option<&str> {
    const PREFIX: &str = "# Skill for this turn:";
    for line in text.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix(PREFIX) {
            let id = rest.trim();
            if !id.is_empty() {
                return Some(id);
            }
        }
    }
    None
}

fn aggregate_spend_with_per_quark(
    events: &[Event],
) -> (SpendTotals, BTreeMap<String, SpendTotals>) {
    let mut totals = SpendTotals::default();
    let mut per_quark: BTreeMap<String, SpendTotals> = BTreeMap::new();
    let mut seen_turns: HashSet<Ulid> = HashSet::new();

    for e in events {
        let Some(usage) = &e.usage else { continue };
        if let Some(turn_id) = e.turn {
            if !seen_turns.insert(turn_id) {
                continue;
            }
        }
        if usage.spend.is_empty() {
            continue;
        }
        let mut delta = SpendTotals {
            turns_with_usage: 1,
            input_tokens: usage.spend.input.unwrap_or(0) as u64,
            output_tokens: usage.spend.output.unwrap_or(0) as u64,
            cache_read_tokens: 0,
            cache_write_tokens: usage.spend.cache_write.unwrap_or(0) as u64,
            turns_with_cache_telemetry: 0,
        };
        if let Some(cr) = usage.spend.cache_read {
            delta.turns_with_cache_telemetry = 1;
            delta.cache_read_tokens = cr as u64;
        }
        add_spend_totals(&mut totals, &delta);
        if let Actor::Quark(q) = &e.from {
            let entry = per_quark.entry(q.as_str().to_string()).or_default();
            add_spend_totals(entry, &delta);
        }
    }

    (totals, per_quark)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum GateOutcomeKind {
    Passed,
    Blocked,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GateBlockReasonKind {
    RedTeam,
    InvariantLint,
    AuditUnavailable,
    RebaseConflict,
    TestFailure,
}

fn classify_receipt_block_reason(receipt: &WorkerReceipt) -> Option<GateBlockReasonKind> {
    match &receipt.gate {
        GateVerdict::Red => Some(GateBlockReasonKind::TestFailure),
        GateVerdict::Conflicted => Some(GateBlockReasonKind::RebaseConflict),
        GateVerdict::Rejected { reason } => match reason.trim().to_ascii_lowercase().as_str() {
            "red-team" => Some(GateBlockReasonKind::RedTeam),
            "invariant" | "rule" => Some(GateBlockReasonKind::InvariantLint),
            _ => Some(GateBlockReasonKind::AuditUnavailable),
        },
        GateVerdict::Passed
        | GateVerdict::NoCommits
        | GateVerdict::AlreadyOnBase
        | GateVerdict::Skipped
        | GateVerdict::Other(_) => None,
    }
}

fn receipt_verdict_is_legacy_conflicted(receipt: &WorkerReceipt) -> bool {
    matches!(receipt.gate, GateVerdict::Conflicted)
}

fn classify_prose_block_reason(body: &str) -> Option<GateBlockReasonKind> {
    if body.contains("Merge gate rejected by RedTeamAuditor") {
        Some(GateBlockReasonKind::RedTeam)
    } else if body.contains("Merge gate rejected by InvariantLinter")
        || body.contains("Merge gate rejected by ProjectRules")
    {
        Some(GateBlockReasonKind::InvariantLint)
    } else if body.contains("Merge gate rejected:") {
        Some(GateBlockReasonKind::AuditUnavailable)
    } else if (body.contains("rebasing onto ") && body.contains(" conflicts"))
        || body.contains("AST block conflict detected")
        || body.contains("Rebase merge conflict")
    {
        Some(GateBlockReasonKind::RebaseConflict)
    } else if body.contains("the workspace tests are red on this branch")
        || body.to_ascii_lowercase().contains("tests failed")
        || body.contains("Test suite failed")
        || body.contains("Compilation failed")
    {
        Some(GateBlockReasonKind::TestFailure)
    } else {
        None
    }
}

fn record_block_reason(summary: &mut GateSummary, reason: Option<GateBlockReasonKind>) {
    match reason {
        Some(GateBlockReasonKind::RedTeam) => summary.red_team_blocks += 1,
        Some(GateBlockReasonKind::InvariantLint) => summary.invariant_lint_blocks += 1,
        Some(GateBlockReasonKind::AuditUnavailable) => summary.audit_blocks += 1,
        Some(GateBlockReasonKind::RebaseConflict) => summary.rebase_conflicts += 1,
        Some(GateBlockReasonKind::TestFailure) => summary.test_failures += 1,
        None => {}
    }
}

fn classify_receipt_gate_outcome(receipt: &WorkerReceipt) -> Option<GateOutcomeKind> {
    match &receipt.gate {
        GateVerdict::Passed | GateVerdict::AlreadyOnBase => Some(GateOutcomeKind::Passed),
        GateVerdict::Red | GateVerdict::Conflicted | GateVerdict::Rejected { .. } => {
            Some(GateOutcomeKind::Blocked)
        }
        GateVerdict::Other(v) if v.eq_ignore_ascii_case("blocked") => {
            Some(GateOutcomeKind::Blocked)
        }
        GateVerdict::NoCommits | GateVerdict::Skipped | GateVerdict::Other(_) => None,
    }
}

fn classify_legacy_gate_prose(body: &str) -> Option<GateOutcomeKind> {
    let trimmed = body.trim_start();
    if trimmed.starts_with("merged `")
        || trimmed.starts_with("mirrored `")
        || trimmed.starts_with("nothing to merge: every commit on `")
    {
        Some(GateOutcomeKind::Passed)
    } else if body.contains(GATE_HANDBACK_MARKER)
        || body.contains("still cannot land, so the gate is escalating")
        || trimmed.starts_with("could not merge `")
        || (body.contains("merge of `") && body.contains("` blocked:"))
    {
        Some(GateOutcomeKind::Blocked)
    } else {
        None
    }
}

fn extract_backticked_after<'a>(text: &'a str, marker: &str) -> Option<&'a str> {
    let start = text.find(marker)? + marker.len();
    let rest = &text[start..];
    rest.find('`').map(|end| &rest[..end])
}

fn extract_prose_gate_branch(body: &str) -> Option<&str> {
    for marker in [
        "merged `",
        "mirrored `",
        "every commit on `",
        "merge of `",
        "landing `",
        "could not merge `",
    ] {
        if let Some(branch) = extract_backticked_after(body, marker) {
            if !branch.is_empty() {
                return Some(branch);
            }
        }
    }
    let trimmed = body.trim_start();
    if let Some(after_tick) = trimmed.strip_prefix('`') {
        if let Some(end) = after_tick.find("` could not be merged") {
            let branch = &after_tick[..end];
            if !branch.is_empty() {
                return Some(branch);
            }
        }
    }
    None
}

fn quark_id_from_branch(branch: &str) -> Option<&str> {
    let rest = branch.strip_prefix("quark/")?;
    let id = rest.split('/').next()?;
    (!id.is_empty()).then_some(id)
}

fn record_quark_gate_outcome(
    per_quark: &mut BTreeMap<String, (usize, usize)>,
    quark_id: Option<&str>,
    outcome: GateOutcomeKind,
) {
    let Some(id) = quark_id.filter(|s| !s.is_empty()) else {
        return;
    };
    let entry = per_quark.entry(id.to_string()).or_insert((0, 0));
    match outcome {
        GateOutcomeKind::Passed => entry.0 += 1,
        GateOutcomeKind::Blocked => entry.1 += 1,
    }
}

fn evaluate_gate_outcomes_with_per_quark(
    events: &[Event],
) -> (GateSummary, BTreeMap<String, (usize, usize)>) {
    let mut summary = GateSummary::default();
    let mut per_quark: BTreeMap<String, (usize, usize)> = BTreeMap::new();
    let mut pending_gluon_ack: HashMap<
        (String, GateOutcomeKind),
        Vec<(Option<GateBlockReasonKind>, bool)>,
    > = HashMap::new();

    for e in events {
        if let Some(receipt) = e.receipt.as_ref() {
            if let Some(outcome) = classify_receipt_gate_outcome(receipt) {
                let reason = match outcome {
                    GateOutcomeKind::Passed => {
                        summary.passed += 1;
                        None
                    }
                    GateOutcomeKind::Blocked => {
                        summary.blocked += 1;
                        let r = classify_receipt_block_reason(receipt);
                        record_block_reason(&mut summary, r);
                        r
                    }
                };
                let quark_id = match &e.from {
                    Actor::Quark(q) => Some(q.as_str()),
                    _ => quark_id_from_branch(&receipt.branch),
                };
                record_quark_gate_outcome(&mut per_quark, quark_id, outcome);
                if !receipt.branch.trim().is_empty() {
                    let from_legacy_conflicted = receipt_verdict_is_legacy_conflicted(receipt);
                    pending_gluon_ack
                        .entry((receipt.branch.clone(), outcome))
                        .or_default()
                        .push((reason, from_legacy_conflicted));
                }
            }
            continue;
        }
        if e.from != Actor::Gluon {
            continue;
        }
        let Kind::Message { body } = &e.kind else {
            continue;
        };
        let Some(outcome) = classify_legacy_gate_prose(body) else {
            continue;
        };
        let prose_branch = extract_prose_gate_branch(body);
        if let Some(branch) = prose_branch {
            if let Some(pending) = pending_gluon_ack.get_mut(&(branch.to_string(), outcome)) {
                if !pending.is_empty() {
                    let (prior_reason, from_legacy_conflicted) = pending.remove(0);
                    if outcome == GateOutcomeKind::Blocked {
                        if prior_reason.is_none() {
                            record_block_reason(&mut summary, classify_prose_block_reason(body));
                        } else if from_legacy_conflicted
                            && prior_reason == Some(GateBlockReasonKind::RebaseConflict)
                        {
                            // Legacy pre-split transcripts stamped `gate: conflicted` for static
                            // audit rejections too; refine from the matching Gluon handback prose.
                            if let Some(
                                prose_reason @ (GateBlockReasonKind::RedTeam
                                | GateBlockReasonKind::InvariantLint
                                | GateBlockReasonKind::AuditUnavailable),
                            ) = classify_prose_block_reason(body)
                            {
                                summary.rebase_conflicts =
                                    summary.rebase_conflicts.saturating_sub(1);
                                record_block_reason(&mut summary, Some(prose_reason));
                            }
                        }
                    }
                    continue;
                }
            }
        }
        let quark_id = prose_branch
            .and_then(quark_id_from_branch)
            .or_else(|| e.to.as_ref().map(|q| q.as_str()));
        record_quark_gate_outcome(&mut per_quark, quark_id, outcome);
        match outcome {
            GateOutcomeKind::Passed => summary.passed += 1,
            GateOutcomeKind::Blocked => {
                summary.blocked += 1;
                record_block_reason(&mut summary, classify_prose_block_reason(body));
            }
        }
    }

    let total = summary.passed + summary.blocked;
    summary.pass_rate = (total > 0).then(|| summary.passed as f64 / total as f64);
    (summary, per_quark)
}

fn extract_turn_latency_samples_by_quark(events: &[Event]) -> (Vec<f64>, BTreeMap<String, Vec<f64>>) {
    let mut samples = Vec::new();
    let mut per_quark: BTreeMap<String, Vec<f64>> = BTreeMap::new();
    // Exact (quark, turn_id) pairings take priority when Status::Excited carries a turn ULID.
    let mut pending_by_turn: HashMap<(&str, Ulid), chrono::DateTime<chrono::Utc>> = HashMap::new();
    // Real-world Status::Excited events typically omit `turn` (minted on reply/ground).
    // Each quark executes serially (at most one active turn per quark), so a newer untagged
    // Excited overwrites any orphaned Excited left behind by a crash/restart rather than
    // queuing FIFO and shifting every subsequent turn off-by-one.
    let mut latest_untagged_excited: HashMap<&str, chrono::DateTime<chrono::Utc>> = HashMap::new();
    let mut measured_turns: HashSet<Ulid> = HashSet::new();
    let mut turn_bounds: HashMap<
        Ulid,
        (
            chrono::DateTime<chrono::Utc>,
            chrono::DateTime<chrono::Utc>,
            usize,
            Option<&str>,
        ),
    > = HashMap::new();

    for e in events {
        if let Some(turn_id) = e.turn {
            let sender_quark = match &e.from {
                Actor::Quark(q) => Some(q.as_str()),
                _ => None,
            };
            turn_bounds
                .entry(turn_id)
                .and_modify(|(min_ts, max_ts, count, quark)| {
                    if e.ts < *min_ts {
                        *min_ts = e.ts;
                    }
                    if e.ts > *max_ts {
                        *max_ts = e.ts;
                    }
                    *count += 1;
                    if quark.is_none() {
                        *quark = sender_quark;
                    }
                })
                .or_insert((e.ts, e.ts, 1, sender_quark));
        }

        // Reboot clears any dangling untagged Excited slot for the targeted quark(s).
        if matches!(&e.kind, Kind::Reboot) {
            if let Some(target) = &e.to {
                latest_untagged_excited.remove(target.as_str());
            } else {
                latest_untagged_excited.clear();
            }
            continue;
        }

        let Actor::Quark(q) = &e.from else { continue };
        match &e.kind {
            Kind::Status { state } => match state {
                QuarkState::Excited => {
                    if let Some(turn_id) = e.turn {
                        pending_by_turn.insert((q.as_str(), turn_id), e.ts);
                    } else {
                        latest_untagged_excited.insert(q.as_str(), e.ts);
                    }
                }
                QuarkState::Ground
                | QuarkState::Waiting
                | QuarkState::Blocked
                | QuarkState::Error => {
                    let start = e
                        .turn
                        .and_then(|turn_id| pending_by_turn.remove(&(q.as_str(), turn_id)))
                        .or_else(|| latest_untagged_excited.remove(q.as_str()));
                    if let Some(start) = start {
                        let millis = e.ts.signed_duration_since(start).num_milliseconds();
                        if millis >= 0 {
                            let secs = millis as f64 / 1000.0;
                            samples.push(secs);
                            per_quark
                                .entry(q.as_str().to_string())
                                .or_default()
                                .push(secs);
                            if let Some(turn_id) = e.turn {
                                measured_turns.insert(turn_id);
                            }
                        }
                    }
                }
                QuarkState::Thinking => {}
            },
            _ => {}
        }
    }

    // Fallback for synthetic transcripts carrying turn ULIDs without Status::Excited/Ground pairs.
    for (turn_id, (min_ts, max_ts, count, quark)) in turn_bounds {
        if count >= 2 && !measured_turns.contains(&turn_id) {
            let millis = max_ts.signed_duration_since(min_ts).num_milliseconds();
            if millis > 0 {
                let secs = millis as f64 / 1000.0;
                samples.push(secs);
                if let Some(q) = quark {
                    per_quark.entry(q.to_string()).or_default().push(secs);
                }
            }
        }
    }

    (samples, per_quark)
}

fn extract_gate_latency_samples(events: &[Event]) -> Vec<f64> {
    events
        .iter()
        .filter_map(|e| e.receipt.as_ref().and_then(|r| r.gate_secs))
        .filter(|s| s.is_finite() && *s >= 0.0)
        .collect()
}

fn extract_turn_error_payload(body: &str) -> Option<&str> {
    if let Some(idx) = body.find(" turn errored: ") {
        let rest = &body[idx + " turn errored: ".len()..];
        let trimmed = rest.split("\n\nAuto-benched ").next().unwrap_or(rest).trim();
        if !trimmed.is_empty() {
            return Some(trimmed);
        }
    }
    if body.contains("ORCHESTRATOR HALTED — SWARM STOPPED") {
        if let Some(idx) = body.find(" failure: ") {
            let rest = &body[idx + " failure: ".len()..];
            let end = [
                rest.find("\n\nUnlanded commits:"),
                rest.find("\n\nAuto-benched "),
                rest.find("\n\nRecovery:"),
            ]
            .into_iter()
            .flatten()
            .min()
            .unwrap_or(rest.len());
            let trimmed = rest[..end].trim();
            if !trimmed.is_empty() {
                return Some(trimmed);
            }
        }
    }
    None
}

fn extract_liveness_advisory_symbols(body: &str) -> Vec<String> {
    let mut symbols = Vec::new();
    for line in body.lines() {
        let Some(pos) = line.find("Rule 1 Liveness Advisory") else {
            continue;
        };
        let after = &line[pos..];
        let list_part = if let Some(i) = after.find("no detected production caller:") {
            &after[i + "no detected production caller:".len()..]
        } else if let Some(i) = after.find(": ") {
            &after[i + 2..]
        } else {
            continue;
        };
        for seg in list_part.split(',') {
            let trimmed = seg.trim();
            if let Some(rest) = trimmed.strip_prefix('`') {
                if let Some(end) = rest.find('`') {
                    let sym = rest[..end].trim();
                    if !sym.is_empty() {
                        symbols.push(sym.to_string());
                    }
                }
            }
        }
    }
    symbols
}

fn extract_evidence_advisory_reasons(body: &str) -> Vec<String> {
    let mut reasons = Vec::new();
    for line in body.lines() {
        let Some(pos) = line.find("Evidence Claim Advisory") else {
            continue;
        };
        let after = &line[pos..];
        let reason = if after.contains("(StaleEvidence)") || after.contains("predates HEAD commit") {
            "stale evidence (predates HEAD commit)".to_string()
        } else if after.contains("report claims success but cited") {
            "cited failed evidence".to_string()
        } else if after.contains("not in the evidence ledger") {
            "cited missing ledger evidence".to_string()
        } else if after.contains("report claims a pass but the gate FAILED") {
            "report claims a pass but the gate FAILED".to_string()
        } else if after.contains("scope mismatch") {
            "scope mismatch (--lib only)".to_string()
        } else if let Some(colon) = after.find(": ") {
            let raw = after[colon + 2..]
                .trim()
                .trim_end_matches('.')
                .trim_end_matches("(non-blocking)")
                .trim();
            let first_clause = raw.split(';').next().unwrap_or(raw).trim();
            if first_clause.is_empty() {
                continue;
            }
            first_clause.to_string()
        } else {
            continue;
        };
        reasons.push(reason);
    }
    reasons
}

fn evaluate_reliability(events: &[Event]) -> RuntimeReliabilitySummary {
    let mut summary = RuntimeReliabilitySummary::default();

    for e in events {
        match &e.kind {
            Kind::Status {
                state: QuarkState::Error,
            } => {
                summary.turn_errors += 1;
            }
            Kind::Message { body } if e.from == Actor::Gluon => {
                if body.contains(GATE_HANDBACK_MARKER) {
                    continue;
                }
                if let Some(payload) = extract_turn_error_payload(body) {
                    let class = crate::adapter::cli::classify_turn_failure(payload).to_string();
                    *summary.turn_errors_by_class.entry(class).or_insert(0) += 1;
                }
                if body.contains("auto-retrying assignment")
                    || body.contains("hit a transient turn stall/error")
                    || body.contains("not auto-retrying ")
                {
                    summary.stream_error_retries += 1;
                }
                if body.contains("is depleted/benched")
                    || body.contains("Skipped depleted/benched")
                    || (body.contains("is depleted (exceeded ") && body.contains("tokens)"))
                {
                    summary.quota_depleted_skips += 1;
                }
                if body.contains("its worktree is not usable")
                    || (body.contains("worktree ")
                        && (body.contains("is on a detached HEAD")
                            || body.contains("is on the default branch")))
                {
                    summary.worktree_errors += 1;
                }
                if body.contains("Rule 1 Liveness Advisory") {
                    summary.liveness_advisories += 1;
                    for sym in extract_liveness_advisory_symbols(body) {
                        *summary.liveness_advisory_symbols.entry(sym).or_insert(0) += 1;
                    }
                }
                if body.contains("Evidence Claim Advisory") {
                    summary.evidence_claim_advisories += 1;
                    for reason in extract_evidence_advisory_reasons(body) {
                        *summary.evidence_advisory_reasons.entry(reason).or_insert(0) += 1;
                    }
                }
                if body.contains("(orchestrator recovery ")
                    || (body.contains("Orchestrator `") && body.contains("recovering assignment"))
                {
                    summary.orchestrator_recoveries += 1;
                }
                if body.contains("ORCHESTRATOR HALTED — SWARM STOPPED") {
                    summary.orchestrator_halts += 1;
                }
            }
            _ => {}
        }
    }

    summary
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::skills::builtins;
    use hadron_lattice::{TokenSpend, Usage};

    fn test_roster() -> Vec<QuarkCard> {
        vec![
            QuarkCard {
                id: QuarkId::new("orch"),
                display_name: Some("Agy".to_string()),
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
}
