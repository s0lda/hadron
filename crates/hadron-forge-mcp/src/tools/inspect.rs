//! The **inspect** family: read a slice of a file, list a directory, search
//! the tree — everything a quark needs to look around without a shell.

use super::{ForgeMcpServer, ToolResponse};
use hadron_forge::inspect::{self, DirEntryInfo, FileSlice, GrepOptions, GrepReport};
use rmcp::handler::server::wrapper::{Json, Parameters};
use rmcp::schemars::JsonSchema;
use rmcp::{tool, tool_router};
use serde::Deserialize;

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ReadFileArgs {
    pub path: String,
    pub offset: Option<usize>,
    pub limit: Option<usize>,
    /// Prefix each returned line with its 1-indexed line number (`N: <line>`).
    #[serde(default)]
    pub line_numbers: Option<bool>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ListDirArgs {
    pub path: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct GrepArgs {
    pub pattern: String,
    pub path: Option<String>,
    /// Maximum number of matching lines to return (default 200, max 2000).
    #[serde(default)]
    pub max_matches: Option<usize>,
    /// Treat `pattern` as a bounded regex (1 MiB compile/DFA limits).
    #[serde(default)]
    pub regex: Option<bool>,
    /// Match case-insensitively.
    #[serde(default)]
    pub case_insensitive: Option<bool>,
    /// Optional glob filter (e.g. `*.rs` or `crates/**/*.rs`).
    #[serde(default)]
    pub include_glob: Option<String>,
    /// Lines of before/after context to include around each match (default 0, max 10).
    #[serde(default)]
    pub context_lines: Option<usize>,
}

fn format_file_slice(slice: FileSlice, line_numbers: bool) -> String {
    let body = if line_numbers && !slice.text.is_empty() {
        slice
            .text
            .lines()
            .enumerate()
            .map(|(idx, line)| format!("{}: {line}", slice.start_line + idx))
            .collect::<Vec<_>>()
            .join("\n")
    } else {
        slice.text
    };
    format!(
        "lines {}-{} of {}\n{body}",
        slice.start_line, slice.end_line, slice.total_lines
    )
}

fn format_dir_entries(entries: Vec<DirEntryInfo>) -> String {
    entries
        .into_iter()
        .map(|e| if e.is_dir { format!("{}/", e.name) } else { e.name })
        .collect::<Vec<_>>()
        .join("\n")
}

fn format_grep_report(report: GrepReport) -> String {
    if report.matches.is_empty() {
        return "no matches".to_string();
    }
    let count = report.matches.len();
    let has_context = report
        .matches
        .iter()
        .any(|m| !m.context_before.is_empty() || !m.context_after.is_empty());
    let mut blocks = Vec::with_capacity(count);
    for m in report.matches {
        let mut lines = Vec::new();
        let before_len = m.context_before.len();
        for (i, ctx) in m.context_before.into_iter().enumerate() {
            let line_no = m.line.saturating_sub(before_len - i);
            lines.push(format!("{}-{line_no}- {ctx}", m.path));
        }
        lines.push(format!("{}:{}: {}", m.path, m.line, m.text));
        for (i, ctx) in m.context_after.into_iter().enumerate() {
            let line_no = m.line + 1 + i;
            lines.push(format!("{}-{line_no}- {ctx}", m.path));
        }
        blocks.push(lines.join("\n"));
    }
    let mut out = if has_context {
        blocks.join("\n--\n")
    } else {
        blocks.join("\n")
    };
    if report.truncated {
        out.push_str(&format!(
            "\n[truncated at {count} matches — narrow path, include_glob, or pattern, or raise max_matches]"
        ));
    }
    out
}

impl ForgeMcpServer {
    /// The note slug when `path` (resolved under the worktree root or an allowed
    /// external nucleus root) really is a file in this server's nucleus `notes/` dir
    /// — not merely any `notes/*.md` in the tree.
    fn nucleus_note_slug(&self, path: &str) -> Option<String> {
        let resolved = hadron_forge::file::resolve_jailed_path(&self.root, path).ok()?;
        let canonical_nucleus =
            hadron_lattice::sys::paths::canonicalize(self.nucleus_root.path()).ok()?;
        let rel = resolved.strip_prefix(&canonical_nucleus).ok()?;
        hadron_lattice::nucleus_usage::extract_note_slug_from_path(&rel.to_string_lossy())
    }
}

#[tool_router(router = inspect_router, vis = "pub(super)")]
impl ForgeMcpServer {
    #[tool(
        name = "hadron_forge_read_file",
        description = "Read a slice of a file's text by 1-indexed line offset and limit, jailed to the worktree. Set line_numbers: true to prefix each line with `N: `."
    )]
    pub async fn read_file(&self, Parameters(args): Parameters<ReadFileArgs>) -> Json<ToolResponse> {
        let line_numbers = args.line_numbers.unwrap_or(false);
        match inspect::read_file(&self.root, &args.path, args.offset, args.limit) {
            Ok(slice) => {
                if let Some(slug) = self.nucleus_note_slug(&args.path) {
                    super::nucleus::record_note_opens(self.nucleus_root.path(), [slug.as_str()]);
                }
                Json(ToolResponse::success(Some(format_file_slice(slice, line_numbers))))
            }
            Err(e) => Json(ToolResponse::error(e.to_string())),
        }
    }

    #[tool(
        name = "hadron_forge_list_dir",
        description = "List a directory's entries (name, dir/file), jailed to the worktree"
    )]
    pub async fn list_dir(&self, Parameters(args): Parameters<ListDirArgs>) -> Json<ToolResponse> {
        match inspect::list_dir(&self.root, args.path.as_deref().unwrap_or("")) {
            Ok(entries) => Json(ToolResponse::success(Some(format_dir_entries(entries)))),
            Err(e) => Json(ToolResponse::error(e.to_string())),
        }
    }

    #[tool(
        name = "hadron_forge_grep",
        description = "Search file contents recursively from a path (default: worktree root). Supports bounded regex (1 MiB limit), case_insensitive, include_glob, context_lines (default 0, max 10), and max_matches (default 200, max 2000). Skips .hadron/ unless path explicitly targets it."
    )]
    pub async fn grep(&self, Parameters(args): Parameters<GrepArgs>) -> Json<ToolResponse> {
        let opts = GrepOptions {
            max_matches: args.max_matches.unwrap_or(inspect::DEFAULT_GREP_MAX_MATCHES),
            regex: args.regex.unwrap_or(false),
            case_insensitive: args.case_insensitive.unwrap_or(false),
            include_glob: args.include_glob,
            context_lines: args.context_lines.unwrap_or(0),
        };
        match inspect::grep_with_options(&self.root, &args.pattern, args.path.as_deref(), &opts) {
            Ok(report) => Json(ToolResponse::success(Some(format_grep_report(report)))),
            Err(e) => Json(ToolResponse::error(e.to_string())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn tool_handlers_operate_on_jailed_root() {
        let dir = tempfile::tempdir().unwrap();
        let server = ForgeMcpServer::new(dir.path());
        std::fs::write(dir.path().join("f.txt"), "one\ntwo\nneedle\n").unwrap();
        std::fs::create_dir(dir.path().join("sub")).unwrap();

        let res = server
            .read_file(Parameters(ReadFileArgs { path: "f.txt".into(), offset: None, limit: None, line_numbers: None }))
            .await;
        assert!(res.0.ok);
        assert!(res.0.blocks.unwrap().contains("needle"));

        let res = server
            .read_file(Parameters(ReadFileArgs { path: "f.txt".into(), offset: Some(2), limit: Some(2), line_numbers: Some(true) }))
            .await;
        assert!(res.0.ok);
        assert_eq!(res.0.blocks.as_deref(), Some("lines 2-3 of 3\n2: two\n3: needle"));

        let res = server.list_dir(Parameters(ListDirArgs { path: None })).await;
        assert!(res.0.ok);
        let listing = res.0.blocks.unwrap();
        assert!(listing.contains("f.txt"));
        assert!(listing.contains("sub/"));

        let res = server
            .grep(Parameters(GrepArgs {
                pattern: "needle".into(),
                path: None,
                max_matches: None,
                regex: None,
                case_insensitive: None,
                include_glob: None,
                context_lines: None,
            }))
            .await;
        assert!(res.0.ok);
        assert!(res.0.blocks.unwrap().contains("f.txt:3:"));
    }

    #[tokio::test]
    async fn grep_tool_supports_options_truncation_and_hadron_opt_in() {
        let dir = tempfile::tempdir().unwrap();
        let server = ForgeMcpServer::new(dir.path());
        std::fs::write(dir.path().join("a.rs"), "Needle 1\nneedle 2\n").unwrap();
        std::fs::create_dir_all(dir.path().join(".hadron")).unwrap();
        std::fs::write(dir.path().join(".hadron/secret.md"), "needle inside hadron\n").unwrap();

        let res = server
            .grep(Parameters(GrepArgs {
                pattern: r"needle\s+\d+".into(),
                path: None,
                max_matches: Some(1),
                regex: Some(true),
                case_insensitive: Some(true),
                include_glob: Some("*.rs".into()),
                context_lines: Some(1),
            }))
            .await;
        assert!(res.0.ok);
        let body = res.0.blocks.unwrap();
        assert!(body.contains("a.rs:1: Needle 1"), "{body}");
        assert!(body.contains("a.rs-2- needle 2"), "{body}");
        assert!(body.contains("[truncated at 1 matches"), "{body}");

        let opted = server
            .grep(Parameters(GrepArgs {
                pattern: "inside hadron".into(),
                path: Some(".hadron".into()),
                max_matches: None,
                regex: None,
                case_insensitive: None,
                include_glob: None,
                context_lines: None,
            }))
            .await;
        assert!(opted.0.ok);
        assert!(opted.0.blocks.unwrap().contains(".hadron/secret.md:1:"));
    }

    #[tokio::test]
    async fn reading_a_nucleus_note_records_usage_but_other_notes_dirs_do_not() {
        let dir = tempfile::tempdir().unwrap();
        let nucleus = dir.path().join(".hadron").join("nucleus");
        std::fs::create_dir_all(nucleus.join("notes")).unwrap();
        std::fs::create_dir_all(dir.path().join("docs/notes")).unwrap();
        std::fs::write(nucleus.join("notes/real.md"), "fact\n").unwrap();
        std::fs::write(dir.path().join("docs/notes/decoy.md"), "not a lesson\n").unwrap();
        let server = ForgeMcpServer::with_nucleus(dir.path(), nucleus.as_path());

        for path in [".hadron/nucleus/notes/real.md", "docs/notes/decoy.md"] {
            let res = server
                .read_file(Parameters(ReadFileArgs { path: path.into(), offset: None, limit: None, line_numbers: None }))
                .await;
            assert!(res.0.ok, "{path}: {:?}", res.0.reason);
        }
        let ledger = hadron_lattice::nucleus_usage::load_usage_ledger(&nucleus).unwrap();
        assert_eq!(ledger.notes.get("real").map(|e| e.opens), Some(1));
        assert!(!ledger.notes.contains_key("decoy"));
    }

    #[tokio::test]
    async fn reading_absolute_nucleus_note_path_records_usage_telemetry() {
        let dir = tempfile::tempdir().unwrap();
        let wt = dir.path().join(".hadron").join("trees").join("acp-agy");
        let nucleus = dir.path().join(".hadron").join("nucleus");
        std::fs::create_dir_all(&wt).unwrap();
        std::fs::create_dir_all(nucleus.join("notes")).unwrap();
        std::fs::write(nucleus.join("notes/abs-lesson.md"), "shared fact\n").unwrap();
        std::fs::write(nucleus.join("notes/dotted-lesson.md"), "dotted fact\n").unwrap();

        let ext = hadron_forge::file::ExternalRoot::new(
            &nucleus,
            hadron_forge::file::ExternalAccess::ReadOnly,
        )
        .unwrap();
        let server = ForgeMcpServer::with_nucleus(&wt, &nucleus).allowing_external([ext]);

        let abs_note = nucleus.join("notes").join("abs-lesson.md");
        let res = server
            .read_file(Parameters(ReadFileArgs {
                path: abs_note.to_string_lossy().into_owned(),
                offset: None,
                limit: None,
                line_numbers: None,
            }))
            .await;
        assert!(res.0.ok, "absolute nucleus read failed: {:?}", res.0.reason);

        let dotted_note = nucleus.join("notes").join(".").join("dotted-lesson.md");
        let res2 = server
            .read_file(Parameters(ReadFileArgs {
                path: dotted_note.to_string_lossy().into_owned(),
                offset: None,
                limit: None,
                line_numbers: None,
            }))
            .await;
        assert!(res2.0.ok, "dotted nucleus read failed: {:?}", res2.0.reason);

        let ledger = hadron_lattice::nucleus_usage::load_usage_ledger(&nucleus).unwrap();
        assert_eq!(ledger.notes.get("abs-lesson").map(|e| e.opens), Some(1));
        assert_eq!(ledger.notes.get("dotted-lesson").map(|e| e.opens), Some(1));
    }

    #[tokio::test]
    async fn tool_handlers_refuse_a_path_escape() {
        let dir = tempfile::tempdir().unwrap();
        let server = ForgeMcpServer::new(dir.path());

        let res = server
            .read_file(Parameters(ReadFileArgs { path: "../evil.txt".into(), offset: None, limit: None, line_numbers: None }))
            .await;
        assert!(!res.0.ok);
        assert!(res.0.reason.unwrap().contains("escapes root"));
    }
}
