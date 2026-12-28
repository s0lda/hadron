use super::guards::{
    CANVAS_SIZING_GUARD_RULE, CHAMBER_CANVAS_MOUSEUP_DESELECT_RULE,
    CHAMBER_RENDER_GLOBAL_ATOMIC_RULE, COMMANDS_DOCS_PARITY_RULE, SHELL_PIPEFAIL_GREP_Q_RULE,
    TEST_FLOCK_UNLOCK_RULE, UNBOUNDED_STREAM_READ_RULE,
};
use super::*;


#[test]
fn test_invariant_linter_bans_unqualified_colors() {
    let mut linter = InvariantLinter::new();
    linter.add_forbidden_pattern("One Font Family", r"font_family\s*=\s*.*,");

    let diff = "\
diff --git a/crates/hadron-chamber/src/app/theme.rs b/crates/hadron-chamber/src/app/theme.rs
+++ b/crates/hadron-chamber/src/app/theme.rs
@@ -1,0 +1,1 @@
+theme.font_family = \"JetBrains Mono, Menlo, monospace\";
";
    let violations = linter.lint_diff(diff);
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
    let violations: Vec<_> = linter
        .lint_diff(&diff)
        .into_iter()
        .filter(|v| v.rule_name == "UI Render-Thread I/O Guard")
        .collect();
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
    let violations: Vec<_> = linter
        .lint_diff(&diff)
        .into_iter()
        .filter(|v| v.rule_name == "UI Render-Thread I/O Guard")
        .collect();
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
    let violations: Vec<_> = linter
        .lint_diff(diff)
        .into_iter()
        .filter(|v| v.rule_name == "UI Render-Thread I/O Guard")
        .collect();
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
    let violations: Vec<_> = linter
        .lint_diff(diff)
        .into_iter()
        .filter(|v| v.rule_name == "UI Render-Thread I/O Guard")
        .collect();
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
    assert_eq!(violations.len(), 7, "expected 7 SSOT Atomic Write Guard violations, got: {violations:?}");
    assert!(violations.iter().all(|v| v.rule_name == SSOT_ATOMIC_WRITE_RULE));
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
    assert_eq!(violations.len(), 2, "only prod_after_cfg_test write and rename should trigger, got: {violations:?}");
    assert!(violations.iter().all(|v| v.rule_name == SSOT_ATOMIC_WRITE_RULE));
    assert!(violations.iter().all(|v| v.file_path == "crates/hadron-gluon/src/foo.rs"));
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
fn test_invariant_linter_catches_unjailed_mcp_tool_root_join_across_all_tools() {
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
        4,
        "expected 4 MCP Tool Root Jail Guard violations (including inspect.rs and screenshot.rs), got: {violations:?}"
    );
    assert!(violations
        .iter()
        .all(|v| v.rule_name == "MCP Tool Root Jail Guard"));
    assert_eq!(violations[0].file_path, "crates/hadron-forge-mcp/src/tools/edit.rs");
    assert_eq!(violations[1].file_path, "crates/hadron-forge-mcp/src/tools/edit.rs");
    assert_eq!(violations[2].file_path, "crates/hadron-forge-mcp/src/tools/inspect.rs");
    assert_eq!(violations[3].file_path, "crates/hadron-forge-mcp/src/tools/screenshot.rs");
}

#[test]
fn test_invariant_linter_guards_nucleus_git_and_modularized_chamber_backend_files() {
    let linter = InvariantLinter::new();
    let raw_git = concat!("std::process::Command::new(\"", "git", "\")");
    let diff = format!(
        "\
diff --git a/crates/hadron-forge/src/nucleus.rs b/crates/hadron-forge/src/nucleus.rs
+++ b/crates/hadron-forge/src/nucleus.rs
@@ -130,1 +130,2 @@ fn git_in_dir()
+    let _c = {raw_git};
diff --git a/crates/hadron-chamber/src/vcs/github.rs b/crates/hadron-chamber/src/vcs/github.rs
+++ b/crates/hadron-chamber/src/vcs/github.rs
@@ -10,1 +10,2 @@ fn fetch()
+    let _out = cmd.output();
diff --git a/crates/hadron-chamber/src/workspace_io.rs b/crates/hadron-chamber/src/workspace_io.rs
+++ b/crates/hadron-chamber/src/workspace_io.rs
@@ -10,1 +10,2 @@ fn probe()
+    let _out = cmd.output();
diff --git a/crates/hadron-chamber/src/wsl.rs b/crates/hadron-chamber/src/wsl.rs
+++ b/crates/hadron-chamber/src/wsl.rs
@@ -10,1 +10,2 @@ fn probe()
+    let _out = cmd.output();
diff --git a/crates/hadron-chamber/src/symbols.rs b/crates/hadron-chamber/src/symbols.rs
+++ b/crates/hadron-chamber/src/symbols.rs
@@ -10,1 +10,2 @@ fn probe()
+    let _out = cmd.output();
"
    );
    let violations = linter.lint_diff(&diff);
    assert_eq!(violations.len(), 5, "expected 5 violations, got: {violations:?}");
    assert_eq!(violations[0].file_path, "crates/hadron-forge/src/nucleus.rs");
    assert!(violations[1..]
        .iter()
        .all(|v| v.rule_name == "Backend Unbounded Subprocess Guard"));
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
    let all_violations = linter.lint_diff(diff);
    let violations: Vec<&InvariantViolation> = all_violations
        .iter()
        .filter(|v| v.rule_name == "Backend Unbounded Subprocess Guard")
        .collect();
    let stream_violations: Vec<&InvariantViolation> = all_violations
        .iter()
        .filter(|v| v.rule_name == UNBOUNDED_STREAM_READ_RULE)
        .collect();
    assert_eq!(
        stream_violations.len(),
        3,
        "expected 3 Unbounded Stream Read Guard violations for .wait_with_output().await, got: {stream_violations:?}"
    );
    assert_eq!(
        violations.len(),
        9,
        "expected 9 Backend Unbounded Subprocess Guard violations, got: {all_violations:?}"
    );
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
        4,
        "expected bare sync child.wait() blocked in merge.rs, statusline.rs, and launcher.rs plus .output() in launcher.rs, got: {backend_violations:?}"
    );
    assert_eq!(backend_violations[0].file_path, "crates/hadron-gluon/src/merge.rs");
    assert!(backend_violations[0].snippet.contains("child.wait()"));
    assert_eq!(backend_violations[1].file_path, "crates/hadron-gluon/src/statusline.rs");
    assert!(backend_violations[1].snippet.contains("child.wait()"));
    assert_eq!(backend_violations[2].file_path, "crates/hadron-chamber/src/launcher.rs");
    assert!(backend_violations[2].snippet.contains("child.wait()"));
    assert_eq!(backend_violations[3].file_path, "crates/hadron-chamber/src/launcher.rs");
    assert!(backend_violations[3].snippet.contains(".output()"));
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
fn test_one_font_family_ignores_tests_and_rust_signatures() {
    let linter = InvariantLinter::new();
    let diff = "\
diff --git a/crates/hadron-chamber/src/theme.rs b/crates/hadron-chamber/src/theme.rs
+++ b/crates/hadron-chamber/src/theme.rs
@@ -1,0 +1,6 @@
+fn apply_font(font_family: &str, size: f32) {}
+let _ = Style { font_family: theme.font_family.clone(), size: 12.0 };
+let bad = \"unused\"; let font_family = \"Inter, sans-serif\";
+#[cfg(test)]
+mod tests {
+    let font_family = \"Inter, sans-serif\";
+}
diff --git a/crates/hadron-chamber/tests/theme_test.rs b/crates/hadron-chamber/tests/theme_test.rs
+++ b/crates/hadron-chamber/tests/theme_test.rs
@@ -1,0 +1,1 @@
+let font_family = \"Inter, sans-serif\";
";
    let violations: Vec<InvariantViolation> = linter
        .lint_diff(diff)
        .into_iter()
        .filter(|v| v.rule_name == "One Font Family")
        .collect();
    assert_eq!(violations.len(), 1, "expected only prod CSS stack: {violations:?}");
    assert_eq!(violations[0].file_path, "crates/hadron-chamber/src/theme.rs");
    assert_eq!(violations[0].line_number, 3);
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

#[test]
fn test_ui_render_thread_guard_blocks_environment_and_sandbox_probes_outside_background_executor() {
    let linter = InvariantLinter::new();
    let diff = "\
diff --git a/crates/hadron-chamber/src/app/settings/providers.rs b/crates/hadron-chamber/src/app/settings/providers.rs
+++ b/crates/hadron-chamber/src/app/settings/providers.rs
@@ -1700,1 +1700,8 @@ fn render_environment(&mut self)
+    let disp = crate::sys::detect_display_environment();
+    let plat = hadron_gatekeeper::detect_sandbox_platform_for_path(&self.path);
+    // Never call detect_display_environment() or detect_sandbox_platform_for_path() in UI
+    let _note = \"detect_display_environment() detect_sandbox_platform_for_path()\";
+#[cfg(test)]
+mod tests {
+    fn ok_test() { let _ = detect_display_environment(); let _ = detect_sandbox_platform_for_path(p); }
+}
diff --git a/crates/hadron-chamber/src/app/mod.rs b/crates/hadron-chamber/src/app/mod.rs
+++ b/crates/hadron-chamber/src/app/mod.rs
@@ -100,1 +100,2 @@ fn helper()
+    let _ = detect_sandbox_platform_for_path(&path);
diff --git a/crates/hadron-chamber/src/app/reload.rs b/crates/hadron-chamber/src/app/reload.rs
+++ b/crates/hadron-chamber/src/app/reload.rs
@@ -120,1 +120,9 @@ pub(super) fn gather(repo_root: &std::path::Path)
+    let disp = crate::sys::detect_display_environment();
+    let plat = hadron_gatekeeper::detect_sandbox_platform_for_path(repo_root);
+@@ -200,1 +200,5 @@ fn reload_if_changed(&mut self, cx: &mut Context<Self>)
+    let bad = crate::sys::detect_display_environment();
+    cx.background_executor().spawn(async move {
+        let _ok = hadron_gatekeeper::detect_sandbox_platform_for_path(&root);
+    });
";
    let ui_violations: Vec<InvariantViolation> = linter
        .lint_diff(diff)
        .into_iter()
        .filter(|v| v.rule_name == "UI Render-Thread I/O Guard")
        .collect();
    assert_eq!(
        ui_violations.len(),
        4,
        "expected 2 violations in settings/providers.rs, 1 in app/mod.rs, 1 in reload.rs UI method, and 0 in WorkspaceScan::gather or background_executor, got: {ui_violations:?}"
    );
    assert_eq!(ui_violations[0].file_path, "crates/hadron-chamber/src/app/settings/providers.rs");
    assert!(ui_violations[0].snippet.contains("detect_display_environment"));
    assert_eq!(ui_violations[1].file_path, "crates/hadron-chamber/src/app/settings/providers.rs");
    assert!(ui_violations[1].snippet.contains("detect_sandbox_platform_for_path"));
    assert_eq!(ui_violations[2].file_path, "crates/hadron-chamber/src/app/mod.rs");
    assert_eq!(ui_violations[3].file_path, "crates/hadron-chamber/src/app/reload.rs");
    assert!(ui_violations[3].snippet.contains("let bad ="));
}

#[test]
fn test_commands_docs_parity_guard_flags_new_listed_command_without_docs() {
    let linter = InvariantLinter::new();

    // 1. Adding a listed: true single-line Command without docs/commands.md MUST be flagged.
    let missing_docs = "\
diff --git a/crates/hadron-chamber/src/text.rs b/crates/hadron-chamber/src/text.rs
+++ b/crates/hadron-chamber/src/text.rs
@@ -115,0 +116,1 @@ pub const COMMANDS: &[Command] = &[
+    Command { name: \"widget\", detail: \"Show widget\", arity: Arity::None, arg: ArgSource::None, listed: true },
";
    let violations: Vec<InvariantViolation> = linter
        .lint_diff(missing_docs)
        .into_iter()
        .filter(|v| v.rule_name == COMMANDS_DOCS_PARITY_RULE)
        .collect();
    assert_eq!(violations.len(), 1, "expected 1 parity violation, got {violations:?}");
    assert_eq!(violations[0].file_path, "crates/hadron-chamber/src/text.rs");
    assert!(violations[0].snippet.contains("docs/commands.md"));
    assert!(violations[0]
        .snippet
        .contains("docs_commands_md_stays_in_parity_with_commands_table"));

    // 2. Adding a multi-line listed: true Command without docs/commands.md MUST be flagged.
    let multiline_missing_docs = "\
diff --git a/crates/hadron-chamber/src/text.rs b/crates/hadron-chamber/src/text.rs
+++ b/crates/hadron-chamber/src/text.rs
@@ -115,0 +116,7 @@ pub const COMMANDS: &[Command] = &[
+    Command {
+        name: \"multi\",
+        detail: \"Multi-line command\",
+        arity: Arity::None,
+        arg: ArgSource::None,
+        listed: true,
+    },
";
    let multi_violations: Vec<InvariantViolation> = linter
        .lint_diff(multiline_missing_docs)
        .into_iter()
        .filter(|v| v.rule_name == COMMANDS_DOCS_PARITY_RULE)
        .collect();
    assert_eq!(multi_violations.len(), 1, "expected 1 multi-line violation, got {multi_violations:?}");

    // 3. Pairing the same addition with docs/commands.md (even later in diff) MUST pass.
    let paired = format!(
        "{missing_docs}\
diff --git a/docs/commands.md b/docs/commands.md
+++ b/docs/commands.md
@@ -40,0 +41,1 @@
+| `/widget` | Show widget |
"
    );
    assert!(
        linter
            .lint_diff(&paired)
            .into_iter()
            .all(|v| v.rule_name != COMMANDS_DOCS_PARITY_RULE),
        "paired docs/commands.md edit must satisfy {COMMANDS_DOCS_PARITY_RULE}"
    );

    // 4. Adding a listed: false alias, editing an existing listed: true command's gloss,
    //    or unrelated text.rs edits / #[cfg(test)] helpers MUST produce zero false positives.
    let safe_diff = "\
diff --git a/crates/hadron-chamber/src/text.rs b/crates/hadron-chamber/src/text.rs
+++ b/crates/hadron-chamber/src/text.rs
@@ -93,1 +93,2 @@ pub const COMMANDS: &[Command] = &[
-    Command { name: \"help\", detail: \"Old help\", arity: Arity::None, arg: ArgSource::None, listed: true },
+    Command { name: \"help\", detail: \"Updated help\", arity: Arity::None, arg: ArgSource::None, listed: true },
+    Command { name: \"h\", detail: \"Alias for /help\", arity: Arity::None, arg: ArgSource::None, listed: false },
@@ -66,1 +67,2 @@
+pub struct Command { pub name: &'static str }
+pub fn unrelated_helper() -> usize { 42 }
+#[cfg(test)]
+mod tests {
+    fn make() { let _ = Command { name: \"t\", detail: \"d\", arity: Arity::None, arg: ArgSource::None, listed: true }; }
+}
";
    let safe_violations: Vec<InvariantViolation> = linter
        .lint_diff(safe_diff)
        .into_iter()
        .filter(|v| v.rule_name == COMMANDS_DOCS_PARITY_RULE)
        .collect();
    assert!(
        safe_violations.is_empty(),
        "expected zero false positives for alias/gloss/unrelated/test edits, got {safe_violations:?}"
    );

    // 5. Flipping listed: false -> listed: true without docs/commands.md MUST be flagged.
    let flip_listed = "\
diff --git a/crates/hadron-chamber/src/text.rs b/crates/hadron-chamber/src/text.rs
+++ b/crates/hadron-chamber/src/text.rs
@@ -124,1 +124,1 @@ pub const COMMANDS: &[Command] = &[
-    Command { name: \"adr\", detail: \"Settle\", arity: Arity::Body, arg: ArgSource::None, listed: false },
+    Command { name: \"adr\", detail: \"Settle\", arity: Arity::Body, arg: ArgSource::None, listed: true },
";
    let flip_violations: Vec<InvariantViolation> = linter
        .lint_diff(flip_listed)
        .into_iter()
        .filter(|v| v.rule_name == COMMANDS_DOCS_PARITY_RULE)
        .collect();
    assert_eq!(flip_violations.len(), 1, "flipping listed: false -> true must be flagged");
}

#[test]
fn test_ui_render_thread_guard_blocks_sync_registry_calls_outside_background_executor() {
    let linter = InvariantLinter::new();
    let diff = "\
diff --git a/crates/hadron-chamber/src/app/settings/providers.rs b/crates/hadron-chamber/src/app/settings/providers.rs
+++ b/crates/hadron-chamber/src/app/settings/providers.rs
@@ -2750,1 +2750,20 @@ fn render_wizard(&mut self, cx: &mut Context<Self>)
+    let bad_avail = QuarkKind::available_agents();
+    let bad_cached = hadron_gluon::adapter::registry::loader::load_cached_registry();
+    let bad_fetch = hadron_gluon::adapter::registry::loader::fetch_and_cache_registry();
+    // Pure bundled snapshot lookup is allowed on the UI thread (zero disk/network I/O).
+    let ok_pure = QuarkKind::available_agents_from_registry(bundled.as_ref());
+    // Comments and string literals must not trigger: available_agents() load_cached_registry()
+    let _note = \"available_agents() load_cached_registry() fetch_and_cache_registry()\";
+    cx.background_executor().spawn(async move {
+        let _bg_avail = QuarkKind::available_agents();
+        let _bg_cached = loader::load_cached_registry();
+        let _bg_fetch = loader::fetch_and_cache_registry();
+    });
+#[cfg(test)]
+mod tests {
+    fn ok_test() {
+        let _ = QuarkKind::available_agents();
+        let _ = loader::load_cached_registry();
+    }
+}
diff --git a/crates/hadron-chamber/src/app/render/mod.rs b/crates/hadron-chamber/src/app/render/mod.rs
+++ b/crates/hadron-chamber/src/app/render/mod.rs
@@ -40,1 +40,2 @@ fn helper_pane()
+    let _ = QuarkKind::available_agents();
diff --git a/crates/hadron-chamber/src/app/widgets.rs b/crates/hadron-chamber/src/app/widgets.rs
+++ b/crates/hadron-chamber/src/app/widgets.rs
@@ -80,1 +80,2 @@ fn helper_widget()
+    let _ = loader::load_cached_registry();
diff --git a/crates/hadron-chamber/src/app/mod.rs b/crates/hadron-chamber/src/app/mod.rs
+++ b/crates/hadron-chamber/src/app/mod.rs
@@ -500,1 +500,6 @@ fn open_settings(&mut self, cx: &mut Context<Self>)
+    let bad_ui_method = QuarkKind::available_agents();
+    cx.background_executor().spawn(async move {
+        let _ok_bg = QuarkKind::available_agents();
+    });
";
    let ui_violations: Vec<InvariantViolation> = linter
        .lint_diff(diff)
        .into_iter()
        .filter(|v| v.rule_name == "UI Render-Thread I/O Guard")
        .collect();
    assert_eq!(
        ui_violations.len(),
        6,
        "expected 3 violations in settings/providers.rs + 1 in app/render/mod.rs + 1 in app/widgets.rs + 1 in app/mod.rs UI method, and 0 for available_agents_from_registry/background_executor/comments/tests, got: {ui_violations:?}"
    );
    assert_eq!(ui_violations[0].file_path, "crates/hadron-chamber/src/app/settings/providers.rs");
    assert!(ui_violations[0].snippet.contains("bad_avail"));
    assert_eq!(ui_violations[1].file_path, "crates/hadron-chamber/src/app/settings/providers.rs");
    assert!(ui_violations[1].snippet.contains("bad_cached"));
    assert_eq!(ui_violations[2].file_path, "crates/hadron-chamber/src/app/settings/providers.rs");
    assert!(ui_violations[2].snippet.contains("bad_fetch"));
    assert_eq!(ui_violations[3].file_path, "crates/hadron-chamber/src/app/render/mod.rs");
    assert_eq!(ui_violations[4].file_path, "crates/hadron-chamber/src/app/widgets.rs");
    assert_eq!(ui_violations[5].file_path, "crates/hadron-chamber/src/app/mod.rs");
    assert!(ui_violations[5].snippet.contains("bad_ui_method"));
}

#[test]
fn test_unbounded_stream_read_guard_blocks_unbounded_and_allows_take_chains() {
    let linter = InvariantLinter::new();
    let diff = "\
diff --git a/crates/hadron-gluon/src/example.rs b/crates/hadron-gluon/src/example.rs
+++ b/crates/hadron-gluon/src/example.rs
@@ -10,1 +10,36 @@ fn read_examples()
+    // Unbounded calls must be flagged:
+    let _ = file.read_to_end(&mut buf);
+    let _ = std::io::stdin().read_to_string(&mut payload);
+    let _ = std::io::stdin()
+        .read_to_string(&mut multiline_stdin);
+    let mut raw_stdin = std::io::stdin();
+    let _ = raw_stdin.read_to_string(&mut bound_var_stdin);
+    let _ = x.take(16); y.read_to_end(&mut second_stmt);
+    // Bounded calls, fs::read_to_string, comments, strings, and tests must pass:
+    let _ = file.take(MAX_BYTES as u64).read_to_end(&mut ok_inline);
+    let _ = file
+        .by_ref()
+        .take(MAX_BYTES as u64)
+        .read_to_end(&mut ok_multiline);
+    let mut limited = reader.take(MAX_BYTES as u64);
+    let _ = limited.read_to_end(&mut ok_var);
+    let _ = std::io::stdin().take(MAX_BYTES as u64).read_to_string(&mut ok_stdin);
+    let _ = std::fs::read_to_string(&path);
+    let _note = \"file.read_to_end(&mut buf) stdin().read_to_string(&mut s)\";
+    // Context-line .take( followed by added .read_to_end( must pass:
     ctx_file.take(1024)
+        .read_to_end(&mut ok_ctx_chain)?;
+#[cfg(test)]
+mod tests {
+    fn ok_in_test() {
+        let _ = file.read_to_end(&mut buf);
+        let _ = std::io::stdin().read_to_string(&mut s);
+    }
+}
";
    let violations: Vec<InvariantViolation> = linter
        .lint_diff(diff)
        .into_iter()
        .filter(|v| v.rule_name == "Unbounded Stream Read Guard")
        .collect();
    assert_eq!(
        violations.len(),
        5,
        "expected exactly 5 unbounded stream read violations, got: {violations:?}"
    );
    assert!(violations[0].snippet.contains("file.read_to_end(&mut buf)"));
    assert!(violations[1].snippet.contains("stdin().read_to_string(&mut payload)"));
    assert!(violations[2].snippet.contains("multiline_stdin"));
    assert!(violations[3].snippet.contains("bound_var_stdin"));
    assert!(violations[4].snippet.contains("second_stmt"));
}

#[test]
fn test_unbounded_stream_read_guard_rejects_option_take_and_handles_same_line_let() {
    let linter = InvariantLinter::new();
    let diff = "\
diff --git a/crates/hadron-gluon/src/adapter/runner.rs b/crates/hadron-gluon/src/adapter/runner.rs
+++ b/crates/hadron-gluon/src/adapter/runner.rs
@@ -400,1 +400,22 @@ fn stderr_examples()
+    // Zero-arg Option::take() must NOT satisfy the Read::take(limit) bound:
+    let _ = child.stderr.take().unwrap().read_to_end(&mut bypass_inline);
+    let _ = child.stderr.take(  ).unwrap().read_to_end(&mut bypass_ws);
+    let mut p = child.stderr.take().unwrap();
+    let _ = p.read_to_end(&mut bypass_var);
+    let mut p2 = child.stderr.take().unwrap(); p2.read_to_end(&mut bypass_same_line);
+    if let Some(mut p3) = child.stderr.take() { p3.read_to_end(&mut bypass_if_let); }
+    // Option::take() followed by an explicit Read::take(limit) MUST pass:
+    let _ = child.stderr.take().unwrap().take(MAX_BYTES as u64).read_to_end(&mut ok_double_take);
+    // Single-line bounded let + read_to_end MUST pass:
+    let mut r = f.take(MAX_BYTES as u64); r.read_to_end(&mut ok_same_line_var);
+    // Multi-line .take(\\n cap\\n) MUST pass:
+    let _ = f.take(
+        MAX_BYTES as u64,
+    ).read_to_end(&mut ok_multiline_take);
";
    let violations: Vec<InvariantViolation> = linter
        .lint_diff(diff)
        .into_iter()
        .filter(|v| v.rule_name == "Unbounded Stream Read Guard")
        .collect();
    assert_eq!(
        violations.len(),
        5,
        "expected all 5 Option::take() bypass patterns blocked and all 3 bounded patterns allowed, got: {violations:?}"
    );
    assert!(violations[0].snippet.contains("bypass_inline"));
    assert!(violations[1].snippet.contains("bypass_ws"));
    assert!(violations[2].snippet.contains("bypass_var"));
    assert!(violations[3].snippet.contains("bypass_same_line"));
    assert!(violations[4].snippet.contains("bypass_if_let"));
}

#[test]
fn test_unbounded_stream_read_guard_blocks_unbounded_read_line_and_allows_take_chains() {
    let linter = InvariantLinter::new();
    let diff = "\
diff --git a/crates/hadron-forge/src/lsp_example.rs b/crates/hadron-forge/src/lsp_example.rs
+++ b/crates/hadron-forge/src/lsp_example.rs
@@ -10,1 +10,30 @@ fn read_lines_examples()
+    // Unbounded .read_line( calls must be flagged:
+    let _ = reader.read_line(&mut raw_line)?;
+    let _ = std::io::stdin().read_line(&mut stdin_line)?;
+    let _ = child.stdout.take().unwrap().read_line(&mut opt_take_bypass)?;
+    let mut p = child.stdout.take().unwrap(); p.read_line(&mut opt_take_var)?;
+    let _ = x.take(16); y.read_line(&mut second_stmt_line)?;
+    // Bounded .read_line( calls, comments, strings, and tests must pass:
+    let _ = reader.take(MAX_BYTES as u64).read_line(&mut ok_inline)?;
+    let _ = reader
+        .take((MAX_BYTES as u64).saturating_add(1))
+        .read_line(&mut ok_multiline)
+        .await?;
+    let mut limited = reader.take(MAX_BYTES as u64);
+    let _ = limited.read_line(&mut ok_var)?;
+    let _note = \"reader.read_line(&mut s)\";
+    // Context-line .take( followed by added .read_line( must pass:
     ctx_reader.take(1024)
+        .read_line(&mut ok_ctx_line)?;
+#[cfg(test)]
+mod tests {
+    fn ok_in_test() {
+        let _ = reader.read_line(&mut test_line);
+    }
+}
";
    let violations: Vec<InvariantViolation> = linter
        .lint_diff(diff)
        .into_iter()
        .filter(|v| v.rule_name == "Unbounded Stream Read Guard")
        .collect();
    assert_eq!(
        violations.len(),
        5,
        "expected exactly 5 unbounded read_line violations, got: {violations:?}"
    );
    assert!(violations[0].snippet.contains("raw_line"));
    assert!(violations[1].snippet.contains("stdin_line"));
    assert!(violations[2].snippet.contains("opt_take_bypass"));
    assert!(violations[3].snippet.contains("opt_take_var"));
    assert!(violations[4].snippet.contains("second_stmt_line"));
}

#[test]
fn test_notify_waiters_guard_blocks_prod_and_allows_comments_strings_tests() {
    let linter = InvariantLinter::new();
    let diff = "\
diff --git a/crates/hadron-gluon/src/adapter/example.rs b/crates/hadron-gluon/src/adapter/example.rs
+++ b/crates/hadron-gluon/src/adapter/example.rs
@@ -1,1 +1,14 @@ fn cancel_example()
+    cancel.notify_waiters();
+    // cancel.notify_waiters() in comment is allowed
+    let _doc = \"cancel.notify_waiters()\";
+    cancel.notify_one();
+#[cfg(test)]
+mod tests {
+    fn ok_in_test() {
+        cancel.notify_waiters();
+    }
+}
";
    let violations: Vec<InvariantViolation> = linter
        .lint_diff(diff)
        .into_iter()
        .filter(|v| v.rule_name == "Tokio Notify::notify_waiters Guard")
        .collect();
    assert_eq!(violations.len(), 1, "got: {violations:?}");
    assert!(violations[0].snippet.contains("cancel.notify_waiters()"));
}

#[test]
fn test_raw_lockfile_create_new_guard_blocks_locks_outside_ssot_and_allows_workspace_files() {
    let linter = InvariantLinter::new();
    let diff = "\
diff --git a/crates/hadron-gluon/src/example.rs b/crates/hadron-gluon/src/example.rs
+++ b/crates/hadron-gluon/src/example.rs
@@ -1,1 +1,22 @@ fn lock_examples()
+    let _ = OpenOptions::new().write(true).create_new(true).open(&lock_path)?;
+    let _ = OpenOptions::new().write(true).create_new(true).open(dir.join(\"app.lock\"))?;
+    let p = dir.join(\"sidecar.lock\");
+    let _ = OpenOptions::new().write(true).create_new(true).open(&p)?;
+    let _ = OpenOptions::new()
+        .write(true)
+        .create_new(true)
+        .open(&lock_file)?;
+    // Non-lockfile creation must pass:
+    let _ = OpenOptions::new().write(true).create_new(true).open(&target)?;
+    let _ = OpenOptions::new()
+        .write(true)
+        .create_new(true)
+        .open(&dest_path)?;
+    let _ = OpenOptions::new().write(true).create_new(false).open(&lock_path)?;
+    // Comment and string must pass:
+    // OpenOptions::new().create_new(true).open(&lock_path)
+    let _doc = \"OpenOptions::new().create_new(true).open(&lock_path)\";
+#[cfg(test)]
+mod tests {
+    fn ok_in_test() {
+        let _ = OpenOptions::new().write(true).create_new(true).open(&lock_path);
+    }
+}
diff --git a/crates/hadron-lattice/src/locks.rs b/crates/hadron-lattice/src/locks.rs
+++ b/crates/hadron-lattice/src/locks.rs
@@ -50,1 +50,4 @@ fn acquire()
+    let _ = OpenOptions::new().write(true).create_new(true).open(&lock_path)?;
diff --git a/crates/hadron-chamber/src/sys.rs b/crates/hadron-chamber/src/sys.rs
+++ b/crates/hadron-chamber/src/sys.rs
@@ -605,1 +605,8 @@ fn create_workspace_file()
+    std::fs::OpenOptions::new()
+        .write(true)
+        .create_new(true)
+        .open(&target)?;
";
    let violations: Vec<InvariantViolation> = linter
        .lint_diff(diff)
        .into_iter()
        .filter(|v| v.rule_name == "Raw Lockfile create_new Guard")
        .collect();
    assert_eq!(
        violations.len(),
        4,
        "expected exactly 4 lockfile create_new violations, got: {violations:?}"
    );
    assert!(violations[0].snippet.contains("&lock_path"));
    assert!(violations[1].snippet.contains("app.lock"));
    assert!(violations[2].snippet.contains("&p"));
    assert!(violations[3].snippet.contains("&lock_file"));
}

#[test]
fn test_raw_lockfile_create_new_guard_handles_semicolon_inside_string_and_char_literals() {
    let linter = InvariantLinter::new();
    let diff = "\
diff --git a/crates/hadron-gluon/src/example.rs b/crates/hadron-gluon/src/example.rs
+++ b/crates/hadron-gluon/src/example.rs
@@ -1,1 +1,6 @@ fn lock_with_semicolon_literal()
+    let msg = \"a;b\"; let _ = OpenOptions::new().create_new(true).open(dir.join(\"x.lock\"))?;
+    let sep = ';'; let _ = OpenOptions::new().create_new(true).open(dir.join(\"y.lock\"))?;
+    let raw = r#\"c;d\"#; let _ = OpenOptions::new().create_new(true).open(&target)?;
+    let _fake = \"a;b;OpenOptions::new().create_new(true).open(\\\"z.lock\\\")\";
";
    let violations: Vec<InvariantViolation> = linter
        .lint_diff(diff)
        .into_iter()
        .filter(|v| v.rule_name == "Raw Lockfile create_new Guard")
        .collect();
    assert_eq!(
        violations.len(),
        2,
        "semicolons inside string/char literals must not misalign lockfile checks, got: {violations:?}"
    );
    assert!(violations[0].snippet.contains("x.lock"));
    assert!(violations[1].snippet.contains("y.lock"));
}

#[test]
fn test_bounded_http_client_guard_blocks_unbounded_reqwest_and_allows_builders_tests_waivers() {
    let linter = InvariantLinter::new();
    let diff = "\
diff --git a/crates/hadron-gluon/src/adapter/example.rs b/crates/hadron-gluon/src/adapter/example.rs
+++ b/crates/hadron-gluon/src/adapter/example.rs
@@ -1,1 +1,24 @@ fn http_examples()
+    let bad_async = reqwest::Client::new();
+    let bad_default = reqwest::Client::default();
+    let bad_blocking = reqwest::blocking::Client::new();
+    let bad_blocking_default = reqwest::blocking::Client::default();
+    let _bad_get = reqwest::get(\"https://example.test\").await?;
+    let _bad_bget = reqwest::blocking::get(\"https://example.test\")?;
+    let ok_suffix = my_reqwest::get(\"https://example.test\");
+    let ok_builder = reqwest::Client::builder().connect_timeout(d).read_timeout(d).build()?;
+    let ok_blocking = reqwest::blocking::Client::builder().timeout(d).build()?;
+    // reqwest::Client::new() in comment is allowed
+    let _doc = \"reqwest::Client::new()\";
+    let waived = reqwest::Client::new(); // hadron-allow(bounded-http-client-guard): deliberate
+#[cfg(test)]
+mod tests {
+    fn ok_in_test() {
+        let _c = reqwest::Client::new();
+    }
+}
";
    let violations: Vec<InvariantViolation> = linter
        .lint_diff(diff)
        .into_iter()
        .filter(|v| v.rule_name == "Bounded Http Client Guard")
        .collect();
    assert_eq!(violations.len(), 6, "got: {violations:?}");
    assert!(violations[0].snippet.contains("bad_async"));
    assert!(violations[1].snippet.contains("bad_default"));
    assert!(violations[2].snippet.contains("bad_blocking"));
    assert!(violations[3].snippet.contains("bad_blocking_default"));
    assert!(violations[4].snippet.contains("_bad_get"));
    assert!(violations[5].snippet.contains("_bad_bget"));
}

#[test]
fn test_backend_unbounded_subprocess_guard_allows_tokio_timeout_child_wait() {
    let linter = InvariantLinter::new();
    let diff = "\
diff --git a/crates/hadron-gluon/src/adapter/runner.rs b/crates/hadron-gluon/src/adapter/runner.rs
+++ b/crates/hadron-gluon/src/adapter/runner.rs
@@ -220,1 +220,12 @@ async fn wait_example()
+    let ok_direct = tokio::time::timeout(d, child.wait()).await;
+    let ok_async_block = tokio::time::timeout(d, async { child.wait().await }).await;
+    let bad_sync = child.wait()?;
+    let bad_sibling = tokio::time::timeout(d, fut).await; child.wait()?;
+    let bad_unawaited_block = tokio::time::timeout(d, async { child.wait() }).await;
+    let bad_missing_await = tokio::time::timeout(d, child.wait());
";
    let violations: Vec<InvariantViolation> = linter
        .lint_diff(diff)
        .into_iter()
        .filter(|v| v.rule_name == "Backend Unbounded Subprocess Guard")
        .collect();
    assert_eq!(violations.len(), 4, "got: {violations:?}");
    assert!(violations[0].snippet.contains("bad_sync"));
    assert!(violations[1].snippet.contains("bad_sibling"));
    assert!(violations[2].snippet.contains("bad_unawaited_block"));
    assert!(violations[3].snippet.contains("bad_missing_await"));
}

#[test]
fn test_bounded_file_read_guard_blocks_raw_fs_reads_and_respects_exemptions() {
    let linter = InvariantLinter::new();
    let diff = "\
diff --git a/crates/hadron-gluon/src/example.rs b/crates/hadron-gluon/src/example.rs
+++ b/crates/hadron-gluon/src/example.rs
@@ -1,1 +1,32 @@ async fn read_examples()
+    let bad_std_str = std::fs::read_to_string(&p)?;
+    let bad_fs_str = fs::read_to_string(&p)?;
+    let bad_std_bytes = std::fs::read(&p)?;
+    let bad_fs_bytes = fs::read(&p)?;
+    let bad_tokio_str = tokio::fs::read_to_string(&p).await?;
+    let bad_tokio_bytes = tokio::fs::read(&p).await?;
+    let bad_proc_traversal = std::fs::read_to_string(\"/proc/../etc/passwd\")?;
+    let bad_sibling = std::fs::read_to_string(\"/proc/self/comm\"); let _ = fs::read_to_string(&p);
+    let ok_my_fs = my_fs::read(&p)?;
+    let ok_vfs = vfs::read_to_string(&p)?;
+    let ok_bounded_str = read_bounded_utf8(&p, 8 * 1024 * 1024)?;
+    let ok_bounded_bytes = read_bounded_bytes(&p, 8 * 1024 * 1024)?;
+    let ok_proc = std::fs::read_to_string(\"/proc/sys/kernel/osrelease\");
+    let ok_sec_audit = if trimmed.contains(\"std::fs::read(\") { true } else { false };
+    // std::fs::read_to_string(&p) in comment is allowed
+    let _doc = \"std::fs::read_to_string(&p) and tokio::fs::read(&p)\";
+    let waived = std::fs::read_to_string(&p)?; // hadron-allow(bounded-file-read-guard): deliberate
+#[cfg(test)]
+mod tests {
+    fn ok_in_test() {
+        let _s = std::fs::read_to_string(\"fixture.txt\");
+        let _b = fs::read(\"fixture.bin\");
+        let _t = tokio::fs::read_to_string(\"fixture.txt\");
+    }
+}
";
    let violations: Vec<InvariantViolation> = linter
        .lint_diff(diff)
        .into_iter()
        .filter(|v| v.rule_name == BOUNDED_FILE_READ_RULE)
        .collect();
    assert_eq!(violations.len(), 8, "got: {violations:?}");
    assert!(violations[0].snippet.contains("bad_std_str"));
    assert!(violations[1].snippet.contains("bad_fs_str"));
    assert!(violations[2].snippet.contains("bad_std_bytes"));
    assert!(violations[3].snippet.contains("bad_fs_bytes"));
    assert!(violations[4].snippet.contains("bad_tokio_str"));
    assert!(violations[5].snippet.contains("bad_tokio_bytes"));
    assert!(violations[6].snippet.contains("bad_proc_traversal"));
    assert!(violations[7].snippet.contains("bad_sibling"));
}

fn assert_zero_rule_violations_across_workspace(rule_name: &str) {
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

    let workspace_root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let crates_dir = workspace_root.join("crates");
    let mut rs_files = Vec::new();
    collect_rs_files(&crates_dir, &mut rs_files);
    rs_files.sort();

    let linter = InvariantLinter::new();
    let mut files_checked = 0usize;
    let mut unexpected = Vec::new();

    for path in rs_files {
        let Ok(rel_path) = path.strip_prefix(&workspace_root) else {
            continue;
        };
        let rel = rel_path.to_string_lossy().replace('\\', "/");
        if is_test_or_build_path(&rel) {
            continue;
        }
        let content = std::fs::read_to_string(&path).expect("read workspace .rs file");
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
            .filter(|v| v.rule_name == rule_name)
            .collect();
        files_checked += 1;
        unexpected.extend(found);
    }

    assert!(files_checked > 50, "expected to scan workspace production .rs files, checked {files_checked}");
    assert!(
        unexpected.is_empty(),
        "expected zero {rule_name} violations across workspace production files, got: {unexpected:#?}"
    );
}

#[test]
fn test_bounded_file_read_guard_zero_false_positives_across_workspace() {
    assert_zero_rule_violations_across_workspace(BOUNDED_FILE_READ_RULE);
}

#[test]
fn test_ssot_atomic_write_guard_blocks_raw_fs_writes_and_respects_exemptions() {
    let linter = InvariantLinter::new();
    let diff = "\
diff --git a/crates/hadron-lattice/src/json_store.rs b/crates/hadron-lattice/src/json_store.rs
+++ b/crates/hadron-lattice/src/json_store.rs
@@ -140,1 +140,5 @@ pub fn write_bytes_atomic(path: &Path, bytes: &[u8])
+    std::fs::write(&tmp, bytes)?;
+    fs::write(&tmp, bytes)?;
+    tokio::fs::write(&tmp, bytes).await?;
diff --git a/crates/hadron-gluon/src/write_example.rs b/crates/hadron-gluon/src/write_example.rs
+++ b/crates/hadron-gluon/src/write_example.rs
@@ -1,1 +1,22 @@ async fn write_examples()
+    let bad_std = std::fs::write(&p, b\"x\")?;
+    let bad_fs = fs::write(&p, b\"x\")?;
+    let bad_tokio = tokio::fs::write(&p, b\"x\").await?;
+    let ok_my_fs = my_fs::write(&p, b\"x\")?;
+    let ok_vfs = vfs::write(&p, b\"x\")?;
+    let ok_inline_comment = do_work(); // std::fs::write(&p, b\"x\")
+    // fs::write(&p, b\"x\") in comment line is allowed
+    let _doc = \"std::fs::write(&p, b) and tokio::fs::write(&p, b)\";
+    let waived = std::fs::write(&p, b\"x\")?; // hadron-allow(ssot-atomic-write-guard): deliberate
+    let tmp = p.with_extension(\"md.tmp\");
+    let bad_rename = std::fs::rename(&tmp, &p)?;
+#[cfg(test)]
+mod tests {
+    fn ok_in_test() {
+        std::fs::write(\"fixture.txt\", b\"x\").unwrap();
+        fs::write(\"fixture.bin\", b\"x\").unwrap();
+        let _ = tokio::fs::write(\"fixture.txt\", b\"x\");
+    }
+}
";
    let violations: Vec<InvariantViolation> = linter
        .lint_diff(diff)
        .into_iter()
        .filter(|v| v.rule_name == SSOT_ATOMIC_WRITE_RULE)
        .collect();
    assert_eq!(violations.len(), 4, "got: {violations:?}");
    assert!(violations[0].snippet.contains("bad_std"));
    assert!(violations[1].snippet.contains("bad_fs"));
    assert!(violations[2].snippet.contains("bad_tokio"));
    assert!(violations[3].snippet.contains("bad_rename"));
}

#[test]
fn test_ssot_atomic_write_guard_zero_false_positives_across_workspace() {
    assert_zero_rule_violations_across_workspace(SSOT_ATOMIC_WRITE_RULE);
}

#[test]
fn test_unbounded_stream_read_guard_blocks_next_line_bufreader_lines_and_async_wait_output() {
    let linter = InvariantLinter::new();
    let diff = "\
diff --git a/crates/hadron-gluon/src/stream_example.rs b/crates/hadron-gluon/src/stream_example.rs
+++ b/crates/hadron-gluon/src/stream_example.rs
@@ -1,1 +1,46 @@ async fn stream_examples()
+    let _ = raw_lines.next_line().await;
+    let _ = BufReader::new(pipe).lines();
+    let _ = tokio::io::BufReader::new(pipe)
+        .lines();
+    let _ = BufReader::with_capacity(4096, pipe).lines();
+    let mut br = BufReader::new(pipe);
+    let _ = br.lines();
+    let _ = child.wait_with_output().await?;
+    let _ = child
+        .wait_with_output()
+        .await;
+    // Allowed: str::lines(), bounded BufReader/take, non-BufReader ctor, comments, strings, waivers, tests
+    let s = \"a\\nb\\nc\";
+    let _ = s.lines().count();
+    let _ = MyBufReader::new(pipe).lines();
+    let _ = BufReader::new(pipe.take(MAX_BYTES)).lines();
+    let mut bounded_br = BufReader::new(pipe.take(MAX_BYTES));
+    let _ = bounded_br.lines();
+    let mut capped = BufReader::new(pipe);
+    let _ = capped.take(MAX_BYTES).lines();
+    let mut shadowed = BufReader::new(pipe);
+    let shadowed = String::from(\"x\\ny\");
+    let _ = shadowed.lines();
+    let _ = child.wait_with_output();
+    let _ = child.wait_with_output().await_other();
+    // raw_lines.next_line().await BufReader::new(pipe).lines() child.wait_with_output().await
+    let _doc = \"raw_lines.next_line().await BufReader::new(pipe).lines() child.wait_with_output().await\";
+    let _ = waived.next_line().await; // hadron-allow(unbounded-stream-read-guard): bounded upstream
+    let _ = BufReader::new(waived_pipe).lines(); // hadron-allow(unbounded-stream-read-guard): bounded upstream
+    let _ = waived_child.wait_with_output().await; // hadron-allow(unbounded-stream-read-guard): bounded upstream
+    let _ = BufReader::new(opt.take()).lines();
+#[cfg(test)]
+mod tests {
+    async fn ok_in_test() {
+        let _ = raw_lines.next_line().await;
+        let _ = BufReader::new(pipe).lines();
+        let _ = child.wait_with_output().await;
+    }
+}
";
    let violations: Vec<InvariantViolation> = linter
        .lint_diff(diff)
        .into_iter()
        .filter(|v| v.rule_name == UNBOUNDED_STREAM_READ_RULE)
        .collect();
    assert_eq!(
        violations.len(),
        8,
        "expected 8 unbounded stream read violations, got: {violations:?}"
    );
    assert!(violations[0].snippet.contains("raw_lines.next_line()"));
    assert!(violations[1].snippet.contains("BufReader::new(pipe).lines()"));
    assert!(violations[2].snippet.contains(".lines()"));
    assert!(violations[3].snippet.contains("BufReader::with_capacity"));
    assert!(violations[4].snippet.contains("br.lines()"));
    assert!(violations[5].snippet.contains("child.wait_with_output().await?"));
    assert!(violations[6].snippet.contains(".await;"));
    assert!(violations[7].snippet.contains("opt.take()"));
}

#[test]
fn test_unbounded_stream_read_guard_zero_false_positives_across_workspace() {
    assert_zero_rule_violations_across_workspace(UNBOUNDED_STREAM_READ_RULE);
}

#[test]
fn test_unbounded_stream_read_guard_clears_wait_chain_on_comma_lines_and_respects_bounded_stdin_var() {
    let linter = InvariantLinter::new();
    let diff = "\
diff --git a/crates/hadron-gluon/src/comma_and_stdin.rs b/crates/hadron-gluon/src/comma_and_stdin.rs
+++ b/crates/hadron-gluon/src/comma_and_stdin.rs
@@ -1,1 +1,29 @@ async fn cases()
+    let _ = match kind {
+        A => child.wait_with_output().await,
+        B => sibling_fut.await,
+    };
+    let _ = match kind {
+        A => child
+            .wait_with_output()
+            .await,
+        B => sibling_after_multiline.await,
+    };
+    let _ = (
+        first_child.wait_with_output().await,
+        second_sibling.await,
+    );
+    let _ = (
+        done_child.wait_with_output().await, pending_child.wait_with_output()
+            .await,
+        after_pair.await,
+    );
+    let mut limited = std::io::stdin().take(MAX_BYTES);
+    limited.read_to_string(&mut buf)?;
+    let _ = (
+        std::io::stdin(),
+        limited.read_to_string(&mut buf),
+    );
+    let _ = (
+        std::io::stdin(),
+        raw_stdin.read_to_string(&mut buf),
+    );
";
    let violations: Vec<InvariantViolation> = linter
        .lint_diff(diff)
        .into_iter()
        .filter(|v| v.rule_name == UNBOUNDED_STREAM_READ_RULE)
        .collect();
    assert_eq!(
        violations.len(),
        6,
        "expected only the 5 wait_with_output awaits and 1 unbounded stdin chain read, got: {violations:?}"
    );
    assert!(violations[0].snippet.contains("child.wait_with_output().await,"));
    assert!(violations[1].snippet.contains(".await,"));
    assert!(violations[2].snippet.contains("first_child.wait_with_output().await,"));
    assert!(violations[3].snippet.contains("done_child.wait_with_output().await,"));
    assert!(violations[4].snippet.contains(".await,"));
    assert!(violations[5].snippet.contains("raw_stdin.read_to_string(&mut buf)"));

    // Context line `.wait_with_output().await,` must not taint a newly added sibling `.await,`.
    let context_diff = "\
diff --git a/crates/hadron-gluon/src/context_comma.rs b/crates/hadron-gluon/src/context_comma.rs
+++ b/crates/hadron-gluon/src/context_comma.rs
@@ -1,3 +1,4 @@ async fn ctx_case()
     let _ = match kind {
         A => child.wait_with_output().await,
+        B => new_sibling.await,
     };
";
    let ctx_violations: Vec<InvariantViolation> = linter
        .lint_diff(context_diff)
        .into_iter()
        .filter(|v| v.rule_name == UNBOUNDED_STREAM_READ_RULE)
        .collect();
    assert!(
        ctx_violations.is_empty(),
        "context wait_with_output().await, must not flag added sibling .await: {ctx_violations:?}"
    );
}

#[test]
fn test_forge_root_jail_guard_blocks_unjailed_root_joins_and_respects_exemptions() {
    let linter = InvariantLinter::new();
    let diff = "\
diff --git a/crates/hadron-forge/src/file.rs b/crates/hadron-forge/src/file.rs
+++ b/crates/hadron-forge/src/file.rs
@@ -188,1 +188,2 @@ fn resolve()
+    let full_path = root.path().join(rel_path);
diff --git a/crates/hadron-forge/src/spec_compiler.rs b/crates/hadron-forge/src/spec_compiler.rs
+++ b/crates/hadron-forge/src/spec_compiler.rs
@@ -355,1 +355,20 @@ pub fn compile_spec_and_plan()
+    let bad_root = root.path().join(&spec_rel);
+    let bad_self_path = self.root.path().join(&plan_rel);
+    let bad_self = self.root.join(&plan_rel);
+    let bad_chained = self.root.path().join(\".hadron\").join(\"screenshots\").join(name);
+    let ok_getter = self.root.path().join(\".hadron\").join(\"screenshots\");
+    let ok_cargo = root.path().join(\"Cargo.toml\").is_file();
+    let ok_markers = markers.iter().any(|m| root.path().join(m).is_file());
+    let ok_other = dir.path().join(rel);
+    // root.path().join(rel) in comment is ignored
+    let _msg = \"never call root.path().join(rel)\";
+    let waived = root.path().join(rel); // hadron-allow(forge-root-jail-guard): intentional
+#[cfg(test)]
+mod tests {
+    fn ok_in_test() {
+        let _ = root.path().join(\"fixture.md\");
+        let _ = self.root.join(\"fixture.md\");
+    }
+}
";
    let violations: Vec<InvariantViolation> = linter
        .lint_diff(diff)
        .into_iter()
        .filter(|v| v.rule_name == FORGE_ROOT_JAIL_RULE)
        .collect();
    assert_eq!(
        violations.len(),
        4,
        "expected 4 Forge Root Jail Guard violations, got: {violations:?}"
    );
    assert!(violations[0].snippet.contains("bad_root"));
    assert!(violations[1].snippet.contains("bad_self_path"));
    assert!(violations[2].snippet.contains("bad_self"));
    assert!(violations[3].snippet.contains("bad_chained"));
}

#[test]
fn test_forge_root_jail_guard_zero_false_positives_across_workspace() {
    assert_zero_rule_violations_across_workspace(FORGE_ROOT_JAIL_RULE);
}
