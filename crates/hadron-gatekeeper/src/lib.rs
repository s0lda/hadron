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
    audit_evidence_claims_with_ledger_and_head, ClaimAuditReport, ClaimVerdict,
    STALE_EVIDENCE_COMMIT_GRACE_SECS,
};

