use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CandidateLesson {
    pub slug: String,
    pub description: String,
    pub fact_markdown: String,
}

pub fn distill_failure_recovery(error_tail: &str, fix_diff: &str) -> Option<CandidateLesson> {
    if error_tail.trim().is_empty() || fix_diff.trim().is_empty() {
        return None;
    }

    let mut slug = "failure-recovery".to_string();
    let mut desc = "Post-mortem distillation of build or test failure recovery".to_string();

    if error_tail.contains("unresolved import") || error_tail.contains("cannot find") {
        slug = "missing-export-or-module-seam".to_string();
        desc = "Verify crate module exports and public visibility before test gate dispatch".to_string();
    } else if error_tail.contains("panicked at") || error_tail.contains("assertion failed") {
        slug = "runtime-assertion-guard".to_string();
        desc = "Runtime assertion triggered due to unhandled invariant edge case".to_string();
    } else if error_tail.contains("E0308") || error_tail.contains("mismatched types") {
        slug = "type-contract-agreement".to_string();
        desc = "Type system contract divergence resolved during merge gate cycle".to_string();
    }

    let fact_markdown = format!(
        "---\nname: {slug}\ndescription: {desc}\nmetadata:\n  type: project\n---\n\
        ### Failure Signal\n```\n{}\n```\n\n\
        ### Remediation Pattern\n```diff\n{}\n```\n\n\
        **Why:** Automated distillation captures compiler/test fixes preventing duplicate swarm turns.\n\
        **How to apply:** Check module tree, trait bounds, and type invariants before submitting to merge gate.\n",
        error_tail.lines().take(5).collect::<Vec<_>>().join("\n"),
        fix_diff.lines().take(10).collect::<Vec<_>>().join("\n")
    );

    Some(CandidateLesson {
        slug,
        description: desc,
        fact_markdown,
    })
}

pub fn write_distilled_lesson(repo_root: &Path, lesson: &CandidateLesson) -> Result<PathBuf> {
    crate::promoter::validate_nucleus_slug(&lesson.slug)
        .with_context(|| format!("Invalid distilled lesson slug '{}'", lesson.slug))?;

    let nucleus_dir = repo_root.join(".hadron").join("nucleus");
    let notes_dir = nucleus_dir.join("notes");
    fs::create_dir_all(&notes_dir)
        .with_context(|| format!("Failed to create notes directory at {:?}", notes_dir))?;

    let note_path = notes_dir.join(format!("{}.md", lesson.slug));
    crate::json_store::write_text_atomic(&note_path, &lesson.fact_markdown)
        .map_err(|e| anyhow::anyhow!("{e}"))?;

    let index_path = nucleus_dir.join("index.md");
    let hook = crate::promoter::truncate_hook(&lesson.description, 94);

    let pointer_line = format!("- [{slug}](notes/{slug}.md) — {hook}\n", slug = lesson.slug);

    match crate::json_store::read_bounded_utf8(&index_path, crate::promoter::MAX_NUCLEUS_INDEX_BYTES)
    {
        Ok(existing) => {
            if !existing.contains(&lesson.slug) {
                let mut updated = existing;
                if !updated.ends_with('\n') {
                    updated.push('\n');
                }
                updated.push_str(&pointer_line);
                crate::json_store::write_text_atomic(&index_path, &updated)
                    .map_err(|e| anyhow::anyhow!("{e}"))?;
            }
        }
        Err(e) if e.is_not_found() => {
            crate::json_store::write_text_atomic(
                &index_path,
                &format!("# Memory Index\n\n{pointer_line}"),
            )
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        }
        Err(e) => return Err(anyhow::Error::new(e)),
    }

    Ok(note_path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn test_distill_failure_and_write_note() {
        let dir = tempdir().unwrap();
        let root = dir.path();

        let error = "error[E0432]: unresolved import `hadron_forge::visual_smoke`\n --> crates/hadron-forge/tests/visual_smoke_tests.rs:1:19";
        let diff = "+pub mod visual_smoke;\n+pub use visual_smoke::*;";

        let lesson = distill_failure_recovery(error, diff).expect("distilled lesson");
        assert_eq!(lesson.slug, "missing-export-or-module-seam");

        let path = write_distilled_lesson(root, &lesson).expect("write lesson");
        assert!(path.exists());

        let index_content = fs::read_to_string(root.join(".hadron/nucleus/index.md")).unwrap();
        assert!(index_content.contains("- [missing-export-or-module-seam](notes/missing-export-or-module-seam.md)"));
    }

    #[test]
    fn test_write_distilled_lesson_utf8_and_slug_validation() {
        let dir = tempdir().unwrap();
        let utf8_lesson = CandidateLesson {
            slug: "utf8-distill".to_string(),
            description: format!("{}—→ trailing UTF-8 text beyond ninety-four chars", "x".repeat(93)),
            fact_markdown: "---\nname: utf8-distill\n---\nbody\n".to_string(),
        };
        let path = write_distilled_lesson(dir.path(), &utf8_lesson).expect("utf8 hook should not panic");
        assert!(path.exists());

        let traversal = CandidateLesson {
            slug: "../escape".to_string(),
            description: "bad".to_string(),
            fact_markdown: "bad".to_string(),
        };
        assert!(write_distilled_lesson(dir.path(), &traversal).is_err());
    }
}
