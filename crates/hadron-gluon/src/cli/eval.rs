//! `hadron-gluon eval` CLI subcommand parsing and execution.

use std::path::PathBuf;

use hadron_lattice::term::{self, Source};

pub(crate) fn is_eval_invocation<I: IntoIterator<Item = String>>(args: I) -> bool {
    args.into_iter().next().as_deref() == Some("eval")
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct EvalArgs {
    pub(super) field_path: Option<PathBuf>,
    pub(super) recent: Option<usize>,
    pub(super) json: bool,
    pub(super) baseline: Option<PathBuf>,
    pub(super) team_path: Option<PathBuf>,
    pub(super) help: bool,
}

pub(super) const EVAL_USAGE: &str =
    "usage: hadron-gluon eval [<field.jsonl> | --field <field.jsonl>] [--recent <N>] [--json] [--baseline <report.json>] [--team <team.json>]";

pub(crate) fn parse_eval_args<I: IntoIterator<Item = String>>(args: I) -> Result<EvalArgs, String> {
    let mut it = args.into_iter();
    let _subcmd = it.next();
    let mut field_path: Option<PathBuf> = None;
    let mut recent: Option<usize> = None;
    let mut json = false;
    let mut baseline: Option<PathBuf> = None;
    let mut team_path: Option<PathBuf> = None;
    let mut help = false;

    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--json" => json = true,
            "--recent" => {
                let raw = it
                    .next()
                    .ok_or_else(|| "--recent requires a non-negative integer".to_string())?;
                let n = raw
                    .parse::<usize>()
                    .map_err(|_| format!("invalid --recent count `{raw}`"))?;
                recent = Some(n);
            }
            "--field" => {
                let path = it.next().ok_or_else(|| "--field requires a file path".to_string())?;
                if field_path.is_some() {
                    return Err("field path specified more than once".to_string());
                }
                field_path = Some(PathBuf::from(path));
            }
            "--baseline" => {
                let path = it.next().ok_or_else(|| "--baseline requires a file path".to_string())?;
                baseline = Some(PathBuf::from(path));
            }
            "--team" => {
                let path = it.next().ok_or_else(|| "--team requires a file path".to_string())?;
                team_path = Some(PathBuf::from(path));
            }
            "-h" | "--help" => {
                help = true;
            }
            other if other.starts_with("--recent=") => {
                let raw = &other["--recent=".len()..];
                if raw.is_empty() {
                    return Err("--recent requires a non-negative integer".to_string());
                }
                let n = raw
                    .parse::<usize>()
                    .map_err(|_| format!("invalid --recent count `{raw}`"))?;
                recent = Some(n);
            }
            other if other.starts_with("--field=") => {
                let path = &other["--field=".len()..];
                if path.is_empty() {
                    return Err("--field requires a file path".to_string());
                }
                if field_path.is_some() {
                    return Err("field path specified more than once".to_string());
                }
                field_path = Some(PathBuf::from(path));
            }
            other if !other.starts_with('-') => {
                if field_path.is_some() {
                    return Err(format!("unexpected extra argument: {other}"));
                }
                field_path = Some(PathBuf::from(other));
            }
            other => return Err(format!("unknown flag for eval: {other}")),
        }
    }

    Ok(EvalArgs {
        field_path,
        recent,
        json,
        baseline,
        team_path,
        help,
    })
}

pub(crate) fn resolve_default_eval_field_path(cwd: &std::path::Path) -> PathBuf {
    let local = cwd.join(".hadron").join("field.jsonl");
    if local.is_file() {
        return local;
    }
    if let Ok(root) = crate::snapshot::main_repo_root(cwd) {
        let shared = root.join(".hadron").join("field.jsonl");
        if shared.is_file() {
            return shared;
        }
    }
    PathBuf::from(".hadron/field.jsonl")
}

/// Evaluates trajectory metrics for `field.jsonl` (`eval` subcommand).
///
/// Expects `args` to start with the subcommand name (e.g. `["eval", "--recent", "5"]`,
/// matching `std::env::args().skip(1)`). Shared as SSOT by `hadron` and `hadron-gluon`.
pub fn run_eval_cli<I: IntoIterator<Item = String>>(args: I) -> anyhow::Result<i32> {
    let parsed = match parse_eval_args(args) {
        Ok(p) => p,
        Err(err) => {
            term::error(Source::Gluon, &format!("eval: {err}"));
            term::error(Source::Gluon, EVAL_USAGE);
            return Ok(2);
        }
    };
    if parsed.help {
        println!("{EVAL_USAGE}");
        return Ok(0);
    }

    let field_path = parsed.field_path.unwrap_or_else(|| {
        let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        resolve_default_eval_field_path(&cwd)
    });
    let report = match parsed.recent {
        Some(n) => {
            crate::eval::evaluate_field_with_recent(&field_path, parsed.team_path.as_deref(), n)?
        }
        None => crate::eval::evaluate_field_file(&field_path, parsed.team_path.as_deref())?,
    };
    let delta = if let Some(baseline_path) = &parsed.baseline {
        let baseline_text = std::fs::read_to_string(baseline_path).map_err(|e| {
            anyhow::anyhow!("reading baseline report {}: {e}", baseline_path.display())
        })?;
        let baseline_report: crate::eval::TrajectoryEvalReport =
            serde_json::from_str(&baseline_text).map_err(|e| {
                anyhow::anyhow!("parsing baseline JSON {}: {e}", baseline_path.display())
            })?;
        if baseline_report.schema_version > crate::eval::EVAL_SCHEMA_VERSION {
            anyhow::bail!(
                "{} has schema_version {}; this build supports up to {}",
                baseline_path.display(),
                baseline_report.schema_version,
                crate::eval::EVAL_SCHEMA_VERSION
            );
        }
        Some(crate::eval::EvalDelta::diff(&baseline_report, &report))
    } else {
        None
    };

    if parsed.json {
        if let Some(delta) = delta {
            let combined = crate::eval::EvalComparisonOutput { report, delta };
            println!("{}", serde_json::to_string_pretty(&combined)?);
        } else {
            println!("{}", report.to_json_pretty()?);
        }
    } else {
        let mut md = report.to_markdown();
        if let Some(delta) = delta {
            md.push_str(&delta.to_markdown());
        }
        print!("{md}");
    }
    Ok(0)
}
