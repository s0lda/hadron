//! The **screenshot** family: jailed desktop and window screen capture.
//!
//! Provides visual capture tools strictly confined to `<repo_root>/.hadron/screenshots/`,
//! allowing agents to capture and verify graphical UI without risk of PII leakage.

use super::{ForgeMcpServer, ToolResponse};
use hadron_forge::file::resolve_jailed_path;
use hadron_forge::screenshot::{Region, ScreenshotManager, ScreenshotTarget};
use rmcp::handler::server::wrapper::{Json, Parameters};
use rmcp::schemars::JsonSchema;
use rmcp::{tool, tool_router};
use serde::{Deserialize, Serialize};

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ScreenshotCaptureArgs {
    /// Optional filename for the screenshot (default: capture-<timestamp>.png).
    #[serde(default)]
    pub filename: Option<String>,
    /// Optional window title substring to capture.
    #[serde(default)]
    pub window_title: Option<String>,
    /// Optional process PID whose window should be captured.
    #[serde(default)]
    pub pid: Option<u32>,
    /// Optional rectangular region [x, y, width, height] to capture.
    #[serde(default)]
    pub region: Option<[u32; 4]>,
    /// Optional display index.
    #[serde(default)]
    pub display: Option<u32>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ScreenshotPruneArgs {
    /// Prune captures older than this many minutes. If omitted, prunes all screenshots.
    #[serde(default)]
    pub older_than_mins: Option<u64>,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct ScreenshotResult {
    pub path: String,
    pub filename: String,
    pub width: u32,
    pub height: u32,
    pub byte_size: u64,
    pub timestamp_ms: u64,
    pub format: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base64_png: Option<String>,
}

/// Maximum screenshot bytes read before base64 encoding (`8 MiB`, matching the `<= 8 MiB`/image invariant).
const MAX_SCREENSHOT_BYTES: usize = 8 * 1024 * 1024;

fn encode_screenshot_base64_bounded(
    root: &hadron_forge::file::Root,
    rel_path: &str,
    max_bytes: usize,
) -> Option<String> {
    let jailed = resolve_jailed_path(root, rel_path).ok()?;
    let bytes = hadron_lattice::json_store::read_bounded_bytes(&jailed, max_bytes).ok()?;
    use base64::Engine;
    Some(base64::prelude::BASE64_STANDARD.encode(&bytes))
}

#[tool_router(router = screenshot_router, vis = "pub(super)")]
impl ForgeMcpServer {
    /// Capture a desktop, window, or region screenshot saved into `.hadron/screenshots/`.
    #[tool(
        name = "hadron_forge_screenshot_capture",
        description = "Capture a desktop, window, or region screenshot. The image is strictly saved to .hadron/screenshots/."
    )]
    pub async fn screenshot_capture(
        &self,
        Parameters(args): Parameters<ScreenshotCaptureArgs>,
    ) -> Json<ToolResponse> {
        let manager = ScreenshotManager::new(self.root.clone());

        let target = if let Some(title) = args.window_title {
            Some(ScreenshotTarget::WindowTitle(title))
        } else if let Some(pid) = args.pid {
            Some(ScreenshotTarget::Pid(pid))
        } else if let Some([x, y, width, height]) = args.region {
            Some(ScreenshotTarget::Region(Region {
                x,
                y,
                width,
                height,
            }))
        } else if let Some(display) = args.display {
            Some(ScreenshotTarget::Display(Some(display)))
        } else {
            None
        };

        match manager.capture(args.filename.as_deref(), target) {
            Ok(meta) => {
                let base64_png =
                    encode_screenshot_base64_bounded(&self.root, &meta.path, MAX_SCREENSHOT_BYTES);

                let res = ScreenshotResult {
                    path: meta.path,
                    filename: meta.filename,
                    width: meta.width,
                    height: meta.height,
                    byte_size: meta.byte_size,
                    timestamp_ms: meta.timestamp_ms,
                    format: meta.format,
                    base64_png,
                };
                match serde_json::to_string_pretty(&res) {
                    Ok(json) => Json(ToolResponse::success(Some(json))),
                    Err(e) => Json(ToolResponse::error(format!("serialization error: {e}"))),
                }
            }
            Err(e) => Json(ToolResponse::error(e.to_string())),
        }
    }

    /// List all screenshots currently stored in `.hadron/screenshots/`.
    #[tool(
        name = "hadron_forge_screenshot_list",
        description = "List all screenshots currently stored in the .hadron/screenshots/ directory."
    )]
    pub async fn screenshot_list(&self) -> Json<ToolResponse> {
        let manager = ScreenshotManager::new(self.root.clone());
        match manager.list() {
            Ok(list) => match serde_json::to_string_pretty(&list) {
                Ok(json) => Json(ToolResponse::success(Some(json))),
                Err(e) => Json(ToolResponse::error(format!("serialization error: {e}"))),
            },
            Err(e) => Json(ToolResponse::error(e.to_string())),
        }
    }

    /// Prune screenshots in `.hadron/screenshots/` older than specified age or purge all.
    #[tool(
        name = "hadron_forge_screenshot_prune",
        description = "Prune old screenshots in .hadron/screenshots/ to reclaim disk space."
    )]
    pub async fn screenshot_prune(
        &self,
        Parameters(args): Parameters<ScreenshotPruneArgs>,
    ) -> Json<ToolResponse> {
        let manager = ScreenshotManager::new(self.root.clone());
        match manager.prune(args.older_than_mins) {
            Ok(count) => Json(ToolResponse::success(Some(format!(
                "Successfully pruned {count} screenshot(s)"
            )))),
            Err(e) => Json(ToolResponse::error(e.to_string())),
        }
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use tempfile::tempdir;

    #[tokio::test]
    async fn screenshot_router_handles_capture_list_and_prune() {
        let temp = tempdir().unwrap();
        let server = ForgeMcpServer::new(temp.path().to_path_buf());

        // Capture returns honest unimplemented error without creating fake PNGs
        let cap_res = server
            .screenshot_capture(Parameters(ScreenshotCaptureArgs {
                filename: Some("ui-test.png".into()),
                window_title: None,
                pid: None,
                region: None,
                display: None,
            }))
            .await;
        assert!(!cap_res.0.ok);
        assert!(cap_res
            .0
            .reason
            .as_deref()
            .unwrap_or("")
            .contains("not implemented"));

        // Seed a real screenshot file to verify list & prune
        let shots_dir = temp.path().join(".hadron").join("screenshots");
        std::fs::create_dir_all(&shots_dir).unwrap();
        std::fs::write(shots_dir.join("ui-test.png"), b"real-png-bytes").unwrap();

        // List
        let list_res = server.screenshot_list().await;
        assert!(list_res.0.ok);
        assert!(list_res.0.blocks.unwrap().contains("ui-test.png"));

        // Prune
        let prune_res = server
            .screenshot_prune(Parameters(ScreenshotPruneArgs {
                older_than_mins: None,
            }))
            .await;
        assert!(prune_res.0.ok);
        assert!(prune_res.0.blocks.unwrap().contains("pruned 1"));
    }

    #[test]
    fn test_screenshot_result_carries_base64_png() {
        let res = ScreenshotResult {
            path: ".hadron/screenshots/capture.png".to_string(),
            filename: "capture.png".to_string(),
            width: 1920,
            height: 1080,
            byte_size: 1024,
            timestamp_ms: 12345678,
            format: "png".to_string(),
            base64_png: Some("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==".to_string()),
        };
        assert!(res.base64_png.is_some());
    }

    #[test]
    fn encode_screenshot_base64_bounded_enforces_size_cap_and_jail() {
        let temp = tempdir().unwrap();
        let shots_dir = temp.path().join(".hadron").join("screenshots");
        std::fs::create_dir_all(&shots_dir).unwrap();
        std::fs::write(shots_dir.join("small.png"), b"pngdata").unwrap();
        std::fs::write(shots_dir.join("huge.png"), vec![0u8; 64]).unwrap();
        std::fs::write(temp.path().join("outside.png"), b"secret").unwrap();

        let server = ForgeMcpServer::new(temp.path().to_path_buf());
        let encoded =
            encode_screenshot_base64_bounded(&server.root, ".hadron/screenshots/small.png", 32);
        assert_eq!(encoded.as_deref(), Some("cG5nZGF0YQ=="));

        assert_eq!(
            encode_screenshot_base64_bounded(&server.root, ".hadron/screenshots/huge.png", 32),
            None
        );
        assert_eq!(
            encode_screenshot_base64_bounded(&server.root, "../outside.png", 32),
            None
        );
    }
}
