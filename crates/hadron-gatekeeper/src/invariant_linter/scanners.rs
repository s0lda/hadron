//! Lexical scanners, comment/string strippers, and token helpers for [`super::InvariantLinter`].

pub(super) fn is_comment_line(trimmed: &str) -> bool {
    trimmed.starts_with("//") || trimmed.starts_with("/*") || trimmed.starts_with('*')
}

pub(super) fn is_fn_boundary(trimmed: &str) -> bool {
    trimmed.starts_with("fn ")
        || trimmed.starts_with("pub fn ")
        || trimmed.starts_with("pub(crate) fn ")
        || trimmed.starts_with("pub(super) fn ")
        || trimmed.starts_with("async fn ")
        || trimmed.starts_with("pub async fn ")
        || trimmed.starts_with("pub(crate) async fn ")
        || trimmed.starts_with("pub(super) async fn ")
}

pub(super) fn is_ui_render_signature(text: &str) -> bool {
    text.contains("fn render")
        || text.contains("&mut Window")
        || text.contains("Context<Self>")
}

pub(super) fn is_background_offload_marker(trimmed: &str) -> bool {
    trimmed.contains("background_executor")
        || trimmed.contains("field_write_queue.enqueue")
        || trimmed.contains("spawn_background_command_notice")
}

pub(super) fn has_event_handler_opener(trimmed: &str) -> bool {
    trimmed.contains(".on_click(")
        || trimmed.contains(".on_mouse_down(")
        || trimmed.contains(".on_mouse_up(")
        || trimmed.contains(".on_key_down(")
        || trimmed.contains("cx.listener(")
}

pub(super) fn has_window_state_hook(trimmed: &str) -> bool {
    trimmed.contains("use_state(") || trimmed.contains("use_keyed_state(")
}

pub(super) fn replace_ident_boundary_token(
    haystack: &str,
    needle: &str,
    replacement: &str,
) -> String {
    let mut out = String::with_capacity(haystack.len());
    let mut rest = haystack;
    while let Some(idx) = rest.find(needle) {
        let preceded_by_ident = idx > 0
            && rest[..idx]
                .chars()
                .next_back()
                .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_');
        if preceded_by_ident {
            let end = idx + needle.len();
            out.push_str(&rest[..end]);
            rest = &rest[end..];
        } else {
            out.push_str(&rest[..idx]);
            out.push_str(replacement);
            rest = &rest[idx + needle.len()..];
        }
    }
    out.push_str(rest);
    out
}

pub(super) fn contains_ident_token(haystack: &str, needle: &str) -> bool {
    let mut search = haystack;
    while let Some(idx) = search.find(needle) {
        let preceded_by_ident = idx > 0
            && search[..idx]
                .chars()
                .next_back()
                .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_');
        if !preceded_by_ident {
            return true;
        }
        search = &search[idx + needle.len()..];
    }
    false
}

pub(super) fn contains_exact_ident(haystack: &str, needle: &str) -> bool {
    let mut offset = 0usize;
    while let Some(rel) = haystack[offset..].find(needle) {
        let idx = offset + rel;
        let end = idx + needle.len();
        let prev_is_ident = idx > 0
            && haystack[..idx]
                .chars()
                .next_back()
                .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_');
        let next_is_ident = haystack[end..]
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_');
        if !prev_is_ident && !next_is_ident {
            return true;
        }
        offset = idx + needle.len();
    }
    false
}

pub(super) fn has_static_item_keyword(code: &str) -> bool {
    let mut offset = 0usize;
    while let Some(rel) = code[offset..].find("static") {
        let idx = offset + rel;
        let end = idx + "static".len();
        let prev = code[..idx].chars().next_back();
        let prev_blocks = prev.is_some_and(|c| c.is_ascii_alphanumeric() || c == '_' || c == '\'');
        let next_blocks = code[end..]
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_');
        if !prev_blocks && !next_blocks {
            return true;
        }
        offset = end;
    }
    false
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum StringMode {
    Keep,
    Drop,
    MaskWithSpaces,
}

fn push_string_char(out: &mut String, ch: char, mode: StringMode) {
    match mode {
        StringMode::Keep => out.push(ch),
        StringMode::Drop => {}
        StringMode::MaskWithSpaces => {
            for _ in 0..ch.len_utf8() {
                out.push(' ');
            }
        }
    }
}

/// Strip comments (`//`, inline `/* ... */`) from a single source line while preserving
/// string and char literals so allowlisted string arguments remain inspectable.
pub(super) fn strip_line_comments_only(line: &str) -> String {
    strip_line_impl(line, StringMode::Keep)
}

/// Strip comments (`//`, inline `/* ... */`) and string literals (`"..."`, `r#"..."#`)
/// from a single source line so prose/changelog mentions never trigger code token guards.
pub(super) fn strip_line_comments_and_strings(line: &str) -> String {
    strip_line_impl(line, StringMode::Drop)
}

/// Strip comments (`//`, inline `/* ... */`) and replace string/char literal bytes with
/// ASCII spaces so output stays byte-aligned with [`strip_line_comments_only`].
pub(super) fn mask_line_comments_and_strings(line: &str) -> String {
    strip_line_impl(line, StringMode::MaskWithSpaces)
}

fn strip_line_impl(line: &str, mode: StringMode) -> String {
    let mut out = String::with_capacity(line.len());
    let mut chars = line.chars().peekable();
    let mut in_string = false;

    while let Some(c) = chars.next() {
        if in_string {
            push_string_char(&mut out, c, mode);
            if c == '\\' {
                if let Some(esc) = chars.next() {
                    push_string_char(&mut out, esc, mode);
                }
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
                    push_string_char(&mut out, c, mode);
                    for _ in 0..=hashes {
                        if let Some(ch) = chars.next() {
                            push_string_char(&mut out, ch, mode);
                        }
                    }
                    while let Some(rc) = chars.next() {
                        push_string_char(&mut out, rc, mode);
                        if rc == '"' {
                            let mut end_lookahead = chars.clone();
                            let mut matched = 0usize;
                            while matched < hashes && end_lookahead.peek() == Some(&'#') {
                                let _ = end_lookahead.next();
                                matched += 1;
                            }
                            if matched == hashes {
                                for _ in 0..hashes {
                                    if let Some(ch) = chars.next() {
                                        push_string_char(&mut out, ch, mode);
                                    }
                                }
                                break;
                            }
                        }
                    }
                } else {
                    out.push(c);
                }
            }
            '\'' => {
                // Skip Rust character literals (`'a'`, `'"'`, `'\''`) without consuming lifetimes (`'a`).
                let mut lookahead = chars.clone();
                let mut consumed = 0usize;
                match lookahead.next() {
                    Some('\\') => {
                        if lookahead.next().is_some() && lookahead.next() == Some('\'') {
                            consumed = 3;
                        }
                    }
                    Some(ch) if ch != '\'' => {
                        if lookahead.next() == Some('\'') {
                            consumed = 2;
                        }
                    }
                    _ => {}
                }
                if consumed > 0 {
                    push_string_char(&mut out, c, mode);
                    for _ in 0..consumed {
                        if let Some(ch) = chars.next() {
                            push_string_char(&mut out, ch, mode);
                        }
                    }
                } else {
                    out.push(c);
                }
            }
            '"' => {
                in_string = true;
                push_string_char(&mut out, c, mode);
            }
            _ => out.push(c),
        }
    }
    out
}

pub(super) fn scan_rust_literal_end(s: &str, idx: usize) -> Option<usize> {
    let rest = &s[idx..];
    if rest.starts_with('"') {
        let mut chars = rest[1..].char_indices();
        while let Some((off, ch)) = chars.next() {
            if ch == '\\' {
                let _ = chars.next();
            } else if ch == '"' {
                return Some(idx + 1 + off + 1);
            }
        }
        return Some(s.len());
    }
    let preceded_by_ident = idx > 0
        && s[..idx]
            .chars()
            .next_back()
            .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_');
    if !preceded_by_ident && rest.starts_with('r') {
        let after_r = &rest[1..];
        let hashes = after_r.bytes().take_while(|&b| b == b'#').count();
        if after_r.as_bytes().get(hashes) == Some(&b'"') {
            let body_start = idx + 1 + hashes + 1;
            let body = &s[body_start..];
            let mut pos = 0;
            while let Some(q) = body[pos..].find('"') {
                let abs_q = body_start + pos + q;
                let after_q = &s[abs_q + 1..];
                if after_q.bytes().take(hashes).filter(|&b| b == b'#').count() == hashes {
                    return Some(abs_q + 1 + hashes);
                }
                pos += q + 1;
            }
            return Some(s.len());
        }
    }
    if rest.starts_with('\'') {
        let mut chars = rest[1..].chars();
        match chars.next() {
            Some('\\') => {
                if let Some(esc) = chars.next() {
                    if chars.next() == Some('\'') {
                        return Some(idx + 2 + esc.len_utf8() + 1);
                    }
                }
            }
            Some(ch) if ch != '\'' => {
                if chars.next() == Some('\'') {
                    return Some(idx + 1 + ch.len_utf8() + 1);
                }
            }
            _ => {}
        }
    }
    None
}

pub(super) fn find_matching_delim(s: &str, open_idx: usize, open: u8, close: u8) -> Option<usize> {
    let bytes = s.as_bytes();
    if bytes.get(open_idx) != Some(&open) {
        return None;
    }
    let mut depth = 0usize;
    let mut i = open_idx;
    while i < bytes.len() {
        if let Some(end) = scan_rust_literal_end(s, i) {
            i = end;
            continue;
        }
        if bytes[i] == open {
            depth += 1;
        } else if bytes[i] == close {
            depth = depth.saturating_sub(1);
            if depth == 0 {
                return Some(i);
            }
        }
        i += s[i..].chars().next().map_or(1, char::len_utf8);
    }
    None
}

pub(super) fn split_top_level_comma_items(inner: &str) -> Vec<&str> {
    let bytes = inner.as_bytes();
    let mut items = Vec::new();
    let mut start = 0usize;
    let mut paren = 0usize;
    let mut brace = 0usize;
    let mut bracket = 0usize;
    let mut i = 0usize;
    while i < bytes.len() {
        if let Some(end) = scan_rust_literal_end(inner, i) {
            i = end;
            continue;
        }
        match bytes[i] {
            b'(' => paren += 1,
            b')' => paren = paren.saturating_sub(1),
            b'{' => brace += 1,
            b'}' => brace = brace.saturating_sub(1),
            b'[' => bracket += 1,
            b']' => bracket = bracket.saturating_sub(1),
            b',' if paren == 0 && brace == 0 && bracket == 0 => {
                let item = inner[start..i].trim();
                if !item.is_empty() {
                    items.push(item);
                }
                start = i + 1;
            }
            _ => {}
        }
        i += inner[i..].chars().next().map_or(1, char::len_utf8);
    }
    let tail = inner[start..].trim();
    if !tail.is_empty() {
        items.push(tail);
    }
    items
}

pub(super) fn strip_string_expr_wrappers(expr: &str) -> &str {
    let mut s = expr.trim();
    loop {
        let next = s.strip_prefix('&').map(str::trim).unwrap_or(s);
        if next.len() != s.len() {
            s = next;
            continue;
        }
        if s.starts_with('(')
            && s.ends_with(')')
            && find_matching_delim(s, 0, b'(', b')') == Some(s.len() - 1)
        {
            s = s[1..s.len() - 1].trim();
            continue;
        }
        break;
    }
    for suffix in [".to_string()", ".to_owned()", ".into()", ".as_str()"] {
        if let Some(stripped) = s.strip_suffix(suffix) {
            return stripped.trim();
        }
    }
    s
}

pub(super) fn extract_quoted_string_literal(expr: &str) -> Option<&str> {
    let core = strip_string_expr_wrappers(expr);
    if core.len() >= 2 && core.starts_with('"') && core.ends_with('"') {
        Some(&core[1..core.len() - 1])
    } else {
        None
    }
}

pub(super) fn is_exact_string_literal(expr: &str, expected: &str) -> bool {
    let core = strip_string_expr_wrappers(expr);
    core.len() == expected.len() + 2
        && core.starts_with('"')
        && core.ends_with('"')
        && &core[1..core.len() - 1] == expected
}

pub(super) fn is_static_string_expr(expr: &str) -> bool {
    let core = strip_string_expr_wrappers(expr);
    !core.is_empty()
        && (core.starts_with('"') || core.starts_with('r'))
        && scan_rust_literal_end(core, 0) == Some(core.len())
}

pub(super) fn strip_rust_visibility_prefix(s: &str) -> &str {
    let s = s.trim_start();
    let Some(after_pub) = s.strip_prefix("pub") else {
        return s;
    };
    if let Some(rest) = after_pub.strip_prefix('(') {
        if let Some(close) = find_matching_delim(after_pub, 0, b'(', b')') {
            return after_pub[close + 1..].trim_start();
        }
        return rest.trim_start();
    }
    if after_pub.starts_with(char::is_whitespace) {
        return after_pub.trim_start();
    }
    s
}

/// Strip an unquoted trailing `# ...` comment from a POSIX/bash line.
pub(super) fn strip_shell_comment(line: &str) -> &str {
    let bytes = line.as_bytes();
    let mut in_single = false;
    let mut in_double = false;
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if in_single {
            if b == b'\'' {
                in_single = false;
            }
            i += 1;
            continue;
        }
        if in_double {
            if b == b'\\' && i + 1 < bytes.len() {
                i += 2;
                continue;
            }
            if b == b'"' {
                in_double = false;
            }
            i += 1;
            continue;
        }
        match b {
            b'\\' if i + 1 < bytes.len() => {
                i += 2;
                continue;
            }
            b'\'' => in_single = true,
            b'"' => in_double = true,
            b'#' if i == 0
                || bytes[i - 1].is_ascii_whitespace()
                || matches!(bytes[i - 1], b';' | b'&' | b'|' | b'(') =>
            {
                return &line[..i];
            }
            _ => {}
        }
        i += 1;
    }
    line
}
