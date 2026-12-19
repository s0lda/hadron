//! Interactive `Visualizer > Dependencies` (Workspace Crates & Modules) UI.
//!
//! Displays the workspace Cargo dependency topology computed off-thread into
//! `CachedCrateGraph`, with:
//! - Compact persistent top search/filter/chips dock (`VisualizerSplitSlot::CratesDock`)
//! - Zoom/pan/click-to-select layered crate dependency canvas (`canvas(...).size_full()`)
//!   connected by Bezier `depends_on` curves and live working-tree direct/downstream
//!   blast-radius highlights
//! - Persistent bottom Crate & Intra-Crate Module Inspector
//!   (`VisualizerSplitSlot::CratesInspector`) with dependency jump chips and relative
//!   path copy action.
//!
//! Strictly `UI Is Display Only`: performs zero disk I/O or subprocesses on the
//! render thread.

use super::visualizer::{SwarmCanvasPalette, VisualizerSplitSlot};
use super::*;
use gpui::{Hsla, MouseButton, PathBuilder, ScrollDelta, SharedString, canvas, point};
use gpui_component::tooltip::Tooltip;
use std::collections::{HashMap, HashSet};

pub(crate) const CRATES_ZOOM_MIN: f32 = 0.6;
pub(crate) const CRATES_ZOOM_MAX: f32 = 2.2;

pub(crate) fn clamp_crates_zoom(raw: f32) -> f32 {
    if !raw.is_finite() {
        return 1.0;
    }
    raw.clamp(CRATES_ZOOM_MIN, CRATES_ZOOM_MAX)
}

pub(crate) fn clamp_crates_pan(pan: (f32, f32)) -> (f32, f32) {
    let x = if pan.0.is_finite() {
        pan.0.clamp(-1.2, 1.2)
    } else {
        0.0
    };
    let y = if pan.1.is_finite() {
        pan.1.clamp(-1.2, 1.2)
    } else {
        0.0
    };
    (x, y)
}

/// Transform normalized `(u, v)` coordinates through current `zoom` and `pan`
/// around the canvas center `(0.5, 0.5)`.
pub(crate) fn transform_crate_uv(u: f32, v: f32, zoom: f32, pan: (f32, f32)) -> (f32, f32) {
    let z = clamp_crates_zoom(zoom);
    let (px_off, py_off) = clamp_crates_pan(pan);
    (0.5 + (u - 0.5) * z + px_off, 0.5 + (v - 0.5) * z + py_off)
}

/// Computes normalized viewport coordinates `(u, v)` in `[0.16, 0.84]` for each crate position
/// so that both the Bezier dependency canvas and the positioned crate node cards share the exact
/// same anchor points regardless of container resize.
pub(crate) fn compute_normalized_crate_coords(
    crate_positions: &HashMap<String, (f32, f32)>,
) -> HashMap<String, (f32, f32)> {
    if crate_positions.is_empty() {
        return HashMap::new();
    }

    let mut min_x = f32::MAX;
    let mut max_x = f32::MIN;
    let mut min_y = f32::MAX;
    let mut max_y = f32::MIN;

    for &(x, y) in crate_positions.values() {
        min_x = min_x.min(x);
        max_x = max_x.max(x);
        min_y = min_y.min(y);
        max_y = max_y.max(y);
    }

    let span_x = max_x - min_x;
    let span_y = max_y - min_y;

    let mut out = HashMap::with_capacity(crate_positions.len());
    for (name, &(x, y)) in crate_positions {
        let u = if span_x.abs() < 1e-3 {
            0.5
        } else {
            0.22 + ((x - min_x) / span_x) * 0.56
        };
        let v = if span_y.abs() < 1e-3 {
            0.5
        } else {
            0.16 + ((y - min_y) / span_y) * 0.68
        };
        out.insert(name.clone(), (u, v));
    }
    out
}

pub(crate) fn sorted_crate_names(crate_positions: &HashMap<String, (f32, f32)>) -> Vec<String> {
    let mut names: Vec<String> = crate_positions.keys().cloned().collect();
    names.sort();
    names
}

pub(crate) fn filter_crate_names(
    all_crates: &[String],
    query: &str,
    only_modified: bool,
    direct: &HashSet<String>,
    impacted: &HashSet<String>,
) -> Vec<String> {
    let needle = query.trim().to_lowercase();
    all_crates
        .iter()
        .filter(|name| {
            let matches_query = needle.is_empty() || name.to_lowercase().contains(&needle);
            let matches_mod =
                !only_modified || direct.contains(*name) || impacted.contains(*name);
            matches_query && matches_mod
        })
        .cloned()
        .collect()
}

pub(crate) fn crate_copy_path_payload(crate_name: &str, rel_dir: &str) -> Option<(String, String)> {
    let trimmed = rel_dir.trim();
    if trimmed.is_empty() {
        return None;
    }
    Some((
        trimmed.to_string(),
        format!("Copied path for {crate_name}: {trimmed}"),
    ))
}

pub(crate) fn sorted_crate_edges(
    edges: &[hadron_forge::topology::TopologyEdge],
    crate_name: &str,
) -> (Vec<String>, Vec<String>) {
    let mut deps: Vec<String> = edges
        .iter()
        .filter(|e| e.relation == "depends_on" && e.source_id == crate_name)
        .map(|e| e.target_id.clone())
        .collect();
    deps.sort();
    deps.dedup();

    let mut dependents: Vec<String> = edges
        .iter()
        .filter(|e| e.relation == "depends_on" && e.target_id == crate_name)
        .map(|e| e.source_id.clone())
        .collect();
    dependents.sort();
    dependents.dedup();

    (deps, dependents)
}

pub(crate) fn crate_node_card_width(inspector_width: f32) -> f32 {
    if inspector_width <= 0.0 {
        168.0
    } else {
        (inspector_width * 0.28).clamp(112.0, 168.0)
    }
}

pub(crate) fn crate_tooltip_text(
    name: &str,
    layer_ix: usize,
    dep_count: usize,
    rdep_count: usize,
    is_direct: bool,
    is_impacted: bool,
) -> String {
    let status = if is_direct {
        " · Direct Modified"
    } else if is_impacted {
        " · Downstream Impacted"
    } else {
        ""
    };
    format!("{name} · Layer L{layer_ix} · {dep_count} deps · {rdep_count} rdeps{status}")
}

pub(crate) fn crate_inspector_links_row(
    deps_chips: Vec<gpui::AnyElement>,
    dependents_chips: Vec<gpui::AnyElement>,
) -> gpui::Div {
    let deps_empty = deps_chips.is_empty();
    let dependents_empty = dependents_chips.is_empty();

    h_flex()
        .w_full()
        .min_w_0()
        .flex_wrap()
        .gap_x_4()
        .gap_y_1p5()
        .items_center()
        .text_xs()
        .child(
            h_flex()
                .min_w_0()
                .max_w_full()
                .flex_wrap()
                .gap_1p5()
                .items_center()
                .child(div().flex_shrink_0().text_color(theme::text_muted()).child("Dependencies:"))
                .children(deps_chips)
                .when(deps_empty, |row| {
                    row.child(div().text_color(theme::text_muted()).child("None"))
                }),
        )
        .child(
            h_flex()
                .min_w_0()
                .max_w_full()
                .flex_wrap()
                .gap_1p5()
                .items_center()
                .child(div().flex_shrink_0().text_color(theme::text_muted()).child("Dependents:"))
                .children(dependents_chips)
                .when(dependents_empty, |row| {
                    row.child(div().text_color(theme::text_muted()).child("None"))
                }),
        )
}

#[cfg(test)]
pub(crate) fn crates_deps_resizable_body(
    dock: impl IntoElement,
    dock_height: f32,
    canvas_area: impl IntoElement,
    inspector: Option<(gpui::AnyElement, f32)>,
) -> gpui::Stateful<gpui::Div> {
    use super::visualizer::{
        VisualizerVSplitPane, clamp_visualizer_split_height, visualizer_v_split_layout,
    };

    let static_splitter = || {
        div()
            .flex()
            .items_center()
            .justify_center()
            .flex_none()
            .w_full()
            .h(px(5.0))
            .child(div().w_full().h(px(1.0)).bg(theme::hairline_border()))
            .into_any_element()
    };
    let top = VisualizerVSplitPane {
        height: clamp_visualizer_split_height(VisualizerSplitSlot::CratesDock, dock_height),
        element: dock.into_any_element(),
        splitter: Some(static_splitter()),
    };
    let bottom = inspector
        .into_iter()
        .map(|(el, h)| VisualizerVSplitPane {
            height: clamp_visualizer_split_height(VisualizerSplitSlot::CratesInspector, h),
            element: el,
            splitter: Some(static_splitter()),
        })
        .collect();
    visualizer_v_split_layout(
        "crates-deps-v-split",
        Some(top),
        140.0,
        canvas_area.into_any_element(),
        bottom,
    )
}

impl super::Chamber {
    pub(super) fn crates_and_modules_view(&self, cx: &mut Context<Self>) -> impl IntoElement {
        if self.cached_crate_graph.borrow().is_none() {
            self.warm_visualizer_graphs(cx);
        }

        let cache_ref = self.cached_crate_graph.borrow();
        let mode_switcher = self.visualizer_mode_switcher_header(cx);

        let Some(cached) = cache_ref.as_ref() else {
            return v_flex()
                .id("crates-modules-container")
                .size_full()
                .bg(theme::canvas_base())
                .child(
                    h_flex()
                        .w_full()
                        .min_w_0()
                        .flex_wrap()
                        .justify_between()
                        .items_center()
                        .px_4()
                        .py_2()
                        .border_b_1()
                        .border_color(theme::hairline_border())
                        .child(mode_switcher),
                )
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .p_4()
                        .child(widgets::empty_state(
                            Some(IconName::Network),
                            "Building Dependency Topology",
                            "Indexing workspace packages, dependency layers, and module imports...",
                        )),
                )
                .into_any_element();
        };
        let selected_crate = self.visualizer_selected_crate.clone();
        let is_revalidating = self.cached_crate_graph_loading.get();
        let palette = SwarmCanvasPalette::for_theme();
        let card_w = crate_node_card_width(self.prefs.inspector_width);
        let zoom = clamp_crates_zoom(self.visualizer_crates_zoom);
        let pan = clamp_crates_pan(self.visualizer_crates_pan);
        let is_view_transformed =
            (zoom - 1.0).abs() > 0.01 || pan.0.abs() > 0.005 || pan.1.abs() > 0.005;

        // Header Stats
        let hud_stats = h_flex()
            .flex_wrap()
            .min_w_0()
            .max_w_full()
            .gap_2()
            .items_center()
            .when(is_revalidating, |this| {
                this.child(
                    div()
                        .px_2p5()
                        .py_1()
                        .rounded_full()
                        .bg(theme::bg_elevated())
                        .border_1()
                        .border_color(theme::hairline_border())
                        .text_xs()
                        .text_color(theme::text_muted())
                        .child("Checking changes…"),
                )
            })
            .child(
                div()
                    .id("crates-stat-packages")
                    .px_2p5()
                    .py_1()
                    .rounded_full()
                    .bg(theme::bg_elevated())
                    .border_1()
                    .border_color(theme::hairline_border())
                    .text_xs()
                    .text_color(theme::accent())
                    .tooltip(|window, cx| {
                        Tooltip::new("Workspace crates discovered in Cargo.toml").build(window, cx)
                    })
                    .child(format!("{} Packages", cached.crate_positions.len())),
            )
            .child(
                div()
                    .id("crates-stat-deps")
                    .px_2p5()
                    .py_1()
                    .rounded_full()
                    .bg(theme::bg_elevated())
                    .border_1()
                    .border_color(theme::hairline_border())
                    .text_xs()
                    .text_color(theme::text_secondary())
                    .tooltip(|window, cx| {
                        Tooltip::new("Inter-crate dependency edges across workspace")
                            .build(window, cx)
                    })
                    .child(format!("{} Dependencies", cached.topology.edges.len())),
            )
            .when(!cached.direct_modified_crates.is_empty(), |this| {
                this.child(
                    div()
                        .id("crates-stat-modified")
                        .px_2p5()
                        .py_1()
                        .rounded_full()
                        .bg(theme::warning().opacity(0.18))
                        .border_1()
                        .border_color(theme::warning().opacity(0.4))
                        .text_xs()
                        .text_color(theme::warning())
                        .tooltip(|window, cx| {
                            Tooltip::new("Crates with uncommitted changes in the workspace")
                                .build(window, cx)
                        })
                        .child(format!("{} Direct Modified", cached.direct_modified_crates.len())),
                )
            })
            .when(!cached.downstream_impacted_crates.is_empty(), |this| {
                this.child(
                    div()
                        .id("crates-stat-impacted")
                        .px_2p5()
                        .py_1()
                        .rounded_full()
                        .bg(theme::info().opacity(0.18))
                        .border_1()
                        .border_color(theme::info().opacity(0.4))
                        .text_xs()
                        .text_color(theme::info())
                        .tooltip(|window, cx| {
                            Tooltip::new("Downstream crates transitively affected by modified crates")
                                .build(window, cx)
                        })
                        .child(format!(
                            "{} Downstream Impacted",
                            cached.downstream_impacted_crates.len()
                        )),
                )
            });

        let header = h_flex()
            .w_full()
            .min_w_0()
            .overflow_hidden()
            .flex_wrap()
            .gap_2()
            .justify_between()
            .items_center()
            .px_4()
            .py_2()
            .border_b_1()
            .border_color(theme::hairline_border())
            .child(mode_switcher)
            .child(hud_stats);

        if cached.crate_positions.is_empty() {
            return v_flex()
                .id("crates-modules-container")
                .size_full()
                .bg(theme::canvas_base())
                .child(header)
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .p_4()
                        .child(widgets::empty_state(
                            Some(IconName::Network),
                            "No Workspace Crates Found",
                            "Open a Cargo workspace with crates to inspect dependency layers and module imports.",
                        )),
                )
                .into_any_element();
        }

        // Filter state for crate chips dock + canvas node dimming
        let sorted_crates = sorted_crate_names(&cached.crate_positions);
        let crate_query = self.visualizer_crate_filter_query.as_str();
        let trimmed_crate_query = crate_query.trim().to_string();
        let has_crate_query = !trimmed_crate_query.is_empty();
        let only_modified = self.visualizer_crates_only_modified;
        let has_crate_filter = has_crate_query || only_modified;
        let visible_crates = filter_crate_names(
            &sorted_crates,
            crate_query,
            only_modified,
            &cached.direct_modified_crates,
            &cached.downstream_impacted_crates,
        );
        let visible_set: HashSet<String> = visible_crates.iter().cloned().collect();

        let crate_filter_bar = h_flex()
            .w_full()
            .min_w_0()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap_2()
            .px_4()
            .py_1p5()
            .border_b_1()
            .border_color(theme::hairline_border())
            .bg(theme::glass_card().opacity(0.35))
            .child(
                h_flex()
                    .flex_1()
                    .min_w(px(140.0))
                    .items_center()
                    .gap_1p5()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        Icon::new(IconName::Search)
                            .xsmall()
                            .text_color(theme::text_muted()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(Input::new(&self.visualizer_crate_filter_input).xsmall().w_full()),
                    )
                    .when(has_crate_query, |row| {
                        row.child(
                            widgets::chip_button("vis-crate-filter-clear")
                                .px_1p5()
                                .py_0p5()
                                .tooltip(|window, cx| {
                                    Tooltip::new("Clear crate filter").build(window, cx)
                                })
                                .child(Icon::new(IconName::Close).xsmall())
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.visualizer_crate_filter_input
                                        .update(cx, |s, cx| s.set_value("", window, cx));
                                    this.visualizer_crate_filter_query.clear();
                                    cx.notify();
                                })),
                        )
                    }),
            )
            .child(
                h_flex()
                    .flex_shrink_0()
                    .items_center()
                    .gap_1p5()
                    .child(
                        widgets::filter_pill("vis-crates-only-modified", only_modified)
                            .tooltip(|window, cx| {
                                Tooltip::new(
                                    "Show only direct modified or downstream impacted crates",
                                )
                                .build(window, cx)
                            })
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap_1()
                                    .when(only_modified, |d| {
                                        d.child(Icon::new(IconName::Check).xsmall())
                                    })
                                    .child("Modified / Impacted"),
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.visualizer_crates_only_modified =
                                    !this.visualizer_crates_only_modified;
                                cx.notify();
                            })),
                    )
                    .when(has_crate_filter, |row| {
                        row.child(
                            div()
                                .text_xs()
                                .text_color(theme::text_muted())
                                .child(format!("{}/{}", visible_crates.len(), sorted_crates.len())),
                        )
                    }),
            );

        // Canvas element with Bezier dependency curves and zoom/pan transformed layers
        let edges_list = cached.topology.edges.clone();
        let base_coords = compute_normalized_crate_coords(&cached.crate_positions);
        let transformed_coords: HashMap<String, (f32, f32)> = base_coords
            .iter()
            .map(|(name, &(u, v))| (name.clone(), transform_crate_uv(u, v, zoom, pan)))
            .collect();
        let coords_for_paint = transformed_coords.clone();
        let sel_crate = selected_crate.clone();
        let direct_mod = cached.direct_modified_crates.clone();
        let downstream_imp = cached.downstream_impacted_crates.clone();
        let visible_set_for_paint = visible_set.clone();
        let view_weak_bounds = cx.entity().downgrade();

        let canvas_elem = canvas(
            move |bounds, _window, cx| {
                let w = f32::from(bounds.size.width);
                let h = f32::from(bounds.size.height);
                if let Some(view) = view_weak_bounds.upgrade() {
                    view.read(cx).visualizer_crates_canvas_size.set((w, h));
                }
                bounds
            },
            move |bounds, _, window, _cx| {
                let w = f32::from(bounds.size.width);
                let h = f32::from(bounds.size.height);
                let origin_x = f32::from(bounds.origin.x);
                let origin_y = f32::from(bounds.origin.y);

                let project_uv = |u: f32, v: f32| -> (f32, f32) {
                    (origin_x + w * u, origin_y + h * v)
                };

                // Draw Bezier edges
                for edge in &edges_list {
                    if edge.relation == "depends_on" {
                        if let (Some(&(u1, v1)), Some(&(u2, v2))) = (
                            coords_for_paint.get(&edge.source_id),
                            coords_for_paint.get(&edge.target_id),
                        ) {
                            let (sx1, sy1) = project_uv(u1, v1);
                            let (sx2, sy2) = project_uv(u2, v2);

                            let mut builder = PathBuilder::stroke(px(1.75));
                            builder.move_to(point(px(sx1), px(sy1)));
                            let mid_y = (sy1 + sy2) * 0.5;
                            builder.cubic_bezier_to(
                                point(px(sx2), px(sy2)),
                                point(px(sx1), px(mid_y)),
                                point(px(sx2), px(mid_y)),
                            );

                            if let Ok(path) = builder.build() {
                                let is_sel_edge =
                                    sel_crate.as_deref() == Some(edge.source_id.as_str())
                                        || sel_crate.as_deref() == Some(edge.target_id.as_str());
                                let edge_matches = !has_crate_filter
                                    || visible_set_for_paint.contains(&edge.source_id)
                                    || visible_set_for_paint.contains(&edge.target_id);
                                let base_edge_color = if is_sel_edge {
                                    palette.dep_edge_selected
                                } else if direct_mod.contains(&edge.target_id) {
                                    palette.dep_edge_modified
                                } else if downstream_imp.contains(&edge.source_id) {
                                    palette.dep_edge_impacted
                                } else {
                                    palette.dep_edge_neutral
                                };
                                let edge_color = if edge_matches {
                                    base_edge_color
                                } else {
                                    base_edge_color.opacity(0.22)
                                };
                                window.paint_path(path, edge_color);
                            }
                        }
                    }
                }
            },
        )
        .size_full();

        // Positioned interactive crate node cards with package name, layer badge, and dependency count
        let node_cards = sorted_crates.iter().filter_map(|c_name| {
            let (u, v) = transformed_coords.get(c_name).copied()?;
            // Cull cards far off-canvas when zoomed/panned.
            if !(-0.25..=1.25).contains(&u) || !(-0.25..=1.25).contains(&v) {
                return None;
            }
            let layer_ix = cached.crate_layers.get(c_name).copied().unwrap_or(0);
            let layer_color = palette.layer_color(layer_ix);
            let dep_count = cached
                .topology
                .edges
                .iter()
                .filter(|e| e.relation == "depends_on" && e.source_id == *c_name)
                .count();
            let rdep_count = cached
                .topology
                .edges
                .iter()
                .filter(|e| e.relation == "depends_on" && e.target_id == *c_name)
                .count();
            let is_sel = selected_crate.as_deref() == Some(c_name.as_str());
            let is_direct = cached.direct_modified_crates.contains(c_name);
            let is_impacted = cached.downstream_impacted_crates.contains(c_name);
            let is_match = !has_crate_filter || visible_set.contains(c_name);

            let card_bg: Hsla = if is_sel {
                theme::bg_elevated().into()
            } else if is_direct {
                theme::warning().opacity(0.18).into()
            } else if is_impacted {
                theme::info().opacity(0.18).into()
            } else {
                theme::glass_card()
            };

            let border_col: Hsla = if is_sel {
                theme::accent().into()
            } else if is_direct {
                theme::warning().opacity(0.55).into()
            } else if is_impacted {
                theme::info().opacity(0.55).into()
            } else {
                theme::hairline_border()
            };

            let card_tip = crate_tooltip_text(
                c_name,
                layer_ix,
                dep_count,
                rdep_count,
                is_direct,
                is_impacted,
            );
            let click_name = c_name.clone();
            Some(
                v_flex()
                    .id(SharedString::from(format!("crate-node-card-{}", c_name)))
                    .absolute()
                    .left(gpui::relative(u))
                    .top(gpui::relative(v))
                    .ml(px(-card_w * 0.5))
                    .mt(px(-26.0))
                    .w(px(card_w))
                    .h(px(52.0))
                    .px_2p5()
                    .py_1p5()
                    .justify_between()
                    .rounded_lg()
                    .cursor_pointer()
                    .bg(card_bg)
                    .border_1()
                    .border_color(border_col)
                    .when(!is_match, |card| card.opacity(0.28))
                    .hover(|s| s.border_color(theme::accent()))
                    .tooltip(move |window, cx| {
                        Tooltip::new(SharedString::from(card_tip.clone())).build(window, cx)
                    })
                    .child(
                        h_flex()
                            .w_full()
                            .min_w_0()
                            .justify_between()
                            .items_center()
                            .gap_1()
                            .child(
                                div()
                                    .min_w_0()
                                    .text_xs()
                                    .font_weight(gpui::FontWeight::BOLD)
                                    .text_color(if is_sel { theme::accent() } else { theme::text() })
                                    .truncate()
                                    .child(c_name.clone()),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .px_1p5()
                                    .py_0p5()
                                    .rounded_sm()
                                    .bg(layer_color
                                        .opacity(if palette.is_dark { 0.16 } else { 0.14 }))
                                    .border_1()
                                    .border_color(layer_color.opacity(0.35))
                                    .text_xs()
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(layer_color)
                                    .child(format!("L{}", layer_ix)),
                            ),
                    )
                    .child(
                        h_flex()
                            .w_full()
                            .min_w_0()
                            .justify_between()
                            .items_center()
                            .text_xs()
                            .text_color(theme::text_muted())
                            .child(
                                div()
                                    .truncate()
                                    .child(format!("{} deps · {} rdeps", dep_count, rdep_count)),
                            )
                            .when(is_direct, |row| {
                                row.child(
                                    h_flex()
                                        .flex_shrink_0()
                                        .items_center()
                                        .gap_1()
                                        .text_color(theme::warning())
                                        .child(div().size_1p5().rounded_full().bg(theme::warning()))
                                        .child("mod"),
                                )
                            })
                            .when(!is_direct && is_impacted, |row| {
                                row.child(
                                    h_flex()
                                        .flex_shrink_0()
                                        .items_center()
                                        .gap_1()
                                        .text_color(theme::info())
                                        .child(div().size_1p5().rounded_full().bg(theme::info()))
                                        .child("imp"),
                                )
                            }),
                    )
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_mouse_up(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.visualizer_selected_crate = Some(click_name.clone());
                        cx.notify();
                    })),
            )
        });

        // Bottom-left compact zoom/pan control pill (parity with features_graph.rs).
        let zoom_pct = (zoom * 100.0).round() as i32;
        let canvas_controls_pill = h_flex()
            .id("crates-canvas-legend")
            .absolute()
            .left_3()
            .bottom_3()
            .items_center()
            .gap_1p5()
            .px_2p5()
            .py_1()
            .rounded_md()
            .bg(theme::glass_card().opacity(0.92))
            .border_1()
            .border_color(theme::hairline_border())
            .text_xs()
            .text_color(theme::text_muted())
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.visualizer_crates_last_mouse = None;
                    this.visualizer_crates_drag_moved = false;
                    cx.stop_propagation();
                }),
            )
            .child(
                widgets::chip_button("crates-zoom-out")
                    .px_1p5()
                    .py_0p5()
                    .tooltip(|window, cx| Tooltip::new("Zoom out").build(window, cx))
                    .child(Icon::new(IconName::Minus).xsmall())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.visualizer_crates_zoom =
                            clamp_crates_zoom(this.visualizer_crates_zoom - 0.15);
                        cx.notify();
                    })),
            )
            .child(div().px_1().child(format!("{zoom_pct}%")))
            .child(
                widgets::chip_button("crates-zoom-in")
                    .px_1p5()
                    .py_0p5()
                    .tooltip(|window, cx| Tooltip::new("Zoom in").build(window, cx))
                    .child(Icon::new(IconName::Plus).xsmall())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.visualizer_crates_zoom =
                            clamp_crates_zoom(this.visualizer_crates_zoom + 0.15);
                        cx.notify();
                    })),
            )
            .when(is_view_transformed, |pill| {
                pill.child(
                    widgets::chip_button("crates-canvas-reset")
                        .px_1p5()
                        .py_0p5()
                        .tooltip(|window, cx| {
                            Tooltip::new("Reset dependency graph zoom and pan").build(window, cx)
                        })
                        .child("Reset")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.visualizer_crates_zoom = 1.0;
                            this.visualizer_crates_pan = (0.0, 0.0);
                            cx.notify();
                        })),
                )
            })
            .child(div().pl_1().child("Drag pan · Scroll zoom · Dbl-click reset"));

        let canvas_container = div()
            .id("crates-canvas-container")
            .relative()
            .size_full()
            .min_h_0()
            .overflow_hidden()
            .cursor_grab()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, ev: &gpui::MouseDownEvent, _window, cx| {
                    if ev.click_count >= 2 {
                        this.visualizer_crates_zoom = 1.0;
                        this.visualizer_crates_pan = (0.0, 0.0);
                        this.visualizer_crates_last_mouse = None;
                        this.visualizer_crates_drag_moved = false;
                        cx.notify();
                        return;
                    }
                    this.visualizer_crates_last_mouse = Some(ev.position);
                    this.visualizer_crates_drag_moved = false;
                    cx.notify();
                }),
            )
            .on_mouse_move(cx.listener(|this, ev: &gpui::MouseMoveEvent, _window, cx| {
                let Some(last) = this.visualizer_crates_last_mouse else {
                    return;
                };
                if ev.pressed_button == Some(MouseButton::Left) {
                    let dx = f32::from(ev.position.x - last.x);
                    let dy = f32::from(ev.position.y - last.y);
                    if dx.abs() > 1.5 || dy.abs() > 1.5 {
                        this.visualizer_crates_drag_moved = true;
                    }
                    let (cw, ch) = this.visualizer_crates_canvas_size.get();
                    let denom_w = cw.max(240.0);
                    let denom_h = ch.max(180.0);
                    this.visualizer_crates_pan = clamp_crates_pan((
                        this.visualizer_crates_pan.0 + dx / denom_w,
                        this.visualizer_crates_pan.1 + dy / denom_h,
                    ));
                    this.visualizer_crates_last_mouse = Some(ev.position);
                    cx.notify();
                } else {
                    this.visualizer_crates_last_mouse = None;
                    this.visualizer_crates_drag_moved = false;
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _ev: &gpui::MouseUpEvent, _window, cx| {
                    let had_canvas_mouse_down = this.visualizer_crates_last_mouse.take().is_some();
                    let was_drag = std::mem::replace(&mut this.visualizer_crates_drag_moved, false);
                    if had_canvas_mouse_down
                        && !was_drag
                        && this.visualizer_selected_crate.take().is_some()
                    {
                        cx.notify();
                    }
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _ev: &gpui::MouseUpEvent, _window, cx| {
                    if this.visualizer_crates_last_mouse.take().is_some()
                        || this.visualizer_crates_drag_moved
                    {
                        this.visualizer_crates_drag_moved = false;
                        cx.notify();
                    }
                }),
            )
            .on_scroll(cx.listener(|this, ev: &gpui::ScrollEvent, _window, cx| {
                let dy = match ev.delta {
                    ScrollDelta::Lines(l) => l.y * 24.0,
                    ScrollDelta::Pixels(p) => f32::from(p.y),
                };
                if dy.abs() > 0.01 {
                    let factor = if dy > 0.0 { 1.08 } else { 0.92 };
                    this.visualizer_crates_zoom =
                        clamp_crates_zoom(this.visualizer_crates_zoom * factor);
                    cx.notify();
                }
            }))
            .child(canvas_elem)
            .children(node_cards)
            .child(canvas_controls_pill);

        // Crate Chips Dock (top-anchored below filter bar, alphabetically sorted, flush edge-to-edge)
        let dock_is_empty = visible_crates.is_empty();
        let crate_chips_dock = div()
            .relative()
            .size_full()
            .min_h_0()
            .min_w_0()
            .overflow_hidden()
            .bg(theme::glass_card().opacity(0.35))
            .child(
                div()
                    .id("crates-dock-scroll")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.crates_dock_scroll)
                    .pr_2()
                    .child(
                        h_flex()
                            .id("crates-dock")
                            .w_full()
                            .min_w_0()
                            .flex_wrap()
                            .px_3()
                            .py_2()
                            .gap_1p5()
                            .when(dock_is_empty, |dock| {
                                dock.child(
                                    div()
                                        .text_xs()
                                        .text_color(theme::text_muted())
                                        .child("No matching crates."),
                                )
                            })
                            .children(visible_crates.into_iter().map(|name| {
                                let is_sel = selected_crate.as_deref() == Some(&name);
                                let is_direct = cached.direct_modified_crates.contains(&name);
                                let is_impacted = cached.downstream_impacted_crates.contains(&name);
                                let layer_ix = cached.crate_layers.get(&name).copied().unwrap_or(0);
                                let dep_count = cached
                                    .topology
                                    .edges
                                    .iter()
                                    .filter(|e| e.relation == "depends_on" && e.source_id == name)
                                    .count();
                                let rdep_count = cached
                                    .topology
                                    .edges
                                    .iter()
                                    .filter(|e| e.relation == "depends_on" && e.target_id == name)
                                    .count();

                                let chip_bg: Hsla = if is_sel {
                                    theme::accent_soft().into()
                                } else if is_direct {
                                    theme::warning().opacity(0.15).into()
                                } else if is_impacted {
                                    theme::info().opacity(0.15).into()
                                } else {
                                    theme::bg_elevated().into()
                                };

                                let chip_tip = crate_tooltip_text(
                                    &name,
                                    layer_ix,
                                    dep_count,
                                    rdep_count,
                                    is_direct,
                                    is_impacted,
                                );

                                h_flex()
                                    .id(SharedString::from(format!("crate-chip-{}", name)))
                                    .items_center()
                                    .gap_1p5()
                                    .px_2p5()
                                    .py_1()
                                    .rounded_md()
                                    .cursor_pointer()
                                    .bg(chip_bg)
                                    .border_1()
                                    .border_color(if is_sel {
                                        theme::accent().into()
                                    } else {
                                        theme::hairline_border()
                                    })
                                    .hover(|s| {
                                        s.border_color(theme::accent()).bg(theme::surface_hover())
                                    })
                                    .tooltip(move |window, cx| {
                                        Tooltip::new(SharedString::from(chip_tip.clone()))
                                            .build(window, cx)
                                    })
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(gpui::FontWeight::MEDIUM)
                                            .text_color(if is_sel {
                                                theme::text()
                                            } else {
                                                theme::text_secondary()
                                            })
                                            .child(name.clone()),
                                    )
                                    .when(is_direct, |chip| {
                                        chip.child(
                                            div()
                                                .px_1p5()
                                                .py_0p5()
                                                .rounded_sm()
                                                .bg(theme::warning().opacity(0.2))
                                                .text_xs()
                                                .text_color(theme::warning())
                                                .child("modified"),
                                        )
                                    })
                                    .when(is_impacted, |chip| {
                                        chip.child(
                                            div()
                                                .px_1p5()
                                                .py_0p5()
                                                .rounded_sm()
                                                .bg(theme::info().opacity(0.2))
                                                .text_xs()
                                                .text_color(theme::info())
                                                .child("impacted"),
                                        )
                                    })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.visualizer_selected_crate = Some(name.clone());
                                        cx.notify();
                                    }))
                            })),
                    ),
            )
            .vertical_scrollbar(&self.crates_dock_scroll);

        // Selected Crate & Intra-Crate Module Drill-Down Inspector Dock (full-width bottom dock)
        let crate_inspector = selected_crate.as_ref().map(|c_name| {
            let layer_ix = cached.crate_layers.get(c_name).copied().unwrap_or(0);
            let layer_color = palette.layer_color(layer_ix);
            let (deps, dependents) = sorted_crate_edges(&cached.topology.edges, c_name);

            let crate_rel_dir = cached
                .topology
                .nodes
                .iter()
                .find_map(|n| match n {
                    hadron_forge::topology::TopologyNode::Crate { name, path }
                        if name == c_name =>
                    {
                        Some(path.clone())
                    }
                    _ => None,
                })
                .unwrap_or_else(|| format!("crates/{}", c_name));

            let module_prefix = format!("{}/", crate_rel_dir);
            let mut modules: Vec<&hadron_forge::topology::CrateModuleNode> = cached
                .topology
                .crate_modules
                .iter()
                .filter(|m| m.rel_path.starts_with(&module_prefix))
                .collect();
            modules.sort_by(|a, b| a.name.cmp(&b.name));

            let deps_chips: Vec<gpui::AnyElement> = deps
                .into_iter()
                .map(|dep_name| {
                    let tip = format!("Inspect dependency crate {dep_name}");
                    widgets::chip_button(SharedString::from(format!("dep-{}", dep_name)))
                        .tooltip(move |window, cx| {
                            Tooltip::new(SharedString::from(tip.clone())).build(window, cx)
                        })
                        .child(dep_name.clone())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.visualizer_selected_crate = Some(dep_name.clone());
                            cx.notify();
                        }))
                        .into_any_element()
                })
                .collect();

            let dependents_chips: Vec<gpui::AnyElement> = dependents
                .into_iter()
                .map(|dep_name| {
                    let tip = format!("Inspect dependent crate {dep_name}");
                    widgets::chip_button(SharedString::from(format!("dependent-{}", dep_name)))
                        .tooltip(move |window, cx| {
                            Tooltip::new(SharedString::from(tip.clone())).build(window, cx)
                        })
                        .child(dep_name.clone())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.visualizer_selected_crate = Some(dep_name.clone());
                            cx.notify();
                        }))
                        .into_any_element()
                })
                .collect();

            div()
                .relative()
                .size_full()
                .min_h_0()
                .min_w_0()
                .overflow_hidden()
                .bg(theme::glass_card())
                .border_t_1()
                .border_color(theme::hairline_border())
                .child(
                    v_flex()
                        .id("crate-inspector-drawer")
                        .size_full()
                        .min_w_0()
                        .overflow_y_scroll()
                        .track_scroll(&self.crate_inspector_scroll)
                        .p_3()
                        .pr_4()
                        .gap_2()
                        .child(
                            h_flex()
                                .w_full()
                                .min_w_0()
                                .flex_wrap()
                                .gap_2()
                                .justify_between()
                                .items_center()
                                .child(
                                    h_flex()
                                        .min_w_0()
                                        .gap_2()
                                        .items_center()
                                        .child(
                                            div()
                                                .min_w_0()
                                                .truncate()
                                                .text_sm()
                                                .font_weight(gpui::FontWeight::BOLD)
                                                .text_color(theme::accent())
                                                .child(c_name.clone()),
                                        )
                                        .child(
                                            div()
                                                .flex_shrink_0()
                                                .px_2()
                                                .py_0p5()
                                                .rounded_sm()
                                                .bg(layer_color.opacity(if palette.is_dark {
                                                    0.16
                                                } else {
                                                    0.14
                                                }))
                                                .border_1()
                                                .border_color(layer_color.opacity(0.35))
                                                .text_xs()
                                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                                .text_color(layer_color)
                                                .child(format!("Layer L{}", layer_ix)),
                                        ),
                                )
                                .child({
                                    let copy_payload =
                                        crate_copy_path_payload(c_name, &crate_rel_dir);
                                    h_flex()
                                        .min_w_0()
                                        .gap_1p5()
                                        .items_center()
                                        .child(
                                            div()
                                                .min_w_0()
                                                .truncate()
                                                .text_xs()
                                                .text_color(theme::text_muted())
                                                .child(crate_rel_dir),
                                        )
                                        .when_some(copy_payload, |row, (copy_path, toast_msg)| {
                                            let chamber = cx.entity();
                                            let clip_id = gpui::SharedString::from(format!(
                                                "copy-crate-path-{c_name}"
                                            ));
                                            row.child(
                                                div()
                                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                        cx.stop_propagation()
                                                    })
                                                    .child(
                                                        gpui_component::clipboard::Clipboard::new(
                                                            clip_id,
                                                        )
                                                        .label("Copy Path")
                                                        .tooltip("Copy relative crate path")
                                                        .value(copy_path)
                                                        .on_copied(move |copied, _window, cx| {
                                                            crate::sys::copy_to_system_clipboard(
                                                                copied.as_ref(),
                                                            );
                                                            chamber.update(cx, |this, cx| {
                                                                this.show_toast(
                                                                    ToastKind::Success,
                                                                    toast_msg.clone(),
                                                                    Some(2),
                                                                    cx,
                                                                );
                                                            });
                                                        }),
                                                    ),
                                            )
                                        })
                                        .child(
                                            widgets::chip_button("close-crate-inspector")
                                                .tooltip(|window, cx| {
                                                    Tooltip::new("Close crate inspector")
                                                        .build(window, cx)
                                                })
                                                .child(Icon::new(IconName::Close).xsmall())
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.visualizer_selected_crate = None;
                                                    cx.notify();
                                                })),
                                        )
                                }),
                        )
                        .child(crate_inspector_links_row(deps_chips, dependents_chips))
                        .when(!modules.is_empty(), |this| {
                            this.child(
                                v_flex()
                                    .min_w_0()
                                    .gap_1()
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(gpui::FontWeight::BOLD)
                                            .text_color(theme::text_secondary())
                                            .child("Intra-Crate Module Structure:"),
                                    )
                                    .child(
                                        h_flex()
                                            .flex_wrap()
                                            .min_w_0()
                                            .gap_1p5()
                                            .children(modules.iter().map(|m| {
                                                div()
                                                    .px_2()
                                                    .py_1()
                                                    .rounded_md()
                                                    .bg(theme::bg_elevated())
                                                    .border_1()
                                                    .border_color(theme::hairline_border())
                                                    .text_xs()
                                                    .text_color(theme::text())
                                                    .child(format!(
                                                        "{} ({} imports)",
                                                        m.name,
                                                        m.imports.len()
                                                    ))
                                            })),
                                    ),
                            )
                        }),
                )
                .vertical_scrollbar(&self.crate_inspector_scroll)
                .into_any_element()
        });

        let resizable_body = self.visualizer_v_split(
            "crates-deps-v-split",
            Some((
                "crates-dock-splitter",
                VisualizerSplitSlot::CratesDock,
                crate_chips_dock.into_any_element(),
            )),
            140.0,
            canvas_container.into_any_element(),
            crate_inspector
                .into_iter()
                .map(|el| ("crates-inspector-splitter", VisualizerSplitSlot::CratesInspector, el))
                .collect(),
            cx,
        );

        v_flex()
            .id("crates-modules-container")
            .size_full()
            .bg(theme::canvas_base())
            .child(header)
            .child(crate_filter_bar)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .overflow_hidden()
                    .child(resizable_body),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::render::visualizer::{
        CRATES_DOCK_DEFAULT_HEIGHT, CRATES_DOCK_MIN_HEIGHT, CRATES_INSPECTOR_DEFAULT_HEIGHT,
        CRATES_INSPECTOR_MIN_HEIGHT,
    };

    #[test]
    fn normalized_crate_coords_spreads_layers_cleanly() {
        let mut raw = HashMap::new();
        raw.insert("hadron-lattice".to_string(), (400.0, 100.0));
        raw.insert("hadron-forge".to_string(), (290.0, 230.0));
        raw.insert("hadron-gatekeeper".to_string(), (510.0, 230.0));
        raw.insert("hadron".to_string(), (400.0, 490.0));

        let coords = compute_normalized_crate_coords(&raw);
        assert_eq!(coords.len(), 4);

        let (u_lattice, v_lattice) = coords["hadron-lattice"];
        let (u_forge, v_forge) = coords["hadron-forge"];
        let (u_gatekeeper, v_gatekeeper) = coords["hadron-gatekeeper"];
        let (u_hadron, v_hadron) = coords["hadron"];

        assert!((u_lattice - 0.5).abs() < 1e-3);
        assert!((u_hadron - 0.5).abs() < 1e-3);
        assert!(u_forge < u_gatekeeper);
        assert!((v_forge - v_gatekeeper).abs() < 1e-3);
        assert!(v_lattice < v_forge && v_forge < v_hadron);
    }

    #[test]
    fn crates_zoom_pan_clamping_and_uv_transform() {
        assert_eq!(clamp_crates_zoom(f32::NAN), 1.0);
        assert_eq!(clamp_crates_zoom(f32::INFINITY), 1.0);
        assert_eq!(clamp_crates_zoom(0.1), CRATES_ZOOM_MIN);
        assert_eq!(clamp_crates_zoom(9.0), CRATES_ZOOM_MAX);
        assert_eq!(clamp_crates_zoom(1.35), 1.35);

        assert_eq!(clamp_crates_pan((f32::NAN, f32::NEG_INFINITY)), (0.0, 0.0));
        assert_eq!(clamp_crates_pan((-5.0, 5.0)), (-1.2, 1.2));

        // Identity transform preserves coordinates.
        let (u0, v0) = transform_crate_uv(0.25, 0.75, 1.0, (0.0, 0.0));
        assert!((u0 - 0.25).abs() < 1e-5 && (v0 - 0.75).abs() < 1e-5);

        // Center point stays centered under zoom; pan shifts linearly.
        let (uc, vc) = transform_crate_uv(0.5, 0.5, 2.0, (0.15, -0.10));
        assert!((uc - 0.65).abs() < 1e-5 && (vc - 0.40).abs() < 1e-5);

        // Zoom scales offset around center (0.5, 0.5).
        let (uz, vz) = transform_crate_uv(0.7, 0.3, 2.0, (0.0, 0.0));
        assert!((uz - 0.9).abs() < 1e-5 && (vz - 0.1).abs() < 1e-5);
    }

    #[test]
    fn sorted_crate_names_orders_deterministically_and_formats_tooltips() {
        let mut positions = HashMap::new();
        positions.insert("zeta".to_string(), (1.0, 1.0));
        positions.insert("alpha".to_string(), (2.0, 2.0));
        positions.insert("hadron-lattice".to_string(), (3.0, 3.0));
        assert_eq!(
            sorted_crate_names(&positions),
            vec![
                "alpha".to_string(),
                "hadron-lattice".to_string(),
                "zeta".to_string(),
            ]
        );

        let edges = vec![
            hadron_forge::topology::TopologyEdge {
                source_id: "hadron-gluon".to_string(),
                target_id: "hadron-lattice".to_string(),
                relation: "depends_on".to_string(),
            },
            hadron_forge::topology::TopologyEdge {
                source_id: "hadron-gluon".to_string(),
                target_id: "hadron-forge".to_string(),
                relation: "depends_on".to_string(),
            },
            hadron_forge::topology::TopologyEdge {
                source_id: "hadron-gluon".to_string(),
                target_id: "hadron-forge".to_string(),
                relation: "depends_on".to_string(),
            },
            hadron_forge::topology::TopologyEdge {
                source_id: "hadron".to_string(),
                target_id: "hadron-gluon".to_string(),
                relation: "depends_on".to_string(),
            },
            hadron_forge::topology::TopologyEdge {
                source_id: "ignored".to_string(),
                target_id: "hadron-gluon".to_string(),
                relation: "mentions".to_string(),
            },
        ];
        let (deps, dependents) = sorted_crate_edges(&edges, "hadron-gluon");
        assert_eq!(
            deps,
            vec!["hadron-forge".to_string(), "hadron-lattice".to_string()]
        );
        assert_eq!(dependents, vec!["hadron".to_string()]);

        assert_eq!(crate_node_card_width(0.0), 168.0);
        assert_eq!(crate_node_card_width(360.0), 112.0);
        assert_eq!(crate_node_card_width(640.0), 168.0);

        let tip = crate_tooltip_text("hadron-chamber", 2, 4, 1, true, false);
        assert!(
            tip.contains("hadron-chamber")
                && tip.contains("L2")
                && tip.contains("Direct Modified")
        );
    }

    #[test]
    fn filter_crate_names_and_copy_path_payload_handle_queries_and_modified_flags() {
        let all = vec![
            "hadron".to_string(),
            "hadron-chamber".to_string(),
            "hadron-forge".to_string(),
            "hadron-gatekeeper".to_string(),
            "hadron-gluon".to_string(),
            "hadron-lattice".to_string(),
        ];
        let direct: HashSet<String> = ["hadron-chamber".to_string()].into_iter().collect();
        let impacted: HashSet<String> = ["hadron".to_string(), "hadron-gluon".to_string()]
            .into_iter()
            .collect();

        assert_eq!(
            filter_crate_names(&all, "   ", false, &direct, &impacted),
            all
        );
        assert_eq!(
            filter_crate_names(&all, "  GATE ", false, &direct, &impacted),
            vec!["hadron-gatekeeper".to_string()]
        );
        assert_eq!(
            filter_crate_names(&all, "", true, &direct, &impacted),
            vec![
                "hadron".to_string(),
                "hadron-chamber".to_string(),
                "hadron-gluon".to_string(),
            ]
        );
        assert_eq!(
            filter_crate_names(&all, "glu", true, &direct, &impacted),
            vec!["hadron-gluon".to_string()]
        );
        assert!(filter_crate_names(&all, "gate", true, &direct, &impacted).is_empty());

        let (path, toast) = crate_copy_path_payload("hadron-chamber", " crates/hadron-chamber ")
            .expect("non-empty relative dir produces copy payload");
        assert_eq!(path, "crates/hadron-chamber");
        assert!(toast.contains("hadron-chamber") && toast.contains("crates/hadron-chamber"));
        assert!(crate_copy_path_payload("hadron-chamber", "   ").is_none());
    }

    #[test]
    fn crates_deps_v_resizable_panes_scroll_and_never_collapse_to_zero() {
        use gpui::{Render, ScrollHandle, TestAppContext};

        struct CratesResizableHarness {
            dock_scroll: ScrollHandle,
            inspector_scroll: ScrollHandle,
        }

        impl Render for CratesResizableHarness {
            fn render(
                &mut self,
                _window: &mut gpui::Window,
                _cx: &mut gpui::Context<Self>,
            ) -> impl IntoElement {
                let dock = div()
                    .relative()
                    .size_full()
                    .min_h_0()
                    .min_w_0()
                    .overflow_hidden()
                    .child(
                        div()
                            .id("crates-dock-scroll")
                            .size_full()
                            .overflow_y_scroll()
                            .track_scroll(&self.dock_scroll)
                            .child(
                                h_flex()
                                    .id("crates-dock")
                                    .w_full()
                                    .min_w_0()
                                    .flex_wrap()
                                    .p_2()
                                    .gap_1p5()
                                    .children((0usize..24).map(|i| {
                                        div()
                                            .px_2p5()
                                            .py_1()
                                            .child(format!("hadron-crate-{i:02}"))
                                    })),
                            ),
                    )
                    .vertical_scrollbar(&self.dock_scroll);

                let canvas_area = div()
                    .id("crates-canvas-container")
                    .size_full()
                    .min_h_0()
                    .overflow_hidden();

                let inspector = div()
                    .relative()
                    .size_full()
                    .min_h_0()
                    .min_w_0()
                    .overflow_hidden()
                    .child(
                        v_flex()
                            .id("crate-inspector-drawer")
                            .size_full()
                            .min_w_0()
                            .overflow_y_scroll()
                            .track_scroll(&self.inspector_scroll)
                            .p_3()
                            .gap_2()
                            .children((0usize..16).map(|i| {
                                div().h(px(22.0)).child(format!("module-{i}"))
                            })),
                    )
                    .vertical_scrollbar(&self.inspector_scroll)
                    .into_any_element();

                div()
                    .w(px(360.0))
                    .h(px(640.0))
                    .overflow_hidden()
                    .child(crates_deps_resizable_body(
                        dock,
                        CRATES_DOCK_DEFAULT_HEIGHT,
                        canvas_area,
                        Some((inspector, CRATES_INSPECTOR_DEFAULT_HEIGHT)),
                    ))
            }
        }

        let mut cx = TestAppContext::single();
        cx.update(gpui_component::init);

        let dock_scroll = ScrollHandle::new();
        let inspector_scroll = ScrollHandle::new();
        let dock_check = dock_scroll.clone();
        let insp_check = inspector_scroll.clone();

        let (_view, vcx) = cx.add_window_view(|_window, _cx| CratesResizableHarness {
            dock_scroll,
            inspector_scroll,
        });
        vcx.refresh().expect("refresh crates resizable harness");

        let dock_bounds = dock_check.bounds();
        let insp_bounds = insp_check.bounds();
        assert!(
            dock_bounds.size.height >= px(CRATES_DOCK_MIN_HEIGHT)
                && dock_bounds.size.height <= px(CRATES_DOCK_DEFAULT_HEIGHT + 1.0)
                && dock_bounds.size.width <= px(360.0),
            "crates dock must open compact (~84px) and stay bounded: {dock_bounds:?}"
        );
        assert!(
            dock_check.max_offset().y > px(0.0),
            "crates dock must scroll when chip list exceeds persistent split pane height"
        );
        assert!(
            insp_bounds.size.height >= px(CRATES_INSPECTOR_MIN_HEIGHT)
                && insp_bounds.size.width <= px(360.0),
            "crate inspector drawer must preserve min height and stay bounded: {insp_bounds:?}"
        );
        assert!(
            insp_check.max_offset().y > px(0.0),
            "crate inspector drawer must scroll cleanly inside persistent split panel"
        );
    }

    fn line_aligned_window(src: &str, anchor_idx: usize, max_bytes: usize) -> &str {
        let start = src[..anchor_idx].rfind('\n').map_or(0, |n| n + 1);
        let mut end = src.len().min(start.saturating_add(max_bytes));
        while end < src.len() && !src.is_char_boundary(end) {
            end += 1;
        }
        if end < src.len() {
            if let Some(rel_nl) = src[end..].find('\n') {
                end += rel_nl + 1;
            } else {
                end = src.len();
            }
        }
        &src[start..end]
    }

    fn verify_crates_canvas_overlay_guards(src: &str) -> Result<(), &'static str> {
        let prod_with_str = crate::app::widgets::prod_code_with_strings(src);

        // Node cards must stop both MouseDownEvent and MouseUpEvent propagation.
        let card_idx = prod_with_str
            .find("crate-node-card-")
            .ok_or("crate-node-card element must exist")?;
        let card_window = crate::app::widgets::strip_comments_and_string_literals(
            line_aligned_window(&prod_with_str, card_idx, 4500),
            true,
        );
        if !card_window.contains(".on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())")
            || !card_window
                .contains(".on_mouse_up(MouseButton::Left, |_, _, cx| cx.stop_propagation())")
        {
            return Err("crate node cards must stop both MouseDownEvent and MouseUpEvent propagation");
        }

        // Legend / zoom toolbar pill must stop MouseDown + MouseUp and include Reset button.
        let legend_idx = prod_with_str
            .find(".id(\"crates-canvas-legend\")")
            .ok_or("#crates-canvas-legend must exist")?;
        let legend_raw = line_aligned_window(&prod_with_str, legend_idx, 2400);
        let legend_code = crate::app::widgets::strip_comments_and_string_literals(legend_raw, true);
        if !legend_code.contains(".on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())")
            || !legend_code.contains(".on_mouse_up(")
            || !legend_code.contains("cx.stop_propagation()")
            || !legend_raw.contains("crates-zoom-out")
            || !legend_raw.contains("crates-zoom-in")
            || !legend_raw.contains("crates-canvas-reset")
        {
            return Err(
                "#crates-canvas-legend must stop MouseDown/MouseUp propagation and expose zoom + Reset controls",
            );
        }

        // Canvas container must support double-click reset, drag pan, scroll zoom, and on_mouse_up_out.
        let canvas_idx = prod_with_str
            .find(".id(\"crates-canvas-container\")")
            .ok_or("#crates-canvas-container must exist")?;
        let canvas_code = crate::app::widgets::strip_comments_and_string_literals(
            line_aligned_window(&prod_with_str, canvas_idx, 3500),
            true,
        );
        if !canvas_code.contains("ev.click_count >= 2")
            || !canvas_code.contains(".on_mouse_move(")
            || !canvas_code.contains(".on_mouse_up_out(")
            || !canvas_code.contains(".on_scroll(")
        {
            return Err(
                "#crates-canvas-container must support pan/zoom/double-click reset and mouse-up-out cleanup",
            );
        }

        Ok(())
    }

    #[test]
    fn crates_canvas_overlays_stop_bubbling_and_canvas_supports_pan_zoom_reset() {
        // Canvas `had_canvas_mouse_down` deselection gating is structurally enforced by
        // `InvariantLinter` at the merge gate.
        verify_crates_canvas_overlay_guards(include_str!("crates_graph.rs"))
            .unwrap_or_else(|err| panic!("{err}"));
    }

    #[test]
    fn crates_canvas_source_guard_ignores_comments_and_string_literals() {
        let spoofed_in_strings_and_comments = concat!(
            "// .id(\"crates-canvas-legend\") .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())\n",
            "fn fake() {\n",
            "    let _ = \"crate-node-card-\";\n",
            "    let _ = \".on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()) .on_mouse_up(MouseButton::Left, |_, _, cx| cx.stop_propagation())\";\n",
            "}\n",
        );
        assert!(
            verify_crates_canvas_overlay_guards(spoofed_in_strings_and_comments).is_err(),
            "commented or string-literal handlers must not satisfy crates_graph overlay guard"
        );
    }

    #[test]
    fn crates_canvas_overlay_guards_handle_multibyte_utf8_near_window_boundaries() {
        let pad = "─".repeat(900); // 2700 UTF-8 bytes of 3-byte `─` chars
        let synthetic = format!(
            "fn demo() {{\n\
             let _a = \"crate-node-card-\"; // {pad}\n\
             .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())\n\
             .on_mouse_up(MouseButton::Left, |_, _, cx| cx.stop_propagation())\n\
             .id(\"crates-canvas-legend\") // {pad}\n\
             .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())\n\
             .on_mouse_up(MouseButton::Left, |_, _, cx| cx.stop_propagation())\n\
             let _z = (\"crates-zoom-out\", \"crates-zoom-in\", \"crates-canvas-reset\");\n\
             .id(\"crates-canvas-container\") // {pad}\n\
             let _ev = ev.click_count >= 2;\n\
             .on_mouse_move(|_, _, _| {{}})\n\
             .on_mouse_up_out(MouseButton::Left, |_, _, _| {{}})\n\
             .on_scroll(|_, _, _| {{}})\n\
             }}\n"
        );
        verify_crates_canvas_overlay_guards(&synthetic)
            .unwrap_or_else(|err| panic!("unexpected failure with multi-byte padding: {err}"));
    }
}
