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
    div, prelude::FluentBuilder as _, px, App, Bounds, Decorations, Edges, Element, ElementId,
    GlobalElementId, InspectorElementId, InteractiveElement as _, IntoElement, LayoutId,
    MouseButton, MouseMoveEvent, MouseUpEvent, ParentElement as _, Pixels, Point, ResizeEdge, Size,
    Style, Styled as _, Tiling, Window,
};
use gpui_component::{ActiveTheme as _, GlobalState, WindowExt as _};

/// Zero-size guard element mounted inside [`window_frame`] that prevents upstream
/// `gpui-component`'s `TextSelectionController` from getting stuck in `is_selecting == true`.
///
/// Upstream `TextSelectionController` starts selection on bubble `MouseDownEvent`, updates
/// selection on bubble `MouseMoveEvent` without checking `pressed_button`, and only ends
/// selection on bubble `MouseUpEvent`. On Windows (`WM_NCLBUTTONDOWN` on `HTCAPTION` /
/// window controls / resize edges), Wayland/X11 CSD move/resize grabs, or any `.on_click`
/// handler that calls `cx.stop_propagation()`, the matching bubble `MouseUpEvent` never
/// reaches `TextSelectionController`, leaving `is_selecting` stuck `true` so subsequent
/// mouse hovers auto-mark chat text.
///
/// Running in `DispatchPhase::Capture` guarantees this runs before bubble-phase handlers
/// (and regardless of `.occlude()` overlays or child `stop_propagation()`), while being a
/// single-branch no-op whenever no text selection drag is active.
struct StuckSelectionGuard;

impl IntoElement for StuckSelectionGuard {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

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
                window.end_text_selection(cx);
            }
        });
        window.on_mouse_event(|event: &MouseUpEvent, phase, window, cx| {
            if phase.capture() && event.button == MouseButton::Left {
                window.end_text_selection(cx);
            }
        });
    }
}

const BORDER_SIZE: Pixels = px(1.0);
/// Corner radius of the window housing. Public so the titlebar rounds its top corners to
/// match (else the close-button hover spills past the rounded frame edge).
pub const FRAME_RADIUS: Pixels = px(13.0);
/// Half-width of the resize hit band on each side of the window edge.
const RESIZE_HIT: Pixels = px(6.0);

/// Per-side inset of the visible frame from the outer window bounds (no inset on
/// a tiled edge, e.g. when snapped/maximized).
fn frame_insets(shadow: Pixels, tiling: &Tiling) -> Edges<Pixels> {
    let mut insets = Edges::all(shadow);
    if tiling.top {
        insets.top = px(0.0);
    }
    if tiling.bottom {
        insets.bottom = px(0.0);
    }
    if tiling.left {
        insets.left = px(0.0);
    }
    if tiling.right {
        insets.right = px(0.0);
    }
    insets
}

/// Wrap `content` in the opaque, flat, square window frame with a 1px hairline border.
/// Must be the window's outermost element.
pub fn window_frame(window: &mut Window, cx: &App, content: impl IntoElement) -> impl IntoElement {
    let decorations = window.window_decorations();
    let border_color = cx.theme().window_border;
    // The opaque housing painted inside the rounded arc. The window itself is transparent
    // (see app.rs `window_background`), so the corner triangles outside the arc show the
    // desktop — that is what makes the corners read as rounded.
    let bg = crate::theme::field_base();

    match decorations {
        // Server-side decorations (a real title bar): no custom frame.
        Decorations::Server => div()
            .size_full()
            .bg(bg)
            .child(StuckSelectionGuard)
            .child(content)
            .into_any_element(),
        Decorations::Client { tiling } => {
            // No client inset: no shadow margin to reserve, so the housing fills edge to
            // edge and the resize band sits at the very edge.
            window.set_client_inset(px(0.0));

            div()
                .id("window-frame")
                .flex()
                .flex_col()
                .size_full()
                .min_h_0()
                .min_w_0()
                .overflow_hidden()
                .bg(bg)
                .border_color(border_color)
                .when(!tiling.top, |d| d.border_t(BORDER_SIZE))
                .when(!tiling.bottom, |d| d.border_b(BORDER_SIZE))
                .when(!tiling.left, |d| d.border_l(BORDER_SIZE))
                .when(!tiling.right, |d| d.border_r(BORDER_SIZE))
                // Rounded housing corners (square on any tiled edge, e.g. snapped/maximized).
                .when(!tiling.top && !tiling.left, |d| d.rounded_tl(FRAME_RADIUS))
                .when(!tiling.top && !tiling.right, |d| d.rounded_tr(FRAME_RADIUS))
                .when(!tiling.bottom && !tiling.left, |d| d.rounded_bl(FRAME_RADIUS))
                .when(!tiling.bottom && !tiling.right, |d| d.rounded_br(FRAME_RADIUS))
                // Start a window resize when the press lands in an edge band.
                .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                    let Decorations::Client { tiling } = window.window_decorations() else {
                        return;
                    };
                    if tiling.top && tiling.bottom && tiling.left && tiling.right {
                        return;
                    }
                    let size = window.window_bounds().get_bounds().size;
                    let pos = window.mouse_position();
                    let insets = frame_insets(px(0.0), &tiling);
                    if let Some(edge) = resize_edge(pos, size, insets, &tiling, RESIZE_HIT) {
                        GlobalState::suppress_text_selection(cx);
                        window.start_window_resize(edge);
                    }
                })
                .child(StuckSelectionGuard)
                .child(content)
                .into_any_element()
        }
    }
}

/// Which resize edge (if any) the pointer is over. Copied verbatim from
/// gpui-component's `window_border` so drag-to-resize matches the upstream frame.
fn resize_edge(
    pos: Point<Pixels>,
    size: Size<Pixels>,
    insets: Edges<Pixels>,
    tiling: &Tiling,
    hit_size: Pixels,
) -> Option<ResizeEdge> {
    let inner_left = insets.left;
    let inner_right = size.width - insets.right;
    let inner_top = insets.top;
    let inner_bottom = size.height - insets.bottom;

    let on_left = pos.x >= inner_left - hit_size
        && pos.x <= inner_left + hit_size
        && pos.y >= inner_top - hit_size
        && pos.y <= inner_bottom + hit_size;
    let on_right = pos.x >= inner_right - hit_size
        && pos.x <= inner_right + hit_size
        && pos.y >= inner_top - hit_size
        && pos.y <= inner_bottom + hit_size;
    let on_top = pos.y >= inner_top - hit_size
        && pos.y <= inner_top + hit_size
        && pos.x >= inner_left - hit_size
        && pos.x <= inner_right + hit_size;
    let on_bottom = pos.y >= inner_bottom - hit_size
        && pos.y <= inner_bottom + hit_size
        && pos.x >= inner_left - hit_size
        && pos.x <= inner_right + hit_size;

    if !tiling.top && !tiling.left && on_top && on_left {
        return Some(ResizeEdge::TopLeft);
    }
    if !tiling.top && !tiling.right && on_top && on_right {
        return Some(ResizeEdge::TopRight);
    }
    if !tiling.bottom && !tiling.left && on_bottom && on_left {
        return Some(ResizeEdge::BottomLeft);
    }
    if !tiling.bottom && !tiling.right && on_bottom && on_right {
        return Some(ResizeEdge::BottomRight);
    }
    if !tiling.top && on_top {
        return Some(ResizeEdge::Top);
    }
    if !tiling.bottom && on_bottom {
        return Some(ResizeEdge::Bottom);
    }
    if !tiling.left && on_left {
        return Some(ResizeEdge::Left);
    }
    if !tiling.right && on_right {
        return Some(ResizeEdge::Right);
    }
    None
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

        let selected = cx.update(|window, cx| window.selected_text(cx));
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

        let selected = cx.update(|window, cx| window.selected_text(cx));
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

        let selected = cx.update(|window, cx| window.selected_text(cx));
        assert!(
            !selected.is_empty(),
            "genuine left-button drag selection inside window_frame must still work"
        );
    }

    #[test]
    fn unguarded_upstream_reproduces_stuck_hover_selection_bug() {
        // Control test: without StuckSelectionGuard, a lost MouseUp followed by
        // unpressed MouseMove auto-marks the TextView. This proves our tests above
        // genuinely exercise the regression rather than passing vacuously.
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

        let selected = cx.update(|window, cx| window.selected_text(cx));
        assert!(
            !selected.is_empty(),
            "control case without window_frame must reproduce the upstream stuck-hover bug"
        );
    }
}
