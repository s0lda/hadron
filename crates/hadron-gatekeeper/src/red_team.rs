//! Automated Pre-Gate Red Teaming (`@auditor`).
//!
//! Automated pre-merge audit quark that runs static analysis, secret scanning,
//! safety pattern detection, and invariant verification before queuing changes
//! for the Merge Gate.

use crate::cfg_test::{hunk_context_after_at, load_repo_rs_cfg_test_mask, CfgTestTracker};
use crate::waiver::line_waives_rule;
use serde::{Deserialize, Serialize};

/// Severity level of an audit finding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum FindingSeverity {
    Low,
    Medium,
    High,
    Critical,
}

/// Category of an audit finding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum FindingCategory {
    SecretLeak,
    CommandInjection,
    PathTraversal,
    InvariantViolation,
    ErrorSuppression,
    UnsafePattern,
    MissingVerification,
}

/// A specific finding identified during pre-gate red team analysis.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RedTeamFinding {
    pub severity: FindingSeverity,
    pub category: FindingCategory,
    pub file: String,
    pub line_number: Option<usize>,
    pub snippet: String,
    pub description: String,
    pub remediation: String,
}

/// The final verdict rendered by the Red Team Auditor.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum AuditVerdict {
    Approved,
    ApprovedWithWarnings { medium_count: usize, low_count: usize },
    Rejected { critical_count: usize, high_count: usize },
}

/// Complete report produced by the Red Team Auditor.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RedTeamReport {
    pub passed: bool,
    pub verdict: AuditVerdict,
    pub findings: Vec<RedTeamFinding>,
    pub files_audited: usize,
    pub lines_audited: usize,
}

impl RedTeamReport {
    /// Formats the audit report as Markdown.
    pub fn to_markdown(&self) -> String {
        let mut out = String::new();
        out.push_str("# Pre-Gate Red Team Audit Report\n\n");

        match &self.verdict {
            AuditVerdict::Approved => {
                out.push_str("✅ **Verdict: APPROVED** — Zero critical or high-risk findings detected.\n\n");
            }
            AuditVerdict::ApprovedWithWarnings { medium_count, low_count } => {
                out.push_str(&format!(
                    "⚠️ **Verdict: APPROVED WITH WARNINGS** — {} medium, {} low findings detected.\n\n",
                    medium_count, low_count
                ));
            }
            AuditVerdict::Rejected { critical_count, high_count } => {
                out.push_str(&format!(
                    "🚫 **Verdict: REJECTED** — {} critical, {} high severity findings must be resolved before Merge Gate queueing.\n\n",
                    critical_count, high_count
                ));
            }
        }

        out.push_str(&format!(
            "**Metrics**: {} files audited | {} lines evaluated | {} total findings\n\n",
            self.files_audited,
            self.lines_audited,
            self.findings.len()
        ));

        if !self.findings.is_empty() {
            out.push_str("| Severity | Category | File:Line | Description | Remediation |\n");
            out.push_str("|---|---|---|---|---|\n");
            for f in &self.findings {
                let sev_str = match f.severity {
                    FindingSeverity::Critical => "🔴 **CRITICAL**",
                    FindingSeverity::High => "🟠 **HIGH**",
                    FindingSeverity::Medium => "🟡 MEDIUM",
                    FindingSeverity::Low => "⚪ LOW",
                };
                let loc = match f.line_number {
                    Some(l) => format!("`{}:{}`", f.file, l),
                    None => format!("`{}`", f.file),
                };
                out.push_str(&format!(
                    "| {} | `{:?}` | {} | {} | {} |\n",
                    sev_str, f.category, loc, f.description, f.remediation
                ));
            }
            out.push('\n');
        }

        out
    }
}

/// Automated Red Team Auditor evaluating diffs and source trees.
#[derive(Debug, Clone, Default)]
pub struct RedTeamAuditor;

const REDACTED_SECRET_SNIPPET: &str = "[REDACTED potential secret]";

fn is_exempt_from_code_heuristics(file: &str) -> bool {
    let lower = file.replace('\\', "/").to_ascii_lowercase();
    lower.ends_with(".md") || hadron_lattice::secrets::is_test_path(file)
}

impl RedTeamAuditor {
    pub fn new() -> Self {
        Self
    }

    /// Audit a unified git diff before merge gating.
    pub fn audit_diff(&self, diff: &str) -> RedTeamReport {
        self.audit_diff_in_repo(diff, None)
    }

    /// Audit a unified git diff before merge gating, resolving `#[cfg(test)]` scopes
    /// from on-disk `.rs` files under `repo_root` when available.
    pub fn audit_diff_in_repo(
        &self,
        diff: &str,
        repo_root: Option<&std::path::Path>,
    ) -> RedTeamReport {
        let mut findings = Vec::new();
        let mut files_audited = 0;
        let mut lines_audited = 0;
        let mut current_file = String::from("unknown");
        let mut current_line = 0;
        let mut cfg_test = CfgTestTracker::new();
        let mut file_cfg_mask: Vec<bool> = Vec::new();

        for line in diff.lines() {
            lines_audited += 1;

            if let Some(raw_path) = line.strip_prefix("+++ b/").or_else(|| line.strip_prefix("+++ ")) {
                current_file = raw_path.trim().to_string();
                files_audited += 1;
                current_line = 0;
                cfg_test.reset();
                file_cfg_mask = load_repo_rs_cfg_test_mask(repo_root, &current_file);
                continue;
            }

            if line.starts_with("@@ ") {
                // Parse line number from @@ -a,b +c,d @@ (1-based start of the hunk;
                // decrement by 1 so the first `+` or context line increments to `c`).
                if let Some(plus_idx) = line.find('+') {
                    let num_part = &line[plus_idx + 1..];
                    let num_str = num_part.split([',', ' ']).next().unwrap_or("0");
                    current_line = num_str.parse::<usize>().unwrap_or(0).saturating_sub(1);
                }
                if current_file.ends_with(".rs") {
                    cfg_test.enter_hunk_context(hunk_context_after_at(line));
                } else {
                    cfg_test.reset();
                }
                continue;
            }

            if line.starts_with('+') && !line.starts_with("+++") {
                current_line += 1;
                let added_text = &line[1..];
                let hunk_in_cfg_test =
                    current_file.ends_with(".rs") && cfg_test.step_line(added_text);
                let file_mask_in_cfg_test = current_file.ends_with(".rs")
                    && current_line > 0
                    && file_cfg_mask
                        .get(current_line - 1)
                        .copied()
                        .unwrap_or(false);
                let in_cfg_test = file_mask_in_cfg_test || hunk_in_cfg_test;
                self.scan_line(&current_file, current_line, added_text, in_cfg_test, &mut findings);
            } else if !line.starts_with('-') {
                current_line += 1;
                if current_file.ends_with(".rs") {
                    if let Some(ctx_line) = line.strip_prefix(' ') {
                        let _ = cfg_test.step_line(ctx_line);
                    }
                }
            }
        }

        if files_audited == 0 && lines_audited > 0 {
            files_audited = 1;
        }

        let mut critical_count = 0;
        let mut high_count = 0;
        let mut medium_count = 0;
        let mut low_count = 0;

        for f in &findings {
            match f.severity {
                FindingSeverity::Critical => critical_count += 1,
                FindingSeverity::High => high_count += 1,
                FindingSeverity::Medium => medium_count += 1,
                FindingSeverity::Low => low_count += 1,
            }
        }

        let passed = critical_count == 0 && high_count == 0;
        let verdict = if !passed {
            AuditVerdict::Rejected {
                critical_count,
                high_count,
            }
        } else if medium_count > 0 || low_count > 0 {
            AuditVerdict::ApprovedWithWarnings {
                medium_count,
                low_count,
            }
        } else {
            AuditVerdict::Approved
        };

        RedTeamReport {
            passed,
            verdict,
            findings,
            files_audited,
            lines_audited,
        }
    }

    fn scan_line(
        &self,
        file: &str,
        line_no: usize,
        text: &str,
        in_cfg_test: bool,
        findings: &mut Vec<RedTeamFinding>,
    ) {
        let trimmed = text.trim();

        // 1. Secret & Key Leakage (SSOT hadron_lattice::secrets; NEVER waivable)
        if hadron_lattice::secrets::contains_secret(trimmed) {
            findings.push(RedTeamFinding {
                severity: FindingSeverity::Critical,
                category: FindingCategory::SecretLeak,
                file: file.to_string(),
                line_number: Some(line_no),
                snippet: REDACTED_SECRET_SNIPPET.to_string(),
                description: "Potential hardcoded secret or API credential detected in code.".to_string(),
                remediation: "Extract secrets to environment variables or the KeyringStore.".to_string(),
            });
        }

        // Documentation (.md), SSOT test paths, and inline `#[cfg(test)]` items/modules
        // undergo secret scanning only; non-secret code heuristics apply strictly to production code.
        if is_exempt_from_code_heuristics(file) || in_cfg_test {
            return;
        }

        // Strip `//` and inline `/* ... */` comments (preserving string literals) before
        // code heuristics so prose in comments cannot trigger false positives. Waiver parsing
        // still inspects raw `trimmed` because `hadron-allow(...)` lives in comments.
        let code_owned = crate::invariant_linter::strip_line_comments_only(trimmed);
        let code = code_owned.trim();

        // 2. Command Injection
        if (code.contains("Command::new(\"sh\").arg(\"-c\")")
            || code.contains("Command::new(\"bash\").arg(\"-c\")"))
            && (code.contains("format!(") || code.contains('+'))
            && !line_waives_rule(trimmed, "command-injection")
        {
            findings.push(RedTeamFinding {
                severity: FindingSeverity::Critical,
                category: FindingCategory::CommandInjection,
                file: file.to_string(),
                line_number: Some(line_no),
                snippet: trimmed.to_string(),
                description: "Dynamic string interpolation inside shell command execution.".to_string(),
                remediation: "Pass arguments individually via `.arg(...)` or quote strictly.".to_string(),
            });
        }

        // 3. Dangerous Path Traversal (test paths already exempted above via SSOT `is_test_path`)
        if (code.contains(".join(\"..\")") || code.contains(".join(\"../") || code.contains("Path::new(\"../"))
            && !line_waives_rule(trimmed, "path-traversal")
        {
            findings.push(RedTeamFinding {
                severity: FindingSeverity::High,
                category: FindingCategory::PathTraversal,
                file: file.to_string(),
                line_number: Some(line_no),
                snippet: trimmed.to_string(),
                description: "Unsanitized relative path traversal `..` detected.".to_string(),
                remediation: "Enforce root containment with `dunce::canonicalize` or `Root::contains`.".to_string(),
            });
        }

        // 4. Critical Error Suppression / Swallowed Locks
        if code.starts_with("let _ =")
            && (code.contains(".lock().unwrap()")
                || code.contains("fs::remove_dir_all")
                || code.contains("fs::remove_file"))
            && !line_waives_rule(trimmed, "error-suppression")
        {
            findings.push(RedTeamFinding {
                severity: FindingSeverity::High,
                category: FindingCategory::ErrorSuppression,
                file: file.to_string(),
                line_number: Some(line_no),
                snippet: trimmed.to_string(),
                description: "Swallowed error on critical filesystem or lock operation (Rule 8).".to_string(),
                remediation: "Handle or propagate the `Result` with `?` instead of ignoring.".to_string(),
            });
        }

        // 5. Invariant Violations: GPUI Font Family Comma Stack
        if has_css_font_family_stack(trimmed)
            && !line_waives_rule(trimmed, "invariant-violation")
        {
            findings.push(RedTeamFinding {
                severity: FindingSeverity::Medium,
                category: FindingCategory::InvariantViolation,
                file: file.to_string(),
                line_number: Some(line_no),
                snippet: trimmed.to_string(),
                description: "GPUI font_family must be ONE literal family name, never a comma-separated CSS stack.".to_string(),
                remediation: "Use `app/mod.rs::font_family_with_a_real_bold` to match platform font DB.".to_string(),
            });
        }

        // 6. Invariant Violations: Absolute coordinate conflicts
        if code.contains(".absolute()")
            && code.contains(".left_0()")
            && !line_waives_rule(trimmed, "invariant-violation")
        {
            findings.push(RedTeamFinding {
                severity: FindingSeverity::Medium,
                category: FindingCategory::InvariantViolation,
                file: file.to_string(),
                line_number: Some(line_no),
                snippet: trimmed.to_string(),
                description: "Absolute completion overlay with `left_0` blocks mouse events on parent.".to_string(),
                remediation: "Omit `left_0` on absolute overlays per invariant rules.".to_string(),
            });
        }

        // 7. Memory Leak Pattern
        if (code.contains("std::mem::forget(") || code.contains("Box::leak("))
            && !line_waives_rule(trimmed, "unsafe-pattern")
        {
            findings.push(RedTeamFinding {
                severity: FindingSeverity::Low,
                category: FindingCategory::UnsafePattern,
                file: file.to_string(),
                line_number: Some(line_no),
                snippet: trimmed.to_string(),
                description: "Manual resource leak pattern detected.".to_string(),
                remediation: "Use RAII Drop implementations to manage lifecycle deterministically.".to_string(),
            });
        }
    }
}

/// Returns `true` when `trimmed` assigns or passes a comma-separated CSS font
/// stack string literal to a `font_family` identifier/field/method (e.g.
/// `let font_family = "Inter, sans-serif";`, `.font_family("JetBrains Mono, Menlo")`,
/// `Style { font_family: "Inter, sans-serif" }`), while ignoring commas outside
/// string literals (such as Rust argument/parameter separators like
/// `&cx.theme().mono_font_family,` or `fn render(font_family: &str, size: f32)`)
/// and commas inside unrelated sibling calls (e.g. `.font_family(mono).child("a, b")`).
pub(crate) fn has_css_font_family_stack(trimmed: &str) -> bool {
    if !trimmed.contains("font_family") || trimmed.starts_with("//") {
        return false;
    }
    let bytes = trimmed.as_bytes();
    let needle = b"font_family";
    let mut i = 0;
    let mut in_string = false;
    let mut escaped = false;

    while i < bytes.len() {
        let b = bytes[i];
        if in_string {
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == b'"' {
                in_string = false;
            }
            i += 1;
            continue;
        }
        if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
            break;
        }
        if b == b'"' {
            in_string = true;
            i += 1;
            continue;
        }
        if bytes[i..].starts_with(needle) {
            let mut j = i + needle.len();
            while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            if j < bytes.len() && matches!(bytes[j], b'=' | b':' | b'(') {
                let starts_paren = bytes[j] == b'(';
                if expr_contains_quoted_comma(&bytes[j + 1..], starts_paren) {
                    return true;
                }
            }
            i += needle.len();
            continue;
        }
        i += 1;
    }
    false
}

/// Scans the value expression immediately following `font_family` + `=`/`:`/`(`
/// and returns `true` if a quoted string literal inside that value contains `,`.
fn expr_contains_quoted_comma(rest: &[u8], inside_call_paren: bool) -> bool {
    let mut paren_depth: usize = usize::from(inside_call_paren);
    let mut in_string = false;
    let mut escaped = false;
    let mut i = 0;

    while i < rest.len() {
        let b = rest[i];
        if in_string {
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == b'"' {
                in_string = false;
            } else if b == b',' {
                return true;
            }
            i += 1;
            continue;
        }
        if b == b'/' && i + 1 < rest.len() && rest[i + 1] == b'/' {
            break;
        }
        match b {
            b'"' => in_string = true,
            b'(' => paren_depth += 1,
            b')' => {
                if paren_depth == 0 {
                    break;
                }
                paren_depth -= 1;
                if inside_call_paren && paren_depth == 0 {
                    break;
                }
            }
            b';' | b',' if paren_depth == 0 => break,
            _ => {}
        }
        i += 1;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_red_team_secrets_and_hardcoded_keys() {
        let diff = r#"
+++ b/crates/hadron-gluon/src/client.rs
@@ -10,2 +10,3 @@
+ let api_key = "sk-ant-1234567890abcdef1234567890";
+ let ghp = "ghp_123456789012345678901234567890123456";
"#;
        let auditor = RedTeamAuditor::new();
        let report = auditor.audit_diff(diff);
        assert!(!report.passed);
        assert_eq!(report.findings.len(), 2);
        assert_eq!(report.findings[0].category, FindingCategory::SecretLeak);
        assert_eq!(report.findings[0].severity, FindingSeverity::Critical);
        assert!(matches!(report.verdict, AuditVerdict::Rejected { critical_count: 2, .. }));
    }

    #[test]
    fn test_red_team_command_injection_and_swallowed_locks() {
        let diff = r#"
+++ b/crates/hadron-chamber/src/sys.rs
@@ -20,2 +20,4 @@
+ let _ = Command::new("sh").arg("-c").arg(format!("rm -rf {}", user_input));
+ let _ = mutex.lock().unwrap();
"#;
        let auditor = RedTeamAuditor::new();
        let report = auditor.audit_diff(diff);
        assert!(!report.passed);
        assert_eq!(report.findings.len(), 2);
        assert!(report.findings.iter().any(|f| f.category == FindingCategory::CommandInjection));
        assert!(report.findings.iter().any(|f| f.category == FindingCategory::ErrorSuppression));
    }

    #[test]
    fn test_red_team_invariant_violations() {
        let diff = r#"
+++ b/crates/hadron-chamber/src/theme.rs
@@ -5,2 +5,3 @@
+ let font_family = "Inter, -apple-system, sans-serif";
"#;
        let auditor = RedTeamAuditor::new();
        let report = auditor.audit_diff(diff);
        assert!(report.passed, "Medium finding should allow pass with warnings");
        assert_eq!(report.findings.len(), 1);
        assert_eq!(report.findings[0].category, FindingCategory::InvariantViolation);
        assert!(matches!(report.verdict, AuditVerdict::ApprovedWithWarnings { medium_count: 1, .. }));

        let md = report.to_markdown();
        assert!(md.contains("APPROVED WITH WARNINGS"));
        assert!(md.contains("font_family"));
    }

    #[test]
    fn test_red_team_font_family_stack_precision() {
        let auditor = RedTeamAuditor::new();

        // Real CSS font-family stacks must still be caught across assignment, method call,
        // struct literal, and wrapper expressions.
        let bad_diff = r#"
+++ b/crates/hadron-chamber/src/app/mod.rs
@@ -10,1 +10,5 @@
+ t.font_family = "Inter, -apple-system, sans-serif".into();
+ div().font_family("JetBrains Mono, Menlo")
+ Style { font_family: "Fira Code, monospace", size: 12 }
+ t.mono_font_family = SharedString::from("Cascadia Code, Consolas");
"#;
        let bad_report = auditor.audit_diff(bad_diff);
        assert_eq!(bad_report.findings.len(), 4);
        assert!(bad_report
            .findings
            .iter()
            .all(|f| f.category == FindingCategory::InvariantViolation));

        // Rust argument separators, parameter lists, single-family literals, comments,
        // and unrelated sibling strings with commas must NOT produce false positives.
        let clean_diff = r#"
+++ b/crates/hadron-chamber/src/app/render/chat.rs
@@ -1920,1 +1920,6 @@
+ &cx.theme().mono_font_family,
+ fn render_row(font_family: &str, size: f32) {}
+ div().font_family(mono).child("Hello, world")
+ t.font_family = "JetBrains Mono".into();
+ // font_family = "Inter, sans-serif"
"#;
        let clean_report = auditor.audit_diff(clean_diff);
        assert!(
            clean_report.findings.is_empty(),
            "expected zero false positives, got: {:?}",
            clean_report.findings
        );
    }

    #[test]
    fn test_red_team_clean_diff_approval() {
        let diff = r#"
+++ b/crates/hadron-lattice/src/event.rs
@@ -100,2 +100,3 @@
+ let valid_event = Event::new("turn_complete");
"#;
        let auditor = RedTeamAuditor::new();
        let report = auditor.audit_diff(diff);
        assert!(report.passed);
        assert_eq!(report.verdict, AuditVerdict::Approved);
        assert!(report.findings.is_empty());
    }

    #[test]
    fn test_red_team_ignores_code_patterns_in_markdown_docs() {
        let diff = concat!(
            "+++ b/docs/CHANGELOG.md\n",
            "@@ -10,2 +10,3 @@\n",
            "+ - Replaced ",
            ".join(\"",
            "../..\") with Path::parent traversal in tests.\n"
        );
        let auditor = RedTeamAuditor::new();
        let report = auditor.audit_diff(diff);
        assert!(report.passed);
        assert_eq!(report.verdict, AuditVerdict::Approved);
        assert!(report.findings.is_empty());
    }

    #[test]
    fn test_red_team_exempts_test_paths_from_code_heuristics_but_still_scans_secrets() {
        let exempt_paths = [
            "tests/integration.rs",
            "crates/hadron-gluon/tests/gate_suite.rs",
            "crates/hadron-gluon/src/foo_test.rs",
            "crates/hadron-gluon/src/foo_tests.rs",
            "crates/hadron-gluon/src/tests.rs",
            "docs/NOTES.md",
        ];
        for path in exempt_paths {
            let diff = format!(
                "+++ b/{path}\n@@ -1,0 +1,4 @@\n+let _ = Command::new(\"sh\").arg(\"-c\").arg(format!(\"echo {{}}\", x));\n+let _ = mutex.lock().unwrap();\n+let p = base.join(\"..\");\n+let _ = Box::leak(Box::new(1));\n"
            );
            let report = RedTeamAuditor::new().audit_diff(&diff);
            assert!(report.passed, "expected {path} to pass non-secret heuristics: {report:?}");
            assert!(report.findings.is_empty(), "expected zero findings for {path}: {report:?}");
        }

        // SecretLeak must still trigger on test files and markdown docs, and redact snippets.
        let fake_secret = concat!("sk-", "ant-secretvalue1234567890abcdef");
        for path in ["tests/integration.rs", "crates/foo/src/bar_tests.rs", "README.md"] {
            let diff = format!(
                "+++ b/{path}\n@@ -1,0 +1,1 @@\n+let key = \"{fake_secret}\";\n"
            );
            let report = RedTeamAuditor::new().audit_diff(&diff);
            assert!(!report.passed, "SecretLeak must reject {path}");
            assert_eq!(report.findings.len(), 1);
            assert_eq!(report.findings[0].category, FindingCategory::SecretLeak);
            assert_eq!(report.findings[0].snippet, REDACTED_SECRET_SNIPPET);
            assert!(!report.to_markdown().contains("secretvalue1234567890abcdef"));
        }
    }

    #[test]
    fn test_red_team_skips_inline_cfg_test_heuristics_but_keeps_secrets_and_prod_below() {
        let diff = concat!(
            "+++ b/crates/hadron-gluon/src/engine.rs\n",
            "@@ -1,0 +1,11 @@\n",
            "+#[cfg(test)]\n",
            "+mod tests {\n",
            "+    fn helper() {\n",
            "+        let _ = Command::new(\"sh\").arg(\"-c\").arg(format!(\"echo {}\", x));\n",
            "+        let _ = mutex.lock().unwrap();\n",
            "+        let _ = Box::leak(Box::new(1));\n",
            "+    }\n",
            "+}\n",
            "+fn prod_after_tests() {\n",
            "+    let _ = mutex.lock().unwrap();\n",
            "+}\n",
        );
        let report = RedTeamAuditor::new().audit_diff(diff);
        assert!(!report.passed);
        assert_eq!(report.findings.len(), 1, "only prod_after_tests should trigger: {report:?}");
        assert_eq!(report.findings[0].category, FindingCategory::ErrorSuppression);
        assert_eq!(report.findings[0].line_number, Some(10));

        let fake_secret = concat!("sk-", "ant-inlinecfgtest1234567890abcdef");
        let secret_diff = format!(
            "+++ b/crates/hadron-gluon/src/engine.rs\n@@ -1,0 +1,5 @@\n+#[cfg(test)]\n+mod tests {{\n+    fn t() {{ let _k = \"{fake_secret}\"; }}\n+}}\n"
        );
        let secret_report = RedTeamAuditor::new().audit_diff(&secret_diff);
        assert!(!secret_report.passed, "SecretLeak must fire inside inline #[cfg(test)]");
        assert_eq!(secret_report.findings.len(), 1);
        assert_eq!(secret_report.findings[0].category, FindingCategory::SecretLeak);
        assert_eq!(secret_report.findings[0].snippet, REDACTED_SECRET_SNIPPET);
    }

    #[test]
    fn test_red_team_repo_resolves_deep_cfg_test_but_keeps_secrets_and_prod() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("repo");
        let outside = tmp.path().join("outside.rs");
        std::fs::create_dir_all(repo.join("crates/hadron-gluon/src")).unwrap();
        std::fs::write(&outside, "#[cfg(test)]\nmod tests {\n    fn deep_helper() {}\n}\n").unwrap();

        let fake_secret = concat!("sk-", "ant-deepcfgtest1234567890abcdef");
        let secret_assign = format!("        let _k = \"{fake_secret}\";");
        let file_content = [
            "pub fn prod_ok() {}",
            "#[cfg(test)]",
            "mod tests {",
            "    fn deep_helper_without_test_prefix() {",
            "        let _ = mutex.lock().unwrap();",
            &secret_assign,
            "    }",
            "}",
            "fn prod_after_tests() {",
            "    let _ = mutex.lock().unwrap();",
            "}",
            "",
        ]
        .join("\n");
        std::fs::write(repo.join("crates/hadron-gluon/src/engine.rs"), file_content).unwrap();

        let secret_diff_line = format!("+        let _k = \"{fake_secret}\";");
        let diff = [
            "+++ b/crates/hadron-gluon/src/engine.rs",
            "@@ -4,3 +4,4 @@ fn deep_helper_without_test_prefix() {",
            "+        let _ = mutex.lock().unwrap();",
            &secret_diff_line,
            "@@ -9,2 +9,3 @@ fn prod_after_tests() {",
            "+    let _ = mutex.lock().unwrap();",
            "",
        ]
        .join("\n");
        let report = RedTeamAuditor::new().audit_diff_in_repo(&diff, Some(&repo));
        assert!(!report.passed);
        assert_eq!(report.findings.len(), 2, "got: {:?}", report.findings);
        assert_eq!(report.findings[0].category, FindingCategory::SecretLeak);
        assert_eq!(report.findings[0].line_number, Some(5));
        assert_eq!(report.findings[1].category, FindingCategory::ErrorSuppression);
        assert_eq!(report.findings[1].line_number, Some(9));

        // Traversal path must not resolve `outside.rs` outside `repo`.
        let traversal_diff = [
            "+++ b/../outside.rs",
            "@@ -2,2 +2,3 @@ fn deep_helper() {",
            "+    let _ = mutex.lock().unwrap();",
            "",
        ]
        .join("\n");
        let traversal_report = RedTeamAuditor::new().audit_diff_in_repo(&traversal_diff, Some(&repo));
        assert!(!traversal_report.passed);
        assert_eq!(traversal_report.findings.len(), 1);
        assert_eq!(traversal_report.findings[0].category, FindingCategory::ErrorSuppression);
    }

    #[test]
    fn test_red_team_flags_path_traversal_in_latest_rs_and_handles_waivers() {
        // Production filename containing substring "test" (`latest.rs`) MUST NOT be exempted.
        let latest_diff = concat!(
            "+++ b/crates/hadron-gluon/src/latest.rs\n",
            "@@ -1,0 +1,2 @@\n",
            "+let p = base.join(\"../escape\");\n",
        );
        let report = RedTeamAuditor::new().audit_diff(latest_diff);
        assert!(!report.passed);
        assert_eq!(report.findings.len(), 1);
        assert_eq!(report.findings[0].category, FindingCategory::PathTraversal);

        // Non-secret finding with valid scoped waiver + reason is waived.
        let waived_diff = concat!(
            "+++ b/crates/hadron-gluon/src/latest.rs\n",
            "@@ -1,0 +1,2 @@\n",
            "+let p = base.join(\"../sibling\"); // hadron-allow(path-traversal): canonicalized against root\n",
        );
        let waived_report = RedTeamAuditor::new().audit_diff(waived_diff);
        assert!(waived_report.passed, "expected waived path-traversal to pass: {waived_report:?}");
        assert!(waived_report.findings.is_empty());

        // Blank reason MUST NOT waive the finding.
        let blank_reason_diff = concat!(
            "+++ b/crates/hadron-gluon/src/latest.rs\n",
            "@@ -1,0 +1,2 @@\n",
            "+let p = base.join(\"../sibling\"); // hadron-allow(path-traversal):   \n",
        );
        let blank_report = RedTeamAuditor::new().audit_diff(blank_reason_diff);
        assert!(!blank_report.passed);
        assert_eq!(blank_report.findings.len(), 1);

        // SecretLeak can NEVER be waived, even with a well-formed waiver comment and reason.
        let fake_secret = concat!("sk-", "ant-neverwaivablesecret1234567890");
        let secret_waive_diff = format!(
            "+++ b/crates/hadron-gluon/src/latest.rs\n@@ -1,0 +1,1 @@\n+let key = \"{fake_secret}\"; // hadron-allow(secret-leak): intentional fixture\n"
        );
        let secret_report = RedTeamAuditor::new().audit_diff(&secret_waive_diff);
        assert!(!secret_report.passed, "SecretLeak must NEVER be waivable");
        assert_eq!(secret_report.findings.len(), 1);
        assert_eq!(secret_report.findings[0].category, FindingCategory::SecretLeak);
    }

    #[test]
    fn test_red_team_ignores_comments_for_code_heuristics_but_keeps_real_code_and_secrets() {
        let auditor = RedTeamAuditor::new();

        // Full-line, doc, trailing, and inline block comments mentioning Checks 2, 3, 4, 6, 7
        // must produce zero false positives.
        let comment_only_diff = concat!(
            "+++ b/crates/hadron-gluon/src/example.rs\n",
            "@@ -1,0 +1,11 @@\n",
            "+// Never call Command::new(\"sh\").arg(\"-c\").arg(format!(\"rm {}\", x))\n",
            "+/// Avoid .join(\"../escape\") and Path::new(\"../escape\")\n",
            "+// let _ = fs::remove_file(&p);\n",
            "+let _ = benign(); // previously let _ = fs::remove_dir_all(&p)\n",
            "+div().absolute() // intentionally omit .left_0() per invariant\n",
            "+/* avoid .absolute().left_0() and Box::leak(x) */\n",
            "+drop(handle); // never std::mem::forget(handle) or Box::leak(handle)\n",
            "+let p = resolve_jailed(root, rel)?; // replaces base.join(\"..\")\n",
            "+let url = \"https://example.com\"; // Command::new(\"bash\").arg(\"-c\") + arg\n",
        );
        let comment_report = auditor.audit_diff(comment_only_diff);
        assert!(
            comment_report.findings.is_empty(),
            "expected zero false positives from comments, got: {:?}",
            comment_report.findings
        );

        // Real code with trailing comments MUST still be caught for Checks 2, 3, 4, 6, 7,
        // and secrets inside comments MUST still be rejected.
        let fake_secret = concat!("sk-", "ant-commentsecret1234567890abcdef");
        let real_code_diff = format!(
            concat!(
                "+++ b/crates/hadron-gluon/src/example.rs\n",
                "@@ -1,0 +1,6 @@\n",
                "+let _ = Command::new(\"sh\").arg(\"-c\").arg(format!(\"echo {{}}\", x)); // trailing\n",
                "+let p = base.join(\"../escape\"); // trailing\n",
                "+let _ = fs::remove_file(&p); // trailing\n",
                "+div().absolute().left_0() // trailing\n",
                "+let _ = Box::leak(Box::new(1)); // trailing\n",
                "+// leaked in comment: {secret}\n",
            ),
            secret = fake_secret,
        );
        let real_report = auditor.audit_diff(&real_code_diff);
        assert!(!real_report.passed);
        assert_eq!(
            real_report.findings.len(),
            6,
            "expected all 5 real code findings + 1 comment secret finding, got: {:?}",
            real_report.findings
        );
        assert!(real_report.findings.iter().any(|f| f.category == FindingCategory::CommandInjection));
        assert!(real_report.findings.iter().any(|f| f.category == FindingCategory::PathTraversal));
        assert!(real_report.findings.iter().any(|f| f.category == FindingCategory::ErrorSuppression));
        assert!(real_report.findings.iter().any(|f| f.category == FindingCategory::InvariantViolation));
        assert!(real_report.findings.iter().any(|f| f.category == FindingCategory::UnsafePattern));
        assert!(real_report.findings.iter().any(|f| f.category == FindingCategory::SecretLeak));
    }
}
