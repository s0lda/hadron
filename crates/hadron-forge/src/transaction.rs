//! Atomic multi-file batch edit transactions.
//!
//! Provides optimistic concurrency control and all-or-nothing rollback for multi-file
//! modifications in a single turn.

use std::fs;
use std::path::PathBuf;
use serde::{Deserialize, Serialize};

/// A single atomic file edit operation in a multi-file batch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileEditOp {
    pub path: PathBuf,
    /// Expected blake3 hash of existing file content (or empty/None for new file).
    pub expected_hash: Option<String>,
    pub new_content: String,
}

/// Execution outcome report for an applied batch edit transaction.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BatchEditReport {
    pub files_modified: Vec<PathBuf>,
    pub total_bytes_written: usize,
}

/// Rollback error details when any file in a transaction fails validation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BatchEditRollbackError {
    pub failed_path: PathBuf,
    pub reason: String,
    pub restored_paths: Vec<PathBuf>,
}

impl std::fmt::Display for BatchEditRollbackError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Transaction rolled back: failed on {:?} ({})",
            self.failed_path, self.reason
        )
    }
}

impl std::error::Error for BatchEditRollbackError {}

/// Atomic multi-file transaction engine.
#[derive(Debug, Clone, Default)]
pub struct BatchEditTransaction {
    pub edits: Vec<FileEditOp>,
}

impl BatchEditTransaction {
    pub fn new() -> Self {
        Self { edits: Vec::new() }
    }

    pub fn add_edit(&mut self, edit: FileEditOp) {
        self.edits.push(edit);
    }

    /// Compute full 64-hex `blake3` hash string of content.
    pub fn hash_content(content: &str) -> String {
        blake3::hash(content.as_bytes()).to_hex().to_string()
    }

    /// Returns `true` when `expected` matches either the full 64-hex `blake3` digest or
    /// the canonical `short_hash` (`crate::block::HASH_LEN` hex chars, as emitted by
    /// `read_blocks` and checked by `write_file_cas`) of `actual_full_hash`.
    /// Rejects empty strings and arbitrary partial prefixes.
    pub fn hash_matches(expected: &str, actual_full_hash: &str) -> bool {
        crate::block::cas_digest_matches(expected, actual_full_hash)
    }

    /// Validate all file hashes and apply all edits atomically.
    /// If any file fails hash validation or write, all modified files are restored.
    pub fn validate_and_apply(&self) -> Result<BatchEditReport, BatchEditRollbackError> {
        let mut original_backups: Vec<(PathBuf, Option<String>)> = Vec::new();

        // 1. Validation phase
        for op in &self.edits {
            if op.path.exists() {
                let content = match hadron_lattice::json_store::read_bounded_utf8(
                    &op.path,
                    crate::file::MAX_FORGE_FILE_BYTES,
                ) {
                    Ok(c) => c,
                    Err(e) => {
                        return Err(BatchEditRollbackError {
                            failed_path: op.path.clone(),
                            reason: format!("Failed to read file: {}", e),
                            restored_paths: Vec::new(),
                        });
                    }
                };

                if let Some(ref exp_hash) = op.expected_hash {
                    let actual_hash = Self::hash_content(&content);
                    if !Self::hash_matches(exp_hash, &actual_hash) {
                        let short = &actual_hash[..crate::block::HASH_LEN.min(actual_hash.len())];
                        return Err(BatchEditRollbackError {
                            failed_path: op.path.clone(),
                            reason: format!(
                                "Hash mismatch: expected {}, found {} (short {})",
                                exp_hash, actual_hash, short
                            ),
                            restored_paths: Vec::new(),
                        });
                    }
                }
                original_backups.push((op.path.clone(), Some(content)));
            } else {
                if let Some(ref exp_hash) = op.expected_hash {
                    if !exp_hash.is_empty() {
                        return Err(BatchEditRollbackError {
                            failed_path: op.path.clone(),
                            reason: "File does not exist but expected hash was provided".into(),
                            restored_paths: Vec::new(),
                        });
                    }
                }
                original_backups.push((op.path.clone(), None));
            }
        }

        // 2. Application phase with rollback on error
        let mut applied_paths = Vec::new();
        let mut total_bytes = 0;

        for op in &self.edits {
            if let Some(parent) = op.path.parent() {
                if let Err(e) = fs::create_dir_all(parent) {
                    let (restored, rollback_errors) = self.rollback(&applied_paths, &original_backups);
                    let mut reason = format!("Failed to create parent directory: {}", e);
                    if !rollback_errors.is_empty() {
                        reason.push_str(&format!("; rollback errors: {}", rollback_errors.join("; ")));
                    }
                    return Err(BatchEditRollbackError {
                        failed_path: op.path.clone(),
                        reason,
                        restored_paths: restored,
                    });
                }
            }

            if let Err(e) = hadron_lattice::json_store::write_text_atomic(&op.path, &op.new_content) {
                let (restored, rollback_errors) = self.rollback(&applied_paths, &original_backups);
                let mut reason = format!("Write failed: {}", e);
                if !rollback_errors.is_empty() {
                    reason.push_str(&format!("; rollback errors: {}", rollback_errors.join("; ")));
                }
                return Err(BatchEditRollbackError {
                    failed_path: op.path.clone(),
                    reason,
                    restored_paths: restored,
                });
            }

            total_bytes += op.new_content.len();
            applied_paths.push(op.path.clone());
        }

        Ok(BatchEditReport {
            files_modified: applied_paths,
            total_bytes_written: total_bytes,
        })
    }

    fn rollback(
        &self,
        applied: &[PathBuf],
        backups: &[(PathBuf, Option<String>)],
    ) -> (Vec<PathBuf>, Vec<String>) {
        let mut restored = Vec::new();
        let mut errors = Vec::new();
        for path in applied {
            if let Some((_, orig)) = backups.iter().find(|(p, _)| p == path) {
                let res = if let Some(ref content) = orig {
                    hadron_lattice::json_store::write_text_atomic(path, content)
                } else {
                    fs::remove_file(path).map_err(|e| e.to_string())
                };
                match res {
                    Ok(()) => restored.push(path.clone()),
                    Err(e) => {
                        let msg = format!("{}: {}", path.display(), e);
                        eprintln!("hadron-forge: transaction rollback failed for {msg}");
                        errors.push(msg);
                    }
                }
            }
        }
        (restored, errors)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn rollback_reports_restored_paths_and_surfaces_restore_failures() {
        let dir = tempdir().unwrap();
        let existing = dir.path().join("existing.txt");
        fs::write(&existing, "modified").unwrap();
        let created = dir.path().join("created.txt");
        fs::write(&created, "new").unwrap();
        // A directory cannot be overwritten by `fs::write`, forcing a deterministic rollback error.
        let blocked_dir = dir.path().join("blocked_as_dir");
        fs::create_dir(&blocked_dir).unwrap();

        let tx = BatchEditTransaction::new();
        let applied = vec![existing.clone(), created.clone(), blocked_dir.clone()];
        let backups = vec![
            (existing.clone(), Some("original".to_string())),
            (created.clone(), None),
            (blocked_dir.clone(), Some("original-content".to_string())),
        ];

        let (restored, errors) = tx.rollback(&applied, &backups);
        assert_eq!(restored, vec![existing.clone(), created.clone()]);
        assert_eq!(fs::read_to_string(&existing).unwrap(), "original");
        assert!(!created.exists());
        assert_eq!(errors.len(), 1, "expected 1 rollback error, got {errors:?}");
        assert!(errors[0].contains("blocked_as_dir"), "{}", errors[0]);
    }

    #[test]
    fn validate_and_apply_accepts_short_hash_and_full_hash_and_rejects_empty_or_partial() {
        let dir = tempdir().unwrap();
        let f_short = dir.path().join("short.rs");
        let f_full = dir.path().join("full.rs");
        fs::write(&f_short, "fn a() {}\n").unwrap();
        fs::write(&f_full, "fn b() {}\n").unwrap();

        let short_h = crate::block::short_hash("fn a() {}\n");
        let full_h = BatchEditTransaction::hash_content("fn b() {}\n");

        // Reject empty string and arbitrary short prefixes on existing files.
        for bad in ["", &short_h[..4], &full_h[..12]] {
            let mut tx = BatchEditTransaction::new();
            tx.add_edit(FileEditOp {
                path: f_short.clone(),
                expected_hash: Some(bad.to_string()),
                new_content: "should not write".into(),
            });
            let err = tx
                .validate_and_apply()
                .expect_err("empty or non-canonical prefix hash must fail on existing file");
            assert!(err.reason.contains("Hash mismatch"), "{}", err.reason);
            assert_eq!(fs::read_to_string(&f_short).unwrap(), "fn a() {}\n");
        }

        // Accept both 8-hex short_hash and 64-hex full blake3 hash in one transaction.
        let mut tx = BatchEditTransaction::new();
        tx.add_edit(FileEditOp {
            path: f_short.clone(),
            expected_hash: Some(short_h),
            new_content: "fn a() { 1 }\n".into(),
        });
        tx.add_edit(FileEditOp {
            path: f_full.clone(),
            expected_hash: Some(full_h),
            new_content: "fn b() { 2 }\n".into(),
        });
        let report = tx
            .validate_and_apply()
            .expect("both short_hash and full blake3 hash must validate");
        assert_eq!(report.files_modified.len(), 2);
        assert_eq!(fs::read_to_string(&f_short).unwrap(), "fn a() { 1 }\n");
        assert_eq!(fs::read_to_string(&f_full).unwrap(), "fn b() { 2 }\n");
    }

    #[test]
    fn validate_and_apply_rolls_back_applied_files_when_later_write_fails() {
        let dir = tempdir().unwrap();
        let existing = dir.path().join("a.rs");
        let created = dir.path().join("created.rs");
        let blocker_file = dir.path().join("not_a_dir");
        fs::write(&existing, "original a").unwrap();
        fs::write(&blocker_file, "file blocking mkdir").unwrap();

        let mut tx = BatchEditTransaction::new();
        tx.add_edit(FileEditOp {
            path: existing.clone(),
            expected_hash: Some(crate::block::short_hash("original a")),
            new_content: "mutated a".into(),
        });
        tx.add_edit(FileEditOp {
            path: created.clone(),
            expected_hash: None,
            new_content: "transient new file".into(),
        });
        tx.add_edit(FileEditOp {
            path: blocker_file.join("impossible.rs"),
            expected_hash: None,
            new_content: "will fail parent create_dir_all".into(),
        });

        let err = tx
            .validate_and_apply()
            .expect_err("batch must fail and roll back when op 3 cannot create parent dir");
        assert_eq!(err.failed_path, blocker_file.join("impossible.rs"));
        assert_eq!(err.restored_paths, vec![existing.clone(), created.clone()]);
        assert_eq!(fs::read_to_string(&existing).unwrap(), "original a");
        assert!(!created.exists(), "newly created file must be unlinked on rollback");
    }
}
