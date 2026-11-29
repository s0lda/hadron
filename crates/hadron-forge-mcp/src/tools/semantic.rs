//! The **semantic** search tools: persistent hybrid BM25 + dense vector search
//! over workspace source AST symbols and nucleus memory notes.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use hadron_forge::ast_symbols::extract_source_symbols;
use hadron_forge::lang::{lang_for_path, Lang};
use hadron_lattice::semantic::{SemanticChunkSource, SemanticGraphIndex};
use rmcp::handler::server::wrapper::{Json, Parameters};
use rmcp::schemars::JsonSchema;
use rmcp::{tool, tool_router};
use serde::Deserialize;

use super::{ForgeMcpServer, ToolResponse};

const MAX_WALK_DEPTH: usize = 8;
const MAX_INDEXED_FILES: usize = 400;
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
        let base = std::env::var_os("USERPROFILE")
            .or_else(|| std::env::var_os("HOME"))
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        return base
            .join(".hadron")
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

fn collect_workspace_files(root: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let mut stack: Vec<(PathBuf, usize)> = vec![(root.to_path_buf(), 0)];

    while let Some((dir, depth)) = stack.pop() {
        if files.len() >= MAX_INDEXED_FILES {
            break;
        }
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut children: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
        children.sort();
        for path in children {
            if files.len() >= MAX_INDEXED_FILES {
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
                let path_str = path.to_string_lossy();
                if lang_for_path(&path_str) != Lang::Opaque || is_indexable_doc(&path) {
                    files.push(path);
                }
            }
        }
    }
    files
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
        for abs_path in collect_workspace_files(root_path) {
            let Ok(rel) = abs_path.strip_prefix(root_path) else {
                continue;
            };
            let rel_key = rel.to_string_lossy().replace('\\', "/");
            let Ok(bytes) = std::fs::read(&abs_path) else {
                continue;
            };
            let Ok(text) = std::str::from_utf8(&bytes) else {
                continue;
            };
            live_paths.insert(rel_key.clone());
            let hash = SemanticGraphIndex::content_hash(&bytes);
            if index.is_source_current(&rel_key, hash) {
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
            updated_sources += 1;
        }

        let pruned = index.retain_paths(&live_paths);
        if updated_sources > 0 || pruned || !cache_path.exists() {
            let _ = index.save_to_path(&cache_path);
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

        let (index, _, _) = self.sync_semantic_index();
        match index.search_filtered(&args.query, args.limit, source_filter) {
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
        let (index, cache_path, updated_sources) = self.sync_semantic_index();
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
}
