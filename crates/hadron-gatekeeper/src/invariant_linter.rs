use regex::Regex;

#[derive(Debug, Clone)]
pub struct InvariantViolation {
    pub rule_name: String,
    pub file_path: String,
    pub line_number: usize,
    pub snippet: String,
}

pub struct InvariantLinter {
    rules: Vec<(String, Regex)>,
}

fn is_test_or_build_path(path: &str) -> bool {
    path.contains("/tests/")
        || path.starts_with("tests/")
        || path.ends_with("/tests.rs")
        || path == "tests.rs"
        || path.ends_with("_tests.rs")
        || path.contains("/benches/")
        || path.starts_with("benches/")
        || path.contains("/examples/")
        || path.ends_with("/build.rs")
        || path == "build.rs"
}

fn is_comment_or_string_line(trimmed: &str) -> bool {
    trimmed.starts_with("//")
        || trimmed.starts_with("/*")
        || trimmed.starts_with('*')
        || trimmed.starts_with('"')
}

fn is_wsl_command_exempt_path(path: &str) -> bool {
    path.ends_with("/wsl.rs")
        || path == "wsl.rs"
        || path.ends_with("crates/hadron-forge/src/nucleus.rs")
        || path.ends_with("crates/hadron-gatekeeper/src/invariant_linter.rs")
}

fn is_hadron_workspace_path(path: &str) -> bool {
    path == ".hadron"
        || path.starts_with(".hadron/")
        || path.contains("/.hadron/")
        || path.ends_with("/.hadron")
}

fn is_chamber_ui_path(path: &str) -> bool {
    path.ends_with(".rs")
        && (path.contains("crates/hadron-chamber/src/app/render/")
            || path.contains("crates/hadron-chamber/src/app/settings/")
            || path.ends_with("crates/hadron-chamber/src/app/widgets.rs")
            || path.ends_with("crates/hadron-chamber/src/app/mod.rs"))
}

fn count_code_braces(line: &str) -> (usize, usize) {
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
            '"' => in_string = true,
            '\'' => {
                // Skip `'{'` / `'}'` char literals without misclassifying `'a` lifetimes.
                if let Some(&next) = chars.peek() {
                    if next == '{' || next == '}' {
                        let mut lookahead = chars.clone();
                        let _ = lookahead.next();
                        if lookahead.peek() == Some(&'\'') {
                            let _ = chars.next();
                            let _ = chars.next();
                            continue;
                        }
                    }
                }
            }
            '{' => opens += 1,
            '}' => closes += 1,
            _ => {}
        }
    }
    (opens, closes)
}

fn hunk_context_after_at(line: &str) -> &str {
    // Unified diff hunk header: `@@ -a,b +c,d @@ optional context`
    line.strip_prefix("@@ ")
        .and_then(|rest| rest.split_once("@@"))
        .map(|(_, ctx)| ctx.trim())
        .unwrap_or("")
}

fn is_ui_render_signature(text: &str) -> bool {
    text.contains("fn render")
        || text.contains("&mut Window")
        || text.contains("Context<Self>")
}

fn has_raw_git_or_gh_command(trimmed: &str) -> bool {
    const RAW_GIT: &str = concat!("Command::new(\"", "git", "\")");
    const RAW_GH: &str = concat!("Command::new(\"", "gh", "\")");
    trimmed.contains(RAW_GIT) || trimmed.contains(RAW_GH)
}

fn has_raw_command_new(trimmed: &str) -> bool {
    const CMD_NEW: &str = concat!("Command::", "new(");
    trimmed.contains(CMD_NEW)
}

impl InvariantLinter {
    pub fn new() -> Self {
        Self { rules: Vec::new() }
    }

    pub fn add_forbidden_pattern(&mut self, rule_name: &str, pattern: &str) {
        if let Ok(re) = Regex::new(pattern) {
            self.rules.push((rule_name.to_string(), re));
        }
    }

    pub fn lint_diff(&self, diff: &str) -> Vec<InvariantViolation> {
        let mut violations = Vec::new();
        let mut current_file = String::from("unknown");
        let mut current_line = 0;
        let mut in_cfg_test = false;
        let mut cfg_test_pending = false;
        let mut cfg_test_brace_depth: usize = 0;
        let mut cfg_test_saw_open_brace = false;
        let mut in_ui_render_fn = false;
        let mut in_background_exec = false;

        for line in diff.lines() {
            if let Some(raw_path) = line.strip_prefix("+++ b/").or_else(|| line.strip_prefix("+++ ")) {
                current_file = raw_path.trim().to_string();
                current_line = 0;
                in_cfg_test = false;
                cfg_test_pending = false;
                cfg_test_brace_depth = 0;
                cfg_test_saw_open_brace = false;
                in_ui_render_fn = false;
                in_background_exec = false;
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
                if let Some(plus_idx) = line.find('+') {
                    let num_part = &line[plus_idx + 1..];
                    let num_str = num_part.split([',', ' ']).next().unwrap_or("0");
                    current_line = num_str.parse::<usize>().unwrap_or(0);
                }
                let ctx = hunk_context_after_at(line);
                if ctx.contains("mod tests") || ctx.contains("fn test_") {
                    in_cfg_test = true;
                    cfg_test_brace_depth = 1;
                    cfg_test_saw_open_brace = true;
                } else {
                    in_cfg_test = false;
                    cfg_test_brace_depth = 0;
                    cfg_test_saw_open_brace = false;
                }
                in_ui_render_fn = is_ui_render_signature(ctx);
                in_background_exec = ctx.contains("background_executor");
                cfg_test_pending = false;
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
            let mut brace_scan_text = code_line;
            if let Some(after_cfg) = trimmed.strip_prefix("#[cfg(test)]") {
                in_cfg_test = true;
                cfg_test_pending = true;
                cfg_test_brace_depth = 0;
                cfg_test_saw_open_brace = false;
                let rest = after_cfg.trim();
                if rest.is_empty() {
                    continue;
                }
                brace_scan_text = rest;
            }

            // Track UI render function vs background_executor context inside Chamber UI files.
            if !is_comment_or_string_line(trimmed) {
                if is_ui_render_signature(trimmed) {
                    in_ui_render_fn = true;
                    in_background_exec = false;
                } else if trimmed.starts_with("fn ")
                    || trimmed.starts_with("pub fn ")
                    || trimmed.starts_with("pub(crate) fn ")
                    || trimmed.starts_with("pub(super) fn ")
                {
                    in_ui_render_fn = false;
                    in_background_exec = false;
                }
                if trimmed.contains("background_executor") {
                    in_background_exec = true;
                }
            }

            if is_added {
                let is_prod_rs = current_file.ends_with(".rs")
                    && !is_test_or_build_path(&current_file)
                    && !in_cfg_test;

                // 1. Ban Allow Dead Code: Only in Rust production source files (.rs, not in tests/, benches/, or examples/)
                if is_prod_rs {
                    // Must be an actual Rust attribute, not a comment, docstring, or string literal
                    if (trimmed.starts_with("#[allow(") || trimmed.starts_with("#![allow("))
                        && trimmed.contains("dead_code")
                    {
                        violations.push(InvariantViolation {
                            rule_name: "Ban Allow Dead Code".to_string(),
                            file_path: current_file.clone(),
                            line_number: current_line,
                            snippet: trimmed.to_string(),
                        });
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
                        violations.push(InvariantViolation {
                            rule_name: "One Font Family".to_string(),
                            file_path: current_file.clone(),
                            line_number: current_line,
                            snippet: trimmed.to_string(),
                        });
                    }
                }

                // 3. WSL-Wrapped Git/GH (`always.md`): production git/gh calls must route via
                // `hadron_lattice::wsl::git_command` / `wsl_aware_command` so WSL UNC repos work on Windows.
                if is_prod_rs
                    && !is_wsl_command_exempt_path(&current_file)
                    && !is_comment_or_string_line(trimmed)
                    && has_raw_git_or_gh_command(trimmed)
                {
                    violations.push(InvariantViolation {
                        rule_name: "WSL-Wrapped Git/GH".to_string(),
                        file_path: current_file.clone(),
                        line_number: current_line,
                        snippet: trimmed.to_string(),
                    });
                }

                // 4. UI Render-Thread I/O Guard (`always.md`): Chamber UI paths (`app/render/`,
                // `app/settings/`, `app/widgets.rs`, `app/mod.rs`) must never spawn subprocesses
                // and must not perform synchronous `std::fs::` inside UI render methods.
                if is_prod_rs
                    && is_chamber_ui_path(&current_file)
                    && !is_comment_or_string_line(trimmed)
                    && (has_raw_command_new(trimmed)
                        || (in_ui_render_fn && !in_background_exec && trimmed.contains("std::fs::")))
                {
                    violations.push(InvariantViolation {
                        rule_name: "UI Render-Thread I/O Guard".to_string(),
                        file_path: current_file.clone(),
                        line_number: current_line,
                        snippet: trimmed.to_string(),
                    });
                }

                // 5. Any additional custom regex rules registered in self.rules
                for (name, re) in &self.rules {
                    if name == "Ban Allow Dead Code" || name == "One Font Family" {
                        continue;
                    }
                    if re.is_match(trimmed) {
                        violations.push(InvariantViolation {
                            rule_name: name.clone(),
                            file_path: current_file.clone(),
                            line_number: current_line,
                            snippet: trimmed.to_string(),
                        });
                    }
                }
            }

            if in_cfg_test {
                let scan_trimmed = brace_scan_text.trim();
                let (opens, closes) = count_code_braces(brace_scan_text);
                if opens > 0 {
                    cfg_test_saw_open_brace = true;
                    cfg_test_pending = false;
                }
                cfg_test_brace_depth = cfg_test_brace_depth
                    .saturating_add(opens)
                    .saturating_sub(closes);

                if cfg_test_saw_open_brace && cfg_test_brace_depth == 0 {
                    in_cfg_test = false;
                    cfg_test_pending = false;
                    cfg_test_saw_open_brace = false;
                } else if cfg_test_pending
                    && !scan_trimmed.is_empty()
                    && !scan_trimmed.starts_with("#[")
                    && !is_comment_or_string_line(scan_trimmed)
                    && scan_trimmed.ends_with(';')
                {
                    in_cfg_test = false;
                    cfg_test_pending = false;
                }
            }
        }

        violations
    }

    pub fn lint_file(&self, path: &str, content: &str) -> Vec<InvariantViolation> {
        // If content looks like a unified diff, parse as diff
        if content.starts_with("diff --git") || content.contains("\n+++ b/") {
            return self.lint_diff(content);
        }

        let mut violations = Vec::new();
        for (idx, line) in content.lines().enumerate() {
            let trimmed = line.trim();

            if path.ends_with(".rs") && !path.contains("tests/") && !path.contains("benches/") {
                if (trimmed.starts_with("#[allow(") || trimmed.starts_with("#![allow("))
                    && trimmed.contains("dead_code")
                {
                    violations.push(InvariantViolation {
                        rule_name: "Ban Allow Dead Code".to_string(),
                        file_path: path.to_string(),
                        line_number: idx + 1,
                        snippet: trimmed.to_string(),
                    });
                }
            }

            for (name, re) in &self.rules {
                if name == "Ban Allow Dead Code" {
                    continue;
                }
                if re.is_match(line) {
                    violations.push(InvariantViolation {
                        rule_name: name.clone(),
                        file_path: path.to_string(),
                        line_number: idx + 1,
                        snippet: trimmed.to_string(),
                    });
                }
            }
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
             @@ -10,1 +10,6 @@ fn render_skills(&mut self, window: &mut Window, cx: &mut Context<Self>)\n\
             +    let _ = std::fs::read_dir(\"skills\");\n\
             +    cx.background_executor().spawn(async move {{\n\
             +        let _ = std::fs::read_dir(\"ok_bg\");\n\
             +    }});\n\
             +fn pure_bg_helper() {{\n\
             +    let _ = std::fs::read_to_string(\"ok_non_render\");\n\
             +}}\n\
             diff --git a/crates/hadron-chamber/src/app/widgets.rs b/crates/hadron-chamber/src/app/widgets.rs\n\
             +++ b/crates/hadron-chamber/src/app/widgets.rs\n\
             @@ -20,1 +20,2 @@ fn helper()\n\
             +    let _ = {cmd_new};\n\
             diff --git a/crates/hadron-chamber/src/app/mod.rs b/crates/hadron-chamber/src/app/mod.rs\n\
             +++ b/crates/hadron-chamber/src/app/mod.rs\n\
             @@ -30,1 +30,2 @@ fn render(&mut self, window: &mut Window, cx: &mut Context<Self>)\n\
             +    let _ = std::fs::write(\"bad\", b\"x\");\n"
        );
        let violations = linter.lint_diff(&diff);
        assert_eq!(violations.len(), 3, "expected 3 UI I/O violations, got: {violations:?}");
        assert!(violations.iter().all(|v| v.rule_name == "UI Render-Thread I/O Guard"));
        assert_eq!(violations[0].file_path, "crates/hadron-chamber/src/app/settings/identity.rs");
        assert_eq!(violations[1].file_path, "crates/hadron-chamber/src/app/widgets.rs");
        assert_eq!(violations[2].file_path, "crates/hadron-chamber/src/app/mod.rs");
    }
}
