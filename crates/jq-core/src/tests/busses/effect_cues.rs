//! Effect cues on running cues: by the samples that come out, and by what the state says of the effects.

use super::fades::{fading, idle, left, no_trouble, paused, start, with, with_cue};
use super::live::{control, failed};
use super::sends::all;
use super::*;

/// The gain of a shelf that all of the constant files lies under: how loud they are heard.
pub(super) const GAIN: EffectValue = EffectValue::BandGain { band: 1 };

/// An equalizer that makes the constant files louder by `gain_db`, and nothing else to them.
pub(super) fn shelf(gain_db: f64) -> Effect {
    let band = EqBand { shape: BandShape::LowShelf, freq: 200.0, gain_db, ..EqBand::default() };
    Effect::new(EffectKind::Eq(Equalizer { bands: vec![band], ..Equalizer::default() }))
}

pub(super) fn first(kind: EffectType, on: Option<bool>, values: &[(EffectValue, f64)]) -> EffectFade {
    let values = values.iter().map(|&(value, to)| ValueFade { value, to }).collect();
    EffectFade { on, values, ..EffectFade::new(EffectRef::first(kind)) }
}

pub(super) fn effect_cue(number: &str, targets: Targets, fades: Vec<EffectFade>, duration: f64) -> Cue {
    let curve = FadeCurve::LINEAR;
    Cue {
        number: number.into(),
        ..Cue::new(CueKind::Effect(EffectCue { fades, duration, curve, ..EffectCue::new(targets) }))
    }
}

/// Takes the shelf of all cues to `db`.
pub(super) fn to(number: &str, db: f64, secs: f64) -> Cue {
    effect_cue(number, all(), vec![first(EffectType::Eq, None, &[(GAIN, db)])], secs)
}

/// Switches the shelf of all cues.
pub(super) fn switch(number: &str, on: bool, secs: f64) -> Cue {
    effect_cue(number, all(), vec![first(EffectType::Eq, Some(on), &[])], secs)
}

/// [`with`], cue 1 going through `effects`.
pub(super) fn through(effects: Vec<Effect>, cues: Vec<Cue>) -> Rig {
    let mut rig = with(cues);
    with_cue(&mut rig, "1", Action::StopCue);
    rig.run(50);
    set_chain(&mut rig, "1", effects);
    start(&mut rig, "1");
    rig.run(100);
    rig
}

pub(super) fn set_chain(rig: &mut Rig, number: &str, effects: Vec<Effect>) {
    let id = id_of(rig, number);
    edit_show(rig, |show| {
        let cue = show.cues.iter_mut().find(|cue| cue.id == id).unwrap();
        *cue.kind.effects_mut().unwrap() = effects.into();
    });
}

/// How loud the foyer is at the end of `ms` more, dB above the file.
pub(super) fn db(rig: &mut Rig, ms: u64) -> f64 {
    let heard = rig.render(ms);
    20.0 * f64::from(heard[heard.len() - 2].abs() / FILE).log10()
}

#[track_caller]
pub(super) fn about(got: f64, want: f64) {
    assert!((got - want).abs() < 0.35, "{got}, not {want}");
}

/// The value of cue `number`'s only effect as the state has it, if that is not as saved.
fn value(rig: &Rig, number: &str) -> Option<f64> {
    let state = active_state(rig, number).unwrap();
    let effect = state.effects.first()?;
    assert!(effect.differs);
    effect.values.first().map(|value| value.now)
}

/// The runner knows what the engine has: an edit that has nothing to do with it moves nothing.
#[track_caller]
pub(super) fn stands_still(rig: &mut Rig) {
    let stands = db(rig, 50);
    edit_show(rig, |show| show.name.push('x'));
    for _ in 0..10 {
        let now = db(rig, 10);
        assert!((now - stands).abs() < 1e-3, "{now}, not {stands}");
    }
}

#[test]
fn a_cue_fades_a_value_and_saves_nothing() {
    let mut rig = through(vec![shelf(0.0)], vec![to("2", -10.0, 1.0)]);
    let before = rig.runner.show().clone();
    assert_eq!(value(&rig, "1"), None);
    start(&mut rig, "2");
    for step in 1..=9 {
        about(db(&mut rig, 100), -f64::from(step));
        about(value(&rig, "1").unwrap(), -f64::from(step));
        assert_eq!(fading(&rig), left("2", f64::from(10 - step) / 10.0));
        assert!(rig.runner.is_lively());
    }
    rig.run(100);
    about(db(&mut rig, 50), -10.0);
    assert_eq!((fading(&rig), value(&rig, "1")), (vec![], Some(-10.0)));
    assert_eq!(rig.runner.show(), &before);
    stands_still(&mut rig);
    no_trouble(&mut rig);
}

#[test]
fn a_value_goes_along_the_curve_of_the_cue() {
    let mut cue = to("2", -10.0, 1.0);
    let CueKind::Effect(effect) = &mut cue.kind else { panic!() };
    effect.curve.shape = FadeShape::EaseIn;
    let shape = effect.curve.shape.clone();
    let mut rig = through(vec![shelf(0.0)], vec![cue]);
    start(&mut rig, "2");
    for step in 1..10 {
        about(db(&mut rig, 100), -10.0 * shape.at(f64::from(step) / 10.0, false));
    }
}

#[test]
fn without_a_time_a_value_is_there_at_once_and_what_follows_comes() {
    let step = with_follow(to("2", -10.0, 0.0), FollowWhen::End);
    let mut rig = through(vec![shelf(0.0)], vec![step, to("3", -4.0, 0.0)]);
    start(&mut rig, "2");
    let steps: Vec<f32> = rig.render(100).chunks(4).map(|frame| frame[2]).collect();
    assert!(steps.windows(2).all(|s| (s[1] - s[0]).abs() < 0.05), "{steps:?}");
    about(db(&mut rig, 50), -4.0);
    assert_eq!(fading(&rig), vec![]);
    stands_still(&mut rig);
}

#[test]
fn what_follows_comes_at_the_end_or_at_once_if_there_is_nothing_to_move() {
    let next = || with_follow(to("2", -10.0, 0.5), FollowWhen::End);
    let mut rig = through(vec![shelf(0.0)], vec![next(), sound("3", "len60000.wav")]);
    start(&mut rig, "2");
    rig.run(450);
    assert_eq!(rig.active(), ["1"]);
    rig.run(100);
    assert_eq!(rig.active().len(), 2);
    // Cues without the effect, and with one of another kind; and a value it does not have.
    let band = effect_cue(
        "4",
        all(),
        vec![first(EffectType::Eq, None, &[(EffectValue::BandGain { band: 2 }, 3.0)])],
        1.0,
    );
    let band = with_follow(band, FollowWhen::End);
    for (effects, number) in [
        (vec![], "2"),
        (vec![Effect::new(EffectKind::new(EffectType::Limiter, false))], "2"),
        (vec![shelf(-3.0)], "4"),
    ] {
        let mut rig = through(
            effects,
            vec![next(), sound("3", "len60000.wav"), band.clone(), sound("5", "len60000.wav")],
        );
        start(&mut rig, number);
        rig.run(20);
        assert_eq!((fading(&rig), rig.active().len()), (vec![], 2), "the chain goes on");
        assert!(active_state(&rig, "1").unwrap().effects.is_empty());
        no_trouble(&mut rig);
    }
}

#[test]
fn an_effect_is_blended_in_and_out() {
    let mut rig = through(vec![shelf(-12.0)], vec![switch("2", false, 1.0), switch("3", true, 1.0)]);
    about(db(&mut rig, 50), -12.0);
    let wet = db_to_gain(-12.0);
    let blend = |share: f32| 20.0 * f64::from(1.0 - share * (1.0 - wet)).log10();
    let state = |rig: &Rig| {
        let effect = &active_state(rig, "1").unwrap().effects[0];
        assert!(effect.values.is_empty());
        (effect.off, (effect.share * 10.0).round() / 10.0)
    };
    start(&mut rig, "2");
    about(db(&mut rig, 500), blend(0.5));
    assert_eq!(state(&rig), (true, 0.5));
    about(db(&mut rig, 550), 0.0);
    assert_eq!(state(&rig), (true, 0.0));
    stands_still(&mut rig);
    start(&mut rig, "3");
    about(db(&mut rig, 300), blend(0.3));
    assert_eq!(state(&rig), (false, 0.3));
    rig.run(750);
    assert!(active_state(&rig, "1").unwrap().effects.is_empty(), "as saved again");
    about(db(&mut rig, 50), -12.0);
}

#[test]
fn a_paused_cue_lets_the_value_stand() {
    let mut rig = through(vec![shelf(0.0)], vec![to("2", -10.0, 1.0)]);
    start(&mut rig, "2");
    rig.run(300);
    with_cue(&mut rig, "2", Action::PauseCue);
    let stands = db(&mut rig, 50);
    about(stands, -3.0);
    about(db(&mut rig, 1000), stands);
    about(value(&rig, "1").unwrap(), stands);
    assert_eq!(fading(&rig), paused("2", 0.7));
    stands_still(&mut rig);
    with_cue(&mut rig, "2", Action::ResumeCue);
    about(db(&mut rig, 300), -6.0);
    rig.run(450);
    stands_still(&mut rig);
    about(db(&mut rig, 50), -10.0);
}

#[test]
fn a_stopped_cue_leaves_the_value_where_it_is() {
    for first_paused in [false, true] {
        for all_of_it in [false, true] {
            let effects = vec![shelf(0.0)];
            let mut rig = through(effects, vec![to("2", -10.0, 1.0), to("3", -8.0, 0.2)]);
            start(&mut rig, "2");
            rig.run(400);
            if first_paused {
                with_cue(&mut rig, "2", Action::PauseCue);
                rig.run(50);
            }
            with_cue(&mut rig, "2", Action::StopCue);
            assert_eq!(fading(&rig), []);
            let stands = db(&mut rig, 50);
            about(stands, -4.0);
            assert!((db(&mut rig, 1000) - stands).abs() < 1e-3);
            assert!((value(&rig, "1").unwrap() - stands).abs() < 0.1, "asked of the engine");
            assert!(!rig.runner.is_lively());
            stands_still(&mut rig);
            if all_of_it {
                start(&mut rig, "3");
                about(db(&mut rig, 250), -8.0);
            }
            no_trouble(&mut rig);
        }
    }
}

/// A fade of the presence stopped on the way rests there, and an edit of something else does not end that.
#[test]
fn an_effect_blended_in_part_stays_so() {
    let mut rig =
        through(vec![shelf(-12.0)], vec![switch("2", false, 1.0), to("3", 0.0, 0.1), switch("4", true, 0.1)]);
    start(&mut rig, "2");
    rig.run(500);
    with_cue(&mut rig, "2", Action::StopCue);
    let stands = db(&mut rig, 50);
    about(db(&mut rig, 500), stands);
    stands_still(&mut rig);
    let share = active_state(&rig, "1").unwrap().effects[0].share;
    assert!((share - 0.5).abs() < 0.03, "{share}");
    start(&mut rig, "3");
    about(db(&mut rig, 200), 0.0);
    start(&mut rig, "4");
    rig.run(200);
    let state = active_state(&rig, "1").unwrap().effects.remove(0);
    assert_eq!((state.off, state.share, state.values.len()), (false, 1.0, 1));
}

#[test]
fn a_newer_cue_takes_a_value_over_and_leaves_the_others() {
    let freq = EffectValue::BandFreq { band: 1 };
    let two = effect_cue("2", all(), vec![first(EffectType::Eq, None, &[(GAIN, -10.0), (freq, 100.0)])], 1.0);
    let mut rig = through(vec![shelf(0.0)], vec![two, to("3", 0.0, 0.2), to("4", -6.0, 0.5)]);
    start(&mut rig, "2");
    rig.run(500);
    start(&mut rig, "3");
    rig.run(10);
    assert_eq!(fading(&rig).len(), 2, "cue 2 still has the frequency");
    about(db(&mut rig, 240), 0.0);
    let values = |rig: &Rig| active_state(rig, "1").unwrap().effects.remove(0).values;
    let [value] = values(&rig)[..] else { panic!("{:?}", values(&rig)) };
    assert!(value.value == freq && value.now < 150.0 && value.now > 100.0, "{value:?}");
    // A pause of the older holds only what it has left.
    with_cue(&mut rig, "2", Action::PauseCue);
    start(&mut rig, "4");
    about(db(&mut rig, 250), -3.0);
    rig.run(300);
    with_cue(&mut rig, "2", Action::ResumeCue);
    rig.run(300);
    assert_eq!((fading(&rig), values(&rig).len()), (vec![], 2));

    // One that has nothing left is over.
    let mut rig = through(vec![shelf(0.0)], vec![to("2", -10.0, 1.0), to("3", 0.0, 0.5)]);
    start(&mut rig, "2");
    rig.run(500);
    start(&mut rig, "3");
    rig.run(10);
    assert_eq!(fading(&rig), left("3", 0.49));
    with_cue(&mut rig, "2", Action::StopCue);
    about(db(&mut rig, 540), 0.0);
    no_trouble(&mut rig);
}

#[test]
fn a_cue_started_later_has_its_effects_as_saved() {
    let mut rig = through(vec![shelf(0.0)], vec![to("2", -10.0, 0.5)]);
    start(&mut rig, "2");
    rig.run(200);
    with_cue(&mut rig, "1", Action::StopCue);
    rig.run(50);
    start(&mut rig, "1");
    about(db(&mut rig, 100), 0.0);
    about(db(&mut rig, 500), 0.0);
    assert_eq!((value(&rig, "1"), fading(&rig)), (None, vec![]));
}

/// The next item is at the end of the move, as with a level.
#[test]
fn a_playlist_keeps_the_values_for_its_next_item() {
    let list = |cues: Vec<Cue>| {
        let mut items = playlist("5", &["len1000.wav", "len60000.wav"], 0.1, false);
        *items.kind.busses_mut().unwrap() = vec![send("foyer", 0.0)];
        *items.kind.effects_mut().unwrap() = vec![shelf(-4.0)].into();
        let mut rig = idle(std::iter::once(items).chain(cues).collect());
        start(&mut rig, "5");
        rig.run(700);
        rig
    };
    let mut rig = list(vec![to("2", -10.0, 1.0)]);
    start(&mut rig, "2");
    rig.run(500);
    about(db(&mut rig, 50), -10.0);
    assert_eq!(value(&rig, "5"), Some(-10.0));
    stands_still(&mut rig);
    // Or where it was stopped.
    let mut rig = list(vec![to("2", -10.0, 1.0)]);
    start(&mut rig, "2");
    rig.run(200);
    with_cue(&mut rig, "2", Action::StopCue);
    let stands = db(&mut rig, 50);
    rig.run(300);
    about(db(&mut rig, 50), stands);
    // Off, or in part.
    for (stop, share) in [(false, 0.0), (true, 0.5)] {
        let mut rig = list(vec![switch("2", false, 0.2)]);
        start(&mut rig, "2");
        rig.run(100);
        if stop {
            with_cue(&mut rig, "2", Action::StopCue);
        }
        rig.run(500);
        let wet = 1.0 - share * (1.0 - f64::from(db_to_gain(-4.0)));
        about(db(&mut rig, 50), 20.0 * wet.log10());
        stands_still(&mut rig);
    }
}

#[test]
fn an_edit_of_a_value_ends_only_its_own_move() {
    let both = first(EffectType::Eq, Some(false), &[(GAIN, -10.0)]);
    let cue = effect_cue("2", all(), vec![both], 1.0);
    let mut rig = through(vec![shelf(0.0)], vec![cue]);
    let edit = |rig: &mut Rig, change: fn(&mut Effect)| {
        let mut effects = rig.runner.show().cues[0].kind.effects().unwrap().to_vec();
        change(&mut effects[0]);
        set_chain(rig, "1", effects);
    };
    start(&mut rig, "2");
    rig.run(300);
    edit(&mut rig, |effect| assert!(effect.kind.set_value(GAIN, -12.0)));
    rig.run(20);
    let state = active_state(&rig, "1").unwrap().effects.remove(0);
    assert!(state.values.is_empty() && state.off && state.share > 0.5, "{state:?}");
    assert_eq!(fading(&rig).len(), 1);
    // The rest too: the cue has nothing left.
    edit(&mut rig, |effect| effect.off = true);
    edit(&mut rig, |effect| effect.off = false);
    rig.run(10);
    assert_eq!(fading(&rig), []);
    about(db(&mut rig, 100), -12.0);
    assert!(active_state(&rig, "1").unwrap().effects.is_empty());
    // Taken out and put back: as saved.
    start(&mut rig, "2");
    rig.run(1050);
    let effects = rig.runner.show().cues[0].kind.effects().unwrap().to_vec();
    set_chain(&mut rig, "1", vec![]);
    about(db(&mut rig, 100), 0.0);
    set_chain(&mut rig, "1", effects);
    about(db(&mut rig, 100), -12.0);
    stands_still(&mut rig);
}

/// Edits of the chain around it leave a move alone; those of the cue that makes it count from its next GO.
#[test]
fn a_move_survives_edits_of_the_chain_and_of_its_cue() {
    let mut rig = through(vec![shelf(0.0)], vec![to("2", -10.0, 1.0)]);
    start(&mut rig, "2");
    rig.run(200);
    let mut effects = rig.runner.show().cues[0].kind.effects().unwrap().to_vec();
    effects.insert(0, shelf(-3.0));
    set_chain(&mut rig, "1", effects.clone());
    rig.run(200);
    effects.remove(0);
    set_chain(&mut rig, "1", effects);
    about(db(&mut rig, 100), -5.0);
    edit_show(&mut rig, |show| {
        let CueKind::Effect(effect) = &mut show.cues[1].kind else { panic!() };
        (effect.duration, effect.fades[0].values[0].to) = (5.0, 10.0);
    });
    about(db(&mut rig, 200), -7.0);
    about(db(&mut rig, 400), -10.0);
    // Deleted on the way, it ends as a volume cue does.
    let mut rig = through(vec![shelf(0.0)], vec![to("2", -10.0, 1.0), switch("3", false, 0.1)]);
    start(&mut rig, "2");
    rig.run(200);
    edit_show(&mut rig, |show| drop(show.cues.remove(1)));
    rig.run(1000);
    start(&mut rig, "3");
    about(db(&mut rig, 200), 0.0);
    no_trouble(&mut rig);
}

#[test]
fn a_reset_cue_brings_the_effects_back() {
    let reset = |secs: f64| {
        let mut cue = Cue::new(CueKind::control(ControlKind::Reset, all()));
        let CueKind::Reset(reset) = &mut cue.kind else { panic!() };
        reset.duration = secs;
        Cue { number: "3".into(), ..cue }
    };
    let both = first(EffectType::Eq, Some(false), &[(GAIN, -10.0)]);
    let mut rig = through(vec![shelf(-4.0)], vec![effect_cue("2", all(), vec![both], 0.1), reset(0.5)]);
    start(&mut rig, "2");
    about(db(&mut rig, 200), 0.0);
    start(&mut rig, "3");
    rig.run(100);
    assert_eq!(fading(&rig), left("3", 0.4));
    rig.run(450);
    about(db(&mut rig, 50), -4.0);
    assert!(active_state(&rig, "1").unwrap().effects.is_empty());
    stands_still(&mut rig);
    // Also while they still move.
    start(&mut rig, "2");
    rig.run(50);
    start(&mut rig, "3");
    about(db(&mut rig, 550), -4.0);
    no_trouble(&mut rig);
}

#[test]
fn a_paused_cue_has_its_values_at_once_and_what_it_was_moved_to_stands() {
    let mut rig = through(vec![shelf(0.0)], vec![to("2", -10.0, 1.0)]);
    with_cue(&mut rig, "1", Action::PauseCue);
    rig.run(50);
    start(&mut rig, "2");
    rig.run(50);
    assert_eq!((fading(&rig), value(&rig, "1")), (vec![], Some(-10.0)));
    with_cue(&mut rig, "1", Action::ResumeCue);
    about(db(&mut rig, 100), -10.0);

    // Paused on the way, the value stands with its cue.
    let mut rig = through(vec![shelf(0.0)], vec![to("2", -10.0, 1.0)]);
    start(&mut rig, "2");
    rig.run(300);
    with_cue(&mut rig, "1", Action::PauseCue);
    rig.run(300);
    about(value(&rig, "1").unwrap(), -3.0);
    with_cue(&mut rig, "1", Action::ResumeCue);
    about(db(&mut rig, 200), -5.0);
    about(value(&rig, "1").unwrap(), -5.0);
    rig.run(600);
    about(db(&mut rig, 50), -10.0);
}

/// The echoes of a cue that is over still change, without anything taking its time for it.
#[test]
fn what_rings_on_is_moved_as_well() {
    let echoes = Delay { time: 0.1, feedback: 0.9, wet: 1.0, ..Delay::default() };
    let next = effect_cue("3", all(), vec![first(EffectType::Delay, None, &[(EffectValue::Wet, 0.0)])], 0.5);
    let mut short = sound("2", "len200.wav");
    *short.kind.effects_mut().unwrap() = vec![Effect::new(EffectKind::Delay(echoes))].into();
    let mut rig = idle(vec![short, next]);
    start(&mut rig, "2");
    rig.run(300);
    assert!(rig.active().is_empty());
    let loud = |rig: &mut Rig| rig.render(100).iter().fold(0.0f32, |peak, s| peak.max(s.abs()));
    assert!(loud(&mut rig) > 0.1);
    start(&mut rig, "3");
    assert_eq!(fading(&rig), []);
    rig.run(600);
    assert!(loud(&mut rig) < 1e-3);
    no_trouble(&mut rig);
}

#[test]
fn a_reverb_switched_on_needs_room() {
    let dry_ones = |rig: &mut Rig| {
        let of = |notice: &Notice| matches!(notice, Notice::TooManyReverbs { .. });
        rig.runner.take_notices().iter().filter(|notice| of(notice)).count()
    };
    let rig = |cost: f64| {
        let reverb = |off: bool| Effect { off, ..Effect::new(EffectKind::new(EffectType::Reverb, false)) };
        let on = |number: &str, target: &Cue, on: bool, secs: f64| {
            let fades = vec![first(EffectType::Reverb, Some(on), &[])];
            effect_cue(number, Targets::Cues(vec![target.id]), fades, secs)
        };
        let cues: Vec<Cue> = ["1", "2"]
            .map(|number| {
                let mut cue = sound(number, "len60000.wav");
                *cue.kind.effects_mut().unwrap() = vec![reverb(number == "2")].into();
                cue
            })
            .into();
        let more = [on("3", &cues[1], true, 0.2), on("4", &cues[0], false, 0.5)];
        let mut rig = Rig::on(Show { cues: cues.into_iter().chain(more).collect(), ..Show::default() }, cost);
        start(&mut rig, "1");
        start(&mut rig, "2");
        rig.run(50);
        rig
    };
    let state =
        |rig: &Rig| active_state(rig, "2").unwrap().effects.first().map(|effect| (effect.off, effect.share));
    let mut roomy = rig(0.01);
    assert_eq!(state(&roomy), None);
    start(&mut roomy, "3");
    roomy.run(250);
    assert_eq!((state(&roomy), dry_ones(&mut roomy)), (Some((false, 1.0)), 0));

    // One has room, and is still heard while it is faded out.
    let mut tight = rig(0.15);
    start(&mut tight, "4");
    tight.run(100);
    start(&mut tight, "3");
    tight.run(50);
    assert_eq!((state(&tight), dry_ones(&mut tight)), (Some((false, 0.0)), 1));
    tight.run(500);
    assert_eq!(dry_ones(&mut tight), 0, "told once");
    // Another start finds the room that is there now.
    start(&mut tight, "3");
    tight.run(250);
    assert_eq!((state(&tight), dry_ones(&mut tight)), (Some((false, 1.0)), 0));
}

/// The device stands still and the queue is full: what is done to the cue is made up for.
#[test]
fn a_full_queue_loses_no_move_pause_or_stop() {
    let jam = |rig: &mut Rig| {
        let id = id_of(rig, "6");
        for i in 0..3000 {
            rig.act(if i % 2 == 0 { Action::PauseCue(id) } else { Action::ResumeCue(id) });
        }
        rig.runner.take_notices();
    };
    // Cue 6 plays elsewhere.
    let other = on_busses("6", &[send("main", 0.0)]);
    let mut rig = through(vec![shelf(0.0)], vec![to("2", -10.0, 1.0), other]);
    edit_show(&mut rig, |show| show.cues.iter_mut().for_each(|cue| cue.others = None));
    start(&mut rig, "6");
    rig.run(50);
    jam(&mut rig);
    start(&mut rig, "2");
    assert!(failed(&mut rig) <= 1);
    about(db(&mut rig, 300), -3.0);
    jam(&mut rig);
    with_cue(&mut rig, "2", Action::PauseCue);
    rig.run(50);
    let stands = db(&mut rig, 50);
    about(stands, -3.2);
    about(db(&mut rig, 300), stands);
    jam(&mut rig);
    with_cue(&mut rig, "2", Action::ResumeCue);
    rig.run(50);
    jam(&mut rig);
    with_cue(&mut rig, "2", Action::StopCue);
    rig.run(50);
    let stands = db(&mut rig, 50);
    assert!((db(&mut rig, 500) - stands).abs() < 1e-3);
    about(value(&rig, "1").unwrap(), stands);
    stands_still(&mut rig);
}

/// Cues are told apart: only the targets are moved, a bus's cues by where they play.
#[test]
fn only_the_targets_are_moved() {
    let on_bus = |bus: &str| {
        let fades = vec![first(EffectType::Eq, None, &[(GAIN, -10.0)])];
        effect_cue("2", Targets::Bus { bus: bus.into() }, fades, 0.1)
    };
    for (bus, moved) in [("foyer", true), ("side", false)] {
        let mut rig = through(vec![shelf(0.0)], vec![on_bus(bus)]);
        edit_show(&mut rig, |show| show.busses.push(Bus::new("side", "Side")));
        start(&mut rig, "2");
        about(db(&mut rig, 200), if moved { -10.0 } else { 0.0 });
    }
}

#[test]
fn control_of_the_bus_leaves_the_effects_of_the_cue() {
    let mut rig = through(vec![shelf(0.0)], vec![to("2", -10.0, 0.1)]);
    start(&mut rig, "2");
    rig.run(200);
    control(&mut rig, Control::BusReset { bus: None });
    about(db(&mut rig, 100), -10.0);
}

/// What a command or an OSC address does to the first equalizer of cue `number`, over `fade` seconds.
fn by_hand(rig: &mut Rig, number: &str, to: EffectTo, fade: f64) {
    let (cue, effect) = (id_of(rig, number), EffectRef::first(EffectType::Eq));
    control(rig, Control::CueEffect { cue, effect, to, fade });
}

#[test]
fn values_and_switches_are_moved_without_a_cue() {
    let gain = |to, relative| EffectTo::Value { value: GAIN, to, relative };
    let mut rig = through(vec![shelf(0.0)], vec![to("2", -10.0, 1.0)]);
    let before = rig.runner.show().clone();
    by_hand(&mut rig, "1", gain(-6.0, false), 1.0);
    // Halfway along an S.
    about(db(&mut rig, 500), -3.0);
    // A step counts from where it goes, and stays within the range.
    by_hand(&mut rig, "1", gain(-2.0, true), 0.0);
    about(db(&mut rig, 200), -8.0);
    by_hand(&mut rig, "1", gain(-100.0, true), 0.0);
    about(db(&mut rig, 200), -18.0);
    let state = active_state(&rig, "1").unwrap();
    assert_eq!(state.effects[0].values[0].now, -18.0);

    by_hand(&mut rig, "1", EffectTo::On(None), 0.0);
    about(db(&mut rig, 200), 0.0);
    let eq = [(id_of(&rig, "1"), EffectRef::first(EffectType::Eq))];
    assert!(!rig.runner.effects_are_on(&eq));
    by_hand(&mut rig, "1", EffectTo::On(None), 0.0);
    about(db(&mut rig, 200), -18.0);
    assert!(rig.runner.effects_are_on(&eq));

    // A cue takes it over from there, and a value set takes it from the cue.
    start(&mut rig, "2");
    about(db(&mut rig, 500), -14.0);
    by_hand(&mut rig, "1", gain(-4.0, false), 0.0);
    about(db(&mut rig, 700), -4.0);
    let cue = id_of(&rig, "1");
    control(&mut rig, Control::Reset { cue, fade: 0.0 });
    about(db(&mut rig, 200), 0.0);
    assert_eq!(value(&rig, "1"), None);
    assert_eq!(rig.runner.show(), &before);
    // It has no second equalizer.
    let effect = EffectRef { kind: EffectType::Eq, number: 2 };
    control(&mut rig, Control::CueEffect { cue, effect, to: gain(-9.0, false), fade: 0.0 });
    about(db(&mut rig, 200), 0.0);
    stands_still(&mut rig);
    no_trouble(&mut rig);
}
