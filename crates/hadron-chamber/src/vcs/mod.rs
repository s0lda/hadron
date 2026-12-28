//! The chamber's read-only view of git.
//!
//! Deliberately NOT `hadron_gluon::snapshot`. That module lives in the engine crate,
//! which links bundled SQLite, the tokio runtime, the file watcher and the CLI process
//! adapters — none of which the UI has any business carrying just to read a diff. The
//! chamber renders the field; it does not drive the swarm, so it must not depend on the
//! crate that does. Shelling out to git is the whole implementation.

use std::path::Path;

/// The project root that owns a field path — one rule, defined in the lattice.
pub use hadron_lattice::repo_root_of;
pub use hadron_lattice::sys::paths::strip_unc_prefix;

mod branches;
mod diff;
mod github;
mod graph;

pub use branches::{
    BranchInfo, PruneMode, WorktreeFileCollision, WorktreeInfo, abandon_branch, branch_fingerprint,
    checkout_branch, compute_worktree_collisions, fetch_remotes, list_branches,
    list_remote_branches, list_worktrees, parse_branches, parse_prune_args, parse_remote_branches,
    parse_worktrees, prune_worktrees_and_branches, quark_branch_to_abandon,
    revert_last_landed_commit, unabandon_branch, worktree_display_label,
};
pub use diff::{
    DiffLine, FileDiff, Hunk, branch_diff, clear_unmerged_commit_cache, commit_diff,
    commit_message, commits_ahead, is_commit_merged, parse_diff, show_file_at_ref, working_diff,
    worktree_diff,
};
pub use github::{
    GitHubIssueDetail, GitHubIssueInfo, GitHubPrInfo, GitHubPrReviewContext,
    GitHubSecurityAlertInfo, GitHubWorkflowRunInfo, RemoteTrackingInfo,
    close_github_security_alert, fetch_github_actions, fetch_github_issue_detail,
    fetch_github_issues, fetch_github_pr_review_context, fetch_github_prs,
    fetch_github_security_alerts, format_issue_dispatch_prompt, format_pr_review_dispatch_prompt,
    format_security_alerts_remediation_message, get_remote_tracking_info, parse_ahead_behind,
    parse_code_scanning_alerts_json, parse_dependabot_alerts_json_for_repo,
    parse_github_actions_json, parse_github_issue_detail_json, parse_github_issues_json,
    parse_github_pr_review_context_json, parse_github_prs_json, parse_repo_slug_from_url,
    remediated_dependabot_alert_numbers,
};
#[cfg(test)]
use github::parse_dependabot_alerts_json;
#[cfg(feature = "gui")]
pub(crate) use github::truncate_utf8_bytes;
pub use graph::{
    GUTTER_WINDOW, GraphDisplayRow, GraphGutter, GraphQuery, GraphRow, GraphScope, LaneSeg,
    RefDecoration, RefKind, build_commit_graph_args, commit_graph_scoped, layout_graph_rows,
    own_lanes, parse_graph, parse_rail_lanes,
};

const GIT_QUERY_DEADLINE: std::time::Duration = std::time::Duration::from_secs(30);

fn run_git_cmd_bounded(
    mut cmd: std::process::Command,
    label: &str,
) -> Option<hadron_forge::exec::BoundedOutput> {
    cmd.stdin(std::process::Stdio::null());
    let out = hadron_forge::exec::run_bounded(cmd, GIT_QUERY_DEADLINE, label).ok()?;
    if out.timed_out {
        return None;
    }
    Some(out)
}

fn run_git_raw_stdout_bounded(repo_root: &Path, args: &[&str]) -> Option<String> {
    let mut cmd = hadron_lattice::wsl::git_command(repo_root);
    cmd.args(args);
    let label = format!("git {}", args.first().copied().unwrap_or(""));
    let out = run_git_cmd_bounded(cmd, &label)?;
    if !out.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn run_git_stdout_bounded(repo_root: &Path, args: &[&str]) -> Option<String> {
    run_git_raw_stdout_bounded(repo_root, args)
        .map(|raw| hadron_lattice::wsl::strip_wsl_noise(&raw))
}

fn run_git_ok_bounded(repo_root: &Path, args: &[&str]) -> bool {
    let mut cmd = hadron_lattice::wsl::git_command(repo_root);
    cmd.args(args);
    let label = format!("git {}", args.first().copied().unwrap_or(""));
    run_git_cmd_bounded(cmd, &label).is_some_and(|o| o.success())
}

const FETCH_REMOTES_DEADLINE: std::time::Duration = std::time::Duration::from_secs(45);
const GH_COMMAND_DEADLINE: std::time::Duration = std::time::Duration::from_secs(30);

fn interpret_bounded_vcs_output(
    out: &hadron_forge::exec::BoundedOutput,
    default_fail_msg: &str,
) -> Result<String, String> {
    if out.timed_out || !out.success() {
        let stderr = hadron_lattice::wsl::strip_wsl_noise(&out.stderr_lossy())
            .trim()
            .to_string();
        return Err(if stderr.is_empty() {
            default_fail_msg.to_string()
        } else {
            stderr
        });
    }
    Ok(hadron_lattice::wsl::strip_wsl_noise(
        &String::from_utf8_lossy(&out.stdout),
    ))
}

fn run_vcs_bounded(
    mut cmd: std::process::Command,
    deadline: std::time::Duration,
    label: &str,
    invoke_err_prefix: &str,
    default_fail_msg: &str,
) -> Result<String, String> {
    cmd.stdin(std::process::Stdio::null());
    let out = hadron_forge::exec::run_bounded(cmd, deadline, label)
        .map_err(|e| format!("{invoke_err_prefix}: {e}"))?;
    interpret_bounded_vcs_output(&out, default_fail_msg)
}

fn run_gh_bounded(
    repo_root: &Path,
    args: &[&str],
    label: &str,
    default_fail_msg: &str,
) -> Result<String, String> {
    let mut cmd = hadron_lattice::wsl::wsl_aware_command(repo_root, "gh");
    cmd.env("GH_PROMPT_DISABLED", "1").args(args);
    run_vcs_bounded(
        cmd,
        GH_COMMAND_DEADLINE,
        label,
        "GitHub CLI (`gh`) execution failed",
        default_fail_msg,
    )
}

/// Run a git subcommand in `repo_root`, returning stdout (empty on any failure —
/// callers treat "nothing" the same as "git couldn't answer", never an error to
/// surface, matching [`get_git_statuses`]'s existing best-effort convention).
fn run_git(repo_root: &Path, args: &[&str]) -> String {
    run_git_stdout_bounded(repo_root, args).unwrap_or_default()
}

pub(crate) fn parse_git_statuses(porcelain: &str) -> std::collections::HashMap<String, GitStatus> {
    let mut statuses = std::collections::HashMap::new();
    for line in porcelain.lines() {
        if line.len() < 4 || line.as_bytes().get(2) != Some(&b' ') {
            continue;
        }
        let (Some(code), Some(path_part)) = (line.get(0..2), line.get(3..)) else {
            continue;
        };
        let path = if code.starts_with('R') {
            if let Some((_, dest)) = path_part.split_once(" -> ") {
                dest
            } else {
                path_part
            }
        } else {
            path_part
        };
        let path = path.trim_matches('"').to_string();
        if path.is_empty() {
            continue;
        }

        let status = if code.contains('D') {
            GitStatus::Deleted
        } else if code.contains('A') || code.contains('?') {
            GitStatus::Added
        } else if code.contains('M') || code.contains('R') || code.contains('T') {
            GitStatus::Modified
        } else {
            continue;
        };
        statuses.insert(path, status);
    }
    statuses
}

pub fn get_git_statuses(repo_root: &Path) -> std::collections::HashMap<String, GitStatus> {
    if let Some(cleaned) = run_git_stdout_bounded(repo_root, &["status", "--porcelain"]) {
        parse_git_statuses(&cleaned)
    } else {
        std::collections::HashMap::new()
    }
}

/// Formats a repository root path for display in the UI (e.g. `~/dev/project/`),
/// normalizing WSL UNC paths (`\\wsl.localhost\<distro>\home\<user>\...`) and
/// Windows backslashes to forward slashes with a trailing `/`.
pub fn format_repo_root_display(root: &Path, home_override: Option<&str>) -> String {
    if let Some((_distro, linux_path)) = hadron_lattice::wsl::parse_wsl_unc_path(root) {
        let clean = linux_path.to_string_lossy().replace('\\', "/");
        let clean_trimmed = clean.trim_end_matches('/');
        let formatted = if let Some(rest) = clean_trimmed.strip_prefix("/home/") {
            if let Some((_user, after_user)) = rest.split_once('/') {
                if after_user.is_empty() {
                    "~".to_string()
                } else {
                    format!("~/{after_user}")
                }
            } else {
                "~".to_string()
            }
        } else if clean_trimmed == "/root" {
            "~".to_string()
        } else if let Some(after_root) = clean_trimmed.strip_prefix("/root/") {
            if after_root.is_empty() {
                "~".to_string()
            } else {
                format!("~/{after_root}")
            }
        } else if clean_trimmed.is_empty() {
            "/".to_string()
        } else {
            clean_trimmed.to_string()
        };
        return if formatted.ends_with('/') {
            formatted
        } else {
            format!("{formatted}/")
        };
    }

    let abs_str = strip_unc_prefix(&root.to_string_lossy()).replace('\\', "/");
    let path_str = if let Some(home) = home_override {
        let home_clean = strip_unc_prefix(home).replace('\\', "/");
        let home_trimmed = home_clean.trim_end_matches('/');
        if !home_trimmed.is_empty() && abs_str.trim_end_matches('/') == home_trimmed {
            "~".to_string()
        } else if !home_trimmed.is_empty()
            && abs_str.starts_with(home_trimmed)
            && abs_str.as_bytes().get(home_trimmed.len()) == Some(&b'/')
        {
            let rel = abs_str[home_trimmed.len() + 1..].trim_end_matches('/');
            if rel.is_empty() {
                "~".to_string()
            } else {
                format!("~/{rel}")
            }
        } else {
            abs_str
        }
    } else {
        abs_str
    };

    if path_str.ends_with('/') {
        path_str
    } else {
        format!("{path_str}/")
    }
}

/// Formats the repository working directory for display in the UI (e.g. `~/dev/project/`).
pub fn format_working_dir(field_path: &Path) -> String {
    let abs_path = if let Some((distro, linux_path)) = hadron_lattice::wsl::parse_wsl_unc_path(field_path) {
        let linux_root = repo_root_of(&linux_path);
        hadron_lattice::wsl::format_wsl_unc_path(&distro, linux_root)
    } else {
        let root = repo_root_of(field_path);
        root.canonicalize()
            .unwrap_or_else(|_| std::env::current_dir().unwrap_or_else(|_| root.to_path_buf()))
    };
    let home_var = hadron_lattice::user_home_dir().map(|p| p.to_string_lossy().into_owned());
    format_repo_root_display(&abs_path, home_var.as_deref())
}


#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GitStatus {
    Modified,
    Added,
    Deleted,
}

/// True if the given directory is inside a valid git working tree.
pub fn is_git_repo(repo_root: &Path) -> bool {
    if repo_root.join(".git").exists() {
        return true;
    }
    run_git_stdout_bounded(repo_root, &["rev-parse", "--is-inside-work-tree"])
        .is_some_and(|s| s.trim() == "true")
}

/// True if HEAD points to a valid commit (repository has at least one commit).
pub fn has_commits(repo_root: &Path) -> bool {
    run_git_ok_bounded(repo_root, &["rev-parse", "--verify", "HEAD"])
}

/// Initialize a git repository in `repo_root` if not already initialized, seed a `.gitignore`,
/// and ensure an initial commit exists on `main`.
pub fn init_repository(repo_root: &Path) -> anyhow::Result<String> {
    if !repo_root.exists() {
        std::fs::create_dir_all(repo_root)?;
    }

    let is_repo = is_git_repo(repo_root);
    if !is_repo {
        let init_ok = run_git_ok_bounded(repo_root, &["init", "-b", "main"])
            || run_git_ok_bounded(repo_root, &["init"]);
        if !init_ok {
            anyhow::bail!("`git init` failed in {}", repo_root.display());
        }
    }

    // Ensure .gitignore exists with .hadron/trees/ and .hadron/gluon.lock
    const MAX_GITIGNORE_BYTES: usize = 1024 * 1024;
    let gitignore_path = repo_root.join(".gitignore");
    match hadron_lattice::json_store::read_bounded_utf8(&gitignore_path, MAX_GITIGNORE_BYTES) {
        Ok(existing) => {
            let mut to_append = Vec::new();
            if !existing.contains(".hadron/trees") {
                to_append.push(".hadron/trees/");
            }
            if !existing.contains(".hadron/gluon.lock") {
                to_append.push(".hadron/gluon.lock");
            }
            if !to_append.is_empty() {
                let mut updated = existing;
                if !updated.ends_with('\n') && !updated.is_empty() {
                    updated.push('\n');
                }
                for item in to_append {
                    updated.push_str(item);
                    updated.push('\n');
                }
                hadron_lattice::json_store::write_text_atomic(&gitignore_path, &updated)
                    .map_err(anyhow::Error::msg)?;
            }
        }
        Err(e) if e.is_not_found() => {
            let content =
                "# Hadron worktrees and daemon runtime lock\n.hadron/trees/\n.hadron/gluon.lock\n";
            hadron_lattice::json_store::write_text_atomic(&gitignore_path, content)
                .map_err(anyhow::Error::msg)?;
        }
        Err(e) => return Err(e.into_io_error().into()),
    }

    if !has_commits(repo_root) {
        let _ = run_git_ok_bounded(repo_root, &["checkout", "-B", "main"]);
        let _ = run_git_ok_bounded(repo_root, &["add", ".gitignore"]);

        let mut commit_cmd = hadron_lattice::wsl::git_command(repo_root);
        commit_cmd
            .env("GIT_AUTHOR_NAME", "hadron")
            .env("GIT_AUTHOR_EMAIL", "hadron@localhost")
            .env("GIT_COMMITTER_NAME", "hadron")
            .env("GIT_COMMITTER_EMAIL", "hadron@localhost")
            .args(["commit", "-m", "chore: initialize repository for Hadron"]);
        let commit_ok = run_git_cmd_bounded(commit_cmd, "git commit").is_some_and(|o| o.success());

        if !commit_ok {
            let mut empty_cmd = hadron_lattice::wsl::git_command(repo_root);
            empty_cmd
                .env("GIT_AUTHOR_NAME", "hadron")
                .env("GIT_AUTHOR_EMAIL", "hadron@localhost")
                .env("GIT_COMMITTER_NAME", "hadron")
                .env("GIT_COMMITTER_EMAIL", "hadron@localhost")
                .args(["commit", "--allow-empty", "-m", "chore: initialize repository for Hadron"]);
            let _ = run_git_cmd_bounded(empty_cmd, "git commit --allow-empty");
        }
        Ok("Initialized Git repository on branch `main` with `.gitignore` and initial commit.".to_string())
    } else if !is_repo {
        Ok("Initialized Git repository on branch `main` with `.gitignore`.".to_string())
    } else {
        Ok("Git repository is already initialized.".to_string())
    }
}

#[cfg(test)]
mod tests;
