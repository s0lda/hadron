use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use regex::Regex;

fn index_md_link_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\[([^\]]+)\]\((notes/[^\)]+\.md)\)").expect("static regex"))
}

fn index_wiki_link_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\[\[([^\]]+)\]\]").expect("static regex"))
}

fn invariant_note_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"notes/([a-zA-Z0-9_\-\.]+\.md)").expect("static regex"))
}

/// Per-line cap (in chars) for `.hadron/nucleus/features.md` routing rows and `Status` lines.
///
/// Single source of truth shared by `hadron-gatekeeper`, `hadron-forge`, and `hadron-gluon`.
pub const FEATURE_ROW_MAX_CHARS: usize = 600;

/// Per-hook cap (in chars) for `.hadron/nucleus/index.md` lesson pointer lines.
///
/// Single source of truth enforcing Standard Model Rule 9 (`~100 chars`).
pub const INDEX_HOOK_MAX_CHARS: usize = 100;

/// Maximum size (`8 MiB`) of a single nucleus markdown file read by [`NucleusIntegrityLinter`].
pub const MAX_NUCLEUS_LINT_DOC_BYTES: usize = 8 * 1024 * 1024;

/// Return formatted labels (`line <n>: <slug> (<chars> chars)`) for every `index.md`
/// lesson pointer (`- [slug](notes/slug.md) — hook`, `- [slug](notes/slug.md) - hook`,
/// or `[[slug]]` variants) whose hook exceeds [`INDEX_HOOK_MAX_CHARS`] chars.
pub fn find_oversized_index_hooks(index_md: &str) -> Vec<String> {
    let mut out = Vec::new();
    for (line_idx, line) in index_md.lines().enumerate() {
        let trimmed = line.trim();
        if (!trimmed.starts_with("- [")
            && !trimmed.starts_with("* [")
            && !trimmed.starts_with("- [[")
            && !trimmed.starts_with("* [["))
            || trimmed.starts_with("- [`")
            || trimmed.starts_with("* [`")
            || trimmed.contains("<slug>")
        {
            continue;
        }
        let (slug, tail) = if let Some(rest) = trimmed
            .strip_prefix("- [[")
            .or_else(|| trimmed.strip_prefix("* [["))
        {
            let Some((slug, after_wiki)) = rest.split_once("]]") else {
                continue;
            };
            (slug.trim(), after_wiki.trim_start())
        } else {
            let Some(open) = trimmed.find('[') else {
                continue;
            };
            let Some(close_rel) = trimmed[open + 1..].find(']') else {
                continue;
            };
            let slug = trimmed[open + 1..open + 1 + close_rel].trim();
            let after_bracket = &trimmed[open + 1 + close_rel + 1..];
            let Some(rest) = after_bracket.strip_prefix('(') else {
                continue;
            };
            let Some((_, after_paren)) = rest.split_once(')') else {
                continue;
            };
            (slug, after_paren.trim_start())
        };
        let hook = if let Some(rest) = tail.strip_prefix('—') {
            rest.trim()
        } else if let Some(rest) = tail
            .strip_prefix('-')
            .filter(|r| r.starts_with(char::is_whitespace))
        {
            rest.trim()
        } else {
            continue;
        };
        let hook_chars = hook.chars().count();
        if hook_chars > INDEX_HOOK_MAX_CHARS {
            out.push(format!("line {}: {slug} ({hook_chars} chars)", line_idx + 1));
        }
    }
    out
}

/// Whether one `features.md` line exceeds [`FEATURE_ROW_MAX_CHARS`].
pub fn is_oversized_feature_row(line: &str) -> bool {
    line.trim().chars().count() > FEATURE_ROW_MAX_CHARS
}

/// Return formatted labels (`<feature> (<chars> chars)`) for every `features.md` table row or
/// `Status` line exceeding [`FEATURE_ROW_MAX_CHARS`].
pub fn find_oversized_feature_rows(features_md: &str) -> Vec<String> {
    features_md
        .lines()
        .map(str::trim)
        .filter(|l| {
            l.starts_with('|')
                || l.starts_with("- **Status**:")
                || l.starts_with("**Status**:")
        })
        .filter(|l| is_oversized_feature_row(l))
        .map(|l| {
            let label = l
                .trim_start_matches('|')
                .split('|')
                .next()
                .unwrap_or("")
                .replace("**", "");
            let label: String = label.trim().chars().take(60).collect();
            format!("{label} ({} chars)", l.chars().count())
        })
        .collect()
}

/// Health report returned by the Nucleus integrity linter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NucleusHealthReport {
    pub index_bytes: usize,
    pub index_budget: usize,
    pub budget_exceeded: bool,
    pub orphaned_notes: Vec<PathBuf>,
    pub broken_links: Vec<String>,
    pub oversized_feature_rows: Vec<String>,
    pub oversized_index_hooks: Vec<String>,
    pub total_notes: usize,
    pub indexed_notes: usize,
    pub index_pointers: usize,
}

impl NucleusHealthReport {
    /// Returns true if the nucleus is fully healthy (no broken links, no orphans,
    /// no oversized `features.md` rows, no oversized `index.md` hooks, and under budget).
    pub fn is_healthy(&self) -> bool {
        !self.budget_exceeded
            && self.orphaned_notes.is_empty()
            && self.broken_links.is_empty()
            && self.oversized_feature_rows.is_empty()
            && self.oversized_index_hooks.is_empty()
    }

    /// Return human-readable health warnings for all detected nucleus violations,
    /// including `.hadron/nucleus/features.md` rows exceeding [`FEATURE_ROW_MAX_CHARS`]
    /// and `.hadron/nucleus/index.md` hooks exceeding [`INDEX_HOOK_MAX_CHARS`].
    pub fn warnings(&self) -> Vec<String> {
        let mut out = Vec::new();
        if self.budget_exceeded {
            out.push(format!(
                "index.md exceeds byte budget ({} / {} B)",
                self.index_bytes, self.index_budget
            ));
        }
        for link in &self.broken_links {
            out.push(format!("broken nucleus link: {link}"));
        }
        for orphan in &self.orphaned_notes {
            let name = orphan
                .file_name()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_else(|| orphan.display().to_string());
            out.push(format!("orphaned nucleus note: notes/{name}"));
        }
        for row in &self.oversized_feature_rows {
            out.push(format!(
                "features.md row exceeds {FEATURE_ROW_MAX_CHARS}-char cap: {row}"
            ));
        }
        for hook in &self.oversized_index_hooks {
            out.push(format!(
                "index.md hook exceeds {INDEX_HOOK_MAX_CHARS}-char cap: {hook}"
            ));
        }
        out
    }
}

/// Automated health linter auditing `.hadron/nucleus/` for integrity.
pub struct NucleusIntegrityLinter {
    byte_budget: usize,
}

fn strip_code_blocks_and_spans(content: &str) -> String {
    let mut clean = String::with_capacity(content.len());
    let mut in_block = false;

    for line in content.lines() {
        if line.trim_start().starts_with("```") {
            in_block = !in_block;
            clean.push('\n');
            continue;
        }
        if in_block {
            clean.push('\n');
            continue;
        }
        let mut idx = 0;
        let bytes = line.as_bytes();
        while idx < bytes.len() {
            if bytes[idx] == b'`' {
                let mut tick_count = 1;
                while idx + tick_count < bytes.len() && bytes[idx + tick_count] == b'`' {
                    tick_count += 1;
                }
                let needle = &line[idx..idx + tick_count];
                let after = idx + tick_count;
                if let Some(rel_end) = line[after..].find(needle) {
                    idx = after + rel_end + tick_count;
                    continue;
                }
                clean.push_str(needle);
                idx = after;
            } else if let Some(ch) = line[idx..].chars().next() {
                clean.push(ch);
                idx += ch.len_utf8();
            } else {
                break;
            }
        }
        clean.push('\n');
    }
    clean
}

fn extract_note_slugs_from_markdown(content: &str) -> Vec<String> {
    let content = strip_code_blocks_and_spans(content);
    let mut links = HashSet::new();

    // Wiki-links [[slug]]
    let mut cursor = 0;
    while let Some(start) = content[cursor..].find("[[") {
        let abs_start = cursor + start + 2;
        if let Some(end) = content[abs_start..].find("]]") {
            let raw_slug = content[abs_start..abs_start + end].trim();
            let slug = raw_slug.strip_suffix(".md").unwrap_or(raw_slug).trim().to_string();
            if !slug.is_empty() && !slug.contains('<') && !slug.contains('>') {
                links.insert(slug);
            }
            cursor = abs_start + end + 2;
        } else {
            break;
        }
    }

    // Markdown links: (notes/slug.md) or (notes/slug)
    let mut cursor_md = 0;
    while let Some(start) = content[cursor_md..].find("](notes/") {
        let abs_start = cursor_md + start + 8;
        if let Some(end) = content[abs_start..].find(')') {
            let raw_target = &content[abs_start..abs_start + end];
            let slug = raw_target.strip_suffix(".md").unwrap_or(raw_target).trim().to_string();
            if !slug.is_empty() && !slug.contains('<') && !slug.contains('>') {
                links.insert(slug);
            }
            cursor_md = abs_start + end + 1;
        } else {
            break;
        }
    }

    links.into_iter().collect()
}

impl NucleusIntegrityLinter {
    /// Standard Model Rule 9: 32 KB prompt budget for `.hadron/nucleus/index.md`.
    pub const DEFAULT_INDEX_BUDGET: usize = 32 * 1024;

    pub fn new(byte_budget: usize) -> Self {
        Self { byte_budget }
    }

    pub fn default_budget() -> Self {
        Self::new(Self::DEFAULT_INDEX_BUDGET)
    }

    /// Creates a linter configured with the team budget resolved for `repo_root`.
    pub fn for_repo(repo_root: &Path) -> Self {
        let team = hadron_lattice::load_team_for_repo(repo_root);
        Self::new(team.nucleus_index_budget_bytes())
    }

    /// Lints the given nucleus directory containing `index.md` and `notes/`.
    pub fn lint(&self, nucleus_dir: &Path) -> NucleusHealthReport {
        self.lint_with_doc_cap(nucleus_dir, MAX_NUCLEUS_LINT_DOC_BYTES)
    }

    /// Internal lint implementation parameterized by the per-file read ceiling so unit tests
    /// can exercise oversized-file bounds without allocating 8 MiB fixtures.
    fn lint_with_doc_cap(&self, nucleus_dir: &Path, max_doc_bytes: usize) -> NucleusHealthReport {
        let index_path = nucleus_dir.join("index.md");
        let notes_dir = nucleus_dir.join("notes");

        let mut index_bytes = 0;
        let mut index_pointers = 0;
        let mut referenced_notes = HashSet::new();
        let mut broken_links = Vec::new();
        let mut oversized_index_hooks = Vec::new();

        if index_path.exists() {
            if let Ok(metadata) = std::fs::metadata(&index_path) {
                index_bytes = metadata.len() as usize;
            }
            if let Ok(content) =
                hadron_lattice::json_store::read_bounded_utf8(&index_path, max_doc_bytes)
            {
                oversized_index_hooks = find_oversized_index_hooks(&content);
                let re_md = index_md_link_re();
                let re_wiki = index_wiki_link_re();
                for line in content.lines() {
                    let trimmed = line.trim();
                    // Real lesson pointers start with a list item: `- [...]` or `* [...]`
                    if (!trimmed.starts_with("- [") && !trimmed.starts_with("* [") && !trimmed.starts_with("- [[") && !trimmed.starts_with("* [["))
                        || trimmed.starts_with("- [`")
                        || trimmed.contains("<slug>")
                    {
                        continue;
                    }
                    let mut line_has_pointer = false;
                    for cap in re_md.captures_iter(trimmed) {
                        let rel_path = &cap[2];
                        if rel_path.contains('<') || rel_path.contains('>') {
                            continue;
                        }
                        line_has_pointer = true;
                        let target_file = nucleus_dir.join(rel_path);
                        let note_filename = Path::new(rel_path)
                            .file_name()
                            .map(|s| s.to_string_lossy().to_string())
                            .unwrap_or_default();
                        referenced_notes.insert(note_filename);

                        if !target_file.exists() {
                            broken_links.push(rel_path.to_string());
                        }
                    }
                    for cap in re_wiki.captures_iter(trimmed) {
                        let raw_slug = &cap[1];
                        if raw_slug.contains('<') || raw_slug.contains('>') {
                            continue;
                        }
                        line_has_pointer = true;
                        let slug = raw_slug.strip_suffix(".md").unwrap_or(raw_slug).trim();
                        let note_filename = format!("{slug}.md");
                        let rel_path = format!("notes/{note_filename}");
                        referenced_notes.insert(note_filename);

                        let target_file = nucleus_dir.join(&rel_path);
                        if !target_file.exists() {
                            if !broken_links.contains(&rel_path) {
                                broken_links.push(rel_path);
                            }
                        }
                    }
                    if line_has_pointer {
                        index_pointers += 1;
                    }
                }
            }
        }

        // Scan invariants for referenced notes (e.g. `invariants/always.md` or `invariants/*.md`).
        // Lessons promoted to permanent invariants per Rule 9 keep their notes in notes/.
        let inv_re = invariant_note_re();
        let mut invariant_files = Vec::new();
        let invariants_dir = nucleus_dir.join("invariants");
        if invariants_dir.exists() && invariants_dir.is_dir() {
            if let Ok(entries) = std::fs::read_dir(&invariants_dir) {
                for entry in entries.flatten() {
                    let path = entry.path();
                    if path.is_file() && path.extension().and_then(|s| s.to_str()) == Some("md") {
                        invariant_files.push(path);
                    }
                }
            }
        }
        let top_invariants = nucleus_dir.join("invariants.md");
        if top_invariants.is_file() {
            invariant_files.push(top_invariants);
        }

        for inv_file in invariant_files {
            if let Ok(inv_content) =
                hadron_lattice::json_store::read_bounded_utf8(&inv_file, max_doc_bytes)
            {
                for cap in inv_re.captures_iter(&inv_content) {
                    let note_filename = cap[1].to_string();
                    if note_filename.contains('<') || note_filename.contains('>') {
                        continue;
                    }
                    referenced_notes.insert(note_filename.clone());
                    let target_file = notes_dir.join(&note_filename);
                    if !target_file.exists() {
                        let broken = format!("notes/{note_filename}");
                        if !broken_links.contains(&broken) {
                            broken_links.push(broken);
                        }
                    }
                }
                for slug in extract_note_slugs_from_markdown(&inv_content) {
                    let note_filename = format!("{slug}.md");
                    referenced_notes.insert(note_filename.clone());
                    let target_file = notes_dir.join(&note_filename);
                    if !target_file.exists() {
                        let broken = format!("notes/{note_filename}");
                        if !broken_links.contains(&broken) {
                            broken_links.push(broken);
                        }
                    }
                }
            }
        }

        let mut existing_notes = Vec::new();
        if notes_dir.exists() && notes_dir.is_dir() {
            if let Ok(entries) = std::fs::read_dir(&notes_dir) {
                for entry in entries.flatten() {
                    let path = entry.path();
                    if path.is_file() && path.extension().and_then(|s| s.to_str()) == Some("md") {
                        existing_notes.push(path);
                    }
                }
            }
        }

        // Scan existing note bodies for broken wiki-links and markdown links
        for note_path in &existing_notes {
            if let Ok(note_content) =
                hadron_lattice::json_store::read_bounded_utf8(note_path, max_doc_bytes)
            {
                let note_links = extract_note_slugs_from_markdown(&note_content);
                for target_slug in note_links {
                    let target_filename = format!("{target_slug}.md");
                    let target_file = notes_dir.join(&target_filename);
                    if !target_file.exists() {
                        let broken = format!("notes/{target_filename}");
                        if !broken_links.contains(&broken) {
                            broken_links.push(broken);
                        }
                    }
                }
            }
        }

        let mut orphaned_notes = Vec::new();
        for note_path in &existing_notes {
            if let Some(file_name) = note_path.file_name().and_then(|s| s.to_str()) {
                if !referenced_notes.contains(file_name) {
                    orphaned_notes.push(note_path.clone());
                }
            }
        }

        orphaned_notes.sort();
        broken_links.sort();
        broken_links.dedup();

        let oversized_feature_rows = hadron_lattice::json_store::read_bounded_utf8(
            &nucleus_dir.join("features.md"),
            max_doc_bytes,
        )
        .map(|md| find_oversized_feature_rows(&md))
        .unwrap_or_default();

        NucleusHealthReport {
            index_bytes,
            index_budget: self.byte_budget,
            budget_exceeded: index_bytes > self.byte_budget,
            orphaned_notes,
            broken_links,
            oversized_feature_rows,
            oversized_index_hooks,
            total_notes: existing_notes.len(),
            indexed_notes: referenced_notes.len(),
            index_pointers,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn test_nucleus_linter_detects_broken_links_and_orphans() {
        let dir = tempdir().unwrap();
        let nucleus = dir.path();
        let notes = nucleus.join("notes");
        std::fs::create_dir_all(&notes).unwrap();

        // Create existing note1.md and orphan.md
        std::fs::write(notes.join("note1.md"), "Fact 1").unwrap();
        std::fs::write(notes.join("orphan.md"), "Orphaned fact").unwrap();

        // index.md references note1.md and a non-existent broken.md
        let index_content = "- [note1](notes/note1.md) — valid lesson\n- [broken](notes/broken.md) — missing note\n";
        std::fs::write(nucleus.join("index.md"), index_content).unwrap();

        let linter = NucleusIntegrityLinter::new(1024);
        let report = linter.lint(nucleus);

        assert!(!report.is_healthy());
        assert!(!report.budget_exceeded);
        assert_eq!(report.total_notes, 2);
        assert_eq!(report.broken_links, vec!["notes/broken.md".to_string()]);
        assert_eq!(report.orphaned_notes, vec![notes.join("orphan.md")]);
    }

    #[test]
    fn test_nucleus_linter_budget_overrun() {
        let dir = tempdir().unwrap();
        let nucleus = dir.path();
        let notes = nucleus.join("notes");
        std::fs::create_dir_all(&notes).unwrap();

        let index_content = "A".repeat(200);
        std::fs::write(nucleus.join("index.md"), index_content).unwrap();

        let linter = NucleusIntegrityLinter::new(100);
        let report = linter.lint(nucleus);

        assert!(report.budget_exceeded);
        assert_eq!(report.index_bytes, 200);
        assert_eq!(report.index_budget, 100);
        assert!(!report.is_healthy());
    }

    #[test]
    fn test_nucleus_linter_healthy_repo() {
        let dir = tempdir().unwrap();
        let nucleus = dir.path();
        let notes = nucleus.join("notes");
        std::fs::create_dir_all(&notes).unwrap();

        std::fs::write(notes.join("fact.md"), "Fact").unwrap();
        let index_content = "- [fact](notes/fact.md) — short hook\n";
        std::fs::write(nucleus.join("index.md"), index_content).unwrap();

        let linter = NucleusIntegrityLinter::default_budget();
        let report = linter.lint(nucleus);

        assert!(report.is_healthy());
        assert_eq!(report.broken_links.len(), 0);
        assert_eq!(report.orphaned_notes.len(), 0);
        assert!(!report.budget_exceeded);
        assert_eq!(report.total_notes, 1);
        assert_eq!(report.indexed_notes, 1);
        assert_eq!(report.index_pointers, 1);
    }

    #[test]
    fn test_nucleus_linter_ignores_template_placeholder_and_checks_invariants() {
        let dir = tempdir().unwrap();
        let nucleus = dir.path();
        let notes = nucleus.join("notes");
        let invariants = nucleus.join("invariants");
        std::fs::create_dir_all(&notes).unwrap();
        std::fs::create_dir_all(&invariants).unwrap();

        // Note referenced only by invariant
        std::fs::write(notes.join("inv-rule.md"), "Invariant Rule").unwrap();

        // index.md has preamble with template line:
        // Shape: `- [<slug>](notes/<slug>.md) — <hook>`
        // and no broken links
        let index_content = "# Index\n\nShape: `- [<slug>](notes/<slug>.md) — <hook>`\n\n## Section\n";
        std::fs::write(nucleus.join("index.md"), index_content).unwrap();

        // Invariants references inv-rule.md
        let inv_content = "- Rule: enforce lock → notes/inv-rule.md\n";
        std::fs::write(invariants.join("always.md"), inv_content).unwrap();

        let linter = NucleusIntegrityLinter::default_budget();
        let report = linter.lint(nucleus);

        assert!(report.is_healthy());
        assert_eq!(report.broken_links.len(), 0);
        assert_eq!(report.orphaned_notes.len(), 0);
        assert_eq!(report.indexed_notes, 1);
    }

    #[test]
    fn test_nucleus_linter_wiki_links_and_note_body_broken_links() {
        let dir = tempdir().unwrap();
        let nucleus = dir.path();
        let notes = nucleus.join("notes");
        std::fs::create_dir_all(&notes).unwrap();

        // Note indexed via [[wiki-link]] in index.md
        std::fs::write(notes.join("wiki-note.md"), "Referencing [[missing-target]] in body").unwrap();

        let index_content = "- [[wiki-note]] — note pointer via wiki link\n";
        std::fs::write(nucleus.join("index.md"), index_content).unwrap();

        let linter = NucleusIntegrityLinter::default_budget();
        let report = linter.lint(nucleus);

        assert_eq!(report.orphaned_notes.len(), 0);
        assert_eq!(report.broken_links, vec!["notes/missing-target.md".to_string()]);
    }

    #[test]
    fn test_nucleus_linter_detects_oversized_features_md_rows() {
        let dir = tempdir().unwrap();
        let nucleus = dir.path();
        std::fs::create_dir_all(nucleus.join("notes")).unwrap();
        std::fs::write(nucleus.join("index.md"), "# Index\n").unwrap();

        let big_desc = "x".repeat(FEATURE_ROW_MAX_CHARS);
        let features = format!(
            "| Feature | Description | Status | Entrypoints |\n|---|---|---|---|\n\
             | **Compact** | Short row | Live | `a.rs` |\n\
             | **Bloated Rail** | {big_desc} | Live | `b.rs` |\n"
        );
        std::fs::write(nucleus.join("features.md"), features).unwrap();

        let report = NucleusIntegrityLinter::default_budget().lint(nucleus);
        assert!(!report.is_healthy());
        assert_eq!(report.oversized_feature_rows.len(), 1);
        assert!(report.oversized_feature_rows[0].starts_with("Bloated Rail ("));
        let warnings = report.warnings();
        assert!(
            warnings
                .iter()
                .any(|w| w.contains("features.md row exceeds 600-char cap: Bloated Rail (")),
            "warnings must surface oversized features.md rows: {warnings:?}"
        );
    }

    #[test]
    fn test_oversized_feature_rows_boundary_at_600_vs_601_chars_and_status_lines() {
        let exact_prefix = "| **Exact** | ";
        let exact_suffix = " | Live | `a.rs` |";
        let pad_exact = FEATURE_ROW_MAX_CHARS - exact_prefix.chars().count() - exact_suffix.chars().count();
        let exact_row = format!("{exact_prefix}{}{exact_suffix}", "a".repeat(pad_exact));
        assert_eq!(exact_row.chars().count(), FEATURE_ROW_MAX_CHARS);
        assert!(find_oversized_feature_rows(&exact_row).is_empty());

        let over_row = format!("{exact_prefix}x{}{exact_suffix}", "a".repeat(pad_exact));
        assert_eq!(over_row.chars().count(), FEATURE_ROW_MAX_CHARS + 1);
        assert_eq!(
            find_oversized_feature_rows(&over_row),
            vec![format!("Exact ({} chars)", FEATURE_ROW_MAX_CHARS + 1)]
        );

        let over_status = format!("- **Status**: {}", "s".repeat(FEATURE_ROW_MAX_CHARS));
        let status_hits = find_oversized_feature_rows(&over_status);
        assert_eq!(status_hits.len(), 1);
        assert!(status_hits[0].contains("Status:"));
    }

    #[test]
    fn test_find_oversized_index_hooks_boundary_and_formats() {
        let exact = "é".repeat(INDEX_HOOK_MAX_CHARS);
        let over = "é".repeat(INDEX_HOOK_MAX_CHARS + 1);
        let index_md = format!(
            "# Memory index\n\
             Shape: `- [<slug>](notes/<slug>.md) — {over}`\n\
             - [`code`](notes/code.md) — {over}\n\
             - [exact-em](notes/exact-em.md) — {exact}\n\
             - [over-em](notes/over-em.md) — {over}\n\
             - [over-hyphen](notes/over-hyphen.md) - {over}\n\
             * [[over-wiki]] — {over}\n\
             - [short-with-dash](notes/short-with-dash.md) — ok - still short\n"
        );
        let hits = find_oversized_index_hooks(&index_md);
        assert_eq!(
            hits,
            vec![
                format!("line 5: over-em ({} chars)", INDEX_HOOK_MAX_CHARS + 1),
                format!("line 6: over-hyphen ({} chars)", INDEX_HOOK_MAX_CHARS + 1),
                format!("line 7: over-wiki ({} chars)", INDEX_HOOK_MAX_CHARS + 1),
            ]
        );

        let dir = tempdir().unwrap();
        let nucleus = dir.path();
        let notes = nucleus.join("notes");
        std::fs::create_dir_all(&notes).unwrap();
        std::fs::write(notes.join("exact-em.md"), "ok").unwrap();
        std::fs::write(notes.join("over-em.md"), "ok").unwrap();
        std::fs::write(
            nucleus.join("index.md"),
            format!(
                "- [exact-em](notes/exact-em.md) — {exact}\n\
                 - [over-em](notes/over-em.md) — {over}\n"
            ),
        )
        .unwrap();
        let report = NucleusIntegrityLinter::default_budget().lint(nucleus);
        assert!(!report.is_healthy());
        assert_eq!(
            report.oversized_index_hooks,
            vec![format!("line 2: over-em ({} chars)", INDEX_HOOK_MAX_CHARS + 1)]
        );
        assert!(report
            .warnings()
            .iter()
            .any(|w| w.contains("index.md hook exceeds 100-char cap: line 2: over-em (101 chars)")));
    }

    #[test]
    fn test_nucleus_linter_respects_per_file_byte_cap() {
        let dir = tempdir().unwrap();
        let nucleus = dir.path();
        let notes = nucleus.join("notes");
        let invariants = nucleus.join("invariants");
        std::fs::create_dir_all(&notes).unwrap();
        std::fs::create_dir_all(&invariants).unwrap();

        // All four markdown files exceed the 64-byte test cap; metadata still records
        // index.md's real size so budget_exceeded stays true while oversized bodies are
        // skipped cleanly without unbounded reads.
        let huge_index = format!("- [a](notes/a.md) — {}\n", "x".repeat(200));
        std::fs::write(nucleus.join("index.md"), &huge_index).unwrap();
        std::fs::write(
            invariants.join("always.md"),
            format!("notes/missing.md {}\n", "y".repeat(200)),
        )
        .unwrap();
        std::fs::write(
            notes.join("a.md"),
            format!("See [[missing-note]] {}\n", "z".repeat(200)),
        )
        .unwrap();
        std::fs::write(
            nucleus.join("features.md"),
            format!("| **Huge** | {} |\n", "w".repeat(700)),
        )
        .unwrap();

        let linter = NucleusIntegrityLinter::new(64);
        let report = linter.lint_with_doc_cap(nucleus, 64);
        assert_eq!(report.index_bytes, huge_index.len());
        assert!(report.budget_exceeded);
        assert!(report.oversized_index_hooks.is_empty());
        assert!(report.oversized_feature_rows.is_empty());
        assert!(report.broken_links.is_empty());
    }
}

