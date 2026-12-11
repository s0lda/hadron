//! Tightly scoped inline audit waivers (`// hadron-allow(<rule-id>): <reason>`).
//!
//! Waivers allow opting out a single production line from a specific non-secret
//! `RedTeamAuditor` or `InvariantLinter` finding when a human-auditable rationale
//! is documented inline.
//!
//! **Security invariants (Rule 7):**
//! - Secret detection rules (`SecretLeak`, `SEC001..SEC003`, or any rule whose
//!   normalized identifier references a secret/credential/private-key) can NEVER
//!   be waived.
//! - Wildcard waivers (`*`, `all`, `any`) are forbidden; each waiver must name
//!   the exact rule being waived.
//! - A non-empty, alphanumeric justification reason after `):` is mandatory;
//!   waivers with missing or blank reasons are rejected.

/// A validated inline audit waiver extracted from a line comment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InlineWaiver {
    pub rule_id: String,
    pub reason: String,
}

/// Normalize a rule name or identifier to canonical kebab-case for matching.
///
/// Examples:
/// - `"PathTraversal"` -> `"path-traversal"`
/// - `"Path Traversal"` -> `"path-traversal"`
/// - `"Backend Unbounded Subprocess Guard"` -> `"backend-unbounded-subprocess-guard"`
/// - `"no_unwrap"` -> `"no-unwrap"`
pub fn normalize_rule_id(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut prev_sep = true;
    let mut prev_lower = false;

    for ch in raw.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            if ch.is_ascii_uppercase() && prev_lower && !prev_sep {
                out.push('-');
            }
            out.push(ch.to_ascii_lowercase());
            prev_lower = ch.is_ascii_lowercase() || ch.is_ascii_digit();
            prev_sep = false;
        } else if !prev_sep {
            out.push('-');
            prev_sep = true;
            prev_lower = false;
        }
    }

    while out.ends_with('-') {
        out.pop();
    }
    out
}

/// Returns `true` if `normalized_rule_id` is forbidden from ever being waived.
pub fn is_waiver_forbidden_rule(rule_id: &str) -> bool {
    let norm = normalize_rule_id(rule_id);
    if norm.is_empty() || matches!(norm.as_str(), "all" | "any") || rule_id.contains('*') {
        return true;
    }
    norm.contains("secret")
        || norm.contains("credential")
        || norm.contains("private-key")
        || norm.starts_with("sec001")
        || norm.starts_with("sec002")
        || norm.starts_with("sec003")
}

/// Extract the comment portion of a source line (`// ...` or `# ...`), skipping
/// `//` or `#` inside quoted string literals.
fn extract_line_comment(line: &str) -> Option<&str> {
    let bytes = line.as_bytes();
    let mut i = 0;
    let mut in_double = false;
    let mut in_single = false;
    let mut escaped = false;

    while i < bytes.len() {
        let b = bytes[i];
        if in_double {
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == b'"' {
                in_double = false;
            }
            i += 1;
            continue;
        }
        if in_single {
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == b'\'' {
                in_single = false;
            }
            i += 1;
            continue;
        }

        if b == b'"' {
            in_double = true;
            i += 1;
            continue;
        }
        if b == b'\'' {
            // Only treat `'x'` / `'\n'` char literals as quoted, not Rust lifetimes (`'a`).
            if i + 2 < bytes.len() && (bytes[i + 2] == b'\'' || (bytes[i + 1] == b'\\' && i + 3 < bytes.len())) {
                in_single = true;
                i += 1;
                continue;
            }
        }
        if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
            return Some(&line[i + 2..]);
        }
        if b == b'#' && !line[i..].starts_with("#[") && !line[i..].starts_with("#![") {
            return Some(&line[i + 1..]);
        }
        i += 1;
    }
    None
}

/// Parse a valid `hadron-allow(<rule-id>): <non-empty reason>` waiver from a line's comment.
pub fn parse_inline_waiver(line: &str) -> Option<InlineWaiver> {
    let comment = extract_line_comment(line)?;
    let marker = "hadron-allow(";
    let start = comment.find(marker)? + marker.len();
    let rest = &comment[start..];
    let close = rest.find("):")?;
    let raw_rule = rest[..close].trim();
    if raw_rule.is_empty() || is_waiver_forbidden_rule(raw_rule) {
        return None;
    }

    let reason = rest[close + 2..].trim();
    if reason.len() < 3 || !reason.chars().any(|c| c.is_ascii_alphanumeric()) {
        return None;
    }

    let rule_id = normalize_rule_id(raw_rule);
    if rule_id.is_empty() || is_waiver_forbidden_rule(&rule_id) {
        return None;
    }

    Some(InlineWaiver {
        rule_id,
        reason: reason.to_string(),
    })
}

/// Returns `true` if `line` carries a valid inline waiver matching `rule_id_or_name`
/// (and `rule_id_or_name` is permitted to be waived).
pub fn line_waives_rule(line: &str, rule_id_or_name: &str) -> bool {
    if is_waiver_forbidden_rule(rule_id_or_name) {
        return false;
    }
    let Some(waiver) = parse_inline_waiver(line) else {
        return false;
    };
    waiver.rule_id == normalize_rule_id(rule_id_or_name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_camel_and_spaced_rule_names() {
        assert_eq!(normalize_rule_id("PathTraversal"), "path-traversal");
        assert_eq!(normalize_rule_id("Path Traversal"), "path-traversal");
        assert_eq!(
            normalize_rule_id("Backend Unbounded Subprocess Guard"),
            "backend-unbounded-subprocess-guard"
        );
        assert_eq!(normalize_rule_id("no_unwrap"), "no-unwrap");
    }

    #[test]
    fn parses_valid_waiver_with_reason() {
        let line = r#"let p = base.join("../sibling"); // hadron-allow(path-traversal): canonicalized against repo root below"#;
        let w = parse_inline_waiver(line).expect("valid waiver");
        assert_eq!(w.rule_id, "path-traversal");
        assert_eq!(w.reason, "canonicalized against repo root below");
        assert!(line_waives_rule(line, "PathTraversal"));
        assert!(line_waives_rule(line, "path-traversal"));
        assert!(!line_waives_rule(line, "command-injection"));
    }

    #[test]
    fn rejects_blank_missing_wildcard_and_secret_waivers() {
        assert!(parse_inline_waiver("let x = 1; // hadron-allow(path-traversal):   ").is_none());
        assert!(parse_inline_waiver("let x = 1; // hadron-allow(path-traversal): --").is_none());
        assert!(parse_inline_waiver("let x = 1; // hadron-allow(path-traversal)").is_none());
        assert!(parse_inline_waiver("let x = 1; // hadron-allow(*): skip everything").is_none());
        assert!(parse_inline_waiver("let x = 1; // hadron-allow(all): skip everything").is_none());
        assert!(parse_inline_waiver("let x = 1; // hadron-allow(secret-leak): test key").is_none());
        assert!(parse_inline_waiver("let x = 1; // hadron-allow(SecretLeak): test key").is_none());
        assert!(!line_waives_rule(
            "let x = 1; // hadron-allow(secret-leak): test key",
            "SecretLeak"
        ));
    }

    #[test]
    fn ignores_directive_inside_string_literal() {
        let line = r#"let s = "// hadron-allow(path-traversal): fake inside string";"#;
        assert!(parse_inline_waiver(line).is_none());
    }
}
