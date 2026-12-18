//! Visual and Behavioral E2E Asserter for Hadron swarm.
//!
//! Executes multi-step declarative verification workflows against local web applications,
//! static web pages, or local API services.
//!
//! **Invariants:**
//! 1. Strictly local origins: Only `localhost`, `127.0.0.1`, `[::1]`, `0.0.0.0`, or `file://` allowed.
//! 2. Jailed media output: All screenshots are stored under `.hadron/screenshots/`.
//! 3. Deterministic diagnostics: Returns structured step-by-step reports for autonomous recovery.

use std::time::Instant;

use serde::{Deserialize, Serialize};

use crate::browser_bridge::{
    is_allowed_local_origin, is_jailed_screenshot_path, strip_file_url_prefix,
};
use crate::file::{resolve_jailed_path, ForgeError, Root};

/// Individual declarative assertion or interaction step in an E2E test suite.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum E2eStep {
    Navigate {
        url: String,
    },
    Click {
        selector: String,
    },
    Fill {
        selector: String,
        value: String,
    },
    AssertText {
        selector: String,
        expected_contains: String,
    },
    AssertElementExists {
        selector: String,
    },
    AssertStatusCode {
        url: String,
        expected_status: u16,
    },
    Screenshot {
        output_path: String,
    },
    EvaluateScript {
        script: String,
        expected_contains: Option<String>,
    },
}

/// Configuration for an E2E assertion suite.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct E2eSuiteConfig {
    pub name: String,
    pub steps: Vec<E2eStep>,
    #[serde(default)]
    pub base_url: Option<String>,
    #[serde(default)]
    pub timeout_ms: Option<u64>,
}

/// Outcome of a single step execution.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct E2eStepResult {
    pub step_index: usize,
    pub action: String,
    pub passed: bool,
    pub duration_ms: u64,
    pub details: String,
}

/// Summary report returned after executing an E2E assertion suite.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct E2eAssertionReport {
    pub ok: bool,
    pub suite_name: String,
    pub total_steps: usize,
    pub passed_steps: usize,
    pub steps: Vec<E2eStepResult>,
    pub screenshots: Vec<String>,
    pub summary: String,
}

/// Check if a target URL or address is an allowed local origin (SSOT in [`crate::browser_bridge`]).
pub fn is_allowed_e2e_origin(url: &str) -> bool {
    is_allowed_local_origin(url)
}

const E2E_UNIMPLEMENTED_MSG: &str =
    "E2E browser execution is not implemented: no headless browser or HTTP runner backend is wired";

/// Run an end-to-end multi-step assertion suite.
///
/// Validates local-origin and path-jail security boundaries first, then fails honestly
/// because no real headless browser or HTTP runner backend is currently wired.
pub fn run_e2e_assertion_suite(
    root: &Root,
    config: &E2eSuiteConfig,
) -> Result<E2eAssertionReport, ForgeError> {
    let start_all = Instant::now();
    let mut step_results = Vec::new();

    for (idx, step) in config.steps.iter().enumerate() {
        let step_idx = idx + 1;
        let t0 = Instant::now();

        let (action_name, details) = match step {
            E2eStep::Navigate { url } => {
                let target_url = if let Some(ref base) = config.base_url {
                    let trimmed_url = url.trim();
                    if !trimmed_url.contains("://") && !trimmed_url.starts_with('/') {
                        format!("{}/{}", base.trim().trim_end_matches('/'), trimmed_url)
                    } else {
                        trimmed_url.to_string()
                    }
                } else {
                    url.trim().to_string()
                };

                if !is_allowed_e2e_origin(&target_url) {
                    (
                        "navigate".to_string(),
                        format!(
                            "Origin security violation: URL {:?} is not a local origin (localhost, 127.0.0.1, [::1], file://)",
                            target_url
                        ),
                    )
                } else if let Some(rel_file) = strip_file_url_prefix(&target_url) {
                    if !rel_file.is_empty() {
                        if let Err(e) = resolve_jailed_path(root, rel_file) {
                            (
                                "navigate".to_string(),
                                format!("Path escapes worktree jail: {e}"),
                            )
                        } else {
                            ("navigate".to_string(), E2E_UNIMPLEMENTED_MSG.to_string())
                        }
                    } else {
                        ("navigate".to_string(), E2E_UNIMPLEMENTED_MSG.to_string())
                    }
                } else {
                    ("navigate".to_string(), E2E_UNIMPLEMENTED_MSG.to_string())
                }
            }

            E2eStep::Click { .. } => ("click".to_string(), E2E_UNIMPLEMENTED_MSG.to_string()),
            E2eStep::Fill { .. } => ("fill".to_string(), E2E_UNIMPLEMENTED_MSG.to_string()),
            E2eStep::AssertElementExists { .. } => (
                "assert_element_exists".to_string(),
                E2E_UNIMPLEMENTED_MSG.to_string(),
            ),
            E2eStep::AssertText { .. } => (
                "assert_text".to_string(),
                E2E_UNIMPLEMENTED_MSG.to_string(),
            ),

            E2eStep::AssertStatusCode { url, .. } => {
                if !is_allowed_e2e_origin(url) {
                    (
                        "assert_status_code".to_string(),
                        format!("Origin security violation: URL {:?} is not a local origin", url),
                    )
                } else {
                    (
                        "assert_status_code".to_string(),
                        E2E_UNIMPLEMENTED_MSG.to_string(),
                    )
                }
            }

            E2eStep::Screenshot { output_path } => {
                let file_path = root
                    .path()
                    .join(".hadron")
                    .join("screenshots")
                    .join(output_path);
                if !is_jailed_screenshot_path(root.path(), &file_path) {
                    (
                        "screenshot".to_string(),
                        format!(
                            "Screenshot path escapes jailed directory (.hadron/screenshots): {}",
                            file_path.display()
                        ),
                    )
                } else {
                    ("screenshot".to_string(), E2E_UNIMPLEMENTED_MSG.to_string())
                }
            }

            E2eStep::EvaluateScript { .. } => (
                "evaluate_script".to_string(),
                E2E_UNIMPLEMENTED_MSG.to_string(),
            ),
        };

        let duration_ms = t0.elapsed().as_millis() as u64;
        step_results.push(E2eStepResult {
            step_index: step_idx,
            action: action_name,
            passed: false,
            duration_ms,
            details,
        });
        break;
    }

    let total_steps = config.steps.len();
    let passed_steps = 0;
    let ok = false;

    let summary = format!(
        "E2E suite '{}' FAILED at step {}/{total_steps} in {}ms: {}",
        config.name,
        step_results.len(),
        start_all.elapsed().as_millis(),
        step_results
            .last()
            .map(|s| s.details.as_str())
            .unwrap_or("suite has no steps"),
    );

    Ok(E2eAssertionReport {
        ok,
        suite_name: config.name.clone(),
        total_steps,
        passed_steps,
        steps: step_results,
        screenshots: Vec::new(),
        summary,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn origin_check_refuses_external_domains_and_ssrf_bypasses() {
        assert!(is_allowed_e2e_origin("http://localhost:3000/app"));
        assert!(is_allowed_e2e_origin("http://127.0.0.1:8080/health"));
        assert!(is_allowed_e2e_origin("http://[::1]:8080/api"));
        assert!(is_allowed_e2e_origin("file:///index.html"));
        assert!(!is_allowed_e2e_origin("https://external-api.com/auth"));
        assert!(!is_allowed_e2e_origin("http://attacker.site/exfil"));
        assert!(!is_allowed_e2e_origin("http://localhost:80@evil.com/"));
        assert!(!is_allowed_e2e_origin("http://127.0.0.1:80@evil.com/"));
    }

    #[test]
    fn e2e_suite_reports_unimplemented_without_invented_pass_or_fake_png() {
        let temp = tempfile::tempdir().unwrap();
        let root = Root::new(temp.path().to_path_buf());

        let suite = E2eSuiteConfig {
            name: "Notes App Smoke Test".to_string(),
            base_url: None,
            timeout_ms: Some(5000),
            steps: vec![
                E2eStep::AssertStatusCode {
                    url: "http://localhost:3000/health".to_string(),
                    expected_status: 200,
                },
                E2eStep::Screenshot {
                    output_path: "notes_smoke.png".to_string(),
                },
            ],
        };

        let report = run_e2e_assertion_suite(&root, &suite).expect("suite returns report");
        assert!(!report.ok);
        assert_eq!(report.passed_steps, 0);
        assert!(report.steps[0].details.contains("not implemented"));
        assert!(report.screenshots.is_empty());
        assert!(!temp.path().join(".hadron/screenshots/notes_smoke.png").exists());
    }

    #[test]
    fn e2e_suite_aborts_on_external_origin_violation() {
        let temp = tempfile::tempdir().unwrap();
        let root = Root::new(temp.path().to_path_buf());

        let suite = E2eSuiteConfig {
            name: "Security Boundary Violation Test".to_string(),
            base_url: None,
            timeout_ms: Some(1000),
            steps: vec![E2eStep::Navigate {
                url: "http://localhost:80@evil.corp/steal".to_string(),
            }],
        };

        let report = run_e2e_assertion_suite(&root, &suite).expect("suite runs");
        assert!(!report.ok);
        assert_eq!(report.passed_steps, 0);
        assert!(report.steps[0].details.contains("Origin security violation"));
    }

    #[test]
    fn e2e_suite_rejects_leading_space_file_url_jail_escape() {
        let temp = tempfile::tempdir().unwrap();
        let root = Root::new(temp.path().to_path_buf());

        let suite = E2eSuiteConfig {
            name: "File Jail Escape Test".to_string(),
            base_url: None,
            timeout_ms: Some(1000),
            steps: vec![E2eStep::Navigate {
                url: "  file:///etc/passwd".to_string(),
            }],
        };

        let report = run_e2e_assertion_suite(&root, &suite).expect("suite runs");
        assert!(!report.ok);
        assert!(report.steps[0].details.contains("Path escapes worktree jail"));
    }
}
