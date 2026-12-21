//! Cross-check a quark's reported evidence against what the merge gate observed.
//!
//! Advisory: it reads prose, so it can only say whether a *test-result claim* in the
//! report agrees with the gate — never that the work is right.

use regex::Regex;
use serde::{Deserialize, Serialize};
use std::sync::OnceLock;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClaimVerdict {
    /// The report's pass/fail claim agrees with the gate.
    Verified,
    /// No test-result claim to check, or a failure claim the gate did not reproduce.
    Unverified,
    /// The report claims a pass the gate did not reproduce.
    Contradicted,
    /// The report cites `[ev-N]` evidence recorded before the worktree's `HEAD` commit.
    StaleEvidence,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NarrowedScope {
    BinOnly,
    LibOnly,
    TestTargetOnly,
    PositionalFilter,
    NoFailFast,
}

impl NarrowedScope {
    /// Human-readable label matching the diagnostic prose in [`ClaimAuditReport::detail`].
    pub fn label(self) -> &'static str {
        match self {
            NarrowedScope::BinOnly => "`--bin`-only",
            NarrowedScope::LibOnly => "`--lib`-only",
            NarrowedScope::TestTargetOnly => "`--test`-scoped",
            NarrowedScope::PositionalFilter => "filtered",
            NarrowedScope::NoFailFast => "`--no-fail-fast`",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClaimAuditReport {
    pub verdict: ClaimVerdict,
    pub claimed_command: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub narrowed_scope: Option<NarrowedScope>,
    pub detail: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Claim {
    Pass,
    Fail,
}

fn fail_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"test result: FAILED|\b[1-9][0-9]* failed\b|\bFAILED\b|panicked at").expect("static regex"))
}

fn pass_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"test result: ok|\b0 failed\b").expect("static regex"))
}

/// The `**Evidence**` bullet (up to the next `**…**` bullet), or the whole body
/// when the report has no such section.
fn evidence_section(body: &str) -> &str {
    let Some(start) = body.find("**Evidence**") else { return body };
    let rest = &body[start + "**Evidence**".len()..];
    let end = rest
        .match_indices('\n')
        .map(|(i, _)| i)
        .find(|&i| {
            let next = rest[i + 1..].trim_start();
            next.starts_with("- **") || next.starts_with("**")
        })
        .unwrap_or(rest.len());
    &rest[..end]
}

const TEST_RUNNERS: [&str; 6] = ["cargo test", "cargo nextest", "pytest", "npm test", "go test", "cargo check"];

fn is_compile_only_command(cmd: &str) -> bool {
    let tokens: Vec<&str> = cmd.split_whitespace().collect();
    tokens.windows(2).any(|w| w == ["cargo", "check"])
        || tokens.iter().any(|&t| t == "--no-run")
}

fn is_bin_only_command(cmd: &str) -> bool {
    let tokens: Vec<&str> = cmd.split_whitespace().collect();
    let has_bin = tokens
        .iter()
        .any(|&t| t == "--bin" || t == "--bins" || t.starts_with("--bin="));
    let has_broader_targets = tokens.iter().any(|&t| {
        matches!(
            t,
            "--lib" | "--doc" | "--tests" | "--test" | "--all-targets" | "--workspace"
        ) || t.starts_with("--test=")
    });
    has_bin && !has_broader_targets
}

fn is_lib_only_command(cmd: &str) -> bool {
    let tokens: Vec<&str> = cmd.split_whitespace().collect();
    let has_lib = tokens.iter().any(|&t| t == "--lib");
    let has_broader_targets = tokens.iter().any(|&t| {
        matches!(t, "--doc" | "--tests" | "--test" | "--all-targets")
            || t.starts_with("--test=")
    });
    has_lib && !has_broader_targets
}

fn is_test_target_only_command(cmd: &str) -> bool {
    let tokens: Vec<&str> = cmd.split_whitespace().collect();
    let has_test_target = tokens
        .iter()
        .any(|&t| t == "--test" || t.starts_with("--test="));
    let has_broader_targets = tokens
        .iter()
        .any(|&t| matches!(t, "--all-targets" | "--tests"));
    has_test_target && !has_broader_targets
}

fn is_doc_only_command(cmd: &str) -> bool {
    let tokens: Vec<&str> = cmd.split_whitespace().collect();
    let has_doc = tokens.iter().any(|&t| t == "--doc");
    let has_broader_targets = tokens.iter().any(|&t| {
        matches!(t, "--lib" | "--bin" | "--bins" | "--tests" | "--test" | "--all-targets")
            || t.starts_with("--bin=")
            || t.starts_with("--test=")
    });
    has_doc && !has_broader_targets
}

fn has_no_fail_fast(cmd: &str) -> bool {
    cmd.split_whitespace().any(|t| t == "--no-fail-fast")
}

fn has_positional_test_filter(cmd: &str) -> bool {
    let raw: Vec<&str> = cmd.split_whitespace().collect();
    let mut i = 0usize;
    while i < raw.len() && raw[i].contains('=') && !raw[i].starts_with('-') {
        i += 1;
    }
    let tokens = &raw[i..];
    if tokens.len() < 2 || tokens[0] != "cargo" {
        return false;
    }
    let mut idx = if tokens[1] == "test" {
        2
    } else if tokens[1] == "nextest" {
        if tokens.get(2) == Some(&"run") {
            3
        } else {
            2
        }
    } else {
        return false;
    };

    let mut after_double_dash = false;
    while idx < tokens.len() {
        let tok = tokens[idx];
        if !after_double_dash && tok == "--" {
            after_double_dash = true;
            idx += 1;
            continue;
        }
        if !after_double_dash {
            if matches!(
                tok,
                "-p" | "--package"
                    | "--bin"
                    | "--example"
                    | "--test"
                    | "--bench"
                    | "--features"
                    | "-F"
                    | "--target"
                    | "--target-dir"
                    | "--manifest-path"
                    | "-j"
                    | "--jobs"
                    | "--message-format"
                    | "--color"
                    | "--config"
                    | "-Z"
                    | "--profile"
                    | "--lockfile-path"
                    | "--explain"
                    | "--test-threads"
                    | "--retries"
                    | "--status-level"
                    | "--final-status-level"
                    | "--failure-output"
                    | "--success-output"
                    | "--run-ignored"
            ) {
                idx += 2;
                continue;
            }
            if matches!(tok, "-E" | "--filter-expr")
                || tok.starts_with("-E=")
                || tok.starts_with("--filter-expr=")
            {
                return true;
            }
        } else if tok == "--skip" || tok.starts_with("--skip=") || tok == "--ignored" {
            return true;
        } else if matches!(tok, "--test-threads" | "--format" | "--logfile") {
            idx += 2;
            continue;
        }

        if !tok.starts_with('-') {
            return true;
        }
        idx += 1;
    }
    false
}

fn detect_narrowed_scope(cmd: &str) -> Option<NarrowedScope> {
    if is_bin_only_command(cmd) {
        Some(NarrowedScope::BinOnly)
    } else if is_lib_only_command(cmd) {
        Some(NarrowedScope::LibOnly)
    } else if is_test_target_only_command(cmd) || is_doc_only_command(cmd) {
        Some(NarrowedScope::TestTargetOnly)
    } else if has_positional_test_filter(cmd) {
        Some(NarrowedScope::PositionalFilter)
    } else if has_no_fail_fast(cmd) {
        Some(NarrowedScope::NoFailFast)
    } else {
        None
    }
}

fn command_rank(cmd: &str) -> u8 {
    if is_compile_only_command(cmd) {
        0
    } else if is_bin_only_command(cmd) {
        1
    } else if is_lib_only_command(cmd)
        || is_test_target_only_command(cmd)
        || is_doc_only_command(cmd)
        || has_positional_test_filter(cmd)
    {
        2
    } else if has_no_fail_fast(cmd) {
        3
    } else {
        4
    }
}

fn ledger_entry_command(entry: &hadron_lattice::evidence::EvidenceEntry) -> String {
    if entry.args.is_empty() {
        entry.program.clone()
    } else {
        format!("{} {}", entry.program, entry.args.join(" "))
    }
}

/// Highest-ranked succeeded test-runner command among `entries`, if any.
fn highest_succeeded_test_command(
    entries: &[&hadron_lattice::evidence::EvidenceEntry],
) -> Option<(String, u8)> {
    let mut best: Option<(String, u8)> = None;
    for entry in entries {
        if !entry.succeeded() {
            continue;
        }
        let cmd = ledger_entry_command(entry);
        if !TEST_RUNNERS.iter().any(|r| cmd.contains(r)) {
            continue;
        }
        let rank = command_rank(&cmd);
        if best.as_ref().is_none_or(|(_, best_rank)| rank > *best_rank) {
            best = Some((cmd, rank));
        }
    }
    best
}

fn extract_unquoted_command_prefix(slice: &str) -> &str {
    let mut end = slice.len();
    for (idx, ch) in slice.char_indices() {
        if matches!(ch, '\n' | '\r' | '→' | '—' | ';' | '|' | ',' | '(' | ')') {
            end = idx;
            break;
        }
        if ch == '-' && slice[idx..].starts_with("->") {
            end = idx;
            break;
        }
        // Stop on prose `:` (followed by whitespace or EOL), preserving Rust paths like `foo::bar`.
        if ch == ':' {
            let next = slice[idx + 1..].chars().next();
            if next.is_none() || next.is_some_and(char::is_whitespace) {
                end = idx;
                break;
            }
        }
        // Stop on sentence-ending `.` (preceded by an identifier/closer and followed by
        // whitespace or EOL), preserving paths/globs like `tests/test_foo.py`, `pytest .`,
        // and `go test ./...`.
        if ch == '.' {
            let prev = slice[..idx].chars().next_back();
            let next = slice[idx + 1..].chars().next();
            if prev.is_some_and(|p| p.is_alphanumeric() || matches!(p, ')' | ']' | '\'' | '"'))
                && (next.is_none() || next.is_some_and(char::is_whitespace))
            {
                end = idx;
                break;
            }
        }
    }
    slice[..end].trim()
}

fn claimed_command(evidence: &str) -> Option<String> {
    let mut best: Option<(&str, u8)> = None;
    for span in evidence.split('`').skip(1).step_by(2).map(str::trim) {
        if !TEST_RUNNERS.iter().any(|r| span.contains(r)) {
            continue;
        }
        let rank = command_rank(span);
        if best.is_none_or(|(_, best_rank)| rank > best_rank) {
            best = Some((span, rank));
        }
    }
    if let Some((span, _)) = best {
        return Some(span.to_string());
    }
    // Fallback for unquoted test-runner commands in prose (e.g. `cargo test -p x --lib -> ok`).
    for runner in TEST_RUNNERS {
        let mut offset = 0usize;
        while let Some(rel) = evidence[offset..].find(runner) {
            let idx = offset + rel;
            let preceded_by_ident = idx > 0
                && evidence[..idx]
                    .chars()
                    .next_back()
                    .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_');
            offset = idx + runner.len();
            if preceded_by_ident {
                continue;
            }
            let candidate = extract_unquoted_command_prefix(&evidence[idx..]);
            if candidate.is_empty() {
                continue;
            }
            let rank = command_rank(candidate);
            if best.is_none_or(|(_, best_rank)| rank > best_rank) {
                best = Some((candidate, rank));
            }
        }
    }
    best.map(|(span, _)| span.to_string())
}

fn remediation_advice(gate_command: &str) -> String {
    let gate = gate_command.trim();
    if gate.is_empty() {
        "; remediation: run the full crate/workspace test suite before claiming pass".to_string()
    } else {
        format!("; remediation: run `{gate}` (full crate/workspace suite) before claiming pass")
    }
}

fn normalize(cmd: &str) -> String {
    cmd.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Compare the test-result claim in a quark's report with the gate outcome.
pub fn audit_evidence_claims(message_body: &str, gate_passed: bool, gate_command: &str) -> ClaimAuditReport {
    let evidence = evidence_section(message_body);
    let claimed_command = claimed_command(evidence);
    // Any failure marker wins: "0 failed" next to "2 failed" is a failure claim.
    let claim = if fail_re().is_match(evidence) {
        Some(Claim::Fail)
    } else if pass_re().is_match(evidence) {
        Some(Claim::Pass)
    } else {
        None
    };
    let gate = if gate_passed { "passed" } else { "failed" };
    let (verdict, mut detail) = match (claim, gate_passed) {
        (None, _) => (ClaimVerdict::Unverified, format!("no test-result claim in the report; gate {gate}")),
        (Some(Claim::Pass), true) => (ClaimVerdict::Verified, "report claims a pass; gate passed".to_string()),
        (Some(Claim::Pass), false) => {
            (ClaimVerdict::Contradicted, "report claims a pass but the gate FAILED".to_string())
        }
        (Some(Claim::Fail), false) => (ClaimVerdict::Verified, "report admits failures; gate failed".to_string()),
        (Some(Claim::Fail), true) => (
            ClaimVerdict::Unverified,
            "report cites failures the gate did not reproduce (pre-existing or a narrower command?)".to_string(),
        ),
    };
    let mut narrowed_scope = None;
    if let Some(cmd) = &claimed_command {
        if !gate_command.trim().is_empty() && normalize(cmd) != normalize(gate_command) {
            if is_bin_only_command(cmd) && !is_bin_only_command(gate_command) {
                narrowed_scope = Some(NarrowedScope::BinOnly);
                let filter_note = if has_positional_test_filter(cmd) {
                    " and positional test filter"
                } else {
                    ""
                };
                detail.push_str(&format!(
                    "; report ran `--bin`-only `{cmd}`{filter_note} (omits lib/doc/integration tests), gate ran `{gate_command}`"
                ));
            } else if is_lib_only_command(cmd) && !is_lib_only_command(gate_command) {
                narrowed_scope = Some(NarrowedScope::LibOnly);
                let filter_note = if has_positional_test_filter(cmd) {
                    " and positional test filter"
                } else {
                    ""
                };
                detail.push_str(&format!(
                    "; report ran `--lib`-only `{cmd}`{filter_note} (omits doc/integration tests), gate ran `{gate_command}`"
                ));
            } else if is_test_target_only_command(cmd) && !is_test_target_only_command(gate_command)
            {
                narrowed_scope = Some(NarrowedScope::TestTargetOnly);
                detail.push_str(&format!(
                    "; report ran narrowed `--test`-scoped `{cmd}` (omits lib/bin/doc/other integration tests), gate ran `{gate_command}`"
                ));
            } else if is_doc_only_command(cmd) && !is_doc_only_command(gate_command) {
                narrowed_scope = Some(NarrowedScope::TestTargetOnly);
                detail.push_str(&format!(
                    "; report ran `--doc`-only `{cmd}` (omits unit/integration tests), gate ran `{gate_command}`"
                ));
            } else if has_positional_test_filter(cmd) && !has_positional_test_filter(gate_command)
            {
                narrowed_scope = Some(NarrowedScope::PositionalFilter);
                detail.push_str(&format!(
                    "; report ran filtered test command `{cmd}` (positional test filter omits full suite), gate ran `{gate_command}`"
                ));
            } else if has_no_fail_fast(cmd) && !has_no_fail_fast(gate_command) {
                narrowed_scope = Some(NarrowedScope::NoFailFast);
                detail.push_str(&format!(
                    "; report ran partial/non-gate `--no-fail-fast` `{cmd}`, gate ran `{gate_command}`"
                ));
            } else {
                detail.push_str(&format!("; report ran `{cmd}`, gate ran `{gate_command}`"));
            }
        } else if (!gate_passed || claim == Some(Claim::Pass))
            && (gate_command.trim().is_empty() || normalize(cmd) != normalize(gate_command))
        {
            if let Some(scope) = detect_narrowed_scope(cmd) {
                narrowed_scope = Some(scope);
                let suffix = if gate_passed {
                    ""
                } else {
                    " while full gate failed"
                };
                detail.push_str(&format!(
                    "; report ran narrowed {} `{cmd}`{suffix}",
                    scope.label()
                ));
            }
        }
    }
    if claim == Some(Claim::Pass) && narrowed_scope.is_some() {
        detail.push_str(&remediation_advice(gate_command));
    }
    ClaimAuditReport { verdict, claimed_command, narrowed_scope, detail }
}

/// [`audit_evidence_claims`], plus a check of every `[ev-N]` the Evidence section
/// cites against the engine-recorded ledger `entries`.
///
/// With no citations this is exactly [`audit_evidence_claims`]. Citing an id is
/// itself a success claim unless the report admits failures:
/// - a cited command that failed or timed out while success is claimed → `Contradicted`;
/// - a cited id missing from the ledger → `Unverified` (`Contradicted` if the gate failed too);
/// - every cited command succeeded and the gate passed → `Verified`;
/// - otherwise the gate-vs-prose verdict of [`audit_evidence_claims`] stands.
pub fn audit_evidence_claims_with_ledger(
    message_body: &str,
    gate_passed: bool,
    gate_command: &str,
    entries: &[hadron_lattice::evidence::EvidenceEntry],
) -> ClaimAuditReport {
    audit_evidence_claims_with_ledger_and_head(
        message_body,
        gate_passed,
        gate_command,
        entries,
        None,
    )
}

/// Grace window (in seconds) before `HEAD`'s author timestamp during which a
/// succeeded `[ev-N]` test run is still treated as covering a normal
/// test-then-commit turn when the merge gate itself passed.
pub const STALE_EVIDENCE_COMMIT_GRACE_SECS: u64 = 120;

/// [`audit_evidence_claims_with_ledger`], additionally checking cited `[ev-N]`
/// timestamps against the worktree's `HEAD` commit author epoch timestamp (`head_commit_ts`).
///
/// When `head_commit_ts` is `Some(head_ts)` and success is claimed:
/// - when `gate_passed` is `true`, cited `[ev-N]` entries recorded strictly earlier
///   than `head_ts - STALE_EVIDENCE_COMMIT_GRACE_SECS` surface
///   [`ClaimVerdict::StaleEvidence`] (allowing normal test-then-commit workflows
///   while flagging genuinely stale pre-commit runs);
/// - when `gate_passed` is `false`, any cited `[ev-N]` recorded strictly earlier
///   than `head_ts` appends a stale-evidence diagnostic to the `Contradicted` report.
pub fn audit_evidence_claims_with_ledger_and_head(
    message_body: &str,
    gate_passed: bool,
    gate_command: &str,
    entries: &[hadron_lattice::evidence::EvidenceEntry],
    head_commit_ts: Option<u64>,
) -> ClaimAuditReport {
    let mut base = audit_evidence_claims(message_body, gate_passed, gate_command);
    let evidence = evidence_section(message_body);
    let claims_success = !fail_re().is_match(evidence);
    let claims_full_pass = claims_success
        && pass_re().is_match(evidence)
        && base
            .claimed_command
            .as_deref()
            .is_some_and(|cmd| command_rank(cmd) >= 4);

    let cited = hadron_lattice::evidence::extract_evidence_ids(evidence);
    let lookup = |id: &str| entries.iter().find(|e| e.id == id);

    // Surface a scope-mismatch diagnostic when the report claims a full crate/workspace
    // pass while the highest succeeded ledger test command is narrowed or filtered.
    let (ledger_scope, scope_note) = if claims_full_pass {
        let scope_pool: Vec<&hadron_lattice::evidence::EvidenceEntry> = if !cited.is_empty() {
            cited.iter().filter_map(|id| lookup(id)).collect()
        } else {
            entries.iter().collect()
        };
        highest_succeeded_test_command(&scope_pool)
            .map(|(ledger_cmd, _)| {
                if is_lib_only_command(&ledger_cmd) {
                    (
                        Some(NarrowedScope::LibOnly),
                        Some(format!(
                            "; scope mismatch: highest recorded ledger command is `--lib`-only `{ledger_cmd}` (omits doc/integration tests)"
                        )),
                    )
                } else if is_bin_only_command(&ledger_cmd) {
                    (
                        Some(NarrowedScope::BinOnly),
                        Some(format!(
                            "; scope mismatch: highest recorded ledger command is `--bin`-only `{ledger_cmd}` (omits lib/doc/integration tests)"
                        )),
                    )
                } else if is_test_target_only_command(&ledger_cmd) {
                    (
                        Some(NarrowedScope::TestTargetOnly),
                        Some(format!(
                            "; scope mismatch: highest recorded ledger command is `--test`-scoped `{ledger_cmd}` (omits lib/bin/doc/other integration tests)"
                        )),
                    )
                } else if is_doc_only_command(&ledger_cmd) {
                    (
                        Some(NarrowedScope::TestTargetOnly),
                        Some(format!(
                            "; scope mismatch: highest recorded ledger command is `--doc`-only `{ledger_cmd}` (omits unit/integration tests)"
                        )),
                    )
                } else if has_positional_test_filter(&ledger_cmd) {
                    (
                        Some(NarrowedScope::PositionalFilter),
                        Some(format!(
                            "; scope mismatch: highest recorded ledger command is filtered `{ledger_cmd}` (positional test filter omits full suite)"
                        )),
                    )
                } else if has_no_fail_fast(&ledger_cmd) && !has_no_fail_fast(gate_command) {
                    (
                        Some(NarrowedScope::NoFailFast),
                        Some(format!(
                            "; scope mismatch: highest recorded ledger command used `--no-fail-fast` `{ledger_cmd}`"
                        )),
                    )
                } else {
                    (None, None)
                }
            })
            .unwrap_or((None, None))
    } else {
        (None, None)
    };

    let had_narrowed_scope = base.narrowed_scope.is_some();
    if let Some(scope) = ledger_scope {
        base.narrowed_scope = Some(scope);
    }
    if let Some(note) = &scope_note {
        base.detail.push_str(note);
        if !had_narrowed_scope {
            base.detail.push_str(&remediation_advice(gate_command));
        }
    }

    if cited.is_empty() {
        return base;
    }
    let missing: Vec<&str> = cited.iter().map(String::as_str).filter(|id| lookup(id).is_none()).collect();
    let failed: Vec<String> = cited
        .iter()
        .filter_map(|id| lookup(id))
        .filter(|e| !e.succeeded())
        .map(|e| match (e.timed_out, e.exit_code) {
            (true, _) => format!("{} timed out", e.id),
            (false, Some(code)) => format!("{} exited {code}", e.id),
            (false, None) => format!("{} has no exit code", e.id),
        })
        .collect();
    let stale_cutoff = head_commit_ts.map(|head_ts| {
        if gate_passed {
            head_ts.saturating_sub(STALE_EVIDENCE_COMMIT_GRACE_SECS)
        } else {
            head_ts
        }
    });
    let stale: Vec<String> = match (head_commit_ts, stale_cutoff) {
        (Some(head_ts), Some(cutoff)) if claims_success => cited
            .iter()
            .filter_map(|id| lookup(id))
            .filter(|e| e.succeeded() && e.recorded_at_epoch_secs < cutoff)
            .map(|e| {
                format!(
                    "evidence [{}] predates HEAD commit ({}s < {}s)",
                    e.id, e.recorded_at_epoch_secs, head_ts
                )
            })
            .collect(),
        _ => Vec::new(),
    };
    let with = |verdict: ClaimVerdict, detail: String| ClaimAuditReport {
        verdict,
        claimed_command: base.claimed_command.clone(),
        narrowed_scope: base.narrowed_scope,
        detail: format!("{detail}; {}", base.detail),
    };
    if claims_success && !failed.is_empty() {
        return with(ClaimVerdict::Contradicted, format!("report claims success but cited {}", failed.join(", ")));
    }
    if !missing.is_empty() {
        let verdict = if claims_success && !gate_passed { ClaimVerdict::Contradicted } else { ClaimVerdict::Unverified };
        return with(verdict, format!("cited {} not in the evidence ledger", missing.join(", ")));
    }
    if failed.is_empty() && gate_passed {
        if !stale.is_empty() {
            return with(ClaimVerdict::StaleEvidence, stale.join("; "));
        }
        return with(ClaimVerdict::Verified, format!("verified {}", cited.join(", ")));
    }
    if !stale.is_empty() {
        base.detail.push_str(&format!("; {}", stale.join("; ")));
    }
    base
}

#[cfg(test)]
mod tests {
    use super::*;

    const GATE: &str = "cargo test --workspace";

    fn report(evidence: &str) -> String {
        format!("@orchestrator\n**Done**: thing\n\n- **Done**: edits\n- **Evidence**: {evidence}\n- **What I did not verify**: 3 failed upstream\n")
    }

    #[test]
    fn pass_claim_matches_or_contradicts_the_gate() {
        let body = report("`cargo test --workspace` → test result: ok. 12 passed; 0 failed");
        let ok = audit_evidence_claims(&body, true, GATE);
        assert_eq!(ok.verdict, ClaimVerdict::Verified);
        assert_eq!(ok.claimed_command.as_deref(), Some("cargo test --workspace"));
        assert!(!ok.detail.contains("gate ran"), "same command: {}", ok.detail);

        let bad = audit_evidence_claims(&body, false, GATE);
        assert_eq!(bad.verdict, ClaimVerdict::Contradicted);
    }

    #[test]
    fn failure_claims_and_missing_claims() {
        let admits = report("`cargo test -p x` → 1 failed (pre-existing), 0 failed in my crate");
        let r = audit_evidence_claims(&admits, false, GATE);
        assert_eq!(r.verdict, ClaimVerdict::Verified);
        assert!(r.detail.contains("report ran `cargo test -p x`"), "{}", r.detail);
        assert_eq!(audit_evidence_claims(&admits, true, GATE).verdict, ClaimVerdict::Unverified);

        let none = report("looked at it, seems fine");
        let r = audit_evidence_claims(&none, true, GATE);
        assert_eq!((r.verdict, r.claimed_command), (ClaimVerdict::Unverified, None));
    }

    #[test]
    fn only_the_evidence_bullet_is_read_when_present() {
        // "3 failed upstream" lives in a later bullet and must not flip the claim.
        let body = report("test result: ok. 5 passed; 0 failed");
        assert_eq!(audit_evidence_claims(&body, true, GATE).verdict, ClaimVerdict::Verified);
        // Without an Evidence bullet the whole body is read.
        assert_eq!(audit_evidence_claims("all good: test result: ok", true, "").verdict, ClaimVerdict::Verified);
    }

    fn ev(id: &str, exit_code: Option<i32>, timed_out: bool) -> hadron_lattice::evidence::EvidenceEntry {
        hadron_lattice::evidence::EvidenceEntry {
            id: id.to_string(),
            quark: None,
            program: "cargo".to_string(),
            args: vec!["test".to_string()],
            exit_code,
            timed_out,
            tail_summary: String::new(),
            recorded_at_epoch_secs: 0,
        }
    }

    #[test]
    fn ledger_audit_without_citations_is_the_prose_audit() {
        let body = report("`cargo test --workspace` → test result: ok");
        let ledger = [ev("ev-1", Some(1), false)];
        assert_eq!(audit_evidence_claims_with_ledger(&body, false, GATE, &ledger), audit_evidence_claims(&body, false, GATE));
    }

    #[test]
    fn cited_successes_verify_only_when_the_gate_passed() {
        let ledger = [ev("ev-1", Some(0), false), ev("ev-2", Some(0), false)];
        let body = report("[ev-1] and [ev-2]");
        let r = audit_evidence_claims_with_ledger(&body, true, GATE, &ledger);
        assert_eq!(r.verdict, ClaimVerdict::Verified);
        assert!(r.detail.starts_with("verified ev-1, ev-2"), "{}", r.detail);
        // Gate failed: the prose audit decides (pass claimed → contradicted).
        let body = report("[ev-1] test result: ok");
        assert_eq!(audit_evidence_claims_with_ledger(&body, false, GATE, &ledger).verdict, ClaimVerdict::Contradicted);
    }

    #[test]
    fn cited_failures_contradict_a_success_claim() {
        let ledger = [ev("ev-1", Some(101), false), ev("ev-2", Some(0), true)];
        let r = audit_evidence_claims_with_ledger(&report("[ev-1] [ev-2] all green"), true, GATE, &ledger);
        assert_eq!(r.verdict, ClaimVerdict::Contradicted);
        assert!(r.detail.contains("ev-1 exited 101") && r.detail.contains("ev-2 timed out"), "{}", r.detail);
        // Admitting the failure is honest: falls through to the prose audit.
        let admits = report("[ev-1] 1 failed (pre-existing)");
        assert_eq!(audit_evidence_claims_with_ledger(&admits, false, GATE, &ledger).verdict, ClaimVerdict::Verified);
    }

    #[test]
    fn unknown_citations_are_unverified_or_contradicted() {
        let ledger = [ev("ev-1", Some(0), false)];
        let r = audit_evidence_claims_with_ledger(&report("[ev-1] [ev-9]"), true, GATE, &ledger);
        assert_eq!(r.verdict, ClaimVerdict::Unverified);
        assert!(r.detail.contains("cited ev-9 not in the evidence ledger"), "{}", r.detail);
        assert_eq!(
            audit_evidence_claims_with_ledger(&report("[ev-9]"), false, GATE, &ledger).verdict,
            ClaimVerdict::Contradicted
        );
    }

    #[test]
    fn claimed_command_prefers_real_test_execution_over_no_run_and_cargo_check() {
        let body = report(
            "`cargo check --workspace`, `cargo test --workspace --no-run`, and `cargo test --workspace --no-fail-fast` → test result: ok. 12 passed; 0 failed",
        );
        let r = audit_evidence_claims(&body, true, "cargo test --workspace --no-fail-fast");
        assert_eq!(r.verdict, ClaimVerdict::Verified);
        assert_eq!(r.claimed_command.as_deref(), Some("cargo test --workspace --no-fail-fast"));
        assert!(!r.detail.contains("--no-run"), "{}", r.detail);

        let compile_only = report("`cargo test --workspace --no-run` → test result: ok. 0 failed");
        let r2 = audit_evidence_claims(&compile_only, true, GATE);
        assert_eq!(r2.claimed_command.as_deref(), Some("cargo test --workspace --no-run"));
    }

    #[test]
    fn flags_bin_only_vs_full_crate_mismatch_cleanly() {
        let body = report("`cargo test -p hadron --bin hadron` → test result: ok. 696 passed; 0 failed");
        let r = audit_evidence_claims(&body, false, "cargo test -p hadron");
        assert_eq!(r.verdict, ClaimVerdict::Contradicted);
        assert_eq!(r.claimed_command.as_deref(), Some("cargo test -p hadron --bin hadron"));
        assert!(r.detail.contains("`--bin`-only"), "{}", r.detail);
        assert!(r.detail.contains("omits lib/doc/integration tests"), "{}", r.detail);
        assert!(r.detail.contains("gate ran `cargo test -p hadron`"), "{}", r.detail);

        // When both --bin and full-crate commands appear in the Evidence bullet, prefer the full-crate run.
        let both = report(
            "`cargo test -p hadron --bin hadron` (696 passed) and `cargo test -p hadron` (test result: ok; 0 failed)",
        );
        let r_both = audit_evidence_claims(&both, true, "cargo test -p hadron");
        assert_eq!(r_both.claimed_command.as_deref(), Some("cargo test -p hadron"));
        assert!(!r_both.detail.contains("`--bin`-only"), "{}", r_both.detail);
    }

    #[test]
    fn flags_lib_only_prose_and_ledger_scope_mismatch() {
        let lib_prose = report("`cargo test -p hadron --lib` → test result: ok. 740 passed; 0 failed");
        let r = audit_evidence_claims(&lib_prose, false, "cargo test -p hadron");
        assert_eq!(r.verdict, ClaimVerdict::Contradicted);
        assert_eq!(r.claimed_command.as_deref(), Some("cargo test -p hadron --lib"));
        assert!(r.detail.contains("`--lib`-only"), "{}", r.detail);
        assert!(r.detail.contains("omits doc/integration tests"), "{}", r.detail);

        // When both --lib and full-crate commands appear in prose, prefer the full-crate command.
        let both = report(
            "`cargo test -p hadron --lib` (740 passed) and `cargo test -p hadron` (test result: ok; 0 failed)",
        );
        let r_both = audit_evidence_claims(&both, true, "cargo test -p hadron");
        assert_eq!(r_both.claimed_command.as_deref(), Some("cargo test -p hadron"));
        assert!(!r_both.detail.contains("`--lib`-only"), "{}", r_both.detail);

        // Prose claims full crate/workspace pass, while the ledger only recorded `--lib`-only.
        let mut lib_entry = ev("ev-1", Some(0), false);
        lib_entry.args = vec!["test".into(), "-p".into(), "hadron".into(), "--lib".into()];
        let full_claim = report("`cargo test -p hadron` → test result: ok. 740 passed; 0 failed");
        let r_ledger = audit_evidence_claims_with_ledger(&full_claim, false, "cargo test -p hadron", &[lib_entry.clone()]);
        assert_eq!(r_ledger.verdict, ClaimVerdict::Contradicted);
        assert!(r_ledger.detail.contains("scope mismatch"), "{}", r_ledger.detail);
        assert!(r_ledger.detail.contains("`cargo test -p hadron --lib`"), "{}", r_ledger.detail);

        // Same mismatch surfaced even with explicit [ev-1] citation and passing gate.
        let cited_claim = report("[ev-1] `cargo test --workspace` → test result: ok. 740 passed; 0 failed");
        let r_cited = audit_evidence_claims_with_ledger(&cited_claim, true, GATE, &[lib_entry.clone()]);
        assert_eq!(r_cited.verdict, ClaimVerdict::Verified);
        assert!(r_cited.detail.contains("scope mismatch"), "{}", r_cited.detail);

        // No scope mismatch once a full-crate/workspace command also succeeded in the ledger.
        let mut full_entry = ev("ev-2", Some(0), false);
        full_entry.args = vec!["test".into(), "-p".into(), "hadron".into()];
        let r_full = audit_evidence_claims_with_ledger(&full_claim, true, "cargo test -p hadron", &[lib_entry, full_entry]);
        assert_eq!(r_full.verdict, ClaimVerdict::Verified);
        assert!(!r_full.detail.contains("scope mismatch"), "{}", r_full.detail);
    }

    #[test]
    fn detects_stale_pre_head_evidence_and_preserves_fresh_evidence() {
        let mut stale_ev = ev("ev-1", Some(0), false);
        stale_ev.recorded_at_epoch_secs = 1_000;
        let mut fresh_ev = ev("ev-2", Some(0), false);
        fresh_ev.recorded_at_epoch_secs = 2_500;
        let ledger = [stale_ev, fresh_ev];

        let head_commit_ts = Some(2_000);
        let stale_report = report("[ev-1] `cargo test --workspace` -> test result: ok");
        let r_stale = audit_evidence_claims_with_ledger_and_head(
            &stale_report,
            true,
            GATE,
            &ledger,
            head_commit_ts,
        );
        assert_eq!(r_stale.verdict, ClaimVerdict::StaleEvidence);
        assert!(
            r_stale.detail.contains("evidence [ev-1] predates HEAD commit"),
            "{}",
            r_stale.detail
        );

        // Fresh evidence recorded after HEAD verifies cleanly.
        let fresh_report = report("[ev-2] `cargo test --workspace` -> test result: ok");
        let r_fresh = audit_evidence_claims_with_ledger_and_head(
            &fresh_report,
            true,
            GATE,
            &ledger,
            head_commit_ts,
        );
        assert_eq!(r_fresh.verdict, ClaimVerdict::Verified);
        assert!(!r_fresh.detail.contains("predates HEAD"), "{}", r_fresh.detail);

        // When gate failed, Contradicted wins and still carries the stale note.
        let r_failed = audit_evidence_claims_with_ledger_and_head(
            &stale_report,
            false,
            GATE,
            &ledger,
            head_commit_ts,
        );
        assert_eq!(r_failed.verdict, ClaimVerdict::Contradicted);
        assert!(
            r_failed.detail.contains("evidence [ev-1] predates HEAD commit"),
            "{}",
            r_failed.detail
        );

        // Normal test-then-commit lag within STALE_EVIDENCE_COMMIT_GRACE_SECS verifies cleanly
        // when the gate passes, but still reports the strict pre-HEAD diagnostic when the gate fails.
        let mut just_before_commit = ev("ev-3", Some(0), false);
        just_before_commit.recorded_at_epoch_secs = 2_000 - (STALE_EVIDENCE_COMMIT_GRACE_SECS / 2);
        let grace_ledger = [just_before_commit];
        let grace_report = report("[ev-3] `cargo test --workspace` -> test result: ok");
        let r_grace_pass = audit_evidence_claims_with_ledger_and_head(
            &grace_report,
            true,
            GATE,
            &grace_ledger,
            head_commit_ts,
        );
        assert_eq!(r_grace_pass.verdict, ClaimVerdict::Verified);
        assert!(!r_grace_pass.detail.contains("predates HEAD"), "{}", r_grace_pass.detail);

        let r_grace_fail = audit_evidence_claims_with_ledger_and_head(
            &grace_report,
            false,
            GATE,
            &grace_ledger,
            head_commit_ts,
        );
        assert_eq!(r_grace_fail.verdict, ClaimVerdict::Contradicted);
        assert!(
            r_grace_fail.detail.contains("evidence [ev-3] predates HEAD commit"),
            "{}",
            r_grace_fail.detail
        );
    }

    #[test]
    fn flags_narrowed_test_target_positional_filter_and_no_fail_fast_on_failed_gate() {
        let test_target = report("`cargo test -p hadron --test integration_smoke` → test result: ok. 4 passed; 0 failed");
        let r_test = audit_evidence_claims(&test_target, false, GATE);
        assert_eq!(r_test.verdict, ClaimVerdict::Contradicted);
        assert!(r_test.detail.contains("`--test`-scoped"), "{}", r_test.detail);
        assert!(r_test.detail.contains("gate ran `cargo test --workspace`"), "{}", r_test.detail);

        let eq_test_target = report("`cargo test --test=integration_smoke` → test result: ok. 4 passed; 0 failed");
        let r_eq_test = audit_evidence_claims(&eq_test_target, false, GATE);
        assert!(r_eq_test.detail.contains("`--test`-scoped"), "{}", r_eq_test.detail);

        let positional_bare = report("`cargo test -p hadron claim_auditor` → test result: ok. 11 passed; 0 failed");
        let r_pos_bare = audit_evidence_claims(&positional_bare, false, GATE);
        assert_eq!(r_pos_bare.verdict, ClaimVerdict::Contradicted);
        assert!(r_pos_bare.detail.contains("filtered test command"), "{}", r_pos_bare.detail);

        let positional_dash = report("`DISPLAY=\"\" cargo test -p hadron -- overlays theme` → test result: ok. 2 passed; 0 failed");
        let r_pos_dash = audit_evidence_claims(&positional_dash, false, GATE);
        assert!(r_pos_dash.detail.contains("filtered test command"), "{}", r_pos_dash.detail);

        let no_fail_fast = report("`cargo test --workspace --no-fail-fast` → test result: ok. 943 passed; 0 failed");
        let r_nff = audit_evidence_claims(&no_fail_fast, false, GATE);
        assert_eq!(r_nff.verdict, ClaimVerdict::Contradicted);
        assert!(r_nff.detail.contains("`--no-fail-fast`"), "{}", r_nff.detail);

        // Full commands with package flags or `-- --nocapture` / `-- --test-threads 1` are NOT flagged as positional filters.
        assert!(!has_positional_test_filter("cargo test --workspace"));
        assert!(!has_positional_test_filter("cargo test -p hadron -p hadron-gluon"));
        assert!(!has_positional_test_filter("cargo test -p hadron -- --nocapture"));
        assert!(!has_positional_test_filter("cargo test -p hadron -- --test-threads 1"));
        assert!(!has_positional_test_filter("cargo test -p hadron --test integration_smoke"));

        // When both a narrowed/filtered command and the full gate command appear, prefer the full gate command.
        let both = report(
            "`cargo test -p hadron claim_auditor` (11 passed) and `cargo test --workspace` (test result: ok; 0 failed)",
        );
        let r_both = audit_evidence_claims(&both, true, GATE);
        assert_eq!(r_both.claimed_command.as_deref(), Some("cargo test --workspace"));
        assert!(!r_both.detail.contains("filtered test command"), "{}", r_both.detail);

        // Ledger scope mismatch catches `--test`, positional filters, and `--no-fail-fast` when prose claims full pass.
        let mut filtered_ev = ev("ev-1", Some(0), false);
        filtered_ev.args = vec!["test".into(), "-p".into(), "hadron".into(), "overlays".into()];
        let full_claim = report("`cargo test --workspace` → test result: ok. 943 passed; 0 failed");
        let r_ledger_filter = audit_evidence_claims_with_ledger(&full_claim, false, GATE, &[filtered_ev]);
        assert_eq!(r_ledger_filter.verdict, ClaimVerdict::Contradicted);
        assert!(r_ledger_filter.detail.contains("scope mismatch"), "{}", r_ledger_filter.detail);
        assert!(r_ledger_filter.detail.contains("filtered"), "{}", r_ledger_filter.detail);

        let mut test_ev = ev("ev-2", Some(0), false);
        test_ev.args = vec!["test".into(), "-p".into(), "hadron".into(), "--test".into(), "smoke".into()];
        let r_ledger_test = audit_evidence_claims_with_ledger(&full_claim, false, GATE, &[test_ev]);
        assert!(r_ledger_test.detail.contains("scope mismatch"), "{}", r_ledger_test.detail);
        assert!(r_ledger_test.detail.contains("`--test`-scoped"), "{}", r_ledger_test.detail);

        let mut nff_ev = ev("ev-3", Some(0), false);
        nff_ev.args = vec!["test".into(), "--workspace".into(), "--no-fail-fast".into()];
        let r_ledger_nff = audit_evidence_claims_with_ledger(&full_claim, false, GATE, &[nff_ev]);
        assert!(r_ledger_nff.detail.contains("scope mismatch"), "{}", r_ledger_nff.detail);
        assert!(r_ledger_nff.detail.contains("`--no-fail-fast`"), "{}", r_ledger_nff.detail);
    }

    #[test]
    fn flags_skip_after_double_dash_and_guards_identical_gate_command_branch() {
        assert!(has_positional_test_filter("cargo test --workspace -- --skip slow_test"));
        assert!(has_positional_test_filter("cargo test --workspace -- --skip=slow_test"));

        let skipped = report("`cargo test --workspace -- --skip slow_test` → test result: ok. 10 passed; 0 failed");
        let r_skip = audit_evidence_claims(&skipped, false, GATE);
        assert_eq!(r_skip.verdict, ClaimVerdict::Contradicted);
        assert!(r_skip.detail.contains("filtered test command"), "{}", r_skip.detail);

        // When report command matches `gate_command`, do not falsely emit "while full gate failed".
        let same_as_gate = report("`cargo test --workspace --no-fail-fast` → test result: ok. 10 passed; 0 failed");
        let r_same = audit_evidence_claims(&same_as_gate, false, "cargo test --workspace --no-fail-fast");
        assert_eq!(r_same.verdict, ClaimVerdict::Contradicted);
        assert!(!r_same.detail.contains("while full gate failed"), "{}", r_same.detail);

        // When `gate_command` is empty and gate failed, a narrowed command still gets flagged.
        let r_empty_gate = audit_evidence_claims(&same_as_gate, false, "");
        assert!(r_empty_gate.detail.contains("while full gate failed"), "{}", r_empty_gate.detail);
        assert_eq!(r_empty_gate.narrowed_scope, Some(NarrowedScope::NoFailFast));
    }

    #[test]
    fn populates_typed_narrowed_scope_for_all_five_variants() {
        let cases = [
            ("`cargo test -p hadron --bin hadron` → test result: ok", NarrowedScope::BinOnly),
            ("`cargo test -p hadron --lib` → test result: ok", NarrowedScope::LibOnly),
            ("`cargo test -p hadron --test smoke` → test result: ok", NarrowedScope::TestTargetOnly),
            ("`cargo test -p hadron my_filter` → test result: ok", NarrowedScope::PositionalFilter),
            ("`cargo test --workspace --no-fail-fast` → test result: ok", NarrowedScope::NoFailFast),
        ];
        for (ev_line, expected) in cases {
            let r = audit_evidence_claims(&report(ev_line), false, GATE);
            assert_eq!(r.narrowed_scope, Some(expected), "for {ev_line}: {}", r.detail);
        }

        let full = audit_evidence_claims(
            &report("`cargo test --workspace` → test result: ok"),
            false,
            GATE,
        );
        assert_eq!(full.narrowed_scope, None);

        // Ledger-detected narrowed scope propagates through cited [ev-N] reports.
        let mut ledger_ev = ev("ev-1", Some(0), false);
        ledger_ev.args = vec!["test".into(), "-p".into(), "hadron".into(), "--test".into(), "smoke".into()];
        let cited_full = report("[ev-1] `cargo test --workspace` → test result: ok");
        let r_ledger = audit_evidence_claims_with_ledger(&cited_full, false, GATE, &[ledger_ev]);
        assert_eq!(r_ledger.narrowed_scope, Some(NarrowedScope::TestTargetOnly));
    }

    #[test]
    fn emits_remediation_for_filtered_unquoted_doc_and_ignored_pass_claims_but_not_full_suite() {
        // 1. Filtered `--lib` and positional pass claims include explicit remediation advice.
        let lib_pass = report("`cargo test -p hadron --lib` → test result: ok. 740 passed; 0 failed");
        let r_lib = audit_evidence_claims(&lib_pass, false, GATE);
        assert_eq!(r_lib.verdict, ClaimVerdict::Contradicted);
        assert_eq!(r_lib.narrowed_scope, Some(NarrowedScope::LibOnly));
        assert!(
            r_lib.detail.contains("remediation: run `cargo test --workspace` (full crate/workspace suite)"),
            "{}",
            r_lib.detail
        );

        let pos_pass = report("`cargo test -p hadron-gluon engine::tests::foo` → test result: ok. 1 passed; 0 failed");
        let r_pos = audit_evidence_claims(&pos_pass, true, "");
        assert_eq!(r_pos.verdict, ClaimVerdict::Verified);
        assert_eq!(r_pos.narrowed_scope, Some(NarrowedScope::PositionalFilter));
        assert!(
            r_pos.detail.contains("remediation: run the full crate/workspace test suite before claiming pass"),
            "{}",
            r_pos.detail
        );

        // 2. Unquoted commands without backticks are still detected and annotated.
        let unquoted_lib = report("cargo test -p hadron --lib -> test result: ok. 740 passed; 0 failed");
        let r_unquoted = audit_evidence_claims(&unquoted_lib, false, GATE);
        assert_eq!(r_unquoted.claimed_command.as_deref(), Some("cargo test -p hadron --lib"));
        assert_eq!(r_unquoted.narrowed_scope, Some(NarrowedScope::LibOnly));
        assert!(r_unquoted.detail.contains("remediation: run `cargo test --workspace`"), "{}", r_unquoted.detail);

        let unquoted_path = report("Ran cargo test -p hadron-gluon engine::tests::foo: test result: ok. 1 passed; 0 failed");
        let r_unquoted_path = audit_evidence_claims(&unquoted_path, false, GATE);
        assert_eq!(
            r_unquoted_path.claimed_command.as_deref(),
            Some("cargo test -p hadron-gluon engine::tests::foo")
        );
        assert_eq!(r_unquoted_path.narrowed_scope, Some(NarrowedScope::PositionalFilter));

        // 3. `--doc`-only and `-- --ignored` are treated as narrowed (rank 2), never full-suite.
        let doc_only = report("`cargo test --doc` → test result: ok. 0 passed; 0 failed");
        let r_doc = audit_evidence_claims(&doc_only, false, GATE);
        assert_eq!(r_doc.narrowed_scope, Some(NarrowedScope::TestTargetOnly));
        assert!(r_doc.detail.contains("`--doc`-only"), "{}", r_doc.detail);
        assert!(r_doc.detail.contains("remediation: run `cargo test --workspace`"), "{}", r_doc.detail);

        let ignored_only = report("`cargo test --workspace -- --ignored` → test result: ok. 2 passed; 0 failed");
        let r_ign = audit_evidence_claims(&ignored_only, false, GATE);
        assert_eq!(r_ign.narrowed_scope, Some(NarrowedScope::PositionalFilter));
        assert!(r_ign.detail.contains("remediation: run `cargo test --workspace`"), "{}", r_ign.detail);

        // 4. Ledger scope mismatch appends remediation advice cleanly.
        let mut doc_ev = ev("ev-1", Some(0), false);
        doc_ev.args = vec!["test".into(), "--doc".into()];
        let full_claim = report("`cargo test --workspace` → test result: ok. 10 passed; 0 failed");
        let r_ledger_doc = audit_evidence_claims_with_ledger(&full_claim, false, GATE, &[doc_ev]);
        assert_eq!(r_ledger_doc.narrowed_scope, Some(NarrowedScope::TestTargetOnly));
        assert!(r_ledger_doc.detail.contains("`--doc`-only"), "{}", r_ledger_doc.detail);
        assert!(r_ledger_doc.detail.contains("remediation: run `cargo test --workspace`"), "{}", r_ledger_doc.detail);

        // 5. Full-suite reports do NOT emit narrowed_scope or remediation advice.
        let full_ok = audit_evidence_claims(&full_claim, true, GATE);
        assert_eq!(full_ok.verdict, ClaimVerdict::Verified);
        assert_eq!(full_ok.narrowed_scope, None);
        assert!(!full_ok.detail.contains("remediation:"), "{}", full_ok.detail);
    }

    #[test]
    fn unquoted_command_prefix_stops_at_sentence_period_but_preserves_paths_and_globs() {
        let sentence = report("Ran cargo test -p x foo. All pass.");
        let r_sentence = audit_evidence_claims(&sentence, false, GATE);
        assert_eq!(r_sentence.claimed_command.as_deref(), Some("cargo test -p x foo"));
        assert_eq!(r_sentence.narrowed_scope, Some(NarrowedScope::PositionalFilter));

        let py_file = report("Ran pytest tests/test_foo.py. All tests pass.");
        let r_py = audit_evidence_claims(&py_file, true, "");
        assert_eq!(r_py.claimed_command.as_deref(), Some("pytest tests/test_foo.py"));

        assert_eq!(
            extract_unquoted_command_prefix("go test ./... -> ok"),
            "go test ./..."
        );
        assert_eq!(
            extract_unquoted_command_prefix("cargo test -p x foo. All pass."),
            "cargo test -p x foo"
        );
    }
}
