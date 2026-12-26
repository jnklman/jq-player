//! When the noise of a Lo-fi is heard: with a voice as long as that plays, on a bus as long as something is fed to it,
//! and never in a tail.

use super::effects::{Dice, echo, effect, lofi, steepest};
use super::*;

const SECOND: usize = HZ as usize;

/// `frames` of `value`.
fn level(frames: usize, value: f32, effects: &[EffectParams]) -> VoiceParams {
    let buffer = Arc::new(AudioBuffer::from_interleaved_stereo(HZ, vec![value; frames * 2]));
    VoiceParams { effects: effects.to_vec(), ..VoiceParams::new(buffer) }
}

fn silence(frames: usize, effects: &[EffectParams]) -> VoiceParams {
    level(frames, 0.0, effects)
}

/// The hiss alone, about as loud as it can be.
fn hiss() -> EffectParams {
    effect(1, lofi([0.0, 1.0, 0.0]))
}

/// How loud each hundredth of a second is.
fn levels(heard: &[f32]) -> Vec<f32> {
    heard.chunks(480).map(rms).collect()
}

/// It comes up and goes over 20 ms, and the voice is gone with it: also the echoes of the noise itself are no reason to
/// last longer than those of a sound.
#[test]
fn the_noise_of_a_voice_is_there_as_long_as_what_it_plays() {
    let (mut ctl, mut mix) = setup_hz(0);
    ctl.play(silence(SECOND + 100, &[hiss()])).unwrap();
    let mut heard = left(&mut mix, SECOND);
    assert!(heard[..20].iter().all(|s| s.abs() < 0.001), "from silence up");
    assert!(levels(&heard)[2..].iter().all(|level| (0.005..0.02).contains(level)), "silent passages too");
    let events: Vec<_> = ctl.poll_events().collect();
    assert!(!events.iter().any(|e| matches!(e, Event::SourceEnded(_))));
    heard.extend(left(&mut mix, SECOND));
    let last = heard.iter().rposition(|&s| s != 0.0).unwrap() - SECOND - 100;
    assert!((900..=961).contains(&last), "{last}");
    assert!(heard[SECOND + 100 + 940..].iter().all(|s| s.abs() < 0.002), "down to silence");
    assert_eq!(mix.active_voices(), 0);
    let ends = ctl.poll_events().filter(|e| matches!(e, Event::SourceEnded(_) | Event::Finished { .. }));
    assert!(matches!(ends.collect::<Vec<_>>()[..], [Event::SourceEnded(_), Event::Finished { .. }]));
}

#[test]
fn a_paused_or_stopped_voice_makes_no_noise() {
    let (mut ctl, mut mix) = setup_hz(0);
    let id = ctl.play(silence(9 * SECOND, &[effect(1, lofi([0.5, 1.0, 1.0]))])).unwrap();
    left(&mut mix, SECOND);
    ctl.pause(id).unwrap();
    left(&mut mix, SECOND / 10);
    assert!(left(&mut mix, SECOND).iter().all(|&s| s == 0.0));
    ctl.resume(id).unwrap();
    assert!(rms(&left(&mut mix, SECOND)) > 0.005);
    ctl.stop(id).unwrap();
    left(&mut mix, SECOND / 10);
    assert!(left(&mut mix, SECOND).iter().all(|&s| s == 0.0) && mix.active_voices() == 0);
}

/// On a bus: through rests of half a second, and then gone in a fifth, whatever still plays there in silence. The next
/// sound brings it back.
#[test]
fn the_noise_of_a_bus_needs_something_on_the_bus() {
    let (mut ctl, mut mix) = setup_hz(0);
    ctl.set_matrix(pairs(1));
    ctl.set_effects(EffectTarget::Bus(0), &[hiss()]).unwrap();
    let onto_bus = |p| VoiceParams { out: VoiceOut::Busses(Sends::to(0, 1.0)), ..p };
    ctl.play(onto_bus(silence(20 * SECOND, &[]))).unwrap();
    assert!(left(&mut mix, SECOND).iter().all(|&s| s == 0.0), "a silent file is nothing");
    // Two sounds of a tenth of a second with 0.4 s between them, far quieter than the noise.
    for _ in 0..2 {
        ctl.play(onto_bus(level(SECOND / 10, 1e-5, &[]))).unwrap();
        let heard = levels(&left(&mut mix, SECOND / 2));
        assert!(heard[2..].iter().all(|level| *level > 0.005), "{heard:?}");
    }
    let heard = left(&mut mix, SECOND);
    let last = heard.iter().rposition(|&s| s != 0.0).unwrap();
    // (0.1 s after the last sound it had 0.4 s of its rest behind it.)
    let end = SECOND / 10 + SECOND / 5;
    assert!((end - 100..end + 10).contains(&last), "{last}, not {end}");
    assert!(levels(&heard[..SECOND / 10]).iter().all(|level| *level > 0.005));
    assert!(steepest(&heard[end - 960..]) < 0.006, "without a click");
    assert_eq!(rms(&left(&mut mix, SECOND)), 0.0);
}

/// What rings before it on the same chain does not keep it, nor does it keep what rings behind it for ever.
#[test]
fn noise_and_echoes_end_whatever_their_order() {
    let endless = |id| {
        let kind = EffectKind::Delay { time: 0.5, feedback: 0.95, high_cut: 20_000.0, ping_pong: false };
        effect(id, kind.mixed(1.0, 1.0))
    };
    for on_bus in [false, true] {
        for chain in [[hiss(), endless(2)], [endless(2), hiss()]] {
            let (mut ctl, mut mix) = setup_hz(0);
            ctl.set_matrix(pairs(1));
            let mut p = level(SECOND, 0.2, if on_bus { &[] } else { &chain });
            p.out = VoiceOut::Busses(Sends::to(0, 1.0));
            if on_bus {
                ctl.set_effects(EffectTarget::Bus(0), &chain).unwrap();
            }
            ctl.play(p).unwrap();
            let heard = left(&mut mix, 34 * SECOND);
            let over = heard.iter().rposition(|&s| s != 0.0).unwrap() as f32 / SECOND as f32;
            assert!((25.0..31.1).contains(&over), "on a bus {on_bus}: {over} s");
        }
    }
}

/// Between two effects that make silence of it for a while (an echo with nothing beside it), and in callbacks of any
/// length: the noise goes by what the chain is given.
#[test]
fn the_noise_does_not_hear_the_length_of_a_callback() {
    let mut p = echo(0.4);
    p.dry = 0.0;
    let chain = [effect(2, p), effect(1, lofi([0.5, 1.0, 1.0]))];
    let run = |seed: u32| {
        let (mut ctl, mut mix) = setup_hz(0);
        ctl.set_matrix(pairs(1));
        ctl.set_effects(EffectTarget::Bus(0), &chain).unwrap();
        let mut p = level(5000, 0.3, &[]);
        p.out = VoiceOut::Busses(Sends::to(0, 1.0));
        ctl.play(p).unwrap();
        let (mut dice, mut heard) = (Dice(seed), Vec::new());
        while heard.len() < 2 * SECOND {
            let frames = if seed == 1 { 256 } else { 1 + dice.roll(900) as usize };
            heard.extend(left(&mut mix, frames.min(2 * SECOND - heard.len())));
        }
        heard
    };
    let whole = run(1);
    assert!(rms(&whole[2000..4000]) > 0.005);
    for seed in 2..8 {
        let differs = whole.iter().zip(run(seed)).position(|(one, other)| (one - other).abs() > 1e-4);
        assert_eq!(differs, None, "{seed}");
    }
}
