//! When a scroll area shows its scrollbar, as the web UI's do (shadcn's `ScrollArea` on bits-ui, `type` "hover",
//! `scrollHideDelay={100}`, `app/src/lib/components/ui/scroll-area`): while the pointer is over the area or a drag
//! that started there goes on; after it left, 100 ms more, then it fades out in 200 ms (`data-[state=hidden]:
//! animate-out duration-200`). Scrolling by itself (following the playhead) shows nothing.
//!
//! gpui-base's [`Scrollbar`] shows on hovering its own thin track only and lingers 2 s (gpui-component's timing), so
//! the view keeps a [`HoverBar`], feeds it the area's hover and presses, and draws the scrollbar it hands out
//! ([`HoverBar::scrollbar`]): shown at once while wanted, fading in the theme's exit time ([`style_scrollbars`]),
//! not drawn at all afterwards.

use std::time::{Duration, Instant};

use gpui_kit::base::{Scrollbar, ScrollbarHandle, ScrollbarMode, ScrollbarMotion};
use gpui_kit::{App, Context, Pixels, ScrollHandle, Task, px};

use crate::theme::{alpha, color};

/// `scrollHideDelay`.
pub const HIDE_DELAY: Duration = Duration::from_millis(100);
/// The fade-out (`duration-200`).
pub const FADE: Duration = Duration::from_millis(200);

/// Gives every scrollbar the web UI's timing: shown at once, held no longer than the hide delay after the last
/// scroll, faded out in 200 ms. Call after gpui-component's theme is set, which projects its own timing.
pub fn style_scrollbars(cx: &mut App) {
    let base = gpui_kit::base::Theme::global_mut(cx);
    let motion = ScrollbarMotion::default().with_idle(HIDE_DELAY).with_exit(FADE);
    base.scrollbar = base.scrollbar.clone().with_motion(motion);
}

/// Distance from the bottom that still counts as "at the bottom" (`SLACK` of `lib/stick.ts`).
const SLACK: Pixels = px(8.0);

/// Keeps a scroll area at its bottom while content is added, like a terminal (`stickToBottom`, `lib/stick.ts`):
/// scrolling up releases it, scrolling back down to the bottom engages it again. Call on every render of the view
/// that draws the area with `handle`: whether it was at the bottom is read from where the last frame left it (a
/// scroll by the user draws the view again), and while it was, it stays there after this frame's layout too.
pub fn stick_to_bottom(handle: &ScrollHandle) {
    if at_bottom(-handle.offset().y, handle.max_offset().y) {
        handle.scroll_to_bottom();
    }
}

/// Whether an area scrolled down by `scrolled` of `max` is at its bottom.
fn at_bottom(scrolled: Pixels, max: Pixels) -> bool {
    max - scrolled <= SLACK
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

    /// The vertical scrollbar of `handle` as it shows at `now`.
    pub fn scrollbar<H: ScrollbarHandle + Clone>(&self, handle: &H, now: Instant) -> Option<Scrollbar> {
        Some(thumb(Scrollbar::vertical(handle).mode(self.mode(now)?)))
    }
}

/// The browser's own scrollbar of an `overflow-y-auto` box (a long popover), as `styles.css` styles it
/// (`::-webkit-scrollbar`): shown whenever the content does not fit, the same thumb as a scroll area's.
pub fn native_scrollbar<H: ScrollbarHandle + Clone>(handle: &H) -> Scrollbar {
    thumb(Scrollbar::vertical(handle).mode(ScrollbarMode::Always))
}

/// The web UI's thumb: 6 px, `bg-dim/40`, `hover:bg-dim/70`.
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
    use gpui_kit::prelude::*;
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
}
