//! All kinds of effects at once, in chains of any order that go by each other's busses, while whatever can be done to
//! them is done: what goes for each by itself has to go for all of them together.

use super::effects::{Dice, room};
use super::*;

const BUSSES: usize = 3;

/// What there is in a storm.
#[derive(Clone, Copy)]
struct Weather {
    seed: u32,
    rate: u32,
    /// Sounds end, are paused and stopped, and everything is silenced at once.
    gaps: bool,
    /// Effects that go on by themselves, whatever they hear: noise, and the sway of a room. They go on from where they were
    /// when they were heard last, which is up to the end of a block.
    restless: bool,
}

/// A number from `from` to `to`; now and then exactly one of them.
fn between(dice: &mut Dice, [from, to]: [f32; 2]) -> f32 {
    match dice.roll(10) {
        0 => from,
        1 => to,
        _ => from + (to - from) * dice.roll(1000) as f32 / 1000.0,
    }
}

fn detector(dice: &mut Dice) -> DetectorSettings {
    let key = match dice.roll(6) {
        slot @ 0..3 => Key::Bus(slot as usize),
        3 => Key::Nothing,
        _ => Key::Own,
    };
    let (low_cut, high_cut) = if dice.roll(2) == 0 { (20.0, 20_000.0) } else { (120.0, 5000.0) };
    DetectorSettings { low_cut, high_cut, key }
}

fn any_settings(dice: &mut Dice, restless: bool) -> EffectSettings {
    let mut unit = |range| between(dice, range);
    let some = [unit([0.0, 1.0]), unit([0.0, 1.0]), unit([0.0, 1.0])];
    let (short, long) = (unit([0.01, 0.2]), unit([0.02, 1.0]));
    let (dry, wet) = (unit([0.0, 1.0]), unit([0.0, 1.0]));
    let hiss = if restless { [unit([0.0, 1.0]), unit([0.0, 1.0])] } else { [0.0; 2] };
    let kind = match dice.roll(if restless { 8 } else { 7 }) {
        0 => {
            let shapes = [
                BandShape::Bell,
                BandShape::Notch,
                BandShape::LowShelf,
                BandShape::HighShelf,
                BandShape::LowCut(2),
                BandShape::HighCut(5),
            ];
            let band = |dice: &mut Dice| Band {
                shape: shapes[dice.roll(6) as usize],
                freq: 20.0 * 1000.0_f32.powf(between(dice, [0.0, 1.0])),
                gain_db: between(dice, [-18.0, 9.0]),
                q: between(dice, [0.1, 4.0]),
            };
            EffectKind::Eq(std::array::from_fn(|_| (dice.roll(3) == 0).then(|| band(dice))))
        }
        1 => EffectKind::Delay {
            time: long,
            feedback: some[0] * 0.8,
            high_cut: between(dice, [1000.0, 20_000.0]),
            ping_pong: dice.roll(2) == 0,
        },
        2 => EffectKind::Compressor {
            threshold_db: some[0] * -60.0,
            ratio: 1.0 + some[1] * 19.0,
            knee_db: some[2] * 24.0,
            attack: short,
            release: long,
            gain_db: some[2] * 6.0,
            detector: detector(dice),
        },
        3 => EffectKind::Gate {
            mode: [GateMode::Gate, GateMode::Expander(2), GateMode::Expander(4)][(some[2] * 2.9) as usize],
            threshold_db: some[0] * -60.0,
            range_db: some[1] * -80.0,
            attack: short,
            hold: short,
            release: long,
            detector: detector(dice),
        },
        4 => EffectKind::Lofi {
            drive: some[0],
            bit_depth: 3.0 + some[1] * 13.0,
            sample_rate: 1000.0 + some[2] * 39_000.0,
            noise: hiss[0],
            crackle: hiss[1],
        },
        5 => EffectKind::Limiter { ceiling_db: some[0] * -24.0, release: short },
        6 => {
            let source = [StereoSource::Both, StereoSource::Left, StereoSource::Right][dice.roll(3) as usize];
            let choices = StereoChoices {
                source,
                swap: dice.roll(2) == 0,
                invert: [dice.roll(2) == 0, dice.roll(2) == 0],
            };
            EffectKind::Stereo { width: some[0] * 2.0, choices }
        }
        _ => room([0.2 + long, short, some[0], some[1] * 0.9]),
    };
    kind.mixed(dry, wet)
}

fn any_chain(dice: &mut Dice, restless: bool) -> Vec<EffectParams> {
    let count = dice.roll(MAX_EFFECTS as u32 + 1);
    (0..count)
        .map(|id| EffectParams {
            id: EffectId(u64::from(id)),
            on: dice.roll(4) > 0,
            settings: any_settings(dice, restless),
        })
        .collect()
}

/// Another state of `chain`: values, switches, effects gone, new or in another place.
fn change(dice: &mut Dice, chain: &mut Vec<EffectParams>, restless: bool) {
    for _ in 0..1 + dice.roll(4) {
        let at = dice.roll(chain.len().max(1) as u32) as usize;
        match dice.roll(6) {
            0 if !chain.is_empty() => {
                chain.remove(at);
            }
            1 if !chain.is_empty() => chain.rotate_left(at),
            2 if chain.len() < MAX_EFFECTS => {
                let id = EffectId(u64::from(100 + dice.roll(1000)));
                chain.insert(at, EffectParams { id, on: true, settings: any_settings(dice, restless) });
            }
            3 if !chain.is_empty() => chain[at].on = !chain[at].on,
            _ if !chain.is_empty() => {
                // (Of the same kind if one comes up soon.)
                let same = |settings: &EffectSettings| {
                    std::mem::discriminant(&settings.kind) == std::mem::discriminant(&chain[at].settings.kind)
                };
                if let Some(settings) = (0..20).map(|_| any_settings(dice, restless)).find(same) {
                    chain[at].settings = settings;
                }
            }
            _ => {}
        }
    }
}

fn any_moves(dice: &mut Dice, chain: &[EffectParams]) -> Vec<EffectMove> {
    let parts = [
        EffectPart::On,
        EffectPart::Dry,
        EffectPart::Wet,
        EffectPart::Time,
        EffectPart::PreDelay,
        EffectPart::Threshold,
        EffectPart::BandFreq(0),
        EffectPart::BandGain(1),
        EffectPart::Width,
        EffectPart::SampleRate,
    ];
    let parts = |dice: &mut Dice| parts.into_iter().filter(|_| dice.roll(2) == 0).collect();
    chain
        .iter()
        .map(|effect| EffectMove {
            effect: effect.id,
            parts: parts(dice),
            time: Duration::from_millis(u64::from(dice.roll(400))),
            curve: if dice.roll(2) == 0 { Curve::S } else { Curve::LINEAR },
        })
        .collect()
}

/// Noise, on both sides, on one, or the same on both.
fn sound(dice: &mut Dice, Weather { rate, gaps, .. }: Weather) -> Arc<AudioBuffer> {
    let sides = dice.roll(4);
    let frames = (if gaps { rate / 10 + dice.roll(rate) } else { rate * 4 }) as usize;
    let samples = (0..frames).flat_map(|i| {
        let on = if gaps && (i / (rate as usize / 8)) % 3 == 2 { 0.0 } else { 0.5 };
        let mut noise = || (dice.roll(2001) as f32 / 1000.0 - 1.0) * on;
        let (left, right) = (noise(), noise());
        match sides {
            0 => [left, 0.0],
            1 => [0.0, right],
            2 => [left; 2],
            _ => [left, right],
        }
    });
    Arc::new(AudioBuffer::from_interleaved_stereo(rate, samples.collect()))
}

/// What is heard, in callbacks of random lengths if `cut`.
fn storm(weather: Weather, cut: bool) -> Vec<f32> {
    let Weather { seed, rate, gaps, restless } = weather;
    let mut dice = Dice(seed * 7919);
    let mut lengths = cut.then(|| Dice(seed * 104_729));
    let (mut ctl, mut mix) =
        engine(EngineConfig { stretchers: 1, max_voices: 8, ..EngineConfig::new(rate, BUSSES * 2) });
    ctl.set_matrix(pairs(BUSSES));
    let mut chains: Vec<(EffectTarget, Vec<EffectParams>)> =
        (0..BUSSES).map(|slot| (EffectTarget::Bus(slot), Vec::new())).collect();
    let mut heard = Vec::new();
    let mut out = vec![0.0; rate as usize * BUSSES * 2];
    for step in 0..40 {
        if step % 4 == 0 {
            let mut p = VoiceParams::new(sound(&mut dice, weather));
            p.out = VoiceOut::Busses(Sends::to(dice.roll(BUSSES as u32) as usize, 0.7));
            p.effects = any_chain(&mut dice, restless);
            let chain = p.effects.clone();
            if let Ok(id) = ctl.play(p) {
                chains.push((EffectTarget::Voice(id), chain));
            }
        }
        for _ in 0..3 {
            // The busses and the newest voices.
            let recent = chains.len().saturating_sub(3).max(BUSSES);
            let among = [dice.roll(BUSSES as u32) as usize, recent + dice.roll(3) as usize];
            let Some((target, chain)) = chains.get_mut(among[dice.roll(2) as usize]) else { continue };
            let voice = if let EffectTarget::Voice(id) = *target { Some(id) } else { None };
            let effect = EffectId(u64::from(dice.roll(8)));
            let parts = [EffectPart::On, EffectPart::Dry, EffectPart::Time].into_iter().collect();
            match (dice.roll(if gaps { 12 } else { 8 }), voice) {
                (0..3, _) => {
                    change(&mut dice, chain, restless);
                    ctl.set_effects(*target, chain)
                }
                (3..6, _) => {
                    change(&mut dice, chain, restless);
                    let moves = any_moves(&mut dice, chain);
                    ctl.fade_effects(*target, chain, &moves)
                }
                (6, _) => ctl.hold_effect(*target, effect, parts, dice.roll(2) == 0),
                (7, _) => ctl.freeze_effect(*target, effect, parts),
                (8, Some(id)) => ctl.pause(id),
                (9, Some(id)) => ctl.resume(id),
                (10, Some(id)) if dice.roll(3) == 0 => ctl.stop(id),
                (10, None) if dice.roll(6) == 0 => ctl.stop_all(),
                (11, None) if dice.roll(6) == 0 => ctl.fade_all(Duration::from_millis(80), Curve::LINEAR),
                _ => Ok(()),
            }
            .unwrap();
        }
        let mut rest = 1 + dice.roll(rate / 10) as usize;
        while rest > 0 {
            let frames = lengths.as_mut().map_or(rest, |dice| (1 + dice.roll(900) as usize).min(rest));
            let out = &mut out[..frames * BUSSES * 2];
            let allocations = counting::allocations(|| mix.process(out));
            assert_eq!(allocations, 0, "storm {seed} at {rate} Hz");
            assert!(out.iter().all(|sample| sample.is_finite()), "storm {seed} at {rate} Hz");
            heard.extend_from_slice(out);
            rest -= frames;
        }
        ctl.poll_events().for_each(drop);
    }
    ctl.stop_all().unwrap();
    mix.process(&mut out);
    mix.process(&mut out);
    assert!(mix.active_voices() == 0 && out.iter().all(|&sample| sample == 0.0), "storm {seed} is over");
    heard
}

fn weathers(gaps: bool, restless: bool) -> impl Iterator<Item = Weather> {
    let rates = [44_100, 48_000, 96_000, 192_000];
    (1..=16).map(move |seed| Weather { seed, rate: rates[seed as usize % 4], gaps, restless })
}

/// It gives numbers, allocates nothing and ends with STOP ALL, at any rate.
#[test]
fn nothing_that_is_done_to_many_effects_gets_out_of_hand() {
    for weather in weathers(true, true) {
        assert!(rms(&storm(weather, true)) > 1e-3, "{}", weather.seed);
    }
}

#[test]
fn many_effects_do_not_hear_the_length_of_a_callback() {
    for weather in weathers(false, false) {
        let (whole, cut) = (storm(weather, false), storm(weather, true));
        let differs = whole.iter().zip(&cut).position(|(one, other)| (one - other).abs() > 1e-3);
        assert_eq!(differs, None, "storm {} at {} Hz", weather.seed, weather.rate);
    }
}
