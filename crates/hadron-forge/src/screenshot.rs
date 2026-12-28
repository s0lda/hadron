//! Jailed desktop and window screenshot engine.
//!
//! Provides safe screen capture capabilities strictly confined to the project's
//! `.hadron/screenshots/` directory, preventing unintended data leaks or PII capture
//! outside the untracked workspace directory.
//!
//! **Invariants:**
//! 1. Strict Jail: All captures are saved exclusively inside `<repo_root>/.hadron/screenshots/`.
//! 2. Path Traversal Guard: Any subpath containing `..` or escaping the screenshots directory is rejected.
//! 3. Clean Pruning: Supports targeted age-based or complete pruning of old captures.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::file::{resolve_jailed_path, resolve_jailed_path_for_write, ForgeError, Root};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Region {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "type", content = "value")]
pub enum ScreenshotTarget {
    Display(Option<u32>),
    WindowTitle(String),
    Pid(u32),
    Region(Region),
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ScreenshotMetadata {
    pub path: String,
    pub filename: String,
    pub width: u32,
    pub height: u32,
    pub byte_size: u64,
    pub timestamp_ms: u64,
    pub format: String,
}

fn expected_screenshots_dir(root: &Root) -> Result<PathBuf, ForgeError> {
    let canonical_root = hadron_lattice::sys::paths::canonicalize(root.path())
        .map_err(|e| ForgeError::Io(e.to_string()))?;
    Ok(canonical_root.join(".hadron").join("screenshots"))
}

fn resolve_screenshots_dir(root: &Root, for_write: bool) -> Result<PathBuf, ForgeError> {
    let expected = expected_screenshots_dir(root)?;
    let resolved = if for_write {
        resolve_jailed_path_for_write(root, ".hadron/screenshots")?
    } else {
        resolve_jailed_path(root, ".hadron/screenshots")?
    };
    if resolved != expected {
        return Err(ForgeError::OutsideRoot);
    }
    Ok(resolved)
}

/// Validate that a screenshot filename or subpath is strictly contained
/// within `<root>/.hadron/screenshots/`.
pub fn validate_screenshot_path(root: &Root, name: &str) -> Result<PathBuf, ForgeError> {
    if name.is_empty() {
        return Err(ForgeError::Rejected("screenshot filename cannot be empty".into()));
    }

    let p = Path::new(name);
    for component in p.components() {
        match component {
            std::path::Component::ParentDir => {
                return Err(ForgeError::Rejected(
                    "directory traversal ('..') is not permitted in screenshot path".into(),
                ));
            }
            std::path::Component::RootDir | std::path::Component::Prefix(_) => {
                return Err(ForgeError::Rejected(
                    "absolute paths are not permitted in screenshot path".into(),
                ));
            }
            _ => {}
        }
    }

    if p.file_name().is_none() {
        return Err(ForgeError::Rejected(
            "screenshot path must include a filename".into(),
        ));
    }

    // Ensure extension is png or jpg
    let ext = p
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_lowercase();
    let normalized = if ext != "png" && ext != "jpg" && ext != "jpeg" {
        p.with_extension("png")
    } else {
        p.to_path_buf()
    };

    let rel_path = format!(".hadron/screenshots/{}", normalized.to_string_lossy());
    let expected_dir = expected_screenshots_dir(root)?;
    let target = resolve_jailed_path_for_write(root, &rel_path)?;
    if !target.starts_with(&expected_dir) || target == expected_dir {
        return Err(ForgeError::OutsideRoot);
    }

    Ok(target)
}

#[derive(Clone)]
pub struct ScreenshotManager {
    root: Root,
}

impl ScreenshotManager {
    pub fn new(root: Root) -> Self {
        Self { root }
    }

    pub fn root(&self) -> &Root {
        &self.root
    }

    pub fn screenshots_dir(&self) -> PathBuf {
        self.root.path().join(".hadron").join("screenshots")
    }

    /// Capture a screenshot and save it to `.hadron/screenshots/`.
    pub fn capture(
        &self,
        filename: Option<&str>,
        target: Option<ScreenshotTarget>,
    ) -> Result<ScreenshotMetadata, ForgeError> {
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;

        let fname = match filename {
            Some(f) => f.to_string(),
            None => format!("capture-{now_ms}.png"),
        };

        let target_path = validate_screenshot_path(&self.root, &fname)?;

        let (width, height, bytes) = self.execute_capture(&target_path, target)?;

        if let Some(parent) = target_path.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| ForgeError::Io(format!("failed to create screenshots dir: {e}")))?;
        }

        let byte_size = bytes.len() as u64;
        hadron_lattice::json_store::write_bytes_atomic(&target_path, &bytes)
            .map_err(|e| ForgeError::Io(format!("failed to write screenshot {target_path:?}: {e}")))?;

        let canonical_root = hadron_lattice::sys::paths::canonicalize(self.root.path())
            .unwrap_or_else(|_| self.root.path().to_path_buf());
        let relative = target_path
            .strip_prefix(&canonical_root)
            .or_else(|_| target_path.strip_prefix(self.root.path()))
            .unwrap_or(&target_path)
            .to_string_lossy()
            .to_string();

        let filename_only = target_path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or(fname);

        Ok(ScreenshotMetadata {
            path: relative,
            filename: filename_only,
            width,
            height,
            byte_size,
            timestamp_ms: now_ms,
            format: "png".to_string(),
        })
    }

    /// List all screenshots currently stored in `.hadron/screenshots/`.
    pub fn list(&self) -> Result<Vec<ScreenshotMetadata>, ForgeError> {
        let dir = resolve_screenshots_dir(&self.root, false)?;
        if !dir.exists() {
            return Ok(Vec::new());
        }

        let canonical_root = hadron_lattice::sys::paths::canonicalize(self.root.path())
            .unwrap_or_else(|_| self.root.path().to_path_buf());
        let mut list = Vec::new();
        let entries = fs::read_dir(&dir)
            .map_err(|e| ForgeError::Io(format!("failed to read screenshots dir: {e}")))?;

        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(meta) = fs::symlink_metadata(&path) else {
                continue;
            };
            if meta.file_type().is_symlink() || !meta.is_file() {
                continue;
            }

            let ext = path
                .extension()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_lowercase();
            if ext != "png" && ext != "jpg" && ext != "jpeg" {
                continue;
            }

            let ts = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_millis() as u64)
                .unwrap_or_default();

            let relative = path
                .strip_prefix(&canonical_root)
                .or_else(|_| path.strip_prefix(self.root.path()))
                .unwrap_or(&path)
                .to_string_lossy()
                .to_string();

            let filename = path
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();

            list.push(ScreenshotMetadata {
                path: relative,
                filename,
                width: 1920, // Default resolution metadata
                height: 1080,
                byte_size: meta.len(),
                timestamp_ms: ts,
                format: ext,
            });
        }

        list.sort_by(|a, b| b.timestamp_ms.cmp(&a.timestamp_ms));
        Ok(list)
    }

    /// Prune screenshots older than a given number of minutes, or prune all if `None`.
    pub fn prune(&self, older_than_mins: Option<u64>) -> Result<usize, ForgeError> {
        let dir = resolve_screenshots_dir(&self.root, true)?;
        if !dir.exists() {
            return Ok(0);
        }

        let now = SystemTime::now();
        let entries = fs::read_dir(&dir)
            .map_err(|e| ForgeError::Io(format!("failed to read screenshots dir: {e}")))?;

        let mut count = 0;
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(meta) = fs::symlink_metadata(&path) else {
                continue;
            };
            if meta.file_type().is_symlink() || !meta.is_file() {
                continue;
            }

            let should_delete = match older_than_mins {
                Some(mins) => {
                    if let Ok(mod_time) = meta.modified() {
                        if let Ok(elapsed) = now.duration_since(mod_time) {
                            elapsed.as_secs() >= mins * 60
                        } else {
                            false
                        }
                    } else {
                        false
                    }
                }
                None => true,
            };

            if should_delete {
                fs::remove_file(&path).map_err(|e| {
                    ForgeError::Io(format!(
                        "failed to remove screenshot {}: {e}",
                        path.display()
                    ))
                })?;
                count += 1;
            }
        }

        Ok(count)
    }

    fn execute_capture(
        &self,
        _target_path: &Path,
        _target: Option<ScreenshotTarget>,
    ) -> Result<(u32, u32, Vec<u8>), ForgeError> {
        Err(ForgeError::Rejected(
            "desktop/window screenshot capture is not implemented: no screen-capture backend is wired"
                .into(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn screenshot_path_validation_strictly_enforces_jail() {
        let temp = tempfile::tempdir().unwrap();
        let root = Root::new(temp.path().to_path_buf());
        let canon = hadron_lattice::sys::paths::canonicalize(temp.path()).unwrap();

        // Valid relative paths
        let valid = validate_screenshot_path(&root, "test-ui.png").unwrap();
        assert_eq!(
            valid,
            canon.join(".hadron").join("screenshots").join("test-ui.png")
        );

        // Adds .png if missing
        let valid_ext = validate_screenshot_path(&root, "preview").unwrap();
        assert_eq!(
            valid_ext,
            canon.join(".hadron").join("screenshots").join("preview.png")
        );

        // Rejects empty / directory-only names
        assert!(validate_screenshot_path(&root, "").is_err());
        assert!(validate_screenshot_path(&root, ".").is_err());

        // Rejects parent traversal
        assert!(validate_screenshot_path(&root, "../escaped.png").is_err());
        assert!(validate_screenshot_path(&root, "sub/../../escaped.png").is_err());

        // Rejects absolute path
        assert!(validate_screenshot_path(&root, "/etc/passwd").is_err());
    }

    #[cfg(unix)]
    #[test]
    fn screenshot_rejects_symlink_escapes_and_skips_symlink_entries() {
        use crate::file::{ExternalAccess, ExternalRoot};

        let outside = tempfile::tempdir().unwrap();
        let secret = outside.path().join("secret.png");
        fs::write(&secret, b"outside-png").unwrap();

        // 1. Symlinked `.hadron/screenshots` pointing to an outside (even ReadOnly external) dir.
        let repo_ext = tempfile::tempdir().unwrap();
        fs::create_dir_all(repo_ext.path().join(".hadron")).unwrap();
        std::os::unix::fs::symlink(
            outside.path(),
            repo_ext.path().join(".hadron/screenshots"),
        )
        .unwrap();
        let ext_ro = ExternalRoot::new(outside.path(), ExternalAccess::ReadOnly).unwrap();
        let root_ext = Root::new(repo_ext.path().to_path_buf()).allowing(ext_ro);
        let mgr_ext = ScreenshotManager::new(root_ext.clone());

        assert_eq!(
            validate_screenshot_path(&root_ext, "escape.png"),
            Err(ForgeError::OutsideRoot)
        );
        assert_eq!(mgr_ext.list(), Err(ForgeError::OutsideRoot));
        assert_eq!(mgr_ext.prune(None), Err(ForgeError::OutsideRoot));
        assert!(secret.exists(), "outside file must never be deleted by prune");

        // 2. In-repo symlinked `.hadron/screenshots` pointing to `<root>/src`.
        let repo_in = tempfile::tempdir().unwrap();
        let src_dir = repo_in.path().join("src");
        fs::create_dir_all(&src_dir).unwrap();
        fs::write(src_dir.join("keep.png"), b"src-asset").unwrap();
        fs::create_dir_all(repo_in.path().join(".hadron")).unwrap();
        std::os::unix::fs::symlink(&src_dir, repo_in.path().join(".hadron/screenshots")).unwrap();
        let root_in = Root::new(repo_in.path().to_path_buf());
        let mgr_in = ScreenshotManager::new(root_in.clone());

        assert_eq!(
            validate_screenshot_path(&root_in, "evil.png"),
            Err(ForgeError::OutsideRoot)
        );
        assert_eq!(mgr_in.list(), Err(ForgeError::OutsideRoot));
        assert_eq!(mgr_in.prune(None), Err(ForgeError::OutsideRoot));
        assert!(src_dir.join("keep.png").exists());

        // 3. Symlink file inside real `.hadron/screenshots/` is rejected/skipped and never deleted.
        let repo_file = tempfile::tempdir().unwrap();
        let shots_dir = repo_file.path().join(".hadron/screenshots");
        fs::create_dir_all(&shots_dir).unwrap();
        fs::write(shots_dir.join("real.png"), b"ok").unwrap();
        let link_file = shots_dir.join("escape-link.png");
        std::os::unix::fs::symlink(&secret, &link_file).unwrap();

        let root_file = Root::new(repo_file.path().to_path_buf());
        let mgr_file = ScreenshotManager::new(root_file.clone());
        assert_eq!(
            validate_screenshot_path(&root_file, "escape-link.png"),
            Err(ForgeError::OutsideRoot)
        );
        let listed = mgr_file.list().unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].filename, "real.png");

        let pruned = mgr_file.prune(None).unwrap();
        assert_eq!(pruned, 1);
        assert!(link_file.symlink_metadata().is_ok(), "symlink entry should be skipped");
        assert!(secret.exists(), "symlink target must remain intact");
    }

    #[cfg(unix)]
    #[test]
    fn screenshot_prune_propagates_remove_file_errors() {
        use std::os::unix::fs::PermissionsExt;

        let temp = tempfile::tempdir().unwrap();
        let shots = temp.path().join(".hadron/screenshots");
        fs::create_dir_all(&shots).unwrap();
        let shot = shots.join("locked.png");
        fs::write(&shot, b"png").unwrap();

        // Make screenshots directory read-only so remove_file fails for non-root users.
        fs::set_permissions(&shots, fs::Permissions::from_mode(0o555)).unwrap();
        let manager = ScreenshotManager::new(Root::new(temp.path().to_path_buf()));
        let res = manager.prune(None);
        // Restore write bit before asserting so tempdir cleanup succeeds.
        fs::set_permissions(&shots, fs::Permissions::from_mode(0o755)).unwrap();

        // Only assert error when unlinking in a 0555 dir actually fails (non-root uid).
        if shot.exists() {
            assert!(
                matches!(res, Err(ForgeError::Io(ref msg)) if msg.contains("failed to remove screenshot")),
                "expected propagated ForgeError::Io, got: {res:?}"
            );
        }
    }

    #[test]
    fn screenshot_capture_returns_unimplemented_and_list_prune_operate_on_real_files() {
        let temp = tempfile::tempdir().unwrap();
        let root = Root::new(temp.path().to_path_buf());
        let manager = ScreenshotManager::new(root);

        // Traversal is rejected before unimplemented error
        let traversal = manager.capture(Some("../escape.png"), None).unwrap_err();
        assert!(traversal.to_string().contains("directory traversal"));

        // Capture refuses to write a fake PNG
        let cap_err = manager.capture(Some("shot1.png"), None).unwrap_err();
        assert!(cap_err.to_string().contains("not implemented"));
        assert!(!manager.screenshots_dir().exists());

        // Seed real files to verify list & prune
        fs::create_dir_all(manager.screenshots_dir()).unwrap();
        fs::write(manager.screenshots_dir().join("shot1.png"), b"png1").unwrap();
        fs::write(manager.screenshots_dir().join("shot2.png"), b"png2").unwrap();

        let list = manager.list().unwrap();
        assert_eq!(list.len(), 2);

        let pruned = manager.prune(None).unwrap();
        assert_eq!(pruned, 2);

        let list_after = manager.list().unwrap();
        assert!(list_after.is_empty());
    }
}
