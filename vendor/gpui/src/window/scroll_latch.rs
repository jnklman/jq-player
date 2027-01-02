//! jq-player patch: a scroll gesture stays with what it began on.
//!
//! Upstream asks for each event of a gesture anew what lies under the pointer, so a touchpad's gliding on (or a
//! free-spinning wheel) went over to whatever area the pointer was moved to. Here only what was under the pointer when
//! the gesture began hears of it, and the gesture is over once the pointer leaves the area that it scrolls.

use std::time::Duration;

use gpui_scheduler::Instant;
use smallvec::SmallVec;

use super::{Frame, HitTest, HitboxId};
use crate::{Bounds, Pixels, Point, ScrollEvent, TouchPhase, px};

/// A device that does not tell where a gesture begins (a wheel) begins a new one after this long without an event.
const PAUSE: Duration = Duration::from_millis(200);

/// The gesture going on. Hitboxes get new ids with each frame, so an area is known by what is seen of it, which stays
/// as it is while its content scrolls.
pub(super) struct ScrollLatch {
    /// What was under the pointer at the beginning.
    areas: SmallVec<[Bounds<Pixels>; 16]>,
    /// The area that scrolled last; none before one has.
    scrolled: Option<Bounds<Pixels>>,
    /// The device tells the gesture's end.
    phased: bool,
    last_event: Instant,
    /// The pointer has left the area: what still comes of the gesture scrolls nothing.
    over: bool,
}

impl ScrollLatch {
    pub fn new(event: &ScrollEvent, hit_test: &HitTest, frame: &Frame, now: Instant) -> Self {
        Self {
            areas: hit_test.ids.iter().filter_map(|id| seen_of(*id, frame)).collect(),
            scrolled: None,
            phased: event.touch_phase == TouchPhase::Started,
            last_event: now,
            over: false,
        }
    }

    /// Whether `event` belongs to this gesture.
    pub fn goes_on(&self, event: &ScrollEvent, now: Instant) -> bool {
        match event.touch_phase {
            TouchPhase::Started => false,
            TouchPhase::Ended | TouchPhase::Cancelled => true,
            // A wheel turned while a touchpad's gesture is not over is another one.
            TouchPhase::Moved if self.phased => event.delta.precise(),
            TouchPhase::Moved => now.duration_since(self.last_event) < PAUSE,
        }
    }

    /// Takes the gesture's next event, at `position`; whether the gesture still scrolls anything.
    pub fn follow(&mut self, position: Point<Pixels>, now: Instant) -> bool {
        self.last_event = now;
        self.over |= self.scrolled.is_some_and(|area| !area.contains(&position));
        !self.over
    }

    /// Those of `hit_test` that were under the pointer when the gesture began.
    pub fn taking(&self, hit_test: &HitTest, frame: &Frame) -> SmallVec<[HitboxId; 8]> {
        let known = |id: &HitboxId| {
            seen_of(*id, frame).is_some_and(|seen| self.areas.iter().any(|area| same(area, &seen)))
        };
        hit_test.ids.iter().copied().filter(known).collect()
    }

    /// The area of `id` has scrolled.
    pub fn scrolled(&mut self, id: HitboxId, frame: &Frame) {
        self.scrolled = seen_of(id, frame).or(self.scrolled);
    }
}

/// What is seen of a hitbox of `frame`.
fn seen_of(id: HitboxId, frame: &Frame) -> Option<Bounds<Pixels>> {
    let hitbox = frame.hitboxes.iter().rev().find(|hitbox| hitbox.id == id)?;
    Some(hitbox.bounds.intersect(&hitbox.content_mask.bounds))
}

/// The same but for rounding.
fn same(a: &Bounds<Pixels>, b: &Bounds<Pixels>) -> bool {
    let near = |a: Pixels, b: Pixels| (a - b).abs() < px(0.5);
    near(a.left(), b.left())
        && near(a.top(), b.top())
        && near(a.right(), b.right())
        && near(a.bottom(), b.bottom())
}
