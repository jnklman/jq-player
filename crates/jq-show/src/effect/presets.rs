//! Ready-made chains, offered where an effect is added. What they add are ordinary effects.

use super::{BandShape, Compressor, Delay, Effect, EffectKind, EqBand, Equalizer, Lofi, Reverb};

/// A ready-made chain.
#[derive(Clone, Copy, Debug)]
pub struct EffectPreset {
    /// Names it in the keys of texts.
    pub key: &'static str,
    /// It is a room or echoes, of which a bus has only the effect (see [`EffectKind::new`]).
    adds: bool,
    kinds: fn() -> Vec<EffectKind>,
}

impl EffectPreset {
    /// Its effects for a cue or, `on_bus`, for a bus.
    pub fn effects(&self, on_bus: bool) -> Vec<Effect> {
        let mut kinds = (self.kinds)();
        if on_bus && self.adds {
            for kind in &mut kinds {
                match kind {
                    EffectKind::Delay(delay) => (delay.dry, delay.wet) = (0.0, 1.0),
                    EffectKind::Reverb(reverb) => (reverb.dry, reverb.wet) = (0.0, 1.0),
                    _ => {}
                }
            }
        }
        kinds.into_iter().map(Effect::new).collect()
    }
}

/// In the order they are offered.
pub const EFFECT_PRESETS: [EffectPreset; 5] = [
    EffectPreset { key: "telephone", adds: false, kinds: telephone },
    EffectPreset { key: "old_radio", adds: false, kinds: old_radio },
    EffectPreset { key: "next_room", adds: false, kinds: next_room },
    EffectPreset { key: "large_church", adds: true, kinds: large_church },
    EffectPreset { key: "echo", adds: true, kinds: echo },
];

fn eq(bands: &[(BandShape, f64, f64, f64)]) -> EffectKind {
    let band = |&(shape, freq, gain_db, q)| EqBand { shape, freq, gain_db, q, ..EqBand::default() };
    EffectKind::Eq(Equalizer { bands: bands.iter().map(band).collect(), ..Equalizer::default() })
}

/// The device is overdriven and noisy before the band is narrowed, as in the carbon microphone and the small speaker.
fn device([drive, noise, crackle]: [f64; 3]) -> EffectKind {
    EffectKind::Lofi(Lofi { drive, noise, crackle, ..Lofi::default() })
}

fn telephone() -> Vec<EffectKind> {
    vec![
        device([0.6, 0.2, 0.0]),
        eq(&[
            (BandShape::LowCut, 400.0, 0.0, 0.9),
            (BandShape::Bell, 1600.0, 7.0, 1.0),
            (BandShape::HighCut, 3200.0, 0.0, 0.9),
        ]),
        EffectKind::Compressor(Compressor {
            threshold_db: -28.0,
            ratio: 6.0,
            gain_db: 6.0,
            ..Compressor::default()
        }),
    ]
}

fn old_radio() -> Vec<EffectKind> {
    vec![
        device([0.45, 0.35, 0.4]),
        eq(&[
            (BandShape::LowCut, 250.0, 0.0, 0.7),
            (BandShape::Bell, 900.0, 6.0, 1.2),
            (BandShape::HighCut, 4500.0, 0.0, 0.7),
        ]),
        EffectKind::Compressor(Compressor {
            threshold_db: -26.0,
            ratio: 5.0,
            gain_db: 5.0,
            ..Compressor::default()
        }),
    ]
}

/// Furnished living rooms fade in about half a second, at 8 kHz in 0.4 s (measured in fifty of them); this one is
/// somewhat barer.
fn next_room() -> Vec<EffectKind> {
    vec![
        eq(&[(BandShape::LowShelf, 150.0, 3.0, 0.7), (BandShape::HighCut, 500.0, 0.0, 0.7)]),
        EffectKind::Reverb(Reverb {
            decay: 0.6,
            size: 0.1,
            pre_delay: 0.0,
            damping: 0.3,
            wet: 0.4,
            ..Reverb::default()
        }),
    ]
}

/// Churches of 5000 to 8000 m³ fade in 5.5 to 6 s in the middle, large basilicas in about half of that at 4 kHz.
fn large_church() -> Vec<EffectKind> {
    vec![EffectKind::Reverb(Reverb {
        decay: 5.5,
        size: 0.9,
        pre_delay: 0.012,
        damping: 0.8,
        wet: 0.8,
        ..Reverb::default()
    })]
}

fn echo() -> Vec<EffectKind> {
    vec![EffectKind::Delay(Delay { time: 0.42, feedback: 0.55, wet: 0.7, ..Delay::default() })]
}
