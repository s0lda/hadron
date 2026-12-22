//! The **inspect** family's pure core: read a slice of a file, list a
//! directory, search text recursively. No shell, no native tools — every path
//! goes through [`resolve_jailed_path`], the same jail `edit` already uses.

use std::path::Path;

use regex::{Regex, RegexBuilder};

use crate::file::{resolve_jailed_path, ForgeError, Root};

const DEFAULT_READ_LIMIT: usize = 2000;
pub const DEFAULT_GREP_MAX_MATCHES: usize = 200;
pub const MAX_GREP_MAX_MATCHES: usize = 2000;
/// Maximum number of before/after context lines attached per grep match.
pub const MAX_GREP_CONTEXT_LINES: usize = 10;
/// Bounded regex compilation limits matching `.hadron/rules.json` (1 MiB).
pub const GREP_REGEX_SIZE_LIMIT: usize = 1 << 20;
const GREP_SKIP_DIRS: &[&str] = &["target", ".git", "node_modules", ".hadron"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileSlice {
    pub text: String,
    pub start_line: usize,
    pub end_line: usize,
    pub total_lines: usize,
}

/// `offset`/`limit` are 1-indexed line numbers, matching the host's own Read
/// tool convention. Missing `offset` starts at line 1; missing `limit` caps at
/// [`DEFAULT_READ_LIMIT`] so a quark cannot accidentally pull a huge file whole.
pub fn read_file(
    root: &Root,
    rel_path: &str,
    offset: Option<usize>,
    limit: Option<usize>,
) -> Result<FileSlice, ForgeError> {
    let full_path = resolve_jailed_path(root, rel_path)?;
    let content = crate::file::read_bounded_text(&full_path, crate::file::MAX_FORGE_FILE_BYTES)?;
    let lines: Vec<&str> = content.lines().collect();
    let total_lines = lines.len();
    let start_idx = offset.unwrap_or(1).max(1) - 1;
    let start_idx = start_idx.min(total_lines);
    let take = limit.unwrap_or(DEFAULT_READ_LIMIT).max(1);
    let end_idx = (start_idx + take).min(total_lines);
    let text = lines[start_idx..end_idx].join("\n");
    Ok(FileSlice {
        text,
        start_line: start_idx + 1,
        end_line: end_idx,
        total_lines,
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirEntryInfo {
    pub name: String,
    pub is_dir: bool,
}

pub fn list_dir(root: &Root, rel_path: &str) -> Result<Vec<DirEntryInfo>, ForgeError> {
    let full_path = resolve_jailed_path(root, rel_path)?;
    let mut entries: Vec<DirEntryInfo> = std::fs::read_dir(&full_path)
        .map_err(|_| ForgeError::NotFound)?
        .filter_map(|entry| entry.ok())
        .filter_map(|entry| {
            let file_type = entry.file_type().ok()?;
            Some(DirEntryInfo {
                name: entry.file_name().to_string_lossy().into_owned(),
                is_dir: file_type.is_dir(),
            })
        })
        .collect();
    entries.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(entries)
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct GrepMatch {
    pub path: String,
    pub line: usize,
    pub text: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub context_before: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub context_after: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GrepOptions {
    pub max_matches: usize,
    pub regex: bool,
    pub case_insensitive: bool,
    pub include_glob: Option<String>,
    /// Number of before/after context lines per match (default `0`, capped at
    /// [`MAX_GREP_CONTEXT_LINES`]).
    pub context_lines: usize,
}

impl Default for GrepOptions {
    fn default() -> Self {
        Self {
            max_matches: DEFAULT_GREP_MAX_MATCHES,
            regex: false,
            case_insensitive: false,
            include_glob: None,
            context_lines: 0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GrepReport {
    pub matches: Vec<GrepMatch>,
    pub truncated: bool,
}

enum GrepMatcher {
    Literal(String),
    LiteralFolded(String),
    Regex(Regex),
}

impl GrepMatcher {
    fn compile(pattern: &str, opts: &GrepOptions) -> Result<Self, ForgeError> {
        if pattern.is_empty() {
            return Err(ForgeError::Rejected(
                "grep pattern must not be empty".to_string(),
            ));
        }
        if opts.regex {
            let re = RegexBuilder::new(pattern)
                .case_insensitive(opts.case_insensitive)
                .size_limit(GREP_REGEX_SIZE_LIMIT)
                .dfa_size_limit(GREP_REGEX_SIZE_LIMIT)
                .build()
                .map_err(|e| ForgeError::Rejected(format!("invalid regex: {e}")))?;
            Ok(Self::Regex(re))
        } else if opts.case_insensitive {
            Ok(Self::LiteralFolded(pattern.to_lowercase()))
        } else {
            Ok(Self::Literal(pattern.to_string()))
        }
    }

    fn is_match(&self, line: &str) -> bool {
        match self {
            Self::Literal(needle) => line.contains(needle.as_str()),
            Self::LiteralFolded(needle) => line.to_lowercase().contains(needle.as_str()),
            Self::Regex(re) => re.is_match(line),
        }
    }
}

fn targets_hadron_dir(canonical_start: &Path, canonical_root: &Path) -> bool {
    canonical_start
        .strip_prefix(canonical_root)
        .ok()
        .is_some_and(|rel| {
            rel.components()
                .any(|c| c == std::path::Component::Normal(std::ffi::OsStr::new(".hadron")))
        })
}

fn matches_include_glob(glob: Option<&str>, rel_path: &str) -> bool {
    let Some(raw) = glob else {
        return true;
    };
    let pat = raw.trim().replace('\\', "/");
    if pat.is_empty() {
        return true;
    }
    if hadron_lattice::gate_rules::glob_matches(&pat, rel_path) {
        return true;
    }
    if !pat.contains('/') {
        let file_name = rel_path.rsplit('/').next().unwrap_or(rel_path);
        return hadron_lattice::gate_rules::glob_matches(&pat, file_name);
    }
    false
}

/// Literal substring search, recursively from `rel_path` (root if `None`).
/// Symlinked entries are skipped outright during the walk — the jail already
/// resolves symlinks for the *starting* path, but a directory discovered
/// mid-walk must never be followed, or the walk escapes root one hop at a time.
pub fn grep(root: &Root, pattern: &str, rel_path: Option<&str>) -> Result<Vec<GrepMatch>, ForgeError> {
    Ok(grep_with_options(root, pattern, rel_path, &GrepOptions::default())?.matches)
}

/// Configurable recursive search with bounded `max_matches`, optional regex
/// (capped to [`GREP_REGEX_SIZE_LIMIT`]), case-insensitive matching, and
/// `include_glob` filtering. Skips `.hadron/` by default unless `rel_path`
/// explicitly targets `.hadron` (or a path inside it).
pub fn grep_with_options(
    root: &Root,
    pattern: &str,
    rel_path: Option<&str>,
    opts: &GrepOptions,
) -> Result<GrepReport, ForgeError> {
    let matcher = GrepMatcher::compile(pattern, opts)?;
    let start = resolve_jailed_path(root, rel_path.unwrap_or(""))?;
    let canonical_root = hadron_lattice::sys::paths::canonicalize(root.path())
        .map_err(|e| ForgeError::Io(e.to_string()))?;
    let skip_hadron = !targets_hadron_dir(&start, &canonical_root);
    let max_matches = opts.max_matches.clamp(1, MAX_GREP_MAX_MATCHES);
    let context_lines = opts.context_lines.min(MAX_GREP_CONTEXT_LINES);
    let mut report = GrepReport {
        matches: Vec::new(),
        truncated: false,
    };
    grep_walk(
        &start,
        &canonical_root,
        &matcher,
        opts.include_glob.as_deref(),
        skip_hadron,
        max_matches,
        context_lines,
        &mut report,
    )?;
    Ok(report)
}

fn grep_walk(
    dir: &Path,
    canonical_root: &Path,
    matcher: &GrepMatcher,
    include_glob: Option<&str>,
    skip_hadron: bool,
    max_matches: usize,
    context_lines: usize,
    report: &mut GrepReport,
) -> Result<(), ForgeError> {
    if report.truncated {
        return Ok(());
    }
    if dir.is_file() {
        grep_file(
            dir,
            canonical_root,
            matcher,
            include_glob,
            max_matches,
            context_lines,
            report,
        );
        return Ok(());
    }
    let read_dir = std::fs::read_dir(dir).map_err(|_| ForgeError::NotFound)?;
    let mut entries: Vec<_> = read_dir.filter_map(|e| e.ok()).collect();
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        if report.truncated {
            break;
        }
        let Ok(file_type) = entry.file_type() else { continue };
        if file_type.is_symlink() {
            continue;
        }
        let path = entry.path();
        if file_type.is_dir() {
            if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                if GREP_SKIP_DIRS.contains(&name) && (name != ".hadron" || skip_hadron) {
                    continue;
                }
            }
            grep_walk(
                &path,
                canonical_root,
                matcher,
                include_glob,
                skip_hadron,
                max_matches,
                context_lines,
                report,
            )?;
        } else if file_type.is_file() {
            grep_file(
                &path,
                canonical_root,
                matcher,
                include_glob,
                max_matches,
                context_lines,
                report,
            );
        }
    }
    Ok(())
}

fn grep_file_bounded(
    path: &Path,
    canonical_root: &Path,
    matcher: &GrepMatcher,
    include_glob: Option<&str>,
    max_bytes: usize,
    max_matches: usize,
    context_lines: usize,
    report: &mut GrepReport,
) {
    let rel = path
        .strip_prefix(canonical_root)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/");
    if !matches_include_glob(include_glob, &rel) {
        return;
    }
    let Ok(content) = hadron_lattice::json_store::read_bounded_utf8(path, max_bytes) else {
        return;
    };
    let lines: Vec<&str> = content.lines().collect();
    for (i, line) in lines.iter().enumerate() {
        if matcher.is_match(line) {
            if report.matches.len() >= max_matches {
                report.truncated = true;
                return;
            }
            let (context_before, context_after) = if context_lines > 0 {
                let start = i.saturating_sub(context_lines);
                let end = (i + 1 + context_lines).min(lines.len());
                (
                    lines[start..i].iter().map(|s| (*s).to_string()).collect(),
                    lines[i + 1..end].iter().map(|s| (*s).to_string()).collect(),
                )
            } else {
                (Vec::new(), Vec::new())
            };
            report.matches.push(GrepMatch {
                path: rel.clone(),
                line: i + 1,
                text: (*line).to_string(),
                context_before,
                context_after,
            });
        }
    }
}

fn grep_file(
    path: &Path,
    canonical_root: &Path,
    matcher: &GrepMatcher,
    include_glob: Option<&str>,
    max_matches: usize,
    context_lines: usize,
    report: &mut GrepReport,
) {
    grep_file_bounded(
        path,
        canonical_root,
        matcher,
        include_glob,
        crate::file::MAX_FORGE_FILE_BYTES,
        max_matches,
        context_lines,
        report,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn read_file_returns_the_requested_slice() {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::new(dir.path());
        std::fs::write(dir.path().join("f.txt"), "l1\nl2\nl3\nl4\nl5\n").unwrap();

        let slice = read_file(&root, "f.txt", Some(2), Some(2)).unwrap();
        assert_eq!(slice.text, "l2\nl3");
        assert_eq!(slice.start_line, 2);
        assert_eq!(slice.end_line, 3);
        assert_eq!(slice.total_lines, 5);
    }

    #[test]
    fn read_file_rejects_path_escape() {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::new(dir.path());
        assert!(matches!(
            read_file(&root, "../evil.txt", None, None),
            Err(ForgeError::OutsideRoot)
        ));
    }

    #[test]
    fn list_dir_lists_entries_sorted_with_dir_flag() {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::new(dir.path());
        std::fs::write(dir.path().join("a.txt"), "hi").unwrap();
        std::fs::create_dir(dir.path().join("b")).unwrap();

        let entries = list_dir(&root, "").unwrap();
        assert_eq!(
            entries,
            vec![
                DirEntryInfo { name: "a.txt".into(), is_dir: false },
                DirEntryInfo { name: "b".into(), is_dir: true },
            ]
        );
    }

    #[test]
    fn list_dir_rejects_path_escape() {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::new(dir.path());
        assert!(matches!(list_dir(&root, ".."), Err(ForgeError::OutsideRoot)));
    }

    #[test]
    fn grep_finds_matches_recursively_and_skips_target_dir() {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::new(dir.path());
        std::fs::create_dir(dir.path().join("src")).unwrap();
        std::fs::write(dir.path().join("src/lib.rs"), "fn needle() {}\n").unwrap();
        std::fs::create_dir(dir.path().join("target")).unwrap();
        std::fs::write(dir.path().join("target/generated.rs"), "fn needle() {}\n").unwrap();

        let matches = grep(&root, "needle", None).unwrap();
        assert_eq!(matches.len(), 1);
        assert_eq!(matches[0].path, "src/lib.rs");
        assert_eq!(matches[0].line, 1);
    }

    #[test]
    fn grep_rejects_path_escape() {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::new(dir.path());
        assert!(matches!(
            grep(&root, "needle", Some("../")),
            Err(ForgeError::OutsideRoot)
        ));
    }

    #[test]
    fn grep_file_bounded_skips_oversized_file() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("huge.txt");
        std::fs::write(&file, "needle in a large file").unwrap();

        let mut skipped = GrepReport {
            matches: Vec::new(),
            truncated: false,
        };
        let matcher = GrepMatcher::compile("needle", &GrepOptions::default()).unwrap();
        grep_file_bounded(&file, dir.path(), &matcher, None, 8, DEFAULT_GREP_MAX_MATCHES, 0, &mut skipped);
        assert!(skipped.matches.is_empty());

        let mut matched = GrepReport {
            matches: Vec::new(),
            truncated: false,
        };
        grep_file_bounded(&file, dir.path(), &matcher, None, 64, DEFAULT_GREP_MAX_MATCHES, 0, &mut matched);
        assert_eq!(matched.matches.len(), 1);
    }

    #[test]
    fn grep_with_options_attaches_and_caps_context_lines() {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::new(dir.path());
        let body = (1..=30).map(|n| format!("line {n}")).collect::<Vec<_>>().join("\n");
        std::fs::write(dir.path().join("ctx.txt"), format!("{body}\n")).unwrap();

        // Default context_lines == 0 leaves context empty and omitted in JSON
        let plain = grep_with_options(&root, "line 15", None, &GrepOptions::default()).unwrap();
        assert_eq!(plain.matches.len(), 1);
        assert!(plain.matches[0].context_before.is_empty());
        assert!(plain.matches[0].context_after.is_empty());
        let json = serde_json::to_string(&plain.matches[0]).unwrap();
        assert!(!json.contains("context_before"));
        assert!(!json.contains("context_after"));

        // Requested context_lines == 2 attaches exact before/after slices
        let ctx2 = grep_with_options(&root, "line 15", None, &GrepOptions {
            context_lines: 2,
            ..Default::default()
        })
        .unwrap();
        assert_eq!(ctx2.matches[0].context_before, vec!["line 13", "line 14"]);
        assert_eq!(ctx2.matches[0].context_after, vec!["line 16", "line 17"]);

        // Values above MAX_GREP_CONTEXT_LINES are clamped to 10
        let capped = grep_with_options(&root, "line 15", None, &GrepOptions {
            context_lines: 99,
            ..Default::default()
        })
        .unwrap();
        assert_eq!(capped.matches[0].context_before.len(), MAX_GREP_CONTEXT_LINES);
        assert_eq!(capped.matches[0].context_after.len(), MAX_GREP_CONTEXT_LINES);
        assert_eq!(capped.matches[0].context_before[0], "line 5");
        assert_eq!(capped.matches[0].context_after[9], "line 25");
    }

    #[test]
    fn grep_with_options_supports_regex_case_glob_truncation_and_hadron_skip() {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::new(dir.path());
        std::fs::create_dir_all(dir.path().join("src")).unwrap();
        std::fs::create_dir_all(dir.path().join(".hadron/notes")).unwrap();
        std::fs::write(
            dir.path().join("src/app.rs"),
            "fn Alpha_1() {}\nfn beta_2() {}\nfn ALPHA_3() {}\n",
        )
        .unwrap();
        std::fs::write(dir.path().join("src/app.txt"), "alpha_99\n").unwrap();
        std::fs::write(dir.path().join(".hadron/notes/n.md"), "alpha_hidden\n").unwrap();

        // Default skips .hadron
        let def = grep_with_options(&root, "alpha", None, &GrepOptions {
            case_insensitive: true,
            ..Default::default()
        })
        .unwrap();
        assert!(!def.truncated);
        assert!(def.matches.iter().all(|m| !m.path.starts_with(".hadron")));
        assert_eq!(def.matches.len(), 3);

        // Explicit path targeting .hadron opts in
        let opted = grep_with_options(&root, "alpha_hidden", Some(".hadron"), &GrepOptions::default()).unwrap();
        assert_eq!(opted.matches.len(), 1);
        assert_eq!(opted.matches[0].path, ".hadron/notes/n.md");

        // Regex + case_insensitive + include_glob
        let re_rep = grep_with_options(&root, r"alpha_\d+", None, &GrepOptions {
            regex: true,
            case_insensitive: true,
            include_glob: Some("*.rs".to_string()),
            ..Default::default()
        })
        .unwrap();
        assert_eq!(re_rep.matches.len(), 2);
        assert!(re_rep.matches.iter().all(|m| m.path == "src/app.rs"));

        // Exact fit max_matches == 2 is NOT truncated; max_matches == 1 IS truncated
        let exact = grep_with_options(&root, "alpha_", None, &GrepOptions {
            case_insensitive: true,
            include_glob: Some("*.rs".to_string()),
            max_matches: 2,
            ..Default::default()
        })
        .unwrap();
        assert_eq!(exact.matches.len(), 2);
        assert!(!exact.truncated);

        let capped = grep_with_options(&root, "alpha_", None, &GrepOptions {
            case_insensitive: true,
            include_glob: Some("*.rs".to_string()),
            max_matches: 1,
            ..Default::default()
        })
        .unwrap();
        assert_eq!(capped.matches.len(), 1);
        assert!(capped.truncated);

        // Empty pattern and invalid / oversized regex rejected
        assert!(matches!(
            grep_with_options(&root, "", None, &GrepOptions::default()),
            Err(ForgeError::Rejected(_))
        ));
        assert!(matches!(
            grep_with_options(&root, "[unclosed", None, &GrepOptions { regex: true, ..Default::default() }),
            Err(ForgeError::Rejected(msg)) if msg.contains("invalid regex")
        ));
        assert!(matches!(
            grep_with_options(&root, "(a{1000}){1000}", None, &GrepOptions { regex: true, ..Default::default() }),
            Err(ForgeError::Rejected(msg)) if msg.contains("invalid regex")
        ));
    }
}
