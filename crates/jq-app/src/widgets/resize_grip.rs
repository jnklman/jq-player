//! The grip of a box the operator may make taller or shorter: a browser's two diagonal lines in the
//! bottom right corner; dragging them changes the height, following the pointer anywhere in the window until the
//! button is let go. Hand-built: neither gpui-component nor gpui-base has a resizable box. The grip is no Tab stop,
//! as the browser's is none.

use gpui_kit::prelude::*;
use gpui_kit::{
    App, CursorStyle, DispatchPhase, Entity, MouseButton, MouseMoveEvent, MouseUpEvent, PathBuilder, Pixels,
    TestSupportExt, canvas, div, point, px, rgb,
};

use crate::theme::color;

/// The grip's square.
const SIZE: Pixels = px(14.0);

/// A box's height as the grip leaves it, and the drag under way.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Resizable {
    pub height: Pixels,
    min: Pixels,
    /// The pointer's y and the height where the drag began.
    drag: Option<(Pixels, Pixels)>,
}

impl Resizable {
    /// Starts at `height`, never below `min`.
    pub fn new(height: Pixels, min: Pixels) -> Self {
        Self { height, min, drag: None }
    }

    pub fn press(&mut self, y: Pixels) {
        self.drag = Some((y, self.height));
    }

    /// The pointer at `y`: the height follows it while dragging. Whether the height changed.
    pub fn moved(&mut self, y: Pixels) -> bool {
        let Some((from, start)) = self.drag else { return false };
        let height = (start + (y - from)).max(self.min);
        let changed = height != self.height;
        self.height = height;
        changed
    }

    pub fn release(&mut self) {
        self.drag = None;
    }

    pub fn dragging(&self) -> bool {
        self.drag.is_some()
    }
}

/// The grip of the box whose [`Resizable`] `state` reaches in `owner`; place it in the box (which is `relative`).
pub fn resize_grip<V: 'static>(
    id: &'static str,
    owner: &Entity<V>,
    state: fn(&mut V) -> &mut Resizable,
    dragging: bool,
) -> impl IntoElement {
    let (pressing, moving, releasing) = (owner.clone(), owner.clone(), owner.clone());
    let grip = canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            // Two lines from the bottom edge to the right edge, as the browser draws them.
            let corner = bounds.origin + point(bounds.size.width, bounds.size.height);
            for (from, width) in [(px(10.0), px(1.0)), (px(5.0), px(1.0))] {
                let mut path = PathBuilder::stroke(width);
                path.move_to(corner + point(-from, px(-2.0)));
                path.line_to(corner + point(px(-2.0), -from));
                if let Ok(path) = path.build() {
                    window.paint_path(path, rgb(color::MUTED_FOREGROUND));
                }
            }
            if dragging {
                window.set_window_cursor_style(CursorStyle::ResizeUpDown);
                let moving = moving.clone();
                window.on_mouse_event(move |e: &MouseMoveEvent, phase, _, cx: &mut App| {
                    if phase == DispatchPhase::Bubble {
                        moving.update(cx, |owner, cx| {
                            if e.pressed_button != Some(MouseButton::Left) {
                                // Let go where the window did not hear it.
                                state(owner).release();
                                cx.notify();
                            } else if state(owner).moved(e.position.y) {
                                cx.notify();
                            }
                        });
                    }
                });
                let releasing = releasing.clone();
                window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx: &mut App| {
                    if phase == DispatchPhase::Bubble {
                        releasing.update(cx, |owner, cx| {
                            state(owner).release();
                            cx.notify();
                        });
                    }
                });
            }
        },
    )
    .size_full();
    div()
        .id(id)
        .absolute()
        .right_0()
        .bottom_0()
        .size(SIZE)
        .cursor(CursorStyle::ResizeUpDown)
        .touch_drag()
        .on_mouse_down(MouseButton::Left, move |e, window, cx| {
            // Neither the field's focus nor a text selection starts here.
            window.prevent_default();
            cx.stop_propagation();
            pressing.update(cx, |owner, cx| {
                state(owner).press(e.position.y);
                cx.notify();
            });
        })
        .child(grip)
        .test_support()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_height_follows_the_drag_down_to_its_least() {
        let mut box_ = Resizable::new(px(288.0), px(64.0));
        assert!(!box_.moved(px(500.0)), "no drag, no change");
        box_.press(px(400.0));
        assert!(box_.moved(px(450.0)));
        assert_eq!(box_.height, px(338.0));
        box_.moved(px(0.0));
        assert_eq!(box_.height, px(64.0), "never below its least");
        box_.release();
        assert!(!box_.dragging());
        assert!(!box_.moved(px(800.0)));
    }
}
