//! Deterministic, zero-I/O session title inference and resolution (SSOT).
//!
//! Used by both `hadron-gluon` (to auto-emit non-waking `Kind::SessionName` events on
//! completed turns without ever overwriting manual human `/rename` events) and
//! `hadron-chamber` (to name all historical and live sessions consistently in the
//! Sessions menu, `/sessions`, `/clear`, and `/fork-field`).

use crate::{Actor, Event, Kind};

/// Maximum Unicode scalar values emitted for an inferred session title.
pub const MAX_SESSION_TITLE_CHARS: usize = 56;

/// Trivial single-word greetings and acknowledgements that should NOT become session titles
/// (they fall back cleanly to the session's formatted date/time).
const TRIVIAL_PHRASES: &[&str] = &[
    "hi",
    "hello",
    "hey",
    "yo",
    "ok",
    "okay",
    "yes",
    "no",
    "yep",
    "nope",
    "thanks",
    "thank you",
    "thx",
    "cool",
    "nice",
    "great",
    "good",
    "done",
    "test",
    "testing",
    "ping",
    "continue",
    "proceed",
    "go",
    "go ahead",
    "start",
    "sure",
    "lgtm",
];

/// Return the latest explicit, non-empty `Kind::SessionName` recorded in `events`.
pub fn explicit_session_name(events: &[Event]) -> Option<String> {
    events.iter().rev().find_map(|e| match &e.kind {
        Kind::SessionName { name } => {
            let trimmed = name.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.to_string())
            }
        }
        _ => None,
    })
}

/// Return `true` if a human explicitly named this session via `/rename`
/// (`Actor::Human` + non-empty `Kind::SessionName`). Automatic naming MUST never
/// overwrite a manual human name.
pub fn has_manual_session_name(events: &[Event]) -> bool {
    events.iter().any(|e| {
        e.from == Actor::Human
            && matches!(&e.kind, Kind::SessionName { name } if !name.trim().is_empty())
    })
}

/// Resolve the display name for a session: an explicit `Kind::SessionName` always wins,
/// otherwise fall back to deterministic [`infer_session_name`].
pub fn resolve_session_name(events: &[Event]) -> Option<String> {
    explicit_session_name(events).or_else(|| infer_session_name(events))
}

/// Decide whether `hadron-gluon` should auto-emit a `Kind::SessionName` event for `events`.
///
/// Returns `Some(title)` only when:
/// - No manual human `/rename` exists in `events`,
/// - [`infer_session_name`] produces a substantive title, and
/// - That title differs from the latest explicit `Kind::SessionName` (allowing an initial
///   auto-name to refine once a concrete plan slug or `**Done**` summary lands, while
///   remaining idempotent once stabilized).
pub fn should_emit_auto_session_name(events: &[Event]) -> Option<String> {
    if has_manual_session_name(events) {
        return None;
    }
    let inferred = infer_session_name(events)?;
    if explicit_session_name(events).as_deref() == Some(inferred.as_str()) {
        return None;
    }
    Some(inferred)
}

/// Deterministically infer a concise, human-readable title from a session's events.
///
/// Priority order:
/// 1. If the session is a workflow/sprint session (`/evolve`, `/plan`, `/brainstorm`) or
///    explicitly authored a dated plan under `.hadron/docs/plans/YYYY-MM-DD-<slug>.md`,
///    humanize the authored plan slug (e.g. `"Evolve: Declarative Project Gate Rules"`).
/// 2. Cleaned topic from the first substantive human `Kind::Message` (stripping leading
///    `@mentions`, workflow boilerplate, markdown/code-fence noise, and trivial greetings).
/// 3. Subsequent substantive human messages, a `**Done**: <summary>` headline from a
///    quark reply, or a substantive non-status scheduled/system message.
/// 4. `None` when no substantive content exists (callers fall back to timestamp display).
pub fn infer_session_name(events: &[Event]) -> Option<String> {
    let human_messages: Vec<&str> = events
        .iter()
        .filter(|e| e.from == Actor::Human)
        .filter_map(|e| match &e.kind {
            Kind::Message { body } => Some(body.as_str()),
            _ => None,
        })
        .collect();

    let first_human = human_messages.first().copied();
    let is_workflow_prompt = first_human.is_some_and(is_workflow_trigger_message);

    // 1. Authored plan slug wins for workflow/evolve sessions (so 10 bare
    //    `@orchestrator Let's /evolve` sessions get distinct sprint names) or whenever
    //    the session explicitly authored a dated plan file.
    if let Some(plan_title) = extract_authored_plan_title(events, is_workflow_prompt) {
        return Some(plan_title);
    }

    // 2. Clean the first substantive human message (or any later human message if the
    //    first was trivial/generic).
    let mut workflow_fallback: Option<String> = None;
    for msg in &human_messages {
        match clean_human_prompt(msg) {
            PromptTitle::Substantive(title) => return Some(title),
            PromptTitle::GenericWorkflow(label) => {
                if workflow_fallback.is_none() {
                    workflow_fallback = Some(label);
                }
            }
            PromptTitle::Trivial => {}
        }
    }

    // 3. If human messages were absent or pure boilerplate (e.g. bare `@orchestrator
    //    Let's /evolve` with no dated plan file, or a scheduled task), mine a concise
    //    `**Done**: <summary>` headline first, then preserve any human workflow fallback
    //    before falling back to scheduled/assign tasks (so live `Kind::Assign` echoes
    //    never shadow `"Evolve Sprint"`).
    if let Some(done_title) = extract_done_summary_title(events) {
        return Some(done_title);
    }
    if let Some(wf) = workflow_fallback {
        return Some(wf);
    }
    extract_scheduled_or_assign_title(events)
}

enum PromptTitle {
    Substantive(String),
    GenericWorkflow(String),
    Trivial,
}

fn is_workflow_trigger_message(body: &str) -> bool {
    let rest = strip_leading_mentions(body);
    let lower = rest.to_ascii_lowercase();
    lower.starts_with("/evolve")
        || lower.starts_with("let's /evolve")
        || lower.starts_with("lets /evolve")
        || lower.starts_with("let's evolve")
        || lower.starts_with("lets evolve")
        || lower.starts_with("/plan")
        || lower.starts_with("let's /plan")
        || lower.starts_with("/brainstorm")
        || lower.starts_with("/team-brainstorm")
        || lower.starts_with("let's brainstorm")
        || lower.starts_with("lets brainstorm")
        || lower.starts_with("let's /brainstorm")
}

/// Strip leading `@mention` tokens (`@orchestrator`, `@team`, `@agy`, etc.) and leading
/// `@path/to/file` attachment references, plus any immediately following `:` or `,`.
fn strip_leading_mentions(mut s: &str) -> &str {
    const ATTACHMENT_EXTS: &[&str] = &[
        ".png", ".jpg", ".jpeg", ".webp", ".gif", ".svg", ".md", ".rs", ".toml", ".json", ".txt",
        ".log", ".pdf",
    ];
    loop {
        s = s.trim_start();
        if !s.starts_with('@') {
            return s;
        }
        let after_at = &s[1..];
        let token_len = after_at
            .bytes()
            .take_while(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
            .count();
        if token_len == 0 {
            return s;
        }
        let rest_after_token = &after_at[token_len..];
        if rest_after_token.starts_with('/') || rest_after_token.starts_with('\\') {
            let line = after_at.split('\n').next().unwrap_or(after_at);
            let lower = line.to_ascii_lowercase();
            let earliest_end = ATTACHMENT_EXTS
                .iter()
                .filter_map(|ext| {
                    let pos = lower.find(ext)?;
                    if pos > 160 {
                        return None;
                    }
                    let end = pos + ext.len();
                    if end <= line.len()
                        && line.is_char_boundary(end)
                        && line[end..]
                            .chars()
                            .next()
                            .is_none_or(|c| c.is_whitespace() || matches!(c, ',' | ':' | ';' | ')'))
                    {
                        Some(end)
                    } else {
                        None
                    }
                })
                .min();
            s = match earliest_end {
                Some(end) => &after_at[end..],
                None => after_at
                    .find(char::is_whitespace)
                    .map(|idx| &after_at[idx..])
                    .unwrap_or(""),
            };
            s = s.trim_start_matches(|c: char| matches!(c, ':' | ','));
            continue;
        }
        s = rest_after_token.trim_start_matches(|c: char| matches!(c, ':' | ','));
    }
}

/// Match a case-insensitive ASCII prefix and return the remainder after optional
/// separator punctuation (`:`, `-`, `—`, `,`, whitespace).
fn strip_ci_prefix<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    if s.len() < prefix.len() {
        return None;
    }
    if !s.is_char_boundary(prefix.len()) {
        return None;
    }
    if !s[..prefix.len()].eq_ignore_ascii_case(prefix) {
        return None;
    }
    let rest = &s[prefix.len()..];
    // Require word boundary after prefix (either end of string or non-alphanumeric).
    if let Some(next) = rest.chars().next() {
        if next.is_alphanumeric() {
            return None;
        }
    }
    Some(rest.trim_start_matches(|c: char| c.is_whitespace() || matches!(c, ':' | '-' | '—' | ',')))
}

fn clean_human_prompt(raw: &str) -> PromptTitle {
    let after_mentions = strip_leading_mentions(raw);

    // Check workflow prefixes so we can both strip boilerplate and recognize bare triggers.
    const WORKFLOW_PREFIXES: &[(&str, &str)] = &[
        ("let's /evolve", "Evolve"),
        ("lets /evolve", "Evolve"),
        ("let's evolve", "Evolve"),
        ("lets evolve", "Evolve"),
        ("/evolve", "Evolve"),
        ("let's /brainstorm", "Brainstorm"),
        ("let's brainstorm", "Brainstorm"),
        ("lets brainstorm", "Brainstorm"),
        ("/team-brainstorm", "Brainstorm"),
        ("/brainstorm", "Brainstorm"),
        ("/grill-me", "Grill Me"),
        ("let's /debate", "Debate"),
        ("let's debate", "Debate"),
        ("lets debate", "Debate"),
        ("/debate", "Debate"),
        ("/team-debate", "Debate"),
        ("let's /debug", "Debug"),
        ("let's debug", "Debug"),
        ("lets debug", "Debug"),
        ("/debug", "Debug"),
    ];

    let mut workflow_tag: Option<&str> = None;
    let mut body = after_mentions;
    for &(prefix, tag) in WORKFLOW_PREFIXES {
        if let Some(rest) = strip_ci_prefix(after_mentions, prefix) {
            workflow_tag = Some(tag);
            body = rest;
            break;
        }
    }

    // For `/evolve` prompts, strip generic lead-in filler like "Please run standard evolve
    // but also focus on ..." so the actual focus topic surfaces at the front.
    if workflow_tag == Some("Evolve") {
        body = strip_evolve_filler(body);
    }

    let cleaned = sanitize_prose_to_title(body);
    if is_trivial_text(&cleaned) {
        return match workflow_tag {
            Some(tag) => PromptTitle::GenericWorkflow(format!("{tag} Sprint")),
            None => PromptTitle::Trivial,
        };
    }

    // If an `/evolve` prompt only asks for a generic timed run ("Please run `/evolve` for
    // next around 2 hours..."), treat it as generic workflow so plan-slug / Done-summary
    // extraction wins when available.
    if workflow_tag == Some("Evolve") && is_generic_evolve_filler(&cleaned) {
        return PromptTitle::GenericWorkflow("Evolve Sprint".to_string());
    }

    let combined = match workflow_tag {
        Some(tag) if !cleaned.to_ascii_lowercase().starts_with(&tag.to_ascii_lowercase()) => {
            format!("{tag}: {}", capitalize_first_ascii(&cleaned))
        }
        _ => cleaned,
    };
    PromptTitle::Substantive(truncate_title(&combined, MAX_SESSION_TITLE_CHARS))
}

fn strip_evolve_filler(mut s: &str) -> &str {
    const FILLERS: &[&str] = &[
        "please run standard evolve but also focus on",
        "please run standard evolve and also focus on",
        "please run standard evolve and in addition",
        "please run standard evolve and",
        "please run standard evolve",
        "please run regular /evolve and as addition, please also look into",
        "please run regular /evolve and as addition",
        "please run regular /evolve and",
        "please run regular evolve and",
        "please run standard evelove but also",
        "please run /evolve",
        "run standard evolve and",
        "run /evolve",
    ];
    for filler in FILLERS {
        if let Some(rest) = strip_ci_prefix(s, filler) {
            if !rest.is_empty() {
                s = rest;
                break;
            }
        }
    }
    s
}

fn is_generic_evolve_filler(cleaned: &str) -> bool {
    let lower = cleaned.to_ascii_lowercase();
    (lower.contains("for next around") && lower.contains("hour"))
        || lower == "please run evolve"
        || lower == "run evolve"
        || lower == "standard evolve"
}

fn sanitize_prose_to_title(raw: &str) -> String {
    // Strip markdown code fences (```lang) while preserving short inline content,
    // collapse newlines/tabs into single spaces, and strip emphasis/backticks.
    let mut out = String::with_capacity(raw.len().min(256));
    let mut prev_space = true;
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            continue;
        }
        let line_clean = trimmed
            .trim_start_matches(|c: char| matches!(c, '#' | '>' | '-' | '*' | '•'))
            .trim();
        if line_clean.is_empty() {
            continue;
        }
        if !out.is_empty() && !prev_space {
            out.push(' ');
            prev_space = true;
        }
        for ch in line_clean.chars() {
            if matches!(ch, '`' | '*') {
                continue;
            }
            if ch.is_whitespace() {
                if !prev_space {
                    out.push(' ');
                    prev_space = true;
                }
            } else {
                out.push(ch);
                prev_space = false;
            }
            if out.len() >= 320 {
                break;
            }
        }
        if out.len() >= 320 {
            break;
        }
    }
    let collapsed = out.trim().trim_end_matches(|c: char| matches!(c, '.' | ':' | ';'));

    // Prefer the first crisp sentence (earliest boundary) if informative and within the cap.
    if let Some(idx) = [". ", "? ", "! "]
        .iter()
        .filter_map(|sep| collapsed.find(sep))
        .min()
    {
        let candidate = collapsed[..idx].trim();
        let char_count = candidate.chars().count();
        if (14..=MAX_SESSION_TITLE_CHARS).contains(&char_count) {
            return candidate.to_string();
        }
    }

    collapsed.to_string()
}

fn is_trivial_text(s: &str) -> bool {
    let trimmed = s.trim();
    if trimmed.is_empty() {
        return true;
    }
    let alnum_count = trimmed.chars().filter(|c| c.is_alphanumeric()).count();
    if alnum_count < 4 {
        return true;
    }
    let normalized: String = trimmed
        .trim_end_matches(|c: char| c.is_ascii_punctuation() || c.is_whitespace())
        .to_ascii_lowercase();
    TRIVIAL_PHRASES.contains(&normalized.as_str())
}

/// Extract a humanized title from a dated plan file path (`plans/YYYY-MM-DD-<slug>.md`)
/// authored or dispatched during this session.
fn extract_authored_plan_title(events: &[Event], allow_any_dated_plan: bool) -> Option<String> {
    let mut authored_slug: Option<String> = None;
    let mut latest_dated_slug: Option<(String, String)> = None; // (YYYY-MM-DD, slug)

    for ev in events {
        let body = match &ev.kind {
            Kind::Message { body } => body.as_str(),
            Kind::Assign { task, .. } => task.as_str(),
            _ => continue,
        };
        for line in body.lines() {
            let lower = line.to_ascii_lowercase();
            let is_authored_line = lower.contains("plan written to")
                || lower.contains("wave plan written to")
                || lower.contains("written to")
                || lower.contains("execute **task")
                || lower.contains("execute task")
                || lower.contains("active plan:")
                || lower.contains("active plan file");

            for (date, slug) in find_dated_plan_slugs(line) {
                if is_authored_line {
                    authored_slug = Some(slug.clone());
                }
                if allow_any_dated_plan {
                    let should_replace = match &latest_dated_slug {
                        None => true,
                        Some((best_date, _)) => date >= *best_date,
                    };
                    if should_replace {
                        latest_dated_slug = Some((date, slug));
                    }
                }
            }
        }
    }

    let chosen = authored_slug.or_else(|| latest_dated_slug.map(|(_, slug)| slug))?;
    let humanized = humanize_plan_slug(&chosen);
    if is_trivial_text(&humanized) {
        None
    } else {
        Some(truncate_title(&humanized, MAX_SESSION_TITLE_CHARS))
    }
}

/// Find every `plans/YYYY-MM-DD-<slug>.md` occurrence on a single line.
fn find_dated_plan_slugs(line: &str) -> Vec<(String, String)> {
    let mut results = Vec::new();
    let needle = "plans/";
    let mut offset = 0;
    while let Some(pos) = line[offset..].find(needle) {
        let start = offset + pos + needle.len();
        let rest = &line[start..];
        let token_len = rest
            .bytes()
            .take_while(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
            .count();
        let token = &rest[..token_len];
        if let Some(stem) = token.strip_suffix(".md") {
            if is_dated_slug(stem) {
                let date = stem[..10].to_string();
                let slug = stem[11..].to_string();
                if !slug.is_empty() {
                    results.push((date, slug));
                }
            }
        }
        // `start` already advanced past `"plans/"` (+6 bytes) and `token_len` only counts
        // ASCII bytes, so `start + token_len` is strictly increasing and UTF-8 boundary-safe.
        offset = start + token_len;
        if offset >= line.len() {
            break;
        }
    }
    results
}

fn capitalize_first_ascii(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        Some(first) if first.is_ascii_lowercase() => {
            let mut out = String::with_capacity(s.len());
            out.push(first.to_ascii_uppercase());
            out.push_str(chars.as_str());
            out
        }
        _ => s.to_string(),
    }
}

fn is_dated_slug(s: &str) -> bool {
    let bytes = s.as_bytes();
    bytes.len() > 11
        && bytes[0..4].iter().all(|b| b.is_ascii_digit())
        && bytes[4] == b'-'
        && bytes[5..7].iter().all(|b| b.is_ascii_digit())
        && bytes[7] == b'-'
        && bytes[8..10].iter().all(|b| b.is_ascii_digit())
        && bytes[10] == b'-'
}

fn humanize_plan_slug(slug: &str) -> String {
    let trimmed = slug.strip_suffix("-plan").unwrap_or(slug);
    let (prefix, body) = if let Some(rest) = trimmed.strip_prefix("evolve-") {
        ("Evolve: ", rest)
    } else {
        ("", trimmed)
    };

    const LOWER_WORDS: &[&str] = &["and", "or", "for", "of", "in", "on", "to", "the", "a", "an", "with", "vs"];
    let mut words = Vec::new();
    for (idx, raw_word) in body.split(['-', '_']).filter(|w| !w.is_empty()).enumerate() {
        let lower = raw_word.to_ascii_lowercase();
        let formatted = match lower.as_str() {
            "ui" => "UI".to_string(),
            "ux" => "UX".to_string(),
            "api" => "API".to_string(),
            "mcp" => "MCP".to_string(),
            "wsl" => "WSL".to_string(),
            "acp" => "ACP".to_string(),
            "rpc" => "RPC".to_string(),
            "cli" => "CLI".to_string(),
            "gpui" => "GPUI".to_string(),
            "dag" => "DAG".to_string(),
            "ssot" => "SSOT".to_string(),
            "utf8" => "UTF-8".to_string(),
            "io" => "I/O".to_string(),
            "pr" => "PR".to_string(),
            "ci" => "CI".to_string(),
            "ast" => "AST".to_string(),
            "pty" => "PTY".to_string(),
            w if idx > 0 && LOWER_WORDS.contains(&w) => w.to_string(),
            w => {
                let mut chars = w.chars();
                match chars.next() {
                    Some(first) => {
                        let mut out = first.to_uppercase().to_string();
                        out.push_str(chars.as_str());
                        out
                    }
                    None => String::new(),
                }
            }
        };
        if !formatted.is_empty() {
            words.push(formatted);
        }
    }
    format!("{prefix}{}", words.join(" "))
}

fn extract_done_summary_title(events: &[Event]) -> Option<String> {
    for ev in events.iter().rev() {
        let Kind::Message { body } = &ev.kind else {
            continue;
        };
        if ev.from == Actor::Gluon {
            continue;
        }
        for line in body.lines() {
            let trimmed = line.trim();
            let rest = trimmed
                .strip_prefix("**Done**:")
                .or_else(|| trimmed.strip_prefix("Done:"))
                .map(str::trim);
            if let Some(summary) = rest {
                let cleaned = sanitize_prose_to_title(summary);
                if !is_trivial_text(&cleaned) {
                    return Some(truncate_title(&cleaned, MAX_SESSION_TITLE_CHARS));
                }
            }
        }
    }
    None
}

fn extract_scheduled_or_assign_title(events: &[Event]) -> Option<String> {
    let mut assign_workflow: Option<String> = None;
    for ev in events {
        match &ev.kind {
            Kind::Assign { task, .. } => match clean_human_prompt(task) {
                PromptTitle::Substantive(title) => return Some(title),
                PromptTitle::GenericWorkflow(label) => {
                    if assign_workflow.is_none() {
                        assign_workflow = Some(label);
                    }
                }
                PromptTitle::Trivial => {}
            },
            Kind::Message { body } if ev.from == Actor::Gluon => {
                let trimmed = body.trim();
                if let Some(rest) = trimmed
                    .strip_prefix("Scheduled task")
                    .or_else(|| trimmed.strip_prefix("Running scheduled task"))
                {
                    let cleaned = sanitize_prose_to_title(rest);
                    if !is_trivial_text(&cleaned) {
                        return Some(truncate_title(&format!("Schedule: {cleaned}"), MAX_SESSION_TITLE_CHARS));
                    }
                }
            }
            _ => {}
        }
    }
    assign_workflow
}

/// Truncate `text` to at most `max_chars` Unicode scalar values on a clean word boundary,
/// appending `…` when truncated. Never slices mid-UTF-8 character.
pub fn truncate_title(text: &str, max_chars: usize) -> String {
    let trimmed = text.trim();
    if max_chars == 0 {
        return String::new();
    }
    let chars: Vec<char> = trimmed.chars().collect();
    if chars.len() <= max_chars {
        return trimmed.to_string();
    }
    if max_chars == 1 {
        return "…".to_string();
    }
    let limit = max_chars - 1;
    let mut cut = limit;
    // Back up to the last whitespace if doing so keeps at least half the budget.
    if let Some(ws) = chars[..limit].iter().rposition(|c| c.is_whitespace()) {
        if ws >= limit / 2 {
            cut = ws;
        }
    }
    let prefix: String = chars[..cut].iter().collect();
    let clean = prefix
        .trim_end()
        .trim_end_matches(|c: char| matches!(c, ',' | ';' | ':' | '-' | '—' | '(' | '['));
    format!("{clean}…")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::QuarkId;

    fn msg(from: Actor, body: &str) -> Event {
        Event::new(from, None, Kind::Message { body: body.to_string() })
    }

    fn named(from: Actor, name: &str) -> Event {
        Event::new(from, None, Kind::SessionName { name: name.to_string() })
    }

    #[test]
    fn explicit_manual_rename_always_wins_and_blocks_auto_emit() {
        let events = vec![
            msg(Actor::Human, "@orchestrator Let's /evolve: fix session naming"),
            named(Actor::Human, "My Custom Session"),
            msg(
                Actor::Quark(QuarkId::new("agy")),
                "Plan written to `.hadron/docs/plans/2026-12-06-evolve-session-naming.md`",
            ),
        ];
        assert!(has_manual_session_name(&events));
        assert_eq!(resolve_session_name(&events).as_deref(), Some("My Custom Session"));
        assert_eq!(should_emit_auto_session_name(&events), None);
    }

    #[test]
    fn bare_evolve_session_extracts_authored_plan_slug() {
        let events = vec![
            msg(Actor::Human, "@orchestrator Let's /evolve"),
            msg(
                Actor::Quark(QuarkId::new("agy")),
                "Phase 1 done. Plan written to `.hadron/docs/plans/2026-12-05-evolve-declarative-project-gate-rules.md`.",
            ),
        ];
        assert_eq!(
            infer_session_name(&events).as_deref(),
            Some("Evolve: Declarative Project Gate Rules")
        );
    }

    #[test]
    fn bare_evolve_picks_newest_plan_and_ignores_older_dedup_plans() {
        let events = vec![
            msg(Actor::Human, "@orchestrator Let's /evolve"),
            msg(
                Actor::Quark(QuarkId::new("antigravity")),
                "Checked `.hadron/docs/plans/2026-11-30-evolve-quota-benching.md` for duplicates.",
            ),
            msg(
                Actor::Quark(QuarkId::new("agy")),
                "Wave plan written to `.hadron/docs/plans/2026-12-04-evolve-ui-io-and-wsl-hardening.md`.",
            ),
        ];
        assert_eq!(
            infer_session_name(&events).as_deref(),
            Some("Evolve: UI I/O and WSL Hardening")
        );
    }

    #[test]
    fn scoped_evolve_prompt_surfaces_focus_topic_before_plan_exists() {
        let events = vec![msg(
            Actor::Human,
            "@orchestrator Let's /evolve: Please run standard evolve but also focus on session naming.",
        )];
        assert_eq!(
            infer_session_name(&events).as_deref(),
            Some("Evolve: Session naming")
        );
    }

    #[test]
    fn non_ascii_after_plans_slash_never_panics() {
        let events = vec![
            msg(Actor::Human, "@orchestrator Let's /evolve"),
            msg(
                Actor::Quark(QuarkId::new("agy")),
                "Note: plans/🚀 and plans/café.md are ignored; plan written to .hadron/docs/plans/2026-12-06-evolve-utf8-safety.md",
            ),
        ];
        assert_eq!(
            infer_session_name(&events).as_deref(),
            Some("Evolve: UTF-8 Safety")
        );
    }

    #[test]
    fn brainstorm_prompt_extracts_clean_title() {
        let events = vec![msg(
            Actor::Human,
            "@team Let's brainstorm: What would YOU like to have in Hadron? Be selfish 😄",
        )];
        assert_eq!(
            infer_session_name(&events).as_deref(),
            Some("Brainstorm: What would YOU like to have in Hadron")
        );
    }

    #[test]
    fn fenced_code_prompt_collapses_cleanly() {
        let events = vec![msg(
            Actor::Human,
            "Set\n```\n[experimental]\nsparseVhd=true\n```\nin my `.wslconfig`.",
        )];
        assert_eq!(
            infer_session_name(&events).as_deref(),
            Some("Set [experimental] sparseVhd=true in my .wslconfig")
        );
    }

    #[test]
    fn trivial_greetings_return_none_for_date_fallback() {
        for greeting in ["hi", "hello!", "ok", "thanks", "test", "  ", "@agy hi"] {
            let events = vec![msg(Actor::Human, greeting)];
            assert_eq!(
                infer_session_name(&events),
                None,
                "expected None for trivial prompt `{greeting}`"
            );
        }
    }

    #[test]
    fn done_summary_fallback_names_bare_evolve_without_plan_file() {
        let events = vec![
            msg(Actor::Human, "@orchestrator Let's /evolve"),
            msg(
                Actor::Quark(QuarkId::new("agy")),
                "**Done**: Hardened merge-gate subprocess bounds across crates (`a294d589`).",
            ),
        ];
        assert_eq!(
            infer_session_name(&events).as_deref(),
            Some("Hardened merge-gate subprocess bounds across crates…")
        );
    }

    #[test]
    fn auto_emit_is_idempotent_and_refines_when_plan_lands() {
        let mut events = vec![msg(Actor::Human, "@orchestrator Let's /evolve")];
        let first = should_emit_auto_session_name(&events);
        assert_eq!(first.as_deref(), Some("Evolve Sprint"));

        // Once emitted as Actor::Gluon, repeating is a no-op.
        events.push(named(Actor::Gluon, first.as_deref().unwrap()));
        assert_eq!(should_emit_auto_session_name(&events), None);

        // Once a concrete plan is written, auto-name refines cleanly.
        events.push(msg(
            Actor::Quark(QuarkId::new("agy")),
            "Plan written to `.hadron/docs/plans/2026-12-06-evolve-session-naming.md`.",
        ));
        let refined = should_emit_auto_session_name(&events);
        assert_eq!(refined.as_deref(), Some("Evolve: Session Naming"));

        // After emitting refined auto-name, repeating is again a no-op.
        events.push(named(Actor::Gluon, refined.as_deref().unwrap()));
        assert_eq!(should_emit_auto_session_name(&events), None);
    }

    #[test]
    fn truncate_title_is_utf8_char_boundary_safe() {
        let emoji_heavy = "🚀 Fix session naming with multi-byte café résumé 日本語 and emojis 🎉🔥✨ everywhere";
        let out = truncate_title(emoji_heavy, 32);
        assert!(out.chars().count() <= 32, "len={} for `{out}`", out.chars().count());
        assert!(out.ends_with('…'));
    }

    #[test]
    fn live_assign_echo_does_not_shadow_workflow_fallback_on_turn_one() {
        let events = vec![
            msg(Actor::Human, "@orchestrator Let's /evolve"),
            Event::new(
                Actor::Gluon,
                Some(QuarkId::new("orch")),
                Kind::Assign {
                    task: "@orchestrator Let's /evolve".to_string(),
                    invariants: vec![],
                },
            ),
            msg(Actor::Quark(QuarkId::new("orch")), "Starting Phase 1 research."),
        ];
        assert_eq!(infer_session_name(&events).as_deref(), Some("Evolve Sprint"));
        assert_eq!(should_emit_auto_session_name(&events).as_deref(), Some("Evolve Sprint"));
    }

    #[test]
    fn strips_leading_file_path_attachment_and_debate_prefix_and_earliest_sentence() {
        let screenshot_events = vec![msg(
            Actor::Human,
            "@assets/screenshots/Screenshot 2026-11-04 203117.png Can main process be Hadron? See details. More text.",
        )];
        assert_eq!(
            infer_session_name(&screenshot_events).as_deref(),
            Some("Can main process be Hadron")
        );

        let debate_events = vec![msg(
            Actor::Human,
            "@orchestrator Let's debate: SQLite vs JSONL for telemetry storage",
        )];
        assert_eq!(
            infer_session_name(&debate_events).as_deref(),
            Some("Debate: SQLite vs JSONL for telemetry storage")
        );
    }
}
