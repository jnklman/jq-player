//! Smooth scrolling of the cue list, as the browser does it for the web UI: `scrollBy({ behavior: 'smooth' })` when
//! the list follows the playhead (further than a row) or shows what was pasted, duplicated, grouped or added, and the
//! mouse wheel's notches. The scroll position eases out to its target over a short time; a new target while it
//! moves retargets from where it is, the user taking the position over (the scroll bar, a touchpad) ends it, and it
//! only ever moves the position: nothing here waits for it, so GO and keys never depend on it.
//!
//! Positions are how far the list is scrolled down, in pixels (0 at the top).

use std::time::{Duration, Instant};

use gpui_kit::base::animation::ease_out_cubic;

/// The wheel's travel per notch of a mouse wheel (`ScrollDelta::Lines`): three rows. A little more than WebKitGTK
/// scrolls the web UI (100 px in a tall list), which felt slow here; a free-spinning wheel or a touchpad sends
/// pixels and is not affected.
pub const NOTCH: f32 = 144.0;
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
    fn far_targets_take_longer_but_not_forever() {
        assert!(duration_for(48.0) >= Duration::from_millis(150));
        assert!(duration_for(48.0) < duration_for(2000.0));
        assert_eq!(duration_for(1.0e9), Duration::from_millis(400));
        assert_eq!(duration_for(-2000.0), duration_for(2000.0));
    }
}
