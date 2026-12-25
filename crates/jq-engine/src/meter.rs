//! Metering: the loudest since the last report, of a bus and an input (both sides) and of a channel of the device.
//!
//! What falls silent reports a peak of 0 once and then nothing.

use crate::bus::Frame;

/// The loudest sample of each side, by its size.
///
/// Four frames are compared side by side, which the compiler turns into vector instructions; it may not reorder one
/// running maximum of floats by itself.
pub(crate) fn peak_of(frames: &[Frame]) -> Frame {
    // (Never NaN, which no comparison takes over.)
    let louder = |peak: Frame, frame: Frame| {
        let [l, r] = frame.map(f32::abs);
        [if l > peak[0] { l } else { peak[0] }, if r > peak[1] { r } else { peak[1] }]
    };
    let mut peaks = [[0.0; 2]; 4];
    let (fours, rest) = frames.as_chunks::<4>();
    for four in fours {
        for (peak, frame) in peaks.iter_mut().zip(four) {
            *peak = louder(*peak, *frame);
        }
    }
    peaks.iter().chain(rest).copied().fold([0.0; 2], louder)
}

/// The meter of a stereo signal.
#[derive(Clone, Copy, Default)]
pub(crate) struct StereoPeak {
    /// The loudest since the last report.
    peak: Frame,
    /// The last report was of a signal, so one of silence has to follow it.
    reported: bool,
}

impl StereoPeak {
    pub(crate) fn take(&mut self, frames: &[Frame]) {
        self.peak = peak_of(&[self.peak, peak_of(frames)]);
    }

    /// What to report; `None` if it was silence and that is known already.
    pub(crate) fn report(&mut self) -> Option<Frame> {
        let peak = std::mem::take(&mut self.peak);
        let sounds = peak != [0.0; 2];
        let due = sounds || self.reported;
        self.reported = sounds;
        due.then_some(peak)
    }
}

/// The meter of a channel of the device.
#[derive(Clone, Copy, Default)]
pub(crate) struct ChannelPeak {
    /// The loudest since the last report.
    peak: f32,
    /// The last report was of a signal, so one of silence has to follow it.
    reported: bool,
}

impl ChannelPeak {
    pub(crate) fn take<'a>(&mut self, samples: impl Iterator<Item = &'a f32>) {
        // (A NaN is louder than nothing.)
        self.peak = samples.map(|s| s.abs()).fold(self.peak, |peak, s| if s > peak { s } else { peak });
    }

    /// What to report; `None` if it was silence and that is known already.
    pub(crate) fn report(&mut self) -> Option<f32> {
        let peak = std::mem::take(&mut self.peak);
        let due = peak > 0.0 || self.reported;
        self.reported = peak > 0.0;
        due.then_some(peak)
    }
}
