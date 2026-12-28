//! One-click message and lesson promotion into nucleus memory (Capability #20).
//!
//! Enforces Standard Model Rule 9 invariants:
//! - Strictly pointer lines in `index.md` (`- [<slug>](notes/<slug>.md) — <hook>`)
//! - Strict YAML frontmatter with `name`, `description`, `metadata.type`
//! - Fact body stored in `.hadron/nucleus/notes/<slug>.md`

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

pub(crate) const MAX_NUCLEUS_INDEX_BYTES: usize = 8 * 1024 * 1024;

fn read_existing_index(index_path: &Path) -> io::Result<String> {
    match crate::json_store::read_bounded_utf8(index_path, MAX_NUCLEUS_INDEX_BYTES) {
        Ok(text) => Ok(text),
        Err(e) if e.is_not_found() => Ok(String::new()),
        Err(e) => Err(e.into_io_error()),
    }
}

/// Validates a nucleus note slug so filesystem operations under `.hadron/nucleus/notes/`
/// can never escape via path traversal, empty names, or disallowed separators.
pub fn validate_nucleus_slug(slug: &str) -> io::Result<&str> {
    if slug.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "nucleus note slug must not be empty",
        ));
    }
    if slug == "."
        || slug == ".."
        || slug.starts_with('.')
        || slug.contains("..")
        || slug.contains('/')
        || slug.contains('\\')
        || slug.contains('\0')
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("invalid nucleus note slug '{slug}': path traversal or separator is not allowed"),
        ));
    }
    if !slug
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '@' | '-'))
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("invalid nucleus note slug '{slug}': contains disallowed character"),
        ));
    }
    if !slug.chars().any(|c| c.is_ascii_alphanumeric()) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("invalid nucleus note slug '{slug}': must contain an alphanumeric character"),
        ));
    }
    Ok(slug)
}

/// Truncates a routing-index hook to at most `max_chars` Unicode scalar values,
/// appending `…` when truncated. Never slices on raw UTF-8 byte boundaries.
pub fn truncate_hook(text: &str, max_chars: usize) -> String {
    let trimmed = text.trim();
    if trimmed.chars().count() > max_chars {
        let prefix: String = trimmed.chars().take(max_chars).collect();
        format!("{prefix}…")
    } else {
        trimmed.to_string()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PromotionRequest {
    pub slug: String,
    pub description: String,
    pub fact: String,
    pub note_type: Option<String>,
}

/// Promotes a message, lesson, or gate failure to a new nucleus note in `.hadron/nucleus/notes/<slug>.md`
/// and appends the routing pointer to `.hadron/nucleus/index.md`.
pub fn promote_to_note(
    repo_root: &Path,
    req: &PromotionRequest,
) -> io::Result<PathBuf> {
    let nucleus_dir = repo_root.join(".hadron").join("nucleus");
    let notes_dir = nucleus_dir.join("notes");

    let clean_slug = req
        .slug
        .trim()
        .to_ascii_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '-' })
        .collect::<String>();
    let clean_slug = clean_slug.trim_matches('-').to_string();
    validate_nucleus_slug(&clean_slug)?;

    fs::create_dir_all(&notes_dir)?;
    let note_path = notes_dir.join(format!("{}.md", clean_slug));
    let note_type = req.note_type.as_deref().unwrap_or("project");

    let note_content = format!(
        "---\nname: {}\ndescription: {}\nmetadata:\n  type: {}\n---\n\n{}\n",
        clean_slug,
        req.description.trim(),
        note_type,
        req.fact.trim()
    );

    let index_path = nucleus_dir.join("index.md");
    let existing_index = read_existing_index(&index_path)?;
    let hook = truncate_hook(&req.description, 95);
    let pointer_line = format!("- [{slug}](notes/{slug}.md) — {hook}\n", slug = clean_slug);

    crate::json_store::write_text_atomic(&note_path, &note_content).map_err(io::Error::other)?;

    // Update index.md with pointer line if not already present
    if !existing_index.contains(&format!("[{}]", clean_slug)) {
        let mut new_index = existing_index;
        if !new_index.ends_with('\n') && !new_index.is_empty() {
            new_index.push('\n');
        }
        new_index.push_str(&pointer_line);
        crate::json_store::write_text_atomic(&index_path, &new_index).map_err(io::Error::other)?;
    }

    Ok(note_path)
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct BugPostmortem {
    pub slug: String,
    pub symptom: String,
    pub root_cause: String,
    pub prevention_invariant: String,
    pub how_to_apply: Option<String>,
    pub target_files: Vec<String>,
    pub regression_test: Option<String>,
}

/// Promotes a structured bug postmortem to `.hadron/nucleus/notes/bug-<slug>.md`
/// and appends the standard routing pointer to `.hadron/nucleus/index.md`.
pub fn promote_bug_postmortem(
    repo_root: &Path,
    postmortem: &BugPostmortem,
) -> io::Result<PathBuf> {
    let nucleus_dir = repo_root.join(".hadron").join("nucleus");
    let notes_dir = nucleus_dir.join("notes");

    let raw_slug = postmortem.slug.trim().to_ascii_lowercase();
    let base_slug = if let Some(stripped) = raw_slug.strip_prefix("bug-") {
        stripped
    } else {
        &raw_slug
    };

    let clean_base = base_slug
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '-' })
        .collect::<String>();
    let clean_base = clean_base.trim_matches('-');
    validate_nucleus_slug(clean_base)?;
    let clean_slug = format!("bug-{}", clean_base);

    fs::create_dir_all(&notes_dir)?;
    let note_path = notes_dir.join(format!("{}.md", clean_slug));

    let description = format!(
        "{} -> {}",
        postmortem.symptom.trim(),
        postmortem.prevention_invariant.trim()
    );

    let mut frontmatter = format!(
        "---\nname: {}\ndescription: \"{}\"\nmetadata:\n  type: postmortem\n",
        clean_slug,
        description.replace('"', "\\\"")
    );

    if !postmortem.target_files.is_empty() {
        frontmatter.push_str("  target_files:\n");
        for file in &postmortem.target_files {
            frontmatter.push_str(&format!("    - \"{}\"\n", file.trim().replace('"', "\\\"")));
        }
    }

    if let Some(ref reg_test) = postmortem.regression_test {
        frontmatter.push_str(&format!(
            "  regression_test: \"{}\"\n",
            reg_test.trim().replace('"', "\\\"")
        ));
    }

    frontmatter.push_str("---\n\n");

    let mut body = format!(
        "### Symptom\n{}\n\n### Root Cause\n{}\n\n### Prevention Invariant\n{}\n",
        postmortem.symptom.trim(),
        postmortem.root_cause.trim(),
        postmortem.prevention_invariant.trim()
    );

    if let Some(ref how_to) = postmortem.how_to_apply {
        body.push_str(&format!("\n### How to apply:\n{}\n", how_to.trim()));
    }

    let note_content = format!("{}{}", frontmatter, body);
    let index_path = nucleus_dir.join("index.md");
    let existing_index = read_existing_index(&index_path)?;
    let hook_raw = format!(
        "{} -> {}",
        postmortem.symptom.trim(),
        postmortem.prevention_invariant.trim()
    );
    let hook = truncate_hook(&hook_raw, 95);
    let pointer_line = format!("- [{slug}](notes/{slug}.md) — {hook}\n", slug = clean_slug);

    crate::json_store::write_text_atomic(&note_path, &note_content).map_err(io::Error::other)?;

    // Update index.md with pointer line if not already present
    if !existing_index.contains(&format!("[{}]", clean_slug)) {
        let mut new_index = existing_index;
        if !new_index.ends_with('\n') && !new_index.is_empty() {
            new_index.push('\n');
        }
        new_index.push_str(&pointer_line);
        crate::json_store::write_text_atomic(&index_path, &new_index).map_err(io::Error::other)?;
    }

    Ok(note_path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn test_promote_to_note() {
        let temp = tempdir().unwrap();
        let req = PromotionRequest {
            slug: "test-cache-rule".to_string(),
            description: "A rule about caching compiled rlibs".to_string(),
            fact: "Always touch lib.rs when compiling across worktrees.\n\n**Why:** Target dirs share rlibs.".to_string(),
            note_type: Some("project".to_string()),
        };

        let note_path = promote_to_note(temp.path(), &req).unwrap();
        assert!(note_path.exists());

        let note_content = fs::read_to_string(&note_path).unwrap();
        assert!(note_content.contains("name: test-cache-rule"));
        assert!(note_content.contains("description: A rule about caching compiled rlibs"));
        assert!(note_content.contains("type: project"));
        assert!(note_content.contains("**Why:** Target dirs share rlibs."));

        let index_path = temp.path().join(".hadron").join("nucleus").join("index.md");
        assert!(index_path.exists());
        let index_content = fs::read_to_string(&index_path).unwrap();
        assert!(index_content.contains("- [test-cache-rule](notes/test-cache-rule.md) — A rule about caching compiled rlibs"));
    }

    #[test]
    fn test_promote_bug_postmortem() {
        let temp = tempdir().unwrap();
        let postmortem = BugPostmortem {
            slug: "chat-copy-action".to_string(),
            symptom: "Chat text copy failed in context menu".to_string(),
            root_cause: "Context menu was missing Copy action handler".to_string(),
            prevention_invariant: "Always register Copy at window root".to_string(),
            how_to_apply: Some("Verify default_key_bindings includes Copy.".to_string()),
            target_files: vec!["crates/hadron-chamber/src/app/render/chat.rs".to_string()],
            regression_test: Some("crates/hadron-chamber/src/app/mod.rs::tests::test_copy".to_string()),
        };

        let note_path = promote_bug_postmortem(temp.path(), &postmortem).unwrap();
        assert!(note_path.exists());

        let note_content = fs::read_to_string(&note_path).unwrap();
        assert!(note_content.contains("name: bug-chat-copy-action"));
        assert!(note_content.contains("type: postmortem"));
        assert!(note_content.contains("### Symptom\nChat text copy failed in context menu"));
        assert!(note_content.contains("### Root Cause\nContext menu was missing Copy action handler"));
        assert!(note_content.contains("### Prevention Invariant\nAlways register Copy at window root"));
        assert!(note_content.contains("### How to apply:\nVerify default_key_bindings includes Copy."));
        assert!(note_content.contains("crates/hadron-chamber/src/app/render/chat.rs"));

        let index_path = temp.path().join(".hadron").join("nucleus").join("index.md");
        assert!(index_path.exists());
        let index_content = fs::read_to_string(&index_path).unwrap();
        assert!(index_content.contains("- [bug-chat-copy-action](notes/bug-chat-copy-action.md) — Chat text copy failed in context menu -> Always register Copy at window root"));
    }

    #[test]
    fn test_promote_handles_multibyte_utf8_hooks_without_panicking() {
        let temp = tempdir().unwrap();
        // Put multi-byte UTF-8 em-dashes and arrows right across byte index 95.
        let description = format!("{}—→🚀 overflow suffix beyond ninety-five characters", "a".repeat(94));
        let req = PromotionRequest {
            slug: "utf8-hook-safety".to_string(),
            description,
            fact: "Multi-byte UTF-8 hooks must truncate on char boundaries.".to_string(),
            note_type: Some("project".to_string()),
        };
        let note_path = promote_to_note(temp.path(), &req).unwrap();
        assert!(note_path.exists());
        let index_content =
            fs::read_to_string(temp.path().join(".hadron").join("nucleus").join("index.md")).unwrap();
        assert!(index_content.contains("- [utf8-hook-safety](notes/utf8-hook-safety.md) — "));
        assert!(index_content.contains("…"));

        let postmortem = BugPostmortem {
            slug: "utf8-postmortem".to_string(),
            symptom: format!("{}—panic", "b".repeat(92)),
            root_cause: "Raw byte slicing".to_string(),
            prevention_invariant: "Always slice by char boundary → never byte index".to_string(),
            how_to_apply: None,
            target_files: vec![],
            regression_test: None,
        };
        let pm_path = promote_bug_postmortem(temp.path(), &postmortem).unwrap();
        assert!(pm_path.exists());
    }

    #[test]
    fn test_validate_nucleus_slug_rejects_empty_and_traversal() {
        assert!(validate_nucleus_slug("valid-slug_1@v0.33").is_ok());
        for bad in ["", ".", "..", ".hidden", "../escape", "a/b", "a\\b", "foo..bar", "a\0b", "---", "bad slug"] {
            let err = validate_nucleus_slug(bad).unwrap_err();
            assert_eq!(err.kind(), io::ErrorKind::InvalidInput, "expected InvalidInput for {bad:?}");
        }

        let temp = tempdir().unwrap();
        let bad_req = PromotionRequest {
            slug: "!!!   ".to_string(),
            description: "empty sanitized slug".to_string(),
            fact: "must fail".to_string(),
            note_type: None,
        };
        assert_eq!(
            promote_to_note(temp.path(), &bad_req).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
        let bad_pm = BugPostmortem {
            slug: "bug----".to_string(),
            symptom: "s".to_string(),
            root_cause: "r".to_string(),
            prevention_invariant: "p".to_string(),
            how_to_apply: None,
            target_files: vec![],
            regression_test: None,
        };
        assert_eq!(
            promote_bug_postmortem(temp.path(), &bad_pm).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
    }

    #[test]
    fn test_promote_preserves_oversized_and_invalid_utf8_index_md() {
        let temp = tempdir().unwrap();
        let nucleus_dir = temp.path().join(".hadron").join("nucleus");
        fs::create_dir_all(&nucleus_dir).unwrap();
        let index_path = nucleus_dir.join("index.md");

        let oversized = vec![b'x'; MAX_NUCLEUS_INDEX_BYTES + 1];
        fs::write(&index_path, &oversized).unwrap();

        let req = PromotionRequest {
            slug: "must-not-wipe".to_string(),
            description: "Should fail without overwriting index.md".to_string(),
            fact: "Fact body.".to_string(),
            note_type: Some("project".to_string()),
        };
        let err = promote_to_note(temp.path(), &req).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
        assert_eq!(fs::metadata(&index_path).unwrap().len() as usize, oversized.len());
        assert!(!nucleus_dir.join("notes").join("must-not-wipe.md").exists());

        let pm = BugPostmortem {
            slug: "must-not-wipe-pm".to_string(),
            symptom: "s".to_string(),
            root_cause: "r".to_string(),
            prevention_invariant: "p".to_string(),
            how_to_apply: None,
            target_files: vec![],
            regression_test: None,
        };
        let pm_err = promote_bug_postmortem(temp.path(), &pm).unwrap_err();
        assert_eq!(pm_err.kind(), io::ErrorKind::InvalidData);
        assert_eq!(fs::metadata(&index_path).unwrap().len() as usize, oversized.len());
        assert!(!nucleus_dir.join("notes").join("bug-must-not-wipe-pm.md").exists());

        let invalid_utf8 = vec![0xff, 0xfe, 0x00, 0x80];
        fs::write(&index_path, &invalid_utf8).unwrap();
        let utf8_err = promote_to_note(temp.path(), &req).unwrap_err();
        assert_eq!(utf8_err.kind(), io::ErrorKind::InvalidData);
        assert_eq!(fs::read(&index_path).unwrap(), invalid_utf8);
    }
}
