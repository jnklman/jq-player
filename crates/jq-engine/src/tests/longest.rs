//! The longest tail: 25 s after what a voice plays, or after the last sound on a bus, it fades out over 5 s. Echoes that
//! hardly get quieter stand for all that would ring on for minutes.

use super::effects::{Dice, compressor, effect, reverb, with_effects};
use super::*;

/// Frames until the fade, and until the tail is over.
const FULL: usize = 25_000;
const OVER: usize = 30_000;

/// An echo each second, at 95 % of the one before, without the sound itself.
fn endless() -> EffectSettings {
    EffectKind::Delay { time: 1.0, feedback: 0.95, high_cut: 20_000.0, ping_pong: false }.mixed(1.0, 1.0)
}

/// What the longest tail makes of a level, so many frames after the last sound.
fn limit(at: usize) -> f32 {
    let way = (at.saturating_sub(FULL) as f32 / (OVER - FULL) as f32).min(1.0);
    1.0 - way * way * (3.0 - 2.0 * way)
}

/// A sound of 1 for a second through [`endless`], `at` so many frames after its beginning.
fn echoes(at: usize) -> f32 {
    0.95f32.powi((at / 1000).saturating_sub(1) as i32)
}

/// Renders `frames` in callbacks of lengths of all kinds; the left channel.
fn rendered(mix: &mut Mixer, dice: &mut Dice, frames: usize) -> Vec<f32> {
    let mut heard = Vec::with_capacity(frames);
    while heard.len() < frames {
        let length = (1 + dice.roll(700) as usize).min(frames - heard.len());
        heard.extend(left(mix, length));
    }
    heard
}

fn differs(got: &[f32], want: impl Fn(usize) -> f32) -> Option<(usize, f32, f32)> {
    let mut all = got.iter().enumerate().map(|(i, &got)| (i, got, want(i)));
    all.find(|(_, got, want)| (got - want).abs() > 1e-4)
}

/// An engine whose first bus has these effects.
fn with_bus(effects: &[EffectSettings]) -> (Controller, Mixer) {
    let (mut ctl, mut mix) = setup(2);
    ctl.set_matrix(pairs(1));
    let effects: Vec<_> = effects.iter().enumerate().map(|(i, &s)| effect(i as u64, s)).collect();
    ctl.set_effects(EffectTarget::Bus(0), &effects).unwrap();
    left(&mut mix, 1);
    (ctl, mix)
}

/// `frames` of `value` to the first bus.
fn onto_bus(frames: usize, value: f32) -> VoiceParams {
    VoiceParams {
        out: VoiceOut::Busses(Sends::to(0, 1.0)),
        ..VoiceParams::new(constant_buffer(frames, value))
    }
}

#[test]
fn the_tail_of_a_voice_fades_out_after_25_s_and_is_over_after_30() {
    for seed in 1..5 {
        let (mut ctl, mut mix) = setup(2);
        let id = ctl.play(with_effects(1000, 1.0, &[effect(1, endless())])).unwrap();
        let heard = rendered(&mut mix, &mut Dice(seed), 1000 + OVER - 1);
        // From the frame on at which its source has ended.
        assert_eq!(differs(&heard, |i| echoes(i) * limit(i.saturating_sub(1000))), None, "{seed}");
        assert!(heard[1000 + FULL] > 0.25, "it would ring on");
        assert!(finished(&mut ctl).is_empty() && mix.active_voices() == 1);
        assert!(left(&mut mix, 1)[0] < 1e-6);
        assert_eq!(finished(&mut ctl), [id]);
    }
}

/// Silence that a voice plays is part of it: nothing is faded before its end.
#[test]
fn a_voice_that_plays_silence_keeps_its_echoes() {
    let (mut ctl, mut mix) = setup(2);
    let mut p = clicks(40_000, &[(0, 1.0)], Sends::NONE);
    (p.out, p.effects) = (VoiceOut::Direct(0), vec![effect(1, endless())]);
    ctl.play(p).unwrap();
    let heard = rendered(&mut mix, &mut Dice(3), 40_000);
    let want = |i: usize| if i.is_multiple_of(1000) { echoes(i) } else { 0.0 };
    assert_eq!(differs(&heard, want), None);
}

#[test]
fn a_pause_keeps_the_time_a_tail_has_left() {
    let (mut ctl, mut mix) = setup(2);
    let mut dice = Dice(7);
    let id = ctl.play(with_effects(1000, 1.0, &[effect(1, endless())])).unwrap();
    // Before the fade, and in its middle.
    let mut played = 0;
    for until in [11_000, 28_500] {
        rendered(&mut mix, &mut dice, until - played);
        ctl.pause(id).unwrap();
        // Its blend of 10 ms is played.
        rendered(&mut mix, &mut dice, 40_000);
        ctl.resume(id).unwrap();
        rendered(&mut mix, &mut dice, 100);
        played = until + 10 + 100;
    }
    let heard = rendered(&mut mix, &mut dice, 1000 + OVER - played);
    assert_eq!(differs(&heard, |i| echoes(played + i) * limit(played + i - 1000)), None);
    assert_eq!(finished(&mut ctl), [id]);
}

#[test]
fn fades_and_stops_go_on_top_of_the_last_seconds() {
    let at = 1000 + 27_000;
    let own = |i: usize| echoes(at + i) * limit(27_000 + i);
    let ringing = || {
        let (mut ctl, mut mix) = setup(2);
        let id = ctl.play(with_effects(1000, 1.0, &[effect(1, endless())])).unwrap();
        rendered(&mut mix, &mut Dice(9), at);
        (ctl, mix, id)
    };
    let (mut ctl, mut mix, id) = ringing();
    ctl.fade_out(id, Duration::from_secs(1), Curve::LINEAR).unwrap();
    let heard = left(&mut mix, 1001);
    assert_eq!(differs(&heard, |i| own(i) * (1.0 - i as f32 / 1000.0).max(0.0)), None);
    assert_eq!(finished(&mut ctl), [id]);

    let (mut ctl, mut mix, id) = ringing();
    ctl.stop(id).unwrap();
    let heard = left(&mut mix, 100);
    assert_eq!(differs(&heard, |i| own(i) * (1.0 - i as f32 / 10.0).max(0.0)), None);
    assert_eq!(finished(&mut ctl), [id]);
}

/// Another setting, and another chain, in the middle of the fade: neither gives the tail more time.
#[test]
fn a_changed_chain_does_not_make_a_tail_longer() {
    for on_bus in [false, true] {
        let (mut ctl, mut mix) = with_bus(&[endless()][..usize::from(on_bus)]);
        let target = if on_bus {
            ctl.play(onto_bus(1000, 0.5)).unwrap();
            EffectTarget::Bus(0)
        } else {
            EffectTarget::Voice(ctl.play(with_effects(1000, 0.5, &[effect(0, endless())])).unwrap())
        };
        let mut heard = rendered(&mut mix, &mut Dice(4), 1000 + 27_000);
        let louder = EffectSettings { wet: 0.5, ..endless() };
        ctl.set_effects(target, &[effect(0, louder)]).unwrap();
        heard.extend(rendered(&mut mix, &mut Dice(5), 1000));
        ctl.set_effects(target, &[effect(0, louder), effect(1, reverb(2.0))]).unwrap();
        heard.extend(rendered(&mut mix, &mut Dice(6), 2000));
        assert!(rms(&heard[28_500..29_000]) > 0.01, "{on_bus}");
        assert!(super::effects::steepest(&heard[28_000..]) < 0.02, "{on_bus}");
        assert!(rms(&heard[30_900..]) < 1e-3, "{on_bus}");
        assert!(left(&mut mix, 3000).iter().all(|&s| s == 0.0), "{on_bus}");
        assert_eq!(mix.active_voices(), 0);
    }
}

#[test]
fn a_tail_in_its_last_seconds_makes_room_for_a_new_voice() {
    let (mut ctl, mut mix) = metered(1);
    let old = ctl.play(with_effects(1000, 1.0, &[effect(1, endless())])).unwrap();
    rendered(&mut mix, &mut Dice(2), 1000 + 27_000);
    let _ = ctl.poll_events().count();
    let new = ctl.play(VoiceParams::new(constant_buffer(100, 0.125))).unwrap();
    let heard = left(&mut mix, 50);
    let own = |i: usize| echoes(28_000 + i) * limit(27_000 + i) * (1.0 - i as f32 / 10.0).max(0.0);
    assert_eq!(differs(&heard, |i| 0.125 + own(i)), None);
    assert_eq!(finished(&mut ctl), [old]);
    left(&mut mix, 100);
    assert_eq!(finished(&mut ctl), [new]);
}

/// A slot that hears a tail lets go once that is too quiet, and at the latest when it is over.
#[test]
fn a_duck_ends_with_the_tail_it_hears() {
    let (mut ctl, mut mix) = setup(4);
    let settings = DuckSettings {
        gain: 0.0,
        threshold: 0.1,
        release_threshold: 0.1,
        hold_frames: 0,
        attack_frames: 0,
        attack_curve: Curve::LINEAR,
        release_frames: 0,
        release_curve: Curve::LINEAR,
        low_cut: false,
    };
    ctl.set_duck_slot(0, settings).unwrap();
    let key = with_effects(1000, 1.0, &[effect(1, endless())]);
    ctl.play(VoiceParams { feeds: 1, ..key }).unwrap();
    let mut music = VoiceParams::new(constant_buffer(40_000, 0.5));
    (music.out, music.obeys) = (VoiceOut::Direct(2), 1);
    ctl.play(music).unwrap();
    let mut heard = Vec::new();
    while heard.len() < 32_000 {
        heard.extend(channel(&mut mix, 2, 100));
    }
    let quiet = (1000..).find(|&i| echoes(i) * limit(i - 1000) < 0.1).unwrap();
    assert!((1000 + FULL..1000 + OVER).contains(&quiet));
    // (The slot answers 256 frames later, and holds for a moment at least.)
    let back = (1000..heard.len()).find(|&i| heard[i] == 0.5).unwrap();
    assert!((quiet + 256..quiet + 356).contains(&back), "{quiet}, {back}");
    assert!(heard[back..].iter().all(|&s| s == 0.5));
}

#[test]
fn the_tail_of_a_bus_counts_from_the_last_sound_on_it() {
    // A voice of silence, one that is paused and a live one without a signal feed it nothing; one that is over neither.
    let with: [fn(&mut Controller); 4] = [
        |_| {},
        |ctl| assert!(ctl.play(onto_bus(100_000, 0.0)).is_ok()),
        |ctl| assert!(ctl.play(VoiceParams { paused: true, ..onto_bus(100_000, 1.0) }).is_ok()),
        |ctl| {
            let buffer = Arc::new(AudioBuffer::live(RATE, 0, AudioBuffer::ENDLESS));
            let out = VoiceOut::Busses(Sends::to(0, 1.0));
            assert!(ctl.play(VoiceParams { out, ..VoiceParams::new(buffer) }).is_ok());
        },
    ];
    for (case, with) in with.into_iter().enumerate() {
        let (mut ctl, mut mix) = with_bus(&[endless()]);
        with(&mut ctl);
        ctl.play(onto_bus(1000, 1.0)).unwrap();
        let heard = rendered(&mut mix, &mut Dice(case as u32 + 1), 40_000);
        let want = |i: usize| if i < 1000 + OVER { echoes(i) * limit(i.saturating_sub(1000)) } else { 0.0 };
        assert_eq!(differs(&heard, want), None, "{case}");
        assert!(heard[1000 + OVER..].iter().all(|&s| s == 0.0), "{case}");
        // Nothing of it comes back with the next sound.
        ctl.play(onto_bus(1000, 0.5)).unwrap();
        let heard = rendered(&mut mix, &mut Dice(case as u32 + 1), 5000);
        assert_eq!(differs(&heard, |i| 0.5 * echoes(i)), None, "{case}");
    }
}

/// Also what is far below hearing, as an open microphone gives it while nobody speaks: its level never comes and goes.
#[test]
fn a_bus_that_is_fed_keeps_its_echoes() {
    let (mut ctl, mut mix) = with_bus(&[endless()]);
    ctl.play(onto_bus(1000, 1.0)).unwrap();
    ctl.play(onto_bus(60_000, 1e-6)).unwrap();
    let heard = rendered(&mut mix, &mut Dice(8), 60_000);
    assert_eq!(differs(&heard, echoes), None);
    // From its end on it counts.
    let heard = rendered(&mut mix, &mut Dice(8), OVER + 1);
    assert_eq!(differs(&heard, |i| echoes(60_000 + i) * limit(i)), None);
    assert_eq!(heard[OVER], 0.0);
}

/// The tail of a voice is a sound like any other to its bus.
#[test]
fn a_tail_feeds_its_bus_until_it_is_over() {
    let (mut ctl, mut mix) =
        with_bus(&[EffectKind::Delay { time: 1.0, feedback: 0.95, high_cut: 20_000.0, ping_pong: false }
            .mixed(0.0, 1.0)]);
    ctl.play(VoiceParams { effects: vec![effect(1, endless())], ..onto_bus(1000, 0.05) }).unwrap();
    let heard = rendered(&mut mix, &mut Dice(8), 1000 + OVER + FULL);
    assert_eq!(mix.active_voices(), 0);
    let end = rms(&heard[heard.len() - 1000..]);
    assert!(end > 0.05, "{end}");
    let heard = rendered(&mut mix, &mut Dice(8), OVER - FULL + 10);
    assert!(rms(&heard[..1000]) > 0.8 * end);
    assert!(heard[OVER - FULL..].iter().all(|&s| s == 0.0));
}

/// A new sound in any part of the fade is there at once, at its level and with its echoes; what is left of the old
/// ones goes on as quiet as it was.
#[test]
fn a_bus_fed_again_plays_the_new_sound_in_full() {
    for (seed, after) in [(1, 24_999), (2, 25_000), (3, 25_001), (4, 27_345), (5, 29_800), (6, 29_999)] {
        let (mut ctl, mut mix) = with_bus(&[endless()]);
        let mut dice = Dice(seed);
        ctl.play(onto_bus(1000, 1.0)).unwrap();
        // Somewhere in a callback, and in a block of the engine.
        let begin = 1000 + after;
        ctl.play(clicks_on(begin, 1000, 0.5)).unwrap();
        let heard = rendered(&mut mix, &mut dice, begin + 1000 + FULL);
        let want = |i: usize| match i.checked_sub(begin) {
            None => echoes(i) * limit(i.saturating_sub(1000)),
            Some(new) => echoes(i) * limit(after) + 0.5 * echoes(new),
        };
        assert_eq!(differs(&heard, want), None, "{after}");
        // Its time has begun anew.
        let heard = rendered(&mut mix, &mut dice, OVER - FULL + 10);
        assert_eq!(
            differs(&heard, |i| want(begin + 1000 + FULL + i) * limit(FULL + i)),
            None,
            "{after}, its end"
        );
        assert!(heard[OVER - FULL..].iter().all(|&s| s == 0.0));
    }
}

/// `frames` of `value` on the first bus, after `silence`.
fn clicks_on(silence: usize, frames: usize, value: f32) -> VoiceParams {
    let mut samples = vec![0.0; silence * 2];
    samples.resize((silence + frames) * 2, value);
    let buffer = Arc::new(AudioBuffer::from_interleaved_stereo(RATE, samples));
    VoiceParams { out: VoiceOut::Busses(Sends::to(0, 1.0)), ..VoiceParams::new(buffer) }
}

/// Fed again and again while it fades: what is left gets quieter each time and never louder.
#[test]
fn a_bus_fed_now_and_then_never_brings_the_old_back_up() {
    let (mut ctl, mut mix) = with_bus(&[endless()]);
    ctl.play(onto_bus(1000, 1.0)).unwrap();
    let click = |ctl: &mut Controller| ctl.play(onto_bus(1, 0.001)).map(drop).unwrap();
    let mut heard = rendered(&mut mix, &mut Dice(1), 1000);
    for _ in 0..4 {
        heard.extend(rendered(&mut mix, &mut Dice(2), 27_500));
        click(&mut ctl);
    }
    let seconds: Vec<f32> = heard.chunks(1000).skip(1).map(rms).collect();
    assert!(seconds.windows(2).all(|pair| pair[1] <= pair[0] * 1.001), "{seconds:?}");
    assert!(super::effects::steepest(&heard[1001..]) < 0.06);
}

#[test]
fn stop_all_silences_a_tail_in_its_last_seconds() {
    let (mut ctl, mut mix) = with_bus(&[endless(), compressor(-20.0)]);
    ctl.play(onto_bus(1000, 0.5)).unwrap();
    let before = rendered(&mut mix, &mut Dice(1), 1000 + 27_000);
    ctl.stop_all().unwrap();
    let heard = left(&mut mix, 1000);
    assert!(heard[0] > 0.0 && (heard[0] - before[before.len() - 1]).abs() < 0.01);
    assert!(heard[10..].iter().all(|&s| s == 0.0));
    // What comes then is not faded.
    ctl.set_effects(EffectTarget::Bus(0), &[effect(0, endless())]).unwrap();
    left(&mut mix, 100);
    ctl.play(onto_bus(1000, 0.5)).unwrap();
    let heard = rendered(&mut mix, &mut Dice(1), 10_000);
    assert_eq!(differs(&heard, |i| 0.5 * echoes(i)), None);
}

#[test]
fn neither_the_end_nor_a_new_sound_allocates() {
    let (mut ctl, mut mix) = with_bus(&[endless(), reverb(12.0), compressor(-20.0)]);
    let effects = [effect(1, endless()), effect(2, reverb(12.0))];
    let mut out = vec![0.0; 500 * 2];
    let mut total = 0;
    for after in [27_000, 40_000, 0] {
        ctl.play(VoiceParams { effects: effects.to_vec(), ..onto_bus(1000, 0.2) }).unwrap();
        ctl.play(onto_bus(1000, 0.2)).unwrap();
        for _ in 0..(1000 + after) / 500 {
            total += counting::allocations(|| mix.process(&mut out));
            let _ = ctl.poll_events().count();
        }
    }
    assert_eq!(total, 0);
}
