//! Rule-specific pattern detectors and stateful multi-line trackers for [`super::InvariantLinter`].

use super::paths::{is_backend_wait_exempt_path, is_safe_relative_sh_path};
use super::scanners::{
    contains_exact_ident, contains_ident_token, extract_quoted_string_literal,
    find_matching_delim, has_static_item_keyword, is_exact_string_literal, is_static_string_expr,
    mask_line_comments_and_strings, replace_ident_boundary_token, scan_rust_literal_end,
    split_top_level_comma_items, strip_line_comments_and_strings, strip_line_comments_only,
    strip_rust_visibility_prefix, strip_shell_comment, strip_string_expr_wrappers,
};
use super::{push_unless_waived, InvariantViolation};

pub(super) const CANVAS_SIZING_GUARD_RULE: &str = "GPUI Canvas Explicit Sizing Guard";
pub(super) const CHAMBER_RENDER_GLOBAL_ATOMIC_RULE: &str = "Chamber Render Global AtomicBool Guard";
pub(super) const CHAMBER_CANVAS_MOUSEUP_DESELECT_RULE: &str = "Chamber Canvas MouseUp Deselect Guard";
pub(super) const SHELL_PIPEFAIL_GREP_Q_RULE: &str = "Shell Pipefail Grep-Q SIGPIPE Guard";
pub(super) const TEST_FLOCK_UNLOCK_RULE: &str = "Test Flock Unlock Guard";
pub(super) const COMMANDS_DOCS_PARITY_RULE: &str = "CommandsDocsParityGuard";
pub(super) const UNBOUNDED_STREAM_READ_RULE: &str = "Unbounded Stream Read Guard";
pub(super) const TOKIO_NOTIFY_WAITERS_RULE: &str = "Tokio Notify::notify_waiters Guard";
pub(super) const BOUNDED_HTTP_CLIENT_RULE: &str = "Bounded Http Client Guard";
pub(super) const BOUNDED_FILE_READ_RULE: &str = "Bounded File Read Guard";
pub(super) const SSOT_ATOMIC_WRITE_RULE: &str = "SSOT Atomic Write Guard";
pub(super) const RAW_LOCKFILE_CREATE_NEW_RULE: &str = "Raw Lockfile create_new Guard";
pub(super) const FORGE_ROOT_JAIL_RULE: &str = "Forge Root Jail Guard";

/// Blocks raw unbounded `std::fs::read_to_string(`, `fs::read_to_string(`,
/// `std::fs::read(`, `fs::read(`, `tokio::fs::read_to_string(`, and `tokio::fs::read(`
/// in production Rust code. Use `hadron_lattice::json_store::{read_bounded_utf8, read_bounded_bytes}`
/// (or `File::open` + `.take(max + 1)`). Exempts comments/strings, literal `"/proc/..."`
/// pseudo-file reads without `..`, `#[cfg(test)]`, and `hadron-allow(bounded-file-read-guard)`.
pub(super) fn has_unbounded_file_read_call(trimmed: &str) -> bool {
    const PATTERNS: [&str; 6] = [
        concat!("std::fs::read_to_", "string("),
        concat!("tokio::fs::read_to_", "string("),
        concat!("fs::read_to_", "string("),
        concat!("std::fs::", "read("),
        concat!("tokio::fs::", "read("),
        concat!("fs::", "read("),
    ];
    let code_masked = mask_line_comments_and_strings(trimmed);
    let code_no_comments = strip_line_comments_only(trimmed);
    debug_assert_eq!(code_masked.len(), code_no_comments.len());

    let bytes = code_masked.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        let mut matched_len: Option<usize> = None;
        for pat in PATTERNS {
            if code_masked[i..].starts_with(pat) {
                let prev_is_ident = i > 0
                    && code_masked[..i]
                        .chars()
                        .next_back()
                        .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_');
                if !prev_is_ident {
                    matched_len = Some(pat.len());
                    break;
                }
            }
        }
        if let Some(pat_len) = matched_len {
            let open_paren = i + pat_len - 1;
            let is_proc_literal = find_matching_delim(&code_no_comments, open_paren, b'(', b')')
                .map(|close_paren| &code_no_comments[open_paren + 1..close_paren])
                .and_then(extract_quoted_string_literal)
                .is_some_and(|s| s.starts_with("/proc/") && !s.contains(".."));
            if !is_proc_literal {
                return true;
            }
            i += pat_len;
            continue;
        }
        i += code_masked[i..].chars().next().map_or(1, char::len_utf8);
    }
    false
}

/// Blocks bare unbounded `reqwest` clients/helpers (`reqwest::Client::new()`,
/// `reqwest::Client::default()`, `reqwest::blocking::Client::new()`,
/// `reqwest::blocking::Client::default()`, `reqwest::get()`, `reqwest::blocking::get()`)
/// in production Rust code. Use `reqwest::Client::builder()` (or `blocking::Client::builder()`)
/// with explicit `connect_timeout` / `read_timeout` / `timeout`.
pub(super) fn has_unbounded_http_client_call(trimmed: &str) -> bool {
    const PATTERNS: [&str; 6] = [
        concat!("reqwest::Client::", "new("),
        concat!("reqwest::Client::", "default("),
        concat!("reqwest::blocking::Client::", "new("),
        concat!("reqwest::blocking::Client::", "default("),
        concat!("reqwest::", "get("),
        concat!("reqwest::blocking::", "get("),
    ];
    let code = strip_line_comments_and_strings(trimmed);
    PATTERNS.iter().any(|pat| contains_ident_token(&code, pat))
}

/// Blocks `.notify_waiters()` in production Rust code because it drops wakeups
/// when fired before `.notified().await` is registered; use `notify_one()` or
/// `tokio::sync::watch::channel` instead.
pub(super) fn has_notify_waiters_call(trimmed: &str) -> bool {
    const CALL: &str = concat!(".notify_", "waiters(");
    let code = strip_line_comments_and_strings(trimmed);
    code.contains(CALL)
}

pub(super) fn has_window_zoom_window_call(trimmed: &str) -> bool {
    let code = strip_line_comments_and_strings(trimmed);
    code.contains(".zoom_window(")
}

fn is_bare_input_conflicting_keystroke(key: &str) -> bool {
    let k = key.trim().to_ascii_lowercase();
    if k.is_empty() || k.contains('-') || k == "escape" || k == "tab" {
        return false;
    }
    if k.starts_with('f') && k.len() >= 2 && k[1..].bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }
    k.len() == 1
        || matches!(
            k.as_str(),
            "up" | "down" | "left" | "right" | "enter" | "space" | "backspace" | "delete"
        )
}

fn is_raw_rail_context_const(expr: &str) -> bool {
    let core = strip_string_expr_wrappers(expr);
    let ident = core.rsplit("::").next().unwrap_or(core).trim();
    if ident.is_empty()
        || !ident
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_')
    {
        return false;
    }
    if ident.contains("BINDING") {
        return false;
    }
    ident == "RAIL_CONTEXT"
        || ident.ends_with("_RAIL_CONTEXT")
        || ident.ends_with("_KEY_CONTEXT")
}

/// Detect `const *_BINDING_CONTEXT: &str = "...Rail"` declarations that omit `!Input`.
fn has_unguarded_rail_binding_context_const(code: &str) -> bool {
    let decl = strip_rust_visibility_prefix(code);
    let Some(after_const) = decl.strip_prefix("const") else {
        return false;
    };
    if !after_const.starts_with(char::is_whitespace) {
        return false;
    }
    let rest = after_const.trim_start();
    let ident_len = rest
        .bytes()
        .take_while(|b| b.is_ascii_alphanumeric() || *b == b'_')
        .count();
    if ident_len == 0 {
        return false;
    }
    let ident = &rest[..ident_len];
    if !ident.ends_with("_BINDING_CONTEXT") {
        return false;
    }
    let Some((_, rhs)) = rest[ident_len..].split_once('=') else {
        return false;
    };
    let rhs = rhs.trim().trim_end_matches(';').trim();
    let Some(predicate) = extract_quoted_string_literal(rhs) else {
        return false;
    };
    predicate.contains("Rail") && !predicate.contains("!Input")
}

/// Detect added production bare-key `KeyBinding::new("<key>", ..., Some("...Rail" | <RAW_RAIL_CONST>))`
/// calls or `const *_BINDING_CONTEXT = "...Rail"` declarations that omit `!Input` (hijacking nested text inputs).
pub(super) fn has_unguarded_rail_bare_key_binding(trimmed: &str) -> bool {
    let code = strip_line_comments_only(trimmed);
    if has_unguarded_rail_binding_context_const(&code) {
        return true;
    }
    if !code.contains("KeyBinding::new(") {
        return false;
    }
    let bytes = code.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if let Some(end) = scan_rust_literal_end(&code, i) {
            i = end;
            continue;
        }
        if code[i..].starts_with("KeyBinding::new(") {
            let open_paren = i + "KeyBinding::new".len();
            if let Some(close_paren) = find_matching_delim(&code, open_paren, b'(', b')') {
                let args = split_top_level_comma_items(&code[open_paren + 1..close_paren]);
                if args.len() == 3 {
                    if let Some(keystroke) = extract_quoted_string_literal(args[0]) {
                        if is_bare_input_conflicting_keystroke(keystroke) {
                            let ctx_arg = args[2].trim();
                            if let Some(inner) =
                                ctx_arg.strip_prefix("Some(").and_then(|s| s.strip_suffix(')'))
                            {
                                let inner = inner.trim();
                                if let Some(predicate) = extract_quoted_string_literal(inner) {
                                    if predicate.contains("Rail") && !predicate.contains("!Input") {
                                        return true;
                                    }
                                } else if is_raw_rail_context_const(inner) {
                                    return true;
                                }
                            }
                        }
                    }
                }
                i = close_paren + 1;
                continue;
            }
        }
        i += code[i..].chars().next().map_or(1, char::len_utf8);
    }
    false
}

pub(super) fn has_raw_git_or_gh_command(trimmed: &str) -> bool {
    const RAW_GIT: &str = concat!("Command::new(\"", "git", "\")");
    const RAW_GH: &str = concat!("Command::new(\"", "gh", "\")");
    trimmed.contains(RAW_GIT) || trimmed.contains(RAW_GH)
}

fn scrub_non_subprocess_status(code: &str) -> String {
    const ALLOWLISTED_STATUS_RECEIVERS: [&str; 8] = [
        "audio_intercom.status()",
        "intercom.status()",
        "bridge.status()",
        "response.status()",
        "resp.status()",
        "acc.status()",
        "output.status()",
        "out.status()",
    ];
    let mut scrubbed = code.to_string();
    for pat in ALLOWLISTED_STATUS_RECEIVERS {
        scrubbed = replace_ident_boundary_token(&scrubbed, pat, "__NON_SUBPROCESS_STATUS__");
    }
    scrubbed
}

pub(super) fn has_ui_subprocess_call(trimmed: &str) -> bool {
    const CMD_NEW: &str = concat!("Command::", "new(");
    const GIT_CMD: &str = concat!("git_", "command(");
    const WSL_CMD: &str = concat!("wsl_aware_", "command(");
    const HIDDEN_PS: &str = concat!("hidden_", "powershell_");
    const WSL_DISTROS: &str = concat!("list_installed_wsl_", "distros(");
    const DETECT_SANDBOX: &str = concat!("detect_sandbox_platform_", "for_path(");
    const DETECT_DISPLAY: &str = concat!("detect_display_", "environment(");
    let code = strip_line_comments_and_strings(trimmed);
    let scrubbed = scrub_non_subprocess_status(&code);
    scrubbed.contains(CMD_NEW)
        || contains_ident_token(&scrubbed, GIT_CMD)
        || contains_ident_token(&scrubbed, WSL_CMD)
        || contains_ident_token(&scrubbed, HIDDEN_PS)
        || contains_ident_token(&scrubbed, WSL_DISTROS)
        || contains_ident_token(&scrubbed, DETECT_SANDBOX)
        || contains_ident_token(&scrubbed, DETECT_DISPLAY)
        || scrubbed.contains(".output()")
        || scrubbed.contains(".status()")
}

fn has_sync_wait_with_output(code: &str) -> bool {
    const NEEDLE: &str = ".wait_with_output(";
    let mut rest = code;
    while let Some(idx) = rest.find(NEEDLE) {
        let after = &rest[idx + NEEDLE.len()..];
        let is_awaited = after
            .trim_start()
            .strip_prefix(')')
            .map(|tail| {
                let t = tail.trim_start();
                t.strip_prefix(".await").is_some_and(|after_await| {
                    after_await
                        .chars()
                        .next()
                        .is_none_or(|c| !c.is_ascii_alphanumeric() && c != '_')
                })
            })
            .unwrap_or(false);
        if !is_awaited {
            return true;
        }
        rest = after;
    }
    false
}

/// Returns `true` when the `.wait()` call spanning `wait_idx..=close_paren_idx` is
/// passed directly as the future argument of `tokio::time::timeout(..., <expr>.wait()).await`.
/// Rejects sibling statements (`tokio::time::timeout(d, fut).await; child.wait()?;`),
/// unawaited `async { child.wait() }` blocks, and missing `.await`.
fn is_direct_tokio_timeout_await(code: &str, wait_idx: usize, close_paren_idx: usize) -> bool {
    let after_wait = code[close_paren_idx + 1..].trim_start();
    let Some(after_timeout_close) = after_wait.strip_prefix(')') else {
        return false;
    };
    let is_timeout_awaited = after_timeout_close
        .trim_start()
        .strip_prefix(".await")
        .is_some_and(|tail| {
            tail.chars()
                .next()
                .is_none_or(|c| !c.is_ascii_alphanumeric() && c != '_')
        });
    if !is_timeout_awaited {
        return false;
    }
    let prefix = &code[..wait_idx];
    let bytes = prefix.as_bytes();
    let mut paren_depth: i32 = 0;
    let mut brace_depth: i32 = 0;
    let mut i = bytes.len();
    while i > 0 {
        i -= 1;
        match bytes[i] {
            b')' => paren_depth += 1,
            b'(' => {
                if paren_depth == 0 {
                    if brace_depth != 0 {
                        return false;
                    }
                    let callee = prefix[..i].trim_end();
                    return callee.ends_with("tokio::time::timeout")
                        && callee
                            .strip_suffix("tokio::time::timeout")
                            .and_then(|before| before.chars().next_back())
                            .is_none_or(|c| !c.is_ascii_alphanumeric() && c != '_');
                }
                paren_depth -= 1;
            }
            b'}' => brace_depth += 1,
            b'{' => {
                if brace_depth == 0 {
                    return false;
                }
                brace_depth -= 1;
            }
            b';' if paren_depth == 0 && brace_depth == 0 => return false,
            _ => {}
        }
    }
    false
}

fn has_sync_wait(code: &str) -> bool {
    if code.contains("tokio::join!") || code.contains("tokio::try_join!") {
        return false;
    }
    const ALLOWLISTED_WAIT_RECEIVERS: [&str; 3] =
        ["barrier.wait(", "ready.wait(", "server_ready.wait("];
    let mut scrubbed = code.to_string();
    for pat in ALLOWLISTED_WAIT_RECEIVERS {
        scrubbed = replace_ident_boundary_token(&scrubbed, pat, "__NON_SUBPROCESS_WAIT__(");
    }
    const NEEDLE: &str = ".wait(";
    let mut offset = 0usize;
    while let Some(rel) = scrubbed[offset..].find(NEEDLE) {
        let wait_idx = offset + rel;
        let after_open = wait_idx + NEEDLE.len();
        let after = &scrubbed[after_open..];
        let trimmed_after = after.trim_start();
        // Only zero-arg `.wait()` matches `Child::wait()` (ignores `Condvar::wait(guard)`).
        if let Some(tail) = trimmed_after.strip_prefix(')') {
            let ws_len = after.len() - trimmed_after.len();
            let close_paren_idx = after_open + ws_len;
            let t = tail.trim_start();
            let is_awaited = t.strip_prefix(".await").is_some_and(|after_await| {
                after_await
                    .chars()
                    .next()
                    .is_none_or(|c| !c.is_ascii_alphanumeric() && c != '_')
            });
            if !is_awaited && !is_direct_tokio_timeout_await(&scrubbed, wait_idx, close_paren_idx) {
                return true;
            }
        }
        offset = after_open;
    }
    false
}

pub(super) fn has_backend_unbounded_subprocess_call(path: &str, trimmed: &str) -> bool {
    let code = strip_line_comments_and_strings(trimmed);
    let scrubbed = scrub_non_subprocess_status(&code);
    scrubbed.contains(".output()")
        || scrubbed.contains(".status()")
        || has_sync_wait_with_output(&scrubbed)
        || (!is_backend_wait_exempt_path(path) && has_sync_wait(&scrubbed))
}

pub(super) fn has_raw_powershell_command(trimmed: &str) -> bool {
    const RAW_PS_LOWER: &str = concat!("command::new(\"", "powershell");
    trimmed.to_ascii_lowercase().contains(RAW_PS_LOWER)
}

pub(super) fn has_available_parallelism(trimmed: &str) -> bool {
    let code = strip_line_comments_and_strings(trimmed);
    contains_ident_token(&code, "available_parallelism(")
}

pub(super) fn has_silent_persistence_error_drop(trimmed: &str) -> bool {
    const LET_DISCARD: &str = concat!("let ", "_ =");
    const SECRET_SET: &str = concat!("secret_store.", "set(");
    const SECRET_DELETE: &str = concat!("secret_store.", "delete(");
    const SAVE_TASK_MD: &str = concat!("ScheduleRegistry::", "save_task_markdown(");
    const REG_SAVE: &str = concat!("reg.", "save(");
    const REGISTRY_SAVE: &str = concat!("registry.", "save(");
    const SAVE_TEAM: &str = concat!("save_team", "(");
    const CONFIG_SAVE: &str = concat!("config::", "save(");
    const SAVE_TO: &str = concat!(".save_", "to(");
    const SAVE_CUSTOM_THEME: &str = concat!("save_custom_theme_", "to_dir(");
    const DISK_CACHE_SAVE: &str = concat!("disk_cache.", "save(");
    const SAVE_TO_FILE: &str = concat!(".save_to_", "file(");
    const SAVE_TO_PATH: &str = concat!(".save_to_", "path(");
    const QUOTA_SAVE: &str = concat!("quota::", "save(");
    const PROMPT_COST_SAVE: &str = concat!("prompt_cost::", "save(");
    const WRITE_JSON_ATOMIC: &str = concat!("write_json_", "atomic(");
    const WRITE_TEXT_ATOMIC: &str = concat!("write_text_", "atomic(");
    const WRITE_NUCLEUS_LESSON: &str = concat!("write_nucleus_", "lesson(");
    let code = strip_line_comments_and_strings(trimmed);
    code.contains(LET_DISCARD)
        && (code.contains(SECRET_SET)
            || code.contains(SECRET_DELETE)
            || code.contains(SAVE_TASK_MD)
            || code.contains(REG_SAVE)
            || code.contains(REGISTRY_SAVE)
            || code.contains(SAVE_TEAM)
            || code.contains(CONFIG_SAVE)
            || code.contains(SAVE_TO)
            || code.contains(SAVE_CUSTOM_THEME)
            || code.contains(DISK_CACHE_SAVE)
            || code.contains(SAVE_TO_FILE)
            || code.contains(SAVE_TO_PATH)
            || code.contains(QUOTA_SAVE)
            || code.contains(PROMPT_COST_SAVE)
            || code.contains(WRITE_JSON_ATOMIC)
            || code.contains(WRITE_TEXT_ATOMIC)
            || code.contains(WRITE_NUCLEUS_LESSON))
}

pub(super) fn update_absolute_chain_on_line(
    trimmed: &str,
    in_absolute_chain: &mut bool,
) -> bool {
    let mut triggered = false;
    let mut i = 0;
    let bytes = trimmed.as_bytes();
    while i < bytes.len() {
        let rest = &trimmed[i..];
        if rest.starts_with(".absolute()") {
            *in_absolute_chain = true;
            i += ".absolute()".len();
            continue;
        }
        if rest.starts_with(".relative()") {
            if *in_absolute_chain {
                triggered = true;
            }
            *in_absolute_chain = false;
            i += ".relative()".len();
            continue;
        }
        if rest.starts_with(".child(")
            || rest.starts_with(".children(")
            || rest.starts_with("div(")
            || rest.starts_with("h_flex(")
            || rest.starts_with("v_flex(")
            || rest.starts_with("let ")
            || rest.starts_with("return ")
        {
            *in_absolute_chain = false;
        } else if matches!(bytes[i], b';' | b'{' | b'}') || (i == 0 && bytes[i] == b')') {
            *in_absolute_chain = false;
        }
        i += rest.chars().next().map_or(1, char::len_utf8);
    }
    triggered
}

/// Tracks `resizable_panel()` builder chains across lines and detects invalid `.input_size(...)`
/// calls (which invoke `StyleSized::input_size`, injecting padding/`h_6` while leaving
/// `ResizablePanel::initial_size == None`), plus standalone `.input_size(...Size::Size(...))`
/// pixel-sizing misuse in `crates/hadron-chamber/src/`.
pub(super) fn update_resizable_panel_chain_on_line(
    trimmed: &str,
    in_resizable_panel_chain: &mut bool,
) -> bool {
    let code = strip_line_comments_and_strings(trimmed);
    let bytes = code.as_bytes();
    let mut triggered = false;
    let mut i = 0usize;
    while i < bytes.len() {
        let rest = &code[i..];
        let preceded_by_ident = i > 0
            && code[..i]
                .chars()
                .next_back()
                .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_');
        if !preceded_by_ident && rest.starts_with("resizable_panel(") {
            *in_resizable_panel_chain = true;
            i += "resizable_panel(".len();
            continue;
        }
        if rest.starts_with(".input_size(") {
            if *in_resizable_panel_chain {
                triggered = true;
            }
            let open_paren = i + ".input_size".len();
            let arg_slice = match find_matching_delim(&code, open_paren, b'(', b')') {
                Some(close_paren) => &code[open_paren + 1..close_paren],
                None => &code[open_paren + 1..],
            };
            if arg_slice.contains("Size::Size(") {
                triggered = true;
            }
            i += ".input_size(".len();
            continue;
        }
        if rest.starts_with(".child(")
            || rest.starts_with(".children(")
            || rest.starts_with("div(")
            || rest.starts_with("h_flex(")
            || rest.starts_with("v_flex(")
            || rest.starts_with("let ")
            || rest.starts_with("return ")
        {
            *in_resizable_panel_chain = false;
        } else if matches!(bytes[i], b';' | b'{' | b'}') || (i == 0 && bytes[i] == b')') {
            *in_resizable_panel_chain = false;
        }
        i += rest.chars().next().map_or(1, char::len_utf8);
    }
    triggered
}

struct PendingCanvas {
    line_number: usize,
    raw_line: String,
    waived: bool,
    paren_depth: usize,
    args_closed: bool,
    chain_paren_depth: usize,
    has_size_full: bool,
    has_size: bool,
    has_w: bool,
    has_h: bool,
}

impl PendingCanvas {
    fn has_explicit_sizing(&self) -> bool {
        self.has_size_full || self.has_size || (self.has_w && self.has_h)
    }
}

/// Tracks added `canvas(...)` / `gpui::canvas(...)` builder chains in
/// `crates/hadron-chamber/src/app/render/` and flags canvases whose completed chain omits
/// explicit sizing (`.size_full()`, `.size(...)`, or both width and height).
#[derive(Default)]
pub(super) struct CanvasSizingTracker {
    active: Option<PendingCanvas>,
}

impl CanvasSizingTracker {
    pub(super) fn flush_closed(&mut self, file_path: &str, out: &mut Vec<InvariantViolation>) {
        if let Some(pending) = self.active.take() {
            if pending.args_closed && !pending.has_explicit_sizing() && !pending.waived {
                out.push(InvariantViolation {
                    rule_name: CANVAS_SIZING_GUARD_RULE.to_string(),
                    file_path: file_path.to_string(),
                    line_number: pending.line_number,
                    snippet: format!(
                        "{} // GPUI canvas() has zero intrinsic height without .size_full(), .size(...), or .w(...).h(...)",
                        pending.raw_line
                    ),
                });
            }
        }
    }

    pub(super) fn process_line(
        &mut self,
        file_path: &str,
        line_number: usize,
        is_added: bool,
        raw_trimmed: &str,
        out: &mut Vec<InvariantViolation>,
    ) {
        if self.active.is_none() && !is_added {
            return;
        }
        let waived_on_line = crate::waiver::line_waives_rule(raw_trimmed, CANVAS_SIZING_GUARD_RULE);
        let code = strip_line_comments_and_strings(raw_trimmed);
        if code.is_empty() {
            if let Some(pending) = self.active.as_mut() {
                pending.waived |= waived_on_line;
            }
            return;
        }

        let bytes = code.as_bytes();
        let mut i = 0usize;
        while i < bytes.len() {
            let rest = &code[i..];
            let Some(pending) = self.active.as_mut() else {
                if !is_added {
                    break;
                }
                let prev_byte = if i > 0 { Some(bytes[i - 1]) } else { None };
                let prev_is_ident_or_colon = prev_byte
                    .is_some_and(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b':');
                let prev_is_ident_dot_or_colon = prev_is_ident_or_colon || prev_byte == Some(b'.');

                let open_len = if !prev_is_ident_or_colon && rest.starts_with("gpui::canvas(") {
                    Some("gpui::canvas(".len())
                } else if !prev_is_ident_dot_or_colon && rest.starts_with("canvas(") {
                    Some("canvas(".len())
                } else {
                    None
                };
                if let Some(len) = open_len {
                    self.active = Some(PendingCanvas {
                        line_number,
                        raw_line: raw_trimmed.to_string(),
                        waived: waived_on_line,
                        paren_depth: 1,
                        args_closed: false,
                        chain_paren_depth: 0,
                        has_size_full: false,
                        has_size: false,
                        has_w: false,
                        has_h: false,
                    });
                    i += len;
                    continue;
                }
                i += rest.chars().next().map_or(1, char::len_utf8);
                continue;
            };

            pending.waived |= waived_on_line;

            if !pending.args_closed {
                if bytes[i] == b'(' {
                    pending.paren_depth += 1;
                } else if bytes[i] == b')' {
                    pending.paren_depth -= 1;
                    if pending.paren_depth == 0 {
                        pending.args_closed = true;
                    }
                }
                i += rest.chars().next().map_or(1, char::len_utf8);
                continue;
            }

            if rest.starts_with(".size_full(") {
                pending.has_size_full = true;
            } else if rest.starts_with(".size(") {
                pending.has_size = true;
            } else if rest.starts_with(".w(") || rest.starts_with(".w_full(") {
                pending.has_w = true;
            } else if rest.starts_with(".h(") || rest.starts_with(".h_full(") {
                pending.has_h = true;
            }

            if pending.chain_paren_depth == 0
                && (matches!(bytes[i], b';' | b',' | b'}' | b')')
                    || rest.starts_with(".into_any_element(")
                    || rest.starts_with("let ")
                    || rest.starts_with("return "))
            {
                self.flush_closed(file_path, out);
                i += rest.chars().next().map_or(1, char::len_utf8);
                continue;
            }

            if bytes[i] == b'(' {
                pending.chain_paren_depth += 1;
            } else if bytes[i] == b')' {
                pending.chain_paren_depth = pending.chain_paren_depth.saturating_sub(1);
            }
            i += rest.chars().next().map_or(1, char::len_utf8);
        }
    }
}

/// Detect process-global `static ... AtomicBool` declarations in Chamber render modules
/// (drag state must live per-instance on `Chamber`, never in a process-global static).
pub(super) fn has_render_global_atomic_bool(trimmed: &str) -> bool {
    let code = strip_line_comments_and_strings(trimmed);
    has_static_item_keyword(&code) && contains_exact_ident(&code, "AtomicBool")
}

/// Detect selection-clearing mutations (`*selected* = None` or `*selected*.take(`) on a stripped line.
fn line_clears_selection(code: &str) -> bool {
    let lower = code.to_ascii_lowercase();
    let mut offset = 0usize;
    while let Some(rel) = lower[offset..].find("selected") {
        let start = offset + rel;
        let mut end = start + "selected".len();
        while let Some(ch) = code[end..].chars().next() {
            if ch.is_ascii_alphanumeric() || ch == '_' {
                end += ch.len_utf8();
            } else {
                break;
            }
        }
        let after = code[end..].trim_start();
        if after.starts_with(".take(") {
            return true;
        }
        if let Some(rhs) = after.strip_prefix('=') {
            if !rhs.starts_with('=') {
                let rhs_trimmed = rhs.trim_start();
                if let Some(after_none) = rhs_trimmed.strip_prefix("None") {
                    let next_is_ident = after_none
                        .chars()
                        .next()
                        .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_');
                    if !next_is_ident {
                        return true;
                    }
                }
            }
        }
        offset = end;
    }
    false
}

fn line_has_canvas_mouse_down_guard(code: &str) -> bool {
    code.contains("had_canvas_mouse_down")
        || code.contains("canvas_mouse_down")
        || (code.contains("last_mouse") && code.contains(".is_some()"))
}

struct PendingMouseUpDeselect {
    line_number: usize,
    raw_line: String,
    deselect_line_number: Option<usize>,
    deselect_raw_line: Option<String>,
    paren_depth: usize,
    has_added_line: bool,
    has_deselect: bool,
    has_canvas_mouse_down_guard: bool,
    waived: bool,
}

/// Tracks `.on_mouse_up(...)` handlers in `crates/hadron-chamber/src/app/render/` and flags
/// handlers that clear selection (`*selected* = None` or `*selected*.take()`) without checking
/// a per-instance canvas mouse-down guard (`had_canvas_mouse_down` / `*_last_mouse*.is_some()`).
#[derive(Default)]
pub(super) struct CanvasMouseUpDeselectTracker {
    active: Option<PendingMouseUpDeselect>,
}

impl CanvasMouseUpDeselectTracker {
    pub(super) fn reset(&mut self) {
        self.active = None;
    }

    pub(super) fn process_line(
        &mut self,
        file_path: &str,
        line_number: usize,
        is_added: bool,
        raw_trimmed: &str,
        out: &mut Vec<InvariantViolation>,
    ) {
        let waived_on_line =
            crate::waiver::line_waives_rule(raw_trimmed, CHAMBER_CANVAS_MOUSEUP_DESELECT_RULE);
        let code = strip_line_comments_and_strings(raw_trimmed);
        if code.is_empty() {
            if let Some(pending) = self.active.as_mut() {
                pending.waived |= waived_on_line;
            }
            return;
        }

        let bytes = code.as_bytes();
        let mut i = 0usize;
        while i < bytes.len() {
            let rest = &code[i..];
            if self.active.is_none() {
                if rest.starts_with(".on_mouse_up(") {
                    let mut pending = PendingMouseUpDeselect {
                        line_number,
                        raw_line: raw_trimmed.to_string(),
                        deselect_line_number: None,
                        deselect_raw_line: None,
                        paren_depth: 1,
                        has_added_line: is_added,
                        has_deselect: false,
                        has_canvas_mouse_down_guard: line_has_canvas_mouse_down_guard(&code),
                        waived: waived_on_line,
                    };
                    if line_clears_selection(&code) {
                        pending.has_deselect = true;
                        pending.deselect_line_number = Some(line_number);
                        pending.deselect_raw_line = Some(raw_trimmed.to_string());
                    }
                    self.active = Some(pending);
                    i += ".on_mouse_up(".len();
                    continue;
                }
                i += rest.chars().next().map_or(1, char::len_utf8);
                continue;
            }

            let mut closed_now = false;
            if let Some(pending) = self.active.as_mut() {
                pending.has_added_line |= is_added;
                pending.waived |= waived_on_line;
                if line_has_canvas_mouse_down_guard(&code) {
                    pending.has_canvas_mouse_down_guard = true;
                }
                if line_clears_selection(&code) {
                    pending.has_deselect = true;
                    if pending.deselect_line_number.is_none() {
                        pending.deselect_line_number = Some(line_number);
                        pending.deselect_raw_line = Some(raw_trimmed.to_string());
                    }
                }
                if bytes[i] == b'(' {
                    pending.paren_depth += 1;
                } else if bytes[i] == b')' {
                    pending.paren_depth -= 1;
                    if pending.paren_depth == 0 {
                        closed_now = true;
                    }
                }
            }

            if closed_now {
                if let Some(pending) = self.active.take() {
                    if pending.has_added_line
                        && pending.has_deselect
                        && !pending.has_canvas_mouse_down_guard
                        && !pending.waived
                    {
                        let report_line = pending.deselect_line_number.unwrap_or(pending.line_number);
                        let report_raw = pending.deselect_raw_line.unwrap_or(pending.raw_line);
                        out.push(InvariantViolation {
                            rule_name: CHAMBER_CANVAS_MOUSEUP_DESELECT_RULE.to_string(),
                            file_path: file_path.to_string(),
                            line_number: report_line,
                            snippet: format!(
                                "{report_raw} // gate canvas on_mouse_up deselect on `had_canvas_mouse_down` (`*_last_mouse.take().is_some()`)"
                            ),
                        });
                    }
                }
            }

            i += rest.chars().next().map_or(1, char::len_utf8);
        }
    }
}

/// Detect synchronous `std::fs::`, aliased `fs::`, or `read_workspace_file(` filesystem I/O
/// calls outside comments/strings.
pub(super) fn has_sync_fs_io(trimmed: &str) -> bool {
    let code = strip_line_comments_and_strings(trimmed);
    if code.contains("std::fs::") || contains_ident_token(&code, "read_workspace_file(") {
        return true;
    }
    const ALIASED_FS_CALLS: [&str; 12] = [
        "fs::read",
        "fs::write",
        "fs::metadata",
        "fs::symlink_metadata",
        "fs::create_dir",
        "fs::remove_file",
        "fs::remove_dir",
        "fs::copy",
        "fs::rename",
        "fs::canonicalize",
        "fs::OpenOptions",
        "fs::File::",
    ];
    ALIASED_FS_CALLS
        .iter()
        .any(|needle| contains_ident_token(&code, needle))
}

pub(super) fn has_fs_rename(trimmed: &str) -> bool {
    const FS_RENAME: &str = concat!("fs::", "rename(");
    contains_ident_token(trimmed, FS_RENAME)
}

/// Blocks raw `std::fs::write(`, `fs::write(`, and `tokio::fs::write(` calls
/// at identifier boundaries in production Rust code outside
/// `crates/hadron-lattice/src/json_store.rs`. Exempts comments/strings via
/// [`mask_line_comments_and_strings`], `#[cfg(test)]`, and
/// `hadron-allow(ssot-atomic-write-guard)`.
pub(super) fn has_fs_write(trimmed: &str) -> bool {
    const PATTERNS: [&str; 3] = [
        concat!("std::fs::", "write("),
        concat!("tokio::fs::", "write("),
        concat!("fs::", "write("),
    ];
    let code = mask_line_comments_and_strings(trimmed);
    PATTERNS.iter().any(|pat| contains_ident_token(&code, pat))
}

/// Detect ad-hoc temporary-file path construction (e.g. `with_extension("md.tmp")`,
/// `format!(".{pid}.{seq}.tmp")`, `with_extension(format!("tmp_{pid}"))`) while ignoring
/// read-only `.ends_with(".tmp")` / `.starts_with(...)` filters.
pub(super) fn has_adhoc_tmp_marker(trimmed: &str) -> bool {
    const DOT_TMP_QUOTE: &str = concat!(".", "tmp\"");
    const TMP_QUOTE: &str = concat!("\"", "tmp\"");
    const TMP_UNDERSCORE: &str = concat!("\"", "tmp_");

    if (trimmed.contains(".ends_with(") || trimmed.contains(".starts_with("))
        && !has_fs_write(trimmed)
        && !has_fs_rename(trimmed)
    {
        return false;
    }
    trimmed.contains(DOT_TMP_QUOTE)
        || (trimmed.contains("with_extension(")
            && (trimmed.contains(TMP_QUOTE) || trimmed.contains(TMP_UNDERSCORE)))
}

pub(super) fn has_sync_path_stat(trimmed: &str) -> bool {
    let code = strip_line_comments_and_strings(trimmed);
    const PATH_STAT_CALLS: [&str; 6] = [
        ".exists()",
        ".is_file()",
        ".is_dir()",
        ".metadata()",
        ".symlink_metadata()",
        ".read_dir()",
    ];
    PATH_STAT_CALLS.iter().any(|needle| code.contains(needle))
}

/// Detect synchronous ACP registry disk/network calls (`available_agents(`,
/// `load_cached_registry(`, `fetch_and_cache_registry(`) outside comments/strings.
/// Pure `available_agents_from_registry(` does not match because `contains_ident_token`
/// matches the exact trailing `(`.
pub(super) fn has_sync_registry_io(trimmed: &str) -> bool {
    const AVAILABLE_AGENTS: &str = concat!("available_", "agents(");
    const LOAD_CACHED_REGISTRY: &str = concat!("load_cached_", "registry(");
    const FETCH_AND_CACHE_REGISTRY: &str = concat!("fetch_and_cache_", "registry(");
    let code = strip_line_comments_and_strings(trimmed);
    contains_ident_token(&code, AVAILABLE_AGENTS)
        || contains_ident_token(&code, LOAD_CACHED_REGISTRY)
        || contains_ident_token(&code, FETCH_AND_CACHE_REGISTRY)
}

pub(super) fn has_prod_lock_unwrap_or_expect(trimmed: &str) -> bool {
    let code: String = strip_line_comments_and_strings(trimmed)
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    const PATTERNS: [&str; 6] = [
        ".lock().unwrap()",
        ".lock().expect(",
        ".read().unwrap()",
        ".read().expect(",
        ".write().unwrap()",
        ".write().expect(",
    ];
    PATTERNS.iter().any(|pat| code.contains(pat))
}

pub(super) fn has_unjailed_mcp_root_join(trimmed: &str) -> bool {
    let no_comments = strip_line_comments_only(trimmed);
    let sanitized = no_comments
        .replace("self.root.path().join(\".hadron\")", "__ALLOWLISTED_HADRON_JOIN__")
        .replace("self.root.join(\".hadron\")", "__ALLOWLISTED_HADRON_JOIN__");
    let code = strip_line_comments_and_strings(&sanitized);
    code.contains("self.root.join(") || code.contains("self.root.path().join(")
}

/// Detect raw `root.path().join(...)` / `self.root.path().join(...)` / `self.root.join(...)`
/// in `crates/hadron-forge/src/` outside `file.rs` SSOT. Allowlists constant `.hadron/screenshots`
/// directory getter (without trailing `.join(...)`) and hardcoded project marker `.is_file()` probes.
pub(super) fn has_unjailed_forge_root_join(trimmed: &str) -> bool {
    let no_comments = strip_line_comments_only(trimmed);
    let sanitized = no_comments
        .replace(
            "self.root.path().join(\".hadron\").join(\"screenshots\")",
            "__ALLOWLISTED_SCREENSHOTS_DIR__",
        )
        .replace(
            "root.path().join(\"Cargo.toml\").is_file()",
            "__ALLOWLISTED_MARKER__",
        )
        .replace(
            "markers.iter().any(|m| root.path().join(m).is_file())",
            "__ALLOWLISTED_MARKER__",
        );
    let code = strip_line_comments_and_strings(&sanitized);
    code.contains("__ALLOWLISTED_SCREENSHOTS_DIR__.join(")
        || contains_ident_token(&code, "root.path().join(")
        || code.contains("self.root.path().join(")
        || code.contains("self.root.join(")
}

pub(super) fn has_prod_danger_token_call(trimmed: &str) -> bool {
    const DANGER_CALL: &str = concat!("theme::", "danger(");
    let code = strip_line_comments_and_strings(trimmed);
    code.contains(DANGER_CALL)
}

fn is_git_diff_prefix(prefix: &[&str]) -> bool {
    let mut i = 0;
    while i < prefix.len() {
        let item = strip_string_expr_wrappers(prefix[i]);
        if is_exact_string_literal(item, "git") {
            i += 1;
            continue;
        }
        if is_exact_string_literal(item, "-C")
            || is_exact_string_literal(item, "-c")
            || is_exact_string_literal(item, "--git-dir")
            || is_exact_string_literal(item, "--work-tree")
        {
            i += 2;
            continue;
        }
        if item.starts_with("\"-") {
            i += 1;
            continue;
        }
        return false;
    }
    true
}

fn collect_chained_arg_calls<'a>(tail: &'a str) -> Vec<&'a str> {
    let mut args = Vec::new();
    let bytes = tail.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if let Some(end) = scan_rust_literal_end(tail, i) {
            i = end;
            continue;
        }
        if bytes[i] == b';' {
            break;
        }
        if tail[i..].starts_with(".arg(") {
            let open_paren = i + ".arg".len();
            if let Some(close_paren) = find_matching_delim(tail, open_paren, b'(', b')') {
                args.push(tail[open_paren + 1..close_paren].trim());
                i = close_paren + 1;
                continue;
            }
        }
        i += tail[i..].chars().next().map_or(1, char::len_utf8);
    }
    args
}

/// Detect added production Rust lines invoking `git diff` with dynamic ref/range
/// arguments without a `"--"` separator.
pub(super) fn has_unguarded_git_diff(trimmed: &str) -> bool {
    if !trimmed.contains("\"diff\"") {
        return false;
    }
    let code = strip_line_comments_only(trimmed);
    let bytes = code.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if let Some(end) = scan_rust_literal_end(&code, i) {
            i = end;
            continue;
        }
        if bytes[i] == b'[' {
            if let Some(close) = find_matching_delim(&code, i, b'[', b']') {
                let items = split_top_level_comma_items(&code[i + 1..close]);
                if let Some(diff_idx) = items
                    .iter()
                    .position(|item| is_exact_string_literal(item, "diff"))
                {
                    if is_git_diff_prefix(&items[..diff_idx]) {
                        let after = &items[diff_idx + 1..];
                        let chained = collect_chained_arg_calls(&code[close + 1..]);
                        let has_separator = after
                            .iter()
                            .chain(chained.iter())
                            .any(|arg| is_exact_string_literal(arg, "--"));
                        let has_dynamic = after
                            .iter()
                            .any(|arg| !is_static_string_expr(arg));
                        if !after.is_empty() && !has_separator && has_dynamic {
                            return true;
                        }
                    }
                }
            }
        }
        if code[i..].starts_with(".arg(") {
            let open_paren = i + ".arg".len();
            if let Some(close_paren) = find_matching_delim(&code, open_paren, b'(', b')') {
                let first_arg = code[open_paren + 1..close_paren].trim();
                if is_exact_string_literal(first_arg, "diff") {
                    let chained = collect_chained_arg_calls(&code[close_paren + 1..]);
                    let has_separator = chained
                        .iter()
                        .any(|arg| is_exact_string_literal(arg, "--"));
                    let has_dynamic = chained.iter().any(|arg| !is_static_string_expr(arg));
                    if !chained.is_empty() && !has_separator && has_dynamic {
                        return true;
                    }
                }
            }
        }
        i += code[i..].chars().next().map_or(1, char::len_utf8);
    }
    false
}

pub(super) fn line_enables_sh_pipefail(trimmed: &str) -> bool {
    let code = strip_shell_comment(trimmed).trim();
    if code.is_empty() || !code.contains("pipefail") {
        return false;
    }
    // Match `set -euo pipefail`, `set -o pipefail`, `set -eo pipefail`, etc.
    for segment in code.split([';', '&', '|']) {
        let tokens: Vec<&str> = segment.split_whitespace().collect();
        if tokens.first().copied() == Some("set") && tokens.iter().any(|t| *t == "pipefail") {
            return true;
        }
    }
    false
}

pub(super) fn load_repo_sh_has_pipefail(
    repo_root: Option<&std::path::Path>,
    rel_path: &str,
) -> bool {
    let Some(root) = repo_root else {
        return false;
    };
    if !is_safe_relative_sh_path(rel_path) {
        return false;
    }
    let Ok(canon_root) = hadron_lattice::sys::paths::canonicalize(root) else {
        return false;
    };
    let Ok(canon_file) = hadron_lattice::sys::paths::canonicalize(&root.join(rel_path)) else {
        return false;
    };
    if !canon_file.starts_with(&canon_root) {
        return false;
    }
    let Ok(content) = hadron_lattice::json_store::read_bounded_utf8(&canon_file, 8 * 1024 * 1024)
    else {
        return false;
    };
    content
        .lines()
        .any(|line| line_enables_sh_pipefail(line.trim()))
}

/// Detect piping stdout into `grep` with `-q`/`--quiet`/`--silent` outside quotes/comments.
///
/// Under `set -euo pipefail`, `grep -q` exits early on the first match and closes the pipe,
/// causing upstream producers (notably `dash` `/bin/sh`) to fail intermittently with SIGPIPE.
pub(super) fn has_sh_pipe_into_grep_quiet(trimmed: &str) -> bool {
    let code = strip_shell_comment(trimmed);
    let bytes = code.as_bytes();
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
            b'\'' => {
                in_single = true;
                i += 1;
                continue;
            }
            b'"' => {
                in_double = true;
                i += 1;
                continue;
            }
            b'|' => {
                // Skip logical OR `||`
                if i + 1 < bytes.len() && bytes[i + 1] == b'|' {
                    i += 2;
                    continue;
                }
                let mut after = i + 1;
                if after < bytes.len() && bytes[after] == b'&' {
                    after += 1;
                }
                let rest = code[after..].trim_start();
                let mut tokens = rest.split_whitespace();
                if matches!(tokens.next(), Some("grep" | "egrep" | "fgrep")) {
                    for tok in tokens {
                        if tok == "--"
                            || tok.starts_with(';')
                            || tok.starts_with('|')
                            || tok.starts_with('&')
                            || tok.starts_with(')')
                        {
                            break;
                        }
                        if tok == "--quiet" || tok == "--silent" {
                            return true;
                        }
                        if let Some(short_flags) = tok.strip_prefix('-') {
                            if !short_flags.starts_with('-')
                                && !short_flags.is_empty()
                                && short_flags.bytes().all(|c| c.is_ascii_alphabetic())
                                && short_flags.contains('q')
                            {
                                return true;
                            }
                        }
                    }
                }
            }
            _ => {}
        }
        i += 1;
    }
    false
}

fn has_test_flock_lock_ex(trimmed: &str) -> bool {
    let code = strip_line_comments_and_strings(trimmed);
    code.contains("flock(") && code.contains("LOCK_EX") && !code.contains("LOCK_UN")
}

fn has_test_flock_unlock(trimmed: &str) -> bool {
    let code = strip_line_comments_and_strings(trimmed);
    code.contains("LOCK_UN")
}

#[derive(Default)]
pub(super) struct TestFlockTracker {
    pending: Vec<(String, usize, String)>,
    saw_unlock: bool,
}

impl TestFlockTracker {
    pub(super) fn record_line(
        &mut self,
        file: &str,
        line_number: usize,
        is_added: bool,
        trimmed: &str,
    ) {
        if has_test_flock_unlock(trimmed) {
            self.saw_unlock = true;
            self.pending.clear();
        } else if is_added && has_test_flock_lock_ex(trimmed) {
            self.saw_unlock = false;
            self.pending
                .push((file.to_string(), line_number, trimmed.to_string()));
        }
    }

    pub(super) fn flush_and_reset(&mut self, violations: &mut Vec<InvariantViolation>) {
        if !self.saw_unlock {
            for (file_path, line_number, raw_trimmed) in self.pending.drain(..) {
                push_unless_waived(
                    violations,
                    &raw_trimmed,
                    None,
                    InvariantViolation {
                        rule_name: TEST_FLOCK_UNLOCK_RULE.to_string(),
                        file_path,
                        line_number,
                        snippet: format!(
                            "{raw_trimmed} // call libc::flock(fd, libc::LOCK_UN) before drop in parallel Unix tests"
                        ),
                    },
                );
            }
        }
        self.pending.clear();
        self.saw_unlock = false;
    }
}

/// Detect `Command {` struct literal openers (excluding `struct Command {` declarations).
fn has_command_struct_literal_opener(code: &str) -> bool {
    let bytes = code.as_bytes();
    let needle = b"Command";
    let mut i = 0;
    while i + needle.len() <= bytes.len() {
        if &bytes[i..i + needle.len()] == needle {
            let before_ok = i == 0
                || !(bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_');
            let after = i + needle.len();
            let after_ok = after == bytes.len()
                || !(bytes[after].is_ascii_alphanumeric() || bytes[after] == b'_');
            if before_ok && after_ok {
                let mut j = after;
                while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                    j += 1;
                }
                if j < bytes.len() && bytes[j] == b'{' {
                    let prev_word = code[..i]
                        .trim_end()
                        .rsplit(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                        .next()
                        .unwrap_or("");
                    if prev_word != "struct" && prev_word != "enum" {
                        return true;
                    }
                }
            }
            i = after;
            continue;
        }
        i += 1;
    }
    false
}

/// Detect `listed: true` or `listed: false` field assignments with identifier boundaries.
fn has_listed_bool_field(code: &str, expected: bool) -> bool {
    let bytes = code.as_bytes();
    let key = b"listed";
    let val = if expected { b"true".as_slice() } else { b"false".as_slice() };
    let mut i = 0;
    while i + key.len() <= bytes.len() {
        if &bytes[i..i + key.len()] == key {
            let before_ok = i == 0
                || !(bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_');
            let mut j = i + key.len();
            if before_ok {
                while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                    j += 1;
                }
                if j < bytes.len() && bytes[j] == b':' {
                    j += 1;
                    while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                        j += 1;
                    }
                    if j + val.len() <= bytes.len() && &bytes[j..j + val.len()] == val {
                        let end = j + val.len();
                        let end_ok = end == bytes.len()
                            || !(bytes[end].is_ascii_alphanumeric() || bytes[end] == b'_');
                        if end_ok {
                            return true;
                        }
                    }
                }
            }
        }
        i += 1;
    }
    false
}

/// Extract the string literal value of a `name: "..."` field on a comment-stripped line.
fn extract_command_name_field(code_with_strings: &str) -> Option<String> {
    let bytes = code_with_strings.as_bytes();
    let key = b"name";
    let mut i = 0;
    while i + key.len() <= bytes.len() {
        if &bytes[i..i + key.len()] == key {
            let before_ok = i == 0
                || !(bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_');
            let mut j = i + key.len();
            if before_ok {
                while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                    j += 1;
                }
                if j < bytes.len() && bytes[j] == b':' {
                    j += 1;
                    while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                        j += 1;
                    }
                    if j < bytes.len() && bytes[j] == b'"' {
                        let start = j + 1;
                        if let Some(rel_end) = code_with_strings[start..].find('"') {
                            return Some(code_with_strings[start..start + rel_end].to_string());
                        }
                    }
                }
            }
        }
        i += 1;
    }
    None
}

fn count_brace_delta(code: &str) -> i32 {
    let mut delta = 0i32;
    for b in code.bytes() {
        if b == b'{' {
            delta += 1;
        } else if b == b'}' {
            delta -= 1;
        }
    }
    delta
}

/// Tracks newly added `listed: true` `Command` entries in `crates/hadron-chamber/src/text.rs`
/// and flags them at end-of-diff when `docs/commands.md` is not also touched.
#[derive(Default)]
pub(super) struct CommandsDocsParityTracker {
    touched_docs_commands_md: bool,
    removed_listed_true_names: std::collections::BTreeSet<String>,
    pending_entries: Vec<(String, usize, String, Option<String>)>,
    in_literal: bool,
    brace_depth: i32,
    saw_added_opener_or_listed: bool,
    saw_listed_true: bool,
    opener_line: usize,
    opener_snippet: String,
    cmd_name: Option<String>,
    in_removed_literal: bool,
    removed_brace_depth: i32,
    removed_saw_listed_true: bool,
    removed_cmd_name: Option<String>,
}

impl CommandsDocsParityTracker {
    pub(super) fn mark_file(&mut self, path: &str) {
        self.reset_literal_state();
        if path != "/dev/null" && path.replace('\\', "/") == "docs/commands.md" {
            self.touched_docs_commands_md = true;
        }
    }

    pub(super) fn reset_literal_state(&mut self) {
        self.in_literal = false;
        self.brace_depth = 0;
        self.saw_added_opener_or_listed = false;
        self.saw_listed_true = false;
        self.opener_line = 0;
        self.opener_snippet.clear();
        self.cmd_name = None;
        self.in_removed_literal = false;
        self.removed_brace_depth = 0;
        self.removed_saw_listed_true = false;
        self.removed_cmd_name = None;
    }

    pub(super) fn record_removed_line(&mut self, raw_code_line: &str) {
        let trimmed = raw_code_line.trim();
        let code = strip_line_comments_and_strings(trimmed);
        let code_with_strings = strip_line_comments_only(trimmed);
        if !self.in_removed_literal && has_command_struct_literal_opener(&code) {
            self.in_removed_literal = true;
            self.removed_brace_depth = 0;
            self.removed_saw_listed_true = false;
            self.removed_cmd_name = None;
        }
        if self.in_removed_literal {
            if self.removed_cmd_name.is_none() {
                self.removed_cmd_name = extract_command_name_field(&code_with_strings);
            }
            if has_listed_bool_field(&code, true) {
                self.removed_saw_listed_true = true;
            }
            self.removed_brace_depth += count_brace_delta(&code);
            if self.removed_brace_depth <= 0 {
                if self.removed_saw_listed_true {
                    if let Some(name) = self.removed_cmd_name.take() {
                        self.removed_listed_true_names.insert(name);
                    }
                }
                self.in_removed_literal = false;
                self.removed_brace_depth = 0;
                self.removed_saw_listed_true = false;
                self.removed_cmd_name = None;
            }
        }
    }

    pub(super) fn record_line(
        &mut self,
        file_path: &str,
        line_number: usize,
        is_added: bool,
        trimmed: &str,
    ) {
        let code = strip_line_comments_and_strings(trimmed);
        let code_with_strings = strip_line_comments_only(trimmed);
        let opens = has_command_struct_literal_opener(&code);
        if !self.in_literal && opens {
            self.in_literal = true;
            self.brace_depth = 0;
            self.saw_added_opener_or_listed = is_added;
            self.saw_listed_true = false;
            self.opener_line = line_number;
            self.opener_snippet = trimmed.to_string();
            self.cmd_name = None;
        }
        if self.in_literal {
            if self.cmd_name.is_none() {
                self.cmd_name = extract_command_name_field(&code_with_strings);
            }
            if has_listed_bool_field(&code, true) {
                self.saw_listed_true = true;
                if is_added {
                    self.saw_added_opener_or_listed = true;
                }
            }
            self.brace_depth += count_brace_delta(&code);
            if self.brace_depth <= 0 {
                if self.saw_added_opener_or_listed && self.saw_listed_true {
                    self.pending_entries.push((
                        file_path.to_string(),
                        self.opener_line,
                        std::mem::take(&mut self.opener_snippet),
                        self.cmd_name.take(),
                    ));
                }
                self.in_literal = false;
                self.brace_depth = 0;
                self.saw_added_opener_or_listed = false;
                self.saw_listed_true = false;
                self.opener_line = 0;
                self.opener_snippet.clear();
                self.cmd_name = None;
            }
        }
    }

    pub(super) fn flush_into(mut self, violations: &mut Vec<InvariantViolation>) {
        if self.touched_docs_commands_md {
            return;
        }
        for (file_path, line_number, snippet, cmd_name) in self.pending_entries.drain(..) {
            if cmd_name
                .as_deref()
                .is_some_and(|n| self.removed_listed_true_names.contains(n))
            {
                continue;
            }
            push_unless_waived(
                violations,
                &snippet,
                None,
                InvariantViolation {
                    rule_name: COMMANDS_DOCS_PARITY_RULE.to_string(),
                    file_path,
                    line_number,
                    snippet: format!(
                        "{snippet} // update docs/commands.md in the same diff to satisfy docs_commands_md_stays_in_parity_with_commands_table"
                    ),
                },
            );
        }
    }
}

fn extract_let_binding_ident(code: &str) -> Option<String> {
    let rest = code.trim_start().strip_prefix("let")?;
    if !rest.starts_with(char::is_whitespace) {
        return None;
    }
    let rest = rest.trim_start();
    let rest = rest
        .strip_prefix("mut")
        .filter(|r| r.starts_with(char::is_whitespace))
        .map(str::trim_start)
        .unwrap_or(rest);
    let end = rest
        .bytes()
        .position(|b| !(b.is_ascii_alphanumeric() || b == b'_'))
        .unwrap_or(rest.len());
    let ident = &rest[..end];
    if ident.is_empty() || ident == "_" || ident.as_bytes()[0].is_ascii_digit() {
        return None;
    }
    Some(ident.to_string())
}

fn extract_receiver_ident(before_dot: &str) -> Option<&str> {
    let trimmed = before_dot.trim_end();
    if trimmed.is_empty() {
        return None;
    }
    let start = trimmed
        .bytes()
        .rposition(|b| !(b.is_ascii_alphanumeric() || b == b'_'))
        .map_or(0, |i| i + 1);
    let ident = &trimmed[start..];
    if ident.is_empty() || ident.as_bytes()[0].is_ascii_digit() {
        return None;
    }
    Some(ident)
}

/// Returns `true` when `code` contains a `.take(...)` call with a non-empty argument
/// (e.g. `Read::take(MAX_BYTES)` or multi-line `.take(\n MAX_BYTES)`), while rejecting
/// zero-argument `Option::take()` calls such as `child.stderr.take()`.
fn has_bounded_take(code: &str) -> bool {
    let mut rest = code;
    while let Some(idx) = rest.find(".take(") {
        let after = &rest[idx + ".take(".len()..];
        if !after.trim_start().starts_with(')') {
            return true;
        }
        rest = after;
    }
    false
}

fn contains_buf_reader_ctor(code: &str) -> bool {
    const BUF_READER_NEW: &str = concat!("Buf", "Reader::new(");
    const BUF_READER_WITH_CAPACITY: &str = concat!("Buf", "Reader::with_capacity(");
    contains_ident_token(code, BUF_READER_NEW)
        || contains_ident_token(code, BUF_READER_WITH_CAPACITY)
}

fn contains_await_token(code: &str) -> bool {
    const AWAIT_TOKEN: &str = concat!(".aw", "ait");
    let mut rest = code;
    while let Some(idx) = rest.find(AWAIT_TOKEN) {
        let after = &rest[idx + AWAIT_TOKEN.len()..];
        let boundary_ok = after
            .bytes()
            .next()
            .is_none_or(|b| !(b.is_ascii_alphanumeric() || b == b'_'));
        if boundary_ok {
            return true;
        }
        rest = &rest[idx + AWAIT_TOKEN.len()..];
    }
    false
}

/// Tracks `.take(...)` bounds, `stdin()` chains, `BufReader` bindings, and async
/// `.wait_with_output()` chains across single- and multi-line Rust expressions to block
/// newly added unbounded stream reads in production code.
#[derive(Default)]
pub(super) struct UnboundedStreamReadTracker {
    in_take_chain: bool,
    in_stdin_chain: bool,
    in_buf_reader_chain: bool,
    in_wait_with_output_chain: bool,
    pending_let_var: Option<String>,
    bounded_vars: std::collections::BTreeSet<String>,
    stdin_vars: std::collections::BTreeSet<String>,
    buf_reader_vars: std::collections::BTreeSet<String>,
}

impl UnboundedStreamReadTracker {
    pub(super) fn reset(&mut self) {
        self.in_take_chain = false;
        self.in_stdin_chain = false;
        self.in_buf_reader_chain = false;
        self.in_wait_with_output_chain = false;
        self.pending_let_var = None;
        self.bounded_vars.clear();
        self.stdin_vars.clear();
        self.buf_reader_vars.clear();
    }

    pub(super) fn process_line(
        &mut self,
        file_path: &str,
        line_number: usize,
        is_added: bool,
        trimmed: &str,
        violations: &mut Vec<InvariantViolation>,
    ) {
        const READ_TO_END_CALL: &str = concat!(".read_", "to_end(");
        const READ_LINE_CALL: &str = concat!(".read_", "line(");
        const READ_TO_STRING_CALL: &str = concat!(".read_", "to_string(");
        const STDIN_CALL: &str = concat!("std", "in()");
        const NEXT_LINE_CALL: &str = concat!(".next_", "line(");
        const LINES_CALL: &str = concat!(".li", "nes(");
        const WAIT_WITH_OUTPUT_CALL: &str = concat!(".wait_", "with_output(");

        let code = strip_line_comments_and_strings(trimmed);
        let parts: Vec<&str> = code.split(';').collect();
        let last_idx = parts.len().saturating_sub(1);
        let mut violated = false;

        for (idx, seg) in parts.iter().enumerate() {
            let ends_stmt = idx < last_idx;
            let seg_let_ident = extract_let_binding_ident(seg);

            if is_added && !violated {
                for call in [READ_TO_END_CALL, READ_LINE_CALL, NEXT_LINE_CALL] {
                    if let Some(pos) = seg.find(call) {
                        let before = &seg[..pos];
                        let crosses_brace = before.contains('{') || before.contains('}');
                        let expr_prefix = before.rsplit(['{', '}']).next().unwrap_or(before);
                        let bounded_inline = has_bounded_take(expr_prefix);
                        let bounded_chain = !crosses_brace && self.in_take_chain;
                        let bounded_var = extract_receiver_ident(expr_prefix)
                            .is_some_and(|ident| self.bounded_vars.contains(ident));
                        if !bounded_inline && !bounded_chain && !bounded_var {
                            violated = true;
                            break;
                        }
                    }
                }

                if !violated {
                    if let Some(pos) = seg.find(READ_TO_STRING_CALL) {
                        let before = &seg[..pos];
                        let crosses_brace = before.contains('{') || before.contains('}');
                        let expr_prefix = before.rsplit(['{', '}']).next().unwrap_or(before);
                        let bounded_inline = has_bounded_take(expr_prefix);
                        let bounded_chain = !crosses_brace && self.in_take_chain;
                        let bounded_var = extract_receiver_ident(expr_prefix)
                            .is_some_and(|ident| self.bounded_vars.contains(ident));
                        let from_stdin_inline = expr_prefix.contains(STDIN_CALL);
                        let from_stdin_chain = !crosses_brace && self.in_stdin_chain;
                        let from_stdin_var = extract_receiver_ident(expr_prefix)
                            .is_some_and(|ident| self.stdin_vars.contains(ident));
                        if (from_stdin_inline || from_stdin_chain || from_stdin_var)
                            && !bounded_inline
                            && !bounded_chain
                            && !bounded_var
                        {
                            violated = true;
                        }
                    }
                }

                if !violated {
                    if let Some(pos) = seg.find(LINES_CALL) {
                        let before = &seg[..pos];
                        let crosses_brace = before.contains('{') || before.contains('}');
                        let expr_prefix = before.rsplit(['{', '}']).next().unwrap_or(before);
                        let bounded_inline = has_bounded_take(expr_prefix);
                        let bounded_chain = !crosses_brace && self.in_take_chain;
                        let bounded_var = extract_receiver_ident(expr_prefix)
                            .is_some_and(|ident| self.bounded_vars.contains(ident));
                        let from_buf_reader_inline = contains_buf_reader_ctor(expr_prefix);
                        let from_buf_reader_chain = !crosses_brace && self.in_buf_reader_chain;
                        let from_buf_reader_var = extract_receiver_ident(expr_prefix)
                            .is_some_and(|ident| self.buf_reader_vars.contains(ident));
                        if (from_buf_reader_inline
                            || from_buf_reader_chain
                            || from_buf_reader_var)
                            && !bounded_inline
                            && !bounded_chain
                            && !bounded_var
                        {
                            violated = true;
                        }
                    }
                }

                if !violated {
                    if let Some(pos) = seg.find(WAIT_WITH_OUTPUT_CALL) {
                        let after = &seg[pos + WAIT_WITH_OUTPUT_CALL.len()..];
                        if contains_await_token(after) {
                            violated = true;
                        }
                    } else if self.in_wait_with_output_chain
                        && !seg.contains('{')
                        && !seg.contains('}')
                        && contains_await_token(seg)
                    {
                        violated = true;
                    }
                }
            }

            // Update tracker state across both context and added lines.
            let active_let = seg_let_ident
                .clone()
                .or_else(|| self.pending_let_var.clone());
            let has_take = has_bounded_take(seg);
            let has_stdin = seg.contains(STDIN_CALL);
            let has_buf_reader = contains_buf_reader_ctor(seg);
            let has_wait_with_output = seg.contains(WAIT_WITH_OUTPUT_CALL);
            let has_unawaited_wait_with_output = |text: &str| -> bool {
                text.rfind(WAIT_WITH_OUTPUT_CALL).is_some_and(|pos| {
                    !contains_await_token(&text[pos + WAIT_WITH_OUTPUT_CALL.len()..])
                })
            };
            let unawaited_wait_with_output = has_unawaited_wait_with_output(seg);
            let consumes_await =
                !seg.contains('{') && !seg.contains('}') && contains_await_token(seg);

            if let Some(ref var) = active_let {
                if has_take || self.in_take_chain {
                    self.bounded_vars.insert(var.clone());
                    self.stdin_vars.remove(var);
                    self.buf_reader_vars.remove(var);
                } else if has_stdin || self.in_stdin_chain {
                    self.stdin_vars.insert(var.clone());
                    self.bounded_vars.remove(var);
                    self.buf_reader_vars.remove(var);
                } else if has_buf_reader || self.in_buf_reader_chain {
                    self.buf_reader_vars.insert(var.clone());
                    self.bounded_vars.remove(var);
                    self.stdin_vars.remove(var);
                } else if seg_let_ident.is_some() {
                    self.bounded_vars.remove(var);
                    self.stdin_vars.remove(var);
                    self.buf_reader_vars.remove(var);
                }
            }

            if ends_stmt {
                self.in_take_chain = false;
                self.in_stdin_chain = false;
                self.in_buf_reader_chain = false;
                self.in_wait_with_output_chain = false;
                self.pending_let_var = None;
            } else if seg.contains('{') || seg.contains('}') {
                let tail = seg.rsplit(['{', '}']).next().unwrap_or(seg);
                self.in_take_chain = has_bounded_take(tail);
                self.in_stdin_chain = tail.contains(STDIN_CALL) && !self.in_take_chain;
                self.in_buf_reader_chain = contains_buf_reader_ctor(tail) && !self.in_take_chain;
                self.in_wait_with_output_chain = has_unawaited_wait_with_output(tail);
                self.pending_let_var = extract_let_binding_ident(tail);
            } else {
                if has_take {
                    self.in_take_chain = true;
                    self.in_stdin_chain = false;
                    self.in_buf_reader_chain = false;
                } else if has_stdin {
                    self.in_stdin_chain = true;
                } else if has_buf_reader {
                    self.in_buf_reader_chain = true;
                }
                if unawaited_wait_with_output {
                    self.in_wait_with_output_chain = true;
                } else if has_wait_with_output || consumes_await {
                    self.in_wait_with_output_chain = false;
                }
                if active_let.is_some() {
                    self.pending_let_var = active_let;
                }
            }
        }

        if violated {
            push_unless_waived(
                violations,
                trimmed,
                None,
                InvariantViolation {
                    rule_name: UNBOUNDED_STREAM_READ_RULE.to_string(),
                    file_path: file_path.to_string(),
                    line_number,
                    snippet: format!(
                        "{trimmed} // bound stream reads with `.take(MAX_BYTES)` or bounded line readers (no unbounded read_to_end/read_to_string/read_line/next_line/BufReader::lines/wait_with_output().await)"
                    ),
                },
            );
        }
    }
}

fn has_create_new_true_call(code: &str) -> bool {
    const CALL: &str = concat!(".create_", "new(");
    let mut rest = code;
    while let Some(idx) = rest.find(CALL) {
        let after = &rest[idx + CALL.len()..];
        if let Some(close) = after.find(')') {
            if after[..close].trim() == "true" {
                return true;
            }
            rest = &after[close + 1..];
        } else {
            break;
        }
    }
    false
}

fn text_has_lockfile_marker(raw: &str, lock_vars: &std::collections::BTreeSet<String>) -> bool {
    let lower = raw.to_ascii_lowercase();
    if lower.contains(".lock\"")
        || lower.contains(".lock'")
        || lower.contains(".lock.")
        || lower.contains(".lockfile")
        || lower.contains("lock_path")
        || lower.contains("lockfile")
        || lower.contains("lock_file")
        || lower.contains("sidecar_lock")
    {
        return true;
    }
    raw.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .any(|tok| !tok.is_empty() && lock_vars.contains(tok))
}

fn extract_open_call_arg(code: &str) -> Option<&str> {
    let idx = code.find(".open(")?;
    let open_idx = idx + ".open".len();
    let after = &code[open_idx + 1..];
    if let Some(close_idx) = find_matching_delim(code, open_idx, b'(', b')') {
        Some(&code[open_idx + 1..close_idx])
    } else if let Some(close) = after.find(')') {
        Some(&after[..close])
    } else {
        Some(after)
    }
}

/// Tracks lockfile-named bindings and multi-line `OpenOptions::create_new(true)` chains
/// so raw lockfile creation outside `crates/hadron-lattice/src/locks.rs` is blocked
/// without false-positiving non-lockfile creation (e.g. `create_workspace_file` in `sys.rs`).
#[derive(Default)]
pub(super) struct LockfileCreateNewTracker {
    in_create_new_chain: bool,
    chain_added: bool,
    pending_let_var: Option<String>,
    lock_vars: std::collections::BTreeSet<String>,
}

impl LockfileCreateNewTracker {
    pub(super) fn reset(&mut self) {
        self.in_create_new_chain = false;
        self.chain_added = false;
        self.pending_let_var = None;
        self.lock_vars.clear();
    }

    pub(super) fn process_line(
        &mut self,
        file_path: &str,
        line_number: usize,
        is_added: bool,
        trimmed: &str,
        violations: &mut Vec<InvariantViolation>,
    ) {
        let code_masked = mask_line_comments_and_strings(trimmed);
        let code_no_comments = strip_line_comments_only(trimmed);
        debug_assert_eq!(code_masked.len(), code_no_comments.len());
        // Split strictly on non-string `;` byte positions so semicolons inside string/char
        // literals never misalign `seg_code` and `seg_raw`.
        let mut ranges = Vec::new();
        let mut start = 0usize;
        for (byte_idx, _) in code_masked.match_indices(';') {
            ranges.push((start, byte_idx));
            start = byte_idx + 1;
        }
        ranges.push((start, code_masked.len()));
        let last_idx = ranges.len().saturating_sub(1);
        let mut violated = false;

        for (idx, (seg_start, seg_end)) in ranges.into_iter().enumerate() {
            let seg_code = &code_masked[seg_start..seg_end];
            let seg_raw = &code_no_comments[seg_start..seg_end];
            let ends_stmt = idx < last_idx;
            let seg_let_ident = extract_let_binding_ident(seg_code);
            let active_let = seg_let_ident
                .clone()
                .or_else(|| self.pending_let_var.clone());

            let has_create_new = has_create_new_true_call(seg_code);
            if has_create_new {
                self.in_create_new_chain = true;
                self.chain_added |= is_added;
            }

            if let Some(open_arg) = extract_open_call_arg(seg_raw) {
                if self.in_create_new_chain
                    && (is_added || self.chain_added)
                    && text_has_lockfile_marker(open_arg, &self.lock_vars)
                {
                    violated = true;
                }
                self.in_create_new_chain = false;
                self.chain_added = false;
            }

            if let Some(ref var) = active_let {
                if text_has_lockfile_marker(seg_raw, &self.lock_vars) {
                    self.lock_vars.insert(var.clone());
                } else if seg_let_ident.is_some() {
                    self.lock_vars.remove(var);
                }
            }

            if ends_stmt {
                self.in_create_new_chain = false;
                self.chain_added = false;
                self.pending_let_var = None;
            } else if active_let.is_some() {
                self.pending_let_var = active_let;
            }
        }

        if violated {
            push_unless_waived(
                violations,
                trimmed,
                None,
                InvariantViolation {
                    rule_name: RAW_LOCKFILE_CREATE_NEW_RULE.to_string(),
                    file_path: file_path.to_string(),
                    line_number,
                    snippet: format!(
                        "{trimmed} // route lockfiles through hadron_lattice::locks::FileLockGuard::acquire (Windows NTFS PermissionDenied retry)"
                    ),
                },
            );
        }
    }
}
