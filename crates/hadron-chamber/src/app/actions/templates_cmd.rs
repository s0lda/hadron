//! `/template` slash-command parsing, off-thread execution, and non-waking
//! notice formatting for reusable prompt templates (`.hadron/templates/` and
//! `~/.hadron/templates/`).

use std::collections::BTreeMap;
use std::path::Path;

use hadron_lattice::templates::{
    self, PromptTemplate, TemplateScope,
};

use super::*;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum TemplateCommandOutcome {
    /// Posted as `Actor::Gluon` with `to: None` (never wakes quarks).
    Notice(String),
    /// Posted as `Actor::Human` with `to: None` (routes via `@mentions`).
    PostHumanTurn(String),
}

fn usage_text() -> String {
    "Usage: `/template [list | show <slug> | save [--global] <slug> <body> | delete [--global] <slug> | use <slug> [key=val ...]]`"
        .to_string()
}

fn sanitize_inline(raw: &str) -> String {
    raw.replace(['\r', '\n'], " ").replace('`', "'").trim().to_string()
}

fn fenced_markdown_block(raw: &str) -> String {
    // Pick a fence longer than any run of backticks inside `raw`.
    let mut max_run = 2usize;
    let mut cur = 0usize;
    for b in raw.bytes() {
        if b == b'`' {
            cur += 1;
            max_run = max_run.max(cur);
        } else {
            cur = 0;
        }
    }
    let fence = "`".repeat(max_run + 1);
    format!("{fence}markdown\n{}\n{fence}", raw.trim_end_matches('\n'))
}

fn split_scope_flag(rest: &str) -> (TemplateScope, &str) {
    let trimmed = rest.trim_start();
    if let Some(after) = trimmed.strip_prefix("--global") {
        if after.is_empty() || after.starts_with(char::is_whitespace) {
            return (TemplateScope::Global, after.trim_start());
        }
    }
    if let Some(after) = trimmed.strip_prefix("-g") {
        if after.is_empty() || after.starts_with(char::is_whitespace) {
            return (TemplateScope::Global, after.trim_start());
        }
    }
    (TemplateScope::Repo, trimmed)
}

fn format_vars_summary(tmpl: &PromptTemplate) -> String {
    let discovered = templates::discover_vars(&tmpl.body);
    let mut labels = Vec::new();
    for (name, default) in discovered {
        match default {
            Some(d) => labels.push(format!("`{name}|{}`", sanitize_inline(&d))),
            None => labels.push(format!("`{name}`")),
        }
    }
    for declared in &tmpl.meta.vars {
        let already = labels.iter().any(|l| {
            l == &format!("`{declared}`") || l.starts_with(&format!("`{declared}|"))
        });
        if !already {
            labels.push(format!("`{declared}`"));
        }
    }
    if labels.is_empty() {
        "—".to_string()
    } else {
        labels.join(", ")
    }
}

/// Parse `key=val` arguments for `/template use <slug> [key=val ...]`.
/// Supports single-quoted and double-quoted values containing spaces.
pub(super) fn parse_template_use_vars(input: &str) -> Result<BTreeMap<String, String>, String> {
    let mut vars = BTreeMap::new();
    let mut rest = input.trim();

    while !rest.is_empty() {
        let Some(eq_idx) = rest.find('=') else {
            return Err(format!(
                "Invalid variable argument `{}`. Expected `key=value`.",
                sanitize_inline(rest)
            ));
        };
        let key = rest[..eq_idx].trim();
        if key.is_empty()
            || !key
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        {
            return Err(format!(
                "Invalid variable name `{}`. Use ASCII letters, digits, `_`, or `-`.",
                sanitize_inline(key)
            ));
        }

        let after_eq = &rest[eq_idx + 1..];
        let (value, next_rest) = if let Some(quote) = after_eq.chars().next().filter(|&c| c == '"' || c == '\'') {
            let inner = &after_eq[quote.len_utf8()..];
            let Some(close_idx) = inner.find(quote) else {
                return Err(format!("Unclosed quote in value for variable `{key}`."));
            };
            let val = inner[..close_idx].to_string();
            let tail = &inner[close_idx + quote.len_utf8()..];
            if !tail.is_empty() && !tail.starts_with(char::is_whitespace) {
                return Err(format!("Unexpected characters after closing quote for variable `{key}`."));
            }
            (val, tail.trim_start())
        } else {
            let end_idx = after_eq.find(char::is_whitespace).unwrap_or(after_eq.len());
            (after_eq[..end_idx].to_string(), after_eq[end_idx..].trim_start())
        };

        vars.insert(key.to_string(), value);
        rest = next_rest;
    }

    Ok(vars)
}

fn format_template_list(templates_list: &[PromptTemplate]) -> String {
    if templates_list.is_empty() {
        return "No prompt templates found in `.hadron/templates/` or `~/.hadron/templates/`. Use `/template save <slug> <body>` to create one.".to_string();
    }
    let mut lines = vec![
        format!("Prompt templates ({}):", templates_list.len()),
        String::new(),
        "| Slug | Scope | Target | Vars | Description |".to_string(),
        "|---|---|---|---|---|".to_string(),
    ];
    for t in templates_list {
        let target = t
            .meta
            .target
            .as_deref()
            .map(|s| format!("`@{}`", sanitize_inline(s)))
            .unwrap_or_else(|| "—".to_string());
        let desc = t
            .meta
            .description
            .as_deref()
            .map(sanitize_inline)
            .unwrap_or_else(|| "—".to_string());
        lines.push(format!(
            "| `{}` | `{}` | {} | {} | {} |",
            t.slug,
            t.scope.as_str(),
            target,
            format_vars_summary(t),
            desc
        ));
    }
    lines.push(String::new());
    lines.push("Run `/template use <slug> [key=val ...]` or `/template show <slug>`.".to_string());
    lines.join("\n")
}

/// Pure, directory-injected `/template` command executor (safe on background threads and tests).
pub(super) fn execute_template_command_in(
    repo_dir: &Path,
    global_dir: Option<&Path>,
    args: &str,
) -> TemplateCommandOutcome {
    let trimmed = args.trim();
    if trimmed.is_empty() {
        let list = templates::list_templates_in(repo_dir, global_dir);
        return TemplateCommandOutcome::Notice(format_template_list(&list));
    }

    let (sub, rest) = match trimmed.find(char::is_whitespace) {
        Some(idx) => (&trimmed[..idx], trimmed[idx..].trim_start()),
        None => (trimmed, ""),
    };

    match sub {
        "list" | "ls" => {
            let list = templates::list_templates_in(repo_dir, global_dir);
            TemplateCommandOutcome::Notice(format_template_list(&list))
        }
        "show" | "view" => {
            let slug = rest.split_whitespace().next().unwrap_or("");
            if slug.is_empty() {
                return TemplateCommandOutcome::Notice("Usage: `/template show <slug>`".to_string());
            }
            match templates::load_template_in(repo_dir, global_dir, slug) {
                Ok(Some(tmpl)) => {
                    let target = tmpl
                        .meta
                        .target
                        .as_deref()
                        .map(|s| format!("`@{}`", sanitize_inline(s)))
                        .unwrap_or_else(|| "—".to_string());
                    let desc = tmpl
                        .meta
                        .description
                        .as_deref()
                        .map(sanitize_inline)
                        .unwrap_or_else(|| "—".to_string());
                    TemplateCommandOutcome::Notice(format!(
                        "Template `{}` (scope: `{}`, target: {}, vars: {})\nDescription: {}\n\n{}",
                        tmpl.slug,
                        tmpl.scope.as_str(),
                        target,
                        format_vars_summary(&tmpl),
                        desc,
                        fenced_markdown_block(&tmpl.raw)
                    ))
                }
                Ok(None) => TemplateCommandOutcome::Notice(format!(
                    "Template `{}` not found in `.hadron/templates/` or `~/.hadron/templates/`.",
                    sanitize_inline(slug)
                )),
                Err(e) => TemplateCommandOutcome::Notice(format!(
                    "Invalid template request: {}",
                    sanitize_inline(&e)
                )),
            }
        }
        "save" => {
            let (scope, after_flag) = split_scope_flag(rest);
            let Some(ws_idx) = after_flag.find(char::is_whitespace) else {
                return TemplateCommandOutcome::Notice(
                    "Usage: `/template save [--global] <slug> <body>`".to_string(),
                );
            };
            let slug = after_flag[..ws_idx].trim();
            let raw_body = after_flag[ws_idx..].trim_start_matches([' ', '\t', '\r', '\n']);
            if raw_body.trim().is_empty() {
                return TemplateCommandOutcome::Notice(
                    "Usage: `/template save [--global] <slug> <body>` (body must not be empty)."
                        .to_string(),
                );
            }
            let target_dir = match scope {
                TemplateScope::Repo => repo_dir,
                TemplateScope::Global => match global_dir {
                    Some(d) => d,
                    None => {
                        return TemplateCommandOutcome::Notice(
                            "Cannot resolve global `~/.hadron/templates/` directory.".to_string(),
                        );
                    }
                },
            };
            match templates::save_template_in(target_dir, scope, slug, raw_body) {
                Ok(saved) => TemplateCommandOutcome::Notice(format!(
                    "Saved template `{}` to `{}` scope (vars: {}). Run `/template use {}` to invoke.",
                    saved.slug,
                    saved.scope.as_str(),
                    format_vars_summary(&saved),
                    saved.slug
                )),
                Err(e) => TemplateCommandOutcome::Notice(format!(
                    "Failed to save template: {}",
                    sanitize_inline(&e)
                )),
            }
        }
        "delete" | "rm" | "remove" => {
            let (scope, after_flag) = split_scope_flag(rest);
            let slug = after_flag.split_whitespace().next().unwrap_or("");
            if slug.is_empty() {
                return TemplateCommandOutcome::Notice(
                    "Usage: `/template delete [--global] <slug>`".to_string(),
                );
            }
            let target_dir = match scope {
                TemplateScope::Repo => repo_dir,
                TemplateScope::Global => match global_dir {
                    Some(d) => d,
                    None => {
                        return TemplateCommandOutcome::Notice(
                            "Cannot resolve global `~/.hadron/templates/` directory.".to_string(),
                        );
                    }
                },
            };
            match templates::delete_template_in(target_dir, slug) {
                Ok(true) => TemplateCommandOutcome::Notice(format!(
                    "Deleted template `{}` from `{}` scope.",
                    sanitize_inline(slug),
                    scope.as_str()
                )),
                Ok(false) => {
                    if scope == TemplateScope::Repo
                        && matches!(
                            templates::load_template_in(repo_dir, global_dir, slug),
                            Ok(Some(t)) if t.scope == TemplateScope::Global
                        )
                    {
                        TemplateCommandOutcome::Notice(format!(
                            "Template `{}` not found in repo scope (`.hadron/templates/`). It exists in global scope — run `/template delete --global {}`.",
                            sanitize_inline(slug),
                            sanitize_inline(slug)
                        ))
                    } else {
                        TemplateCommandOutcome::Notice(format!(
                            "Template `{}` not found in `{}` scope.",
                            sanitize_inline(slug),
                            scope.as_str()
                        ))
                    }
                }
                Err(e) => TemplateCommandOutcome::Notice(format!(
                    "Failed to delete template: {}",
                    sanitize_inline(&e)
                )),
            }
        }
        "use" => {
            let (slug, var_tail) = match rest.find(char::is_whitespace) {
                Some(idx) => (&rest[..idx], rest[idx..].trim_start()),
                None => (rest, ""),
            };
            if slug.is_empty() {
                return TemplateCommandOutcome::Notice(
                    "Usage: `/template use <slug> [key=val ...]`".to_string(),
                );
            }
            let vars = match parse_template_use_vars(var_tail) {
                Ok(v) => v,
                Err(e) => return TemplateCommandOutcome::Notice(e),
            };
            match templates::load_template_in(repo_dir, global_dir, slug) {
                Ok(Some(tmpl)) => match templates::render_template(&tmpl, &vars) {
                    Ok(rendered) => {
                        let msg = templates::format_rendered_message(&rendered);
                        TemplateCommandOutcome::PostHumanTurn(msg)
                    }
                    Err(err) => {
                        let examples: Vec<String> =
                            err.missing.iter().map(|k| format!("{k}=<value>")).collect();
                        TemplateCommandOutcome::Notice(format!(
                            "Cannot render template `{}` — missing required variable(s): {}. Usage: `/template use {} {}`",
                            err.slug,
                            err.missing.iter().map(|m| format!("`{m}`")).collect::<Vec<_>>().join(", "),
                            err.slug,
                            examples.join(" ")
                        ))
                    }
                },
                Ok(None) => TemplateCommandOutcome::Notice(format!(
                    "Template `{}` not found in `.hadron/templates/` or `~/.hadron/templates/`. Run `/template list` to see available templates.",
                    sanitize_inline(slug)
                )),
                Err(e) => TemplateCommandOutcome::Notice(format!(
                    "Invalid template request: {}",
                    sanitize_inline(&e)
                )),
            }
        }
        _ => TemplateCommandOutcome::Notice(usage_text()),
    }
}

impl Chamber {
    /// Handle `/template` strictly off-thread on GPUI's background executor.
    pub(in crate::app) fn handle_template_command(&mut self, args: &str, cx: &mut Context<Self>) {
        let repo_root = crate::vcs::repo_root_of(&self.path).to_path_buf();
        let args_owned = args.to_string();
        cx.spawn(async move |this, cx| {
            let outcome = cx
                .background_executor()
                .spawn(async move {
                    let repo_dir = templates::repo_templates_dir(&repo_root);
                    let global_dir = templates::global_templates_dir();
                    execute_template_command_in(&repo_dir, global_dir.as_deref(), &args_owned)
                })
                .await;
            let _ = this.update(cx, |chamber, cx| match outcome {
                TemplateCommandOutcome::Notice(body) => {
                    chamber.post_chat_message(Actor::Gluon, body, cx);
                }
                TemplateCommandOutcome::PostHumanTurn(body) => {
                    chamber.post_chat_message(Actor::Human, body, cx);
                }
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_template_use_vars_supports_bare_and_quoted_values() {
        let vars =
            parse_template_use_vars(r#"branch=main scope="auth and crypto" note='it works'"#)
                .unwrap();
        assert_eq!(vars.get("branch").map(String::as_str), Some("main"));
        assert_eq!(
            vars.get("scope").map(String::as_str),
            Some("auth and crypto")
        );
        assert_eq!(vars.get("note").map(String::as_str), Some("it works"));

        assert!(parse_template_use_vars("no_equals").is_err());
        assert!(parse_template_use_vars("scope=\"unclosed").is_err());
        assert!(parse_template_use_vars("bad.key=1").is_err());
    }

    #[test]
    fn execute_template_command_round_trips_list_show_save_use_delete() {
        let tmp = tempfile::tempdir().unwrap();
        let repo_dir = tmp.path().join("repo").join(".hadron").join("templates");
        let global_dir = tmp.path().join("home").join(".hadron").join("templates");

        // Empty list is a non-waking notice.
        match execute_template_command_in(&repo_dir, Some(&global_dir), "list") {
            TemplateCommandOutcome::Notice(msg) => {
                assert!(!msg.trim_start().starts_with('@'));
                assert!(msg.contains("No prompt templates found"));
            }
            other => panic!("expected Notice, got {other:?}"),
        }

        // Save multiline template with YAML front-matter.
        let save_args = "save sec-audit\n---\ndescription: Security audit\ntarget: reviewer\nvars: [branch]\n---\n/security-review {{branch}} focusing on {{focus|input validation}}";
        match execute_template_command_in(&repo_dir, Some(&global_dir), save_args) {
            TemplateCommandOutcome::Notice(msg) => {
                assert!(msg.contains("Saved template `sec-audit`"));
                assert!(msg.contains("repo"));
            }
            other => panic!("expected Notice, got {other:?}"),
        }

        // List shows the saved template.
        match execute_template_command_in(&repo_dir, Some(&global_dir), "") {
            TemplateCommandOutcome::Notice(msg) => {
                assert!(msg.contains("`sec-audit`"));
                assert!(msg.contains("`@reviewer`"));
                assert!(msg.contains("Security audit"));
            }
            other => panic!("expected Notice, got {other:?}"),
        }

        // Show fences template body so mentions cannot wake quarks.
        match execute_template_command_in(&repo_dir, Some(&global_dir), "show sec-audit") {
            TemplateCommandOutcome::Notice(msg) => {
                assert!(!msg.trim_start().starts_with('@'));
                assert!(msg.contains("```markdown"));
                assert!(msg.contains("/security-review {{branch}}"));
            }
            other => panic!("expected Notice, got {other:?}"),
        }

        // Use missing required var returns non-waking error notice.
        match execute_template_command_in(&repo_dir, Some(&global_dir), "use sec-audit") {
            TemplateCommandOutcome::Notice(msg) => {
                assert!(msg.contains("missing required variable(s): `branch`"));
            }
            other => panic!("expected Notice, got {other:?}"),
        }

        // Use with required var posts human turn prepending @target.
        match execute_template_command_in(
            &repo_dir,
            Some(&global_dir),
            "use sec-audit branch=main",
        ) {
            TemplateCommandOutcome::PostHumanTurn(msg) => {
                assert_eq!(
                    msg,
                    "@reviewer /security-review main focusing on input validation"
                );
            }
            other => panic!("expected PostHumanTurn, got {other:?}"),
        }

        // Save global template and verify repo delete gives helpful global hint.
        assert!(matches!(
            execute_template_command_in(
                &repo_dir,
                Some(&global_dir),
                "save --global glob-triage Triage {{issue}}"
            ),
            TemplateCommandOutcome::Notice(_)
        ));
        match execute_template_command_in(&repo_dir, Some(&global_dir), "delete glob-triage") {
            TemplateCommandOutcome::Notice(msg) => {
                assert!(msg.contains("delete --global glob-triage"));
            }
            other => panic!("expected Notice, got {other:?}"),
        }
        match execute_template_command_in(
            &repo_dir,
            Some(&global_dir),
            "delete --global glob-triage",
        ) {
            TemplateCommandOutcome::Notice(msg) => {
                assert!(msg.contains("Deleted template `glob-triage` from `global` scope."));
            }
            other => panic!("expected Notice, got {other:?}"),
        }

        // Invalid traversal slug rejected cleanly.
        match execute_template_command_in(&repo_dir, Some(&global_dir), "save ../evil body") {
            TemplateCommandOutcome::Notice(msg) => {
                assert!(msg.contains("Failed to save template"));
            }
            other => panic!("expected Notice, got {other:?}"),
        }

        // Delete repo template.
        match execute_template_command_in(&repo_dir, Some(&global_dir), "delete sec-audit") {
            TemplateCommandOutcome::Notice(msg) => {
                assert!(msg.contains("Deleted template `sec-audit` from `repo` scope."));
            }
            other => panic!("expected Notice, got {other:?}"),
        }
    }

    #[test]
    fn template_use_does_not_double_prepend_target_when_body_starts_with_at() {
        let tmp = tempfile::tempdir().unwrap();
        let repo_dir = tmp.path().join("templates");
        execute_template_command_in(
            &repo_dir,
            None,
            "save direct\n---\ntarget: reviewer\n---\n@orchestrator handle {{topic}}",
        );
        match execute_template_command_in(&repo_dir, None, "use direct topic=release") {
            TemplateCommandOutcome::PostHumanTurn(msg) => {
                assert_eq!(msg, "@orchestrator handle release");
            }
            other => panic!("expected PostHumanTurn, got {other:?}"),
        }
    }
}
