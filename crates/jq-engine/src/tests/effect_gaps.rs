//! No effect leaves a gap or a dip in what plays when it is blended in or out, or its levels are crossed, whether at a
//! switch or slowly by an effect cue.

use super::effects::{Dice, bell, compressor, effect, gate, grit, lofi, room, stereo};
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
        let kind = EffectKind::Delay { time: 0.3, feedback: 0.4, high_cut: 9000.0, ping_pong };
        effect(2, kind.mixed(levels.0, levels.1))
    };
    let (eq, press) = (effect(3, bell(900.0, 9.0)), effect(4, compressor(-30.0)));
    // One that would take half a second to open.
    let mut slow = gate(-40.0, -80.0, Key::Own);
    slow.set(EffectPart::Attack, 0.5);
    let low = Band { shape: BandShape::HighCut(8), freq: 3700.0, gain_db: 0.0, q: 0.7 };
    let steep = EffectKind::Eq(std::array::from_fn(|i| (i == 0).then_some(low)));
    let telephone = effect(5, grit([0.0; 3], 8.0, 8000.0));
    let chains: Vec<(Vec<EffectParams>, bool)> = vec![
        (vec![hall((0.0, 1.0))], true),
        (vec![hall((1.0, 0.3))], false),
        (vec![hall((0.0, 0.4))], false),
        (vec![echo(false, (0.0, 1.0))], true),
        (vec![echo(true, (0.0, 1.0))], false),
        (vec![eq, hall((0.0, 1.0)), press], false),
        (vec![press, echo(false, (0.0, 1.0)), hall((0.0, 1.0))], false),
        (vec![hall((0.0, 1.0)), echo(false, (0.0, 1.0)), eq], true),
        (vec![effect(5, lofi([0.9, 0.9, 0.9]))], true),
        (vec![effect(5, lofi([0.5, 0.9, 0.9])), eq, press], false),
        (vec![telephone], true),
        (vec![eq, press, effect(5, grit([0.5, 0.0, 0.0], 5.0, 24_000.0))], false),
        (vec![effect(6, steep.into())], true),
        (vec![effect(6, slow)], true),
        (vec![effect(6, gate(0.0, -80.0, Key::Nothing))], true),
        (vec![eq, effect(6, slow), hall((1.0, 0.3))], false),
        (vec![effect(7, stereo(0.0, |choices| choices.swap = true))], true),
        (vec![effect(7, stereo(2.0, |choices| choices.source = StereoSource::Right))], true),
    ];
    let check = |name: &str, most: f32, heard: Vec<f32>| {
        let dip = dip(&heard);
        assert!(dip > -most, "{name}: {dip} dB");
    };
    for (i, (chain, everywhere)) in chains.iter().enumerate() {
        let silent: Vec<_> = chain.iter().map(off).collect();
        // (A delay still has what a room before it gave. What a low sample rate or a steep cut leaves of the noise is so
        // narrow that it is less even by itself: some of its 30 ms are 1.5 dB quieter.)
        let narrow = chain[0] == telephone || chain[0].settings == steep.into();
        let most = if chain.len() > 1 { 3.0 } else { 1.0 + f32::from(narrow) };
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
            let of =
                |few: f32| [effect(5, grit([0.0; 3], 16.0 - 8.0 * few, FULL_SAMPLE_RATE * 0.2f32.powf(few)))];
            let grit = moves(&of(to), &[EffectPart::BitDepth, EffectPart::SampleRate], ms);
            // (Narrow noise, as above.)
            check(
                &format!("bits and samples to {to} in {ms} ms"),
                2.0,
                heard(false, &of(from), &of(to), &grit),
            );
        }
    }
}

/// A side that is inverted passes through silence, as it and its inverse cancel. That is the one dip there is: always as
/// short as the blend of a switch, however slowly an effect cue brings it in or takes it away.
#[test]
fn an_inverted_side_is_missing_only_for_a_moment() {
    let after = [effect(1, stereo(1.0, |choices| choices.invert = [true, false]))];
    let before = [off(&after[0])];
    let on = |ms| moves(&after, &[EffectPart::On], ms);
    for (name, from, to) in [("in", &before, &after), ("out", &after, &before), ("added", &before, &after)] {
        let from = if name == "added" { &[][..] } else { from };
        for ways in [vec![], on(20), on(400), on(3000)] {
            let heard = heard(true, from, to, &ways);
            let level = rms(&heard[..HZ as usize]);
            // (One and a half milliseconds, in which noise is not by chance so quiet.)
            let quiet = heard.windows(72).filter(|part| rms(part) < 0.1 * level).count();
            assert!(quiet < 96, "{name}, {ways:?}: {quiet} frames below -20 dB");
            assert!(dip(&heard) > -3.5, "{name}, {ways:?}: {}", dip(&heard));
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

/// Rooms and echoes of which nothing but the effect is heard.
fn only_effects() -> [EffectParams; 2] {
    let echo = EffectKind::Delay { time: 0.3, feedback: 0.0, high_cut: 20_000.0, ping_pong: false };
    [effect(1, room([6.0, 0.2, 0.5, 0.2]).into()), effect(1, echo.into())]
}

/// `sound` is what is heard without the effect of `with`: none of it is in there. (Of an echo it is known what is to be
/// heard; of a room, that it has nothing in common with the sound that is made at the same time.)
fn hears_no_signal(name: &str, kind: &EffectKind, with: &[f32], sound: &[f32]) {
    if matches!(kind, EffectKind::Delay { .. }) {
        let echo = (0.3 * HZ as f32) as usize;
        let want = |i: usize| if i < echo { 0.0 } else { sound[i - echo] };
        let other = with.iter().enumerate().position(|(i, &s)| (s - want(i)).abs() > 1e-6);
        assert_eq!(other, None, "{name}: an echo alone");
        return;
    }
    assert!(rms(with) > 0.01, "{name}: a room");
    for (i, (with, sound)) in with.chunks(4800).zip(sound.chunks(4800)).enumerate() {
        let power: f32 = sound.iter().map(|s| s * s).sum();
        let alike: f32 = with.iter().zip(sound).map(|(with, sound)| with * sound).sum();
        // (Noise is never quite unlike itself.)
        assert!(alike.abs() <= 0.15 * power, "{name}: {} of the signal at {i}", alike / power);
    }
}

/// Where nothing is blended in, only the effect is heard from the first frame on: at the start of a sound, one on a bus
/// after silence, behind a jump and in a loop.
#[test]
fn nothing_of_the_signal_passes_an_effect_that_is_there_from_the_start() {
    let second = HZ as usize;
    let looped = LoopRegion { start: second / 2, end: second, repeats: Some(3), delay: second as i64 / 8 };
    let play = |on_bus: bool, effects: &[EffectParams]| {
        let (mut ctl, mut mix) = setup_hz(0);
        ctl.set_matrix(pairs(1));
        let voice = |loops: &[LoopRegion]| {
            let mut p = VoiceParams::new(noise(2.0));
            p.out = VoiceOut::Busses(Sends::to(0, 1.0));
            p.loops = loops.into();
            if !on_bus {
                p.effects = effects.to_vec();
            }
            p
        };
        if on_bus {
            ctl.set_effects(EffectTarget::Bus(0), effects).unwrap();
            left(&mut mix, 1000);
        }
        let mut heard = Vec::new();
        for (loops, jump, silence) in [(&[looped][..], None, 12), (&[], Some(1000), 1), (&[], None, 0)] {
            let id = ctl.play(voice(loops)).unwrap();
            heard.extend(left(&mut mix, second));
            if let Some(to) = jump {
                ctl.seek(id, to, 480).unwrap();
            }
            // To the end, and until the tail is gone or for only a while.
            heard.extend(left(&mut mix, 3 * second + silence * second));
        }
        heard
    };
    for effect in only_effects() {
        for on_bus in [false, true] {
            let name = format!("{:?} on a bus {on_bus}", effect.settings.kind);
            hears_no_signal(&name, &effect.settings.kind, &play(on_bus, &[effect]), &play(on_bus, &[]));
        }
    }
}

/// Nor where it was blended in, but the sound it was blended into is over: the next one has a beginning of its own.
#[test]
fn nothing_of_the_signal_passes_an_effect_blended_in_before_a_silence() {
    let second = HZ as usize;
    // Something else that rings, so that the bus does not rest.
    let ringing = effect(
        2,
        EffectKind::Delay { time: 4.0, feedback: 0.9, high_cut: 9000.0, ping_pong: false }.mixed(1.0, 0.0),
    );
    for own in only_effects() {
        for before in [second / 2, second / 2 + second] {
            // (Switched on in the sound, half a second before its end, or in the silence behind it.)
            let play = |effects: [EffectParams; 2], after: [EffectParams; 2]| {
                let (mut ctl, mut mix) = setup_hz(0);
                ctl.set_matrix(pairs(1));
                let target = EffectTarget::Bus(0);
                ctl.set_effects(target, &effects).unwrap();
                let sound = || {
                    let mut p = VoiceParams::new(noise(1.0));
                    p.out = VoiceOut::Busses(Sends::to(0, 1.0));
                    p
                };
                ctl.play(sound()).unwrap();
                left(&mut mix, before);
                ctl.set_effects(target, &after).unwrap();
                left(&mut mix, 2 * second - before);
                ctl.play(sound()).unwrap();
                left(&mut mix, second)
            };
            let (none, with) = (off(&own), own);
            let (heard, sound) =
                (play([none, ringing], [with, ringing]), play([none, ringing], [none, ringing]));
            let power: f32 = sound.iter().map(|s| s * s).sum();
            let alike: f32 = heard.iter().zip(&sound).map(|(one, other)| one * other).sum();
            assert!(alike.abs() < 0.05 * power, "{:?} {before}: {}", own.settings.kind, alike / power);
        }
    }
}
