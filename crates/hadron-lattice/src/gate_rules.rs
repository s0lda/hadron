//! Schema-versioned declarative project merge-gate rules (`.hadron/rules.json`).
//!
//! Allows any repository (Rust, TypeScript, Python, etc.) to declare custom
//! regex-based merge-gate guards alongside Hadron's built-in invariants.
//! Stored at `<repo>/.hadron/rules.json` (read-only inside quark sandboxes).

use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// Current on-disk schema version for `.hadron/rules.json`.
pub const RULES_SCHEMA_VERSION: u32 = 1;

fn default_true() -> bool {
    true
}

/// Action taken when a [`ProjectGateRule`] matches an added line in a diff.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuleSeverity {
    /// Rejects the merge gate / audit (`Err`).
    #[default]
    Block,
    /// Records a non-blocking warning advisory (`Ok(warnings)`).
    Warn,
}

/// One declarative merge-gate rule in `.hadron/rules.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectGateRule {
    pub id: String,
    pub name: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    pub pattern: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub path_globs: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exclude_globs: Vec<String>,
    #[serde(default)]
    pub skip_tests: bool,
    #[serde(default)]
    pub severity: RuleSeverity,
    #[serde(default)]
    pub message: String,
}

/// On-disk container for `.hadron/rules.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectRulesFile {
    pub schema_version: u32,
    #[serde(default)]
    pub rules: Vec<ProjectGateRule>,
}

impl Default for ProjectRulesFile {
    fn default() -> Self {
        Self {
            schema_version: RULES_SCHEMA_VERSION,
            rules: Vec::new(),
        }
    }
}

/// Resolve the shared `<repo>/.hadron/rules.json` path from a repo root, `.hadron` dir,
/// `field.jsonl` path, or isolated quark worktree.
pub fn rules_file_path(cwd_or_hadron: &Path) -> PathBuf {
    crate::clipboard::resolve_shared_hadron_dir(cwd_or_hadron).join("rules.json")
}

/// Validate a rule ID against `[a-z0-9][a-z0-9_-]{0,63}`.
pub fn validate_rule_id(id: &str) -> Result<(), String> {
    let bytes = id.as_bytes();
    if bytes.is_empty() || bytes.len() > 64 {
        return Err(format!(
            "invalid rule id {id:?}: length must be 1..=64 matching [a-z0-9][a-z0-9_-]{{0,63}}"
        ));
    }
    if !matches!(bytes[0], b'a'..=b'z' | b'0'..=b'9') {
        return Err(format!(
            "invalid rule id {id:?}: must start with lowercase ASCII letter or digit"
        ));
    }
    if !bytes[1..]
        .iter()
        .all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'_' | b'-'))
    {
        return Err(format!(
            "invalid rule id {id:?}: only lowercase ASCII letters, digits, '_' and '-' are allowed"
        ));
    }
    Ok(())
}

fn normalize_glob_str(s: &str) -> String {
    let replaced = s.replace('\\', "/");
    let mut trimmed = replaced.as_str();
    while let Some(rest) = trimmed.strip_prefix("./") {
        trimmed = rest;
    }
    trimmed.to_string()
}

fn match_segment_chars(pat: &str, text: &str) -> bool {
    let p: Vec<char> = pat.chars().collect();
    let t: Vec<char> = text.chars().collect();
    let (mut pi, mut ti) = (0usize, 0usize);
    let (mut star_pi, mut star_ti) = (None, 0usize);

    while ti < t.len() {
        if pi < p.len() && p[pi] == '*' {
            star_pi = Some(pi);
            star_ti = ti;
            pi += 1;
        } else if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if let Some(sp) = star_pi {
            pi = sp + 1;
            star_ti += 1;
            ti = star_ti;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

fn match_segments(pat: &[&str], path: &[&str]) -> bool {
    let (mut pi, mut si) = (0usize, 0usize);
    let (mut star_pi, mut star_si) = (None, 0usize);

    while si < path.len() {
        if pi < pat.len() && pat[pi] == "**" {
            star_pi = Some(pi);
            star_si = si;
            pi += 1;
        } else if pi < pat.len() && match_segment_chars(pat[pi], path[si]) {
            pi += 1;
            si += 1;
        } else if let Some(sp) = star_pi {
            pi = sp + 1;
            star_si += 1;
            si = star_si;
        } else {
            return false;
        }
    }
    while pi < pat.len() && pat[pi] == "**" {
        pi += 1;
    }
    pi == pat.len()
}

/// Pure, dependency-free path glob matcher supporting `*`, `**`, and `?` with
/// `\` normalized to `/`. `*` and `?` do not match across `/`; `**` matches zero
/// or more path segments.
pub fn glob_matches(pattern: &str, path: &str) -> bool {
    let norm_pat = normalize_glob_str(pattern.trim());
    let norm_path = normalize_glob_str(path.trim());
    if norm_pat.is_empty() {
        return norm_path.is_empty();
    }
    let pat_segs: Vec<&str> = norm_pat.split('/').collect();
    let path_segs: Vec<&str> = norm_path.split('/').collect();
    match_segments(&pat_segs, &path_segs)
}

fn validate_loaded_rules(rules: &[ProjectGateRule]) -> Result<(), String> {
    let mut seen = HashSet::with_capacity(rules.len());
    for rule in rules {
        validate_rule_id(&rule.id)?;
        if !seen.insert(rule.id.as_str()) {
            return Err(format!("duplicate gate rule id {:?}", rule.id));
        }
    }
    Ok(())
}

/// Load `.hadron/rules.json` relative to `cwd_or_hadron`.
///
/// Returns an empty [`ProjectRulesFile`] when the file does not exist yet.
/// Fails closed on malformed JSON, `schema_version > RULES_SCHEMA_VERSION`,
/// or invalid/duplicate rule IDs.
pub fn load_project_rules(cwd_or_hadron: &Path) -> Result<ProjectRulesFile, String> {
    let path = rules_file_path(cwd_or_hadron);
    let Some(file) = crate::json_store::read_json_if_exists::<ProjectRulesFile>(&path)? else {
        return Ok(ProjectRulesFile::default());
    };
    crate::json_store::check_schema_version(&path, file.schema_version, RULES_SCHEMA_VERSION)?;
    validate_loaded_rules(&file.rules)?;
    Ok(file)
}

/// Validate and atomically write `.hadron/rules.json` via [`crate::json_store::write_json_atomic`].
pub fn save_project_rules(cwd_or_hadron: &Path, file: &ProjectRulesFile) -> Result<(), String> {
    let path = rules_file_path(cwd_or_hadron);
    crate::json_store::check_schema_version(&path, file.schema_version, RULES_SCHEMA_VERSION)?;

    let mut seen = HashSet::with_capacity(file.rules.len());
    for rule in &file.rules {
        validate_rule_id(&rule.id)?;
        if !seen.insert(rule.id.as_str()) {
            return Err(format!("duplicate gate rule id {:?}", rule.id));
        }
        if rule.name.trim().is_empty() {
            return Err(format!("gate rule {:?} must have a non-empty name", rule.id));
        }
        if rule.pattern.trim().is_empty() {
            return Err(format!("gate rule {:?} must have a non-empty pattern", rule.id));
        }
    }

    let mut payload = file.clone();
    payload.schema_version = RULES_SCHEMA_VERSION;
    crate::json_store::write_json_atomic(&path, &payload)
}

/// Return curated starter rules for `"rust"`, `"typescript"`, `"python"`, or `"general"`.
pub fn starter_preset_rules(preset: &str) -> Result<Vec<ProjectGateRule>, String> {
    match preset.trim().to_ascii_lowercase().as_str() {
        "rust" => Ok(vec![
            ProjectGateRule {
                id: "rust-no-todo-macro".to_string(),
                name: "No todo!()/unimplemented!() stubs".to_string(),
                enabled: true,
                pattern: r"\b(todo|unimplemented)!\s*\(".to_string(),
                path_globs: vec!["**/*.rs".to_string()],
                exclude_globs: Vec::new(),
                skip_tests: true,
                severity: RuleSeverity::Block,
                message: "Replace todo!()/unimplemented!() stubs before merging".to_string(),
            },
            ProjectGateRule {
                id: "rust-no-dbg-macro".to_string(),
                name: "No dbg!() debug macros".to_string(),
                enabled: true,
                pattern: r"\bdbg!\s*\(".to_string(),
                path_globs: vec!["**/*.rs".to_string()],
                exclude_globs: Vec::new(),
                skip_tests: true,
                severity: RuleSeverity::Warn,
                message: "Remove leftover dbg!() macro call".to_string(),
            },
            ProjectGateRule {
                id: "rust-no-eprintln".to_string(),
                name: "No eprintln!() in library crates".to_string(),
                enabled: true,
                pattern: r"\beprintln!\s*\(".to_string(),
                path_globs: vec!["**/*.rs".to_string()],
                exclude_globs: vec![
                    "**/main.rs".to_string(),
                    "**/cli.rs".to_string(),
                    "**/bin/**".to_string(),
                ],
                skip_tests: true,
                severity: RuleSeverity::Warn,
                message: "Prefer structured logging/errors over eprintln!() in library code".to_string(),
            },
        ]),
        "typescript" => Ok(vec![
            ProjectGateRule {
                id: "ts-no-ts-ignore".to_string(),
                name: "No @ts-ignore suppressions".to_string(),
                enabled: true,
                pattern: r"@ts-ignore\b".to_string(),
                path_globs: vec!["**/*.ts".to_string(), "**/*.tsx".to_string()],
                exclude_globs: Vec::new(),
                skip_tests: true,
                severity: RuleSeverity::Block,
                message: "Use @ts-expect-error with an explanation instead of @ts-ignore".to_string(),
            },
            ProjectGateRule {
                id: "ts-no-explicit-any".to_string(),
                name: "Avoid explicit any".to_string(),
                enabled: true,
                pattern: r"(:\s*any\b|\bas\s+any\b)".to_string(),
                path_globs: vec!["**/*.ts".to_string(), "**/*.tsx".to_string()],
                exclude_globs: vec!["**/*.d.ts".to_string()],
                skip_tests: true,
                severity: RuleSeverity::Warn,
                message: "Replace explicit 'any' with a concrete type or 'unknown'".to_string(),
            },
            ProjectGateRule {
                id: "ts-no-console-log".to_string(),
                name: "No console.log/debug".to_string(),
                enabled: true,
                pattern: r"\bconsole\.(log|debug)\s*\(".to_string(),
                path_globs: vec![
                    "**/*.ts".to_string(),
                    "**/*.tsx".to_string(),
                    "**/*.js".to_string(),
                    "**/*.jsx".to_string(),
                ],
                exclude_globs: Vec::new(),
                skip_tests: true,
                severity: RuleSeverity::Warn,
                message: "Remove leftover console.log/debug call".to_string(),
            },
        ]),
        "python" => Ok(vec![
            ProjectGateRule {
                id: "py-no-breakpoint".to_string(),
                name: "No debugger breakpoints".to_string(),
                enabled: true,
                pattern: r"\b(breakpoint|pdb\.set_trace)\s*\(".to_string(),
                path_globs: vec!["**/*.py".to_string()],
                exclude_globs: Vec::new(),
                skip_tests: false,
                severity: RuleSeverity::Block,
                message: "Remove interactive debugger breakpoints before merging".to_string(),
            },
            ProjectGateRule {
                id: "py-no-bare-except".to_string(),
                name: "No bare except:".to_string(),
                enabled: true,
                pattern: r"^\s*except\s*:".to_string(),
                path_globs: vec!["**/*.py".to_string()],
                exclude_globs: Vec::new(),
                skip_tests: true,
                severity: RuleSeverity::Block,
                message: "Catch a specific exception type instead of bare 'except:'".to_string(),
            },
            ProjectGateRule {
                id: "py-no-print".to_string(),
                name: "No bare print() in library modules".to_string(),
                enabled: true,
                pattern: r"\bprint\s*\(".to_string(),
                path_globs: vec!["**/*.py".to_string()],
                exclude_globs: vec!["**/cli.py".to_string(), "**/__main__.py".to_string()],
                skip_tests: true,
                severity: RuleSeverity::Warn,
                message: "Prefer logging over bare print() in library modules".to_string(),
            },
        ]),
        "general" => Ok(vec![
            ProjectGateRule {
                id: "general-no-conflict-markers".to_string(),
                name: "No git merge conflict markers".to_string(),
                enabled: true,
                pattern: r"^(<{7}|={7}|>{7})(\s|$)".to_string(),
                path_globs: Vec::new(),
                exclude_globs: Vec::new(),
                skip_tests: false,
                severity: RuleSeverity::Block,
                message: "Resolve git merge conflict markers before merging".to_string(),
            },
            ProjectGateRule {
                id: "general-no-fixme-xxx".to_string(),
                name: "Flag FIXME/XXX markers".to_string(),
                enabled: true,
                pattern: r"\b(FIXME|XXX)\b".to_string(),
                path_globs: Vec::new(),
                exclude_globs: Vec::new(),
                skip_tests: true,
                severity: RuleSeverity::Warn,
                message: "Address FIXME/XXX marker or track it explicitly".to_string(),
            },
        ]),
        other => Err(format!(
            "unknown starter preset {other:?}; expected one of: rust, typescript, python, general"
        )),
    }
}

/// Format up to `max_rules` enabled rules as single-line directives for prompt injection.
pub fn format_rules_for_prompt(file: &ProjectRulesFile, max_rules: usize) -> Vec<String> {
    if max_rules == 0 {
        return Vec::new();
    }
    file.rules
        .iter()
        .filter(|r| r.enabled)
        .take(max_rules)
        .map(|r| {
            let sev = match r.severity {
                RuleSeverity::Block => "BLOCK",
                RuleSeverity::Warn => "WARN",
            };
            let mut scope_parts = Vec::new();
            if !r.path_globs.is_empty() {
                scope_parts.push(format!("paths: {}", r.path_globs.join(", ")));
            }
            if !r.exclude_globs.is_empty() {
                scope_parts.push(format!("exclude: {}", r.exclude_globs.join(", ")));
            }
            if r.skip_tests {
                scope_parts.push("skip_tests".to_string());
            }
            let scope = if scope_parts.is_empty() {
                String::new()
            } else {
                format!(" ({})", scope_parts.join("; "))
            };
            let msg = if r.message.trim().is_empty() {
                String::new()
            } else {
                format!(" — {}", r.message.trim())
            };
            format!("[{sev}] `{}` ({}){scope}: forbid `{}`{msg}", r.id, r.name, r.pattern)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    fn sample_rule(id: &str) -> ProjectGateRule {
        ProjectGateRule {
            id: id.to_string(),
            name: "No todo".to_string(),
            enabled: true,
            pattern: r"todo!\(".to_string(),
            path_globs: vec!["**/*.rs".to_string()],
            exclude_globs: vec!["**/examples/**".to_string()],
            skip_tests: true,
            severity: RuleSeverity::Block,
            message: "Finish implementation".to_string(),
        }
    }

    #[test]
    fn schema_roundtrip_and_worktree_path_resolution() {
        let repo = tempdir().unwrap();
        let wt = repo.path().join(".hadron").join("trees").join("acp-agy");
        std::fs::create_dir_all(&wt).unwrap();

        assert_eq!(
            rules_file_path(&wt),
            repo.path().join(".hadron").join("rules.json")
        );
        assert_eq!(
            rules_file_path(repo.path()),
            repo.path().join(".hadron").join("rules.json")
        );

        // Missing file loads cleanly as empty default.
        let empty = load_project_rules(&wt).unwrap();
        assert_eq!(empty, ProjectRulesFile::default());

        let file = ProjectRulesFile {
            schema_version: RULES_SCHEMA_VERSION,
            rules: vec![sample_rule("no-todo")],
        };
        save_project_rules(repo.path(), &file).unwrap();

        let loaded = load_project_rules(&wt).unwrap();
        assert_eq!(loaded, file);
    }

    #[test]
    fn forward_version_and_corrupt_json_fail_closed() {
        let repo = tempdir().unwrap();
        let path = rules_file_path(repo.path());
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();

        std::fs::write(&path, r#"{"schema_version": 99, "rules": []}"#).unwrap();
        let err = load_project_rules(repo.path()).unwrap_err();
        assert!(err.contains("schema_version 99"), "got: {err}");

        std::fs::write(&path, "{not valid json").unwrap();
        let err = load_project_rules(repo.path()).unwrap_err();
        assert!(err.contains("parse "), "got: {err}");
    }

    #[test]
    fn validate_rule_id_enforces_pattern_and_save_rejects_bad_inputs() {
        for ok in ["a", "0", "rust-no-todo", "rule_123", &"a".repeat(64)] {
            assert!(validate_rule_id(ok).is_ok(), "{ok:?} must be valid");
        }
        for bad in [
            "",
            "-starts-dash",
            "_starts-under",
            "UpperCase",
            "has space",
            "has/slash",
            "has.dot",
            &"a".repeat(65),
        ] {
            assert!(validate_rule_id(bad).is_err(), "{bad:?} must be rejected");
        }

        let repo = tempdir().unwrap();
        let mut bad_file = ProjectRulesFile {
            schema_version: RULES_SCHEMA_VERSION,
            rules: vec![sample_rule("BadId")],
        };
        assert!(save_project_rules(repo.path(), &bad_file).is_err());

        bad_file.rules = vec![sample_rule("dup"), sample_rule("dup")];
        assert!(save_project_rules(repo.path(), &bad_file).is_err());

        bad_file.rules = vec![ProjectGateRule {
            name: "   ".to_string(),
            ..sample_rule("ok-id")
        }];
        assert!(save_project_rules(repo.path(), &bad_file).is_err());

        bad_file.rules = vec![ProjectGateRule {
            pattern: String::new(),
            ..sample_rule("ok-id")
        }];
        assert!(save_project_rules(repo.path(), &bad_file).is_err());
    }

    #[test]
    fn glob_matches_handles_wildcards_double_star_question_and_backslashes() {
        assert!(glob_matches("*.rs", "lib.rs"));
        assert!(!glob_matches("*.rs", "src/lib.rs"));
        assert!(glob_matches("**/*.rs", "lib.rs"));
        assert!(glob_matches("**/*.rs", "crates/foo/src/lib.rs"));
        assert!(glob_matches("crates/**/*.rs", r"crates\foo\src\lib.rs"));
        assert!(!glob_matches("src/*.rs", "src/nested/lib.rs"));
        assert!(glob_matches("src/**", "src/a/b.ts"));
        assert!(glob_matches("src/??.ts", "src/ab.ts"));
        assert!(!glob_matches("src/??.ts", "src/abc.ts"));
        assert!(!glob_matches("src/??.ts", "src/a/b.ts"));
        assert!(glob_matches("**/*.test.ts", "web/src/app.test.ts"));
    }

    #[test]
    fn starter_presets_and_prompt_formatting() {
        for preset in ["rust", "typescript", "python", "general"] {
            let rules = starter_preset_rules(preset).unwrap();
            assert!(!rules.is_empty(), "{preset} must have starter rules");
            for r in &rules {
                validate_rule_id(&r.id).unwrap();
            }
        }
        assert!(starter_preset_rules("unknown-lang").is_err());

        let mut disabled = sample_rule("disabled-rule");
        disabled.enabled = false;
        let file = ProjectRulesFile {
            schema_version: RULES_SCHEMA_VERSION,
            rules: vec![sample_rule("enabled-rule"), disabled],
        };
        let lines = format_rules_for_prompt(&file, 10);
        assert_eq!(lines.len(), 1);
        assert!(lines[0].contains("[BLOCK] `enabled-rule`"));
        assert!(lines[0].contains("skip_tests"));
    }
}
