//! Low-Level Transport Secret Masker.
//!
//! Masks API keys, private credentials, and high-entropy secret tokens in raw NDJSON
//! streams and log payloads before they are persisted to disk or sent across the bus.

use serde_json::Value;

pub struct TransportScrubber;

impl TransportScrubber {
    /// Mask potential secrets from a text string using the SSOT
    /// [`crate::secrets::SECRET_PATTERNS`] registry.
    pub fn scrub_string(input: &str) -> String {
        let matches = crate::secrets::find_secret_matches(input);
        if matches.is_empty() {
            return input.to_string();
        }

        let mut out = String::with_capacity(input.len());
        let mut cursor = 0;
        for m in matches {
            if !m.pattern.scrub_in_transport {
                continue;
            }
            if m.start < cursor {
                continue;
            }
            out.push_str(&input[cursor..m.start]);
            match m.pattern.kind {
                crate::secrets::SecretPatternKind::PrivateKeyHeader => {
                    out.push_str("[REDACTED_PRIVATE_KEY_HEADER]");
                }
                crate::secrets::SecretPatternKind::ApiToken
                | crate::secrets::SecretPatternKind::AwsKey => {
                    out.push_str("[REDACTED_SECRET]");
                }
                crate::secrets::SecretPatternKind::EnvVarName => {
                    out.push_str(&input[m.start..m.end]);
                }
            }
            cursor = m.end;
        }
        out.push_str(&input[cursor..]);
        out
    }

    /// Recursively scrub strings inside JSON values.
    pub fn scrub_json(value: &mut Value) {
        match value {
            Value::String(s) => {
                *s = Self::scrub_string(s);
            }
            Value::Array(arr) => {
                for item in arr {
                    Self::scrub_json(item);
                }
            }
            Value::Object(map) => {
                for (k, v) in map {
                    let key_lower = k.to_lowercase();
                    if key_lower.contains("secret")
                        || key_lower.contains("password")
                        || key_lower.contains("token")
                        || key_lower.contains("authorization")
                    {
                        if let Value::String(_) = v {
                            *v = Value::String("[REDACTED_KEY_VALUE]".to_string());
                            continue;
                        }
                    }
                    Self::scrub_json(v);
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_scrub_string_patterns() {
        let raw = "Authorization: Bearer sk-ant-api03-abcdef1234567890abcdef1234567890\nAlso ghp_1234567890abcdef1234567890abcdef1234";
        let scrubbed = TransportScrubber::scrub_string(raw);
        assert!(!scrubbed.contains("sk-ant-api03"));
        assert!(!scrubbed.contains("ghp_1234567890"));
        assert!(scrubbed.contains("[REDACTED_SECRET]"));
    }

    #[test]
    fn test_scrub_json_recursive() {
        let mut json = serde_json::json!({
            "api_token": "super_secret_password_123",
            "nested": {
                "message": "Here is the key: sk-abcdef1234567890abcdef1234567890"
            }
        });

        TransportScrubber::scrub_json(&mut json);
        assert_eq!(json["api_token"], "[REDACTED_KEY_VALUE]");
        assert!(!json["nested"]["message"].as_str().unwrap().contains("sk-abcdef"));
        assert!(json["nested"]["message"].as_str().unwrap().contains("[REDACTED_SECRET]"));
    }

    #[test]
    fn test_scrub_string_does_not_redact_hyphenated_prose_words() {
        let prose = "Interactive Task-Dependency-Visualizer and disk-backed-storage with risk-mitigation-plan";
        let scrubbed = TransportScrubber::scrub_string(prose);
        assert_eq!(scrubbed, prose);
        assert!(!scrubbed.contains("[REDACTED_SECRET]"));
    }
}
