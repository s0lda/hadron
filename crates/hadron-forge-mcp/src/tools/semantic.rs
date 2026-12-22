//! The **semantic** search tools: persistent hybrid BM25 + dense vector search
//! over workspace source AST symbols and nucleus memory notes.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use hadron_forge::ast_symbols::extract_source_symbols;
use hadron_forge::lang::{lang_for_path, Lang};
use hadron_lattice::semantic::{SemanticChunkSource, SemanticGraphIndex};
use rmcp::handler::server::wrapper::{Json, Parameters};
use rmcp::schemars::JsonSchema;
use rmcp::{tool, tool_router};
use serde::Deserialize;

use super::{ForgeMcpServer, ToolResponse};

const MAX_WALK_DEPTH: usize = 8;
const MAX_INDEXED_FILES: usize = 2000;
const MAX_DISCOVERED_FILES: usize = 20_000;
const MAX_FILE_BYTES: u64 = 128 * 1024;
const MAX_SYMBOLS_PER_FILE: usize = 40;
const FALLBACK_DOC_CHARS: usize = 1000;

#[derive(Debug, Deserialize, JsonSchema)]
pub struct SemanticSearchArgs {
    pub query: String,
    #[serde(default = "default_limit")]
    pub limit: usize,
    /// Optional source filter: `"all"` (default), `"code"`, or `"nucleus"`.
    #[serde(default)]
    pub source: Option<String>,
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct SemanticIndexStatusArgs {}

fn default_limit() -> usize {
    5
}

/// Resolves the persistent semantic cache path for a workspace's `.hadron/` directory.
///
/// On Windows WSL 9P UNC paths (`\\wsl.localhost\...` / `\\wsl$\...`), routes the
/// cache to host-local `~/.hadron/ledgers/` to avoid 9P locking and metadata stalls.
pub(crate) fn resolve_semantic_cache_path(hadron_dir: &Path) -> PathBuf {
    if hadron_lattice::wsl::is_wsl_unc_path(hadron_dir) {
        let hash = SemanticGraphIndex::content_hash(hadron_dir.to_string_lossy().as_bytes());
        let base = hadron_lattice::user_hadron_dir()
            .unwrap_or_else(|| std::env::temp_dir().join(".hadron"));
        return base
            .join("ledgers")
            .join(format!("semantic-{hash:016x}.json"));
    }
    hadron_dir.join("cache").join("semantic_index.json")
}

fn should_skip_dir(name: &str) -> bool {
    matches!(
        name,
        ".git" | ".hadron" | "target" | "node_modules" | "dist" | "build" | "vendor" | ".venv"
    ) || name.starts_with('.')
}

fn is_indexable_doc(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|ext| matches!(ext.to_ascii_lowercase().as_str(), "md" | "txt" | "toml"))
        .unwrap_or(false)
}

#[derive(Debug, Clone)]
struct WorkspaceFileCandidate {
    abs_path: PathBuf,
    rel_key: String,
    tier: u8,
    mtime_secs: u64,
    len: u64,
}

fn is_test_path(rel_key: &str) -> bool {
    let lower = rel_key.to_ascii_lowercase();
    let mut parts = lower.split('/').peekable();
    while let Some(seg) = parts.next() {
        let is_file = parts.peek().is_none();
        if !is_file
            && matches!(
                seg,
                "tests" | "test" | "__tests__" | "spec" | "specs" | "benches" | "examples" | "fixtures"
            )
        {
            return true;
        }
        if is_file
            && (seg == "tests.rs"
                || seg.starts_with("test_")
                || seg.contains("_test.")
                || seg.contains("_tests.")
                || seg.contains(".test.")
                || seg.contains(".spec."))
        {
            return true;
        }
    }
    false
}

fn file_priority_tier(rel_key: &str, is_code: bool) -> u8 {
    if !is_code {
        2
    } else if is_test_path(rel_key) {
        1
    } else {
        0
    }
}

fn collect_workspace_files(root: &Path) -> Vec<WorkspaceFileCandidate> {
    let mut candidates = Vec::new();
    let mut stack: Vec<(PathBuf, usize)> = vec![(root.to_path_buf(), 0)];

    while let Some((dir, depth)) = stack.pop() {
        if candidates.len() >= MAX_DISCOVERED_FILES {
            break;
        }
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut children: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
        children.sort();
        for path in children {
            if candidates.len() >= MAX_DISCOVERED_FILES {
                break;
            }
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            let Ok(meta) = std::fs::symlink_metadata(&path) else {
                continue;
            };
            if meta.file_type().is_symlink() {
                continue;
            }
            if meta.is_dir() {
                if depth < MAX_WALK_DEPTH && !should_skip_dir(name) {
                    stack.push((path, depth + 1));
                }
            } else if meta.is_file() && meta.len() <= MAX_FILE_BYTES {
                let Ok(rel) = path.strip_prefix(root) else {
                    continue;
                };
                let rel_key = rel.to_string_lossy().replace('\\', "/");
                let is_code = lang_for_path(&rel_key) != Lang::Opaque;
                if is_code || is_indexable_doc(&path) {
                    let mtime_secs = meta
                        .modified()
                        .ok()
                        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                        .map(|d| d.as_secs())
                        .unwrap_or(0);
                    let tier = file_priority_tier(&rel_key, is_code);
                    candidates.push(WorkspaceFileCandidate {
                        abs_path: path,
                        rel_key,
                        tier,
                        mtime_secs,
                        len: meta.len(),
                    });
                }
            }
        }
    }

    candidates.sort_by(|a, b| a.tier.cmp(&b.tier).then_with(|| a.rel_key.cmp(&b.rel_key)));
    candidates.truncate(MAX_INDEXED_FILES);
    candidates
}

fn context_snippet(lines: &[&str], one_based_line: usize) -> String {
    if lines.is_empty() {
        return String::new();
    }
    let idx = one_based_line.saturating_sub(1).min(lines.len() - 1);
    let start = idx.saturating_sub(1);
    let end = (idx + 4).min(lines.len());
    lines[start..end].join("\n")
}

/// Hard cap on a single workspace file indexed into the semantic graph (`16 MiB`).
const MAX_SEMANTIC_FILE_BYTES: usize = 16 * 1024 * 1024;

fn read_semantic_source_bytes(path: &Path, max_bytes: usize) -> Option<Vec<u8>> {
    hadron_lattice::json_store::read_bounded_bytes(path, max_bytes).ok()
}

fn char_prefix(text: &str, max_chars: usize) -> String {
    text.chars().take(max_chars).collect()
}

fn parse_source_filter(raw: Option<&str>) -> Result<Option<SemanticChunkSource>, String> {
    match raw.map(str::trim).filter(|s| !s.is_empty()) {
        None | Some("all") => Ok(None),
        Some("code") => Ok(Some(SemanticChunkSource::Code)),
        Some("nucleus") => Ok(Some(SemanticChunkSource::Nucleus)),
        Some(other) => Err(format!(
            "invalid source filter '{other}': expected 'all', 'code', or 'nucleus'"
        )),
    }
}

impl ForgeMcpServer {
    fn sync_semantic_index(&self) -> (SemanticGraphIndex, PathBuf, usize) {
        let cache_path = resolve_semantic_cache_path(&self.hadron_dir());
        let mut index = SemanticGraphIndex::load_from_path(&cache_path)
            .ok()
            .flatten()
            .unwrap_or_else(SemanticGraphIndex::new_in_memory);

        let mut live_paths: HashSet<String> = HashSet::new();
        let mut updated_sources = 0usize;

        // 1. Sync nucleus notes
        if let Ok(injector) =
            hadron_lattice::DynamicNucleusInjector::load_from_dir(self.nucleus_root.path())
        {
            for note in injector.notes() {
                let key = format!("nucleus:{}", note.slug);
                live_paths.insert(key.clone());
                let payload = format!("{}\n{}", note.description, note.content);
                let hash = SemanticGraphIndex::content_hash(payload.as_bytes());
                if !index.is_source_current(&key, hash) {
                    index.replace_path_chunks(
                        &key,
                        hash,
                        SemanticChunkSource::Nucleus,
                        vec![(note.description.clone(), note.content.clone())],
                    );
                    updated_sources += 1;
                }
            }
        }

        // 2. Sync workspace source files & docs
        let root_path = self.root.path();
        let mut updated_meta = false;
        for candidate in collect_workspace_files(root_path) {
            let rel_key = candidate.rel_key;
            live_paths.insert(rel_key.clone());

            if index.is_source_stat_current(&rel_key, candidate.mtime_secs, candidate.len) {
                continue;
            }

            let Some(bytes) =
                read_semantic_source_bytes(&candidate.abs_path, MAX_SEMANTIC_FILE_BYTES)
            else {
                continue;
            };
            let Ok(text) = std::str::from_utf8(&bytes) else {
                continue;
            };
            let hash = SemanticGraphIndex::content_hash(&bytes);
            if index.is_source_current(&rel_key, hash) {
                if candidate.mtime_secs > 0 {
                    index.set_source_stat(&rel_key, candidate.mtime_secs, candidate.len);
                    updated_meta = true;
                }
                continue;
            }

            let lang = lang_for_path(&rel_key);
            let mut items: Vec<(String, String)> = Vec::new();
            if lang != Lang::Opaque {
                let symbols = extract_source_symbols(lang, &rel_key, text);
                if !symbols.is_empty() {
                    let lines: Vec<&str> = text.lines().collect();
                    for sym in symbols.into_iter().take(MAX_SYMBOLS_PER_FILE) {
                        let label = format!("{} {} (L{})", sym.kind, sym.name, sym.line);
                        let snippet = context_snippet(&lines, sym.line);
                        items.push((label, snippet));
                    }
                }
            }
            if items.is_empty() {
                items.push((rel_key.clone(), char_prefix(text, FALLBACK_DOC_CHARS)));
            }

            index.replace_path_chunks(&rel_key, hash, SemanticChunkSource::Code, items);
            index.set_source_stat(&rel_key, candidate.mtime_secs, candidate.len);
            updated_sources += 1;
        }

        let pruned = index.retain_paths(&live_paths);
        if updated_sources > 0 || updated_meta || pruned || !cache_path.exists() {
            if let Err(e) = index.save_to_path(&cache_path) {
                eprintln!(
                    "[forge] failed to persist semantic index to {}: {e}",
                    cache_path.display()
                );
            }
        }

        (index, cache_path, updated_sources)
    }
}

#[tool_router(router = semantic_router, vis = "pub(super)")]
impl ForgeMcpServer {
    #[tool(
        name = "hadron_forge_semantic_search",
        description = "Perform persistent local hybrid BM25 + vector semantic search over workspace code symbols and nucleus notes"
    )]
    pub async fn semantic_search(
        &self,
        Parameters(args): Parameters<SemanticSearchArgs>,
    ) -> Json<ToolResponse> {
        let source_filter = match parse_source_filter(args.source.as_deref()) {
            Ok(f) => f,
            Err(msg) => return Json(ToolResponse::error(msg)),
        };

        let server = self.clone();
        let query = args.query;
        let limit = args.limit;
        let search_res = match tokio::task::spawn_blocking(move || {
            let (index, _, _) = server.sync_semantic_index();
            index.search_filtered(&query, limit, source_filter)
        })
        .await
        {
            Ok(res) => res,
            Err(e) => return Json(ToolResponse::error(format!("semantic search task failed: {e}"))),
        };
        match search_res {
            Ok(results) => {
                if results.is_empty() {
                    return Json(ToolResponse::success(Some(
                        "No semantic matches found.".to_string(),
                    )));
                }
                let mut out = String::new();
                for r in results {
                    let tag = match r.chunk.source {
                        SemanticChunkSource::Code => "code",
                        SemanticChunkSource::Nucleus => "nucleus",
                    };
                    let preview: String = r
                        .chunk
                        .doc
                        .lines()
                        .map(str::trim)
                        .filter(|l| !l.is_empty())
                        .take(2)
                        .collect::<Vec<_>>()
                        .join(" ");
                    let preview_short = char_prefix(&preview, 180);
                    out.push_str(&format!(
                        "- [{tag}] {} — {} (score: {:.3})\n  {}\n\n",
                        r.chunk.path, r.chunk.symbol, r.score, preview_short
                    ));
                }
                Json(ToolResponse::success(Some(out)))
            }
            Err(e) => Json(ToolResponse::error(e.to_string())),
        }
    }

    #[tool(
        name = "hadron_forge_semantic_index_status",
        description = "Inspect persistent semantic index health, chunk counts (code vs nucleus), embedding dimension, and cache path"
    )]
    pub async fn semantic_index_status(
        &self,
        Parameters(_args): Parameters<SemanticIndexStatusArgs>,
    ) -> Json<ToolResponse> {
        let server = self.clone();
        let (index, cache_path, updated_sources) =
            match tokio::task::spawn_blocking(move || server.sync_semantic_index()).await {
                Ok(res) => res,
                Err(e) => {
                    return Json(ToolResponse::error(format!(
                        "semantic index status task failed: {e}"
                    )))
                }
            };
        let stats = index.stats();
        let payload = serde_json::json!({
            "schema_version": stats.schema_version,
            "embedding_dim": stats.embedding_dim,
            "total_chunks": stats.total_chunks,
            "code_chunks": stats.code_chunks,
            "nucleus_chunks": stats.nucleus_chunks,
            "tracked_files": stats.tracked_files,
            "updated_sources": updated_sources,
            "cache_path": cache_path.display().to_string(),
        });
        Json(ToolResponse::success(Some(
            serde_json::to_string_pretty(&payload).unwrap_or_else(|_| payload.to_string()),
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn semantic_tool_executes_query() {
        let worktree_dir = tempfile::tempdir().unwrap();
        let nucleus_dir = tempfile::tempdir().unwrap();
        let server = ForgeMcpServer::with_nucleus(worktree_dir.path(), nucleus_dir.path());

        let res = server
            .semantic_search(Parameters(SemanticSearchArgs {
                query: "merge gate".into(),
                limit: 5,
                source: None,
            }))
            .await;
        assert!(res.0.ok);
    }

    #[tokio::test]
    async fn semantic_tool_indexes_code_and_nucleus_and_persists_cache() {
        let root_dir = tempfile::tempdir().unwrap();
        let hadron_dir = root_dir.path().join(".hadron");
        let nucleus_dir = hadron_dir.join("nucleus");
        let notes_dir = nucleus_dir.join("notes");
        std::fs::create_dir_all(&notes_dir).unwrap();
        std::fs::create_dir_all(root_dir.path().join("src")).unwrap();

        std::fs::write(
            root_dir.path().join("src").join("updater.rs"),
            "pub fn poll_for_updates() {\n    // periodic 15 minute release check\n}\n",
        )
        .unwrap();
        std::fs::write(
            notes_dir.join("wsl-bwrap.md"),
            "---\nname: wsl-bwrap\ndescription: Sandbox jailing under WSL2\n---\nMount /run and /mnt/wsl before /etc.",
        )
        .unwrap();

        let server = ForgeMcpServer::with_nucleus(root_dir.path(), &nucleus_dir);

        // First status call builds and persists the index.
        let status1 = server
            .semantic_index_status(Parameters(SemanticIndexStatusArgs {}))
            .await;
        assert!(status1.0.ok);
        let parsed1: serde_json::Value =
            serde_json::from_str(status1.0.blocks.as_deref().unwrap()).unwrap();
        assert_eq!(parsed1["embedding_dim"], 128);
        assert_eq!(parsed1["schema_version"], 1);
        assert!(parsed1["code_chunks"].as_u64().unwrap() >= 1);
        assert_eq!(parsed1["nucleus_chunks"], 1);
        assert!(parsed1["updated_sources"].as_u64().unwrap() >= 2);

        // Cache file exists on disk under `.hadron/cache/semantic_index.json`.
        let cache_file = hadron_dir.join("cache").join("semantic_index.json");
        assert!(cache_file.exists(), "semantic cache must persist to disk");

        // Second status call hits incremental cache with zero re-indexed sources.
        let status2 = server
            .semantic_index_status(Parameters(SemanticIndexStatusArgs {}))
            .await;
        let parsed2: serde_json::Value =
            serde_json::from_str(status2.0.blocks.as_deref().unwrap()).unwrap();
        assert_eq!(parsed2["updated_sources"], 0);

        // Code search finds Rust AST symbol.
        let code_res = server
            .semantic_search(Parameters(SemanticSearchArgs {
                query: "periodic release check".into(),
                limit: 5,
                source: Some("code".into()),
            }))
            .await;
        assert!(code_res.0.ok);
        let code_out = code_res.0.blocks.unwrap();
        assert!(
            code_out.contains("poll_for_updates"),
            "expected AST symbol hit, got: {code_out}"
        );

        // Nucleus search finds note.
        let note_res = server
            .semantic_search(Parameters(SemanticSearchArgs {
                query: "sandbox jail wsl".into(),
                limit: 5,
                source: Some("nucleus".into()),
            }))
            .await;
        assert!(note_res.0.ok);
        let note_out = note_res.0.blocks.unwrap();
        assert!(
            note_out.contains("nucleus:wsl-bwrap"),
            "expected nucleus note hit, got: {note_out}"
        );
    }

    #[test]
    fn wsl_unc_cache_path_routes_to_host_ledgers() {
        let wsl_hadron = Path::new(r"\\wsl.localhost\Ubuntu\home\jake\dev\hadron\.hadron");
        let resolved = resolve_semantic_cache_path(wsl_hadron);
        assert!(
            resolved.to_string_lossy().contains("ledgers"),
            "expected host ledgers path, got {}",
            resolved.display()
        );
        assert!(
            !hadron_lattice::wsl::is_wsl_unc_path(&resolved),
            "resolved cache path must not remain on WSL UNC"
        );
    }

    #[test]
    fn collect_workspace_files_prioritizes_source_before_tests_and_docs() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("docs")).unwrap();
        std::fs::create_dir_all(root.join("tests")).unwrap();
        std::fs::create_dir_all(root.join("src")).unwrap();

        std::fs::write(root.join("docs").join("aaa.md"), "# doc").unwrap();
        std::fs::write(root.join("tests").join("bbb.rs"), "fn test_b() {}").unwrap();
        std::fs::write(root.join("src").join("zzz.rs"), "pub fn prod() {}").unwrap();
        std::fs::write(root.join("src").join("zzz_test.rs"), "fn unit() {}").unwrap();

        let collected = collect_workspace_files(root);
        let keys: Vec<&str> = collected.iter().map(|c| c.rel_key.as_str()).collect();
        assert_eq!(
            keys,
            vec!["src/zzz.rs", "src/zzz_test.rs", "tests/bbb.rs", "docs/aaa.md"]
        );
    }

    #[tokio::test]
    async fn mtime_and_len_skip_avoids_reindexing_unchanged_and_detects_edits() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let nucleus = root.join(".hadron/nucleus");
        std::fs::create_dir_all(&nucleus).unwrap();
        std::fs::create_dir_all(root.join("src")).unwrap();

        let src_file = root.join("src").join("lib.rs");
        std::fs::write(&src_file, "pub fn initial_alpha() {}\n").unwrap();

        let server = ForgeMcpServer::with_nucleus(root, &nucleus);
        let s1 = server
            .semantic_index_status(Parameters(SemanticIndexStatusArgs {}))
            .await;
        let p1: serde_json::Value = serde_json::from_str(s1.0.blocks.as_deref().unwrap()).unwrap();
        assert_eq!(p1["updated_sources"], 1);

        // Unchanged file with same (mtime_secs, len) triggers zero updates and loads cached stat.
        let s2 = server
            .semantic_index_status(Parameters(SemanticIndexStatusArgs {}))
            .await;
        let p2: serde_json::Value = serde_json::from_str(s2.0.blocks.as_deref().unwrap()).unwrap();
        assert_eq!(p2["updated_sources"], 0);

        // Editing the file changes len (and/or mtime), triggering incremental re-index.
        std::fs::write(&src_file, "pub fn initial_alpha() {}\npub fn added_beta_fn() {}\n").unwrap();
        let s3 = server
            .semantic_index_status(Parameters(SemanticIndexStatusArgs {}))
            .await;
        let p3: serde_json::Value = serde_json::from_str(s3.0.blocks.as_deref().unwrap()).unwrap();
        assert_eq!(p3["updated_sources"], 1);
    }

    #[test]
    fn read_semantic_source_bytes_skips_oversized_files() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("big.rs");
        std::fs::write(&file, b"0123456789").unwrap();

        assert_eq!(
            read_semantic_source_bytes(&file, 10).as_deref(),
            Some(b"0123456789".as_slice())
        );
        assert!(read_semantic_source_bytes(&file, 9).is_none());
    }
}
