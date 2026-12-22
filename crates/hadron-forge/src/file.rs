use std::path::{Path, PathBuf};
use crate::block::{annotate_lang, cas_hash_matches, short_hash};
use crate::edit::{apply_edit_lang, EditOutcome, HashedEdit};
use crate::lang::{lang_for_path, Lang};

/// What a quark may do inside one **external** root — a directory outside its own
/// worktree that a seat has explicitly been granted.
///
/// There is no `None` rung: "not allowed" is the root not being in the list at all,
/// so a disallowed root is unrepresentable rather than a third variant every match
/// has to remember to handle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExternalAccess {
    ReadOnly,
    ReadWrite,
}

/// One directory outside the worktree that this quark may reach.
///
/// The path is canonicalised **once, here**, and the constructor is the only way to
/// build one — so a symlinked or relative entry can never reach the comparison in
/// [`Root::resolve`], and a root that does not exist is refused up front rather than
/// silently never matching.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExternalRoot {
    canonical: PathBuf,
    access: ExternalAccess,
}

impl ExternalRoot {
    pub fn new(path: impl AsRef<Path>, access: ExternalAccess) -> Result<Self, ForgeError> {
        let canonical = hadron_lattice::sys::paths::canonicalize(path.as_ref())
            .map_err(|e| ForgeError::Io(format!("external root {:?}: {e}", path.as_ref())))?;
        Ok(Self { canonical, access })
    }

    pub fn path(&self) -> &Path {
        &self.canonical
    }

    pub fn access(&self) -> ExternalAccess {
        self.access
    }
}

/// The worktree a quark's tools are jailed to, plus any external roots it was
/// explicitly granted. `external` is **empty by default**: `Root::new` alone is the
/// pre-existing behaviour, byte for byte.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Root {
    path: PathBuf,
    external: Vec<ExternalRoot>,
}

impl Root {
    pub fn new(p: impl Into<PathBuf>) -> Self {
        Self { path: p.into(), external: Vec::new() }
    }

    /// Grant one external root. Chained from `new`, so the common case reads as one
    /// expression and the ungranted case stays the default.
    pub fn allowing(mut self, root: ExternalRoot) -> Self {
        self.external.push(root);
        self
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn external_roots(&self) -> &[ExternalRoot] {
        &self.external
    }

    /// The one external root `canonical` falls under, if any, given the access needed.
    /// A read-only root answers `None` for a write, which is what makes the ladder a
    /// property of the root rather than of the caller.
    fn external_for(&self, canonical: &Path, need_write: bool) -> Option<&ExternalRoot> {
        self.external.iter().find(|r| {
            canonical.starts_with(&r.canonical)
                && (!need_write || r.access == ExternalAccess::ReadWrite)
        })
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum ForgeError {
    OutsideRoot,
    NotFound,
    Io(String),
    Rejected(String),
    NotHashable,
}

impl std::fmt::Display for ForgeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ForgeError::OutsideRoot => write!(f, "path escapes root directory"),
            ForgeError::NotFound => write!(f, "file not found"),
            ForgeError::Io(s) => write!(f, "IO error: {s}"),
            ForgeError::Rejected(s) => write!(f, "edit rejected: {s}"),
            ForgeError::NotHashable => write!(f, "file type does not support AST block editing"),
        }
    }
}

impl std::error::Error for ForgeError {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditReport {
    pub blocks: String,
}

/// Canonicalise `full_path`, tolerating a tail that does not exist yet.
///
/// Returns the **canonical existing prefix** (every symlink in it resolved) and the
/// full resolved path. Splitting this out is what lets the worktree branch and the
/// external-root branch share one answer to "where does this path really point" —
/// two copies of this walk is exactly how a symlink escape gets reintroduced.
fn canonicalize_allowing_missing(full_path: &Path) -> Result<(PathBuf, PathBuf), ForgeError> {
    let mut existing_ancestor = full_path;
    let mut missing_suffix: Vec<&std::ffi::OsStr> = Vec::new();
    let is_symlink = loop {
        match std::fs::symlink_metadata(existing_ancestor) {
            Ok(meta) => break meta.file_type().is_symlink(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                missing_suffix.push(existing_ancestor.file_name().ok_or(ForgeError::OutsideRoot)?);
                existing_ancestor = existing_ancestor.parent().ok_or(ForgeError::OutsideRoot)?;
            }
            Err(e) => return Err(ForgeError::Io(e.to_string())),
        }
    };
    let canonical_existing = hadron_lattice::sys::paths::canonicalize(existing_ancestor).map_err(|e| {
        if is_symlink {
            ForgeError::OutsideRoot
        } else {
            ForgeError::Io(e.to_string())
        }
    })?;
    let mut resolved = canonical_existing.clone();
    for segment in missing_suffix.into_iter().rev() {
        resolved.push(segment);
    }
    Ok((canonical_existing, resolved))
}

/// Resolve a path for **reading**. An absolute path is accepted when its canonical
/// existing ancestor lies inside `root` or an external root this `Root` was granted.
pub fn resolve_jailed_path(root: &Root, rel_path: &str) -> Result<PathBuf, ForgeError> {
    resolve(root, rel_path, false)
}

/// Resolve a path for **writing**. Identical to [`resolve_jailed_path`] inside the
/// worktree; outside it, only a `ReadWrite` external root answers.
pub fn resolve_jailed_path_for_write(root: &Root, rel_path: &str) -> Result<PathBuf, ForgeError> {
    resolve(root, rel_path, true)
}

fn resolve(root: &Root, rel_path: &str, need_write: bool) -> Result<PathBuf, ForgeError> {
    let path = Path::new(rel_path);
    if path.is_absolute() {
        // An absolute path is accepted when its canonical existing prefix lies inside
        // the worktree itself (models frequently echo the worktree path from their
        // prompt) or inside an explicitly granted external root.
        //
        // This branch deliberately returns BEFORE the lexical `..` loop below:
        // canonicalisation is what guards it, and it is strictly stronger (it also
        // resolves symlinks, which a component scan cannot). Do not "restore" the
        // loop here — `external_roots::a_traversal_out_of_an_allowed_external_root`
        // and `..._symlink_...` are the guards that this holds.
        let (canonical_existing, resolved) = canonicalize_allowing_missing(path)?;
        if let Ok(canonical_root) = hadron_lattice::sys::paths::canonicalize(root.path()) {
            if canonical_existing.starts_with(&canonical_root) {
                return Ok(resolved);
            }
        }
        return match root.external_for(&canonical_existing, need_write) {
            Some(_) => Ok(resolved),
            None => Err(ForgeError::OutsideRoot),
        };
    }
    for component in path.components() {
        if matches!(component, std::path::Component::ParentDir) {
            return Err(ForgeError::OutsideRoot);
        }
    }
    let canonical_root = hadron_lattice::sys::paths::canonicalize(root.path())
        .map_err(|e| ForgeError::Io(e.to_string()))?;
    let full_path = root.path().join(rel_path);
    let (canonical_existing, resolved) = canonicalize_allowing_missing(&full_path)?;
    if !canonical_existing.starts_with(&canonical_root) {
        return Err(ForgeError::OutsideRoot);
    }
    Ok(resolved)
}

/// Maximum file size read by `hadron-forge` text inspection and edit operations.
pub(crate) const MAX_FORGE_FILE_BYTES: usize = 16 * 1024 * 1024;

pub(crate) fn read_bounded_text(path: &Path, max_bytes: usize) -> Result<String, ForgeError> {
    use hadron_lattice::json_store::BoundedReadError;
    hadron_lattice::json_store::read_bounded_utf8(path, max_bytes).map_err(|err| match err {
        BoundedReadError::Io { .. } if err.is_not_found() => ForgeError::NotFound,
        BoundedReadError::Io { .. } => ForgeError::Io(err.into_io_error().to_string()),
        other => ForgeError::Rejected(other.to_string()),
    })
}

fn atomic_write(path: &Path, content: &str) -> Result<(), ForgeError> {
    hadron_lattice::json_store::write_text_atomic(path, content).map_err(ForgeError::Io)
}

pub fn apply_block_edit(
    root: &Root,
    rel_path: &str,
    target_hash: &str,
    new_text: &str,
) -> Result<EditReport, ForgeError> {
    let full_path = resolve_jailed_path_for_write(root, rel_path)?;
    let lang = lang_for_path(rel_path);
    if lang == Lang::Opaque {
        return Err(ForgeError::NotHashable);
    }
    let source = read_bounded_text(&full_path, MAX_FORGE_FILE_BYTES)?;
    let edit = HashedEdit {
        target_hash: target_hash.to_string(),
        new_text: new_text.to_string(),
    };
    match apply_edit_lang(&source, &edit, lang) {
        EditOutcome::Applied { new_source } => {
            atomic_write(&full_path, &new_source)?;
            let blocks = annotate_lang(&new_source, lang);
            Ok(EditReport { blocks })
        }
        EditOutcome::Rejected { reason } => Err(ForgeError::Rejected(reason)),
    }
}

pub fn create_file(
    root: &Root,
    rel_path: &str,
    content: &str,
) -> Result<EditReport, ForgeError> {
    let full_path = resolve_jailed_path_for_write(root, rel_path)?;
    if full_path.exists() {
        return Err(ForgeError::Rejected(format!("file {rel_path} already exists")));
    }
    atomic_write(&full_path, content)?;
    let lang = lang_for_path(rel_path);
    let blocks = if lang != Lang::Opaque {
        annotate_lang(content, lang)
    } else {
        short_hash(content)
    };
    Ok(EditReport { blocks })
}

pub fn write_file_cas(
    root: &Root,
    rel_path: &str,
    content: &str,
    expected_hash: Option<&str>,
) -> Result<EditReport, ForgeError> {
    let full_path = resolve_jailed_path_for_write(root, rel_path)?;
    if let Some(expected) = expected_hash {
        let current = read_bounded_text(&full_path, MAX_FORGE_FILE_BYTES)?;
        if !cas_hash_matches(&current, expected) {
            let cur_hash = short_hash(&current);
            return Err(ForgeError::Rejected(format!(
                "stale file hash {expected}: current file hashes to {cur_hash}"
            )));
        }
    }
    atomic_write(&full_path, content)?;
    let lang = lang_for_path(rel_path);
    let blocks = if lang != Lang::Opaque {
        annotate_lang(content, lang)
    } else {
        short_hash(content)
    };
    Ok(EditReport { blocks })
}

pub fn delete_file_cas(
    root: &Root,
    rel_path: &str,
    expected_hash: Option<&str>,
) -> Result<(), ForgeError> {
    let full_path = resolve_jailed_path_for_write(root, rel_path)?;
    if !full_path.exists() {
        return Err(ForgeError::NotFound);
    }
    if let Some(expected) = expected_hash {
        let current = read_bounded_text(&full_path, MAX_FORGE_FILE_BYTES)?;
        if !cas_hash_matches(&current, expected) {
            let cur_hash = short_hash(&current);
            return Err(ForgeError::Rejected(format!(
                "stale file hash {expected}: current file hashes to {cur_hash}"
            )));
        }
    }
    std::fs::remove_file(&full_path).map_err(|e| ForgeError::Io(e.to_string()))?;
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplaceReport {
    pub replacements: usize,
    pub digest: String,
    pub full_digest: String,
}

/// Pure SSOT substring replacement rule shared by `replace_in_file` and `batch_edit`.
///
/// Rejects empty `old_text`, missing matches, and ambiguous multiple matches unless
/// `replace_all` is `true`. Returns `(updated_content, replacement_count)`.
pub fn apply_substring_replacement(
    current: &str,
    old_text: &str,
    new_text: &str,
    replace_all: bool,
) -> Result<(String, usize), ForgeError> {
    if old_text.is_empty() {
        return Err(ForgeError::Rejected("old_text must not be empty".to_string()));
    }
    let count = current.matches(old_text).count();
    if count == 0 {
        return Err(ForgeError::Rejected(
            "old_text not found in file".to_string(),
        ));
    }
    if count > 1 && !replace_all {
        return Err(ForgeError::Rejected(format!(
            "ambiguous match: old_text appears {count} times — add surrounding context or set replace_all: true"
        )));
    }
    let updated = if replace_all {
        current.replace(old_text, new_text)
    } else {
        current.replacen(old_text, new_text, 1)
    };
    Ok((updated, count))
}

/// Surgically replace `old_text` with `new_text` inside a jailed file under optional CAS.
///
/// Validates the path jail before probing file existence or digest (avoiding a hash oracle
/// on paths outside root). Rejects empty `old_text`, missing matches, and ambiguous multiple
/// matches unless `replace_all` is `true`.
pub fn replace_in_file(
    root: &Root,
    rel_path: &str,
    old_text: &str,
    new_text: &str,
    expected_digest: Option<&str>,
    replace_all: bool,
) -> Result<ReplaceReport, ForgeError> {
    if old_text.is_empty() {
        return Err(ForgeError::Rejected("old_text must not be empty".to_string()));
    }
    let full_path = resolve_jailed_path_for_write(root, rel_path)?;
    let current = read_bounded_text(&full_path, MAX_FORGE_FILE_BYTES)?;
    if let Some(expected) = expected_digest {
        if !cas_hash_matches(&current, expected) {
            let cur_hash = short_hash(&current);
            return Err(ForgeError::Rejected(format!(
                "stale file digest {expected}: current file hashes to {cur_hash}"
            )));
        }
    }
    let (updated, count) = apply_substring_replacement(&current, old_text, new_text, replace_all)?;
    atomic_write(&full_path, &updated)?;
    let full_digest = blake3::hash(updated.as_bytes()).to_hex().to_string();
    let digest = short_hash(&updated);
    Ok(ReplaceReport {
        replacements: count,
        digest,
        full_digest,
    })
}

pub fn read_blocks(root: &Root, rel_path: &str) -> Result<EditReport, ForgeError> {
    let full_path = resolve_jailed_path(root, rel_path)?;
    let current = read_bounded_text(&full_path, MAX_FORGE_FILE_BYTES)?;
    let lang = lang_for_path(rel_path);
    let blocks = if lang != Lang::Opaque {
        annotate_lang(&current, lang)
    } else {
        short_hash(&current)
    };
    Ok(EditReport { blocks })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::block::parse_blocks;

    #[test]
    fn edits_a_rust_fn_by_hash_on_disk() {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::new(dir.path());
        std::fs::write(dir.path().join("a.rs"), "pub fn a() -> i32 { 1 }\n").unwrap();
        let h = parse_blocks(&std::fs::read_to_string(dir.path().join("a.rs")).unwrap())[0]
            .hash
            .clone();
        let rep = apply_block_edit(&root, "a.rs", &h, "pub fn a() -> i32 { 2 }").unwrap();
        assert!(std::fs::read_to_string(dir.path().join("a.rs")).unwrap().contains("2"));
        assert!(rep.blocks.contains("[Hash: "));
    }

    #[cfg(unix)]
    #[test]
    fn rejects_a_two_level_symlink_escape() {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::new(dir.path());
        let outside = tempfile::tempdir().unwrap();
        // `vendor` is a real symlink out of root, but the escape only reaches
        // the unchecked branch when a NON-existent path is walked one level
        // further through it (`generated/` does not exist under `outside`).
        std::os::unix::fs::symlink(outside.path(), dir.path().join("vendor")).unwrap();

        let resolved = resolve_jailed_path(&root, "vendor/generated/out.rs");
        assert!(
            matches!(resolved, Err(ForgeError::OutsideRoot)),
            "expected OutsideRoot, got {resolved:?}"
        );
    }

    #[test]
    fn rejects_path_escape() {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::new(dir.path());
        assert!(matches!(
            apply_block_edit(&root, "../evil.rs", "abc", "x"),
            Err(ForgeError::OutsideRoot)
        ));
        assert!(matches!(
            apply_block_edit(&root, "/etc/passwd", "abc", "x"),
            Err(ForgeError::OutsideRoot)
        ));
    }

    /// A root with one external root allowed, plus the outside dir it names.
    fn root_with_external(access: ExternalAccess) -> (tempfile::TempDir, tempfile::TempDir, Root) {
        let inside = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let root =
            Root::new(inside.path()).allowing(ExternalRoot::new(outside.path(), access).unwrap());
        (inside, outside, root)
    }

    #[test]
    fn an_absolute_path_is_still_refused_when_no_external_root_is_allowed() {
        let dir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("secret"), "s").unwrap();
        let root = Root::new(dir.path());
        let target = outside.path().join("secret");
        assert!(matches!(
            resolve_jailed_path(&root, target.to_str().unwrap()),
            Err(ForgeError::OutsideRoot)
        ));
    }

    #[test]
    fn an_absolute_path_to_an_existing_worktree_file_resolves() {
        let dir = tempfile::tempdir().unwrap();
        let nested = dir.path().join("src");
        std::fs::create_dir_all(&nested).unwrap();
        let file = nested.join("lib.rs");
        std::fs::write(&file, "pub fn ok() {}\n").unwrap();

        let root = Root::new(dir.path());
        let canonical = hadron_lattice::sys::paths::canonicalize(&file).unwrap();
        assert_eq!(resolve_jailed_path(&root, file.to_str().unwrap()).unwrap(), canonical);
        assert_eq!(
            resolve_jailed_path_for_write(&root, file.to_str().unwrap()).unwrap(),
            canonical
        );
    }

    #[test]
    fn an_absolute_path_to_a_new_nested_worktree_file_resolves() {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::new(dir.path());
        let target = dir.path().join("new_dir").join("sub").join("mod.rs");
        let canonical_root = hadron_lattice::sys::paths::canonicalize(dir.path()).unwrap();
        let expected = canonical_root.join("new_dir").join("sub").join("mod.rs");

        assert_eq!(
            resolve_jailed_path(&root, target.to_str().unwrap()).unwrap(),
            expected
        );
        assert_eq!(
            resolve_jailed_path_for_write(&root, target.to_str().unwrap()).unwrap(),
            expected
        );
    }

    #[cfg(unix)]
    #[test]
    fn an_absolute_path_escaping_worktree_via_symlink_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("secret.rs"), "secret").unwrap();
        std::os::unix::fs::symlink(outside.path(), dir.path().join("vendor")).unwrap();

        let root = Root::new(dir.path());
        let existing_escape = dir.path().join("vendor").join("secret.rs");
        assert!(matches!(
            resolve_jailed_path(&root, existing_escape.to_str().unwrap()),
            Err(ForgeError::OutsideRoot)
        ));

        let missing_escape = dir.path().join("vendor").join("generated").join("out.rs");
        assert!(matches!(
            resolve_jailed_path_for_write(&root, missing_escape.to_str().unwrap()),
            Err(ForgeError::OutsideRoot)
        ));
    }

    #[cfg(unix)]
    #[test]
    fn dangling_leaf_symlink_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let target_outside = outside.path().join("nonexistent.rs");
        std::os::unix::fs::symlink(&target_outside, dir.path().join("dangling.rs")).unwrap();

        let root = Root::new(dir.path());
        assert!(matches!(
            resolve_jailed_path(&root, "dangling.rs"),
            Err(ForgeError::OutsideRoot)
        ));
        assert!(matches!(
            resolve_jailed_path_for_write(&root, "dangling.rs"),
            Err(ForgeError::OutsideRoot)
        ));
        let abs = dir.path().join("dangling.rs");
        assert!(matches!(
            resolve_jailed_path(&root, abs.to_str().unwrap()),
            Err(ForgeError::OutsideRoot)
        ));
        assert!(matches!(
            resolve_jailed_path_for_write(&root, abs.to_str().unwrap()),
            Err(ForgeError::OutsideRoot)
        ));
    }

    #[cfg(unix)]
    #[test]
    fn dangling_parent_symlink_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(
            outside.path().join("missing_dir"),
            dir.path().join("dangling_dir"),
        )
        .unwrap();

        let root = Root::new(dir.path());
        assert!(matches!(
            resolve_jailed_path(&root, "dangling_dir/nested/out.rs"),
            Err(ForgeError::OutsideRoot)
        ));
        assert!(matches!(
            resolve_jailed_path_for_write(&root, "dangling_dir/nested/out.rs"),
            Err(ForgeError::OutsideRoot)
        ));
        let abs = dir.path().join("dangling_dir").join("nested").join("out.rs");
        assert!(matches!(
            resolve_jailed_path_for_write(&root, abs.to_str().unwrap()),
            Err(ForgeError::OutsideRoot)
        ));
    }

    #[test]
    fn valid_missing_nested_paths_and_in_root_symlinks_resolve() {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::new(dir.path());
        let canonical_root = hadron_lattice::sys::paths::canonicalize(dir.path()).unwrap();

        assert_eq!(
            resolve_jailed_path_for_write(&root, "a/b/c/mod.rs").unwrap(),
            canonical_root.join("a").join("b").join("c").join("mod.rs")
        );

        #[cfg(unix)]
        {
            let real_sub = dir.path().join("real_sub");
            std::fs::create_dir_all(&real_sub).unwrap();
            std::os::unix::fs::symlink(&real_sub, dir.path().join("alias_sub")).unwrap();
            let resolved = resolve_jailed_path_for_write(&root, "alias_sub/deep/new.rs").unwrap();
            assert_eq!(
                resolved,
                canonical_root.join("real_sub").join("deep").join("new.rs")
            );
        }
    }

    #[test]
    fn a_read_inside_an_allowed_external_root_resolves() {
        let (_inside, outside, root) = root_with_external(ExternalAccess::ReadOnly);
        std::fs::write(outside.path().join("note.md"), "hi").unwrap();
        let target = outside.path().join("note.md");
        let resolved = resolve_jailed_path(&root, target.to_str().unwrap());
        assert!(resolved.is_ok(), "expected Ok, got {resolved:?}");
    }

    #[test]
    fn a_read_only_external_root_refuses_a_write() {
        let (_inside, outside, root) = root_with_external(ExternalAccess::ReadOnly);
        std::fs::write(outside.path().join("note.md"), "hi").unwrap();
        let target = outside.path().join("note.md");
        assert!(matches!(
            resolve_jailed_path_for_write(&root, target.to_str().unwrap()),
            Err(ForgeError::OutsideRoot)
        ));
    }

    #[test]
    fn a_writable_external_root_accepts_a_write() {
        let (_inside, outside, root) = root_with_external(ExternalAccess::ReadWrite);
        let target = outside.path().join("new.md");
        let resolved = resolve_jailed_path_for_write(&root, target.to_str().unwrap());
        assert!(resolved.is_ok(), "expected Ok, got {resolved:?}");
    }

    #[test]
    fn a_traversal_out_of_an_allowed_external_root_is_refused() {
        let (_inside, outside, root) = root_with_external(ExternalAccess::ReadWrite);
        // `<outside>/../` climbs above the allowed root; canonicalisation must catch it.
        let target = outside.path().join("..").join("escaped.md");
        assert!(matches!(
            resolve_jailed_path(&root, target.to_str().unwrap()),
            Err(ForgeError::OutsideRoot)
        ));
    }

    #[cfg(unix)]
    #[test]
    fn a_symlink_out_of_an_allowed_external_root_is_refused() {
        let (_inside, outside, root) = root_with_external(ExternalAccess::ReadWrite);
        let elsewhere = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(elsewhere.path(), outside.path().join("link")).unwrap();
        let target = outside.path().join("link").join("deep").join("out.rs");
        assert!(matches!(
            resolve_jailed_path(&root, target.to_str().unwrap()),
            Err(ForgeError::OutsideRoot)
        ));
    }

    #[test]
    fn an_external_root_that_does_not_exist_is_refused_at_construction() {
        let missing = std::path::Path::new("/nonexistent-hadron-external-root");
        assert!(ExternalRoot::new(missing, ExternalAccess::ReadOnly).is_err());
    }

    #[test]
    fn cas_rejects_stale_then_applies_fresh() {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::new(dir.path());
        std::fs::write(dir.path().join("c.toml"), "a = 1\n").unwrap();
        assert!(matches!(
            write_file_cas(&root, "c.toml", "a = 2\n", Some("000000")),
            Err(ForgeError::Rejected(_))
        ));
        let cur = short_hash(&std::fs::read_to_string(dir.path().join("c.toml")).unwrap());
        assert!(write_file_cas(&root, "c.toml", "a = 2\n", Some(&cur)).is_ok());
    }

    #[test]
    fn write_and_delete_cas_accept_short_and_full_hash_and_reject_empty_or_partial() {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::new(dir.path());
        let initial = "key = 1\n";
        std::fs::write(dir.path().join("d.toml"), initial).unwrap();

        let short = short_hash(initial);
        let full = blake3::hash(initial.as_bytes()).to_hex().to_string();

        // Reject empty, partial, and mismatched hashes on write_file_cas.
        for bad in ["", &short[..4], &full[..12], "deadbeef"] {
            assert!(
                matches!(
                    write_file_cas(&root, "d.toml", "key = 2\n", Some(bad)),
                    Err(ForgeError::Rejected(_))
                ),
                "write_file_cas must reject bad hash {bad:?}"
            );
        }

        // Accept full 64-hex digest on write_file_cas.
        assert!(write_file_cas(&root, "d.toml", "key = 2\n", Some(&full)).is_ok());

        // Accept 8-hex short_hash on write_file_cas.
        let short2 = short_hash("key = 2\n");
        assert!(write_file_cas(&root, "d.toml", "key = 3\n", Some(&short2)).is_ok());

        // Reject empty, partial, and mismatched hashes on delete_file_cas.
        let full3 = blake3::hash(b"key = 3\n").to_hex().to_string();
        for bad in ["", &full3[..4], &full3[..12], "deadbeef"] {
            assert!(
                matches!(
                    delete_file_cas(&root, "d.toml", Some(bad)),
                    Err(ForgeError::Rejected(_))
                ),
                "delete_file_cas must reject bad hash {bad:?}"
            );
            assert!(dir.path().join("d.toml").exists());
        }

        // Accept full 64-hex digest on delete_file_cas.
        assert!(delete_file_cas(&root, "d.toml", Some(&full3)).is_ok());
        assert!(!dir.path().join("d.toml").exists());
    }

    #[test]
    fn create_refuses_existing() {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::new(dir.path());
        std::fs::write(dir.path().join("x.md"), "hi").unwrap();
        assert!(matches!(
            create_file(&root, "x.md", "other"),
            Err(ForgeError::Rejected(_))
        ));
    }

    #[test]
    fn delete_file_cas_and_read_blocks_work() {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::new(dir.path());
        create_file(&root, "test.py", "def foo(): pass\n").unwrap();

        let rep = read_blocks(&root, "test.py").unwrap();
        assert!(rep.blocks.contains("fn foo"));

        let cur_hash = short_hash("def foo(): pass\n");
        assert!(matches!(
            delete_file_cas(&root, "test.py", Some("wrong_hash")),
            Err(ForgeError::Rejected(_))
        ));
        assert!(delete_file_cas(&root, "test.py", Some(&cur_hash)).is_ok());
        assert!(!dir.path().join("test.py").exists());
    }

    #[test]
    fn concurrent_atomic_writes_do_not_collide_on_temp_paths() {
        let dir = tempfile::tempdir().unwrap();
        let root = std::sync::Arc::new(Root::new(dir.path()));
        let handles: Vec<_> = (0..8)
            .map(|i| {
                let root = std::sync::Arc::clone(&root);
                std::thread::spawn(move || {
                    for iter in 0..16 {
                        let name = format!("worker_{i}.txt");
                        let body = format!("worker {i} iter {iter}\n");
                        write_file_cas(&root, &name, &body, None).unwrap();
                    }
                })
            })
            .collect();
        for h in handles {
            h.join().unwrap();
        }
        for i in 0..8 {
            let content = std::fs::read_to_string(dir.path().join(format!("worker_{i}.txt"))).unwrap();
            assert_eq!(content, format!("worker {i} iter 15\n"));
        }
        let leftover_tmps: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().contains(".tmp"))
            .collect();
        assert!(leftover_tmps.is_empty(), "stray temp files left behind: {leftover_tmps:?}");
    }

    #[test]
    fn read_bounded_text_rejects_oversized_and_preserves_not_found() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("big.txt");
        std::fs::write(&path, "0123456789").unwrap();

        assert_eq!(read_bounded_text(&path, 10).unwrap(), "0123456789");
        assert!(matches!(
            read_bounded_text(&path, 9),
            Err(ForgeError::Rejected(msg)) if msg.contains("exceeds 9 byte limit")
        ));
        assert_eq!(
            read_bounded_text(&dir.path().join("missing.txt"), 10).unwrap_err(),
            ForgeError::NotFound
        );
    }

    #[test]
    fn replace_in_file_handles_cas_ambiguity_replace_all_and_empty() {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::new(dir.path());
        let file = dir.path().join("sample.rs");
        let original = "fn demo() {\n    let x = 1;\n    let y = 1;\n}\n";
        std::fs::write(&file, original).unwrap();
        let orig_short = short_hash(original);
        let orig_full = blake3::hash(original.as_bytes()).to_hex().to_string();

        // Empty old_text rejected
        assert!(matches!(
            replace_in_file(&root, "sample.rs", "", "z", None, false),
            Err(ForgeError::Rejected(msg)) if msg.contains("empty")
        ));

        // Not-found rejected
        assert!(matches!(
            replace_in_file(&root, "sample.rs", "missing_needle", "z", None, false),
            Err(ForgeError::Rejected(msg)) if msg.contains("not found")
        ));

        // Ambiguous match rejected when replace_all == false
        assert!(matches!(
            replace_in_file(&root, "sample.rs", "= 1;", "= 2;", None, false),
            Err(ForgeError::Rejected(msg)) if msg.contains("ambiguous")
        ));
        assert_eq!(std::fs::read_to_string(&file).unwrap(), original);

        // Stale CAS digest rejected
        assert!(matches!(
            replace_in_file(&root, "sample.rs", "let x = 1;", "let x = 2;", Some("deadbeef"), false),
            Err(ForgeError::Rejected(msg)) if msg.contains("stale file digest")
        ));
        assert_eq!(std::fs::read_to_string(&file).unwrap(), original);

        // Unique match with valid 8-hex digest succeeds
        let rep = replace_in_file(&root, "sample.rs", "let x = 1;", "let x = 2;", Some(&orig_short), false).unwrap();
        assert_eq!(rep.replacements, 1);
        let after_first = std::fs::read_to_string(&file).unwrap();
        assert!(after_first.contains("let x = 2;"));
        assert!(after_first.contains("let y = 1;"));
        assert_eq!(rep.digest, short_hash(&after_first));
        assert_eq!(rep.full_digest, blake3::hash(after_first.as_bytes()).to_hex().as_str());
        assert_ne!(orig_full, rep.full_digest);

        // Full 64-hex digest + replace_all replaces all matches
        let rep_all = replace_in_file(&root, "sample.rs", "let ", "let mut ", Some(&rep.full_digest), true).unwrap();
        assert_eq!(rep_all.replacements, 2);
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            "fn demo() {\n    let mut x = 2;\n    let mut y = 1;\n}\n"
        );
    }

    #[cfg(unix)]
    #[test]
    fn replace_in_file_rejects_escape_and_symlink_escape() {
        let dir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let secret = outside.path().join("secret.txt");
        std::fs::write(&secret, "top-secret").unwrap();
        std::os::unix::fs::symlink(outside.path(), dir.path().join("ext")).unwrap();

        let root = Root::new(dir.path());
        assert!(matches!(
            replace_in_file(&root, "../secret.txt", "top-secret", "pwned", Some("00000000"), false),
            Err(ForgeError::OutsideRoot)
        ));
        assert!(matches!(
            replace_in_file(&root, "ext/secret.txt", "top-secret", "pwned", Some("00000000"), false),
            Err(ForgeError::OutsideRoot)
        ));
        assert_eq!(std::fs::read_to_string(&secret).unwrap(), "top-secret");
    }
}
