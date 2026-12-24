//! Remote tracking metadata, GitHub CLI (`gh`) queries, and security-alert reconciliation.

use std::path::Path;

use super::{GH_COMMAND_DEADLINE, run_gh_bounded, run_git, run_vcs_bounded};

/// Detailed tracking of the local repo against its remote upstream.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct RemoteTrackingInfo {
    pub remote_name: String,
    pub remote_url: String,
    pub repo_slug: Option<String>,
    pub current_branch: String,
    pub tracking_branch: Option<String>,
    pub ahead: usize,
    pub behind: usize,
    pub is_github: bool,
}

/// Metadata for an open GitHub issue.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct GitHubIssueInfo {
    pub number: u64,
    pub title: String,
    pub author: String,
    pub state: String,
    pub url: String,
    pub created_at: String,
}

/// Metadata for an open GitHub pull request.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct GitHubPrInfo {
    pub number: u64,
    pub title: String,
    pub author: String,
    pub state: String,
    pub url: String,
    pub head_branch: String,
}

/// Detailed view of a GitHub issue for one-click swarm dispatch.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct GitHubIssueDetail {
    pub number: u64,
    pub title: String,
    pub body: String,
    pub url: String,
    pub labels: Vec<String>,
}

/// Detailed view of a GitHub PR including review feedback and failing checks.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct GitHubPrReviewContext {
    pub number: u64,
    pub title: String,
    pub body: String,
    pub url: String,
    pub head_ref: String,
    pub review_comments: Vec<String>,
    pub failing_checks: Vec<String>,
}

/// Metadata for a GitHub Actions workflow run.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct GitHubWorkflowRunInfo {
    pub id: u64,
    pub title: String,
    pub workflow_name: String,
    pub head_branch: String,
    pub status: String,
    pub conclusion: Option<String>,
    pub event: String,
    pub url: String,
    pub created_at: String,
}

impl GitHubWorkflowRunInfo {
    /// Returns `true` when the workflow run concluded with a failure/cancelled/timed_out state.
    pub fn is_failed(&self) -> bool {
        matches!(
            self.conclusion.as_deref(),
            Some("failure" | "timed_out" | "startup_failure" | "action_required")
        )
    }

    /// Returns `true` when the workflow run is still queued or in progress.
    pub fn is_in_progress(&self) -> bool {
        !self.status.eq_ignore_ascii_case("completed")
    }
}

/// Metadata for an open GitHub security alert (CodeQL code scanning or Dependabot).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct GitHubSecurityAlertInfo {
    pub number: u64,
    /// `"CodeQL"` or `"Dependabot"`
    pub source: String,
    pub rule_id: String,
    pub severity: String,
    pub summary: String,
    pub location: Option<String>,
    pub state: String,
    pub url: String,
    pub created_at: String,
}

impl GitHubSecurityAlertInfo {
    /// Returns the `gh api --method PATCH` command to close/dismiss this alert on GitHub once fixed.
    pub fn close_gh_command(&self) -> String {
        if self.source.eq_ignore_ascii_case("Dependabot") {
            format!(
                "gh api --method PATCH repos/{{owner}}/{{repo}}/dependabot/alerts/{} -f state=dismissed -f dismissed_reason=fix_started -f dismissed_comment=\"Remediated in repository\"",
                self.number
            )
        } else {
            format!(
                "gh api --method PATCH repos/{{owner}}/{{repo}}/code-scanning/alerts/{} -f state=dismissed -f dismissed_reason=\"won't fix\" -f dismissed_comment=\"Remediated in repository\"",
                self.number
            )
        }
    }

    /// Formats an individual remediation prompt for this security alert.
    pub fn remediation_prompt(&self) -> String {
        let loc = self.location.as_deref().unwrap_or("repository");
        let close_cmd = self.close_gh_command();
        format!(
            "@orchestrator Remediate {} security alert #{} (`{}`: {}) at `{}` ({}). Once the fix is implemented and verified, close the alert on GitHub via `{}`.",
            self.source, self.number, self.rule_id, self.summary, loc, self.url, close_cmd
        )
    }

    /// Formats a bullet-item line for multi-alert remediation.
    pub fn remediation_item(&self) -> String {
        let loc = self.location.as_deref().unwrap_or("repository");
        let close_cmd = self.close_gh_command();
        format!(
            "- {} security alert #{} (`{}`: {}) at `{}` ({}) — close once fixed via `{}`",
            self.source, self.number, self.rule_id, self.summary, loc, self.url, close_cmd
        )
    }
}

/// Formats a single chat message dispatching remediation for all provided security alerts.
/// When given 1 alert, returns a direct single-line remediation prompt.
/// When given multiple alerts, packs them into a single structured list message.
pub fn format_security_alerts_remediation_message(alerts: &[GitHubSecurityAlertInfo]) -> String {
    match alerts.len() {
        0 => "@orchestrator Check and remediate open security alerts.".to_string(),
        1 => alerts[0].remediation_prompt(),
        n => {
            let mut msg = format!(
                "@orchestrator Remediate the following {n} security alerts and close each on GitHub once fixed:\n"
            );
            for alert in alerts {
                msg.push_str(&alert.remediation_item());
                msg.push('\n');
            }
            msg.trim_end().to_string()
        }
    }
}

/// Extracts repository slug (owner/repo) from an HTTP, SSH, or git remote URL.
pub fn parse_repo_slug_from_url(url: &str) -> Option<String> {
    let trimmed = url.trim();
    if trimmed.is_empty() {
        return None;
    }
    // Handle SSH format: git@github.com:owner/repo.git or user@host:owner/repo.git
    if let Some((_host, path)) = trimmed.split_once(':') {
        if !trimmed.contains("://") {
            let clean_path = path.trim_end_matches(".git").trim_start_matches('/');
            let parts: Vec<&str> = clean_path.split('/').filter(|s| !s.is_empty()).collect();
            if parts.len() >= 2 {
                return Some(format!("{}/{}", parts[parts.len() - 2], parts[parts.len() - 1]));
            }
        }
    }
    // Handle URL format: https://github.com/owner/repo.git or ssh://git@github.com/owner/repo.git
    if let Some(pos) = trimmed.find("://") {
        let after_scheme = &trimmed[pos + 3..];
        if let Some((_host, path)) = after_scheme.split_once('/') {
            let clean_path = path.trim_end_matches(".git").trim_start_matches('/');
            let parts: Vec<&str> = clean_path.split('/').filter(|s| !s.is_empty()).collect();
            if parts.len() >= 2 {
                return Some(format!("{}/{}", parts[parts.len() - 2], parts[parts.len() - 1]));
            }
        }
    }
    None
}

/// Parse ahead and behind numbers from `git rev-list --left-right --count A...B`.
pub fn parse_ahead_behind(output: &str) -> (usize, usize) {
    let parts: Vec<&str> = output.split_whitespace().collect();
    if parts.len() >= 2 {
        let ahead = parts[0].parse().unwrap_or(0);
        let behind = parts[1].parse().unwrap_or(0);
        (ahead, behind)
    } else {
        (0, 0)
    }
}

/// Query local git configuration and rev-list to get upstream tracking info for `repo_root`.
pub fn get_remote_tracking_info(repo_root: &Path) -> RemoteTrackingInfo {
    let mut remote_url = run_git(repo_root, &["remote", "get-url", "origin"]).trim().to_string();
    let mut remote_name = if remote_url.is_empty() {
        String::new()
    } else {
        "origin".to_string()
    };
    if remote_url.is_empty() {
        let remotes = run_git(repo_root, &["remote"]);
        if let Some(first) = remotes.lines().next() {
            let first = first.trim();
            if !first.is_empty() {
                remote_name = first.to_string();
                remote_url = run_git(repo_root, &["remote", "get-url", first]).trim().to_string();
            }
        }
    }

    let repo_slug = parse_repo_slug_from_url(&remote_url);
    let is_github = remote_url.contains("github.com");

    let current_branch = run_git(repo_root, &["rev-parse", "--abbrev-ref", "HEAD"]).trim().to_string();
    let mut tracking_branch = if remote_url.is_empty() {
        String::new()
    } else {
        run_git(repo_root, &["rev-parse", "--abbrev-ref", "@{u}"]).trim().to_string()
    };
    if !remote_url.is_empty() && (tracking_branch.is_empty() || tracking_branch.contains("@{u}")) {
        let candidate_main = format!("{remote_name}/main");
        let check_remote_main = run_git(repo_root, &["rev-parse", "--verify", &candidate_main]);
        if !check_remote_main.trim().is_empty() {
            tracking_branch = candidate_main;
        } else {
            let candidate_master = format!("{remote_name}/master");
            let check_remote_master = run_git(repo_root, &["rev-parse", "--verify", &candidate_master]);
            if !check_remote_master.trim().is_empty() {
                tracking_branch = candidate_master;
            } else {
                tracking_branch = String::new();
            }
        }
    }

    let (ahead, behind) =
        if !tracking_branch.is_empty() && hadron_gatekeeper::is_safe_git_ref(&tracking_branch) {
            let rev_list = run_git(
                repo_root,
                &["rev-list", "--left-right", "--count", &format!("HEAD...{tracking_branch}")],
            );
            parse_ahead_behind(&rev_list)
        } else {
            (0, 0)
        };

    RemoteTrackingInfo {
        remote_name,
        remote_url,
        repo_slug,
        current_branch,
        tracking_branch: if tracking_branch.is_empty() { None } else { Some(tracking_branch) },
        ahead,
        behind,
        is_github,
    }
}

/// Parse `gh issue list --json number,title,author,state,url,createdAt` JSON into [`GitHubIssueInfo`] rows.
pub fn parse_github_issues_json(bytes: &[u8]) -> Result<Vec<GitHubIssueInfo>, String> {
    #[derive(serde::Deserialize)]
    struct RawAuthor {
        login: Option<String>,
    }
    #[derive(serde::Deserialize)]
    struct RawIssue {
        number: u64,
        title: String,
        author: Option<RawAuthor>,
        state: Option<String>,
        url: Option<String>,
        #[serde(rename = "createdAt")]
        created_at: Option<String>,
    }

    let raw: Vec<RawIssue> = serde_json::from_slice(bytes)
        .map_err(|e| format!("Failed to parse gh output: {e}"))?;

    Ok(raw
        .into_iter()
        .map(|i| GitHubIssueInfo {
            number: i.number,
            title: i.title,
            author: i.author.and_then(|a| a.login).unwrap_or_else(|| "ghost".to_string()),
            state: i.state.unwrap_or_else(|| "OPEN".to_string()),
            url: i.url.unwrap_or_default(),
            created_at: i
                .created_at
                .map(|d| d.chars().take(10).collect())
                .unwrap_or_default(),
        })
        .collect())
}

/// Fetch open GitHub issues via the `gh` CLI in `repo_root`.
pub fn fetch_github_issues(repo_root: &Path) -> Result<Vec<GitHubIssueInfo>, String> {
    let cleaned = run_gh_bounded(
        repo_root,
        &[
            "issue",
            "list",
            "--limit",
            "25",
            "--json",
            "number,title,author,state,url,createdAt",
        ],
        "gh issue list",
        "gh returned non-zero exit status",
    )?;
    parse_github_issues_json(cleaned.as_bytes())
}

/// Parse `gh pr list --json number,title,author,state,url,headRefName` JSON into [`GitHubPrInfo`] rows.
pub fn parse_github_prs_json(bytes: &[u8]) -> Result<Vec<GitHubPrInfo>, String> {
    #[derive(serde::Deserialize)]
    struct RawAuthor {
        login: Option<String>,
    }
    #[derive(serde::Deserialize)]
    struct RawPr {
        number: u64,
        title: String,
        author: Option<RawAuthor>,
        state: Option<String>,
        url: Option<String>,
        #[serde(rename = "headRefName")]
        head_ref_name: Option<String>,
    }

    let raw: Vec<RawPr> = serde_json::from_slice(bytes)
        .map_err(|e| format!("Failed to parse gh output: {e}"))?;

    Ok(raw
        .into_iter()
        .map(|p| GitHubPrInfo {
            number: p.number,
            title: p.title,
            author: p.author.and_then(|a| a.login).unwrap_or_else(|| "ghost".to_string()),
            state: p.state.unwrap_or_else(|| "OPEN".to_string()),
            url: p.url.unwrap_or_default(),
            head_branch: p.head_ref_name.unwrap_or_default(),
        })
        .collect())
}

/// Fetch open GitHub pull requests via the `gh` CLI in `repo_root`.
pub fn fetch_github_prs(repo_root: &Path) -> Result<Vec<GitHubPrInfo>, String> {
    let cleaned = run_gh_bounded(
        repo_root,
        &[
            "pr",
            "list",
            "--limit",
            "25",
            "--json",
            "number,title,author,state,url,headRefName",
        ],
        "gh pr list",
        "gh returned non-zero exit status",
    )?;
    parse_github_prs_json(cleaned.as_bytes())
}

pub(crate) fn truncate_utf8_bytes(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        return s;
    }
    let mut idx = max_bytes;
    while idx > 0 && !s.is_char_boundary(idx) {
        idx -= 1;
    }
    &s[..idx]
}

/// Parse `gh issue view <num> --json number,title,body,url,labels` JSON into [`GitHubIssueDetail`].
pub fn parse_github_issue_detail_json(bytes: &[u8]) -> Result<GitHubIssueDetail, String> {
    #[derive(serde::Deserialize)]
    struct RawLabel {
        name: Option<String>,
    }
    #[derive(serde::Deserialize)]
    struct RawIssueDetail {
        number: u64,
        title: String,
        body: Option<String>,
        url: Option<String>,
        #[serde(default)]
        labels: Vec<RawLabel>,
    }

    let raw: RawIssueDetail = serde_json::from_slice(bytes)
        .map_err(|e| format!("Failed to parse gh issue view output: {e}"))?;

    Ok(GitHubIssueDetail {
        number: raw.number,
        title: raw.title,
        body: raw.body.unwrap_or_default(),
        url: raw.url.unwrap_or_default(),
        labels: raw
            .labels
            .into_iter()
            .filter_map(|l| l.name.filter(|n| !n.trim().is_empty()))
            .collect(),
    })
}

/// Fetch full GitHub issue details for `number` via `gh issue view`.
pub fn fetch_github_issue_detail(
    repo_root: &Path,
    number: u64,
) -> Result<GitHubIssueDetail, String> {
    let num_arg = number.to_string();
    let cleaned = run_gh_bounded(
        repo_root,
        &[
            "issue",
            "view",
            &num_arg,
            "--json",
            "number,title,body,url,labels",
        ],
        "gh issue view",
        &format!("gh issue view #{number} returned non-zero exit status"),
    )?;
    parse_github_issue_detail_json(cleaned.as_bytes())
}

/// Parse `gh pr view <num> --json number,title,body,url,headRefName,reviews,comments,statusCheckRollup` JSON.
pub fn parse_github_pr_review_context_json(
    bytes: &[u8],
) -> Result<GitHubPrReviewContext, String> {
    #[derive(serde::Deserialize)]
    struct RawAuthor {
        login: Option<String>,
    }
    #[derive(serde::Deserialize)]
    struct RawReview {
        author: Option<RawAuthor>,
        state: Option<String>,
        body: Option<String>,
    }
    #[derive(serde::Deserialize)]
    struct RawComment {
        author: Option<RawAuthor>,
        body: Option<String>,
    }
    #[derive(serde::Deserialize)]
    struct RawCheck {
        name: Option<String>,
        context: Option<String>,
        state: Option<String>,
        conclusion: Option<String>,
        #[serde(rename = "detailsUrl")]
        details_url: Option<String>,
    }
    #[derive(serde::Deserialize)]
    struct RawPrDetail {
        number: u64,
        title: String,
        body: Option<String>,
        url: Option<String>,
        #[serde(rename = "headRefName")]
        head_ref_name: Option<String>,
        #[serde(default)]
        reviews: Vec<RawReview>,
        #[serde(default)]
        comments: Vec<RawComment>,
        #[serde(rename = "statusCheckRollup", default)]
        status_check_rollup: Vec<RawCheck>,
    }

    let raw: RawPrDetail = serde_json::from_slice(bytes)
        .map_err(|e| format!("Failed to parse gh pr view output: {e}"))?;

    let mut review_comments = Vec::new();
    for rev in raw.reviews {
        let author = rev
            .author
            .and_then(|a| a.login)
            .unwrap_or_else(|| "reviewer".to_string());
        let state = rev.state.unwrap_or_default();
        let body = rev.body.unwrap_or_default();
        let body_trimmed = body.trim();
        if !body_trimmed.is_empty() || state.eq_ignore_ascii_case("CHANGES_REQUESTED") {
            let excerpt = truncate_utf8_bytes(body_trimmed, 300);
            if state.is_empty() {
                review_comments.push(format!("@{author}: {excerpt}"));
            } else if excerpt.is_empty() {
                review_comments.push(format!("@{author} ({state})"));
            } else {
                review_comments.push(format!("@{author} ({state}): {excerpt}"));
            }
        }
    }
    for comment in raw.comments {
        let author = comment
            .author
            .and_then(|a| a.login)
            .unwrap_or_else(|| "commenter".to_string());
        let body = comment.body.unwrap_or_default();
        let body_trimmed = body.trim();
        if !body_trimmed.is_empty() {
            let excerpt = truncate_utf8_bytes(body_trimmed, 300);
            review_comments.push(format!("@{author}: {excerpt}"));
        }
    }
    if review_comments.len() > 10 {
        let start = review_comments.len() - 10;
        review_comments.drain(..start);
    }

    let mut failing_checks = Vec::new();
    for chk in raw.status_check_rollup {
        let outcome = chk
            .conclusion
            .as_deref()
            .filter(|s| !s.is_empty())
            .or(chk.state.as_deref())
            .unwrap_or_default();
        let is_fail = matches!(
            outcome.to_ascii_uppercase().as_str(),
            "FAILURE" | "TIMED_OUT" | "ACTION_REQUIRED" | "ERROR" | "STARTUP_FAILURE"
        );
        if is_fail {
            let name = chk
                .name
                .or(chk.context)
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| "unnamed-check".to_string());
            let detail = match chk.details_url.filter(|u| !u.is_empty()) {
                Some(url) => format!("{name} ({outcome}) — {url}"),
                None => format!("{name} ({outcome})"),
            };
            failing_checks.push(detail);
        }
    }

    Ok(GitHubPrReviewContext {
        number: raw.number,
        title: raw.title,
        body: raw.body.unwrap_or_default(),
        url: raw.url.unwrap_or_default(),
        head_ref: raw.head_ref_name.unwrap_or_default(),
        review_comments,
        failing_checks,
    })
}

/// Fetch PR review feedback and failing checks for `number` via `gh pr view`.
pub fn fetch_github_pr_review_context(
    repo_root: &Path,
    number: u64,
) -> Result<GitHubPrReviewContext, String> {
    let num_arg = number.to_string();
    let cleaned = run_gh_bounded(
        repo_root,
        &[
            "pr",
            "view",
            &num_arg,
            "--json",
            "number,title,body,url,headRefName,reviews,comments,statusCheckRollup",
        ],
        "gh pr view",
        &format!("gh pr view #{number} returned non-zero exit status"),
    )?;
    parse_github_pr_review_context_json(cleaned.as_bytes())
}

/// Format a structured `@orchestrator` dispatch message for a GitHub issue.
pub fn format_issue_dispatch_prompt(detail: &GitHubIssueDetail) -> String {
    let mut msg = format!(
        "@orchestrator Implement GitHub issue #{}: {}",
        detail.number,
        detail.title.trim()
    );
    if !detail.url.trim().is_empty() {
        msg.push_str(&format!(" ({})", detail.url.trim()));
    }
    if !detail.labels.is_empty() {
        msg.push_str(&format!("\nLabels: {}", detail.labels.join(", ")));
    }
    let body = detail.body.trim();
    if !body.is_empty() {
        let bounded = truncate_utf8_bytes(body, 2000);
        msg.push_str("\n\nIssue description:\n");
        msg.push_str(bounded);
        if bounded.len() < body.len() {
            msg.push_str("\n…");
        }
    }
    msg
}

/// Format a structured `@orchestrator` remediation message for a GitHub PR's review feedback & checks.
pub fn format_pr_review_dispatch_prompt(ctx: &GitHubPrReviewContext) -> String {
    let branch_note = if ctx.head_ref.trim().is_empty() {
        String::new()
    } else {
        format!(" on branch `{}`", ctx.head_ref.trim())
    };
    let mut msg = format!(
        "@orchestrator Fix review feedback and failing checks for PR #{}{branch_note}: {}",
        ctx.number,
        ctx.title.trim()
    );
    if !ctx.url.trim().is_empty() {
        msg.push_str(&format!(" ({})", ctx.url.trim()));
    }
    if !ctx.failing_checks.is_empty() {
        msg.push_str("\n\nFailing checks:");
        for chk in &ctx.failing_checks {
            msg.push_str(&format!("\n- {chk}"));
        }
    }
    if !ctx.review_comments.is_empty() {
        msg.push_str("\n\nReview comments:");
        for c in &ctx.review_comments {
            msg.push_str(&format!("\n- {c}"));
        }
    }
    let body = ctx.body.trim();
    if !body.is_empty() && ctx.failing_checks.is_empty() && ctx.review_comments.is_empty() {
        let bounded = truncate_utf8_bytes(body, 1200);
        msg.push_str("\n\nPR summary:\n");
        msg.push_str(bounded);
        if bounded.len() < body.len() {
            msg.push_str("\n…");
        }
    }
    msg
}

/// Parse `gh run list --json ...` output into [`GitHubWorkflowRunInfo`] rows.
pub fn parse_github_actions_json(bytes: &[u8]) -> Result<Vec<GitHubWorkflowRunInfo>, String> {
    #[derive(serde::Deserialize)]
    struct RawRun {
        #[serde(rename = "databaseId", default)]
        database_id: u64,
        #[serde(rename = "displayTitle", default)]
        display_title: String,
        #[serde(default)]
        name: String,
        #[serde(rename = "workflowName", default)]
        workflow_name: String,
        #[serde(rename = "headBranch", default)]
        head_branch: String,
        #[serde(default)]
        status: String,
        conclusion: Option<String>,
        #[serde(default)]
        event: String,
        #[serde(default)]
        url: String,
        #[serde(rename = "createdAt")]
        created_at: Option<String>,
    }

    let raw: Vec<RawRun> = serde_json::from_slice(bytes)
        .map_err(|e| format!("Failed to parse gh run list output: {e}"))?;

    Ok(raw
        .into_iter()
        .map(|r| {
            let title = if !r.display_title.is_empty() {
                r.display_title
            } else if !r.name.is_empty() {
                r.name
            } else {
                r.workflow_name.clone()
            };
            GitHubWorkflowRunInfo {
                id: r.database_id,
                title,
                workflow_name: r.workflow_name,
                head_branch: r.head_branch,
                status: if r.status.is_empty() {
                    "completed".to_string()
                } else {
                    r.status
                },
                conclusion: r.conclusion.filter(|s| !s.is_empty()),
                event: r.event,
                url: r.url,
                created_at: r
                    .created_at
                    .map(|d| d.chars().take(10).collect())
                    .unwrap_or_default(),
            }
        })
        .collect())
}

/// Fetch recent GitHub Actions workflow runs via the `gh` CLI in `repo_root`.
pub fn fetch_github_actions(repo_root: &Path) -> Result<Vec<GitHubWorkflowRunInfo>, String> {
    let cleaned = run_gh_bounded(
        repo_root,
        &[
            "run",
            "list",
            "--limit",
            "10",
            "--json",
            "databaseId,displayTitle,workflowName,headBranch,status,conclusion,event,url,createdAt",
        ],
        "gh run list",
        "gh run list returned non-zero exit status",
    )?;
    parse_github_actions_json(cleaned.as_bytes())
}

/// Parse GitHub Code Scanning (`code-scanning/alerts`) JSON array into [`GitHubSecurityAlertInfo`] rows.
pub fn parse_code_scanning_alerts_json(bytes: &[u8]) -> Result<Vec<GitHubSecurityAlertInfo>, String> {
    #[derive(serde::Deserialize)]
    struct RawRule {
        #[serde(default)]
        id: String,
        #[serde(default)]
        description: String,
        security_severity_level: Option<String>,
        severity: Option<String>,
    }
    #[derive(serde::Deserialize)]
    struct RawLocation {
        path: Option<String>,
        start_line: Option<u64>,
    }
    #[derive(serde::Deserialize)]
    struct RawMessage {
        text: Option<String>,
    }
    #[derive(serde::Deserialize)]
    struct RawInstance {
        location: Option<RawLocation>,
        message: Option<RawMessage>,
    }
    #[derive(serde::Deserialize)]
    struct RawTool {
        name: Option<String>,
    }
    #[derive(serde::Deserialize)]
    struct RawAlert {
        number: u64,
        #[serde(default)]
        state: String,
        #[serde(default)]
        html_url: String,
        created_at: Option<String>,
        rule: Option<RawRule>,
        tool: Option<RawTool>,
        most_recent_instance: Option<RawInstance>,
    }

    let raw: Vec<RawAlert> = serde_json::from_slice(bytes)
        .map_err(|e| format!("Failed to parse code-scanning alerts: {e}"))?;

    Ok(raw
        .into_iter()
        .filter(|a| a.state.is_empty() || a.state.eq_ignore_ascii_case("open"))
        .map(|a| {
            let source = a
                .tool
                .and_then(|t| t.name)
                .filter(|n| !n.is_empty())
                .unwrap_or_else(|| "CodeQL".to_string());
            let (rule_id, rule_desc, severity) = match a.rule {
                Some(r) => {
                    let sev = r
                        .security_severity_level
                        .or(r.severity)
                        .unwrap_or_else(|| "warning".to_string());
                    (r.id, r.description, sev)
                }
                None => (String::new(), String::new(), "warning".to_string()),
            };
            let (location, inst_msg) = match a.most_recent_instance {
                Some(inst) => {
                    let loc = inst.location.and_then(|l| match (l.path, l.start_line) {
                        (Some(p), Some(line)) => Some(format!("{p}:{line}")),
                        (Some(p), None) => Some(p),
                        _ => None,
                    });
                    let msg = inst.message.and_then(|m| m.text);
                    (loc, msg)
                }
                None => (None, None),
            };
            let summary = if !rule_desc.is_empty() {
                rule_desc
            } else if let Some(m) = inst_msg {
                m
            } else {
                rule_id.clone()
            };
            GitHubSecurityAlertInfo {
                number: a.number,
                source,
                rule_id,
                severity,
                summary,
                location,
                state: if a.state.is_empty() {
                    "open".to_string()
                } else {
                    a.state
                },
                url: a.html_url,
                created_at: a
                    .created_at
                    .map(|d| d.chars().take(10).collect())
                    .unwrap_or_default(),
            }
        })
        .collect())
}

fn parse_cargo_lock_versions(lock_content: &str, pkg_name: &str) -> Vec<String> {
    let mut versions = Vec::new();
    for block in lock_content.split("[[package]]").skip(1) {
        let mut name = None;
        let mut version = None;
        for line in block.lines() {
            let trimmed = line.trim();
            if let Some(rest) = trimmed.strip_prefix("name = ") {
                name = Some(rest.trim_matches('"'));
            } else if let Some(rest) = trimmed.strip_prefix("version = ") {
                version = Some(rest.trim_matches('"'));
            }
            if name.is_some() && version.is_some() {
                break;
            }
        }
        if name == Some(pkg_name) {
            if let Some(v) = version {
                versions.push(v.to_string());
            }
        }
    }
    versions
}

fn parse_semver_key(v: &str) -> Option<(u64, u64, u64, bool, &str)> {
    let trimmed = v
        .trim()
        .trim_start_matches('=')
        .trim()
        .trim_start_matches('v');
    let without_build = trimmed.split('+').next().unwrap_or(trimmed);
    let (core, pre) = match without_build.split_once('-') {
        Some((c, p)) => (c, p),
        None => (without_build, ""),
    };
    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next()?.parse::<u64>().ok()?;
    let patch = parts.next()?.parse::<u64>().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some((major, minor, patch, pre.is_empty(), pre))
}

const MAX_CARGO_LOCK_BYTES: usize = 16 * 1024 * 1024;

pub(super) fn is_cargo_lock_alert_remediated(
    repo_root: &Path,
    manifest_path: &str,
    pkg_name: &str,
    version_requirement: Option<&str>,
    first_patched_version: Option<&str>,
) -> bool {
    let rel = Path::new(manifest_path);
    if rel.is_absolute()
        || rel.file_name().and_then(|f| f.to_str()) != Some("Cargo.lock")
        || rel
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return false;
    }
    let Ok(lock_content) =
        hadron_lattice::json_store::read_bounded_utf8(&repo_root.join(rel), MAX_CARGO_LOCK_BYTES)
    else {
        return false;
    };
    let versions = parse_cargo_lock_versions(&lock_content, pkg_name);
    if versions.is_empty() {
        return false;
    }

    let vuln_ver = version_requirement
        .map(|r| r.trim().trim_start_matches('=').trim())
        .filter(|r| !r.is_empty() && !r.contains(['<', '>', ',', '^', '~', '*']));
    if let Some(vv) = vuln_ver {
        if versions.iter().any(|v| v == vv) {
            return false;
        }
    }

    if let Some(patched_str) = first_patched_version.map(str::trim).filter(|s| !s.is_empty()) {
        let Some(patched_sv) = parse_semver_key(patched_str) else {
            return false;
        };
        let parsed_versions: Option<Vec<_>> = versions.iter().map(|v| parse_semver_key(v)).collect();
        let Some(parsed_versions) = parsed_versions else {
            return false;
        };
        let same_series: Vec<_> = parsed_versions
            .iter()
            .copied()
            .filter(|v| v.0 == patched_sv.0 && (patched_sv.0 > 0 || v.1 == patched_sv.1))
            .collect();
        if !same_series.is_empty() {
            return same_series.iter().all(|v| *v >= patched_sv);
        }
        return parsed_versions.iter().all(|v| *v >= patched_sv);
    }

    if let Some(vv) = vuln_ver {
        let Some(vuln_sv) = parse_semver_key(vv) else {
            return false;
        };
        let parsed_versions: Option<Vec<_>> = versions.iter().map(|v| parse_semver_key(v)).collect();
        let Some(parsed_versions) = parsed_versions else {
            return false;
        };
        let same_series: Vec<_> = parsed_versions
            .iter()
            .copied()
            .filter(|v| v.0 == vuln_sv.0 && (vuln_sv.0 > 0 || v.1 == vuln_sv.1))
            .collect();
        return !same_series.is_empty() && same_series.iter().all(|v| *v > vuln_sv);
    }

    false
}

/// Parse GitHub Dependabot (`dependabot/alerts`) JSON array into [`GitHubSecurityAlertInfo`] rows.
#[cfg(test)]
pub(crate) fn parse_dependabot_alerts_json(
    bytes: &[u8],
) -> Result<Vec<GitHubSecurityAlertInfo>, String> {
    parse_dependabot_alerts_json_for_repo(bytes, None)
}

/// Parse GitHub Dependabot (`dependabot/alerts`) JSON array into [`GitHubSecurityAlertInfo`] rows,
/// filtering out `Cargo.lock` alerts that have already been remediated in `repo_root`.
pub fn parse_dependabot_alerts_json_for_repo(
    bytes: &[u8],
    repo_root: Option<&Path>,
) -> Result<Vec<GitHubSecurityAlertInfo>, String> {
    #[derive(serde::Deserialize)]
    struct RawPkg {
        name: Option<String>,
    }
    #[derive(serde::Deserialize)]
    struct RawDep {
        package: Option<RawPkg>,
        manifest_path: Option<String>,
        version_requirement: Option<String>,
    }
    #[derive(serde::Deserialize)]
    struct RawAdvisory {
        ghsa_id: Option<String>,
        cve_id: Option<String>,
        summary: Option<String>,
        severity: Option<String>,
    }
    #[derive(serde::Deserialize)]
    struct RawPatchedVersion {
        identifier: Option<String>,
    }
    #[derive(serde::Deserialize)]
    struct RawVulnerability {
        first_patched_version: Option<RawPatchedVersion>,
    }
    #[derive(serde::Deserialize)]
    struct RawDepAlert {
        number: u64,
        #[serde(default)]
        state: String,
        #[serde(default)]
        html_url: String,
        created_at: Option<String>,
        dependency: Option<RawDep>,
        security_advisory: Option<RawAdvisory>,
        security_vulnerability: Option<RawVulnerability>,
    }

    let raw: Vec<RawDepAlert> = serde_json::from_slice(bytes)
        .map_err(|e| format!("Failed to parse dependabot alerts: {e}"))?;

    Ok(raw
        .into_iter()
        .filter(|a| a.state.is_empty() || a.state.eq_ignore_ascii_case("open"))
        .filter(|a| {
            let Some(root) = repo_root else {
                return true;
            };
            let Some(dep) = a.dependency.as_ref() else {
                return true;
            };
            let Some(manifest) = dep.manifest_path.as_deref() else {
                return true;
            };
            let Some(pkg) = dep.package.as_ref().and_then(|p| p.name.as_deref()) else {
                return true;
            };
            let first_patched = a
                .security_vulnerability
                .as_ref()
                .and_then(|v| v.first_patched_version.as_ref())
                .and_then(|p| p.identifier.as_deref());
            !is_cargo_lock_alert_remediated(
                root,
                manifest,
                pkg,
                dep.version_requirement.as_deref(),
                first_patched,
            )
        })
        .map(|a| {
            let (pkg_name, manifest) = match a.dependency {
                Some(d) => (d.package.and_then(|p| p.name), d.manifest_path),
                None => (None, None),
            };
            let (rule_id, summary, severity) = match a.security_advisory {
                Some(adv) => {
                    let id = adv
                        .cve_id
                        .or(adv.ghsa_id)
                        .or(pkg_name.clone())
                        .unwrap_or_else(|| "dependabot".to_string());
                    let sum = match (&pkg_name, adv.summary) {
                        (Some(pkg), Some(s)) => format!("{pkg}: {s}"),
                        (None, Some(s)) => s,
                        (Some(pkg), None) => pkg.clone(),
                        (None, None) => id.clone(),
                    };
                    let sev = adv.severity.unwrap_or_else(|| "medium".to_string());
                    (id, sum, sev)
                }
                None => (
                    pkg_name.clone().unwrap_or_else(|| "dependabot".to_string()),
                    pkg_name.unwrap_or_else(|| "Dependabot alert".to_string()),
                    "medium".to_string(),
                ),
            };
            GitHubSecurityAlertInfo {
                number: a.number,
                source: "Dependabot".to_string(),
                rule_id,
                severity,
                summary,
                location: manifest,
                state: if a.state.is_empty() {
                    "open".to_string()
                } else {
                    a.state
                },
                url: a.html_url,
                created_at: a
                    .created_at
                    .map(|d| d.chars().take(10).collect())
                    .unwrap_or_default(),
            }
        })
        .collect())
}

/// Return alert numbers of open Dependabot alerts in `bytes` that have already been remediated in `repo_root`'s `Cargo.lock`.
pub fn remediated_dependabot_alert_numbers(bytes: &[u8], repo_root: &Path) -> Vec<u64> {
    #[derive(serde::Deserialize)]
    struct RawPkg {
        name: Option<String>,
    }
    #[derive(serde::Deserialize)]
    struct RawDep {
        package: Option<RawPkg>,
        manifest_path: Option<String>,
        version_requirement: Option<String>,
    }
    #[derive(serde::Deserialize)]
    struct RawPatchedVersion {
        identifier: Option<String>,
    }
    #[derive(serde::Deserialize)]
    struct RawVulnerability {
        first_patched_version: Option<RawPatchedVersion>,
    }
    #[derive(serde::Deserialize)]
    struct RawDepAlert {
        number: u64,
        #[serde(default)]
        state: String,
        dependency: Option<RawDep>,
        security_vulnerability: Option<RawVulnerability>,
    }

    let Ok(raw) = serde_json::from_slice::<Vec<RawDepAlert>>(bytes) else {
        return Vec::new();
    };

    raw.into_iter()
        .filter(|a| a.state.is_empty() || a.state.eq_ignore_ascii_case("open"))
        .filter(|a| {
            let Some(dep) = a.dependency.as_ref() else {
                return false;
            };
            let Some(manifest) = dep.manifest_path.as_deref() else {
                return false;
            };
            let Some(pkg) = dep.package.as_ref().and_then(|p| p.name.as_deref()) else {
                return false;
            };
            let first_patched = a
                .security_vulnerability
                .as_ref()
                .and_then(|v| v.first_patched_version.as_ref())
                .and_then(|p| p.identifier.as_deref());
            is_cargo_lock_alert_remediated(
                repo_root,
                manifest,
                pkg,
                dep.version_requirement.as_deref(),
                first_patched,
            )
        })
        .map(|a| a.number)
        .collect()
}

/// Close (dismiss) a security alert on GitHub via `gh api --method PATCH`.
pub fn close_github_security_alert(
    repo_root: &Path,
    repo_slug: Option<&str>,
    source: &str,
    alert_number: u64,
    comment: &str,
) -> Result<(), String> {
    let slug = match repo_slug.filter(|s| !s.trim().is_empty()) {
        Some(s) => s.to_string(),
        None => get_remote_tracking_info(repo_root)
            .repo_slug
            .unwrap_or_else(|| "{owner}/{repo}".to_string()),
    };

    let (endpoint, reason) = if source.eq_ignore_ascii_case("Dependabot") {
        (
            format!("repos/{slug}/dependabot/alerts/{alert_number}"),
            "fix_started",
        )
    } else {
        (
            format!("repos/{slug}/code-scanning/alerts/{alert_number}"),
            "won't fix",
        )
    };

    let reason_arg = format!("dismissed_reason={reason}");
    let comment_arg = format!("dismissed_comment={comment}");
    let mut cmd = hadron_lattice::wsl::wsl_aware_command(repo_root, "gh");
    cmd.env("GH_PROMPT_DISABLED", "1").args([
        "api",
        "--method",
        "PATCH",
        &endpoint,
        "-f",
        "state=dismissed",
        "-f",
        &reason_arg,
        "-f",
        &comment_arg,
    ]);
    run_vcs_bounded(
        cmd,
        GH_COMMAND_DEADLINE,
        "gh api security alert dismiss",
        &format!("Failed to invoke gh api to close alert #{alert_number}"),
        &format!("gh api PATCH {endpoint} returned non-zero exit status"),
    )
    .map(|_| ())
    .map_err(|err| format!("gh api PATCH {endpoint} failed: {err}"))
}

pub(super) fn fold_security_alert_responses(
    cs_res: Result<String, String>,
    dep_res: Result<String, String>,
    repo_root: Option<&Path>,
    mut on_remediated_dependabot: impl FnMut(u64),
) -> Result<Vec<GitHubSecurityAlertInfo>, String> {
    let mut alerts = Vec::new();
    let mut any_ok = false;
    let mut errors = Vec::new();

    match cs_res {
        Ok(cleaned) => match parse_code_scanning_alerts_json(cleaned.as_bytes()) {
            Ok(mut cs) => {
                any_ok = true;
                alerts.append(&mut cs);
            }
            Err(e) => errors.push(e),
        },
        Err(e) => errors.push(e),
    }

    match dep_res {
        Ok(cleaned) => match parse_dependabot_alerts_json_for_repo(cleaned.as_bytes(), repo_root) {
            Ok(mut dep) => {
                any_ok = true;
                if let Some(root) = repo_root {
                    for num in remediated_dependabot_alert_numbers(cleaned.as_bytes(), root) {
                        on_remediated_dependabot(num);
                    }
                }
                alerts.append(&mut dep);
            }
            Err(e) => errors.push(e),
        },
        Err(e) => errors.push(e),
    }

    if !any_ok && !errors.is_empty() {
        return Err(errors.join("; "));
    }

    Ok(alerts)
}

/// Fetch open GitHub security warnings (CodeQL code-scanning + Dependabot alerts) via `gh api`.
pub fn fetch_github_security_alerts(
    repo_root: &Path,
    repo_slug: Option<&str>,
) -> Result<Vec<GitHubSecurityAlertInfo>, String> {
    let slug = match repo_slug.filter(|s| !s.trim().is_empty()) {
        Some(s) => s.to_string(),
        None => get_remote_tracking_info(repo_root)
            .repo_slug
            .ok_or_else(|| "No GitHub repository slug resolved for workspace".to_string())?,
    };

    let cs_res = run_gh_bounded(
        repo_root,
        &[
            "api",
            &format!("repos/{slug}/code-scanning/alerts?state=open"),
        ],
        "gh api code-scanning alerts",
        "gh api code-scanning alerts returned non-zero exit status",
    );
    let dep_res = run_gh_bounded(
        repo_root,
        &["api", &format!("repos/{slug}/dependabot/alerts?state=open")],
        "gh api dependabot alerts",
        "gh api dependabot alerts returned non-zero exit status",
    );

    fold_security_alert_responses(cs_res, dep_res, Some(repo_root), |num| {
        if let Err(e) = close_github_security_alert(
            repo_root,
            Some(&slug),
            "Dependabot",
            num,
            "Remediated in local Cargo.lock (upgraded to patched version).",
        ) {
            eprintln!("chamber: failed to auto-close remediated Dependabot alert #{num}: {e}");
        }
    })
}
