//! Semantic Content-Addressable Storage (CAS) & Subtree Artifact Replay (Capability #2).
//!
//! Provides deterministic content-addressed artifact caching across worktrees and build tasks.

use sha2::{Digest, Sha256};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// Maximum byte size accepted when retrieving a single CAS artifact (`64 MiB`).
pub const MAX_CAS_ARTIFACT_BYTES: usize = 64 * 1024 * 1024;

#[derive(Debug, Clone)]
pub struct SemanticCas {
    root_dir: PathBuf,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CasStats {
    pub entries: usize,
    pub total_bytes: u64,
}

impl SemanticCas {
    /// Initializes CAS storage under `<hadron_dir>/cache/cas`.
    pub fn new(hadron_dir: &Path) -> io::Result<Self> {
        let root_dir = hadron_dir.join("cache").join("cas");
        fs::create_dir_all(&root_dir)?;
        Ok(Self { root_dir })
    }

    /// Returns the root directory path of the CAS storage.
    pub fn root_dir(&self) -> &Path {
        &self.root_dir
    }

    /// Formats a finalized SHA-256 digest as a lowercase hex string.
    fn finalize_hex(hasher: Sha256) -> String {
        use std::fmt::Write;
        let digest = hasher.finalize();
        let mut hex = String::with_capacity(digest.len() * 2);
        for &byte in digest.as_slice() {
            let _ = write!(hex, "{byte:02x}");
        }
        hex
    }

    /// Computes deterministic SHA-256 content hash of input bytes.
    pub fn hash_bytes(input: &[u8]) -> String {
        let mut hasher = Sha256::new();
        hasher.update(input);
        Self::finalize_hex(hasher)
    }

    /// Computes deterministic content hash across multiple file paths and contents.
    pub fn hash_files(files: &[(&str, &[u8])]) -> String {
        let mut hasher = Sha256::new();
        let mut sorted = files.to_vec();
        sorted.sort_by_key(|(path, _)| *path);
        for (path, content) in sorted {
            hasher.update(path.as_bytes());
            hasher.update(b":");
            hasher.update(content);
            hasher.update(b"\0");
        }
        Self::finalize_hex(hasher)
    }

    /// Returns `true` if `key` is a single, path-traversal-safe CAS filename key
    /// (1..=128 ASCII alphanumeric, `-`, or `_` bytes; rejects `.`, `..`, `/`, `\`, NUL).
    pub fn is_valid_cas_key(key: &str) -> bool {
        !key.is_empty()
            && key.len() <= 128
            && key
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    }

    fn resolve_key_path(&self, key_hash: &str) -> io::Result<PathBuf> {
        if !Self::is_valid_cas_key(key_hash) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("invalid CAS key: {key_hash:?}"),
            ));
        }
        Ok(self.root_dir.join(key_hash))
    }

    /// Stores artifact data atomically keyed by `key_hash`.
    pub fn store(&self, key_hash: &str, artifact_data: &[u8]) -> io::Result<PathBuf> {
        let target_path = self.resolve_key_path(key_hash)?;
        hadron_lattice::json_store::write_bytes_atomic(&target_path, artifact_data)
            .map_err(io::Error::other)?;
        Ok(target_path)
    }

    /// Checks if an artifact exists for `key_hash`.
    pub fn contains(&self, key_hash: &str) -> bool {
        self.resolve_key_path(key_hash)
            .map(|p| p.is_file())
            .unwrap_or(false)
    }

    /// Retrieves artifact data for `key_hash`, bounded to [`MAX_CAS_ARTIFACT_BYTES`].
    pub fn retrieve(&self, key_hash: &str) -> io::Result<Option<Vec<u8>>> {
        self.retrieve_bounded(key_hash, MAX_CAS_ARTIFACT_BYTES)
    }

    /// Retrieves artifact data for `key_hash`, enforcing an explicit `max_bytes` ceiling.
    pub fn retrieve_bounded(&self, key_hash: &str, max_bytes: usize) -> io::Result<Option<Vec<u8>>> {
        let path = self.resolve_key_path(key_hash)?;
        match hadron_lattice::json_store::read_bounded_bytes(&path, max_bytes) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(e) if e.is_not_found() => Ok(None),
            Err(e) => Err(e.into_io_error()),
        }
    }

    /// Computes CAS storage metrics (total entries and aggregate bytes).
    pub fn stats(&self) -> io::Result<CasStats> {
        let mut stats = CasStats::default();
        if self.root_dir.is_dir() {
            for entry in fs::read_dir(&self.root_dir)? {
                let entry = entry?;
                if let Ok(meta) = entry.metadata() {
                    if meta.is_file() {
                        stats.entries += 1;
                        stats.total_bytes += meta.len();
                    }
                }
            }
        }
        Ok(stats)
    }

    /// Purges all cached entries from the CAS.
    pub fn clear(&self) -> io::Result<()> {
        if self.root_dir.is_dir() {
            for entry in fs::read_dir(&self.root_dir)? {
                let entry = entry?;
                if entry.path().is_file() {
                    let _ = fs::remove_file(entry.path());
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn test_cas_replay_and_stats() {
        let tmp = tempdir().unwrap();
        let cas = SemanticCas::new(tmp.path()).unwrap();

        let file_tree = vec![
            ("src/lib.rs", b"pub fn add(a: i32, b: i32) -> i32 { a + b }" as &[u8]),
            ("Cargo.toml", b"[package]\nname = \"foo\"" as &[u8]),
        ];

        let hash = SemanticCas::hash_files(&file_tree);
        assert!(!cas.contains(&hash));

        let artifact = b"test result: ok. 1 passed";
        cas.store(&hash, artifact).unwrap();

        assert!(cas.contains(&hash));
        let retrieved = cas.retrieve(&hash).unwrap().unwrap();
        assert_eq!(retrieved, artifact);

        let stats = cas.stats().unwrap();
        assert_eq!(stats.entries, 1);
        assert_eq!(stats.total_bytes, artifact.len() as u64);

        cas.clear().unwrap();
        assert!(!cas.contains(&hash));
    }

    #[test]
    fn test_cas_rejects_invalid_and_traversal_keys() {
        let tmp = tempdir().unwrap();
        let cas = SemanticCas::new(tmp.path()).unwrap();
        let outside = tmp.path().join("outside.txt");
        fs::write(&outside, b"untouched").unwrap();

        let long_key = "a".repeat(129);
        for bad in [
            "",
            ".",
            "..",
            "../outside.txt",
            "../../outside.txt",
            "sub/file",
            "sub\\file",
            "/etc/passwd",
            "bad.key",
            "key\0null",
            long_key.as_str(),
        ] {
            assert!(!SemanticCas::is_valid_cas_key(bad), "must reject {bad:?}");
            let store_err = cas.store(bad, b"pwned").unwrap_err();
            assert_eq!(store_err.kind(), io::ErrorKind::InvalidInput, "store {bad:?}");
            assert!(!cas.contains(bad), "contains {bad:?}");
            let retrieve_err = cas.retrieve(bad).unwrap_err();
            assert_eq!(retrieve_err.kind(), io::ErrorKind::InvalidInput, "retrieve {bad:?}");
        }

        assert_eq!(fs::read(&outside).unwrap(), b"untouched");
        assert_eq!(cas.stats().unwrap().entries, 0);
    }

    #[test]
    fn test_cas_retrieve_bounded_rejects_oversized_artifact() {
        let tmp = tempdir().unwrap();
        let cas = SemanticCas::new(tmp.path()).unwrap();
        let key = "bounded-artifact-key";
        let payload = vec![b'x'; 128];
        cas.store(key, &payload).unwrap();

        assert_eq!(cas.retrieve_bounded(key, 128).unwrap(), Some(payload));

        let err = cas
            .retrieve_bounded(key, 64)
            .expect_err("oversized CAS entry must be rejected");
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
        assert!(
            err.to_string().contains("exceeds 64 byte limit"),
            "unexpected error: {err}"
        );

        assert_eq!(cas.retrieve_bounded("nonexistent-key", 64).unwrap(), None);
    }
}
