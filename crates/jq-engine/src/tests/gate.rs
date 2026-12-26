//! Gates on voices and busses: how they begin, what a bus as their key opens, and what becomes of tails behind and in front
//! of them.

use super::effects::{echo, effect, gate, reductions, steepest};
use super::*;

/// Frames by which a key comes late.
const LATE: usize = 256;

const BUS: EffectTarget = EffectTarget::Bus(0);

/// A voice of `value` over these frames on the bus in `slot`.
fn on(slot: usize, value: f32, frames: std::ops::Range<usize>) -> VoiceParams {
    let samples = (0..frames.end).flat_map(|i| [if i >= frames.start { value } else { 0.0 }; 2]).collect();
    let mut p = VoiceParams::new(Arc::new(AudioBuffer::from_interleaved_stereo(HZ, samples)));
    p.out = VoiceOut::Busses(Sends::to(slot, 1.0));
    p
}

fn desk() -> (Controller, Mixer) {
    let (ctl, mix) = engine(EngineConfig { report_rate_hz: 100, ..EngineConfig::new(HZ, 4) });
    (ctl, mix)
}

/// It begins closed and opens over its attack (96 frames), at the very first frame as later.
#[test]
fn a_sound_that_is_there_at_once_loses_no_more_than_the_attack() {
    for on_bus in [false, true] {
        let (mut ctl, mut mix) = desk();
        ctl.set_matrix(pairs(1));
        let by = [effect(1, gate(-40.0, -80.0, Key::Own))];
        let mut p = on(0, 0.5, 0..5000);
        if on_bus {
            ctl.set_effects(BUS, &by).unwrap();
            left(&mut mix, 1000);
        } else {
            p.effects = by.to_vec();
        }
        ctl.play(p).unwrap();
        let heard = left(&mut mix, 5000);
        assert!(heard[0] > 0.0 && heard[95..].iter().all(|&s| s == 0.5), "{on_bus}: {:?}", &heard[..99]);
        assert!(heard[..96].windows(2).all(|pair| pair[1] > pair[0]));
    }
}

/// Switched on in a rest it closes as a gate does: behind hold and release, not at once.
#[test]
fn switched_on_in_a_quiet_sound_it_closes_by_itself() {
    let (mut ctl, mut mix) = desk();
    let by = effect(1, gate(-20.0, -80.0, Key::Own));
    let mut p = VoiceParams::new(on(0, 0.01, 0..20_000).buffer);
    p.effects = vec![EffectParams { on: false, ..by }];
    let id = ctl.play(p).unwrap();
    assert!(left(&mut mix, 1000).iter().all(|&s| s == 0.01));
    ctl.set_effects(EffectTarget::Voice(id), &[by]).unwrap();
    let heard = left(&mut mix, 6000);
    assert!(heard[..960].iter().all(|&s| close(s, 0.01)), "the hold");
    assert!(
        heard[970] < 0.01 && heard[960 + 2400 + 5] == 0.0 && heard.windows(2).all(|s| s[1] <= s[0] + 1e-6)
    );
}

/// A bus opens it one block late, whatever the order and the callbacks; one that only is silent closes it.
#[test]
fn a_bus_opens_and_closes_it() {
    let mut first: Option<Vec<f32>> = None;
    for frames in [1, 7, 256, 300, 4000] {
        for on_voice in [false, true] {
            let (mut ctl, mut mix) = desk();
            ctl.set_matrix(pairs(2));
            let by = [effect(1, gate(-20.0, -80.0, Key::Bus(1)))];
            let mut p = on(0, 0.5, 0..30_000);
            if on_voice {
                p.effects = by.to_vec();
            } else {
                ctl.set_effects(BUS, &by).unwrap();
            }
            ctl.play(p).unwrap();
            ctl.play(on(1, 1.0, 3000..5000)).unwrap();
            let mut heard = Vec::new();
            while heard.len() < 12_000 {
                heard.extend(left(&mut mix, frames.min(12_000 - heard.len())));
            }
            assert!(heard[..3000 + LATE].iter().all(|&s| s == 0.0), "{frames}");
            assert!(heard[3000 + LATE] > 0.0);
            assert!(heard[3095 + LATE..5000 + LATE + 960].iter().all(|&s| s == 0.5));
            assert!(heard[5000 + LATE + 960] < 0.5 && heard[5000 + LATE + 960 + 2402] == 0.0);
            assert!(heard == *first.get_or_insert(heard.clone()), "{frames}, {on_voice}");
        }
    }
}

/// Without a bus to go by it never closes, from the first frame on, also not after a rest, a jump or STOP ALL.
#[test]
fn with_no_bus_to_go_by_it_stays_open() {
    for key in [Key::Nothing, Key::Bus(MAX_BUSSES)] {
        let (mut ctl, mut mix) = desk();
        ctl.set_matrix(pairs(1));
        let by = [effect(1, gate(0.0, -80.0, key))];
        ctl.set_effects(BUS, &by).unwrap();
        for _ in 0..3 {
            let mut p = on(0, 0.01, 0..9000);
            p.effects = by.to_vec();
            let id = ctl.play(p).unwrap();
            assert!(left(&mut mix, 3000).iter().all(|&s| s == 0.01), "{key:?}");
            ctl.pause(id).unwrap();
            left(&mut mix, 1000);
            ctl.seek(id, 0, 0).unwrap();
            ctl.resume(id).unwrap();
            left(&mut mix, 1000);
            assert!(left(&mut mix, 1000).iter().all(|&s| s == 0.01));
            ctl.stop_all().unwrap();
            left(&mut mix, 3000);
        }
        assert_eq!(reductions(&mut ctl), []);
        // Its bus is taken away while it is closed, and comes back.
        ctl.set_effects(BUS, &[effect(1, gate(0.0, -80.0, Key::Bus(1)))]).unwrap();
        ctl.play(on(0, 0.01, 0..90_000)).unwrap();
        assert_eq!(left(&mut mix, 5000)[4999], 0.0);
        ctl.set_effects(BUS, &by).unwrap();
        let heard = left(&mut mix, 3000);
        assert!(heard[2999] == 0.01 && steepest(&heard) < 0.001);
        ctl.set_effects(BUS, &[effect(1, gate(0.0, -80.0, Key::Bus(1)))]).unwrap();
        let heard = left(&mut mix, 9000);
        assert!(heard[..960].iter().all(|&s| s == 0.01) && heard[8999] == 0.0);
    }
}

/// Another key as loud as the one before never lets it close in between, even with the shortest hold.
#[test]
fn another_key_does_not_let_it_close_in_between() {
    let (mut ctl, mut mix) = desk();
    ctl.set_matrix(pairs(1));
    let mut sine = VoiceParams::new(sine_buffer(200.0, 4.0));
    sine.out = VoiceOut::Busses(Sends::to(1, 1.0));
    ctl.play(sine).unwrap();
    let by = |key| {
        let mut gate = gate(-12.0, -80.0, key);
        gate.set(EffectPart::Hold, 0.0);
        gate.set(EffectPart::Release, 0.0);
        [effect(1, gate)]
    };
    ctl.set_effects(BUS, &by(Key::Own)).unwrap();
    ctl.play(on(0, 0.5, 0..100_000)).unwrap();
    left(&mut mix, 1000);
    for key in [Key::Bus(1), Key::Own, Key::Bus(1), Key::Bus(0)] {
        ctl.set_effects(BUS, &by(key)).unwrap();
        assert!(left(&mut mix, 5000).iter().all(|&s| s == 0.5), "{key:?}");
    }
}

/// A closed gate takes no part of a tail away for good if a bus can open it: the echoes in front of it go on unheard, and the
/// voice and the bus with them. By its own signal it would not open again, so the voice is over.
#[test]
fn a_tail_in_front_of_a_gate() {
    for on_bus in [false, true] {
        let run = |key: Key, opens: bool| {
            let (mut ctl, mut mix) = desk();
            ctl.set_matrix(pairs(1));
            let by = [effect(1, echo(0.25)), effect(2, gate(-6.5, -80.0, key))];
            let mut p = on(0, 0.4, 0..1000);
            if on_bus {
                ctl.set_effects(BUS, &by).unwrap();
            } else {
                p.effects = by.to_vec();
            }
            ctl.play(p).unwrap();
            if opens {
                ctl.play(on(1, 1.0, 45_000..60_000)).unwrap();
            }
            let heard = left(&mut mix, 90_000);
            (heard, mix.active_voices())
        };
        let (heard, voices) = run(Key::Bus(1), true);
        // The fourth echo, after a second, an eighth as loud.
        assert!(heard[..45_000 + LATE].iter().all(|&s| s == 0.0));
        assert!(close(heard[48_500], 0.05), "{on_bus}: {}", heard[48_500]);
        assert!(heard[62_000..].iter().all(|&s| s == 0.0));
        assert_eq!(voices, usize::from(!on_bus), "the echoes are not quiet yet");
        let (heard, voices) = run(Key::Own, false);
        assert!(heard.iter().all(|&s| s == 0.0));
        assert_eq!(voices, 0);
    }
}

/// Echoes behind it ring on when it has closed.
#[test]
fn a_tail_behind_a_gate_rings_on() {
    let (mut ctl, mut mix) = desk();
    let mut p = VoiceParams::new(on(0, 0.5, 0..1000).buffer);
    p.effects = vec![effect(1, gate(-20.0, -80.0, Key::Own)), effect(2, echo(0.5))];
    ctl.play(p).unwrap();
    let heard = left(&mut mix, 60_000);
    assert!(heard[2000..24_000].iter().all(|&s| s == 0.0));
    assert!(close(heard[24_500], 0.5) && close(heard[48_500], 0.25));
}

/// A pause holds it where it is, open in the middle of a word; a bus without a sound has it closed for the next one.
#[test]
fn it_waits_where_it_is_in_a_pause() {
    let (mut ctl, mut mix) = desk();
    ctl.set_matrix(pairs(1));
    let mut p = VoiceParams::new(on(0, 0.5, 0..100_000).buffer);
    p.effects = vec![effect(1, gate(-20.0, -80.0, Key::Own))];
    let id = ctl.play(p).unwrap();
    left(&mut mix, 1000);
    ctl.pause(id).unwrap();
    left(&mut mix, 30_000);
    ctl.resume(id).unwrap();
    let back = left(&mut mix, 1000);
    // As the pause blends, and nothing but that.
    let mut plain = VoiceParams::new(on(0, 0.5, 0..100_000).buffer);
    plain.out = VoiceOut::Direct(2);
    let id = ctl.play(plain).unwrap();
    left(&mut mix, 1000);
    ctl.pause(id).unwrap();
    left(&mut mix, 30_000);
    ctl.resume(id).unwrap();
    assert_eq!(back, channel(&mut mix, 2, 1000));

    ctl.stop_all().unwrap();
    left(&mut mix, 3000);
    ctl.set_effects(BUS, &[effect(1, gate(-20.0, -80.0, Key::Own))]).unwrap();
    ctl.play(on(0, 0.5, 0..1000)).unwrap();
    left(&mut mix, 1500);
    ctl.play(on(0, 0.01, 0..1000)).unwrap();
    assert!(left(&mut mix, 1000).iter().all(|&s| s == 0.0), "the hold ends with the sound");
}

/// Ducking hears a voice behind its gate: closed, it lowers nothing.
#[test]
fn what_a_gate_keeps_back_ducks_nothing() {
    let (mut ctl, mut mix) = desk();
    let settings = DuckSettings {
        gain: 0.0,
        threshold: 0.005,
        release_threshold: 0.005,
        hold_frames: 0,
        attack_frames: 0,
        attack_curve: Curve::LINEAR,
        release_frames: 0,
        release_curve: Curve::LINEAR,
        low_cut: false,
    };
    ctl.set_duck_slot(0, settings).unwrap();
    let samples = (0..20_000).flat_map(|i| [if i < 10_000 { 0.02 } else { 0.5 }; 2]).collect();
    let mut talking = VoiceParams::new(Arc::new(AudioBuffer::from_interleaved_stereo(HZ, samples)));
    talking.effects = vec![effect(1, gate(-20.0, -80.0, Key::Own))];
    talking.feeds = 1;
    ctl.play(talking).unwrap();
    let mut music = VoiceParams::new(on(0, 0.5, 0..20_000).buffer);
    (music.out, music.obeys) = (VoiceOut::Direct(2), 1);
    ctl.play(music).unwrap();
    let music = channel(&mut mix, 2, 20_000);
    assert!(music[..10_000].iter().all(|&s| s == 0.5));
    assert!(music[10_000 + LATE + 100..].iter().all(|&s| s == 0.0));
}

/// What it takes away is told while something goes through it, and comes to an end when nothing does, though it is closed
/// then: at rest nothing is told.
#[test]
fn a_gate_at_rest_tells_nothing() {
    for key in [Key::Own, Key::Bus(1)] {
        let (mut ctl, mut mix) = desk();
        ctl.set_matrix(pairs(1));
        ctl.set_effects(BUS, &[effect(1, gate(-6.0, -80.0, key))]).unwrap();
        left(&mut mix, 5000);
        assert_eq!(reductions(&mut ctl), []);
        ctl.play(on(0, 0.01, 0..2000)).unwrap();
        left(&mut mix, 1000);
        assert_eq!(reductions(&mut ctl).last(), Some(&(BUS, 1, 80.0)));
        (0..10).for_each(|_| drop(left(&mut mix, 500)));
        assert_eq!(reductions(&mut ctl).last(), Some(&(BUS, 1, 0.0)));
        left(&mut mix, 5000);
        assert_eq!(reductions(&mut ctl), []);
    }
}
