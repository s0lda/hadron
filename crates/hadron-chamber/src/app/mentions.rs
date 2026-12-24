//! Chat-body text preparation and plan parsing: `@mention` display-name resolution
//! (the colouring itself is done natively by the forked markdown renderer) and the
//! plan-checklist progress parser behind the Plan rail. Pure string work — no GPUI.

/// Resolve what the human typed after a `/command` — `@Sonnet`, `Sonnet`, or the bare
/// seat id `acp-claude-2` — to the roster row it names.
///
/// The chamber renders a quark by its **display name** while the field keys everything
/// on the **seat id**, so a command that only matched ids would reject the very name it
/// just printed. Matching is case-insensitive and accepts either key; a leading `@` is
/// optional because a human who just typed a mention will include it and one answering
/// a prompt often will not.
///
/// Returns the row, not the id, so the caller can also see `enabled`/`adopted` without a
/// second lookup — which is the difference between "toggled" and "there is nothing here
/// to toggle yet".
pub(super) fn seat_by_mention<'a>(
    roster: &'a [crate::model::RosterRow],
    target: &str,
) -> Option<&'a crate::model::RosterRow> {
    let want = target
        .trim()
        .trim_start_matches('@')
        .trim_end_matches([',', ':', ';'])
        .trim();
    if want.is_empty() {
        return None;
    }
    roster.iter().find(|r| {
        r.id.eq_ignore_ascii_case(want)
            || r.display_name.as_deref().is_some_and(|n| n.eq_ignore_ascii_case(want))
    })
}

/// Status of a task step in an implementation plan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StepStatus {
    /// Checkbox `- [ ]`: Pending / not started
    Pending,
    /// Checked `- [x]` with commit ahead of `main` or active in worktree, or in-flight mark `- [/]` / `- [~]`
    BranchCompleted,
    /// Checked `- [x]` with commit merged into `main` (or no unmerged commit hash specified)
    MainLanded,
}

impl StepStatus {
    pub fn is_completed(self) -> bool {
        matches!(self, Self::BranchCompleted | Self::MainLanded)
    }

    pub fn is_main_landed(self) -> bool {
        matches!(self, Self::MainLanded)
    }

    pub fn is_branch_completed(self) -> bool {
        matches!(self, Self::BranchCompleted)
    }
}

/// Extract all `(commit <hash>)` annotations referenced by completed checklist items.
pub(super) fn collect_plan_commit_hashes(content: &str) -> std::collections::HashSet<String> {
    let mut hashes = std::collections::HashSet::new();
    for line in content.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("- [x]") || trimmed.starts_with("- [X]") {
            let body = &trimmed[5..];
            if let Some(pos) = body.find("(commit ") {
                if let Some(end) = body[pos..].find(')') {
                    let hash = body[pos + 8..pos + end].trim();
                    if !hash.is_empty() {
                        hashes.insert(hash.to_string());
                    }
                }
            }
        }
    }
    hashes
}

fn step_status_from_line(
    trimmed: &str,
    landed_commits: &std::collections::HashSet<String>,
) -> Option<StepStatus> {
    if trimmed.starts_with("- [ ]") {
        Some(StepStatus::Pending)
    } else if trimmed.starts_with("- [/]") || trimmed.starts_with("- [~]") {
        Some(StepStatus::BranchCompleted)
    } else if trimmed.starts_with("- [x]") || trimmed.starts_with("- [X]") {
        let body = &trimmed[5..];
        if let Some(pos) = body.find("(commit ") {
            if let Some(end) = body[pos..].find(')') {
                let hash = body[pos + 8..pos + end].trim();
                if landed_commits.contains(hash) {
                    return Some(StepStatus::MainLanded);
                }
                return Some(StepStatus::BranchCompleted);
            }
        }
        Some(StepStatus::MainLanded)
    } else {
        None
    }
}

/// Pure in-memory version of plan progress parsing using pre-resolved `landed_commits`.
pub(super) fn parse_plan_progress_with_landed(
    content: &str,
    landed_commits: &std::collections::HashSet<String>,
) -> (usize, usize, usize, Vec<(String, StepStatus)>) {
    let mut total = 0usize;
    let mut landed = 0usize;
    let mut branch = 0usize;
    let mut items = Vec::new();
    let mut current_task = String::new();

    for line in content.lines() {
        if line.starts_with("## ") || line.starts_with("### ") {
            current_task = line.trim_start_matches('#').trim().to_string();
            continue;
        }
        let trimmed = line.trim_start();
        let Some(status) = step_status_from_line(trimmed, landed_commits) else {
            continue;
        };

        total += 1;
        match status {
            StepStatus::MainLanded => landed += 1,
            StepStatus::BranchCompleted => branch += 1,
            StepStatus::Pending => {}
        }

        // `- [ ]` and `- [x]` are both 5 bytes, so a fixed skip is safe for either case.
        let body = trimmed[5..]
            .trim()
            .replace("**", "")
            .replace('`', "")
            .trim_matches('*')
            .trim()
            .to_string();
        let label = if current_task.is_empty() {
            body
        } else {
            format!("{current_task} — {body}")
        };
        items.push((label, status));
    }

    (total, landed, branch, items)
}

/// Parse a plan's markdown checklist into `(total, landed, branch_completed, items)`.
#[cfg(test)]
pub(super) fn parse_plan_progress_with_status(
    repo: &std::path::Path,
    content: &str,
) -> (usize, usize, usize, Vec<(String, StepStatus)>) {
    let landed_commits: std::collections::HashSet<String> = collect_plan_commit_hashes(content)
        .into_iter()
        .filter(|h| crate::vcs::is_commit_merged(repo, h, "main"))
        .collect();
    parse_plan_progress_with_landed(content, &landed_commits)
}

/// Parse a plan's markdown checklist into `(total, completed, items)`. Any line whose
/// trimmed form starts with `- [ ]` / `- [x]` (case-insensitive) is a checkbox; the
/// nearest preceding `## ` / `### ` heading is prefixed so the tracker shows
/// which task a step belongs to. Bold/backtick emphasis is stripped for a compact label.
#[cfg(test)]
pub(super) fn parse_plan_progress(content: &str) -> (usize, usize, Vec<(String, bool)>) {
    let mut total = 0usize;
    let mut completed = 0usize;
    let mut items = Vec::new();
    let mut current_task = String::new();

    for line in content.lines() {
        if line.starts_with("## ") || line.starts_with("### ") {
            current_task = line.trim_start_matches('#').trim().to_string();
            continue;
        }
        let trimmed = line.trim_start();
        let done = if trimmed.starts_with("- [ ]") {
            false
        } else if trimmed.starts_with("- [x]") || trimmed.starts_with("- [X]") || trimmed.starts_with("- [/]") || trimmed.starts_with("- [~]") {
            true
        } else {
            continue;
        };

        total += 1;
        if done {
            completed += 1;
        }
        // `- [ ]` and `- [x]` are both 5 bytes, so a fixed skip is safe for either case.
        let body = trimmed[5..]
            .trim()
            .replace("**", "")
            .replace('`', "")
            .trim_matches('*')
            .trim()
            .to_string();
        let label = if current_task.is_empty() {
            body
        } else {
            format!("{current_task} — {body}")
        };
        items.push((label, done));
    }

    (total, completed, items)
}

/// Pure in-memory version of grouped plan task parsing using pre-resolved `landed_commits`.
pub(super) fn parse_plan_tasks_with_landed(
    content: &str,
    landed_commits: &std::collections::HashSet<String>,
) -> Vec<(String, Vec<(String, StepStatus)>)> {
    let mut tasks = Vec::new();
    let mut current_task = String::new();
    let mut current_steps = Vec::new();

    for line in content.lines() {
        if line.starts_with("## ") || line.starts_with("### ") {
            let heading = line.trim_start_matches('#').trim().to_string();
            if !current_steps.is_empty() {
                tasks.push((
                    if current_task.is_empty() {
                        "General Tasks".to_string()
                    } else {
                        current_task.clone()
                    },
                    std::mem::take(&mut current_steps),
                ));
            }
            current_task = heading;
            continue;
        }
        let trimmed = line.trim_start();
        let Some(status) = step_status_from_line(trimmed, landed_commits) else {
            continue;
        };

        // `- [ ]` and `- [x]` are both 5 bytes, so a fixed skip is safe for either case.
        let body = trimmed[5..]
            .trim()
            .replace("**", "")
            .replace('`', "")
            .trim_matches('*')
            .trim()
            .to_string();
        current_steps.push((body, status));
    }

    if !current_steps.is_empty() {
        tasks.push((
            if current_task.is_empty() {
                "General Tasks".to_string()
            } else {
                current_task
            },
            current_steps,
        ));
    }

    tasks
}

/// Parse plan content into grouped tasks: a list of `(task_name, steps)` tuples.
/// Any step body is stripped of bold or backtick marks.
pub(super) fn parse_plan_tasks(content: &str) -> Vec<(String, Vec<(String, bool)>)> {
    let mut tasks = Vec::new();
    let mut current_task = String::new();
    let mut current_steps = Vec::new();

    for line in content.lines() {
        if line.starts_with("## ") || line.starts_with("### ") {
            let heading = line.trim_start_matches('#').trim().to_string();
            if !current_steps.is_empty() {
                tasks.push((
                    if current_task.is_empty() {
                        "General Tasks".to_string()
                    } else {
                        current_task.clone()
                    },
                    std::mem::take(&mut current_steps),
                ));
            }
            current_task = heading;
            continue;
        }
        let trimmed = line.trim_start();
        let done = if trimmed.starts_with("- [ ]") {
            false
        } else if trimmed.starts_with("- [x]") || trimmed.starts_with("- [X]") || trimmed.starts_with("- [/]") || trimmed.starts_with("- [~]") {
            true
        } else {
            continue;
        };

        // `- [ ]` and `- [x]` are both 5 bytes, so a fixed skip is safe for either case.
        let body = trimmed[5..]
            .trim()
            .replace("**", "")
            .replace('`', "")
            .trim_matches('*')
            .trim()
            .to_string();
        current_steps.push((body, done));
    }

    if !current_steps.is_empty() {
        tasks.push((
            if current_task.is_empty() {
                "General Tasks".to_string()
            } else {
                current_task
            },
            current_steps,
        ));
    }

    tasks
}

/// Extract introductory overview or architecture summary text from a plan markdown document.
/// Collects prose paragraphs under `## Overview`, `## Architecture`, or before the first checklist.
pub(super) fn parse_plan_overview(content: &str) -> Option<String> {
    let mut overview_lines = Vec::new();
    let mut collecting = false;

    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("- [ ]") || trimmed.starts_with("- [x]") || trimmed.starts_with("- [X]") {
            break;
        }
        if trimmed.starts_with("## Overview")
            || trimmed.starts_with("## Architecture")
            || trimmed.starts_with("## Summary")
            || trimmed.starts_with("### Overview")
            || trimmed.starts_with("### Summary")
        {
            collecting = true;
            continue;
        }
        if collecting {
            if trimmed.starts_with("## ") || trimmed.starts_with("### ") || trimmed.starts_with("---") {
                if !overview_lines.is_empty() {
                    break;
                }
            } else if !trimmed.is_empty() && !trimmed.starts_with('#') {
                overview_lines.push(trimmed);
            }
        }
    }

    if overview_lines.is_empty() {
        let mut intro = Vec::new();
        for line in content.lines() {
            let trimmed = line.trim();
            if trimmed.starts_with("## ") || trimmed.starts_with("### ") || trimmed.starts_with("- [ ]") || trimmed.starts_with("- [x]") {
                break;
            }
            if !trimmed.starts_with('#') && !trimmed.starts_with("---") && !trimmed.starts_with("- **") && !trimmed.is_empty() {
                intro.push(trimmed);
            }
        }
        if !intro.is_empty() {
            return Some(intro.join("\n\n"));
        }
        None
    } else {
        Some(overview_lines.join("\n\n"))
    }
}

/// Preprocess Markdown alert callouts (e.g. `> [!NOTE]`, `> [!TIP]`, `> [!WARNING]`,
/// `> [!IMPORTANT]`, `> [!CAUTION]`, `> [!DANGER]`, `> [!INFO]`) inside blockquotes
/// into clean, readable styled headers (`> **Note:**`, `> **Important:**`, etc.).
///
/// Fenced code blocks are preserved unmodified.
#[cfg(test)]
pub(super) fn format_markdown_callouts(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 32);
    let mut in_code_block = false;

    for (i, line) in text.lines().enumerate() {
        if i > 0 {
            out.push('\n');
        }
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            in_code_block = !in_code_block;
            out.push_str(line);
            continue;
        }
        if in_code_block {
            out.push_str(line);
            continue;
        }

        if let Some(bq_content) = trimmed.strip_prefix('>') {
            let bq_trimmed = bq_content.trim_start();
            if bq_trimmed.starts_with("[!") {
                if let Some(end_bracket) = bq_trimmed.find(']') {
                    let tag = &bq_trimmed[2..end_bracket];
                    let after_tag = bq_trimmed[end_bracket + 1..].trim();
                    let default_title = match tag.to_ascii_uppercase().as_str() {
                        "NOTE" | "INFO" => "Note",
                        "TIP" => "Tip",
                        "IMPORTANT" => "Important",
                        "WARNING" => "Warning",
                        "CAUTION" | "DANGER" => "Caution",
                        _ => "",
                    };
                    if !default_title.is_empty() {
                        let header = if after_tag.is_empty() {
                            format!("**{default_title}:**")
                        } else {
                            format!("**{default_title}: {after_tag}**")
                        };
                        let indent_len = line.len() - trimmed.len();
                        let indent = &line[..indent_len];
                        out.push_str(indent);
                        out.push_str(&format!("> {header}"));
                        continue;
                    }
                }
            }
        }
        out.push_str(line);
    }
    if text.ends_with('\n') {
        out.push('\n');
    }
    out
}

/// Rewrite `@<seat-id>` mentions to `@<display-name>` for quarks in the roster, and
/// rewrite file mentions (like `@path/to/file.md`, `@src/main.rs:123`, `@Cargo.toml`)
/// into clickable markdown links (`[file.md](file:///abs/path "path/to/file.md")`)
/// so that users can open referenced files with one click from chat while hovering shows
/// the full path in a tooltip.
///
/// Resolved `@mention`s become `[@Name](hadron-mention:Name)` and bare `/command`s become
/// `[/cmd](hadron-cmd:cmd)` links styled foreground-only (no background) by
/// [`super::chat_tokens::ChatTokenPlugin`], `file://` links render amber via
/// `ChatTokenPlugin`, `https://` links use `cx.theme().link` (`theme::link()`, blue),
/// and inline code uses `style.inline_code` (`theme::accent()` on `theme::bg_elevated()`).
///
/// Code blocks (fenced ``` and inline `...`) are passed through unmodified.
#[cfg(test)]
pub(super) fn resolve_mention_names(
    body: &str,
    roster: &[crate::model::RosterRow],
    repo_root: Option<&std::path::Path>,
) -> String {
    resolve_mention_names_with_human(body, roster, repo_root, None)
}

#[cfg(test)]
pub(super) fn resolve_mention_names_with_human(
    body: &str,
    roster: &[crate::model::RosterRow],
    repo_root: Option<&std::path::Path>,
    human_name: Option<&str>,
) -> String {
    resolve_mention_names_with_files(body, roster, repo_root, human_name, &[])
}

/// Returns `true` if `rest` contains a matching closing backtick run of exact length `count`
/// before the next blank line (`\n\n`), line-start code/callout fence, or end of input,
/// per CommonMark inline code-span rules.
fn has_matching_closing_backticks(rest: &str, count: usize) -> bool {
    let mut chars = rest.chars().peekable();
    let mut prev_newline = false;
    let mut at_line_start = false;
    while let Some(c) = chars.next() {
        if c == '\n' {
            if prev_newline {
                return false;
            }
            prev_newline = true;
            at_line_start = true;
            continue;
        }
        prev_newline = false;
        if c == '`' {
            let mut run = 1;
            while chars.peek() == Some(&'`') {
                chars.next();
                run += 1;
            }
            if at_line_start && run >= 3 {
                return false;
            }
            if run == count {
                return true;
            }
            at_line_start = false;
            continue;
        }
        if at_line_start && !c.is_whitespace() && c != '>' {
            at_line_start = false;
        }
    }
    false
}

pub(super) fn resolve_mention_names_with_files(
    body: &str,
    roster: &[crate::model::RosterRow],
    repo_root: Option<&std::path::Path>,
    human_name: Option<&str>,
    file_tree_paths: &[(String, bool)],
) -> String {
    // Preserve GFM `[!NOTE]` / `[!WARNING]` / etc. alert blockquotes verbatim so
    // `StyleBlockPlugin` intercepts and renders them as elevated colored cards natively.
    let preprocessed = crate::mermaid::plugin::format_html_wrappers(body);
    let body = preprocessed.as_str();
    let mut out = String::with_capacity(body.len() + 64);
    let mut chars = body.char_indices().peekable();
    // `in_code_fence`: inside a normal code block (mentions/commands suppressed).
    // `in_callout_fence`: inside a callout block (opening info line kept verbatim, inner body resolves mentions/commands/files).
    // `in_inline_code`: exact backtick-run length of an active CommonMark inline code span.
    let mut in_code_fence: Option<usize> = None;
    let mut in_callout_fence: Option<usize> = None;
    let mut in_inline_code: Option<usize> = None;
    let mut at_line_start = true;
    let mut prev_char: Option<char> = None;

    while let Some((idx, c)) = chars.next() {
        if c == '\n' {
            out.push('\n');
            at_line_start = true;
            prev_char = Some('\n');
            continue;
        }

        if c == '`' {
            let mut backtick_count = 1;
            while let Some(&(_, '`')) = chars.peek() {
                chars.next();
                backtick_count += 1;
            }
            for _ in 0..backtick_count {
                out.push('`');
            }
            if backtick_count >= 3 && at_line_start && in_inline_code.is_none() {
                let after_ticks_idx = idx + backtick_count;
                let rest_of_line = body[after_ticks_idx..]
                    .split('\n')
                    .next()
                    .unwrap_or("");
                let rest_trimmed = rest_of_line.trim();
                if let Some(open_len) = in_code_fence {
                    if backtick_count >= open_len && rest_trimmed.is_empty() {
                        in_code_fence = None;
                    }
                } else if let Some(open_len) = in_callout_fence {
                    if backtick_count >= open_len && rest_trimmed.is_empty() {
                        in_callout_fence = None;
                    } else {
                        // Nested code fence inside a callout fence (e.g. ```rust inside ````warning).
                        in_code_fence = Some(backtick_count);
                    }
                } else {
                    let first_tok = rest_trimmed
                        .split_whitespace()
                        .next()
                        .unwrap_or("");
                    if crate::syntax::parse_callout_fence_lang(first_tok).is_some() {
                        in_callout_fence = Some(backtick_count);
                        // Copy the opening callout fence info line verbatim (preserves custom title).
                        out.push_str(rest_of_line);
                        let line_end_idx = after_ticks_idx + rest_of_line.len();
                        while let Some(&(curr_idx, _)) = chars.peek() {
                            if curr_idx < line_end_idx {
                                chars.next();
                            } else {
                                break;
                            }
                        }
                        at_line_start = false;
                        prev_char = rest_of_line.chars().next_back().or(Some('`'));
                        continue;
                    } else {
                        in_code_fence = Some(backtick_count);
                    }
                }
            } else if in_code_fence.is_none() {
                if in_inline_code == Some(backtick_count) {
                    in_inline_code = None;
                } else if in_inline_code.is_none()
                    && has_matching_closing_backticks(&body[idx + backtick_count..], backtick_count)
                {
                    in_inline_code = Some(backtick_count);
                }
            }
            at_line_start = false;
            prev_char = Some('`');
            continue;
        }

        if at_line_start && !c.is_whitespace() && c != '>' {
            at_line_start = false;
        }

        let in_code_block = in_code_fence.is_some();
        let in_inline = in_inline_code.is_some();

        if c == '[' && !in_code_block && !in_inline {
            let rest = &body[idx..];
            if let Some(bracket_paren_idx) = rest.find("](") {
                let label = &rest[1..bracket_paren_idx];
                let after_bracket = &rest[bracket_paren_idx + 1..];
                if let Some(end_paren) = after_bracket.find(')') {
                    let target = &after_bracket[1..end_paren];
                    if !label.contains("\n\n") && !target.contains('\n') {
                        let clean_label = label.replace('`', "");
                        out.push_str(&format!("[{clean_label}]({target})"));
                        let target_idx = idx + bracket_paren_idx + 1 + end_paren + 1;
                        while let Some(&(curr_idx, _)) = chars.peek() {
                            if curr_idx < target_idx {
                                chars.next();
                            } else {
                                break;
                            }
                        }
                        prev_char = Some(')');
                        continue;
                    }
                }
            }
        }

        let is_command_start = c == '/'
            && !in_code_block
            && !in_inline
            && prev_char.map_or(true, |ch| ch.is_whitespace() || matches!(ch, '(' | '[' | '"' | '\''));
        if let Some(len) = is_command_start.then(|| command_token_len(&body[idx + 1..])).flatten() {
            let cmd = &body[idx + 1..idx + 1 + len];
            out.push_str(&format!(
                "[/{cmd}]({}{cmd})",
                super::chat_tokens::COMMAND_SCHEME
            ));
            let target_idx = idx + 1 + len;
            while let Some(&(curr_idx, _)) = chars.peek() {
                if curr_idx < target_idx {
                    chars.next();
                } else {
                    break;
                }
            }
            prev_char = cmd.chars().next_back();
            continue;
        }

        let is_mention_start = c == '@'
            && !in_code_block
            && !in_inline
            && !prev_char.is_some_and(|ch| ch.is_alphanumeric());

        if is_mention_start {
            let rest = &body[idx + 1..];
            if let Some(h_name) = human_name.map(|n| n.trim_start_matches('@').trim()).filter(|n| !n.is_empty()) {
                if rest.starts_with("human") {
                    let len = "human".len();
                    let is_boundary = rest[len..]
                        .chars()
                        .next()
                        .map_or(true, |nc| !nc.is_alphanumeric() && nc != '-' && nc != '_');
                    if is_boundary {
                        push_mention_link(&mut out, h_name);
                        let target_idx = idx + 1 + len;
                        while let Some(&(curr_idx, _)) = chars.peek() {
                            if curr_idx < target_idx {
                                chars.next();
                            } else {
                                break;
                            }
                        }
                        prev_char = h_name.chars().next_back();
                        continue;
                    }
                }
            }
            let mut matched_quark: Option<(&str, usize)> = None;

            for q in roster {
                let q_id = q.id.as_str();
                let q_name = q.display_name.as_deref().unwrap_or(q_id);
                for candidate_str in [q_name, q_id] {
                    if rest.starts_with(candidate_str) {
                        let len = candidate_str.len();
                        let is_boundary = rest[len..]
                            .chars()
                            .next()
                            .map_or(true, |nc| !nc.is_alphanumeric() && nc != '-' && nc != '_');
                        if is_boundary && matched_quark.map_or(true, |(_, clen)| len > clen) {
                            matched_quark = Some((q_name, len));
                        }
                    }
                }
            }

            if let Some((shown, consumed)) = matched_quark {
                push_mention_link(&mut out, shown);
                let target_idx = idx + 1 + consumed;
                while let Some(&(curr_idx, _)) = chars.peek() {
                    if curr_idx < target_idx {
                        chars.next();
                    } else {
                        break;
                    }
                }
                prev_char = shown.chars().next_back();
                continue;
            }

            let mut matched_alias = false;
            for (alias, _) in crate::text::MENTION_ALIASES {
                if rest.starts_with(alias) {
                    let len = alias.len();
                    let is_boundary = rest[len..]
                        .chars()
                        .next()
                        .map_or(true, |nc| !nc.is_alphanumeric() && nc != '-' && nc != '_');
                    if is_boundary {
                        push_mention_link(&mut out, alias);
                        let target_idx = idx + 1 + len;
                        while let Some(&(curr_idx, _)) = chars.peek() {
                            if curr_idx < target_idx {
                                chars.next();
                            } else {
                                break;
                            }
                        }
                        prev_char = alias.chars().next_back();
                        matched_alias = true;
                        break;
                    }
                }
            }
            if matched_alias {
                continue;
            }

            let mut raw_token = String::new();
            let mut trailing = String::new();
            let mut consumed_bytes = 0usize;

            if rest.starts_with('"') || rest.starts_with('\'') {
                let quote_char = rest.chars().next().unwrap();
                let after_quote = &rest[quote_char.len_utf8()..];
                if let Some(end_q) = after_quote.find(|ch| ch == quote_char || ch == '\n') {
                    if after_quote.as_bytes().get(end_q) == Some(&(quote_char as u8)) {
                        let content = &after_quote[..end_q];
                        raw_token = content.to_string();
                        consumed_bytes = quote_char.len_utf8() + end_q + quote_char.len_utf8();
                    }
                }
            }

            if raw_token.is_empty() {
                let line_rest = rest.split('\n').next().unwrap_or(rest);
                let stop_idx = line_rest
                    .find(|ch| matches!(ch, '`' | '[' | ']' | '{' | '}' | '<' | '>'))
                    .unwrap_or(line_rest.len());
                let candidate_line = &line_rest[..stop_idx];

                let mut best_match: Option<(String, String, usize)> = None;
                let mut current_sub = String::new();

                for (w_idx, word) in candidate_line.split(' ').enumerate() {
                    if w_idx > 0 {
                        current_sub.push(' ');
                    }
                    current_sub.push_str(word);

                    let mut test_token = current_sub.as_str();
                    let mut test_trailing = String::new();
                    while !test_token.is_empty() {
                        let last_char = test_token.chars().next_back().unwrap();
                        if last_char == ')' {
                            let prefix = &test_token[..test_token.len() - 1];
                            let opens = prefix.chars().filter(|&c| c == '(').count();
                            let closes = prefix.chars().filter(|&c| c == ')').count();
                            if opens > closes {
                                break;
                            }
                            test_trailing.insert(0, last_char);
                            test_token = prefix;
                        } else if matches!(last_char, ',' | ';' | '!' | '?' | ']' | '}' | '>' | '\'' | '"') {
                            test_trailing.insert(0, last_char);
                            test_token = &test_token[..test_token.len() - last_char.len_utf8()];
                        } else if last_char == '.' {
                            let rest_str = &test_token[..test_token.len() - 1];
                            if rest_str.contains('.') {
                                test_trailing.insert(0, last_char);
                                test_token = rest_str;
                            } else {
                                break;
                            }
                        } else {
                            break;
                        }
                    }

                    if test_token.is_empty() {
                        break;
                    }

                    let (path_str, _, _) = parse_line_fragment(test_token);
                    let starts_path = path_str.starts_with('/')
                        || path_str.starts_with('~')
                        || path_str.starts_with("./")
                        || path_str.starts_with("../")
                        || (path_str.starts_with('.') && path_str.len() > 1);
                    let has_slash = path_str.contains('/') || path_str.contains('\\');

                    let exists_in_tree = in_file_tree(path_str, repo_root, file_tree_paths);

                    let is_file_m = is_file_mention_in_tree(test_token, repo_root, file_tree_paths);
                    let ends_with_ext = has_recognized_extension(path_str);

                    if w_idx == 0 {
                        if is_file_m || exists_in_tree {
                            best_match = Some((test_token.to_string(), test_trailing.clone(), current_sub.len()));
                        } else if !has_slash && !starts_path {
                            break;
                        }
                        if (ends_with_ext && !exists_in_tree) || !test_trailing.is_empty() || (!has_slash && !starts_path) {
                            break;
                        }
                    } else {
                        if exists_in_tree || ((has_slash || starts_path) && ends_with_ext) {
                            best_match = Some((test_token.to_string(), test_trailing.clone(), current_sub.len()));
                            if !exists_in_tree || !test_trailing.is_empty() {
                                break;
                            }
                        } else if !test_trailing.is_empty() {
                            break;
                        }
                    }
                }

                if let Some((tok, trail, len)) = best_match {
                    raw_token = tok;
                    trailing = trail;
                    consumed_bytes = len;
                } else {
                    let first_word = candidate_line.split_whitespace().next().unwrap_or("");
                    if !first_word.is_empty() {
                        raw_token = first_word.to_string();
                        consumed_bytes = first_word.len();
                    }
                }
            }

            if raw_token.is_empty() {
                out.push('@');
                prev_char = Some('@');
                continue;
            }

            let target_idx = idx + 1 + consumed_bytes;
            while let Some(&(curr_idx, _)) = chars.peek() {
                if curr_idx < target_idx {
                    chars.next();
                } else {
                    break;
                }
            }

            let token = raw_token.as_str();

            if is_file_mention_in_tree(token, repo_root, file_tree_paths) {
                let (path_str, line_frag, line_display) = parse_line_fragment(token);
                let is_dir = path_str.ends_with('/') || path_str.ends_with('\\');
                let bare_path = path_str.trim_end_matches(['/', '\\']);
                let file_name = bare_path
                    .rsplit(['/', '\\'])
                    .next()
                    .filter(|s| !s.is_empty())
                    .unwrap_or(bare_path);
                let display_name = if is_dir {
                    format!("{file_name}/{line_display}")
                } else {
                    format!("{file_name}{line_display}")
                };

                let is_abs = path_str.starts_with('/')
                    || path_str.starts_with(r"\\")
                    || (path_str.len() >= 2
                        && path_str.as_bytes()[0].is_ascii_alphabetic()
                        && path_str.as_bytes()[1] == b':');
                let abs_path = if is_abs {
                    std::path::PathBuf::from(path_str)
                } else if let Some(root) = repo_root {
                    root.join(path_str)
                } else {
                    std::path::Path::new("/").join(path_str)
                };

                let base_url = crate::sys::path_to_file_url(&abs_path);
                let url = format!("{base_url}{line_frag}");
                let title = token.replace('"', "&quot;");
                out.push_str(&format!("[{display_name}]({url} \"{title}\")"));
                out.push_str(&trailing);
                prev_char = trailing.chars().next_back().or_else(|| ")".chars().next());
            } else {
                out.push('@');
                out.push_str(token);
                out.push_str(&trailing);
                prev_char = trailing.chars().next_back().or_else(|| token.chars().next_back());
            }
            continue;
        }

        out.push(c);
        prev_char = Some(c);
    }
    out
}

/// A resolved `@mention` written as `[@Name](hadron-mention:Name)` for inline rendering
/// by [`super::chat_tokens::ChatTokenPlugin`]. URL-encodes spaces/parentheses in the
/// link destination so CommonMark still parses display names cleanly while preserving
/// plain-text `@Name` for selection copy.
fn push_mention_link(out: &mut String, shown: &str) {
    let label = shown.replace('[', "\\[").replace(']', "\\]");
    let target = encode_file_url_path(shown);
    out.push_str(&format!(
        "[@{label}]({}{target})",
        super::chat_tokens::MENTION_SCHEME
    ));
}

/// Byte length of the `/command` name at the start of `rest` (the text just past the
/// `/`): an ASCII letter then `[A-Za-z0-9_-]*`. `None` when the next character makes it
/// a path (`/home/user`, `/etc.conf`) or would break the `**` emphasis around it (a
/// non-ASCII letter); a sentence-ending `.` (`run /plan.`) still counts.
fn command_token_len(rest: &str) -> Option<usize> {
    if !rest.chars().next()?.is_ascii_alphabetic() {
        return None;
    }
    let len = rest
        .find(|ch: char| !(ch.is_ascii_alphanumeric() || ch == '_' || ch == '-'))
        .unwrap_or(rest.len());
    let mut after = rest[len..].chars();
    match after.next() {
        Some('/') => None,
        Some('.') if after.next().is_some_and(|ch| ch.is_alphanumeric()) => None,
        Some(ch) if ch.is_alphanumeric() => None,
        _ => Some(len),
    }
}

fn encode_file_url_path(path: &str) -> String {
    crate::sys::encode_file_url_path(path)
}

fn parse_line_fragment(token: &str) -> (&str, String, String) {
    if let Some((p, num)) = token.rsplit_once(':') {
        if !num.is_empty() && num.chars().all(|c| c.is_ascii_digit()) {
            return (p, format!("#L{num}"), format!(":{num}"));
        }
    }
    if let Some((p, frag)) = token.split_once('#') {
        return (p, format!("#{frag}"), format!("#{frag}"));
    }
    (token, String::new(), String::new())
}

fn has_recognized_extension(path_str: &str) -> bool {
    let leaf = path_str.rsplit(['/', '\\', ' ']).next().unwrap_or(path_str);
    if let Some((stem, ext)) = leaf.rsplit_once('.') {
        !stem.is_empty()
            && !ext.is_empty()
            && ext.len() <= 10
            && ext.chars().all(|c| c.is_ascii_alphanumeric())
            && ext.chars().any(|c| c.is_ascii_alphabetic())
    } else {
        false
    }
}

/// Pure in-memory check whether `path_str` matches a file or directory in `file_tree_paths`
/// (avoiding synchronous UI-thread `Path::exists()` `stat()` calls).
fn in_file_tree(
    path_str: &str,
    repo_root: Option<&std::path::Path>,
    file_tree_paths: &[(String, bool)],
) -> bool {
    if file_tree_paths.is_empty() || path_str.is_empty() {
        return false;
    }
    let normalized = path_str.replace('\\', "/");
    let rel_owned: String;
    let rel: &str = if normalized.starts_with('/') || crate::wsl::is_wsl_unc_path(std::path::Path::new(path_str)) {
        let Some(root) = repo_root else {
            return false;
        };
        let Ok(stripped) = std::path::Path::new(path_str).strip_prefix(root) else {
            return false;
        };
        rel_owned = stripped.to_string_lossy().replace('\\', "/");
        &rel_owned
    } else {
        normalized.strip_prefix("./").unwrap_or(&normalized)
    };
    let bare = rel.trim_end_matches('/');
    if bare.is_empty() || bare == "." || bare == ".." {
        return false;
    }
    file_tree_paths.iter().any(|(entry, _)| {
        let entry_bare = entry.trim_end_matches(['/', '\\']);
        entry_bare == bare
            || (entry_bare.len() > bare.len()
                && entry_bare.as_bytes().get(bare.len()) == Some(&b'/')
                && entry_bare.starts_with(bare))
    })
}

fn is_file_mention_in_tree(
    token: &str,
    repo_root: Option<&std::path::Path>,
    file_tree_paths: &[(String, bool)],
) -> bool {
    let (path_str, _, _) = parse_line_fragment(token);
    if path_str.is_empty() || path_str == "." || path_str == ".." {
        return false;
    }
    if path_str.starts_with('/') || path_str.starts_with('~') || path_str.starts_with("./") || path_str.starts_with("../") {
        return true;
    }
    if path_str.contains('/') || path_str.contains('\\') {
        return true;
    }
    if path_str.starts_with('.') && path_str.len() > 1 && !path_str.chars().skip(1).all(|c| c == '.') {
        return true;
    }
    if let Some((stem, ext)) = path_str.rsplit_once('.') {
        if !stem.is_empty() && !ext.is_empty() && ext.len() <= 10 && ext.chars().all(|c| c.is_ascii_alphanumeric()) {
            return true;
        }
    }
    in_file_tree(path_str, repo_root, file_tree_paths)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::RosterRow;
    use hadron_lattice::QuarkState;

    #[test]
    fn file_mentions_with_spaces_resolve_to_encoded_markdown_links() {
        let root = std::path::Path::new("/workspace");

        // Mention with spaces in filename
        let resolved = resolve_mention_names(
            "See @assets/screenshots/Screenshot 2026-11-04 203117.png for details.",
            &[],
            Some(root),
        );
        assert_eq!(
            resolved,
            "See [Screenshot 2026-11-04 203117.png](file:///workspace/assets/screenshots/Screenshot%202026-11-04%20203117.png \"assets/screenshots/Screenshot 2026-11-04 203117.png\") for details."
        );

        // Parentheses and spaces in URL path
        let resolved_parens = resolve_mention_names(
            "Check @assets/screenshots/Screenshot (1) 2026.png!",
            &[],
            Some(root),
        );
        assert_eq!(
            resolved_parens,
            "Check [Screenshot (1) 2026.png](file:///workspace/assets/screenshots/Screenshot%20%281%29%202026.png \"assets/screenshots/Screenshot (1) 2026.png\")!"
        );

        // Quoted mention with spaces
        let resolved_quoted = resolve_mention_names(
            "Look at @\"assets/screenshots/Screenshot 2026-11-04 203117.png\"",
            &[],
            Some(root),
        );
        assert_eq!(
            resolved_quoted,
            "Look at [Screenshot 2026-11-04 203117.png](file:///workspace/assets/screenshots/Screenshot%202026-11-04%20203117.png \"assets/screenshots/Screenshot 2026-11-04 203117.png\")"
        );

        // Test click target decoding via sys::file_url_target
        let (target_path, line) = crate::sys::file_url_target("file:///workspace/assets/screenshots/Screenshot%202026-11-04%20203117.png").unwrap();
        assert_eq!(target_path, std::path::PathBuf::from("/workspace/assets/screenshots/Screenshot 2026-11-04 203117.png"));
        assert_eq!(line, None);
    }

    #[test]
    fn wsl_unc_and_windows_roots_emit_zero_backslash_rfc8089_links_that_survive_commonmark() {
        let wsl_root = std::path::Path::new(r"\\wsl.localhost\Ubuntu\home\Jake\dev\hadron");
        let resolved_dir = resolve_mention_names("Open @assets/ please", &[], Some(wsl_root));
        assert_eq!(
            resolved_dir,
            "Open [assets/](file:////wsl.localhost/Ubuntu/home/Jake/dev/hadron/assets/ \"assets/\") please"
        );
        assert!(
            !resolved_dir.contains('\\'),
            "WSL UNC markdown link must contain zero backslashes so CommonMark cannot eat them: {resolved_dir}"
        );

        let resolved_file = resolve_mention_names(
            "See @assets/Screenshot (1) 2026.png:15",
            &[],
            Some(wsl_root),
        );
        assert_eq!(
            resolved_file,
            "See [Screenshot (1) 2026.png:15](file:////wsl.localhost/Ubuntu/home/Jake/dev/hadron/assets/Screenshot%20%281%29%202026.png#L15 \"assets/Screenshot (1) 2026.png:15\")"
        );

        let resolved_quoted = resolve_mention_names(
            "See @\"assets/Screenshot (1) [final] 100%?.png:15\"",
            &[],
            Some(wsl_root),
        );
        assert_eq!(
            resolved_quoted,
            "See [Screenshot (1) [final] 100%?.png:15](file:////wsl.localhost/Ubuntu/home/Jake/dev/hadron/assets/Screenshot%20%281%29%20%5Bfinal%5D%20100%25%3F.png#L15 \"assets/Screenshot (1) [final] 100%?.png:15\")"
        );

        let win_root = std::path::Path::new(r"C:\Users\Jake\dev\hadron");
        let resolved_win = resolve_mention_names("Check @assets/demo.png", &[], Some(win_root));
        assert_eq!(
            resolved_win,
            "Check [demo.png](file:///C:/Users/Jake/dev/hadron/assets/demo.png \"assets/demo.png\")"
        );

        // Verify CommonMark AST round-trip via `markdown-rs` produces a URL that `file_url_target` decodes intact.
        let ast = markdown::to_mdast(&resolved_dir, &markdown::ParseOptions::gfm())
            .expect("valid markdown");
        let mut found_url = None;
        if let markdown::mdast::Node::Root(r) = ast {
            for child in r.children {
                if let markdown::mdast::Node::Paragraph(p) = child {
                    for inline in p.children {
                        if let markdown::mdast::Node::Link(l) = inline {
                            found_url = Some(l.url);
                        }
                    }
                }
            }
        }
        let parsed_url = found_url.expect("CommonMark must parse @assets/ link");
        let (decoded, line) = crate::sys::file_url_target(&parsed_url)
            .expect("parsed CommonMark URL must decode via file_url_target");
        assert_eq!(
            decoded,
            std::path::PathBuf::from(r"\\wsl.localhost\Ubuntu\home\Jake\dev\hadron\assets\")
        );
        assert_eq!(line, None);
    }

    #[test]
    fn test_parse_plan_progress() {
        let content = "\
# A Plan

### Task 1: First
- [x] **Step 1: Do the thing**
- [ ] Step 2: Do the other thing

### Task 2: Second
  - [X] Nested done step
  - [ ] Nested pending step
";
        let (total, completed, items) = parse_plan_progress(content);
        assert_eq!(total, 4);
        assert_eq!(completed, 2);
        assert_eq!(items.len(), 4);
        assert_eq!(items[0], ("Task 1: First — Step 1: Do the thing".to_string(), true));
        assert_eq!(items[1], ("Task 1: First — Step 2: Do the other thing".to_string(), false));
        assert!(items[2].1); // nested [X] counts as done
        assert!(!items[3].1);
    }

    #[test]
    fn test_parse_plan_progress_with_status() {
        let content = "\
# A Plan

### Task 1: First
- [x] Step 1: Landed (commit 3f1efd9e)
- [x] Step 1b: Landed multi-commit (commit 5e2f4101, e6daff91)
- [/] Step 2: In-branch
- [ ] Step 3: Pending

### Task 2: Second
- [x] Step 4: No commit hash (defaults to landed)
";
        let repo = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let (total, landed, branch, items) = parse_plan_progress_with_status(repo, content);
        assert_eq!(total, 5);
        assert_eq!(landed, 3);
        assert_eq!(branch, 1);
        assert_eq!(items.len(), 5);
        assert_eq!(items[0].1, StepStatus::MainLanded);
        assert_eq!(items[1].1, StepStatus::MainLanded);
        assert_eq!(items[2].1, StepStatus::BranchCompleted);
        assert_eq!(items[3].1, StepStatus::Pending);
        assert_eq!(items[4].1, StepStatus::MainLanded);
    }

    #[test]
    fn test_parse_plan_tasks() {
        let content = "\
# A Plan

### Task 1: First
- [x] **Step 1: Do the thing**
- [ ] Step 2: Do the other thing

### Task 2: Second
  - [X] Nested done step
  - [ ] Nested pending step
";
        let tasks = parse_plan_tasks(content);
        assert_eq!(tasks.len(), 2);
        assert_eq!(tasks[0].0, "Task 1: First");
        assert_eq!(tasks[0].1.len(), 2);
        assert_eq!(tasks[0].1[0], ("Step 1: Do the thing".to_string(), true));
        assert_eq!(tasks[0].1[1], ("Step 2: Do the other thing".to_string(), false));
        assert_eq!(tasks[1].0, "Task 2: Second");
        assert_eq!(tasks[1].1.len(), 2);
        assert_eq!(tasks[1].1[0], ("Nested done step".to_string(), true));
        assert_eq!(tasks[1].1[1], ("Nested pending step".to_string(), false));
    }

    #[test]
    fn test_first_incomplete_task() {
        let content = "\
### Task 1: First
- [x] Step 1
- [x] Step 2

### Task 2: Second
- [ ] Step 3

### Task 3: Third
- [ ] Step 4
";
        let tasks = parse_plan_tasks(content);
        let first_incomplete = tasks
            .iter()
            .find(|(_, steps)| steps.iter().any(|(_, done)| !*done))
            .map(|(name, _)| name.as_str());
        assert_eq!(first_incomplete, Some("Task 2: Second"));
    }

    #[test]
    fn test_parse_plan_overview_and_sections() {
        let content = "\
# Hadron Master Plan

- **Date**: 2026-08-19
- **Status**: In Planning

## Overview & Architecture

This is the overview description for the master plan.
It outlines 20 new capabilities across the swarm.

## Roadmap & Index

Some table notes.

## Phase 1: Nucleus & Quick DX
- [x] Task 1.1: Context Breadcrumbs
- [ ] Task 1.2: REPL Overlay

## Phase 2: Observability
- [ ] Task 2.1: Plan DAG
";
        let overview = parse_plan_overview(content);
        assert!(overview.is_some());
        let ov = overview.unwrap();
        assert!(ov.contains("This is the overview description"));
        assert!(ov.contains("It outlines 20 new capabilities"));

        let tasks = parse_plan_tasks(content);
        assert_eq!(tasks.len(), 2);
        assert_eq!(tasks[0].0, "Phase 1: Nucleus & Quick DX");
        assert_eq!(tasks[0].1.len(), 2);
        assert_eq!(tasks[1].0, "Phase 2: Observability");
        assert_eq!(tasks[1].1.len(), 1);
    }

    fn opus_roster() -> Vec<RosterRow> {
        vec![RosterRow {
            id: "opus".to_string(),
            display_name: None,
            state: QuarkState::Excited,
            mode: hadron_lattice::Mode::Ask,
            mode_is_override: false,
            vendor: "anthropic".to_string(),
            model: "Claude Opus 4.6".to_string(),
            flavor: Some(hadron_lattice::Flavor::Worker),
            transport: hadron_lattice::Transport::Cli,
            effort: None,
            enabled: true,
            adopted: true,
            tokens: 0,
            unknown_turns: 0,
        }]
    }

    /// `/toggle @Sonnet` must find the seat the human NAMED, not only the id the field
    /// keys on — the chamber shows `@Sonnet` and never `@acp-claude-2`, so an id-only
    /// match would reject the one spelling the UI ever displays.
    #[test]
    fn a_seat_resolves_by_display_name_by_id_and_with_or_without_the_sigil() {
        let mut roster = opus_roster();
        roster[0].id = "acp-claude-2".to_string();
        roster[0].display_name = Some("Sonnet".to_string());

        for typed in ["@Sonnet", "Sonnet", "@sonnet", "@acp-claude-2", "acp-claude-2", " @Sonnet "] {
            assert_eq!(
                seat_by_mention(&roster, typed).map(|r| r.id.as_str()),
                Some("acp-claude-2"),
                "{typed:?} names this seat",
            );
        }
    }

    /// An empty or unmatched target must be `None`, not the first row: `/toggle` with a
    /// typo would otherwise silently park whichever quark happens to sort first.
    #[test]
    fn an_unknown_or_empty_target_resolves_to_nothing() {
        let roster = opus_roster();
        for typed in ["", "@", "   ", "@nobody", "opu"] {
            assert!(seat_by_mention(&roster, typed).is_none(), "{typed:?} names no seat");
        }
    }

    /// The inline `hadron-mention:` markdown link a resolved `@name` is rewritten to.
    fn mention(name: &str) -> String {
        format!("[@{name}](hadron-mention:{})", encode_file_url_path(name))
    }

    /// The inline `hadron-cmd:` markdown link a bare `/cmd` is rewritten to.
    fn cmd(name: &str) -> String {
        format!("[/{name}](hadron-cmd:{name})")
    }

    /// Resolved `@mention`s and bare `/command`s become inline markdown tokens rendered by
    /// `ChatTokenPlugin` with foreground-only colors (no `<mark>` or `<span style=...>`);
    /// an unresolved non-file `@word` and plain text pass through untouched.
    #[test]
    fn mentions_and_commands_render_as_coloured_markdown() {
        assert_eq!(resolve_mention_names("Nothing to colour here.", &[], None), "Nothing to colour here.");
        assert_eq!(
            resolve_mention_names("Please run /plan and /grill-me today.", &[], None),
            format!("Please run {} and {} today.", cmd("plan"), cmd("grill-me"))
        );
        assert_eq!(resolve_mention_names("Hello @opus!", &opus_roster(), None), format!("Hello {}!", mention("opus")));
        assert_eq!(
            resolve_mention_names("@team and @orchestrator and @everyone", &[], None),
            format!("{} and {} and @everyone", mention("team"), mention("orchestrator"))
        );
    }

    /// `/command` colouring must leave paths and URLs alone, honour code spans, and still
    /// fire after `(`, `[`, quotes, at the start of text, and before sentence punctuation.
    #[test]
    fn commands_are_coloured_but_paths_and_code_are_not() {
        for untouched in [
            "see src/app.rs and /home/user and /etc.conf",
            "visit https://example.com/plan",
            "and/or 1/2 a / b",
            "`/plan` stays code",
            "```\n/plan\n```",
            "/42 is not a command",
        ] {
            assert_eq!(resolve_mention_names(untouched, &[], None), untouched, "{untouched:?}");
        }
        assert_eq!(resolve_mention_names("/release now", &[], None), format!("{} now", cmd("release")));
        assert_eq!(
            resolve_mention_names("(/plan) [/goal] \"/learn\" '/boost'", &[], None),
            format!("({}) [{}] \"{}\" '{}'", cmd("plan"), cmd("goal"), cmd("learn"), cmd("boost"))
        );
        assert_eq!(resolve_mention_names("Run /plan.", &[], None), format!("Run {}.", cmd("plan")));
    }

    /// A mention typed or stored by its raw seat id (e.g. `@acp-claude-2`) must be rewritten
    /// to `[@Sonnet](hadron-mention:Sonnet)` when a display name is set — matching still keys on
    /// the id, only the shown text changes.
    #[test]
    fn a_mention_by_raw_id_resolves_to_the_display_name() {
        let roster = vec![RosterRow {
            id: "acp-claude-2".to_string(),
            display_name: Some("Sonnet".to_string()),
            state: QuarkState::Excited,
            mode: hadron_lattice::Mode::Ask,
            mode_is_override: false,
            vendor: "anthropic".to_string(),
            model: "claude-sonnet-5".to_string(),
            flavor: Some(hadron_lattice::Flavor::Worker),
            transport: hadron_lattice::Transport::Acp,
            effort: None,
            enabled: true,
            adopted: true,
            tokens: 0,
            unknown_turns: 0,
        }];

        assert_eq!(
            resolve_mention_names("Hello @acp-claude-2!", &roster, None),
            format!("Hello {}!", mention("Sonnet"))
        );
        // Trailing words after the mention are preserved.
        assert_eq!(
            resolve_mention_names("@acp-claude-2 please review", &roster, None),
            format!("{} please review", mention("Sonnet"))
        );
        // Mentioning by the display name itself is already resolved, unchanged.
        assert_eq!(
            resolve_mention_names("Hello @Sonnet!", &roster, None),
            format!("Hello {}!", mention("Sonnet"))
        );
        // Mentioning @human resolves to the human's display name when provided (including spaces).
        assert_eq!(
            resolve_mention_names_with_human("Hi @human, @acp-claude-2 is ready.", &roster, None, Some("Alice")),
            format!("Hi {}, {} is ready.", mention("Alice"), mention("Sonnet"))
        );
        assert_eq!(
            resolve_mention_names_with_human("Hi @human!", &[], None, Some("Alice Doe")),
            "Hi [@Alice Doe](hadron-mention:Alice%20Doe)!"
        );
    }

    /// File mentions like `@path/to/some/file.md` or `@src/main.rs:123` must be rewritten
    /// into clean markdown links (`[file.md](file:///... "path/to/some/file.md")`) with no
    /// HTML `<span style=...>` wrappers; `ChatTokenPlugin` colors them amber and shows the tooltip.
    #[test]
    fn file_mentions_resolve_to_interactive_markdown_links_with_tooltips() {
        let root = std::path::Path::new("/workspace");

        // Relative file path with directory
        assert_eq!(
            resolve_mention_names("@path/to/some/file.md", &[], Some(root)),
            "[file.md](file:///workspace/path/to/some/file.md \"path/to/some/file.md\")"
        );

        // Root file
        assert_eq!(
            resolve_mention_names("@Cargo.toml", &[], Some(root)),
            "[Cargo.toml](file:///workspace/Cargo.toml \"Cargo.toml\")"
        );

        // Dotfile
        assert_eq!(
            resolve_mention_names("@.gitignore", &[], Some(root)),
            "[.gitignore](file:///workspace/.gitignore \".gitignore\")"
        );

        // File with line number
        assert_eq!(
            resolve_mention_names("@src/main.rs:123", &[], Some(root)),
            "[main.rs:123](file:///workspace/src/main.rs#L123 \"src/main.rs:123\")"
        );

        // File with hash fragment
        assert_eq!(
            resolve_mention_names("@src/lib.rs#L42", &[], Some(root)),
            "[lib.rs#L42](file:///workspace/src/lib.rs#L42 \"src/lib.rs#L42\")"
        );

        // Absolute path
        assert_eq!(
            resolve_mention_names("@/home/user/project/Cargo.lock", &[], Some(root)),
            "[Cargo.lock](file:///home/user/project/Cargo.lock \"/home/user/project/Cargo.lock\")"
        );

        // Directory mention
        assert_eq!(
            resolve_mention_names("@crates/hadron-chamber/", &[], Some(root)),
            "[hadron-chamber/](file:///workspace/crates/hadron-chamber/ \"crates/hadron-chamber/\")"
        );

        // Trailing sentence punctuation is preserved outside the link
        assert_eq!(
            resolve_mention_names("Check @src/main.rs. And (@crates/Cargo.toml), see @file.md!", &[], Some(root)),
            "Check [main.rs](file:///workspace/src/main.rs \"src/main.rs\"). And ([Cargo.toml](file:///workspace/crates/Cargo.toml \"crates/Cargo.toml\")), see [file.md](file:///workspace/file.md \"file.md\")!"
        );

        // Mixed with quark mentions
        let roster = vec![RosterRow {
            id: "acp-claude-2".to_string(),
            display_name: Some("Sonnet".to_string()),
            ..opus_roster().pop().unwrap()
        }];
        let mixed = resolve_mention_names(
            "Hey @acp-claude-2, please look at @crates/hadron-chamber/src/app/mod.rs:50",
            &roster,
            Some(root),
        );
        assert_eq!(
            mixed,
            format!(
                "Hey {}, please look at [mod.rs:50](file:///workspace/crates/hadron-chamber/src/app/mod.rs#L50 \"crates/hadron-chamber/src/app/mod.rs:50\")",
                mention("Sonnet")
            )
        );
        assert!(!mixed.contains("<mark") && !mixed.contains("<span"));
    }

    #[test]
    fn test_strip_inner_backticks_and_style_links() {
        // Web link with backticks inside label
        assert_eq!(
            resolve_mention_names("See [`symbol_name`](https://example.com/doc) for details", &[], None),
            "See [symbol_name](https://example.com/doc) for details"
        );
        // File link with backticks inside label
        assert_eq!(
            resolve_mention_names("Open [`terminal_pane`](file:///path/to/terminal.rs#L20)", &[], None),
            "Open [terminal_pane](file:///path/to/terminal.rs#L20)"
        );
        // Plain file link without backticks
        assert_eq!(
            resolve_mention_names("Check [config.rs](file:///path/to/config.rs)", &[], None),
            "Check [config.rs](file:///path/to/config.rs)"
        );
    }

    #[test]
    fn email_addresses_are_not_treated_as_mentions() {
        assert_eq!(
            resolve_mention_names("Contact support@hadron.dev for help.", &[], None),
            "Contact support@hadron.dev for help."
        );
    }

    /// Resolution must not fire inside inline code or a fenced block: a `@seat-id` or file mention
    /// there is literal text a human wrote, not a mention to rename.
    #[test]
    fn resolution_is_suppressed_inside_code() {
        let roster = vec![RosterRow {
            id: "acp-claude-2".to_string(),
            display_name: Some("Sonnet".to_string()),
            ..opus_roster().pop().unwrap()
        }];

        assert_eq!(
            resolve_mention_names("Here is `@acp-claude-2` and `@src/main.rs` inline.", &roster, None),
            "Here is `@acp-claude-2` and `@src/main.rs` inline."
        );
        assert_eq!(
            resolve_mention_names("```\n@acp-claude-2\n@src/main.rs\n```", &roster, None),
            "```\n@acp-claude-2\n@src/main.rs\n```"
        );
        // Inside code stays literal; outside resolves in the same string.
        assert_eq!(
            resolve_mention_names("`@acp-claude-2` then @acp-claude-2 with @src/main.rs.", &roster, None),
            format!(
                "`@acp-claude-2` then {} with [main.rs](file:///src/main.rs \"src/main.rs\").",
                mention("Sonnet")
            )
        );
    }

    #[test]
    fn markdown_cache_invalidates_on_body_change_or_clear() {
        let mut cache = std::collections::HashMap::<usize, (String, String)>::new();
        let roster = vec![RosterRow {
            id: "acp-claude-2".to_string(),
            display_name: Some("Sonnet".to_string()),
            ..opus_roster().pop().unwrap()
        }];

        // Render index 0 with initial body
        let body1 = "Hello @acp-claude-2";
        let res1 = match cache.get(&0) {
            Some((b, c)) if b == body1 => c.clone(),
            _ => {
                let content = resolve_mention_names(body1, &roster, None);
                cache.insert(0, (body1.to_string(), content.clone()));
                content
            }
        };
        assert_eq!(res1, format!("Hello {}", mention("Sonnet")));

        // Index 0 reused with new body
        let body2 = "I'm Copilot";
        let res2 = match cache.get(&0) {
            Some((b, c)) if b == body2 => c.clone(),
            _ => {
                let content = resolve_mention_names(body2, &roster, None);
                cache.insert(0, (body2.to_string(), content.clone()));
                content
            }
        };
        assert_eq!(res2, "I'm Copilot");

        // Clear resets all cache entries
        cache.clear();
        assert!(cache.is_empty());
    }

    #[test]
    fn format_markdown_callouts_formats_all_alert_types() {
        let input = "> [!NOTE]\n> This is a note.\n\n> [!TIP] Pro Tip\n> This is a tip.\n\n> [!WARNING]\n> Watch out!\n\n> [!IMPORTANT]\n> Critical info.\n\n> [!CAUTION]\n> Danger!";
        let formatted = format_markdown_callouts(input);
        assert_eq!(
            formatted,
            "> **Note:**\n> This is a note.\n\n> **Tip: Pro Tip**\n> This is a tip.\n\n> **Warning:**\n> Watch out!\n\n> **Important:**\n> Critical info.\n\n> **Caution:**\n> Danger!"
        );

        // Code block callout suppression
        let code_input = "```markdown\n> [!NOTE]\n> Inside code\n```\n> [!NOTE]\n> Outside code";
        let code_formatted = format_markdown_callouts(code_input);
        assert_eq!(
            code_formatted,
            "```markdown\n> [!NOTE]\n> Inside code\n```\n> **Note:**\n> Outside code"
        );
    }

    #[test]
    fn in_memory_file_tree_resolves_extensionless_and_spaced_mentions_without_disk_stat() {
        let root = std::path::Path::new("/nonexistent-workspace-for-test");
        let tree = vec![
            ("Makefile".to_string(), false),
            ("docs/My Notes".to_string(), false),
            ("crates/hadron-chamber/src/lib.rs".to_string(), false),
        ];

        assert_eq!(
            resolve_mention_names_with_files("Check @Makefile and @crates and @unknownword", &[], Some(root), None, &tree),
            "Check [Makefile](file:///nonexistent-workspace-for-test/Makefile \"Makefile\") and [crates](file:///nonexistent-workspace-for-test/crates \"crates\") and @unknownword"
        );

        assert_eq!(
            resolve_mention_names_with_files("Read @docs/My Notes please", &[], Some(root), None, &tree),
            "Read [My Notes](file:///nonexistent-workspace-for-test/docs/My%20Notes \"docs/My Notes\") please"
        );
    }

    #[test]
    fn callout_fences_resolve_inner_mentions_commands_and_files_while_keeping_code_fences_literal() {
        let root = std::path::Path::new("/workspace");
        let roster = vec![RosterRow {
            id: "acp-claude-2".to_string(),
            display_name: Some("Sonnet".to_string()),
            ..opus_roster().pop().unwrap()
        }];

        let input = "\
```warning Breaking Change
Notify @acp-claude-2 to run /plan on @src/main.rs and keep `@acp-claude-2` literal.
```

```rust
// @acp-claude-2 /plan @src/main.rs must stay untouched inside code fences
```

> [!WARNING] Heads up
> Ask @acp-claude-2 about /release";

        let resolved = resolve_mention_names(input, &roster, Some(root));
        assert!(resolved.starts_with("```warning Breaking Change\n"));
        assert!(resolved.contains(&format!("Notify {}", mention("Sonnet"))));
        assert!(resolved.contains(&format!("run {}", cmd("plan"))));
        assert!(resolved.contains("[main.rs](file:///workspace/src/main.rs \"src/main.rs\")"));
        assert!(resolved.contains("keep `@acp-claude-2` literal."));
        assert!(resolved.contains("// @acp-claude-2 /plan @src/main.rs must stay untouched"));
        // GFM alert marker is preserved verbatim for StyleBlockPlugin instead of being rewritten to `**Warning:**`.
        assert!(resolved.contains("> [!WARNING] Heads up"));
        assert!(resolved.contains(&format!("> Ask {} about {}", mention("Sonnet"), cmd("release"))));
    }

    #[test]
    fn callout_and_code_fences_handle_non_line_start_and_blockquoted_backticks() {
        let roster = vec![RosterRow {
            id: "acp-claude-2".to_string(),
            display_name: Some("Sonnet".to_string()),
            ..opus_roster().pop().unwrap()
        }];

        // 1. Unmatched non-line-start triple backticks inside a callout must not poison subsequent mentions.
        let unmatched_in_callout = "\
```note
Use ``` for fences.
Ping @acp-claude-2 here.
```";
        let resolved1 = resolve_mention_names(unmatched_in_callout, &roster, None);
        assert!(
            resolved1.contains(&format!("Ping {} here.", mention("Sonnet"))),
            "unmatched mid-line ``` inside callout must not swallow mentions: {resolved1}"
        );

        // 2. Matched inline triple-backtick code span inside a callout suppresses only its interior.
        let inline_span_in_callout = "\
```note
Literal ```@acp-claude-2``` then real @acp-claude-2.
```";
        let resolved2 = resolve_mention_names(inline_span_in_callout, &roster, None);
        assert!(
            resolved2.contains("Literal ```@acp-claude-2``` then real ")
                && resolved2.contains(&mention("Sonnet")),
            "inline ``` span inside callout must suppress only its interior: {resolved2}"
        );

        // 3. Blockquoted code fence inside a callout/GFM alert suppresses mentions inside and resumes after.
        let blockquoted_fence = "\
> [!NOTE]
> ```rust
> // @acp-claude-2 inside quoted code fence
> ```
> Ping @acp-claude-2 after.";
        let resolved3 = resolve_mention_names(blockquoted_fence, &roster, None);
        assert!(
            resolved3.contains("// @acp-claude-2 inside quoted code fence"),
            "quoted code fence inside alert must remain literal: {resolved3}"
        );
        assert!(
            resolved3.contains(&format!("> Ping {} after.", mention("Sonnet"))),
            "mentions after quoted code fence must resolve: {resolved3}"
        );

        // 4. Non-line-start triple backticks inside a normal code fence must not prematurely close it.
        let mid_line_in_code = "\
```rust
let s = \"```\";
// @acp-claude-2 still inside code fence
```
After @acp-claude-2.";
        let resolved4 = resolve_mention_names(mid_line_in_code, &roster, None);
        assert!(
            resolved4.contains("// @acp-claude-2 still inside code fence"),
            "mid-line ``` must not close normal code fence: {resolved4}"
        );
        assert!(
            resolved4.contains(&format!("After {}.", mention("Sonnet"))),
            "mentions after closing fence must resolve: {resolved4}"
        );
    }
}

