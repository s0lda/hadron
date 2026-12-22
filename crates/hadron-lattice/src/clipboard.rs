//! Shared Inter-Quark Artifact Clipboard (`.hadron/clipboard/clips.json`).
//!
//! Provides an out-of-band key-value clipboard buffer shared across all isolated
//! quark worktrees and the Chamber UI so quarks can exchange code snippets,
//! diffs, and structured payloads without polluting `field.jsonl`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Current on-disk schema version for `.hadron/clipboard/clips.json`.
pub const CLIPBOARD_SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClipboardEntry {
    pub key: String,
    pub content: String,
    pub author: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ClipboardFile {
    /// Missing (`0`) in legacy unversioned `clips.json` files; written as
    /// [`CLIPBOARD_SCHEMA_VERSION`] on save.
    #[serde(default)]
    schema_version: u32,
    #[serde(default)]
    clips: BTreeMap<String, ClipboardEntry>,
}

impl Default for ClipboardFile {
    fn default() -> Self {
        Self {
            schema_version: CLIPBOARD_SCHEMA_VERSION,
            clips: BTreeMap::new(),
        }
    }
}

/// Resolve the shared `<repo>/.hadron` directory from any path (whether `<repo>`,
/// `<repo>/.hadron`, `<repo>/.hadron/field.jsonl`, or an isolated worktree
/// `<repo>/.hadron/trees/<quark>`).
pub fn resolve_shared_hadron_dir(path: &Path) -> PathBuf {
    let mut cur = Some(path);
    while let Some(p) = cur {
        if p.file_name().and_then(|n| n.to_str()) == Some(".hadron") {
            return p.to_path_buf();
        }
        cur = p.parent();
    }
    if path.extension().and_then(|e| e.to_str()) == Some("jsonl") {
        if let Some(parent) = path.parent() {
            return parent.to_path_buf();
        }
    }
    path.join(".hadron")
}

/// Path to the shared clipboard JSON store (`<repo>/.hadron/clipboard/clips.json`).
pub fn clipboard_file_path(cwd_or_hadron: &Path) -> PathBuf {
    resolve_shared_hadron_dir(cwd_or_hadron)
        .join("clipboard")
        .join("clips.json")
}

fn load_store(path: &Path) -> std::io::Result<ClipboardFile> {
    let raw = match crate::json_store::read_bounded_utf8(
        path,
        crate::json_store::MAX_JSON_STORE_BYTES,
    ) {
        Ok(raw) => raw,
        Err(e) if e.is_not_found() => return Ok(ClipboardFile::default()),
        Err(e) => return Err(e.into_io_error()),
    };
    if raw.trim().is_empty() {
        return Ok(ClipboardFile::default());
    }
    let store: ClipboardFile = serde_json::from_str(&raw)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    // Allow legacy unversioned files (`schema_version == 0`) while rejecting forward versions.
    if store.schema_version != 0 {
        crate::json_store::check_schema_version(path, store.schema_version, CLIPBOARD_SCHEMA_VERSION)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    }
    Ok(store)
}

fn save_store(path: &Path, store: &mut ClipboardFile) -> std::io::Result<()> {
    store.schema_version = CLIPBOARD_SCHEMA_VERSION;
    crate::json_store::write_json_atomic(path, store).map_err(std::io::Error::other)
}

/// Store or overwrite a named clipboard artifact in the shared `.hadron/clipboard/clips.json`.
pub fn put_clip(
    cwd_or_hadron: &Path,
    key: &str,
    content: &str,
    author: &str,
) -> std::io::Result<ClipboardEntry> {
    let clean_key = key.trim();
    if clean_key.is_empty() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "clipboard key must not be empty",
        ));
    }
    let path = clipboard_file_path(cwd_or_hadron);
    let mut store = load_store(&path)?;
    let entry = ClipboardEntry {
        key: clean_key.to_string(),
        content: content.to_string(),
        author: if author.trim().is_empty() {
            "quark".to_string()
        } else {
            author.trim().to_string()
        },
        updated_at: chrono::Utc::now().to_rfc3339(),
    };
    store.clips.insert(clean_key.to_string(), entry.clone());
    save_store(&path, &mut store)?;
    Ok(entry)
}

/// Delete a single named entry from the shared `.hadron/clipboard/clips.json`.
/// Returns `Ok(true)` if the entry existed and was removed, `Ok(false)` if missing.
pub fn delete_clip(cwd_or_hadron: &Path, key: &str) -> std::io::Result<bool> {
    let clean_key = key.trim();
    if clean_key.is_empty() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "clipboard key must not be empty",
        ));
    }
    let path = clipboard_file_path(cwd_or_hadron);
    let mut store = load_store(&path)?;
    let removed = store.clips.remove(clean_key).is_some();
    if removed {
        save_store(&path, &mut store)?;
    }
    Ok(removed)
}

/// Retrieve a named clipboard entry from the shared `.hadron/clipboard/clips.json`.
pub fn get_clip(cwd_or_hadron: &Path, key: &str) -> std::io::Result<Option<ClipboardEntry>> {
    let path = clipboard_file_path(cwd_or_hadron);
    let store = load_store(&path)?;
    Ok(store.clips.get(key.trim()).cloned())
}

/// List all entries in the shared `.hadron/clipboard/clips.json` sorted by key.
pub fn list_clips(cwd_or_hadron: &Path) -> std::io::Result<Vec<ClipboardEntry>> {
    let path = clipboard_file_path(cwd_or_hadron);
    let store = load_store(&path)?;
    Ok(store.clips.into_values().collect())
}

/// Clear all entries in the shared `.hadron/clipboard/clips.json`, returning the number removed.
pub fn clear_clips(cwd_or_hadron: &Path) -> std::io::Result<usize> {
    let path = clipboard_file_path(cwd_or_hadron);
    let mut store = load_store(&path)?;
    let count = store.clips.len();
    store.clips.clear();
    save_store(&path, &mut store)?;
    Ok(count)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::tempdir;

    #[test]
    fn shared_clipboard_resolves_across_isolated_worktrees() {
        let repo = tempdir().unwrap();
        let wt_a = repo.path().join(".hadron").join("trees").join("cli-agy");
        let wt_b = repo.path().join(".hadron").join("trees").join("acp-agy");
        fs::create_dir_all(&wt_a).unwrap();
        fs::create_dir_all(&wt_b).unwrap();

        let put = put_clip(&wt_a, "api-schema", "struct User { id: u64 }", "cli-agy").unwrap();
        assert_eq!(put.key, "api-schema");

        // Reading from sibling worktree wt_b sees the clip immediately.
        let got = get_clip(&wt_b, "api-schema").unwrap().expect("clip present");
        assert_eq!(got.content, "struct User { id: u64 }");
        assert_eq!(got.author, "cli-agy");

        let all = list_clips(repo.path()).unwrap();
        assert_eq!(all.len(), 1);

        let cleared = clear_clips(&wt_b).unwrap();
        assert_eq!(cleared, 1);
        assert!(list_clips(&wt_a).unwrap().is_empty());
    }

    #[test]
    fn clipboard_migrates_legacy_unversioned_and_rejects_forward_schema() {
        let repo = tempdir().unwrap();
        let path = clipboard_file_path(repo.path());
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(
            &path,
            r#"{"clips":{"legacy":{"key":"legacy","content":"hi","author":"a","updated_at":"2026-01-01T00:00:00Z"}}}"#,
        )
        .unwrap();

        let loaded = get_clip(repo.path(), "legacy").unwrap().expect("legacy clip");
        assert_eq!(loaded.content, "hi");

        // Writing upgrades the persisted file to CLIPBOARD_SCHEMA_VERSION.
        put_clip(repo.path(), "next", "v1", "b").unwrap();
        let saved: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(
            saved.get("schema_version").and_then(|v| v.as_u64()),
            Some(CLIPBOARD_SCHEMA_VERSION as u64)
        );

        // Forward schema_version > 1 must be rejected.
        fs::write(&path, r#"{"schema_version":99,"clips":{}}"#).unwrap();
        let err = list_clips(repo.path()).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);
        assert!(err.to_string().contains("schema_version 99"));
    }

    #[test]
    fn delete_clip_removes_single_entry_and_validates_key() {
        let repo = tempdir().unwrap();
        assert!(delete_clip(repo.path(), "   ").is_err());
        assert_eq!(delete_clip(repo.path(), "missing").unwrap(), false);

        put_clip(repo.path(), "a", "1", "q").unwrap();
        put_clip(repo.path(), "b", "2", "q").unwrap();
        assert_eq!(delete_clip(repo.path(), "a").unwrap(), true);
        assert_eq!(delete_clip(repo.path(), "a").unwrap(), false);
        assert!(get_clip(repo.path(), "a").unwrap().is_none());
        assert_eq!(get_clip(repo.path(), "b").unwrap().unwrap().content, "2");
    }
}
