//! Effects: chains of up to [`MAX_EFFECTS`] on a voice (before its level) and on a bus (before its fader). None of them
//! delays the signal.
//!
//! The control thread makes each chain with all its memory and frees it again; the audio thread only takes it over.
//! What is changed while it sounds blends: values glide, an effect comes and goes against the signal without it, and
//! one whose echoes come later leaves no hole ([`fill`]). No tail lasts longer than [`LONGEST_TAIL`].

mod chain;
mod delay;
mod detector;
mod dynamics;
mod eq;
mod fill;
mod gate;
mod grit;
mod keys;
mod line;
mod lofi;
mod longest;
mod reverb;
mod settings;
mod stereo;
mod tap;
mod unit;

#[cfg(test)]
mod tests;

use crate::voice::VoiceId;

pub(crate) use chain::Chain;
pub(crate) use keys::{KeyAt, Keys};
pub use longest::LONGEST_TAIL;
pub use settings::{
    Band, BandShape, DetectorSettings, EffectId, EffectKind, EffectParams, EffectPart, EffectParts,
    EffectSettings, FULL_BIT_DEPTH, FULL_SAMPLE_RATE, GATE_HYSTERESIS_DB, GATE_SILENCE_DB, GateMode, Key,
    MAX_BANDS, MAX_EFFECTS, MAX_ORDER, StereoChoices, StereoSource,
};
pub(crate) use settings::{EffectChange, HIGHEST_HZ, LOWEST_HZ, NewEffect};
pub use tap::{ClosedTap, TapFrame, TapHandle, TapReader};
pub(crate) use tap::{Tap, tap};

/// Whose effects.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum EffectTarget {
    Voice(VoiceId),
    /// The bus in this slot.
    Bus(usize),
}

/// What the audio thread has no more use for, on its way to be freed.
#[derive(Debug)]
pub struct Effects(#[expect(dead_code, reason = "it is only there to be dropped")] pub(crate) Box<Chain>);
