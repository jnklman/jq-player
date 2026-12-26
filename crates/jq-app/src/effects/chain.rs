//! Whole chains of effects: what is said of them, and what is done to them in one go.

use std::f64::consts::SQRT_2;

use jq_engine::LONGEST_TAIL;
use jq_show::{
    BandShape, Chain, Effect, EffectKind, EffectType, EffectValue, EqBand, Equalizer, GateMode, Lofi,
    MAX_EFFECTS, Stereo, StereoSource,
};

use super::values::{mode_label, source_label, value_label, value_text};
use crate::control::effect_label;
use crate::format::joined;
use crate::i18n::{t, translate};

/// Whether the chains hold the same kinds of effects in the same order, so that they can be edited as one.
pub fn alike(chains: &[Chain]) -> bool {
    let kinds = |chain: &Chain| chain.iter().map(|effect| effect.kind.of()).collect::<Vec<_>>();
    chains.windows(2).all(|pair| kinds(&pair[0]) == kinds(&pair[1]))
}

/// Takes the effect at `from` to the place `to` (counted without it).
pub fn move_effect(chain: &mut Chain, from: usize, to: usize) {
    if from < chain.len() {
        let effect = chain.remove(from);
        let to = to.min(chain.len());
        chain.insert(to, effect);
    }
}

/// Whether `more` effects still fit.
pub fn fits(chain: &[Effect], more: usize) -> bool {
    chain.len() + more <= MAX_EFFECTS
}

/// The effects of a chain in a line: "EQ · Reverb"; "no effects" for an empty one.
pub fn chain_text(chain: &[Effect]) -> String {
    if chain.is_empty() {
        return t!("effects.none_short");
    }
    joined(chain.iter().map(|effect| effect_label(effect.kind.of())))
}

/// What matters most of an effect, beside its name: "4 bands", "375 ms, 30 %".
pub fn summary(kind: &EffectKind) -> String {
    let values: &[EffectValue] = match kind {
        EffectKind::Eq(eq) => return t!("effects.bands", count = eq.bands.len()),
        EffectKind::Delay(_) => &[EffectValue::Time, EffectValue::Wet],
        EffectKind::Reverb(_) => &[EffectValue::Decay, EffectValue::Wet],
        EffectKind::Compressor(_) => &[EffectValue::Threshold, EffectValue::Ratio],
        EffectKind::Gate(gate) if gate.mode != GateMode::Gate => {
            let threshold = value_text(EffectValue::Threshold, gate.threshold_db);
            return format!("{}, {threshold}", mode_label(gate.mode));
        }
        EffectKind::Gate(_) => &[EffectValue::Threshold, EffectValue::Range],
        EffectKind::Limiter(_) => &[EffectValue::Ceiling],
        EffectKind::Lofi(own) => return lofi_summary(own),
        EffectKind::Stereo(own) => return stereo_summary(own),
    };
    let texts = values.iter().filter_map(|&value| Some(value_text(value, kind.value(value)?)));
    texts.collect::<Vec<_>>().join(", ")
}

/// What of it there is: shares by name, as they alone would not say what they are of; bits and samples by their unit.
fn lofi_summary(lofi: &Lofi) -> String {
    use EffectValue::{BitDepth, Crackle, Drive, Noise, SampleRate};
    let named = |value, share: f64| {
        (share > 0.0).then(|| format!("{} {}", value_label(value), value_text(value, share)))
    };
    let counted = |value: EffectValue, now| (!value.is_off_at(now)).then(|| value_text(value, now));
    let texts = [
        named(Drive, lofi.drive),
        counted(BitDepth, lofi.bit_depth),
        counted(SampleRate, lofi.sample_rate),
        named(Noise, lofi.noise),
        named(Crackle, lofi.crackle),
    ];
    texts.into_iter().flatten().collect::<Vec<_>>().join(", ")
}

/// What it does with the sides, in the order in which it does; "Ø" is the sign of an inverted polarity on desks.
fn stereo_summary(stereo: &Stereo) -> String {
    let Stereo { source, swap, invert_left, invert_right, width } = *stereo;
    let choices = [
        (source != StereoSource::Both).then(|| source_label(source)),
        swap.then(|| t!("effects.swap")),
        invert_left.then(|| format!("Ø {}", t!("effects.left"))),
        invert_right.then(|| format!("Ø {}", t!("effects.right"))),
    ];
    let mut texts: Vec<_> = choices.into_iter().flatten().collect();
    if width != 1.0 || texts.is_empty() {
        texts.push(format!("{} {}", value_label(EffectValue::Width), value_text(EffectValue::Width, width)));
    }
    texts.join(", ")
}

/// What a kind of effect is for.
pub fn kind_hint(kind: EffectType) -> String {
    match kind {
        EffectType::Eq => t!("effects.about.eq"),
        EffectType::Delay => t!("effects.about.delay"),
        EffectType::Reverb => t!("effects.about.reverb"),
        EffectType::Compressor => t!("effects.about.compressor"),
        EffectType::Gate => t!("effects.about.gate"),
        EffectType::Limiter => t!("effects.about.limiter"),
        EffectType::Lofi => t!("effects.about.lofi"),
        EffectType::Stereo => t!("effects.about.stereo"),
    }
}

/// The name of a ready-made chain ([`jq_show::EFFECT_PRESETS`]) by its key.
pub fn preset_label(key: &str) -> String {
    translate(&format!("effects.preset.{key}"), &[])
}

/// About how long (s) the chain rings on after the last sound, until its echoes are 60 dB down, or have been faded out
/// by the engine.
pub fn tail_secs(chain: &[Effect]) -> f64 {
    let tail = |effect: &Effect| match &effect.kind {
        kind if kind.value(EffectValue::Wet) == Some(0.0) => 0.0,
        EffectKind::Delay(delay) if delay.feedback > 0.0 => {
            delay.time * (60.0 / (-20.0 * delay.feedback.log10())).max(1.0)
        }
        EffectKind::Delay(delay) => delay.time,
        EffectKind::Reverb(reverb) => reverb.decay + reverb.pre_delay,
        _ => 0.0,
    };
    let tail: f64 = chain.iter().filter(|effect| !effect.off).map(tail).sum();
    tail.min(LONGEST_TAIL.as_secs_f64())
}

/// Whether the chain can make what goes through it louder than it was.
pub fn boosts(chain: &[Effect]) -> bool {
    let lifts = |band: &EqBand| !band.off && band.shape.has_gain() && band.gain_db > 0.0;
    const QUIET: f64 = 0.01;
    // (Beside the signal itself, which then comes on top.)
    let doubled = |dry: f64, wet: f64| dry + wet > 1.0;
    chain.iter().filter(|effect| !effect.off).any(|effect| match &effect.kind {
        EffectKind::Eq(eq) => (eq.wet > 0.0 && eq.bands.iter().any(lifts)) || doubled(eq.dry, eq.wet),
        EffectKind::Compressor(own) => (own.wet > 0.0 && own.gain_db > 0.0) || doubled(own.dry, own.wet),
        EffectKind::Gate(own) => doubled(own.dry, own.wet),
        // (A drive lifts what is quiet, noticeably from 3 dB on.)
        EffectKind::Lofi(own) => {
            let drive = Lofi { bit_depth: *EffectValue::BitDepth.range().end(), ..*own };
            drive.output(QUIET) > QUIET * SQRT_2 || doubled(own.dry, own.wet)
        }
        // (What the sides have in common stays, but one of them can get louder.)
        EffectKind::Stereo(own) => own.width > 1.0,
        EffectKind::Delay(_) | EffectKind::Reverb(_) | EffectKind::Limiter(_) => false,
    })
}

/// A new band for `eq`: a flat bell where there is most room between those it has.
pub fn new_band(eq: &Equalizer) -> EqBand {
    let range = EffectValue::BandFreq { band: 1 }.range();
    let mut places: Vec<f64> = eq.bands.iter().map(|band| band.freq).collect();
    places.extend([*range.start(), *range.end()]);
    places.sort_by(f64::total_cmp);
    let widest = places.windows(2).max_by(|one, other| (one[1] / one[0]).total_cmp(&(other[1] / other[0])));
    let freq = widest.map_or(1000.0, |gap| (gap[0] * gap[1]).sqrt().round());
    EqBand { shape: BandShape::Bell, freq, ..EqBand::default() }
}

#[cfg(test)]
mod tests {
    use jq_i18n::Lang;
    use jq_show::{Delay, EFFECT_PRESETS, Reverb};

    use super::*;

    fn chain(kinds: &[EffectType]) -> Chain {
        let effects = kinds.iter().map(|&kind| Effect::new(EffectKind::new(kind, false)));
        effects.collect::<Vec<_>>().into()
    }

    #[test]
    fn chains_with_the_same_kinds_in_order_are_alike() {
        use EffectType::*;
        assert!(alike(&[chain(&[Eq, Reverb]), chain(&[Eq, Reverb])]));
        assert!(!alike(&[chain(&[Eq, Reverb]), chain(&[Reverb, Eq])]));
        assert!(!alike(&[chain(&[Eq]), chain(&[])]));
        assert!(alike(&[chain(&[]), chain(&[])]));
    }

    #[test]
    fn an_effect_moves_to_its_place() {
        use EffectType::*;
        let kinds = |chain: &[Effect]| chain.iter().map(|effect| effect.kind.of()).collect::<Vec<_>>();
        let mut moved = chain(&[Eq, Delay, Reverb]);
        move_effect(&mut moved, 0, 2);
        assert_eq!(kinds(&moved), [Delay, Reverb, Eq]);
        move_effect(&mut moved, 2, 1);
        assert_eq!(kinds(&moved), [Delay, Eq, Reverb]);
        move_effect(&mut moved, 7, 0);
        assert_eq!(kinds(&moved), [Delay, Eq, Reverb], "none there");
    }

    #[test]
    fn a_tail_is_as_long_as_its_echoes() {
        let delay =
            |feedback| Effect::new(EffectKind::Delay(Delay { time: 0.5, feedback, ..Delay::default() }));
        assert_eq!(tail_secs(&[delay(0.0)]), 0.5);
        // Each echo is 6 dB lower, so ten of them.
        assert!((tail_secs(&[delay(0.5)]) - 4.98).abs() < 0.01);
        assert_eq!(tail_secs(&[delay(0.95)]), 30.0, "the longest there is");
        let mut reverb =
            Effect::new(EffectKind::Reverb(Reverb { decay: 2.0, pre_delay: 0.1, ..Reverb::default() }));
        assert_eq!(tail_secs(std::slice::from_ref(&reverb)), 2.1);
        reverb.off = true;
        assert_eq!(tail_secs(&[reverb]), 0.0);
        assert_eq!(tail_secs(&chain(&[EffectType::Eq, EffectType::Limiter])), 0.0);
    }

    #[test]
    fn a_boost_is_a_lifted_band_or_make_up_gain() {
        let mut chain = chain(&[EffectType::Eq, EffectType::Limiter]);
        assert!(!boosts(&chain), "flat");
        chain[0].kind.set_value(EffectValue::BandGain { band: 2 }, 3.0);
        assert!(boosts(&chain));
        chain[0].off = true;
        assert!(!boosts(&chain));
        assert!(boosts(&self::chain(&[EffectType::Compressor])));
        assert!(!boosts(&chain[1..]));
        (chain[0].off, chain[0].kind) =
            (false, EffectKind::Eq(Equalizer { dry: 0.5, ..Equalizer::default() }));
        assert!(boosts(&chain), "the signal beside the effect");
        let mut lofi = self::chain(&[EffectType::Lofi]);
        assert!(!boosts(&lofi), "hardly");
        lofi[0].kind.set_value(EffectValue::Drive, 1.0);
        assert!(boosts(&lofi));
    }

    #[test]
    fn the_line_of_a_lofi_names_what_there_is() {
        crate::i18n::testing::speak(Lang::En);
        let lofi = |drive, noise, crackle| {
            summary(&EffectKind::Lofi(Lofi { drive, noise, crackle, ..Lofi::default() }))
        };
        assert_eq!(lofi(0.6, 0.2, 0.0), "Drive 60 %, Noise 20 %");
        assert_eq!(lofi(0.0, 0.0, 0.0), "");
        let coarse = Lofi { drive: 0.0, bit_depth: 8.0, sample_rate: 8000.0, ..Lofi::default() };
        assert_eq!(summary(&EffectKind::Lofi(coarse)), "8 bit, 8 kHz");
        // So two of them in a chain can be told apart.
        let lines = |key: &str| -> Vec<_> {
            let preset = EFFECT_PRESETS.iter().find(|preset| preset.key == key).unwrap().effects(false);
            let lofis = preset.iter().filter(|effect| effect.kind.of() == EffectType::Lofi);
            lofis.map(|effect| summary(&effect.kind)).collect()
        };
        assert_eq!(lines("old_radio"), ["Drive 75 %", "Noise 53 %, Crackle 50 %"]);
    }

    #[test]
    fn the_line_of_a_stereo_names_what_it_changes() {
        crate::i18n::testing::speak(Lang::En);
        let line = |stereo| summary(&EffectKind::Stereo(stereo));
        let same = Stereo::default();
        assert_eq!(line(same), "Width 100 %");
        assert_eq!(line(Stereo { source: StereoSource::Left, ..same }), "Only left");
        let all = Stereo { swap: true, invert_left: true, invert_right: true, width: 1.5, ..same };
        assert_eq!(line(all), "Swap L/R, Ø L, Ø R, Width 150 %");
        let chain = |width| [Effect::new(EffectKind::Stereo(Stereo { width, ..same }))];
        assert!(boosts(&chain(1.2)) && !boosts(&chain(0.0)) && !boosts(&chain(1.0)));
    }

    #[test]
    fn a_new_band_goes_where_there_is_room() {
        let band = new_band(&Equalizer::default());
        assert_eq!((band.shape, band.freq, band.gain_db), (BandShape::Bell, 49.0, 0.0));
        assert_eq!(new_band(&Equalizer { bands: Vec::new(), ..Equalizer::default() }).freq, 632.0);
    }

    #[test]
    fn every_ready_made_chain_has_a_name() {
        for lang in [Lang::En, Lang::De] {
            crate::i18n::testing::speak(lang);
            for preset in EFFECT_PRESETS {
                assert!(!preset_label(preset.key).contains('.'), "{lang:?} {}", preset.key);
            }
        }
    }
}
