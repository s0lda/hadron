//! Nucleus lesson usage ledger: how often each `notes/<slug>.md` was opened, and when.
//!
//! Stored at `<nucleus_root>/usage.json`. Fed by `hadron-forge-mcp` when a quark queries
//! or reads a note; read by the `DreamDaemon` to report cold lessons. Telemetry, not a
//! source of truth: concurrent writers from different quark processes may drop an
//! increment (last rename wins), but can never leave a torn file.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

pub const NUCLEUS_USAGE_SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NoteUsageEntry {
    pub opens: u64,
    pub last_opened_epoch_secs: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_quark: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NucleusUsageLedger {
    pub schema_version: u32,
    /// Epoch timestamp (seconds) when usage telemetry first recorded a note open.
    /// Used by `DreamDaemon` to avoid falsely flagging pre-existing notes as cold
    /// before a full `cold_note_days` observation window has elapsed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tracking_started_epoch_secs: Option<u64>,
    #[serde(default)]
    pub notes: BTreeMap<String, NoteUsageEntry>,
}

impl Default for NucleusUsageLedger {
    fn default() -> Self {
        Self {
            schema_version: NUCLEUS_USAGE_SCHEMA_VERSION,
            tracking_started_epoch_secs: None,
            notes: BTreeMap::new(),
        }
    }
}

impl NucleusUsageLedger {
    /// Earliest epoch timestamp (seconds) at which this ledger began observing note opens.
    /// Prefers explicit `tracking_started_epoch_secs` (when non-zero), falling back to the
    /// earliest non-zero `last_opened_epoch_secs` across opened entries for v1 ledgers
    /// written before `tracking_started_epoch_secs` existed.
    pub fn telemetry_started_epoch_secs(&self) -> Option<u64> {
        if let Some(ts) = self.tracking_started_epoch_secs.filter(|&ts| ts > 0) {
            return Some(ts);
        }
        self.notes
            .values()
            .filter(|e| e.opens > 0 && e.last_opened_epoch_secs > 0)
            .map(|e| e.last_opened_epoch_secs)
            .min()
    }
}

pub fn usage_ledger_path(nucleus_root: &Path) -> PathBuf {
    nucleus_root.join("usage.json")
}

/// A missing file is an empty v1 ledger. A malformed file or a newer schema is an
/// error — never silently treated as empty, which would overwrite it on next record.
pub fn load_usage_ledger(nucleus_root: &Path) -> Result<NucleusUsageLedger, String> {
    let path = usage_ledger_path(nucleus_root);
    let raw = match std::fs::read_to_string(&path) {
        Ok(raw) => raw,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(NucleusUsageLedger::default()),
        Err(e) => return Err(format!("read {}: {e}", path.display())),
    };
    let ledger: NucleusUsageLedger =
        serde_json::from_str(&raw).map_err(|e| format!("parse {}: {e}", path.display()))?;
    if ledger.schema_version > NUCLEUS_USAGE_SCHEMA_VERSION {
        return Err(format!(
            "{} has schema_version {} but this build understands up to {NUCLEUS_USAGE_SCHEMA_VERSION}",
            path.display(),
            ledger.schema_version
        ));
    }
    Ok(ledger)
}

fn apply_note_open(
    ledger: &mut NucleusUsageLedger,
    slug: &str,
    now_epoch_secs: u64,
    quark: Option<&str>,
) -> NoteUsageEntry {
    let entry = ledger.notes.entry(slug.to_string()).or_default();
    entry.opens += 1;
    entry.last_opened_epoch_secs = now_epoch_secs;
    if let Some(q) = quark {
        entry.last_quark = Some(q.to_string());
    }
    entry.clone()
}

/// Increment open counts for each unique valid slug in a single atomic ledger write.
/// Returns the number of distinct note entries updated. If any slug fails
/// [`crate::promoter::validate_nucleus_slug`], returns `Err` without modifying disk.
pub fn record_note_opens<'a>(
    nucleus_root: &Path,
    slugs: impl IntoIterator<Item = &'a str>,
    quark: Option<&str>,
) -> Result<usize, String> {
    let unique: BTreeSet<&str> = slugs.into_iter().collect();
    if unique.is_empty() {
        return Ok(0);
    }
    for slug in &unique {
        crate::promoter::validate_nucleus_slug(slug)
            .map_err(|e| format!("invalid note slug {slug:?}: {e}"))?;
    }
    let mut ledger = load_usage_ledger(nucleus_root)?;
    ledger.schema_version = NUCLEUS_USAGE_SCHEMA_VERSION;
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    if ledger.tracking_started_epoch_secs.unwrap_or(0) == 0 {
        let earliest_existing = ledger
            .notes
            .values()
            .filter(|e| e.opens > 0 && e.last_opened_epoch_secs > 0)
            .map(|e| e.last_opened_epoch_secs)
            .min();
        ledger.tracking_started_epoch_secs = match (earliest_existing, (now > 0).then_some(now)) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        };
    }
    for slug in &unique {
        let _ = apply_note_open(&mut ledger, slug, now, quark);
    }
    let path = usage_ledger_path(nucleus_root);
    crate::json_store::write_json_atomic(&path, &ledger)?;
    Ok(unique.len())
}

/// `notes/<slug>.md` (optionally under `.hadron/nucleus/`, any leading dirs, either
/// separator) → `<slug>`. Anything else, including nested note dirs, is `None`.
pub fn extract_note_slug_from_path(path: &str) -> Option<String> {
    let normalized = path.trim().replace('\\', "/");
    let mut parts = normalized.rsplit('/');
    let file = parts.next()?;
    if parts.next()? != "notes" {
        return None;
    }
    let slug = file.strip_suffix(".md")?;
    crate::promoter::validate_nucleus_slug(slug)
        .is_ok()
        .then(|| slug.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_ledger_is_empty_v1() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(load_usage_ledger(dir.path()).unwrap(), NucleusUsageLedger::default());
    }

    #[test]
    fn record_persists_and_increments() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(record_note_opens(dir.path(), ["a-lesson"], Some("cli-agy-2")).unwrap(), 1);
        let first = load_usage_ledger(dir.path()).unwrap();
        assert_eq!(first.notes["a-lesson"].opens, 1);
        assert!(first.notes["a-lesson"].last_opened_epoch_secs > 0);
        assert!(first.tracking_started_epoch_secs.is_some_and(|ts| ts > 0));
        assert_eq!(
            first.telemetry_started_epoch_secs(),
            first.tracking_started_epoch_secs
        );

        assert_eq!(record_note_opens(dir.path(), ["a-lesson"], None).unwrap(), 1);
        assert_eq!(record_note_opens(dir.path(), ["other"], None).unwrap(), 1);

        let ledger = load_usage_ledger(dir.path()).unwrap();
        assert_eq!(ledger.schema_version, 1);
        assert_eq!(ledger.notes["a-lesson"].opens, 2);
        assert_eq!(
            ledger.notes["a-lesson"].last_quark.as_deref(),
            Some("cli-agy-2"),
            "None keeps the last known quark"
        );
        assert_eq!(ledger.notes["other"].opens, 1);
        assert_eq!(
            ledger.tracking_started_epoch_secs,
            first.tracking_started_epoch_secs,
            "subsequent opens preserve the original tracking_started_epoch_secs"
        );
        let leftovers: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
            .collect();
        assert!(leftovers.is_empty(), "atomic write must not leave temp files");
    }

    #[test]
    fn telemetry_started_falls_back_to_earliest_open_and_backfills_on_write() {
        let dir = tempfile::tempdir().unwrap();
        let path = usage_ledger_path(dir.path());
        std::fs::write(
            &path,
            r#"{"schema_version":1,"notes":{"old":{"opens":2,"last_opened_epoch_secs":1700000100},"newer":{"opens":1,"last_opened_epoch_secs":1700000500},"zero":{"opens":0,"last_opened_epoch_secs":1600000000}}}"#,
        )
        .unwrap();

        let loaded = load_usage_ledger(dir.path()).unwrap();
        assert_eq!(loaded.tracking_started_epoch_secs, None);
        assert_eq!(loaded.telemetry_started_epoch_secs(), Some(1_700_000_100));

        record_note_opens(dir.path(), ["newer"], Some("cli-agy")).unwrap();
        let updated = load_usage_ledger(dir.path()).unwrap();
        assert_eq!(updated.tracking_started_epoch_secs, Some(1_700_000_100));
        assert_eq!(updated.telemetry_started_epoch_secs(), Some(1_700_000_100));
    }

    #[test]
    fn rejects_newer_schema_and_malformed_without_clobbering() {
        let dir = tempfile::tempdir().unwrap();
        let path = usage_ledger_path(dir.path());
        std::fs::write(&path, r#"{"schema_version": 2, "notes": {}}"#).unwrap();
        assert!(load_usage_ledger(dir.path()).unwrap_err().contains("schema_version 2"));
        assert!(record_note_opens(dir.path(), ["x"], None).is_err());
        assert!(std::fs::read_to_string(&path).unwrap().contains("\"schema_version\": 2"));

        std::fs::write(&path, "not json").unwrap();
        assert!(load_usage_ledger(dir.path()).is_err());
        assert!(record_note_opens(dir.path(), ["x"], None).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "not json");
    }

    #[test]
    fn extracts_slugs_only_from_note_paths() {
        let ok = |p: &str, s: &str| assert_eq!(extract_note_slug_from_path(p).as_deref(), Some(s), "{p}");
        ok("notes/compiled-is-not-running.md", "compiled-is-not-running");
        ok(".hadron/nucleus/notes/bug-x.md", "bug-x");
        ok("/home/j/dev/hadron/.hadron/nucleus/notes/a_b.md", "a_b");
        ok(r"C:\repo\.hadron\nucleus\notes\win.md", "win");
        for bad in ["index.md", "notes/x.txt", "notes/.md", "notes/sub/x.md", "x.md", "notes/..md", "notes/---.md", "notes/a..b.md", ""] {
            assert_eq!(extract_note_slug_from_path(bad), None, "{bad}");
        }
        assert!(record_note_opens(tempfile::tempdir().unwrap().path(), ["../escape"], None).is_err());
        assert!(record_note_opens(tempfile::tempdir().unwrap().path(), ["a..b"], None).is_err());
    }

    #[test]
    fn supports_at_slugs_and_batched_record_note_opens() {
        let dir = tempfile::tempdir().unwrap();
        let at_slug = "actor_str-has-no-@-sigil";
        assert_eq!(
            extract_note_slug_from_path(&format!(".hadron/nucleus/notes/{at_slug}.md")).as_deref(),
            Some(at_slug)
        );
        // Empty batch must not create usage.json on disk.
        assert_eq!(record_note_opens(dir.path(), std::iter::empty::<&str>(), Some("orch")).unwrap(), 0);
        assert!(!usage_ledger_path(dir.path()).exists());

        // Deduplicates repeated slugs in one atomic write and records quark attribution.
        let updated = record_note_opens(dir.path(), [at_slug, "other-note", at_slug], Some("acp-agy")).unwrap();
        assert_eq!(updated, 2);
        let ledger = load_usage_ledger(dir.path()).unwrap();
        assert_eq!(ledger.notes[at_slug].opens, 1);
        assert_eq!(ledger.notes[at_slug].last_quark.as_deref(), Some("acp-agy"));
        assert_eq!(ledger.notes["other-note"].opens, 1);

        // Invalid slug in a batch must fail without partially mutating usage.json.
        assert!(record_note_opens(dir.path(), ["other-note", "../bad"], Some("acp-agy")).is_err());
        let unchanged = load_usage_ledger(dir.path()).unwrap();
        assert_eq!(unchanged.notes["other-note"].opens, 1);
    }
}
