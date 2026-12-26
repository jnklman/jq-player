//! Beats tapped by hand for the time of a delay.

use std::time::{Duration, Instant};

/// Taps further apart than the longest time of a delay belong to no beat: the later one begins a new one.
const LONGEST: Duration = Duration::from_millis(4000);
/// So many are counted together at most, or a change of tempo would be followed too slowly.
const MOST: usize = 9;
/// A gap this many times longer or shorter than those before is another tempo.
const OTHER: f64 = 1.4;

/// The taps of one beat, the last one last.
#[derive(Clone, Debug, Default)]
pub struct Taps(Vec<Instant>);

impl Taps {
    /// Seconds between the taps until the last one, evened out over them.
    fn beat(&self) -> Option<f64> {
        let (first, last) = (self.0.first()?, self.0.last()?);
        let gaps = self.0.len() - 1;
        (gaps > 0).then(|| (*last - *first).as_secs_f64() / gaps as f64)
    }

    /// A tap at `now`; the beat in seconds, from the second one on.
    pub fn tap(&mut self, now: Instant) -> Option<f64> {
        if let Some(last) = self.0.last().copied() {
            let gap = now.saturating_duration_since(last);
            if gap > LONGEST {
                self.0.clear();
            } else if let Some(beat) = self.beat() {
                let ratio = gap.as_secs_f64() / beat;
                if !(1.0 / OTHER..=OTHER).contains(&ratio) {
                    self.0 = vec![last];
                }
            }
        }
        self.0.push(now);
        let old = self.0.len().saturating_sub(MOST);
        self.0.drain(..old);
        self.beat()
    }

    /// Whether a tap at `now` begins a new beat for being too late for the one before.
    pub fn is_over(&self, now: Instant) -> bool {
        self.0.last().is_none_or(|last| now.saturating_duration_since(*last) > LONGEST)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The beats (ms) after taps at these times (ms).
    fn tapped(times: &[u64]) -> Vec<Option<u64>> {
        let (start, mut taps) = (Instant::now(), Taps::default());
        let tap = |&at: &u64| taps.tap(start + Duration::from_millis(at));
        times.iter().map(tap).map(|beat| beat.map(|beat| (beat * 1000.0).round() as u64)).collect()
    }

    #[test]
    fn a_beat_is_evened_out() {
        assert_eq!(tapped(&[0, 520, 1000, 1500]), [None, Some(520), Some(500), Some(500)]);
    }

    #[test]
    fn another_tempo_or_a_long_rest_begins_anew() {
        assert_eq!(tapped(&[0, 500, 1000, 1250, 1500]), [None, Some(500), Some(500), Some(250), Some(250)]);
        assert_eq!(tapped(&[0, 500, 5000, 5700]), [None, Some(500), None, Some(700)]);
    }

    #[test]
    fn a_tempo_that_drifts_is_followed() {
        let times: Vec<u64> = (0..10).map(|i| i * 500).chain((1..=8).map(|i| 4500 + i * 450)).collect();
        assert_eq!(tapped(&times).last(), Some(&Some(450)));
    }
}
