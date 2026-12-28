use std::path::Path;
use hadron_lattice::{Actor, Event, Kind, Projection};
use serde::{Deserialize, Serialize};

/// Configuration for the sliding context pruner.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SlidingPrunerConfig {
    /// Number of recent events to preserve verbatim.
    pub max_recent_events: usize,
    /// Maximum estimated tokens for the generated summary block.
    pub max_summary_tokens: usize,
    /// Token threshold after which older events are summarized rather than kept raw.
    pub compaction_threshold_tokens: usize,
}

impl Default for SlidingPrunerConfig {
    fn default() -> Self {
        Self {
            max_recent_events: 8,
            max_summary_tokens: 300,
            compaction_threshold_tokens: 2000,
        }
    }
}

/// A sliding context pruner that compacts older field events into a rolling summary
/// while preserving the static cache prefix and recent turns verbatim.
pub struct SlidingContextPruner;

impl SlidingContextPruner {
    /// Estimate token count using a simple ~4 characters per token heuristic.
    pub fn estimate_tokens(text: &str) -> usize {
        (text.len() + 3) / 4
    }

    /// Summarize a slice of older field events into a compact summary string.
    pub fn summarize_events(events: &[Event], max_tokens: usize) -> String {
        if events.is_empty() {
            return String::new();
        }

        let mut lines = Vec::new();
        let max_chars = max_tokens * 4;
        let mut current_chars = 0;

        for event in events {
            if let Kind::Message { body } = &event.kind {
                let sender = match &event.from {
                    Actor::Human => "human".to_string(),
                    Actor::Gluon => "gluon".to_string(),
                    Actor::Quark(id) => id.as_str().to_string(),
                };

                let recipient = event.to.as_ref().map(|t| format!(" -> @{}", t.as_str())).unwrap_or_default();

                // Take first non-empty line or first 120 chars
                let preview = body
                    .lines()
                    .find(|l| !l.trim().is_empty())
                    .unwrap_or(body.as_str())
                    .trim();
                let clipped: String = if preview.chars().count() > 120 {
                    format!("{}...", preview.chars().take(117).collect::<String>())
                } else {
                    preview.to_string()
                };

                let entry = format!("- [{sender}{recipient}]: {clipped}");
                if current_chars + entry.len() > max_chars {
                    lines.push("... [additional older events omitted]".to_string());
                    break;
                }
                current_chars += entry.len() + 1;
                lines.push(entry);
            }
        }

        lines.join("\n")
    }

    /// Prune an event list, summarizing older events when count or token size exceeds limits.
    /// Returns the pruned events and a bool indicating if compaction occurred.
    pub fn prune_events(events: &[Event], config: &SlidingPrunerConfig) -> (Vec<Event>, bool) {
        if events.is_empty() {
            return (Vec::new(), false);
        }

        let total_chars: usize = events
            .iter()
            .map(|e| match &e.kind {
                Kind::Message { body } => body.len(),
                _ => 0,
            })
            .sum();
        let total_tokens = (total_chars + 3) / 4;

        if events.len() <= config.max_recent_events && total_tokens <= config.compaction_threshold_tokens {
            return (events.to_vec(), false);
        }

        // Determine split point
        let split_ix = events.len().saturating_sub(config.max_recent_events);
        if split_ix == 0 {
            return (events.to_vec(), false);
        }

        let older = &events[..split_ix];
        let recent = &events[split_ix..];

        let summary = Self::summarize_events(older, config.max_summary_tokens);
        let summary_body = format!(
            "[Sliding Context Pruner: compacted {} older field events into summary]\n{}",
            older.len(),
            summary
        );

        let summary_event = Event::new(
            Actor::Gluon,
            None,
            Kind::Message {
                body: summary_body,
            },
        );

        let mut pruned = Vec::with_capacity(recent.len() + 1);
        pruned.push(summary_event);
        pruned.extend_from_slice(recent);

        (pruned, true)
    }

    /// Govern embedded terminal/compiler/test output dumps in `projection.task` and
    /// `projection.field_window` without dropping older field events.
    pub fn govern_projection_tool_dumps(projection: &mut Projection) -> bool {
        let base_root = hadron_gatekeeper::infer_repo_root_from_worktree(&projection.cwd)
            .unwrap_or_else(|| projection.cwd.clone());
        let scratch_dir = base_root.join(".hadron").join("scratch");
        let _ = std::fs::create_dir_all(&scratch_dir);
        let gov_cfg = hadron_lattice::GovernorConfig::default();
        let mut changed = false;

        let governed_task = hadron_lattice::ContextGovernor::govern_message(&projection.task, &gov_cfg);
        if governed_task != projection.task {
            projection.task = governed_task;
            changed = true;
        }

        for ev in &mut projection.field_window {
            if let Kind::Message { body } = &mut ev.kind {
                let (folded, did_fold) = Self::fold_test_output(body, &scratch_dir);
                if did_fold {
                    *body = folded;
                    changed = true;
                } else {
                    let governed = hadron_lattice::ContextGovernor::govern_message(body, &gov_cfg);
                    if governed != *body {
                        *body = governed;
                        changed = true;
                    }
                }
            }
        }
        changed
    }

    /// Compact a projection's field window in place using the sliding pruner.
    pub fn prune_projection(projection: &mut Projection, config: &SlidingPrunerConfig) -> bool {
        let folded_any = Self::govern_projection_tool_dumps(projection);
        let (pruned, compacted) = Self::prune_events(&projection.field_window, config);
        if compacted {
            projection.field_window = pruned;
            projection.field_truncated = true;
        }
        compacted || folded_any
    }

    /// Fold long test runner output into a compact summary, persisting the full output to disk.
    pub fn fold_test_output(raw: &str, scratch_dir: &Path) -> (String, bool) {
        let line_count = raw.lines().count();
        if line_count < 30 || !raw.contains("test result:") {
            return (raw.to_string(), false);
        }

        let ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis();
        let log_file = scratch_dir.join(format!("test_output_{ts}.log"));
        let summary_line = raw
            .lines()
            .rev()
            .find(|l| l.contains("test result:"))
            .unwrap_or("test suite completed");

        let folded = match hadron_lattice::json_store::write_text_atomic(&log_file, raw) {
            Ok(()) => format!(
                "[Folded test output: {line_count} lines. Full log saved to {}]\n{}",
                log_file.display(),
                summary_line
            ),
            Err(e) => {
                hadron_lattice::term::warn(
                    hadron_lattice::term::Source::Gluon,
                    &format!("failed to persist folded test output to {}: {e}", log_file.display()),
                );
                format!(
                    "[Folded test output: {line_count} lines. Full log could not be saved: {e}]\n{}",
                    summary_line
                )
            }
        };
        (folded, true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hadron_lattice::{QuarkId, Kind};

    #[test]
    fn test_sliding_pruner_no_op_when_small() {
        let events = vec![
            Event::new(Actor::Human, None, Kind::Message { body: "Hello".to_string() }),
            Event::new(Actor::Quark(QuarkId::new("agy")), None, Kind::Message { body: "Hi there".to_string() }),
        ];
        let config = SlidingPrunerConfig::default();
        let (pruned, compacted) = SlidingContextPruner::prune_events(&events, &config);
        assert!(!compacted);
        assert_eq!(pruned.len(), 2);
    }

    #[test]
    fn test_sliding_pruner_compacts_older_events() {
        let mut events = Vec::new();
        for i in 0..15 {
            events.push(Event::new(
                Actor::Human,
                Some(QuarkId::new("agy")),
                Kind::Message {
                    body: format!("Message number {} with details", i),
                },
            ));
        }

        let config = SlidingPrunerConfig {
            max_recent_events: 5,
            max_summary_tokens: 200,
            compaction_threshold_tokens: 100,
        };

        let (pruned, compacted) = SlidingContextPruner::prune_events(&events, &config);
        assert!(compacted);
        assert_eq!(pruned.len(), 6); // 1 summary + 5 recent

        if let Kind::Message { body } = &pruned[0].kind {
            assert!(body.contains("compacted 10 older field events"));
            assert!(body.contains("Message number 0"));
        } else {
            panic!("Expected summary message event at head");
        }

        // The last event should still be message 14
        if let Kind::Message { body } = &pruned.last().unwrap().kind {
            assert!(body.contains("Message number 14"));
        } else {
            panic!("Expected message 14 at tail");
        }
    }

    #[test]
    fn test_fold_test_output_compacts_large_test_suites() {
        let tmp = tempfile::tempdir().unwrap();
        let mut lines = Vec::new();
        lines.push("running 45 tests".to_string());
        for i in 0..60 {
            lines.push(format!("test test_case_{i} ... ok"));
        }
        lines.push("test result: ok. 45 passed; 0 failed; 0 ignored".to_string());
        let raw = lines.join("\n");

        let (folded, did_fold) = SlidingContextPruner::fold_test_output(&raw, tmp.path());
        assert!(did_fold);
        assert!(folded.contains("[Folded test output: 62 lines. Full log saved to"));
        assert!(folded.contains("test result: ok. 45 passed; 0 failed"));

        let entries: Vec<_> = std::fs::read_dir(tmp.path())
            .unwrap()
            .filter_map(Result::ok)
            .collect();
        let logs: Vec<_> = entries
            .iter()
            .filter(|e| e.file_name().to_string_lossy().ends_with(".log"))
            .collect();
        let tmps: Vec<_> = entries
            .iter()
            .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
            .collect();
        assert_eq!(logs.len(), 1, "expected exactly one folded log file");
        assert_eq!(std::fs::read_to_string(logs[0].path()).unwrap(), raw);
        assert!(tmps.is_empty(), "atomic write must leave no stray .tmp files");
    }

    #[test]
    fn test_prune_projection_resolves_shared_scratch_dir_from_worktree_cwd() {
        let repo = tempfile::tempdir().unwrap();
        let wt_cwd = repo.path().join(".hadron").join("trees").join("cli-agy");
        std::fs::create_dir_all(&wt_cwd).unwrap();

        let mut lines = vec!["running 35 tests".to_string()];
        for i in 0..35 {
            lines.push(format!("test case_{i} ... ok"));
        }
        lines.push("test result: ok. 35 passed; 0 failed; 0 ignored".to_string());
        let events = vec![Event::new(
            Actor::Human,
            Some(QuarkId::new("cli-agy")),
            Kind::Message {
                body: lines.join("\n"),
            },
        )];
        let mut proj = Projection {
            task: "test".into(),
            invariants: String::new(),
            available_invariants: vec![],
            nucleus_digest: String::new(),
            nucleus_index: String::new(),
            nucleus_index_path: std::path::PathBuf::new(),
            nucleus_index_truncated: false,
            nucleus_index_budget_bytes: hadron_lattice::DEFAULT_NUCLEUS_INDEX_BUDGET_BYTES,
            nucleus_notes_dir: std::path::PathBuf::new(),
            live_activities: vec![],
            roster: vec![],
            field_window: events,
            field_truncated: false,
            git_diff: String::new(),
            isolated: true,
            cwd: wt_cwd.clone(),
            mode: hadron_lattice::Mode::default(),
            active_skill: None,
            named_specifically: true,
            from_human_directly: false,
            has_forge_tools: false,
            gate_baseline_summary: None,
            last_turn_outcome: None,
            rotation_handoff: None,
            quark_notebook: None,
            quark_pride: None,
            peer_touched_files: vec![],
            project_gate_rules: vec![],
        };
        let changed = SlidingContextPruner::prune_projection(&mut proj, &SlidingPrunerConfig::default());
        assert!(changed);
        assert!(
            !wt_cwd.join(".hadron").exists(),
            "prune_projection must not create nested <worktree>/.hadron/scratch"
        );
        assert!(
            repo.path().join(".hadron").join("scratch").is_dir(),
            "prune_projection must write folded logs into shared <repo_root>/.hadron/scratch"
        );
    }

    #[test]
    fn fold_test_output_reports_write_failure_truthfully() {
        let tmp = tempfile::tempdir().unwrap();
        // A regular file where a directory is expected causes `fs::write(file/test_output_*.log)` to fail
        let blocked_scratch = tmp.path().join("not_a_dir");
        std::fs::write(&blocked_scratch, "blocker").unwrap();

        let mut raw = String::new();
        for i in 0..35 {
            raw.push_str(&format!("test case_{i} ... ok\n"));
        }
        raw.push_str("test result: ok. 35 passed; 0 failed\n");

        let (folded, did_fold) = SlidingContextPruner::fold_test_output(&raw, &blocked_scratch);
        assert!(did_fold);
        assert!(
            folded.contains("could not be saved"),
            "folded output must not falsely claim log was saved when write fails: {folded}"
        );
        assert!(!folded.contains("Full log saved to"));
    }
}
