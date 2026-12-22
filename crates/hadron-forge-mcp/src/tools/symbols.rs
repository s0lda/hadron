//! The **symbols** family: code intelligence, caller detection, and type hierarchy across 12+ languages.
//!
//! Operationalizes Standard Model Rule 1 ("Find its caller") using Tier 1 Tree-Sitter AST inspection
//! with zero external setup, plus Tier 2 LSP integration when available.

use super::{ForgeMcpServer, ToolResponse};
use hadron_forge::ast_symbols::{
    extract_file_symbols, find_symbol_callers, find_symbol_definitions, identifier_at,
    query_type_hierarchy,
};
use hadron_forge::file::{resolve_jailed_path, Root};
use rmcp::handler::server::wrapper::{Json, Parameters};
use rmcp::schemars::JsonSchema;
use rmcp::{tool, tool_router};
use serde::Deserialize;

#[derive(Debug, Deserialize, JsonSchema)]
pub struct SymbolFindCallersArgs {
    /// The exact identifier / symbol name to search for across the workspace.
    pub symbol_name: String,
    /// Optional relative path to a file defining or referencing the symbol (enables Tier-2 LSP lookup).
    #[serde(default)]
    pub path: Option<String>,
    /// Optional 1-indexed line number for direct Tier-2 LSP lookup.
    #[serde(default)]
    pub line: Option<usize>,
    /// Optional 1-indexed column number for direct Tier-2 LSP lookup.
    #[serde(default)]
    pub col: Option<usize>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct SymbolReferencesArgs {
    /// Relative path to the source file within the worktree.
    pub path: String,
    /// 1-indexed line number.
    pub line: usize,
    /// 1-indexed column number.
    pub col: usize,
    /// Whether to include the symbol declaration in returned references (defaults to true).
    #[serde(default)]
    pub include_declaration: Option<bool>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct SymbolDocumentOutlineArgs {
    /// Relative path to the source file within the worktree.
    pub path: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct SymbolDefinitionArgs {
    /// Relative path to the source file.
    pub path: String,
    /// 1-indexed line number.
    pub line: usize,
    /// 1-indexed column number.
    pub col: usize,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct SymbolHierarchyArgs {
    /// Name of the struct, enum, trait, or class to inspect across the workspace.
    pub type_name: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct LspQueryArgs {
    /// Symbol name or keyword to query across the codebase
    pub query: String,
    /// Query kind: "callers", "incoming_calls", "references", "hierarchy", or "outline" (defaults to "callers")
    #[serde(default)]
    pub kind: Option<String>,
    /// Optional file path (used for outline, references, and scoped caller queries)
    #[serde(default)]
    pub path: Option<String>,
    /// Optional 1-indexed line number (used for references or incoming_calls)
    #[serde(default)]
    pub line: Option<usize>,
    /// Optional 1-indexed column number (used for references or incoming_calls)
    #[serde(default)]
    pub col: Option<usize>,
    /// Whether to include declarations in references queries (defaults to true)
    #[serde(default)]
    pub include_declaration: Option<bool>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct AstSliceArgs {
    /// File path to slice
    pub path: String,
    /// Target symbols to extract (functions, structs, enums)
    pub target_symbols: Vec<String>,
}

/// Hard cap on workspace source files read by MCP symbol tools (`16 MiB`).
const MAX_MCP_FILE_BYTES: usize = 16 * 1024 * 1024;

fn read_source_bounded(path: &std::path::Path, max_bytes: usize) -> Result<String, String> {
    hadron_lattice::json_store::read_bounded_utf8(path, max_bytes)
        .map_err(|e| e.into_io_error().to_string())
}

async fn read_source_bounded_async(
    path: std::path::PathBuf,
    display_path: &str,
) -> Result<String, String> {
    tokio::task::spawn_blocking(move || read_source_bounded(&path, MAX_MCP_FILE_BYTES))
        .await
        .map_err(|e| format!("Failed to join read task for {display_path}: {e}"))?
        .map_err(|e| format!("Failed to read {display_path}: {e}"))
}

/// Find the 1-indexed column of whole-word `symbol` on 1-indexed `line` in `rel_path`.
fn find_identifier_col_on_line(root: &Root, rel_path: &str, line: usize, symbol: &str) -> Option<usize> {
    if symbol.is_empty() || line == 0 {
        return None;
    }
    let abs = resolve_jailed_path(root, rel_path).ok()?;
    let source = read_source_bounded(&abs, MAX_MCP_FILE_BYTES).ok()?;
    let line_text = source.lines().nth(line - 1)?;
    let is_ident = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
    let bytes = line_text.as_bytes();
    let mut offset = 0usize;
    while let Some(pos) = line_text[offset..].find(symbol) {
        let abs_pos = offset + pos;
        let left_ok = abs_pos == 0 || !is_ident(bytes[abs_pos - 1]);
        let right_idx = abs_pos + symbol.len();
        let right_ok = right_idx >= bytes.len() || !is_ident(bytes[right_idx]);
        if left_ok && right_ok {
            let col = line_text[..abs_pos].chars().count() + 1;
            return Some(col);
        }
        offset = abs_pos + symbol.len().max(1);
    }
    None
}

async fn resolve_symbol_lsp_position(
    root: &Root,
    symbol_name: &str,
    path: Option<&str>,
    line: Option<usize>,
    col: Option<usize>,
) -> Option<(String, usize, usize)> {
    if let (Some(p), Some(l), Some(c)) = (path, line, col) {
        return Some((p.to_string(), l, c));
    }
    let root_owned = root.clone();
    let name = symbol_name.to_string();
    let path_filter = path.map(str::to_string);
    tokio::task::spawn_blocking(move || {
        let defs = find_symbol_definitions(&root_owned, &name).ok()?;
        let def = if let Some(ref filter) = path_filter {
            defs.iter().find(|d| d.file == *filter).or_else(|| defs.first())
        } else {
            defs.first()
        }?;
        let refined_col =
            find_identifier_col_on_line(&root_owned, &def.file, def.line, &name).unwrap_or(def.col);
        Some((def.file.clone(), def.line, refined_col))
    })
    .await
    .ok()
    .flatten()
}

#[tool_router(router = symbols_router, vis = "pub(super)")]
impl ForgeMcpServer {
    #[tool(
        name = "hadron_forge_symbol_find_callers",
        description = "Find all callers, references, and invocations of a symbol across the workspace (prefers Tier-2 LSP call hierarchy + references with Tier-1 Tree-Sitter AST fallback)."
    )]
    pub async fn symbol_find_callers(
        &self,
        Parameters(args): Parameters<SymbolFindCallersArgs>,
    ) -> Json<ToolResponse> {
        if let Some(ref rel) = args.path {
            if let Err(e) = resolve_jailed_path(&self.root, rel) {
                return Json(ToolResponse::error(e.to_string()));
            }
        }

        let lsp_note = match self.get_or_init_lsp_daemon().await {
            Some(daemon) => {
                if let Some((target_path, target_line, target_col)) = resolve_symbol_lsp_position(
                    &self.root,
                    &args.symbol_name,
                    args.path.as_deref(),
                    args.line,
                    args.col,
                )
                .await
                {
                    let incoming = daemon
                        .incoming_calls(&target_path, target_line, target_col)
                        .await
                        .unwrap_or_default();
                    let refs = daemon
                        .find_references(&target_path, target_line, target_col)
                        .await
                        .unwrap_or_default();

                    if !incoming.is_empty() || !refs.is_empty() {
                        let mut out = format!(
                            "Tier-2 LSP callers & references for `{}` (from {}:{}:{}):\n",
                            args.symbol_name, target_path, target_line, target_col
                        );
                        if !incoming.is_empty() {
                            out.push_str(&format!("Incoming calls ({}):\n", incoming.len()));
                            for call in &incoming {
                                let sites = if call.call_sites.is_empty() {
                                    String::new()
                                } else {
                                    let joined: Vec<String> = call
                                        .call_sites
                                        .iter()
                                        .map(|(l, c)| format!("L{l}:{c}"))
                                        .collect();
                                    format!(" [sites: {}]", joined.join(", "))
                                };
                                out.push_str(&format!(
                                    "- `{}` ({}:{}:{}){}\n",
                                    call.from.name,
                                    call.from.file,
                                    call.from.start_line,
                                    call.from.start_col,
                                    sites
                                ));
                            }
                        }
                        if !refs.is_empty() {
                            out.push_str(&format!("References ({}):\n", refs.len()));
                            for loc in &refs {
                                out.push_str(&format!(
                                    "- {}:{}:{} - {}:{}\n",
                                    loc.file, loc.start_line, loc.start_col, loc.end_line, loc.end_col
                                ));
                            }
                        }
                        return Json(ToolResponse::success(Some(out)));
                    }
                    "language server returned no callers/references; Tier-1 AST fallback"
                } else {
                    "symbol definition not resolved for LSP; Tier-1 AST fallback"
                }
            }
            None => "no language server installed; Tier-1 AST",
        };

        let root = self.root.clone();
        let sym = args.symbol_name.clone();
        match tokio::task::spawn_blocking(move || find_symbol_callers(&root, &sym)).await {
            Ok(Ok(callers)) => {
                if callers.is_empty() {
                    Json(ToolResponse::success(Some(format!(
                        "No callers found for `{}` ({lsp_note}; implemented, unwired)",
                        args.symbol_name
                    ))))
                } else {
                    let mut out = format!(
                        "Found {} call site(s) for `{}` ({lsp_note}):\n",
                        callers.len(),
                        args.symbol_name
                    );
                    for c in &callers {
                        let caller_ctx = c
                            .caller_symbol
                            .as_deref()
                            .map(|s| format!(" [in `{s}`]"))
                            .unwrap_or_default();
                        out.push_str(&format!(
                            "- {}:{}:{}{}: {}\n",
                            c.file,
                            c.line,
                            c.col,
                            caller_ctx,
                            c.line_content.trim()
                        ));
                    }
                    Json(ToolResponse::success(Some(out)))
                }
            }
            Ok(Err(e)) => Json(ToolResponse::error(e.to_string())),
            Err(e) => Json(ToolResponse::error(format!("caller search panicked: {e}"))),
        }
    }

    #[tool(
        name = "hadron_forge_symbol_references",
        description = "Find all references to the symbol at a file, line, and column (Tier-2 LSP with Tier-1 AST fallback)."
    )]
    pub async fn symbol_references(
        &self,
        Parameters(args): Parameters<SymbolReferencesArgs>,
    ) -> Json<ToolResponse> {
        let abs_path = match resolve_jailed_path(&self.root, &args.path) {
            Ok(p) => p,
            Err(e) => return Json(ToolResponse::error(e.to_string())),
        };
        let include_declaration = args.include_declaration.unwrap_or(true);

        let lsp_note = match self.get_or_init_lsp_daemon().await {
            Some(daemon) => match daemon
                .find_references_with_options(&args.path, args.line, args.col, include_declaration)
                .await
            {
                Ok(locs) if !locs.is_empty() => {
                    let mut out = format!(
                        "References (Tier-2 LSP, {} location(s)):\n",
                        locs.len()
                    );
                    for loc in locs {
                        out.push_str(&format!(
                            "- {}:{}:{} - {}:{}\n",
                            loc.file, loc.start_line, loc.start_col, loc.end_line, loc.end_col
                        ));
                    }
                    return Json(ToolResponse::success(Some(out)));
                }
                Ok(_) => "language server found no references",
                Err(_) => "language server query failed",
            },
            None => "no language server installed",
        };

        let source = match read_source_bounded_async(abs_path, &args.path).await {
            Ok(s) => s,
            Err(e) => return Json(ToolResponse::error(e)),
        };
        let Some(ident) = identifier_at(&source, args.line, args.col) else {
            return Json(ToolResponse::success(Some(format!(
                "{lsp_note}; no identifier at {}:{}:{}",
                args.path, args.line, args.col
            ))));
        };

        let root = self.root.clone();
        let name = ident.clone();
        match tokio::task::spawn_blocking(move || {
            let callers = find_symbol_callers(&root, &name)?;
            let defs = if include_declaration {
                find_symbol_definitions(&root, &name)?
            } else {
                Vec::new()
            };
            Ok::<_, hadron_forge::file::ForgeError>((defs, callers))
        })
        .await
        {
            Ok(Ok((defs, callers))) => {
                let total = defs.len() + callers.len();
                if total == 0 {
                    Json(ToolResponse::success(Some(format!(
                        "{lsp_note}; Tier-1 AST found 0 references for `{ident}`"
                    ))))
                } else {
                    let mut out = format!(
                        "References for `{ident}` (Tier-1 AST, {total} match(es); {lsp_note}):\n"
                    );
                    for d in &defs {
                        out.push_str(&format!(
                            "- [declaration {}] {}:{}:{}\n",
                            d.kind, d.file, d.line, d.col
                        ));
                    }
                    for c in &callers {
                        let caller_ctx = c
                            .caller_symbol
                            .as_deref()
                            .map(|s| format!(" [in `{s}`]"))
                            .unwrap_or_default();
                        out.push_str(&format!(
                            "- {}:{}:{}{}: {}\n",
                            c.file,
                            c.line,
                            c.col,
                            caller_ctx,
                            c.line_content.trim()
                        ));
                    }
                    Json(ToolResponse::success(Some(out)))
                }
            }
            Ok(Err(e)) => Json(ToolResponse::error(e.to_string())),
            Err(e) => Json(ToolResponse::error(format!("references search panicked: {e}"))),
        }
    }

    #[tool(
        name = "hadron_forge_symbol_hierarchy",
        description = "Query type hierarchy, struct fields, enum variants, and trait implementations across the workspace."
    )]
    pub async fn symbol_hierarchy(
        &self,
        Parameters(args): Parameters<SymbolHierarchyArgs>,
    ) -> Json<ToolResponse> {
        let root = self.root.clone();
        let type_name = args.type_name;
        let t_name = type_name.clone();

        let res = tokio::task::spawn_blocking(move || {
            query_type_hierarchy(&root, &t_name)
        })
        .await;

        match res {
            Ok(Ok(Some(hierarchy))) => {
                let json = serde_json::to_string_pretty(&hierarchy).unwrap_or_default();
                Json(ToolResponse::success(Some(json)))
            }
            Ok(Ok(None)) => Json(ToolResponse::success(Some(format!(
                "No type definition or implementation found for `{}`",
                type_name
            )))),
            Ok(Err(e)) => Json(ToolResponse::error(e.to_string())),
            Err(e) => Json(ToolResponse::error(format!("Symbol hierarchy query task failed: {e}"))),
        }
    }

    #[tool(
        name = "hadron_forge_lsp_query",
        description = "Unified code intelligence query (callers, incoming_calls, references, hierarchy, or outline)."
    )]
    pub async fn lsp_query(
        &self,
        Parameters(args): Parameters<LspQueryArgs>,
    ) -> Json<ToolResponse> {
        let kind = args.kind.unwrap_or_else(|| "callers".to_string());
        match kind.as_str() {
            "hierarchy" => {
                self.symbol_hierarchy(Parameters(SymbolHierarchyArgs {
                    type_name: args.query,
                }))
                .await
            }
            "outline" => {
                let file_path = args.path.unwrap_or(args.query);
                self.symbol_document_outline(Parameters(SymbolDocumentOutlineArgs {
                    path: file_path,
                }))
                .await
            }
            "references" => {
                if let Some(ref p) = args.path {
                    if let Err(e) = resolve_jailed_path(&self.root, p) {
                        return Json(ToolResponse::error(e.to_string()));
                    }
                }
                if let Some((path, line, col)) = resolve_symbol_lsp_position(
                    &self.root,
                    &args.query,
                    args.path.as_deref(),
                    args.line,
                    args.col,
                )
                .await
                {
                    self.symbol_references(Parameters(SymbolReferencesArgs {
                        path,
                        line,
                        col,
                        include_declaration: args.include_declaration,
                    }))
                    .await
                } else {
                    self.symbol_find_callers(Parameters(SymbolFindCallersArgs {
                        symbol_name: args.query,
                        path: args.path,
                        line: args.line,
                        col: args.col,
                    }))
                    .await
                }
            }
            // "callers", "incoming_calls", or default
            _ => {
                self.symbol_find_callers(Parameters(SymbolFindCallersArgs {
                    symbol_name: args.query,
                    path: args.path,
                    line: args.line,
                    col: args.col,
                }))
                .await
            }
        }
    }

    #[tool(
        name = "hadron_forge_symbol_document_outline",
        description = "Extract all symbol definitions (functions, structs, classes, traits, methods) in a source file."
    )]
    pub async fn symbol_document_outline(
        &self,
        Parameters(args): Parameters<SymbolDocumentOutlineArgs>,
    ) -> Json<ToolResponse> {
        match extract_file_symbols(&self.root, &args.path) {
            Ok(symbols) => {
                if symbols.is_empty() {
                    Json(ToolResponse::success(Some(format!(
                        "No symbols found in `{}`",
                        args.path
                    ))))
                } else {
                    let mut out = format!("Outline for `{}` ({} symbols):\n", args.path, symbols.len());
                    for s in &symbols {
                        let sig = s.signature.as_deref().unwrap_or("");
                        out.push_str(&format!(
                            "- L{}:{} [{}] {}: {}\n",
                            s.line, s.col, s.kind, s.name, sig
                        ));
                    }
                    Json(ToolResponse::success(Some(out)))
                }
            }
            Err(e) => Json(ToolResponse::error(e.to_string())),
        }
    }

    #[tool(
        name = "hadron_forge_symbol_definition",
        description = "Find the definition of a symbol at the specified file, line, and column position."
    )]
    pub async fn symbol_definition(
        &self,
        Parameters(args): Parameters<SymbolDefinitionArgs>,
    ) -> Json<ToolResponse> {
        // Validate path jail
        let abs_path = match resolve_jailed_path(&self.root, &args.path) {
            Ok(p) => p,
            Err(e) => return Json(ToolResponse::error(e.to_string())),
        };

        // Tier 2: resident language server, when one is installed for this project.
        let lsp_note = match self.get_or_init_lsp_daemon().await {
            Some(daemon) => match daemon.goto_definition(&args.path, args.line, args.col).await {
                Ok(locs) if !locs.is_empty() => {
                    let mut out = format!("Definition (LSP, {} location(s)):\n", locs.len());
                    for loc in locs {
                        out.push_str(&format!(
                            "- {}:{}:{} - {}:{}\n",
                            loc.file, loc.start_line, loc.start_col, loc.end_line, loc.end_col
                        ));
                    }
                    return Json(ToolResponse::success(Some(out)));
                }
                Ok(_) => "language server found no definition",
                Err(_) => "language server query failed",
            },
            None => "no language server installed",
        };

        // Tier 1 fallback: the identifier under the cursor, resolved against every AST
        // definition of that name in the workspace.
        let source = match read_source_bounded_async(abs_path, &args.path).await {
            Ok(s) => s,
            Err(e) => return Json(ToolResponse::error(e)),
        };
        let Some(ident) = identifier_at(&source, args.line, args.col) else {
            return Json(ToolResponse::success(Some(format!(
                "{lsp_note}; no identifier at {}:{}:{}",
                args.path, args.line, args.col
            ))));
        };
        let root = self.root.clone();
        let name = ident.clone();
        match tokio::task::spawn_blocking(move || find_symbol_definitions(&root, &name)).await {
            Ok(Ok(defs)) if defs.is_empty() => Json(ToolResponse::success(Some(format!(
                "{lsp_note}; Tier-1 AST found 0 definitions of `{ident}`"
            )))),
            Ok(Ok(defs)) => {
                let mut out = format!(
                    "Definition of `{ident}` (Tier-1 AST, {} match(es); {lsp_note}):\n",
                    defs.len()
                );
                for d in defs {
                    out.push_str(&format!("- [{}] {}:{}:{}\n", d.kind, d.file, d.line, d.col));
                }
                Json(ToolResponse::success(Some(out)))
            }
            Ok(Err(e)) => Json(ToolResponse::error(e.to_string())),
            Err(e) => Json(ToolResponse::error(format!("definition search panicked: {e}"))),
        }
    }

    #[tool(
        name = "hadron_forge_ast_slice",
        description = "Extract only the AST blocks enclosing or referencing specific target symbols to minimize token consumption"
    )]
    pub async fn ast_slice(&self, Parameters(args): Parameters<AstSliceArgs>) -> Json<ToolResponse> {
        let abs_path = match resolve_jailed_path(&self.root, &args.path) {
            Ok(p) => p,
            Err(e) => return Json(ToolResponse::error(e.to_string())),
        };
        let content = match read_source_bounded_async(abs_path, &args.path).await {
            Ok(c) => c,
            Err(e) => return Json(ToolResponse::error(e)),
        };
        let targets: Vec<&str> = args.target_symbols.iter().map(|s| s.as_str()).collect();
        let slices = hadron_forge::ast_slice::slice_source_by_symbols(&content, &targets);
        let serialized = serde_json::to_string_pretty(&slices).unwrap_or_default();
        Json(ToolResponse::success(Some(serialized)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    const FAKE_LSP_PY: &str = r#"
import json, sys

def read_msg():
    headers = {}
    while True:
        line = sys.stdin.buffer.readline()
        if not line:
            return None
        s = line.decode('utf-8').strip()
        if not s:
            break
        if ':' in s:
            k, v = s.split(':', 1)
            headers[k.strip().lower()] = v.strip()
    n = int(headers.get('content-length', '0'))
    body = sys.stdin.buffer.read(n)
    return json.loads(body.decode('utf-8'))

def write_msg(obj):
    data = json.dumps(obj).encode('utf-8')
    sys.stdout.buffer.write(f"Content-Length: {len(data)}\r\n\r\n".encode('utf-8') + data)
    sys.stdout.buffer.flush()

root_uri = None
while True:
    msg = read_msg()
    if msg is None:
        break
    method = msg.get('method')
    mid = msg.get('id')
    if method == 'initialize':
        root_uri = msg['params']['rootUri']
        write_msg({'jsonrpc': '2.0', 'id': mid, 'result': {'capabilities': {}}})
    elif method == 'textDocument/prepareCallHierarchy':
        uri = msg['params']['textDocument']['uri']
        write_msg({'jsonrpc': '2.0', 'id': mid, 'result': [{
            'name': 'merge_gate',
            'kind': 12,
            'uri': uri,
            'range': {'start': {'line': 0, 'character': 0}, 'end': {'line': 0, 'character': 35}},
            'selectionRange': {'start': {'line': 0, 'character': 7}, 'end': {'line': 0, 'character': 17}},
        }]})
    elif method == 'callHierarchy/incomingCalls':
        uri = msg['params']['item']['uri']
        write_msg({'jsonrpc': '2.0', 'id': mid, 'result': [{
            'from': {
                'name': 'orchestrate_lsp',
                'kind': 12,
                'uri': uri,
                'range': {'start': {'line': 2, 'character': 0}, 'end': {'line': 4, 'character': 1}},
                'selectionRange': {'start': {'line': 2, 'character': 7}, 'end': {'line': 2, 'character': 18}},
            },
            'fromRanges': [{'start': {'line': 3, 'character': 12}, 'end': {'line': 3, 'character': 22}}],
        }]})
    elif method == 'textDocument/references':
        uri = msg['params']['textDocument']['uri']
        include_decl = msg['params']['context'].get('includeDeclaration', True)
        locs = [{
            'uri': uri,
            'range': {'start': {'line': 3, 'character': 12}, 'end': {'line': 3, 'character': 22}},
        }]
        if include_decl:
            locs.insert(0, {
                'uri': uri,
                'range': {'start': {'line': 0, 'character': 7}, 'end': {'line': 0, 'character': 17}},
            })
        write_msg({'jsonrpc': '2.0', 'id': mid, 'result': locs})
    elif mid is not None:
        write_msg({'jsonrpc': '2.0', 'id': mid, 'result': None})
"#;

    #[tokio::test]
    async fn mcp_symbol_tools_find_callers_and_outline() {
        let dir = tempfile::tempdir().unwrap();
        let src_dir = dir.path().join("src");
        fs::create_dir_all(&src_dir).unwrap();

        fs::write(
            src_dir.join("lib.rs"),
            "pub fn merge_gate() -> bool { true }\n\npub fn orchestrate() {\n    let _ = merge_gate();\n}\n",
        )
        .unwrap();

        let server = ForgeMcpServer::new(dir.path());

        let callers_res = server
            .symbol_find_callers(Parameters(SymbolFindCallersArgs {
                symbol_name: "merge_gate".into(),
                path: None,
                line: None,
                col: None,
            }))
            .await;
        assert!(callers_res.0.ok);
        assert!(callers_res.0.blocks.as_ref().unwrap().contains("Found 1 call site"));
        assert!(callers_res.0.blocks.as_ref().unwrap().contains("orchestrate"));

        // Tier-1 symbol_references fallback (with and without declaration).
        let refs_with_decl = server
            .symbol_references(Parameters(SymbolReferencesArgs {
                path: "src/lib.rs".into(),
                line: 4,
                col: 13,
                include_declaration: Some(true),
            }))
            .await;
        assert!(refs_with_decl.0.ok);
        let refs_blocks = refs_with_decl.0.blocks.as_ref().unwrap();
        assert!(refs_blocks.contains("Tier-1 AST, 2 match(es)"), "{refs_blocks}");
        assert!(refs_blocks.contains("[declaration function] src/lib.rs:1:1"), "{refs_blocks}");

        let refs_no_decl = server
            .symbol_references(Parameters(SymbolReferencesArgs {
                path: "src/lib.rs".into(),
                line: 4,
                col: 13,
                include_declaration: Some(false),
            }))
            .await;
        assert!(refs_no_decl.0.ok);
        let refs_no_decl_blocks = refs_no_decl.0.blocks.as_ref().unwrap();
        assert!(refs_no_decl_blocks.contains("Tier-1 AST, 1 match(es)"), "{refs_no_decl_blocks}");
        assert!(!refs_no_decl_blocks.contains("[declaration"), "{refs_no_decl_blocks}");

        // Path jail enforcement on new path arguments.
        let escape_callers = server
            .symbol_find_callers(Parameters(SymbolFindCallersArgs {
                symbol_name: "merge_gate".into(),
                path: Some("../outside.rs".into()),
                line: Some(1),
                col: Some(1),
            }))
            .await;
        assert!(!escape_callers.0.ok);
        let escape_refs = server
            .symbol_references(Parameters(SymbolReferencesArgs {
                path: "../outside.rs".into(),
                line: 1,
                col: 1,
                include_declaration: None,
            }))
            .await;
        assert!(!escape_refs.0.ok);

        let outline_res = server
            .symbol_document_outline(Parameters(SymbolDocumentOutlineArgs {
                path: "src/lib.rs".into(),
            }))
            .await;
        assert!(outline_res.0.ok);
        assert!(outline_res.0.blocks.as_ref().unwrap().contains("merge_gate"));
        assert!(outline_res.0.blocks.as_ref().unwrap().contains("orchestrate"));
    }

    #[tokio::test]
    async fn mcp_symbol_tools_prefer_tier2_lsp_when_daemon_active() {
        let dir = tempfile::tempdir().unwrap();
        let src_dir = dir.path().join("src");
        fs::create_dir_all(&src_dir).unwrap();
        fs::write(
            src_dir.join("lib.rs"),
            "pub fn merge_gate() -> bool { true }\n\npub fn orchestrate() {\n    let _ = merge_gate();\n}\n",
        )
        .unwrap();

        let script_dir = tempfile::tempdir().unwrap();
        let script_path = script_dir.path().join("fake_lsp.py");
        fs::write(&script_path, FAKE_LSP_PY).unwrap();
        let script_str = script_path.to_string_lossy();
        let python_bin = if cfg!(windows) { "python" } else { "python3" };
        let daemon = hadron_forge::lsp_daemon::LspDaemon::spawn(
            python_bin,
            &["-u", script_str.as_ref()],
            &Root::new(dir.path()),
        )
        .await
        .expect("fake python LSP server should spawn");

        let server = ForgeMcpServer::new(dir.path());
        server.lsp_daemon.set(Some(daemon)).ok().unwrap();

        // 1. Callers without explicit position (auto-resolves definition via Tier-1 AST -> Tier-2 LSP)
        let callers_auto = server
            .symbol_find_callers(Parameters(SymbolFindCallersArgs {
                symbol_name: "merge_gate".into(),
                path: None,
                line: None,
                col: None,
            }))
            .await;
        assert!(callers_auto.0.ok);
        let auto_blocks = callers_auto.0.blocks.as_ref().unwrap();
        assert!(auto_blocks.contains("Tier-2 LSP"), "{auto_blocks}");
        assert!(auto_blocks.contains("orchestrate_lsp"), "{auto_blocks}");
        assert!(auto_blocks.contains("src/lib.rs:1:8"), "{auto_blocks}");

        // 2. Callers with explicit (path, line, col)
        let callers_explicit = server
            .symbol_find_callers(Parameters(SymbolFindCallersArgs {
                symbol_name: "merge_gate".into(),
                path: Some("src/lib.rs".into()),
                line: Some(1),
                col: Some(8),
            }))
            .await;
        assert!(callers_explicit.0.ok);
        let explicit_blocks = callers_explicit.0.blocks.as_ref().unwrap();
        assert!(explicit_blocks.contains("Tier-2 LSP"), "{explicit_blocks}");
        assert!(explicit_blocks.contains("orchestrate_lsp"), "{explicit_blocks}");

        // 3. symbol_references via Tier-2 LSP honoring include_declaration
        let refs_res = server
            .symbol_references(Parameters(SymbolReferencesArgs {
                path: "src/lib.rs".into(),
                line: 1,
                col: 8,
                include_declaration: Some(false),
            }))
            .await;
        assert!(refs_res.0.ok);
        let refs_blocks = refs_res.0.blocks.as_ref().unwrap();
        assert!(refs_blocks.contains("Tier-2 LSP, 1 location(s)"), "{refs_blocks}");
        assert!(refs_blocks.contains("src/lib.rs:4:13"), "{refs_blocks}");

        // 4. lsp_query kind="references" and kind="incoming_calls"
        let lsp_refs = server
            .lsp_query(Parameters(LspQueryArgs {
                query: "merge_gate".into(),
                kind: Some("references".into()),
                path: Some("src/lib.rs".into()),
                line: Some(1),
                col: Some(8),
                include_declaration: Some(true),
            }))
            .await;
        assert!(lsp_refs.0.ok);
        assert!(
            lsp_refs.0.blocks.as_ref().unwrap().contains("Tier-2 LSP, 2 location(s)"),
            "{:?}",
            lsp_refs.0.blocks
        );

        let lsp_incoming = server
            .lsp_query(Parameters(LspQueryArgs {
                query: "merge_gate".into(),
                kind: Some("incoming_calls".into()),
                path: None,
                line: None,
                col: None,
                include_declaration: None,
            }))
            .await;
        assert!(lsp_incoming.0.ok);
        assert!(
            lsp_incoming.0.blocks.as_ref().unwrap().contains("orchestrate_lsp"),
            "{:?}",
            lsp_incoming.0.blocks
        );
    }

    #[tokio::test]
    async fn mcp_symbol_hierarchy_and_lsp_query_tools() {
        let dir = tempfile::tempdir().unwrap();
        let src_dir = dir.path().join("src");
        fs::create_dir_all(&src_dir).unwrap();

        fs::write(
            src_dir.join("models.rs"),
            r#"
pub struct User {
    pub id: u64,
    pub name: String,
}

pub trait Auth {
    fn check(&self) -> bool;
}

impl Auth for User {
    fn check(&self) -> bool { true }
}
"#,
        )
        .unwrap();

        let server = ForgeMcpServer::new(dir.path());

        let hier_res = server
            .symbol_hierarchy(Parameters(SymbolHierarchyArgs {
                type_name: "User".into(),
            }))
            .await;
        assert!(hier_res.0.ok);
        let blocks = hier_res.0.blocks.unwrap();
        assert!(blocks.contains("User"));
        assert!(blocks.contains("Auth"));
        assert!(blocks.contains("name"));

        let lsp_res = server
            .lsp_query(Parameters(LspQueryArgs {
                query: "User".into(),
                kind: Some("hierarchy".into()),
                path: None,
                line: None,
                col: None,
                include_declaration: None,
            }))
            .await;
        assert!(lsp_res.0.ok);

        let def_res = server
            .symbol_definition(Parameters(SymbolDefinitionArgs {
                path: "src/models.rs".into(),
                line: 2,
                col: 12,
            }))
            .await;
        assert!(def_res.0.ok);
        let def_blocks = def_res.0.blocks.unwrap();
        assert!(def_blocks.contains("Definition of `User` (Tier-1 AST"), "{def_blocks}");
        assert!(def_blocks.contains("src/models.rs:2:"), "{def_blocks}");
        assert!(def_blocks.contains("no language server installed"), "{def_blocks}");
        assert!(!def_blocks.contains("src/lib.rs:11"), "a fabricated mock location leaked");

        // A use site resolves to the definition in the file that declares it.
        fs::write(src_dir.join("main.rs"), "fn run(u: User) {}\n").unwrap();
        let use_res = server
            .symbol_definition(Parameters(SymbolDefinitionArgs {
                path: "src/main.rs".into(),
                line: 1,
                col: 12,
            }))
            .await;
        assert!(use_res.0.blocks.unwrap().contains("src/models.rs:2:"));

        let blank_res = server
            .symbol_definition(Parameters(SymbolDefinitionArgs {
                path: "src/models.rs".into(),
                line: 1,
                col: 1,
            }))
            .await;
        assert!(blank_res.0.blocks.unwrap().contains("no identifier at src/models.rs:1:1"));

        let slice_res = server
            .ast_slice(Parameters(AstSliceArgs {
                path: "src/models.rs".into(),
                target_symbols: vec!["User".into()],
            }))
            .await;
        assert!(slice_res.0.ok);
        assert!(slice_res.0.blocks.unwrap().contains("User"));
    }

    #[test]
    fn read_source_bounded_rejects_oversized_file() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("src.rs");
        fs::write(&file, "pub fn alpha() {}\n").unwrap();

        assert_eq!(read_source_bounded(&file, 64).unwrap(), "pub fn alpha() {}\n");
        let err = read_source_bounded(&file, 4).unwrap_err();
        assert!(err.contains("exceeds 4 byte limit"), "unexpected error: {err}");
    }
}
