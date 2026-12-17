use crate::cfg_test::{
    count_code_braces, hunk_context_after_at, is_comment_or_string_line,
    load_repo_rs_cfg_test_mask, CfgTestTracker,
};
use hadron_lattice::gate_rules::{glob_matches, ProjectGateRule, RuleSeverity};
use regex::{Regex, RegexBuilder};
use serde::{Deserialize, Serialize};

const PROJECT_RULE_REGEX_SIZE_LIMIT: usize = 1 << 20;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InvariantViolation {
    pub rule_name: String,
    pub file_path: String,
    pub line_number: usize,
    pub snippet: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CustomRuleEvaluation {
    pub blocks: Vec<InvariantViolation>,
    pub warnings: Vec<InvariantViolation>,
}

struct CompiledProjectRule {
    id: String,
    name: String,
    regex: Regex,
    path_globs: Vec<String>,
    exclude_globs: Vec<String>,
    skip_tests: bool,
    severity: RuleSeverity,
    message: String,
}

pub struct InvariantLinter {
    rules: Vec<(String, Regex)>,
    project_rules: Vec<CompiledProjectRule>,
}

fn push_unless_waived(
    out: &mut Vec<InvariantViolation>,
    source_line: &str,
    alt_rule_id: Option<&str>,
    violation: InvariantViolation,
) {
    if crate::waiver::line_waives_rule(source_line, &violation.rule_name)
        || alt_rule_id.is_some_and(|id| crate::waiver::line_waives_rule(source_line, id))
    {
        return;
    }
    out.push(violation);
}

fn is_common_test_path(path: &str) -> bool {
    if hadron_lattice::secrets::is_test_path(path) {
        return true;
    }
    let norm = path.replace('\\', "/").to_ascii_lowercase();
    norm.contains("/benches/") || norm.starts_with("benches/")
}

fn rule_applies_to_file(
    rule: &CompiledProjectRule,
    file_path: &str,
    in_test_context: bool,
) -> bool {
    if file_path == "/dev/null" {
        return false;
    }
    if rule.skip_tests && in_test_context {
        return false;
    }
    if !rule.path_globs.is_empty()
        && !rule.path_globs.iter().any(|g| glob_matches(g, file_path))
    {
        return false;
    }
    if rule.exclude_globs.iter().any(|g| glob_matches(g, file_path)) {
        return false;
    }
    true
}

fn is_test_or_build_path(path: &str) -> bool {
    if hadron_lattice::secrets::is_test_path(path) {
        return true;
    }
    let norm = path.replace('\\', "/").to_ascii_lowercase();
    norm.contains("/benches/")
        || norm.starts_with("benches/")
        || norm.contains("/examples/")
        || norm.starts_with("examples/")
        || norm.ends_with("/build.rs")
        || norm == "build.rs"
}

fn is_wsl_command_exempt_path(path: &str) -> bool {
    path.ends_with("/wsl.rs")
        || path == "wsl.rs"
        || path.ends_with("crates/hadron-forge/src/nucleus.rs")
        || path.ends_with("crates/hadron-gatekeeper/src/invariant_linter.rs")
}

fn is_atomic_write_ssot_path(path: &str) -> bool {
    path.ends_with("crates/hadron-lattice/src/json_store.rs") || path == "json_store.rs"
}

fn is_comment_line(trimmed: &str) -> bool {
    trimmed.starts_with("//") || trimmed.starts_with("/*") || trimmed.starts_with('*')
}

fn is_fn_boundary(trimmed: &str) -> bool {
    trimmed.starts_with("fn ")
        || trimmed.starts_with("pub fn ")
        || trimmed.starts_with("pub(crate) fn ")
        || trimmed.starts_with("pub(super) fn ")
        || trimmed.starts_with("async fn ")
        || trimmed.starts_with("pub async fn ")
        || trimmed.starts_with("pub(crate) async fn ")
        || trimmed.starts_with("pub(super) async fn ")
}

fn is_hadron_workspace_path(path: &str) -> bool {
    path == ".hadron"
        || path.starts_with(".hadron/")
        || path.contains("/.hadron/")
        || path.ends_with("/.hadron")
}

fn is_chamber_strict_ui_path(path: &str) -> bool {
    path.ends_with(".rs")
        && (path.contains("crates/hadron-chamber/src/app/render/")
            || path.contains("crates/hadron-chamber/src/app/settings/")
            || path.ends_with("crates/hadron-chamber/src/app/widgets.rs"))
}

fn is_chamber_ui_path(path: &str) -> bool {
    is_chamber_strict_ui_path(path) || path.ends_with("crates/hadron-chamber/src/app/mod.rs")
}

fn is_chamber_render_path(path: &str) -> bool {
    path.ends_with(".rs") && path.contains("crates/hadron-chamber/src/app/render/")
}

fn is_chamber_source_path(path: &str) -> bool {
    path.ends_with(".rs") && path.contains("crates/hadron-chamber/src/")
}

fn is_chamber_sys_path(path: &str) -> bool {
    path.ends_with("crates/hadron-chamber/src/sys.rs") || path == "sys.rs"
}

fn is_chamber_widgets_path(path: &str) -> bool {
    path.ends_with("crates/hadron-chamber/src/app/widgets.rs") || path == "widgets.rs"
}

fn has_window_zoom_window_call(trimmed: &str) -> bool {
    let code = strip_line_comments_and_strings(trimmed);
    code.contains(".zoom_window(")
}

fn extract_quoted_string_literal(expr: &str) -> Option<&str> {
    let core = strip_string_expr_wrappers(expr);
    if core.len() >= 2 && core.starts_with('"') && core.ends_with('"') {
        Some(&core[1..core.len() - 1])
    } else {
        None
    }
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

fn strip_rust_visibility_prefix(s: &str) -> &str {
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
fn has_unguarded_rail_bare_key_binding(trimmed: &str) -> bool {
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

fn is_danger_token_exempt_path(path: &str) -> bool {
    path.ends_with("crates/hadron-chamber/src/app/widgets.rs")
        || path.ends_with("crates/hadron-chamber/src/theme.rs")
}

fn is_chamber_ui_method_path(path: &str) -> bool {
    is_chamber_ui_path(path)
        || path.ends_with("crates/hadron-chamber/src/app/reload.rs")
        || path.ends_with("crates/hadron-chamber/src/app/actions.rs")
        || (path.ends_with(".rs") && path.contains("crates/hadron-chamber/src/app/actions/"))
}

fn is_ui_render_signature(text: &str) -> bool {
    text.contains("fn render")
        || text.contains("&mut Window")
        || text.contains("Context<Self>")
}

fn is_background_offload_marker(trimmed: &str) -> bool {
    trimmed.contains("background_executor")
        || trimmed.contains("field_write_queue.enqueue")
        || trimmed.contains("spawn_background_command_notice")
}

fn has_raw_git_or_gh_command(trimmed: &str) -> bool {
    const RAW_GIT: &str = concat!("Command::new(\"", "git", "\")");
    const RAW_GH: &str = concat!("Command::new(\"", "gh", "\")");
    trimmed.contains(RAW_GIT) || trimmed.contains(RAW_GH)
}

fn replace_ident_boundary_token(haystack: &str, needle: &str, replacement: &str) -> String {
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

fn has_ui_subprocess_call(trimmed: &str) -> bool {
    const CMD_NEW: &str = concat!("Command::", "new(");
    const GIT_CMD: &str = concat!("git_", "command(");
    const WSL_CMD: &str = concat!("wsl_aware_", "command(");
    const HIDDEN_PS: &str = concat!("hidden_", "powershell_");
    const WSL_DISTROS: &str = concat!("list_installed_wsl_", "distros(");
    let code = strip_line_comments_and_strings(trimmed);
    let scrubbed = scrub_non_subprocess_status(&code);
    scrubbed.contains(CMD_NEW)
        || contains_ident_token(&scrubbed, GIT_CMD)
        || contains_ident_token(&scrubbed, WSL_CMD)
        || contains_ident_token(&scrubbed, HIDDEN_PS)
        || contains_ident_token(&scrubbed, WSL_DISTROS)
        || scrubbed.contains(".output()")
        || scrubbed.contains(".status()")
}

fn is_backend_subprocess_guarded_path(path: &str) -> bool {
    let norm = path.replace('\\', "/");
    if !norm.ends_with(".rs") {
        return false;
    }
    if norm.ends_with("crates/hadron-lattice/src/sys/process.rs")
        || norm.ends_with("crates/hadron-gatekeeper/src/invariant_linter.rs")
    {
        return false;
    }
    const BACKEND_SRC_PREFIXES: [&str; 5] = [
        "crates/hadron-gluon/src/",
        "crates/hadron-forge/src/",
        "crates/hadron-forge-mcp/src/",
        "crates/hadron-gatekeeper/src/",
        "crates/hadron-lattice/src/",
    ];
    // Non-UI Chamber backend modules must also route subprocesses through `run_bounded`,
    // while `crates/hadron-chamber/src/sys.rs` stays excluded for interactive OS file dialogs.
    const CHAMBER_BACKEND_FILES: [&str; 6] = [
        "crates/hadron-chamber/src/headless_runner.rs",
        "crates/hadron-chamber/src/launcher.rs",
        "crates/hadron-chamber/src/vcs.rs",
        "crates/hadron-chamber/src/rpc_client.rs",
        "crates/hadron-chamber/src/app/update.rs",
        "crates/hadron-chamber/src/app/command_helpers.rs",
    ];
    BACKEND_SRC_PREFIXES
        .iter()
        .any(|prefix| norm.contains(prefix))
        || CHAMBER_BACKEND_FILES
            .iter()
            .any(|suffix| norm.ends_with(suffix))
}

fn is_backend_wait_exempt_path(path: &str) -> bool {
    let norm = path.replace('\\', "/");
    // Interactive PTY driver and bounded post-kill child reapers legitimately call `.wait()`.
    norm.ends_with("crates/hadron-forge/src/pty.rs")
        || norm.ends_with("crates/hadron-chamber/src/launcher.rs")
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
    let mut rest = scrubbed.as_str();
    while let Some(idx) = rest.find(NEEDLE) {
        let after = &rest[idx + NEEDLE.len()..];
        // Only zero-arg `.wait()` matches `Child::wait()` (ignores `Condvar::wait(guard)`).
        if let Some(tail) = after.trim_start().strip_prefix(')') {
            let t = tail.trim_start();
            let is_awaited = t.strip_prefix(".await").is_some_and(|after_await| {
                after_await
                    .chars()
                    .next()
                    .is_none_or(|c| !c.is_ascii_alphanumeric() && c != '_')
            });
            if !is_awaited {
                return true;
            }
        }
        rest = after;
    }
    false
}

fn has_backend_unbounded_subprocess_call(path: &str, trimmed: &str) -> bool {
    let code = strip_line_comments_and_strings(trimmed);
    let scrubbed = scrub_non_subprocess_status(&code);
    scrubbed.contains(".output()")
        || scrubbed.contains(".status()")
        || has_sync_wait_with_output(&scrubbed)
        || (!is_backend_wait_exempt_path(path) && has_sync_wait(&scrubbed))
}

fn has_raw_powershell_command(trimmed: &str) -> bool {
    const RAW_PS_LOWER: &str = concat!("command::new(\"", "powershell");
    trimmed.to_ascii_lowercase().contains(RAW_PS_LOWER)
}

fn has_available_parallelism(trimmed: &str) -> bool {
    let code = strip_line_comments_and_strings(trimmed);
    contains_ident_token(&code, "available_parallelism(")
}

fn has_silent_persistence_error_drop(trimmed: &str) -> bool {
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

fn update_absolute_chain_on_line(trimmed: &str, in_absolute_chain: &mut bool) -> bool {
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
fn update_resizable_panel_chain_on_line(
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

const CANVAS_SIZING_GUARD_RULE: &str = "GPUI Canvas Explicit Sizing Guard";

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
struct CanvasSizingTracker {
    active: Option<PendingCanvas>,
}

impl CanvasSizingTracker {
    fn flush_closed(&mut self, file_path: &str, out: &mut Vec<InvariantViolation>) {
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

    fn process_line(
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
            if self.active.is_none() {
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
            }

            let pending = self.active.as_mut().expect("checked active");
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

const CHAMBER_RENDER_GLOBAL_ATOMIC_RULE: &str = "Chamber Render Global AtomicBool Guard";
const CHAMBER_CANVAS_MOUSEUP_DESELECT_RULE: &str = "Chamber Canvas MouseUp Deselect Guard";

fn contains_exact_ident(haystack: &str, needle: &str) -> bool {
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

fn has_static_item_keyword(code: &str) -> bool {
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

/// Detect process-global `static ... AtomicBool` declarations in Chamber render modules
/// (drag state must live per-instance on `Chamber`, never in a process-global static).
fn has_render_global_atomic_bool(trimmed: &str) -> bool {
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
struct CanvasMouseUpDeselectTracker {
    active: Option<PendingMouseUpDeselect>,
}

impl CanvasMouseUpDeselectTracker {
    fn reset(&mut self) {
        self.active = None;
    }

    fn process_line(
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

fn contains_ident_token(haystack: &str, needle: &str) -> bool {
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

/// Detect synchronous `std::fs::`, aliased `fs::`, or `read_workspace_file(` filesystem I/O
/// calls outside comments/strings.
fn has_sync_fs_io(trimmed: &str) -> bool {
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

fn has_fs_rename(trimmed: &str) -> bool {
    const FS_RENAME: &str = concat!("fs::", "rename(");
    contains_ident_token(trimmed, FS_RENAME)
}

fn has_fs_write(trimmed: &str) -> bool {
    const FS_WRITE: &str = concat!("fs::", "write(");
    contains_ident_token(trimmed, FS_WRITE)
}

/// Detect ad-hoc temporary-file path construction (e.g. `with_extension("md.tmp")`,
/// `format!(".{pid}.{seq}.tmp")`, `with_extension(format!("tmp_{pid}"))`) while ignoring
/// read-only `.ends_with(".tmp")` / `.starts_with(...)` filters.
fn has_adhoc_tmp_marker(trimmed: &str) -> bool {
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

fn has_event_handler_opener(trimmed: &str) -> bool {
    trimmed.contains(".on_click(")
        || trimmed.contains(".on_mouse_down(")
        || trimmed.contains(".on_mouse_up(")
        || trimmed.contains(".on_key_down(")
        || trimmed.contains("cx.listener(")
}

fn has_window_state_hook(trimmed: &str) -> bool {
    trimmed.contains("use_state(") || trimmed.contains("use_keyed_state(")
}

/// Strip comments (`//`, inline `/* ... */`) from a single source line while preserving
/// string and char literals so allowlisted string arguments remain inspectable.
fn strip_line_comments_only(line: &str) -> String {
    strip_line_impl(line, false)
}

/// Strip comments (`//`, inline `/* ... */`) and string literals (`"..."`, `r#"..."#`)
/// from a single source line so prose/changelog mentions never trigger code token guards.
fn strip_line_comments_and_strings(line: &str) -> String {
    strip_line_impl(line, true)
}

fn strip_line_impl(line: &str, strip_strings: bool) -> String {
    let mut out = String::with_capacity(line.len());
    let mut chars = line.chars().peekable();
    let mut in_string = false;

    while let Some(c) = chars.next() {
        if in_string {
            if !strip_strings {
                out.push(c);
            }
            if c == '\\' {
                if let Some(esc) = chars.next() {
                    if !strip_strings {
                        out.push(esc);
                    }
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
                    if !strip_strings {
                        out.push(c);
                    }
                    for _ in 0..=hashes {
                        if let Some(ch) = chars.next() {
                            if !strip_strings {
                                out.push(ch);
                            }
                        }
                    }
                    while let Some(rc) = chars.next() {
                        if !strip_strings {
                            out.push(rc);
                        }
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
                                        if !strip_strings {
                                            out.push(ch);
                                        }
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
                    if !strip_strings {
                        out.push(c);
                    }
                    for _ in 0..consumed {
                        if let Some(ch) = chars.next() {
                            if !strip_strings {
                                out.push(ch);
                            }
                        }
                    }
                } else {
                    out.push(c);
                }
            }
            '"' => {
                in_string = true;
                if !strip_strings {
                    out.push(c);
                }
            }
            _ => out.push(c),
        }
    }
    out
}

fn has_sync_path_stat(trimmed: &str) -> bool {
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

fn has_prod_lock_unwrap_or_expect(trimmed: &str) -> bool {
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

fn is_mcp_tools_path(path: &str) -> bool {
    path.ends_with(".rs") && path.contains("crates/hadron-forge-mcp/src/tools/")
}

fn is_mcp_root_join_exempt_path(path: &str) -> bool {
    path.ends_with("crates/hadron-forge-mcp/src/tools/inspect.rs")
        || path.ends_with("crates/hadron-forge-mcp/src/tools/screenshot.rs")
}

fn has_unjailed_mcp_root_join(trimmed: &str) -> bool {
    let no_comments = strip_line_comments_only(trimmed);
    let sanitized = no_comments
        .replace("self.root.path().join(\".hadron\")", "__ALLOWLISTED_HADRON_JOIN__")
        .replace("self.root.join(\".hadron\")", "__ALLOWLISTED_HADRON_JOIN__");
    let code = strip_line_comments_and_strings(&sanitized);
    code.contains("self.root.join(") || code.contains("self.root.path().join(")
}

fn has_prod_danger_token_call(trimmed: &str) -> bool {
    const DANGER_CALL: &str = concat!("theme::", "danger(");
    let code = strip_line_comments_and_strings(trimmed);
    code.contains(DANGER_CALL)
}

fn scan_rust_literal_end(s: &str, idx: usize) -> Option<usize> {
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

fn find_matching_delim(s: &str, open_idx: usize, open: u8, close: u8) -> Option<usize> {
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

fn split_top_level_comma_items(inner: &str) -> Vec<&str> {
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

fn strip_string_expr_wrappers(expr: &str) -> &str {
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

fn is_exact_string_literal(expr: &str, expected: &str) -> bool {
    let core = strip_string_expr_wrappers(expr);
    core.len() == expected.len() + 2
        && core.starts_with('"')
        && core.ends_with('"')
        && &core[1..core.len() - 1] == expected
}

fn is_static_string_expr(expr: &str) -> bool {
    let core = strip_string_expr_wrappers(expr);
    !core.is_empty()
        && (core.starts_with('"') || core.starts_with('r'))
        && scan_rust_literal_end(core, 0) == Some(core.len())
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
fn has_unguarded_git_diff(trimmed: &str) -> bool {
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

const SHELL_PIPEFAIL_GREP_Q_RULE: &str = "Shell Pipefail Grep-Q SIGPIPE Guard";
const TEST_FLOCK_UNLOCK_RULE: &str = "Test Flock Unlock Guard";

fn is_safe_relative_sh_path(rel_path: &str) -> bool {
    if rel_path.is_empty()
        || rel_path == "/dev/null"
        || !rel_path.ends_with(".sh")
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

/// Strip an unquoted trailing `# ...` comment from a POSIX/bash line.
fn strip_shell_comment(line: &str) -> &str {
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
            b'#' if i == 0 || bytes[i - 1].is_ascii_whitespace() || matches!(bytes[i - 1], b';' | b'&' | b'|' | b'(') => {
                return &line[..i];
            }
            _ => {}
        }
        i += 1;
    }
    line
}

fn line_enables_sh_pipefail(trimmed: &str) -> bool {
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

fn load_repo_sh_has_pipefail(repo_root: Option<&std::path::Path>, rel_path: &str) -> bool {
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
    let Ok(content) = std::fs::read_to_string(&canon_file) else {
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
fn has_sh_pipe_into_grep_quiet(trimmed: &str) -> bool {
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
struct TestFlockTracker {
    pending: Vec<(String, usize, String)>,
    saw_unlock: bool,
}

impl TestFlockTracker {
    fn record_line(&mut self, file: &str, line_number: usize, is_added: bool, trimmed: &str) {
        if has_test_flock_unlock(trimmed) {
            self.saw_unlock = true;
            self.pending.clear();
        } else if is_added && has_test_flock_lock_ex(trimmed) {
            self.saw_unlock = false;
            self.pending
                .push((file.to_string(), line_number, trimmed.to_string()));
        }
    }

    fn flush_and_reset(&mut self, violations: &mut Vec<InvariantViolation>) {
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

impl Default for InvariantLinter {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Default)]
struct ClosureBraceScope {
    pending: bool,
    depth: usize,
}

impl ClosureBraceScope {
    fn reset(&mut self) {
        self.pending = false;
        self.depth = 0;
    }

    fn is_active(&self, opened_on_line: bool) -> bool {
        self.depth > 0 || self.pending || opened_on_line
    }

    fn mark_opened(&mut self) {
        if self.depth == 0 {
            self.pending = true;
        }
    }

    fn advance_line(&mut self, trimmed: &str, brace_scan_text: &str) {
        if self.pending || self.depth > 0 {
            let (opens, closes) = count_code_braces(brace_scan_text);
            if self.pending {
                if opens > 0 {
                    self.pending = false;
                    self.depth = opens.saturating_sub(closes);
                } else if trimmed.ends_with(';') {
                    self.pending = false;
                }
            } else {
                self.depth = self.depth.saturating_add(opens).saturating_sub(closes);
            }
        }
    }
}

impl InvariantLinter {
    pub fn new() -> Self {
        Self {
            rules: Vec::new(),
            project_rules: Vec::new(),
        }
    }

    pub fn add_forbidden_pattern(&mut self, rule_name: &str, pattern: &str) {
        if let Ok(re) = Regex::new(pattern) {
            self.rules.push((rule_name.to_string(), re));
        }
    }

    /// Compile and register declarative project gate rules using bounded `RegexBuilder` limits.
    /// Disabled rules are skipped; invalid regexes or empty patterns fail closed with `Err`.
    pub fn add_project_rules(&mut self, rules: &[ProjectGateRule]) -> Result<(), String> {
        for rule in rules {
            if !rule.enabled {
                continue;
            }
            if rule.pattern.trim().is_empty() {
                return Err(format!(
                    "invalid empty regex pattern in project gate rule {:?}",
                    rule.id
                ));
            }
            let regex = RegexBuilder::new(&rule.pattern)
                .size_limit(PROJECT_RULE_REGEX_SIZE_LIMIT)
                .dfa_size_limit(PROJECT_RULE_REGEX_SIZE_LIMIT)
                .build()
                .map_err(|e| format!("invalid regex in project gate rule {:?}: {e}", rule.id))?;
            self.project_rules.push(CompiledProjectRule {
                id: rule.id.clone(),
                name: rule.name.clone(),
                regex,
                path_globs: rule.path_globs.clone(),
                exclude_globs: rule.exclude_globs.clone(),
                skip_tests: rule.skip_tests,
                severity: rule.severity,
                message: rule.message.clone(),
            });
        }
        Ok(())
    }

    pub fn lint_diff(&self, diff: &str) -> Vec<InvariantViolation> {
        self.lint_diff_split(diff).blocks
    }

    pub fn lint_diff_split(&self, diff: &str) -> CustomRuleEvaluation {
        self.lint_diff_split_in_repo(diff, None)
    }

    pub fn lint_diff_split_in_repo(
        &self,
        diff: &str,
        repo_root: Option<&std::path::Path>,
    ) -> CustomRuleEvaluation {
        let mut violations = Vec::new();
        let mut warnings = Vec::new();
        let mut current_file = String::from("unknown");
        let mut current_line = 0;
        let mut cfg_test = CfgTestTracker::new();
        let mut file_cfg_mask: Vec<bool> = Vec::new();
        let mut in_ui_render_fn = false;
        let mut bg_exec = ClosureBraceScope::default();
        let mut event_handler = ClosureBraceScope::default();
        let mut seen_tmp_path_in_fn = false;
        let mut in_absolute_chain = false;
        let mut in_resizable_panel_chain = false;
        let mut canvas_sizing = CanvasSizingTracker::default();
        let mut canvas_mouseup = CanvasMouseUpDeselectTracker::default();
        let mut sh_has_pipefail = false;
        let mut test_flock = TestFlockTracker::default();

        for line in diff.lines() {
            if let Some(raw_path) = line.strip_prefix("+++ b/").or_else(|| line.strip_prefix("+++ ")) {
                canvas_sizing.flush_closed(&current_file, &mut violations);
                canvas_mouseup.reset();
                test_flock.flush_and_reset(&mut violations);
                current_file = raw_path.trim().to_string();
                current_line = 0;
                cfg_test.reset();
                file_cfg_mask = load_repo_rs_cfg_test_mask(repo_root, &current_file);
                sh_has_pipefail = load_repo_sh_has_pipefail(repo_root, &current_file);
                in_ui_render_fn = false;
                bg_exec.reset();
                event_handler.reset();
                seen_tmp_path_in_fn = false;
                in_absolute_chain = false;
                in_resizable_panel_chain = false;
                if current_file != "/dev/null" && is_hadron_workspace_path(&current_file) {
                    violations.push(InvariantViolation {
                        rule_name: "Untracked .hadron/ Guard".to_string(),
                        file_path: current_file.clone(),
                        line_number: 1,
                        snippet: line.trim().to_string(),
                    });
                }
                continue;
            }

            if line.starts_with("@@ ") {
                canvas_sizing.flush_closed(&current_file, &mut violations);
                canvas_mouseup.reset();
                test_flock.flush_and_reset(&mut violations);
                if let Some(plus_idx) = line.find('+') {
                    let num_part = &line[plus_idx + 1..];
                    let num_str = num_part.split([',', ' ']).next().unwrap_or("0");
                    current_line = num_str.parse::<usize>().unwrap_or(0).saturating_sub(1);
                }
                let ctx = hunk_context_after_at(line);
                cfg_test.enter_hunk_context(ctx);
                in_ui_render_fn = is_ui_render_signature(ctx);
                bg_exec.reset();
                if is_background_offload_marker(ctx) {
                    bg_exec.depth = 1;
                }
                event_handler.reset();
                seen_tmp_path_in_fn = false;
                in_absolute_chain = false;
                in_resizable_panel_chain = false;
                continue;
            }

            if line.starts_with('-') {
                continue;
            }

            let is_added = line.starts_with('+') && !line.starts_with("+++");
            let code_line = if is_added { &line[1..] } else { line.strip_prefix(' ').unwrap_or(line) };
            let trimmed = code_line.trim();
            current_line += 1;

            // Track `#[cfg(test)]` modules/items via brace depth so in-file unit tests
            // never trip production rules without suppressing rules for items below them.
            let (brace_scan_text, in_cfg_test) = cfg_test.begin_line(code_line);
            if brace_scan_text.is_empty() && trimmed.starts_with("#[cfg(test)]") {
                canvas_sizing.flush_closed(&current_file, &mut violations);
                canvas_mouseup.reset();
                continue;
            }

            // Track UI render function vs background offload, event-handler closure,
            // and per-function ad-hoc `.tmp` path construction context.
            let mut opened_event_handler_on_line = false;
            let mut opened_bg_exec_on_line = false;
            if !is_comment_or_string_line(trimmed) {
                if is_ui_render_signature(trimmed) {
                    canvas_sizing.flush_closed(&current_file, &mut violations);
                    canvas_mouseup.reset();
                    in_ui_render_fn = true;
                    bg_exec.reset();
                    event_handler.reset();
                    seen_tmp_path_in_fn = false;
                    in_absolute_chain = false;
                    in_resizable_panel_chain = false;
                } else if is_fn_boundary(trimmed) {
                    canvas_sizing.flush_closed(&current_file, &mut violations);
                    test_flock.flush_and_reset(&mut violations);
                    in_ui_render_fn = false;
                    bg_exec.reset();
                    event_handler.reset();
                    seen_tmp_path_in_fn = false;
                    in_absolute_chain = false;
                    in_resizable_panel_chain = false;
                }
                if is_background_offload_marker(trimmed) {
                    opened_bg_exec_on_line = true;
                    bg_exec.mark_opened();
                }
                if has_event_handler_opener(trimmed) {
                    opened_event_handler_on_line = true;
                    event_handler.mark_opened();
                }
            }
            if !is_comment_line(trimmed) && has_adhoc_tmp_marker(trimmed) {
                seen_tmp_path_in_fn = true;
            }
            let in_background_exec = bg_exec.is_active(opened_bg_exec_on_line);
            let in_event_handler = event_handler.is_active(opened_event_handler_on_line);
            let file_mask_in_cfg_test = current_line > 0
                && file_cfg_mask
                    .get(current_line - 1)
                    .copied()
                    .unwrap_or(false);
            let effective_in_cfg_test = file_mask_in_cfg_test || in_cfg_test;
            let is_prod_rs = current_file.ends_with(".rs")
                && !is_test_or_build_path(&current_file)
                && !effective_in_cfg_test;
            let absolute_overridden_by_relative = is_prod_rs
                && is_chamber_render_path(&current_file)
                && !is_comment_or_string_line(trimmed)
                && update_absolute_chain_on_line(trimmed, &mut in_absolute_chain);
            let resizable_panel_input_size = is_prod_rs
                && is_chamber_source_path(&current_file)
                && !is_comment_or_string_line(trimmed)
                && update_resizable_panel_chain_on_line(trimmed, &mut in_resizable_panel_chain);
            if is_prod_rs && is_chamber_render_path(&current_file) {
                canvas_sizing.process_line(
                    &current_file,
                    current_line,
                    is_added,
                    trimmed,
                    &mut violations,
                );
                canvas_mouseup.process_line(
                    &current_file,
                    current_line,
                    is_added,
                    trimmed,
                    &mut violations,
                );
            } else {
                canvas_sizing.flush_closed(&current_file, &mut violations);
                canvas_mouseup.reset();
            }

            if current_file.ends_with(".sh") && line_enables_sh_pipefail(trimmed) {
                sh_has_pipefail = true;
            }

            let is_test_rs = current_file.ends_with(".rs")
                && !current_file.ends_with("build.rs")
                && (is_common_test_path(&current_file) || effective_in_cfg_test);
            if is_test_rs && !is_comment_or_string_line(trimmed) {
                test_flock.record_line(&current_file, current_line, is_added, trimmed);
            }

            if is_added {

                // 1. Ban Allow Dead Code: Only in Rust production source files (.rs, not in tests/, benches/, or examples/)
                if is_prod_rs {
                    // Must be an actual Rust attribute, not a comment, docstring, or string literal
                    if (trimmed.starts_with("#[allow(") || trimmed.starts_with("#![allow("))
                        && trimmed.contains("dead_code")
                    {
                        push_unless_waived(
                            &mut violations,
                            trimmed,
                            None,
                            InvariantViolation {
                                rule_name: "Ban Allow Dead Code".to_string(),
                                file_path: current_file.clone(),
                                line_number: current_line,
                                snippet: trimmed.to_string(),
                            },
                        );
                    }
                }

                // 2. One Font Family: GPUI font stack cannot be comma-separated
                if current_file.ends_with(".rs")
                    && (current_file.contains("crates/hadron-chamber") || current_file.contains("theme"))
                {
                    if (trimmed.contains("font_family =") || trimmed.contains("font_family:"))
                        && trimmed.contains(',')
                        && !is_comment_or_string_line(trimmed)
                    {
                        push_unless_waived(
                            &mut violations,
                            trimmed,
                            None,
                            InvariantViolation {
                                rule_name: "One Font Family".to_string(),
                                file_path: current_file.clone(),
                                line_number: current_line,
                                snippet: trimmed.to_string(),
                            },
                        );
                    }
                }

                // 3. WSL-Wrapped Git/GH (`always.md`): production git/gh calls must route via
                // `hadron_lattice::wsl::git_command` / `wsl_aware_command` so WSL UNC repos work on Windows.
                if is_prod_rs
                    && !is_wsl_command_exempt_path(&current_file)
                    && !is_comment_or_string_line(trimmed)
                    && has_raw_git_or_gh_command(trimmed)
                {
                    push_unless_waived(
                        &mut violations,
                        trimmed,
                        None,
                        InvariantViolation {
                            rule_name: "WSL-Wrapped Git/GH".to_string(),
                            file_path: current_file.clone(),
                            line_number: current_line,
                            snippet: trimmed.to_string(),
                        },
                    );
                }

                // 4. UI Render-Thread I/O Guard (`always.md`): Chamber UI paths (`app/render/`,
                // `app/settings/`, `app/widgets.rs`, `app/mod.rs`) must never spawn subprocesses
                // or call `available_parallelism()`, and must never perform synchronous `std::fs::` /
                // aliased `fs::` or path-stat I/O anywhere in `app/render/`, `app/settings/`, or
                // `app/widgets.rs` outside background-executor closures (and inside UI methods in
                // `app/mod.rs`, `app/reload.rs`, `app/actions.rs`, `app/actions/*.rs`).
                let is_strict_ui_sync_io = is_chamber_strict_ui_path(&current_file)
                    && !in_background_exec
                    && (has_sync_fs_io(trimmed) || has_sync_path_stat(trimmed));
                let is_ui_path_process_or_parallelism = is_chamber_ui_path(&current_file)
                    && (has_ui_subprocess_call(trimmed) || has_available_parallelism(trimmed));
                let is_ui_method_io = in_ui_render_fn
                    && !in_background_exec
                    && (has_sync_fs_io(trimmed)
                        || has_sync_path_stat(trimmed)
                        || has_ui_subprocess_call(trimmed)
                        || has_available_parallelism(trimmed));
                if is_prod_rs
                    && is_chamber_ui_method_path(&current_file)
                    && !is_comment_or_string_line(trimmed)
                    && (is_strict_ui_sync_io || is_ui_path_process_or_parallelism || is_ui_method_io)
                {
                    push_unless_waived(
                        &mut violations,
                        trimmed,
                        None,
                        InvariantViolation {
                            rule_name: "UI Render-Thread I/O Guard".to_string(),
                            file_path: current_file.clone(),
                            line_number: current_line,
                            snippet: trimmed.to_string(),
                        },
                    );
                }

                // 5. GPUI Absolute-Overridden-By-Relative Guard: calling `.relative()` after
                // `.absolute()` on the same element resets positioning back to relative.
                if absolute_overridden_by_relative {
                    push_unless_waived(
                        &mut violations,
                        trimmed,
                        None,
                        InvariantViolation {
                            rule_name: "GPUI Absolute-Overridden-By-Relative Guard".to_string(),
                            file_path: current_file.clone(),
                            line_number: current_line,
                            snippet: trimmed.to_string(),
                        },
                    );
                }

                // 6. Hidden PowerShell Wrapper Guard: production Chamber code outside `sys.rs`
                // must route `powershell.exe` through `crate::sys::hidden_powershell_*`.
                if is_prod_rs
                    && is_chamber_source_path(&current_file)
                    && !is_chamber_sys_path(&current_file)
                    && !is_comment_or_string_line(trimmed)
                    && has_raw_powershell_command(trimmed)
                {
                    push_unless_waived(
                        &mut violations,
                        trimmed,
                        None,
                        InvariantViolation {
                            rule_name: "Hidden PowerShell Wrapper Guard".to_string(),
                            file_path: current_file.clone(),
                            line_number: current_line,
                            snippet: trimmed.to_string(),
                        },
                    );
                }

                // 5. State Hooks Outside Render (`always.md`): `window.use_state` /
                // `window.use_keyed_state` panic outside render prepaint (`self.current_view()`).
                if is_prod_rs
                    && is_chamber_ui_method_path(&current_file)
                    && !is_comment_or_string_line(trimmed)
                    && in_event_handler
                    && has_window_state_hook(trimmed)
                {
                    push_unless_waived(
                        &mut violations,
                        trimmed,
                        None,
                        InvariantViolation {
                            rule_name: "State Hooks Outside Render".to_string(),
                            file_path: current_file.clone(),
                            line_number: current_line,
                            snippet: trimmed.to_string(),
                        },
                    );
                }

                // 6. SSOT Atomic Write Guard: ad-hoc `.tmp` write/rename patterns outside
                // `crates/hadron-lattice/src/json_store.rs` must route through SSOT
                // `hadron_lattice::json_store::write_{bytes,text,json}_atomic`.
                if is_prod_rs
                    && !is_atomic_write_ssot_path(&current_file)
                    && !is_comment_or_string_line(trimmed)
                    && ((has_fs_rename(trimmed)
                        && (seen_tmp_path_in_fn || has_adhoc_tmp_marker(trimmed)))
                        || (has_fs_write(trimmed) && has_adhoc_tmp_marker(trimmed)))
                {
                    push_unless_waived(
                        &mut violations,
                        trimmed,
                        None,
                        InvariantViolation {
                            rule_name: "SSOT Atomic Write Guard".to_string(),
                            file_path: current_file.clone(),
                            line_number: current_line,
                            snippet: trimmed.to_string(),
                        },
                    );
                }

                // 7. Silent Persistence Error Drop Guard (Rule 8): do not discard `Result`
                // from secret store, schedule registry, or team persistence writes via `let _ =`.
                if is_prod_rs
                    && !is_comment_or_string_line(trimmed)
                    && has_silent_persistence_error_drop(trimmed)
                {
                    push_unless_waived(
                        &mut violations,
                        trimmed,
                        None,
                        InvariantViolation {
                            rule_name: "Silent Persistence Error Drop Guard".to_string(),
                            file_path: current_file.clone(),
                            line_number: current_line,
                            snippet: trimmed.to_string(),
                        },
                    );
                }

                // 8. Danger Color Token Guard: `theme::danger()` (#ef4444) is reserved strictly
                // for window close-button hover in `app/widgets.rs`; UI alerts/errors must use
                // `theme::error()`.
                if is_prod_rs
                    && is_chamber_source_path(&current_file)
                    && !is_danger_token_exempt_path(&current_file)
                    && !is_comment_or_string_line(trimmed)
                    && has_prod_danger_token_call(trimmed)
                {
                    push_unless_waived(
                        &mut violations,
                        trimmed,
                        None,
                        InvariantViolation {
                            rule_name: "Danger Color Token Guard".to_string(),
                            file_path: current_file.clone(),
                            line_number: current_line,
                            snippet: format!("{trimmed} // use theme::error() instead of theme::danger()"),
                        },
                    );
                }

                // 9. Production Lock Unwrap/Expect Guard: production mutex/rwlock calls must
                // recover from poisoning (`.unwrap_or_else(|e| e.into_inner())` or `?`),
                // never panic via `.unwrap()` / `.expect(...)`.
                if is_prod_rs
                    && !is_comment_or_string_line(trimmed)
                    && has_prod_lock_unwrap_or_expect(trimmed)
                {
                    push_unless_waived(
                        &mut violations,
                        trimmed,
                        None,
                        InvariantViolation {
                            rule_name: "Production Lock Unwrap/Expect Guard".to_string(),
                            file_path: current_file.clone(),
                            line_number: current_line,
                            snippet: trimmed.to_string(),
                        },
                    );
                }

                // 10. MCP Tool Root Jail Guard: `hadron-forge-mcp/src/tools/` must route paths
                // through `resolve_jailed_path*`, never raw `self.root.join(...)` / `self.root.path().join(...)`.
                if is_prod_rs
                    && is_mcp_tools_path(&current_file)
                    && !is_mcp_root_join_exempt_path(&current_file)
                    && !is_comment_or_string_line(trimmed)
                    && has_unjailed_mcp_root_join(trimmed)
                {
                    push_unless_waived(
                        &mut violations,
                        trimmed,
                        None,
                        InvariantViolation {
                            rule_name: "MCP Tool Root Jail Guard".to_string(),
                            file_path: current_file.clone(),
                            line_number: current_line,
                            snippet: trimmed.to_string(),
                        },
                    );
                }

                // 11. Unguarded Git Diff Separator Guard: dynamic `git diff` invocations must
                // pass `"--"` to prevent option/pathspec ambiguity alongside `is_safe_git_ref`.
                if is_prod_rs
                    && !is_comment_or_string_line(trimmed)
                    && has_unguarded_git_diff(trimmed)
                {
                    push_unless_waived(
                        &mut violations,
                        trimmed,
                        None,
                        InvariantViolation {
                            rule_name: "Unguarded Git Diff Separator Guard".to_string(),
                            file_path: current_file.clone(),
                            line_number: current_line,
                            snippet: trimmed.to_string(),
                        },
                    );
                }

                // 12. Backend Unbounded Subprocess Guard (`always.md`): production backend
                // commands must run through SSOT `hadron_lattice::sys::process::run_bounded`
                // (or `hadron_forge::exec::run_bounded`), never unbounded `.output()`,
                // `.status()`, synchronous `.wait_with_output()`, or bare synchronous `.wait()`.
                if is_prod_rs
                    && is_backend_subprocess_guarded_path(&current_file)
                    && !is_comment_or_string_line(trimmed)
                    && has_backend_unbounded_subprocess_call(&current_file, trimmed)
                {
                    push_unless_waived(
                        &mut violations,
                        trimmed,
                        None,
                        InvariantViolation {
                            rule_name: "Backend Unbounded Subprocess Guard".to_string(),
                            file_path: current_file.clone(),
                            line_number: current_line,
                            snippet: format!(
                                "{trimmed} // use hadron_lattice::sys::process::run_bounded (or hadron_forge::exec::run_bounded)"
                            ),
                        },
                    );
                }

                // 13. Windows Custom Titlebar Zoom Guard (`always.md`): on Windows `window.zoom_window()`
                // unconditionally maximizes and never restores; titlebar maximize/restore must go
                // through SSOT `widgets::control_button` (`WindowControlArea::Max`).
                if is_prod_rs
                    && is_chamber_source_path(&current_file)
                    && !is_chamber_widgets_path(&current_file)
                    && !is_comment_or_string_line(trimmed)
                    && has_window_zoom_window_call(trimmed)
                {
                    push_unless_waived(
                        &mut violations,
                        trimmed,
                        None,
                        InvariantViolation {
                            rule_name: "Windows Custom Titlebar Zoom Guard".to_string(),
                            file_path: current_file.clone(),
                            line_number: current_line,
                            snippet: format!(
                                "{trimmed} // route maximize/restore through widgets::control_button (WindowControlArea::Max)"
                            ),
                        },
                    );
                }

                // 14. GPUI Bare-Key Panel Binding Guard: bare-key shortcuts scoped to a `...Rail`
                // context (string literal or raw `*_KEY_CONTEXT` / `*_RAIL_CONTEXT` constant) and
                // `const *_BINDING_CONTEXT` Rail predicates must exclude `!Input` (e.g.
                // `"GitRail && !Input"`) so nested inputs work.
                if is_prod_rs
                    && is_chamber_source_path(&current_file)
                    && !is_comment_or_string_line(trimmed)
                    && has_unguarded_rail_bare_key_binding(trimmed)
                {
                    push_unless_waived(
                        &mut violations,
                        trimmed,
                        None,
                        InvariantViolation {
                            rule_name: "GPUI Bare-Key Panel Binding Guard".to_string(),
                            file_path: current_file.clone(),
                            line_number: current_line,
                            snippet: format!(
                                "{trimmed} // use a `*_BINDING_CONTEXT` with `&& !Input` for bare-key Rail KeyBindings"
                            ),
                        },
                    );
                }

                // 15. GPUI ResizablePanel API Guard: `StyleSized::input_size` injects padding/`h_6`
                // and leaves `ResizablePanel::initial_size == None` (forcing a 50/50 split). Use
                // `ResizablePanel::size(...)` / `.size_range(...)` or a persistent flex split instead.
                if resizable_panel_input_size {
                    push_unless_waived(
                        &mut violations,
                        trimmed,
                        None,
                        InvariantViolation {
                            rule_name: "GPUI ResizablePanel API Guard".to_string(),
                            file_path: current_file.clone(),
                            line_number: current_line,
                            snippet: format!(
                                "{trimmed} // use ResizablePanel::size(...) or a persistent flex split, not StyleSized::input_size(...)"
                            ),
                        },
                    );
                }

                // 16. Shell Pipefail Grep-Q SIGPIPE Guard: under `set -euo pipefail`, piping into
                // `grep -q` causes intermittent SIGPIPE failures when `grep` exits on the first match.
                if current_file.ends_with(".sh")
                    && sh_has_pipefail
                    && has_sh_pipe_into_grep_quiet(trimmed)
                {
                    push_unless_waived(
                        &mut violations,
                        trimmed,
                        None,
                        InvariantViolation {
                            rule_name: SHELL_PIPEFAIL_GREP_Q_RULE.to_string(),
                            file_path: current_file.clone(),
                            line_number: current_line,
                            snippet: format!(
                                "{trimmed} // capture stdout into a variable then `grep -Fq <<< \"$out\"` to avoid SIGPIPE under pipefail"
                            ),
                        },
                    );
                }

                // 17. Chamber Render Global AtomicBool Guard: drag/hover state in `app/render/`
                // must live on per-instance `Chamber` fields, never process-global `static ... AtomicBool`.
                if is_prod_rs
                    && is_chamber_render_path(&current_file)
                    && !is_comment_or_string_line(trimmed)
                    && has_render_global_atomic_bool(trimmed)
                {
                    push_unless_waived(
                        &mut violations,
                        trimmed,
                        None,
                        InvariantViolation {
                            rule_name: CHAMBER_RENDER_GLOBAL_ATOMIC_RULE.to_string(),
                            file_path: current_file.clone(),
                            line_number: current_line,
                            snippet: format!(
                                "{trimmed} // store drag/UI flags per-instance on Chamber, not in a process-global static AtomicBool"
                            ),
                        },
                    );
                }

                // 12. Any additional custom regex rules registered in self.rules
                for (name, re) in &self.rules {
                    if name == "Ban Allow Dead Code" || name == "One Font Family" {
                        continue;
                    }
                    if re.is_match(trimmed) {
                        push_unless_waived(
                            &mut violations,
                            trimmed,
                            None,
                            InvariantViolation {
                                rule_name: name.clone(),
                                file_path: current_file.clone(),
                                line_number: current_line,
                                snippet: trimmed.to_string(),
                            },
                        );
                    }
                }

                // 12. Declarative project gate rules (.hadron/rules.json)
                if !self.project_rules.is_empty() {
                    let raw_line = code_line.strip_suffix('\r').unwrap_or(code_line);
                    let in_test_context = is_common_test_path(&current_file)
                        || (current_file.ends_with(".rs") && effective_in_cfg_test);
                    for rule in &self.project_rules {
                        if !rule_applies_to_file(rule, &current_file, in_test_context) {
                            continue;
                        }
                        if rule.regex.is_match(raw_line) {
                            let rule_name = if rule.name.trim().is_empty() {
                                rule.id.clone()
                            } else {
                                rule.name.clone()
                            };
                            let snippet = if rule.message.trim().is_empty() {
                                trimmed.to_string()
                            } else {
                                format!("{trimmed} — {}", rule.message.trim())
                            };
                            let violation = InvariantViolation {
                                rule_name,
                                file_path: current_file.clone(),
                                line_number: current_line,
                                snippet,
                            };
                            match rule.severity {
                                RuleSeverity::Block => push_unless_waived(
                                    &mut violations,
                                    raw_line,
                                    Some(&rule.id),
                                    violation,
                                ),
                                RuleSeverity::Warn => push_unless_waived(
                                    &mut warnings,
                                    raw_line,
                                    Some(&rule.id),
                                    violation,
                                ),
                            }
                        }
                    }
                }
            }

            if !is_comment_or_string_line(trimmed) {
                event_handler.advance_line(trimmed, brace_scan_text);
                bg_exec.advance_line(trimmed, brace_scan_text);
            }

            cfg_test.finish_line(brace_scan_text);
        }
        canvas_sizing.flush_closed(&current_file, &mut violations);
        test_flock.flush_and_reset(&mut violations);

        CustomRuleEvaluation {
            blocks: violations,
            warnings,
        }
    }

    pub fn lint_file(&self, path: &str, content: &str) -> Vec<InvariantViolation> {
        // If content looks like a unified diff, parse as diff
        if content.starts_with("diff --git") || content.contains("\n+++ b/") {
            return self.lint_diff(content);
        }

        let mut violations = Vec::new();
        let mut cfg_test = CfgTestTracker::new();
        for (idx, line) in content.lines().enumerate() {
            let trimmed = line.trim();
            let (brace_scan_text, in_cfg_test) = cfg_test.begin_line(line);

            if path.ends_with(".rs") && !is_test_or_build_path(path) {
                if (trimmed.starts_with("#[allow(") || trimmed.starts_with("#![allow("))
                    && trimmed.contains("dead_code")
                {
                    push_unless_waived(
                        &mut violations,
                        trimmed,
                        None,
                        InvariantViolation {
                            rule_name: "Ban Allow Dead Code".to_string(),
                            file_path: path.to_string(),
                            line_number: idx + 1,
                            snippet: trimmed.to_string(),
                        },
                    );
                }
            }

            for (name, re) in &self.rules {
                if name == "Ban Allow Dead Code" {
                    continue;
                }
                if re.is_match(line) {
                    push_unless_waived(
                        &mut violations,
                        line,
                        None,
                        InvariantViolation {
                            rule_name: name.clone(),
                            file_path: path.to_string(),
                            line_number: idx + 1,
                            snippet: trimmed.to_string(),
                        },
                    );
                }
            }

            if !self.project_rules.is_empty() {
                let raw_line = line.strip_suffix('\r').unwrap_or(line);
                let in_test_context =
                    is_common_test_path(path) || (path.ends_with(".rs") && in_cfg_test);
                for rule in &self.project_rules {
                    if rule.severity != RuleSeverity::Block
                        || !rule_applies_to_file(rule, path, in_test_context)
                    {
                        continue;
                    }
                    if rule.regex.is_match(raw_line) {
                        push_unless_waived(
                            &mut violations,
                            raw_line,
                            Some(&rule.id),
                            InvariantViolation {
                                rule_name: if rule.name.trim().is_empty() {
                                    rule.id.clone()
                                } else {
                                    rule.name.clone()
                                },
                                file_path: path.to_string(),
                                line_number: idx + 1,
                                snippet: if rule.message.trim().is_empty() {
                                    trimmed.to_string()
                                } else {
                                    format!("{trimmed} — {}", rule.message.trim())
                                },
                            },
                        );
                    }
                }
            }

            cfg_test.finish_line(brace_scan_text);
        }
        violations
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_invariant_linter_bans_unqualified_colors() {
        let mut linter = InvariantLinter::new();
        linter.add_forbidden_pattern("One Font Family", r"font_family\s*=\s*.*,");

        let code_bad = "theme.font_family = \"JetBrains Mono, Menlo, monospace\";";
        let violations = linter.lint_file("crates/hadron-chamber/src/app/theme.rs", code_bad);
        assert_eq!(violations.len(), 1);
        assert_eq!(violations[0].rule_name, "One Font Family");
    }

    #[test]
    fn test_invariant_linter_diff_ignores_docs_and_strings() {
        let linter = InvariantLinter::new();
        let dead_code_attr = format!("#[allow({}_code)]", "dead");
        let diff = format!(
            "\ndiff --git a/docs/CHANGELOG.md b/docs/CHANGELOG.md\n\
             --- a/docs/CHANGELOG.md\n\
             +++ b/docs/CHANGELOG.md\n\
             @@ -10,2 +10,4 @@\n\
             +- Wired InvariantLinter into merge gate land path to ban {dead_code_attr} in production code paths\n\
             diff --git a/crates/hadron-chamber/src/app/render/overlays.rs b/crates/hadron-chamber/src/app/render/overlays.rs\n\
             --- a/crates/hadron-chamber/src/app/render/overlays.rs\n\
             +++ b/crates/hadron-chamber/src/app/render/overlays.rs\n\
             @@ -30,2 +30,4 @@\n\
             +            \"Rule 1 Gate Enforcement: Pre-merge InvariantLinter banning {dead_code_attr} in production paths\",\n"
        );
        let violations = linter.lint_diff(&diff);
        assert_eq!(violations.len(), 0);
    }

    #[test]
    fn test_invariant_linter_diff_catches_rust_attribute() {
        let linter = InvariantLinter::new();
        let dead_code_attr = format!("#[allow({}_code)]", "dead");
        let diff = format!(
            "\ndiff --git a/crates/hadron-gluon/src/foo.rs b/crates/hadron-gluon/src/foo.rs\n\
             --- a/crates/hadron-gluon/src/foo.rs\n\
             +++ b/crates/hadron-gluon/src/foo.rs\n\
             @@ -5,2 +5,4 @@\n\
             +{dead_code_attr}\n\
             +pub struct UnwiredScaffolding;\n"
        );
        let violations = linter.lint_diff(&diff);
        assert_eq!(violations.len(), 1);
        assert_eq!(violations[0].rule_name, "Ban Allow Dead Code");
        assert_eq!(violations[0].file_path, "crates/hadron-gluon/src/foo.rs");
    }

    #[test]
    fn test_invariant_linter_catches_raw_git_and_gh_in_production() {
        let linter = InvariantLinter::new();
        let raw_git = concat!("std::process::Command::new(\"", "git", "\")");
        let raw_gh = concat!("Command::new(\"", "gh", "\")");
        let diff = format!(
            "\ndiff --git a/crates/hadron-gluon/src/foo.rs b/crates/hadron-gluon/src/foo.rs\n\
             --- a/crates/hadron-gluon/src/foo.rs\n\
             +++ b/crates/hadron-gluon/src/foo.rs\n\
             @@ -10,1 +10,3 @@ fn run_git()\n\
             +    let mut c = {raw_git};\n\
             +    let mut g = {raw_gh};\n"
        );
        let violations = linter.lint_diff(&diff);
        assert_eq!(violations.len(), 2);
        assert!(violations.iter().all(|v| v.rule_name == "WSL-Wrapped Git/GH"));
    }

    #[test]
    fn test_invariant_linter_allows_git_in_tests_wsl_build_and_comments() {
        let linter = InvariantLinter::new();
        let raw_git = concat!("Command::new(\"", "git", "\")");
        let diff = format!(
            "\ndiff --git a/crates/hadron-lattice/src/wsl.rs b/crates/hadron-lattice/src/wsl.rs\n\
             +++ b/crates/hadron-lattice/src/wsl.rs\n\
             @@ -1,1 +1,2 @@\n\
             +    let _ = {raw_git};\n\
             diff --git a/crates/hadron-gluon/build.rs b/crates/hadron-gluon/build.rs\n\
             +++ b/crates/hadron-gluon/build.rs\n\
             @@ -1,1 +1,2 @@\n\
             +    let _ = {raw_git};\n\
             diff --git a/crates/hadron-gluon/src/foo.rs b/crates/hadron-gluon/src/foo.rs\n\
             +++ b/crates/hadron-gluon/src/foo.rs\n\
             @@ -1,1 +1,6 @@\n\
             +    // Never use {raw_git} directly\n\
             +#[cfg(test)]\n\
             +mod tests {{\n\
             +    fn helper() {{ let _ = {raw_git}; }}\n\
             +}}\n"
        );
        let violations = linter.lint_diff(&diff);
        assert!(violations.is_empty(), "expected no violations, got: {violations:?}");
    }

    #[test]
    fn test_invariant_linter_catches_ui_render_thread_io_and_allows_background_exec() {
        let linter = InvariantLinter::new();
        let cmd_new = concat!("std::process::Command::", "new(\"ls\")");
        let diff = format!(
            "\ndiff --git a/crates/hadron-chamber/src/app/render/chat.rs b/crates/hadron-chamber/src/app/render/chat.rs\n\
             +++ b/crates/hadron-chamber/src/app/render/chat.rs\n\
             @@ -10,1 +10,5 @@ fn render_chat(&mut self, window: &mut Window, cx: &mut Context<Self>)\n\
             +    let _ = std::fs::read_to_string(\"foo\");\n\
             +    let _ = {cmd_new};\n\
             +    cx.background_executor().spawn(async move {{\n\
             +        let _ = std::fs::read_to_string(\"ok_in_bg\");\n\
             +    }});\n"
        );
        let violations = linter.lint_diff(&diff);
        assert_eq!(violations.len(), 2, "expected 2 violations, got: {violations:?}");
        assert!(violations.iter().all(|v| v.rule_name == "UI Render-Thread I/O Guard"));
    }

    #[test]
    fn test_invariant_linter_cfg_test_mod_semicolon_does_not_suppress_prod_below() {
        let linter = InvariantLinter::new();
        let raw_git = concat!("Command::new(\"", "git", "\")");
        let diff = format!(
            "\ndiff --git a/crates/hadron-gluon/src/engine.rs b/crates/hadron-gluon/src/engine.rs\n\
             +++ b/crates/hadron-gluon/src/engine.rs\n\
             @@ -1,1 +1,4 @@\n\
             +#[cfg(test)]\n\
             +mod tests;\n\
             +fn prod() {{ let _ = {raw_git}; }}\n"
        );
        let violations = linter.lint_diff(&diff);
        assert_eq!(violations.len(), 1);
        assert_eq!(violations[0].rule_name, "WSL-Wrapped Git/GH");
    }

    #[test]
    fn test_invariant_linter_flags_untracked_hadron_diffs_and_allows_deletions() {
        let linter = InvariantLinter::new();
        let diff = "\
diff --git a/.hadron/docs/plans/foo.md b/.hadron/docs/plans/foo.md
new file mode 100644
--- /dev/null
+++ b/.hadron/docs/plans/foo.md
@@ -0,0 +1 @@
+# Secret plan
diff --git a/.hadron/empty.txt b/.hadron/empty.txt
new file mode 100644
--- /dev/null
+++ b/.hadron/empty.txt
diff --git a/.hadron/old.txt b/.hadron/old.txt
deleted file mode 100644
--- a/.hadron/old.txt
+++ /dev/null
@@ -1 +0,0 @@
-removed
";
        let violations = linter.lint_diff(diff);
        assert_eq!(violations.len(), 2, "expected 2 .hadron/ violations, got: {violations:?}");
        assert!(violations.iter().all(|v| v.rule_name == "Untracked .hadron/ Guard"));
        assert_eq!(violations[0].file_path, ".hadron/docs/plans/foo.md");
        assert_eq!(violations[1].file_path, ".hadron/empty.txt");
    }

    #[test]
    fn test_invariant_linter_cfg_test_helper_brace_depth_does_not_suppress_prod_below() {
        let linter = InvariantLinter::new();
        let raw_git = concat!("Command::new(\"", "git", "\")");
        let diff = format!(
            "\ndiff --git a/crates/hadron-gluon/src/engine.rs b/crates/hadron-gluon/src/engine.rs\n\
             +++ b/crates/hadron-gluon/src/engine.rs\n\
             @@ -1,1 +1,11 @@\n\
             +#[cfg(test)]\n\
             +fn helper() {{\n\
             +    let s = \"}}\"; // }}\n\
             +    let _ = {raw_git};\n\
             +}}\n\
             +fn prod() {{\n\
             +    let _ = {raw_git};\n\
             +}}\n\
             @@ -40,1 +48,3 @@ fn prod_later()\n\
             +    let _ = {raw_git};\n\
             @@ -90,1 +100,3 @@ mod tests\n\
             +    let _ = {raw_git};\n"
        );
        let violations = linter.lint_diff(&diff);
        assert_eq!(violations.len(), 2, "expected prod() and prod_later() violations, got: {violations:?}");
        assert!(violations.iter().all(|v| v.rule_name == "WSL-Wrapped Git/GH"));
    }

    #[test]
    fn test_invariant_linter_catches_ui_io_in_settings_widgets_and_app_mod() {
        let linter = InvariantLinter::new();
        let cmd_new = concat!("std::process::Command::", "new(\"ls\")");
        let diff = format!(
            "\ndiff --git a/crates/hadron-chamber/src/app/settings/identity.rs b/crates/hadron-chamber/src/app/settings/identity.rs\n\
             +++ b/crates/hadron-chamber/src/app/settings/identity.rs\n\
             @@ -10,1 +10,8 @@ fn render_skills(&mut self, window: &mut Window, cx: &mut Context<Self>)\n\
             +    let _ = std::fs::read_dir(\"skills\");\n\
             +    cx.background_executor().spawn(async move {{\n\
             +        let _ = std::fs::read_dir(\"ok_bg\");\n\
             +    }});\n\
             +    let _ = std::fs::read_to_string(\"bad_after_bg_close\");\n\
             +fn non_render_helper() {{\n\
             +    let _ = std::fs::read_to_string(\"bad_non_render_in_settings\");\n\
             +}}\n\
             diff --git a/crates/hadron-chamber/src/app/render/visualizer.rs b/crates/hadron-chamber/src/app/render/visualizer.rs\n\
             +++ b/crates/hadron-chamber/src/app/render/visualizer.rs\n\
             @@ -10,1 +10,3 @@ fn helper()\n\
             +    let _ = std::path::Path::new(\"x\").is_dir();\n\
             diff --git a/crates/hadron-chamber/src/workspace_io.rs b/crates/hadron-chamber/src/workspace_io.rs\n\
             +++ b/crates/hadron-chamber/src/workspace_io.rs\n\
             @@ -1,1 +1,3 @@ pub fn pure_bg_helper()\n\
             +    let _ = std::fs::read_to_string(\"ok_in_workspace_io\");\n\
             diff --git a/crates/hadron-chamber/src/app/widgets.rs b/crates/hadron-chamber/src/app/widgets.rs\n\
             +++ b/crates/hadron-chamber/src/app/widgets.rs\n\
             @@ -20,1 +20,2 @@ fn helper()\n\
             +    let _ = {cmd_new};\n\
             diff --git a/crates/hadron-chamber/src/app/mod.rs b/crates/hadron-chamber/src/app/mod.rs\n\
             +++ b/crates/hadron-chamber/src/app/mod.rs\n\
             @@ -30,1 +30,5 @@ fn render(&mut self, window: &mut Window, cx: &mut Context<Self>)\n\
             +    let _ = std::fs::write(\"bad\", b\"x\");\n\
             +pub fn run() {{\n\
             +    let _ = std::fs::read_to_string(\"ok_pre_window_run\");\n\
             +}}\n"
        );
        let violations = linter.lint_diff(&diff);
        assert_eq!(violations.len(), 6, "expected 6 UI I/O violations, got: {violations:?}");
        assert!(violations.iter().all(|v| v.rule_name == "UI Render-Thread I/O Guard"));
        assert_eq!(violations[0].file_path, "crates/hadron-chamber/src/app/settings/identity.rs");
        assert_eq!(violations[1].file_path, "crates/hadron-chamber/src/app/settings/identity.rs");
        assert_eq!(violations[2].file_path, "crates/hadron-chamber/src/app/settings/identity.rs");
        assert_eq!(violations[3].file_path, "crates/hadron-chamber/src/app/render/visualizer.rs");
        assert_eq!(violations[4].file_path, "crates/hadron-chamber/src/app/widgets.rs");
        assert_eq!(violations[5].file_path, "crates/hadron-chamber/src/app/mod.rs");
    }

    #[test]
    fn test_invariant_linter_catches_aliased_fs_io_and_actions_reload_ui_methods() {
        let linter = InvariantLinter::new();
        let diff = "\
diff --git a/crates/hadron-chamber/src/app/actions.rs b/crates/hadron-chamber/src/app/actions.rs
+++ b/crates/hadron-chamber/src/app/actions.rs
@@ -100,1 +100,12 @@ fn handle_cmd(&mut self, window: &mut Window, cx: &mut Context<Self>)
+    let _ = fs::read_to_string(\"bad_alias\");
+    let _ = prefs::read_cached();
+    self.field_write_queue.enqueue(cx, move || {
+        let _ = fs::write(\"ok_queued\", b\"x\");
+    });
+fn pure_bg_helper() {
+    let _ = fs::read_to_string(\"ok_bg_fn\");
+}
diff --git a/crates/hadron-chamber/src/app/reload.rs b/crates/hadron-chamber/src/app/reload.rs
+++ b/crates/hadron-chamber/src/app/reload.rs
@@ -50,1 +50,3 @@ fn reload_if_changed(&mut self, cx: &mut Context<Self>)
+    let _ = fs::metadata(\"bad_reload_stat\");
";
        let violations = linter.lint_diff(diff);
        assert_eq!(violations.len(), 2, "expected 2 UI I/O violations, got: {violations:?}");
        assert!(violations.iter().all(|v| v.rule_name == "UI Render-Thread I/O Guard"));
        assert_eq!(violations[0].file_path, "crates/hadron-chamber/src/app/actions.rs");
        assert_eq!(violations[1].file_path, "crates/hadron-chamber/src/app/reload.rs");
    }

    #[test]
    fn test_invariant_linter_catches_ui_methods_in_actions_submodules() {
        let linter = InvariantLinter::new();
        let diff = "\
diff --git a/crates/hadron-chamber/src/app/actions/eval_cmd.rs b/crates/hadron-chamber/src/app/actions/eval_cmd.rs
+++ b/crates/hadron-chamber/src/app/actions/eval_cmd.rs
@@ -10,1 +10,10 @@ fn run_eval(&mut self, window: &mut Window, cx: &mut Context<Self>)
+    let _ = std::fs::read_to_string(\"bad_submodule_io\");
+    cx.background_executor().spawn(async move {
+        let _ = std::fs::read_to_string(\"ok_bg_submodule_io\");
+    });
+fn pure_eval_helper() {
+    let _ = std::fs::read_to_string(\"ok_pure_helper\");
+}
";
        let violations = linter.lint_diff(diff);
        assert_eq!(violations.len(), 1, "expected 1 UI I/O violation, got: {violations:?}");
        assert_eq!(violations[0].rule_name, "UI Render-Thread I/O Guard");
        assert_eq!(
            violations[0].file_path,
            "crates/hadron-chamber/src/app/actions/eval_cmd.rs"
        );
        assert_eq!(violations[0].line_number, 10);
    }

    #[test]
    fn test_invariant_linter_catches_state_hooks_in_event_handlers_and_allows_render() {
        let linter = InvariantLinter::new();
        let diff = "\
diff --git a/crates/hadron-chamber/src/app/render/chat.rs b/crates/hadron-chamber/src/app/render/chat.rs
+++ b/crates/hadron-chamber/src/app/render/chat.rs
@@ -20,1 +20,11 @@ fn render_chat(&mut self, window: &mut Window, cx: &mut Context<Self>)
+    let ok_handle = window.use_state(cx, |_, _| false);
+    btn.on_click(cx.listener(|this, _, window, cx| {
+        let bad = window.use_state(cx, |_, _| 0);
+        let also_bad = window.use_keyed_state(\"k\", cx, |_, _| 1);
+        let _ = (this, bad, also_bad);
+    }))
+    .on_mouse_down(MouseButton::Left, |_, window, cx| { let _ = window.use_state(cx, |_, _| ()); });
+    let ok_after = window.use_keyed_state(\"after\", cx, |_, _| true);
";
        let violations = linter.lint_diff(diff);
        assert_eq!(violations.len(), 3, "expected 3 State Hooks Outside Render violations, got: {violations:?}");
        assert!(violations.iter().all(|v| v.rule_name == "State Hooks Outside Render"));
    }

    #[test]
    fn test_invariant_linter_catches_adhoc_tmp_write_rename_in_production() {
        let linter = InvariantLinter::new();
        let diff = "\
diff --git a/crates/hadron-gluon/src/adapter/cli.rs b/crates/hadron-gluon/src/adapter/cli.rs
+++ b/crates/hadron-gluon/src/adapter/cli.rs
@@ -330,1 +330,18 @@ fn spill_prompt(path: &Path, body: &str)
+    let tmp = path.with_extension(\"md.tmp\");
+    std::fs::write(&tmp, body)?;
+    std::fs::rename(&tmp, &path)?;
+fn write_multiline(path: &Path, body: &str) {
+    let name = format!(
+        \".{}.{}.tmp\",
+        std::process::id(),
+        1
+    );
+    let tmp = path.with_file_name(name);
+    fs::write(&tmp, body)?;
+    fs::rename(&tmp, path)?;
+}
+fn write_inline(path: &Path, body: &str) {
+    std::fs::write(path.with_extension(\"tmp\"), body)?;
+}
+fn write_pid_ext(path: &Path, body: &str) {
+    let tmp_path = path.with_extension(format!(\"tmp_{}\", std::process::id()));
+    std::fs::write(&tmp_path, body)?;
+    std::fs::rename(&tmp_path, path)?;
+}
";
        let violations = linter.lint_diff(diff);
        assert_eq!(violations.len(), 4, "expected 4 SSOT Atomic Write Guard violations, got: {violations:?}");
        assert!(violations.iter().all(|v| v.rule_name == "SSOT Atomic Write Guard"));
    }

    #[test]
    fn test_invariant_linter_allows_json_store_ssot_tests_cleanup_and_normal_renames() {
        let linter = InvariantLinter::new();
        let diff = "\
diff --git a/crates/hadron-lattice/src/json_store.rs b/crates/hadron-lattice/src/json_store.rs
+++ b/crates/hadron-lattice/src/json_store.rs
@@ -50,1 +50,4 @@ pub fn write_bytes_atomic(path: &Path, bytes: &[u8])
+    tmp_name.push(format!(\".{}.{}.tmp\", std::process::id(), 0));
+    std::fs::write(&tmp, bytes)?;
+    std::fs::rename(&tmp, path)?;
diff --git a/crates/hadron-lattice/src/wire/protocol.rs b/crates/hadron-lattice/src/wire/protocol.rs
+++ b/crates/hadron-lattice/src/wire/protocol.rs
@@ -300,1 +300,9 @@ pub fn remove_rpc_metadata(field_dir: &Path)
+    let tmp = field_dir.join(\".gluon.rpc.tmp\");
+    let _ = std::fs::remove_file(tmp);
+pub fn rename_non_tmp(src: &Path, dst: &Path) {
+    std::fs::rename(src, dst).unwrap();
+}
+pub fn filter_tmp(name: &str, src: &Path, dst: &Path) {
+    if !name.ends_with(\".tmp\") {
+        std::fs::rename(src, dst).unwrap();
+    }
+}
diff --git a/crates/hadron-gluon/src/foo.rs b/crates/hadron-gluon/src/foo.rs
+++ b/crates/hadron-gluon/src/foo.rs
@@ -1,1 +1,14 @@
+    // Never do ad-hoc .tmp + fs::rename; call json_store::write_text_atomic
+#[cfg(test)]
+fn test_helper(path: &Path) {
+    let tmp = path.with_extension(\"md.tmp\");
+    std::fs::write(&tmp, \"x\").unwrap();
+    std::fs::rename(&tmp, path).unwrap();
+}
+fn prod_after_cfg_test(path: &Path) {
+    let tmp = path.with_extension(\"json.tmp\");
+    std::fs::write(&tmp, \"x\").unwrap();
+    std::fs::rename(&tmp, path).unwrap();
+}
";
        let violations = linter.lint_diff(diff);
        assert_eq!(violations.len(), 1, "only prod_after_cfg_test should trigger, got: {violations:?}");
        assert_eq!(violations[0].rule_name, "SSOT Atomic Write Guard");
        assert_eq!(violations[0].file_path, "crates/hadron-gluon/src/foo.rs");
    }

    #[test]
    fn test_invariant_linter_flags_available_parallelism_in_chamber_ui_and_allows_non_ui_and_tests() {
        let linter = InvariantLinter::new();
        let diff = "\
diff --git a/crates/hadron-chamber/src/app/render/stats.rs b/crates/hadron-chamber/src/app/render/stats.rs
+++ b/crates/hadron-chamber/src/app/render/stats.rs
@@ -10,1 +10,7 @@ fn render_stats(&mut self, window: &mut Window, cx: &mut Context<Self>)
+    let cpus = std::thread::available_parallelism().map_or(1, |n| n.get());
+    let ok_alias = cached_available_parallelism();
+    // std::thread::available_parallelism() in comment is fine
+#[cfg(test)]
+mod tests {
+    fn helper() { let _ = std::thread::available_parallelism(); }
+}
diff --git a/crates/hadron-chamber/src/app/widgets.rs b/crates/hadron-chamber/src/app/widgets.rs
+++ b/crates/hadron-chamber/src/app/widgets.rs
@@ -15,1 +15,2 @@ fn helper()
+    let _ = available_parallelism();
diff --git a/crates/hadron-lattice/src/team/mod.rs b/crates/hadron-lattice/src/team/mod.rs
+++ b/crates/hadron-lattice/src/team/mod.rs
@@ -290,1 +290,2 @@ pub(crate) fn logical_cpus()
+    std::thread::available_parallelism().map_or(1, |n| n.get())
";
        let violations = linter.lint_diff(diff);
        assert_eq!(violations.len(), 2, "expected 2 available_parallelism UI violations, got: {violations:?}");
        assert!(violations.iter().all(|v| v.rule_name == "UI Render-Thread I/O Guard"));
        assert_eq!(violations[0].file_path, "crates/hadron-chamber/src/app/render/stats.rs");
        assert_eq!(violations[1].file_path, "crates/hadron-chamber/src/app/widgets.rs");
    }

    #[test]
    fn test_invariant_linter_catches_absolute_overridden_by_relative_and_allows_separate_elements() {
        let linter = InvariantLinter::new();
        let diff = "\
diff --git a/crates/hadron-chamber/src/app/render/overlays.rs b/crates/hadron-chamber/src/app/render/overlays.rs
+++ b/crates/hadron-chamber/src/app/render/overlays.rs
@@ -10,1 +10,27 @@ fn render_overlay(&mut self)
+    let bad_single = div().absolute().top_0().relative();
+    let bad_multi = div()
+        .absolute()
+        .left(gpui::relative(0.5))
+        .relative();
+    let ok_dot = div()
+        .absolute()
+        .bottom_0();
+    let ok_parent = div()
+        .relative()
+        .child(ok_dot);
+    let ok_nested = div()
+        .absolute()
+        .child(
+            div()
+                .relative()
+        );
+    let ok_outer = div()
+        .child(
+            div()
+                .absolute()
+        )
+        .relative();
+#[cfg(test)]
+mod tests {
+    fn test_ui() { let _ = div().absolute().relative(); }
+}
diff --git a/crates/hadron-chamber/src/app/widgets.rs b/crates/hadron-chamber/src/app/widgets.rs
+++ b/crates/hadron-chamber/src/app/widgets.rs
@@ -1,1 +1,2 @@ fn non_render()
+    let _ = div().absolute().relative();
";
        let violations = linter.lint_diff(diff);
        assert_eq!(violations.len(), 2, "expected 2 absolute-then-relative violations, got: {violations:?}");
        assert!(violations
            .iter()
            .all(|v| v.rule_name == "GPUI Absolute-Overridden-By-Relative Guard"));
    }

    #[test]
    fn test_invariant_linter_catches_raw_powershell_outside_sys_and_allows_sys_and_tests() {
        let linter = InvariantLinter::new();
        let raw_ps = concat!("Command::new(\"", "powershell.exe", "\")");
        let raw_ps_title = concat!("std::process::Command::new(\"", "PowerShell", "\")");
        let diff = format!(
            "\ndiff --git a/crates/hadron-chamber/src/app/update.rs b/crates/hadron-chamber/src/app/update.rs\n\
             +++ b/crates/hadron-chamber/src/app/update.rs\n\
             @@ -680,1 +680,3 @@ fn run_installer()\n\
             +    let mut c = {raw_ps};\n\
             +    // Never call {raw_ps}\n\
             diff --git a/crates/hadron-chamber/src/headless_runner.rs b/crates/hadron-chamber/src/headless_runner.rs\n\
             +++ b/crates/hadron-chamber/src/headless_runner.rs\n\
             @@ -148,1 +148,5 @@ fn run_self_update()\n\
             +    let mut c = {raw_ps_title};\n\
             +#[cfg(test)]\n\
             +mod tests {{\n\
             +    fn test_ps() {{ let _ = {raw_ps}; }}\n\
             +}}\n\
             diff --git a/crates/hadron-chamber/src/sys.rs b/crates/hadron-chamber/src/sys.rs\n\
             +++ b/crates/hadron-chamber/src/sys.rs\n\
             @@ -1431,1 +1431,2 @@ pub(crate) fn hidden_powershell_base_command()\n\
             +    let mut cmd = {raw_ps};\n\
             diff --git a/crates/hadron-chamber/tests/smoke.rs b/crates/hadron-chamber/tests/smoke.rs\n\
             +++ b/crates/hadron-chamber/tests/smoke.rs\n\
             @@ -1,1 +1,2 @@\n\
             +    let _ = {raw_ps};\n"
        );
        let violations = linter.lint_diff(&diff);
        assert_eq!(violations.len(), 2, "expected 2 Hidden PowerShell Wrapper Guard violations, got: {violations:?}");
        assert!(violations
            .iter()
            .all(|v| v.rule_name == "Hidden PowerShell Wrapper Guard"));
        assert_eq!(violations[0].file_path, "crates/hadron-chamber/src/app/update.rs");
        assert_eq!(violations[1].file_path, "crates/hadron-chamber/src/headless_runner.rs");
    }

    #[test]
    fn test_invariant_linter_catches_silent_persistence_error_drops_in_prod_and_allows_handled_or_tests() {
        let linter = InvariantLinter::new();
        let drop_secret_del = concat!("let ", "_ = self.secret_store.", "delete(&qid, var);");
        let drop_secret_set = concat!("let ", "_ = self.secret_store.", "set(&new_qid, var, &val);");
        let drop_reg_save = concat!("let ", "_ = reg.", "save(&root);");
        let drop_task_md = concat!("let ", "_ = hadron_lattice::ScheduleRegistry::", "save_task_markdown(&root, &task, body);");
        let drop_save_team = concat!("let ", "_ = hadron_lattice::save_team", "(&gp, &self.global);");
        let drop_config_save = concat!("let ", "_ = config::", "save(&prefs);");
        let drop_save_to = concat!("let ", "_ = prefs.save_", "to(&path);");
        let drop_theme_save = concat!("let ", "_ = save_custom_theme_", "to_dir(&dir, &theme);");
        let drop_disk_cache = concat!("let ", "_ = disk_cache.", "save(&root);");
        let drop_save_to_file = concat!("let ", "_ = table.save_to_", "file(&lock_file);");
        let drop_save_to_path = concat!("let ", "_ = index.save_to_", "path(&cache_path);");
        let diff = format!(
            "\ndiff --git a/crates/hadron-chamber/src/app/settings/overlay.rs b/crates/hadron-chamber/src/app/settings/overlay.rs\n\
             +++ b/crates/hadron-chamber/src/app/settings/overlay.rs\n\
             @@ -1470,1 +1470,16 @@ fn mutate()\n\
             +    {drop_secret_del}\n\
             +    {drop_secret_set}\n\
             +    {drop_reg_save}\n\
             +    {drop_task_md}\n\
             +    {drop_save_team}\n\
             +    {drop_config_save}\n\
             +    {drop_save_to}\n\
             +    {drop_theme_save}\n\
             +    {drop_disk_cache}\n\
             +    {drop_save_to_file}\n\
             +    {drop_save_to_path}\n\
             +    if let Err(e) = reg.save(&root) {{ eprintln!(\"{{e}}\"); }}\n\
             +    // Never write {drop_reg_save}\n\
             +#[cfg(test)]\n\
             +mod tests {{\n\
             +    fn ok_in_test() {{ {drop_reg_save} {drop_secret_set} {drop_save_to_file} }}\n\
             +}}\n"
        );
        let violations = linter.lint_diff(&diff);
        assert_eq!(
            violations.len(),
            11,
            "expected 11 Silent Persistence Error Drop Guard violations, got: {violations:?}"
        );
        assert!(violations
            .iter()
            .all(|v| v.rule_name == "Silent Persistence Error Drop Guard"));
    }

    #[test]
    fn test_invariant_linter_catches_promoted_gluon_persistence_drops_and_ignores_inline_comments() {
        let linter = InvariantLinter::new();
        let drop_quota = concat!("let ", "_ = hadron_lattice::quota::", "save(d, quark, quota);");
        let drop_cost = concat!("let ", "_ = hadron_lattice::prompt_cost::", "save(dir, &self.id, &b);");
        let drop_json = concat!("let ", "_ = json_store::write_json_", "atomic(&path, &val);");
        let drop_text = concat!("let ", "_ = json_store::write_text_", "atomic(&path, &text);");
        let drop_lesson = concat!("let ", "_ = crate::engine::nucleus::write_nucleus_", "lesson(root, slug, fact, desc, how).await;");
        let diff = format!(
            "\ndiff --git a/crates/hadron-gluon/src/adapter/cli.rs b/crates/hadron-gluon/src/adapter/cli.rs\n\
             +++ b/crates/hadron-gluon/src/adapter/cli.rs\n\
             @@ -730,1 +730,12 @@ fn persist()\n\
             +    {drop_quota}\n\
             +    {drop_cost}\n\
             +    {drop_json}\n\
             +    {drop_text}\n\
             +    {drop_lesson}\n\
             +    let ok = true; // never write {drop_quota}\n\
             +    let msg = \"{drop_cost}\";\n\
             +    if let Err(e) = hadron_lattice::quota::save(d, quark, quota) {{ eprintln!(\"{{e}}\"); }}\n\
             +#[cfg(test)]\n\
             +mod tests {{\n\
             +    fn ok_in_test() {{ {drop_quota} {drop_json} }}\n\
             +}}\n"
        );
        let violations = linter.lint_diff(&diff);
        assert_eq!(
            violations.len(),
            5,
            "expected 5 promoted Silent Persistence Error Drop Guard violations, got: {violations:?}"
        );
        assert!(violations
            .iter()
            .all(|v| v.rule_name == "Silent Persistence Error Drop Guard"));
    }

    #[test]
    fn test_invariant_linter_catches_danger_token_outside_widgets_and_theme_and_ignores_prose_and_tests() {
        let linter = InvariantLinter::new();
        let danger_call = concat!("theme::", "danger()");
        let crate_danger_call = concat!("crate::theme::", "danger()");
        let diff = format!(
            "\ndiff --git a/crates/hadron-chamber/src/app/render/stats.rs b/crates/hadron-chamber/src/app/render/stats.rs\n\
             +++ b/crates/hadron-chamber/src/app/render/stats.rs\n\
             @@ -1100,1 +1100,6 @@ fn swarm_eval_health_card()\n\
             +    let c = {danger_call};\n\
             +    let ok = theme::error(); // replaces {danger_call}\n\
             +    /* {danger_call} */ let ok2 = theme::error();\n\
             +#[cfg(test)]\n\
             +mod tests {{\n\
             +    fn check() {{ assert_ne!(theme::error(), {danger_call}); }}\n\
             +}}\n\
             diff --git a/crates/hadron-chamber/src/app/settings/secrets.rs b/crates/hadron-chamber/src/app/settings/secrets.rs\n\
             +++ b/crates/hadron-chamber/src/app/settings/secrets.rs\n\
             @@ -130,1 +130,3 @@ fn render_secrets()\n\
             +    let color = {crate_danger_call};\n\
             +    let quote = '\"'; let c2 = {danger_call};\n\
             diff --git a/crates/hadron-chamber/src/app/render/overlays.rs b/crates/hadron-chamber/src/app/render/overlays.rs\n\
             +++ b/crates/hadron-chamber/src/app/render/overlays.rs\n\
             @@ -778,1 +778,3 @@ fn changelog()\n\
             +    \"kept standard red (#ef4444) on {danger_call} window close button hover\",\n\
             +    let note = \"do not use {danger_call}\";\n\
             diff --git a/crates/hadron-chamber/src/app/widgets.rs b/crates/hadron-chamber/src/app/widgets.rs\n\
             +++ b/crates/hadron-chamber/src/app/widgets.rs\n\
             @@ -260,1 +260,2 @@ fn close_hover()\n\
             +    {danger_call}\n\
             diff --git a/crates/hadron-chamber/src/theme.rs b/crates/hadron-chamber/src/theme.rs\n\
             +++ b/crates/hadron-chamber/src/theme.rs\n\
             @@ -960,1 +960,2 @@ pub fn danger()\n\
             +    let _ = {danger_call};\n\
             diff --git a/crates/hadron-chamber/tests/ui.rs b/crates/hadron-chamber/tests/ui.rs\n\
             +++ b/crates/hadron-chamber/tests/ui.rs\n\
             @@ -1,1 +1,2 @@\n\
             +    let _ = {danger_call};\n"
        );
        let violations = linter.lint_diff(&diff);
        assert_eq!(
            violations.len(),
            3,
            "expected 3 Danger Color Token Guard violations, got: {violations:?}"
        );
        assert!(violations
            .iter()
            .all(|v| v.rule_name == "Danger Color Token Guard" && v.snippet.contains("theme::error()")));
        assert_eq!(violations[0].file_path, "crates/hadron-chamber/src/app/render/stats.rs");
        assert_eq!(violations[1].file_path, "crates/hadron-chamber/src/app/settings/secrets.rs");
        assert_eq!(violations[2].file_path, "crates/hadron-chamber/src/app/settings/secrets.rs");
    }

    #[test]
    fn test_invariant_linter_catches_prod_lock_unwrap_expect_and_allows_recovery_comments_and_tests() {
        let linter = InvariantLinter::new();
        let lock_unwrap = concat!(".lock()", ".unwrap()");
        let lock_expect = concat!(".lock()", ".expect(\"poisoned\")");
        let read_unwrap = concat!(".read()", ".unwrap()");
        let read_expect = concat!(".read()", ".expect(\"poisoned\")");
        let write_unwrap = concat!(".write()", ".unwrap()");
        let write_expect = concat!(".write()", ".expect(\"poisoned\")");
        let diff = format!(
            "\ndiff --git a/crates/hadron-gluon/src/ledger.rs b/crates/hadron-gluon/src/ledger.rs\n\
             +++ b/crates/hadron-gluon/src/ledger.rs\n\
             @@ -90,1 +90,14 @@ fn record()\n\
             +    let a = m{lock_unwrap};\n\
             +    let b = m{lock_expect};\n\
             +    let c = r{read_unwrap};\n\
             +    let d = r{read_expect};\n\
             +    let e = w{write_unwrap};\n\
             +    let f = w{write_expect};\n\
             +    let ok_recover = m.lock().unwrap_or_else(|e| e.into_inner());\n\
             +    // Never call m{lock_unwrap} or w{write_expect}\n\
             +    let msg = \"never call r{read_unwrap}\";\n\
             +#[cfg(test)]\n\
             +mod tests {{\n\
             +    fn ok_test() {{ let _ = m{lock_unwrap}; let _ = w{write_expect}; }}\n\
             +}}\n\
             diff --git a/crates/hadron-gluon/tests/smoke.rs b/crates/hadron-gluon/tests/smoke.rs\n\
             +++ b/crates/hadron-gluon/tests/smoke.rs\n\
             @@ -1,1 +1,2 @@\n\
             +    let _ = m{lock_expect};\n"
        );
        let violations = linter.lint_diff(&diff);
        assert_eq!(
            violations.len(),
            6,
            "expected 6 Production Lock Unwrap/Expect Guard violations, got: {violations:?}"
        );
        assert!(violations
            .iter()
            .all(|v| v.rule_name == "Production Lock Unwrap/Expect Guard"));
    }

    #[test]
    fn test_invariant_linter_catches_unjailed_mcp_tool_root_join_and_allows_exempts_and_tests() {
        let linter = InvariantLinter::new();
        let diff = "\
diff --git a/crates/hadron-forge-mcp/src/tools/edit.rs b/crates/hadron-forge-mcp/src/tools/edit.rs
+++ b/crates/hadron-forge-mcp/src/tools/edit.rs
@@ -90,1 +90,10 @@ fn write_file(&self, path: &str)
+    let p1 = self.root.join(path);
+    let p2 = self.root.path().join(path);
+    let ok_hadron = self.root.path().join(\".hadron\").join(\"screenshots\");
+    let ok_hadron_direct = self.root.join(\".hadron\");
+    // Never write self.root.join(path)
+    let msg = \"avoid self.root.path().join(path)\";
+#[cfg(test)]
+mod tests {
+    fn ok_test() { let _ = self.root.path().join(\"tmp\"); }
+}
diff --git a/crates/hadron-forge-mcp/src/tools/inspect.rs b/crates/hadron-forge-mcp/src/tools/inspect.rs
+++ b/crates/hadron-forge-mcp/src/tools/inspect.rs
@@ -60,1 +60,2 @@ fn inspect_path(&self, path: &str)
+    let p = self.root.path().join(path);
diff --git a/crates/hadron-forge-mcp/src/tools/screenshot.rs b/crates/hadron-forge-mcp/src/tools/screenshot.rs
+++ b/crates/hadron-forge-mcp/src/tools/screenshot.rs
@@ -80,1 +80,2 @@ fn load_shot(&self, rel: &str)
+    let p = self.root.path().join(rel);
";
        let violations = linter.lint_diff(diff);
        assert_eq!(
            violations.len(),
            2,
            "expected 2 MCP Tool Root Jail Guard violations, got: {violations:?}"
        );
        assert!(violations
            .iter()
            .all(|v| v.rule_name == "MCP Tool Root Jail Guard"));
        assert_eq!(violations[0].file_path, "crates/hadron-forge-mcp/src/tools/edit.rs");
        assert_eq!(violations[1].file_path, "crates/hadron-forge-mcp/src/tools/edit.rs");
    }

    #[test]
    fn test_invariant_linter_catches_ui_render_thread_path_stats_and_allows_bg_and_tests() {
        let linter = InvariantLinter::new();
        let diff = "\
diff --git a/crates/hadron-chamber/src/app/actions.rs b/crates/hadron-chamber/src/app/actions.rs
+++ b/crates/hadron-chamber/src/app/actions.rs
@@ -2060,1 +2060,18 @@ fn handle_chat_command(&mut self, cx: &mut Context<Self>)
+    if wt_path.exists() {}
+    if p.is_file() {}
+    if p.is_dir() {}
+    let _ = p.metadata();
+    let _ = p.symlink_metadata();
+    let _ = p.read_dir();
+    // Never call wt_path.exists() on the UI thread
+    let s = \"do not call p.is_file()\";
+    self.spawn_background_command_notice(move || {
+        if wt_path.exists() {}
+        let _ = p.metadata();
+        String::new()
+    }, cx);
+#[cfg(test)]
+mod tests {
+    fn ok_test() { let _ = p.exists(); }
+}
diff --git a/crates/hadron-chamber/src/app/render/chat.rs b/crates/hadron-chamber/src/app/render/chat.rs
+++ b/crates/hadron-chamber/src/app/render/chat.rs
@@ -100,1 +100,4 @@ fn render_chat(&mut self, window: &mut Window, cx: &mut Context<Self>)
+    let _ = path.exists();
+    cx.background_executor().spawn(async move {
+        let _ = path.is_dir();
+    });
";
        let violations = linter.lint_diff(diff);
        assert_eq!(
            violations.len(),
            7,
            "expected 7 UI Render-Thread I/O Guard path-stat violations, got: {violations:?}"
        );
        assert!(violations
            .iter()
            .all(|v| v.rule_name == "UI Render-Thread I/O Guard"));
    }

    #[test]
    fn test_project_rules_block_warn_globs_and_skip_tests() {
        let rules = vec![
            ProjectGateRule {
                id: "no-todo".to_string(),
                name: "No todo!()".to_string(),
                enabled: true,
                pattern: r"\btodo!\s*\(".to_string(),
                path_globs: vec!["**/*.rs".to_string()],
                exclude_globs: vec!["**/examples/**".to_string()],
                skip_tests: true,
                severity: RuleSeverity::Block,
                message: "Implement before merge".to_string(),
            },
            ProjectGateRule {
                id: "no-console".to_string(),
                name: "No console.log".to_string(),
                enabled: true,
                pattern: r"\bconsole\.log\s*\(".to_string(),
                path_globs: vec!["**/*.ts".to_string()],
                exclude_globs: Vec::new(),
                skip_tests: true,
                severity: RuleSeverity::Warn,
                message: "Remove debug log".to_string(),
            },
            ProjectGateRule {
                id: "disabled-invalid".to_string(),
                name: "Disabled".to_string(),
                enabled: false,
                pattern: "[unclosed".to_string(),
                path_globs: Vec::new(),
                exclude_globs: Vec::new(),
                skip_tests: false,
                severity: RuleSeverity::Block,
                message: String::new(),
            },
        ];

        let mut linter = InvariantLinter::new();
        linter.add_project_rules(&rules).unwrap();

        let diff = "\
diff --git a/crates/app/src/lib.rs b/crates/app/src/lib.rs
+++ b/crates/app/src/lib.rs
@@ -1,1 +1,7 @@
+pub fn prod() { todo!(); }
+#[cfg(test)]
+mod tests {
+    #[test]
+    fn test_ok() { todo!(); }
+}
diff --git a/crates/app/examples/demo.rs b/crates/app/examples/demo.rs
+++ b/crates/app/examples/demo.rs
@@ -1,1 +1,2 @@
+fn main() { todo!(); }
diff --git a/web/src/app.ts b/web/src/app.ts
+++ b/web/src/app.ts
@@ -1,1 +1,2 @@
+console.log('hi');
diff --git a/web/src/app.test.ts b/web/src/app.test.ts
+++ b/web/src/app.test.ts
@@ -1,1 +1,2 @@
+console.log('test log allowed');
";

        let eval = linter.lint_diff_split(diff);
        assert_eq!(eval.blocks.len(), 1, "blocks: {:?}", eval.blocks);
        assert_eq!(eval.blocks[0].rule_name, "No todo!()");
        assert_eq!(eval.blocks[0].file_path, "crates/app/src/lib.rs");
        assert!(eval.blocks[0].snippet.contains("Implement before merge"));

        assert_eq!(eval.warnings.len(), 1, "warnings: {:?}", eval.warnings);
        assert_eq!(eval.warnings[0].rule_name, "No console.log");
        assert_eq!(eval.warnings[0].file_path, "web/src/app.ts");
        assert!(eval.warnings[0].snippet.contains("Remove debug log"));
    }

    #[test]
    fn test_add_project_rules_rejects_invalid_and_oversized_regexes() {
        let mut linter = InvariantLinter::new();
        let bad = ProjectGateRule {
            id: "bad-regex".to_string(),
            name: "Bad".to_string(),
            enabled: true,
            pattern: "[unclosed".to_string(),
            path_globs: Vec::new(),
            exclude_globs: Vec::new(),
            skip_tests: false,
            severity: RuleSeverity::Block,
            message: String::new(),
        };
        assert!(linter.add_project_rules(&[bad]).is_err());

        let empty_pat = ProjectGateRule {
            id: "empty-pat".to_string(),
            name: "Empty".to_string(),
            enabled: true,
            pattern: "   ".to_string(),
            path_globs: Vec::new(),
            exclude_globs: Vec::new(),
            skip_tests: false,
            severity: RuleSeverity::Block,
            message: String::new(),
        };
        assert!(linter.add_project_rules(&[empty_pat]).is_err());

        let oversized = ProjectGateRule {
            id: "huge".to_string(),
            name: "Huge".to_string(),
            enabled: true,
            pattern: "(a{100}){1000}".to_string(),
            path_globs: Vec::new(),
            exclude_globs: Vec::new(),
            skip_tests: false,
            severity: RuleSeverity::Block,
            message: String::new(),
        };
        assert!(linter.add_project_rules(&[oversized]).is_err());
    }

    #[test]
    fn test_project_rules_preserve_leading_indentation_for_anchored_patterns() {
        let rules = vec![
            ProjectGateRule {
                id: "no-leading-tab".to_string(),
                name: "No leading tabs".to_string(),
                enabled: true,
                pattern: r"^\t".to_string(),
                path_globs: vec!["**/*.rs".to_string()],
                exclude_globs: Vec::new(),
                skip_tests: false,
                severity: RuleSeverity::Block,
                message: "Use spaces".to_string(),
            },
            ProjectGateRule {
                id: "conflict-marker".to_string(),
                name: "No conflict markers".to_string(),
                enabled: true,
                pattern: r"^(<{7}|={7}|>{7})(\s|$)".to_string(),
                path_globs: Vec::new(),
                exclude_globs: Vec::new(),
                skip_tests: false,
                severity: RuleSeverity::Block,
                message: "Resolve conflict".to_string(),
            },
        ];

        let mut linter = InvariantLinter::new();
        linter.add_project_rules(&rules).unwrap();

        let diff = "\
diff --git a/src/lib.rs b/src/lib.rs
+++ b/src/lib.rs
@@ -1,1 +1,4 @@
+\tlet tabbed = 1;
+    let spaced = 2;
+    =======
+<<<<<<< HEAD
";
        let eval = linter.lint_diff_split(diff);
        assert_eq!(eval.blocks.len(), 2, "blocks: {:?}", eval.blocks);
        assert_eq!(eval.blocks[0].rule_name, "No leading tabs");
        assert_eq!(eval.blocks[1].rule_name, "No conflict markers");
        assert!(eval.blocks[1].snippet.contains("<<<<<<< HEAD"));
    }

    #[test]
    fn test_invariant_linter_catches_ui_subprocess_wrappers_and_ignores_non_subprocess_status_and_bg() {
        let linter = InvariantLinter::new();
        let diff = "\
diff --git a/crates/hadron-chamber/src/app/render/git.rs b/crates/hadron-chamber/src/app/render/git.rs
+++ b/crates/hadron-chamber/src/app/render/git.rs
@@ -10,1 +10,13 @@ fn helper()
+    let _ = hadron_lattice::wsl::git_command(root);
+    let _ = wsl_aware_command(root, \"gh\");
+    let _ = crate::sys::hidden_powershell_base_command();
+    let _ = hidden_powershell_command(\"Get-Process\");
+    let _ = cmd.output();
+    let _ = cmd.status();
+    // Never call git_command(root) or cmd.output() in UI
+    let doc = \"do not call wsl_aware_command(root) or hidden_powershell_command() or .status()\";
+#[cfg(test)]
+mod tests {
+    fn ok_test() { let _ = git_command(root); let _ = cmd.output(); let _ = cmd.status(); }
+}
diff --git a/crates/hadron-chamber/src/app/actions.rs b/crates/hadron-chamber/src/app/actions.rs
+++ b/crates/hadron-chamber/src/app/actions.rs
@@ -1540,1 +1540,11 @@ fn execute_slash_command(&mut self, cx: &mut Context<Self>)
+    let next_status = self.audio_intercom.status();
+    let http_status = resp.status();
+    let exit_ok = out.status.success();
+    let _ = git_command(root).output();
+    let _ = wsl_aware_command(root, \"gh\").status();
+    self.spawn_background_command_notice(move || {
+        let _ = git_command(root);
+        let _ = cmd.output();
+        String::new()
+    }, cx);
diff --git a/crates/hadron-chamber/src/app/reload.rs b/crates/hadron-chamber/src/app/reload.rs
+++ b/crates/hadron-chamber/src/app/reload.rs
@@ -40,1 +40,2 @@ fn reload_if_changed(&mut self, cx: &mut Context<Self>)
+    let _ = hidden_powershell_command(\"echo 1\").status();
";
        let violations = linter.lint_diff(diff);
        assert_eq!(
            violations.len(),
            9,
            "expected 9 UI Render-Thread I/O Guard subprocess violations, got: {violations:?}"
        );
        assert!(violations
            .iter()
            .all(|v| v.rule_name == "UI Render-Thread I/O Guard"));
    }

    #[test]
    fn test_invariant_linter_catches_unguarded_git_diff_and_allows_separated_static_comments_and_tests() {
        let linter = InvariantLinter::new();
        let diff = "\
diff --git a/crates/hadron-gluon/src/merge.rs b/crates/hadron-gluon/src/merge.rs
+++ b/crates/hadron-gluon/src/merge.rs
@@ -100,1 +100,26 @@ fn inspect_diff(repo: &Path, wt_path: &str, base: &str, range: &str, merge_base: &str)
+    let _ = git(repo, &[\"diff\", &range]);
+    let _ = git_ok(repo, &[\"diff\", \"--name-only\", &format!(\"{base}...HEAD\")]);
+    let _ = git_ok(repo, &[\"-C\", wt_path, \"diff\", &merge_base]);
+    let bad_owned = [\"diff\".to_string(), range.clone()];
+    let _ = cmd.arg(\"diff\").arg(&range);
+    let ok_sep = git(repo, &[\"diff\", &range, \"--\"]);
+    let ok_c = git_ok(repo, &[\"-C\", wt_path, \"diff\", &merge_base, \"--\"]);
+    let ok_owned = [\"diff\".to_string(), range.clone(), \"--\".to_string()];
+    let ok_chained_sep = cmd.args([\"diff\", &range]).arg(\"--\");
+    let ok_arg_sep = cmd.arg(\"diff\").arg(&range).arg(\"--\");
+    let ok_static_head = git(repo, &[\"diff\", \"HEAD\"]);
+    let ok_static_flags = git_ok(repo, &[\"diff\", \"--name-only\", \"--diff-filter=U\"]);
+    let mut ok_builder = vec![\"diff\".to_string()];
+    let ok_non_git_enum = ArtifactPayload::UnifiedDiff => \"diff\";
+    let ok_non_git_slice = [\"status\", \"diff\", range];
+    // Never run &[\"diff\", &range] without --
+    let ok_str = \"never run [\\\"diff\\\", &range]\";
+    let ok_raw = r#\"{\"args\": [\"diff\", range]}\"#;
+#[cfg(test)]
+mod tests {
+    fn ok_test(repo: &Path, range: &str) {
+        let _ = git(repo, &[\"diff\", &range]);
+        let _ = cmd.arg(\"diff\").arg(&range);
+    }
+}
diff --git a/crates/hadron-gluon/tests/smoke.rs b/crates/hadron-gluon/tests/smoke.rs
+++ b/crates/hadron-gluon/tests/smoke.rs
@@ -1,1 +1,2 @@
+    let _ = git(repo, &[\"diff\", &range]);
";
        let violations = linter.lint_diff(diff);
        assert_eq!(
            violations.len(),
            5,
            "expected 5 Unguarded Git Diff Separator Guard violations, got: {violations:?}"
        );
        assert!(violations
            .iter()
            .all(|v| v.rule_name == "Unguarded Git Diff Separator Guard"));
    }

    #[test]
    fn test_invariant_linter_exact_line_numbers_and_repo_cfg_test_resolution() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("repo");
        let outside = tmp.path().join("outside.rs");
        std::fs::create_dir_all(repo.join("crates/hadron-lattice/src")).unwrap();
        std::fs::write(&outside, "#[cfg(test)]\nmod tests {\n    fn deep_helper() {}\n}\n").unwrap();

        let src_file = [
            "pub fn prod_ok() {}",
            "pub fn prod_bad(m: &std::sync::Mutex<()>) {",
            "    let _g = m.lock().unwrap();",
            "}",
            "#[cfg(test)]",
            "mod tests {",
            "    fn deep_helper_without_test_prefix(m: &std::sync::Mutex<()>) {",
            "        let _g = m.lock().unwrap();",
            "    }",
            "}",
            "pub fn prod_after_tests(m: &std::sync::Mutex<()>) {",
            "    let _g = m.lock().unwrap();",
            "}",
            "",
        ]
        .join("\n");
        std::fs::write(repo.join("crates/hadron-lattice/src/wsl.rs"), src_file).unwrap();

        let mut linter = InvariantLinter::new();
        linter
            .add_project_rules(&[ProjectGateRule {
                id: "no-unwrap".to_string(),
                name: "No unwrap()".to_string(),
                enabled: true,
                pattern: r"\.unwrap\(\)".to_string(),
                path_globs: vec!["**/*.rs".to_string()],
                exclude_globs: Vec::new(),
                skip_tests: true,
                severity: RuleSeverity::Block,
                message: "Handle errors".to_string(),
            }])
            .unwrap();

        // Hunk context names `fn deep_helper_without_test_prefix` (not `mod tests` or `fn test_`).
        let diff = [
            "diff --git a/crates/hadron-lattice/src/wsl.rs b/crates/hadron-lattice/src/wsl.rs",
            "+++ b/crates/hadron-lattice/src/wsl.rs",
            "@@ -2,2 +2,3 @@ pub fn prod_bad(m: &std::sync::Mutex<()>) {",
            "+    let _g = m.lock().unwrap();",
            "@@ -7,2 +7,3 @@ fn deep_helper_without_test_prefix(m: &std::sync::Mutex<()>) {",
            "+        let _g = m.lock().unwrap();",
            "@@ -11,2 +11,3 @@ pub fn prod_after_tests(m: &std::sync::Mutex<()>) {",
            "+    let _g = m.lock().unwrap();",
            "",
        ]
        .join("\n");
        // Without repo context, hunk 2 cannot tell it sits inside `mod tests`.
        let diff_only = linter.lint_diff_split(&diff);
        assert_eq!(diff_only.blocks.len(), 6, "got: {:?}", diff_only.blocks);

        // With repo context, exact 1-based line numbers are reported and hunk 2 (line 7) is suppressed
        // for both built-in guards and `skip_tests` project rules, while lines 2 and 11 still block.
        let repo_eval = linter.lint_diff_split_in_repo(&diff, Some(&repo));
        let lines: Vec<(&str, usize)> = repo_eval
            .blocks
            .iter()
            .map(|v| (v.rule_name.as_str(), v.line_number))
            .collect();
        assert_eq!(
            lines,
            vec![
                ("Production Lock Unwrap/Expect Guard", 2),
                ("No unwrap()", 2),
                ("Production Lock Unwrap/Expect Guard", 11),
                ("No unwrap()", 11),
            ],
            "got: {lines:?}"
        );

        // Traversal path (`../outside.rs`) must NOT read outside `repo` and falls back to diff-only.
        let traversal_diff = [
            "diff --git a/../outside.rs b/../outside.rs",
            "+++ b/../outside.rs",
            "@@ -2,2 +2,3 @@ fn deep_helper() {",
            "+    let _g = m.lock().unwrap();",
            "",
        ]
        .join("\n");
        let traversal_eval = linter.lint_diff_split_in_repo(&traversal_diff, Some(&repo));
        assert_eq!(traversal_eval.blocks.len(), 2, "traversal must not exempt via outside file");
        assert_eq!(traversal_eval.blocks[0].line_number, 2);
    }

    #[test]
    fn test_backend_unbounded_subprocess_guard_blocks_prod_and_allows_getters_tests_and_ssot() {
        let linter = InvariantLinter::new();
        let diff = "\
diff --git a/crates/hadron-gluon/src/merge.rs b/crates/hadron-gluon/src/merge.rs
+++ b/crates/hadron-gluon/src/merge.rs
@@ -10,1 +10,16 @@ fn helper()
+    let _ = Command::new(\"cargo\").arg(\"--version\").output();
+    let _ = child.wait_with_output()?;
+    let _ = child.wait_with_output().await;
+    let _ = child.wait_with_output().await?;
+    let _ = cmd.status();
+    let _ = git_out.status();
+    let _ = cmd_output.status();
+    let _ = resp.status();
+    let _ = response.status();
+    let _ = acc.status();
+    let _ = audio_intercom.status();
+    let _ = intercom.status();
+    let _ = bridge.status();
+    let _ = out.status();
+    let _ = output.status();
+    // Never call cmd.output(), cmd.status(), or child.wait_with_output() here
+    let s = \"cmd.output(), cmd.status(), and child.wait_with_output()\";
+#[cfg(test)]
+mod tests {
+    fn ok_test() { let _ = Command::new(\"git\").output(); let _ = cmd.status(); let _ = child.wait_with_output(); }
+}
diff --git a/crates/hadron-gluon/src/adapter/runner.rs b/crates/hadron-gluon/src/adapter/runner.rs
+++ b/crates/hadron-gluon/src/adapter/runner.rs
@@ -455,1 +455,2 @@ async fn run_command()
+    let output_res = child.wait_with_output().await;
diff --git a/crates/hadron-forge/src/peers.rs b/crates/hadron-forge/src/peers.rs
+++ b/crates/hadron-forge/src/peers.rs
@@ -5,1 +5,2 @@ fn probe()
+    let _ = git_in_dir(root).output();
diff --git a/crates/hadron-forge-mcp/src/tools/exec.rs b/crates/hadron-forge-mcp/src/tools/exec.rs
+++ b/crates/hadron-forge-mcp/src/tools/exec.rs
@@ -5,1 +5,2 @@ fn run_tool()
+    let _ = cmd.status();
diff --git a/crates/hadron-gatekeeper/src/red_team.rs b/crates/hadron-gatekeeper/src/red_team.rs
+++ b/crates/hadron-gatekeeper/src/red_team.rs
@@ -5,1 +5,2 @@ fn scan()
+    let _ = cmd.output();
diff --git a/crates/hadron-lattice/src/wsl.rs b/crates/hadron-lattice/src/wsl.rs
+++ b/crates/hadron-lattice/src/wsl.rs
@@ -5,1 +5,2 @@ fn probe_wsl()
+    let _ = wsl_cmd.output();
diff --git a/crates/hadron-lattice/src/sys/process.rs b/crates/hadron-lattice/src/sys/process.rs
+++ b/crates/hadron-lattice/src/sys/process.rs
@@ -5,1 +5,3 @@ pub fn kill_process_group()
+    let _ = Command::new(\"taskkill\").status();
+    let _ = tx.send(child.wait_with_output());
diff --git a/crates/hadron-gatekeeper/src/invariant_linter.rs b/crates/hadron-gatekeeper/src/invariant_linter.rs
+++ b/crates/hadron-gatekeeper/src/invariant_linter.rs
@@ -5,1 +5,2 @@ fn self_check()
+    let _ = cmd.output();
diff --git a/crates/hadron-gluon/build.rs b/crates/hadron-gluon/build.rs
+++ b/crates/hadron-gluon/build.rs
@@ -5,1 +5,2 @@ fn main()
+    let _ = Command::new(\"git\").output();
diff --git a/crates/hadron-gluon/tests/smoke.rs b/crates/hadron-gluon/tests/smoke.rs
+++ b/crates/hadron-gluon/tests/smoke.rs
@@ -5,1 +5,2 @@ fn smoke()
+    let _ = Command::new(\"git\").status();
";
        let violations = linter.lint_diff(diff);
        assert_eq!(
            violations.len(),
            9,
            "expected 9 Backend Unbounded Subprocess Guard violations, got: {violations:?}"
        );
        assert!(violations
            .iter()
            .all(|v| v.rule_name == "Backend Unbounded Subprocess Guard"));
        assert!(violations
            .iter()
            .all(|v| v.snippet.contains("run_bounded")));
        let files: Vec<&str> = violations.iter().map(|v| v.file_path.as_str()).collect();
        assert_eq!(
            files,
            vec![
                "crates/hadron-gluon/src/merge.rs",
                "crates/hadron-gluon/src/merge.rs",
                "crates/hadron-gluon/src/merge.rs",
                "crates/hadron-gluon/src/merge.rs",
                "crates/hadron-gluon/src/merge.rs",
                "crates/hadron-forge/src/peers.rs",
                "crates/hadron-forge-mcp/src/tools/exec.rs",
                "crates/hadron-gatekeeper/src/red_team.rs",
                "crates/hadron-lattice/src/wsl.rs",
            ]
        );
    }

    #[test]
    fn test_backend_unbounded_subprocess_guard_covers_chamber_backend_but_allows_sys_dialogs() {
        let linter = InvariantLinter::new();
        let diff = "\
diff --git a/crates/hadron-chamber/src/headless_runner.rs b/crates/hadron-chamber/src/headless_runner.rs
+++ b/crates/hadron-chamber/src/headless_runner.rs
@@ -10,1 +10,3 @@ fn run_update()
+    let _ = cmd.status();
+    let _ = resp.status();
diff --git a/crates/hadron-chamber/src/launcher.rs b/crates/hadron-chamber/src/launcher.rs
+++ b/crates/hadron-chamber/src/launcher.rs
@@ -10,1 +10,2 @@ fn launch()
+    let _ = Command::new(\"git\").output();
diff --git a/crates/hadron-chamber/src/vcs.rs b/crates/hadron-chamber/src/vcs.rs
+++ b/crates/hadron-chamber/src/vcs.rs
@@ -10,1 +10,5 @@ fn check_git()
+    let _ = cmd.output();
+#[cfg(test)]
+mod tests {
+    fn ok_test() { let _ = Command::new(\"git\").output(); }
+}
diff --git a/crates/hadron-chamber/src/rpc_client.rs b/crates/hadron-chamber/src/rpc_client.rs
+++ b/crates/hadron-chamber/src/rpc_client.rs
@@ -10,1 +10,2 @@ fn probe()
+    let _ = cmd.status();
diff --git a/crates/hadron-chamber/src/app/update.rs b/crates/hadron-chamber/src/app/update.rs
+++ b/crates/hadron-chamber/src/app/update.rs
@@ -10,1 +10,2 @@ fn install()
+    let _ = cmd.status();
diff --git a/crates/hadron-chamber/src/app/command_helpers.rs b/crates/hadron-chamber/src/app/command_helpers.rs
+++ b/crates/hadron-chamber/src/app/command_helpers.rs
@@ -10,1 +10,2 @@ fn run_baseline_tests()
+    let _ = child.wait_with_output();
diff --git a/crates/hadron-chamber/src/sys.rs b/crates/hadron-chamber/src/sys.rs
+++ b/crates/hadron-chamber/src/sys.rs
@@ -10,1 +10,3 @@ fn pick_file_dialog()
+    let _ = Command::new(\"zenity\").output();
+    let _ = Command::new(\"open\").status();
";
        let violations = linter.lint_diff(diff);
        let backend_violations: Vec<&InvariantViolation> = violations
            .iter()
            .filter(|v| v.rule_name == "Backend Unbounded Subprocess Guard")
            .collect();
        let files: Vec<&str> = backend_violations
            .iter()
            .map(|v| v.file_path.as_str())
            .collect();
        assert_eq!(
            files,
            vec![
                "crates/hadron-chamber/src/headless_runner.rs",
                "crates/hadron-chamber/src/launcher.rs",
                "crates/hadron-chamber/src/vcs.rs",
                "crates/hadron-chamber/src/rpc_client.rs",
                "crates/hadron-chamber/src/app/update.rs",
                "crates/hadron-chamber/src/app/command_helpers.rs",
            ],
            "expected Chamber backend modules blocked and sys.rs/tests/getters allowed, got: {violations:?}"
        );
    }

    #[test]
    fn test_cfg_test_host_interop_and_theme_guard_boundaries_stay_clean() {
        let linter = InvariantLinter::new();
        let diff = "\
diff --git a/crates/hadron-chamber/src/sys.rs b/crates/hadron-chamber/src/sys.rs
+++ b/crates/hadron-chamber/src/sys.rs
@@ -10,1 +10,8 @@ pub fn send_desktop_notification()
+    if cfg!(test) {
+        return;
+    }
+    let _ = run_bounded(&mut cmd, NOTIFICATION_SUBPROCESS_DEADLINE);
+#[cfg(test)]
+mod tests {
+    fn ok_test() { let _ = std::sync::Mutex::new(()).lock().unwrap(); }
+}
diff --git a/crates/hadron-chamber/src/theme.rs b/crates/hadron-chamber/src/theme.rs
+++ b/crates/hadron-chamber/src/theme.rs
@@ -1060,1 +1060,11 @@
+#[cfg(test)]
+static THEME_TEST_MUTEX: std::sync::Mutex<()> = std::sync::Mutex::new(());
+#[cfg(test)]
+pub(crate) fn lock_obsidian_theme() -> std::sync::MutexGuard<'static, ()> {
+    THEME_TEST_MUTEX.lock().unwrap_or_else(|e| e.into_inner())
+}
+pub fn prod_bad_lock() {
+    let _ = ACTIVE_CUSTOM_THEME.read().unwrap();
+}
";
        let violations = linter.lint_diff(diff);
        assert_eq!(
            violations.len(),
            1,
            "expected only production lock unwrap violation after inline #[cfg(test)] items, got: {violations:?}"
        );
        assert_eq!(violations[0].rule_name, "Production Lock Unwrap/Expect Guard");
        assert_eq!(violations[0].file_path, "crates/hadron-chamber/src/theme.rs");
    }

    #[test]
    fn test_ui_io_guard_blocks_sync_read_workspace_file_and_allows_background_executor() {
        let linter = InvariantLinter::new();
        let diff = "\
diff --git a/crates/hadron-chamber/src/app/actions.rs b/crates/hadron-chamber/src/app/actions.rs
+++ b/crates/hadron-chamber/src/app/actions.rs
@@ -4000,1 +4000,10 @@ fn handle_context_menu_action(&mut self, cx: &mut Context<Self>)
+    if let Some(body) = crate::sys::read_workspace_file(&repo_root, path) {
+        self.file_tree_open = Some((path.to_string(), body));
+    }
+    let _ = cx.background_executor().spawn(async move {
+        crate::sys::read_workspace_file(&repo_root, path)
+    });
diff --git a/crates/hadron-chamber/src/app/render/terminal.rs b/crates/hadron-chamber/src/app/render/terminal.rs
+++ b/crates/hadron-chamber/src/app/render/terminal.rs
@@ -100,1 +100,3 @@ fn helper_row()
+    let _ = crate::sys::read_workspace_file(&repo_root, \"README.md\");
";
        let violations = linter.lint_diff(diff);
        let ui_violations: Vec<&InvariantViolation> = violations
            .iter()
            .filter(|v| v.rule_name == "UI Render-Thread I/O Guard")
            .collect();
        assert_eq!(
            ui_violations.len(),
            2,
            "expected sync read_workspace_file blocked in actions UI method and strict render path, but allowed inside background_executor: {ui_violations:?}"
        );
        assert_eq!(ui_violations[0].file_path, "crates/hadron-chamber/src/app/actions.rs");
        assert_eq!(ui_violations[1].file_path, "crates/hadron-chamber/src/app/render/terminal.rs");
    }

    #[test]
    fn test_backend_subprocess_guard_blocks_sync_wait_with_async_and_exempt_allowlists() {
        let linter = InvariantLinter::new();
        let diff = "\
diff --git a/crates/hadron-gluon/src/merge.rs b/crates/hadron-gluon/src/merge.rs
+++ b/crates/hadron-gluon/src/merge.rs
@@ -930,1 +930,8 @@ async fn run_gate()
+    let _ = tokio::join!(stdout_fut, stderr_fut, child.wait());
+    let _ = child.wait().await;
+    let _ = condvar.wait(guard);
+    let _ = barrier.wait();
+    let _ = child.wait();
diff --git a/crates/hadron-gluon/src/statusline.rs b/crates/hadron-gluon/src/statusline.rs
+++ b/crates/hadron-gluon/src/statusline.rs
@@ -225,1 +225,3 @@ fn reap()
+    let _ = child.wait();
diff --git a/crates/hadron-forge/src/pty.rs b/crates/hadron-forge/src/pty.rs
+++ b/crates/hadron-forge/src/pty.rs
@@ -215,1 +215,3 @@ fn wait_pty()
+    let _ = child.wait();
diff --git a/crates/hadron-chamber/src/launcher.rs b/crates/hadron-chamber/src/launcher.rs
+++ b/crates/hadron-chamber/src/launcher.rs
@@ -415,1 +415,3 @@ fn shutdown()
+    let _ = child.wait();
+    let _ = Command::new(\"git\").output();
";
        let violations = linter.lint_diff(diff);
        let backend_violations: Vec<&InvariantViolation> = violations
            .iter()
            .filter(|v| v.rule_name == "Backend Unbounded Subprocess Guard")
            .collect();
        assert_eq!(
            backend_violations.len(),
            3,
            "expected bare sync child.wait() blocked in merge.rs and statusline.rs and .output() still blocked in launcher.rs, got: {backend_violations:?}"
        );
        assert_eq!(backend_violations[0].file_path, "crates/hadron-gluon/src/merge.rs");
        assert!(backend_violations[0].snippet.contains("child.wait()"));
        assert_eq!(backend_violations[1].file_path, "crates/hadron-gluon/src/statusline.rs");
        assert!(backend_violations[1].snippet.contains("child.wait()"));
        assert_eq!(backend_violations[2].file_path, "crates/hadron-chamber/src/launcher.rs");
        assert!(backend_violations[2].snippet.contains(".output()"));
    }

    #[test]
    fn test_inline_waivers_for_builtin_and_project_rules_and_one_font_family_preserved() {
        let mut linter = InvariantLinter::new();
        linter
            .add_project_rules(&[hadron_lattice::gate_rules::ProjectGateRule {
                id: "no-todo-macro".to_string(),
                name: "No Todo Macro".to_string(),
                pattern: r"todo!\(".to_string(),
                severity: hadron_lattice::gate_rules::RuleSeverity::Block,
                path_globs: vec!["**/*.rs".to_string()],
                exclude_globs: vec![],
                skip_tests: true,
                enabled: true,
                message: "Remove todo! before merge".to_string(),
            }])
            .unwrap();

        let diff = "\
diff --git a/crates/hadron-gluon/src/latest.rs b/crates/hadron-gluon/src/latest.rs
+++ b/crates/hadron-gluon/src/latest.rs
@@ -1,0 +1,5 @@
+#[allow(dead_code)] // hadron-allow(ban-allow-dead-code): FFI layout stub
+#[allow(dead_code)] // hadron-allow(ban-allow-dead-code):
+fn a() { todo!(); } // hadron-allow(no-todo-macro): tracked in issue 123
+fn b() { todo!(); }
diff --git a/crates/hadron-chamber/src/theme.rs b/crates/hadron-chamber/src/theme.rs
+++ b/crates/hadron-chamber/src/theme.rs
@@ -1,0 +1,2 @@
+let font_family = \"Inter, sans-serif\";
";
        let eval = linter.lint_diff_split(diff);
        let rules: Vec<&str> = eval.blocks.iter().map(|v| v.rule_name.as_str()).collect();
        assert_eq!(
            rules,
            vec!["Ban Allow Dead Code", "No Todo Macro", "One Font Family"],
            "got: {:?}",
            eval.blocks
        );
        // Built-in One Font Family still fires via lint_candidate_diff without duplicate registration.
        let candidate = crate::lint_candidate_diff(
            "+++ b/crates/hadron-chamber/src/theme.rs\n@@ -1,0 +1,1 @@\n+let font_family = \"Inter, sans-serif\";\n",
        );
        assert_eq!(candidate.len(), 1);
        assert_eq!(candidate[0].rule_name, "One Font Family");
    }

    #[test]
    fn test_ui_render_thread_guard_blocks_list_installed_wsl_distros_outside_background_executor() {
        let linter = InvariantLinter::new();
        let diff = "\
diff --git a/crates/hadron-chamber/src/app/render/selector.rs b/crates/hadron-chamber/src/app/render/selector.rs
+++ b/crates/hadron-chamber/src/app/render/selector.rs
@@ -20,1 +20,2 @@ fn render_project_selector(&mut self, window: &mut Window, cx: &mut Context<Self>)
+    let distros = crate::wsl::list_installed_wsl_distros();
diff --git a/crates/hadron-chamber/src/app/reload.rs b/crates/hadron-chamber/src/app/reload.rs
+++ b/crates/hadron-chamber/src/app/reload.rs
@@ -100,1 +100,5 @@ fn refresh_wsl(&mut self, cx: &mut Context<Self>)
+    let bad = crate::wsl::list_installed_wsl_distros();
+    cx.background_executor().spawn(async move {
+        let _ok = crate::wsl::list_installed_wsl_distros();
+    });
";
        let violations = linter.lint_diff(diff);
        let ui_violations: Vec<&InvariantViolation> = violations
            .iter()
            .filter(|v| v.rule_name == "UI Render-Thread I/O Guard")
            .collect();
        assert_eq!(
            ui_violations.len(),
            2,
            "expected selector.rs and sync reload.rs UI method blocked, background_executor in reload.rs allowed, got: {ui_violations:?}"
        );
        assert_eq!(ui_violations[0].file_path, "crates/hadron-chamber/src/app/render/selector.rs");
        assert_eq!(ui_violations[1].file_path, "crates/hadron-chamber/src/app/reload.rs");
        assert!(ui_violations[1].snippet.contains("let bad ="));
    }

    #[test]
    fn test_windows_titlebar_zoom_guard_blocks_outside_widgets_and_respects_waiver() {
        let linter = InvariantLinter::new();
        let diff = "\
diff --git a/crates/hadron-chamber/src/app/render/titlebar.rs b/crates/hadron-chamber/src/app/render/titlebar.rs
+++ b/crates/hadron-chamber/src/app/render/titlebar.rs
@@ -10,1 +10,5 @@ fn titlebar()
+    // window.zoom_window() mentioned in comment is fine
+    let _note = \"window.zoom_window()\";
+    window.zoom_window();
+    window.zoom_window(); // hadron-allow(windows-custom-titlebar-zoom-guard): non-windows fallback
diff --git a/crates/hadron-chamber/src/app/widgets.rs b/crates/hadron-chamber/src/app/widgets.rs
+++ b/crates/hadron-chamber/src/app/widgets.rs
@@ -320,1 +320,2 @@ fn control_button()
+    window.zoom_window();
";
        let violations: Vec<InvariantViolation> = linter
            .lint_diff(diff)
            .into_iter()
            .filter(|v| v.rule_name == "Windows Custom Titlebar Zoom Guard")
            .collect();
        assert_eq!(
            violations.len(),
            1,
            "expected only the unwaived titlebar.rs zoom_window() call to be blocked, got: {violations:?}"
        );
        assert_eq!(
            violations[0].file_path,
            "crates/hadron-chamber/src/app/render/titlebar.rs"
        );
        assert_eq!(violations[0].line_number, 12);
    }

    #[test]
    fn test_gpui_bare_key_panel_binding_guard_blocks_unguarded_rail_bindings() {
        let linter = InvariantLinter::new();
        let diff = "\
diff --git a/crates/hadron-chamber/src/app/mod.rs b/crates/hadron-chamber/src/app/mod.rs
+++ b/crates/hadron-chamber/src/app/mod.rs
@@ -2890,1 +2890,11 @@ fn register_keys()
+    KeyBinding::new(\"j\", NextGitItem, Some(\"GitRail && !Input\")),
+    KeyBinding::new(\"alt-j\", NextGitItem, Some(\"GitRail\")),
+    KeyBinding::new(\"escape\", Dismiss, Some(\"GitRail\")),
+    KeyBinding::new(\"f6\", CycleMode, Some(\"GitRail\")),
+    // KeyBinding::new(\"k\", PrevGitItem, Some(\"GitRail\")),
+    KeyBinding::new(\"k\", PrevGitItem, Some(\"GitRail\")),
+    KeyBinding::new(\"space\", OpenGitItem, Some(\"MissionRail\")),
+    KeyBinding::new(\"1\", SelectGitBranches, Some(\"GitRail\")), // hadron-allow(gpui-bare-key-panel-binding-guard): intentional
";
        let violations: Vec<InvariantViolation> = linter
            .lint_diff(diff)
            .into_iter()
            .filter(|v| v.rule_name == "GPUI Bare-Key Panel Binding Guard")
            .collect();
        assert_eq!(
            violations.len(),
            2,
            "expected only bare unguarded Rail bindings ('k' and 'space') blocked, got: {violations:?}"
        );
        assert!(violations[0].snippet.contains("PrevGitItem"));
        assert!(violations[1].snippet.contains("OpenGitItem"));
    }

    #[test]
    fn test_gpui_bare_key_panel_binding_guard_catches_raw_rail_const_and_binding_const_declarations() {
        let linter = InvariantLinter::new();
        let diff = "\
diff --git a/crates/hadron-chamber/src/app/mod.rs b/crates/hadron-chamber/src/app/mod.rs
+++ b/crates/hadron-chamber/src/app/mod.rs
@@ -285,1 +285,22 @@ const KEY_CONTEXT: &str = \"Chamber\";
+pub(super) const GIT_KEY_CONTEXT: &str = \"GitRail\";
+const GIT_KEY_BINDING_CONTEXT: &str = \"GitRail && !Input\";
+const CHAMBER_KEY_BINDING_CONTEXT: &str = \"Chamber\";
+const BAD_GIT_KEY_BINDING_CONTEXT: &str = \"GitRail\";
+pub(super) const BAD_MISSION_RAIL_BINDING_CONTEXT: &str = \"MissionRail\";
+pub const WAIVED_KEY_BINDING_CONTEXT: &str = \"GitRail\"; // hadron-allow(gpui-bare-key-panel-binding-guard): intentional
+// const COMMENTED_KEY_BINDING_CONTEXT: &str = \"GitRail\";
+let _doc_const = \"const FAKE_KEY_BINDING_CONTEXT: &str = \\\"GitRail\\\";\";
+let _doc_binding = r#\"KeyBinding::new(\"j\", NextGitItem, Some(GIT_KEY_CONTEXT))\"#;
+KeyBinding::new(\"j\", NextGitItem, Some(GIT_KEY_BINDING_CONTEXT)),
+KeyBinding::new(\"alt-j\", NextGitItem, Some(GIT_KEY_CONTEXT)),
+KeyBinding::new(\"f6\", CycleMode, Some(KEY_CONTEXT)),
+KeyBinding::new(\"j\", NextChamberItem, Some(KEY_CONTEXT)),
+// KeyBinding::new(\"j\", NextGitItem, Some(GIT_KEY_CONTEXT)),
+KeyBinding::new(\"j\", NextGitItem, Some(GIT_KEY_CONTEXT)),
+KeyBinding::new(\"space\", OpenGitItem, Some(crate::app::GIT_KEY_CONTEXT)),
+KeyBinding::new(\"k\", PrevMissionItem, Some(MISSION_RAIL_CONTEXT)),
+KeyBinding::new(\"1\", SelectRoster, Some(ROSTER_KEY_CONTEXT)),
+KeyBinding::new(\"2\", SelectWaived, Some(GIT_KEY_CONTEXT)), // hadron-allow(gpui-bare-key-panel-binding-guard): intentional
";
        let violations: Vec<InvariantViolation> = linter
            .lint_diff(diff)
            .into_iter()
            .filter(|v| v.rule_name == "GPUI Bare-Key Panel Binding Guard")
            .collect();
        let snippets: Vec<&str> = violations.iter().map(|v| v.snippet.as_str()).collect();
        assert_eq!(
            violations.len(),
            6,
            "expected 2 bad *_BINDING_CONTEXT consts + 4 raw Rail const bindings blocked, got: {snippets:?}"
        );
        assert!(violations[0].snippet.contains("BAD_GIT_KEY_BINDING_CONTEXT"));
        assert!(violations[1].snippet.contains("BAD_MISSION_RAIL_BINDING_CONTEXT"));
        assert!(violations[2].snippet.contains("NextGitItem"));
        assert!(violations[3].snippet.contains("OpenGitItem"));
        assert!(violations[4].snippet.contains("PrevMissionItem"));
        assert!(violations[5].snippet.contains("SelectRoster"));
    }

    #[test]
    fn test_gpui_bare_key_panel_binding_guard_has_zero_false_positives_on_chamber_sources() {
        let chamber_src = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../hadron-chamber/src");
        let mut files = Vec::new();
        collect_rs_files(&chamber_src, &mut files);
        assert!(
            !files.is_empty(),
            "expected hadron-chamber source files under {}",
            chamber_src.display()
        );

        let linter = InvariantLinter::new();
        let mut all_violations = Vec::new();
        for path in files {
            let rel = path
                .strip_prefix(&chamber_src)
                .expect("relative chamber path")
                .to_string_lossy()
                .replace('\\', "/");
            let diff_path = format!("crates/hadron-chamber/src/{rel}");
            let content = std::fs::read_to_string(&path).expect("read chamber rs file");
            let mut diff = format!(
                "diff --git a/{diff_path} b/{diff_path}\n\
                 +++ b/{diff_path}\n\
                 @@ -1,0 +1,1 @@\n"
            );
            for line in content.lines() {
                diff.push('+');
                diff.push_str(line);
                diff.push('\n');
            }
            all_violations.extend(
                linter
                    .lint_diff(&diff)
                    .into_iter()
                    .filter(|v| v.rule_name == "GPUI Bare-Key Panel Binding Guard"),
            );
        }
        assert!(
            all_violations.is_empty(),
            "current hadron-chamber sources must produce zero GPUI Bare-Key Panel Binding Guard false positives, got: {all_violations:?}"
        );
    }

    fn collect_rs_files(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                collect_rs_files(&path, out);
            } else if path.extension().and_then(|e| e.to_str()) == Some("rs") {
                out.push(path);
            }
        }
    }

    #[test]
    fn test_gpui_resizable_panel_api_guard_blocks_input_size_and_allows_valid_apis_and_waivers() {
        let linter = InvariantLinter::new();
        let diff = "\
diff --git a/crates/hadron-chamber/src/app/render/visualizer.rs b/crates/hadron-chamber/src/app/render/visualizer.rs
+++ b/crates/hadron-chamber/src/app/render/visualizer.rs
@@ -730,1 +730,30 @@ fn layout_body()
+    // resizable_panel().input_size(gpui_component::Size::Size(px(96.0)))
+    let _doc = \"resizable_panel().input_size(Size::Size(px(96.0)))\";
+    let _raw = r#\"resizable_panel().input_size(gpui_component::Size::Size(px(96.0)))\"#;
+    let ok_panel = resizable_panel()
+        .size(px(96.0))
+        .size_range(px(48.0)..px(260.0))
+        .child(Input::new(&s).input_size(Size::Small));
+    let ok_input = Input::new(&s).input_size(Size::XSmall);
+    let bad_inline = resizable_panel().input_size(Size::Small);
+    let bad_multiline = resizable_panel()
+        .size_range(px(48.0)..px(260.0))
+        .input_size(Size::Medium);
     let context_panel = resizable_panel()
+        .input_size(Size::Large);
+    let bad_standalone_size_enum = panel
+        .input_size(gpui_component::Size::Size(px(120.0)));
+    let bad_short_size_enum = panel
+        .input_size(Size::Size(px(80.0)));
+    let waived = resizable_panel().input_size(gpui_component::Size::Size(px(96.0))); // hadron-allow(gpui-resizable-panel-api-guard): deliberate
+    #[cfg(test)]
+    mod tests {
+        fn check() {
+            let _in_test = resizable_panel().input_size(gpui_component::Size::Size(px(96.0)));
+        }
+    }
diff --git a/crates/hadron-gluon/src/lib.rs b/crates/hadron-gluon/src/lib.rs
+++ b/crates/hadron-gluon/src/lib.rs
@@ -1,1 +1,2 @@ fn other_crate()
+    let _other = resizable_panel().input_size(gpui_component::Size::Size(px(96.0)));
";
        let violations: Vec<InvariantViolation> = linter
            .lint_diff(diff)
            .into_iter()
            .filter(|v| v.rule_name == "GPUI ResizablePanel API Guard")
            .collect();
        let snippets: Vec<&str> = violations.iter().map(|v| v.snippet.as_str()).collect();
        assert_eq!(
            violations.len(),
            5,
            "expected exactly 5 unwaived Chamber production violations (inline, multiline, context-chained, qualified Size::Size, short Size::Size), got: {snippets:?}"
        );
        assert!(violations[0].snippet.contains("bad_inline"));
        assert!(violations[1].snippet.contains("Size::Medium"));
        assert!(violations[2].snippet.contains("Size::Large"));
        assert!(violations[3].snippet.contains("gpui_component::Size::Size(px(120.0))"));
        assert!(violations[4].snippet.contains("Size::Size(px(80.0))"));
    }

    #[test]
    fn test_gpui_canvas_explicit_sizing_guard_blocks_unsized_and_allows_sized_and_existing_render_files() {
        let linter = InvariantLinter::new();
        let diff = "\
diff --git a/crates/hadron-chamber/src/app/render/demo.rs b/crates/hadron-chamber/src/app/render/demo.rs
+++ b/crates/hadron-chamber/src/app/render/demo.rs
@@ -10,1 +10,36 @@ fn render_panel()
+    // canvas(|_, _, _| {}, |_, _, _, _| {})
+    let _doc = \"canvas(|_, _, _| {}, |_, _, _, _| {})\";
+    let _raw = r#\"gpui::canvas(|_, _, _| {}, |_, _, _, _| {})\"#;
+    let ok_full = canvas(|_, _, _| {}, |_, _, _, _| {}).size_full();
+    let ok_size = gpui::canvas(|_, _, _| {}, |_, _, _, _| {}).size(px(18.0));
+    let ok_wh = gpui::canvas(|_, _, _| {}, |_, _, _, _| {})
+        .w(px(10.0))
+        .h(px(20.0));
+    let ok_helper = self.render_rail_canvas(row, max_lanes, row_h);
+    let bad_inline = canvas(|_, _, _| {}, |_, _, _, _| {});
+    let bad_gpui = div().child(
+        gpui::canvas(
+            |bounds, _, _| bounds,
+            |_, _, _, _| {},
+        ),
+    );
+    let bad_w_only = canvas(|_, _, _| {}, |_, _, _, _| {})
+        .w(px(24.0))
+        .flex_none();
+    let waived = canvas(|_, _, _| {}, |_, _, _, _| {}); // hadron-allow(gpui-canvas-explicit-sizing-guard): measured externally
+    #[cfg(test)]
+    mod tests {
+        fn check() {
+            let _in_test = canvas(|_, _, _| {}, |_, _, _, _| {});
+        }
+    }
@@ -500,1 +536,4 @@ fn render_existing_huge_canvas()
+    let partial_hunk_canvas = canvas(
+        move |bounds, _, _| bounds,
+        move |bounds, _, window, cx| {
+            let _x = bounds.size.width;
diff --git a/crates/hadron-chamber/src/app/widgets.rs b/crates/hadron-chamber/src/app/widgets.rs
+++ b/crates/hadron-chamber/src/app/widgets.rs
@@ -1,1 +1,2 @@ fn non_render_file()
+    let _non_render = canvas(|_, _, _| {}, |_, _, _, _| {});
";
        let violations: Vec<InvariantViolation> = linter
            .lint_diff(diff)
            .into_iter()
            .filter(|v| v.rule_name == CANVAS_SIZING_GUARD_RULE)
            .collect();
        let snippets: Vec<&str> = violations.iter().map(|v| v.snippet.as_str()).collect();
        assert_eq!(
            violations.len(),
            3,
            "expected exactly 3 unsized production render canvas violations (bad_inline, bad_gpui, bad_w_only), got: {snippets:?}"
        );
        assert!(violations[0].snippet.contains("bad_inline"));
        assert!(violations[1].snippet.contains("gpui::canvas("));
        assert!(violations[2].snippet.contains("bad_w_only"));

        // Verify zero false positives across all existing Chamber render/*.rs files.
        let render_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../hadron-chamber/src/app/render");
        let mut files = Vec::new();
        collect_rs_files(&render_dir, &mut files);
        assert!(!files.is_empty(), "expected render/*.rs files");

        let mut existing_violations = Vec::new();
        for path in files {
            let rel = path
                .strip_prefix(&render_dir)
                .expect("relative render path")
                .to_string_lossy()
                .replace('\\', "/");
            let diff_path = format!("crates/hadron-chamber/src/app/render/{rel}");
            let content = std::fs::read_to_string(&path).expect("read render rs file");
            let mut full_diff = format!(
                "diff --git a/{diff_path} b/{diff_path}\n\
                 +++ b/{diff_path}\n\
                 @@ -1,0 +1,1 @@\n"
            );
            for line in content.lines() {
                full_diff.push('+');
                full_diff.push_str(line);
                full_diff.push('\n');
            }
            existing_violations.extend(
                linter
                    .lint_diff(&full_diff)
                    .into_iter()
                    .filter(|v| v.rule_name == CANVAS_SIZING_GUARD_RULE),
            );
        }
        assert!(
            existing_violations.is_empty(),
            "existing render/*.rs files must produce zero {CANVAS_SIZING_GUARD_RULE} false positives, got: {existing_violations:?}"
        );
    }

    #[test]
    fn test_shell_pipefail_grep_q_sigpipe_guard() {
        let linter = InvariantLinter::new();
        let diff = "\
diff --git a/tests/sample.sh b/tests/sample.sh
+++ b/tests/sample.sh
@@ -1,3 +1,12 @@
 #!/usr/bin/env bash
 set -euo pipefail
+./install.sh --dry-run | grep -q \"Would install\"
+./install.sh --dry-run | grep -Fq \"Would install\"
+./install.sh --dry-run | grep --quiet \"Would install\"
+out=$(./install.sh --dry-run)
+grep -Fq -- \"Would install\" <<< \"$out\"
+echo \"foo | grep -q bar\"
+# ./install.sh | grep -q \"commented out\"
+./install.sh --dry-run | grep -q \"waived\" # hadron-allow(shell-pipefail-grep-q-sigpipe-guard): intentional
+cmd || grep -q \"logical-or\" file.txt
diff --git a/tests/no_pipefail.sh b/tests/no_pipefail.sh
+++ b/tests/no_pipefail.sh
@@ -1,1 +1,3 @@
 #!/usr/bin/env sh
 set -eu
+./install.sh --dry-run | grep -q \"no pipefail here\"
";
        let violations: Vec<InvariantViolation> = linter
            .lint_diff(diff)
            .into_iter()
            .filter(|v| v.rule_name == SHELL_PIPEFAIL_GREP_Q_RULE)
            .collect();
        assert_eq!(
            violations.len(),
            3,
            "expected exactly 3 pipefail grep -q violations, got: {violations:?}"
        );
        assert!(violations[0].snippet.contains("grep -q"));
        assert!(violations[1].snippet.contains("grep -Fq"));
        assert!(violations[2].snippet.contains("grep --quiet"));

        // Verify repo-backed detection when `set -euo pipefail` sits outside the diff hunk.
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(tmp.path().join("tests")).unwrap();
        std::fs::write(
            tmp.path().join("tests/remote_pipefail.sh"),
            "#!/usr/bin/env bash\nset -euo pipefail\necho ok\n",
        )
        .unwrap();
        let hunk_only_diff = "\
diff --git a/tests/remote_pipefail.sh b/tests/remote_pipefail.sh
+++ b/tests/remote_pipefail.sh
@@ -30,1 +30,2 @@
+./install.sh --dry-run | grep -Eq \"ok\"
";
        let repo_eval = linter.lint_diff_split_in_repo(hunk_only_diff, Some(tmp.path()));
        assert!(
            repo_eval
                .blocks
                .iter()
                .any(|v| v.rule_name == SHELL_PIPEFAIL_GREP_Q_RULE),
            "repo-backed lint should detect pipefail from script header: {:?}",
            repo_eval.blocks
        );

        // Verify zero false positives on existing repo `.sh` scripts.
        let workspace_root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        for rel in [
            "install.sh",
            "scripts/check-windows.sh",
            "tests/test_install_script.sh",
            "tests/test_install_ps1.sh",
        ] {
            let path = workspace_root.join(rel);
            if !path.is_file() {
                continue;
            }
            let content = std::fs::read_to_string(&path).expect("read repo sh script");
            let mut full_diff = format!("diff --git a/{rel} b/{rel}\n+++ b/{rel}\n@@ -1,0 +1,1 @@\n");
            for line in content.lines() {
                full_diff.push('+');
                full_diff.push_str(line);
                full_diff.push('\n');
            }
            let found: Vec<_> = linter
                .lint_diff_split_in_repo(&full_diff, Some(&workspace_root))
                .blocks
                .into_iter()
                .filter(|v| v.rule_name == SHELL_PIPEFAIL_GREP_Q_RULE)
                .collect();
            assert!(
                found.is_empty(),
                "existing {rel} must have zero {SHELL_PIPEFAIL_GREP_Q_RULE} violations, got: {found:?}"
            );
        }
    }

    #[test]
    fn test_flock_unlock_guard_in_tests() {
        let linter = InvariantLinter::new();
        let diff = "\
diff --git a/crates/hadron-chamber/src/app/reload.rs b/crates/hadron-chamber/src/app/reload.rs
+++ b/crates/hadron-chamber/src/app/reload.rs
@@ -1,1 +1,22 @@
+fn prod_lock_fn(fd: i32) {
+    unsafe { libc::flock(fd, libc::LOCK_EX | libc::LOCK_NB); }
+}
+#[cfg(test)]
+mod tests {
+    #[test]
+    fn bad_test_without_unlock(fd: i32) {
+        unsafe { libc::flock(fd, libc::LOCK_EX | libc::LOCK_NB); }
+    }
+    #[test]
+    fn good_test_with_unlock(fd: i32) {
+        unsafe { libc::flock(fd, libc::LOCK_EX | libc::LOCK_NB); }
+        unsafe { libc::flock(fd, libc::LOCK_UN); }
+    }
+    #[test]
+    fn waived_test(fd: i32) {
+        unsafe { libc::flock(fd, libc::LOCK_EX | libc::LOCK_NB); } // hadron-allow(test-flock-unlock-guard): process exits
+    }
+}
";
        let violations: Vec<InvariantViolation> = linter
            .lint_diff(diff)
            .into_iter()
            .filter(|v| v.rule_name == TEST_FLOCK_UNLOCK_RULE)
            .collect();
        assert_eq!(
            violations.len(),
            1,
            "expected exactly 1 un-unlocked test flock violation, got: {violations:?}"
        );
        assert_eq!(violations[0].line_number, 8);
    }

    #[test]
    fn test_flock_unlock_guard_catches_lock_ex_after_prior_unlock() {
        let linter = InvariantLinter::new();
        let diff = "\
diff --git a/crates/hadron-chamber/src/app/reload.rs b/crates/hadron-chamber/src/app/reload.rs
+++ b/crates/hadron-chamber/src/app/reload.rs
@@ -1,1 +1,17 @@
+#[cfg(test)]
+mod tests {
+    #[test]
+    fn lock_unlock_then_unclosed_lock(fd: i32) {
+        unsafe { libc::flock(fd, libc::LOCK_EX); }
+        unsafe { libc::flock(fd, libc::LOCK_UN); }
+        unsafe { libc::flock(fd, libc::LOCK_EX | libc::LOCK_NB); }
+    }
+    #[test]
+    fn two_balanced_lock_pairs(fd: i32) {
+        unsafe { libc::flock(fd, libc::LOCK_EX); }
+        unsafe { libc::flock(fd, libc::LOCK_UN); }
+        unsafe { libc::flock(fd, libc::LOCK_EX); }
+        unsafe { libc::flock(fd, libc::LOCK_UN); }
+    }
+}
";
        let violations: Vec<InvariantViolation> = linter
            .lint_diff(diff)
            .into_iter()
            .filter(|v| v.rule_name == TEST_FLOCK_UNLOCK_RULE)
            .collect();
        assert_eq!(
            violations.len(),
            1,
            "expected trailing un-unlocked LOCK_EX after prior LOCK_UN to be flagged, got: {violations:?}"
        );
        assert_eq!(violations[0].line_number, 7);
    }

    #[test]
    fn test_chamber_render_global_atomic_bool_guard_and_corpus() {
        let linter = InvariantLinter::new();
        let diff = "\
diff --git a/crates/hadron-chamber/src/app/render/visualizer.rs b/crates/hadron-chamber/src/app/render/visualizer.rs
+++ b/crates/hadron-chamber/src/app/render/visualizer.rs
@@ -1,1 +1,14 @@
+static DRAG_MOVED: AtomicBool = AtomicBool::new(false);
+pub(crate) static OTHER_FLAG: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
+fn ok_ref(_x: &'static AtomicBool) {}
+let local_flag = AtomicBool::new(false);
+// static COMMENTED: AtomicBool = AtomicBool::new(false);
+static WAIVED: AtomicBool = AtomicBool::new(false); // hadron-allow(chamber-render-global-atomic-bool-guard): intentional
+#[cfg(test)]
+mod tests {
+    static TEST_ONLY: AtomicBool = AtomicBool::new(false);
+}
diff --git a/crates/hadron-chamber/src/app/render/git/diff.rs b/crates/hadron-chamber/src/app/render/git/diff.rs
+++ b/crates/hadron-chamber/src/app/render/git/diff.rs
@@ -1,1 +1,2 @@
+static NESTED_DRAG: AtomicBool = AtomicBool::new(false);
diff --git a/crates/hadron-chamber/src/sys.rs b/crates/hadron-chamber/src/sys.rs
+++ b/crates/hadron-chamber/src/sys.rs
@@ -1,1 +1,2 @@
+static PROCESS_WIDE: AtomicBool = AtomicBool::new(false);
";
        let violations: Vec<InvariantViolation> = linter
            .lint_diff(diff)
            .into_iter()
            .filter(|v| v.rule_name == CHAMBER_RENDER_GLOBAL_ATOMIC_RULE)
            .collect();
        let snippets: Vec<&str> = violations.iter().map(|v| v.snippet.as_str()).collect();
        assert_eq!(
            violations.len(),
            3,
            "expected 3 unwaived production render static AtomicBool violations (including nested git/diff.rs), got: {snippets:?}"
        );
        assert!(violations[0].snippet.contains("DRAG_MOVED"));
        assert!(violations[1].snippet.contains("OTHER_FLAG"));
        assert!(violations[2].snippet.contains("NESTED_DRAG"));
        assert_eq!(
            violations[2].file_path,
            "crates/hadron-chamber/src/app/render/git/diff.rs"
        );

        // Zero false positives across all existing Chamber render/**/*.rs files.
        let render_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../hadron-chamber/src/app/render");
        let mut files = Vec::new();
        collect_rs_files(&render_dir, &mut files);
        assert!(!files.is_empty());
        let mut existing_violations = Vec::new();
        for path in files {
            let rel = path
                .strip_prefix(&render_dir)
                .expect("relative render path")
                .to_string_lossy()
                .replace('\\', "/");
            let diff_path = format!("crates/hadron-chamber/src/app/render/{rel}");
            let content = std::fs::read_to_string(&path).expect("read render rs file");
            let mut full_diff = format!(
                "diff --git a/{diff_path} b/{diff_path}\n+++ b/{diff_path}\n@@ -1,0 +1,1 @@\n"
            );
            for line in content.lines() {
                full_diff.push('+');
                full_diff.push_str(line);
                full_diff.push('\n');
            }
            existing_violations.extend(
                linter
                    .lint_diff(&full_diff)
                    .into_iter()
                    .filter(|v| v.rule_name == CHAMBER_RENDER_GLOBAL_ATOMIC_RULE),
            );
        }
        assert!(
            existing_violations.is_empty(),
            "existing render/**/*.rs files must produce zero {CHAMBER_RENDER_GLOBAL_ATOMIC_RULE} false positives, got: {existing_violations:?}"
        );
    }

    #[test]
    fn test_chamber_canvas_mouseup_deselect_guard_and_corpus() {
        let linter = InvariantLinter::new();
        let diff = "\
diff --git a/crates/hadron-chamber/src/app/render/visualizer.rs b/crates/hadron-chamber/src/app/render/visualizer.rs
+++ b/crates/hadron-chamber/src/app/render/visualizer.rs
@@ -1,1 +1,45 @@
+fn bad_deselect() {
+    div()
+        .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, cx| {
+            if !this.drag_moved {
+                this.visualizer_selected_quark = None;
+                cx.notify();
+            }
+        }))
+        .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, cx| {
+            if !this.drag_moved && this.visualizer_selected_crate.take().is_some() {
+                cx.notify();
+            }
+        }))
+        .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, cx| {
+            let had_canvas_mouse_down = this.visualizer_last_mouse.take().is_some();
+            if had_canvas_mouse_down && !this.drag_moved {
+                this.visualizer_selected_quark = None;
+                cx.notify();
+            }
+        }))
+        .on_mouse_up(MouseButton::Left, |_, _, cx| cx.stop_propagation())
+        .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, cx| {
+            this.visualizer_crates_last_mouse = None;
+            this.visualizer_crates_drag_moved = false;
+            cx.stop_propagation();
+        }))
+        .on_mouse_up_out(MouseButton::Left, cx.listener(|this, _, _, cx| {
+            this.visualizer_selected_quark = None;
+        }))
+        .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, cx| {
+            this.visualizer_selected_quark = None; // hadron-allow(chamber-canvas-mouse-up-deselect-guard): intentional
+        }));
+}
+#[cfg(test)]
+mod tests {
+    fn test_only() {
+        div().on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, _| {
+            this.visualizer_selected_quark = None;
+        }));
+    }
+}
diff --git a/crates/hadron-chamber/src/app/render/git/diff.rs b/crates/hadron-chamber/src/app/render/git/diff.rs
+++ b/crates/hadron-chamber/src/app/render/git/diff.rs
@@ -1,1 +1,7 @@
+fn nested_render_guards() {
+    let _ = std::fs::read_to_string(\"foo\");
+    let _ = canvas(|_, _, _| {}, |_, _, _, _| {});
+    div().on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, _| {
+        this.selected_hunk = None;
+    }));
+}
";
        let all = linter.lint_diff(diff);
        let mouseup_violations: Vec<&InvariantViolation> = all
            .iter()
            .filter(|v| v.rule_name == CHAMBER_CANVAS_MOUSEUP_DESELECT_RULE)
            .collect();
        assert_eq!(
            mouseup_violations.len(),
            3,
            "expected 3 unguarded on_mouse_up deselect violations (= None, .take(), nested git/diff.rs), got: {mouseup_violations:?}"
        );
        assert!(mouseup_violations[0].snippet.contains("visualizer_selected_quark = None"));
        assert!(mouseup_violations[1].snippet.contains("visualizer_selected_crate.take()"));
        assert_eq!(
            mouseup_violations[2].file_path,
            "crates/hadron-chamber/src/app/render/git/diff.rs"
        );
        // Verify nested `app/render/git/diff.rs` is also covered by UI I/O and Canvas Sizing guards.
        assert!(
            all.iter().any(|v| {
                v.file_path == "crates/hadron-chamber/src/app/render/git/diff.rs"
                    && v.rule_name == "UI Render-Thread I/O Guard"
            }),
            "nested app/render/git/*.rs must be covered by UI Render-Thread I/O Guard"
        );
        assert!(
            all.iter().any(|v| {
                v.file_path == "crates/hadron-chamber/src/app/render/git/diff.rs"
                    && v.rule_name == CANVAS_SIZING_GUARD_RULE
            }),
            "nested app/render/git/*.rs must be covered by GPUI Canvas Explicit Sizing Guard"
        );

        // Zero false positives across all existing Chamber render/**/*.rs files.
        let render_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../hadron-chamber/src/app/render");
        let mut files = Vec::new();
        collect_rs_files(&render_dir, &mut files);
        assert!(!files.is_empty());
        let mut existing_violations = Vec::new();
        for path in files {
            let rel = path
                .strip_prefix(&render_dir)
                .expect("relative render path")
                .to_string_lossy()
                .replace('\\', "/");
            let diff_path = format!("crates/hadron-chamber/src/app/render/{rel}");
            let content = std::fs::read_to_string(&path).expect("read render rs file");
            let mut full_diff = format!(
                "diff --git a/{diff_path} b/{diff_path}\n+++ b/{diff_path}\n@@ -1,0 +1,1 @@\n"
            );
            for line in content.lines() {
                full_diff.push('+');
                full_diff.push_str(line);
                full_diff.push('\n');
            }
            existing_violations.extend(
                linter
                    .lint_diff(&full_diff)
                    .into_iter()
                    .filter(|v| v.rule_name == CHAMBER_CANVAS_MOUSEUP_DESELECT_RULE),
            );
        }
        assert!(
            existing_violations.is_empty(),
            "existing render/**/*.rs files must produce zero {CHAMBER_CANVAS_MOUSEUP_DESELECT_RULE} false positives, got: {existing_violations:?}"
        );
    }
}
