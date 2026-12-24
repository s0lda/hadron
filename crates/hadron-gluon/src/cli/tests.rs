use super::audit_diff::{append_nucleus_warnings, resolve_audit_diff_scope, AUDIT_DIFF_HELP};
use super::rules::RULES_HELP;
use super::*;
use hadron_lattice::{Flavor, QuarkId};
use tempfile::tempdir;

fn argv(parts: &[&str]) -> Vec<String> {
    parts.iter().map(|s| s.to_string()).collect()
}

#[test]
fn audit_diff_args_parse_defaults_flags_and_errors() {
    assert!(is_audit_diff_invocation(argv(&["audit-diff"])));
    assert!(!is_audit_diff_invocation(argv(&["eval", "audit-diff"])));

    let d = parse_audit_diff_args(argv(&["audit-diff"])).unwrap();
    assert_eq!(
        d,
        AuditDiffArgs {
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
        }
    );

    let p = parse_audit_diff_args(argv(&[
        "audit-diff",
        "--base",
        "dev",
        "--repo=/tmp/r",
        "--format",
        "github",
        "--liveness",
        "--strict",
    ]))
    .unwrap();
    assert_eq!(
        p,
        AuditDiffArgs {
            base: Some("dev".into()),
            head: None,
            commit: None,
            repo: Some(PathBuf::from("/tmp/r")),
            staged: false,
            working_tree: false,
            format: AuditDiffFormat::Github,
            liveness: true,
            strict: true,
            help: false,
        }
    );

    let commit_sarif = parse_audit_diff_args(argv(&[
        "audit-diff",
        "--commit=HEAD~1",
        "--format",
        "sarif",
    ]))
    .unwrap();
    assert_eq!(commit_sarif.commit.as_deref(), Some("HEAD~1"));
    assert_eq!(commit_sarif.format, AuditDiffFormat::Sarif);

    let staged_json =
        parse_audit_diff_args(argv(&["audit-diff", "--cached", "--json"])).unwrap();
    assert!(staged_json.staged);
    assert_eq!(staged_json.format, AuditDiffFormat::Json);

    let wt_fmt =
        parse_audit_diff_args(argv(&["audit-diff", "--working-tree", "--format=json"]))
            .unwrap();
    assert!(wt_fmt.working_tree);
    assert_eq!(wt_fmt.format, AuditDiffFormat::Json);

    let master_repo = tempdir().unwrap();
    std::fs::create_dir_all(master_repo.path().join(".git/refs/heads")).unwrap();
    std::fs::write(master_repo.path().join(".git/refs/heads/master"), "0123456789abcdef\n").unwrap();
    assert_eq!(resolve_audit_diff_base(None, master_repo.path()), "master");
    assert_eq!(resolve_audit_diff_base(Some("dev"), master_repo.path()), "dev");
    assert!(parse_audit_diff_args(argv(&["audit-diff", "-h"])).unwrap().help);

    assert!(parse_audit_diff_args(argv(&["audit-diff", "--base"])).is_err());
    assert!(parse_audit_diff_args(argv(&["audit-diff", "--base="])).is_err());
    assert!(parse_audit_diff_args(argv(&["audit-diff", "--bogus"])).is_err());
    assert!(parse_audit_diff_args(argv(&["audit-diff", "stray"])).is_err());
    assert!(parse_audit_diff_args(argv(&["audit-diff", "--base", "--output=/tmp/x"])).is_err());
    assert!(parse_audit_diff_args(argv(&["audit-diff", "--base=-p"])).is_err());
    assert!(parse_audit_diff_args(argv(&["audit-diff", "--base", "a..b"])).is_err());
    assert!(parse_audit_diff_args(argv(&["audit-diff", "--base", "main", "--staged"])).is_err());
    assert!(parse_audit_diff_args(argv(&["audit-diff", "--base", "main", "--working-tree"])).is_err());
    assert!(parse_audit_diff_args(argv(&["audit-diff", "--staged", "--working-tree"])).is_err());
    assert!(parse_audit_diff_args(argv(&["audit-diff", "--commit", "--output=/tmp/x"])).is_err());
    assert!(parse_audit_diff_args(argv(&["audit-diff", "--commit", "a..b"])).is_err());
    assert!(parse_audit_diff_args(argv(&["audit-diff", "--commit", "HEAD", "--base", "main"])).is_err());
    assert!(parse_audit_diff_args(argv(&["audit-diff", "--commit", "HEAD", "--staged"])).is_err());
    assert!(parse_audit_diff_args(argv(&["audit-diff", "--commit", "HEAD", "--working-tree"])).is_err());
    assert!(parse_audit_diff_args(argv(&["audit-diff", "--head"])).is_err());
    assert!(parse_audit_diff_args(argv(&["audit-diff", "--head", "--output=/tmp/x"])).is_err());
    assert!(parse_audit_diff_args(argv(&["audit-diff", "--head=a..b"])).is_err());
    assert!(parse_audit_diff_args(argv(&["audit-diff", "--head", "x", "--staged"])).is_err());
    assert!(parse_audit_diff_args(argv(&["audit-diff", "--head", "x", "--working-tree"])).is_err());
    assert!(parse_audit_diff_args(argv(&["audit-diff", "--head", "x", "--commit", "HEAD"])).is_err());

    let ranged = parse_audit_diff_args(argv(&["audit-diff", "--base=dev", "--head", "feature"])).unwrap();
    assert_eq!(
        resolve_audit_diff_scope(&ranged, master_repo.path()),
        crate::merge::DiffScope::Range { base: "dev".into(), head: "feature".into() }
    );
    let head_only = parse_audit_diff_args(argv(&["audit-diff", "--head=feature"])).unwrap();
    assert_eq!(
        resolve_audit_diff_scope(&head_only, master_repo.path()),
        crate::merge::DiffScope::Range { base: "master".into(), head: "feature".into() },
        "omitted --base resolves the default branch"
    );
    assert_eq!(
        resolve_audit_diff_scope(&d, master_repo.path()),
        crate::merge::DiffScope::Branch { base: "master".into() }
    );
    assert!(parse_audit_diff_args(argv(&["audit-diff", "--format", "xml"])).is_err());
    assert!(parse_audit_diff_args(argv(&["audit-diff", "--format", "github", "--json"])).is_err());
    assert!(parse_audit_diff_args(argv(&["audit-diff", "--format", "sarif", "--json"])).is_err());
    assert!(parse_audit_diff_args(argv(&["audit-diff", "--liveness=1"])).is_err());
    assert!(parse_audit_diff_args(argv(&["audit-diff", "--strict=1"])).is_err());
    assert!(AUDIT_DIFF_HELP.contains("Exit status"));
    assert!(AUDIT_DIFF_HELP.contains("untracked non-ignored files"));
    assert!(AUDIT_DIFF_HELP.contains("--commit <rev>"));
    assert!(AUDIT_DIFF_HELP.contains("--liveness"));
    assert!(AUDIT_DIFF_HELP.contains("sarif"));
}

#[test]
fn audit_diff_verdicts_map_clean_rejected_and_unavailable_to_exit_codes() {
    let repo = crate::worktree::tests::git_repo();
    let wt = crate::worktree::ensure(repo.path(), &QuarkId::new("opus"), "01CLIAUD").unwrap();
    std::fs::write(wt.path.join("ok.rs"), "pub fn ok() -> u8 { 1 }\n").unwrap();
    crate::worktree::commit_turn(&wt, "opus: clean").unwrap();
    let (code, report) = audit_diff_cli_outcome(
        crate::merge::audit_diff_with_scope(
            &wt.path,
            &crate::merge::DiffScope::Branch { base: "main".into() },
        ),
        "`main...HEAD`",
        AuditDiffFormat::Markdown,
        false,
    );
    assert_eq!(code, 0, "{report}");
    assert!(report.contains("clean"));

    let fake_secret = concat!("sk-", "ant-neverleak9876543210abcdef");
    std::fs::write(wt.path.join("key.rs"), format!("pub const K: &str = \"{fake_secret}\";\n")).unwrap();
    crate::worktree::commit_turn(&wt, "opus: secret").unwrap();
    let (code, report) = audit_diff_cli_outcome(
        crate::merge::audit_diff_with_scope(
            &wt.path,
            &crate::merge::DiffScope::Branch { base: "main".into() },
        ),
        "`main...HEAD`",
        AuditDiffFormat::Markdown,
        false,
    );
    assert_eq!(code, 1, "{report}");
    assert!(report.starts_with("Merge gate rejected by RedTeamAuditor"), "{report}");

    let (code, report) = audit_diff_cli_outcome(
        crate::merge::audit_diff_with_scope(
            &wt.path,
            &crate::merge::DiffScope::Branch { base: "no-such-ref".into() },
        ),
        "`no-such-ref...HEAD`",
        AuditDiffFormat::Markdown,
        false,
    );
    assert_eq!(code, 3, "fail closed: {report}");
    assert!(report.contains("fail-closed"), "{report}");
}

#[test]
fn audit_diff_prints_non_blocking_project_rule_warnings_with_exit_0_and_blocks_on_block_rule() {
    use hadron_lattice::gate_rules::{
        save_project_rules, ProjectGateRule, ProjectRulesFile, RuleSeverity, RULES_SCHEMA_VERSION,
    };

    let repo = crate::worktree::tests::git_repo();
    save_project_rules(
        repo.path(),
        &ProjectRulesFile {
            schema_version: RULES_SCHEMA_VERSION,
            rules: vec![
                ProjectGateRule {
                    id: "warn-fixme".into(),
                    name: "Flag FIXME".into(),
                    enabled: true,
                    pattern: r"\bFIXME\b".into(),
                    path_globs: vec!["**/*.rs".into()],
                    exclude_globs: vec![],
                    skip_tests: true,
                    severity: RuleSeverity::Warn,
                    message: "Track FIXME".into(),
                },
                ProjectGateRule {
                    id: "block-todo".into(),
                    name: "No todo!".into(),
                    enabled: true,
                    pattern: r"\btodo!\(".into(),
                    path_globs: vec!["**/*.rs".into()],
                    exclude_globs: vec![],
                    skip_tests: true,
                    severity: RuleSeverity::Block,
                    message: "Finish it".into(),
                },
            ],
        },
    )
    .unwrap();

    let wt = crate::worktree::ensure(repo.path(), &QuarkId::new("opus"), "01CLIRULE").unwrap();
    std::fs::write(wt.path.join("warn.rs"), "// FIXME: revisit\npub fn x() -> u8 { 1 }\n").unwrap();
    crate::worktree::commit_turn(&wt, "opus: warn").unwrap();
    let (code, report) = audit_diff_cli_outcome(
        crate::merge::audit_diff_with_scope(
            &wt.path,
            &crate::merge::DiffScope::Branch { base: "main".into() },
        ),
        "`main...HEAD`",
        AuditDiffFormat::Markdown,
        false,
    );
    assert_eq!(code, 0, "warn rule must exit 0: {report}");
    assert!(report.contains("non-blocking warning(s)"), "{report}");
    assert!(report.contains("Flag FIXME"), "{report}");

    // `--strict` turns non-blocking warnings into exit 1 across all formats.
    let (strict_code, strict_md) = audit_diff_cli_outcome(
        crate::merge::audit_diff_with_scope(
            &wt.path,
            &crate::merge::DiffScope::Branch { base: "main".into() },
        ),
        "`main...HEAD`",
        AuditDiffFormat::Markdown,
        true,
    );
    assert_eq!(strict_code, 1, "{strict_md}");
    assert!(strict_md.contains("--strict"), "{strict_md}");

    let (gh_code, gh_out) = audit_diff_cli_outcome(
        crate::merge::audit_diff_with_scope(
            &wt.path,
            &crate::merge::DiffScope::Branch { base: "main".into() },
        ),
        "`main...HEAD`",
        AuditDiffFormat::Github,
        true,
    );
    assert_eq!(gh_code, 1, "{gh_out}");
    assert!(gh_out.contains("::warning file=warn.rs,line=1::ProjectRule (Flag FIXME):"), "{gh_out}");

    std::fs::write(wt.path.join("block.rs"), "pub fn y() { todo!(); }\n").unwrap();
    crate::worktree::commit_turn(&wt, "opus: block").unwrap();
    let (code, report) = audit_diff_cli_outcome(
        crate::merge::audit_diff_with_scope(
            &wt.path,
            &crate::merge::DiffScope::Branch { base: "main".into() },
        ),
        "`main...HEAD`",
        AuditDiffFormat::Markdown,
        false,
    );
    assert_eq!(code, 1, "block rule must exit 1: {report}");
    assert!(report.contains("No todo!"), "{report}");
    assert!(report.contains("Warnings (non-blocking):"), "warnings must survive rejection: {report}");

    // JSON format preserves structured report, invariant_blocks, and warnings.
    let (json_code, json_out) = audit_diff_cli_outcome(
        crate::merge::audit_diff_with_scope(
            &wt.path,
            &crate::merge::DiffScope::Branch { base: "main".into() },
        ),
        "`main...HEAD`",
        AuditDiffFormat::Json,
        false,
    );
    assert_eq!(json_code, 1, "{json_out}");
    let parsed_json: serde_json::Value = serde_json::from_str(&json_out).unwrap();
    assert_eq!(parsed_json["passed"], false);
    assert_eq!(parsed_json["exit_code"], 1);
    assert_eq!(parsed_json["report"]["invariant_blocks"][0]["rule_name"], "No todo!");
    assert_eq!(parsed_json["report"]["warnings"][0]["rule_name"], "Flag FIXME");

    // SARIF format emits valid SARIF 2.1.0 JSON for Report, strict warnings, RuleError, and Unavailable.
    let (sarif_code, sarif_out) = audit_diff_cli_outcome(
        crate::merge::audit_diff_with_scope(
            &wt.path,
            &crate::merge::DiffScope::Branch { base: "main".into() },
        ),
        "`main...HEAD`",
        AuditDiffFormat::Sarif,
        false,
    );
    assert_eq!(sarif_code, 1, "{sarif_out}");
    let sarif_json: serde_json::Value = serde_json::from_str(&sarif_out).unwrap();
    assert_eq!(sarif_json["version"], "2.1.0");
    assert_eq!(sarif_json["runs"][0]["tool"]["driver"]["name"], "hadron");
    assert_eq!(sarif_json["runs"][0]["results"].as_array().unwrap().len(), 2);

    // Single-commit audit on the warn-only commit exits 0 (and 1 under --strict) with valid SARIF.
    let warn_sha = crate::snapshot::git(&wt.path, &["rev-parse", "HEAD~1"])
        .unwrap()
        .trim()
        .to_string();
    let (commit_code, commit_sarif) = audit_diff_cli_outcome(
        crate::merge::audit_diff_with_scope(
            &wt.path,
            &crate::merge::DiffScope::Commit { rev: warn_sha.clone() },
        ),
        &format!("commit `{warn_sha}`"),
        AuditDiffFormat::Sarif,
        false,
    );
    assert_eq!(commit_code, 0, "{commit_sarif}");
    let commit_json: serde_json::Value = serde_json::from_str(&commit_sarif).unwrap();
    assert_eq!(commit_json["runs"][0]["results"][0]["level"], "warning");

    let (commit_strict_code, _) = audit_diff_cli_outcome(
        crate::merge::audit_diff_with_scope(
            &wt.path,
            &crate::merge::DiffScope::Commit { rev: warn_sha },
        ),
        "commit",
        AuditDiffFormat::Sarif,
        true,
    );
    assert_eq!(commit_strict_code, 1);

    let (unavail_code, unavail_sarif) = audit_diff_cli_outcome(
        crate::merge::StructuredDiffAudit::Unavailable("missing rev".into()),
        "commit `missing`",
        AuditDiffFormat::Sarif,
        false,
    );
    assert_eq!(unavail_code, 3);
    let unavail_json: serde_json::Value = serde_json::from_str(&unavail_sarif).unwrap();
    assert_eq!(unavail_json["version"], "2.1.0");
    assert_eq!(
        unavail_json["runs"][0]["results"][0]["ruleId"],
        "hadron/audit/unavailable"
    );
}

#[test]
fn audit_diff_liveness_is_opt_in_and_surfaces_across_all_formats_and_strict() {
    let repo = crate::worktree::tests::git_repo();
    let wt = crate::worktree::ensure(repo.path(), &QuarkId::new("opus"), "01CLILIVE").unwrap();
    std::fs::create_dir_all(wt.path.join("src")).unwrap();
    std::fs::write(
        wt.path.join("src/lib.rs"),
        "pub fn unwired_symbol() {}\npub fn wired_symbol() {}\n",
    )
    .unwrap();
    std::fs::write(
        wt.path.join("src/main.rs"),
        "fn main() { let _ = \"unwired_symbol\"; crate::lib::wired_symbol(); }\n",
    )
    .unwrap();
    crate::worktree::commit_turn(&wt, "opus: add pub symbols").unwrap();
    let scope = crate::merge::DiffScope::Branch { base: "main".into() };

    // Default-off fast path skips liveness and omits `liveness` from JSON.
    let (default_code, default_json_raw) = audit_diff_cli_outcome(
        crate::merge::audit_diff_with_scope_with_liveness(&wt.path, &scope, false),
        "`main...HEAD`",
        AuditDiffFormat::Json,
        false,
    );
    assert_eq!(default_code, 0, "{default_json_raw}");
    let default_json: serde_json::Value = serde_json::from_str(&default_json_raw).unwrap();
    assert!(default_json["report"].get("liveness").is_none(), "{default_json}");

    // Opt-in `--liveness` warns (exit 0) in Markdown, JSON, GitHub, and SARIF.
    let (md_code, md_out) = audit_diff_cli_outcome(
        crate::merge::audit_diff_with_scope_with_liveness(&wt.path, &scope, true),
        "`main...HEAD`",
        AuditDiffFormat::Markdown,
        false,
    );
    assert_eq!(md_code, 0, "{md_out}");
    assert!(md_out.contains("non-blocking warning(s)"), "{md_out}");
    assert!(md_out.contains("`unwired_symbol`"), "{md_out}");
    assert!(!md_out.contains("`wired_symbol`"), "{md_out}");

    let (json_code, json_out) = audit_diff_cli_outcome(
        crate::merge::audit_diff_with_scope_with_liveness(&wt.path, &scope, true),
        "`main...HEAD`",
        AuditDiffFormat::Json,
        false,
    );
    assert_eq!(json_code, 0, "{json_out}");
    let parsed_json: serde_json::Value = serde_json::from_str(&json_out).unwrap();
    assert_eq!(parsed_json["passed"], true);
    assert_eq!(parsed_json["report"]["liveness"]["checked_symbols"], 2);
    assert_eq!(
        parsed_json["report"]["liveness"]["unwired"][0]["symbol"],
        "unwired_symbol"
    );

    let (gh_code, gh_out) = audit_diff_cli_outcome(
        crate::merge::audit_diff_with_scope_with_liveness(&wt.path, &scope, true),
        "`main...HEAD`",
        AuditDiffFormat::Github,
        false,
    );
    assert_eq!(gh_code, 0, "{gh_out}");
    assert!(
        gh_out.contains("::warning file=src/lib.rs,line=1::Rule 1 Liveness (fn unwired_symbol):"),
        "{gh_out}"
    );

    let (sarif_code, sarif_out) = audit_diff_cli_outcome(
        crate::merge::audit_diff_with_scope_with_liveness(&wt.path, &scope, true),
        "`main...HEAD`",
        AuditDiffFormat::Sarif,
        false,
    );
    assert_eq!(sarif_code, 0, "{sarif_out}");
    let sarif_json: serde_json::Value = serde_json::from_str(&sarif_out).unwrap();
    assert_eq!(
        sarif_json["runs"][0]["results"][0]["ruleId"],
        "hadron/liveness/unwired-symbol"
    );
    assert_eq!(sarif_json["runs"][0]["results"][0]["level"], "warning");

    // `--strict` converts liveness warnings to exit 1 across CLI execution.
    let strict_exit = run_audit_diff_cli(argv(&[
        "audit-diff",
        "--base",
        "main",
        "--repo",
        wt.path.to_str().unwrap(),
        "--liveness",
        "--strict",
        "--json",
    ]));
    assert_eq!(strict_exit, 1);
}

#[test]
fn audit_diff_liveness_from_subdirectory_scans_whole_repo_without_false_positives() {
    let repo = crate::worktree::tests::git_repo();
    let wt = crate::worktree::ensure(repo.path(), &QuarkId::new("opus"), "01CLISUB").unwrap();
    let crate_a_src = wt.path.join("crates/a/src");
    let crate_b_src = wt.path.join("crates/b/src");
    std::fs::create_dir_all(&crate_a_src).unwrap();
    std::fs::create_dir_all(&crate_b_src).unwrap();
    std::fs::write(crate_a_src.join("lib.rs"), "pub fn cross_crate_helper() {}\n").unwrap();
    std::fs::write(
        crate_b_src.join("main.rs"),
        "fn main() { crate_a::cross_crate_helper(); }\n",
    )
    .unwrap();
    crate::worktree::commit_turn(&wt, "opus: add cross-crate helper and caller").unwrap();

    let subdir = wt.path.join("crates/a");
    // Without `--show-toplevel` resolution, scanning only `subdir` misses the caller in `crates/b`.
    let scoped_without_toplevel = crate::merge::audit_diff_with_scope_with_liveness(
        &subdir,
        &crate::merge::DiffScope::Branch { base: "main".into() },
        true,
    );
    match scoped_without_toplevel {
        crate::merge::StructuredDiffAudit::Report(report) => {
            let unwired: Vec<&str> = report
                .liveness
                .as_ref()
                .unwrap()
                .unwired
                .iter()
                .map(|u| u.symbol.as_str())
                .collect();
            assert_eq!(unwired, vec!["cross_crate_helper"]);
        }
        other => panic!("expected Report, got {other:?}"),
    }

    // `snapshot::git_toplevel` maps `subdir` back to the worktree root and returns `None` on non-git dirs.
    assert_eq!(
        std::fs::canonicalize(crate::snapshot::git_toplevel(&subdir).unwrap()).unwrap(),
        std::fs::canonicalize(&wt.path).unwrap()
    );
    let non_git = tempfile::tempdir().unwrap();
    assert_eq!(crate::snapshot::git_toplevel(non_git.path()), None);

    // `run_audit_diff_cli` invoked from `subdir` resolves toplevel, finds `crates/b` caller, and exits 0.
    let cli_exit = run_audit_diff_cli(argv(&[
        "audit-diff",
        "--base",
        "main",
        "--repo",
        subdir.to_str().unwrap(),
        "--liveness",
        "--strict",
        "--json",
    ]));
    assert_eq!(cli_exit, 0);
}

#[test]
fn audit_diff_surfaces_nucleus_integrity_warnings_across_all_formats_and_strict() {
    let repo = crate::worktree::tests::git_repo();
    let wt = crate::worktree::ensure(repo.path(), &QuarkId::new("opus"), "01CLINUC").unwrap();
    std::fs::write(wt.path.join("ok.rs"), "pub fn ok() -> u8 { 1 }\n").unwrap();
    crate::worktree::commit_turn(&wt, "opus: clean").unwrap();
    let scope = crate::merge::DiffScope::Branch { base: "main".into() };

    // Absent .hadron/nucleus/ -> clean with 0 warnings.
    let mut clean_audit = crate::merge::audit_diff_with_scope(&wt.path, &scope);
    append_nucleus_warnings(&wt.path, &mut clean_audit);
    let (clean_code, clean_md) =
        audit_diff_cli_outcome(clean_audit, "`main...HEAD`", AuditDiffFormat::Markdown, true);
    assert_eq!(clean_code, 0, "{clean_md}");

    // Create oversized features.md row in repo's shared .hadron/nucleus/.
    let nucleus = repo.path().join(".hadron").join("nucleus");
    std::fs::create_dir_all(nucleus.join("notes")).unwrap();
    let big = "x".repeat(hadron_gatekeeper::FEATURE_ROW_MAX_CHARS);
    std::fs::write(
        nucleus.join("features.md"),
        format!("| **Huge Row** | {big} | Live | `src/lib.rs` |\n"),
    )
    .unwrap();

    let make_audit = || {
        let mut a = crate::merge::audit_diff_with_scope(&wt.path, &scope);
        append_nucleus_warnings(&wt.path, &mut a);
        a
    };

    // Markdown: exit 0 without --strict, exit 1 with --strict.
    let (md_code, md_out) =
        audit_diff_cli_outcome(make_audit(), "`main...HEAD`", AuditDiffFormat::Markdown, false);
    assert_eq!(md_code, 0, "{md_out}");
    assert!(md_out.contains("NucleusIntegrity"), "{md_out}");
    assert!(md_out.contains("Huge Row"), "{md_out}");

    // JSON format: surfaces warning in report.warnings.
    let (json_code, json_out) =
        audit_diff_cli_outcome(make_audit(), "`main...HEAD`", AuditDiffFormat::Json, false);
    assert_eq!(json_code, 0, "{json_out}");
    let json: serde_json::Value = serde_json::from_str(&json_out).unwrap();
    assert_eq!(json["report"]["warnings"][0]["rule_name"], "NucleusIntegrity");

    // GitHub format: emits ::warning annotation.
    let (gh_code, gh_out) =
        audit_diff_cli_outcome(make_audit(), "`main...HEAD`", AuditDiffFormat::Github, false);
    assert_eq!(gh_code, 0, "{gh_out}");
    assert!(
        gh_out.contains("::warning file=.hadron/nucleus/features.md::ProjectRule (NucleusIntegrity):"),
        "{gh_out}"
    );

    // SARIF format: emits warning result.
    let (sarif_code, sarif_out) =
        audit_diff_cli_outcome(make_audit(), "`main...HEAD`", AuditDiffFormat::Sarif, false);
    assert_eq!(sarif_code, 0, "{sarif_out}");
    let sarif: serde_json::Value = serde_json::from_str(&sarif_out).unwrap();
    assert_eq!(sarif["runs"][0]["results"][0]["level"], "warning");

    // End-to-end CLI with --strict exits 1.
    let strict_exit = run_audit_diff_cli(argv(&[
        "audit-diff",
        "--base",
        "main",
        "--repo",
        wt.path.to_str().unwrap(),
        "--strict",
        "--json",
    ]));
    assert_eq!(strict_exit, 1);
}

#[test]
fn rules_cli_parses_and_executes_list_init_force_and_validate() {
    assert!(is_rules_invocation(argv(&["rules"])));
    assert!(!is_rules_invocation(argv(&["eval", "rules"])));

    assert_eq!(
        parse_rules_args(argv(&["rules"])).unwrap(),
        RulesArgs {
            action: RulesAction::List,
            repo: None,
            json: false,
            help: false,
        }
    );
    assert_eq!(
        parse_rules_args(argv(&["rules", "init", "rust", "--force", "--json"])).unwrap(),
        RulesArgs {
            action: RulesAction::Init {
                preset: "rust".to_string(),
                force: true,
            },
            repo: None,
            json: true,
            help: false,
        }
    );
    assert_eq!(
        parse_rules_args(argv(&["rules", "validate", "--repo=/tmp/r"])).unwrap(),
        RulesArgs {
            action: RulesAction::Validate,
            repo: Some(PathBuf::from("/tmp/r")),
            json: false,
            help: false,
        }
    );

    // Usage error cases.
    assert!(parse_rules_args(argv(&["rules", "init"])).is_err());
    assert!(parse_rules_args(argv(&["rules", "init", "unknown-lang"])).is_err());
    assert!(parse_rules_args(argv(&["rules", "list", "--force"])).is_err());
    assert!(parse_rules_args(argv(&["rules", "validate", "--force"])).is_err());
    assert!(parse_rules_args(argv(&["rules", "bogus"])).is_err());
    assert!(parse_rules_args(argv(&["rules", "--unknown"])).is_err());

    let repo = tempdir().unwrap();

    // Empty repo list & validate succeed cleanly.
    let (code, out) =
        execute_rules_cli(&parse_rules_args(argv(&["rules", "list"])).unwrap(), repo.path());
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("0 rules configured"), "{out}");

    let (code, out) =
        execute_rules_cli(&parse_rules_args(argv(&["rules", "validate"])).unwrap(), repo.path());
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("valid (0 rule(s)"), "{out}");

    // Init seeds starter preset and refuses overwrite without --force.
    let (code, out) = execute_rules_cli(
        &parse_rules_args(argv(&["rules", "init", "rust"])).unwrap(),
        repo.path(),
    );
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("`rust` starter rule(s)"), "{out}");

    let (code, out) = execute_rules_cli(
        &parse_rules_args(argv(&["rules", "init", "typescript"])).unwrap(),
        repo.path(),
    );
    assert_eq!(code, 1, "must refuse overwrite without --force: {out}");
    assert!(out.contains("--force"), "{out}");

    let (code, out) = execute_rules_cli(
        &parse_rules_args(argv(&["rules", "init", "typescript", "--force", "--json"])).unwrap(),
        repo.path(),
    );
    assert_eq!(code, 0, "{out}");
    let json: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(json["ok"], true);
    assert_eq!(json["preset"], "typescript");
    assert!(json["rule_count"].as_u64().unwrap_or(0) >= 1);

    // List --json outputs seeded rules.
    let (code, out) = execute_rules_cli(
        &parse_rules_args(argv(&["rules", "list", "--json"])).unwrap(),
        repo.path(),
    );
    assert_eq!(code, 0, "{out}");
    let list_json: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(list_json["ok"], true);
    assert_eq!(list_json["rules"][0]["id"], "ts-no-ts-ignore");

    // Validate catches invalid regexes fail-closed with exit 1.
    let mut invalid = hadron_lattice::gate_rules::load_project_rules(repo.path()).unwrap();
    invalid.rules[0].pattern = "[unclosed".to_string();
    hadron_lattice::gate_rules::save_project_rules(repo.path(), &invalid).unwrap();
    let (code, out) = execute_rules_cli(
        &parse_rules_args(argv(&["rules", "validate", "--json"])).unwrap(),
        repo.path(),
    );
    assert_eq!(code, 1, "invalid regex must exit 1: {out}");
    let val_json: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(val_json["ok"], false);
    assert!(val_json["error"].as_str().unwrap_or("").contains("invalid regex"));
}

#[test]
fn explicit_team_wins() {
    let dir = tempdir().unwrap();
    let field = dir.path().join(".hadron").join("field.jsonl");
    let explicit = dir.path().join("custom-team.json");
    assert_eq!(
        resolve_team_path(Some(explicit.clone()), &field),
        Some(explicit)
    );
}

#[test]
fn discovers_team_json_next_to_the_field() {
    // The .hadron/ convention: team.json sits beside the field.
    let dir = tempdir().unwrap();
    let hadron = dir.path().join(".hadron");
    std::fs::create_dir_all(&hadron).unwrap();
    let field = hadron.join("field.jsonl");
    let sibling = hadron.join("team.json");
    std::fs::write(&sibling, "{}").unwrap();
    assert_eq!(resolve_team_path(None, &field), Some(sibling));
}

/// Change detection is on the bytes, and it fires **once** per change.
#[test]
fn the_team_file_is_only_reported_when_it_actually_changes() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("team.json");
    std::fs::write(&path, "{\"quarks\":[]}").unwrap();

    let mut last_seen = None;
    assert!(poll_team_file(&path, &mut last_seen).is_some(), "first read is a change");
    assert!(poll_team_file(&path, &mut last_seen).is_none(), "unchanged file must be silent");

    std::fs::write(&path, "{\"quarks\":[],\"x\":1}").unwrap();
    assert!(poll_team_file(&path, &mut last_seen).is_some(), "a real edit must be seen");
    assert!(poll_team_file(&path, &mut last_seen).is_none());
}

/// A malformed file must not re-warn on every tick — `last_seen` tracks the last
/// bytes *read*, not the last bytes that parsed.
#[test]
fn a_file_left_malformed_is_reported_once_not_forever() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("team.json");
    std::fs::write(&path, "{ this is not json").unwrap();

    let mut last_seen = None;
    let text = poll_team_file(&path, &mut last_seen).expect("the change is seen");
    assert!(parse_team(&text).is_err(), "and it is rejected, not read as an empty team");
    assert!(
        poll_team_file(&path, &mut last_seen).is_none(),
        "the same broken bytes must not be re-reported every interval"
    );
}

/// The torn-write guard, stated as the property that matters: a half-written
/// `team.json` is an ERROR, never an empty team. If it parsed as empty, the daemon
/// would unseat the entire swarm mid-save.
#[test]
fn a_truncated_team_file_is_an_error_and_not_an_empty_team() {
    let full = "{\"quarks\":[{\"id\":\"opus\",\"provider\":\"claude\",\"model\":\"opus\",\"flavor\":\"orchestrator\"}]}";
    let torn = &full[..full.len() / 2];
    assert!(parse_team(torn).is_err(), "a torn read must not be mistaken for 'nobody is seated'");
    assert_eq!(parse_team(full).unwrap().quarks.len(), 1);
}

#[test]
fn no_sibling_and_no_config_falls_through_to_none() {
    // No team.json beside the field. (The config-dir default is env-dependent;
    // in a clean temp field dir with no sibling, discovery must not invent one.)
    let dir = tempdir().unwrap();
    let field = dir.path().join(".hadron").join("field.jsonl");
    let resolved = resolve_team_path(None, &field);
    // Either None (no config file) or the real config path — never the sibling.
    if let Some(p) = resolved {
        assert_ne!(p, field.parent().unwrap().join("team.json"));
    }
}

/// `seat_quarks`' whole reason to return rows instead of printing per-seat: the
/// startup summary must be ONE table built from a known roster, not six-odd
/// separate lines. Assert on the rows it hands back, and on what
/// `term::seating_table` renders from them — the seam Task 2 converts.
#[test]
fn seat_quarks_returns_one_row_per_seat_with_its_enabled_state() {
    use hadron_lattice::secrets::MemoryStore;
    use hadron_lattice::Seat;

    let mut disabled = Seat::cli(QuarkId::new("cli-agy"), "agy", "", Flavor::Worker);
    disabled.enabled = false;
    let team = Team {
        quarks: vec![
            Seat::cli(QuarkId::new("opus"), "agy", "opus-4.8", Flavor::Orchestrator),
            disabled,
        ],
        ..Default::default()
    };
    let dir = tempdir().unwrap();
    let store = MemoryStore::new();

    let (quarks, mode_label, rows) = seat_quarks(&team, None, dir.path(), &store);

    assert_eq!(quarks.len(), 2, "both seats must build — neither is malformed");
    assert_eq!(mode_label, "live mode (real CLIs — real budget)");
    assert_eq!(rows.len(), 2, "one SeatRow per seat, not one line per fact about it");
    assert_eq!(rows[0].id, "opus");
    assert!(rows[0].enabled);
    assert!(!rows[1].enabled, "the disabled seat's row must carry that state");

    let table = term::seating_table(&rows);
    assert_eq!(table.len(), 2);
    assert!(table[0].contains("opus") && table[0].contains("opus-4.8"));
    assert!(table[1].contains("disabled"), "a disabled seat is a column, not a second line");
}

/// An empty team seats nobody, whether or not a file was found. There is no mock
/// pair left to stand in: a fake '@Claude' acknowledging a real instruction is
/// worse than a daemon that refuses to start, and "no file at all" is no different
/// — a human with no team.json wants the wizard, not a puppet answering for them.
#[test]
fn an_empty_team_seats_nobody_and_is_never_mocked() {
    use hadron_lattice::secrets::MemoryStore;

    let dir = tempdir().unwrap();
    let store = MemoryStore::new();
    let found = dir.path().join("team.json");

    for team_path in [Some(found.as_path()), None] {
        let (quarks, label, rows) =
            seat_quarks(&Team::default(), team_path, dir.path(), &store);
        assert!(quarks.is_empty(), "no seats, and no fakes standing in for them");
        assert_eq!(label, "no usable team");
        assert!(rows.is_empty());
    }
}

#[test]
fn is_statusline_invocation_detects_statusline_flag() {
    assert!(is_statusline_invocation(["--statusline".to_string()]));
    assert!(is_statusline_invocation([
        "--other".to_string(),
        "--statusline".to_string(),
    ]));
    assert!(!is_statusline_invocation(Vec::<String>::new()));
    assert!(!is_statusline_invocation([
        ".hadron/field.jsonl".to_string(),
        "--interval-ms".to_string(),
        "500".to_string(),
    ]));
}

#[test]
fn is_mcp_invocation_and_field_path_resolution() {
    assert!(is_mcp_invocation(["--mcp".to_string()]));
    assert!(is_mcp_invocation([
        "--mcp".to_string(),
        "/tmp/proj/.hadron/field.jsonl".to_string(),
    ]));
    assert!(!is_mcp_invocation([".hadron/field.jsonl".to_string()]));

    let cwd = Path::new("/workspace/demo");
    assert_eq!(
        parse_mcp_field_path(["--mcp".to_string()], cwd),
        cwd.join(".hadron").join("field.jsonl")
    );
    assert_eq!(
        parse_mcp_field_path(
            ["--mcp".to_string(), "/custom/field.jsonl".to_string()],
            cwd
        ),
        PathBuf::from("/custom/field.jsonl")
    );
    assert_eq!(
        parse_mcp_field_path(
            [
                "--mcp".to_string(),
                "--field".to_string(),
                "/alt/field.jsonl".to_string()
            ],
            cwd
        ),
        PathBuf::from("/alt/field.jsonl")
    );
}

#[test]
fn eval_subcommand_parses_flags_and_runs_end_to_end() {
    assert!(is_eval_invocation(["eval".to_string(), "f.jsonl".to_string()]));
    assert!(!is_eval_invocation(["f.jsonl".to_string()]));

    let parsed = parse_eval_args([
        "eval".to_string(),
        "/tmp/field.jsonl".to_string(),
        "--recent".to_string(),
        "3".to_string(),
        "--json".to_string(),
        "--baseline".to_string(),
        "/tmp/base.json".to_string(),
    ])
    .unwrap();
    assert_eq!(parsed.field_path, Some(PathBuf::from("/tmp/field.jsonl")));
    assert_eq!(parsed.recent, Some(3));
    assert!(parsed.json);
    assert_eq!(parsed.baseline, Some(PathBuf::from("/tmp/base.json")));
    assert!(!parsed.help);

    let recent_eq = parse_eval_args([
        "eval".to_string(),
        "--recent=2".to_string(),
    ])
    .unwrap();
    assert_eq!(recent_eq.recent, Some(2));
    assert!(parse_eval_args(["eval".to_string(), "--recent".to_string()]).is_err());
    assert!(parse_eval_args(["eval".to_string(), "--recent=abc".to_string()]).is_err());
    assert!(parse_eval_args(["eval".to_string(), "--recent=".to_string()]).is_err());

    let help = parse_eval_args(["eval".to_string(), "--help".to_string()]).unwrap();
    assert!(help.help);

    // Omitting <field.jsonl> defaults cleanly (`field_path: None`).
    let default_args = parse_eval_args(["eval".to_string()]).unwrap();
    assert_eq!(default_args.field_path, None);
    assert!(!default_args.json);

    // `--field <path>` and `--field=<path>` both bind `field_path`.
    let flag_args = parse_eval_args([
        "eval".to_string(),
        "--field".to_string(),
        "/tmp/custom.jsonl".to_string(),
        "--json".to_string(),
    ])
    .unwrap();
    assert_eq!(flag_args.field_path, Some(PathBuf::from("/tmp/custom.jsonl")));
    assert!(flag_args.json);

    let eq_args = parse_eval_args([
        "eval".to_string(),
        "--field=/tmp/eq.jsonl".to_string(),
    ])
    .unwrap();
    assert_eq!(eq_args.field_path, Some(PathBuf::from("/tmp/eq.jsonl")));

    // Missing value or duplicate field path must still error.
    assert!(parse_eval_args(["eval".to_string(), "--field".to_string()]).is_err());
    assert!(parse_eval_args(["eval".to_string(), "--field=".to_string()]).is_err());
    assert!(parse_eval_args([
        "eval".to_string(),
        "--field".to_string(),
        "a.jsonl".to_string(),
        "b.jsonl".to_string(),
    ])
    .is_err());
    assert!(parse_eval_args(["eval".to_string(), "f.jsonl".to_string(), "--bogus".to_string()]).is_err());

    // Default resolution picks local `.hadron/field.jsonl` when present.
    let local_root = tempdir().unwrap();
    std::fs::create_dir_all(local_root.path().join(".hadron")).unwrap();
    let local_field = local_root.path().join(".hadron").join("field.jsonl");
    std::fs::write(&local_field, "").unwrap();
    assert_eq!(resolve_default_eval_field_path(local_root.path()), local_field);

    let empty_dir = tempdir().unwrap();
    assert_eq!(
        resolve_default_eval_field_path(empty_dir.path()),
        PathBuf::from(".hadron/field.jsonl")
    );

    let dir = tempdir().unwrap();
    let field = dir.path().join("field.jsonl");
    let ev = hadron_lattice::Event::new(
        hadron_lattice::Actor::Human,
        None,
        hadron_lattice::Kind::Message {
            body: "@team quick status".to_string(),
        },
    );
    hadron_lattice::io::append_event(&field, &ev).unwrap();

    let report = crate::eval::evaluate_field_file(&field, None).unwrap();
    assert_eq!(report.broadcast_count, 1);

    let baseline_path = dir.path().join("baseline.json");
    std::fs::write(&baseline_path, report.to_json_pretty().unwrap()).unwrap();

    let code = run_eval_cli([
        "eval".to_string(),
        field.to_string_lossy().to_string(),
        "--json".to_string(),
        "--baseline".to_string(),
        baseline_path.to_string_lossy().to_string(),
    ])
    .unwrap();
    assert_eq!(code, 0);

    // Future baseline schema_version > EVAL_SCHEMA_VERSION must be rejected.
    let mut future_baseline: serde_json::Value =
        serde_json::from_str(&report.to_json_pretty().unwrap()).unwrap();
    future_baseline["schema_version"] = serde_json::json!(crate::eval::EVAL_SCHEMA_VERSION + 1);
    let future_path = dir.path().join("future_baseline.json");
    std::fs::write(&future_path, future_baseline.to_string()).unwrap();
    let err = run_eval_cli([
        "eval".to_string(),
        field.to_string_lossy().to_string(),
        "--baseline".to_string(),
        future_path.to_string_lossy().to_string(),
    ])
    .unwrap_err();
    assert!(err.to_string().contains("schema_version"));
}

#[test]
fn top_level_version_help_and_subcommand_help_exits() {
    assert_eq!(
        format_version_line(),
        format!("hadron-gluon {}", env!("CARGO_PKG_VERSION"))
    );
    let usage = format_top_level_usage();
    assert!(usage.contains("hadron-gluon --version | -V"), "{usage}");
    assert!(usage.contains("hadron-gluon --help | -h"), "{usage}");
    assert!(usage.contains("audit-diff"), "{usage}");
    assert!(usage.contains("rules"), "{usage}");
    assert!(usage.contains("hook"), "{usage}");
    assert!(usage.contains("eval"), "{usage}");

    assert_eq!(
        parse_top_level_args(argv(&["--version"])).unwrap(),
        TopLevelCommand::Version
    );
    assert_eq!(
        parse_top_level_args(argv(&["-V"])).unwrap(),
        TopLevelCommand::Version
    );
    assert_eq!(
        parse_top_level_args(argv(&["--help"])).unwrap(),
        TopLevelCommand::Help
    );
    assert_eq!(
        parse_top_level_args(argv(&["-h"])).unwrap(),
        TopLevelCommand::Help
    );

    let daemon = parse_top_level_args(argv(&[
        ".hadron/field.jsonl",
        "--interval-ms",
        "250",
        "--team=/tmp/team.json",
    ]))
    .unwrap();
    assert_eq!(
        daemon,
        TopLevelCommand::Daemon(Args {
            field_path: PathBuf::from(".hadron/field.jsonl"),
            interval: Duration::from_millis(250),
            team_path: Some(PathBuf::from("/tmp/team.json")),
        })
    );

    // Invalid flags and missing args return Err (mapped to exit 2 on stderr).
    assert!(parse_top_level_args(argv(&[])).is_err());
    assert!(parse_top_level_args(argv(&["--bogus"])).is_err());
    assert!(parse_top_level_args(argv(&["--version", "--bogus"])).is_err());
    assert!(parse_top_level_args(argv(&["--version=1"])).is_err());
    assert!(parse_top_level_args(argv(&["--help=1"])).is_err());
    assert!(parse_top_level_args(argv(&["--interval-ms"])).is_err());
    assert!(parse_top_level_args(argv(&["--interval-ms", "abc", "f.jsonl"])).is_err());
    assert_eq!(
        parse_top_level_args(argv(&["--interval-ms", "0", "f.jsonl"])).unwrap_err(),
        "--interval-ms requires a positive integer"
    );
    assert_eq!(
        parse_top_level_args(argv(&["--interval-ms=0", "f.jsonl"])).unwrap_err(),
        "--interval-ms requires a positive integer"
    );
    assert!(parse_top_level_args(argv(&["--team"])).is_err());
    assert!(parse_top_level_args(argv(&["a.jsonl", "b.jsonl"])).is_err());

    // Subcommand `--help` / `-h` return exit 0, while invalid args return exit 2.
    assert_eq!(run_audit_diff_cli(argv(&["audit-diff", "--help"])), 0);
    assert_eq!(run_audit_diff_cli(argv(&["audit-diff", "-h"])), 0);
    assert_eq!(run_audit_diff_cli(argv(&["audit-diff", "--bogus"])), 2);
    assert_eq!(run_audit_diff_cli(argv(&["audit-diff", "--base"])), 2);

    assert_eq!(run_rules_cli(argv(&["rules", "--help"])), 0);
    assert_eq!(run_rules_cli(argv(&["rules", "-h"])), 0);
    assert_eq!(run_rules_cli(argv(&["rules", "init", "--help"])), 0);
    assert_eq!(run_rules_cli(argv(&["rules", "test", "--help"])), 0);
    assert_eq!(run_rules_cli(argv(&["rules", "--bogus"])), 2);
    assert_eq!(run_rules_cli(argv(&["rules", "init"])), 2);
    assert_eq!(run_rules_cli(argv(&["rules", "test"])), 2);
    assert!(RULES_HELP.contains("test"));
    assert!(RULES_HELP.contains("--strict"));

    assert_eq!(run_eval_cli(argv(&["eval", "--help"])).unwrap(), 0);
    assert_eq!(run_eval_cli(argv(&["eval", "-h"])).unwrap(), 0);
    assert_eq!(run_eval_cli(argv(&["eval", "--bogus"])).unwrap(), 2);
    assert_eq!(run_eval_cli(argv(&["eval", "--recent"])).unwrap(), 2);
}

#[test]
fn rules_test_parses_evaluates_line_and_file_and_enforces_guards() {
    assert_eq!(
        parse_rules_args(argv(&[
            "rules",
            "test",
            "--path",
            "./src/app.ts",
            "--line",
            "console.log(1)",
            "--strict",
            "--json",
        ]))
        .unwrap(),
        RulesArgs {
            action: RulesAction::Test {
                input: RulesTestInput::Line {
                    path: "src/app.ts".to_string(),
                    line: "console.log(1)".to_string(),
                },
                strict: true,
            },
            repo: None,
            json: true,
            help: false,
        }
    );
    assert_eq!(
        parse_rules_args(argv(&["rules", "test", "--file=/tmp/sample.rs"])).unwrap(),
        RulesArgs {
            action: RulesAction::Test {
                input: RulesTestInput::File {
                    file: PathBuf::from("/tmp/sample.rs"),
                    path: None,
                },
                strict: false,
            },
            repo: None,
            json: false,
            help: false,
        }
    );

    // Usage errors (exit 2 at CLI boundary).
    assert!(parse_rules_args(argv(&["rules", "test"])).is_err());
    assert!(parse_rules_args(argv(&["rules", "test", "--line", "x"])).is_err());
    assert!(parse_rules_args(argv(&["rules", "test", "--path", "a.rs"])).is_err());
    assert!(parse_rules_args(argv(&[
        "rules",
        "test",
        "--file",
        "a.rs",
        "--line",
        "x",
    ]))
    .is_err());
    assert!(parse_rules_args(argv(&[
        "rules",
        "test",
        "--path",
        "../secret.rs",
        "--line",
        "x",
    ]))
    .is_err());
    assert!(parse_rules_args(argv(&[
        "rules",
        "test",
        "--path",
        "/etc/passwd",
        "--line",
        "x",
    ]))
    .is_err());
    assert!(parse_rules_args(argv(&["rules", "test", "--file", "a.rs", "--force"])).is_err());
    assert!(parse_rules_args(argv(&["rules", "list", "--strict"])).is_err());
    assert!(parse_rules_args(argv(&["rules", "list", "--path", "a.rs"])).is_err());

    let repo = tempdir().unwrap();
    let (code, _) = execute_rules_cli(
        &parse_rules_args(argv(&["rules", "init", "typescript"])).unwrap(),
        repo.path(),
    );
    assert_eq!(code, 0);

    // Warn rule exits 0 without --strict and 1 with --strict.
    let (code, out) = execute_rules_cli(
        &parse_rules_args(argv(&[
            "rules",
            "test",
            "--path",
            "src/app.ts",
            "--line",
            "console.log('hi');",
        ]))
        .unwrap(),
        repo.path(),
    );
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("[WARN]"), "{out}");

    let (strict_code, strict_out) = execute_rules_cli(
        &parse_rules_args(argv(&[
            "rules",
            "test",
            "--path",
            "src/app.ts",
            "--line",
            "console.log('hi');",
            "--strict",
            "--json",
        ]))
        .unwrap(),
        repo.path(),
    );
    assert_eq!(strict_code, 1, "{strict_out}");
    let strict_json: serde_json::Value = serde_json::from_str(&strict_out).unwrap();
    assert_eq!(strict_json["ok"], false);
    assert_eq!(strict_json["action"], "test");
    assert_eq!(strict_json["target_path"], "src/app.ts");
    assert_eq!(strict_json["strict"], true);
    assert!(strict_json["warnings"].as_array().unwrap().len() >= 1);

    // Block rule exits 1 (`ts-no-ts-ignore` in typescript preset).
    let (block_code, block_out) = execute_rules_cli(
        &parse_rules_args(argv(&[
            "rules",
            "test",
            "--path",
            "src/app.ts",
            "--line",
            "// @ts-ignore",
        ]))
        .unwrap(),
        repo.path(),
    );
    assert_eq!(block_code, 1, "{block_out}");
    assert!(block_out.contains("[BLOCK]"), "{block_out}");

    // Clean line exits 0.
    let (clean_code, clean_out) = execute_rules_cli(
        &parse_rules_args(argv(&[
            "rules",
            "test",
            "--path",
            "src/app.ts",
            "--line",
            "export const answer = 42;",
        ]))
        .unwrap(),
        repo.path(),
    );
    assert_eq!(clean_code, 0, "{clean_out}");
    assert!(clean_out.contains("clean"), "{clean_out}");

    // `--file` reads disk file cleanly and honors implicit repo-relative path.
    std::fs::create_dir_all(repo.path().join("src")).unwrap();
    let src_file = repo.path().join("src/bad.ts");
    std::fs::write(&src_file, "// @ts-ignore\nexport const x = 1;\n").unwrap();
    let (file_code, file_out) = execute_rules_cli(
        &parse_rules_args(argv(&[
            "rules",
            "test",
            "--file",
            src_file.to_str().unwrap(),
            "--json",
        ]))
        .unwrap(),
        repo.path(),
    );
    assert_eq!(file_code, 1, "{file_out}");
    let file_json: serde_json::Value = serde_json::from_str(&file_out).unwrap();
    assert_eq!(file_json["target_path"], "src/bad.ts");
    assert!(file_json["blocks"].as_array().unwrap().len() >= 1);

    // Binary (NUL), directory, oversized, and symlink files fail closed with exit 1.
    let bin_file = repo.path().join("src/bin.ts");
    std::fs::write(&bin_file, b"// @ts-ignore\0").unwrap();
    let (bin_code, bin_out) = execute_rules_cli(
        &parse_rules_args(argv(&["rules", "test", "--file", bin_file.to_str().unwrap()]))
            .unwrap(),
        repo.path(),
    );
    assert_eq!(bin_code, 1, "{bin_out}");
    assert!(bin_out.contains("NUL"), "{bin_out}");

    let (dir_code, dir_out) = execute_rules_cli(
        &parse_rules_args(argv(&[
            "rules",
            "test",
            "--file",
            repo.path().join("src").to_str().unwrap(),
        ]))
        .unwrap(),
        repo.path(),
    );
    assert_eq!(dir_code, 1, "{dir_out}");

    let big_file = repo.path().join("src/big.ts");
    let f = std::fs::File::create(&big_file).unwrap();
    f.set_len(hadron_gatekeeper::MAX_UNTRACKED_AUDIT_FILE_BYTES + 1)
        .unwrap();
    let (big_code, big_out) = execute_rules_cli(
        &parse_rules_args(argv(&["rules", "test", "--file", big_file.to_str().unwrap()]))
            .unwrap(),
        repo.path(),
    );
    assert_eq!(big_code, 1, "{big_out}");
    assert!(big_out.contains("limit"), "{big_out}");

    #[cfg(unix)]
    {
        let link_file = repo.path().join("src/link.ts");
        std::os::unix::fs::symlink(&src_file, &link_file).unwrap();
        let (link_code, link_out) = execute_rules_cli(
            &parse_rules_args(argv(&[
                "rules",
                "test",
                "--file",
                link_file.to_str().unwrap(),
            ]))
            .unwrap(),
            repo.path(),
        );
        assert_eq!(link_code, 1, "{link_out}");
        assert!(link_out.contains("symlink"), "{link_out}");
    }
}

#[test]
fn hadron_version_mismatch_warning_covers_match_mismatch_non_hadron_and_missing_cargo_toml() {
    let compiled = env!("CARGO_PKG_VERSION");

    // 1. Matching Hadron workspace -> None.
    let matching = tempdir().unwrap();
    std::fs::create_dir_all(matching.path().join("crates/hadron-gluon")).unwrap();
    std::fs::write(
        matching.path().join("crates/hadron-gluon/Cargo.toml"),
        "[package]\nname = \"hadron-gluon\"\n",
    )
    .unwrap();
    std::fs::write(
        matching.path().join("Cargo.toml"),
        format!("[workspace.package]\nversion = \"{compiled}\"\n"),
    )
    .unwrap();
    assert_eq!(hadron_version_mismatch_warning(matching.path()), None);

    // 2. Mismatched Hadron workspace -> warning naming both versions.
    let mismatched = tempdir().unwrap();
    std::fs::create_dir_all(mismatched.path().join("crates/hadron-gluon")).unwrap();
    std::fs::write(
        mismatched.path().join("crates/hadron-gluon/Cargo.toml"),
        "[package]\nname = \"hadron-gluon\"\n",
    )
    .unwrap();
    std::fs::write(
        mismatched.path().join("Cargo.toml"),
        "[workspace.package]\nversion = \"99.99.99\"\n",
    )
    .unwrap();
    let msg = hadron_version_mismatch_warning(mismatched.path())
        .expect("mismatched Hadron workspace should emit warning");
    assert!(msg.contains("[warning]"), "got: {msg}");
    assert!(msg.contains(&format!("v{compiled}")), "got: {msg}");
    assert!(msg.contains("v99.99.99"), "got: {msg}");

    // 3. Oversized Cargo.toml -> gracefully returns None.
    let oversized = tempdir().unwrap();
    std::fs::create_dir_all(oversized.path().join("crates/hadron-gluon")).unwrap();
    std::fs::write(
        oversized.path().join("crates/hadron-gluon/Cargo.toml"),
        "[package]\nname = \"hadron-gluon\"\n",
    )
    .unwrap();
    let padding = "#".repeat(MAX_WORKSPACE_CARGO_TOML_BYTES + 16);
    std::fs::write(
        oversized.path().join("Cargo.toml"),
        format!("[workspace.package]\nversion = \"99.99.99\"\n{padding}\n"),
    )
    .unwrap();
    assert_eq!(hadron_version_mismatch_warning(oversized.path()), None);

    // 4. Non-Hadron repo with mismatched version -> None.
    let non_hadron = tempdir().unwrap();
    std::fs::write(
        non_hadron.path().join("Cargo.toml"),
        "[workspace.package]\nversion = \"99.99.99\"\n",
    )
    .unwrap();
    assert_eq!(hadron_version_mismatch_warning(non_hadron.path()), None);

    // 5. Missing Cargo.toml (even with crates/hadron-gluon marker) -> None.
    let missing = tempdir().unwrap();
    std::fs::create_dir_all(missing.path().join("crates/hadron-gluon")).unwrap();
    std::fs::write(
        missing.path().join("crates/hadron-gluon/Cargo.toml"),
        "[package]\nname = \"hadron-gluon\"\n",
    )
    .unwrap();
    assert_eq!(hadron_version_mismatch_warning(missing.path()), None);
}
