//! Busses, sends and the matrix. At 1 kHz, `PARAM_SMOOTHING` is 20 frames.

use super::*;

#[test]
fn a_voice_goes_to_each_bus_at_its_own_gain() {
    let (mut ctl, mut mix) = setup(6);
    ctl.set_matrix(pairs(3));
    let sends = Sends::to(0, 1.0).with(1, 0.5).with(2, 2.0);
    assert_eq!((sends.gain(1), sends.gain(5), sends.gain(MAX_BUSSES)), (0.5, 0.0, 0.0));
    ctl.play(sent(0.25, sends)).unwrap();
    ctl.play(sent(0.125, Sends::to(1, 1.0))).unwrap();
    let mut out = vec![0.0; 3 * 6];
    mix.process(&mut out);
    for frame in out.chunks(6) {
        assert_eq!(frame, [0.25, 0.25, 0.25, 0.25, 0.5, 0.5]);
    }
}

#[test]
fn nothing_is_heard_of_a_bus_before_there_is_a_matrix() {
    let (mut ctl, mut mix) = setup(2);
    ctl.play(sent(0.5, Sends::to(0, 1.0))).unwrap();
    ctl.play(sent(0.5, Sends::NONE)).unwrap();
    assert!(left(&mut mix, 10).iter().all(|&s| s == 0.0));
    assert_eq!(mix.active_voices(), 2, "they play all the same");
}

/// The scenes of voices with fades, loops, pan and other rates, to one bus at 0 dB on channels 1/2 and straight there.
#[test]
fn a_bus_at_0_db_is_bit_identical_to_going_straight_to_the_device() {
    let render = |bus: bool| {
        let (mut ctl, mut mix) = setup_hz(2);
        ctl.set_matrix(Matrix::new(Matrix::pair(7, 0)));
        let mut ids = Vec::new();
        for (i, (rate, pitch)) in [(1.0, 1.0), (0.9, 0.9), (1.1, 1.0), (1.0, 1.0)].into_iter().enumerate() {
            let mut p = VoiceParams::new(sine_buffer(200.0 + 170.0 * i as f32, 1.0));
            p.out = if bus { VoiceOut::Busses(Sends::to(7, 1.0)) } else { VoiceOut::Direct(0) };
            (p.rate, p.pitch) = (rate, pitch);
            (p.gain, p.pan) = (0.3 + 0.1 * i as f32, i as f32 * 0.3 - 0.4);
            p.loops = [LoopRegion { start: 9000, end: 15_000, repeats: Some(1), delay: -700 }].into();
            p.loop_crossfade_frames = 240;
            p.fade_in_frames = 3000;
            (p.fade_in_curve, p.end_fade_curve) = (Curve::decibel(-60.0, Shape::S), Curve::S);
            p.end_fade_frames = 4000;
            ids.push(ctl.play(p).unwrap());
        }
        let mut out = Vec::new();
        for (i, frames) in [500, 64, 3000, 7001, 12_000, 40_000, 20_000].into_iter().enumerate() {
            let mut block = vec![0.0; frames * 2];
            mix.process(&mut block);
            out.extend(block);
            let id = ids[i % ids.len()];
            ctl.ramp(id, 0.2, Duration::from_millis(120), Curve::S, false).unwrap();
            ctl.set_pan(id, 0.5).unwrap();
        }
        assert_eq!(mix.active_voices(), 0);
        out
    };
    let (straight, bus) = (render(false), render(true));
    assert!(straight.iter().any(|s| s.abs() > 0.3));
    assert!(same(&straight, &bus));
}

#[test]
fn a_direct_voice_goes_past_busses_and_matrix() {
    let (mut ctl, mut mix) = setup(4);
    ctl.set_matrix(Matrix::new([0, 1, 2, 3].map(|c| point(0, Side::Left, c, 2.0))));
    ctl.set_bus(0, 0.1, Duration::ZERO, Curve::LINEAR).unwrap();
    ctl.mute_bus(0, true).unwrap();
    let mut p = VoiceParams::new(constant_buffer(100, 0.5));
    p.out = VoiceOut::Direct(1);
    let id = ctl.play(p).unwrap();
    ctl.set_sends(id, Sends::to(0, 1.0)).unwrap();
    let mut out = vec![0.0; 4 * 4];
    mix.process(&mut out);
    assert!(out.chunks(4).all(|f| f == [0.0, 0.5, 0.5, 0.0]), "{out:?}");
}

#[test]
fn a_louder_send_stops_at_the_voices_maximum() {
    let (mut ctl, mut mix) = setup(4);
    ctl.set_matrix(pairs(2));
    let mut p = sent(0.25, Sends::to(0, 2.0).with(1, 0.5).with_max(1.5));
    p.gain = 0.5;
    let id = ctl.play(p).unwrap();
    // Up from 0.5 to 1.5: the send of ×2 counts in full up to a level of 0.75.
    ctl.ramp(id, 1.5, Duration::from_millis(100), Curve::LINEAR, false).unwrap();
    let mut out = vec![0.0; 120 * 4];
    mix.process(&mut out);
    for (i, frame) in out.chunks(4).enumerate() {
        let level = (0.5 + 0.01 * i as f32).min(1.5);
        assert!(close(frame[0], 0.25 * (level * 2.0).min(1.5)), "{i}: {frame:?}");
        assert!(close(frame[2], 0.25 * level * 0.5), "the other bus is not held back: {i}: {frame:?}");
    }
    // The trim belongs to the level; a duck lowers what is held back by its full amount.
    ctl.set_trim(id, 0.8).unwrap();
    let trimmed = left(&mut mix, 30);
    assert!(all_close(&trimmed, |_| 0.375), "1.2 × 2 is still above: {trimmed:?}");
    ctl.set_duck(id, 0.5, Duration::from_millis(10), Curve::LINEAR).unwrap();
    let ducked = left(&mut mix, 20);
    assert!(all_close(&ducked, |i| 0.375 * (1.0 - 0.05 * i as f32).max(0.5)), "{ducked:?}");
}

#[test]
fn the_maximum_holds_at_every_sample_while_level_send_and_maximum_move() {
    let (mut ctl, mut mix) = setup(2);
    ctl.set_matrix(pairs(1));
    let id = ctl.play(sent(1.0 / 32.0, Sends::to(0, 1.0).with_max(4.0))).unwrap();
    let (mut heard, mut ceiling) = (Vec::new(), Vec::new());
    for (gain, send, max) in [(4.0, 3.0, 4.0), (0.5, 16.0, 4.0), (16.0, 0.3, 4.0), (3.0, 2.0, 2.0)] {
        ctl.ramp(id, gain, Duration::from_millis(33), Curve::S, false).unwrap();
        ctl.set_trim(id, 2.0).unwrap();
        ctl.set_sends(id, Sends::to(0, send).with_max(max)).unwrap();
        let block = left(&mut mix, 50);
        let before = ceiling.last().copied().unwrap_or(4.0);
        ceiling.extend((0..50).map(|i| before + (max - before) * (i as f32 / 20.0).min(1.0)));
        heard.extend(block);
    }
    for (i, (s, max)) in heard.iter().zip(&ceiling).enumerate() {
        assert!(s * 32.0 <= max + 1e-5, "{i}: {} above {max}", s * 32.0);
    }
    assert!(close(heard[199] * 32.0, 2.0), "right at it: {}", heard[199] * 32.0);
}

#[test]
fn changed_sends_move_smoothly_from_where_they_are() {
    let (mut ctl, mut mix) = setup(4);
    ctl.set_matrix(pairs(2));
    let id = ctl.play(sent(0.5, Sends::to(0, 1.0))).unwrap();
    channel(&mut mix, 0, 5);
    ctl.set_sends(id, Sends::to(1, 1.0)).unwrap();
    let mut out = vec![0.0; 10 * 4];
    mix.process(&mut out);
    for (i, f) in out.chunks(4).enumerate() {
        let done = i as f32 / 20.0;
        assert!(close(f[0], 0.5 * (1.0 - done)) && close(f[2], 0.5 * done), "{i}: {f:?}");
    }
    // Halfway, back again: from 0.5 each.
    ctl.set_sends(id, Sends::to(0, 1.0)).unwrap();
    let mut out = vec![0.0; 25 * 4];
    mix.process(&mut out);
    for (i, f) in out.chunks(4).enumerate() {
        let done = (i as f32 / 20.0).min(1.0);
        assert!(close(f[0], 0.25 + 0.25 * done) && close(f[2], 0.25 - 0.25 * done), "{i}: {f:?}");
    }
    assert_eq!(out[24 * 4..], [0.5, 0.5, 0.0, 0.0], "exactly there");
    // On a paused voice at once.
    ctl.pause(id).unwrap();
    channel(&mut mix, 0, 20);
    ctl.set_sends(id, Sends::to(1, 1.0)).unwrap();
    ctl.resume(id).unwrap();
    let mut out = vec![0.0; 12 * 4];
    mix.process(&mut out);
    assert!(out.chunks(4).all(|f| f[0] == 0.0));
    assert_eq!(out[11 * 4 + 2], 0.5);
}

/// Each frame of `got` is close to what `want` gives for it.
#[track_caller]
fn assert_heard<const N: usize>(got: &[[f32; N]], want: impl Fn(f32) -> [f32; N]) {
    for (i, got) in got.iter().enumerate() {
        let want = want(i as f32);
        assert!(got.iter().zip(want).all(|(&g, w)| close(g, w)), "{i}: {got:?}, not {want:?}");
    }
}

/// Slot and gain of the sends frozen, among the pending events.
fn frozen_sends(ctl: &mut Controller) -> Vec<(usize, f32)> {
    ctl.poll_events()
        .filter_map(|e| match e {
            Event::Frozen { ramp: Held::Send(slot), send, .. } => Some((slot, send)),
            _ => None,
        })
        .collect()
}

#[test]
fn a_send_moves_along_its_curve() {
    let (mut ctl, mut mix) = setup(4);
    ctl.set_matrix(pairs(2));
    let id = ctl.play(sent(0.5, Sends::to(0, 1.0).with(1, 0.5))).unwrap();
    // In dB down to the floor, then silence; over blocks of any length.
    ctl.send_to(id, 0, 0.0, Duration::from_millis(400), Curve::decibel(-60.0, Shape::Linear)).unwrap();
    let down = [heard::<2>(&mut mix, 100), heard(&mut mix, 310)].concat();
    assert_heard(&down, |i| [if i < 400.0 { 0.5 * 10f32.powf(-3.0 * i / 400.0) } else { 0.0 }, 0.25]);
    assert_eq!(down[400][0], 0.0, "silence exactly at the end");
    // Up again with a gentle start and end.
    ctl.send_to(id, 0, 2.0, Duration::from_millis(40), Curve::S).unwrap();
    let up = heard::<2>(&mut mix, 50);
    assert_heard(&up, |i| {
        let t = (i / 40.0).min(1.0);
        [t * t * (3.0 - 2.0 * t), 0.25]
    });
    assert_eq!(up[40], [1.0, 0.25], "exactly there");
}

/// One handed over part-way goes on from there on its own curve, sample for sample as the whole move, on a paused voice
/// once that plays on. It is on its way to its target meanwhile: the same gain set again changes nothing.
#[test]
fn a_send_part_way_through_a_move_goes_on_from_there() {
    let play = |paused| {
        let (mut ctl, mut mix) = setup(4);
        ctl.set_matrix(pairs(2));
        let mut p = sent(0.5, Sends::to(0, 1.0).with(1, 0.5));
        p.paused = paused;
        let id = ctl.play(p).unwrap();
        heard::<2>(&mut mix, 1);
        (ctl, mix, id)
    };
    for curve in [Curve::LINEAR, Curve::S, Curve::fader(-60.0, Shape::SlowTop)] {
        let (mut ctl, mut mix, id) = play(false);
        ctl.send_to(id, 0, 0.0, Duration::from_millis(100), curve).unwrap();
        let whole = heard::<2>(&mut mix, 150);
        let mut ramp = Ramp::constant(1.0);
        ramp.start(0.0, 100, curve);
        ramp.skip(40);

        let (mut ctl, mut mix, id) = play(false);
        ctl.set_send_ramp(id, 0, ramp).unwrap();
        // (No such slot.)
        ctl.set_send_ramp(id, crate::MAX_BUSSES, ramp).unwrap();
        assert_eq!(heard::<2>(&mut mix, 110), whole[40..], "{curve:?}");

        let (mut ctl, mut mix, id) = play(true);
        ctl.set_send_ramp(id, 0, ramp).unwrap();
        ctl.set_sends(id, Sends::to(0, 0.0).with(1, 0.25)).unwrap();
        assert_eq!(heard::<2>(&mut mix, 50), [[0.0; 2]; 50]);
        ctl.freeze(id, Held::Send(0)).unwrap();
        heard::<2>(&mut mix, 1);
        assert_eq!(frozen_sends(&mut ctl), [(0, ramp.value())], "still there");
        ctl.set_send_ramp(id, 0, ramp).unwrap();
        ctl.resume(id).unwrap();
        // Behind the short blend of the resume.
        let rest = heard::<2>(&mut mix, 110);
        assert_eq!(
            rest[30..].iter().map(|f| f[0]).collect::<Vec<_>>(),
            whole[70..].iter().map(|f| f[0]).collect::<Vec<_>>(),
            "{curve:?}"
        );
        assert_eq!(rest[109], [0.0, 0.125]);
    }
}

#[test]
fn two_sends_move_over_times_of_their_own() {
    let (mut ctl, mut mix) = setup(6);
    ctl.set_matrix(pairs(3));
    let id = ctl.play(sent(0.5, Sends::to(0, 1.0).with(2, 0.5))).unwrap();
    ctl.send_to(id, 0, 0.0, Duration::from_millis(10), Curve::LINEAR).unwrap();
    let first = heard::<3>(&mut mix, 5);
    assert_heard(&first, |i| [0.5 - 0.05 * i, 0.0, 0.25]);
    // To a bus it did not go to, begun later and longer.
    ctl.send_to(id, 1, 1.0, Duration::from_millis(20), Curve::LINEAR).unwrap();
    let both = heard::<3>(&mut mix, 30);
    assert_heard(&both, |i| [(0.25 - 0.05 * i).max(0.0), (0.025 * i).min(0.5), 0.25]);
}

#[test]
fn a_new_move_of_a_send_goes_on_from_where_it_is() {
    let (mut ctl, mut mix) = setup(2);
    ctl.set_matrix(pairs(1));
    let id = ctl.play(sent(0.5, Sends::to(0, 1.0))).unwrap();
    ctl.send_to(id, 0, 0.0, Duration::from_millis(20), Curve::LINEAR).unwrap();
    left(&mut mix, 10);
    ctl.send_to(id, 0, 1.5, Duration::from_millis(10), Curve::LINEAR).unwrap();
    let up = left(&mut mix, 15);
    assert!(all_close(&up, |i| 0.25 + 0.05 * i.min(10) as f32), "{up:?}");
    // A changed send does as well, in its own short time.
    ctl.send_to(id, 0, 0.5, Duration::from_millis(20), Curve::LINEAR).unwrap();
    left(&mut mix, 10);
    ctl.set_sends(id, Sends::to(0, 0.0)).unwrap();
    let down = left(&mut mix, 25);
    assert!(all_close(&down, |i| 0.5 - 0.025 * i.min(20) as f32), "{down:?}");
}

#[test]
fn a_held_send_stands_still_until_it_is_let_go_or_moved() {
    let (mut ctl, mut mix) = setup(4);
    ctl.set_matrix(pairs(2));
    let id = ctl.play(sent(0.5, Sends::to(0, 1.0).with(1, 1.0))).unwrap();
    for slot in [0, 1] {
        ctl.send_to(id, slot, 0.0, Duration::from_millis(20), Curve::LINEAR).unwrap();
    }
    heard::<2>(&mut mix, 5);
    ctl.hold_send(id, 0, true).unwrap();
    let held = heard::<2>(&mut mix, 10);
    assert_heard(&held, |i| [0.375, 0.375 - 0.025 * i]);
    ctl.hold_send(id, 0, false).unwrap();
    let on = heard::<2>(&mut mix, 20);
    assert_heard(&on, |i| [(0.375 - 0.025 * i).max(0.0), (0.125 - 0.025 * i).max(0.0)]);
    // Held at the very start of its way up; a new move releases it.
    ctl.send_to(id, 0, 1.0, Duration::from_millis(20), Curve::LINEAR).unwrap();
    ctl.hold_send(id, 0, true).unwrap();
    assert_heard(&heard::<2>(&mut mix, 5), |_| [0.0, 0.0]);
    ctl.send_to(id, 0, 1.0, Duration::from_millis(10), Curve::LINEAR).unwrap();
    assert_heard(&heard::<2>(&mut mix, 15), |i| [(0.05 * i).min(0.5), 0.0]);
}

#[test]
fn a_frozen_send_stays_and_tells_its_gain() {
    let (mut ctl, mut mix) = setup(4);
    ctl.set_matrix(pairs(2));
    let mut p = sent(0.5, Sends::to(0, 1.0).with(1, 1.0));
    p.gain = 0.5;
    let id = ctl.play(p).unwrap();
    for slot in [0, 1] {
        ctl.send_to(id, slot, 0.0, Duration::from_millis(20), Curve::LINEAR).unwrap();
    }
    heard::<2>(&mut mix, 5);
    ctl.freeze(id, Held::Send(0)).unwrap();
    assert_heard(&heard::<2>(&mut mix, 10), |i| [0.1875, 0.1875 - 0.0125 * i]);
    let told = frozen_sends(&mut ctl);
    assert!(matches!(told[..], [(0, gain)] if close(gain, 0.75)), "without the voice's level: {told:?}");
    // One that is held as well; nothing is left to go on.
    ctl.hold_send(id, 1, true).unwrap();
    ctl.freeze(id, Held::Send(1)).unwrap();
    ctl.hold_send(id, 1, false).unwrap();
    assert_heard(&heard::<2>(&mut mix, 30), |_| [0.1875, 0.0625]);
    let told = frozen_sends(&mut ctl);
    assert!(matches!(told[..], [(1, gain)] if close(gain, 0.25)), "{told:?}");
    // Of another move there is no send to tell of.
    ctl.freeze(id, Held::Pan).unwrap();
    heard::<2>(&mut mix, 1);
    let pan = ctl.poll_events().find_map(|e| match e {
        Event::Frozen { ramp: Held::Pan, send, .. } => Some(send),
        _ => None,
    });
    assert_eq!(pan, Some(0.0));
}

#[test]
fn a_changed_send_leaves_the_moves_of_the_others_alone() {
    let (mut ctl, mut mix) = setup(6);
    ctl.set_matrix(pairs(3));
    let id = ctl.play(sent(0.5, Sends::to(0, 1.0).with(1, 1.0).with(2, 1.0))).unwrap();
    for slot in [0, 2] {
        ctl.send_to(id, slot, 0.0, Duration::from_millis(100), Curve::LINEAR).unwrap();
    }
    heard::<3>(&mut mix, 10);
    ctl.hold_send(id, 2, true).unwrap();
    // The first and the last are on their way to silence already.
    ctl.set_sends(id, Sends::to(1, 0.5)).unwrap();
    let out = heard::<3>(&mut mix, 50);
    assert_heard(&out, |i| [0.45 - 0.005 * i, 0.5 - 0.0125 * i.min(20.0), 0.45]);
    // Another gain than they are on their way to: smoothly there, released.
    ctl.set_sends(id, Sends::to(0, 1.0).with(1, 0.5).with(2, 1.0)).unwrap();
    let out = heard::<3>(&mut mix, 30);
    assert_heard(&out, |i| {
        let done = (i / 20.0).min(1.0);
        [0.2 + 0.3 * done, 0.25, 0.45 + 0.05 * done]
    });
}

#[test]
fn a_paused_voices_send_is_moved_at_once() {
    let (mut ctl, mut mix) = setup(4);
    ctl.set_matrix(pairs(2));
    let id = ctl.play(sent(0.5, Sends::to(0, 1.0).with(1, 1.0))).unwrap();
    ctl.send_to(id, 1, 0.0, Duration::from_millis(100), Curve::LINEAR).unwrap();
    heard::<2>(&mut mix, 10);
    ctl.pause(id).unwrap();
    // 10 frames of blend, in which the voice still plays.
    heard::<2>(&mut mix, 30);
    ctl.send_to(id, 0, 0.5, Duration::from_millis(100), Curve::S).unwrap();
    heard::<2>(&mut mix, 30);
    ctl.resume(id).unwrap();
    let out = heard::<2>(&mut mix, 30);
    assert_heard(&out, |i| {
        let blend = (i / 10.0).min(1.0);
        [0.25 * blend, 0.5 * blend * (0.8 - 0.01 * i)]
    });
}

#[test]
fn the_maximum_holds_back_a_moving_send() {
    let (mut ctl, mut mix) = setup(4);
    ctl.set_matrix(pairs(2));
    let sends = Sends::to(0, 1.0).with(1, 0.5);
    let id = ctl.play(sent(0.125, sends.with_max(2.0))).unwrap();
    ctl.send_to(id, 0, 4.0, Duration::from_millis(30), Curve::LINEAR).unwrap();
    ctl.ramp(id, 2.0, Duration::from_millis(20), Curve::LINEAR, false).unwrap();
    let out = heard::<2>(&mut mix, 15);
    let level = |i: f32| 1.0 + 0.05 * i.min(20.0);
    assert_heard(&out, |i| [0.125 * (level(i) * (1.0 + 0.1 * i)).min(2.0), 0.0625 * level(i)]);
    assert!(close(out[14][0], 0.25), "it was held back: {out:?}");
    // The maximum moves by itself, the send goes on.
    ctl.set_sends(id, sends.with(0, 4.0).with_max(6.0)).unwrap();
    let out = heard::<2>(&mut mix, 30);
    assert_heard(&out, |i| {
        let (send, max) = ((2.5 + 0.1 * i).min(4.0), (2.0 + 0.2 * i).min(6.0));
        let level = level(15.0 + i);
        [0.125 * (level * send).min(max), 0.0625 * level]
    });
}

/// A mute takes effect at once on a bus nothing goes to, which tells whether a voice still does.
#[test]
fn a_voice_goes_to_a_bus_until_its_send_has_reached_silence() {
    let muted_at_once = |frames: usize, held: bool| {
        let (mut ctl, mut mix) = setup(2);
        ctl.set_matrix(pairs(1));
        let id = ctl.play(sent(0.5, Sends::to(0, 1.0))).unwrap();
        ctl.send_to(id, 0, 0.0, Duration::from_millis(10), Curve::LINEAR).unwrap();
        left(&mut mix, frames);
        ctl.hold_send(id, 0, held).unwrap();
        left(&mut mix, 1);
        ctl.mute_bus(0, true).unwrap();
        ctl.play(sent(0.5, Sends::to(0, 1.0))).unwrap();
        left(&mut mix, 1)[0] == 0.0
    };
    assert!(!muted_at_once(8, false) && !muted_at_once(9, true), "still on its way");
    assert!(!muted_at_once(9, false), "the last frame of the way");
    assert!(muted_at_once(10, false) && muted_at_once(10, true), "silent");
}

#[test]
fn a_send_that_cannot_move_is_ignored() {
    let (mut ctl, mut mix) = setup(2);
    ctl.set_matrix(pairs(1));
    let id = ctl.play(sent(0.25, Sends::to(0, 1.0))).unwrap();
    let mut p = VoiceParams::new(constant_buffer(100, 0.5));
    p.out = VoiceOut::Direct(0);
    let direct = ctl.play(p).unwrap();
    for (id, slot) in [(id, MAX_BUSSES), (id, usize::MAX), (direct, 0)] {
        ctl.send_to(id, slot, 0.0, Duration::ZERO, Curve::LINEAR).unwrap();
        ctl.hold_send(id, slot, true).unwrap();
        ctl.freeze(id, Held::Send(slot)).unwrap();
    }
    assert_eq!(left(&mut mix, 10), [0.75; 10]);
    assert_eq!(frozen_sends(&mut ctl), []);
}

#[test]
fn fader_moves_and_a_new_one_goes_on_from_there() {
    let (mut ctl, mut mix) = setup(2);
    ctl.set_matrix(pairs(1));
    ctl.play(sent(0.5, Sends::to(0, 1.0))).unwrap();
    ctl.set_bus(0, 0.0, Duration::from_millis(10), Curve::LINEAR).unwrap();
    let down = left(&mut mix, 5);
    assert!(all_close(&down, |i| 0.5 - 0.05 * i as f32), "{down:?}");
    ctl.set_bus(0, 1.5, Duration::from_millis(4), Curve::LINEAR).unwrap();
    let up = left(&mut mix, 6);
    assert!(all_close(&up, |i| 0.25 + 0.125 * i.min(4) as f32), "{up:?}");
    // Along a curve in dB, over blocks of any length.
    ctl.set_bus(0, 0.015, Duration::from_millis(400), Curve::decibel(-60.0, Shape::Linear)).unwrap();
    let fall = [left(&mut mix, 100), left(&mut mix, 301)].concat();
    assert!(all_close(&fall, |i| 0.75 * 10f32.powf(-2.0 * i as f32 / 400.0)), "{fall:?}");
}

#[test]
fn a_fader_moves_on_time_while_its_bus_is_silent() {
    let (mut ctl, mut mix) = setup(2);
    ctl.set_matrix(pairs(1));
    ctl.set_bus(0, 0.0, Duration::from_millis(1000), Curve::LINEAR).unwrap();
    left(&mut mix, 500);
    ctl.play(sent(0.5, Sends::to(0, 1.0))).unwrap();
    assert!(close(left(&mut mix, 1)[0], 0.25));
}

#[test]
fn a_mute_is_smooth_turns_around_and_leaves_the_fader_alone() {
    let (mut ctl, mut mix) = setup(2);
    ctl.set_matrix(pairs(1));
    ctl.play(sent(1.0, Sends::to(0, 1.0))).unwrap();
    ctl.set_bus(0, 0.5, Duration::ZERO, Curve::LINEAR).unwrap();
    left(&mut mix, 1);
    ctl.mute_bus(0, true).unwrap();
    let down = left(&mut mix, 10);
    assert!(all_close(&down, |i| 0.5 - 0.025 * i as f32), "{down:?}");
    ctl.mute_bus(0, false).unwrap();
    let up = left(&mut mix, 25);
    assert!(all_close(&up, |i| 0.25 + 0.0125 * i.min(20) as f32), "{up:?}");
    ctl.mute_bus(0, true).unwrap();
    ctl.set_bus(0, 1.0, Duration::from_millis(30), Curve::LINEAR).unwrap();
    assert_eq!(left(&mut mix, 50)[20..], [0.0; 30]);
    ctl.mute_bus(0, false).unwrap();
    assert_eq!(left(&mut mix, 21)[20], 1.0, "the fader went on");
}

#[test]
fn a_mute_and_a_matrix_set_before_the_first_voice_hold_from_its_first_sample() {
    let (mut ctl, mut mix) = setup(4);
    left(&mut mix, 10);
    ctl.set_matrix(pairs(2));
    ctl.mute_bus(1, true).unwrap();
    ctl.play(sent(0.5, Sends::to(0, 1.0).with(1, 1.0))).unwrap();
    let mut out = vec![0.0; 3 * 4];
    mix.process(&mut out);
    assert!(out.chunks(4).all(|f| f == [0.5, 0.5, 0.0, 0.0]), "{out:?}");
}

#[test]
fn the_matrix_has_gains_and_sums_to_mono() {
    let (mut ctl, mut mix) = setup(5);
    let samples = [0.5, 0.25].repeat(100);
    let mut p = VoiceParams::new(Arc::new(AudioBuffer::from_interleaved_stereo(RATE, samples)));
    p.out = VoiceOut::Busses(Sends::to(0, 1.0));
    ctl.set_matrix(Matrix::new([
        point(0, Side::Left, 0, 0.5),
        point(0, Side::Right, 0, 0.5),
        point(0, Side::Right, 2, 1.0),
        point(0, Side::Left, 3, 0.1),
        // Twice: the last counts. Without a gain, of no bus or on no channel: nothing.
        point(0, Side::Left, 3, 2.0),
        point(0, Side::Left, 4, f32::NAN),
        point(MAX_BUSSES, Side::Left, 4, 1.0),
        point(0, Side::Left, 5, 1.0),
        point(0, Side::Left, usize::MAX, 1.0),
    ]));
    ctl.play(p).unwrap();
    let mut out = vec![0.0; 300 * 5];
    mix.process(&mut out);
    assert!(out.chunks(5).take(100).all(|f| f == [0.375, 0.0, 0.25, 1.0, 0.0]), "{:?}", &out[..5]);
    assert!(out.chunks(5).skip(100).all(|f| f == [0.0; 5]));
}

#[test]
fn a_new_matrix_crossfades_and_leaves_what_both_have_alone() {
    let (mut ctl, mut mix) = setup(3);
    let first = [point(0, Side::Left, 0, 0.7), point(0, Side::Left, 1, 1.0)];
    ctl.set_matrix(Matrix::new(first));
    ctl.play(sent(0.3, Sends::to(0, 1.0))).unwrap();
    left(&mut mix, 3);
    let _ = ctl.poll_events().count();
    ctl.set_matrix(Matrix::new([first[0], point(0, Side::Left, 2, 0.5)]));
    let mut out = vec![0.0; 30 * 3];
    mix.process(&mut out);
    for (i, f) in out.chunks(3).enumerate() {
        let done = (i as f32 / 20.0).min(1.0);
        assert_eq!(f[0], 0.3 * 0.7, "bit for bit");
        assert!(close(f[1], 0.3 * (1.0 - done)) && close(f[2], 0.15 * done), "{i}: {f:?}");
    }
    assert_eq!(out[29 * 3 + 1..], [0.0, 0.3 * 0.5]);
}

/// A matrix waits for the crossfade before it; of those set meanwhile only the newest is taken.
#[test]
fn of_matrices_in_quick_succession_the_newest_wins() {
    let (mut ctl, mut mix) = setup(4);
    let on = |c: usize| Matrix::new([point(0, Side::Left, c, 1.0)]);
    ctl.set_matrix(on(0));
    ctl.play(sent(0.5, Sends::to(0, 1.0))).unwrap();
    left(&mut mix, 1);
    assert_eq!(ctl.poll_events().count(), 1, "`Started`: the matrix before is no event");
    (1..4).for_each(|c| ctl.set_matrix(on(c)));
    let mut out = vec![0.0; 10 * 4];
    mix.process(&mut out);
    let _ = ctl.poll_events().count();
    assert!(!ctl.matrix_settled(), "crossfading, and another waits");
    // Halfway to channel 2, which goes on; no other is heard.
    mix.process(&mut out);
    for (i, f) in out.chunks(4).enumerate() {
        let done = 0.5 + i as f32 / 20.0;
        assert!(close(f[0], 0.5 * (1.0 - done)) && close(f[1], 0.5 * done), "{i}: {f:?}");
        assert_eq!(f[2..], [0.0, 0.0]);
    }
    // Over: the next one goes at once and passes over channel 3, still waiting; the newest after it waits for a poll.
    ctl.set_matrix(on(2));
    ctl.set_matrix(on(0));
    ctl.set_matrix(on(3));
    for _ in 0..2 {
        mix.process(&mut out);
        assert!(out.chunks(4).all(|f| f[0] == 0.0 && f[3] == 0.0), "{out:?}");
    }
    mix.process(&mut out);
    assert!(out.chunks(4).all(|f| f == [0.0, 0.0, 0.5, 0.0]), "{out:?}");
    let _ = ctl.poll_events().count();
    for _ in 0..2 {
        mix.process(&mut out);
        assert!(out.chunks(4).all(|f| f[0] == 0.0 && f[1] == 0.0), "{out:?}");
    }
    mix.process(&mut out);
    assert!(out.chunks(4).all(|f| f == [0.0, 0.0, 0.0, 0.5]), "{out:?}");
    // Back to the one in force while nothing is on its way: nothing to do.
    assert!(!ctl.matrix_settled(), "not known yet");
    let _ = ctl.poll_events().count();
    assert!(ctl.matrix_settled());
    ctl.set_matrix(on(3));
    assert!(ctl.matrix_settled());
    mix.process(&mut out);
    assert!(out.chunks(4).all(|f| f == [0.0, 0.0, 0.0, 0.5]));
}

#[test]
fn a_matrix_is_not_lost_to_full_queues() {
    let (mut ctl, mut mix) = setup(4);
    let on = |c: usize| Matrix::new([point(0, Side::Left, c, 1.0)]);
    let id = ctl.play(sent(0.5, Sends::to(0, 1.0))).unwrap();
    // No room for the command: sent by a later poll.
    while ctl.stop(VoiceId(0)).is_ok() {}
    ctl.set_matrix(on(0));
    let mut out = vec![0.0; 30 * 4];
    mix.process(&mut out);
    let _ = ctl.poll_events().count();
    mix.process(&mut out);
    mix.process(&mut out);
    assert!(out.chunks(4).all(|f| f == [0.5, 0.0, 0.0, 0.0]), "{out:?}");
    let _ = ctl.poll_events().count();
    // No room for events: rejected voices fill the queue while the matrix takes over, a frame per callback.
    for _ in 1..64 {
        ctl.play(sent(0.0, Sends::NONE)).unwrap();
    }
    ctl.set_matrix(on(1));
    mix.process(&mut out[..4]);
    let freed = (0..5).map(|_| {
        for _ in 0..1000 {
            ctl.play(sent(0.0, Sends::NONE)).unwrap();
        }
        counting::allocations(|| mix.process(&mut out[..4]))
    });
    assert_eq!(freed.sum::<usize>(), 0);
    ctl.stop(id).unwrap();
    let freed = counting::allocations(|| (0..3).for_each(|_| mix.process(&mut out)));
    assert_eq!(freed, 0, "neither matrix nor voice freed there");
    assert!(out.chunks(4).all(|f| f == [0.0, 0.5, 0.0, 0.0]), "it took over all the same: {out:?}");
    ctl.set_matrix(on(2));
    for _ in 0..6 {
        let _ = ctl.poll_events().count();
        mix.process(&mut out);
    }
    assert!(mix.active_voices() < 64 && finished(&mut ctl).is_empty(), "the stopped one ended");
    ctl.stop_all().unwrap();
    mix.process(&mut out);
    ctl.play(sent(0.5, Sends::to(0, 1.0))).unwrap();
    mix.process(&mut out);
    assert_eq!(out[29 * 4..], [0.0, 0.0, 0.5, 0.0], "the newest matrix got through");
}

#[test]
fn slots_out_of_range_are_ignored() {
    let (mut ctl, mut mix) = setup(2);
    ctl.set_matrix(Matrix::new(
        [MAX_BUSSES - 1, MAX_BUSSES, usize::MAX].map(|s| point(s, Side::Left, 0, 1.0)),
    ));
    for slot in [MAX_BUSSES, usize::MAX] {
        ctl.set_bus(slot, 0.0, Duration::ZERO, Curve::LINEAR).unwrap();
        ctl.mute_bus(slot, true).unwrap();
        assert_eq!(Sends::to(slot, 1.0), Sends::NONE);
    }
    ctl.play(sent(0.5, Sends::to(MAX_BUSSES - 1, 1.0))).unwrap();
    assert_eq!(left(&mut mix, 3), [0.5; 3], "the last slot works");
}

#[test]
fn bad_samples_of_a_voice_leave_its_bus_and_the_others_alone() {
    let (mut ctl, mut mix) = setup(4);
    ctl.set_matrix(pairs(2));
    let mut samples = vec![0.0; 40];
    (samples[4], samples[8], samples[12]) = (f32::NAN, f32::INFINITY, f32::NEG_INFINITY);
    let mut bad = VoiceParams::new(Arc::new(AudioBuffer::from_interleaved_stereo(RATE, samples)));
    bad.out = VoiceOut::Busses(Sends::to(0, 1.0));
    let id = ctl.play(bad).unwrap();
    ctl.play(sent(0.25, Sends::to(0, 1.0).with(1, 1.0))).unwrap();
    // On its way to the other bus from a gain of 0: 0 × ∞ would be NaN.
    ctl.set_sends(id, Sends::to(0, 1.0).with(1, 1e-9)).unwrap();
    let mut out = vec![0.0; 20 * 4];
    mix.process(&mut out);
    for (i, f) in out.chunks(4).enumerate() {
        let want = [(4, 1.0), (6, -1.0)].into_iter().find(|w| w.0 == i).map_or(0.25, |w| w.1);
        assert_eq!(f[..2], [want, 0.25], "{i}");
        assert!(close(f[2], 0.25) && f[3] == 0.25, "{i}: {f:?}");
    }
}

/// Everything that moves, with voices at every rate, a pre-roll and events, in one long buffer and in one of the same
/// length per callback: long buffers are rendered in blocks, which must not be heard.
#[test]
fn long_buffers_give_the_samples_of_short_ones() {
    let render = |callback: usize| {
        let (mut ctl, mut mix) = setup(6);
        ctl.set_matrix(pairs(2));
        let mut ids = Vec::new();
        for rate in [1.0, 0.7] {
            let mut p = VoiceParams::new(ramp_buffer(3000));
            p.out = VoiceOut::Busses(Sends::to(0, 0.4).with(1, 0.2).with_max(0.3));
            p.rate = rate;
            p.pitch = rate;
            p.loops = [LoopRegion { start: 100, end: 350, repeats: Some(2), delay: 30 }].into();
            p.loop_crossfade_frames = 16;
            p.end_fade_frames = 200;
            p.gain = 0.3;
            ids.push(ctl.play(p).unwrap());
        }
        mix.process(&mut [0.0; 6 * 6]);
        ctl.set_bus(0, 0.2, Duration::from_millis(900), Curve::decibel(-60.0, Shape::S)).unwrap();
        ctl.mute_bus(1, true).unwrap();
        ctl.set_matrix(Matrix::new([point(0, Side::Left, 4, 0.8), point(1, Side::Right, 1, 1.0)]));
        ctl.set_sends(ids[0], Sends::to(1, 1.0)).unwrap();
        ctl.send_to(ids[1], 0, 1.0, Duration::from_millis(777), Curve::fader(-60.0, Shape::S)).unwrap();
        ctl.ramp(ids[1], 2.0, Duration::from_millis(700), Curve::S, false).unwrap();
        ctl.fade_out(ids[0], Duration::from_millis(1111), Curve::LINEAR).unwrap();
        let mut out = vec![0.0; 6 * 6000];
        out.chunks_mut(callback * 6).for_each(|block| mix.process(block));
        out
    };
    let whole = render(6000);
    assert!(whole.iter().any(|s| s.abs() > 0.1));
    for callback in [1, 7, 256, 257, 1000] {
        assert!(same(&whole, &render(callback)), "{callback}");
    }
}

#[test]
fn busses_never_allocate_on_the_audio_thread() {
    let (mut ctl, mut mix) = setup(8);
    let mut out = vec![0.0; 700 * 8];
    let mut total = 0;
    let all = (0..MAX_BUSSES).fold(Sends::NONE, |s, slot| s.with(slot, 0.1));
    let ids: Vec<_> = (0..8).map(|_| ctl.play(sent(0.1, all)).unwrap()).collect();
    for round in 0..12 {
        ctl.set_matrix(Matrix::new((0..MAX_BUSSES).flat_map(|b| Matrix::pair(b, (b + round) % 9))));
        for slot in 0..MAX_BUSSES {
            ctl.set_bus(slot, 0.1 * round as f32, Duration::from_millis(30), Curve::S).unwrap();
            ctl.mute_bus(slot, round % 2 == 0).unwrap();
        }
        ctl.set_sends(ids[round % 8], Sends::to(round, 3.0).with_max(0.2)).unwrap();
        for slot in 0..MAX_BUSSES {
            let (id, gain) = (ids[(round + 1) % 8], (slot % 3) as f32);
            ctl.send_to(id, slot, gain, Duration::from_millis(50), Curve::decibel(-60.0, Shape::S)).unwrap();
            ctl.hold_send(id, slot, slot % 4 == 0).unwrap();
            if slot % 5 == 0 {
                ctl.freeze(id, Held::Send(slot)).unwrap();
            }
        }
        for frames in [5, 700] {
            total += counting::allocations(|| mix.process(&mut out[..frames * 8]));
        }
        let _ = ctl.poll_events().count();
    }
    assert_eq!(total, 0);
}

/// The levels at which the busses' faders were frozen, among the pending events.
fn frozen_busses(ctl: &mut Controller) -> Vec<(usize, f32)> {
    ctl.poll_events()
        .filter_map(|e| match e {
            Event::BusFrozen { slot, gain } => Some((slot, gain)),
            _ => None,
        })
        .collect()
}

#[test]
fn a_held_fader_stands_still_and_goes_on_later() {
    let (mut ctl, mut mix) = setup(2);
    ctl.set_matrix(pairs(1));
    ctl.play(sent(0.5, Sends::to(0, 1.0))).unwrap();
    ctl.set_bus(0, 0.0, Duration::from_millis(10), Curve::LINEAR).unwrap();
    left(&mut mix, 4);
    ctl.hold_bus(0, true).unwrap();
    // Over more than a block.
    let held = left(&mut mix, 600);
    assert!(all_close(&held, |_| 0.3), "{held:?}");
    ctl.hold_bus(0, true).unwrap();
    assert!(all_close(&left(&mut mix, 5), |_| 0.3), "held twice is held");
    ctl.hold_bus(0, false).unwrap();
    let rest = left(&mut mix, 8);
    assert!(all_close(&rest, |i| 0.05 * 6usize.saturating_sub(i) as f32), "{rest:?}");
}

#[test]
fn a_new_move_releases_a_held_fader() {
    let (mut ctl, mut mix) = setup(2);
    ctl.set_matrix(pairs(1));
    ctl.play(sent(0.5, Sends::to(0, 1.0))).unwrap();
    ctl.set_bus(0, 0.0, Duration::from_millis(10), Curve::LINEAR).unwrap();
    left(&mut mix, 4);
    ctl.hold_bus(0, true).unwrap();
    left(&mut mix, 7);
    ctl.set_bus(0, 1.0, Duration::from_millis(4), Curve::LINEAR).unwrap();
    let up = left(&mut mix, 2);
    assert!(all_close(&up, |i| 0.3 + 0.05 * i as f32), "from where it was held: {up:?}");
    ctl.hold_bus(0, false).unwrap();
    let up = left(&mut mix, 4);
    assert!(all_close(&up, |i| 0.4 + 0.05 * i.min(2) as f32), "letting go later changes nothing: {up:?}");
    // Nothing to hold: the level stays, and the next move is not held either.
    ctl.hold_bus(0, true).unwrap();
    assert!(all_close(&left(&mut mix, 5), |_| 0.5));
    ctl.set_bus(0, 0.0, Duration::from_millis(5), Curve::LINEAR).unwrap();
    let down = left(&mut mix, 6);
    assert!(all_close(&down, |i| 0.5 - 0.1 * i as f32), "{down:?}");
}

#[test]
fn a_frozen_fader_stays_where_it_is_and_tells_its_level() {
    for held in [false, true] {
        let (mut ctl, mut mix) = setup(2);
        ctl.set_matrix(pairs(1));
        ctl.play(sent(0.5, Sends::to(0, 1.0))).unwrap();
        ctl.set_bus(0, 0.0, Duration::from_millis(10), Curve::LINEAR).unwrap();
        left(&mut mix, 4);
        if held {
            ctl.hold_bus(0, true).unwrap();
            left(&mut mix, 9);
        }
        ctl.freeze_bus(0).unwrap();
        assert!(all_close(&left(&mut mix, 300), |_| 0.3), "held: {held}");
        assert!(matches!(frozen_busses(&mut ctl)[..], [(0, gain)] if close(gain, 0.6)), "held: {held}");
        // Nothing is left to go on, and a new move starts from there.
        ctl.hold_bus(0, false).unwrap();
        assert!(all_close(&left(&mut mix, 20), |_| 0.3), "held: {held}");
        ctl.set_bus(0, 1.0, Duration::from_millis(4), Curve::LINEAR).unwrap();
        assert!(all_close(&left(&mut mix, 6), |i| 0.3 + 0.05 * i.min(4) as f32), "held: {held}");
        assert!(frozen_busses(&mut ctl).is_empty(), "told once");
    }
}

#[test]
fn freezing_answers_for_a_fader_at_rest_but_not_for_one_moved_again() {
    let (mut ctl, mut mix) = setup(2);
    ctl.set_bus(3, 0.25, Duration::ZERO, Curve::LINEAR).unwrap();
    ctl.set_bus(4, 0.0, Duration::from_millis(10), Curve::LINEAR).unwrap();
    for slot in [3, 4, MAX_BUSSES, usize::MAX] {
        ctl.freeze_bus(slot).unwrap();
        ctl.hold_bus(slot, false).unwrap();
    }
    ctl.set_bus(4, 0.5, Duration::ZERO, Curve::LINEAR).unwrap();
    left(&mut mix, 1);
    assert_eq!(frozen_busses(&mut ctl), [(3, 0.25)]);
}

#[test]
fn a_mute_moves_while_the_fader_is_held() {
    let (mut ctl, mut mix) = setup(2);
    ctl.set_matrix(pairs(1));
    ctl.play(sent(1.0, Sends::to(0, 1.0))).unwrap();
    ctl.set_bus(0, 0.0, Duration::from_millis(10), Curve::LINEAR).unwrap();
    left(&mut mix, 5);
    ctl.hold_bus(0, true).unwrap();
    ctl.mute_bus(0, true).unwrap();
    let down = left(&mut mix, 25);
    assert!(all_close(&down, |i| 0.5 - 0.025 * i.min(20) as f32), "{down:?}");
    ctl.mute_bus(0, false).unwrap();
    let up = left(&mut mix, 25);
    assert!(all_close(&up, |i| 0.025 * i.min(20) as f32), "{up:?}");
    // Muted, the fader goes on; frozen, it tells its own level.
    ctl.hold_bus(0, false).unwrap();
    ctl.mute_bus(0, true).unwrap();
    left(&mut mix, 2);
    ctl.freeze_bus(0).unwrap();
    left(&mut mix, 30);
    assert!(matches!(frozen_busses(&mut ctl)[..], [(0, gain)] if close(gain, 0.3)));
}

#[test]
fn a_silent_bus_is_held_and_frozen_like_one_that_sounds() {
    let (mut ctl, mut mix) = setup(4);
    ctl.set_matrix(pairs(2));
    for slot in [0, 1] {
        ctl.set_bus(slot, 0.0, Duration::from_millis(1000), Curve::LINEAR).unwrap();
    }
    left(&mut mix, 300);
    ctl.hold_bus(0, true).unwrap();
    ctl.freeze_bus(1).unwrap();
    left(&mut mix, 700);
    assert!(matches!(frozen_busses(&mut ctl)[..], [(1, gain)] if close(gain, 0.7)));
    ctl.hold_bus(0, false).unwrap();
    left(&mut mix, 200);
    ctl.play(sent(1.0, Sends::to(0, 1.0).with(1, 1.0))).unwrap();
    let mut out = [0.0; 4];
    mix.process(&mut out);
    assert!(close(out[0], 0.5) && close(out[2], 0.7), "{out:?}");
}
