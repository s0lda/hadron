use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::sync::RwLock;

const MAX_INDEX_HOOK_CHARS: usize = 95;

#[derive(Clone)]
pub struct NucleusStore {
    root_dir: PathBuf,
    lock: Arc<RwLock<()>>,
}

impl NucleusStore {
    pub fn new(root_dir: &Path) -> Self {
        Self {
            root_dir: root_dir.to_path_buf(),
            lock: Arc::new(RwLock::new(())),
        }
    }

    pub async fn write_note(
        &self,
        slug: &str,
        fact: &str,
        why: &str,
        how_to_apply: &str,
    ) -> anyhow::Result<()> {
        let slug = hadron_lattice::promoter::validate_nucleus_slug(slug)
            .map_err(|e| anyhow::anyhow!("{e}"))?
            .to_string();
        let single_line_why = why.split_whitespace().collect::<Vec<_>>().join(" ");
        let hook = hadron_lattice::promoter::truncate_hook(&single_line_why, MAX_INDEX_HOOK_CHARS);

        let _guard = self.lock.write().await;
        let root_dir = self.root_dir.clone();
        let note_body = format!(
            "---\nname: {slug}\ndescription: {single_line_why}\nmetadata:\n  type: project\n---\n\n{fact}\n\n**Why:** {why}\n\n**How to apply:** {how_to_apply}\n"
        );

        tokio::task::spawn_blocking(move || -> anyhow::Result<()> {
            let note_path = root_dir.join("notes").join(format!("{slug}.md"));
            hadron_lattice::json_store::write_text_atomic(&note_path, &note_body)
                .map_err(|e| anyhow::anyhow!("{e}"))?;

            // Update index.md atomically with pointer-only routing line (Rule 9).
            let index_path = root_dir.join("index.md");
            let mut index = match hadron_lattice::json_store::read_bounded_utf8(
                &index_path,
                hadron_gatekeeper::nucleus_linter::MAX_NUCLEUS_LINT_DOC_BYTES,
            ) {
                Ok(existing) => existing,
                Err(e) if e.is_not_found() => {
                    "# Memory index\n\n## Project Lessons\n\n".to_string()
                }
                Err(e) => return Err(anyhow::anyhow!("failed reading nucleus index.md: {e}")),
            };

            let marker = format!("[{slug}]");
            if !index.contains(&marker) {
                if !index.is_empty() && !index.ends_with('\n') {
                    index.push('\n');
                }
                index.push_str(&format!("- [{slug}](notes/{slug}.md) — {hook}\n"));
                hadron_lattice::json_store::write_text_atomic(&index_path, &index)
                    .map_err(|e| anyhow::anyhow!("{e}"))?;
            }
            Ok(())
        })
        .await
        .map_err(|e| anyhow::anyhow!("nucleus_store write task failed: {e}"))??;

        Ok(())
    }

    pub async fn read_note(&self, slug: &str) -> anyhow::Result<String> {
        let slug = hadron_lattice::promoter::validate_nucleus_slug(slug)
            .map_err(|e| anyhow::anyhow!("{e}"))?
            .to_string();
        let note_path = self.root_dir.join("notes").join(format!("{slug}.md"));
        let content = tokio::task::spawn_blocking(move || {
            hadron_lattice::json_store::read_bounded_utf8(
                &note_path,
                hadron_gatekeeper::nucleus_linter::MAX_NUCLEUS_LINT_DOC_BYTES,
            )
            .map_err(|e| anyhow::anyhow!("failed reading nucleus note `{slug}`: {e}"))
        })
        .await
        .map_err(|e| anyhow::anyhow!("nucleus_store read task failed: {e}"))??;
        Ok(content)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn write_and_read_note_reject_traversal_slugs() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().join(".hadron/nucleus");
        std::fs::create_dir_all(root.join("notes")).expect("create notes dir");
        std::fs::write(root.join("secret.md"), "outside notes dir").expect("write secret");

        let store = NucleusStore::new(&root);
        for bad in ["", "../secret", "a/b", "a\\b", ".hidden", "foo..bar", "bad slug"] {
            assert!(
                store.write_note(bad, "fact", "why", "apply").await.is_err(),
                "write_note must reject invalid slug {bad:?}"
            );
            assert!(
                store.read_note(bad).await.is_err(),
                "read_note must reject invalid slug {bad:?}"
            );
        }
        assert_eq!(
            std::fs::read_to_string(root.join("secret.md")).unwrap(),
            "outside notes dir"
        );
    }

    #[tokio::test]
    async fn write_note_truncates_utf8_hook_atomically_and_deduplicates_index() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().join(".hadron/nucleus");
        let store = NucleusStore::new(&root);

        let long_why = format!("{}—multibyte\nsecond line detail", "é".repeat(100));
        store
            .write_note("utf8-atomic-lesson", "Core fact", &long_why, "Use atomic writes")
            .await
            .expect("first write");
        store
            .write_note("utf8-atomic-lesson", "Updated fact", &long_why, "Use atomic writes")
            .await
            .expect("second write");

        let index = std::fs::read_to_string(root.join("index.md")).expect("read index");
        let matching_lines: Vec<&str> = index
            .lines()
            .filter(|l| l.contains("[utf8-atomic-lesson]"))
            .collect();
        assert_eq!(matching_lines.len(), 1, "index line must be deduplicated: {index}");
        let hook_part = matching_lines[0]
            .split_once(" — ")
            .map(|(_, h)| h)
            .expect("pointer must contain hook separator");
        assert!(hook_part.ends_with('…'), "long hook must be truncated: {hook_part}");
        assert!(
            hook_part.chars().count() <= MAX_INDEX_HOOK_CHARS + 1,
            "hook exceeded cap: {}",
            hook_part.chars().count()
        );
        assert!(!hook_part.contains('\n'));

        let note = store.read_note("utf8-atomic-lesson").await.expect("read note");
        assert!(note.contains("Updated fact"));

        // Verify atomic write left no stray .tmp files behind.
        for dir_to_check in [root.clone(), root.join("notes")] {
            for entry in std::fs::read_dir(&dir_to_check).unwrap() {
                let name = entry.unwrap().file_name().to_string_lossy().into_owned();
                assert!(!name.ends_with(".tmp"), "stray temp file found: {name}");
            }
        }
    }

    #[tokio::test]
    async fn write_and_read_note_reject_oversized_nucleus_docs_without_overwriting_index() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().join(".hadron/nucleus");
        let notes = root.join("notes");
        std::fs::create_dir_all(&notes).expect("create notes dir");

        let max_bytes = hadron_gatekeeper::nucleus_linter::MAX_NUCLEUS_LINT_DOC_BYTES;
        let index_path = root.join("index.md");
        let oversize_index = "a".repeat(max_bytes + 1);
        std::fs::write(&index_path, &oversize_index).expect("write oversized index");

        let store = NucleusStore::new(&root);
        let err = store
            .write_note("valid-slug", "fact", "why", "apply")
            .await
            .expect_err("write_note must reject oversized index.md");
        assert!(
            err.to_string().contains("index.md"),
            "unexpected error: {err}"
        );
        assert_eq!(
            std::fs::metadata(&index_path).unwrap().len(),
            (max_bytes + 1) as u64,
            "oversized index.md must not be overwritten"
        );

        let huge_note_path = notes.join("huge-note.md");
        std::fs::write(&huge_note_path, vec![b'x'; max_bytes + 1]).expect("write oversized note");
        let err = store
            .read_note("huge-note")
            .await
            .expect_err("read_note must reject oversized note");
        assert!(
            err.to_string().contains("huge-note"),
            "unexpected error: {err}"
        );
    }
}
