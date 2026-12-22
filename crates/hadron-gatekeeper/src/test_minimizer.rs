//! Semantic Test Failure Minimizer.
//!
//! Parses noisy test runner output, strips passing test lines, isolates exact assertion diffs
//! and panic messages, and clusters failures by root-cause source locations.

use std::collections::BTreeMap;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClusteredFailure {
    pub test_name: String,
    pub panic_location: String,
    pub assertion_diff: String,
}

pub struct TestFailureMinimizer;

fn floor_char_boundary(s: &str, max_bytes: usize) -> usize {
    let mut idx = max_bytes.min(s.len());
    while idx > 0 && !s.is_char_boundary(idx) {
        idx -= 1;
    }
    idx
}

fn ceil_char_boundary(s: &str, min_bytes: usize) -> usize {
    let mut idx = min_bytes.min(s.len());
    while idx < s.len() && !s.is_char_boundary(idx) {
        idx += 1;
    }
    idx
}

fn compact_diagnostic_line(line: &str) -> String {
    const MAX_LINE: usize = 240;
    if line.len() <= MAX_LINE {
        return line.to_string();
    }
    let head_end = floor_char_boundary(line, 150);
    let tail_start = ceil_char_boundary(line, line.len().saturating_sub(70));
    format!("{} ... {}", &line[..head_end], &line[tail_start..])
}

fn extract_exit_status_location(line: &str) -> String {
    for marker in ["(exit status: ", "(signal: "] {
        if let Some((_, rest)) = line.split_once(marker) {
            if let Some((value, _)) = rest.split_once(')') {
                let prefix = marker.trim_start_matches('(');
                return format!("{prefix}{value}");
            }
        }
    }
    "abnormal exit".to_string()
}

fn extract_abnormal_exit_label(line: &str) -> String {
    if let Some((_, after_tick)) = line.split_once('`') {
        if let Some((cmd, _)) = after_tick.split_once('`') {
            if let Some(bin) = cmd.split_whitespace().next() {
                let base = bin.rsplit(['/', '\\']).next().unwrap_or(bin).trim();
                if !base.is_empty() {
                    return format!("abnormal exit ({base})");
                }
            }
        }
    }
    "abnormal exit".to_string()
}

impl TestFailureMinimizer {
    /// Minimizes raw cargo test / rustc output into clustered failures and a
    /// deterministic concise markdown summary.
    pub fn minimize(raw: &str) -> (Vec<ClusteredFailure>, String) {
        let mut failures = Vec::new();
        let lines: Vec<&str> = raw.lines().collect();

        let mut i = 0;
        while i < lines.len() {
            let line = lines[i].trim();
            // Start of a test failure output block: "---- test_name stdout ----"
            if line.starts_with("---- ") && line.ends_with(" stdout ----") {
                let test_name = line
                    .strip_prefix("---- ")
                    .and_then(|s| s.strip_suffix(" stdout ----"))
                    .unwrap_or("unknown")
                    .trim()
                    .to_string();

                let mut panic_loc = "unknown".to_string();
                let mut assertion_diff = String::new();

                i += 1;
                while i < lines.len() {
                    let next_trimmed = lines[i].trim();
                    if (next_trimmed.starts_with("---- ") && next_trimmed.ends_with(" stdout ----"))
                        || next_trimmed == "failures:"
                        || next_trimmed.starts_with("test result:")
                    {
                        break;
                    }
                    if let Some((_, loc)) = next_trimmed.split_once("panicked at ") {
                        panic_loc = loc.trim().to_string();
                    } else if next_trimmed.starts_with("assertion `left == right` failed")
                        || next_trimmed.starts_with("assertion `left != right` failed")
                        || next_trimmed.starts_with("assertion failed:")
                        || next_trimmed.starts_with("left:")
                        || next_trimmed.starts_with("right:")
                        || next_trimmed.starts_with("Diff < left / right > :")
                    {
                        assertion_diff.push_str(next_trimmed);
                        assertion_diff.push('\n');
                    }
                    i += 1;
                }

                failures.push(ClusteredFailure {
                    test_name,
                    panic_location: panic_loc,
                    assertion_diff: assertion_diff.trim().to_string(),
                });
                continue;
            }

            // Rust compiler error block: "error[E0308]: ..." with optional "--> file:line:col"
            // Match strictly at trimmed line start so quoted/bulleted summary lines are never re-parsed.
            if line.starts_with("error[E") {
                let err_header = line;
                let code = err_header
                    .split_once(']')
                    .map(|(head, _)| format!("{head}]"))
                    .unwrap_or_else(|| "error".to_string());
                let mut loc = "unknown".to_string();
                let mut j = i + 1;
                while j < lines.len() && j < i + 8 {
                    let next_trimmed = lines[j].trim();
                    if let Some(arrow_loc) = next_trimmed.strip_prefix("--> ") {
                        loc = arrow_loc.trim().to_string();
                        break;
                    }
                    if next_trimmed.starts_with("error[E")
                        || (next_trimmed.starts_with("---- ")
                            && next_trimmed.ends_with(" stdout ----"))
                    {
                        break;
                    }
                    j += 1;
                }
                failures.push(ClusteredFailure {
                    test_name: code,
                    panic_location: loc,
                    assertion_diff: err_header.to_string(),
                });
                i = if j > i + 1 && j < lines.len() && lines[j].trim().starts_with("--> ") {
                    j + 1
                } else {
                    i + 1
                };
                continue;
            }

            // Abnormal test binary / compiler process exit.
            if line.starts_with("process didn't exit successfully") {
                let test_name = extract_abnormal_exit_label(line);
                let panic_location = extract_exit_status_location(line);
                let mut diff = compact_diagnostic_line(line);
                let mut j = i + 1;
                while j < lines.len() && j < i + 4 {
                    let next_trimmed = lines[j].trim();
                    if next_trimmed.starts_with("note: test exited abnormally")
                        || next_trimmed.starts_with("signal:")
                        || next_trimmed.starts_with("status:")
                    {
                        diff.push(' ');
                        diff.push_str(next_trimmed);
                        j += 1;
                    } else {
                        break;
                    }
                }
                failures.push(ClusteredFailure {
                    test_name,
                    panic_location,
                    assertion_diff: diff,
                });
                i = j;
                continue;
            }

            if line.starts_with("note: test exited abnormally") {
                failures.push(ClusteredFailure {
                    test_name: "abnormal exit".to_string(),
                    panic_location: "abnormal exit".to_string(),
                    assertion_diff: compact_diagnostic_line(line),
                });
                i += 1;
                continue;
            }

            // Uncoded compiler / cargo / rustdoc error header: "error: ...".
            // Skip cargo's trailing "error: test failed, to rerun pass ..." wrapper when
            // at least one concrete failure was already captured.
            if line.starts_with("error:") {
                if line.starts_with("error: test failed, to rerun pass") && !failures.is_empty() {
                    i += 1;
                    continue;
                }
                let mut loc = "unknown".to_string();
                let mut j = i + 1;
                while j < lines.len() && j < i + 8 {
                    let next_trimmed = lines[j].trim();
                    if let Some(arrow_loc) = next_trimmed.strip_prefix("--> ") {
                        loc = arrow_loc.trim().to_string();
                        break;
                    }
                    if next_trimmed.starts_with("error[E")
                        || next_trimmed.starts_with("error:")
                        || next_trimmed.starts_with("process didn't exit successfully")
                        || (next_trimmed.starts_with("---- ")
                            && next_trimmed.ends_with(" stdout ----"))
                    {
                        break;
                    }
                    j += 1;
                }
                failures.push(ClusteredFailure {
                    test_name: "error".to_string(),
                    panic_location: loc,
                    assertion_diff: compact_diagnostic_line(line),
                });
                i = if j > i + 1 && j < lines.len() && lines[j].trim().starts_with("--> ") {
                    j + 1
                } else {
                    i + 1
                };
                continue;
            }
            i += 1;
        }

        // Format deterministic concise summary
        let mut summary = String::new();
        if failures.is_empty() {
            summary.push_str("All tests passed cleanly. Zero failures.");
        } else {
            summary.push_str(&format!(
                "### Test Failure Minimizer ({} failed):\n\n",
                failures.len()
            ));

            // Cluster by root-cause location in deterministic lexicographical order.
            let mut clusters: BTreeMap<String, Vec<&ClusteredFailure>> = BTreeMap::new();
            for f in &failures {
                clusters.entry(f.panic_location.clone()).or_default().push(f);
            }

            for (loc, cluster) in clusters {
                summary.push_str(&format!("#### Root Cause: `{}`\n", loc));
                for f in cluster {
                    summary.push_str(&format!("- **{}**", f.test_name));
                    if !f.assertion_diff.is_empty() {
                        summary.push_str(&format!(": `{}`", f.assertion_diff.replace('\n', " ")));
                    }
                    summary.push('\n');
                }
                summary.push('\n');
            }
        }

        (failures, summary)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_minimize_failures() {
        let sample = "\
running 10 tests\n\
test a ... ok\n\
test b ... ok\n\
---- tests::test_parse stdout ----\n\
thread 'tests::test_parse' panicked at src/parser.rs:42:10:\n\
assertion `left == right` failed\n\
left: 10\n\
right: 20\n\
---- tests::test_lex stdout ----\n\
thread 'tests::test_lex' panicked at src/parser.rs:42:10:\n\
assertion `left == right` failed\n\
failures:\n\
    tests::test_parse\n\
    tests::test_lex\n";

        let (failures, summary) = TestFailureMinimizer::minimize(sample);
        assert_eq!(failures.len(), 2);
        assert_eq!(failures[0].test_name, "tests::test_parse");
        assert!(failures[0].panic_location.contains("src/parser.rs:42"));
        assert!(summary.contains("Root Cause: `src/parser.rs:42:10:`"));
        assert!(summary.contains("tests::test_parse"));
        assert!(summary.contains("tests::test_lex"));
    }

    #[test]
    fn test_minimize_utf8_panic_and_deterministic_order() {
        let sample = "\
---- tests::z_utf8 stdout ----\n\
thread 'tests::z_utf8 — café' panicked at src/ü.rs:9:3:\n\
assertion failed: ok\n\
---- tests::a_first stdout ----\n\
thread 'tests::a_first' panicked at src/a.rs:1:1:\n\
assertion `left != right` failed\n\
left: 5\n\
right: 5\n";

        let (failures, summary) = TestFailureMinimizer::minimize(sample);
        assert_eq!(failures.len(), 2);
        assert_eq!(failures[0].panic_location, "src/ü.rs:9:3:");
        assert_eq!(failures[1].panic_location, "src/a.rs:1:1:");
        // BTreeMap ordering puts `src/a.rs:1:1:` before `src/ü.rs:9:3:`.
        let a_pos = summary.find("src/a.rs:1:1:").expect("a.rs cluster");
        let u_pos = summary.find("src/ü.rs:9:3:").expect("ü.rs cluster");
        assert!(a_pos < u_pos, "expected deterministic BTreeMap order:\n{summary}");
        assert!(summary.contains("assertion failed: ok"));
        assert!(summary.contains("assertion `left != right` failed"));
    }

    #[test]
    fn test_minimize_compiler_errors_and_test_panics_together() {
        let sample = "\
error[E0308]: mismatched types\n\
  --> crates/foo/src/lib.rs:12:5\n\
   |\n\
12 |     \"bad\"\n\
   |     ^^^^^ expected `u32`, found `&str`\n\
error[E0425]: cannot find value `missing` in this scope\n\
  --> crates/foo/src/lib.rs:20:9\n\
---- tests::smoke stdout ----\n\
thread 'tests::smoke' panicked at crates/foo/src/tests.rs:5:9:\n\
assertion `left == right` failed\n\
left: 1\n\
right: 2\n\
test result: FAILED. 0 passed; 1 failed; 0 ignored\n";

        let (failures, summary) = TestFailureMinimizer::minimize(sample);
        assert_eq!(failures.len(), 3);
        assert_eq!(failures[0].test_name, "error[E0308]");
        assert_eq!(failures[0].panic_location, "crates/foo/src/lib.rs:12:5");
        assert!(failures[0].assertion_diff.contains("mismatched types"));
        assert_eq!(failures[1].test_name, "error[E0425]");
        assert_eq!(failures[1].panic_location, "crates/foo/src/lib.rs:20:9");
        assert_eq!(failures[2].test_name, "tests::smoke");
        assert!(summary.contains("### Test Failure Minimizer (3 failed):"));
        assert!(summary.contains("crates/foo/src/lib.rs:12:5"));
        assert!(summary.contains("crates/foo/src/tests.rs:5:9:"));
    }

    #[test]
    fn test_minimize_abnormal_exit_and_uncoded_errors() {
        let giant_rustc = format!(
            "process didn't exit successfully: `/usr/bin/rustc --crate-name foo {}` (exit status: 1)\n",
            "-L dependency=/target/debug/deps/libbar ".repeat(20)
        );
        let sample = format!(
            "{giant_rustc}\
note: test exited abnormally; to see the full output pass --no-capture to the harness.\n\
error: doctest failed, to rerun pass `-p foo --doc`\n\
error: linking with `cc` failed: exit status: 1\n\
  --> crates/foo/src/main.rs:1:1\n\
error: test failed, to rerun pass `-p foo --lib`\n"
        );

        let (failures, summary) = TestFailureMinimizer::minimize(&sample);
        assert_eq!(failures.len(), 3, "got: {failures:?}");
        assert_eq!(failures[0].test_name, "abnormal exit (rustc)");
        assert_eq!(failures[0].panic_location, "exit status: 1");
        assert!(failures[0].assertion_diff.contains("note: test exited abnormally"));
        assert!(failures[0].assertion_diff.contains(" ... "), "expected compaction: {}", failures[0].assertion_diff);
        assert_eq!(failures[1].test_name, "error");
        assert!(failures[1].assertion_diff.contains("error: doctest failed"));
        assert_eq!(failures[2].test_name, "error");
        assert_eq!(failures[2].panic_location, "crates/foo/src/main.rs:1:1");
        assert!(summary.contains("### Test Failure Minimizer (3 failed):"));
        assert!(!summary.contains("error: test failed, to rerun pass"));
    }

    #[test]
    fn test_minimize_standalone_note_exited_abnormally() {
        let sample = "note: test exited abnormally; signal: 11 (SIGSEGV)\n";
        let (failures, summary) = TestFailureMinimizer::minimize(sample);
        assert_eq!(failures.len(), 1);
        assert_eq!(failures[0].test_name, "abnormal exit");
        assert_eq!(failures[0].panic_location, "abnormal exit");
        assert!(summary.contains("SIGSEGV"));
    }
}
