use super::*;

/// Parse an in-memory `FileDiff` into `gpui_component::diff::DiffFile` entries for the
/// virtualized native diff viewer, returning a descriptive reason when fallback rendering
/// is required (binary/metadata-only or unparseable hunks).
pub(super) fn parse_file_diff_for_native_viewer(
    file: &crate::vcs::FileDiff,
) -> Result<Vec<DiffFile>, String> {
    if file.hunks.is_empty() {
        return Err("No textual hunks (binary or metadata-only change).".to_string());
    }
    let patch = Chamber::format_file_diff_patch(file);
    let parsed = DiffFile::parse(&patch)
        .or_else(|_| DiffFile::parse_with(&patch, DiffParseOptions::new().truncated_hunks(true)))
        .map_err(|err| err.to_string())?;
    if parsed.is_empty() {
        return Err("No renderable diff files parsed.".to_string());
    }
    Ok(parsed)
}

pub(super) fn diff_viewport_height_px(file: &crate::vcs::FileDiff) -> f32 {
    let estimated_rows: usize = file
        .hunks
        .iter()
        .map(|h| h.lines.len().saturating_add(2))
        .sum::<usize>()
        .saturating_add(2);
    ((estimated_rows as f32) * 22.0 + 28.0).clamp(140.0, 420.0)
}

fn hash_diff_patch(patch: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    patch.hash(&mut hasher);
    hasher.finish()
}

/// Parse `(old_start, new_start)` line numbers from a unified diff hunk header
/// (`@@ -old_start[,old_count] +new_start[,new_count] @@[ context]`).
pub(crate) fn parse_hunk_start_lines(header: &str) -> Option<(usize, usize)> {
    let trimmed = header.trim();
    let rest = trimmed.strip_prefix("@@")?.trim_start();
    let end_idx = rest.find("@@")?;
    let ranges = rest[..end_idx].trim();
    let mut parts = ranges.split_whitespace();
    let old_part = parts.next()?.strip_prefix('-')?;
    let new_part = parts.next()?.strip_prefix('+')?;
    if parts.next().is_some() {
        return None;
    }
    let old_start = parse_hunk_range_start(old_part)?;
    let new_start = parse_hunk_range_start(new_part)?;
    Some((old_start, new_start))
}

fn parse_hunk_range_start(part: &str) -> Option<usize> {
    let (start_str, count_opt) = match part.split_once(',') {
        Some((s, c)) => (s, Some(c)),
        None => (part, None),
    };
    let start = start_str.parse::<usize>().ok()?;
    if let Some(count_str) = count_opt {
        count_str.parse::<usize>().ok()?;
    }
    Some(start)
}

/// Compute `(old_line, new_line)` gutter pairs for each line in a hunk.
/// Returns `(None, None)` for every line when the hunk header is malformed.
pub(crate) fn compute_hunk_line_numbers(
    header: &str,
    lines: &[crate::vcs::DiffLine],
) -> Vec<(Option<usize>, Option<usize>)> {
    let mut cursor = parse_hunk_start_lines(header);
    let mut out = Vec::with_capacity(lines.len());
    for line in lines {
        let pair = match (line, cursor.as_mut()) {
            (crate::vcs::DiffLine::Context(_), Some((old_ln, new_ln))) => {
                let pair = (Some(*old_ln), Some(*new_ln));
                *old_ln = old_ln.saturating_add(1);
                *new_ln = new_ln.saturating_add(1);
                pair
            }
            (crate::vcs::DiffLine::Removed(_), Some((old_ln, _))) => {
                let pair = (Some(*old_ln), None);
                *old_ln = old_ln.saturating_add(1);
                pair
            }
            (crate::vcs::DiffLine::Added(_), Some((_, new_ln))) => {
                let pair = (None, Some(*new_ln));
                *new_ln = new_ln.saturating_add(1);
                pair
            }
            (_, None) => (None, None),
        };
        out.push(pair);
    }
    out
}

pub(super) fn apply_diff_expand_collapse(
    open: &mut std::collections::HashSet<usize>,
    file_count: usize,
    expand: bool,
) {
    if expand {
        open.extend(0..file_count);
    } else {
        open.clear();
    }
}


impl Chamber {
    // ── Shared collapsible file-diff list (Changes + branch panel, SSOT) ──────────

    fn diff_open_ixs_mut(&mut self, panel: DiffPanel) -> &mut std::collections::HashSet<usize> {
        match panel {
            DiffPanel::Changes => &mut self.changes_open_ixs,
            DiffPanel::Branch => &mut self.git_branch_open_ixs,
            DiffPanel::Commit => &mut self.git_commit_open_ixs,
        }
    }

    pub(super) fn set_all_diff_files_open(
        &mut self,
        panel: DiffPanel,
        file_count: usize,
        expand: bool,
        cx: &mut Context<Self>,
    ) {
        let set = self.diff_open_ixs_mut(panel);
        apply_diff_expand_collapse(set, file_count, expand);
        // Commit diffs sit inside the Graph virtual list; invalidate the selected
        // commit row so expanding or collapsing all files updates its measured height.
        if panel == DiffPanel::Commit {
            if let Some(hash) = self.git_selected_commit.clone() {
                self.invalidate_graph_row(&hash);
            }
        }
        cx.notify();
    }

    /// Format an in-memory `FileDiff` into a unified diff patch (`git apply`-compatible).
    pub(super) fn format_file_diff_patch(file: &crate::vcs::FileDiff) -> String {
        let path = file.path.trim();
        let display_path = if path.is_empty() { "unknown" } else { path };
        let mut out = String::new();
        out.push_str(&format!("diff --git a/{display_path} b/{display_path}\n"));
        out.push_str(&format!("--- a/{display_path}\n"));
        out.push_str(&format!("+++ b/{display_path}\n"));
        for hunk in &file.hunks {
            out.push_str(&hunk.header);
            out.push('\n');
            for line in &hunk.lines {
                match line {
                    crate::vcs::DiffLine::Context(text) => {
                        out.push(' ');
                        out.push_str(text);
                        out.push('\n');
                    }
                    crate::vcs::DiffLine::Added(text) => {
                        out.push('+');
                        out.push_str(text);
                        out.push('\n');
                    }
                    crate::vcs::DiffLine::Removed(text) => {
                        out.push('-');
                        out.push_str(text);
                        out.push('\n');
                    }
                }
            }
        }
        out
    }

    /// Returns original `diffs` indices whose file path matches `query` (trimmed,
    /// case-insensitive). Preserving original indices keeps per-panel open-row sets
    /// (`changes_open_ixs`, `git_branch_open_ixs`, `git_commit_open_ixs`) aligned.
    pub(super) fn filter_diff_indices(diffs: &[crate::vcs::FileDiff], query: &str) -> Vec<usize> {
        let q = query.trim().to_lowercase();
        if q.is_empty() {
            return (0..diffs.len()).collect();
        }
        diffs
            .iter()
            .enumerate()
            .filter(|(_, file)| file.path.to_lowercase().contains(&q))
            .map(|(ix, _)| ix)
            .collect()
    }

    pub(super) fn set_git_diff_mode(&mut self, mode: DiffMode, cx: &mut Context<Self>) {
        if self.git_diff_mode == mode {
            return;
        }
        self.git_diff_mode = mode;
        for (_, state) in self.git_diff_states.borrow().values() {
            state.update(cx, |s, cx| s.set_mode(mode, cx));
        }
        cx.notify();
    }

    fn diff_mode_toggle(&self, prefix: &str, cx: &mut Context<Self>) -> impl IntoElement {
        let mode = self.git_diff_mode;
        widgets::capsule_tab_bar(SharedString::from(format!("{prefix}-diff-mode-toggle")))
            .p_0p5()
            .child(
                widgets::capsule_tab_pill(
                    SharedString::from(format!("{prefix}-diff-mode-unified")),
                    mode == DiffMode::Unified,
                )
                .px_2()
                .py_0p5()
                .text_xs()
                .child("Unified")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.set_git_diff_mode(DiffMode::Unified, cx);
                })),
            )
            .child(
                widgets::capsule_tab_pill(
                    SharedString::from(format!("{prefix}-diff-mode-split")),
                    mode == DiffMode::Split,
                )
                .px_2()
                .py_0p5()
                .text_xs()
                .child("Split")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.set_git_diff_mode(DiffMode::Split, cx);
                })),
            )
    }

    fn native_diff_state_for_file(
        &self,
        panel: DiffPanel,
        ix: usize,
        file: &crate::vcs::FileDiff,
        cx: &mut Context<Self>,
    ) -> Result<Entity<DiffState>, String> {
        if file.hunks.is_empty() {
            return Err("No textual hunks (binary or metadata-only change).".to_string());
        }
        let patch = Self::format_file_diff_patch(file);
        let patch_hash = hash_diff_patch(&patch);
        let key = (panel.id_u8(), ix);
        let mode = self.git_diff_mode;

        if let Some((cached_hash, cached_state)) = self.git_diff_states.borrow().get(&key) {
            if *cached_hash == patch_hash && cached_state.read(cx).mode() == mode {
                return Ok(cached_state.clone());
            }
        }

        // `Diff` resolves tree-sitter captures dynamically against `cx.theme().highlight_theme`
        // (synced to `widgets::github_syntax_theme()` in `apply_theme_and_typography`).
        let diff_files = parse_file_diff_for_native_viewer(file)?;
        let state = cx.new(|cx| {
            DiffState::new(diff_files, cx)
                .with_mode(mode)
                .with_inline_unit(Some(DiffInlineUnit::Word))
        });
        self.git_diff_states
            .borrow_mut()
            .insert(key, (patch_hash, state.clone()));
        Ok(state)
    }

    pub(super) fn render_fallback_file_diff(
        file: &crate::vcs::FileDiff,
        reason: &str,
        cx: &App,
    ) -> gpui::AnyElement {
        if file.hunks.is_empty() {
            return div()
                .w_full()
                .px_3()
                .py_2()
                .my_1()
                .rounded_md()
                .bg(theme::bg_surface())
                .border_1()
                .border_color(theme::hairline_border())
                .text_xs()
                .text_color(theme::text_muted())
                .child(reason.to_string())
                .into_any_element();
        }

        let hunk_numbers: Vec<Vec<(Option<usize>, Option<usize>)>> = file
            .hunks
            .iter()
            .map(|hunk| compute_hunk_line_numbers(&hunk.header, &hunk.lines))
            .collect();
        let max_ln = hunk_numbers
            .iter()
            .flat_map(|rows| rows.iter())
            .flat_map(|(old_n, new_n)| [old_n, new_n])
            .flatten()
            .copied()
            .max()
            .unwrap_or(0);
        let digits = max_ln.max(1).to_string().len().max(3);
        let gutter_col_w = px((digits as f32) * 7.5 + 10.0);

        let mut lines = v_flex()
            .w_full()
            .text_sm()
            .pt_1()
            .pb_2()
            .font_family(cx.theme().mono_font_family.clone());
        for (hunk, line_nums) in file.hunks.iter().zip(hunk_numbers.iter()) {
            lines = lines.child(
                div()
                    .w_full()
                    .px_2()
                    .py_1()
                    .my_1()
                    .rounded_sm()
                    .bg(theme::bg_surface())
                    .border_y_1()
                    .border_color(theme::glass_highlight())
                    .text_xs()
                    .text_color(theme::text_muted())
                    .child(hunk.header.clone()),
            );
            for (line, &(old_ln, new_ln)) in hunk.lines.iter().zip(line_nums.iter()) {
                let (row_bg, sign_str, sign_color, bold_sign, content) = match line {
                    crate::vcs::DiffLine::Context(c) => {
                        (None, " ", theme::text_muted(), false, c.as_str())
                    }
                    crate::vcs::DiffLine::Added(a) => (
                        Some(theme::git_added().opacity(0.10)),
                        "+",
                        theme::success(),
                        true,
                        a.as_str(),
                    ),
                    crate::vcs::DiffLine::Removed(r) => (
                        Some(theme::git_deleted().opacity(0.10)),
                        "−",
                        theme::error(),
                        true,
                        r.as_str(),
                    ),
                };
                let old_label = old_ln.map_or_else(String::new, |n| n.to_string());
                let new_label = new_ln.map_or_else(String::new, |n| n.to_string());

                lines = lines.child(
                    h_flex()
                        .w_full()
                        .items_start()
                        .when_some(row_bg, |d, bg| d.bg(bg))
                        .child(
                            div()
                                .w(gutter_col_w)
                                .flex_none()
                                .pr_1p5()
                                .text_right()
                                .text_color(theme::text_muted())
                                .text_xs()
                                .child(old_label),
                        )
                        .child(
                            div()
                                .w(gutter_col_w)
                                .flex_none()
                                .pr_1p5()
                                .text_right()
                                .text_color(theme::text_muted())
                                .text_xs()
                                .border_r_1()
                                .border_color(theme::hairline_border())
                                .child(new_label),
                        )
                        .child(
                            div()
                                .w(px(18.0))
                                .flex_none()
                                .text_center()
                                .text_color(sign_color)
                                .text_xs()
                                .when(bold_sign, |d| d.font_weight(gpui::FontWeight::BOLD))
                                .child(sign_str),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_color(theme::text())
                                .child(crate::syntax::highlight_code_line_element(
                                    content,
                                    Some(&file.path),
                                )),
                        ),
                );
            }
        }
        lines.into_any_element()
    }

    /// One collapsible row per changed file: `path  +A −R`, expanding to a virtualized
    /// native `gpui_component::diff::Diff` viewport (with graceful fallback). Shared by
    /// the Changes rail, branch diff, and commit diff; `panel` selects which open-row set
    /// a toggle click mutates.
    pub(super) fn file_diff_rows(
        &self,
        diffs: &[crate::vcs::FileDiff],
        open: &std::collections::HashSet<usize>,
        panel: DiffPanel,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        self.file_diff_rows_with_filter(diffs, open, panel, diffs.len() > 1, cx)
    }

    pub(super) fn file_diff_rows_with_filter(
        &self,
        diffs: &[crate::vcs::FileDiff],
        open: &std::collections::HashSet<usize>,
        panel: DiffPanel,
        show_filter_input: bool,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let mut list = v_flex().w_full();
        let panel_id = panel.id_u8();
        self.git_diff_states
            .borrow_mut()
            .retain(|&(p, ix), _| p != panel_id || ix < diffs.len());

        let trimmed_query = self.git_diff_filter_query.trim().to_string();
        let has_query = !diffs.is_empty() && !trimmed_query.is_empty();
        let visible_indices = if diffs.len() > 1 || has_query {
            Self::filter_diff_indices(diffs, &trimmed_query)
        } else {
            (0..diffs.len()).collect()
        };

        let total = diffs.len();
        let open_count = (0..total).filter(|i| open.contains(i)).count();
        let all_open = open_count == total;
        let all_closed = open_count == 0;
        let prefix = panel.id_prefix();

        if total > 1 && show_filter_input {
            let filter_bar = h_flex()
                .w_full()
                .min_w_0()
                .items_center()
                .gap_1p5()
                .pb_1p5()
                // Prevent clicks inside the filter input from bubbling up to `git-tab-panel`
                // and stealing focus back to `this.git_focus`.
                .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(
                    Icon::new(IconName::Search)
                        .xsmall()
                        .text_color(theme::text_muted()),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(Input::new(&self.git_diff_filter_input).xsmall().w_full()),
                )
                .when(has_query, |row| {
                    row.child(
                        widgets::chip_button(SharedString::from(format!(
                            "{prefix}-diff-filter-clear"
                        )))
                        .px_1p5()
                        .py_0p5()
                        .tooltip(|window, cx| {
                            Tooltip::new("Clear file filter").build(window, cx)
                        })
                        .child(Icon::new(IconName::Close).xsmall())
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.git_diff_filter_input
                                .update(cx, |s, cx| s.set_value("", window, cx));
                            this.git_diff_filter_query.clear();
                            cx.notify();
                        })),
                    )
                });
            list = list.child(filter_bar);
        }

        if total > 0 {
            let status_label = if total == 1 {
                if open_count == 1 {
                    "1/1 expanded".to_string()
                } else {
                    "0/1 expanded".to_string()
                }
            } else if has_query {
                format!("{}/{total} files · {open_count} expanded", visible_indices.len())
            } else {
                format!("{open_count}/{total} expanded")
            };

            let mut right_controls = h_flex()
                .flex_none()
                .flex_wrap()
                .items_center()
                .gap_1p5()
                .child(self.diff_mode_toggle(prefix, cx));

            if total > 1 {
                let expand_btn =
                    widgets::chip_button(SharedString::from(format!("{prefix}-diff-expand-all")))
                        .when(all_open, |s| s.opacity(0.5))
                        .tooltip(|window, cx| {
                            Tooltip::new("Expand all files in this diff").build(window, cx)
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.set_all_diff_files_open(panel, total, true, cx);
                        }))
                        .child(Icon::new(IconName::ChevronDown).xsmall())
                        .child("Expand All");

                let collapse_btn = widgets::chip_button(SharedString::from(format!(
                    "{prefix}-diff-collapse-all"
                )))
                .when(all_closed, |s| s.opacity(0.5))
                .tooltip(|window, cx| {
                    Tooltip::new("Collapse all files in this diff").build(window, cx)
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.set_all_diff_files_open(panel, total, false, cx);
                }))
                .child(Icon::new(IconName::ChevronUp).xsmall())
                .child("Collapse All");

                right_controls = right_controls.child(expand_btn).child(collapse_btn);
            }

            list = list.child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap_1p5()
                    .pb_1p5()
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme::text_muted())
                            .child(status_label),
                    )
                    .child(right_controls),
            );

            if visible_indices.is_empty() {
                list = list.child(
                    widgets::empty_state(
                        Some(IconName::Search),
                        "No matching files.",
                        format!("No changed files match \"{trimmed_query}\"."),
                    )
                    .child(
                        widgets::chip_button(SharedString::from(format!(
                            "{prefix}-diff-filter-reset"
                        )))
                        .mt_1()
                        .child("Show All Files")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.git_diff_filter_input
                                .update(cx, |s, cx| s.set_value("", window, cx));
                            this.git_diff_filter_query.clear();
                            cx.notify();
                        })),
                    ),
                );
                return list.into_any_element();
            }
        }

        for ix in visible_indices {
            let file = &diffs[ix];
            let title = h_flex()
                .flex_1()
                .gap_1p5()
                .items_center()
                .min_w_0()
                .child(
                    gpui::img(crate::symbols::file_icon_path(&file.path))
                        .size_3()
                        .flex_none(),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .child(file.path.clone()),
                )
                .child(
                    h_flex()
                        .flex_none()
                        .gap_1()
                        .items_center()
                        .child(
                            div()
                                .px_1p5()
                                .py_0p5()
                                .rounded_sm()
                                .bg(theme::git_added().opacity(0.12))
                                .text_xs()
                                .font_weight(gpui::FontWeight::BOLD)
                                .text_color(theme::success())
                                .child(format!("+{}", file.added)),
                        )
                        .child(
                            div()
                                .px_1p5()
                                .py_0p5()
                                .rounded_sm()
                                .bg(theme::git_deleted().opacity(0.12))
                                .text_xs()
                                .font_weight(gpui::FontWeight::BOLD)
                                .text_color(theme::error())
                                .child(format!("−{}", file.removed)),
                        ),
                );

            let is_open = open.contains(&ix);
            let clean_path = file.path.trim();
            let has_path = !clean_path.is_empty();

            let mut right_actions = h_flex().flex_none().items_center().gap_1();
            if has_path {
                let copy_path = clean_path.to_string();
                let patch_path = clean_path.to_string();
                let patch_file = file.clone();
                let open_path = clean_path.to_string();
                let chamber_for_path = cx.entity();
                let chamber_for_patch = cx.entity();

                let copy_chip = div()
                    .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        gpui_component::clipboard::Clipboard::new(SharedString::from(format!(
                            "{prefix}-diff-copy-path-{ix}"
                        )))
                        .label("Path")
                        .tooltip("Copy relative file path")
                        .value(copy_path)
                        .on_copied(move |copied, _window, cx| {
                            crate::sys::copy_to_system_clipboard(copied.as_ref());
                            let _ = chamber_for_path.update(cx, |this, cx| {
                                this.show_toast(
                                    ToastKind::Success,
                                    format!("Copied {copied}"),
                                    Some(2),
                                    cx,
                                );
                            });
                        }),
                    );

                let copy_patch_chip = div()
                    .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        gpui_component::clipboard::Clipboard::new(SharedString::from(format!(
                            "{prefix}-diff-copy-patch-{ix}"
                        )))
                        .label("Patch")
                        .tooltip("Copy unified diff patch")
                        .value_fn(move |_, _| Chamber::format_file_diff_patch(&patch_file).into())
                        .on_copied(move |copied, _window, cx| {
                            crate::sys::copy_to_system_clipboard(copied.as_ref());
                            let _ = chamber_for_patch.update(cx, |this, cx| {
                                this.show_toast(
                                    ToastKind::Success,
                                    format!("Copied patch for {patch_path}"),
                                    Some(2),
                                    cx,
                                );
                            });
                        }),
                    );

                let open_chip = widgets::chip_button(SharedString::from(format!(
                    "{prefix}-diff-open-file-{ix}"
                )))
                .px_1p5()
                .py_0p5()
                .tooltip(|window, cx| Tooltip::new("Open file in editor").build(window, cx))
                .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    let target = crate::vcs::repo_root_of(&this.path).join(&open_path);
                    this.open_in_editor(&target, None, cx);
                }))
                .child(Icon::new(IconName::File).xsmall())
                .child("Open");

                right_actions = right_actions
                    .child(copy_chip)
                    .child(copy_patch_chip)
                    .child(open_chip);
            }
            right_actions = right_actions.child(
                Icon::new(if is_open {
                    IconName::ChevronUp
                } else {
                    IconName::ChevronDown
                })
                .small()
                .text_color(theme::text_muted()),
            );

            let header = h_flex()
                .id((SharedString::from(format!("{prefix}-diff-file")), ix))
                .w_full()
                .min_w_0()
                .gap_2()
                .justify_between()
                .items_center()
                .px_2()
                .py_1p5()
                .rounded_md()
                .cursor_pointer()
                .hover(|s| s.bg(theme::bg_surface_raised()))
                .on_click(cx.listener(move |this, _, _, cx| {
                    let set = this.diff_open_ixs_mut(panel);
                    if !set.remove(&ix) {
                        set.insert(ix);
                    }
                    // This panel is nested inside the selected commit's virtual-list
                    // row, so opening a file grows that row too.
                    if panel == DiffPanel::Commit {
                        if let Some(hash) = this.git_selected_commit.clone() {
                            this.invalidate_graph_row(&hash);
                        }
                    }
                    cx.notify();
                }))
                .child(title)
                .child(right_actions);

            let mut row = v_flex().w_full().min_w_0().child(header);
            if is_open {
                let diff_body = match self.native_diff_state_for_file(panel, ix, file, cx) {
                    Ok(diff_state) => {
                        let viewport_h = diff_viewport_height_px(file);
                        div()
                            .id((SharedString::from(format!("{prefix}-native-diff")), ix))
                            .w_full()
                            .min_w_0()
                            .h(px(viewport_h))
                            .mt_1()
                            .mb_1p5()
                            .rounded_md()
                            .overflow_hidden()
                            // Prevent clicks/drags inside Diff from bubbling to `git-tab-panel`
                            // and stealing focus from `DiffState::focus_handle` (breaks Ctrl+C copy).
                            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| {
                                cx.stop_propagation()
                            })
                            .child(
                                Diff::new(&diff_state)
                                    .sticky_header(true)
                                    .hover_highlight(DiffHoverHighlight::Both)
                                    .syntax_highlight(true)
                                    .line_number(true)
                                    .change_background(true)
                                    .bg(theme::bg_surface())
                                    .border_color(theme::hairline_border())
                                    .rounded_md()
                                    .render_header_prefix(|file, _, _| {
                                        gpui::img(crate::symbols::file_icon_path(file.path()))
                                            .size_3()
                                            .flex_none()
                                    }),
                            )
                            .into_any_element()
                    }
                    Err(reason) => Self::render_fallback_file_diff(file, &reason, cx),
                };
                row = row.child(diff_body);
            }
            list = list.child(row.border_b_1().border_color(theme::glass_highlight()));
        }
        list.into_any_element()
    }

}
