//! The chamber's client-side window frame: a **transparent window with rounded, bordered
//! corners** (Zed's Linux approach, which works on WSLg). The window is transparent so the
//! rounded corner cut-outs composite over the desktop; the frame div paints the opaque
//! housing ([`crate::theme::field_base`]) inside the arc, with a 1px hairline border.
//!
//! This was briefly flat-and-square to chase a CPU spike — but the spike was never the
//! rounded/transparent frame; it was *continuous repaints* (a pulsing animation + a 30fps
//! terminal pump) re-rastering the whole window in software. With those fixed, repaints are
//! rare, so the transparent rounded frame is affordable again. The one thing NOT restored
//! is the blurred drop-shadow: a blur is a large-kernel per-frame resample and stays banned
//! under llvmpipe. Depth comes from the border + the theme's glass tones instead.
//!
//! `window_frame` must wrap the window's outermost content: it owns the resize-edge
//! hit testing (`resize_edge` is copied verbatim from gpui-component's `window_border`
//! so drag-to-resize behaves identically).

use gpui::{
    div, prelude::FluentBuilder as _, px, App, Bounds, Decorations, Element, ElementId,
    GlobalElementId, InspectorElementId, InteractiveElement as _, IntoElement, LayoutId,
    MouseButton, MouseMoveEvent, MouseUpEvent, ParentElement as _, Pixels, Style, Styled as _,
    Window,
};

/// Zero-size guard element mounted inside [`window_frame`] that prevents text selection
/// (`gpui_base::TextSelection`) from remaining stuck in `is_selecting == true`.
///
/// Historically, upstream `gpui-component` 0.5.x updated selection on bubble `MouseMoveEvent`
/// without checking `pressed_button` and only ended selection on bubble `MouseUpEvent`. On
/// Windows (`WM_NCLBUTTONDOWN` on `HTCAPTION` / window controls / resize edges), Wayland/X11 CSD
/// move/resize grabs, or any `.on_click` handler that calls `cx.stop_propagation()`, the
/// matching bubble `MouseUpEvent` can still be lost before reaching bubble handlers.
///
/// `gpui-base` 1.0.0 now checks `pressed_button` on `MouseMoveEvent` too; we retain this
/// capture-phase guard as defence-in-depth (clearing on both capture `MouseUpEvent` and
/// unpressed capture `MouseMoveEvent` regardless of `.occlude()` or `stop_propagation()`),
/// while being a single-branch no-op whenever no text selection drag is active.
struct StuckSelectionGuard;

impl Element for StuckSelectionGuard {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        (window.request_layout(Style::default(), [], cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut Self::RequestLayoutState,
        _: &mut Window,
        _: &mut App,
    ) -> Self::PrepaintState {
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut Self::RequestLayoutState,
        _: &mut Self::PrepaintState,
        window: &mut Window,
        _: &mut App,
    ) {
        window.on_mouse_event(|event: &MouseMoveEvent, phase, window, cx| {
            if phase.capture() && event.pressed_button != Some(MouseButton::Left) {
                gpui_base::TextSelection::end(window, cx);
            }
        });
        window.on_mouse_event(|event: &MouseUpEvent, phase, window, cx| {
            if phase.capture() && event.button == MouseButton::Left {
                gpui_base::TextSelection::end(window, cx);
            }
        });
    }
}

/// Corner radius of the window housing. Public so the titlebar rounds its top corners to
/// match (else the close-button hover spills past the rounded frame edge).
pub const FRAME_RADIUS: Pixels = px(13.0);

/// Wrap `content` in the opaque housing with [`StuckSelectionGuard`].
/// In `gpui-component` 1.0+, `Root` delegates outer client-side border, `client_inset`,
/// and resize hit-testing to `window_border()`, so `window_frame` stays responsible
/// for the inner opaque housing fill, corner clipping, and stuck-selection protection.
pub fn window_frame(window: &mut Window, _cx: &App, content: impl IntoElement) -> impl IntoElement {
    let decorations = window.window_decorations();
    // The opaque housing painted inside the rounded arc. The window itself is transparent
    // (see app.rs `window_background`), so the corner triangles outside the arc show the
    // desktop — that is what makes the corners read as rounded.
    let bg = crate::theme::field_base();

    match decorations {
        // Server-side decorations (a real title bar): no custom rounded housing.
        Decorations::Server => div()
            .size_full()
            .bg(bg)
            .child(StuckSelectionGuard)
            .child(content)
            .into_any_element(),
        Decorations::Client { tiling } => div()
            .id("window-frame")
            .flex()
            .flex_col()
            .size_full()
            .min_h_0()
            .min_w_0()
            .overflow_hidden()
            .bg(bg)
            // Rounded housing corners (square on any tiled edge, e.g. snapped/maximized).
            .when(!tiling.top && !tiling.left, |d| d.rounded_tl(FRAME_RADIUS))
            .when(!tiling.top && !tiling.right, |d| d.rounded_tr(FRAME_RADIUS))
            .when(!tiling.bottom && !tiling.left, |d| d.rounded_bl(FRAME_RADIUS))
            .when(!tiling.bottom && !tiling.right, |d| d.rounded_br(FRAME_RADIUS))
            .child(StuckSelectionGuard)
            .child(content)
            .into_any_element(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{
        AppContext as _, Context, Entity, Modifiers, MouseDownEvent, Render,
        StatefulInteractiveElement as _, TestAppContext, VisualTestContext, point,
    };
    use gpui_component::text::{TextView, TextViewState};
    use gpui_component::Root;

    struct SelectionGuardTestView {
        text_view: Entity<TextViewState>,
        with_frame: bool,
    }

    impl SelectionGuardTestView {
        fn new(with_frame: bool, cx: &mut Context<Self>) -> Self {
            Self {
                text_view: cx.new(|cx| {
                    TextViewState::markdown("Hello selectable chat message for selection test", cx)
                }),
                with_frame,
            }
        }
    }

    impl Render for SelectionGuardTestView {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let body = div()
                .flex()
                .flex_col()
                .size_full()
                // Top chrome strip (simulates clicking window blank/header area)
                .child(div().h(px(30.0)).w_full())
                // Clickable control whose on_click stops MouseUpEvent propagation
                .child(
                    div()
                        .id("stop-prop-click-target")
                        .h(px(30.0))
                        .w_full()
                        .on_click(|_, _, cx| {
                            cx.stop_propagation();
                        }),
                )
                // Selectable chat TextView
                .child(
                    div()
                        .h(px(60.0))
                        .w_full()
                        .child(TextView::new(&self.text_view).selectable(true)),
                );

            if self.with_frame {
                window_frame(window, cx, body).into_any_element()
            } else {
                body.into_any_element()
            }
        }
    }

    fn setup_view(
        with_frame: bool,
        cx: &mut TestAppContext,
    ) -> &mut VisualTestContext {
        cx.update(gpui_component::init);
        let (_root, cx) = cx.add_window_view(|window, cx| {
            let view = cx.new(|cx| SelectionGuardTestView::new(with_frame, cx));
            Root::new(view, window, cx)
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
        cx
    }

    #[test]
    fn lost_mouse_up_does_not_auto_select_chat_text_on_hover() {
        let mut app = TestAppContext::single();
        let cx = setup_view(true, &mut app);

        // Press left button in the top area without ever delivering a MouseUpEvent
        // (reproduces Windows WM_NCLBUTTONDOWN on HTCAPTION / compositor move grab /
        // lost focus click).
        cx.simulate_event(MouseDownEvent {
            position: point(px(20.0), px(10.0)),
            modifiers: Modifiers::default(),
            button: MouseButton::Left,
            click_count: 1,
            first_mouse: false,
        });

        // Move mouse across the chat TextView with NO mouse button pressed.
        cx.simulate_event(MouseMoveEvent {
            position: point(px(10.0), px(70.0)),
            pressed_button: None,
            modifiers: Modifiers::default(),
        });
        cx.simulate_event(MouseMoveEvent {
            position: point(px(220.0), px(75.0)),
            pressed_button: None,
            modifiers: Modifiers::default(),
        });
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });

        let selected = cx.update(|window, cx| gpui_base::TextSelection::selected_text(window, cx));
        assert!(
            selected.is_empty(),
            "hovering over chat text after a lost MouseUp must not auto-select text, got: {selected:?}"
        );
    }

    #[test]
    fn stopped_on_click_mouse_up_does_not_auto_select_chat_text_on_hover() {
        let mut app = TestAppContext::single();
        let cx = setup_view(true, &mut app);

        // Click the control whose on_click calls cx.stop_propagation() on MouseUp.
        cx.simulate_event(MouseDownEvent {
            position: point(px(20.0), px(45.0)),
            modifiers: Modifiers::default(),
            button: MouseButton::Left,
            click_count: 1,
            first_mouse: false,
        });
        cx.simulate_event(MouseUpEvent {
            position: point(px(20.0), px(45.0)),
            modifiers: Modifiers::default(),
            button: MouseButton::Left,
            click_count: 1,
        });

        // Hover over chat text with no button held.
        cx.simulate_event(MouseMoveEvent {
            position: point(px(10.0), px(70.0)),
            pressed_button: None,
            modifiers: Modifiers::default(),
        });
        cx.simulate_event(MouseMoveEvent {
            position: point(px(240.0), px(75.0)),
            pressed_button: None,
            modifiers: Modifiers::default(),
        });
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });

        let selected = cx.update(|window, cx| gpui_base::TextSelection::selected_text(window, cx));
        assert!(
            selected.is_empty(),
            "hovering over chat text after an on_click with stop_propagation must not auto-select text, got: {selected:?}"
        );
    }

    #[test]
    fn genuine_left_drag_still_selects_chat_text() {
        let mut app = TestAppContext::single();
        let cx = setup_view(true, &mut app);

        cx.simulate_event(MouseDownEvent {
            position: point(px(4.0), px(70.0)),
            modifiers: Modifiers::default(),
            button: MouseButton::Left,
            click_count: 1,
            first_mouse: false,
        });
        cx.simulate_event(MouseMoveEvent {
            position: point(px(220.0), px(72.0)),
            pressed_button: Some(MouseButton::Left),
            modifiers: Modifiers::default(),
        });
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
        cx.simulate_event(MouseUpEvent {
            position: point(px(220.0), px(72.0)),
            modifiers: Modifiers::default(),
            button: MouseButton::Left,
            click_count: 1,
        });
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });

        let selected = cx.update(|window, cx| gpui_base::TextSelection::selected_text(window, cx));
        assert!(
            !selected.is_empty(),
            "genuine left-button drag selection inside window_frame must still work"
        );
    }

    #[test]
    fn upstream_v1_guards_lost_mouse_up_hover_selection() {
        // In gpui-component 0.5.x, without StuckSelectionGuard, a lost MouseUp followed by
        // unpressed MouseMove auto-marked the TextView. gpui-base 1.0.0 fixed that upstream
        // move check (`pressed_button != Some(MouseButton::Left)` ends selection in capture),
        // while StuckSelectionGuard remains active in window_frame as defence-in-depth.
        let mut app = TestAppContext::single();
        let cx = setup_view(false, &mut app);

        cx.simulate_event(MouseDownEvent {
            position: point(px(20.0), px(10.0)),
            modifiers: Modifiers::default(),
            button: MouseButton::Left,
            click_count: 1,
            first_mouse: false,
        });
        cx.simulate_event(MouseMoveEvent {
            position: point(px(220.0), px(75.0)),
            pressed_button: None,
            modifiers: Modifiers::default(),
        });
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });

        let selected = cx.update(|window, cx| gpui_base::TextSelection::selected_text(window, cx));
        assert!(
            selected.is_empty(),
            "gpui-base 1.0.0 must also ignore unpressed hover moves after a lost MouseUp, got: {selected:?}"
        );
    }
}
