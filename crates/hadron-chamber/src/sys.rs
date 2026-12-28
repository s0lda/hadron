use std::path::Path;
use std::process::Command;
#[cfg(windows)]
use hadron_lattice::term::{self, Source};

/// Lists the files in the workspace *as they are on disk*, honouring `.gitignore`.
///
/// `git ls-files` alone lists the **index**, which is not what a file tree means:
/// a file deleted from the working tree is still in the index (so it would keep
/// showing), and a new untracked file is not in it at all (so it would never
/// appear). `--cached --others --exclude-standard` unions tracked and untracked,
/// and the `exists()` filter drops anything that is only in the index.
/// Each returned entry is `(path, is_ignored)`. Non-ignored (tracked or untracked)
/// files are listed individually; gitignored entries are unioned in with `--directory`
fn is_heavy_ignored_dir(rel_path: &str) -> bool {
    for c in rel_path.split('/') {
        match c {
            "target" | "node_modules" | ".git" | "trees" | "reaped" | "sessions"
            | "update" | "venv" | ".venv" | "dist" | "build" | "incremental"
            | "cache" | "live" | "prompt-cost" | "quota" | "steer" | "archive"
            | "ledgers" | "gpui-component" | "__pycache__" => return true,
            _ => {}
        }
    }
    false
}

const GIT_LIST_DEADLINE: std::time::Duration = std::time::Duration::from_secs(15);

fn run_git_list_bounded(mut cmd: Command, label: &str) -> Option<String> {
    cmd.stdin(std::process::Stdio::null());
    let out = hadron_forge::exec::run_bounded(cmd, GIT_LIST_DEADLINE, label).ok()?;
    if out.timed_out || !out.success() {
        return None;
    }
    Some(hadron_lattice::wsl::strip_wsl_noise(&String::from_utf8_lossy(&out.stdout)))
}

/// Ignored entries, with wholly-ignored heavy directories collapsed to a single entry.
/// Non-heavy gitignored directories (e.g. `.hadron/docs/plans/`, `.hadron/nucleus/`, `assets/screenshots/`)
/// are automatically expanded without 9P stat storms by running a single `git ls-files` pass
/// filtered by `!is_heavy_ignored_dir(line)` (synthesizing intermediate directory entries with trailing `/`).
pub fn list_workspace_files(
    repo_root: &Path,
    expanded_dirs: &std::collections::HashSet<String>,
) -> Vec<(String, bool)> {
    let mut files: Vec<(String, bool)> = Vec::new();
    let _is_wsl = hadron_lattice::wsl::is_wsl_unc_path(repo_root);

    // Files tracked in the index that have been deleted from the working tree.
    // Querying git once avoids a per-file `stat` across 600+ files over WSL 9P.
    let mut deleted_cmd = hadron_lattice::wsl::git_command(repo_root);
    deleted_cmd.args(["ls-files", "--deleted"]);
    let deleted: std::collections::HashSet<String> = run_git_list_bounded(
        deleted_cmd,
        "git ls-files --deleted",
    )
    .map(|cleaned| cleaned.lines().map(|s| s.to_string()).collect())
    .unwrap_or_default();

    // Tracked ∪ untracked, minus ignored — the real, editable files.
    let mut tracked_cmd = hadron_lattice::wsl::git_command(repo_root);
    tracked_cmd.args([
        "ls-files",
        "--cached",
        "--others",
        "--exclude-standard",
        "--deduplicate",
    ]);
    if let Some(cleaned) = run_git_list_bounded(tracked_cmd, "git ls-files --cached") {
        for line in cleaned.lines() {
            if !line.is_empty() && !deleted.contains(line) {
                files.push((line.to_string(), false));
            }
        }
    }

    // Ignored directory-level entries (collapsed heavy directories and top-level ignored entries)
    let mut ignored_dirs_to_expand = Vec::new();
    let mut non_heavy_ignored_roots = Vec::new();
    let mut ignored_cmd = hadron_lattice::wsl::git_command(repo_root);
    ignored_cmd.args([
        "ls-files",
        "--others",
        "--ignored",
        "--exclude-standard",
        "--directory",
        "--deduplicate",
    ]);
    if let Some(cleaned) = run_git_list_bounded(ignored_cmd, "git ls-files --ignored --directory") {
        for line in cleaned.lines() {
            let bare = line.trim_end_matches('/');
            if !bare.is_empty() && !line.starts_with(".git/") {
                files.push((line.to_string(), true));
                if line.ends_with('/') {
                    let path_str = bare.to_string();
                    if !is_heavy_ignored_dir(&path_str) {
                        non_heavy_ignored_roots.push(path_str.clone());
                    }
                    if expanded_dirs.contains(&path_str) {
                        ignored_dirs_to_expand.push(path_str);
                    }
                }
            }
        }
    }

    // Single pass to discover gitignored files/folders inside non-heavy ignored directories without 9P stat storms
    if !non_heavy_ignored_roots.is_empty() {
        for root in &non_heavy_ignored_roots {
            if let Ok(entries) = std::fs::read_dir(repo_root.join(root)) {
                for entry in entries.flatten() {
                    let name = entry.file_name().to_string_lossy().into_owned();
                    if name == ".git" {
                        continue;
                    }
                    let is_dir = entry.file_type().map(|t| t.is_dir()).unwrap_or(false);
                    let entry_path = if is_dir {
                        format!("{root}/{name}/")
                    } else {
                        format!("{root}/{name}")
                    };
                    files.push((entry_path, true));
                }
            }
        }

        let mut cmd = hadron_lattice::wsl::git_command(repo_root);
        cmd.args([
            "ls-files",
            "--others",
            "--ignored",
            "--exclude-standard",
            "--deduplicate",
            "--",
        ]);
        for root in &non_heavy_ignored_roots {
            cmd.arg(root);
        }
        cmd.args([
            ":(exclude).hadron/trees",
            ":(exclude).hadron/reaped",
            ":(exclude).hadron/sessions",
            ":(exclude).hadron/update",
            ":(exclude).hadron/live",
            ":(exclude).hadron/prompt-cost",
            ":(exclude).hadron/quota",
            ":(exclude).hadron/steer",
            ":(exclude).hadron/archive",
            ":(exclude).hadron/ledgers",
        ]);
        if let Some(cleaned) = run_git_list_bounded(cmd, "git ls-files --ignored roots") {
            for line in cleaned.lines() {
                if line.is_empty() || line.starts_with(".git/") {
                    continue;
                }
                if is_heavy_ignored_dir(line) {
                    let parts: Vec<&str> = line.split('/').collect();
                    let mut running = String::new();
                    for part in parts {
                        running.push_str(part);
                        running.push('/');
                        if is_heavy_ignored_dir(part) {
                            files.push((running, true));
                            break;
                        }
                    }
                    continue;
                }
                files.push((line.to_string(), true));
                // Synthesize intermediate ignored directory entries with trailing '/' so both folders and files autocomplete
                let parts: Vec<&str> = line.split('/').collect();
                if parts.len() > 1 {
                    let mut running = String::new();
                    for part in &parts[..parts.len() - 1] {
                        if !part.is_empty() {
                            running.push_str(part);
                            running.push('/');
                            files.push((running.clone(), true));
                        }
                    }
                }
            }
        }
    }

    // Expand explicitly expanded heavy directories (if any)
    let mut i = 0;
    while i < ignored_dirs_to_expand.len() {
        let dir_rel = ignored_dirs_to_expand[i].clone();
        let dir_abs = repo_root.join(&dir_rel);
        if let Ok(entries) = std::fs::read_dir(dir_abs) {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                if name == ".git" {
                    continue;
                }
                let child_rel = format!("{dir_rel}/{name}");
                let is_dir = entry.file_type().map(|t| t.is_dir()).unwrap_or(false);
                let entry_path = if is_dir {
                    format!("{child_rel}/")
                } else {
                    child_rel.clone()
                };
                files.push((entry_path, true));
                if is_dir && expanded_dirs.contains(&child_rel) {
                    ignored_dirs_to_expand.push(child_rel);
                }
            }
        }
        i += 1;
    }

    files.sort_by(|a, b| a.0.cmp(&b.0));
    files.dedup_by(|a, b| a.0 == b.0);
    files
}

/// One node of the File Tree the right-rail renders. Built by folding the flat
/// `(path, is_ignored)` list from [`list_workspace_files`] into a nested tree via
/// [`FileTreeNode::insert`]. Pure data (no gpui) so the tree-building logic is unit
/// testable; the chamber's `render_node` walks it to paint rows.
#[derive(Default, Debug)]
pub struct FileTreeNode {
    pub children: std::collections::BTreeMap<String, FileTreeNode>,
    pub is_file: bool,
    pub is_ignored: bool,
    /// The node's path from the tree root (e.g. `"src/app/render.rs"`). Set on
    /// EVERY node, interior folders included — an empty `full_path` on a folder
    /// made every folder row share the gpui id `tree-row-`, colliding so the
    /// expand click mis-routed (folders "wouldn't open") and folder context menus
    /// pointed at an empty path.
    pub full_path: String,
}

impl FileTreeNode {
    /// `is_dir_leaf` marks a path that is itself a directory (a collapsed
    /// gitignored dir, kept with a trailing `/` by [`list_workspace_files`]) — its
    /// last component is a folder, not a file. Interior directories start
    /// un-ignored; [`FileTreeNode::resolve_ignores`] computes their flag from their
    /// children afterwards.
    pub fn insert(&mut self, path: &str, is_ignored: bool, is_dir_leaf: bool) {
        let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
        if parts.is_empty() {
            return;
        }
        let mut current = self;
        let mut running = String::new();
        for (i, part) in parts.iter().enumerate() {
            let last = i == parts.len() - 1;
            let is_file = last && !is_dir_leaf;
            if running.is_empty() {
                running = part.to_string();
            } else {
                running = format!("{running}/{part}");
            }
            current = current.children.entry(part.to_string()).or_default();
            // EVERY node gets its running path — not just the leaf (see `full_path`).
            if current.full_path.is_empty() {
                current.full_path = running.clone();
            }
            if last {
                current.is_file = is_file;
                current.is_ignored = is_ignored;
            }
        }
    }

    /// Bottom-up: a file/collapsed-dir keeps its own flag; a directory with
    /// children is ignored only when **every** child is. Returns this node's
    /// resolved ignored state so the parent can fold it in.
    pub fn resolve_ignores(&mut self) -> bool {
        if self.is_file || self.children.is_empty() {
            return self.is_ignored;
        }
        let mut all_ignored = true;
        for child in self.children.values_mut() {
            if !child.resolve_ignores() {
                all_ignored = false;
            }
        }
        self.is_ignored = all_ignored;
        all_ignored
    }
}

/// Children of a node, folders first then files, each group name-sorted — the
/// order the File Tree paints rows in.
pub fn sorted_children(node: &FileTreeNode) -> Vec<(&String, &FileTreeNode)> {
    let mut children: Vec<(&String, &FileTreeNode)> = node.children.iter().collect();
    children.sort_by(|(a_name, a), (b_name, b)| match (a.is_file, b.is_file) {
        (false, true) => std::cmp::Ordering::Less,
        (true, false) => std::cmp::Ordering::Greater,
        _ => a_name.cmp(b_name),
    });
    children
}

/// Maximum bytes read inline for a File Tree text preview (`512 KiB`) so huge logs/files
/// never stall GPUI layout or markdown highlighting.
pub const MAX_TEXT_PREVIEW_BYTES: usize = 512 * 1024;

/// Maximum header bytes inspected to sniff raster image formats (covers PNG/GIF/WebP headers
/// and JPEG EXIF/ICC segments ahead of SOF markers).
const IMAGE_SNIFF_BYTES: usize = 64 * 1024;

/// Typed payload for an open workspace file in the File Tree inspector pane.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceFilePreview {
    /// Workspace-relative normalized path (forward slashes, no leading slash).
    pub rel_path: String,
    /// Resolved preview variant (UTF-8 text, native raster image, or generic binary).
    pub kind: WorkspaceFilePreviewKind,
}

/// Discriminated preview variant for [`WorkspaceFilePreview`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorkspaceFilePreviewKind {
    /// UTF-8 text or source code (capped at [`MAX_TEXT_PREVIEW_BYTES`] on a char boundary).
    Text {
        content: String,
        byte_len: u64,
        line_count: usize,
        truncated: bool,
    },
    /// Raster image natively displayable via `gpui::img` (PNG, GIF, JPEG, WebP, BMP, ICO).
    Image {
        abs_path: std::path::PathBuf,
        byte_len: u64,
        dimensions: Option<(u32, u32)>,
        format_label: &'static str,
    },
    /// Non-text, non-image binary file rendered as a metadata summary card.
    Binary {
        abs_path: std::path::PathBuf,
        byte_len: u64,
        ext_label: String,
    },
}

impl WorkspaceFilePreview {
    /// Absolute path for external launch / editor actions.
    pub fn abs_path(&self, repo_root: &Path) -> std::path::PathBuf {
        match &self.kind {
            WorkspaceFilePreviewKind::Image { abs_path, .. }
            | WorkspaceFilePreviewKind::Binary { abs_path, .. } => abs_path.clone(),
            WorkspaceFilePreviewKind::Text { .. } => repo_root.join(&self.rel_path),
        }
    }

    /// Update stored relative and absolute paths when `old_rel` (or an ancestor folder) is renamed
    /// to `new_rel`. Returns `true` if this preview matched and was updated.
    pub fn rebind_renamed_path(
        &mut self,
        old_rel: &str,
        new_rel: &str,
        repo_root: &Path,
    ) -> bool {
        let updated_rel = if self.rel_path == old_rel {
            new_rel.to_string()
        } else if let Some(rest) = self.rel_path.strip_prefix(&format!("{old_rel}/")) {
            format!("{new_rel}/{rest}")
        } else {
            return false;
        };
        self.rel_path = updated_rel.clone();
        match &mut self.kind {
            WorkspaceFilePreviewKind::Image { abs_path, .. }
            | WorkspaceFilePreviewKind::Binary { abs_path, .. } => {
                *abs_path = repo_root.join(&updated_rel);
            }
            WorkspaceFilePreviewKind::Text { .. } => {}
        }
        true
    }
}

/// Resolve `file_path` strictly inside `repo_root`, rejecting directory targets and any
/// traversal or symlink escape outside `repo_root`.
fn resolve_jailed_workspace_file(repo_root: &Path, file_path: &str) -> Option<std::path::PathBuf> {
    let clean_rel = file_path.trim_start_matches(['/', '\\']);
    if clean_rel.is_empty() {
        return None;
    }
    let full_path = repo_root.join(clean_rel);
    if let (Ok(canon_root), Ok(canon_full)) = (repo_root.canonicalize(), full_path.canonicalize()) {
        let norm_root = hadron_lattice::sys::paths::strip_unc_prefix(&canon_root.to_string_lossy());
        let norm_full = hadron_lattice::sys::paths::strip_unc_prefix(&canon_full.to_string_lossy());
        if Path::new(&norm_full).starts_with(Path::new(&norm_root)) && canon_full.is_file() {
            return Some(canon_full);
        }
        return None;
    }
    if clean_rel.split(['/', '\\']).any(|c| c == "..") {
        return None;
    }
    if full_path.is_file() {
        let norm_root = hadron_lattice::sys::paths::strip_unc_prefix(&repo_root.to_string_lossy());
        let norm_full = hadron_lattice::sys::paths::strip_unc_prefix(&full_path.to_string_lossy());
        if Path::new(&norm_full).starts_with(Path::new(&norm_root)) {
            return Some(full_path);
        }
    }
    None
}

/// Detect supported raster image magic headers for inline GPUI image previews.
pub fn detect_raster_image_format_label(ext: &str, head: &[u8]) -> Option<&'static str> {
    if head.len() >= 8 && &head[0..8] == b"\x89PNG\r\n\x1a\n" {
        return Some("PNG");
    }
    if head.len() >= 6 && (&head[0..6] == b"GIF87a" || &head[0..6] == b"GIF89a") {
        return Some("GIF");
    }
    if head.len() >= 3 && head[0] == 0xFF && head[1] == 0xD8 && head[2] == 0xFF {
        return Some("JPEG");
    }
    if head.len() >= 12 && &head[0..4] == b"RIFF" && &head[8..12] == b"WEBP" {
        return Some("WebP");
    }
    let lower_ext = ext.to_ascii_lowercase();
    if lower_ext == "bmp" && head.len() >= 2 && &head[0..2] == b"BM" {
        return Some("BMP");
    }
    if lower_ext == "ico" && head.len() >= 4 && head[0..4] == [0x00, 0x00, 0x01, 0x00] {
        return Some("ICO");
    }
    None
}

/// Hard ceiling on a single workspace text file read into memory by Chamber (`8 MiB`).
pub const MAX_WORKSPACE_FILE_BYTES: usize = 8 * 1024 * 1024;

/// Reads the contents of a workspace file, bounded to [`MAX_WORKSPACE_FILE_BYTES`].
pub fn read_workspace_file(repo_root: &Path, file_path: &str) -> Option<String> {
    read_workspace_file_bounded(repo_root, file_path, MAX_WORKSPACE_FILE_BYTES)
}

fn read_workspace_file_bounded(
    repo_root: &Path,
    file_path: &str,
    max_bytes: usize,
) -> Option<String> {
    let jailed = resolve_jailed_workspace_file(repo_root, file_path)?;
    hadron_lattice::json_store::read_bounded_utf8(&jailed, max_bytes).ok()
}

/// Classify and load a workspace file preview strictly inside `repo_root` with bounded reads.
///
/// - Raster images (PNG, GIF, JPEG, WebP, BMP, ICO) return [`WorkspaceFilePreviewKind::Image`]
///   with probed dimensions via [`crate::mermaid::plugin::probe_image_dimensions_from_bytes`].
/// - UTF-8 text files return [`WorkspaceFilePreviewKind::Text`] capped at
///   [`MAX_TEXT_PREVIEW_BYTES`] on a valid UTF-8 char boundary.
/// - All other binary files return [`WorkspaceFilePreviewKind::Binary`] without failing.
#[cfg(feature = "gui")]
pub fn load_workspace_file_preview(
    repo_root: &Path,
    file_path: &str,
) -> Option<WorkspaceFilePreview> {
    use std::io::Read;

    let clean_rel = file_path
        .trim_start_matches(['/', '\\'])
        .replace('\\', "/");
    let abs_path = resolve_jailed_workspace_file(repo_root, &clean_rel)?;
    let byte_len = std::fs::metadata(&abs_path).ok()?.len();
    let ext = Path::new(&clean_rel)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("");

    let mut file = std::fs::File::open(&abs_path).ok()?;
    let mut head = Vec::new();
    file.by_ref()
        .take(IMAGE_SNIFF_BYTES as u64)
        .read_to_end(&mut head)
        .ok()?;

    if let Some(format_label) = detect_raster_image_format_label(ext, &head) {
        let dimensions = crate::mermaid::plugin::probe_image_dimensions_from_bytes(&head);
        return Some(WorkspaceFilePreview {
            rel_path: clean_rel,
            kind: WorkspaceFilePreviewKind::Image {
                abs_path,
                byte_len,
                dimensions,
                format_label,
            },
        });
    }

    let ext_label = if ext.is_empty() {
        "Binary".to_string()
    } else {
        ext.to_ascii_uppercase()
    };

    if head.contains(&0) {
        return Some(WorkspaceFilePreview {
            rel_path: clean_rel,
            kind: WorkspaceFilePreviewKind::Binary {
                abs_path,
                byte_len,
                ext_label,
            },
        });
    }

    let mut buf = head;
    let remaining = MAX_TEXT_PREVIEW_BYTES.saturating_sub(buf.len());
    if remaining > 0 {
        file.take(remaining as u64).read_to_end(&mut buf).ok()?;
    }

    if buf.contains(&0) {
        return Some(WorkspaceFilePreview {
            rel_path: clean_rel,
            kind: WorkspaceFilePreviewKind::Binary {
                abs_path,
                byte_len,
                ext_label,
            },
        });
    }

    let truncated = byte_len > buf.len() as u64;
    let text_str = match std::str::from_utf8(&buf) {
        Ok(s) => s,
        Err(err) if truncated && err.error_len().is_none() => {
            // Bounded read ended mid-character; slice cleanly at the last valid char boundary.
            std::str::from_utf8(&buf[..err.valid_up_to()]).ok()?
        }
        Err(_) => {
            return Some(WorkspaceFilePreview {
                rel_path: clean_rel,
                kind: WorkspaceFilePreviewKind::Binary {
                    abs_path,
                    byte_len,
                    ext_label,
                },
            });
        }
    };

    let content = text_str.to_string();
    let line_count = if content.is_empty() {
        0
    } else {
        content.lines().count()
    };

    Some(WorkspaceFilePreview {
        rel_path: clean_rel,
        kind: WorkspaceFilePreviewKind::Text {
            content,
            byte_len,
            line_count,
            truncated,
        },
    })
}

/// Validate a workspace-relative path and return its resolved `PathBuf` inside `repo_root`.
/// Rejects empty paths, absolute paths, `..` traversal components, and `.git` mutations.
pub fn validate_workspace_rel_path(
    repo_root: &Path,
    rel_path: &str,
) -> Result<std::path::PathBuf, String> {
    let trimmed = rel_path.trim().trim_matches(['/', '\\']);
    if trimmed.is_empty() {
        return Err("Path cannot be empty.".to_string());
    }
    let normalized = trimmed.replace('\\', "/");
    for comp in normalized.split('/') {
        if comp.is_empty() || comp == "." || comp == ".." {
            return Err(format!("Invalid path segment '{comp}' in '{rel_path}'."));
        }
    }
    if normalized == ".git" || normalized.starts_with(".git/") {
        return Err("Modifying '.git' is not permitted.".to_string());
    }
    let target = repo_root.join(&normalized);
    if let (Ok(canon_root), Some(parent)) = (repo_root.canonicalize(), target.parent()) {
        if let Ok(canon_parent) = parent.canonicalize() {
            let norm_root =
                hadron_lattice::sys::paths::strip_unc_prefix(&canon_root.to_string_lossy());
            let norm_parent =
                hadron_lattice::sys::paths::strip_unc_prefix(&canon_parent.to_string_lossy());
            if !Path::new(&norm_parent).starts_with(Path::new(&norm_root)) {
                return Err("Target path escapes workspace root.".to_string());
            }
        }
    }
    Ok(target)
}

/// Create a new empty file at `rel_path` inside `repo_root` (creating parent dirs if needed).
/// Fails if the target already exists.
pub fn create_workspace_file(
    repo_root: &Path,
    rel_path: &str,
) -> Result<std::path::PathBuf, String> {
    let target = validate_workspace_rel_path(repo_root, rel_path)?;
    if target.exists() {
        return Err(format!("'{}' already exists.", rel_path.trim()));
    }
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("Failed to create parent dir: {e}"))?;
    }
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&target)
        .map_err(|e| format!("Failed to create file: {e}"))?;
    Ok(target)
}

/// Create a new directory at `rel_path` inside `repo_root`.
pub fn create_workspace_dir(
    repo_root: &Path,
    rel_path: &str,
) -> Result<std::path::PathBuf, String> {
    let target = validate_workspace_rel_path(repo_root, rel_path)?;
    if target.exists() {
        return Err(format!("'{}' already exists.", rel_path.trim()));
    }
    std::fs::create_dir_all(&target).map_err(|e| format!("Failed to create folder: {e}"))?;
    Ok(target)
}

/// Rename or move a workspace file or directory from `from_rel` to `to_rel`.
pub fn rename_workspace_item(
    repo_root: &Path,
    from_rel: &str,
    to_rel: &str,
) -> Result<std::path::PathBuf, String> {
    let src = validate_workspace_rel_path(repo_root, from_rel)?;
    let dst = validate_workspace_rel_path(repo_root, to_rel)?;
    if !src.exists() {
        return Err(format!("Source '{}' does not exist.", from_rel.trim()));
    }
    if dst.exists() {
        return Err(format!("Destination '{}' already exists.", to_rel.trim()));
    }
    if let Some(parent) = dst.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("Failed to create parent dir: {e}"))?;
    }
    std::fs::rename(&src, &dst).map_err(|e| format!("Failed to rename item: {e}"))?;
    Ok(dst)
}

/// Delete a workspace file or directory at `rel_path`.
pub fn delete_workspace_item(repo_root: &Path, rel_path: &str) -> Result<(), String> {
    let target = validate_workspace_rel_path(repo_root, rel_path)?;
    if !target.exists() {
        return Err(format!("'{}' does not exist.", rel_path.trim()));
    }
    if target.is_dir() {
        std::fs::remove_dir_all(&target).map_err(|e| format!("Failed to delete folder: {e}"))
    } else {
        std::fs::remove_file(&target).map_err(|e| format!("Failed to delete file: {e}"))
    }
}

fn copy_dir_recursive(src: &Path, dst: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dst).map_err(|e| format!("Failed to create folder: {e}"))?;
    let entries = std::fs::read_dir(src).map_err(|e| format!("Failed to read folder: {e}"))?;
    for entry in entries {
        let entry = entry.map_err(|e| e.to_string())?;
        let ty = entry.file_type().map_err(|e| e.to_string())?;
        let dest_child = dst.join(entry.file_name());
        if ty.is_dir() {
            copy_dir_recursive(&entry.path(), &dest_child)?;
        } else {
            std::fs::copy(entry.path(), &dest_child)
                .map_err(|e| format!("Failed to copy file: {e}"))?;
        }
    }
    Ok(())
}

fn next_available_copy_name(parent: &Path, file_name: &str, is_dir: bool) -> String {
    let candidate = parent.join(file_name);
    if !candidate.exists() {
        return file_name.to_string();
    }
    let (stem, ext) = if is_dir {
        (file_name, "")
    } else if let Some((s, e)) = file_name.rsplit_once('.') {
        if s.is_empty() {
            (file_name, "")
        } else {
            (s, e)
        }
    } else {
        (file_name, "")
    };
    for n in 1u32.. {
        let suffix = if n == 1 {
            "copy".to_string()
        } else {
            format!("copy-{n}")
        };
        let name = if ext.is_empty() {
            format!("{stem}-{suffix}")
        } else {
            format!("{stem}-{suffix}.{ext}")
        };
        if !parent.join(&name).exists() {
            return name;
        }
    }
    unreachable!()
}

/// Copy or move (`is_cut = true`) `src_rel` into `dest_dir_rel` (empty string means workspace root).
/// Returns the new workspace-relative path.
pub fn copy_or_move_workspace_item(
    repo_root: &Path,
    src_rel: &str,
    dest_dir_rel: &str,
    is_cut: bool,
) -> Result<String, String> {
    let src = validate_workspace_rel_path(repo_root, src_rel)?;
    if !src.exists() {
        return Err(format!("Source '{}' does not exist.", src_rel.trim()));
    }
    let dest_dir = if dest_dir_rel.trim().trim_matches(['/', '\\']).is_empty() {
        repo_root.to_path_buf()
    } else {
        let d = validate_workspace_rel_path(repo_root, dest_dir_rel)?;
        if d.is_file() {
            d.parent().unwrap_or(repo_root).to_path_buf()
        } else {
            d
        }
    };
    let file_name = src
        .file_name()
        .and_then(|f| f.to_str())
        .ok_or_else(|| "Invalid source filename.".to_string())?;
    let is_dir = src.is_dir();

    if is_cut {
        let dst = dest_dir.join(file_name);
        if dst == src {
            return Ok(src_rel.trim().trim_matches('/').to_string());
        }
        if dst.exists() {
            return Err(format!("Destination '{}' already exists.", file_name));
        }
        std::fs::rename(&src, &dst).map_err(|e| format!("Failed to move item: {e}"))?;
        let rel = dst
            .strip_prefix(repo_root)
            .map(|p| p.to_string_lossy().replace('\\', "/"))
            .unwrap_or_else(|_| file_name.to_string());
        return Ok(rel);
    }

    let target_name = next_available_copy_name(&dest_dir, file_name, is_dir);
    let dst = dest_dir.join(&target_name);
    if is_dir {
        if dst.starts_with(&src) {
            return Err("Cannot copy a folder into itself.".to_string());
        }
        copy_dir_recursive(&src, &dst)?;
    } else {
        std::fs::copy(&src, &dst).map_err(|e| format!("Failed to copy file: {e}"))?;
    }
    let rel = dst
        .strip_prefix(repo_root)
        .map(|p| p.to_string_lossy().replace('\\', "/"))
        .unwrap_or(target_name);
    Ok(rel)
}

/// Duplicate `src_rel` alongside itself (`<stem>-copy.<ext>`, `<stem>-copy-2.<ext>`, …).
/// Returns the new workspace-relative path.
pub fn duplicate_workspace_item(repo_root: &Path, src_rel: &str) -> Result<String, String> {
    let clean = src_rel.trim().trim_matches(['/', '\\']);
    let parent_rel = Path::new(clean)
        .parent()
        .map(|p| p.to_string_lossy().replace('\\', "/"))
        .unwrap_or_default();
    copy_or_move_workspace_item(repo_root, clean, &parent_rel, false)
}

/// Prepares workspace file content for preview rendering in the file tree viewer.
///
/// Markdown files (`.md`, `.markdown`) are returned verbatim so they render formatted prose.
/// Source code, configuration, markup, and text files are wrapped in a Markdown code block
/// with their corresponding tree-sitter language identifier so `TextView::markdown` renders
/// full syntax highlighting. Enclosing backtick fences dynamically scale if the content contains
/// backticks.
pub fn format_file_preview(path: &str, content: &str) -> String {
    let path_obj = Path::new(path);
    let ext = path_obj.extension().and_then(|e| e.to_str()).unwrap_or("");
    let file_name = path_obj.file_name().and_then(|f| f.to_str()).unwrap_or("");

    let lower_ext = ext.to_lowercase();
    let lower_name = file_name.to_lowercase();

    if lower_ext == "md" || lower_ext == "markdown" {
        return crate::mermaid::format_html_wrappers(content);
    }

    let lang = match lower_ext.as_str() {
        "rs" => "rust",
        "toml" => "toml",
        "json" => "json",
        "js" | "mjs" | "cjs" => "javascript",
        "jsx" => "jsx",
        "ts" | "mts" | "cts" => "typescript",
        "tsx" => "tsx",
        "css" => "css",
        "scss" => "scss",
        "html" | "htm" => "html",
        "cpp" | "cxx" | "cc" | "c" | "h" | "hpp" => "cpp",
        "py" => "python",
        "sh" | "bash" | "zsh" => "bash",
        "yaml" | "yml" => "yaml",
        "sql" => "sql",
        "go" => "go",
        "java" => "java",
        "kt" | "kts" => "kotlin",
        "rb" => "ruby",
        "php" => "php",
        "diff" | "patch" => "diff",
        "xml" => "xml",
        "lua" => "lua",
        "zig" => "zig",
        "wgsl" => "wgsl",
        "mermaid" | "mmd" => "mermaid",
        _ => {
            if lower_name == "dockerfile" {
                "dockerfile"
            } else if lower_name == "makefile" {
                "makefile"
            } else {
                lower_ext.as_str()
            }
        }
    };

    // Determine backtick fence length to avoid collisions with backticks inside content
    let mut fence_len = 3;
    let mut cur_len = 0;
    for ch in content.chars() {
        if ch == '`' {
            cur_len += 1;
            if cur_len >= fence_len {
                fence_len = cur_len + 1;
            }
        } else {
            cur_len = 0;
        }
    }

    let fence = "`".repeat(fence_len);
    format!("{}{}\n{}\n{}", fence, lang, content, fence)
}


/// Which program opens a source file the human clicked — a chat message's
/// `file://` link, or the file tree's "Open in editor".
///
/// `System` means "let the platform decide" (`xdg-open`/`open`/`explorer`), which
/// is what happened before this existed: it resolves through the desktop's own
/// association, so a `.rs` file on a box where that association is Vim opens Vim.
///
/// Not a strict ladder. The Settings picker offers the named variants only, but a
/// hand-edited `chamber.json` may carry `{"Custom": "kate -l {line} {file}"}` and it
/// is honoured — the same tolerance `Team::nucleus_index_budget_kb` has.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum EditorChoice {
    #[default]
    System,
    Zed,
    VsCode,
    Cursor,
    Sublime,
    /// A whitespace-separated command line. `{file}` and `{line}` are substituted
    /// where they appear; with no `{file}` the path is appended as the last argument.
    Custom(String),
}

impl EditorChoice {
    /// The label the Settings picker shows. Also the SSOT for the offered ladder's
    /// order, so a new variant cannot be added without deciding how it reads.
    pub fn label(&self) -> &str {
        match self {
            Self::System => "System default",
            Self::Zed => "Zed",
            Self::VsCode => "VS Code",
            Self::Cursor => "Cursor",
            Self::Sublime => "Sublime Text",
            Self::Custom(_) => "Custom",
        }
    }
}

/// The variants the Settings picker offers, in order. `Custom` is deliberately
/// absent: it has no one value to click, and is reachable by hand-editing.
pub const EDITOR_LADDER: [EditorChoice; 5] = [
    EditorChoice::System,
    EditorChoice::Zed,
    EditorChoice::VsCode,
    EditorChoice::Cursor,
    EditorChoice::Sublime,
];

/// Percent-encode characters that break CommonMark link destinations or RFC 8089 `file://` URLs.
///
/// Always encodes `%` first so literal `%` characters in filenames round-trip cleanly through
/// `percent_decode`, along with whitespace, parentheses, fragments/queries, and brackets.
pub fn encode_file_url_path(path: &str) -> String {
    let mut out = String::with_capacity(path.len() + 16);
    for c in path.chars() {
        match c {
            '%' => out.push_str("%25"),
            ' ' => out.push_str("%20"),
            '(' => out.push_str("%28"),
            ')' => out.push_str("%29"),
            '#' => out.push_str("%23"),
            '?' => out.push_str("%3F"),
            '[' => out.push_str("%5B"),
            ']' => out.push_str("%5D"),
            _ => out.push(c),
        }
    }
    out
}

/// Build an RFC 8089 zero-backslash `file://` URL from a local or UNC filesystem path.
///
/// Emits:
/// - `file:////wsl.localhost/Ubuntu/home/...` for Windows UNC paths (`\\wsl.localhost\...` or `\\?\UNC\...`)
/// - `file:///C:/Users/...` for Windows drive-letter paths (`C:\...` or `\\?\C:\...`)
/// - `file:///home/...` for POSIX absolute paths
///
/// Converting every `\` to `/` guarantees CommonMark (`markdown-rs`) never consumes backslash
/// escapes like `\\` or `\.` inside `[label](file://...)` link destinations.
pub fn path_to_file_url(path: &Path) -> String {
    let clean = hadron_lattice::sys::paths::strip_unc_prefix(&path.to_string_lossy());
    let slashes = clean.replace('\\', "/");
    let encoded = encode_file_url_path(&slashes);
    if encoded.starts_with("//") || encoded.starts_with('/') {
        format!("file://{encoded}")
    } else {
        format!("file:///{encoded}")
    }
}

fn is_windows_drive_path(s: &str) -> bool {
    let bytes = s.as_bytes();
    bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}

fn strip_wsl_unc_prefix_case_insensitive(s: &str) -> Option<&str> {
    let lower = s.to_ascii_lowercase();
    if lower.starts_with("wsl.localhost/") || lower.starts_with("wsl$/") {
        Some(s)
    } else {
        None
    }
}

/// Split a `file://` URL into the path it names and the line it points at.
///
/// `None` for **any other scheme** — that is the whole point: an `https://` link in a
/// chat message must keep going to the browser, so the caller falls back to the
/// platform opener rather than handing a URL to a code editor.
///
/// Understands the two fragment spellings a human writes by hand (`#L332`, `#332`),
/// percent-decodes the path, normalizes platform separators (Windows `\` for UNC and drive
/// paths, `/` for POSIX paths), and recovers legacy single-backslash `\wsl.localhost\` URLs
/// corrupted by CommonMark unescaping.
/// Return `true` when `s` starts with an ASCII case-insensitive `file://` scheme.
///
/// Uses UTF-8-safe `.get(..7)` slicing so short or multi-byte strings never panic.
pub(crate) fn is_file_url(s: &str) -> bool {
    s.get(..7)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("file://"))
}

pub fn file_url_target(url: &str) -> Option<(std::path::PathBuf, Option<u32>)> {
    if !is_file_url(url) {
        return None;
    }
    let rest = &url[7..];
    let (path_raw, fragment) = match rest.split_once('#') {
        Some((p, f)) => (p, Some(f)),
        None => (rest, None),
    };
    let line = fragment
        .map(|f| f.split('-').next().unwrap_or(f).trim_start_matches(['L', 'l']))
        .and_then(|f| f.parse::<u32>().ok())
        .filter(|n| *n > 0);

    let decoded = hadron_lattice::sys::paths::strip_unc_prefix(&percent_decode(path_raw));
    // Reject embedded NUL bytes (e.g. `%00`) so wide-char Win32 APIs (`ShellExecuteW`) never
    // silently truncate a link target mid-path.
    if decoded.contains('\0') {
        return None;
    }
    let slash_norm = decoded.replace('\\', "/");

    let normalized = if let Some(after_double) = slash_norm
        .strip_prefix("//")
        .and_then(strip_wsl_unc_prefix_case_insensitive)
    {
        // RFC 8089 `file:////wsl.localhost/...`, `file://\\wsl.localhost\...`, or `file://\\?\UNC\...`
        format!(r"\\{}", after_double.replace('/', "\\"))
    } else if slash_norm.starts_with("//") {
        // Non-WSL UNC host (`file:////other-host/share` or `file://\\other-host\share`):
        // reject so untrusted markdown links cannot open remote SMB shares.
        return None;
    } else if decoded.starts_with('\\')
        && strip_wsl_unc_prefix_case_insensitive(&slash_norm[1..]).is_some()
    {
        // Legacy recovery: CommonMark unescaped `\\wsl.localhost\` -> `\wsl.localhost\` in older messages.
        format!(r"\\{}", slash_norm[1..].replace('/', "\\"))
    } else if let Some(wsl_body) = strip_wsl_unc_prefix_case_insensitive(&slash_norm) {
        // Authority form `file://wsl.localhost/...` or `file://wsl$/...`
        format!(r"\\{}", wsl_body.replace('/', "\\"))
    } else if let Some(after_slash) = decoded.strip_prefix('/') {
        // Handle `file:///C:/path` on Windows vs `file:///linux/path`
        if is_windows_drive_path(after_slash) {
            after_slash.replace('/', "\\")
        } else {
            decoded
        }
    } else if is_windows_drive_path(&decoded) {
        decoded.replace('/', "\\")
    } else {
        // A non-WSL host authority names another machine; reject it.
        return None;
    };

    Some((std::path::PathBuf::from(normalized), line))
}

/// Strip an embedded `/.hadron/trees/<quark>/` worktree segment from a path string
/// so links generated inside an isolated quark worktree resolve to the main repository checkout.
pub fn strip_quark_worktree_segment(path: &Path) -> std::path::PathBuf {
    let s = path.to_string_lossy();
    for marker in ["/.hadron/trees/", r"\.hadron\trees\"] {
        if let Some(idx) = s.find(marker) {
            let prefix = &s[..idx];
            let after_marker = &s[idx + marker.len()..];
            if let Some(sep_pos) = after_marker.find(['/', '\\']) {
                let sep = &after_marker[sep_pos..sep_pos + 1];
                let rest = &after_marker[sep_pos + 1..];
                return std::path::PathBuf::from(format!("{prefix}{sep}{rest}"));
            }
        }
    }
    path.to_path_buf()
}

/// Resolve a `file://` URL against the active `workspace` root (if any), translating
/// between Linux in-distro paths (`/home/...`) and Windows WSL UNC paths
/// (`\\wsl.localhost\<distro>\home\...`) and stripping `.hadron/trees/<quark>/` segments.
pub fn resolve_file_url_for_workspace(
    url: &str,
    workspace: Option<&Path>,
) -> Option<(std::path::PathBuf, Option<u32>)> {
    let (raw_path, line) = file_url_target(url)?;
    let cleaned = strip_quark_worktree_segment(&raw_path);

    if let Some(ws) = workspace {
        if let Some((distro, _)) = hadron_lattice::wsl::parse_wsl_unc_path(ws) {
            // Workspace is accessed via Windows WSL UNC path (`\\wsl.localhost\<distro>\...`).
            // If the URL path is a Linux absolute path (`/home/...`), map it into the WSL UNC namespace
            // instead of letting Windows resolve `/home/...` as `C:\home\...`.
            let s = cleaned.to_string_lossy();
            if s.starts_with('/') && !hadron_lattice::wsl::is_wsl_unc_path(&cleaned) {
                return Some((hadron_lattice::wsl::format_wsl_unc_path(&distro, &cleaned), line));
            }
        } else if let Some((_, linux_path)) = hadron_lattice::wsl::parse_wsl_unc_path(&cleaned) {
            // Workspace is native Linux/WSL path, URL was a WSL UNC path.
            return Some((linux_path, line));
        }
    }

    Some((cleaned, line))
}

/// Minimal `%XX` decoder — enough for a filesystem path in a URL, and not worth a
/// dependency. A malformed escape is left verbatim rather than dropped, so a literal
/// `%` in a filename survives a round trip.
fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            // Read the two hex digits as BYTES, never as `&s[i+1..i+3]`: slicing a
            // `&str` by byte offset panics when the range cuts a multi-byte char, and
            // `%aé` is a URL a quark can write (invariants: Char Boundary Safety).
            let hex = [bytes[i + 1], bytes[i + 2]];
            if let Some(byte) = std::str::from_utf8(&hex)
                .ok()
                .and_then(|h| u8::from_str_radix(h, 16).ok())
            {
                out.push(byte);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The program and arguments that open `path` (optionally at `line`) in `choice`.
///
/// `None` means **"no opinion — use the platform opener"**, which is exactly what
/// `EditorChoice::System` wants and what a caller already has code for. Every editor
/// spells "at line N" differently, so folding the line into the args here is the
/// reason this function exists rather than a bare program name.
pub fn editor_argv(choice: &EditorChoice, path: &Path, line: Option<u32>) -> Option<(String, Vec<String>)> {
    let file = path.to_string_lossy().to_string();
    let at_line = |sep: &str| match line {
        Some(n) => format!("{file}{sep}{n}"),
        None => file.clone(),
    };

    let (program, args) = match choice {
        EditorChoice::System => return None,
        EditorChoice::Zed => ("zed", vec![at_line(":")]),
        EditorChoice::VsCode => ("code", vec!["--goto".to_string(), at_line(":")]),
        EditorChoice::Cursor => ("cursor", vec!["--goto".to_string(), at_line(":")]),
        EditorChoice::Sublime => ("subl", vec![at_line(":")]),
        EditorChoice::Custom(cmd) => {
            let mut parts = cmd.split_whitespace().map(str::to_string).collect::<Vec<_>>();
            let program = if parts.is_empty() { return None } else { parts.remove(0) };
            let had_file = parts.iter().any(|p| p.contains("{file}"));
            let line_text = line.map(|n| n.to_string()).unwrap_or_default();
            for part in &mut parts {
                *part = part.replace("{file}", &file).replace("{line}", &line_text);
            }
            if !had_file {
                parts.push(file);
            }
            return Some((program, parts));
        }
    };
    Some((program.to_string(), args))
}

/// Spawn the configured editor (or platform opener when `choice` is `System`) for `path` and `line`.
pub fn spawn_editor(choice: &EditorChoice, path: &Path, line: Option<u32>) -> Result<(), String> {
    match editor_argv(choice, path, line) {
        Some((program, args)) => {
            match std::process::Command::new(&program).args(&args).spawn() {
                Ok(_) => Ok(()),
                Err(e) => {
                    #[cfg(windows)]
                    if e.kind() == std::io::ErrorKind::NotFound && !program.ends_with(".cmd") && !program.ends_with(".exe") {
                        if std::process::Command::new(format!("{program}.cmd")).args(&args).spawn().is_ok() {
                            return Ok(());
                        }
                    }
                    Err(format!("{program}: {e}"))
                }
            }
        }
        None => {
            open_path_or_url(&path.display().to_string());
            Ok(())
        }
    }
}

/// Returns true if running inside Windows Subsystem for Linux (WSL).
///
/// Cached via `OnceLock` so `/proc/version` is read at most once per process.
pub fn is_wsl() -> bool {
    #[cfg(target_os = "linux")]
    {
        static IS_WSL: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        *IS_WSL.get_or_init(|| {
            std::env::var("WSL_DISTRO_NAME").is_ok()
                || hadron_lattice::json_store::read_bounded_utf8(
                    Path::new("/proc/version"),
                    4 * 1024,
                )
                .map(|v| v.to_lowercase().contains("microsoft") || v.contains("WSL"))
                .unwrap_or(false)
        })
    }
    #[cfg(not(target_os = "linux"))]
    {
        false
    }
}

/// Maximum wall-clock wait for platform clipboard helper subprocesses (`clip.exe`,
/// `powershell`, `wl-copy`, `xclip`, `xsel`, `pbcopy`) so a wedged clipboard daemon never
/// leaks a background thread indefinitely.
const CLIPBOARD_SUBPROCESS_DEADLINE: std::time::Duration = std::time::Duration::from_secs(5);

/// Wait for a spawned child process up to `deadline`, killing and reaping it if it hangs.
/// Returns `true` iff the child exited cleanly with status 0 before the deadline.
fn wait_child_bounded(child: &mut std::process::Child, deadline: std::time::Duration) -> bool {
    hadron_lattice::sys::process::wait_child_until_deadline(child, deadline)
}

/// Spawn `cmd` with piped stdin and null stdout/stderr, write `bytes` to stdin, and wait
/// up to `deadline` for a zero exit status.
fn pipe_stdin_and_wait_bounded(
    cmd: &mut Command,
    bytes: &[u8],
    deadline: std::time::Duration,
) -> bool {
    let Ok(mut child) = cmd
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
    else {
        return false;
    };
    if let Some(mut stdin) = child.stdin.take() {
        use std::io::Write;
        let _ = stdin.write_all(bytes);
        drop(stdin);
    }
    wait_child_bounded(&mut child, deadline)
}

/// Write text to the system clipboard across all supported platforms (WSL, Wayland, X11, macOS, Windows).
///
/// In addition to GPUI's internal clipboard, this bridges to native OS clipboard utilities
/// so that copied text is immediately accessible in external applications (host Windows clipboard in WSL,
/// Wayland/wl-copy, X11/xclip/xsel, macOS pbcopy).
pub fn copy_to_system_clipboard(text: &str) {
    if text.is_empty() {
        return;
    }
    // Structural guard: unit tests must never spawn host clip.exe / powershell.exe / wl-copy
    // or overwrite the developer's clipboard (notes/chamber-unit-tests-must-not-spawn-host-interop.md).
    if cfg!(test) {
        return;
    }
    let text = text.to_string();
    std::thread::spawn(move || {
        #[cfg(target_os = "linux")]
        {
            if is_wsl() {
                // Under WSL, copy directly to the Windows host clipboard via clip.exe or PowerShell
                let mut copied = false;
                for prog in ["clip.exe", "/mnt/c/WINDOWS/system32/clip.exe"] {
                    let mut cmd = Command::new(prog);
                    if pipe_stdin_and_wait_bounded(
                        &mut cmd,
                        text.as_bytes(),
                        CLIPBOARD_SUBPROCESS_DEADLINE,
                    ) {
                        copied = true;
                        break;
                    }
                }
                if !copied {
                    let mut cmd = hidden_powershell_command("$Input | Set-Clipboard");
                    let _ = pipe_stdin_and_wait_bounded(
                        &mut cmd,
                        text.as_bytes(),
                        CLIPBOARD_SUBPROCESS_DEADLINE,
                    );
                }
            }

            // Also populate Wayland clipboard if Wayland is active and wl-copy is present
            if std::env::var_os("WAYLAND_DISPLAY").is_some()
                || std::env::var_os("WAYLAND_SOCKET").is_some()
            {
                let mut cmd = Command::new("wl-copy");
                let _ = pipe_stdin_and_wait_bounded(
                    &mut cmd,
                    text.as_bytes(),
                    CLIPBOARD_SUBPROCESS_DEADLINE,
                );
            }

            // Also populate X11 clipboard if X11 is active (and not WSL)
            if std::env::var_os("DISPLAY").is_some() && !is_wsl() {
                for cmd_name in ["xclip", "xsel"] {
                    let mut cmd_builder = Command::new(cmd_name);
                    if cmd_name == "xclip" {
                        cmd_builder.args(["-selection", "clipboard", "-i"]);
                    } else {
                        cmd_builder.args(["-b", "-i"]);
                    }
                    if pipe_stdin_and_wait_bounded(
                        &mut cmd_builder,
                        text.as_bytes(),
                        CLIPBOARD_SUBPROCESS_DEADLINE,
                    ) {
                        break;
                    }
                }
            }
        }

        #[cfg(target_os = "macos")]
        {
            let mut cmd = Command::new("pbcopy");
            let _ = pipe_stdin_and_wait_bounded(
                &mut cmd,
                text.as_bytes(),
                CLIPBOARD_SUBPROCESS_DEADLINE,
            );
        }

        #[cfg(target_os = "windows")]
        {
            use std::os::windows::process::CommandExt;
            let mut cmd = Command::new("clip.exe");
            cmd.creation_flags(0x08000000); // CREATE_NO_WINDOW
            let _ = pipe_stdin_and_wait_bounded(
                &mut cmd,
                text.as_bytes(),
                CLIPBOARD_SUBPROCESS_DEADLINE,
            );
        }
    });
}

#[cfg(test)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum RecordedHostAction {
    Open(String),
    Reveal(std::path::PathBuf),
}

#[cfg(test)]
thread_local! {
    static TEST_HOST_ACTIONS: std::cell::RefCell<Option<Vec<RecordedHostAction>>> =
        const { std::cell::RefCell::new(None) };
}

/// RAII capture guard for unit/GPUI tests verifying `open_path_or_url` and `reveal_in_file_manager`
/// invocations without ever spawning host OS processes.
#[cfg(test)]
pub(crate) struct TestHostActionCapture;

#[cfg(test)]
impl TestHostActionCapture {
    pub(crate) fn start() -> Self {
        TEST_HOST_ACTIONS.with(|slot| {
            *slot.borrow_mut() = Some(Vec::new());
        });
        Self
    }

    pub(crate) fn take(&self) -> Vec<RecordedHostAction> {
        TEST_HOST_ACTIONS.with(|slot| {
            slot.borrow_mut()
                .as_mut()
                .map(std::mem::take)
                .unwrap_or_default()
        })
    }
}

#[cfg(test)]
impl Drop for TestHostActionCapture {
    fn drop(&mut self) {
        TEST_HOST_ACTIONS.with(|slot| {
            *slot.borrow_mut() = None;
        });
    }
}

#[cfg(test)]
fn record_test_host_action(action: RecordedHostAction) {
    TEST_HOST_ACTIONS.with(|slot| {
        if let Some(log) = slot.borrow_mut().as_mut() {
            log.push(action);
        }
    });
}

fn is_web_or_mailto_url(s: &str) -> bool {
    let lower = s.to_ascii_lowercase();
    lower.starts_with("http://") || lower.starts_with("https://") || lower.starts_with("mailto:")
}

/// Trim redundant trailing backslashes from a normalized Windows path while preserving
/// drive roots (`C:\`) and UNC share roots (`\\server\share\`).
fn trim_non_root_trailing_backslashes(path: &str) -> String {
    if !path.ends_with('\\') {
        return path.to_string();
    }
    if path.len() == 3 && is_windows_drive_path(path) {
        return path.to_string();
    }
    if let Some(after_unc) = path.strip_prefix(r"\\") {
        let non_empty_segments = after_unc.split('\\').filter(|seg| !seg.is_empty()).count();
        if non_empty_segments <= 2 {
            // Preserve `\\wsl.localhost\Ubuntu\` root share
            return format!(r"\\{}\", after_unc.trim_end_matches('\\'));
        }
    }
    let trimmed = path.trim_end_matches('\\');
    if trimmed.len() == 2 && is_windows_drive_path(trimmed) {
        format!(r"{trimmed}\")
    } else {
        trimmed.to_string()
    }
}

/// Normalize a path or URL for Windows shell APIs (`ShellExecuteW`, `explorer.exe`).
///
/// Web/mailto URLs pass through verbatim. Local paths and `file://` URLs are decoded,
/// stripped of `\\?\` / `\\?\UNC\` extended-length prefixes, converted to `\` separators,
/// and trimmed of redundant trailing backslashes so `explorer.exe` never misparses `/`
/// segments as command-line switches.
pub(crate) fn normalize_windows_open_target(target: &str) -> String {
    let trimmed = target.trim();
    if is_web_or_mailto_url(trimmed) {
        return trimmed.to_string();
    }
    let raw = if is_file_url(trimmed) {
        match file_url_target(trimmed) {
            Some((p, _)) => p.to_string_lossy().into_owned(),
            // Never rewrite a rejected `file://` URL (e.g. remote UNC host or `%00`) into a
            // backslash path that could look valid to Win32 APIs.
            None => return trimmed.to_string(),
        }
    } else {
        trimmed.to_string()
    };
    let stripped = hadron_lattice::sys::paths::strip_unc_prefix(&raw);
    let backslashed = stripped.replace('/', "\\");
    trim_non_root_trailing_backslashes(&backslashed)
}

/// Build the raw Windows `explorer.exe` argument string `/select,"<path>"` with any stray
/// double-quotes stripped so spaces and commas in paths are selected cleanly.
#[cfg(any(target_os = "windows", test))]
fn windows_explorer_select_raw_arg(win_path: &str) -> String {
    let safe = win_path.replace('"', "");
    format!("/select,\"{safe}\"")
}

/// Build the argv list passed to `explorer.exe` over WSL interop.
///
/// Passing `/select,` and the path as two separate argv entries prevents WSL interop from
/// quoting the entire combined `"/select,C:\My Shot.png"` token (which causes `explorer.exe`
/// to miss the `/select,` switch on paths containing spaces).
#[cfg(any(target_os = "linux", test))]
fn wsl_explorer_args(win_path: &str, select_file: bool) -> Vec<String> {
    if select_file {
        vec!["/select,".to_string(), win_path.to_string()]
    } else {
        vec![win_path.to_string()]
    }
}

/// Decode a `file://` URL or WSL UNC path to a Linux path suitable for `wslpath -w` / `wslview`.
#[cfg(any(target_os = "linux", test))]
fn resolve_wsl_open_file_target(trimmed: &str) -> String {
    if let Some((path, _)) = file_url_target(trimmed) {
        if let Some((_, linux_path)) = hadron_lattice::wsl::parse_wsl_unc_path(&path) {
            return linux_path.to_string_lossy().into_owned();
        }
        return path.to_string_lossy().into_owned();
    }
    if let Some((_, linux_path)) = hadron_lattice::wsl::parse_wsl_unc_path(Path::new(trimmed)) {
        return linux_path.to_string_lossy().into_owned();
    }
    trimmed.to_string()
}

/// Decode a `file://` URL to a local filesystem path for native POSIX openers (`xdg-open`, `open`),
/// leaving web URLs and plain paths intact.
#[cfg(any(target_os = "linux", target_os = "macos", test))]
fn resolve_local_open_target(trimmed: &str) -> String {
    if is_file_url(trimmed) {
        if let Some((path, _)) = file_url_target(trimmed) {
            return path.to_string_lossy().into_owned();
        }
    }
    trimmed.to_string()
}

#[cfg(target_os = "windows")]
fn shell_execute_open(target: &str) -> bool {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    let op: Vec<u16> = OsStr::new("open")
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let file: Vec<u16> = OsStr::new(target)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    // SAFETY: `op` and `file` are valid NUL-terminated UTF-16 buffers; null pointers are
    // permitted by `ShellExecuteW` for hwnd, parameters, and working directory.
    let res = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            op.as_ptr(),
            file.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        )
    };
    (res as isize) > 32
}

#[cfg(target_os = "windows")]
fn spawn_windows_explorer(normalized_path: &str, select_file: bool) {
    use std::os::windows::process::CommandExt;

    let mut cmd = Command::new("explorer.exe");
    if select_file {
        cmd.raw_arg(windows_explorer_select_raw_arg(normalized_path));
    } else {
        cmd.arg(normalized_path);
    }
    let _ = cmd
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
}

/// Opens a file path or URL using the platform's default viewer or browser.
///
/// Under Windows:
/// - Normalizes separators (`\`) and strips `\\?\` verbatim prefixes before invoking Win32
///   `ShellExecuteW("open")`, falling back to `explorer.exe /select,"<path>"` (files) or
///   `explorer.exe "<path>"` (directories/URLs) when `ShellExecuteW` returns `<= 32`.
///
/// Under WSL:
/// - Decodes `file://` URLs via [`file_url_target`], translates Linux paths via `wslpath -w`,
///   invokes `powershell.exe -NoProfile -WindowStyle Hidden -Command "Start-Process -FilePath '...'"`,
///   checks exit status, and falls back to `explorer.exe /select,<wp>` (files) / `explorer.exe <wp>`
///   (dirs), `wslview`, and `xdg-open`.
///
/// Under Native Linux / macOS:
/// - Decodes `file://` URLs to local paths and spawns `xdg-open` / `open` with null standard I/O.
pub fn open_path_or_url(target: &str) {
    let trimmed = target.trim();
    if trimmed.is_empty() {
        return;
    }
    // Never forward a rejected `file://` URL (non-WSL remote UNC host, embedded NUL, invalid
    // authority) to `ShellExecuteW`, `explorer.exe`, `wslview`, `xdg-open`, or `open`.
    if is_file_url(trimmed) && file_url_target(trimmed).is_none() {
        return;
    }
    // Structural guard: unit tests must never launch a host browser or file explorer via WSL interop.
    if cfg!(test) {
        #[cfg(test)]
        record_test_host_action(RecordedHostAction::Open(trimmed.to_string()));
        return;
    }
    let target = trimmed.to_string();
    // Launch off the GPUI UI thread: WSL `wslpath` + `powershell.exe` + `child.wait()`
    // and Linux `wslview` can block 1–3+ seconds per click.
    std::thread::spawn(move || {
        open_path_or_url_blocking(&target);
    });
}

fn open_path_or_url_blocking(trimmed: &str) {
    #[cfg(target_os = "linux")]
    {
        const OPEN_PATH_SUBPROCESS_DEADLINE: std::time::Duration =
            std::time::Duration::from_secs(10);

        let is_web = is_web_or_mailto_url(trimmed);
        if is_wsl() {
            if is_web {
                let script = powershell_start_process_script(trimmed);
                if let Ok(mut child) = hidden_powershell_command(&script)
                    .stdin(std::process::Stdio::null())
                    .spawn()
                {
                    if wait_child_bounded(&mut child, OPEN_PATH_SUBPROCESS_DEADLINE) {
                        return;
                    }
                }
            } else {
                let file_target = resolve_wsl_open_file_target(trimmed);
                if let Some(wp_raw) = run_wslpath("-w", &file_target) {
                    let wp = normalize_windows_open_target(&wp_raw);
                    let script = powershell_start_process_script(&wp);
                    if let Ok(mut child) = hidden_powershell_command(&script)
                        .stdin(std::process::Stdio::null())
                        .spawn()
                    {
                        if wait_child_bounded(&mut child, OPEN_PATH_SUBPROCESS_DEADLINE) {
                            return;
                        }
                    }
                    // Start-Process failed (e.g. unassociated extension): reveal or open in Explorer.
                    let mut explorer = Command::new("explorer.exe");
                    explorer.args(wsl_explorer_args(&wp, !Path::new(&file_target).is_dir()));
                    if explorer
                        .stdin(std::process::Stdio::null())
                        .stdout(std::process::Stdio::null())
                        .stderr(std::process::Stdio::null())
                        .spawn()
                        .is_ok()
                    {
                        return;
                    }
                }

                // Fallback to wslview with decoded file target.
                if let Ok(mut child) = Command::new("wslview")
                    .arg(&file_target)
                    .stdin(std::process::Stdio::null())
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .spawn()
                {
                    if wait_child_bounded(&mut child, OPEN_PATH_SUBPROCESS_DEADLINE) {
                        return;
                    }
                }
                let _ = Command::new("xdg-open")
                    .arg(&file_target)
                    .stdin(std::process::Stdio::null())
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .spawn();
                return;
            }

            // Web URL fallback via wslview if PowerShell Start-Process failed.
            if let Ok(mut child) = Command::new("wslview")
                .arg(trimmed)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
            {
                if wait_child_bounded(&mut child, OPEN_PATH_SUBPROCESS_DEADLINE) {
                    return;
                }
            }
        }

        // Native Linux fallback (or when WSL PowerShell & wslview are unavailable).
        let local_target = if is_web {
            trimmed.to_string()
        } else {
            resolve_local_open_target(trimmed)
        };
        let _ = Command::new("xdg-open")
            .arg(&local_target)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn();
        return;
    }

    #[cfg(target_os = "macos")]
    {
        let target = if is_web_or_mailto_url(trimmed) {
            trimmed.to_string()
        } else {
            resolve_local_open_target(trimmed)
        };
        let _ = Command::new("open")
            .arg(&target)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn();
    }

    #[cfg(target_os = "windows")]
    {
        let normalized = normalize_windows_open_target(trimmed);
        if shell_execute_open(&normalized) {
            return;
        }
        let select_file = !is_web_or_mailto_url(&normalized) && Path::new(&normalized).is_file();
        spawn_windows_explorer(&normalized, select_file);
    }
}

/// Reveal `path` in the OS file manager (selecting the file when supported).
///
/// - Windows: `explorer.exe /select,"<path>"` for files, `explorer.exe "<path>"` for directories.
/// - WSL: translates via `wslpath -w` and invokes `explorer.exe /select,<wp>` (files) or
///   `explorer.exe <wp>` (dirs), falling back to opening the parent directory via `wslview`/`xdg-open`.
/// - macOS: `open -R <path>` (files) or `open <path>` (directories).
/// - Native Linux: `xdg-open <dir>` (parent directory for files, directory itself for folders).
pub fn reveal_in_file_manager(path: &Path) {
    if path.as_os_str().is_empty() {
        return;
    }
    let raw = path.to_string_lossy();
    if is_file_url(&raw) && file_url_target(&raw).is_none() {
        return;
    }
    // Structural guard: unit tests must never launch a host file explorer.
    if cfg!(test) {
        #[cfg(test)]
        record_test_host_action(RecordedHostAction::Reveal(path.to_path_buf()));
        return;
    }
    let path = path.to_path_buf();
    std::thread::spawn(move || {
        reveal_in_file_manager_blocking(&path);
    });
}

fn reveal_in_file_manager_blocking(path: &Path) {
    #[cfg(target_os = "windows")]
    {
        let normalized = normalize_windows_open_target(&path.to_string_lossy());
        let is_dir = Path::new(&normalized).is_dir();
        spawn_windows_explorer(&normalized, !is_dir);
    }

    #[cfg(target_os = "macos")]
    {
        let mut cmd = Command::new("open");
        if !path.is_dir() {
            cmd.arg("-R");
        }
        let _ = cmd
            .arg(path)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn();
    }

    #[cfg(target_os = "linux")]
    {
        let resolved_str = resolve_wsl_open_file_target(&path.to_string_lossy());
        let resolved = Path::new(&resolved_str);
        if is_wsl() {
            if let Some(wp_raw) = run_wslpath("-w", &resolved_str) {
                let wp = normalize_windows_open_target(&wp_raw);
                let mut cmd = Command::new("explorer.exe");
                cmd.args(wsl_explorer_args(&wp, !resolved.is_dir()));
                if cmd
                    .stdin(std::process::Stdio::null())
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .spawn()
                    .is_ok()
                {
                    return;
                }
            }
        }

        let dir_target = if resolved.is_file() {
            resolved.parent().unwrap_or(resolved)
        } else {
            resolved
        };
        if is_wsl() {
            if let Ok(mut child) = Command::new("wslview")
                .arg(dir_target)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
            {
                if wait_child_bounded(&mut child, std::time::Duration::from_secs(10)) {
                    return;
                }
            }
        }
        let _ = Command::new("xdg-open")
            .arg(dir_target)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn();
    }
}

#[cfg(windows)]
pub fn init_windows_app_icon() {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use std::sync::atomic::{AtomicBool, Ordering};
    use windows_sys::Win32::Foundation::HWND;
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumThreadWindows, LoadIconW, SendMessageW, SetClassLongPtrW, GCLP_HICON, GCLP_HICONSM,
        ICON_BIG, ICON_SMALL, WM_SETICON,
    };

    static INITIALIZED: AtomicBool = AtomicBool::new(false);
    if INITIALIZED.swap(true, Ordering::Relaxed) {
        return;
    }

    term::info(Source::Chamber, "windows: initializing AppUserModelID...");

    let app_id: Vec<u16> = OsStr::new("Hadron.Chamber")
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();

    unsafe {
        let res = windows_sys::Win32::UI::Shell::SetCurrentProcessExplicitAppUserModelID(app_id.as_ptr());
        if res == 0 {
            term::info(Source::Chamber, "windows: set AppUserModelID to 'Hadron.Chamber'");
        } else {
            term::error(Source::Chamber, &format!("windows: SetCurrentProcessExplicitAppUserModelID failed with HRESULT: {res:#x}"));
        }

        let h_instance = GetModuleHandleW(std::ptr::null());
        let h_icon = LoadIconW(h_instance, 1 as _); // 1 = IDI_APPLICATION from resource
        if !h_icon.is_null() {
            unsafe extern "system" fn enum_win(hwnd: HWND, lparam: isize) -> i32 {
                let h_icon = lparam as windows_sys::Win32::UI::WindowsAndMessaging::HICON;
                SendMessageW(hwnd, WM_SETICON, ICON_BIG as _, h_icon as _);
                SendMessageW(hwnd, WM_SETICON, ICON_SMALL as _, h_icon as _);
                SetClassLongPtrW(hwnd, GCLP_HICON, h_icon as _);
                SetClassLongPtrW(hwnd, GCLP_HICONSM, h_icon as _);
                1
            }
            let tid = windows_sys::Win32::System::Threading::GetCurrentThreadId();
            EnumThreadWindows(tid, Some(enum_win), h_icon as isize);
        }
    }
}



#[cfg(not(windows))]
pub fn init_windows_app_icon() {}

/// Show or hide the Windows console window (`cmd.exe` / conhost) attached to this process.
/// No-op on non-Windows platforms.
#[cfg(windows)]
pub fn set_windows_console_visible(visible: bool) {
    use windows_sys::Win32::Foundation::HWND;
    use windows_sys::Win32::UI::WindowsAndMessaging::{ShowWindow, SW_HIDE, SW_SHOW};

    #[link(name = "kernel32")]
    extern "system" {
        fn GetConsoleWindow() -> HWND;
        fn AllocConsole() -> i32;
    }

    unsafe {
        let mut hwnd = GetConsoleWindow();
        if visible && hwnd.is_null() {
            let _ = AllocConsole();
            hwnd = GetConsoleWindow();
        }
        if !hwnd.is_null() {
            ShowWindow(hwnd, if visible { SW_SHOW } else { SW_HIDE });
        }
    }
}

#[cfg(not(windows))]
pub fn set_windows_console_visible(_visible: bool) {}

/// Spawn a child `hadron` or `hadron-gluon` process, suppressing a new Windows
/// console window (`CREATE_NO_WINDOW`) when `show_console` is false.
pub fn spawn_with_console_pref<I, S>(
    exe: &Path,
    args: I,
    show_console: bool,
) -> std::io::Result<std::process::Child>
where
    I: IntoIterator<Item = S>,
    S: AsRef<std::ffi::OsStr>,
{
    let mut cmd = Command::new(exe);
    cmd.args(args);
    #[cfg(windows)]
    if !show_console {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000); // CREATE_NO_WINDOW
    }
    #[cfg(not(windows))]
    let _ = show_console;
    cmd.spawn()
}

/// Resolve the `hadron-gluon` binary next to our own executable, falling back to
/// the bare name (resolved via `PATH`) only if the sibling is absent. Resolving
/// against `current_exe()` first means a `hadron-gluon` planted earlier on `PATH`
/// cannot be run in place of the one we shipped.
pub fn resolve_gluon_binary() -> std::path::PathBuf {
    let name = format!("hadron-gluon{}", std::env::consts::EXE_SUFFIX);
    if let Ok(current_exe) = std::env::current_exe() {
        if let Some(parent) = current_exe.parent() {
            let candidate = parent.join(&name);
            if candidate.exists() {
                return candidate;
            }
        }
    }
    std::path::PathBuf::from(name)
}

/// Maximum byte size accepted for a `gluon.lock` PID file (`64 B`).
pub const MAX_LOCK_PID_BYTES: usize = 64;

/// Read the daemon's PID from a `gluon.lock` file. Returns `None` when the file is
/// missing, empty, oversized, or does not hold a parseable integer — the case that made the
/// "close gluon on exit" option appear broken: a daemon from a build predating PID
/// tracking holds the lock but leaves it empty, so there is nothing to terminate.
pub fn read_lock_pid(lock_path: &Path) -> Option<u32> {
    hadron_lattice::json_store::read_bounded_utf8(lock_path, MAX_LOCK_PID_BYTES)
        .ok()
        .and_then(|content| content.lines().next().and_then(|l| l.trim().parse::<u32>().ok()))
}

/// Returns `true` if a live `hadron-gluon` daemon holds `gluon.lock` for `field_dir`.
///
/// Checks the PID recorded in `gluon.lock` via [`hadron_lattice::sys::inspect::is_process_alive_in_dir`]
/// first (handling both local processes and WSL UNC workspaces), then falls back on Unix to a
/// non-blocking `flock(LOCK_EX | LOCK_NB)` probe (immediately unlocking with `LOCK_UN` when acquired)
/// to detect daemons holding the lock without a readable PID.
pub fn probe_gluon_running(field_dir: &Path) -> bool {
    let lock_path = field_dir.join("gluon.lock");
    if !lock_path.exists() {
        return false;
    }
    if let Some(pid) = read_lock_pid(&lock_path) {
        if hadron_lattice::sys::inspect::is_process_alive_in_dir(pid, field_dir) {
            return true;
        }
    }
    #[cfg(unix)]
    {
        if let Ok(file) = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&lock_path)
        {
            use std::os::unix::io::AsRawFd;
            let fd = file.as_raw_fd();
            let acquired = unsafe { libc::flock(fd, libc::LOCK_EX | libc::LOCK_NB) } == 0;
            if acquired {
                unsafe { libc::flock(fd, libc::LOCK_UN) };
            } else {
                return true;
            }
        }
    }
    false
}

/// Resolve the program and argument vector to spawn `hadron-gluon` for `field_path`.
///
/// When running on Windows against a WSL UNC path (`\\wsl.localhost\<distro>\...`) where
/// a Linux-native `hadron-gluon` is installed inside `distro`, routes through
/// `wsl.exe -d <distro> -- <linux_gluon_bin> <linux_field_path>` so git worktree gates and
/// quark subprocesses run natively on Linux ext4; otherwise uses the local host
/// [`resolve_gluon_binary`].
pub fn resolve_gluon_spawn_target(field_path: &Path) -> (std::path::PathBuf, Vec<String>) {
    if cfg!(target_os = "windows") {
        if let Some((distro, linux_field_path)) = hadron_lattice::wsl::parse_wsl_unc_path(field_path)
        {
            if let Some(linux_bin) = hadron_lattice::wsl::probe_wsl_gluon_binary(&distro) {
                let (prog, args) = hadron_lattice::wsl::build_wsl_gluon_command(
                    &distro,
                    &linux_field_path,
                    &linux_bin,
                );
                return (std::path::PathBuf::from(prog), args);
            }
        }
    }
    (
        resolve_gluon_binary(),
        vec![field_path.to_string_lossy().into_owned()],
    )
}

/// Spawn `hadron-gluon` for `field_path`, routing through WSL2 when running on Windows
/// against a WSL UNC workspace that has a Linux-native `hadron-gluon` installed.
pub fn spawn_gluon_for_field(
    field_path: &Path,
    show_console: bool,
) -> std::io::Result<std::process::Child> {
    let (prog, args) = resolve_gluon_spawn_target(field_path);
    spawn_with_console_pref(&prog, args, show_console)
}

/// Return the live `hadron-gluon` daemon PID for `field_path` if `<field_dir>/gluon.lock`
/// contains a PID that is currently alive in the workspace context.
pub fn probe_gluon_pid(field_path: &Path) -> Option<u32> {
    let field_dir = hadron_lattice::hadron_dir_of(field_path);
    let lock_path = field_dir.join("gluon.lock");
    let pid = read_lock_pid(&lock_path)?;
    hadron_lattice::sys::inspect::is_process_alive_in_dir(pid, &field_dir).then_some(pid)
}

/// Stop the running `hadron-gluon` daemon for `field_path`, if any.
/// Returns `Ok(true)` if a running daemon was found and terminated, or `Ok(false)` if none was running.
pub fn stop_gluon_daemon(field_path: &Path) -> std::io::Result<bool> {
    let field_dir = hadron_lattice::hadron_dir_of(field_path);
    let lock_path = field_dir.join("gluon.lock");
    if let Some(pid) = read_lock_pid(&lock_path) {
        if hadron_lattice::sys::inspect::is_process_alive_in_dir(pid, &field_dir) {
            hadron_lattice::sys::process::terminate_gluon_in_dir(pid, &field_dir);
            return Ok(true);
        }
    }
    Ok(false)
}

/// Start or restart the `hadron-gluon` daemon for `field_path`: if a live
/// `hadron-gluon` currently holds `<field_dir>/gluon.lock`, terminates it and waits
/// briefly for exit before spawning a fresh `hadron-gluon` instance.
pub fn restart_gluon_daemon(field_path: &Path, show_console: bool) -> std::io::Result<u32> {
    let _ = stop_gluon_daemon(field_path)?;
    let child = spawn_gluon_for_field(field_path, show_console)?;
    Ok(child.id())
}

/// Diagnostic snapshot of the display server, compositor layer shell, and notification pipeline.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DisplayEnvironment {
    pub server: &'static str,
    pub is_wsl: bool,
    pub layer_shell_status: &'static str,
    pub notification_backend: &'static str,
    pub graphics_pipeline: &'static str,
    pub display_var: String,
}

/// Detect the active desktop display server, Wayland compositor capability, and notification mechanism.
pub fn detect_display_environment() -> DisplayEnvironment {
    #[cfg(target_os = "linux")]
    {
        let wsl = is_wsl();
        let wayland_display = std::env::var("WAYLAND_DISPLAY").ok();
        let wayland_socket = std::env::var("WAYLAND_SOCKET").ok();
        let x11_display = std::env::var("DISPLAY").ok();

        if wayland_display.is_some() || wayland_socket.is_some() {
            if wsl {
                DisplayEnvironment {
                    server: "Wayland (WSLg)",
                    is_wsl: true,
                    layer_shell_status: "Unsupported (WSLg compositor lacks zwlr_layer_shell_v1)",
                    notification_backend: "Windows Toast (PowerShell · notify-send bypassed)",
                    graphics_pipeline: "LAVAPIPE (Software Vulkan ICD, CPU rasterized)",
                    display_var: wayland_display.unwrap_or_else(|| "wayland-0".to_string()),
                }
            } else {
                DisplayEnvironment {
                    server: "Wayland (Native)",
                    is_wsl: false,
                    layer_shell_status: "Compositor-dependent (requires zwlr_layer_shell_v1)",
                    notification_backend: "Linux Desktop (notify-send via DBus)",
                    graphics_pipeline: "Vulkan / GPU",
                    display_var: wayland_display.unwrap_or_else(|| "wayland-0".to_string()),
                }
            }
        } else if let Some(disp) = x11_display {
            DisplayEnvironment {
                server: "X11",
                is_wsl: wsl,
                layer_shell_status: "N/A (X11 root & override-redirect windows)",
                notification_backend: if wsl {
                    "Windows Toast (PowerShell)"
                } else {
                    "Linux Desktop (notify-send via DBus)"
                },
                graphics_pipeline: if wsl {
                    "LAVAPIPE (Software Fallback)"
                } else {
                    "OpenGL / Vulkan"
                },
                display_var: disp,
            }
        } else {
            DisplayEnvironment {
                server: "Headless / Unknown",
                is_wsl: wsl,
                layer_shell_status: "Unsupported (No Wayland display)",
                notification_backend: if wsl {
                    "Windows Toast (PowerShell)"
                } else {
                    "None / Headless"
                },
                graphics_pipeline: "Software / Offscreen",
                display_var: "none".to_string(),
            }
        }
    }

    #[cfg(target_os = "macos")]
    {
        DisplayEnvironment {
            server: "macOS Quartz / Cocoa",
            is_wsl: false,
            layer_shell_status: "N/A (macOS Window Server)",
            notification_backend: "macOS UserNotifications (osascript)",
            graphics_pipeline: "Metal",
            display_var: "macOS".to_string(),
        }
    }

    #[cfg(target_os = "windows")]
    {
        DisplayEnvironment {
            server: "Windows DWM",
            is_wsl: false,
            layer_shell_status: "N/A (DirectComposition / Win32)",
            notification_backend: "Windows Toast (PowerShell WinRT)",
            graphics_pipeline: "Direct3D / Vulkan",
            display_var: "win32".to_string(),
        }
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    {
        DisplayEnvironment {
            server: "Unknown",
            is_wsl: false,
            layer_shell_status: "Unknown",
            notification_backend: "Standard IO",
            graphics_pipeline: "Unknown",
            display_var: "unknown".to_string(),
        }
    }
}

/// Build a `powershell.exe` `Command` preconfigured with `-NoProfile -WindowStyle Hidden`
/// and Windows `CREATE_NO_WINDOW` so callers appending custom flags (`-Sta`, `-File`)
/// never flash a console window or steal focus.
pub(crate) fn hidden_powershell_base_command() -> Command {
    let mut cmd = Command::new("powershell.exe");
    cmd.args(["-NoProfile", "-WindowStyle", "Hidden"]);
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000); // CREATE_NO_WINDOW
    }
    cmd
}

/// Build a background `powershell.exe` command configured so it never flashes a console
/// window or steals focus from fullscreen apps (both via `-WindowStyle Hidden` and Windows
/// `CREATE_NO_WINDOW`).
#[cfg(any(target_os = "linux", target_os = "windows", test))]
pub(crate) fn hidden_powershell_command(script: &str) -> Command {
    let mut cmd = hidden_powershell_base_command();
    cmd.args(["-Command", script])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    cmd
}

/// Format the PowerShell toast notification script with single-quote escaping.
#[cfg(any(target_os = "linux", target_os = "windows", test))]
fn powershell_toast_script(title: &str, body: &str) -> String {
    format!(
        "[Windows.UI.Notifications.ToastNotificationManager, Windows.UI.Notifications, ContentType = WindowsRuntime] > $null; \
         $template = [Windows.UI.Notifications.ToastNotificationManager]::GetTemplateContent([Windows.UI.Notifications.ToastTemplateType]::ToastText02); \
         $textNodes = $template.GetElementsByTagName('text'); \
         $textNodes.Item(0).AppendChild($template.CreateTextNode('{}')) > $null; \
         $textNodes.Item(1).AppendChild($template.CreateTextNode('{}')) > $null; \
         $toast = [Windows.UI.Notifications.ToastNotification]::new($template); \
         [Windows.UI.Notifications.ToastNotificationManager]::CreateToastNotifier('Hadron Swarm').Show($toast);",
        title.replace('\'', "''"),
        body.replace('\'', "''")
    )
}

/// Format the PowerShell `[Console]::Beep` script with clamped frequency and duration bounds.
#[cfg(any(target_os = "linux", target_os = "windows", test))]
fn powershell_beep_script(freq_hz: u32, duration_ms: u32) -> String {
    format!(
        "[Console]::Beep({}, {})",
        freq_hz.clamp(37, 32767),
        duration_ms.clamp(10, 5000)
    )
}

/// Maximum wait for asynchronous desktop notification helpers so a stalled host
/// notifier never leaks a background thread indefinitely.
const NOTIFICATION_SUBPROCESS_DEADLINE: std::time::Duration = std::time::Duration::from_secs(10);

/// Send a native desktop OS notification asynchronously (Linux notify-send, WSL PowerShell toast, macOS osascript, Windows PowerShell).
pub fn send_desktop_notification(title: &str, body: &str, _sound: bool) {
    if title.is_empty() && body.is_empty() {
        return;
    }
    // Structural guard: unit tests must never spawn host powershell.exe / notify-send
    // toast notifications or steal Windows focus via WSL interop.
    if cfg!(test) {
        return;
    }
    let title = title.to_string();
    let body = body.to_string();
    std::thread::spawn(move || {
        #[cfg(target_os = "linux")]
        {
            if is_wsl() {
                // WSL: send via PowerShell toast on Windows host.
                // Deliberately do NOT run Linux notify-send here: WSLg does not implement
                // the zwlr_layer_shell_v1 protocol, causing xfce4-notifyd to crash and timeout.
                let ps_script = powershell_toast_script(&title, &body);
                let mut cmd = hidden_powershell_command(&ps_script);
                cmd.stdin(std::process::Stdio::null());
                let _ = hadron_forge::exec::run_bounded(
                    cmd,
                    NOTIFICATION_SUBPROCESS_DEADLINE,
                    "powershell-toast",
                );
            } else {
                // Native Linux desktop (X11 / Wayland): notify-send via DBus.
                // Stdio is nulled so broken notification daemons never pollute the terminal.
                let mut cmd = Command::new("notify-send");
                cmd.args(["-a", "Hadron", &title, &body])
                    .stdin(std::process::Stdio::null())
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null());
                let _ = hadron_forge::exec::run_bounded(
                    cmd,
                    NOTIFICATION_SUBPROCESS_DEADLINE,
                    "notify-send",
                );
            }
        }

        #[cfg(target_os = "macos")]
        {
            let script = format!(
                "display notification \"{}\" with title \"{}\"",
                body.replace('"', "\\\""),
                title.replace('"', "\\\"")
            );
            let mut cmd = Command::new("osascript");
            cmd.args(["-e", &script])
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null());
            let _ = hadron_forge::exec::run_bounded(
                cmd,
                NOTIFICATION_SUBPROCESS_DEADLINE,
                "osascript-notify",
            );
        }

        #[cfg(target_os = "windows")]
        {
            let ps_script = powershell_toast_script(&title, &body);
            let mut cmd = hidden_powershell_command(&ps_script);
            cmd.stdin(std::process::Stdio::null());
            let _ = hadron_forge::exec::run_bounded(
                cmd,
                NOTIFICATION_SUBPROCESS_DEADLINE,
                "powershell-toast",
            );
        }
    });
}

/// Plays a synthesized audio tone asynchronously using platform audio backends (WSL PowerShell Beep, Linux terminal bell/beep, macOS osascript, Windows Console Beep).
fn audio_tone_deadline(duration_ms: u32) -> std::time::Duration {
    let clamped_ms = duration_ms.clamp(10, 5000) as u64;
    std::time::Duration::from_millis(clamped_ms + 5000)
}

pub fn play_audio_tone(freq_hz: u32, duration_ms: u32, volume: f32) {
    if volume <= 0.0 || freq_hz == 0 || duration_ms == 0 {
        return;
    }
    // Structural guard: unit tests must never spawn host powershell.exe / beep / osascript.
    if cfg!(test) {
        return;
    }
    let deadline = audio_tone_deadline(duration_ms);
    std::thread::spawn(move || {
        #[cfg(target_os = "linux")]
        {
            if is_wsl() {
                let script = powershell_beep_script(freq_hz, duration_ms);
                let mut cmd = hidden_powershell_command(&script);
                cmd.stdin(std::process::Stdio::null());
                let _ = hadron_forge::exec::run_bounded(cmd, deadline, "powershell-beep");
            } else {
                let script = format!("beep -f {} -l {} 2>/dev/null || printf '\\a'", freq_hz, duration_ms);
                let mut cmd = Command::new("sh");
                cmd.args(["-c", &script]).stdin(std::process::Stdio::null());
                let _ = hadron_forge::exec::run_bounded(cmd, deadline, "audio-beep");
            }
        }

        #[cfg(target_os = "macos")]
        {
            let mut cmd = Command::new("osascript");
            cmd.args(["-e", "beep"]).stdin(std::process::Stdio::null());
            let _ = hadron_forge::exec::run_bounded(cmd, deadline, "osascript-beep");
        }

        #[cfg(target_os = "windows")]
        {
            let script = powershell_beep_script(freq_hz, duration_ms);
            let mut cmd = hidden_powershell_command(&script);
            cmd.stdin(std::process::Stdio::null());
            let _ = hadron_forge::exec::run_bounded(cmd, deadline, "powershell-beep");
        }
    });
}

/// Escape a value for interpolation inside a PowerShell single-quoted literal (`'...'`).
///
/// In PowerShell, single-quoted strings treat `$()`, backticks, double quotes, and
/// semicolons literally; only `'` can terminate the literal (escaped by doubling `''`),
/// and stripping CR/LF prevents breaking single-line `-Command` invocations.
fn escape_powershell_single_quoted(value: &str) -> String {
    value.replace(['\r', '\n'], "").replace('\'', "''")
}

/// Build the PowerShell `Start-Process -FilePath` script with single-quote- and CR/LF-escaped target.
#[cfg(any(target_os = "linux", test))]
fn powershell_start_process_script(target: &str) -> String {
    format!(
        "Start-Process -FilePath '{}'",
        escape_powershell_single_quoted(target)
    )
}

/// Build the PowerShell `OpenFileDialog` script with single-quote-escaped `InitialDirectory`.
fn powershell_open_file_dialog_script(initial_path: Option<&str>) -> String {
    if let Some(init) = initial_path {
        let escaped = escape_powershell_single_quoted(init);
        format!(
            "Add-Type -AssemblyName System.Windows.Forms; \
             $d = New-Object System.Windows.Forms.OpenFileDialog; \
             $d.InitialDirectory = '{escaped}'; \
             $d.Filter = 'Images|*.png;*.jpg;*.jpeg;*.gif;*.webp;*.bmp|All files|*.*'; \
             if ($d.ShowDialog() -eq 'OK') {{ $d.FileName }}"
        )
    } else {
        "Add-Type -AssemblyName System.Windows.Forms; \
         $d = New-Object System.Windows.Forms.OpenFileDialog; \
         $d.Filter = 'Images|*.png;*.jpg;*.jpeg;*.gif;*.webp;*.bmp|All files|*.*'; \
         if ($d.ShowDialog() -eq 'OK') { $d.FileName }"
            .to_string()
    }
}

/// Build the PowerShell `FolderBrowserDialog` script with single-quote-escaped `SelectedPath`.
fn powershell_folder_browser_dialog_script(initial_path: Option<&str>) -> String {
    if let Some(init) = initial_path {
        let escaped = escape_powershell_single_quoted(init);
        format!(
            "Add-Type -AssemblyName System.Windows.Forms; \
             $d = New-Object System.Windows.Forms.FolderBrowserDialog; \
             $d.Description = 'Select Hadron Workspace Folder'; \
             $d.SelectedPath = '{escaped}'; \
             if ($d.ShowDialog() -eq 'OK') {{ $d.SelectedPath }}"
        )
    } else {
        "Add-Type -AssemblyName System.Windows.Forms; \
         $d = New-Object System.Windows.Forms.FolderBrowserDialog; \
         $d.Description = 'Select Hadron Workspace Folder'; \
         if ($d.ShowDialog() -eq 'OK') { $d.SelectedPath }"
            .to_string()
    }
}

const WSLPATH_DEADLINE: std::time::Duration = std::time::Duration::from_secs(5);

fn run_wslpath(flag: &str, path: &str) -> Option<String> {
    let mut cmd = Command::new("wslpath");
    cmd.arg(flag).arg(path).stdin(std::process::Stdio::null());
    let out = hadron_forge::exec::run_bounded(cmd, WSLPATH_DEADLINE, "wslpath").ok()?;
    if out.timed_out || !out.success() {
        return None;
    }
    let translated = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (!translated.is_empty()).then_some(translated)
}

/// `C:\…` → `/mnt/c/…`. If the translation fails, hand back the raw path rather than
/// lose it — a path we cannot translate is still better than silently nothing.
fn wsl_to_linux(win: String) -> Option<String> {
    run_wslpath("-u", &win).or(Some(win))
}

/// Result of attempting one native OS file/folder picker in a fallback chain.
///
/// Only `Unavailable` (missing binary / spawn failure) advances to the next picker;
/// once a dialog actually launches (`Ok(out)`), its answer (`Selected` or `Cancelled`)
/// is authoritative so cancelling never pops a second dialog.
#[derive(Debug, Clone, PartialEq, Eq)]
enum DialogAttempt {
    Selected(String),
    Cancelled,
    Unavailable,
}

fn classify_dialog_result(result: std::io::Result<(bool, String)>) -> DialogAttempt {
    match result {
        Ok((true, stdout)) => {
            let trimmed = stdout.trim();
            if trimmed.is_empty() {
                DialogAttempt::Cancelled
            } else {
                DialogAttempt::Selected(trimmed.to_string())
            }
        }
        Ok((false, _)) => DialogAttempt::Cancelled,
        Err(_) => DialogAttempt::Unavailable,
    }
}

fn classify_dialog_output(output: std::io::Result<std::process::Output>) -> DialogAttempt {
    classify_dialog_result(output.map(|o| {
        (
            o.status.success(),
            String::from_utf8_lossy(&o.stdout).into_owned(),
        )
    }))
}

/// Evaluate a fallback chain of OS picker dialog attempts lazily.
///
/// Stops immediately on the first launched dialog (`Selected` or `Cancelled`) and only
/// advances to the next picker when the current binary is `Unavailable`.
fn resolve_picker_chain(pickers: &mut [&mut dyn FnMut() -> DialogAttempt]) -> DialogAttempt {
    for picker in pickers {
        match picker() {
            DialogAttempt::Unavailable => continue,
            outcome @ (DialogAttempt::Selected(_) | DialogAttempt::Cancelled) => return outcome,
        }
    }
    DialogAttempt::Unavailable
}

/// A best-effort file picker for environments where gpui's native (XDG desktop portal)
/// dialog is unavailable — most notably WSL, which usually has no `xdg-desktop-portal`
/// running, so `prompt_for_paths` resolves to nothing. Tries a GTK dialog (`zenity`,
/// which works under WSLg), then, under WSL, a native Windows dialog driven through
/// PowerShell and translated back to a Linux path with `wslpath`.
///
/// Returns the chosen path, or `None` if the user cancelled or no picker exists.
/// **Blocking** (waits on the dialog) — must be called on a background thread.
pub(crate) fn fallback_pick_image() -> Option<String> {
    // 1) zenity — a GTK file chooser. If it launches at all, its answer is authoritative
    //    (a path, or `None` on cancel); only a *missing* binary (`Err`) falls through, so
    //    a cancel never pops a second dialog.
    match classify_dialog_output(
        Command::new("zenity")
            .args([
                "--file-selection",
                "--title=Choose avatar image",
                "--file-filter=Images | *.png *.jpg *.jpeg *.gif *.webp *.bmp *.svg",
                "--file-filter=All files | *",
            ])
            .stdin(std::process::Stdio::null())
            .output(),
    ) {
        DialogAttempt::Selected(path) => return Some(path),
        DialogAttempt::Cancelled => return None,
        DialogAttempt::Unavailable => { /* zenity not installed — try the Windows dialog below */ }
    }

    // 2) WSL: drive a native Windows OpenFileDialog through PowerShell, then translate the
    //    returned `C:\…` path to `/mnt/c/…` with `wslpath`.
    let initial_path = if is_wsl() {
        let home = hadron_lattice::user_home_dir()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|| ".".to_string());
        run_wslpath("-w", &home)
    } else {
        None
    };

    let script = powershell_open_file_dialog_script(initial_path.as_deref());
    let mut cmd = hidden_powershell_base_command();
    cmd.args(["-Sta", "-Command", &script])
        .stdin(std::process::Stdio::null());
    let win = cmd
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|s| !s.is_empty())?;
    if cfg!(windows) {
        Some(win)
    } else {
        wsl_to_linux(win)
    }
}

/// A directory picker with the same two fallbacks as [`fallback_pick_image`], for the
/// titlebar's "Open Workspace". Kept separate rather than parameterised because the two
/// dialogs differ in more than a flag — a Windows folder browser is a different class
/// (`FolderBrowserDialog`) than a file dialog, not the same one with another filter.
///
/// **Blocking** — must be called on a background thread.
pub(crate) fn fallback_pick_directory() -> Option<String> {
    pick_directory_at(None)
}

/// Directory picker rooted at an optional starting directory (e.g. a WSL distribution's
/// `$HOME` UNC path `\\wsl.localhost\<distro>\home\<user>`).
///
/// **Blocking** — must be called on a background thread.
pub(crate) fn pick_directory_at(initial_dir: Option<&Path>) -> Option<String> {
    let start_dir = initial_dir
        .map(|p| p.to_string_lossy().to_string())
        .or_else(|| hadron_lattice::user_home_dir().map(|p| p.to_string_lossy().into_owned()))
        .unwrap_or_else(|| ".".to_string());

    if !cfg!(windows) && !start_dir.starts_with(r"\\") {
        // 1) On Linux / WSLg, try zenity, then kdialog only if zenity is not installed.
        //    Once a picker launches (`Ok(out)`), its answer (`Selected` or `Cancelled`) is
        //    authoritative — cancelling must return `None` instead of popping a second dialog.
        let zenity_arg = format!("--filename={}/", start_dir.trim_end_matches('/'));
        let mut try_zenity = || {
            classify_dialog_output(
                Command::new("zenity")
                    .args([
                        "--file-selection",
                        "--directory",
                        "--title=Open workspace",
                        &zenity_arg,
                    ])
                    .stdin(std::process::Stdio::null())
                    .output(),
            )
        };
        let mut try_kdialog = || {
            classify_dialog_output(
                Command::new("kdialog")
                    .args(["--getexistingdirectory", &start_dir, "--title", "Open workspace"])
                    .stdin(std::process::Stdio::null())
                    .output(),
            )
        };
        match resolve_picker_chain(&mut [&mut try_zenity, &mut try_kdialog]) {
            DialogAttempt::Selected(path) => return Some(path),
            DialogAttempt::Cancelled => return None,
            DialogAttempt::Unavailable => {}
        }
    }

    // 3) Windows or WSL: drive a native Windows FolderBrowserDialog through PowerShell.
    let initial_path = if start_dir.starts_with(r"\\") || cfg!(windows) {
        Some(start_dir)
    } else if is_wsl() {
        run_wslpath("-w", &start_dir)
    } else {
        None
    };

    let script = powershell_folder_browser_dialog_script(initial_path.as_deref());
    let mut cmd = hidden_powershell_base_command();
    cmd.args(["-Sta", "-Command", &script])
        .stdin(std::process::Stdio::null());
    let win = cmd
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|s| !s.is_empty())?;
    if cfg!(windows) {
        Some(win)
    } else {
        wsl_to_linux(win)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::tempdir;

    // -- file_url_target: what a clicked link actually carries --

    /// The exact shape a quark posts into the field.
    #[test]
    fn a_file_url_with_a_line_fragment_yields_both() {
        let (path, line) = file_url_target("file:///home/j/src/app/mod.rs#L332").unwrap();
        assert_eq!(path, Path::new("/home/j/src/app/mod.rs"));
        assert_eq!(line, Some(332));
    }

    #[test]
    fn a_file_url_without_a_fragment_has_no_line() {
        let (path, line) = file_url_target("file:///tmp/a.rs").unwrap();
        assert_eq!(path, Path::new("/tmp/a.rs"));
        assert_eq!(line, None);
    }

    #[test]
    fn a_bare_number_fragment_is_a_line_too() {
        assert_eq!(file_url_target("file:///tmp/a.rs#12").unwrap().1, Some(12));
    }

    /// A `#section-heading` anchor is not a line, and must not become one.
    #[test]
    fn a_non_numeric_fragment_is_not_a_line() {
        assert_eq!(file_url_target("file:///tmp/a.md#install").unwrap().1, None);
    }

    /// A malformed escape whose "hex digits" are half a multi-byte char. Slicing the
    /// `&str` here panics; reading the bytes does not. The assertion is secondary —
    /// that this returns at all is the point.
    #[test]
    fn a_malformed_escape_across_a_char_boundary_does_not_panic() {
        let (path, _) = file_url_target("file:///tmp/%aé.rs").unwrap();
        assert_eq!(path, Path::new("/tmp/%aé.rs"));
    }

    #[test]
    fn a_percent_encoded_path_is_decoded() {
        let (path, _) = file_url_target("file:///tmp/my%20notes.md").unwrap();
        assert_eq!(path, Path::new("/tmp/my notes.md"));
    }

    #[test]
    fn wsl_unc_and_verbatim_paths_with_encoded_spaces_decode_and_normalize() {
        let (path, _) = file_url_target(
            r"file://\\?\UNC\wsl.localhost\Ubuntu\home\user\project\assets/screenshots/Screenshot%202026-11-04%20203117.png",
        )
        .unwrap();
        assert_eq!(
            path,
            Path::new(
                r"\\wsl.localhost\Ubuntu\home\user\project\assets\screenshots\Screenshot 2026-11-04 203117.png"
            )
        );
    }

    #[test]
    fn path_to_file_url_and_file_url_target_round_trip_rfc8089_across_platforms() {
        // WSL UNC path -> zero-backslash RFC 8089 `file:////wsl.localhost/...`
        let wsl_url = path_to_file_url(Path::new(
            r"\\wsl.localhost\Ubuntu\home\Jake\dev\hadron\assets/Screenshot (1) #2 [a] 100%?.png",
        ));
        assert_eq!(
            wsl_url,
            "file:////wsl.localhost/Ubuntu/home/Jake/dev/hadron/assets/Screenshot%20%281%29%20%232%20%5Ba%5D%20100%25%3F.png"
        );
        assert!(!wsl_url.contains('\\'), "RFC 8089 file URL must contain zero backslashes");
        let (decoded_wsl, line) = file_url_target(&wsl_url).expect("RFC 8089 WSL URL decodes");
        assert_eq!(
            decoded_wsl,
            Path::new(r"\\wsl.localhost\Ubuntu\home\Jake\dev\hadron\assets\Screenshot (1) #2 [a] 100%?.png")
        );
        assert_eq!(line, None);

        // Windows drive path -> `file:///C:/...` -> normalized `C:\...`
        let win_url = path_to_file_url(Path::new(r"\\?\C:\Users\Jake\My Docs\shot (1).png"));
        assert_eq!(win_url, "file:///C:/Users/Jake/My%20Docs/shot%20%281%29.png");
        let (decoded_win, _) = file_url_target(&win_url).expect("Windows drive URL decodes");
        assert_eq!(decoded_win, Path::new(r"C:\Users\Jake\My Docs\shot (1).png"));

        // POSIX path -> `file:///home/...`
        let posix_url = path_to_file_url(Path::new("/home/jake/my file #1.rs"));
        assert_eq!(posix_url, "file:///home/jake/my%20file%20%231.rs");
        let (decoded_posix, _) = file_url_target(&posix_url).expect("POSIX URL decodes");
        assert_eq!(decoded_posix, Path::new("/home/jake/my file #1.rs"));

        // Legacy CommonMark-mangled single-backslash `\wsl.localhost\` and `\wsl$\` recovery
        let (legacy_wsl, legacy_line) =
            file_url_target(r"file://\wsl.localhost\Ubuntu\home\Jake\dev\hadron\assets/#L12")
                .expect("legacy single-backslash WSL URL recovers");
        assert_eq!(
            legacy_wsl,
            Path::new(r"\\wsl.localhost\Ubuntu\home\Jake\dev\hadron\assets\")
        );
        assert_eq!(legacy_line, Some(12));

        let (legacy_wsl_dollar, _) =
            file_url_target(r"file://\wsl$\Ubuntu\home\Jake\assets/demo.png")
                .expect("legacy single-backslash wsl$ URL recovers");
        assert_eq!(
            legacy_wsl_dollar,
            Path::new(r"\\wsl$\Ubuntu\home\Jake\assets\demo.png")
        );

        // Uppercase scheme support + non-WSL UNC remote host rejection (prevents SMB leaks)
        assert_eq!(
            file_url_target("FILE:///C:/Users/Jake/demo.png"),
            Some((Path::new(r"C:\Users\Jake\demo.png").to_path_buf(), None))
        );
        assert_eq!(
            file_url_target("file:////evil.example/share/secret.png"),
            None
        );
        assert_eq!(
            file_url_target(r"file://\\evil.example\share\secret.png"),
            None
        );
        // Embedded NUL byte (%00) must be rejected so Win32 ShellExecuteW cannot truncate paths.
        assert_eq!(file_url_target("file:///C:/Users/Jake/safe.txt%00.png"), None);
        assert_eq!(
            file_url_target("file:////wsl.localhost/Ubuntu/home/Jake/a%00b.png"),
            None
        );
        // `is_file_url` handles case-insensitivity and short/multi-byte UTF-8 without panicking.
        assert!(is_file_url("file:///tmp/a"));
        assert!(is_file_url("FiLe:///tmp/a"));
        assert!(!is_file_url("éééé"));
        assert!(!is_file_url("https://example.com"));
    }

    #[test]
    fn windows_and_wsl_open_target_normalizers_clean_separators_and_decode_file_urls() {
        // Mixed slashes & verbatim prefixes on Windows/WSL UNC paths
        assert_eq!(
            normalize_windows_open_target(
                r"\\?\UNC\wsl.localhost\Ubuntu\home\Jake\dev\hadron\.hadron/screenshots/paste-01.png"
            ),
            r"\\wsl.localhost\Ubuntu\home\Jake\dev\hadron\.hadron\screenshots\paste-01.png"
        );
        assert_eq!(
            normalize_windows_open_target(r"\\wsl.localhost\Ubuntu\home\Jake\assets/"),
            r"\\wsl.localhost\Ubuntu\home\Jake\assets"
        );
        assert_eq!(
            normalize_windows_open_target(r"\\wsl.localhost\Ubuntu\"),
            r"\\wsl.localhost\Ubuntu\"
        );
        assert_eq!(normalize_windows_open_target(r"C:\"), r"C:\");
        assert_eq!(
            normalize_windows_open_target("file:////wsl.localhost/Ubuntu/home/Jake/assets/a%20b.png#L5"),
            r"\\wsl.localhost\Ubuntu\home\Jake\assets\a b.png"
        );
        assert_eq!(
            normalize_windows_open_target("https://example.com/a/b"),
            "https://example.com/a/b"
        );
        // Rejected remote UNC file:// URL must not be rewritten into a Win32 backslash path.
        assert_eq!(
            normalize_windows_open_target("file:////evil.example/share/secret.png"),
            "file:////evil.example/share/secret.png"
        );
        assert_eq!(
            windows_explorer_select_raw_arg(r"\\wsl.localhost\Ubuntu\home\Jake\My Shot.png"),
            r#"/select,"\\wsl.localhost\Ubuntu\home\Jake\My Shot.png""#
        );
        assert_eq!(
            wsl_explorer_args(r"\\wsl.localhost\Ubuntu\home\Jake\My Shot.png", true),
            vec![
                "/select,".to_string(),
                r"\\wsl.localhost\Ubuntu\home\Jake\My Shot.png".to_string()
            ]
        );
        assert_eq!(
            wsl_explorer_args(r"\\wsl.localhost\Ubuntu\home\Jake\assets", false),
            vec![r"\\wsl.localhost\Ubuntu\home\Jake\assets".to_string()]
        );

        // WSL file:// decoding + fragment stripping + UNC-to-Linux translation
        assert_eq!(
            resolve_wsl_open_file_target("file:///home/jake/Screenshot%20%281%29.png#L10"),
            "/home/jake/Screenshot (1).png"
        );
        assert_eq!(
            resolve_wsl_open_file_target("file:////wsl.localhost/Ubuntu/home/jake/assets/a%20b.png"),
            "/home/jake/assets/a b.png"
        );
        assert_eq!(
            resolve_local_open_target("file:///home/jake/my%20doc.md#L42"),
            "/home/jake/my doc.md"
        );

        // Reveal in file manager is test-isolated and drops rejected remote/NUL file:// URLs.
        let capture = TestHostActionCapture::start();
        open_path_or_url("file:////evil.example/share/secret.png");
        open_path_or_url("file:///C:/Users/Jake/safe.txt%00.png");
        reveal_in_file_manager(Path::new("file:////evil.example/share/secret.png"));
        reveal_in_file_manager(Path::new("/tmp/sample.png"));
        open_path_or_url("/tmp/sample.png");
        assert_eq!(
            capture.take(),
            vec![
                RecordedHostAction::Reveal(std::path::PathBuf::from("/tmp/sample.png")),
                RecordedHostAction::Open("/tmp/sample.png".to_string()),
            ]
        );
    }

    /// The hard requirement: a web link must fall through to the browser, never
    /// reach a code editor.
    #[test]
    fn a_web_url_is_not_a_file_target() {
        assert!(file_url_target("https://example.com/a.rs").is_none());
        assert!(file_url_target("http://example.com").is_none());
        assert!(file_url_target("mailto:a@b.c").is_none());
        // A host component names another machine — we cannot open its files.
        assert!(file_url_target("file://otherbox/tmp/a.rs").is_none());
    }

    #[test]
    fn resolve_file_url_for_workspace_maps_linux_paths_and_strips_worktree_under_wsl_unc() {
        let wsl_ws = Path::new(r"\\wsl.localhost\Ubuntu\home\user\project\.hadron\field.jsonl");
        let url = "file:///home/user/project/.hadron/trees/cli-agy/crates/hadron-chamber/src/pty.rs#L48-L49";
        let (resolved, line) = super::resolve_file_url_for_workspace(url, Some(wsl_ws)).unwrap();
        assert_eq!(
            resolved,
            Path::new(r"\\wsl.localhost\Ubuntu\home\user\project\crates\hadron-chamber\src\pty.rs")
        );
        assert_eq!(line, Some(48));
    }

    // -- editor_argv: each editor spells "at line N" its own way --

    #[test]
    fn system_has_no_opinion_so_the_platform_opener_stays() {
        assert_eq!(editor_argv(&EditorChoice::System, Path::new("/tmp/a.rs"), Some(9)), None);
    }

    #[test]
    fn zed_takes_a_colon_suffix() {
        let (prog, args) = editor_argv(&EditorChoice::Zed, Path::new("/tmp/a.rs"), Some(332)).unwrap();
        assert_eq!(prog, "zed");
        assert_eq!(args, vec!["/tmp/a.rs:332"]);
    }

    #[test]
    fn vscode_and_cursor_need_the_goto_flag() {
        let (prog, args) = editor_argv(&EditorChoice::VsCode, Path::new("/tmp/a.rs"), Some(7)).unwrap();
        assert_eq!((prog.as_str(), args), ("code", vec!["--goto".to_string(), "/tmp/a.rs:7".to_string()]));
        let (prog, args) = editor_argv(&EditorChoice::Cursor, Path::new("/tmp/a.rs"), None).unwrap();
        assert_eq!((prog.as_str(), args), ("cursor", vec!["--goto".to_string(), "/tmp/a.rs".to_string()]));
    }

    /// No line means no `:N` suffix — `zed /tmp/a.rs:` would be a path that does not exist.
    #[test]
    fn no_line_means_no_suffix() {
        let (_, args) = editor_argv(&EditorChoice::Zed, Path::new("/tmp/a.rs"), None).unwrap();
        assert_eq!(args, vec!["/tmp/a.rs"]);
    }

    #[test]
    fn a_custom_command_substitutes_placeholders() {
        let choice = EditorChoice::Custom("kate -l {line} {file}".to_string());
        let (prog, args) = editor_argv(&choice, Path::new("/tmp/a.rs"), Some(4)).unwrap();
        assert_eq!((prog.as_str(), args), ("kate", vec!["-l".to_string(), "4".to_string(), "/tmp/a.rs".to_string()]));
    }

    /// A custom command that never mentions `{file}` still gets the path — otherwise
    /// it would open the editor on nothing.
    #[test]
    fn a_custom_command_without_a_placeholder_appends_the_path() {
        let choice = EditorChoice::Custom("emacs".to_string());
        let (prog, args) = editor_argv(&choice, Path::new("/tmp/a.rs"), Some(4)).unwrap();
        assert_eq!((prog.as_str(), args), ("emacs", vec!["/tmp/a.rs".to_string()]));
    }

    #[test]
    fn a_blank_custom_command_falls_back_to_the_platform() {
        assert_eq!(editor_argv(&EditorChoice::Custom("   ".into()), Path::new("/tmp/a.rs"), None), None);
    }

    #[cfg(unix)]
    #[test]
    fn run_git_list_bounded_returns_none_on_nonzero_and_strips_wsl_noise() {
        let mut ok_cmd = Command::new("sh");
        ok_cmd.args(["-c", "printf 'wsl: Failed to mount\\nsrc/lib.rs\\n'"]);
        assert_eq!(
            run_git_list_bounded(ok_cmd, "test-ok").as_deref(),
            Some("src/lib.rs")
        );

        let mut fail_cmd = Command::new("sh");
        fail_cmd.args(["-c", "exit 1"]);
        assert_eq!(run_git_list_bounded(fail_cmd, "test-fail"), None);
    }

    /// The picker's ladder and the labels are one decision, not two.
    #[test]
    fn every_offered_choice_has_a_label() {
        let labels: Vec<&str> = EDITOR_LADDER.iter().map(|c| c.label()).collect();
        assert_eq!(labels, vec!["System default", "Zed", "VS Code", "Cursor", "Sublime Text"]);
        assert_eq!(EditorChoice::default(), EditorChoice::System);
    }

    #[test]
    fn file_tree_listing_and_opening_work() {
        let dir = tempdir().unwrap();
        let root = dir.path();

        Command::new("git")
            .arg("init")
            .current_dir(root)
            .output()
            .unwrap();

        let test_file = "test.txt";
        fs::write(root.join(test_file), "hello world").unwrap();

        Command::new("git")
            .args(["add", test_file])
            .current_dir(root)
            .output()
            .unwrap();

        let files = list_workspace_files(root, &std::collections::HashSet::new());
        assert_eq!(files, vec![("test.txt".to_string(), false)]);

        let content = read_workspace_file(root, "test.txt");
        assert_eq!(content, Some("hello world".to_string()));
    }

    /// The file tree is a view of the **disk**, not of git's index. When a user deletes
    /// two screenshots and adds five, `git ls-files` still reports the index rather than disk.
    ///
    /// Gitignored files are now surfaced too (rendered muted), flagged `is_ignored = true`,
    /// so this also asserts they appear with the right flag rather than being dropped.
    #[test]
    fn the_file_tree_shows_the_disk_not_the_index() {
        let dir = tempdir().unwrap();
        let root = dir.path();
        Command::new("git")
            .arg("init")
            .current_dir(root)
            .output()
            .unwrap();

        // Tracked and staged, then deleted from the working tree: still in the
        // index, gone from disk — it must NOT be listed.
        fs::write(root.join("deleted.png"), "old").unwrap();
        Command::new("git")
            .args(["add", "deleted.png"])
            .current_dir(root)
            .output()
            .unwrap();
        fs::remove_file(root.join("deleted.png")).unwrap();

        // Never added to git: it must be listed anyway.
        fs::write(root.join("brand-new.png"), "new").unwrap();

        // Ignored: it is now surfaced (muted), flagged is_ignored = true.
        fs::write(root.join(".gitignore"), "ignored.tmp\n").unwrap();
        fs::write(root.join("ignored.tmp"), "noise").unwrap();

        let files = list_workspace_files(root, &std::collections::HashSet::new());
        assert!(
            files.contains(&("brand-new.png".to_string(), false)),
            "an untracked file on disk must appear in the tree (not ignored), got {files:?}"
        );
        assert!(
            !files.iter().any(|(p, _)| p == "deleted.png"),
            "a file deleted from disk must not linger because it is still in the index, got {files:?}"
        );
        assert!(
            files.contains(&("ignored.tmp".to_string(), true)),
            "a gitignored file must now appear flagged as ignored, got {files:?}"
        );
    }

    #[test]
    fn gitignored_non_heavy_directories_are_automatically_expanded() {
        let dir = tempdir().unwrap();
        let root = dir.path();
        Command::new("git")
            .arg("init")
            .current_dir(root)
            .output()
            .unwrap();

        fs::write(root.join(".gitignore"), ".hadron/\ntarget/\n").unwrap();
        fs::create_dir_all(root.join(".hadron/docs/plans")).unwrap();
        fs::write(root.join(".hadron/docs/plans/master.md"), "# Master Plan").unwrap();
        fs::create_dir_all(root.join(".hadron/trees/peer1")).unwrap();
        fs::write(root.join(".hadron/trees/peer1/scratch.txt"), "heavy tree file").unwrap();
        fs::create_dir_all(root.join("target/debug")).unwrap();
        fs::write(root.join("target/debug/app.bin"), "binary").unwrap();

        let files = list_workspace_files(root, &std::collections::HashSet::new());
        // .hadron/docs/plans/master.md is indexed automatically
        assert!(
            files.contains(&(".hadron/docs/plans/master.md".to_string(), true)),
            "internal plans in gitignored non-heavy dirs must be discoverable: {files:?}"
        );
        // Heavy dirs (target/ and .hadron/trees/) remain collapsed
        assert!(
            files.contains(&("target/".to_string(), true)),
            "target/ must remain collapsed: {files:?}"
        );
        assert!(
            !files.contains(&("target/debug/app.bin".to_string(), true)),
            "target inner files must not be traversed: {files:?}"
        );
        assert!(
            files.contains(&(".hadron/trees/".to_string(), true)),
            ".hadron/trees/ must remain collapsed: {files:?}"
        );
        assert!(
            !files.contains(&(".hadron/trees/peer1/scratch.txt".to_string(), true)),
            "heavy subtrees must not be traversed: {files:?}"
        );
    }

    #[test]
    fn insert_builds_folder_nodes_with_children_and_full_paths() {
        // The user's case: an untracked file arrives as its full path (git lists
        // untracked files individually, not collapsed). The folder node MUST exist
        // and MUST carry the child — otherwise expanding it shows nothing.
        let mut root = FileTreeNode::default();
        root.insert("newdir/newfile.txt", false, false);

        let dir = root
            .children
            .get("newdir")
            .expect("intermediate folder node must be created");
        assert!(!dir.is_file, "a folder node is not a file");
        assert_eq!(dir.full_path, "newdir", "folder full_path is its running path");

        let file = dir
            .children
            .get("newfile.txt")
            .expect("the folder must carry its child — this is what expand renders");
        assert!(file.is_file);
        assert_eq!(file.full_path, "newdir/newfile.txt");
    }

    #[test]
    fn every_folder_node_gets_a_distinct_nonempty_full_path() {
        // Regression guard for the id-collision bug: a leaf-only full_path left
        // every folder row sharing the gpui id `tree-row-`.
        let mut root = FileTreeNode::default();
        root.insert("src/app/render.rs", false, false);
        root.insert("crates/lib.rs", false, false);

        let src = &root.children["src"];
        let app = &src.children["app"];
        let crates = &root.children["crates"];
        assert_eq!(src.full_path, "src");
        assert_eq!(app.full_path, "src/app");
        assert_eq!(crates.full_path, "crates");
        // Distinct, non-empty ids for every folder — the collision is impossible now.
        for p in [&src.full_path, &app.full_path, &crates.full_path] {
            assert!(!p.is_empty());
        }
        assert_ne!(src.full_path, crates.full_path);
    }

    #[test]
    fn collapsed_ignored_dir_is_a_childless_leaf() {
        // A wholly-ignored dir arrives collapsed with a trailing slash (is_dir_leaf).
        // It is a folder with no children — correctly nothing to expand.
        let mut root = FileTreeNode::default();
        root.insert("target/", true, true);
        let node = &root.children["target"];
        assert!(!node.is_file);
        assert!(node.is_ignored);
        assert!(node.children.is_empty(), "collapsed dir has no children");
        assert_eq!(node.full_path, "target");
    }

    #[test]
    fn resolve_ignores_marks_a_folder_ignored_only_when_all_children_are() {
        let mut root = FileTreeNode::default();
        root.insert("mixed/tracked.rs", false, false);
        root.insert("mixed/ignored.tmp", true, false);
        root.insert("allignored/a.tmp", true, false);
        root.resolve_ignores();

        assert!(
            !root.children["mixed"].is_ignored,
            "a folder with one tracked child is not ignored"
        );
        assert!(
            root.children["allignored"].is_ignored,
            "a folder whose every child is ignored folds to ignored"
        );
    }

    #[test]
    fn sorted_children_puts_folders_before_files_then_sorts_by_name() {
        let mut root = FileTreeNode::default();
        root.insert("zeta.rs", false, false); // file
        root.insert("alpha/a.rs", false, false); // folder
        root.insert("beta.rs", false, false); // file
        let order: Vec<&str> = sorted_children(&root)
            .into_iter()
            .map(|(name, _)| name.as_str())
            .collect();
        assert_eq!(order, vec!["alpha", "beta.rs", "zeta.rs"]);
    }

    #[test]
    fn read_workspace_file_prevents_directory_traversal() {
        let dir = tempdir().unwrap();
        let root = dir.path();
        let parent = root.parent().unwrap();
        let sibling = parent.join("sibling_dir");
        fs::create_dir_all(&sibling).unwrap();
        fs::write(sibling.join("secret.txt"), "secret data").unwrap();

        // Try reading a file that is outside repo_root using traversal
        let content = read_workspace_file(root, "../sibling_dir/secret.txt");
        assert_eq!(content, None);
    }

    #[test]
    fn read_workspace_file_gitignored_file() {
        let dir = tempdir().unwrap();
        let root = dir.path();
        let target_dir = root.join("target").join("debug");
        fs::create_dir_all(&target_dir).unwrap();
        fs::write(target_dir.join("test.d"), "ignored file content").unwrap();

        let content = read_workspace_file(root, "target/debug/test.d");
        assert_eq!(content, Some("ignored file content".to_string()));
    }

    #[test]
    fn read_workspace_file_relative_root() {
        let content = read_workspace_file(Path::new("."), "Cargo.toml");
        assert!(content.is_some());
        assert!(content.unwrap().contains("hadron"));
    }

    #[test]
    fn read_workspace_file_bounded_rejects_oversized_file() {
        let dir = tempdir().unwrap();
        let root = dir.path();
        fs::write(root.join("exact.txt"), "12345678").unwrap();
        fs::write(root.join("too_big.txt"), "123456789").unwrap();

        assert_eq!(
            read_workspace_file_bounded(root, "exact.txt", 8).as_deref(),
            Some("12345678")
        );
        assert_eq!(read_workspace_file_bounded(root, "too_big.txt", 8), None);
    }

    #[test]
    fn format_file_preview_handles_markdown_and_code_extensions() {
        // Markdown returns verbatim
        assert_eq!(
            format_file_preview("doc.md", "# Hello\nWorld"),
            "# Hello\nWorld"
        );

        // Rust extension wraps in ```rust
        assert_eq!(
            format_file_preview("src/main.rs", "fn main() {}"),
            "```rust\nfn main() {}\n```"
        );

        // CPP extension wraps in ```cpp
        assert_eq!(
            format_file_preview("main.cpp", "int main() {}"),
            "```cpp\nint main() {}\n```"
        );

        // CSS extension wraps in ```css
        assert_eq!(
            format_file_preview("style.css", "body { margin: 0; }"),
            "```css\nbody { margin: 0; }\n```"
        );

        // Mermaid extension wraps in ```mermaid
        assert_eq!(
            format_file_preview("diagram.mermaid", "graph TD\nA --> B"),
            "```mermaid\ngraph TD\nA --> B\n```"
        );
        assert_eq!(
            format_file_preview("flow.mmd", "graph LR\nA --> B"),
            "```mermaid\ngraph LR\nA --> B\n```"
        );

        // Backtick collision expands fence length
        let code_with_backticks = "/// ```\n/// example\n/// ```";
        assert_eq!(
            format_file_preview("lib.rs", code_with_backticks),
            "````rust\n/// ```\n/// example\n/// ```\n````"
        );
    }

    #[test]
    fn test_send_desktop_notification_empty_is_noop_and_script_escapes_quotes() {
        // Empty title + body must early-return without spawning host powershell.exe / notify-send.
        send_desktop_notification("", "", true);
        let script = powershell_toast_script("Hadron's Swarm", "Don't steal focus");
        assert!(script.contains("Hadron''s Swarm"));
        assert!(script.contains("Don''t steal focus"));
        let cmd = hidden_powershell_command(&script);
        assert_eq!(cmd.get_program(), "powershell.exe");
        let args: Vec<String> = cmd
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            &args[..4],
            &["-NoProfile", "-WindowStyle", "Hidden", "-Command"]
        );
    }

    #[test]
    fn test_is_wsl_and_open_path_or_url_no_panic() {
        let _ = is_wsl();
        // Empty target should early-return without doing anything
        open_path_or_url("");
        open_path_or_url("   ");
    }

    #[test]
    fn test_copy_to_system_clipboard_empty_is_noop() {
        // Empty input must early-return without spawning clip.exe / powershell.exe
        // or overwriting the user's host clipboard during cargo test.
        copy_to_system_clipboard("");
    }

    #[test]
    fn test_play_audio_tone_early_returns_and_beep_script_clamps() {
        // Zero volume, frequency, or duration must early-return without spawning host powershell.exe.
        play_audio_tone(0, 0, 0.0);
        play_audio_tone(880, 50, 0.0);
        play_audio_tone(0, 50, 0.5);
        play_audio_tone(880, 0, 0.5);
        assert_eq!(powershell_beep_script(10, 1), "[Console]::Beep(37, 10)");
        assert_eq!(powershell_beep_script(880, 50), "[Console]::Beep(880, 50)");
        assert_eq!(
            powershell_beep_script(99999, 99999),
            "[Console]::Beep(32767, 5000)"
        );
        assert_eq!(audio_tone_deadline(1), std::time::Duration::from_millis(5010));
        assert_eq!(audio_tone_deadline(50), std::time::Duration::from_millis(5050));
        assert_eq!(audio_tone_deadline(99999), std::time::Duration::from_millis(10000));
    }

    #[test]
    fn test_host_interop_spawners_are_structurally_noops_under_cfg_test() {
        // Non-empty inputs must return immediately under cfg(test) without spawning
        // host powershell.exe / clip.exe / notify-send / browser processes.
        send_desktop_notification("Hadron Test", "Must not spawn host toast", true);
        copy_to_system_clipboard("must-not-overwrite-host-clipboard");
        play_audio_tone(880, 50, 0.5);
        open_path_or_url("https://example.invalid/hadron-test");
        assert_eq!(
            NOTIFICATION_SUBPROCESS_DEADLINE,
            std::time::Duration::from_secs(10)
        );
    }

    #[test]
    fn test_detect_display_environment() {
        let env = detect_display_environment();
        assert!(!env.server.is_empty());
        assert!(!env.layer_shell_status.is_empty());
        assert!(!env.notification_backend.is_empty());
        assert!(!env.graphics_pipeline.is_empty());
    }

    #[test]
    fn workspace_file_operations_enforce_jail_and_crud() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let root = tmp.path();

        // Reject traversal and .git modification
        assert!(validate_workspace_rel_path(root, "../outside.txt").is_err());
        assert!(validate_workspace_rel_path(root, "src/../../outside.txt").is_err());
        assert!(validate_workspace_rel_path(root, ".git/config").is_err());
        assert!(validate_workspace_rel_path(root, "").is_err());

        // Create folder and file
        let dir = create_workspace_dir(root, "src/components").expect("create dir");
        assert!(dir.is_dir());
        let file = create_workspace_file(root, "src/components/button.rs").expect("create file");
        assert!(file.is_file());
        std::fs::write(&file, "pub struct Button;").unwrap();

        // Duplicate item creates `-copy` suffix
        let dup1 = duplicate_workspace_item(root, "src/components/button.rs").expect("dup 1");
        assert_eq!(dup1, "src/components/button-copy.rs");
        let dup2 = duplicate_workspace_item(root, "src/components/button.rs").expect("dup 2");
        assert_eq!(dup2, "src/components/button-copy-2.rs");

        // Rename item
        let renamed =
            rename_workspace_item(root, "src/components/button-copy-2.rs", "src/components/icon.rs")
                .expect("rename");
        assert!(renamed.is_file());

        // Copy and Move into root
        let copied =
            copy_or_move_workspace_item(root, "src/components/icon.rs", "", false).expect("copy");
        assert_eq!(copied, "icon.rs");

        // Delete item
        delete_workspace_item(root, "icon.rs").expect("delete file");
        assert!(!root.join("icon.rs").exists());
    }

    #[test]
    fn resolve_gluon_spawn_target_falls_back_to_local_binary_for_local_path() {
        let local_field = Path::new("/tmp/hadron-test/.hadron/field.jsonl");
        let (prog, args) = resolve_gluon_spawn_target(local_field);
        assert_eq!(prog, resolve_gluon_binary());
        assert_eq!(args, vec![local_field.to_string_lossy().into_owned()]);

        // And for a WSL UNC path on Windows when HADRON_WSL_GLUON is not set,
        // resolve_gluon_spawn_target must use the local Windows hadron-gluon.exe
        // so Windows Credential Manager and Windows host CLIs work out of the box.
        let wsl_field = Path::new(r"\\wsl.localhost\Ubuntu\home\user\project\.hadron\field.jsonl");
        let (wsl_prog, wsl_args) = resolve_gluon_spawn_target(wsl_field);
        assert_eq!(wsl_prog, resolve_gluon_binary());
        assert_eq!(wsl_args, vec![wsl_field.to_string_lossy().into_owned()]);
    }

    #[test]
    fn list_workspace_files_expands_non_heavy_ignored_dirs_and_collapses_heavy_ones() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let root = tmp.path();

        Command::new("git")
            .args(["init", "-q"])
            .current_dir(root)
            .status()
            .expect("git init");

        std::fs::write(
            root.join(".gitignore"),
            ".hadron/\nassets/screenshots/\ntarget/\ncrates/gpui-component/\n",
        )
        .unwrap();

        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(root.join("src/main.rs"), "fn main() {}").unwrap();

        std::fs::create_dir_all(root.join(".hadron/assets")).unwrap();
        std::fs::write(root.join(".hadron/assets/shot.png"), "png").unwrap();

        std::fs::create_dir_all(root.join(".hadron/trees/worker")).unwrap();
        std::fs::write(root.join(".hadron/trees/worker/file.rs"), "heavy").unwrap();

        std::fs::create_dir_all(root.join("assets/screenshots")).unwrap();
        std::fs::write(root.join("assets/screenshots/ui.png"), "png").unwrap();

        std::fs::create_dir_all(root.join("target/debug")).unwrap();
        std::fs::write(root.join("target/debug/bin"), "bin").unwrap();

        std::fs::create_dir_all(root.join("crates/gpui-component/src")).unwrap();
        std::fs::write(root.join("crates/gpui-component/src/lib.rs"), "vendor").unwrap();

        let expanded = std::collections::HashSet::new();
        let files = list_workspace_files(root, &expanded);

        assert!(files.contains(&("src/main.rs".to_string(), false)));
        assert!(files.contains(&(".hadron/".to_string(), true)));
        assert!(files.contains(&(".hadron/assets/".to_string(), true)));
        assert!(files.contains(&(".hadron/assets/shot.png".to_string(), true)));
        assert!(files.contains(&("assets/screenshots/ui.png".to_string(), true)));

        // Heavy directories are collapsed, not expanded into individual files
        assert!(files.contains(&("target/".to_string(), true)));
        assert!(!files.iter().any(|(p, _)| p == "target/debug/bin"));
        assert!(!files.iter().any(|(p, _)| p == ".hadron/trees/worker/file.rs"));
        assert!(!files.iter().any(|(p, _)| p == "crates/gpui-component/src/lib.rs"));
    }

    #[test]
    fn powershell_picker_scripts_escape_single_quotes_and_newlines() {
        let hostile = "C:\\Users\\O'Brien\\'; Start-Process calc; $(whoami)\r\n`id`";
        let open_script = powershell_open_file_dialog_script(Some(hostile));
        assert!(
            open_script.contains(
                "$d.InitialDirectory = 'C:\\Users\\O''Brien\\''; Start-Process calc; $(whoami)`id`';"
            ),
            "unexpected OpenFileDialog script: {open_script}"
        );
        assert!(!open_script.contains('\n') && !open_script.contains('\r'));

        let folder_script = powershell_folder_browser_dialog_script(Some(hostile));
        assert!(
            folder_script.contains(
                "$d.SelectedPath = 'C:\\Users\\O''Brien\\''; Start-Process calc; $(whoami)`id`';"
            ),
            "unexpected FolderBrowserDialog script: {folder_script}"
        );
        assert!(!folder_script.contains('\n') && !folder_script.contains('\r'));

        let no_init_open = powershell_open_file_dialog_script(None);
        assert!(!no_init_open.contains("InitialDirectory"));
        let no_init_folder = powershell_folder_browser_dialog_script(None);
        assert!(!no_init_folder.contains("SelectedPath ="));

        let start_script = powershell_start_process_script(hostile);
        assert_eq!(
            start_script,
            "Start-Process -FilePath 'C:\\Users\\O''Brien\\''; Start-Process calc; $(whoami)`id`'"
        );
        assert!(!start_script.contains('\n') && !start_script.contains('\r'));
    }

    #[test]
    fn dialog_picker_chain_stops_on_cancel_and_falls_through_only_when_unavailable() {
        assert_eq!(
            classify_dialog_result(Ok((true, "  /home/user/proj\n".to_string()))),
            DialogAttempt::Selected("/home/user/proj".to_string())
        );
        assert_eq!(
            classify_dialog_result(Ok((true, "   \n".to_string()))),
            DialogAttempt::Cancelled
        );
        assert_eq!(
            classify_dialog_result(Ok((false, String::new()))),
            DialogAttempt::Cancelled
        );
        assert_eq!(
            classify_dialog_result(Err(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "missing"
            ))),
            DialogAttempt::Unavailable
        );

        // Cancelling zenity stops immediately without invoking kdialog or PowerShell.
        {
            let mut kdialog_calls = 0usize;
            let mut ps_calls = 0usize;
            let mut zenity_cancel = || DialogAttempt::Cancelled;
            let mut kdialog = || {
                kdialog_calls += 1;
                DialogAttempt::Selected("/should/not/run".to_string())
            };
            let mut ps = || {
                ps_calls += 1;
                DialogAttempt::Selected("/should/not/run".to_string())
            };
            let outcome = resolve_picker_chain(&mut [&mut zenity_cancel, &mut kdialog, &mut ps]);
            assert_eq!(outcome, DialogAttempt::Cancelled);
            assert_eq!(kdialog_calls, 0);
            assert_eq!(ps_calls, 0);
        }

        // Missing zenity advances to kdialog; cancelling kdialog stops before PowerShell.
        {
            let mut kdialog_calls = 0usize;
            let mut ps_calls = 0usize;
            let mut zenity_missing = || DialogAttempt::Unavailable;
            let mut kdialog_cancel = || {
                kdialog_calls += 1;
                DialogAttempt::Cancelled
            };
            let mut ps = || {
                ps_calls += 1;
                DialogAttempt::Selected("/should/not/run".to_string())
            };
            let outcome =
                resolve_picker_chain(&mut [&mut zenity_missing, &mut kdialog_cancel, &mut ps]);
            assert_eq!(outcome, DialogAttempt::Cancelled);
            assert_eq!(kdialog_calls, 1);
            assert_eq!(ps_calls, 0);
        }

        // Missing zenity + missing kdialog falls through to the third picker.
        {
            let mut ps_calls = 0usize;
            let mut zenity_missing = || DialogAttempt::Unavailable;
            let mut kdialog_missing = || DialogAttempt::Unavailable;
            let mut ps_ok = || {
                ps_calls += 1;
                DialogAttempt::Selected("/mnt/c/proj".to_string())
            };
            let outcome =
                resolve_picker_chain(&mut [&mut zenity_missing, &mut kdialog_missing, &mut ps_ok]);
            assert_eq!(outcome, DialogAttempt::Selected("/mnt/c/proj".to_string()));
            assert_eq!(ps_calls, 1);
        }

        // All unavailable reports Unavailable.
        {
            let mut zenity_missing = || DialogAttempt::Unavailable;
            let mut kdialog_missing = || DialogAttempt::Unavailable;
            let mut ps_missing = || DialogAttempt::Unavailable;
            assert_eq!(
                resolve_picker_chain(&mut [
                    &mut zenity_missing,
                    &mut kdialog_missing,
                    &mut ps_missing
                ]),
                DialogAttempt::Unavailable
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn wait_child_bounded_handles_success_failure_and_timeout() {
        let mut ok_cmd = Command::new("sh");
        ok_cmd.args(["-c", "cat >/dev/null"]);
        assert!(pipe_stdin_and_wait_bounded(
            &mut ok_cmd,
            b"hello clipboard",
            std::time::Duration::from_secs(2)
        ));

        let mut fail_cmd = Command::new("sh");
        fail_cmd.args(["-c", "exit 7"]);
        assert!(!pipe_stdin_and_wait_bounded(
            &mut fail_cmd,
            b"",
            std::time::Duration::from_secs(2)
        ));

        let start = std::time::Instant::now();
        let mut hang_cmd = Command::new("sleep");
        hang_cmd.arg("30");
        assert!(!pipe_stdin_and_wait_bounded(
            &mut hang_cmd,
            b"",
            std::time::Duration::from_millis(250)
        ));
        assert!(
            start.elapsed() < std::time::Duration::from_secs(5),
            "bounded child wait must terminate hung processes promptly"
        );
    }

    #[cfg(feature = "gui")]
    #[test]
    fn load_workspace_file_preview_classifies_gif_png_binary_text_truncation_and_jail() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();

        // 1. GIF89a (like assets/demo.gif) -> Image with probed dimensions
        let mut gif = Vec::from(&b"GIF89a"[..]);
        gif.extend_from_slice(&640u16.to_le_bytes());
        gif.extend_from_slice(&360u16.to_le_bytes());
        gif.extend_from_slice(&[0u8; 16]);
        std::fs::create_dir_all(root.join("assets")).unwrap();
        std::fs::write(root.join("assets/demo.gif"), &gif).unwrap();

        let gif_preview =
            load_workspace_file_preview(root, "assets/demo.gif").expect("gif preview");
        assert_eq!(gif_preview.rel_path, "assets/demo.gif");
        match &gif_preview.kind {
            WorkspaceFilePreviewKind::Image {
                abs_path,
                byte_len,
                dimensions,
                format_label,
            } => {
                assert!(abs_path.ends_with("assets/demo.gif"));
                assert_eq!(*byte_len, gif.len() as u64);
                assert_eq!(*dimensions, Some((640, 360)));
                assert_eq!(*format_label, "GIF");
            }
            other => panic!("expected Image preview for GIF, got {other:?}"),
        }

        // 2. Non-image binary (NUL bytes & invalid UTF-8) -> Binary
        std::fs::write(root.join("blob.wasm"), b"\x00asm\x01\x00\x00\x00").unwrap();
        let bin_preview = load_workspace_file_preview(root, "blob.wasm").expect("binary preview");
        match &bin_preview.kind {
            WorkspaceFilePreviewKind::Binary {
                byte_len,
                ext_label,
                ..
            } => {
                assert_eq!(*byte_len, 8);
                assert_eq!(ext_label, "WASM");
            }
            other => panic!("expected Binary preview, got {other:?}"),
        }

        // 3. Invalid UTF-8 without NUL bytes -> Binary (not error)
        std::fs::write(root.join("raw.dat"), [0xFF, 0xFE, 0xFD, 0xFC]).unwrap();
        let bad_utf8 = load_workspace_file_preview(root, "raw.dat").expect("bad utf8 preview");
        assert!(matches!(
            bad_utf8.kind,
            WorkspaceFilePreviewKind::Binary { .. }
        ));

        // 4. UTF-8 text larger than MAX_TEXT_PREVIEW_BYTES ending mid-multibyte char -> truncated cleanly
        let mut huge = "a".repeat(MAX_TEXT_PREVIEW_BYTES - 1);
        huge.push('\u{1F680}'); // 4-byte UTF-8 char straddling the 512 KiB boundary
        huge.push_str("\ntail\n");
        std::fs::write(root.join("huge.log"), huge.as_bytes()).unwrap();
        let text_preview = load_workspace_file_preview(root, "huge.log").expect("huge preview");
        match &text_preview.kind {
            WorkspaceFilePreviewKind::Text {
                content,
                byte_len,
                line_count,
                truncated,
            } => {
                assert!(*truncated, "large text file must mark truncated=true");
                assert_eq!(*byte_len, huge.len() as u64);
                assert_eq!(content.len(), MAX_TEXT_PREVIEW_BYTES - 1);
                assert_eq!(*line_count, 1);
            }
            other => panic!("expected truncated Text preview, got {other:?}"),
        }

        // 5. Path traversal outside repo root and directories are rejected
        let outside = tempfile::NamedTempFile::new().expect("outside file");
        std::fs::write(outside.path(), "secret").unwrap();
        let traversal = format!("../{}", outside.path().file_name().unwrap().to_string_lossy());
        assert!(
            load_workspace_file_preview(root, &traversal).is_none(),
            "path traversal outside repo_root must be rejected"
        );
        assert!(
            load_workspace_file_preview(root, "assets").is_none(),
            "directory targets must be rejected"
        );

        // 6. Rebind renamed file and parent directory paths
        let mut rebound = gif_preview;
        assert!(rebound.rebind_renamed_path("assets", "media", root));
        assert_eq!(rebound.rel_path, "media/demo.gif");
        assert!(rebound.abs_path(root).ends_with("media/demo.gif"));
        assert!(!rebound.rebind_renamed_path("other", "renamed", root));
    }

    #[test]
    fn probe_gluon_running_detects_missing_stale_non_gluon_pid_and_flocked_lock() {
        let dir = tempfile::tempdir().expect("tempdir");
        assert!(
            !probe_gluon_running(dir.path()),
            "missing gluon.lock must report not running"
        );

        let lock_path = dir.path().join("gluon.lock");
        std::fs::write(&lock_path, "999999999\nextra-line\n").expect("write stale pid");
        assert_eq!(read_lock_pid(&lock_path), Some(999_999_999));
        assert!(
            !probe_gluon_running(dir.path()),
            "dead PID without flock must report not running"
        );

        // Current test process is not named `hadron-gluon`, so PID-reuse protection must reject it.
        std::fs::write(&lock_path, format!("{}\n", std::process::id())).expect("write own pid");
        assert!(
            !probe_gluon_running(dir.path()),
            "live non-gluon PID without flock must not report gluon running"
        );

        #[cfg(unix)]
        {
            use std::os::unix::io::AsRawFd;
            let lock_file = std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(&lock_path)
                .expect("open lock file");
            assert_eq!(
                unsafe { libc::flock(lock_file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) },
                0,
                "acquire exclusive flock on gluon.lock"
            );
            assert!(
                probe_gluon_running(dir.path()),
                "exclusively flocked gluon.lock must report running"
            );
            assert_eq!(
                unsafe { libc::flock(lock_file.as_raw_fd(), libc::LOCK_UN) },
                0,
                "unlock gluon.lock before drop"
            );
            drop(lock_file);
            assert!(
                !probe_gluon_running(dir.path()),
                "unlocked gluon.lock must report not running"
            );
        }
    }

    #[test]
    fn read_lock_pid_rejects_oversized_lock_file() {
        let dir = tempfile::tempdir().expect("tempdir");
        let lock_path = dir.path().join("gluon.lock");

        std::fs::write(&lock_path, "4242\n").expect("write normal pid");
        assert_eq!(read_lock_pid(&lock_path), Some(4242));

        let mut oversized = String::from("4242\n");
        oversized.push_str(&"x".repeat(MAX_LOCK_PID_BYTES));
        assert!(oversized.len() > MAX_LOCK_PID_BYTES);
        std::fs::write(&lock_path, &oversized).expect("write oversized lock");
        assert_eq!(
            read_lock_pid(&lock_path),
            None,
            "oversized gluon.lock must return None rather than reading unbounded data"
        );
    }
}


