//! 2D Force-Directed Nucleus Knowledge Graph.
//!
//! Provides a physical spring-embedder force simulation calculating dynamic 2D coordinates
//! for nucleus notes, invariants, and features connected by wiki-links, with Lavapipe caching
//! and interactive node selection.

use std::collections::{HashMap, HashSet};
use std::f32::consts::PI;
use super::*;
use super::visualizer::{Point3D, Rotation3D, focus_angles_for_spherical};
use gpui::{canvas, fill, point, px, size, Bounds, MouseButton, PathBuilder};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NucleusHealthBadgeState {
    BothBad { orphans: usize, dead_links: usize },
    OrphansOnly { orphans: usize },
    DeadLinksOnly { dead_links: usize },
    Healthy,
}

pub fn nucleus_health_badge_state(orphans_count: usize, dead_links_count: usize) -> NucleusHealthBadgeState {
    match (orphans_count > 0, dead_links_count > 0) {
        (true, true) => NucleusHealthBadgeState::BothBad {
            orphans: orphans_count,
            dead_links: dead_links_count,
        },
        (true, false) => NucleusHealthBadgeState::OrphansOnly {
            orphans: orphans_count,
        },
        (false, true) => NucleusHealthBadgeState::DeadLinksOnly {
            dead_links: dead_links_count,
        },
        (false, false) => NucleusHealthBadgeState::Healthy,
    }
}

/// Normalize a `NucleusNode.path` (typically `notes/<slug>.md`, relative to `.hadron/nucleus/`)
/// into a safe repo-relative path (`.hadron/nucleus/notes/<slug>.md`). Returns `None` for empty,
/// rooted, or traversal (`..`) paths so Open/Copy actions cannot escape the repository.
pub(crate) fn nucleus_note_repo_rel_path(node_path: &str) -> Option<String> {
    let trimmed = node_path.trim().replace('\\', "/");
    let stripped = trimmed.strip_prefix("./").unwrap_or(&trimmed);
    if stripped.is_empty() {
        return None;
    }
    let path = std::path::Path::new(stripped);
    let mut parts = Vec::new();
    for comp in path.components() {
        match comp {
            std::path::Component::Normal(seg) => {
                let s = seg.to_str()?;
                if s.is_empty() {
                    return None;
                }
                parts.push(s);
            }
            _ => return None,
        }
    }
    if parts.is_empty() {
        return None;
    }
    let normalized = parts.join("/");
    if normalized.starts_with(".hadron/") {
        Some(normalized)
    } else {
        Some(format!(".hadron/nucleus/{normalized}"))
    }
}

/// Resolve the absolute on-disk path for opening a Nucleus note in the user's editor.
pub(crate) fn nucleus_note_open_target(
    repo_root: &std::path::Path,
    node_path: &str,
) -> Option<std::path::PathBuf> {
    let rel = nucleus_note_repo_rel_path(node_path)?;
    Some(repo_root.join(rel))
}

pub use crate::workspace_io::{
    run_nucleus_remediation, CachedNucleusGraph, ForceDirectedGraph, ForceEdge,
    NucleusRemediationOp,
};
#[cfg(test)]
use crate::workspace_io::{
    create_stub_note, delete_orphan_note, index_orphan_note, remove_dead_link_from_markdown,
    remove_dead_link_from_note,
};

/// Sequence counter guarding background Nucleus remediation/health-check tasks so
/// out-of-order completions never overwrite a newer graph/health snapshot.
static NUCLEUS_REMEDIATION_SEQ: std::sync::atomic::AtomicU64 =
    std::sync::atomic::AtomicU64::new(0);

pub const NUCLEUS_ZOOM_MIN: f32 = 0.5;
pub const NUCLEUS_ZOOM_MAX: f32 = 24.0;
pub const NUCLEUS_DEFAULT_YAW: f32 = 0.4;
pub const NUCLEUS_DEFAULT_PITCH: f32 = 0.25;
pub const NUCLEUS_PREVIEW_MIN_HEIGHT: f32 = 72.0;
pub const NUCLEUS_HUD_IDLE_HINT: &str =
    "Drag to orbit · Right/Shift+Drag to pan · Scroll to zoom · Double-click to center";

/// Primary left-button drag interaction mode on the Nucleus Graph canvas.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum NucleusDragMode {
    #[default]
    Orbit,
    Pan,
}

/// Resolve which drag action (orbit or pan) a mouse-down gesture activates.
pub(crate) fn resolve_nucleus_drag_action(
    button: MouseButton,
    shift_held: bool,
    mode: NucleusDragMode,
) -> Option<NucleusDragMode> {
    match button {
        MouseButton::Right | MouseButton::Middle => Some(NucleusDragMode::Pan),
        MouseButton::Left if shift_held => Some(NucleusDragMode::Pan),
        MouseButton::Left => Some(mode),
        _ => None,
    }
}

/// Apply a pointer drag delta `(dx, dy)` according to the active [`NucleusDragMode`].
pub(crate) fn apply_nucleus_drag_delta(
    action: NucleusDragMode,
    dx: f32,
    dy: f32,
    yaw: f32,
    pitch: f32,
    pan: (f32, f32),
) -> (f32, f32, (f32, f32)) {
    match action {
        NucleusDragMode::Orbit => (yaw + dx * 0.006, (pitch + dy * 0.006).clamp(-1.40, 1.40), pan),
        NucleusDragMode::Pan => (yaw, pitch, (pan.0 + dx, pan.1 + dy)),
    }
}

/// Project a rotated 3D point on the unzoomed Nucleus sphere into 2D screen coordinates,
/// applying `zoom` and `pan` in 2D screen space around the unpanned viewport center `(vp_cx, vp_cy)`.
///
/// Projecting before scaling by `zoom` prevents perspective Z-inversion at high zoom levels
/// (`self.z >= camera_dist + 220.0`) and keeps screen coordinates strictly affine in `zoom`,
/// so [`apply_nucleus_zoom_at_cursor`] anchors the cursor position without drift.
pub(crate) fn project_nucleus_point(
    p_rot: Point3D,
    vp_cx: f32,
    vp_cy: f32,
    pan: (f32, f32),
    zoom: f32,
    camera_dist: f32,
) -> (f32, f32, f32, f32) {
    let (ux, uy, z, persp_scale) = p_rot.project(0.0, 0.0, camera_dist);
    let sx = vp_cx + pan.0 + ux * zoom;
    let sy = vp_cy + pan.1 + uy * zoom;
    (sx, sy, z, persp_scale)
}

/// Polarity-aware canvas palette for the 3D Nucleus Knowledge Sphere.
///
/// Derived strictly from [`theme::is_dark`] and active semantic tokens so wireframe rings,
/// links, back-hemisphere nodes, and orb specular glints stay legible across both dark
/// presets (`Obsidian`, `Oled`) and `Daylight Paper` light mode without hardcoded hex colors.
#[derive(Debug, Clone, Copy)]
pub(crate) struct NucleusCanvasPalette {
    pub core_outer_glow: gpui::Hsla,
    pub core_mid_glow: gpui::Hsla,
    pub core_center: gpui::Hsla,
    pub lat_ring: gpui::Hsla,
    pub meridian_ring: gpui::Hsla,
    pub link_selected: gpui::Hsla,
    pub link_dead: gpui::Hsla,
    pub link_front: gpui::Hsla,
    pub link_back: gpui::Hsla,
    pub core_tether: gpui::Hsla,
    pub orb_rim: gpui::Hsla,
    pub specular_glint: gpui::Hsla,
    pub selected_glow_alpha: f32,
    pub hovered_glow_alpha: f32,
    pub invariant_halo_alpha: f32,
    pub front_node_alpha: f32,
    pub back_node_alpha: f32,
}

impl NucleusCanvasPalette {
    pub(crate) fn for_theme() -> Self {
        let is_dark = theme::is_dark();
        if is_dark {
            Self {
                core_outer_glow: theme::accent().opacity(0.12).into(),
                core_mid_glow: theme::info().opacity(0.22).into(),
                core_center: theme::accent().opacity(0.85).into(),
                lat_ring: theme::text_muted().opacity(0.20).into(),
                meridian_ring: theme::text_muted().opacity(0.14).into(),
                link_selected: theme::accent().opacity(0.85).into(),
                link_dead: theme::error().opacity(0.65).into(),
                link_front: theme::accent().opacity(0.35).into(),
                link_back: theme::accent().opacity(0.16).into(),
                core_tether: theme::accent().opacity(0.75).into(),
                orb_rim: theme::bg_surface().into(),
                specular_glint: theme::text().into(),
                selected_glow_alpha: 0.35,
                hovered_glow_alpha: 0.22,
                invariant_halo_alpha: 0.35,
                front_node_alpha: 0.95,
                back_node_alpha: 0.42,
            }
        } else {
            Self {
                core_outer_glow: theme::accent().opacity(0.14).into(),
                core_mid_glow: theme::info().opacity(0.24).into(),
                core_center: theme::accent().opacity(0.92).into(),
                lat_ring: theme::accent().opacity(0.24).into(),
                meridian_ring: theme::accent().opacity(0.17).into(),
                link_selected: theme::accent().opacity(0.92).into(),
                link_dead: theme::error().opacity(0.80).into(),
                link_front: theme::accent().opacity(0.48).into(),
                link_back: theme::accent().opacity(0.26).into(),
                core_tether: theme::accent().opacity(0.85).into(),
                orb_rim: theme::canvas_base().into(),
                // Paper-white surface token produces a crisp luminous glint on saturated orbs.
                specular_glint: theme::bg_surface().into(),
                selected_glow_alpha: 0.30,
                hovered_glow_alpha: 0.20,
                invariant_halo_alpha: 0.42,
                front_node_alpha: 0.98,
                back_node_alpha: 0.56,
            }
        }
    }
}

/// Formats the canvas HUD overlay label for a hovered or selected Nucleus note, including
/// title, slug, shell placement, and health status.
pub(crate) fn nucleus_hud_focus_label(
    node: &hadron_forge::nucleus_graph::NucleusNode,
    is_orphan: bool,
    has_dead_link: bool,
    is_invariant_linked: bool,
) -> String {
    let shell = if is_orphan || has_dead_link {
        "Drift 1.28x"
    } else {
        "Knowledge 1.0x"
    };
    let mut tags = Vec::new();
    if is_orphan {
        tags.push("orphan");
    }
    if has_dead_link {
        tags.push("dead link");
    }
    if is_invariant_linked {
        tags.push("invariant");
    }
    let health = if tags.is_empty() {
        "healthy".to_string()
    } else {
        tags.join(", ")
    };
    if node.title.trim().is_empty() || node.title == node.slug {
        format!("{} · {} ({})", node.slug, shell, health)
    } else {
        format!("{} · {} · {} ({})", node.title, node.slug, shell, health)
    }
}

/// Formats full hover tooltip text for a truncated note chip in `#nucleus-notes-dock`.
pub(crate) fn nucleus_note_chip_tooltip(
    node: &hadron_forge::nucleus_graph::NucleusNode,
    is_orphan: bool,
    has_dead_link: bool,
) -> String {
    let mut status = Vec::new();
    if is_orphan {
        status.push("Orphan (unindexed)");
    }
    if has_dead_link {
        status.push("Contains dead link");
    }
    let health = if status.is_empty() {
        "Healthy".to_string()
    } else {
        status.join(" · ")
    };
    format!(
        "{}\nSlug: {} · {} in / {} out · {}",
        node.title,
        node.slug,
        node.incoming_links.len(),
        node.outgoing_links.len(),
        health
    )
}

/// Builds the selected-note inspector layout with a pinned header, scrollable body chrome
/// (title, links, orphan/dead-link remediation banners), and a collapse-guarded preview box
/// (`min_h(NUCLEUS_PREVIEW_MIN_HEIGHT)`) with its own vertical scrollbar so stacked banners
/// inside the persistent vertical split (`min_h = 100px`) never squeeze `#nucleus-preview-*` to `0px`.
pub(crate) fn nucleus_selected_note_panel_layout(
    inspector_scroll: &ScrollHandle,
    preview_scroll: &ScrollHandle,
    header: impl IntoElement,
    body_chrome: impl IntoElement,
    preview_id: impl Into<gpui::ElementId>,
    preview_text: String,
) -> gpui::Div {
    let preview_viewport = div()
        .relative()
        .w_full()
        .flex_1()
        .min_h(px(NUCLEUS_PREVIEW_MIN_HEIGHT))
        .rounded_md()
        .bg(theme::bg_surface())
        .border_1()
        .border_color(theme::hairline_border())
        .overflow_hidden()
        .child(
            div()
                .id(preview_id)
                .size_full()
                .overflow_y_scroll()
                .track_scroll(preview_scroll)
                .p_2()
                .pr_3()
                .text_xs()
                .text_color(theme::text_secondary())
                .child(preview_text),
        )
        .vertical_scrollbar(preview_scroll);

    let inspector_body = div()
        .relative()
        .flex_1()
        .min_h_0()
        .w_full()
        .overflow_hidden()
        .child(
            v_flex()
                .id("nucleus-inspector-body-scroll")
                .size_full()
                .overflow_y_scroll()
                .track_scroll(inspector_scroll)
                .pr_2()
                .gap_2()
                .child(body_chrome)
                .child(preview_viewport),
        )
        .vertical_scrollbar(inspector_scroll);

    v_flex()
        .size_full()
        .min_h_0()
        .min_w_0()
        .overflow_hidden()
        .p_3()
        .gap_2()
        .bg(theme::glass_card())
        .border_t_1()
        .border_color(theme::hairline_border())
        .child(header)
        .child(inspector_body)
}

/// Applies a zoom delta anchored at `cursor_pos` relative to `canvas_center` so the graph point
/// directly under the mouse cursor stays stationary on screen while zooming in or out.
pub(crate) fn apply_nucleus_zoom_at_cursor(
    current_zoom: f32,
    current_pan: (f32, f32),
    zoom_delta: f32,
    cursor_pos: (f32, f32),
    canvas_center: (f32, f32),
) -> (f32, (f32, f32)) {
    let old_zoom = current_zoom.clamp(NUCLEUS_ZOOM_MIN, NUCLEUS_ZOOM_MAX);
    let factor = (1.0 + zoom_delta).clamp(0.5, 2.0);
    let new_zoom = (old_zoom * factor).clamp(NUCLEUS_ZOOM_MIN, NUCLEUS_ZOOM_MAX);
    if (new_zoom - old_zoom).abs() < f32::EPSILON {
        return (new_zoom, current_pan);
    }
    let ratio = new_zoom / old_zoom;
    let mx = cursor_pos.0 - canvas_center.0;
    let my = cursor_pos.1 - canvas_center.1;
    let new_pan_x = mx - (mx - current_pan.0) * ratio;
    let new_pan_y = my - (my - current_pan.1) * ratio;
    (new_zoom, (new_pan_x, new_pan_y))
}

/// Filters Nucleus Graph nodes by active filter mode (`None`/`"all"`, `"orphans"`, `"dead_links"`, or search query).
pub(crate) fn filter_nucleus_nodes(
    cached: &CachedNucleusGraph,
    filter: Option<&str>,
) -> Vec<hadron_forge::nucleus_graph::NucleusNode> {
    let filter_mode = filter.unwrap_or("all");
    let is_orphan_filter = filter_mode == "orphans";
    let is_dead_link_filter = filter_mode == "dead_links";
    let filter_str = filter.unwrap_or("").trim().to_lowercase();
    let dead_sources: HashSet<&str> = cached.dead_links.iter().map(|(s, _)| s.as_str()).collect();

    let mut out: Vec<hadron_forge::nucleus_graph::NucleusNode> = cached
        .nodes
        .values()
        .filter(|n| {
            if is_orphan_filter && !cached.orphaned_notes.contains(&n.slug) {
                return false;
            }
            if is_dead_link_filter && !dead_sources.contains(n.slug.as_str()) {
                return false;
            }
            if filter_str.is_empty() || filter_str == "orphans" || filter_str == "dead_links" {
                true
            } else {
                n.slug.to_lowercase().contains(&filter_str) || n.title.to_lowercase().contains(&filter_str)
            }
        })
        .cloned()
        .collect();
    out.sort_by(|a, b| a.slug.cmp(&b.slug));
    out
}

/// Filters Nucleus Graph nodes by active pill `mode` (`None`/`"all"`, `"orphans"`,
/// `"dead_links"`) intersected with a trimmed case-insensitive `query` across `slug`,
/// `title`, `path`, and in-memory `note_bodies`. Returns the set of matching slugs.
pub(crate) fn filter_nucleus_nodes_with_query(
    cached: &CachedNucleusGraph,
    mode: Option<&str>,
    query: &str,
) -> HashSet<String> {
    let q = query.trim().to_lowercase();
    filter_nucleus_nodes(cached, mode)
        .into_iter()
        .filter(|n| {
            if q.is_empty() {
                return true;
            }
            n.slug.to_lowercase().contains(&q)
                || n.title.to_lowercase().contains(&q)
                || n.path.to_lowercase().contains(&q)
                || cached
                    .note_bodies
                    .get(&n.slug)
                    .is_some_and(|body| body.to_lowercase().contains(&q))
        })
        .map(|n| n.slug)
        .collect()
}

/// Deterministic 3D spherical layout entry for a Nucleus note in the 3D Knowledge Sphere.
#[derive(Debug, Clone, PartialEq)]
pub struct NucleusSphereNode {
    pub slug: String,
    pub title: String,
    pub is_orphan: bool,
    pub has_dead_link: bool,
    pub is_invariant_linked: bool,
    pub shell_mult: f32,
    pub theta: f32,
    pub phi: f32,
}

/// Computes deterministic dual-shell 3D Fibonacci spherical coordinates for every note in `cached`:
/// - Healthy indexed notes (`!is_orphan && !has_dead_link`) reside on the primary `1.0x` Knowledge Shell.
/// - Orphaned (`is_orphan`) or broken-link (`has_dead_link`) notes reside on the outer `1.28x` Drift Shell.
pub(crate) fn compute_nucleus_sphere_layout(
    cached: &CachedNucleusGraph,
) -> Vec<NucleusSphereNode> {
    const GOLDEN_ANGLE: f32 = 2.399_963_1;
    let orphan_set: HashSet<&str> = cached.orphaned_notes.iter().map(|s| s.as_str()).collect();
    let dead_sources: HashSet<&str> = cached.dead_links.iter().map(|(s, _)| s.as_str()).collect();

    let mut inner_entries = Vec::new();
    let mut outer_entries = Vec::new();

    let mut sorted_entries: Vec<(&String, &hadron_forge::nucleus_graph::NucleusNode)> =
        cached.nodes.iter().collect();
    sorted_entries.sort_by(|(a, _), (b, _)| a.cmp(b));

    for (slug, node) in sorted_entries {
        let is_orphan = orphan_set.contains(slug.as_str());
        let has_dead_link = dead_sources.contains(slug.as_str());
        let is_invariant_linked = node.incoming_links.iter().any(|l| l == "invariants");
        if is_orphan || has_dead_link {
            outer_entries.push((slug, node, is_orphan, has_dead_link, is_invariant_linked));
        } else {
            inner_entries.push((slug, node, is_orphan, has_dead_link, is_invariant_linked));
        }
    }

    let inner_count = inner_entries.len().max(1);
    let outer_count = outer_entries.len().max(1);
    let mut result = Vec::with_capacity(cached.nodes.len());

    for (i, (slug, node, is_orphan, has_dead_link, is_invariant_linked)) in
        inner_entries.into_iter().enumerate()
    {
        let lat_frac = ((i as f32 + 0.5) / inner_count as f32) * 2.0 - 1.0;
        let theta = (lat_frac * 0.86).asin();
        let phi = (i as f32) * GOLDEN_ANGLE;
        result.push(NucleusSphereNode {
            slug: slug.clone(),
            title: node.title.clone(),
            is_orphan,
            has_dead_link,
            is_invariant_linked,
            shell_mult: 1.0,
            theta,
            phi,
        });
    }

    for (i, (slug, node, is_orphan, has_dead_link, is_invariant_linked)) in
        outer_entries.into_iter().enumerate()
    {
        let lat_frac = ((i as f32 + 0.5) / outer_count as f32) * 2.0 - 1.0;
        let theta = (lat_frac * 0.88).asin();
        let phi = (i as f32) * GOLDEN_ANGLE + 1.25;
        result.push(NucleusSphereNode {
            slug: slug.clone(),
            title: node.title.clone(),
            is_orphan,
            has_dead_link,
            is_invariant_linked,
            shell_mult: 1.28,
            theta,
            phi,
        });
    }

    result
}

impl super::Chamber {
    /// Offload a Nucleus Graph remediation action plus graph/fingerprint/health rebuild onto
    /// GPUI's background executor so WSL 9P / disk I/O never blocks the UI thread, surfacing
    /// any mutation errors via toast instead of discarding them.
    pub(super) fn spawn_nucleus_remediation(
        &mut self,
        repo_root: std::path::PathBuf,
        op: NucleusRemediationOp,
        cx: &mut Context<Self>,
    ) {
        let seq = NUCLEUS_REMEDIATION_SEQ
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
            + 1;
        self.cached_nucleus_graph_loading.set(true);
        if op.clears_selected_note() {
            self.visualizer_selected_note = None;
        }
        cx.notify();

        let label = op.action_label();
        cx.spawn(async move |this, cx| {
            let (outcome, graph, fp, health) = cx
                .background_executor()
                .spawn(async move {
                    let outcome = run_nucleus_remediation(&repo_root, &op);
                    let graph = CachedNucleusGraph::build_and_save(&repo_root);
                    let fp = super::visualizer::compute_nucleus_graph_fingerprint(&repo_root);
                    let health = hadron_gatekeeper::RepoMonitor::check_repo(&repo_root);
                    (outcome, graph, fp, health)
                })
                .await;

            let _ = this.update(cx, |chamber, cx| {
                if NUCLEUS_REMEDIATION_SEQ.load(std::sync::atomic::Ordering::SeqCst) == seq {
                    *chamber.cached_nucleus_graph.borrow_mut() = Some(graph);
                    chamber.cached_nucleus_fingerprint = fp;
                    chamber.repo_health_report = Some(health);
                    chamber.cached_nucleus_graph_loading.set(false);
                }
                if let Some((kind, msg)) = outcome.error_toast(label) {
                    chamber.show_toast(kind, msg, Some(6), cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn nucleus_graph_view(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let repo_root = crate::vcs::repo_root_of(&self.path).to_path_buf();

        if self.cached_nucleus_graph.borrow().is_none() {
            self.warm_visualizer_graphs(cx);
        }

        let cache_ref = self.cached_nucleus_graph.borrow();
        let mode_switcher = self.visualizer_mode_switcher_header(cx);

        let Some(cached) = cache_ref.as_ref() else {
            return v_flex()
                .id("nucleus-graph-container")
                .size_full()
                .bg(theme::canvas_base())
                .child(
                    h_flex()
                        .w_full()
                        .justify_between()
                        .items_center()
                        .px_4()
                        .py_2()
                        .border_b_1()
                        .border_color(theme::hairline_border())
                        .child(mode_switcher),
                )
                .child(
                    v_flex()
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .p_4()
                        .items_center()
                        .justify_center()
                        .child(
                            div()
                                .w_full()
                                .max_w(px(360.0))
                                .child(widgets::empty_state(
                                    Some(IconName::Bot),
                                    "Simulating Nucleus Knowledge Graph",
                                    "Indexing notes, wiki-links, and 3D spherical topology…",
                                )),
                        ),
                )
                .into_any_element();
        };

        let selected_note = self.visualizer_selected_note.clone();
        let hovered_note = self.nucleus_graph_hovered_note.clone();
        let filter_mode = self.visualizer_nucleus_filter.as_deref().unwrap_or("all");
        let is_orphan_filter = filter_mode == "orphans";
        let is_dead_link_filter = filter_mode == "dead_links";
        let is_all_filter = !is_orphan_filter && !is_dead_link_filter;
        let dead_sources: HashSet<String> = cached.dead_links.iter().map(|(s, _)| s.clone()).collect();
        let zoom = self.nucleus_graph_zoom.clamp(NUCLEUS_ZOOM_MIN, NUCLEUS_ZOOM_MAX);
        let (pan_x, pan_y) = self.nucleus_graph_pan;

        // Header Stats Badges (navigation controls live in the on-canvas floating pill)
        let is_revalidating = self.cached_nucleus_graph_loading.get();

        let stats_hud = h_flex()
            .min_w_0()
            .gap_1p5()
            .flex_wrap()
            .justify_end()
            .items_center()
            .child(
                widgets::chip_button("nucleus-hud-refresh")
                    .rounded_full()
                    .px_2p5()
                    .py_1()
                    .text_color(if is_revalidating {
                        theme::text_muted()
                    } else {
                        theme::text_secondary()
                    })
                    .child(Icon::new(IconName::Redo).xsmall())
                    .child(if is_revalidating {
                        "Refreshing…"
                    } else {
                        "Refresh"
                    })
                    .tooltip(|window, cx| {
                        Tooltip::new("Rescan Nucleus notes and repository health").build(window, cx)
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.refresh_nucleus_graph(cx);
                        let seq = NUCLEUS_REMEDIATION_SEQ
                            .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
                            + 1;
                        let root = crate::vcs::repo_root_of(&this.path).to_path_buf();
                        cx.spawn(async move |this, cx| {
                            let report = cx
                                .background_executor()
                                .spawn(async move {
                                    hadron_gatekeeper::RepoMonitor::check_repo(&root)
                                })
                                .await;
                            let _ = this.update(cx, |chamber, cx| {
                                if NUCLEUS_REMEDIATION_SEQ
                                    .load(std::sync::atomic::Ordering::SeqCst)
                                    == seq
                                {
                                    chamber.repo_health_report = Some(report);
                                    cx.notify();
                                }
                            });
                        })
                        .detach();
                        cx.notify();
                    })),
            )
            .child(
                div()
                    .px_2p5()
                    .py_1()
                    .rounded_full()
                    .bg(theme::bg_elevated())
                    .border_1()
                    .border_color(theme::hairline_border())
                    .text_xs()
                    .text_color(theme::accent())
                    .child(format!("{} Notes", cached.nodes.len())),
            )
            .child(
                div()
                    .px_2p5()
                    .py_1()
                    .rounded_full()
                    .bg(theme::bg_elevated())
                    .border_1()
                    .border_color(theme::hairline_border())
                    .text_xs()
                    .text_color(theme::text_secondary())
                    .child(format!("{} Links", cached.force_graph.edges.len())),
            );

        let oversized_rows = self
            .repo_health_report
            .as_ref()
            .map(|r| r.nucleus_oversized_feature_rows.as_slice())
            .unwrap_or(&[]);
        let oversized_banner =
            super::features_graph::format_oversized_feature_rows_banner(oversized_rows);
        let oversized_style = super::features_graph::OversizedFeatureRowsBannerStyle::for_theme();
        let health_state = nucleus_health_badge_state(cached.orphaned_notes.len(), cached.dead_links.len());
        let nucleus_health_summary = h_flex().min_w_0().flex_wrap().gap_1p5().items_center();
        let nucleus_health_summary = match health_state {
            NucleusHealthBadgeState::BothBad { orphans, dead_links } => nucleus_health_summary
                .child(
                    div()
                        .id("nucleus-hud-orphans")
                        .px_2p5()
                        .py_1()
                        .rounded_full()
                        .cursor_pointer()
                        .bg(theme::warning().opacity(0.18))
                        .border_1()
                        .border_color(theme::warning().opacity(0.4))
                        .text_xs()
                        .text_color(theme::warning())
                        .child(format!("{orphans} Orphans"))
                        .tooltip(|window, cx| {
                            Tooltip::new("Filter to orphaned (unindexed) notes").build(window, cx)
                        })
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.visualizer_nucleus_filter = Some("orphans".to_string());
                            cx.notify();
                        })),
                )
                .child(
                    div()
                        .id("nucleus-hud-dead-links")
                        .px_2p5()
                        .py_1()
                        .rounded_full()
                        .cursor_pointer()
                        .bg(theme::error().opacity(0.18))
                        .border_1()
                        .border_color(theme::error().opacity(0.4))
                        .text_xs()
                        .text_color(theme::error())
                        .child(format!("{dead_links} Dead Links"))
                        .tooltip(|window, cx| {
                            Tooltip::new("Filter to notes with broken [[wiki-links]]")
                                .build(window, cx)
                        })
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.visualizer_nucleus_filter = Some("dead_links".to_string());
                            cx.notify();
                        })),
                ),
            NucleusHealthBadgeState::OrphansOnly { orphans } => nucleus_health_summary.child(
                div()
                    .id("nucleus-hud-orphans")
                    .px_2p5()
                    .py_1()
                    .rounded_full()
                    .cursor_pointer()
                    .bg(theme::warning().opacity(0.18))
                    .border_1()
                    .border_color(theme::warning().opacity(0.4))
                    .text_xs()
                    .text_color(theme::warning())
                    .child(format!("{orphans} Orphans"))
                    .tooltip(|window, cx| {
                        Tooltip::new("Filter to orphaned (unindexed) notes").build(window, cx)
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.visualizer_nucleus_filter = Some("orphans".to_string());
                        cx.notify();
                    })),
            ),
            NucleusHealthBadgeState::DeadLinksOnly { dead_links } => nucleus_health_summary.child(
                div()
                    .id("nucleus-hud-dead-links")
                    .px_2p5()
                    .py_1()
                    .rounded_full()
                    .cursor_pointer()
                    .bg(theme::error().opacity(0.18))
                    .border_1()
                    .border_color(theme::error().opacity(0.4))
                    .text_xs()
                    .text_color(theme::error())
                    .child(format!("{dead_links} Dead Links"))
                    .tooltip(|window, cx| {
                        Tooltip::new("Filter to notes with broken [[wiki-links]]").build(window, cx)
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.visualizer_nucleus_filter = Some("dead_links".to_string());
                        cx.notify();
                    })),
            ),
            NucleusHealthBadgeState::Healthy => {
                if oversized_banner.is_none() {
                    nucleus_health_summary.child(
                        div()
                            .id("nucleus-hud-healthy")
                            .px_2p5()
                            .py_1()
                            .rounded_full()
                            .bg(theme::success().opacity(0.18))
                            .border_1()
                            .border_color(theme::success().opacity(0.4))
                            .text_xs()
                            .text_color(theme::success())
                            .child("Healthy"),
                    )
                } else {
                    nucleus_health_summary
                }
            }
        }
        .when_some(oversized_banner, |row, banner| {
            let tip = banner.tooltip.clone();
            row.child(
                div()
                    .id("nucleus-hud-oversized-features")
                    .px_2p5()
                    .py_1()
                    .rounded_full()
                    .cursor_pointer()
                    .bg(oversized_style.badge_bg)
                    .border_1()
                    .border_color(oversized_style.border)
                    .text_xs()
                    .text_color(oversized_style.accent)
                    .child(banner.badge_label)
                    .tooltip(move |window, cx| {
                        Tooltip::new(SharedString::from(tip.clone())).build(window, cx)
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.visualizer_mode = VisualizerMode::Features;
                        cx.notify();
                    })),
            )
        });

        let top_row = h_flex()
            .w_full()
            .min_w_0()
            .overflow_hidden()
            .flex_wrap()
            .gap_2()
            .justify_between()
            .items_center()
            .child(mode_switcher)
            .child(nucleus_health_summary);

        let header = div()
            .w_full()
            .px_4()
            .py_2()
            .border_b_1()
            .border_color(theme::hairline_border())
            .child(top_row)
            .child(
                h_flex()
                    .w_full()
                    .justify_end()
                    .items_center()
                    .pt_1p5()
                    .child(stats_hud),
            );

        // Searchable Note Inspector Dock with Filter Pills
        let trimmed_query = self.visualizer_nucleus_query.trim().to_string();
        let has_query = !trimmed_query.is_empty();
        let visible_node_slugs = filter_nucleus_nodes_with_query(
            cached,
            self.visualizer_nucleus_filter.as_deref(),
            &trimmed_query,
        );
        let filtered_notes: Vec<hadron_forge::nucleus_graph::NucleusNode> =
            filter_nucleus_nodes(cached, self.visualizer_nucleus_filter.as_deref())
                .into_iter()
                .filter(|n| visible_node_slugs.contains(&n.slug))
                .collect();

        // 3D Knowledge Sphere Node & Arc Canvas Rendering
        let sphere_nodes = compute_nucleus_sphere_layout(cached);
        let sphere_map: HashMap<String, NucleusSphereNode> = sphere_nodes
            .iter()
            .map(|n| (n.slug.clone(), n.clone()))
            .collect();

        let edges_list: Vec<ForceEdge> = cached
            .force_graph
            .edges
            .iter()
            .filter(|e| visible_node_slugs.contains(&e.source) && visible_node_slugs.contains(&e.target))
            .cloned()
            .collect();
        let dead_sources_set = dead_sources.clone();
        let dead_targets: HashSet<String> = cached.dead_links.iter().map(|(_, t)| t.clone()).collect();
        let sel_slug = selected_note.clone();
        let hov_slug = hovered_note.clone();

        let sphere_map_for_chips = sphere_map.clone();

        let hit_positions_cell = std::rc::Rc::new(std::cell::RefCell::new(Vec::<(String, Bounds<Pixels>, f32, f32, f32, f32)>::new()));
        let hit_positions_for_paint = hit_positions_cell.clone();
        let canvas_center_cell = std::rc::Rc::new(std::cell::Cell::new(self.nucleus_graph_canvas_center.get()));
        let canvas_center_for_paint = canvas_center_cell.clone();

        let yaw = self.nucleus_graph_yaw;
        let pitch = self.nucleus_graph_pitch;

        let canvas_elem = canvas(
            move |bounds, _, _| bounds,
            move |bounds, _, window, _cx| {
                let w = f32::from(bounds.size.width);
                let h = f32::from(bounds.size.height);
                let origin_x = f32::from(bounds.origin.x);
                let origin_y = f32::from(bounds.origin.y);

                let vp_cx = origin_x + w * 0.5;
                let vp_cy = origin_y + h * 0.5;
                // Store the unpanned viewport center so cursor-anchored zoom does not double-count pan.
                canvas_center_for_paint.set((vp_cx, vp_cy));
                let cx_pt = vp_cx + pan_x;
                let cy_pt = vp_cy + pan_y;

                let palette = NucleusCanvasPalette::for_theme();
                let base_radius = (w.min(h) * 0.36).clamp(110.0, 260.0);
                let camera_dist = 600.0;
                let rot = Rotation3D::new(yaw, pitch);

                // 1. Central Synaptic Knowledge Core Glow & Singularity
                let core_glow_r = px(46.0 * zoom.clamp(0.6, 2.5));
                window.paint_quad(
                    fill(
                        Bounds {
                            origin: point(px(cx_pt) - core_glow_r, px(cy_pt) - core_glow_r),
                            size: size(core_glow_r * 2.0, core_glow_r * 2.0),
                        },
                        palette.core_outer_glow,
                    )
                    .corner_radii(core_glow_r),
                );

                let core_mid_r = px(28.0 * zoom.clamp(0.6, 2.5));
                window.paint_quad(
                    fill(
                        Bounds {
                            origin: point(px(cx_pt) - core_mid_r, px(cy_pt) - core_mid_r),
                            size: size(core_mid_r * 2.0, core_mid_r * 2.0),
                        },
                        palette.core_mid_glow,
                    )
                    .corner_radii(core_mid_r),
                );

                let core_r = px(15.0 * zoom.clamp(0.6, 2.5));
                window.paint_quad(
                    fill(
                        Bounds {
                            origin: point(px(cx_pt) - core_r, px(cy_pt) - core_r),
                            size: size(core_r * 2.0, core_r * 2.0),
                        },
                        palette.core_center,
                    )
                    .corner_radii(core_r),
                );

                // 2. Wireframe Latitude & Meridian Constellation Rings
                let lats = [-0.75f32, -0.38, 0.0, 0.38, 0.75];
                for &lat_val in &lats {
                    let lat_theta = lat_val * (PI * 0.42);
                    let mut builder = PathBuilder::stroke(px(0.9));
                    let mut started = false;
                    for step in 0..=32 {
                        let phi = (step as f32 / 32.0) * (2.0 * PI);
                        let p3 = Point3D::from_spherical(base_radius, lat_theta, phi);
                        let p_rot = rot.transform(p3);
                        let (sx, sy, _z, _scale) = project_nucleus_point(
                            p_rot,
                            vp_cx,
                            vp_cy,
                            (pan_x, pan_y),
                            zoom,
                            camera_dist,
                        );
                        if !started {
                            builder.move_to(point(px(sx), px(sy)));
                            started = true;
                        } else {
                            builder.line_to(point(px(sx), px(sy)));
                        }
                    }
                    if let Ok(path) = builder.build() {
                        window.paint_path(path, palette.lat_ring);
                    }
                }

                for m_idx in 0..8 {
                    let phi = (m_idx as f32 / 8.0) * (2.0 * PI);
                    let mut builder = PathBuilder::stroke(px(0.8));
                    let mut started = false;
                    for step in 0..=32 {
                        let theta = (step as f32 / 32.0) * PI - (PI / 2.0);
                        let p3 = Point3D::from_spherical(base_radius, theta, phi);
                        let p_rot = rot.transform(p3);
                        let (sx, sy, _z, _scale) = project_nucleus_point(
                            p_rot,
                            vp_cx,
                            vp_cy,
                            (pan_x, pan_y),
                            zoom,
                            camera_dist,
                        );
                        if !started {
                            builder.move_to(point(px(sx), px(sy)));
                            started = true;
                        } else {
                            builder.line_to(point(px(sx), px(sy)));
                        }
                    }
                    if let Ok(path) = builder.build() {
                        window.paint_path(path, palette.meridian_ring);
                    }
                }

                // 3. Project Nodes into 3D Spherical Coordinates
                struct ProjNode {
                    slug: String,
                    is_orphan: bool,
                    has_dead_link: bool,
                    is_invariant_linked: bool,
                    theta: f32,
                    phi: f32,
                    sx: f32,
                    sy: f32,
                    z: f32,
                    scale: f32,
                }

                let mut proj_map: HashMap<String, ProjNode> = HashMap::new();
                for (slug, sp_node) in &sphere_map {
                    if !visible_node_slugs.contains(slug) {
                        continue;
                    }
                    let p3 = Point3D::from_spherical(
                        base_radius * sp_node.shell_mult,
                        sp_node.theta,
                        sp_node.phi,
                    );
                    let p_rot = rot.transform(p3);
                    let (sx, sy, z, scale) = project_nucleus_point(
                        p_rot,
                        vp_cx,
                        vp_cy,
                        (pan_x, pan_y),
                        zoom,
                        camera_dist,
                    );
                    proj_map.insert(
                        slug.clone(),
                        ProjNode {
                            slug: slug.clone(),
                            is_orphan: sp_node.is_orphan,
                            has_dead_link: sp_node.has_dead_link,
                            is_invariant_linked: sp_node.is_invariant_linked,
                            theta: sp_node.theta,
                            phi: sp_node.phi,
                            sx,
                            sy,
                            z,
                            scale,
                        },
                    );
                }

                // 4. Draw 3D Curved Link Arcs
                for edge in &edges_list {
                    if let (Some(n1), Some(n2)) = (proj_map.get(&edge.source), proj_map.get(&edge.target)) {
                        let is_selected_link = sel_slug.as_deref() == Some(&edge.source)
                            || sel_slug.as_deref() == Some(&edge.target)
                            || hov_slug.as_deref() == Some(&edge.source)
                            || hov_slug.as_deref() == Some(&edge.target);
                        let is_dead = dead_targets.contains(&edge.target)
                            || dead_sources_set.contains(&edge.source);

                        let mid_x = (n1.sx + n2.sx) * 0.5 + (cx_pt - (n1.sx + n2.sx) * 0.5) * 0.22;
                        let mid_y = (n1.sy + n2.sy) * 0.5 + (cy_pt - (n1.sy + n2.sy) * 0.5) * 0.22;

                        let stroke_w = if is_selected_link { 2.2 } else if is_dead { 1.5 } else { 1.0 };
                        let mut builder = PathBuilder::stroke(px(stroke_w));
                        builder.move_to(point(px(n1.sx), px(n1.sy)));
                        builder.line_to(point(px(mid_x), px(mid_y)));
                        builder.line_to(point(px(n2.sx), px(n2.sy)));

                        if let Ok(path) = builder.build() {
                            let color = if is_selected_link {
                                palette.link_selected
                            } else if is_dead {
                                palette.link_dead
                            } else if (n1.z + n2.z) < 0.0 {
                                palette.link_back
                            } else {
                                palette.link_front
                            };
                            window.paint_path(path, color);
                        }
                    }
                }

                // Radial Core Tether for Selected or Hovered Note
                if let Some(target_slug) = hov_slug.as_ref().or(sel_slug.as_ref()) {
                    if let Some(tnode) = proj_map.get(target_slug) {
                        let mut builder = PathBuilder::stroke(px(1.8));
                        builder.move_to(point(px(cx_pt), px(cy_pt)));
                        builder.line_to(point(px(tnode.sx), px(tnode.sy)));
                        if let Ok(path) = builder.build() {
                            window.paint_path(path, palette.core_tether);
                        }
                    }
                }

                // 5. Depth-Sorted 3D Note Orbs with Polarity-Aware Specular Pinpoint and Rims
                let mut sorted_nodes: Vec<&ProjNode> = proj_map.values().collect();
                sorted_nodes.sort_by(|a, b| a.z.partial_cmp(&b.z).unwrap_or(std::cmp::Ordering::Equal));

                let mut painted_hits = Vec::new();

                for node in sorted_nodes {
                    let is_selected = sel_slug.as_deref() == Some(node.slug.as_str());
                    let is_hovered = hov_slug.as_deref() == Some(node.slug.as_str());

                    let base_r = if is_selected {
                        10.5
                    } else if is_hovered {
                        9.0
                    } else if node.is_orphan || node.has_dead_link {
                        6.5
                    } else {
                        7.5
                    };
                    let orb_zoom = zoom.sqrt().clamp(0.75, 2.2);
                    let radius = px(base_r * node.scale * orb_zoom);
                    let center = point(px(node.sx), px(node.sy));
                    let alpha = if node.z < 0.0 {
                        palette.back_node_alpha
                    } else {
                        palette.front_node_alpha
                    };

                    // Outer Selection / Hover Glow
                    if is_selected || is_hovered {
                        let glow_r = radius + px(if is_selected { 6.5 } else { 4.5 });
                        let glow_bounds = Bounds {
                            origin: point(center.x - glow_r, center.y - glow_r),
                            size: size(glow_r * 2.0, glow_r * 2.0),
                        };
                        window.paint_quad(
                            fill(
                                glow_bounds,
                                theme::accent().opacity(if is_selected {
                                    palette.selected_glow_alpha
                                } else {
                                    palette.hovered_glow_alpha
                                }),
                            )
                            .corner_radii(glow_r),
                        );
                    }

                    // Invariant Halo Ring
                    if node.is_invariant_linked {
                        let inv_r = radius + px(3.0);
                        let inv_bounds = Bounds {
                            origin: point(center.x - inv_r, center.y - inv_r),
                            size: size(inv_r * 2.0, inv_r * 2.0),
                        };
                        window.paint_quad(
                            fill(
                                inv_bounds,
                                theme::halo_reasoning().opacity(palette.invariant_halo_alpha * alpha),
                            )
                            .corner_radii(inv_r),
                        );
                    }

                    // Polarity-aware contrast rim
                    let rim_r = radius + px(1.2);
                    let rim_bounds = Bounds {
                        origin: point(center.x - rim_r, center.y - rim_r),
                        size: size(rim_r * 2.0, rim_r * 2.0),
                    };
                    window.paint_quad(
                        fill(rim_bounds, palette.orb_rim.opacity(0.88 * alpha)).corner_radii(rim_r),
                    );

                    // Node Core Orb Quad
                    let node_bounds = Bounds {
                        origin: point(center.x - radius, center.y - radius),
                        size: size(radius * 2.0, radius * 2.0),
                    };

                    painted_hits.push((
                        node.slug.clone(),
                        node_bounds,
                        node.sx,
                        node.sy,
                        node.theta,
                        node.phi,
                    ));

                    let node_bg = if is_selected || is_hovered {
                        theme::accent().opacity(alpha)
                    } else if node.has_dead_link {
                        theme::error().opacity(alpha)
                    } else if node.is_orphan {
                        theme::warning().opacity(alpha)
                    } else {
                        theme::info().opacity(alpha)
                    };

                    window.paint_quad(fill(node_bounds, node_bg).corner_radii(radius));

                    // Polarity-aware specular glint (never hardcoded hex)
                    let spec_r = radius * 0.35;
                    let spec_bounds = Bounds {
                        origin: point(center.x - radius * 0.25, center.y - radius * 0.25),
                        size: size(spec_r, spec_r),
                    };
                    window.paint_quad(
                        fill(spec_bounds, palette.specular_glint.opacity(0.60 * alpha))
                            .corner_radii(spec_r),
                    );
                }

                if let Ok(mut cell) = hit_positions_for_paint.try_borrow_mut() {
                    *cell = painted_hits;
                }
            },
        )
        .size_full();

        let hit_positions_for_down = hit_positions_cell.clone();
        let hit_positions_for_up = hit_positions_cell.clone();
        let hit_positions_for_move = hit_positions_cell.clone();
        let canvas_center_for_scroll = canvas_center_cell.clone();

        let drag_mode = self.nucleus_graph_drag_mode;
        let zoom_pct = (zoom * 100.0).round() as i32;
        let canvas_controls_pill = h_flex()
            .id("nucleus-canvas-controls")
            .absolute()
            .left_3()
            .bottom_3()
            .items_center()
            .gap_1()
            .px_2()
            .py_1()
            .rounded_md()
            .bg(theme::glass_card().opacity(0.92))
            .border_1()
            .border_color(theme::hairline_border())
            .text_xs()
            .text_color(theme::text_muted())
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Middle, |_, _, cx| cx.stop_propagation())
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.nucleus_graph_last_mouse = None;
                    this.nucleus_graph_drag_action = None;
                    this.nucleus_graph_drag_moved = false;
                    cx.stop_propagation();
                }),
            )
            .on_mouse_up(
                MouseButton::Right,
                cx.listener(|this, _, _, cx| {
                    this.nucleus_graph_last_mouse = None;
                    this.nucleus_graph_drag_action = None;
                    this.nucleus_graph_drag_moved = false;
                    cx.stop_propagation();
                }),
            )
            .on_mouse_up(
                MouseButton::Middle,
                cx.listener(|this, _, _, cx| {
                    this.nucleus_graph_last_mouse = None;
                    this.nucleus_graph_drag_action = None;
                    this.nucleus_graph_drag_moved = false;
                    cx.stop_propagation();
                }),
            )
            .child(
                widgets::chip_button("nucleus-mode-orbit")
                    .px_1p5()
                    .py_0p5()
                    .when(drag_mode == NucleusDragMode::Orbit, |s| {
                        s.bg(theme::accent_soft())
                            .border_color(theme::accent().opacity(0.55))
                            .text_color(theme::accent())
                    })
                    .tooltip(|window, cx| {
                        Tooltip::new("Left-drag orbits the 3D sphere (hold Shift or Right-drag to pan)")
                            .build(window, cx)
                    })
                    .child("Orbit")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.nucleus_graph_drag_mode = NucleusDragMode::Orbit;
                        cx.notify();
                    })),
            )
            .child(
                widgets::chip_button("nucleus-mode-pan")
                    .px_1p5()
                    .py_0p5()
                    .when(drag_mode == NucleusDragMode::Pan, |s| {
                        s.bg(theme::accent_soft())
                            .border_color(theme::accent().opacity(0.55))
                            .text_color(theme::accent())
                    })
                    .tooltip(|window, cx| {
                        Tooltip::new("Left-drag pans the canvas").build(window, cx)
                    })
                    .child("Pan")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.nucleus_graph_drag_mode = NucleusDragMode::Pan;
                        cx.notify();
                    })),
            )
            .child(div().w(px(1.0)).h(px(14.0)).mx_0p5().bg(theme::hairline_border()))
            .child(
                widgets::chip_button("nucleus-zoom-out")
                    .px_1p5()
                    .py_0p5()
                    .child(Icon::new(IconName::Minus).xsmall())
                    .tooltip(|window, cx| Tooltip::new("Zoom out").build(window, cx))
                    .on_click(cx.listener(|this, _, _, cx| {
                        let center = this.nucleus_graph_canvas_center.get();
                        let (nz, np) = apply_nucleus_zoom_at_cursor(
                            this.nucleus_graph_zoom,
                            this.nucleus_graph_pan,
                            -0.20,
                            center,
                            center,
                        );
                        this.nucleus_graph_zoom = nz;
                        this.nucleus_graph_pan = np;
                        cx.notify();
                    })),
            )
            .child(div().px_1().child(format!("{zoom_pct}%")))
            .child(
                widgets::chip_button("nucleus-zoom-in")
                    .px_1p5()
                    .py_0p5()
                    .child(Icon::new(IconName::Plus).xsmall())
                    .tooltip(|window, cx| Tooltip::new("Zoom in").build(window, cx))
                    .on_click(cx.listener(|this, _, _, cx| {
                        let center = this.nucleus_graph_canvas_center.get();
                        let (nz, np) = apply_nucleus_zoom_at_cursor(
                            this.nucleus_graph_zoom,
                            this.nucleus_graph_pan,
                            0.25,
                            center,
                            center,
                        );
                        this.nucleus_graph_zoom = nz;
                        this.nucleus_graph_pan = np;
                        cx.notify();
                    })),
            )
            .child(
                widgets::chip_button("nucleus-zoom-center")
                    .px_1p5()
                    .py_0p5()
                    .child("Center")
                    .tooltip(|window, cx| {
                        Tooltip::new("Re-center pan and fit zoom (keeps orbit & selection)")
                            .build(window, cx)
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.nucleus_graph_zoom = 1.0;
                        this.nucleus_graph_pan = (0.0, 0.0);
                        cx.notify();
                    })),
            )
            .child(
                widgets::chip_button("nucleus-zoom-reset")
                    .px_1p5()
                    .py_0p5()
                    .child("Reset")
                    .tooltip(|window, cx| {
                        Tooltip::new("Reset orbit, zoom, pan, and selection").build(window, cx)
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.nucleus_graph_zoom = 1.0;
                        this.nucleus_graph_pan = (0.0, 0.0);
                        this.nucleus_graph_yaw = NUCLEUS_DEFAULT_YAW;
                        this.nucleus_graph_pitch = NUCLEUS_DEFAULT_PITCH;
                        this.nucleus_graph_drag_mode = NucleusDragMode::Orbit;
                        this.visualizer_selected_note = None;
                        this.nucleus_graph_hovered_note = None;
                        cx.notify();
                    })),
            );

        let hud_focus_text = hovered_note
            .as_ref()
            .or(selected_note.as_ref())
            .and_then(|slug| cached.nodes.get(slug))
            .map(|node| {
                let is_orphan = cached.orphaned_notes.contains(&node.slug);
                let has_dead = dead_sources.contains(&node.slug);
                let is_inv = node.incoming_links.iter().any(|l| l == "invariants");
                nucleus_hud_focus_label(node, is_orphan, has_dead, is_inv)
            });

        let canvas_hud_overlay = h_flex()
            .absolute()
            .top_2()
            .right_3()
            .max_w(gpui::relative(0.92))
            .min_w_0()
            .px_2p5()
            .py_1()
            .rounded_md()
            .bg(theme::glass_card().opacity(0.92))
            .border_1()
            .border_color(theme::hairline_border())
            .text_xs()
            .text_color(if hud_focus_text.is_some() {
                theme::text()
            } else {
                theme::text_muted()
            })
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .child(
                        hud_focus_text.unwrap_or_else(|| NUCLEUS_HUD_IDLE_HINT.to_string()),
                    ),
            );

        let canvas_container = div()
            .id("nucleus-graph-canvas-viewport")
            .relative()
            .size_full()
            .min_h_0()
            .overflow_hidden()
            .cursor_grab()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, ev: &gpui::MouseDownEvent, _window, cx| {
                    if ev.click_count >= 2 {
                        let click_x = f32::from(ev.position.x);
                        let click_y = f32::from(ev.position.y);
                        let over_node = hit_positions_for_down.borrow().iter().any(|(_, _, sx, sy, _, _)| {
                            let dx = *sx - click_x;
                            let dy = *sy - click_y;
                            (dx * dx + dy * dy) < 28.0 * 28.0
                        });
                        if !over_node {
                            this.nucleus_graph_zoom = 1.0;
                            this.nucleus_graph_pan = (0.0, 0.0);
                            this.nucleus_graph_last_mouse = None;
                            this.nucleus_graph_drag_action = None;
                            this.nucleus_graph_drag_moved = false;
                            cx.notify();
                            return;
                        }
                    }
                    this.nucleus_graph_last_mouse = Some(ev.position);
                    this.nucleus_graph_drag_action = resolve_nucleus_drag_action(
                        MouseButton::Left,
                        ev.modifiers.shift,
                        this.nucleus_graph_drag_mode,
                    );
                    this.nucleus_graph_drag_moved = false;
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, ev: &gpui::MouseDownEvent, _window, _cx| {
                    this.nucleus_graph_last_mouse = Some(ev.position);
                    this.nucleus_graph_drag_action = Some(NucleusDragMode::Pan);
                    this.nucleus_graph_drag_moved = false;
                }),
            )
            .on_mouse_down(
                MouseButton::Middle,
                cx.listener(move |this, ev: &gpui::MouseDownEvent, _window, _cx| {
                    this.nucleus_graph_last_mouse = Some(ev.position);
                    this.nucleus_graph_drag_action = Some(NucleusDragMode::Pan);
                    this.nucleus_graph_drag_moved = false;
                }),
            )
            .on_mouse_move(cx.listener(move |this, ev: &gpui::MouseMoveEvent, _window, cx| {
                this.nucleus_graph_canvas_center.set(canvas_center_cell.get());
                let active_drag_button = matches!(
                    ev.pressed_button,
                    Some(MouseButton::Left | MouseButton::Right | MouseButton::Middle)
                );
                if active_drag_button {
                    if let (Some(last_pos), Some(action)) =
                        (this.nucleus_graph_last_mouse, this.nucleus_graph_drag_action)
                    {
                        let dx = f32::from(ev.position.x - last_pos.x);
                        let dy = f32::from(ev.position.y - last_pos.y);
                        if this.nucleus_graph_drag_moved || (dx * dx + dy * dy) > 4.0 {
                            this.nucleus_graph_drag_moved = true;
                            let (yaw, pitch, pan) = apply_nucleus_drag_delta(
                                action,
                                dx,
                                dy,
                                this.nucleus_graph_yaw,
                                this.nucleus_graph_pitch,
                                this.nucleus_graph_pan,
                            );
                            this.nucleus_graph_yaw = yaw;
                            this.nucleus_graph_pitch = pitch;
                            this.nucleus_graph_pan = pan;
                            this.nucleus_graph_last_mouse = Some(ev.position);
                            cx.notify();
                        }
                    }
                } else {
                    this.nucleus_graph_last_mouse = None;
                    this.nucleus_graph_drag_action = None;
                    let mx = f32::from(ev.position.x);
                    let my = f32::from(ev.position.y);
                    let mut closest_hover: Option<String> = None;
                    let mut min_dist_sq = 18.0 * 18.0;
                    for (slug, _bounds, sx, sy, _theta, _phi) in hit_positions_for_move.borrow().iter() {
                        let dx = *sx - mx;
                        let dy = *sy - my;
                        let d_sq = dx * dx + dy * dy;
                        if d_sq < min_dist_sq {
                            min_dist_sq = d_sq;
                            closest_hover = Some(slug.clone());
                        }
                    }
                    if this.nucleus_graph_hovered_note != closest_hover {
                        this.nucleus_graph_hovered_note = closest_hover;
                        cx.notify();
                    }
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(move |this, ev: &gpui::MouseUpEvent, _window, cx| {
                    let had_canvas_mouse_down = this.nucleus_graph_last_mouse.is_some();
                    this.nucleus_graph_last_mouse = None;
                    this.nucleus_graph_drag_action = None;
                    if had_canvas_mouse_down && !this.nucleus_graph_drag_moved {
                        let click_pos = ev.position;
                        let click_x = f32::from(click_pos.x);
                        let click_y = f32::from(click_pos.y);

                        let mut closest_node: Option<(String, f32, f32)> = None;
                        let mut min_dist_sq = 28.0 * 28.0;

                        for (slug, _bounds, sx, sy, theta, phi) in hit_positions_for_up.borrow().iter() {
                            let dx = *sx - click_x;
                            let dy = *sy - click_y;
                            let d_sq = dx * dx + dy * dy;
                            if d_sq < min_dist_sq {
                                min_dist_sq = d_sq;
                                closest_node = Some((slug.clone(), *theta, *phi));
                            }
                        }

                        if let Some((slug, theta, phi)) = closest_node {
                            this.visualizer_selected_note = Some(slug);
                            let (yaw, pitch) = focus_angles_for_spherical(theta, phi);
                            this.nucleus_graph_yaw = yaw;
                            this.nucleus_graph_pitch = pitch;
                            this.nucleus_graph_pan = (0.0, 0.0);
                            cx.notify();
                        } else if this.visualizer_selected_note.is_some() {
                            this.visualizer_selected_note = None;
                            cx.notify();
                        }
                    }
                    this.nucleus_graph_drag_moved = false;
                }),
            )
            .on_mouse_up(
                MouseButton::Right,
                cx.listener(move |this, _ev: &gpui::MouseUpEvent, _window, _cx| {
                    this.nucleus_graph_last_mouse = None;
                    this.nucleus_graph_drag_action = None;
                    this.nucleus_graph_drag_moved = false;
                }),
            )
            .on_mouse_up(
                MouseButton::Middle,
                cx.listener(move |this, _ev: &gpui::MouseUpEvent, _window, _cx| {
                    this.nucleus_graph_last_mouse = None;
                    this.nucleus_graph_drag_action = None;
                    this.nucleus_graph_drag_moved = false;
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(move |this, _ev: &gpui::MouseUpEvent, _window, _cx| {
                    this.nucleus_graph_last_mouse = None;
                    this.nucleus_graph_drag_action = None;
                    this.nucleus_graph_drag_moved = false;
                }),
            )
            .on_mouse_up_out(
                MouseButton::Right,
                cx.listener(move |this, _ev: &gpui::MouseUpEvent, _window, _cx| {
                    this.nucleus_graph_last_mouse = None;
                    this.nucleus_graph_drag_action = None;
                    this.nucleus_graph_drag_moved = false;
                }),
            )
            .on_mouse_up_out(
                MouseButton::Middle,
                cx.listener(move |this, _ev: &gpui::MouseUpEvent, _window, _cx| {
                    this.nucleus_graph_last_mouse = None;
                    this.nucleus_graph_drag_action = None;
                    this.nucleus_graph_drag_moved = false;
                }),
            )
            .on_scroll_wheel(cx.listener(move |this, ev: &gpui::ScrollWheelEvent, _window, cx| {
                cx.stop_propagation();
                let center = canvas_center_for_scroll.get();
                this.nucleus_graph_canvas_center.set(center);
                let delta = match ev.delta {
                    gpui::ScrollDelta::Lines(d) => d.y * 0.15,
                    gpui::ScrollDelta::Pixels(d) => f32::from(d.y) * 0.0025,
                };
                let cursor_pos = (f32::from(ev.position.x), f32::from(ev.position.y));
                let center_ref = if center.0 == 0.0 && center.1 == 0.0 {
                    cursor_pos
                } else {
                    center
                };
                let (new_zoom, new_pan) = apply_nucleus_zoom_at_cursor(
                    this.nucleus_graph_zoom,
                    this.nucleus_graph_pan,
                    delta,
                    cursor_pos,
                    center_ref,
                );
                this.nucleus_graph_zoom = new_zoom;
                this.nucleus_graph_pan = new_pan;
                cx.notify();
            }))
            .child(canvas_elem)
            .child(canvas_hud_overlay)
            .child(canvas_controls_pill);

        let orphans_for_bulk = cached.orphaned_notes.clone();
        let dead_links_for_bulk = cached.dead_links.clone();
        let repo_root_for_orphans = repo_root.clone();
        let repo_root_for_delete_orphans = repo_root.clone();
        let repo_root_for_dead = repo_root.clone();

        let filter_pills = h_flex()
            .w_full()
            .min_w_0()
            .justify_between()
            .items_center()
            .flex_wrap()
            .gap_1p5()
            .px_3()
            .py_1p5()
            .border_b_1()
            .border_color(theme::hairline_border())
            .bg(theme::glass_card().opacity(0.35))
            .child(
                h_flex()
                    .min_w_0()
                    .flex_wrap()
                    .gap_1p5()
                    .items_center()
                    .child(
                        widgets::filter_pill("nucleus-filter-all", is_all_filter)
                            .child(format!("All Notes ({})", cached.nodes.len()))
                            .tooltip(|window, cx| {
                                Tooltip::new("Show all Nucleus notes").build(window, cx)
                            })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.visualizer_nucleus_filter = None;
                                cx.notify();
                            })),
                    )
                    .child(
                        widgets::filter_pill("nucleus-filter-orphans", is_orphan_filter)
                            .when(is_orphan_filter, |s| {
                                s.bg(theme::warning().opacity(0.18))
                                    .border_color(theme::warning().opacity(0.55))
                                    .text_color(theme::warning())
                            })
                            .child(format!("Orphans ({})", cached.orphaned_notes.len()))
                            .tooltip(|window, cx| {
                                Tooltip::new("Show unindexed orphan notes").build(window, cx)
                            })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.visualizer_nucleus_filter = Some("orphans".to_string());
                                cx.notify();
                            })),
                    )
                    .child(
                        widgets::filter_pill("nucleus-filter-dead-links", is_dead_link_filter)
                            .when(is_dead_link_filter, |s| {
                                s.bg(theme::danger_soft())
                                    .border_color(theme::error().opacity(0.55))
                                    .text_color(theme::error())
                            })
                            .child(format!("Dead Links ({})", cached.dead_links.len()))
                            .tooltip(|window, cx| {
                                Tooltip::new("Show notes with broken [[wiki-links]]")
                                    .build(window, cx)
                            })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.visualizer_nucleus_filter = Some("dead_links".to_string());
                                cx.notify();
                            })),
                    ),
            )
            .child(
                h_flex()
                    .flex_1()
                    .min_w(px(150.0))
                    .max_w(px(260.0))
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
                            .child(Input::new(&self.nucleus_search_input).xsmall().w_full()),
                    )
                    .when(has_query, |row| {
                        row.child(
                            widgets::chip_button("nucleus-search-clear")
                                .px_1p5()
                                .py_0p5()
                                .tooltip(|window, cx| {
                                    Tooltip::new("Clear note search").build(window, cx)
                                })
                                .child(Icon::new(IconName::Close).xsmall())
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.nucleus_search_input
                                        .update(cx, |s, cx| s.set_value("", window, cx));
                                    this.visualizer_nucleus_query.clear();
                                    cx.notify();
                                })),
                        )
                    }),
            )
            .when(is_orphan_filter && !orphans_for_bulk.is_empty(), |bar| {
                let orphans_to_index = orphans_for_bulk.clone();
                let orphans_to_delete = orphans_for_bulk.clone();
                let bulk_count = orphans_for_bulk.len();
                bar.child(
                    h_flex()
                        .min_w_0()
                        .flex_wrap()
                        .gap_1p5()
                        .items_center()
                        .child(
                            widgets::chip_button("nucleus-index-all-orphans")
                                .bg(theme::accent_soft())
                                .border_color(theme::accent().opacity(0.45))
                                .text_color(theme::accent())
                                .child("+ Index All Orphans")
                                .tooltip(move |window, cx| {
                                    Tooltip::new(format!(
                                        "Append all {bulk_count} orphan note(s) to index.md"
                                    ))
                                    .build(window, cx)
                                })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.spawn_nucleus_remediation(
                                        repo_root_for_orphans.clone(),
                                        NucleusRemediationOp::IndexOrphans(orphans_to_index.clone()),
                                        cx,
                                    );
                                })),
                        )
                        .child(
                            widgets::chip_button("nucleus-delete-all-orphans")
                                .bg(theme::danger_soft())
                                .border_color(theme::error().opacity(0.45))
                                .text_color(theme::error())
                                .child("Delete All Orphans")
                                .tooltip(move |window, cx| {
                                    Tooltip::new(format!(
                                        "Delete all {bulk_count} unindexed orphan note file(s)"
                                    ))
                                    .build(window, cx)
                                })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.spawn_nucleus_remediation(
                                        repo_root_for_delete_orphans.clone(),
                                        NucleusRemediationOp::DeleteOrphans(orphans_to_delete.clone()),
                                        cx,
                                    );
                                })),
                        ),
                )
            })
            .when(is_dead_link_filter && !dead_links_for_bulk.is_empty(), |bar| {
                let dead_count = dead_links_for_bulk.len();
                bar.child(
                    widgets::chip_button("nucleus-strip-all-dead-links")
                        .bg(theme::danger_soft())
                        .border_color(theme::error().opacity(0.45))
                        .text_color(theme::error())
                        .child("Unlink All Dead Links")
                        .tooltip(move |window, cx| {
                            Tooltip::new(format!(
                                "Rewrite all {dead_count} broken [[wiki-link]](s) into plain code text"
                            ))
                            .build(window, cx)
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.spawn_nucleus_remediation(
                                repo_root_for_dead.clone(),
                                NucleusRemediationOp::UnlinkDeadLinks(dead_links_for_bulk.clone()),
                                cx,
                            );
                        })),
                )
            });

        let note_chips_body: gpui::AnyElement = if filtered_notes.is_empty() {
            let (empty_title, empty_detail) = if has_query {
                (
                    "No Matching Notes",
                    "No Nucleus notes match the active search and filter.",
                )
            } else if is_orphan_filter {
                (
                    "No Orphan Notes",
                    "Every Nucleus note is indexed in index.md.",
                )
            } else if is_dead_link_filter {
                (
                    "No Dead Links",
                    "All [[wiki-links]] resolve to existing Nucleus notes.",
                )
            } else {
                (
                    "No Matching Notes",
                    "No Nucleus notes match the active filter.",
                )
            };
            div()
                .w_full()
                .p_2()
                .child(
                    widgets::empty_state(Some(IconName::Search), empty_title, empty_detail)
                        .when(!is_all_filter || has_query, |card| {
                            card.child(
                                widgets::chip_button("nucleus-reset-filter")
                                    .mt_1()
                                    .child("Show All Notes")
                                    .tooltip(|window, cx| {
                                        Tooltip::new("Clear active filter and show all notes")
                                            .build(window, cx)
                                    })
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.visualizer_nucleus_filter = None;
                                        this.visualizer_nucleus_query.clear();
                                        this.nucleus_search_input
                                            .update(cx, |s, cx| s.set_value("", window, cx));
                                        cx.notify();
                                    })),
                            )
                        }),
                )
                .into_any_element()
        } else {
            h_flex()
                .id("nucleus-notes-dock")
                .w_full()
                .min_w_0()
                .flex_shrink_0()
                .flex_wrap()
                .px_3()
                .py_2()
                .pr_4()
                .gap_1p5()
                .children(filtered_notes.iter().map(|n| {
                    let slug = n.slug.clone();
                    let is_sel = selected_note.as_deref() == Some(&slug);
                    let is_orphan = cached.orphaned_notes.contains(&slug);
                    let has_dead_link = dead_sources.contains(&slug);
                    let sphere_node_opt = sphere_map_for_chips.get(&slug).cloned();
                    let chip_tip = nucleus_note_chip_tooltip(n, is_orphan, has_dead_link);

                    let chip_bg: gpui::Hsla = if is_sel {
                        theme::accent_soft().into()
                    } else if has_dead_link {
                        theme::error().opacity(0.15).into()
                    } else if is_orphan {
                        theme::warning().opacity(0.15).into()
                    } else {
                        theme::bg_elevated().into()
                    };

                    let chip_border: gpui::Hsla = if is_sel {
                        theme::accent().into()
                    } else if has_dead_link {
                        theme::error().opacity(0.40).into()
                    } else if is_orphan {
                        theme::warning().opacity(0.40).into()
                    } else {
                        theme::hairline_border()
                    };

                    h_flex()
                        .id(SharedString::from(format!("nucleus-chip-{}", slug)))
                        .items_center()
                        .gap_1p5()
                        .px_2p5()
                        .py_1()
                        .rounded_md()
                        .cursor_pointer()
                        .bg(chip_bg)
                        .border_1()
                        .border_color(chip_border)
                        .hover(|s| s.border_color(theme::accent()))
                        .tooltip(move |window, cx| Tooltip::new(chip_tip.clone()).build(window, cx))
                        .child(
                            div()
                                .text_xs()
                                .font_weight(if is_sel {
                                    gpui::FontWeight::BOLD
                                } else {
                                    gpui::FontWeight::MEDIUM
                                })
                                .text_color(if is_sel {
                                    theme::accent()
                                } else {
                                    theme::text_secondary()
                                })
                                .truncate()
                                .max_w(px(140.0))
                                .child(n.slug.clone()),
                        )
                        .when(is_orphan, |chip| {
                            chip.child(
                                div()
                                    .flex_shrink_0()
                                    .px_1p5()
                                    .py_0p5()
                                    .rounded_sm()
                                    .bg(theme::warning().opacity(0.2))
                                    .text_xs()
                                    .text_color(theme::warning())
                                    .child("orphan"),
                            )
                        })
                        .when(has_dead_link, |chip| {
                            chip.child(
                                div()
                                    .flex_shrink_0()
                                    .px_1p5()
                                    .py_0p5()
                                    .rounded_sm()
                                    .bg(theme::error().opacity(0.2))
                                    .text_xs()
                                    .text_color(theme::error())
                                    .child("dead link"),
                            )
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.visualizer_selected_note = Some(slug.clone());
                            if let Some(ref sp) = sphere_node_opt {
                                let (yaw, pitch) = focus_angles_for_spherical(sp.theta, sp.phi);
                                this.nucleus_graph_yaw = yaw;
                                this.nucleus_graph_pitch = pitch;
                            }
                            this.nucleus_graph_pan = (0.0, 0.0);
                            cx.notify();
                        }))
                }))
                .into_any_element()
        };

        let note_chips_dock = div()
            .relative()
            .w_full()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .child(
                v_flex()
                    .id("nucleus-notes-dock-scroll")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.nucleus_notes_scroll)
                    .child(note_chips_body),
            )
            .vertical_scrollbar(&self.nucleus_notes_scroll);

        // Selected Note Inspector Panel (collapse-guarded so stacked banners never squeeze preview to 0px)
        let selected_note_panel = if let Some(n) =
            selected_note.as_ref().and_then(|slug| cached.nodes.get(slug))
        {
            let n_slug = n.slug.clone();
            let content_preview = cached
                .note_bodies
                .get(&n_slug)
                .cloned()
                .unwrap_or_else(|| "Note file content unavailable".to_string());
            let is_orphan = cached.orphaned_notes.contains(&n_slug);
            let note_dead_targets: Vec<String> = cached
                .dead_links
                .iter()
                .filter(|(src, _)| src == &n_slug)
                .map(|(_, tgt)| tgt.clone())
                .collect();
            let repo_for_index = repo_root.clone();
            let repo_for_delete = repo_root.clone();
            let slug_for_index = n_slug.clone();
            let slug_for_delete = n_slug.clone();
            let repo_rel_path = nucleus_note_repo_rel_path(&n.path);
            let open_target = nucleus_note_open_target(&repo_root, &n.path);
            let full_path_tip = repo_rel_path.clone().unwrap_or_else(|| n.path.clone());

            let mut header_actions = h_flex()
                .min_w_0()
                .flex_shrink_0()
                .gap_1()
                .items_center()
                .child(
                    div()
                        .id("nucleus-inspector-path")
                        .min_w_0()
                        .max_w(px(160.0))
                        .truncate()
                        .text_xs()
                        .text_color(theme::text_muted())
                        .tooltip(move |window, cx| {
                            Tooltip::new(full_path_tip.clone()).build(window, cx)
                        })
                        .child(n.path.clone()),
                );
            if let Some(copy_path) = repo_rel_path {
                header_actions = header_actions.child(
                    widgets::chip_button("copy-nucleus-note-path")
                        .px_1p5()
                        .py_0p5()
                        .child(Icon::new(IconName::Copy).xsmall())
                        .child("Copy")
                        .tooltip(|window, cx| {
                            Tooltip::new("Copy repository-relative note path").build(window, cx)
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            crate::sys::copy_to_system_clipboard(&copy_path);
                            cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                                copy_path.clone(),
                            ));
                            this.show_toast(
                                ToastKind::Success,
                                format!("Copied {copy_path}"),
                                Some(2),
                                cx,
                            );
                        })),
                );
            }
            if let Some(target_path) = open_target {
                header_actions = header_actions.child(
                    widgets::chip_button("open-nucleus-note-file")
                        .px_1p5()
                        .py_0p5()
                        .child(Icon::new(IconName::File).xsmall())
                        .child("Open")
                        .tooltip(|window, cx| {
                            Tooltip::new("Open note file in editor").build(window, cx)
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.open_in_editor(&target_path, None, cx);
                        })),
                );
            }
            header_actions = header_actions.child(
                widgets::chip_button("close-nucleus-note-inspector")
                    .px_1p5()
                    .py_0p5()
                    .child(Icon::new(IconName::Close).xsmall())
                    .tooltip(|window, cx| {
                        Tooltip::new("Close note inspector").build(window, cx)
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.visualizer_selected_note = None;
                        cx.notify();
                    })),
            );

            let inspector_header = h_flex()
                .w_full()
                .min_w_0()
                .flex_wrap()
                .gap_2()
                .justify_between()
                .items_center()
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_sm()
                        .font_weight(gpui::FontWeight::BOLD)
                        .text_color(theme::accent())
                        .child(n.slug.clone()),
                )
                .child(header_actions);

            let orphan_banner = if is_orphan {
                let index_slug_tip = slug_for_index.clone();
                let delete_slug_tip = slug_for_delete.clone();
                Some(
                    h_flex()
                        .w_full()
                        .min_w_0()
                        .flex_wrap()
                        .gap_2()
                        .items_center()
                        .p_2()
                        .rounded_md()
                        .bg(theme::warning().opacity(0.10))
                        .border_1()
                        .border_color(theme::warning().opacity(0.35))
                        .child(
                            div()
                                .text_xs()
                                .font_weight(gpui::FontWeight::BOLD)
                                .text_color(theme::warning())
                                .child("Orphan Note:"),
                        )
                        .child(
                            h_flex()
                                .flex_wrap()
                                .gap_1p5()
                                .items_center()
                                .px_2()
                                .py_0p5()
                                .rounded_sm()
                                .bg(theme::glass_card())
                                .border_1()
                                .border_color(theme::hairline_border())
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(theme::warning())
                                        .child(format!("[[{}]]", n_slug)),
                                )
                                .child(
                                    widgets::chip_button("nucleus-action-index-orphan")
                                        .bg(theme::accent_soft())
                                        .border_color(theme::accent().opacity(0.45))
                                        .text_color(theme::accent())
                                        .child("+ Add to Index")
                                        .tooltip(move |window, cx| {
                                            Tooltip::new(format!(
                                                "Add [[{index_slug_tip}]] to .hadron/nucleus/index.md"
                                            ))
                                            .build(window, cx)
                                        })
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.spawn_nucleus_remediation(
                                                repo_for_index.clone(),
                                                NucleusRemediationOp::IndexOrphans(vec![
                                                    slug_for_index.clone(),
                                                ]),
                                                cx,
                                            );
                                        })),
                                )
                                .child(
                                    widgets::chip_button("nucleus-action-delete-orphan")
                                        .bg(theme::danger_soft())
                                        .border_color(theme::error().opacity(0.45))
                                        .text_color(theme::error())
                                        .child("Delete Orphan")
                                        .tooltip(move |window, cx| {
                                            Tooltip::new(format!(
                                                "Delete unindexed note {delete_slug_tip}.md"
                                            ))
                                            .build(window, cx)
                                        })
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.spawn_nucleus_remediation(
                                                repo_for_delete.clone(),
                                                NucleusRemediationOp::DeleteOrphans(vec![
                                                    slug_for_delete.clone(),
                                                ]),
                                                cx,
                                            );
                                        })),
                                ),
                        ),
                )
            } else {
                None
            };

            let dead_links_banner = if !note_dead_targets.is_empty() {
                let src_slug = n_slug.clone();
                let repo_for_links = repo_root.clone();
                Some(
                    h_flex()
                        .w_full()
                        .min_w_0()
                        .flex_wrap()
                        .gap_2()
                        .items_center()
                        .p_2()
                        .rounded_md()
                        .bg(theme::error().opacity(0.10))
                        .border_1()
                        .border_color(theme::error().opacity(0.35))
                        .child(
                            div()
                                .text_xs()
                                .font_weight(gpui::FontWeight::BOLD)
                                .text_color(theme::error())
                                .child("Dead Links:"),
                        )
                        .children(note_dead_targets.into_iter().map(|target| {
                            let src_for_unlink = src_slug.clone();
                            let tgt_for_unlink = target.clone();
                            let tgt_for_stub = target.clone();
                            let unlink_tip = target.clone();
                            let stub_tip = target.clone();
                            let repo_unlink = repo_for_links.clone();
                            let repo_stub = repo_for_links.clone();

                            h_flex()
                                .flex_wrap()
                                .gap_1p5()
                                .items_center()
                                .px_2()
                                .py_0p5()
                                .rounded_sm()
                                .bg(theme::glass_card())
                                .border_1()
                                .border_color(theme::hairline_border())
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(theme::error())
                                        .child(format!("[[{}]]", target)),
                                )
                                .child(
                                    widgets::chip_button(SharedString::from(format!(
                                        "nucleus-unlink-{}-{}",
                                        src_for_unlink, target
                                    )))
                                    .bg(theme::danger_soft())
                                    .border_color(theme::error().opacity(0.45))
                                    .text_color(theme::error())
                                    .child("Unlink")
                                    .tooltip(move |window, cx| {
                                        Tooltip::new(format!(
                                            "Remove broken [[{unlink_tip}]] link from note"
                                        ))
                                        .build(window, cx)
                                    })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.spawn_nucleus_remediation(
                                            repo_unlink.clone(),
                                            NucleusRemediationOp::UnlinkDeadLinks(vec![(
                                                src_for_unlink.clone(),
                                                tgt_for_unlink.clone(),
                                            )]),
                                            cx,
                                        );
                                    })),
                                )
                                .child(
                                    widgets::chip_button(SharedString::from(format!(
                                        "nucleus-stub-{}-{}",
                                        src_slug, target
                                    )))
                                    .bg(theme::accent_soft())
                                    .border_color(theme::accent().opacity(0.45))
                                    .text_color(theme::accent())
                                    .child("+ Create Stub")
                                    .tooltip(move |window, cx| {
                                        Tooltip::new(format!(
                                            "Create stub note notes/{stub_tip}.md and index it"
                                        ))
                                        .build(window, cx)
                                    })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.spawn_nucleus_remediation(
                                            repo_stub.clone(),
                                            NucleusRemediationOp::CreateStub(
                                                tgt_for_stub.clone(),
                                            ),
                                            cx,
                                        );
                                    })),
                                )
                        })),
                )
            } else {
                None
            };

            let body_chrome = v_flex()
                .w_full()
                .min_w_0()
                .flex_shrink_0()
                .gap_2()
                .child(
                    div()
                        .w_full()
                        .min_w_0()
                        .text_xs()
                        .text_color(theme::text())
                        .child(n.title.clone()),
                )
                .child(
                    h_flex()
                        .flex_wrap()
                        .gap_3()
                        .items_center()
                        .text_xs()
                        .text_color(theme::text_muted())
                        .child(format!("Incoming: {} link(s)", n.incoming_links.len()))
                        .child(format!("Outgoing: {} link(s)", n.outgoing_links.len())),
                )
                .children(orphan_banner)
                .children(dead_links_banner);

            Some(nucleus_selected_note_panel_layout(
                &self.nucleus_inspector_scroll,
                &self.nucleus_preview_scroll,
                inspector_header,
                body_chrome,
                SharedString::from(format!("nucleus-preview-{}", n.slug)),
                content_preview,
            ))
        } else {
            None
        };

        let notes_dock_group = v_flex()
            .size_full()
            .overflow_hidden()
            .bg(theme::glass_card().opacity(0.35))
            .child(filter_pills)
            .child(note_chips_dock);

        let mut bottom_panes = vec![(
            "nucleus-dock-splitter",
            super::visualizer::VisualizerSplitSlot::NucleusDock,
            notes_dock_group.into_any_element(),
        )];
        if let Some(panel) = selected_note_panel {
            bottom_panes.push((
                "nucleus-preview-splitter",
                super::visualizer::VisualizerSplitSlot::NucleusPreview,
                panel.size_full().min_h_0().overflow_hidden().into_any_element(),
            ));
        }

        let resizable_body = self.visualizer_v_split(
            "nucleus-graph-v-split",
            None,
            160.0,
            canvas_container.into_any_element(),
            bottom_panes,
            cx,
        );

        v_flex()
            .id("nucleus-graph-container")
            .size_full()
            .bg(theme::canvas_base())
            .child(header)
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

    #[test]
    fn test_force_directed_graph_repulsion() {
        let mut graph = ForceDirectedGraph::new();
        // Place two nodes very close together
        graph.add_node("note-a", 0.0, 0.0);
        graph.add_node("note-b", 1.0, 0.0);
        graph.add_edge("note-a", "note-b");

        graph.step_simulation(100.0, 0.0, 0.9);

        let na = &graph.nodes["note-a"];
        let nb = &graph.nodes["note-b"];

        // Repulsion should push them further apart along the x axis
        assert!(na.x < 0.0);
        assert!(nb.x > 1.0);
    }

    #[test]
    fn test_remove_dead_link_from_markdown_strips_wiki_and_md_links() {
        let src = "See [[missing-note]] and [Missing](notes/missing-note.md) for details, keep [[valid-note]].";
        let cleaned = remove_dead_link_from_markdown(src, "missing-note");
        assert_eq!(
            cleaned,
            "See `missing-note` and Missing for details, keep [[valid-note]]."
        );
        let remaining_links = hadron_forge::nucleus_graph::extract_note_links(&cleaned);
        assert_eq!(remaining_links, vec!["valid-note".to_string()]);
    }

    #[test]
    fn test_orphan_and_dead_link_remediation_helpers() {
        let tmp = tempfile::tempdir().unwrap();
        let nucleus_dir = tmp.path().join(".hadron/nucleus");
        let notes_dir = nucleus_dir.join("notes");
        std::fs::create_dir_all(&notes_dir).unwrap();
        std::fs::write(nucleus_dir.join("index.md"), "# Index\n").unwrap();
        std::fs::write(
            notes_dir.join("orphan-a.md"),
            "---\nname: orphan-a\ndescription: First orphan lesson\n---\nLinks to [[missing-target]].\n",
        )
        .unwrap();
        std::fs::write(
            notes_dir.join("orphan-b.md"),
            "---\nname: orphan-b\ndescription: Second orphan\n---\nStandalone.\n",
        )
        .unwrap();

        let (nodes, dead_links) = hadron_forge::nucleus_graph::build_nucleus_graph(&nucleus_dir);
        assert_eq!(nodes.len(), 2);
        assert_eq!(dead_links, vec![("orphan-a".to_string(), "missing-target".to_string())]);
        assert!(nodes["orphan-b"].incoming_links.is_empty());

        // 1. Index orphan-b -> no longer orphan
        index_orphan_note(&nucleus_dir, "orphan-b").unwrap();
        let (nodes, _) = hadron_forge::nucleus_graph::build_nucleus_graph(&nucleus_dir);
        assert_eq!(nodes["orphan-b"].incoming_links, vec!["index".to_string()]);

        // 2. Create stub for missing-target -> dead link resolved and orphan-a now has outgoing link to valid note
        create_stub_note(&nucleus_dir, "missing-target").unwrap();
        let (nodes, dead_links) = hadron_forge::nucleus_graph::build_nucleus_graph(&nucleus_dir);
        assert!(dead_links.is_empty());
        assert!(nodes.contains_key("missing-target"));

        // 3. Delete orphan-b
        delete_orphan_note(&nucleus_dir, "orphan-b").unwrap();
        let (nodes, _) = hadron_forge::nucleus_graph::build_nucleus_graph(&nucleus_dir);
        assert!(!nodes.contains_key("orphan-b"));
    }

    #[test]
    fn test_nucleus_zoom_and_cursor_anchored_pan() {
        let canvas_center = (450.0, 200.0);
        let cursor = (520.0, 230.0);
        let initial_pan = (10.0, -5.0);

        // Cursor position relative to initial pan stays anchored at the same world point after zoom.
        let (new_zoom, (pan_x, pan_y)) =
            apply_nucleus_zoom_at_cursor(1.0, initial_pan, 0.5, cursor, canvas_center);
        assert!((new_zoom - 1.5).abs() < 1e-4);

        let dx_before = (cursor.0 - (canvas_center.0 + initial_pan.0)) / 1.0;
        let dy_before = (cursor.1 - (canvas_center.1 + initial_pan.1)) / 1.0;
        let dx_after = (cursor.0 - (canvas_center.0 + pan_x)) / new_zoom;
        let dy_after = (cursor.1 - (canvas_center.1 + pan_y)) / new_zoom;
        assert!((dx_after - dx_before).abs() < 1e-3);
        assert!((dy_after - dy_before).abs() < 1e-3);

        // Clamping bounds (0.5x to 24.0x)
        let (max_z, _) = apply_nucleus_zoom_at_cursor(20.0, (pan_x, pan_y), 0.5, cursor, canvas_center);
        assert_eq!(max_z, NUCLEUS_ZOOM_MAX);
        let (min_z, _) = apply_nucleus_zoom_at_cursor(0.55, (pan_x, pan_y), -0.5, cursor, canvas_center);
        assert_eq!(min_z, NUCLEUS_ZOOM_MIN);
    }

    #[test]
    fn test_filter_nucleus_nodes_isolates_orphans_and_dead_links() {
        let tmp = tempfile::tempdir().unwrap();
        let nucleus_dir = tmp.path().join(".hadron/nucleus");
        let notes_dir = nucleus_dir.join("notes");
        std::fs::create_dir_all(&notes_dir).unwrap();
        std::fs::write(
            nucleus_dir.join("index.md"),
            "- [connected-note](notes/connected-note.md) — Connected\n- [dead-link-note](notes/dead-link-note.md) — Has broken link\n",
        )
        .unwrap();
        std::fs::write(
            notes_dir.join("connected-note.md"),
            "---\nname: connected-note\ndescription: Connected\n---\nHealthy note.\n",
        )
        .unwrap();
        std::fs::write(
            notes_dir.join("dead-link-note.md"),
            "---\nname: dead-link-note\ndescription: Has broken link\n---\nLinks to [[missing-target]].\n",
        )
        .unwrap();
        std::fs::write(
            notes_dir.join("orphan-note.md"),
            "---\nname: orphan-note\ndescription: Unlinked orphan\n---\nLinks to [[connected-note]] but is unindexed.\n",
        )
        .unwrap();

        let cached = CachedNucleusGraph::build(tmp.path());

        let all = filter_nucleus_nodes(&cached, None);
        assert_eq!(all.len(), 3);

        let orphans = filter_nucleus_nodes(&cached, Some("orphans"));
        let orphan_slugs: Vec<String> = orphans.into_iter().map(|n| n.slug).collect();
        assert_eq!(orphan_slugs, vec!["orphan-note".to_string()]);

        let dead = filter_nucleus_nodes(&cached, Some("dead_links"));
        let dead_slugs: Vec<String> = dead.into_iter().map(|n| n.slug).collect();
        assert_eq!(dead_slugs, vec!["dead-link-note".to_string()]);
    }

    #[test]
    fn test_nucleus_health_badge_state_four_states() {
        assert_eq!(
            nucleus_health_badge_state(3, 2),
            NucleusHealthBadgeState::BothBad { orphans: 3, dead_links: 2 }
        );
        assert_eq!(
            nucleus_health_badge_state(5, 0),
            NucleusHealthBadgeState::OrphansOnly { orphans: 5 }
        );
        assert_eq!(
            nucleus_health_badge_state(0, 4),
            NucleusHealthBadgeState::DeadLinksOnly { dead_links: 4 }
        );
        assert_eq!(
            nucleus_health_badge_state(0, 0),
            NucleusHealthBadgeState::Healthy
        );
    }

    #[test]
    fn test_compute_nucleus_sphere_layout_dual_shell_placement() {
        let tmp = tempfile::tempdir().unwrap();
        let nucleus_dir = tmp.path().join(".hadron/nucleus");
        let notes_dir = nucleus_dir.join("notes");
        std::fs::create_dir_all(&notes_dir).unwrap();
        std::fs::write(
            nucleus_dir.join("index.md"),
            "- [healthy-note](notes/healthy-note.md) — Healthy\n",
        )
        .unwrap();
        std::fs::write(
            notes_dir.join("healthy-note.md"),
            "---\nname: healthy-note\ndescription: Healthy\n---\nHealthy note content.\n",
        )
        .unwrap();
        std::fs::write(
            notes_dir.join("orphan-note.md"),
            "---\nname: orphan-note\ndescription: Orphan\n---\nUnindexed orphan.\n",
        )
        .unwrap();

        let cached = CachedNucleusGraph::build(tmp.path());
        let layout = compute_nucleus_sphere_layout(&cached);
        assert_eq!(layout.len(), 2);

        let healthy_sp = layout.iter().find(|n| n.slug == "healthy-note").unwrap();
        let orphan_sp = layout.iter().find(|n| n.slug == "orphan-note").unwrap();

        assert_eq!(healthy_sp.shell_mult, 1.0);
        assert_eq!(orphan_sp.shell_mult, 1.28);
        assert!(orphan_sp.is_orphan);
    }

    #[test]
    fn test_spherical_camera_snap_angles() {
        let theta = 0.25;
        let phi = 1.20;
        let (yaw, pitch) = focus_angles_for_spherical(theta, phi);
        assert!(yaw >= 0.0 && yaw <= 2.0 * PI);
        assert_eq!(pitch, theta);
    }

    #[test]
    fn test_run_nucleus_remediation_reports_success_and_surfaces_errors() {
        let tmp = tempfile::tempdir().unwrap();
        let nucleus_dir = tmp.path().join(".hadron/nucleus");
        let notes_dir = nucleus_dir.join("notes");
        std::fs::create_dir_all(&notes_dir).unwrap();
        std::fs::write(nucleus_dir.join("index.md"), "# Index\n").unwrap();
        std::fs::write(
            notes_dir.join("orphan-x.md"),
            "---\nname: orphan-x\ndescription: Orphan X\n---\nLinks to [[dead-y]].\n",
        )
        .unwrap();

        let ok_index = run_nucleus_remediation(
            tmp.path(),
            &NucleusRemediationOp::IndexOrphans(vec!["orphan-x".into()]),
        );
        assert_eq!(ok_index.succeeded, 1);
        assert!(ok_index.errors.is_empty());
        assert!(ok_index.error_toast("Index").is_none());

        let ok_unlink = run_nucleus_remediation(
            tmp.path(),
            &NucleusRemediationOp::UnlinkDeadLinks(vec![("orphan-x".into(), "dead-y".into())]),
        );
        assert_eq!(ok_unlink.succeeded, 1);
        assert!(ok_unlink.errors.is_empty());

        // Attempting to unlink a non-existent note must surface an error rather than swallowing it.
        let err_unlink = run_nucleus_remediation(
            tmp.path(),
            &NucleusRemediationOp::UnlinkDeadLinks(vec![("no-such-note".into(), "dead-y".into())]),
        );
        assert_eq!(err_unlink.succeeded, 0);
        assert_eq!(err_unlink.errors.len(), 1);
        let (kind, msg) = err_unlink
            .error_toast(NucleusRemediationOp::UnlinkDeadLinks(vec![]).action_label())
            .expect("error toast expected");
        assert_eq!(kind, crate::app::toasts::ToastKind::Error);
        assert!(msg.contains("no-such-note -> dead-y"));
        assert!(msg.contains("1 error(s)"));

        // Attempting to write into a blocked index.md path (directory instead of file) surfaces error.
        let blocked = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(blocked.path().join(".hadron/nucleus/index.md")).unwrap();
        let err_stub = run_nucleus_remediation(
            blocked.path(),
            &NucleusRemediationOp::CreateStub("stub-z".into()),
        );
        assert_eq!(err_stub.succeeded, 0);
        assert_eq!(err_stub.errors.len(), 1);
        assert!(err_stub.error_toast("Create stub note").is_some());
    }

    #[test]
    fn test_nucleus_graph_remediation_rejects_path_traversal_slugs() {
        let tmp = tempfile::tempdir().unwrap();
        let nucleus_dir = tmp.path().join(".hadron/nucleus");
        std::fs::create_dir_all(nucleus_dir.join("notes")).unwrap();
        let victim = tmp.path().join(".hadron/victim.md");
        std::fs::write(&victim, "do not delete").unwrap();

        for bad in ["../victim", "../../etc/passwd", "sub/dir", "sub\\dir", "", ".hidden", "a\0b"] {
            assert_eq!(
                remove_dead_link_from_note(&nucleus_dir, bad, "x").unwrap_err().kind(),
                std::io::ErrorKind::InvalidInput,
                "remove_dead_link_from_note must reject {bad:?}"
            );
            assert_eq!(
                index_orphan_note(&nucleus_dir, bad).unwrap_err().kind(),
                std::io::ErrorKind::InvalidInput,
                "index_orphan_note must reject {bad:?}"
            );
            assert_eq!(
                delete_orphan_note(&nucleus_dir, bad).unwrap_err().kind(),
                std::io::ErrorKind::InvalidInput,
                "delete_orphan_note must reject {bad:?}"
            );
            assert_eq!(
                create_stub_note(&nucleus_dir, bad).unwrap_err().kind(),
                std::io::ErrorKind::InvalidInput,
                "create_stub_note must reject {bad:?}"
            );
        }
        assert!(victim.exists(), "traversal attempt must not delete sibling file");
    }

    #[test]
    fn swept_render_modules_contain_no_raw_warning_or_refresh_glyphs() {
        let sources = [
            ("nucleus_graph.rs", include_str!("nucleus_graph.rs")),
            ("visualizer.rs", include_str!("visualizer.rs")),
            ("pty_grid.rs", include_str!("pty_grid.rs")),
            ("split_canvas.rs", include_str!("split_canvas.rs")),
            ("stats.rs", include_str!("stats.rs")),
            ("chat.rs", include_str!("chat.rs")),
            ("artifacts.rs", include_str!("artifacts.rs")),
            ("gate_explorer.rs", include_str!("gate_explorer.rs")),
            ("git.rs", include_str!("git.rs")),
            ("terminal.rs", include_str!("terminal.rs")),
            ("diff_inspector.rs", include_str!("diff_inspector.rs")),
            ("dag_visualizer.rs", include_str!("dag_visualizer.rs")),
            ("overlays.rs", include_str!("overlays.rs")),
        ];
        for (name, src) in sources {
            assert!(
                !src.contains('\u{26A0}'),
                "{name} must use vector IconName::TriangleAlert instead of raw warning glyph"
            );
            assert!(
                !src.contains('\u{21BB}'),
                "{name} must use vector IconName::Redo instead of raw refresh glyph"
            );
        }
    }

    #[test]
    fn test_nucleus_canvas_palette_dark_and_daylight_parity() {
        let _guard = theme::lock_obsidian_theme();
        assert!(theme::is_dark());
        let dark = NucleusCanvasPalette::for_theme();
        assert!(dark.lat_ring.a >= 0.18 && dark.meridian_ring.a >= 0.12);
        assert!(dark.specular_glint.l > 0.75, "dark specular glint must stay luminous");

        theme::set_active_preset(crate::config::ThemePreset::Daylight);
        assert!(!theme::is_dark());
        let light = NucleusCanvasPalette::for_theme();
        assert!(
            light.lat_ring.a > dark.lat_ring.a,
            "Daylight Paper wireframe rings should boost opacity for light-canvas legibility"
        );
        assert!(
            light.back_node_alpha > dark.back_node_alpha,
            "Daylight Paper back-hemisphere nodes should keep higher alpha"
        );
        assert!(
            light.specular_glint.l > 0.90,
            "Daylight Paper specular glint must remain bright white (bg_surface), not dark text ink"
        );
    }

    #[test]
    fn test_nucleus_graph_production_source_ssot_and_no_hardcoded_white() {
        let full = include_str!("nucleus_graph.rs");
        let prod = full.split("#[cfg(test)]\nmod tests").next().unwrap_or(full);
        assert!(
            !prod.contains("0xffffff"),
            "nucleus_graph.rs must derive specular highlights from theme tokens, not hardcoded 0xffffff"
        );
        assert!(
            !prod.contains('\u{2715}'),
            "nucleus_graph.rs must use vector IconName::Close instead of raw ✕ glyph"
        );
        assert!(
            !prod.contains("glass_highlight().opacity("),
            "nucleus_graph.rs must not double-attenuate glass_highlight() for wireframe strokes"
        );
        assert!(prod.contains("widgets::filter_pill("));
        assert!(prod.contains("widgets::chip_button("));
        assert!(prod.contains("widgets::empty_state("));
        assert!(prod.contains("NucleusCanvasPalette::for_theme()"));
        assert!(prod.contains(".vertical_scrollbar("));
        assert!(prod.contains(".tooltip("));
    }

    #[test]
    fn test_filter_nucleus_nodes_sorts_deterministically_by_slug() {
        let tmp = tempfile::tempdir().unwrap();
        let nucleus_dir = tmp.path().join(".hadron/nucleus");
        let notes_dir = nucleus_dir.join("notes");
        std::fs::create_dir_all(&notes_dir).unwrap();
        std::fs::write(
            nucleus_dir.join("index.md"),
            "- [zeta-note](notes/zeta-note.md) — Z\n- [alpha-note](notes/alpha-note.md) — A\n- [mid-note](notes/mid-note.md) — M\n",
        )
        .unwrap();
        for slug in ["zeta-note", "alpha-note", "mid-note"] {
            std::fs::write(
                notes_dir.join(format!("{slug}.md")),
                format!("---\nname: {slug}\ndescription: {slug}\n---\nBody.\n"),
            )
            .unwrap();
        }

        let cached = CachedNucleusGraph::build(tmp.path());
        let slugs: Vec<String> = filter_nucleus_nodes(&cached, None)
            .into_iter()
            .map(|n| n.slug)
            .collect();
        assert_eq!(slugs, vec!["alpha-note", "mid-note", "zeta-note"]);
    }

    #[test]
    fn test_nucleus_hud_focus_label_and_chip_tooltip_formatting() {
        let node = hadron_forge::nucleus_graph::NucleusNode {
            slug: "gate-race".to_string(),
            title: "Shared target dir race".to_string(),
            path: ".hadron/nucleus/notes/gate-race.md".to_string(),
            incoming_links: vec!["index".to_string(), "invariants".to_string()],
            outgoing_links: vec!["other-note".to_string()],
        };

        let healthy = nucleus_hud_focus_label(&node, false, false, true);
        assert!(healthy.contains("Shared target dir race"));
        assert!(healthy.contains("gate-race"));
        assert!(healthy.contains("Knowledge 1.0x"));
        assert!(healthy.contains("invariant"));

        let drift = nucleus_hud_focus_label(&node, true, true, false);
        assert!(drift.contains("Drift 1.28x"));
        assert!(drift.contains("orphan, dead link"));

        let tip = nucleus_note_chip_tooltip(&node, true, false);
        assert!(tip.contains("Shared target dir race"));
        assert!(tip.contains("2 in / 1 out"));
        assert!(tip.contains("Orphan (unindexed)"));
    }

    #[test]
    fn test_nucleus_selected_note_panel_preview_never_collapses_under_stacked_banners() {
        use gpui::{Render, ScrollHandle, TestAppContext};

        struct InspectorHarness {
            inspector_scroll: ScrollHandle,
            preview_scroll: ScrollHandle,
            panel_height: f32,
        }

        impl Render for InspectorHarness {
            fn render(
                &mut self,
                _window: &mut gpui::Window,
                _cx: &mut gpui::Context<Self>,
            ) -> impl IntoElement {
                let header = h_flex().w_full().h(px(24.0)).child("orphan-dead-note");
                let banners = v_flex()
                    .w_full()
                    .flex_shrink_0()
                    .gap_2()
                    .child(div().h(px(18.0)).child("Note Title"))
                    .child(div().h(px(16.0)).child("Incoming: 0 · Outgoing: 2"))
                    .child(div().h(px(48.0)).child("Orphan Note Banner"))
                    .child(div().h(px(56.0)).child("Dead Links Banner"));

                let panel = nucleus_selected_note_panel_layout(
                    &self.inspector_scroll,
                    &self.preview_scroll,
                    header,
                    banners,
                    "nucleus-preview-orphan-dead-note",
                    "Line 1\nLine 2\nLine 3\nLine 4\nLine 5\nLine 6\nLine 7\nLine 8".to_string(),
                );

                div()
                    .w(px(360.0))
                    .h(px(self.panel_height))
                    .overflow_hidden()
                    .child(panel)
            }
        }

        let mut cx = TestAppContext::single();
        cx.update(gpui_component::init);

        // Worst-case squeezed height: persistent vertical split min_h (100px) at narrow 360px rail width.
        let insp_min = ScrollHandle::new();
        let prev_min = ScrollHandle::new();
        let insp_min_check = insp_min.clone();
        let prev_min_check = prev_min.clone();
        let (_v1, vcx1) = cx.add_window_view(|_, _| InspectorHarness {
            inspector_scroll: insp_min,
            preview_scroll: prev_min,
            panel_height: 100.0,
        });
        vcx1.refresh().expect("refresh squeezed inspector");

        let prev_bounds = prev_min_check.bounds();
        // Outer preview container enforces `min_h(NUCLEUS_PREVIEW_MIN_HEIGHT)` with 1px top+bottom border (2px inset).
        let min_inner_h = px(NUCLEUS_PREVIEW_MIN_HEIGHT - 2.0);
        assert!(
            prev_bounds.size.height >= min_inner_h,
            "preview must never collapse below min height even under stacked banners! bounds={prev_bounds:?}"
        );
        assert!(
            prev_bounds.size.width <= px(360.0),
            "preview must not overflow 360px narrow rail! bounds={prev_bounds:?}"
        );
        assert!(
            insp_min_check.max_offset().y > px(0.0),
            "outer inspector body must scroll when stacked banners exceed 100px panel height"
        );

        // Standard resizable height (260px): preview stays visible and contained.
        let insp_std = ScrollHandle::new();
        let prev_std = ScrollHandle::new();
        let prev_std_check = prev_std.clone();
        let (_v2, vcx2) = cx.add_window_view(|_, _| InspectorHarness {
            inspector_scroll: insp_std,
            preview_scroll: prev_std,
            panel_height: 260.0,
        });
        vcx2.refresh().expect("refresh standard inspector");
        let std_bounds = prev_std_check.bounds();
        assert!(
            std_bounds.size.height >= min_inner_h,
            "standard inspector preview height unexpectedly small: {std_bounds:?}"
        );
    }

    #[test]
    fn nucleus_note_path_resolution_normalizes_and_rejects_traversal() {
        assert_eq!(
            nucleus_note_repo_rel_path("notes/example.md").as_deref(),
            Some(".hadron/nucleus/notes/example.md")
        );
        assert_eq!(
            nucleus_note_repo_rel_path(".hadron/nucleus/notes/example.md").as_deref(),
            Some(".hadron/nucleus/notes/example.md")
        );
        assert_eq!(
            nucleus_note_repo_rel_path("./notes\\sub\\note.md").as_deref(),
            Some(".hadron/nucleus/notes/sub/note.md")
        );
        assert_eq!(nucleus_note_repo_rel_path(""), None);
        assert_eq!(nucleus_note_repo_rel_path("../secret.md"), None);
        assert_eq!(nucleus_note_repo_rel_path("notes/../../etc/passwd"), None);
        assert_eq!(nucleus_note_repo_rel_path("/etc/passwd"), None);

        let root = std::path::Path::new("/repo");
        assert_eq!(
            nucleus_note_open_target(root, "notes/example.md"),
            Some(std::path::PathBuf::from("/repo/.hadron/nucleus/notes/example.md"))
        );
        assert_eq!(nucleus_note_open_target(root, "../escape.md"), None);
    }

    #[test]
    fn test_filter_nucleus_nodes_with_query_matches_fields_and_intersects_mode() {
        let tmp = tempfile::tempdir().unwrap();
        let nucleus_dir = tmp.path().join(".hadron/nucleus");
        let notes_dir = nucleus_dir.join("notes");
        std::fs::create_dir_all(&notes_dir).unwrap();
        std::fs::write(
            nucleus_dir.join("index.md"),
            "- [alpha-guard](notes/alpha-guard.md) — Alpha\n- [beta-theme](notes/beta-theme.md) — Beta\n",
        )
        .unwrap();
        std::fs::write(
            notes_dir.join("alpha-guard.md"),
            "---\nname: alpha-guard\ndescription: Alpha Guard Title\n---\nPrevents Lavapipe regressions.\n",
        )
        .unwrap();
        std::fs::write(
            notes_dir.join("beta-theme.md"),
            "---\nname: beta-theme\ndescription: Beta Theme Title\n---\nLinks to [[missing-target]].\n",
        )
        .unwrap();
        std::fs::write(
            notes_dir.join("gamma-orphan.md"),
            "---\nname: gamma-orphan\ndescription: Gamma Orphan Title\n---\nContains secret needle in body.\n",
        )
        .unwrap();

        let cached = CachedNucleusGraph::build(tmp.path());

        // Blank/whitespace query returns all for the mode
        assert_eq!(filter_nucleus_nodes_with_query(&cached, None, "   ").len(), 3);
        // Slug match (case-insensitive)
        assert_eq!(
            filter_nucleus_nodes_with_query(&cached, None, "ALPHA"),
            HashSet::from(["alpha-guard".to_string()])
        );
        // Title match
        assert_eq!(
            filter_nucleus_nodes_with_query(&cached, None, "Theme Title"),
            HashSet::from(["beta-theme".to_string()])
        );
        // Path match
        assert_eq!(
            filter_nucleus_nodes_with_query(&cached, None, "notes/beta-theme.md"),
            HashSet::from(["beta-theme".to_string()])
        );
        // Body match (in-memory note_bodies)
        assert_eq!(
            filter_nucleus_nodes_with_query(&cached, None, "Lavapipe"),
            HashSet::from(["alpha-guard".to_string()])
        );
        assert_eq!(
            filter_nucleus_nodes_with_query(&cached, None, "needle in body"),
            HashSet::from(["gamma-orphan".to_string()])
        );
        // Intersection with pill mode
        assert!(filter_nucleus_nodes_with_query(&cached, Some("orphans"), "Lavapipe").is_empty());
        assert_eq!(
            filter_nucleus_nodes_with_query(&cached, Some("orphans"), "needle"),
            HashSet::from(["gamma-orphan".to_string()])
        );
        assert_eq!(
            filter_nucleus_nodes_with_query(&cached, Some("dead_links"), "beta"),
            HashSet::from(["beta-theme".to_string()])
        );
    }

    #[test]
    fn nucleus_graph_persistent_v_split_preserves_heights_and_scrolls() {
        use super::visualizer::{
            clamp_visualizer_split_height, visualizer_v_split_layout, VisualizerSplitSlot,
            VisualizerVSplitPane, NUCLEUS_DOCK_DEFAULT_HEIGHT, NUCLEUS_PREVIEW_DEFAULT_HEIGHT,
        };
        use gpui::{Render, ScrollHandle, TestAppContext};

        struct NucleusSplitHarness {
            dock_scroll: ScrollHandle,
            preview_scroll: ScrollHandle,
            inspector_scroll: ScrollHandle,
        }

        impl Render for NucleusSplitHarness {
            fn render(
                &mut self,
                _window: &mut gpui::Window,
                _cx: &mut gpui::Context<Self>,
            ) -> impl IntoElement {
                let dock = div()
                    .relative()
                    .size_full()
                    .min_h_0()
                    .overflow_hidden()
                    .child(
                        v_flex()
                            .id("nucleus-notes-dock-scroll")
                            .size_full()
                            .overflow_y_scroll()
                            .track_scroll(&self.dock_scroll)
                            .children((0usize..24).map(|i| div().h(px(20.0)).child(format!("note-{i}")))),
                    )
                    .vertical_scrollbar(&self.dock_scroll)
                    .into_any_element();

                let panel = nucleus_selected_note_panel_layout(
                    &self.inspector_scroll,
                    &self.preview_scroll,
                    div().h(px(20.0)).child("note-slug"),
                    div().h(px(16.0)).child("metadata"),
                    "nucleus-preview-split-test",
                    (0usize..20).map(|i| format!("Line {i}")).collect::<Vec<_>>().join("\n"),
                )
                .into_any_element();

                let static_splitter = || {
                    div()
                        .flex_none()
                        .w_full()
                        .h(px(5.0))
                        .into_any_element()
                };

                let layout = visualizer_v_split_layout(
                    "nucleus-graph-v-split",
                    None,
                    160.0,
                    div().id("nucleus-canvas-test").size_full().into_any_element(),
                    vec![
                        VisualizerVSplitPane {
                            height: clamp_visualizer_split_height(
                                VisualizerSplitSlot::NucleusDock,
                                NUCLEUS_DOCK_DEFAULT_HEIGHT,
                            ),
                            element: dock,
                            splitter: Some(static_splitter()),
                        },
                        VisualizerVSplitPane {
                            height: clamp_visualizer_split_height(
                                VisualizerSplitSlot::NucleusPreview,
                                NUCLEUS_PREVIEW_DEFAULT_HEIGHT,
                            ),
                            element: panel,
                            splitter: Some(static_splitter()),
                        },
                    ],
                );

                div().w(px(360.0)).h(px(640.0)).overflow_hidden().child(layout)
            }
        }

        let mut cx = TestAppContext::single();
        cx.update(gpui_component::init);

        let dock_scroll = ScrollHandle::new();
        let preview_scroll = ScrollHandle::new();
        let inspector_scroll = ScrollHandle::new();
        let dock_check = dock_scroll.clone();
        let prev_check = preview_scroll.clone();

        let (_view, vcx) = cx.add_window_view(|_, _| NucleusSplitHarness {
            dock_scroll,
            preview_scroll,
            inspector_scroll,
        });
        vcx.refresh().expect("refresh nucleus split harness");

        let dock_bounds = dock_check.bounds();
        let prev_bounds = prev_check.bounds();
        assert!(
            (f32::from(dock_bounds.size.height) - NUCLEUS_DOCK_DEFAULT_HEIGHT).abs() <= 2.0,
            "nucleus dock should match persistent default height: {dock_bounds:?}"
        );
        assert!(
            dock_check.max_offset().y > px(0.0),
            "nucleus dock should scroll cleanly inside persistent vertical split"
        );
        assert!(
            prev_bounds.size.height >= px(NUCLEUS_PREVIEW_MIN_HEIGHT - 2.0),
            "nucleus preview must stay above min height inside persistent vertical split: {prev_bounds:?}"
        );
    }

    #[test]
    fn nucleus_canvas_viewport_renders_non_zero_bounds_inside_v_split() {
        use super::visualizer::{
            clamp_visualizer_split_height, visualizer_v_split_layout, VisualizerSplitSlot,
            VisualizerVSplitPane, NUCLEUS_DOCK_DEFAULT_HEIGHT,
        };
        use gpui::{Render, TestAppContext};
        use std::cell::Cell;
        use std::rc::Rc;

        struct NucleusCanvasBoundsHarness {
            painted_size: Rc<Cell<(f32, f32)>>,
        }

        impl Render for NucleusCanvasBoundsHarness {
            fn render(
                &mut self,
                _window: &mut gpui::Window,
                _cx: &mut gpui::Context<Self>,
            ) -> impl IntoElement {
                let painted = self.painted_size.clone();
                let canvas_elem = canvas(
                    move |bounds, _, _| bounds,
                    move |bounds, _, _, _| {
                        painted.set((f32::from(bounds.size.width), f32::from(bounds.size.height)));
                    },
                )
                .size_full();

                let canvas_container = div()
                    .id("nucleus-graph-canvas-viewport")
                    .relative()
                    .size_full()
                    .min_h_0()
                    .overflow_hidden()
                    .child(canvas_elem)
                    .child(div().absolute().top_2().right_3().child("HUD"));

                let layout = visualizer_v_split_layout(
                    "nucleus-graph-v-split-bounds-test",
                    None,
                    160.0,
                    canvas_container.into_any_element(),
                    vec![VisualizerVSplitPane {
                        height: clamp_visualizer_split_height(
                            VisualizerSplitSlot::NucleusDock,
                            NUCLEUS_DOCK_DEFAULT_HEIGHT,
                        ),
                        element: div().size_full().into_any_element(),
                        splitter: Some(div().flex_none().w_full().h(px(5.0)).into_any_element()),
                    }],
                );

                div().w(px(420.0)).h(px(640.0)).overflow_hidden().child(layout)
            }
        }

        let mut cx = TestAppContext::single();
        cx.update(gpui_component::init);

        let painted_size = Rc::new(Cell::new((0.0_f32, 0.0_f32)));
        let probe = painted_size.clone();
        let (_view, vcx) = cx.add_window_view(|_, _| NucleusCanvasBoundsHarness { painted_size });
        vcx.refresh().expect("refresh nucleus canvas bounds harness");

        let (w, h) = probe.get();
        assert!(w >= 400.0, "nucleus canvas width collapsed: {w}x{h}");
        assert!(h >= 160.0, "nucleus canvas height collapsed to 0px: {w}x{h}");
    }

    #[test]
    fn project_nucleus_point_keeps_cursor_anchored_and_avoids_high_zoom_inversion() {
        let vp_center = (300.0_f32, 220.0_f32);
        let camera_dist = 600.0_f32;
        let base_radius = 200.0_f32;
        let rot = Rotation3D::new(NUCLEUS_DEFAULT_YAW, NUCLEUS_DEFAULT_PITCH);

        // Pick a front-hemisphere point off-center.
        let p_rot = rot.transform(Point3D::from_spherical(base_radius, 0.35, 0.55));
        let mut zoom = 1.0_f32;
        let mut pan = (24.0_f32, -18.0_f32);
        let (anchor_x, anchor_y, _, _) =
            project_nucleus_point(p_rot, vp_center.0, vp_center.1, pan, zoom, camera_dist);

        // Apply three consecutive cursor-anchored zoom steps right over the projected point.
        for delta in [0.35_f32, 0.5, -0.25] {
            let (nz, np) =
                apply_nucleus_zoom_at_cursor(zoom, pan, delta, (anchor_x, anchor_y), vp_center);
            zoom = nz;
            pan = np;
            let (sx, sy, _, _) =
                project_nucleus_point(p_rot, vp_center.0, vp_center.1, pan, zoom, camera_dist);
            assert!(
                (sx - anchor_x).abs() < 1e-3 && (sy - anchor_y).abs() < 1e-3,
                "cursor-anchored zoom drifted at zoom={zoom}: got ({sx}, {sy}) vs anchor ({anchor_x}, {anchor_y})"
            );
        }

        // High zoom (12x and 24x) must scale monotonically away from center without Z-inversion.
        let front = Point3D { x: 80.0, y: 40.0, z: 180.0 };
        let (x1, y1, z1, s1) =
            project_nucleus_point(front, vp_center.0, vp_center.1, (0.0, 0.0), 1.0, camera_dist);
        let (x12, y12, z12, s12) =
            project_nucleus_point(front, vp_center.0, vp_center.1, (0.0, 0.0), 12.0, camera_dist);
        let (x24, y24, z24, s24) =
            project_nucleus_point(front, vp_center.0, vp_center.1, (0.0, 0.0), 24.0, camera_dist);

        assert_eq!(z1, z12);
        assert_eq!(z12, z24);
        assert_eq!(s1, s12);
        assert_eq!(s12, s24);
        assert!(x24 > x12 && x12 > x1 && x1 > vp_center.0);
        assert!(y24 < y12 && y12 < y1 && y1 < vp_center.1);
    }

    #[test]
    fn nucleus_drag_mode_resolution_and_deltas() {
        assert_eq!(
            resolve_nucleus_drag_action(MouseButton::Left, false, NucleusDragMode::Orbit),
            Some(NucleusDragMode::Orbit)
        );
        assert_eq!(
            resolve_nucleus_drag_action(MouseButton::Left, true, NucleusDragMode::Orbit),
            Some(NucleusDragMode::Pan)
        );
        assert_eq!(
            resolve_nucleus_drag_action(MouseButton::Left, false, NucleusDragMode::Pan),
            Some(NucleusDragMode::Pan)
        );
        assert_eq!(
            resolve_nucleus_drag_action(MouseButton::Right, false, NucleusDragMode::Orbit),
            Some(NucleusDragMode::Pan)
        );
        assert_eq!(
            resolve_nucleus_drag_action(MouseButton::Middle, false, NucleusDragMode::Orbit),
            Some(NucleusDragMode::Pan)
        );

        let (yaw, pitch, pan) =
            apply_nucleus_drag_delta(NucleusDragMode::Orbit, 100.0, 500.0, 0.0, 0.0, (10.0, -5.0));
        assert!((yaw - 0.6).abs() < 1e-5);
        assert!((pitch - 1.40).abs() < 1e-5);
        assert_eq!(pan, (10.0, -5.0));

        let (yaw2, pitch2, pan2) =
            apply_nucleus_drag_delta(NucleusDragMode::Pan, 32.0, -14.0, yaw, pitch, pan);
        assert_eq!(yaw2, yaw);
        assert_eq!(pitch2, pitch);
        assert_eq!(pan2, (42.0, -19.0));
    }

    #[test]
    fn nucleus_canvas_controls_stop_mouse_up_bubbling_to_canvas_selection_clear() {
        let src = include_str!("nucleus_graph.rs");
        let prod = src.split("#[cfg(test)]\nmod tests").next().unwrap_or(src);
        let controls_idx = prod
            .find(".id(\"nucleus-canvas-controls\")")
            .expect("#nucleus-canvas-controls must exist");
        let controls_window = &prod[controls_idx..prod.len().min(controls_idx + 1800)];
        assert!(
            controls_window.contains(".on_mouse_up(")
                && controls_window.contains("cx.stop_propagation()"),
            "#nucleus-canvas-controls must stop MouseUpEvent propagation so toolbar clicks do not bubble to canvas deselect"
        );
        assert!(
            prod.contains("let had_canvas_mouse_down = this.nucleus_graph_last_mouse.is_some();")
                && prod.contains("if had_canvas_mouse_down && !this.nucleus_graph_drag_moved"),
            "canvas_container on_mouse_up must ignore MouseUpEvents that did not originate on the canvas"
        );
    }
}
