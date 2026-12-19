use super::*;
use gpui_component::ActiveTheme;

/// Pure in-memory badge label for an Inspector right-rail tab pill (`None` when hidden).
pub(super) fn right_rail_tab_badge(
    tab: RightRailTab,
    terminal_count: usize,
    dirty_files: usize,
    plan_progress: Option<(usize, usize)>,
) -> Option<String> {
    match tab {
        RightRailTab::Terminal => (terminal_count > 1).then(|| terminal_count.to_string()),
        RightRailTab::Git => (dirty_files > 0).then(|| dirty_files.to_string()),
        RightRailTab::Mission => plan_progress.and_then(|(done, total)| {
            (total > 0).then(|| format!("{done}/{total}"))
        }),
        RightRailTab::FileTree | RightRailTab::Visualizer => None,
    }
}

/// Descriptive tooltip copy for each Inspector right-rail tab pill.
pub(super) fn right_rail_tab_tooltip(tab: RightRailTab) -> &'static str {
    match tab {
        RightRailTab::Terminal => "Interactive terminal sessions",
        RightRailTab::FileTree => "Workspace file explorer",
        RightRailTab::Git => "Branches, worktrees, working diff & commit graph",
        RightRailTab::Mission => "Active plan waves, swarm tasks & gate explorer",
        RightRailTab::Visualizer => "3D swarm topology, dependency & nucleus graphs",
    }
}

/// Pure metadata badge copy for an open File Tree preview header.
pub(super) fn format_workspace_search_summary(
    report: Option<&crate::workspace_io::WorkspaceSearchReport>,
    loading: bool,
    query_raw: &str,
) -> String {
    if loading {
        let q = query_raw.trim();
        if q.is_empty() {
            return "Searching workspace…".to_string();
        }
        return format!("Searching for \"{q}\"…");
    }
    let Some(report) = report else {
        return "Search code across workspace (Ctrl+Shift+F)".to_string();
    };
    if let Some(err) = &report.error {
        return err.clone();
    }
    if report.query.is_empty() {
        return "Search code across workspace (Ctrl+Shift+F)".to_string();
    }
    let match_noun = if report.total_matches == 1 {
        "match"
    } else {
        "matches"
    };
    let file_noun = if report.files.len() == 1 {
        "file"
    } else {
        "files"
    };
    let cap_suffix = if report.truncated { " (capped)" } else { "" };
    format!(
        "{} {match_noun} in {} {file_noun} · {} scanned{cap_suffix}",
        report.total_matches,
        report.files.len(),
        report.files_scanned
    )
}

/// Show the full loading state whenever a search is in flight and either no report
/// exists yet or the existing report belongs to an older query (prevents freezing
/// stale `"p"` results while scanning for `"plan"`).
pub(super) fn should_show_workspace_search_loading(
    loading: bool,
    query_raw: &str,
    report: Option<&crate::workspace_io::WorkspaceSearchReport>,
) -> bool {
    let q = query_raw.trim();
    loading && !q.is_empty() && report.is_none_or(|r| r.query != q)
}

/// Split a workspace-relative path into `(optional_dir_prefix_with_slash, filename)`.
pub(super) fn split_search_rel_path(rel_path: &str) -> (Option<&str>, &str) {
    match rel_path.rfind('/') {
        Some(ix) => (Some(&rel_path[..=ix]), &rel_path[ix + 1..]),
        None => (None, rel_path),
    }
}

/// UTF-8 char-boundary safe left-trim for the `before` segment of a matched snippet so
/// long leading context stays single-line and never pushes the match pill off-screen.
pub(super) fn trim_search_before_prefix(before: &str, max_chars: usize) -> String {
    if max_chars == 0 {
        return String::new();
    }
    let total = before.chars().count();
    if total <= max_chars {
        return before.to_string();
    }
    let keep = max_chars.saturating_sub(1);
    let start_byte = before
        .char_indices()
        .nth(total.saturating_sub(keep))
        .map(|(idx, _)| idx)
        .unwrap_or(before.len());
    format!("…{}", &before[start_byte..])
}

pub(super) fn file_preview_meta_badge(kind: &crate::sys::WorkspaceFilePreviewKind) -> String {
    match kind {
        crate::sys::WorkspaceFilePreviewKind::Text {
            byte_len,
            line_count,
            truncated,
            ..
        } => {
            let size = crate::mermaid::plugin::format_bytes(*byte_len);
            let lines_word = if *line_count == 1 { "line" } else { "lines" };
            if *truncated {
                format!("{line_count}+ {lines_word} · {size} (truncated)")
            } else {
                format!("{line_count} {lines_word} · {size}")
            }
        }
        crate::sys::WorkspaceFilePreviewKind::Image {
            byte_len,
            dimensions,
            format_label,
            ..
        } => {
            let size = crate::mermaid::plugin::format_bytes(*byte_len);
            if let Some((w, h)) = dimensions {
                format!("{format_label} · {w}x{h} · {size}")
            } else {
                format!("{format_label} · {size}")
            }
        }
        crate::sys::WorkspaceFilePreviewKind::Binary {
            byte_len,
            ext_label,
            ..
        } => {
            let size = crate::mermaid::plugin::format_bytes(*byte_len);
            format!("{ext_label} · {size}")
        }
    }
}

impl super::Chamber {
    /// The right rail: the swappable Terminal / File Tree / Changes pane.
    /// (Internally still `Rail::Inspector` for collapse/size.)
    pub(super) fn terminal_pane(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let selected = self.right_rail_tab;
        let terminal_count = self.terminals.len();
        let dirty_files = self.working_diff.as_ref().map_or(0, Vec::len);
        let plan_progress = self.cached_plan_dag.borrow().as_ref().map(|dag| {
            let (total, landed, branch, _) = dag.progress;
            (landed + branch, total)
        });
        let tabs = widgets::capsule_tab_bar("right-rail-capsule-tabs").children(
            RightRailTab::ALL.map(|t| {
                let is_selected = t.index() == selected.index();
                let label = t.label();
                let ix = t.index();
                let badge = right_rail_tab_badge(t, terminal_count, dirty_files, plan_progress);
                let tip = right_rail_tab_tooltip(t);
                widgets::capsule_tab_pill(("right-rail-tab-pill", ix), is_selected)
                    .tooltip(move |window, cx| Tooltip::new(tip).build(window, cx))
                    .child(label)
                    .when_some(badge, |this, count_text| {
                        this.child(
                            div()
                                .px_1()
                                .rounded_full()
                                .bg(if is_selected {
                                    theme::bg_surface()
                                } else {
                                    theme::bg_elevated()
                                })
                                .text_size(px(10.0))
                                .line_height(px(13.0))
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .text_color(if is_selected {
                                    theme::accent()
                                } else {
                                    theme::text_muted()
                                })
                                .child(count_text),
                        )
                    })
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.right_rail_tab = RightRailTab::from_index(ix);
                        if this.right_rail_tab == RightRailTab::Terminal {
                            window.focus(&this.terminal_focus, cx);
                        }
                        if this.right_rail_tab == RightRailTab::Git {
                            let root = crate::vcs::repo_root_of(&this.path).to_path_buf();
                            let graph_ticket = this.current_graph_load_ticket();
                            cx.spawn(async move |this, cx| {
                                let (fp, base, branches, remote_branches, worktrees, graph, diff) = cx
                                    .background_executor()
                                    .spawn(async move {
                                        let fp = crate::vcs::branch_fingerprint(&root);
                                        let base = hadron_gluon::worktree::default_branch(&root);
                                        let branches = crate::vcs::list_branches(&root, &base);
                                        let remote_branches =
                                            crate::vcs::list_remote_branches(&root, &base);
                                        let worktrees = crate::vcs::list_worktrees(&root);
                                        let graph = graph_ticket.load(&root);
                                        let diff = crate::vcs::working_diff(&root);
                                        (fp, base, branches, remote_branches, worktrees, graph, diff)
                                    })
                                    .await;
                                let _ = this.update(cx, |chamber, cx| {
                                    chamber.git_branch_fingerprint = Some(fp);
                                    chamber.git_base_branch = base;
                                    chamber.git_branches = Some(branches);
                                    chamber.git_remote_branches = Some(remote_branches);
                                    chamber.git_worktrees = Some(worktrees);
                                    chamber.working_diff = diff;
                                    chamber.apply_graph_load(graph_ticket, graph);
                                    cx.notify();
                                });
                            })
                            .detach();
                        } else if this.right_rail_tab == RightRailTab::Mission {
                            this.refresh_mission_plan(cx);
                        } else if this.right_rail_tab == RightRailTab::Visualizer {
                            this.warm_visualizer_graphs(cx);
                        }
                        cx.notify();
                    }))
            }),
        );

        let close_btn = div()
            .id("inspector-close-btn")
            .cursor_pointer()
            .text_color(theme::text_muted())
            .hover(|s| s.text_color(theme::text()))
            .active(|s| s.opacity(0.6))
            .tooltip(|window, cx| Tooltip::new("Collapse Inspector rail").build(window, cx))
            .child(Icon::new(IconName::PanelRightClose).small())
            .on_click(
                cx.listener(|this, _, window, cx| this.toggle_rail(Rail::Inspector, window, cx)),
            );

        let header = h_flex()
            .id("inspector-header")
            .w_full()
            .justify_between()
            .items_center()
            .px_3()
            .py_2()
            .text_sm()
            .text_color(theme::text_muted())
            .child(tabs)
            .child(close_btn);

        let tab_start =
            std::env::var_os("HADRON_FRAME_TIMING").is_some().then(std::time::Instant::now);

        let content = match selected {
            RightRailTab::Terminal => {
                let sub_tab_bar = widgets::capsule_tab_bar("terminal-capsule-tabs")
                    .justify_between()
                    .child(
                        h_flex()
                            .items_center()
                            .gap_1()
                            .overflow_x_scrollbar()
                            .children(self.terminals.iter().enumerate().map(|(ix, tab)| {
                                let is_active = ix == self.active_terminal_index;
                                let tab_tip = format!(
                                    "{} — click to switch (Ctrl+PageUp / PageDown)",
                                    tab.title
                                );
                                widgets::capsule_tab_pill(
                                    SharedString::from(format!("terminal-tab-{ix}")),
                                    is_active,
                                )
                                .tooltip(move |window, cx| {
                                    Tooltip::new(tab_tip.clone()).build(window, cx)
                                })
                                .on_click(cx.listener(move |this, _, _window, cx| {
                                    this.select_terminal(ix, cx);
                                }))
                                .child(tab.title.clone())
                                .child(
                                    widgets::chip_button(SharedString::from(format!(
                                        "close-terminal-tab-{ix}"
                                    )))
                                    .px_1()
                                    .py_0()
                                    .rounded_full()
                                    .bg(gpui::transparent_black())
                                    .border_color(gpui::transparent_black())
                                    .hover(|s| s.bg(theme::surface_hover()).text_color(theme::text()))
                                    .text_color(theme::text_muted())
                                    .tooltip(|window, cx| {
                                        Tooltip::new("Close terminal tab (Ctrl+Shift+W)")
                                            .build(window, cx)
                                    })
                                    .child(Icon::new(IconName::Close).xsmall())
                                    .on_click(cx.listener(move |this, _, _window, cx| {
                                        cx.stop_propagation();
                                        this.close_terminal(ix, cx);
                                    })),
                                )
                            })),
                    )
                    .child(
                        div()
                            .id("add-terminal-tab")
                            .flex_shrink_0()
                            .px_2()
                            .py_1()
                            .rounded_full()
                            .cursor_pointer()
                            .text_xs()
                            .text_color(theme::text_muted())
                            .hover(|s| s.bg(theme::surface_hover()).text_color(theme::text()))
                            .tooltip(|window, cx| {
                                Tooltip::new("New terminal tab (Ctrl+Shift+T)")
                                    .build(window, cx)
                            })
                            .on_click(cx.listener(|this, _, _window, cx| {
                                this.add_terminal(cx);
                            }))
                            .child("+"),
                    )
                    .child(
                        div()
                            .id("toggle-terminal-grid")
                            .flex_shrink_0()
                            .px_2()
                            .py_0p5()
                            .rounded_md()
                            .cursor_pointer()
                            .text_xs()
                            .bg(if self.terminal_split_mode != render::pty_grid::PtySplitMode::Single { theme::accent().opacity(0.2) } else { theme::bg_surface() })
                            .text_color(if self.terminal_split_mode != render::pty_grid::PtySplitMode::Single { theme::accent() } else { theme::text_muted() })
                            .hover(|s| s.text_color(theme::text()))
                            .tooltip(|window, cx| {
                                Tooltip::new("Cycle terminal split layout (Single / Horizontal / Vertical / Grid)")
                                    .build(window, cx)
                            })
                            .on_click(cx.listener(|this, _, _window, cx| {
                                this.terminal_split_mode = this.terminal_split_mode.next();
                                this.terminal_grid_mode = this.terminal_split_mode != render::pty_grid::PtySplitMode::Single;
                                cx.notify();
                            }))
                            .child(self.terminal_split_mode.label()),
                    );

                if self.terminal_split_mode != render::pty_grid::PtySplitMode::Single {
                    v_flex()
                        .flex_1()
                        .min_h_0()
                        .min_w_0()
                        .p_3()
                        .gap_2()
                        .child(sub_tab_bar)
                        .child(self.multi_pty_grid(cx))
                        .into_any_element()
                } else {
                    let active_term = self.active_terminal();
                    let active_err = self.active_terminal_error();

                    let grid: gpui::AnyElement = if let Some(term) = active_term {
                        let snap = term.snapshot();
                        let mut lines = v_flex()
                            .font_family(cx.theme().mono_font_family.clone())
                            .text_size(px(TERM_FONT))
                            .line_height(px(TERM_CELL_H))
                            .size_full()
                            .p_3();
                        for line in &snap.lines {
                            let mut row = h_flex()
                                .h(px(TERM_CELL_H))
                                .whitespace_nowrap()
                                .min_w_0();
                            let mut line_empty = true;
                            for run in &line.runs {
                                if !run.text.is_empty() {
                                    line_empty = false;
                                    let fg_color = theme::resolve_term_color(run.fg);
                                    let mut run_div = div().text_color(fg_color);
                                    if let Some(bg_color) = theme::resolve_term_cell_bg(run.bg) {
                                        run_div = run_div.bg(bg_color);
                                    }
                                    if run.has_cursor {
                                        match self.prefs.terminal_cursor_style {
                                            crate::config::TerminalCursorStyle::Beam => {
                                                run_div = run_div
                                                    .border_l(px(2.0))
                                                    .border_color(fg_color);
                                            }
                                            crate::config::TerminalCursorStyle::Block => {
                                                run_div = run_div
                                                    .text_color(theme::resolve_term_color(run.bg))
                                                    .bg(fg_color);
                                            }
                                            crate::config::TerminalCursorStyle::Underline => {
                                                run_div = run_div
                                                    .border_b(px(2.0))
                                                    .border_color(fg_color);
                                            }
                                        }
                                    }
                                    row = row.child(run_div.child(run.text.clone()));
                                }
                            }
                            if line_empty {
                                row = row.child(div().child(" "));
                            }
                            lines = lines.child(row);
                        }
                        lines.into_any_element()
                    } else {
                        let msg = active_err.unwrap_or("starting shell…");
                        div()
                            .flex_1()
                            .p_3()
                            .font_family(cx.theme().mono_font_family.clone())
                            .text_size(px(TERM_FONT))
                            .text_color(theme::text_muted())
                            .child(msg.to_string())
                            .into_any_element()
                    };

                    let px_cell = self.terminal_px.clone();
                    let size_probe = gpui::canvas(
                        move |bounds, _, _| {
                            px_cell.set(Some((
                                f32::from(bounds.origin.x),
                                f32::from(bounds.origin.y),
                                f32::from(bounds.size.width),
                                f32::from(bounds.size.height),
                            )));
                        },
                        |_, _: (), _, _| {},
                    )
                    .absolute()
                    .size_full();

                    let view_entity = cx.entity().clone();
                    let screen = div()
                        .id("terminal-screen")
                        .track_focus(&self.terminal_focus)
                        .flex_1()
                        .min_h_0()
                        .min_w_0()
                        .relative()
                        .rounded_lg()
                        .overflow_hidden()
                        .border_1()
                        .border_color(theme::glass_highlight())
                        .bg(theme::term_bg())
                        .on_action(cx.listener(|this, _: &Dismiss, _window, cx| {
                            this.on_terminal_escape(cx);
                        }))
                        .on_action(cx.listener(|this, _: &Paste, _window, cx| {
                            this.paste_to_terminal(None, cx);
                        }))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, ev: &gpui::MouseDownEvent, window, cx| {
                                window.focus(&this.terminal_focus, cx);
                                if let (Some(term), Some((row, col, right))) =
                                    (this.active_terminal(), this.terminal_cell_at(ev.position))
                                {
                                    term.selection_start(row, col, right, ev.click_count);
                                    cx.notify();
                                }
                            }),
                        )
                        .on_mouse_move(cx.listener(|this, ev: &gpui::MouseMoveEvent, _window, cx| {
                            if ev.pressed_button == Some(MouseButton::Left) {
                                if let (Some(term), Some((row, col, right))) =
                                    (this.active_terminal(), this.terminal_cell_at(ev.position))
                                {
                                    term.selection_update(row, col, right);
                                    cx.notify();
                                }
                            }
                        }))
                        .on_scroll(cx.listener(|this, ev: &gpui::ScrollEvent, _window, cx| {
                            if let Some(term) = this.active_terminal() {
                                let lines = match ev.delta {
                                    gpui::ScrollDelta::Lines(delta) => (delta.y * 3.0) as i32,
                                    gpui::ScrollDelta::Pixels(delta) => {
                                        (f32::from(delta.y) / TERM_CELL_H * 3.0) as i32
                                    }
                                };
                                if lines != 0 {
                                    term.scroll(lines);
                                    cx.notify();
                                }
                            }
                        }))
                        .on_key_down(cx.listener(Self::on_terminal_key))
                        .child(size_probe)
                        .child(grid)
                        .context_menu(move |mut menu, _, _| {
                            let v1 = view_entity.clone();
                            menu = menu.item(PopupMenuItem::new("Copy").on_click(
                                move |_, window, cx| {
                                    v1.update(cx, |this, cx| {
                                        this.copy_terminal_selection_or_screen(None, cx);
                                    });
                                    window.refresh();
                                },
                            ));
                            let v2 = view_entity.clone();
                            menu = menu.item(PopupMenuItem::new("Copy Screen").on_click(
                                move |_, window, cx| {
                                    v2.update(cx, |this, cx| {
                                        this.copy_terminal_screen(None, cx);
                                    });
                                    window.refresh();
                                },
                            ));
                            let v3 = view_entity.clone();
                            menu = menu.item(PopupMenuItem::new("Paste").on_click(
                                move |_, window, cx| {
                                    v3.update(cx, |this, cx| {
                                        this.paste_to_terminal(None, cx);
                                    });
                                    window.refresh();
                                },
                            ));
                            menu
                        });

                    v_flex()
                        .flex_1()
                        .min_h_0()
                        .p_3()
                        .gap_2()
                        .child(sub_tab_bar)
                        .child(screen)
                        .into_any_element()
                }
            }
            RightRailTab::FileTree => {
                let mut list = v_flex().size_full().min_h_0().min_w_0();
                if let Some(preview) = &self.file_tree_open {
                    let rel_path = preview.rel_path.clone();
                    let repo_root =
                        crate::vcs::repo_root_of(std::path::Path::new(&self.path)).to_path_buf();
                    let abs_path_str = preview.abs_path(&repo_root).display().to_string();
                    let meta_badge = file_preview_meta_badge(&preview.kind);

                    let rel_for_editor = rel_path.clone();
                    let abs_for_external = abs_path_str.clone();
                    let rel_for_copy = rel_path.clone();

                    let preview_header = v_flex()
                        .id("file-tree-preview-header")
                        .w_full()
                        .min_w_0()
                        .px_2p5()
                        .py_2()
                        .gap_1p5()
                        .border_b_1()
                        .border_color(theme::hairline_border())
                        .bg(theme::bg_surface_raised())
                        .child(
                            h_flex()
                                .w_full()
                                .min_w_0()
                                .justify_between()
                                .items_center()
                                .gap_2()
                                .child(
                                    h_flex()
                                        .flex_1()
                                        .min_w_0()
                                        .items_center()
                                        .gap_1p5()
                                        .child(
                                            gpui::img(crate::symbols::file_icon_path(&rel_path))
                                                .size_3p5()
                                                .flex_none(),
                                        )
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .text_xs()
                                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                                .font_family(cx.theme().mono_font_family.clone())
                                                .text_color(theme::text())
                                                .truncate()
                                                .child(rel_path.clone()),
                                        ),
                                )
                                .child(
                                    widgets::chip_button("close-file")
                                        .tooltip(|window, cx| {
                                            Tooltip::new("Close file preview").build(window, cx)
                                        })
                                        .child(Icon::new(IconName::Close).xsmall())
                                        .child("Close")
                                        .on_click(cx.listener(|this, _, _window, cx| {
                                            this.close_open_file(cx);
                                        })),
                                ),
                        )
                        .child(
                            h_flex()
                                .w_full()
                                .min_w_0()
                                .flex_wrap()
                                .items_center()
                                .justify_between()
                                .gap_1p5()
                                .child(
                                    div()
                                        .px_1p5()
                                        .py_0p5()
                                        .rounded_full()
                                        .bg(theme::bg_elevated())
                                        .border_1()
                                        .border_color(theme::hairline_border())
                                        .text_size(px(10.0))
                                        .text_color(theme::text_muted())
                                        .child(meta_badge.clone()),
                                )
                                .child(
                                    h_flex()
                                        .flex_wrap()
                                        .items_center()
                                        .gap_1()
                                        .child(
                                            widgets::chip_button("file-preview-open-editor")
                                                .tooltip(|window, cx| {
                                                    Tooltip::new("Open in external editor")
                                                        .build(window, cx)
                                                })
                                                .child(Icon::new(IconName::File).xsmall())
                                                .child("Editor")
                                                .on_click(cx.listener(move |this, _, window, cx| {
                                                    this.handle_file_tree_context_action(
                                                        ContextMenuAction::OpenInEditor(
                                                            rel_for_editor.clone(),
                                                        ),
                                                        window,
                                                        cx,
                                                    );
                                                })),
                                        )
                                        .child(
                                            widgets::chip_button("file-preview-open-external")
                                                .tooltip(|window, cx| {
                                                    Tooltip::new("Open with system default app")
                                                        .build(window, cx)
                                                })
                                                .child(Icon::new(IconName::Globe).xsmall())
                                                .child("External")
                                                .on_click(cx.listener(move |_this, _, _window, cx| {
                                                    let target = abs_for_external.clone();
                                                    cx.background_executor()
                                                        .spawn(async move {
                                                            crate::sys::open_path_or_url(&target);
                                                        })
                                                        .detach();
                                                })),
                                        )
                                        .child(
                                            widgets::chip_button("file-preview-copy-path")
                                                .tooltip(|window, cx| {
                                                    Tooltip::new("Copy relative path")
                                                        .build(window, cx)
                                                })
                                                .child(Icon::new(IconName::Copy).xsmall())
                                                .child("Copy Path")
                                                .on_click(cx.listener(move |this, _, window, cx| {
                                                    this.handle_file_tree_context_action(
                                                        ContextMenuAction::CopyRelativePath(
                                                            rel_for_copy.clone(),
                                                        ),
                                                        window,
                                                        cx,
                                                    );
                                                })),
                                        ),
                                ),
                        );

                    let preview_body: gpui::AnyElement = match &preview.kind {
                        crate::sys::WorkspaceFilePreviewKind::Text {
                            content,
                            byte_len,
                            truncated,
                            ..
                        } => {
                            let trunc_banner = truncated.then(|| {
                                h_flex()
                                    .w_full()
                                    .px_2p5()
                                    .py_1p5()
                                    .mb_2()
                                    .gap_1p5()
                                    .items_center()
                                    .rounded_md()
                                    .bg(theme::bg_surface_raised())
                                    .border_1()
                                    .border_color(theme::hairline_border())
                                    .child(Icon::new(IconName::Info).xsmall().text_color(theme::info()))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .text_xs()
                                            .text_color(theme::text_secondary())
                                            .child(format!(
                                                "Preview truncated to {} (total {}). Use Editor to view the full file.",
                                                crate::mermaid::plugin::format_bytes(
                                                    crate::sys::MAX_TEXT_PREVIEW_BYTES as u64
                                                ),
                                                crate::mermaid::plugin::format_bytes(*byte_len),
                                            )),
                                    )
                            });

                            let highlight_context_card =
                                self.file_tree_open_highlight_line.and_then(|target_line| {
                                    let ctx_lines = crate::workspace_io::extract_line_context(
                                        content,
                                        target_line,
                                        6,
                                    );
                                    if ctx_lines.is_empty() {
                                        return None;
                                    }
                                    let mono_font = cx.theme().mono_font_family.clone();
                                    let mut card = v_flex()
                                        .id("file-tree-highlight-context")
                                        .w_full()
                                        .mb_3()
                                        .rounded_md()
                                        .border_1()
                                        .border_color(theme::border_focus())
                                        .bg(theme::bg_surface_raised())
                                        .overflow_hidden()
                                        .child(
                                            h_flex()
                                                .w_full()
                                                .px_2p5()
                                                .py_1()
                                                .justify_between()
                                                .items_center()
                                                .border_b_1()
                                                .border_color(theme::hairline_border())
                                                .bg(theme::glass_card())
                                                .child(
                                                    h_flex()
                                                        .items_center()
                                                        .gap_1p5()
                                                        .child(
                                                            Icon::new(IconName::Search)
                                                                .xsmall()
                                                                .text_color(theme::accent()),
                                                        )
                                                        .child(
                                                            div()
                                                                .text_xs()
                                                                .font_weight(
                                                                    gpui::FontWeight::SEMIBOLD,
                                                                )
                                                                .text_color(theme::text())
                                                                .child(format!(
                                                                    "Match context · Line {target_line}"
                                                                )),
                                                        ),
                                                )
                                                .child(
                                                    widgets::chip_button(
                                                        "file-tree-clear-highlight",
                                                    )
                                                    .px_1p5()
                                                    .child(Icon::new(IconName::Close).xsmall())
                                                    .child("Dismiss")
                                                    .on_click(cx.listener(
                                                        |this, _, _window, cx| {
                                                            this.file_tree_open_highlight_line =
                                                                None;
                                                            cx.notify();
                                                        },
                                                    )),
                                                ),
                                        );

                                    let active_search_query = self
                                        .workspace_search_input
                                        .read(cx)
                                        .value()
                                        .trim()
                                        .to_string();
                                    let active_search_case = self.workspace_search_case_sensitive;
                                    let active_search_regex = self.workspace_search_use_regex;

                                    let mut rows = v_flex().w_full().py_1();
                                    for (line_no, text, is_target) in ctx_lines {
                                        let match_span = if is_target {
                                            crate::workspace_io::find_query_match_range(
                                                &text,
                                                &active_search_query,
                                                active_search_case,
                                                active_search_regex,
                                            )
                                        } else {
                                            None
                                        };
                                        let line_el: gpui::AnyElement = match match_span {
                                            Some((s, e)) => {
                                                let before =
                                                    trim_search_before_prefix(&text[..s], 48);
                                                let matched = text[s..e].to_string();
                                                let after = text[e..].to_string();
                                                h_flex()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .overflow_hidden()
                                                    .items_center()
                                                    .when(!before.is_empty(), |r| {
                                                        r.child(
                                                            div()
                                                                .flex_none()
                                                                .whitespace_nowrap()
                                                                .text_color(theme::text())
                                                                .child(before),
                                                        )
                                                    })
                                                    .child(
                                                        div()
                                                            .flex_none()
                                                            .whitespace_nowrap()
                                                            .px(px(2.0))
                                                            .rounded(px(3.0))
                                                            .bg(theme::accent().opacity(0.24))
                                                            .text_color(theme::accent())
                                                            .font_weight(gpui::FontWeight::SEMIBOLD)
                                                            .child(matched),
                                                    )
                                                    .when(!after.is_empty(), |r| {
                                                        r.child(
                                                            div()
                                                                .flex_1()
                                                                .min_w_0()
                                                                .truncate()
                                                                .whitespace_nowrap()
                                                                .text_color(theme::text())
                                                                .child(after),
                                                        )
                                                    })
                                                    .into_any_element()
                                            }
                                            None => div()
                                                .flex_1()
                                                .min_w_0()
                                                .text_color(if is_target {
                                                    theme::text()
                                                } else {
                                                    theme::text_secondary()
                                                })
                                                .child(text)
                                                .into_any_element(),
                                        };

                                        let row = h_flex()
                                            .w_full()
                                            .min_w_0()
                                            .px_2()
                                            .py(px(1.5))
                                            .gap_2()
                                            .items_start()
                                            .font_family(mono_font.clone())
                                            .text_size(px(11.0))
                                            .border_l_2()
                                            .border_color(if is_target {
                                                gpui::Hsla::from(theme::accent())
                                            } else {
                                                gpui::transparent_black()
                                            })
                                            .when(is_target, |r| {
                                                r.bg(theme::accent().opacity(0.14))
                                            })
                                            .child(
                                                div()
                                                    .w(px(42.0))
                                                    .flex_none()
                                                    .text_right()
                                                    .text_color(if is_target {
                                                        theme::accent()
                                                    } else {
                                                        theme::text_muted()
                                                    })
                                                    .font_weight(if is_target {
                                                        gpui::FontWeight::BOLD
                                                    } else {
                                                        gpui::FontWeight::NORMAL
                                                    })
                                                    .child(format!("{line_no}")),
                                            )
                                            .child(line_el);
                                        rows = rows.child(row);
                                    }
                                    card = card.child(rows);
                                    Some(card)
                                });

                            div()
                                .id("file-tree-open-container")
                                .flex_1()
                                .min_w_0()
                                .min_h_0()
                                .size_full()
                                .relative()
                                .child(
                                    div()
                                        .id("file-tree-open")
                                        .size_full()
                                        .min_w_0()
                                        .overflow_x_hidden()
                                        .overflow_y_scroll()
                                        .track_scroll(&self.file_tree_open_scroll)
                                        .p_3()
                                        .pb_16()
                                        .bg(theme::input_bg())
                                        .text_color(theme::text())
                                        .when_some(trunc_banner, |this, banner| this.child(banner))
                                        .when_some(highlight_context_card, |this, card| {
                                            this.child(card)
                                        })
                                        // Use a fixed index like usize::MAX for the file tree markdown cache
                                        .child(self.markdown_body(
                                            "file-tree-open",
                                            usize::MAX,
                                            &crate::sys::format_file_preview(&rel_path, content),
                                            &[],
                                        )),
                                )
                                .child(
                                    div().absolute().top_0().bottom_0().right_0().child(
                                        Scrollbar::vertical(&self.file_tree_open_scroll)
                                            .mode(ScrollbarMode::Always),
                                    ),
                                )
                                .into_any_element()
                        }
                        crate::sys::WorkspaceFilePreviewKind::Image {
                            abs_path,
                            dimensions,
                            ..
                        } => {
                            let mut img_elem = gpui::img(abs_path.clone())
                                .id(SharedString::from(format!(
                                    "file-tree-image-preview-{rel_path}"
                                )))
                                .w_full()
                                .h_full()
                                .min_w_0()
                                .min_h_0()
                                .rounded_md()
                                .object_fit(gpui::ObjectFit::Contain);
                            if let Some((w, h)) = dimensions {
                                if *w > 0 && *h > 0 {
                                    img_elem = img_elem
                                        .max_w(px(*w as f32))
                                        .max_h(px(*h as f32));
                                }
                            }

                            v_flex()
                                .id("file-tree-image-container")
                                .flex_1()
                                .min_w_0()
                                .min_h_0()
                                .size_full()
                                .bg(theme::field_base())
                                .overflow_hidden()
                                .child(
                                    v_flex()
                                        .flex_1()
                                        .size_full()
                                        .min_w_0()
                                        .min_h_0()
                                        .p_4()
                                        .items_center()
                                        .justify_center()
                                        .overflow_hidden()
                                        .child(img_elem),
                                )
                                .child(
                                    h_flex()
                                        .w_full()
                                        .px_3()
                                        .py_1p5()
                                        .justify_center()
                                        .border_t_1()
                                        .border_color(theme::hairline_border())
                                        .bg(theme::bg_surface_raised())
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(theme::text_muted())
                                                .child(meta_badge),
                                        ),
                                )
                                .into_any_element()
                        }
                        crate::sys::WorkspaceFilePreviewKind::Binary {
                            abs_path,
                            byte_len,
                            ext_label,
                        } => {
                            let abs_open = abs_path.display().to_string();
                            let rel_folder = rel_path.clone();
                            let size_label = crate::mermaid::plugin::format_bytes(*byte_len);

                            v_flex()
                                .id("file-tree-binary-container")
                                .flex_1()
                                .min_w_0()
                                .min_h_0()
                                .size_full()
                                .p_4()
                                .items_center()
                                .justify_center()
                                .bg(theme::field_base())
                                .child(
                                    widgets::session_card()
                                        .max_w(px(360.0))
                                        .p_4()
                                        .gap_3()
                                        .items_center()
                                        .child(
                                            div()
                                                .p_2p5()
                                                .rounded_full()
                                                .bg(theme::bg_elevated())
                                                .border_1()
                                                .border_color(theme::hairline_border())
                                                .child(
                                                    gpui::img(crate::symbols::file_icon_path(
                                                        &rel_path,
                                                    ))
                                                    .size_5()
                                                    .flex_none(),
                                                ),
                                        )
                                        .child(
                                            v_flex()
                                                .w_full()
                                                .gap_1()
                                                .items_center()
                                                .child(
                                                    div()
                                                        .text_sm()
                                                        .font_weight(gpui::FontWeight::SEMIBOLD)
                                                        .text_color(theme::text())
                                                        .text_center()
                                                        .child(format!("{ext_label} Binary File")),
                                                )
                                                .child(
                                                    div()
                                                        .text_xs()
                                                        .text_color(theme::text_muted())
                                                        .text_center()
                                                        .child(format!(
                                                            "{size_label} · Binary files cannot be previewed as inline text."
                                                        )),
                                                ),
                                        )
                                        .child(
                                            h_flex()
                                                .flex_wrap()
                                                .justify_center()
                                                .gap_1p5()
                                                .child(
                                                    widgets::chip_button("file-binary-open-external")
                                                        .child(Icon::new(IconName::Globe).xsmall())
                                                        .child("Open Externally")
                                                        .on_click(cx.listener(
                                                            move |_this, _, _window, cx| {
                                                                let target = abs_open.clone();
                                                                cx.background_executor()
                                                                    .spawn(async move {
                                                                        crate::sys::open_path_or_url(
                                                                            &target,
                                                                        );
                                                                    })
                                                                    .detach();
                                                            },
                                                        )),
                                                )
                                                .child(
                                                    widgets::chip_button("file-binary-open-folder")
                                                        .child(Icon::new(IconName::Folder).xsmall())
                                                        .child("Open in Folder")
                                                        .on_click(cx.listener(
                                                            move |this, _, window, cx| {
                                                                this.handle_file_tree_context_action(
                                                                    ContextMenuAction::OpenInFolder(
                                                                        rel_folder.clone(),
                                                                    ),
                                                                    window,
                                                                    cx,
                                                                );
                                                            },
                                                        )),
                                                ),
                                        ),
                                )
                                .into_any_element()
                        }
                    };

                    list = list.child(preview_header).child(preview_body);

                    v_flex()
                        .flex_1()
                        .min_h_0()
                        .size_full()
                        .w_full()
                        .min_w_0()
                        .child(list)
                        .into_any_element()
                } else {
                    let active_mode = self.file_tree_mode;
                    let search_badge = self
                        .workspace_search_report
                        .as_ref()
                        .filter(|r| r.error.is_none() && r.total_matches > 0)
                        .map(|r| {
                            if r.truncated {
                                format!("{}+", r.total_matches)
                            } else {
                                r.total_matches.to_string()
                            }
                        });
                    let mode_header = h_flex()
                        .id("file-tree-mode-header")
                        .w_full()
                        .min_w_0()
                        .px_2()
                        .py_1()
                        .justify_between()
                        .items_center()
                        .gap_1p5()
                        .border_b_1()
                        .border_color(theme::hairline_border())
                        .bg(theme::bg_surface_raised())
                        .child(
                            widgets::capsule_tab_bar("file-tree-mode-tabs")
                                .p_0p5()
                                .gap_0p5()
                                .children(FileTreeMode::ALL.map(|mode| {
                                    let is_selected = mode == active_mode;
                                    let badge = (mode == FileTreeMode::Search)
                                        .then(|| search_badge.clone())
                                        .flatten();
                                    widgets::capsule_tab_pill(
                                        SharedString::from(format!(
                                            "file-tree-mode-{}",
                                            mode.label().to_lowercase()
                                        )),
                                        is_selected,
                                    )
                                    .px_2()
                                    .py_0p5()
                                    .child(
                                        Icon::new(match mode {
                                            FileTreeMode::Files => IconName::Folder,
                                            FileTreeMode::Search => IconName::Search,
                                        })
                                        .xsmall(),
                                    )
                                    .child(mode.label())
                                    .when_some(badge, |pill, count| {
                                        pill.child(
                                            div()
                                                .px_1()
                                                .rounded_full()
                                                .bg(theme::accent().opacity(0.18))
                                                .text_size(px(9.5))
                                                .text_color(theme::accent())
                                                .child(count),
                                        )
                                    })
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        if this.file_tree_mode != mode {
                                            this.file_tree_mode = mode;
                                            if mode == FileTreeMode::Search {
                                                window.focus(
                                                    &this.workspace_search_input.focus_handle(cx),
                                                    cx,
                                                );
                                            }
                                            cx.notify();
                                        }
                                    }))
                                })),
                        )
                        .child(widgets::kbd_hint("Ctrl+Shift+F"));

                    if active_mode == FileTreeMode::Search {
                        v_flex()
                            .id("file-tree-search-root")
                            .flex_1()
                            .min_h_0()
                            .min_w_0()
                            .size_full()
                            .child(mode_header)
                            .child(self.render_workspace_search_panel(cx))
                            .into_any_element()
                    } else {
                        use crate::sys::{sorted_children, FileTreeNode};

                    let filter_raw = self.file_tree_filter_input.read(cx).value().trim().to_string();
                    let filter_query = filter_raw.to_lowercase();
                    let hide_ignored = self.file_tree_hide_ignored;
                    let has_clipboard = self.file_tree_clipboard.is_some();

                    let mut root_node = FileTreeNode::default();
                    for (file, is_ignored) in &self.file_tree_paths {
                        if hide_ignored && *is_ignored {
                            continue;
                        }
                        if !filter_query.is_empty() && !file.to_lowercase().contains(&filter_query) {
                            continue;
                        }
                        root_node.insert(file, *is_ignored, file.ends_with('/'));
                    }
                    root_node.resolve_ignores();

                    let repo_root =
                        crate::vcs::repo_root_of(std::path::Path::new(&self.path)).to_path_buf();

                    let toolbar = h_flex()
                        .id("file-tree-toolbar")
                        .w_full()
                        .flex_wrap()
                        .px_2()
                        .py_1p5()
                        .gap_1()
                        .items_center()
                        .border_b_1()
                        .border_color(theme::hairline_border())
                        .bg(theme::glass_card())
                        .child(
                            widgets::compact_search_row(
                                Input::new(&self.file_tree_filter_input).xsmall().w_full(),
                                (!filter_query.is_empty()).then(|| {
                                    widgets::search_clear_button(
                                        "file-tree-clear-filter",
                                        "Clear file filter",
                                    )
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.file_tree_filter_input.update(cx, |s, cx| {
                                            s.set_value(String::new(), window, cx);
                                        });
                                        cx.notify();
                                    }))
                                    .into_any_element()
                                }),
                            )
                            .flex_1()
                            .min_w(px(120.0)),
                        )
                        .child(
                            h_flex()
                                .flex_none()
                                .items_center()
                                .gap_1()
                                .child(
                                    widgets::chip_button("file-tree-new-file")
                                        .tooltip(|window, cx| {
                                            Tooltip::new("New file at workspace root")
                                                .build(window, cx)
                                        })
                                        .child(Icon::new(IconName::Plus).xsmall())
                                        .child("File")
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.start_file_tree_pending_op(
                                                FileTreePendingOp::NewFile {
                                                    parent_dir: String::new(),
                                                },
                                                window,
                                                cx,
                                            );
                                        })),
                                )
                                .child(
                                    widgets::chip_button("file-tree-new-folder")
                                        .tooltip(|window, cx| {
                                            Tooltip::new("New folder at workspace root")
                                                .build(window, cx)
                                        })
                                        .child(Icon::new(IconName::Folder).xsmall())
                                        .child("Folder")
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.start_file_tree_pending_op(
                                                FileTreePendingOp::NewFolder {
                                                    parent_dir: String::new(),
                                                },
                                                window,
                                                cx,
                                            );
                                        })),
                                )
                                .child(
                                    widgets::chip_button("file-tree-collapse-all")
                                        .px_1p5()
                                        .tooltip(|window, cx| {
                                            Tooltip::new("Collapse all folders").build(window, cx)
                                        })
                                        .child(Icon::new(IconName::ChevronUp).xsmall())
                                        .on_click(cx.listener(|this, _, _window, cx| {
                                            this.file_tree_expanded.clear();
                                            this.refresh_file_tree(cx);
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    widgets::chip_button("file-tree-toggle-ignored")
                                        .px_1p5()
                                        .when(hide_ignored, |btn| {
                                            btn.border_color(theme::accent())
                                                .text_color(theme::accent())
                                        })
                                        .tooltip(move |window, cx| {
                                            Tooltip::new(if hide_ignored {
                                                "Show gitignored files"
                                            } else {
                                                "Hide gitignored files"
                                            })
                                            .build(window, cx)
                                        })
                                        .child(
                                            Icon::new(if hide_ignored {
                                                IconName::EyeOff
                                            } else {
                                                IconName::Eye
                                            })
                                            .xsmall(),
                                        )
                                        .on_click(cx.listener(|this, _, _window, cx| {
                                            this.file_tree_hide_ignored =
                                                !this.file_tree_hide_ignored;
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    widgets::chip_button("file-tree-refresh")
                                        .px_1p5()
                                        .tooltip(|window, cx| {
                                            Tooltip::new("Refresh file tree").build(window, cx)
                                        })
                                        .child(Icon::new(IconName::Redo).xsmall())
                                        .on_click(cx.listener(|this, _, _window, cx| {
                                            this.refresh_file_tree(cx);
                                            cx.notify();
                                        })),
                                ),
                        );

                    let pending_bar = self.file_tree_pending_op.as_ref().map(|op| {
                        let label = match op {
                            FileTreePendingOp::NewFile { parent_dir } => {
                                if parent_dir.is_empty() {
                                    "New File at root:".to_string()
                                } else {
                                    format!("New File in {parent_dir}/:")
                                }
                            }
                            FileTreePendingOp::NewFolder { parent_dir } => {
                                if parent_dir.is_empty() {
                                    "New Folder at root:".to_string()
                                } else {
                                    format!("New Folder in {parent_dir}/:")
                                }
                            }
                            FileTreePendingOp::Rename { target_path } => {
                                format!("Rename {target_path}:")
                            }
                        };
                        v_flex()
                            .id("file-tree-pending-op-bar")
                            .w_full()
                            .px_2()
                            .py_1p5()
                            .gap_1p5()
                            .border_b_1()
                            .border_color(theme::accent())
                            .bg(theme::bg_surface_raised())
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(theme::accent())
                                    .truncate()
                                    .child(label),
                            )
                            .child(
                                h_flex()
                                    .w_full()
                                    .gap_1p5()
                                    .items_center()
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w(px(100.0))
                                            .child(Input::new(&self.file_tree_op_input).xsmall().w_full()),
                                    )
                                    .child(
                                        text_button("file-tree-op-save", "Save").on_click(
                                            cx.listener(|this, _, window, cx| {
                                                this.commit_file_tree_pending_op(window, cx);
                                            }),
                                        ),
                                    )
                                    .child(
                                        text_button("file-tree-op-cancel", "Cancel").on_click(
                                            cx.listener(|this, _, window, cx| {
                                                this.file_tree_pending_op = None;
                                                this.file_tree_op_input.update(cx, |s, cx| {
                                                    s.set_value(String::new(), window, cx)
                                                });
                                                cx.notify();
                                            }),
                                        ),
                                    ),
                            )
                    });

                    let force_expand_all = !filter_query.is_empty();

                    fn render_node(
                        name: &str,
                        node: &FileTreeNode,
                        depth: usize,
                        cx: &mut Context<Chamber>,
                        repo_root: &std::path::PathBuf,
                        current_path: String,
                        expanded_set: &std::collections::HashSet<String>,
                        git_statuses: &std::collections::HashMap<String, crate::vcs::GitStatus>,
                        has_clipboard: bool,
                        force_expand_all: bool,
                    ) -> gpui::AnyElement {
                        let mut list = v_flex().w_full();
                        // root node has empty name and we don't render it directly
                        if name.is_empty() {
                            for (child_name, child_node) in sorted_children(node) {
                                let child_path = child_name.clone();
                                list = list.child(render_node(
                                    child_name,
                                    child_node,
                                    depth,
                                    cx,
                                    repo_root,
                                    child_path,
                                    expanded_set,
                                    git_statuses,
                                    has_clipboard,
                                    force_expand_all,
                                ));
                            }
                            return list.into_any_element();
                        }

                        let is_expanded = force_expand_all || expanded_set.contains(&current_path);

                        let git_status = git_statuses.get(&node.full_path);

                        let text_color = if node.is_ignored {
                            theme::text_muted()
                        } else {
                            match git_status {
                                Some(crate::vcs::GitStatus::Modified) => theme::git_modified(),
                                Some(crate::vcs::GitStatus::Added) => theme::git_added(),
                                Some(crate::vcs::GitStatus::Deleted) => theme::git_deleted(),
                                None => theme::text(),
                            }
                        };

                        let git_badge = if !node.is_ignored {
                            match git_status {
                                Some(crate::vcs::GitStatus::Modified) => Some(
                                    div()
                                        .text_xs()
                                        .font_weight(gpui::FontWeight::BOLD)
                                        .text_color(theme::git_modified())
                                        .child("M"),
                                ),
                                Some(crate::vcs::GitStatus::Added) => Some(
                                    div()
                                        .text_xs()
                                        .font_weight(gpui::FontWeight::BOLD)
                                        .text_color(theme::git_added())
                                        .child("+"),
                                ),
                                Some(crate::vcs::GitStatus::Deleted) => Some(
                                    div()
                                        .text_xs()
                                        .font_weight(gpui::FontWeight::BOLD)
                                        .text_color(theme::git_deleted())
                                        .child("D"),
                                ),
                                None => None,
                            }
                        } else {
                            None
                        };

                        // Stable per-path id — see the roster row: a context menu on
                        // an id-less element shares its state with every sibling.
                        let row = h_flex()
                            .id(SharedString::from(format!("tree-row-{}", node.full_path)))
                            .w_full()
                            .px_2()
                            .py_1()
                            .pl(gpui::px(depth as f32 * 12.0 + 8.0))
                            .rounded_sm()
                            .hover(|s| s.bg(theme::bg_surface_raised()))
                            .cursor_pointer()
                            .justify_between()
                            .items_center()
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap_1p5()
                                    .min_w_0()
                                    .child(if node.is_file {
                                        div().w(px(12.0)).flex_none().into_any_element()
                                    } else {
                                        Icon::new(if is_expanded {
                                            IconName::ChevronDown
                                        } else {
                                            IconName::ChevronRight
                                        })
                                        .xsmall()
                                        .text_color(theme::text_muted())
                                        .flex_none()
                                        .into_any_element()
                                    })
                                    .child(if node.is_file {
                                        let icon_path = crate::symbols::file_icon_path(&node.full_path);
                                        let mut el = gpui::img(icon_path)
                                            .size_3p5()
                                            .flex_none();
                                        if node.is_ignored {
                                            el = el.opacity(0.4);
                                        }
                                        el.into_any_element()
                                    } else {
                                        let folder_name = std::path::Path::new(&node.full_path)
                                            .file_name()
                                            .and_then(|f| f.to_str())
                                            .unwrap_or(&name);
                                        let icon_path = crate::symbols::folder_icon_path(folder_name, is_expanded);
                                        let mut el = gpui::img(icon_path)
                                            .size_3p5()
                                            .flex_none();
                                        if node.is_ignored {
                                            el = el.opacity(0.4);
                                        }
                                        el.into_any_element()
                                    })
                                    .child(
                                        div()
                                            .text_color(text_color)
                                            .font_family(cx.theme().mono_font_family.clone())
                                            .text_size(cx.theme().mono_font_size)
                                            .truncate()
                                            .child(name.to_string()),
                                    ),
                            )
                            .children(git_badge);

                        if node.is_file {
                            let file_name = node.full_path.clone();
                            let file_path = node.full_path.clone();
                            let on_dbl_click = cx.listener(
                                move |this, event: &gpui::MouseDownEvent, _window, cx| {
                                    if event.button == gpui::MouseButton::Left
                                        && event.click_count == 2
                                    {
                                        this.open_workspace_file_in_background(
                                            file_name.clone(),
                                            false,
                                            cx,
                                        );
                                    }
                                },
                            );

                            let path_clone = file_path.clone();
                            let parent_dir = std::path::Path::new(&file_path)
                                .parent()
                                .map(|p| p.to_string_lossy().replace('\\', "/"))
                                .unwrap_or_default();
                            let view = cx.entity().clone();

                            list = list.child(
                                row.on_mouse_down(gpui::MouseButton::Left, on_dbl_click)
                                    .context_menu(move |mut menu, _, _| {
                                        let actions: Vec<(&str, ContextMenuAction)> = vec![
                                            ("Open File", ContextMenuAction::OpenFile(path_clone.clone())),
                                            ("Open in Editor", ContextMenuAction::OpenInEditor(path_clone.clone())),
                                            ("Open in Folder", ContextMenuAction::OpenInFolder(path_clone.clone())),
                                            ("Mention @path in Chat", ContextMenuAction::InsertFileMention(path_clone.clone())),
                                            ("Copy Path", ContextMenuAction::CopyPath(path_clone.clone())),
                                            ("Copy Relative Path", ContextMenuAction::CopyRelativePath(path_clone.clone())),
                                            ("New File…", ContextMenuAction::NewFileIn(parent_dir.clone())),
                                            ("New Folder…", ContextMenuAction::NewFolderIn(parent_dir.clone())),
                                            ("Copy", ContextMenuAction::CopyFileItem(path_clone.clone())),
                                            ("Cut", ContextMenuAction::CutFileItem(path_clone.clone())),
                                        ];
                                        for (label, act) in actions {
                                            let v = view.clone();
                                            menu = menu.item(PopupMenuItem::new(label).on_click(
                                                move |_, window, cx| {
                                                    let a = act.clone();
                                                    v.update(cx, |this, cx| {
                                                        this.handle_file_tree_context_action(a, window, cx);
                                                    });
                                                    window.refresh();
                                                },
                                            ));
                                        }
                                        if has_clipboard {
                                            let v = view.clone();
                                            let dest = parent_dir.clone();
                                            menu = menu.item(PopupMenuItem::new("Paste").on_click(
                                                move |_, window, cx| {
                                                    v.update(cx, |this, cx| {
                                                        this.handle_file_tree_context_action(
                                                            ContextMenuAction::PasteFileItem(dest.clone()),
                                                            window,
                                                            cx,
                                                        );
                                                    });
                                                    window.refresh();
                                                },
                                            ));
                                        }
                                        let tail_actions: Vec<(&str, ContextMenuAction)> = vec![
                                            ("Duplicate", ContextMenuAction::DuplicateFileItem(path_clone.clone())),
                                            ("Rename…", ContextMenuAction::RenameFileItem(path_clone.clone())),
                                            ("Delete", ContextMenuAction::DeleteFileItem(path_clone.clone())),
                                        ];
                                        for (label, act) in tail_actions {
                                            let v = view.clone();
                                            menu = menu.item(PopupMenuItem::new(label).on_click(
                                                move |_, window, cx| {
                                                    let a = act.clone();
                                                    v.update(cx, |this, cx| {
                                                        this.handle_file_tree_context_action(a, window, cx);
                                                    });
                                                    window.refresh();
                                                },
                                            ));
                                        }
                                        menu
                                    }),
                            );
                        } else {
                            let toggle_path = current_path.clone();
                            let on_click = cx.listener(
                                move |this, event: &gpui::MouseDownEvent, _window, cx| {
                                    if event.button == gpui::MouseButton::Left {
                                        if this.file_tree_expanded.contains(&toggle_path) {
                                            this.file_tree_expanded.remove(&toggle_path);
                                        } else {
                                            this.file_tree_expanded.insert(toggle_path.clone());
                                        }
                                        this.refresh_file_tree(cx);
                                        cx.notify();
                                    }
                                },
                            );

                            let folder_path = node.full_path.clone();
                            let view = cx.entity().clone();

                            list = list.child(
                                row.on_mouse_down(gpui::MouseButton::Left, on_click)
                                    .context_menu(move |mut menu, _, _| {
                                        let actions: Vec<(&str, ContextMenuAction)> = vec![
                                            ("New File…", ContextMenuAction::NewFileIn(folder_path.clone())),
                                            ("New Folder…", ContextMenuAction::NewFolderIn(folder_path.clone())),
                                            ("Open in Editor", ContextMenuAction::OpenInEditor(folder_path.clone())),
                                            ("Open in Folder", ContextMenuAction::OpenInFolder(folder_path.clone())),
                                            ("Mention @path in Chat", ContextMenuAction::InsertFileMention(folder_path.clone())),
                                            ("Copy Path", ContextMenuAction::CopyPath(folder_path.clone())),
                                            ("Copy Relative Path", ContextMenuAction::CopyRelativePath(folder_path.clone())),
                                            ("Copy", ContextMenuAction::CopyFileItem(folder_path.clone())),
                                            ("Cut", ContextMenuAction::CutFileItem(folder_path.clone())),
                                        ];
                                        for (label, act) in actions {
                                            let v = view.clone();
                                            menu = menu.item(PopupMenuItem::new(label).on_click(
                                                move |_, window, cx| {
                                                    let a = act.clone();
                                                    v.update(cx, |this, cx| {
                                                        this.handle_file_tree_context_action(a, window, cx);
                                                    });
                                                    window.refresh();
                                                },
                                            ));
                                        }
                                        if has_clipboard {
                                            let v = view.clone();
                                            let dest = folder_path.clone();
                                            menu = menu.item(PopupMenuItem::new("Paste").on_click(
                                                move |_, window, cx| {
                                                    v.update(cx, |this, cx| {
                                                        this.handle_file_tree_context_action(
                                                            ContextMenuAction::PasteFileItem(dest.clone()),
                                                            window,
                                                            cx,
                                                        );
                                                    });
                                                    window.refresh();
                                                },
                                            ));
                                        }
                                        let tail_actions: Vec<(&str, ContextMenuAction)> = vec![
                                            ("Duplicate", ContextMenuAction::DuplicateFileItem(folder_path.clone())),
                                            ("Rename…", ContextMenuAction::RenameFileItem(folder_path.clone())),
                                            ("Delete", ContextMenuAction::DeleteFileItem(folder_path.clone())),
                                        ];
                                        for (label, act) in tail_actions {
                                            let v = view.clone();
                                            menu = menu.item(PopupMenuItem::new(label).on_click(
                                                move |_, window, cx| {
                                                    let a = act.clone();
                                                    v.update(cx, |this, cx| {
                                                        this.handle_file_tree_context_action(a, window, cx);
                                                    });
                                                    window.refresh();
                                                },
                                            ));
                                        }
                                        menu
                                    }),
                            );

                            if is_expanded {
                                for (child_name, child_node) in sorted_children(node) {
                                    let child_path = format!("{}/{}", current_path, child_name);
                                    list = list.child(render_node(
                                        child_name,
                                        child_node,
                                        depth + 1,
                                        cx,
                                        repo_root,
                                        child_path,
                                        expanded_set,
                                        git_statuses,
                                        has_clipboard,
                                        force_expand_all,
                                    ));
                                }
                            }
                        }
                        list.into_any_element()
                    }

                    let tree_body: gpui::AnyElement = if root_node.children.is_empty() {
                        if !filter_query.is_empty() {
                            widgets::empty_state(
                                Some(IconName::Search),
                                "No matching files",
                                format!("No workspace files match \"{filter_raw}\"."),
                            )
                            .child(
                                widgets::chip_button("file-tree-empty-clear-filter")
                                    .mt_1()
                                    .child(Icon::new(IconName::Close).xsmall())
                                    .child("Clear Filter")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.file_tree_filter_input.update(cx, |s, cx| {
                                            s.set_value(String::new(), window, cx);
                                        });
                                        cx.notify();
                                    })),
                            )
                            .into_any_element()
                        } else if hide_ignored && !self.file_tree_paths.is_empty() {
                            widgets::empty_state(
                                Some(IconName::EyeOff),
                                "Ignored files hidden",
                                "Toggle ignored files visibility to inspect hidden workspace entries.",
                            )
                            .child(
                                widgets::chip_button("file-tree-empty-show-ignored")
                                    .mt_1()
                                    .child(Icon::new(IconName::Eye).xsmall())
                                    .child("Show Ignored")
                                    .on_click(cx.listener(|this, _, _window, cx| {
                                        this.file_tree_hide_ignored = false;
                                        cx.notify();
                                    })),
                            )
                            .into_any_element()
                        } else {
                            widgets::empty_state(
                                Some(IconName::Folder),
                                "No files found",
                                "No workspace files are currently available in this directory.",
                            )
                            .into_any_element()
                        }
                    } else {
                        render_node(
                            "",
                            &root_node,
                            0,
                            cx,
                            &repo_root,
                            String::new(),
                            &self.file_tree_expanded,
                            &self.git_statuses,
                            has_clipboard,
                            force_expand_all,
                        )
                    };

                    v_flex()
                        .id("file-tree-list")
                        .flex_1()
                        .min_h_0()
                        .min_w_0()
                        .size_full()
                        .child(mode_header)
                        .child(toolbar)
                        .when_some(pending_bar, |v, bar| v.child(bar))
                        .child(
                            div()
                                .flex_1()
                                .min_h_0()
                                .min_w_0()
                                .relative()
                                .child(
                                    div()
                                        .id("file-tree-scroll-content")
                                        .size_full()
                                        .overflow_y_scroll()
                                        .track_scroll(&self.file_tree_scroll)
                                        .p_2()
                                        .pb_8()
                                        .child(tree_body),
                                )
                                .child(
                                    div().absolute().top_0().bottom_0().right_0().child(
                                        Scrollbar::vertical(&self.file_tree_scroll)
                                            .mode(ScrollbarMode::Always),
                                    ),
                                ),
                        )
                        .into_any_element()
                    }
                }
            }
            RightRailTab::Git => self.git_tab_content(cx).into_any_element(),
            RightRailTab::Mission => {
                let selected_subtab = self.mission_subtab;
                let working_task_count = self
                    .view
                    .tasks
                    .iter()
                    .filter(|t| t.state == crate::model::TaskState::Working)
                    .count()
                    + model::tasks::live_rows_from_activities(&self.last_gate_activities).len();

                let mission_subtabs = widgets::capsule_tab_bar("mission-capsule-subtabs").children(
                    MissionSubtab::ALL.map(|t| {
                        let is_selected = t.index() == selected_subtab.index();
                        let ix = t.index();
                        let active_gate_count = self
                            .gate_streams
                            .values()
                            .filter(|s| s.active)
                            .count();
                        let failed_gate_count = self
                            .gate_streams
                            .values()
                            .filter(|s| !s.active && s.last_verdict == Some(false))
                            .count();
                        let label = if t == MissionSubtab::Tasks && working_task_count > 0 {
                            format!("{} ({working_task_count})", t.label())
                        } else if t == MissionSubtab::Gate && active_gate_count > 0 {
                            format!("{} ({active_gate_count} running)", t.label())
                        } else if t == MissionSubtab::Gate && failed_gate_count > 0 {
                            format!("{} ({failed_gate_count} failed)", t.label())
                        } else if t == MissionSubtab::Artifacts && !self.cached_artifacts.is_empty() {
                            format!("{} ({})", t.label(), self.cached_artifacts.len())
                        } else {
                            t.label().to_string()
                        };
                        widgets::capsule_tab_pill(("mission-subtab-pill", ix), is_selected)
                            .child(label)
                            .on_click(cx.listener(move |this, _, _window, cx| {
                                this.mission_subtab = MissionSubtab::from_index(ix);
                                if this.mission_subtab == MissionSubtab::Plan {
                                    this.refresh_mission_plan(cx);
                                }
                                cx.notify();
                            }))
                    }),
                );

                let mission_body: gpui::AnyElement = match selected_subtab {
                    MissionSubtab::Plan => {
                        let repo = crate::vcs::repo_root_of(&self.path).to_path_buf();

                // The active plan is the plan tracked by Chamber reload, or resolved from
                // recent field messages and `.hadron/docs/plans/` directory scan.
                let active_plan_path = self.last_plan_path.clone().or_else(|| {
                    crate::app::reload::resolve_active_plan_with_plans(
                        &repo,
                        &self.view.messages,
                        &self.cached_plan_paths,
                    )
                });

                // Resolve the referenced plan to its cached in-memory content (preloaded off the UI thread).
                let resolved = active_plan_path.and_then(|rel_path| {
                    self.cached_active_plan_content
                        .as_ref()
                        .filter(|(cached_rel, _)| cached_rel == &rel_path)
                        .map(|(_, cached_body)| (rel_path, cached_body.clone()))
                });

                let plan_element = match resolved {
                    Some((rel_path, content)) => {
                        let cached_dag = self.resolve_cached_plan_dag(&content);
                        let (total, landed_count, branch_count, _) = cached_dag.progress.clone();
                        let completed = landed_count + branch_count;
                        let frac = if total > 0 {
                            completed as f32 / total as f32
                        } else {
                            0.0
                        };
                        let pct = (frac * 100.0).round() as usize;

                        let mut list = v_flex().gap_3().p_3().pb_16().w_full().min_w_0();
                        list = list.child(self.breadcrumb_bar_for_plan(&rel_path, &content, cx));

                        // Sibling and suite plans across .hadron/docs/plans/
                        let dropdown_items = crate::app::reload::build_plan_dropdown_items(
                            &self.cached_plan_paths,
                            &rel_path,
                        );

                        // Header card with plan path, sibling switcher, and progress
                        let mut header_card = v_flex()
                            .w_full()
                            .p_3()
                            .rounded_lg()
                            .bg(theme::glass_card())
                            .border_1()
                            .border_color(theme::hairline_border())
                            .gap_2p5();

                        let progress_badge_text = if branch_count > 0 {
                            format!("{landed_count} Landed · {branch_count} In Branch / {total} Total")
                        } else if completed == total && total > 0 {
                            format!("{completed}/{total} Complete (100%)")
                        } else {
                            format!("{completed}/{total} Complete ({pct}%)")
                        };

                        let title_row = h_flex()
                            .justify_between()
                            .items_center()
                            .gap_2()
                            .w_full()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(gpui::FontWeight::BOLD)
                                    .text_color(theme::text())
                                    .child("Implementation Plan"),
                            )
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap_1p5()
                                    .child(
                                        div()
                                            .px_2()
                                            .py_0p5()
                                            .rounded_full()
                                            .bg(theme::bg_base())
                                            .border_1()
                                            .border_color(if landed_count == total && total > 0 {
                                                theme::success().opacity(0.45).into()
                                            } else if branch_count > 0 {
                                                theme::info().opacity(0.45).into()
                                            } else {
                                                theme::glass_highlight()
                                            })
                                            .text_xs()
                                            .font_weight(gpui::FontWeight::BOLD)
                                            .text_color(if landed_count == total && total > 0 {
                                                theme::success()
                                            } else if branch_count > 0 {
                                                theme::info()
                                            } else {
                                                theme::accent()
                                            })
                                            .child(progress_badge_text),
                                    )
                                    .child(
                                        widgets::chip_button("mission-plan-refresh-btn")
                                            .px_1p5()
                                            .py_1()
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.refresh_mission_plan(cx);
                                            }))
                                            .child(Icon::new(IconName::Redo).xsmall()),
                                    ),
                            );

                        let path_row = div()
                            .w_full()
                            .min_w_0()
                            .child(
                                div()
                                    .px_2()
                                    .py_0p5()
                                    .rounded_md()
                                    .bg(theme::bg_base())
                                    .border_1()
                                    .border_color(theme::hairline_border())
                                    .text_xs()
                                    .font_family(cx.theme().mono_font_family.clone())
                                    .text_color(theme::text_muted())
                                    .truncate()
                                    .child(rel_path.clone()),
                            );

                        header_card = header_card.child(title_row).child(path_row);

                        let current_label = dropdown_items
                            .iter()
                            .find_map(|item| match item {
                                crate::app::reload::PlanDropdownItem::Plan { label, is_active: true, .. } => {
                                    Some(label.clone())
                                }
                                _ => None,
                            })
                            .unwrap_or_else(|| {
                                let p = std::path::Path::new(&rel_path);
                                let fname = p.file_name().and_then(|f| f.to_str()).unwrap_or("master.md");
                                crate::app::reload::format_plan_step_label(fname)
                            });

                        let total_selectable_plans = dropdown_items
                            .iter()
                            .filter(|item| matches!(item, crate::app::reload::PlanDropdownItem::Plan { .. }))
                            .count();

                        if total_selectable_plans > 1 {
                            let view = cx.entity().clone();
                            let current_btn_label = current_label.clone();
                            let items = dropdown_items.clone();

                            let select_button = Button::new("plan-select-dropdown")
                                .w_full()
                                .ghost()
                                .child(
                                    h_flex()
                                        .w_full()
                                        .min_w_0()
                                        .justify_between()
                                        .items_center()
                                        .gap_2()
                                        .child(
                                            h_flex()
                                                .min_w_0()
                                                .flex_1()
                                                .items_center()
                                                .gap_2()
                                                .child(
                                                    Icon::new(IconName::Folder)
                                                        .xsmall()
                                                        .flex_shrink_0()
                                                        .text_color(theme::accent()),
                                                )
                                                .child(
                                                    div()
                                                        .min_w_0()
                                                        .truncate()
                                                        .text_xs()
                                                        .font_weight(gpui::FontWeight::SEMIBOLD)
                                                        .text_color(theme::text())
                                                        .child(format!("Plan: {current_btn_label}")),
                                                ),
                                        )
                                        .child(
                                            Icon::new(IconName::ChevronDown)
                                                .xsmall()
                                                .flex_shrink_0()
                                                .text_color(theme::text_muted()),
                                        ),
                                )
                                .dropdown_menu(move |mut menu, _, _cx| {
                                    menu = menu
                                        .scrollable(true)
                                        .max_h(px(420.0))
                                        .min_w(px(340.0))
                                        .max_w(px(600.0));

                                    for item in &items {
                                        match item {
                                            crate::app::reload::PlanDropdownItem::Header(title) => {
                                                menu = menu.item(PopupMenuItem::label(title.clone()));
                                            }
                                            crate::app::reload::PlanDropdownItem::Separator => {
                                                menu = menu.separator();
                                            }
                                            crate::app::reload::PlanDropdownItem::Plan { label, rel_path, is_active } => {
                                                let is_sel = *is_active;
                                                let target = rel_path.clone();
                                                let view_click = view.clone();
                                                menu = menu.item(
                                                    PopupMenuItem::new(label.clone())
                                                        .checked(is_sel)
                                                        .on_click(
                                                            move |_, window, cx| {
                                                                view_click.update(cx, |this, cx| {
                                                                    this.last_plan_path = Some(target.clone());
                                                                    this.manual_plan_override_at_message_len = Some(this.view.messages.len());
                                                                    this.update_active_plan();
                                                                    this.refresh_mission_plan(cx);
                                                                    cx.notify();
                                                                });
                                                                window.refresh();
                                                            },
                                                        ),
                                                );
                                            }
                                        }
                                    }
                                    menu
                                });

                            header_card = header_card.child(select_button);
                        }

                        let progress_fill = if landed_count == total && total > 0 {
                            theme::success().opacity(0.85)
                        } else if branch_count > 0 {
                            theme::info().opacity(0.85)
                        } else {
                            theme::accent().opacity(0.85)
                        };
                        header_card = header_card.child(progress_meter(frac, progress_fill));
                        list = list.child(header_card);

                        // Optional Plan Overview prose card
                        if let Some(overview_text) = parse_plan_overview(&content) {
                            if !overview_text.is_empty() {
                                let is_collapsed = self.plan_overview_collapsed;
                                let header_row = h_flex()
                                    .id("plan-overview-toggle")
                                    .w_full()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .gap_2()
                                    .items_center()
                                    .justify_between()
                                    .p_2p5()
                                    .rounded_lg()
                                    .bg(theme::bg_surface())
                                    .border_1()
                                    .border_color(theme::glass_highlight())
                                    .cursor_pointer()
                                    .hover(|s| s.bg(theme::bg_elevated()))
                                    .on_click(cx.listener(|this, _, _window, cx| {
                                        this.plan_overview_collapsed = !this.plan_overview_collapsed;
                                        cx.notify();
                                    }))
                                    .child(
                                        h_flex()
                                            .flex_1()
                                            .min_w_0()
                                            .overflow_hidden()
                                            .gap_2()
                                            .items_center()
                                            .child(
                                                Icon::new(if is_collapsed {
                                                    IconName::ChevronRight
                                                } else {
                                                    IconName::ChevronDown
                                                })
                                                .small()
                                                .text_color(theme::text_muted()),
                                            )
                                            .child(
                                                Icon::new(IconName::Info)
                                                    .small()
                                                    .text_color(theme::accent()),
                                            )
                                            .child(
                                                div()
                                                    .font_weight(gpui::FontWeight::BOLD)
                                                    .text_sm()
                                                    .text_color(theme::text())
                                                    .truncate()
                                                    .child("Plan Overview & Objectives"),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .flex_shrink_0()
                                            .px_2()
                                            .py_0p5()
                                            .rounded_full()
                                            .bg(theme::bg_base())
                                            .border_1()
                                            .border_color(theme::glass_highlight())
                                            .text_xs()
                                            .font_weight(gpui::FontWeight::MEDIUM)
                                            .text_color(theme::text_muted())
                                            .child("Overview"),
                                    );

                                let mut overview_container = v_flex().w_full().min_w_0().gap_2().child(header_row);

                                if !is_collapsed {
                                    let body = div()
                                        .w_full()
                                        .min_w_0()
                                        .p_3()
                                        .rounded_lg()
                                        .bg(theme::glass_card())
                                        .border_1()
                                        .border_color(theme::glass_highlight())
                                        .text_xs()
                                        .text_color(theme::text_muted())
                                        .line_height(gpui::relative(1.4))
                                        .child(overview_text);
                                    overview_container = overview_container.child(body);
                                }
                                list = list.child(overview_container);
                            }
                        }

                        // Interactive Plan DAG & Wave Visualizer
                        list = list.child(self.plan_dag_visualizer(&content, cx));

                        // Task groups checklist
                        let task_groups = cached_dag.task_groups;
                        for (task_name, steps) in task_groups {
                            if steps.is_empty() {
                                continue;
                            }
                            let is_collapsed = self.plan_collapsed_tasks.contains(&task_name);
                            let name_clone = task_name.clone();

                            let header_title = if task_name.is_empty() {
                                "Task Checklist".to_string()
                            } else {
                                task_name.clone()
                            };

                            let id_str = if task_name.is_empty() {
                                "task-header-general".to_string()
                            } else {
                                format!("task-header-{}", task_name.replace(['/', '.', '-', ' ', ':', '&'], "_"))
                            };

                            let done_count = steps.iter().filter(|(_, s)| s.is_completed()).count();
                            let landed_step_count = steps.iter().filter(|(_, s)| s.is_main_landed()).count();
                            let branch_step_count = steps.iter().filter(|(_, s)| s.is_branch_completed()).count();
                            let total_count = steps.len();
                            let all_landed = landed_step_count == total_count;

                            let status_badge = if all_landed {
                                div()
                                    .flex_shrink_0()
                                    .px_2()
                                    .py_0p5()
                                    .rounded_full()
                                    .bg(theme::bg_base())
                                    .border_1()
                                    .border_color(theme::success().opacity(0.45))
                                    .text_xs()
                                    .font_weight(gpui::FontWeight::BOLD)
                                    .text_color(theme::success())
                                    .child(format!("{landed_step_count}/{total_count} Complete"))
                                    .into_any_element()
                            } else if branch_step_count > 0 {
                                div()
                                    .flex_shrink_0()
                                    .px_2()
                                    .py_0p5()
                                    .rounded_full()
                                    .bg(theme::bg_base())
                                    .border_1()
                                    .border_color(theme::info().opacity(0.45))
                                    .text_xs()
                                    .font_weight(gpui::FontWeight::BOLD)
                                    .text_color(theme::info())
                                    .child(format!("{done_count}/{total_count} In Branch"))
                                    .into_any_element()
                            } else {
                                div()
                                    .flex_shrink_0()
                                    .px_2()
                                    .py_0p5()
                                    .rounded_full()
                                    .bg(theme::bg_base())
                                    .border_1()
                                    .border_color(theme::hairline_border())
                                    .text_xs()
                                    .font_weight(gpui::FontWeight::BOLD)
                                    .text_color(theme::accent())
                                    .child(format!("{done_count}/{total_count} Tasks"))
                                    .into_any_element()
                            };

                            let header = h_flex()
                                .id(gpui::SharedString::from(id_str))
                                .w_full()
                                .min_w_0()
                                .overflow_hidden()
                                .gap_2()
                                .items_center()
                                .justify_between()
                                .p_2p5()
                                .rounded_lg()
                                .bg(if all_landed { theme::bg_surface() } else { theme::bg_elevated() })
                                .border_1()
                                .border_color(theme::glass_highlight())
                                .cursor_pointer()
                                .hover(|s| s.bg(theme::bg_elevated()))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if this.plan_collapsed_tasks.contains(&name_clone) {
                                        this.plan_collapsed_tasks.remove(&name_clone);
                                    } else {
                                        this.plan_collapsed_tasks.insert(name_clone.clone());
                                    }
                                    cx.notify();
                                }))
                                .child(
                                    h_flex()
                                        .flex_1()
                                        .min_w_0()
                                        .overflow_hidden()
                                        .gap_2()
                                        .items_center()
                                        .child(
                                            Icon::new(if is_collapsed {
                                                IconName::ChevronRight
                                            } else {
                                                IconName::ChevronDown
                                            })
                                            .small()
                                            .text_color(theme::text_muted()),
                                        )
                                        .child(
                                            div()
                                                .font_weight(gpui::FontWeight::BOLD)
                                                .text_sm()
                                                .text_color(theme::text())
                                                .truncate()
                                                .child(header_title),
                                        ),
                                )
                                .child(status_badge);

                            let mut task_container = v_flex().w_full().min_w_0().gap_2().child(header);

                            if !is_collapsed {
                                let mut steps_list = v_flex()
                                    .w_full()
                                    .min_w_0()
                                    .gap_1p5()
                                    .p_2p5()
                                    .rounded_lg()
                                    .bg(theme::glass_card())
                                    .border_1()
                                    .border_color(theme::glass_highlight());

                                for (step_desc, status) in steps {
                                    let marker = match status {
                                        StepStatus::MainLanded => {
                                            Icon::new(IconName::CircleCheck)
                                                .small()
                                                .text_color(theme::success())
                                                .into_any_element()
                                        }
                                        StepStatus::BranchCompleted => {
                                            Icon::new(IconName::CircleCheck)
                                                .small()
                                                .text_color(theme::info())
                                                .into_any_element()
                                        }
                                        StepStatus::Pending => {
                                            div()
                                                .size(px(14.0))
                                                .flex_shrink_0()
                                                .mt(px(2.0))
                                                .rounded_full()
                                                .border_1()
                                                .border_color(theme::text_muted())
                                                .into_any_element()
                                        }
                                    };

                                    let text_color = match status {
                                        StepStatus::MainLanded => theme::text_muted(),
                                        StepStatus::BranchCompleted => theme::text(),
                                        StepStatus::Pending => theme::text(),
                                    };

                                    steps_list = steps_list.child(
                                        h_flex()
                                            .w_full()
                                            .min_w_0()
                                            .gap_2()
                                            .items_start()
                                            .child(marker)
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .text_sm()
                                                    .text_color(text_color)
                                                    .child(step_desc),
                                            ),
                                    );
                                }
                                task_container = task_container.child(steps_list);
                            }

                            list = list.child(task_container);
                        }
                        list.into_any_element()
                    }
                    None => {
                        let dropdown_items = crate::app::reload::build_plan_dropdown_items(
                            &self.cached_plan_paths,
                            "",
                        );
                        let total_selectable_plans = dropdown_items
                            .iter()
                            .filter(|item| matches!(item, crate::app::reload::PlanDropdownItem::Plan { .. }))
                            .count();

                        if total_selectable_plans > 0 {
                            let view = cx.entity().clone();
                            let items = dropdown_items.clone();

                            let select_button = Button::new("plan-select-dropdown-empty")
                                .w_full()
                                .ghost()
                                .child(
                                    h_flex()
                                        .w_full()
                                        .min_w_0()
                                        .justify_between()
                                        .items_center()
                                        .gap_2()
                                        .child(
                                            h_flex()
                                                .min_w_0()
                                                .flex_1()
                                                .items_center()
                                                .gap_2()
                                                .child(
                                                    Icon::new(IconName::Folder)
                                                        .xsmall()
                                                        .flex_shrink_0()
                                                        .text_color(theme::accent()),
                                                )
                                                .child(
                                                    div()
                                                        .min_w_0()
                                                        .truncate()
                                                        .text_xs()
                                                        .font_weight(gpui::FontWeight::SEMIBOLD)
                                                        .text_color(theme::text())
                                                        .child("Select an Implementation Plan…"),
                                                ),
                                        )
                                        .child(
                                            Icon::new(IconName::ChevronDown)
                                                .xsmall()
                                                .flex_shrink_0()
                                                .text_color(theme::text_muted()),
                                        ),
                                )
                                .dropdown_menu(move |mut menu, _, _cx| {
                                    menu = menu
                                        .scrollable(true)
                                        .max_h(px(420.0))
                                        .min_w(px(340.0))
                                        .max_w(px(600.0));

                                    for item in &items {
                                        match item {
                                            crate::app::reload::PlanDropdownItem::Header(title) => {
                                                menu = menu.item(PopupMenuItem::label(title.clone()));
                                            }
                                            crate::app::reload::PlanDropdownItem::Separator => {
                                                menu = menu.separator();
                                            }
                                            crate::app::reload::PlanDropdownItem::Plan { label, rel_path, is_active } => {
                                                let is_sel = *is_active;
                                                let target = rel_path.clone();
                                                let view_click = view.clone();
                                                menu = menu.item(
                                                    PopupMenuItem::new(label.clone())
                                                        .checked(is_sel)
                                                        .on_click(
                                                            move |_, window, cx| {
                                                                view_click.update(cx, |this, cx| {
                                                                    this.last_plan_path = Some(target.clone());
                                                                    this.manual_plan_override_at_message_len = Some(this.view.messages.len());
                                                                    this.update_active_plan();
                                                                    this.refresh_mission_plan(cx);
                                                                    cx.notify();
                                                                });
                                                                window.refresh();
                                                            },
                                                        ),
                                                );
                                            }
                                        }
                                    }
                                    menu
                                });

                            v_flex()
                                .gap_3()
                                .p_3()
                                .w_full()
                                .min_w_0()
                                .child(
                                    v_flex()
                                        .w_full()
                                        .p_3()
                                        .rounded_lg()
                                        .bg(theme::bg_surface())
                                        .border_1()
                                        .border_color(theme::glass_highlight())
                                        .gap_2p5()
                                        .child(
                                            div()
                                                .text_sm()
                                                .font_weight(gpui::FontWeight::BOLD)
                                                .text_color(theme::text())
                                                .child("Select Implementation Plan"),
                                        )
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(theme::text_muted())
                                                .child("Choose an existing plan from the workspace below:"),
                                        )
                                        .child(select_button),
                                )
                                .into_any_element()
                        } else {
                            div()
                                .p_4()
                                .text_color(theme::text_muted())
                                .child("No active implementation plan referenced in the field yet.")
                                .into_any_element()
                        }
                    }
                };

                        div()
                            .flex_1()
                            .min_h_0()
                            .size_full()
                            .w_full()
                            .min_w_0()
                            .relative()
                            .child(
                                div()
                                    .id("plan-scroll")
                                    .size_full()
                                    .w_full()
                                    .min_w_0()
                                    .overflow_y_scroll()
                                    .track_scroll(&self.plan_scroll)
                                    .text_sm()
                                    .text_color(theme::text())
                                    .child(plan_element),
                            )
                            .child(
                                div().absolute().top_0().bottom_0().right_0().child(
                                    Scrollbar::vertical(&self.plan_scroll)
                                        .mode(ScrollbarMode::Always),
                                ),
                            )
                            .into_any_element()
                    }
                    MissionSubtab::Tasks => {
                        let render_now = chrono::Utc::now();
                        let repo_root = crate::vcs::repo_root_of(&self.path).to_path_buf();
                        let schedule_reg = &self.cached_schedule_registry;
                        let enabled_schedules = schedule_reg.jobs.iter().filter(|j| j.enabled).count();
                        let total_schedules = schedule_reg.jobs.len();

                        let mut schedules_card = v_flex()
                            .w_full()
                            .p_2p5()
                            .gap_2()
                            .rounded_lg()
                            .bg(theme::glass_card())
                            .border_1()
                            .border_color(theme::hairline_border())
                            .child(
                                h_flex()
                                    .w_full()
                                    .items_center()
                                    .justify_between()
                                    .child(
                                        h_flex()
                                            .items_center()
                                            .gap_2()
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .font_weight(gpui::FontWeight::BOLD)
                                                    .text_color(theme::text())
                                                    .child("Scheduled Tasks"),
                                            )
                                            .child(
                                                div()
                                                    .px_1p5()
                                                    .py_0p5()
                                                    .rounded_full()
                                                    .bg(theme::bg_surface_raised())
                                                    .text_xs()
                                                    .text_color(theme::text_muted())
                                                    .child(format!("{enabled_schedules}/{total_schedules} active")),
                                            ),
                                    )
                                    .child(
                                        widgets::chip_button("mission-manage-schedules-btn")
                                            .bg(theme::accent_soft())
                                            .border_color(theme::accent().opacity(0.45))
                                            .text_color(theme::accent())
                                            .hover(|s| s.opacity(0.85))
                                            .child(if total_schedules == 0 { "+ Add Schedule" } else { "Manage" })
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.settings_open = true;
                                                this.select_settings_target(
                                                    crate::app::providers::SettingsTarget::Schedules,
                                                    window,
                                                    cx,
                                                );
                                            })),
                                    ),
                            );

                        if schedule_reg.jobs.is_empty() {
                            schedules_card = schedules_card.child(
                                div()
                                    .text_xs()
                                    .text_color(theme::text_muted())
                                    .child("No scheduled tasks configured (.hadron/schedules/schedules.json)."),
                            );
                        } else {
                            let mut sched_rows = v_flex().gap_1p5().w_full();
                            for (idx, job) in schedule_reg.jobs.iter().enumerate() {
                                let job_id = job.id.clone();
                                let freq_str = hadron_lattice::describe_cron(&job.cron);
                                let cron_str = job.cron.clone();
                                let target_str = job.target.clone();
                                let enabled = job.enabled;
                                let due = self
                                    .cached_schedule_due_statuses
                                    .get(&job.id)
                                    .cloned()
                                    .unwrap_or(hadron_lattice::DueStatus::NotDue);
                                let (status_text, status_color) = if !enabled {
                                    ("Disabled", theme::text_muted())
                                } else {
                                    match due {
                                        hadron_lattice::DueStatus::MissingTask { .. } => ("Missing TASK.md", theme::error()),
                                        hadron_lattice::DueStatus::OverdueAsk { .. } => ("Overdue", theme::warning()),
                                        hadron_lattice::DueStatus::Due { .. } => ("Due Now", theme::accent()),
                                        hadron_lattice::DueStatus::NotDue => ("Enabled", theme::success()),
                                    }
                                };
                                let last_run = job
                                    .last_run_at
                                    .map(|t| format!("Last run: {} UTC", t.format("%Y-%m-%d %H:%M")))
                                    .unwrap_or_else(|| "Last run: Never".to_string());

                                let run_id = job_id.clone();
                                let run_root = repo_root.clone();
                                let tog_id = job_id.clone();
                                let tog_root = repo_root.clone();

                                sched_rows = sched_rows.child(
                                    v_flex()
                                        .id(("mission-schedule-row", idx))
                                        .w_full()
                                        .gap_1()
                                        .p_2()
                                        .rounded_md()
                                        .bg(theme::bg_elevated())
                                        .border_1()
                                        .border_color(theme::hairline_border())
                                        .child(
                                            h_flex()
                                                .w_full()
                                                .items_center()
                                                .justify_between()
                                                .gap_2()
                                                .child(
                                                    h_flex()
                                                        .items_center()
                                                        .gap_1p5()
                                                        .flex_1()
                                                        .min_w_0()
                                                        .child(
                                                            div()
                                                                .text_xs()
                                                                .font_weight(gpui::FontWeight::BOLD)
                                                                .text_color(theme::accent())
                                                                .truncate()
                                                                .child(job.name.clone()),
                                                        )
                                                        .child(
                                                            div()
                                                                .px_1p5()
                                                                .py_0p5()
                                                                .rounded_sm()
                                                                .bg(theme::bg_surface())
                                                                .text_xs()
                                                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                                                .text_color(status_color)
                                                                .child(status_text),
                                                        ),
                                                )
                                                .child(
                                                    h_flex()
                                                        .items_center()
                                                        .gap_1()
                                                        .child(
                                                            div()
                                                                .id(("mission-sched-run", idx))
                                                                .px_1p5()
                                                                .py_0p5()
                                                                .rounded_sm()
                                                                .bg(theme::accent_soft())
                                                                .text_xs()
                                                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                                                .text_color(theme::accent())
                                                                .cursor_pointer()
                                                                .child("Run Now")
                                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                                    this.run_scheduled_job(&run_id, &run_root, cx);
                                                                    this.refresh_schedules_in_background(cx);
                                                                    cx.notify();
                                                                })),
                                                        )
                                                        .child(
                                                            div()
                                                                .id(("mission-sched-toggle", idx))
                                                                .px_1p5()
                                                                .py_0p5()
                                                                .rounded_sm()
                                                                .bg(theme::bg_surface())
                                                                .border_1()
                                                                .border_color(theme::border())
                                                                .text_xs()
                                                                .text_color(theme::text_secondary())
                                                                .cursor_pointer()
                                                                .child(if enabled { "Disable" } else { "Enable" })
                                                                .on_click(cx.listener(move |_, _, _, cx| {
                                                                    let root = tog_root.clone();
                                                                    let id = tog_id.clone();
                                                                    cx.spawn(async move |this, cx| {
                                                                        let (toggle_res, snap) = cx
                                                                            .background_executor()
                                                                            .spawn(async move {
                                                                                let res = super::super::settings::overlay::toggle_schedule_enabled(&root, &id);
                                                                                let snap = super::super::reload::gather_schedule_snapshot(&root);
                                                                                (res, snap)
                                                                            })
                                                                            .await;
                                                                        let _ = this.update(cx, |chamber, cx| {
                                                                            chamber.apply_schedule_snapshot(snap);
                                                                            if let Err(err) = toggle_res {
                                                                                chamber.show_toast(
                                                                                    ToastKind::Error,
                                                                                    format!("Schedule toggle failed: {err}"),
                                                                                    Some(5),
                                                                                    cx,
                                                                                );
                                                                            }
                                                                            cx.notify();
                                                                        });
                                                                    })
                                                                    .detach();
                                                                })),
                                                        ),
                                                ),
                                        )
                                        .child(
                                            h_flex()
                                                .w_full()
                                                .flex_wrap()
                                                .gap_2()
                                                .items_center()
                                                .text_xs()
                                                .text_color(theme::text_muted())
                                                .child(format!("{freq_str} ({cron_str})"))
                                                .child(format!("• {target_str}"))
                                                .child(format!("• {last_run}")),
                                        ),
                                );
                            }
                            schedules_card = schedules_card.child(sched_rows);
                        }

                        let tasks_to_render: Vec<&crate::model::SwarmTask> =
                            self.view.tasks.iter().collect();

                        let live_gate_rows: Vec<crate::model::SwarmTask> =
                            model::tasks::live_rows_from_activities(&self.last_gate_activities);

                        let swarm_list = if tasks_to_render.is_empty() && live_gate_rows.is_empty() {
                            div()
                                .p_2()
                                .child(empty_hint("No swarm tasks yet."))
                                .into_any_element()
                        } else {
                            let mono_font = cx.theme().mono_font_family.clone();
                            let mut col = v_flex().gap_1().w_full();
                            for t in &live_gate_rows {
                                let to = self.resolve_identity(&t.to);
                                let from = self.resolve_identity(&t.from);
                                col = col.child(task_row(t, render_now, &to, &from, &mono_font));
                            }
                            for t in tasks_to_render {
                                let to = self.resolve_identity(&t.to);
                                let from = self.resolve_identity(&t.from);
                                col = col.child(task_row(t, render_now, &to, &from, &mono_font));
                            }
                            col.into_any_element()
                        };

                        let list = v_flex()
                            .gap_2()
                            .p_2()
                            .w_full()
                            .child(schedules_card)
                            .child(swarm_list)
                            .into_any_element();

                        div()
                            .flex_1()
                            .min_h_0()
                            .relative()
                            .child(
                                div()
                                    .id("tasks-scroll")
                                    .size_full()
                                    .overflow_y_scroll()
                                    .track_scroll(&self.tasks_scroll)
                                    .text_sm()
                                    .text_color(theme::text())
                                    .child(list),
                            )
                            .child(
                                div().absolute().top_0().bottom_0().right_0().child(
                                    Scrollbar::vertical(&self.tasks_scroll)
                                        .mode(ScrollbarMode::Always),
                                ),
                            )
                            .into_any_element()
                    }
                    MissionSubtab::Timeline => self.render_swarm_timeline(cx).into_any_element(),
                    MissionSubtab::Gate => self.render_gate_explorer(cx).into_any_element(),
                    MissionSubtab::TimeTravel => self.time_travel_inspector(cx).into_any_element(),
                    MissionSubtab::Artifacts => self.render_artifacts_rail(cx).into_any_element(),
                };

                v_flex()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .child(h_flex().flex_none().px_3().py_2().child(mission_subtabs))
                    .child(mission_body)
                    .into_any_element()
            }
            RightRailTab::Visualizer => self.visualizer_view(cx).into_any_element(),
        };

        if let Some(start) = tab_start {
            hadron_lattice::term::info(
                hadron_lattice::term::Source::Chamber,
                &format!("frame render tab {}: {:?}", selected.label(), start.elapsed()),
            );
        }

        let card = v_flex()
            .flex_1()
            .min_h_0()
            .rounded(INNER_RADIUS)
            .overflow_hidden()
            // Glass, matching the chat card: faint sheen + hairline top highlight.
            .bg(theme::glass_surface())
            .border_1()
            .border_color(theme::glass_highlight())
            .child(header)
            .child(content);

        v_flex()
            .w_full()
            .h_full()
            .min_h_0()
            .p_2()
            // No fill here: the ambient field is the backdrop, so the card reads as a
            // single pane of glass floating on it. A second fill would stack with the
            // card's translucent glass and hide the field; the p_2 gutter shows it.
            .child(card)
    }

    /// Display-only Workspace Global Code Search panel (`RightRailTab::FileTree` -> `Search`).
    /// All filesystem traversal runs strictly off-thread in `workspace_io::search_workspace_files`.
    fn render_workspace_search_panel(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let query_raw = self.workspace_search_input.read(cx).value().trim().to_string();
        let path_raw = self
            .workspace_search_path_input
            .read(cx)
            .value()
            .trim()
            .to_string();
        let case_sensitive = self.workspace_search_case_sensitive;
        let use_regex = self.workspace_search_use_regex;
        let report = self.workspace_search_report.as_ref();
        let show_loading = should_show_workspace_search_loading(
            self.workspace_search_loading,
            &query_raw,
            report,
        );
        let summary_text = format_workspace_search_summary(
            report,
            self.workspace_search_loading,
            &query_raw,
        );
        let has_error = !show_loading && report.and_then(|r| r.error.as_ref()).is_some();
        let can_toggle_all_groups = !show_loading
            && !query_raw.is_empty()
            && report.is_some_and(|r| r.error.is_none() && r.files.len() >= 2);
        let all_groups_collapsed = can_toggle_all_groups
            && report.is_some_and(|r| {
                r.files
                    .iter()
                    .all(|g| self.workspace_search_collapsed_files.contains(&g.rel_path))
            });
        let mono_font = cx.theme().mono_font_family.clone();

        let search_controls = v_flex()
            .id("workspace-search-controls")
            .w_full()
            .min_w_0()
            .px_2()
            .py_1p5()
            .gap_1p5()
            .border_b_1()
            .border_color(theme::hairline_border())
            .bg(theme::glass_card())
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                widgets::compact_search_row(
                    Input::new(&self.workspace_search_input).xsmall().w_full(),
                    Some(
                        h_flex()
                            .flex_none()
                            .items_center()
                            .gap_1()
                            .when(!query_raw.is_empty(), |row| {
                                row.child(
                                    widgets::search_clear_button(
                                        "workspace-search-clear",
                                        "Clear search query",
                                    )
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.workspace_search_input.update(cx, |s, cx| {
                                            s.set_value(String::new(), window, cx);
                                        });
                                        this.run_workspace_search_in_background(cx);
                                    })),
                                )
                            })
                            .child(
                                widgets::chip_button("workspace-search-case-toggle")
                                    .px_1p5()
                                    .when(case_sensitive, |b| {
                                        b.bg(theme::accent().opacity(0.18))
                                            .border_color(theme::border_focus())
                                            .text_color(theme::accent())
                                    })
                                    .tooltip(|window, cx| {
                                        Tooltip::new("Toggle case-sensitive search")
                                            .build(window, cx)
                                    })
                                    .child("Aa")
                                    .on_click(cx.listener(|this, _, _window, cx| {
                                        this.workspace_search_case_sensitive =
                                            !this.workspace_search_case_sensitive;
                                        this.run_workspace_search_in_background(cx);
                                    })),
                            )
                            .child(
                                widgets::chip_button("workspace-search-regex-toggle")
                                    .px_1p5()
                                    .when(use_regex, |b| {
                                        b.bg(theme::accent().opacity(0.18))
                                            .border_color(theme::border_focus())
                                            .text_color(theme::accent())
                                    })
                                    .tooltip(|window, cx| {
                                        Tooltip::new("Toggle regular expression mode")
                                            .build(window, cx)
                                    })
                                    .child(".*")
                                    .on_click(cx.listener(|this, _, _window, cx| {
                                        this.workspace_search_use_regex =
                                            !this.workspace_search_use_regex;
                                        this.run_workspace_search_in_background(cx);
                                    })),
                            )
                            .into_any_element(),
                    ),
                )
                .w_full(),
            )
            .child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .items_center()
                    .gap_1p5()
                    .child(
                        Icon::new(IconName::Folder)
                            .xsmall()
                            .flex_shrink_0()
                            .text_color(theme::text_muted()),
                    )
                    .child(
                        div().flex_1().min_w_0().child(
                            Input::new(&self.workspace_search_path_input)
                                .xsmall()
                                .w_full(),
                        ),
                    )
                    .when(!path_raw.is_empty(), |row| {
                        row.child(
                            widgets::search_clear_button(
                                "workspace-search-path-clear",
                                "Clear path filter",
                            )
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.workspace_search_path_input.update(cx, |s, cx| {
                                    s.set_value(String::new(), window, cx);
                                });
                                this.run_workspace_search_in_background(cx);
                            })),
                        )
                    }),
            )
            .child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .items_center()
                    .justify_between()
                    .gap_1p5()
                    .child(
                        div()
                            .id("workspace-search-summary")
                            .flex_1()
                            .min_w_0()
                            .text_size(px(10.5))
                            .text_color(if has_error {
                                theme::error()
                            } else if self.workspace_search_loading {
                                theme::info()
                            } else {
                                theme::text_muted()
                            })
                            .truncate()
                            .child(summary_text),
                    )
                    .when(can_toggle_all_groups, |row| {
                        row.child(
                            widgets::chip_button("workspace-search-toggle-all-groups")
                                .px_1p5()
                                .py(px(1.0))
                                .text_size(px(10.0))
                                .child(
                                    Icon::new(if all_groups_collapsed {
                                        IconName::ChevronDown
                                    } else {
                                        IconName::ChevronUp
                                    })
                                    .xsmall(),
                                )
                                .child(if all_groups_collapsed {
                                    "Expand all"
                                } else {
                                    "Collapse all"
                                })
                                .on_click(cx.listener(move |this, _, _window, cx| {
                                    if all_groups_collapsed {
                                        this.workspace_search_collapsed_files.clear();
                                    } else if let Some(rep) = &this.workspace_search_report {
                                        this.workspace_search_collapsed_files = rep
                                            .files
                                            .iter()
                                            .map(|g| g.rel_path.clone())
                                            .collect();
                                    }
                                    cx.notify();
                                })),
                        )
                    }),
            );

        let results_body: gpui::AnyElement = if query_raw.is_empty() {
            widgets::empty_state(
                Some(IconName::Search),
                "Workspace Code Search",
                "Search symbols, strings, or regex across repository files. Click any match to open it with highlighted line context.",
            )
            .into_any_element()
        } else if show_loading {
            widgets::empty_state(
                Some(IconName::Search),
                "Searching…",
                format!("Scanning workspace for \"{query_raw}\""),
            )
            .into_any_element()
        } else if let Some(err) = report.and_then(|r| r.error.as_ref()) {
            widgets::empty_state(Some(IconName::CircleX), "Search Error", err.clone())
                .into_any_element()
        } else if let Some(rep) = report {
            if rep.files.is_empty() {
                widgets::empty_state(
                    Some(IconName::Search),
                    "No matches found",
                    format!(
                        "No occurrences of \"{}\" across {} scanned files.",
                        rep.query, rep.files_scanned
                    ),
                )
                .into_any_element()
            } else {
                let mut groups_col = v_flex().w_full().min_w_0().gap_2();
                for (file_ix, group) in rep.files.iter().enumerate() {
                    let is_collapsed =
                        self.workspace_search_collapsed_files.contains(&group.rel_path);
                    let (dir_prefix, file_name) = split_search_rel_path(&group.rel_path);
                    let rel_for_toggle = group.rel_path.clone();
                    let rel_for_header_open = group.rel_path.clone();
                    let first_match_line = group.matches.first().map(|m| m.line);

                    let mut group_card = v_flex()
                        .id(SharedString::from(format!("ws-search-file-{file_ix}")))
                        .w_full()
                        .min_w_0()
                        .rounded_md()
                        .border_1()
                        .border_color(theme::hairline_border())
                        .bg(theme::bg_surface_raised())
                        .overflow_hidden()
                        .child(
                            h_flex()
                                .w_full()
                                .min_w_0()
                                .px_1p5()
                                .py_1()
                                .gap_1()
                                .items_center()
                                .justify_between()
                                .when(!is_collapsed, |h| {
                                    h.border_b_1().border_color(theme::hairline_border())
                                })
                                .bg(theme::glass_card())
                                .child(
                                    div()
                                        .id(SharedString::from(format!(
                                            "ws-search-toggle-{file_ix}"
                                        )))
                                        .flex_none()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .size_4()
                                        .rounded_sm()
                                        .cursor_pointer()
                                        .text_color(theme::text_muted())
                                        .hover(|s| {
                                            s.bg(theme::surface_hover())
                                                .text_color(theme::text())
                                        })
                                        .child(
                                            Icon::new(if is_collapsed {
                                                IconName::ChevronRight
                                            } else {
                                                IconName::ChevronDown
                                            })
                                            .xsmall(),
                                        )
                                        .on_click(cx.listener(move |this, _, _window, cx| {
                                            if !this
                                                .workspace_search_collapsed_files
                                                .remove(&rel_for_toggle)
                                            {
                                                this.workspace_search_collapsed_files
                                                    .insert(rel_for_toggle.clone());
                                            }
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    h_flex()
                                        .id(SharedString::from(format!(
                                            "ws-search-open-file-{file_ix}"
                                        )))
                                        .flex_1()
                                        .min_w_0()
                                        .px_1()
                                        .py(px(1.0))
                                        .rounded_sm()
                                        .items_center()
                                        .gap_1p5()
                                        .cursor_pointer()
                                        .hover(|s| s.bg(theme::surface_hover()))
                                        .child(
                                            gpui::img(crate::symbols::file_icon_path(
                                                &group.rel_path,
                                            ))
                                            .size_3p5()
                                            .flex_none(),
                                        )
                                        .child(
                                            h_flex()
                                                .flex_1()
                                                .min_w_0()
                                                .overflow_hidden()
                                                .items_center()
                                                .font_family(mono_font.clone())
                                                .text_size(px(11.0))
                                                .when_some(dir_prefix, |r, dir| {
                                                    r.child(
                                                        div()
                                                            .min_w_0()
                                                            .truncate()
                                                            .text_color(theme::text_muted())
                                                            .child(dir.to_string()),
                                                    )
                                                })
                                                .child(
                                                    div()
                                                        .flex_none()
                                                        .whitespace_nowrap()
                                                        .font_weight(gpui::FontWeight::SEMIBOLD)
                                                        .text_color(theme::text())
                                                        .child(file_name.to_string()),
                                                ),
                                        )
                                        .on_click(cx.listener(move |this, _, _window, cx| {
                                            this.open_workspace_file_at_line_in_background(
                                                rel_for_header_open.clone(),
                                                first_match_line,
                                                false,
                                                cx,
                                            );
                                        })),
                                )
                                .child(
                                    div()
                                        .flex_none()
                                        .px_1p5()
                                        .py(px(1.0))
                                        .rounded_full()
                                        .bg(theme::bg_elevated())
                                        .text_size(px(9.5))
                                        .text_color(theme::text_muted())
                                        .child(format!("{}", group.matches.len())),
                                ),
                        );

                    if !is_collapsed {
                        let mut match_rows = v_flex().w_full().min_w_0().py_0p5();
                        for (match_ix, m) in group.matches.iter().enumerate() {
                            let rel_for_click = group.rel_path.clone();
                            let line_for_click = m.line;
                            let snippet_el: gpui::AnyElement = match m.match_range {
                                Some((s, e))
                                    if s < e
                                        && e <= m.line_text.len()
                                        && m.line_text.is_char_boundary(s)
                                        && m.line_text.is_char_boundary(e) =>
                                {
                                    let before =
                                        trim_search_before_prefix(&m.line_text[..s], 24);
                                    let matched = m.line_text[s..e].to_string();
                                    let after = m.line_text[e..].to_string();
                                    h_flex()
                                        .flex_1()
                                        .min_w_0()
                                        .overflow_hidden()
                                        .items_center()
                                        .when(!before.is_empty(), |r| {
                                            r.child(
                                                div()
                                                    .flex_none()
                                                    .whitespace_nowrap()
                                                    .text_color(theme::text_secondary())
                                                    .child(before),
                                            )
                                        })
                                        .child(
                                            div()
                                                .flex_none()
                                                .whitespace_nowrap()
                                                .px(px(2.0))
                                                .rounded(px(3.0))
                                                .bg(theme::accent().opacity(0.22))
                                                .text_color(theme::accent())
                                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                                .child(matched),
                                        )
                                        .when(!after.is_empty(), |r| {
                                            r.child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .truncate()
                                                    .whitespace_nowrap()
                                                    .text_color(theme::text_secondary())
                                                    .child(after),
                                            )
                                        })
                                        .into_any_element()
                                }
                                _ => div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .whitespace_nowrap()
                                    .text_color(theme::text_secondary())
                                    .child(m.line_text.clone())
                                    .into_any_element(),
                            };

                            match_rows = match_rows.child(
                                h_flex()
                                    .id(SharedString::from(format!(
                                        "ws-search-hit-{file_ix}-{match_ix}"
                                    )))
                                    .w_full()
                                    .min_w_0()
                                    .px_2()
                                    .py(px(3.0))
                                    .gap_2()
                                    .items_center()
                                    .cursor_pointer()
                                    .border_1()
                                    .border_color(gpui::transparent_black())
                                    .hover(|s| s.bg(theme::surface_hover()))
                                    .font_family(mono_font.clone())
                                    .text_size(px(11.0))
                                    .child(
                                        div()
                                            .w(px(36.0))
                                            .flex_none()
                                            .text_right()
                                            .text_color(theme::text_muted())
                                            .child(format!(":{}", m.line)),
                                    )
                                    .child(snippet_el)
                                    .on_click(cx.listener(move |this, _, _window, cx| {
                                        this.open_workspace_file_at_line_in_background(
                                            rel_for_click.clone(),
                                            Some(line_for_click),
                                            false,
                                            cx,
                                        );
                                    })),
                            );
                        }
                        group_card = group_card.child(match_rows);
                    }
                    groups_col = groups_col.child(group_card);
                }
                groups_col.into_any_element()
            }
        } else {
            widgets::empty_state(
                Some(IconName::Search),
                "Workspace Code Search",
                "Press Enter or type to search across repository files.",
            )
            .into_any_element()
        };

        v_flex()
            .id("workspace-search-panel")
            .flex_1()
            .min_h_0()
            .min_w_0()
            .size_full()
            .child(search_controls)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .relative()
                    .child(
                        div()
                            .id("workspace-search-scroll-content")
                            .size_full()
                            .overflow_y_scroll()
                            .track_scroll(&self.workspace_search_scroll)
                            .p_2()
                            .pb_8()
                            .child(results_body),
                    )
                    .child(
                        div().absolute().top_0().bottom_0().right_0().child(
                            Scrollbar::vertical(&self.workspace_search_scroll)
                                .mode(ScrollbarMode::Always),
                        ),
                    ),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{
        file_preview_meta_badge, format_workspace_search_summary, right_rail_tab_badge,
        right_rail_tab_tooltip, should_show_workspace_search_loading, split_search_rel_path,
        trim_search_before_prefix, RightRailTab,
    };
    use crate::sys::WorkspaceFilePreviewKind;
    use std::path::PathBuf;

    #[test]
    fn file_preview_meta_badge_formats_text_image_and_binary_variants() {
        assert_eq!(
            file_preview_meta_badge(&WorkspaceFilePreviewKind::Text {
                content: "fn main() {}\n".into(),
                byte_len: 13,
                line_count: 1,
                truncated: false,
            }),
            "1 line · 13 B"
        );
        assert_eq!(
            file_preview_meta_badge(&WorkspaceFilePreviewKind::Text {
                content: "a\nb\n".into(),
                byte_len: 1024 * 1024 * 2,
                line_count: 4200,
                truncated: true,
            }),
            "4200+ lines · 2.0 MB (truncated)"
        );
        assert_eq!(
            file_preview_meta_badge(&WorkspaceFilePreviewKind::Image {
                abs_path: PathBuf::from("/tmp/demo.gif"),
                byte_len: 748 * 1024,
                dimensions: Some((1280, 720)),
                format_label: "GIF",
            }),
            "GIF · 1280x720 · 748 KB"
        );
        assert_eq!(
            file_preview_meta_badge(&WorkspaceFilePreviewKind::Image {
                abs_path: PathBuf::from("/tmp/icon.ico"),
                byte_len: 512,
                dimensions: None,
                format_label: "ICO",
            }),
            "ICO · 512 B"
        );
        assert_eq!(
            file_preview_meta_badge(&WorkspaceFilePreviewKind::Binary {
                abs_path: PathBuf::from("/tmp/app.wasm"),
                byte_len: 1024 * 42,
                ext_label: "WASM".into(),
            }),
            "WASM · 42 KB"
        );
    }

    #[test]
    fn right_rail_tab_badge_renders_counts_only_when_meaningful() {
        assert_eq!(
            right_rail_tab_badge(RightRailTab::Terminal, 1, 5, Some((2, 4))),
            None
        );
        assert_eq!(
            right_rail_tab_badge(RightRailTab::Terminal, 3, 0, None),
            Some("3".to_string())
        );

        assert_eq!(
            right_rail_tab_badge(RightRailTab::Git, 2, 0, Some((1, 2))),
            None
        );
        assert_eq!(
            right_rail_tab_badge(RightRailTab::Git, 1, 7, None),
            Some("7".to_string())
        );

        assert_eq!(
            right_rail_tab_badge(RightRailTab::Mission, 2, 3, None),
            None
        );
        assert_eq!(
            right_rail_tab_badge(RightRailTab::Mission, 2, 3, Some((0, 0))),
            None
        );
        assert_eq!(
            right_rail_tab_badge(RightRailTab::Mission, 2, 3, Some((3, 8))),
            Some("3/8".to_string())
        );

        assert_eq!(
            right_rail_tab_badge(RightRailTab::FileTree, 4, 5, Some((2, 4))),
            None
        );
        assert_eq!(
            right_rail_tab_badge(RightRailTab::Visualizer, 4, 5, Some((2, 4))),
            None
        );
    }

    #[test]
    fn right_rail_tab_tooltip_covers_every_tab_non_empty() {
        for tab in RightRailTab::ALL {
            let tip = right_rail_tab_tooltip(tab);
            assert!(!tip.trim().is_empty(), "{tab:?} tooltip must not be empty");
        }
        assert_ne!(
            right_rail_tab_tooltip(RightRailTab::Terminal),
            right_rail_tab_tooltip(RightRailTab::Git)
        );
    }

    #[test]
    fn workspace_search_summary_and_ticket_guard() {
        use crate::workspace_io::{WorkspaceSearchFileGroup, WorkspaceSearchMatch, WorkspaceSearchReport};

        assert_eq!(
            format_workspace_search_summary(None, true, ""),
            "Searching workspace…"
        );
        assert_eq!(
            format_workspace_search_summary(None, true, "plan"),
            "Searching for \"plan\"…"
        );
        assert!(format_workspace_search_summary(None, false, "").contains("Ctrl+Shift+F"));

        let err_report = WorkspaceSearchReport {
            query: "[bad".into(),
            error: Some("Invalid regex: unclosed".into()),
            ..Default::default()
        };
        assert_eq!(
            format_workspace_search_summary(Some(&err_report), false, "[bad"),
            "Invalid regex: unclosed"
        );

        let ok_report = WorkspaceSearchReport {
            query: "needle".into(),
            files: vec![WorkspaceSearchFileGroup {
                rel_path: "src/lib.rs".into(),
                matches: vec![WorkspaceSearchMatch {
                    line: 10,
                    column: 4,
                    line_text: "fn needle() {}".into(),
                    match_range: Some((3, 9)),
                }],
            }],
            total_matches: 1,
            files_scanned: 12,
            truncated: false,
            error: None,
        };
        assert_eq!(
            format_workspace_search_summary(Some(&ok_report), false, "needle"),
            "1 match in 1 file · 12 scanned"
        );

        // Stale-query loading guard: typing "plan" while stale "p" report is present must
        // show the loading state rather than freezing stale "p" results on screen.
        let stale_p = WorkspaceSearchReport {
            query: "p".into(),
            ..ok_report.clone()
        };
        assert!(should_show_workspace_search_loading(true, "plan", None));
        assert!(should_show_workspace_search_loading(true, "plan", Some(&stale_p)));
        assert!(!should_show_workspace_search_loading(true, "p", Some(&stale_p)));
        assert!(!should_show_workspace_search_loading(false, "plan", Some(&stale_p)));
        assert!(!should_show_workspace_search_loading(true, "   ", None));

        // Path split + UTF-8 safe prefix trimming helpers.
        assert_eq!(
            split_search_rel_path("crates/hadron-chamber/src/app/mod.rs"),
            (Some("crates/hadron-chamber/src/app/"), "mod.rs")
        );
        assert_eq!(split_search_rel_path("Cargo.toml"), (None, "Cargo.toml"));
        assert_eq!(trim_search_before_prefix("short ", 24), "short ");
        let long_utf8 = format!("{}café🚀prefix ", "x".repeat(30));
        let trimmed = trim_search_before_prefix(&long_utf8, 12);
        assert!(trimmed.starts_with('…'));
        assert!(trimmed.ends_with("café🚀prefix ") || trimmed.chars().count() == 12);

        let mut capped = ok_report;
        capped.total_matches = 250;
        capped.truncated = true;
        assert_eq!(
            format_workspace_search_summary(Some(&capped), false, "needle"),
            "250 matches in 1 file · 12 scanned (capped)"
        );

        let root_a = std::path::Path::new("/repo/a");
        let root_b = std::path::Path::new("/repo/b");
        assert!(crate::app::actions::should_apply_workspace_search(3, 3, root_a, root_a));
        assert!(!crate::app::actions::should_apply_workspace_search(4, 3, root_a, root_a));
        assert!(!crate::app::actions::should_apply_workspace_search(3, 3, root_b, root_a));
    }

    #[test]
    fn terminal_search_and_tabs_use_ssot_compact_search_row_and_capsule_pill() {
        let prod = crate::app::widgets::prod_code_only(include_str!("terminal.rs"));
        assert!(
            prod.matches("widgets::compact_search_row(").count() >= 2,
            "terminal.rs must route both File Tree filter and Workspace Code Search through widgets::compact_search_row"
        );
        assert!(
            prod.matches("widgets::search_clear_button(").count() >= 3,
            "terminal.rs must use widgets::search_clear_button for file-tree, query, and path clear buttons"
        );
    }
}
