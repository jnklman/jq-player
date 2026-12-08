//! Smooth scrolling, as the browser does it for the web UI: a mouse wheel's notch glides (smooth scrolling is on in
//! WebKitGTK and WebView2), and so does `scrollBy({ behavior: 'smooth' })` when the cue list follows the playhead
//! (further than a row) or shows what was pasted, duplicated, grouped or added. The scroll position eases out to
//! its target over a short time; a new target while it moves retargets from where it is, the user taking the
//! position over (the scroll bar, a touchpad) ends it, and it only ever moves the position: nothing here waits for
//! it, so GO and keys never depend on it.
//!
//! [`Glider`] is the animation; [`smooth_wheel`] puts it under a scroll area's wheel. GPUI applies a wheel's lines at
//! once; a touchpad (or a free-spinning wheel) sends pixels, which are smooth already and go straight through.
//!
//! Positions are how far an area is scrolled down, in pixels (0 at the top).

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use gpui_kit::base::animation::ease_out_cubic;
use gpui_kit::prelude::*;
use gpui_kit::{
    App, DispatchPhase, ElementId, Entity, Global, HitboxBehavior, HitboxId, ScrollDelta, ScrollEvent,
    ScrollHandle, Window, canvas, point, px,
};

/// The cue list's travel per notch of a mouse wheel (`ScrollDelta::Lines`): three rows. A little more than WebKitGTK
/// scrolls the web UI (100 px in a tall list), which felt slow there; a free-spinning wheel or a touchpad sends
/// pixels and is not affected.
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

/// The smooth areas as they were drawn, an area inside another after it (its number is higher), so the area around
/// one leaves the wheel to it while it can scroll that way (scroll chaining, as in the browser). Only the last few
/// are kept: one under the pointer is in this frame's hit test, an older one is not.
#[derive(Default)]
struct Areas {
    next: u64,
    drawn: VecDeque<(u64, HitboxId, ScrollHandle)>,
}

impl Global for Areas {}

/// How many drawn areas [`Areas`] keeps.
const KEPT_AREAS: usize = 64;

impl Areas {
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
/// before the area is laid out. `id` keeps the glide between frames: unique within the view.
pub fn smooth_wheel(id: impl Into<ElementId>, handle: &ScrollHandle) -> SmoothWheel {
    SmoothWheel { id: id.into(), handle: handle.clone() }
}

#[derive(IntoElement)]
pub struct SmoothWheel {
    id: ElementId,
    handle: ScrollHandle,
}

impl RenderOnce for SmoothWheel {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let glider: Entity<Glider> = window.use_keyed_state(self.id, cx, |_, _| Glider::default());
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
                let number = cx.default_global::<Areas>().add(hitbox.id, handle.clone());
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
                            if cx
                                .try_global::<Areas>()
                                .is_some_and(|areas| areas.inner_takes(number, down, window))
                            {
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
                        ScrollDelta::Pixels(_) => glider.update(cx, |glider, _| glider.cancel()),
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
}
