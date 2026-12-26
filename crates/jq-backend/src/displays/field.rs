//! The two sides of what comes out of a stereo, against each other: the points of a goniometer and the correlation.

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Duration;

use jq_engine::TapFrame;

use super::{FALLS, SILENT_DB, level_db, loudest};

/// How many points there are at most: those of the last 130 ms.
pub const TRACE: usize = 1024;
const TRACE_TIME: Duration = Duration::from_millis(130);
/// The correlation goes by about the last half second: what is this old counts for 1/e.
const WINDOW: Duration = Duration::from_millis(250);
/// Frames whose sums are weighed alike, which no eye can tell from each by itself.
const PART: usize = 64;
/// Below this (−70 dBFS, as a mean) there is nothing whose sides could be compared.
const LEAST: f64 = 1e-7;
/// The picture is made larger for what is quiet, up to that much (40 dB).
const MOST_GAIN: f32 = 100.0;
/// And follows a level that falls by so many dB a second.
const FOLLOWS_DB: f32 = 20.0;

#[derive(Clone, Debug, PartialEq)]
pub struct StereoField {
    /// The loudest sample (1 = full scale) of each side since the last look, going in and coming out.
    pub input: [f32; 2],
    pub output: [f32; 2],
    /// Samples as they came out, the oldest first: half the difference of the sides (right less left) and half their sum,
    /// so that what is the same on both lies on the vertical, and that of the left alone goes to the upper left. Made as
    /// large as the picture has room for: |x| + |y| is 1 at most.
    pub points: Vec<[f32; 2]>,
    /// How alike both sides are: 1 the same, 0 unrelated (or only one of them), −1 inverse. `None` while there is nothing to
    /// compare.
    pub correlation: Option<f32>,
}

pub(super) struct Scope {
    rate: u32,
    input: [f32; 2],
    output: [f32; 2],
    /// Left and right of the last moment, and how many frames there are to the next one.
    points: VecDeque<[f32; 2]>,
    until: usize,
    /// What fills the picture (1 = full scale).
    full: f32,
    /// Weighed means of l², r² and l · r.
    sums: [f64; 3],
    silent: Duration,
}

impl Scope {
    pub(super) fn new(rate: u32) -> Self {
        Self {
            rate,
            input: [0.0; 2],
            output: [0.0; 2],
            points: VecDeque::with_capacity(TRACE),
            until: 0,
            full: 0.0,
            sums: [0.0; 3],
            silent: FALLS,
        }
    }

    pub(super) fn rate(&self) -> u32 {
        self.rate
    }

    /// Frames from one point to the next.
    fn stride(&self) -> usize {
        ((TRACE_TIME.as_secs_f64() * f64::from(self.rate) / TRACE as f64) as usize).max(1)
    }

    pub(super) fn take(&mut self, frames: &[TapFrame]) {
        for part in frames.chunks(PART) {
            let mut sums = [0f32; 3];
            for frame in part {
                self.input = loudest(self.input, frame.before);
                self.output = loudest(self.output, frame.after);
                let [l, r] = frame.after;
                sums = [sums[0] + l * l, sums[1] + r * r, sums[2] + l * r];
            }
            let keep = (-(part.len() as f64) / (WINDOW.as_secs_f64() * f64::from(self.rate))).exp();
            for (mean, sum) in self.sums.iter_mut().zip(sums) {
                *mean = *mean * keep + f64::from(sum) / part.len() as f64 * (1.0 - keep);
            }
        }
        let stride = self.stride();
        for frame in frames.iter().skip(self.until).step_by(stride) {
            if self.points.len() == TRACE {
                self.points.pop_front();
            }
            self.points.push_back(frame.after);
        }
        let taken = frames.len().saturating_sub(self.until).div_ceil(stride);
        self.until = self.until + taken * stride - frames.len();
    }

    /// Nothing is heard for a while: its points go.
    pub(super) fn wait(&mut self, passed: Duration) {
        let gone = (passed.as_secs_f64() / TRACE_TIME.as_secs_f64() * TRACE as f64) as usize;
        self.points.drain(..gone.min(self.points.len()));
        self.sums = [0.0; 3];
    }

    fn correlation(&self) -> Option<f32> {
        let [left, right, both] = self.sums;
        if (left + right) / 2.0 < LEAST {
            return None;
        }
        // (Beside a side that is silent the other is like nothing.)
        let powers = (left * right).sqrt();
        Some(if powers < LEAST * 1e-3 { 0.0 } else { (both / powers).clamp(-1.0, 1.0) as f32 })
    }

    /// As it is now, `passed` after the last look; `None` once all of it has been silent for so long that its bars have
    /// fallen.
    pub(super) fn look(&mut self, passed: Duration) -> Option<Arc<StereoField>> {
        let [input, output] = [&mut self.input, &mut self.output].map(std::mem::take);
        let quiet = [input, output] == [[0.0; 2]; 2];
        self.silent = if quiet { self.silent + passed } else { Duration::ZERO };
        let largest = self.points.iter().fold([0.0; 2], |largest, point| loudest(largest, *point));
        let largest = largest[0].max(largest[1]);
        let falls = 10f32.powf(-FOLLOWS_DB / 20.0 * passed.as_secs_f32());
        self.full = largest.max(self.full * falls).max(1.0 / MOST_GAIN);
        if self.silent >= FALLS {
            return None;
        }
        let gain = 0.5 / self.full;
        let silent = level_db(largest) <= SILENT_DB;
        let points = self.points.iter().map(|[l, r]| [(r - l) * gain, (r + l) * gain]);
        let points = if silent { Vec::new() } else { points.collect() };
        Some(Arc::new(StereoField { input, output, points, correlation: self.correlation() }))
    }
}
