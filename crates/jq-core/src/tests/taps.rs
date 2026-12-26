//! The effects that are looked at: where they are heard, and that nothing is tapped any longer than that.

use jq_engine::{TapFrame, TapReader};

use super::*;
use crate::meters::MeterOf;

fn limiting() -> Vec<Effect> {
    vec![Effect::new(EffectKind::new(EffectType::Limiter, false))]
}

/// Echoes for a good while after the sound.
fn echoing() -> Vec<Effect> {
    vec![Effect::new(EffectKind::Delay(Delay { time: 0.1, feedback: 0.8, wet: 1.0, ..Delay::default() }))]
}

fn cue(number: &str, effects: Vec<Effect>) -> Cue {
    with_sound(sound(number, "a.wav"), |cue| cue.effects = effects.into())
}

/// What names the first effect of a cue.
fn first(rig: &Rig, number: &str) -> MeterOf {
    let cue = rig.runner.show().cue(id_of(rig, number)).unwrap();
    MeterOf::CueEffect(cue.id, cue.kind.effects().unwrap()[0].id)
}

fn read(reader: &mut TapReader) -> Vec<TapFrame> {
    let mut frames = Vec::new();
    reader.read(|part| frames.extend_from_slice(part));
    frames
}

/// The one new tap.
fn tap(rig: &mut Rig) -> EffectTap {
    let mut taps = rig.runner.take_taps();
    assert_eq!(taps.len(), 1);
    taps.remove(0)
}

/// It gives nothing more.
fn is_over(reader: &mut TapReader) -> bool {
    read(reader);
    reader.is_closed()
}

#[test]
fn a_watched_effect_is_tapped_while_it_is_heard() {
    let mut rig = Rig::new(vec![cue("1", limiting()), cue("2", limiting())]);
    let (one, two) = (first(&rig, "1"), first(&rig, "2"));
    rig.run(20);
    rig.runner.watch_effects(std::slice::from_ref(&one));
    rig.run(20);
    assert!(rig.runner.take_taps().is_empty(), "nothing plays");
    rig.act(Action::Go);
    rig.act(Action::Go);
    rig.run(50);
    let mut of_one = tap(&mut rig);
    assert_eq!((&of_one.of, of_one.kind), (&one, EffectType::Limiter));
    let frames = read(&mut of_one.reader);
    assert!(frames.iter().any(|frame| frame.before != [0.0; 2]), "it is heard");
    rig.run(50);
    assert!(rig.runner.take_taps().is_empty(), "once");

    // Another one is looked at, and then none.
    rig.runner.watch_effects(std::slice::from_ref(&two));
    rig.run(30);
    let mut of_two = tap(&mut rig);
    assert_eq!(of_two.of, two);
    assert!(is_over(&mut of_one.reader));
    rig.runner.watch_effects(&[]);
    rig.run(30);
    assert!(is_over(&mut of_two.reader));
    assert!(rig.runner.take_taps().is_empty());
}

/// Looked away from and back at between two ticks, the reader is gone but not what is watched: there is another tap.
#[test]
fn a_reader_let_go_of_is_replaced() {
    let mut rig = Rig::new(vec![cue("1", limiting())]);
    let one = first(&rig, "1");
    rig.runner.watch_effects(&[one]);
    rig.act(Action::Go);
    rig.run(50);
    drop(tap(&mut rig).reader);
    rig.run(50);
    let mut again = tap(&mut rig).reader;
    assert!(!read(&mut again).is_empty());
    rig.run(50);
    assert!(rig.runner.take_taps().is_empty(), "once");
}

/// Taken out and put back, switched off, among others: it is tapped as long as it is there.
#[test]
fn a_tap_follows_the_edits_of_its_chain() {
    let mut rig = Rig::new(vec![cue("1", limiting())]);
    let one = first(&rig, "1");
    rig.runner.watch_effects(&[one]);
    rig.act(Action::Go);
    rig.run(50);
    let mut tapped = tap(&mut rig).reader;
    let own = limiting().remove(0);
    let effect = rig.runner.show().cue(id_of(&rig, "1")).unwrap().kind.effects().unwrap()[0].clone();
    for chain in [vec![own.clone(), effect.clone()], vec![Effect { off: true, ..effect.clone() }, own]] {
        edit_sound(&mut rig, "1", |cue| cue.effects = chain.into());
        read(&mut tapped);
        rig.run(50);
        assert!(!read(&mut tapped).is_empty());
        assert!(rig.runner.take_taps().is_empty());
    }
    edit_sound(&mut rig, "1", |cue| cue.effects.clear());
    rig.run(50);
    assert!(is_over(&mut tapped));
    edit_sound(&mut rig, "1", |cue| cue.effects = vec![effect].into());
    rig.run(50);
    let mut again = tap(&mut rig).reader;
    assert!(!read(&mut again).is_empty());
}

/// The newest voice of a cue, what rings on of it, and its preview only while it does not run itself.
#[test]
fn of_a_cue_the_newest_voice_is_tapped() {
    let mut rig = Rig::new(vec![cue("1", echoing())]);
    let (id, one) = (id_of(&rig, "1"), first(&rig, "1"));
    rig.runner.watch_effects(&[one]);
    preview_on_main_pair(&mut rig);
    rig.runner.handle(Action::Preview(id), rig.now());
    wait_preview_playing(&mut rig);
    rig.run(20);
    let mut previewed = tap(&mut rig).reader;
    rig.act(Action::StartCue(id));
    rig.run(50);
    let mut running = tap(&mut rig).reader;
    assert!(is_over(&mut previewed));
    while rig.active() == ["1"] {
        read(&mut running);
        rig.run(100);
    }
    read(&mut running);
    rig.run(50);
    assert!(!read(&mut running).is_empty(), "its tail");
    rig.act(Action::StartCue(id));
    rig.run(50);
    let mut second = tap(&mut rig).reader;
    assert!(is_over(&mut running) && !read(&mut second).is_empty());
    rig.act(Action::StopAll);
    rig.run(100);
    assert!(is_over(&mut second));
}

#[test]
fn the_effects_of_a_bus_are_tapped_whatever_plays_on_it() {
    let mut rig = Rig::new(vec![cue("1", Vec::new())]);
    let mut show = rig.runner.show().clone();
    show.busses = vec![Bus::new(Bus::MAIN, "Main")];
    show.busses[0].effects = limiting().into();
    let of = MeterOf::BusEffect(show.busses[0].id.clone(), show.busses[0].effects[0].id);
    rig.runner.set_show(show.clone());
    rig.runner.watch_effects(&[of]);
    rig.run(20);
    let mut tapped = tap(&mut rig).reader;
    assert!(read(&mut tapped).is_empty(), "nothing plays on it");
    rig.act(Action::Go);
    rig.run(50);
    assert!(!read(&mut tapped).is_empty());
    show.busses[0].effects.clear();
    rig.runner.set_show(show);
    rig.run(50);
    assert!(is_over(&mut tapped));
}

/// With another engine, as after a change of the device, what is watched is tapped there.
#[test]
fn nothing_stays_tapped_without_the_engine() {
    let mut rig = Rig::new(vec![cue("1", limiting())]);
    let one = first(&rig, "1");
    rig.runner.watch_effects(&[one]);
    rig.act(Action::Go);
    rig.run(50);
    let mut tapped = tap(&mut rig).reader;
    drop(rig);
    assert!(is_over(&mut tapped));
}
