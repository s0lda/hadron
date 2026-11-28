//! Small atomic JSON stores shared by `gate_baseline`, `quark_state` and `evidence`.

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

/// Write `value` as JSON via a uniquely named temp file + rename, creating parent
/// directories. Readers never observe a half-written file, and concurrent writers
/// never share a temp path.
pub(crate) fn write_json_atomic<T: Serialize>(path: &Path, value: &T) -> Result<(), String> {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("create {}: {e}", parent.display()))?;
    }
    let body = serde_json::to_string_pretty(value).map_err(|e| format!("serialize {}: {e}", path.display()))?;
    let mut tmp_name = path.file_name().unwrap_or_default().to_os_string();
    tmp_name.push(format!(".{}.{}.tmp", std::process::id(), SEQ.fetch_add(1, Ordering::Relaxed)));
    let tmp: PathBuf = path.with_file_name(tmp_name);
    std::fs::write(&tmp, body).map_err(|e| format!("write {}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, path).map_err(|e| {
        let mut msg = format!("rename {} -> {}: {e}", tmp.display(), path.display());
        if let Err(cleanup) = std::fs::remove_file(&tmp) {
            msg.push_str(&format!("; temp file left behind: {cleanup}"));
        }
        msg
    })
}
