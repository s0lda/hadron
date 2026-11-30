//! SSOT tracking for `#[cfg(test)]` items and modules in Rust files and unified diffs.
//!
//! Tracks brace depth while skipping string literals, raw strings, char literals,
//! and comments so inline `#[cfg(test)]` items/modules never suppress rules or
//! symbol scanning for production code appearing below them.

/// Count opening `{` and closing `}` braces in `line` outside string/char literals and comments.
pub(crate) fn count_code_braces(line: &str) -> (usize, usize) {
    let mut opens = 0usize;
    let mut closes = 0usize;
    let mut chars = line.chars().peekable();
    let mut in_string = false;

    while let Some(c) = chars.next() {
        if in_string {
            if c == '\\' {
                let _ = chars.next();
            } else if c == '"' {
                in_string = false;
            }
            continue;
        }
        match c {
            '/' if chars.peek() == Some(&'/') => break,
            '/' if chars.peek() == Some(&'*') => {
                let _ = chars.next();
                while let Some(bc) = chars.next() {
                    if bc == '*' && chars.peek() == Some(&'/') {
                        let _ = chars.next();
                        break;
                    }
                }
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
                    while let Some(rc) = chars.next() {
                        if rc == '"' {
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
                                break;
                            }
                        }
                    }
                }
            }
            '"' => in_string = true,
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
    }

    pub(crate) fn enter_hunk_context(&mut self, ctx: &str) {
        if ctx.contains("mod tests") || ctx.contains("fn test_") {
            self.in_cfg_test = true;
            self.brace_depth = 1;
            self.saw_open_brace = true;
            self.pending = false;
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
        if !self.in_cfg_test {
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
        if !self.in_cfg_test {
            return;
        }
        let scan_trimmed = brace_scan_text.trim();
        if scan_trimmed.is_empty() {
            return;
        }
        let (opens, closes) = count_code_braces(brace_scan_text);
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
}
