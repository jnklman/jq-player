//! The frame of a panel (`app/src/components/layout/PanelFrame.svelte`): title row, optionally with actions on the
//! right, over the content, which handles its own scrolling. The title keeps its width (up to 3/5 of the row).
//! With `fit`, the content keeps its natural height and the layout gives the panel that much room.
//!
//! GPUI clips children to a rectangle, not to rounded corners, so content that reaches a corner (a cue's colour
//! stripe) would stick out of the curve the web UI's `overflow-hidden` cuts it to. Over the content the frame
//! paints the outside of each corner in the surface behind it (the window's background, a dialog's card: `on`) and
//! draws the border's arc again ([`corners`]).

use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Bounds, FontWeight, PathBuilder, Pixels, SharedString, Window, canvas, div, point, px,
    relative, rgb,
};

use crate::theme::{StyleExt, color, radius, space, text};

#[derive(IntoElement)]
pub struct PanelFrame {
    title: SharedString,
    fit: bool,
    /// The colour around the frame, which its corners are painted in.
    surface: u32,
    actions: Vec<AnyElement>,
    content: Vec<AnyElement>,
}

impl PanelFrame {
    pub fn new(title: impl Into<SharedString>) -> Self {
        Self {
            title: title.into(),
            fit: false,
            surface: color::BACKGROUND,
            actions: Vec::new(),
            content: Vec::new(),
        }
    }

    /// Actions on the right of the title row (`actions` snippet).
    pub fn actions(mut self, actions: impl IntoElement) -> Self {
        self.actions.push(actions.into_any_element());
        self
    }

    /// Drawn on `surface` (a dialog's `CARD`), not on the window's background.
    pub fn on(mut self, surface: u32) -> Self {
        self.surface = surface;
        self
    }

    /// The content keeps its natural height.
    pub fn fit(mut self) -> Self {
        self.fit = true;
        self
    }
}

impl ParentElement for PanelFrame {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.content.extend(elements);
    }
}

impl RenderOnce for PanelFrame {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let surface = self.surface;
        let head = div()
            .flex()
            .flex_none()
            .items_center()
            .justify_between()
            .gap(space(3.0))
            .border_b_1()
            .border_color(rgb(color::LINE))
            .px(space(4.0))
            .py(space(3.0))
            .child(
                div()
                    .max_w(relative(0.6))
                    .flex_none()
                    .truncate()
                    .text(text::SM)
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(self.title),
            )
            .when(!self.actions.is_empty(), |this| {
                this.child(
                    div()
                        .flex()
                        .flex_1()
                        .min_w_0()
                        .items_center()
                        .justify_end()
                        .gap(space(3.0))
                        .children(self.actions),
                )
            });
        let body = div().flex().flex_col().min_h_0().min_w_0().children(self.content);
        // GPUI clips to the border's outer edge, the browser inside the border: the clipping box sits inside it, so
        // content never draws over the border.
        let inside = div()
            .flex()
            .flex_col()
            .size_full()
            .min_h_0()
            .min_w_0()
            .overflow_hidden()
            .child(head)
            .child(if self.fit { body } else { body.flex_1() });
        let frame = div()
            .flex()
            .flex_col()
            .size_full()
            .min_h_0()
            .min_w_0()
            .bg(rgb(color::PANEL))
            .rounded(radius::XL)
            .border_1()
            .border_color(rgb(color::LINE))
            .child(inside);
        // A wrapper without a border, so the overlay's box is exactly the frame's.
        div().relative().flex().flex_col().size_full().min_h_0().min_w_0().child(frame).child(
            canvas(|_, _, _| {}, move |bounds, _, window, _| corners(bounds, surface, window))
                .absolute()
                .inset_0(),
        )
    }
}

/// Paints the outside of the frame's four rounded corners in `surface` and draws the border's arc over it, hiding
/// whatever the content drew there.
fn corners(bounds: Bounds<Pixels>, surface: u32, window: &mut Window) {
    let size = radius::XL;
    let half = px(0.5); // half the border's width: its arc runs along the middle
    // Each corner with the direction into the frame, and whether going clockwise along its curve starts on the
    // vertical edge (top left, bottom right) or on the horizontal one.
    let corners = [
        (bounds.origin, 1.0, 1.0, true),
        (bounds.top_right(), -1.0, 1.0, false),
        (bounds.bottom_right(), -1.0, -1.0, true),
        (bounds.bottom_left(), 1.0, -1.0, false),
    ];
    for (corner, across, down, vertical_first) in corners {
        let at = |x: Pixels, y: Pixels| point(corner.x + x * across, corner.y + y * down);
        // The curve's ends at `inset` from the edges, clockwise.
        let ends = |inset: Pixels| {
            let (vertical, horizontal) = (at(inset, size), at(size, inset));
            if vertical_first { (vertical, horizontal) } else { (horizontal, vertical) }
        };
        let (from, to) = ends(px(0.0));
        let mut outside = PathBuilder::fill();
        outside.move_to(corner);
        outside.line_to(from);
        outside.arc_to(point(size, size), px(0.0), false, true, to);
        outside.close();
        if let Ok(path) = outside.build() {
            window.paint_path(path, rgb(surface));
        }
        let (from, to) = ends(half);
        let mut arc = PathBuilder::stroke(half * 2.0);
        arc.move_to(from);
        arc.arc_to(point(size - half, size - half), px(0.0), false, true, to);
        if let Ok(path) = arc.build() {
            window.paint_path(path, rgb(color::LINE));
        }
    }
}
