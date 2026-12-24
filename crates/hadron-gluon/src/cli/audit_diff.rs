//! `hadron-gluon audit-diff` CLI subcommand parsing, formatting, and execution.

use std::path::{Path, PathBuf};

use hadron_lattice::term::{self, Source};

pub(crate) fn is_audit_diff_invocation<I: IntoIterator<Item = String>>(args: I) -> bool {
    args.into_iter().next().as_deref() == Some("audit-diff")
}

pub(super) const AUDIT_DIFF_USAGE: &str = "usage: hadron-gluon audit-diff [[--base <ref>] [--head <ref>] | --staged | --working-tree | --commit <rev>] [--repo <path>] [--format <markdown|json|github|sarif> | --json] [--liveness] [--strict]";

pub(super) const AUDIT_DIFF_HELP: &str = "Run the merge gate's static diff audit (RedTeamAuditor + InvariantLinter + .hadron/rules.json)\n\
over a branch diff (`<base>...HEAD`, or `<base>...<head>` with `--head`), staged changes (`--staged`),\n\
working tree (`--working-tree`), or a single commit (`--commit <rev>`).\n\
  --base <ref>                 base ref to diff against (default: repository default branch)\n\
  --head <ref>                 audit `<base>...<ref>` instead of `<base>...HEAD` (e.g. a pushed ref)\n\
  --staged, --cached           audit index-staged changes (`git diff --cached --`)\n\
  --working-tree               audit uncommitted tracked changes (`git diff HEAD --`) and untracked non-ignored files\n\
  --commit <rev>               audit a single commit (`git show --format= --patch --first-parent <rev> --`)\n\
  --repo <path>                repository or worktree to audit (default: current directory)\n\
  --format <markdown|json|github|sarif>\n\
                               output format (default: markdown)\n\
  --json                       shorthand for `--format json`\n\
  --liveness                   run Rule 1 liveness check for newly added unwired `pub` items (non-blocking warning; fails with --strict)\n\
  --strict                     treat non-blocking warnings as exit status 1\n\
Exit status: 0 clean, 1 rejected (or warnings with --strict), 2 usage error,\n\
3 the diff could not be computed (fail-closed: an un-auditable diff is never reported clean).";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum AuditDiffFormat {
    #[default]
    Markdown,
    Json,
    Github,
    Sarif,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AuditDiffArgs {
    pub(super) base: Option<String>,
    pub(super) head: Option<String>,
    pub(super) commit: Option<String>,
    pub(super) repo: Option<PathBuf>,
    pub(super) staged: bool,
    pub(super) working_tree: bool,
    pub(super) format: AuditDiffFormat,
    pub(super) liveness: bool,
    pub(super) strict: bool,
    pub(super) help: bool,
}

pub(crate) fn parse_audit_diff_args<I: IntoIterator<Item = String>>(
    args: I,
) -> Result<AuditDiffArgs, String> {
    let mut it = args.into_iter();
    let _subcmd = it.next();
    let mut parsed = AuditDiffArgs {
        base: None,
        head: None,
        commit: None,
        repo: None,
        staged: false,
        working_tree: false,
        format: AuditDiffFormat::Markdown,
        liveness: false,
        strict: false,
        help: false,
    };
    let mut explicit_format: Option<AuditDiffFormat> = None;

    while let Some(arg) = it.next() {
        let (flag, inline) = match arg.split_once('=') {
            Some((f, v)) if f.starts_with("--") => (f.to_string(), Some(v.to_string())),
            _ => (arg.clone(), None),
        };
        match flag.as_str() {
            "-h" | "--help" => parsed.help = true,
            "--staged" | "--cached" => {
                if inline.is_some() {
                    return Err(format!("{flag} does not take a value"));
                }
                parsed.staged = true;
            }
            "--working-tree" => {
                if inline.is_some() {
                    return Err("--working-tree does not take a value".to_string());
                }
                parsed.working_tree = true;
            }
            "--liveness" => {
                if inline.is_some() {
                    return Err("--liveness does not take a value".to_string());
                }
                parsed.liveness = true;
            }
            "--strict" => {
                if inline.is_some() {
                    return Err("--strict does not take a value".to_string());
                }
                parsed.strict = true;
            }
            "--json" => {
                if inline.is_some() {
                    return Err("--json does not take a value".to_string());
                }
                if let Some(prev) = explicit_format {
                    if prev != AuditDiffFormat::Json {
                        return Err("--json conflicts with --format".to_string());
                    }
                }
                explicit_format = Some(AuditDiffFormat::Json);
                parsed.format = AuditDiffFormat::Json;
            }
            "--format" => {
                let value = inline
                    .or_else(|| it.next())
                    .filter(|v| !v.is_empty())
                    .ok_or_else(|| {
                        "--format requires one of: markdown, json, github, sarif".to_string()
                    })?;
                let fmt = match value.to_ascii_lowercase().as_str() {
                    "markdown" => AuditDiffFormat::Markdown,
                    "json" => AuditDiffFormat::Json,
                    "github" => AuditDiffFormat::Github,
                    "sarif" => AuditDiffFormat::Sarif,
                    _ => {
                        return Err(format!(
                            "unsupported --format {value:?} (expected markdown, json, github, or sarif)"
                        ));
                    }
                };
                if let Some(prev) = explicit_format {
                    if prev != fmt {
                        return Err("--format specified multiple times with conflicting values".to_string());
                    }
                }
                explicit_format = Some(fmt);
                parsed.format = fmt;
            }
            "--base" | "--head" | "--commit" | "--repo" => {
                let value = inline
                    .or_else(|| it.next())
                    .filter(|v| !v.is_empty())
                    .ok_or_else(|| format!("{flag} requires a value"))?;
                if flag == "--repo" {
                    parsed.repo = Some(PathBuf::from(value));
                    continue;
                }
                // Usage error (exit 2) up front; the forge diff collector refuses it too (Rule 4).
                if !hadron_gatekeeper::is_safe_git_ref(&value) {
                    return Err(format!("{flag} {value:?} is not a safe git ref"));
                }
                match flag.as_str() {
                    "--base" => parsed.base = Some(value),
                    "--head" => parsed.head = Some(value),
                    _ => parsed.commit = Some(value),
                }
            }
            other => return Err(format!("unexpected argument for audit-diff: {other}")),
        }
    }

    if parsed.help {
        return Ok(parsed);
    }

    if parsed.base.is_some() && parsed.staged {
        return Err("--base cannot be combined with --staged/--cached".to_string());
    }
    if parsed.base.is_some() && parsed.working_tree {
        return Err("--base cannot be combined with --working-tree".to_string());
    }
    if parsed.staged && parsed.working_tree {
        return Err("--staged/--cached cannot be combined with --working-tree".to_string());
    }
    if parsed.commit.is_some() && parsed.base.is_some() {
        return Err("--commit cannot be combined with --base".to_string());
    }
    if parsed.commit.is_some() && parsed.staged {
        return Err("--commit cannot be combined with --staged/--cached".to_string());
    }
    if parsed.commit.is_some() && parsed.working_tree {
        return Err("--commit cannot be combined with --working-tree".to_string());
    }
    if parsed.head.is_some() && parsed.staged {
        return Err("--head cannot be combined with --staged/--cached".to_string());
    }
    if parsed.head.is_some() && parsed.working_tree {
        return Err("--head cannot be combined with --working-tree".to_string());
    }
    if parsed.head.is_some() && parsed.commit.is_some() {
        return Err("--head cannot be combined with --commit".to_string());
    }

    Ok(parsed)
}

pub(crate) fn resolve_audit_diff_base(base: Option<&str>, repo: &Path) -> String {
    base.map(str::to_string)
        .unwrap_or_else(|| crate::worktree::default_branch(repo))
}

pub(super) fn resolve_audit_diff_scope(parsed: &AuditDiffArgs, repo: &Path) -> crate::merge::DiffScope {
    if let Some(rev) = &parsed.commit {
        crate::merge::DiffScope::Commit { rev: rev.clone() }
    } else if parsed.staged {
        crate::merge::DiffScope::Staged
    } else if parsed.working_tree {
        crate::merge::DiffScope::WorkingTree
    } else {
        let base = resolve_audit_diff_base(parsed.base.as_deref(), repo);
        match &parsed.head {
            Some(head) => crate::merge::DiffScope::Range { base, head: head.clone() },
            None => crate::merge::DiffScope::Branch { base },
        }
    }
}

fn scope_description(scope: &crate::merge::DiffScope) -> String {
    scope.describe()
}

fn github_escape_data(s: &str) -> String {
    s.replace('%', "%25")
        .replace('\r', "%0D")
        .replace('\n', "%0A")
}

#[derive(serde::Serialize)]
struct AuditDiffJsonOutput {
    passed: bool,
    strict: bool,
    exit_code: i32,
    scope: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    report: Option<hadron_gatekeeper::DiffAuditReport>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

fn format_audit_diff_json(
    passed: bool,
    strict: bool,
    exit_code: i32,
    scope: &str,
    report: Option<hadron_gatekeeper::DiffAuditReport>,
    error: Option<String>,
) -> String {
    let payload = AuditDiffJsonOutput {
        passed,
        strict,
        exit_code,
        scope: scope.to_string(),
        report,
        error,
    };
    serde_json::to_string_pretty(&payload).unwrap_or_else(|e| {
        format!("{{\"passed\":false,\"exit_code\":{exit_code},\"error\":\"json serialization failed: {e}\"}}")
    })
}

/// Map a structured audit verdict to `(exit code, formatted output)` for `hadron-gluon audit-diff`.
pub(crate) fn audit_diff_cli_outcome(
    audit: crate::merge::StructuredDiffAudit,
    scope_label: &str,
    format: AuditDiffFormat,
    strict: bool,
) -> (i32, String) {
    use crate::merge::StructuredDiffAudit;
    match audit {
        StructuredDiffAudit::Report(report) => {
            let total_warnings = report.total_warning_count();
            let has_warnings = total_warnings > 0;
            let strict_failed = report.passed && strict && has_warnings;
            let overall_passed = report.passed && !strict_failed;
            let exit_code = if overall_passed { 0 } else { 1 };

            match format {
                AuditDiffFormat::Markdown => {
                    if let Some(reason) = report.rejection("Merge gate") {
                        return (1, reason);
                    }
                    if !has_warnings {
                        return (
                            0,
                            format!(
                                "audit-diff: clean — RedTeamAuditor and InvariantLinter found nothing blocking in {scope_label}."
                            ),
                        );
                    }
                    let mut sections = Vec::new();
                    if !report.warnings.is_empty() {
                        sections.push(
                            crate::merge::format_project_rule_warning_bullets(
                                &report.warnings,
                                usize::MAX,
                            )
                            .join("\n"),
                        );
                    }
                    let liveness_lines = report.format_liveness_warnings();
                    if !liveness_lines.is_empty() {
                        sections.push(liveness_lines.join("\n"));
                    }
                    if !report.red_team.findings.is_empty() {
                        sections.push(report.red_team.to_markdown().trim().to_string());
                    }
                    let header = if strict_failed {
                        format!(
                            "audit-diff: rejected under --strict ({total_warnings} warning(s)) in {scope_label}:"
                        )
                    } else {
                        format!(
                            "audit-diff: clean (with {total_warnings} non-blocking warning(s)) in {scope_label}:"
                        )
                    };
                    (exit_code, format!("{header}\n{}", sections.join("\n")))
                }
                AuditDiffFormat::Json => {
                    let error = if strict_failed {
                        Some("warnings present under --strict".to_string())
                    } else {
                        None
                    };
                    (
                        exit_code,
                        format_audit_diff_json(
                            overall_passed,
                            strict,
                            exit_code,
                            scope_label,
                            Some(report),
                            error,
                        ),
                    )
                }
                AuditDiffFormat::Github => (exit_code, report.to_github_annotations()),
                AuditDiffFormat::Sarif => (exit_code, report.to_sarif(env!("CARGO_PKG_VERSION"))),
            }
        }
        StructuredDiffAudit::RuleError(reason) => match format {
            AuditDiffFormat::Markdown => (1, reason),
            AuditDiffFormat::Json => (
                1,
                format_audit_diff_json(false, strict, 1, scope_label, None, Some(reason)),
            ),
            AuditDiffFormat::Github => (1, format!("::error ::{}", github_escape_data(&reason))),
            AuditDiffFormat::Sarif => (
                1,
                hadron_gatekeeper::sarif_error_document(
                    env!("CARGO_PKG_VERSION"),
                    "hadron/project-rules/error",
                    &reason,
                ),
            ),
        },
        StructuredDiffAudit::Unavailable(err) => {
            let msg = format!(
                "Merge gate rejected: the branch diff could not be computed, so it was not audited (fail-closed).\n\n{err}"
            );
            match format {
                AuditDiffFormat::Markdown => (3, msg),
                AuditDiffFormat::Json => (
                    3,
                    format_audit_diff_json(false, strict, 3, scope_label, None, Some(msg)),
                ),
                AuditDiffFormat::Github => (3, format!("::error ::{}", github_escape_data(&msg))),
                AuditDiffFormat::Sarif => (
                    3,
                    hadron_gatekeeper::sarif_error_document(
                        env!("CARGO_PKG_VERSION"),
                        "hadron/audit/unavailable",
                        &msg,
                    ),
                ),
            }
        }
    }
}

pub(super) fn append_nucleus_warnings(repo: &Path, audit: &mut crate::merge::StructuredDiffAudit) {
    let crate::merge::StructuredDiffAudit::Report(ref mut report) = audit else {
        return;
    };
    let mut warnings = hadron_gatekeeper::nucleus_health_warnings_for_repo(repo);
    if warnings.is_empty()
        && !hadron_lattice::clipboard::resolve_shared_hadron_dir(repo)
            .join("nucleus")
            .is_dir()
    {
        if let Ok(main_root) = crate::snapshot::main_repo_root(repo) {
            if main_root != repo {
                warnings = hadron_gatekeeper::nucleus_health_warnings_for_repo(&main_root);
            }
        }
    }
    report.warnings.extend(warnings);
}

/// Runs the fail-closed static diff audit (`audit-diff` subcommand), returning exit code `0`/`1`/`2`/`3`.
///
/// Expects `args` to start with the subcommand name (e.g. `["audit-diff", "--staged"]`,
/// matching `std::env::args().skip(1)`). Shared as SSOT by `hadron` and `hadron-gluon`.
pub fn run_audit_diff_cli<I: IntoIterator<Item = String>>(args: I) -> i32 {
    let parsed = match parse_audit_diff_args(args) {
        Ok(p) => p,
        Err(err) => {
            term::error(Source::Gluon, &format!("audit-diff: {err}"));
            term::error(Source::Gluon, AUDIT_DIFF_USAGE);
            return 2;
        }
    };
    if parsed.help {
        println!("{AUDIT_DIFF_USAGE}\n{AUDIT_DIFF_HELP}");
        return 0;
    }
    let repo_arg = parsed
        .repo
        .clone()
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
    let repo = crate::snapshot::git_toplevel(&repo_arg).unwrap_or(repo_arg);
    super::warn_if_hadron_binary_stale(&repo);
    let scope = resolve_audit_diff_scope(&parsed, &repo);
    let scope_label = scope_description(&scope);
    let mut audit =
        crate::merge::audit_diff_with_scope_with_liveness(&repo, &scope, parsed.liveness);
    append_nucleus_warnings(&repo, &mut audit);
    let (code, report) = audit_diff_cli_outcome(audit, &scope_label, parsed.format, parsed.strict);
    if !report.is_empty() {
        println!("{report}");
    }
    code
}
