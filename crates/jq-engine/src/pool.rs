//! What costs a noticeable share of the processor, and how much of it on this machine: stretchers, and the reverb.
//!
//! Stretchers are for voices whose pitch does not follow their rate ("keep pitch", transposition). They are made on the
//! control thread when the engine is created and lent to voices in the audio thread, so nothing is allocated or freed
//! there.

use std::time::Instant;

use jq_stretch::{CHANNELS, Stretcher};

use crate::bus::{BLOCK_FRAMES, Frame};
use crate::fx::{Chain, EffectId, EffectKind, EffectParams, KeyAt};
use crate::memory::{filled, room_for};
use crate::voice::{LoopPass, MAX_RATE, Pending};

/// Output frames the stretcher computes at a time.
pub(crate) const BLOCK: usize = 64;

/// Where in the file and its loops a block of the stretcher's input starts.
#[derive(Clone, Copy)]
pub(crate) struct Heard {
    pub(crate) pos: usize,
    pub(crate) pass: Option<LoopPass>,
    /// File frames left of the silence between two passes.
    pub(crate) gap: Option<usize>,
    /// Between which jumps the head was (see `Head::section`).
    pub(crate) section: (u32, usize),
    /// Seeks made by then.
    pub(crate) seeks: u32,
    /// How far the time that runs on through loops was ahead of `pos`.
    pub(crate) repeated: i64,
}

pub(crate) struct StretchUnit {
    pub(crate) stretcher: Stretcher,
    /// Input of one block (interleaved), room for [`MAX_RATE`].
    pub(crate) input: Vec<f32>,
    /// Output of the current block (interleaved) and how much of it is used.
    pub(crate) output: Vec<f32>,
    pub(crate) used: usize,
    /// Frames before the switch point, fed as pre-roll.
    pub(crate) history: Vec<f32>,
    /// Fraction of an input frame carried to the next block.
    pub(crate) carry: f64,
    /// Frames the head has read for it since the switch, where the resampler does not count them.
    pub(crate) fed: usize,
    /// Loop exits of the feed, waiting until they are heard (oldest first;
    /// the capacity is never exceeded).
    pub(crate) pending: Vec<Pending>,
    /// Exits of the feed queued so far.
    pub(crate) queued: u64,
    /// When each block is heard and where it starts.
    trail: Vec<(i64, Heard)>,
    /// Blocks noted, and the newest one heard by now.
    noted: usize,
    heard: Option<usize>,
}

/// Queued exits per voice; more at once are passed on right away.
const PENDING: usize = 16;
/// Blocks remembered for the heard position: the latency plus the pre-roll
/// ahead of it, also at 192 kHz.
const TRAIL: usize = 2048;

impl StretchUnit {
    pub(crate) fn new(sample_rate: u32) -> Self {
        let stretcher = Stretcher::new(sample_rate);
        // Signalsmith wants one block plus one interval of pre-roll; its
        // presets are at most 140 ms long together.
        let history = (sample_rate as usize * 14).div_ceil(100);
        Self {
            stretcher,
            input: filled(0.0, (BLOCK as f64 * MAX_RATE as f64).ceil() as usize * CHANNELS + 2 * CHANNELS),
            output: filled(0.0, BLOCK * CHANNELS),
            used: BLOCK,
            history: filled(0.0, history * CHANNELS),
            carry: 0.0,
            fed: 0,
            pending: room_for(PENDING),
            queued: 0,
            trail: vec![
                (
                    i64::MAX,
                    Heard { pos: 0, pass: None, gap: None, section: (0, 0), seeks: 0, repeated: 0 }
                );
                TRAIL
            ],
            noted: 0,
            heard: None,
        }
    }

    /// Forgets the queued exits, the heard positions and what was fed (a new switch).
    pub(crate) fn clear(&mut self, exits: u64) {
        self.fed = 0;
        self.pending.clear();
        self.queued = exits;
        self.noted = 0;
        self.heard = None;
    }

    /// Queues an exit, or hands it back if the queue is full.
    pub(crate) fn queue(&mut self, p: Pending) -> Option<Pending> {
        if self.pending.len() < self.pending.capacity() {
            self.pending.push(p);
            None
        } else {
            Some(p)
        }
    }

    /// Notes that the block starting at `from` is heard at output frame `at`.
    pub(crate) fn note(&mut self, at: i64, from: Heard) {
        self.trail[self.noted % TRAIL] = (at, from);
        self.noted += 1;
        // Never fall more than the trail behind.
        if let Some(h) = self.heard
            && self.noted - h > TRAIL
        {
            self.heard = Some(self.noted - TRAIL);
        }
    }

    /// What is heard at output frame `clock` (call with a clock that
    /// only grows); `None` before the first block is heard.
    pub(crate) fn heard_at(&mut self, clock: i64) -> Option<Heard> {
        let mut next = self.heard.map_or(0, |h| h + 1);
        while next < self.noted && self.trail[next % TRAIL].0 <= clock {
            self.heard = Some(next);
            next += 1;
        }
        self.heard.map(|h| self.trail[h % TRAIL].1)
    }

    /// The file position heard at `clock`, `heard` being the block that is: between its start and that of the next one, if
    /// playback simply runs on to that.
    pub(crate) fn within(&self, heard: Heard, clock: i64) -> usize {
        let next = self.heard.map(|i| i + 1).filter(|next| *next < self.noted);
        let Some((i, next)) = next.map(|next| (next - 1, next)) else { return heard.pos };
        let ((from, _), (to, then)) = (self.trail[i % TRAIL], self.trail[next % TRAIL]);
        if then.section != heard.section
            || then.pos < heard.pos
            || then.gap.is_some()
            || heard.gap.is_some()
            || to <= from
        {
            return heard.pos;
        }
        let gone = (clock - from).clamp(0, to - from) as usize;
        heard.pos + (then.pos - heard.pos) * gone / (to - from) as usize
    }

    /// Input frames that fit into [`StretchUnit::input`].
    pub(crate) fn input_frames(&self) -> usize {
        self.input.len() / CHANNELS
    }

    pub(crate) fn history_frames(&self) -> usize {
        self.history.len() / CHANNELS
    }

    /// Output frames by which the output lags behind the input at time
    /// ratio `rate`, so that input fed now is heard that much later.
    pub(crate) fn latency(&self, rate: f64) -> usize {
        let s = &self.stretcher;
        (s.input_latency() as f64 / rate.max(0.01) + s.output_latency() as f64).round() as usize
    }
}

/// Stretchers and pre-roll ([`crate::EngineConfig`]'s `stretchers` and
/// `prime_ratio`) for this machine, from what one stretcher costs.
pub(crate) fn measure(sample_rate: u32) -> (usize, u32) {
    let cost = Stretcher::cost(sample_rate);
    (pool_size_for(cost), prime_ratio_for(cost))
}

/// Share of real time (0.01 = 1 %) one reverb takes on this machine, whatever its values.
///
/// Allocates and takes a few milliseconds: for deciding, on the control thread, how many cues may have one.
pub fn reverb_cost(sample_rate: u32) -> f64 {
    let (decay, pre_delay, size, damping) = (2.0, 0.02, 1.0, 0.5);
    let room = EffectKind::Reverb { decay, pre_delay, size, damping, low_cut: 100.0, high_cut: 9000.0 };
    let settings = room.mixed(1.0, 1.0);
    let mut chain = Chain::new([EffectParams { id: EffectId(0), on: true, settings }], sample_rate);
    let sound: [Frame; BLOCK_FRAMES] = std::array::from_fn(|i| [(i as f32 * 0.013).sin() * 0.3; 2]);
    // The quickest of a few runs of 50 ms: the others were interrupted.
    let blocks = (sample_rate as usize / 20).div_ceil(BLOCK_FRAMES);
    let quickest = (0..5).map(|_| {
        let start = Instant::now();
        for _ in 0..blocks {
            let mut block = sound;
            chain.run(&mut block, KeyAt::NONE);
            std::hint::black_box(&block);
        }
        start.elapsed().as_secs_f64()
    });
    let audio = (blocks * BLOCK_FRAMES) as f64 / f64::from(sample_rate.max(1));
    quickest.fold(f64::INFINITY, f64::min) / audio
}

/// How many voices may be stretched at once: together at most a quarter of
/// the CPU's real time.
fn pool_size_for(cost: f64) -> usize {
    if cost.is_nan() || cost <= 0.0 {
        return 2;
    }
    ((0.25 / cost) as usize).clamp(2, 32)
}

/// Output frames of pre-roll a voice may compute per output frame of a
/// callback, keeping that work to about a quarter of the callback too.
fn prime_ratio_for(cost: f64) -> u32 {
    if cost.is_nan() || cost <= 0.0 {
        return 4;
    }
    ((0.25 / cost) as u32).clamp(4, 64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reverb_costs_something_but_not_all_there_is() {
        let cost = reverb_cost(48_000);
        println!("{:.2} %", cost * 100.0);
        // (Without optimizations it is many times dearer.)
        assert!(cost > 0.0 && cost < 1.0, "{cost}");
    }

    #[test]
    fn pool_and_pre_roll_follow_the_cost() {
        assert_eq!(pool_size_for(0.007), 32);
        assert_eq!(pool_size_for(0.03), 8);
        assert_eq!(pool_size_for(0.5), 2);
        assert_eq!(pool_size_for(f64::NAN), 2);
        assert_eq!(prime_ratio_for(0.007), 35);
        assert_eq!(prime_ratio_for(0.1), 4);
    }
}
