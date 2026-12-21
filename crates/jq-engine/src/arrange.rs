//! An arrangement of a file: its parts played in another order, repeated,
//! with silence between them and each at a level of its own, without
//! touching the file. To everything above it (voices, loops, marks, seeks,
//! varispeed, the stretcher) it is just another buffer whose frames are
//! *cue* frames; only [`Arrangement::frame`] maps them to the file.
//!
//! The table is built once on the control thread from resolved values
//! ([`Piece`]: frames and linear gains) and never changed. Its constructor
//! is the one place that decides how two pieces join ([`join`]) and clamps
//! the fades into them; reading a frame is then a binary search and at
//! most two reads of the file, safe for the audio thread.

use std::sync::Arc;

use crate::AudioBuffer;
use crate::stream::{Leg, Route};

/// Below this gain a level fade treats a piece as silent (−120 dB), so the
/// fade stays even in dB instead of running from minus infinity.
const FLOOR_GAIN: f32 = 1e-6;

/// How far ahead [`Arrangement::is_ready_at`] looks for the next join, so a
/// voice starting just before one waits for both sides of it.
const READY_AHEAD: usize = 4096;

/// One pass of a part of the file (or of silence), as the control thread
/// resolved it: frames at the engine's rate and a linear gain.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Piece {
    /// The first frame in the file; `None` is silence.
    pub from: Option<usize>,
    /// Frames this piece lasts in the cue.
    pub len: usize,
    /// Linear gain of the piece.
    pub gain: f32,
    /// Frames of the fade into this piece that lie before the split (in the
    /// previous piece).
    pub before: u32,
    /// Frames of the fade into this piece that lie after the split.
    pub after: u32,
    /// An equal-power crossfade instead of a linear one (only for a [`Join::Jump`]).
    pub power: bool,
}

impl Piece {
    /// `len` frames of the file from `from`, at full level, without a fade.
    pub fn file(from: usize, len: usize) -> Self {
        Self { from: Some(from), len, gain: 1.0, before: 0, after: 0, power: false }
    }

    /// `len` frames of silence, without a fade.
    pub fn silence(len: usize) -> Self {
        Self { from: None, len, gain: 1.0, before: 0, after: 0, power: false }
    }

    /// The same piece with a fade of `before` + `after` frames into it.
    pub fn with_fade(self, before: u32, after: u32) -> Self {
        Self { before, after, ..self }
    }

    /// The same piece at `gain`.
    pub fn with_gain(self, gain: f32) -> Self {
        Self { gain, ..self }
    }
}

/// How a piece follows the one before it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Join {
    /// The file goes on where the previous piece ended (or silence follows
    /// silence) at the same level: nothing is heard, so there is no fade.
    Same,
    /// The file goes on where the previous piece ended at another level: a
    /// level fade, even in dB.
    Level,
    /// Anything else (another place of the file, or silence on one side):
    /// a crossfade, the outgoing piece reading on past its end and the
    /// incoming one reading from before its start, each at its own level.
    Jump,
}

/// How `next` follows `prev`.
pub fn join(prev: &Piece, next: &Piece) -> Join {
    let continuous = match (prev.from, next.from) {
        (Some(p), Some(n)) => p.checked_add(prev.len) == Some(n),
        (None, None) => true,
        _ => false,
    };
    if !continuous {
        Join::Jump
    } else if prev.from.is_none() || prev.gain == next.gain {
        Join::Same
    } else {
        Join::Level
    }
}

/// What happens in the fade window of a piece.
#[derive(Clone, Copy, Debug)]
enum Fade {
    None,
    /// From the previous piece's gain to this one's, as natural logarithms.
    Level {
        from: f32,
        to: f32,
    },
    Cross {
        power: bool,
    },
}

/// A piece placed in the cue, with its fade clamped.
#[derive(Clone, Copy, Debug)]
struct Slot {
    /// First cue frame.
    at: usize,
    piece: Piece,
    fade: Fade,
}

impl Slot {
    /// The frame `offset` frames from this piece's start, which may lie
    /// before or past it in the file (a crossfade reads on); silence
    /// outside the file. Never panics, whatever the source.
    #[inline]
    fn read(&self, source: &AudioBuffer, offset: isize) -> (f32, f32) {
        let Some(from) = self.piece.from else { return (0.0, 0.0) };
        match from.checked_add_signed(offset) {
            Some(f) if f < source.frames() => {
                let (l, r) = source.frame(f);
                (l * self.piece.gain, r * self.piece.gain)
            }
            _ => (0.0, 0.0),
        }
    }

    /// Where `offset` lies in the file, if it does.
    fn file_frame(&self, source: &AudioBuffer, offset: isize) -> Option<usize> {
        self.piece.from?.checked_add_signed(offset).filter(|&f| f < source.frames())
    }

    /// The first cue frame of the fade into this piece.
    fn window_start(&self) -> usize {
        self.at - self.piece.before as usize
    }
}

/// The legs of the file pieces among `slots`: each from where the fade
/// into it begins reading (before its start) to where the fade out of it
/// ends (past its end).
fn route(slots: &[Slot]) -> Route {
    let legs = slots.iter().enumerate().filter_map(|(i, slot)| {
        let from = slot.piece.from?;
        let before = slot.piece.before as usize;
        let after = slots.get(i + 1).map_or(0, |next| next.piece.after as usize);
        Some(Leg {
            at: slot.at - before,
            end: slot.at.saturating_add(slot.piece.len).saturating_add(after),
            file: from.saturating_sub(before),
        })
    });
    Route::new(legs)
}

/// A file played as a sequence of [`Piece`]s; the data of an arranged
/// [`AudioBuffer`].
pub struct Arrangement {
    source: Arc<AudioBuffer>,
    slots: Box<[Slot]>,
    frames: usize,
    route: Arc<Route>,
}

impl Arrangement {
    /// Lays `pieces` end to end over `source`, dropping empty ones, and
    /// clamps their fades (control thread; allocates):
    ///
    /// - the first piece has no fade, and a [`Join::Same`] none at all;
    /// - the part before the split is at most half the previous piece, the
    ///   part after at most half this one, so two fades never meet;
    /// - a crossfade never reads before the file's start (shrinks `before`)
    ///   or past its end (shrinks `after`); silence has no such limit;
    /// - a gain that is not finite or below zero is silence.
    pub fn new(source: Arc<AudioBuffer>, pieces: &[Piece]) -> Self {
        let file = source.frames();
        let mut slots: Vec<Slot> = Vec::with_capacity(pieces.len());
        let mut at = 0usize;
        for p in pieces.iter().filter(|p| p.len > 0) {
            let mut piece = *p;
            if !(piece.gain.is_finite() && piece.gain >= 0.0) {
                piece.gain = 0.0;
            }
            let fade = match slots.last().map(|prev| (prev.piece, join(&prev.piece, &piece))) {
                None | Some((_, Join::Same)) => {
                    (piece.before, piece.after) = (0, 0);
                    Fade::None
                }
                Some((prev, kind)) => {
                    let mut before = (piece.before as usize).min(prev.len / 2);
                    let mut after = (piece.after as usize).min(piece.len / 2);
                    if kind == Join::Jump {
                        if let Some(from) = piece.from {
                            before = before.min(from);
                        }
                        if let Some(from) = prev.from {
                            after = after.min(file.saturating_sub(from.saturating_add(prev.len)));
                        }
                    }
                    (piece.before, piece.after) = (before as u32, after as u32);
                    match kind {
                        _ if before + after == 0 => Fade::None,
                        Join::Level => Fade::Level {
                            from: prev.gain.max(FLOOR_GAIN).ln(),
                            to: piece.gain.max(FLOOR_GAIN).ln(),
                        },
                        _ => Fade::Cross { power: piece.power },
                    }
                }
            };
            slots.push(Slot { at, piece, fade });
            at = at.saturating_add(piece.len);
        }
        let route = Arc::new(route(&slots));
        Self { source, slots: slots.into_boxed_slice(), frames: at, route }
    }

    /// Where in the file each cue frame reads, for a stream's reader to load
    /// ahead along (see [`crate::stream::StreamData::set_route`]).
    pub fn route(&self) -> &Arc<Route> {
        &self.route
    }

    /// The file this arrangement plays.
    pub fn source(&self) -> &Arc<AudioBuffer> {
        &self.source
    }

    /// Cue frames in all.
    pub fn frames(&self) -> usize {
        self.frames
    }

    /// The pieces as played: each with its first cue frame and its clamped
    /// fade (empty pieces left out).
    pub fn pieces(&self) -> impl ExactSizeIterator<Item = (usize, Piece)> + '_ {
        self.slots.iter().map(|s| (s.at, s.piece))
    }

    /// The index of the piece that cue frame `n` lies in.
    #[inline]
    fn index(&self, n: usize) -> Option<usize> {
        if n >= self.frames {
            return None;
        }
        Some(self.slots.partition_point(|s| s.at <= n) - 1)
    }

    /// The fade window that cue frame `n` (in piece `i`) lies in: the index
    /// of the piece it fades into.
    #[inline]
    fn window(&self, i: usize, n: usize) -> Option<usize> {
        let slot = &self.slots[i];
        if i > 0 && n - slot.at < slot.piece.after as usize {
            return Some(i);
        }
        let next = self.slots.get(i + 1)?;
        (n >= next.window_start()).then_some(i + 1)
    }

    /// The (left, right) pair of cue frame `n`; silence out of range. Audio
    /// thread: no allocation, no locks, at most two reads of the file.
    #[inline]
    pub fn frame(&self, n: usize) -> (f32, f32) {
        let Some(i) = self.index(n) else { return (0.0, 0.0) };
        let slot = &self.slots[i];
        let Some(j) = self.window(i, n) else { return slot.read(&self.source, (n - slot.at) as isize) };
        let (prev, next) = (&self.slots[j - 1], &self.slots[j]);
        let width = next.piece.before + next.piece.after;
        let t = (n - next.window_start()) as f32 / width as f32;
        match next.fade {
            Fade::None => slot.read(&self.source, (n - slot.at) as isize),
            Fade::Level { from, to } => {
                // Continuous: the file at its place, only the gain moves.
                let Some(file) = slot.file_frame(&self.source, (n - slot.at) as isize) else {
                    return (0.0, 0.0);
                };
                let (l, r) = self.source.frame(file);
                let gain = (from + (to - from) * t).exp();
                (l * gain, r * gain)
            }
            Fade::Cross { power } => {
                let (ol, or) = prev.read(&self.source, n as isize - prev.at as isize);
                let (il, ir) = next.read(&self.source, n as isize - next.at as isize);
                let (wo, wi) = if power {
                    let a = t * std::f32::consts::FRAC_PI_2;
                    (a.cos(), a.sin())
                } else {
                    (1.0 - t, t)
                };
                (ol * wo + il * wi, or * wo + ir * wi)
            }
        }
    }

    /// Where cue frame `n` lies in the file; `None` in silence or out of
    /// range. In a crossfade this is the piece `n` belongs to, not the
    /// other side.
    pub fn file_frame(&self, n: usize) -> Option<usize> {
        let slot = &self.slots[self.index(n)?];
        slot.file_frame(&self.source, (n - slot.at) as isize)
    }

    /// True if the source is ready at every file frame that cue frame `n`
    /// reads, and at both sides of a join that begins within a few frames.
    pub fn is_ready_at(&self, n: usize) -> bool {
        let Some(i) = self.index(n) else { return true };
        let ready = |slot: &Slot, offset: isize| {
            slot.file_frame(&self.source, offset).is_none_or(|f| self.source.is_ready_at(f))
        };
        let slot = &self.slots[i];
        if !ready(slot, (n - slot.at) as isize) {
            return false;
        }
        if let Some(j) = self.window(i, n) {
            let (prev, next) = (&self.slots[j - 1], &self.slots[j]);
            return ready(prev, n as isize - prev.at as isize) && ready(next, n as isize - next.at as isize);
        }
        match self.slots.get(i + 1) {
            Some(next) if next.window_start() < n.saturating_add(READY_AHEAD) => {
                ready(next, next.window_start() as isize - next.at as isize)
            }
            _ => true,
        }
    }
}
