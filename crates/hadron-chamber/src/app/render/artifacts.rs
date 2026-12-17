use super::*;
use gpui_component::{
    ActiveTheme,
    diff::{Diff, DiffFile, DiffHoverHighlight, DiffInlineUnit, DiffMode, DiffParseOptions, DiffState},
};
use hadron_lattice::artifacts::{ArtifactMeta, ArtifactPayload};
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

/// Filter tabs displayed above the Artifact Bus list.
pub(super) const ARTIFACT_KIND_FILTERS: [(&str, Option<&str>); 5] = [
    ("All", None),
    ("Mermaid", Some("mermaid")),
    ("Markdown", Some("markdown")),
    ("Diff", Some("diff")),
    ("OpenAPI", Some("openapi")),
];

/// Classification of a single line inside a `UnifiedDiff` artifact.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum DiffLineKind {
    Header,
    Hunk,
    Added,
    Removed,
    Context,
}

/// Classify a unified diff line for tokenized styling.
pub(super) fn classify_diff_line(line: &str) -> DiffLineKind {
    if line.starts_with("diff --git ")
        || line.starts_with("index ")
        || line.starts_with("--- ")
        || line.starts_with("+++ ")
    {
        DiffLineKind::Header
    } else if line.starts_with("@@ ") {
        DiffLineKind::Hunk
    } else if line.starts_with('+') {
        DiffLineKind::Added
    } else if line.starts_with('-') {
        DiffLineKind::Removed
    } else {
        DiffLineKind::Context
    }
}

/// Parse a `UnifiedDiff` artifact payload into [`DiffFile`] entries for native
/// `gpui_component::diff::Diff` rendering, accepting truncated hunks as a fallback.
/// Returns `None` when the text is empty or not a structured unified patch so the
/// caller falls back cleanly to the tokenized line viewer.
pub(super) fn parse_artifact_unified_diff(diff_text: &str) -> Option<Vec<DiffFile>> {
    let parsed = DiffFile::parse(diff_text)
        .or_else(|_| {
            DiffFile::parse_with(diff_text, DiffParseOptions::new().truncated_hunks(true))
        })
        .ok()?;
    if parsed.is_empty() {
        None
    } else {
        Some(parsed)
    }
}

fn render_fallback_unified_diff(
    diff_text: &str,
    mono_font: gpui::SharedString,
) -> gpui::AnyElement {
    let mut col = v_flex()
        .w_full()
        .min_w_0()
        .rounded_md()
        .bg(theme::input_bg())
        .border_1()
        .border_color(theme::hairline_border())
        .py_1()
        .font_family(mono_font);
    for (line_ix, line) in diff_text.lines().enumerate() {
        let kind = classify_diff_line(line);
        let mut row = div()
            .id(("artifact-diff-line", line_ix))
            .w_full()
            .min_w_0()
            .px_2()
            .py_0p5()
            .text_xs();
        row = match kind {
            DiffLineKind::Header => row
                .bg(theme::bg_elevated())
                .text_color(theme::text())
                .font_weight(gpui::FontWeight::BOLD),
            DiffLineKind::Hunk => row
                .bg(theme::bg_surface_raised())
                .text_color(theme::info()),
            DiffLineKind::Added => row
                .bg(theme::git_added().opacity(0.12))
                .text_color(theme::success()),
            DiffLineKind::Removed => row
                .bg(theme::git_deleted().opacity(0.12))
                .text_color(theme::error()),
            DiffLineKind::Context => row.text_color(theme::text_secondary()),
        };
        col = col.child(row.child(line.to_string()));
    }
    col.into_any_element()
}

/// Render-scoped native `gpui_component::diff::Diff` preview for `ArtifactPayload::UnifiedDiff`.
/// Uses `window.use_keyed_state` keyed by artifact identity and content hash so `DiffState`
/// survives re-renders without adding fields to `Chamber`, and falls back gracefully on
/// raw/non-standard diff snippets.
#[derive(gpui::IntoElement)]
pub(super) struct ArtifactNativeDiffPreview {
    key: SharedString,
    diff_text: String,
    mono_font: SharedString,
}

impl ArtifactNativeDiffPreview {
    pub(super) fn new(
        key: impl Into<SharedString>,
        diff_text: impl Into<String>,
        mono_font: impl Into<SharedString>,
    ) -> Self {
        Self {
            key: key.into(),
            diff_text: diff_text.into(),
            mono_font: mono_font.into(),
        }
    }
}

impl gpui::RenderOnce for ArtifactNativeDiffPreview {
    fn render(self, window: &mut gpui::Window, cx: &mut gpui::App) -> impl IntoElement {
        let Some(files) = parse_artifact_unified_diff(&self.diff_text) else {
            return render_fallback_unified_diff(&self.diff_text, self.mono_font);
        };

        let mut hasher = DefaultHasher::new();
        self.diff_text.hash(&mut hasher);
        let content_hash = hasher.finish();
        let state_key = SharedString::from(format!("artifact-diff-{}-{content_hash:x}", self.key));

        let diff_state = window.use_keyed_state(state_key, cx, |_window, cx| {
            DiffState::new(files, cx).with_inline_unit(Some(DiffInlineUnit::Word))
        });

        let mode = diff_state.read(cx).mode();
        let file_count = diff_state.read(cx).files().len();
        let copy_shortcut = if cfg!(target_os = "macos") {
            "Cmd+C"
        } else {
            "Ctrl+C"
        };

        let state_unified = diff_state.clone();
        let state_split = diff_state.clone();

        let toolbar = h_flex()
            .w_full()
            .min_w_0()
            .flex_wrap()
            .justify_between()
            .items_center()
            .gap_2()
            .child(
                h_flex()
                    .items_center()
                    .gap_1p5()
                    .min_w_0()
                    .child(
                        div()
                            .text_xs()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(theme::text_secondary())
                            .child(if file_count == 1 {
                                "1 file".to_string()
                            } else {
                                format!("{file_count} files")
                            }),
                    )
                    .child(widgets::kbd_hint(copy_shortcut))
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme::text_muted())
                            .child("copy selection"),
                    ),
            )
            .child(
                h_flex()
                    .flex_none()
                    .items_center()
                    .gap_1()
                    .child(
                        widgets::filter_pill(
                            SharedString::from(format!("artifact-diff-unified-{}", self.key)),
                            mode == DiffMode::Unified,
                        )
                        .child("Unified")
                        .on_click(move |_, _, cx| {
                            state_unified.update(cx, |s, cx| s.set_mode(DiffMode::Unified, cx));
                        }),
                    )
                    .child(
                        widgets::filter_pill(
                            SharedString::from(format!("artifact-diff-split-{}", self.key)),
                            mode == DiffMode::Split,
                        )
                        .child("Split")
                        .on_click(move |_, _, cx| {
                            state_split.update(cx, |s, cx| s.set_mode(DiffMode::Split, cx));
                        }),
                    ),
            );

        v_flex()
            .w_full()
            .min_w_0()
            .gap_2()
            .child(toolbar)
            .child(
                Diff::new(&diff_state)
                    .w_full()
                    .min_w_0()
                    .h(px(420.0))
                    .bg(theme::bg_surface())
                    .rounded_md()
                    .border_1()
                    .border_color(theme::hairline_border())
                    .hover_highlight(DiffHoverHighlight::Both)
                    .sticky_header(true)
                    .syntax_highlight(true)
                    .render_header_prefix(|file, _window, _cx| {
                        gpui::img(crate::symbols::file_icon_path(file.path().as_ref()))
                            .size_3p5()
                            .flex_none()
                    }),
            )
            .into_any_element()
    }
}

/// Filter artifact metadata entries by optional kind string (case-insensitive).
pub(super) fn filter_artifacts<'a>(
    artifacts: &'a [ArtifactMeta],
    kind_filter: Option<&str>,
) -> Vec<&'a ArtifactMeta> {
    let Some(kind) = kind_filter.filter(|k| !k.is_empty()) else {
        return artifacts.iter().collect();
    };
    artifacts
        .iter()
        .filter(|a| a.kind.eq_ignore_ascii_case(kind))
        .collect()
}

/// Filter artifact metadata entries by optional kind string and optional search query
/// (trimmed, case-insensitive) across `id`, `author`, `kind`, and `file_name`.
pub(super) fn filter_artifacts_with_query<'a>(
    artifacts: &'a [ArtifactMeta],
    kind_filter: Option<&str>,
    query: &str,
) -> Vec<&'a ArtifactMeta> {
    let q = query.trim().to_lowercase();
    filter_artifacts(artifacts, kind_filter)
        .into_iter()
        .filter(|a| {
            if q.is_empty() {
                return true;
            }
            a.id.to_lowercase().contains(&q)
                || a.author.to_lowercase().contains(&q)
                || a.kind.to_lowercase().contains(&q)
                || a.file_name.to_lowercase().contains(&q)
        })
        .collect()
}

/// Format an [`ArtifactPayload`] as plain copyable text.
pub(super) fn format_artifact_raw_text(payload: &ArtifactPayload) -> String {
    match payload {
        ArtifactPayload::Markdown(s)
        | ArtifactPayload::DiagramMermaid(s)
        | ArtifactPayload::UnifiedDiff(s) => s.clone(),
        ArtifactPayload::OpenApiJson(val) => {
            serde_json::to_string_pretty(val).unwrap_or_else(|_| val.to_string())
        }
    }
}

/// Wrap raw Mermaid diagram source in a safe fenced `mermaid` block for `TextView::markdown`.
pub(super) fn format_mermaid_markdown(source: &str) -> String {
    let trimmed = source.trim();
    let inner = if let Some(rest) = trimmed.strip_prefix("```mermaid") {
        rest.trim_start_matches(['\r', '\n'])
            .strip_suffix("```")
            .map(str::trim_end)
            .unwrap_or(trimmed)
    } else {
        trimmed
    };

    let mut max_run = 0usize;
    let mut cur_run = 0usize;
    for ch in inner.chars() {
        if ch == '`' {
            cur_run += 1;
            max_run = max_run.max(cur_run);
        } else {
            cur_run = 0;
        }
    }
    let fence = "`".repeat((max_run + 1).max(3));
    format!("{fence}mermaid\n{inner}\n{fence}")
}

/// Human-readable short badge label for an artifact kind.
pub(super) fn artifact_kind_label(kind: &str) -> &'static str {
    if kind.eq_ignore_ascii_case("mermaid") {
        "Mermaid"
    } else if kind.eq_ignore_ascii_case("openapi") {
        "OpenAPI"
    } else if kind.eq_ignore_ascii_case("diff") {
        "Diff"
    } else if kind.eq_ignore_ascii_case("markdown") {
        "Markdown"
    } else {
        "Artifact"
    }
}

/// Theme-aware badge accent color for an artifact kind.
pub(super) fn artifact_kind_badge_color(kind: &str) -> gpui::Rgba {
    if kind.eq_ignore_ascii_case("mermaid") {
        theme::accent()
    } else if kind.eq_ignore_ascii_case("openapi") {
        theme::info()
    } else if kind.eq_ignore_ascii_case("diff") {
        theme::warning()
    } else if kind.eq_ignore_ascii_case("markdown") {
        theme::success()
    } else {
        theme::text_muted()
    }
}

impl Chamber {
    /// Renders the interactive Artifact Bus drawer strictly from in-memory cached state.
    pub(super) fn render_artifacts_rail(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let all_artifacts = &self.cached_artifacts;
        let trimmed_query = self.artifact_filter_query.trim().to_string();
        let has_query = !trimmed_query.is_empty();
        let filtered = filter_artifacts_with_query(
            all_artifacts,
            self.artifact_kind_filter.as_deref(),
            &trimmed_query,
        );
        let has_selection = self.selected_artifact_id.is_some();

        let count_text = if self.artifact_kind_filter.is_some() || has_query {
            format!("{} / {} artifacts", filtered.len(), all_artifacts.len())
        } else {
            format!("{} artifacts", all_artifacts.len())
        };

        let header = h_flex()
            .w_full()
            .flex_shrink_0()
            .justify_between()
            .items_center()
            .gap_2()
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(
                        div()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_sm()
                            .text_color(theme::text())
                            .child("Shared Artifact Bus"),
                    ),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(theme::text_muted())
                    .child(count_text),
            );

        let search_bar = h_flex()
            .w_full()
            .min_w_0()
            .flex_shrink_0()
            .items_center()
            .gap_1p5()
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
                    .child(Input::new(&self.artifact_filter_input).xsmall().w_full()),
            )
            .when(has_query, |row| {
                row.child(
                    widgets::chip_button("artifact-filter-clear")
                        .px_1p5()
                        .py_0p5()
                        .tooltip(|window, cx| {
                            Tooltip::new("Clear artifact search").build(window, cx)
                        })
                        .child(Icon::new(IconName::Close).xsmall())
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.artifact_filter_input
                                .update(cx, |s, cx| s.set_value("", window, cx));
                            this.artifact_filter_query.clear();
                            cx.notify();
                        })),
                )
            });

        let mut filter_bar = h_flex().w_full().flex_shrink_0().gap_1().flex_wrap();
        for (ix, (label, kind_opt)) in ARTIFACT_KIND_FILTERS.iter().enumerate() {
            let is_active = self.artifact_kind_filter.as_deref() == *kind_opt;
            let next_filter = kind_opt.map(str::to_string);
            filter_bar = filter_bar.child(
                widgets::filter_pill(("artifact-kind-filter", ix), is_active)
                    .child(*label)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.artifact_kind_filter = next_filter.clone();
                        cx.notify();
                    })),
            );
        }

        let list_section: gpui::AnyElement = if all_artifacts.is_empty() {
            widgets::empty_state(
                Some(IconName::Inbox),
                "No Shared Artifacts",
                "No typed artifacts published yet. Quarks can publish diagrams, markdown, OpenAPI contracts, and diffs via `hadron_forge_artifact_publish`.",
            )
            .flex_shrink_0()
            .into_any_element()
        } else if filtered.is_empty() {
            widgets::empty_state(
                Some(IconName::Search),
                "No Matching Artifacts",
                "No artifacts match this filter.",
            )
            .flex_shrink_0()
            .child(
                widgets::chip_button("artifact-filter-reset-btn")
                    .mt_1()
                    .bg(theme::accent_soft())
                    .border_color(theme::accent().opacity(0.45))
                    .text_color(theme::accent())
                    .child("Show All")
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.artifact_kind_filter = None;
                        this.artifact_filter_query.clear();
                        this.artifact_filter_input
                            .update(cx, |s, cx| s.set_value("", window, cx));
                        cx.notify();
                    })),
            )
            .into_any_element()
        } else {
            let cards = v_flex()
                .w_full()
                .gap_1p5()
                .children(
                    filtered
                        .iter()
                        .enumerate()
                        .map(|(ix, a)| self.render_artifact_card(ix, a, cx)),
                );

            let mut scroll_box = div()
                .id("artifacts-list-scroll")
                .w_full()
                .overflow_y_scroll()
                .track_scroll(&self.artifact_list_scroll)
                .child(cards);
            if has_selection {
                scroll_box = scroll_box.max_h(px(190.0));
            } else {
                scroll_box = scroll_box.flex_1().min_h_0().max_h(px(640.0));
            }

            let mut wrapper = div().relative().w_full();
            if !has_selection {
                wrapper = wrapper.flex_1().min_h_0();
            } else {
                wrapper = wrapper.flex_shrink_0();
            }
            wrapper
                .child(scroll_box)
                .child(
                    div().absolute().top_0().bottom_0().right_0().child(
                        Scrollbar::vertical(&self.artifact_list_scroll)
                            .mode(ScrollbarMode::Hover),
                    ),
                )
                .into_any_element()
        };

        let mut root = v_flex()
            .flex_1()
            .min_h_0()
            .w_full()
            .p_3()
            .gap_2p5()
            .child(header)
            .child(search_bar)
            .child(filter_bar)
            .child(list_section);

        if let Some(selected_id) = self.selected_artifact_id.as_deref() {
            root = root.child(self.render_artifact_preview(selected_id, cx));
        }

        root
    }

    fn render_artifact_card(
        &self,
        ix: usize,
        artifact: &ArtifactMeta,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let is_selected = self.selected_artifact_id.as_deref() == Some(artifact.id.as_str());
        let badge_color = artifact_kind_badge_color(&artifact.kind);
        let badge_label = artifact_kind_label(&artifact.kind);
        let artifact_id = artifact.id.clone();

        h_flex()
            .id(("artifact-card", ix))
            .w_full()
            .px_2p5()
            .py_2()
            .rounded_md()
            .cursor_pointer()
            .bg(if is_selected {
                Hsla::from(theme::bg_elevated())
            } else {
                theme::glass_card()
            })
            .border_1()
            .border_color(if is_selected {
                theme::accent().into()
            } else {
                theme::hairline_border()
            })
            .hover(|s| s.bg(theme::surface_hover()))
            .justify_between()
            .items_center()
            .gap_2()
            .on_click(cx.listener(move |this, _, _, cx| {
                this.select_artifact(artifact_id.clone(), cx);
            }))
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_2()
                    .items_center()
                    .child(
                        div()
                            .flex_shrink_0()
                            .px_1p5()
                            .py_0p5()
                            .rounded_sm()
                            .bg(badge_color.opacity(0.16))
                            .text_xs()
                            .font_weight(gpui::FontWeight::BOLD)
                            .text_color(badge_color)
                            .child(badge_label),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_xs()
                                    .text_color(theme::text())
                                    .truncate()
                                    .child(artifact.id.clone()),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme::text_muted())
                                    .truncate()
                                    .child(format!("by {}", artifact.author)),
                            ),
                    ),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .text_xs()
                    .text_color(theme::text_muted())
                    .child(artifact.created_at.chars().take(10).collect::<String>()),
            )
    }

    fn render_artifact_preview(
        &self,
        selected_id: &str,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let mono_font = cx.theme().mono_font_family.clone();
        let copy_payload = self
            .selected_artifact_payload
            .as_ref()
            .and_then(|res| res.as_ref().ok())
            .map(|(_, payload)| format_artifact_raw_text(payload));
        let copy_id = selected_id.to_string();

        let (meta_line, kind_badge) = match &self.selected_artifact_payload {
            Some(Ok((meta, _))) => (
                format!(
                    "by {} · {}",
                    meta.author,
                    meta.created_at.chars().take(19).collect::<String>()
                ),
                Some((
                    artifact_kind_label(&meta.kind),
                    artifact_kind_badge_color(&meta.kind),
                )),
            ),
            Some(Err(_)) => ("Preview unavailable".to_string(), None),
            None => ("Loading preview…".to_string(), None),
        };

        let mut header = h_flex()
            .w_full()
            .flex_shrink_0()
            .px_3()
            .py_2()
            .justify_between()
            .items_center()
            .gap_2()
            .bg(theme::bg_elevated())
            .border_b_1()
            .border_color(theme::hairline_border())
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_0p5()
                    .child(
                        h_flex()
                            .items_center()
                            .gap_1p5()
                            .min_w_0()
                            .when_some(kind_badge, |row, (label, color)| {
                                row.child(
                                    div()
                                        .flex_shrink_0()
                                        .px_1p5()
                                        .py_0p5()
                                        .rounded_sm()
                                        .bg(color.opacity(0.16))
                                        .text_xs()
                                        .font_weight(gpui::FontWeight::BOLD)
                                        .text_color(color)
                                        .child(label),
                                )
                            })
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_xs()
                                    .font_weight(gpui::FontWeight::BOLD)
                                    .text_color(theme::text())
                                    .truncate()
                                    .child(selected_id.to_string()),
                            ),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme::text_muted())
                            .truncate()
                            .child(meta_line),
                    ),
            );

        let mut actions = h_flex().flex_shrink_0().items_center().gap_1p5();
        if let Some(raw_text) = copy_payload {
            let chamber = cx.entity();
            let clip_id = SharedString::from(format!("artifact-copy-btn-{copy_id}"));
            actions = actions.child(
                div()
                    .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        gpui_component::clipboard::Clipboard::new(clip_id)
                            .label("Copy")
                            .tooltip("Copy raw artifact to clipboard")
                            .value(raw_text)
                            .on_copied(move |copied, _window, cx| {
                                crate::sys::copy_to_system_clipboard(copied.as_ref());
                                let _ = chamber.update(cx, |this, cx| {
                                    this.show_toast(
                                        ToastKind::Info,
                                        format!("Copied `{copy_id}` to clipboard"),
                                        Some(3),
                                        cx,
                                    );
                                });
                            }),
                    ),
            );
        }
        actions = actions
            .child(
                widgets::chip_button("artifact-delete-btn")
                    .py_1()
                    .bg(theme::error().opacity(0.14))
                    .border_color(theme::error().opacity(0.45))
                    .text_color(theme::error())
                    .hover(|s| s.bg(theme::error().opacity(0.24)))
                    .child("Delete")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.delete_selected_artifact(cx);
                    })),
            )
            .child(
                widgets::chip_button("artifact-close-preview-btn")
                    .px_1p5()
                    .py_1()
                    .tooltip(|window, cx| Tooltip::new("Close preview").build(window, cx))
                    .child(Icon::new(IconName::Close).xsmall())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.artifact_load_seq = this.artifact_load_seq.wrapping_add(1);
                        this.selected_artifact_id = None;
                        this.selected_artifact_payload = None;
                        cx.notify();
                    })),
            );
        header = header.child(actions);

        let body: gpui::AnyElement = match &self.selected_artifact_payload {
            None => div()
                .p_3()
                .text_xs()
                .text_color(theme::text_muted())
                .child(format!("Loading artifact `{selected_id}`…"))
                .into_any_element(),
            Some(Err(err)) => div()
                .p_3()
                .rounded_md()
                .bg(theme::error().opacity(0.12))
                .border_1()
                .border_color(theme::error().opacity(0.4))
                .text_xs()
                .text_color(theme::error())
                .child(format!("Failed to load artifact: {err}"))
                .into_any_element(),
            Some(Ok((meta, payload))) => match payload {
                ArtifactPayload::DiagramMermaid(source) => {
                    let md = format_mermaid_markdown(source);
                    div()
                        .id(SharedString::from(format!(
                            "artifact-mermaid-wrap-{}-{}",
                            meta.id, meta.created_at
                        )))
                        .w_full()
                        .min_w_0()
                        .text_size(px(self.prefs.ui_font_size.unwrap_or(14.0)))
                        .line_height(gpui::relative(1.5))
                        .child(
                            gpui_component::text::TextView::markdown(
                                SharedString::from(format!(
                                    "artifact-mermaid-{}-{}",
                                    meta.id, meta.created_at
                                )),
                                md,
                            )
                            .selectable(true)
                            .style(widgets::markdown_style(
                                self.prefs.ui_font_size,
                                self.prefs.code_block_word_wrap,
                            ))
                            .markdown_extensions(
                                crate::mermaid::plugin::chamber_markdown_extensions(),
                            )
                            .on_link_click(crate::app::handle_chat_link_click),
                        )
                        .into_any_element()
                }
                ArtifactPayload::Markdown(md) => div()
                    .id(SharedString::from(format!(
                        "artifact-md-wrap-{}-{}",
                        meta.id, meta.created_at
                    )))
                    .w_full()
                    .min_w_0()
                    .text_size(px(self.prefs.ui_font_size.unwrap_or(14.0)))
                    .line_height(gpui::relative(1.5))
                    .child(
                        gpui_component::text::TextView::markdown(
                            SharedString::from(format!(
                                "artifact-md-{}-{}",
                                meta.id, meta.created_at
                            )),
                            md.clone(),
                        )
                        .selectable(true)
                        .style(widgets::markdown_style(
                            self.prefs.ui_font_size,
                            self.prefs.code_block_word_wrap,
                        ))
                        .markdown_extensions(
                            crate::mermaid::plugin::chamber_markdown_extensions(),
                        )
                        .on_link_click(crate::app::handle_chat_link_click),
                    )
                    .into_any_element(),
                ArtifactPayload::UnifiedDiff(diff_text) => ArtifactNativeDiffPreview::new(
                    format!("{}-{}", meta.id, meta.created_at),
                    diff_text.clone(),
                    mono_font,
                )
                .into_any_element(),
                ArtifactPayload::OpenApiJson(val) => {
                    let pretty = format_artifact_raw_text(&ArtifactPayload::OpenApiJson(val.clone()));
                    let mut col = v_flex()
                        .w_full()
                        .min_w_0()
                        .p_2()
                        .rounded_md()
                        .bg(theme::input_bg())
                        .border_1()
                        .border_color(theme::hairline_border())
                        .font_family(mono_font);
                    for (line_ix, line) in pretty.lines().enumerate() {
                        col = col.child(
                            div()
                                .id(("artifact-json-line", line_ix))
                                .w_full()
                                .min_w_0()
                                .text_xs()
                                .child(crate::syntax::highlight_code_line_element(
                                    line,
                                    Some("openapi.json"),
                                )),
                        );
                    }
                    col.into_any_element()
                }
            },
        };

        v_flex()
            .flex_1()
            .min_h_0()
            .w_full()
            .rounded_lg()
            .bg(theme::glass_card())
            .border_1()
            .border_color(theme::hairline_border())
            .overflow_hidden()
            .child(header)
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .child(
                        div()
                            .id("artifact-preview-scroll")
                            .size_full()
                            .max_h(px(640.0))
                            .overflow_y_scroll()
                            .track_scroll(&self.artifact_preview_scroll)
                            .p_3()
                            .child(body),
                    )
                    .child(
                        div().absolute().top_0().bottom_0().right_0().child(
                            Scrollbar::vertical(&self.artifact_preview_scroll)
                                .mode(ScrollbarMode::Always),
                        ),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_meta(id: &str, kind: &str) -> ArtifactMeta {
        ArtifactMeta {
            id: id.to_string(),
            author: "@orchestrator".to_string(),
            kind: kind.to_string(),
            created_at: "2026-12-08T19:00:00Z".to_string(),
            file_name: format!("{id}.json"),
        }
    }

    #[test]
    fn test_filter_artifacts_by_kind() {
        let items = vec![
            sample_meta("arch-flow", "mermaid"),
            sample_meta("spec-doc", "markdown"),
            sample_meta("api-v1", "openapi"),
            sample_meta("fix-patch", "diff"),
        ];

        assert_eq!(filter_artifacts(&items, None).len(), 4);
        assert_eq!(filter_artifacts(&items, Some("")).len(), 4);

        let mermaid = filter_artifacts(&items, Some("mermaid"));
        assert_eq!(mermaid.len(), 1);
        assert_eq!(mermaid[0].id, "arch-flow");

        let upper_openapi = filter_artifacts(&items, Some("OpenAPI"));
        assert_eq!(upper_openapi.len(), 1);
        assert_eq!(upper_openapi[0].id, "api-v1");

        assert!(filter_artifacts(&items, Some("unknown")).is_empty());
    }

    #[test]
    fn test_format_artifact_raw_text_and_mermaid_fencing() {
        let md = ArtifactPayload::Markdown("# Heading\nBody".to_string());
        assert_eq!(format_artifact_raw_text(&md), "# Heading\nBody");

        let diff = ArtifactPayload::UnifiedDiff("+added\n-removed".to_string());
        assert_eq!(format_artifact_raw_text(&diff), "+added\n-removed");

        let openapi = ArtifactPayload::OpenApiJson(serde_json::json!({
            "openapi": "3.1.0",
            "info": { "title": "Hadron", "version": "1.0.0" }
        }));
        let pretty = format_artifact_raw_text(&openapi);
        assert!(pretty.contains('\n'), "OpenAPI JSON must be pretty-printed");
        assert!(pretty.contains("\"openapi\": \"3.1.0\""));

        let raw_mermaid = ArtifactPayload::DiagramMermaid("flowchart LR\n  A --> B".to_string());
        assert_eq!(
            format_artifact_raw_text(&raw_mermaid),
            "flowchart LR\n  A --> B"
        );
        assert_eq!(
            format_mermaid_markdown("flowchart LR\n  A --> B"),
            "```mermaid\nflowchart LR\n  A --> B\n```"
        );
        assert_eq!(
            format_mermaid_markdown("```mermaid\ngraph TD\n  X-->Y\n```"),
            "```mermaid\ngraph TD\n  X-->Y\n```"
        );
        assert_eq!(
            format_mermaid_markdown("graph TD\n  A[\"```code```\"]-->B"),
            "````mermaid\ngraph TD\n  A[\"```code```\"]-->B\n````"
        );
    }

    #[test]
    fn test_classify_diff_line() {
        assert_eq!(
            classify_diff_line("diff --git a/foo.rs b/foo.rs"),
            DiffLineKind::Header
        );
        assert_eq!(
            classify_diff_line("index 1234567..89abcdef 100644"),
            DiffLineKind::Header
        );
        assert_eq!(classify_diff_line("--- a/foo.rs"), DiffLineKind::Header);
        assert_eq!(classify_diff_line("+++ b/foo.rs"), DiffLineKind::Header);
        assert_eq!(
            classify_diff_line("@@ -10,4 +10,6 @@ fn demo()"),
            DiffLineKind::Hunk
        );
        assert_eq!(classify_diff_line("+    let x = 1;"), DiffLineKind::Added);
        assert_eq!(classify_diff_line("-    let x = 0;"), DiffLineKind::Removed);
        assert_eq!(classify_diff_line("     let y = 2;"), DiffLineKind::Context);
    }

    #[test]
    fn test_artifact_kind_labels_and_badge_colors() {
        let _guard = theme::lock_obsidian_theme();
        assert_eq!(artifact_kind_label("mermaid"), "Mermaid");
        assert_eq!(artifact_kind_label("OpenAPI"), "OpenAPI");
        assert_eq!(artifact_kind_label("diff"), "Diff");
        assert_eq!(artifact_kind_label("markdown"), "Markdown");
        assert_eq!(artifact_kind_label("other"), "Artifact");

        assert_eq!(artifact_kind_badge_color("mermaid"), theme::accent());
        assert_eq!(artifact_kind_badge_color("openapi"), theme::info());
        assert_eq!(artifact_kind_badge_color("diff"), theme::warning());
        assert_eq!(artifact_kind_badge_color("markdown"), theme::success());
        assert_eq!(artifact_kind_badge_color("other"), theme::text_muted());
    }

    #[test]
    fn test_filter_artifacts_with_query() {
        let mut a1 = sample_meta("arch-flow", "mermaid");
        a1.author = "@architect".to_string();
        let mut a2 = sample_meta("spec-doc", "markdown");
        a2.author = "@Antigravity".to_string();
        let mut a3 = sample_meta("api-v1", "openapi");
        a3.author = "@architect".to_string();
        a3.file_name = "openapi-spec.json".to_string();

        let items = vec![a1, a2, a3];

        assert_eq!(filter_artifacts_with_query(&items, None, "  ").len(), 3);
        assert_eq!(
            filter_artifacts_with_query(&items, None, "ARCH-FLOW")
                .iter()
                .map(|a| a.id.as_str())
                .collect::<Vec<_>>(),
            vec!["arch-flow"]
        );
        assert_eq!(
            filter_artifacts_with_query(&items, None, "antigravity")
                .iter()
                .map(|a| a.id.as_str())
                .collect::<Vec<_>>(),
            vec!["spec-doc"]
        );
        assert_eq!(
            filter_artifacts_with_query(&items, None, "openapi-spec")
                .iter()
                .map(|a| a.id.as_str())
                .collect::<Vec<_>>(),
            vec!["api-v1"]
        );
        // Combined with kind filter
        assert_eq!(
            filter_artifacts_with_query(&items, Some("mermaid"), "@architect")
                .iter()
                .map(|a| a.id.as_str())
                .collect::<Vec<_>>(),
            vec!["arch-flow"]
        );
        assert!(filter_artifacts_with_query(&items, Some("diff"), "@architect").is_empty());
    }

    #[test]
    fn test_artifacts_empty_state_is_top_aligned_without_centering_wrapper() {
        let src = include_str!("artifacts.rs");
        let prod = src.split("#[cfg(test)]").next().unwrap_or(src);
        let rail_fn = prod
            .split("fn render_artifacts_rail(")
            .nth(1)
            .and_then(|s| s.split("fn render_artifact_card(").next())
            .expect("render_artifacts_rail must exist in production code");

        let empty_branch = rail_fn
            .split("if all_artifacts.is_empty() {")
            .nth(1)
            .and_then(|s| s.split("} else if filtered.is_empty()").next())
            .expect("all_artifacts.is_empty() branch must exist");

        assert!(
            empty_branch.contains("widgets::empty_state("),
            "No Shared Artifacts state must route through SSOT widgets::empty_state"
        );
        assert!(
            empty_branch.contains(".flex_shrink_0()"),
            "No Shared Artifacts empty state must stay top-aligned with .flex_shrink_0()"
        );
        assert!(
            !empty_branch.contains(".justify_center()")
                && !empty_branch.contains(".items_center()")
                && !empty_branch.contains(".flex_1()"),
            "No Shared Artifacts empty state must not wrap empty_state in a centered flex_1 container"
        );
    }

    #[test]
    fn test_parse_artifact_unified_diff_structured_and_fallback() {
        let patch = "\
diff --git a/src/lib.rs b/src/lib.rs
index 1111111..2222222 100644
--- a/src/lib.rs
+++ b/src/lib.rs
@@ -1,3 +1,4 @@
 pub fn greet() {
-    println!(\"old\");
+    println!(\"new\");
+    println!(\"extra\");
 }
";
        let files = parse_artifact_unified_diff(patch).expect("valid git patch must parse");
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].path().as_ref(), "src/lib.rs");

        // Truncated hunk fallback still parses cleanly.
        let truncated = "\
--- a/src/demo.rs
+++ b/src/demo.rs
@@ -1,10 +1,11 @@
 let a = 1;
+let b = 2;
";
        let truncated_files =
            parse_artifact_unified_diff(truncated).expect("truncated hunk must parse via fallback");
        assert_eq!(truncated_files.len(), 1);

        // Non-standard bare lines and empty input return None so fallback line viewer activates.
        assert!(parse_artifact_unified_diff("").is_none());
        assert!(parse_artifact_unified_diff("+added\n-removed").is_none());
    }

    #[gpui::test]
    fn artifact_native_diff_preview_renders_unified_split_and_fallback(
        cx: &mut gpui::TestAppContext,
    ) {
        use gpui::{Context, Render, Window};

        const SAMPLE_PATCH: &str = "\
diff --git a/crates/demo/src/main.rs b/crates/demo/src/main.rs
--- a/crates/demo/src/main.rs
+++ b/crates/demo/src/main.rs
@@ -1,3 +1,3 @@
 fn main() {
-    println!(\"before\");
+    println!(\"after\");
 }
";

        struct ArtifactDiffHarness {
            patch: String,
            fallback: String,
        }

        impl Render for ArtifactDiffHarness {
            fn render(
                &mut self,
                _window: &mut Window,
                cx: &mut Context<Self>,
            ) -> impl IntoElement {
                let mono = cx.theme().mono_font_family.clone();
                v_flex()
                    .w(px(640.0))
                    .h(px(600.0))
                    .gap_2()
                    .child(ArtifactNativeDiffPreview::new(
                        "demo-patch",
                        self.patch.clone(),
                        mono.clone(),
                    ))
                    .child(ArtifactNativeDiffPreview::new(
                        "demo-raw",
                        self.fallback.clone(),
                        mono,
                    ))
            }
        }

        let _guard = theme::lock_obsidian_theme();
        cx.update(gpui_component::init);

        let (_view, vcx) = cx.add_window_view(|_window, _cx| ArtifactDiffHarness {
            patch: SAMPLE_PATCH.to_string(),
            fallback: "+added line\n-removed line".to_string(),
        });
        vcx.refresh().expect("refresh ArtifactDiffHarness");

        // Verify DiffState supports switching between Unified and Split modes cleanly.
        let files = parse_artifact_unified_diff(SAMPLE_PATCH).unwrap();
        let state = cx.new(|cx| DiffState::new(files, cx));
        assert_eq!(cx.read_entity(&state, |s, _| s.mode()), DiffMode::Unified);
        cx.update_entity(&state, |s, cx| s.set_mode(DiffMode::Split, cx));
        assert_eq!(cx.read_entity(&state, |s, _| s.mode()), DiffMode::Split);

        // Verify production wiring in artifacts.rs.
        let prod = include_str!("artifacts.rs")
            .split("\n#[cfg(test)]")
            .next()
            .unwrap_or("");
        assert!(prod.contains("ArtifactNativeDiffPreview::new("));
        assert!(prod.contains("gpui_component::clipboard::Clipboard::new("));
        assert!(prod.contains("widgets::empty_state("));
    }
}
