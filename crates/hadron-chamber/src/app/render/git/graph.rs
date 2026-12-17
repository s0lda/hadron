use super::*;

/// Lane colours, cycled by rail column, so the commit graph reads as coloured lanes
/// rather than monochrome ASCII. Distinct on the near-black field.
pub(super) const LANE_COLORS: [u32; 6] = [0x62c073, 0xc778dd, 0xe5c07b, 0xa87ffb, 0x2dd4bf, 0xe06c75];
/// High-contrast lane colours for light paper themes (`Daylight Paper`, custom light themes).
pub(super) const LANE_COLORS_LIGHT: [u32; 6] = [0x15803d, 0x9333ea, 0xb45309, 0x6d28d9, 0x0f766e, 0xcf222e];

/// Resolve a commit-graph lane RGB hex colour for the active theme polarity.
pub(super) fn lane_color_rgb(index: usize, is_dark: bool) -> u32 {
    let palette = if is_dark {
        &LANE_COLORS
    } else {
        &LANE_COLORS_LIGHT
    };
    palette[index % palette.len()]
}
/// One graph rail column width in px when painting vector lanes.
const LANE_W: f32 = 16.0;
/// Cap for a `--decorate` ref chip so it cannot squeeze the subject out.
const DECO_CHIP_MAX_W: f32 = 190.0;


impl Chamber {
    // ── Graph ────────────────────────────────────────────────────────────────────

    /// Match a commit `GraphRow` against a trimmed case-insensitive query across
    /// `hash`, `full_hash`, `subject`, `author`, and `decorations`. Connector-only
    /// rows (`hash.is_none()`) return `false`.
    pub(super) fn graph_row_matches_query(row: &crate::vcs::GraphRow, query: &str) -> bool {
        if row.hash.is_none() {
            return false;
        }
        let needle = query.trim().to_lowercase();
        if needle.is_empty() {
            return true;
        }
        row.hash
            .as_deref()
            .is_some_and(|h| h.to_lowercase().contains(&needle))
            || row
                .full_hash
                .as_deref()
                .is_some_and(|h| h.to_lowercase().contains(&needle))
            || row.subject.to_lowercase().contains(&needle)
            || row
                .author
                .as_deref()
                .is_some_and(|a| a.to_lowercase().contains(&needle))
            || row
                .decorations
                .iter()
                .any(|d| d.name.to_lowercase().contains(&needle))
    }

    /// Parse and filter raw `git log --graph` output into rendered rows.
    /// When `query` is empty, connector runs are collapsed cleanly; when `query`
    /// is non-empty, connector-only rows are dropped so orphaned connectors never
    /// clutter search results.
    pub(super) fn build_graph_rows(
        graph: &str,
        show_snapshots: bool,
        query: &str,
    ) -> Vec<crate::vcs::GraphRow> {
        if graph.trim().is_empty() {
            return Vec::new();
        }
        let has_query = !query.trim().is_empty();
        let kept: Vec<crate::vcs::GraphRow> = crate::vcs::parse_graph(graph)
            .into_iter()
            .filter(|r| show_snapshots || !Self::is_swarm_snapshot(r))
            .filter(|r| !has_query || Self::graph_row_matches_query(r, query))
            .collect();
        if has_query {
            kept
        } else {
            Self::collapse_connectors(kept)
        }
    }

    /// Recompute the Graph subtab's rows from the raw `git log --graph` string: parse,
    /// drop swarm snapshots unless the toggle is on, filter by the active search query,
    /// collapse orphaned connector runs when unfiltered, and size the rail gutter.
    ///
    /// Derived state on purpose. GPUI re-renders the whole window on every hover
    /// transition, and doing this work *in* the render was what made the tab lag: an
    /// uncapped `git log` re-parsed per mouse-move. Call this wherever an input changes
    /// — the graph string, snapshot toggle, or search query — and never from a render path.
    pub(in crate::app) fn rebuild_graph_rows(&mut self) {
        let show_snapshots = self.git_show_snapshots;
        let query = self.git_graph_filter_query.as_str();
        let rows = match self.git_log_graph.as_deref() {
            Some(graph) => Self::build_graph_rows(graph, show_snapshots, query),
            None => Vec::new(),
        };
        self.git_graph_max_lanes = rows
            .iter()
            .flat_map(|r| r.lanes.iter().map(|l| l.from_col.max(l.to_col)))
            .max()
            .map_or(1, |m| m + 1);
        self.git_graph_rows = rows;
        if self
            .git_cursor_graph
            .is_some_and(|ix| ix >= self.git_graph_rows.len())
        {
            self.git_cursor_graph = None;
        }
        // Every cached item height belongs to the old row set.
        self.git_graph_list.reset(self.git_graph_rows.len());
    }

    /// A `hadron`-authored `before <seat>` commit — the daemon's own pre-turn snapshot.
    /// Roughly 60% of this repo's history, and never what a human came to the graph for.
    pub(super) fn is_swarm_snapshot(row: &crate::vcs::GraphRow) -> bool {
        row.author.as_deref() == Some("hadron") && row.subject.starts_with("before ")
    }

    pub(super) fn git_graph_section(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let show_snapshots = self.git_show_snapshots;
        let trimmed_query = self.git_graph_filter_query.trim().to_string();
        let has_query = !trimmed_query.is_empty();
        let commit_count = self
            .git_graph_rows
            .iter()
            .filter(|r| r.hash.is_some())
            .count();

        let header = h_flex()
            .w_full()
            .min_w_0()
            .flex_wrap()
            .justify_between()
            .items_center()
            .gap_2()
            .child(
                div()
                    .text_xs()
                    .text_color(theme::text_muted())
                    .child(if has_query {
                        let noun = if commit_count == 1 { "commit" } else { "commits" };
                        format!("{commit_count} matching {noun}")
                    } else {
                        let noun = if commit_count == 1 { "commit" } else { "commits" };
                        format!("{commit_count} {noun}")
                    }),
            )
            .child(
                widgets::filter_pill("snapshot-toggle", show_snapshots)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.git_show_snapshots = !this.git_show_snapshots;
                        this.git_cursor_graph = None;
                        this.rebuild_graph_rows();
                        cx.notify();
                    }))
                    .child(
                        h_flex()
                            .items_center()
                            .gap_1()
                            .when(show_snapshots, |d| d.child(Icon::new(IconName::Check).xsmall()))
                            .child("Swarm snapshots"),
                    ),
            );

        let search_bar = h_flex()
            .w_full()
            .min_w_0()
            .items_center()
            .gap_1p5()
            .pb_1()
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
                    .child(Input::new(&self.git_graph_filter_input).xsmall().w_full()),
            )
            .when(has_query, |row| {
                row.child(
                    widgets::chip_button("git-graph-filter-clear")
                        .px_1p5()
                        .py_0p5()
                        .tooltip(|window, cx| {
                            Tooltip::new("Clear commit filter").build(window, cx)
                        })
                        .child(Icon::new(IconName::Close).xsmall())
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.git_graph_filter_input
                                .update(cx, |s, cx| s.set_value("", window, cx));
                            this.git_graph_filter_query.clear();
                            this.git_cursor_graph = None;
                            this.rebuild_graph_rows();
                            cx.notify();
                        })),
                )
            });

        // Rows come from `git_graph_rows` (rebuilt on load, snapshot toggle, and search),
        // never re-parsed here: this function runs on every hover transition.
        let body: gpui::AnyElement = if self.git_log_graph.is_none() {
            Self::muted("Failed to load commit graph.").into_any_element()
        } else if self.git_graph_rows.is_empty() {
            if has_query {
                widgets::empty_state(
                    Some(IconName::Search),
                    "No matching commits.",
                    format!("No commits match \"{trimmed_query}\"."),
                )
                .into_any_element()
            } else {
                Self::muted("No commits.").into_any_element()
            }
        } else {
            let weak_view = cx.entity().downgrade();
            div()
                .flex_1()
                .min_h_0()
                .child(
                    gpui::list(self.git_graph_list.clone(), move |ix, _window, cx| {
                        match weak_view.upgrade() {
                            Some(view) => view.update(cx, |this, cx| this.graph_row(ix, cx)),
                            None => div().into_any_element(),
                        }
                    })
                    .size_full(),
                )
                .into_any_element()
        };

        v_flex()
            .size_full()
            .gap_1()
            .text_sm()
            .child(header.flex_none())
            .child(search_bar.flex_none())
            .child(body)
    }

    /// One row of the commit graph, built on demand by the virtual list — so only the
    /// rows on screen (plus overdraw) ever construct elements or paint a lane canvas.
    fn graph_row(&self, ix: usize, cx: &mut Context<Self>) -> gpui::AnyElement {
        let Some(row) = self.git_graph_rows.get(ix) else {
            return div().into_any_element();
        };
        let max_lanes = self.git_graph_max_lanes;
        let row_h = if row.hash.is_none() { 12.0 } else { 24.0 };

        let mut line = h_flex()
            .id(("graph-row", ix))
            .w_full()
            .gap_2()
            .items_center()
            .h(px(row_h))
            .px_1()
            .rounded_md()
            .overflow_hidden()
            .border_1()
            .border_color(gpui::transparent_black())
            .child(Self::render_rail_canvas(row, max_lanes, row_h));

        let Some(hash) = &row.hash else {
            return line.into_any_element();
        };

        let full_hash = row.full_hash.clone().unwrap_or_else(|| hash.clone());
        let is_selected = self.git_selected_commit.as_deref() == Some(full_hash.as_str());

        let lane = row.node_col.unwrap_or(0);
        let lane_color = lane_color_rgb(lane, theme::is_dark());
        line = line.child(
            div()
                .flex_none()
                .font_family(cx.theme().mono_font_family.clone())
                .text_color(gpui::rgb(lane_color))
                .child(hash.clone()),
        );

        // Cap displayed ref pills to max 2 + overflow count chip
        let refs = Self::distinct_refs(&row.decorations);
        let (display_decos, overflow_count) = if refs.len() > 2 {
            (&refs[..2], refs.len() - 2)
        } else {
            (&refs[..], 0)
        };
        for dec in display_decos {
            line = line.child(Self::ref_pill(dec));
        }
        if overflow_count > 0 {
            let overflow_decos: Vec<crate::vcs::RefDecoration> = refs[2..].to_vec();
            let elem_id = SharedString::from(format!("overflow-tags-{}", row.hash.as_deref().unwrap_or("")));
            line = line.child(
                div()
                    .id(elem_id)
                    .flex_none()
                    .px_1p5()
                    .py_0p5()
                    .rounded_md()
                    .text_xs()
                    .bg(theme::text_muted().opacity(0.14))
                    .text_color(theme::text_muted())
                    .tooltip(move |window, cx| {
                        let decos = overflow_decos.clone();
                        Tooltip::element(move |_window, _cx| {
                            let mut col = v_flex().gap_1().py_0p5();
                            for dec in &decos {
                                col = col.child(Self::ref_badge(dec, true));
                            }
                            col
                        })
                        .build(window, cx)
                    })
                    .child(format!("+{}", overflow_count)),
            );
        }

        line = line.child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_color(theme::text())
                .child(row.subject.clone()),
        );
        if let Some(author) = &row.author {
            line = line.child(
                div()
                    .flex_none()
                    .text_xs()
                    .text_color(theme::text_muted())
                    .child(author.clone()),
            );
        }
        if let Some(date) = &row.relative_date {
            line = line.child(
                div()
                    .flex_none()
                    .text_xs()
                    .text_color(theme::text_muted())
                    .child(date.clone()),
            );
        }

        let is_cursor = self.git_cursor_graph == Some(ix);
        let click_hash = full_hash.clone();
        let payloads = Self::commit_context_payloads(row);
        let view = cx.entity().clone();
        line = line
            .cursor_pointer()
            .hover(|s| s.bg(theme::border()))
            .when(is_cursor, |d| {
                d.bg(theme::border())
                    .border_color(theme::accent())
            })
            .when(is_selected && !is_cursor, |d| d.bg(theme::border()))
            .on_click(cx.listener(move |this, _, window, cx| {
                window.focus(&this.git_focus, cx);
                this.git_cursor_graph = Some(ix);
                this.select_commit(click_hash.clone(), cx);
                cx.notify();
            }));

        let line_el: gpui::AnyElement = if let Some(p) = payloads {
            line.context_menu(move |mut menu, _, _| {
                let full = p.full_hash.clone();
                let view_full = view.clone();
                menu = menu.item(PopupMenuItem::new("Copy Hash").on_click(
                    move |_, window, cx| {
                        view_full.update(cx, |this, cx| {
                            this.handle_context_menu_action(
                                ContextMenuAction::CopyText(full.clone()),
                                cx,
                            );
                        });
                        window.refresh();
                    },
                ));

                let short = p.short_hash.clone();
                let view_short = view.clone();
                menu = menu.item(PopupMenuItem::new("Copy Short Hash").on_click(
                    move |_, window, cx| {
                        view_short.update(cx, |this, cx| {
                            this.handle_context_menu_action(
                                ContextMenuAction::CopyText(short.clone()),
                                cx,
                            );
                        });
                        window.refresh();
                    },
                ));

                if !p.subject.is_empty() {
                    let subj = p.subject.clone();
                    let view_subj = view.clone();
                    menu = menu.item(PopupMenuItem::new("Copy Commit Subject").on_click(
                        move |_, window, cx| {
                            view_subj.update(cx, |this, cx| {
                                this.handle_context_menu_action(
                                    ContextMenuAction::CopyText(subj.clone()),
                                    cx,
                                );
                            });
                            window.refresh();
                        },
                    ));
                }

                let summary = p.summary.clone();
                let view_sum = view.clone();
                menu = menu.item(PopupMenuItem::new("Copy Commit Summary").on_click(
                    move |_, window, cx| {
                        view_sum.update(cx, |this, cx| {
                            this.handle_context_menu_action(
                                ContextMenuAction::CopyText(summary.clone()),
                                cx,
                            );
                        });
                        window.refresh();
                    },
                ));

                let inspect_hash = p.full_hash.clone();
                let view_inspect = view.clone();
                menu.item(PopupMenuItem::new("Inspect Commit").on_click(
                    move |_, window, cx| {
                        view_inspect.update(cx, |this, cx| {
                            this.git_cursor_graph = Some(ix);
                            if this.git_selected_commit.as_deref()
                                != Some(inspect_hash.as_str())
                            {
                                this.select_commit(inspect_hash.clone(), cx);
                            }
                            cx.notify();
                        });
                        window.refresh();
                    },
                ))
            })
            .into_any_element()
        } else {
            line.into_any_element()
        };

        let mut entry = v_flex().w_full().child(line_el);
        if is_selected {
            let continuation_rail = Self::render_rail_continuation_canvas(row, max_lanes);
            let expanded_panel = h_flex()
                .w_full()
                .px_1()
                .border_1()
                .border_color(gpui::transparent_black())
                .child(continuation_rail)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(self.commit_diff_panel(&full_hash, cx)),
                );
            entry = entry.child(expanded_panel);
        }
        entry.into_any_element()
    }

    /// Render vertical continuation lanes for an expanded commit row's diff panel
    /// so the commit graph line continues uninterrupted alongside the indented changes panel.
    pub(super) fn render_rail_continuation_canvas(
        row: &crate::vcs::GraphRow,
        max_lanes: usize,
    ) -> impl IntoElement {
        let gutter_w = (max_lanes.max(1) as f32) * LANE_W;
        let is_dark = theme::is_dark();
        let mut active_cols = Vec::new();
        for lane in &row.lanes {
            if !active_cols.contains(&lane.to_col) {
                active_cols.push(lane.to_col);
            }
        }

        div()
            .w(px(gutter_w))
            .h_full()
            .flex_none()
            .child(
                gpui::canvas(
                    move |bounds, _, _| bounds,
                    move |bounds, _, window, _cx| {
                        let h = bounds.size.height;
                        for &col in &active_cols {
                            let x = bounds.origin.x + px((col as f32) * LANE_W + LANE_W / 2.0);
                            let y1 = bounds.origin.y;
                            let _y2 = bounds.origin.y + h;
                            let color = gpui::rgb(lane_color_rgb(col, is_dark));

                            let line_w = px(2.0);
                            let line_bounds = gpui::Bounds {
                                origin: gpui::point(x - line_w / 2.0, y1),
                                size: gpui::size(line_w, h),
                            };
                            window.paint_quad(gpui::fill(line_bounds, color));
                        }
                    },
                )
                .size_full(),
            )
    }

    /// Render graph lanes and commit dot on a GPUI canvas.
    pub(super) fn render_rail_canvas(row: &crate::vcs::GraphRow, max_lanes: usize, row_h: f32) -> impl IntoElement {
        let lanes = row.lanes.clone();
        let node_col = row.node_col;
        let gutter_w = (max_lanes.max(1) as f32) * LANE_W;
        let is_dark = theme::is_dark();

        div()
            .w(px(gutter_w))
            .h(px(row_h))
            .flex_none()
            .child(
                gpui::canvas(
                    move |bounds, _, _| bounds,
                    move |bounds, _, window, _cx| {
                    let h = bounds.size.height;
                    for lane in &lanes {
                        let x1 = bounds.origin.x + px((lane.from_col as f32) * LANE_W + LANE_W / 2.0);
                        let y1 = bounds.origin.y;
                        let x2 = bounds.origin.x + px((lane.to_col as f32) * LANE_W + LANE_W / 2.0);
                        let y2 = bounds.origin.y + h;
                        let color = gpui::rgb(lane_color_rgb(Self::lane_color_index(lane), is_dark));

                        if lane.from_col == lane.to_col {
                            let line_w = px(2.0);
                            let line_bounds = gpui::Bounds {
                                origin: gpui::point(x1 - line_w / 2.0, y1),
                                size: gpui::size(line_w, h),
                            };
                            window.paint_quad(gpui::fill(line_bounds, color));
                        } else {
                            let mut builder = gpui::PathBuilder::stroke(px(2.0));
                            builder.move_to(gpui::point(x1, y1));
                            let mid_y = y1 + (y2 - y1) / 2.0;
                            builder.cubic_bezier_to(
                                gpui::point(x2, y2),
                                gpui::point(x1, mid_y),
                                gpui::point(x2, mid_y),
                            );
                            if let Ok(path) = builder.build() {
                                window.paint_path(path, color);
                            }
                        }
                    }

                    if let Some(col) = node_col {
                        let nx = bounds.origin.x + px((col as f32) * LANE_W + LANE_W / 2.0);
                        let ny = bounds.origin.y + h / 2.0;
                        let node_color = gpui::rgb(lane_color_rgb(col, is_dark));

                        // Outer ring (background field color)
                        let ring_r = px(5.5);
                        let ring_bounds = gpui::Bounds {
                            origin: gpui::point(nx - ring_r, ny - ring_r),
                            size: gpui::size(ring_r * 2.0, ring_r * 2.0),
                        };
                        window.paint_quad(gpui::fill(ring_bounds, theme::field_base()).corner_radii(ring_r));

                        // Inner filled node dot
                        let dot_r = px(4.0);
                        let dot_bounds = gpui::Bounds {
                            origin: gpui::point(nx - dot_r, ny - dot_r),
                            size: gpui::size(dot_r * 2.0, dot_r * 2.0),
                        };
                        window.paint_quad(gpui::fill(dot_bounds, node_color).corner_radii(dot_r));
                    }
                    },
                )
                // A `canvas` styles itself: its default size is `auto`, which resolves to
                // ZERO height inside this fixed-height parent (measured: `32px × 0px`).
                // Every vertical lane quad then had height 0 and vanished, every diagonal
                // flattened to a horizontal dash, and each node dot centred on the row's
                // top edge and got clipped to a semicircle — the "graph is still dashes"
                // regression. The canvas must carry the row's size itself.
                .w(px(gutter_w))
                .h(px(row_h)),
            )
    }

    /// Determine the color lane index for a lane segment.
    /// For vertical lines (from_col == to_col), uses from_col.
    /// For diagonal connectors (merges or branch creation), uses max(from_col, to_col)
    /// so that a branch connecting to/from main (col 0) is colored with the subbranch's color
    /// (e.g. blue for col 1) rather than main's color (green for col 0).
    pub(super) fn lane_color_index(lane: &crate::vcs::LaneSeg) -> usize {
        lane.from_col.max(lane.to_col)
    }

    /// Collapse each run of consecutive connector rows into a single strip carrying the
    /// union of the run's lane segments. Hiding the swarm-snapshot commits leaves their
    /// connector rows behind, so a merge drew the same `|/` hook once per orphaned row —
    /// a ladder of repeated curves separated by blank strips. One strip per run draws one
    /// curve per merge. Approximate by construction: a lane that travels several columns
    /// across several rows is flattened into one row's worth of segments.
    pub(super) fn collapse_connectors(rows: Vec<crate::vcs::GraphRow>) -> Vec<crate::vcs::GraphRow> {
        let mut out: Vec<crate::vcs::GraphRow> = Vec::with_capacity(rows.len());
        let mut pending: Option<crate::vcs::GraphRow> = None;
        for row in rows {
            if row.hash.is_none() {
                match &mut pending {
                    Some(acc) => {
                        for seg in row.lanes {
                            if !acc.lanes.contains(&seg) {
                                acc.lanes.push(seg);
                            }
                        }
                    }
                    None => pending = Some(row),
                }
            } else {
                out.extend(pending.take());
                out.push(row);
            }
        }
        out.extend(pending);
        out
    }

    /// The ref pills to render for one commit, deduplicated by the *elided* label.
    /// Eliding `quark/<seat>/<ulid>` down to `<seat>` makes two different branches of
    /// the same seat render as the same chip, so a commit carrying two `acp-claude-2`
    /// branches showed `acp-claude-2  acp-claude-2`. Keep the first of each label (git
    /// lists HEAD and local branches first) so the `+N` chip counts only what is hidden.
    pub(super) fn distinct_refs(decos: &[crate::vcs::RefDecoration]) -> Vec<crate::vcs::RefDecoration> {
        let mut seen = std::collections::HashSet::new();
        decos
            .iter()
            .filter(|d| seen.insert(Self::elide_ref_name(&d.name)))
            .cloned()
            .collect()
    }

    /// Elide long branch names like `quark/cli-agy/01KY8CNJT01HHWB...` -> `cli-agy`.
    /// Non-quark refs (e.g. `origin/main`, `origin/HEAD`, `main`) are preserved as-is.
    pub(super) fn elide_ref_name(name: &str) -> String {
        if let Some(clean) = name.strip_prefix("quark/") {
            if let Some((seat, _ulid)) = clean.split_once('/') {
                return seat.to_string();
            }
        }
        name.to_string()
    }

    /// A styled ref badge element with decoration kind styling (HEAD, Local, Remote, Tag).
    pub(super) fn ref_badge(dec: &crate::vcs::RefDecoration, full_name: bool) -> gpui::Div {
        let (bg, text_color) = match dec.kind {
            crate::vcs::RefKind::Head => (theme::success().opacity(0.14), theme::success()),
            crate::vcs::RefKind::LocalBranch => (theme::accent().opacity(0.14), theme::accent()),
            crate::vcs::RefKind::RemoteBranch => (theme::info().opacity(0.14), theme::info()),
            crate::vcs::RefKind::Tag => (theme::warning().opacity(0.14), theme::warning()),
        };

        let name = if full_name {
            dec.name.clone()
        } else {
            Self::elide_ref_name(&dec.name)
        };

        let label_element = if dec.kind == crate::vcs::RefKind::Head {
            h_flex()
                .gap_1()
                .items_center()
                .child(div().child("●"))
                .child(div().child(name))
        } else {
            h_flex().items_center().child(name)
        };

        div()
            .flex_none()
            .px_1p5()
            .py_0p5()
            .rounded_md()
            .text_xs()
            .bg(bg)
            .text_color(text_color)
            .child(label_element)
    }

    /// A styled ref pill badge depending on decoration kind (HEAD, Local, Remote, Tag).
    fn ref_pill(dec: &crate::vcs::RefDecoration) -> impl IntoElement {
        let full_name = dec.name.clone();
        Self::ref_badge(dec, false)
            .id(SharedString::from(format!("ref-pill-{}", dec.name)))
            .max_w(px(DECO_CHIP_MAX_W))
            .truncate()
            .tooltip(move |window, cx| Tooltip::new(full_name.clone()).build(window, cx))
    }

}
