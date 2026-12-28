//! Rule 1, mechanised: does a newly added `pub` item have a production caller?
//!
//! Not name resolution — word matching, or a syntax-aware [`ReferenceFinder`] the gate
//! injects — so it is an **advisory**: a hit with zero callers is a strong
//! "implemented, unwired" signal, never proof. Items carrying a
//! non-inert attribute (`#[tool]`, `#[no_mangle]`, …) are skipped because macro or
//! registry dispatch hides their callers from text search.

use crate::cfg_test::{hunk_context_after_at, CfgTestTracker};
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnwiredSymbol {
    pub symbol: String,
    /// `fn`, `struct`, `enum` or `trait`.
    pub kind: String,
    pub file_path: String,
    pub line_number: usize,
    /// Named only by `use` / `pub use` lines: re-exported, never called.
    pub reexport_only: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LivenessReport {
    pub checked_symbols: usize,
    pub unwired: Vec<UnwiredSymbol>,
}

struct Candidate {
    symbol: String,
    kind: String,
    file_path: String,
    line_number: usize,
}

fn def_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r#"^\s*pub\s+(?:(?:async|const|unsafe|extern\s+"[^"]*")\s+)*(fn|struct|enum|trait)\s+([A-Za-z_][A-Za-z0-9_]*)"#)
            .expect("static regex")
    })
}

fn any_item_def_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r#"^\s*(?:pub(?:\([^)]*\))?\s+)?(?:(?:async|const|unsafe|extern\s+"[^"]*")\s+)*(fn|struct|enum|trait)\s+([A-Za-z_][A-Za-z0-9_]*)\b"#)
            .expect("static regex")
    })
}

fn is_item_definition_line(line: &str, kind: &str, symbol: &str) -> bool {
    let code = strip_trailing_line_comment(line);
    any_item_def_re()
        .captures(code)
        .is_some_and(|c| c[1] == *kind && c[2] == *symbol)
}

fn starts_use_statement(trimmed: &str) -> bool {
    if trimmed.starts_with("use ") || trimmed.starts_with("pub use ") {
        return true;
    }
    if let Some(after_pub) = trimmed.strip_prefix("pub(") {
        if let Some((_, rest)) = after_pub.split_once(')') {
            return rest.trim_start().starts_with("use ");
        }
    }
    false
}

/// 0-based per-line mask marking single-line and multi-line `use` / `pub use` statements.
fn use_statement_line_mask(lines: &[&str]) -> Vec<bool> {
    let mut mask = Vec::with_capacity(lines.len());
    let mut in_use = false;
    for line in lines {
        let code = strip_trailing_line_comment(line);
        let trimmed = code.trim();
        if !in_use && starts_use_statement(trimmed) {
            in_use = true;
        }
        mask.push(in_use);
        if in_use && code.contains(';') {
            in_use = false;
        }
    }
    mask
}

/// Attributes that never dispatch a call on their own.
const INERT_ATTRS: [&str; 10] =
    ["derive", "inline", "must_use", "allow", "warn", "deny", "doc", "serde", "cfg_attr", "deprecated"];

fn is_test_path(path: &str) -> bool {
    if hadron_lattice::secrets::is_test_path(path) {
        return true;
    }
    let p = format!("/{}", path.replace('\\', "/"));
    ["/benches/", "/examples/"].iter().any(|d| p.contains(d))
}

/// Resolve the crate root bucket for a workspace-relative path so cross-file
/// module-split matching is scoped within the same crate (e.g. `crates/<name>`).
fn crate_bucket(path: &str) -> String {
    let norm = path.replace('\\', "/");
    let norm = norm.trim_start_matches("./");
    if let Some(rest) = norm.strip_prefix("crates/") {
        if let Some(crate_name) = rest.split('/').find(|s| !s.is_empty()) {
            return format!("crates/{crate_name}");
        }
    }
    if let Some((prefix, _)) = norm.split_once("/src/") {
        return prefix.to_string();
    }
    if norm.starts_with("src/") || !norm.contains('/') {
        return String::new();
    }
    norm.split('/').next().unwrap_or("").to_string()
}

/// Parse `@@ -old[,old_count] +new[,new_count] @@ ...` (with `hunk` already
/// stripped of `"@@ "`), returning `(old_count, new_start, new_count)`.
fn parse_hunk_header(hunk: &str) -> (usize, usize, usize) {
    let mut old_count = 0usize;
    let mut new_start = 0usize;
    let mut new_count = 0usize;
    for tok in hunk.split_whitespace() {
        if tok == "@@" {
            break;
        }
        if let Some(old) = tok.strip_prefix('-') {
            old_count = match old.split_once(',') {
                Some((_, c)) => c.parse().unwrap_or(0),
                None => {
                    let start: usize = old.parse().unwrap_or(0);
                    usize::from(start > 0)
                }
            };
        } else if let Some(new_tok) = tok.strip_prefix('+') {
            match new_tok.split_once(',') {
                Some((s, c)) => {
                    new_start = s.parse().unwrap_or(0);
                    new_count = c.parse().unwrap_or(0);
                }
                None => {
                    new_start = new_tok.parse().unwrap_or(0);
                    new_count = usize::from(new_start > 0);
                }
            }
        }
    }
    (old_count, new_start, new_count)
}

/// New `pub` items in the `+` lines of production `.rs` files of a unified diff.
///
/// Items whose `(crate_bucket, kind, symbol)` already appeared as a `pub` definition
/// on a `-` line in a production `.rs` file of the same crate in the same diff
/// (whether an in-file refactor/reorder or an intra-crate module split, including
/// deleted source files) are treated as existing public symbols rather than newly
/// introduced ones, whereas cross-crate additions, private-to-`pub` (`-fn foo` →
/// `+pub fn foo`), `pub(crate)`-to-`pub` promotions, item-kind changes, and moves
/// out of `#[cfg(test)]` still enter the candidate list. Count-matched per
/// `(crate_bucket, kind, symbol)` so one removal cancels at most one addition.
fn added_candidates(workspace_root: &Path, diff: &str) -> Vec<Candidate> {
    let mut out = Vec::new();
    let mut removed_pub_counts: std::collections::HashMap<(String, String, String), usize> =
        std::collections::HashMap::new();
    let mut file: Option<String> = None;
    let mut old_crate_bucket: Option<String> = None;
    let mut file_lines: Vec<String> = Vec::new();
    let mut file_cfg_mask: Vec<bool> = Vec::new();
    let mut new_line = 0usize;
    let mut in_hunk = false;
    let mut saw_diff_git = false;
    let mut old_rem = 0usize;
    let mut new_rem = 0usize;
    let mut diff_cfg_test = CfgTestTracker::new();
    let mut old_cfg_test = CfgTestTracker::new();
    for raw in diff.lines() {
        if raw.starts_with("diff ") {
            saw_diff_git = true;
            in_hunk = false;
            old_rem = 0;
            new_rem = 0;
            file = None;
            old_crate_bucket = None;
            file_lines.clear();
            file_cfg_mask.clear();
            diff_cfg_test.reset();
            old_cfg_test.reset();
            continue;
        }
        let hunk_exhausted = !saw_diff_git && old_rem == 0 && new_rem == 0;
        if !in_hunk || hunk_exhausted {
            if let Some(path) = raw.strip_prefix("--- ") {
                in_hunk = false;
                let path = path.trim();
                let path = path.strip_prefix("a/").unwrap_or(path);
                old_crate_bucket = (path.ends_with(".rs") && path != "/dev/null" && !is_test_path(path))
                    .then(|| crate_bucket(path));
                old_cfg_test.reset();
                continue;
            }
            if let Some(path) = raw.strip_prefix("+++ ") {
                in_hunk = false;
                let path = path.trim();
                let path = path.strip_prefix("b/").unwrap_or(path);
                file = (path.ends_with(".rs") && path != "/dev/null" && !is_test_path(path))
                    .then(|| path.to_string());
                file_lines = file
                    .as_ref()
                    .and_then(|f| {
                        hadron_lattice::json_store::read_bounded_utf8(
                            &workspace_root.join(f),
                            8 * 1024 * 1024,
                        )
                        .ok()
                    })
                    .map(|s| s.lines().map(str::to_string).collect())
                    .unwrap_or_default();
                let refs: Vec<&str> = file_lines.iter().map(String::as_str).collect();
                file_cfg_mask = if refs.is_empty() {
                    Vec::new()
                } else {
                    CfgTestTracker::cfg_test_line_mask(&refs)
                };
                diff_cfg_test.reset();
                continue;
            }
            if raw.starts_with("index ") {
                continue;
            }
        }
        if let Some(hunk) = raw.strip_prefix("@@ ") {
            // `@@ -a,b +c,d @@` → next new-file line is c.
            let (parsed_old_rem, parsed_new_line, parsed_new_rem) = parse_hunk_header(hunk);
            new_line = parsed_new_line;
            old_rem = parsed_old_rem;
            new_rem = parsed_new_rem;
            in_hunk = true;
            let ctx = hunk_context_after_at(raw);
            diff_cfg_test.enter_hunk_context(ctx);
            old_cfg_test.enter_hunk_context(ctx);
            continue;
        }
        if !in_hunk {
            continue;
        }
        let (is_added, text) = match raw.chars().next() {
            Some('+') => {
                new_rem = new_rem.saturating_sub(1);
                (true, &raw[1..])
            }
            Some(' ') => {
                old_rem = old_rem.saturating_sub(1);
                new_rem = new_rem.saturating_sub(1);
                if old_crate_bucket.is_some() || file.is_some() {
                    old_cfg_test.step_line(&raw[1..]);
                }
                (false, &raw[1..])
            }
            Some('-') => {
                old_rem = old_rem.saturating_sub(1);
                if let Some(old_bucket) = old_crate_bucket.as_ref() {
                    let in_old_test = old_cfg_test.step_line(&raw[1..]);
                    if !in_old_test {
                        if let Some(cap) = def_re().captures(&raw[1..]) {
                            *removed_pub_counts
                                .entry((old_bucket.clone(), cap[1].to_string(), cap[2].to_string()))
                                .or_insert(0) += 1;
                        }
                    }
                }
                continue;
            }
            _ => continue,
        };
        let Some(f) = file.as_ref() else { continue };
        let in_diff_test = diff_cfg_test.step_line(text);
        let line_number = new_line;
        new_line += 1;
        let in_test = if !file_cfg_mask.is_empty() {
            line_number == 0 || file_cfg_mask.get(line_number - 1).copied().unwrap_or(false)
        } else {
            in_diff_test
        };
        if !is_added || in_test || line_number == 0 {
            continue;
        }
        let Some(cap) = def_re().captures(text) else { continue };
        if has_dispatching_attribute(&file_lines, line_number) {
            continue;
        }
        out.push(Candidate {
            symbol: cap[2].to_string(),
            kind: cap[1].to_string(),
            file_path: f.clone(),
            line_number,
        });
    }
    out.retain(|c| {
        let key = (crate_bucket(&c.file_path), c.kind.clone(), c.symbol.clone());
        if let Some(count) = removed_pub_counts.get_mut(&key) {
            if *count > 0 {
                *count -= 1;
                return false;
            }
        }
        true
    });
    out
}

/// Strip a trailing `// ...` line comment outside double-quoted string literals.
fn strip_trailing_line_comment(line: &str) -> &str {
    let mut in_string = false;
    let mut escaped = false;
    let bytes = line.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if in_string {
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == b'"' {
                in_string = false;
            }
        } else if b == b'"' {
            in_string = true;
        } else if b == b'/' && bytes.get(i + 1) == Some(&b'/') {
            return &line[..i];
        }
        i += 1;
    }
    line
}

/// Count unquoted `[` and `]` outside strings and trailing `//` comments.
fn count_brackets(line: &str) -> (usize, usize) {
    let code = strip_trailing_line_comment(line);
    let mut opens = 0usize;
    let mut closes = 0usize;
    let mut in_string = false;
    let mut escaped = false;
    for b in code.bytes() {
        if in_string {
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == b'"' {
                in_string = false;
            }
            continue;
        }
        match b {
            b'"' => in_string = true,
            b'[' => opens += 1,
            b']' => closes += 1,
            _ => {}
        }
    }
    (opens, closes)
}

/// Extract the leading attribute identifier after `#[` and check whether it is non-inert.
fn is_dispatching_attr_header(attr_body: &str) -> bool {
    let trimmed = attr_body.trim_start();
    let ident_len = trimmed
        .bytes()
        .take_while(|b| b.is_ascii_alphanumeric() || *b == b'_')
        .count();
    if ident_len == 0 {
        return false;
    }
    let ident = &trimmed[..ident_len];
    // Path-qualified attributes like `#[rmcp::tool(...)]` are never in INERT_ATTRS.
    if trimmed[ident_len..].starts_with("::") {
        return true;
    }
    !INERT_ATTRS.contains(&ident)
}

/// Does the item defined at 1-based `line_number` carry an attribute that may
/// register it for macro/registry dispatch?
///
/// Walks backward across single-line and multi-line `#[...]` attribute blocks
/// (such as multi-line `#[tool(\n name = ...\n)]`), doc comments, and blank lines.
fn has_dispatching_attribute(file_lines: &[String], line_number: usize) -> bool {
    if line_number == 0 || line_number > file_lines.len() {
        return false;
    }
    let mut idx = line_number - 1;
    let mut attr_bracket_depth: usize = 0;

    while idx > 0 {
        idx -= 1;
        let trimmed = file_lines[idx].trim();

        if attr_bracket_depth > 0 {
            let (opens, closes) = count_brackets(trimmed);
            attr_bracket_depth = attr_bracket_depth.saturating_add(closes);
            if let Some(attr_body) = trimmed.strip_prefix("#[") {
                attr_bracket_depth = attr_bracket_depth.saturating_sub(opens);
                if attr_bracket_depth == 0 {
                    if is_dispatching_attr_header(attr_body) {
                        return true;
                    }
                    continue;
                }
            } else {
                attr_bracket_depth = attr_bracket_depth.saturating_sub(opens);
                // Guard against runaway backward scans if a non-attribute `]` was seen.
                if trimmed.ends_with(';')
                    || trimmed == "}"
                    || trimmed.starts_with("pub ")
                    || trimmed.starts_with("fn ")
                    || trimmed.starts_with("struct ")
                    || trimmed.starts_with("enum ")
                    || trimmed.starts_with("impl ")
                    || trimmed.starts_with("trait ")
                    || trimmed.starts_with("mod ")
                {
                    return false;
                }
            }
            continue;
        }

        if trimmed.is_empty() || trimmed.starts_with("//") {
            continue;
        }

        if let Some(attr_body) = trimmed.strip_prefix("#[") {
            if is_dispatching_attr_header(attr_body) {
                return true;
            }
            continue;
        }

        let code = strip_trailing_line_comment(trimmed).trim_end();
        if code.ends_with(']') {
            let (opens, closes) = count_brackets(code);
            if closes > opens {
                attr_bracket_depth = closes - opens;
                continue;
            }
        }

        break;
    }

    false
}

fn production_rs_files(root: &Path) -> Vec<PathBuf> {
    const SKIP: [&str; 6] = ["target", "tests", "benches", "examples", "node_modules", "vendor"];
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().to_string();
            let Ok(ft) = entry.file_type() else { continue };
            if ft.is_dir() {
                if !name.starts_with('.') && !SKIP.contains(&name.as_str()) {
                    stack.push(path);
                }
            } else if ft.is_file() && name.ends_with(".rs") && name != "tests.rs" {
                out.push(path);
            }
        }
    }
    out
}

/// 1-based lines of `source` (production Rust) that reference `symbol`. Injected so the
/// merge gate can supply a syntax-aware finder — strings and comments are not callers —
/// without this policy crate depending on a parser. `None` falls back to word matching.
pub type ReferenceFinder<'a> = &'a dyn Fn(&str, &str) -> Vec<usize>;

/// For each candidate: `(real references, use-line mentions)` across production code.
fn count_references(root: &Path, candidates: &[Candidate], finder: Option<ReferenceFinder>) -> Vec<(usize, usize)> {
    let word_res: Vec<Option<Regex>> = candidates
        .iter()
        .map(|c| Regex::new(&format!(r"\b{}\b", regex::escape(&c.symbol))).ok())
        .collect();
    let mut counts = vec![(0usize, 0usize); candidates.len()];
    for path in production_rs_files(root) {
        let Ok(content) = hadron_lattice::json_store::read_bounded_utf8(&path, 8 * 1024 * 1024)
        else {
            continue;
        };
        let lines: Vec<&str> = content.lines().collect();
        let cfg_mask = CfgTestTracker::cfg_test_line_mask(&lines);
        let use_mask = use_statement_line_mask(&lines);
        // Preserve 1-based line numbers when passing production source to `ReferenceFinder`
        // by blanking `#[cfg(test)]` lines rather than truncating the file at the first test item.
        let prod_src = finder.map(|_| {
            lines
                .iter()
                .enumerate()
                .map(|(idx, line)| if cfg_mask[idx] { "" } else { *line })
                .collect::<Vec<_>>()
                .join("\n")
        });
        for (i, re) in word_res.iter().enumerate() {
            let Some(re) = re.as_ref() else { continue };
            // Word matching is a cheap pre-filter: the finder only parses files that
            // mention the symbol at all.
            let hits: Vec<usize> = if let (Some(find), Some(src)) = (finder, prod_src.as_deref()) {
                if !re.is_match(src) {
                    continue;
                }
                find(src, &candidates[i].symbol)
            } else {
                (1..=lines.len())
                    .filter(|&n| !cfg_mask[n - 1] && re.is_match(lines[n - 1]))
                    .collect()
            };
            for n in hits {
                let idx = n.wrapping_sub(1);
                if cfg_mask.get(idx).copied().unwrap_or(false) {
                    continue;
                }
                let Some(t) = lines.get(idx).map(|l| l.trim_start()) else { continue };
                if t.starts_with("//") {
                    continue;
                }
                if is_item_definition_line(t, &candidates[i].kind, &candidates[i].symbol) {
                    continue; // the definition itself
                }
                if use_mask.get(idx).copied().unwrap_or(false) {
                    counts[i].1 += 1;
                } else {
                    counts[i].0 += 1;
                }
            }
        }
    }
    counts
}

/// Newly added production `pub fn|struct|enum|trait` items in `diff` with no
/// production reference anywhere under `workspace_root` (tests, `#[cfg(test)]`
/// tails, comments and `use` lines do not count as callers). `finder` decides what
/// counts as a reference; see [`ReferenceFinder`].
pub fn audit_diff_liveness(workspace_root: &Path, diff: &str, finder: Option<ReferenceFinder>) -> LivenessReport {
    let candidates = added_candidates(workspace_root, diff);
    if candidates.is_empty() {
        return LivenessReport::default();
    }
    let counts = count_references(workspace_root, &candidates, finder);
    let unwired = candidates
        .iter()
        .zip(counts)
        .filter(|(_, (real, _))| *real == 0)
        .map(|(c, (_, uses))| UnwiredSymbol {
            symbol: c.symbol.clone(),
            kind: c.kind.clone(),
            file_path: c.file_path.clone(),
            line_number: c.line_number,
            reexport_only: uses > 0,
        })
        .collect();
    LivenessReport { checked_symbols: candidates.len(), unwired }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(root: &Path, rel: &str, body: &str) {
        let p = root.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, body).unwrap();
    }

    fn diff_adding(path: &str, body: &str) -> String {
        let lines: Vec<&str> = body.lines().collect();
        let mut d = format!("diff --git a/{path} b/{path}\n--- /dev/null\n+++ b/{path}\n@@ -0,0 +1,{} @@\n", lines.len());
        for l in lines {
            d.push('+');
            d.push_str(l);
            d.push('\n');
        }
        d
    }

    const LIB: &str = "\
pub mod feature;
pub use feature::Reexported;
";

    const FEATURE: &str = "\
pub fn wired() -> u8 { 1 }
pub fn unwired_fn() {}
pub struct Reexported;
pub(crate) fn crate_only() {}
#[tool(name = \"x\")]
pub async fn registry_dispatched() {}
/// docs
#[inline]
pub fn tested_only() {}
pub enum Mode { A }
#[cfg(test)]
mod tests {
    pub fn helper_in_tests() {}
    fn t() { super::tested_only(); super::unwired_fn(); }
}
";

    #[test]
    fn flags_unwired_reexport_only_and_test_only_items() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        write(root, "crates/a/src/lib.rs", LIB);
        write(root, "crates/a/src/feature.rs", FEATURE);
        write(root, "crates/b/src/main.rs", "fn main() { let _ = a::feature::wired(); let _m: a::feature::Mode; }\n");
        write(root, "crates/a/tests/it.rs", "fn t() { a::feature::tested_only(); }\n");
        write(root, "target/debug/gen.rs", "fn x() { unwired_fn(); }\n");

        let report = audit_diff_liveness(root, &diff_adding("crates/a/src/feature.rs", FEATURE), None);
        let names: Vec<(&str, bool)> =
            report.unwired.iter().map(|u| (u.symbol.as_str(), u.reexport_only)).collect();
        assert_eq!(
            names,
            vec![("unwired_fn", false), ("Reexported", true), ("tested_only", false)],
            "{report:?}"
        );
        assert_eq!(report.checked_symbols, 5, "wired, unwired_fn, Reexported, tested_only, Mode");
        let u = &report.unwired[0];
        assert_eq!((u.kind.as_str(), u.file_path.as_str(), u.line_number), ("fn", "crates/a/src/feature.rs", 2));
    }

    #[test]
    fn ignores_test_files_non_rust_and_context_lines() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        write(root, "crates/a/src/x.rs", "pub fn old_unwired() {}\npub fn new_one() {}\n");
        let diff = "\
--- a/crates/a/src/x.rs
+++ b/crates/a/src/x.rs
@@ -1,1 +1,2 @@
 pub fn old_unwired() {}
+pub fn new_one() {}
--- a/crates/a/tests/t.rs
+++ b/crates/a/tests/t.rs
@@ -0,0 +1,1 @@
+pub fn in_integration_test() {}
--- a/README.md
+++ b/README.md
@@ -0,0 +1,1 @@
+pub fn in_markdown() {}
";
        let report = audit_diff_liveness(root, diff, None);
        assert_eq!(report.checked_symbols, 1);
        assert_eq!(report.unwired.len(), 1);
        assert_eq!((report.unwired[0].symbol.as_str(), report.unwired[0].line_number), ("new_one", 2));
        assert_eq!(audit_diff_liveness(root, "", None), LivenessReport::default());
    }

    #[test]
    fn injected_finder_decides_what_counts_as_a_reference() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let body = "pub fn named_in_a_string() {}\n";
        write(root, "crates/a/src/x.rs", body);
        write(root, "crates/a/src/y.rs", "fn f() {\n    let _ = \"named_in_a_string\";\n}\n");
        let diff = diff_adding("crates/a/src/x.rs", body);

        let text = audit_diff_liveness(root, &diff, None);
        assert!(text.unwired.is_empty(), "word match counts the string mention: {text:?}");

        // A finder that, like an AST walk, never reports string contents.
        let no_strings = |src: &str, sym: &str| -> Vec<usize> {
            (1..=src.lines().count())
                .filter(|&n| src.lines().nth(n - 1).is_some_and(|l| l.contains(sym) && !l.contains('"')))
                .collect()
        };
        let ast = audit_diff_liveness(root, &diff, Some(&no_strings));
        assert_eq!(ast.unwired.len(), 1, "{ast:?}");
        assert_eq!(ast.unwired[0].symbol, "named_in_a_string");
    }

    #[test]
    fn scans_callers_and_definitions_after_inline_cfg_test_blocks() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let text_rs = "\
#[cfg(test)]
fn inline_test_before_prod() {}
pub fn wired_after_inline_test() -> u8 { 1 }
pub fn unwired_after_inline_test() -> u8 { 2 }
";
        let actions_rs = "\
#[cfg(test)]
pub(super) fn perform_clear_field(
    field_path: &str,
) -> Result<(), ()> {
    let _ = field_path;
    let _ = crate::text::unwired_after_inline_test();
    Ok(())
}

pub fn run_action() -> u8 {
    crate::text::wired_after_inline_test()
}
";
        write(root, "crates/a/src/text.rs", text_rs);
        write(root, "crates/a/src/actions.rs", actions_rs);

        let diff = diff_adding("crates/a/src/text.rs", text_rs);
        let word_report = audit_diff_liveness(root, &diff, None);
        assert_eq!(word_report.checked_symbols, 2, "{word_report:?}");
        assert_eq!(word_report.unwired.len(), 1, "{word_report:?}");
        assert_eq!(word_report.unwired[0].symbol, "unwired_after_inline_test");

        let line_finder = |src: &str, sym: &str| -> Vec<usize> {
            (1..=src.lines().count())
                .filter(|&n| src.lines().nth(n - 1).is_some_and(|l| l.contains(sym)))
                .collect()
        };
        let finder_report = audit_diff_liveness(root, &diff, Some(&line_finder));
        assert_eq!(finder_report, word_report);
    }

    #[test]
    fn skips_multiline_tool_attributes_but_still_audits_multiline_inert_attributes() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let tools_rs = "\
#[tool(
    name = \"hadron_forge_evidence_list\",
    description = \"List evidence entries [v1]\"
)]
/// Docs between attribute and function
pub async fn evidence_list() {}

#[rmcp::tool(
    name = \"hadron_forge_semantic_search\",
    annotations(read_only_hint = true)
)]
#[allow(
    clippy::too_many_arguments,
    unused_variables
)]
pub async fn semantic_search() {}

#[allow(
    clippy::too_many_arguments,
    dead_code
)]
pub fn inert_multiline_unwired() {}
";
        write(root, "crates/a/src/tools.rs", tools_rs);
        let report = audit_diff_liveness(root, &diff_adding("crates/a/src/tools.rs", tools_rs), None);
        let names: Vec<&str> = report.unwired.iter().map(|u| u.symbol.as_str()).collect();
        assert_eq!(names, vec!["inert_multiline_unwired"], "{report:?}");
        assert_eq!(report.checked_symbols, 1, "only inert_multiline_unwired should be audited");
    }

    #[test]
    fn counts_cross_crate_callers_and_call_sites_with_definition_like_trailing_comments() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let gatekeeper_merge = "\
pub struct Report;
impl Report {
    pub fn to_github_annotations(&self) -> String { String::new() }
}
pub fn save_project_rules() {}
pub fn commented_call_target() -> u8 { 1 }
pub fn genuinely_unwired() {}
";
        let gluon_cli = "\
use gatekeeper::{
    save_project_rules,
    Report,
};
pub fn run_cli(r: &Report) -> String {
    save_project_rules();
    let _ = commented_call_target(); // calls fn commented_call_target
    r.to_github_annotations()
}
";
        write(root, "crates/gatekeeper/src/merge.rs", gatekeeper_merge);
        write(root, "crates/gluon/src/cli.rs", gluon_cli);

        let diff = diff_adding("crates/gatekeeper/src/merge.rs", gatekeeper_merge);
        let report = audit_diff_liveness(root, &diff, None);
        let names: Vec<&str> = report.unwired.iter().map(|u| u.symbol.as_str()).collect();
        assert_eq!(names, vec!["genuinely_unwired"], "{report:?}");
        assert_eq!(report.checked_symbols, 5);
    }

    #[test]
    fn flags_multiline_pub_use_reexport_only_and_ignores_sibling_tests_rs_callers() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let lib_rs = "\
pub mod merge;
pub use merge::{
    reexported_only,
    wired_fn,
};
";
        let merge_rs = "\
pub fn reexported_only() {}
pub fn wired_fn() {}
pub fn tests_rs_only() {}
";
        let caller_rs = "pub fn run() { wired_fn(); }\n";
        let sibling_tests_rs = "\
pub fn test_helper_not_prod() {}
fn t() { tests_rs_only(); }
";
        write(root, "crates/a/src/lib.rs", lib_rs);
        write(root, "crates/a/src/merge.rs", merge_rs);
        write(root, "crates/b/src/main.rs", caller_rs);
        write(root, "crates/a/src/merge/tests.rs", sibling_tests_rs);

        let mut diff = diff_adding("crates/a/src/merge.rs", merge_rs);
        diff.push_str(&diff_adding("crates/a/src/merge/tests.rs", sibling_tests_rs));

        let report = audit_diff_liveness(root, &diff, None);
        let unwired: Vec<(&str, bool)> = report
            .unwired
            .iter()
            .map(|u| (u.symbol.as_str(), u.reexport_only))
            .collect();
        assert_eq!(
            unwired,
            vec![("reexported_only", true), ("tests_rs_only", false)],
            "{report:?}"
        );
        assert_eq!(report.checked_symbols, 3, "tests.rs pub helper must not be audited");
    }

    #[test]
    fn handles_missing_file_on_disk_without_panicking() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let diff = diff_adding(
            "crates/a/src/ghost.rs",
            "// line 1\npub fn missing_file_symbol() {}\n",
        );
        let report = audit_diff_liveness(root, &diff, None);
        assert_eq!(report.checked_symbols, 1);
        assert_eq!(report.unwired.len(), 1);
        assert_eq!(report.unwired[0].symbol, "missing_file_symbol");
    }

    #[test]
    fn skips_refactored_pub_definitions_but_audits_private_promotions_and_new_items() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let x_rs = "\
pub struct MovedPub;
pub async fn refactored_sig(x: u8) -> u8 { x }
pub fn promoted_private() {}
pub fn crate_to_pub() {}
pub enum KindChanged { A }
pub fn brand_new_pub() {}
";
        let y_rs = "pub fn cross_file_name() {}\n";
        write(root, "crates/a/src/x.rs", x_rs);
        write(root, "crates/a/src/y.rs", y_rs);

        let diff = "\
diff --git a/crates/a/src/x.rs b/crates/a/src/x.rs
--- a/crates/a/src/x.rs
+++ b/crates/a/src/x.rs
@@ -1,5 +1,6 @@
+pub struct MovedPub;
-pub fn refactored_sig() -> u8 { 1 }
+pub async fn refactored_sig(x: u8) -> u8 { x }
-fn promoted_private() {}
+pub fn promoted_private() {}
-pub(crate) fn crate_to_pub() {}
+pub fn crate_to_pub() {}
-pub struct KindChanged;
+pub enum KindChanged { A }
+pub fn brand_new_pub() {}
@@ -20,2 +21,0 @@
-pub struct MovedPub;
-pub fn cross_file_name() {}
diff --git a/crates/a/src/y.rs b/crates/a/src/y.rs
--- /dev/null
+++ b/crates/a/src/y.rs
@@ -0,0 +1,1 @@
+pub fn cross_file_name() {}
";
        let report = audit_diff_liveness(root, diff, None);
        let unwired: Vec<(&str, &str)> = report
            .unwired
            .iter()
            .map(|u| (u.file_path.as_str(), u.symbol.as_str()))
            .collect();
        assert_eq!(
            unwired,
            vec![
                ("crates/a/src/x.rs", "promoted_private"),
                ("crates/a/src/x.rs", "crate_to_pub"),
                ("crates/a/src/x.rs", "KindChanged"),
                ("crates/a/src/x.rs", "brand_new_pub"),
            ],
            "refactored_sig, MovedPub, and cross-file moved pub items must be skipped, while promotions, kind changes, and new pub items must still be audited: {report:?}"
        );
        assert_eq!(report.checked_symbols, 4);
    }

    #[test]
    fn skips_cross_file_module_splits_across_all_item_kinds_including_deleted_source_files() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let mod_rs = "\
pub mod sub;
pub use sub::{
    moved_fn,
    MovedEnum,
    MovedStruct,
    MovedTrait,
};
";
        let sub_rs = "\
pub fn moved_fn() {}
pub struct MovedStruct;
pub enum MovedEnum { A }
pub trait MovedTrait {}
pub fn cross_file_promoted_private() {}
pub fn cross_file_promoted_crate() {}
pub enum CrossFileKindChanged { A }
pub fn brand_new_split_fn() {}
";
        let dup_rs = "pub fn moved_fn() {}\n";
        write(root, "crates/a/src/vcs/mod.rs", mod_rs);
        write(root, "crates/a/src/vcs/sub.rs", sub_rs);
        write(root, "crates/a/src/vcs/dup.rs", dup_rs);

        let diff = "\
diff --git a/crates/a/src/vcs.rs b/crates/a/src/vcs.rs
deleted file mode 100644
--- a/crates/a/src/vcs.rs
+++ /dev/null
@@ -1,7 +0,0 @@
-pub fn moved_fn() {}
-pub struct MovedStruct;
-pub enum MovedEnum { A }
-pub trait MovedTrait {}
-fn cross_file_promoted_private() {}
-pub(crate) fn cross_file_promoted_crate() {}
-pub struct CrossFileKindChanged;
diff --git a/crates/a/src/vcs/sub.rs b/crates/a/src/vcs/sub.rs
new file mode 100644
--- /dev/null
+++ b/crates/a/src/vcs/sub.rs
@@ -0,0 +1,8 @@
+pub fn moved_fn() {}
+pub struct MovedStruct;
+pub enum MovedEnum { A }
+pub trait MovedTrait {}
+pub fn cross_file_promoted_private() {}
+pub fn cross_file_promoted_crate() {}
+pub enum CrossFileKindChanged { A }
+pub fn brand_new_split_fn() {}
diff --git a/crates/a/src/vcs/dup.rs b/crates/a/src/vcs/dup.rs
new file mode 100644
--- /dev/null
+++ b/crates/a/src/vcs/dup.rs
@@ -0,0 +1,1 @@
+pub fn moved_fn() {}
";
        let report = audit_diff_liveness(root, diff, None);
        let unwired: Vec<(&str, &str)> = report
            .unwired
            .iter()
            .map(|u| (u.file_path.as_str(), u.symbol.as_str()))
            .collect();
        assert_eq!(
            unwired,
            vec![
                ("crates/a/src/vcs/sub.rs", "cross_file_promoted_private"),
                ("crates/a/src/vcs/sub.rs", "cross_file_promoted_crate"),
                ("crates/a/src/vcs/sub.rs", "CrossFileKindChanged"),
                ("crates/a/src/vcs/sub.rs", "brand_new_split_fn"),
                ("crates/a/src/vcs/dup.rs", "moved_fn"),
            ],
            "cross-file split pub items from deleted source must skip (count-matched), while promotions, kind changes, new items, and excess duplicates are audited: {report:?}"
        );
        assert_eq!(report.checked_symbols, 5);
    }

    #[test]
    fn audits_pub_item_moved_out_of_cfg_test_into_production() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let x_rs = "\
pub fn moved_from_inline_test() {}
pub fn moved_from_mod_tests() {}

#[cfg(test)]
mod tests {}
";
        let y_rs = "pub fn moved_from_other_file_test() {}\n";
        write(root, "crates/a/src/x.rs", x_rs);
        write(root, "crates/a/src/y.rs", y_rs);

        let diff = "\
diff --git a/crates/a/src/x.rs b/crates/a/src/x.rs
--- a/crates/a/src/x.rs
+++ b/crates/a/src/x.rs
@@ -1,5 +1,2 @@
+pub fn moved_from_inline_test() {}
+pub fn moved_from_mod_tests() {}
-#[cfg(test)]
-pub fn moved_from_inline_test() {}
@@ -20,3 +17,1 @@ mod tests {
-    pub fn moved_from_mod_tests() {}
-    pub fn moved_from_other_file_test() {}
diff --git a/crates/a/src/y.rs b/crates/a/src/y.rs
--- /dev/null
+++ b/crates/a/src/y.rs
@@ -0,0 +1,1 @@
+pub fn moved_from_other_file_test() {}
";
        let report = audit_diff_liveness(root, diff, None);
        let unwired: Vec<&str> = report.unwired.iter().map(|u| u.symbol.as_str()).collect();
        assert_eq!(
            unwired,
            vec![
                "moved_from_inline_test",
                "moved_from_mod_tests",
                "moved_from_other_file_test",
            ],
            "pub items deleted from #[cfg(test)] and added in production (in-file or cross-file) must still be audited: {report:?}"
        );
        assert_eq!(report.checked_symbols, 3);
    }

    #[test]
    fn cross_crate_removal_does_not_mask_new_unwired_symbol_in_other_crate() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        write(root, "crates/alpha/src/old.rs", "// old.rs\n");
        write(root, "crates/alpha/src/split.rs", "pub fn same_crate_split() {}\n");
        write(root, "crates/beta/src/new_mod.rs", "pub fn new() {}\n");

        let diff = "\
diff --git a/crates/alpha/src/old.rs b/crates/alpha/src/old.rs
--- a/crates/alpha/src/old.rs
+++ b/crates/alpha/src/old.rs
@@ -1,2 +1,1 @@
-pub fn new() {}
-pub fn same_crate_split() {}
+// old.rs
diff --git a/crates/alpha/src/split.rs b/crates/alpha/src/split.rs
new file mode 100644
--- /dev/null
+++ b/crates/alpha/src/split.rs
@@ -0,0 +1,1 @@
+pub fn same_crate_split() {}
diff --git a/crates/beta/src/new_mod.rs b/crates/beta/src/new_mod.rs
new file mode 100644
--- /dev/null
+++ b/crates/beta/src/new_mod.rs
@@ -0,0 +1,1 @@
+pub fn new() {}
";
        let report = audit_diff_liveness(root, diff, None);
        let unwired: Vec<(&str, &str)> = report
            .unwired
            .iter()
            .map(|u| (u.file_path.as_str(), u.symbol.as_str()))
            .collect();
        assert_eq!(
            unwired,
            vec![("crates/beta/src/new_mod.rs", "new")],
            "removing `pub fn new` in alpha must not mask new unwired `pub fn new` in beta, while intra-crate split stays skipped: {report:?}"
        );
        assert_eq!(report.checked_symbols, 1);
    }

    #[test]
    fn hunk_lines_starting_with_triple_dash_or_plus_are_not_misread_as_file_headers() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let sql_rs = "\
pub const SQL: &str = r#\"
++ added comment
\"#;
pub fn after_triple_plus() {}
";
        let split_rs = "pub fn moved_after_triple_dash() {}\n";
        write(root, "crates/a/src/sql.rs", sql_rs);
        write(root, "crates/a/src/split.rs", split_rs);

        let diff = "\
diff --git a/crates/a/src/sql.rs b/crates/a/src/sql.rs
--- a/crates/a/src/sql.rs
+++ b/crates/a/src/sql.rs
@@ -1,5 +1,4 @@
 pub const SQL: &str = r#\"
--- a/crates/other/src/fake.rs
+++ b/crates/other/src/fake.rs
+-- removed sql comment
+++ added comment
 \"#;
-pub fn moved_after_triple_dash() {}
+pub fn after_triple_plus() {}
diff --git a/crates/a/src/split.rs b/crates/a/src/split.rs
new file mode 100644
--- /dev/null
+++ b/crates/a/src/split.rs
@@ -0,0 +1,1 @@
+pub fn moved_after_triple_dash() {}
";
        let report = audit_diff_liveness(root, diff, None);
        let unwired: Vec<(&str, &str)> = report
            .unwired
            .iter()
            .map(|u| (u.file_path.as_str(), u.symbol.as_str()))
            .collect();
        assert_eq!(
            unwired,
            vec![("crates/a/src/sql.rs", "after_triple_plus")],
            "hunk lines yielding `--- ` / `+++ ` must not reset file context or drop subsequent `-pub` removals: {report:?}"
        );
        assert_eq!(report.checked_symbols, 1);
    }
}
