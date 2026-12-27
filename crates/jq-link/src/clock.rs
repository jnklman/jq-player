//! How far the peer's clock is from this one's. Each heartbeat says when it was sent and when the last one from the
//! other side came in, so each round gives an offset that is wrong by at most half of the time the round took.

use std::collections::VecDeque;
use std::time::Duration;

use serde::{Deserialize, Serialize};

/// A time in microseconds by the clock of the machine that has made it, from an arbitrary beginning; for messages
/// ([`crate::Link::stamp`], [`crate::Link::instant`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Stamp(pub i64);

impl Stamp {
    pub(crate) fn after(self, duration: Duration) -> Self {
        Self(self.0.saturating_add(micros(duration)))
    }

    /// None if it is later.
    pub(crate) fn since(self, earlier: Self) -> Duration {
        Duration::from_micros(self.0.saturating_sub(earlier.0).max(0) as u64)
    }
}

pub(crate) fn micros(duration: Duration) -> i64 {
    i64::try_from(duration.as_micros()).unwrap_or(i64::MAX)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClockEstimate {
    /// The peer's clock minus this one's, in microseconds.
    pub offset: i64,
    /// By how much the offset may be wrong.
    pub error: Duration,
    /// The time to the peer and back, of the quickest of the last rounds.
    pub rtt: Duration,
}

/// Rounds that are looked at: some 10 s.
const KEPT: usize = 100;
/// How fast two clocks may drift apart, in millionths: what an older round loses in worth.
const DRIFT: i64 = 100;
/// A round that took longer says nothing.
const LONGEST: i64 = 5_000_000;

struct Round {
    at: Stamp,
    offset: i64,
    rtt: i64,
}

impl Round {
    fn error(&self, now: Stamp) -> i64 {
        self.rtt / 2
            + now.0.saturating_sub(self.at.0).max(0) / 1_000_000 * DRIFT
            + now.0.saturating_sub(self.at.0).max(0) % 1_000_000 * DRIFT / 1_000_000
    }
}

#[derive(Default)]
pub(crate) struct Clock {
    rounds: VecDeque<Round>,
}

impl Clock {
    /// A round: sent here, received there, sent back there, received here.
    pub fn add(&mut self, sent: Stamp, received: Stamp, returned: Stamp, now: Stamp) {
        // Whatever the peer says, nothing overflows.
        let [sent, received, returned, here] =
            [sent, received, returned, now].map(|stamp| i128::from(stamp.0));
        let rtt = (here - sent) - (returned - received);
        let offset = ((received - sent) + (returned - here)) / 2;
        // (A little below zero by rounding, or as the clocks run at different speeds.)
        let (Ok(rtt), Ok(offset)) = (i64::try_from(rtt), i64::try_from(offset)) else { return };
        if !(-1000..=LONGEST).contains(&rtt) {
            return;
        }
        if self.rounds.len() == KEPT {
            self.rounds.pop_front();
        }
        self.rounds.push_back(Round { at: now, offset, rtt: rtt.max(0) });
    }

    /// By the round that can be least wrong.
    pub fn estimate(&self, now: Stamp) -> Option<ClockEstimate> {
        let best = self.rounds.iter().min_by_key(|round| round.error(now))?;
        let quickest = self.rounds.iter().map(|round| round.rtt).min()?;
        Some(ClockEstimate {
            offset: best.offset,
            error: Duration::from_micros(best.error(now) as u64),
            rtt: Duration::from_micros(quickest as u64),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Rounds with the given ways there and back, every 100 ms, between clocks that are `offset` apart and drift.
    fn measured(
        offset: i64,
        drift: f64,
        rounds: usize,
        mut way: impl FnMut(usize) -> (i64, i64),
    ) -> (Clock, Stamp) {
        let theirs = |here: i64| here + offset + (here as f64 * drift) as i64;
        let mut clock = Clock::default();
        let mut now = 0;
        for i in 0..rounds {
            let sent = i as i64 * 100_000;
            let (there, back) = way(i);
            let (received, returned) = (sent + there, sent + there + 40_000);
            now = returned + back;
            clock.add(Stamp(sent), Stamp(theirs(received)), Stamp(theirs(returned)), Stamp(now));
        }
        (clock, Stamp(now))
    }

    #[test]
    fn an_even_way_gives_the_exact_offset() {
        let (clock, now) = measured(-7_000_000, 0.0, 3, |_| (200, 200));
        let estimate = clock.estimate(now).unwrap();
        assert_eq!(estimate.offset, -7_000_000);
        assert_eq!(estimate.rtt, Duration::from_micros(400));
    }

    #[test]
    fn the_quickest_answers_count_under_jitter() {
        let mut random = fastrand::Rng::with_seed(4);
        let (clock, now) =
            measured(123_456, 0.0, 100, |_| (150 + random.i64(0..20_000), 150 + random.i64(0..20_000)));
        let estimate = clock.estimate(now).unwrap();
        let wrong = (estimate.offset - 123_456).unsigned_abs();
        assert!(wrong <= estimate.error.as_micros() as u64, "{wrong} µs of {estimate:?}");
        assert!(estimate.error < Duration::from_millis(5), "{estimate:?}");
    }

    #[test]
    fn a_drifting_clock_is_followed() {
        let (clock, now) = measured(0, 80e-6, 3000, |_| (150, 150));
        let true_offset = (now.0 as f64 * 80e-6) as i64;
        assert!((clock.estimate(now).unwrap().offset - true_offset).abs() < 50);
    }

    #[test]
    fn nonsense_changes_nothing() {
        let mut clock = Clock::default();
        clock.add(Stamp(i64::MIN), Stamp(i64::MAX), Stamp(i64::MIN), Stamp(i64::MAX));
        clock.add(Stamp(0), Stamp(i64::MAX), Stamp(i64::MIN), Stamp(5));
        clock.add(Stamp(10_000_000), Stamp(0), Stamp(0), Stamp(5));
        assert_eq!(clock.estimate(Stamp(10)), None);
    }
}
