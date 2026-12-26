//! Effects that are looked at: what the reader gets, that nothing else changes by it, and where a tap ends.

use super::effects::{Dice, bell, echo, effect, keyed, limiter, reverb, with_effects};
use super::*;

const VOICES: usize = 4;

fn read(reader: &mut TapReader) -> Vec<TapFrame> {
    let mut frames = Vec::new();
    reader.read(|part| frames.extend_from_slice(part));
    frames
}

fn closed_taps(ctl: &mut Controller) -> usize {
    ctl.poll_events().filter(|e| matches!(e, Event::TapClosed(_))).count()
}

/// A voice whose only effects are these, on the bus in slot 0, with a tap on the one called `id`.
fn tapped(ctl: &mut Controller, effects: &[EffectParams], id: u64) -> (EffectTarget, TapReader) {
    let voice = ctl.play(with_effects(1_000_000, 0.5, effects)).unwrap();
    let target = EffectTarget::Voice(voice);
    let reader = ctl.tap_effect(target, EffectId(id)).unwrap().unwrap();
    (target, reader)
}

/// What a reader gets is what goes in and comes out, and a chain sounds the same to the bit with taps and without,
/// whatever is done to it.
#[test]
fn a_tap_changes_nothing() {
    for seed in 1..60 {
        let run = |tapped: bool| {
            let mut dice = Dice(seed * 6151);
            let (mut ctl, mut mix) = setup_hz(VOICES);
            ctl.set_matrix(pairs(1));
            let mut p = VoiceParams::new(sine_buffer(300.0, 0.3));
            p.out = VoiceOut::Busses(Sends::to(0, 0.7));
            let any = |dice: &mut Dice| -> Vec<EffectParams> {
                let by = keyed(-30.0, [Key::Own, Key::Bus(0)][dice.roll(2) as usize]);
                let all = [bell(400.0, 9.0), echo(0.02), reverb(0.2), by, limiter(-9.0)];
                let mut chain: Vec<_> = (0u64..).zip(all).map(|(id, own)| effect(id, own)).collect();
                chain.iter_mut().for_each(|effect| effect.on = dice.roll(4) > 0);
                chain.retain(|_| dice.roll(5) > 0);
                let count = chain.len().max(1);
                chain.rotate_left(dice.roll(2) as usize % count);
                chain
            };
            p.effects = any(&mut dice);
            let voice = EffectTarget::Voice(ctl.play(p).unwrap());
            let (mut heard, mut readers) = (Vec::new(), Vec::new());
            for _ in 0..40 {
                let (of_voice, of_bus) = (any(&mut dice), any(&mut dice));
                if dice.roll(3) == 0 {
                    ctl.set_effects(voice, &of_voice).unwrap();
                }
                if dice.roll(3) == 0 {
                    ctl.set_effects(EffectTarget::Bus(0), &of_bus).unwrap();
                }
                let (target, id) = ([voice, EffectTarget::Bus(0)][dice.roll(2) as usize], dice.roll(5));
                let away = dice.roll(3) == 0;
                if tapped && away {
                    ctl.untap_effect(target, EffectId(id.into())).unwrap();
                } else if tapped {
                    readers.extend(ctl.tap_effect(target, EffectId(id.into())).unwrap());
                }
                let mut out = vec![0.0; (1 + dice.roll(900) as usize) * 2];
                assert_eq!(counting::allocations(|| mix.process(&mut out)), 0);
                heard.extend(out.iter().map(|sample| sample.to_bits()));
                ctl.poll_events().for_each(drop);
            }
            heard
        };
        assert!(run(false) == run(true), "{seed}");
    }
}

#[test]
fn a_tap_gives_what_goes_in_and_comes_out() {
    let (mut ctl, mut mix) = setup(2);
    let half = EffectKind::Limiter { ceiling_db: gain_to_db(0.25), release: 0.05 }.into();
    let (target, mut reader) = tapped(&mut ctl, &[effect(1, half)], 1);
    assert_eq!(reader.sample_rate(), RATE);
    left(&mut mix, 300);
    let frames = read(&mut reader);
    assert_eq!(frames.len(), 300);
    for frame in &frames {
        assert!(close(frame.before[0], 0.5) && close(frame.after[0], 0.25), "{frame:?}");
        assert!((frame.reduction_db - 6.02).abs() < 0.01, "{frame:?}");
    }
    // Off, it lets everything through, and still can be looked at.
    ctl.set_effects(target, &[EffectParams { on: false, ..effect(1, half) }]).unwrap();
    left(&mut mix, 300);
    let last = *read(&mut reader).last().unwrap();
    assert_eq!((last.before, last.after, last.reduction_db), (last.before, last.before, 0.0));
    assert_eq!(ctl.tap_effect(target, EffectId(2)).unwrap().map(|_| ()), None, "no such effect");
}

/// Nobody reads: what comes later is left out, whole blocks of it, and the sound goes on. Nobody is there any more:
/// nothing is written.
#[test]
fn a_full_or_abandoned_tap_holds_nothing_up() {
    let (mut ctl, mut mix) = setup(2);
    let (target, mut reader) = tapped(&mut ctl, &[effect(1, limiter(0.0))], 1);
    for _ in 0..20 {
        let mut out = [0.0; 200];
        assert_eq!(counting::allocations(|| mix.process(&mut out)), 0);
        assert!(close(out[198], 0.5));
    }
    assert_eq!(read(&mut reader).len(), RATE as usize / 2);
    left(&mut mix, 100);
    assert_eq!(read(&mut reader).len(), 100, "it goes on");
    drop(reader);
    let mut out = [0.0; 200];
    assert_eq!(counting::allocations(|| mix.process(&mut out)), 0);
    assert!(close(out[198], 0.5));
    ctl.untap_effect(target, EffectId(1)).unwrap();
    assert_eq!(counting::allocations(|| mix.process(&mut out)), 0);
    assert_eq!(closed_taps(&mut ctl), 1);
}

/// A tap stays with its effect while the chain around it changes, also if that begins anew in another place, and goes
/// with the effect, its voice or the engine.
#[test]
fn a_tap_lasts_as_long_as_its_effect() {
    let (one, two, three) = (effect(1, bell(200.0, 3.0)), effect(2, limiter(-3.0)), effect(3, echo(0.1)));
    let (mut ctl, mut mix) = setup(2);
    let (target, mut reader) = tapped(&mut ctl, &[one, two], 1);
    left(&mut mix, 50);
    for chain in [&[three, one, two][..], &[two, one], &[one], &[one, two], &[two, three, one]] {
        ctl.set_effects(target, chain).unwrap();
        read(&mut reader);
        left(&mut mix, 100);
        ctl.poll_events().for_each(drop);
        assert_eq!(read(&mut reader).len(), 100, "{chain:?}");
        assert!(!reader.is_closed());
    }
    // Taken out, it blends out, and can still be let go of.
    ctl.set_effects(target, &[two]).unwrap();
    left(&mut mix, 100);
    ctl.untap_effect(target, EffectId(1)).unwrap();
    left(&mut mix, 100);
    assert!(!reader.is_closed(), "what is left can be read");
    read(&mut reader);
    ctl.poll_events().for_each(drop);
    assert!(reader.is_closed());

    // Another tap takes the place of the first.
    let mut first = ctl.tap_effect(target, EffectId(2)).unwrap().unwrap();
    let mut second = ctl.tap_effect(target, EffectId(2)).unwrap().unwrap();
    left(&mut mix, 10);
    assert_eq!(closed_taps(&mut ctl), 1);
    assert_eq!((first.is_closed(), read(&mut first).len(), read(&mut second).len()), (true, 0, 10));
    let EffectTarget::Voice(voice) = target else { unreachable!() };
    ctl.stop(voice).unwrap();
    while mix.active_voices() > 0 {
        left(&mut mix, 10);
    }
    read(&mut second);
    ctl.poll_events().for_each(drop);
    assert!(second.is_closed(), "the voice is gone");

    let bus = EffectTarget::Bus(0);
    ctl.set_effects(bus, &[one]).unwrap();
    let reader = ctl.tap_effect(bus, EffectId(1)).unwrap().unwrap();
    left(&mut mix, 10);
    drop((ctl, mix));
    assert!(reader.is_closed(), "the engine is gone");
}

/// A bus that is silent runs no effects, so nothing comes.
#[test]
fn a_silent_bus_gives_nothing() {
    let (mut ctl, mut mix) = setup(2);
    ctl.set_matrix(pairs(1));
    ctl.set_effects(EffectTarget::Bus(0), &[effect(1, bell(200.0, 3.0))]).unwrap();
    let mut reader = ctl.tap_effect(EffectTarget::Bus(0), EffectId(1)).unwrap().unwrap();
    left(&mut mix, 100);
    assert_eq!(read(&mut reader).len(), 0);
}

/// With the event queue full a tap waits to be taken away, as what it replaces could not go back.
#[test]
fn with_no_room_to_give_it_back_a_tap_stays() {
    let (mut ctl, mut mix) = metered(1);
    ctl.set_effects(EffectTarget::Bus(0), &[effect(1, limiter(0.0))]).unwrap();
    let reader = ctl.tap_effect(EffectTarget::Bus(0), EffectId(1)).unwrap().unwrap();
    left(&mut mix, 1);
    fill_events(&mut ctl, &mut mix);
    // Up to the last place, and one that finds none.
    (0..ctl.room() - 1).for_each(|_| assert!(ctl.play(sent(0.0, Sends::NONE)).is_ok()));
    ctl.untap_effect(EffectTarget::Bus(0), EffectId(1)).unwrap();
    assert_eq!(counting::allocations(|| (0..20).for_each(|_| mix.process(&mut [0.0; 20]))), 0);
    assert!(!reader.is_closed());
    ctl.poll_events().for_each(drop);
    left(&mut mix, 1);
    assert_eq!(closed_taps(&mut ctl), 1);
    assert!(reader.is_closed());
}
