//! An effect of any kind and values while whatever can be done to it is done, on a sound that only swells and sinks:
//! whatever is heard as a step is a click.

use super::effects::{Dice, effect, room};
use super::*;

/// The most the level may change from one frame to the next: a blend of 10 ms and more, of a few times the sound.
const STEP: f32 = 0.01;

/// A number from `from` to `to`, often exactly one of them.
fn between(dice: &mut Dice, from: f32, to: f32) -> f32 {
    match dice.roll(5) {
        0 => from,
        1 => to,
        _ => from + (to - from) * dice.roll(1000) as f32 / 1000.0,
    }
}

fn hz(dice: &mut Dice) -> f32 {
    20.0 * 1000.0_f32.powf(between(dice, 0.0, 1.0))
}

/// One of the `kind`, 0 … 7, that neither makes the sound much louder nor has steps of its own.
fn settings(dice: &mut Dice, kind: u32) -> EffectSettings {
    let mut any = |from, to| between(dice, from, to);
    let (attack, hold, release) = (any(0.003, 0.2), any(0.01, 0.2), any(0.03, 1.0));
    let (threshold_db, share) = (any(-40.0, 0.0), any(0.0, 1.0));
    let (dry, wet) = (any(0.0, 1.0), any(0.0, 1.0));
    let key = [Key::Own, Key::Own, Key::Bus(0), Key::Bus(1), Key::Nothing][dice.roll(5) as usize];
    let detector = DetectorSettings { low_cut: 20.0, high_cut: hz(dice), key };
    let kind = match kind {
        0 => EffectKind::Eq(std::array::from_fn(|i| {
            let order = 1 + dice.roll(MAX_ORDER);
            let shape = [
                BandShape::Bell,
                BandShape::Notch,
                BandShape::LowShelf,
                BandShape::HighShelf,
                BandShape::LowCut(order),
                BandShape::HighCut(order),
            ][dice.roll(6) as usize];
            let (freq, gain_db, q) = (hz(dice), between(dice, -12.0, 0.0), between(dice, 0.1, 1.0));
            (i < 3 && dice.roll(4) > 0).then_some(Band { shape, freq, gain_db, q })
        })),
        1 => EffectKind::Delay {
            time: between(dice, 0.01, 1.1),
            feedback: share * 0.5,
            high_cut: hz(dice),
            ping_pong: dice.roll(2) == 0,
        },
        2 => {
            let (decay, pre_delay) = (between(dice, 0.2, 5.0), between(dice, 0.0, 0.2));
            room([decay, pre_delay, share, between(dice, 0.0, 0.95)])
        }
        3 => EffectKind::Compressor {
            threshold_db,
            ratio: 1.0 + share * 19.0,
            knee_db: between(dice, 0.0, 24.0),
            attack,
            release,
            gain_db: 0.0,
            detector,
        },
        4 => EffectKind::Gate {
            // (Not by the dice, which the other effects go by as well.)
            mode: if share < 0.5 {
                GateMode::Gate
            } else {
                GateMode::Expander(2 + (share * 10.0) as u32 % 3)
            },
            threshold_db,
            range_db: share * -80.0,
            attack,
            hold,
            release,
            detector,
        },
        5 => EffectKind::Lofi {
            drive: share,
            bit_depth: FULL_BIT_DEPTH,
            sample_rate: FULL_SAMPLE_RATE,
            noise: 0.0,
            crackle: 0.0,
        },
        6 => EffectKind::Limiter { ceiling_db: threshold_db * 0.6, release },
        _ => {
            let invert = [dice.roll(2) == 0, dice.roll(2) == 0];
            let choices = StereoChoices { source: StereoSource::Both, swap: dice.roll(2) == 0, invert };
            EffectKind::Stereo { width: share * 2.0, choices }
        }
    };
    kind.mixed(dry, wet)
}

fn swelling() -> Arc<AudioBuffer> {
    let level = |i: usize| 0.25 + 0.1 * (i as f32 * 0.002).sin();
    let samples = (0..HZ as usize * 5).flat_map(|i| [level(i), level(i) * 0.8]).collect();
    Arc::new(AudioBuffer::from_interleaved_stereo(HZ, samples))
}

fn storm(sound: &Arc<AudioBuffer>, seed: u32, kind: u32, on_bus: bool) {
    let mut dice = Dice(seed * 7919);
    let (mut ctl, mut mix) = setup_hz(0);
    ctl.set_matrix(pairs(1));
    let mut p = VoiceParams::new(sound.clone());
    (p.fade_in_frames, p.end, p.end_blend_frames) = (2000, Some(HZ as usize * 2), 2000);
    p.out = VoiceOut::Busses(Sends::to(0, 0.5));
    let mut chain = vec![effect(1, settings(&mut dice, kind))];
    let voice = ctl.play(p).unwrap();
    let target = if on_bus { EffectTarget::Bus(0) } else { EffectTarget::Voice(voice) };
    ctl.set_effects(target, &chain).unwrap();
    let (mut last, mut paused) = ([0.0; 2], false);
    for step in 0..200 {
        for _ in 0..dice.roll(4) {
            let again = settings(&mut dice, kind);
            let parts =
                [EffectPart::On, EffectPart::Dry, EffectPart::Time, EffectPart::Size, EffectPart::Threshold];
            let parts: EffectParts = parts.into_iter().filter(|_| dice.roll(2) == 0).collect();
            let time = Duration::from_millis(u64::from(20 + dice.roll(500)));
            let steps = [EffectMove { effect: EffectId(1), parts, time, curve: Curve::S }];
            match (dice.roll(10), &mut chain[..]) {
                (0, _) => {
                    paused = !paused;
                    if paused { ctl.pause(voice) } else { ctl.resume(voice) }
                }
                // (Paused, the sides, a switch and another chain are there at once.)
                (1..4, [one]) if !paused || kind < 7 => {
                    one.settings = again;
                    ctl.set_effects(target, &chain)
                }
                (_, _) if paused => Ok(()),
                (4, [one]) => {
                    one.on = !one.on;
                    ctl.set_effects(target, &chain)
                }
                (5, _) => {
                    chain = if chain.is_empty() { vec![effect(1, again)] } else { Vec::new() };
                    ctl.set_effects(target, &chain)
                }
                (6 | 7, [one]) => {
                    (one.on, one.settings) = (dice.roll(2) == 0, again);
                    ctl.fade_effects(target, &chain, &steps)
                }
                (8, _) => ctl.hold_effect(target, EffectId(1), parts, dice.roll(2) == 0),
                (9, _) => ctl.freeze_effect(target, EffectId(1), parts),
                _ => Ok(()),
            }
            .unwrap();
        }
        let mut out = vec![0.0; (1 + dice.roll(1200) as usize) * 2];
        mix.process(&mut out);
        for now in out.as_chunks::<2>().0 {
            let jumps = (0..2).any(|side| (now[side] - last[side]).abs() > STEP);
            assert!(!jumps, "kind {kind}, storm {seed}, bus {on_bus}, step {step}: {last:?} to {now:?}");
            last = *now;
        }
        ctl.poll_events().for_each(drop);
    }
}

#[test]
fn whatever_is_done_to_an_effect_never_clicks() {
    let sound = swelling();
    for kind in 0..8 {
        for seed in 1..=40 {
            storm(&sound, seed, kind, seed % 2 == 0);
        }
    }
}
