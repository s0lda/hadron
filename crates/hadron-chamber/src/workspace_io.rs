//! Non-UI synchronous workspace I/O helpers for `hadron-chamber`.
//!
//! Keeps directory walks, metadata fingerprinting, disk-cache reads/writes,
//! Nucleus remediation, schedule file mutations, and custom skill CRUD out of
//! `app/render/` and `app/settings/` so callers invoke them exclusively from
//! background executors (`cx.background_executor()`, `FieldPoll`, `WorkspaceScan`).

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};

/// Current frozen schema version for `.hadron/cache/visualizer_graphs.json`.
///
/// Matches the pre-freeze legacy `"version": 2` layout (`v0.33.37..=v0.33.99`) so
/// existing on-disk caches hydrate cleanly on upgrade and migrate transparently to
/// `"schema_version": 2` on next write.
pub const VISUALIZER_GRAPHS_SCHEMA_VERSION: u32 = 2;

/// Maximum byte size accepted when reading Chamber nucleus markdown documents
/// (`features.md`, `invariants/always.md`, `index.md`, `notes/*.md`, `vocabulary.md`).
pub const MAX_NUCLEUS_DOC_BYTES: usize = 8 * 1024 * 1024;

fn default_visualizer_graphs_schema_version() -> u32 {
    VISUALIZER_GRAPHS_SCHEMA_VERSION
}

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

    let mut hash = fnv1a_update(FNV_OFFSET_BASIS, &VISUALIZER_GRAPHS_SCHEMA_VERSION.to_le_bytes());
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

    let mut hash = fnv1a_update(FNV_OFFSET_BASIS, &VISUALIZER_GRAPHS_SCHEMA_VERSION.to_le_bytes());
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

/// Serializes read-modify-write updates to `.hadron/cache/visualizer_graphs.json` across
/// concurrent background graph refreshes (e.g. `refresh_nucleus_graph` + `refresh_feature_graph`).
fn visualizer_cache_io_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

/// Extracts the persisted schema version from raw cache JSON (`schema_version` takes
/// precedence over legacy `version`; absence of both yields `Some(0)`; non-integer values
/// yield `None` so malformed files rebuild cleanly).
fn extract_visualizer_cache_version(raw: &serde_json::Value) -> Option<u32> {
    let field = raw
        .get("schema_version")
        .filter(|v| !v.is_null())
        .or_else(|| raw.get("version"));
    match field {
        Some(v) => v.as_u64().map(|n| u32::try_from(n).unwrap_or(u32::MAX)),
        None => Some(0),
    }
}

/// On-disk cache for `Dependencies` (`CachedCrateGraph`), `Nucleus Graph` (`CachedNucleusGraph`),
/// and `Features` (`CachedFeatureGraph`) stored at `.hadron/cache/visualizer_graphs.json` for
/// instant startup hydration while Hadron checks for workspace changes in the background.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VisualizerGraphsDiskCache {
    #[serde(default = "default_visualizer_graphs_schema_version", alias = "version")]
    pub schema_version: u32,
    #[serde(default)]
    pub crate_fingerprint: Option<u64>,
    #[serde(default)]
    pub crate_graph: Option<CachedCrateGraph>,
    #[serde(default)]
    pub nucleus_fingerprint: Option<u64>,
    #[serde(default)]
    pub nucleus_graph: Option<CachedNucleusGraph>,
    #[serde(default)]
    pub feature_fingerprint: Option<u64>,
    #[serde(default)]
    pub feature_graph: Option<CachedFeatureGraph>,
    /// Set when the on-disk cache carries `schema_version` (or legacy `version`) newer than
    /// [`VISUALIZER_GRAPHS_SCHEMA_VERSION`]. Prevents `save()`, `revalidate()`, and
    /// `build_and_save()` from overwriting a newer build's cache file.
    #[serde(skip)]
    pub forward_incompatible: bool,
}

impl Default for VisualizerGraphsDiskCache {
    fn default() -> Self {
        Self {
            schema_version: VISUALIZER_GRAPHS_SCHEMA_VERSION,
            crate_fingerprint: None,
            crate_graph: None,
            nucleus_fingerprint: None,
            nucleus_graph: None,
            feature_fingerprint: None,
            feature_graph: None,
            forward_incompatible: false,
        }
    }
}

impl VisualizerGraphsDiskCache {
    pub fn cache_path(repo_root: &std::path::Path) -> std::path::PathBuf {
        repo_root
            .join(".hadron")
            .join("cache")
            .join("visualizer_graphs.json")
    }

    /// Loads `.hadron/cache/visualizer_graphs.json` while enforcing the SSOT forward-version
    /// guard via [`hadron_lattice::json_store::check_schema_version`] before full struct
    /// deserialization.
    ///
    /// Returns `Err` when the on-disk file carries a schema version newer than
    /// [`VISUALIZER_GRAPHS_SCHEMA_VERSION`]. Missing, malformed, or older (`< CURRENT`) cache
    /// files return `Ok(Self::default())` so graphs rebuild cleanly.
    pub fn try_load(repo_root: &std::path::Path) -> Result<Self, String> {
        let path = Self::cache_path(repo_root);
        let body = match hadron_lattice::json_store::read_bounded_utf8(
            &path,
            hadron_lattice::json_store::MAX_JSON_STORE_BYTES,
        ) {
            Ok(body) => body,
            Err(_) => return Ok(Self::default()),
        };
        let mut raw: serde_json::Value = match serde_json::from_str(&body) {
            Ok(v) => v,
            Err(_) => return Ok(Self::default()),
        };
        let Some(found_version) = extract_visualizer_cache_version(&raw) else {
            return Ok(Self::default());
        };
        hadron_lattice::json_store::check_schema_version(
            &path,
            found_version,
            VISUALIZER_GRAPHS_SCHEMA_VERSION,
        )?;
        if found_version < VISUALIZER_GRAPHS_SCHEMA_VERSION {
            return Ok(Self::default());
        }
        // Strip legacy `version` when a non-null `schema_version` is present (or strip
        // `schema_version: null` so `version` deserializes cleanly via `#[serde(alias)]`).
        if let Some(obj) = raw.as_object_mut() {
            if obj.get("schema_version").is_some_and(|v| v.is_null()) {
                obj.remove("schema_version");
            } else if obj.contains_key("schema_version") {
                obj.remove("version");
            }
        }
        match serde_json::from_value::<Self>(raw) {
            Ok(mut cache) => {
                cache.schema_version = VISUALIZER_GRAPHS_SCHEMA_VERSION;
                cache.forward_incompatible = false;
                Ok(cache)
            }
            Err(_) => Ok(Self::default()),
        }
    }

    pub fn load(repo_root: &std::path::Path) -> Self {
        match Self::try_load(repo_root) {
            Ok(cache) => cache,
            Err(err) => {
                eprintln!("chamber: {err} (skipping visualizer cache write)");
                Self {
                    forward_incompatible: true,
                    ..Self::default()
                }
            }
        }
    }

    pub fn save(&self, repo_root: &std::path::Path) -> std::io::Result<()> {
        if self.forward_incompatible {
            return Ok(());
        }
        let path = Self::cache_path(repo_root);
        let mut payload = self.clone();
        payload.schema_version = VISUALIZER_GRAPHS_SCHEMA_VERSION;
        hadron_lattice::json_store::write_json_atomic(&path, &payload)
            .map_err(std::io::Error::other)
    }

    /// Compares workspace metadata fingerprints against `self`, rebuilds only missing or stale
    /// graphs, updates `self`, and persists `.hadron/cache/visualizer_graphs.json` atomically
    /// (unless `self.forward_incompatible` is set, in which case the on-disk file is preserved).
    pub fn revalidate(
        &mut self,
        repo_root: &std::path::Path,
        force_crate: bool,
        force_nucleus: bool,
        force_feature: bool,
    ) -> (
        Option<CachedCrateGraph>,
        Option<CachedNucleusGraph>,
        Option<CachedFeatureGraph>,
    ) {
        let crate_fp = compute_crate_graph_fingerprint(repo_root);
        let nucleus_fp = compute_nucleus_graph_fingerprint(repo_root);
        let feature_fp = compute_features_fingerprint(repo_root);

        let crate_stale =
            force_crate || self.crate_fingerprint != Some(crate_fp) || self.crate_graph.is_none();
        let nucleus_stale = force_nucleus
            || self.nucleus_fingerprint != Some(nucleus_fp)
            || self.nucleus_graph.is_none();
        let feature_stale = force_feature
            || self.feature_fingerprint != Some(feature_fp)
            || self.feature_graph.is_none();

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
        let new_feature = if feature_stale {
            Some(CachedFeatureGraph::build(repo_root))
        } else {
            None
        };

        if new_crate.is_some() || new_nucleus.is_some() || new_feature.is_some() {
            if let Some(ref cg) = new_crate {
                self.crate_fingerprint = Some(crate_fp);
                self.crate_graph = Some(cg.clone());
            }
            if let Some(ref ng) = new_nucleus {
                self.nucleus_fingerprint = Some(nucleus_fp);
                self.nucleus_graph = Some(ng.clone());
            }
            if let Some(ref fg) = new_feature {
                self.feature_fingerprint = Some(feature_fp);
                self.feature_graph = Some(fg.clone());
            }
            if !self.forward_incompatible && repo_root.join(".hadron").is_dir() {
                let _guard = visualizer_cache_io_lock();
                if let Err(e) = self.save(repo_root) {
                    eprintln!("chamber: failed to save visualizer graphs cache: {e}");
                }
            }
        }

        (new_crate, new_nucleus, new_feature)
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
    let content = hadron_lattice::json_store::read_bounded_utf8(&note_path, MAX_NUCLEUS_DOC_BYTES)
        .map_err(|e| e.into_io_error())?;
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
    let note_content =
        hadron_lattice::json_store::read_bounded_utf8(&note_path, MAX_NUCLEUS_DOC_BYTES)
            .unwrap_or_default();
    let hook = extract_note_description(&note_content, slug);

    let index_path = nucleus_dir.join("index.md");
    let existing = match hadron_lattice::json_store::read_bounded_utf8(
        &index_path,
        MAX_NUCLEUS_DOC_BYTES,
    ) {
        Ok(text) => text,
        Err(e) if e.is_not_found() => String::new(),
        Err(e) => return Err(e.into_io_error()),
    };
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
            let _guard = visualizer_cache_io_lock();
            let mut disk_cache = VisualizerGraphsDiskCache::load(repo_root);
            if !disk_cache.forward_incompatible {
                disk_cache.nucleus_fingerprint = Some(fp);
                disk_cache.nucleus_graph = Some(built.clone());
                if let Err(e) = disk_cache.save(repo_root) {
                    eprintln!("chamber: failed to save nucleus graph cache: {e}");
                }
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

            if let Ok(body) = hadron_lattice::json_store::read_bounded_utf8(
                &nucleus_dir.join(&node.path),
                MAX_NUCLEUS_DOC_BYTES,
            ) {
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

/// Hard cap on brace-expansion outputs per entrypoint spec to bound memory on malformed inputs.
const MAX_BRACE_EXPANSIONS: usize = 128;

/// Structured detail entry parsed from `## Component Logic & Details` in `.hadron/nucleus/features.md`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FeatureComponentDetail {
    pub title: String,
    pub status: String,
    pub files: Vec<String>,
    pub logic: String,
}

/// A high-level workspace feature parsed from the `.hadron/nucleus/features.md` feature map table.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FeatureNode {
    /// Stable kebab-case identifier derived from `title` (unique within the graph).
    pub id: String,
    /// Display title from the `Feature` column.
    pub title: String,
    /// Concise feature description from the `Description` column.
    pub description: String,
    /// Full human-readable status from the `Status` column (backticks stripped).
    pub status: String,
    /// Normalized leading status label (e.g. `"Active"`, `"Experimental"`, `"Deprecated"`).
    pub status_kind: String,
    /// Raw entrypoint specs from the `Entrypoint Files` column.
    pub raw_entrypoints: Vec<String>,
    /// Brace-expanded, normalized repo-relative entrypoint file paths.
    pub entrypoints: Vec<String>,
    /// Sorted unique owning workspace crates / top-level areas derived from `entrypoints`.
    pub crates: Vec<String>,
    /// Sorted unique top-level modules derived from `entrypoints`.
    pub modules: Vec<String>,
    /// Architectural tier (`0..=3`) used for deterministic layered layout.
    pub tier: usize,
    /// Matched `## Component Logic & Details` sections associated with this feature.
    pub details: Vec<FeatureComponentDetail>,
}

/// Coupling edge connecting two features that share workspace crates and/or entrypoint files.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FeatureEdge {
    pub source_id: String,
    pub target_id: String,
    pub shared_crates: Vec<String>,
    pub shared_files: Vec<String>,
    pub weight: usize,
}

/// Headless-buildable, deterministic feature architecture graph parsed from `.hadron/nucleus/features.md`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CachedFeatureGraph {
    pub nodes: Vec<FeatureNode>,
    pub edges: Vec<FeatureEdge>,
    pub component_details: Vec<FeatureComponentDetail>,
    pub positions: HashMap<String, (f32, f32)>,
    pub source_present: bool,
}

/// Fast metadata fingerprint for `.hadron/nucleus/features.md` (no file body read).
pub fn compute_features_fingerprint(repo_root: &std::path::Path) -> u64 {
    let features_path = repo_root.join(".hadron").join("nucleus").join("features.md");
    let mut hash = fnv1a_update(FNV_OFFSET_BASIS, &VISUALIZER_GRAPHS_SCHEMA_VERSION.to_le_bytes());
    if let Ok(meta) = std::fs::metadata(&features_path) {
        let mtime = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        hash = fnv1a_update(hash, b"features.md");
        hash = fnv1a_update(hash, &[0xff]);
        hash = fnv1a_update(hash, &meta.len().to_le_bytes());
        hash = fnv1a_update(hash, &mtime.to_le_bytes());
    }
    hash
}

fn normalize_repo_rel_path(raw: &str) -> String {
    let mut s = raw
        .trim()
        .trim_matches('`')
        .trim_matches('"')
        .trim_matches('\'')
        .trim()
        .replace('\\', "/");
    while let Some(rest) = s.strip_prefix("./") {
        s = rest.to_string();
    }
    while s.contains("//") {
        s = s.replace("//", "/");
    }
    s
}

/// Expand shell-style brace path specs (e.g. `crates/hadron-chamber/src/{lib,launcher}.rs` or
/// nested/multiple brace groups) into normalized, deduplicated repo-relative paths.
pub fn expand_brace_paths(spec: &str) -> Vec<String> {
    let cleaned = normalize_repo_rel_path(spec);
    if cleaned.is_empty() {
        return Vec::new();
    }

    let mut queue: Vec<String> = vec![cleaned];
    let mut expanded: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();

    while let Some(current) = queue.pop() {
        if expanded.len() >= MAX_BRACE_EXPANSIONS {
            break;
        }
        if let Some((open_ix, close_ix)) = find_first_balanced_braces(&current) {
            let prefix = &current[..open_ix];
            let inner = &current[open_ix + 1..close_ix];
            let suffix = &current[close_ix + 1..];
            let alts = split_top_level_brace_alternatives(inner);
            if alts.is_empty() {
                if seen.insert(current.clone()) {
                    expanded.push(current);
                }
                continue;
            }
            // Push in reverse so `Vec::pop` preserves original left-to-right order.
            for alt in alts.into_iter().rev() {
                if queue.len() + expanded.len() >= MAX_BRACE_EXPANSIONS * 2 {
                    break;
                }
                let candidate = normalize_repo_rel_path(&format!("{prefix}{alt}{suffix}"));
                if !candidate.is_empty() {
                    queue.push(candidate);
                }
            }
        } else if seen.insert(current.clone()) {
            expanded.push(current);
        }
    }

    expanded
}

fn find_first_balanced_braces(s: &str) -> Option<(usize, usize)> {
    let bytes = s.as_bytes();
    let open_ix = bytes.iter().position(|&b| b == b'{')?;
    let mut depth = 0usize;
    for (i, &b) in bytes.iter().enumerate().skip(open_ix) {
        if b == b'{' {
            depth += 1;
        } else if b == b'}' {
            depth = depth.saturating_sub(1);
            if depth == 0 {
                return Some((open_ix, i));
            }
        }
    }
    None
}

fn split_top_level_brace_alternatives(inner: &str) -> Vec<&str> {
    let bytes = inner.as_bytes();
    let mut out = Vec::new();
    let mut depth = 0usize;
    let mut start = 0usize;
    for (i, &b) in bytes.iter().enumerate() {
        match b {
            b'{' => depth += 1,
            b'}' => depth = depth.saturating_sub(1),
            b',' if depth == 0 => {
                out.push(inner[start..i].trim());
                start = i + 1;
            }
            _ => {}
        }
    }
    out.push(inner[start..].trim());
    out
}

fn split_markdown_table_cells(line: &str) -> Vec<String> {
    let trimmed = line.trim();
    let inner = trimmed.strip_prefix('|').unwrap_or(trimmed);
    let inner = inner.strip_suffix('|').unwrap_or(inner);

    let mut cells = Vec::new();
    let mut buf = String::new();
    let mut in_backticks = false;
    let mut chars = inner.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\\' && !in_backticks {
            if let Some(&'|') = chars.peek() {
                chars.next();
                buf.push('|');
                continue;
            }
        }
        if ch == '`' {
            in_backticks = !in_backticks;
            buf.push(ch);
            continue;
        }
        if ch == '|' && !in_backticks {
            cells.push(buf.trim().to_string());
            buf.clear();
            continue;
        }
        buf.push(ch);
    }
    cells.push(buf.trim().to_string());
    cells
}

fn is_markdown_separator_row(cells: &[String]) -> bool {
    !cells.is_empty()
        && cells.iter().all(|c| {
            let t = c.trim();
            !t.is_empty() && t.chars().all(|ch| matches!(ch, '-' | ':' | ' '))
        })
}

fn strip_markdown_emphasis(text: &str) -> String {
    let trimmed = text.trim();
    let mut s = trimmed.to_string();
    for wrapper in ["**", "__", "`"] {
        if s.len() >= wrapper.len() * 2 && s.starts_with(wrapper) && s.ends_with(wrapper) {
            s = s[wrapper.len()..s.len() - wrapper.len()].trim().to_string();
        }
    }
    s.replace("**", "").trim().to_string()
}

fn clean_status_text(raw: &str) -> (String, String) {
    let clean = raw.replace('`', "").trim().to_string();
    let kind = clean
        .split(['—', '–', '(', '|'])
        .next()
        .map(|s| s.split(" - ").next().unwrap_or(s))
        .unwrap_or("")
        .trim();
    let status_kind = if kind.is_empty() {
        "Active".to_string()
    } else {
        kind.to_string()
    };
    (clean, status_kind)
}

fn slugify_feature_title(title: &str) -> String {
    let mut slug = String::new();
    let mut prev_dash = false;
    for ch in title.chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if !slug.is_empty() && !prev_dash {
            slug.push('-');
            prev_dash = true;
        }
    }
    while slug.ends_with('-') {
        slug.pop();
    }
    if slug.is_empty() {
        "feature".to_string()
    } else {
        slug
    }
}

fn extract_backtick_spans_outside_parens(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut paren_depth = 0usize;
    let mut in_backticks = false;
    let mut buf = String::new();

    for ch in text.chars() {
        if in_backticks {
            if ch == '`' {
                in_backticks = false;
                let item = buf.trim().to_string();
                if !item.is_empty() && paren_depth == 0 {
                    out.push(item);
                }
                buf.clear();
            } else {
                buf.push(ch);
            }
        } else {
            match ch {
                '`' => {
                    in_backticks = true;
                    buf.clear();
                }
                '(' => paren_depth += 1,
                ')' => paren_depth = paren_depth.saturating_sub(1),
                _ => {}
            }
        }
    }
    out
}

fn extract_raw_entrypoints(cell: &str) -> Vec<String> {
    let backticks = extract_backtick_spans_outside_parens(cell);
    if !backticks.is_empty() {
        return backticks;
    }
    // Fallback when a feature table row lists plain comma-separated paths without backticks.
    let mut out = Vec::new();
    let mut brace_depth = 0usize;
    let mut start = 0usize;
    for (i, ch) in cell.char_indices() {
        match ch {
            '{' => brace_depth += 1,
            '}' => brace_depth = brace_depth.saturating_sub(1),
            ',' if brace_depth == 0 => {
                let item = cell[start..i].trim();
                if !item.is_empty() {
                    out.push(item.to_string());
                }
                start = i + 1;
            }
            _ => {}
        }
    }
    let tail = cell[start..].trim();
    if !tail.is_empty() {
        out.push(tail.to_string());
    }
    out
}

fn resolve_ellipsis_path(raw: &str, prev_full: Option<&str>) -> String {
    let norm = normalize_repo_rel_path(raw);
    let Some(rest) = norm.strip_prefix(".../") else {
        return norm;
    };
    let Some(prev) = prev_full else {
        return rest.to_string();
    };
    let prev_segs: Vec<&str> = prev.split('/').filter(|s| !s.is_empty()).collect();
    let rest_first = rest.split('/').next().unwrap_or("");
    if !rest_first.is_empty() {
        if let Some(match_ix) = prev_segs.iter().rposition(|&s| s == rest_first) {
            let prefix = prev_segs[..match_ix].join("/");
            return if prefix.is_empty() {
                rest.to_string()
            } else {
                format!("{prefix}/{rest}")
            };
        }
    }
    if let Some(src_ix) = prev_segs.iter().position(|&s| s == "src") {
        let prefix = prev_segs[..=src_ix].join("/");
        return format!("{prefix}/{rest}");
    }
    rest.to_string()
}

fn extract_crate_and_module(path: &str) -> (String, Option<String>) {
    let segs: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    if segs.len() >= 2 && segs[0] == "crates" {
        let crate_name = segs[1].to_string();
        let module = if segs.len() >= 4 && segs[2] == "src" {
            let stem = segs[3].strip_suffix(".rs").unwrap_or(segs[3]);
            Some(format!("{crate_name}::{stem}"))
        } else {
            None
        };
        return (crate_name, module);
    }
    if segs.len() >= 2 {
        return (segs[0].to_string(), Some(format!("{}::{}", segs[0], segs[1])));
    }
    ("workspace".to_string(), None)
}

fn parse_component_details(lines: &[&str]) -> Vec<FeatureComponentDetail> {
    let mut details = Vec::new();
    let mut in_details_section = false;
    let mut current: Option<FeatureComponentDetail> = None;
    let mut collecting_logic = false;

    let flush = |current: &mut Option<FeatureComponentDetail>, out: &mut Vec<FeatureComponentDetail>| {
        if let Some(mut d) = current.take() {
            d.logic = d.logic.trim().to_string();
            if !d.title.is_empty() {
                out.push(d);
            }
        }
    };

    for &line in lines {
        let trimmed = line.trim();
        if let Some(h2) = trimmed.strip_prefix("## ") {
            flush(&mut current, &mut details);
            collecting_logic = false;
            in_details_section = h2.to_ascii_lowercase().contains("component");
            continue;
        }
        if let Some(h3) = trimmed.strip_prefix("### ") {
            flush(&mut current, &mut details);
            in_details_section = true;
            collecting_logic = false;
            current = Some(FeatureComponentDetail {
                title: strip_markdown_emphasis(h3),
                status: String::new(),
                files: Vec::new(),
                logic: String::new(),
            });
            continue;
        }
        if !in_details_section {
            continue;
        }
        let Some(detail) = current.as_mut() else {
            continue;
        };

        if let Some(rest) = strip_bullet_field(trimmed, "Status") {
            let (clean, _) = clean_status_text(rest);
            detail.status = clean;
            collecting_logic = false;
        } else if let Some(rest) = strip_bullet_field(trimmed, "Files") {
            collecting_logic = false;
            let raw_specs = extract_raw_entrypoints(rest);
            let mut prev_full: Option<String> = None;
            let mut seen = HashSet::new();
            for spec in raw_specs {
                let resolved = resolve_ellipsis_path(&spec, prev_full.as_deref());
                for expanded in expand_brace_paths(&resolved) {
                    if !expanded.contains('/') && !expanded.contains('.') {
                        continue;
                    }
                    prev_full = Some(expanded.clone());
                    if seen.insert(expanded.clone()) {
                        detail.files.push(expanded);
                    }
                }
            }
        } else if let Some(rest) = strip_bullet_field(trimmed, "Logic") {
            collecting_logic = true;
            if !rest.is_empty() {
                detail.logic.push_str(rest);
            }
        } else if collecting_logic && !trimmed.is_empty() {
            if !detail.logic.is_empty() {
                detail.logic.push('\n');
            }
            detail.logic.push_str(trimmed);
        }
    }

    flush(&mut current, &mut details);
    details
}

fn strip_bullet_field<'a>(trimmed: &'a str, label: &str) -> Option<&'a str> {
    let body = trimmed
        .strip_prefix("- ")
        .or_else(|| trimmed.strip_prefix("* "))?
        .trim_start();
    let bold_prefix = format!("**{label}**:");
    if let Some(rest) = body.strip_prefix(&bold_prefix) {
        return Some(rest.trim());
    }
    let plain_prefix = format!("{label}:");
    if let Some(rest) = body.strip_prefix(&plain_prefix) {
        return Some(rest.trim());
    }
    None
}

fn normalized_title_tokens(title: &str) -> HashSet<String> {
    const STOP_WORDS: [&str; 9] = ["and", "the", "for", "with", "from", "into", "via", "suite", "system"];
    title
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter_map(|tok| {
            let lower = tok.to_ascii_lowercase();
            if lower.len() < 3 || STOP_WORDS.contains(&lower.as_str()) {
                None
            } else {
                Some(lower)
            }
        })
        .collect()
}

fn paths_overlap(a: &str, b: &str) -> bool {
    if a == b {
        return true;
    }
    if a.ends_with('/') && b.starts_with(a) {
        return true;
    }
    if b.ends_with('/') && a.starts_with(b) {
        return true;
    }
    false
}

fn attach_component_details(nodes: &mut [FeatureNode], details: &[FeatureComponentDetail]) {
    let node_tokens: Vec<HashSet<String>> = nodes
        .iter()
        .map(|n| normalized_title_tokens(&n.title))
        .collect();

    for detail in details {
        let d_title_norm = detail.title.to_ascii_lowercase();
        let d_tokens = normalized_title_tokens(&detail.title);
        let mut scores: Vec<(usize, usize)> = Vec::new();

        for (ix, node) in nodes.iter().enumerate() {
            let mut score = 0usize;
            let n_title_norm = node.title.to_ascii_lowercase();
            if d_title_norm == n_title_norm
                || d_title_norm.contains(&n_title_norm)
                || n_title_norm.contains(&d_title_norm)
            {
                score += 100;
            } else {
                let shared_words = d_tokens.intersection(&node_tokens[ix]).count();
                if shared_words >= 2 {
                    score += shared_words * 25;
                }
            }

            let file_hits = detail
                .files
                .iter()
                .filter(|df| node.entrypoints.iter().any(|ep| paths_overlap(ep, df)))
                .count();
            score += file_hits * 12;

            if score >= 12 {
                scores.push((ix, score));
            }
        }

        if let Some(&max_score) = scores.iter().map(|(_, s)| s).max() {
            scores.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
            let threshold = (max_score / 2).max(12);
            for (ix, score) in scores.into_iter().take(3) {
                if score >= threshold {
                    nodes[ix].details.push(detail.clone());
                }
            }
        }
    }
}

fn classify_feature_tier(node: &FeatureNode) -> usize {
    let has_crate = |name: &str| node.crates.iter().any(|c| c == name);
    let primary = node.crates.first().map(String::as_str).unwrap_or("");
    if primary == "hadron-chamber"
        || (has_crate("hadron-chamber")
            && !has_crate("hadron-gluon")
            && !has_crate("hadron-gatekeeper")
            && !has_crate("hadron-forge"))
    {
        0
    } else if has_crate("hadron-gluon") {
        1
    } else if has_crate("hadron-gatekeeper")
        || has_crate("hadron-forge")
        || has_crate("hadron-forge-mcp")
    {
        2
    } else {
        3
    }
}

fn compute_feature_positions(nodes: &[FeatureNode]) -> HashMap<String, (f32, f32)> {
    const MAX_NODES_PER_ROW: usize = 5;
    const COL_SPACING: f32 = 230.0;
    const ROW_SPACING: f32 = 135.0;
    const CENTER_X: f32 = 460.0;
    const START_Y: f32 = 95.0;

    let mut tier_groups: BTreeMap<usize, Vec<&FeatureNode>> = BTreeMap::new();
    for node in nodes {
        tier_groups.entry(node.tier).or_default().push(node);
    }

    let mut positions = HashMap::with_capacity(nodes.len());
    let mut row_index = 0usize;

    for (_tier, group) in tier_groups {
        for chunk in group.chunks(MAX_NODES_PER_ROW) {
            let y_pos = START_Y + (row_index as f32 * ROW_SPACING);
            let count = chunk.len();
            let row_span = (count.saturating_sub(1) as f32) * COL_SPACING;
            let start_x = CENTER_X - row_span * 0.5;
            for (col_ix, node) in chunk.iter().enumerate() {
                let x_pos = start_x + (col_ix as f32 * COL_SPACING);
                positions.insert(node.id.clone(), (x_pos, y_pos));
            }
            row_index += 1;
        }
    }

    positions
}

/// Pure parser for `.hadron/nucleus/features.md` returning a deterministic `CachedFeatureGraph`.
pub fn parse_features_markdown(md: &str) -> CachedFeatureGraph {
    let lines: Vec<&str> = md.lines().collect();
    let mut nodes: Vec<FeatureNode> = Vec::new();
    let mut used_ids: HashSet<String> = HashSet::new();

    let mut in_table = false;
    let mut saw_header = false;

    for &line in &lines {
        let trimmed = line.trim();
        if trimmed.starts_with("## ") && trimmed.to_ascii_lowercase().contains("component") {
            break;
        }
        if !trimmed.starts_with('|') {
            if in_table && !nodes.is_empty() {
                break;
            }
            continue;
        }

        let cells = split_markdown_table_cells(trimmed);
        if cells.len() < 4 {
            continue;
        }
        if is_markdown_separator_row(&cells) {
            in_table = true;
            continue;
        }
        if !saw_header
            && cells[0].eq_ignore_ascii_case("feature")
            && cells[1].eq_ignore_ascii_case("description")
        {
            saw_header = true;
            in_table = true;
            continue;
        }

        let title = strip_markdown_emphasis(&cells[0]);
        if title.is_empty() {
            continue;
        }
        let base_id = slugify_feature_title(&title);
        let mut id = base_id.clone();
        let mut suffix = 2usize;
        while !used_ids.insert(id.clone()) {
            id = format!("{base_id}-{suffix}");
            suffix += 1;
        }

        let description = cells[1].trim().to_string();
        let (status, status_kind) = clean_status_text(&cells[2]);
        let raw_entrypoints = extract_raw_entrypoints(&cells[3]);

        let mut entrypoints = Vec::new();
        let mut seen_ep = HashSet::new();
        for raw in &raw_entrypoints {
            for exp in expand_brace_paths(raw) {
                if seen_ep.insert(exp.clone()) {
                    entrypoints.push(exp);
                }
            }
        }

        let mut crates_set: BTreeMap<String, ()> = BTreeMap::new();
        let mut modules_set: BTreeMap<String, ()> = BTreeMap::new();
        for ep in &entrypoints {
            let (crate_name, module) = extract_crate_and_module(ep);
            crates_set.insert(crate_name, ());
            if let Some(m) = module {
                modules_set.insert(m, ());
            }
        }

        let mut node = FeatureNode {
            id,
            title,
            description,
            status,
            status_kind,
            raw_entrypoints,
            entrypoints,
            crates: crates_set.into_keys().collect(),
            modules: modules_set.into_keys().collect(),
            tier: 0,
            details: Vec::new(),
        };
        node.tier = classify_feature_tier(&node);
        nodes.push(node);
    }

    let component_details = parse_component_details(&lines);
    attach_component_details(&mut nodes, &component_details);

    let mut edges: Vec<FeatureEdge> = Vec::new();
    for i in 0..nodes.len() {
        for j in (i + 1)..nodes.len() {
            let a = &nodes[i];
            let b = &nodes[j];

            let mut shared_files: Vec<String> = Vec::new();
            let mut seen_sf = HashSet::new();
            for ep_a in &a.entrypoints {
                for ep_b in &b.entrypoints {
                    if paths_overlap(ep_a, ep_b) {
                        let canonical = if ep_a.len() >= ep_b.len() { ep_a } else { ep_b };
                        if seen_sf.insert(canonical.clone()) {
                            shared_files.push(canonical.clone());
                        }
                    }
                }
            }
            shared_files.sort();

            let shared_crates: Vec<String> = a
                .crates
                .iter()
                .filter(|c| *c != "workspace" && b.crates.contains(c))
                .cloned()
                .collect();

            if !shared_files.is_empty() || !shared_crates.is_empty() {
                let weight = shared_files.len() * 3 + shared_crates.len();
                edges.push(FeatureEdge {
                    source_id: a.id.clone(),
                    target_id: b.id.clone(),
                    shared_crates,
                    shared_files,
                    weight,
                });
            }
        }
    }

    let positions = compute_feature_positions(&nodes);

    CachedFeatureGraph {
        nodes,
        edges,
        component_details,
        positions,
        source_present: !md.trim().is_empty(),
    }
}

impl CachedFeatureGraph {
    /// Reads `.hadron/nucleus/features.md` off the UI thread, builds the feature graph,
    /// and persists it to `.hadron/cache/visualizer_graphs.json`.
    pub fn build_and_save(repo_root: &std::path::Path) -> Self {
        let built = Self::build(repo_root);
        if repo_root.join(".hadron").is_dir() {
            let fp = compute_features_fingerprint(repo_root);
            let _guard = visualizer_cache_io_lock();
            let mut disk_cache = VisualizerGraphsDiskCache::load(repo_root);
            if !disk_cache.forward_incompatible {
                disk_cache.feature_fingerprint = Some(fp);
                disk_cache.feature_graph = Some(built.clone());
                if let Err(e) = disk_cache.save(repo_root) {
                    eprintln!("chamber: failed to save feature graph cache: {e}");
                }
            }
        }
        built
    }

    /// Reads `.hadron/nucleus/features.md` off the UI thread and builds the feature graph.
    pub fn build(repo_root: &std::path::Path) -> Self {
        let features_path = repo_root.join(".hadron").join("nucleus").join("features.md");
        let Ok(content) =
            hadron_lattice::json_store::read_bounded_utf8(&features_path, MAX_NUCLEUS_DOC_BYTES)
        else {
            return Self::default();
        };
        let mut graph = parse_features_markdown(&content);
        graph.source_present = true;
        graph
    }
}

/// Returns the set of `FeatureNode::id` values whose entrypoint paths (or matched component files)
/// overlap any path in `modified_files`, enabling live git blast-radius highlighting.
pub fn matching_modified_features(
    graph: &CachedFeatureGraph,
    modified_files: &[String],
) -> HashSet<String> {
    let normalized_modified: Vec<String> = modified_files
        .iter()
        .map(|p| normalize_repo_rel_path(p))
        .filter(|p| !p.is_empty())
        .collect();
    if normalized_modified.is_empty() {
        return HashSet::new();
    }

    let mut impacted = HashSet::new();
    for node in &graph.nodes {
        let hits_entrypoint = node.entrypoints.iter().any(|ep| {
            normalized_modified
                .iter()
                .any(|m| paths_overlap(ep, m))
        });
        let hits_detail = !hits_entrypoint
            && node.details.iter().any(|d| {
                d.files
                    .iter()
                    .any(|f| normalized_modified.iter().any(|m| paths_overlap(f, m)))
            });
        if hits_entrypoint || hits_detail {
            impacted.insert(node.id.clone());
        }
    }
    impacted
}

/// Maximum per-file size inspected by [`search_workspace_files`] (1 MiB).
pub const WORKSPACE_SEARCH_MAX_FILE_BYTES: u64 = 1024 * 1024;
/// Maximum number of files scanned in a single [`search_workspace_files`] invocation.
pub const WORKSPACE_SEARCH_MAX_FILES_SCANNED: usize = 5_000;
/// Default maximum total matches returned by [`search_workspace_files`].
pub const WORKSPACE_SEARCH_DEFAULT_MAX_MATCHES: usize = 250;
/// Maximum display characters preserved per matched line snippet.
pub const WORKSPACE_SEARCH_MAX_LINE_CHARS: usize = 220;
/// Bounded regex compilation / DFA memory cap (1 MiB, matching `.hadron/rules.json`).
pub const WORKSPACE_SEARCH_REGEX_SIZE_LIMIT: usize = 1024 * 1024;

const WORKSPACE_SEARCH_SKIP_DIRS: &[&str] = &[
    ".git",
    ".hadron",
    "target",
    "node_modules",
    ".next",
    "dist",
    "build",
    ".venv",
    "__pycache__",
];

const WORKSPACE_SEARCH_BINARY_EXTENSIONS: &[&str] = &[
    "png", "jpg", "jpeg", "gif", "webp", "ico", "bmp", "ttf", "otf", "woff", "woff2", "exe",
    "dll", "so", "dylib", "rlib", "rmeta", "o", "obj", "pdb", "wasm", "zip", "tar", "gz", "zst",
    "7z", "pdf", "mp3", "mp4", "wav", "ogg", "sqlite", "db",
];

/// Fast extension-based filter to skip known binary assets before `metadata`/`read`
/// syscalls (the NUL-byte check in [`search_workspace_files_cancellable`] remains as
/// defence in depth for unrecognized binary formats).
pub fn is_likely_binary_extension(path: &std::path::Path) -> bool {
    let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
        return false;
    };
    WORKSPACE_SEARCH_BINARY_EXTENSIONS
        .iter()
        .any(|known| ext.eq_ignore_ascii_case(known))
}

/// Find the first valid UTF-8 byte range `(start, end)` matching `query` inside `line`
/// using the same bounded literal/regex rules as [`search_workspace_files_cancellable`].
pub fn find_query_match_range(
    line: &str,
    query: &str,
    case_sensitive: bool,
    use_regex: bool,
) -> Option<(usize, usize)> {
    let query = query.trim();
    if query.is_empty() || line.is_empty() {
        return None;
    }
    let pattern = if use_regex {
        query.to_string()
    } else {
        regex::escape(query)
    };
    let compiled = regex::RegexBuilder::new(&pattern)
        .case_insensitive(!case_sensitive)
        .size_limit(WORKSPACE_SEARCH_REGEX_SIZE_LIMIT)
        .dfa_size_limit(WORKSPACE_SEARCH_REGEX_SIZE_LIMIT)
        .build()
        .ok()?;
    let m = compiled.find(line)?;
    let (s, e) = (m.start(), m.end());
    (s < e && e <= line.len() && line.is_char_boundary(s) && line.is_char_boundary(e))
        .then_some((s, e))
}

/// Options controlling an off-thread workspace code search.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceSearchOptions {
    pub query: String,
    pub case_sensitive: bool,
    pub use_regex: bool,
    pub path_filter: String,
    pub max_matches: usize,
}

impl WorkspaceSearchOptions {
    pub fn new(query: impl Into<String>) -> Self {
        Self {
            query: query.into(),
            case_sensitive: false,
            use_regex: false,
            path_filter: String::new(),
            max_matches: WORKSPACE_SEARCH_DEFAULT_MAX_MATCHES,
        }
    }
}

/// A single line match returned by [`search_workspace_files`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceSearchMatch {
    /// 1-indexed line number in the source file.
    pub line: usize,
    /// 1-indexed character column of the match start on the original line.
    pub column: usize,
    /// Clipped line snippet (UTF-8 char-boundary safe, `\r` stripped).
    pub line_text: String,
    /// Valid UTF-8 byte range `(start, end)` of the matched span inside `line_text`.
    pub match_range: Option<(usize, usize)>,
}

/// Matches grouped under one workspace-relative file path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceSearchFileGroup {
    pub rel_path: String,
    pub matches: Vec<WorkspaceSearchMatch>,
}

/// Complete report from an off-thread [`search_workspace_files`] run.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct WorkspaceSearchReport {
    pub query: String,
    pub files: Vec<WorkspaceSearchFileGroup>,
    pub total_matches: usize,
    pub files_scanned: usize,
    pub truncated: bool,
    pub error: Option<String>,
}

/// Clip a potentially long line around `[match_start..match_end]` on valid UTF-8 char
/// boundaries, returning `(snippet, adjusted_match_range)`.
pub fn clip_search_line(
    line: &str,
    match_start: usize,
    match_end: usize,
    max_chars: usize,
) -> (String, Option<(usize, usize)>) {
    let trimmed = line.strip_suffix('\r').unwrap_or(line);
    let safe_start = match_start.min(trimmed.len());
    let safe_end = match_end.min(trimmed.len()).max(safe_start);
    let char_offsets: Vec<usize> = trimmed.char_indices().map(|(i, _)| i).collect();
    let total_chars = char_offsets.len();
    if total_chars == 0 || max_chars == 0 {
        return (String::new(), None);
    }

    if total_chars <= max_chars {
        let range = (safe_start < safe_end
            && trimmed.is_char_boundary(safe_start)
            && trimmed.is_char_boundary(safe_end))
        .then_some((safe_start, safe_end));
        return (trimmed.to_string(), range);
    }

    let match_start_char = char_offsets
        .binary_search(&safe_start)
        .unwrap_or_else(|i| i.min(total_chars.saturating_sub(1)));
    let lead_context = (max_chars / 3).max(16);
    let win_start_char = match_start_char.saturating_sub(lead_context);
    let win_end_char = (win_start_char + max_chars).min(total_chars);
    let win_start_char = win_end_char.saturating_sub(max_chars);

    let byte_start = char_offsets[win_start_char];
    let byte_end = if win_end_char >= total_chars {
        trimmed.len()
    } else {
        char_offsets[win_end_char]
    };

    let prefix = if win_start_char > 0 { "…" } else { "" };
    let suffix = if win_end_char < total_chars { "…" } else { "" };
    let slice = &trimmed[byte_start..byte_end];
    let snippet = format!("{prefix}{slice}{suffix}");

    let range = if safe_start >= byte_start && safe_start < byte_end {
        let adj_start = prefix.len() + (safe_start - byte_start);
        let clamped_end = safe_end.min(byte_end);
        let adj_end = prefix.len() + (clamped_end - byte_start);
        (adj_start < adj_end
            && snippet.is_char_boundary(adj_start)
            && snippet.is_char_boundary(adj_end))
        .then_some((adj_start, adj_end))
    } else {
        None
    };

    (snippet, range)
}

/// Extract a bounded 1-indexed `(line_number, line_text, is_target)` window around
/// `target_line` for the Chamber file preview jump card.
pub fn extract_line_context(
    content: &str,
    target_line: usize,
    radius: usize,
) -> Vec<(usize, String, bool)> {
    if target_line == 0 {
        return Vec::new();
    }
    let start_line = target_line.saturating_sub(radius).max(1);
    let end_line = target_line.saturating_add(radius);
    content
        .lines()
        .enumerate()
        .filter_map(|(ix, raw)| {
            let line_no = ix + 1;
            if line_no < start_line || line_no > end_line {
                return None;
            }
            let text = raw.strip_suffix('\r').unwrap_or(raw).to_string();
            Some((line_no, text, line_no == target_line))
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Chat media staging & drag-and-drop classification (off-thread only)
// ---------------------------------------------------------------------------

/// Maximum byte size accepted for clipboard/dropped/picked chat raster images (`8 MiB`),
/// matching `hadron-gluon`'s ACP screenshot extractor limit.
pub const MAX_CHAT_IMAGE_BYTES: usize = 8 * 1024 * 1024;

const MAX_BMP_DIMENSION: u32 = 16_384;
const MAX_BMP_PIXELS: u64 = 64_000_000;

/// A validated raster image staged atomically under `<repo_root>/.hadron/screenshots/`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StagedChatImage {
    pub rel_path: String,
    pub abs_path: std::path::PathBuf,
    pub format_label: &'static str,
    pub byte_len: u64,
    pub dimensions: Option<(u32, u32)>,
}

/// Result of classifying and staging dragged-and-dropped or picked paths off the UI thread.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DroppedChatOutcome {
    pub staged_images: Vec<StagedChatImage>,
    pub file_mentions: Vec<String>,
    pub rejected_reasons: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DetectedRasterFormat {
    Png,
    Jpeg,
    Webp,
    Gif,
    Bmp,
}

impl DetectedRasterFormat {
    fn label(self) -> &'static str {
        match self {
            Self::Png => "PNG",
            Self::Jpeg => "JPEG",
            Self::Webp => "WebP",
            Self::Gif => "GIF",
            Self::Bmp => "BMP",
        }
    }

    fn ext(self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Jpeg => "jpg",
            Self::Webp => "webp",
            Self::Gif => "gif",
            Self::Bmp => "bmp",
        }
    }
}

fn detect_supported_raster_magic(bytes: &[u8]) -> Option<DetectedRasterFormat> {
    if bytes.len() >= 8 && &bytes[0..8] == b"\x89PNG\r\n\x1a\n" {
        return Some(DetectedRasterFormat::Png);
    }
    if bytes.len() >= 3 && bytes[0] == 0xFF && bytes[1] == 0xD8 && bytes[2] == 0xFF {
        return Some(DetectedRasterFormat::Jpeg);
    }
    if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return Some(DetectedRasterFormat::Webp);
    }
    if bytes.len() >= 6 && (&bytes[0..6] == b"GIF87a" || &bytes[0..6] == b"GIF89a") {
        return Some(DetectedRasterFormat::Gif);
    }
    if bytes.len() >= 2 && &bytes[0..2] == b"BM" {
        return Some(DetectedRasterFormat::Bmp);
    }
    None
}

fn is_supported_image_extension(path: &std::path::Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| {
            matches!(
                ext.to_ascii_lowercase().as_str(),
                "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp"
            )
        })
}

/// Probes raster image dimensions from header bytes (works identically in headless and GUI builds).
pub(crate) fn probe_raster_dimensions(data: &[u8]) -> Option<(u32, u32)> {
    if data.len() >= 24 && &data[0..8] == b"\x89PNG\r\n\x1a\n" {
        let w = u32::from_be_bytes(data[16..20].try_into().ok()?);
        let h = u32::from_be_bytes(data[20..24].try_into().ok()?);
        return (w > 0 && h > 0).then_some((w, h));
    }
    if data.len() >= 10 && (&data[0..6] == b"GIF87a" || &data[0..6] == b"GIF89a") {
        let w = u16::from_le_bytes(data[6..8].try_into().ok()?) as u32;
        let h = u16::from_le_bytes(data[8..10].try_into().ok()?) as u32;
        return (w > 0 && h > 0).then_some((w, h));
    }
    if data.len() >= 4 && data[0] == 0xFF && data[1] == 0xD8 {
        let mut i = 2;
        while i + 9 <= data.len() {
            if data[i] != 0xFF {
                i += 1;
                continue;
            }
            let marker = data[i + 1];
            if (0xC0..=0xC3).contains(&marker)
                || (0xC5..=0xCB).contains(&marker)
                || (0xCD..=0xCF).contains(&marker)
            {
                let h = u16::from_be_bytes([data[i + 5], data[i + 6]]) as u32;
                let w = u16::from_be_bytes([data[i + 7], data[i + 8]]) as u32;
                if w > 0 && h > 0 {
                    return Some((w, h));
                }
            }
            if marker == 0xD9 || marker == 0xDA {
                break;
            }
            if i + 3 < data.len() {
                let len = u16::from_be_bytes([data[i + 2], data[i + 3]]) as usize;
                i += if len >= 2 { 2 + len } else { 2 };
            } else {
                break;
            }
        }
    }
    if data.len() >= 30 && &data[0..4] == b"RIFF" && &data[8..12] == b"WEBP" {
        if &data[12..16] == b"VP8 " {
            let w = (u16::from_le_bytes([data[26], data[27]]) & 0x3FFF) as u32;
            let h = (u16::from_le_bytes([data[28], data[29]]) & 0x3FFF) as u32;
            return (w > 0 && h > 0).then_some((w, h));
        } else if &data[12..16] == b"VP8L" && data.len() >= 25 {
            let b0 = data[21] as u32;
            let b1 = data[22] as u32;
            let b2 = data[23] as u32;
            let b3 = data[24] as u32;
            let w = 1 + (((b1 & 0x3F) << 8) | b0);
            let h = 1 + (((b3 & 0xF) << 10) | (b2 << 2) | ((b1 & 0xC0) >> 6));
            return Some((w, h));
        } else if &data[12..16] == b"VP8X" {
            let w = 1 + (data[24] as u32 | ((data[25] as u32) << 8) | ((data[26] as u32) << 16));
            let h = 1 + (data[27] as u32 | ((data[28] as u32) << 8) | ((data[29] as u32) << 16));
            return Some((w, h));
        }
    }
    None
}

fn crc32_ieee(data: &[u8]) -> u32 {
    let mut crc: u32 = 0xFFFF_FFFF;
    for &b in data {
        crc ^= b as u32;
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

fn adler32(data: &[u8]) -> u32 {
    const MOD_ADLER: u32 = 65_521;
    let mut s1: u32 = 1;
    let mut s2: u32 = 0;
    for &b in data {
        s1 = (s1 + b as u32) % MOD_ADLER;
        s2 = (s2 + s1) % MOD_ADLER;
    }
    (s2 << 16) | s1
}

fn push_png_chunk(out: &mut Vec<u8>, chunk_type: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    let crc_start = out.len();
    out.extend_from_slice(chunk_type);
    out.extend_from_slice(data);
    let crc = crc32_ieee(&out[crc_start..]);
    out.extend_from_slice(&crc.to_be_bytes());
}

fn encode_channel(pixel: u32, mask: u32) -> u8 {
    if mask == 0 {
        return 0;
    }
    let shift = mask.trailing_zeros();
    let max_val = mask >> shift;
    if max_val == 0 {
        return 0;
    }
    let val = (pixel & mask) >> shift;
    if max_val == 255 {
        val as u8
    } else {
        ((val as u64 * 255 + max_val as u64 / 2) / max_val as u64) as u8
    }
}

/// Pure-Rust converter from 24-bit or 32-bit uncompressed BMP (`BI_RGB` or `BI_BITFIELDS`,
/// bottom-up or top-down) into a valid PNG byte stream with zero external dependencies.
fn encode_bmp_to_png(bmp: &[u8]) -> Result<(Vec<u8>, u32, u32), String> {
    if bmp.len() < 54 || &bmp[0..2] != b"BM" {
        return Err("Invalid BMP header".to_string());
    }
    let pixel_offset = u32::from_le_bytes(bmp[10..14].try_into().map_err(|_| "Truncated BMP header")?) as usize;
    let dib_size = u32::from_le_bytes(bmp[14..18].try_into().map_err(|_| "Truncated DIB header")?) as usize;
    if dib_size < 40 || 14 + dib_size > bmp.len() {
        return Err(format!("Unsupported BMP DIB header size: {dib_size}"));
    }
    let width_i32 = i32::from_le_bytes(bmp[18..22].try_into().map_err(|_| "Truncated BMP width")?);
    let height_i32 = i32::from_le_bytes(bmp[22..26].try_into().map_err(|_| "Truncated BMP height")?);
    if width_i32 <= 0 || height_i32 == 0 || height_i32 == i32::MIN {
        return Err("Invalid BMP dimensions".to_string());
    }
    let width = width_i32 as u32;
    let top_down = height_i32 < 0;
    let height = height_i32.unsigned_abs();
    if width > MAX_BMP_DIMENSION || height > MAX_BMP_DIMENSION || (width as u64) * (height as u64) > MAX_BMP_PIXELS {
        return Err(format!("BMP dimensions too large: {width}x{height}"));
    }
    let planes = u16::from_le_bytes(bmp[26..28].try_into().map_err(|_| "Truncated BMP planes")?);
    let bpp = u16::from_le_bytes(bmp[28..30].try_into().map_err(|_| "Truncated BMP bpp")?);
    let compression = u32::from_le_bytes(bmp[30..34].try_into().map_err(|_| "Truncated BMP compression")?);
    if planes != 1 {
        return Err(format!("Unsupported BMP color planes: {planes}"));
    }
    if bpp != 24 && bpp != 32 {
        return Err(format!("Unsupported BMP bit depth: {bpp}-bit (expected 24 or 32)"));
    }
    if compression != 0 && !(compression == 3 && bpp == 32) {
        return Err(format!("Unsupported BMP compression mode: {compression}"));
    }

    let (r_mask, g_mask, b_mask, a_mask) = if compression == 3 {
        let mask_start = if dib_size >= 56 { 14 + 40 } else { 14 + dib_size };
        if mask_start + 12 > bmp.len() {
            return Err("Truncated BMP bitfields masks".to_string());
        }
        let r = u32::from_le_bytes(bmp[mask_start..mask_start + 4].try_into().map_err(|_| "Truncated BMP R mask")?);
        let g = u32::from_le_bytes(bmp[mask_start + 4..mask_start + 8].try_into().map_err(|_| "Truncated BMP G mask")?);
        let b = u32::from_le_bytes(bmp[mask_start + 8..mask_start + 12].try_into().map_err(|_| "Truncated BMP B mask")?);
        let a = if mask_start + 16 <= bmp.len() && (dib_size >= 56 || pixel_offset >= mask_start + 16) {
            u32::from_le_bytes(bmp[mask_start + 12..mask_start + 16].try_into().map_err(|_| "Truncated BMP A mask")?)
        } else {
            0
        };
        (r, g, b, a)
    } else {
        (0x00FF_0000, 0x0000_FF00, 0x0000_00FF, if bpp == 32 { 0xFF00_0000 } else { 0 })
    };

    let bytes_per_pixel = (bpp / 8) as usize;
    let row_stride = (width as usize)
        .checked_mul(bytes_per_pixel)
        .and_then(|n| n.checked_add(3))
        .map(|n| n & !3)
        .ok_or_else(|| "BMP row stride overflow".to_string())?;
    let required_len = row_stride
        .checked_mul(height as usize)
        .and_then(|n| n.checked_add(pixel_offset))
        .ok_or_else(|| "BMP pixel buffer overflow".to_string())?;
    if bmp.len() < required_len {
        return Err("Truncated BMP pixel data".to_string());
    }

    // First pass for 32-bit BMPs: treat all-zero or all-255 alpha as opaque RGB to keep PNGs smaller
    // (critical for 1080p screenshots staying under the 8 MiB ACP cap without DEFLATE compression).
    let use_alpha = if bpp == 32 && a_mask != 0 {
        let mut saw_partial = false;
        let mut saw_zero = false;
        let mut saw_opaque = false;
        for y in 0..height as usize {
            let src_y = if top_down { y } else { height as usize - 1 - y };
            let row = &bmp[pixel_offset + src_y * row_stride..pixel_offset + src_y * row_stride + width as usize * 4];
            for px in row.chunks_exact(4) {
                let word = u32::from_le_bytes([px[0], px[1], px[2], px[3]]);
                let a = encode_channel(word, a_mask);
                if a == 0 {
                    saw_zero = true;
                } else if a == 255 {
                    saw_opaque = true;
                } else {
                    saw_partial = true;
                    break;
                }
            }
            if saw_partial {
                break;
            }
        }
        saw_partial || (saw_zero && saw_opaque)
    } else {
        false
    };

    let color_type: u8 = if use_alpha { 6 } else { 2 };
    let out_bpp: usize = if use_alpha { 4 } else { 3 };
    let scanline_len = 1 + width as usize * out_bpp;
    let raw_len = scanline_len
        .checked_mul(height as usize)
        .ok_or_else(|| "PNG scanline buffer overflow".to_string())?;
    let mut raw = Vec::with_capacity(raw_len);

    for y in 0..height as usize {
        raw.push(0); // PNG filter type 0 (None)
        let src_y = if top_down { y } else { height as usize - 1 - y };
        let row_start = pixel_offset + src_y * row_stride;
        let row_end = row_start + width as usize * bytes_per_pixel;
        let row = &bmp[row_start..row_end];
        if bpp == 24 {
            for px in row.chunks_exact(3) {
                raw.push(px[2]); // R
                raw.push(px[1]); // G
                raw.push(px[0]); // B
            }
        } else {
            for px in row.chunks_exact(4) {
                let word = u32::from_le_bytes([px[0], px[1], px[2], px[3]]);
                raw.push(encode_channel(word, r_mask));
                raw.push(encode_channel(word, g_mask));
                raw.push(encode_channel(word, b_mask));
                if use_alpha {
                    raw.push(encode_channel(word, a_mask));
                }
            }
        }
    }

    // Wrap raw scanlines in an RFC 1950 zlib stream using uncompressed RFC 1951 stored blocks.
    let block_count = raw.len().div_ceil(65_535).max(1);
    let mut zlib = Vec::with_capacity(2 + raw.len() + block_count * 5 + 4);
    zlib.extend_from_slice(&[0x78, 0x01]);
    let mut offset = 0usize;
    while offset < raw.len() || raw.is_empty() {
        let remaining = raw.len() - offset;
        let chunk_len = remaining.min(65_535);
        let is_final = offset + chunk_len >= raw.len();
        zlib.push(if is_final { 0x01 } else { 0x00 });
        let len_u16 = chunk_len as u16;
        zlib.extend_from_slice(&len_u16.to_le_bytes());
        zlib.extend_from_slice(&(!len_u16).to_le_bytes());
        zlib.extend_from_slice(&raw[offset..offset + chunk_len]);
        offset += chunk_len;
        if is_final {
            break;
        }
    }
    zlib.extend_from_slice(&adler32(&raw).to_be_bytes());

    let mut png = Vec::with_capacity(8 + 25 + 12 + zlib.len() + 12);
    png.extend_from_slice(b"\x89PNG\r\n\x1a\n");
    let mut ihdr = [0u8; 13];
    ihdr[0..4].copy_from_slice(&width.to_be_bytes());
    ihdr[4..8].copy_from_slice(&height.to_be_bytes());
    ihdr[8] = 8; // bit depth
    ihdr[9] = color_type;
    push_png_chunk(&mut png, b"IHDR", &ihdr);
    push_png_chunk(&mut png, b"IDAT", &zlib);
    push_png_chunk(&mut png, b"IEND", &[]);

    if png.len() > MAX_CHAT_IMAGE_BYTES {
        return Err(format!(
            "Converted PNG exceeds {} MiB limit ({} bytes)",
            MAX_CHAT_IMAGE_BYTES / (1024 * 1024),
            png.len()
        ));
    }

    Ok((png, width, height))
}

fn stage_image_bytes_with_prefix(
    repo_root: &std::path::Path,
    prefix: &str,
    _format_hint: Option<&str>,
    bytes: &[u8],
) -> Result<StagedChatImage, String> {
    if bytes.is_empty() {
        return Err("Image data is empty".to_string());
    }
    if bytes.len() > MAX_CHAT_IMAGE_BYTES {
        return Err(format!(
            "Image exceeds {} MiB limit ({} bytes)",
            MAX_CHAT_IMAGE_BYTES / (1024 * 1024),
            bytes.len()
        ));
    }
    let detected = detect_supported_raster_magic(bytes)
        .ok_or_else(|| "Unsupported or invalid image data (allowed: PNG, JPEG, WebP, GIF, BMP)".to_string())?;

    let (final_bytes, format_label, ext, dimensions): (Vec<u8>, &'static str, &'static str, Option<(u32, u32)>) =
        match detected {
            DetectedRasterFormat::Bmp => {
                let (png, w, h) = encode_bmp_to_png(bytes)?;
                (png, "PNG", "png", Some((w, h)))
            }
            other => {
                let dims = probe_raster_dimensions(bytes);
                (bytes.to_vec(), other.label(), other.ext(), dims)
            }
        };

    let filename = format!(
        "{prefix}-{}.{}",
        hadron_lattice::Ulid::new().to_string().to_ascii_lowercase(),
        ext
    );
    let rel_path = format!(".hadron/screenshots/{filename}");
    let target = repo_root.join(".hadron").join("screenshots").join(&filename);
    if !hadron_forge::browser_bridge::is_jailed_screenshot_path(repo_root, &target) {
        return Err("Refused to stage image outside jailed .hadron/screenshots/".to_string());
    }
    hadron_lattice::json_store::write_bytes_atomic(&target, &final_bytes)?;
    if !hadron_forge::browser_bridge::is_jailed_screenshot_path(repo_root, &target) {
        return match std::fs::remove_file(&target) {
            Ok(()) => Err("Staged image escaped jailed .hadron/screenshots/".to_string()),
            Err(cleanup_err) => Err(format!(
                "Staged image escaped jailed .hadron/screenshots/ (cleanup failed: {cleanup_err})"
            )),
        };
    }

    Ok(StagedChatImage {
        rel_path,
        abs_path: target,
        format_label,
        byte_len: final_bytes.len() as u64,
        dimensions,
    })
}

/// Validate and atomically stage raw clipboard image bytes into `<repo_root>/.hadron/screenshots/paste-<ulid>.<ext>`.
///
/// Validates magic bytes (`PNG`/`JPEG`/`WebP`/`GIF`/`BMP`), enforces `<= 8 MiB`, transcodes
/// 24/32-bit BMP (e.g. Windows Snipping Tool `CF_DIB`) to PNG in pure Rust, and verifies
/// canonical jail containment via `hadron_forge::browser_bridge::is_jailed_screenshot_path`.
pub fn stage_clipboard_image_bytes(
    repo_root: &std::path::Path,
    format_hint: Option<&str>,
    bytes: &[u8],
) -> Result<StagedChatImage, String> {
    stage_image_bytes_with_prefix(repo_root, "paste", format_hint, bytes)
}

fn read_image_file_bounded_for_staging(
    path: &std::path::Path,
    repo_root: &std::path::Path,
) -> Result<StagedChatImage, String> {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string());
    let sym_meta = std::fs::symlink_metadata(path)
        .map_err(|e| format!("Cannot inspect '{name}': {e}"))?;
    if sym_meta.file_type().is_symlink() {
        return Err(format!("Rejected symlink image: {name}"));
    }
    if sym_meta.is_dir() {
        return Err(format!("Ignored directory: {name}"));
    }
    if !is_supported_image_extension(path) {
        return Err(format!(
            "Unsupported image format: {name} (allowed: png, jpg, jpeg, webp, gif, bmp)"
        ));
    }
    let bytes = hadron_lattice::json_store::read_bounded_bytes(path, MAX_CHAT_IMAGE_BYTES)
        .map_err(|err| {
            if err.is_too_large() {
                format!(
                    "Image '{name}' exceeds {} MiB limit",
                    MAX_CHAT_IMAGE_BYTES / (1024 * 1024)
                )
            } else {
                format!("Failed to read image '{name}': {err}")
            }
        })?;
    let hint = path.extension().and_then(|e| e.to_str());
    stage_image_bytes_with_prefix(repo_root, "drop", hint, &bytes)
}

/// Classify and stage dragged-and-dropped file paths off the UI thread.
///
/// - Supported raster images (inside or outside the workspace) are validated and staged
///   atomically into `<repo_root>/.hadron/screenshots/drop-<ulid>.<ext>`.
/// - Non-image regular files strictly inside canonical `repo_root` emit `@relative/path` mentions.
/// - Directories, symlink escapes, oversized files, invalid images, and external non-image files
///   are reported in `rejected_reasons`.
pub fn classify_and_stage_dropped_paths(
    repo_root: &std::path::Path,
    paths: &[std::path::PathBuf],
) -> DroppedChatOutcome {
    let mut outcome = DroppedChatOutcome::default();
    let canon_root = hadron_lattice::sys::paths::canonicalize(repo_root).ok();

    for path in paths {
        let display_name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.display().to_string());

        let sym_meta = match std::fs::symlink_metadata(path) {
            Ok(m) => m,
            Err(e) => {
                outcome
                    .rejected_reasons
                    .push(format!("Cannot access '{display_name}': {e}"));
                continue;
            }
        };

        if sym_meta.file_type().is_symlink() {
            let escapes = match (&canon_root, hadron_lattice::sys::paths::canonicalize(path)) {
                (Some(root), Ok(target)) => !target.starts_with(root),
                _ => true,
            };
            if escapes {
                outcome
                    .rejected_reasons
                    .push(format!("Rejected symlink escaping workspace: {display_name}"));
                continue;
            }
            // Symlink pointing inside repo_root: only allow non-image workspace mention if target is a file.
            let Ok(target) = hadron_lattice::sys::paths::canonicalize(path) else {
                outcome
                    .rejected_reasons
                    .push(format!("Rejected unreadable symlink: {display_name}"));
                continue;
            };
            if target.is_dir() {
                outcome
                    .rejected_reasons
                    .push(format!("Ignored directory: {display_name}"));
                continue;
            }
            if is_supported_image_extension(&target) {
                outcome
                    .rejected_reasons
                    .push(format!("Rejected symlink image: {display_name}"));
                continue;
            }
            if let Some(root) = &canon_root {
                if let Ok(rel) = target.strip_prefix(root) {
                    let rel_str = rel.to_string_lossy().replace('\\', "/");
                    outcome.file_mentions.push(format!("@{rel_str}"));
                    continue;
                }
            }
            outcome
                .rejected_reasons
                .push(format!("Rejected symlink escaping workspace: {display_name}"));
            continue;
        }

        if sym_meta.is_dir() {
            outcome
                .rejected_reasons
                .push(format!("Ignored directory: {display_name}"));
            continue;
        }

        if is_supported_image_extension(path) {
            match read_image_file_bounded_for_staging(path, repo_root) {
                Ok(staged) => outcome.staged_images.push(staged),
                Err(reason) => outcome.rejected_reasons.push(reason),
            }
            continue;
        }

        if let Some(root) = &canon_root {
            if let Ok(canon_path) = hadron_lattice::sys::paths::canonicalize(path) {
                if let Ok(rel) = canon_path.strip_prefix(root) {
                    let rel_str = rel.to_string_lossy().replace('\\', "/");
                    outcome.file_mentions.push(format!("@{rel_str}"));
                    continue;
                }
            }
        }

        outcome.rejected_reasons.push(format!(
            "Skipped external non-image file: {display_name} (drop workspace files or images)"
        ));
    }

    outcome
}

/// Validate and stage image paths selected via the composer Attach Image file picker.
pub fn stage_picked_image_paths(
    repo_root: &std::path::Path,
    paths: &[std::path::PathBuf],
) -> DroppedChatOutcome {
    let mut outcome = DroppedChatOutcome::default();
    for path in paths {
        match read_image_file_bounded_for_staging(path, repo_root) {
            Ok(staged) => outcome.staged_images.push(staged),
            Err(reason) => outcome.rejected_reasons.push(reason),
        }
    }
    outcome
}

/// Search workspace text files strictly inside `repo_root` (no symlinks, skipping
/// `.git`/`.hadron`/`target`/`node_modules`, binaries, and files > 1 MiB) using
/// either literal substring matching or bounded regex (`1 MiB` size/DFA cap).
///
/// Cooperatively checks `cancel_seq.load(Ordering::Relaxed) != my_seq` on every
/// directory and file entry, returning `None` promptly when superseded by a newer
/// search keystroke.
pub fn search_workspace_files_cancellable(
    repo_root: &std::path::Path,
    opts: &WorkspaceSearchOptions,
    cancel_seq: &std::sync::atomic::AtomicU64,
    my_seq: u64,
) -> Option<WorkspaceSearchReport> {
    use std::sync::atomic::Ordering;

    if cancel_seq.load(Ordering::Relaxed) != my_seq {
        return None;
    }

    let query = opts.query.trim();
    if query.is_empty() {
        return Some(WorkspaceSearchReport::default());
    }

    let pattern = if opts.use_regex {
        query.to_string()
    } else {
        regex::escape(query)
    };

    let compiled = match regex::RegexBuilder::new(&pattern)
        .case_insensitive(!opts.case_sensitive)
        .size_limit(WORKSPACE_SEARCH_REGEX_SIZE_LIMIT)
        .dfa_size_limit(WORKSPACE_SEARCH_REGEX_SIZE_LIMIT)
        .build()
    {
        Ok(re) => re,
        Err(err) => {
            return Some(WorkspaceSearchReport {
                query: query.to_string(),
                error: Some(format!("Invalid regex: {err}")),
                ..Default::default()
            });
        }
    };

    let canonical_root = match hadron_lattice::sys::paths::canonicalize(repo_root) {
        Ok(p) => p,
        Err(err) => {
            return Some(WorkspaceSearchReport {
                query: query.to_string(),
                error: Some(format!("Cannot access workspace root: {err}")),
                ..Default::default()
            });
        }
    };

    let path_filter_lower = opts.path_filter.trim().to_lowercase();
    let max_matches = opts.max_matches.max(1);
    let mut report = WorkspaceSearchReport {
        query: query.to_string(),
        ..Default::default()
    };

    let mut stack: Vec<std::path::PathBuf> = vec![canonical_root.clone()];
    while let Some(dir) = stack.pop() {
        if cancel_seq.load(Ordering::Relaxed) != my_seq {
            return None;
        }
        if report.total_matches >= max_matches
            || report.files_scanned >= WORKSPACE_SEARCH_MAX_FILES_SCANNED
        {
            report.truncated = true;
            break;
        }

        let Ok(read_dir) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut entries: Vec<_> = read_dir.flatten().collect();
        entries.sort_by_key(|e| e.file_name());

        // Push subdirectories in reverse order onto the LIFO stack so traversal
        // order matches deterministic lexicographical order.
        let mut subdirs: Vec<std::path::PathBuf> = Vec::new();
        for entry in entries {
            if cancel_seq.load(Ordering::Relaxed) != my_seq {
                return None;
            }
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            // Never follow symlinks during recursive workspace search (jail invariant).
            if file_type.is_symlink() {
                continue;
            }
            let path = entry.path();
            if !path.starts_with(&canonical_root) {
                continue;
            }

            if file_type.is_dir() {
                if let Some(name) = entry.file_name().to_str() {
                    if WORKSPACE_SEARCH_SKIP_DIRS.contains(&name) {
                        continue;
                    }
                }
                subdirs.push(path);
                continue;
            }
            if !file_type.is_file() {
                continue;
            }
            if is_likely_binary_extension(&path) {
                continue;
            }

            let rel = match path.strip_prefix(&canonical_root) {
                Ok(r) => r.to_string_lossy().replace('\\', "/"),
                Err(_) => continue,
            };
            if !path_filter_lower.is_empty() && !rel.to_lowercase().contains(&path_filter_lower) {
                continue;
            }

            if report.files_scanned >= WORKSPACE_SEARCH_MAX_FILES_SCANNED {
                report.truncated = true;
                break;
            }
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            if meta.len() > WORKSPACE_SEARCH_MAX_FILE_BYTES {
                continue;
            }

            report.files_scanned += 1;
            let Some(bytes) =
                read_searchable_workspace_file(&path, WORKSPACE_SEARCH_MAX_FILE_BYTES as usize)
            else {
                continue;
            };
            // Defence-in-depth NUL-byte check for binary files without a known extension.
            if bytes.contains(&0) {
                continue;
            }
            let Ok(content) = std::str::from_utf8(&bytes) else {
                continue;
            };

            let mut file_matches: Vec<WorkspaceSearchMatch> = Vec::new();
            for (ix, raw_line) in content.lines().enumerate() {
                let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
                if let Some(m) = compiled.find(line) {
                    let column = line[..m.start()].chars().count() + 1;
                    let (line_text, match_range) = clip_search_line(
                        line,
                        m.start(),
                        m.end(),
                        WORKSPACE_SEARCH_MAX_LINE_CHARS,
                    );
                    file_matches.push(WorkspaceSearchMatch {
                        line: ix + 1,
                        column,
                        line_text,
                        match_range,
                    });
                    report.total_matches += 1;
                    if report.total_matches >= max_matches {
                        report.truncated = true;
                        break;
                    }
                }
            }
            if !file_matches.is_empty() {
                report.files.push(WorkspaceSearchFileGroup {
                    rel_path: rel,
                    matches: file_matches,
                });
            }
            if report.total_matches >= max_matches {
                break;
            }
        }

        for sub in subdirs.into_iter().rev() {
            stack.push(sub);
        }
    }

    report.files.sort_by(|a, b| a.rel_path.cmp(&b.rel_path));
    Some(report)
}

/// Read a workspace file strictly bounded to `max_bytes` via SSOT `read_bounded_bytes`,
/// closing the post-`metadata()` TOCTOU growth window during workspace search.
fn read_searchable_workspace_file(path: &std::path::Path, max_bytes: usize) -> Option<Vec<u8>> {
    hadron_lattice::json_store::read_bounded_bytes(path, max_bytes).ok()
}

/// Non-cancellable convenience wrapper around [`search_workspace_files_cancellable`].
pub fn search_workspace_files(
    repo_root: &std::path::Path,
    opts: &WorkspaceSearchOptions,
) -> WorkspaceSearchReport {
    let seq = std::sync::atomic::AtomicU64::new(1);
    search_workspace_files_cancellable(repo_root, opts, &seq, 1).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE_FEATURES_MD: &str = r#"# Hadron Workspace Feature Map

| Feature | Description | Status | Entrypoint Files |
|---|---|---|---|
| **Chamber GUI** | Display-only GPUI desktop & headless CLI (`--no-default-features`) | Active — `v0.33.95` | `crates/hadron-chamber/src/{lib,launcher,workspace_io}.rs`, `crates/hadron-chamber/src/app/{mod,widgets}.rs` |
| **Tokenized Theme System** | 8 presets (7 dark + light) and WCAG tokens | Active — `v0.33.91` | `crates/hadron-chamber/src/{theme,config}.rs`, `crates/hadron-chamber/src/app/widgets.rs` |
| **Declarative Gate Rules & Audit CLI** | Repo `.hadron/rules.json`, standalone `hadron audit-diff|rules|hook` (`markdown`/`json`), and settings | Active — `v0.33.89` | `crates/hadron-gatekeeper/src/invariant_linter.rs`, `crates/hadron-gluon/src/{cli,hooks}.rs` |
| **Hadron Forge / MCP** | CAS editing and MCP tools | Active — `v0.33.89` | `crates/hadron-forge/`, `crates/hadron-forge-mcp/src/tools/{mod,gate}.rs` |

## Component Logic & Details

### Tokenized Theme Engine & Semantic Status Tokens
- **Status**: Live — `v0.33.91`
- **Files**: `crates/hadron-chamber/src/config.rs`, `crates/hadron-chamber/src/theme.rs`
- **Logic**: 100% tokenized color palette across Chamber GUI.
  1. Supports 8 built-in presets.

### Tool Mediation & MCP Editing Suite (hadron-forge & hadron-forge-mcp)
- **Status**: Live
- **Files**: `crates/hadron-forge/`, `crates/hadron-forge-mcp/`
- **Logic**: Multi-language AST block parser and CAS file engine.
"#;

    #[test]
    fn expand_brace_paths_handles_single_nested_and_multiple_groups() {
        assert_eq!(
            expand_brace_paths("crates/hadron-chamber/src/{lib,launcher,workspace_io}.rs"),
            vec![
                "crates/hadron-chamber/src/lib.rs",
                "crates/hadron-chamber/src/launcher.rs",
                "crates/hadron-chamber/src/workspace_io.rs",
            ]
        );
        assert_eq!(
            expand_brace_paths("crates/hadron-chamber/src/{headless_runner,app/update}.rs"),
            vec![
                "crates/hadron-chamber/src/headless_runner.rs",
                "crates/hadron-chamber/src/app/update.rs",
            ]
        );
        assert_eq!(
            expand_brace_paths(".github/workflows/{release,ci}.yml"),
            vec![
                ".github/workflows/release.yml",
                ".github/workflows/ci.yml",
            ]
        );
        assert_eq!(
            expand_brace_paths("a/{b,c}/{x,y}.rs"),
            vec!["a/b/x.rs", "a/b/y.rs", "a/c/x.rs", "a/c/y.rs"]
        );
        // Unbalanced braces degrade gracefully to the literal normalized path
        assert_eq!(
            expand_brace_paths("./crates/foo/{bar.rs"),
            vec!["crates/foo/{bar.rs"]
        );
    }

    #[test]
    fn parse_features_markdown_parses_table_pipes_in_code_edges_details_and_positions() {
        let graph = parse_features_markdown(SAMPLE_FEATURES_MD);
        assert!(graph.source_present);
        assert_eq!(graph.nodes.len(), 4);
        assert_eq!(graph.positions.len(), 4);

        let chamber = graph.nodes.iter().find(|n| n.id == "chamber-gui").unwrap();
        assert_eq!(chamber.title, "Chamber GUI");
        assert_eq!(chamber.status, "Active — v0.33.95");
        assert_eq!(chamber.status_kind, "Active");
        assert_eq!(
            chamber.entrypoints,
            vec![
                "crates/hadron-chamber/src/lib.rs",
                "crates/hadron-chamber/src/launcher.rs",
                "crates/hadron-chamber/src/workspace_io.rs",
                "crates/hadron-chamber/src/app/mod.rs",
                "crates/hadron-chamber/src/app/widgets.rs",
            ]
        );
        assert_eq!(chamber.crates, vec!["hadron-chamber"]);
        assert_eq!(chamber.tier, 0);

        // Pipe inside inline code (`hadron audit-diff|rules|hook`) must not split table columns!
        let rules = graph
            .nodes
            .iter()
            .find(|n| n.id == "declarative-gate-rules-audit-cli")
            .unwrap();
        assert!(rules.description.contains("hadron audit-diff|rules|hook"));
        assert_eq!(rules.status, "Active — v0.33.89");
        assert_eq!(
            rules.crates,
            vec!["hadron-gatekeeper", "hadron-gluon"]
        );

        // Shared crate + shared entrypoint file edge between Chamber GUI and Tokenized Theme System
        let edge = graph
            .edges
            .iter()
            .find(|e| e.source_id == "chamber-gui" && e.target_id == "tokenized-theme-system")
            .expect("expected edge between chamber-gui and tokenized-theme-system");
        assert_eq!(edge.shared_crates, vec!["hadron-chamber"]);
        assert_eq!(
            edge.shared_files,
            vec!["crates/hadron-chamber/src/app/widgets.rs"]
        );
        assert_eq!(edge.weight, 4); // 1 shared file * 3 + 1 shared crate

        // Component Logic & Details matched to corresponding features
        assert_eq!(graph.component_details.len(), 2);
        let theme = graph
            .nodes
            .iter()
            .find(|n| n.id == "tokenized-theme-system")
            .unwrap();
        assert_eq!(theme.details.len(), 1);
        assert_eq!(
            theme.details[0].title,
            "Tokenized Theme Engine & Semantic Status Tokens"
        );
        assert!(theme.details[0].logic.contains("Supports 8 built-in presets."));

        let forge = graph
            .nodes
            .iter()
            .find(|n| n.id == "hadron-forge-mcp")
            .unwrap();
        assert_eq!(forge.details.len(), 1);
        assert!(forge.details[0].title.contains("Tool Mediation"));

        // Deterministic layout yields identical positions on repeated parses
        let graph2 = parse_features_markdown(SAMPLE_FEATURES_MD);
        assert_eq!(graph.positions, graph2.positions);
    }

    #[test]
    fn matching_modified_features_matches_exact_windows_and_directory_prefix_paths() {
        let graph = parse_features_markdown(SAMPLE_FEATURES_MD);
        let modified = vec![
            r".\crates\hadron-chamber\src\workspace_io.rs".to_string(),
            "crates/hadron-forge/src/git.rs".to_string(),
            "unrelated/file.txt".to_string(),
        ];
        let impacted = matching_modified_features(&graph, &modified);
        assert!(impacted.contains("chamber-gui"));
        assert!(impacted.contains("hadron-forge-mcp"));
        assert!(!impacted.contains("declarative-gate-rules-audit-cli"));
        assert_eq!(impacted.len(), 2);

        assert!(matching_modified_features(&graph, &[]).is_empty());
    }

    #[test]
    fn cached_feature_graph_handles_missing_and_empty_features_md() {
        let empty = parse_features_markdown("");
        assert!(!empty.source_present);
        assert!(empty.nodes.is_empty());
        assert!(empty.edges.is_empty());
        assert!(empty.positions.is_empty());

        let tmp = std::env::temp_dir().join(format!(
            "hadron_feature_graph_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();

        let missing = CachedFeatureGraph::build(&tmp);
        assert!(!missing.source_present);
        assert!(missing.nodes.is_empty());

        let nucleus_dir = tmp.join(".hadron").join("nucleus");
        std::fs::create_dir_all(&nucleus_dir).unwrap();
        std::fs::write(nucleus_dir.join("features.md"), SAMPLE_FEATURES_MD).unwrap();
        let built = CachedFeatureGraph::build(&tmp);
        assert!(built.source_present);
        assert_eq!(built.nodes.len(), 4);
        assert_ne!(compute_features_fingerprint(&tmp), 0);

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn visualizer_graphs_disk_cache_feature_roundtrip_and_legacy_deserialization() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let nucleus_dir = root.join(".hadron/nucleus");
        std::fs::create_dir_all(&nucleus_dir).unwrap();
        std::fs::write(nucleus_dir.join("features.md"), SAMPLE_FEATURES_MD).unwrap();

        let fg = CachedFeatureGraph::build(root);
        let fp = compute_features_fingerprint(root);
        let crate_graph = CachedCrateGraph::build(root);
        let nucleus_graph = CachedNucleusGraph::build(root);
        let crate_fp = compute_crate_graph_fingerprint(root);
        let nucleus_fp = compute_nucleus_graph_fingerprint(root);

        let full_cache = VisualizerGraphsDiskCache {
            schema_version: VISUALIZER_GRAPHS_SCHEMA_VERSION,
            crate_fingerprint: Some(crate_fp),
            crate_graph: Some(crate_graph.clone()),
            nucleus_fingerprint: Some(nucleus_fp),
            nucleus_graph: Some(nucleus_graph.clone()),
            feature_fingerprint: Some(fp),
            feature_graph: Some(fg.clone()),
            forward_incompatible: false,
        };
        full_cache.save(root).unwrap();

        let saved_raw: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(VisualizerGraphsDiskCache::cache_path(root)).unwrap(),
        )
        .unwrap();
        assert_eq!(
            saved_raw.get("schema_version").and_then(|v| v.as_u64()),
            Some(VISUALIZER_GRAPHS_SCHEMA_VERSION as u64),
            "saved cache must persist frozen schema_version field"
        );
        assert!(
            saved_raw.get("version").is_none(),
            "saved cache must emit schema_version rather than legacy version"
        );

        let loaded = VisualizerGraphsDiskCache::load(root);
        assert_eq!(loaded.schema_version, VISUALIZER_GRAPHS_SCHEMA_VERSION);
        assert!(!loaded.forward_incompatible);
        assert_eq!(loaded.feature_fingerprint, Some(fp));
        assert_eq!(loaded.feature_graph.as_ref(), Some(&fg));
        assert_eq!(loaded.crate_graph.as_ref(), Some(&crate_graph));
        assert_eq!(loaded.nucleus_graph.as_ref(), Some(&nucleus_graph));

        // Legacy v2 cache JSON using `"version": 2` and lacking `feature_fingerprint`/`feature_graph`
        // must deserialize cleanly, preserve crate/nucleus entries, rebuild only the missing feature
        // graph, and migrate on-disk JSON to `"schema_version": 2`.
        let legacy_json = serde_json::json!({
            "version": VISUALIZER_GRAPHS_SCHEMA_VERSION,
            "crate_fingerprint": crate_fp,
            "crate_graph": crate_graph,
            "nucleus_fingerprint": nucleus_fp,
            "nucleus_graph": nucleus_graph,
        });
        hadron_lattice::json_store::write_json_atomic(
            &VisualizerGraphsDiskCache::cache_path(root),
            &legacy_json,
        )
        .unwrap();

        let mut legacy_loaded = VisualizerGraphsDiskCache::load(root);
        assert_eq!(legacy_loaded.schema_version, VISUALIZER_GRAPHS_SCHEMA_VERSION);
        assert!(!legacy_loaded.forward_incompatible);
        assert!(legacy_loaded.crate_graph.is_some());
        assert!(legacy_loaded.nucleus_graph.is_some());
        assert_eq!(legacy_loaded.feature_fingerprint, None);
        assert_eq!(legacy_loaded.feature_graph, None);

        let (rebuilt_cg, rebuilt_ng, rebuilt_fg) =
            legacy_loaded.revalidate(root, false, false, false);
        assert!(rebuilt_cg.is_none(), "legacy crate graph should stay cached");
        assert!(rebuilt_ng.is_none(), "legacy nucleus graph should stay cached");
        let built_fg = rebuilt_fg.expect("missing feature graph must be rebuilt");
        assert_eq!(built_fg, fg);

        let migrated_raw: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(VisualizerGraphsDiskCache::cache_path(root)).unwrap(),
        )
        .unwrap();
        assert_eq!(
            migrated_raw.get("schema_version").and_then(|v| v.as_u64()),
            Some(VISUALIZER_GRAPHS_SCHEMA_VERSION as u64)
        );
        assert!(migrated_raw.get("version").is_none());

        let after_legacy = VisualizerGraphsDiskCache::load(root);
        assert_eq!(after_legacy.feature_fingerprint, Some(fp));
        assert_eq!(after_legacy.feature_graph.as_ref(), Some(&fg));
    }

    #[test]
    fn visualizer_graphs_disk_cache_migrates_stale_v1_and_preserves_forward_schema_versions() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let nucleus_dir = root.join(".hadron/nucleus");
        std::fs::create_dir_all(&nucleus_dir).unwrap();
        std::fs::write(nucleus_dir.join("features.md"), SAMPLE_FEATURES_MD).unwrap();
        let cache_path = VisualizerGraphsDiskCache::cache_path(root);

        // 1. Legacy v1 cache (`"version": 1`) is outdated -> rebuilds cleanly and upgrades to schema_version 2.
        hadron_lattice::json_store::write_text_atomic(&cache_path, r#"{"version": 1}"#).unwrap();
        let mut stale_v1 = VisualizerGraphsDiskCache::load(root);
        assert!(!stale_v1.forward_incompatible);
        assert!(stale_v1.feature_graph.is_none());
        let (_, _, rebuilt_fg) = stale_v1.revalidate(root, false, false, false);
        assert!(rebuilt_fg.is_some());
        let upgraded: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&cache_path).unwrap()).unwrap();
        assert_eq!(
            upgraded.get("schema_version").and_then(|v| v.as_u64()),
            Some(VISUALIZER_GRAPHS_SCHEMA_VERSION as u64)
        );

        // 2. Forward-incompatible `schema_version: 99` (even with unknown future fields) must fail
        //    `try_load`, mark `load` as `forward_incompatible`, and NEVER be overwritten by
        //    `save()`, `revalidate()`, or `build_and_save()`.
        let future_schema_body = "{\n  \"schema_version\": 99,\n  \"future_graph\": {\"v\": 99}\n}\n";
        hadron_lattice::json_store::write_text_atomic(&cache_path, future_schema_body).unwrap();

        let err = VisualizerGraphsDiskCache::try_load(root)
            .expect_err("schema_version 99 must be rejected by check_schema_version");
        assert!(
            err.contains("schema_version 99"),
            "expected check_schema_version diagnostic, got: {err}"
        );

        let mut loaded_future = VisualizerGraphsDiskCache::load(root);
        assert!(loaded_future.forward_incompatible);
        assert!(loaded_future.crate_graph.is_none());
        assert!(loaded_future.nucleus_graph.is_none());
        assert!(loaded_future.feature_graph.is_none());

        loaded_future.save(root).unwrap();
        assert_eq!(
            std::fs::read_to_string(&cache_path).unwrap(),
            future_schema_body,
            "save() must not overwrite forward-incompatible cache"
        );

        let (cg, ng, fg) = loaded_future.revalidate(root, false, false, false);
        assert!(cg.is_some() && ng.is_some() && fg.is_some(), "in-memory graphs still build");
        assert_eq!(
            std::fs::read_to_string(&cache_path).unwrap(),
            future_schema_body,
            "revalidate() must not overwrite forward-incompatible cache"
        );

        let _ = CachedNucleusGraph::build_and_save(root);
        assert_eq!(
            std::fs::read_to_string(&cache_path).unwrap(),
            future_schema_body,
            "CachedNucleusGraph::build_and_save() must not overwrite forward-incompatible cache"
        );

        let _ = CachedFeatureGraph::build_and_save(root);
        assert_eq!(
            std::fs::read_to_string(&cache_path).unwrap(),
            future_schema_body,
            "CachedFeatureGraph::build_and_save() must not overwrite forward-incompatible cache"
        );

        // 3. Forward-incompatible legacy `"version": 99` without `schema_version` is also guarded.
        let future_legacy_body = "{\n  \"version\": 99,\n  \"future_field\": true\n}\n";
        hadron_lattice::json_store::write_text_atomic(&cache_path, future_legacy_body).unwrap();
        assert!(VisualizerGraphsDiskCache::try_load(root).is_err());
        let mut loaded_legacy_future = VisualizerGraphsDiskCache::load(root);
        assert!(loaded_legacy_future.forward_incompatible);
        let _ = loaded_legacy_future.revalidate(root, false, false, false);
        assert_eq!(
            std::fs::read_to_string(&cache_path).unwrap(),
            future_legacy_body,
            "legacy version > CURRENT must also never be overwritten"
        );

        // 4. Null `schema_version` falls back to legacy `"version"` (so `{"schema_version": null, "version": 99}`
        //    is still rejected by `try_load` and never overwritten).
        let null_schema_future_body =
            "{\n  \"schema_version\": null,\n  \"version\": 99,\n  \"future_field\": true\n}\n";
        hadron_lattice::json_store::write_text_atomic(&cache_path, null_schema_future_body)
            .unwrap();
        let err = VisualizerGraphsDiskCache::try_load(root)
            .expect_err("null schema_version with version 99 must be rejected");
        assert!(err.contains("99"), "unexpected error: {err}");
        let mut loaded_null_future = VisualizerGraphsDiskCache::load(root);
        assert!(loaded_null_future.forward_incompatible);
        loaded_null_future.save(root).unwrap();
        let _ = loaded_null_future.revalidate(root, false, false, false);
        let _ = CachedNucleusGraph::build_and_save(root);
        let _ = CachedFeatureGraph::build_and_save(root);
        assert_eq!(
            std::fs::read_to_string(&cache_path).unwrap(),
            null_schema_future_body,
            "null schema_version + version 99 cache must never be overwritten"
        );
    }

    #[test]
    fn visualizer_graphs_disk_cache_feature_revalidate_stale_fresh_and_build_and_save() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let nucleus_dir = root.join(".hadron/nucleus");
        std::fs::create_dir_all(&nucleus_dir).unwrap();
        std::fs::write(nucleus_dir.join("features.md"), SAMPLE_FEATURES_MD).unwrap();

        // Cold revalidate builds all three graphs and writes disk cache.
        let mut cache = VisualizerGraphsDiskCache::load(root);
        let (_, _, cold_fg) = cache.revalidate(root, false, false, false);
        let fg_1 = cold_fg.expect("cold cache must build feature graph");
        assert_eq!(fg_1.nodes.len(), 4);
        assert!(VisualizerGraphsDiskCache::cache_path(root).is_file());

        // Fresh revalidate skips rebuild for all unchanged graphs.
        let mut fresh = VisualizerGraphsDiskCache::load(root);
        let (hit_cg, hit_ng, hit_fg) = fresh.revalidate(root, false, false, false);
        assert!(hit_cg.is_none());
        assert!(hit_ng.is_none());
        assert!(hit_fg.is_none(), "unchanged features.md must skip rebuild");

        // Force flag rebuilds feature graph even when fingerprint matches.
        let (_, _, forced_fg) = fresh.revalidate(root, false, false, true);
        assert!(forced_fg.is_some(), "force_feature must rebuild");

        // Updating features.md invalidates feature fingerprint and rebuilds on revalidate.
        let updated_md = SAMPLE_FEATURES_MD.replacen(
            "\n\n## Component Logic & Details",
            "\n| **New Feature** | Added feature row | Active | `crates/hadron-lattice/src/lib.rs` |\n\n## Component Logic & Details",
            1,
        );
        std::fs::write(nucleus_dir.join("features.md"), &updated_md).unwrap();
        let new_fp = compute_features_fingerprint(root);
        assert_ne!(fresh.feature_fingerprint, Some(new_fp));

        let (cg_after_edit, _, fg_after_edit) = fresh.revalidate(root, false, false, false);
        assert!(cg_after_edit.is_none(), "crate graph must remain cached");
        let fg_2 = fg_after_edit.expect("stale features.md must trigger rebuild");
        assert_eq!(fg_2.nodes.len(), 5);
        assert_eq!(
            VisualizerGraphsDiskCache::load(root).feature_graph.as_ref(),
            Some(&fg_2)
        );

        // CachedFeatureGraph::build_and_save updates disk cache while preserving crate/nucleus graphs.
        let extra_md = updated_md.replacen(
            "\n\n## Component Logic & Details",
            "\n| **Second Extra** | Another feature | Active | `crates/hadron-gluon/src/lib.rs` |\n\n## Component Logic & Details",
            1,
        );
        std::fs::write(nucleus_dir.join("features.md"), &extra_md).unwrap();
        let saved_fg = CachedFeatureGraph::build_and_save(root);
        assert_eq!(saved_fg.nodes.len(), 6);

        let reloaded = VisualizerGraphsDiskCache::load(root);
        assert_eq!(
            reloaded.feature_fingerprint,
            Some(compute_features_fingerprint(root))
        );
        assert_eq!(reloaded.feature_graph.as_ref(), Some(&saved_fg));
        assert!(
            reloaded.crate_graph.is_some() && reloaded.nucleus_graph.is_some(),
            "build_and_save must preserve existing crate and nucleus cache entries"
        );
    }

    #[test]
    fn workspace_search_literal_case_regex_and_path_filter() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::create_dir_all(root.join("docs")).unwrap();
        std::fs::create_dir_all(root.join(".git")).unwrap();
        std::fs::create_dir_all(root.join(".hadron")).unwrap();
        std::fs::create_dir_all(root.join("target")).unwrap();

        std::fs::write(
            root.join("src/main.rs"),
            "fn NeedleFn() {}\nlet needle_val = 42;\n// café needle 🚀\n",
        )
        .unwrap();
        std::fs::write(root.join("docs/guide.md"), "Guide mentions NEEDLE here.\n").unwrap();
        std::fs::write(root.join(".git/config"), "needle in git\n").unwrap();
        std::fs::write(root.join(".hadron/field.jsonl"), "needle in hadron\n").unwrap();
        std::fs::write(root.join("target/out.rs"), "needle in target\n").unwrap();
        std::fs::write(root.join("src/bin.dat"), b"\x00\x01needle\x00binary").unwrap();

        // Case-insensitive literal skips .git/.hadron/target and binaries.
        let report = search_workspace_files(root, &WorkspaceSearchOptions::new("needle"));
        assert!(report.error.is_none());
        assert_eq!(report.files.len(), 2);
        assert_eq!(report.files[0].rel_path, "docs/guide.md");
        assert_eq!(report.files[1].rel_path, "src/main.rs");
        assert_eq!(report.total_matches, 4);
        let utf8_match = &report.files[1].matches[2];
        assert_eq!(utf8_match.line, 3);
        let (s, e) = utf8_match.match_range.expect("match range on UTF-8 line");
        assert_eq!(&utf8_match.line_text[s..e], "needle");

        // Case-sensitive literal narrows matches.
        let mut cs_opts = WorkspaceSearchOptions::new("NeedleFn");
        cs_opts.case_sensitive = true;
        let cs_report = search_workspace_files(root, &cs_opts);
        assert_eq!(cs_report.total_matches, 1);
        assert_eq!(cs_report.files[0].rel_path, "src/main.rs");

        // Regex search + path filter.
        let mut re_opts = WorkspaceSearchOptions::new(r"needle_\w+\s*=\s*\d+");
        re_opts.use_regex = true;
        re_opts.path_filter = "src/".to_string();
        let re_report = search_workspace_files(root, &re_opts);
        assert!(re_report.error.is_none());
        assert_eq!(re_report.total_matches, 1);
        assert_eq!(re_report.files[0].matches[0].line, 2);

        // Invalid regex returns structured error without panicking.
        let mut bad_re = WorkspaceSearchOptions::new("[unclosed");
        bad_re.use_regex = true;
        let bad_report = search_workspace_files(root, &bad_re);
        assert!(bad_report.error.as_deref().is_some_and(|e| e.contains("Invalid regex")));
        assert_eq!(bad_report.total_matches, 0);
    }

    #[test]
    fn workspace_search_truncates_at_max_matches_and_skips_symlinks() {
        let tmp = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let root = tmp.path();
        std::fs::write(outside.path().join("secret.txt"), "secret_token\n").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(outside.path().join("secret.txt"), root.join("link.txt"))
            .unwrap();

        let body = (1..=10)
            .map(|i| format!("line {i} secret_token"))
            .collect::<Vec<_>>()
            .join("\n");
        std::fs::write(root.join("a.txt"), body).unwrap();

        let mut opts = WorkspaceSearchOptions::new("secret_token");
        opts.max_matches = 3;
        let report = search_workspace_files(root, &opts);
        assert_eq!(report.total_matches, 3);
        assert!(report.truncated);
        assert!(
            report.files.iter().all(|g| g.rel_path != "link.txt"),
            "symlinks must never be followed during workspace search"
        );
    }

    #[test]
    fn clip_search_line_and_extract_line_context_are_utf8_safe() {
        let prefix = "é".repeat(120);
        let suffix = "🚀".repeat(120);
        let long_line = format!("{prefix}TARGET_SYM{suffix}");
        let start = long_line.find("TARGET_SYM").unwrap();
        let end = start + "TARGET_SYM".len();
        let (snippet, range) = clip_search_line(&long_line, start, end, 60);
        let (s, e) = range.expect("clipped snippet must preserve match range");
        assert_eq!(&snippet[s..e], "TARGET_SYM");
        assert!(snippet.starts_with('…') && snippet.ends_with('…'));

        let content = "l1\nl2\nl3\nl4\nl5\nl6\nl7\n";
        let ctx = extract_line_context(content, 4, 2);
        assert_eq!(
            ctx,
            vec![
                (2, "l2".to_string(), false),
                (3, "l3".to_string(), false),
                (4, "l4".to_string(), true),
                (5, "l5".to_string(), false),
                (6, "l6".to_string(), false),
            ]
        );
        assert!(extract_line_context(content, 0, 2).is_empty());
    }

    #[test]
    fn workspace_search_cancellable_aborts_when_seq_changes_and_skips_binary_extensions() {
        use std::sync::atomic::AtomicU64;

        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        std::fs::write(root.join("code.rs"), "fn plan_wave() {}\n").unwrap();
        // Plain UTF-8 text disguised with binary extensions must still be skipped
        // before metadata/read syscalls.
        std::fs::write(root.join("icon.PNG"), "plan_wave inside png\n").unwrap();
        std::fs::write(root.join("module.wasm"), "plan_wave inside wasm\n").unwrap();
        std::fs::write(root.join("cache.sqlite"), "plan_wave inside sqlite\n").unwrap();
        // Unrecognized extension containing NUL byte is caught by defence-in-depth check.
        std::fs::write(root.join("blob.custom"), b"plan_wave\x00binary").unwrap();

        assert!(is_likely_binary_extension(std::path::Path::new("logo.PNG")));
        assert!(is_likely_binary_extension(std::path::Path::new("lib.rlib")));
        assert!(!is_likely_binary_extension(std::path::Path::new("src/main.rs")));
        assert!(!is_likely_binary_extension(std::path::Path::new("Makefile")));

        let opts = WorkspaceSearchOptions::new("plan_wave");
        let stale_seq = AtomicU64::new(9);
        assert!(
            search_workspace_files_cancellable(root, &opts, &stale_seq, 8).is_none(),
            "superseded seq must cancel before scanning"
        );

        let live_seq = AtomicU64::new(9);
        let report = search_workspace_files_cancellable(root, &opts, &live_seq, 9)
            .expect("matching seq must complete scan");
        assert_eq!(report.files.len(), 1);
        assert_eq!(report.files[0].rel_path, "code.rs");
        // Only code.rs + blob.custom should be counted as scanned (3 binary extensions skipped before stat/read).
        assert_eq!(report.files_scanned, 2);
    }

    #[test]
    fn find_query_match_range_is_utf8_safe_for_literal_and_regex() {
        let line = "  // café 🚀 plan_search(42)";
        let (s, e) = find_query_match_range(line, "PLAN_SEARCH", false, false)
            .expect("case-insensitive literal match");
        assert_eq!(&line[s..e], "plan_search");

        assert!(find_query_match_range(line, "PLAN_SEARCH", true, false).is_none());

        let (rs, re) = find_query_match_range(line, r"plan_\w+\(\d+\)", false, true)
            .expect("regex match");
        assert_eq!(&line[rs..re], "plan_search(42)");

        assert!(find_query_match_range(line, "", false, false).is_none());
        assert!(find_query_match_range(line, "   ", false, false).is_none());
        assert!(find_query_match_range(line, "[unclosed", false, true).is_none());
        assert!(find_query_match_range(line, "^", false, true).is_none());
    }

    #[test]
    fn read_searchable_workspace_file_enforces_bound_without_stat_toctou() {
        let tmp = tempfile::tempdir().unwrap();
        let exact = tmp.path().join("exact.txt");
        std::fs::write(&exact, b"0123456789").unwrap();
        assert_eq!(
            read_searchable_workspace_file(&exact, 10).as_deref(),
            Some(&b"0123456789"[..])
        );
        assert!(
            read_searchable_workspace_file(&exact, 9).is_none(),
            "bounded read must reject files exceeding max_bytes even without a prior metadata check"
        );

        let oversized = tmp.path().join("oversized.rs");
        let mut big = vec![b'a'; (WORKSPACE_SEARCH_MAX_FILE_BYTES as usize) + 16];
        big[..9].copy_from_slice(b"needle123");
        std::fs::write(&oversized, &big).unwrap();
        std::fs::write(tmp.path().join("small.rs"), "let x = \"needle123\";\n").unwrap();

        let report = search_workspace_files(tmp.path(), &WorkspaceSearchOptions::new("needle123"));
        assert_eq!(report.files.len(), 1);
        assert_eq!(report.files[0].rel_path, "small.rs");
    }

    #[test]
    fn remove_dead_link_from_note_rejects_oversized_note_as_invalid_data() {
        let tmp = tempfile::tempdir().unwrap();
        let notes = tmp.path().join("notes");
        std::fs::create_dir_all(&notes).unwrap();
        let big = vec![b'x'; MAX_NUCLEUS_DOC_BYTES + 1];
        std::fs::write(notes.join("huge-note.md"), &big).unwrap();

        let err = remove_dead_link_from_note(tmp.path(), "huge-note", "dead-target")
            .expect_err("oversized note must be rejected");
        assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);
    }

    #[test]
    fn index_orphan_note_preserves_oversized_index_md_without_overwriting() {
        let tmp = tempfile::tempdir().unwrap();
        let notes = tmp.path().join("notes");
        std::fs::create_dir_all(&notes).unwrap();
        std::fs::write(
            notes.join("new-lesson.md"),
            "---\ndescription: fresh lesson\n---\nBody.\n",
        )
        .unwrap();

        let index_path = tmp.path().join("index.md");
        let oversized = vec![b'x'; MAX_NUCLEUS_DOC_BYTES + 1];
        std::fs::write(&index_path, &oversized).unwrap();

        let err = index_orphan_note(tmp.path(), "new-lesson")
            .expect_err("oversized index.md must return InvalidData instead of wiping index.md");
        assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);
        assert_eq!(
            std::fs::metadata(&index_path).unwrap().len() as usize,
            oversized.len(),
            "existing oversized index.md must remain intact on disk"
        );
    }

    fn make_test_bmp(width: u32, height: i32, bpp: u16, compression: u32) -> Vec<u8> {
        let abs_h = height.unsigned_abs();
        let bytes_per_px = (bpp / 8) as usize;
        let stride = (width as usize * bytes_per_px + 3) & !3;
        let mask_len = if compression == 3 { 16 } else { 0 };
        let header_size = 40usize + mask_len;
        let pixel_offset = 14 + header_size;
        let total_size = pixel_offset + stride * abs_h as usize;
        let mut buf = vec![0u8; total_size];
        buf[0..2].copy_from_slice(b"BM");
        buf[2..6].copy_from_slice(&(total_size as u32).to_le_bytes());
        buf[10..14].copy_from_slice(&(pixel_offset as u32).to_le_bytes());
        buf[14..18].copy_from_slice(&(header_size as u32).to_le_bytes());
        buf[18..22].copy_from_slice(&(width as i32).to_le_bytes());
        buf[22..26].copy_from_slice(&height.to_le_bytes());
        buf[26..28].copy_from_slice(&1u16.to_le_bytes());
        buf[28..30].copy_from_slice(&bpp.to_le_bytes());
        buf[30..34].copy_from_slice(&compression.to_le_bytes());
        if compression == 3 {
            // Standard BGRA bitfields
            buf[54..58].copy_from_slice(&0x00FF_0000u32.to_le_bytes());
            buf[58..62].copy_from_slice(&0x0000_FF00u32.to_le_bytes());
            buf[62..66].copy_from_slice(&0x0000_00FFu32.to_le_bytes());
            buf[66..70].copy_from_slice(&0xFF00_0000u32.to_le_bytes());
        }
        // Fill first row with bright red (BGR = 0, 0, 255)
        for x in 0..width as usize {
            let p = pixel_offset + x * bytes_per_px;
            buf[p] = 0;
            buf[p + 1] = 0;
            buf[p + 2] = 255;
            if bpp == 32 {
                buf[p + 3] = 255;
            }
        }
        buf
    }

    fn minimal_png_bytes(width: u32, height: u32) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(b"\x89PNG\r\n\x1a\n");
        let mut ihdr = [0u8; 13];
        ihdr[0..4].copy_from_slice(&width.to_be_bytes());
        ihdr[4..8].copy_from_slice(&height.to_be_bytes());
        ihdr[8] = 8;
        ihdr[9] = 2;
        push_png_chunk(&mut out, b"IHDR", &ihdr);
        push_png_chunk(&mut out, b"IEND", &[]);
        out
    }

    #[test]
    fn stage_clipboard_image_bytes_validates_magic_size_and_transcodes_bmp() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();

        // Valid PNG stages under .hadron/screenshots/paste-*.png with probed dims.
        let png = minimal_png_bytes(12, 34);
        let staged_png = stage_clipboard_image_bytes(root, Some("png"), &png).expect("stage png");
        assert!(staged_png.rel_path.starts_with(".hadron/screenshots/paste-"));
        assert!(staged_png.rel_path.ends_with(".png"));
        assert_eq!(staged_png.format_label, "PNG");
        assert_eq!(staged_png.dimensions, Some((12, 34)));
        assert!(hadron_forge::browser_bridge::is_jailed_screenshot_path(
            root,
            &staged_png.abs_path
        ));
        assert_eq!(std::fs::read(&staged_png.abs_path).unwrap(), png);

        // 24-bit bottom-up BMP and 32-bit top-down BI_BITFIELDS BMP transcode to valid PNG.
        for bmp in [
            make_test_bmp(3, 2, 24, 0),
            make_test_bmp(4, -3, 32, 3),
        ] {
            let expected_w = u32::from_le_bytes(bmp[18..22].try_into().unwrap());
            let expected_h = i32::from_le_bytes(bmp[22..26].try_into().unwrap()).unsigned_abs();
            let staged_bmp = stage_clipboard_image_bytes(root, Some("bmp"), &bmp).expect("stage bmp");
            assert_eq!(staged_bmp.format_label, "PNG");
            assert!(staged_bmp.rel_path.ends_with(".png"));
            assert_eq!(staged_bmp.dimensions, Some((expected_w, expected_h)));
            let written = std::fs::read(&staged_bmp.abs_path).unwrap();
            assert_eq!(&written[0..8], b"\x89PNG\r\n\x1a\n");
            assert_eq!(&written[12..16], b"IHDR");
            assert_eq!(probe_raster_dimensions(&written), Some((expected_w, expected_h)));
        }

        // Reject invalid magic (e.g. HTML/SVG spoofed with .png hint).
        let err_magic = stage_clipboard_image_bytes(root, Some("png"), b"<svg xmlns='x'/>")
            .expect_err("must reject invalid magic");
        assert!(err_magic.contains("Unsupported"));

        // Reject empty and oversized payloads.
        assert!(stage_clipboard_image_bytes(root, None, b"").is_err());
        let mut huge = minimal_png_bytes(1, 1);
        huge.resize(MAX_CHAT_IMAGE_BYTES + 1, 0);
        let err_size = stage_clipboard_image_bytes(root, Some("png"), &huge)
            .expect_err("must reject oversized image");
        assert!(err_size.contains("limit"));
    }

    #[test]
    fn classify_and_stage_dropped_paths_handles_images_workspace_files_and_rejections() {
        let repo = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let root = repo.path();

        let ws_doc = root.join("src").join("lib.rs");
        std::fs::create_dir_all(ws_doc.parent().unwrap()).unwrap();
        std::fs::write(&ws_doc, "pub fn ok() {}\n").unwrap();

        let ws_dir = root.join("docs");
        std::fs::create_dir_all(&ws_dir).unwrap();

        let ext_img = outside.path().join("shot.png");
        std::fs::write(&ext_img, minimal_png_bytes(8, 6)).unwrap();

        let ext_txt = outside.path().join("notes.txt");
        std::fs::write(&ext_txt, "external").unwrap();

        let bad_img = outside.path().join("fake.png");
        std::fs::write(&bad_img, b"not a real png").unwrap();

        let big_img = outside.path().join("big.png");
        let mut big = minimal_png_bytes(1, 1);
        big.resize(MAX_CHAT_IMAGE_BYTES + 1, 0);
        std::fs::write(&big_img, big).unwrap();

        #[allow(unused_mut)]
        let mut paths = vec![ws_doc, ws_dir, ext_img.clone(), ext_txt, bad_img, big_img];
        #[cfg(unix)]
        {
            let link_escape = root.join("escape.rs");
            std::os::unix::fs::symlink(outside.path().join("notes.txt"), &link_escape).unwrap();
            let link_img = outside.path().join("link.png");
            std::os::unix::fs::symlink(&ext_img, &link_img).unwrap();
            let in_repo_img = root.join("in_repo.png");
            std::fs::write(&in_repo_img, minimal_png_bytes(2, 2)).unwrap();
            let in_repo_link_img = root.join("in_repo_link.png");
            std::os::unix::fs::symlink(&in_repo_img, &in_repo_link_img).unwrap();
            paths.push(link_escape);
            paths.push(link_img);
            paths.push(in_repo_link_img);
        }

        let outcome = classify_and_stage_dropped_paths(root, &paths);
        assert_eq!(outcome.staged_images.len(), 1);
        assert!(outcome.staged_images[0].rel_path.starts_with(".hadron/screenshots/drop-"));
        assert_eq!(outcome.staged_images[0].dimensions, Some((8, 6)));
        assert_eq!(outcome.file_mentions, vec!["@src/lib.rs".to_string()]);
        assert!(outcome.rejected_reasons.iter().any(|r| r.contains("directory")));
        assert!(outcome.rejected_reasons.iter().any(|r| r.contains("external non-image")));
        assert!(outcome.rejected_reasons.iter().any(|r| r.contains("Unsupported")));
        assert!(outcome.rejected_reasons.iter().any(|r| r.contains("limit")));
        #[cfg(unix)]
        {
            assert!(outcome.rejected_reasons.iter().any(|r| r.contains("symlink escaping")));
            assert!(outcome.rejected_reasons.iter().any(|r| r.contains("symlink image")));
        }

        // stage_picked_image_paths accepts valid raster images and rejects non-images.
        let picked = stage_picked_image_paths(root, &[ext_img, outside.path().join("notes.txt")]);
        assert_eq!(picked.staged_images.len(), 1);
        assert_eq!(picked.rejected_reasons.len(), 1);
        assert!(picked.rejected_reasons[0].contains("Unsupported image format"));
    }

    #[cfg(unix)]
    #[test]
    fn stage_clipboard_image_bytes_rejects_symlinked_screenshots_dir() {
        let repo = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(repo.path().join(".hadron")).unwrap();
        std::os::unix::fs::symlink(outside.path(), repo.path().join(".hadron/screenshots"))
            .unwrap();

        let err = stage_clipboard_image_bytes(repo.path(), Some("png"), &minimal_png_bytes(4, 4))
            .expect_err("must reject symlinked .hadron/screenshots/");
        assert!(err.contains("jailed"));
    }
}
