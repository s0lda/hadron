//! Native `MarkdownPlugin` for distinct elevated callout cards and GitHub-style alerts.
//!
//! Visually distinct from flat left-bar Gluon system notices: renders an elevated rounded card
//! (`rounded_lg`, 4-sided tinted border, subtle tinted surface over `theme::input_bg()`, compact
//! header bar with colored indicator dot + variant/custom title, and padded Markdown body via
//! non-recursive `TextView::markdown`).
//!
//! Supported syntaxes:
//! - Concise semantic fences: ` ```note `, ` ```info `, ` ```tip `, ` ```warning ` / ` ```warn `,
//!   ` ```danger ` / ` ```error ` / ` ```caution `, ` ```success `, ` ```important `
//! - Prefixed ` ```style-* ` and ` ```callout-* ` fences (semantic + color variants: `red`,
//!   `amber`/`yellow`/`orange`, `green`, `blue`, `purple`/`violet`, `cyan`/`teal`, `pink`,
//!   `gray`/`grey`/`muted`, `accent`) with optional custom title on the fence info line
//! - GitHub-style alert blockquotes: `> [!NOTE]`, `> [!TIP]`, `> [!IMPORTANT]`,
//!   `> [!WARNING]`, `> [!CAUTION]`, `> [!DANGER]`

use std::hash::{Hash as _, Hasher as _};

use gpui::{
    div, hsla, px, App, FontWeight, Hsla, InteractiveElement as _, IntoElement,
    ParentElement as _, SharedString, Styled as _, Window,
};
use gpui_component::text::{
    markdown_ast, MarkdownNode, MarkdownParseContext, MarkdownPlugin, TextView,
};
use gpui_component::{h_flex, v_flex};

pub use crate::syntax::{
    extract_gfm_alert_from_blockquote_source, parse_callout_fence_lang, CalloutVariant,
};

const STYLE_BLOCK_NODE_NAME: &str = "style-block";

/// Parsed payload for an elevated callout card.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StyleBlockData {
    pub variant: CalloutVariant,
    pub title: Option<String>,
    pub body: String,
}

/// Resolved polarity-aware colors for a [`CalloutVariant`] card.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StyleBlockPalette {
    pub accent: Hsla,
    pub card_bg: Hsla,
    pub border: Hsla,
    pub header_bg: Hsla,
    pub header_border: Hsla,
    pub title_fg: Hsla,
}

/// Computes dark- and Daylight-light-theme-aware colors for a [`CalloutVariant`].
///
/// Note: `gpui::hsla` expects normalized `0.0..=1.0` hue values (`degrees / 360.0`), never raw degrees.
pub fn palette_for_variant(variant: CalloutVariant) -> StyleBlockPalette {
    let is_dark = crate::theme::is_dark();
    let accent = match variant {
        CalloutVariant::Danger => Hsla::from(crate::theme::error()),
        CalloutVariant::Warning => Hsla::from(crate::theme::warning()),
        CalloutVariant::Success => Hsla::from(crate::theme::success()),
        CalloutVariant::Note | CalloutVariant::Info => Hsla::from(crate::theme::link()),
        CalloutVariant::Tip => {
            if is_dark {
                hsla(176.0 / 360.0, 0.65, 0.52, 1.0)
            } else {
                hsla(176.0 / 360.0, 0.72, 0.32, 1.0)
            }
        }
        CalloutVariant::Important => {
            if is_dark {
                hsla(271.0 / 360.0, 0.76, 0.68, 1.0)
            } else {
                hsla(271.0 / 360.0, 0.65, 0.44, 1.0)
            }
        }
        CalloutVariant::Pink => {
            if is_dark {
                hsla(330.0 / 360.0, 0.78, 0.66, 1.0)
            } else {
                hsla(330.0 / 360.0, 0.70, 0.44, 1.0)
            }
        }
        CalloutVariant::Gray => Hsla::from(crate::theme::text_muted()),
        CalloutVariant::Accent => Hsla::from(crate::theme::accent()),
    };

    let (bg_alpha, border_alpha, header_bg_alpha, header_border_alpha) = if is_dark {
        (0.07, 0.42, 0.14, 0.26)
    } else {
        (0.06, 0.46, 0.12, 0.24)
    };

    StyleBlockPalette {
        accent,
        card_bg: accent.opacity(bg_alpha),
        border: accent.opacity(border_alpha),
        header_bg: accent.opacity(header_bg_alpha),
        header_border: accent.opacity(header_border_alpha),
        title_fg: accent,
    }
}

/// Convert a fenced `Code` AST node into a `StyleBlockData` payload if its language tag names a callout.
pub(crate) fn parse_code_callout(code: &markdown_ast::Code) -> Option<StyleBlockData> {
    let variant = code.lang.as_deref().and_then(parse_callout_fence_lang)?;
    let title = code
        .meta
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let body = crate::syntax::annotate_bare_code_fences(&code.value);
    Some(StyleBlockData {
        variant,
        title,
        body,
    })
}

/// Convert raw Markdown blockquote source into a `StyleBlockData` payload if it is a GFM alert.
pub(crate) fn parse_blockquote_callout(source: &str) -> Option<StyleBlockData> {
    let (variant, title, raw_body) = extract_gfm_alert_from_blockquote_source(source)?;
    let body = crate::syntax::annotate_bare_code_fences(&raw_body);
    Some(StyleBlockData {
        variant,
        title,
        body,
    })
}

/// Block `MarkdownPlugin` rendering callout fences and GFM alerts as codeblock-style cards.
#[derive(Clone, Default)]
pub struct StyleBlockPlugin;

impl MarkdownPlugin for StyleBlockPlugin {
    fn is_block(&self) -> bool {
        true
    }

    fn name(&self) -> &str {
        STYLE_BLOCK_NODE_NAME
    }

    fn parse(
        &self,
        node: &markdown_ast::Node,
        cx: &MarkdownParseContext<'_>,
    ) -> Option<MarkdownNode> {
        match node {
            markdown_ast::Node::Code(code) => {
                let data = parse_code_callout(code)?;
                Some(
                    MarkdownNode::new(STYLE_BLOCK_NODE_NAME, data)
                        .text(code.value.clone())
                        .markdown(cx.node_source(node).unwrap_or_default()),
                )
            }
            markdown_ast::Node::Blockquote(_) => {
                let source = cx.node_source(node)?;
                let data = parse_blockquote_callout(source)?;
                let raw_text = data.body.clone();
                Some(
                    MarkdownNode::new(STYLE_BLOCK_NODE_NAME, data)
                        .text(raw_text)
                        .markdown(source.to_string()),
                )
            }
            _ => None,
        }
    }

    fn render(&self, node: &MarkdownNode, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let Some(data) = node.data::<StyleBlockData>() else {
            return div().into_any_element();
        };

        let palette = palette_for_variant(data.variant);
        let default_label = data.variant.default_label();
        let display_title = data
            .title
            .as_deref()
            .unwrap_or(default_label)
            .to_string();
        let show_variant_pill = data
            .title
            .as_deref()
            .is_some_and(|t| !t.eq_ignore_ascii_case(default_label));

        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        data.variant.hash(&mut hasher);
        data.title.hash(&mut hasher);
        data.body.hash(&mut hasher);
        let hash = hasher.finish();

        let mut header = h_flex()
            .w_full()
            .px_3()
            .py_1p5()
            .gap_2()
            .items_center()
            .justify_between()
            .bg(palette.header_bg)
            .border_b_1()
            .border_color(palette.header_border)
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .min_w_0()
                    .child(
                        div()
                            .size(px(7.0))
                            .rounded_full()
                            .bg(palette.accent)
                            .flex_none(),
                    )
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(palette.title_fg)
                            .truncate()
                            .child(display_title),
                    ),
            );

        if show_variant_pill {
            header = header.child(
                div()
                    .flex_none()
                    .px_1p5()
                    .py(px(1.0))
                    .rounded(px(4.0))
                    .bg(palette.accent.opacity(0.16))
                    .text_color(palette.title_fg)
                    .text_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .child(default_label),
            );
        }

        let mut card = v_flex()
            .id(SharedString::from(format!("style-block-{hash}")))
            .w_full()
            .my_2()
            .rounded_lg()
            .bg(crate::theme::input_bg())
            .border_1()
            .border_color(palette.border)
            .overflow_hidden()
            .child(header);

        if !data.body.trim().is_empty() {
            card = card.child(
                div()
                    .w_full()
                    .min_w_0()
                    .px_3()
                    .py_2()
                    .bg(palette.card_bg)
                    .child(
                        TextView::markdown(("style-block-body", hash as usize), data.body.clone())
                            .selectable(true)
                            .style(crate::app::widgets::markdown_style(None, true))
                            .markdown_extensions(
                                crate::mermaid::plugin::chamber_markdown_extensions_inner(),
                            )
                            .image_source(
                                crate::app::render::chat::jailed_markdown_image_source(
                                    crate::app::active_workspace_repo_root(),
                                ),
                            )
                            .on_link_click(crate::app::handle_chat_link_click)
                            .code_block_actions(|code_block, _window, _cx| {
                                crate::app::render::chat::render_code_block_actions(
                                    code_block.code(),
                                    code_block.lang(),
                                    "style-code-copy",
                                )
                            }),
                    ),
            );
        }

        card.into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn style_block_plugin_parses_all_variants_titles_and_gfm_alerts() {
        let samples = [
            ("warning", Some("Breaking Change"), "Body **bold**", CalloutVariant::Warning),
            ("style-red", None, "Critical error", CalloutVariant::Danger),
            ("style-green", Some("All Good"), "Tests pass", CalloutVariant::Success),
            ("callout-purple", Some("Heads Up"), "Important note", CalloutVariant::Important),
            ("tip", None, "Use Ctrl+V", CalloutVariant::Tip),
            ("style-pink", None, "Pink card", CalloutVariant::Pink),
            ("style-gray", None, "Muted card", CalloutVariant::Gray),
            ("style-accent", None, "Accent card", CalloutVariant::Accent),
        ];

        for (lang, meta, body, expected_variant) in samples {
            let code = markdown_ast::Code {
                value: body.to_string(),
                position: None,
                lang: Some(lang.to_string()),
                meta: meta.map(str::to_string),
            };
            let parsed = parse_code_callout(&code)
                .unwrap_or_else(|| panic!("expected {lang} to parse as StyleBlockData"));
            assert_eq!(parsed.variant, expected_variant);
            assert_eq!(parsed.title.as_deref(), meta);
            assert_eq!(parsed.body, body);
        }

        // Standard programming languages are NOT intercepted as callout cards.
        let rust_code = markdown_ast::Code {
            value: "fn main() {}".to_string(),
            position: None,
            lang: Some("rust".to_string()),
            meta: None,
        };
        assert!(parse_code_callout(&rust_code).is_none());

        // GFM alert blockquote parsing (including nested code fence normalization).
        let alert = parse_blockquote_callout("> [!WARNING] Migration\n> Run:\n> ```RS\n> fn migrate() {}\n> ```")
            .expect("expected GFM alert to parse");
        assert_eq!(alert.variant, CalloutVariant::Warning);
        assert_eq!(alert.title.as_deref(), Some("Migration"));
        assert!(alert.body.contains("```rust\nfn migrate() {}"));
    }

    #[test]
    fn style_block_palette_adapts_to_dark_and_daylight_themes() {
        let _guard = crate::theme::lock_obsidian_theme();

        crate::theme::set_active_preset(crate::config::ThemePreset::Obsidian);
        assert!(crate::theme::is_dark());
        let dark_tip = palette_for_variant(CalloutVariant::Tip);
        let dark_warn = palette_for_variant(CalloutVariant::Warning);
        assert!(dark_tip.card_bg.a > 0.0 && dark_tip.card_bg.a < 0.2);
        assert!(dark_warn.border.a > dark_warn.card_bg.a);

        crate::theme::set_active_preset(crate::config::ThemePreset::Daylight);
        assert!(!crate::theme::is_dark());
        let light_tip = palette_for_variant(CalloutVariant::Tip);
        let light_important = palette_for_variant(CalloutVariant::Important);
        assert!(
            light_tip.accent.l < dark_tip.accent.l,
            "Daylight tip accent should be darker for contrast on light background"
        );
        assert!(light_important.accent.l < 0.55);
        assert!(light_important.border.a > 0.4);
    }

    struct StyleBlockTestView {
        markdown: String,
    }

    impl gpui::Render for StyleBlockTestView {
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
                    TextView::markdown("style-block-test", self.markdown.clone())
                        .selectable(true)
                        .style(crate::app::widgets::markdown_style(None, true))
                        .markdown_extensions(crate::mermaid::plugin::chamber_markdown_extensions())
                        .on_link_click(crate::app::handle_chat_link_click),
                )
        }
    }

    #[gpui::test]
    fn style_blocks_gfm_alerts_and_lexical_code_render_without_recursion(
        cx: &mut gpui::TestAppContext,
    ) {
        use gpui::AppContext as _;
        let _guard = crate::theme::lock_obsidian_theme();
        cx.update(gpui_component::init);
        crate::syntax::register_language_aliases();

        let md = "\
```warning Breaking Change
Check **inner** markdown and nested non-recursive fence:
````note
Inner note stays non-recursive
````
```

```style-red
Critical alert body with inline blocked ![svg](data:image/svg+xml,<svg/>) and ![remote](https://example.com/x.png)
```

> [!TIP] Quick Tip
> Use `Ctrl+V` to paste screenshots.
> ```rust
> fn demo() {
>     let x = 1;
> }
> ```

```dockerfile
FROM rust:1.85-alpine AS builder
# Build chamber
RUN cargo build --release
```";
        let prepared = crate::syntax::annotate_bare_code_fences(md);
        let prefs = crate::config::ChamberPrefs::default();
        let (_root_view, vcx) = cx.add_window_view(|window, app| {
            crate::app::Chamber::apply_theme_and_typography(app, &prefs);
            let view = app.new(|_| StyleBlockTestView {
                markdown: prepared.clone(),
            });
            gpui_component::Root::new(view, window, app)
        });
        vcx.refresh().unwrap();

        // Also exercise Daylight light theme rendering.
        let mut light_prefs = crate::config::ChamberPrefs::default();
        light_prefs.theme_preset = Some(crate::config::ThemePreset::Daylight);
        vcx.update(|_window, app| {
            crate::app::Chamber::apply_theme_and_typography(app, &light_prefs);
        });
        vcx.refresh().unwrap();
    }
}
