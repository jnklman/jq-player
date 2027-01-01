//! Timecode of the voices, sent as LTC on a channel of the device. Of the voices that have some ([`VoiceTimecode`]) one
//! sends; where it is heard to be is told once per block ([`Pulse`]), and the [`Generator`] counts on from there. All of it
//! runs on the audio thread, in the memory it was made with.

use jq_timecode::FrameRate;

/// Bits of a word of LTC, one word a frame. Each bit has two halves, between which a one has another edge.
const BITS: usize = 80;
const HALVES: usize = BITS * 2;
/// How long an edge takes (seconds), as the standard has it, so that the line is not fed a hard step.
const EDGE: f64 = 40e-6;
/// The speed of the timecode is changed by so much at most to even out what it is off, and over so many blocks.
const MOST_OFF: f64 = 0.05;
const EVENED_IN: f64 = 8.0;
/// Further off than this (frames of timecode) it jumps.
const JUMP: f64 = 0.5;
/// A word may begin so many samples late: what is left of it can be read all the same.
const LATE: f64 = 2.0;

/// The timecode of a voice. Frames of timecode count from 00:00:00:00 on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VoiceTimecode {
    pub rate: FrameRate,
    pub from: TimecodeFrom,
    /// Through loops it counts on with the time ([`crate::VoiceParams::repeated`]) in place of going back with the file.
    pub run_on: bool,
    /// Of the voices that play or are paused the one with the highest sends, from its first frame until its sound is over.
    pub order: u64,
}

/// What a voice's timecode goes by.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TimecodeFrom {
    /// The place in the file: at `frame` it is at `address`, and it runs as fast as the file is played.
    Place { frame: usize, address: f64 },
    /// The output: at its frame `at` ([`crate::Event::Position`] counts them) it is at `address`.
    Clock { at: u64, address: f64 },
}

/// Where timecode goes out as LTC, whatever else would go there.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ltc {
    /// The channel of the device, from 0.
    pub channel: usize,
    /// Linear, at most 1.
    pub gain: f32,
}

impl VoiceTimecode {
    /// See [`crate::voice::Voice::pulse`]; `place` gives the position, how far the time that runs on is ahead of that, the
    /// file frames per output frame and whether it is in the silence between two passes.
    pub(crate) fn pulse(
        &self,
        sample_rate: u32,
        played: usize,
        now: u64,
        place: impl FnOnce() -> (usize, i64, f64, bool),
    ) -> Option<Pulse> {
        let per_frame = self.rate.per_second() / f64::from(sample_rate.max(1));
        let (end, step, stands) = match self.from {
            TimecodeFrom::Clock { at, address } => {
                // (A difference either way, as the frame may be one to come.)
                let gone = now.wrapping_sub(at) as i64;
                (address + gone as f64 * per_frame, per_frame, false)
            }
            TimecodeFrom::Place { frame, address } => {
                let (pos, repeated, speed, gap) = place();
                let on = if self.run_on { repeated } else { 0 };
                let gone = pos as i64 - frame as i64 + on;
                (address + gone as f64 * per_frame, per_frame * speed, gap && !self.run_on)
            }
        };
        let played = if stands { 0 } else { played };
        Some(Pulse { order: self.order, rate: self.rate, from: 0, played, end, step })
    }
}

/// Where the timecode of a voice is after a block.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Pulse {
    pub(crate) order: u64,
    pub(crate) rate: FrameRate,
    /// The voice played so many frames of the block, from `from` on. None: it stands.
    pub(crate) from: usize,
    pub(crate) played: usize,
    /// Frames of timecode after the last of them, and how many go by with each.
    pub(crate) end: f64,
    pub(crate) step: f64,
}

/// What of a frame the generator is at.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Word {
    /// None: the next one begins with the next frame after this one.
    Waits(i64),
    Sends(i64),
}

pub(crate) struct Generator {
    sample_rate: f64,
    out: Option<Ltc>,
    rate: FrameRate,
    /// Frames of timecode with their fraction.
    phase: f64,
    /// `None`: nothing is sent.
    word: Option<Word>,
    /// The level of each half of a bit of the word.
    levels: [f32; HALVES],
    /// What was sent last, and how far that is faded in.
    level: f32,
    gate: f32,
}

impl Generator {
    pub(crate) fn new(sample_rate: u32) -> Self {
        Self {
            sample_rate: f64::from(sample_rate.max(1)),
            out: None,
            rate: FrameRate::default(),
            phase: 0.0,
            word: None,
            levels: [0.0; HALVES],
            level: 0.0,
            gate: 0.0,
        }
    }

    pub(crate) fn set_out(&mut self, out: Option<Ltc>) {
        self.out = out.map(|ltc| Ltc { gain: crate::sane_gain(ltc.gain).min(1.0), ..ltc });
        if out.is_none() {
            (self.word, self.gate) = (None, 0.0);
        }
    }

    /// Puts the timecode of a block in the place of what is on its channel: silence but for what `pulse` was heard of.
    pub(crate) fn play(&mut self, block: &mut [f32], channels: usize, pulse: Option<Pulse>) {
        let Some(Ltc { channel, gain }) = self.out.filter(|ltc| ltc.channel < channels) else { return };
        let (from, played) = pulse.map_or((0, 0), |pulse| (pulse.from, pulse.played));
        let mut step = 0.0;
        match pulse.filter(|_| played > 0) {
            Some(pulse) => step = self.follow(&pulse),
            None => self.word = None,
        }
        let fade = (1.0 / (EDGE * self.sample_rate).max(1.0)) as f32;
        for (i, sample) in block.iter_mut().skip(channel).step_by(channels).enumerate() {
            let sends = (from..from + played).contains(&i) && self.advance(step);
            self.gate = if sends { self.gate + fade } else { self.gate - fade }.clamp(0.0, 1.0);
            *sample = self.level * self.gate * gain;
        }
    }

    /// Goes along with the voice: how many frames of timecode each frame of the block takes.
    fn follow(&mut self, pulse: &Pulse) -> f64 {
        let begin = pulse.end - pulse.step * pulse.played as f64;
        if self.word.is_some() && self.rate == pulse.rate {
            // (Over midnight it is the same address.)
            let day = pulse.rate.frames_a_day() as f64;
            let off = begin - self.phase;
            let off = off - day * (off / day).round();
            if off.abs() < JUMP {
                let most = MOST_OFF * pulse.step;
                return pulse.step + (off / (EVENED_IN * pulse.played as f64)).clamp(-most, most);
            }
        }
        self.rate = pulse.rate;
        self.phase = begin;
        let frame = begin.floor();
        // (A rounding before the frame it would begin at counts as that one.)
        let late = begin - frame <= LATE * pulse.step;
        self.word = Some(Word::Waits(if late { frame as i64 - 1 } else { frame as i64 }));
        pulse.step
    }

    /// The level at the phase, then one frame on; false while it waits for a word to begin.
    #[inline]
    fn advance(&mut self, step: f64) -> bool {
        let frame = self.phase.floor();
        let now = frame as i64;
        let goes_on = match self.word {
            Some(Word::Sends(sent)) => {
                if sent != now {
                    self.begin_word(now);
                }
                true
            }
            Some(Word::Waits(before)) if before != now => {
                self.begin_word(now);
                true
            }
            _ => false,
        };
        if goes_on {
            let half = (self.phase - frame) * HALVES as f64;
            let edge = (0.5 * EDGE * self.sample_rate * step * HALVES as f64).clamp(1e-9, 0.5);
            self.level = self.level_at(half, edge as f32);
        }
        self.phase += step;
        goes_on
    }

    /// The level `half` halves of a bit into the word, whose edges take `edge` to either side.
    #[inline]
    fn level_at(&self, half: f64, edge: f32) -> f32 {
        let i = (half as usize).min(HALVES - 1);
        let into = (half - i as f64) as f32;
        let level = self.levels[i];
        if into < edge {
            // (Each word ends at the level the next one leaves, see `word_of`.)
            let before = if i == 0 { -self.levels[0] } else { self.levels[i - 1] };
            before + (level - before) * (0.5 + 0.5 * into / edge)
        } else if into > 1.0 - edge {
            let after = self.levels.get(i + 1).copied().unwrap_or(self.levels[0]);
            level + (after - level) * (0.5 - 0.5 * (1.0 - into) / edge)
        } else {
            level
        }
    }

    fn begin_word(&mut self, frame: i64) {
        self.word = Some(Word::Sends(frame));
        let word = word_of(self.rate, frame);
        let mut level = -1.0;
        for (bit, halves) in self.levels.as_chunks_mut::<2>().0.iter_mut().enumerate() {
            level = -level;
            halves[0] = level;
            if word >> bit & 1 == 1 {
                level = -level;
            }
            halves[1] = level;
        }
    }
}

/// The word of LTC for a frame, the bit sent first being the lowest: its address, whether the rate drops addresses, and a
/// bit that makes the number of zeros even, so that every word begins with an edge up.
fn word_of(rate: FrameRate, frame: i64) -> u128 {
    /// 0011 1111 1111 1101 as it is sent.
    const SYNC: u128 = 0b1011_1111_1111_1100;
    let address = rate.address_of(frame);
    let digits = |value: u8| (u128::from(value % 10), u128::from(value / 10));
    let mut word = SYNC << 64;
    let places =
        [(address.frames(), 0), (address.seconds(), 16), (address.minutes(), 32), (address.hours(), 48)];
    for (value, at) in places {
        let (ones, tens) = digits(value);
        word |= ones << at | tens << (at + 8);
    }
    if rate.drops() {
        word |= 1 << 10;
    }
    if word.count_ones() % 2 == 1 {
        word |= 1 << if rate.count() == 25 { 59 } else { 27 };
    }
    word
}
