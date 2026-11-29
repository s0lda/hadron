//! Embedded local hybrid semantic code and memory graph.
//!
//! Provides pure-Rust, zero-native-dependency hybrid BM25 + 128-d L2-normalized
//! dense vector indexing and retrieval for AST symbol blocks, nucleus notes, and
//! documentation chunks, with schema-versioned atomic JSON persistence via
//! [`crate::json_store`].

use std::collections::{HashMap, HashSet};
use std::path::Path;

use anyhow::anyhow;
use serde::{Deserialize, Serialize};

use crate::json_store::{check_schema_version, read_json_if_exists, write_json_atomic};

/// Dimensionality of dense L2-normalized feature-hashed text embeddings.
pub const EMBED_DIM: usize = 128;

/// On-disk schema version for persisted semantic index files.
pub const SEMANTIC_INDEX_SCHEMA_VERSION: u32 = 1;

/// Minimum cosine similarity required for a pure semantic (zero lexical overlap) hit.
const PURE_SEMANTIC_COSINE_FLOOR: f32 = 0.25;

/// Origin category for an indexed semantic chunk.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SemanticChunkSource {
    #[default]
    Code,
    Nucleus,
}

/// One indexed code or memory chunk.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SemanticChunk {
    pub path: String,
    pub symbol: String,
    pub doc: String,
    #[serde(default)]
    pub source: SemanticChunkSource,
}

/// A search hit with hybrid relevance score.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SemanticSearchResult {
    pub chunk: SemanticChunk,
    pub score: f32,
}

/// Summary statistics for an active [`SemanticGraphIndex`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SemanticIndexStats {
    pub total_chunks: usize,
    pub code_chunks: usize,
    pub nucleus_chunks: usize,
    pub tracked_files: usize,
    pub embedding_dim: usize,
    pub schema_version: u32,
}

#[derive(Debug, Serialize, Deserialize)]
struct PersistedSemanticChunk {
    path: String,
    symbol: String,
    doc: String,
    #[serde(default)]
    source: SemanticChunkSource,
    #[serde(default)]
    embedding: Vec<f32>,
}

#[derive(Debug, Serialize, Deserialize)]
struct PersistedSemanticIndex {
    #[serde(default)]
    schema_version: u32,
    #[serde(default)]
    embedding_dim: usize,
    #[serde(default)]
    source_hashes: HashMap<String, u64>,
    #[serde(default)]
    source_stats: HashMap<String, (u64, u64)>,
    #[serde(default)]
    chunks: Vec<PersistedSemanticChunk>,
}

/// In-memory & disk-persisted hybrid BM25 + dense vector semantic graph index.
#[derive(Debug, Clone, Default)]
pub struct SemanticGraphIndex {
    chunks: Vec<SemanticChunk>,
    embeddings: Vec<[f32; EMBED_DIM]>,
    doc_term_freqs: Vec<HashMap<String, u32>>,
    doc_lengths: Vec<u32>,
    /// Inverted index mapping stemmed term -> set of chunk indices.
    inverted_index: HashMap<String, HashSet<usize>>,
    /// Content hash per logical source path for incremental re-indexing.
    source_hashes: HashMap<String, u64>,
    /// Cached `(mtime_secs, len)` per logical source path to skip full-file reads.
    source_stats: HashMap<String, (u64, u64)>,
}

impl SemanticGraphIndex {
    /// Creates an empty in-memory semantic index.
    pub fn new_in_memory() -> Self {
        Self::default()
    }

    /// Deterministic 64-bit FNV-1a content hash for incremental staleness checks.
    pub fn content_hash(bytes: &[u8]) -> u64 {
        fnv1a_64(bytes)
    }

    /// Returns true if `path` is already tracked with the exact same `hash`.
    pub fn is_source_current(&self, path: &str, hash: u64) -> bool {
        self.source_hashes.get(path).copied() == Some(hash)
    }

    /// Returns true if `path` has matching `(mtime_secs, len)` metadata (with a non-zero
    /// `mtime_secs`) and a recorded content hash, allowing callers to skip reading the file.
    pub fn is_source_stat_current(&self, path: &str, mtime_secs: u64, len: u64) -> bool {
        mtime_secs > 0
            && self.source_hashes.contains_key(path)
            && self.source_stats.get(path).copied() == Some((mtime_secs, len))
    }

    /// Records `(mtime_secs, len)` metadata for an already-tracked `path`.
    pub fn set_source_stat(&mut self, path: &str, mtime_secs: u64, len: u64) {
        if mtime_secs > 0 {
            self.source_stats.insert(path.to_string(), (mtime_secs, len));
        }
    }

    /// Indexes a single code chunk (defaults to [`SemanticChunkSource::Code`]).
    pub fn index_chunk(&mut self, path: &str, symbol: &str, doc: &str) -> anyhow::Result<()> {
        self.index_chunk_with_source(path, symbol, doc, SemanticChunkSource::Code)
    }

    /// Indexes a single chunk with an explicit [`SemanticChunkSource`].
    pub fn index_chunk_with_source(
        &mut self,
        path: &str,
        symbol: &str,
        doc: &str,
        source: SemanticChunkSource,
    ) -> anyhow::Result<()> {
        let chunk = SemanticChunk {
            path: path.to_string(),
            symbol: symbol.to_string(),
            doc: doc.to_string(),
            source,
        };
        let embedding = embed_chunk(&chunk);
        self.push_chunk_with_embedding(chunk, embedding);
        Ok(())
    }

    /// Replaces all chunks belonging to `path` and updates its recorded `content_hash`.
    pub fn replace_path_chunks(
        &mut self,
        path: &str,
        content_hash: u64,
        source: SemanticChunkSource,
        items: Vec<(String, String)>,
    ) {
        let had_existing = self.chunks.iter().any(|c| c.path == path);
        if had_existing {
            let mut kept_chunks = Vec::with_capacity(self.chunks.len());
            let mut kept_embeddings = Vec::with_capacity(self.embeddings.len());
            for (chunk, emb) in self.chunks.drain(..).zip(self.embeddings.drain(..)) {
                if chunk.path != path {
                    kept_chunks.push(chunk);
                    kept_embeddings.push(emb);
                }
            }
            self.chunks = kept_chunks;
            self.embeddings = kept_embeddings;
            self.rebuild_lexical_structures();
        }

        for (symbol, doc) in items {
            let chunk = SemanticChunk {
                path: path.to_string(),
                symbol,
                doc,
                source,
            };
            let embedding = embed_chunk(&chunk);
            self.push_chunk_with_embedding(chunk, embedding);
        }
        self.source_hashes.insert(path.to_string(), content_hash);
    }

    /// Removes any tracked paths not present in `live_paths`. Returns `true` if any
    /// chunks or source hashes were removed.
    pub fn retain_paths(&mut self, live_paths: &HashSet<String>) -> bool {
        let before_chunks = self.chunks.len();
        let before_hashes = self.source_hashes.len();
        let before_stats = self.source_stats.len();

        self.source_hashes.retain(|path, _| live_paths.contains(path));
        self.source_stats.retain(|path, _| live_paths.contains(path));

        if self.chunks.iter().any(|c| !live_paths.contains(&c.path)) {
            let mut kept_chunks = Vec::with_capacity(self.chunks.len());
            let mut kept_embeddings = Vec::with_capacity(self.embeddings.len());
            for (chunk, emb) in self.chunks.drain(..).zip(self.embeddings.drain(..)) {
                if live_paths.contains(&chunk.path) {
                    kept_chunks.push(chunk);
                    kept_embeddings.push(emb);
                }
            }
            self.chunks = kept_chunks;
            self.embeddings = kept_embeddings;
            self.rebuild_lexical_structures();
        }

        self.chunks.len() != before_chunks
            || self.source_hashes.len() != before_hashes
            || self.source_stats.len() != before_stats
    }

    /// Searches for the top `limit` relevant chunks matching `query` using hybrid
    /// BM25 + dense cosine similarity scoring.
    pub fn search(&self, query: &str, limit: usize) -> anyhow::Result<Vec<SemanticSearchResult>> {
        self.search_filtered(query, limit, None)
    }

    /// Searches for the top `limit` relevant chunks matching `query`, optionally
    /// restricted to a single [`SemanticChunkSource`].
    pub fn search_filtered(
        &self,
        query: &str,
        limit: usize,
        source_filter: Option<SemanticChunkSource>,
    ) -> anyhow::Result<Vec<SemanticSearchResult>> {
        if self.chunks.is_empty() || limit == 0 {
            return Ok(Vec::new());
        }

        let query_terms = tokenize_and_stem(query);
        if query_terms.is_empty() {
            return Ok(Vec::new());
        }

        let query_vec = embed_text(query);
        let n_docs = self.chunks.len() as f32;
        let avg_doc_len = if self.doc_lengths.is_empty() {
            1.0
        } else {
            (self.doc_lengths.iter().map(|&l| l as f32).sum::<f32>() / n_docs).max(1.0)
        };

        // BM25 parameters (Robertson-Sparck Jones standard defaults).
        const K1: f32 = 1.2;
        const B: f32 = 0.75;

        // Deduplicated query terms for BM25 accumulation.
        let mut unique_query_terms: Vec<String> = Vec::new();
        for term in &query_terms {
            if !unique_query_terms.contains(term) {
                unique_query_terms.push(term.clone());
            }
        }

        let mut bm25_scores: HashMap<usize, f32> = HashMap::new();
        for term in &unique_query_terms {
            if let Some(matching_indices) = self.inverted_index.get(term) {
                let df = matching_indices.len() as f32;
                let idf = ((n_docs - df + 0.5) / (df + 0.5) + 1.0).ln().max(0.1);
                for &idx in matching_indices {
                    if let Some(filter) = source_filter {
                        if self.chunks[idx].source != filter {
                            continue;
                        }
                    }
                    let tf = self.doc_term_freqs[idx].get(term).copied().unwrap_or(0) as f32;
                    let dl = self.doc_lengths[idx] as f32;
                    let denom = tf + K1 * (1.0 - B + B * (dl / avg_doc_len));
                    let mut term_score = idf * ((tf * (K1 + 1.0)) / denom.max(1e-6));

                    // Path and symbol boosts prioritize direct code/note targets.
                    let chunk = &self.chunks[idx];
                    if chunk.symbol.to_ascii_lowercase().contains(term.as_str()) {
                        term_score += 1.5;
                    }
                    if chunk.path.to_ascii_lowercase().contains(term.as_str()) {
                        term_score += 1.0;
                    }
                    *bm25_scores.entry(idx).or_insert(0.0) += term_score;
                }
            }
        }

        let mut results: Vec<SemanticSearchResult> = Vec::new();
        for idx in 0..self.chunks.len() {
            if let Some(filter) = source_filter {
                if self.chunks[idx].source != filter {
                    continue;
                }
            }
            let bm25_raw = bm25_scores.get(&idx).copied().unwrap_or(0.0);
            let cos = cosine_similarity(&query_vec, &self.embeddings[idx]).max(0.0);

            if bm25_raw <= 0.0 && cos < PURE_SEMANTIC_COSINE_FLOOR {
                continue;
            }

            let bm25_norm = if bm25_raw > 0.0 {
                bm25_raw / (bm25_raw + 2.0)
            } else {
                0.0
            };
            let score = 0.55 * bm25_norm + 0.45 * cos;
            if score > 0.0 {
                results.push(SemanticSearchResult {
                    chunk: self.chunks[idx].clone(),
                    score,
                });
            }
        }

        results.sort_by(|a, b| {
            b.score
                .partial_cmp(&a.score)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.chunk.path.cmp(&b.chunk.path))
                .then_with(|| a.chunk.symbol.cmp(&b.chunk.symbol))
        });

        results.truncate(limit);
        Ok(results)
    }

    /// Atomically persists this semantic index to `path` with schema version `v1`.
    pub fn save_to_path(&self, path: &Path) -> anyhow::Result<()> {
        let chunks = self
            .chunks
            .iter()
            .zip(self.embeddings.iter())
            .map(|(chunk, emb)| PersistedSemanticChunk {
                path: chunk.path.clone(),
                symbol: chunk.symbol.clone(),
                doc: chunk.doc.clone(),
                source: chunk.source,
                embedding: emb.to_vec(),
            })
            .collect();

        let payload = PersistedSemanticIndex {
            schema_version: SEMANTIC_INDEX_SCHEMA_VERSION,
            embedding_dim: EMBED_DIM,
            source_hashes: self.source_hashes.clone(),
            source_stats: self.source_stats.clone(),
            chunks,
        };

        write_json_atomic(path, &payload).map_err(|e| anyhow!(e))
    }

    /// Loads a persisted semantic index from `path`.
    /// Returns `Ok(None)` when the file does not exist; rejects future schema versions.
    pub fn load_from_path(path: &Path) -> anyhow::Result<Option<Self>> {
        let Some(persisted) =
            read_json_if_exists::<PersistedSemanticIndex>(path).map_err(|e| anyhow!(e))?
        else {
            return Ok(None);
        };

        check_schema_version(path, persisted.schema_version, SEMANTIC_INDEX_SCHEMA_VERSION)
            .map_err(|e| anyhow!(e))?;

        let mut index = Self {
            chunks: Vec::with_capacity(persisted.chunks.len()),
            embeddings: Vec::with_capacity(persisted.chunks.len()),
            doc_term_freqs: Vec::with_capacity(persisted.chunks.len()),
            doc_lengths: Vec::with_capacity(persisted.chunks.len()),
            inverted_index: HashMap::new(),
            source_hashes: persisted.source_hashes,
            source_stats: persisted.source_stats,
        };

        let reuse_embeddings = persisted.embedding_dim == EMBED_DIM;
        for item in persisted.chunks {
            let chunk = SemanticChunk {
                path: item.path,
                symbol: item.symbol,
                doc: item.doc,
                source: item.source,
            };
            let embedding = if reuse_embeddings && item.embedding.len() == EMBED_DIM {
                let mut arr = [0.0f32; EMBED_DIM];
                arr.copy_from_slice(&item.embedding);
                arr
            } else {
                embed_chunk(&chunk)
            };
            index.push_chunk_with_embedding(chunk, embedding);
        }

        Ok(Some(index))
    }

    /// Returns index telemetry and chunk counts broken down by source.
    pub fn stats(&self) -> SemanticIndexStats {
        let mut code_chunks = 0usize;
        let mut nucleus_chunks = 0usize;
        for chunk in &self.chunks {
            match chunk.source {
                SemanticChunkSource::Code => code_chunks += 1,
                SemanticChunkSource::Nucleus => nucleus_chunks += 1,
            }
        }
        SemanticIndexStats {
            total_chunks: self.chunks.len(),
            code_chunks,
            nucleus_chunks,
            tracked_files: self.source_hashes.len(),
            embedding_dim: EMBED_DIM,
            schema_version: SEMANTIC_INDEX_SCHEMA_VERSION,
        }
    }

    /// Returns the total number of indexed chunks.
    pub fn len(&self) -> usize {
        self.chunks.len()
    }

    /// Returns true if the index contains no chunks.
    pub fn is_empty(&self) -> bool {
        self.chunks.is_empty()
    }

    fn push_chunk_with_embedding(&mut self, chunk: SemanticChunk, embedding: [f32; EMBED_DIM]) {
        let idx = self.chunks.len();
        let (tf_map, doc_len) = build_chunk_term_freqs(&chunk);
        for term in tf_map.keys() {
            self.inverted_index.entry(term.clone()).or_default().insert(idx);
        }
        self.chunks.push(chunk);
        self.embeddings.push(embedding);
        self.doc_term_freqs.push(tf_map);
        self.doc_lengths.push(doc_len);
    }

    fn rebuild_lexical_structures(&mut self) {
        self.doc_term_freqs.clear();
        self.doc_lengths.clear();
        self.inverted_index.clear();
        for (idx, chunk) in self.chunks.iter().enumerate() {
            let (tf_map, doc_len) = build_chunk_term_freqs(chunk);
            for term in tf_map.keys() {
                self.inverted_index.entry(term.clone()).or_default().insert(idx);
            }
            self.doc_term_freqs.push(tf_map);
            self.doc_lengths.push(doc_len);
        }
    }
}

/// Computes a deterministic 128-d L2-normalized dense embedding for arbitrary text.
///
/// Combines three signed feature-hashed views:
/// 1. Stemmed word tokens (lexical signal)
/// 2. Character trigrams on tokens >= 4 chars (morphological similarity)
/// 3. Hadron domain concept clusters (zero-overlap conceptual recall)
pub fn embed_text(text: &str) -> [f32; EMBED_DIM] {
    let mut vec = [0.0f32; EMBED_DIM];
    let tokens = tokenize_and_stem(text);
    if tokens.is_empty() {
        return vec;
    }

    let mut cluster_counts: HashMap<&'static str, u32> = HashMap::new();

    for token in &tokens {
        project_feature(&mut vec, "tok:", token, 1.0);

        // Character trigrams capture morphological stems (e.g. auth / authentication,
        // sandbox / sandboxing) while staying UTF-8 safe via char slices.
        let chars: Vec<char> = token.chars().collect();
        if chars.len() >= 4 {
            let mut tri = String::with_capacity(12);
            for window in chars.windows(3) {
                tri.clear();
                for &ch in window {
                    tri.push(ch);
                }
                project_feature(&mut vec, "tri:", &tri, 0.35);
            }
        }

        if let Some(cluster) = domain_concept_cluster(token) {
            *cluster_counts.entry(cluster).or_insert(0) += 1;
        }
    }

    // Project domain concept clusters with sublinear frequency weighting across two
    // independent hash coordinates so multi-sentence notes retain strong conceptual
    // cosine similarity without drowning out lexical/trigram specificity.
    for (cluster, count) in cluster_counts {
        let w = 1.25 * (count.min(6) as f32).sqrt();
        project_feature(&mut vec, "cls1:", cluster, w);
        project_feature(&mut vec, "cls2:", cluster, w);
    }

    l2_normalize(&mut vec);
    vec
}

/// Cosine similarity between two L2-normalized dense vectors in `[-1.0, 1.0]`.
/// Returns `0.0` if either vector is the zero vector.
pub fn cosine_similarity(a: &[f32; EMBED_DIM], b: &[f32; EMBED_DIM]) -> f32 {
    let mut dot = 0.0f32;
    let mut norm_a = 0.0f32;
    let mut norm_b = 0.0f32;
    for i in 0..EMBED_DIM {
        dot += a[i] * b[i];
        norm_a += a[i] * a[i];
        norm_b += b[i] * b[i];
    }
    if norm_a <= 1e-12 || norm_b <= 1e-12 {
        return 0.0;
    }
    (dot / (norm_a.sqrt() * norm_b.sqrt())).clamp(-1.0, 1.0)
}

fn embed_chunk(chunk: &SemanticChunk) -> [f32; EMBED_DIM] {
    // Weight symbol and path slightly higher by repeating symbol once in the combined view.
    let combined = format!("{} {} {} {}", chunk.path, chunk.symbol, chunk.symbol, chunk.doc);
    embed_text(&combined)
}

fn build_chunk_term_freqs(chunk: &SemanticChunk) -> (HashMap<String, u32>, u32) {
    let mut tf: HashMap<String, u32> = HashMap::new();
    let mut total = 0u32;
    for text in [&chunk.path, &chunk.symbol, &chunk.doc] {
        for term in tokenize_and_stem(text) {
            *tf.entry(term).or_insert(0) += 1;
            total += 1;
        }
    }
    (tf, total)
}

fn project_feature(vec: &mut [f32; EMBED_DIM], prefix: &str, feature: &str, weight: f32) {
    let h1 = fnv1a_64_pair(prefix.as_bytes(), feature.as_bytes());
    let h2 = fnv1a_64_pair(b"sign:", &h1.to_le_bytes());
    let bucket = (h1 as usize) % EMBED_DIM;
    let sign = if (h2 & 1) == 0 { 1.0f32 } else { -1.0f32 };
    vec[bucket] += sign * weight;
}

fn l2_normalize(vec: &mut [f32; EMBED_DIM]) {
    let norm_sq: f32 = vec.iter().map(|v| v * v).sum();
    if norm_sq <= 1e-12 {
        return;
    }
    let inv = 1.0 / norm_sq.sqrt();
    for v in vec.iter_mut() {
        *v *= inv;
    }
}

fn fnv1a_64(bytes: &[u8]) -> u64 {
    const OFFSET_BASIS: u64 = 0xcbf29ce484222325;
    const PRIME: u64 = 0x100000001b3;
    let mut hash = OFFSET_BASIS;
    for &b in bytes {
        hash ^= b as u64;
        hash = hash.wrapping_mul(PRIME);
    }
    hash
}

fn fnv1a_64_pair(a: &[u8], b: &[u8]) -> u64 {
    const OFFSET_BASIS: u64 = 0xcbf29ce484222325;
    const PRIME: u64 = 0x100000001b3;
    let mut hash = OFFSET_BASIS;
    for &byte in a.iter().chain(b.iter()) {
        hash ^= byte as u64;
        hash = hash.wrapping_mul(PRIME);
    }
    hash
}

fn tokenize_and_stem(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for raw in text.split(|c: char| !c.is_alphanumeric()) {
        if raw.len() < 2 {
            continue;
        }
        // Split camelCase segments so `LspDaemon` yields `lsp` and `daemon`.
        for part in split_camel_case(raw) {
            let lower = part.to_lowercase();
            if lower.len() < 2 || is_stopword(&lower) {
                continue;
            }
            let stemmed = stem_token(&lower);
            if stemmed.len() >= 2 && !is_stopword(&stemmed) {
                out.push(stemmed);
            }
        }
    }
    out
}

fn split_camel_case(token: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut start = 0usize;
    let mut prev_lower = false;
    for (idx, ch) in token.char_indices() {
        if idx > start && ch.is_uppercase() && prev_lower {
            parts.push(&token[start..idx]);
            start = idx;
        }
        prev_lower = ch.is_lowercase();
    }
    if start < token.len() {
        parts.push(&token[start..]);
    }
    parts
}

fn stem_token(token: &str) -> String {
    if !token.is_ascii() || token.len() <= 4 {
        return token.to_string();
    }
    if let Some(stem) = token.strip_suffix("ies") {
        if stem.len() >= 3 {
            return format!("{stem}y");
        }
    }
    for suffix in ["ation", "ment", "ing", "ed", "es"] {
        if let Some(stem) = token.strip_suffix(suffix) {
            if stem.len() >= 4 {
                return stem.to_string();
            }
        }
    }
    if let Some(stem) = token.strip_suffix('s') {
        if stem.len() >= 4 && !stem.ends_with('s') {
            return stem.to_string();
        }
    }
    token.to_string()
}

fn is_stopword(word: &str) -> bool {
    matches!(
        word,
        "the"
            | "and"
            | "for"
            | "with"
            | "this"
            | "that"
            | "from"
            | "into"
            | "your"
            | "our"
            | "are"
            | "not"
            | "but"
            | "can"
            | "all"
            | "you"
            | "have"
            | "has"
            | "was"
            | "were"
            | "will"
            | "what"
            | "when"
            | "where"
            | "how"
            | "why"
            | "who"
            | "over"
            | "more"
            | "then"
            | "them"
            | "about"
            | "also"
            | "only"
    )
}

/// Maps stemmed domain tokens into canonical Hadron concept clusters so
/// semantically related queries retrieve relevant chunks even with zero
/// exact lexical overlap.
fn domain_concept_cluster(stemmed: &str) -> Option<&'static str> {
    match stemmed {
        "worktree" | "workspace" | "checkout" | "isolat" | "isolation" | "branch" | "tree" => {
            Some("worktree_isolation")
        }
        "compil" | "compile" | "build" | "cargo" | "rlib" | "target" | "artifact" => {
            Some("build_pipeline")
        }
        "daemon" | "gluon" | "process" | "lock" | "ipc" | "rpc" | "ndjson" | "acp" | "protocol"
        | "wire" | "socket" => Some("daemon_ipc"),
        "gui" | "chamber" | "gpui" | "render" | "viewport" | "scroll" | "canvas" | "theme"
        | "font" | "emoji" | "widget" | "layout" => Some("chamber_gui"),
        "gate" | "test" | "rebas" | "rebase" | "merg" | "merge" | "land" | "cherry" | "diff"
        | "audit" => Some("merge_gate"),
        "memory" | "nucleu" | "nucleus" | "lesson" | "note" | "index" | "invariant"
        | "postmortem" => Some("nucleus_memory"),
        "updat" | "update" | "releas" | "release" | "poll" | "tag" | "checksum" | "sha256"
        | "installer" | "restart" | "version" => Some("self_update"),
        "wsl" | "wslg" | "unc" | "9p" | "bwrap" | "sandbox" | "jail" | "mount" | "window"
        | "ntfs" => Some("wsl_sandbox"),
        "prompt" | "skill" | "broadcast" | "fanin" | "orchestrator" | "worker" | "mention"
        | "rout" | "routing" | "context" | "token" | "cach" | "cache" | "quota" | "spend"
        | "rotat" | "rotation" => Some("prompt_routing"),
        "lsp" | "ast" | "symbol" | "referenc" | "reference" | "definit" | "definition"
        | "hierarchy" | "outlin" | "outline" | "analyzer" | "semantic" | "vector"
        | "embed" => Some("code_intel"),
        "auth" | "authent" | "credential" | "secret" | "permission" | "permiss" | "bypass"
        | "security" => Some("security_auth"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semantic_graph_indexes_and_queries_code_chunks() {
        let mut index = SemanticGraphIndex::new_in_memory();
        index
            .index_chunk(
                "crates/hadron-gluon/src/merge.rs",
                "fn merge_gate()",
                "Merge runner gate logic and test suite execution",
            )
            .unwrap();
        index
            .index_chunk(
                "crates/hadron-chamber/src/app/render/chat.rs",
                "fn render_chat()",
                "Chat viewport and GPUI rendering widgets",
            )
            .unwrap();

        let hits = index.search("gate test runner", 1).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].chunk.path, "crates/hadron-gluon/src/merge.rs");
        assert!(hits[0].score > 0.0);
    }

    #[test]
    fn empty_query_returns_empty() {
        let mut index = SemanticGraphIndex::new_in_memory();
        index.index_chunk("test.rs", "fn foo()", "doc").unwrap();
        let hits = index.search("", 5).unwrap();
        assert!(hits.is_empty());
    }

    #[test]
    fn dense_embedding_is_unit_normalized_and_deterministic() {
        let v1 = embed_text("merge gate rebase verification");
        let v2 = embed_text("merge gate rebase verification");
        assert_eq!(v1, v2);
        let norm = v1.iter().map(|x| x * x).sum::<f32>().sqrt();
        assert!((norm - 1.0).abs() < 1e-5, "expected unit norm, got {norm}");
        assert!((cosine_similarity(&v1, &v2) - 1.0).abs() < 1e-5);
    }

    #[test]
    fn conceptual_query_retrieves_zero_overlap_chunk() {
        let mut index = SemanticGraphIndex::new_in_memory();
        index
            .index_chunk_with_source(
                "nucleus:self-update",
                "Release installer sha256 verification",
                "Verify tag checksum before restarting binary",
                SemanticChunkSource::Nucleus,
            )
            .unwrap();
        index
            .index_chunk_with_source(
                "crates/hadron-chamber/src/app/render/chat.rs",
                "fn render_chat()",
                "GPUI scroll viewport layout and emoji font",
                SemanticChunkSource::Code,
            )
            .unwrap();

        // Zero exact words overlap with "Release installer sha256 verification / Verify tag checksum before restarting binary"
        let hits = index.search("periodic update polling version", 1).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].chunk.path, "nucleus:self-update");
        assert_eq!(hits[0].chunk.source, SemanticChunkSource::Nucleus);
    }

    #[test]
    fn persistence_round_trip_and_incremental_replace_work() {
        let dir = tempfile::tempdir().unwrap();
        let cache_path = dir.path().join("semantic_index.json");

        let mut index = SemanticGraphIndex::new_in_memory();
        let h1 = SemanticGraphIndex::content_hash(b"v1");
        index.replace_path_chunks(
            "src/a.rs",
            h1,
            SemanticChunkSource::Code,
            vec![("fn alpha".into(), "handles daemon rpc socket".into())],
        );
        index.replace_path_chunks(
            "nucleus:tip",
            SemanticGraphIndex::content_hash(b"n1"),
            SemanticChunkSource::Nucleus,
            vec![("WSL bwrap".into(), "jail sandbox mount".into())],
        );
        index.save_to_path(&cache_path).unwrap();

        let mut loaded = SemanticGraphIndex::load_from_path(&cache_path)
            .unwrap()
            .expect("saved index must load");
        assert!(loaded.is_source_current("src/a.rs", h1));
        assert_eq!(loaded.stats().code_chunks, 1);
        assert_eq!(loaded.stats().nucleus_chunks, 1);
        assert_eq!(loaded.stats().schema_version, SEMANTIC_INDEX_SCHEMA_VERSION);

        // Incremental update replaces old chunks for src/a.rs without duplicating.
        let h2 = SemanticGraphIndex::content_hash(b"v2");
        loaded.replace_path_chunks(
            "src/a.rs",
            h2,
            SemanticChunkSource::Code,
            vec![("fn beta".into(), "new gpui viewport canvas".into())],
        );
        assert_eq!(loaded.stats().code_chunks, 1);
        let hits = loaded.search_filtered("gpui viewport", 5, Some(SemanticChunkSource::Code)).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].chunk.symbol, "fn beta");

        // Retaining only nucleus path prunes removed code file and its cached stat.
        loaded.set_source_stat("src/a.rs", 1_700_000_000, 128);
        assert!(loaded.is_source_stat_current("src/a.rs", 1_700_000_000, 128));
        assert!(!loaded.is_source_stat_current("src/a.rs", 1_700_000_001, 128));
        assert!(!loaded.is_source_stat_current("src/a.rs", 1_700_000_000, 256));
        let live: HashSet<String> = ["nucleus:tip".to_string()].into_iter().collect();
        assert!(loaded.retain_paths(&live));
        assert!(!loaded.is_source_stat_current("src/a.rs", 1_700_000_000, 128));
        assert_eq!(loaded.stats().code_chunks, 0);
        assert_eq!(loaded.stats().nucleus_chunks, 1);
    }

    #[test]
    fn load_rejects_future_schema_version() {
        let dir = tempfile::tempdir().unwrap();
        let cache_path = dir.path().join("future_semantic.json");
        std::fs::write(
            &cache_path,
            r#"{"schema_version": 99, "embedding_dim": 128, "source_hashes": {}, "chunks": []}"#,
        )
        .unwrap();
        let err = SemanticGraphIndex::load_from_path(&cache_path).unwrap_err();
        assert!(err.to_string().contains("schema_version 99"));
    }
}
