//! `hadron-gluon rules` CLI subcommand parsing and execution.

use std::path::{Path, PathBuf};

use hadron_lattice::term::{self, Source};

pub(crate) fn is_rules_invocation<I: IntoIterator<Item = String>>(args: I) -> bool {
    args.into_iter().next().as_deref() == Some("rules")
}

pub(super) const RULES_USAGE: &str = "usage: hadron-gluon rules [list | init <rust|typescript|python|general> [--force] | validate | test (--path <rel> --line <text> | --file <path> [--path <rel>])] [--repo <path>] [--json] [--strict]";

pub(super) const RULES_HELP: &str = "Inspect, initialize, validate, or test declarative .hadron/rules.json project gate rules.\n\
  list                 list configured rules (default action)\n\
  init <preset>        seed starter rules (rust, typescript, python, general)\n\
    --force            overwrite an existing .hadron/rules.json\n\
  validate             fail-closed validation of schema, rule IDs, and regexes\n\
  test                 dry-run rules against a sample line or file without git\n\
    --path <rel>       repository-relative path used for path_globs / exclude_globs\n\
    --line <text>      sample added line to evaluate (requires --path)\n\
    --file <path>      file on disk to evaluate (optional --path override)\n\
    --strict           treat matched warn-severity rules as exit status 1\n\
  --repo <path>        repository or worktree path (default: current directory)\n\
  --json               emit machine-readable JSON output\n\
Exit status: 0 success, 1 invalid rules/file, existing rules without --force, or matched violation, 2 usage error.";

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum RulesTestInput {
    Line { path: String, line: String },
    File { file: PathBuf, path: Option<String> },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum RulesAction {
    List,
    Init { preset: String, force: bool },
    Validate,
    Test { input: RulesTestInput, strict: bool },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RulesArgs {
    pub(super) action: RulesAction,
    pub(super) repo: Option<PathBuf>,
    pub(super) json: bool,
    pub(super) help: bool,
}

fn normalize_and_validate_repo_rel_path(raw: &str) -> Result<String, String> {
    let normalized = raw.trim().replace('\\', "/");
    let trimmed = normalized.strip_prefix("./").unwrap_or(&normalized);
    if trimmed.is_empty()
        || trimmed == "."
        || !hadron_gatekeeper::is_safe_relative_untracked_path(trimmed)
    {
        return Err(format!(
            "--path {raw:?} must be a safe repository-relative file path"
        ));
    }
    Ok(trimmed.to_string())
}

pub(crate) fn parse_rules_args<I: IntoIterator<Item = String>>(args: I) -> Result<RulesArgs, String> {
    let mut it = args.into_iter();
    let _subcmd = it.next();
    let mut repo: Option<PathBuf> = None;
    let mut json = false;
    let mut force = false;
    let mut strict = false;
    let mut test_path: Option<String> = None;
    let mut test_line: Option<String> = None;
    let mut test_file: Option<PathBuf> = None;
    let mut help = false;
    let mut positionals: Vec<String> = Vec::new();

    while let Some(arg) = it.next() {
        let (flag, inline) = match arg.split_once('=') {
            Some((f, v)) if f.starts_with("--") => (f.to_string(), Some(v.to_string())),
            _ => (arg.clone(), None),
        };
        match flag.as_str() {
            "-h" | "--help" => help = true,
            "--json" => {
                if inline.is_some() {
                    return Err("--json does not take a value".to_string());
                }
                json = true;
            }
            "--force" => {
                if inline.is_some() {
                    return Err("--force does not take a value".to_string());
                }
                force = true;
            }
            "--strict" => {
                if inline.is_some() {
                    return Err("--strict does not take a value".to_string());
                }
                strict = true;
            }
            "--repo" => {
                let value = inline
                    .or_else(|| it.next())
                    .filter(|v| !v.is_empty())
                    .ok_or_else(|| "--repo requires a path".to_string())?;
                repo = Some(PathBuf::from(value));
            }
            "--path" => {
                let value = inline
                    .or_else(|| it.next())
                    .filter(|v| !v.is_empty())
                    .ok_or_else(|| "--path requires a repository-relative file path".to_string())?;
                test_path = Some(normalize_and_validate_repo_rel_path(&value)?);
            }
            "--line" => {
                let value = match inline {
                    Some(v) => v,
                    None => it
                        .next()
                        .ok_or_else(|| "--line requires sample text".to_string())?,
                };
                test_line = Some(value);
            }
            "--file" => {
                let value = inline
                    .or_else(|| it.next())
                    .filter(|v| !v.is_empty())
                    .ok_or_else(|| "--file requires a file path".to_string())?;
                test_file = Some(PathBuf::from(value));
            }
            other if other.starts_with('-') => {
                return Err(format!("unexpected flag for rules: {other}"));
            }
            positional => positionals.push(positional.to_string()),
        }
    }

    if help {
        return Ok(RulesArgs {
            action: RulesAction::List,
            repo,
            json,
            help: true,
        });
    }

    let reject_test_only_flags = || -> Result<(), String> {
        if strict {
            return Err("--strict is only valid with `rules test`".to_string());
        }
        if test_path.is_some() {
            return Err("--path is only valid with `rules test`".to_string());
        }
        if test_line.is_some() {
            return Err("--line is only valid with `rules test`".to_string());
        }
        if test_file.is_some() {
            return Err("--file is only valid with `rules test`".to_string());
        }
        Ok(())
    };

    let action = match positionals.first().map(String::as_str) {
        None | Some("list") => {
            if positionals.len() > 1 {
                return Err(format!("unexpected extra argument for rules list: {}", positionals[1]));
            }
            if force {
                return Err("--force is only valid with `rules init`".to_string());
            }
            reject_test_only_flags()?;
            RulesAction::List
        }
        Some("validate") => {
            if positionals.len() > 1 {
                return Err(format!(
                    "unexpected extra argument for rules validate: {}",
                    positionals[1]
                ));
            }
            if force {
                return Err("--force is only valid with `rules init`".to_string());
            }
            reject_test_only_flags()?;
            RulesAction::Validate
        }
        Some("init") => {
            let Some(preset) = positionals.get(1) else {
                return Err(
                    "rules init requires a preset: rust, typescript, python, or general".to_string(),
                );
            };
            if positionals.len() > 2 {
                return Err(format!("unexpected extra argument for rules init: {}", positionals[2]));
            }
            reject_test_only_flags()?;
            let normalized = preset.trim().to_ascii_lowercase();
            hadron_lattice::gate_rules::starter_preset_rules(&normalized)?;
            RulesAction::Init {
                preset: normalized,
                force,
            }
        }
        Some("test") => {
            if positionals.len() > 1 {
                return Err(format!(
                    "unexpected extra argument for rules test: {}",
                    positionals[1]
                ));
            }
            if force {
                return Err("--force is only valid with `rules init`".to_string());
            }
            if test_file.is_some() && test_line.is_some() {
                return Err("--file cannot be combined with --line".to_string());
            }
            let input = match (test_file, test_line, test_path) {
                (Some(file), None, path) => RulesTestInput::File { file, path },
                (None, Some(line), Some(path)) => RulesTestInput::Line { path, line },
                (None, Some(_), None) => {
                    return Err("rules test --line requires --path <repo-rel-path>".to_string());
                }
                (None, None, _) => {
                    return Err(
                        "rules test requires either --path <rel> --line <text> or --file <path>"
                            .to_string(),
                    );
                }
                (Some(_), Some(_), _) => unreachable!(),
            };
            RulesAction::Test { input, strict }
        }
        Some(other) => {
            return Err(format!(
                "unknown rules subcommand {other:?} (expected list, init, validate, or test)"
            ));
        }
    };

    Ok(RulesArgs {
        action,
        repo,
        json,
        help: false,
    })
}

#[derive(serde::Serialize)]
struct RulesCliJsonOutput {
    ok: bool,
    action: &'static str,
    path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    schema_version: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    preset: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    rule_count: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    enabled_count: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    rules: Option<Vec<hadron_lattice::gate_rules::ProjectGateRule>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    target_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    strict: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    blocks: Option<Vec<hadron_gatekeeper::InvariantViolation>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    warnings: Option<Vec<hadron_gatekeeper::InvariantViolation>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

fn render_rules_json(payload: &RulesCliJsonOutput) -> String {
    serde_json::to_string_pretty(payload)
        .unwrap_or_else(|e| format!("{{\"ok\":false,\"error\":\"json serialization failed: {e}\"}}"))
}

fn resolve_rules_test_target(
    input: &RulesTestInput,
    repo: &Path,
    cwd: &Path,
) -> Result<(String, Vec<u8>), String> {
    use std::io::Read;
    match input {
        RulesTestInput::Line { path, line } => Ok((path.clone(), line.as_bytes().to_vec())),
        RulesTestInput::File { file, path } => {
            let disk_path = if file.is_absolute() {
                file.clone()
            } else {
                let in_repo = repo.join(file);
                if std::fs::symlink_metadata(&in_repo).is_ok() {
                    in_repo
                } else {
                    cwd.join(file)
                }
            };
            let meta = std::fs::symlink_metadata(&disk_path)
                .map_err(|e| format!("cannot stat {}: {e}", disk_path.display()))?;
            if meta.file_type().is_symlink() {
                return Err(format!("refusing symlink file {}", disk_path.display()));
            }
            if !meta.file_type().is_file() {
                return Err(format!("{} is not a regular file", disk_path.display()));
            }
            if meta.len() > hadron_gatekeeper::MAX_UNTRACKED_AUDIT_FILE_BYTES {
                return Err(format!(
                    "{} exceeds {} byte limit ({} bytes)",
                    disk_path.display(),
                    hadron_gatekeeper::MAX_UNTRACKED_AUDIT_FILE_BYTES,
                    meta.len()
                ));
            }
            let handle = std::fs::File::open(&disk_path)
                .map_err(|e| format!("cannot open {}: {e}", disk_path.display()))?;
            let mut bytes = Vec::new();
            handle
                .take(hadron_gatekeeper::MAX_UNTRACKED_AUDIT_FILE_BYTES + 1)
                .read_to_end(&mut bytes)
                .map_err(|e| format!("cannot read {}: {e}", disk_path.display()))?;
            if bytes.len() as u64 > hadron_gatekeeper::MAX_UNTRACKED_AUDIT_FILE_BYTES {
                return Err(format!(
                    "{} exceeds {} byte limit",
                    disk_path.display(),
                    hadron_gatekeeper::MAX_UNTRACKED_AUDIT_FILE_BYTES
                ));
            }
            if bytes.contains(&0) {
                return Err(format!(
                    "{} appears to be binary (contains NUL byte)",
                    disk_path.display()
                ));
            }
            let rel_path = match path {
                Some(explicit) => explicit.clone(),
                None => {
                    let from_repo = disk_path
                        .strip_prefix(repo)
                        .ok()
                        .and_then(|p| p.to_str().map(str::to_string))
                        .or_else(|| {
                            let canon_repo = hadron_lattice::sys::paths::canonicalize(repo).ok()?;
                            let canon_file =
                                hadron_lattice::sys::paths::canonicalize(&disk_path).ok()?;
                            canon_file
                                .strip_prefix(&canon_repo)
                                .ok()?
                                .to_str()
                                .map(str::to_string)
                        })
                        .or_else(|| {
                            disk_path
                                .file_name()
                                .and_then(|n| n.to_str())
                                .map(str::to_string)
                        })
                        .ok_or_else(|| {
                            format!(
                                "could not derive repo-relative path for {}; pass --path <rel>",
                                disk_path.display()
                            )
                        })?;
                    normalize_and_validate_repo_rel_path(&from_repo)?
                }
            };
            Ok((rel_path, bytes))
        }
    }
}

fn rules_test_error_output(
    json: bool,
    rules_path_str: String,
    strict: bool,
    err: String,
) -> (i32, String) {
    if json {
        (
            1,
            render_rules_json(&RulesCliJsonOutput {
                ok: false,
                action: "test",
                path: rules_path_str,
                schema_version: None,
                preset: None,
                rule_count: None,
                enabled_count: None,
                rules: None,
                target_path: None,
                strict: Some(strict),
                blocks: None,
                warnings: None,
                error: Some(err),
            }),
        )
    } else {
        (1, format!("rules test: {err}"))
    }
}

pub(crate) fn execute_rules_cli(parsed: &RulesArgs, cwd: &Path) -> (i32, String) {
    use hadron_lattice::gate_rules::{
        load_project_rules, rules_file_path, save_project_rules, starter_preset_rules,
        ProjectRulesFile, RULES_SCHEMA_VERSION,
    };

    let repo = parsed.repo.as_deref().unwrap_or(cwd);
    let path = rules_file_path(repo);
    let path_str = path.display().to_string();

    match &parsed.action {
        RulesAction::List => match load_project_rules(repo) {
            Ok(file) => {
                let enabled_count = file.rules.iter().filter(|r| r.enabled).count();
                if parsed.json {
                    let out = render_rules_json(&RulesCliJsonOutput {
                        ok: true,
                        action: "list",
                        path: path_str,
                        schema_version: Some(file.schema_version),
                        preset: None,
                        rule_count: Some(file.rules.len()),
                        enabled_count: Some(enabled_count),
                        rules: Some(file.rules),
                        target_path: None,
                        strict: None,
                        blocks: None,
                        warnings: None,
                        error: None,
                    });
                    (0, out)
                } else if file.rules.is_empty() {
                    (0, format!("rules: 0 rules configured at {path_str}."))
                } else {
                    let lines: Vec<String> = file
                        .rules
                        .iter()
                        .map(|r| {
                            let state = if r.enabled { "enabled" } else { "disabled" };
                            format!(
                                "- [{}] ({:?}, {}) {} — `{}`",
                                r.id, r.severity, state, r.name, r.pattern
                            )
                        })
                        .collect();
                    (
                        0,
                        format!(
                            "rules: {} rule(s) ({enabled_count} enabled) in {path_str}:\n{}",
                            file.rules.len(),
                            lines.join("\n")
                        ),
                    )
                }
            }
            Err(err) => {
                if parsed.json {
                    (
                        1,
                        render_rules_json(&RulesCliJsonOutput {
                            ok: false,
                            action: "list",
                            path: path_str,
                            schema_version: None,
                            preset: None,
                            rule_count: None,
                            enabled_count: None,
                            rules: None,
                            target_path: None,
                            strict: None,
                            blocks: None,
                            warnings: None,
                            error: Some(err),
                        }),
                    )
                } else {
                    (1, format!("rules: failed to load {path_str}: {err}"))
                }
            }
        },
        RulesAction::Init { preset, force } => {
            if path.exists() && !force {
                let err = format!("{path_str} already exists; pass --force to overwrite");
                if parsed.json {
                    return (
                        1,
                        render_rules_json(&RulesCliJsonOutput {
                            ok: false,
                            action: "init",
                            path: path_str,
                            schema_version: None,
                            preset: Some(preset.clone()),
                            rule_count: None,
                            enabled_count: None,
                            rules: None,
                            target_path: None,
                            strict: None,
                            blocks: None,
                            warnings: None,
                            error: Some(err),
                        }),
                    );
                }
                return (1, format!("rules: {err}"));
            }
            let rules = match starter_preset_rules(preset) {
                Ok(r) => r,
                Err(err) => return (2, format!("rules: {err}")),
            };
            let file = ProjectRulesFile {
                schema_version: RULES_SCHEMA_VERSION,
                rules,
            };
            let mut linter = hadron_gatekeeper::InvariantLinter::new();
            if let Err(err) = linter
                .add_project_rules(&file.rules)
                .and_then(|()| save_project_rules(repo, &file))
            {
                if parsed.json {
                    return (
                        1,
                        render_rules_json(&RulesCliJsonOutput {
                            ok: false,
                            action: "init",
                            path: path_str,
                            schema_version: None,
                            preset: Some(preset.clone()),
                            rule_count: None,
                            enabled_count: None,
                            rules: None,
                            target_path: None,
                            strict: None,
                            blocks: None,
                            warnings: None,
                            error: Some(err),
                        }),
                    );
                }
                return (1, format!("rules: failed to initialize {path_str}: {err}"));
            }
            let enabled_count = file.rules.iter().filter(|r| r.enabled).count();
            if parsed.json {
                (
                    0,
                    render_rules_json(&RulesCliJsonOutput {
                        ok: true,
                        action: "init",
                        path: path_str,
                        schema_version: Some(file.schema_version),
                        preset: Some(preset.clone()),
                        rule_count: Some(file.rules.len()),
                        enabled_count: Some(enabled_count),
                        rules: Some(file.rules),
                        target_path: None,
                        strict: None,
                        blocks: None,
                        warnings: None,
                        error: None,
                    }),
                )
            } else {
                (
                    0,
                    format!(
                        "rules: initialized {} `{preset}` starter rule(s) at {path_str}.",
                        file.rules.len()
                    ),
                )
            }
        }
        RulesAction::Validate => {
            let res = load_project_rules(repo).and_then(|file| {
                let mut linter = hadron_gatekeeper::InvariantLinter::new();
                linter.add_project_rules(&file.rules)?;
                Ok(file)
            });
            match res {
                Ok(file) => {
                    let enabled_count = file.rules.iter().filter(|r| r.enabled).count();
                    if parsed.json {
                        (
                            0,
                            render_rules_json(&RulesCliJsonOutput {
                                ok: true,
                                action: "validate",
                                path: path_str,
                                schema_version: Some(file.schema_version),
                                preset: None,
                                rule_count: Some(file.rules.len()),
                                enabled_count: Some(enabled_count),
                                rules: None,
                                target_path: None,
                                strict: None,
                                blocks: None,
                                warnings: None,
                                error: None,
                            }),
                        )
                    } else {
                        (
                            0,
                            format!(
                                "rules: valid ({} rule(s), {enabled_count} enabled) at {path_str}.",
                                file.rules.len()
                            ),
                        )
                    }
                }
                Err(err) => {
                    if parsed.json {
                        (
                            1,
                            render_rules_json(&RulesCliJsonOutput {
                                ok: false,
                                action: "validate",
                                path: path_str,
                                schema_version: None,
                                preset: None,
                                rule_count: None,
                                enabled_count: None,
                                rules: None,
                                target_path: None,
                                strict: None,
                                blocks: None,
                                warnings: None,
                                error: Some(err),
                            }),
                        )
                    } else {
                        (1, format!("rules: invalid {path_str}: {err}"))
                    }
                }
            }
        }
        RulesAction::Test { input, strict } => {
            let file = match load_project_rules(repo) {
                Ok(f) => f,
                Err(err) => {
                    return rules_test_error_output(
                        parsed.json,
                        path_str,
                        *strict,
                        format!("invalid {path}: {err}", path = path.display()),
                    );
                }
            };
            let (rel_path, bytes) = match resolve_rules_test_target(input, repo, cwd) {
                Ok(pair) => pair,
                Err(err) => return rules_test_error_output(parsed.json, path_str, *strict, err),
            };
            let mut diff = String::new();
            hadron_gatekeeper::append_synthetic_new_file_diff(&mut diff, &rel_path, &bytes);
            let eval = match hadron_gatekeeper::lint_candidate_diff_with_rules(&diff, &file.rules) {
                Ok(e) => e,
                Err(err) => {
                    return rules_test_error_output(parsed.json, path_str, *strict, err);
                }
            };
            let has_block = !eval.blocks.is_empty();
            let has_warn = !eval.warnings.is_empty();
            let code = if has_block || (*strict && has_warn) { 1 } else { 0 };
            let enabled_count = file.rules.iter().filter(|r| r.enabled).count();
            if parsed.json {
                let out = render_rules_json(&RulesCliJsonOutput {
                    ok: code == 0,
                    action: "test",
                    path: path_str,
                    schema_version: Some(file.schema_version),
                    preset: None,
                    rule_count: Some(file.rules.len()),
                    enabled_count: Some(enabled_count),
                    rules: None,
                    target_path: Some(rel_path),
                    strict: Some(*strict),
                    blocks: Some(eval.blocks),
                    warnings: Some(eval.warnings),
                    error: None,
                });
                return (code, out);
            }
            if !has_block && !has_warn {
                return (
                    0,
                    format!("rules test ({rel_path}): clean — 0 blocking violation(s), 0 warning(s)."),
                );
            }
            let header = if has_block {
                format!(
                    "rules test ({rel_path}): {} blocking violation(s), {} warning(s):",
                    eval.blocks.len(),
                    eval.warnings.len()
                )
            } else if *strict {
                format!(
                    "rules test ({rel_path}): rejected under --strict ({} warning(s)):",
                    eval.warnings.len()
                )
            } else {
                format!(
                    "rules test ({rel_path}): clean with {} non-blocking warning(s):",
                    eval.warnings.len()
                )
            };
            let mut lines = vec![header];
            for v in &eval.blocks {
                lines.push(format!(
                    "- [BLOCK] `{}` (line {}): {}",
                    v.rule_name, v.line_number, v.snippet
                ));
            }
            for v in &eval.warnings {
                lines.push(format!(
                    "- [WARN] `{}` (line {}): {}",
                    v.rule_name, v.line_number, v.snippet
                ));
            }
            (code, lines.join("\n"))
        }
    }
}

/// Inspects, initializes, or validates `.hadron/rules.json` (`rules` subcommand), returning exit code `0`/`1`/`2`.
///
/// Expects `args` to start with the subcommand name (e.g. `["rules", "list"]`,
/// matching `std::env::args().skip(1)`). Shared as SSOT by `hadron` and `hadron-gluon`.
pub fn run_rules_cli<I: IntoIterator<Item = String>>(args: I) -> i32 {
    let parsed = match parse_rules_args(args) {
        Ok(p) => p,
        Err(err) => {
            term::error(Source::Gluon, &format!("rules: {err}"));
            term::error(Source::Gluon, RULES_USAGE);
            return 2;
        }
    };
    if parsed.help {
        println!("{RULES_USAGE}\n{RULES_HELP}");
        return 0;
    }
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let (code, output) = execute_rules_cli(&parsed, &cwd);
    if !output.is_empty() {
        println!("{output}");
    }
    code
}
