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

/// Complete static diff audit outcome combining [`crate::RedTeamAuditor`],
/// built-in [`crate::InvariantLinter`] guards, and declarative `.hadron/rules.json`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct DiffAuditReport {
    pub passed: bool,
    pub red_team: crate::RedTeamReport,
    pub invariant_blocks: Vec<crate::invariant_linter::InvariantViolation>,
    pub warnings: Vec<crate::invariant_linter::InvariantViolation>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub liveness: Option<crate::liveness::LivenessReport>,
}

fn format_invariant_block_lines(blocks: &[crate::invariant_linter::InvariantViolation]) -> String {
    blocks
        .iter()
        .map(|v| {
            format!(
                "- Invariant `{}` violated in `{}:{}`: {}",
                v.rule_name, v.file_path, v.line_number, v.snippet
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn format_warning_lines(warnings: &[crate::invariant_linter::InvariantViolation]) -> String {
    warnings
        .iter()
        .map(|v| {
            format!(
                "- Rule `{}` in `{}:{}`: {}",
                v.rule_name, v.file_path, v.line_number, v.snippet
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn liveness_detail(u: &crate::liveness::UnwiredSymbol) -> String {
    if u.reexport_only {
        format!(
            "{} `{}` is re-exported only with no detected production caller",
            u.kind, u.symbol
        )
    } else {
        format!("{} `{}` has no detected production caller", u.kind, u.symbol)
    }
}

/// Format [`crate::liveness::LivenessReport`] findings into concise warning bullet lines.
fn format_liveness_warning_lines(liveness: &crate::liveness::LivenessReport) -> Vec<String> {
    liveness
        .unwired
        .iter()
        .map(|u| {
            format!(
                "- Rule `Rule 1 Liveness` in `{}:{}`: {}",
                u.file_path,
                u.line_number,
                liveness_detail(u)
            )
        })
        .collect()
}

fn escape_github_data(s: &str) -> String {
    s.replace('%', "%25")
        .replace('\r', "%0D")
        .replace('\n', "%0A")
}

fn escape_github_property(s: &str) -> String {
    escape_github_data(s)
        .replace(':', "%3A")
        .replace(',', "%2C")
}

fn format_github_location(file: &str, line: Option<usize>) -> String {
    let escaped_file = escape_github_property(file);
    match line.filter(|&l| l > 0) {
        Some(l) => format!("file={escaped_file},line={l}"),
        None => format!("file={escaped_file}"),
    }
}

const SARIF_SCHEMA_URI: &str = "https://json.schemastore.org/sarif-2.1.0.json";

struct SarifRule {
    id: String,
    name: String,
    short_description: String,
    default_level: &'static str,
}

struct SarifResult {
    rule_id: String,
    level: &'static str,
    message: String,
    uri: Option<String>,
    start_line: Option<usize>,
}

fn sarif_rule_slug(name: &str) -> String {
    let mut slug = String::with_capacity(name.len());
    let mut prev_dash = false;
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if !prev_dash && !slug.is_empty() {
            slug.push('-');
            prev_dash = true;
        }
    }
    while slug.ends_with('-') {
        slug.pop();
    }
    if slug.is_empty() {
        "rule".to_string()
    } else {
        slug
    }
}

fn push_json_str(out: &mut String, s: &str) {
    use std::fmt::Write;
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0C}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

fn render_sarif_document(tool_version: &str, rules: &[SarifRule], results: &[SarifResult]) -> String {
    use std::fmt::Write;
    let mut out = String::from("{\n  \"$schema\": ");
    push_json_str(&mut out, SARIF_SCHEMA_URI);
    out.push_str(",\n  \"version\": \"2.1.0\",\n  \"runs\": [\n    {\n      \"tool\": {\n        \"driver\": {\n          \"name\": \"hadron\",\n          \"version\": ");
    push_json_str(&mut out, tool_version);
    out.push_str(",\n          \"rules\": [");

    for (idx, rule) in rules.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        out.push_str("\n            {\n              \"id\": ");
        push_json_str(&mut out, &rule.id);
        out.push_str(",\n              \"name\": ");
        push_json_str(&mut out, &rule.name);
        out.push_str(",\n              \"shortDescription\": { \"text\": ");
        push_json_str(&mut out, &rule.short_description);
        out.push_str(" },\n              \"defaultConfiguration\": { \"level\": ");
        push_json_str(&mut out, rule.default_level);
        out.push_str(" }\n            }");
    }
    if !rules.is_empty() {
        out.push_str("\n          ");
    }
    out.push_str("]\n        }\n      },\n      \"results\": [");

    for (idx, res) in results.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        out.push_str("\n        {\n          \"ruleId\": ");
        push_json_str(&mut out, &res.rule_id);
        out.push_str(",\n          \"level\": ");
        push_json_str(&mut out, res.level);
        out.push_str(",\n          \"message\": { \"text\": ");
        push_json_str(&mut out, &res.message);
        out.push_str(" }");
        if let Some(uri) = res.uri.as_deref().filter(|u| !u.is_empty()) {
            out.push_str(",\n          \"locations\": [\n            {\n              \"physicalLocation\": {\n                \"artifactLocation\": { \"uri\": ");
            push_json_str(&mut out, uri);
            out.push_str(" }");
            if let Some(line) = res.start_line.filter(|&l| l > 0) {
                let _ = write!(out, ",\n                \"region\": {{ \"startLine\": {line} }}");
            }
            out.push_str("\n              }\n            }\n          ]");
        }
        out.push_str("\n        }");
    }
    if !results.is_empty() {
        out.push_str("\n      ");
    }
    out.push_str("]\n    }\n  ]\n}");
    out
}

/// Format a fail-closed tool or rule error as a valid SARIF 2.1.0 JSON document.
pub fn sarif_error_document(tool_version: &str, rule_id: &str, message: &str) -> String {
    let rules = [SarifRule {
        id: rule_id.to_string(),
        name: rule_id.to_string(),
        short_description: rule_id.to_string(),
        default_level: "error",
    }];
    let results = [SarifResult {
        rule_id: rule_id.to_string(),
        level: "error",
        message: message.to_string(),
        uri: None,
        start_line: None,
    }];
    render_sarif_document(tool_version, &rules, &results)
}

impl DiffAuditReport {
    /// Total count of non-blocking findings across project rules, medium/low RedTeam
    /// findings, and opt-in Rule 1 liveness warnings.
    pub fn total_warning_count(&self) -> usize {
        self.warnings.len()
            + self.red_team.findings.len()
            + self.liveness.as_ref().map_or(0, |l| l.unwired.len())
    }

    /// Format any Rule 1 liveness findings attached to this report into concise warning lines.
    pub fn format_liveness_warnings(&self) -> Vec<String> {
        self.liveness
            .as_ref()
            .map(format_liveness_warning_lines)
            .unwrap_or_default()
    }

    /// Human-readable rejection reason preserving `{gate_label} rejected by ...`
    /// prefixes and appending non-blocking warnings when both exist.
    pub fn rejection(&self, gate_label: &str) -> Option<String> {
        if self.passed {
            return None;
        }

        let mut out = if let crate::AuditVerdict::Rejected {
            critical_count,
            high_count,
        } = self.red_team.verdict
        {
            let mut msg = format!(
                "{gate_label} rejected by RedTeamAuditor: {critical_count} critical, {high_count} high security vulnerability(ies) found.\n\n{}",
                self.red_team.to_markdown().trim()
            );
            if !self.invariant_blocks.is_empty() {
                msg.push_str("\n\nInvariantLinter violations:\n");
                msg.push_str(&format_invariant_block_lines(&self.invariant_blocks));
            }
            msg
        } else if !self.invariant_blocks.is_empty() {
            format!(
                "{gate_label} rejected by InvariantLinter:\n{}",
                format_invariant_block_lines(&self.invariant_blocks)
            )
        } else {
            format!("{gate_label} rejected.")
        };

        let liveness_lines = self.format_liveness_warnings();
        if !self.warnings.is_empty() || !liveness_lines.is_empty() {
            out.push_str("\n\nWarnings (non-blocking):");
            if !self.warnings.is_empty() {
                out.push('\n');
                out.push_str(&format_warning_lines(&self.warnings));
            }
            if !liveness_lines.is_empty() {
                out.push('\n');
                out.push_str(&liveness_lines.join("\n"));
            }
        }
        Some(out)
    }

    /// Format findings and warnings as GitHub Actions workflow command annotations
    /// (`::error` / `::warning`), escaping `%`, `\r`, `\n` (and `:` / `,` in properties).
    pub fn to_github_annotations(&self) -> String {
        let mut lines = Vec::new();
        for f in &self.red_team.findings {
            let level = match f.severity {
                crate::FindingSeverity::Critical | crate::FindingSeverity::High => "error",
                crate::FindingSeverity::Medium | crate::FindingSeverity::Low => "warning",
            };
            let loc = format_github_location(&f.file, f.line_number);
            let msg = escape_github_data(&format!(
                "RedTeamAuditor ({:?}/{:?}): {} — {}",
                f.severity, f.category, f.description, f.remediation
            ));
            lines.push(format!("::{level} {loc}::{msg}"));
        }
        for v in &self.invariant_blocks {
            let loc = format_github_location(
                &v.file_path,
                (v.line_number > 0).then_some(v.line_number),
            );
            let msg = escape_github_data(&format!(
                "InvariantLinter ({}): {}",
                v.rule_name, v.snippet
            ));
            lines.push(format!("::error {loc}::{msg}"));
        }
        for w in &self.warnings {
            let loc = format_github_location(
                &w.file_path,
                (w.line_number > 0).then_some(w.line_number),
            );
            let msg = escape_github_data(&format!(
                "ProjectRule ({}): {}",
                w.rule_name, w.snippet
            ));
            lines.push(format!("::warning {loc}::{msg}"));
        }
        if let Some(liv) = &self.liveness {
            for u in &liv.unwired {
                let loc = format_github_location(
                    &u.file_path,
                    (u.line_number > 0).then_some(u.line_number),
                );
                let msg = escape_github_data(&format!(
                    "Rule 1 Liveness ({} {}): {}",
                    u.kind,
                    u.symbol,
                    if u.reexport_only {
                        "re-exported only; no detected production caller"
                    } else {
                        "no detected production caller"
                    }
                ));
                lines.push(format!("::warning {loc}::{msg}"));
            }
        }
        lines.join("\n")
    }

    /// Format findings, blocking invariants, project rule warnings, and opt-in Rule 1
    /// liveness findings as SARIF 2.1.0 JSON. Never emits raw secret values.
    pub fn to_sarif(&self, tool_version: &str) -> String {
        let mut rules: Vec<SarifRule> = Vec::new();
        let mut results: Vec<SarifResult> = Vec::new();

        for f in &self.red_team.findings {
            let rule_id = format!("hadron/red-team/{:?}", f.category);
            let level = match f.severity {
                crate::FindingSeverity::Critical | crate::FindingSeverity::High => "error",
                crate::FindingSeverity::Medium | crate::FindingSeverity::Low => "warning",
            };
            push_sarif_rule(
                &mut rules,
                &rule_id,
                &format!("RedTeamAuditor ({:?})", f.category),
                &f.description,
                level,
            );
            results.push(SarifResult {
                rule_id,
                level,
                message: format!(
                    "RedTeamAuditor ({:?}/{:?}): {} — {}",
                    f.severity, f.category, f.description, f.remediation
                ),
                uri: (!f.file.is_empty()).then(|| f.file.replace('\\', "/")),
                start_line: f.line_number.filter(|&l| l > 0),
            });
        }

        for v in &self.invariant_blocks {
            let rule_id = format!("hadron/invariant/{}", sarif_rule_slug(&v.rule_name));
            push_sarif_rule(&mut rules, &rule_id, &v.rule_name, &v.rule_name, "error");
            results.push(SarifResult {
                rule_id,
                level: "error",
                message: format!("InvariantLinter ({}): {}", v.rule_name, v.snippet),
                uri: (!v.file_path.is_empty()).then(|| v.file_path.replace('\\', "/")),
                start_line: (v.line_number > 0).then_some(v.line_number),
            });
        }

        for w in &self.warnings {
            let rule_id = format!("hadron/project-rule/{}", sarif_rule_slug(&w.rule_name));
            push_sarif_rule(&mut rules, &rule_id, &w.rule_name, &w.rule_name, "warning");
            results.push(SarifResult {
                rule_id,
                level: "warning",
                message: format!("ProjectRule ({}): {}", w.rule_name, w.snippet),
                uri: (!w.file_path.is_empty()).then(|| w.file_path.replace('\\', "/")),
                start_line: (w.line_number > 0).then_some(w.line_number),
            });
        }

        if let Some(liv) = &self.liveness {
            for u in &liv.unwired {
                let (rule_id, rule_name, short_desc) = if u.reexport_only {
                    (
                        "hadron/liveness/reexport-only",
                        "Rule 1 Liveness (re-exported only)",
                        "Newly added public Rust item is re-exported only with no detected production caller.",
                    )
                } else {
                    (
                        "hadron/liveness/unwired-symbol",
                        "Rule 1 Liveness (unwired symbol)",
                        "Newly added public Rust item has no detected production caller.",
                    )
                };
                push_sarif_rule(&mut rules, rule_id, rule_name, short_desc, "warning");
                results.push(SarifResult {
                    rule_id: rule_id.to_string(),
                    level: "warning",
                    message: format!("Rule 1 Liveness: {}", liveness_detail(u)),
                    uri: (!u.file_path.is_empty()).then(|| u.file_path.replace('\\', "/")),
                    start_line: (u.line_number > 0).then_some(u.line_number),
                });
            }
        }

        render_sarif_document(tool_version, &rules, &results)
    }
}

fn push_sarif_rule(
    rules: &mut Vec<SarifRule>,
    id: &str,
    name: &str,
    short_description: &str,
    default_level: &'static str,
) {
    if !rules.iter().any(|r| r.id == id) {
        rules.push(SarifRule {
            id: id.to_string(),
            name: name.to_string(),
            short_description: short_description.to_string(),
            default_level,
        });
    }
}

/// The single static diff audit: [`crate::RedTeamAuditor`] (Rule 7), then
/// [`lint_candidate_diff`], over an already computed unified diff. `Err` carries the
/// rejection reason, opening with `"{gate_label} rejected by ..."`; an empty diff is clean.
pub fn audit_diff_text(diff: &str, gate_label: &str) -> Result<(), String> {
    audit_diff_text_with_rules(diff, gate_label, &[]).map(|_| ())
}

/// Static diff audit returning the full structured [`DiffAuditReport`] for built-in guards
/// plus explicit `rules`. Fails closed on invalid rule regexes.
pub fn audit_diff_report_with_rules(
    diff: &str,
    gate_label: &str,
    rules: &[hadron_lattice::gate_rules::ProjectGateRule],
) -> Result<DiffAuditReport, String> {
    audit_diff_report_with_rules_in_repo(diff, gate_label, rules, None)
}

fn audit_diff_report_with_rules_in_repo(
    diff: &str,
    gate_label: &str,
    rules: &[hadron_lattice::gate_rules::ProjectGateRule],
    repo_root: Option<&std::path::Path>,
) -> Result<DiffAuditReport, String> {
    let eval = lint_candidate_diff_with_rules_in_repo(diff, rules, repo_root)
        .map_err(|e| format!("{gate_label} rejected by ProjectRules: {e}"))?;
    if diff.is_empty() {
        return Ok(DiffAuditReport {
            passed: true,
            red_team: crate::RedTeamAuditor::new().audit_diff_in_repo("", repo_root),
            invariant_blocks: Vec::new(),
            warnings: Vec::new(),
            liveness: None,
        });
    }
    let red_team = crate::RedTeamAuditor::new().audit_diff_in_repo(diff, repo_root);
    let passed = red_team.passed && eval.blocks.is_empty();
    Ok(DiffAuditReport {
        passed,
        red_team,
        invariant_blocks: eval.blocks,
        warnings: eval.warnings,
        liveness: None,
    })
}

/// Load `<repo>/.hadron/rules.json` fail-closed (resolving across isolated worktrees)
/// and return the structured [`DiffAuditReport`], resolving `#[cfg(test)]` scopes from disk.
pub fn audit_diff_report_for_repo(
    repo_or_worktree: &std::path::Path,
    diff: &str,
    gate_label: &str,
) -> Result<DiffAuditReport, String> {
    let rules_file = hadron_lattice::gate_rules::load_project_rules(repo_or_worktree)
        .map_err(|e| format!("{gate_label} rejected by ProjectRules: {e}"))?;
    audit_diff_report_with_rules_in_repo(
        diff,
        gate_label,
        &rules_file.rules,
        Some(repo_or_worktree),
    )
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
    let report = audit_diff_report_with_rules_in_repo(diff, gate_label, rules, repo_root)?;
    if let Some(reason) = report.rejection(gate_label) {
        return Err(reason);
    }
    Ok(report.warnings)
}

/// Load `<repo>/.hadron/rules.json` fail-closed (resolving across isolated worktrees)
/// and run [`audit_diff_text_with_rules`], resolving `#[cfg(test)]` scopes from disk.
pub fn audit_diff_text_for_repo(
    repo_or_worktree: &std::path::Path,
    diff: &str,
    gate_label: &str,
) -> Result<Vec<crate::invariant_linter::InvariantViolation>, String> {
    let report = audit_diff_report_for_repo(repo_or_worktree, diff, gate_label)?;
    if let Some(reason) = report.rejection(gate_label) {
        return Err(reason);
    }
    Ok(report.warnings)
}

/// Per-file byte cap when synthesizing unified diffs for untracked working-tree files.
pub const MAX_UNTRACKED_AUDIT_FILE_BYTES: u64 = 1024 * 1024;
/// Total byte cap across all untracked working-tree files audited in one pass.
pub const MAX_UNTRACKED_AUDIT_TOTAL_BYTES: usize = 8 * 1024 * 1024;

/// True when `rel` is a safe repo-relative path for untracked diff synthesis
/// (non-empty, no leading slash/backslash, no NUL, no parent/root/prefix components).
pub fn is_safe_relative_untracked_path(rel: &str) -> bool {
    if rel.is_empty() || rel.starts_with('/') || rel.starts_with('\\') || rel.contains('\0') {
        return false;
    }
    !std::path::Path::new(rel).components().any(|c| {
        matches!(
            c,
            std::path::Component::ParentDir
                | std::path::Component::RootDir
                | std::path::Component::Prefix(_)
        )
    })
}

/// Append a synthetic unified `new file mode 100644` diff section for `rel_forward`
/// with raw file `bytes` into `buf`.
pub fn append_synthetic_new_file_diff(buf: &mut String, rel_forward: &str, bytes: &[u8]) {
    use std::fmt::Write;
    let text = String::from_utf8_lossy(bytes);
    let lines: Vec<&str> = text.lines().collect();
    let _ = writeln!(buf, "diff --git a/{rel_forward} b/{rel_forward}");
    let _ = writeln!(buf, "new file mode 100644");
    let _ = writeln!(buf, "--- /dev/null");
    let _ = writeln!(buf, "+++ b/{rel_forward}");
    if !lines.is_empty() {
        let _ = writeln!(buf, "@@ -0,0 +1,{} @@", lines.len());
        for line in lines {
            let _ = writeln!(buf, "+{line}");
        }
    }
}

/// Synthesize unified diffs for NUL-delimited untracked paths (`git ls-files --others --exclude-standard -z`)
/// under `repo`, enforcing traversal, symlink/non-file, NUL-binary, `1 MiB` per-file, and `8 MiB` total caps.
pub fn synthesize_untracked_files_diff(repo: &std::path::Path, raw_nul_paths: &str) -> String {
    use std::io::Read;
    let mut out = String::new();
    let mut total_bytes = 0usize;

    for raw_rel in raw_nul_paths.split('\0').filter(|p| !p.is_empty()) {
        let rel_forward = raw_rel.replace('\\', "/");
        if !is_safe_relative_untracked_path(&rel_forward) {
            continue;
        }
        let full_path = repo.join(std::path::Path::new(&rel_forward));
        let Ok(meta) = std::fs::symlink_metadata(&full_path) else {
            continue;
        };
        if meta.file_type().is_symlink() || !meta.file_type().is_file() {
            continue;
        }
        if meta.len() > MAX_UNTRACKED_AUDIT_FILE_BYTES {
            continue;
        }
        let remaining = MAX_UNTRACKED_AUDIT_TOTAL_BYTES.saturating_sub(total_bytes);
        if remaining == 0 {
            break;
        }
        if meta.len() as usize > remaining {
            continue;
        }
        let Ok(file) = std::fs::File::open(&full_path) else {
            continue;
        };
        let mut bytes = Vec::new();
        if file
            .take(MAX_UNTRACKED_AUDIT_FILE_BYTES + 1)
            .read_to_end(&mut bytes)
            .is_err()
        {
            continue;
        }
        if bytes.len() as u64 > MAX_UNTRACKED_AUDIT_FILE_BYTES || bytes.len() > remaining {
            continue;
        }
        if bytes.contains(&0) {
            continue;
        }
        total_bytes += bytes.len();
        append_synthetic_new_file_diff(&mut out, &rel_forward, &bytes);
    }

    out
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

    #[test]
    fn diff_audit_report_preserves_warnings_on_reject_and_formats_github_annotations() {
        use hadron_lattice::gate_rules::{
            save_project_rules, ProjectGateRule, ProjectRulesFile, RuleSeverity,
            RULES_SCHEMA_VERSION,
        };

        let rules = vec![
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
        ];

        // Empty diff passes with empty blocks and warnings.
        let empty_report = audit_diff_report_with_rules("", "Merge gate", &rules).unwrap();
        assert!(empty_report.passed);
        assert!(empty_report.invariant_blocks.is_empty());
        assert!(empty_report.warnings.is_empty());
        assert_eq!(empty_report.rejection("Merge gate"), None);
        assert_eq!(empty_report.to_github_annotations(), "");

        // Invalid regex fails closed even on empty diff.
        let bad_rules = vec![ProjectGateRule {
            id: "bad-regex".to_string(),
            name: "Bad".to_string(),
            enabled: true,
            pattern: "[unclosed".to_string(),
            path_globs: Vec::new(),
            exclude_globs: Vec::new(),
            skip_tests: false,
            severity: RuleSeverity::Warn,
            message: String::new(),
        }];
        let err = audit_diff_report_with_rules("", "Merge gate", &bad_rules).unwrap_err();
        assert!(err.starts_with("Merge gate rejected by ProjectRules:"), "got: {err}");

        // Blocking invariant + non-blocking warning preserves both and formats rejection + annotations.
        let block_and_warn_diff = [
            "diff --git a/src/lib.rs b/src/lib.rs",
            "+++ b/src/lib.rs",
            "@@ -10,1 +10,3 @@",
            "+// FIXME: clean up",
            "+let x = res.unwrap();",
            "",
        ]
        .join("\n");
        let report = audit_diff_report_with_rules(&block_and_warn_diff, "Merge gate", &rules).unwrap();
        assert!(!report.passed);
        assert_eq!(report.invariant_blocks.len(), 1);
        assert_eq!(report.warnings.len(), 1);

        let rej = report.rejection("Pre-flight gate").unwrap();
        assert!(rej.starts_with("Pre-flight gate rejected by InvariantLinter:\n"), "got: {rej}");
        assert!(rej.contains("No unwrap()"), "got: {rej}");
        assert!(rej.contains("Warnings (non-blocking):"), "got: {rej}");
        assert!(rej.contains("Flag FIXME"), "got: {rej}");

        let ann = report.to_github_annotations();
        assert!(ann.contains("::error file=src/lib.rs,line=11::InvariantLinter (No unwrap()):"), "got: {ann}");
        assert!(ann.contains("::warning file=src/lib.rs,line=10::ProjectRule (Flag FIXME):"), "got: {ann}");

        // RedTeam rejection + InvariantLinter block + warning keeps RedTeam prefix and surfaces all three.
        let fake_secret = concat!("sk-", "ant-mergerepotest1234567890abcdef");
        let all_three_diff = format!(
            "diff --git a/src/lib.rs b/src/lib.rs\n+++ b/src/lib.rs\n@@ -1,1 +1,4 @@\n+let k = \"{fake_secret}\";\n+// FIXME: 100%\n+let x = res.unwrap();\n"
        );
        let tmp = tempfile::tempdir().unwrap();
        save_project_rules(
            tmp.path(),
            &ProjectRulesFile {
                schema_version: RULES_SCHEMA_VERSION,
                rules,
            },
        )
        .unwrap();
        let repo_report = audit_diff_report_for_repo(tmp.path(), &all_three_diff, "Merge gate").unwrap();
        assert!(!repo_report.passed);
        assert!(!repo_report.red_team.passed);
        assert_eq!(repo_report.invariant_blocks.len(), 1);
        assert_eq!(repo_report.warnings.len(), 1);
        let repo_rej = repo_report.rejection("Merge gate").unwrap();
        assert!(repo_rej.starts_with("Merge gate rejected by RedTeamAuditor:"), "got: {repo_rej}");
        assert!(repo_rej.contains("InvariantLinter violations:"), "got: {repo_rej}");
        assert!(repo_rej.contains("Warnings (non-blocking):"), "got: {repo_rej}");

        // GitHub workflow command escaping for %, \r, \n (and : / , in properties).
        let synthetic = DiffAuditReport {
            passed: false,
            red_team: crate::RedTeamReport {
                passed: false,
                verdict: crate::AuditVerdict::Rejected { critical_count: 1, high_count: 0 },
                findings: vec![crate::RedTeamFinding {
                    severity: crate::FindingSeverity::Critical,
                    category: crate::FindingCategory::SecretLeak,
                    file: "src/a:b,c%1.rs".to_string(),
                    line_number: None,
                    snippet: "[REDACTED]".to_string(),
                    description: "100% leaked\r\nline2".to_string(),
                    remediation: "rotate\nnow".to_string(),
                }],
                files_audited: 1,
                lines_audited: 1,
            },
            invariant_blocks: Vec::new(),
            warnings: vec![crate::invariant_linter::InvariantViolation {
                rule_name: "Warn%Rule".to_string(),
                file_path: "src/lib.rs".to_string(),
                line_number: 0,
                snippet: "50%\r\nnext".to_string(),
            }],
            liveness: None,
        };
        let escaped = synthetic.to_github_annotations();
        assert_eq!(
            escaped,
            "::error file=src/a%3Ab%2Cc%251.rs::RedTeamAuditor (Critical/SecretLeak): 100%25 leaked%0D%0Aline2 — rotate%0Anow\n\
             ::warning file=src/lib.rs::ProjectRule (Warn%25Rule): 50%25%0D%0Anext"
        );
    }

    #[test]
    fn untracked_path_guard_and_diff_synthesis_enforce_caps_and_safety() {
        for ok in ["src/lib.rs", "a/b/c.txt", "README.md"] {
            assert!(is_safe_relative_untracked_path(ok), "{ok} must pass");
        }
        for bad in ["", "/etc/passwd", "\\\\host\\share", "../escape.rs", "a/../b.rs", "a\0b"] {
            assert!(!is_safe_relative_untracked_path(bad), "{bad:?} must be rejected");
        }

        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("sub")).unwrap();
        std::fs::write(root.join("sub/good.rs"), "pub fn ok() {}\n").unwrap();
        std::fs::write(root.join("bin.dat"), b"\0\x01\x02").unwrap();
        std::fs::write(
            root.join("oversized.txt"),
            vec![b'x'; (MAX_UNTRACKED_AUDIT_FILE_BYTES as usize) + 1],
        )
        .unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(root.join("sub/good.rs"), root.join("link.rs")).unwrap();

        let raw = "sub\\good.rs\0bin.dat\0oversized.txt\0link.rs\0../escape.rs\0missing.rs\0";
        let diff = synthesize_untracked_files_diff(root, raw);
        assert!(diff.contains("+++ b/sub/good.rs"), "expected sub/good.rs in diff: {diff}");
        assert!(diff.contains("+pub fn ok() {}"), "expected line content: {diff}");
        assert!(!diff.contains("bin.dat"), "binary NUL file must be skipped: {diff}");
        assert!(!diff.contains("oversized.txt"), "oversized file must be skipped: {diff}");
        assert!(!diff.contains("link.rs"), "symlink must be skipped: {diff}");
        assert!(!diff.contains("escape.rs"), "traversal must be skipped: {diff}");

        // Total 8 MiB cap across multiple <=1 MiB files stops admitting once budget is exhausted.
        let cap_dir = tempfile::tempdir().unwrap();
        let mut cap_paths = String::new();
        for idx in 0..10 {
            let name = format!("chunk_{idx}.txt");
            std::fs::write(
                cap_dir.path().join(&name),
                vec![b'a'; MAX_UNTRACKED_AUDIT_FILE_BYTES as usize],
            )
            .unwrap();
            cap_paths.push_str(&name);
            cap_paths.push('\0');
        }
        let capped = synthesize_untracked_files_diff(cap_dir.path(), &cap_paths);
        assert!(capped.contains("+++ b/chunk_7.txt"), "8th 1 MiB file fits 8 MiB cap");
        assert!(!capped.contains("+++ b/chunk_8.txt"), "9th 1 MiB file must exceed 8 MiB cap");
    }

    #[test]
    fn sarif_export_formats_empty_findings_locations_redaction_and_errors() {
        use hadron_lattice::gate_rules::{
            ProjectGateRule, RuleSeverity,
        };

        let empty = audit_diff_report_with_rules("", "Merge gate", &[]).unwrap();
        let empty_sarif = empty.to_sarif("0.33.82");
        assert!(empty_sarif.contains("\"version\": \"2.1.0\""));
        assert!(empty_sarif.contains("\"name\": \"hadron\""));
        assert!(empty_sarif.contains("\"version\": \"0.33.82\""));
        assert!(empty_sarif.contains("\"rules\": []"));
        assert!(empty_sarif.contains("\"results\": []"));

        let fake_secret = concat!("sk-", "ant-neveremittedinsarif1234567890");
        let rules = vec![ProjectGateRule {
            id: "warn-fixme".into(),
            name: "Flag \"FIXME\"".into(),
            enabled: true,
            pattern: r"\bFIXME\b".into(),
            path_globs: vec!["**/*.rs".into()],
            exclude_globs: vec![],
            skip_tests: true,
            severity: RuleSeverity::Warn,
            message: "Track FIXME".into(),
        }];
        let diff = format!(
            "diff --git a/src/lib.rs b/src/lib.rs\n\
             +++ b/src/lib.rs\n\
             @@ -10,1 +10,5 @@\n\
             +let k = \"{fake_secret}\";\n\
             +let k2 = \"{fake_secret}\";\n\
             +let x = res.lock().unwrap();\n\
             +// FIXME: clean up\n"
        );
        let report = audit_diff_report_with_rules(&diff, "Merge gate", &rules).unwrap();
        let sarif = report.to_sarif("0.33.82");
        assert!(!sarif.contains(fake_secret), "SARIF must never emit raw secrets");
        assert!(sarif.contains("\"ruleId\": \"hadron/red-team/SecretLeak\""), "{sarif}");
        assert!(sarif.contains("\"ruleId\": \"hadron/invariant/production-lock-unwrap-expect-guard\""), "{sarif}");
        assert!(sarif.contains("\"ruleId\": \"hadron/project-rule/flag-fixme\""), "{sarif}");
        assert!(sarif.contains("\"startLine\": 10"), "{sarif}");
        assert!(sarif.contains("\"startLine\": 12"), "{sarif}");
        assert!(sarif.contains("\"startLine\": 13"), "{sarif}");
        // Duplicate SecretLeak findings must produce only one rule descriptor entry.
        assert_eq!(sarif.matches("\"id\": \"hadron/red-team/SecretLeak\"").count(), 1);

        // Zero/absent line_number omits region while preserving physicalLocation.
        let synthetic = DiffAuditReport {
            passed: false,
            red_team: crate::RedTeamReport {
                passed: false,
                verdict: crate::AuditVerdict::ApprovedWithWarnings {
                    medium_count: 1,
                    low_count: 0,
                },
                findings: vec![crate::RedTeamFinding {
                    severity: crate::FindingSeverity::Medium,
                    category: crate::FindingCategory::InvariantViolation,
                    file: r"crates\demo\src\lib.rs".to_string(),
                    line_number: None,
                    snippet: "font_family".to_string(),
                    description: "Line1\nLine2".to_string(),
                    remediation: "Use single family".to_string(),
                }],
                files_audited: 1,
                lines_audited: 1,
            },
            invariant_blocks: Vec::new(),
            warnings: Vec::new(),
            liveness: None,
        };
        let synth_sarif = synthetic.to_sarif("0.33.82");
        assert!(synth_sarif.contains("\"level\": \"warning\""), "{synth_sarif}");
        assert!(synth_sarif.contains("\"uri\": \"crates/demo/src/lib.rs\""), "{synth_sarif}");
        assert!(!synth_sarif.contains("\"region\""), "{synth_sarif}");
        assert!(synth_sarif.contains("Line1\\nLine2"), "{synth_sarif}");

        let err_sarif = sarif_error_document("0.33.82", "hadron/audit/unavailable", "git \"failed\"\nline2");
        assert!(err_sarif.contains("\"version\": \"2.1.0\""), "{err_sarif}");
        assert!(err_sarif.contains("\"ruleId\": \"hadron/audit/unavailable\""), "{err_sarif}");
        assert!(err_sarif.contains("git \\\"failed\\\"\\nline2"), "{err_sarif}");
    }

    #[test]
    fn diff_audit_report_surfaces_liveness_across_rejection_github_and_sarif() {
        let report = DiffAuditReport {
            passed: false,
            red_team: crate::RedTeamReport {
                passed: true,
                verdict: crate::AuditVerdict::Approved,
                findings: Vec::new(),
                files_audited: 1,
                lines_audited: 1,
            },
            invariant_blocks: vec![crate::invariant_linter::InvariantViolation {
                rule_name: "BlockRule".to_string(),
                file_path: "src/lib.rs".to_string(),
                line_number: 2,
                snippet: "bad()".to_string(),
            }],
            warnings: Vec::new(),
            liveness: Some(crate::liveness::LivenessReport {
                checked_symbols: 2,
                unwired: vec![
                    crate::liveness::UnwiredSymbol {
                        symbol: "orphan_fn".to_string(),
                        kind: "fn".to_string(),
                        file_path: "src/lib.rs".to_string(),
                        line_number: 5,
                        reexport_only: false,
                    },
                    crate::liveness::UnwiredSymbol {
                        symbol: "ReexportedType".to_string(),
                        kind: "struct".to_string(),
                        file_path: r"src\mod.rs".to_string(),
                        line_number: 9,
                        reexport_only: true,
                    },
                ],
            }),
        };

        assert_eq!(report.total_warning_count(), 2);
        let rej = report.rejection("Audit diff").unwrap();
        assert!(rej.contains("Warnings (non-blocking):"), "{rej}");
        assert!(rej.contains("`Rule 1 Liveness` in `src/lib.rs:5`"), "{rej}");
        assert!(rej.contains("re-exported only"), "{rej}");

        let gh = report.to_github_annotations();
        assert!(gh.contains("::warning file=src/lib.rs,line=5::Rule 1 Liveness (fn orphan_fn): no detected production caller"), "{gh}");
        assert!(gh.contains("::warning file=src\\mod.rs,line=9::Rule 1 Liveness (struct ReexportedType): re-exported only; no detected production caller"), "{gh}");

        let sarif = report.to_sarif("0.33.87");
        assert!(sarif.contains("\"ruleId\": \"hadron/liveness/unwired-symbol\""), "{sarif}");
        assert!(sarif.contains("\"ruleId\": \"hadron/liveness/reexport-only\""), "{sarif}");
        assert!(sarif.contains("\"uri\": \"src/mod.rs\""), "{sarif}");
        assert!(sarif.contains("\"startLine\": 5"), "{sarif}");
        assert!(sarif.contains("\"startLine\": 9"), "{sarif}");
    }
}
