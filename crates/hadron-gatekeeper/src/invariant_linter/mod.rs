//! Diff and file linter enforcing Hadron's promoted structural and operational invariants.

mod guards;
mod paths;
mod scanners;
#[cfg(test)]
mod tests;

use crate::cfg_test::{
    count_code_braces, hunk_context_after_at, is_comment_or_string_line,
    load_repo_rs_cfg_test_mask, CfgTestTracker,
};
use hadron_lattice::gate_rules::{glob_matches, ProjectGateRule, RuleSeverity};
use regex::{Regex, RegexBuilder};
use serde::{Deserialize, Serialize};

use guards::{
    has_adhoc_tmp_marker, has_available_parallelism, has_backend_unbounded_subprocess_call,
    has_fs_rename, has_fs_write, has_notify_waiters_call, has_prod_danger_token_call,
    has_prod_lock_unwrap_or_expect, has_raw_git_or_gh_command, has_raw_powershell_command,
    has_render_global_atomic_bool, has_sh_pipe_into_grep_quiet, has_silent_persistence_error_drop,
    has_sync_fs_io, has_sync_path_stat, has_sync_registry_io, has_ui_subprocess_call,
    has_unbounded_file_read_call, has_unbounded_http_client_call, has_unguarded_git_diff,
    has_unguarded_rail_bare_key_binding, has_unjailed_forge_root_join, has_unjailed_mcp_root_join,
    has_window_zoom_window_call, line_enables_sh_pipefail, load_repo_sh_has_pipefail,
    update_absolute_chain_on_line, update_resizable_panel_chain_on_line,
    CanvasMouseUpDeselectTracker, CanvasSizingTracker, CommandsDocsParityTracker,
    LockfileCreateNewTracker, TestFlockTracker, UnboundedStreamReadTracker,
    BOUNDED_FILE_READ_RULE, BOUNDED_HTTP_CLIENT_RULE, CHAMBER_RENDER_GLOBAL_ATOMIC_RULE,
    FORGE_ROOT_JAIL_RULE, SHELL_PIPEFAIL_GREP_Q_RULE, SSOT_ATOMIC_WRITE_RULE,
    TOKIO_NOTIFY_WAITERS_RULE,
};
use paths::{
    is_atomic_write_ssot_path, is_backend_subprocess_guarded_path, is_chamber_render_path,
    is_chamber_source_path, is_chamber_strict_ui_path, is_chamber_sys_path, is_chamber_ui_method_path,
    is_chamber_ui_path, is_chamber_widgets_path, is_common_test_path, is_danger_token_exempt_path,
    is_hadron_workspace_path, is_locks_ssot_path, is_mcp_tools_path, is_test_or_build_path,
    is_wsl_command_exempt_path,
};
use scanners::{
    has_event_handler_opener, has_window_state_hook, is_background_offload_marker,
    is_comment_line, is_fn_boundary, is_ui_render_signature,
};
pub(crate) fn strip_line_comments_only(line: &str) -> String {
    scanners::strip_line_comments_only(line)
}

fn is_forge_src_path(path: &str) -> bool {
    let norm = path.replace('\\', "/");
    norm.ends_with(".rs")
        && norm.contains("crates/hadron-forge/src/")
        && !norm.ends_with("crates/hadron-forge/src/file.rs")
}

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

pub(super) fn push_unless_waived(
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
        let mut commands_docs_parity = CommandsDocsParityTracker::default();
        let mut unbounded_stream_read = UnboundedStreamReadTracker::default();
        let mut lockfile_create_new = LockfileCreateNewTracker::default();
        let mut last_in_cfg_test = false;

        for line in diff.lines() {
            if let Some(raw_path) = line.strip_prefix("+++ b/").or_else(|| line.strip_prefix("+++ ")) {
                canvas_sizing.flush_closed(&current_file, &mut violations);
                canvas_mouseup.reset();
                test_flock.flush_and_reset(&mut violations);
                unbounded_stream_read.reset();
                lockfile_create_new.reset();
                current_file = raw_path.trim().to_string();
                commands_docs_parity.mark_file(&current_file);
                current_line = 0;
                cfg_test.reset();
                last_in_cfg_test = false;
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
                commands_docs_parity.reset_literal_state();
                unbounded_stream_read.reset();
                lockfile_create_new.reset();
                last_in_cfg_test = false;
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
                if !line.starts_with("---")
                    && current_file.replace('\\', "/") == "crates/hadron-chamber/src/text.rs"
                {
                    let mask_in_cfg_test =
                        file_cfg_mask.get(current_line).copied().unwrap_or(false);
                    if !last_in_cfg_test && !mask_in_cfg_test {
                        commands_docs_parity.record_removed_line(&line[1..]);
                    }
                }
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
                unbounded_stream_read.reset();
                lockfile_create_new.reset();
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
                    unbounded_stream_read.reset();
                    lockfile_create_new.reset();
                    in_ui_render_fn = true;
                    bg_exec.reset();
                    event_handler.reset();
                    seen_tmp_path_in_fn = false;
                    in_absolute_chain = false;
                    in_resizable_panel_chain = false;
                } else if is_fn_boundary(trimmed) {
                    canvas_sizing.flush_closed(&current_file, &mut violations);
                    test_flock.flush_and_reset(&mut violations);
                    unbounded_stream_read.reset();
                    lockfile_create_new.reset();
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
            last_in_cfg_test = effective_in_cfg_test;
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

            if is_prod_rs
                && current_file.replace('\\', "/") == "crates/hadron-chamber/src/text.rs"
                && !is_comment_or_string_line(trimmed)
            {
                commands_docs_parity.record_line(&current_file, current_line, is_added, trimmed);
            }

            if is_prod_rs && !is_comment_or_string_line(trimmed) {
                unbounded_stream_read.process_line(
                    &current_file,
                    current_line,
                    is_added,
                    trimmed,
                    &mut violations,
                );
                if !is_locks_ssot_path(&current_file) {
                    lockfile_create_new.process_line(
                        &current_file,
                        current_line,
                        is_added,
                        trimmed,
                        &mut violations,
                    );
                }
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
                if is_prod_rs
                    && (current_file.contains("crates/hadron-chamber") || current_file.contains("theme"))
                    && !is_comment_or_string_line(trimmed)
                    && crate::red_team::has_css_font_family_stack(trimmed)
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
                    && (has_sync_fs_io(trimmed)
                        || has_sync_path_stat(trimmed)
                        || has_sync_registry_io(trimmed));
                let is_ui_path_process_or_parallelism = is_chamber_ui_path(&current_file)
                    && (has_ui_subprocess_call(trimmed) || has_available_parallelism(trimmed));
                let is_ui_method_io = in_ui_render_fn
                    && !in_background_exec
                    && (has_sync_fs_io(trimmed)
                        || has_sync_path_stat(trimmed)
                        || has_sync_registry_io(trimmed)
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

                // 7. State Hooks Outside Render (`always.md`): `window.use_state` /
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

                // 8. SSOT Atomic Write Guard: raw `std::fs::write(` / `fs::write(` /
                // `tokio::fs::write(` calls and ad-hoc `.tmp` rename patterns outside
                // `crates/hadron-lattice/src/json_store.rs` must route through SSOT
                // `hadron_lattice::json_store::write_{bytes,text,json}_atomic`.
                if is_prod_rs
                    && !is_atomic_write_ssot_path(&current_file)
                    && !is_comment_or_string_line(trimmed)
                    && ((has_fs_rename(trimmed)
                        && (seen_tmp_path_in_fn || has_adhoc_tmp_marker(trimmed)))
                        || has_fs_write(trimmed))
                {
                    push_unless_waived(
                        &mut violations,
                        trimmed,
                        None,
                        InvariantViolation {
                            rule_name: SSOT_ATOMIC_WRITE_RULE.to_string(),
                            file_path: current_file.clone(),
                            line_number: current_line,
                            snippet: trimmed.to_string(),
                        },
                    );
                }

                // 9. Silent Persistence Error Drop Guard (Rule 8): do not discard `Result`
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

                // 10. Danger Color Token Guard: `theme::danger()` (#ef4444) is reserved strictly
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

                // 11. Production Lock Unwrap/Expect Guard: production mutex/rwlock calls must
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

                // 12. MCP Tool Root Jail Guard: `hadron-forge-mcp/src/tools/` must route paths
                // through `resolve_jailed_path*`, never raw `self.root.join(...)` / `self.root.path().join(...)`.
                if is_prod_rs
                    && is_mcp_tools_path(&current_file)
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

                // 12b. Forge Root Jail Guard: `crates/hadron-forge/src/` (outside SSOT `file.rs`)
                // must route paths through `resolve_jailed_path` / `resolve_jailed_path_for_write`,
                // never raw `root.path().join(...)` / `self.root.path().join(...)` / `self.root.join(...)`.
                if is_prod_rs
                    && is_forge_src_path(&current_file)
                    && !is_comment_or_string_line(trimmed)
                    && has_unjailed_forge_root_join(trimmed)
                {
                    push_unless_waived(
                        &mut violations,
                        trimmed,
                        None,
                        InvariantViolation {
                            rule_name: FORGE_ROOT_JAIL_RULE.to_string(),
                            file_path: current_file.clone(),
                            line_number: current_line,
                            snippet: trimmed.to_string(),
                        },
                    );
                }

                // 13. Unguarded Git Diff Separator Guard: dynamic `git diff` invocations must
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

                // 14. Backend Unbounded Subprocess Guard (`always.md`): production backend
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

                // 15. Windows Custom Titlebar Zoom Guard (`always.md`): on Windows `window.zoom_window()`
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

                // 16. GPUI Bare-Key Panel Binding Guard: bare-key shortcuts scoped to a `...Rail`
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

                // 17. GPUI ResizablePanel API Guard: `StyleSized::input_size` injects padding/`h_6`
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

                // 18. Shell Pipefail Grep-Q SIGPIPE Guard: under `set -euo pipefail`, piping into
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

                // 19. Chamber Render Global AtomicBool Guard: drag/hover state in `app/render/`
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

                // 19b. Tokio Notify::notify_waiters Guard: `notify_waiters()` drops wakeups
                // fired before `.notified().await` registers. Use `notify_one()` or a
                // `tokio::sync::watch::channel` instead.
                if is_prod_rs
                    && !is_comment_or_string_line(trimmed)
                    && has_notify_waiters_call(trimmed)
                {
                    push_unless_waived(
                        &mut violations,
                        trimmed,
                        None,
                        InvariantViolation {
                            rule_name: TOKIO_NOTIFY_WAITERS_RULE.to_string(),
                            file_path: current_file.clone(),
                            line_number: current_line,
                            snippet: format!(
                                "{trimmed} // use notify_one() or tokio::sync::watch::channel instead of notify_waiters()"
                            ),
                        },
                    );
                }

                // 19c. Bounded Http Client Guard: bare `reqwest::Client::new()` / `reqwest::get()`
                // have no connect or read timeout and can hang turns indefinitely.
                if is_prod_rs
                    && !is_comment_or_string_line(trimmed)
                    && has_unbounded_http_client_call(trimmed)
                {
                    push_unless_waived(
                        &mut violations,
                        trimmed,
                        None,
                        InvariantViolation {
                            rule_name: BOUNDED_HTTP_CLIENT_RULE.to_string(),
                            file_path: current_file.clone(),
                            line_number: current_line,
                            snippet: format!(
                                "{trimmed} // use reqwest::Client::builder() with explicit connect_timeout/read_timeout/timeout"
                            ),
                        },
                    );
                }

                // 19d. Bounded File Read Guard: raw `std::fs::read*` / `fs::read*` /
                // `tokio::fs::read*` perform unbounded allocations; route through
                // `hadron_lattice::json_store::{read_bounded_utf8, read_bounded_bytes}`.
                if is_prod_rs
                    && !is_comment_or_string_line(trimmed)
                    && has_unbounded_file_read_call(trimmed)
                {
                    push_unless_waived(
                        &mut violations,
                        trimmed,
                        None,
                        InvariantViolation {
                            rule_name: BOUNDED_FILE_READ_RULE.to_string(),
                            file_path: current_file.clone(),
                            line_number: current_line,
                            snippet: format!(
                                "{trimmed} // use hadron_lattice::json_store::read_bounded_utf8/read_bounded_bytes (or File::open + .take(max + 1))"
                            ),
                        },
                    );
                }

                // 20. Any additional custom regex rules registered in self.rules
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

                // 21. Declarative project gate rules (.hadron/rules.json)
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
        commands_docs_parity.flush_into(&mut violations);

        CustomRuleEvaluation {
            blocks: violations,
            warnings,
        }
    }
}
