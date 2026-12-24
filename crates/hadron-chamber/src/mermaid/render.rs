//! GPUI rendering components for interactive Mermaid diagram cards.

#[cfg(feature = "gui")]
use super::ast::*;
#[cfg(feature = "gui")]
use super::layout::*;
#[cfg(feature = "gui")]
use gpui::*;
#[cfg(feature = "gui")]
use gpui_component::scroll::ScrollableElement as _;
#[cfg(feature = "gui")]
use gpui_component::{h_flex, v_flex};
#[cfg(feature = "gui")]
use std::hash::{Hash, Hasher};


/// Interactive Mermaid Diagram Card Component
#[cfg(feature = "gui")]
#[derive(IntoElement)]
pub struct MermaidCard {
    pub source: SharedString,
    pub diagram: Result<MermaidDiagram, String>,
}

#[cfg(feature = "gui")]
impl MermaidCard {
    pub fn new(source: impl Into<SharedString>) -> Self {
        let source_str = source.into();
        let parsed = super::parser::parse_mermaid(&source_str);
        Self {
            source: source_str,
            diagram: parsed,
        }
    }
}

#[cfg(feature = "gui")]
impl RenderOnce for MermaidCard {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let source = self.source.clone();
        let copy_source = self.source.clone();

        // Unique state key for view mode toggle (diagram vs raw code)
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        self.source.hash(&mut hasher);
        let hash = hasher.finish();
        let toggle_key = format!("mermaid-toggle-{hash}");
        let is_code_mode_entity = window
            .use_keyed_state(SharedString::from(toggle_key), cx, |_, _| false);
        let is_code_mode = *is_code_mode_entity.read(cx);
        let toggle_state = is_code_mode_entity.clone();



        let (title, metrics, layout_res) = match &self.diagram {
            Ok(diag) => (
                diag.title().to_string(),
                diag.metrics_summary(),
                Some(compute_layout(diag)),
            ),
            Err(err) => (
                "Mermaid (Syntax Error)".to_string(),
                err.clone(),
                None,
            ),
        };

        let is_error = self.diagram.is_err();

        v_flex()
            .w_full()
            .my_2()
            .rounded_lg()
            .bg(crate::theme::input_bg())
            .border_1()
            .border_color(crate::theme::border())
            .overflow_hidden()
            .child(
                // Header Bar
                h_flex()
                    .w_full()
                    .px_3()
                    .py_2()
                    .items_center()
                    .justify_between()
                    .bg(crate::theme::bg_surface())
                    .border_b_1()
                    .border_color(crate::theme::border())
                    .child(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(
                                div()
                                    .px_2()
                                    .py_0p5()
                                    .rounded_md()
                                    .bg(if is_error {
                                        crate::theme::error().opacity(0.14)
                                    } else {
                                        crate::theme::info().opacity(0.14)
                                    })
                                    .text_color(if is_error {
                                        crate::theme::error()
                                    } else {
                                        crate::theme::info()
                                    })
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(title),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(crate::theme::text_muted())
                                    .font_family(crate::fonts::MONO_FAMILY)
                                    .child(metrics),
                            ),
                    )
                    .child(
                        h_flex()
                            .gap_1p5()
                            .items_center()
                            .child(
                                // Toggle Diagram / Code View
                                div()
                                    .id(SharedString::from(format!("toggle-{hash}")))
                                    .px_2()
                                    .py_1()
                                    .rounded_md()
                                    .bg(if is_code_mode {
                                        crate::theme::bg_surface_raised()
                                    } else {
                                        gpui::rgba(0x00000000)
                                    })
                                    .border_1()
                                    .border_color(if is_code_mode {
                                        crate::theme::border()
                                    } else {
                                        gpui::rgba(0x00000000)
                                    })
                                    .text_xs()
                                    .text_color(if is_code_mode {
                                        crate::theme::text()
                                    } else {
                                        crate::theme::text_muted()
                                    })
                                    .cursor_pointer()
                                    .hover(|s| s.bg(crate::theme::bg_surface_raised()).text_color(crate::theme::text()))
                                    .child(if is_code_mode { "Diagram View" } else { "Source Code" })
                                    .on_click(move |_, _window, cx| {
                                        toggle_state.update(cx, |val, cx| {
                                            *val = !*val;
                                            cx.notify();
                                        });
                                    }),

                            )
                            .child(
                                // Copy Code Button
                                div()
                                    .id(SharedString::from(format!("copy-{hash}")))
                                    .px_2()
                                    .py_1()
                                    .rounded_md()
                                    .text_xs()
                                    .text_color(crate::theme::text_muted())
                                    .cursor_pointer()
                                    .hover(|s| s.bg(crate::theme::bg_surface_raised()).text_color(crate::theme::text()))
                                    .child("Copy")
                                    .on_click(move |_, _window, cx| {
                                        crate::sys::copy_to_system_clipboard(&copy_source);
                                        cx.write_to_clipboard(gpui::ClipboardItem::new_string(copy_source.to_string()));
                                    }),
                            ),
                    ),
            )
            .child(
                // Body View (Visual Diagram or Code)
                match layout_res {
                    Some(layout) if !is_code_mode && !is_error => {
                        // Visual Interactive Diagram
                        match layout {
                            LayoutResult::Flowchart(f) => render_flowchart_canvas(f).into_any_element(),
                            LayoutResult::Sequence(s) => render_sequence_canvas(s).into_any_element(),
                            LayoutResult::Pie(p) => render_pie_canvas(p).into_any_element(),
                            LayoutResult::Raw { diagram_type, source } => v_flex()
                                .p_3()
                                .gap_2()
                                .font_family(crate::fonts::MONO_FAMILY)
                                .text_xs()
                                .child(
                                    div()
                                        .text_color(crate::theme::text_muted())
                                        .child(format!("Diagram: {diagram_type}")),
                                )
                                .child(
                                    div()
                                        .overflow_x_scrollbar()
                                        .child(source),
                                )
                                .into_any_element(),
                        }
                    }
                    _ => {
                        // Code Block / Error fallback view
                        v_flex()
                            .w_full()
                            .p_3()
                            .bg(crate::theme::field_base())
                            .font_family(crate::fonts::MONO_FAMILY)
                            .text_xs()
                            .text_color(crate::theme::text())
                            .child(
                                div()
                                    .overflow_x_scrollbar()
                                    .child(source.to_string()),
                            )
                            .into_any_element()
                    }
                },
            )
    }
}

#[cfg(feature = "gui")]
fn render_flowchart_canvas(layout: FlowchartLayout) -> impl IntoElement {
    let canvas_w = layout.canvas_width.max(300.0);
    let canvas_h = layout.canvas_height.max(120.0);
    let edges = layout.edges.clone();

    div()
        .w_full()
        .max_h(px(480.0))
        .overflow_scrollbar()
        .bg(crate::theme::field_base())
        .child(
            div()
                .relative()
                .w(px(canvas_w))
                .h(px(canvas_h))
                .flex_none()
                .child(
                    // Connector Line Canvas
                    gpui::canvas(
                        move |bounds, _, _| bounds,
                        move |bounds, _, window, _cx| {
                            for edge in &edges {
                                let x1 = bounds.origin.x + px(edge.start.x);
                                let y1 = bounds.origin.y + px(edge.start.y);
                                let x2 = bounds.origin.x + px(edge.end.x);
                                let y2 = bounds.origin.y + px(edge.end.y);
                                let c1x = bounds.origin.x + px(edge.control1.x);
                                let c1y = bounds.origin.y + px(edge.control1.y);
                                let c2x = bounds.origin.x + px(edge.control2.x);
                                let c2y = bounds.origin.y + px(edge.control2.y);

                                let stroke_w = match edge.style {
                                    EdgeStyle::ThickArrow | EdgeStyle::ThickLine => px(2.5),
                                    _ => px(1.5),
                                };

                                let color = match edge.style {
                                    EdgeStyle::ThickArrow | EdgeStyle::ThickLine => crate::theme::info(),
                                    EdgeStyle::DottedArrow | EdgeStyle::DottedLine => crate::theme::text_secondary(),
                                    _ => crate::theme::text_muted(),
                                };

                                let mut builder = gpui::PathBuilder::stroke(stroke_w);
                                builder.move_to(gpui::point(x1, y1));
                                builder.cubic_bezier_to(
                                    gpui::point(x2, y2),
                                    gpui::point(c1x, c1y),
                                    gpui::point(c2x, c2y),
                                );
                                if let Ok(path) = builder.build() {
                                    window.paint_path(path, color);
                                }

                                // Draw arrow marker head if applicable
                                if matches!(
                                    edge.style,
                                    EdgeStyle::SolidArrow | EdgeStyle::DottedArrow | EdgeStyle::ThickArrow
                                ) {
                                    let arrow_r = px(4.0);
                                    let arrow_bounds = gpui::Bounds {
                                        origin: gpui::point(x2 - arrow_r, y2 - arrow_r),
                                        size: gpui::size(arrow_r * 2.0, arrow_r * 2.0),
                                    };
                                    window.paint_quad(gpui::fill(arrow_bounds, color).corner_radii(arrow_r));
                                }
                            }
                        },
                    )
                    .w(px(canvas_w))
                    .h(px(canvas_h)),
                )
                // Subgraph Boundary Containers
                .children(layout.subgraphs.into_iter().map(|sub| {
                    div()
                        .absolute()
                        .left(px(sub.bounds.x))
                        .top(px(sub.bounds.y))
                        .w(px(sub.bounds.width))
                        .h(px(sub.bounds.height))
                        .rounded_lg()
                        .border_1()
                        .border_color(crate::theme::hairline_border())
                        .bg(crate::theme::surface_hover())
                        .child(
                            div()
                                .px_2()
                                .py_1()
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(crate::theme::text_muted())
                                .child(sub.title),
                        )
                }))
                // Positioned Node Tiles
                .children(layout.nodes.into_iter().map(|node| {
                    let (radius, icon_str) = match node.shape {
                        NodeShape::Rounded => (px(12.0), None),
                        NodeShape::Stadium => (px(19.0), None),
                        NodeShape::Circle | NodeShape::DoubleCircle => (px(19.0), None),
                        NodeShape::Diamond => (px(6.0), Some("◆ ")),
                        NodeShape::Cylinder => (px(6.0), Some("🗄 ")),
                        NodeShape::Hexagon => (px(6.0), Some("⬡ ")),
                        _ => (px(6.0), None),
                    };

                    div()
                        .absolute()
                        .left(px(node.bounds.x))
                        .top(px(node.bounds.y))
                        .w(px(node.bounds.width))
                        .h(px(node.bounds.height))
                        .px_3()
                        .rounded(radius)
                        .bg(crate::theme::bg_surface())
                        .border_1()
                        .border_color(crate::theme::glass_highlight())
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .hover(|s| s.border_color(crate::theme::accent()).bg(crate::theme::bg_surface_raised()))
                        .child(
                            h_flex()
                                .gap_1()
                                .items_center()
                                .justify_center()
                                .size_full()
                                .children(icon_str.map(|ic| {
                                    div()
                                        .text_xs()
                                        .text_color(crate::theme::accent())
                                        .child(ic)
                                }))
                                .child(
                                    div()
                                        .text_xs()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(crate::theme::text())
                                        .font_family(crate::fonts::MONO_FAMILY)
                                        .overflow_hidden()
                                        .child(node.label),
                                ),
                        )
                }))
                // Edge Label Badges
                .children(layout.edges.into_iter().filter_map(|edge| {
                    edge.label.map(|lbl| {
                        div()
                            .absolute()
                            .left(px(edge.label_pos.x - 30.0))
                            .top(px(edge.label_pos.y - 10.0))
                            .px_1p5()
                            .py_0p5()
                            .rounded_sm()
                            .bg(crate::theme::bg_surface_raised())
                            .border_1()
                            .border_color(crate::theme::border())
                            .text_xs()
                            .text_color(crate::theme::text_muted())
                            .font_family(crate::fonts::MONO_FAMILY)
                            .child(lbl)
                    })
                })),
        )
}

#[cfg(feature = "gui")]
fn render_sequence_canvas(layout: SequenceLayout) -> impl IntoElement {
    let canvas_w = layout.canvas_width.max(300.0);
    let canvas_h = layout.canvas_height.max(120.0);
    let parts = layout.participants.clone();
    let msgs = layout.messages.clone();

    div()
        .w_full()
        .max_h(px(480.0))
        .overflow_scrollbar()
        .bg(crate::theme::field_base())
        .child(
            div()
                .relative()
                .w(px(canvas_w))
                .h(px(canvas_h))
                .flex_none()
                .child(
                    // Lifelines & Message Arrows Canvas
                    gpui::canvas(
                        move |bounds, _, _| bounds,
                        move |bounds, _, window, _cx| {
                            // Draw vertical dashed lifelines
                            for p in &parts {
                                let lx = bounds.origin.x + px(p.lifeline_x);
                                let y1 = bounds.origin.y + px(p.header_bounds.bottom());
                                let y2 = bounds.origin.y + bounds.size.height - px(16.0);

                                let mut cur_y = y1;
                                while cur_y < y2 {
                                    let segment_h = px(6.0).min(y2 - cur_y);
                                    let line_bounds = gpui::Bounds {
                                        origin: gpui::point(lx - px(0.75), cur_y),
                                        size: gpui::size(px(1.5), segment_h),
                                    };
                                    window.paint_quad(gpui::fill(line_bounds, crate::theme::surface_active()));
                                    cur_y += px(12.0);
                                }
                            }

                            // Draw horizontal message arrows
                            for msg in &msgs {
                                let x1 = bounds.origin.x + px(msg.start.x);
                                let x2 = bounds.origin.x + px(msg.end.x);
                                let y = bounds.origin.y + px(msg.start.y);
                                let line_color = if msg.is_dotted {
                                    crate::theme::text_secondary()
                                } else {
                                    crate::theme::info()
                                };

                                let min_x = x1.min(x2);
                                let max_x = x1.max(x2);
                                let line_bounds = gpui::Bounds {
                                    origin: gpui::point(min_x, y - px(1.0)),
                                    size: gpui::size(max_x - min_x, px(2.0)),
                                };
                                window.paint_quad(gpui::fill(line_bounds, line_color));

                                // Arrow point
                                let arrow_r = px(4.0);
                                let arrow_bounds = gpui::Bounds {
                                    origin: gpui::point(x2 - arrow_r, y - arrow_r),
                                    size: gpui::size(arrow_r * 2.0, arrow_r * 2.0),
                                };
                                window.paint_quad(gpui::fill(arrow_bounds, line_color).corner_radii(arrow_r));
                            }
                        },
                    )
                    .w(px(canvas_w))
                    .h(px(canvas_h)),
                )
                // Participant Header Cards
                .children(layout.participants.into_iter().map(|p| {
                    div()
                        .absolute()
                        .left(px(p.header_bounds.x))
                        .top(px(p.header_bounds.y))
                        .w(px(p.header_bounds.width))
                        .h(px(p.header_bounds.height))
                        .px_3()
                        .rounded_md()
                        .bg(crate::theme::bg_surface())
                        .border_1()
                        .border_color(crate::theme::border())
                        .items_center()
                        .justify_center()
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(crate::theme::text())
                                .child(p.label),
                        )
                }))
                // Message Text Labels
                .children(layout.messages.into_iter().map(|msg| {
                    let min_x = msg.start.x.min(msg.end.x);
                    let span_w = (msg.start.x - msg.end.x).abs();
                    div()
                        .absolute()
                        .left(px(min_x))
                        .top(px(msg.start.y - 18.0))
                        .w(px(span_w))
                        .items_center()
                        .justify_center()
                        .child(
                            div()
                                .px_1p5()
                                .py_0p5()
                                .rounded_sm()
                                .bg(crate::theme::bg_surface_raised())
                                .border_1()
                                .border_color(crate::theme::border())
                                .text_xs()
                                .font_family(crate::fonts::MONO_FAMILY)
                                .text_color(crate::theme::text())
                                .child(msg.text),
                        )
                }))
                // Note boxes
                .children(layout.notes.into_iter().map(|note| {
                    div()
                        .absolute()
                        .left(px(note.bounds.x))
                        .top(px(note.bounds.y))
                        .w(px(note.bounds.width))
                        .h(px(note.bounds.height))
                        .px_2()
                        .py_1()
                        .rounded_md()
                        .bg(crate::theme::warning().opacity(0.14))
                        .border_1()
                        .border_color(crate::theme::warning().opacity(0.35))
                        .text_xs()
                        .text_color(crate::theme::warning())
                        .child(note.text)
                })),
        )
}

#[cfg(feature = "gui")]
fn render_pie_canvas(layout: PieLayout) -> impl IntoElement {
    v_flex()
        .w_full()
        .p_4()
        .gap_3()
        .bg(crate::theme::field_base())
        .children(layout.title.map(|t| {
            div()
                .text_sm()
                .font_weight(FontWeight::BOLD)
                .text_color(crate::theme::text())
                .child(t)
        }))
        // Stacked visual percentage bar
        .child(
            h_flex()
                .w_full()
                .h(px(20.0))
                .rounded_md()
                .overflow_hidden()
                .children(layout.slices.iter().map(|s| {
                    let palette = crate::theme::diagram_palette();
                    let color = palette[s.color_index % palette.len()];
                    div()
                        .h_full()
                        .w(gpui::relative(s.percentage as f32 / 100.0))
                        .bg(color)
                })),
        )
        // Legend items with values and percentages
        .child(
            v_flex()
                .gap_1p5()
                .children(layout.slices.into_iter().map(|s| {
                    let palette = crate::theme::diagram_palette();
                    let color = palette[s.color_index % palette.len()];
                    h_flex()
                        .gap_2()
                        .items_center()
                        .text_xs()
                        .child(
                            div()
                                .size(px(10.0))
                                .rounded_sm()
                                .bg(color),
                        )
                        .child(
                            div()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(crate::theme::text())
                                .child(s.label),
                        )
                        .child(
                            div()
                                .text_color(crate::theme::text_muted())
                                .font_family(crate::fonts::MONO_FAMILY)
                                .child(format!("{:.1}% ({})", s.percentage, s.value)),
                        )
                })),
        )
}

/// Interactive Markdown Image Card with clean fit scaling, dimensions metadata, and external viewer integration.
#[cfg(feature = "gui")]
#[derive(IntoElement)]
pub struct ImageCard {
    pub data: super::plugin::ImageBlockData,
    pub abs_path: std::path::PathBuf,
    pub source_range: Option<std::ops::Range<usize>>,
}

#[cfg(feature = "gui")]
impl ImageCard {
    pub fn new(data: super::plugin::ImageBlockData, abs_path: std::path::PathBuf) -> Self {
        Self {
            data,
            abs_path,
            source_range: None,
        }
    }

    pub fn with_source_range(mut self, source_range: Option<std::ops::Range<usize>>) -> Self {
        self.source_range = source_range;
        self
    }
}

#[cfg(feature = "gui")]
pub(crate) fn image_card_element_hash(
    url: &str,
    abs_path: &std::path::Path,
    source_range: Option<&std::ops::Range<usize>>,
) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    url.hash(&mut hasher);
    abs_path.hash(&mut hasher);
    source_range.hash(&mut hasher);
    hasher.finish()
}

#[cfg(feature = "gui")]
fn normalize_image_card_path(path: &std::path::Path) -> std::path::PathBuf {
    let raw = path.to_string_lossy();
    let is_windows_style = cfg!(windows)
        || raw.starts_with(r"\\")
        || (raw.len() >= 2
            && raw.as_bytes()[0].is_ascii_alphabetic()
            && raw.as_bytes()[1] == b':');
    if is_windows_style {
        std::path::PathBuf::from(crate::sys::normalize_windows_open_target(&raw))
    } else {
        path.to_path_buf()
    }
}

#[cfg(feature = "gui")]
impl RenderOnce for ImageCard {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let abs_path = normalize_image_card_path(&self.abs_path);
        let file_name = abs_path
            .to_string_lossy()
            .rsplit(['/', '\\'])
            .next()
            .filter(|s| !s.is_empty())
            .unwrap_or("image")
            .to_string();

        // Strictly display-only on the GPUI render thread: O(1) in-memory cache lookup,
        // spawning at most one off-thread bounded header probe per image path on cache miss.
        let cached_meta = match super::plugin::lookup_or_mark_image_meta_loading(&abs_path) {
            super::plugin::ImageMetaLookup::Ready(meta) => Some(meta),
            super::plugin::ImageMetaLookup::Loading => None,
            super::plugin::ImageMetaLookup::NeedProbe => {
                let probe_path = abs_path.clone();
                window
                    .spawn(cx, async move |cx| {
                        let probe_for_bg = probe_path.clone();
                        let (dimensions, byte_len) = cx
                            .background_executor()
                            .spawn(async move { super::plugin::probe_image_meta(&probe_for_bg) })
                            .await;
                        super::plugin::store_image_meta(
                            probe_path,
                            super::plugin::ImageMeta {
                                dimensions,
                                byte_len,
                            },
                        );
                        let _ = cx.update(|window, _| {
                            window.refresh();
                        });
                    })
                    .detach();
                None
            }
        };

        let dims = cached_meta.and_then(|m| m.dimensions);
        let size = cached_meta.and_then(|m| m.byte_len);

        let hash = image_card_element_hash(&self.data.url, &abs_path, self.source_range.as_ref());

        let explicit_dims = match (self.data.width, self.data.height) {
            (Some(w), Some(h)) if w > 0.0 && h > 0.0 => Some((w as u32, h as u32)),
            _ => None,
        };
        let display_dims = dims.or(explicit_dims);

        let mut card = v_flex()
            .w_full()
            .max_w_full()
            .min_w_0()
            .my_3()
            .rounded_lg()
            .bg(crate::theme::input_bg())
            .border_1()
            .border_color(crate::theme::border())
            .overflow_hidden();

        // 1. Header Toolbar
        let copy_path = abs_path.display().to_string();
        let open_path_btn = copy_path.clone();
        let open_path_body = copy_path.clone();
        let reveal_path = abs_path.clone();

        let dim_text = match (display_dims, size) {
            (Some((w, h)), Some(bytes)) => {
                Some(format!("{w} × {h} px · {}", super::plugin::format_bytes(bytes)))
            }
            (Some((w, h)), None) => Some(format!("{w} × {h} px")),
            (None, Some(bytes)) => Some(super::plugin::format_bytes(bytes)),
            (None, None) => None,
        };

        let mut left_meta = h_flex()
            .min_w_0()
            .gap_2()
            .items_center()
            .overflow_hidden()
            .child(
                div()
                    .flex_none()
                    .px_2()
                    .py_0p5()
                    .rounded_md()
                    .bg(crate::theme::info().opacity(0.14))
                    .text_color(crate::theme::info())
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .truncate()
                    .child(format!("🖼️ {}", file_name)),
            );
        if let Some(dim_label) = dim_text {
            left_meta = left_meta.child(
                div()
                    .flex_none()
                    .text_xs()
                    .text_color(crate::theme::text_muted())
                    .font_family(crate::fonts::MONO_FAMILY)
                    .child(dim_label),
            );
        }

        let header = h_flex()
            .w_full()
            .min_w_0()
            .px_3()
            .py_1p5()
            .items_center()
            .justify_between()
            .bg(crate::theme::bg_surface())
            .border_b_1()
            .border_color(crate::theme::border())
            .overflow_hidden()
            .child(left_meta)
            .child(
                h_flex()
                    .flex_none()
                    .gap_1()
                    .items_center()
                    .child(
                        div()
                            .id(SharedString::from(format!("img-open-{hash}")))
                            .debug_selector(move || format!("img-open-{hash}"))
                            .px_2()
                            .py_0p5()
                            .rounded_md()
                            .text_xs()
                            .text_color(crate::theme::text_muted())
                            .cursor_pointer()
                            .tooltip(|window, cx| {
                                gpui_component::tooltip::Tooltip::new("Open with default image viewer").build(window, cx)
                            })
                            .hover(|s| s.bg(crate::theme::bg_surface_raised()).text_color(crate::theme::text()))
                            .child("Open")
                            .on_click(move |_, window, cx| {
                                gpui_base::TextSelection::end(window, cx);
                                cx.stop_propagation();
                                crate::sys::open_path_or_url(&open_path_btn);
                            }),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("img-folder-{hash}")))
                            .debug_selector(move || format!("img-folder-{hash}"))
                            .px_2()
                            .py_0p5()
                            .rounded_md()
                            .text_xs()
                            .text_color(crate::theme::text_muted())
                            .cursor_pointer()
                            .tooltip(|window, cx| {
                                gpui_component::tooltip::Tooltip::new("Reveal in file manager").build(window, cx)
                            })
                            .hover(|s| s.bg(crate::theme::bg_surface_raised()).text_color(crate::theme::text()))
                            .child("Folder")
                            .on_click(move |_, window, cx| {
                                gpui_base::TextSelection::end(window, cx);
                                cx.stop_propagation();
                                crate::sys::reveal_in_file_manager(&reveal_path);
                            }),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("img-copy-{hash}")))
                            .px_2()
                            .py_0p5()
                            .rounded_md()
                            .text_xs()
                            .text_color(crate::theme::text_muted())
                            .cursor_pointer()
                            .tooltip(|window, cx| {
                                gpui_component::tooltip::Tooltip::new("Copy absolute path").build(window, cx)
                            })
                            .hover(|s| s.bg(crate::theme::bg_surface_raised()).text_color(crate::theme::text()))
                            .child("Copy")
                            .on_click(move |_, window, cx| {
                                gpui_base::TextSelection::end(window, cx);
                                cx.stop_propagation();
                                crate::sys::copy_to_system_clipboard(&copy_path);
                                cx.write_to_clipboard(gpui::ClipboardItem::new_string(copy_path.clone()));
                            }),
                    ),
            );

        card = card.child(header);

        // 2. Image Viewport Body (Clean Responsive Fit + Click-to-Open)
        let max_height = if let Some(h) = self.data.height {
            h.min(520.0)
        } else if let Some((_, h)) = dims {
            (h as f32).min(520.0)
        } else {
            520.0
        };

        let mut img_elem = gpui::img(abs_path)
            .id(SharedString::from(format!("img-asset-{hash}")))
            .w_full()
            .max_w_full()
            .min_w_0()
            .max_h(px(max_height))
            .rounded_md()
            .object_fit(gpui::ObjectFit::Contain);

        if let Some(w) = self.data.width {
            img_elem = img_elem.max_w(px(w));
        } else if let Some((w, _)) = dims {
            img_elem = img_elem.max_w(px(w as f32));
        }

        let body = v_flex()
            .id(SharedString::from(format!("img-fit-body-{hash}")))
            .debug_selector(move || format!("img-fit-body-{hash}"))
            .w_full()
            .max_w_full()
            .min_w_0()
            .p_3()
            .items_center()
            .justify_center()
            .bg(crate::theme::field_base())
            .overflow_hidden()
            .cursor_pointer()
            .tooltip(|window, cx| {
                gpui_component::tooltip::Tooltip::new("Click to open in default image viewer")
                    .build(window, cx)
            })
            .on_click(move |_, window, cx| {
                gpui_base::TextSelection::end(window, cx);
                cx.stop_propagation();
                crate::sys::open_path_or_url(&open_path_body);
            })
            .child(img_elem);

        card = card.child(body);

        // 3. Caption / Alt Text Footer
        if let Some(caption) = self.data.alt.as_ref().or(self.data.title.as_ref()) {
            if !caption.is_empty() {
                card = card.child(
                    div()
                        .w_full()
                        .px_3()
                        .py_1p5()
                        .border_t_1()
                        .border_color(crate::theme::border())
                        .bg(crate::theme::bg_surface())
                        .text_xs()
                        .text_color(crate::theme::text_secondary())
                        .italic()
                        .child(caption.clone()),
                );
            }
        }

        card
    }
}

#[cfg(all(test, feature = "gui"))]
mod image_card_tests {
    use gpui::{
        div, px, AppContext as _, IntoElement, Modifiers, MouseButton, ParentElement as _, Render,
        Styled as _, TestAppContext, Window,
    };
    use gpui_component::Root;

    struct ImageCardTestView {
        state: gpui::Entity<gpui_component::text::TextViewState>,
    }

    impl Render for ImageCardTestView {
        fn render(
            &mut self,
            _window: &mut Window,
            _cx: &mut gpui::Context<Self>,
        ) -> impl IntoElement {
            div()
                .w(px(720.0))
                .h(px(640.0))
                .p(px(16.0))
                .child(
                    gpui_component::text::TextView::new(&self.state)
                        .selectable(true)
                        .markdown_extensions(crate::mermaid::plugin::chamber_markdown_extensions()),
                )
        }
    }

    #[gpui::test]
    fn image_card_open_folder_and_body_clicks_dispatch_normalized_wsl_paths(
        cx: &mut TestAppContext,
    ) {
        let _guard = crate::theme::lock_obsidian_theme();
        cx.update(gpui_component::init);

        let wsl_root = std::path::PathBuf::from(r"\\wsl.localhost\Ubuntu\home\Jake\dev\hadron");
        crate::theme::set_active_workspace(Some(wsl_root.join(r".hadron\field.jsonl")));
        crate::app::set_link_workspace_path(wsl_root.join(r".hadron\field.jsonl"));

        let url1 = ".hadron/screenshots/paste-01.png";
        let url2 = ".hadron/screenshots/paste-02.png";
        let expected_abs1 = std::path::PathBuf::from(
            r"\\wsl.localhost\Ubuntu\home\Jake\dev\hadron\.hadron\screenshots\paste-01.png",
        );
        let expected_abs2 = std::path::PathBuf::from(
            r"\\wsl.localhost\Ubuntu\home\Jake\dev\hadron\.hadron\screenshots\paste-02.png",
        );

        // Pre-seed in-memory image metadata cache so render does not touch disk and has deterministic height.
        crate::mermaid::plugin::store_image_meta(
            expected_abs1.clone(),
            crate::mermaid::plugin::ImageMeta {
                dimensions: Some((120, 80)),
                byte_len: Some(1024),
            },
        );
        crate::mermaid::plugin::store_image_meta(
            expected_abs2.clone(),
            crate::mermaid::plugin::ImageMeta {
                dimensions: Some((120, 80)),
                byte_len: Some(2048),
            },
        );

        let markdown = format!("![shot 1]({url1})\n\n![shot 2]({url2})");
        let p1_len = format!("![shot 1]({url1})").len();
        let range1 = 0..p1_len;
        let range2 = (p1_len + 2)..markdown.len();
        let hash1 = super::image_card_element_hash(url1, &expected_abs1, Some(&range1));
        let hash2 = super::image_card_element_hash(url2, &expected_abs2, Some(&range2));

        let (_root, vcx) = cx.add_window_view(|window, app| {
            let state = app.new(|cx| {
                gpui_component::text::TextViewState::markdown(&markdown, cx).hit_testable(true)
            });
            let view = app.new(|_| ImageCardTestView { state });
            Root::new(view, window, app)
        });
        vcx.run_until_parked();
        vcx.update(|window, app| {
            let _ = window.draw(app);
        });
        vcx.run_until_parked();

        let open1_sel: &'static str = Box::leak(format!("img-open-{hash1}").into_boxed_str());
        let folder1_sel: &'static str = Box::leak(format!("img-folder-{hash1}").into_boxed_str());
        let body2_sel: &'static str = Box::leak(format!("img-fit-body-{hash2}").into_boxed_str());
        let open1_bounds = vcx
            .debug_bounds(open1_sel)
            .expect("first image card Open button bounds");
        let folder1_bounds = vcx
            .debug_bounds(folder1_sel)
            .expect("first image card Folder button bounds");
        let body2_bounds = vcx
            .debug_bounds(body2_sel)
            .expect("second image card body bounds");

        let capture = crate::sys::TestHostActionCapture::start();
        for bounds in [open1_bounds, folder1_bounds, body2_bounds] {
            let pt = bounds.center();
            vcx.simulate_mouse_down(pt, MouseButton::Left, Modifiers::default());
            vcx.simulate_mouse_up(pt, MouseButton::Left, Modifiers::default());
            vcx.run_until_parked();
        }

        assert_eq!(
            capture.take(),
            vec![
                crate::sys::RecordedHostAction::Open(expected_abs1.display().to_string()),
                crate::sys::RecordedHostAction::Reveal(expected_abs1),
                crate::sys::RecordedHostAction::Open(expected_abs2.display().to_string()),
            ]
        );
    }

    #[gpui::test]
    fn duplicate_image_urls_in_one_message_receive_distinct_clickable_element_ids(
        cx: &mut TestAppContext,
    ) {
        let _guard = crate::theme::lock_obsidian_theme();
        cx.update(gpui_component::init);

        let wsl_root = std::path::PathBuf::from(r"\\wsl.localhost\Ubuntu\home\Jake\dev\hadron");
        crate::theme::set_active_workspace(Some(wsl_root.join(r".hadron\field.jsonl")));
        crate::app::set_link_workspace_path(wsl_root.join(r".hadron\field.jsonl"));

        let url = ".hadron/screenshots/dup-shot.png";
        let expected_abs = std::path::PathBuf::from(
            r"\\wsl.localhost\Ubuntu\home\Jake\dev\hadron\.hadron\screenshots\dup-shot.png",
        );
        crate::mermaid::plugin::store_image_meta(
            expected_abs.clone(),
            crate::mermaid::plugin::ImageMeta {
                dimensions: Some((100, 60)),
                byte_len: Some(512),
            },
        );

        let single = format!("![dup]({url})");
        let markdown = format!("{single}\n\n{single}");
        let range1 = 0..single.len();
        let range2 = (single.len() + 2)..markdown.len();
        let hash1 = super::image_card_element_hash(url, &expected_abs, Some(&range1));
        let hash2 = super::image_card_element_hash(url, &expected_abs, Some(&range2));
        assert_ne!(hash1, hash2, "duplicate image blocks must have distinct hashes");

        let (_root, vcx) = cx.add_window_view(|window, app| {
            let state = app.new(|cx| {
                gpui_component::text::TextViewState::markdown(&markdown, cx).hit_testable(true)
            });
            let view = app.new(|_| ImageCardTestView { state });
            Root::new(view, window, app)
        });
        vcx.run_until_parked();
        vcx.update(|window, app| {
            let _ = window.draw(app);
        });
        vcx.run_until_parked();

        let open1_sel: &'static str = Box::leak(format!("img-open-{hash1}").into_boxed_str());
        let open2_sel: &'static str = Box::leak(format!("img-open-{hash2}").into_boxed_str());
        let b1 = vcx
            .debug_bounds(open1_sel)
            .expect("first duplicate image Open button bounds");
        let b2 = vcx
            .debug_bounds(open2_sel)
            .expect("second duplicate image Open button bounds");
        assert_ne!(b1.origin, b2.origin, "two duplicate image cards must render at distinct positions");

        let capture = crate::sys::TestHostActionCapture::start();
        for bounds in [b1, b2] {
            let pt = bounds.center();
            vcx.simulate_mouse_down(pt, MouseButton::Left, Modifiers::default());
            vcx.simulate_mouse_up(pt, MouseButton::Left, Modifiers::default());
            vcx.run_until_parked();
        }
        assert_eq!(
            capture.take(),
            vec![
                crate::sys::RecordedHostAction::Open(expected_abs.display().to_string()),
                crate::sys::RecordedHostAction::Open(expected_abs.display().to_string()),
            ]
        );
    }
}

