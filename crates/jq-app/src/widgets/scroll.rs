//! When a scroll area shows its scrollbar: while the pointer is over the area or a drag that started there goes on;
//! after it left, 100 ms more, then it fades out in 200 ms. Scrolling by itself (following the playhead) shows nothing.
//!
//! gpui-base's [`Scrollbar`] shows on hovering its own thin track only and lingers 2 s (gpui-component's timing), so
//! the view keeps a [`HoverBar`], feeds it the area's hover and presses, and draws the scrollbar it hands out
//! ([`HoverBar::scrollbar`]): shown at once while wanted, fading in the theme's exit time ([`style_scrollbars`]),
//! not drawn at all afterwards.

use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui_kit::base::{Scrollbar, ScrollbarHandle, ScrollbarMode, ScrollbarMotion};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Axis, Bounds, Context, DispatchPhase, Div, HitboxBehavior, MouseButton, Pixels,
    ScrollDelta, ScrollEvent, ScrollHandle, Stateful, Task, canvas, point, px,
};

use super::{scroll_scope, smooth_wheel};
use crate::theme::{alpha, color};

/// How long the scrollbar stays after the pointer left.
pub const HIDE_DELAY: Duration = Duration::from_millis(100);
/// The fade-out.
pub const FADE: Duration = Duration::from_millis(200);

/// Gives every scrollbar the app's timing: shown at once, held no longer than the hide delay after the last scroll,
/// faded out in 200 ms. Call after gpui-component's theme is set, which projects its own timing.
pub fn style_scrollbars(cx: &mut App) {
    let base = gpui_kit::base::Theme::global_mut(cx);
    let motion = ScrollbarMotion::default().with_idle(HIDE_DELAY).with_exit(FADE);
    base.scrollbar = base.scrollbar.clone().with_motion(motion);
}

/// The width of the track that takes presses (gpui-base's).
const TRACK: Pixels = px(16.0);

/// Distance from the bottom that still counts as "at the bottom".
const SLACK: Pixels = px(8.0);

/// Keeps a scroll area at its bottom while content is added, like a terminal: scrolling up releases it, scrolling back
/// down to the bottom engages it again.
///
/// Whether it sticks is state, not read from the position on each frame: a wheel notch glides up in small steps
/// (`smooth.rs`) and a touchpad sends a few pixels at a time, both still within [`SLACK`] of the bottom at first, and
/// pinning them back on every render (the running cues render with every state frame) would let nobody scroll away.
/// So an upward scroll releases it at once ([`StickToBottom::input`], ahead of the area's own wheel handling), and it
/// engages again only once the position, after having left the bottom, is back there (or moving down).
#[derive(Clone)]
pub struct StickToBottom(Rc<Cell<Stick>>);

#[derive(Clone, Copy, Debug, PartialEq)]
struct Stick {
    stuck: bool,
    /// Released by an upward scroll that has not yet left the bottom's slack: being there does not engage it.
    held: bool,
}

impl Default for StickToBottom {
    fn default() -> Self {
        Self(Rc::new(Cell::new(Stick { stuck: true, held: false })))
    }
}

impl StickToBottom {
    /// Call on every render of the view that draws the area with `handle`, before its layout: where the last frame
    /// left the area decides whether it sticks, and while it does, it stays at the bottom after this frame's layout.
    pub fn render(&self, handle: &ScrollHandle) {
        let stick = self.next(at_bottom(-handle.offset().y, handle.max_offset().y));
        if stick.stuck {
            handle.scroll_to_bottom();
        }
    }

    fn next(&self, bottom: bool) -> Stick {
        let mut stick = self.0.get();
        if !bottom {
            stick.held = false;
        }
        if !stick.held {
            stick.stuck = bottom;
        }
        self.0.set(stick);
        stick
    }

    /// A wheel or touchpad scroll over the area (`up`: towards the top), when it has anything to scroll.
    fn scrolled(&self, up: bool) {
        self.0.set(if up {
            Stick { stuck: false, held: true }
        } else {
            Stick { held: false, ..self.0.get() }
        });
    }

    /// Watches the wheel over the area of `handle`. Put it into the area's wrapper before [`super::smooth_wheel`]
    /// (which takes the notches it glides), covering the wrapper (`absolute inset_0`; draws nothing, takes no clicks).
    pub fn input(&self, handle: &ScrollHandle) -> impl IntoElement {
        let stick = self.clone();
        let handle = handle.clone();
        canvas(
            |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
            move |_, hitbox, window, _| {
                window.on_mouse_event(move |e: &ScrollEvent, phase, window, _| {
                    if phase != DispatchPhase::Capture || !hitbox.should_handle_scroll(window) {
                        return;
                    }
                    let delta = match e.delta {
                        ScrollDelta::Lines(lines) => lines.y,
                        // Mostly sideways: not this area's.
                        ScrollDelta::Pixels(pixels) if pixels.y.abs() < pixels.x.abs() => 0.0,
                        ScrollDelta::Pixels(pixels) => f32::from(pixels.y),
                    };
                    if delta != 0.0 && handle.max_offset().y > px(0.0) {
                        stick.scrolled(delta > 0.0);
                    }
                });
            },
        )
        .absolute()
        .inset_0()
    }
}

/// Whether an area scrolled down by `scrolled` of `max` is at its bottom.
fn at_bottom(scrolled: Pixels, max: Pixels) -> bool {
    max - scrolled <= SLACK
}

/// Feeds a scroll area's [`HoverBar`].
pub trait HoverBarExt: StatefulInteractiveElement {
    /// Tells the view's bar (`bar` picks it) when the pointer is over the area and while a button pressed in it is down.
    /// In the capture phase: what is in the area and the scrollbar take their own presses.
    fn hover_bar<V: 'static>(self, bar: fn(&mut V) -> &mut HoverBar, cx: &Context<V>) -> Self {
        self.on_hover(cx.listener(move |this, hovered: &bool, _, cx| bar(this).hover(*hovered, cx)))
            .capture_any_mouse_down(cx.listener(move |this, _, _, cx| bar(this).press(true, cx)))
            .capture_any_mouse_up(cx.listener(move |this, _, _, cx| bar(this).press(false, cx)))
            .on_mouse_up_out(MouseButton::Left, cx.listener(move |this, _, _, cx| bar(this).press(false, cx)))
    }
}

impl<E: StatefulInteractiveElement> HoverBarExt for E {}

/// `area` (with its id and its place in the layout) as a scroll area: a wheel notch glides, the scrollbar shows on hover
/// (the view's `shown`, which `bar` picks) and `scroller`, which fills it, scrolls up and down. The scroller's children
/// are the ones [`ScrollHandle::scroll_to_item`] reaches; what `area` holds already lies behind it.
pub fn scroll_area<V: 'static>(
    area: Stateful<Div>,
    scroll: &ScrollHandle,
    shown: &HoverBar,
    bar: fn(&mut V) -> &mut HoverBar,
    scroller: impl StatefulInteractiveElement + Styled + IntoElement,
    cx: &Context<V>,
) -> Stateful<Div> {
    let scroller = scroller.size_full().overflow_y_scroll().restrict_scroll_to_axis().track_scroll(scroll);
    area.relative()
        .min_h_0()
        .overflow_hidden()
        .child(smooth_wheel("wheel", scroll))
        .child(scroll_scope(scroll, scroller))
        .children(shown.scrollbar(scroll, Instant::now()))
        .hover_bar(bar, cx)
}

/// A scroll area's pointer state, for [`HoverBar::scrollbar`].
#[derive(Default)]
pub struct HoverBar {
    hovered: bool,
    pressed: bool,
    /// When the pointer left (or the drag ended outside).
    left: Option<Instant>,
    _hiding: Option<Task<()>>,
}

impl HoverBar {
    /// How the scrollbar shows at `now`: `None`, not at all.
    pub fn mode(&self, now: Instant) -> Option<ScrollbarMode> {
        if self.hovered || self.pressed {
            return Some(ScrollbarMode::Always);
        }
        let since = now.saturating_duration_since(self.left?);
        if since < HIDE_DELAY {
            Some(ScrollbarMode::Always)
        } else if since < HIDE_DELAY + FADE {
            // Not hovered on its own track: fades out.
            Some(ScrollbarMode::Hover)
        } else {
            None
        }
    }

    /// The pointer entered (`true`) or left the area.
    pub fn hover<V: 'static>(&mut self, hovered: bool, cx: &mut Context<V>) {
        self.hovered = hovered;
        self.changed(cx);
    }

    /// A mouse button went down in the area (`true`) or up anywhere.
    pub fn press<V: 'static>(&mut self, pressed: bool, cx: &mut Context<V>) {
        self.pressed = pressed;
        self.changed(cx);
    }

    fn changed<V: 'static>(&mut self, cx: &mut Context<V>) {
        if self.hovered || self.pressed {
            self.left = None;
            self._hiding = None;
        } else if self.left.is_none() {
            self.left = Some(cx.background_executor().now());
            // Draws again when the hold ends (the fade starts) and when the fade is over.
            self._hiding = Some(cx.spawn(async move |this, cx| {
                for wait in [HIDE_DELAY, FADE] {
                    cx.background_executor().timer(wait).await;
                    if this.update(cx, |_, cx| cx.notify()).is_err() {
                        return;
                    }
                }
            }));
        }
        cx.notify();
    }

    /// The vertical scrollbar of `handle` as it shows at `now` (empty: not at all).
    pub fn scrollbar<H: ScrollbarHandle + Clone>(&self, handle: &H, now: Instant) -> Vec<AnyElement> {
        self.mode(now).map(|mode| bar(handle, Axis::Vertical, mode)).unwrap_or_default()
    }

    /// The horizontal scrollbar of `handle` as it shows at `now` (empty: not at all).
    pub fn sideways_scrollbar<H: ScrollbarHandle + Clone>(
        &self,
        handle: &H,
        now: Instant,
    ) -> Vec<AnyElement> {
        self.mode(now).map(|mode| bar(handle, Axis::Horizontal, mode)).unwrap_or_default()
    }
}

/// The scrollbar of a box that scrolls without a scroll area (a long popover): shown whenever the content does not fit,
/// the same thumb as a scroll area's.
pub fn native_scrollbar<H: ScrollbarHandle + Clone>(handle: &H) -> Vec<AnyElement> {
    bar(handle, Axis::Vertical, ScrollbarMode::Always)
}

/// The scrollbar of `handle`, and over its track what keeps a finger there from scrolling the area instead of dragging
/// the thumb (`touch_drag`; gpui-base's [`Scrollbar`] takes no such mark).
fn bar<H: ScrollbarHandle + Clone>(handle: &H, axis: Axis, mode: ScrollbarMode) -> Vec<AnyElement> {
    let scrollbar = match axis {
        Axis::Vertical => Scrollbar::vertical(handle),
        Axis::Horizontal => Scrollbar::horizontal(handle),
    };
    let handle = handle.clone();
    let track = canvas(
        move |_, window, _| {
            let (view, content) = (handle.viewport_bounds(), handle.content_size());
            let scrolls = match axis {
                Axis::Vertical => content.height > view.size.height,
                Axis::Horizontal => content.width > view.size.width,
            };
            if scrolls {
                let track = match axis {
                    Axis::Vertical => {
                        Bounds::from_corners(view.top_right() - point(TRACK, px(0.0)), view.bottom_right())
                    }
                    Axis::Horizontal => {
                        Bounds::from_corners(view.bottom_left() - point(px(0.0), TRACK), view.bottom_right())
                    }
                };
                let hitbox = window.insert_hitbox(track, HitboxBehavior::Normal);
                window.insert_touch_drag_hitbox(&hitbox);
            }
        },
        |_, _, _, _| {},
    )
    .absolute()
    .size_0();
    vec![thumb(scrollbar.mode(mode)).into_any_element(), track.into_any_element()]
}

/// The app's thumb: 6 px, `dim` at 40 %, 70 % while hovered.
fn thumb(scrollbar: Scrollbar) -> Scrollbar {
    scrollbar.styles(|styles| {
        styles
            .thumb(|thumb| thumb.bg(alpha(color::DIM, 0.4)).width(px(6.0)).radius(px(3.0)))
            .thumb_hover(|thumb| thumb.bg(alpha(color::DIM, 0.7)).width(px(6.0)).radius(px(3.0)))
            .thumb_active(|thumb| thumb.bg(alpha(color::DIM, 0.7)).width(px(6.0)).radius(px(3.0)))
    })
}

#[cfg(test)]
mod tests {
    use gpui_kit::{TestAppContext, Window, div};

    use super::*;

    struct Area(HoverBar);

    impl Render for Area {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
        }
    }

    fn mode(cx: &mut TestAppContext, area: &gpui_kit::Entity<Area>) -> Option<ScrollbarMode> {
        let now = cx.executor().now();
        area.read_with(cx, |area, _| area.0.mode(now))
    }

    #[test]
    fn the_bottom_has_some_slack() {
        assert!(at_bottom(px(0.0), px(0.0)));
        assert!(at_bottom(px(95.0), px(100.0)));
        assert!(!at_bottom(px(50.0), px(100.0)));
    }

    #[test]
    fn scrolling_up_releases_it_until_it_is_back_at_the_bottom() {
        let stick = StickToBottom::default();
        assert!(stick.next(true).stuck, "sticks from the start");
        // A notch up: still within the slack while it glides, but released.
        stick.scrolled(true);
        assert!(!stick.next(true).stuck);
        assert!(!stick.next(false).stuck, "left the bottom");
        assert!(stick.next(true).stuck, "back at the bottom");
        // A touchpad nudging up a few pixels stays released, also while rows are added.
        stick.scrolled(true);
        assert!(!stick.next(true).stuck);
        assert!(!stick.next(true).stuck);
        // Scrolling down from there engages it again.
        stick.scrolled(false);
        assert!(stick.next(true).stuck);
        // The scrollbar dragged up and back down (no wheel).
        assert!(!stick.next(false).stuck);
        assert!(stick.next(true).stuck);
    }

    #[gpui_kit::test]
    fn shows_while_hovered_then_holds_fades_and_goes(cx: &mut TestAppContext) {
        let area = cx.new(|_| Area(HoverBar::default()));
        assert_eq!(mode(cx, &area), None, "not before the pointer came");
        area.update(cx, |area, cx| area.0.hover(true, cx));
        assert_eq!(mode(cx, &area), Some(ScrollbarMode::Always));
        area.update(cx, |area, cx| area.0.hover(false, cx));
        cx.executor().advance_clock(HIDE_DELAY / 2);
        assert_eq!(mode(cx, &area), Some(ScrollbarMode::Always), "held a moment");
        cx.executor().advance_clock(HIDE_DELAY);
        assert_eq!(mode(cx, &area), Some(ScrollbarMode::Hover), "fading");
        cx.executor().advance_clock(FADE);
        assert_eq!(mode(cx, &area), None);
    }

    #[gpui_kit::test]
    fn a_drag_keeps_it_after_the_pointer_left(cx: &mut TestAppContext) {
        let area = cx.new(|_| Area(HoverBar::default()));
        area.update(cx, |area, cx| {
            area.0.hover(true, cx);
            area.0.press(true, cx);
            area.0.hover(false, cx);
        });
        cx.executor().advance_clock(HIDE_DELAY + FADE);
        assert_eq!(mode(cx, &area), Some(ScrollbarMode::Always));
        area.update(cx, |area, cx| area.0.press(false, cx));
        cx.executor().advance_clock(HIDE_DELAY + FADE);
        assert_eq!(mode(cx, &area), None);
    }

    /// A finger drags the scrollbar of an area that scrolls; on the content it scrolls.
    #[gpui_kit::test]
    fn a_scrollbar_takes_a_finger(cx: &mut TestAppContext) {
        use gpui_kit::test::TestWindowExt;
        struct Tall(ScrollHandle, Pixels);
        impl Render for Tall {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                let rows = div().id("rows").size_full().overflow_y_scroll().track_scroll(&self.0);
                div()
                    .relative()
                    .size(px(100.0))
                    .child(rows.child(div().h(self.1)))
                    .children(native_scrollbar(&self.0))
            }
        }
        crate::theme::init_test(cx);
        for (height, takes) in [(px(400.0), true), (px(50.0), false)] {
            let window = cx.add_window(|_, _| Tall(ScrollHandle::new(), height));
            cx.update_window(window.into(), |_, window, cx| {
                window.render_frame(cx);
                assert_eq!(window.takes_touch_drag(point(px(95.0), px(50.0))), takes);
                assert!(!window.takes_touch_drag(point(px(50.0), px(50.0))));
            })
            .unwrap();
        }
    }
}
