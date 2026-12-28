//! Pre-flight merge gate verification tool.
//!
//! Replicates the daemon's merge gate checks within the worktree sandbox:
//! 1. Checks commits ahead of base branch and dirty worktree status.
//! 2. Performs rebase merge-tree conflict check against base.
//! 3. Runs fail-closed `RedTeamAuditor` and `InvariantLinter` audits on
//!    `git diff <base>...HEAD` before compiling or testing.
//! 4. Touches crate entrypoints (`src/lib.rs`, `src/main.rs`) to invalidate stale
//!    `.rlib` artifacts in the shared target directory.
//! 5. Executes cargo check or test within the jailed execution boundary.

use std::time::Duration;
use serde::{Deserialize, Serialize};

use crate::exec::{arg_is_jailed, build_exec_command, exec, run_bounded, Program, EXEC_DEADLINE};
use crate::file::{ForgeError, Root};

fn default_true() -> bool {
    true
}

/// Summary report emitted by the pre-flight merge gate runner.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GatePreflightReport {
    pub ok: bool,
    pub branch: String,
    pub base: String,
    pub commits_ahead: usize,
    pub is_dirty: bool,
    pub rebase_clean: bool,
    #[serde(default = "default_true")]
    pub audit_passed: bool,
    #[serde(default)]
    pub audit_findings: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub audit_warnings: Vec<String>,
    pub touched_entrypoints: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub scoped_crates: Vec<String>,
    pub test_passed: bool,
    pub summary: String,
    pub output_tail: String,
}

/// Configuration for the multi-modal acceptance verification suite.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AcceptanceSuiteConfig {
    pub base: Option<String>,
    pub run_unit_tests: bool,
    pub run_lint_check: bool,
    pub verify_process_lifecycle: Option<ProcessLifecycleCheck>,
    pub verify_screenshots: Option<ScreenshotVerificationCheck>,
    pub custom_commands: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProcessLifecycleCheck {
    pub command: String,
    pub args: Vec<String>,
    pub ready_match: String,
    pub timeout_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScreenshotVerificationCheck {
    pub min_count: usize,
    pub check_dir: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AcceptanceStageResult {
    pub stage_name: String,
    pub passed: bool,
    pub duration_ms: u64,
    pub details: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AcceptanceReport {
    pub ok: bool,
    pub total_stages: usize,
    pub passed_stages: usize,
    pub stages: Vec<AcceptanceStageResult>,
    pub summary: String,
}


fn touch_entrypoint_file(
    root_path: &std::path::Path,
    path: &std::path::Path,
    touched: &mut Vec<String>,
) -> Result<(), ForgeError> {
    let bytes = hadron_lattice::json_store::read_bounded_bytes(
        path,
        crate::file::MAX_FORGE_FILE_BYTES,
    )
    .map_err(|e| ForgeError::Io(e.to_string()))?;
    hadron_lattice::json_store::write_bytes_atomic(path, &bytes).map_err(ForgeError::Io)?;
    if let Ok(rel) = path.strip_prefix(root_path) {
        touched.push(rel.to_string_lossy().replace('\\', "/"));
    }
    Ok(())
}

/// Recursively find and touch all `src/lib.rs` and `src/main.rs` entrypoints in `root`
/// to prevent shared `target/` cache reuse bugs.
pub fn touch_crate_entrypoints(root: &Root) -> Result<Vec<String>, ForgeError> {
    let root_path = root.path();
    let mut touched = Vec::new();
    let mut dirs_to_visit = vec![root_path.to_path_buf()];

    while let Some(dir) = dirs_to_visit.pop() {
        let entries = match std::fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(_) => continue,
        };

        for entry in entries.flatten() {
            let path = entry.path();
            let file_name = entry.file_name();
            let name_str = file_name.to_string_lossy();

            if name_str.starts_with('.') || name_str == "target" || name_str == "node_modules" {
                continue;
            }

            if let Ok(ft) = entry.file_type() {
                if ft.is_dir() {
                    dirs_to_visit.push(path);
                } else if ft.is_file() && (name_str == "lib.rs" || name_str == "main.rs") {
                    if let Some(parent) = path.parent() {
                        if parent.file_name().is_some_and(|p| p == "src") {
                            touch_entrypoint_file(root_path, &path, &mut touched)?;
                        }
                    }
                }
            }
        }
    }
    touched.sort();
    touched.dedup();
    Ok(touched)
}

fn touch_scoped_crate_entrypoints(
    root: &Root,
    packages: &[String],
) -> Result<Vec<String>, ForgeError> {
    let root_path = root.path();
    let member_dirs = crate::ast_blast_radius::member_packages_by_dir(root_path);
    let mut touched = Vec::new();
    let mut matched_any_member = false;

    for (dir, pkg) in member_dirs {
        if !packages.iter().any(|p| p == &pkg) {
            continue;
        }
        matched_any_member = true;
        let src_dir = root_path.join(&dir).join("src");
        for entry_name in ["lib.rs", "main.rs"] {
            let entry_path = src_dir.join(entry_name);
            if entry_path.is_file() {
                touch_entrypoint_file(root_path, &entry_path, &mut touched)?;
            }
        }
    }

    if !matched_any_member {
        return touch_crate_entrypoints(root);
    }
    touched.sort();
    touched.dedup();
    Ok(touched)
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum PreflightScope {
    Workspace,
    Crates(Vec<String>),
}

fn run_bounded_git_lines(
    cwd: &std::path::Path,
    args: &[String],
    label: &str,
) -> Option<Vec<String>> {
    let cmd = build_exec_command(cwd, Program::Git, args);
    let out = run_bounded(cmd, Duration::from_secs(30), label).ok()?;
    if out.timed_out || out.code != Some(0) {
        return None;
    }
    Some(
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(str::to_string)
            .collect(),
    )
}

fn changed_files_for_preflight(
    root: &Root,
    base_branch: &str,
    is_dirty: bool,
) -> Option<Vec<String>> {
    let cwd = hadron_lattice::sys::paths::canonicalize(root.path()).ok()?;
    let range = format!("{base_branch}...HEAD");
    let mut files = run_bounded_git_lines(
        &cwd,
        &["diff".into(), "--name-only".into(), range.clone(), "--".into()],
        &format!("git diff --name-only {range}"),
    )?;
    if is_dirty {
        let wt_changed = run_bounded_git_lines(
            &cwd,
            &["diff".into(), "--name-only".into(), "HEAD".into(), "--".into()],
            "git diff --name-only HEAD",
        )?;
        let untracked = run_bounded_git_lines(
            &cwd,
            &[
                "ls-files".into(),
                "--others".into(),
                "--exclude-standard".into(),
            ],
            "git ls-files --others",
        )?;
        files.extend(wt_changed);
        files.extend(untracked);
    }
    Some(files)
}

fn resolve_preflight_scope(
    root: &Root,
    base_branch: &str,
    is_dirty: bool,
    full_workspace: bool,
) -> PreflightScope {
    if full_workspace || !root.path().join("Cargo.toml").is_file() {
        return PreflightScope::Workspace;
    }
    let Some(changed_files) = changed_files_for_preflight(root, base_branch, is_dirty) else {
        return PreflightScope::Workspace;
    };
    let refs: Vec<&str> = changed_files.iter().map(String::as_str).collect();
    match crate::ast_blast_radius::resolve_affected_workspace_crates(root.path(), &refs) {
        crate::ast_blast_radius::AffectedCratesResult::Specific(crates) if !crates.is_empty() => {
            PreflightScope::Crates(crates)
        }
        _ => PreflightScope::Workspace,
    }
}

/// Bound on the pre-flight `git diff`: it must never wedge the gate, but needs the
/// whole diff, so it runs via [`run_bounded`] rather than the tail-capped [`exec`].
const AUDIT_DIFF_DEADLINE: Duration = Duration::from_secs(60);

/// Refuse a base that `git` could read as an option or a range, or that would point
/// outside the jail, before any git command sees it. Fail closed: an `exec` jail
/// rejection that is swallowed downstream is how `--output=<path>` once escaped.
fn validate_base_ref(base_branch: &str) -> Result<(), ForgeError> {
    let range = format!("{base_branch}...HEAD");
    if !hadron_gatekeeper::is_safe_git_ref(base_branch) || !arg_is_jailed(&range) {
        return Err(ForgeError::Rejected(format!(
            "base {base_branch:?} is not a safe git ref for the pre-flight gate"
        )));
    }
    Ok(())
}

struct PreflightAuditOutcome {
    passed: bool,
    findings: Option<String>,
    warnings: Vec<String>,
}

fn format_warning(w: &hadron_gatekeeper::InvariantViolation) -> String {
    format!("[{}] {}:{} — {}", w.rule_name, w.file_path, w.line_number, w.snippet)
}

/// Run the shared fail-closed [`hadron_gatekeeper::audit_diff_report_for_repo`] over
/// `git diff <base_branch>...HEAD --` using the full, untruncated diff bytes.
/// Preserves non-blocking `Warn` findings even when blocking violations reject the diff.
fn audit_preflight_diff(root: &Root, base_branch: &str) -> PreflightAuditOutcome {
    let cwd = match hadron_lattice::sys::paths::canonicalize(root.path()) {
        Ok(p) => p,
        Err(e) => {
            return PreflightAuditOutcome {
                passed: false,
                findings: Some(format!("Pre-flight audit failed to resolve worktree root: {e}")),
                warnings: Vec::new(),
            };
        }
    };
    let range = format!("{base_branch}...HEAD");
    let args = ["diff".to_string(), range.clone(), "--".to_string()];
    let cmd = build_exec_command(&cwd, Program::Git, &args);
    let out = match run_bounded(cmd, AUDIT_DIFF_DEADLINE, &format!("git diff {range}")) {
        Ok(out) => out,
        Err(e) => {
            return PreflightAuditOutcome {
                passed: false,
                findings: Some(format!(
                    "Pre-flight audit failed to execute `git diff {range}`: {e}"
                )),
                warnings: Vec::new(),
            };
        }
    };
    if out.code != Some(0) {
        return PreflightAuditOutcome {
            passed: false,
            findings: Some(format!(
                "Pre-flight audit failed to compute `git diff {range}`: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            )),
            warnings: Vec::new(),
        };
    }
    match hadron_gatekeeper::audit_diff_report_for_repo(
        &cwd,
        &String::from_utf8_lossy(&out.stdout),
        "Pre-flight gate",
    ) {
        Ok(report) => {
            let warnings = report.warnings.iter().map(format_warning).collect();
            let findings = report.rejection("Pre-flight gate");
            PreflightAuditOutcome {
                passed: report.passed,
                findings,
                warnings,
            }
        }
        Err(err) => PreflightAuditOutcome {
            passed: false,
            findings: Some(err),
            warnings: Vec::new(),
        },
    }
}

/// Run the pre-flight gate check against `base` branch (defaults to repository default branch).
///
/// Mirrors `hadron-gluon`'s affected-crate scoping via
/// [`crate::ast_blast_radius::resolve_affected_workspace_crates`], failing closed to
/// `--workspace` on root/manifest/lockfile/non-member edits.
pub fn run_preflight_gate(
    root: &Root,
    base: Option<&str>,
    check_only: bool,
) -> Result<GatePreflightReport, ForgeError> {
    run_preflight_gate_with_scope(root, base, check_only, None)
}

/// Run the pre-flight gate check with an optional `full_workspace` override (`Some(true)` forces
/// `--workspace` instead of affected-crate scoping; `None` / `Some(false)` uses affected-crate
/// scoping).
pub fn run_preflight_gate_with_scope(
    root: &Root,
    base: Option<&str>,
    check_only: bool,
    full_workspace: Option<bool>,
) -> Result<GatePreflightReport, ForgeError> {
    let base_branch = match base {
        Some(b) => b.trim().to_string(),
        None => crate::peers::detect_default_branch(root.path()),
    };
    let base_branch = base_branch.as_str();
    validate_base_ref(base_branch)?;

    // 1. Get current branch name
    let branch_out = exec(root, Program::Git, &["rev-parse".into(), "--abbrev-ref".into(), "HEAD".into()], Duration::from_secs(10))?;
    let branch = branch_out.stdout.trim().to_string();

    // 2. Check commits ahead of base
    let log_range = format!("{base_branch}..HEAD");
    let log_out = exec(root, Program::Git, &["log".into(), "--oneline".into(), log_range], Duration::from_secs(15));
    let commits_ahead = match log_out {
        Ok(ref out) if out.code == Some(0) => out.stdout.lines().filter(|l| !l.trim().is_empty()).count(),
        Err(e @ ForgeError::Rejected(_)) => return Err(e),
        _ => 0,
    };

    // 3. Check dirty worktree
    let status_out = exec(root, Program::Git, &["status".into(), "--porcelain".into()], Duration::from_secs(15))?;
    let is_dirty = !status_out.stdout.trim().is_empty();

    // 4. Check rebase / merge cleanly
    let merge_base_out = exec(root, Program::Git, &["merge-base".into(), "HEAD".into(), base_branch.into()], Duration::from_secs(10));
    let rebase_clean = match merge_base_out {
        Ok(ref mb) if mb.code == Some(0) && !mb.stdout.trim().is_empty() => {
            let base_commit = mb.stdout.trim();
            let merge_tree_out = exec(
                root,
                Program::Git,
                &["merge-tree".into(), base_commit.into(), "HEAD".into(), base_branch.into()],
                Duration::from_secs(30),
            );
            match merge_tree_out {
                Ok(ref mt) if mt.code == Some(0) => !mt.stdout.contains("<<<<<<<"),
                Err(e @ ForgeError::Rejected(_)) => return Err(e),
                _ => true,
            }
        }
        Err(e @ ForgeError::Rejected(_)) => return Err(e),
        _ => true,
    };

    // 5. Fail-fast, fail-closed RedTeam + InvariantLinter + ProjectRules audit before compiling or testing
    let audit = audit_preflight_diff(root, base_branch);
    if !audit.passed {
        let findings = audit
            .findings
            .unwrap_or_else(|| "Pre-flight gate rejected.".to_string());
        return Ok(GatePreflightReport {
            ok: false,
            branch,
            base: base_branch.to_string(),
            commits_ahead,
            is_dirty,
            rebase_clean,
            audit_passed: false,
            audit_findings: Some(findings.clone()),
            audit_warnings: audit.warnings,
            touched_entrypoints: Vec::new(),
            scoped_crates: Vec::new(),
            test_passed: false,
            summary: "Pre-flight gate FAILED: diff audit rejected changes before running tests".to_string(),
            output_tail: findings,
        });
    }
    let audit_warnings = audit.warnings;

    // 6. Resolve affected-crate scope (failing closed to --workspace) and touch entrypoints
    let scope = resolve_preflight_scope(root, base_branch, is_dirty, full_workspace.unwrap_or(false));
    let verb = if check_only { "check" } else { "test" };
    let (touched_entrypoints, scoped_crates, cargo_args) = match scope {
        PreflightScope::Crates(crates) => {
            let touched = touch_scoped_crate_entrypoints(root, &crates)?;
            let mut args = Vec::with_capacity(1 + crates.len() * 2);
            args.push(verb.to_string());
            for c in &crates {
                args.push("-p".to_string());
                args.push(c.clone());
            }
            (touched, crates, args)
        }
        PreflightScope::Workspace => {
            let touched = touch_crate_entrypoints(root)?;
            (touched, Vec::new(), vec![verb.to_string(), "--workspace".to_string()])
        }
    };

    let cargo_out = exec(root, Program::Cargo, &cargo_args, EXEC_DEADLINE)?;
    let test_passed = cargo_out.code == Some(0) && !cargo_out.timed_out;

    let ok = test_passed && rebase_clean && !is_dirty;
    let summary = if !test_passed {
        format!("Pre-flight gate FAILED: cargo {} exited non-zero or timed out", if check_only { "check" } else { "test" })
    } else if is_dirty {
        "Pre-flight gate WARNING: uncommitted dirty changes present in worktree".to_string()
    } else if !rebase_clean {
        format!("Pre-flight gate WARNING: merge conflict detected when rebasing onto '{base_branch}'")
    } else if !audit_warnings.is_empty() {
        format!(
            "Pre-flight gate PASSED (with {} audit warning(s)): {commits_ahead} commit(s) ahead of '{base_branch}'",
            audit_warnings.len()
        )
    } else {
        format!("Pre-flight gate PASSED: {commits_ahead} commit(s) ahead of '{base_branch}', audit & suite green")
    };

    let output_tail = if !cargo_out.stderr.trim().is_empty() {
        cargo_out.stderr
    } else {
        cargo_out.stdout
    };

    Ok(GatePreflightReport {
        ok,
        branch,
        base: base_branch.to_string(),
        commits_ahead,
        is_dirty,
        rebase_clean,
        audit_passed: true,
        audit_findings: None,
        audit_warnings,
        touched_entrypoints,
        scoped_crates,
        test_passed,
        summary,
        output_tail,
    })
}

/// Run a multi-modal acceptance verification suite.
pub fn run_acceptance_suite(
    root: &Root,
    config: &AcceptanceSuiteConfig,
) -> Result<AcceptanceReport, ForgeError> {
    let start_all = std::time::Instant::now();
    let mut stages = Vec::new();

    // 1. Stage: Preflight Rebase & Worktree Integrity
    let t0 = std::time::Instant::now();
    let preflight = run_preflight_gate(root, config.base.as_deref(), true)?;
    stages.push(AcceptanceStageResult {
        stage_name: "Preflight Rebase & Worktree Integrity".to_string(),
        passed: preflight.audit_passed && preflight.rebase_clean && !preflight.is_dirty,
        duration_ms: t0.elapsed().as_millis() as u64,
        details: preflight.summary.clone(),
    });

    // 2. Stage: Unit Tests (if enabled)
    if config.run_unit_tests {
        let t0 = std::time::Instant::now();
        let cargo_out = exec(root, Program::Cargo, &["test".to_string(), "--workspace".to_string()], EXEC_DEADLINE)?;
        let passed = cargo_out.code == Some(0) && !cargo_out.timed_out;
        let details = if passed {
            "Cargo test workspace suite passed cleanly".to_string()
        } else {
            cargo_out.stderr.lines().take(10).collect::<Vec<_>>().join("\n")
        };
        stages.push(AcceptanceStageResult {
            stage_name: "Unit & Workspace Tests".to_string(),
            passed,
            duration_ms: t0.elapsed().as_millis() as u64,
            details,
        });
    }

    // 3. Stage: Lint & Compiler Check (if enabled)
    if config.run_lint_check {
        let t0 = std::time::Instant::now();
        let check_out = exec(root, Program::Cargo, &["check".to_string(), "--workspace".to_string()], EXEC_DEADLINE)?;
        let passed = check_out.code == Some(0) && !check_out.timed_out;
        stages.push(AcceptanceStageResult {
            stage_name: "Cargo Workspace Lint & Type Check".to_string(),
            passed,
            duration_ms: t0.elapsed().as_millis() as u64,
            details: if passed { "0 compiler errors".to_string() } else { check_out.stderr },
        });
    }

    // 4. Stage: Screenshot Artifact Validation (if enabled)
    if let Some(ref screen_check) = config.verify_screenshots {
        let t0 = std::time::Instant::now();
        let dir_path = match &screen_check.check_dir {
            Some(custom) => crate::file::resolve_jailed_path(root, custom)?,
            None => crate::file::resolve_jailed_path(root, ".hadron/screenshots")?,
        };
        let count = if dir_path.is_dir() {
            std::fs::read_dir(&dir_path)
                .map(|entries| {
                    entries
                        .flatten()
                        .filter(|e| {
                            let name = e.file_name().to_string_lossy().to_string();
                            name.ends_with(".png") || name.ends_with(".jpg") || name.ends_with(".webp")
                        })
                        .count()
                })
                .unwrap_or(0)
        } else {
            0
        };
        let passed = count >= screen_check.min_count;
        stages.push(AcceptanceStageResult {
            stage_name: "Screenshot Artifact Validation".to_string(),
            passed,
            duration_ms: t0.elapsed().as_millis() as u64,
            details: format!("Found {count} screenshots (required minimum: {})", screen_check.min_count),
        });
    }

    // 5. Stage: Custom Command Validations
    for cmd in &config.custom_commands {
        let t0 = std::time::Instant::now();
        let parts: Vec<&str> = cmd.split_whitespace().collect();
        if let Some((prog_str, args)) = parts.split_first() {
            let prog = match *prog_str {
                "cargo" => Program::Cargo,
                "git" => Program::Git,
                "node" => Program::Node,
                "npm" => Program::Npm,
                "python" | "python3" => Program::Python3,
                _ => Program::Git,
            };
            let arg_strings: Vec<String> = args.iter().map(|s| s.to_string()).collect();
            let out = exec(root, prog, &arg_strings, Duration::from_secs(30))?;
            let passed = out.code == Some(0) && !out.timed_out;
            stages.push(AcceptanceStageResult {
                stage_name: format!("Custom Command `{cmd}`"),
                passed,
                duration_ms: t0.elapsed().as_millis() as u64,
                details: if passed { "Command succeeded (exit 0)".to_string() } else { out.stderr },
            });
        }
    }

    let total_stages = stages.len();
    let passed_stages = stages.iter().filter(|s| s.passed).count();
    let ok = total_stages > 0 && passed_stages == total_stages;
    let summary = if ok {
        format!("Acceptance verification PASSED: all {passed_stages}/{total_stages} stages green in {}ms", start_all.elapsed().as_millis())
    } else {
        format!("Acceptance verification FAILED: {passed_stages}/{total_stages} stages passed")
    };

    Ok(AcceptanceReport {
        ok,
        total_stages,
        passed_stages,
        stages,
        summary,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run_git(dir: &std::path::Path, args: &[&str]) {
        let status = hadron_lattice::wsl::git_command(dir)
            .args(args)
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?} failed");
    }

    fn fixture_repo() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        run_git(dir.path(), &["init", "-q"]);
        run_git(dir.path(), &["branch", "-M", "main"]);
        run_git(dir.path(), &["config", "user.email", "test@example.com"]);
        run_git(dir.path(), &["config", "user.name", "Test"]);
        std::fs::write(dir.path().join(".gitignore"), ".hadron/\n").unwrap();
        std::fs::create_dir_all(dir.path().join("src")).unwrap();
        std::fs::write(dir.path().join("src/lib.rs"), "pub fn add(a: i32, b: i32) -> i32 { a + b }\n").unwrap();
        std::fs::write(dir.path().join("Cargo.toml"), "[package]\nname = \"fixture\"\nversion = \"0.1.0\"\nedition = \"2021\"\n").unwrap();
        run_git(dir.path(), &["add", "."]);
        run_git(dir.path(), &["commit", "-q", "-m", "initial commit"]);
        dir
    }

    #[test]
    fn touch_crate_entrypoints_finds_and_touches_lib_rs() {
        let dir = fixture_repo();
        let root = Root::new(dir.path());
        let touched = touch_crate_entrypoints(&root).unwrap();
        assert_eq!(touched, vec!["src/lib.rs"]);
    }

    #[test]
    fn preflight_gate_runs_against_fixture_repo() {
        let dir = fixture_repo();
        let root = Root::new(dir.path());
        let report = run_preflight_gate(&root, Some("main"), true).unwrap();
        assert!(report.audit_passed);
        assert!(report.audit_findings.is_none());
        assert!(report.touched_entrypoints.contains(&"src/lib.rs".to_string()));
    }

    #[test]
    fn preflight_gate_rejects_invariant_violation_before_running_cargo() {
        let dir = fixture_repo();
        run_git(dir.path(), &["checkout", "-q", "-b", "feat/bad"]);
        std::fs::create_dir_all(dir.path().join(".hadron")).unwrap();
        std::fs::write(dir.path().join(".hadron/leaked.md"), "oops\n").unwrap();
        run_git(dir.path(), &["add", "-f", ".hadron/leaked.md"]);
        run_git(dir.path(), &["commit", "-q", "-m", "commit untracked hadron doc"]);

        let root = Root::new(dir.path());
        let report = run_preflight_gate(&root, Some("main"), false).unwrap();
        assert!(!report.ok);
        assert!(!report.audit_passed);
        assert!(!report.test_passed);
        assert!(
            report.touched_entrypoints.is_empty(),
            "audit rejection should fail fast before touching entrypoints or invoking cargo"
        );
        let findings = report.audit_findings.as_deref().unwrap_or("");
        assert!(findings.contains("InvariantLinter"), "got: {findings}");
        assert!(findings.contains("Untracked .hadron/ Guard"), "got: {findings}");
    }

    #[test]
    fn preflight_gate_fails_closed_when_base_ref_is_invalid() {
        let dir = fixture_repo();
        let root = Root::new(dir.path());
        let report = run_preflight_gate(&root, Some("nonexistent-base-ref-xyz"), true).unwrap();
        assert!(!report.ok);
        assert!(!report.audit_passed);
        assert!(report.touched_entrypoints.is_empty());
        let findings = report.audit_findings.as_deref().unwrap_or("");
        assert!(findings.contains("Pre-flight audit failed to compute"), "got: {findings}");
    }

    #[test]
    fn preflight_gate_refuses_option_shaped_base_without_writing_a_file() {
        let dir = fixture_repo();
        std::fs::write(dir.path().join("src/lib.rs"), "pub fn dirty() {}\n").unwrap();
        let out = tempfile::tempdir().unwrap();
        let target = out.path().join("escape");
        let root = Root::new(dir.path());
        for base in [
            format!("--output={}", target.display()),
            "--output=escape".to_string(),
            "../main".to_string(),
            "main..HEAD".to_string(),
        ] {
            let res = run_preflight_gate(&root, Some(&base), true);
            assert!(matches!(res, Err(ForgeError::Rejected(_))), "{base:?} must be rejected, got {res:?}");
        }
        assert!(!target.exists() && !out.path().join("escape...HEAD").exists(), "no file outside the jail");
        assert!(!dir.path().join("escape...HEAD").exists(), "no file inside the jail either");
    }

    #[test]
    fn preflight_gate_surfaces_project_rule_warnings_and_blocks_on_block_rule() {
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

        run_git(dir.path(), &["checkout", "-q", "-b", "feat/warn"]);
        std::fs::write(
            dir.path().join("src/lib.rs"),
            "// FIXME: refine later\npub fn add(a: i32, b: i32) -> i32 { a + b }\n",
        )
        .unwrap();
        run_git(dir.path(), &["add", "src/lib.rs"]);
        run_git(dir.path(), &["commit", "-q", "-m", "warn commit"]);

        let root = Root::new(dir.path());
        let warn_report = run_preflight_gate(&root, Some("main"), true).unwrap();
        assert!(warn_report.ok, "Warn rule must not fail preflight: {warn_report:?}");
        assert!(warn_report.audit_passed);
        assert!(warn_report.audit_findings.is_none());
        assert_eq!(warn_report.audit_warnings.len(), 1);
        assert!(warn_report.audit_warnings[0].contains("Flag FIXME"));
        assert!(warn_report.summary.contains("1 audit warning(s)"));

        // Now add a Block rule violation alongside the Warn rule -> fails fast while preserving warnings.
        std::fs::write(
            dir.path().join("src/lib.rs"),
            "// FIXME: still tracked\npub fn add(a: i32, b: i32) -> i32 { todo!() }\n",
        )
        .unwrap();
        run_git(dir.path(), &["add", "src/lib.rs"]);
        run_git(dir.path(), &["commit", "-q", "-m", "block commit"]);

        let block_report = run_preflight_gate(&root, Some("main"), false).unwrap();
        assert!(!block_report.ok);
        assert!(!block_report.audit_passed);
        assert!(block_report.touched_entrypoints.is_empty());
        assert!(!block_report.test_passed);
        let findings = block_report.audit_findings.as_deref().unwrap_or("");
        assert!(findings.contains("No todo!"), "got: {findings}");
        assert_eq!(block_report.audit_warnings.len(), 1);
        assert!(block_report.audit_warnings[0].contains("Flag FIXME"));
    }

    #[test]
    fn preflight_gate_detects_non_main_default_branch_when_base_is_none() {
        let dir = fixture_repo();
        run_git(dir.path(), &["branch", "-M", "main", "master"]);
        run_git(dir.path(), &["checkout", "-q", "-b", "feat/master-check"]);
        std::fs::write(
            dir.path().join("src/lib.rs"),
            "pub fn add(a: i32, b: i32) -> i32 { a + b + 1 }\n",
        )
        .unwrap();
        run_git(dir.path(), &["add", "src/lib.rs"]);
        run_git(dir.path(), &["commit", "-q", "-m", "feature commit on master repo"]);

        let root = Root::new(dir.path());
        let report = run_preflight_gate(&root, None, true).unwrap();
        assert_eq!(report.base, "master");
        assert_eq!(report.commits_ahead, 1);
        assert!(report.audit_passed);
        assert!(report.ok, "expected clean preflight on master-based repo: {report:?}");
    }

    #[test]
    fn acceptance_gate_runs_multi_stage_checks() {
        let dir = fixture_repo();
        let root = Root::new(dir.path());

        // Create screenshot fixture in .hadron/screenshots/
        let screen_dir = dir.path().join(".hadron").join("screenshots");
        std::fs::create_dir_all(&screen_dir).unwrap();
        std::fs::write(screen_dir.join("smoke_test.png"), b"\x89PNG\r\n\x1a\n").unwrap();

        let config = AcceptanceSuiteConfig {
            base: Some("main".to_string()),
            run_unit_tests: false,
            run_lint_check: false,
            verify_process_lifecycle: None,
            verify_screenshots: Some(ScreenshotVerificationCheck {
                min_count: 1,
                check_dir: None,
            }),
            custom_commands: vec!["git status".to_string()],
        };

        let report = run_acceptance_suite(&root, &config).expect("acceptance suite should run");
        assert!(report.ok);
        assert_eq!(report.passed_stages, report.total_stages);
        assert!(report.stages.iter().any(|s| s.stage_name == "Screenshot Artifact Validation"));
    }

    fn workspace_fixture_repo() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        run_git(dir.path(), &["init", "-q"]);
        run_git(dir.path(), &["branch", "-M", "main"]);
        run_git(dir.path(), &["config", "user.email", "test@example.com"]);
        run_git(dir.path(), &["config", "user.name", "Test"]);
        std::fs::write(dir.path().join(".gitignore"), ".hadron/\ntarget/\n").unwrap();
        std::fs::write(
            dir.path().join("Cargo.toml"),
            "[workspace]\nresolver = \"2\"\nmembers = [\"crates/core\", \"crates/mid\", \"crates/leaf\"]\n",
        )
        .unwrap();
        for (rel, manifest, lib) in [
            (
                "crates/core",
                "[package]\nname = \"ws_core\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
                "pub fn core_val() -> i32 { 1 }\n#[cfg(test)]\nmod tests { #[test] fn core_fails() { assert_eq!(1, 2); } }\n",
            ),
            (
                "crates/mid",
                "[package]\nname = \"ws_mid\"\nversion = \"0.1.0\"\nedition = \"2021\"\n[dependencies]\nws_core = { path = \"../core\" }\n",
                "pub fn mid_val() -> i32 { ws_core::core_val() + 1 }\n",
            ),
            (
                "crates/leaf",
                "[package]\nname = \"ws_leaf\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
                "pub fn leaf_val() -> i32 { 42 }\n#[cfg(test)]\nmod tests { #[test] fn leaf_ok() { assert_eq!(super::leaf_val(), 42); } }\n",
            ),
        ] {
            let p = dir.path().join(rel);
            std::fs::create_dir_all(p.join("src")).unwrap();
            std::fs::write(p.join("Cargo.toml"), manifest).unwrap();
            std::fs::write(p.join("src/lib.rs"), lib).unwrap();
        }
        run_git(dir.path(), &["add", "."]);
        run_git(dir.path(), &["commit", "-q", "-m", "init workspace"]);
        dir
    }

    #[test]
    fn preflight_gate_scopes_to_affected_crates_and_supports_full_workspace_override() {
        let dir = workspace_fixture_repo();
        run_git(dir.path(), &["checkout", "-q", "-b", "feat/leaf-only"]);
        std::fs::write(
            dir.path().join("crates/leaf/src/lib.rs"),
            "pub fn leaf_val() -> i32 { 43 }\n#[cfg(test)]\nmod tests { #[test] fn leaf_ok() { assert_eq!(super::leaf_val(), 43); } }\n",
        )
        .unwrap();
        run_git(dir.path(), &["add", "crates/leaf/src/lib.rs"]);
        run_git(dir.path(), &["commit", "-q", "-m", "edit leaf crate"]);

        let root = Root::new(dir.path());
        // Default scoped run tests only ws_leaf (passes despite failing test in ws_core).
        let scoped = run_preflight_gate(&root, Some("main"), false).unwrap();
        assert!(scoped.ok, "scoped preflight should pass: {scoped:?}");
        assert!(scoped.test_passed);
        assert_eq!(scoped.scoped_crates, vec!["ws_leaf".to_string()]);
        assert_eq!(
            scoped.touched_entrypoints,
            vec!["crates/leaf/src/lib.rs".to_string()]
        );

        // Explicit full_workspace: Some(true) runs --workspace, touches all crates, and catches ws_core failure.
        let full = run_preflight_gate_with_scope(&root, Some("main"), false, Some(true)).unwrap();
        assert!(!full.ok, "full_workspace=true must run ws_core and fail");
        assert!(!full.test_passed);
        assert!(full.scoped_crates.is_empty());
        assert_eq!(
            full.touched_entrypoints,
            vec![
                "crates/core/src/lib.rs".to_string(),
                "crates/leaf/src/lib.rs".to_string(),
                "crates/mid/src/lib.rs".to_string(),
            ]
        );

        // Editing a non-member file fails closed to --workspace.
        std::fs::create_dir_all(dir.path().join("scripts")).unwrap();
        std::fs::write(dir.path().join("scripts/ci.sh"), "#!/bin/sh\necho hi\n").unwrap();
        run_git(dir.path(), &["add", "scripts/ci.sh"]);
        run_git(dir.path(), &["commit", "-q", "-m", "edit non-member script"]);
        let fail_closed = run_preflight_gate(&root, Some("main"), true).unwrap();
        assert!(fail_closed.scoped_crates.is_empty());
        assert_eq!(fail_closed.touched_entrypoints.len(), 3);
    }

    #[test]
    fn resolve_preflight_scope_propagates_reverse_deps_and_fails_closed_on_manifests() {
        let dir = workspace_fixture_repo();
        run_git(dir.path(), &["checkout", "-q", "-b", "feat/core-edit"]);
        std::fs::write(
            dir.path().join("crates/core/src/lib.rs"),
            "pub fn core_val() -> i32 { 2 }\n",
        )
        .unwrap();
        run_git(dir.path(), &["add", "crates/core/src/lib.rs"]);
        run_git(dir.path(), &["commit", "-q", "-m", "edit core"]);

        let root = Root::new(dir.path());
        assert_eq!(
            resolve_preflight_scope(&root, "main", false, false),
            PreflightScope::Crates(vec!["ws_core".to_string(), "ws_mid".to_string()])
        );
        assert_eq!(
            resolve_preflight_scope(&root, "main", false, true),
            PreflightScope::Workspace
        );

        // Uncommitted dirty Cargo.toml edit fails closed even when branch only touched core.
        std::fs::write(
            dir.path().join("crates/core/Cargo.toml"),
            "[package]\nname = \"ws_core\"\nversion = \"0.1.1\"\nedition = \"2021\"\n",
        )
        .unwrap();
        assert_eq!(
            resolve_preflight_scope(&root, "main", true, false),
            PreflightScope::Workspace
        );
    }

    #[test]
    fn acceptance_gate_rejects_screenshot_check_dir_outside_root() {
        let outside = tempfile::tempdir().unwrap();
        let repo = tempfile::tempdir().unwrap();
        let root = Root::new(repo.path());

        for bad_dir in [
            "../../outside".to_string(),
            outside.path().to_string_lossy().into_owned(),
        ] {
            let cfg = AcceptanceSuiteConfig {
                base: None,
                run_unit_tests: false,
                run_lint_check: false,
                verify_process_lifecycle: None,
                verify_screenshots: Some(ScreenshotVerificationCheck {
                    check_dir: Some(bad_dir),
                    min_count: 1,
                }),
                custom_commands: vec![],
            };
            assert_eq!(run_acceptance_suite(&root, &cfg), Err(ForgeError::OutsideRoot));
        }
    }
}

