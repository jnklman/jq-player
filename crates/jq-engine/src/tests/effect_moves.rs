//! Single values of an effect, and whether it is on, moving apart from the others, as an effect cue has them do.

use super::effects::{Dice, bell, compressor, effect, limiter, room, steepest, with_effects};
use super::*;

const ID: EffectId = EffectId(1);

/// A delay whose echoes are not heard: only the signal is, at the level `dry`.
fn dimmer(dry: f32, feedback: f32) -> EffectParams {
    effect(1, EffectKind::Delay { time: 4.0, feedback, high_cut: 20_000.0, ping_pong: false }.mixed(dry, 0.0))
}

/// It lets nothing through while it is on.
fn wall(on: bool) -> EffectParams {
    EffectParams { on, ..effect(1, EffectSettings { dry: 0.0, wet: 0.0, ..bell(1000.0, 0.0) }) }
}

fn step(parts: &[EffectPart], ms: u64, curve: Curve) -> EffectMove {
    EffectMove { effect: ID, parts: parts.iter().copied().collect(), time: Duration::from_millis(ms), curve }
}

fn dry_part() -> EffectParts {
    EffectParts::NONE.with(EffectPart::Dry)
}

/// A voice or bus with `effects` on which 1.0 plays, 50 frames in.
fn playing(on_bus: bool, effects: &[EffectParams]) -> (Controller, Mixer, EffectTarget) {
    let (mut ctl, mut mix) = setup(2);
    ctl.set_matrix(pairs(1));
    let mut p = with_effects(3500, 1.0, if on_bus { &[] } else { effects });
    p.out = VoiceOut::Busses(Sends::to(0, 1.0));
    let voice = ctl.play(p).unwrap();
    if on_bus {
        ctl.set_effects(EffectTarget::Bus(0), effects).unwrap();
    }
    assert_eq!(left(&mut mix, 50).len(), 50);
    (ctl, mix, if on_bus { EffectTarget::Bus(0) } else { EffectTarget::Voice(voice) })
}

fn told(ctl: &mut Controller) -> Vec<(EffectTarget, EffectId, EffectPart, f32)> {
    ctl.poll_events()
        .filter_map(|e| match e {
            Event::EffectFrozen { target, effect, part, value } => Some((target, effect, part, value)),
            _ => None,
        })
        .collect()
}

/// 1 falling to 0 over `frames`.
fn fall(i: usize, frames: usize) -> f32 {
    1.0 - i.min(frames) as f32 / frames as f32
}

/// As `want` says, or up to a frame ahead, as the values inside an effect are. (They move in steps of 32 frames, in which
/// the times here come out even.)
fn near(got: &[f32], want: impl Fn(usize) -> f32) -> bool {
    got.iter().enumerate().all(|(i, &sample)| {
        let (now, next) = (want(i), want(i + 1));
        (now.min(next) - 1e-3..now.max(next) + 1e-3).contains(&sample)
    })
}

#[test]
fn a_value_moves_in_its_time_beside_the_others() {
    for on_bus in [false, true] {
        let (mut ctl, mut mix, target) = playing(on_bus, &[dimmer(1.0, 0.0)]);
        ctl.fade_effects(target, &[dimmer(0.0, 0.0)], &[step(&[EffectPart::Dry], 256, Curve::LINEAR)])
            .unwrap();
        let mut heard = left(&mut mix, 64);
        // Another value of it, and the same list again.
        ctl.set_effects(target, &[dimmer(0.0, 0.5)]).unwrap();
        heard.extend(left(&mut mix, 32));
        let room = ctl.room();
        ctl.set_effects(target, &[dimmer(0.0, 0.5)]).unwrap();
        assert_eq!(ctl.room(), room);
        heard.extend(left(&mut mix, 200));
        assert!(near(&heard, |i| fall(i, 256)), "on a bus: {on_bus}: {heard:?}");
    }
}

#[test]
fn a_value_follows_its_curve() {
    let (mut ctl, mut mix, target) = playing(false, &[dimmer(1.0, 0.0)]);
    ctl.fade_effects(target, &[dimmer(0.0, 0.0)], &[step(&[EffectPart::Dry], 320, Curve::S)]).unwrap();
    let heard = left(&mut mix, 400);
    let mut want = Ramp::constant(1.0);
    want.start(0.0, 320, plain_curve(Curve::S));
    // Straight between the steps of 32 frames.
    for i in (31..400).step_by(32) {
        want.skip(32);
        assert!((heard[i] - want.value()).abs() < 1e-3, "{i}: {} for {}", heard[i], want.value());
    }
}

#[test]
fn an_effect_is_faded_in_and_out() {
    for on_bus in [false, true] {
        let (mut ctl, mut mix, target) = playing(on_bus, &[wall(false)]);
        let on = [step(&[EffectPart::On], 256, Curve::LINEAR)];
        ctl.fade_effects(target, &[wall(true)], &on).unwrap();
        let heard = left(&mut mix, 128);
        assert!(near(&heard, |i| fall(i, 256)), "{heard:?}");
        // Back from the middle.
        ctl.fade_effects(target, &[wall(false)], &on).unwrap();
        let heard = left(&mut mix, 400);
        assert!(near(&heard, |i| 1.0 - 0.5 * fall(i, 256)), "{heard:?}");
    }
}

#[test]
fn a_move_is_held_let_go_and_ended_where_it_is() {
    for on_bus in [false, true] {
        for part in [EffectPart::Dry, EffectPart::On] {
            let (from, to) = match part {
                EffectPart::On => (wall(false), wall(true)),
                _ => (dimmer(1.0, 0.0), dimmer(0.0, 0.0)),
            };
            let parts = EffectParts::NONE.with(part);
            let (mut ctl, mut mix, target) = playing(on_bus, &[from]);
            ctl.fade_effects(target, &[to], &[step(&[part], 256, Curve::LINEAR)]).unwrap();
            left(&mut mix, 64);
            ctl.hold_effect(target, ID, parts, true).unwrap();
            // The same list leaves it held.
            ctl.set_effects(target, &[to]).unwrap();
            assert!(near(&left(&mut mix, 333)[32..], |_| 0.75), "{part:?}");
            ctl.hold_effect(target, ID, parts, false).unwrap();
            assert!(near(&left(&mut mix, 64)[32..], |i| 0.75 - (i + 32) as f32 / 256.0));
            assert!(told(&mut ctl).is_empty());
            ctl.freeze_effect(target, ID, parts).unwrap();
            assert!(near(&left(&mut mix, 300)[32..], |_| 0.5));
            let told = told(&mut ctl);
            let [(of, ID, ended, value)] = told[..] else { panic!("{told:?}") };
            assert_eq!((of, ended), (target, part));
            assert!((value - 0.5).abs() < 1e-3, "{value}");
            // What was told counts as set, and anything else moves it.
            let room = ctl.room();
            let stays = if part == EffectPart::On { to } else { dimmer(value, 0.0) };
            ctl.set_effects(target, &[stays]).unwrap();
            assert_eq!(ctl.room(), room);
            ctl.set_effects(target, &[from]).unwrap();
            let heard = left(&mut mix, 100);
            assert!(steepest(&heard) < 0.03, "{heard:?}");
            assert!(near(&heard[32..], |_| 1.0));
        }
    }
}

#[test]
fn a_new_value_takes_over_from_a_held_or_ended_move() {
    for freeze in [false, true] {
        let (mut ctl, mut mix, target) = playing(false, &[dimmer(1.0, 0.0)]);
        let fade = [step(&[EffectPart::Dry], 256, Curve::LINEAR)];
        ctl.fade_effects(target, &[dimmer(0.0, 0.0)], &fade).unwrap();
        left(&mut mix, 128);
        if freeze {
            ctl.freeze_effect(target, ID, dry_part()).unwrap();
        } else {
            ctl.hold_effect(target, ID, dry_part(), true).unwrap();
        }
        // To the very value it was on its way to.
        ctl.fade_effects(target, &[dimmer(0.0, 0.0)], &fade).unwrap();
        let heard = left(&mut mix, 300);
        assert!(near(&heard, |i| 0.5 * fall(i, 256)), "{heard:?}");
        assert!(told(&mut ctl).is_empty(), "a new move came first");
    }
}

#[test]
fn a_move_goes_on_when_the_chain_changes() {
    let other = effect(2, limiter(0.0));
    for on_bus in [false, true] {
        let (mut ctl, mut mix, target) = playing(on_bus, &[dimmer(1.0, 0.0)]);
        ctl.fade_effects(target, &[dimmer(0.0, 0.0)], &[step(&[EffectPart::Dry], 256, Curve::LINEAR)])
            .unwrap();
        let mut heard = left(&mut mix, 64);
        ctl.set_effects(target, &[other, dimmer(0.0, 0.0)]).unwrap();
        heard.extend(left(&mut mix, 64));
        ctl.set_effects(target, &[dimmer(0.0, 0.2)]).unwrap();
        heard.extend(left(&mut mix, 200));
        assert!(near(&heard, |i| fall(i, 256)), "{heard:?}");
    }
}

/// An effect in another place begins anew, but its values are where they were; so is one that was held.
#[test]
fn a_move_goes_on_in_another_place() {
    let other = effect(2, bell(100.0, 0.0));
    for held in [false, true] {
        let (mut ctl, mut mix, target) = playing(false, &[dimmer(1.0, 0.0), other]);
        let fade = [step(&[EffectPart::Dry], 384, Curve::LINEAR)];
        ctl.fade_effects(target, &[dimmer(0.0, 0.0), other], &fade).unwrap();
        left(&mut mix, 96);
        ctl.hold_effect(target, ID, dry_part(), held).unwrap();
        ctl.set_effects(target, &[other, dimmer(0.0, 0.0)]).unwrap();
        let heard = left(&mut mix, 400);
        let want = |i: usize| if held { 0.75 } else { fall(i + 96, 384) };
        assert!(near(&heard[60..250], |i| want(i + 60)), "{held}: {heard:?}");
    }
}

/// A move that comes with another chain.
#[test]
fn a_chain_can_change_and_move_at_once() {
    let (mut ctl, mut mix, target) = playing(false, &[dimmer(1.0, 0.0)]);
    let after = [effect(2, limiter(0.0)), dimmer(0.0, 0.0)];
    ctl.fade_effects(target, &after, &[step(&[EffectPart::Dry], 256, Curve::LINEAR)]).unwrap();
    assert!(near(&left(&mut mix, 300), |i| fall(i, 256)));
}

#[test]
fn a_longer_delay_keeps_its_echoes() {
    let (mut ctl, mut mix) = setup(2);
    let echo = |time| {
        [effect(
            1,
            EffectKind::Delay { time, feedback: 0.0, high_cut: 20_000.0, ping_pong: false }.mixed(1.0, 1.0),
        )]
    };
    let id = ctl.play(with_effects(50, 0.5, &echo(0.4))).unwrap();
    left(&mut mix, 300);
    // The sound went in from 0 to 50.
    ctl.set_effects(EffectTarget::Voice(id), &echo(0.7)).unwrap();
    let heard = left(&mut mix, 500);
    assert!(heard[60..400].iter().all(|&s| s == 0.0), "{heard:?}");
    assert!(near(&heard[401..449], |_| 0.5), "{heard:?}");
}

#[test]
fn a_ramp_put_part_way_goes_on_from_there() {
    let mut half = Ramp::constant(1.0);
    half.start(0.0, 200, Curve::LINEAR);
    half.skip(104);
    for paused in [false, true] {
        let (mut ctl, mut mix) = setup(2);
        let mut p = with_effects(5000, 1.0, &[dimmer(0.0, 0.0)]);
        p.paused = paused;
        let id = ctl.play(p).unwrap();
        let target = EffectTarget::Voice(id);
        ctl.set_effect_ramp(target, ID, EffectPart::Dry, half).unwrap();
        if paused {
            left(&mut mix, 500);
            ctl.resume(id).unwrap();
        }
        let heard = left(&mut mix, 200);
        assert!(near(&heard[10..], |i| 0.48 * fall(i + 10, 96)), "{heard:?}");
        // It ends where the list has it: nothing to send.
        let room = ctl.room();
        ctl.set_effects(target, &[dimmer(0.0, 0.0)]).unwrap();
        assert_eq!(ctl.room(), room);
    }
    // How much of it is heard can rest between.
    let (mut ctl, mut mix, target) = playing(true, &[wall(true)]);
    ctl.set_effect_ramp(target, ID, EffectPart::On, Ramp::constant(0.25)).unwrap();
    assert!(near(&left(&mut mix, 100), |_| 0.75));
}

#[test]
fn a_paused_voice_is_there_at_once_and_a_held_one_stays_part_way() {
    let (mut ctl, mut mix, target) = playing(false, &[dimmer(1.0, 0.0)]);
    let EffectTarget::Voice(id) = target else { panic!() };
    let fade = [step(&[EffectPart::Dry], 256, Curve::LINEAR)];
    ctl.fade_effects(target, &[dimmer(0.0, 0.0)], &fade).unwrap();
    left(&mut mix, 86);
    ctl.pause(id).unwrap();
    left(&mut mix, 500);
    ctl.resume(id).unwrap();
    let heard = left(&mut mix, 50);
    assert!(near(&heard[10..], |i| fall(96 + 10 + i, 256)), "with the pause's blend: {heard:?}");
    ctl.pause(id).unwrap();
    left(&mut mix, 100);
    ctl.fade_effects(target, &[dimmer(0.5, 0.0)], &fade).unwrap();
    left(&mut mix, 1);
    ctl.resume(id).unwrap();
    assert!(near(&left(&mut mix, 50)[10..], |_| 0.5));
}

#[test]
fn moves_of_a_silent_bus_take_their_time() {
    let (mut ctl, mut mix) = setup(2);
    ctl.set_matrix(pairs(1));
    let target = EffectTarget::Bus(0);
    ctl.set_effects(target, &[dimmer(1.0, 0.0), EffectParams { id: EffectId(2), ..wall(false) }]).unwrap();
    left(&mut mix, 10);
    let fade = [
        step(&[EffectPart::Dry], 384, Curve::LINEAR),
        EffectMove { effect: EffectId(2), ..step(&[EffectPart::On], 384, Curve::LINEAR) },
    ];
    ctl.fade_effects(target, &[dimmer(0.0, 0.0), EffectParams { id: EffectId(2), ..wall(true) }], &fade)
        .unwrap();
    left(&mut mix, 192);
    ctl.play(sent(1.0, Sends::to(0, 1.0))).unwrap();
    let heard = left(&mut mix, 300);
    assert!(near(&heard, |i| fall(192 + i, 384).powi(2)), "{heard:?}");
}

/// Echoes that move their place for seconds, on a sound that would show every jump.
#[test]
fn long_fades_of_times_do_not_click() {
    let delay =
        |time| EffectKind::Delay { time, feedback: 0.6, high_cut: 5000.0, ping_pong: false }.mixed(1.0, 1.0);
    let hall = |pre_delay| room([1.0, pre_delay, 0.5, 0.5]).mixed(0.6, 1.0);
    let cases = [
        (EffectPart::Time, delay(0.1), delay(0.9)),
        (EffectPart::Time, delay(0.9), delay(0.02)),
        (EffectPart::PreDelay, hall(0.0), hall(0.2)),
        (EffectPart::PreDelay, hall(0.2), hall(0.0)),
    ];
    for (part, from, to) in cases {
        let (mut ctl, mut mix) = setup_hz(0);
        let mut p = VoiceParams::new(sine_buffer(300.0, 6.0));
        (p.gain, p.effects) = (0.2, vec![effect(1, from)]);
        let target = EffectTarget::Voice(ctl.play(p).unwrap());
        let start = left(&mut mix, 2 * HZ as usize);
        ctl.fade_effects(target, &[effect(1, to)], &[step(&[part], 2000, Curve::LINEAR)]).unwrap();
        let change = left(&mut mix, 2 * HZ as usize);
        // Never more than the sine at the loudest its echoes can add up to.
        let most = start.iter().chain(&change).fold(0.0, |most: f32, s| most.max(s.abs()));
        let calm = most * std::f32::consts::TAU * 300.0 / HZ as f32;
        assert!(steepest(&change) < calm * 1.3, "{part:?}: {} for {calm}", steepest(&change));
        assert!((change[0] - start[start.len() - 1]).abs() < calm * 1.3);
    }
}

/// Values that go the wrong way through what is heard are none: a frequency moves evenly in octaves.
#[test]
fn frequencies_move_by_octaves() {
    let (mut ctl, mut mix) = setup_hz(0);
    let id = ctl.play(VoiceParams::new(sine_buffer(300.0, 0.001))).unwrap();
    left(&mut mix, 100);
    drop(told(&mut ctl));
    let target = EffectTarget::Bus(0);
    ctl.set_effects(target, &[effect(1, bell(100.0, 6.0))]).unwrap();
    ctl.fade_effects(
        target,
        &[effect(1, bell(10_000.0, 6.0))],
        &[step(&[EffectPart::BandFreq(0)], 100, Curve::LINEAR)],
    )
    .unwrap();
    left(&mut mix, 2400);
    ctl.freeze_effect(target, ID, EffectParts::NONE.with(EffectPart::BandFreq(0))).unwrap();
    left(&mut mix, 1);
    let told = told(&mut ctl);
    assert!(matches!(told[..], [(_, ID, EffectPart::BandFreq(0), value)] if (value - 1000.0).abs() < 1.0));
    assert!(ctl.freeze_effect(EffectTarget::Voice(id), ID, dry_part()).is_ok(), "gone");
}

#[test]
fn all_moves_are_sent_or_none() {
    let (mut ctl, mut mix, target) = playing(false, &[dimmer(1.0, 0.0), effect(2, limiter(0.0))]);
    let after = [dimmer(0.0, 0.0), effect(2, limiter(-6.0))];
    let fade = [step(&[EffectPart::Dry], 256, Curve::LINEAR)];
    while ctl.room() > 1 {
        ctl.stop(VoiceId(0)).unwrap();
    }
    assert!(ctl.fade_effects(target, &after, &fade).is_err());
    assert_eq!(ctl.room(), 1);
    // Nor with a chain to change over to.
    assert!(ctl.fade_effects(target, &after[..1], &fade).is_err());
    assert_eq!(ctl.room(), 1);
    left(&mut mix, 10);
    ctl.fade_effects(target, &after, &fade).unwrap();
    let heard = left(&mut mix, 300);
    let ceiling = db_to_gain(-6.0);
    assert!(near(&heard[33..60], |_| ceiling), "{heard:?}");
    assert!(near(&heard[256..], |_| 0.0), "{heard:?}");
}

/// With the queue of events full the answers wait.
#[test]
fn no_answer_is_lost() {
    let (mut ctl, mut mix) = metered(1);
    let target = EffectTarget::Bus(0);
    ctl.set_effects(target, &[dimmer(1.0, 0.0)]).unwrap();
    ctl.play(VoiceParams::new(constant_buffer(100_000, 0.0))).unwrap();
    let parts: EffectParts = [EffectPart::Dry, EffectPart::On, EffectPart::Feedback].into_iter().collect();
    left(&mut mix, 1);
    for _ in 0..5 {
        (0..1000).for_each(|_| assert!(ctl.play(VoiceParams::new(constant_buffer(1, 0.0))).is_ok()));
        left(&mut mix, 1);
    }
    ctl.freeze_effect(target, ID, parts).unwrap_or_else(|_| panic!("{}", ctl.room()));
    left(&mut mix, 1);
    let mut all = Vec::new();
    for _ in 0..20 {
        all.extend(told(&mut ctl).into_iter().map(|(_, _, part, _)| part));
        left(&mut mix, 1);
    }
    assert_eq!(all, [EffectPart::Feedback, EffectPart::Dry, EffectPart::On]);
}

/// Moves in every state, in callbacks of any length: the same sound.
#[test]
fn the_length_of_a_callback_is_not_heard_in_a_move() {
    let hall = |wet: f32, on| {
        let settings = room([0.5 + wet, wet * 0.1, 0.8 - wet / 2.0, 0.2 + wet / 2.0]);
        EffectParams { on, ..effect(1, settings.mixed(1.0 - wet, wet)) }
    };
    let band = |freq, gain| effect(2, bell(freq, gain));
    let run = |seed: u32| {
        let mut dice = Dice(seed.max(1));
        let (mut ctl, mut mix) = setup_hz(0);
        let mut p = VoiceParams::new(sine_buffer(440.0, 1.0));
        p.effects = vec![hall(0.2, true), band(300.0, 0.0), effect(3, compressor(-20.0))];
        let target = EffectTarget::Voice(ctl.play(p).unwrap());
        let mut heard = Vec::new();
        for round in 0..12 {
            let wet = [EffectPart::Dry, EffectPart::Wet, EffectPart::PreDelay, EffectPart::Decay];
            let freq = EffectParts::NONE.with(EffectPart::BandFreq(0));
            match round {
                1 => ctl.fade_effects(
                    target,
                    &[hall(0.8, true), band(3000.0, 12.0), effect(3, compressor(-20.0))],
                    &[
                        step(&wet, 200, Curve::S),
                        EffectMove {
                            effect: EffectId(2),
                            ..step(&[EffectPart::BandFreq(0), EffectPart::BandGain(0)], 333, Curve::LINEAR)
                        },
                    ],
                ),
                2 => ctl.hold_effect(target, EffectId(2), freq, true),
                4 => ctl.set_effects(target, &[band(3000.0, 12.0), hall(0.8, true)]),
                5 => ctl.hold_effect(target, EffectId(2), freq, false),
                6 => ctl.freeze_effect(target, EffectId(2), freq),
                7 => ctl.fade_effects(
                    target,
                    &[band(3000.0, 12.0), hall(0.8, false)],
                    &[step(&[EffectPart::On], 80, Curve::S)],
                ),
                _ => Ok(()),
            }
            .unwrap();
            let mut rest = 2500;
            while rest > 0 {
                let frames = if seed == 0 { rest } else { (1 + dice.roll(600) as usize).min(rest) };
                heard.extend(left(&mut mix, frames));
                rest -= frames;
            }
        }
        heard
    };
    let whole = run(0);
    assert!(rms(&whole) > 0.05);
    for seed in 1..10 {
        let parts = run(seed);
        let differs = whole.iter().zip(&parts).position(|(a, b)| (a - b).abs() > 1e-4);
        assert_eq!(differs, None, "{seed}");
    }
}

#[test]
fn moves_never_allocate_on_the_audio_thread() {
    let (mut ctl, mut mix) = setup_hz(0);
    ctl.set_matrix(pairs(1));
    let mut dice = Dice(11);
    let any = |dice: &mut Dice| {
        let settings = match dice.roll(3) {
            0 => bell(20.0 + dice.roll(9000) as f32, dice.roll(18) as f32),
            1 => EffectKind::Delay {
                time: dice.roll(4000) as f32 / 1000.0,
                feedback: 0.3,
                high_cut: 3000.0,
                ping_pong: false,
            }
            .mixed(dice.roll(10) as f32 / 10.0, dice.roll(10) as f32 / 10.0),
            _ => limiter(-(dice.roll(24) as f32)),
        };
        EffectParams { on: dice.roll(3) > 0, ..effect(u64::from(dice.roll(4)), settings) }
    };
    let parts = [
        EffectPart::On,
        EffectPart::Time,
        EffectPart::Dry,
        EffectPart::BandFreq(0),
        EffectPart::BandGain(0),
        EffectPart::Release,
    ];
    let mut p = VoiceParams::new(sine_buffer(300.0, 5.0));
    p.out = VoiceOut::Busses(Sends::to(0, 0.1));
    let voice = EffectTarget::Voice(ctl.play(p).unwrap());
    let mut out = vec![0.0; 2000];
    let (mut total, mut ended) = (0, 0);
    for _ in 0..400 {
        for target in [voice, EffectTarget::Bus(0)] {
            let effects: Vec<_> = (0..4).map(|_| any(&mut dice)).collect();
            let id = EffectId(u64::from(dice.roll(4)));
            let some: Vec<_> = parts.into_iter().filter(|_| dice.roll(2) == 0).collect();
            let set: EffectParts = some.iter().copied().collect();
            let ms = u64::from(dice.roll(60));
            let mut ramp = Ramp::constant(0.0);
            ramp.start(0.5, dice.roll(3000), Curve::S);
            match dice.roll(5) {
                0 => ctl.set_effects(target, &effects),
                1 => ctl.fade_effects(
                    target,
                    &effects,
                    &[EffectMove { effect: id, ..step(&some, ms, Curve::S) }],
                ),
                2 => ctl.hold_effect(target, id, set, dice.roll(2) == 0),
                3 => ctl.freeze_effect(target, id, set),
                _ => ctl.set_effect_ramp(target, id, parts[dice.roll(6) as usize], ramp),
            }
            .unwrap();
        }
        let frames = 1 + dice.roll(1000) as usize;
        total += counting::allocations(|| mix.process(&mut out[..frames * 2]));
        assert!(out.iter().all(|s| s.is_finite()));
        ended += told(&mut ctl).len();
    }
    assert_eq!(total, 0);
    assert!(ended > 50, "{ended}");
}

/// From the signal to its echoes, or back, both are held up on the way, so that nothing dips. Ended or paused there, they
/// never drop at once.
#[test]
fn a_crossing_that_is_ended_or_held_does_not_jump() {
    // (The echo is none yet, so only the signal is heard.)
    let delay = |dry: f32| {
        let kind = EffectKind::Delay { time: 4.0, feedback: 0.0, high_cut: 20_000.0, ping_pong: false };
        effect(1, kind.mixed(dry, 1.0 - dry))
    };
    let both = dry_part().with(EffectPart::Wet);
    let run = |after: &dyn Fn(&mut Controller, EffectTarget)| {
        let (mut ctl, mut mix) = setup_hz(0);
        let buffer = AudioBuffer::from_interleaved_stereo(HZ, vec![0.5; 2 * HZ as usize]);
        let mut p = VoiceParams::new(Arc::new(buffer));
        p.effects = vec![delay(1.0)];
        let target = EffectTarget::Voice(ctl.play(p).unwrap());
        left(&mut mix, 1000);
        let parts = [EffectPart::Dry, EffectPart::Wet];
        ctl.fade_effects(target, &[delay(0.0)], &[step(&parts, 200, Curve::LINEAR)]).unwrap();
        let mut heard = left(&mut mix, 4800);
        after(&mut ctl, target);
        heard.extend(left(&mut mix, 4800));
        heard
    };
    let ended = run(&|ctl, target| ctl.freeze_effect(target, ID, both).unwrap());
    assert!((ended[4799] - 0.5 * 0.75f32.sqrt()).abs() < 0.01, "{}", ended[4799]);
    assert!(steepest(&ended) < 0.001, "ended: {}", steepest(&ended));
    assert!((ended[9599] - 0.25).abs() < 0.001, "{}", ended[9599]);
    let held = run(&|ctl, target| ctl.hold_effect(target, ID, both, true).unwrap());
    assert!(steepest(&held) < 0.001, "held: {}", steepest(&held));
    assert!((held[9599] - held[4799]).abs() < 0.01, "{} {}", held[4799], held[9599]);
}

/// Blended in while nothing sounds, it hears the next sound from its first frame on.
#[test]
fn an_effect_blended_in_on_a_silent_bus_echoes_the_next_sound_in_full() {
    for (chain, parts) in
        [(vec![EffectParams { on: false, ..dimmer(1.0, 0.0) }], EffectPart::On), (vec![], EffectPart::Wet)]
    {
        let (mut ctl, mut mix) = setup_hz(0);
        ctl.set_matrix(pairs(1));
        let target = EffectTarget::Bus(0);
        ctl.set_effects(target, &chain).unwrap();
        left(&mut mix, 1000);
        let delay = EffectKind::Delay { time: 0.1, feedback: 0.0, high_cut: 20_000.0, ping_pong: false };
        let after = [effect(1, delay.mixed(1.0, 1.0))];
        ctl.fade_effects(target, &after, &[step(&[parts], 100, Curve::LINEAR)]).unwrap();
        left(&mut mix, 9600);
        let mut p = VoiceParams::new(Arc::new(AudioBuffer::from_interleaved_stereo(HZ, vec![0.5; 200])));
        p.out = VoiceOut::Busses(Sends::to(0, 1.0));
        ctl.play(p).unwrap();
        let heard = left(&mut mix, 5000);
        assert!(heard[4800..4900].iter().all(|&s| close(s, 0.5)), "{:?}", &heard[4798..4810]);
    }
}

/// What holds up a crossing goes with the time that passes on a silent bus: of the next sound only the echoes are heard.
#[test]
fn a_crossing_on_a_silent_bus_is_not_heard_later() {
    let (mut ctl, mut mix) = setup_hz(0);
    ctl.set_matrix(pairs(1));
    let target = EffectTarget::Bus(0);
    let kind = EffectKind::Delay { time: 0.1, feedback: 0.0, high_cut: 20_000.0, ping_pong: false };
    let levels = |dry: f32, wet: f32| [effect(1, kind.mixed(dry, wet))];
    ctl.set_effects(target, &levels(1.0, 1.0)).unwrap();
    for (dry, wet) in [(0.0, 1.0), (0.0, 0.5)] {
        let parts = [EffectPart::Dry, EffectPart::Wet];
        ctl.fade_effects(target, &levels(dry, wet), &[step(&parts, 100, Curve::LINEAR)]).unwrap();
        left(&mut mix, 9600);
    }
    let mut p = VoiceParams::new(Arc::new(AudioBuffer::from_interleaved_stereo(HZ, vec![0.5; 200])));
    p.out = VoiceOut::Busses(Sends::to(0, 1.0));
    ctl.play(p).unwrap();
    assert!(left(&mut mix, 4000).iter().all(|&s| s == 0.0));
}
