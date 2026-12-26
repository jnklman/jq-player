//! The delay: echoes that come back at the same distance, each a little quieter and duller. Only
//! they come out of it.

use crate::bus::Frame;

use super::fill::Onset;
use super::line::{Glide, Line, OldLine, Tap, flushed, one_pole};
use super::settings::{HIGHEST_HZ, Values};

/// Blend over to a new time, in seconds.
const BLEND: f32 = 0.05;

/// The way up from silence at the start of what a memory still holds, in seconds.
const FADE: f32 = 0.005;

/// Most memories a delay had before its last one: there are four sizes (see [`super::EffectSettings::memory`]).
const OLDER: usize = 3;

pub(super) struct Delay {
    line: Line<Frame>,
    /// The memories it had before, the last one first. They hold what was heard before `line` took over, and are only
    /// read: a copy into it would take the audio thread too long.
    older: [OldLine; OLDER],
    tap: Tap,
    dull: Frame,
    feedback: Glide,
    /// The share of an echo that its high cut takes over per frame; 1: all, it is off.
    treble: Glide,
    /// 0: each side by itself; 1: the echoes go from side to side.
    cross: Glide,
    /// Level of what goes into the line.
    intake: Glide,
    rate: f32,
}

/// What was written `back` frames ago, also into a memory before the one in use.
#[inline]
fn heard(line: &Line<Frame>, older: &[OldLine], back: usize) -> Frame {
    if back <= line.filled() { line.read(back) } else { heard_before(older, back - line.filled()) }
}

#[cold]
fn heard_before(older: &[OldLine], mut back: usize) -> Frame {
    for old in older {
        if back <= old.line.filled() {
            return old.read(back);
        }
        back -= old.line.filled();
    }
    [0.0; 2]
}

impl Delay {
    /// With `memory` seconds.
    pub(super) fn new(rate: f32, memory: f32) -> Self {
        Self {
            line: Line::new((memory * rate).ceil() as usize + 1),
            older: std::array::from_fn(|_| OldLine::none()),
            tap: Tap::new((BLEND * rate) as u32),
            dull: [0.0; 2],
            feedback: Glide::default(),
            treble: Glide::default(),
            cross: Glide::default(),
            intake: Glide::at(1.0),
            rate,
        }
    }

    pub(super) fn aim(&mut self, values: &Values, frames: u32) {
        let [time, feedback, _, cross, _, high_cut, ..] = *values;
        let back = ((time * self.rate).round() as usize).min(self.line.len());
        self.tap.aim(back, frames > 0);
        self.feedback.aim(feedback, frames);
        let off = high_cut >= HIGHEST_HZ.log2();
        self.treble.aim(if off { 1.0 } else { one_pole(high_cut.exp2(), self.rate) }, frames);
        self.cross.aim(cross, frames);
    }

    pub(super) fn run(&mut self, frames: &mut [Frame]) {
        for frame in frames {
            let echo = self.tap.read(|back| heard(&self.line, &self.older, back));
            let (feedback, treble, cross) = (self.feedback.next(), self.treble.next(), self.cross.next());
            for (dull, echo) in self.dull.iter_mut().zip(echo) {
                *dull = flushed(*dull + treble * (echo - *dull));
            }
            let intake = self.intake.next();
            let ([l, r], [dl, dr]) = (frame.map(|sample| sample * intake), self.dull);
            // From side to side both begin on the left.
            let (into_left, into_right) = (l + ((l + r) * 0.5 - l) * cross, r * (1.0 - cross));
            self.line.write([
                into_left + feedback * (dl + (dr - dl) * cross),
                into_right + feedback * (dr + (dl - dr) * cross),
            ]);
            *frame = echo;
        }
    }

    /// How its echoes set in, if it begins with a time of up to `time` seconds.
    pub(super) fn onset(&self, time: f32, ping_pong: bool) -> Onset {
        let first = self.tap.furthest().max((time * self.rate) as usize) as u32;
        // (The first one of the right side is the second.)
        Onset { first: if ping_pong { first * 2 } else { first }, keep: 0.0 }
    }

    /// Takes in what it hears from now on from silence up, over `frames`: what begins in the middle of a sound would
    /// otherwise click each time it comes back.
    pub(super) fn begin(&mut self, frames: u32) {
        self.intake = Glide::at(0.0);
        self.intake.aim(1.0, frames);
    }

    /// Goes on with the memory of `other`, which is larger and still empty, and what it holds itself. `other` gets what
    /// is no longer needed, to be freed with it.
    pub(super) fn grow(&mut self, other: &mut Self) {
        // (Not to happen: it stays as it is.)
        if other.line.len() < self.line.len() {
            return;
        }
        let mut rise = 0;
        if self.line.has_forgotten() {
            // What comes before it is gone: it is reached from silence up, and what the others hold is no longer next
            // to it.
            rise = (FADE * self.rate) as usize;
            self.older.iter_mut().for_each(|old| old.line.clear());
        }
        other.line.clear();
        std::mem::swap(&mut self.line, &mut other.line);
        let left = std::mem::replace(&mut other.line, Line::none());
        self.older.rotate_right(1);
        other.line = std::mem::replace(&mut self.older[0], OldLine::of(left, rise)).line;
    }

    pub(super) fn clear(&mut self) {
        self.line.clear();
        self.older.iter_mut().for_each(|old| old.line.clear());
        self.dull = [0.0; 2];
        self.tap.arrive();
    }

    /// Lowers the echoes still to come to `level` of what they are.
    pub(super) fn lower(&mut self, level: f32) {
        self.line.lower(level);
        self.older.iter_mut().for_each(|old| old.line.lower(level));
        self.dull = self.dull.map(|held| held * level);
    }

    pub(super) fn memory(&self) -> u32 {
        self.tap.furthest() as u32 + 1
    }
}
