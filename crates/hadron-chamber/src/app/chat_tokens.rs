//! Native inline `MarkdownPlugin` for Chamber chat tokens.
//!
//! Replaces the HTML `<mark>` pill and inline-code workarounds with upstream
//! `gpui-component` 1.0 `MarkdownPlugin::render_inline` elements so all five
//! chat token classes render with distinct, foreground-only theme colors:
//! 1. `@mentions` (`[@Name](hadron-mention:Name)`) -> bold `theme::mention()`, no background
//! 2. `/commands` (`[/cmd](hadron-cmd:cmd)`) -> bold `theme::command()`, no background
//! 3. `@file` / `file://` links (`[label](file://... "title")`) -> `theme::file_link()`, clickable + tooltip, no background
//! 4. `https://` web links -> unhandled here so `TextView` renders `cx.theme().link` (`theme::link()`)
//! 5. `` `inline code` `` -> unhandled here so `TextView` renders `style.inline_code` (`theme::accent()` on `theme::bg_elevated()`)

use gpui::{
    div, App, ElementId, FontWeight, InteractiveElement as _, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window,
};
use gpui_component::text::{
    markdown_ast, InlineElement, InlineRenderContext, MarkdownNode, MarkdownParseContext,
    MarkdownPlugin,
};
use std::hash::{Hash as _, Hasher as _};

const CHAT_TOKEN_NODE_NAME: &str = "chat-token";
pub(crate) const MENTION_SCHEME: &str = "hadron-mention:";
pub(crate) const COMMAND_SCHEME: &str = "hadron-cmd:";

/// Typed payload stored inside a `ChatTokenPlugin` [`MarkdownNode`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ChatToken {
    Mention,
    Command,
    FileLink {
        url: SharedString,
        title: Option<SharedString>,
    },
}

/// Inline `MarkdownPlugin` that styles `@mentions`, `/commands`, and `file://` links
/// while leaving `https://` web links and `` `inline code` `` to standard `TextView`.
#[derive(Clone, Default)]
pub struct ChatTokenPlugin {
    #[cfg(test)]
    test_click_handler:
        Option<std::sync::Arc<dyn Fn(&SharedString, &gpui::ClickEvent, &mut Window, &mut App) + Send + Sync>>,
}

#[cfg(test)]
impl ChatTokenPlugin {
    pub(crate) fn with_test_click_handler<F>(mut self, handler: F) -> Self
    where
        F: Fn(&SharedString, &gpui::ClickEvent, &mut Window, &mut App) + Send + Sync + 'static,
    {
        self.test_click_handler = Some(std::sync::Arc::new(handler));
        self
    }
}

impl MarkdownPlugin for ChatTokenPlugin {
    fn name(&self) -> &str {
        CHAT_TOKEN_NODE_NAME
    }

    fn parse(
        &self,
        node: &markdown_ast::Node,
        _cx: &MarkdownParseContext<'_>,
    ) -> Option<MarkdownNode> {
        let markdown_ast::Node::Link(link) = node else {
            return None;
        };
        parse_link_node(link)
    }

    fn render_inline(
        &self,
        node: &MarkdownNode,
        context: &InlineRenderContext,
        window: &mut Window,
        _cx: &mut App,
    ) -> Option<InlineElement> {
        let token = node.data::<ChatToken>()?;
        let text = SharedString::from(node.as_text().to_string());
        let (fg, weight_override) = token_foreground_and_weight(token);
        let weight = weight_override.unwrap_or(context.text_style().font_weight);
        let baseline = inline_baseline(&text, context, weight, window);

        match token {
            ChatToken::Mention | ChatToken::Command => {
                let mut el = div().text_color(fg);
                if let Some(w) = weight_override {
                    el = el.font_weight(w);
                }
                Some(InlineElement::new(el.child(text)).with_baseline(baseline))
            }
            ChatToken::FileLink { url, title } => {
                let tooltip_text: SharedString = title
                    .as_ref()
                    .filter(|t| !t.is_empty())
                    .cloned()
                    .unwrap_or_else(|| format_file_tooltip(url.as_ref()));
                let click_url = url.clone();
                let mut hasher = std::collections::hash_map::DefaultHasher::new();
                url.as_ref().hash(&mut hasher);
                title.as_deref().hash(&mut hasher);
                node.source_range().hash(&mut hasher);
                let link_id = ElementId::NamedInteger("chat-file-link".into(), hasher.finish());
                #[cfg(test)]
                let test_handler = self.test_click_handler.clone();
                let el = div()
                    .id(link_id)
                    .cursor_pointer()
                    .text_color(fg)
                    .hover(|s| s.underline())
                    .tooltip(move |window, cx| {
                        gpui_component::tooltip::Tooltip::new(tooltip_text.clone())
                            .build(window, cx)
                    })
                    .on_click(move |event, window, cx| {
                        if !gpui_base::TextSelection::selected_text(window, cx).is_empty() {
                            return;
                        }
                        gpui_base::TextSelection::end(window, cx);
                        cx.stop_propagation();
                        #[cfg(test)]
                        if let Some(handler) = &test_handler {
                            handler(&click_url, event, window, cx);
                            return;
                        }
                        crate::app::handle_chat_link_click(&click_url, event, window, cx);
                    })
                    .child(text);
                Some(InlineElement::new(el).with_baseline(baseline))
            }
        }
    }
}

/// Convert a markdown `Link` AST node into a `ChatToken` node when its URL uses
/// `hadron-mention:`, `hadron-cmd:`, or `file://`. Returns `None` for web/anchor links.
pub(crate) fn parse_link_node(link: &markdown_ast::Link) -> Option<MarkdownNode> {
    if let Some(target) = link.url.strip_prefix(MENTION_SCHEME) {
        if target.is_empty() {
            return None;
        }
        let mut text = String::new();
        collect_mdast_plain_text(&link.children, &mut text);
        if text.is_empty() {
            text = format!("@{}", decode_basic_percent(target));
        }
        return Some(MarkdownNode::new(CHAT_TOKEN_NODE_NAME, ChatToken::Mention).text(text));
    }

    if let Some(cmd) = link.url.strip_prefix(COMMAND_SCHEME) {
        if cmd.is_empty() {
            return None;
        }
        let mut text = String::new();
        collect_mdast_plain_text(&link.children, &mut text);
        if text.is_empty() {
            text = format!("/{cmd}");
        }
        return Some(MarkdownNode::new(CHAT_TOKEN_NODE_NAME, ChatToken::Command).text(text));
    }

    if crate::sys::is_file_url(&link.url) {
        let mut text = String::new();
        collect_mdast_plain_text(&link.children, &mut text);
        if text.is_empty() {
            text = link.url.clone();
        }
        let token = ChatToken::FileLink {
            url: link.url.clone().into(),
            title: link.title.clone().map(Into::into),
        };
        return Some(MarkdownNode::new(CHAT_TOKEN_NODE_NAME, token).text(text));
    }

    None
}

/// Resolve the active foreground color and optional font weight for a [`ChatToken`].
pub(crate) fn token_foreground_and_weight(token: &ChatToken) -> (gpui::Rgba, Option<FontWeight>) {
    match token {
        ChatToken::Mention => (crate::theme::mention(), Some(FontWeight::BOLD)),
        ChatToken::Command => (crate::theme::command(), Some(FontWeight::BOLD)),
        ChatToken::FileLink { .. } => (crate::theme::file_link(), None),
    }
}

fn format_file_tooltip(url: &str) -> SharedString {
    match crate::sys::file_url_target(url) {
        Some((path, Some(line))) => format!("{}:L{line}", path.display()).into(),
        Some((path, None)) => path.display().to_string().into(),
        None => url.to_string().into(),
    }
}

fn decode_basic_percent(s: &str) -> String {
    s.replace("%20", " ")
        .replace("%28", "(")
        .replace("%29", ")")
}

fn collect_mdast_plain_text(children: &[markdown_ast::Node], out: &mut String) {
    for child in children {
        match child {
            markdown_ast::Node::Text(t) => out.push_str(&t.value),
            markdown_ast::Node::InlineCode(c) => out.push_str(&c.value),
            markdown_ast::Node::Emphasis(n) => collect_mdast_plain_text(&n.children, out),
            markdown_ast::Node::Strong(n) => collect_mdast_plain_text(&n.children, out),
            markdown_ast::Node::Delete(n) => collect_mdast_plain_text(&n.children, out),
            markdown_ast::Node::Link(n) => collect_mdast_plain_text(&n.children, out),
            markdown_ast::Node::Break(_) => out.push(' '),
            _ => {}
        }
    }
}

fn inline_baseline(
    text: &str,
    context: &InlineRenderContext,
    weight: FontWeight,
    window: &mut Window,
) -> gpui::Pixels {
    let mut text_style = context.text_style().clone();
    text_style.font_weight = weight;
    let shaped_text: SharedString = text.replace(['\r', '\n'], " ").into();
    let line = window.text_system().shape_line(
        shaped_text.clone(),
        context.font_size(),
        &[text_style.to_run(shaped_text.len())],
        None,
    );
    let height = context.line_height().max(line.ascent + line.descent);
    (height - line.ascent - line.descent) / 2. + line.ascent
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{
        div, px, AppContext as _, IntoElement, Modifiers, MouseButton, Render, TestAppContext,
    };
    use gpui_component::Root;
    use std::sync::{Arc, Mutex};

    fn make_link(label: &str, url: &str, title: Option<&str>) -> markdown_ast::Link {
        markdown_ast::Link {
            children: vec![markdown_ast::Node::Text(markdown_ast::Text {
                value: label.to_string(),
                position: None,
            })],
            url: url.to_string(),
            title: title.map(str::to_string),
            position: None,
        }
    }

    #[test]
    fn parse_link_node_handles_tokens_and_ignores_web_links() {
        let mention = parse_link_node(&make_link("@Agy", "hadron-mention:Agy", None))
            .expect("mention link should parse");
        assert_eq!(mention.as_text(), "@Agy");
        assert_eq!(mention.data::<ChatToken>(), Some(&ChatToken::Mention));

        let spaced_mention =
            parse_link_node(&make_link("@Jake Doe", "hadron-mention:Jake%20Doe", None))
                .expect("spaced mention link should parse");
        assert_eq!(spaced_mention.as_text(), "@Jake Doe");

        let cmd = parse_link_node(&make_link("/plan", "hadron-cmd:plan", None))
            .expect("command link should parse");
        assert_eq!(cmd.as_text(), "/plan");
        assert_eq!(cmd.data::<ChatToken>(), Some(&ChatToken::Command));

        let file = parse_link_node(&make_link(
            "mod.rs:50",
            "file:///workspace/crates/hadron-chamber/src/app/mod.rs#L50",
            Some("crates/hadron-chamber/src/app/mod.rs:50"),
        ))
        .expect("file link should parse");
        assert_eq!(file.as_text(), "mod.rs:50");
        assert_eq!(
            file.data::<ChatToken>(),
            Some(&ChatToken::FileLink {
                url: "file:///workspace/crates/hadron-chamber/src/app/mod.rs#L50".into(),
                title: Some("crates/hadron-chamber/src/app/mod.rs:50".into()),
            })
        );

        let upper_file = parse_link_node(&make_link(
            "demo.png",
            "FILE:///C:/Users/Jake/demo.png",
            None,
        ))
        .expect("uppercase FILE:// link should parse");
        assert_eq!(
            upper_file.data::<ChatToken>(),
            Some(&ChatToken::FileLink {
                url: "FILE:///C:/Users/Jake/demo.png".into(),
                title: None,
            })
        );

        assert!(
            parse_link_node(&make_link("Docs", "https://example.com/docs", None)).is_none(),
            "https web links must pass through to standard TextView"
        );
        assert!(
            parse_link_node(&make_link("Anchor", "#section-1", None)).is_none(),
            "anchor links must pass through to standard TextView"
        );
        assert!(
            parse_link_node(&make_link("", "hadron-mention:", None)).is_none(),
            "empty mention target must not intercept"
        );
        assert!(
            parse_link_node(&make_link("", "hadron-cmd:", None)).is_none(),
            "empty command target must not intercept"
        );
    }

    #[test]
    fn token_foregrounds_follow_dark_and_light_theme_tokens() {
        let _guard = crate::theme::lock_obsidian_theme();

        assert_eq!(
            token_foreground_and_weight(&ChatToken::Mention),
            (crate::theme::mention(), Some(FontWeight::BOLD))
        );
        assert_eq!(
            token_foreground_and_weight(&ChatToken::Command),
            (crate::theme::command(), Some(FontWeight::BOLD))
        );
        let file = ChatToken::FileLink {
            url: "file:///tmp/a.rs".into(),
            title: None,
        };
        assert_eq!(
            token_foreground_and_weight(&file),
            (crate::theme::file_link(), None)
        );
        let dark_mention = token_foreground_and_weight(&ChatToken::Mention).0;
        let dark_cmd = token_foreground_and_weight(&ChatToken::Command).0;
        let dark_file = token_foreground_and_weight(&file).0;

        crate::theme::set_active_preset(crate::config::ThemePreset::Daylight);
        assert_ne!(token_foreground_and_weight(&ChatToken::Mention).0, dark_mention);
        assert_ne!(token_foreground_and_weight(&ChatToken::Command).0, dark_cmd);
        assert_ne!(token_foreground_and_weight(&file).0, dark_file);
    }

    struct ChatTokenTestView {
        state: gpui::Entity<gpui_component::text::TextViewState>,
        extensions: gpui_component::text::MarkdownExtensions,
    }

    impl Render for ChatTokenTestView {
        fn render(
            &mut self,
            _window: &mut Window,
            _cx: &mut gpui::Context<Self>,
        ) -> impl IntoElement {
            div()
                .debug_selector(|| "chat-token-test-root".into())
                .w(px(720.0))
                .h(px(200.0))
                .p(px(24.0))
                .child(
                    gpui_component::text::TextView::new(&self.state)
                        .selectable(true)
                        .style(crate::app::widgets::markdown_style(None, true))
                        .markdown_extensions(self.extensions.clone())
                        .on_link_click(crate::app::handle_chat_link_click),
                )
        }
    }

    #[gpui::test]
    fn chat_tokens_render_inline_in_dark_and_light_and_copy_plain_text(cx: &mut TestAppContext) {
        let _guard = crate::theme::lock_obsidian_theme();
        cx.update(gpui_component::init);

        let roster = vec![crate::model::RosterRow {
            id: "acp-agy".to_string(),
            display_name: Some("Agy".to_string()),
            state: hadron_lattice::QuarkState::Ground,
            mode: hadron_lattice::Mode::Ask,
            mode_is_override: false,
            vendor: "antigravity".to_string(),
            model: "gemini-4-carbon".to_string(),
            flavor: Some(hadron_lattice::Flavor::Worker),
            transport: hadron_lattice::Transport::Acp,
            effort: None,
            enabled: true,
            adopted: true,
            tokens: 0,
            unknown_turns: 0,
        }];
        let root = std::path::Path::new("/workspace");
        let rewritten = crate::app::mentions::resolve_mention_names_with_files(
            "Ping @acp-agy run /plan on @src/main.rs with `cargo test` and https://example.com done",
            &roster,
            Some(root),
            None,
            &[],
        );
        assert!(!rewritten.contains("<mark"));
        assert!(!rewritten.contains("<span"));
        assert!(rewritten.contains("[@Agy](hadron-mention:Agy)"));
        assert!(rewritten.contains("[/plan](hadron-cmd:plan)"));
        assert!(rewritten.contains("[main.rs](file:///workspace/src/main.rs \"src/main.rs\")"));

        let clicked_urls: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let captured = clicked_urls.clone();
        let extensions = gpui_component::text::MarkdownExtensions::default().plugin(
            ChatTokenPlugin::default().with_test_click_handler(move |url, _, _, _| {
                captured.lock().unwrap().push(url.to_string());
            }),
        );

        let prefs = crate::config::ChamberPrefs::default();
        let (root_view, vcx) = cx.add_window_view(|window, app| {
            crate::app::Chamber::apply_theme_and_typography(app, &prefs);
            assert_eq!(
                gpui_component::Theme::global(app).link,
                crate::theme::link().into(),
                "Theme::link must use blue web-link token, not amber file_link"
            );
            assert_ne!(
                gpui_component::Theme::global(app).link,
                crate::theme::file_link().into()
            );

            let state = app.new(|cx| {
                gpui_component::text::TextViewState::markdown(&rewritten, cx).hit_testable(true)
            });
            let view = app.new(|_| ChatTokenTestView {
                state,
                extensions: extensions.clone(),
            });
            Root::new(view, window, app)
        });
        vcx.run_until_parked();
        vcx.update(|window, app| {
            let _ = window.draw(app);
        });
        vcx.run_until_parked();

        // Switch to Daylight light mode and draw again to exercise light theme inline rendering.
        vcx.update(|window, app| {
            let mut light_prefs = crate::config::ChamberPrefs::default();
            light_prefs.theme_preset = Some(crate::config::ThemePreset::Daylight);
            crate::app::Chamber::apply_theme_and_typography(app, &light_prefs);
            assert_eq!(
                gpui_component::Theme::global(app).link,
                crate::theme::link().into()
            );
            let _ = window.draw(app);
        });
        vcx.run_until_parked();

        // Verify logical rendered text (`rendered_text()`) preserves plain token text.
        let rendered = root_view.read_with(vcx, |root, app| {
            let view = root.view().clone().downcast::<ChatTokenTestView>().unwrap();
            view.read(app).state.read(app).rendered_text().as_str().to_string()
        });
        assert!(rendered.contains("@Agy"), "rendered_text missing @Agy: {rendered:?}");
        assert!(rendered.contains("/plan"), "rendered_text missing /plan: {rendered:?}");
        assert!(rendered.contains("main.rs"), "rendered_text missing main.rs: {rendered:?}");
        assert!(
            rendered.contains("cargo test"),
            "rendered_text missing inline code: {rendered:?}"
        );
        assert!(
            rendered.contains("https://example.com"),
            "rendered_text missing web link: {rendered:?}"
        );

        // Drag-select across the rendered paragraph and verify plain-text copy fidelity.
        let (start, end) = root_view.read_with(vcx, |root, app| {
            let view = root.view().clone().downcast::<ChatTokenTestView>().unwrap();
            let tv = view.read(app).state.read(app);
            let first = tv
                .bounds_for_source_offset(0, gpui_component::text::CaretAffinity::Downstream)
                .expect("start offset bounds");
            let last = tv
                .bounds_for_source_offset(
                    rewritten.len(),
                    gpui_component::text::CaretAffinity::Upstream,
                )
                .expect("end offset bounds");
            (
                first.origin + gpui::point(px(1.0), first.size.height / 2.0),
                last.origin + gpui::point(px(-1.0), last.size.height / 2.0),
            )
        });
        vcx.simulate_mouse_down(start, MouseButton::Left, Modifiers::default());
        vcx.update(|window, app| {
            let _ = window.draw(app);
        });
        vcx.simulate_mouse_move(end, MouseButton::Left, Modifiers::default());
        vcx.update(|window, app| {
            let _ = window.draw(app);
        });
        let mid_drag =
            vcx.update(|window, app| gpui_base::TextSelection::selected_text(window, app));
        vcx.simulate_mouse_up(end, MouseButton::Left, Modifiers::default());
        vcx.update(|window, app| {
            let _ = window.draw(app);
        });

        let diag = root_view.read_with(vcx, |root, app| {
            let view = root.view().clone().downcast::<ChatTokenTestView>().unwrap();
            let s = view.read(app).state.read(app);
            (s.is_selecting(), s.selected_text(), s.bounds())
        });
        // Also verify select_all via TextSelection copies the full rendered token string.
        root_view.update(vcx, |root, app| {
            let view = root.view().clone().downcast::<ChatTokenTestView>().unwrap();
            let state = view.read(app).state.clone();
            state.update(app, |s, cx| s.select_all(cx));
        });
        vcx.update(|window, app| {
            let _ = window.draw(app);
        });
        vcx.run_until_parked();

        let selected =
            vcx.update(|window, app| gpui_base::TextSelection::selected_text(window, app));
        assert!(
            selected.contains("@Agy"),
            "copied selection must contain plain @Agy, got: {selected:?} (mid_drag={mid_drag:?}, start={start:?}, end={end:?}, diag={diag:?})"
        );
        assert!(
            selected.contains("/plan"),
            "copied selection must contain plain /plan, got: {selected:?}"
        );
        assert!(
            selected.contains("main.rs"),
            "copied selection must contain plain file label main.rs, got: {selected:?}"
        );
        assert!(
            selected.contains("cargo test"),
            "copied selection must contain inline code text, got: {selected:?}"
        );
        assert!(
            !selected.contains("hadron-mention:") && !selected.contains("hadron-cmd:"),
            "copied selection must not expose internal markdown link schemes, got: {selected:?}"
        );
        assert!(
            clicked_urls.lock().unwrap().is_empty(),
            "drag selection over text must not trigger file link click"
        );
    }

    #[gpui::test]
    fn file_link_inline_element_invokes_click_handler_on_clean_click(cx: &mut TestAppContext) {
        let _guard = crate::theme::lock_obsidian_theme();
        cx.update(gpui_component::init);

        let clicked_urls: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let captured = clicked_urls.clone();
        let extensions = gpui_component::text::MarkdownExtensions::default().plugin(
            ChatTokenPlugin::default().with_test_click_handler(move |url, _, _, _| {
                captured.lock().unwrap().push(url.to_string());
            }),
        );

        let (_root_view, vcx) = cx.add_window_view(|window, app| {
            let state = app.new(|cx| {
                gpui_component::text::TextViewState::markdown(
                    "[main.rs](file:///workspace/src/main.rs#L12 \"src/main.rs\")",
                    cx,
                )
                .hit_testable(true)
            });
            let view = app.new(|_| ChatTokenTestView {
                state,
                extensions: extensions.clone(),
            });
            Root::new(view, window, app)
        });
        vcx.run_until_parked();
        vcx.update(|window, app| {
            let _ = window.draw(app);
        });
        vcx.run_until_parked();

        let bounds = vcx
            .debug_bounds("chat-token-test-root")
            .expect("file link root bounds");
        let pos = gpui::point(bounds.left() + px(38.0), bounds.top() + px(34.0));
        vcx.simulate_mouse_down(pos, MouseButton::Left, Modifiers::default());
        vcx.simulate_mouse_up(pos, MouseButton::Left, Modifiers::default());
        vcx.run_until_parked();

        assert_eq!(
            clicked_urls.lock().unwrap().as_slice(),
            &["file:///workspace/src/main.rs#L12".to_string()]
        );
    }

    #[gpui::test]
    fn multiple_wsl_unc_file_links_in_one_message_click_independently_through_real_handler(
        cx: &mut TestAppContext,
    ) {
        let _guard = crate::theme::lock_obsidian_theme();
        cx.update(gpui_component::init);

        let wsl_root = std::path::Path::new(r"\\wsl.localhost\Ubuntu\home\Jake\dev\hadron");
        crate::app::set_link_workspace_path(wsl_root.join(r".hadron\field.jsonl"));
        crate::app::set_link_editor_choice(crate::sys::EditorChoice::System);

        let markdown = crate::app::mentions::resolve_mention_names_with_files(
            "@assets/\n\n@assets/demo.png",
            &[],
            Some(wsl_root),
            None,
            &[],
        );
        assert!(
            markdown.contains("file:////wsl.localhost/Ubuntu/home/Jake/dev/hadron/assets/"),
            "expected zero-backslash RFC 8089 link for @assets/: {markdown}"
        );
        assert!(
            markdown.contains("file:////wsl.localhost/Ubuntu/home/Jake/dev/hadron/assets/demo.png"),
            "expected zero-backslash RFC 8089 link for @assets/demo.png: {markdown}"
        );

        let extensions =
            gpui_component::text::MarkdownExtensions::default().plugin(ChatTokenPlugin::default());

        let (root_view, vcx) = cx.add_window_view(|window, app| {
            let state = app.new(|cx| {
                gpui_component::text::TextViewState::markdown(&markdown, cx).hit_testable(true)
            });
            let view = app.new(|_| ChatTokenTestView {
                state,
                extensions: extensions.clone(),
            });
            Root::new(view, window, app)
        });
        vcx.run_until_parked();
        vcx.update(|window, app| {
            let _ = window.draw(app);
        });
        vcx.run_until_parked();

        let (first_pos, second_pos) = root_view.read_with(vcx, |root, app| {
            let view = root.view().clone().downcast::<ChatTokenTestView>().unwrap();
            let tv = view.read(app).state.read(app);
            let first_off = markdown.find("[assets/]").expect("first link offset");
            let second_off = markdown.find("[demo.png]").expect("second link offset");
            let first = tv
                .bounds_for_source_offset(first_off, gpui_component::text::CaretAffinity::Downstream)
                .expect("first link bounds");
            let second = tv
                .bounds_for_source_offset(
                    second_off,
                    gpui_component::text::CaretAffinity::Downstream,
                )
                .expect("second link bounds");
            (
                first.origin + gpui::point(px(6.0), first.size.height / 2.0),
                second.origin + gpui::point(px(6.0), second.size.height / 2.0),
            )
        });

        let capture = crate::sys::TestHostActionCapture::start();
        vcx.simulate_mouse_down(first_pos, MouseButton::Left, Modifiers::default());
        vcx.simulate_mouse_up(first_pos, MouseButton::Left, Modifiers::default());
        vcx.run_until_parked();
        vcx.simulate_mouse_down(second_pos, MouseButton::Left, Modifiers::default());
        vcx.simulate_mouse_up(second_pos, MouseButton::Left, Modifiers::default());
        vcx.run_until_parked();

        assert_eq!(
            capture.take(),
            vec![
                crate::sys::RecordedHostAction::Open(
                    r"\\wsl.localhost\Ubuntu\home\Jake\dev\hadron\assets\".to_string()
                ),
                crate::sys::RecordedHostAction::Open(
                    r"\\wsl.localhost\Ubuntu\home\Jake\dev\hadron\assets\demo.png".to_string()
                ),
            ]
        );
    }
}
