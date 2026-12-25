//! No effect leaves a gap or a dip in what plays when it is blended in or out, or its levels are crossed, whether at a
//! switch or slowly by an effect cue.

use super::effects::{Dice, bell, compressor, effect, room};
use super::*;

/// Noise that is the same on both sides, as loud all along.
fn noise(seconds: f32) -> Arc<AudioBuffer> {
    let mut dice = Dice(77);
    let samples = (0..(seconds * HZ as f32) as usize).flat_map(|_| [dice.roll(20_001) as f32 / 1e5 - 0.1; 2]);
    Arc::new(AudioBuffer::from_interleaved_stereo(HZ, samples.collect()))
}

fn off(params: &EffectParams) -> EffectParams {
    EffectParams { on: false, ..*params }
}

/// How the parts of all effects of `chain` go to their values, together.
fn moves(chain: &[EffectParams], parts: &[EffectPart], ms: u64) -> Vec<EffectMove> {
    let step = |effect: &EffectParams| EffectMove {
        effect: effect.id,
        parts: parts.iter().copied().collect(),
        time: Duration::from_millis(ms),
        curve: Curve::LINEAR,
    };
    chain.iter().map(step).collect()
}

/// What is heard on the left of noise with the effects `before`, which go to `after` a second in, by a switch or as
/// `moves` say.
fn heard(on_bus: bool, before: &[EffectParams], after: &[EffectParams], moves: &[EffectMove]) -> Vec<f32> {
    let (mut ctl, mut mix) = setup_hz(0);
    ctl.set_matrix(pairs(1));
    let mut p = VoiceParams::new(noise(6.0));
    p.out = VoiceOut::Busses(Sends::to(0, 1.0));
    if !on_bus {
        p.effects = before.to_vec();
    }
    let voice = ctl.play(p).unwrap();
    let target = if on_bus { EffectTarget::Bus(0) } else { EffectTarget::Voice(voice) };
    ctl.set_effects(target, before).unwrap();
    let mut heard = left(&mut mix, HZ as usize);
    ctl.fade_effects(target, after, moves).unwrap();
    heard.extend(left(&mut mix, 4 * HZ as usize));
    heard
}

/// By how much (dB) the quietest 30 ms lie below the quieter of what was before and what comes of it.
fn dip(heard: &[f32]) -> f32 {
    let second = HZ as usize;
    let steady = rms(&heard[second / 2..second]).min(rms(&heard[heard.len() - second..]));
    let levels = heard[second / 2..].windows(1440).step_by(240).map(rms);
    20.0 * (levels.fold(f32::MAX, f32::min) / steady).log10()
}

#[test]
fn nothing_that_is_blended_in_or_out_leaves_a_gap() {
    let hall = |levels: (f32, f32)| effect(1, room([1.2, 0.15, 1.0, 0.5]).mixed(levels.0, levels.1));
    let echo = |ping_pong, levels: (f32, f32)| {
        let kind = EffectKind::Delay { time: 0.3, feedback: 0.4, tone: 9000.0, ping_pong };
        effect(2, kind.mixed(levels.0, levels.1))
    };
    let (eq, press) = (effect(3, bell(900.0, 9.0)), effect(4, compressor(-30.0)));
    let chains: Vec<(Vec<EffectParams>, bool)> = vec![
        (vec![hall((0.0, 1.0))], true),
        (vec![hall((1.0, 0.3))], false),
        (vec![hall((0.0, 0.4))], false),
        (vec![echo(false, (0.0, 1.0))], true),
        (vec![echo(true, (0.0, 1.0))], false),
        (vec![eq, hall((0.0, 1.0)), press], false),
        (vec![press, echo(false, (0.0, 1.0)), hall((0.0, 1.0))], false),
        (vec![hall((0.0, 1.0)), echo(false, (0.0, 1.0)), eq], true),
    ];
    let check = |name: &str, most: f32, heard: Vec<f32>| {
        let dip = dip(&heard);
        assert!(dip > -most, "{name}: {dip} dB");
    };
    for (i, (chain, everywhere)) in chains.iter().enumerate() {
        let silent: Vec<_> = chain.iter().map(off).collect();
        // (A delay still has what a room before it gave.)
        let most = if chain.len() == 1 { 1.0 } else { 3.0 };
        for on_bus in [true, false].into_iter().take(1 + usize::from(*everywhere)) {
            check(&format!("{i} on a bus {on_bus}, added"), most, heard(on_bus, &[], chain, &[]));
            check(&format!("{i} on a bus {on_bus}, switched on"), most, heard(on_bus, &silent, chain, &[]));
            for ms in [20, 400, 2000] {
                let on = moves(chain, &[EffectPart::On], ms);
                check(
                    &format!("{i} on a bus {on_bus}, in {ms} ms"),
                    most,
                    heard(on_bus, &silent, chain, &on),
                );
            }
            let out = moves(chain, &[EffectPart::On], 400);
            check(&format!("{i} on a bus {on_bus}, out"), most, heard(on_bus, chain, &silent, &out));
        }
    }
    let levels = [EffectPart::Dry, EffectPart::Wet];
    for of in [&hall as &dyn Fn((f32, f32)) -> EffectParams, &|levels| echo(false, levels)] {
        let (dry, wet) = ([of((1.0, 0.0))], [of((0.0, 1.0))]);
        for ms in [20, 400, 2000] {
            check(&format!("crossed in {ms} ms"), 1.0, heard(false, &dry, &wet, &moves(&wet, &levels, ms)));
            check(&format!("back in {ms} ms"), 1.0, heard(true, &wet, &dry, &moves(&dry, &levels, ms)));
        }
    }
    for (from, to) in [(0.0, 1.0), (1.0, 0.0)] {
        for ms in [20, 2000] {
            let of = |size| [effect(1, room([1.2, 0.02, size, 0.5]).into())];
            let size = moves(&of(to), &[EffectPart::Size], ms);
            // (For 50 ms the lines are read at two places, which do not add up wave by wave.)
            check(&format!("size to {to} in {ms} ms"), 3.5, heard(false, &of(from), &of(to), &size));
            let of = |decay| [effect(1, room([0.3 + 5.0 * decay, 0.02, 0.5, 0.5]).into())];
            let decay = moves(&of(to), &[EffectPart::Decay], ms);
            check(&format!("decay to {to} in {ms} ms"), 2.5, heard(false, &of(from), &of(to), &decay));
        }
    }
}

/// While nothing of the room is there yet, the signal stays exactly as it is.
#[test]
fn the_signal_waits_for_the_room() {
    let hall = [effect(1, room([2.0, 0.2, 0.5, 0.5]).into())];
    let (with, without) = (heard(true, &[off(&hall[0])], &hall, &[]), heard(true, &[], &[], &[]));
    let (start, there) = (HZ as usize, HZ as usize + 9600);
    assert_eq!(with[..there], without[..there]);
    let last = 4 * HZ as usize;
    let alike = with[last..].iter().zip(&without[last..]).map(|(a, b)| a * b).sum::<f32>();
    assert!(alike.abs() < 0.05 * without[last..].iter().map(|s| s * s).sum::<f32>(), "gone in the end");
    // One that is there from the start has its pre-delay.
    let first = |on_bus| {
        let (mut ctl, mut mix) = setup_hz(0);
        ctl.set_matrix(pairs(1));
        let mut p = VoiceParams::new(noise(1.0));
        p.out = VoiceOut::Busses(Sends::to(0, 1.0));
        if on_bus {
            ctl.set_effects(EffectTarget::Bus(0), &hall).unwrap();
            // (Also when it was switched on while nothing played.)
            left(&mut mix, 100);
        } else {
            p.effects = hall.to_vec();
        }
        ctl.play(p).unwrap();
        left(&mut mix, start).iter().position(|&s| s != 0.0)
    };
    assert!(first(true).unwrap() > 9600 && first(true) == first(false));
}
