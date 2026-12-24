//! "Sleep & Dream" Idle Autonomous Daemon.
//!
//! Executes low-priority background maintenance during workspace idle periods:
//! empty-note cleanup, nucleus index integrity checks (orphan notes, dead index
//! links, duplicate index slugs), cold-note detection from `usage.json`, oversized
//! `features.md` rows (over the prompt's per-row cap), and stale worktree detection without interrupting active quark turns.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

pub use hadron_lattice::dream::{DreamSummary, DREAM_SUMMARY_SCHEMA_VERSION};
use hadron_lattice::{Actor, Event, Kind, Severity};
use regex::Regex;

/// Default age threshold (in days) after which an unopened note is reported as cold.
pub const DEFAULT_COLD_NOTE_DAYS: u64 = 30;

/// Minimum interval (in seconds) between automatic idle `DreamDaemon` safe-point cycles.
pub const DREAM_IDLE_INTERVAL_SECS: u64 = 3600;

fn read_nucleus_markdown_for_dream(path: &Path, label: &str, max_bytes: usize) -> Option<String> {
    match hadron_lattice::json_store::read_bounded_utf8(path, max_bytes) {
        Ok(md) => Some(md),
        Err(e) if e.is_not_found() => None,
        Err(e) => {
            hadron_lattice::term::warn(
                hadron_lattice::term::Source::Gluon,
                &format!(
                    "dream_daemon: skipping oversized/unreadable {label} at {}: {e}",
                    path.display()
                ),
            );
            None
        }
    }
}

fn oversized_feature_rows_from_path(features_path: &Path, max_bytes: usize) -> Vec<String> {
    read_nucleus_markdown_for_dream(features_path, "features.md", max_bytes)
        .map(|md| hadron_gatekeeper::nucleus_linter::find_oversized_feature_rows(&md))
        .unwrap_or_default()
}

/// Minimum cooldown (in seconds) before re-emitting an identical `DreamDaemon` field advisory.
pub const DREAM_ADVISORY_MIN_INTERVAL_SECS: u64 = 6 * 3600;

const MAX_ADVISORY_PREVIEW_ITEMS: usize = 6;

/// Tracks the last emitted `DreamDaemon` advisory so repeated idle cycles do not
/// spam `field.jsonl` with identical warnings.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct DreamAdvisoryLimiter {
    last_advisory: Option<(String, u64)>,
}

impl DreamAdvisoryLimiter {
    /// Returns `true` and records `(advisory, now_epoch_secs)` if this advisory
    /// differs from the previous one or at least [`DREAM_ADVISORY_MIN_INTERVAL_SECS`]
    /// have elapsed since the previous identical emission.
    pub fn should_emit(&mut self, advisory: &str, now_epoch_secs: u64) -> bool {
        if let Some((prev, prev_ts)) = &self.last_advisory {
            if prev == advisory
                && now_epoch_secs.saturating_sub(*prev_ts) < DREAM_ADVISORY_MIN_INTERVAL_SECS
            {
                return false;
            }
        }
        self.last_advisory = Some((advisory.to_string(), now_epoch_secs));
        true
    }
}

/// Formats a non-waking `Actor::Gluon` field advisory when [`DreamSummary`] reports
/// actionable integrity issues (`dead_index_links`, `duplicate_index_slugs`, or
/// `stale_worktrees_found`). Returns `None` when none are present.
pub fn format_dream_advisory(summary: &DreamSummary) -> Option<String> {
    if !summary.has_actionable_issues() {
        return None;
    }
    let preview = |label: &str, items: &[String]| -> Option<String> {
        if items.is_empty() {
            return None;
        }
        let shown: Vec<&str> = items
            .iter()
            .take(MAX_ADVISORY_PREVIEW_ITEMS)
            .map(String::as_str)
            .collect();
        let extra = if items.len() > MAX_ADVISORY_PREVIEW_ITEMS {
            format!(" (+{} more)", items.len() - MAX_ADVISORY_PREVIEW_ITEMS)
        } else {
            String::new()
        };
        Some(format!(
            "- {label} ({}): `{}`{extra}",
            items.len(),
            shown.join("`, `")
        ))
    };

    let mut lines = vec!["DreamDaemon health advisory:".to_string()];
    if let Some(line) = preview("Dead index links", &summary.dead_index_links) {
        lines.push(line);
    }
    if let Some(line) = preview("Duplicate index slugs", &summary.duplicate_index_slugs) {
        lines.push(line);
    }
    if let Some(line) = preview(
        "Oversized features.md rows (truncated in prompts — trim to routing info)",
        &summary.oversized_feature_rows,
    ) {
        lines.push(line);
    }
    if summary.stale_worktrees_found > 0 {
        lines.push(format!(
            "- Stale worktrees without .git: {}",
            summary.stale_worktrees_found
        ));
    }
    lines.push("Run `/dream` for full details or reconcile `.hadron/nucleus/index.md`.".to_string());
    Some(lines.join("\n"))
}

/// Emits a rate-limited, non-waking `Actor::Gluon` advisory event when `summary`
/// contains actionable findings. Returns `true` if an event was appended.
pub(crate) async fn maybe_emit_dream_advisory(
    engine: &crate::engine::Engine,
    summary: &DreamSummary,
    limiter: &mut DreamAdvisoryLimiter,
) -> bool {
    let Some(advisory) = format_dream_advisory(summary) else {
        return false;
    };
    if !limiter.should_emit(&advisory, summary.timestamp) {
        return false;
    }
    if let Ok(events) = hadron_lattice::io::read_events(engine.field_path()) {
        let recently_emitted = events.iter().rev().take(50).any(|ev| {
            ev.from == Actor::Gluon
                && ev.to.is_none()
                && matches!(&ev.kind, Kind::Message { body } if body == &advisory)
                && summary
                    .timestamp
                    .saturating_sub(ev.ts.timestamp().max(0) as u64)
                    < DREAM_ADVISORY_MIN_INTERVAL_SECS
        });
        if recently_emitted {
            return false;
        }
    }

    let event = Event::new(Actor::Gluon, None, Kind::Message { body: advisory })
        .with_severity(Severity::Warning);
    if let Err(e) = engine.append(event).await {
        hadron_lattice::term::warn(
            hadron_lattice::term::Source::Gluon,
            &format!("emitting dream advisory failed: {e:#}"),
        );
        return false;
    }
    true
}

pub struct DreamDaemon;

impl DreamDaemon {
    /// Runs a single dream maintenance cycle on the repository using the current
    /// wall clock and [`DEFAULT_COLD_NOTE_DAYS`].
    pub fn run_cycle(repo_root: &Path) -> DreamSummary {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        Self::run_cycle_at(repo_root, now, DEFAULT_COLD_NOTE_DAYS)
    }

    /// Deterministic entrypoint for running a dream maintenance cycle at a specific
    /// epoch timestamp and cold-note day threshold.
    ///
    /// Safe by default: deletes ONLY 0-byte empty note files; orphan notes, dead
    /// links, duplicate index slugs, and cold notes are reported non-destructively.
    pub fn run_cycle_at(repo_root: &Path, now_epoch_secs: u64, cold_note_days: u64) -> DreamSummary {
        let mut notes_scanned = 0;
        let mut notes_cleaned = 0;
        let mut stale_worktrees_found = 0;

        let nucleus_root = repo_root.join(".hadron/nucleus");
        let notes_dir = nucleus_root.join("notes");
        let index_path = nucleus_root.join("index.md");

        // 1. Inspect nucleus notes on disk (clean 0-byte empty notes; record surviving slugs + mtimes)
        let mut surviving_notes: BTreeMap<String, Option<u64>> = BTreeMap::new();
        if let Ok(entries) = fs::read_dir(&notes_dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().is_some_and(|ext| ext == "md") {
                    notes_scanned += 1;
                    if let Ok(meta) = fs::metadata(&path) {
                        if meta.len() == 0 {
                            if fs::remove_file(&path).is_ok() {
                                notes_cleaned += 1;
                            }
                            continue;
                        }
                        if let Some(slug) = path.file_stem().and_then(|s| s.to_str()) {
                            let mtime_secs = meta
                                .modified()
                                .ok()
                                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                                .map(|d| d.as_secs());
                            surviving_notes.insert(slug.to_string(), mtime_secs);
                        }
                    }
                }
            }
        }

        // 2. Parse `.hadron/nucleus/index.md` for `notes/<slug>.md` links
        let max_doc_bytes = hadron_gatekeeper::nucleus_linter::MAX_NUCLEUS_LINT_DOC_BYTES;
        let mut index_slug_counts: BTreeMap<String, usize> = BTreeMap::new();
        if let Some(index_md) = read_nucleus_markdown_for_dream(&index_path, "index.md", max_doc_bytes)
        {
            for slug in parse_index_note_slugs(&index_md) {
                *index_slug_counts.entry(slug).or_insert(0) += 1;
            }
        }

        let mut referenced_slugs: BTreeSet<String> =
            index_slug_counts.keys().cloned().collect();

        // Also treat `.hadron/nucleus/invariants/*.md` `notes/<slug>.md` links as
        // referenced (not orphaned) without affecting `index.md` dead/duplicate checks.
        let invariants_dir = nucleus_root.join("invariants");
        if let Ok(entries) = fs::read_dir(&invariants_dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_file() && path.extension().is_some_and(|ext| ext == "md") {
                    if let Some(inv_md) =
                        read_nucleus_markdown_for_dream(&path, "invariant doc", max_doc_bytes)
                    {
                        for slug in parse_index_note_slugs(&inv_md) {
                            referenced_slugs.insert(slug);
                        }
                    }
                }
            }
        }

        let duplicate_index_slugs: Vec<String> = index_slug_counts
            .iter()
            .filter_map(|(slug, &count)| if count > 1 { Some(slug.clone()) } else { None })
            .collect();

        let dead_index_links: Vec<String> = index_slug_counts
            .keys()
            .filter(|slug| !surviving_notes.contains_key(*slug))
            .cloned()
            .collect();

        let orphan_notes: Vec<String> = surviving_notes
            .keys()
            .filter(|slug| !referenced_slugs.contains(slug.as_str()))
            .cloned()
            .collect();

        // 3. Read `<nucleus_root>/usage.json` via canonical `hadron-lattice` SSOT loader.
        //    When `usage.json` is missing, malformed, has a forward schema_version > 1,
        //    has zero recorded opens, or has not yet observed a full `cold_note_days`
        //    window since tracking started, report no cold notes rather than falsely
        //    flagging pre-existing notes as cold.
        let usage_path = hadron_lattice::nucleus_usage::usage_ledger_path(&nucleus_root);
        let cold_notes = if !usage_path.exists() {
            Vec::new()
        } else {
            match hadron_lattice::nucleus_usage::load_usage_ledger(&nucleus_root) {
                Ok(ledger) if ledger.notes.values().any(|e| e.opens > 0) => {
                    let threshold_secs = cold_note_days.saturating_mul(86_400);
                    let telemetry_mature = ledger
                        .telemetry_started_epoch_secs()
                        .is_some_and(|started| {
                            now_epoch_secs.saturating_sub(started) >= threshold_secs
                        });
                    if !telemetry_mature {
                        Vec::new()
                    } else {
                        surviving_notes
                            .iter()
                            .filter_map(|(slug, mtime_opt)| {
                                let mtime = (*mtime_opt)?;
                                let age = now_epoch_secs.saturating_sub(mtime);
                                let opens = ledger.notes.get(slug).map(|e| e.opens).unwrap_or(0);
                                if age >= threshold_secs && opens == 0 {
                                    Some(slug.clone())
                                } else {
                                    None
                                }
                            })
                            .collect()
                    }
                }
                Ok(_) | Err(_) => Vec::new(),
            }
        };

        let oversized_feature_rows = oversized_feature_rows_from_path(
            &nucleus_root.join("features.md"),
            hadron_gatekeeper::nucleus_linter::MAX_NUCLEUS_LINT_DOC_BYTES,
        );

        // 4. Inspect worktrees directory
        let trees_dir = repo_root.join(".hadron/trees");
        if let Ok(entries) = fs::read_dir(&trees_dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() && !path.join(".git").exists() {
                    stale_worktrees_found += 1;
                }
            }
        }

        let summary = DreamSummary {
            schema_version: DREAM_SUMMARY_SCHEMA_VERSION,
            notes_scanned,
            notes_cleaned,
            stale_worktrees_found,
            orphan_notes,
            dead_index_links,
            duplicate_index_slugs,
            cold_notes,
            oversized_feature_rows,
            timestamp: now_epoch_secs,
        };
        if let Err(e) = hadron_lattice::dream::save_dream_summary(&nucleus_root, &summary) {
            hadron_lattice::term::warn(
                hadron_lattice::term::Source::Gluon,
                &format!("saving dream_summary.json failed: {e}"),
            );
        }
        summary
    }
}

/// Extract all `notes/<slug>.md` link targets from markdown text in document order.
fn parse_index_note_slugs(markdown: &str) -> Vec<String> {
    static RE: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    let re = RE.get_or_init(|| {
        Regex::new(r"notes/([A-Za-z0-9][A-Za-z0-9._@-]*)\.md")
            .expect("static note link regex")
    });
    re.captures_iter(markdown)
        .filter_map(|cap| cap.get(1).map(|m| m.as_str().to_string()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn test_dream_daemon_cycle_cleans_empty_and_detects_stale_trees() {
        let tmp = tempdir().unwrap();
        let root = tmp.path();

        let nucleus = root.join(".hadron/nucleus");
        let notes = nucleus.join("notes");
        fs::create_dir_all(&notes).unwrap();
        fs::write(notes.join("good-note.md"), b"valid note content").unwrap();
        fs::write(notes.join("empty-note.md"), b"").unwrap(); // should be cleaned
        fs::write(
            nucleus.join("index.md"),
            "- [good-note](notes/good-note.md) — valid lesson\n",
        )
        .unwrap();

        let trees = root.join(".hadron/trees");
        fs::create_dir_all(trees.join("corrupted-tree")).unwrap(); // no .git, marked stale

        let summary = DreamDaemon::run_cycle(root);
        assert_eq!(summary.notes_scanned, 2);
        assert_eq!(summary.notes_cleaned, 1);
        assert_eq!(summary.stale_worktrees_found, 1);
        assert!(summary.orphan_notes.is_empty());
        assert!(summary.dead_index_links.is_empty());
        assert!(summary.duplicate_index_slugs.is_empty());
        assert!(!notes.join("empty-note.md").exists());
        assert!(notes.join("good-note.md").exists());
    }

    #[test]
    fn test_dream_daemon_detects_orphans_dead_links_and_duplicates_non_destructively() {
        let tmp = tempdir().unwrap();
        let root = tmp.path();

        let nucleus = root.join(".hadron/nucleus");
        let notes = nucleus.join("notes");
        fs::create_dir_all(&notes).unwrap();
        fs::write(notes.join("linked.md"), b"linked note").unwrap();
        fs::write(notes.join("orphan-alpha.md"), b"unindexed note").unwrap();
        fs::write(
            nucleus.join("index.md"),
            concat!(
                "- [linked](notes/linked.md) — first entry\n",
                "- [linked](notes/linked.md) — duplicate entry\n",
                "- [missing-note](notes/missing-note.md) — dead link\n",
            ),
        )
        .unwrap();

        let summary = DreamDaemon::run_cycle(root);
        assert_eq!(summary.notes_scanned, 2);
        assert_eq!(summary.notes_cleaned, 0);
        assert_eq!(summary.orphan_notes, vec!["orphan-alpha".to_string()]);
        assert_eq!(summary.dead_index_links, vec!["missing-note".to_string()]);
        assert_eq!(summary.duplicate_index_slugs, vec!["linked".to_string()]);
        // Non-empty orphan notes must NEVER be deleted automatically.
        assert!(notes.join("orphan-alpha.md").exists());
    }

    #[test]
    fn test_dream_daemon_detects_cold_notes_and_respects_usage_schema_guard() {
        let tmp = tempdir().unwrap();
        let root = tmp.path();

        let nucleus = root.join(".hadron/nucleus");
        let notes = nucleus.join("notes");
        fs::create_dir_all(&notes).unwrap();
        fs::write(notes.join("hot-note.md"), b"opened recently").unwrap();
        fs::write(notes.join("cold-note.md"), b"never opened").unwrap();
        fs::write(
            nucleus.join("index.md"),
            "- [hot-note](notes/hot-note.md) — hot\n- [cold-note](notes/cold-note.md) — cold\n",
        )
        .unwrap();
        fs::write(
            nucleus.join("usage.json"),
            r#"{"schema_version":1,"notes":{"hot-note":{"opens":3,"last_opened_epoch_secs":1700000000},"cold-note":{"opens":0,"last_opened_epoch_secs":0}}}"#,
        )
        .unwrap();

        let future_now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs()
            + (DEFAULT_COLD_NOTE_DAYS + 1) * 86_400;

        let summary = DreamDaemon::run_cycle_at(root, future_now, DEFAULT_COLD_NOTE_DAYS);
        assert_eq!(summary.cold_notes, vec!["cold-note".to_string()]);
        assert!(notes.join("cold-note.md").exists(), "cold notes must not be deleted");

        // Forward schema_version > 1 must fail safe and skip cold-note flagging.
        fs::write(
            nucleus.join("usage.json"),
            r#"{"schema_version":2,"notes":{}}"#,
        )
        .unwrap();
        let guarded = DreamDaemon::run_cycle_at(root, future_now, DEFAULT_COLD_NOTE_DAYS);
        assert!(guarded.cold_notes.is_empty());

        let persisted = hadron_lattice::dream::load_dream_summary(&nucleus)
            .unwrap()
            .expect("dream_summary.json must be persisted");
        assert_eq!(persisted, guarded);
    }

    #[test]
    fn test_dream_daemon_suppresses_cold_notes_until_telemetry_window_matures() {
        let tmp = tempdir().unwrap();
        let root = tmp.path();
        let nucleus = root.join(".hadron/nucleus");
        let notes = nucleus.join("notes");
        fs::create_dir_all(&notes).unwrap();
        fs::write(notes.join("hot-note.md"), b"opened recently").unwrap();
        fs::write(notes.join("old-unopened.md"), b"never opened yet").unwrap();
        fs::write(
            nucleus.join("index.md"),
            "- [hot-note](notes/hot-note.md) — hot\n- [old-unopened](notes/old-unopened.md) — old\n",
        )
        .unwrap();

        let future_now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs()
            + (DEFAULT_COLD_NOTE_DAYS + 10) * 86_400;

        // Telemetry only started 1 day before `future_now` (< 30d window): must NOT flag cold notes.
        let started_recent = future_now - 86_400;
        fs::write(
            nucleus.join("usage.json"),
            format!(
                r#"{{"schema_version":1,"tracking_started_epoch_secs":{started_recent},"notes":{{"hot-note":{{"opens":2,"last_opened_epoch_secs":{started_recent}}}}}}}"#
            ),
        )
        .unwrap();
        let young = DreamDaemon::run_cycle_at(root, future_now, DEFAULT_COLD_NOTE_DAYS);
        assert!(
            young.cold_notes.is_empty(),
            "young telemetry ledger (<30d) must not flag cold notes, got {:?}",
            young.cold_notes
        );

        // Once telemetry itself spans >= 30 days, genuinely unopened old notes ARE flagged.
        let mature_now = started_recent + DEFAULT_COLD_NOTE_DAYS * 86_400;
        let mature = DreamDaemon::run_cycle_at(root, mature_now, DEFAULT_COLD_NOTE_DAYS);
        assert_eq!(mature.cold_notes, vec!["old-unopened".to_string()]);
    }

    #[test]
    fn test_dream_summary_persistence_preserves_future_schema_and_emits_rate_limited_advisory() {
        let tmp = tempdir().unwrap();
        let root = tmp.path();
        let nucleus = root.join(".hadron/nucleus");
        let notes = nucleus.join("notes");
        fs::create_dir_all(&notes).unwrap();
        fs::write(
            nucleus.join("index.md"),
            "- [missing](notes/missing.md) — dead\n",
        )
        .unwrap();

        let summary = DreamDaemon::run_cycle_at(root, 1_700_000_000, DEFAULT_COLD_NOTE_DAYS);
        assert_eq!(summary.dead_index_links, vec!["missing".to_string()]);
        let loaded = hadron_lattice::dream::load_dream_summary(&nucleus)
            .unwrap()
            .expect("dream_summary.json must exist");
        assert_eq!(loaded, summary);

        let advisory = format_dream_advisory(&summary).expect("actionable dead link advisory");
        assert!(advisory.contains("Dead index links (1): `missing`"));
        assert!(!advisory.contains('@'), "non-waking advisory must not contain @");

        let mut limiter = DreamAdvisoryLimiter::default();
        assert!(limiter.should_emit(&advisory, 1_700_000_000));
        assert!(!limiter.should_emit(&advisory, 1_700_000_000 + 3600));
        assert!(limiter.should_emit(
            &advisory,
            1_700_000_000 + DREAM_ADVISORY_MIN_INTERVAL_SECS
        ));

        // Forward schema_version > 1 must never be clobbered by run_cycle.
        let summary_path = hadron_lattice::dream::dream_summary_path(&nucleus);
        fs::write(
            &summary_path,
            r#"{"schema_version":99,"notes_scanned":0,"notes_cleaned":0,"stale_worktrees_found":0,"timestamp":1}"#,
        )
        .unwrap();
        let _ = DreamDaemon::run_cycle_at(root, 1_700_050_000, DEFAULT_COLD_NOTE_DAYS);
        assert!(fs::read_to_string(&summary_path)
            .unwrap()
            .contains("\"schema_version\":99"));
    }

    #[test]
    fn test_dream_daemon_reports_no_cold_notes_when_usage_ledger_uninitialized_or_empty() {
        let tmp = tempdir().unwrap();
        let root = tmp.path();
        let nucleus = root.join(".hadron/nucleus");
        let notes = nucleus.join("notes");
        fs::create_dir_all(&notes).unwrap();
        fs::write(notes.join("old-note-a.md"), b"lesson a").unwrap();
        fs::write(notes.join("old-note-b.md"), b"lesson b").unwrap();
        fs::write(
            nucleus.join("index.md"),
            "- [old-note-a](notes/old-note-a.md) — a\n- [old-note-b](notes/old-note-b.md) — b\n",
        )
        .unwrap();

        let future_now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs()
            + (DEFAULT_COLD_NOTE_DAYS + 10) * 86_400;

        // 1. Missing usage.json -> cold_notes must be empty (not all notes).
        let missing_summary = DreamDaemon::run_cycle_at(root, future_now, DEFAULT_COLD_NOTE_DAYS);
        assert!(
            missing_summary.cold_notes.is_empty(),
            "missing usage.json must yield empty cold_notes, got {:?}",
            missing_summary.cold_notes
        );

        // 2. Present usage.json with empty notes map -> cold_notes must be empty.
        fs::write(nucleus.join("usage.json"), r#"{"schema_version":1,"notes":{}}"#).unwrap();
        let empty_summary = DreamDaemon::run_cycle_at(root, future_now, DEFAULT_COLD_NOTE_DAYS);
        assert!(empty_summary.cold_notes.is_empty());

        // 3. Present usage.json where all entries have 0 opens -> cold_notes must be empty.
        fs::write(
            nucleus.join("usage.json"),
            r#"{"schema_version":1,"notes":{"old-note-a":{"opens":0,"last_opened_epoch_secs":0}}}"#,
        )
        .unwrap();
        let zero_opens_summary = DreamDaemon::run_cycle_at(root, future_now, DEFAULT_COLD_NOTE_DAYS);
        assert!(zero_opens_summary.cold_notes.is_empty());
    }

    #[test]
    fn test_dream_daemon_flags_oversized_feature_rows() {
        let tmp = tempdir().unwrap();
        let root = tmp.path();
        let nucleus = root.join(".hadron/nucleus");
        fs::create_dir_all(nucleus.join("notes")).unwrap();
        let big = "ü".repeat(crate::engine::FEATURE_ROW_MAX_CHARS);
        fs::write(
            nucleus.join("features.md"),
            format!("| Feature | Status |\n|---|---|\n| **Gluon Engine** | {big} |\n| **Small** | Live |\n### PTY\n- **Status**: {big}\n- **Logic**: {big}{big}\n"),
        )
        .unwrap();
        let summary = DreamDaemon::run_cycle_at(root, 1_700_000_000, DEFAULT_COLD_NOTE_DAYS);
        assert_eq!(summary.oversized_feature_rows.len(), 2, "{:?}", summary.oversized_feature_rows);
        assert!(summary.oversized_feature_rows[0].starts_with("Gluon Engine ("), "{:?}", summary.oversized_feature_rows);
        assert!(summary.has_actionable_issues());
        let advisory = format_dream_advisory(&summary).expect("oversized rows are actionable");
        assert!(advisory.contains("Oversized features.md rows"), "{advisory}");
        assert!(advisory.contains("Gluon Engine"), "{advisory}");

        fs::write(nucleus.join("features.md"), "| **Small** | Live |\n").unwrap();
        let clean = DreamDaemon::run_cycle_at(root, 1_700_000_000, DEFAULT_COLD_NOTE_DAYS);
        assert!(clean.oversized_feature_rows.is_empty());
    }

    #[tokio::test]
    async fn test_maybe_emit_dream_advisory_appends_non_waking_and_dedups_across_field() {
        let tmp = tempdir().unwrap();
        let field_path = tmp.path().join("field.jsonl");
        let engine = crate::engine::Engine::new(field_path.clone(), vec![], 8);
        let summary = DreamSummary {
            schema_version: DREAM_SUMMARY_SCHEMA_VERSION,
            notes_scanned: 1,
            notes_cleaned: 0,
            stale_worktrees_found: 1,
            orphan_notes: vec![],
            dead_index_links: vec!["broken-link".into()],
            duplicate_index_slugs: vec![],
            cold_notes: vec![],
            oversized_feature_rows: vec![],
            timestamp: chrono::Utc::now().timestamp().max(0) as u64,
        };
        let mut limiter = DreamAdvisoryLimiter::default();
        assert!(maybe_emit_dream_advisory(&engine, &summary, &mut limiter).await);
        assert!(!maybe_emit_dream_advisory(&engine, &summary, &mut limiter).await);

        // Fresh limiter simulating daemon restart also respects recent field.jsonl emission.
        let mut restarted_limiter = DreamAdvisoryLimiter::default();
        assert!(!maybe_emit_dream_advisory(&engine, &summary, &mut restarted_limiter).await);

        let events = hadron_lattice::io::read_events(&field_path).unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].from, Actor::Gluon);
        assert!(events[0].to.is_none());
        assert_eq!(events[0].severity, Some(Severity::Warning));
    }

    #[test]
    fn test_dream_daemon_supports_at_slugs_and_invariant_links_while_preserving_index_checks() {
        let tmp = tempdir().unwrap();
        let root = tmp.path();

        let nucleus = root.join(".hadron/nucleus");
        let notes = nucleus.join("notes");
        let invariants = nucleus.join("invariants");
        fs::create_dir_all(&notes).unwrap();
        fs::create_dir_all(&invariants).unwrap();

        // 1. `@`-bearing slug referenced from index.md.
        fs::write(notes.join("actor_str-has-no-@-sigil.md"), b"at-slug lesson").unwrap();
        // 2. Note referenced ONLY from invariants/always.md (graduated per Rule 9.3).
        fs::write(notes.join("graduated-invariant-note.md"), b"graduated lesson").unwrap();
        // 3. Note referenced from another invariants/*.md file.
        fs::write(notes.join("secondary-invariant-note.md"), b"extra invariant lesson").unwrap();
        // 4. Truly unreferenced note (including one with `@`) must still be reported as orphan.
        fs::write(notes.join("true-orphan.md"), b"unlinked").unwrap();
        fs::write(notes.join("unlinked-@-note.md"), b"unlinked at").unwrap();
        // 5. Note mentioned only in a non-.md file inside invariants/ must NOT count as referenced.
        fs::write(notes.join("ignored-txt-note.md"), b"only in txt").unwrap();

        fs::write(
            nucleus.join("index.md"),
            "- [actor_str-has-no-@-sigil](notes/actor_str-has-no-@-sigil.md) — bare id\n",
        )
        .unwrap();

        fs::write(
            invariants.join("always.md"),
            concat!(
                "- Rule A → `notes/graduated-invariant-note.md`\n",
                "- Duplicate ref in invariant → `notes/graduated-invariant-note.md`\n",
                "- Missing invariant target → `notes/missing-from-invariant.md`\n",
            ),
        )
        .unwrap();
        fs::write(
            invariants.join("extra.md"),
            "See [note](notes/secondary-invariant-note.md) and [at](notes/actor_str-has-no-@-sigil.md)\n",
        )
        .unwrap();
        fs::write(
            invariants.join("notes.txt"),
            "notes/ignored-txt-note.md\n",
        )
        .unwrap();

        let summary = DreamDaemon::run_cycle(root);
        assert_eq!(summary.notes_scanned, 6);
        assert_eq!(
            summary.orphan_notes,
            vec![
                "ignored-txt-note".to_string(),
                "true-orphan".to_string(),
                "unlinked-@-note".to_string(),
            ]
        );
        // Dead links and duplicate slugs strictly audit `index.md`, never `invariants/*.md`.
        assert!(
            summary.dead_index_links.is_empty(),
            "dead links in invariants must not enter dead_index_links: {:?}",
            summary.dead_index_links
        );
        assert!(
            summary.duplicate_index_slugs.is_empty(),
            "repeated links across invariants/index must not enter duplicate_index_slugs: {:?}",
            summary.duplicate_index_slugs
        );
    }

    #[test]
    fn test_oversized_feature_rows_from_path_enforces_bounded_read() {
        let tmp = tempdir().unwrap();
        let missing = tmp.path().join("missing.md");
        assert!(oversized_feature_rows_from_path(&missing, 1024).is_empty());

        let features = tmp.path().join("features.md");
        let bloated = format!(
            "| **Huge** | {} | `a.rs` |\n",
            "x".repeat(hadron_gatekeeper::nucleus_linter::FEATURE_ROW_MAX_CHARS + 10)
        );
        fs::write(&features, &bloated).unwrap();

        // Within cap -> detects oversized feature row normally.
        let rows = oversized_feature_rows_from_path(&features, bloated.len() + 64);
        assert_eq!(rows.len(), 1);
        assert!(rows[0].starts_with("Huge ("), "{rows:?}");

        // Over cap -> bounded reader rejects without panicking or loading unbounded bytes.
        assert!(oversized_feature_rows_from_path(&features, 64).is_empty());
    }

    #[test]
    fn test_run_cycle_skips_oversized_index_and_invariant_docs() {
        let tmp = tempdir().unwrap();
        let root = tmp.path();
        let nucleus = root.join(".hadron/nucleus");
        let notes = nucleus.join("notes");
        let invariants = nucleus.join("invariants");
        fs::create_dir_all(&notes).unwrap();
        fs::create_dir_all(&invariants).unwrap();

        let max_bytes = hadron_gatekeeper::nucleus_linter::MAX_NUCLEUS_LINT_DOC_BYTES;
        fs::write(notes.join("indexed-in-huge.md"), b"note body").unwrap();
        fs::write(notes.join("inv-small-ref.md"), b"referenced by small inv").unwrap();
        fs::write(notes.join("inv-huge-ref.md"), b"only in oversized inv").unwrap();

        let mut huge_index =
            "- [indexed-in-huge](notes/indexed-in-huge.md) — hook\n".to_string();
        huge_index.push_str(&" ".repeat(max_bytes + 1));
        fs::write(nucleus.join("index.md"), huge_index).unwrap();

        let mut huge_inv = "See notes/inv-huge-ref.md\n".to_string();
        huge_inv.push_str(&" ".repeat(max_bytes + 1));
        fs::write(invariants.join("huge.md"), huge_inv).unwrap();
        fs::write(invariants.join("small.md"), "See notes/inv-small-ref.md\n").unwrap();

        let summary = DreamDaemon::run_cycle(root);
        assert_eq!(summary.notes_scanned, 3);
        assert_eq!(
            summary.orphan_notes,
            vec!["indexed-in-huge".to_string(), "inv-huge-ref".to_string()],
            "oversized index.md and huge.md must be skipped while small.md is still read"
        );
    }
}
