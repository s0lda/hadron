//! The **git** family: read-only history and diff queries against the worktree.

use super::{ForgeMcpServer, ToolResponse};
use hadron_forge::git::{self, CommitEntry, DiffScope};
use rmcp::handler::server::wrapper::{Json, Parameters};
use rmcp::schemars::JsonSchema;
use rmcp::{tool, tool_router};
use serde::Deserialize;

#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct GitDiffArgs {
    /// Optional single path filter (supported only with `working_tree` scope).
    pub path: Option<String>,
    /// Diff scope: `working_tree` (default), `staged`, `head`, `branch`, `range`, or `commit`.
    #[serde(default)]
    pub scope: Option<String>,
    /// Base git ref for `branch` / `range` scopes (e.g. `main`).
    #[serde(default)]
    pub base: Option<String>,
    /// Head/target git ref for `range` (default `HEAD`) or `head`/`commit` scopes (default `HEAD`).
    #[serde(default)]
    pub head: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct GitLogArgs {
    pub path: Option<String>,
    pub limit: Option<usize>,
}

fn format_log(entries: Vec<CommitEntry>) -> String {
    if entries.is_empty() {
        return "no commits".to_string();
    }
    entries
        .into_iter()
        .map(|c| format!("{} {} {} {}", &c.hash[..c.hash.len().min(12)], c.date, c.author, c.subject))
        .collect::<Vec<_>>()
        .join("\n")
}

#[tool_router(router = git_router, vis = "pub(super)")]
impl ForgeMcpServer {
    #[tool(
        name = "hadron_forge_git_diff",
        description = "Diff changes in the worktree via DiffScope: `working_tree` (default, supports optional `path`), `staged`, `head`/`commit` (optional `head` rev, default `HEAD`), `branch` (requires `base`), or `range` (requires `base`, optional `head` default `HEAD`)."
    )]
    pub async fn git_diff(&self, Parameters(args): Parameters<GitDiffArgs>) -> Json<ToolResponse> {
        let scope_name = args
            .scope
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("working_tree");
        if scope_name != "working_tree" && args.path.is_some() {
            return Json(ToolResponse::error(format!(
                "`path` filter is only supported for scope `working_tree`, not `{scope_name}`"
            )));
        }
        let result = match scope_name {
            "working_tree" if args.path.is_some() => {
                git::git_diff(&self.root, args.path.as_deref()).map_err(|e| e.to_string())
            }
            "working_tree" => {
                git::collect_scoped_diff(self.root.path(), &DiffScope::WorkingTree)
                    .map_err(|e| e.to_string())
            }
            "staged" => git::collect_scoped_diff(self.root.path(), &DiffScope::Staged)
                .map_err(|e| e.to_string()),
            "head" | "commit" => {
                let rev = args
                    .head
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("HEAD")
                    .to_string();
                git::collect_scoped_diff(self.root.path(), &DiffScope::Commit { rev })
                    .map_err(|e| e.to_string())
            }
            "branch" => match args.base.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                Some(base) => git::collect_scoped_diff(
                    self.root.path(),
                    &DiffScope::Branch {
                        base: base.to_string(),
                    },
                )
                .map_err(|e| e.to_string()),
                None => Err("scope `branch` requires `base`".to_string()),
            },
            "range" => match args.base.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                Some(base) => {
                    let head = args
                        .head
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .unwrap_or("HEAD")
                        .to_string();
                    git::collect_scoped_diff(
                        self.root.path(),
                        &DiffScope::Range {
                            base: base.to_string(),
                            head,
                        },
                    )
                    .map_err(|e| e.to_string())
                }
                None => Err("scope `range` requires `base`".to_string()),
            },
            other => Err(format!(
                "unknown diff scope `{other}` — expected `working_tree`, `staged`, `head`, `branch`, `range`, or `commit`"
            )),
        };
        match result {
            Ok(diff) if diff.trim().is_empty() => {
                Json(ToolResponse::success(Some("no changes".to_string())))
            }
            Ok(diff) => Json(ToolResponse::success(Some(diff))),
            Err(e) => Json(ToolResponse::error(e)),
        }
    }

    #[tool(
        name = "hadron_forge_git_log",
        description = "Recent commits touching a path (or the whole tree), newest first: hash, date, author, subject"
    )]
    pub async fn git_log(&self, Parameters(args): Parameters<GitLogArgs>) -> Json<ToolResponse> {
        match git::git_log(&self.root, args.path.as_deref(), args.limit) {
            Ok(entries) => Json(ToolResponse::success(Some(format_log(entries)))),
            Err(e) => Json(ToolResponse::error(e.to_string())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    fn fixture_repo() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let run = |args: &[&str]| {
            let status = Command::new("git")
                .args(args)
                .current_dir(dir.path())
                .status()
                .unwrap();
            assert!(status.success(), "git {args:?} failed");
        };
        run(&["init", "-q"]);
        run(&["config", "user.email", "test@example.com"]);
        run(&["config", "user.name", "Test"]);
        std::fs::write(dir.path().join("a.txt"), "one\n").unwrap();
        run(&["add", "a.txt"]);
        run(&["commit", "-q", "-m", "add a.txt"]);
        std::fs::write(dir.path().join("a.txt"), "one\ntwo\n").unwrap();
        dir
    }

    #[tokio::test]
    async fn git_diff_tool_returns_the_uncommitted_change() {
        let dir = fixture_repo();
        let server = ForgeMcpServer::new(dir.path());
        let res = server
            .git_diff(Parameters(GitDiffArgs { path: None, ..Default::default() }))
            .await;
        assert!(res.0.ok);
        assert!(res.0.blocks.unwrap().contains("+two"));
    }

    #[tokio::test]
    async fn git_diff_tool_supports_scoped_diffs_and_rejects_unsafe_refs() {
        let dir = fixture_repo();
        let run = |args: &[&str]| {
            let status = Command::new("git")
                .args(args)
                .current_dir(dir.path())
                .status()
                .unwrap();
            assert!(status.success(), "git {args:?} failed");
        };
        let server = ForgeMcpServer::new(dir.path());

        // Staged diff
        std::fs::write(dir.path().join("staged.txt"), "staged line\n").unwrap();
        run(&["add", "staged.txt"]);
        let staged = server
            .git_diff(Parameters(GitDiffArgs {
                scope: Some("staged".into()),
                ..Default::default()
            }))
            .await;
        assert!(staged.0.ok, "{:?}", staged.0.reason);
        assert!(staged.0.blocks.unwrap().contains("+staged line"));

        // Commit / head diff
        let head = server
            .git_diff(Parameters(GitDiffArgs {
                scope: Some("head".into()),
                ..Default::default()
            }))
            .await;
        assert!(head.0.ok, "{:?}", head.0.reason);
        assert!(head.0.blocks.unwrap().contains("+one"));

        // Range diff (missing base rejected; branch diff works)
        let missing_base = server
            .git_diff(Parameters(GitDiffArgs {
                scope: Some("range".into()),
                ..Default::default()
            }))
            .await;
        assert!(!missing_base.0.ok);
        assert!(missing_base.0.reason.unwrap_or_default().contains("requires `base`"));

        run(&["checkout", "-q", "-b", "feat"]);
        run(&["commit", "-q", "-m", "add staged"]);
        let range = server
            .git_diff(Parameters(GitDiffArgs {
                scope: Some("range".into()),
                base: Some("HEAD~1".into()),
                head: Some("HEAD".into()),
                ..Default::default()
            }))
            .await;
        assert!(range.0.ok, "{:?}", range.0.reason);
        assert!(range.0.blocks.unwrap().contains("+staged line"));

        // Unsafe leading-dash ref rejected
        let bad_ref = server
            .git_diff(Parameters(GitDiffArgs {
                scope: Some("range".into()),
                base: Some("--output=/tmp/evil".into()),
                head: Some("HEAD".into()),
                ..Default::default()
            }))
            .await;
        assert!(!bad_ref.0.ok);

        // Path filter rejected for non-working_tree scope
        let bad_path = server
            .git_diff(Parameters(GitDiffArgs {
                scope: Some("staged".into()),
                path: Some("a.txt".into()),
                ..Default::default()
            }))
            .await;
        assert!(!bad_path.0.ok);
    }

    #[tokio::test]
    async fn git_log_tool_returns_the_commit() {
        let dir = fixture_repo();
        let server = ForgeMcpServer::new(dir.path());
        let res = server
            .git_log(Parameters(GitLogArgs { path: None, limit: None }))
            .await;
        assert!(res.0.ok);
        assert!(res.0.blocks.unwrap().contains("add a.txt"));
    }

    #[tokio::test]
    async fn git_diff_tool_refuses_a_path_escaping_the_worktree() {
        let dir = fixture_repo();
        let server = ForgeMcpServer::new(dir.path());
        let res = server
            .git_diff(Parameters(GitDiffArgs {
                path: Some("../../etc/passwd".to_string()),
                ..Default::default()
            }))
            .await;
        assert!(!res.0.ok);
        assert!(res.0.reason.unwrap().contains("outside the worktree"));
    }
}
