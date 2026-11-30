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
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClaimAuditReport {
    pub verdict: ClaimVerdict,
    pub claimed_command: Option<String>,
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

fn command_rank(cmd: &str) -> u8 {
    if is_compile_only_command(cmd) {
        0
    } else if is_bin_only_command(cmd) {
        1
    } else {
        2
    }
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
    best.map(|(span, _)| span.to_string())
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
    if let Some(cmd) = &claimed_command {
        if !gate_command.trim().is_empty() && normalize(cmd) != normalize(gate_command) {
            if is_bin_only_command(cmd) && !is_bin_only_command(gate_command) {
                detail.push_str(&format!(
                    "; report ran `--bin`-only `{cmd}` (omits lib/doc/integration tests), gate ran `{gate_command}`"
                ));
            } else {
                detail.push_str(&format!("; report ran `{cmd}`, gate ran `{gate_command}`"));
            }
        }
    }
    ClaimAuditReport { verdict, claimed_command, detail }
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
    let base = audit_evidence_claims(message_body, gate_passed, gate_command);
    let evidence = evidence_section(message_body);
    let cited = hadron_lattice::evidence::extract_evidence_ids(evidence);
    if cited.is_empty() {
        return base;
    }
    let claims_success = !fail_re().is_match(evidence);
    let lookup = |id: &str| entries.iter().find(|e| e.id == id);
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
    let with = |verdict: ClaimVerdict, detail: String| ClaimAuditReport {
        verdict,
        claimed_command: base.claimed_command.clone(),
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
        return with(ClaimVerdict::Verified, format!("verified {}", cited.join(", ")));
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
}
