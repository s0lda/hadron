
use hadron_lattice::term::{self, Source};
use hadron_lattice::{
    Event, Kind,
};

use std::fs;

use super::*;

/// The swarm's lessons INDEX for this project — one file, shared by every quark.
///
/// It was one file *per quark*, which meant a lesson agy paid for in blood was one
/// opus would pay for again. Shared, so the swarm learns once.
///
/// Lives under `.hadron/nucleus/` — the single knowledge root, alongside
/// `invariants/` — not the old `.hadron/memory/`. See
/// [`read_nucleus_index_with_fallback`] for what covers the window before a
/// project's legacy `memory/` has been migrated.
pub(super) fn nucleus_index_path(workspace_root: &std::path::Path) -> std::path::PathBuf {
    nucleus_lessons_dir(workspace_root).join("index.md")
}

/// Where the long-form notes live: `.hadron/nucleus/notes/<slug>.md`. The index names
/// them; the engine never loads them. That is the whole token argument — an index of
/// one-liners stays cheap forever, and the detail is paid for only on the turn a quark
/// actually opens it.
pub(super) fn nucleus_notes_dir(workspace_root: &std::path::Path) -> std::path::PathBuf {
    nucleus_lessons_dir(workspace_root).join("notes")
}

fn nucleus_lessons_dir(workspace_root: &std::path::Path) -> std::path::PathBuf {
    workspace_root.join(".hadron").join("nucleus")
}

fn legacy_memory_dir(workspace_root: &std::path::Path) -> std::path::PathBuf {
    workspace_root.join(".hadron").join("memory")
}

/// The index is in **every** prompt of **every** turn, so its size is a tax paid
/// forever — and the tax is *context*, not money. Prompt caching makes re-sending it
/// cheap; it does not make it free, because every token here is a token the model is
/// not spending on the task. It is also the wrong thing to grow: the index is a
/// routing table (one line per lesson) and the detail belongs in `notes/`, which the
/// engine never loads. A file that outgrows this has stopped being an index.
///
/// The shipped DEFAULT only — production code enforces the RESOLVED (possibly
/// configured) budget carried on `Projection::nucleus_index_budget_bytes` instead
/// (see `Engine::nucleus_index_budget_bytes`), so this re-export is `#[cfg(test)]`:
/// nothing outside a test fixture should still be reading the unconfigurable default.
#[cfg(test)]
pub(crate) use crate::nucleus_status::BUDGET_BYTES as NUCLEUS_INDEX_BUDGET;

// "What is a lesson line" lives in `nucleus_status`, next to the budget, because the
// CHAMBER needs the same predicate for `/nucleus` and cannot reach into `engine`.
// It was private here and `/nucleus` grew its own looser `starts_with("- ")`, which
// counted the index preamble's prose bullets as lessons — a second opinion on the one
// number a quark is shown instead of the index.
use crate::nucleus_status::is_lesson_line;

/// Read the lessons index. Returns full text and false (truncation removed in Task 4).
pub(super) fn read_nucleus_index(path: &std::path::Path) -> (String, bool) {
    let raw = hadron_lattice::json_store::read_bounded_utf8(
        path,
        hadron_gatekeeper::nucleus_linter::MAX_NUCLEUS_LINT_DOC_BYTES,
    )
    .unwrap_or_default();
    (raw, false)
}


/// Read the lessons index from its home (`.hadron/nucleus/index.md`),
/// falling back to the pre-migration legacy location
/// (`.hadron/memory/index.md`) if nucleus is empty — so a quark is never
/// shown an empty index in the window before `Engine::migrate_legacy_memory`
/// has run at daemon boot.
pub(super) fn read_nucleus_index_with_fallback(workspace_root: &std::path::Path) -> (String, bool) {
    let (text, truncated) = read_nucleus_index(&nucleus_index_path(workspace_root));
    if !text.trim().is_empty() {
        return (text, truncated);
    }
    read_nucleus_index(&legacy_memory_dir(workspace_root).join("index.md"))
}

/// Asynchronously writes a distilled nucleus lesson backed by NucleusStore.
pub async fn write_nucleus_lesson(
    workspace_root: &std::path::Path,
    slug: &str,
    fact: &str,
    why: &str,
    how_to_apply: &str,
) -> anyhow::Result<()> {
    let store = crate::nucleus_store::NucleusStore::new(&nucleus_lessons_dir(workspace_root));
    store.write_note(slug, fact, why, how_to_apply).await
}

/// Asynchronously reads a nucleus lesson by slug backed by NucleusStore.
pub async fn read_nucleus_lesson(
    workspace_root: &std::path::Path,
    slug: &str,
) -> anyhow::Result<String> {
    let store = crate::nucleus_store::NucleusStore::new(&nucleus_lessons_dir(workspace_root));
    store.read_note(slug).await
}

fn home_dir() -> Option<std::path::PathBuf> {
    hadron_lattice::user_home_dir()
}

/// Where a user's own always-on rules live, under their home directory. Their
/// preferences, across every project they run Hadron in.
fn global_invariants_dir() -> Option<std::path::PathBuf> {
    Some(home_dir()?.join(".hadron").join("nucleus").join("invariants"))
}

/// Standing laws the human pinned with `/learn-std-model[-global]` — appended
/// verbatim into every prompt, unlike a named `invariants/` rule which loads only
/// when `always.md` or requested by name. A law is meant to be unconditional, the
/// same way the Standard Model itself is.
fn global_laws_path() -> Option<std::path::PathBuf> {
    Some(home_dir()?.join(".hadron").join("nucleus").join("laws.md"))
}

fn repo_laws_path(workspace_root: &std::path::Path) -> std::path::PathBuf {
    workspace_root.join(".hadron").join("nucleus").join("laws.md")
}

/// Read every `*.md` in a directory, sorted by name so the prompt is deterministic
/// (a projection that reorders itself between turns busts every prompt cache).
/// A directory that isn't there is not an error — the tier is simply absent.
fn read_invariant_dir(dir: &std::path::Path) -> Vec<(String, String)> {
    let Ok(entries) = fs::read_dir(dir) else { return Vec::new() };

    let mut found: Vec<(String, String)> = entries
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            let stem = name.strip_suffix(".md")?.to_string();
            match hadron_lattice::json_store::read_bounded_utf8(
                &e.path(),
                hadron_gatekeeper::nucleus_linter::MAX_NUCLEUS_LINT_DOC_BYTES,
            ) {
                Ok(body) => Some((stem, body)),
                Err(err) => {
                    // Loud, not silent: an unreadable rule file is a rule the quark
                    // is not being given, and nobody would otherwise ever know.
                    term::warn(
                        Source::Gluon,
                        &format!("invariant exists but could not be read: {} — {err}", e.path().display()),
                    );
                    None
                }
            }
        })
        .collect();

    found.sort_by(|a, b| a.0.cmp(&b.0));
    found
}

/// Assemble the three tiers of working protocol handed to a quark.
///
/// 1. **Hardcoded** — [`STANDARD_MODEL`], compiled in, always present, not optional.
/// 2. **Global** — `~/.hadron/nucleus/invariants/`, the user's own standing rules.
/// 3. **Repo** — `<workspace>/.hadron/nucleus/invariants/`, this project's rules.
///
/// Ordered narrowest-last, and the prompt *says* which tier each block came from:
/// a quark that cannot tell a shipped rule from a project rule cannot reason about
/// which one to question when they conflict. `requested` names extra repo rules to
/// pull in for this specific turn.
/// Threshold above which `always.md` is task-scoped on coding turns (small fixtures
/// stay verbatim so unit tests and small repos see zero unexpected rewriting).
const INVARIANTS_COMPACT_THRESHOLD_BYTES: usize = 4 * 1024;
/// Threshold above which `features.md` digest is filtered on coding turns.
const DIGEST_COMPACT_THRESHOLD_BYTES: usize = 4 * 1024;

/// Extract lowercase search tokens (length >= 3, deduplicated) from a task string
/// for task-scoped invariant and feature-map selection.
fn task_keywords(task: &str) -> Vec<String> {
    const STOP: &[&str] = &[
        "the", "and", "for", "with", "that", "this", "from", "into", "your", "our", "are",
        "not", "but", "can", "all", "you", "have", "has", "was", "were", "will", "what",
        "when", "where", "how", "why", "who", "just", "also", "only", "make", "need",
        "want", "like", "good", "would", "could", "should", "about", "there", "their",
        "they", "them", "been", "then", "than", "some", "more", "very", "here", "let",
    ];
    let mut out = Vec::new();
    for raw in task.split(|c: char| !c.is_ascii_alphanumeric() && c != '_' && c != '-') {
        let tok = raw.trim_matches(|c: char| c == '_' || c == '-').to_lowercase();
        if tok.len() >= 3 && !STOP.contains(&tok.as_str()) && !out.contains(&tok) {
            out.push(tok);
        }
    }
    out
}

/// Compact a project `always.md` invariants body for the current turn:
/// - When `slim` is true (read-only broadcast or casual conversational turn), replaces the
///   multi-kilobyte registry with a 1-line-per-section index pointing to `always.md`.
/// - On coding turns when `always_body.len() > INVARIANTS_COMPACT_THRESHOLD_BYTES` and the
///   task supplies keywords, keeps matching `## <Section>` blocks in full while compressing
///   unrelated sections to 1-line rule-title pointers (`- **Rule** → always.md`).
pub(super) fn compact_invariants_for_task(always_body: &str, task: &str, slim: bool) -> String {
    let trimmed = always_body.trim();
    if trimmed.is_empty() {
        return String::new();
    }

    // Split into preamble + `## Heading` sections.
    let mut preamble = String::new();
    let mut sections: Vec<(String, Vec<&str>)> = Vec::new();
    for line in trimmed.lines() {
        if let Some(heading) = line.strip_prefix("## ") {
            sections.push((heading.trim().to_string(), Vec::new()));
        } else if let Some((_, lines)) = sections.last_mut() {
            lines.push(line);
        } else {
            preamble.push_str(line);
            preamble.push('\n');
        }
    }

    if sections.is_empty() {
        if slim && trimmed.len() > 1024 {
            return "_Invariants omitted for conversational/broadcast turn — open `.hadron/nucleus/invariants/always.md` on demand._".to_string();
        }
        return trimmed.to_string();
    }

    if slim {
        let mut out = String::from(
            "# Invariants Registry (index — open `.hadron/nucleus/invariants/always.md` before editing)\n",
        );
        for (heading, lines) in &sections {
            let rule_count = lines.iter().filter(|l| l.trim_start().starts_with("- ")).count();
            out.push_str(&format!("- **{heading}** ({rule_count} rules)\n"));
        }
        return out.trim_end().to_string();
    }

    if trimmed.len() <= INVARIANTS_COMPACT_THRESHOLD_BYTES {
        return trimmed.to_string();
    }

    let keywords = task_keywords(task);
    if keywords.is_empty() {
        return trimmed.to_string();
    }

    let mut out = preamble.trim().to_string();
    if !out.is_empty() {
        out.push_str("\n\n");
    }

    let mut rendered_sections: Vec<String> = Vec::with_capacity(sections.len());
    for (heading, lines) in &sections {
        let haystack = format!("{}\n{}", heading.to_lowercase(), lines.join("\n").to_lowercase());
        let matched = keywords.iter().any(|kw| haystack.contains(kw.as_str()));
        if matched {
            let body = lines.join("\n");
            rendered_sections.push(format!("## {heading}\n{}", body.trim()));
        } else {
            // Index-only pointer for non-matching sections: preserve every rule title so
            // quarks still discover constraints without paying paragraph prose.
            let mut idx = format!("## {heading} _(index — full text in `.hadron/nucleus/invariants/always.md`)_\n");
            let mut bullets = 0usize;
            for l in lines {
                let t = l.trim_start();
                if let Some(after_dash) = t.strip_prefix("- **") {
                    if let Some(end) = after_dash.find("**") {
                        let title = &after_dash[..end];
                        idx.push_str(&format!("- **{title}**\n"));
                        bullets += 1;
                    }
                }
            }
            if bullets == 0 {
                idx.push_str("- _(see `.hadron/nucleus/invariants/always.md`)_\n");
            }
            rendered_sections.push(idx.trim_end().to_string());
        }
    }

    for block in rendered_sections {
        out.push_str(&block);
        out.push_str("\n\n");
    }
    out.trim().to_string()
}

/// Filter or compact the `features.md` nucleus digest for the current turn:
/// - On `slim` (read-only broadcast / conversational) turns with a large digest, emits a
///   1-line pointer to `.hadron/nucleus/features.md`.
/// - On coding turns above `DIGEST_COMPACT_THRESHOLD_BYTES`, keeps matching table rows plus
///   the compact `## Component Logic & Details` list and notes any omitted rows.
pub(super) fn filter_nucleus_digest_for_task(digest: &str, task: &str, slim: bool) -> String {
    cap_digest_total(filter_digest_rows(digest, task, slim), DIGEST_MAX_BYTES)
}

/// Hard ceiling on the injected feature-map digest, whatever the keyword filter kept:
/// a task naming many crates matches every row, and the digest must never again crowd
/// the field transcript out of a CLI prompt.
const DIGEST_MAX_BYTES: usize = 12 * 1024;

/// Keep whole lines of `digest` up to `max_bytes`, then name the cut. Line-granular,
/// so a table row or UTF-8 char is never split.
fn cap_digest_total(digest: String, max_bytes: usize) -> String {
    if digest.len() <= max_bytes {
        return digest;
    }
    let mut out = String::new();
    let mut dropped = 0usize;
    for line in digest.lines() {
        if dropped == 0 && out.len() + line.len() + 1 <= max_bytes {
            out.push_str(line);
            out.push('\n');
        } else {
            dropped += 1;
        }
    }
    out.push_str(&format!(
        "_({dropped} more feature-map line(s) omitted at the {} KiB digest cap — open `.hadron/nucleus/features.md` to inspect all)_",
        max_bytes / 1024
    ));
    out
}

fn filter_digest_rows(digest: &str, task: &str, slim: bool) -> String {
    let trimmed = digest.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if slim && trimmed.len() > 1024 {
        return "_Omitted for conversational/broadcast turn — open `.hadron/nucleus/features.md` on demand._".to_string();
    }
    if slim || trimmed.len() <= DIGEST_COMPACT_THRESHOLD_BYTES {
        return trimmed.to_string();
    }
    let keywords = task_keywords(task);
    if keywords.is_empty() {
        return trimmed.to_string();
    }

    let mut out = String::new();
    let mut in_table = false;
    let mut omitted_rows = 0usize;
    for line in trimmed.lines() {
        let t = line.trim();
        if t.starts_with("| Feature |") || t.starts_with("|---") {
            in_table = true;
            out.push_str(line);
            out.push('\n');
            continue;
        }
        if in_table && t.starts_with('|') {
            let lower = line.to_lowercase();
            if keywords.iter().any(|kw| lower.contains(kw.as_str())) {
                out.push_str(line);
                out.push('\n');
            } else {
                omitted_rows += 1;
            }
            continue;
        }
        if in_table && !t.starts_with('|') {
            if omitted_rows > 0 {
                out.push_str(&format!(
                    "_({omitted_rows} other feature row(s) omitted for this task — open `.hadron/nucleus/features.md` to inspect all)_\n"
                ));
            }
            in_table = false;
        }
        out.push_str(line);
        out.push('\n');
    }
    if in_table && omitted_rows > 0 {
        out.push_str(&format!(
            "_({omitted_rows} other feature row(s) omitted for this task — open `.hadron/nucleus/features.md` to inspect all)_\n"
        ));
    }
    out.trim().to_string()
}

#[cfg(test)]
pub(super) fn build_invariants(workspace_root: &std::path::Path, requested: &[String]) -> (String, Vec<String>) {
    build_invariants_for_task(workspace_root, requested, "", false)
}

pub(super) fn build_invariants_for_task(
    workspace_root: &std::path::Path,
    requested: &[String],
    task: &str,
    slim: bool,
) -> (String, Vec<String>) {
    let mut combined = String::new();

    // Tier 1 — always, whatever else is or isn't on disk.
    combined.push_str(STANDARD_MODEL.trim());
    combined.push('\n');

    // Standard laws, right after the Standard Model and before the invariant
    // tiers — a law pinned via `/learn-std-model[-global]` is unconditional, the
    // same as the Standard Model itself, not an opt-in named rule. The heading
    // wording matches `text::COMMANDS`' gloss for those two commands ("standard
    // law"): the human types the command and reads the heading, and two spellings
    // of one concept read as two features.
    if let Some(path) = global_laws_path() {
        if let Ok(body) = hadron_lattice::json_store::read_bounded_utf8(
            &path,
            hadron_gatekeeper::nucleus_linter::MAX_NUCLEUS_LINT_DOC_BYTES,
        ) {
            if !body.trim().is_empty() {
                combined.push_str(&format!("\n# Your standard laws\n{}\n", body.trim()));
            }
        }
    }
    if let Ok(body) = hadron_lattice::json_store::read_bounded_utf8(
        &repo_laws_path(workspace_root),
        hadron_gatekeeper::nucleus_linter::MAX_NUCLEUS_LINT_DOC_BYTES,
    ) {
        if !body.trim().is_empty() {
            combined.push_str(&format!("\n# This project's standard laws\n{}\n", body.trim()));
        }
    }

    // Tier 2 — the user's preferences, across all their projects.
    if let Some(global_dir) = global_invariants_dir() {
        for (name, body) in read_invariant_dir(&global_dir) {
            combined.push_str(&format!("\n# Your rule: {name}\n{}\n", body.trim()));
        }
    }

    // Tier 3 — this project. A cybersecurity repo and an indie game do not want the
    // same rules, so the repo tier is where the domain gets to speak.
    let repo_dir = workspace_root.join(".hadron").join("nucleus").join("invariants");
    let repo_rules = read_invariant_dir(&repo_dir);

    let mut available: Vec<String> = repo_rules.iter().map(|(n, _)| n.clone()).collect();
    available.sort();

    let mut requested_sorted = requested.to_vec();
    requested_sorted.sort();

    for (name, body) in &repo_rules {
        // Repo rules named `always.md` load unconditionally (task-scoped/compacted when
        // large or on slim broadcast/conversational turns); other named rules load on request.
        if name == "always" {
            let compacted = compact_invariants_for_task(body, task, slim);
            if !compacted.is_empty() {
                combined.push_str(&format!("\n# Project rule: {name}\n{compacted}\n"));
            }
        } else if requested_sorted.contains(name) {
            combined.push_str(&format!("\n# Project rule: {name}\n{}\n", body.trim()));
        }
    }

    (combined.trim().to_string(), available)
}

/// How many bytes of *rendered field transcript* a projection may carry.
///
/// Two hard reasons, not a taste:
///
/// 1. **`execve` rejects a long argv element.** `agy` has no stdin in print mode
///    and no `--prompt-file`, so its whole prompt is one argv element — and Linux
///    caps a single element at `MAX_ARG_STRLEN` = 128 KiB, unraisable. The field
///    window used to be `events.to_vec()` (the *entire* field), which grew past
///    that in normal use and killed every agy turn with E2BIG in ~0.7 ms, before
///    any subprocess started.
/// 2. **Tokens are money.** Re-sending the whole field on every turn of every quark
///    is quadratic in the swarm's lifetime, and the oldest events are the least
///    useful.
///
/// 48 KiB keeps a generous multi-turn transcript while leaving room under the
/// adapter's own [safety net](crate::adapter::cli) for the diff, nucleus and task.
/// A *byte* budget, not an event count: one long message can blow an event count.
pub const FIELD_WINDOW_BUDGET_BYTES: usize = 48 * 1024;

/// What one event costs the rendered prompt. Only `Message` bodies are rendered
/// (`prompt::build`), plus a small allowance for the `**from → to:**` prefix.
pub(super) fn event_cost(e: &Event) -> usize {
    let body = match &e.kind {
        Kind::Message { body } => body.len(),
        _ => 0,
    };
    body + 32
}

/// The most recent events that fit in `budget` bytes, in field order.
///
/// Most-recent-wins: the driving message and the freshest context are the ones a
/// quark actually needs; the oldest are the ones to drop. Always yields at least
/// the single newest event, even if that one event is itself over budget — a quark
/// with no transcript at all cannot act, and the adapter's guard bounds the final
/// argv anyway.
pub(super) fn bounded_window(events: &[Event], budget: usize) -> Vec<Event> {
    let mut spent = 0usize;
    let mut keep = 0usize;
    for e in events.iter().rev() {
        let cost = event_cost(e);
        if keep > 0 && spent + cost > budget {
            break;
        }
        spent += cost;
        keep += 1;
    }
    events[events.len().saturating_sub(keep)..].to_vec()
}

fn extract_slug_from_line(line: &str) -> Option<&str> {
    let start = line.find('[');
    let end = line.find(']');
    if let (Some(s), Some(e)) = (start, end) {
        if e > s + 1 {
            return Some(&line[s + 1..e]);
        }
    }
    None
}

#[derive(Clone, Debug)]
pub(crate) struct ParsedNote {
    pub description: String,
    pub pinned: bool,
    pub body: String,
    pub embedding: [f32; hadron_lattice::semantic::EMBED_DIM],
}

/// Cap note body bytes sampled into the dense semantic vector so huge (1MB+) notes
/// stay fast while capturing title, description, and core guidance.
const NOTE_EMBED_BODY_CHARS: usize = 2048;

/// Minimum cosine similarity required for hybrid dense vector similarity to boost
/// a non-pinned nucleus lesson (prevents false positives on negative-control queries).
const NUCLEUS_SEMANTIC_COSINE_FLOOR: f32 = 0.30;

const MAX_NOTE_CACHE_ENTRIES: usize = 512;
const MAX_NOTE_CACHE_BYTES: usize = 32 * 1024 * 1024;

struct CachedNote {
    mtime: std::time::SystemTime,
    byte_size: usize,
    last_used: u64,
    parsed: std::sync::Arc<ParsedNote>,
}

#[derive(Default)]
struct NoteCacheState {
    entries: std::collections::HashMap<std::path::PathBuf, CachedNote>,
    total_bytes: usize,
    tick: u64,
}

impl NoteCacheState {
    fn get(
        &mut self,
        path: &std::path::Path,
        current_mtime: std::time::SystemTime,
    ) -> Option<std::sync::Arc<ParsedNote>> {
        let hit = self.entries.get(path)?.mtime == current_mtime;
        if !hit {
            return None;
        }
        self.tick = self.tick.wrapping_add(1);
        let tick = self.tick;
        let entry = self.entries.get_mut(path)?;
        entry.last_used = tick;
        Some(std::sync::Arc::clone(&entry.parsed))
    }

    fn insert_capped(
        &mut self,
        path: std::path::PathBuf,
        mtime: std::time::SystemTime,
        parsed: std::sync::Arc<ParsedNote>,
        max_entries: usize,
        max_bytes: usize,
    ) {
        let byte_size = parsed.description.len().saturating_add(parsed.body.len());
        if byte_size > max_bytes || max_entries == 0 {
            if let Some(old) = self.entries.remove(&path) {
                self.total_bytes = self.total_bytes.saturating_sub(old.byte_size);
            }
            return;
        }
        if let Some(old) = self.entries.remove(&path) {
            self.total_bytes = self.total_bytes.saturating_sub(old.byte_size);
        }
        self.tick = self.tick.wrapping_add(1);
        let tick = self.tick;
        self.total_bytes = self.total_bytes.saturating_add(byte_size);
        self.entries.insert(
            path,
            CachedNote {
                mtime,
                byte_size,
                last_used: tick,
                parsed,
            },
        );
        while self.entries.len() > max_entries || self.total_bytes > max_bytes {
            let Some(oldest_key) = self
                .entries
                .iter()
                .min_by_key(|(_, v)| v.last_used)
                .map(|(k, _)| k.clone())
            else {
                break;
            };
            if let Some(removed) = self.entries.remove(&oldest_key) {
                self.total_bytes = self.total_bytes.saturating_sub(removed.byte_size);
            }
        }
    }
}

static NOTE_CACHE: std::sync::LazyLock<std::sync::Mutex<NoteCacheState>> =
    std::sync::LazyLock::new(|| std::sync::Mutex::new(NoteCacheState::default()));

fn parse_note_content(content: &str) -> ParsedNote {
    let mut pinned = false;
    let mut description = String::new();

    if content.starts_with("---") {
        if let Some(end_fm) = content[3..].find("---") {
            let fm = &content[3..3 + end_fm];
            for line in fm.lines() {
                let trimmed = line.trim();
                if let Some(val) = trimmed.strip_prefix("pinned:") {
                    if val.trim().eq_ignore_ascii_case("true") {
                        pinned = true;
                    }
                } else if let Some(desc) = trimmed.strip_prefix("description:") {
                    description = desc.trim().to_string();
                }
            }
        }
    }

    let body = if content.starts_with("---") {
        if let Some(end_fm) = content[3..].find("---") {
            &content[3 + end_fm + 3..]
        } else {
            content
        }
    } else {
        content
    };

    if description.is_empty() {
        description = body
            .lines()
            .map(|l| l.trim())
            .find(|l| !l.is_empty())
            .unwrap_or("")
            .to_string();
    }

    let body_sample: String = body.chars().take(NOTE_EMBED_BODY_CHARS).collect();
    let embedding = hadron_lattice::semantic::embed_text(&format!("{description}\n{body_sample}"));

    ParsedNote {
        description,
        pinned,
        body: body.to_string(),
        embedding,
    }
}

fn empty_parsed_note() -> std::sync::Arc<ParsedNote> {
    std::sync::Arc::new(ParsedNote {
        description: String::new(),
        pinned: false,
        body: String::new(),
        embedding: [0.0f32; hadron_lattice::semantic::EMBED_DIM],
    })
}

fn read_and_parse_note(path: &std::path::Path) -> std::sync::Arc<ParsedNote> {
    let Ok(current_mtime) = fs::metadata(path).and_then(|m| m.modified()) else {
        return empty_parsed_note();
    };

    if let Ok(mut cache) = NOTE_CACHE.lock() {
        if let Some(cached) = cache.get(path, current_mtime) {
            return cached;
        }
    }

    let Ok(content) = hadron_lattice::json_store::read_bounded_utf8(
        path,
        hadron_gatekeeper::nucleus_linter::MAX_NUCLEUS_LINT_DOC_BYTES,
    ) else {
        // Never sticky-cache empty notes on transient read failures.
        return empty_parsed_note();
    };

    let parsed = std::sync::Arc::new(parse_note_content(&content));
    if let Ok(mut cache) = NOTE_CACHE.lock() {
        cache.insert_capped(
            path.to_path_buf(),
            current_mtime,
            std::sync::Arc::clone(&parsed),
            MAX_NOTE_CACHE_ENTRIES,
            MAX_NOTE_CACHE_BYTES,
        );
    }

    parsed
}

fn expand_concept_aliases(terms: &[String]) -> Vec<(String, f64)> {
    let mut result: Vec<(String, f64)> = terms.iter().map(|t| (t.clone(), 1.0)).collect();

    for term in terms {
        let aliases: &[&str] = match term.as_str() {
            "worktree" | "worktrees" => &["workspace", "checkout", "isolation", "branch"],
            "workspace" | "workspaces" => &["worktree", "checkout", "isolation"],
            "compile" | "compiled" | "compiles" | "compilation" => &["build", "cargo", "check", "caller"],
            "build" | "builds" => &["compile", "cargo", "check"],
            "daemon" | "gluon" => &["process", "lock", "ipc"],
            "gui" | "chamber" => &["gpui", "render", "view", "ui"],
            "render" | "rendering" => &["gui", "view", "ui", "frame"],
            "ipc" | "acp" => &["protocol", "ndjson", "wire"],
            "test" | "tests" => &["gate", "spec", "assertion"],
            "gate" | "gates" => &["test", "rebase", "merge"],
            "memory" | "nucleus" => &["lesson", "note", "index", "post-mortem"],
            "lesson" | "lessons" => &["nucleus", "memory", "note"],
            _ => &[],
        };
        for alias in aliases {
            if !result.iter().any(|(t, _)| t == alias) {
                result.push((alias.to_string(), 0.5));
            }
        }
    }
    result
}

trait LowercaseWords {
    fn lowercase_words(&self) -> Vec<String>;
}

impl LowercaseWords for str {
    fn lowercase_words(&self) -> Vec<String> {
        let stopwords: std::collections::HashSet<&str> = [
            "the", "and", "for", "with", "this", "that", "from", "you", "are", "have", "not", "all",
            "was", "will", "can", "has", "but", "about", "into", "over", "more", "then", "them",
        ]
        .into_iter()
        .collect();

        self.split(|c: char| !c.is_alphanumeric() && c != '_' && c != '-')
            .map(|w| w.to_lowercase())
            .filter(|w| w.len() >= 3 && !stopwords.contains(w.as_str()))
            .collect()
    }
}

pub(crate) fn rank_lessons(
    index_text: &str,
    notes_dir: &std::path::Path,
    query: &str,
    budget_bytes: usize,
) -> String {
    let max_output_bytes = budget_bytes / 8;
    let query_terms = query.lowercase_words();
    let expanded_query = expand_concept_aliases(&query_terms);

    struct Section {
        heading: String,
        is_pinned_section: bool,
        lines: Vec<LessonLine>,
    }

    struct LessonLine {
        slug: String,
        line_text: String,
        is_pinned: bool,
        score: f64,
        note_data: std::sync::Arc<ParsedNote>,
    }

    let mut sections: Vec<Section> = Vec::new();
    let mut current_section: Option<Section> = None;

    for line in index_text.lines() {
        if line.starts_with("## ") {
            if let Some(sec) = current_section.take() {
                sections.push(sec);
            }
            let heading = line[3..].trim().to_string();
            let is_pinned_section = heading.to_lowercase().contains("how we get things wrong");
            current_section = Some(Section {
                heading,
                is_pinned_section,
                lines: Vec::new(),
            });
        } else if is_lesson_line(line) {
            if current_section.is_none() {
                current_section = Some(Section {
                    heading: "General".to_string(),
                    is_pinned_section: false,
                    lines: Vec::new(),
                });
            }
            if let Some(sec) = current_section.as_mut() {
                if let Some(slug) = extract_slug_from_line(line) {
                    let note_path = notes_dir.join(format!("{}.md", slug));
                    let note_data = read_and_parse_note(&note_path);
                    let is_pinned = sec.is_pinned_section || note_data.pinned;
                    sec.lines.push(LessonLine {
                        slug: slug.to_string(),
                        line_text: line.to_string(),
                        is_pinned,
                        score: if is_pinned { f64::INFINITY } else { 0.0 },
                        note_data,
                    });
                }
            }
        }
    }
    if let Some(sec) = current_section.take() {
        sections.push(sec);
    }

    // Score lessons (lexical + concept aliases + hybrid dense vector cosine similarity)
    let query_vec = if query_terms.is_empty() {
        [0.0f32; hadron_lattice::semantic::EMBED_DIM]
    } else {
        hadron_lattice::semantic::embed_text(query)
    };
    let query_has_vec = query_vec.iter().any(|&v| v != 0.0);

    for sec in &mut sections {
        for lesson in &mut sec.lines {
            if lesson.is_pinned {
                continue;
            }
            let note_data = &lesson.note_data;

            let slug_terms = lesson.slug.lowercase_words();
            let hook_terms = lesson.line_text.lowercase_words();
            let desc_terms = note_data.description.lowercase_words();
            let body_terms = note_data.body.lowercase_words();

            let mut score = 0.0;
            for (q, weight) in &expanded_query {
                let slug_matches = slug_terms.iter().filter(|t| t == &q).count() as f64;
                let hook_matches = hook_terms.iter().filter(|t| t == &q).count() as f64;
                let desc_matches = desc_terms.iter().filter(|t| t == &q).count() as f64;
                let body_matches = body_terms.iter().filter(|t| t == &q).count() as f64;

                score += (slug_matches * 4.0
                    + desc_matches * 3.0
                    + hook_matches * 2.0
                    + body_matches * 1.0) * weight;
            }

            if query_has_vec {
                let note_vec = if note_data.embedding.iter().any(|&v| v != 0.0) {
                    note_data.embedding
                } else {
                    hadron_lattice::semantic::embed_text(&format!(
                        "{} {}",
                        lesson.slug, lesson.line_text
                    ))
                };
                let cos = hadron_lattice::semantic::cosine_similarity(&query_vec, &note_vec);
                if cos >= NUCLEUS_SEMANTIC_COSINE_FLOOR {
                    score += (cos as f64) * 4.0;
                }
            }

            lesson.score = score;
        }
    }

    // Collect all lesson pointers and sort by relevance
    struct Candidate {
        section_idx: usize,
        line_idx: usize,
        score: f64,
        is_pinned: bool,
    }

    let mut candidates: Vec<Candidate> = Vec::new();
    for (sec_i, sec) in sections.iter().enumerate() {
        for (line_i, lesson) in sec.lines.iter().enumerate() {
            candidates.push(Candidate {
                section_idx: sec_i,
                line_idx: line_i,
                score: lesson.score,
                is_pinned: lesson.is_pinned,
            });
        }
    }

    // Sort: pinned first, then by score descending, then original index order
    candidates.sort_by(|a, b| {
        if a.is_pinned != b.is_pinned {
            return b.is_pinned.cmp(&a.is_pinned);
        }
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.section_idx.cmp(&b.section_idx))
            .then_with(|| a.line_idx.cmp(&b.line_idx))
    });

    // Select candidates within budget
    let mut selected_indices: std::collections::HashSet<(usize, usize)> =
        std::collections::HashSet::new();

    let header = "# Memory index\n\nShared by every quark, and injected into every prompt.\n\n";
    let mut current_bytes = header.trim_end().len();

    for cand in candidates {
        if !cand.is_pinned && cand.score <= 0.0 {
            continue;
        }

        let sec = &sections[cand.section_idx];
        let line_text = &sec.lines[cand.line_idx].line_text;
        
        let sec_header_needed = !sections[cand.section_idx]
            .lines
            .iter()
            .enumerate()
            .any(|(li, _)| selected_indices.contains(&(cand.section_idx, li)));

        let sec_header_bytes = if sec_header_needed {
            format!("## {}\n\n", sec.heading).len() + 1
        } else {
            0
        };

        let line_bytes = line_text.len() + 1; // including newline

        if current_bytes + sec_header_bytes + line_bytes > max_output_bytes {
            if cand.is_pinned {
                // Pinned items must fit if possible
                selected_indices.insert((cand.section_idx, cand.line_idx));
                current_bytes += sec_header_bytes + line_bytes;
            } else {
                // Non-pinned items cap at max_output_bytes
                continue;
            }
        } else {
            selected_indices.insert((cand.section_idx, cand.line_idx));
            current_bytes += sec_header_bytes + line_bytes;
        }
    }

    // Render selected lessons in original index order
    let mut out = String::new();
    out.push_str("# Memory index\n\nShared by every quark, and injected into every prompt.\n\n");

    for (sec_i, sec) in sections.iter().enumerate() {
        let selected_in_sec: Vec<&LessonLine> = sec
            .lines
            .iter()
            .enumerate()
            .filter(|(line_i, _)| selected_indices.contains(&(sec_i, *line_i)))
            .map(|(_, line)| line)
            .collect();

        if !selected_in_sec.is_empty() {
            out.push_str(&format!("## {}\n\n", sec.heading));
            for line in selected_in_sec {
                out.push_str(&line.line_text);
                out.push('\n');
            }
            out.push('\n');
        }
    }

    out.trim_end().to_string()
}


#[cfg(test)]
mod tests {
    use super::{bounded_window, rank_lessons};
    use hadron_lattice::{Event, Kind};
    use std::fs;
    use tempfile::TempDir;

    fn setup_test_notes() -> (TempDir, String) {
        let temp = TempDir::new().unwrap();
        let notes_dir = temp.path().join("notes");
        fs::create_dir_all(&notes_dir).unwrap();

        // Create sample note files
        fs::write(
            notes_dir.join("compiled-is-not-running.md"),
            "---\ndescription: A patch that compiles is not a feature that runs\n---\nFind its caller before reporting it works.",
        ).unwrap();

        fs::write(
            notes_dir.join("git-worktrees.md"),
            "---\ndescription: Git worktree management and checkout isolation\n---\nWorktrees isolate branches cleanly.",
        ).unwrap();

        fs::write(
            notes_dir.join("unindexed-note.md"),
            "---\ndescription: Unindexed note about database migration\n---\nDatabase migrations need locks.",
        ).unwrap();

        let index_text = r#"# Memory index

## How we get things wrong

- [compiled-is-not-running](notes/compiled-is-not-running.md) — A patch that compiles is not a feature that runs; find caller

## The shared tree

- [git-worktrees](notes/git-worktrees.md) — Git worktree management and checkout isolation
"#;

        (temp, index_text.to_string())
    }

    #[test]
    fn rank_lessons_pins_wrong_section_and_ranks_relevant_notes() {
        let (temp, index_text) = setup_test_notes();
        let notes_dir = temp.path().join("notes");

        let result = rank_lessons(&index_text, &notes_dir, "worktree isolation", 100_000);
        assert!(result.contains("## How we get things wrong"), "Must contain pinned section");
        assert!(result.contains("compiled-is-not-running"), "Must contain pinned lesson");
        assert!(result.contains("git-worktrees"), "Must rank relevant note for worktree query");
    }

    #[test]
    fn rank_lessons_determinism() {
        let (temp, index_text) = setup_test_notes();
        let notes_dir = temp.path().join("notes");

        let res1 = rank_lessons(&index_text, &notes_dir, "worktree query", 100_000);
        let res2 = rank_lessons(&index_text, &notes_dir, "worktree query", 100_000);
        assert_eq!(res1, res2, "Scoring and ranking must be deterministic");
    }

    #[test]
    fn rank_lessons_negative_control_returns_pinned_only() {
        let (temp, index_text) = setup_test_notes();
        let notes_dir = temp.path().join("notes");

        let result = rank_lessons(&index_text, &notes_dir, "xyzabc_nonexistent_query", 100_000);
        assert!(result.contains("## How we get things wrong"), "Must contain pinned section");
        assert!(result.contains("compiled-is-not-running"), "Must contain pinned lesson");
        assert!(!result.contains("git-worktrees"), "Must NOT contain unrelated lesson");
    }

    #[test]
    fn rank_lessons_preserves_index_order() {
        let (temp, index_text) = setup_test_notes();
        let notes_dir = temp.path().join("notes");

        let result = rank_lessons(&index_text, &notes_dir, "compiles worktree", 100_000);
        let pos_wrong = result.find("## How we get things wrong").unwrap();
        let pos_tree = result.find("## The shared tree").unwrap();
        assert!(pos_wrong < pos_tree, "Index order must be preserved");
    }

    #[test]
    fn rank_lessons_honors_pinned_frontmatter_flag() {
        let temp = TempDir::new().unwrap();
        let notes_dir = temp.path().join("notes");
        fs::create_dir_all(&notes_dir).unwrap();

        fs::write(
            notes_dir.join("pinned-by-fm.md"),
            "---\ndescription: Pinned via frontmatter\npinned: true\n---\nAlways pinned.",
        ).unwrap();

        let index_text = r#"# Memory index

## Architectural Rules

- [pinned-by-fm](notes/pinned-by-fm.md) — Pinned via frontmatter
"#;

        let result = rank_lessons(index_text, &notes_dir, "xyzabc_unrelated_query", 100_000);
        assert!(result.contains("pinned-by-fm"), "Note with pinned: true frontmatter must be included even for unrelated queries");
    }

    #[test]
    fn rank_lessons_semantic_concept_expansion() {
        let temp = TempDir::new().unwrap();
        let notes_dir = temp.path().join("notes");
        fs::create_dir_all(&notes_dir).unwrap();

        fs::write(
            notes_dir.join("workspace-setup.md"),
            "---\ndescription: Isolated branch directory management\n---\nRules for repo checkouts.",
        ).unwrap();

        let index_text = r#"# Memory index

## Workspace

- [workspace-setup](notes/workspace-setup.md) — Isolated branch directory management
"#;

        // Query contains "worktree", note contains "isolated branch directory" and "repo checkouts". Zero exact word overlap!
        let result = rank_lessons(index_text, &notes_dir, "worktree", 100_000);
        assert!(result.contains("workspace-setup"), "Concept expansion for 'worktree' must match 'workspace' and 'isolated branch directory'");
    }

    #[test]
    fn rank_lessons_uses_mtime_cached_notes() {
        let temp = TempDir::new().unwrap();
        let notes_dir = temp.path().join("notes");
        fs::create_dir_all(&notes_dir).unwrap();

        let note_file = notes_dir.join("cached-note.md");
        fs::write(
            &note_file,
            "---\ndescription: Initial description\n---\nInitial content.",
        ).unwrap();

        let index_text = r#"# Memory index

## Cache Test

- [cached-note](notes/cached-note.md) — Initial description
"#;

        let res1 = rank_lessons(index_text, &notes_dir, "Initial", 100_000);
        assert!(res1.contains("cached-note"));

        // Overwrite file with new content
        std::thread::sleep(std::time::Duration::from_millis(10));
        fs::write(
            &note_file,
            "---\ndescription: Updated description\n---\nUpdated content.",
        ).unwrap();

        let res2 = rank_lessons(index_text, &notes_dir, "Updated", 100_000);
        assert!(res2.contains("cached-note"), "Cache must invalidate when mtime changes and find updated term");
    }

    #[test]
    fn rank_lessons_respects_budget_fraction() {
        let (temp, index_text) = setup_test_notes();
        let notes_dir = temp.path().join("notes");

        // Budget 2400 bytes -> max output 300 bytes. Pinned section takes 227 bytes.
        // Adding non-pinned git-worktrees would take >350 bytes, so it must be capped out.
        let result = rank_lessons(&index_text, &notes_dir, "compiles worktree database", 2400);
        assert!(result.len() <= 300, "Result length {} must be <= budget / 8 (300)", result.len());
        assert!(!result.contains("git-worktrees"), "Non-pinned lesson must be excluded due to budget cap");
    }

    #[test]
    fn rank_lessons_stress_50_sections_budget_precision() {
        let temp = TempDir::new().unwrap();
        let notes_dir = temp.path().join("notes");
        fs::create_dir_all(&notes_dir).unwrap();

        let mut index_text = String::from(
            "# Memory index\n\n## How we get things wrong\n\n- [pinned-note](notes/pinned-note.md) — Pinned lesson\n\n"
        );
        fs::write(
            notes_dir.join("pinned-note.md"),
            "---\ndescription: Pinned note\n---\nPinned content.",
        ).unwrap();

        for i in 0..50 {
            let slug = format!("note-{}", i);
            fs::write(
                notes_dir.join(format!("{}.md", slug)),
                format!("---\ndescription: Lesson description {}\n---\nBody text for {}", i, i),
            ).unwrap();

            index_text.push_str(&format!(
                "## Section {}\n\n- [{}]({}.md) — Lesson description {}\n\n",
                i, slug, slug, i
            ));
        }

        for budget in (500..10_000).step_by(17) {
            let max_allowed = budget / 8;
            let result = rank_lessons(&index_text, &notes_dir, "Lesson description", budget);
            if result.contains("## Section ") {
                assert!(
                    result.len() <= max_allowed,
                    "Budget overflow with non-pinned items: result.len()={} exceeded max_allowed={} for budget_bytes={}",
                    result.len(),
                    max_allowed,
                    budget
                );
            }
        }
    }

    #[test]
    fn rank_lessons_adversarial_exhaustive_budget_precision() {
        let temp = TempDir::new().unwrap();
        let notes_dir = temp.path().join("notes");
        fs::create_dir_all(&notes_dir).unwrap();

        fs::write(
            notes_dir.join("pinned-note.md"),
            "---\ndescription: Pinned note\n---\nPinned content.",
        ).unwrap();

        let section_counts = [0, 1, 2, 5, 10, 25, 50, 100];

        for &num_sections in &section_counts {
            let mut index_text = String::from(
                "# Memory index\n\n## How we get things wrong\n\n- [pinned-note](notes/pinned-note.md) — Pinned lesson\n\n"
            );

            for i in 0..num_sections {
                let slug = format!("note-{}-val", i);
                fs::write(
                    notes_dir.join(format!("{}.md", slug)),
                    format!("---\ndescription: Target match keyword {}\n---\nBody match text {}", i, i),
                ).unwrap();

                let heading_padding = "X".repeat(i % 15);
                index_text.push_str(&format!(
                    "## Section Heading {} {}\n\n- [{}]({}.md) — Target match keyword {} extra info {}\n\n",
                    i, heading_padding, slug, slug, i, "Y".repeat((i * 7) % 30)
                ));
            }

            let budgets = (0..=2000).chain((2001..15_000).step_by(13));

            for budget in budgets {
                let max_allowed = budget / 8;
                let result = rank_lessons(&index_text, &notes_dir, "Target match keyword", budget);

                let contains_non_pinned = (0..num_sections).any(|i| result.contains(&format!("## Section Heading {}", i)));

                if contains_non_pinned {
                    assert!(
                        result.len() <= max_allowed,
                        "Budget overflow: result.len()={} > max_allowed={} for budget={} with {} sections",
                        result.len(),
                        max_allowed,
                        budget,
                        num_sections
                    );
                }
            }
        }
    }

    #[test]
    fn rank_lessons_adversarial_interleaved_multi_note_sections() {
        let temp = TempDir::new().unwrap();
        let notes_dir = temp.path().join("notes");
        fs::create_dir_all(&notes_dir).unwrap();

        let mut index_text = String::from(
            "# Memory index\n\n## How we get things wrong\n\n- [pinned](notes/pinned.md) — Pinned\n\n"
        );
        fs::write(notes_dir.join("pinned.md"), "pinned").unwrap();

        for s in 0..10 {
            index_text.push_str(&format!("## Category Section {}\n\n", s));
            for n in 0..5 {
                let slug = format!("sec-{}-note-{}", s, n);
                let score_word = if n % 2 == 0 { "alpha" } else { "beta" };
                fs::write(
                    notes_dir.join(format!("{}.md", slug)),
                    format!("---\ndescription: Note {} {}\n---\nBody {}", n, score_word, score_word),
                ).unwrap();
                index_text.push_str(&format!(
                    "- [{}]({}.md) — Note line {} {}\n",
                    slug, slug, n, score_word
                ));
            }
            index_text.push('\n');
        }

        for &query in &["alpha", "beta", "alpha beta"] {
            for budget in (300..8000).step_by(3) {
                let max_allowed = budget / 8;
                let result = rank_lessons(&index_text, &notes_dir, query, budget);
                let contains_category = result.contains("## Category Section");
                if contains_category {
                    assert!(
                        result.len() <= max_allowed,
                        "Interleaved test overflow: len={} > max={} for budget={} query='{}'",
                        result.len(),
                        max_allowed,
                        budget,
                        query
                    );
                }
            }
        }
    }

    #[test]
    fn rank_lessons_multibyte_utf8_and_unicode_edge_cases() {
        let temp = TempDir::new().unwrap();
        let notes_dir = temp.path().join("notes");
        fs::create_dir_all(&notes_dir).unwrap();

        let index_text = r#"# Memory index

## How we get things wrong

- [pinned-error](notes/pinned-error.md) — pinned lesson with unicode ⚡

## 🚨 错误 Handling & Security (安全) 🚀

- [utf8-lesson-1](notes/utf8-lesson-1.md) — Multi-byte description: 🚀 Über system error & 🐛 bug
- [utf8-lesson-2](notes/utf8-lesson-2.md) — 日本語のレッスン Description with 🔐 security
"#;

        fs::write(
            notes_dir.join("pinned-error.md"),
            "---\ndescription: pinned lesson with unicode ⚡\n---\nBody text.",
        ).unwrap();

        fs::write(
            notes_dir.join("utf8-lesson-1.md"),
            "---\ndescription: 🚀 Über system error & 🐛 bug\n---\nDetailed body.",
        ).unwrap();

        fs::write(
            notes_dir.join("utf8-lesson-2.md"),
            "---\ndescription: 日本語のレッスン Description with 🔐 security\n---\nSecurity details.",
        ).unwrap();

        for budget in (500..5000).step_by(11) {
            let max_allowed = budget / 8;
            let result = rank_lessons(index_text, &notes_dir, "Über security 日本語", budget);

            assert!(std::str::from_utf8(result.as_bytes()).is_ok(), "Output must be valid UTF-8");

            if result.contains("## 🚨 错误 Handling") {
                assert!(
                    result.len() <= max_allowed,
                    "UTF-8 budget overflow: result.len()={} > max_allowed={} for budget={}",
                    result.len(),
                    max_allowed,
                    budget
                );
            }
        }
    }

    #[test]
    fn rank_lessons_zero_and_tiny_budgets() {
        let (temp, index_text) = setup_test_notes();
        let notes_dir = temp.path().join("notes");

        for &budget in &[0, 1, 7, 8, 15, 69, 70, 71, 100] {
            let result = rank_lessons(&index_text, &notes_dir, "worktree isolation", budget);
            assert!(result.contains("## How we get things wrong"), "Pinned section must always be included even with 0 budget");
            assert!(result.contains("compiled-is-not-running"), "Pinned lesson must always be included");
            assert!(!result.contains("git-worktrees"), "Non-pinned lessons must be excluded when budget is insufficient");
        }
    }

    #[test]
    fn rank_lessons_adversarial_huge_notes_and_index() {
        let temp = TempDir::new().unwrap();
        let notes_dir = temp.path().join("notes");
        fs::create_dir_all(&notes_dir).unwrap();

        // Create a note with 1MB of text
        let huge_body = "word ".repeat(200_000);
        let huge_note_content = format!("---\ndescription: Huge note description with targeted query term\n---\n{}", huge_body);
        fs::write(notes_dir.join("huge-note.md"), huge_note_content).unwrap();

        // Build index with 1,000 sections
        let mut index_text = String::from("# Memory index\n\n## How we get things wrong\n\n- [huge-note](notes/huge-note.md) — Pinned huge note\n\n");
        for i in 0..1000 {
            let slug = format!("small-note-{}", i);
            fs::write(
                notes_dir.join(format!("{}.md", slug)),
                format!("---\ndescription: Small note {}\n---\nContent {}", i, i),
            ).unwrap();
            index_text.push_str(&format!("## Section {}\n\n- [{}]({}.md) — Note line {}\n\n", i, slug, slug, i));
        }

        let start = std::time::Instant::now();
        let result = rank_lessons(&index_text, &notes_dir, "targeted query term", 32_000);
        let elapsed = start.elapsed();

        assert!(result.contains("huge-note"), "Must contain huge note");
        assert!(elapsed.as_secs() < 5, "Huge input processing took too long: {:?}", elapsed);
    }

    #[test]
    fn rank_lessons_adversarial_complex_unicode_and_emojis() {
        let temp = TempDir::new().unwrap();
        let notes_dir = temp.path().join("notes");
        fs::create_dir_all(&notes_dir).unwrap();

        let index_text = r#"# Memory index

## How we get things wrong

- [unicode-pinned](notes/unicode-pinned.md) — Pinned 👨‍👩‍👧‍👦 🏴󠁧󠁢󠁳󠁣󠁴󠁿

## 🤖 AI & ML (人工知能) 🚀

- [emoji-note](notes/emoji-note.md) — ⚡ Multi-byte 🦀 Rust & 🐍 Python
- [rtl-note](notes/rtl-note.md) —  مرحبا بالعالم zero width space
- [accent-note](notes/accent-note.md) — Café vs Café unicode nfc nfd
"#;

        fs::write(
            notes_dir.join("unicode-pinned.md"),
            "---\ndescription: Pinned 👨‍👩‍👧‍👦\n---\nBody",
        ).unwrap();

        fs::write(
            notes_dir.join("emoji-note.md"),
            "---\ndescription: ⚡ Multi-byte 🦀 Rust & 🐍 Python\n---\nBody",
        ).unwrap();

        fs::write(
            notes_dir.join("rtl-note.md"),
            "---\ndescription: مرحبا بالعالم\n---\nArabic text",
        ).unwrap();

        fs::write(
            notes_dir.join("accent-note.md"),
            "---\ndescription: Café vs Café\n---\nAccents",
        ).unwrap();

        let queries = [
            "🦀 Rust 🐍",
            "👨‍👩‍👧‍👦 🏴󠁧󠁢󠁳󠁣󠁴󠁿",
            "مرحبا",
            "Café",
            "\u{200B}\u{0007}\u{0000}",
            "🤖 人工知能",
        ];

        for query in queries {
            let result = rank_lessons(index_text, &notes_dir, query, 16_000);
            assert!(std::str::from_utf8(result.as_bytes()).is_ok(), "Result must be valid UTF-8 for query '{}'", query);
            assert!(result.contains("## How we get things wrong"));
        }
    }

    #[test]
    fn rank_lessons_adversarial_special_regex_and_glob_chars() {
        let (temp, index_text) = setup_test_notes();
        let notes_dir = temp.path().join("notes");

        let adversarial_queries = [
            ".*",
            "[a-z]",
            "(foo|bar)",
            "\\",
            "?",
            "^",
            "$",
            "%",
            "*",
            "+",
            "{1,2}",
            "[^0-9]",
            "\\d \\w \\b \\s",
            "(?:abc) (?=def) ^.*$",
            "' OR '1'='1 --",
            "; DROP TABLE notes;",
            "$(whoami)",
            "`cat /etc/passwd`",
            "\\\\\\\\\\\\\\\\",
            "???***",
        ];

        for q in adversarial_queries {
            let result = rank_lessons(&index_text, &notes_dir, q, 100_000);
            assert!(result.contains("## How we get things wrong"), "Failed safely on query: {}", q);
        }
    }

    #[test]
    fn rank_lessons_adversarial_malformed_markdown_and_headers() {
        let temp = TempDir::new().unwrap();
        let notes_dir = temp.path().join("notes");
        fs::create_dir_all(&notes_dir).unwrap();

        let malformed_index = r#"
##
## 
### Not level 2
###### Deep header
## Valid Section Header
- [good-slug](notes/good-slug.md) — Normal lesson
- broken bracket [slug](notes/slug.md
- [empty-link]() — Empty link
- [ ](notes/empty-slug.md) — Empty slug
- [spaces in slug](notes/spaces in slug.md) — Spaced slug
- [unclosed-link(notes/unclosed.md) — Missing closing bracket
- **bold-only** — Legacy bold format
- plain text without bullet
## How we get things wrong
- [pinned](notes/pinned.md) — Pinned item
"#;

        fs::write(notes_dir.join("good-slug.md"), "---\ndescription: Good\n---\nBody").unwrap();
        fs::write(notes_dir.join("pinned.md"), "---\ndescription: Pinned\n---\nBody").unwrap();
        fs::write(notes_dir.join("spaces in slug.md"), "Spaced").unwrap();

        let result = rank_lessons(malformed_index, &notes_dir, "Good lesson", 50_000);
        assert!(result.contains("## How we get things wrong"));
        assert!(result.contains("pinned"));

        // Malformed note files
        fs::write(notes_dir.join("bad-fm1.md"), "---\nno end fm").unwrap();
        fs::write(notes_dir.join("bad-fm2.md"), "------").unwrap();
        fs::write(notes_dir.join("bad-fm3.md"), "description: no dashes").unwrap();
        fs::write(notes_dir.join("bad-fm4.md"), "---\ndescription:\n---").unwrap();

        let malformed_index_2 = r#"
## Section 1
- [bad-fm1](notes/bad-fm1.md) — Bad 1
- [bad-fm2](notes/bad-fm2.md) — Bad 2
- [bad-fm3](notes/bad-fm3.md) — Bad 3
- [bad-fm4](notes/bad-fm4.md) — Bad 4
"#;

        let result2 = rank_lessons(malformed_index_2, &notes_dir, "description", 50_000);
        assert!(std::str::from_utf8(result2.as_bytes()).is_ok());
    }

    #[test]
    fn rank_lessons_adversarial_empty_and_nonexistent_notes_dir() {
        let index_text = r#"# Memory index
## Section 1
- [test-slug](notes/test-slug.md) — Test slug description
"#;
        let non_existent = std::path::Path::new("/tmp/non_existent_hadron_dir_99999");
        let result = rank_lessons(index_text, non_existent, "Test slug", 50_000);
        assert!(result.contains("test-slug"));

        let temp = TempDir::new().unwrap();
        let empty_dir = temp.path().join("empty_notes");
        fs::create_dir_all(&empty_dir).unwrap();
        let result2 = rank_lessons(index_text, &empty_dir, "Test slug", 50_000);
        assert!(result2.contains("test-slug"));
    }

    #[test]
    fn rank_lessons_adversarial_extreme_budgets() {
        let (temp, index_text) = setup_test_notes();
        let notes_dir = temp.path().join("notes");

        // Test budget = 0, 1, 2, 7, 8, usize::MAX
        for &budget in &[0, 1, 2, 7, 8, 15, 63, 64, 100, 10_000, usize::MAX / 10] {
            let result = rank_lessons(&index_text, &notes_dir, "worktree isolation", budget);
            assert!(result.contains("## How we get things wrong"));
        }
    }

    #[test]
    fn bounded_window_adversarial() {
        let events = vec![];
        let window = bounded_window(&events, 1000);
        assert!(window.is_empty());

        let events_huge = (0..10_000).map(|i| Event::new(
            hadron_lattice::Actor::Gluon,
            None,
            Kind::Message { body: format!("Message {}", i) },
        )).collect::<Vec<_>>();

        let window_huge = bounded_window(&events_huge, 1024);
        assert!(!window_huge.is_empty());
        assert!(window_huge.len() < 100);
    }

    #[test]
    fn compact_invariants_for_task_compacts_slim_and_unrelated_sections() {
        let padding = "x".repeat(2500);
        let always = format!(
            "# Invariants Registry\n\n\
             ## GUI & Rendering Constraints\n\
             - **UI Is Display Only**: {padding}\n\
             - **Char Boundary Safety**: keep UTF-8 boundaries\n\n\
             ## IPC & Swarm Protocol\n\
             - **NDJSON Message Framing**: {padding}\n"
        );
        // Slim broadcast turn emits compact section index only.
        let slim = super::compact_invariants_for_task(&always, "@team brainstorm", true);
        assert!(slim.len() < 512, "slim invariants should be tiny, got {} bytes", slim.len());
        assert!(slim.contains("**GUI & Rendering Constraints** (2 rules)"));
        assert!(slim.contains("**IPC & Swarm Protocol** (1 rules)"));

        // Coding turn mentioning NDJSON keeps IPC section full and compacts GUI section to rule titles.
        let scoped = super::compact_invariants_for_task(&always, "fix NDJSON framing in daemon", false);
        assert!(scoped.contains(&padding), "matching IPC section stays in full");
        assert!(scoped.contains("- **UI Is Display Only**"));
        assert!(scoped.contains("- **Char Boundary Safety**"));
        assert!(!scoped.contains("keep UTF-8 boundaries"), "unrelated GUI body should be indexed, not verbatim");
    }

    #[test]
    fn filter_nucleus_digest_for_task_omits_on_slim_and_filters_by_keyword() {
        let padding = "detail ".repeat(400);
        let digest = format!(
            "# Hadron Workspace Feature Map\n\
             | Feature | Description | Status | Entrypoint Files |\n\
             |---|---|---|---|\n\
             | **Chamber GUI** | GPUI desktop {padding} | Active | `crates/hadron-chamber/src/app/mod.rs` |\n\
             | **Gluon Engine** | Swarm daemon {padding} | Active | `crates/hadron-gluon/src/engine.rs` |\n\
             ## Component Logic & Details\n\
             - PTY Terminal — Live\n"
        );
        let slim = super::filter_nucleus_digest_for_task(&digest, "@team hi", true);
        assert!(slim.contains("Omitted for conversational/broadcast turn"));

        let scoped = super::filter_nucleus_digest_for_task(&digest, "update Gluon daemon routing", false);
        assert!(scoped.contains("**Gluon Engine**"));
        assert!(!scoped.contains("**Chamber GUI**"));
        assert!(scoped.contains("1 other feature row(s) omitted"));
        assert!(scoped.contains("## Component Logic & Details"));
    }

    #[test]
    fn filter_nucleus_digest_for_task_enforces_total_byte_cap_on_line_boundaries() {
        let row = |i: usize| format!("| **Gluon Feature {i}** | gluon daemon {} | Active |", "ü".repeat(200));
        let rows: Vec<String> = (0..120).map(row).collect();
        let digest = format!("| Feature | Description | Status |\n|---|---|---|\n{}\n", rows.join("\n"));
        assert!(digest.len() > 3 * super::DIGEST_MAX_BYTES);
        // Every row matches the task keyword, so the row filter keeps them all.
        let out = super::filter_nucleus_digest_for_task(&digest, "gluon daemon work", false);
        assert!(out.len() <= super::DIGEST_MAX_BYTES + 200, "len {}", out.len());
        assert!(out.contains("feature-map line(s) omitted at the 12 KiB digest cap"), "{out}");
        for line in out.lines() {
            assert!(line.starts_with('|') || line.starts_with("_("), "split line: {line}");
            assert!(!line.starts_with('|') || line.ends_with('|'), "row cut mid-way: {line}");
        }
        // Under the cap, output is unchanged by the total cap.
        let small = "| **A** | Live |".to_string();
        assert_eq!(super::cap_digest_total(small.clone(), super::DIGEST_MAX_BYTES), small);
    }

    #[test]
    fn rank_lessons_hybrid_vector_recalls_zero_overlap_domain_note() {
        let temp = TempDir::new().unwrap();
        let notes_dir = temp.path().join("notes");
        fs::create_dir_all(&notes_dir).unwrap();

        fs::write(
            notes_dir.join("release-integrity.md"),
            "---\ndescription: Verify installer sha256 checksum for release tags\n---\nFail closed before restarting binary.",
        )
        .unwrap();

        let index_text = r#"# Memory index

## Updates

- [release-integrity](notes/release-integrity.md) — Verify installer sha256 checksum for release tags
"#;

        // Zero exact words overlap and none are in expand_concept_aliases; hybrid vector embedding bridges them.
        let hit = rank_lessons(index_text, &notes_dir, "periodic update polling", 100_000);
        assert!(
            hit.contains("release-integrity"),
            "hybrid vector similarity should retrieve zero-overlap update note, got:\n{hit}"
        );

        // Negative control must still exclude unrelated queries.
        let miss = rank_lessons(index_text, &notes_dir, "xyzabc_unrelated_query", 100_000);
        assert!(
            !miss.contains("release-integrity"),
            "negative-control query must not leak unrelated note, got:\n{miss}"
        );
    }

    #[test]
    fn note_cache_state_enforces_entry_and_byte_lru_caps() {
        let now = std::time::SystemTime::UNIX_EPOCH;
        let make_note = |body: &str| {
            std::sync::Arc::new(super::ParsedNote {
                description: String::new(),
                pinned: false,
                body: body.to_string(),
                embedding: [0.0; hadron_lattice::semantic::EMBED_DIM],
            })
        };
        let p0 = std::path::PathBuf::from("n0.md");
        let p1 = std::path::PathBuf::from("n1.md");
        let p2 = std::path::PathBuf::from("n2.md");

        let mut cache = super::NoteCacheState::default();
        cache.insert_capped(p0.clone(), now, make_note("aaaa"), 2, 100);
        cache.insert_capped(p1.clone(), now, make_note("bbbb"), 2, 100);
        // Touch p0 so p1 becomes LRU.
        assert!(cache.get(&p0, now).is_some());
        cache.insert_capped(p2.clone(), now, make_note("cccc"), 2, 100);
        assert_eq!(cache.entries.len(), 2);
        assert!(cache.entries.contains_key(&p0));
        assert!(!cache.entries.contains_key(&p1));
        assert!(cache.entries.contains_key(&p2));

        // Byte budget evicts LRU entries.
        cache.insert_capped(std::path::PathBuf::from("big.md"), now, make_note("123456"), 10, 10);
        assert!(cache.total_bytes <= 10, "total_bytes {} > 10", cache.total_bytes);

        // Single note exceeding max_bytes is not cached (and evicts any stale copy).
        let huge_path = std::path::PathBuf::from("huge.md");
        cache.insert_capped(huge_path.clone(), now, make_note("12345678901"), 10, 10);
        assert!(!cache.entries.contains_key(&huge_path));
    }

    #[test]
    fn read_and_parse_note_does_not_sticky_cache_read_errors() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("unreadable.md");
        // Directory triggers read failure while still having valid metadata mtime.
        fs::create_dir(&path).unwrap();
        let miss = super::read_and_parse_note(&path);
        assert!(miss.body.is_empty());
        assert!(!super::NOTE_CACHE.lock().unwrap().entries.contains_key(&path));
    }
}



