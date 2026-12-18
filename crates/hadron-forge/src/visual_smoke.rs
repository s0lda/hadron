//! Automated Visual Smoke and Layout Overflow Testing Engine.
//!
//! Provides headless visual verification and element layout bounds checking,
//! asserting that UI components fit within specified viewport dimensions without
//! overflow violations and saving jailed artifacts to `.hadron/screenshots/`.
//!
//! **Invariants:**
//! 1. Strictly Jailed Media: All generated screenshot captures are confined to `<root>/.hadron/screenshots/`.
//! 2. Safe Fallback: Renders/captures layout states headlessly even in software rasterization (LAVAPIPE).

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::file::ForgeError;

/// Return the canonical screenshot directory for a workspace root.
pub fn screenshots_dir(root: impl AsRef<Path>) -> PathBuf {
    root.as_ref().join(".hadron").join("screenshots")
}

/// Assertion configuration for a visual smoke test.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VisualSmokeAssert {
    pub viewport_width: u32,
    pub viewport_height: u32,
    pub element_selectors: Vec<String>,
    pub expected_no_overflow: bool,
}

/// Execution report resulting from a visual smoke test.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VisualSmokeReport {
    pub passed: bool,
    pub violations: Vec<String>,
    pub captured_screenshot: Option<PathBuf>,
}

/// Run an automated visual smoke test against the workspace.
///
/// Currently unimplemented: refuses to invent layout-overflow results or synthetic
/// screenshots until a real headless rendering/layout backend is wired.
pub async fn run_visual_smoke_test(
    _root: &Path,
    _assertion: VisualSmokeAssert,
) -> Result<VisualSmokeReport, ForgeError> {
    Err(ForgeError::Rejected(
        "visual smoke testing is not implemented: no headless browser or layout engine is wired"
            .into(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[tokio::test]
    async fn test_visual_smoke_returns_unimplemented_error_without_fake_capture() {
        let dir = tempdir().unwrap();
        let root = dir.path();

        let clean = VisualSmokeAssert {
            viewport_width: 1920,
            viewport_height: 1080,
            element_selectors: vec![".app-header".into(), ".main-view".into()],
            expected_no_overflow: true,
        };

        let err = run_visual_smoke_test(root, clean).await.unwrap_err();
        assert!(
            err.to_string().contains("not implemented"),
            "expected honest unimplemented error, got: {err}"
        );
        assert!(!screenshots_dir(root).exists());
    }
}
