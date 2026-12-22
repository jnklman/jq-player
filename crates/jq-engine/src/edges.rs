//! A voice's fade-in and end fade, heard as if they were part of the file: a level by the position read, whatever
//! led there (the start, a seek, a jump, a loop's crossfade, the stretcher). The fade-in counts from where it begins
//! in the file (the cue's start) on the first pass of a loop only, the end fade up to where playback ends on the last
//! pass only. Both take the voice's curve; a curve in dB keeps its floor where it is for the voice's level, so a fade
//! sounds as one of the envelope from that level would. Nothing here allocates.

use crate::ramp::{Curve, sane_floor};
use crate::voice::{VoiceParams, sane_gain, sane_rate};

/// The fade-in and end fade of a voice, in file frames.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Edges {
    /// File frame the fade-in begins at, and its length (0: none).
    fade_in_at: f64,
    fade_in: f64,
    /// Length of the end fade before the end (0: none).
    end_fade: f64,
    curve: Curve,
}

impl Edges {
    /// The fades of `p`: its lengths in output frames, at its rate, become file frames.
    pub fn new(p: &VoiceParams) -> Self {
        let rate = f64::from(sane_rate(p.rate));
        let curve = match p.fade_curve {
            // The floor stays where it is for the level the voice starts at: the shape of a fade of the envelope
            // from that level. A level at or below it fades evenly, as such a fade does.
            Curve::Decibel { floor, shape } => {
                let floor = sane_floor(floor) / sane_gain(p.gain).max(f32::MIN_POSITIVE);
                if floor < 1.0 { Curve::Decibel { floor, shape } } else { Curve::Linear }
            }
            curve => curve,
        };
        Self {
            fade_in_at: p.fade_in_at as f64,
            fade_in: f64::from(p.fade_in_frames) * rate,
            end_fade: f64::from(p.end_fade_frames) * rate,
            curve,
        }
    }

    /// Neither fade: every level is 1.
    #[inline]
    pub fn is_none(&self) -> bool {
        self.fade_in <= 0.0 && self.end_fade <= 0.0
    }

    /// Where the end fade begins for playback ending at `end`.
    #[inline]
    pub fn end_fade_from(&self, end: f64) -> f64 {
        end - self.end_fade
    }

    /// Whether `at` lies inside the end fade for playback ending at `end`.
    #[inline]
    pub fn in_end_fade(&self, at: f64, end: f64) -> bool {
        self.end_fade > 0.0 && at > self.end_fade_from(end) && at < end
    }

    /// The level (0…1) at file position `at`: the fade-in if it counts (`fade_in`), the end fade if it does
    /// (`end`: from where it begins to where playback ends). Before the fade-in begins it is silent, as the file
    /// is before the cue's start.
    #[inline]
    pub fn level(&self, at: f64, fade_in: bool, end: Option<(f64, f64)>) -> f32 {
        let mut level = 1.0;
        if fade_in && self.fade_in > 0.0 && at < self.fade_in_at + self.fade_in {
            let t = ((at - self.fade_in_at) / self.fade_in).max(0.0) as f32;
            level = self.curve.rising(t);
        }
        if let Some((from, end)) = end
            && at > from
            && end > from
        {
            let t = ((at - from) / (end - from)).min(1.0) as f32;
            level *= self.curve.falling(t);
        }
        level
    }
}

impl Curve {
    /// A fade from silence to full level along this curve, at `t` (0…1) of its way, as [`crate::Ramp`] goes.
    #[inline]
    fn rising(self, t: f32) -> f32 {
        match self {
            Curve::Linear => t,
            Curve::SCurve => crate::ramp::Shape::S.at(t, false),
            Curve::Decibel { floor, shape } => floor * (-floor.ln() * shape.at(t, true)).exp(),
        }
    }

    /// A fade from full level to silence along this curve, at `t` (0…1) of its way, as [`crate::Ramp`] goes.
    #[inline]
    fn falling(self, t: f32) -> f32 {
        match self {
            Curve::Linear => 1.0 - t,
            Curve::SCurve => 1.0 - crate::ramp::Shape::S.at(t, false),
            Curve::Decibel { floor, shape } => (floor.ln() * shape.at(t, false)).exp(),
        }
    }
}
