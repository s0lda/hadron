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
/// One graph rail column width in px. Column x-positions are fixed (`col * LANE_W`), so
/// rails stay continuous across rows whatever each row's gutter width is.
const LANE_W: f32 = 14.0;
/// Cap for a `--decorate` ref chip so it cannot squeeze the subject out.
const DECO_CHIP_MAX_W: f32 = 190.0;
/// Fixed metadata column widths, so hash / author / date read as real columns.
const HASH_W: f32 = 58.0;
const AUTHOR_W: f32 = 96.0;
const DATE_W: f32 = 34.0;
/// `gap_2` between a graph row's children.
const ROW_GAP_W: f32 = 8.0;
/// Horizontal chrome around a graph row inside the inspector: the Graph subtab's `px_3`
/// (24) + the row's `px_1` (8) + its transparent `border_1` (2).
const ROW_CHROME_W: f32 = 34.0;
/// Breathing room the subject keeps before refs and metadata columns give way.
const SUBJECT_MIN_W: f32 = 96.0;
/// Narrowest useful ref pill (an elided seat name or `main` plus padding).
const REF_PILL_MIN_W: f32 = 44.0;
/// Width of the `+N` overflow chip.
const REF_OVERFLOW_W: f32 = 28.0;
/// Most ref pills a row shows before the `+N` chip.
const MAX_REF_PILLS: usize = 2;

/// Which trailing metadata columns a graph row shows. Author is dropped before date.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum GraphMetaColumns {
    AuthorAndDate,
    DateOnly,
    None,
}

/// How a graph row renders its ref decorations.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum GraphRefPills {
    /// No room even for the `+N` chip (or the row has no refs).
    Hidden,
    /// Only the `+N` chip; every ref lives in its tooltip.
    OverflowOnly,
    /// Up to `count` pills, each capped at `max_w`, then `+N` for the rest.
    Pills { count: usize, max_w: f32 },
}

/// Responsive layout for one commit row.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct GraphRowLayout {
    pub(super) meta: GraphMetaColumns,
    pub(super) refs: GraphRefPills,
    /// `min_w` for the subject, so refs/metadata are clipped before it collapses to 0px.
    pub(super) subject_min_w: f32,
}

/// Rail gutter width in px.
pub(super) fn gutter_px(gutter: crate::vcs::GraphGutter) -> f32 {
    (gutter.lanes() as f32) * LANE_W
}

/// Lay out one commit row for an inspector `inspector_width` px wide whose rail gutter is
/// `gutter_w` px and which carries `ref_count` distinct refs. Space is given up in order:
/// author, then date, then ref pills (2 → 1 → `+N` only → hidden); the subject keeps
/// [`SUBJECT_MIN_W`] throughout. Metadata columns depend only on width and gutter, never on
/// the row's refs, so neighbouring rows keep aligned columns.
pub(super) fn graph_row_layout(inspector_width: f32, gutter_w: f32, ref_count: usize) -> GraphRowLayout {
    // Space after the gutter, the hash column and the subject's own gap.
    let after_hash = inspector_width - ROW_CHROME_W - gutter_w - (ROW_GAP_W + HASH_W) - ROW_GAP_W;
    let spare = after_hash - SUBJECT_MIN_W;
    let date_w = ROW_GAP_W + DATE_W;
    let author_w = ROW_GAP_W + AUTHOR_W;
    // Metadata columns only show while one compact pill and the `+N` chip still fit.
    let ref_reserve = ROW_GAP_W + REF_PILL_MIN_W + ROW_GAP_W + REF_OVERFLOW_W;
    let (meta, meta_w) = if spare >= ref_reserve + date_w + author_w {
        (GraphMetaColumns::AuthorAndDate, date_w + author_w)
    } else if spare >= ref_reserve + date_w {
        (GraphMetaColumns::DateOnly, date_w)
    } else {
        (GraphMetaColumns::None, 0.0)
    };
    let budget = (spare - meta_w).max(0.0);
    let overflow_w = ROW_GAP_W + REF_OVERFLOW_W;
    let refs = if ref_count == 0 {
        GraphRefPills::Hidden
    } else {
        (1..=ref_count.min(MAX_REF_PILLS))
            .rev()
            .find_map(|count| {
                let chip = if ref_count > count { overflow_w } else { 0.0 };
                let per = (budget - chip) / count as f32 - ROW_GAP_W;
                (per >= REF_PILL_MIN_W).then(|| GraphRefPills::Pills {
                    count,
                    max_w: per.min(DECO_CHIP_MAX_W),
                })
            })
            .unwrap_or(if budget >= overflow_w {
                GraphRefPills::OverflowOnly
            } else {
                GraphRefPills::Hidden
            })
    };
    GraphRowLayout {
        meta,
        refs,
        subject_min_w: after_hash.clamp(0.0, SUBJECT_MIN_W),
    }
}

/// Shorten git's `%ar` relative date for the fixed-width date column:
/// `"3 days ago"` → `"3d"`, `"2 hours ago"` → `"2h"`, `"1 year, 2 months ago"` → `"1y"`.
/// Anything unrecognised is returned trimmed but otherwise unchanged.
pub(super) fn compact_relative_date(raw: &str) -> String {
    let trimmed = raw.trim();
    let head = trimmed.split(',').next().unwrap_or(trimmed).trim();
    let head = head.strip_suffix(" ago").unwrap_or(head);
    let mut parts = head.split_whitespace();
    let (Some(n), Some(unit), None) = (parts.next(), parts.next(), parts.next()) else {
        return trimmed.to_string();
    };
    if n.parse::<u64>().is_err() {
        return trimmed.to_string();
    }
    let suffix = match unit.trim_end_matches('s') {
        "second" => "s",
        "minute" => "m",
        "hour" => "h",
        "day" => "d",
        "week" => "w",
        "month" => "mo",
        "year" => "y",
        _ => return trimmed.to_string(),
    };
    format!("{n}{suffix}")
}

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
    /// collapse orphaned connector runs when unfiltered, and pair every row with its
    /// adaptive rail gutter (`vcs::layout_graph_rows`; dot-only while searching).
    ///
    /// Derived state on purpose. GPUI re-renders the whole window on every hover
    /// transition, and doing this work *in* the render was what made the tab lag: an
    /// uncapped `git log` re-parsed per mouse-move. Call this wherever an input changes
    /// — the graph string, query, or search filter — and never from a render path.
    pub(in crate::app) fn rebuild_graph_rows(&mut self) {
        let show_snapshots = self.git_graph_query.include_snapshots;
        let query = self.git_graph_filter_query.as_str();
        let rows = match self.git_log_graph.as_deref() {
            Some(graph) => Self::build_graph_rows(graph, show_snapshots, query),
            None => Vec::new(),
        };
        self.git_graph_rows = crate::vcs::layout_graph_rows(rows, !query.trim().is_empty());
        if self
            .git_cursor_graph
            .is_some_and(|ix| ix >= self.git_graph_rows.len())
        {
            self.git_cursor_graph = None;
        }
        // Every cached item height belongs to the old row set.
        self.git_graph_list.reset(self.git_graph_rows.len());
    }

    /// Start a scope/snapshot graph load (the only path that sets `git_graph_loading`):
    /// bump [`Chamber::git_graph_load_seq`] so every earlier ticket is superseded, and
    /// return the ticket the walk must hand back to [`Chamber::apply_graph_load`].
    pub(in crate::app) fn next_graph_load_ticket(&mut self) -> crate::app::GraphLoadTicket {
        let ticket = self.current_graph_load_ticket().superseding(self.git_graph_query);
        self.git_graph_load_seq = ticket.seq;
        ticket
    }

    /// Ticket for a refresh walk (poll, fetch, init, tab switch) that must not supersede a
    /// scope load in flight: it applies only if no newer scope load starts meanwhile.
    /// Refreshes may skip applying (failed init, stale worktree seq), so they must never
    /// own `git_graph_loading`.
    pub(in crate::app) fn current_graph_load_ticket(&self) -> crate::app::GraphLoadTicket {
        crate::app::GraphLoadTicket {
            seq: self.git_graph_load_seq,
            query: self.git_graph_query,
        }
    }

    /// Apply a background `git log --graph` walk — only if it was walked for the query
    /// the Graph tab shows *now* and no newer load has started since it was issued, so a
    /// slow walk for a previous scope (or an older walk for the same scope) never lands
    /// over the current one. Returns whether it was applied.
    pub(in crate::app) fn apply_graph_load(
        &mut self,
        ticket: crate::app::GraphLoadTicket,
        graph: Option<String>,
    ) -> bool {
        if ticket != self.current_graph_load_ticket() {
            return false;
        }
        self.git_graph_loading = false;
        self.git_log_graph = graph;
        self.rebuild_graph_rows();
        true
    }

    /// Switch the Graph tab's scope / snapshot toggle and re-walk history on the
    /// background executor (never on the UI thread).
    pub(super) fn set_graph_query(&mut self, query: crate::vcs::GraphQuery, cx: &mut Context<Self>) {
        if query == self.git_graph_query {
            return;
        }
        self.git_graph_query = query;
        self.git_cursor_graph = None;
        // Re-apply the snapshot row filter to what is loaded while the walk runs.
        self.rebuild_graph_rows();
        self.git_graph_loading = true;
        let ticket = self.next_graph_load_ticket();
        let root = crate::vcs::repo_root_of(&self.path).to_path_buf();
        cx.spawn(async move |this, cx| {
            let bg_root = root.clone();
            let graph = cx
                .background_executor()
                .spawn(async move { ticket.load(&bg_root) })
                .await;
            let _ = this.update(cx, |chamber, cx| {
                if crate::vcs::repo_root_of(&chamber.path) == root.as_path()
                    && chamber.apply_graph_load(ticket, graph)
                {
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    /// A `hadron`-authored `before <seat>` commit — the daemon's own pre-turn snapshot.
    /// Most are only reachable from `refs/hadron/snapshots/*` (excluded from the walk
    /// unless the toggle is on); this row filter catches the few reachable from branches.
    pub(super) fn is_swarm_snapshot(row: &crate::vcs::GraphRow) -> bool {
        row.author.as_deref() == Some("hadron") && row.subject.starts_with("before ")
    }

    /// `All` / `Current` / `First-parent` capsule tabs; a click re-walks in the background.
    fn graph_scope_tabs(query: crate::vcs::GraphQuery, cx: &mut Context<Self>) -> impl IntoElement {
        let mut bar = widgets::capsule_tab_bar("git-graph-scope");
        for (ix, scope) in crate::vcs::GraphScope::ALL.into_iter().enumerate() {
            bar = bar.child(
                widgets::capsule_tab_pill(("git-graph-scope-pill", ix), query.scope == scope)
                    .child(scope.label())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let next = crate::vcs::GraphQuery {
                            scope,
                            ..this.git_graph_query
                        };
                        this.set_graph_query(next, cx);
                    })),
            );
        }
        bar
    }

    pub(super) fn git_graph_section(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let query = self.git_graph_query;
        let trimmed_query = self.git_graph_filter_query.trim().to_string();
        let has_query = !trimmed_query.is_empty();
        let commit_count = self
            .git_graph_rows
            .iter()
            .filter(|d| d.row.hash.is_some())
            .count();
        let noun = if commit_count == 1 { "commit" } else { "commits" };
        let count_label = if has_query {
            format!("{commit_count} matching")
        } else {
            format!("{commit_count} {noun}")
        };

        let title = h_flex()
            .min_w_0()
            .items_center()
            .gap_2()
            .child(widgets::panel_eyebrow("Commit graph"))
            .child(
                div()
                    .flex_none()
                    .px_2()
                    .py_0p5()
                    .rounded_full()
                    .text_xs()
                    .bg(theme::bg_elevated())
                    .border_1()
                    .border_color(theme::hairline_border())
                    .text_color(theme::text_secondary())
                    .child(count_label),
            )
            .when(self.git_graph_loading, |d| {
                d.child(
                    div()
                        .flex_none()
                        .text_xs()
                        .text_color(theme::text_muted())
                        .child("Loading…"),
                )
            });

        let scope_tabs = Self::graph_scope_tabs(query, cx);

        let snapshots = query.include_snapshots;
        let snapshot_toggle = widgets::filter_pill("snapshot-toggle", snapshots)
            .tooltip(|window, cx| {
                Tooltip::new("Include swarm snapshots and archived/reaped refs").build(window, cx)
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                let next = crate::vcs::GraphQuery {
                    include_snapshots: !this.git_graph_query.include_snapshots,
                    ..this.git_graph_query
                };
                this.set_graph_query(next, cx);
            }))
            .child(
                h_flex()
                    .items_center()
                    .gap_1()
                    .when(snapshots, |d| d.child(Icon::new(IconName::Check).xsmall()))
                    .child("Snapshots"),
            );

        let header = h_flex()
            .w_full()
            .min_w_0()
            .flex_wrap()
            .justify_between()
            .items_center()
            .gap_2()
            .child(title)
            .child(
                h_flex()
                    .min_w_0()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(scope_tabs)
                    .child(snapshot_toggle),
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

        // Rows come from `git_graph_rows` (rebuilt on load, query change, and search),
        // never re-parsed here: this function runs on every hover transition.
        let body: gpui::AnyElement = if self.git_log_graph.is_none() {
            if self.git_graph_loading {
                Self::muted("Loading commit graph…").into_any_element()
            } else {
                Self::muted("Failed to load commit graph.").into_any_element()
            }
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

        let hint = |keys: &'static [&'static str], label: &'static str| {
            let mut group = h_flex().flex_none().items_center().gap_1();
            for key in keys {
                group = group.child(widgets::kbd_hint(*key));
            }
            group.child(div().child(label))
        };
        let footer = h_flex()
            .w_full()
            .min_w_0()
            .flex_wrap()
            .items_center()
            .gap_3()
            .pt_1()
            .text_xs()
            .text_color(theme::text_muted())
            .child(hint(&["j", "k"], "Move"))
            .child(hint(&["Enter"], "Expand"))
            .child(hint(&["[", "]"], "Subtab"))
            .child(div().child("Right-click to copy"));

        v_flex()
            .size_full()
            .gap_1()
            .text_sm()
            .child(header.flex_none())
            .child(search_bar.flex_none())
            .child(body)
            .child(footer.flex_none())
    }

    /// One row of the commit graph, built on demand by the virtual list — so only the
    /// rows on screen (plus overdraw) ever construct elements or paint a lane canvas.
    fn graph_row(&self, ix: usize, cx: &mut Context<Self>) -> gpui::AnyElement {
        let Some(display) = self.git_graph_rows.get(ix) else {
            return div().into_any_element();
        };
        let row = &display.row;
        let gutter = display.gutter();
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
            .child(Self::render_rail_canvas(row, gutter, row_h));

        let Some(hash) = &row.hash else {
            return line.into_any_element();
        };

        let full_hash = row.full_hash.clone().unwrap_or_else(|| hash.clone());
        let is_selected = self.git_selected_commit.as_deref() == Some(full_hash.as_str());

        line = line.child(
            div()
                .flex_none()
                .w(px(HASH_W))
                .overflow_hidden()
                .font_family(cx.theme().mono_font_family.clone())
                .text_xs()
                .text_color(theme::text_muted())
                .child(hash.clone()),
        );

        let refs = Self::distinct_refs(&row.decorations);
        let layout = graph_row_layout(self.prefs.inspector_width, gutter_px(gutter), refs.len());
        let (shown_refs, hidden_refs, pill_max_w): (&[_], &[_], f32) = match layout.refs {
            GraphRefPills::Hidden => (&[], &[], 0.0),
            GraphRefPills::OverflowOnly => (&[], &refs[..], 0.0),
            GraphRefPills::Pills { count, max_w } => {
                let n = count.min(refs.len());
                (&refs[..n], &refs[n..], max_w)
            }
        };
        for dec in shown_refs {
            line = line.child(Self::ref_pill(dec, pill_max_w));
        }
        let overflow_count = hidden_refs.len();
        if overflow_count > 0 {
            let overflow_decos: Vec<crate::vcs::RefDecoration> = hidden_refs.to_vec();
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
                .min_w(px(layout.subject_min_w))
                .truncate()
                .text_color(theme::text())
                .child(row.subject.clone()),
        );
        let show_author = layout.meta == GraphMetaColumns::AuthorAndDate;
        let show_date = layout.meta != GraphMetaColumns::None;
        if let Some(author) = row.author.as_ref().filter(|_| show_author) {
            line = line.child(
                div()
                    .flex_none()
                    .w(px(AUTHOR_W))
                    .min_w_0()
                    .truncate()
                    .text_xs()
                    .text_color(theme::text_muted())
                    .child(author.clone()),
            );
        }
        if let Some(date) = row.relative_date.as_ref().filter(|_| show_date) {
            let full_date = date.clone();
            line = line.child(
                div()
                    .id(("graph-row-date", ix))
                    .flex_none()
                    .w(px(DATE_W))
                    .text_right()
                    .text_xs()
                    .text_color(theme::text_muted())
                    .tooltip(move |window, cx| Tooltip::new(full_date.clone()).build(window, cx))
                    .child(compact_relative_date(date)),
            );
        }

        let is_cursor = self.git_cursor_graph == Some(ix);
        let click_hash = full_hash.clone();
        let payloads = Self::commit_context_payloads(row);
        let view = cx.entity().clone();
        // The border stays `border_1` in every state (transparent when idle) so the
        // cursor ring never shifts the rail canvas by a pixel.
        line = line
            .cursor_pointer()
            .when(!is_selected, |d| d.hover(|s| s.bg(theme::surface_hover())))
            .when(is_selected, |d| d.bg(theme::accent().opacity(0.14)))
            .when(is_cursor, |d| d.border_color(theme::accent()))
            .when(is_cursor && !is_selected, |d| d.bg(theme::surface_hover()))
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
            let continuation_rail = Self::render_rail_continuation_canvas(row, gutter);
            // `gap_2` matches the commit line, so the diff panel starts under the hash column.
            let expanded_panel = h_flex()
                .w_full()
                .gap_2()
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
    /// A dot-only (search) gutter has no rails to continue.
    pub(super) fn render_rail_continuation_canvas(
        row: &crate::vcs::GraphRow,
        gutter: crate::vcs::GraphGutter,
    ) -> impl IntoElement {
        let gutter_w = gutter_px(gutter);
        let is_dark = theme::is_dark();
        let mut active_cols = Vec::new();
        if matches!(gutter, crate::vcs::GraphGutter::Rails { .. }) {
            for lane in &row.lanes {
                if !active_cols.contains(&lane.to_col) {
                    active_cols.push(lane.to_col);
                }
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
                            let color = gpui::rgb(lane_color_rgb(col, is_dark));
                            let line_w = px(2.0);
                            let line_bounds = gpui::Bounds {
                                origin: gpui::point(x - line_w / 2.0, bounds.origin.y),
                                size: gpui::size(line_w, h),
                            };
                            window.paint_quad(gpui::fill(line_bounds, color));
                        }
                    },
                )
                .size_full(),
            )
    }

    /// Render graph lanes and the commit dot on a GPUI canvas, `gutter.lanes()` wide.
    /// Dots are semantic: solid for a commit, hollow for a merge (`parents > 1`), and
    /// an accent halo on `HEAD`. A dot-only gutter (search results) paints just the dot,
    /// in column 0, keeping the colour of its real lane.
    pub(super) fn render_rail_canvas(
        row: &crate::vcs::GraphRow,
        gutter: crate::vcs::GraphGutter,
        row_h: f32,
    ) -> impl IntoElement {
        let dot_only = matches!(gutter, crate::vcs::GraphGutter::DotOnly);
        let lanes = if dot_only { Vec::new() } else { row.lanes.clone() };
        let node = row.node_col.map(|col| (if dot_only { 0 } else { col }, col));
        let is_merge = row.parents.len() > 1;
        let is_head = row
            .decorations
            .iter()
            .any(|d| d.kind == crate::vcs::RefKind::Head);
        let gutter_w = gutter_px(gutter);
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

                    if let Some((draw_col, color_col)) = node {
                        let nx = bounds.origin.x + px((draw_col as f32) * LANE_W + LANE_W / 2.0);
                        let ny = bounds.origin.y + h / 2.0;
                        let node_color = gpui::rgb(lane_color_rgb(color_col, is_dark));
                        let disc = |r: Pixels, color: gpui::Rgba, window: &mut Window| {
                            let b = gpui::Bounds {
                                origin: gpui::point(nx - r, ny - r),
                                size: gpui::size(r * 2.0, r * 2.0),
                            };
                            window.paint_quad(gpui::fill(b, color).corner_radii(r));
                        };

                        if is_head {
                            // Accent halo: fits inside one 14px lane (radius 7).
                            disc(px(7.0), theme::accent(), window);
                        }
                        // Field-coloured ring so the dot sits *on* the lane.
                        disc(px(5.5), theme::field_base(), window);
                        disc(px(4.0), node_color, window);
                        if is_merge {
                            // Hollow merge dot: punch the centre back to the field.
                            disc(px(2.0), theme::field_base(), window);
                        }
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
    fn ref_pill(dec: &crate::vcs::RefDecoration, max_w: f32) -> impl IntoElement {
        let full_name = dec.name.clone();
        Self::ref_badge(dec, false)
            .id(SharedString::from(format!("ref-pill-{}", dec.name)))
            .max_w(px(max_w))
            .truncate()
            .tooltip(move |window, cx| Tooltip::new(full_name.clone()).build(window, cx))
    }

}
