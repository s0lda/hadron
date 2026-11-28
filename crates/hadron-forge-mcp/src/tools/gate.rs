//! Pre-flight merge gate MCP tool.

use super::{ForgeMcpServer, ToolResponse};
use rmcp::handler::server::wrapper::{Json, Parameters};
use rmcp::schemars::JsonSchema;
use rmcp::{tool, tool_router};
use serde::Deserialize;

#[derive(Debug, Deserialize, JsonSchema)]
pub struct PreflightGateArgs {
    /// Base branch to check against (defaults to "main")
    pub base: Option<String>,
    /// When true, runs `cargo check` instead of full `cargo test`
    pub check_only: Option<bool>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct AcceptanceGateArgs {
    /// Base branch to check against (defaults to "main")
    pub base: Option<String>,
    /// When true, executes cargo workspace tests
    pub run_unit_tests: Option<bool>,
    /// When true, executes cargo workspace check
    pub run_lint_check: Option<bool>,
    /// Minimum count of screenshot files required in .hadron/screenshots/
    pub min_screenshots: Option<usize>,
    /// Custom shell commands to verify
    pub custom_commands: Option<Vec<String>>,
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct GateBaselineArgs {
    /// Optional commit SHA (full or >=7 char prefix) to look up. Omit to list recent cached baselines.
    #[serde(default)]
    pub commit_sha: Option<String>,
}

#[tool_router(router = gate_router, vis = "pub(super)")]
impl ForgeMcpServer {
    #[tool(
        name = "hadron_forge_preflight_gate",
        description = "Run pre-flight merge gate verification (rebase conflict check, touch entrypoints to avoid stale .rlib reuse, and execute workspace tests)"
    )]
    pub async fn preflight_gate(&self, Parameters(args): Parameters<PreflightGateArgs>) -> Json<ToolResponse> {
        let root = self.root.clone();
        let base = args.base;
        let check_only = args.check_only.unwrap_or(false);

        // Run preflight gate on worker thread since cargo test is blocking
        let res = tokio::task::spawn_blocking(move || {
            hadron_forge::gate::run_preflight_gate(&root, base.as_deref(), check_only)
        })
        .await;

        match res {
            Ok(Ok(report)) => {
                let json = serde_json::to_string_pretty(&report).unwrap_or_else(|_| report.summary.clone());
                if report.ok {
                    Json(ToolResponse::success(Some(json)))
                } else {
                    let mut resp = ToolResponse::error(report.summary);
                    resp.blocks = Some(json);
                    Json(resp)
                }
            }
            Ok(Err(e)) => Json(ToolResponse::error(e.to_string())),
            Err(e) => Json(ToolResponse::error(format!("Pre-flight gate execution task failed: {e}"))),
        }
    }

    #[tool(
        name = "hadron_forge_acceptance_gate",
        description = "Run multi-modal acceptance verification gate (preflight rebase, workspace tests, linter, screenshot validation, and custom commands)"
    )]
    pub async fn acceptance_gate(&self, Parameters(args): Parameters<AcceptanceGateArgs>) -> Json<ToolResponse> {
        let root = self.root.clone();
        let config = hadron_forge::gate::AcceptanceSuiteConfig {
            base: args.base,
            run_unit_tests: args.run_unit_tests.unwrap_or(true),
            run_lint_check: args.run_lint_check.unwrap_or(false),
            verify_process_lifecycle: None,
            verify_screenshots: args.min_screenshots.map(|min| hadron_forge::gate::ScreenshotVerificationCheck {
                min_count: min,
                check_dir: None,
            }),
            custom_commands: args.custom_commands.unwrap_or_default(),
        };

        let res = tokio::task::spawn_blocking(move || {
            hadron_forge::gate::run_acceptance_suite(&root, &config)
        })
        .await;

        match res {
            Ok(Ok(report)) => {
                let json = serde_json::to_string_pretty(&report).unwrap_or_else(|_| report.summary.clone());
                if report.ok {
                    Json(ToolResponse::success(Some(json)))
                } else {
                    let mut resp = ToolResponse::error(report.summary);
                    resp.blocks = Some(json);
                    Json(resp)
                }
            }
            Ok(Err(e)) => Json(ToolResponse::error(e.to_string())),
            Err(e) => Json(ToolResponse::error(format!("Acceptance gate task failed: {e}"))),
        }
    }

    #[tool(
        name = "hadron_forge_gate_baseline",
        description = "Read cached merge-gate baseline results from .hadron/gates/baseline.json (Rule 5 baseline without re-running the full suite when main HEAD is already cached)"
    )]
    pub async fn gate_baseline(
        &self,
        Parameters(args): Parameters<GateBaselineArgs>,
    ) -> Json<ToolResponse> {
        let hadron_dir = self.hadron_dir();
        if let Some(sha) = args.commit_sha.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            return match hadron_lattice::gate_baseline::lookup_gate_baseline(&hadron_dir, sha) {
                Ok(Some(entry)) => {
                    let line = hadron_lattice::gate_baseline::format_baseline_prompt_line(&entry);
                    let json = serde_json::to_string_pretty(&entry).unwrap_or_default();
                    Json(ToolResponse::success(Some(format!("{line}\n\n{json}"))))
                }
                Ok(None) => Json(ToolResponse::success(Some(format!(
                    "No cached gate baseline found for commit `{sha}`."
                )))),
                Err(e) => Json(ToolResponse::error(e)),
            };
        }

        match hadron_lattice::gate_baseline::load_baseline_cache(&hadron_dir) {
            Ok(cache) if cache.entries.is_empty() => Json(ToolResponse::success(Some(
                "No cached gate baselines recorded yet.".to_string(),
            ))),
            Ok(cache) => {
                let mut entries: Vec<_> = cache.entries.into_values().collect();
                entries.sort_by(|a, b| b.recorded_at_epoch_secs.cmp(&a.recorded_at_epoch_secs));
                let mut out = format!("Cached gate baselines ({}):\n", entries.len());
                for entry in entries {
                    out.push_str("- ");
                    out.push_str(&hadron_lattice::gate_baseline::format_baseline_prompt_line(&entry));
                    out.push('\n');
                }
                Json(ToolResponse::success(Some(out)))
            }
            Err(e) => Json(ToolResponse::error(e)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    fn fixture_repo() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let run = |args: &[&str]| {
            let status = Command::new("git")
                .args(args)
                .current_dir(dir.path())
                .status()
                .unwrap();
            assert!(status.success(), "git {args:?} failed");
        };
        run(&["init", "-q"]);
        run(&["branch", "-M", "main"]);
        run(&["config", "user.email", "test@example.com"]);
        run(&["config", "user.name", "Test"]);
        std::fs::write(dir.path().join(".gitignore"), ".hadron/\n").unwrap();
        std::fs::create_dir_all(dir.path().join("src")).unwrap();
        std::fs::write(dir.path().join("src/lib.rs"), "pub fn add(a: i32, b: i32) -> i32 { a + b }\n").unwrap();
        std::fs::write(dir.path().join("Cargo.toml"), "[package]\nname = \"fixture\"\nversion = \"0.1.0\"\nedition = \"2021\"\n").unwrap();
        run(&["add", "."]);
        run(&["commit", "-q", "-m", "initial commit"]);
        dir
    }

    #[tokio::test]
    async fn preflight_gate_tool_executes() {
        let dir = fixture_repo();
        let server = ForgeMcpServer::new(dir.path());
        let res = server
            .preflight_gate(Parameters(PreflightGateArgs {
                base: Some("main".to_string()),
                check_only: Some(true),
            }))
            .await;
        // In fixture repo, cargo check should succeed
        assert!(res.0.blocks.is_some());
    }

    #[tokio::test]
    async fn acceptance_gate_tool_executes() {
        let dir = fixture_repo();
        let server = ForgeMcpServer::new(dir.path());
        let res = server
            .acceptance_gate(Parameters(AcceptanceGateArgs {
                base: Some("main".to_string()),
                run_unit_tests: Some(false),
                run_lint_check: Some(false),
                min_screenshots: None,
                custom_commands: Some(vec!["git status".to_string()]),
            }))
            .await;
        assert!(res.0.blocks.is_some());
    }

    #[tokio::test]
    async fn gate_baseline_tool_reads_ssot_cache_by_sha_and_list() {
        let dir = fixture_repo();
        let server = ForgeMcpServer::new(dir.path());
        let empty = server
            .gate_baseline(Parameters(GateBaselineArgs::default()))
            .await;
        assert!(empty.0.ok);
        assert!(empty.0.blocks.as_deref().unwrap_or("").contains("No cached gate baselines"));

        let entry = hadron_lattice::gate_baseline::GateBaselineEntry {
            commit_sha: "abcdef1234567890".to_string(),
            branch: "main".to_string(),
            command: "cargo test --workspace".to_string(),
            passed: true,
            passed_count: Some(812),
            failed_count: Some(0),
            ignored_count: Some(3),
            pre_existing_failures: vec![],
            recorded_at_epoch_secs: 1_700_000_000,
            summary_tail: "test result: ok.".to_string(),
        };
        hadron_lattice::gate_baseline::record_gate_baseline(&server.hadron_dir(), entry).unwrap();

        let by_sha = server
            .gate_baseline(Parameters(GateBaselineArgs {
                commit_sha: Some("abcdef12".to_string()),
            }))
            .await;
        assert!(by_sha.0.ok);
        let text = by_sha.0.blocks.as_deref().unwrap_or("");
        assert!(text.contains("main@abcdef12: PASSED"), "{text}");
        assert!(text.contains("812 passed"), "{text}");

        let list = server
            .gate_baseline(Parameters(GateBaselineArgs::default()))
            .await;
        assert!(list.0.ok);
        assert!(
            list.0.blocks.as_deref().unwrap_or("").contains("Cached gate baselines (1)"),
            "{:?}",
            list.0.blocks
        );
    }
}

