//! The frame of a panel: title row, optionally with actions on the right, over the content, which handles its own
//! scrolling. The title keeps its width (up to 3/5 of the row). With `fit`, the content keeps its natural height and
//! the layout gives the panel that much room (it reports the height to the workspace); where even that is not there (a
//! low panel window, a very small main window), it scrolls in a scroll area the frame brings along. A frame that is the
//! workspace's panel ([`PanelFrame::panel`]) is moved by its title while the layout is edited: the title then has the
//! grip in front and the tooltip.
//!
//! In a panel window ([`crate::panel_windows`]) the frame fills the window: square and without a border (the system
//! draws the window's edge and rounds it), its title row the window's title bar, which moves the window and has the
//! window's own controls at its end ([`set_chrome`]).
//!
//! GPUI clips children to a rectangle, not to rounded corners, so content that reaches a corner (a cue's colour stripe)
//! would stick out of the frame's curve. Over the content the frame paints the outside of each corner in the surface
//! behind it (the window's background, a dialog's card: `on`) and draws the border's arc again ([`corners`]).

use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Instant;

use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Bounds, CursorStyle, Div, FontWeight, Global, MouseButton, PathBuilder, Pixels,
    ScrollHandle, SharedString, Stateful, Window, WindowId, canvas, div, point, px, relative, rgb,
};

use crate::assets::Icon;
use crate::header::drag::{Moving, title_bar};
use crate::i18n::t;
use crate::panels::PanelId;
use crate::theme::{StyleExt, color, radius, space, text};
use crate::widgets::{HoverBar, Side, Tip, TipExt, icon, scroll_scope, smooth_wheel};
use crate::workspace;

/// What a panel window puts at the end of its panel's title row.
pub type Chrome = Rc<dyn Fn(&mut Window, &mut App) -> AnyElement>;

/// The panel windows' chrome, by window.
#[derive(Default)]
struct Chromes(HashMap<WindowId, Chrome>);

impl Global for Chromes {}

/// Makes the frames in window `id` the frame of a panel window, with `chrome` at the end of the title row; `None`
/// when the window goes.
pub fn set_chrome(id: WindowId, chrome: Option<Chrome>, cx: &mut App) {
    let chromes = &mut cx.default_global::<Chromes>().0;
    match chrome {
        Some(chrome) => chromes.insert(id, chrome),
        None => chromes.remove(&id),
    };
}

fn chrome_of(window: &Window, cx: &App) -> Option<Chrome> {
    cx.try_global::<Chromes>()?.0.get(&window.window_handle().window_id()).cloned()
}

/// Whether frames in `window` are a panel window's: square, without a border.
pub fn in_panel_window(window: &Window, cx: &App) -> bool {
    cx.try_global::<Chromes>()
        .is_some_and(|chromes| chromes.0.contains_key(&window.window_handle().window_id()))
}

/// The radius of the panel's bottom corners inside its border, for what fills the panel to its edges; `None` where they
/// are square (in a panel window).
pub fn inner_corner(window: &Window, cx: &App) -> Option<Pixels> {
    (!in_panel_window(window, cx)).then_some(radius::XL - px(1.0))
}

/// What a panel with nothing to show says instead (13 px, `muted_foreground`).
pub fn empty_note(id: &'static str, note: impl Into<SharedString>) -> Stateful<Div> {
    div()
        .id(id)
        .p(space(4.0))
        .text(text::arbitrary(13.0))
        .text_color(rgb(color::MUTED_FOREGROUND))
        .child(note.into())
}

/// The scroll area of a frame with `fit`, kept between frames.
#[derive(Default)]
struct FitScroll {
    handle: ScrollHandle,
    bar: HoverBar,
    /// The title row's height, as last laid out.
    head: Rc<Cell<f32>>,
}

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

    /// Actions on the right of the title row.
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
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let surface = self.surface;
        let chrome = chrome_of(window, cx);
        let in_window = chrome.is_some();
        let title =
            div().min_w_0().truncate().text(text::SM).font_weight(FontWeight::SEMIBOLD).child(self.title);
        let title = match self.panel.filter(|_| !in_window && workspace::movable(cx)) {
            // Up to 3/5 of the row, the grab cursor, the grip in `dim`.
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
                .touch_drag()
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
            .id("panel-head")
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
            .when(!self.actions.is_empty() || in_window, |this| {
                this.child(
                    div()
                        .flex()
                        .flex_1()
                        .min_w_0()
                        .items_center()
                        .justify_end()
                        .gap(space(3.0))
                        .when(!self.actions.is_empty(), |this| {
                            // In a panel window the row is the window's caption on Windows: a press would move the
                            // window instead of reaching the actions (see `header::drag`).
                            this.child(
                                div()
                                    .flex()
                                    .min_w_0()
                                    .items_center()
                                    .justify_end()
                                    .gap(space(3.0))
                                    .when(in_window, |this| this.occlude())
                                    .children(self.actions),
                            )
                        })
                        .children(chrome.as_ref().map(|chrome| chrome(window, cx))),
                )
            });
        // The title row moves the window.
        let head = if in_window {
            let moving =
                window.use_keyed_state("panel-window-moving", cx, |_, _| Moving::default()).read(cx).clone();
            title_bar(head, &moving)
        } else {
            head
        };
        let body = div().flex().flex_col().min_h_0().min_w_0().children(self.content);
        // GPUI clips to the border's outer edge: the clipping box sits inside it, so
        // content never draws over the border.
        let inside = div().flex().flex_col().size_full().min_h_0().min_w_0().overflow_hidden();
        // A panel window's panel takes the window's height, whatever it reports.
        let fit_panel = self.panel.filter(|_| !in_window);
        let inside = if self.fit {
            // Title row and content at their natural heights, measured for the layout (plus the border); the content
            // scrolls where the panel gets less.
            let area = window.use_keyed_state("panel-fit-scroll", cx, |_, _| FitScroll::default());
            let (handle, head_height) = {
                let area = area.read(cx);
                (area.handle.clone(), area.head.clone())
            };
            let bar = area.read(cx).bar.scrollbar(&handle, Instant::now());
            let measured_head = head_height.clone();
            let head = div().relative().flex_none().child(head).child(
                canvas(move |bounds, _, _| measured_head.set(f32::from(bounds.size.height)), |_, _, _, _| {})
                    .absolute()
                    .inset_0(),
            );
            let content = div().relative().flex().flex_col().child(body).children(fit_panel.map(|id| {
                canvas(
                    move |bounds, window, cx| {
                        // The border as it is laid out: whole device pixels, at 175 % wider than 1 px.
                        let borders = 2.0 * f32::from(window.pixel_snap(px(1.0)));
                        let height = head_height.get() + f32::from(bounds.size.height) + borders;
                        workspace::report_fit(id, height, cx)
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0()
            }));
            let scroller = scroll_scope(
                &handle,
                div()
                    .id("panel-fit-rows")
                    .size_full()
                    .overflow_y_scroll()
                    .restrict_scroll_to_axis()
                    .track_scroll(&handle)
                    .child(content),
            );
            let (hover, press, release, release_out) = (area.clone(), area.clone(), area.clone(), area);
            let scrolling = div()
                .id("panel-fit-area")
                .relative()
                .flex_1()
                .min_h_0()
                .overflow_hidden()
                .child(smooth_wheel("panel-fit-wheel", &handle))
                .child(scroller)
                .children(bar)
                .on_hover(move |hovered: &bool, _, cx| {
                    hover.update(cx, |area, cx| area.bar.hover(*hovered, cx))
                })
                // In the capture phase: the controls and the scrollbar take their own presses.
                .capture_any_mouse_down(move |_, _, cx| press.update(cx, |area, cx| area.bar.press(true, cx)))
                .capture_any_mouse_up(move |_, _, cx| {
                    release.update(cx, |area, cx| area.bar.press(false, cx))
                })
                .on_mouse_up_out(MouseButton::Left, move |_, _, cx| {
                    release_out.update(cx, |area, cx| area.bar.press(false, cx))
                });
            inside.child(head).child(scrolling)
        } else {
            inside.child(head).child(body.flex_1())
        };
        let frame = div()
            .flex()
            .flex_col()
            .size_full()
            .min_h_0()
            .min_w_0()
            .bg(rgb(color::PANEL))
            .when(!in_window, |this| this.rounded(radius::XL).border_1().border_color(rgb(color::LINE)))
            .child(inside);
        // A wrapper without a border, so the overlay's box is exactly the frame's.
        div().relative().flex().flex_col().size_full().min_h_0().min_w_0().child(frame).when(
            !in_window,
            |this| {
                this.child(
                    canvas(|_, _, _| {}, move |bounds, _, window, _| corners(bounds, surface, window))
                        .absolute()
                        .inset_0(),
                )
            },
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

#[cfg(test)]
mod tests {
    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{Context, ScrollDelta, ScrollEvent, TestAppContext, TestSupportExt};

    use super::*;

    /// A panel with an action, in something that tells whether the pointer reaches what is behind the action.
    #[derive(Default)]
    struct WithAction {
        behind: bool,
    }

    impl Render for WithAction {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let action = div().id("action").test_support().size(px(30.0));
            div()
                .id("behind")
                .w(px(400.0))
                .h(px(200.0))
                .on_hover(cx.listener(|this, hovered: &bool, _, _| this.behind = *hovered))
                .child(PanelFrame::new("Soundboard").actions(action))
        }
    }

    /// In a panel window the title row moves the window, but not where its actions are: they take the press.
    #[gpui_kit::test]
    fn a_panel_windows_actions_are_not_its_caption(cx: &mut TestAppContext) {
        crate::theme::init_test(cx);
        for in_window in [false, true] {
            let (view, window) = cx.add_window_view(|_, _| WithAction::default());
            let action = window.update(|window, cx| {
                let chrome: Chrome = Rc::new(|_, _| div().into_any_element());
                set_chrome(window.window_handle().window_id(), in_window.then_some(chrome), cx);
                window.refresh();
                window.render_frame(cx);
                window.find("action").bounds()
            });
            let beside = point(action.left() - px(20.0), action.center().y);
            for (at, behind) in [(beside, true), (action.center(), !in_window), (beside, true)] {
                window.simulate_mouse_move(at, None, gpui_kit::Modifiers::default());
                window.run_until_parked();
                assert_eq!(window.read_entity(&view, |view, _| view.behind), behind, "{in_window} {at:?}");
            }
        }
    }

    /// A fit panel given less room than its content needs.
    struct Short;

    impl Render for Short {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let content = div().id("content").test_support().h(px(200.0));
            div()
                .w(px(300.0))
                .h(px(120.0))
                .flex()
                .flex_col()
                .child(PanelFrame::new("Transport").panel(PanelId::Transport).fit().child(content))
        }
    }

    /// Where the room is short, the content scrolls instead of being cut off, and the layout still learns its
    /// natural height (the title row's, the content's and the border).
    #[gpui_kit::test]
    fn a_short_fit_panel_scrolls_and_reports_its_natural_height(cx: &mut TestAppContext) {
        crate::theme::init_test(cx);
        let (_, window) = cx.add_window_view(|_, _| Short);
        let top = window.update(|window, cx| {
            window.render_frame(cx);
            window.find("content").bounds().origin.y
        });
        // The content starts under the frame's 1 px border and the title row.
        let head = f32::from(top) - 1.0;
        assert!(head > 0.0);
        let reported = window.update(|_, cx| workspace::reported_fit(PanelId::Transport, cx));
        assert_eq!(reported, Some(head + 200.0 + 2.0));

        let at =
            window.update(|window, _| window.find("content").bounds().origin + point(px(10.0), px(10.0)));
        window.simulate_mouse_move(at, None, gpui_kit::Modifiers::default());
        window.simulate_event(ScrollEvent {
            position: at,
            delta: ScrollDelta::Pixels(point(px(0.0), px(-40.0))),
            ..Default::default()
        });
        let moved = window.update(|window, cx| {
            window.render_frame(cx);
            window.find("content").bounds().origin.y
        });
        assert_eq!(top - moved, px(40.0));

        // Sideways, by a touchpad or a tilted wheel, is not up or down.
        for delta in [
            ScrollDelta::Pixels(point(px(-40.0), px(0.0))),
            ScrollDelta::Pixels(point(px(-40.0), px(-3.0))),
            ScrollDelta::Lines(point(-3.0, 0.0)),
        ] {
            window.simulate_event(ScrollEvent { position: at, delta, ..Default::default() });
            let after = window.update(|window, cx| {
                window.render_frame(cx);
                window.find("content").bounds().origin.y
            });
            assert_eq!(after, moved, "{delta:?}");
        }
    }

    /// A fit panel as high as it reported to need.
    struct Fitting;

    impl Render for Fitting {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let height = workspace::reported_fit(PanelId::Transport, cx).unwrap_or(400.0);
            let content = div().id("content").test_support().h(px(200.0));
            div()
                .w(px(300.0))
                .h(px(height))
                .flex()
                .flex_col()
                .child(PanelFrame::new("Transport").panel(PanelId::Transport).fit().child(content))
        }
    }

    /// At the height it reports nothing is left to scroll, also where the display scale makes the border wider or
    /// narrower than 1 px.
    #[gpui_kit::test]
    fn a_fit_panel_at_its_natural_height_does_not_scroll(cx: &mut TestAppContext) {
        crate::theme::init_test(cx);
        let (_, window) = cx.add_window_view(|_, _| Fitting);
        for scale in [1.0, 1.25, 1.5, 1.75, 2.0, 2.25, 2.5, 2.75, 3.0] {
            window.simulate_scale_factor_change(scale);
            let before = window.update(|window, cx| {
                assert_eq!(window.scale_factor(), scale);
                // The first frame reports the height, the second has it.
                window.render_frame(cx);
                window.refresh();
                window.render_frame(cx);
                window.find("content").bounds()
            });
            let at = before.origin + point(px(10.0), px(10.0));
            window.simulate_mouse_move(at, None, gpui_kit::Modifiers::default());
            window.simulate_event(ScrollEvent {
                position: at,
                delta: ScrollDelta::Pixels(point(px(0.0), px(-40.0))),
                ..Default::default()
            });
            let after = window.update(|window, cx| {
                window.render_frame(cx);
                window.find("content").bounds()
            });
            assert_eq!(before.origin.y, after.origin.y, "at scale {scale}");
        }
    }
}
