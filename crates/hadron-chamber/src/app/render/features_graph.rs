//! Interactive `Visualizer > Features` Preview UI.
//!
//! Displays the workspace feature architecture parsed off-thread from
//! `.hadron/nucleus/features.md` (`CachedFeatureGraph`), with:
//! - Compact persistent top search/filter/chips dock (`VisualizerSplitSlot::FeaturesDock`)
//! - Zoom/pan/click-to-select feature architecture canvas (`canvas(...).size_full()`)
//!   connected by shared-crate / shared-file Bezier coupling curves and live
//!   working-tree git blast-radius highlights (`matching_modified_features`)
//! - Persistent bottom Feature Inspector (`VisualizerSplitSlot::FeaturesInspector`)
//!   with status badge, description, coupled-feature jump chips, matched component
//!   logic details, and traversal-safe entrypoint `Open` / `Copy Path` actions.
//!
//! Strictly `UI Is Display Only`: performs zero disk I/O or subprocesses on the
//! render thread.

use super::visualizer::{SwarmCanvasPalette, VisualizerSplitSlot};
use super::*;
use crate::workspace_io::{
    CachedFeatureGraph, FeatureEdge, FeatureNode, matching_modified_features,
};
use gpui::{Hsla, MouseButton, PathBuilder, ScrollDelta, SharedString, canvas, point};
use gpui_component::tooltip::Tooltip;
use std::collections::{HashMap, HashSet};
use std::path::{Component, Path, PathBuf};

pub(crate) const FEATURES_ZOOM_MIN: f32 = 0.6;
pub(crate) const FEATURES_ZOOM_MAX: f32 = 2.2;
const FEATURE_CARD_HEIGHT: f32 = 58.0;
pub(crate) const OVERSIZED_FEATURE_ROW_DISPLAY_LIMIT: usize = 3;
const OVERSIZED_FEATURE_ROW_LABEL_MAX_CHARS: usize = 64;
const OVERSIZED_FEATURE_ROW_TOOLTIP_LIMIT: usize = 10;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct OversizedFeatureRowsBannerSummary {
    pub count: usize,
    pub badge_label: String,
    pub headline: String,
    pub detail: String,
    pub tooltip: String,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct OversizedFeatureRowsBannerStyle {
    pub bg: gpui::Rgba,
    pub border: gpui::Rgba,
    pub badge_bg: gpui::Rgba,
    pub accent: gpui::Rgba,
    pub body: gpui::Rgba,
}

impl OversizedFeatureRowsBannerStyle {
    pub(crate) fn for_theme() -> Self {
        let is_dark = theme::is_dark();
        let warn = theme::warning();
        Self {
            bg: warn.opacity(if is_dark { 0.14 } else { 0.12 }),
            border: warn.opacity(if is_dark { 0.42 } else { 0.48 }),
            badge_bg: warn.opacity(if is_dark { 0.18 } else { 0.16 }),
            accent: warn,
            body: theme::text_secondary(),
        }
    }
}

fn truncate_oversized_row_label(raw: &str, max_chars: usize) -> String {
    let trimmed = raw.trim();
    if trimmed.chars().count() <= max_chars {
        return trimmed.to_string();
    }
    let keep = max_chars.saturating_sub(1);
    let prefix: String = trimmed.chars().take(keep).collect();
    format!("{prefix}…")
}

/// Pure display formatter for `RepoHealthReport.nucleus_oversized_feature_rows`.
///
/// Returns `None` when zero rows exceed `FEATURE_ROW_MAX_CHARS` so healthy repos stay clutter-free.
pub(crate) fn format_oversized_feature_rows_banner(
    rows: &[String],
) -> Option<OversizedFeatureRowsBannerSummary> {
    let count = rows.len();
    if count == 0 {
        return None;
    }
    let noun = if count == 1 { "row" } else { "rows" };
    let badge_noun = if count == 1 { "Row" } else { "Rows" };
    let max_chars = hadron_gatekeeper::nucleus_linter::FEATURE_ROW_MAX_CHARS;
    let badge_label = format!("{count} Oversized {badge_noun}");
    let headline = format!("{count} oversized feature {noun} (> {max_chars} chars)");

    let shown: Vec<String> = rows
        .iter()
        .take(OVERSIZED_FEATURE_ROW_DISPLAY_LIMIT)
        .map(|row| truncate_oversized_row_label(row, OVERSIZED_FEATURE_ROW_LABEL_MAX_CHARS))
        .collect();
    let remaining = count.saturating_sub(shown.len());
    let mut detail = shown.join(", ");
    if remaining > 0 {
        detail.push_str(&format!("; +{remaining} more"));
    }

    let mut tooltip_lines: Vec<String> = Vec::with_capacity(
        rows.len().min(OVERSIZED_FEATURE_ROW_TOOLTIP_LIMIT) + 2,
    );
    tooltip_lines.push(format!(
        "Keep .hadron/nucleus/features.md rows <= {max_chars} chars (Standard Model Rule 9):"
    ));
    for row in rows.iter().take(OVERSIZED_FEATURE_ROW_TOOLTIP_LIMIT) {
        tooltip_lines.push(format!(
            "• {}",
            truncate_oversized_row_label(row, OVERSIZED_FEATURE_ROW_LABEL_MAX_CHARS)
        ));
    }
    if count > OVERSIZED_FEATURE_ROW_TOOLTIP_LIMIT {
        tooltip_lines.push(format!(
            "… +{} more",
            count - OVERSIZED_FEATURE_ROW_TOOLTIP_LIMIT
        ));
    }
    let tooltip = tooltip_lines.join("\n");

    Some(OversizedFeatureRowsBannerSummary {
        count,
        badge_label,
        headline,
        detail,
        tooltip,
    })
}

fn render_oversized_feature_rows_banner(
    summary: &OversizedFeatureRowsBannerSummary,
    style: OversizedFeatureRowsBannerStyle,
    open_target: Option<PathBuf>,
    cx: &mut Context<Chamber>,
) -> gpui::AnyElement {
    h_flex()
        .id("features-oversized-rows-banner")
        .w_full()
        .min_w_0()
        .overflow_hidden()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap_2()
        .px_4()
        .py_1p5()
        .border_b_1()
        .border_color(style.border)
        .bg(style.bg)
        .child(
            h_flex()
                .flex_1()
                .min_w_0()
                .items_center()
                .gap_2()
                .child(
                    Icon::new(IconName::TriangleAlert)
                        .xsmall()
                        .flex_shrink_0()
                        .text_color(style.accent),
                )
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap_0p5()
                        .child(
                            div()
                                .text_xs()
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .text_color(style.accent)
                                .child(summary.headline.clone()),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(style.body)
                                .child(summary.detail.clone()),
                        ),
                ),
        )
        .when_some(open_target, |row, target_path| {
            row.child(
                widgets::chip_button("features-oversized-open-btn")
                    .px_2()
                    .py_0p5()
                    .tooltip(|window, cx| {
                        Tooltip::new("Open .hadron/nucleus/features.md in editor")
                            .build(window, cx)
                    })
                    .child(Icon::new(IconName::File).xsmall())
                    .child("Open features.md")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.open_in_editor(&target_path, None, cx);
                    })),
            )
        })
        .into_any_element()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FeatureStatusTone {
    Active,
    Experimental,
    Deprecated,
    Neutral,
}

pub(crate) fn classify_feature_status_tone(status_kind: &str) -> FeatureStatusTone {
    let lower = status_kind.trim().to_ascii_lowercase();
    if lower.starts_with("active") || lower.starts_with("stable") || lower.starts_with("live") {
        FeatureStatusTone::Active
    } else if lower.starts_with("experimental")
        || lower.starts_with("wip")
        || lower.starts_with("beta")
        || lower.starts_with("preview")
    {
        FeatureStatusTone::Experimental
    } else if lower.starts_with("deprecated") || lower.starts_with("removed") {
        FeatureStatusTone::Deprecated
    } else {
        FeatureStatusTone::Neutral
    }
}

fn status_tone_color(tone: FeatureStatusTone) -> gpui::Rgba {
    match tone {
        FeatureStatusTone::Active => theme::success(),
        FeatureStatusTone::Experimental => theme::warning(),
        FeatureStatusTone::Deprecated => theme::error(),
        FeatureStatusTone::Neutral => theme::info(),
    }
}

pub(crate) fn feature_tier_label(tier: usize) -> &'static str {
    match tier {
        0 => "T0 · UI",
        1 => "T1 · Swarm",
        2 => "T2 · Exec",
        _ => "T3 · Core",
    }
}

pub(crate) fn clamp_features_zoom(raw: f32) -> f32 {
    if !raw.is_finite() {
        return 1.0;
    }
    raw.clamp(FEATURES_ZOOM_MIN, FEATURES_ZOOM_MAX)
}

pub(crate) fn clamp_features_pan(pan: (f32, f32)) -> (f32, f32) {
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

pub(crate) fn feature_node_card_width(inspector_width: f32) -> f32 {
    if inspector_width <= 0.0 {
        176.0
    } else {
        (inspector_width * 0.27).clamp(118.0, 184.0)
    }
}

/// Normalize feature graph coordinates into padded `[0.10..0.90] x [0.14..0.86]`
/// canvas coordinates before applying zoom/pan.
pub(crate) fn compute_feature_canvas_coords(
    graph: &CachedFeatureGraph,
) -> HashMap<String, (f32, f32)> {
    let mut out = HashMap::with_capacity(graph.nodes.len());
    if graph.nodes.is_empty() {
        return out;
    }

    let mut min_x = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut min_y = f32::INFINITY;
    let mut max_y = f32::NEG_INFINITY;

    for node in &graph.nodes {
        let (x, y) = graph.positions.get(&node.id).copied().unwrap_or((0.5, 0.5));
        min_x = min_x.min(x);
        max_x = max_x.max(x);
        min_y = min_y.min(y);
        max_y = max_y.max(y);
    }

    let span_x = max_x - min_x;
    let span_y = max_y - min_y;

    for node in &graph.nodes {
        let (x, y) = graph.positions.get(&node.id).copied().unwrap_or((0.5, 0.5));
        let u = if span_x <= f32::EPSILON {
            0.5
        } else {
            (0.10 + ((x - min_x) / span_x) * 0.80).clamp(0.10, 0.90)
        };
        let v = if span_y <= f32::EPSILON {
            0.5
        } else {
            (0.15 + ((y - min_y) / span_y) * 0.70).clamp(0.15, 0.85)
        };
        out.insert(node.id.clone(), (u, v));
    }

    out
}

/// Transform normalized `(u, v)` coordinates through current `zoom` and `pan`
/// around the canvas center `(0.5, 0.5)`.
pub(crate) fn transform_feature_uv(u: f32, v: f32, zoom: f32, pan: (f32, f32)) -> (f32, f32) {
    let z = clamp_features_zoom(zoom);
    let (px_off, py_off) = clamp_features_pan(pan);
    (0.5 + (u - 0.5) * z + px_off, 0.5 + (v - 0.5) * z + py_off)
}

/// Filter features by case-insensitive query across title, description, status,
/// owning crates, modules, and entrypoints, plus optional live git blast-radius filter.
pub(crate) fn filter_feature_nodes<'a>(
    nodes: &'a [FeatureNode],
    query: &str,
    only_modified: bool,
    modified_ids: &HashSet<String>,
) -> Vec<&'a FeatureNode> {
    let needle = query.trim().to_ascii_lowercase();
    nodes
        .iter()
        .filter(|node| {
            let matches_mod = !only_modified || modified_ids.contains(&node.id);
            if !matches_mod {
                return false;
            }
            if needle.is_empty() {
                return true;
            }
            node.title.to_ascii_lowercase().contains(&needle)
                || node.description.to_ascii_lowercase().contains(&needle)
                || node.status.to_ascii_lowercase().contains(&needle)
                || node
                    .crates
                    .iter()
                    .any(|c| c.to_ascii_lowercase().contains(&needle))
                || node
                    .modules
                    .iter()
                    .any(|m| m.to_ascii_lowercase().contains(&needle))
                || node
                    .entrypoints
                    .iter()
                    .any(|ep| ep.to_ascii_lowercase().contains(&needle))
        })
        .collect()
}

/// Related/coupled feature summary for the inspector jump-chips list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CoupledFeatureLink {
    pub target_id: String,
    pub weight: usize,
    pub shared_crates: Vec<String>,
    pub shared_files: Vec<String>,
}

/// Return coupled features connected to `feature_id`, ordered by descending
/// coupling weight then target ID.
pub(crate) fn related_features(
    edges: &[FeatureEdge],
    feature_id: &str,
) -> Vec<CoupledFeatureLink> {
    let mut links: Vec<CoupledFeatureLink> = edges
        .iter()
        .filter_map(|edge| {
            if edge.source_id == feature_id {
                Some(CoupledFeatureLink {
                    target_id: edge.target_id.clone(),
                    weight: edge.weight,
                    shared_crates: edge.shared_crates.clone(),
                    shared_files: edge.shared_files.clone(),
                })
            } else if edge.target_id == feature_id {
                Some(CoupledFeatureLink {
                    target_id: edge.source_id.clone(),
                    weight: edge.weight,
                    shared_crates: edge.shared_crates.clone(),
                    shared_files: edge.shared_files.clone(),
                })
            } else {
                None
            }
        })
        .collect();
    links.sort_by(|a, b| {
        b.weight
            .cmp(&a.weight)
            .then_with(|| a.target_id.cmp(&b.target_id))
    });
    links
}

/// Traversal-safe validation of a feature entrypoint path relative to `repo_root`.
///
/// Strictly pure (zero disk I/O — safe on GPUI render thread): rejects empty paths,
/// NUL bytes, wildcards/braces, absolute/rooted/Windows-drive paths, and `..` parent
/// traversal components. Returns `(normalized_rel, joined_path)`.
pub(crate) fn validate_feature_entrypoint_path(
    repo_root: &Path,
    raw: &str,
) -> Option<(String, PathBuf)> {
    let trimmed = raw
        .trim()
        .trim_matches('`')
        .trim_matches('"')
        .trim_matches('\'')
        .replace('\\', "/");
    let stripped = trimmed.trim_start_matches("./");
    if stripped.is_empty()
        || stripped.contains('\0')
        || stripped.contains('*')
        || stripped.contains('?')
        || stripped.contains('{')
        || stripped.contains('}')
        || stripped.starts_with('/')
        || stripped.starts_with("//")
    {
        return None;
    }

    // Reject Windows drive-letter prefixes (e.g. `C:/...` or `C:...`).
    let bytes = stripped.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return None;
    }

    let mut clean_parts: Vec<&str> = Vec::new();
    for comp in Path::new(stripped).components() {
        match comp {
            Component::Normal(part) => {
                let s = part.to_str()?;
                if !s.is_empty() {
                    clean_parts.push(s);
                }
            }
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    if clean_parts.is_empty() {
        return None;
    }

    let trailing_slash = stripped.ends_with('/');
    let mut rel = clean_parts.join("/");
    let joined = repo_root.join(&rel);
    if trailing_slash {
        rel.push('/');
    }
    Some((rel, joined))
}

/// Whether a validated entrypoint looks like an editable file rather than a directory spec.
pub(crate) fn entrypoint_is_openable_file(rel: &str) -> bool {
    !rel.is_empty() && !rel.ends_with('/')
}

pub(crate) fn feature_tooltip_text(
    node: &FeatureNode,
    coupled_count: usize,
    is_modified: bool,
) -> String {
    let crates_part = if node.crates.len() == 1 {
        "1 crate".to_string()
    } else {
        format!("{} crates", node.crates.len())
    };
    let links_part = if coupled_count == 1 {
        "1 link".to_string()
    } else {
        format!("{coupled_count} links")
    };
    let mod_suffix = if is_modified {
        " · Impacted by working changes"
    } else {
        ""
    };
    format!(
        "{} · {} · {crates_part} · {links_part}{mod_suffix}",
        node.title, node.status_kind
    )
}

impl super::Chamber {
    /// Collect live modified repo-relative file paths strictly from in-memory
    /// Chamber state (`working_diff` + `git_statuses`), never touching disk or git.
    fn in_memory_modified_files(&self) -> Vec<String> {
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        if let Some(diffs) = self.working_diff.as_ref() {
            for fd in diffs {
                if seen.insert(fd.path.clone()) {
                    out.push(fd.path.clone());
                }
            }
        }
        for path in self.git_statuses.keys() {
            if seen.insert(path.clone()) {
                out.push(path.clone());
            }
        }
        out
    }

    pub(super) fn features_graph_view(&self, cx: &mut Context<Self>) -> impl IntoElement {
        if self.cached_feature_graph.borrow().is_none() {
            self.warm_visualizer_graphs(cx);
        }

        let cache_ref = self.cached_feature_graph.borrow();
        let mode_switcher = self.visualizer_mode_switcher_header(cx);
        let is_loading = self.cached_feature_graph_loading.get();
        let oversized_rows = self
            .repo_health_report
            .as_ref()
            .map(|r| r.nucleus_oversized_feature_rows.as_slice())
            .unwrap_or(&[]);
        let oversized_summary = format_oversized_feature_rows_banner(oversized_rows);
        let banner_style = OversizedFeatureRowsBannerStyle::for_theme();
        let features_open_target = validate_feature_entrypoint_path(
            crate::vcs::repo_root_of(&self.path),
            ".hadron/nucleus/features.md",
        )
        .map(|(_, full)| full);

        let Some(cached) = cache_ref.as_ref() else {
            return v_flex()
                .id("features-graph-container")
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
                            "Indexing Feature Architecture",
                            "Reading .hadron/nucleus/features.md and computing crate coupling topology…",
                        )),
                )
                .into_any_element();
        };

        let modified_files = self.in_memory_modified_files();
        let modified_ids = matching_modified_features(cached, &modified_files);
        let zoom = clamp_features_zoom(self.visualizer_features_zoom);
        let pan = clamp_features_pan(self.visualizer_features_pan);
        let is_view_transformed =
            (zoom - 1.0).abs() > 0.01 || pan.0.abs() > 0.005 || pan.1.abs() > 0.005;

        let hud_stats = h_flex()
            .flex_wrap()
            .min_w_0()
            .max_w_full()
            .gap_2()
            .items_center()
            .when(is_loading, |row| {
                row.child(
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
                    .id("features-stat-count")
                    .px_2p5()
                    .py_1()
                    .rounded_full()
                    .bg(theme::bg_elevated())
                    .border_1()
                    .border_color(theme::hairline_border())
                    .text_xs()
                    .text_color(theme::accent())
                    .tooltip(|window, cx| {
                        Tooltip::new("Features documented in .hadron/nucleus/features.md")
                            .build(window, cx)
                    })
                    .child(format!("{} Features", cached.nodes.len())),
            )
            .child(
                div()
                    .id("features-stat-links")
                    .px_2p5()
                    .py_1()
                    .rounded_full()
                    .bg(theme::bg_elevated())
                    .border_1()
                    .border_color(theme::hairline_border())
                    .text_xs()
                    .text_color(theme::text_secondary())
                    .tooltip(|window, cx| {
                        Tooltip::new("Cross-feature links via shared workspace crates or entrypoints")
                            .build(window, cx)
                    })
                    .child(format!("{} Links", cached.edges.len())),
            )
            .when(!modified_ids.is_empty(), |row| {
                row.child(
                    div()
                        .id("features-stat-modified")
                        .px_2p5()
                        .py_1()
                        .rounded_full()
                        .bg(theme::warning().opacity(0.18))
                        .border_1()
                        .border_color(theme::warning().opacity(0.4))
                        .text_xs()
                        .text_color(theme::warning())
                        .tooltip(|window, cx| {
                            Tooltip::new("Features whose entrypoints overlap current working-tree changes")
                                .build(window, cx)
                        })
                        .child(format!("{} Impacted", modified_ids.len())),
                )
            })
            .when_some(oversized_summary.as_ref(), |row, summary| {
                let tip = summary.tooltip.clone();
                row.child(
                    div()
                        .id("features-stat-oversized")
                        .px_2p5()
                        .py_1()
                        .rounded_full()
                        .bg(banner_style.badge_bg)
                        .border_1()
                        .border_color(banner_style.border)
                        .text_xs()
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(banner_style.accent)
                        .tooltip(move |window, cx| {
                            Tooltip::new(SharedString::from(tip.clone())).build(window, cx)
                        })
                        .child(summary.badge_label.clone()),
                )
            })
            .when(is_view_transformed, |row| {
                row.child(
                    widgets::chip_button("features-reset-view-btn")
                        .tooltip(|window, cx| {
                            Tooltip::new("Reset feature graph zoom and pan").build(window, cx)
                        })
                        .child("Reset View")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.visualizer_features_zoom = 1.0;
                            this.visualizer_features_pan = (0.0, 0.0);
                            this.visualizer_features_last_mouse = None;
                            this.visualizer_features_drag_moved = false;
                            cx.notify();
                        })),
                )
            })
            .child(
                widgets::chip_button("features-refresh-btn")
                    .tooltip(|window, cx| {
                        Tooltip::new("Reload .hadron/nucleus/features.md").build(window, cx)
                    })
                    .child(Icon::new(IconName::Redo).xsmall())
                    .child("Refresh")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.refresh_feature_graph(cx);
                    })),
            );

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

        if cached.nodes.is_empty() {
            let detail = if cached.source_present {
                "No feature table rows were parsed from .hadron/nucleus/features.md. Add a `| Feature | Description | Status | Entrypoint Files |` table to preview architecture."
            } else {
                "This workspace has no .hadron/nucleus/features.md yet. Create one with a Feature Map table to visualize features, crate coupling, and git blast radius."
            };
            return v_flex()
                .id("features-graph-container")
                .size_full()
                .bg(theme::canvas_base())
                .child(header)
                .when_some(oversized_summary.as_ref(), |col, summary| {
                    col.child(render_oversized_feature_rows_banner(
                        summary,
                        banner_style,
                        features_open_target.clone(),
                        cx,
                    ))
                })
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .p_4()
                        .child(widgets::empty_state(
                            Some(IconName::Network),
                            "No Feature Map Found",
                            detail,
                        )),
                )
                .into_any_element();
        }

        let query = self.visualizer_features_query.as_str();
        let has_query = !query.trim().is_empty();
        let only_modified = self.visualizer_features_modified_only;
        let has_filter = has_query || only_modified;
        let visible_nodes = filter_feature_nodes(&cached.nodes, query, only_modified, &modified_ids);
        let visible_ids: HashSet<String> = visible_nodes.iter().map(|n| n.id.clone()).collect();
        let selected_id = self.visualizer_features_selected.clone();
        let hovered_id = self.visualizer_features_hovered.clone();
        let active_focus_id = hovered_id.as_deref().or(selected_id.as_deref());
        let palette = SwarmCanvasPalette::for_theme();
        let card_w = feature_node_card_width(self.prefs.inspector_width);

        // Precompute coupling count per node for badges & tooltips.
        let mut link_counts: HashMap<&str, usize> = HashMap::with_capacity(cached.nodes.len());
        for edge in &cached.edges {
            *link_counts.entry(edge.source_id.as_str()).or_insert(0) += 1;
            *link_counts.entry(edge.target_id.as_str()).or_insert(0) += 1;
        }

        // Filter bar (flush with top chips dock, matching Dependencies).
        let filter_bar = h_flex()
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
                            .child(
                                Input::new(&self.visualizer_features_filter_input)
                                    .xsmall()
                                    .w_full(),
                            ),
                    )
                    .when(has_query, |row| {
                        row.child(
                            widgets::chip_button("vis-features-filter-clear")
                                .px_1p5()
                                .py_0p5()
                                .tooltip(|window, cx| {
                                    Tooltip::new("Clear feature filter").build(window, cx)
                                })
                                .child(Icon::new(IconName::Close).xsmall())
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.visualizer_features_filter_input
                                        .update(cx, |s, cx| s.set_value("", window, cx));
                                    this.visualizer_features_query.clear();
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
                        widgets::filter_pill("vis-features-only-modified", only_modified)
                            .tooltip(|window, cx| {
                                Tooltip::new(
                                    "Show only features impacted by current working-tree changes",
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
                                this.visualizer_features_modified_only =
                                    !this.visualizer_features_modified_only;
                                cx.notify();
                            })),
                    )
                    .when(has_filter, |row| {
                        row.child(
                            div()
                                .text_xs()
                                .text_color(theme::text_muted())
                                .child(format!("{}/{}", visible_nodes.len(), cached.nodes.len())),
                        )
                    }),
            );

        // Top persistent scrollable feature chips dock (flush background).
        let dock_is_empty = visible_nodes.is_empty();
        let feature_chips_dock = div()
            .relative()
            .size_full()
            .min_h_0()
            .min_w_0()
            .overflow_hidden()
            .bg(theme::glass_card().opacity(0.35))
            .child(
                div()
                    .id("features-dock-scroll")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.features_dock_scroll)
                    .pr_2()
                    .child(
                        h_flex()
                            .id("features-dock")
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
                                        .child("No matching features."),
                                )
                            })
                            .children(visible_nodes.iter().map(|node| {
                                let is_sel = selected_id.as_deref() == Some(node.id.as_str());
                                let is_mod = modified_ids.contains(&node.id);
                                let tone = classify_feature_status_tone(&node.status_kind);
                                let dot_col = status_tone_color(tone);
                                let coupled_count =
                                    link_counts.get(node.id.as_str()).copied().unwrap_or(0);
                                let tip = feature_tooltip_text(node, coupled_count, is_mod);
                                let click_id = node.id.clone();

                                let chip_bg: Hsla = if is_sel {
                                    theme::accent_soft().into()
                                } else if is_mod {
                                    theme::warning().opacity(0.15).into()
                                } else {
                                    theme::bg_elevated().into()
                                };

                                h_flex()
                                    .id(SharedString::from(format!("feature-chip-{}", node.id)))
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
                                        Tooltip::new(SharedString::from(tip.clone()))
                                            .build(window, cx)
                                    })
                                    .child(div().size_1p5().rounded_full().bg(dot_col))
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(gpui::FontWeight::MEDIUM)
                                            .text_color(if is_sel {
                                                theme::text()
                                            } else {
                                                theme::text_secondary()
                                            })
                                            .child(node.title.clone()),
                                    )
                                    .when(is_mod, |chip| {
                                        chip.child(
                                            div()
                                                .px_1p5()
                                                .py_0p5()
                                                .rounded_sm()
                                                .bg(theme::warning().opacity(0.2))
                                                .text_xs()
                                                .text_color(theme::warning())
                                                .child("impacted"),
                                        )
                                    })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.visualizer_features_selected = Some(click_id.clone());
                                        cx.notify();
                                    }))
                            })),
                    ),
            )
            .vertical_scrollbar(&self.features_dock_scroll);

        // Compute normalized coordinates and transformed viewport positions.
        let base_coords = compute_feature_canvas_coords(cached);
        let transformed_coords: HashMap<String, (f32, f32)> = base_coords
            .iter()
            .map(|(id, &(u, v))| (id.clone(), transform_feature_uv(u, v, zoom, pan)))
            .collect();

        // Canvas Bezier coupling edges + bounds capture for smooth pan sensitivity.
        let edges_for_paint = cached.edges.clone();
        let coords_for_paint = transformed_coords.clone();
        let focus_id_for_paint = active_focus_id.map(str::to_string);
        let modified_for_paint = modified_ids.clone();
        let visible_for_paint = visible_ids.clone();
        let view_weak_bounds = cx.entity().downgrade();

        let canvas_elem = canvas(
            move |bounds, _window, cx| {
                let w = f32::from(bounds.size.width);
                let h = f32::from(bounds.size.height);
                if let Some(view) = view_weak_bounds.upgrade() {
                    view.read(cx).visualizer_features_canvas_size.set((w, h));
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

                for edge in &edges_for_paint {
                    let (Some(&(u1, v1)), Some(&(u2, v2))) = (
                        coords_for_paint.get(&edge.source_id),
                        coords_for_paint.get(&edge.target_id),
                    ) else {
                        continue;
                    };
                    let (sx1, sy1) = project_uv(u1, v1);
                    let (sx2, sy2) = project_uv(u2, v2);

                    let is_focused = focus_id_for_paint.as_deref() == Some(edge.source_id.as_str())
                        || focus_id_for_paint.as_deref() == Some(edge.target_id.as_str());
                    let is_mod_edge = modified_for_paint.contains(&edge.source_id)
                        || modified_for_paint.contains(&edge.target_id);
                    let edge_matches = !has_filter
                        || visible_for_paint.contains(&edge.source_id)
                        || visible_for_paint.contains(&edge.target_id);

                    let stroke_w = if is_focused {
                        2.5
                    } else {
                        (1.25 + (edge.weight.min(6) as f32) * 0.22).min(2.4)
                    };

                    let mut builder = PathBuilder::stroke(px(stroke_w));
                    builder.move_to(point(px(sx1), px(sy1)));
                    let mid_y = (sy1 + sy2) * 0.5;
                    let same_row = (sy1 - sy2).abs() < 18.0;
                    if same_row {
                        let arch = if sx2 >= sx1 { -26.0 } else { 26.0 };
                        let mid_x = (sx1 + sx2) * 0.5;
                        builder.cubic_bezier_to(
                            point(px(sx2), px(sy2)),
                            point(px(mid_x), px(sy1 + arch)),
                            point(px(mid_x), px(sy2 + arch)),
                        );
                    } else {
                        builder.cubic_bezier_to(
                            point(px(sx2), px(sy2)),
                            point(px(sx1), px(mid_y)),
                            point(px(sx2), px(mid_y)),
                        );
                    }

                    if let Ok(path) = builder.build() {
                        let base_col = if is_focused {
                            palette.dep_edge_selected
                        } else if is_mod_edge {
                            palette.dep_edge_modified
                        } else {
                            palette.dep_edge_neutral
                        };
                        let col = if !edge_matches {
                            base_col.opacity(0.14)
                        } else if focus_id_for_paint.is_some() && !is_focused {
                            base_col.opacity(0.24)
                        } else {
                            base_col
                        };
                        window.paint_path(path, col);
                    }
                }
            },
        )
        .size_full();

        // Positioned interactive feature node cards.
        let coupled_to_focus: HashSet<String> = match active_focus_id {
            Some(fid) => related_features(&cached.edges, fid)
                .into_iter()
                .map(|l| l.target_id)
                .collect(),
            None => HashSet::new(),
        };

        let node_cards = cached.nodes.iter().filter_map(|node| {
            let (u, v) = transformed_coords.get(&node.id).copied()?;
            // Cull cards far off-canvas when zoomed/panned.
            if !(-0.25..=1.25).contains(&u) || !(-0.25..=1.25).contains(&v) {
                return None;
            }
            let is_sel = selected_id.as_deref() == Some(node.id.as_str());
            let is_hov = hovered_id.as_deref() == Some(node.id.as_str());
            let is_coupled = coupled_to_focus.contains(&node.id);
            let is_mod = modified_ids.contains(&node.id);
            let is_match = !has_filter || visible_ids.contains(&node.id);
            let tone = classify_feature_status_tone(&node.status_kind);
            let dot_col = status_tone_color(tone);
            let tier_col = palette.layer_color(node.tier);
            let coupled_count = link_counts.get(node.id.as_str()).copied().unwrap_or(0);
            let card_tip = feature_tooltip_text(node, coupled_count, is_mod);

            let card_bg: Hsla = if is_sel {
                theme::bg_elevated().into()
            } else if is_mod {
                theme::warning().opacity(0.18).into()
            } else {
                theme::glass_card()
            };

            let border_col: Hsla = if is_sel || is_hov {
                theme::accent().into()
            } else if is_mod {
                theme::warning().opacity(0.55).into()
            } else if is_coupled {
                theme::accent().opacity(0.45).into()
            } else {
                theme::hairline_border()
            };

            let click_id = node.id.clone();
            let hover_id = node.id.clone();
            let crates_label = if node.crates.len() == 1 {
                "1 crate".to_string()
            } else {
                format!("{} crates", node.crates.len())
            };

            Some(
                v_flex()
                    .id(SharedString::from(format!("feature-node-card-{}", node.id)))
                    .absolute()
                    .left(gpui::relative(u))
                    .top(gpui::relative(v))
                    .ml(px(-card_w * 0.5))
                    .mt(px(-FEATURE_CARD_HEIGHT * 0.5))
                    .w(px(card_w))
                    .h(px(FEATURE_CARD_HEIGHT))
                    .px_2p5()
                    .py_1p5()
                    .justify_between()
                    .rounded_lg()
                    .cursor_pointer()
                    .bg(card_bg)
                    .border_1()
                    .border_color(border_col)
                    .when(!is_match, |card| card.opacity(0.24))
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
                                h_flex()
                                    .min_w_0()
                                    .items_center()
                                    .gap_1p5()
                                    .child(div().flex_shrink_0().size_1p5().rounded_full().bg(dot_col))
                                    .child(
                                        div()
                                            .min_w_0()
                                            .text_xs()
                                            .font_weight(gpui::FontWeight::BOLD)
                                            .text_color(if is_sel {
                                                theme::accent()
                                            } else {
                                                theme::text()
                                            })
                                            .truncate()
                                            .child(node.title.clone()),
                                    ),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .px_1p5()
                                    .py_0p5()
                                    .rounded_sm()
                                    .bg(tier_col.opacity(if palette.is_dark { 0.16 } else { 0.14 }))
                                    .border_1()
                                    .border_color(tier_col.opacity(0.35))
                                    .text_xs()
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(tier_col)
                                    .child(format!("T{}", node.tier)),
                            ),
                    )
                    .child(
                        h_flex()
                            .w_full()
                            .min_w_0()
                            .justify_between()
                            .items_center()
                            .gap_1()
                            .text_xs()
                            .text_color(theme::text_muted())
                            .child(
                                div()
                                    .truncate()
                                    .child(format!("{crates_label} · {coupled_count} links")),
                            )
                            .when(is_mod, |row| {
                                row.child(
                                    h_flex()
                                        .flex_shrink_0()
                                        .items_center()
                                        .gap_1()
                                        .text_color(theme::warning())
                                        .child(div().size_1p5().rounded_full().bg(theme::warning()))
                                        .child("mod"),
                                )
                            }),
                    )
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_mouse_up(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                        if *hovered {
                            if this.visualizer_features_hovered.as_deref() != Some(hover_id.as_str())
                            {
                                this.visualizer_features_hovered = Some(hover_id.clone());
                                cx.notify();
                            }
                        } else if this.visualizer_features_hovered.as_deref()
                            == Some(hover_id.as_str())
                        {
                            this.visualizer_features_hovered = None;
                            cx.notify();
                        }
                    }))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.visualizer_features_selected = Some(click_id.clone());
                        cx.notify();
                    })),
            )
        });

        // Bottom-left compact zoom/pan control pill.
        let zoom_pct = (zoom * 100.0).round() as i32;
        let canvas_controls_pill = h_flex()
            .id("features-canvas-legend")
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
                    this.visualizer_features_last_mouse = None;
                    this.visualizer_features_drag_moved = false;
                    cx.stop_propagation();
                }),
            )
            .child(
                widgets::chip_button("features-zoom-out")
                    .px_1p5()
                    .py_0p5()
                    .tooltip(|window, cx| Tooltip::new("Zoom out").build(window, cx))
                    .child(Icon::new(IconName::Minus).xsmall())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.visualizer_features_zoom =
                            clamp_features_zoom(this.visualizer_features_zoom - 0.15);
                        cx.notify();
                    })),
            )
            .child(div().px_1().child(format!("{zoom_pct}%")))
            .child(
                widgets::chip_button("features-zoom-in")
                    .px_1p5()
                    .py_0p5()
                    .tooltip(|window, cx| Tooltip::new("Zoom in").build(window, cx))
                    .child(Icon::new(IconName::Plus).xsmall())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.visualizer_features_zoom =
                            clamp_features_zoom(this.visualizer_features_zoom + 0.15);
                        cx.notify();
                    })),
            )
            .when(is_view_transformed, |pill| {
                pill.child(
                    widgets::chip_button("features-canvas-reset")
                        .px_1p5()
                        .py_0p5()
                        .tooltip(|window, cx| {
                            Tooltip::new("Reset feature graph zoom and pan").build(window, cx)
                        })
                        .child("Reset")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.visualizer_features_zoom = 1.0;
                            this.visualizer_features_pan = (0.0, 0.0);
                            cx.notify();
                        })),
                )
            })
            .child(div().pl_1().child("Drag pan · Scroll zoom · Dbl-click reset"));

        let canvas_container = div()
            .id("features-canvas-container")
            .relative()
            .size_full()
            .min_h_0()
            .overflow_hidden()
            .cursor_grab()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, ev: &gpui::MouseDownEvent, _window, cx| {
                    if ev.click_count >= 2 {
                        this.visualizer_features_zoom = 1.0;
                        this.visualizer_features_pan = (0.0, 0.0);
                        this.visualizer_features_last_mouse = None;
                        this.visualizer_features_drag_moved = false;
                        cx.notify();
                        return;
                    }
                    this.visualizer_features_last_mouse = Some(ev.position);
                    this.visualizer_features_drag_moved = false;
                    cx.notify();
                }),
            )
            .on_mouse_move(cx.listener(|this, ev: &gpui::MouseMoveEvent, _window, cx| {
                let Some(last) = this.visualizer_features_last_mouse else {
                    return;
                };
                if ev.pressed_button == Some(MouseButton::Left) {
                    let dx = f32::from(ev.position.x - last.x);
                    let dy = f32::from(ev.position.y - last.y);
                    if dx.abs() > 1.5 || dy.abs() > 1.5 {
                        this.visualizer_features_drag_moved = true;
                    }
                    let (cw, ch) = this.visualizer_features_canvas_size.get();
                    let denom_w = cw.max(240.0);
                    let denom_h = ch.max(180.0);
                    this.visualizer_features_pan = clamp_features_pan((
                        this.visualizer_features_pan.0 + dx / denom_w,
                        this.visualizer_features_pan.1 + dy / denom_h,
                    ));
                    this.visualizer_features_last_mouse = Some(ev.position);
                    cx.notify();
                } else {
                    this.visualizer_features_last_mouse = None;
                    this.visualizer_features_drag_moved = false;
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _ev: &gpui::MouseUpEvent, _window, cx| {
                    let had_canvas_mouse_down = this.visualizer_features_last_mouse.take().is_some();
                    let was_drag = std::mem::replace(&mut this.visualizer_features_drag_moved, false);
                    if had_canvas_mouse_down
                        && !was_drag
                        && this.visualizer_features_selected.take().is_some()
                    {
                        cx.notify();
                    }
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _ev: &gpui::MouseUpEvent, _window, cx| {
                    if this.visualizer_features_last_mouse.take().is_some()
                        || this.visualizer_features_drag_moved
                    {
                        this.visualizer_features_drag_moved = false;
                        cx.notify();
                    }
                }),
            )
            .on_scroll_wheel(cx.listener(|this, ev: &gpui::ScrollWheelEvent, _window, cx| {
                let dy = match ev.delta {
                    ScrollDelta::Lines(l) => l.y * 24.0,
                    ScrollDelta::Pixels(p) => f32::from(p.y),
                };
                if dy.abs() > 0.01 {
                    let factor = if dy > 0.0 { 1.08 } else { 0.92 };
                    this.visualizer_features_zoom =
                        clamp_features_zoom(this.visualizer_features_zoom * factor);
                    cx.notify();
                }
            }))
            .child(canvas_elem)
            .children(node_cards)
            .child(canvas_controls_pill);

        // Bottom persistent Feature Inspector drawer (when a feature is selected).
        let repo_root = crate::vcs::repo_root_of(&self.path).to_path_buf();
        let title_by_id: HashMap<&str, &str> = cached
            .nodes
            .iter()
            .map(|n| (n.id.as_str(), n.title.as_str()))
            .collect();

        let feature_inspector = selected_id.as_deref().and_then(|sel| {
            let node = cached.nodes.iter().find(|n| n.id == sel)?;
            let is_mod = modified_ids.contains(&node.id);
            let tone = classify_feature_status_tone(&node.status_kind);
            let status_col = status_tone_color(tone);
            let tier_col = palette.layer_color(node.tier);
            let coupled = related_features(&cached.edges, &node.id);

            let coupled_chips: Vec<gpui::AnyElement> = coupled
                .into_iter()
                .map(|link| {
                    let label = title_by_id
                        .get(link.target_id.as_str())
                        .copied()
                        .unwrap_or(link.target_id.as_str())
                        .to_string();
                    let tip = format!(
                        "Jump to {label} (shared crates: {}; shared files: {})",
                        if link.shared_crates.is_empty() {
                            "none".to_string()
                        } else {
                            link.shared_crates.join(", ")
                        },
                        link.shared_files.len()
                    );
                    let target_id = link.target_id.clone();
                    widgets::chip_button(SharedString::from(format!(
                        "feature-jump-{}",
                        link.target_id
                    )))
                    .tooltip(move |window, cx| {
                        Tooltip::new(SharedString::from(tip.clone())).build(window, cx)
                    })
                    .child(label)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.visualizer_features_selected = Some(target_id.clone());
                        cx.notify();
                    }))
                    .into_any_element()
                })
                .collect();

            let entrypoint_rows: Vec<gpui::AnyElement> = node
                .entrypoints
                .iter()
                .enumerate()
                .map(|(ix, raw_ep)| {
                    let validated = validate_feature_entrypoint_path(&repo_root, raw_ep);
                    let display = validated
                        .as_ref()
                        .map(|(rel, _)| rel.clone())
                        .unwrap_or_else(|| raw_ep.clone());
                    let open_target = validated.as_ref().and_then(|(rel, full)| {
                        entrypoint_is_openable_file(rel).then(|| full.clone())
                    });
                    let copy_target = validated.map(|(rel, _)| rel);

                    h_flex()
                        .id(("feature-entrypoint-row", ix))
                        .items_center()
                        .gap_1p5()
                        .px_2()
                        .py_1()
                        .rounded_md()
                        .bg(theme::bg_elevated())
                        .border_1()
                        .border_color(theme::hairline_border())
                        .max_w_full()
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_xs()
                                .text_color(theme::text())
                                .child(display),
                        )
                        .when_some(open_target, |row, target_path| {
                            row.child(
                                widgets::chip_button(("feature-ep-open", ix))
                                    .px_1p5()
                                    .py_0p5()
                                    .tooltip(|window, cx| {
                                        Tooltip::new("Open entrypoint in editor").build(window, cx)
                                    })
                                    .child(Icon::new(IconName::File).xsmall())
                                    .child("Open")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.open_in_editor(&target_path, None, cx);
                                    })),
                            )
                        })
                        .when_some(copy_target, |row, rel_path| {
                            row.child(
                                widgets::chip_button(("feature-ep-copy", ix))
                                    .px_1p5()
                                    .py_0p5()
                                    .tooltip(|window, cx| {
                                        Tooltip::new("Copy repository-relative path")
                                            .build(window, cx)
                                    })
                                    .child(Icon::new(IconName::Copy).xsmall())
                                    .child("Copy Path")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        crate::sys::copy_to_system_clipboard(&rel_path);
                                        cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                                            rel_path.clone(),
                                        ));
                                        this.show_toast(
                                            ToastKind::Success,
                                            format!("Copied {rel_path}"),
                                            Some(2),
                                            cx,
                                        );
                                    })),
                            )
                        })
                        .into_any_element()
                })
                .collect();

            let detail_cards: Vec<gpui::AnyElement> = node
                .details
                .iter()
                .enumerate()
                .map(|(ix, detail)| {
                    v_flex()
                        .id(("feature-detail-card", ix))
                        .w_full()
                        .min_w_0()
                        .gap_1()
                        .p_2()
                        .rounded_md()
                        .bg(theme::bg_elevated())
                        .border_1()
                        .border_color(theme::hairline_border())
                        .child(
                            h_flex()
                                .w_full()
                                .min_w_0()
                                .justify_between()
                                .items_center()
                                .gap_2()
                                .child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_xs()
                                        .font_weight(gpui::FontWeight::BOLD)
                                        .text_color(theme::text())
                                        .child(detail.title.clone()),
                                )
                                .when(!detail.status.is_empty(), |row| {
                                    row.child(
                                        div()
                                            .flex_shrink_0()
                                            .text_xs()
                                            .text_color(theme::text_muted())
                                            .child(detail.status.clone()),
                                    )
                                }),
                        )
                        .when(!detail.logic.is_empty(), |card| {
                            card.child(
                                div()
                                    .w_full()
                                    .text_xs()
                                    .text_color(theme::text_secondary())
                                    .child(detail.logic.clone()),
                            )
                        })
                        .into_any_element()
                })
                .collect();

            Some(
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
                            .id("feature-inspector-drawer")
                            .size_full()
                            .min_w_0()
                            .overflow_y_scroll()
                            .track_scroll(&self.features_inspector_scroll)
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
                                            .flex_wrap()
                                            .gap_1p5()
                                            .items_center()
                                            .child(
                                                div()
                                                    .min_w_0()
                                                    .truncate()
                                                    .text_sm()
                                                    .font_weight(gpui::FontWeight::BOLD)
                                                    .text_color(theme::accent())
                                                    .child(node.title.clone()),
                                            )
                                            .child(
                                                div()
                                                    .flex_shrink_0()
                                                    .px_2()
                                                    .py_0p5()
                                                    .rounded_sm()
                                                    .bg(status_col.opacity(0.16))
                                                    .border_1()
                                                    .border_color(status_col.opacity(0.4))
                                                    .text_xs()
                                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                                    .text_color(status_col)
                                                    .child(node.status.clone()),
                                            )
                                            .child(
                                                div()
                                                    .flex_shrink_0()
                                                    .px_1p5()
                                                    .py_0p5()
                                                    .rounded_sm()
                                                    .bg(tier_col.opacity(0.16))
                                                    .border_1()
                                                    .border_color(tier_col.opacity(0.35))
                                                    .text_xs()
                                                    .text_color(tier_col)
                                                    .child(feature_tier_label(node.tier)),
                                            )
                                            .when(is_mod, |row| {
                                                row.child(
                                                    div()
                                                        .flex_shrink_0()
                                                        .px_1p5()
                                                        .py_0p5()
                                                        .rounded_sm()
                                                        .bg(theme::warning().opacity(0.18))
                                                        .border_1()
                                                        .border_color(theme::warning().opacity(0.45))
                                                        .text_xs()
                                                        .text_color(theme::warning())
                                                        .child("Impacted"),
                                                )
                                            }),
                                    )
                                    .child(
                                        widgets::chip_button("close-feature-inspector")
                                            .tooltip(|window, cx| {
                                                Tooltip::new("Close feature inspector")
                                                    .build(window, cx)
                                            })
                                            .child(Icon::new(IconName::Close).xsmall())
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.visualizer_features_selected = None;
                                                cx.notify();
                                            })),
                                    ),
                            )
                            .when(!node.description.is_empty(), |col| {
                                col.child(
                                    div()
                                        .w_full()
                                        .text_xs()
                                        .text_color(theme::text_secondary())
                                        .child(node.description.clone()),
                                )
                            })
                            .when(!node.crates.is_empty(), |col| {
                                col.child(
                                    h_flex()
                                        .w_full()
                                        .min_w_0()
                                        .flex_wrap()
                                        .items_center()
                                        .gap_1p5()
                                        .text_xs()
                                        .child(
                                            div()
                                                .flex_shrink_0()
                                                .text_color(theme::text_muted())
                                                .child("Crates:"),
                                        )
                                        .children(node.crates.iter().map(|c| {
                                            div()
                                                .px_2()
                                                .py_0p5()
                                                .rounded_sm()
                                                .bg(theme::bg_elevated())
                                                .border_1()
                                                .border_color(theme::hairline_border())
                                                .text_color(theme::text())
                                                .child(c.clone())
                                        })),
                                )
                            })
                            .when(!coupled_chips.is_empty(), |col| {
                                col.child(
                                    h_flex()
                                        .w_full()
                                        .min_w_0()
                                        .flex_wrap()
                                        .items_center()
                                        .gap_1p5()
                                        .text_xs()
                                        .child(
                                            div()
                                                .flex_shrink_0()
                                                .text_color(theme::text_muted())
                                                .child("Coupled Features:"),
                                        )
                                        .children(coupled_chips),
                                )
                            })
                            .when(!entrypoint_rows.is_empty(), |col| {
                                col.child(
                                    v_flex()
                                        .w_full()
                                        .min_w_0()
                                        .gap_1()
                                        .child(
                                            div()
                                                .text_xs()
                                                .font_weight(gpui::FontWeight::BOLD)
                                                .text_color(theme::text_secondary())
                                                .child("Entrypoint Files:"),
                                        )
                                        .child(
                                            h_flex()
                                                .w_full()
                                                .min_w_0()
                                                .flex_wrap()
                                                .gap_1p5()
                                                .children(entrypoint_rows),
                                        ),
                                )
                            })
                            .when(!detail_cards.is_empty(), |col| {
                                col.child(
                                    v_flex()
                                        .w_full()
                                        .min_w_0()
                                        .gap_1()
                                        .child(
                                            div()
                                                .text_xs()
                                                .font_weight(gpui::FontWeight::BOLD)
                                                .text_color(theme::text_secondary())
                                                .child("Component Logic & Details:"),
                                        )
                                        .children(detail_cards),
                                )
                            }),
                    )
                    .vertical_scrollbar(&self.features_inspector_scroll)
                    .into_any_element(),
            )
        });

        let split_body = self.visualizer_v_split(
            "features-graph-v-split",
            Some((
                "features-dock-splitter",
                VisualizerSplitSlot::FeaturesDock,
                feature_chips_dock.into_any_element(),
            )),
            140.0,
            canvas_container.into_any_element(),
            feature_inspector
                .into_iter()
                .map(|el| {
                    (
                        "features-inspector-splitter",
                        VisualizerSplitSlot::FeaturesInspector,
                        el,
                    )
                })
                .collect(),
            cx,
        );

        v_flex()
            .id("features-graph-container")
            .size_full()
            .bg(theme::canvas_base())
            .child(header)
            .when_some(oversized_summary.as_ref(), |col, summary| {
                col.child(render_oversized_feature_rows_banner(
                    summary,
                    banner_style,
                    features_open_target.clone(),
                    cx,
                ))
            })
            .child(filter_bar)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .overflow_hidden()
                    .child(split_body),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace_io::parse_features_markdown;

    const SAMPLE_MD: &str = r#"# Features

| Feature | Description | Status | Entrypoint Files |
|---|---|---|---|
| **Chamber GUI** | Display-only GPUI desktop & headless CLI | Active — `v0.33.95` | `crates/hadron-chamber/src/{lib,workspace_io}.rs`, `crates/hadron-chamber/src/app/mod.rs` |
| **Merge Gate** | Rebase, test, and invariant audit gate | Active — `v0.33.95` | `crates/hadron-gatekeeper/src/invariant_linter.rs`, `crates/hadron-chamber/src/app/mod.rs` |
| **Experimental Plugin** | Future sandbox preview | Experimental | `crates/hadron-forge/src/sandbox.rs` |

## Component Logic & Details

### Chamber GUI
- **Status**: Active
- **Files**: `crates/hadron-chamber/src/lib.rs`
- **Logic**: Display-only GPUI layer backed by background polls.
"#;

    #[test]
    fn filter_feature_nodes_matches_title_crate_entrypoint_and_modified_filter() {
        let graph = parse_features_markdown(SAMPLE_MD);
        let modified = matching_modified_features(
            &graph,
            &["crates/hadron-chamber/src/workspace_io.rs".to_string()],
        );
        assert!(modified.contains("chamber-gui"));
        assert!(!modified.contains("experimental-plugin"));

        let all = filter_feature_nodes(&graph.nodes, "", false, &modified);
        assert_eq!(all.len(), 3);

        let by_crate = filter_feature_nodes(&graph.nodes, "hadron-gatekeeper", false, &modified);
        assert_eq!(by_crate.len(), 1);
        assert_eq!(by_crate[0].id, "merge-gate");

        let by_entrypoint = filter_feature_nodes(&graph.nodes, "sandbox.rs", false, &modified);
        assert_eq!(by_entrypoint.len(), 1);
        assert_eq!(by_entrypoint[0].id, "experimental-plugin");

        let mod_only = filter_feature_nodes(&graph.nodes, "", true, &modified);
        assert_eq!(mod_only.len(), 1);
        assert_eq!(mod_only[0].id, "chamber-gui");
    }

    #[test]
    fn layout_transform_zoom_pan_and_card_sizing_stay_deterministic_and_bounded() {
        let graph = parse_features_markdown(SAMPLE_MD);
        let coords = compute_feature_canvas_coords(&graph);
        assert_eq!(coords.len(), 3);
        for &(u, v) in coords.values() {
            assert!((0.10..=0.90).contains(&u), "u out of padded bounds: {u}");
            assert!((0.15..=0.85).contains(&v), "v out of padded bounds: {v}");
        }

        assert_eq!(clamp_features_zoom(f32::NAN), 1.0);
        assert_eq!(clamp_features_zoom(0.1), FEATURES_ZOOM_MIN);
        assert_eq!(clamp_features_zoom(9.0), FEATURES_ZOOM_MAX);
        assert_eq!(clamp_features_pan((f32::INFINITY, -5.0)), (0.0, -1.2));

        let (tu, tv) = transform_feature_uv(0.5, 0.5, 1.5, (0.1, -0.2));
        assert!((tu - 0.6).abs() < 1e-5);
        assert!((tv - 0.3).abs() < 1e-5);

        assert_eq!(feature_node_card_width(0.0), 176.0);
        assert!((118.0..=184.0).contains(&feature_node_card_width(520.0)));
        let tip = feature_tooltip_text(&graph.nodes[0], 2, true);
        assert!(tip.contains("Chamber GUI") && tip.contains("Impacted by working changes"));
    }

    #[test]
    fn validate_feature_entrypoint_path_blocks_traversal_roots_wildcards_and_drives() {
        let root = Path::new("/workspace/repo");

        assert_eq!(validate_feature_entrypoint_path(root, ""), None);
        assert_eq!(validate_feature_entrypoint_path(root, "../secret.rs"), None);
        assert_eq!(
            validate_feature_entrypoint_path(root, "crates/../../etc/passwd"),
            None
        );
        assert_eq!(validate_feature_entrypoint_path(root, "/etc/passwd"), None);
        assert_eq!(
            validate_feature_entrypoint_path(root, r"C:\Windows\System32\cmd.exe"),
            None
        );
        assert_eq!(
            validate_feature_entrypoint_path(root, "crates/hadron-chamber/src/*.rs"),
            None
        );
        assert_eq!(
            validate_feature_entrypoint_path(root, "crates/{a,b}.rs"),
            None
        );
        assert_eq!(
            validate_feature_entrypoint_path(root, "crates/a\0b.rs"),
            None
        );

        let (rel, full) =
            validate_feature_entrypoint_path(root, "./crates/hadron-chamber/src/lib.rs")
                .expect("valid relative file");
        assert_eq!(rel, "crates/hadron-chamber/src/lib.rs");
        assert_eq!(full, root.join("crates/hadron-chamber/src/lib.rs"));
        assert!(entrypoint_is_openable_file(&rel));

        let (dir_rel, dir_full) =
            validate_feature_entrypoint_path(root, "crates/hadron-chamber/src/app/settings/")
                .expect("valid relative directory");
        assert_eq!(dir_rel, "crates/hadron-chamber/src/app/settings/");
        assert_eq!(dir_full, root.join("crates/hadron-chamber/src/app/settings"));
        assert!(!entrypoint_is_openable_file(&dir_rel));
    }

    #[test]
    fn related_features_orders_by_weight_and_classifies_status_tones() {
        let graph = parse_features_markdown(SAMPLE_MD);
        let links = related_features(&graph.edges, "chamber-gui");
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].target_id, "merge-gate");
        assert!(links[0]
            .shared_files
            .contains(&"crates/hadron-chamber/src/app/mod.rs".to_string()));

        assert_eq!(classify_feature_status_tone("Active"), FeatureStatusTone::Active);
        assert_eq!(
            classify_feature_status_tone("Experimental"),
            FeatureStatusTone::Experimental
        );
        assert_eq!(
            classify_feature_status_tone("Deprecated"),
            FeatureStatusTone::Deprecated
        );
        assert_eq!(
            classify_feature_status_tone("Planned"),
            FeatureStatusTone::Neutral
        );
    }

    #[test]
    fn features_graph_view_warms_cache_renders_while_revalidating_and_performs_zero_disk_io() {
        let src = include_str!("features_graph.rs");
        let prod = src.split("#[cfg(test)]").next().unwrap_or(src);

        let view_fn = prod
            .split("pub(super) fn features_graph_view(")
            .nth(1)
            .expect("features_graph_view must exist in production code");

        assert!(
            view_fn.contains("if self.cached_feature_graph.borrow().is_none() {\n            self.warm_visualizer_graphs(cx);\n        }"),
            "features_graph_view must trigger warm_visualizer_graphs when uncached"
        );
        assert!(
            view_fn.contains("let is_loading = self.cached_feature_graph_loading.get();")
                && view_fn.contains("let Some(cached) = cache_ref.as_ref() else {")
                && view_fn.contains(".when(is_loading,")
                && view_fn.contains("\"Checking changes…\""),
            "features_graph_view must render cached graph immediately while background revalidation is in flight"
        );

        for forbidden in [
            "std::fs::",
            "Command::new(",
            "VisualizerGraphsDiskCache",
            "read_workspace_file(",
            ".exists()",
            ".is_file()",
            ".is_dir()",
            ".metadata()",
            ".read_dir(",
        ] {
            assert!(
                !prod.contains(forbidden),
                "features_graph.rs must stay UI Is Display Only (found `{forbidden}`)"
            );
        }
    }

    #[test]
    fn oversized_feature_rows_banner_formats_counts_truncation_and_theme_polarity() {
        assert_eq!(format_oversized_feature_rows_banner(&[]), None);

        let single = format_oversized_feature_rows_banner(&[
            "Git, Mission & Visualizer Rails (654 chars)".to_string(),
        ])
        .expect("single oversized row must produce banner summary");
        assert_eq!(single.count, 1);
        assert_eq!(single.badge_label, "1 Oversized Row");
        assert_eq!(single.headline, "1 oversized feature row (> 600 chars)");
        assert_eq!(
            single.detail,
            "Git, Mission & Visualizer Rails (654 chars)"
        );
        assert!(single.tooltip.contains("Standard Model Rule 9"));

        let very_long_label = format!("{} (999 chars)", "A".repeat(80));
        let many_rows = vec![
            "Row One (610 chars)".to_string(),
            very_long_label,
            "Row Three (630 chars)".to_string(),
            "Row Four (640 chars)".to_string(),
            "Row Five (650 chars)".to_string(),
        ];
        let multi = format_oversized_feature_rows_banner(&many_rows)
            .expect("multi oversized rows must produce banner summary");
        assert_eq!(multi.count, 5);
        assert_eq!(multi.badge_label, "5 Oversized Rows");
        assert_eq!(multi.headline, "5 oversized feature rows (> 600 chars)");
        assert!(multi.detail.contains("Row One (610 chars)"));
        assert!(multi.detail.contains("…"));
        assert!(multi.detail.contains("; +2 more"));
        assert!(!multi.detail.contains("Row Four"));
        assert!(multi.tooltip.contains("Row Four (640 chars)"));
        assert!(multi.tooltip.contains("Row Five (650 chars)"));

        let _guard = theme::lock_obsidian_theme();
        assert!(theme::is_dark());
        let dark = OversizedFeatureRowsBannerStyle::for_theme();
        assert_eq!(dark.accent, theme::warning());
        assert_eq!(dark.body, theme::text_secondary());
        assert!(dark.bg.a > 0.0 && dark.border.a > dark.bg.a);

        theme::set_active_preset(crate::config::ThemePreset::Daylight);
        assert!(!theme::is_dark());
        let light = OversizedFeatureRowsBannerStyle::for_theme();
        assert_eq!(light.accent, theme::warning());
        assert_eq!(light.body, theme::text_secondary());
        assert_ne!(
            dark.body, light.body,
            "banner body color must follow dark/light theme::text_secondary() polarity"
        );
        assert!(light.border.a > dark.border.a);
    }

    #[test]
    fn features_canvas_controls_and_cards_stop_mouse_up_and_gate_deselect() {
        let src = include_str!("features_graph.rs");
        let prod = src.split("#[cfg(test)]").next().unwrap_or(src);

        let legend_idx = prod
            .find(".id(\"features-canvas-legend\")")
            .expect("#features-canvas-legend must exist");
        let container_idx = prod
            .find(".id(\"features-canvas-container\")")
            .expect("#features-canvas-container must exist");
        let legend_window = &prod[legend_idx..container_idx];
        assert!(
            legend_window.contains(".on_mouse_down(")
                && legend_window.contains(".on_mouse_up(")
                && legend_window.contains("cx.stop_propagation()")
                && legend_window.contains("features-canvas-reset"),
            "#features-canvas-legend must stop MouseDown+MouseUp bubbling and expose inline Reset control"
        );

        let card_window = &prod[legend_idx.saturating_sub(1400)..legend_idx];
        assert!(
            card_window.contains(".on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())")
                && card_window
                    .contains(".on_mouse_up(MouseButton::Left, |_, _, cx| cx.stop_propagation())"),
            "feature node cards must stop both MouseDown and MouseUp bubbling to canvas_container"
        );

        let container_window = &prod[container_idx..prod.len().min(container_idx + 2600)];
        assert!(
            container_window.contains("if ev.click_count >= 2")
                && container_window
                    .contains("let had_canvas_mouse_down = this.visualizer_features_last_mouse.take().is_some();")
                && container_window.contains("if had_canvas_mouse_down"),
            "#features-canvas-container must support double-click reset and gate on_mouse_up deselect on had_canvas_mouse_down"
        );
    }
}
