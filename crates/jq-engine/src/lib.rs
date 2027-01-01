//! Realtime audio engine of jQ Player.
//!
//! The engine knows nothing about cues: it plays voices — a shared buffer
//! with position, gain ramp, loop (vamp) regions and marks, read at a rate
//! (varispeed, or through a stretcher with its own pitch) — and sums them
//! into stereo busses, each with a fader and a mute, which a matrix lays onto
//! the device's channels; a voice can also go straight to the device. Duck
//! slots listen to some voices and lower others while those sound; input
//! slots bring in live signals, which a voice can play in place of a buffer. Voices
//! can be started at an exact frame of the output and tell ahead when places in
//! their buffer come to be heard (triggers), which costs the sound nothing. They
//! and busses can have effects, whose tail outlasts what is played. One of the voices that
//! have timecode sends it, on a channel of the device apart from all this. The
//! [`Controller`] talks to the [`Mixer`] in the audio callback only through
//! lock-free queues.

mod arrange;
mod buffer;
mod bus;
mod controller;
mod duck;
mod edges;
mod filter;
mod fx;
mod input;
mod loops;
mod memory;
mod messages;
mod meter;
mod mixer;
mod pool;
mod ramp;
mod resample;
pub mod stream;
mod timecode;
mod voice;

pub use arrange::{Arrangement, Join, Piece, join};
pub use buffer::AudioBuffer;
pub use bus::{Crosspoint, MAX_BUSSES, Matrix, Sends, Side, VoiceOut};
pub use controller::{Controller, EffectMove, EngineError, PARAM_SMOOTHING, PAUSE_FADE};
pub use duck::{DuckSettings, MAX_DUCKS, MIN_DUCK_HOLD};
pub use edges::Edges;
pub use fx::{
    Band, BandShape, ClosedTap, DetectorSettings, EffectId, EffectKind, EffectParams, EffectPart,
    EffectParts, EffectSettings, EffectTarget, Effects, FULL_BIT_DEPTH, FULL_SAMPLE_RATE, GATE_HYSTERESIS_DB,
    GATE_SILENCE_DB, GateMode, Key, LONGEST_TAIL, MAX_BANDS, MAX_EFFECTS, MAX_ORDER, StereoChoices,
    StereoSource, TapFrame, TapHandle, TapReader,
};
pub use input::{INPUT_BLEND, InputReader, InputSettings, InputWriter, MAX_INPUTS, input_queue};
pub use loops::LoopState;
pub use messages::{Event, Held};
pub use mixer::{END_BLEND, EngineConfig, Mixer, SWITCH_FADE, TRIGGER_LEAD, engine};
pub use pool::reverb_cost;
pub use ramp::{
    Curve, Domain, Ramp, RampParts, Shape, TAPER, Table, db_to_gain, fader_db, fader_position, gain_to_db,
};
pub use timecode::{Ltc, TimecodeFrom, VoiceTimecode};
pub use voice::{
    LoopExit, LoopPass, LoopRegion, MAX_CORRECTION, Trigger, TriggerCursor, Triggers, VoiceId, VoiceParams,
    plain_curve, sane_gain, sane_pan, sane_rate,
};

/// `d` in frames at `sample_rate`, to the nearest.
fn frames_of(d: std::time::Duration, sample_rate: u32) -> u32 {
    (d.as_secs_f64() * f64::from(sample_rate)).round() as u32
}

/// The slots whose bits are set in `mask`.
fn bits(mut mask: u64) -> impl Iterator<Item = usize> {
    std::iter::from_fn(move || {
        let slot = (mask != 0).then(|| mask.trailing_zeros() as usize)?;
        mask &= mask - 1;
        Some(slot)
    })
}

#[cfg(test)]
mod input_tests;
#[cfg(test)]
mod tests;
