//! Timecode as the program shows it: how frame rates and starts are called, the address a cue sends at the moment, and
//! the ruler of a waveform with addresses in place of the cue's time.

use jq_core::TimecodeState;
use jq_show::{Address, FrameRate, TimecodeStart};

use crate::format::number;
use crate::i18n::t;
use crate::model::ShowModel;

/// How a frame rate is called: "25 fps", "29.97 fps drop".
pub fn rate_text(rate: FrameRate) -> String {
    let number = number(rate.name().trim_end_matches(" drop").parse().unwrap_or_default(), None);
    if rate.drops() { t!("timecode.rate_drop", rate = number) } else { t!("timecode.rate", rate = number) }
}

/// What a timecode cue begins with: the address, or that it sends the time of day.
pub fn start_text(start: TimecodeStart) -> String {
    match start {
        TimecodeStart::At(address) => address.to_string(),
        TimecodeStart::TimeOfDay => t!("timecode.time_of_day"),
    }
}

/// The address `timecode` is at, counted at the rate of `show`.
pub fn address_now(timecode: &TimecodeState, show: &ShowModel) -> String {
    timecode.address(show.view.show.timecode_rate, 0.0).to_string()
}

/// Least room between the labels of a [`Scale`], px.
const ROOM: f64 = 104.0;

/// The addresses along the time of a sound cue, as it sends them the first time through.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Scale {
    pub rate: FrameRate,
    /// The address at `from`, seconds of the cue's time line, where the cue begins.
    pub start: Address,
    pub from: f64,
}

impl Scale {
    /// The marks of a ruler in its visible part (`left` to `right`, px of content `px_per_sec` wide per second): where
    /// they are, in seconds, and their addresses. None before the cue begins.
    pub fn ticks(&self, px_per_sec: f64, left: f64, right: f64) -> Vec<(f64, String)> {
        if px_per_sec <= 0.0 {
            return Vec::new();
        }
        let per_second = self.rate.per_second();
        let px_per_frame = px_per_sec / per_second;
        let first = self.rate.frame_of(self.start);
        let frame_at = |px: f64| first as f64 + (px / px_per_sec - self.from) * per_second;
        let (low, high) = (frame_at(left).max(first as f64), frame_at(right));
        let tick = |frame: i64| {
            let secs = self.from + (frame - first) as f64 / per_second;
            (secs, self.rate.address_of(frame).to_string())
        };
        let count = i64::from(self.rate.count());
        // Within a second by frames.
        if let Some(step) = [1, 2, 5, 10].into_iter().find(|step| *step as f64 * px_per_frame >= ROOM) {
            // (Counted anew in each second, or 24 or 25 frames would not begin with a whole one.)
            let seconds = (low as i64).div_euclid(count)..=(high.ceil() as i64).div_euclid(count);
            let frames = seconds.flat_map(|second| {
                (0..count)
                    .step_by(step as usize)
                    .filter(move |at| count - at >= step)
                    .map(move |at| (second, at))
            });
            let frames = frames.map(|(second, at)| second * count + at);
            return frames.filter(|frame| (low..=high).contains(&(*frame as f64))).map(tick).collect();
        }
        const STEPS: [i64; 12] = [1, 2, 5, 10, 15, 30, 60, 120, 300, 600, 1800, 3600];
        let step =
            STEPS.into_iter().find(|step| (step * count) as f64 * px_per_frame >= ROOM).unwrap_or(3600);
        // By the seconds of the addresses, as a rate that drops some has not as many frames in each minute.
        let day = self.rate.frames_a_day();
        let second_of = |frame: i64| {
            let at = self.rate.address_of(frame);
            let seconds =
                i64::from(at.hours()) * 3600 + i64::from(at.minutes()) * 60 + i64::from(at.seconds());
            frame.div_euclid(day) * 86_400 + seconds
        };
        let frame_of = |second: i64| {
            let of_day = second.rem_euclid(86_400);
            let part = |secs: i64, round: i64| (secs % round) as u8;
            let at = Address::new(part(of_day / 3600, 24), part(of_day / 60, 60), part(of_day, 60), 0);
            second.div_euclid(86_400) * day + at.map_or(0, |at| self.rate.frame_of(at))
        };
        let seconds = second_of(low as i64).div_euclid(step)..=second_of(high.ceil() as i64).div_euclid(step);
        let frames = seconds.map(|at| frame_of(at * step));
        frames.filter(|frame| (low..=high).contains(&(*frame as f64))).map(tick).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scale(rate: FrameRate, start: &str, from: f64) -> Scale {
        Scale { rate, start: start.parse().unwrap(), from }
    }

    #[test]
    fn rates_and_starts_have_names() {
        let names: std::collections::HashSet<String> = FrameRate::ALL.into_iter().map(rate_text).collect();
        assert_eq!(names.len(), FrameRate::ALL.len());
        assert_eq!(start_text(TimecodeStart::default()), "01:00:00:00");
        assert_eq!(start_text(TimecodeStart::TimeOfDay), t!("timecode.time_of_day"));
    }

    #[test]
    fn a_ruler_has_whole_addresses_with_room_between_them() {
        let scale = scale(FrameRate::F25, "01:00:00:10", 2.0);
        // 100 px per second: a label each second would be too close.
        let ticks = scale.ticks(100.0, 0.0, 1000.0);
        let labels: Vec<&str> = ticks.iter().map(|(_, label)| label.as_str()).collect();
        assert_eq!(labels, ["01:00:02:00", "01:00:04:00", "01:00:06:00", "01:00:08:00"]);
        assert!((ticks[0].0 - 3.6).abs() < 1e-9, "{ticks:?}");
        // Closer, by frames; none before the cue.
        let ticks = scale.ticks(2000.0, 0.0, 6400.0);
        assert_eq!(ticks[0], (2.0, "01:00:00:10".to_owned()));
        assert_eq!(ticks[1].1, "01:00:00:12");
        assert!(ticks.iter().any(|(_, label)| label == "01:00:01:00"));
        assert!(scale.ticks(0.0, 0.0, 100.0).is_empty());
    }

    #[test]
    fn every_mark_is_where_its_address_is_sent() {
        for rate in FrameRate::ALL {
            for (start, px_per_sec) in [("00:59:58:00", 2.0), ("23:59:30:12", 20.0), ("10:00:00:00", 700.0)] {
                let scale = scale(rate, start, 1.5);
                let ticks = scale.ticks(px_per_sec, 0.0, 1600.0);
                assert!(ticks.len() > 2, "{rate:?} {start}: {ticks:?}");
                for pair in ticks.windows(2) {
                    let apart = (pair[1].0 - pair[0].0) * px_per_sec;
                    assert!(apart >= ROOM * 0.95, "{rate:?} {start}: {apart} px");
                }
                for (secs, label) in ticks {
                    let frame =
                        rate.frame_of(scale.start) + ((secs - 1.5) * rate.per_second()).round() as i64;
                    assert_eq!(rate.address_of(frame).to_string(), label, "{rate:?} at {secs}");
                }
            }
        }
    }
}
