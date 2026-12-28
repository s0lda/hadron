//! Target Cache Isolation & Hardlink CoW Mesh.
//!
//! Provides isolated, per-worktree target directories backed by hardlinks or CoW
//! to a shared build cache to eliminate cargo lock contention and `.rlib` contamination.

use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::PathBuf;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompilerAccelerator {
    pub has_sccache: bool,
    pub has_mold: bool,
    pub sccache_dir: PathBuf,
}

impl CompilerAccelerator {
    pub fn detect() -> Self {
        static MOLD_AVAILABLE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();

        let has_sccache = crate::env::is_sccache_available();
        let has_mold = *MOLD_AVAILABLE.get_or_init(|| {
            if cfg!(target_os = "linux") {
                let mut cmd = std::process::Command::new("mold");
                cmd.arg("-v");
                hadron_lattice::sys::process::run_bounded(
                    cmd,
                    std::time::Duration::from_secs(5),
                    "mold-probe",
                )
                .map(|o| o.success())
                .unwrap_or(false)
            } else {
                false
            }
        });

        let sccache_dir = hadron_lattice::user_hadron_dir()
            .unwrap_or_else(|| std::env::temp_dir().join(".hadron"))
            .join("cache")
            .join("sccache");

        Self {
            has_sccache,
            has_mold,
            sccache_dir,
        }
    }

    /// Computes deterministic CAS content hash across files.
    pub fn compute_cas_artifact_hash(files: &[(&str, &[u8])]) -> String {
        crate::cas::SemanticCas::hash_files(files)
    }

    pub fn apply_to_env(&self, env: &mut Vec<(String, String)>) {
        if self.has_sccache {
            let _ = std::fs::create_dir_all(&self.sccache_dir);
            env.push(("RUSTC_WRAPPER".to_string(), "sccache".to_string()));
            env.push((
                "SCCACHE_DIR".to_string(),
                self.sccache_dir.to_string_lossy().to_string(),
            ));
        }
        if self.has_mold {
            let existing_rustflags = env
                .iter()
                .find(|(k, _)| k == "RUSTFLAGS")
                .map(|(_, v)| v.clone())
                .unwrap_or_default();
            let new_flags = if existing_rustflags.is_empty() {
                "-C link-arg=-fuse-ld=mold".to_string()
            } else if !existing_rustflags.contains("-fuse-ld=mold") {
                format!("{existing_rustflags} -C link-arg=-fuse-ld=mold")
            } else {
                existing_rustflags
            };
            env.retain(|(k, _)| k != "RUSTFLAGS");
            env.push(("RUSTFLAGS".to_string(), new_flags));
        }
    }
}

#[derive(Debug, Clone)]
pub struct BuildCacheMesh {
    base_dir: PathBuf,
}

impl BuildCacheMesh {
    pub fn new(base_dir: PathBuf) -> Self {
        Self { base_dir }
    }

    /// Root a `BuildCacheMesh` under `<repo_root>/.hadron/cache/build_mesh`.
    pub fn for_repo(repo_root: &std::path::Path) -> Self {
        Self::new(repo_root.join(".hadron").join("cache").join("build_mesh"))
    }

    pub fn base_dir(&self) -> &std::path::Path {
        &self.base_dir
    }

    pub fn worktrees_root(&self) -> PathBuf {
        self.base_dir.join("worktrees")
    }

    pub fn shared_deps_dir(&self) -> PathBuf {
        self.base_dir.join("shared_cache").join("deps")
    }

    /// Prepares an isolated target cache directory for a specific worktree.
    pub fn prepare_worktree_cache(&self, worktree_id: &str) -> io::Result<PathBuf> {
        let worktree_target = self.worktrees_root().join(worktree_id);
        let deps_dir = worktree_target.join("debug").join("deps");
        fs::create_dir_all(&deps_dir)?;
        Ok(worktree_target)
    }

    /// Initialize and record shared `target/` cache binding metadata for `worktree_id`
    /// without duplicating build artifacts across worktrees, syncing any seeded shared deps.
    pub fn record_worktree_binding(
        &self,
        worktree_id: &str,
        shared_target_dir: &std::path::Path,
    ) -> io::Result<PathBuf> {
        let wt_cache = self.prepare_worktree_cache(worktree_id)?;
        let linked_deps = self.sync_shared_deps(worktree_id).unwrap_or(0);
        let binding_path = wt_cache.join("binding.json");
        let payload = serde_json::json!({
            "worktree_id": worktree_id,
            "shared_target_dir": shared_target_dir.to_string_lossy(),
            "linked_shared_deps": linked_deps,
        });
        hadron_lattice::json_store::write_json_atomic(&binding_path, &payload)
            .map_err(io::Error::other)?;
        Ok(wt_cache)
    }

    /// Query the recorded `target/` cache binding metadata for `worktree_id`, if initialized.
    pub fn read_worktree_binding(&self, worktree_id: &str) -> Option<serde_json::Value> {
        const MAX_BINDING_FILE_BYTES: usize = 64 * 1024;
        let binding_path = self.worktrees_root().join(worktree_id).join("binding.json");
        let raw = hadron_lattice::json_store::read_bounded_utf8(&binding_path, MAX_BINDING_FILE_BYTES).ok()?;
        serde_json::from_str(&raw).ok()
    }

    /// Links artifacts from shared dependency cache into the worktree's target deps directory.
    pub fn sync_shared_deps(&self, worktree_id: &str) -> io::Result<usize> {
        let shared_deps = self.shared_deps_dir();
        if !shared_deps.exists() {
            return Ok(0);
        }

        let target_deps = self
            .worktrees_root()
            .join(worktree_id)
            .join("debug")
            .join("deps");
        fs::create_dir_all(&target_deps)?;

        let mut linked = 0;
        for entry in fs::read_dir(&shared_deps)? {
            let entry = entry?;
            let src_path = entry.path();
            if src_path.is_file() {
                let file_name = entry.file_name();
                let dst_path = target_deps.join(&file_name);
                if !dst_path.exists() {
                    // Try hard link first, fallback to copy
                    if fs::hard_link(&src_path, &dst_path).is_ok() || fs::copy(&src_path, &dst_path).is_ok() {
                        linked += 1;
                    }
                }
            }
        }
        Ok(linked)
    }

    /// Prunes worktree cache directories that are no longer in the active list.
    pub fn prune_stale_caches(&self, active_ids: &[String]) -> io::Result<usize> {
        let root = self.worktrees_root();
        if !root.exists() {
            return Ok(0);
        }

        let active_set: HashSet<&str> = active_ids.iter().map(|s| s.as_str()).collect();
        let mut pruned = 0;

        for entry in fs::read_dir(&root)? {
            let entry = entry?;
            let path = entry.path();
            if path.is_dir() {
                if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                    if !active_set.contains(name) {
                        fs::remove_dir_all(&path)?;
                        pruned += 1;
                    }
                }
            }
        }

        Ok(pruned)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn test_build_cache_lifecycle() {
        let tmp = tempdir().unwrap();
        let mesh = BuildCacheMesh::new(tmp.path().to_path_buf());

        // 1. Prepare worktree cache
        let target_dir = mesh.prepare_worktree_cache("wt-alpha").unwrap();
        assert!(target_dir.join("debug").join("deps").exists());

        // 2. Populate shared deps
        let shared_deps = mesh.shared_deps_dir();
        fs::create_dir_all(&shared_deps).unwrap();
        fs::write(shared_deps.join("libfoo.rlib"), b"rlib content").unwrap();

        // 3. Sync shared deps
        let linked = mesh.sync_shared_deps("wt-alpha").unwrap();
        assert_eq!(linked, 1);
        assert!(target_dir.join("debug").join("deps").join("libfoo.rlib").exists());

        // 4. Create another worktree
        mesh.prepare_worktree_cache("wt-beta").unwrap();

        // 5. Prune stale caches (keep only wt-alpha)
        let active = vec!["wt-alpha".to_string()];
        let pruned = mesh.prune_stale_caches(&active).unwrap();
        assert_eq!(pruned, 1);
        assert!(mesh.worktrees_root().join("wt-alpha").exists());
        assert!(!mesh.worktrees_root().join("wt-beta").exists());
    }

    #[test]
    fn test_record_and_read_worktree_binding() {
        let tmp = tempdir().unwrap();
        fs::create_dir_all(tmp.path().join(".hadron")).unwrap();
        let mesh = BuildCacheMesh::for_repo(tmp.path());
        let shared_target = tmp.path().join("target");
        let wt_cache = mesh.record_worktree_binding("acp-agy", &shared_target).unwrap();
        assert!(wt_cache.join("binding.json").is_file());

        let meta = mesh.read_worktree_binding("acp-agy").expect("binding json");
        assert_eq!(meta["worktree_id"], "acp-agy");
        assert_eq!(meta["shared_target_dir"], shared_target.to_string_lossy().as_ref());

        let leftovers: Vec<_> = fs::read_dir(&wt_cache)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
            .collect();
        assert!(leftovers.is_empty(), "atomic write must leave no temp files");
    }

    #[test]
    fn test_compiler_accelerator_env_application() {
        let accelerator = CompilerAccelerator {
            has_sccache: true,
            has_mold: true,
            sccache_dir: PathBuf::from("/tmp/hadron_test_sccache"),
        };
        let mut env = Vec::new();
        accelerator.apply_to_env(&mut env);

        let map: std::collections::HashMap<String, String> = env.into_iter().collect();
        assert_eq!(map.get("RUSTC_WRAPPER").map(|s| s.as_str()), Some("sccache"));
        assert_eq!(map.get("SCCACHE_DIR").map(|s| s.as_str()), Some("/tmp/hadron_test_sccache"));
        assert!(map.get("RUSTFLAGS").unwrap().contains("-fuse-ld=mold"));
    }
}
