//! Ducking by level. At 1 kHz a slot answers 256 frames after what it hears.

use super::*;

const DUCK_DELAY: usize = 256;

/// Down to `gain` at 0.5, in even steps: 100 frames down, 50 of hold, 200 back.
fn ducking(gain: f32) -> DuckSettings {
    DuckSettings {
        gain,
        threshold: 0.5,
        release_threshold: 0.5,
        hold_frames: 50,
        attack_frames: 100,
        attack_curve: Curve::LINEAR,
        release_frames: 200,
        release_curve: Curve::LINEAR,
        low_cut: false,
    }
}

/// A voice that feeds slots on the device's second pair: so many frames at each level.
fn feeding(feeds: u64, spans: &[(usize, f32)]) -> VoiceParams {
    let samples = spans.iter().flat_map(|&(frames, value)| vec![value; frames * 2]).collect();
    let mut p = VoiceParams::new(Arc::new(AudioBuffer::from_interleaved_stereo(RATE, samples)));
    p.out = VoiceOut::Direct(2);
    p.feeds = feeds;
    p
}

/// An endless voice at 1 on the first pair that obeys slots, so what is heard is their gain.
fn obeying(obeys: u64) -> VoiceParams {
    let mut p = VoiceParams::new(constant_buffer(1000, 1.0));
    p.loops = [vamp(0, 1000)].into();
    p.obeys = obeys;
    p
}

/// A gain that goes in straight lines from point to point.
fn lines<const N: usize>(points: [(usize, f32); N]) -> impl Fn(usize) -> f32 {
    move |at| {
        let next = points.iter().position(|p| p.0 > at).unwrap_or(points.len());
        let Some(&(from, a)) = next.checked_sub(1).and_then(|i| points.get(i)) else { return points[0].1 };
        let Some(&(to, b)) = points.get(next) else { return a };
        a + (b - a) * (at - from) as f32 / (to - from) as f32
    }
}

/// Level and whether it is down of each report of `slot`, and the slots that became free.
fn duck_events(ctl: &mut Controller, slot: usize) -> (Vec<(f32, bool)>, Vec<usize>) {
    let (mut levels, mut free) = (Vec::new(), Vec::new());
    for e in ctl.poll_events() {
        match e {
            Event::DuckLevel { slot: s, level, down } if s == slot => levels.push((level, down)),
            Event::DuckFree { slot } => free.push(slot),
            _ => {}
        }
    }
    (levels, free)
}

#[test]
fn a_slot_moves_exactly_with_what_it_hears_whatever_the_callbacks() {
    let render = |callback: usize| {
        let (mut ctl, mut mix) = setup(4);
        ctl.set_duck_slot(3, ducking(0.2)).unwrap();
        ctl.play(feeding(1 << 3, &[(300, 0.4), (100, 0.5), (900, 0.4)])).unwrap();
        ctl.play(obeying(1 << 3)).unwrap();
        let mut out = vec![0.0; 1300 * 4];
        out.chunks_mut(callback * 4).for_each(|block| mix.process(block));
        out
    };
    let whole = render(1300);
    let gain: Vec<f32> = whole.chunks(4).map(|f| f[0]).collect();
    // Loud from 300 to 399, so the way back begins 50 frames after 399.
    let (down, up) = (DUCK_DELAY + 300, DUCK_DELAY + 399 + 50);
    let want = lines([(down, 1.0), (down + 100, 0.2), (up, 0.2), (up + 200, 1.0)]);
    assert!(all_close(&gain, want), "{gain:?}");
    // At rest before and after, and what feeds it is not touched.
    assert!(gain[..=down].iter().chain(&gain[up + 200..]).all(|&g| g == 1.0));
    assert!(whole.chunks(4).take(300).all(|f| f[2] == 0.4));
    for callback in [1, 7, 100, 256, 257, 1000] {
        assert!(same(&whole, &render(callback)), "{callback}");
    }
}

#[test]
fn a_slot_turning_around_goes_on_from_where_it_is() {
    let (mut ctl, mut mix) = setup(4);
    ctl.set_duck_slot(0, ducking(0.0)).unwrap();
    // Open for the hold only: half of the way down, then half of the way from there up, then down for good.
    ctl.play(feeding(1, &[(1, 1.0), (149, 0.0), (800, 1.0)])).unwrap();
    ctl.play(obeying(1)).unwrap();
    let d = DUCK_DELAY;
    let want = lines([(d, 1.0), (d + 50, 0.5), (d + 150, 0.75), (d + 250, 0.0)]);
    let got = left(&mut mix, 700);
    assert!(all_close(&got, want), "{got:?}");
}

#[test]
fn a_slot_follows_its_curves() {
    let (mut ctl, mut mix) = setup(4);
    let (attack_curve, release_curve) =
        (Curve::decibel(-60.0, Shape::S), Curve::decibel(-60.0, Shape::EaseOut));
    ctl.set_duck_slot(0, DuckSettings { attack_curve, release_curve, ..ducking(0.1) }).unwrap();
    ctl.play(feeding(1, &[(100, 1.0)])).unwrap();
    ctl.play(obeying(1)).unwrap();
    let got = left(&mut mix, 900);
    let mut ramp = Ramp::constant(1.0);
    ramp.start(0.1, 100, attack_curve);
    let down: Vec<f32> = (0..149).map(|_| ramp.tick()).collect();
    ramp.start(1.0, 200, release_curve);
    let up: Vec<f32> = (0..300).map(|_| ramp.tick()).collect();
    assert_eq!(got[DUCK_DELAY..][..149], down);
    assert_eq!(got[DUCK_DELAY + 149..][..300], up);
}

#[test]
fn voices_feeding_one_slot_are_heard_together_in_any_order() {
    let render = |order: [usize; 3], second: f32| {
        let (mut ctl, mut mix) = setup(4);
        ctl.set_duck_slot(0, ducking(0.5)).unwrap();
        let mut resampled = obeying(1);
        (resampled.rate, resampled.pitch) = (0.7, 0.7);
        let voices = [feeding(1, &[(1000, 0.3)]), feeding(1, &[(20, 0.0), (980, second)]), resampled];
        for i in order {
            ctl.play(voices[i].clone()).unwrap();
        }
        // (The interpolation rings where the file begins.)
        left(&mut mix, 1000).split_off(30)
    };
    let ducked = render([0, 1, 2], 0.3);
    let down = DUCK_DELAY + 20 - 30;
    assert!(all_close(&ducked, lines([(down, 1.0), (down + 100, 0.5)])), "{ducked:?}");
    for order in [[2, 1, 0], [1, 2, 0], [0, 2, 1]] {
        assert!(same(&ducked, &render(order, 0.3)), "{order:?}");
    }
    assert!(all_close(&render([0, 1, 2], 0.1), |_| 1.0), "neither is loud enough, nor both");
}

#[test]
fn the_strongest_duck_counts() {
    let (mut ctl, mut mix) = setup(4);
    ctl.set_duck_slot(0, DuckSettings { attack_frames: 0, ..ducking(0.6) }).unwrap();
    ctl.set_duck_slot(63, DuckSettings { attack_frames: 0, ..ducking(0.4) }).unwrap();
    ctl.play(feeding(1, &[(3000, 1.0)])).unwrap();
    ctl.play(feeding(1 << 63, &[(200, 0.0), (300, 1.0), (2500, 0.0)])).unwrap();
    let id = ctl.play(obeying(1 | 1 << 63)).unwrap();
    let got = left(&mut mix, DUCK_DELAY + 300);
    assert!(all_close(&got, |i| match i {
        i if i < DUCK_DELAY => 1.0,
        i if i < DUCK_DELAY + 200 => 0.6,
        _ => 0.4,
    }));
    // Its own duck is one of them, whichever way they compare.
    ctl.set_duck(id, 0.5, Duration::ZERO, Curve::LINEAR).unwrap();
    assert!(all_close(&left(&mut mix, 100), |_| 0.4));
    ctl.set_duck(id, 0.1, Duration::ZERO, Curve::LINEAR).unwrap();
    assert!(all_close(&left(&mut mix, 100), |_| 0.1));
    ctl.set_duck(id, 0.5, Duration::ZERO, Curve::LINEAR).unwrap();
    left(&mut mix, 1000);
    assert!(all_close(&left(&mut mix, 10), |_| 0.5), "the second slot is up again");
    ctl.set_duck(id, 1.0, Duration::ZERO, Curve::LINEAR).unwrap();
    assert!(all_close(&left(&mut mix, 10), |_| 0.6));
}

#[test]
fn voices_ducking_each_other_do_not_pump() {
    let (mut ctl, mut mix) = setup(4);
    ctl.set_duck_slot(0, ducking(0.0)).unwrap();
    ctl.set_duck_slot(1, ducking(0.25)).unwrap();
    let mut a = obeying(1 << 1);
    a.feeds = 1;
    let mut b = obeying(1);
    (b.feeds, b.out) = (1 << 1, VoiceOut::Direct(2));
    ctl.play(a).unwrap();
    ctl.play(b).unwrap();
    let mut out = vec![0.0; 4 * 5000];
    mix.process(&mut out);
    let late = &out[4 * (DUCK_DELAY + 100)..];
    assert!(late.chunks(4).all(|f| close(f[0], 0.25) && f[2] == 0.0));
}

#[test]
fn the_low_cut_leaves_rumble_out() {
    let heard = |freq: f32, low_cut: bool| {
        let (mut ctl, mut mix) = setup_hz(0);
        let settings = DuckSettings { threshold: 0.01, release_threshold: 0.01, low_cut, ..ducking(0.0) };
        ctl.set_duck_slot(0, settings).unwrap();
        let mut p = VoiceParams::new(sine_buffer(freq, 2.0));
        // (Not cut off at its start or end, which is heard far above the rumble.)
        (p.fade_in_frames, p.fade_in_curve) = (24_000, Curve::S);
        p.feeds = 1;
        ctl.play(p).unwrap();
        left(&mut mix, 90_000);
        let levels = duck_events(&mut ctl, 0).0;
        (levels.iter().any(|l| l.1), levels.iter().map(|l| l.0).fold(0.0, f32::max))
    };
    let peak = |freq: f32| heard(freq, false).1;
    assert!(heard(30.0, false).0, "without it a rumble opens");
    let (opened, level) = heard(30.0, true);
    assert!(!opened && level < 0.01 * peak(30.0), "{level}");
    let (opened, level) = heard(300.0, true);
    assert!(opened && level > 0.97 * peak(300.0), "{level}");
}

#[test]
fn a_slot_stays_down_until_the_release_threshold() {
    let (mut ctl, mut mix) = setup(4);
    ctl.set_duck_slot(0, DuckSettings { release_threshold: 0.25, ..ducking(0.0) }).unwrap();
    ctl.play(feeding(1, &[(200, 0.4), (10, 0.6), (400, 0.4), (400, 0.2)])).unwrap();
    ctl.play(obeying(1)).unwrap();
    let got = left(&mut mix, 1200);
    let (down, up) = (DUCK_DELAY + 200, DUCK_DELAY + 609 + 50);
    assert!(all_close(&got, lines([(down, 1.0), (down + 100, 0.0), (up, 0.0), (up + 200, 1.0)])), "{got:?}");
}

#[test]
fn the_hold_bridges_gaps_and_has_a_least_length() {
    let gain = |hold_frames: u32, gap: usize| {
        let (mut ctl, mut mix) = setup(4);
        ctl.set_duck_slot(0, DuckSettings { hold_frames, ..ducking(0.0) }).unwrap();
        ctl.play(feeding(1, &[(200, 1.0), (gap, 0.0), (400, 1.0)])).unwrap();
        ctl.play(obeying(1)).unwrap();
        left(&mut mix, DUCK_DELAY + 600)[DUCK_DELAY + 100..].to_vec()
    };
    // Back 50 frames after the last that was loud: 49 silent ones between two are not noticed, 50 are for one frame.
    assert!(gain(50, 49).iter().all(|&g| g == 0.0));
    let one = gain(50, 51);
    assert!(one[..150].iter().all(|&g| g == 0.0) && one[150] > 0.0, "{one:?}");
    // 25 ms at least.
    assert!(gain(0, 24).iter().all(|&g| g == 0.0));
    assert!(gain(0, 26).iter().any(|&g| g > 0.0));
}

#[test]
fn a_voice_that_is_not_heard_feeds_nothing() {
    // The pause and the stop blend out over 10 frames: the last above 0.55 is their fifth.
    let settings = DuckSettings { threshold: 0.55, release_threshold: 0.55, ..ducking(0.0) };
    let released = |act: &dyn Fn(&mut Controller, VoiceId), last: usize| {
        let (mut ctl, mut mix) = setup(4);
        ctl.set_duck_slot(0, settings).unwrap();
        let id = ctl.play(feeding(1, &[(400, 1.0)])).unwrap();
        ctl.play(obeying(1)).unwrap();
        let mut got = left(&mut mix, 300);
        act(&mut ctl, id);
        got.extend(left(&mut mix, 700));
        let up = DUCK_DELAY + last + 50;
        let want = lines([(DUCK_DELAY, 1.0), (DUCK_DELAY + 100, 0.0), (up, 0.0), (up + 200, 1.0)]);
        assert!(all_close(&got, want), "{last}: {got:?}");
        (ctl, mix, id)
    };
    released(&|ctl, id| ctl.stop(id).unwrap(), 304);
    released(&|_, _| {}, 399);
    let (mut ctl, mut mix, id) = released(&|ctl, id| ctl.pause(id).unwrap(), 304);
    // Resumed it is heard again, blending in: from its sixth frame on.
    ctl.resume(id).unwrap();
    let got = left(&mut mix, 400);
    assert!(all_close(&got[..DUCK_DELAY + 40], lines([(DUCK_DELAY + 6, 1.0), (DUCK_DELAY + 106, 0.0)])));
    // One that starts paused.
    let (mut ctl, mut mix) = setup(4);
    ctl.set_duck_slot(0, settings).unwrap();
    ctl.play(VoiceParams { paused: true, ..feeding(1, &[(400, 1.0)]) }).unwrap();
    ctl.play(obeying(1)).unwrap();
    assert!(left(&mut mix, 1000).iter().all(|&g| g == 1.0));
}

#[test]
fn a_slot_hears_level_and_fades_but_neither_pan_nor_duck() {
    let (mut ctl, mut mix) = engine(EngineConfig { report_rate_hz: 100, ..EngineConfig::new(RATE, 4) });
    ctl.set_duck_slot(0, ducking(0.0)).unwrap();
    // Louder on the left, which the pan silences.
    let samples = [0.8, -0.4].repeat(1000);
    let mut p = VoiceParams::new(Arc::new(AudioBuffer::from_interleaved_stereo(RATE, samples)));
    (p.gain, p.trim, p.pan) = (0.5, 0.5, 1.0);
    (p.feeds, p.obeys) = (1, 1);
    let id = ctl.play(p).unwrap();
    ctl.set_duck(id, 0.1, Duration::ZERO, Curve::LINEAR).unwrap();
    let mut level = |ctl: &mut Controller| {
        left(&mut mix, 30);
        duck_events(ctl, 0).0.last().unwrap().0
    };
    assert!(close(level(&mut ctl), 0.2));
    ctl.ramp(id, 1.0, Duration::from_millis(10), Curve::LINEAR, false).unwrap();
    assert!(close(level(&mut ctl), 0.4));
}

#[test]
fn a_slot_in_use_can_be_changed_without_a_jump() {
    let (mut ctl, mut mix) = setup(4);
    ctl.set_duck_slot(0, ducking(0.5)).unwrap();
    ctl.play(feeding(1, &[(3000, 0.6)])).unwrap();
    ctl.play(obeying(1)).unwrap();
    left(&mut mix, DUCK_DELAY + 200);
    // Down: over PARAM_SMOOTHING, both ways.
    ctl.set_duck_slot(0, ducking(0.1)).unwrap();
    let got = left(&mut mix, 50);
    assert!(all_close(&got, lines([(0, 0.5), (20, 0.1)])), "{got:?}");
    ctl.set_duck_slot(0, ducking(0.3)).unwrap();
    let got = left(&mut mix, 50);
    assert!(all_close(&got, lines([(0, 0.1), (20, 0.3)])), "{got:?}");
    // The same again changes nothing.
    ctl.set_duck_slot(0, ducking(0.3)).unwrap();
    assert!(left(&mut mix, 50).iter().all(|&g| g == 0.3));
    // A higher threshold lets it return, after the hold; a lower one takes it down again.
    let deaf = DuckSettings { threshold: 0.7, release_threshold: 0.7, release_frames: 70, ..ducking(0.3) };
    ctl.set_duck_slot(0, deaf).unwrap();
    let up = DUCK_DELAY + 49;
    let got = left(&mut mix, up + 100);
    assert!(all_close(&got, lines([(up, 0.3), (up + 70, 1.0)])), "{got:?}");
    ctl.set_duck_slot(0, ducking(0.0)).unwrap();
    // On its way down: to the new gain in what is left of the attack.
    assert!(all_close(&left(&mut mix, DUCK_DELAY + 50), lines([(DUCK_DELAY, 1.0), (DUCK_DELAY + 100, 0.0)])));
    ctl.set_duck_slot(0, ducking(0.25)).unwrap();
    let got = left(&mut mix, 80);
    assert!(all_close(&got, lines([(0, 0.5), (50, 0.25)])), "{got:?}");
}

#[test]
fn a_voice_blends_to_other_slots_and_starts_at_their_level() {
    let (mut ctl, mut mix) = setup(4);
    ctl.set_duck_slot(0, ducking(0.5)).unwrap();
    ctl.set_duck_slot(1, ducking(0.1)).unwrap();
    ctl.play(feeding(0b11, &[(5000, 1.0)])).unwrap();
    left(&mut mix, DUCK_DELAY + 200);
    let id = ctl.play(obeying(0b01)).unwrap();
    assert!(left(&mut mix, 20).iter().all(|&g| g == 0.5), "from its first frame");
    ctl.set_duck_links(id, 0, 0b10).unwrap();
    let got = left(&mut mix, 10);
    assert!(all_close(&got, lines([(0, 0.5), (20, 0.1)])), "{got:?}");
    // Changed again on the way.
    ctl.set_duck_links(id, 0, 0).unwrap();
    let got = left(&mut mix, 40);
    assert!(all_close(&got, lines([(0, 0.3), (20, 1.0)])), "{got:?}");
    // The slots it obeys stay the same: nothing to blend.
    ctl.set_duck_links(id, 0b100, 0).unwrap();
    assert!(left(&mut mix, 30).iter().all(|&g| g == 1.0));
    // Nothing is heard yet, or no more: at once.
    ctl.pause(id).unwrap();
    left(&mut mix, 20);
    ctl.set_duck_links(id, 0, 0b10).unwrap();
    ctl.resume(id).unwrap();
    assert!(close(left(&mut mix, 20)[10], 0.1));
    ctl.stop(id).unwrap();
    left(&mut mix, 20);
    let id = ctl.play(obeying(0)).unwrap();
    ctl.set_duck_links(id, 0, 0b01).unwrap();
    assert!(left(&mut mix, 20).iter().all(|&g| g == 0.5));
}

#[test]
fn a_voice_can_begin_and_cease_to_feed_a_slot() {
    let (mut ctl, mut mix) = setup(4);
    ctl.set_duck_slot(0, ducking(0.0)).unwrap();
    let id = ctl.play(feeding(0, &[(5000, 1.0)])).unwrap();
    ctl.play(obeying(1)).unwrap();
    let mut got = left(&mut mix, 100);
    ctl.set_duck_links(id, 1, 0).unwrap();
    got.extend(left(&mut mix, 200));
    ctl.set_duck_links(id, 0, 0).unwrap();
    got.extend(left(&mut mix, 700));
    let (down, up) = (DUCK_DELAY + 100, DUCK_DELAY + 299 + 50);
    assert!(all_close(&got, lines([(down, 1.0), (down + 100, 0.0), (up, 0.0), (up + 200, 1.0)])), "{got:?}");
}

#[test]
fn a_slot_let_go_returns_and_tells_when_it_is_free() {
    let (mut ctl, mut mix) = setup(4);
    ctl.set_duck_slot(0, ducking(0.0)).unwrap();
    ctl.set_duck_slot(1, ducking(0.0)).unwrap();
    // One nobody obeys, one at rest and one never used.
    ctl.play(feeding(0b11, &[(9000, 1.0)])).unwrap();
    let id = ctl.play(obeying(1)).unwrap();
    left(&mut mix, DUCK_DELAY + 200);
    ctl.set_duck_slot(2, ducking(0.0)).unwrap();
    for slot in 0..4 {
        ctl.release_duck_slot(slot).unwrap();
    }
    // At once, whatever still feeds it.
    let mut got = left(&mut mix, 150);
    assert_eq!(duck_events(&mut ctl, 0).1, [2]);
    got.extend(left(&mut mix, 49));
    assert_eq!(duck_events(&mut ctl, 0).1, []);
    got.extend(left(&mut mix, 101));
    assert_eq!(duck_events(&mut ctl, 0).1, [0, 1]);
    assert!(all_close(&got, lines([(0, 0.0), (200, 1.0)])), "{got:?}");
    // Used for something else, it has nothing to do with the voices from before.
    ctl.set_duck_slot(0, ducking(0.0)).unwrap();
    let new = ctl.play(feeding(1, &[(5000, 0.3)])).unwrap();
    assert!(left(&mut mix, 1000).iter().all(|&g| g == 1.0), "the old ones do not feed it");
    ctl.set_trim(new, 2.0).unwrap();
    assert!(left(&mut mix, 1000).iter().all(|&g| g == 1.0), "nor obey it");
    ctl.set_duck_links(id, 0, 1).unwrap();
    assert_eq!(left(&mut mix, 30)[25], 0.0, "but it is down");
}

#[test]
fn a_slot_let_go_on_its_way_down_or_taken_back_does_not_jump() {
    let (mut ctl, mut mix) = setup(4);
    ctl.set_duck_slot(0, ducking(0.0)).unwrap();
    ctl.play(feeding(1, &[(9000, 1.0)])).unwrap();
    ctl.play(obeying(1)).unwrap();
    left(&mut mix, DUCK_DELAY + 50);
    ctl.release_duck_slot(0).unwrap();
    let got = left(&mut mix, 100);
    assert!(all_close(&got, lines([(0, 0.5), (200, 1.0)])), "{got:?}");
    ctl.set_duck_slot(0, ducking(0.0)).unwrap();
    let got = left(&mut mix, 400);
    let want = lines([(0, 0.75), (100, 1.0), (DUCK_DELAY, 1.0), (DUCK_DELAY + 100, 0.0)]);
    assert!(all_close(&got, want), "{got:?}");
    assert_eq!(duck_events(&mut ctl, 0).1, [], "in use all the time");
}

#[test]
fn a_full_queue_delays_the_end_of_a_slot() {
    let (mut ctl, mut mix) = metered(1);
    ctl.set_duck_slot(7, ducking(0.0)).unwrap();
    ctl.play(clicks(1000, &[(0, 1.0)], Sends::NONE)).unwrap();
    mix.process(&mut [0.0; 2]);
    fill_events(&mut ctl, &mut mix);
    ctl.release_duck_slot(7).unwrap();
    left(&mut mix, 300);
    assert_eq!(duck_events(&mut ctl, 7).1, []);
    left(&mut mix, 1);
    assert_eq!(duck_events(&mut ctl, 7).1, [7]);
}

#[test]
fn a_slot_reports_level_and_state_until_it_is_at_rest() {
    let (mut ctl, mut mix) = engine(EngineConfig { report_rate_hz: 10, ..EngineConfig::new(RATE, 4) });
    ctl.set_duck_slot(5, DuckSettings { attack_frames: 10, ..ducking(0.0) }).unwrap();
    let mut run = |ctl: &mut Controller, reports: usize| {
        (0..reports).for_each(|_| drop(left(&mut mix, 100)));
        duck_events(ctl, 5).0
    };
    assert_eq!(run(&mut ctl, 5), [], "nothing heard yet");
    // Loud from 50 to 249: down from 306 to 554.
    ctl.play(feeding(1 << 5, &[(50, 0.25), (150, 0.5), (50, 0.75), (300, 0.0)])).unwrap();
    let want = [(0.5, false), (0.5, false), (0.75, false), (0.0, true), (0.0, true), (0.0, false)];
    assert_eq!(run(&mut ctl, 15), want);
}

#[test]
fn bad_duck_settings_are_made_sane() {
    let (mut ctl, mut mix) = setup(4);
    let bad =
        DuckSettings { gain: f32::NAN, threshold: f32::NAN, release_threshold: f32::NAN, ..ducking(0.0) };
    let zero = DuckSettings { gain: -1.0, threshold: 0.0, release_threshold: 0.0, ..ducking(0.0) };
    let raising = DuckSettings { gain: 9.0, release_threshold: 9.0, ..ducking(0.0) };
    for (slot, settings) in [(0, bad), (1, zero), (2, raising), (MAX_DUCKS, zero), (usize::MAX, zero)] {
        ctl.set_duck_slot(slot, settings).unwrap();
    }
    ctl.release_duck_slot(MAX_DUCKS).unwrap();
    ctl.release_duck_slot(usize::MAX).unwrap();
    ctl.play(feeding(0b101, &[(300, 1.0), (300, f32::NAN), (300, f32::INFINITY)])).unwrap();
    ctl.play(feeding(0b010, &[(300, 0.0), (1, f32::NAN), (299, 0.0), (100, 1.0)])).unwrap();
    let ids: Vec<_> = (0..3).map(|slot| ctl.play(obeying(1 << slot)).unwrap()).collect();
    ids[1..].iter().for_each(|&id| ctl.set_trim(id, 0.0).unwrap());
    // Neither lowers nor raises.
    let got = left(&mut mix, 850);
    assert!(got[20..].iter().all(|&g| g == 1.0), "{got:?}");
    ctl.set_trim(ids[0], 0.0).unwrap();
    ctl.set_trim(ids[1], 1.0).unwrap();
    // Not opened by silence, but by a signal at 600; closed again by silence.
    let got = left(&mut mix, 700);
    let up = DUCK_DELAY + 699 + 50 - 850;
    assert!(got[106..up].iter().all(|&g| g == 0.0), "{got:?}");
    assert!(got[up + 200..].iter().all(|&g| g == 1.0), "{got:?}");
}

/// What a duck slot lowers comes off a send held back at the maximum in full, as with any duck.
#[test]
fn a_slot_lowers_a_send_held_back_at_the_maximum() {
    let (mut ctl, mut mix) = setup(4);
    ctl.set_matrix(pairs(1));
    ctl.set_duck_slot(0, ducking(0.5)).unwrap();
    ctl.play(feeding(1, &[(2000, 1.0)])).unwrap();
    let mut p = sent(0.25, Sends::to(0, 4.0).with_max(2.0));
    p.obeys = 1;
    let id = ctl.play(p).unwrap();
    let got = left(&mut mix, DUCK_DELAY + 200);
    assert!(all_close(&got, lines([(DUCK_DELAY, 0.5), (DUCK_DELAY + 100, 0.25)])), "{got:?}");
    // A duck that raises: from there, not up to 1.
    ctl.set_duck(id, 1.5, Duration::ZERO, Curve::LINEAR).unwrap();
    ctl.set_sends(id, Sends::to(0, 1.0)).unwrap();
    assert!(close(left(&mut mix, 50)[40], 0.25 * 1.5 * 0.5));
}

#[test]
fn slots_at_rest_leave_every_sample_as_it_is() {
    let render = |slots: bool| {
        let (mut ctl, mut mix) = setup(4);
        ctl.set_matrix(pairs(2));
        if slots {
            ctl.set_duck_slot(0, ducking(0.0)).unwrap();
            ctl.set_duck_slot(1, ducking(0.3)).unwrap();
        }
        let mut out = Vec::new();
        let mut ids = Vec::new();
        for (i, rate) in [1.0, 0.8, 1.0].into_iter().enumerate() {
            let mut p = VoiceParams::new(ramp_buffer(3000));
            p.out = VoiceOut::Busses(Sends::to(0, 0.05).with(1, 0.08).with_max(0.06));
            (p.rate, p.pitch, p.pan) = (rate, if i == 2 { 1.3 } else { rate }, 0.3);
            (p.gain, p.fade_in_frames, p.end_fade_frames) = (0.7, 300, 300);
            // Nothing is loud enough to open them.
            (p.feeds, p.obeys) = (1 << (i % 2), if i == 1 { 0b11 } else { 0 });
            p.trim = 0.05;
            ids.push(ctl.play(p).unwrap());
        }
        for (i, frames) in [500, 300, 700, 1, 2000].into_iter().enumerate() {
            let id = ids[i % 3];
            ctl.set_duck(id, 0.4 + 0.3 * i as f32, Duration::from_millis(90), Curve::S).unwrap();
            ctl.set_duck_links(id, 1, i as u64 & 3).unwrap();
            if i == 1 {
                ctl.pause(id).unwrap();
            } else {
                ctl.resume(id).unwrap();
            }
            let mut block = vec![0.0; frames * 4];
            mix.process(&mut block);
            out.extend(block);
        }
        out
    };
    let without = render(false);
    assert!(without.iter().any(|s| s.abs() > 0.005));
    assert!(same(&without, &render(true)));
}

#[test]
fn duck_slots_never_allocate_on_the_audio_thread() {
    let (mut ctl, mut mix) = metered(8);
    let (mut total, mut reports, mut free) = (0, 0, 0);
    let ids: Vec<_> = (0..8).map(|_| ctl.play(obeying(0)).unwrap()).collect();
    let mut out = vec![0.0; 700 * 2];
    for round in 0..12 {
        for slot in 0..MAX_DUCKS {
            let gain = 0.1 * (round % 5) as f32;
            ctl.set_duck_slot(slot, DuckSettings { low_cut: slot % 2 == 0, ..ducking(gain) }).unwrap();
            if slot % 3 == round % 3 {
                ctl.release_duck_slot(slot).unwrap();
            }
        }
        for (i, &id) in ids.iter().enumerate() {
            ctl.set_duck_links(id, u64::MAX >> i, u64::MAX << round).unwrap();
        }
        for frames in [5, 700] {
            total += counting::allocations(|| mix.process(&mut out[..frames * 2]));
        }
        for e in ctl.poll_events() {
            reports += usize::from(matches!(e, Event::DuckLevel { .. }));
            free += usize::from(matches!(e, Event::DuckFree { .. }));
        }
    }
    assert!(reports > 0 && free > 0);
    assert_eq!(total, 0);
}
