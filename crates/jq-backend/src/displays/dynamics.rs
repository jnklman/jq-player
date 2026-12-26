//! The levels at a compressor, limiter or gate and what it takes away, now and in the last seconds.

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Duration;

use jq_engine::TapFrame;

use super::{SILENT_DB, level_db, loudest};

/// How many moments the history has: 5 s.
pub const HISTORY: usize = 150;
/// How long a moment is.
const MOMENT: Duration = Duration::from_micros(33_333);

/// The loudest of a thirtieth of a second.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Moment {
    /// What the effect went by (of a compressor or gate what its detector heard, else what went in), the louder side, in dBFS;
    /// from [`SILENT_DB`] on.
    pub level_db: f32,
    /// The most that was taken away, in dB.
    pub reduction_db: f32,
}

/// Less than that is nothing: a long release never quite comes to its end.
const LEAST_DB: f32 = 0.01;

const SILENCE: Moment = Moment { level_db: SILENT_DB, reduction_db: 0.0 };

#[derive(Clone, Debug, PartialEq)]
pub struct Dynamics {
    /// The loudest sample (1 = full scale) of each side since the last look, going in and coming out.
    pub input: [f32; 2],
    pub output: [f32; 2],
    /// The same of what the effect went by.
    pub heard: [f32; 2],
    /// The [`HISTORY`] last moments, the oldest first.
    pub history: Vec<Moment>,
}

pub(super) struct Follower {
    rate: u32,
    input: [f32; 2],
    output: [f32; 2],
    heard: [f32; 2],
    /// The moment under way, and its frames so far.
    moment: Moment,
    frames: u32,
    history: VecDeque<Moment>,
    /// Time without a signal that is not in the history yet.
    waited: Duration,
}

impl Follower {
    pub(super) fn new(rate: u32) -> Self {
        Self {
            rate,
            input: [0.0; 2],
            output: [0.0; 2],
            heard: [0.0; 2],
            moment: SILENCE,
            frames: 0,
            history: std::iter::repeat_n(SILENCE, HISTORY).collect(),
            waited: Duration::ZERO,
        }
    }

    pub(super) fn rate(&self) -> u32 {
        self.rate
    }

    fn end_moment(&mut self) {
        self.history.pop_front();
        self.history.push_back(std::mem::replace(&mut self.moment, SILENCE));
        self.frames = 0;
    }

    pub(super) fn take(&mut self, mut frames: &[TapFrame]) {
        let length = (self.rate / 30).max(1);
        while !frames.is_empty() {
            let (part, rest) = frames.split_at(frames.len().min((length - self.frames) as usize));
            let mut peak = [0.0; 2];
            for frame in part {
                self.input = loudest(self.input, frame.before);
                peak = loudest(peak, frame.heard.unwrap_or(frame.before));
                self.output = loudest(self.output, frame.after);
                if frame.reduction_db > LEAST_DB {
                    self.moment.reduction_db = self.moment.reduction_db.max(frame.reduction_db);
                }
            }
            self.heard = loudest(self.heard, peak);
            self.moment.level_db = self.moment.level_db.max(level_db(peak[0].max(peak[1])));
            self.frames += part.len() as u32;
            if self.frames == length {
                self.end_moment();
            }
            frames = rest;
        }
        self.waited = Duration::ZERO;
    }

    /// Nothing is heard for a while: the history goes on.
    pub(super) fn wait(&mut self, passed: Duration) {
        self.waited += passed;
        while self.waited >= MOMENT {
            self.waited -= MOMENT;
            self.end_moment();
        }
    }

    /// As it is now; `None` once the whole history is silent.
    pub(super) fn look(&mut self) -> Option<Arc<Dynamics>> {
        let [input, output, heard] = [&mut self.input, &mut self.output, &mut self.heard].map(std::mem::take);
        let silent = [input, output, heard] == [[0.0; 2]; 3];
        if silent && self.moment == SILENCE && self.history.iter().all(|moment| *moment == SILENCE) {
            return None;
        }
        let history = self.history.iter().copied().collect();
        Some(Arc::new(Dynamics { input, output, heard, history }))
    }
}
