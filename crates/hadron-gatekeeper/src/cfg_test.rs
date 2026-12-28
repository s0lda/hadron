//! SSOT tracking for `#[cfg(test)]` items and modules in Rust files and unified diffs.
//!
//! Tracks brace depth while skipping string literals, raw strings, char literals,
//! and comments so inline `#[cfg(test)]` items/modules never suppress rules or
//! symbol scanning for production code appearing below them.

/// Multi-line lexical state carried across lines by [`CfgTestTracker`] so multi-line
/// string literals, raw strings (`r#"..."#`), and block comments (`/* ... */`) never
/// corrupt `#[cfg(test)]` brace depth.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct BraceScanState {
    in_string: bool,
    raw_hashes: Option<usize>,
    block_comment_depth: usize,
}

impl BraceScanState {
    fn in_literal_or_comment(self) -> bool {
        self.in_string || self.raw_hashes.is_some() || self.block_comment_depth > 0
    }
}

/// Count opening `{` and closing `}` braces in `line` outside string/char literals and comments.
pub(crate) fn count_code_braces(line: &str) -> (usize, usize) {
    let mut state = BraceScanState::default();
    count_code_braces_with_state(line, &mut state)
}

fn count_code_braces_with_state(line: &str, state: &mut BraceScanState) -> (usize, usize) {
    let mut opens = 0usize;
    let mut closes = 0usize;
    let mut chars = line.chars().peekable();

    while let Some(c) = chars.next() {
        if state.block_comment_depth > 0 {
            if c == '/' && chars.peek() == Some(&'*') {
                let _ = chars.next();
                state.block_comment_depth += 1;
            } else if c == '*' && chars.peek() == Some(&'/') {
                let _ = chars.next();
                state.block_comment_depth -= 1;
            }
            continue;
        }
        if let Some(hashes) = state.raw_hashes {
            if c == '"' {
                let mut end_lookahead = chars.clone();
                let mut matched = 0usize;
                while matched < hashes && end_lookahead.peek() == Some(&'#') {
                    let _ = end_lookahead.next();
                    matched += 1;
                }
                if matched == hashes {
                    for _ in 0..hashes {
                        let _ = chars.next();
                    }
                    state.raw_hashes = None;
                }
            }
            continue;
        }
        if state.in_string {
            if c == '\\' {
                let _ = chars.next();
            } else if c == '"' {
                state.in_string = false;
            }
            continue;
        }
        match c {
            '/' if chars.peek() == Some(&'/') => break,
            '/' if chars.peek() == Some(&'*') => {
                let _ = chars.next();
                state.block_comment_depth += 1;
            }
            'r' if chars.peek().is_some_and(|&n| n == '#' || n == '"') => {
                let mut lookahead = chars.clone();
                let mut hashes = 0usize;
                while lookahead.peek() == Some(&'#') {
                    let _ = lookahead.next();
                    hashes += 1;
                }
                if lookahead.peek() == Some(&'"') {
                    // Advance past `#*"`
                    for _ in 0..=hashes {
                        let _ = chars.next();
                    }
                    state.raw_hashes = Some(hashes);
                }
            }
            '"' => state.in_string = true,
            '\'' => {
                // Skip single-character and escaped char literals (`'"'`, `'{'`, `'\''`, `'\u{7b}'`)
                // without misclassifying Rust lifetimes (`'a`, `'static`).
                if consume_char_literal(&mut chars) {
                    continue;
                }
            }
            '{' => opens += 1,
            '}' => closes += 1,
            _ => {}
        }
    }
    (opens, closes)
}

/// Consume a single-character or escaped Rust char literal after its opening `'`
/// without misclassifying lifetimes (`'a`, `'static`).
fn consume_char_literal(chars: &mut std::iter::Peekable<std::str::Chars<'_>>) -> bool {
    let mut lookahead = chars.clone();
    let Some(first) = lookahead.next() else {
        return false;
    };
    if first == '\'' {
        return false;
    }
    if first == '\\' {
        let Some(esc) = lookahead.next() else {
            return false;
        };
        match esc {
            'x' => {
                let d1 = lookahead.next().is_some_and(|c| c.is_ascii_hexdigit());
                let d2 = lookahead.next().is_some_and(|c| c.is_ascii_hexdigit());
                if d1 && d2 && lookahead.next() == Some('\'') {
                    *chars = lookahead;
                    return true;
                }
                return false;
            }
            'u' if lookahead.peek() == Some(&'{') => {
                let _ = lookahead.next();
                let mut has_hex = false;
                while let Some(&hc) = lookahead.peek() {
                    if hc.is_ascii_hexdigit() {
                        has_hex = true;
                        let _ = lookahead.next();
                    } else if hc == '_' {
                        let _ = lookahead.next();
                    } else {
                        break;
                    }
                }
                if has_hex
                    && lookahead.next() == Some('}')
                    && lookahead.next() == Some('\'')
                {
                    *chars = lookahead;
                    return true;
                }
                return false;
            }
            _ => {
                if lookahead.next() == Some('\'') {
                    *chars = lookahead;
                    return true;
                }
                return false;
            }
        }
    }
    if lookahead.next() == Some('\'') {
        *chars = lookahead;
        return true;
    }
    false
}

pub(crate) fn is_comment_or_string_line(trimmed: &str) -> bool {
    trimmed.starts_with("//")
        || trimmed.starts_with("/*")
        || trimmed.starts_with('*')
        || trimmed.starts_with('"')
}

/// Extract the optional context suffix after `@@ -a,b +c,d @@` in a unified diff hunk header.
pub(crate) fn hunk_context_after_at(line: &str) -> &str {
    line.strip_prefix("@@ ")
        .and_then(|rest| rest.split_once("@@"))
        .map(|(_, ctx)| ctx.trim())
        .unwrap_or("")
}

/// Stateful line-by-line tracker for `#[cfg(test)]` scopes.
#[derive(Debug, Default, Clone)]
pub(crate) struct CfgTestTracker {
    in_cfg_test: bool,
    pending: bool,
    brace_depth: usize,
    saw_open_brace: bool,
    scan_state: BraceScanState,
}

impl CfgTestTracker {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    pub(crate) fn reset(&mut self) {
        self.in_cfg_test = false;
        self.pending = false;
        self.brace_depth = 0;
        self.saw_open_brace = false;
        self.scan_state = BraceScanState::default();
    }

    pub(crate) fn enter_hunk_context(&mut self, ctx: &str) {
        if ctx.contains("mod tests") || ctx.contains("fn test_") {
            self.in_cfg_test = true;
            self.brace_depth = 1;
            self.saw_open_brace = true;
            self.pending = false;
            self.scan_state = BraceScanState::default();
        } else {
            self.reset();
        }
    }

    /// Begin evaluating `code_line`, returning `(brace_scan_text, in_cfg_test_for_this_line)`.
    ///
    /// Call [`Self::finish_line`] with the returned `brace_scan_text` after evaluating rules
    /// on this line so closing `}` lines still count as inside `#[cfg(test)]`.
    pub(crate) fn begin_line<'a>(&mut self, code_line: &'a str) -> (&'a str, bool) {
        let trimmed = code_line.trim();
        let mut brace_scan_text = code_line;
        if !self.in_cfg_test && !self.scan_state.in_literal_or_comment() {
            if let Some(after_cfg) = trimmed.strip_prefix("#[cfg(test)]") {
                self.in_cfg_test = true;
                self.pending = true;
                self.brace_depth = 0;
                self.saw_open_brace = false;
                brace_scan_text = after_cfg.trim();
            }
        }
        (brace_scan_text, self.in_cfg_test)
    }

    /// Update brace depth and exit `#[cfg(test)]` if the annotated item/module ended on this line.
    pub(crate) fn finish_line(&mut self, brace_scan_text: &str) {
        let scan_trimmed = brace_scan_text.trim();
        if scan_trimmed.is_empty() && !self.scan_state.in_literal_or_comment() {
            return;
        }
        let was_in_literal_or_comment = self.scan_state.in_literal_or_comment();
        let (opens, closes) = count_code_braces_with_state(brace_scan_text, &mut self.scan_state);
        if !self.in_cfg_test {
            return;
        }
        if opens > 0 {
            self.saw_open_brace = true;
            self.pending = false;
        }
        self.brace_depth = self
            .brace_depth
            .saturating_add(opens)
            .saturating_sub(closes);

        if self.saw_open_brace && self.brace_depth == 0 {
            self.in_cfg_test = false;
            self.pending = false;
            self.saw_open_brace = false;
        } else if self.pending
            && !was_in_literal_or_comment
            && !scan_trimmed.starts_with("#[")
            && !is_comment_or_string_line(scan_trimmed)
            && scan_trimmed.ends_with(';')
        {
            self.in_cfg_test = false;
            self.pending = false;
        }
    }

    /// Convenience helper combining [`Self::begin_line`] and [`Self::finish_line`].
    pub(crate) fn step_line(&mut self, code_line: &str) -> bool {
        let (scan_text, in_test) = self.begin_line(code_line);
        self.finish_line(scan_text);
        in_test
    }

    /// Compute a 0-based per-line mask (`true` = inside a `#[cfg(test)]` item/module).
    pub(crate) fn cfg_test_line_mask(lines: &[&str]) -> Vec<bool> {
        let mut tracker = Self::new();
        lines.iter().map(|line| tracker.step_line(line)).collect()
    }
}

/// Return `true` when `rel_path` is a safe relative `.rs` repo path with no traversal,
/// leading separator, Windows drive prefix, or null bytes.
pub(crate) fn is_safe_relative_rs_path(rel_path: &str) -> bool {
    if rel_path.is_empty()
        || rel_path == "/dev/null"
        || !rel_path.ends_with(".rs")
        || rel_path.starts_with(['/', '\\'])
        || rel_path.contains('\0')
    {
        return false;
    }
    let bytes = rel_path.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return false;
    }
    rel_path
        .split(['/', '\\'])
        .all(|seg| !seg.is_empty() && seg != "." && seg != "..")
        && std::path::Path::new(rel_path)
            .components()
            .all(|c| matches!(c, std::path::Component::Normal(_)))
}

/// Load `<repo_root>/<rel_path>` (strictly rejecting traversal or symlinks escaping
/// `repo_root`) and compute its 0-based `#[cfg(test)]` line mask. Returns an empty
/// vector when `repo_root` is `None`, the path is unsafe, or the file is missing/unreadable.
pub(crate) fn load_repo_rs_cfg_test_mask(
    repo_root: Option<&std::path::Path>,
    rel_path: &str,
) -> Vec<bool> {
    let Some(root) = repo_root else {
        return Vec::new();
    };
    if !is_safe_relative_rs_path(rel_path) {
        return Vec::new();
    }
    let Ok(canon_root) = hadron_lattice::sys::paths::canonicalize(root) else {
        return Vec::new();
    };
    let Ok(canon_file) = hadron_lattice::sys::paths::canonicalize(&root.join(rel_path)) else {
        return Vec::new();
    };
    if !canon_file.starts_with(&canon_root) {
        return Vec::new();
    }
    let Ok(content) = hadron_lattice::json_store::read_bounded_utf8(&canon_file, 8 * 1024 * 1024)
    else {
        return Vec::new();
    };
    let lines: Vec<&str> = content.lines().collect();
    CfgTestTracker::cfg_test_line_mask(&lines)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn count_code_braces_ignores_strings_raw_strings_chars_and_comments() {
        assert_eq!(count_code_braces(r#"let s = "}}"; // }}"#), (0, 0));
        assert_eq!(count_code_braces(r##"let r = r#"foo "{" bar"#; /* { */"##), (0, 0));
        assert_eq!(count_code_braces("let c = '}'; let d = '{';"), (0, 0));
        assert_eq!(count_code_braces(r#"if c == '"' { x(); }"#), (1, 1));
        assert_eq!(
            count_code_braces(r#"let arr = ['"', '/', '{', '}', '\'', '\\', '\"', '\x7b', '\u{7b}']; { }"#),
            (1, 1)
        );
        assert_eq!(
            count_code_braces("fn foo<'a, 'b>(s: &'static str) -> &'a str { bar(); }"),
            (1, 1)
        );
    }

    #[test]
    fn cfg_test_tracker_handles_double_quote_char_literal_and_escapes() {
        let lines = [
            "#[cfg(test)]",
            "mod tests {",
            r#"    fn quote_test<'a>(_s: &'static str) {"#,
            r#"        if c == '"' {"#,
            r#"            let _ = ['\'', '\\', '\"', '\x7b', '\u{7b}'];"#,
            "        }",
            "    }",
            "}",
            "pub fn prod_after() {}",
        ];
        assert_eq!(
            CfgTestTracker::cfg_test_line_mask(&lines),
            vec![true, true, true, true, true, true, true, true, false]
        );
    }

    #[test]
    fn line_mask_tracks_inline_cfg_test_items_and_resumes_production() {
        let lines = [
            "pub fn prod_before() {}",
            "#[cfg(test)]",
            "pub(super) fn helper(",
            "    x: usize,",
            ") -> Result<(), ()> {",
            "    let _ = \"}\";",
            "    Ok(())",
            "}",
            "pub fn prod_after() {}",
            "#[cfg(test)] mod external_tests;",
            "pub fn prod_after_semicolon() {}",
        ];
        assert_eq!(
            CfgTestTracker::cfg_test_line_mask(&lines),
            vec![false, true, true, true, true, true, true, true, false, true, false]
        );
    }

    #[test]
    fn nested_cfg_test_does_not_close_outer_test_module_early() {
        let lines = [
            "#[cfg(test)]",
            "mod tests {",
            "    #[cfg(test)]",
            "    fn nested_helper() {}",
            "    fn actual_test() {}",
            "}",
            "pub fn prod_after() {}",
        ];
        assert_eq!(
            CfgTestTracker::cfg_test_line_mask(&lines),
            vec![true, true, true, true, true, true, false]
        );
    }

    #[test]
    fn repo_mask_rejects_traversal_absolute_and_drive_paths_and_reads_safe_rs() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("repo");
        let outside = tmp.path().join("outside.rs");
        std::fs::create_dir_all(repo.join("src")).unwrap();
        std::fs::write(&outside, "#[cfg(test)]\nmod tests {}\n").unwrap();
        std::fs::write(
            repo.join("src/lib.rs"),
            "pub fn prod() {}\n#[cfg(test)]\nmod tests {\n    fn helper() {}\n}\n",
        )
        .unwrap();

        for unsafe_path in [
            "",
            "/dev/null",
            "/etc/passwd",
            "/abs/src/lib.rs",
            "\\unc\\share\\lib.rs",
            "C:\\repo\\src\\lib.rs",
            "C:/repo/src/lib.rs",
            "../outside.rs",
            "src/../../outside.rs",
            "src/./lib.rs",
            "src//lib.rs",
            "src/lib.txt",
            "src/lib.rs\0.rs",
        ] {
            assert!(!is_safe_relative_rs_path(unsafe_path), "{unsafe_path:?} must be rejected");
            assert!(
                load_repo_rs_cfg_test_mask(Some(&repo), unsafe_path).is_empty(),
                "must not read unsafe path {unsafe_path:?}"
            );
        }

        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&outside, repo.join("src/escape_link.rs")).unwrap();
            assert!(
                load_repo_rs_cfg_test_mask(Some(&repo), "src/escape_link.rs").is_empty(),
                "symlink escaping repo root must be rejected"
            );
        }

        let mask = load_repo_rs_cfg_test_mask(Some(&repo), "src/lib.rs");
        assert_eq!(mask, vec![false, true, true, true, true]);
        assert!(load_repo_rs_cfg_test_mask(None, "src/lib.rs").is_empty());
        assert!(load_repo_rs_cfg_test_mask(Some(&repo), "src/missing.rs").is_empty());
    }

    #[test]
    fn multiline_strings_raw_strings_and_block_comments_do_not_exit_cfg_test() {
        let lines = [
            "#[cfg(test)]",
            "mod tests {",
            r#"    fn multiline_test() {"#,
            r#"        let diff = "\"#,
            r#"if !name.ends_with(\".tmp\") {"#,
            r#"}"#,
            r#"#[cfg(test)]"#,
            "        \";",
            r##"        let raw = r#""##,
            r#"}}}}"#,
            r##"        "#;"##,
            r#"        /*"#,
            r#"        }}}}"#,
            r#"        */"#,
            r#"        let still_in_test = 1;"#,
            r#"    }"#,
            r#"}"#,
            "pub fn prod_after() {}",
        ];
        assert_eq!(
            CfgTestTracker::cfg_test_line_mask(&lines),
            vec![
                true, true, true, true, true, true, true, true, true, true, true, true, true, true,
                true, true, true, false
            ]
        );
    }
}
