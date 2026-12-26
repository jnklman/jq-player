//! Compressors that go by a bus (their side-chain): what they hear of it and when, and what becomes of them while nothing
//! plays through them. The voices hold a constant level, so what is heard is the gain.

use super::effects::{Dice, compressor, echo, effect, keyed, limiter, reductions, steepest};
use super::*;

/// Frames by which a key comes late.
const LATE: usize = 256;

/// Of a ratio without end nearly, without knee, make-up gain and attack, that lets go within milliseconds.
fn hard(threshold_db: f32, key: Key) -> EffectSettings {
    let detector = DetectorSettings { key, ..DetectorSettings::WHOLE };
    EffectKind::Compressor {
        threshold_db,
        ratio: 20.0,
        knee_db: 0.0,
        attack: 0.0001,
        release: 0.005,
        gain_db: 0.0,
        detector,
    }
    .into()
}

/// The gain `hard` ends at while its key is at 0 dB.
fn lowered(threshold_db: f32) -> f32 {
    db_to_gain(threshold_db * 0.95)
}

/// A voice of `value` over these frames on the bus in `slot`.
fn on(slot: usize, value: f32, frames: std::ops::Range<usize>) -> VoiceParams {
    let samples = (0..frames.end).flat_map(|i| [if i >= frames.start { value } else { 0.0 }; 2]).collect();
    let mut p = VoiceParams::new(Arc::new(AudioBuffer::from_interleaved_stereo(RATE, samples)));
    p.out = VoiceOut::Busses(Sends::to(slot, 1.0));
    p
}

fn near(a: f32, b: f32) -> bool {
    (a - b).abs() < 0.01
}

/// A voice and a bus lowered by another bus: from the very frame on, one block late, and back behind its end, whatever
/// the order of the busses and the length of the callbacks.
#[test]
fn a_key_is_heard_one_block_late_whatever_the_order_and_the_callbacks() {
    for (music, speech) in [(0, 1), (1, 0)] {
        for frames in [1, 7, 256, 300, 2000] {
            let (mut ctl, mut mix) = setup(4);
            ctl.set_matrix(pairs(2));
            let by = [effect(1, hard(-20.0, Key::Bus(speech)))];
            ctl.set_effects(EffectTarget::Bus(music), &by).unwrap();
            // Half of it by itself, half by way of its bus.
            ctl.play(on(music, 0.5, 0..2000)).unwrap();
            ctl.play(on(speech, 1.0, 400..900)).unwrap();
            let mut heard = Vec::new();
            while heard.len() < 2000 {
                heard.extend(self::heard::<2>(&mut mix, frames.min(2000 - heard.len())));
            }
            let gain = |i: usize| heard[i][music] / 0.5;
            assert!((0..400 + LATE).all(|i| gain(i) == 1.0), "{music}, {frames}");
            assert!(near(gain(400 + LATE + 6), lowered(-20.0)), "{}", gain(400 + LATE + 6));
            assert!((410 + LATE..900 + LATE).all(|i| near(gain(i), lowered(-20.0))));
            assert!(gain(900 + LATE + 3) > gain(900 + LATE) + 0.05 && near(gain(1000 + LATE), 1.0));
            assert!((400..900).all(|i| heard[i][speech] == 1.0), "the key itself is left alone");
        }
    }
}

/// The bus is heard as it leaves: behind its effects, fader and mute; and a voice goes by it like a bus.
#[test]
fn a_key_is_what_leaves_the_bus() {
    let (mut ctl, mut mix) = setup(4);
    ctl.set_matrix(pairs(2));
    let mut p = on(0, 0.5, 0..100_000);
    p.effects = vec![effect(1, hard(-40.0, Key::Bus(1)))];
    ctl.play(p).unwrap();
    ctl.play(on(1, 1.0, 0..100_000)).unwrap();
    let mut gain = |ctl: &mut Controller| {
        ctl.poll_events().for_each(drop);
        heard::<2>(&mut mix, 2000)[1999][0] / 0.5
    };
    assert!(near(gain(&mut ctl), lowered(-40.0)));
    ctl.set_effects(EffectTarget::Bus(1), &[effect(1, limiter(-20.0))]).unwrap();
    assert!(near(gain(&mut ctl), lowered(-20.0)));
    ctl.set_bus(1, db_to_gain(-10.0), Duration::ZERO, Curve::LINEAR).unwrap();
    assert!(near(gain(&mut ctl), lowered(-10.0)));
    ctl.mute_bus(1, true).unwrap();
    assert!(near(gain(&mut ctl), 1.0));
    ctl.mute_bus(1, false).unwrap();
    assert!(near(gain(&mut ctl), lowered(-10.0)));
}

/// Two busses keyed by each other, and one by itself: they settle, at the same level in either order.
#[test]
fn busses_keyed_in_a_circle_are_stable() {
    let settle = |keys: [Key; 2]| {
        let (mut ctl, mut mix) = setup(4);
        ctl.set_matrix(pairs(2));
        for (slot, key) in keys.into_iter().enumerate() {
            ctl.set_effects(EffectTarget::Bus(slot), &[effect(1, keyed(-30.0, key))]).unwrap();
            ctl.play(on(slot, 0.8, 0..100_000)).unwrap();
        }
        let heard = heard::<2>(&mut mix, 60_000);
        assert!(heard.iter().flatten().all(|sample| sample.abs() < 2.0));
        let end = heard[59_999];
        assert!(
            heard[50_000..].iter().all(|frame| (0..2).all(|i| (frame[i] - end[i]).abs() < 1e-3)),
            "{end:?}"
        );
        end
    };
    let each_other = settle([Key::Bus(1), Key::Bus(0)]);
    let itself = settle([Key::Bus(0), Key::Bus(1)]);
    assert!(close(each_other[0], each_other[1]), "{each_other:?}");
    assert!(close(itself[0], each_other[0]) && each_other[0] < 1.0, "{itself:?}");
}

/// The hardest settings, and a signal that comes and goes at random: what is keyed in a circle stays within what the
/// make-up gain gives.
#[test]
fn a_circle_never_runs_away() {
    let mut dice = Dice(77);
    let (mut ctl, mut mix) = setup(4);
    ctl.set_matrix(pairs(2));
    ctl.set_effects(EffectTarget::Bus(0), &[effect(1, hard(-60.0, Key::Bus(1)))]).unwrap();
    ctl.set_effects(EffectTarget::Bus(1), &[effect(1, hard(-60.0, Key::Bus(0)))]).unwrap();
    for _ in 0..200 {
        let (slot, length) = (dice.roll(2) as usize, 1 + dice.roll(3000) as usize);
        ctl.play(on(slot, 0.2, 0..length)).unwrap();
        let heard = heard::<2>(&mut mix, 2000);
        assert!(heard.iter().flatten().all(|sample| sample.is_finite() && sample.abs() <= 1.0));
        ctl.poll_events().for_each(drop);
    }
}

/// While nothing plays through it a keyed compressor goes on with its key: on a bus that is silent and in a paused
/// voice. What comes then is lowered from its first frame on.
#[test]
fn it_follows_its_key_while_it_hears_nothing_itself() {
    let (mut ctl, mut mix) = metered(8);
    ctl.set_matrix(pairs(2));
    ctl.set_effects(EffectTarget::Bus(0), &[effect(1, hard(-20.0, Key::Bus(1)))]).unwrap();
    let mut p = on(0, 0.5, 0..100_000);
    p.effects = vec![effect(2, hard(-20.0, Key::Bus(1)))];
    p.out = VoiceOut::Direct(0);
    let paused = ctl.play(p).unwrap();
    left(&mut mix, 100);
    ctl.pause(paused).unwrap();
    left(&mut mix, 200);
    reductions(&mut ctl);
    ctl.play(on(1, 1.0, 0..3000)).unwrap();
    left(&mut mix, 1000);
    let told = reductions(&mut ctl);
    assert!(told.contains(&(EffectTarget::Bus(0), 1, 19.0)), "{told:?}");
    assert!(told.contains(&(EffectTarget::Voice(paused), 2, 19.0)), "{told:?}");
    ctl.play(on(0, 0.5, 0..100)).unwrap();
    assert!(near(left(&mut mix, 1)[0] / 0.5, lowered(-20.0)));
    left(&mut mix, 200);
    ctl.resume(paused).unwrap();
    assert!(near(left(&mut mix, 300)[299] / 0.5, lowered(-20.0)));
    // The key is over: it lets go, tells so and is silent.
    left(&mut mix, 3000);
    left(&mut mix, 1000);
    reductions(&mut ctl);
    left(&mut mix, 1000);
    assert_eq!(reductions(&mut ctl), []);
}

/// STOP ALL ends the key; the compressor lets go by its release, and the next sound is heard as ever.
#[test]
fn stop_all_lets_go() {
    let (mut ctl, mut mix) = metered(8);
    ctl.set_matrix(pairs(2));
    ctl.set_effects(EffectTarget::Bus(0), &[effect(1, hard(-20.0, Key::Bus(1)))]).unwrap();
    ctl.play(on(0, 0.5, 0..100_000)).unwrap();
    ctl.play(on(1, 1.0, 0..100_000)).unwrap();
    left(&mut mix, 1000);
    ctl.stop_all().unwrap();
    left(&mut mix, 1000);
    ctl.play(on(0, 0.5, 0..100)).unwrap();
    assert!(near(left(&mut mix, 50)[0], 0.5));
}

/// Off it takes nothing away, and on again it begins with nothing; without a bus to listen to it never does.
#[test]
fn off_or_without_a_bus_it_leaves_the_signal_alone() {
    for by in [
        EffectParams { on: false, ..effect(1, hard(-40.0, Key::Bus(1))) },
        effect(1, hard(-40.0, Key::Nothing)),
        effect(1, hard(-40.0, Key::Bus(MAX_BUSSES))),
        effect(1, hard(-40.0, Key::Bus(5))),
    ] {
        let (mut ctl, mut mix) = metered(8);
        ctl.set_matrix(pairs(2));
        ctl.set_effects(EffectTarget::Bus(0), &[by]).unwrap();
        ctl.play(on(1, 1.0, 0..100_000)).unwrap();
        left(&mut mix, 500);
        ctl.play(on(0, 0.5, 0..100_000)).unwrap();
        assert!(left(&mut mix, 2000).iter().all(|&sample| sample == 0.5), "{by:?}");
        assert_eq!(reductions(&mut ctl), []);
    }
}

/// Another key takes over without a step, also with the shortest attack, and what a bus gave before anybody listened is
/// not heard.
#[test]
fn another_key_takes_over_smoothly() {
    let (mut ctl, mut mix) = setup_hz(0);
    ctl.set_matrix(pairs(1));
    let sounding = |slot, freq, gain| {
        let mut p = VoiceParams::new(sine_buffer(freq, 10.0));
        (p.gain, p.out) = (gain, VoiceOut::Busses(Sends::to(slot, 1.0)));
        p
    };
    ctl.play(sounding(0, 300.0, 0.5)).unwrap();
    ctl.play(sounding(1, 80.0, 1.0)).unwrap();
    let by = |key| [effect(1, hard(-30.0, key))];
    ctl.set_effects(EffectTarget::Bus(0), &by(Key::Nothing)).unwrap();
    left(&mut mix, 20_000);
    ctl.set_effects(EffectTarget::Bus(0), &by(Key::Bus(1))).unwrap();
    let change = left(&mut mix, 1000);
    ctl.set_effects(EffectTarget::Bus(0), &by(Key::Nothing)).unwrap();
    let back = left(&mut mix, 1000);
    let calm = 0.5 * std::f32::consts::TAU * 300.0 / HZ as f32;
    assert!(steepest(&change) < calm * 1.6 && steepest(&back) < calm * 1.6, "{calm}, {}", steepest(&change));
}

/// The cuts are on what is heard of the bus, and a tap tells what that is.
#[test]
fn the_cuts_are_on_the_key() {
    let (mut ctl, mut mix) = setup_hz(0);
    ctl.set_matrix(pairs(2));
    let mut rumble = VoiceParams::new(sine_buffer(40.0, 10.0));
    rumble.out = VoiceOut::Busses(Sends::to(1, 1.0));
    ctl.play(rumble).unwrap();
    let mut by = keyed(-30.0, Key::Bus(1));
    let mut most = |by| {
        ctl.set_effects(EffectTarget::Bus(0), &[effect(1, by)]).unwrap();
        let mut tap = ctl.tap_effect(EffectTarget::Bus(0), EffectId(1)).unwrap().unwrap();
        ctl.play({
            let mut p = VoiceParams::new(sine_buffer(1000.0, 1.0));
            (p.gain, p.out) = (0.1, VoiceOut::Busses(Sends::to(0, 1.0)));
            p
        })
        .unwrap();
        left(&mut mix, 20_000);
        tap.read(|_| ());
        left(&mut mix, 10_000);
        let (mut heard, mut down) = (0f32, 0f32);
        tap.read(|frames| {
            for frame in frames {
                (heard, down) = (heard.max(frame.heard.unwrap()[0]), down.max(frame.reduction_db));
            }
        });
        left(&mut mix, 60_000);
        (heard, down)
    };
    let (heard, down) = most(by);
    assert!((heard - 0.5).abs() < 0.01 && down > 15.0, "{heard}, {down}");
    by.set(EffectPart::LowCut, 1000.0);
    let (heard, down) = most(by);
    assert!(heard < 0.01 && down < 0.01, "{heard}, {down}");
}

/// Nothing is noted while nobody listens, nor is anything else different.
#[test]
fn an_own_key_is_the_compressor_as_ever() {
    let run = |other: bool| {
        let (mut ctl, mut mix) = setup_hz(0);
        ctl.set_matrix(pairs(1));
        ctl.set_effects(EffectTarget::Bus(0), &[effect(1, compressor(-30.0))]).unwrap();
        if other {
            ctl.set_effects(EffectTarget::Bus(7), &[effect(1, keyed(-30.0, Key::Bus(0)))]).unwrap();
        }
        let mut p = VoiceParams::new(sine_buffer(300.0, 0.5));
        p.out = VoiceOut::Busses(Sends::to(0, 1.0));
        ctl.play(p).unwrap();
        left(&mut mix, 20_000)
    };
    assert!(run(false) == run(true));
}

/// What a key keeps below hearing is not over: the echoes in front of the compressor are heard once it lets go.
#[test]
fn a_tail_it_keeps_down_comes_back_with_the_end_of_the_key() {
    let (mut ctl, mut mix) = setup(4);
    ctl.set_matrix(pairs(2));
    let mut p = on(0, 0.1, 0..50);
    p.effects = vec![effect(1, echo(0.1)), effect(2, hard(-60.0, Key::Bus(1)))];
    ctl.play(p).unwrap();
    ctl.play(on(1, 1.0, 0..700)).unwrap();
    let heard = heard::<2>(&mut mix, 1200);
    let loudest = |frames: std::ops::Range<usize>| {
        heard[frames].iter().fold(0.0, |loudest: f32, frame| loudest.max(frame[0].abs()))
    };
    assert!(loudest(400..700) < 3.2e-5, "{}", loudest(400..700));
    // The tenth echo.
    assert!((loudest(1000..1050) - 0.1 * 0.5f32.powi(9)).abs() < 2e-5, "{}", loudest(1000..1050));
}
