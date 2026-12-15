//! Nucleus memory ecosystem and budget linter.
//!
//! Enforces Standard Model Rule 9:
//! 1. Byte-budget guard for `index.md` (default 32 KB threshold).
//! 2. Pointer routing integrity: `- [slug](notes/slug.md)` targets must exist.
//! 3. Note frontmatter validation: `name`, `description`, `metadata.type`.
//! 4. Orphan note detection: flags `.md` files in `notes/` missing from `index.md`.

use serde::{Deserialize, Serialize};

use crate::file::{ForgeError, Root};

const DEFAULT_INDEX_BUDGET_BYTES: usize = hadron_lattice::DEFAULT_NUCLEUS_INDEX_BUDGET_BYTES;

/// Resolve the active `index.md` byte budget from an explicit `budget_kb` override or
/// the workspace's `.hadron/team.json` (`nucleus_index_budget_kb`), falling back to
/// [`DEFAULT_INDEX_BUDGET_BYTES`] (32 KB).
pub fn resolve_nucleus_budget_bytes(
    nucleus_dir: &std::path::Path,
    budget_kb: Option<usize>,
) -> usize {
    if let Some(kb) = budget_kb.filter(|&k| k > 0) {
        return kb * 1024;
    }
    if let Some(hadron_dir) = nucleus_dir.parent() {
        let team_path = hadron_dir.join("team.json");
        if team_path.is_file() {
            return hadron_lattice::load_team(&team_path).nucleus_index_budget_bytes();
        }
        if let Some(repo_root) = hadron_dir.parent() {
            let repo_team = repo_root.join(".hadron").join("team.json");
            if repo_team.is_file() {
                return hadron_lattice::load_team_for_repo(repo_root).nucleus_index_budget_bytes();
            }
        }
    }
    let direct_team = nucleus_dir.join("team.json");
    if direct_team.is_file() {
        return hadron_lattice::load_team(&direct_team).nucleus_index_budget_bytes();
    }
    DEFAULT_INDEX_BUDGET_BYTES
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NoteLintError {
    pub note_file: String,
    pub error: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NucleusLintReport {
    pub ok: bool,
    pub index_bytes: usize,
    pub index_budget_bytes: usize,
    pub budget_percent: f64,
    pub pointer_count: usize,
    pub note_count: usize,
    pub broken_pointers: Vec<String>,
    pub orphan_notes: Vec<String>,
    #[serde(default)]
    pub oversized_feature_rows: Vec<String>,
    pub frontmatter_errors: Vec<NoteLintError>,
    pub warnings: Vec<String>,
    pub summary: String,
}

/// Validate frontmatter format for a single note content string.
pub fn validate_note_frontmatter(slug: &str, content: &str) -> Vec<String> {
    let mut errors = Vec::new();
    let trimmed = content.trim_start();
    if !trimmed.starts_with("---") {
        errors.push("Missing leading '---' frontmatter delimiter".to_string());
        return errors;
    }

    let rest = &trimmed[3..];
    let Some(end_idx) = rest.find("---") else {
        errors.push("Missing closing '---' frontmatter delimiter".to_string());
        return errors;
    };

    let yaml_block = &rest[..end_idx];
    let mut has_name = false;
    let mut has_description = false;
    let mut has_metadata_type = false;

    for line in yaml_block.lines() {
        let l = line.trim();
        if l.starts_with("name:") {
            let val = l["name:".len()..].trim();
            if val.is_empty() {
                errors.push("Empty 'name' in frontmatter".to_string());
            } else {
                has_name = true;
                if val != slug {
                    errors.push(format!("'name: {val}' does not match note slug '{slug}'"));
                }
            }
        } else if l.starts_with("description:") {
            let val = l["description:".len()..].trim();
            if val.is_empty() {
                errors.push("Empty 'description' in frontmatter".to_string());
            } else {
                has_description = true;
            }
        } else if l.starts_with("type:") {
            let val = l["type:".len()..].trim();
            let valid_types = ["user", "feedback", "project", "reference", "postmortem"];
            if valid_types.contains(&val) {
                has_metadata_type = true;
            } else {
                errors.push(format!("Invalid metadata type '{val}', expected one of: {:?}", valid_types));
            }
        }
    }

    if !has_name {
        errors.push("Missing 'name:' field in frontmatter".to_string());
    }
    if !has_description {
        errors.push("Missing 'description:' field in frontmatter".to_string());
    }
    if !has_metadata_type {
        errors.push("Missing or invalid 'metadata.type' in frontmatter".to_string());
    }

    errors
}

fn collect_hook_length_warnings(index_content: &str, warnings: &mut Vec<String>) {
    for (line_no, line) in index_content.lines().enumerate() {
        let l = line.trim();
        if (!l.starts_with("- [") && !l.starts_with("* ["))
            || l.starts_with("- [`")
            || l.contains("<slug>")
        {
            continue;
        }
        if let (Some(start_brack), Some(end_brack)) = (l.find('['), l.find(']')) {
            if start_brack < end_brack {
                let slug = l[start_brack + 1..end_brack]
                    .trim_matches(|c| c == '[' || c == ']');
                if let Some(hook_pos) = l.find('—') {
                    let hook = l[hook_pos + '—'.len_utf8()..].trim();
                    if hook.len() > 140 {
                        warnings.push(format!(
                            "Line {}: hook for [{}] is long ({} chars, recommended ~100)",
                            line_no + 1,
                            slug,
                            hook.len()
                        ));
                    }
                }
            }
        }
    }
}

/// Lint the nucleus index and notes against budget and Standard Model invariants.
///
/// Core index budget, pointer/link integrity, orphan detection, and oversized `features.md`
/// row scanning are delegated to SSOT [`hadron_gatekeeper::nucleus_linter::NucleusIntegrityLinter`].
pub fn lint_nucleus(
    nucleus_root: &Root,
    budget_kb: Option<usize>,
) -> Result<NucleusLintReport, ForgeError> {
    let root_path = nucleus_root.path();
    let index_path = root_path.join("index.md");
    let notes_dir = root_path.join("notes");

    let index_budget_bytes = resolve_nucleus_budget_bytes(root_path, budget_kb);

    let index_content = if index_path.exists() {
        let bytes = std::fs::read(&index_path).map_err(|e| ForgeError::Io(e.to_string()))?;
        Some(String::from_utf8_lossy(&bytes).into_owned())
    } else {
        None
    };

    let health =
        hadron_gatekeeper::nucleus_linter::NucleusIntegrityLinter::new(index_budget_bytes)
            .lint(root_path);

    let index_bytes = health.index_bytes;
    let budget_percent = if index_budget_bytes > 0 {
        ((index_bytes as f64) / (index_budget_bytes as f64)) * 100.0
    } else {
        0.0
    };

    let mut warnings = Vec::new();
    if health.budget_exceeded {
        warnings.push(format!(
            "index.md is {} bytes (budget is {} bytes, {:.1}% of budget)",
            index_bytes, index_budget_bytes, budget_percent
        ));
    }
    if let Some(content) = index_content.as_deref() {
        collect_hook_length_warnings(content, &mut warnings);
    }

    // Validate note frontmatter for notes on disk (extra check beyond gatekeeper linter).
    let mut frontmatter_errors = Vec::new();
    if notes_dir.is_dir() {
        if let Ok(entries) = std::fs::read_dir(&notes_dir) {
            let mut note_paths: Vec<_> = entries
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.is_file() && p.extension().is_some_and(|ext| ext == "md"))
                .collect();
            note_paths.sort();
            for path in note_paths {
                let file_stem = path
                    .file_stem()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .to_string();
                if let Ok(content) = std::fs::read_to_string(&path) {
                    for err in validate_note_frontmatter(&file_stem, &content) {
                        frontmatter_errors.push(NoteLintError {
                            note_file: format!("notes/{file_stem}.md"),
                            error: err,
                        });
                    }
                }
            }
        }
    }

    let pointer_count = health.index_pointers;
    let note_count = health.total_notes;
    let broken_pointers = health.broken_links;
    let orphan_notes: Vec<String> = health
        .orphaned_notes
        .iter()
        .filter_map(|p| {
            p.file_name()
                .and_then(|s| s.to_str())
                .map(|f| format!("notes/{f}"))
        })
        .collect();
    let oversized_feature_rows = health.oversized_feature_rows;

    for row in &oversized_feature_rows {
        warnings.push(format!(
            "features.md row exceeds {} chars: {row}",
            hadron_gatekeeper::nucleus_linter::FEATURE_ROW_MAX_CHARS
        ));
    }

    let ok = !health.budget_exceeded
        && broken_pointers.is_empty()
        && frontmatter_errors.is_empty();

    let summary = if ok {
        let mut s = format!(
            "Nucleus lint PASSED: index.md {}/{} bytes ({:.1}%), {} pointers, {} notes",
            index_bytes, index_budget_bytes, budget_percent, pointer_count, note_count
        );
        if !oversized_feature_rows.is_empty() {
            s.push_str(&format!(
                " ({} oversized features.md row(s))",
                oversized_feature_rows.len()
            ));
        }
        s
    } else {
        format!(
            "Nucleus lint FAILED: {} broken pointer(s), {} frontmatter error(s), budget usage {:.1}%",
            broken_pointers.len(), frontmatter_errors.len(), budget_percent
        )
    };

    Ok(NucleusLintReport {
        ok,
        index_bytes,
        index_budget_bytes,
        budget_percent,
        pointer_count,
        note_count,
        broken_pointers,
        orphan_notes,
        oversized_feature_rows,
        frontmatter_errors,
        warnings,
        summary,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture_nucleus() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let index = dir.path().join("index.md");
        let notes = dir.path().join("notes");
        std::fs::create_dir_all(&notes).unwrap();

        std::fs::write(
            &index,
            "- [sample-lesson](notes/sample-lesson.md) — A sample hook\n",
        )
        .unwrap();

        std::fs::write(
            notes.join("sample-lesson.md"),
            "---\nname: sample-lesson\ndescription: Retrieval key\nmetadata:\n  type: project\n---\nLesson content.\n",
        )
        .unwrap();

        dir
    }

    #[test]
    fn lint_nucleus_passes_on_valid_structure() {
        let dir = fixture_nucleus();
        let root = Root::new(dir.path());
        let report = lint_nucleus(&root, None).unwrap();
        assert!(report.ok);
        assert_eq!(report.pointer_count, 1);
        assert_eq!(report.note_count, 1);
        assert!(report.broken_pointers.is_empty());
        assert!(report.frontmatter_errors.is_empty());
    }

    #[test]
    fn lint_nucleus_flags_broken_pointer() {
        let dir = fixture_nucleus();
        let root = Root::new(dir.path());
        std::fs::write(
            dir.path().join("index.md"),
            "- [missing-note](notes/missing-note.md) — Hook for missing\n",
        )
        .unwrap();

        let report = lint_nucleus(&root, None).unwrap();
        assert!(!report.ok);
        assert_eq!(report.broken_pointers.len(), 1);
    }

    #[test]
    fn lint_nucleus_flags_frontmatter_errors() {
        let dir = fixture_nucleus();
        let root = Root::new(dir.path());
        std::fs::write(
            dir.path().join("notes").join("sample-lesson.md"),
            "Invalid non-yaml note\n",
        )
        .unwrap();

        let report = lint_nucleus(&root, None).unwrap();
        assert!(!report.ok);
        assert!(!report.frontmatter_errors.is_empty());
    }

    #[test]
    fn lint_nucleus_respects_team_json_configured_budget() {
        let dir = tempfile::tempdir().unwrap();
        let hadron_dir = dir.path().join(".hadron");
        let nucleus_dir = hadron_dir.join("nucleus");
        let notes_dir = nucleus_dir.join("notes");
        std::fs::create_dir_all(&notes_dir).unwrap();
        std::fs::write(
            hadron_dir.join("team.json"),
            r#"{"schema_version":2,"nucleus_index_budget_kb":64}"#,
        )
        .unwrap();
        // Write a 40 KB index (exceeds default 32 KB, within configured 64 KB)
        let mut idx = String::new();
        for i in 0..550 {
            idx.push_str(&format!(
                "- [sample-lesson](notes/sample-lesson.md) — Hook line number {i:04} padded to seventy chars\n"
            ));
        }
        assert!(idx.len() > 32 * 1024 && idx.len() < 64 * 1024);
        std::fs::write(nucleus_dir.join("index.md"), &idx).unwrap();
        std::fs::write(
            notes_dir.join("sample-lesson.md"),
            "---\nname: sample-lesson\ndescription: Retrieval key\nmetadata:\n  type: project\n---\nLesson content.\n",
        )
        .unwrap();

        let root = Root::new(&nucleus_dir);
        let report = lint_nucleus(&root, None).unwrap();
        assert_eq!(report.index_budget_bytes, 64 * 1024);
        assert!(report.ok, "40 KB index must pass under configured 64 KB budget: {}", report.summary);
    }

    #[test]
    fn lint_nucleus_surfaces_oversized_features_md_rows() {
        let dir = fixture_nucleus();
        let big = "a".repeat(hadron_gatekeeper::nucleus_linter::FEATURE_ROW_MAX_CHARS);
        std::fs::write(
            dir.path().join("features.md"),
            format!("| Feature | Description | Status | Entrypoints |\n|---|---|---|---|\n| **Bloated** | {big} | Live | `x.rs` |\n"),
        )
        .unwrap();

        let root = Root::new(dir.path());
        let report = lint_nucleus(&root, None).unwrap();
        assert!(report.ok, "oversized features.md row is a warning, not a hard failure");
        assert_eq!(report.oversized_feature_rows.len(), 1);
        assert!(report.oversized_feature_rows[0].starts_with("Bloated ("));
        assert!(report.warnings.iter().any(|w| w.contains("features.md row exceeds")));
        assert!(report.summary.contains("1 oversized features.md row(s)"));
    }

    #[test]
    fn lint_nucleus_matches_gatekeeper_linter_verdicts() {
        let dir = tempfile::tempdir().unwrap();
        let nucleus = dir.path();
        let notes = nucleus.join("notes");
        let invariants = nucleus.join("invariants");
        std::fs::create_dir_all(&notes).unwrap();
        std::fs::create_dir_all(&invariants).unwrap();

        let valid_note = |slug: &str| {
            format!(
                "---\nname: {slug}\ndescription: Key for {slug}\nmetadata:\n  type: project\n---\nFact.\n"
            )
        };
        std::fs::write(notes.join("indexed.md"), valid_note("indexed")).unwrap();
        std::fs::write(notes.join("inv-only.md"), valid_note("inv-only")).unwrap();
        std::fs::write(notes.join("orphan.md"), valid_note("orphan")).unwrap();

        let index_content = "- [indexed](notes/indexed.md) — valid hook\n\
             - [missing](notes/missing.md) — broken target\n";
        std::fs::write(nucleus.join("index.md"), index_content).unwrap();
        std::fs::write(
            invariants.join("always.md"),
            "- Enforce invariant -> notes/inv-only.md\n",
        )
        .unwrap();

        let big = "z".repeat(hadron_gatekeeper::nucleus_linter::FEATURE_ROW_MAX_CHARS);
        std::fs::write(
            nucleus.join("features.md"),
            format!(
                "| Feature | Description | Status | Entrypoints |\n|---|---|---|---|\n\
                 | **Bloated** | {big} | Live | `a.rs` |\n"
            ),
        )
        .unwrap();

        // Check both under an over-budget cap (1 KB = 1024 bytes; force overrun via 100 bytes on gatekeeper vs 1 KB)
        // Use 1 KB explicit budget on both, and pad index past 1 KB.
        let mut padded_index = index_content.to_string();
        for i in 0..20 {
            padded_index.push_str(&format!(
                "- [indexed](notes/indexed.md) — padding line {i:02} with extra description chars\n"
            ));
        }
        std::fs::write(nucleus.join("index.md"), &padded_index).unwrap();

        let budget_kb = 1usize;
        let gk_report = hadron_gatekeeper::nucleus_linter::NucleusIntegrityLinter::new(
            budget_kb * 1024,
        )
        .lint(nucleus);
        let forge_report = lint_nucleus(&Root::new(nucleus), Some(budget_kb)).unwrap();

        let gk_orphans: Vec<String> = gk_report
            .orphaned_notes
            .iter()
            .filter_map(|p| {
                p.file_name()
                    .and_then(|s| s.to_str())
                    .map(|f| format!("notes/{f}"))
            })
            .collect();

        assert_eq!(forge_report.index_bytes, gk_report.index_bytes);
        assert_eq!(forge_report.index_budget_bytes, gk_report.index_budget);
        assert_eq!(
            forge_report.index_bytes > forge_report.index_budget_bytes,
            gk_report.budget_exceeded
        );
        assert_eq!(forge_report.note_count, gk_report.total_notes);
        assert_eq!(forge_report.pointer_count, gk_report.index_pointers);
        assert_eq!(forge_report.broken_pointers, gk_report.broken_links);
        assert_eq!(forge_report.orphan_notes, gk_orphans);
        assert_eq!(
            forge_report.oversized_feature_rows,
            gk_report.oversized_feature_rows
        );
        assert_eq!(forge_report.orphan_notes, vec!["notes/orphan.md".to_string()]);
        assert_eq!(
            forge_report.broken_pointers,
            vec!["notes/missing.md".to_string()]
        );
        assert!(!forge_report.ok);
    }
}
