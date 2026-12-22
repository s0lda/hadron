//! The Gatekeeper's pure decision core: the permission-mode ladder. It folds the
//! field's `ModeSet` events into an effective mode per quark (per-quark override
//! over a global default), learns an allow-list from remembered grants, and
//! decides whether a proposed op is pre-authorized or must ask a human.
//!
//! Intentionally offline and side-effect-free: it does NOT classify commands,
//! emit events, pause the daemon, or render UI — the engine and chamber do that.

mod cfg_test;
mod gate;
mod matrix;
mod merge;
pub mod invariant_synthesis;
pub mod sandbox;
pub mod cache_guard;
pub mod distiller;
pub mod windows;

pub use gate::{any_pending_permission, grant, grant_remembering, pending_permission, PendingPermission};
pub use hadron_lattice::{Mode, Risk};
pub use matrix::{
    allow_rules, decide, effective_mode, global_mode, has_override, op_matches, resolve_mode,
    AllowRules, Decision, DenyRules,
};
pub use merge::{
    append_synthetic_new_file_diff, audit_diff_report_for_repo, audit_diff_report_with_rules,
    audit_diff_text, audit_diff_text_for_repo, audit_diff_text_with_rules,
    distill_failure_recovery_lesson, is_safe_git_ref, is_safe_relative_untracked_path,
    lint_candidate_diff, lint_candidate_diff_with_rules, merge_approved, merge_decision, merge_op,
    sarif_error_document, synthesize_untracked_files_diff, BlockReason, BranchState,
    DiffAuditReport, MergeVerdict, MAX_UNTRACKED_AUDIT_FILE_BYTES,
    MAX_UNTRACKED_AUDIT_TOTAL_BYTES,
};
pub use invariant_synthesis::*;
pub use sandbox::*;
pub use cache_guard::*;
pub use distiller::*;
pub use windows::*;
pub mod red_team;
pub use red_team::*;
pub mod waiver;
pub use waiver::{is_waiver_forbidden_rule, line_waives_rule, normalize_rule_id, parse_inline_waiver, InlineWaiver};
pub mod invariant_linter;
pub use invariant_linter::*;
pub mod baseline;
pub use baseline::*;
pub mod test_minimizer;
pub use test_minimizer::*;
pub mod intent_radar;
pub use intent_radar::*;
pub mod nucleus_linter;
pub use nucleus_linter::*;
pub mod repo_monitor;
pub use repo_monitor::*;
pub mod liveness;
pub use liveness::{audit_diff_liveness, LivenessReport, ReferenceFinder, UnwiredSymbol};
pub mod claim_auditor;
pub use claim_auditor::{
    audit_evidence_claims, audit_evidence_claims_with_ledger,
    audit_evidence_claims_with_ledger_and_head, ClaimAuditReport, ClaimVerdict, NarrowedScope,
    STALE_EVIDENCE_COMMIT_GRACE_SECS,
};

/// Audit `<repo>/.hadron/nucleus/` (resolving across isolated worktrees) with
/// [`NucleusIntegrityLinter::for_repo`] when that directory exists, returning any
/// findings as non-blocking [`InvariantViolation`] advisories.
pub fn nucleus_health_warnings_for_repo(
    repo_or_worktree: &std::path::Path,
) -> Vec<InvariantViolation> {
    let shared_hadron = hadron_lattice::clipboard::resolve_shared_hadron_dir(repo_or_worktree);
    let nucleus_dir = shared_hadron.join("nucleus");
    if !nucleus_dir.is_dir() {
        return Vec::new();
    }
    let team_root = shared_hadron.parent().unwrap_or(repo_or_worktree);
    let health = NucleusIntegrityLinter::for_repo(team_root).lint(&nucleus_dir);
    let mut out = Vec::new();
    if health.budget_exceeded {
        out.push(InvariantViolation {
            rule_name: "NucleusIntegrity".to_string(),
            file_path: ".hadron/nucleus/index.md".to_string(),
            line_number: 0,
            snippet: format!(
                "index.md exceeds byte budget ({} / {} B)",
                health.index_bytes, health.index_budget
            ),
        });
    }
    for link in &health.broken_links {
        out.push(InvariantViolation {
            rule_name: "NucleusIntegrity".to_string(),
            file_path: ".hadron/nucleus/index.md".to_string(),
            line_number: 0,
            snippet: format!("broken nucleus link: {link}"),
        });
    }
    for orphan in &health.orphaned_notes {
        let name = orphan
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| orphan.display().to_string());
        out.push(InvariantViolation {
            rule_name: "NucleusIntegrity".to_string(),
            file_path: format!(".hadron/nucleus/notes/{name}"),
            line_number: 0,
            snippet: format!("orphaned nucleus note: notes/{name}"),
        });
    }
    for row in &health.oversized_feature_rows {
        out.push(InvariantViolation {
            rule_name: "NucleusIntegrity".to_string(),
            file_path: ".hadron/nucleus/features.md".to_string(),
            line_number: 0,
            snippet: format!("features.md row exceeds {FEATURE_ROW_MAX_CHARS}-char cap: {row}"),
        });
    }
    for hook in &health.oversized_index_hooks {
        out.push(InvariantViolation {
            rule_name: "NucleusIntegrity".to_string(),
            file_path: ".hadron/nucleus/index.md".to_string(),
            line_number: 0,
            snippet: format!("index.md hook exceeds {INDEX_HOOK_MAX_CHARS}-char cap: {hook}"),
        });
    }
    out
}

#[cfg(test)]
mod nucleus_warning_tests {
    use super::*;

    #[test]
    fn nucleus_health_warnings_for_repo_handles_absent_healthy_and_unhealthy_repos() {
        let absent = tempfile::tempdir().unwrap();
        assert!(nucleus_health_warnings_for_repo(absent.path()).is_empty());

        let repo = tempfile::tempdir().unwrap();
        let nucleus = repo.path().join(".hadron").join("nucleus");
        std::fs::create_dir_all(nucleus.join("notes")).unwrap();
        std::fs::write(nucleus.join("notes/ok.md"), "fact\n").unwrap();
        std::fs::write(nucleus.join("index.md"), "- [ok](notes/ok.md) — valid\n").unwrap();
        assert!(nucleus_health_warnings_for_repo(repo.path()).is_empty());

        // Introduce an oversized features.md row, an oversized index.md hook, and a broken link;
        // also verify worktree resolution.
        let big = "x".repeat(FEATURE_ROW_MAX_CHARS);
        std::fs::write(
            nucleus.join("features.md"),
            format!("| **Huge** | {big} | Live | `a.rs` |\n"),
        )
        .unwrap();
        let long_hook = "h".repeat(INDEX_HOOK_MAX_CHARS + 1);
        std::fs::write(
            nucleus.join("index.md"),
            format!("- [ok](notes/ok.md) — {long_hook}\n- [missing](notes/missing.md) — broken\n"),
        )
        .unwrap();
        let worktree = repo.path().join(".hadron").join("trees").join("q1");
        std::fs::create_dir_all(&worktree).unwrap();

        let warnings = nucleus_health_warnings_for_repo(&worktree);
        assert_eq!(warnings.len(), 3, "{warnings:?}");
        assert!(warnings.iter().any(|w| w.file_path == ".hadron/nucleus/index.md"
            && w.snippet.contains("broken nucleus link: notes/missing.md")));
        assert!(warnings.iter().any(|w| w.file_path == ".hadron/nucleus/index.md"
            && w.snippet.contains("index.md hook exceeds 100-char cap: line 1: ok (101 chars)")));
        assert!(warnings.iter().any(|w| w.file_path == ".hadron/nucleus/features.md"
            && w.snippet.contains("features.md row exceeds 600-char cap: Huge")));
    }
}

