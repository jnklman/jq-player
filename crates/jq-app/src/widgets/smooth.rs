//! Smooth scrolling: a mouse wheel's notch glides, and so does the cue list when it follows the playhead (further than
//! a row) or shows what was pasted, duplicated, grouped or added. The scroll position eases out to its target over a
//! short time; a new target while it moves retargets from where it is, the user taking the position over (the scroll
//! bar, a touchpad) ends it, and it only ever moves the position: nothing here waits for it, so GO and keys never
//! depend on it.
//!
//! [`Glider`] is the animation; [`smooth_wheel`] puts it under a scroll area's wheel. GPUI applies a wheel's lines at
//! once; a touchpad (or a free-spinning wheel) sends pixels, which are smooth already and go straight through. Either
//! goes to the innermost area under the pointer that can still move that way (scroll chaining), not to all of them
//! as GPUI's own handlers would.
//!
//! Positions are how far an area is scrolled down, in pixels (0 at the top).

use std::collections::{HashMap, HashSet, VecDeque};
use std::time::{Duration, Instant};

use gpui_kit::base::animation::ease_out_cubic;
use gpui_kit::prelude::*;
use gpui_kit::{
    App, DispatchPhase, ElementId, Entity, Global, HitboxBehavior, HitboxId, Pixels, ScrollDelta,
    ScrollEvent, ScrollHandle, Window, WindowId, canvas, point, px,
};

/// The cue list's travel per notch of a mouse wheel (`ScrollDelta::Lines`): three rows. A free-spinning wheel or a
/// touchpad sends pixels and is not affected.
pub const NOTCH: f32 = 144.0;
/// Every other area's travel per notch: WebKitGTK's 100 px, at most [`NOTCH_SHARE`] of what the area shows.
pub const AREA_NOTCH: f32 = 100.0;
/// The share of a short area's height one notch moves it at most, so a notch never skips what was in view.
pub const NOTCH_SHARE: f32 = 0.8;
/// How long a wheel notch glides.
pub const WHEEL_GLIDE: Duration = Duration::from_millis(150);

/// How long a programmatic scroll over `distance` px takes: 150 ms for a row, longer for far targets, 400 ms at most.
pub fn duration_for(distance: f32) -> Duration {
    Duration::from_millis((130.0 + distance.abs().sqrt() * 4.0).min(400.0) as u64)
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Glide {
    from: f32,
    to: f32,
    start: Instant,
    duration: Duration,
}

impl Glide {
    fn at(&self, now: Instant) -> Option<f32> {
        let elapsed = now.saturating_duration_since(self.start);
        if elapsed >= self.duration {
            return None;
        }
        let progress = elapsed.as_secs_f32() / self.duration.as_secs_f32();
        Some(self.from + (self.to - self.from) * ease_out_cubic(progress))
    }
}

/// The scroll animation in progress, if any.
#[derive(Debug, Default)]
pub struct Glider {
    glide: Option<Glide>,
    /// The position this last set, to tell when something else moved the list.
    applied: Option<f32>,
}

impl Glider {
    /// Where the list is heading, if it glides.
    pub fn target(&self) -> Option<f32> {
        self.glide.map(|glide| glide.to)
    }

    pub fn active(&self) -> bool {
        self.glide.is_some()
    }

    /// Glides from `from` (where the list is) to `to`, replacing a glide in progress.
    pub fn glide_to(&mut self, from: f32, to: f32, now: Instant, duration: Duration) {
        self.applied = Some(from);
        self.glide = Some(Glide { from, to, start: now, duration });
    }

    /// Ends the glide where the list is.
    pub fn cancel(&mut self) {
        self.glide = None;
        self.applied = None;
    }

    /// The position to show at `now`, given where the list is (`current`); `None` if nothing glides, or the list
    /// was moved by something else since (the glide ends).
    pub fn frame(&mut self, current: f32, now: Instant) -> Option<f32> {
        let glide = self.glide?;
        if self.applied.is_some_and(|applied| (applied - current).abs() > 0.5) {
            self.cancel();
            return None;
        }
        match glide.at(now) {
            Some(position) => {
                self.applied = Some(position);
                Some(position)
            }
            None => {
                self.cancel();
                Some(glide.to)
            }
        }
    }
}

/// How far one notch moves an area showing `height` px.
fn notch_for(height: f32) -> f32 {
    AREA_NOTCH.min(height * NOTCH_SHARE).max(1.0)
}

/// The smooth areas of each window; those of closed windows go when another one draws its first.
#[derive(Default)]
struct Areas(HashMap<WindowId, WindowAreas>);

impl Global for Areas {}

/// A window's smooth areas as they were drawn, an area inside another after it (its number is higher), so the area
/// around one leaves the wheel to it while it can scroll that way (scroll chaining, as in the browser). Only the last
/// few are kept: one under the pointer is in this frame's hit test, an older one is not.
#[derive(Default)]
struct WindowAreas {
    next: u64,
    drawn: VecDeque<(u64, HitboxId, ScrollHandle)>,
}

/// How many drawn areas [`WindowAreas`] keeps.
const KEPT_AREAS: usize = 64;

impl WindowAreas {
    fn add(&mut self, hitbox: HitboxId, handle: ScrollHandle) -> u64 {
        self.next += 1;
        if self.drawn.len() == KEPT_AREAS {
            self.drawn.pop_front();
        }
        self.drawn.push_back((self.next, hitbox, handle));
        self.next
    }

    /// Whether an area drawn after the one numbered `number` is under the pointer and can scroll `down` (or up).
    fn inner_takes(&self, number: u64, down: bool, window: &Window) -> bool {
        self.drawn.iter().any(|(other, hitbox, handle)| {
            *other > number && hitbox.should_handle_scroll(window) && can_move(handle, down)
        })
    }
}

/// Keeps the area of `hitbox` and `handle` as drawn in `window`; its number.
fn add_area(hitbox: HitboxId, handle: ScrollHandle, window: &Window, cx: &mut App) -> u64 {
    let id = window.window_handle().window_id();
    if !cx.default_global::<Areas>().0.contains_key(&id) {
        let open: HashSet<WindowId> = cx.windows().iter().map(|window| window.window_id()).collect();
        cx.global_mut::<Areas>().0.retain(|id, _| open.contains(id));
    }
    cx.global_mut::<Areas>().0.entry(id).or_default().add(hitbox, handle)
}

/// Whether an area inside the one numbered `number` takes a wheel over `window` that scrolls `down` (or up).
fn inner_takes(number: u64, down: bool, window: &Window, cx: &App) -> bool {
    cx.try_global::<Areas>()
        .and_then(|areas| areas.0.get(&window.window_handle().window_id()))
        .is_some_and(|areas| areas.inner_takes(number, down, window))
}

/// Whether the area of `handle` can scroll further `down` (or up).
fn can_move(handle: &ScrollHandle, down: bool) -> bool {
    let current = -f32::from(handle.offset().y);
    let most = f32::from(handle.max_offset().y);
    if down { current < most - 0.5 } else { current > 0.5 }
}

/// Makes a mouse wheel's notches glide over the scroll area of `handle` (gpui's `overflow_y_scroll` with
/// `track_scroll`). Put it into the area's wrapper that does not scroll, before the scrolling element, covering the
/// wrapper (`absolute inset_0`; it draws nothing and takes no clicks): it takes the notches in the capture phase
/// where the wheel would scroll this area (not under a dialog or popover over it), and moves the glide each frame
/// before the area is laid out. Give the scrolling element `restrict_scroll_to_axis` as well: without it GPUI takes a
/// sideways scroll, which this leaves alone, for one up or down. `id` keeps the glide between frames: unique within the view.
pub fn smooth_wheel(id: impl Into<ElementId>, handle: &ScrollHandle) -> SmoothWheel {
    SmoothWheel { id: id.into(), handle: handle.clone(), both_ways: false }
}

#[derive(IntoElement)]
pub struct SmoothWheel {
    id: ElementId,
    handle: ScrollHandle,
    both_ways: bool,
}

impl SmoothWheel {
    /// For an area that scrolls both ways (`overflow_scroll`): a touchpad and a finger move it diagonally too, which
    /// GPUI's own handlers do not. It takes no `restrict_scroll_to_axis` then.
    pub fn both_ways(mut self) -> Self {
        self.both_ways = true;
        self
    }
}

/// Where an area scrolled to `offset` gets along one axis by `delta`, of at most `most`; `None` where it stays.
pub fn pan(offset: Pixels, delta: Pixels, most: Pixels) -> Option<Pixels> {
    let next = (offset + delta).clamp(-most.max(px(0.0)), px(0.0));
    (next != offset).then_some(next)
}

impl RenderOnce for SmoothWheel {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let glider: Entity<Glider> = window.use_keyed_state(self.id, cx, |_, _| Glider::default());
        let both_ways = self.both_ways;
        let handle = self.handle;
        let wheel_handle = handle.clone();
        let wheel_glider = glider.clone();
        canvas(
            move |bounds, window, cx| {
                let current = -f32::from(handle.offset().y);
                let now = Instant::now();
                if let Some(position) = glider.update(cx, |glider, _| glider.frame(current, now)) {
                    handle.set_offset(point(handle.offset().x, px(-position)));
                }
                if glider.read(cx).active() {
                    window.request_animation_frame();
                }
                let hitbox = window.insert_hitbox(bounds, HitboxBehavior::Normal);
                let number = add_area(hitbox.id, handle.clone(), window, cx);
                (hitbox, number)
            },
            move |bounds, (hitbox, number), window, _| {
                let view = window.current_view();
                let handle = wheel_handle;
                let glider = wheel_glider;
                window.on_mouse_event(move |e: &ScrollEvent, phase, window, cx| {
                    if phase != DispatchPhase::Capture || !hitbox.should_handle_scroll(window) {
                        return;
                    }
                    match e.delta {
                        ScrollDelta::Lines(lines) if lines.y != 0.0 => {
                            let most = f32::from(handle.max_offset().y);
                            if most <= 0.0 {
                                // Nothing to scroll here: an area around it may.
                                return;
                            }
                            // An area inside this one takes it while it can scroll that way.
                            let down = lines.y < 0.0;
                            if inner_takes(number, down, window, cx) {
                                return;
                            }
                            cx.stop_propagation();
                            let current = -f32::from(handle.offset().y);
                            let step = notch_for(f32::from(bounds.size.height));
                            glider.update(cx, |glider, _| {
                                let heading = glider.target().unwrap_or(current);
                                // One notch is one step, however many lines the platform reports for it (X11: three).
                                let target = (heading - lines.y.signum() * step).clamp(0.0, most);
                                glider.glide_to(current, target, Instant::now(), WHEEL_GLIDE);
                            });
                            cx.notify(view);
                        }
                        ScrollDelta::Lines(_) => {}
                        ScrollDelta::Pixels(pixels) => {
                            glider.update(cx, |glider, _| glider.cancel());
                            if both_ways {
                                let (offset, most) = (handle.offset(), handle.max_offset());
                                let x = pan(offset.x, pixels.x, most.x);
                                let y = pan(offset.y, pixels.y, most.y)
                                    .filter(|_| !inner_takes(number, pixels.y < px(0.0), window, cx));
                                if x.is_some() || y.is_some() {
                                    cx.stop_propagation();
                                    handle.set_offset(point(x.unwrap_or(offset.x), y.unwrap_or(offset.y)));
                                    cx.notify(view);
                                }
                                return;
                            }
                            // Mostly sideways: not this area's.
                            if pixels.y == px(0.0) || pixels.y.abs() < pixels.x.abs() {
                                return;
                            }
                            // GPUI's own handlers would move every area under the pointer: the innermost one that
                            // can move this way takes them, as for a notch, and the rest are left alone.
                            let down = pixels.y < px(0.0);
                            if !can_move(&handle, down) || inner_takes(number, down, window, cx) {
                                return;
                            }
                            cx.stop_propagation();
                            let most = f32::from(handle.max_offset().y);
                            let current = -f32::from(handle.offset().y);
                            let next = (current - f32::from(pixels.y)).clamp(0.0, most);
                            handle.set_offset(point(handle.offset().x, px(-next)));
                            cx.notify(view);
                        }
                    }
                });
            },
        )
        .absolute()
        .inset_0()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(start: Instant, millis: u64) -> Instant {
        start + Duration::from_millis(millis)
    }

    #[test]
    fn eases_out_to_the_target_and_ends() {
        let start = Instant::now();
        let mut glider = Glider::default();
        glider.glide_to(0.0, 100.0, start, Duration::from_millis(200));
        let early = glider.frame(0.0, at(start, 20)).unwrap();
        // Ease-out: fast at first, more than a tenth of the way after a tenth of the time.
        assert!(early > 10.0 && early < 100.0, "{early}");
        let middle = glider.frame(early, at(start, 100)).unwrap();
        assert!(middle > 50.0 && middle < 100.0, "ease-out is ahead of linear: {middle}");
        assert!(glider.active());
        assert_eq!(glider.frame(middle, at(start, 200)), Some(100.0));
        assert!(!glider.active());
        assert_eq!(glider.frame(100.0, at(start, 300)), None);
    }

    #[test]
    fn a_new_target_retargets_from_where_the_list_is() {
        let start = Instant::now();
        let mut glider = Glider::default();
        glider.glide_to(0.0, 100.0, start, Duration::from_millis(200));
        let moved = glider.frame(0.0, at(start, 50)).unwrap();
        assert_eq!(glider.target(), Some(100.0));
        glider.glide_to(moved, 300.0, at(start, 50), Duration::from_millis(200));
        assert_eq!(glider.target(), Some(300.0));
        let next = glider.frame(moved, at(start, 60)).unwrap();
        assert!(next >= moved && next < 300.0, "continues from {moved}: {next}");
    }

    #[test]
    fn retargeting_in_the_frame_that_moved_the_list_keeps_gliding() {
        // Home, then End before the list got there: the new glide starts in the frame that just moved the list,
        // from where that frame put it (not from where the list was before), or the next frame ends it.
        let start = Instant::now();
        let mut glider = Glider::default();
        glider.glide_to(1000.0, 0.0, start, Duration::from_millis(300));
        let shown = glider.frame(1000.0, at(start, 50)).unwrap();
        glider.glide_to(shown, 2000.0, at(start, 50), Duration::from_millis(300));
        let next = glider.frame(shown, at(start, 66)).unwrap();
        assert!(next > shown, "heads for the new target: {shown} -> {next}");
        assert_eq!(glider.target(), Some(2000.0));
    }

    #[test]
    fn something_else_moving_the_list_ends_the_glide() {
        let start = Instant::now();
        let mut glider = Glider::default();
        glider.glide_to(0.0, 100.0, start, Duration::from_millis(200));
        let shown = glider.frame(0.0, at(start, 50)).unwrap();
        // The scroll bar was dragged somewhere else.
        assert_eq!(glider.frame(shown + 40.0, at(start, 60)), None);
        assert!(!glider.active());
        // Cancelling (the wheel) ends it as well.
        glider.glide_to(0.0, 100.0, start, Duration::from_millis(200));
        glider.cancel();
        assert_eq!(glider.frame(0.0, at(start, 10)), None);
    }

    #[test]
    fn a_notch_never_skips_what_a_short_area_shows() {
        assert_eq!(notch_for(800.0), AREA_NOTCH);
        assert_eq!(notch_for(50.0), 40.0);
    }

    #[test]
    fn far_targets_take_longer_but_not_forever() {
        assert!(duration_for(48.0) >= Duration::from_millis(150));
        assert!(duration_for(48.0) < duration_for(2000.0));
        assert_eq!(duration_for(1.0e9), Duration::from_millis(400));
        assert_eq!(duration_for(-2000.0), duration_for(2000.0));
    }

    use gpui_kit::div;

    /// An area in an area (the inspector's target list in the inspector).
    struct Nested {
        outer: ScrollHandle,
        inner: ScrollHandle,
    }

    impl gpui_kit::Render for Nested {
        fn render(&mut self, _: &mut Window, _: &mut gpui_kit::Context<Self>) -> impl IntoElement {
            let inner = div()
                .id("inner-area")
                .relative()
                .h(px(100.0))
                .child(smooth_wheel("inner-wheel", &self.inner))
                .child(
                    div()
                        .id("inner")
                        .size_full()
                        .overflow_y_scroll()
                        .restrict_scroll_to_axis()
                        .track_scroll(&self.inner)
                        .child(gpui_kit::div().h(px(300.0))),
                );
            div()
                .id("outer-area")
                .relative()
                .w(px(200.0))
                .h(px(200.0))
                .child(smooth_wheel("outer-wheel", &self.outer))
                .child(
                    div()
                        .id("outer")
                        .size_full()
                        .overflow_y_scroll()
                        .restrict_scroll_to_axis()
                        .track_scroll(&self.outer)
                        .child(div().h(px(20.0)))
                        .child(inner)
                        .child(div().h(px(600.0))),
                )
        }
    }

    /// Scrolled over the inner area, only it moves while it can, by a wheel's notch or a touchpad's pixels; at its
    /// end the outer one takes over.
    #[gpui_kit::test]
    fn the_innermost_area_that_can_move_takes_the_wheel(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::test::TestWindowExt;
        use gpui_kit::{Modifiers, point};
        crate::theme::init_test(cx);
        let (view, window) =
            cx.add_window_view(|_, _| Nested { outer: ScrollHandle::new(), inner: ScrollHandle::new() });
        let at = point(px(50.0), px(60.0));
        let offsets = |window: &mut gpui_kit::VisualTestContext| {
            window.run_until_parked();
            window.update(|window, cx| window.render_frame(cx));
            window.read_entity(&view, |view, _| (-view.outer.offset().y, -view.inner.offset().y))
        };
        let wheel = |window: &mut gpui_kit::VisualTestContext, delta| {
            window.simulate_event(ScrollEvent { position: at, delta, ..Default::default() });
        };
        offsets(window);
        window.simulate_mouse_move(at, None, Modifiers::default());

        wheel(window, ScrollDelta::Pixels(point(px(0.0), px(-30.0))));
        assert_eq!(offsets(window), (px(0.0), px(30.0)), "pixels: the inner one only");

        wheel(window, ScrollDelta::Lines(point(0.0, -1.0)));
        window.executor().advance_clock(WHEEL_GLIDE * 2);
        let (outer, inner) = offsets(window);
        assert_eq!(outer, px(0.0), "a notch: the inner one only");
        assert!(inner > px(30.0), "{inner:?}");

        // At the inner one's end: the outer one moves.
        wheel(window, ScrollDelta::Pixels(point(px(0.0), px(-500.0))));
        assert_eq!(offsets(window).1, px(200.0));
        wheel(window, ScrollDelta::Pixels(point(px(0.0), px(-30.0))));
        assert_eq!(offsets(window), (px(30.0), px(200.0)), "chained to the outer one");
    }

    /// Two areas beside each other, each with an area in it.
    struct Beside {
        left: gpui_kit::Entity<Nested>,
        right: gpui_kit::Entity<Nested>,
    }

    impl gpui_kit::Render for Beside {
        fn render(&mut self, _: &mut Window, _: &mut gpui_kit::Context<Self>) -> impl IntoElement {
            div().flex().child(self.left.clone()).child(self.right.clone())
        }
    }

    /// A scroll that goes on by itself (a touchpad's, a free-spinning wheel's) stays with the area it began on, and is
    /// over when the pointer leaves it.
    #[gpui_kit::test]
    fn a_scroll_does_not_go_over_to_another_area(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::test::TestWindowExt;
        use gpui_kit::{AppContext, TouchPhase};
        crate::theme::init_test(cx);
        let (view, window) = cx.add_window_view(|_, cx| {
            let mut nested = || cx.new(|_| Nested { outer: ScrollHandle::new(), inner: ScrollHandle::new() });
            Beside { left: nested(), right: nested() }
        });
        // The outer and inner one's positions, left and right.
        let offsets = |window: &mut gpui_kit::VisualTestContext| {
            window.run_until_parked();
            window.update(|window, cx| window.render_frame(cx));
            window.read_entity(&view, |view, cx| {
                [&view.left, &view.right].map(|area| {
                    let area = area.read(cx);
                    (-f32::from(area.outer.offset().y), -f32::from(area.inner.offset().y))
                })
            })
        };
        let scroll = |window: &mut gpui_kit::VisualTestContext, x: f32, y: f32, by: f32, touch_phase| {
            let delta = ScrollDelta::Pixels(point(px(0.0), px(-by)));
            let position = point(px(x), px(y));
            window.simulate_event(ScrollEvent { position, delta, touch_phase, ..Default::default() });
            offsets(window)
        };
        offsets(window);
        let (started, moved, ended) = (TouchPhase::Started, TouchPhase::Moved, TouchPhase::Ended);

        // Within the area it goes on, beside it it is over, also back on the area.
        assert_eq!(scroll(window, 50.0, 60.0, 10.0, started), [(0.0, 10.0), (0.0, 0.0)]);
        assert_eq!(scroll(window, 90.0, 80.0, 10.0, moved), [(0.0, 20.0), (0.0, 0.0)]);
        assert_eq!(scroll(window, 250.0, 60.0, 10.0, moved), [(0.0, 20.0), (0.0, 0.0)]);
        assert_eq!(scroll(window, 50.0, 60.0, 10.0, moved), [(0.0, 20.0), (0.0, 0.0)]);
        scroll(window, 250.0, 60.0, 0.0, ended);
        // The next one begins where the pointer is then.
        assert_eq!(scroll(window, 250.0, 60.0, 10.0, started), [(0.0, 20.0), (0.0, 10.0)]);

        // Out of the inner area, the one around it does not go on with it.
        assert_eq!(scroll(window, 250.0, 150.0, 10.0, moved), [(0.0, 20.0), (0.0, 10.0)]);

        // Begun on the outer one, it stays there, also over the inner one.
        assert_eq!(scroll(window, 50.0, 150.0, 10.0, started), [(10.0, 20.0), (0.0, 10.0)]);
        assert_eq!(scroll(window, 50.0, 60.0, 10.0, moved), [(20.0, 20.0), (0.0, 10.0)]);

        // Without phases (a wheel) a pause begins a new one.
        scroll(window, 50.0, 60.0, 0.0, ended);
        assert_eq!(scroll(window, 50.0, 60.0, 10.0, moved), [(20.0, 30.0), (0.0, 10.0)]);
        assert_eq!(scroll(window, 250.0, 60.0, 10.0, moved), [(20.0, 30.0), (0.0, 10.0)]);
        std::thread::sleep(Duration::from_millis(250));
        assert_eq!(scroll(window, 250.0, 60.0, 10.0, moved), [(20.0, 30.0), (0.0, 20.0)]);
    }

    /// Another window that draws many areas does not make a still one forget its own.
    #[gpui_kit::test]
    fn each_window_keeps_its_own_areas(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::test::TestWindowExt;
        crate::theme::init_test(cx);
        let nested = || Nested { outer: ScrollHandle::new(), inner: ScrollHandle::new() };
        let still = cx.add_window(|_, _| nested());
        let busy = cx.add_window(|_, _| nested());
        cx.update_window(still.into(), |_, window, cx| window.render_frame(cx)).unwrap();
        for _ in 0..KEPT_AREAS {
            cx.update_window(busy.into(), |_, window, cx| window.render_frame(cx)).unwrap();
        }
        cx.update_window(still.into(), |_, window, cx| {
            let at = point(px(50.0), px(60.0));
            window.dispatch_event(
                gpui_kit::PlatformInput::MouseMove(gpui_kit::MouseMoveEvent {
                    position: at,
                    ..Default::default()
                }),
                cx,
            );
            let delta = ScrollDelta::Pixels(point(px(0.0), px(-30.0)));
            let wheel = ScrollEvent { position: at, delta, ..Default::default() };
            window.dispatch_event(gpui_kit::PlatformInput::Scroll(wheel), cx);
        })
        .unwrap();
        let offsets = still.read_with(cx, |view, _| (view.outer.offset().y, view.inner.offset().y)).unwrap();
        assert_eq!(offsets, (px(0.0), px(-30.0)), "the inner one only");
    }
}
