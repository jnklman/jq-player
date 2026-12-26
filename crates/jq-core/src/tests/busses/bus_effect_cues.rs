//! Effect cues on the effects of a bus itself: what they move lies over the saved chain, as the live level does.

use super::effect_cues::{GAIN, about, db, effect_cue, off, shelf};
use super::fades::{fading, idle, left, no_trouble, paused, start, with_cue};
use super::live::{control, reset};
use super::*;

fn foyer() -> Targets {
    Targets::BusEffects { bus_effects: "foyer".into() }
}

fn to(number: &str, db: f64, secs: f64) -> Cue {
    effect_cue(number, foyer(), vec![shelf(db)], secs)
}

/// Switches its shelf off.
fn out(number: &str, secs: f64) -> Cue {
    effect_cue(number, foyer(), vec![off(shelf(0.0))], secs)
}

/// Cue 1 on the main bus and the foyer, which goes through a shelf of `gain_db`.
fn playing(gain_db: f64, cues: Vec<Cue>) -> Rig {
    let mut rig = idle(cues);
    edit_show(&mut rig, |show| show.busses[1].effects = vec![shelf(gain_db)].into());
    start(&mut rig, "1");
    rig.run(100);
    rig
}

fn state(rig: &Rig) -> EffectState {
    rig.runner.state(rig.now()).busses[1].effects[0].clone()
}

/// The shelf as it is now, if it is not as saved.
fn value(rig: &Rig) -> Option<f64> {
    state(rig).values.first().map(|value| value.now)
}

fn edit(rig: &mut Rig, change: impl FnOnce(&mut Effect)) {
    edit_show(rig, |show| change(&mut show.busses[1].effects[0]));
}

#[track_caller]
fn stands_still(rig: &mut Rig) {
    super::effect_cues::stands_still(rig);
}

#[test]
fn a_cue_fades_a_value_of_a_bus_and_saves_nothing() {
    let next = with_follow(to("2", -10.0, 1.0), FollowWhen::End);
    let mut rig = playing(0.0, vec![next, to("3", -4.0, 0.0)]);
    let before = rig.runner.show().clone();
    start(&mut rig, "2");
    for step in 1..=9 {
        let heard = rig.render(100);
        assert_eq!(heard[heard.len() - 4], FILE, "the main bus is not moved");
        about(value(&rig).unwrap(), -f64::from(step));
        assert_eq!(fading(&rig), left("2", f64::from(10 - step) / 10.0));
        assert!(rig.runner.is_lively() && state(&rig).differs);
    }
    about(db(&mut rig, 100), -10.0);
    about(db(&mut rig, 100), -4.0);
    assert_eq!((value(&rig), fading(&rig)), (Some(-4.0), vec![]));
    assert!(!rig.runner.state(rig.now()).busses[1].differs, "its level is as saved");
    assert_eq!(rig.runner.show(), &before);
    assert!(rig.runner.state(rig.now()).active[0].effects.is_empty());
    stands_still(&mut rig);
    // The next cue on it is heard so.
    with_cue(&mut rig, "1", Action::StopCue);
    rig.run(500);
    start(&mut rig, "1");
    about(db(&mut rig, 100), -4.0);
    no_trouble(&mut rig);
}

#[test]
fn a_bus_with_nothing_to_do_or_that_is_gone_takes_no_time() {
    for (show_edit, cue) in [
        ((|show| show.busses[1].effects.clear()) as fn(&mut Show), out("2", 1.0)),
        (|show| show.busses.truncate(1), to("2", -10.0, 1.0)),
    ] {
        let next = with_follow(cue, FollowWhen::End);
        let mut rig = playing(0.0, vec![next, sound("3", "len60000.wav")]);
        edit_show(&mut rig, show_edit);
        start(&mut rig, "2");
        rig.run(20);
        assert_eq!((fading(&rig), rig.active().len()), (vec![], 2), "the chain goes on");
        no_trouble(&mut rig);
    }
}

#[test]
fn it_takes_its_time_with_nothing_playing() {
    let next = with_follow(to("2", -10.0, 1.0), FollowWhen::End);
    let mut rig = idle(vec![next, sound("3", "len60000.wav")]);
    edit_show(&mut rig, |show| show.busses[1].effects = vec![shelf(0.0)].into());
    start(&mut rig, "2");
    rig.run(500);
    about(value(&rig).unwrap(), -5.0);
    start(&mut rig, "1");
    about(db(&mut rig, 200), -7.0);
    assert_eq!(rig.active(), ["1"]);
    rig.run(320);
    assert_eq!(rig.active().len(), 2);
}

#[test]
fn a_pause_holds_and_a_stop_leaves_it() {
    for stop in [Action::StopCue, Action::FadeCue] {
        let mut rig = playing(0.0, vec![to("2", -10.0, 1.0)]);
        start(&mut rig, "2");
        rig.run(300);
        with_cue(&mut rig, "2", Action::PauseCue);
        let stands = db(&mut rig, 50);
        about(stands, -3.0);
        assert!((db(&mut rig, 500) - stands).abs() < 1e-3);
        about(value(&rig).unwrap(), stands);
        assert_eq!(fading(&rig), paused("2", 0.7));
        with_cue(&mut rig, "2", Action::ResumeCue);
        rig.run(200);
        with_cue(&mut rig, "2", stop);
        assert_eq!(fading(&rig), []);
        let stands = db(&mut rig, 50);
        about(stands, -5.0);
        assert!((db(&mut rig, 1000) - stands).abs() < 1e-3);
        assert!((value(&rig).unwrap() - stands).abs() < 0.1);
        stands_still(&mut rig);
        no_trouble(&mut rig);
    }
}

#[test]
fn stops_of_everything_leave_the_bus_where_it_stands() {
    for action in [Action::StopAll, Action::FadeAll, Action::Panic] {
        let mut rig = playing(0.0, vec![to("2", -10.0, 1.0)]);
        start(&mut rig, "2");
        rig.run(400);
        rig.act(action);
        assert_eq!(fading(&rig), []);
        rig.run(10_000);
        about(value(&rig).unwrap(), -4.0);
        start(&mut rig, "1");
        about(db(&mut rig, 100), -4.0);
    }
}

#[test]
fn whatever_touches_a_value_last_has_it() {
    type Touch = fn(&mut Rig);
    let touches: [(Touch, f64); 5] = [
        (|rig| start(rig, "3"), -6.0),
        (|rig| reset(rig, Some("foyer")), 0.0),
        (|rig| rig.act(Action::ResetShow), 0.0),
        (|rig| edit(rig, |effect| assert!(effect.kind.set_value(GAIN, -8.0))), -8.0),
        (|rig| edit_show(rig, |show| show.busses[1].effects = vec![shelf(-7.0)].into()), -7.0),
    ];
    for (i, (touch, gain)) in touches.into_iter().enumerate() {
        for first_paused in [false, true] {
            let mut rig = playing(0.0, vec![to("2", -10.0, 1.0), to("3", -6.0, 0.0)]);
            start(&mut rig, "2");
            rig.run(400);
            if first_paused {
                with_cue(&mut rig, "2", Action::PauseCue);
                rig.run(50);
            }
            touch(&mut rig);
            rig.run(100);
            // (The cue still has the switch when only a value is edited.)
            assert_eq!(fading(&rig).len(), usize::from(i == 3), "touch {i}");
            with_cue(&mut rig, "2", Action::StopCue);
            start(&mut rig, "1");
            about(db(&mut rig, 100), gain);
            about(db(&mut rig, 700), gain);
            assert_eq!(state(&rig).differs, i == 0, "touch {i}");
            stands_still(&mut rig);
        }
    }
}

/// On and off live, by a cue and from the mixer: the last one counts, and a value moves on meanwhile.
#[test]
fn a_live_switch_and_a_cue_go_together() {
    let mut rig = playing(-12.0, vec![out("2", 0.5), to("3", -6.0, 0.5)]);
    let id = state(&rig).id;
    let switch = |rig: &mut Rig, off| {
        control(rig, Control::BusEffectOff { bus: "foyer".into(), effect: id, off });
    };
    start(&mut rig, "2");
    rig.run(250);
    let now = state(&rig);
    assert!(now.off && now.differs && (now.share - 0.5).abs() < 0.05, "{now:?}");
    switch(&mut rig, Some(false));
    rig.run(50);
    assert_eq!(fading(&rig), []);
    about(db(&mut rig, 50), -12.0);
    assert!(!state(&rig).differs);
    // A toggle goes by what the cue made of it.
    start(&mut rig, "2");
    about(db(&mut rig, 600), 0.0);
    switch(&mut rig, None);
    about(db(&mut rig, 100), -12.0);
    // Off while its value moves, and back.
    start(&mut rig, "3");
    rig.run(100);
    switch(&mut rig, Some(true));
    about(db(&mut rig, 100), 0.0);
    assert_eq!(fading(&rig), left("3", 0.3));
    switch(&mut rig, Some(false));
    about(db(&mut rig, 400), -6.0);
    assert_eq!(value(&rig), Some(-6.0));
    // The saved switch is edited: the value stays.
    switch(&mut rig, Some(true));
    edit(&mut rig, |effect| effect.off = true);
    edit(&mut rig, |effect| effect.off = false);
    about(db(&mut rig, 100), -6.0);
    reset(&mut rig, Some("foyer"));
    about(db(&mut rig, 100), -12.0);
    stands_still(&mut rig);
}

#[test]
fn a_bus_taken_out_and_put_back_is_as_saved() {
    let mut rig =
        playing(0.0, vec![with_follow(to("2", -10.0, 1.0), FollowWhen::End), sound("3", "len100.wav")]);
    start(&mut rig, "2");
    rig.run(300);
    let undo = rig.runner.show().clone();
    edit_show(&mut rig, |show| show.busses.truncate(1));
    rig.run(20);
    assert_eq!(fading(&rig), []);
    rig.runner.set_show(undo);
    rig.run(1000);
    assert!(!state(&rig).differs);
    about(db(&mut rig, 50), 0.0);
    no_trouble(&mut rig);
}

#[test]
fn a_reopened_device_goes_on_with_the_values() {
    let reopen = |old: &mut Rig| {
        let mut new = rig_with(old.runner.show().clone(), old.runner.settings().clone(), 4);
        old.runner.carry_over(&mut new.runner);
        new
    };
    for first_paused in [false, true] {
        let mut old = playing(0.0, vec![to("2", -10.0, 1.0)]);
        start(&mut old, "2");
        old.run(400);
        if first_paused {
            with_cue(&mut old, "2", Action::PauseCue);
        }
        let mut new = reopen(&mut old);
        assert_eq!(fading(&old), []);
        about(value(&new).unwrap(), -4.0);
        start(&mut new, "1");
        if first_paused {
            about(db(&mut new, 100), -4.0);
            about(db(&mut new, 500), -4.0);
            with_cue(&mut new, "2", Action::ResumeCue);
        }
        about(db(&mut new, 300), -7.0);
        with_cue(&mut new, "2", Action::StopCue);
        let stands = db(&mut new, 50);
        assert!((db(&mut new, 800) - stands).abs() < 1e-3);
        // What is over goes along as well.
        let mut third = reopen(&mut new);
        start(&mut third, "1");
        about(db(&mut third, 100), stands);
        stands_still(&mut third);
        no_trouble(&mut third);
    }
}

#[test]
fn effects_are_moved_without_a_cue_and_reset_with_the_bus() {
    let mut rig = playing(0.0, vec![]);
    let effect = EffectRef::first(EffectType::Eq);
    let moved = |to, fade| Control::BusEffect { bus: "foyer".into(), effect, to, fade };
    let gain = |to, relative| EffectTo::Value { value: GAIN, to, relative };
    control(&mut rig, moved(gain(-4.0, false), 0.0));
    control(&mut rig, moved(gain(-2.0, true), 0.0));
    about(db(&mut rig, 200), -6.0);
    assert_eq!(value(&rig), Some(-6.0));
    control(&mut rig, moved(EffectTo::On(None), 0.0));
    about(db(&mut rig, 200), 0.0);
    control(&mut rig, moved(EffectTo::On(Some(true)), 0.0));
    about(db(&mut rig, 200), -6.0);
    reset(&mut rig, Some("foyer"));
    about(db(&mut rig, 200), 0.0);
    assert!(!state(&rig).differs);
    no_trouble(&mut rig);
}
