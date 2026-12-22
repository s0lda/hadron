//! Small atomic JSON store and bounded file-reading helpers shared across workspace crates.

use serde::{de::DeserializeOwned, Serialize};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// Maximum JSON store file size accepted by [`read_json_if_exists`].
pub const MAX_JSON_STORE_BYTES: usize = 32 * 1024 * 1024;

/// Typed error returned by [`read_bounded_bytes`] and [`read_bounded_utf8`].
#[derive(Debug)]
pub enum BoundedReadError {
    /// File exceeded the configured `max_bytes` ceiling.
    TooLarge { path: PathBuf, max_bytes: usize },
    /// File contents were not valid UTF-8.
    InvalidUtf8 { path: PathBuf, source: std::string::FromUtf8Error },
    /// Underlying filesystem I/O error (e.g. `NotFound`, `PermissionDenied`).
    Io { path: PathBuf, source: std::io::Error },
}

impl BoundedReadError {
    /// Returns `true` when the underlying I/O error is `ErrorKind::NotFound`.
    pub fn is_not_found(&self) -> bool {
        matches!(self, Self::Io { source, .. } if source.kind() == std::io::ErrorKind::NotFound)
    }

    /// Returns `true` when the file exceeded the configured byte ceiling.
    pub fn is_too_large(&self) -> bool {
        matches!(self, Self::TooLarge { .. })
    }

    /// Convert into `std::io::Error`, mapping size/UTF-8 rejections to `InvalidData`.
    pub fn into_io_error(self) -> std::io::Error {
        match self {
            Self::Io { source, .. } => source,
            other => std::io::Error::new(std::io::ErrorKind::InvalidData, other.to_string()),
        }
    }
}

impl std::fmt::Display for BoundedReadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::TooLarge { path, max_bytes } => {
                write!(f, "{} exceeds {max_bytes} byte limit", path.display())
            }
            Self::InvalidUtf8 { path, source } => {
                write!(f, "{} is not valid UTF-8: {source}", path.display())
            }
            Self::Io { path, source } => write!(f, "read {}: {source}", path.display()),
        }
    }
}

impl std::error::Error for BoundedReadError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::TooLarge { .. } => None,
            Self::InvalidUtf8 { source, .. } => Some(source),
            Self::Io { source, .. } => Some(source),
        }
    }
}

/// Read at most `max_bytes` from `path` via `File::open` + `.take(max_bytes + 1)`,
/// closing post-stat TOCTOU growth windows without unbounded allocations.
pub fn read_bounded_bytes(path: &Path, max_bytes: usize) -> Result<Vec<u8>, BoundedReadError> {
    let file = std::fs::File::open(path).map_err(|source| BoundedReadError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    let mut bytes = Vec::new();
    file.take((max_bytes as u64).saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|source| BoundedReadError::Io {
            path: path.to_path_buf(),
            source,
        })?;
    if bytes.len() > max_bytes {
        return Err(BoundedReadError::TooLarge {
            path: path.to_path_buf(),
            max_bytes,
        });
    }
    Ok(bytes)
}

/// Read a UTF-8 text file bounded to `max_bytes` via [`read_bounded_bytes`].
pub fn read_bounded_utf8(path: &Path, max_bytes: usize) -> Result<String, BoundedReadError> {
    let bytes = read_bounded_bytes(path, max_bytes)?;
    String::from_utf8(bytes).map_err(|source| BoundedReadError::InvalidUtf8 {
        path: path.to_path_buf(),
        source,
    })
}

/// `Ok(None)` when `path` does not exist; an error when it exists but is unreadable,
/// oversized, or malformed.
pub(crate) fn read_json_if_exists<T: DeserializeOwned>(path: &Path) -> Result<Option<T>, String> {
    let body = match read_bounded_utf8(path, MAX_JSON_STORE_BYTES) {
        Ok(body) => body,
        Err(e) if e.is_not_found() => return Ok(None),
        Err(e) => return Err(e.to_string()),
    };
    serde_json::from_str(&body).map(Some).map_err(|e| format!("parse {}: {e}", path.display()))
}

/// Reject a file written by a newer schema, so it is never misparsed or overwritten.
pub fn check_schema_version(path: &Path, found: u32, supported: u32) -> Result<(), String> {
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

    #[test]
    fn read_bounded_bytes_and_utf8_enforce_exact_and_overflow_limits() {
        let root = temp_dir("bounded-read");
        let exact = root.join("exact.txt");
        std::fs::write(&exact, b"12345").unwrap();
        assert_eq!(read_bounded_bytes(&exact, 5).unwrap(), b"12345");
        assert_eq!(read_bounded_utf8(&exact, 5).unwrap(), "12345");

        let over = read_bounded_bytes(&exact, 4).expect_err("5 bytes must fail cap of 4");
        assert!(over.is_too_large());
        assert!(!over.is_not_found());
        assert_eq!(over.into_io_error().kind(), std::io::ErrorKind::InvalidData);

        let over_utf8 = read_bounded_utf8(&exact, 4).expect_err("5 bytes must fail utf8 cap of 4");
        assert!(over_utf8.is_too_large());

        let bad_utf8 = root.join("bad.bin");
        std::fs::write(&bad_utf8, [0xff, 0xfe]).unwrap();
        assert_eq!(read_bounded_bytes(&bad_utf8, 8).unwrap(), vec![0xff, 0xfe]);
        let err = read_bounded_utf8(&bad_utf8, 8).expect_err("invalid utf-8 must fail");
        assert!(matches!(err, BoundedReadError::InvalidUtf8 { .. }));
        assert_eq!(err.into_io_error().kind(), std::io::ErrorKind::InvalidData);

        let missing = root.join("does-not-exist.json");
        let err = read_bounded_utf8(&missing, 64).expect_err("missing file must fail");
        assert!(err.is_not_found());
        assert_eq!(err.into_io_error().kind(), std::io::ErrorKind::NotFound);

        let _ = std::fs::remove_dir_all(&root);
    }
}
