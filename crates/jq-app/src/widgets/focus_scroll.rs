//! Scrolling a control that gets the keyboard focus into view, as a browser does for every focus: Tab onto a field
//! below the inspector's fold scrolls the inspector just far enough to show it, with its focus ring.
//!
//! GPUI does not do that, and keeps where it drew the focused element to itself. So both sides say it: a scroll area
//! is drawn inside a [`scroll_scope`], which marks it as the area around whatever is laid out within it, and a
//! focusable control inside a [`reveal_focus`], which, in the frame it is newly focused, scrolls each area around it
//! (innermost first) so that its bounds are in view. Both are transparent wrappers: they take their child's layout
//! node and draw nothing.
//!
//! Only a focus that came from the keyboard (Tab, a shortcut) scrolls ([`keyboard_input`]): a clicked control is in
//! view already, and a click on one cut off at the edge should not move what is under the pointer. Deferred elements
//! (popovers, menus) are drawn after the tree they come from, outside its areas, so their controls only scroll the
//! areas of their own surface.

use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Bounds, ElementId, FocusHandle, Global, GlobalElementId, InspectorElementId, LayoutId,
    Pixels, ScrollHandle, WeakFocusHandle, Window, point, px,
};

use super::controls::keyboard_input;

/// What is left round a revealed control: its focus ring reaches 3 px past it.
const MARGIN: f32 = 4.0;

#[derive(Default)]
struct FocusScroll {
    /// The scroll areas being laid out, outermost first.
    scopes: Vec<ScrollHandle>,
    /// The control whose focus was last seen (and revealed, if it came from the keyboard).
    seen: Option<WeakFocusHandle>,
}

impl Global for FocusScroll {}

/// Forgets the control whose focus was seen once the focus has left it, so that coming back to it reveals it again.
/// The main view calls it first thing each frame (also where the focus went to a control that reveals nothing).
pub fn track_focus_moves(window: &Window, cx: &mut App) {
    let Some(state) = cx.try_global::<FocusScroll>() else {
        return;
    };
    let left =
        state.seen.as_ref().is_some_and(|seen| seen.upgrade().is_none_or(|seen| !seen.is_focused(window)));
    if left {
        cx.global_mut::<FocusScroll>().seen = None;
    }
}

/// `child`, a scroll area tracking `handle`, as the area round the controls laid out in it (see the module).
pub fn scroll_scope(handle: &ScrollHandle, child: impl IntoElement) -> ScrollScope {
    ScrollScope { handle: handle.clone(), child: child.into_any_element() }
}

/// `child`, a control focused through `focus`, scrolled into view when it gets the focus (see the module).
pub fn reveal_focus(focus: &FocusHandle, child: impl IntoElement) -> RevealFocus {
    RevealFocus { focus: focus.clone(), child: child.into_any_element() }
}

/// The element of [`scroll_scope`].
pub struct ScrollScope {
    handle: ScrollHandle,
    child: AnyElement,
}

/// The element of [`reveal_focus`].
pub struct RevealFocus {
    focus: FocusHandle,
    child: AnyElement,
}

/// How far an area scrolled by `scrolled` (of at most `most`) is to be scrolled so that the span `start` … `end` is
/// within its viewport `view_start` … `view_end` (all in window coordinates, as drawn at `scrolled`): not at all where
/// it is, else by the least that shows it, its start where it is longer than the viewport.
fn nearest(scrolled: f32, most: f32, view_start: f32, view_end: f32, start: f32, end: f32) -> f32 {
    let target = if start < view_start || end - start > view_end - view_start {
        scrolled + start - view_start
    } else if end > view_end {
        scrolled + end - view_end
    } else {
        scrolled
    };
    target.clamp(0.0, most.max(0.0))
}

/// Scrolls the `scopes` (outermost first) so that `bounds` (with [`MARGIN`]) are in view; whether any moved. In window
/// coordinates as last drawn; for what has no focus of its own (a cell of a grid that has it).
pub fn reveal(scopes: &[ScrollHandle], bounds: Bounds<Pixels>) -> bool {
    let mut bounds = bounds.dilate(px(MARGIN));
    let mut moved = false;
    for handle in scopes.iter().rev() {
        let view = handle.bounds();
        let (offset, most) = (handle.offset(), handle.max_offset());
        if view.size.width <= Pixels::ZERO || view.size.height <= Pixels::ZERO {
            continue;
        }
        let scrolled = (-f32::from(offset.x), -f32::from(offset.y));
        let x = nearest(
            scrolled.0,
            f32::from(most.x),
            f32::from(view.left()),
            f32::from(view.right()),
            f32::from(bounds.left()),
            f32::from(bounds.right()),
        );
        let y = nearest(
            scrolled.1,
            f32::from(most.y),
            f32::from(view.top()),
            f32::from(view.bottom()),
            f32::from(bounds.top()),
            f32::from(bounds.bottom()),
        );
        let delta = point(px(x - scrolled.0), px(y - scrolled.1));
        if delta.x != Pixels::ZERO || delta.y != Pixels::ZERO {
            handle.set_offset(point(px(-x), px(-y)));
            bounds.origin -= delta;
            moved = true;
        }
    }
    moved
}

impl Element for ScrollScope {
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
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        (self.child.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _request_layout: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        cx.default_global::<FocusScroll>().scopes.push(self.handle.clone());
        self.child.prepaint(window, cx);
        cx.global_mut::<FocusScroll>().scopes.pop();
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _request_layout: &mut (),
        _prepaint: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.child.paint(window, cx);
    }
}

impl Element for RevealFocus {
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
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        (self.child.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        if self.focus.is_focused(window) {
            let keyboard = keyboard_input(cx);
            let state = cx.default_global::<FocusScroll>();
            let seen = state.seen.as_ref().and_then(WeakFocusHandle::upgrade);
            if seen.as_ref() != Some(&self.focus) {
                state.seen = Some(self.focus.downgrade());
                // Drawn where it was this frame; the next one lays it out where it is scrolled to. That frame has to
                // be asked for from outside the drawing: `Window::refresh` while drawing does nothing, which left the
                // scroll waiting for whatever redrew the window next (a pointer move, the caret's blink).
                if keyboard && reveal(&state.scopes, bounds) {
                    window.on_next_frame(|window, _| window.refresh());
                }
            }
        }
        self.child.prepaint(window, cx);
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _request_layout: &mut (),
        _prepaint: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.child.paint(window, cx);
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::{Context, FocusHandle, Render, ScrollHandle, Window, div, prelude::*, px};

    use super::{nearest, scroll_scope};
    use crate::widgets::{Button, pointer_pressed, track_focus_moves, track_input};

    /// Ten 40 px buttons in a 100 px scroll area.
    struct Column {
        scroll: ScrollHandle,
        focus: Vec<FocusHandle>,
    }

    impl Render for Column {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            // As the main view does.
            track_input(window, cx);
            track_focus_moves(window, cx);
            div()
                .id("column")
                .size(px(400.0))
                .capture_any_mouse_down(|_, window, cx| pointer_pressed(window, cx))
                .child(
                    div().h(px(100.0)).w_full().child(scroll_scope(
                        &self.scroll,
                        div()
                            .id("area")
                            .size_full()
                            .overflow_y_scroll()
                            .restrict_scroll_to_axis()
                            .track_scroll(&self.scroll)
                            .child(div().flex().flex_col().children(self.focus.iter().enumerate().map(
                                |(i, focus)| Button::new(("item", i)).track_focus(focus).h(px(40.0)).w_full(),
                            ))),
                    )),
                )
        }
    }

    /// Scrolled down by how much.
    fn scrolled(scroll: &ScrollHandle) -> f32 {
        -f32::from(scroll.offset().y)
    }

    /// A control below the fold that the keyboard focuses comes up to the area's bottom (with its ring's room); one
    /// focused after a pointer press leaves the area where it is.
    #[gpui_kit::test]
    fn the_keyboard_focus_scrolls_into_view(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::test::TestWindowExt;
        crate::theme::init_test(cx);
        let window = cx.add_window(|_, cx| Column {
            scroll: ScrollHandle::new(),
            focus: (0..10).map(|_| cx.focus_handle().tab_stop(true)).collect(),
        });
        let (scroll, focus) =
            window.update(cx, |column, _, _| (column.scroll.clone(), column.focus.clone())).unwrap();
        let frames = |cx: &mut gpui_kit::TestAppContext| {
            cx.update_window(window.into(), |_, window, cx| {
                window.render_frame(cx);
                window.render_frame(cx);
            })
            .unwrap();
        };
        frames(cx);
        cx.update_window(window.into(), |_, window, cx| {
            window.press("a", cx);
            focus[7].focus(window, cx);
            window.render_frame(cx);
            // The frame that shows the scroll is asked for, not left to the next redraw for another reason.
            assert_eq!(window.simulate_next_frame(cx), 1, "a redraw is asked for");
        })
        .unwrap();
        frames(cx);
        // The eighth ends at 320 px; with 4 px round it, in a 100 px viewport.
        assert_eq!(scrolled(&scroll), 224.0);

        cx.update_window(window.into(), |_, window, cx| {
            focus[2].focus(window, cx);
        })
        .unwrap();
        frames(cx);
        assert_eq!(scrolled(&scroll), 76.0, "up to its top");

        cx.update_window(window.into(), |_, window, cx| {
            window.click(("item", 2usize), cx);
            focus[9].focus(window, cx);
        })
        .unwrap();
        frames(cx);
        assert_eq!(scrolled(&scroll), 76.0, "a pointer's focus does not scroll");
    }

    #[test]
    fn a_span_in_view_stays() {
        assert_eq!(nearest(50.0, 500.0, 100.0, 400.0, 150.0, 200.0), 50.0);
    }

    #[test]
    fn a_span_below_comes_up_to_the_bottom() {
        // 40 px below the viewport's end.
        assert_eq!(nearest(50.0, 500.0, 100.0, 400.0, 410.0, 440.0), 90.0);
    }

    #[test]
    fn a_span_above_comes_down_to_the_top() {
        assert_eq!(nearest(50.0, 500.0, 100.0, 400.0, 80.0, 110.0), 30.0);
    }

    #[test]
    fn a_span_longer_than_the_viewport_shows_its_start() {
        assert_eq!(nearest(0.0, 500.0, 100.0, 400.0, 450.0, 900.0), 350.0);
    }

    #[test]
    fn the_scroll_stays_within_the_area() {
        assert_eq!(nearest(10.0, 500.0, 100.0, 400.0, 95.0, 120.0), 5.0);
        assert_eq!(nearest(10.0, 0.0, 100.0, 400.0, 30.0, 120.0), 0.0);
        assert_eq!(nearest(480.0, 500.0, 100.0, 400.0, 400.0, 460.0), 500.0);
    }
}
