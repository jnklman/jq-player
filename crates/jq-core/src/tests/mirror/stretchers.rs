//! As many stretchers as both computers have: whoever gets none gets none on both.

use super::*;

/// The numbers of the cues that run, with whether they had to do without a stretcher.
fn unstretched(rig: &Rig) -> Vec<(String, bool)> {
    let number = |cue: CueId| rig.runner.show().cue(cue).unwrap().number.clone();
    let voices = rig.runner.snapshot(rig.now()).voices;
    sorted(voices.iter().map(|voice| (number(voice.name.0), voice.unstretched)).collect())
}

fn of(cues: &[(&str, bool)]) -> Vec<(String, bool)> {
    cues.iter().map(|(number, without)| (number.to_string(), *without)).collect()
}

fn stretched(number: &str, file: &str) -> Cue {
    with_speed(sound(number, file), 110.0, true, 0.0)
}

fn warnings(rig: &mut Rig) -> usize {
    let notices = rig.runner.take_notices();
    notices.iter().filter(|notice| matches!(notice, Notice::TooManyStretchers { .. })).count()
}

/// The second goes by what it is told, whatever it would have done itself.
#[test]
fn one_too_many_goes_without_on_both() {
    let cues =
        vec![stretched("1", "len2000.wav"), stretched("2", "len3000.wav"), stretched("3", "len3000.wav")];
    let mut pair = Pair::new(cues);
    pair.lead.runner.set_stretchers(Some(1));
    pair.beside.runner.set_stretchers(Some(3));
    pair.act(Action::Go);
    pair.act(Action::Go);
    // It starts at once all the same.
    assert_eq!(pair.lead.active().len(), 2);
    pair.agree_after(300);
    for rig in [&mut pair.lead, &mut pair.beside] {
        assert_eq!(unstretched(rig), of(&[("1", false), ("2", true)]));
        assert_eq!(warnings(rig), 1);
    }
    // Once the first is over, the next has its stretcher.
    pair.run_until_over("1");
    pair.run(100);
    pair.act(Action::Go);
    pair.agree_after(100);
    for rig in [&pair.lead, &pair.beside] {
        assert_eq!(unstretched(rig), of(&[("2", true), ("3", false)]));
    }
}

/// Nobody tells of it.
#[test]
fn what_starts_by_itself_comes_to_the_same() {
    let chain = |number: &str| with_follow(stretched(number, "len3000.wav"), FollowWhen::Start);
    let mut pair = Pair::new(vec![chain("1"), chain("2"), chain("3"), stretched("4", "len3000.wav")]);
    for rig in [&mut pair.lead, &mut pair.beside] {
        rig.runner.set_stretchers(Some(2));
    }
    pair.act(Action::Go);
    pair.agree_after(300);
    for rig in [&pair.lead, &pair.beside] {
        assert_eq!(unstretched(rig), of(&[("1", false), ("2", false), ("3", true), ("4", true)]));
    }
}

/// One that is given another pitch only while it plays, and one loaded in its middle.
#[test]
fn changes_and_loads_go_the_same_way() {
    let cues = vec![stretched("1", "len9000.wav"), sound("2", "len9000.wav"), stretched("3", "len9000.wav")];
    let mut pair = Pair::new(cues);
    [&mut pair.lead, &mut pair.beside].into_iter().for_each(|rig| know_lengths(rig, &["len9000.wav"]));
    pair.lead.runner.set_stretchers(Some(1));
    pair.beside.runner.set_stretchers(Some(9));
    pair.act(Action::Go);
    pair.act(Action::Go);
    pair.run(200);
    let (second, third) = (pair.id("2"), pair.id("3"));
    let to =
        Control::Rate { cue: second, rate: Some(120.0), transpose: Some(0.0), relative: false, fade: 0.0 };
    pair.control(to);
    pair.act(Action::StartAt(third, 1000));
    pair.agree_after(300);
    for rig in [&pair.lead, &pair.beside] {
        assert_eq!(unstretched(rig), of(&[("1", false), ("2", true), ("3", true)]));
    }
}

/// Without a number it is up to the engine, as ever.
#[test]
fn without_a_number_the_engine_gives_what_it_has() {
    let config = EngineConfig { stretchers: 1, ..EngineConfig::new(RATE, 2) };
    let cues = vec![stretched("1", "len2000.wav"), stretched("2", "len2000.wav")];
    let mut rig = Rig::with(Show { cues, ..Show::default() }, config);
    assert_eq!(rig.runner.own_stretchers(), 1);
    rig.act(Action::Go);
    rig.act(Action::Go);
    rig.run(200);
    assert_eq!(unstretched(&rig), of(&[("1", false), ("2", true)]));
    assert_eq!(warnings(&mut rig), 1);
}

/// Of reverbs there are only so many as well. How many ring at a moment is not quite the same on both.
#[test]
fn a_cue_gets_its_reverb_if_it_got_it_on_the_first() {
    let with_reverb = |number: &str| {
        let mut cue = sound(number, "len9000.wav");
        *cue.kind.effects_mut().unwrap() = vec![crate::tests::effects::reverb()].into();
        cue
    };
    for busy in [true, false] {
        let mut pair = Pair::new(vec![with_reverb("1"), with_reverb("2")]);
        let other = pair.id("2");
        // There is room for one, which one of the two has given away.
        for rig in [&mut pair.lead, &mut pair.beside] {
            rig.runner.set_reverb_cost(Some(0.15));
        }
        let rig = if busy { &mut pair.beside } else { &mut pair.lead };
        let telling = rig.runner.is_telling();
        rig.runner.set_telling(None);
        rig.runner.handle(Action::StartCue(other), rig.now());
        rig.runner.set_telling(telling.then(|| rig.now()));
        pair.act(Action::Go);
        pair.run(100);
        for rig in [&pair.lead, &pair.beside] {
            let voices = rig.runner.snapshot(rig.now()).voices;
            let first = voices.iter().find(|voice| voice.name.0 != other).unwrap();
            assert_eq!(first.dry.is_empty(), busy);
        }
    }
}
