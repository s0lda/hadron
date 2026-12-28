//! Pure logic for the `secret_vault` tool family.
//! Sandboxed credential proxy, log/text secret masking, and repo secret leak detection.

use std::fs;
use std::path::Path;
use serde::{Deserialize, Serialize};

use crate::file::{resolve_jailed_path, ForgeError, Root};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SecretVaultAction {
    MaskText,
    AuditRepo,
    VerifyClean,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SecretFinding {
    pub file: String,
    pub line: usize,
    pub secret_type: String,
    pub masked_snippet: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SecretVaultReport {
    pub findings: Vec<SecretFinding>,
    pub masked_text: Option<String>,
    pub is_clean: bool,
    pub summary: String,
}

use hadron_lattice::secrets::{find_secret_matches, SecretPatternKind};

/// Mask potential secrets inside a string using the SSOT
/// [`hadron_lattice::secrets::SECRET_PATTERNS`] registry.
pub fn mask_secrets(input: &str) -> String {
    let matches = find_secret_matches(input);
    if matches.is_empty() {
        return input.to_string();
    }

    let mut out = String::with_capacity(input.len());
    let mut cursor = 0;
    for m in matches {
        if m.start < cursor {
            continue;
        }
        match m.pattern.kind {
            SecretPatternKind::ApiToken | SecretPatternKind::AwsKey => {
                out.push_str(&input[cursor..m.start]);
                let token_len = m.end - m.start;
                if token_len > m.pattern.prefix.len() {
                    out.push_str(&format!(
                        "{}[REDACTED_SECRET_{}B]",
                        m.pattern.prefix,
                        token_len - m.pattern.prefix.len()
                    ));
                } else {
                    out.push_str(&input[m.start..m.end]);
                }
                cursor = m.end;
            }
            SecretPatternKind::PrivateKeyHeader => {
                out.push_str(&input[cursor..m.start]);
                out.push_str("[REDACTED_PRIVATE_KEY]");
                cursor = m.end;
            }
            SecretPatternKind::EnvVarName => {}
        }
    }
    out.push_str(&input[cursor..]);
    out
}

/// Scan a single string or file lines for leaked secrets using the SSOT
/// [`hadron_lattice::secrets::SECRET_PATTERNS`] registry.
pub fn scan_for_secrets(file_rel: &str, content: &str) -> Vec<SecretFinding> {
    let mut findings = Vec::new();
    for (line_no, line) in content.lines().enumerate() {
        for m in find_secret_matches(line) {
            if matches!(m.pattern.kind, SecretPatternKind::EnvVarName) {
                continue;
            }
            findings.push(SecretFinding {
                file: file_rel.to_string(),
                line: line_no + 1,
                secret_type: m.pattern.label.to_string(),
                masked_snippet: mask_secrets(line.trim()),
            });
        }
    }
    findings
}

/// Audit repo files for hardcoded secrets.
pub fn audit_directory_for_secrets(root: &Root, scan_paths: Option<Vec<String>>) -> Result<Vec<SecretFinding>, ForgeError> {
    let mut all_findings = Vec::new();
    let paths_to_check = match scan_paths {
        Some(p) => p,
        None => vec![
            "src".to_string(),
            "crates".to_string(),
            "config".to_string(),
            "tests".to_string(),
        ],
    };

    for target in paths_to_check {
        let abs = match resolve_jailed_path(root, &target) {
            Ok(p) => p,
            Err(_) => continue,
        };

        if abs.is_file() {
            if let Ok(content) = hadron_lattice::json_store::read_bounded_utf8(
                &abs,
                crate::file::MAX_FORGE_FILE_BYTES,
            ) {
                all_findings.extend(scan_for_secrets(&target, &content));
            }
        } else if abs.is_dir() {
            for entry in walkdir_simple(&abs) {
                if let Ok(content) = hadron_lattice::json_store::read_bounded_utf8(
                    &entry,
                    crate::file::MAX_FORGE_FILE_BYTES,
                ) {
                    let rel = entry.strip_prefix(root.path()).unwrap_or(&entry).to_string_lossy();
                    all_findings.extend(scan_for_secrets(&rel, &content));
                }
            }
        }
    }

    Ok(all_findings)
}

fn walkdir_simple(dir: &Path) -> Vec<std::path::PathBuf> {
    let mut files = Vec::new();
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                if !name.starts_with('.') && name != "target" && name != "node_modules" {
                    files.extend(walkdir_simple(&path));
                }
            } else if path.is_file() {
                files.push(path);
            }
        }
    }
    files
}

pub fn run_secret_vault(
    root: &Root,
    action: SecretVaultAction,
    text: Option<&str>,
    scan_paths: Option<Vec<String>>,
) -> Result<SecretVaultReport, ForgeError> {
    match action {
        SecretVaultAction::MaskText => {
            let raw = text.unwrap_or_default();
            let masked = mask_secrets(raw);
            Ok(SecretVaultReport {
                findings: vec![],
                masked_text: Some(masked),
                is_clean: true,
                summary: "Text sanitized and sensitive credentials masked successfully.".to_string(),
            })
        }
        SecretVaultAction::AuditRepo | SecretVaultAction::VerifyClean => {
            let findings = audit_directory_for_secrets(root, scan_paths)?;
            let is_clean = findings.is_empty();
            let summary = if is_clean {
                "Secret Audit Clean: No unmasked API keys, tokens, or private credentials detected in audited paths.".to_string()
            } else {
                format!("Secret Audit Warning: Found {} potential leaked secret(s) in codebase!", findings.len())
            };
            Ok(SecretVaultReport {
                findings,
                masked_text: None,
                is_clean,
                summary,
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mask_secrets_redacts_known_keys() {
        let text = "My token is ghp_1234567890abcdef1234567890 and key is AIzaSyDummyKeyXYZ123 end.";
        let masked = mask_secrets(text);
        assert!(!masked.contains("ghp_1234567890abcdef1234567890"));
        assert!(!masked.contains("AIzaSyDummyKeyXYZ123"));
        assert!(masked.contains("ghp_[REDACTED_SECRET_"));
        assert!(masked.contains("AIzaSy[REDACTED_SECRET_"));
    }
}
