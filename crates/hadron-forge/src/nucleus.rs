use std::path::{Path, PathBuf};
use serde::{Deserialize, Serialize};
use crate::file::{resolve_jailed_path, ForgeError, Root};

const MAX_NUCLEUS_DOC_BYTES: usize = 8 * 1024 * 1024;

/// Payload to author and register a new post-mortem note and 1-line index pointer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DistillLessonInput {
    pub slug: String,
    pub description: String,
    pub fact: String,
    pub why: String,
    pub how_to_apply: String,
    pub section: Option<String>,
}

/// Result report from distilling a lesson into nucleus.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DistillLessonOutput {
    pub slug: String,
    pub note_path: String,
    pub index_line: String,
    pub index_appended: bool,
    pub summary: String,
}

/// Programmatically create a post-mortem note in `notes/<slug>.md` and register a 1-line pointer in `index.md`.
pub fn distill_lesson(
    nucleus_root: &Root,
    input: &DistillLessonInput,
) -> Result<DistillLessonOutput, ForgeError> {
    let clean_slug = input.slug.trim().to_lowercase().replace(' ', "-");
    if clean_slug.is_empty() || clean_slug.contains('/') || clean_slug.contains('\\') || clean_slug.contains("..") {
        return Err(ForgeError::Rejected(format!("invalid slug: {:?}", input.slug)));
    }

    let notes_dir = resolve_jailed_path(nucleus_root, "notes")?;
    if !notes_dir.exists() {
        std::fs::create_dir_all(&notes_dir).map_err(|e| ForgeError::Io(e.to_string()))?;
    }

    let note_rel = format!("notes/{clean_slug}.md");
    let note_file = resolve_jailed_path(nucleus_root, &note_rel)?;

    let index_path = resolve_jailed_path(nucleus_root, "index.md")?;
    let existing_index = match hadron_lattice::json_store::read_bounded_utf8(
        &index_path,
        MAX_NUCLEUS_DOC_BYTES,
    ) {
        Ok(text) => Some(text),
        Err(e) if e.is_not_found() => None,
        Err(e) => return Err(ForgeError::Io(e.into_io_error().to_string())),
    };

    // 1. Format note content with Standard Model YAML frontmatter
    let note_content = format!(
        "---\nname: {clean_slug}\ndescription: {}\nmetadata:\n  type: project\n---\n{}\n\n**Why:** {}\n\n**How to apply:** {}\n",
        input.description.trim(),
        input.fact.trim(),
        input.why.trim(),
        input.how_to_apply.trim()
    );

    // 2. Format 1-line index pointer (hook capped at ~100 characters)
    let raw_hook = input.description.trim();
    let hook = if raw_hook.chars().count() > 100 {
        format!("{}…", raw_hook.chars().take(99).collect::<String>())
    } else {
        raw_hook.to_string()
    };

    let index_line = format!("- [{clean_slug}](notes/{clean_slug}.md) — {hook}");

    let mut index_appended = false;
    let next_index_content = if let Some(index_content) = existing_index {
        let target_needle = format!("[{clean_slug}]");

        if index_content.contains(&target_needle) {
            // Replace existing line with updated hook
            let mut updated_lines = Vec::new();
            for line in index_content.lines() {
                if line.contains(&target_needle) {
                    updated_lines.push(index_line.clone());
                } else {
                    updated_lines.push(line.to_string());
                }
            }
            updated_lines.join("\n") + "\n"
        } else {
            // Append under requested section if found, else append to bottom
            let target_section = input.section.as_deref().unwrap_or("Swarm Lessons");
            let section_header = format!("## {target_section}");

            let mut lines: Vec<String> = index_content.lines().map(ToString::to_string).collect();
            let mut inserted = false;

            if let Some(pos) = lines.iter().position(|l| l.trim() == section_header) {
                // Insert right after section header
                lines.insert(pos + 1, index_line.clone());
                inserted = true;
            }

            if !inserted {
                if !lines.iter().any(|l| l.starts_with("## ")) {
                    lines.push(format!("\n## {target_section}"));
                }
                lines.push(index_line.clone());
            }

            index_appended = true;
            lines.join("\n") + "\n"
        }
    } else {
        index_appended = true;
        format!("# Memory index\n\n## Swarm Lessons\n{}\n", index_line)
    };
    hadron_lattice::json_store::write_text_atomic(&note_file, &note_content)
        .map_err(ForgeError::Io)?;
    hadron_lattice::json_store::write_text_atomic(&index_path, &next_index_content)
        .map_err(ForgeError::Io)?;

    let summary = format!("Distilled nucleus lesson '{clean_slug}' to notes/{clean_slug}.md and registered in index.md");

    Ok(DistillLessonOutput {
        slug: clean_slug,
        note_path: note_rel,
        index_line,
        index_appended,
        summary,
    })
}


/// Construct a `git` command in `cwd` that routes WSL UNC paths (`\\wsl.localhost\<distro>\...`)
/// through [`hadron_lattice::wsl::git_command`] on Windows and translates to the in-distro Linux
/// path when already running on non-Windows.
pub(crate) fn git_in_dir(cwd: &Path) -> std::process::Command {
    #[cfg(not(windows))]
    if let Some((_distro, linux_cwd)) = hadron_lattice::wsl::parse_wsl_unc_path(cwd) {
        return hadron_lattice::wsl::git_command(&linux_cwd);
    }
    hadron_lattice::wsl::git_command(cwd)
}

/// Parse `git rev-parse --path-format=absolute --git-common-dir` stdout into the main
/// repository checkout root, stripping WSL diagnostic noise and preserving WSL UNC paths.
pub fn parse_git_common_repo_root(project: &Path, git_common_stdout: &str) -> Result<PathBuf, ForgeError> {
    let cleaned = hadron_lattice::wsl::strip_wsl_noise(git_common_stdout);
    let raw = cleaned.trim();
    if let Some((distro, _)) = hadron_lattice::wsl::parse_wsl_unc_path(project) {
        if raw.starts_with('/') {
            let linux_common = Path::new(raw);
            let linux_root = linux_common.parent().ok_or_else(|| {
                ForgeError::Io(format!("git common dir has no parent: {}", linux_common.display()))
            })?;
            return Ok(hadron_lattice::wsl::format_wsl_unc_path(&distro, linux_root));
        }
    }
    let git_common = PathBuf::from(raw);
    let repo_root = git_common
        .parent()
        .ok_or_else(|| ForgeError::Io(format!("git common dir has no parent: {}", git_common.display())))?;
    // Normalize Windows 8.3 short paths (`RUNNER~1`) and Git forward slashes (`/`)
    // against canonical host paths when the directory exists on disk.
    Ok(hadron_lattice::sys::paths::canonicalize(repo_root)
        .unwrap_or_else(|_| repo_root.to_path_buf()))
}

/// Resolve the main repository checkout root from any worktree or project path,
/// routing through [`hadron_lattice::wsl::git_command`] and preserving WSL UNC path format.
pub fn derive_repo_root(project: &Path) -> Result<PathBuf, ForgeError> {
    let mut cmd = git_in_dir(project);
    cmd.args(["rev-parse", "--path-format=absolute", "--git-common-dir"]);
    let output = crate::exec::run_bounded(
        cmd,
        std::time::Duration::from_secs(15),
        "git rev-parse --git-common-dir",
    )
    .map_err(|e| ForgeError::Io(e.to_string()))?;

    if output.timed_out {
        return Err(ForgeError::Io(format!(
            "git rev-parse timed out after 15s while resolving repo root from {}",
            project.display()
        )));
    }

    if !output.success() {
        return Err(ForgeError::Io(format!(
            "failed to find main git repo root from {}: {}",
            project.display(),
            hadron_lattice::wsl::strip_wsl_noise(&output.stderr_lossy())
        )));
    }

    parse_git_common_repo_root(project, &String::from_utf8_lossy(&output.stdout))
}

/// Resolve the shared `<repo_root>/.hadron` directory from `project`.
///
/// When `project` is inside `<repo_root>/.hadron/trees/<id>` or a linked git worktree,
/// returns the main checkout's `<repo_root>/.hadron` instead of a nested worktree-local
/// `.hadron` directory. Falls back to `project.join(".hadron")` for standalone directories.
pub fn derive_shared_hadron_dir(project: &Path) -> PathBuf {
    if let Some((distro, linux_path)) = hadron_lattice::wsl::parse_wsl_unc_path(project) {
        for ancestor in linux_path.ancestors() {
            if ancestor.file_name().and_then(|n| n.to_str()) == Some("trees") {
                if let Some(hadron_dir) = ancestor.parent() {
                    if hadron_dir.file_name().and_then(|n| n.to_str()) == Some(".hadron") {
                        return hadron_lattice::wsl::format_wsl_unc_path(&distro, hadron_dir);
                    }
                }
            }
        }
    } else {
        for ancestor in project.ancestors() {
            if ancestor.file_name().and_then(|n| n.to_str()) == Some("trees") {
                if let Some(hadron_dir) = ancestor.parent() {
                    if hadron_dir.file_name().and_then(|n| n.to_str()) == Some(".hadron") {
                        return hadron_dir.to_path_buf();
                    }
                }
            }
        }
    }
    if let Ok(repo_root) = derive_repo_root(project) {
        return repo_root.join(".hadron");
    }
    project.join(".hadron")
}

/// Derive a project's `.hadron/nucleus` directory as a [`Root`].
///
/// `project` is the directory forge-mcp was given as `argv[1]` — the cwd of the turn.
/// The `--git-common-dir` walk is what makes a quark's LINKED worktree
/// (`.hadron/trees/<id>`) resolve to the main checkout's single shared nucleus rather
/// than growing a private empty one.
///
/// This used to resolve from `current_exe`, which answered about the repository the
/// BINARY was built in. That is not a hypothetical: in-repo the git call succeeds and
/// silently returns a different project's nucleus.
pub fn derive_nucleus_root(project: &Path) -> Result<Root, ForgeError> {
    let repo_root = derive_repo_root(project)?;
    let nucleus_dir = repo_root.join(".hadron").join("nucleus");
    Ok(Root::new(nucleus_dir))
}

/// Query the nucleus index and notes for a keyword or phrase.
///
/// If `subpath` is `Some(path)`, queries only that specific relative path within `nucleus_root`.
/// If `subpath` is `None`, queries `index.md` and all `.md` files under `notes/`.
pub fn query_nucleus(
    nucleus_root: &Root,
    query: &str,
    subpath: Option<&str>,
) -> Result<String, ForgeError> {
    if let Some(target) = subpath {
        let full_path = resolve_jailed_path(nucleus_root, target)?;
        return search_single_file(nucleus_root, &full_path, query);
    }

    let mut matches = Vec::new();
    let mut skipped_oversized: usize = 0;

    // 1. Search index.md
    if let Ok(index_path) = resolve_jailed_path(nucleus_root, "index.md") {
        if index_path.exists() {
            match search_single_file(nucleus_root, &index_path, query) {
                Ok(res) if !res.is_empty() => matches.push(res),
                Err(ForgeError::Io(msg)) if msg.contains("exceeds") => {
                    eprintln!("hadron-forge: query_nucleus skipped oversized file: {msg}");
                    skipped_oversized += 1;
                }
                _ => {}
            }
        }
    }

    // 2. Search notes/*.md
    if let Ok(notes_dir) = resolve_jailed_path(nucleus_root, "notes") {
        if notes_dir.is_dir() {
            if let Ok(entries) = std::fs::read_dir(&notes_dir) {
                let mut note_paths: Vec<_> = entries
                    .filter_map(|e| e.ok())
                    .map(|e| e.path())
                    .filter(|p| p.extension().map_or(false, |ext| ext == "md"))
                    .collect();
                note_paths.sort();

                for note_path in note_paths {
                    let rel_name = note_path
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy();
                    let rel_str = format!("notes/{rel_name}");
                    if let Ok(jailed_path) = resolve_jailed_path(nucleus_root, &rel_str) {
                        match search_single_file(nucleus_root, &jailed_path, query) {
                            Ok(res) if !res.is_empty() => matches.push(res),
                            Err(ForgeError::Io(msg)) if msg.contains("exceeds") => {
                                eprintln!(
                                    "hadron-forge: query_nucleus skipped oversized file: {msg}"
                                );
                                skipped_oversized += 1;
                            }
                            _ => {}
                        }
                    }
                }
            }
        }
    }

    if skipped_oversized > 0 {
        matches.push(format!(
            "[warning] skipped {skipped_oversized} oversized nucleus file(s) exceeding {MAX_NUCLEUS_DOC_BYTES}-byte search limit"
        ));
    }

    Ok(matches.join("\n"))
}

fn search_single_file(
    nucleus_root: &Root,
    file_path: &Path,
    query: &str,
) -> Result<String, ForgeError> {
    let canonical_root = hadron_lattice::sys::paths::canonicalize(nucleus_root.path())
        .unwrap_or_else(|_| nucleus_root.path().to_path_buf());
    let rel_display = file_path
        .strip_prefix(nucleus_root.path())
        .or_else(|_| file_path.strip_prefix(&canonical_root))
        .unwrap_or(file_path)
        .to_string_lossy()
        .replace('\\', "/");

    let content = match hadron_lattice::json_store::read_bounded_utf8(
        file_path,
        MAX_NUCLEUS_DOC_BYTES,
    ) {
        Ok(c) => c,
        Err(e) if e.is_too_large() => {
            return Err(ForgeError::Io(format!(
                "{rel_display}: file exceeds {MAX_NUCLEUS_DOC_BYTES}-byte search limit ({e})"
            )));
        }
        Err(e) => return Err(ForgeError::Io(e.into_io_error().to_string())),
    };
    let query_lower = query.to_lowercase();

    let mut line_matches = Vec::new();
    for (idx, line) in content.lines().enumerate() {
        if line.to_lowercase().contains(&query_lower) {
            line_matches.push(format!("{}:{}: {}", rel_display, idx + 1, line));
        }
    }

    Ok(line_matches.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_nucleus_path_escape() {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::new(dir.path());
        let res = query_nucleus(&root, "compiled", Some("../outside.md"));
        assert!(
            matches!(res, Err(ForgeError::OutsideRoot)),
            "expected OutsideRoot, got {res:?}"
        );
    }

    #[test]
    fn queries_index_and_notes_by_keyword() {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::new(dir.path());
        std::fs::write(
            dir.path().join("index.md"),
            "- [test-slug](notes/test-slug.md) — A test lesson\n",
        )
        .unwrap();

        std::fs::create_dir_all(dir.path().join("notes")).unwrap();
        std::fs::write(
            dir.path().join("notes").join("test-slug.md"),
            "---\nname: test-slug\n---\nDetail about compiled tests.\n",
        )
        .unwrap();

        let res = query_nucleus(&root, "compiled", None).unwrap();
        assert!(res.contains("notes/test-slug.md:4: Detail about compiled tests."));

        let res_index = query_nucleus(&root, "test lesson", Some("index.md")).unwrap();
        assert!(res_index.contains("index.md:1: - [test-slug]"));
    }

    /// `derive_nucleus_root` used to resolve from `current_exe`, so forge-mcp answered
    /// about the repository its own binary was built in, not the project the quark is
    /// working on. In-repo the git call SUCCEEDS and returns the wrong root, silently.
    /// The nucleus must come from the project path forge-mcp is given as argv[1].
    #[test]
    fn the_nucleus_root_follows_the_project_not_the_binary() {
        let tmp = tempfile::tempdir().unwrap();
        let project = tmp.path().join("some-users-project");
        std::fs::create_dir_all(&project).unwrap();
        assert!(std::process::Command::new("git")
            .args(["init", "-q"])
            .current_dir(&project)
            .status()
            .unwrap()
            .success());

        let root = derive_nucleus_root(&project).expect("a git checkout resolves");
        let expected_project =
            hadron_lattice::sys::paths::canonicalize(&project).unwrap_or_else(|_| project.clone());
        assert_eq!(
            root.path(),
            expected_project.join(".hadron").join("nucleus"),
            "the nucleus must be the project's own, whatever repo the binary came from"
        );
    }

    /// The `--git-common-dir` walk is load-bearing, not incidental: a quark's turn runs
    /// in a LINKED worktree (`.hadron/trees/<id>`), and this is what makes every quark
    /// share one nucleus instead of silently growing a private empty one per worktree.
    #[test]
    fn a_linked_worktree_resolves_to_the_main_checkouts_nucleus() {
        let tmp = tempfile::tempdir().unwrap();
        let main = tmp.path().join("main-checkout");
        std::fs::create_dir_all(&main).unwrap();
        let git = |args: &[&str], cwd: &std::path::Path| {
            assert!(std::process::Command::new("git")
                .args(args)
                .current_dir(cwd)
                .status()
                .unwrap()
                .success(), "git {args:?} failed");
        };
        git(&["init", "-q"], &main);
        git(&["config", "user.email", "t@t"], &main);
        git(&["config", "user.name", "t"], &main);
        std::fs::write(main.join("f"), "x").unwrap();
        git(&["add", "f"], &main);
        git(&["commit", "-qm", "one"], &main);
        let tree = tmp.path().join("tree");
        git(&["worktree", "add", "-q", tree.to_str().unwrap()], &main);

        let root = derive_nucleus_root(&tree).expect("a linked worktree resolves");
        let expected_main =
            hadron_lattice::sys::paths::canonicalize(&main).unwrap_or_else(|_| main.clone());
        assert_eq!(
            root.path(),
            expected_main.join(".hadron").join("nucleus"),
            "a linked worktree must share the MAIN checkout's nucleus"
        );
    }

    #[test]
    fn distills_note_and_appends_single_line_to_index() {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::new(dir.path());
        std::fs::write(dir.path().join("index.md"), "# Memory index\n\n## Swarm Lessons\n").unwrap();

        let input = DistillLessonInput {
            slug: "test-distill-lesson".to_string(),
            description: "Test description retrieval key".to_string(),
            fact: "A single distilled invariant or lesson fact.".to_string(),
            why: "Preventing silent regressions across worktrees.".to_string(),
            how_to_apply: "Check the registry before adding new items.".to_string(),
            section: Some("Swarm Lessons".to_string()),
        };

        let output = distill_lesson(&root, &input).expect("distillation should succeed");
        assert_eq!(output.slug, "test-distill-lesson");
        assert!(output.index_appended);

        // Verify note file exists with frontmatter
        let note_content = std::fs::read_to_string(dir.path().join("notes").join("test-distill-lesson.md")).unwrap();
        assert!(note_content.contains("name: test-distill-lesson"));
        assert!(note_content.contains("description: Test description retrieval key"));
        assert!(note_content.contains("**Why:** Preventing silent regressions"));

        // Verify index.md has exactly one line pointer
        let index_content = std::fs::read_to_string(dir.path().join("index.md")).unwrap();
        assert!(index_content.contains("- [test-distill-lesson](notes/test-distill-lesson.md) — Test description retrieval key"));
    }

    #[test]
    fn wsl_unc_linked_worktree_resolves_to_main_checkout_nucleus() {
        let tmp = tempfile::tempdir().unwrap();
        let main = tmp.path().join("main-checkout");
        std::fs::create_dir_all(&main).unwrap();
        let git = |args: &[&str], cwd: &std::path::Path| {
            assert!(
                std::process::Command::new("git")
                    .args(args)
                    .current_dir(cwd)
                    .status()
                    .unwrap()
                    .success(),
                "git {args:?} failed"
            );
        };
        git(&["init", "-q"], &main);
        git(&["config", "user.email", "t@t"], &main);
        git(&["config", "user.name", "t"], &main);
        std::fs::write(main.join("f"), "x").unwrap();
        git(&["add", "f"], &main);
        git(&["commit", "-qm", "one"], &main);
        let tree = main.join(".hadron").join("trees").join("cli-agy");
        std::fs::create_dir_all(tree.parent().unwrap()).unwrap();
        git(&["worktree", "add", "-q", tree.to_str().unwrap()], &main);

        // Pure WSL UNC parsing & shared `.hadron` resolution use synthetic POSIX paths
        // so Windows runners never build `\\wsl.localhost\Ubuntu\C:\...` or spawn `wsl.exe`.
        let linux_main = Path::new("/home/dev/main-checkout");
        let linux_tree = Path::new("/home/dev/main-checkout/.hadron/trees/cli-agy");
        let synth_unc_tree = hadron_lattice::wsl::format_wsl_unc_path("Ubuntu", linux_tree);
        let synth_unc_main = hadron_lattice::wsl::format_wsl_unc_path("Ubuntu", linux_main);

        // Also verify WSL noise stripping in parse_git_common_repo_root
        let noisy_out =
            "wsl: Failed to mount Z:\\, see dmesg for more details.\r\n/home/dev/main-checkout/.git\r\n";
        let parsed_root = parse_git_common_repo_root(&synth_unc_tree, noisy_out).unwrap();
        assert_eq!(parsed_root, synth_unc_main);
        assert_eq!(
            derive_shared_hadron_dir(&synth_unc_tree),
            hadron_lattice::wsl::format_wsl_unc_path(
                "Ubuntu",
                Path::new("/home/dev/main-checkout/.hadron")
            ),
            "WSL UNC worktree inside .hadron/trees/<id> resolves shared .hadron"
        );

        assert_eq!(
            derive_shared_hadron_dir(&tree),
            main.join(".hadron"),
            "worktree inside .hadron/trees/<id> resolves shared .hadron"
        );

        // Live `derive_nucleus_root` over a WSL UNC path only runs on non-Windows where
        // `git_in_dir` unwraps the UNC prefix onto the local tempdir without requiring WSL.
        #[cfg(not(windows))]
        {
            let unc_tree = hadron_lattice::wsl::format_wsl_unc_path("Ubuntu", &tree);
            let expected_unc_main = hadron_lattice::wsl::format_wsl_unc_path("Ubuntu", &main);
            let root = derive_nucleus_root(&unc_tree).expect("WSL UNC linked worktree resolves");
            assert_eq!(
                root.path(),
                expected_unc_main.join(".hadron").join("nucleus")
            );
        }
    }

    #[test]
    fn distill_lesson_preserves_oversized_index_md_and_search_skips_oversized_files() {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::new(dir.path());
        let index_path = dir.path().join("index.md");
        let oversized = vec![b'z'; MAX_NUCLEUS_DOC_BYTES + 1];
        std::fs::write(&index_path, &oversized).unwrap();

        let input = DistillLessonInput {
            slug: "must-not-wipe-index".to_string(),
            description: "Should fail cleanly without overwriting index.md".to_string(),
            fact: "Fact.".to_string(),
            why: "Why.".to_string(),
            how_to_apply: "How.".to_string(),
            section: None,
        };
        let err = distill_lesson(&root, &input).unwrap_err();
        assert!(matches!(err, ForgeError::Io(ref msg) if msg.contains("exceeds")), "unexpected err: {err:?}");
        assert_eq!(std::fs::metadata(&index_path).unwrap().len() as usize, oversized.len());
        assert!(!dir.path().join("notes").join("must-not-wipe-index.md").exists());

        // Oversized files are cleanly skipped during query_nucleus search.
        let notes = dir.path().join("notes");
        std::fs::create_dir_all(&notes).unwrap();
        std::fs::write(notes.join("small.md"), "needle-hit\n").unwrap();
        let mut big_note = vec![b'a'; MAX_NUCLEUS_DOC_BYTES + 1];
        big_note.extend_from_slice(b"needle-hit\n");
        std::fs::write(notes.join("huge.md"), &big_note).unwrap();

        let res = query_nucleus(&root, "needle-hit", None).unwrap();
        assert!(res.contains("notes/small.md:1: needle-hit"), "got: {res}");
        assert!(!res.contains("notes/huge.md"), "oversized note must be skipped");
        assert!(
            res.contains("skipped 2 oversized nucleus file(s)"),
            "directory sweep must emit oversize warning instead of silently omitting: {res}"
        );

        let single_err = query_nucleus(&root, "needle-hit", Some("notes/huge.md")).unwrap_err();
        assert!(
            matches!(single_err, ForgeError::Io(ref msg) if msg.contains("notes/huge.md") && msg.contains("exceeds")),
            "explicit oversized subpath must return diagnostic error, got: {single_err:?}"
        );
    }
}

