//! The effects of the show as the engine takes them ([`params`]), how many reverbs cues may have ([`Budget`]), and what
//! lies over the saved ones while they run ([`live`]).

use jq_engine::{
    Band, BandShape, DetectorSettings, EffectId, EffectKind as Played, EffectParams, EffectSettings,
    GateMode, Key, LONGEST_TAIL, StereoChoices,
};
use jq_show::{CueId, Effect, EffectKind, Show, StereoSource};

pub(crate) mod live;
pub(crate) mod typed;

/// A chain as the engine plays it; `slot_of` tells the engine's slot of a bus that a side-chain goes by, which hears
/// nothing if there is none. The engine tells effects apart within one chain only, as the show does.
pub(crate) fn params(effects: &[Effect], slot_of: impl Fn(&str) -> Option<usize>) -> Vec<EffectParams> {
    let params = |effect: &Effect| EffectParams {
        id: id_of(effect.id),
        on: !effect.off,
        settings: settings(&effect.kind, &slot_of),
    };
    effects.iter().map(params).collect()
}

/// `told` as it is, but for side-chains by slots of busses that are not `heard`: those hear nothing.
pub(crate) fn hearing_only(told: &[EffectParams], heard: impl Fn(usize) -> bool) -> Vec<EffectParams> {
    let mut chain = told.to_vec();
    for effect in &mut chain {
        if let Played::Compressor { detector, .. } | Played::Gate { detector, .. } = &mut effect.settings.kind
            && let Key::Bus(slot) = detector.key
            && !heard(slot)
        {
            detector.key = Key::Nothing;
        }
    }
    chain
}

/// How the engine calls an effect.
pub(crate) fn id_of(id: jq_show::EffectId) -> EffectId {
    EffectId(id.0.as_u64_pair().1)
}

/// The effect of a chain the engine calls `id`.
pub(crate) fn named(effects: &[Effect], id: EffectId) -> Option<jq_show::EffectId> {
    effects.iter().find(|effect| id_of(effect.id) == id).map(|effect| effect.id)
}

/// A chain as a preview plays it: past the busses, so a side-chain hears none.
pub(crate) fn previewed(effects: &[Effect]) -> Vec<EffectParams> {
    params(effects, |_| None)
}

/// [`previewed`] of the chain the show gives cue `id`; `None` without the cue.
pub(crate) fn preview_of(show: &Show, id: CueId) -> Option<Vec<EffectParams>> {
    show.cue(id).map(|cue| cue.kind.effects().map_or_else(Vec::new, previewed))
}

/// About how many seconds a chain rings on after a sound, until that is 60 dB quieter: at most [`LONGEST_TAIL`], where
/// the engine has faded it out.
pub(crate) fn tail(chain: &[EffectParams]) -> f64 {
    const QUIET: f64 = 1e-3;
    let of = |effect: &EffectParams| match effect.settings.kind {
        _ if effect.settings.wet <= 0.0 => 0.0,
        Played::Delay { time, feedback, .. } => {
            let feedback = f64::from(feedback).clamp(0.0, 0.999);
            let repeats = if feedback > QUIET { QUIET.ln() / feedback.ln() } else { 0.0 };
            f64::from(time) * (1.0 + repeats.ceil())
        }
        Played::Reverb { decay, pre_delay, .. } => f64::from(decay) + f64::from(pre_delay),
        _ => 0.0,
    };
    let tail: f64 = chain.iter().filter(|effect| effect.on).map(of).sum();
    tail.min(LONGEST_TAIL.as_secs_f64())
}

/// Share of real time that the reverbs of running cues may take together. Those of busses run always and do not count.
const REVERB_SHARE: f64 = 0.15;

/// How many reverbs cues may have at once where one takes the share `cost` of real time; `None`: any number.
pub fn most_reverbs(cost: f64) -> Option<usize> {
    (cost > 0.0).then_some((REVERB_SHARE / cost + 1e-9) as usize)
}

/// The reverbs on in a chain.
pub(crate) fn reverbs(chain: &[EffectParams]) -> usize {
    chain.iter().filter(|effect| is_reverb(effect)).count()
}

fn is_reverb(effect: &EffectParams) -> bool {
    effect.on && has_reverb(effect)
}

/// It is one, on or off.
pub(crate) fn has_reverb(effect: &EffectParams) -> bool {
    matches!(effect.settings.kind, Played::Reverb { .. })
}

/// How many reverbs the cues may have at once on this machine: a reverb too many must not cost all others their sound.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Budget {
    /// Share of real time one takes ([`jq_engine::EngineConfig::reverb_cost`]).
    pub(crate) cost: f64,
}

impl Budget {
    pub(crate) fn allows(self, reverbs: usize) -> bool {
        // (A little more, for what rounding does to the sum.)
        self.cost.is_nan() || reverbs as f64 * self.cost <= REVERB_SHARE + 1e-9
    }

    /// Switches those reverbs of the chain `wanted` off there is no room for beside `others`, and gives them (by id):
    /// `told` is the chain the voice has, whose reverbs it keeps, `dry` those refused before. They stay off until they
    /// are switched off and on again, as a reverb that sets in by itself some time is heard as a mistake.
    pub(crate) fn fit(
        self,
        wanted: &mut [EffectParams],
        told: &[EffectParams],
        dry: &[EffectId],
        others: usize,
    ) -> Vec<EffectId> {
        let has = |id: EffectId| {
            !dry.contains(&id) && told.iter().any(|effect| effect.id == id && is_reverb(effect))
        };
        let mut count = others + wanted.iter().filter(|effect| is_reverb(effect) && has(effect.id)).count();
        let mut refused = Vec::new();
        for effect in wanted.iter_mut().filter(|effect| is_reverb(effect) && !has(effect.id)) {
            if !dry.contains(&effect.id) && self.allows(count + 1) {
                count += 1;
            } else {
                effect.on = false;
                refused.push(effect.id);
            }
        }
        refused
    }
}

fn settings(kind: &EffectKind, slot_of: &impl Fn(&str) -> Option<usize>) -> EffectSettings {
    let detector = |low_cut: f64, high_cut: f64| DetectorSettings {
        low_cut: low_cut as f32,
        high_cut: high_cut as f32,
        key: kind.side_chain().map_or(Key::Own, |bus| slot_of(bus).map_or(Key::Nothing, Key::Bus)),
    };
    let (dry, wet, played) = match kind {
        EffectKind::Eq(eq) => {
            let mut bands = [None; jq_engine::MAX_BANDS];
            for (to, band) in bands.iter_mut().zip(&eq.bands) {
                *to = (!band.off).then_some(Band {
                    shape: match band.shape {
                        jq_show::BandShape::LowCut => BandShape::LowCut(band.slope.order()),
                        jq_show::BandShape::LowShelf => BandShape::LowShelf,
                        jq_show::BandShape::Bell => BandShape::Bell,
                        jq_show::BandShape::Notch => BandShape::Notch,
                        jq_show::BandShape::HighShelf => BandShape::HighShelf,
                        jq_show::BandShape::HighCut => BandShape::HighCut(band.slope.order()),
                    },
                    freq: band.freq as f32,
                    gain_db: band.gain_db as f32,
                    q: band.q as f32,
                });
            }
            (eq.dry, eq.wet, Played::Eq(bands))
        }
        EffectKind::Delay(delay) => (
            delay.dry,
            delay.wet,
            Played::Delay {
                time: delay.time as f32,
                feedback: delay.feedback as f32,
                high_cut: delay.high_cut as f32,
                ping_pong: delay.ping_pong,
            },
        ),
        EffectKind::Reverb(reverb) => (
            reverb.dry,
            reverb.wet,
            Played::Reverb {
                decay: reverb.decay as f32,
                pre_delay: reverb.pre_delay as f32,
                size: reverb.size as f32,
                damping: reverb.damping as f32,
                low_cut: reverb.low_cut as f32,
                high_cut: reverb.high_cut as f32,
            },
        ),
        EffectKind::Compressor(compressor) => (
            compressor.dry,
            compressor.wet,
            Played::Compressor {
                threshold_db: compressor.threshold_db as f32,
                ratio: compressor.ratio as f32,
                knee_db: compressor.knee_db as f32,
                attack: compressor.attack as f32,
                release: compressor.release as f32,
                gain_db: compressor.gain_db as f32,
                detector: detector(compressor.low_cut, compressor.high_cut),
            },
        ),
        EffectKind::Gate(gate) => (
            gate.dry,
            gate.wet,
            Played::Gate {
                mode: gate.mode.ratio().map_or(GateMode::Gate, GateMode::Expander),
                threshold_db: gate.threshold_db as f32,
                range_db: gate.range_db as f32,
                attack: gate.attack as f32,
                hold: gate.hold as f32,
                release: gate.release as f32,
                detector: detector(gate.low_cut, gate.high_cut),
            },
        ),
        EffectKind::Lofi(lofi) => (
            lofi.dry,
            lofi.wet,
            Played::Lofi {
                drive: lofi.drive as f32,
                bit_depth: lofi.bit_depth as f32,
                sample_rate: lofi.sample_rate as f32,
                noise: lofi.noise as f32,
                crackle: lofi.crackle as f32,
            },
        ),
        EffectKind::Limiter(limiter) => {
            let (ceiling_db, release) = (limiter.ceiling_db as f32, limiter.release as f32);
            return Played::Limiter { ceiling_db, release }.into();
        }
        EffectKind::Stereo(stereo) => {
            let source = match stereo.source {
                StereoSource::Both => jq_engine::StereoSource::Both,
                StereoSource::Left => jq_engine::StereoSource::Left,
                StereoSource::Right => jq_engine::StereoSource::Right,
            };
            let invert = [stereo.invert_left, stereo.invert_right];
            let choices = StereoChoices { source, swap: stereo.swap, invert };
            return Played::Stereo { width: stereo.width as f32, choices }.into();
        }
    };
    played.mixed(dry as f32, wet as f32)
}

#[cfg(test)]
mod tests {
    use std::f64::consts::TAU;
    use std::sync::Arc;

    use jq_engine::{AudioBuffer, EngineConfig, VoiceParams, engine};
    use jq_show::{Compressor, Delay, EqBand, Equalizer, Gate, Limiter, Lofi, Reverb, Slope};

    use super::*;

    const RATE: u32 = 48_000;
    const FRAMES: usize = 48_000;
    const CLICK: f32 = 0.1;

    /// What the engine makes of a single click through `effects`, left.
    fn click_through(effects: &[Effect]) -> Vec<f32> {
        click_through_both(effects).into_iter().map(|[left, _]| left).collect()
    }

    fn click_through_both(effects: &[Effect]) -> Vec<[f32; 2]> {
        let mut samples = vec![0.0; FRAMES * 2];
        samples[..2].fill(CLICK);
        let buffer = Arc::new(AudioBuffer::from_interleaved_stereo(RATE, samples));
        let (mut controller, mut mixer) = engine(EngineConfig::new(RATE, 2));
        controller.play(VoiceParams { effects: previewed(effects), ..VoiceParams::new(buffer) }).unwrap();
        let mut out = vec![0.0; FRAMES * 2];
        out.chunks_mut(512).for_each(|part| mixer.process(part));
        out.as_chunks().0.to_vec()
    }

    /// The level of `freq` in what became of the click, in dB.
    fn level_db(samples: &[f32], freq: f64) -> f64 {
        let turn = TAU * freq / f64::from(RATE);
        let (re, im) = samples.iter().enumerate().fold((0.0, 0.0), |(re, im), (i, sample)| {
            let (sin, cos) = (turn * i as f64).sin_cos();
            (re + f64::from(*sample) * cos, im - f64::from(*sample) * sin)
        });
        20.0 * (f64::hypot(re, im) / f64::from(CLICK)).log10()
    }

    #[test]
    fn the_curve_of_an_equalizer_is_what_the_engine_does() {
        let band = |shape, freq, gain_db, q| EqBand { shape, freq, gain_db, q, ..EqBand::default() };
        let shapes = jq_show::BandShape::ALL;
        let single = shapes.into_iter().flat_map(|shape| {
            [
                (100.0, 12.0, 0.5),
                (1000.0, -15.0, 3.0),
                (437.0, 3.0, 0.4),
                (9000.0, 6.0, 0.7),
                (20_000.0, -6.0, 1.0),
            ]
            .map(|(freq, gain_db, q)| vec![band(shape, freq, gain_db, q)])
        });
        let steep = Slope::ALL.into_iter().flat_map(|slope| {
            use jq_show::BandShape::{HighCut, LowCut};
            [(LowCut, 440.0, 0.7), (HighCut, 440.0, 0.7), (LowCut, 3000.0, 6.0), (HighCut, 9000.0, 0.3)]
                .map(|(shape, freq, q)| vec![EqBand { slope, ..band(shape, freq, 0.0, q) }])
        });
        let all = (0..).zip(shapes).map(|(i, shape)| band(shape, 60.0 * 3f64.powi(i), 6.0, 0.8)).collect();
        let off = vec![EqBand { off: true, ..band(jq_show::BandShape::HighCut, 100.0, 0.0, 1.0) }];
        let bands: Vec<_> = single.chain(steep).chain([all, off]).collect();
        // Beside the signal itself they are shifted against it.
        let levels = [(0.0, 1.0), (1.0, 1.0), (0.4, 0.7), (1.0, 0.0)];
        for (bands, (dry, wet)) in bands.iter().flat_map(|bands| levels.map(|levels| (bands, levels))) {
            let eq = Equalizer { bands: bands.clone(), dry, wet };
            let heard = click_through(&[Effect::new(EffectKind::Eq(eq.clone()))]);
            for freq in [30.0, 100.0, 440.0, 1000.0, 3000.0, 9000.0, 16_000.0, 21_000.0] {
                let (drawn, played) = (eq.response_db(freq, f64::from(RATE)), level_db(&heard, freq));
                // (Far down, rounding is all that is left of it.)
                let far = drawn < -60.0 && played < -60.0;
                assert!(far || (drawn - played).abs() < 0.05, "{eq:?} at {freq}: {drawn} and {played}");
            }
        }
    }

    /// How loud (dB) a level that stays at `input_db` comes out of the engine.
    fn settled_db(effect: EffectKind, input_db: f64) -> f64 {
        let level = 10f64.powf(input_db / 20.0) as f32;
        let buffer = Arc::new(AudioBuffer::from_interleaved_stereo(RATE, vec![level; FRAMES * 2]));
        let (mut controller, mut mixer) = engine(EngineConfig::new(RATE, 2));
        let effects = previewed(&[Effect::new(effect)]);
        // (Lowered behind the effects, as the output ends at 0 dB.)
        controller.play(VoiceParams { effects, trim: 0.05, ..VoiceParams::new(buffer) }).unwrap();
        let mut out = vec![0.0; FRAMES * 2 - 1000];
        out.chunks_mut(512).for_each(|part| mixer.process(part));
        20.0 * (f64::from(*out.last().unwrap()) / 0.05).log10()
    }

    #[test]
    fn the_curve_of_a_compressor_and_a_limiter_is_what_the_engine_does() {
        let compressor = |threshold_db, ratio, gain_db| Compressor {
            threshold_db,
            ratio,
            gain_db,
            attack: 0.001,
            ..Compressor::default()
        };
        for own in [compressor(-20.0, 4.0, 4.0), compressor(-40.0, 20.0, 0.0), compressor(-6.0, 1.5, 12.0)]
            .into_iter()
            .flat_map(|own| [6.0, 0.0, 24.0].map(|knee_db| Compressor { knee_db, ..own.clone() }))
            .flat_map(|own| [own.clone(), Compressor { dry: 0.8, wet: 0.5, ..own }])
        {
            for around in [-15.0, -11.0, -3.0, -2.0, 0.0, 1.0, 3.0, 5.0] {
                let input = own.threshold_db + around;
                let (drawn, played) =
                    (own.output_db(input), settled_db(EffectKind::Compressor(own.clone()), input));
                assert!((drawn - played).abs() < 0.02, "{own:?} at {input}: {drawn} and {played}");
            }
        }
        let limiter = Limiter { ceiling_db: -9.0, ..Limiter::default() };
        for input in [-30.0, -9.5, -9.0, -3.0, 0.0] {
            let (drawn, played) = (limiter.output_db(input), settled_db(EffectKind::Limiter(limiter), input));
            assert!((drawn - played).abs() < 0.02, "{limiter:?} at {input}: {drawn} and {played}");
        }
    }

    /// How loud (dB) a level comes out of the engine that stays at `input_db` after half a second at `before_db`.
    fn settled_after_db(effect: EffectKind, before_db: f64, input_db: f64) -> f64 {
        let level = |db: f64| 10f64.powf(db / 20.0) as f32;
        let mut samples = vec![level(before_db); FRAMES];
        samples.resize(FRAMES * 4, level(input_db));
        let buffer = Arc::new(AudioBuffer::from_interleaved_stereo(RATE, samples));
        let (mut controller, mut mixer) = engine(EngineConfig::new(RATE, 2));
        let effects = previewed(&[Effect::new(effect)]);
        controller.play(VoiceParams { effects, ..VoiceParams::new(buffer) }).unwrap();
        let mut out = vec![0.0; FRAMES * 4 - 1000];
        out.chunks_mut(512).for_each(|part| mixer.process(part));
        (20.0 * f64::from(*out.last().unwrap()).log10()).max(jq_show::SILENCE_DB)
    }

    /// Both ways: what was open stays so for longer than what was closed takes to open.
    #[test]
    fn the_curve_of_a_gate_is_what_the_engine_does() {
        assert_eq!(Gate::HYSTERESIS_DB, f64::from(jq_engine::GATE_HYSTERESIS_DB));
        assert!(jq_show::EffectValue::Range.is_silent_at(f64::from(-jq_engine::GATE_SILENCE_DB)));
        let base = Gate { hold: 0.02, release: 0.1, ..Gate::default() };
        let gates = [
            base.clone(),
            Gate { threshold_db: -20.0, range_db: -80.0, ..base.clone() },
            Gate { threshold_db: -30.0, range_db: -12.0, dry: 0.3, wet: 0.7, ..base.clone() },
            Gate { range_db: 0.0, ..base.clone() },
            Gate { mode: jq_show::GateMode::Exp2, range_db: -80.0, ..base.clone() },
            Gate { mode: jq_show::GateMode::Exp3, range_db: -25.0, dry: 0.1, ..base.clone() },
            Gate { mode: jq_show::GateMode::Exp4, ..base },
        ];
        for own in gates {
            for around in [-20.0, -4.5, -3.5, -0.5, 0.5, 15.0] {
                let input = own.threshold_db + around;
                for (open, before) in [(true, -6.0), (false, -100.0)] {
                    let drawn = own.output_db(input, open);
                    let played = settled_after_db(EffectKind::Gate(own.clone()), before, input);
                    assert!((drawn - played).abs() < 0.02, "{own:?} at {input}: {drawn} and {played}");
                }
            }
        }
    }

    /// Sample by sample, without noise and crackle.
    #[test]
    fn the_curve_of_a_drive_is_what_the_engine_does() {
        let sine: Vec<_> =
            (0..FRAMES).map(|i| (TAU * 750.0 * i as f64 / f64::from(RATE)).sin() * 0.9).collect();
        for (drive, bit_depth, dry, wet) in [
            (0.0, 16.0, 0.0, 1.0),
            (0.05, 16.0, 0.0, 1.0),
            (0.4, 16.0, 0.0, 1.0),
            (0.7, 16.0, 0.3, 0.6),
            (1.0, 16.0, 0.0, 1.0),
            (0.0, 3.0, 0.0, 1.0),
            (0.0, 5.0, 0.2, 0.7),
            (0.4, 10.0, 0.0, 1.0),
        ] {
            let lofi = Lofi { drive, bit_depth, dry, wet, ..Lofi::default() };
            let samples = sine.iter().flat_map(|&sample| [sample as f32; 2]).collect();
            let buffer = Arc::new(AudioBuffer::from_interleaved_stereo(RATE, samples));
            let (mut controller, mut mixer) = engine(EngineConfig::new(RATE, 2));
            let effects = previewed(&[Effect::new(EffectKind::Lofi(lofi))]);
            controller.play(VoiceParams { effects, trim: 0.5, ..VoiceParams::new(buffer) }).unwrap();
            let mut out = vec![0.0; FRAMES * 2];
            out.chunks_mut(512).for_each(|part| mixer.process(part));
            let last = FRAMES / 2..FRAMES;
            let played: Vec<_> =
                out.as_chunks::<2>().0[last.clone()].iter().map(|[left, _]| f64::from(*left) * 2.0).collect();
            let drawn: Vec<_> = sine[last].iter().map(|&input| lofi.output(input)).collect();
            let middle = |all: &[f64]| all.iter().sum::<f64>() / all.len() as f64;
            assert!(middle(&played).abs() < 1e-3, "{lofi:?}: {}", middle(&played));
            let shifted = middle(&drawn);
            for (played, drawn) in played[1..].iter().zip(drawn.windows(2)) {
                // (It goes by the way from sample to sample, and what takes the DC away turns the rest a little.)
                let (from, to) = (drawn[0].min(drawn[1]) - shifted, drawn[0].max(drawn[1]) - shifted);
                assert!(
                    (from - 0.015..to + 0.015).contains(played),
                    "{lofi:?}: {from} to {to}, not {played}"
                );
            }
        }
    }

    /// Of each echo its time, how loud it is on both sides, and how dull.
    #[test]
    fn the_echoes_of_a_delay_come_as_they_are_drawn() {
        for (ping_pong, high_cut, dry, wet) in
            [(false, 4000.0, 1.0, 0.6), (true, 4000.0, 0.4, 1.0), (false, 20_000.0, 0.0, 1.0)]
        {
            let delay = Delay { time: 0.1, feedback: 0.6, high_cut, ping_pong, dry, wet };
            let heard = click_through_both(&[Effect::new(EffectKind::Delay(delay))]);
            assert!((f64::from(heard[0][0] / CLICK) - dry).abs() < 1e-3);
            for echo in delay.echoes().take(6) {
                let at = (echo.at * f64::from(RATE)).round() as usize;
                assert!(heard[at - 100..at].iter().all(|frame| *frame == [0.0; 2]) || at > 4800, "{echo:?}");
                for (side, drawn) in echo.sides.into_iter().enumerate() {
                    let part: Vec<f32> = heard[at - 5..at + 2000].iter().map(|frame| frame[side]).collect();
                    let level = |freq| 10f64.powf(level_db(&part, freq) / 20.0);
                    let (low, high) = (level(30.0), level(jq_show::TREBLE));
                    assert!((low - drawn).abs() < 0.01, "{echo:?}: {low}");
                    assert!((high - drawn * echo.treble).abs() < 0.01, "{echo:?}: {high}");
                }
            }
        }
        assert_eq!(Delay { feedback: 0.0, ..Delay::default() }.echoes().count(), 1);
    }

    #[test]
    fn a_stereo_does_with_the_sides_what_it_is_set_to() {
        use jq_show::Stereo;
        let same = Stereo::default();
        for (stereo, heard) in [
            (same, [0.5, 0.25]),
            (Stereo { source: StereoSource::Left, ..same }, [0.5, 0.5]),
            (Stereo { source: StereoSource::Right, ..same }, [0.25, 0.25]),
            (Stereo { swap: true, ..same }, [0.25, 0.5]),
            (Stereo { invert_left: true, ..same }, [-0.5, 0.25]),
            (Stereo { invert_right: true, ..same }, [0.5, -0.25]),
            (Stereo { swap: true, invert_right: true, ..same }, [0.25, -0.5]),
            (Stereo { width: 0.0, ..same }, [0.375; 2]),
            (Stereo { width: 2.0, ..same }, [0.625, 0.125]),
        ] {
            let buffer = Arc::new(AudioBuffer::from_interleaved_stereo(RATE, [0.5, 0.25].repeat(100)));
            let (mut controller, mut mixer) = engine(EngineConfig::new(RATE, 2));
            let effects = previewed(&[Effect::new(EffectKind::Stereo(stereo))]);
            controller.play(VoiceParams { effects, ..VoiceParams::new(buffer) }).unwrap();
            let mut out = [0.0; 20];
            mixer.process(&mut out);
            assert_eq!(out[18..], heard, "{stereo:?}");
        }
    }

    /// The time a frequency takes to fall by 60 dB, by how it falls over a while.
    #[test]
    fn a_reverb_decays_as_it_is_drawn() {
        for (decay, size, damping) in [(1.5, 0.5, 0.7), (2.5, 1.0, 0.4), (1.0, 0.2, 0.0), (0.6, 0.1, 0.5)] {
            let (pre_delay, dry, wet) = (0.05, 0.0, 1.0);
            let reverb = Reverb { decay, size, damping, pre_delay, dry, wet, ..Reverb::default() };
            let heard = click_through(&[Effect::new(EffectKind::Reverb(reverb))]);
            assert!(heard[..2400].iter().all(|sample| *sample == 0.0), "the pre-delay");
            for (freq, wide) in [(60.0, 0.02), (500.0, 0.005), (2000.0, 0.005), (jq_show::TREBLE, 0.005)] {
                let drawn = reverb.decay_at(freq);
                // Many frequencies about it, as each by itself comes and goes; in the bass there are fewer.
                let level = |from: f64| {
                    let part = &heard[(from * f64::from(RATE)) as usize..][..4800];
                    let power = (-20..20).map(|i| level_db(part, freq * (1.0 + f64::from(i) * wide)));
                    10.0 * (power.map(|db| 10f64.powf(db / 10.0)).sum::<f64>()).log10()
                };
                let (first, span) = (0.15, (drawn * 0.5).min(0.7));
                let played = 60.0 * span / (level(first) - level(first + span));
                assert!((played / drawn - 1.0).abs() < 0.15, "{reverb:?} at {freq}: {drawn} and {played}");
            }
        }
    }

    #[test]
    fn a_reverb_is_cut_as_it_is_drawn() {
        let open = Reverb { pre_delay: 0.0, dry: 0.0, wet: 1.0, ..Reverb::default() };
        let cut = Reverb { low_cut: 300.0, high_cut: 5000.0, ..open };
        let of = |reverb: &Reverb| click_through(&[Effect::new(EffectKind::Reverb(*reverb))]);
        let (all, left) = (of(&open), of(&cut));
        for freq in [100.0, 300.0, 1000.0, 5000.0, jq_show::TREBLE] {
            let (drawn, heard) = (cut.cut_at(freq), level_db(&left, freq) - level_db(&all, freq));
            assert!((20.0 * drawn.log10() - heard).abs() < 0.5, "{freq}: {drawn} and {heard} dB");
            assert_eq!(open.cut_at(freq), 1.0);
        }
    }

    #[test]
    fn a_chain_reaches_the_engine_as_it_is_set() {
        let [mut on, mut off] = [0, 1].map(|_| {
            Effect::new(EffectKind::Eq(Equalizer {
                bands: vec![EqBand { shape: jq_show::BandShape::HighCut, freq: 200.0, ..EqBand::default() }],
                ..Equalizer::default()
            }))
        });
        (on.off, off.off) = (false, true);
        let given = previewed(&[on, off.clone()]);
        assert_eq!([given[0].on, given[1].on], [true, false]);
        assert!(given[0].id != given[1].id && given[0].settings == given[1].settings);
        assert_eq!(previewed(&[off.clone()])[0], given[1], "the same id each time");
        assert!(level_db(&click_through(&[off]), 9000.0).abs() < 0.01);
    }
}
