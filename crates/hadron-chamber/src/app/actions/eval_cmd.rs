//! `/eval` slash-command argument parsing, background execution, and non-waking
//! trajectory summary formatting for the Chamber.

use super::*;

pub(super) const EVAL_RECENT_MAX: usize = 50;
const EVAL_BREAKDOWN_LIMIT: usize = 6;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum EvalCommandArgs {
    Current,
    Recent(usize),
}

fn eval_usage_error(reason: &str) -> String {
    format!(
        "Invalid `/eval` argument: {reason}. Usage: `/eval` or `/eval --recent <1..={EVAL_RECENT_MAX}>` (or `/eval <1..={EVAL_RECENT_MAX}>`)."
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

pub(super) fn parse_eval_args(args: &str) -> Result<EvalCommandArgs, String> {
    let tokens: Vec<&str> = args.split_whitespace().collect();
    match tokens.as_slice() {
        [] => Ok(EvalCommandArgs::Current),
        [raw] => {
            if *raw == "--recent" || *raw == "-r" {
                return Err(eval_usage_error("missing value for `--recent`"));
            }
            if let Some(val) = raw.strip_prefix("--recent=") {
                return parse_recent_count(val).map(EvalCommandArgs::Recent);
            }
            if raw.starts_with('-') {
                return Err(eval_usage_error(&format!("unknown flag `{raw}`")));
            }
            parse_recent_count(raw).map(EvalCommandArgs::Recent)
        }
        ["--recent", raw] | ["-r", raw] => parse_recent_count(raw).map(EvalCommandArgs::Recent),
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
            move || {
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
                        };
                        format_eval_command_summary_with_scope(
                            &report,
                            dream.as_ref(),
                            scope_note,
                        )
                    }
                    Err(err) => {
                        format!("Failed to evaluate field trajectory: {err}")
                    }
                }
            },
            cx,
        );
    }
}
