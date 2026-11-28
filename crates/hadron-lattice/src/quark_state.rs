//! Per-quark state that must survive between turns and context rotations:
//!
//! - [`TurnOutcomeRecord`] — what happened to the quark's last turn (landed, gate
//!   failed, …), so its next prompt can tell it. `<hadron_dir>/state/outcomes/<quark>.json`.
//! - [`RotationHandoff`] — a compact note written just before a context rotation and
//!   consumed exactly once by the next fresh turn. `<hadron_dir>/state/handoff/<quark>.json`.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const QUARK_STATE_SCHEMA_VERSION: u32 = 1;

/// Longest task excerpt / scratchpad / error text a handoff section repeats.
const MAX_HANDOFF_TEXT_CHARS: usize = 600;
/// Most modified files a handoff section lists before summarizing the rest.
const MAX_HANDOFF_FILES: usize = 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TurnVerdict {
    Landed,
    GateFailed,
    Conflicted,
    Reverted,
    Blocked,
    NoChanges,
}

impl TurnVerdict {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Landed => "landed",
            Self::GateFailed => "gate failed",
            Self::Conflicted => "conflicted",
            Self::Reverted => "reverted",
            Self::Blocked => "blocked",
            Self::NoChanges => "no changes",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TurnOutcomeRecord {
    pub schema_version: u32,
    pub quark: String,
    pub commit_sha: Option<String>,
    pub branch: Option<String>,
    pub verdict: TurnVerdict,
    pub summary: String,
    pub recorded_at_epoch_secs: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RotationHandoff {
    pub schema_version: u32,
    pub quark: String,
    pub branch: Option<String>,
    pub modified_files: Vec<String>,
    pub last_task_excerpt: String,
    pub last_error_or_gate: Option<String>,
    pub scratchpad: Option<String>,
    pub created_at_epoch_secs: u64,
}

/// `key` unchanged when it is a safe single file stem (`[A-Za-z0-9_-]+`), else an
/// error. Rejecting — not rewriting — means two distinct ids can never collide on
/// one file, and `../x` or `a/b` can never leave the state directory.
pub fn sanitize_state_key(key: &str) -> Result<&str, String> {
    let ok = !key.is_empty() && key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
    if ok {
        Ok(key)
    } else {
        Err(format!("unsafe state key {key:?}: expected [A-Za-z0-9_-]+"))
    }
}

fn state_file(hadron_dir: &Path, kind: &str, quark: &str) -> Result<PathBuf, String> {
    Ok(hadron_dir.join("state").join(kind).join(format!("{}.json", sanitize_state_key(quark)?)))
}

pub fn turn_outcome_path(hadron_dir: &Path, quark: &str) -> Result<PathBuf, String> {
    state_file(hadron_dir, "outcomes", quark)
}

pub fn rotation_handoff_path(hadron_dir: &Path, quark: &str) -> Result<PathBuf, String> {
    state_file(hadron_dir, "handoff", quark)
}

/// Persist `record` as the quark's latest outcome (stamped with the current schema version).
pub fn save_turn_outcome(hadron_dir: &Path, record: &TurnOutcomeRecord) -> Result<(), String> {
    let path = turn_outcome_path(hadron_dir, &record.quark)?;
    let record = TurnOutcomeRecord { schema_version: QUARK_STATE_SCHEMA_VERSION, ..record.clone() };
    crate::json_store::write_json_atomic(&path, &record)
}

/// The quark's latest outcome; `Ok(None)` when none was ever recorded.
pub fn load_turn_outcome(hadron_dir: &Path, quark: &str) -> Result<Option<TurnOutcomeRecord>, String> {
    let path = turn_outcome_path(hadron_dir, quark)?;
    let Some(record) = crate::json_store::read_json_if_exists::<TurnOutcomeRecord>(&path)? else { return Ok(None) };
    crate::json_store::check_schema_version(&path, record.schema_version, QUARK_STATE_SCHEMA_VERSION)?;
    Ok(Some(record))
}

/// One line, e.g. `Last turn outcome: landed (commit cf174d1b on quark/x/01…) — added gate cache`.
pub fn format_outcome_prompt_line(record: &TurnOutcomeRecord) -> String {
    let mut line = format!("Last turn outcome: {}", record.verdict.as_str());
    let sha = record.commit_sha.as_deref().map(|s| s.chars().take(8).collect::<String>());
    match (sha, record.branch.as_deref()) {
        (Some(sha), Some(branch)) => line.push_str(&format!(" (commit {sha} on {branch})")),
        (Some(sha), None) => line.push_str(&format!(" (commit {sha})")),
        (None, Some(branch)) => line.push_str(&format!(" (branch {branch})")),
        (None, None) => {}
    }
    let summary = one_line(&record.summary);
    if !summary.is_empty() {
        line.push_str(" — ");
        line.push_str(&truncate_chars(&summary, MAX_HANDOFF_TEXT_CHARS));
    }
    line
}

/// Write the handoff the next fresh turn will consume (stamped with the current schema version).
pub fn save_rotation_handoff(hadron_dir: &Path, handoff: &RotationHandoff) -> Result<(), String> {
    let path = rotation_handoff_path(hadron_dir, &handoff.quark)?;
    let handoff = RotationHandoff { schema_version: QUARK_STATE_SCHEMA_VERSION, ..handoff.clone() };
    crate::json_store::write_json_atomic(&path, &handoff)
}

/// Read and delete the quark's handoff, so it is injected into exactly one prompt.
/// A forward-version file is an error and is left on disk untouched.
pub fn take_rotation_handoff(hadron_dir: &Path, quark: &str) -> Result<Option<RotationHandoff>, String> {
    let path = rotation_handoff_path(hadron_dir, quark)?;
    let Some(handoff) = crate::json_store::read_json_if_exists::<RotationHandoff>(&path)? else { return Ok(None) };
    crate::json_store::check_schema_version(&path, handoff.schema_version, QUARK_STATE_SCHEMA_VERSION)?;
    remove_if_exists(&path)?;
    Ok(Some(handoff))
}

/// Drop any pending handoff (`/clear`, `/reboot` start genuinely cold).
pub fn clear_rotation_handoff(hadron_dir: &Path, quark: &str) -> Result<(), String> {
    remove_if_exists(&rotation_handoff_path(hadron_dir, quark)?)
}

/// A bounded `# Rotation Handoff` markdown section for the next prompt.
pub fn format_handoff_prompt_section(handoff: &RotationHandoff) -> String {
    let mut out = String::from("# Rotation Handoff\nYour context was rotated; this is what you were doing.\n");
    if let Some(branch) = &handoff.branch {
        out.push_str(&format!("- **Branch**: `{branch}`\n"));
    }
    if !handoff.modified_files.is_empty() {
        let shown: Vec<String> =
            handoff.modified_files.iter().take(MAX_HANDOFF_FILES).map(|f| format!("`{f}`")).collect();
        let more = handoff.modified_files.len().saturating_sub(MAX_HANDOFF_FILES);
        let tail = if more > 0 { format!(" (+{more} more)") } else { String::new() };
        out.push_str(&format!("- **Modified files**: {}{tail}\n", shown.join(", ")));
    }
    let task = one_line(&handoff.last_task_excerpt);
    if !task.is_empty() {
        out.push_str(&format!("- **Last task**: {}\n", truncate_chars(&task, MAX_HANDOFF_TEXT_CHARS)));
    }
    for (label, text) in [("Last error / gate", &handoff.last_error_or_gate), ("Scratchpad", &handoff.scratchpad)] {
        if let Some(text) = text.as_deref().map(one_line).filter(|t| !t.is_empty()) {
            out.push_str(&format!("- **{label}**: {}\n", truncate_chars(&text, MAX_HANDOFF_TEXT_CHARS)));
        }
    }
    out
}

fn remove_if_exists(path: &Path) -> Result<(), String> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!("remove {}: {e}", path.display())),
    }
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// At most `max` chars, cut on a char boundary, with `…` when cut.
fn truncate_chars(text: &str, max: usize) -> String {
    match text.char_indices().nth(max) {
        Some((cut, _)) => format!("{}…", &text[..cut]),
        None => text.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn outcome(verdict: TurnVerdict) -> TurnOutcomeRecord {
        TurnOutcomeRecord {
            schema_version: 0,
            quark: "cli-agy-2".to_string(),
            commit_sha: Some("cf174d1b99887766".to_string()),
            branch: Some("quark/cli-agy-2/01X".to_string()),
            verdict,
            summary: "added\n gate cache".to_string(),
            recorded_at_epoch_secs: 7,
        }
    }

    fn handoff() -> RotationHandoff {
        RotationHandoff {
            schema_version: 0,
            quark: "cli-agy-2".to_string(),
            branch: Some("quark/cli-agy-2/01X".to_string()),
            modified_files: vec!["a.rs".to_string(), "b.rs".to_string()],
            last_task_excerpt: "Execute Task 1".to_string(),
            last_error_or_gate: Some("gate red: 1 failed".to_string()),
            scratchpad: None,
            created_at_epoch_secs: 9,
        }
    }

    #[test]
    fn outcomes_round_trip_and_format() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(load_turn_outcome(dir.path(), "cli-agy-2").unwrap(), None);
        save_turn_outcome(dir.path(), &outcome(TurnVerdict::GateFailed)).unwrap();
        let back = load_turn_outcome(dir.path(), "cli-agy-2").unwrap().unwrap();
        assert_eq!(back.schema_version, QUARK_STATE_SCHEMA_VERSION, "stamped on save");
        assert_eq!(back.verdict, TurnVerdict::GateFailed);
        assert_eq!(
            format_outcome_prompt_line(&back),
            "Last turn outcome: gate failed (commit cf174d1b on quark/cli-agy-2/01X) — added gate cache"
        );
        let bare = TurnOutcomeRecord { commit_sha: None, branch: None, summary: String::new(), ..back };
        assert_eq!(format_outcome_prompt_line(&bare), "Last turn outcome: gate failed");
    }

    #[test]
    fn handoff_is_consumed_exactly_once() {
        let dir = tempfile::tempdir().unwrap();
        save_rotation_handoff(dir.path(), &handoff()).unwrap();
        let taken = take_rotation_handoff(dir.path(), "cli-agy-2").unwrap().unwrap();
        assert_eq!(taken.modified_files, handoff().modified_files);
        assert_eq!(take_rotation_handoff(dir.path(), "cli-agy-2").unwrap(), None, "one-shot");
    }

    #[test]
    fn clear_drops_a_pending_handoff_and_tolerates_none() {
        let dir = tempfile::tempdir().unwrap();
        clear_rotation_handoff(dir.path(), "cli-agy-2").unwrap();
        save_rotation_handoff(dir.path(), &handoff()).unwrap();
        clear_rotation_handoff(dir.path(), "cli-agy-2").unwrap();
        assert_eq!(take_rotation_handoff(dir.path(), "cli-agy-2").unwrap(), None);
    }

    #[test]
    fn unsafe_keys_are_rejected_not_rewritten() {
        let dir = tempfile::tempdir().unwrap();
        for bad in ["", "..", "../x", "a/b", "a\\b", "a.b", "a b"] {
            assert!(sanitize_state_key(bad).is_err(), "{bad:?}");
            assert!(load_turn_outcome(dir.path(), bad).is_err(), "{bad:?}");
        }
        assert_eq!(sanitize_state_key("cli-agy_2").unwrap(), "cli-agy_2");
        let mut evil = handoff();
        evil.quark = "../escape".to_string();
        assert!(save_rotation_handoff(dir.path(), &evil).is_err());
        assert!(!dir.path().join("escape.json").exists());
    }

    #[test]
    fn forward_versions_are_rejected_and_left_on_disk() {
        let dir = tempfile::tempdir().unwrap();
        let path = rotation_handoff_path(dir.path(), "q").unwrap();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut future = serde_json::to_value(handoff()).unwrap();
        future["schema_version"] = 2.into();
        std::fs::write(&path, future.to_string()).unwrap();
        assert!(take_rotation_handoff(dir.path(), "q").unwrap_err().contains("schema_version 2"));
        assert!(path.exists(), "a newer file is never consumed");

        let opath = turn_outcome_path(dir.path(), "q").unwrap();
        std::fs::create_dir_all(opath.parent().unwrap()).unwrap();
        let mut future = serde_json::to_value(outcome(TurnVerdict::Landed)).unwrap();
        future["schema_version"] = 3.into();
        std::fs::write(&opath, future.to_string()).unwrap();
        assert!(load_turn_outcome(dir.path(), "q").is_err());
    }

    #[test]
    fn handoff_section_is_bounded() {
        let mut h = handoff();
        h.modified_files = (0..25).map(|i| format!("f{i}.rs")).collect();
        h.last_task_excerpt = "é".repeat(MAX_HANDOFF_TEXT_CHARS + 50);
        let s = format_handoff_prompt_section(&h);
        assert!(s.starts_with("# Rotation Handoff\n"));
        assert!(s.contains("(+5 more)"));
        assert!(!s.contains("`f20.rs`"));
        assert!(s.contains(&format!("{}…", "é".repeat(MAX_HANDOFF_TEXT_CHARS))));
        assert!(s.contains("- **Last error / gate**: gate red: 1 failed\n"));
        assert!(!s.contains("Scratchpad"));
    }
}
