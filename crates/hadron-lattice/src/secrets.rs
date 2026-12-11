use crate::QuarkId;

/// Where per-seat secret env-var VALUES live. Values are keyed by (seat id, var
/// name); the account string is `"{seat}/{var}"` under a single service `"hadron"`.
/// Implementors persist to a real credential store (OS keychain) or, in tests, to
/// memory. NO implementation writes values to `team.json` or any plaintext file.
pub trait SecretStore: Send + Sync {
    /// The stored value for (seat, var), or `None` if unset. `Err` only on a
    /// backend failure (e.g. no credential service) — an absent key is `Ok(None)`.
    fn get(&self, seat: &QuarkId, var: &str) -> anyhow::Result<Option<String>>;
    /// Store (or overwrite) the value for (seat, var).
    fn set(&self, seat: &QuarkId, var: &str, value: &str) -> anyhow::Result<()>;
    /// Remove (seat, var); removing an absent key is Ok (idempotent).
    fn delete(&self, seat: &QuarkId, var: &str) -> anyhow::Result<()>;
}

/// The account key a backend uses for (seat, var): `"{seat}/{var}"`. Public so the
/// keyring impl and tests share ONE format (SSOT).
pub fn account_key(seat: &QuarkId, var: &str) -> String {
    format!("{}/{}", seat.as_str(), var)
}

/// In-memory `SecretStore` for tests — NEVER touches a real keychain. Interior
/// mutability so it can be shared behind `&`.
#[derive(Default)]
pub struct MemoryStore {
    inner: std::sync::Mutex<std::collections::HashMap<String, String>>,
}

impl MemoryStore {
    pub fn new() -> Self {
        Self::default()
    }
}

// Values are secrets: never let a derived/auto Debug print them. This impl
// redacts by construction — it only ever shows the key count.
impl std::fmt::Debug for MemoryStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let len = self.inner.lock().map(|m| m.len()).unwrap_or(0);
        f.debug_struct("MemoryStore")
            .field("entries", &len)
            .finish()
    }
}

impl SecretStore for MemoryStore {
    fn get(&self, seat: &QuarkId, var: &str) -> anyhow::Result<Option<String>> {
        let key = account_key(seat, var);
        let map = self
            .inner
            .lock()
            .map_err(|_| anyhow::anyhow!("MemoryStore mutex poisoned"))?;
        Ok(map.get(&key).cloned())
    }

    fn set(&self, seat: &QuarkId, var: &str, value: &str) -> anyhow::Result<()> {
        let key = account_key(seat, var);
        let mut map = self
            .inner
            .lock()
            .map_err(|_| anyhow::anyhow!("MemoryStore mutex poisoned"))?;
        map.insert(key, value.to_string());
        Ok(())
    }

    fn delete(&self, seat: &QuarkId, var: &str) -> anyhow::Result<()> {
        let key = account_key(seat, var);
        let mut map = self
            .inner
            .lock()
            .map_err(|_| anyhow::anyhow!("MemoryStore mutex poisoned"))?;
        map.remove(&key);
        Ok(())
    }
}

/// Category of a canonical secret signature.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SecretPatternKind {
    ApiToken,
    AwsKey,
    PrivateKeyHeader,
    EnvVarName,
}

/// Single Source of Truth (Rule 3) secret signature shared across transport scrubbing,
/// pre-gate RedTeam diff audits, `secret_vault`, and `security_audit`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SecretPattern {
    pub prefix: &'static str,
    pub label: &'static str,
    pub kind: SecretPatternKind,
    /// Minimum total token length (including `prefix`) for word-bounded token matches.
    /// `0` indicates an exact header or identifier marker rather than a prefixed token.
    pub min_token_len: usize,
    /// Whether `TransportScrubber` masks this pattern in raw stream payloads.
    pub scrub_in_transport: bool,
}

/// A matched secret span in a text buffer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SecretMatch {
    pub pattern: &'static SecretPattern,
    pub start: usize,
    pub end: usize,
}

/// Canonical secret signatures (constructed via `concat!` so source definitions never
/// masquerade as literal credentials in external substring scanners).
pub const SECRET_PATTERNS: &[SecretPattern] = &[
    SecretPattern {
        prefix: concat!("sk-", "ant-"),
        label: "Anthropic API Key",
        kind: SecretPatternKind::ApiToken,
        min_token_len: 15,
        scrub_in_transport: true,
    },
    SecretPattern {
        prefix: concat!("sk-", "proj-"),
        label: "OpenAI Project Key",
        kind: SecretPatternKind::ApiToken,
        min_token_len: 16,
        scrub_in_transport: true,
    },
    SecretPattern {
        prefix: concat!("github_", "pat_"),
        label: "GitHub Fine-Grained PAT",
        kind: SecretPatternKind::ApiToken,
        min_token_len: 20,
        scrub_in_transport: true,
    },
    SecretPattern {
        prefix: concat!("gh", "p_"),
        label: "GitHub Personal Access Token",
        kind: SecretPatternKind::ApiToken,
        min_token_len: 16,
        scrub_in_transport: true,
    },
    SecretPattern {
        prefix: concat!("gh", "o_"),
        label: "GitHub OAuth Token",
        kind: SecretPatternKind::ApiToken,
        min_token_len: 16,
        scrub_in_transport: true,
    },
    SecretPattern {
        prefix: concat!("gl", "pat-"),
        label: "GitLab Personal Access Token",
        kind: SecretPatternKind::ApiToken,
        min_token_len: 14,
        scrub_in_transport: true,
    },
    SecretPattern {
        prefix: concat!("AIza", "Sy"),
        label: "Google Gemini API Key",
        kind: SecretPatternKind::ApiToken,
        min_token_len: 16,
        scrub_in_transport: true,
    },
    SecretPattern {
        prefix: concat!("xox", "b-"),
        label: "Slack Bot Token",
        kind: SecretPatternKind::ApiToken,
        min_token_len: 14,
        scrub_in_transport: true,
    },
    SecretPattern {
        prefix: concat!("xox", "p-"),
        label: "Slack User Token",
        kind: SecretPatternKind::ApiToken,
        min_token_len: 14,
        scrub_in_transport: true,
    },
    SecretPattern {
        prefix: concat!("s", "k-"),
        label: "OpenAI API Key",
        kind: SecretPatternKind::ApiToken,
        min_token_len: 20,
        scrub_in_transport: true,
    },
    SecretPattern {
        prefix: concat!("AK", "IA"),
        label: "AWS Access Key ID",
        kind: SecretPatternKind::AwsKey,
        min_token_len: 16,
        scrub_in_transport: true,
    },
    SecretPattern {
        prefix: concat!("AS", "IA"),
        label: "AWS Temporary Access Key",
        kind: SecretPatternKind::AwsKey,
        min_token_len: 16,
        scrub_in_transport: true,
    },
    SecretPattern {
        prefix: concat!("-----BEGIN ", "PRIVATE KEY-----"),
        label: "RSA/Ed25519 Private Key",
        kind: SecretPatternKind::PrivateKeyHeader,
        min_token_len: 0,
        scrub_in_transport: true,
    },
    SecretPattern {
        prefix: concat!("-----BEGIN RSA ", "PRIVATE KEY-----"),
        label: "RSA Private Key",
        kind: SecretPatternKind::PrivateKeyHeader,
        min_token_len: 0,
        scrub_in_transport: true,
    },
    SecretPattern {
        prefix: concat!("-----BEGIN OPENSSH ", "PRIVATE KEY-----"),
        label: "OpenSSH Private Key",
        kind: SecretPatternKind::PrivateKeyHeader,
        min_token_len: 0,
        scrub_in_transport: true,
    },
    SecretPattern {
        prefix: concat!("AWS_SECRET_", "ACCESS_KEY"),
        label: "AWS Secret Access Key Variable",
        kind: SecretPatternKind::EnvVarName,
        min_token_len: 0,
        scrub_in_transport: false,
    },
];

fn is_token_body_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'-'
}

fn is_aws_key_byte(b: u8) -> bool {
    b.is_ascii_uppercase() || b.is_ascii_digit()
}

/// Find all non-overlapping matches of [`SECRET_PATTERNS`] in `text`, ordered by
/// start offset (more-specific patterns earlier in [`SECRET_PATTERNS`] win on ties).
pub fn find_secret_matches(text: &str) -> Vec<SecretMatch> {
    let bytes = text.as_bytes();
    let mut raw: Vec<(usize, usize, usize, &'static SecretPattern)> = Vec::new();

    for (priority, pat) in SECRET_PATTERNS.iter().enumerate() {
        let mut cursor = 0;
        while let Some(rel) = text[cursor..].find(pat.prefix) {
            let start = cursor + rel;
            match pat.kind {
                SecretPatternKind::PrivateKeyHeader => {
                    let end = start + pat.prefix.len();
                    raw.push((start, end, priority, pat));
                    cursor = end;
                }
                SecretPatternKind::EnvVarName => {
                    let end = start + pat.prefix.len();
                    let left_ok =
                        start == 0 || (!bytes[start - 1].is_ascii_alphanumeric() && bytes[start - 1] != b'_');
                    let right_ok =
                        end == bytes.len() || (!bytes[end].is_ascii_alphanumeric() && bytes[end] != b'_');
                    if left_ok && right_ok {
                        raw.push((start, end, priority, pat));
                    }
                    cursor = end;
                }
                SecretPatternKind::ApiToken => {
                    let left_ok = start == 0 || !bytes[start - 1].is_ascii_alphanumeric();
                    let mut end = start + pat.prefix.len();
                    while end < bytes.len() && is_token_body_byte(bytes[end]) {
                        end += 1;
                    }
                    let token = &text[start..end];
                    let generic_sk_ok = if pat.prefix == concat!("s", "k-") {
                        // Require at least one digit or high length for generic `sk-`
                        // to avoid false positives on long kebab-case identifiers.
                        token.bytes().any(|b| b.is_ascii_digit()) || token.len() >= 32
                    } else {
                        true
                    };
                    if left_ok && token.len() >= pat.min_token_len && generic_sk_ok {
                        raw.push((start, end, priority, pat));
                    }
                    cursor = end.max(start + 1);
                }
                SecretPatternKind::AwsKey => {
                    let left_ok = start == 0 || !bytes[start - 1].is_ascii_alphanumeric();
                    let mut end = start + pat.prefix.len();
                    while end < bytes.len() && is_aws_key_byte(bytes[end]) {
                        end += 1;
                    }
                    let token = &text[start..end];
                    if left_ok && token.len() >= pat.min_token_len {
                        raw.push((start, end, priority, pat));
                    }
                    cursor = end.max(start + 1);
                }
            }
        }
    }

    // Sort by start offset, then pattern priority (more specific first), then longer span.
    raw.sort_by(|a, b| {
        a.0.cmp(&b.0)
            .then_with(|| a.2.cmp(&b.2))
            .then_with(|| b.1.cmp(&a.1))
    });

    let mut out = Vec::new();
    let mut last_end = 0;
    for (start, end, _, pat) in raw {
        if start >= last_end {
            out.push(SecretMatch {
                pattern: pat,
                start,
                end,
            });
            last_end = end;
        }
    }
    out
}

/// Returns `true` if `text` contains any secret signature from [`SECRET_PATTERNS`].
pub fn contains_secret(text: &str) -> bool {
    !find_secret_matches(text).is_empty()
}

/// Single Source of Truth (Rule 3) classifier for test file paths across Rust,
/// TypeScript/JavaScript, Go, and Python.
///
/// Explicitly avoids naive substring matching (`path.contains("test")`) so production
/// filenames like `latest.rs`, `attest.rs`, or `contest.rs` are never misclassified.
pub fn is_test_path(path: &str) -> bool {
    let norm = path.replace('\\', "/").to_ascii_lowercase();
    let trimmed = norm.trim_start_matches("./");
    if trimmed.starts_with("tests/")
        || trimmed.contains("/tests/")
        || trimmed.starts_with("test/")
        || trimmed.contains("/test/")
        || trimmed.starts_with("__tests__/")
        || trimmed.contains("/__tests__/")
        || trimmed.starts_with("spec/")
        || trimmed.contains("/spec/")
    {
        return true;
    }

    let file_name = trimmed.rsplit('/').next().unwrap_or(trimmed);
    if file_name == "tests.rs"
        || file_name.ends_with("_test.rs")
        || file_name.ends_with("_tests.rs")
    {
        return true;
    }

    const TEST_SUFFIXES: [&str; 12] = [
        ".test.ts",
        ".test.tsx",
        ".test.js",
        ".test.jsx",
        ".test.mjs",
        ".test.cjs",
        ".spec.ts",
        ".spec.tsx",
        ".spec.js",
        ".spec.jsx",
        "_test.go",
        "_test.py",
    ];
    if TEST_SUFFIXES.iter().any(|s| file_name.ends_with(s)) {
        return true;
    }
    file_name.starts_with("test_") && file_name.ends_with(".py")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn account_key_is_seat_slash_var() {
        assert_eq!(
            account_key(&QuarkId::new("acp-agy"), "GEMINI_API_KEY"),
            "acp-agy/GEMINI_API_KEY"
        );
    }

    #[test]
    fn memory_store_round_trips() {
        let store = MemoryStore::new();
        let seat = QuarkId::new("acp-agy");
        store.set(&seat, "GEMINI_API_KEY", "secret-value").unwrap();
        assert_eq!(
            store.get(&seat, "GEMINI_API_KEY").unwrap(),
            Some("secret-value".to_string())
        );
    }

    #[test]
    fn memory_store_get_absent_is_none() {
        let store = MemoryStore::new();
        let seat = QuarkId::new("acp-agy");
        assert_eq!(store.get(&seat, "GEMINI_API_KEY").unwrap(), None);
    }

    #[test]
    fn memory_store_isolates_by_seat_and_var() {
        let store = MemoryStore::new();
        let seat_a = QuarkId::new("seat-a");
        let seat_b = QuarkId::new("seat-b");
        store.set(&seat_a, "VAR", "x").unwrap();
        store.set(&seat_b, "VAR", "y").unwrap();
        store.set(&seat_a, "OTHER", "z").unwrap();

        assert_eq!(store.get(&seat_a, "VAR").unwrap(), Some("x".to_string()));
        assert_eq!(store.get(&seat_b, "VAR").unwrap(), Some("y".to_string()));
        assert_eq!(store.get(&seat_a, "OTHER").unwrap(), Some("z".to_string()));
        assert_eq!(store.get(&seat_b, "OTHER").unwrap(), None);
    }

    #[test]
    fn memory_store_delete_is_idempotent() {
        let store = MemoryStore::new();
        let seat = QuarkId::new("acp-agy");

        // Deleting an absent key is Ok.
        store.delete(&seat, "GEMINI_API_KEY").unwrap();

        store.set(&seat, "GEMINI_API_KEY", "secret-value").unwrap();
        store.delete(&seat, "GEMINI_API_KEY").unwrap();
        assert_eq!(store.get(&seat, "GEMINI_API_KEY").unwrap(), None);
    }

    #[test]
    fn memory_store_overwrite() {
        let store = MemoryStore::new();
        let seat = QuarkId::new("acp-agy");
        store.set(&seat, "VAR", "first").unwrap();
        store.set(&seat, "VAR", "second").unwrap();
        assert_eq!(store.get(&seat, "VAR").unwrap(), Some("second".to_string()));
    }

    #[test]
    fn is_test_path_distinguishes_real_tests_from_latest_and_attest() {
        for prod in [
            "src/latest.rs",
            "crates/hadron-gluon/src/latest.rs",
            "crates/foo/src/attest.rs",
            "crates/foo/src/contest.rs",
            "crates/foo/src/protest.rs",
            "build.rs",
            "crates/foo/build.rs",
            "examples/demo.rs",
        ] {
            assert!(!is_test_path(prod), "expected production path: {prod}");
        }

        for test in [
            "tests/integration.rs",
            "crates/hadron-gluon/tests/gate_suite.rs",
            "crates/hadron-gluon/src/tests.rs",
            "crates/hadron-gluon/src/foo_test.rs",
            "crates/hadron-gluon/src/foo_tests.rs",
            "crates\\hadron-gluon\\tests\\win_suite.rs",
            "packages/ui/__tests__/button.tsx",
            "web/src/app.test.ts",
            "web/src/app.spec.tsx",
            "pkg/server/handler_test.go",
            "scripts/test_auth.py",
            "scripts/auth_test.py",
        ] {
            assert!(is_test_path(test), "expected test path: {test}");
        }
    }

    #[test]
    fn secret_patterns_match_real_tokens_and_reject_prose_or_bare_prefixes() {
        let ant = format!("{}{}", concat!("sk-", "ant-"), "1234567890abcdef1234567890");
        let ghp = format!("{}{}", concat!("gh", "p_"), "1234567890abcdef1234567890");
        let aws = format!("{}{}", concat!("AK", "IA"), "IOSFODNN7EXAMPLE");
        let gem = format!("{}{}", concat!("AIza", "Sy"), "DummyKeyXYZ123456");

        assert!(contains_secret(&ant));
        assert!(contains_secret(&ghp));
        assert!(contains_secret(&aws));
        assert!(contains_secret(&gem));

        let matches = find_secret_matches(&format!("key={ant} aws={aws}"));
        assert_eq!(matches.len(), 2);
        assert_eq!(matches[0].pattern.kind, SecretPatternKind::ApiToken);
        assert_eq!(matches[1].pattern.kind, SecretPatternKind::AwsKey);

        // Prose containing `sk-` inside a word must never trigger.
        assert!(!contains_secret(
            "Interactive Task-Dependency-Visualizer and disk-backed-storage with risk-mitigation-plan"
        ));
        // Bare prefix literals without payload must not trigger token matchers.
        assert!(!contains_secret(&format!("prefix: \"{}\"", concat!("sk-", "ant-"))));
        assert!(!contains_secret(&format!("prefix: \"{}\"", concat!("gh", "p_"))));
    }
}
