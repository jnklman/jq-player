//! When the engine's frames come, by the system's clock. It counts them itself, and what it tells is read some time after
//! the callback that told it: what was read the soonest says when that was.

use std::time::{Duration, Instant};

use super::secs;

/// So long what was read counts, in seconds: longer and the sound card's clock would run away from the system's, or a gap in the
/// sound be missed.
const WINDOW: f64 = 1.0;
/// What comes later than this (seconds) is not read late: the sound had a gap.
const LATE: f64 = 0.04;
/// Within so long (seconds) the device's latency is believed to have changed.
const SETTLES: f64 = 2.0;
/// No output has a longer one that would tell the truth.
const LONGEST: f64 = 1.0;

#[derive(Default)]
pub(super) struct EngineClock {
    /// What `Instant`s are counted from.
    origin: Option<Instant>,
    /// Since when the soonest is noted, and that: when frame 0 would have come.
    since: f64,
    soonest: Option<f64>,
    /// The same of the time before.
    before: Option<f64>,
    /// How much later than it is given out a frame is heard, in seconds, and when that was told.
    latency: Option<(f64, Instant)>,
}

impl EngineClock {
    /// The engine, which runs at `rate`, told at the latest at `now` that `frames` were given out. Gives when that was.
    pub(super) fn told(&mut self, frames: u64, rate: u32, now: Instant) -> Instant {
        let origin = *self.origin.get_or_insert(now);
        let read = now.saturating_duration_since(origin).as_secs_f64();
        let begun = read - frames as f64 / f64::from(rate.max(1));
        if read - self.since >= WINDOW {
            (self.since, self.before, self.soonest) = (read, self.soonest.take(), None);
        }
        let sooner = |other: Option<f64>| other.map_or(begun, |other| begun.min(other));
        self.soonest = Some(sooner(self.soonest));
        let late = begun - sooner(self.soonest).min(sooner(self.before));
        if late < LATE { now.checked_sub(secs(late)).unwrap_or(now) } else { now }
    }

    /// The frame the engine, which runs at `rate`, gives out at `then`; `None`: it has told nothing yet.
    pub(super) fn frame_at(&self, then: Instant, rate: u32) -> Option<u64> {
        let soonest = self.soonest?;
        let begun = self.before.map_or(soonest, |before| soonest.min(before));
        let passed = then.saturating_duration_since(self.origin?).as_secs_f64() - begun;
        Some((passed * f64::from(rate)).round().max(0.0) as u64)
    }

    pub(super) fn set_latency(&mut self, latency: Option<Duration>, now: Instant) {
        let told = latency.map(|latency| latency.as_secs_f64()).filter(|latency| *latency <= LONGEST);
        self.latency = told.map(|told| match self.latency {
            // (It varies a little from callback to callback.)
            Some((known, at)) => {
                let share = (now.saturating_duration_since(at).as_secs_f64() / SETTLES).min(1.0);
                (known + (told - known) * share, now)
            }
            None => (told, now),
        });
    }

    pub(super) fn latency(&self) -> Option<f64> {
        self.latency.map(|(latency, _)| latency)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Callbacks of 480 frames at 48 kHz, each read up to 15 ms later; the first one ends 10 ms after the start.
    fn off(ppm: f64, gap: f64) -> f64 {
        let (mut clock, t0) = (EngineClock::default(), Instant::now());
        let mut rng = fastrand::Rng::with_seed(1);
        let mut worst = 0.0_f64;
        for callback in 1..2000_u32 {
            let real =
                f64::from(callback) * 0.01 * (1.0 + ppm / 1e6) + if callback > 1000 { gap } else { 0.0 };
            let read = t0 + secs(real + rng.f64() * 0.015);
            let at = clock.told(u64::from(callback) * 480, 48_000, read);
            let off = at.saturating_duration_since(t0).as_secs_f64() - real;
            let frame = clock.frame_at(at, 48_000).unwrap();
            if gap == 0.0 {
                assert!(frame.abs_diff(u64::from(callback) * 480) <= 1, "{callback}: {frame}");
            }
            // (After the gap it takes its time.)
            if callback > 100 && !(1000..1210).contains(&callback) {
                worst = worst.max(off.abs());
            }
        }
        worst
    }

    #[test]
    fn what_is_read_late_was_when_it_was() {
        for (ppm, gap) in [(0.0, 0.0), (500.0, 0.0), (-500.0, 0.0), (0.0, 0.02), (0.0, 3.0)] {
            let off = off(ppm, gap);
            assert!(off < 0.0015, "{ppm} {gap}: {off}");
        }
    }

    #[test]
    fn a_latency_changes_slowly_and_is_believed_if_it_can_be() {
        let (mut clock, t0) = (EngineClock::default(), Instant::now());
        clock.set_latency(Some(Duration::from_millis(20)), t0);
        assert_eq!(clock.latency(), Some(0.02));
        clock.set_latency(Some(Duration::from_millis(30)), t0 + Duration::from_millis(200));
        assert!((clock.latency().unwrap() - 0.021).abs() < 1e-9);
        clock.set_latency(Some(Duration::from_secs(40)), t0 + Duration::from_millis(300));
        assert_eq!(clock.latency(), None);
    }
}
