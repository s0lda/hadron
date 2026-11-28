//! A cache of merge-gate results keyed by commit SHA (Standard Model Rule 5).
//!
//! When `main` HEAD was just verified by the merge gate, a quark starting on that
//! commit can read the recorded result instead of re-running the whole gate to
//! learn its baseline. One small JSON file, `<hadron_dir>/gates/baseline.json`,
//! bounded to the [`MAX_BASELINE_ENTRIES`] most recent commits.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub const GATE_BASELINE_SCHEMA_VERSION: u32 = 1;
pub const MAX_BASELINE_ENTRIES: usize = 16;

/// Shortest SHA prefix [`lookup_gate_baseline`] accepts, same as git's default abbrev.
const MIN_SHA_PREFIX: usize = 7;
/// Most pre-existing failure names the prompt line lists before summarizing the rest.
const MAX_PROMPT_FAILURES: usize = 5;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GateBaselineEntry {
    pub commit_sha: String,
    pub branch: String,
    pub command: String,
    pub passed: bool,
    pub passed_count: Option<usize>,
    pub failed_count: Option<usize>,
    pub ignored_count: Option<usize>,
    pub pre_existing_failures: Vec<String>,
    pub recorded_at_epoch_secs: u64,
    pub summary_tail: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GateBaselineCache {
    pub schema_version: u32,
    pub entries: BTreeMap<String, GateBaselineEntry>,
}

impl Default for GateBaselineCache {
    fn default() -> Self {
        Self { schema_version: GATE_BASELINE_SCHEMA_VERSION, entries: BTreeMap::new() }
    }
}

pub fn baseline_cache_path(hadron_dir: &Path) -> PathBuf {
    hadron_dir.join("gates").join("baseline.json")
}

/// The cache on disk; an empty v1 cache when the file does not exist yet.
/// A malformed file or one written by a newer schema is an error, never
/// silently treated as empty (it would be overwritten on the next record).
pub fn load_baseline_cache(hadron_dir: &Path) -> Result<GateBaselineCache, String> {
    let path = baseline_cache_path(hadron_dir);
    let Some(cache) = crate::json_store::read_json_if_exists::<GateBaselineCache>(&path)? else {
        return Ok(GateBaselineCache::default());
    };
    crate::json_store::check_schema_version(&path, cache.schema_version, GATE_BASELINE_SCHEMA_VERSION)?;
    Ok(cache)
}

/// Record (or replace) the gate result for `entry.commit_sha`, evicting the oldest
/// entries by `recorded_at_epoch_secs` beyond [`MAX_BASELINE_ENTRIES`].
pub fn record_gate_baseline(hadron_dir: &Path, entry: GateBaselineEntry) -> Result<(), String> {
    if entry.commit_sha.trim().is_empty() {
        return Err("gate baseline entry has an empty commit_sha".to_string());
    }
    let mut cache = load_baseline_cache(hadron_dir)?;
    cache.schema_version = GATE_BASELINE_SCHEMA_VERSION;
    cache.entries.insert(entry.commit_sha.clone(), entry);
    while cache.entries.len() > MAX_BASELINE_ENTRIES {
        let oldest = cache
            .entries
            .iter()
            .min_by_key(|(sha, e)| (e.recorded_at_epoch_secs, (*sha).clone()))
            .map(|(sha, _)| sha.clone())
            .expect("non-empty while over the cap");
        cache.entries.remove(&oldest);
    }
    crate::json_store::write_json_atomic(&baseline_cache_path(hadron_dir), &cache)
}

/// The recorded result for `commit_sha`: an exact key match, or a unique prefix
/// match when at least 7 characters are given. An ambiguous prefix is `Ok(None)`.
pub fn lookup_gate_baseline(hadron_dir: &Path, commit_sha: &str) -> Result<Option<GateBaselineEntry>, String> {
    let sha = commit_sha.trim();
    if sha.is_empty() {
        return Ok(None);
    }
    let mut cache = load_baseline_cache(hadron_dir)?;
    if let Some(hit) = cache.entries.remove(sha) {
        return Ok(Some(hit));
    }
    if sha.len() < MIN_SHA_PREFIX {
        return Ok(None);
    }
    let mut hits = cache.entries.into_values().filter(|e| e.commit_sha.starts_with(sha));
    match (hits.next(), hits.next()) {
        (Some(only), None) => Ok(Some(only)),
        _ => Ok(None),
    }
}

/// One line for a quark's prompt, e.g.
/// `Gate baseline main@cf174d1b: PASSED \`cargo test --workspace\` — 812 passed, 0 failed, 3 ignored`.
pub fn format_baseline_prompt_line(entry: &GateBaselineEntry) -> String {
    let short: String = entry.commit_sha.chars().take(8).collect();
    let verdict = if entry.passed { "PASSED" } else { "FAILED" };
    let counts: Vec<String> = [(entry.passed_count, "passed"), (entry.failed_count, "failed"), (entry.ignored_count, "ignored")]
        .into_iter()
        .filter_map(|(n, label)| n.map(|n| format!("{n} {label}")))
        .collect();
    let mut line = format!("Gate baseline {}@{short}: {verdict} `{}`", entry.branch, entry.command);
    if !counts.is_empty() {
        line.push_str(" — ");
        line.push_str(&counts.join(", "));
    }
    if !entry.pre_existing_failures.is_empty() {
        let shown: Vec<&str> =
            entry.pre_existing_failures.iter().take(MAX_PROMPT_FAILURES).map(String::as_str).collect();
        line.push_str("; pre-existing failures: ");
        line.push_str(&shown.join(", "));
        let more = entry.pre_existing_failures.len().saturating_sub(MAX_PROMPT_FAILURES);
        if more > 0 {
            line.push_str(&format!(" (+{more} more)"));
        }
    }
    line
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(sha: &str, at: u64) -> GateBaselineEntry {
        GateBaselineEntry {
            commit_sha: sha.to_string(),
            branch: "main".to_string(),
            command: "cargo test --workspace".to_string(),
            passed: true,
            passed_count: Some(12),
            failed_count: Some(0),
            ignored_count: None,
            pre_existing_failures: Vec::new(),
            recorded_at_epoch_secs: at,
            summary_tail: "test result: ok".to_string(),
        }
    }

    #[test]
    fn missing_file_is_an_empty_v1_cache_and_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(load_baseline_cache(dir.path()).unwrap(), GateBaselineCache::default());
        record_gate_baseline(dir.path(), entry("abcdef0123456789", 1)).unwrap();
        let cache = load_baseline_cache(dir.path()).unwrap();
        assert_eq!(cache.schema_version, 1);
        assert_eq!(cache.entries["abcdef0123456789"], entry("abcdef0123456789", 1));
        assert!(baseline_cache_path(dir.path()).ends_with("gates/baseline.json"));
    }

    #[test]
    fn eviction_keeps_the_most_recent_entries() {
        let dir = tempfile::tempdir().unwrap();
        for i in 0..(MAX_BASELINE_ENTRIES as u64 + 3) {
            record_gate_baseline(dir.path(), entry(&format!("sha{i:04}aaaaaaa"), 100 + i)).unwrap();
        }
        let cache = load_baseline_cache(dir.path()).unwrap();
        assert_eq!(cache.entries.len(), MAX_BASELINE_ENTRIES);
        for i in 0..3 {
            assert!(!cache.entries.contains_key(&format!("sha{i:04}aaaaaaa")), "oldest {i} evicted");
        }
        assert!(cache.entries.contains_key(&format!("sha{:04}aaaaaaa", MAX_BASELINE_ENTRIES + 2)));
    }

    #[test]
    fn lookup_by_exact_or_unique_prefix() {
        let dir = tempfile::tempdir().unwrap();
        record_gate_baseline(dir.path(), entry("cf174d1b99", 1)).unwrap();
        record_gate_baseline(dir.path(), entry("cf174d1c00", 2)).unwrap();
        assert_eq!(lookup_gate_baseline(dir.path(), "cf174d1b99").unwrap().unwrap().recorded_at_epoch_secs, 1);
        assert_eq!(lookup_gate_baseline(dir.path(), "cf174d1c").unwrap().unwrap().recorded_at_epoch_secs, 2);
        assert_eq!(lookup_gate_baseline(dir.path(), "cf174d1").unwrap(), None, "ambiguous prefix");
        assert_eq!(lookup_gate_baseline(dir.path(), "cf17").unwrap(), None, "too short");
        assert_eq!(lookup_gate_baseline(dir.path(), "").unwrap(), None);
    }

    #[test]
    fn forward_versions_and_garbage_are_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let path = baseline_cache_path(dir.path());
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, r#"{"schema_version":2,"entries":{}}"#).unwrap();
        assert!(load_baseline_cache(dir.path()).unwrap_err().contains("schema_version 2"));
        assert!(record_gate_baseline(dir.path(), entry("abcdef01", 1)).is_err(), "never overwrite a newer file");
        std::fs::write(&path, "not json").unwrap();
        assert!(load_baseline_cache(dir.path()).is_err());
    }

    #[test]
    fn prompt_line_is_one_concise_line() {
        let mut e = entry("cf174d1b99887766", 1);
        e.pre_existing_failures = vec!["a::b".to_string()];
        let line = format_baseline_prompt_line(&e);
        assert_eq!(
            line,
            "Gate baseline main@cf174d1b: PASSED `cargo test --workspace` — 12 passed, 0 failed; pre-existing failures: a::b"
        );
        assert!(!line.contains('\n'));
        e.pre_existing_failures = (0..8).map(|i| format!("t{i}")).collect();
        assert!(format_baseline_prompt_line(&e).ends_with("t0, t1, t2, t3, t4 (+3 more)"));
    }
}
