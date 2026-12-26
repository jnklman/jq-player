//! Ready-made chains, offered where an effect is added. What they add are ordinary effects.

use super::{
    BandShape, Compressor, Delay, Effect, EffectKind, EqBand, Equalizer, Gate, GateMode, Lofi, Reverb, Slope,
    Stereo,
};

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
pub const EFFECT_PRESETS: [EffectPreset; 7] = [
    EffectPreset { key: "microphone", adds: false, kinds: microphone },
    EffectPreset { key: "telephone", adds: false, kinds: telephone },
    EffectPreset { key: "old_telephone", adds: false, kinds: old_telephone },
    EffectPreset { key: "old_radio", adds: false, kinds: old_radio },
    EffectPreset { key: "next_room", adds: false, kinds: next_room },
    EffectPreset { key: "large_church", adds: true, kinds: large_church },
    EffectPreset { key: "echo", adds: true, kinds: echo },
];

fn eq(bands: impl IntoIterator<Item = EqBand>) -> EffectKind {
    EffectKind::Eq(Equalizer { bands: bands.into_iter().collect(), ..Equalizer::default() })
}

fn band((shape, freq, gain_db, q): (BandShape, f64, f64, f64)) -> EqBand {
    EqBand { shape, freq, gain_db, q, ..EqBand::default() }
}

fn cut(shape: BandShape, freq: f64, slope: Slope) -> EqBand {
    EqBand { slope, ..band((shape, freq, 0.0, 0.7)) }
}

fn drive(drive: f64) -> EffectKind {
    EffectKind::Lofi(Lofi { drive, ..Lofi::default() })
}

/// Both sides together: old devices had one channel and one speaker.
fn mono() -> EffectKind {
    EffectKind::Stereo(Stereo { width: 0.0, ..Stereo::default() })
}

/// Speech into a microphone, with the values usual as a start: rumble and handling noise cut, a little less of what is
/// muddy, the room gently lowered in the rests (an expander clips no soft beginning of a word as a gate would), then
/// evened out by 3 to 1 with a soft knee. The expander comes before the compressor, which would lift the noise, and does
/// not hear the rumble. Its threshold has to be set for each microphone, some 5 dB above its noise.
fn microphone() -> Vec<EffectKind> {
    vec![
        eq([cut(BandShape::LowCut, 100.0, Slope::Db18), band((BandShape::Bell, 350.0, -3.0, 1.0))]),
        EffectKind::Gate(Gate {
            mode: GateMode::Exp2,
            threshold_db: -45.0,
            range_db: -15.0,
            attack: 0.003,
            hold: 0.2,
            release: 0.12,
            low_cut: 100.0,
            ..Gate::default()
        }),
        EffectKind::Compressor(Compressor {
            threshold_db: -24.0,
            ratio: 3.0,
            knee_db: 6.0,
            attack: 0.02,
            release: 0.2,
            gain_db: 3.0,
            ..Compressor::default()
        }),
    ]
}

/// A voice at an even level, as handsets make it.
fn even(gain_db: f64) -> EffectKind {
    EffectKind::Compressor(Compressor {
        threshold_db: -30.0,
        ratio: 5.0,
        attack: 0.005,
        release: 0.15,
        gain_db,
        ..Compressor::default()
    })
}

/// A digital line, which carries the voice in 8 bits, 8000 times a second, and the handset at its end. What the held
/// samples add beyond the line is cut again but for its edge, which makes the voice a little coarse; in rests there is
/// nothing.
fn telephone() -> Vec<EffectKind> {
    let line = |freq, gain_db, q| {
        eq([
            cut(BandShape::LowCut, 300.0, Slope::Db24),
            band((BandShape::Bell, freq, gain_db, q)),
            cut(BandShape::HighCut, 3400.0, Slope::Db48),
        ])
    };
    vec![
        mono(),
        line(2000.0, 7.0, 0.8),
        even(7.0),
        EffectKind::Lofi(Lofi { drive: 0.0, bit_depth: 8.0, sample_rate: 8000.0, ..Lofi::default() }),
        line(1000.0, 3.0, 1.2),
    ]
}

/// A worn handset: its microphone distorts whether the voice is soft or loud, and its earpiece rings.
fn old_telephone() -> Vec<EffectKind> {
    let handset = |bell, high_cut, slope| {
        eq([cut(BandShape::LowCut, 400.0, Slope::Db24), band(bell), cut(BandShape::HighCut, high_cut, slope)])
    };
    vec![
        mono(),
        even(3.0),
        handset((BandShape::Bell, 1500.0, 5.0, 0.8), 3000.0, Slope::Db24),
        drive(0.8),
        handset((BandShape::Bell, 1100.0, 6.0, 1.8), 2800.0, Slope::Db48),
    ]
}

/// The small speaker is overdriven before its band is narrowed. Noise and crackle come last: through the equalizer they
/// sound of something else, and the compressor would raise them in each rest.
fn old_radio() -> Vec<EffectKind> {
    vec![
        mono(),
        drive(0.75),
        eq([
            cut(BandShape::LowCut, 250.0, Slope::Db24),
            band((BandShape::Bell, 900.0, 7.5, 1.2)),
            cut(BandShape::HighCut, 3400.0, Slope::Db12),
        ]),
        EffectKind::Compressor(Compressor {
            threshold_db: -28.0,
            ratio: 5.0,
            gain_db: 6.0,
            ..Compressor::default()
        }),
        EffectKind::Lofi(Lofi { drive: 0.0, noise: 0.53, crackle: 0.5, ..Lofi::default() }),
    ]
}

/// Furnished living rooms fade in about half a second, at 8 kHz in 0.4 s (measured in fifty of them); this one is
/// somewhat barer.
fn next_room() -> Vec<EffectKind> {
    vec![
        eq([band((BandShape::LowShelf, 150.0, 3.0, 0.7)), cut(BandShape::HighCut, 500.0, Slope::Db12)]),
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

/// Churches of about 5000 m³ fade in some 5 s in the middle, large basilicas in about half of that at 4 kHz. Its level
/// was set by ear.
fn large_church() -> Vec<EffectKind> {
    vec![EffectKind::Reverb(Reverb {
        decay: 5.0,
        size: 0.92,
        pre_delay: 0.012,
        damping: 0.8,
        wet: 0.48,
        ..Reverb::default()
    })]
}

fn echo() -> Vec<EffectKind> {
    vec![EffectKind::Delay(Delay { time: 0.42, feedback: 0.55, wet: 0.7, ..Delay::default() })]
}
