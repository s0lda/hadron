//! The merge gate's **decision**, and nothing else.
//!
//! This crate is offline and side-effect-free by contract (see the crate doc), so
//! the gate is split down that line: the truth table and the field-fold live here;
//! `cargo test` and `git merge` — the effects — live in `hadron_gluon::merge`.
//! Keeping the decision pure is what makes it a truth table you can read, rather
//! than a shell script you have to run to understand.

use hadron_lattice::{Actor, Event, Kind, QuarkId};

/// What the gate knows about a quark's branch, as observed by the caller. Plain
/// data: gathering it is the effectful side's job.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BranchState {
    /// Commits this branch is ahead of the default branch. 0 ⇒ nothing to land.
    pub commits: usize,
    /// Uncommitted work still in the worktree. A turn is supposed to end on a
    /// commit, so a dirty tree at the gate means something went wrong.
    pub is_default_branch: bool,
    pub dirty: bool,
}

/// Why a merge did not happen. Every arm is a *preserved* branch: the gate blocks,
/// it never deletes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlockReason {
    TestsFailed,
    NotApproved,
    BranchIsDefault,
    DirtyWorktree,
    NoCommits,
}

impl BlockReason {
    /// Human-facing text for the Gluon message the engine appends.
    pub fn describe(&self) -> &'static str {
        match self {
            BlockReason::TestsFailed => "the workspace tests are red on this branch",
            BlockReason::NotApproved => "a human has not approved it",
            BlockReason::BranchIsDefault => {
                "the branch IS the default branch — a quark must never work there"
            }
            BlockReason::DirtyWorktree => {
                "the worktree still has uncommitted work (a turn must end on a commit)"
            }
            BlockReason::NoCommits => "there is nothing to land",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MergeVerdict {
    Merge,
    Block(BlockReason),
}

/// The truth table. No I/O, no clock, no git.
///
/// Order matters: the *structural* refusals (a branch that isn't one, nothing to
/// land, work not committed) are reported ahead of the policy ones, because they
/// tell the human something different — "this cannot be merged" rather than "this
/// may not be merged yet".
pub fn merge_decision(
    tests_passed: bool,
    human_approved: bool,
    state: &BranchState,
) -> MergeVerdict {
    if state.is_default_branch {
        return MergeVerdict::Block(BlockReason::BranchIsDefault);
    }
    if state.commits == 0 {
        return MergeVerdict::Block(BlockReason::NoCommits);
    }
    if state.dirty {
        return MergeVerdict::Block(BlockReason::DirtyWorktree);
    }
    if !tests_passed {
        return MergeVerdict::Block(BlockReason::TestsFailed);
    }
    if !human_approved {
        return MergeVerdict::Block(BlockReason::NotApproved);
    }
    MergeVerdict::Merge
}

/// Lint candidate unified git diff against operational and structural invariants.
pub fn lint_candidate_diff(
    diff: &str,
) -> Vec<crate::invariant_linter::InvariantViolation> {
    let mut linter = crate::invariant_linter::InvariantLinter::new();
    linter.add_forbidden_pattern("One Font Family", r#"font_family\s*=\s*.*,"#);
    linter.add_forbidden_pattern("No Raw HTML Font Tags", r#"<\x66ont[^>]*>"#);
    linter.lint_diff(diff)
}

/// Lint candidate unified git diff against built-in invariants plus declarative project rules.
pub fn lint_candidate_diff_with_rules(
    diff: &str,
    rules: &[hadron_lattice::gate_rules::ProjectGateRule],
) -> Result<crate::invariant_linter::CustomRuleEvaluation, String> {
    lint_candidate_diff_with_rules_in_repo(diff, rules, None)
}

fn lint_candidate_diff_with_rules_in_repo(
    diff: &str,
    rules: &[hadron_lattice::gate_rules::ProjectGateRule],
    repo_root: Option<&std::path::Path>,
) -> Result<crate::invariant_linter::CustomRuleEvaluation, String> {
    let mut linter = crate::invariant_linter::InvariantLinter::new();
    linter.add_forbidden_pattern("One Font Family", r#"font_family\s*=\s*.*,"#);
    linter.add_forbidden_pattern("No Raw HTML Font Tags", r#"<\x66ont[^>]*>"#);
    linter.add_project_rules(rules)?;
    Ok(linter.lint_diff_split_in_repo(diff, repo_root))
}

/// True when `r` may be handed to `git` as a revision without being read as an option or
/// a range: non-empty, no leading `-` (`--output=<path>` turns `git diff` into a file
/// write), no leading `/` or `\`, no `..` (range syntax), no `:` (`<rev>:<path>`), and no
/// whitespace or control characters. Blunt on purpose: every real branch, tag, `HEAD~N`
/// and SHA passes.
pub fn is_safe_git_ref(r: &str) -> bool {
    !r.is_empty()
        && !r.starts_with(['-', '/', '\\'])
        && !r.contains("..")
        && !r.contains(':')
        && !r.chars().any(|c| c.is_whitespace() || c.is_control())
}

/// The single static diff audit: [`crate::RedTeamAuditor`] (Rule 7), then
/// [`lint_candidate_diff`], over an already computed unified diff. `Err` carries the
/// rejection reason, opening with `"{gate_label} rejected by ..."`; an empty diff is clean.
pub fn audit_diff_text(diff: &str, gate_label: &str) -> Result<(), String> {
    audit_diff_text_with_rules(diff, gate_label, &[]).map(|_| ())
}

/// Static diff audit evaluating [`crate::RedTeamAuditor`] plus built-in and declarative
/// project gate rules. Returns non-blocking `Warn` rule findings on pass, or `Err` on
/// RedTeam / blocking violation / invalid rule regex.
pub fn audit_diff_text_with_rules(
    diff: &str,
    gate_label: &str,
    rules: &[hadron_lattice::gate_rules::ProjectGateRule],
) -> Result<Vec<crate::invariant_linter::InvariantViolation>, String> {
    audit_diff_text_with_rules_in_repo(diff, gate_label, rules, None)
}

fn audit_diff_text_with_rules_in_repo(
    diff: &str,
    gate_label: &str,
    rules: &[hadron_lattice::gate_rules::ProjectGateRule],
    repo_root: Option<&std::path::Path>,
) -> Result<Vec<crate::invariant_linter::InvariantViolation>, String> {
    let eval = lint_candidate_diff_with_rules_in_repo(diff, rules, repo_root)
        .map_err(|e| format!("{gate_label} rejected by ProjectRules: {e}"))?;
    if diff.is_empty() {
        return Ok(Vec::new());
    }
    let report = crate::RedTeamAuditor::new().audit_diff_in_repo(diff, repo_root);
    if let crate::AuditVerdict::Rejected { critical_count, high_count } = report.verdict {
        return Err(format!(
            "{gate_label} rejected by RedTeamAuditor: {critical_count} critical, {high_count} high security vulnerability(ies) found.\n\n{}",
            report.to_markdown().trim()
        ));
    }
    if !eval.blocks.is_empty() {
        let details = eval
            .blocks
            .iter()
            .map(|v| {
                format!(
                    "- Invariant `{}` violated in `{}:{}`: {}",
                    v.rule_name, v.file_path, v.line_number, v.snippet
                )
            })
            .collect::<Vec<_>>()
            .join("\n");
        return Err(format!("{gate_label} rejected by InvariantLinter:\n{details}"));
    }
    Ok(eval.warnings)
}

/// Load `<repo>/.hadron/rules.json` fail-closed (resolving across isolated worktrees)
/// and run [`audit_diff_text_with_rules`], resolving `#[cfg(test)]` scopes from disk.
pub fn audit_diff_text_for_repo(
    repo_or_worktree: &std::path::Path,
    diff: &str,
    gate_label: &str,
) -> Result<Vec<crate::invariant_linter::InvariantViolation>, String> {
    let rules_file = hadron_lattice::gate_rules::load_project_rules(repo_or_worktree)
        .map_err(|e| format!("{gate_label} rejected by ProjectRules: {e}"))?;
    audit_diff_text_with_rules_in_repo(diff, gate_label, &rules_file.rules, Some(repo_or_worktree))
}

/// Distill and persist a failure recovery lesson into the nucleus if candidate matches failure pattern.
pub fn distill_failure_recovery_lesson(
    repo_root: &std::path::Path,
    error_tail: &str,
    fix_diff: &str,
) -> Option<(hadron_lattice::CandidateLesson, std::path::PathBuf)> {
    crate::distiller::FailureDistillationGatekeeper::distill_and_persist(repo_root, error_tail, fix_diff)
}

/// The canonical operation string for merging `branch` into `base`.
///
/// It is derivable from `(branch, base)` alone — deliberately carrying no commit
/// count, no test result, nothing that varies between the moment the request is
/// written and the moment the field is folded to see whether it was granted. A
/// description that drifted would never match, and every merge would look
/// unapproved forever.
pub fn merge_op(branch: &str, base: &str) -> String {
    format!("merge `{branch}` into `{base}`")
}

/// Fold the field: has the human approved *this* branch's merge?
///
/// Reuses the existing permission channel exactly — a `PermissionReq` authored by
/// the quark with the canonical op, answered by an approving `PermissionGrant`
/// addressed back to it. There is no second approval mechanism, and the chamber
/// renders this ask with the UI it already has.
///
/// A grant for one branch does not approve another: the op carries the branch, and
/// the branch carries the assignment's ULID.
pub fn merge_approved(events: &[Event], quark: &QuarkId, op: &str) -> bool {
    let Some(idx) = events.iter().rposition(|e| {
        matches!(&e.from, Actor::Quark(q) if q == quark)
            && matches!(&e.kind, Kind::PermissionReq { description, .. } if description == op)
    }) else {
        return false;
    };
    events[idx + 1..].iter().any(|e| {
        e.to.as_ref() == Some(quark)
            && matches!(e.kind, Kind::PermissionGrant { approved: true, .. })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use hadron_lattice::Risk;

    #[test]
    fn is_safe_git_ref_accepts_real_refs_and_rejects_option_and_range_injection() {
        for ok in ["main", "origin/main", "quark/cli-agy/01ABC", "HEAD~2", "v0.33.66", "cb3cf3e5", "HEAD"] {
            assert!(is_safe_git_ref(ok), "{ok} must pass");
        }
        for bad in [
            "", "--output=/tmp/x", "-p", "/etc/passwd", "\\\\host\\x", "a..b", "a...b", "HEAD:src",
            "main x", "main\n", "ma\u{7}in", "\tmain",
        ] {
            assert!(!is_safe_git_ref(bad), "{bad:?} must be rejected");
        }
    }

    #[test]
    fn audit_diff_text_labels_rejections_and_passes_empty_or_clean_diffs() {
        assert_eq!(audit_diff_text("", "Merge gate"), Ok(()));
        let clean = "diff --git a/src/lib.rs b/src/lib.rs\n--- a/src/lib.rs\n+++ b/src/lib.rs\n@@ -0,0 +1 @@\n+pub fn answer() -> u32 { 42 }\n";
        assert_eq!(audit_diff_text(clean, "Merge gate"), Ok(()));

        let leaked = "diff --git a/.hadron/leaked.md b/.hadron/leaked.md\nnew file mode 100644\n--- /dev/null\n+++ b/.hadron/leaked.md\n@@ -0,0 +1 @@\n+oops\n";
        let err = audit_diff_text(leaked, "Pre-flight gate").unwrap_err();
        assert!(err.starts_with("Pre-flight gate rejected by InvariantLinter"), "got: {err}");
    }

    #[test]
    fn audit_diff_text_for_repo_blocks_warns_and_fails_closed_on_corrupt_rules() {
        use hadron_lattice::gate_rules::{
            rules_file_path, save_project_rules, ProjectGateRule, ProjectRulesFile, RuleSeverity,
            RULES_SCHEMA_VERSION,
        };

        let repo = tempfile::tempdir().unwrap();
        let wt = repo.path().join(".hadron").join("trees").join("acp-agy");
        std::fs::create_dir_all(&wt).unwrap();

        let rules = ProjectRulesFile {
            schema_version: RULES_SCHEMA_VERSION,
            rules: vec![
                ProjectGateRule {
                    id: "block-unwrap".to_string(),
                    name: "No unwrap()".to_string(),
                    enabled: true,
                    pattern: r"\.unwrap\(\)".to_string(),
                    path_globs: vec!["**/*.rs".to_string()],
                    exclude_globs: Vec::new(),
                    skip_tests: true,
                    severity: RuleSeverity::Block,
                    message: "Handle errors explicitly".to_string(),
                },
                ProjectGateRule {
                    id: "warn-fixme".to_string(),
                    name: "Flag FIXME".to_string(),
                    enabled: true,
                    pattern: r"\bFIXME\b".to_string(),
                    path_globs: Vec::new(),
                    exclude_globs: Vec::new(),
                    skip_tests: false,
                    severity: RuleSeverity::Warn,
                    message: "Track FIXME".to_string(),
                },
            ],
        };
        save_project_rules(repo.path(), &rules).unwrap();

        let warn_only_diff = "diff --git a/src/lib.rs b/src/lib.rs\n+++ b/src/lib.rs\n@@ -1,1 +1,2 @@\n+// FIXME: clean up\n";
        let warnings = audit_diff_text_for_repo(&wt, warn_only_diff, "Merge gate").unwrap();
        assert_eq!(warnings.len(), 1);
        assert_eq!(warnings[0].rule_name, "Flag FIXME");

        let block_diff = "diff --git a/src/lib.rs b/src/lib.rs\n+++ b/src/lib.rs\n@@ -1,1 +1,2 @@\n+let x = res.unwrap();\n";
        let err = audit_diff_text_for_repo(&wt, block_diff, "Merge gate").unwrap_err();
        assert!(err.starts_with("Merge gate rejected by InvariantLinter"), "got: {err}");
        assert!(err.contains("No unwrap()"), "got: {err}");

        // Built-in guards remain active alongside custom rules (Rule 4).
        let leaked = "diff --git a/.hadron/oops.md b/.hadron/oops.md\n+++ b/.hadron/oops.md\n@@ -1,1 +1,2 @@\n+oops\n";
        let err = audit_diff_text_for_repo(&wt, leaked, "Merge gate").unwrap_err();
        assert!(err.contains("Untracked .hadron/ Guard"), "got: {err}");

        // Corrupt rules.json fails closed even on clean/empty diffs.
        std::fs::write(rules_file_path(repo.path()), "{corrupt").unwrap();
        let err = audit_diff_text_for_repo(&wt, "", "Merge gate").unwrap_err();
        assert!(err.starts_with("Merge gate rejected by ProjectRules"), "got: {err}");
    }

    fn q(id: &str) -> QuarkId {
        QuarkId::new(id)
    }

    fn clean(commits: usize) -> BranchState {
        BranchState { commits, dirty: false, is_default_branch: false }
    }

    fn req(from: &str, op: &str) -> Event {
        Event::new(
            Actor::Quark(q(from)),
            None,
            Kind::PermissionReq { risk: Risk::BashExec, description: op.into() },
        )
    }

    fn grant(to: &str, approved: bool) -> Event {
        Event::new(
            Actor::Human,
            Some(q(to)),
            Kind::PermissionGrant { approved, remember: false },
        )
    }

    #[test]
    fn merge_decision_truth_table() {
        // Green + approved ⇒ the only way anything reaches the default branch.
        assert_eq!(merge_decision(true, true, &clean(1)), MergeVerdict::Merge);
        // Red tests ⇒ blocked, however loudly the human approves.
        assert_eq!(
            merge_decision(false, true, &clean(1)),
            MergeVerdict::Block(BlockReason::TestsFailed)
        );
        // Green but unapproved ⇒ blocked. Tests are necessary, not sufficient.
        assert_eq!(
            merge_decision(true, false, &clean(1)),
            MergeVerdict::Block(BlockReason::NotApproved)
        );
        // Nothing to land.
        assert_eq!(
            merge_decision(true, true, &clean(0)),
            MergeVerdict::Block(BlockReason::NoCommits)
        );
        // A turn must end on a commit; uncommitted work is never landed.
        assert_eq!(
            merge_decision(true, true, &BranchState { commits: 1, dirty: true, is_default_branch: false }),
            MergeVerdict::Block(BlockReason::DirtyWorktree)
        );
        // The branch IS main — the case the whole plan exists to make impossible.
        assert_eq!(
            merge_decision(true, true, &BranchState { commits: 1, dirty: false, is_default_branch: true }),
            MergeVerdict::Block(BlockReason::BranchIsDefault)
        );
    }

    #[test]
    fn merge_op_is_stable_and_carries_the_branch() {
        assert_eq!(merge_op("quark/opus/01A", "main"), "merge `quark/opus/01A` into `main`");
        // Same inputs, same string — the fold depends on it.
        assert_eq!(merge_op("quark/opus/01A", "main"), merge_op("quark/opus/01A", "main"));
        assert_ne!(merge_op("quark/opus/01A", "main"), merge_op("quark/opus/01B", "main"));
    }

    #[test]
    fn merge_approved_folds_the_grant_for_this_branch_only() {
        let a = merge_op("quark/opus/01A", "main");
        let b = merge_op("quark/opus/01B", "main");
        let events = vec![req("opus", &a), grant("opus", true)];

        assert!(merge_approved(&events, &q("opus"), &a), "the granted branch is approved");
        // THE property: a grant for A does not approve B.
        assert!(!merge_approved(&events, &q("opus"), &b), "a grant for A leaked onto B");
        // …nor does it approve another quark's identically-named ask.
        assert!(!merge_approved(&events, &q("agy"), &a));
    }

    #[test]
    fn a_denial_is_not_an_approval() {
        let op = merge_op("quark/opus/01A", "main");
        let events = vec![req("opus", &op), grant("opus", false)];
        assert!(!merge_approved(&events, &q("opus"), &op));
    }

    #[test]
    fn an_unanswered_request_is_not_approved() {
        let op = merge_op("quark/opus/01A", "main");
        assert!(!merge_approved(&[req("opus", &op)], &q("opus"), &op));
    }

    /// A grant that lands *before* the request cannot answer it — otherwise a stale
    /// approval from an earlier assignment would silently authorize a new merge.
    #[test]
    fn a_grant_before_the_request_does_not_approve_it() {
        let op = merge_op("quark/opus/01A", "main");
        let events = vec![grant("opus", true), req("opus", &op)];
        assert!(!merge_approved(&events, &q("opus"), &op));
    }

    #[test]
    fn lint_candidate_diff_passes_release_changelog_and_overlay_strings() {
        let dead_code_attr = format!("#[allow({}_code)]", "dead");
        let diff = format!(
            "\ndiff --git a/docs/CHANGELOG.md b/docs/CHANGELOG.md\n\
             --- a/docs/CHANGELOG.md\n\
             +++ b/docs/CHANGELOG.md\n\
             @@ -10,2 +10,4 @@\n\
             +  - Wired `InvariantLinter` into merge gate `land` path to ban `{dead_code_attr}` in production code paths\n\
             diff --git a/crates/hadron-chamber/src/app/render/overlays.rs b/crates/hadron-chamber/src/app/render/overlays.rs\n\
             --- a/crates/hadron-chamber/src/app/render/overlays.rs\n\
             +++ b/crates/hadron-chamber/src/app/render/overlays.rs\n\
             @@ -33,1 +33,2 @@\n\
             +            \"Rule 1 Gate Enforcement: Pre-merge InvariantLinter banning {dead_code_attr} in production paths\",\n"
        );
        let violations = lint_candidate_diff(&diff);
        assert_eq!(violations.len(), 0);
    }

    #[test]
    fn audit_diff_text_for_repo_resolves_deep_cfg_test_from_disk_and_keeps_secrets_and_prod() {
        use hadron_lattice::gate_rules::{
            save_project_rules, ProjectGateRule, ProjectRulesFile, RuleSeverity,
            RULES_SCHEMA_VERSION,
        };

        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path();
        let wt = repo.join(".hadron").join("trees").join("acp-agy");
        std::fs::create_dir_all(wt.join("src")).unwrap();

        save_project_rules(
            repo,
            &ProjectRulesFile {
                schema_version: RULES_SCHEMA_VERSION,
                rules: vec![ProjectGateRule {
                    id: "block-unwrap".to_string(),
                    name: "No unwrap()".to_string(),
                    enabled: true,
                    pattern: r"\.unwrap\(\)".to_string(),
                    path_globs: vec!["**/*.rs".to_string()],
                    exclude_globs: Vec::new(),
                    skip_tests: true,
                    severity: RuleSeverity::Block,
                    message: "Handle errors".to_string(),
                }],
            },
        )
        .unwrap();

        std::fs::write(
            wt.join("src/lib.rs"),
            "pub fn prod() {}\n#[cfg(test)]\nmod tests {\n    fn deep_helper(m: &std::sync::Mutex<()>) {\n        let _ = m.lock().unwrap();\n    }\n}\n",
        )
        .unwrap();

        // Deep #[cfg(test)] edit without `mod tests`/`fn test_` in @@ header passes under repo context.
        let clean_test_diff = [
            "diff --git a/src/lib.rs b/src/lib.rs",
            "+++ b/src/lib.rs",
            "@@ -4,2 +4,3 @@ fn deep_helper(m: &std::sync::Mutex<()>) {",
            "+        let _ = m.lock().unwrap();",
            "",
        ]
        .join("\n");
        assert_eq!(audit_diff_text_for_repo(&wt, &clean_test_diff, "Merge gate"), Ok(Vec::new()));

        // Secret inside that same deep #[cfg(test)] hunk is still rejected.
        let fake_secret = concat!("sk-", "ant-mergerepotest1234567890abcdef");
        let secret_test_diff = format!(
            "diff --git a/src/lib.rs b/src/lib.rs\n+++ b/src/lib.rs\n@@ -4,2 +4,3 @@ fn deep_helper(m: &std::sync::Mutex<()>) {{\n+        let _k = \"{fake_secret}\";\n"
        );
        let err = audit_diff_text_for_repo(&wt, &secret_test_diff, "Merge gate").unwrap_err();
        assert!(err.starts_with("Merge gate rejected by RedTeamAuditor"), "got: {err}");
    }
}
