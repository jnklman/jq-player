//! What the effects are built from: values that glide, delay lines, and a place in one that moves without a pitch sweep.

use crate::bus::Frame;
use crate::memory::filled;

/// A value moving in a straight line, sample by sample.
#[derive(Clone, Copy, Default)]
pub(super) struct Glide {
    now: f32,
    to: f32,
    step: f32,
    left: u32,
}

impl Glide {
    pub(super) fn aim(&mut self, to: f32, frames: u32) {
        self.to = to;
        self.left = if to == self.now { 0 } else { frames };
        if self.left == 0 {
            self.now = to;
        } else {
            self.step = (to - self.now) / frames as f32;
        }
    }

    pub(super) fn now(&self) -> f32 {
        self.now
    }

    pub(super) fn is_done(&self) -> bool {
        self.left == 0
    }

    /// Goes where it is on its way to at once.
    pub(super) fn finish(&mut self) {
        self.aim(self.to, 0);
    }

    /// At `value`.
    pub(super) fn at(value: f32) -> Self {
        Self { now: value, to: value, ..Self::default() }
    }

    /// It stays at `value`.
    pub(super) fn rests_at(&self, value: f32) -> bool {
        self.left == 0 && self.now == value
    }

    #[inline]
    pub(super) fn next(&mut self) -> f32 {
        if self.left > 0 {
            self.left -= 1;
            self.now = if self.left == 0 { self.to } else { self.now + self.step };
        }
        self.now
    }
}

/// Several values moving together, each in a straight line.
#[derive(Clone, Copy)]
pub(super) struct Glides<const N: usize> {
    now: [f32; N],
    to: [f32; N],
    step: [f32; N],
    left: u32,
}

impl<const N: usize> Default for Glides<N> {
    fn default() -> Self {
        Self { now: [0.0; N], to: [0.0; N], step: [0.0; N], left: 0 }
    }
}

impl<const N: usize> Glides<N> {
    pub(super) fn aim(&mut self, to: [f32; N], frames: u32) {
        (self.to, self.left) = (to, frames);
        if frames == 0 {
            self.now = to;
        } else {
            self.step = std::array::from_fn(|i| (to[i] - self.now[i]) / frames as f32);
        }
    }

    /// Where they go, or are.
    pub(super) fn target(&self) -> [f32; N] {
        self.to
    }

    /// Frames until they are there.
    pub(super) fn left(&self) -> usize {
        self.left as usize
    }

    /// Goes on by `frames`, at most those left while it moves: what the first of them has, and how much more each next.
    pub(super) fn pass(&mut self, frames: usize) -> ([f32; N], [f32; N]) {
        if self.left == 0 {
            return (self.now, [0.0; N]);
        }
        let first = std::array::from_fn(|i| self.now[i] + self.step[i]);
        self.left = self.left.saturating_sub(frames as u32);
        self.now = if self.left == 0 {
            self.to
        } else {
            std::array::from_fn(|i| self.now[i] + self.step[i] * frames as f32)
        };
        (first, self.step)
    }

    #[inline]
    pub(super) fn next(&mut self) -> &[f32; N] {
        if self.left > 0 {
            self.left -= 1;
            if self.left == 0 {
                self.now = self.to;
            } else {
                self.now.iter_mut().zip(&self.step).for_each(|(now, step)| *now += step);
            }
        }
        &self.now
    }
}

/// The share a one-pole low-pass at `hz` takes over per frame.
pub(super) fn one_pole(hz: f32, rate: f32) -> f32 {
    1.0 - (-std::f32::consts::TAU * hz / rate).exp()
}

/// The share of the way a level moves per frame to be there (but for 1/e) after `seconds`.
pub(super) fn per_frame(seconds: f32, rate: f32) -> f32 {
    1.0 - (-1.0 / (seconds * rate).max(1.0)).exp()
}

/// Zero in place of a value far below hearing: a decaying memory would otherwise reach numbers so small that the
/// processor becomes many times slower.
#[inline]
pub(super) fn flushed(value: f32) -> f32 {
    if value.abs() < 1e-15 { 0.0 } else { value }
}

pub(super) trait Sample: Copy {
    const ZERO: Self;
    fn flushed(self) -> Self;
    fn at(self, level: f32) -> Self;
}

impl Sample for f32 {
    const ZERO: Self = 0.0;
    fn flushed(self) -> Self {
        flushed(self)
    }
    fn at(self, level: f32) -> Self {
        self * level
    }
}

impl Sample for Frame {
    const ZERO: Self = [0.0; 2];
    fn flushed(self) -> Self {
        self.map(flushed)
    }
    fn at(self, level: f32) -> Self {
        self.map(|sample| sample * level)
    }
}

/// The last frames of a signal.
pub(super) struct Line<S> {
    frames: Box<[S]>,
    at: usize,
    /// How many were written since it was cleared; those before count as silence, so clearing costs nothing.
    filled: usize,
    /// How many were written since what it held was lowered (at most its length, which they are if it never was), and to
    /// what level: it is brought there where it is read, as doing it to all at once would take the audio thread too long.
    fresh: usize,
    level: f32,
}

impl<S: Sample> Line<S> {
    /// For delays of up to `frames` frames.
    pub(super) fn new(frames: usize) -> Self {
        let memory = filled(S::ZERO, frames.max(1));
        Self { fresh: memory.len(), frames: memory.into(), at: 0, filled: 0, level: 1.0 }
    }

    /// Without any memory, which allocates nothing.
    pub(super) fn none() -> Self {
        Self { frames: Box::default(), at: 0, filled: 0, fresh: 0, level: 1.0 }
    }

    /// How many frames it holds.
    pub(super) fn filled(&self) -> usize {
        self.filled
    }

    pub(super) fn len(&self) -> usize {
        self.frames.len()
    }

    pub(super) fn clear(&mut self) {
        (self.filled, self.fresh, self.level) = (0, self.frames.len(), 1.0);
    }

    /// Lowers all it holds to `level` of that. (Where a part of it was lowered before and is still there, what came
    /// behind that is lowered with it; as long as the lines are, that part is gone by then.)
    pub(super) fn lower(&mut self, level: f32) {
        self.level = if self.fresh >= self.filled { level } else { self.level * level };
        self.fresh = 0;
    }

    /// It is full, so what was written before may be lost.
    pub(super) fn has_forgotten(&self) -> bool {
        self.filled == self.frames.len()
    }

    /// What was written `back` frames ago, 1 being the last one.
    #[inline]
    pub(super) fn read(&self, back: usize) -> S {
        if back == 0 || back > self.filled {
            return S::ZERO;
        }
        let at = if self.at >= back { self.at - back } else { self.at + self.frames.len() - back };
        let sample = self.frames.get(at).copied().unwrap_or(S::ZERO);
        if back > self.fresh { sample.at(self.level) } else { sample }
    }

    /// Fills `out` with what was written from `back` frames ago on: as [`Line::read`] with one less for each.
    #[inline]
    pub(super) fn read_on(&self, back: usize, out: &mut [S]) {
        let length = self.frames.len();
        if back > self.filled || back < out.len() {
            for (i, sample) in out.iter_mut().enumerate() {
                *sample = self.read(back.saturating_sub(i));
            }
            return;
        }
        let from = if self.at >= back { self.at - back } else { self.at + length - back };
        let first = out.len().min(length - from);
        let (one, other) = out.split_at_mut(first);
        one.copy_from_slice(&self.frames[from..from + first]);
        other.copy_from_slice(&self.frames[..other.len()]);
        let lowered = back.saturating_sub(self.fresh).min(out.len());
        out[..lowered].iter_mut().for_each(|sample| *sample = sample.at(self.level));
    }

    /// [`Line::write`] for each of `samples`.
    #[inline]
    pub(super) fn write_on(&mut self, samples: &[S]) {
        for part in samples.chunks(self.frames.len().max(1)) {
            let first = part.len().min(self.frames.len() - self.at);
            let (one, other) = part.split_at(first);
            let flush = |to: &mut [S], from: &[S]| {
                to.iter_mut().zip(from).for_each(|(to, sample)| *to = sample.flushed());
            };
            flush(&mut self.frames[self.at..], one);
            flush(&mut self.frames, other);
            self.at = (self.at + part.len()) % self.frames.len().max(1);
            self.filled = (self.filled + part.len()).min(self.frames.len());
            self.fresh = (self.fresh + part.len()).min(self.frames.len());
        }
    }

    #[inline]
    pub(super) fn write(&mut self, sample: S) {
        if let Some(slot) = self.frames.get_mut(self.at) {
            *slot = sample.flushed();
        }
        self.at = if self.at + 1 >= self.frames.len() { 0 } else { self.at + 1 };
        self.filled = (self.filled + 1).min(self.frames.len());
        self.fresh = (self.fresh + 1).min(self.frames.len());
    }
}

/// A line that is only read any more, `back` frames from where it was left; its oldest frames come up from silence. They
/// are brought there where they are read: rewriting them, which lie where nothing was read or written for long, would
/// take the audio thread too long when many delays change at once.
pub(super) struct OldLine {
    pub(super) line: Line<Frame>,
    /// Frames in which it comes up.
    rise: usize,
}

impl OldLine {
    /// Without any memory, which allocates nothing.
    pub(super) fn none() -> Self {
        Self { line: Line::none(), rise: 0 }
    }

    /// `line` as it is, whose oldest `rise` frames come up from silence.
    pub(super) fn of(line: Line<Frame>, rise: usize) -> Self {
        Self { line, rise }
    }

    pub(super) fn read(&self, back: usize) -> Frame {
        let sample = self.line.read(back);
        let from_oldest = self.line.filled.saturating_sub(back);
        if from_oldest < self.rise { sample.at(from_oldest as f32 / self.rise as f32) } else { sample }
    }
}

/// A place to read a line at. It moves by blending over to the new place, and goes on to the newest one asked for once
/// that is done.
pub(super) struct Tap {
    now: usize,
    next: usize,
    wanted: usize,
    /// Frames of the blend, and how many are left.
    blend: u32,
    left: u32,
}

impl Tap {
    pub(super) fn new(blend: u32) -> Self {
        Self { now: 1, next: 1, wanted: 1, blend: blend.max(1), left: 0 }
    }

    /// Moves to `back` frames ago (at least 1), at once unless `glide`.
    pub(super) fn aim(&mut self, back: usize, glide: bool) {
        self.wanted = back.max(1);
        if !glide {
            (self.now, self.next, self.left) = (self.wanted, self.wanted, 0);
        }
    }

    /// Is where it is wanted: there is nothing to blend.
    pub(super) fn arrive(&mut self) {
        self.aim(self.wanted, false);
    }

    /// `frame` gives what was written so many frames ago.
    #[inline]
    pub(super) fn read(&mut self, frame: impl Fn(usize) -> Frame) -> Frame {
        if self.left == 0 && self.wanted != self.now {
            (self.next, self.left) = (self.wanted, self.blend);
        }
        let now = frame(self.now);
        if self.left == 0 {
            return now;
        }
        let next = frame(self.next);
        let share = 1.0 - self.left as f32 / self.blend as f32;
        self.left -= 1;
        if self.left == 0 {
            self.now = self.next;
        }
        [now[0] + (next[0] - now[0]) * share, now[1] + (next[1] - now[1]) * share]
    }

    /// The furthest back it reads, now or soon.
    pub(super) fn furthest(&self) -> usize {
        self.now.max(self.next).max(self.wanted)
    }
}
