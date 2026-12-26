//! A voice's fade-in and end fade, heard as if they were part of the file: a level by the position read, whatever
//! led there (the start, a seek, a jump, a loop's crossfade, the stretcher). The fade-in counts from where it begins
//! in the file (the cue's start) and goes on through the passes of a loop, the end fade up to where playback ends on the
//! last pass only. Both take the voice's curve; a curve in dB keeps its floor where it is for the voice's level, so a fade
//! sounds as one of the envelope from that level would. Nothing here allocates.

use crate::ramp::{Curve, Domain, Way, sane_floor};
use crate::voice::{VoiceParams, sane_gain, sane_rate};

/// The fade-in and end fade of a voice, in file frames.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Edges {
    /// File frame the fade-in begins at, and its length (0: none).
    fade_in_at: f64,
    fade_in: f64,
    /// Length of the end fade before the end (0: none).
    end_fade: f64,
    rise: Fade,
    fall: Fade,
}

/// One of the fades: its way between silence and `top`, which counts as 1.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Fade {
    way: Way,
    top: f32,
}

impl Fade {
    #[inline]
    fn at(&self, t: f32) -> f32 {
        self.way.at(t) / self.top
    }
}

impl Edges {
    /// The fades of `p`: its lengths in output frames, at its rate, become file frames.
    pub fn new(p: &VoiceParams) -> Self {
        let rate = f64::from(sane_rate(p.rate));
        // A floor and a fader stay where they are for the level the voice starts at: the shape of a fade of the
        // envelope from that level. A level at or below the floor fades evenly, as such a fade does.
        let gain = sane_gain(p.gain);
        let fade = |curve: Curve, rising: bool| {
            let (top, curve) = match curve.domain {
                Domain::Amplitude => (1.0, curve),
                Domain::Decibel { floor } | Domain::Fader { floor } if gain <= sane_floor(floor) => {
                    (1.0, Curve::LINEAR)
                }
                // In dB the way from the level is that from full level with the floor moved.
                Domain::Decibel { floor } => {
                    let floor = sane_floor(floor) / gain;
                    (1.0, Curve { domain: Domain::Decibel { floor }, ..curve })
                }
                Domain::Fader { .. } => (gain, curve),
            };
            let (from, to) = if rising { (0.0, top) } else { (top, 0.0) };
            Fade { way: Way::new(from, to, curve), top }
        };
        Self {
            fade_in_at: p.fade_in_at as f64,
            fade_in: f64::from(p.fade_in_frames) * rate,
            end_fade: f64::from(p.end_fade_frames) * rate,
            rise: fade(p.fade_in_curve, true),
            fall: fade(p.end_fade_curve, false),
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

    /// The level (0…1) at file position `at`: the fade-in, which is `ahead` file frames further than there by the loops
    /// played (see [`VoiceParams::fade_in_ahead`]), and the end fade if it counts (`end`: from where it begins to where
    /// playback ends). Before the fade-in begins it is silent, as the file
    /// is before the cue's start.
    #[inline]
    pub fn level(&self, at: f64, ahead: f64, end: Option<(f64, f64)>) -> f32 {
        let mut level = 1.0;
        let into = at + ahead - self.fade_in_at;
        if self.fade_in > 0.0 && into < self.fade_in {
            let t = (into / self.fade_in).max(0.0) as f32;
            level = self.rise.at(t);
        }
        if let Some((from, end)) = end
            && at > from
            && end > from
        {
            let t = ((at - from) / (end - from)).min(1.0) as f32;
            level *= self.fall.at(t);
        }
        level
    }
}
