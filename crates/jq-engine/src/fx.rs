//! Effects: chains of up to [`MAX_EFFECTS`] on a voice (before its level) and on a bus (before its fader). None of them
//! delays the signal.
//!
//! The control thread makes each chain with all its memory and frees it again; the audio thread only takes it over.
//! What is changed while it sounds blends: values glide, an effect comes and goes against the signal without it.

mod chain;
mod delay;
mod dynamics;
mod eq;
mod line;
mod reverb;
mod settings;
mod unit;

#[cfg(test)]
mod tests;

pub(crate) use chain::Chain;
pub use settings::{Band, BandShape, EffectId, EffectParams, EffectSettings, MAX_BANDS, MAX_EFFECTS};

/// What the audio thread has no more use for, on its way to be freed.
#[derive(Debug)]
pub struct Effects(pub(crate) Box<Chain>);
