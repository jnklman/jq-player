//! The drawn curve on its way from one shape to another, when another one is chosen: every height of the line goes
//! straight from where it was to where it will be, and the points stay on the line. Only what is painted moves; the curve
//! itself, and what the pointer finds, is the new one at once.

use std::time::{Duration, Instant};

use gpui_kit::App;
use gpui_kit::base::Easing;
use jq_show::{CurvePoint, FadeShape};

use super::Way;

/// How long it takes.
const DURATION: Duration = Duration::from_millis(220);
/// Stretches of the line between its heights: one every two pixels or less in the editor.
const STEPS: usize = 200;

/// A curve as it is painted: the line's heights at even steps of the time, and its points.
#[derive(Clone, Debug)]
pub struct Pose {
    pub line: Vec<f64>,
    pub points: Vec<CurvePoint>,
}

impl Pose {
    pub fn of(shape: &FadeShape, way: Way) -> Self {
        let rising = way.rising();
        let line = (0..=STEPS).map(|step| shape.at(step as f64 / STEPS as f64, rising)).collect();
        Self { line, points: shape.points(rising) }
    }

    /// The line's height at `x` (0…1) of the time.
    pub fn at(&self, x: f64) -> f64 {
        let place = x.clamp(0.0, 1.0) * STEPS as f64;
        let step = (place as usize).min(STEPS - 1);
        lerp(self.line[step], self.line[step + 1], place - step as f64)
    }

    /// `share` (0…1) of the way from this one to `to`. As many points move to their new places; others are there at
    /// once and their handles grow out of them.
    fn towards(&self, to: Self, share: f64) -> Self {
        let line = self.line.iter().zip(&to.line).map(|(from, to)| lerp(*from, *to, share)).collect();
        let mut pose = Self { line, points: to.points };
        let paired = self.points.len() == pose.points.len();
        for i in 0..pose.points.len() {
            let mut point = pose.points[i];
            let from =
                if paired { self.points[i] } else { CurvePoint { x: point.x, ..CurvePoint::default() } };
            let handle = |from: [f64; 2], to: [f64; 2]| [0, 1].map(|axis| lerp(from[axis], to[axis], share));
            point.x = lerp(from.x, point.x, share);
            point.y = pose.at(point.x);
            point.before = handle(from.before, point.before);
            point.after = handle(from.after, point.after);
            pose.points[i] = point;
        }
        pose
    }
}

fn lerp(from: f64, to: f64, share: f64) -> f64 {
    from + (to - from) * share
}

/// A change of shape under way.
pub struct Morph {
    from: Pose,
    began: Instant,
}

impl Morph {
    /// From `from`, what is painted at `now`.
    pub fn new(from: Pose, now: Instant) -> Self {
        Self { from, began: now }
    }

    /// Whether it is still under way at `now`; never where the system asks for less motion.
    pub fn moves(&self, now: Instant, cx: &App) -> bool {
        !cx.reduce_motion() && now.saturating_duration_since(self.began) < DURATION
    }

    /// What to paint at `now` on the way to `to`.
    pub fn pose(&self, to: Pose, now: Instant) -> Pose {
        let elapsed = now.saturating_duration_since(self.began).as_secs_f32() / DURATION.as_secs_f32();
        self.from.towards(to, f64::from(Easing::Ease.sample(elapsed.min(1.0))))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn near(one: f64, other: f64) -> bool {
        (one - other).abs() < 1e-3
    }

    #[test]
    fn it_begins_and_ends_with_the_two_shapes() {
        let drawn = FadeShape::Custom(vec![
            CurvePoint::default(),
            CurvePoint { x: 0.3, y: 0.8, before: [-0.1, 0.0], after: [0.1, 0.0], corner: false },
            CurvePoint { x: 1.0, y: 1.0, ..CurvePoint::default() },
        ]);
        for (from, to) in [(FadeShape::EaseIn, FadeShape::EaseOut), (FadeShape::Linear, drawn)] {
            let (from, to) = (Pose::of(&from, Way::In), Pose::of(&to, Way::In));
            let (first, last) = (from.towards(to.clone(), 0.0), from.towards(to.clone(), 1.0));
            assert!(first.line.iter().zip(&from.line).all(|(one, other)| near(*one, *other)));
            assert!(last.line.iter().zip(&to.line).all(|(one, other)| near(*one, *other)));
            for (one, other) in last.points.iter().zip(&to.points) {
                assert!(near(one.x, other.x) && near(one.y, other.y) && near(one.after[1], other.after[1]));
            }
        }
    }

    /// Between two made shapes the points and handles painted are those of the line painted.
    #[test]
    fn halfway_the_handles_fit_the_line() {
        let from = Pose::of(&FadeShape::EaseIn, Way::In);
        let half = from.towards(Pose::of(&FadeShape::SCurve, Way::In), 0.5);
        let shape = FadeShape::Custom(half.points.clone());
        assert!([0.1, 0.4, 0.7, 0.95].into_iter().all(|x| near(half.at(x), shape.at(x, true))));
    }
}
