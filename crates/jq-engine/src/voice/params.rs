//! What a voice is started with ([`VoiceParams`]) and told while it plays: loops, their exits, and the ranges of values that
//! may come from anywhere.

use std::sync::Arc;

use super::triggers::{Trigger, TriggerCursor};
use crate::buffer::AudioBuffer;
use crate::bus::VoiceOut;
use crate::fx::EffectParams;
use crate::ramp::Curve;
use crate::timecode::VoiceTimecode;

/// Upper bound for levels and the live trim (+24 dB), so a bad value cannot
/// blast the PA.
pub(crate) const MAX_GAIN: f32 = 16.0;

/// Range of rates and pitch factors the engine plays (the show allows less).
pub(crate) const MIN_RATE: f32 = 0.25;
pub(crate) const MAX_RATE: f32 = 4.0;

/// A linear gain the mixer can use: NaN is silence, the rest is clamped.
pub fn sane_gain(gain: f32) -> f32 {
    if gain.is_nan() { 0.0 } else { gain.clamp(0.0, MAX_GAIN) }
}

/// A sample the stretcher and the busses can take: a stretcher keeps what it
/// was fed in its state, so a NaN or an overflow (a bad float file) would
/// silence it for good, and in a bus it would spread to the other voices. Far
/// above any real level. What is far below any (−400 dB) is silence: numbers too
/// small for a float's full precision make the effects many times dearer.
#[inline]
pub(crate) fn sane_sample(s: f32) -> f32 {
    // (No for NaN as well.)
    if s.abs() > 1e-20 { s.clamp(-1000.0, 1000.0) } else { 0.0 }
}

/// A balance the mixer can use: NaN is the middle, the rest is clamped.
pub fn sane_pan(pan: f32) -> f32 {
    if pan.is_nan() { 0.0 } else { pan.clamp(-1.0, 1.0) }
}

/// A rate or pitch factor the engine can play: NaN and infinity are 1.
pub fn sane_rate(rate: f32) -> f32 {
    if rate.is_finite() { rate.clamp(MIN_RATE, MAX_RATE) } else { 1.0 }
}

/// The curve for a balance or a rate, which is no level: its shape in even steps of the value.
pub fn plain_curve(curve: Curve) -> Curve {
    Curve::amplitude(curve.shape)
}

/// Handle of one playing instance of a buffer. Allocated by the controller.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct VoiceId(pub u64);

/// A region that playback jumps back through, sample-exactly. Frames are
/// buffer positions; `end` is exclusive. A voice can have several (vamp 1,
/// vamp 2, …), which are left one after the other.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LoopRegion {
    pub start: usize,
    pub end: usize,
    /// How often playback jumps back to `start`; `None` loops until the loop
    /// is exited via [`LoopExit`] (vamp).
    pub repeats: Option<u32>,
    /// File frames between two passes. Positive: silence after a pass before
    /// the next one starts. Negative: the next pass starts this long before
    /// the current one ends, and both play over each other; at most two
    /// passes overlap, so the overlap is limited (see [`LoopRegion::overlap`]).
    pub delay: i64,
}

impl LoopRegion {
    /// Silence after each pass, in file frames.
    pub fn gap(&self) -> usize {
        usize::try_from(self.delay).unwrap_or(0)
    }

    /// How long a pass plays on under the next one, in file frames: the
    /// negative delay, at most what lets only two passes overlap at a time
    /// (the old pass plays on for the crossfade after the loop end, too).
    pub fn overlap(&self, crossfade_frames: u32) -> usize {
        if self.delay >= 0 {
            return 0;
        }
        let room = (self.end - self.start).saturating_sub(crossfade_frames as usize) / 2;
        usize::try_from(self.delay.unsigned_abs()).unwrap_or(usize::MAX).min(room)
    }

    /// File frames each jump back adds to playback: the gap, or minus the overlap.
    pub fn shift(&self, crossfade_frames: u32) -> i64 {
        match self.gap() {
            0 => -(self.overlap(crossfade_frames) as i64),
            gap => gap as i64,
        }
    }
}

/// Where playback is within the loops of a voice.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LoopPass {
    /// Index of the loop in [`VoiceParams::loops`].
    pub index: usize,
    /// Pass through it, from 1.
    pub pass: u32,
}

/// How a loop is left (exit loop). It applies to the first loop that is not
/// released yet; a second exit releases the next one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoopExit {
    /// Finish the current pass, then play on past the loop end.
    AtLoopEnd,
    /// At the next mark inside the loop, jump to the loop end (crossfading);
    /// without a mark ahead, like [`LoopExit::AtLoopEnd`].
    AtNextMark { crossfade_frames: u32 },
    /// Jump from the current position to the loop end right away, crossfading
    /// (heard later through a stretcher, see [`crate::Controller::exit_loop`]).
    Immediate { crossfade_frames: u32 },
}

/// Everything needed to start a voice.
#[derive(Clone, Debug)]
pub struct VoiceParams {
    pub buffer: Arc<AudioBuffer>,
    /// First frame to play.
    pub start: usize,
    /// Frame where playback ends (exclusive); `None` = end of buffer.
    pub end: Option<usize>,
    /// Sorted, non-overlapping loop regions.
    pub loops: Arc<[LoopRegion]>,
    /// Sorted frames where [`LoopExit::AtNextMark`] may leave a loop (e.g.
    /// bar starts).
    pub marks: Arc<[usize]>,
    /// Sorted places, each of which is told shortly before it is heard ([`crate::Event::TriggerAhead`]), apart from the
    /// marks and heard nowhere. Those before `start` are not.
    pub triggers: Vec<Trigger>,
    /// The voice goes on where another one has got to with the same triggers: what that has told is not told again. `None`
    /// = from `start` on.
    pub triggers_from: Option<TriggerCursor>,
    /// It stays silent until this frame of the engine's output (as [`crate::Event::Position`] counts them) and begins
    /// exactly there; `None`, or a frame that has gone by, is at once. What waits for data or the stretcher does so
    /// meanwhile, and only begins later if that takes longer. Until then a stop, or a fade to one, ends it unheard, a seek
    /// moves the place it begins at, and moves of its values begin with it, as in a voice that waits for its data. A pause
    /// does not put the frame off: resumed in time it still begins there at full level, resumed later at once.
    pub begin_at: Option<u64>,
    /// Linear gain (the envelope's level; the fades below come on top).
    pub gain: f32,
    /// The live level correction it starts with (linear), moved by
    /// [`crate::Controller::set_trim`].
    pub trim: f32,
    /// Its own duck from its first frame on (linear), moved by
    /// [`crate::Controller::set_duck`].
    pub duck: f32,
    /// Fade-in in output frames at `rate`, from file frame `fade_in_at` (the
    /// cue's start) on: heard as part of the file (see [`crate::Edges`]), so
    /// a start or seek inside it is heard at its level there. A loop shorter
    /// than it does not hold it up: it goes on through the passes.
    pub fade_in_frames: u32,
    pub fade_in_at: usize,
    /// How much further the fade-in is than the file says from the start on, in file frames: what loops have played
    /// again already (less than 0 where one was left by a jump ahead).
    pub fade_in_ahead: i64,
    pub fade_in_curve: Curve,
    pub end_fade_curve: Curve,
    /// Crossfade length at loop jumps, to avoid clicks at marks that are not
    /// on a zero crossing. 0 = hard jump.
    pub loop_crossfade_frames: u32,
    /// Fade to silence over this many output frames (at `rate`) before
    /// `end`, on the last pass of a loop, heard as part of the file as the
    /// fade-in is. 0 = off.
    pub end_fade_frames: u32,
    /// The end fade began part-way, at this file frame (a loop released
    /// inside it): it runs from full level there to `end`. A voice that takes
    /// over another's place carries it on.
    pub end_fade_from: Option<usize>,
    /// Short linear blend to silence over this many (output) frames before
    /// `end`, on the last pass, on top of envelope, trim and duck: an end in
    /// the middle of the audio does not click. 0 = hard end.
    pub end_blend_frames: u32,
    /// Balance, -1 (left) … +1 (right).
    pub pan: f32,
    /// The busses this voice goes to, or a stereo pair of the device.
    pub out: VoiceOut,
    /// Sends [`crate::Event::NearEnd`] once this many output frames or fewer
    /// are left on the last pass (no loop ahead that still repeats), at the
    /// rate of the moment.
    pub notify_before_end: Option<usize>,
    /// A streamed buffer whose chunk at `start` is not loaded yet: wait up to
    /// this many frames for it, standing still, instead of playing silence;
    /// [`crate::Event::Started`] comes once playback really starts. A jump to a
    /// place that is not loaded waits as long: what was heard before plays on,
    /// and crossfades to the new place as far as that has got by then. 0 = no
    /// waiting.
    pub wait_frames: usize,
    /// File frames played per output frame (1 = original speed).
    pub rate: f32,
    /// Frequency factor of what is heard (1 = original pitch). Equal to
    /// `rate`, the voice is read faster or slower (varispeed); otherwise a
    /// stretcher keeps the pitch apart from the rate.
    pub pitch: f32,
    /// Starts paused at `start`, silent from the first frame (no pause
    /// blend), until [`crate::Controller::resume`].
    pub paused: bool,
    /// The pass, from 1, that `start` lies in when it lies in a loop (a voice
    /// that takes over where another one would be); its `repeats` are the
    /// jumps back still to come.
    pub pass: u32,
    /// It begins in the silence after that pass (see [`LoopRegion::delay`]), so many file frames before the next one; the
    /// loop is the one `start` lies in, wherever in it. 0 = at `start`.
    pub gap: usize,
    /// How far the time that runs on through loops is ahead of the place in the file from the start on, in file frames: what
    /// they have repeated so far, with the silence between passes (also what is over of the one it begins in). Only its
    /// timecode goes by it.
    pub repeated: i64,
    /// The timecode it sends while it plays, if it is the one whose turn it is (see [`VoiceTimecode::order`]).
    pub timecode: Option<VoiceTimecode>,
    /// The duck slots that listen to it, a bit for each, and those that lower
    /// it, from its first frame on (see [`crate::Controller::set_duck_links`]).
    pub feeds: u64,
    pub obeys: u64,
    /// Its effects, in order, from its first frame on: behind rate and pitch and
    /// the file's fades and end blend, before everything else that makes its
    /// level (see [`crate::Controller::set_effects`]).
    pub effects: Vec<EffectParams>,
}

impl VoiceParams {
    pub fn new(buffer: Arc<AudioBuffer>) -> Self {
        Self {
            buffer,
            start: 0,
            end: None,
            loops: Arc::from([]),
            marks: Arc::from([]),
            triggers: Vec::new(),
            triggers_from: None,
            begin_at: None,
            gain: 1.0,
            trim: 1.0,
            duck: 1.0,
            fade_in_frames: 0,
            fade_in_at: 0,
            fade_in_ahead: 0,
            fade_in_curve: Curve::LINEAR,
            end_fade_curve: Curve::LINEAR,
            loop_crossfade_frames: 0,
            end_fade_frames: 0,
            end_fade_from: None,
            end_blend_frames: 0,
            pan: 0.0,
            out: VoiceOut::Direct(0),
            notify_before_end: None,
            wait_frames: 0,
            rate: 1.0,
            pitch: 1.0,
            paused: false,
            pass: 1,
            gap: 0,
            repeated: 0,
            timecode: None,
            feeds: 0,
            obeys: 0,
            effects: Vec::new(),
        }
    }

    /// Without what has no meaning for a live input (see
    /// [`AudioBuffer::live`]). On the control thread, as it frees the loops.
    pub(crate) fn plain_if_live(mut self) -> Self {
        if self.buffer.live_slot().is_some() {
            (self.loops, self.marks) = (Arc::from([]), Arc::from([]));
            self.triggers = Vec::new();
            (self.rate, self.pitch, self.wait_frames) = (1.0, 1.0, 0);
        }
        self
    }

    pub fn end_frame(&self) -> usize {
        self.end.unwrap_or(self.buffer.frames()).min(self.buffer.frames())
    }
}
