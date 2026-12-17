//! Pre-flight merge gate MCP tool.

use super::{ForgeMcpServer, ToolResponse};
use rmcp::handler::server::wrapper::{Json, Parameters};
use rmcp::schemars::JsonSchema;
use rmcp::{tool, tool_router};
use serde::Deserialize;

#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct PreflightGateArgs {
    /// Base branch to check against (defaults to the repository default branch)
    pub base: Option<String>,
    /// When true, runs `cargo check` instead of full `cargo test`
    pub check_only: Option<bool>,
    /// When true, forces `--workspace` instead of affected-crate scoping (defaults to false)
    #[serde(default)]
    pub full_workspace: Option<bool>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct AcceptanceGateArgs {
    /// Base branch to check against (defaults to the repository default branch)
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

#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct AuditDiffArgs {
    /// Base branch or ref to diff against via `<base>...HEAD` (defaults to the repository default branch).
    #[serde(default)]
    pub base: Option<String>,
    /// Include uncommitted working-tree changes (`git diff HEAD --` and untracked non-ignored files) in addition to `<base>...HEAD` (defaults to true unless `staged` is true).
    #[serde(default)]
    pub include_working_tree: Option<bool>,
    /// Audit index-staged changes (`git diff --cached --`) instead of `<base>...HEAD` and working-tree changes (defaults to false).
    #[serde(default)]
    pub staged: Option<bool>,
    /// Audit a single commit (`git show --format= --patch --first-parent <rev> --`) instead of branch, staged, or working-tree changes.
    #[serde(default)]
    pub commit: Option<String>,
    /// Treat non-blocking warnings as audit failure (`ok: false`) while preserving `warnings` in JSON output (defaults to false).
    #[serde(default)]
    pub strict: Option<bool>,
    /// Run opt-in Rule 1 liveness analysis (`audit_diff_liveness`) against the workspace root to flag newly added `pub` items with no detected production caller as non-blocking warnings (or failure when `strict: true`, defaults to false).
    #[serde(default)]
    pub include_liveness: Option<bool>,
}

#[derive(Debug, serde::Serialize)]
struct AuditDiffWarning {
    rule_name: String,
    file_path: String,
    line_number: usize,
    snippet: String,
}

#[derive(Debug, serde::Serialize)]
struct AuditDiffReport {
    ok: bool,
    base: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    commit: Option<String>,
    include_working_tree: bool,
    staged: bool,
    strict: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    liveness: Option<hadron_gatekeeper::LivenessReport>,
    diff_bytes: usize,
    summary: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    findings: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    warnings: Vec<AuditDiffWarning>,
}

fn run_audit_diff(
    root: &hadron_forge::file::Root,
    args: &AuditDiffArgs,
) -> Result<AuditDiffReport, String> {
    let staged = args.staged.unwrap_or(false);
    let strict = args.strict.unwrap_or(false);
    let include_liveness = args.include_liveness.unwrap_or(false);
    let commit_rev = args.commit.as_deref().map(str::trim);
    if let Some(rev) = commit_rev {
        if args.base.is_some() {
            return Err("`commit` cannot be combined with `base`".to_string());
        }
        if staged {
            return Err("`commit` cannot be combined with `staged: true`".to_string());
        }
        if args.include_working_tree == Some(true) {
            return Err("`commit` cannot be combined with `include_working_tree: true`".to_string());
        }
        if !hadron_gatekeeper::is_safe_git_ref(rev) || !hadron_forge::exec::arg_is_jailed(rev) {
            return Err(format!("commit {rev:?} is not a safe git ref"));
        }
    }
    if staged {
        if args.base.is_some() {
            return Err("`staged: true` cannot be combined with `base`".to_string());
        }
        if args.include_working_tree == Some(true) {
            return Err(
                "`staged: true` cannot be combined with `include_working_tree: true`".to_string(),
            );
        }
    }
    let include_working_tree = if staged || commit_rev.is_some() {
        false
    } else {
        args.include_working_tree.unwrap_or(true)
    };

    let cwd = hadron_lattice::sys::paths::canonicalize(root.path())
        .map_err(|e| format!("failed to resolve worktree root: {e}"))?;

    use hadron_forge::git::{collect_branch_with_working_tree_diff, collect_scoped_diff, DiffScope};
    let scoped = |scope: DiffScope| collect_scoped_diff(&cwd, &scope).map_err(|e| e.to_string());

    let (base_branch, diff) = if let Some(rev) = commit_rev {
        (rev.to_string(), scoped(DiffScope::Commit { rev: rev.to_string() })?)
    } else if staged {
        ("--cached".to_string(), scoped(DiffScope::Staged)?)
    } else {
        if let Some(raw_base) = args.base.as_deref() {
            let trimmed = raw_base.trim();
            let range = format!("{trimmed}...HEAD");
            if !hadron_gatekeeper::is_safe_git_ref(trimmed)
                || !hadron_forge::exec::arg_is_jailed(&range)
            {
                return Err(format!("base {trimmed:?} is not a safe git ref"));
            }
        }

        let has_head = hadron_forge::git::repo_has_head(&cwd).map_err(|e| e.to_string())?;
        let base_branch = match args.base.as_deref() {
            Some(b) => b.trim().to_string(),
            None => hadron_forge::peers::detect_default_branch(&cwd),
        };
        let range = format!("{base_branch}...HEAD");
        if !hadron_gatekeeper::is_safe_git_ref(&base_branch)
            || !hadron_forge::exec::arg_is_jailed(&range)
        {
            return Err(format!("base {base_branch:?} is not a safe git ref"));
        }

        // Branch + working tree stays two audited segments: netting them into one
        // merge-base diff would hide a committed secret that was later deleted uncommitted.
        let diff = match (has_head, include_working_tree) {
            (true, true) => collect_branch_with_working_tree_diff(&cwd, &base_branch)
                .map_err(|e| e.to_string())?,
            (true, false) => scoped(DiffScope::Branch { base: base_branch.clone() })?,
            (false, true) if args.base.is_none() => scoped(DiffScope::WorkingTree)?,
            (false, _) => {
                return Err(
                    "repository has an unborn HEAD; omit `base` with `include_working_tree: true` or use `staged: true`"
                        .to_string(),
                );
            }
        };
        (base_branch, diff)
    };

    let diff_bytes = diff.len();
    match hadron_gatekeeper::audit_diff_report_for_repo(&cwd, &diff, "Audit diff") {
        Ok(mut report) => {
            if include_liveness {
                report.liveness = Some(hadron_gatekeeper::liveness::audit_diff_liveness(
                    &cwd,
                    &diff,
                    Some(&hadron_forge::ast_symbols::ast_reference_lines),
                ));
            }
            report
                .warnings
                .extend(hadron_gatekeeper::nucleus_health_warnings_for_repo(&cwd));
            let warnings: Vec<AuditDiffWarning> = report
                .warnings
                .iter()
                .map(|w| AuditDiffWarning {
                    rule_name: w.rule_name.clone(),
                    file_path: w.file_path.clone(),
                    line_number: w.line_number,
                    snippet: w.snippet.clone(),
                })
                .collect();
            let liveness_lines = report.format_liveness_warnings();
            let total_warnings = report.total_warning_count();
            if let Some(findings) = report.rejection("Audit diff") {
                let summary = if total_warnings == 0 {
                    "Diff audit FAILED: blocking findings detected".to_string()
                } else {
                    format!(
                        "Diff audit FAILED: blocking findings detected ({total_warnings} warning(s))"
                    )
                };
                Ok(AuditDiffReport {
                    ok: false,
                    base: base_branch,
                    commit: commit_rev.map(str::to_string),
                    include_working_tree,
                    staged,
                    strict,
                    liveness: report.liveness,
                    diff_bytes,
                    summary,
                    findings: Some(findings),
                    warnings,
                })
            } else if strict && total_warnings > 0 {
                let mut strict_notes = Vec::new();
                if !warnings.is_empty() {
                    let lines: Vec<String> = warnings
                        .iter()
                        .map(|w| {
                            format!(
                                "- Rule `{}` in `{}:{}`: {}",
                                w.rule_name, w.file_path, w.line_number, w.snippet
                            )
                        })
                        .collect();
                    strict_notes.push(format!("ProjectRule warnings:\n{}", lines.join("\n")));
                }
                if !liveness_lines.is_empty() {
                    strict_notes.push(format!(
                        "Rule 1 Liveness warnings:\n{}",
                        liveness_lines.join("\n")
                    ));
                }
                if !report.red_team.findings.is_empty() {
                    strict_notes.push(report.red_team.to_markdown().trim().to_string());
                }
                Ok(AuditDiffReport {
                    ok: false,
                    base: base_branch,
                    commit: commit_rev.map(str::to_string),
                    include_working_tree,
                    staged,
                    strict,
                    liveness: report.liveness,
                    diff_bytes,
                    summary: format!(
                        "Diff audit FAILED under strict mode: {total_warnings} warning(s) present"
                    ),
                    findings: Some(strict_notes.join("\n\n")),
                    warnings,
                })
            } else {
                let summary = if diff.trim().is_empty() && total_warnings == 0 {
                    "Diff audit passed: no changes to audit".to_string()
                } else if total_warnings == 0 {
                    "Diff audit passed: 0 blocking findings, 0 warnings".to_string()
                } else {
                    format!("Diff audit passed with {total_warnings} warning(s)")
                };
                Ok(AuditDiffReport {
                    ok: true,
                    base: base_branch,
                    commit: commit_rev.map(str::to_string),
                    include_working_tree,
                    staged,
                    strict,
                    liveness: report.liveness,
                    diff_bytes,
                    summary,
                    findings: None,
                    warnings,
                })
            }
        }
        Err(findings) => Ok(AuditDiffReport {
            ok: false,
            base: base_branch,
            commit: commit_rev.map(str::to_string),
            include_working_tree,
            staged,
            strict,
            liveness: None,
            diff_bytes,
            summary: "Diff audit FAILED: blocking findings detected".to_string(),
            findings: Some(findings),
            warnings: Vec::new(),
        }),
    }
}

#[tool_router(router = gate_router, vis = "pub(super)")]
impl ForgeMcpServer {
    #[tool(
        name = "hadron_forge_preflight_gate",
        description = "Run pre-flight merge gate verification (rebase conflict check, affected-crate or full-workspace entrypoint touching, and cargo check/test execution)"
    )]
    pub async fn preflight_gate(&self, Parameters(args): Parameters<PreflightGateArgs>) -> Json<ToolResponse> {
        let root = self.root.clone();
        let base = args.base;
        let check_only = args.check_only.unwrap_or(false);
        let full_workspace = args.full_workspace;

        // Run preflight gate on worker thread since cargo test is blocking
        let res = tokio::task::spawn_blocking(move || {
            hadron_forge::gate::run_preflight_gate_with_scope(
                &root,
                base.as_deref(),
                check_only,
                full_workspace,
            )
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

    #[tool(
        name = "hadron_forge_audit_diff",
        description = "Run fast zero-cargo RedTeamAuditor, InvariantLinter, and .hadron/rules.json diff audit over `<base>...HEAD` + working-tree (including untracked non-ignored files), `--staged` (`git diff --cached`), or a single `commit` (`git show`), with optional `include_liveness` Rule 1 check and `strict` warning enforcement"
    )]
    pub async fn audit_diff(&self, Parameters(args): Parameters<AuditDiffArgs>) -> Json<ToolResponse> {
        let root = self.root.clone();

        let res = tokio::task::spawn_blocking(move || run_audit_diff(&root, &args)).await;

        match res {
            Ok(Ok(report)) => {
                let json =
                    serde_json::to_string_pretty(&report).unwrap_or_else(|_| report.summary.clone());
                if report.ok {
                    Json(ToolResponse::success(Some(json)))
                } else {
                    let mut resp = ToolResponse::error(report.summary);
                    resp.blocks = Some(json);
                    Json(resp)
                }
            }
            Ok(Err(e)) => Json(ToolResponse::error(e)),
            Err(e) => Json(ToolResponse::error(format!("Diff audit task failed: {e}"))),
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
                ..Default::default()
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

    #[tokio::test]
    async fn audit_diff_tool_is_registered_in_default_profile_and_rejects_unsafe_refs() {
        let dir = fixture_repo();
        let server = ForgeMcpServer::new(dir.path());
        assert!(server.tool_router.has_route("hadron_forge_audit_diff"));

        for bad_ref in ["--output=/tmp/evil", "main..HEAD", "HEAD:src/lib.rs", ""] {
            let res = server
                .audit_diff(Parameters(AuditDiffArgs {
                    base: Some(bad_ref.to_string()),
                    include_working_tree: Some(true),
                    ..Default::default()
                }))
                .await;
            assert!(!res.0.ok, "unsafe ref {bad_ref:?} must be rejected");
            assert!(
                res.0.reason.as_deref().unwrap_or("").contains("not a safe git ref"),
                "unexpected reason for {bad_ref:?}: {:?}",
                res.0.reason
            );
        }
    }

    #[tokio::test]
    async fn audit_diff_tool_audits_clean_and_violating_diffs_without_cargo() {
        let dir = fixture_repo();
        let server = ForgeMcpServer::new(dir.path());

        let clean = server
            .audit_diff(Parameters(AuditDiffArgs::default()))
            .await;
        assert!(clean.0.ok, "clean repo should pass: {:?}", clean.0.reason);

        std::fs::write(
            dir.path().join("src/lib.rs"),
            "pub fn bad(m: &std::sync::Mutex<i32>) -> i32 { *m.lock().unwrap() }\n",
        )
        .unwrap();
        let dirty_fail = server
            .audit_diff(Parameters(AuditDiffArgs {
                base: Some("main".to_string()),
                include_working_tree: Some(true),
                ..Default::default()
            }))
            .await;
        assert!(!dirty_fail.0.ok, "lock().unwrap() in working tree must be rejected");
        let blocks = dirty_fail.0.blocks.as_deref().unwrap_or("");
        assert!(blocks.contains("InvariantLinter"), "expected InvariantLinter finding: {blocks}");

        let committed_only = server
            .audit_diff(Parameters(AuditDiffArgs {
                base: Some("main".to_string()),
                include_working_tree: Some(false),
                ..Default::default()
            }))
            .await;
        assert!(
            committed_only.0.ok,
            "committed-only audit should pass when violation is only in working tree: {:?}",
            committed_only.0.blocks
        );
    }

    #[tokio::test]
    async fn audit_diff_tool_preserves_warnings_alongside_blocking_rejection() {
        use hadron_lattice::gate_rules::{
            save_project_rules, ProjectGateRule, ProjectRulesFile, RuleSeverity, RULES_SCHEMA_VERSION,
        };

        let dir = fixture_repo();
        save_project_rules(
            dir.path(),
            &ProjectRulesFile {
                schema_version: RULES_SCHEMA_VERSION,
                rules: vec![
                    ProjectGateRule {
                        id: "warn-fixme".into(),
                        name: "Flag FIXME".into(),
                        enabled: true,
                        pattern: r"\bFIXME\b".into(),
                        path_globs: vec!["**/*.rs".into()],
                        exclude_globs: vec![],
                        skip_tests: true,
                        severity: RuleSeverity::Warn,
                        message: "Track FIXME".into(),
                    },
                    ProjectGateRule {
                        id: "block-todo".into(),
                        name: "No todo!".into(),
                        enabled: true,
                        pattern: r"\btodo!\(".into(),
                        path_globs: vec!["**/*.rs".into()],
                        exclude_globs: vec![],
                        skip_tests: true,
                        severity: RuleSeverity::Block,
                        message: "Finish implementation".into(),
                    },
                ],
            },
        )
        .unwrap();

        std::fs::write(
            dir.path().join("src/lib.rs"),
            "// FIXME: track follow-up\npub fn add(a: i32, b: i32) -> i32 { todo!() }\n",
        )
        .unwrap();

        let server = ForgeMcpServer::new(dir.path());
        let res = server
            .audit_diff(Parameters(AuditDiffArgs {
                base: Some("main".to_string()),
                include_working_tree: Some(true),
                ..Default::default()
            }))
            .await;

        assert!(!res.0.ok, "blocking rule must fail audit_diff");
        let body = res.0.blocks.as_deref().unwrap_or("");
        let parsed: serde_json::Value = serde_json::from_str(body).expect("valid AuditDiffReport JSON");
        assert_eq!(parsed["ok"], serde_json::json!(false));
        assert!(
            parsed["findings"].as_str().unwrap_or("").contains("No todo!"),
            "expected blocking finding in findings: {parsed}"
        );
        let warnings = parsed["warnings"].as_array().expect("warnings array must survive rejection");
        assert_eq!(warnings.len(), 1, "expected 1 warning alongside rejection: {parsed}");
        assert_eq!(warnings[0]["rule_name"], serde_json::json!("Flag FIXME"));
    }

    #[tokio::test]
    async fn audit_diff_tool_detects_non_main_default_branch_when_base_omitted() {
        let dir = fixture_repo();
        let run = |args: &[&str]| {
            let status = Command::new("git")
                .args(args)
                .current_dir(dir.path())
                .status()
                .unwrap();
            assert!(status.success(), "git {args:?} failed");
        };
        run(&["branch", "-M", "main", "master"]);
        run(&["checkout", "-q", "-b", "feat/check-master"]);
        std::fs::write(
            dir.path().join("src/lib.rs"),
            "pub fn bad(m: &std::sync::Mutex<i32>) -> i32 { *m.lock().unwrap() }\n",
        )
        .unwrap();
        run(&["add", "src/lib.rs"]);
        run(&["commit", "-q", "-m", "commit violating lock unwrap"]);

        let server = ForgeMcpServer::new(dir.path());
        let res = server
            .audit_diff(Parameters(AuditDiffArgs {
                base: None,
                include_working_tree: Some(false),
                ..Default::default()
            }))
            .await;

        assert!(!res.0.ok, "committed violation against master must be rejected");
        let body = res.0.blocks.as_deref().unwrap_or("");
        let parsed: serde_json::Value = serde_json::from_str(body).expect("valid AuditDiffReport JSON");
        assert_eq!(parsed["base"], serde_json::json!("master"));
        assert!(
            parsed["findings"].as_str().unwrap_or("").contains("InvariantLinter"),
            "expected InvariantLinter finding: {parsed}"
        );
    }

    #[tokio::test]
    async fn audit_diff_tool_rejects_conflicting_scope_flags_and_supports_staged_and_strict() {
        use hadron_lattice::gate_rules::{
            save_project_rules, ProjectGateRule, ProjectRulesFile, RuleSeverity, RULES_SCHEMA_VERSION,
        };

        let dir = fixture_repo();
        let run = |args: &[&str]| {
            let status = Command::new("git")
                .args(args)
                .current_dir(dir.path())
                .status()
                .unwrap();
            assert!(status.success(), "git {args:?} failed");
        };
        let server = ForgeMcpServer::new(dir.path());

        // Conflicting scope flags must fail cleanly.
        let staged_and_wt = server
            .audit_diff(Parameters(AuditDiffArgs {
                staged: Some(true),
                include_working_tree: Some(true),
                ..Default::default()
            }))
            .await;
        assert!(!staged_and_wt.0.ok);
        assert!(
            staged_and_wt
                .0
                .reason
                .as_deref()
                .unwrap_or("")
                .contains("cannot be combined"),
            "{:?}",
            staged_and_wt.0.reason
        );

        let staged_and_base = server
            .audit_diff(Parameters(AuditDiffArgs {
                staged: Some(true),
                base: Some("main".to_string()),
                ..Default::default()
            }))
            .await;
        assert!(!staged_and_base.0.ok);
        assert!(
            staged_and_base
                .0
                .reason
                .as_deref()
                .unwrap_or("")
                .contains("cannot be combined"),
            "{:?}",
            staged_and_base.0.reason
        );

        save_project_rules(
            dir.path(),
            &ProjectRulesFile {
                schema_version: RULES_SCHEMA_VERSION,
                rules: vec![ProjectGateRule {
                    id: "warn-fixme".into(),
                    name: "Flag FIXME".into(),
                    enabled: true,
                    pattern: r"\bFIXME\b".into(),
                    path_globs: vec!["**/*.rs".into()],
                    exclude_globs: vec![],
                    skip_tests: true,
                    severity: RuleSeverity::Warn,
                    message: "Track FIXME".into(),
                }],
            },
        )
        .unwrap();

        // Stage a warning-only file, while keeping an unstaged blocking violation in working tree.
        std::fs::write(
            dir.path().join("src/staged_ok.rs"),
            "// FIXME: follow-up\npub fn staged_ok() -> u8 { 1 }\n",
        )
        .unwrap();
        run(&["add", "src/staged_ok.rs"]);
        std::fs::write(
            dir.path().join("src/lib.rs"),
            "pub fn bad(m: &std::sync::Mutex<i32>) -> i32 { *m.lock().unwrap() }\n",
        )
        .unwrap();

        // `staged: true` + `strict: false` ignores unstaged working-tree violation and passes with warning.
        let staged_lenient = server
            .audit_diff(Parameters(AuditDiffArgs {
                staged: Some(true),
                strict: Some(false),
                ..Default::default()
            }))
            .await;
        assert!(staged_lenient.0.ok, "staged lenient should pass: {:?}", staged_lenient.0);
        let lenient_json: serde_json::Value =
            serde_json::from_str(staged_lenient.0.blocks.as_deref().unwrap()).unwrap();
        assert_eq!(lenient_json["ok"], true);
        assert_eq!(lenient_json["staged"], true);
        assert_eq!(lenient_json["strict"], false);
        assert_eq!(lenient_json["warnings"][0]["rule_name"], "Flag FIXME");

        // `staged: true` + `strict: true` fails on the warning while preserving `warnings`.
        let staged_strict = server
            .audit_diff(Parameters(AuditDiffArgs {
                staged: Some(true),
                strict: Some(true),
                ..Default::default()
            }))
            .await;
        assert!(!staged_strict.0.ok, "staged strict must fail on warning");
        let strict_json: serde_json::Value =
            serde_json::from_str(staged_strict.0.blocks.as_deref().unwrap()).unwrap();
        assert_eq!(strict_json["ok"], false);
        assert_eq!(strict_json["staged"], true);
        assert_eq!(strict_json["strict"], true);
        assert_eq!(strict_json["warnings"][0]["rule_name"], "Flag FIXME");
        assert!(
            strict_json["findings"]
                .as_str()
                .unwrap_or("")
                .contains("Flag FIXME"),
            "{strict_json}"
        );
    }

    #[tokio::test]
    async fn audit_diff_tool_audits_untracked_files_and_unborn_head() {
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
        std::fs::write(dir.path().join(".gitignore"), ".hadron/\nignored.rs\n").unwrap();

        let server = ForgeMcpServer::new(dir.path());
        let fake_secret = concat!("sk-", "ant-unbornuntracked1234567890ab");

        // Ignored file must not trigger even on unborn HEAD.
        std::fs::write(
            dir.path().join("ignored.rs"),
            format!("pub const IGNORED: &str = \"{fake_secret}\";\n"),
        )
        .unwrap();
        let clean_unborn = server
            .audit_diff(Parameters(AuditDiffArgs::default()))
            .await;
        assert!(clean_unborn.0.ok, "ignored file on unborn HEAD must pass: {:?}", clean_unborn.0);

        // Staged file on unborn HEAD is audited cleanly by `staged: true`.
        std::fs::write(dir.path().join("init.rs"), "pub fn init() -> u8 { 1 }\n").unwrap();
        run(&["add", "init.rs"]);
        let staged_unborn = server
            .audit_diff(Parameters(AuditDiffArgs {
                staged: Some(true),
                ..Default::default()
            }))
            .await;
        assert!(staged_unborn.0.ok, "staged unborn HEAD must pass: {:?}", staged_unborn.0);

        // Unborn HEAD rejects committed-only diff (`include_working_tree: false`) fail-closed.
        let unborn_no_wt = server
            .audit_diff(Parameters(AuditDiffArgs {
                include_working_tree: Some(false),
                ..Default::default()
            }))
            .await;
        assert!(!unborn_no_wt.0.ok);

        // Untracked non-ignored secret on unborn HEAD must be caught.
        std::fs::write(
            dir.path().join("leak.rs"),
            format!("pub const LEAK: &str = \"{fake_secret}\";\n"),
        )
        .unwrap();
        let untracked_fail = server
            .audit_diff(Parameters(AuditDiffArgs::default()))
            .await;
        assert!(!untracked_fail.0.ok, "untracked secret on unborn HEAD must fail");
        let parsed: serde_json::Value =
            serde_json::from_str(untracked_fail.0.blocks.as_deref().unwrap()).unwrap();
        assert!(
            parsed["findings"]
                .as_str()
                .unwrap_or("")
                .contains("RedTeamAuditor"),
            "{parsed}"
        );
    }

    #[tokio::test]
    async fn audit_diff_tool_audits_single_commit_and_rejects_unsafe_or_conflicting_commit() {
        let dir = fixture_repo();
        let run = |args: &[&str]| {
            let status = Command::new("git")
                .args(args)
                .current_dir(dir.path())
                .status()
                .unwrap();
            assert!(status.success(), "git {args:?} failed");
        };
        let git_out = |args: &[&str]| -> String {
            let out = Command::new("git")
                .args(args)
                .current_dir(dir.path())
                .output()
                .unwrap();
            assert!(out.status.success(), "git {args:?} failed");
            String::from_utf8_lossy(&out.stdout).trim().to_string()
        };

        let fake_secret = concat!("sk-", "ant-mcpcommitsecret1234567890ab");
        std::fs::write(
            dir.path().join("src/secret.rs"),
            format!("pub const K: &str = \"{fake_secret}\";\n"),
        )
        .unwrap();
        run(&["add", "src/secret.rs"]);
        run(&["commit", "-q", "-m", "secret commit"]);
        let bad_sha = git_out(&["rev-parse", "HEAD"]);

        std::fs::write(dir.path().join("src/clean.rs"), "pub fn ok() -> u8 { 1 }\n").unwrap();
        run(&["add", "src/clean.rs"]);
        run(&["commit", "-q", "-m", "clean commit"]);
        let clean_sha = git_out(&["rev-parse", "HEAD"]);

        let server = ForgeMcpServer::new(dir.path());

        for bad_rev in ["--output=/tmp/evil", "HEAD..main", "HEAD:src/lib.rs", ""] {
            let res = server
                .audit_diff(Parameters(AuditDiffArgs {
                    commit: Some(bad_rev.to_string()),
                    ..Default::default()
                }))
                .await;
            assert!(!res.0.ok, "unsafe commit ref {bad_rev:?} must be rejected");
            assert!(
                res.0.reason.as_deref().unwrap_or("").contains("not a safe git ref"),
                "{:?}",
                res.0.reason
            );
        }

        for conflict in [
            AuditDiffArgs {
                commit: Some(clean_sha.clone()),
                base: Some("main".to_string()),
                ..Default::default()
            },
            AuditDiffArgs {
                commit: Some(clean_sha.clone()),
                staged: Some(true),
                ..Default::default()
            },
            AuditDiffArgs {
                commit: Some(clean_sha.clone()),
                include_working_tree: Some(true),
                ..Default::default()
            },
        ] {
            let res = server.audit_diff(Parameters(conflict)).await;
            assert!(!res.0.ok);
            assert!(
                res.0.reason.as_deref().unwrap_or("").contains("cannot be combined"),
                "{:?}",
                res.0.reason
            );
        }

        let clean_res = server
            .audit_diff(Parameters(AuditDiffArgs {
                commit: Some(clean_sha.clone()),
                ..Default::default()
            }))
            .await;
        assert!(clean_res.0.ok, "clean commit must pass: {:?}", clean_res.0);
        let clean_json: serde_json::Value =
            serde_json::from_str(clean_res.0.blocks.as_deref().unwrap()).unwrap();
        assert_eq!(clean_json["commit"], clean_sha);
        assert_eq!(clean_json["include_working_tree"], false);

        let bad_res = server
            .audit_diff(Parameters(AuditDiffArgs {
                commit: Some(bad_sha.clone()),
                ..Default::default()
            }))
            .await;
        assert!(!bad_res.0.ok, "historical secret commit must fail");
        let bad_json: serde_json::Value =
            serde_json::from_str(bad_res.0.blocks.as_deref().unwrap()).unwrap();
        assert_eq!(bad_json["commit"], bad_sha);
        assert!(
            bad_json["findings"]
                .as_str()
                .unwrap_or("")
                .contains("RedTeamAuditor"),
            "{bad_json}"
        );

        let missing_res = server
            .audit_diff(Parameters(AuditDiffArgs {
                commit: Some("deadbeefdeadbeef".to_string()),
                ..Default::default()
            }))
            .await;
        assert!(!missing_res.0.ok, "unknown commit must fail closed");
    }

    #[tokio::test]
    async fn audit_diff_tool_supports_opt_in_include_liveness_and_strict() {
        let dir = fixture_repo();
        let run = |args: &[&str]| {
            let status = Command::new("git")
                .args(args)
                .current_dir(dir.path())
                .status()
                .unwrap();
            assert!(status.success(), "git {args:?} failed");
        };

        std::fs::write(
            dir.path().join("src/feature.rs"),
            "pub fn unwired_mcp() {}\npub fn wired_mcp() {}\n",
        )
        .unwrap();
        std::fs::write(
            dir.path().join("src/main.rs"),
            "fn main() { let _ = \"unwired_mcp\"; crate::feature::wired_mcp(); }\n",
        )
        .unwrap();
        run(&["add", "src/feature.rs", "src/main.rs"]);

        let server = ForgeMcpServer::new(dir.path());

        // Default-off omits `liveness`.
        let default_res = server
            .audit_diff(Parameters(AuditDiffArgs {
                staged: Some(true),
                ..Default::default()
            }))
            .await;
        assert!(default_res.0.ok);
        let default_json: serde_json::Value =
            serde_json::from_str(default_res.0.blocks.as_deref().unwrap()).unwrap();
        assert!(default_json.get("liveness").is_none(), "{default_json}");

        // Opt-in `include_liveness: true` warns cleanly without blocking.
        let liv_res = server
            .audit_diff(Parameters(AuditDiffArgs {
                staged: Some(true),
                include_liveness: Some(true),
                ..Default::default()
            }))
            .await;
        assert!(liv_res.0.ok, "liveness warning should pass non-strict: {:?}", liv_res.0);
        let liv_json: serde_json::Value =
            serde_json::from_str(liv_res.0.blocks.as_deref().unwrap()).unwrap();
        assert_eq!(liv_json["liveness"]["checked_symbols"], 2);
        assert_eq!(liv_json["liveness"]["unwired"][0]["symbol"], "unwired_mcp");
        assert!(
            liv_json["summary"].as_str().unwrap_or("").contains("1 warning(s)"),
            "{liv_json}"
        );

        // `include_liveness: true` + `strict: true` rejects with `ok: false`.
        let strict_res = server
            .audit_diff(Parameters(AuditDiffArgs {
                staged: Some(true),
                include_liveness: Some(true),
                strict: Some(true),
                ..Default::default()
            }))
            .await;
        assert!(!strict_res.0.ok, "strict mode must reject unwired liveness warning");
        let strict_json: serde_json::Value =
            serde_json::from_str(strict_res.0.blocks.as_deref().unwrap()).unwrap();
        assert!(
            strict_json["findings"]
                .as_str()
                .unwrap_or("")
                .contains("unwired_mcp"),
            "{strict_json}"
        );
    }

    #[tokio::test]
    async fn audit_diff_tool_branch_scope_uses_forge_ssot_and_keeps_committed_violations() {
        let dir = fixture_repo();
        let git = |args: &[&str]| {
            let status = Command::new("git").args(args).current_dir(dir.path()).status().unwrap();
            assert!(status.success(), "git {args:?} failed");
        };
        git(&["checkout", "-q", "-b", "feature"]);
        std::fs::write(
            dir.path().join("src/lib.rs"),
            "pub fn bad(m: &std::sync::Mutex<i32>) -> i32 { *m.lock().unwrap() }\n",
        )
        .unwrap();
        git(&["commit", "-q", "-am", "commit a violation"]);
        // Deleting it uncommitted does not remove it from the pushed history.
        std::fs::write(dir.path().join("src/lib.rs"), "pub fn add(a: i32, b: i32) -> i32 { a + b }\n").unwrap();

        let server = ForgeMcpServer::new(dir.path());
        let res = server
            .audit_diff(Parameters(AuditDiffArgs {
                base: Some("main".to_string()),
                include_working_tree: Some(true),
                ..Default::default()
            }))
            .await;
        assert!(!res.0.ok, "committed violation must still block: {:?}", res.0);
        let json: serde_json::Value = serde_json::from_str(res.0.blocks.as_deref().unwrap()).unwrap();
        let expected = hadron_forge::git::collect_branch_with_working_tree_diff(dir.path(), "main").unwrap();
        assert_eq!(json["diff_bytes"], expected.len(), "MCP diff must come from the forge SSOT");

        let committed_only = server
            .audit_diff(Parameters(AuditDiffArgs {
                base: Some("main".to_string()),
                include_working_tree: Some(false),
                ..Default::default()
            }))
            .await;
        assert!(!committed_only.0.ok, "{:?}", committed_only.0);
        let json: serde_json::Value =
            serde_json::from_str(committed_only.0.blocks.as_deref().unwrap()).unwrap();
        let branch = hadron_forge::git::collect_scoped_diff(
            dir.path(),
            &hadron_forge::git::DiffScope::Branch { base: "main".into() },
        )
        .unwrap();
        assert_eq!(json["diff_bytes"], branch.len());
    }

    #[tokio::test]
    async fn preflight_gate_tool_supports_affected_crate_scoping_and_full_workspace_override() {
        let dir = tempfile::tempdir().unwrap();
        let run = |args: &[&str]| {
            let status = Command::new("git").args(args).current_dir(dir.path()).status().unwrap();
            assert!(status.success(), "git {args:?} failed");
        };
        run(&["init", "-q"]);
        run(&["branch", "-M", "main"]);
        run(&["config", "user.email", "test@example.com"]);
        run(&["config", "user.name", "Test"]);
        std::fs::write(dir.path().join(".gitignore"), ".hadron/\ntarget/\n").unwrap();
        std::fs::write(
            dir.path().join("Cargo.toml"),
            "[workspace]\nresolver = \"2\"\nmembers = [\"crates/a\", \"crates/b\"]\n",
        )
        .unwrap();
        for (rel, pkg, test_body) in [
            ("crates/a", "mcp_ws_a", "assert_eq!(1, 2);"),
            ("crates/b", "mcp_ws_b", "assert_eq!(2, 2);"),
        ] {
            let p = dir.path().join(rel);
            std::fs::create_dir_all(p.join("src")).unwrap();
            std::fs::write(
                p.join("Cargo.toml"),
                format!("[package]\nname = \"{pkg}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n"),
            )
            .unwrap();
            std::fs::write(
                p.join("src/lib.rs"),
                format!("#[cfg(test)]\nmod tests {{ #[test] fn t() {{ {test_body} }} }}\n"),
            )
            .unwrap();
        }
        run(&["add", "."]);
        run(&["commit", "-q", "-m", "init"]);
        run(&["checkout", "-q", "-b", "feat/b-only"]);
        std::fs::write(
            dir.path().join("crates/b/src/lib.rs"),
            "pub fn b() -> u8 { 1 }\n#[cfg(test)]\nmod tests { #[test] fn t() { assert_eq!(super::b(), 1); } }\n",
        )
        .unwrap();
        run(&["add", "crates/b/src/lib.rs"]);
        run(&["commit", "-q", "-m", "edit b"]);

        let server = ForgeMcpServer::new(dir.path());
        let scoped = server
            .preflight_gate(Parameters(PreflightGateArgs {
                base: Some("main".to_string()),
                check_only: Some(false),
                full_workspace: Some(false),
            }))
            .await;
        assert!(scoped.0.ok, "scoped run on mcp_ws_b should pass: {:?}", scoped.0);
        let scoped_json: serde_json::Value =
            serde_json::from_str(scoped.0.blocks.as_deref().unwrap()).unwrap();
        assert_eq!(scoped_json["scoped_crates"], serde_json::json!(["mcp_ws_b"]));

        let full = server
            .preflight_gate(Parameters(PreflightGateArgs {
                base: Some("main".to_string()),
                check_only: Some(false),
                full_workspace: Some(true),
            }))
            .await;
        assert!(!full.0.ok, "full_workspace=true must run mcp_ws_a and fail");
    }

    #[tokio::test]
    async fn audit_diff_tool_surfaces_nucleus_integrity_warnings_and_honors_strict() {
        let dir = fixture_repo();
        let server = ForgeMcpServer::new(dir.path());

        // Absent .hadron/nucleus/ produces no warnings.
        let clean = server
            .audit_diff(Parameters(AuditDiffArgs::default()))
            .await;
        assert!(clean.0.ok);
        let clean_json: serde_json::Value =
            serde_json::from_str(clean.0.blocks.as_deref().unwrap()).unwrap();
        assert!(clean_json.get("warnings").is_none(), "{clean_json}");

        // Oversized features.md row surfaces as non-blocking warning and fails under strict: true.
        let nucleus = dir.path().join(".hadron").join("nucleus");
        std::fs::create_dir_all(nucleus.join("notes")).unwrap();
        let big = "x".repeat(hadron_gatekeeper::FEATURE_ROW_MAX_CHARS);
        std::fs::write(
            nucleus.join("features.md"),
            format!("| **Bloated** | {big} | Live | `src/lib.rs` |\n"),
        )
        .unwrap();

        let warned = server
            .audit_diff(Parameters(AuditDiffArgs::default()))
            .await;
        assert!(warned.0.ok, "nucleus warning must be non-blocking: {:?}", warned.0);
        let warned_json: serde_json::Value =
            serde_json::from_str(warned.0.blocks.as_deref().unwrap()).unwrap();
        assert_eq!(warned_json["warnings"][0]["rule_name"], "NucleusIntegrity");
        assert!(warned_json["summary"].as_str().unwrap_or("").contains("1 warning(s)"));

        let strict = server
            .audit_diff(Parameters(AuditDiffArgs {
                strict: Some(true),
                ..Default::default()
            }))
            .await;
        assert!(!strict.0.ok, "strict mode must reject nucleus warning");
        let strict_json: serde_json::Value =
            serde_json::from_str(strict.0.blocks.as_deref().unwrap()).unwrap();
        assert_eq!(strict_json["warnings"][0]["rule_name"], "NucleusIntegrity");
    }
}

