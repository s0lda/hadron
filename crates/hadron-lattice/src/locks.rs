//! File-level intent locks and collision detection.
//!
//! Tracks planned file write targets across active worker quarks to prevent
//! concurrent write overlap while keeping orthogonal tasks parallel.

use std::collections::HashMap;
use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};
use crate::QuarkId;
use serde::{Deserialize, Serialize};
use ulid::Ulid;

const DEFAULT_LOCK_TIMEOUT: Duration = Duration::from_secs(5);
const DEFAULT_STALE_LOCK_AGE: Duration = Duration::from_secs(30);

fn sidecar_lock_path(target: &Path) -> PathBuf {
    let mut name = target
        .file_name()
        .map(std::ffi::OsStr::to_os_string)
        .unwrap_or_else(|| std::ffi::OsString::from("intent_locks.json"));
    name.push(".lock");
    target.with_file_name(name)
}

/// Cross-process WSL-9P-safe atomic lockfile guard (`OpenOptions::create_new`,
/// never `File::lock`/`LockFileEx`), with stale lock eviction and RAII cleanup.
struct FileLockGuard {
    path: PathBuf,
}

/// On Windows NTFS, `create_new` against a lockfile that another thread/process just
/// unlinked can transiently return `PermissionDenied` (`ERROR_ACCESS_DENIED` /
/// `STATUS_DELETE_PENDING`) while the delete disposition drains. Retry it under the
/// acquisition deadline alongside `AlreadyExists`.
fn is_retryable_lock_create_error(kind: std::io::ErrorKind) -> bool {
    kind == std::io::ErrorKind::AlreadyExists
        || (cfg!(windows) && kind == std::io::ErrorKind::PermissionDenied)
}

impl FileLockGuard {
    fn acquire(target: &Path, timeout: Duration, stale_after: Duration) -> Result<Self, String> {
        let lock_path = sidecar_lock_path(target);
        if let Some(parent) = lock_path.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("create lock dir {}: {e}", parent.display()))?;
        }

        let start = Instant::now();
        let mut backoff = Duration::from_millis(5);
        loop {
            match OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&lock_path)
            {
                Ok(mut file) => {
                    let payload = format!("pid={}\n", std::process::id());
                    if let Err(err) = file.write_all(payload.as_bytes()) {
                        crate::term::warn(
                            crate::term::Source::Gluon,
                            &format!("failed to write pid to lockfile {}: {err}", lock_path.display()),
                        );
                    }
                    // Drop the file handle immediately so stale cleanup can rename/unlink on Windows.
                    drop(file);
                    return Ok(Self { path: lock_path });
                }
                Err(e) if is_retryable_lock_create_error(e.kind()) => {
                    if e.kind() == std::io::ErrorKind::AlreadyExists
                        && Self::try_evict_stale(&lock_path, stale_after)
                    {
                        continue;
                    }
                    if start.elapsed() >= timeout {
                        return Err(format!(
                            "timed out waiting for intent lockfile {} ({e})",
                            lock_path.display()
                        ));
                    }
                    std::thread::sleep(backoff);
                    backoff = (backoff * 2).min(Duration::from_millis(25));
                }
                Err(e) => {
                    return Err(format!("create lockfile {}: {e}", lock_path.display()));
                }
            }
        }
    }

    fn try_evict_stale(lock_path: &Path, stale_after: Duration) -> bool {
        let modified = match std::fs::metadata(lock_path).and_then(|m| m.modified()) {
            Ok(t) => t,
            Err(_) => return false,
        };
        let age = SystemTime::now().duration_since(modified).unwrap_or_default();
        if age < stale_after {
            return false;
        }
        let mut stale_name = lock_path
            .file_name()
            .map(std::ffi::OsStr::to_os_string)
            .unwrap_or_default();
        stale_name.push(format!(".stale.{}", Ulid::new()));
        let stale_path = lock_path.with_file_name(stale_name);
        if std::fs::rename(lock_path, &stale_path).is_ok() {
            Self::remove_lock_file(&stale_path);
            return true;
        }
        false
    }

    fn remove_lock_file(path: &Path) {
        if let Err(err) = std::fs::remove_file(path) {
            if err.kind() != std::io::ErrorKind::NotFound {
                crate::term::warn(
                    crate::term::Source::Gluon,
                    &format!("failed to remove intent lockfile {}: {err}", path.display()),
                );
            }
        }
    }
}

impl Drop for FileLockGuard {
    fn drop(&mut self) {
        Self::remove_lock_file(&self.path);
    }
}

/// An acquired lock lease representing exclusive write intent over a set of paths.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LockLease {
    pub id: Ulid,
    pub quark: QuarkId,
    pub paths: Vec<PathBuf>,
    pub acquired_at: chrono::DateTime<chrono::Utc>,
    pub expires_at: chrono::DateTime<chrono::Utc>,
}

/// Advisory intent lock table preventing concurrent overlapping writes across worker quarks.
#[derive(Debug, Clone, Default)]
pub struct IntentLockTable {
    pub locks: HashMap<PathBuf, (QuarkId, Ulid, Instant, Duration)>,
}

impl IntentLockTable {
    pub fn new() -> Self {
        Self {
            locks: HashMap::new(),
        }
    }

    /// Prune expired locks based on elapsed TTL.
    pub fn prune_expired(&mut self) {
        self.locks.retain(|_, (_, _, acquired, ttl)| acquired.elapsed() < *ttl);
    }

    /// Attempt to acquire exclusive locks for `paths`. If any path is locked by another quark,
    /// returns `Err(conflicts)`.
    pub fn try_acquire(
        &mut self,
        quark: QuarkId,
        paths: &[PathBuf],
        ttl: Duration,
    ) -> Result<LockLease, Vec<PathBuf>> {
        self.prune_expired();

        let mut conflicts = Vec::new();
        for p in paths {
            if self.is_locked_by_other(p, &quark) {
                conflicts.push(p.clone());
            }
        }

        if !conflicts.is_empty() {
            return Err(conflicts);
        }

        let lease_id = Ulid::new();
        let now_utc = chrono::Utc::now();
        let ttl_chrono = chrono::Duration::from_std(ttl).unwrap_or_else(|_| chrono::Duration::seconds(60));
        let expires_at = now_utc + ttl_chrono;

        for p in paths {
            self.locks.insert(p.clone(), (quark.clone(), lease_id, Instant::now(), ttl));
        }

        Ok(LockLease {
            id: lease_id,
            quark,
            paths: paths.to_vec(),
            acquired_at: now_utc,
            expires_at,
        })
    }

    /// Release locks held by a lease.
    pub fn release(&mut self, lease: &LockLease) {
        for p in &lease.paths {
            if let Some((holder, id, _, _)) = self.locks.get(p) {
                if holder == &lease.quark && id == &lease.id {
                    self.locks.remove(p);
                }
            }
        }
    }

    /// Check if a path is currently locked by a different quark.
    pub fn is_locked_by_other(&self, path: &Path, quark: &QuarkId) -> bool {
        if let Some((holder, _, acquired, ttl)) = self.locks.get(path) {
            if acquired.elapsed() < *ttl && holder != quark {
                return true;
            }
        }
        false
    }

    /// Release locks held under a specific lease id and quark.
    pub fn release_by_id(&mut self, quark: &QuarkId, lease_id: Ulid) -> bool {
        let mut found = false;
        self.locks.retain(|_, (holder, id, _, _)| {
            if holder == quark && id == &lease_id {
                found = true;
                false
            } else {
                true
            }
        });
        found
    }

    /// Return all currently active, non-expired leases grouped by lease id.
    pub fn active_leases(&self) -> Vec<LockLease> {
        let mut by_lease: HashMap<Ulid, (QuarkId, Vec<PathBuf>, chrono::DateTime<chrono::Utc>, chrono::DateTime<chrono::Utc>)> = HashMap::new();
        let now_utc = chrono::Utc::now();
        for (path, (quark, lease_id, acquired, ttl)) in &self.locks {
            if acquired.elapsed() < *ttl {
                let remaining = ttl.saturating_sub(acquired.elapsed());
                let expires_at = now_utc + chrono::Duration::from_std(remaining).unwrap_or_default();
                let entry = by_lease.entry(*lease_id).or_insert_with(|| {
                    (quark.clone(), Vec::new(), now_utc, expires_at)
                });
                entry.1.push(path.clone());
            }
        }

        by_lease
            .into_iter()
            .map(|(id, (quark, paths, acquired_at, expires_at))| LockLease {
                id,
                quark,
                paths,
                acquired_at,
                expires_at,
            })
            .collect()
    }

    /// Restore an existing lease (preserving original lease ID and acquired time).
    pub fn restore_lease(&mut self, lease: LockLease, ttl: Duration) {
        let now = Instant::now();
        for p in lease.paths {
            self.locks.insert(p, (lease.quark.clone(), lease.id, now, ttl));
        }
    }

    /// Load persisted leases from disk, returning `Ok(empty)` if the file does not exist
    /// and `Err` if the file exists but is unreadable or corrupt JSON (so callers never
    /// silently wipe active leases on a subsequent save).
    pub fn try_load_from_file(path: &Path) -> Result<Self, String> {
        let mut table = Self::new();
        let Some(leases) = crate::json_store::read_json_if_exists::<Vec<LockLease>>(path)? else {
            return Ok(table);
        };
        let now = chrono::Utc::now();
        for lease in leases {
            if lease.expires_at > now {
                if let Ok(remaining) = (lease.expires_at - now).to_std() {
                    table.restore_lease(lease, remaining);
                }
            }
        }
        Ok(table)
    }

    /// Best-effort read-only load of persisted leases from disk.
    /// Logs a warning and returns an empty table if the file is unreadable or corrupt,
    /// without modifying the file on disk. Read-modify-write callers must use
    /// [`Self::update_file`] or [`Self::try_load_from_file`].
    pub fn load_from_file(path: &Path) -> Self {
        match Self::try_load_from_file(path) {
            Ok(table) => table,
            Err(err) => {
                crate::term::warn(
                    crate::term::Source::Gluon,
                    &format!("ignoring unreadable or corrupt intent lock table: {err}"),
                );
                Self::new()
            }
        }
    }

    /// Persist active leases to disk atomically via temp-file + rename.
    pub fn save_to_file(&self, path: &Path) -> std::io::Result<()> {
        let active = self.active_leases();
        crate::json_store::write_json_atomic(path, &active)
            .map_err(std::io::Error::other)
    }

    /// Perform a cross-process serialized read-modify-write transaction on `path`
    /// guarded by a WSL-9P-safe atomic lockfile (`create_new`, RAII drop) and
    /// atomic temp-file-and-rename persistence.
    ///
    /// The closure returns `Ok((value, dirty))`; `path` is rewritten only when
    /// `dirty` is `true`. Refuses to proceed if `path` exists with corrupt JSON.
    pub fn update_file<T, F>(path: &Path, f: F) -> Result<T, String>
    where
        F: FnOnce(&mut Self) -> Result<(T, bool), String>,
    {
        let _guard = FileLockGuard::acquire(path, DEFAULT_LOCK_TIMEOUT, DEFAULT_STALE_LOCK_AGE)?;
        let mut table = Self::try_load_from_file(path)
            .map_err(|e| format!("Failed to load intent locks: {e}"))?;
        let (result, dirty) = f(&mut table)?;
        if dirty {
            table
                .save_to_file(path)
                .map_err(|e| format!("Failed to persist lease to {}: {e}", path.display()))?;
        }
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Barrier};
    use tempfile::tempdir;

    #[test]
    fn save_to_file_persists_atomically_without_tmp_leftovers() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("locks").join("active.json");
        let mut table = IntentLockTable::new();
        table
            .try_acquire(
                QuarkId::new("alpha"),
                &[PathBuf::from("src/lib.rs")],
                Duration::from_secs(60),
            )
            .unwrap();
        table.save_to_file(&path).unwrap();
        assert!(path.is_file());
        let restored = IntentLockTable::try_load_from_file(&path).unwrap();
        assert_eq!(restored.active_leases().len(), 1);
        let tmps: Vec<_> = std::fs::read_dir(path.parent().unwrap())
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
            .collect();
        assert!(tmps.is_empty(), "atomic write must leave no .tmp files");
    }

    #[test]
    fn corrupt_locks_file_returns_error_and_update_file_never_wipes_it() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("intent_locks.json");
        let corrupt = "{not valid json at all";
        std::fs::write(&path, corrupt).unwrap();

        let err = IntentLockTable::try_load_from_file(&path)
            .expect_err("corrupt locks.json must fail to load");
        assert!(err.contains("parse "), "expected parse error, got: {err}");

        let update_err = IntentLockTable::update_file(&path, |table| {
            let lease = table
                .try_acquire(
                    QuarkId::new("alpha"),
                    &[PathBuf::from("src/lib.rs")],
                    Duration::from_secs(60),
                )
                .map_err(|c| format!("conflict: {c:?}"))?;
            Ok((lease, true))
        })
        .expect_err("update_file must refuse to overwrite corrupt locks.json");
        assert!(
            update_err.contains("Failed to load intent locks"),
            "unexpected error: {update_err}"
        );

        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            corrupt,
            "corrupt locks.json bytes must remain intact on disk"
        );
        assert!(
            !sidecar_lock_path(&path).exists(),
            "lockfile guard must be removed on error"
        );
    }

    #[test]
    fn update_file_serializes_concurrent_lease_acquisitions() {
        let dir = tempdir().unwrap();
        let path = Arc::new(dir.path().join("locks").join("intent_locks.json"));
        let threads = 8;
        let barrier = Arc::new(Barrier::new(threads));

        let outcomes: Vec<(Result<(), String>, bool)> = std::thread::scope(|s| {
            let handles: Vec<_> = (0..threads)
                .map(|i| {
                    let path = Arc::clone(&path);
                    let barrier = Arc::clone(&barrier);
                    s.spawn(move || {
                        let quark = QuarkId::new(format!("worker-{i}"));
                        let own_path = PathBuf::from(format!("src/worker_{i}.rs"));
                        let shared_path = PathBuf::from("src/shared.rs");
                        barrier.wait();

                        // Every worker acquires its own orthogonal path.
                        let own_res = IntentLockTable::update_file(&path, |table| {
                            table
                                .try_acquire(quark.clone(), &[own_path], Duration::from_secs(60))
                                .map(|_| ((), true))
                                .map_err(|c| format!("conflict: {c:?}"))
                        });

                        // All workers race for the same shared path; exactly one must win.
                        let shared_ok = IntentLockTable::update_file(&path, |table| {
                            table
                                .try_acquire(quark, &[shared_path], Duration::from_secs(60))
                                .map(|_| ((), true))
                                .map_err(|c| format!("conflict: {c:?}"))
                        })
                        .is_ok();

                        (own_res, shared_ok)
                    })
                })
                .collect();
            handles.into_iter().map(|h| h.join().unwrap()).collect()
        });

        let own_errs: Vec<&str> = outcomes
            .iter()
            .filter_map(|(own, _)| own.as_ref().err().map(String::as_str))
            .collect();
        let own_wins = outcomes.iter().filter(|(own, _)| own.is_ok()).count();
        let shared_wins = outcomes.iter().filter(|(_, shared)| *shared).count();
        assert_eq!(
            own_wins, threads,
            "every orthogonal lease acquisition must succeed; errors: {own_errs:?}"
        );
        assert_eq!(shared_wins, 1, "exactly one worker may acquire the contested shared path");

        let final_table = IntentLockTable::try_load_from_file(&path).unwrap();
        assert_eq!(
            final_table.active_leases().len(),
            threads + 1,
            "all orthogonal leases plus the single shared lease must persist without lost updates"
        );
        assert!(
            !sidecar_lock_path(&path).exists(),
            "sidecar lockfile must be cleaned up after transactions"
        );
    }

    #[test]
    fn file_lock_guard_reclaims_stale_lockfile() {
        let dir = tempdir().unwrap();
        let target = dir.path().join("intent_locks.json");
        let lock_path = sidecar_lock_path(&target);
        std::fs::write(&lock_path, "pid=999999\n").unwrap();

        {
            let _guard = FileLockGuard::acquire(
                &target,
                Duration::from_secs(1),
                Duration::ZERO,
            )
            .expect("stale lockfile must be evicted and re-acquired");
            assert!(lock_path.is_file());
            let written = std::fs::read_to_string(&lock_path).unwrap();
            assert_eq!(written, format!("pid={}\n", std::process::id()));
        }
        assert!(!lock_path.exists(), "lockfile must be removed on Drop");
    }
}
