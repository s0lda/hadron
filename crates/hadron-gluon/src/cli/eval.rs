//! `hadron-gluon eval` CLI subcommand parsing and execution.

use std::path::{Path, PathBuf};

use hadron_lattice::term::{self, Source};

pub(crate) fn is_eval_invocation<I: IntoIterator<Item = String>>(args: I) -> bool {
    args.into_iter().next().as_deref() == Some("eval")
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct EvalArgs {
    pub(super) field_path: Option<PathBuf>,
    pub(super) recent: Option<usize>,
    pub(super) trend: Option<usize>,
    pub(super) json: bool,
    pub(super) baseline: Option<PathBuf>,
    pub(super) team_path: Option<PathBuf>,
    pub(super) check: bool,
    pub(super) max_double_wakes: Option<usize>,
    pub(super) max_skill_misfires: Option<usize>,
    pub(super) min_gate_pass_pct: Option<f64>,
    pub(super) help: bool,
}

pub(super) const EVAL_USAGE: &str =
    "usage: hadron-gluon eval [<field.jsonl> | --field <field.jsonl>] [--recent <N>] [--trend [N]] [--json] [--baseline <report.json>] [--team <team.json>] [--check] [--max-double-wakes <N>] [--max-skill-misfires <N>] [--min-gate-pass-pct <PCT>]";

fn parse_non_negative_usize(flag: &str, raw: &str) -> Result<usize, String> {
    if raw.is_empty() {
        return Err(format!("{flag} requires a non-negative integer"));
    }
    raw.parse::<usize>()
        .map_err(|_| format!("invalid {flag} value `{raw}`"))
}

fn parse_pct(raw: &str) -> Result<f64, String> {
    if raw.is_empty() {
        return Err("--min-gate-pass-pct requires a number in 0..=100".to_string());
    }
    let val = raw
        .parse::<f64>()
        .map_err(|_| format!("invalid --min-gate-pass-pct value `{raw}`"))?;
    if !val.is_finite() || !(0.0..=100.0).contains(&val) {
        return Err(format!(
            "--min-gate-pass-pct must be between 0 and 100 (got {raw})"
        ));
    }
    Ok(val)
}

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
    let mut check = false;
    let mut max_double_wakes: Option<usize> = None;
    let mut max_skill_misfires: Option<usize> = None;
    let mut min_gate_pass_pct: Option<f64> = None;
    let mut help = false;

    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--json" => json = true,
            "--check" => check = true,
            "--max-double-wakes" => {
                let raw = it
                    .next()
                    .ok_or_else(|| "--max-double-wakes requires a non-negative integer".to_string())?;
                max_double_wakes = Some(parse_non_negative_usize("--max-double-wakes", &raw)?);
                check = true;
            }
            "--max-skill-misfires" => {
                let raw = it
                    .next()
                    .ok_or_else(|| "--max-skill-misfires requires a non-negative integer".to_string())?;
                max_skill_misfires = Some(parse_non_negative_usize("--max-skill-misfires", &raw)?);
                check = true;
            }
            "--min-gate-pass-pct" => {
                let raw = it
                    .next()
                    .ok_or_else(|| "--min-gate-pass-pct requires a number in 0..=100".to_string())?;
                min_gate_pass_pct = Some(parse_pct(&raw)?);
                check = true;
            }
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
            other if other.starts_with("--max-double-wakes=") => {
                let raw = &other["--max-double-wakes=".len()..];
                max_double_wakes = Some(parse_non_negative_usize("--max-double-wakes", raw)?);
                check = true;
            }
            other if other.starts_with("--max-skill-misfires=") => {
                let raw = &other["--max-skill-misfires=".len()..];
                max_skill_misfires = Some(parse_non_negative_usize("--max-skill-misfires", raw)?);
                check = true;
            }
            other if other.starts_with("--min-gate-pass-pct=") => {
                let raw = &other["--min-gate-pass-pct=".len()..];
                min_gate_pass_pct = Some(parse_pct(raw)?);
                check = true;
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
        check,
        max_double_wakes,
        max_skill_misfires,
        min_gate_pass_pct,
        help,
    })
}

fn build_thresholds(parsed: &EvalArgs) -> Option<crate::eval::EvalThresholds> {
    if !parsed.check {
        return None;
    }
    Some(crate::eval::EvalThresholds {
        max_double_wakes: Some(parsed.max_double_wakes.unwrap_or(0)),
        max_skill_misfires: Some(parsed.max_skill_misfires.unwrap_or(0)),
        min_gate_pass_pct: parsed.min_gate_pass_pct,
    })
}

fn report_threshold_breaches(
    thresholds: &crate::eval::EvalThresholds,
    report: &crate::eval::TrajectoryEvalReport,
    label: &str,
) -> i32 {
    let breaches = thresholds.check(report);
    if breaches.is_empty() {
        0
    } else {
        for breach in &breaches {
            term::error(Source::Gluon, &format!("eval --check [{label}]: {breach}"));
        }
        1
    }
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

fn repo_dir_for_field_path(field_path: &Path) -> &Path {
    field_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
}

fn workspace_root_for_version_check(repo_dir: &Path) -> &Path {
    for ancestor in repo_dir.ancestors() {
        if ancestor.file_name().is_some_and(|n| n == ".hadron") {
            if let Some(parent) = ancestor.parent() {
                return if parent.as_os_str().is_empty() {
                    Path::new(".")
                } else {
                    parent
                };
            }
        }
    }
    repo_dir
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

    let thresholds = build_thresholds(&parsed);
    let field_path = parsed.field_path.unwrap_or_else(|| {
        let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        resolve_default_eval_field_path(&cwd)
    });
    let eval_repo_dir = repo_dir_for_field_path(&field_path);
    super::warn_if_hadron_binary_stale(workspace_root_for_version_check(eval_repo_dir));
    let binary_drift = crate::eval::detect_binary_drift(eval_repo_dir);
    if let Some(n) = parsed.trend {
        let mut trend =
            crate::eval::evaluate_field_trend(&field_path, parsed.team_path.as_deref(), n)?;
        trend.binary_drift = binary_drift;
        if parsed.json {
            println!("{}", trend.to_json_pretty()?);
        } else {
            print!("{}", trend.to_markdown());
        }
        if let Some(thresholds) = thresholds {
            let target = trend
                .sessions
                .iter()
                .rev()
                .find(|s| crate::eval::is_substantive_trend_session(s))
                .or_else(|| trend.sessions.last());
            if let Some(entry) = target {
                return Ok(report_threshold_breaches(
                    &thresholds,
                    &entry.report,
                    &entry.session_id,
                ));
            }
        }
        return Ok(0);
    }
    let mut report = match parsed.recent {
        Some(n) => {
            crate::eval::evaluate_field_with_recent(&field_path, parsed.team_path.as_deref(), n)?
        }
        None => crate::eval::evaluate_field_file(&field_path, parsed.team_path.as_deref())?,
    };
    report.binary_drift = binary_drift;
    let delta = if let Some(baseline_path) = &parsed.baseline {
        let baseline_report = load_baseline_report_bounded(baseline_path, MAX_EVAL_BASELINE_BYTES)?;
        Some(crate::eval::EvalDelta::diff(&baseline_report, &report))
    } else {
        None
    };

    let breaches = thresholds
        .as_ref()
        .map(|t| t.check(&report))
        .unwrap_or_default();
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
    if breaches.is_empty() {
        Ok(0)
    } else {
        for breach in &breaches {
            term::error(Source::Gluon, &format!("eval --check [eval]: {breach}"));
        }
        Ok(1)
    }
}

/// Hard ceiling (`32 MiB`) on a `--baseline` JSON report loaded by `hadron-gluon eval`.
const MAX_EVAL_BASELINE_BYTES: usize = 32 * 1024 * 1024;

/// Load and validate a `--baseline` trajectory evaluation JSON report using SSOT bounded I/O.
fn load_baseline_report_bounded(
    baseline_path: &Path,
    max_bytes: usize,
) -> anyhow::Result<crate::eval::TrajectoryEvalReport> {
    let baseline_text =
        hadron_lattice::json_store::read_bounded_utf8(baseline_path, max_bytes).map_err(|e| {
            anyhow::anyhow!("reading baseline report {}: {e}", baseline_path.display())
        })?;
    let baseline_report: crate::eval::TrajectoryEvalReport = serde_json::from_str(&baseline_text)
        .map_err(|e| anyhow::anyhow!("parsing baseline JSON {}: {e}", baseline_path.display()))?;
    if baseline_report.schema_version > crate::eval::EVAL_SCHEMA_VERSION {
        anyhow::bail!(
            "{} has schema_version {}; this build supports up to {}",
            baseline_path.display(),
            baseline_report.schema_version,
            crate::eval::EVAL_SCHEMA_VERSION
        );
    }
    Ok(baseline_report)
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

    #[test]
    fn eval_check_flags_parse_and_exit_nonzero_on_breach() {
        let parsed = parse_eval_args(argv(&[
            "eval",
            "--trend",
            "--max-double-wakes=1",
            "--max-skill-misfires",
            "2",
            "--min-gate-pass-pct=95.5",
        ]))
        .unwrap();
        assert!(parsed.check);
        assert_eq!(parsed.max_double_wakes, Some(1));
        assert_eq!(parsed.max_skill_misfires, Some(2));
        assert_eq!(parsed.min_gate_pass_pct, Some(95.5));
        assert!(parse_eval_args(argv(&["eval", "--min-gate-pass-pct=101"])).is_err());
        assert!(parse_eval_args(argv(&["eval", "--min-gate-pass-pct=-1"])).is_err());
        assert!(parse_eval_args(argv(&["eval", "--max-double-wakes=nope"])).is_err());

        let dir = tempdir().unwrap();
        let hadron_dir = dir.path().join(".hadron");
        std::fs::create_dir_all(&hadron_dir).unwrap();
        let active_field = hadron_dir.join("field.jsonl");
        let root = hadron_lattice::Event::new(
            hadron_lattice::Actor::Human,
            None,
            hadron_lattice::Kind::Message {
                body: "@opus check".to_string(),
            },
        );
        hadron_lattice::io::append_event(&active_field, &root).unwrap();
        for _ in 0..2 {
            let assign = hadron_lattice::Event::new(
                hadron_lattice::Actor::Gluon,
                Some(hadron_lattice::QuarkId::new("opus")),
                hadron_lattice::Kind::Assign {
                    task: "work".to_string(),
                    invariants: vec![],
                },
            )
            .answering(Some(root.id));
            hadron_lattice::io::append_event(&active_field, &assign).unwrap();
        }

        // Default --check enforces max_double_wakes=0 -> exit 1.
        assert_eq!(
            run_eval_cli(argv(&["eval", active_field.to_str().unwrap(), "--check"])).unwrap(),
            1
        );
        // Relaxing --max-double-wakes 1 passes -> exit 0.
        assert_eq!(
            run_eval_cli(argv(&[
                "eval",
                active_field.to_str().unwrap(),
                "--max-double-wakes",
                "1",
            ]))
            .unwrap(),
            0
        );
        // --trend --check also catches breach on latest substantive session.
        assert_eq!(
            run_eval_cli(argv(&[
                "eval",
                active_field.to_str().unwrap(),
                "--trend",
                "--check",
            ]))
            .unwrap(),
            1
        );
    }

    #[test]
    fn repo_dir_for_field_path_handles_parent_and_bare_filename() {
        assert_eq!(
            repo_dir_for_field_path(Path::new("/repo/.hadron/field.jsonl")),
            Path::new("/repo/.hadron")
        );
        assert_eq!(
            repo_dir_for_field_path(Path::new(".hadron/field.jsonl")),
            Path::new(".hadron")
        );
        assert_eq!(
            repo_dir_for_field_path(Path::new("field.jsonl")),
            Path::new(".")
        );
    }

    #[test]
    fn detect_binary_drift_scopes_to_field_path_repo_root() {
        let hadron_dir = tempdir().unwrap();
        std::fs::create_dir_all(hadron_dir.path().join("crates").join("hadron-gluon")).unwrap();
        std::fs::create_dir_all(hadron_dir.path().join(".hadron")).unwrap();
        std::fs::write(
            hadron_dir.path().join("Cargo.toml"),
            "[workspace.package]\nversion = \"99.99.99\"\n",
        )
        .unwrap();
        std::fs::write(
            hadron_dir
                .path()
                .join("crates")
                .join("hadron-gluon")
                .join("Cargo.toml"),
            "[package]\nname = \"hadron-gluon\"\nversion = \"99.99.99\"\n",
        )
        .unwrap();
        let mut init = hadron_lattice::wsl::git_command(hadron_dir.path());
        init.args(["init", "-q"]);
        let out = hadron_lattice::sys::process::run_bounded(
            init,
            std::time::Duration::from_secs(30),
            "test git init",
        )
        .unwrap();
        assert!(out.success(), "git init failed: {out:?}");

        let hadron_field = hadron_dir.path().join(".hadron").join("field.jsonl");
        let drift = crate::eval::detect_binary_drift(repo_dir_for_field_path(&hadron_field))
            .expect("hadron repo with mismatched workspace version must report drift");
        assert!(drift.version_mismatch);
        assert_eq!(drift.workspace_version.as_deref(), Some("99.99.99"));

        let other_dir = tempdir().unwrap();
        std::fs::create_dir_all(other_dir.path().join(".hadron")).unwrap();
        let other_field = other_dir.path().join(".hadron").join("field.jsonl");
        assert_eq!(
            crate::eval::detect_binary_drift(repo_dir_for_field_path(&other_field)),
            None
        );
    }

    #[test]
    fn workspace_root_for_version_check_walks_ancestors_for_archived_fields() {
        assert_eq!(
            workspace_root_for_version_check(Path::new("/repo/.hadron")),
            Path::new("/repo")
        );
        assert_eq!(
            workspace_root_for_version_check(Path::new("/repo/.hadron/sessions/20261224_100000")),
            Path::new("/repo")
        );
        assert_eq!(
            workspace_root_for_version_check(Path::new(".hadron/sessions/20261224_100000")),
            Path::new(".")
        );
        assert_eq!(
            workspace_root_for_version_check(Path::new("/repo/.hadron/trees/wt/.hadron")),
            Path::new("/repo/.hadron/trees/wt")
        );
        assert_eq!(
            workspace_root_for_version_check(Path::new("/unrelated/repo")),
            Path::new("/unrelated/repo")
        );
    }

    #[test]
    fn load_baseline_report_bounded_rejects_oversized_and_forward_schema() {
        let dir = tempdir().unwrap();
        let empty_field = dir.path().join("empty.jsonl");
        std::fs::write(&empty_field, "").unwrap();
        let ok_path = dir.path().join("baseline.json");
        let sample = crate::eval::evaluate_field_file(&empty_field, None).unwrap();
        let json = sample.to_json_pretty().unwrap();
        std::fs::write(&ok_path, &json).unwrap();

        let loaded = load_baseline_report_bounded(&ok_path, MAX_EVAL_BASELINE_BYTES).unwrap();
        assert_eq!(loaded.schema_version, crate::eval::EVAL_SCHEMA_VERSION);

        let err = load_baseline_report_bounded(&ok_path, 32).unwrap_err();
        assert!(
            err.to_string().contains("reading baseline report")
                && err.to_string().contains("exceeds 32 byte limit"),
            "unexpected oversized baseline error: {err}"
        );

        let forward_path = dir.path().join("forward.json");
        let mut v: serde_json::Value = serde_json::from_str(&json).unwrap();
        v["schema_version"] = serde_json::json!(crate::eval::EVAL_SCHEMA_VERSION + 1);
        std::fs::write(&forward_path, serde_json::to_string(&v).unwrap()).unwrap();
        let err = load_baseline_report_bounded(&forward_path, MAX_EVAL_BASELINE_BYTES).unwrap_err();
        assert!(
            err.to_string().contains("schema_version"),
            "unexpected forward schema error: {err}"
        );
    }
}
