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

/// Rebuild command displayed when the running `hadron-gluon` binary lags behind repo `HEAD`
/// or workspace `Cargo.toml` version.
pub const BINARY_DRIFT_REBUILD_HINT: &str = "cargo build -p hadron-gluon --bin hadron-gluon";

/// Detected drift between the compiled `hadron-gluon` binary and the workspace checkout.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BinaryDrift {
    pub compiled_version: String,
    pub workspace_version: Option<String>,
    pub compiled_sha: Option<String>,
    pub head_sha: Option<String>,
    pub version_mismatch: bool,
    pub sha_mismatch: bool,
}

impl BinaryDrift {
    /// Format a concise Markdown warning blockquote with rebuild hint.
    pub fn to_markdown_warning(&self) -> String {
        let compiled_label = match self.compiled_sha.as_deref() {
            Some(sha) => format!("v{} @ {sha}", self.compiled_version),
            None => format!("v{}", self.compiled_version),
        };
        let repo_label = match (self.workspace_version.as_deref(), self.head_sha.as_deref()) {
            (Some(ver), Some(sha)) => format!("v{ver} @ {sha}"),
            (Some(ver), None) => format!("v{ver}"),
            (None, Some(sha)) => sha.to_string(),
            (None, None) => "unknown".to_string(),
        };
        format!(
            "> **Warning:** Stale `hadron-gluon` binary (`{compiled_label}`) lags behind repo HEAD (`{repo_label}`). Rebuild with `{BINARY_DRIFT_REBUILD_HINT}`.\n\n"
        )
    }
}

fn normalize_sha(raw: Option<&str>) -> Option<&str> {
    let trimmed = raw?.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("unknown") {
        None
    } else {
        Some(trimmed)
    }
}

fn normalize_version(raw: &str) -> Option<&str> {
    let trimmed = raw.trim().trim_start_matches('v');
    (!trimmed.is_empty()).then_some(trimmed)
}

/// Pure check comparing the compiled binary's build SHA & version against repo `HEAD`
/// and workspace `Cargo.toml` version. Returns `None` when aligned or when no
/// comparable signal indicates drift (e.g., `git` unavailable or SHA is `"unknown"`).
pub fn check_binary_drift(
    compiled_sha: Option<&str>,
    head_sha: Option<&str>,
    compiled_version: &str,
    workspace_version: Option<&str>,
) -> Option<BinaryDrift> {
    let c_sha = normalize_sha(compiled_sha);
    let h_sha = normalize_sha(head_sha);
    let c_ver = normalize_version(compiled_version)?;
    let w_ver = workspace_version.and_then(normalize_version);

    let sha_mismatch = match (c_sha, h_sha) {
        (Some(c), Some(h)) => {
            let c_lo = c.to_ascii_lowercase();
            let h_lo = h.to_ascii_lowercase();
            let matches = c_lo == h_lo
                || (c_lo.len().min(h_lo.len()) >= 7
                    && (c_lo.starts_with(&h_lo) || h_lo.starts_with(&c_lo)));
            !matches
        }
        _ => false,
    };
    let version_mismatch = match w_ver {
        Some(w) => w != c_ver,
        None => false,
    };

    if !sha_mismatch && !version_mismatch {
        return None;
    }

    Some(BinaryDrift {
        compiled_version: c_ver.to_string(),
        workspace_version: w_ver.map(ToString::to_string),
        compiled_sha: c_sha.map(ToString::to_string),
        head_sha: h_sha.map(ToString::to_string),
        version_mismatch,
        sha_mismatch,
    })
}

/// Extract `[workspace.package] version = "..."` from a workspace `Cargo.toml`.
pub(crate) fn parse_workspace_version(cargo_toml: &str) -> Option<String> {
    let mut in_workspace_pkg = false;
    for raw_line in cargo_toml.lines() {
        let line = raw_line.trim();
        if line.starts_with('[') && line.ends_with(']') {
            in_workspace_pkg = line == "[workspace.package]";
            continue;
        }
        if !in_workspace_pkg {
            continue;
        }
        let Some(rest) = line.strip_prefix("version") else {
            continue;
        };
        let rest = rest.trim_start();
        let Some(rest) = rest.strip_prefix('=') else {
            continue;
        };
        let value = rest.trim().split('#').next()?.trim();
        if let Some(stripped) = value.strip_prefix('"').and_then(|s| s.strip_suffix('"')) {
            return (!stripped.trim().is_empty()).then(|| stripped.trim().to_string());
        }
    }
    None
}

/// Hard cap (`64 KiB`) when probing `<repo>/Cargo.toml` for binary version drift.
pub(crate) const MAX_WORKSPACE_CARGO_TOML_BYTES: usize = 64 * 1024;

/// Read `[workspace.package] version` from `<repo>/Cargo.toml` using SSOT
/// [`hadron_lattice::json_store::read_bounded_utf8`] (`64 KiB` cap).
pub(crate) fn read_workspace_version_bounded(repo: &Path) -> Option<String> {
    let cargo_toml = hadron_lattice::json_store::read_bounded_utf8(
        &repo.join("Cargo.toml"),
        MAX_WORKSPACE_CARGO_TOML_BYTES,
    )
    .ok()?;
    parse_workspace_version(&cargo_toml)
}

/// Inspect `repo_dir` via bounded `git rev-parse --short=8 HEAD` (WSL-aware) and
/// the workspace `Cargo.toml` version to detect whether the running `hadron-gluon`
/// binary is stale. Returns `None` on any error or outside a Hadron workspace.
pub fn detect_binary_drift(repo_dir: &Path) -> Option<BinaryDrift> {
    // Only inspect Hadron checkouts so running `eval` inside an unrelated git repo
    // never triggers a false stale-binary warning against that repo's own HEAD SHA.
    let hadron_root = crate::snapshot::main_repo_root(repo_dir)
        .ok()
        .filter(|root| {
            root.join("crates")
                .join("hadron-gluon")
                .join("Cargo.toml")
                .is_file()
        })?;

    let compiled_sha = option_env!("HADRON_GLUON_BUILD_SHA");
    let compiled_version = env!("CARGO_PKG_VERSION");

    let mut cmd = hadron_lattice::wsl::git_command(&hadron_root);
    cmd.args(["rev-parse", "--short=8", "HEAD"]);
    let head_sha = hadron_lattice::sys::process::run_bounded(
        cmd,
        std::time::Duration::from_secs(5),
        "eval git rev-parse HEAD",
    )
    .ok()
    .filter(|out| out.success())
    .and_then(|out| String::from_utf8(out.stdout).ok())
    .map(|s| s.trim().to_string())
    .filter(|s| !s.is_empty());

    let workspace_version = read_workspace_version_bounded(&hadron_root);

    check_binary_drift(
        compiled_sha,
        head_sha.as_deref(),
        compiled_version,
        workspace_version.as_deref(),
    )
}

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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub binary_drift: Option<BinaryDrift>,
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

/// Default number of sessions inspected by `hadron-gluon eval --trend`.
pub const DEFAULT_TREND_SESSIONS: usize = 5;

/// Minimum turn count required for an in-progress `active` session to participate
/// in `latest_vs_previous` trend deltas (smaller active sessions are still listed).
pub const MIN_SUBSTANTIVE_TREND_TURNS: usize = 5;

/// Per-session summary entry inside a [`TrajectoryTrendReport`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TrendSessionSummary {
    pub session_id: String,
    pub field_path: String,
    pub is_active: bool,
    pub report: TrajectoryEvalReport,
}

/// Latest-vs-previous session delta inside a [`TrajectoryTrendReport`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TrendDelta {
    pub previous_session: String,
    pub latest_session: String,
    pub gate_pass_rate_delta: Option<f64>,
    pub gate_latency_p50_delta: Option<f64>,
    pub gate_latency_p90_delta: Option<f64>,
    pub double_wake_delta: isize,
    pub skill_misfires_delta: isize,
    pub liveness_advisories_delta: isize,
    pub evidence_claim_advisories_delta: isize,
    pub total_advisories_delta: isize,
    #[serde(default)]
    pub turn_errors_delta: isize,
    #[serde(default)]
    pub turn_latency_p50_delta: Option<f64>,
}

impl TrendDelta {
    /// Compute signed delta (`latest - previous`) across key trend metrics.
    pub fn diff(
        previous_session: impl Into<String>,
        previous: &TrajectoryEvalReport,
        latest_session: impl Into<String>,
        latest: &TrajectoryEvalReport,
    ) -> Self {
        let prev_advisories = previous.reliability.liveness_advisories
            + previous.reliability.evidence_claim_advisories;
        let latest_advisories = latest.reliability.liveness_advisories
            + latest.reliability.evidence_claim_advisories;
        Self {
            previous_session: previous_session.into(),
            latest_session: latest_session.into(),
            gate_pass_rate_delta: match (previous.gate.pass_rate, latest.gate.pass_rate) {
                (Some(p), Some(l)) => Some(l - p),
                _ => None,
            },
            gate_latency_p50_delta: match (
                previous.gate_latency.p50_secs,
                latest.gate_latency.p50_secs,
            ) {
                (Some(p), Some(l)) => Some(l - p),
                _ => None,
            },
            gate_latency_p90_delta: match (
                previous.gate_latency.p90_secs,
                latest.gate_latency.p90_secs,
            ) {
                (Some(p), Some(l)) => Some(l - p),
                _ => None,
            },
            double_wake_delta: latest.double_wake_incidents.len() as isize
                - previous.double_wake_incidents.len() as isize,
            skill_misfires_delta: latest.skill_misfires.len() as isize
                - previous.skill_misfires.len() as isize,
            liveness_advisories_delta: latest.reliability.liveness_advisories as isize
                - previous.reliability.liveness_advisories as isize,
            evidence_claim_advisories_delta: latest.reliability.evidence_claim_advisories as isize
                - previous.reliability.evidence_claim_advisories as isize,
            total_advisories_delta: latest_advisories as isize - prev_advisories as isize,
            turn_errors_delta: latest.reliability.turn_errors as isize
                - previous.reliability.turn_errors as isize,
            turn_latency_p50_delta: match (
                previous.turn_latency.p50_secs,
                latest.turn_latency.p50_secs,
            ) {
                (Some(p), Some(l)) => Some(l - p),
                _ => None,
            },
        }
    }
}

/// Regression check thresholds evaluated by `hadron-gluon eval --check`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct EvalThresholds {
    pub max_double_wakes: Option<usize>,
    pub max_skill_misfires: Option<usize>,
    pub min_gate_pass_pct: Option<f64>,
}

impl EvalThresholds {
    /// Evaluate `report` against configured thresholds, returning human-readable breaches.
    pub fn check(&self, report: &TrajectoryEvalReport) -> Vec<String> {
        let mut breaches = Vec::new();
        if let Some(max_dw) = self.max_double_wakes {
            let actual = report.double_wake_incidents.len();
            if actual > max_dw {
                breaches.push(format!(
                    "double_wake_incidents {actual} exceeds --max-double-wakes {max_dw}"
                ));
            }
        }
        if let Some(max_sm) = self.max_skill_misfires {
            let actual = report.skill_misfires.len();
            if actual > max_sm {
                breaches.push(format!(
                    "skill_misfires {actual} exceeds --max-skill-misfires {max_sm}"
                ));
            }
        }
        if let Some(min_pct) = self.min_gate_pass_pct {
            if let Some(rate) = report.gate.pass_rate {
                let actual_pct = rate * 100.0;
                if actual_pct + 1e-9 < min_pct {
                    breaches.push(format!(
                        "gate_pass_rate {actual_pct:.1}% is below --min-gate-pass-pct {min_pct:.1}%"
                    ));
                }
            }
        }
        breaches
    }
}

/// Returns whether a trend entry is substantive enough for delta comparison and `--check`.
/// Archived sessions are always eligible; an active in-progress session must have at
/// least [`MIN_SUBSTANTIVE_TREND_TURNS`] turns.
pub fn is_substantive_trend_session(entry: &TrendSessionSummary) -> bool {
    !(entry.is_active && entry.report.total_turns < MIN_SUBSTANTIVE_TREND_TURNS)
}

/// Multi-session trajectory trend report ordered oldest-to-newest.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TrajectoryTrendReport {
    pub schema_version: u32,
    pub requested_sessions: usize,
    pub sessions: Vec<TrendSessionSummary>,
    #[serde(default)]
    pub latest_vs_previous: Option<TrendDelta>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub binary_drift: Option<BinaryDrift>,
}

impl TrajectoryTrendReport {
    /// Serialize this trend report to pretty-printed JSON.
    pub fn to_json_pretty(&self) -> anyhow::Result<String> {
        serde_json::to_string_pretty(self).context("serializing TrajectoryTrendReport")
    }

    /// Format this trend report as a concise Markdown table + latest-vs-previous delta.
    pub fn to_markdown(&self) -> String {
        let mut out = format!(
            "# Trajectory Trend Report ({}) — {} session(s)\n\n",
            crate::adapter::prompt::daemon_build_stamp(),
            self.sessions.len()
        );
        if let Some(drift) = &self.binary_drift {
            out.push_str(&drift.to_markdown_warning());
        }
        out.push_str(
            "| Session | Events | Turns | Turn Errors | Turn p50 | Gate (P / B / Rate) | Gate p50 / p90 | Double-Wakes | Misfires | Advisories (L / E) |\n",
        );
        out.push_str("|---|---|---|---|---|---|---|---|---|---|\n");
        for entry in &self.sessions {
            let r = &entry.report;
            let turn_p50 = r
                .turn_latency
                .p50_secs
                .map(|v| format!("{v:.1}s"))
                .unwrap_or_else(|| "n/a".to_string());
            let rate = r
                .gate
                .pass_rate
                .map(|v| format!("{:.1}%", v * 100.0))
                .unwrap_or_else(|| "n/a".to_string());
            let p50 = r
                .gate_latency
                .p50_secs
                .map(|v| format!("{v:.1}s"))
                .unwrap_or_else(|| "n/a".to_string());
            let p90 = r
                .gate_latency
                .p90_secs
                .map(|v| format!("{v:.1}s"))
                .unwrap_or_else(|| "n/a".to_string());
            out.push_str(&format!(
                "| `{}` | {} | {} | {} | {} | {} / {} / {} | {} / {} | {} | {} | {} / {} |\n",
                entry.session_id,
                r.total_events,
                r.total_turns,
                r.reliability.turn_errors,
                turn_p50,
                r.gate.passed,
                r.gate.blocked,
                rate,
                p50,
                p90,
                r.double_wake_incidents.len(),
                r.skill_misfires.len(),
                r.reliability.liveness_advisories,
                r.reliability.evidence_claim_advisories,
            ));
        }
        if let Some(delta) = &self.latest_vs_previous {
            out.push_str(&format!(
                "\n## Latest vs Previous Delta (`{}` -> `{}`)\n\n",
                delta.previous_session, delta.latest_session
            ));
            out.push_str("| Metric | Delta |\n|---|---|\n");
            let turn_p50_str = delta
                .turn_latency_p50_delta
                .map(|d| format!("{:+.1}s", d))
                .unwrap_or_else(|| "n/a".to_string());
            let rate_str = delta
                .gate_pass_rate_delta
                .map(|d| format!("{:+.1} pp", d * 100.0))
                .unwrap_or_else(|| "n/a".to_string());
            let p50_str = delta
                .gate_latency_p50_delta
                .map(|d| format!("{:+.1}s", d))
                .unwrap_or_else(|| "n/a".to_string());
            let p90_str = delta
                .gate_latency_p90_delta
                .map(|d| format!("{:+.1}s", d))
                .unwrap_or_else(|| "n/a".to_string());
            out.push_str(&format!("| Turn errors | {:+} |\n", delta.turn_errors_delta));
            out.push_str(&format!("| Turn latency p50 | {turn_p50_str} |\n"));
            out.push_str(&format!("| Gate pass rate | {rate_str} |\n"));
            out.push_str(&format!("| Gate latency p50 | {p50_str} |\n"));
            out.push_str(&format!("| Gate latency p90 | {p90_str} |\n"));
            out.push_str(&format!("| Double-wake incidents | {:+} |\n", delta.double_wake_delta));
            out.push_str(&format!("| Skill misfires | {:+} |\n", delta.skill_misfires_delta));
            out.push_str(&format!(
                "| Advisories (total / liveness / evidence) | {:+} ({:+} / {:+}) |\n",
                delta.total_advisories_delta,
                delta.liveness_advisories_delta,
                delta.evidence_claim_advisories_delta,
            ));
        }
        out
    }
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
        if let Some(drift) = &self.binary_drift {
            out.push_str(&drift.to_markdown_warning());
        }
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
        binary_drift: None,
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

/// Discover archived sessions (`<hadron>/sessions/<id>/field.jsonl` or
/// `<hadron>/sessions/<id>.jsonl`) ordered oldest-to-newest, excluding `field_path`.
fn collect_archived_session_entries(field_path: &Path) -> Vec<(String, PathBuf)> {
    let active_canon = std::fs::canonicalize(field_path).ok();
    let hadron_dir = hadron_lattice::hadron_dir_of(field_path);
    let sessions_dir = hadron_dir.join("sessions");
    let mut archived: Vec<(String, PathBuf)> = Vec::new();
    if let Ok(entries) = std::fs::read_dir(&sessions_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            let (name, candidate) = if path.is_dir() {
                let candidate = path.join("field.jsonl");
                if !candidate.is_file() {
                    continue;
                }
                (entry.file_name().to_string_lossy().into_owned(), candidate)
            } else if path.is_file() && path.extension().is_some_and(|e| e == "jsonl") {
                let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
                    continue;
                };
                if stem.is_empty() {
                    continue;
                }
                (stem.to_string(), path)
            } else {
                continue;
            };
            let is_active = candidate == field_path
                || (active_canon.is_some()
                    && std::fs::canonicalize(&candidate).ok() == active_canon);
            if is_active {
                continue;
            }
            archived.push((name, candidate));
        }
    }
    archived.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    archived
}

/// Discover up to `recent_archives` newest `.hadron/sessions/*/field.jsonl` (or
/// `.hadron/sessions/*.jsonl`) files (ordered oldest-to-newest), strictly excluding `field_path`.
pub(crate) fn collect_recent_archive_paths(
    field_path: &Path,
    recent_archives: usize,
) -> Vec<PathBuf> {
    if recent_archives == 0 {
        return Vec::new();
    }
    let mut archived = collect_archived_session_entries(field_path);
    if archived.len() > recent_archives {
        let drop_count = archived.len() - recent_archives;
        archived.drain(..drop_count);
    }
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DiscoveredTrendSession {
    pub(crate) session_id: String,
    pub(crate) field_path: PathBuf,
    pub(crate) is_active: bool,
}

/// Discover up to `max_sessions` latest sessions across `.hadron/sessions/` and active
/// `field_path`, ordered oldest-to-newest (with active `field_path` last when present).
pub(crate) fn collect_trend_sessions(
    field_path: &Path,
    max_sessions: usize,
) -> Vec<DiscoveredTrendSession> {
    if max_sessions == 0 {
        return Vec::new();
    }
    let mut sessions: Vec<DiscoveredTrendSession> = collect_archived_session_entries(field_path)
        .into_iter()
        .map(|(session_id, path)| DiscoveredTrendSession {
            session_id,
            field_path: path,
            is_active: false,
        })
        .collect();
    if field_path.is_file() {
        sessions.push(DiscoveredTrendSession {
            session_id: "active".to_string(),
            field_path: field_path.to_path_buf(),
            is_active: true,
        });
    }
    if sessions.len() > max_sessions {
        let drop_count = sessions.len() - max_sessions;
        sessions.drain(..drop_count);
    }
    sessions
}

fn load_eval_context(
    anchor_field_path: &Path,
    explicit_team: Option<&Path>,
    session_events: &[Vec<Event>],
) -> (Vec<QuarkCard>, Vec<ResolvedSkill>) {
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
    (roster, skills)
}

/// Evaluate up to `max_sessions` latest sessions across `.hadron/sessions/` and active
/// `field_path` individually (oldest-to-newest) and compute the latest-vs-previous delta.
pub fn evaluate_field_trend(
    field_path: &Path,
    explicit_team: Option<&Path>,
    max_sessions: usize,
) -> anyhow::Result<TrajectoryTrendReport> {
    if max_sessions == 0 {
        anyhow::bail!("trend session count must be positive");
    }
    let discovered = collect_trend_sessions(field_path, max_sessions);
    if discovered.is_empty() {
        anyhow::bail!("no sessions found for {}", field_path.display());
    }
    let mut session_events: Vec<Vec<Event>> = Vec::with_capacity(discovered.len());
    for entry in &discovered {
        let events = crate::field::read_events(&entry.field_path).with_context(|| {
            format!("reading field events from {}", entry.field_path.display())
        })?;
        session_events.push(events);
    }
    let (roster, skills) = load_eval_context(field_path, explicit_team, &session_events);
    let sessions: Vec<TrendSessionSummary> = discovered
        .into_iter()
        .zip(session_events.iter())
        .map(|(entry, events)| TrendSessionSummary {
            session_id: entry.session_id,
            field_path: entry.field_path.display().to_string(),
            is_active: entry.is_active,
            report: evaluate_field_events(events, &roster, &skills),
        })
        .collect();
    // Avoid diffing against a tiny in-progress active session (< MIN_SUBSTANTIVE_TREND_TURNS);
    // keep listing it in `sessions` while comparing the two newest substantive sessions.
    let substantive: Vec<&TrendSessionSummary> = sessions
        .iter()
        .filter(|s| is_substantive_trend_session(s))
        .collect();
    let latest_vs_previous = if substantive.len() >= 2 {
        let prev = substantive[substantive.len() - 2];
        let latest = substantive[substantive.len() - 1];
        Some(TrendDelta::diff(
            &prev.session_id,
            &prev.report,
            &latest.session_id,
            &latest.report,
        ))
    } else {
        None
    };
    Ok(TrajectoryTrendReport {
        schema_version: EVAL_SCHEMA_VERSION,
        requested_sessions: max_sessions,
        sessions,
        latest_vs_previous,
        binary_drift: None,
    })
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
    let (roster, skills) = load_eval_context(anchor_field_path, explicit_team, &session_events);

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
        binary_drift: None,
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
            motto: s.motto.clone(),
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
            motto: None,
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

fn parse_duration_token_secs(token: &str) -> Option<f64> {
    let t = token.trim();
    if let Some(ms_str) = t.strip_suffix("ms") {
        let ms = ms_str.trim().parse::<f64>().ok()?;
        return (ms.is_finite() && ms >= 0.0).then_some(ms / 1000.0);
    }
    if let Some(s_str) = t.strip_suffix('s') {
        let s = s_str.trim().parse::<f64>().ok()?;
        return (s.is_finite() && s >= 0.0).then_some(s);
    }
    None
}

fn parse_gate_timing_footer_secs(body: &str) -> Option<f64> {
    let line = body
        .lines()
        .rev()
        .find_map(|l| l.trim().strip_prefix("_Gate timing:"))?;
    let inner = line.strip_suffix('_').unwrap_or(line);
    let mut total = 0.0;
    let mut saw_stage = false;
    for seg in inner.split('·') {
        let seg = seg.trim();
        if seg.starts_with("scope:") {
            continue;
        }
        for prefix in ["rebase ", "audit ", "test "] {
            if let Some(val) = seg.strip_prefix(prefix) {
                if let Some(secs) = parse_duration_token_secs(val) {
                    total += secs;
                    saw_stage = true;
                }
            }
        }
    }
    saw_stage.then_some(total)
}

fn extract_gate_branch_from_notice(body: &str) -> Option<&str> {
    let mut rest = body;
    while let Some(start) = rest.find('`') {
        let after = &rest[start + 1..];
        let end = after.find('`')?;
        let candidate = after[..end].trim();
        if !candidate.is_empty() && candidate.contains('/') && !candidate.contains(' ') {
            return Some(candidate);
        }
        rest = &after[end + 1..];
    }
    None
}

fn extract_gate_latency_samples(events: &[Event]) -> Vec<f64> {
    let mut samples = Vec::new();
    let mut remaining_receipts_by_branch: BTreeMap<&str, usize> = BTreeMap::new();

    for event in events {
        if let Some(receipt) = event.receipt.as_ref() {
            if let Some(secs) = receipt.gate_secs {
                if secs.is_finite() && secs >= 0.0 {
                    samples.push(secs);
                    if !receipt.branch.is_empty() {
                        *remaining_receipts_by_branch
                            .entry(receipt.branch.as_str())
                            .or_insert(0) += 1;
                    }
                }
            }
        }
    }

    for event in events {
        if !matches!(event.from, Actor::Gluon) {
            continue;
        }
        let Kind::Message { body } = &event.kind else {
            continue;
        };
        let Some(secs) = parse_gate_timing_footer_secs(body) else {
            continue;
        };
        if let Some(branch) = extract_gate_branch_from_notice(body) {
            if let Some(count) = remaining_receipts_by_branch.get_mut(branch) {
                if *count > 0 {
                    *count -= 1;
                    continue;
                }
            }
        }
        if secs.is_finite() && secs >= 0.0 {
            samples.push(secs);
        }
    }

    samples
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
mod tests;

#[cfg(test)]
mod trend_tests {
    use super::*;
    use hadron_lattice::{GateVerdict, WorkerReceipt};

    fn mk_session_events(
        base: chrono::DateTime<chrono::Utc>,
        gate_passed: usize,
        gate_blocked: usize,
        gate_secs: &[f64],
        double_wakes: usize,
        misfires: usize,
        liveness_adv: usize,
        evidence_adv: usize,
    ) -> Vec<Event> {
        let mut events = Vec::new();
        let human = Event::new(
            Actor::Human,
            None,
            Kind::Message {
                body: "@opus check status".to_string(),
            },
        );
        events.push(human.clone());

        for i in 0..(gate_passed + gate_blocked) {
            let tid = Ulid::new();
            let mut msg = Event::new(
                Actor::Quark(QuarkId::new("opus")),
                None,
                Kind::Message {
                    body: format!("done {i}"),
                },
            )
            .with_turn(tid)
            .answering(Some(human.id));
            msg.receipt = Some(WorkerReceipt {
                branch: format!("quark/opus/{tid}"),
                head: Some("deadbeef".into()),
                files: vec!["src/lib.rs".into()],
                extra_files: 0,
                gate: if i < gate_passed {
                    GateVerdict::Passed
                } else {
                    GateVerdict::Red
                },
                gate_secs: gate_secs.get(i).copied(),
            });
            msg.ts = base + chrono::Duration::seconds(i as i64 * 10);
            events.push(msg);
        }

        if double_wakes > 0 {
            let root = Event::new(
                Actor::Human,
                None,
                Kind::Message {
                    body: "@opus wake".to_string(),
                },
            );
            events.push(root.clone());
            for _ in 0..=double_wakes {
                let mut assign = Event::new(
                    Actor::Gluon,
                    Some(QuarkId::new("opus")),
                    Kind::Assign {
                        task: "do work".to_string(),
                        invariants: vec![],
                    },
                )
                .answering(Some(root.id));
                assign.ts = base + chrono::Duration::seconds(100);
                events.push(assign);
            }
        }

        for _ in 0..misfires {
            let broadcast = Event::new(
                Actor::Human,
                None,
                Kind::Message {
                    body: "@team check everything".to_string(),
                },
            );
            events.push(broadcast.clone());
            let mut assign = Event::new(
                Actor::Gluon,
                Some(QuarkId::new("opus")),
                Kind::Assign {
                    task: "@team check everything\n\n# Skill for this turn: brainstorming\n"
                        .to_string(),
                    invariants: vec![],
                },
            )
            .with_answers(broadcast.id);
            assign.ts = base + chrono::Duration::seconds(120);
            events.push(assign);
        }

        for _ in 0..liveness_adv {
            events.push(Event::new(
                Actor::Gluon,
                None,
                Kind::Message {
                    body: "Merge-gate advisory for `@opus`:\n- **Rule 1 Liveness Advisory**: 1/1 new `pub` symbol(s) have no detected production caller: `dead_fn` (fn at `src/lib.rs:1`).".to_string(),
                },
            ));
        }

        for _ in 0..evidence_adv {
            events.push(Event::new(
                Actor::Gluon,
                None,
                Kind::Message {
                    body: "Merge-gate advisory for `@opus`:\n- **Evidence Claim Advisory**: report claims a pass but the gate FAILED.".to_string(),
                },
            ));
        }

        events
    }

    #[test]
    fn collect_trend_sessions_discovers_dir_and_flat_jsonl_orders_and_truncates() {
        let dir = tempfile::tempdir().unwrap();
        let hadron_dir = dir.path().join(".hadron");
        let sessions_dir = hadron_dir.join("sessions");
        std::fs::create_dir_all(sessions_dir.join("20261215_090000")).unwrap();
        std::fs::create_dir_all(sessions_dir.join("20261217_090000")).unwrap();
        std::fs::write(
            sessions_dir.join("20261215_090000").join("field.jsonl"),
            "",
        )
        .unwrap();
        std::fs::write(sessions_dir.join("20261216_090000.jsonl"), "").unwrap();
        std::fs::write(
            sessions_dir.join("20261217_090000").join("field.jsonl"),
            "",
        )
        .unwrap();
        std::fs::write(sessions_dir.join("notes.txt"), "ignored").unwrap();
        let active = hadron_dir.join("field.jsonl");
        std::fs::write(&active, "").unwrap();

        let all = collect_trend_sessions(&active, 10);
        let ids: Vec<(&str, bool)> = all
            .iter()
            .map(|s| (s.session_id.as_str(), s.is_active))
            .collect();
        assert_eq!(
            ids,
            vec![
                ("20261215_090000", false),
                ("20261216_090000", false),
                ("20261217_090000", false),
                ("active", true),
            ]
        );

        let latest_two = collect_trend_sessions(&active, 2);
        let latest_ids: Vec<&str> = latest_two.iter().map(|s| s.session_id.as_str()).collect();
        assert_eq!(latest_ids, vec!["20261217_090000", "active"]);
    }

    #[test]
    fn evaluate_field_trend_computes_deltas_and_formats_table_and_json() {
        let dir = tempfile::tempdir().unwrap();
        let hadron_dir = dir.path().join(".hadron");
        let s1_dir = hadron_dir.join("sessions").join("20261216_100000");
        let s2_dir = hadron_dir.join("sessions").join("20261217_100000");
        std::fs::create_dir_all(&s1_dir).unwrap();
        std::fs::create_dir_all(&s2_dir).unwrap();
        let s1_path = s1_dir.join("field.jsonl");
        let s2_path = s2_dir.join("field.jsonl");
        let active_path = hadron_dir.join("field.jsonl");

        let base = chrono::DateTime::parse_from_rfc3339("2026-12-16T10:00:00Z")
            .unwrap()
            .with_timezone(&chrono::Utc);

        // Session 1 (oldest, dropped by limit=2)
        for ev in mk_session_events(base, 1, 0, &[10.0], 0, 0, 0, 0) {
            hadron_lattice::io::append_event(&s1_path, &ev).unwrap();
        }
        // Session 2 (previous): 1 passed, 1 blocked -> 50.0% pass rate; gate_secs [20.0, 40.0] -> p50=30.0, p90=38.0; 1 double-wake, 1 misfire, 1 liveness + 1 evidence adv.
        for ev in mk_session_events(base, 1, 1, &[20.0, 40.0], 1, 1, 1, 1) {
            hadron_lattice::io::append_event(&s2_path, &ev).unwrap();
        }
        // Active (latest, substantive >= 5 turns): 5 passed, 0 blocked -> 100.0% pass rate;
        // gate_secs [10.0, 20.0, 15.0, 15.0, 15.0] -> p50=15.0, p90=18.0; 0 double-wake, 0 misfire, 0 liveness + 1 evidence adv.
        for ev in mk_session_events(base, 5, 0, &[10.0, 20.0, 15.0, 15.0, 15.0], 0, 0, 0, 1) {
            hadron_lattice::io::append_event(&active_path, &ev).unwrap();
        }

        let trend = evaluate_field_trend(&active_path, None, 2).unwrap();
        assert_eq!(trend.requested_sessions, 2);
        assert_eq!(trend.sessions.len(), 2);
        assert_eq!(trend.sessions[0].session_id, "20261217_100000");
        assert_eq!(trend.sessions[1].session_id, "active");

        let delta = trend.latest_vs_previous.as_ref().expect("latest_vs_previous");
        assert_eq!(delta.previous_session, "20261217_100000");
        assert_eq!(delta.latest_session, "active");
        assert!((delta.gate_pass_rate_delta.unwrap() - 0.5).abs() < 1e-6);
        assert!((delta.gate_latency_p50_delta.unwrap() - (-15.0)).abs() < 1e-6);
        assert!((delta.gate_latency_p90_delta.unwrap() - (-20.0)).abs() < 1e-6);
        assert_eq!(delta.double_wake_delta, -1);
        assert_eq!(delta.skill_misfires_delta, -1);
        assert_eq!(delta.liveness_advisories_delta, -1);
        assert_eq!(delta.evidence_claim_advisories_delta, 0);
        assert_eq!(delta.total_advisories_delta, -1);
        assert_eq!(delta.turn_errors_delta, 0);

        let md = trend.to_markdown();
        assert!(md.contains("Trajectory Trend Report"), "{md}");
        assert!(md.contains("| Session | Events | Turns | Turn Errors | Turn p50 |"), "{md}");
        assert!(md.contains("| `20261217_100000` |"), "{md}");
        assert!(md.contains("| `active` |"), "{md}");
        assert!(md.contains("Latest vs Previous Delta (`20261217_100000` -> `active`)"), "{md}");
        assert!(md.contains("| Turn errors | +0 |"), "{md}");
        assert!(md.contains("| Gate pass rate | +50.0 pp |"), "{md}");
        assert!(md.contains("| Gate latency p50 | -15.0s |"), "{md}");
        assert!(md.contains("| Gate latency p90 | -20.0s |"), "{md}");
        assert!(md.contains("| Double-wake incidents | -1 |"), "{md}");
        assert!(md.contains("| Skill misfires | -1 |"), "{md}");
        assert!(md.contains("| Advisories (total / liveness / evidence) | -1 (-1 / +0) |"), "{md}");

        let json_str = trend.to_json_pretty().unwrap();
        let roundtrip: TrajectoryTrendReport = serde_json::from_str(&json_str).unwrap();
        assert_eq!(roundtrip, trend);
    }

    #[test]
    fn evaluate_field_trend_skips_tiny_active_session_in_delta() {
        let dir = tempfile::tempdir().unwrap();
        let hadron_dir = dir.path().join(".hadron");
        let s1_dir = hadron_dir.join("sessions").join("20261217_100000");
        let s2_dir = hadron_dir.join("sessions").join("20261218_100000");
        std::fs::create_dir_all(&s1_dir).unwrap();
        std::fs::create_dir_all(&s2_dir).unwrap();
        let base = chrono::DateTime::parse_from_rfc3339("2026-12-17T10:00:00Z")
            .unwrap()
            .with_timezone(&chrono::Utc);

        for ev in mk_session_events(base, 1, 1, &[20.0, 40.0], 0, 0, 0, 0) {
            hadron_lattice::io::append_event(&s1_dir.join("field.jsonl"), &ev).unwrap();
        }
        for ev in mk_session_events(base, 2, 0, &[10.0, 20.0], 0, 0, 0, 0) {
            hadron_lattice::io::append_event(&s2_dir.join("field.jsonl"), &ev).unwrap();
        }
        let active_path = hadron_dir.join("field.jsonl");
        // Tiny in-progress active session (1 turn < MIN_SUBSTANTIVE_TREND_TURNS).
        for ev in mk_session_events(base, 1, 0, &[5.0], 0, 0, 0, 0) {
            hadron_lattice::io::append_event(&active_path, &ev).unwrap();
        }

        let trend = evaluate_field_trend(&active_path, None, 5).unwrap();
        assert_eq!(trend.sessions.len(), 3);
        assert_eq!(trend.sessions[2].session_id, "active");
        let delta = trend.latest_vs_previous.as_ref().expect("delta over archived sessions");
        assert_eq!(delta.previous_session, "20261217_100000");
        assert_eq!(delta.latest_session, "20261218_100000");
        assert!((delta.gate_pass_rate_delta.unwrap() - 0.5).abs() < 1e-6);

        let breaches = EvalThresholds {
            max_double_wakes: Some(trend.sessions[0].report.double_wake_incidents.len()),
            max_skill_misfires: Some(0),
            min_gate_pass_pct: Some(90.0),
        }
        .check(&trend.sessions[0].report);
        assert_eq!(breaches.len(), 1, "{breaches:?}");
        assert!(breaches[0].contains("50.0%"), "{breaches:?}");
    }

    #[test]
    fn evaluate_field_trend_single_session_serializes_null_delta() {
        let dir = tempfile::tempdir().unwrap();
        let hadron_dir = dir.path().join(".hadron");
        std::fs::create_dir_all(&hadron_dir).unwrap();
        let active_path = hadron_dir.join("field.jsonl");

        let base = chrono::DateTime::parse_from_rfc3339("2026-12-19T10:00:00Z")
            .unwrap()
            .with_timezone(&chrono::Utc);
        for ev in mk_session_events(base, 1, 0, &[12.0], 0, 0, 0, 0) {
            hadron_lattice::io::append_event(&active_path, &ev).unwrap();
        }

        let trend = evaluate_field_trend(&active_path, None, 5).unwrap();
        assert_eq!(trend.sessions.len(), 1);
        assert!(trend.latest_vs_previous.is_none());

        let json_str = trend.to_json_pretty().unwrap();
        assert!(
            json_str.contains("\"latest_vs_previous\": null"),
            "single-session JSON report must explicitly emit null delta: {json_str}"
        );
        let roundtrip: TrajectoryTrendReport = serde_json::from_str(&json_str).unwrap();
        assert_eq!(roundtrip, trend);
    }

    #[test]
    fn extract_gate_latency_falls_back_to_timing_footer_without_double_counting() {
        let receipt_ev = |branch: &str, gate_secs: f64| {
            let mut ev = Event::new(
                Actor::Quark(QuarkId::new("acp-agy")),
                Some(QuarkId::new("cli-agy")),
                Kind::Message {
                    body: "done".to_string(),
                },
            );
            ev.receipt = Some(hadron_lattice::WorkerReceipt::from_parts(
                branch,
                Some("abcdef123456"),
                &[],
                hadron_lattice::GateVerdict::Passed,
                Some(gate_secs),
            ));
            ev
        };
        let timing_notice = |body: &str| {
            Event::new(
                Actor::Gluon,
                None,
                Kind::Message {
                    body: body.to_string(),
                },
            )
        };

        let events = vec![
            // Matched pair on same branch -> receipt wins, counted once.
            receipt_ev("quark/acp-agy/01SAME", 10.5),
            timing_notice(
                "merged `quark/acp-agy/01SAME` → `main` (fast-forward).\n\n_Gate timing: rebase 150ms · audit 1.2s · test 9.1s · scope: specific(hadron)_",
            ),
            // Second gate on same branch without receipt -> footer fallback included.
            timing_notice(
                "merged `quark/acp-agy/01SAME` → `main` (fast-forward).\n\n_Gate timing: rebase 200ms · audit 800ms · test 4.0s_",
            ),
            // Superseded/gluon-only gate with ms+s and scope -> footer fallback included.
            timing_notice(
                "could not merge `quark/cli-agy/02ONLY` → `main`:\n\n_Gate timing: rebase 172ms · audit 1.6s_",
            ),
            // Non-gluon message quoting timing footer -> ignored.
            Event::new(
                Actor::Quark(QuarkId::new("cli-agy")),
                None,
                Kind::Message {
                    body: "quoted:\n\n_Gate timing: rebase 500ms · audit 2.0s_".to_string(),
                },
            ),
        ];

        let samples = extract_gate_latency_samples(&events);
        assert_eq!(samples.len(), 3, "got {samples:?}");
        assert!((samples[0] - 10.5).abs() < 1e-6);
        assert!((samples[1] - 5.0).abs() < 1e-6);
        assert!((samples[2] - 1.772).abs() < 1e-6);
    }
}
