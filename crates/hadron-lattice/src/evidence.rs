//! An engine-recorded ledger of commands a quark ran, so a report can cite
//! `[ev-N]` instead of pasting terminal output (Standard Model Rule 6).
//!
//! One JSON file per scope, `<hadron_dir>/evidence/<scope>.json`, bounded to the
//! [`MAX_EVIDENCE_ENTRIES`] most recent entries. Ids are monotonic per scope and
//! never reused, even after the oldest entries are trimmed.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

pub const EVIDENCE_SCHEMA_VERSION: u32 = 1;
pub const MAX_EVIDENCE_ENTRIES: usize = 64;

/// Longest output tail kept per entry.
const MAX_TAIL_CHARS: usize = 2_000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EvidenceEntry {
    pub id: String,
    pub quark: Option<String>,
    pub program: String,
    pub args: Vec<String>,
    pub exit_code: Option<i32>,
    pub timed_out: bool,
    pub tail_summary: String,
    pub recorded_at_epoch_secs: u64,
}

impl EvidenceEntry {
    /// The command exited 0 within its deadline.
    pub fn succeeded(&self) -> bool {
        self.exit_code == Some(0) && !self.timed_out
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EvidenceLedger {
    pub schema_version: u32,
    pub next_seq: u64,
    pub entries: Vec<EvidenceEntry>,
}

impl Default for EvidenceLedger {
    fn default() -> Self {
        Self { schema_version: EVIDENCE_SCHEMA_VERSION, next_seq: 1, entries: Vec::new() }
    }
}

/// `<hadron_dir>/evidence/<scope>.json`; `scope` must pass
/// [`crate::quark_state::sanitize_state_key`].
pub fn evidence_ledger_path(hadron_dir: &Path, scope: &str) -> Result<PathBuf, String> {
    let scope = crate::quark_state::sanitize_state_key(scope)?;
    Ok(hadron_dir.join("evidence").join(format!("{scope}.json")))
}

/// The scope's ledger; an empty v1 ledger when none exists yet.
pub fn load_evidence_ledger(hadron_dir: &Path, scope: &str) -> Result<EvidenceLedger, String> {
    let path = evidence_ledger_path(hadron_dir, scope)?;
    let Some(ledger) = crate::json_store::read_json_if_exists::<EvidenceLedger>(&path)? else {
        return Ok(EvidenceLedger::default());
    };
    crate::json_store::check_schema_version(&path, ledger.schema_version, EVIDENCE_SCHEMA_VERSION)?;
    Ok(ledger)
}

/// Record one finished command and return its entry (with its new `ev-N` id).
///
/// Read-modify-write: two processes appending to the same scope at the same
/// instant can lose one entry (never corrupt the file — the write is atomic).
#[allow(clippy::too_many_arguments)]
pub fn append_evidence(
    hadron_dir: &Path,
    scope: &str,
    quark: Option<&str>,
    program: &str,
    args: &[String],
    exit_code: Option<i32>,
    timed_out: bool,
    tail_summary: &str,
) -> Result<EvidenceEntry, String> {
    let path = evidence_ledger_path(hadron_dir, scope)?;
    let mut ledger = load_evidence_ledger(hadron_dir, scope)?;
    let seq = ledger.next_seq.max(1);
    let entry = EvidenceEntry {
        id: format!("ev-{seq}"),
        quark: quark.map(str::to_string),
        program: program.to_string(),
        args: args.to_vec(),
        exit_code,
        timed_out,
        tail_summary: tail_chars(tail_summary, MAX_TAIL_CHARS),
        recorded_at_epoch_secs: SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0),
    };
    ledger.schema_version = EVIDENCE_SCHEMA_VERSION;
    ledger.next_seq = seq + 1;
    ledger.entries.push(entry.clone());
    let excess = ledger.entries.len().saturating_sub(MAX_EVIDENCE_ENTRIES);
    ledger.entries.drain(..excess);
    crate::json_store::write_json_atomic(&path, &ledger)?;
    Ok(entry)
}

/// Deduplicated `ev-<digits>` ids cited in `text` (`[ev-1]`, `ev-2`, …), in first-seen order.
/// `prev-3` or `ev-3x` are not citations.
pub fn extract_evidence_ids(text: &str) -> Vec<String> {
    let bytes = text.as_bytes();
    let mut ids: Vec<String> = Vec::new();
    let is_word = |b: u8| b.is_ascii_alphanumeric() || b == b'_' || b == b'-';
    let mut i = 0;
    while let Some(off) = text[i..].find("ev-") {
        let start = i + off;
        let digits_start = start + 3;
        let digits_end = digits_start + bytes[digits_start..].iter().take_while(|b| b.is_ascii_digit()).count();
        let left_ok = start == 0 || !is_word(bytes[start - 1]);
        let right_ok = digits_end == bytes.len() || !is_word(bytes[digits_end]);
        if digits_end > digits_start && left_ok && right_ok {
            let id = &text[start..digits_end];
            if !ids.iter().any(|seen| seen == id) {
                ids.push(id.to_string());
            }
        }
        i = digits_start;
    }
    ids
}

/// The last `max` chars of `text`, cut on a char boundary, with `…` when cut.
fn tail_chars(text: &str, max: usize) -> String {
    let count = text.chars().count();
    if count <= max {
        return text.to_string();
    }
    let cut = text.char_indices().nth(count - max).map(|(i, _)| i).unwrap_or(0);
    format!("…{}", &text[cut..])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn append(dir: &Path, exit: Option<i32>) -> EvidenceEntry {
        append_evidence(dir, "cli-agy-2", Some("cli-agy-2"), "cargo", &["test".to_string()], exit, false, "test result: ok")
            .unwrap()
    }

    #[test]
    fn ids_are_monotonic_and_survive_trimming() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(load_evidence_ledger(dir.path(), "cli-agy-2").unwrap(), EvidenceLedger::default());
        assert_eq!(append(dir.path(), Some(0)).id, "ev-1");
        assert_eq!(append(dir.path(), Some(1)).id, "ev-2");
        for _ in 0..MAX_EVIDENCE_ENTRIES {
            append(dir.path(), Some(0));
        }
        let ledger = load_evidence_ledger(dir.path(), "cli-agy-2").unwrap();
        assert_eq!(ledger.entries.len(), MAX_EVIDENCE_ENTRIES);
        assert_eq!(ledger.entries[0].id, "ev-3", "two oldest trimmed");
        assert_eq!(ledger.next_seq, MAX_EVIDENCE_ENTRIES as u64 + 3);
        assert_eq!(append(dir.path(), Some(0)).id, format!("ev-{}", MAX_EVIDENCE_ENTRIES + 3));
    }

    #[test]
    fn succeeded_requires_exit_zero_within_deadline() {
        let dir = tempfile::tempdir().unwrap();
        assert!(append(dir.path(), Some(0)).succeeded());
        assert!(!append(dir.path(), Some(101)).succeeded());
        assert!(!append(dir.path(), None).succeeded());
        let timed = append_evidence(dir.path(), "s", None, "cargo", &[], Some(0), true, "").unwrap();
        assert!(!timed.succeeded());
    }

    #[test]
    fn scopes_are_sanitized_and_forward_versions_rejected() {
        let dir = tempfile::tempdir().unwrap();
        assert!(evidence_ledger_path(dir.path(), "../x").is_err());
        assert!(append_evidence(dir.path(), "a/b", None, "ls", &[], Some(0), false, "").is_err());
        let path = evidence_ledger_path(dir.path(), "s").unwrap();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, r#"{"schema_version":2,"next_seq":1,"entries":[]}"#).unwrap();
        assert!(load_evidence_ledger(dir.path(), "s").unwrap_err().contains("schema_version 2"));
        assert!(append_evidence(dir.path(), "s", None, "ls", &[], Some(0), false, "").is_err());
    }

    #[test]
    fn long_tails_keep_the_end_on_a_char_boundary() {
        let dir = tempfile::tempdir().unwrap();
        let tail = format!("{}END", "é".repeat(MAX_TAIL_CHARS));
        let e = append_evidence(dir.path(), "s", None, "x", &[], Some(0), false, &tail).unwrap();
        assert!(e.tail_summary.starts_with('…') && e.tail_summary.ends_with("END"));
        assert_eq!(e.tail_summary.chars().count(), MAX_TAIL_CHARS + 1);
    }

    #[test]
    fn extracts_deduplicated_citations_only() {
        let text = "ran [ev-1] and ev-12, again [ev-1]; not prev-3, ev-4x, ev-, or kev-5. end ev-7";
        assert_eq!(extract_evidence_ids(text), vec!["ev-1", "ev-12", "ev-7"]);
        assert!(extract_evidence_ids("no citations").is_empty());
        assert_eq!(extract_evidence_ids("é[ev-2]é"), vec!["ev-2"]);
    }
}
