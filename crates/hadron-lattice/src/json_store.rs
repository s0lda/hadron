//! Small atomic JSON store helpers shared across workspace crates.

use serde::{de::DeserializeOwned, Serialize};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// `Ok(None)` when `path` does not exist; an error when it exists but is unreadable or malformed.
pub(crate) fn read_json_if_exists<T: DeserializeOwned>(path: &Path) -> Result<Option<T>, String> {
    let body = match std::fs::read_to_string(path) {
        Ok(body) => body,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("read {}: {e}", path.display())),
    };
    serde_json::from_str(&body).map(Some).map_err(|e| format!("parse {}: {e}", path.display()))
}

/// Reject a file written by a newer schema, so it is never misparsed or overwritten.
pub(crate) fn check_schema_version(path: &Path, found: u32, supported: u32) -> Result<(), String> {
    if found > supported {
        return Err(format!(
            "{} has schema_version {found}; this build supports up to {supported}",
            path.display()
        ));
    }
    Ok(())
}

fn cleanup_tmp_with_err(tmp: &Path, mut msg: String) -> String {
    match std::fs::remove_file(tmp) {
        Ok(()) => {}
        Err(cleanup) if cleanup.kind() == std::io::ErrorKind::NotFound => {}
        Err(cleanup) => {
            msg.push_str(&format!("; temp file left behind: {cleanup}"));
        }
    }
    msg
}

/// Write raw `bytes` via a uniquely named temp file + rename, creating parent
/// directories. Readers never observe a half-written file, concurrent writers
/// never share a temp path, and write/rename failures remove any stray temp file
/// while preserving cleanup errors.
pub fn write_bytes_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    if path.as_os_str().is_empty() {
        return Err("write_bytes_atomic: empty target path".to_string());
    }
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent).map_err(|e| format!("create {}: {e}", parent.display()))?;
    }
    let mut tmp_name = path.file_name().unwrap_or_default().to_os_string();
    tmp_name.push(format!(".{}.{}.tmp", std::process::id(), SEQ.fetch_add(1, Ordering::Relaxed)));
    let tmp: PathBuf = path.with_file_name(tmp_name);
    std::fs::write(&tmp, bytes)
        .map_err(|e| cleanup_tmp_with_err(&tmp, format!("write {}: {e}", tmp.display())))?;
    std::fs::rename(&tmp, path)
        .map_err(|e| cleanup_tmp_with_err(&tmp, format!("rename {} -> {}: {e}", tmp.display(), path.display())))
}

/// Write UTF-8 `content` atomically via [`write_bytes_atomic`].
pub fn write_text_atomic(path: &Path, content: &str) -> Result<(), String> {
    write_bytes_atomic(path, content.as_bytes())
}

/// Write `value` as JSON via [`write_bytes_atomic`].
pub fn write_json_atomic<T: Serialize>(path: &Path, value: &T) -> Result<(), String> {
    let body = serde_json::to_string_pretty(value).map_err(|e| format!("serialize {}: {e}", path.display()))?;
    write_bytes_atomic(path, body.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("hadron-json-store-{label}-{}", ulid::Ulid::new()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn write_bytes_atomic_creates_parents_and_overwrites_without_stray_tmp() {
        let root = temp_dir("bytes");
        let target = root.join("nested").join("dir").join("blob.bin");
        write_bytes_atomic(&target, b"first").unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"first");

        write_bytes_atomic(&target, b"second").unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"second");

        let has_tmp = std::fs::read_dir(target.parent().unwrap())
            .unwrap()
            .flatten()
            .any(|e| e.path().extension().and_then(|s| s.to_str()) == Some("tmp"));
        assert!(!has_tmp, "no .tmp files should remain after write_bytes_atomic");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn write_text_atomic_round_trips() {
        let root = temp_dir("text");
        let target = root.join("note.md");
        write_text_atomic(&target, "hello atomic text\n").unwrap();
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "hello atomic text\n");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn write_bytes_atomic_cleans_tmp_and_propagates_error_when_rename_fails() {
        let root = temp_dir("rename-fail");
        let target_dir = root.join("existing-dir");
        std::fs::create_dir_all(&target_dir).unwrap();

        let err = write_bytes_atomic(&target_dir, b"payload")
            .expect_err("renaming a file over an existing directory must fail");
        assert!(err.contains("rename "), "expected rename error context, got: {err}");

        let remaining_tmp = std::fs::read_dir(&root)
            .unwrap()
            .flatten()
            .any(|e| e.path().extension().and_then(|s| s.to_str()) == Some("tmp"));
        assert!(!remaining_tmp, "failed rename must clean up temporary file");
        let _ = std::fs::remove_dir_all(&root);
    }
}
