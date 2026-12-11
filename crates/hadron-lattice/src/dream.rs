//! Schema-v1 persistence for [`DreamSummary`] at `.hadron/nucleus/dream_summary.json`.
//!
//! Written by `hadron-gluon`'s `DreamDaemon` and read by `hadron-chamber` so the
//! Swarm Eval & Health dashboard can surface maintenance findings without running
//! filesystem scans on the UI thread.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// On-disk schema version for `.hadron/nucleus/dream_summary.json`.
pub const DREAM_SUMMARY_SCHEMA_VERSION: u32 = 1;

fn default_dream_schema_version() -> u32 {
    DREAM_SUMMARY_SCHEMA_VERSION
}

/// Summary produced by a `DreamDaemon` maintenance cycle.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DreamSummary {
    #[serde(default = "default_dream_schema_version")]
    pub schema_version: u32,
    pub notes_scanned: usize,
    pub notes_cleaned: usize,
    pub stale_worktrees_found: usize,
    #[serde(default)]
    pub orphan_notes: Vec<String>,
    #[serde(default)]
    pub dead_index_links: Vec<String>,
    #[serde(default)]
    pub duplicate_index_slugs: Vec<String>,
    #[serde(default)]
    pub cold_notes: Vec<String>,
    /// `features.md` lines over the prompt's per-row cap, as `<label> (<chars> chars)`.
    #[serde(default)]
    pub oversized_feature_rows: Vec<String>,
    pub timestamp: u64,
}

impl DreamSummary {
    /// Returns `true` when the cycle found actionable integrity issues that warrant
    /// a non-waking field advisory (`dead_index_links`, `duplicate_index_slugs`,
    /// `oversized_feature_rows`, or `stale_worktrees_found`).
    pub fn has_actionable_issues(&self) -> bool {
        !self.dead_index_links.is_empty()
            || !self.duplicate_index_slugs.is_empty()
            || !self.oversized_feature_rows.is_empty()
            || self.stale_worktrees_found > 0
    }
}

/// Canonical path to the persisted dream summary inside `nucleus_root`.
pub fn dream_summary_path(nucleus_root: &Path) -> PathBuf {
    nucleus_root.join("dream_summary.json")
}

/// Loads `.hadron/nucleus/dream_summary.json` if present.
///
/// Returns `Ok(None)` when the file does not exist; rejects future schema versions
/// (`schema_version > DREAM_SUMMARY_SCHEMA_VERSION`) or malformed JSON.
pub fn load_dream_summary(nucleus_root: &Path) -> Result<Option<DreamSummary>, String> {
    let path = dream_summary_path(nucleus_root);
    let Some(summary) = crate::json_store::read_json_if_exists::<DreamSummary>(&path)? else {
        return Ok(None);
    };
    crate::json_store::check_schema_version(
        &path,
        summary.schema_version,
        DREAM_SUMMARY_SCHEMA_VERSION,
    )?;
    Ok(Some(summary))
}

/// Atomically persists `summary` to `.hadron/nucleus/dream_summary.json`.
///
/// Refuses to overwrite an existing file written by a newer schema version.
pub fn save_dream_summary(nucleus_root: &Path, summary: &DreamSummary) -> Result<(), String> {
    let _ = load_dream_summary(nucleus_root)?;
    let mut payload = summary.clone();
    payload.schema_version = DREAM_SUMMARY_SCHEMA_VERSION;
    crate::json_store::write_json_atomic(&dream_summary_path(nucleus_root), &payload)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    fn sample_summary() -> DreamSummary {
        DreamSummary {
            schema_version: DREAM_SUMMARY_SCHEMA_VERSION,
            notes_scanned: 12,
            notes_cleaned: 1,
            stale_worktrees_found: 2,
            orphan_notes: vec!["orphan-a".to_string()],
            dead_index_links: vec!["missing-b".to_string()],
            duplicate_index_slugs: vec!["dup-c".to_string()],
            cold_notes: vec!["old-d".to_string()],
            oversized_feature_rows: vec!["Gluon Engine (18589 chars)".to_string()],
            timestamp: 1_700_000_000,
        }
    }

    #[test]
    fn missing_summary_returns_none() {
        let dir = tempdir().unwrap();
        assert_eq!(load_dream_summary(dir.path()).unwrap(), None);
    }

    #[test]
    fn save_and_load_round_trip_atomically() {
        let dir = tempdir().unwrap();
        let summary = sample_summary();
        save_dream_summary(dir.path(), &summary).unwrap();

        let loaded = load_dream_summary(dir.path())
            .unwrap()
            .expect("saved summary must load");
        assert_eq!(loaded, summary);
        assert!(loaded.has_actionable_issues());

        let leftovers: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
            .collect();
        assert!(leftovers.is_empty(), "atomic write must leave no temp files");
    }

    #[test]
    fn rejects_future_schema_version_without_clobbering() {
        let dir = tempdir().unwrap();
        let path = dream_summary_path(dir.path());
        std::fs::write(
            &path,
            r#"{"schema_version":99,"notes_scanned":0,"notes_cleaned":0,"stale_worktrees_found":0,"timestamp":1}"#,
        )
        .unwrap();

        let err = load_dream_summary(dir.path()).unwrap_err();
        assert!(err.contains("schema_version 99"));

        let save_err = save_dream_summary(dir.path(), &sample_summary()).unwrap_err();
        assert!(save_err.contains("schema_version 99"));
        assert!(std::fs::read_to_string(&path)
            .unwrap()
            .contains("\"schema_version\":99"));
    }
}
