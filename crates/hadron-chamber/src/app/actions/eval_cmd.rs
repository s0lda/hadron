//! `/eval` slash-command argument parsing, background execution, and non-waking
//! trajectory summary formatting for the Chamber.

use super::*;

pub(super) const EVAL_RECENT_MAX: usize = 50;
const EVAL_BREAKDOWN_LIMIT: usize = 6;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum EvalCommandArgs {
    Current,
    Recent(usize),
    Trend(usize),
}

fn eval_usage_error(reason: &str) -> String {
    format!(
        "Invalid `/eval` argument: {reason}. Usage: `/eval`, `/eval --recent <1..={EVAL_RECENT_MAX}>` (or `/eval <1..={EVAL_RECENT_MAX}>`), or `/eval --trend [1..={EVAL_RECENT_MAX}]` (default `{}`).",
        hadron_gluon::eval::DEFAULT_TREND_SESSIONS
    )
}

fn parse_recent_count(raw: &str) -> Result<usize, String> {
    let n = raw
        .parse::<usize>()
        .map_err(|_| eval_usage_error(&format!("expected a positive integer, got `{raw}`")))?;
    if !(1..=EVAL_RECENT_MAX).contains(&n) {
        return Err(eval_usage_error(&format!(
            "`{n}` is out of bounds (expected `1..={EVAL_RECENT_MAX}`)"
        )));
    }
    Ok(n)
}

fn parse_trend_count(raw: &str) -> Result<usize, String> {
    if raw.is_empty() {
        return Err(eval_usage_error("missing value for `--trend=`"));
    }
    let n = raw
        .parse::<usize>()
        .map_err(|_| eval_usage_error(&format!("expected an integer for `--trend`, got `{raw}`")))?;
    Ok(n.clamp(1, EVAL_RECENT_MAX))
}

pub(super) fn parse_eval_args(args: &str) -> Result<EvalCommandArgs, String> {
    let tokens: Vec<&str> = args.split_whitespace().collect();
    match tokens.as_slice() {
        [] => Ok(EvalCommandArgs::Current),
        [raw] => {
            if *raw == "--recent" || *raw == "-r" {
                return Err(eval_usage_error("missing value for `--recent`"));
            }
            if *raw == "--trend" || *raw == "-t" {
                return Ok(EvalCommandArgs::Trend(
                    hadron_gluon::eval::DEFAULT_TREND_SESSIONS.clamp(1, EVAL_RECENT_MAX),
                ));
            }
            if let Some(val) = raw.strip_prefix("--recent=") {
                return parse_recent_count(val).map(EvalCommandArgs::Recent);
            }
            if let Some(val) = raw.strip_prefix("--trend=") {
                return parse_trend_count(val).map(EvalCommandArgs::Trend);
            }
            if raw.starts_with('-') {
                return Err(eval_usage_error(&format!("unknown flag `{raw}`")));
            }
            parse_recent_count(raw).map(EvalCommandArgs::Recent)
        }
        ["--recent", raw] | ["-r", raw] => parse_recent_count(raw).map(EvalCommandArgs::Recent),
        ["--trend", raw] | ["-t", raw] => parse_trend_count(raw).map(EvalCommandArgs::Trend),
        _ => Err(eval_usage_error("too many or unrecognized arguments")),
    }
}

fn format_eval_latency_summary(lat: &hadron_gluon::eval::LatencySummary) -> String {
    match (lat.p50_secs, lat.p90_secs, lat.max_secs) {
        (Some(p50), Some(p90), Some(max))
            if lat.samples > 0
                && p50.is_finite()
                && p90.is_finite()
                && max.is_finite()
                && p50 >= 0.0
                && p90 >= 0.0
                && max >= 0.0 =>
        {
            format!("{p50:.1}s/{p90:.1}s/{max:.1}s ({})", lat.samples)
        }
        _ => format!("n/a ({})", lat.samples),
    }
}

/// Flatten CR/LF into spaces so embedded multi-line strings cannot split
/// a non-waking `Actor::Gluon` bullet onto a new line starting with `@`.
fn sanitize_eval_inline_text(raw: &str) -> String {
    raw.replace(['\r', '\n'], " ").trim().to_string()
}

/// Format a descending-by-count (tie-breaking alphabetically) breakdown map for `/eval`.
/// Backtick-wraps sanitized keys so mention-like tokens never wake quarks.
pub(super) fn format_eval_reliability_breakdown(
    counts: &std::collections::BTreeMap<String, usize>,
    limit: usize,
) -> Option<String> {
    if limit == 0 {
        return None;
    }
    let mut entries: Vec<(&str, usize)> = counts
        .iter()
        .filter(|(_, &v)| v > 0)
        .map(|(k, &v)| (k.as_str(), v))
        .collect();
    if entries.is_empty() {
        return None;
    }
    entries.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(b.0)));
    let shown: Vec<String> = entries
        .iter()
        .take(limit)
        .map(|(k, v)| {
            let safe_key = k.replace('`', "'").replace(['\r', '\n'], " ");
            format!("`{safe_key}`: {v}")
        })
        .collect();
    let extra = entries.len().saturating_sub(limit);
    Some(if extra > 0 {
        format!("{} (+{extra} more)", shown.join(", "))
    } else {
        shown.join(", ")
    })
}

/// Format a concise, non-waking `Actor::Gluon` trajectory summary for `/eval`.
/// Never begins with `@` and keeps mention-like tokens inside backticks so posting it
/// to the field wakes no quarks.
pub(super) fn format_eval_command_summary_with_scope(
    report: &hadron_gluon::eval::TrajectoryEvalReport,
    dream: Option<&hadron_lattice::dream::DreamSummary>,
    recent_archives: Option<usize>,
) -> String {
    let gate_rate = report
        .gate
        .pass_rate
        .map(|r| format!("{:.1}%", r * 100.0))
        .unwrap_or_else(|| "n/a".to_string());
    let cache_ratio = report
        .cache_hit_ratio
        .map(|r| format!("{:.1}%", r * 100.0))
        .unwrap_or_else(|| "n/a".to_string());
    let audit_suffix = if report.gate.audit_blocks > 0 {
        format!(" · {} audit block(s)", report.gate.audit_blocks)
    } else {
        String::new()
    };
    let scope_label = match recent_archives {
        Some(n) => format!(" (active + up to {n} recent archive(s))"),
        None => String::new(),
    };

    let mut lines = vec![
        format!(
            "Trajectory Evaluation{scope_label}: {} turn(s) · {} event(s) · {} human msg(s) · {} broadcast(s)",
            report.total_turns, report.total_events, report.human_messages, report.broadcast_count
        ),
        format!(
            "- **Routing & Skills**: {} double-wake(s) · {} skill misfire(s) · {} legacy misfire(s) prevented",
            report.double_wake_incidents.len(),
            report.skill_misfires.len(),
            report.legacy_misfires_prevented
        ),
        format!(
            "- **Merge Gate & Cache**: {}/{} passed ({}){} · cache hit ratio {}",
            report.gate.passed,
            report.gate.passed + report.gate.blocked,
            gate_rate,
            audit_suffix,
            cache_ratio
        ),
        format!(
            "- **Latency**: turn {} · gate {}",
            format_eval_latency_summary(&report.turn_latency),
            format_eval_latency_summary(&report.gate_latency),
        ),
        format!(
            "- **Reliability**: {} turn error(s) · {} stream retr(ies) · {} quota skip(s) · {} worktree error(s) · {} Rule 1 / {} evidence advisor(ies) · {} orch recover(ies) / {} halt(s)",
            report.reliability.turn_errors,
            report.reliability.stream_error_retries,
            report.reliability.quota_depleted_skips,
            report.reliability.worktree_errors,
            report.reliability.liveness_advisories,
            report.reliability.evidence_claim_advisories,
            report.reliability.orchestrator_recoveries,
            report.reliability.orchestrator_halts,
        ),
    ];

    if let Some(detail) = format_eval_reliability_breakdown(
        &report.reliability.turn_errors_by_class,
        EVAL_BREAKDOWN_LIMIT,
    ) {
        lines.push(format!("- **Turn errors by class**: {detail}"));
    }
    if let Some(detail) = format_eval_reliability_breakdown(
        &report.reliability.liveness_advisory_symbols,
        EVAL_BREAKDOWN_LIMIT,
    ) {
        lines.push(format!("- **Liveness advisory symbols**: {detail}"));
    }
    if let Some(detail) = format_eval_reliability_breakdown(
        &report.reliability.evidence_advisory_reasons,
        EVAL_BREAKDOWN_LIMIT,
    ) {
        lines.push(format!("- **Evidence advisory reasons**: {detail}"));
    }

    if !report.per_quark.is_empty() {
        let mut sorted: Vec<(&str, &hadron_gluon::eval::QuarkEvalSummary)> = report
            .per_quark
            .iter()
            .map(|(k, v)| (k.as_str(), v))
            .collect();
        sorted.sort_by(|a, b| b.1.turns.cmp(&a.1.turns).then_with(|| a.0.cmp(b.0)));
        let items: Vec<String> = sorted
            .into_iter()
            .take(6)
            .map(|(id, q)| {
                let gate_total = q.gate_passed + q.gate_blocked;
                let cache = q
                    .cache_hit_ratio
                    .map(|r| format!("{:.1}% cache", r * 100.0))
                    .unwrap_or_else(|| "cache n/a".to_string());
                let p50 = q
                    .turn_latency
                    .p50_secs
                    .map(|s| format!("p50 {s:.1}s"))
                    .unwrap_or_else(|| "p50 n/a".to_string());
                let safe_id = sanitize_eval_inline_text(id).replace('`', "'");
                format!(
                    "`{safe_id}` ({}t · {} err · {}/{} gate · {cache} · {p50})",
                    q.turns, q.turn_errors, q.gate_passed, gate_total
                )
            })
            .collect();
        lines.push(format!("- **Per-Quark**: {}", items.join("; ")));
    }

    if !report.skill_histogram.is_empty() {
        let mut sorted: Vec<(&str, usize)> = report
            .skill_histogram
            .iter()
            .map(|(k, v)| (k.as_str(), *v))
            .collect();
        sorted.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(b.0)));
        let top: Vec<String> = sorted
            .into_iter()
            .take(5)
            .map(|(id, count)| {
                let safe_id = sanitize_eval_inline_text(id).replace('`', "'");
                format!("`{safe_id}` ({count})")
            })
            .collect();
        lines.push(format!("- **Top skills**: {}", top.join(", ")));
    }

    for inc in report.double_wake_incidents.iter().take(3) {
        lines.push(format!(
            "- **Double-wake**: `{}` — {}",
            sanitize_eval_inline_text(inc.actor.as_str()).replace('`', "'"),
            sanitize_eval_inline_text(&inc.reason)
        ));
    }
    for mis in report.skill_misfires.iter().take(3) {
        lines.push(format!(
            "- **Skill misfire**: `{}` (`{}`) — {}",
            sanitize_eval_inline_text(mis.actor.as_str()).replace('`', "'"),
            sanitize_eval_inline_text(&mis.skill_id).replace('`', "'"),
            sanitize_eval_inline_text(&mis.reason)
        ));
    }

    if let Some(d) = dream {
        lines.push(format!(
            "- **DreamDaemon**: {} notes scanned · {} dead link(s) · {} duplicate slug(s) · {} stale worktree(s) · {} orphan(s)",
            d.notes_scanned,
            d.dead_index_links.len(),
            d.duplicate_index_slugs.len(),
            d.stale_worktrees_found,
            d.orphan_notes.len()
        ));
    } else {
        lines.push(
            "- **DreamDaemon**: no persisted summary yet (run `/dream` to generate)".to_string(),
        );
    }

    lines.join("\n")
}

fn format_eval_optional_secs(val: Option<f64>) -> String {
    match val {
        Some(v) if v.is_finite() && v >= 0.0 => format!("{v:.1}s"),
        _ => "n/a".to_string(),
    }
}

fn format_eval_signed_secs(val: Option<f64>) -> String {
    match val {
        Some(v) if v.is_finite() => format!("{v:+.1}s"),
        _ => "n/a".to_string(),
    }
}

/// Format a non-waking `Actor::Gluon` multi-session trend report for `/eval --trend`.
/// Never starts any line with `@` and sanitizes session IDs inside backticks.
pub(super) fn format_eval_trend_report(
    trend: &hadron_gluon::eval::TrajectoryTrendReport,
) -> String {
    let mut lines = vec![format!(
        "Trajectory Trend: {} session(s) (requested up to {})",
        trend.sessions.len(),
        trend.requested_sessions
    )];

    if trend.sessions.is_empty() {
        lines.push("- No sessions available for trend evaluation yet.".to_string());
        return lines.join("\n");
    }

    lines.push(String::new());
    lines.push(
        "| Session | Turns | Err | Turn p50 | Gate (P/B, Rate) | Gate p50/p90 | DW | Mis | Adv (L/E) |"
            .to_string(),
    );
    lines.push("|---|---:|---:|---:|---|---|---:|---:|---|".to_string());

    for entry in &trend.sessions {
        let r = &entry.report;
        let safe_id = sanitize_eval_inline_text(&entry.session_id).replace('`', "'");
        let label = if entry.is_active && safe_id != "active" {
            format!("`{safe_id}` (active)")
        } else {
            format!("`{safe_id}`")
        };
        let gate_rate = r
            .gate
            .pass_rate
            .filter(|v| v.is_finite())
            .map(|v| format!("{:.1}%", v * 100.0))
            .unwrap_or_else(|| "n/a".to_string());
        lines.push(format!(
            "| {label} | {} | {} | {} | {}/{} ({gate_rate}) | {}/{} | {} | {} | {}/{} |",
            r.total_turns,
            r.reliability.turn_errors,
            format_eval_optional_secs(r.turn_latency.p50_secs),
            r.gate.passed,
            r.gate.blocked,
            format_eval_optional_secs(r.gate_latency.p50_secs),
            format_eval_optional_secs(r.gate_latency.p90_secs),
            r.double_wake_incidents.len(),
            r.skill_misfires.len(),
            r.reliability.liveness_advisories,
            r.reliability.evidence_claim_advisories,
        ));
    }

    if let Some(delta) = &trend.latest_vs_previous {
        let prev_id = sanitize_eval_inline_text(&delta.previous_session).replace('`', "'");
        let latest_id = sanitize_eval_inline_text(&delta.latest_session).replace('`', "'");
        let rate_str = delta
            .gate_pass_rate_delta
            .filter(|v| v.is_finite())
            .map(|d| format!("{:+.1} pp", d * 100.0))
            .unwrap_or_else(|| "n/a".to_string());
        lines.push(format!(
            "- **Delta** (`{prev_id}` -> `{latest_id}`): gate {rate_str} · gate p50 {} / p90 {} · turn err {:+} · turn p50 {} · DW {:+} · misfires {:+} · advisories {:+} (L {:+} / E {:+})",
            format_eval_signed_secs(delta.gate_latency_p50_delta),
            format_eval_signed_secs(delta.gate_latency_p90_delta),
            delta.turn_errors_delta,
            format_eval_signed_secs(delta.turn_latency_p50_delta),
            delta.double_wake_delta,
            delta.skill_misfires_delta,
            delta.total_advisories_delta,
            delta.liveness_advisories_delta,
            delta.evidence_claim_advisories_delta,
        ));
    } else if trend.sessions.len() >= 2 {
        lines.push(format!(
            "- Delta omitted: fewer than 2 substantive sessions (active sessions need >= {} turns).",
            hadron_gluon::eval::MIN_SUBSTANTIVE_TREND_TURNS
        ));
    }

    lines.join("\n")
}

impl Chamber {
    pub(super) fn handle_eval_command(&mut self, args: &str, cx: &mut Context<Self>) {
        let parsed = match parse_eval_args(args) {
            Ok(parsed) => parsed,
            Err(usage) => {
                self.post_chat_message(Actor::Gluon, usage, cx);
                return;
            }
        };
        let events = self.events.clone();
        let field_path = self.path.clone();
        let resolved_team = resolve_team(&self.team, &self.global);
        let repo_root = crate::vcs::repo_root_of(&self.path).to_path_buf();
        self.spawn_background_command_notice(
            move || match parsed {
                EvalCommandArgs::Trend(n) => {
                    match hadron_gluon::eval::evaluate_field_trend(&field_path, None, n) {
                        Ok(trend) => format_eval_trend_report(&trend),
                        Err(err) => format!(
                            "Failed to evaluate session trend: {}",
                            sanitize_eval_inline_text(&err.to_string())
                        ),
                    }
                }
                EvalCommandArgs::Current | EvalCommandArgs::Recent(_) => {
                    let report_res = match parsed {
                        EvalCommandArgs::Current => {
                            let skills = resolve_skill_corpus_for_field(&field_path);
                            let roster = roster_cards_from_team(&resolved_team);
                            Ok(hadron_gluon::eval::evaluate_field_events(
                                &events, &roster, &skills,
                            ))
                        }
                        EvalCommandArgs::Recent(recent_n) => {
                            hadron_gluon::eval::evaluate_field_with_recent(
                                &field_path,
                                None,
                                recent_n,
                            )
                        }
                        EvalCommandArgs::Trend(_) => unreachable!(),
                    };
                    match report_res {
                        Ok(report) => {
                            let dream = hadron_lattice::dream::load_dream_summary(
                                &repo_root.join(".hadron").join("nucleus"),
                            )
                            .ok()
                            .flatten();
                            let scope_note = match parsed {
                                EvalCommandArgs::Current => None,
                                EvalCommandArgs::Recent(n) => Some(n),
                                EvalCommandArgs::Trend(_) => unreachable!(),
                            };
                            format_eval_command_summary_with_scope(
                                &report,
                                dream.as_ref(),
                                scope_note,
                            )
                        }
                        Err(err) => format!(
                            "Failed to evaluate field trajectory: {}",
                            sanitize_eval_inline_text(&err.to_string())
                        ),
                    }
                }
            },
            cx,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn sample_report(
        turns: usize,
        gate_passed: usize,
        gate_blocked: usize,
        turn_errors: usize,
    ) -> hadron_gluon::eval::TrajectoryEvalReport {
        let total_gate = gate_passed + gate_blocked;
        hadron_gluon::eval::TrajectoryEvalReport {
            schema_version: hadron_gluon::eval::EVAL_SCHEMA_VERSION,
            total_events: turns * 3,
            total_turns: turns,
            human_messages: 1,
            broadcast_count: 0,
            double_wake_incidents: vec![],
            skill_histogram: BTreeMap::new(),
            turns_without_skill: 0,
            skill_misfires: vec![],
            selector_version_drift: vec![],
            legacy_misfires_prevented: 0,
            spend: hadron_gluon::eval::SpendTotals::default(),
            cache_hit_ratio: Some(0.8),
            gate: hadron_gluon::eval::GateSummary {
                passed: gate_passed,
                blocked: gate_blocked,
                pass_rate: (total_gate > 0).then(|| gate_passed as f64 / total_gate as f64),
                ..Default::default()
            },
            reliability: hadron_gluon::eval::RuntimeReliabilitySummary {
                turn_errors,
                liveness_advisories: 1,
                evidence_claim_advisories: 2,
                ..Default::default()
            },
            turn_latency: hadron_gluon::eval::LatencySummary {
                samples: turns,
                p50_secs: Some(12.3),
                p90_secs: Some(25.0),
                max_secs: Some(30.0),
            },
            gate_latency: hadron_gluon::eval::LatencySummary {
                samples: total_gate,
                p50_secs: Some(60.0),
                p90_secs: Some(110.0),
                max_secs: Some(120.0),
            },
            per_quark: BTreeMap::new(),
            binary_drift: None,
        }
    }

    #[test]
    fn parse_eval_args_supports_trend_defaults_clamping_and_rejects_bad_values() {
        assert_eq!(parse_eval_args("--trend"), Ok(EvalCommandArgs::Trend(5)));
        assert_eq!(parse_eval_args("-t"), Ok(EvalCommandArgs::Trend(5)));
        assert_eq!(parse_eval_args("--trend 8"), Ok(EvalCommandArgs::Trend(8)));
        assert_eq!(parse_eval_args("-t 12"), Ok(EvalCommandArgs::Trend(12)));
        assert_eq!(parse_eval_args("--trend=7"), Ok(EvalCommandArgs::Trend(7)));
        // Clamped to 1..=50.
        assert_eq!(parse_eval_args("--trend 0"), Ok(EvalCommandArgs::Trend(1)));
        assert_eq!(parse_eval_args("--trend=0"), Ok(EvalCommandArgs::Trend(1)));
        assert_eq!(parse_eval_args("--trend 99"), Ok(EvalCommandArgs::Trend(50)));
        assert_eq!(parse_eval_args("--trend=250"), Ok(EvalCommandArgs::Trend(50)));

        for bad in ["--trend=", "--trend=abc", "--trend abc", "-t -1", "--trend 5 6"] {
            let err = parse_eval_args(bad).expect_err(&format!("expected error for `{bad}`"));
            assert!(!err.trim_start().starts_with('@'), "usage error must not wake quarks: {err}");
            assert!(err.contains("--trend"), "usage error should mention --trend: {err}");
        }
    }

    #[test]
    fn format_eval_trend_report_is_non_waking_and_includes_delta() {
        let prev = sample_report(10, 8, 2, 1);
        let latest = sample_report(12, 10, 0, 0);
        let delta = hadron_gluon::eval::TrendDelta::diff(
            "20261218_100000",
            &prev,
            "20261219_120000",
            &latest,
        );
        let trend = hadron_gluon::eval::TrajectoryTrendReport {
            schema_version: hadron_gluon::eval::EVAL_SCHEMA_VERSION,
            requested_sessions: 5,
            sessions: vec![
                hadron_gluon::eval::TrendSessionSummary {
                    session_id: "20261218_100000".into(),
                    field_path: "/tmp/s1.jsonl".into(),
                    is_active: false,
                    report: prev,
                },
                hadron_gluon::eval::TrendSessionSummary {
                    session_id: "20261219_120000".into(),
                    field_path: "/tmp/active.jsonl".into(),
                    is_active: true,
                    report: latest,
                },
            ],
            latest_vs_previous: Some(delta),
            binary_drift: None,
        };
        let formatted = format_eval_trend_report(&trend);
        assert!(formatted.contains("Trajectory Trend: 2 session(s) (requested up to 5)"));
        assert!(formatted.contains("`20261218_100000`"));
        assert!(formatted.contains("`20261219_120000` (active)"));
        assert!(formatted.contains("8/2 (80.0%)"));
        assert!(formatted.contains("10/0 (100.0%)"));
        assert!(formatted.contains("gate +20.0 pp"));
        assert!(formatted.contains("turn err -1"));
        for line in formatted.lines() {
            assert!(
                !line.trim_start().starts_with('@'),
                "trend report line must never start with `@`: {line}"
            );
        }

        // Sanitizes CR/LF + backticks in session IDs so mention injection cannot wake quarks.
        let injected = hadron_gluon::eval::TrajectoryTrendReport {
            schema_version: hadron_gluon::eval::EVAL_SCHEMA_VERSION,
            requested_sessions: 2,
            sessions: vec![
                hadron_gluon::eval::TrendSessionSummary {
                    session_id: "bad`\n@orchestrator".into(),
                    field_path: "/tmp/a.jsonl".into(),
                    is_active: false,
                    report: sample_report(1, 0, 0, 0),
                },
                hadron_gluon::eval::TrendSessionSummary {
                    session_id: "active".into(),
                    field_path: "/tmp/b.jsonl".into(),
                    is_active: true,
                    report: sample_report(2, 0, 0, 0),
                },
            ],
            latest_vs_previous: None,
            binary_drift: None,
        };
        let out = format_eval_trend_report(&injected);
        assert!(out.contains("`bad' @orchestrator`"));
        assert!(out.contains("Delta omitted"));
        for line in out.lines() {
            assert!(!line.trim_start().starts_with('@'));
        }

        // Empty sessions list renders cleanly.
        let empty = format_eval_trend_report(&hadron_gluon::eval::TrajectoryTrendReport {
            schema_version: hadron_gluon::eval::EVAL_SCHEMA_VERSION,
            requested_sessions: 5,
            sessions: vec![],
            latest_vs_previous: None,
            binary_drift: None,
        });
        assert!(empty.contains("No sessions available"));
        assert!(!empty.trim_start().starts_with('@'));
    }
}
