//! Quark Personal Home & Telemetry Dashboard.
//!
//! Visualizes personal performance metrics for a quark: token cache efficiency,
//! tool usage breakdowns, receipt-backed pride metrics/milestones, and personal
//! mood + "Note to Self" loaded strictly from in-memory snapshots.

use std::collections::HashMap;
use serde::{Deserialize, Serialize};

const MAX_MILESTONES: usize = 4;
const MAX_MILESTONE_SUMMARY_CHARS: usize = 96;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QuarkTelemetrySnapshot {
    pub quark_name: String,
    pub total_turns: usize,
    pub cache_hit_rate_pct: f64,
    pub favorite_tools: Vec<(String, usize)>,
    pub completed_milestones: Vec<String>,
    #[serde(default)]
    pub landed_commits: u64,
    #[serde(default)]
    pub gate_attempts: u64,
    #[serde(default)]
    pub gate_passes: u64,
    #[serde(default)]
    pub gate_pass_rate_pct: Option<f64>,
    #[serde(default)]
    pub green_streak: u64,
    #[serde(default)]
    pub best_green_streak: u64,
    #[serde(default)]
    pub kudos_received: usize,
    #[serde(default)]
    pub achievements: Vec<hadron_lattice::reactions::QuarkAchievement>,
    #[serde(default)]
    pub mood: Option<String>,
    #[serde(default)]
    pub motto: Option<String>,
    #[serde(default)]
    pub note: Option<String>,
}

impl QuarkTelemetrySnapshot {
    pub fn from_stats_messages_and_notebook(
        quark_name: &str,
        stats: &crate::model::QuarkStats,
        messages: &[crate::model::MessageRow],
        notebook: Option<&hadron_lattice::quark_state::QuarkNotebook>,
        motto: Option<&str>,
    ) -> Self {
        let mut tool_counts = HashMap::new();
        if stats.total_edits > 0 {
            tool_counts.insert("edit".to_string(), stats.total_edits as usize);
        }
        if stats.total_commands > 0 {
            tool_counts.insert("command".to_string(), stats.total_commands as usize);
        }
        if stats.total_snapshots > 0 {
            tool_counts.insert("snapshot".to_string(), stats.total_snapshots as usize);
        }

        let mut milestones = Vec::new();
        // 1. Prefer machine-verified landed WorkerReceipt milestones first.
        for msg in messages.iter().rev() {
            if msg.from != quark_name {
                continue;
            }
            let Some(receipt) = msg.receipt.as_ref() else {
                continue;
            };
            if receipt.gate != hadron_lattice::GateVerdict::Passed {
                continue;
            }
            let entry = format_receipt_milestone(receipt, &msg.body);
            if !entry.is_empty() && !milestones.contains(&entry) {
                milestones.push(entry);
                if milestones.len() >= MAX_MILESTONES {
                    break;
                }
            }
        }

        // 2. Clean fallback to non-receipt summaries when fewer than MAX_MILESTONES receipts exist.
        if milestones.len() < MAX_MILESTONES {
            for msg in messages.iter().rev() {
                if msg.from != quark_name || msg.receipt.is_some() {
                    continue;
                }
                if let Some(summary) = extract_fallback_milestone(&msg.body) {
                    if !milestones.contains(&summary) {
                        milestones.push(summary);
                        if milestones.len() >= MAX_MILESTONES {
                            break;
                        }
                    }
                }
            }
        }

        let cache_hit_rate_pct = if stats.fresh + stats.cached > 0 {
            (stats.cached as f64 / (stats.fresh + stats.cached) as f64) * 100.0
        } else {
            0.0
        };

        let mut favorite_tools: Vec<(String, usize)> = tool_counts.into_iter().collect();
        favorite_tools.sort_by(|a, b| b.1.cmp(&a.1));

        let mood = notebook
            .and_then(|nb| hadron_lattice::quark_state::sanitize_notebook_mood(nb.mood.as_deref()));
        let note = notebook
            .map(|nb| hadron_lattice::quark_state::sanitize_notebook_note(&nb.note))
            .filter(|s| !s.is_empty());

        QuarkTelemetrySnapshot {
            quark_name: quark_name.to_string(),
            total_turns: stats.turns as usize,
            cache_hit_rate_pct,
            favorite_tools,
            completed_milestones: milestones,
            landed_commits: stats.landed_commits,
            gate_attempts: stats.gate_attempts,
            gate_passes: stats.gate_passes,
            gate_pass_rate_pct: stats.gate_pass_rate_pct(),
            green_streak: stats.green_streak,
            best_green_streak: stats.best_green_streak,
            kudos_received: stats.kudos_received,
            achievements: stats.achievements.clone(),
            mood,
            motto: hadron_lattice::sanitize_seat_motto(motto),
            note,
        }
    }
}

pub(super) fn truncate_chars(text: &str, max_chars: usize) -> String {
    match text.char_indices().nth(max_chars) {
        Some((cut, _)) => format!("{}…", &text[..cut]),
        None => text.to_string(),
    }
}

fn is_mention_only_line(line: &str) -> bool {
    let trimmed = line.trim().trim_end_matches(':');
    !trimmed.is_empty()
        && trimmed
            .split_whitespace()
            .all(|tok| tok.starts_with('@') && tok.len() > 1)
}

fn strip_leading_mentions(line: &str) -> &str {
    let mut rest = line.trim_start();
    while rest.starts_with('@') {
        if let Some(ws) = rest.find(char::is_whitespace) {
            let after = rest[ws..].trim_start();
            rest = after;
        } else {
            return "";
        }
    }
    rest
}

fn strip_done_prefix(line: &str) -> (&str, bool) {
    let trimmed = line.trim_start();
    for prefix in ["**Done**:", "**Done:**", "Done:", "done:"] {
        if let Some(rest) = trimmed.strip_prefix(prefix) {
            return (rest.trim(), true);
        }
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("**done**:") || lower.starts_with("**done:**") {
        let rest = trimmed.get(9..).unwrap_or("").trim();
        return (rest, true);
    }
    if lower.starts_with("done:") {
        let rest = trimmed.get(5..).unwrap_or("").trim();
        return (rest, true);
    }
    (trimmed, false)
}

fn extract_milestone_summary(body: &str) -> String {
    for raw in body.lines() {
        let trimmed = raw.trim();
        if trimmed.is_empty() || is_mention_only_line(trimmed) {
            continue;
        }
        let without_mentions = strip_leading_mentions(trimmed);
        let (cleaned, _) = strip_done_prefix(without_mentions);
        let cleaned = cleaned.trim();
        if !cleaned.is_empty() {
            return truncate_chars(cleaned, MAX_MILESTONE_SUMMARY_CHARS);
        }
    }
    String::new()
}

fn extract_fallback_milestone(body: &str) -> Option<String> {
    let trimmed = body.trim();
    if trimmed.is_empty() {
        return None;
    }
    let has_keyword = trimmed.contains("merged `") || trimmed.contains("verified");
    let mut saw_done_prefix = false;
    for raw in trimmed.lines() {
        let line = raw.trim();
        if line.is_empty() || is_mention_only_line(line) {
            continue;
        }
        let without_mentions = strip_leading_mentions(line);
        let (cleaned, had_done) = strip_done_prefix(without_mentions);
        if had_done {
            saw_done_prefix = true;
        }
        if (saw_done_prefix || has_keyword) && !cleaned.trim().is_empty() {
            return Some(truncate_chars(cleaned.trim(), MAX_MILESTONE_SUMMARY_CHARS));
        }
        break;
    }
    None
}

fn format_receipt_milestone(receipt: &hadron_lattice::WorkerReceipt, body: &str) -> String {
    let branch = (!receipt.branch.trim().is_empty()).then(|| receipt.branch.trim());
    let head = receipt
        .head
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.chars().take(8).collect::<String>());

    let mut meta = Vec::new();
    match (branch, head) {
        (Some(b), Some(h)) => meta.push(format!("{b}@{h}")),
        (None, Some(h)) => meta.push(h),
        (Some(b), None) => meta.push(b.to_string()),
        (None, None) => {}
    }

    let total_files = receipt.total_files();
    if total_files == 1 {
        if let Some(first) = receipt.files.first() {
            meta.push(first.clone());
        }
    } else if total_files > 1 {
        if let Some(first) = receipt.files.first() {
            meta.push(format!("{first} (+{} more)", total_files - 1));
        } else {
            meta.push(format!("{total_files} files"));
        }
    }

    let summary = extract_milestone_summary(body);
    let meta_str = meta.join(" · ");
    match (summary.is_empty(), meta_str.is_empty()) {
        (false, false) => format!("{summary} ({meta_str})"),
        (false, true) => summary,
        (true, false) => format!("Landed {meta_str}"),
        (true, true) => "Landed commit".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn msg(from: &str, body: &str, receipt: Option<hadron_lattice::WorkerReceipt>) -> crate::model::MessageRow {
        crate::model::MessageRow {
            from: from.to_string(),
            to: None,
            body: body.to_string(),
            kind_label: "message",
            usage: None,
            ts: chrono::Utc::now(),
            legacy_used_tokens: None,
            turn: None,
            severity: None,
            receipt,
        }
    }

    #[test]
    fn test_quark_telemetry_snapshot_from_stats_messages_and_notebook() {
        let stats = crate::model::QuarkStats {
            turns: 5,
            fresh: 1000,
            cached: 4000,
            total_edits: 3,
            total_commands: 4,
            total_snapshots: 1,
            landed_commits: 3,
            gate_attempts: 4,
            gate_passes: 3,
            green_streak: 2,
            best_green_streak: 2,
            kudos_received: 4,
            achievements: vec![
                hadron_lattice::reactions::QuarkAchievement::FirstLand,
                hadron_lattice::reactions::QuarkAchievement::CrowdFavorite,
            ],
            ..Default::default()
        };
        let messages = vec![
            msg("cli-agy", "Done: Implemented Wayland diagnostic card in Quark Info", None),
        ];
        let snap = QuarkTelemetrySnapshot::from_stats_messages_and_notebook(
            "cli-agy",
            &stats,
            &messages,
            None,
            Some("  Zero drift\nfast gates  "),
        );
        assert_eq!(snap.total_turns, 5);
        assert_eq!(snap.cache_hit_rate_pct, 80.0);
        assert_eq!(snap.landed_commits, 3);
        assert_eq!(snap.gate_attempts, 4);
        assert_eq!(snap.gate_passes, 3);
        assert_eq!(snap.gate_pass_rate_pct, Some(75.0));
        assert_eq!(snap.green_streak, 2);
        assert_eq!(snap.best_green_streak, 2);
        assert_eq!(snap.kudos_received, 4);
        assert_eq!(
            snap.achievements,
            vec![
                hadron_lattice::reactions::QuarkAchievement::FirstLand,
                hadron_lattice::reactions::QuarkAchievement::CrowdFavorite,
            ]
        );
        assert_eq!(snap.mood, None);
        assert_eq!(snap.motto.as_deref(), Some("Zero drift fast gates"));
        assert_eq!(snap.note, None);
        assert_eq!(snap.completed_milestones.len(), 1);
        assert!(snap.completed_milestones[0].contains("Implemented Wayland"));
        assert_eq!(snap.favorite_tools[0].0, "command");
        assert_eq!(snap.favorite_tools[0].1, 4);
    }

    #[test]
    fn milestones_prefer_landed_receipts_strip_mentions_and_include_notebook() {
        let passed = hadron_lattice::WorkerReceipt::from_parts(
            "quark/acp-agy/01A",
            Some("abcdef123456"),
            &["crates/a.rs".to_string(), "crates/b.rs".to_string()],
            hadron_lattice::GateVerdict::Passed,
            Some(2.0),
        );
        let red = hadron_lattice::WorkerReceipt::from_parts(
            "quark/acp-agy/01B",
            Some("99999999"),
            &["crates/c.rs".to_string()],
            hadron_lattice::GateVerdict::Red,
            Some(1.0),
        );
        let messages = vec![
            msg(
                "acp-agy",
                "@orchestrator\n**Done**: Legacy fallback summary\n",
                None,
            ),
            msg(
                "acp-agy",
                "@orchestrator **Done**: Failed attempt should not appear",
                Some(red),
            ),
            msg(
                "acp-agy",
                "@orchestrator\n**Done**: Added streak badges (commit abcdef12)",
                Some(passed),
            ),
        ];
        let nb = hadron_lattice::quark_state::QuarkNotebook {
            schema_version: hadron_lattice::quark_state::QUARK_STATE_SCHEMA_VERSION,
            quark: "acp-agy".to_string(),
            note: "  Keep roster badges wrapping cleanly.  ".to_string(),
            mood: Some("  locked in 🔥 ".to_string()),
            updated_at_epoch_secs: 100,
        };
        let stats = crate::model::QuarkStats {
            turns: 3,
            landed_commits: 1,
            gate_attempts: 2,
            gate_passes: 1,
            green_streak: 1,
            best_green_streak: 1,
            ..Default::default()
        };

        let snap = QuarkTelemetrySnapshot::from_stats_messages_and_notebook(
            "acp-agy",
            &stats,
            &messages,
            Some(&nb),
            None,
        );
        assert_eq!(snap.mood.as_deref(), Some("locked in 🔥"));
        assert_eq!(
            snap.note.as_deref(),
            Some("Keep roster badges wrapping cleanly.")
        );
        assert_eq!(snap.completed_milestones.len(), 2);
        assert!(
            snap.completed_milestones[0]
                .contains("Added streak badges (commit abcdef12) (quark/acp-agy/01A@abcdef12 · crates/a.rs (+1 more))"),
            "got: {:?}",
            snap.completed_milestones[0]
        );
        assert_eq!(snap.completed_milestones[1], "Legacy fallback summary");
    }
}
