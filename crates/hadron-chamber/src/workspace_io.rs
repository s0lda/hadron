//! Non-UI synchronous workspace I/O helpers for `hadron-chamber`.
//!
//! Keeps directory walks, metadata fingerprinting, disk-cache reads/writes,
//! Nucleus remediation, schedule file mutations, and custom skill CRUD out of
//! `app/render/` and `app/settings/` so callers invoke them exclusively from
//! background executors (`cx.background_executor()`, `FieldPoll`, `WorkspaceScan`).

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};

pub const VISUALIZER_GRAPHS_CACHE_VERSION: u32 = 2;

const FNV_OFFSET_BASIS: u64 = 0xcbf29ce484222325;
const FNV_PRIME: u64 = 0x00000100000001b3;

fn fnv1a_update(mut hash: u64, bytes: &[u8]) -> u64 {
    for &b in bytes {
        hash ^= b as u64;
        hash = hash.wrapping_mul(FNV_PRIME);
    }
    hash
}

fn collect_rs_entries_meta(
    dir: &std::path::Path,
    rel_prefix: &str,
    out: &mut Vec<(String, u64, u128)>,
) {
    let Ok(read_dir) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in read_dir.flatten() {
        let file_name = entry.file_name();
        let Some(name_str) = file_name.to_str() else {
            continue;
        };
        if name_str.starts_with('.') {
            continue;
        }
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        let rel = format!("{}/{}", rel_prefix, name_str);
        if file_type.is_dir() {
            collect_rs_entries_meta(&entry.path(), &rel, out);
        } else if file_type.is_file() && name_str.ends_with(".rs") {
            if let Ok(meta) = entry.metadata() {
                let mtime = meta
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|d| d.as_nanos())
                    .unwrap_or(0);
                out.push((rel, meta.len(), mtime));
            }
        }
    }
}

/// Computes a fast, deterministic 64-bit metadata fingerprint across `Cargo.toml`,
/// `crates/*/Cargo.toml`, and `crates/*/src/**/*.rs` without reading file contents.
pub fn compute_crate_graph_fingerprint(repo_root: &std::path::Path) -> u64 {
    let mut entries_meta: Vec<(String, u64, u128)> = Vec::new();

    let root_cargo = repo_root.join("Cargo.toml");
    if let Ok(meta) = std::fs::metadata(&root_cargo) {
        let mtime = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        entries_meta.push(("Cargo.toml".to_string(), meta.len(), mtime));
    }

    let crates_dir = repo_root.join("crates");
    if let Ok(read_dir) = std::fs::read_dir(&crates_dir) {
        for entry in read_dir.flatten() {
            let file_name = entry.file_name();
            let Some(dir_name) = file_name.to_str() else {
                continue;
            };
            if dir_name.is_empty() || dir_name.starts_with('.') || dir_name == "gpui-component" {
                continue;
            }
            let dir_path = entry.path();
            if !dir_path.is_dir() {
                continue;
            }
            let cargo_toml = dir_path.join("Cargo.toml");
            if let Ok(meta) = std::fs::metadata(&cargo_toml) {
                let mtime = meta
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|d| d.as_nanos())
                    .unwrap_or(0);
                entries_meta.push((format!("crates/{}/Cargo.toml", dir_name), meta.len(), mtime));
                let src_dir = dir_path.join("src");
                if src_dir.is_dir() {
                    collect_rs_entries_meta(
                        &src_dir,
                        &format!("crates/{}/src", dir_name),
                        &mut entries_meta,
                    );
                }
            }
        }
    }

    entries_meta.sort_by(|a, b| a.0.cmp(&b.0));

    let mut hash = fnv1a_update(FNV_OFFSET_BASIS, &VISUALIZER_GRAPHS_CACHE_VERSION.to_le_bytes());
    for (rel, len, mtime) in entries_meta {
        hash = fnv1a_update(hash, rel.as_bytes());
        hash = fnv1a_update(hash, &[0xff]);
        hash = fnv1a_update(hash, &len.to_le_bytes());
        hash = fnv1a_update(hash, &mtime.to_le_bytes());
    }
    hash
}

/// Computes a fast, deterministic 64-bit metadata fingerprint across `.hadron/nucleus/index.md`,
/// `.hadron/nucleus/features.md`, `.hadron/nucleus/invariants/*.md`, and `.hadron/nucleus/notes/*.md`
/// using directory entry metadata.
pub fn compute_nucleus_graph_fingerprint(repo_root: &std::path::Path) -> u64 {
    let nucleus_dir = repo_root.join(".hadron").join("nucleus");
    let mut entries_meta: Vec<(String, u64, u128)> = Vec::new();

    for root_doc in ["index.md", "features.md", "invariants.md"] {
        let doc_path = nucleus_dir.join(root_doc);
        if let Ok(meta) = std::fs::metadata(&doc_path) {
            let mtime = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            entries_meta.push((root_doc.to_string(), meta.len(), mtime));
        }
    }

    for subdir in ["notes", "invariants"] {
        let dir_path = nucleus_dir.join(subdir);
        if let Ok(read_dir) = std::fs::read_dir(&dir_path) {
            for entry in read_dir.flatten() {
                let file_name = entry.file_name();
                let Some(name_str) = file_name.to_str() else {
                    continue;
                };
                if !name_str.ends_with(".md") {
                    continue;
                }
                if let Ok(meta) = entry.metadata() {
                    let mtime = meta
                        .modified()
                        .ok()
                        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                        .map(|d| d.as_nanos())
                        .unwrap_or(0);
                    entries_meta.push((format!("{}/{}", subdir, name_str), meta.len(), mtime));
                }
            }
        }
    }

    entries_meta.sort_by(|a, b| a.0.cmp(&b.0));

    let mut hash = fnv1a_update(FNV_OFFSET_BASIS, &VISUALIZER_GRAPHS_CACHE_VERSION.to_le_bytes());
    for (rel, len, mtime) in entries_meta {
        hash = fnv1a_update(hash, rel.as_bytes());
        hash = fnv1a_update(hash, &[0xff]);
        hash = fnv1a_update(hash, &len.to_le_bytes());
        hash = fnv1a_update(hash, &mtime.to_le_bytes());
    }
    hash
}

/// Lavapipe-cached workspace crates & intra-crate modules topology graph.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CachedCrateGraph {
    pub topology: hadron_forge::topology::WorkspaceTopologyGraph,
    pub crate_layers: BTreeMap<String, usize>,
    pub direct_modified_crates: HashSet<String>,
    pub downstream_impacted_crates: HashSet<String>,
    pub crate_positions: HashMap<String, (f32, f32)>,
}

impl CachedCrateGraph {
    pub fn build(repo_root: &std::path::Path) -> Self {
        let topology = hadron_forge::topology::WorkspaceTopologyGraph::from_workspace(repo_root);
        let crate_layers = topology.compute_crate_layers();

        let direct_modified_crates = HashSet::new();
        let mut downstream_impacted_crates = HashSet::new();

        for edge in &topology.edges {
            if edge.relation == "depends_on" && direct_modified_crates.contains(&edge.target_id) {
                downstream_impacted_crates.insert(edge.source_id.clone());
            }
        }

        let mut layer_groups: BTreeMap<usize, Vec<String>> = BTreeMap::new();
        for node in &topology.nodes {
            if let hadron_forge::topology::TopologyNode::Crate { name, .. } = node {
                let layer_ix = crate_layers.get(name).copied().unwrap_or(0);
                layer_groups.entry(layer_ix).or_default().push(name.clone());
            }
        }

        let mut crate_positions = HashMap::new();
        for (layer_ix, mut crates_in_layer) in layer_groups {
            crates_in_layer.sort();
            let y_pos = 100.0 + (layer_ix as f32 * 130.0);
            let count = crates_in_layer.len();
            let row_span = (count.saturating_sub(1) as f32) * 220.0;
            let start_x = 400.0 - row_span * 0.5;
            for (idx, crate_name) in crates_in_layer.into_iter().enumerate() {
                let x_pos = start_x + (idx as f32 * 220.0);
                crate_positions.insert(crate_name, (x_pos, y_pos));
            }
        }

        Self {
            topology,
            crate_layers,
            direct_modified_crates,
            downstream_impacted_crates,
            crate_positions,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ForceNode {
    pub slug: String,
    pub x: f32,
    pub y: f32,
    pub vx: f32,
    pub vy: f32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ForceEdge {
    pub source: String,
    pub target: String,
}

#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct ForceDirectedGraph {
    pub nodes: HashMap<String, ForceNode>,
    pub edges: Vec<ForceEdge>,
}

impl ForceDirectedGraph {
    pub fn new() -> Self {
        Self {
            nodes: HashMap::new(),
            edges: Vec::new(),
        }
    }

    pub fn add_node(&mut self, slug: impl Into<String>, x: f32, y: f32) {
        let s = slug.into();
        self.nodes.insert(
            s.clone(),
            ForceNode {
                slug: s,
                x,
                y,
                vx: 0.0,
                vy: 0.0,
            },
        );
    }

    pub fn add_edge(&mut self, source: impl Into<String>, target: impl Into<String>) {
        self.edges.push(ForceEdge {
            source: source.into(),
            target: target.into(),
        });
    }

    /// Advances the spring-embedder physical simulation by one tick.
    pub fn step_simulation(&mut self, repulsion_k: f32, attraction_k: f32, damping: f32) {
        let slugs: Vec<String> = self.nodes.keys().cloned().collect();

        // 1. Repulsive forces between all node pairs
        for i in 0..slugs.len() {
            for j in (i + 1)..slugs.len() {
                let n1 = &self.nodes[&slugs[i]];
                let n2 = &self.nodes[&slugs[j]];

                let dx = n2.x - n1.x;
                let dy = n2.y - n1.y;
                let dist_sq = (dx * dx + dy * dy).max(1.0);
                let dist = dist_sq.sqrt();

                let force = repulsion_k / dist_sq;
                let fx = (dx / dist) * force;
                let fy = (dy / dist) * force;

                if let Some(node1) = self.nodes.get_mut(&slugs[i]) {
                    node1.vx -= fx;
                    node1.vy -= fy;
                }
                if let Some(node2) = self.nodes.get_mut(&slugs[j]) {
                    node2.vx += fx;
                    node2.vy += fy;
                }
            }
        }

        // 2. Attractive forces along edges (Hooke's law with ideal rest length so linked nodes don't collapse to 0)
        const IDEAL_EDGE_LEN: f32 = 55.0;
        for edge in &self.edges {
            if let (Some(n1), Some(n2)) = (self.nodes.get(&edge.source), self.nodes.get(&edge.target))
            {
                let dx = n2.x - n1.x;
                let dy = n2.y - n1.y;
                let dist = (dx * dx + dy * dy).sqrt().max(1.0);

                let force = (dist - IDEAL_EDGE_LEN).max(0.0) * attraction_k;
                let fx = (dx / dist) * force;
                let fy = (dy / dist) * force;

                if let Some(node1) = self.nodes.get_mut(&edge.source) {
                    node1.vx += fx;
                    node1.vy += fy;
                }
                if let Some(node2) = self.nodes.get_mut(&edge.target) {
                    node2.vx -= fx;
                    node2.vy -= fy;
                }
            }
        }

        // 3. Centering gravity toward (400.0, 300.0) so orphan/disconnected nodes stay compact
        //    and Apply velocity + damping
        const CENTER_X: f32 = 400.0;
        const CENTER_Y: f32 = 300.0;
        const GRAVITY_K: f32 = 0.035;
        for node in self.nodes.values_mut() {
            node.vx += (CENTER_X - node.x) * GRAVITY_K;
            node.vy += (CENTER_Y - node.y) * GRAVITY_K;
            node.x += node.vx;
            node.y += node.vy;
            node.vx *= damping;
            node.vy *= damping;
        }
    }
}

/// Lavapipe-cached Nucleus Graph topology and layout calculation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CachedNucleusGraph {
    pub nodes: BTreeMap<String, hadron_forge::nucleus_graph::NucleusNode>,
    pub dead_links: Vec<(String, String)>,
    pub orphaned_notes: Vec<String>,
    pub force_graph: ForceDirectedGraph,
    pub positions: HashMap<String, (f32, f32)>,
    #[serde(default)]
    pub note_bodies: HashMap<String, String>,
}

/// On-disk cache for `Dependencies` (`CachedCrateGraph`) and `Nucleus Graph` (`CachedNucleusGraph`)
/// stored at `.hadron/cache/visualizer_graphs.json` for instant startup hydration while Hadron
/// checks for workspace changes in the background.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct VisualizerGraphsDiskCache {
    #[serde(default)]
    pub version: u32,
    #[serde(default)]
    pub crate_fingerprint: Option<u64>,
    #[serde(default)]
    pub crate_graph: Option<CachedCrateGraph>,
    #[serde(default)]
    pub nucleus_fingerprint: Option<u64>,
    #[serde(default)]
    pub nucleus_graph: Option<CachedNucleusGraph>,
}

impl VisualizerGraphsDiskCache {
    pub fn cache_path(repo_root: &std::path::Path) -> std::path::PathBuf {
        repo_root
            .join(".hadron")
            .join("cache")
            .join("visualizer_graphs.json")
    }

    pub fn load(repo_root: &std::path::Path) -> Self {
        let path = Self::cache_path(repo_root);
        let Ok(body) = std::fs::read_to_string(&path) else {
            return Self::default();
        };
        match serde_json::from_str::<Self>(&body) {
            Ok(cache) if cache.version == VISUALIZER_GRAPHS_CACHE_VERSION => cache,
            _ => Self::default(),
        }
    }

    pub fn save(&self, repo_root: &std::path::Path) -> std::io::Result<()> {
        let path = Self::cache_path(repo_root);
        let mut payload = self.clone();
        payload.version = VISUALIZER_GRAPHS_CACHE_VERSION;
        hadron_lattice::json_store::write_json_atomic(&path, &payload)
            .map_err(std::io::Error::other)
    }

    /// Compares workspace metadata fingerprints against `self`, rebuilds only missing or stale
    /// graphs, updates `self`, and persists `.hadron/cache/visualizer_graphs.json` atomically.
    pub fn revalidate(
        &mut self,
        repo_root: &std::path::Path,
        force_crate: bool,
        force_nucleus: bool,
    ) -> (Option<CachedCrateGraph>, Option<CachedNucleusGraph>) {
        let crate_fp = compute_crate_graph_fingerprint(repo_root);
        let nucleus_fp = compute_nucleus_graph_fingerprint(repo_root);

        let crate_stale =
            force_crate || self.crate_fingerprint != Some(crate_fp) || self.crate_graph.is_none();
        let nucleus_stale = force_nucleus
            || self.nucleus_fingerprint != Some(nucleus_fp)
            || self.nucleus_graph.is_none();

        let new_crate = if crate_stale {
            Some(CachedCrateGraph::build(repo_root))
        } else {
            None
        };
        let new_nucleus = if nucleus_stale {
            Some(CachedNucleusGraph::build(repo_root))
        } else {
            None
        };

        if new_crate.is_some() || new_nucleus.is_some() {
            if let Some(ref cg) = new_crate {
                self.crate_fingerprint = Some(crate_fp);
                self.crate_graph = Some(cg.clone());
            }
            if let Some(ref ng) = new_nucleus {
                self.nucleus_fingerprint = Some(nucleus_fp);
                self.nucleus_graph = Some(ng.clone());
            }
            if repo_root.join(".hadron").is_dir() {
                if let Err(e) = self.save(repo_root) {
                    eprintln!("chamber: failed to save visualizer graphs cache: {e}");
                }
            }
        }

        (new_crate, new_nucleus)
    }
}

/// Replaces broken wiki-links (`[[target_slug]]`) and markdown links (`[label](notes/target_slug.md)`)
/// to `target_slug` with inline code or plain label text so the note no longer carries a dead link.
pub fn remove_dead_link_from_markdown(content: &str, target_slug: &str) -> String {
    let wiki_pattern = format!("[[{}]]", target_slug);
    let replacement_code = format!("`{}`", target_slug);
    let mut result = content.replace(&wiki_pattern, &replacement_code);

    for suffix in [".md", ""] {
        let needle = format!("](notes/{}{})", target_slug, suffix);
        while let Some(mid_ix) = result.find(&needle) {
            let after_ix = mid_ix + needle.len();
            if let Some(open_bracket_rel) = result[..mid_ix].rfind('[') {
                let label = result[open_bracket_rel + 1..mid_ix].to_string();
                let replacement = if label.is_empty() {
                    replacement_code.clone()
                } else {
                    label
                };
                result.replace_range(open_bracket_rel..after_ix, &replacement);
            } else {
                break;
            }
        }
    }

    result
}

/// Removes a broken outgoing link to `target_slug` from `notes/<source_slug>.md`.
pub fn remove_dead_link_from_note(
    nucleus_dir: &std::path::Path,
    source_slug: &str,
    target_slug: &str,
) -> std::io::Result<()> {
    hadron_lattice::promoter::validate_nucleus_slug(source_slug)?;
    let note_path = nucleus_dir.join("notes").join(format!("{}.md", source_slug));
    let content = std::fs::read_to_string(&note_path)?;
    let updated = remove_dead_link_from_markdown(&content, target_slug);
    if updated != content {
        hadron_lattice::json_store::write_text_atomic(&note_path, &updated)
            .map_err(std::io::Error::other)?;
    }
    Ok(())
}

/// Extracts the `description:` frontmatter value from a note file, falling back to `slug`.
fn extract_note_description(content: &str, slug: &str) -> String {
    for line in content.lines().take(12) {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("description:") {
            let desc = rest.trim().trim_matches('"').trim_matches('\'').trim();
            if !desc.is_empty() {
                return desc.chars().take(100).collect();
            }
        }
    }
    slug.to_string()
}

/// Adds a pointer line `- [<slug>](notes/<slug>.md) — <description>` to `index.md` if not present.
pub fn index_orphan_note(nucleus_dir: &std::path::Path, slug: &str) -> std::io::Result<()> {
    hadron_lattice::promoter::validate_nucleus_slug(slug)?;
    let note_path = nucleus_dir.join("notes").join(format!("{}.md", slug));
    let note_content = std::fs::read_to_string(&note_path).unwrap_or_default();
    let hook = extract_note_description(&note_content, slug);

    let index_path = nucleus_dir.join("index.md");
    let existing = std::fs::read_to_string(&index_path).unwrap_or_default();
    let target_marker = format!("(notes/{}.md)", slug);
    let wiki_marker = format!("[[{}]]", slug);
    if existing.contains(&target_marker) || existing.contains(&wiki_marker) {
        return Ok(());
    }

    let mut updated = existing;
    if !updated.is_empty() && !updated.ends_with('\n') {
        updated.push('\n');
    }
    updated.push_str(&format!("- [{}](notes/{}.md) — {}\n", slug, slug, hook));
    hadron_lattice::json_store::write_text_atomic(&index_path, &updated)
        .map_err(std::io::Error::other)
}

/// Deletes an orphaned note file `notes/<slug>.md`.
pub fn delete_orphan_note(nucleus_dir: &std::path::Path, slug: &str) -> std::io::Result<()> {
    hadron_lattice::promoter::validate_nucleus_slug(slug)?;
    let note_path = nucleus_dir.join("notes").join(format!("{}.md", slug));
    if note_path.exists() {
        std::fs::remove_file(note_path)?;
    }
    Ok(())
}

/// Creates a stub note `notes/<slug>.md` with standard YAML frontmatter and indexes it in `index.md`.
pub fn create_stub_note(nucleus_dir: &std::path::Path, slug: &str) -> std::io::Result<()> {
    hadron_lattice::promoter::validate_nucleus_slug(slug)?;
    let notes_dir = nucleus_dir.join("notes");
    std::fs::create_dir_all(&notes_dir)?;
    let note_path = notes_dir.join(format!("{}.md", slug));
    if !note_path.exists() {
        let stub = format!(
            "---\nname: {slug}\ndescription: {slug}\nmetadata:\n  type: project\n---\n\nStub note created from Nucleus Graph for `{slug}`.\n"
        );
        hadron_lattice::json_store::write_text_atomic(&note_path, &stub)
            .map_err(std::io::Error::other)?;
    }
    index_orphan_note(nucleus_dir, slug)
}

/// Typed remediation actions triggered from the Nucleus Graph banner and note inspector.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NucleusRemediationOp {
    IndexOrphans(Vec<String>),
    DeleteOrphans(Vec<String>),
    UnlinkDeadLinks(Vec<(String, String)>),
    CreateStub(String),
}

impl NucleusRemediationOp {
    pub fn action_label(&self) -> &'static str {
        match self {
            Self::IndexOrphans(_) => "Index orphan note(s)",
            Self::DeleteOrphans(_) => "Delete orphan note(s)",
            Self::UnlinkDeadLinks(_) => "Unlink dead link(s)",
            Self::CreateStub(_) => "Create stub note",
        }
    }

    pub fn clears_selected_note(&self) -> bool {
        matches!(self, Self::DeleteOrphans(_))
    }
}

/// Structured result of running a background Nucleus remediation batch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NucleusRemediationOutcome {
    pub succeeded: usize,
    pub errors: Vec<String>,
}

impl NucleusRemediationOutcome {
    /// Returns an error toast payload when one or more disk mutations failed.
    #[cfg(feature = "gui")]
    pub fn error_toast(&self, action: &str) -> Option<(crate::app::toasts::ToastKind, String)> {
        if self.errors.is_empty() {
            return None;
        }
        let preview = self.errors.iter().take(2).cloned().collect::<Vec<_>>().join("; ");
        let extra = self.errors.len().saturating_sub(2);
        let suffix = if extra > 0 {
            format!(" (+{extra} more)")
        } else {
            String::new()
        };
        Some((
            crate::app::toasts::ToastKind::Error,
            format!(
                "{action} failed ({} error(s), {} succeeded): {preview}{suffix}",
                self.errors.len(),
                self.succeeded
            ),
        ))
    }
}

/// Execute a Nucleus Graph remediation operation off the UI thread, capturing every I/O error
/// instead of discarding failures silently.
pub fn run_nucleus_remediation(
    repo_root: &std::path::Path,
    op: &NucleusRemediationOp,
) -> NucleusRemediationOutcome {
    let nucleus_dir = repo_root.join(".hadron/nucleus");
    let mut succeeded = 0usize;
    let mut errors = Vec::new();
    match op {
        NucleusRemediationOp::IndexOrphans(slugs) => {
            for slug in slugs {
                match index_orphan_note(&nucleus_dir, slug) {
                    Ok(()) => succeeded += 1,
                    Err(e) => errors.push(format!("{slug}: {e}")),
                }
            }
        }
        NucleusRemediationOp::DeleteOrphans(slugs) => {
            for slug in slugs {
                match delete_orphan_note(&nucleus_dir, slug) {
                    Ok(()) => succeeded += 1,
                    Err(e) => errors.push(format!("{slug}: {e}")),
                }
            }
        }
        NucleusRemediationOp::UnlinkDeadLinks(pairs) => {
            for (src, tgt) in pairs {
                match remove_dead_link_from_note(&nucleus_dir, src, tgt) {
                    Ok(()) => succeeded += 1,
                    Err(e) => errors.push(format!("{src} -> {tgt}: {e}")),
                }
            }
        }
        NucleusRemediationOp::CreateStub(slug) => match create_stub_note(&nucleus_dir, slug) {
            Ok(()) => succeeded += 1,
            Err(e) => errors.push(format!("{slug}: {e}")),
        },
    }
    NucleusRemediationOutcome { succeeded, errors }
}

impl CachedNucleusGraph {
    pub fn build_and_save(repo_root: &std::path::Path) -> Self {
        let built = Self::build(repo_root);
        if repo_root.join(".hadron").is_dir() {
            let fp = compute_nucleus_graph_fingerprint(repo_root);
            let mut disk_cache = VisualizerGraphsDiskCache::load(repo_root);
            disk_cache.nucleus_fingerprint = Some(fp);
            disk_cache.nucleus_graph = Some(built.clone());
            if let Err(e) = disk_cache.save(repo_root) {
                eprintln!("chamber: failed to save nucleus graph cache: {e}");
            }
        }
        built
    }

    pub fn build(repo_root: &std::path::Path) -> Self {
        let nucleus_dir = repo_root.join(".hadron/nucleus");
        let (nodes, dead_links) = hadron_forge::nucleus_graph::build_nucleus_graph(&nucleus_dir);

        let mut force_graph = ForceDirectedGraph::new();
        let mut orphaned_notes = Vec::new();
        let mut note_bodies = HashMap::new();

        // Seed nodes on a Vogel golden-angle sunflower spiral so 200+ notes start evenly
        // distributed across the 2D disc rather than crowded onto a 1D perimeter ring.
        const GOLDEN_ANGLE: f32 = 2.399_963_1;
        for (i, (slug, node)) in nodes.iter().enumerate() {
            let r = 22.0 * ((i + 1) as f32).sqrt();
            let angle = (i as f32) * GOLDEN_ANGLE;
            let init_x = 400.0 + r * angle.cos();
            let init_y = 300.0 + r * angle.sin();
            force_graph.add_node(slug, init_x, init_y);

            if hadron_forge::nucleus_graph::is_orphan_node(node) {
                orphaned_notes.push(slug.clone());
            }

            if let Ok(body) = std::fs::read_to_string(nucleus_dir.join(&node.path)) {
                note_bodies.insert(slug.clone(), body);
            }

            for target in &node.outgoing_links {
                force_graph.add_edge(slug, target);
            }
        }

        // Run force simulation ticks to reach layout equilibrium
        for _ in 0..140 {
            force_graph.step_simulation(5500.0, 0.05, 0.85);
        }

        let mut positions = HashMap::new();
        for (slug, fn_node) in &force_graph.nodes {
            positions.insert(slug.clone(), (fn_node.x, fn_node.y));
        }

        Self {
            nodes,
            dead_links,
            orphaned_notes,
            force_graph,
            positions,
            note_bodies,
        }
    }
}

/// Load `schedules.json`, write `TASK.md`, and upsert a scheduled job atomically.
/// Refuses to proceed if `schedules.json` exists and cannot be loaded/parsed.
pub(crate) fn upsert_schedule_job(
    root: &std::path::Path,
    id: &str,
    cron: &str,
    target: String,
    missed_policy: hadron_lattice::MissedPolicy,
    prompt_body: &str,
) -> Result<String, String> {
    let mut reg = hadron_lattice::ScheduleRegistry::load(root)
        .map_err(|e| format!("Failed to load schedules.json: {e}"))?;
    hadron_lattice::ScheduleRegistry::save_task_markdown(root, id, prompt_body)
        .map_err(|e| format!("Failed to write TASK.md: {e}"))?;
    let mut job = hadron_lattice::ScheduledJob::new(id, id, id, cron);
    job.target = target;
    job.missed_policy = missed_policy;
    reg.upsert_job(job);
    reg.save(root)
        .map_err(|e| format!("Failed to save schedules.json: {e}"))?;
    Ok(format!("Saved scheduled task '{id}' ({cron})."))
}

/// Toggle `enabled` on scheduled job `id` and persist atomically, surfacing any load/save failure.
pub(crate) fn toggle_schedule_enabled(root: &std::path::Path, id: &str) -> Result<bool, String> {
    let mut reg = hadron_lattice::ScheduleRegistry::load(root)
        .map_err(|e| format!("Failed to load schedules: {e}"))?;
    let job = reg
        .get_mut(id)
        .ok_or_else(|| format!("Scheduled task '{id}' not found."))?;
    job.enabled = !job.enabled;
    let enabled = job.enabled;
    reg.save(root)
        .map_err(|e| format!("Failed to save schedule change: {e}"))?;
    Ok(enabled)
}

/// Ensure the markdown prompt file for `task` exists on disk before opening it in the editor.
pub(crate) fn ensure_schedule_task_markdown(
    root: &std::path::Path,
    task: &str,
) -> Result<std::path::PathBuf, String> {
    let path = hadron_lattice::ScheduleRegistry::task_markdown_path(root, task)
        .map_err(|e| format!("Invalid schedule task path '{task}': {e}"))?;
    if !path.is_file() {
        hadron_lattice::ScheduleRegistry::save_task_markdown(
            root,
            task,
            &format!("# Scheduled Task: {task}\n\nDescribe the recurring instructions here.\n"),
        )
        .map_err(|e| format!("Failed to create task prompt file: {e}"))?;
    }
    Ok(path)
}

/// Remove scheduled job `id` and persist atomically, returning a confirmation message only on save success.
pub(crate) fn remove_schedule_job(root: &std::path::Path, id: &str) -> Result<String, String> {
    let mut reg = hadron_lattice::ScheduleRegistry::load(root)
        .map_err(|e| format!("Failed to load schedules: {e}"))?;
    if reg.remove_job(id).is_none() {
        return Err(format!("Scheduled task '{id}' not found."));
    }
    reg.save(root)
        .map_err(|e| format!("Failed to save schedule removal: {e}"))?;
    Ok(format!("Removed scheduled task '{id}'."))
}

/// Cycle `missed_policy` on scheduled job `id` and persist atomically, surfacing any load/save failure.
pub(crate) fn cycle_schedule_missed_policy(
    root: &std::path::Path,
    id: &str,
) -> Result<&'static str, String> {
    let mut reg = hadron_lattice::ScheduleRegistry::load(root)
        .map_err(|e| format!("Failed to load schedules: {e}"))?;
    let job = reg
        .get_mut(id)
        .ok_or_else(|| format!("Scheduled task '{id}' not found."))?;
    job.missed_policy = job.missed_policy.next();
    let label = job.missed_policy.label();
    reg.save(root)
        .map_err(|e| format!("Failed to save missed-schedule policy: {e}"))?;
    Ok(label)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SkillInfo {
    pub name: String,
    pub path: std::path::PathBuf,
    pub is_global: bool,
}

/// Validate and normalize a user-entered custom skill name so it stays confined to
/// a single `<name>.md` file inside the target skills directory.
pub(crate) fn sanitize_skill_name(skill_name: &str) -> Result<String, String> {
    let clean = skill_name.trim().to_lowercase();
    if clean.is_empty() {
        return Err("skill name cannot be empty".to_string());
    }
    if clean.starts_with('.')
        || clean.contains('/')
        || clean.contains('\\')
        || clean.contains("..")
    {
        return Err("skill name cannot contain path separators or '..'".to_string());
    }
    Ok(clean)
}

/// Blocking directory walk for repo (`.hadron/{skills,preons}`) and global
/// (`~/.hadron/{skills,preons}`) custom skills. Must only run off the UI thread.
pub(crate) fn scan_custom_skills(
    field_path: &std::path::Path,
    user_dir: Option<&std::path::Path>,
) -> Vec<SkillInfo> {
    let mut skills = Vec::new();

    let mut scan_dir = |dir: &std::path::Path, is_global: bool| {
        if let Ok(rd) = std::fs::read_dir(dir) {
            let mut entries: Vec<_> = rd.filter_map(Result::ok).collect();
            entries.sort_by_key(|e| e.path());
            for entry in entries {
                let path = entry.path();
                if path.is_file() && path.extension().is_some_and(|ext| ext == "md") {
                    if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                        let name = stem.to_string();
                        if !skills.iter().any(|s: &SkillInfo| s.name == name) {
                            skills.push(SkillInfo {
                                name,
                                path,
                                is_global,
                            });
                        }
                    }
                }
            }
        }
    };

    // 1. Repo skills (.hadron/skills and fallback .hadron/preons)
    let hadron_dir = match field_path.parent() {
        Some(p) => p.to_path_buf(),
        None => std::path::PathBuf::from(".hadron"),
    };
    scan_dir(&hadron_dir.join("skills"), false);
    scan_dir(&hadron_dir.join("preons"), false);

    // 2. Global skills (~/.hadron/skills and fallback ~/.hadron/preons)
    if let Some(user_dir) = user_dir {
        scan_dir(&user_dir.join("skills"), true);
        scan_dir(&user_dir.join("preons"), true);
    }

    skills
}

/// Blocking creation of a new custom skill markdown file. Must only run off the UI thread.
pub(crate) fn write_custom_skill_file(
    field_path: &std::path::Path,
    user_dir: Option<&std::path::Path>,
    skill_name: &str,
    is_global: bool,
) -> Result<std::path::PathBuf, String> {
    let clean = sanitize_skill_name(skill_name)?;
    let target_dir = if is_global {
        user_dir
            .ok_or_else(|| "could not resolve user ~/.hadron directory".to_string())?
            .join("skills")
    } else {
        match field_path.parent() {
            Some(p) => p.join("skills"),
            None => std::path::PathBuf::from(".hadron/skills"),
        }
    };

    std::fs::create_dir_all(&target_dir)
        .map_err(|e| format!("create {}: {e}", target_dir.display()))?;
    let skill_file = target_dir.join(format!("{clean}.md"));
    let content = format!(
        "---\nname: {clean}\n---\n\n# Skill: {clean}\nCustom skill procedure and instructions.\n"
    );
    hadron_lattice::json_store::write_text_atomic(&skill_file, &content)
        .map_err(|e| format!("write {}: {e}", skill_file.display()))?;
    Ok(skill_file)
}

/// Blocking removal of a custom skill file. Must only run off the UI thread.
pub(crate) fn remove_skill_file(path: &std::path::Path) -> Result<(), String> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!("remove {}: {e}", path.display())),
    }
}
