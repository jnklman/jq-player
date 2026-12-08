//! The frame of a panel (`app/src/components/layout/PanelFrame.svelte`): title row, optionally with actions on the
//! right, over the content, which handles its own scrolling. The title keeps its width (up to 3/5 of the row).
//! With `fit`, the content keeps its natural height and the layout gives the panel that much room (it reports the
//! height to the workspace). A frame that is the workspace's panel ([`PanelFrame::panel`]) is moved by its title
//! while the layout is edited: the title then has the grip in front and the tooltip.
//!
//! GPUI clips children to a rectangle, not to rounded corners, so content that reaches a corner (a cue's colour
//! stripe) would stick out of the curve the web UI's `overflow-hidden` cuts it to. Over the content the frame
//! paints the outside of each corner in the surface behind it (the window's background, a dialog's card: `on`) and
//! draws the border's arc again ([`corners`]).

use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Bounds, CursorStyle, FontWeight, MouseButton, PathBuilder, Pixels, SharedString, Window,
    canvas, div, point, px, relative, rgb,
};

use crate::assets::Icon;
use crate::i18n::t;
use crate::panels::PanelId;
use crate::theme::{StyleExt, color, radius, space, text};
use crate::widgets::{Side, Tip, TipExt, icon};
use crate::workspace;

#[derive(IntoElement)]
pub struct PanelFrame {
    title: SharedString,
    /// The workspace's panel this frame is.
    panel: Option<PanelId>,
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
            panel: None,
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

    /// The frame of the workspace's panel `id` (not of one drawn elsewhere, the group dialog's inspector).
    pub fn panel(mut self, id: PanelId) -> Self {
        self.panel = Some(id);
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
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let surface = self.surface;
        let title =
            div().min_w_0().truncate().text(text::SM).font_weight(FontWeight::SEMIBOLD).child(self.title);
        let title = match self.panel.filter(|_| workspace::movable(cx)) {
            // `-ml-1.5 flex max-w-3/5 min-w-0 shrink-0 cursor-grab items-center gap-1`, the grip in `text-dim`.
            Some(id) => div()
                .id("panel-grip")
                .flex()
                .flex_none()
                .max_w(relative(0.6))
                .min_w_0()
                .ml(space(-1.5))
                .items_center()
                .gap(space(1.0))
                .cursor(CursorStyle::OpenHand)
                .child(icon(Icon::DotsSixVertical, px(16.8)).text_color(rgb(color::DIM)))
                .child(title)
                .on_mouse_down(MouseButton::Left, move |e, window, cx| {
                    window.prevent_default();
                    cx.stop_propagation();
                    workspace::start_move(id, e.position, window, cx);
                })
                .with_tip(Tip::new(t!("layout.drag_panel")).side(Side::Bottom))
                .into_any_element(),
            None => div().max_w(relative(0.6)).flex_none().min_w_0().child(title).into_any_element(),
        };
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
            .child(title)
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
        let inside = div().flex().flex_col().size_full().min_h_0().min_w_0().overflow_hidden();
        let inside = match (self.fit, self.panel) {
            // Title row and content at their natural heights, measured for the layout (plus the border).
            (true, Some(id)) => inside.child(
                div().relative().flex().flex_col().flex_none().child(head).child(body).child(
                    canvas(
                        move |bounds, _, cx| {
                            workspace::report_fit(id, f32::from(bounds.size.height) + 2.0, cx)
                        },
                        |_, _, _, _| {},
                    )
                    .absolute()
                    .inset_0(),
                ),
            ),
            (true, None) => inside.child(head).child(body),
            (false, _) => inside.child(head).child(body.flex_1()),
        };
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
