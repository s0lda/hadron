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
    pub(super) trend: Option<usize>,
    pub(super) json: bool,
    pub(super) baseline: Option<PathBuf>,
    pub(super) team_path: Option<PathBuf>,
    pub(super) help: bool,
}

pub(super) const EVAL_USAGE: &str =
    "usage: hadron-gluon eval [<field.jsonl> | --field <field.jsonl>] [--recent <N>] [--trend [N]] [--json] [--baseline <report.json>] [--team <team.json>]";

fn parse_positive_trend_count(raw: &str) -> Result<usize, String> {
    if raw.is_empty() {
        return Err("--trend requires a positive integer".to_string());
    }
    let n = raw
        .parse::<usize>()
        .map_err(|_| format!("invalid --trend count `{raw}`"))?;
    if n == 0 {
        return Err("--trend requires a positive integer".to_string());
    }
    Ok(n)
}

pub(crate) fn parse_eval_args<I: IntoIterator<Item = String>>(args: I) -> Result<EvalArgs, String> {
    let mut it = args.into_iter().peekable();
    let _subcmd = it.next();
    let mut field_path: Option<PathBuf> = None;
    let mut recent: Option<usize> = None;
    let mut trend: Option<usize> = None;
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
            "--trend" => {
                let count = match it.peek() {
                    Some(next) if !next.is_empty() && next.bytes().all(|b| b.is_ascii_digit()) => {
                        let raw = it.next().expect("peeked item");
                        parse_positive_trend_count(&raw)?
                    }
                    Some(next)
                        if !next.starts_with('-')
                            && !next.ends_with(".jsonl")
                            && !next.contains('/')
                            && !next.contains('\\') =>
                    {
                        return Err(format!("invalid --trend count `{next}`"));
                    }
                    _ => crate::eval::DEFAULT_TREND_SESSIONS,
                };
                trend = Some(count);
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
            other if other.starts_with("--trend=") => {
                let raw = &other["--trend=".len()..];
                trend = Some(parse_positive_trend_count(raw)?);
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

    if trend.is_some() && (recent.is_some() || baseline.is_some()) {
        return Err("--trend cannot be combined with --recent or --baseline".to_string());
    }

    Ok(EvalArgs {
        field_path,
        recent,
        trend,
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
    if let Some(n) = parsed.trend {
        let trend =
            crate::eval::evaluate_field_trend(&field_path, parsed.team_path.as_deref(), n)?;
        if parsed.json {
            println!("{}", trend.to_json_pretty()?);
        } else {
            print!("{}", trend.to_markdown());
        }
        return Ok(0);
    }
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

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    fn argv(parts: &[&str]) -> Vec<String> {
        parts.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn eval_trend_args_parse_defaults_counts_and_conflicts() {
        let default_trend = parse_eval_args(argv(&["eval", "--trend"])).unwrap();
        assert_eq!(default_trend.trend, Some(crate::eval::DEFAULT_TREND_SESSIONS));
        assert!(!default_trend.json);

        let flag_after = parse_eval_args(argv(&["eval", "--trend", "--json"])).unwrap();
        assert_eq!(flag_after.trend, Some(crate::eval::DEFAULT_TREND_SESSIONS));
        assert!(flag_after.json);

        let path_after = parse_eval_args(argv(&["eval", "--trend", ".hadron/field.jsonl"])).unwrap();
        assert_eq!(path_after.trend, Some(crate::eval::DEFAULT_TREND_SESSIONS));
        assert_eq!(path_after.field_path, Some(PathBuf::from(".hadron/field.jsonl")));

        let spaced_n = parse_eval_args(argv(&["eval", "--trend", "8", "--json"])).unwrap();
        assert_eq!(spaced_n.trend, Some(8));
        assert!(spaced_n.json);

        let eq_n = parse_eval_args(argv(&["eval", "--trend=3"])).unwrap();
        assert_eq!(eq_n.trend, Some(3));

        assert!(parse_eval_args(argv(&["eval", "--trend", "0"])).is_err());
        assert!(parse_eval_args(argv(&["eval", "--trend=0"])).is_err());
        assert!(parse_eval_args(argv(&["eval", "--trend="])).is_err());
        assert!(parse_eval_args(argv(&["eval", "--trend", "abc"])).is_err());
        assert!(parse_eval_args(argv(&["eval", "--trend=abc"])).is_err());
        assert!(parse_eval_args(argv(&["eval", "--trend", "--recent", "2"])).is_err());
        assert!(parse_eval_args(argv(&["eval", "--trend", "--baseline", "b.json"])).is_err());
    }

    #[test]
    fn run_eval_cli_executes_trend_in_markdown_and_json() {
        let dir = tempdir().unwrap();
        let hadron_dir = dir.path().join(".hadron");
        let s1 = hadron_dir.join("sessions").join("20261218_090000");
        std::fs::create_dir_all(&s1).unwrap();
        let s1_field = s1.join("field.jsonl");
        let active_field = hadron_dir.join("field.jsonl");

        let ev = hadron_lattice::Event::new(
            hadron_lattice::Actor::Human,
            None,
            hadron_lattice::Kind::Message {
                body: "@opus run".to_string(),
            },
        );
        hadron_lattice::io::append_event(&s1_field, &ev).unwrap();
        hadron_lattice::io::append_event(&active_field, &ev).unwrap();

        assert_eq!(
            run_eval_cli(argv(&[
                "eval",
                active_field.to_str().unwrap(),
                "--trend=2",
            ]))
            .unwrap(),
            0
        );
        assert_eq!(
            run_eval_cli(argv(&[
                "eval",
                "--field",
                active_field.to_str().unwrap(),
                "--trend",
                "--json",
            ]))
            .unwrap(),
            0
        );
    }
}
