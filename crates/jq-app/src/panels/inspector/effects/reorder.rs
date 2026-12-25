//! An effect of the chain dragged to another place by its handle: a press and a move past a few pixels picks it up; a
//! line in `primary` shows where it would go, and there it goes when it is let go.

use std::cell::RefCell;
use std::rc::Rc;

use gpui_kit::prelude::*;
use gpui_kit::{
    Bounds, Context, DispatchPhase, MouseButton, MouseMoveEvent, MouseUpEvent, Pixels, TestSupportExt,
    canvas, div, px, rgb,
};

use super::ChainView;
use crate::theme::color;

/// How far the pointer travels before the effect moves.
const TOLERANCE: f32 = 4.0;

/// Where the blocks of the chain were drawn last, in the window.
pub(super) type Blocks = Rc<RefCell<Vec<Bounds<Pixels>>>>;

pub(super) struct Reorder {
    from: usize,
    /// Where the pointer went down, and where it is.
    pressed: Pixels,
    at: Pixels,
    started: bool,
}

impl Reorder {
    pub(super) fn new(from: usize, at: Pixels) -> Self {
        Self { from, pressed: at, at, started: false }
    }

    /// The effect on its way to another place.
    pub(super) fn moving(&self) -> Option<usize> {
        self.started.then_some(self.from)
    }

    /// The place it would get, counted without it.
    fn to(&self, blocks: &[Bounds<Pixels>]) -> usize {
        let others = blocks.iter().enumerate().filter(|(i, _)| *i != self.from);
        others.filter(|(_, block)| block.center().y < self.at).count()
    }

    /// The height (window) of the line that shows it.
    fn line(&self, blocks: &[Bounds<Pixels>]) -> Option<Pixels> {
        let others: Vec<_> = (0..blocks.len()).filter(|i| *i != self.from).map(|i| blocks[i]).collect();
        let to = self.to(blocks);
        let below = others.get(to).map(|block| block.top());
        below.or_else(|| others.last().map(|block| block.bottom()))
    }
}

impl ChainView {
    fn pointer_moved(&mut self, e: &MouseMoveEvent, cx: &mut Context<Self>) {
        let Some(reorder) = &mut self.reorder else { return };
        if e.pressed_button != Some(MouseButton::Left) {
            // Let go where the window did not hear it.
            self.reorder = None;
            return cx.notify();
        }
        reorder.at = e.position.y;
        reorder.started |= f32::from((reorder.at - reorder.pressed).abs()) > TOLERANCE;
        if reorder.started {
            cx.notify();
        }
    }

    fn dropped(&mut self, cx: &mut Context<Self>) {
        let Some(reorder) = self.reorder.take() else { return };
        cx.notify();
        let to = reorder.to(&self.blocks.borrow());
        if reorder.started {
            self.move_to(reorder.from, to, cx);
        }
    }

    /// Follows the pointer anywhere in the window while a handle is pressed.
    pub(super) fn reorder_listeners(&self, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
        self.reorder.as_ref()?;
        let this = cx.entity().downgrade();
        let listeners = canvas(
            |_, _, _| {},
            move |_, _, window, _| {
                let moving = this.clone();
                window.on_mouse_event(move |e: &MouseMoveEvent, phase, _, cx| {
                    if phase == DispatchPhase::Capture {
                        let _ = moving.update(cx, |this, cx| this.pointer_moved(e, cx));
                    }
                });
                window.on_mouse_event(move |e: &MouseUpEvent, phase, _, cx| {
                    if phase == DispatchPhase::Capture && e.button == MouseButton::Left {
                        let _ = this.update(cx, |this, cx| this.dropped(cx));
                    }
                });
            },
        );
        Some(listeners.absolute().size_0())
    }

    /// The line where the dragged effect would go, in the list of blocks, whose top the first block marks.
    pub(super) fn reorder_line(&self) -> Option<impl IntoElement + use<>> {
        let blocks = self.blocks.borrow();
        let line = self.reorder.as_ref().filter(|reorder| reorder.started)?.line(&blocks)?;
        let top = blocks.first()?.top();
        Some(
            div()
                .id("effect-drop-line")
                .absolute()
                .top(line - top - px(1.0))
                .left_0()
                .right_0()
                .h(px(2.0))
                .rounded(px(1.0))
                .bg(rgb(color::PRIMARY))
                .test_support(),
        )
    }
}
