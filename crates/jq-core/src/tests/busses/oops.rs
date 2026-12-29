//! Values that a GO has moved go back with an oops: by the samples that come out.

use super::effect_cues::{about, db, effect_cue, shelf, through, to as shelf_to};
use super::fades::{fade_cue, fading, gain_on, near, no_trouble, start, with, with_cue};
use super::live::states;
use super::sends::{gains, out as send_out};
use super::*;

/// [`with`], an oops taking half a second.
fn rig_of(cues: Vec<Cue>) -> Rig {
    let mut rig = with(cues);
    take_half_a_second(&mut rig);
    rig
}

fn take_half_a_second(rig: &mut Rig) {
    rig.runner.set_settings(LocalSettings { panic_fade: 0.5, ..rig.runner.settings().clone() });
}

/// Taken back during the fade and long after it, a second oops snapping or none.
fn each_way(mut test: impl FnMut(u64, bool)) {
    for after in [400, 1500] {
        for snaps in [false, true] {
            test(after, snaps);
        }
    }
}

/// An oops, 100 ms of its fade and a second one if it `snaps`, or else the rest of it.
fn take_back(
    rig: &mut Rig,
    number: &str,
    snaps: bool,
    mut heard: impl FnMut(&mut Rig, u64) -> f32,
    was: f32,
) {
    let stood = heard(rig, 10);
    rig.act(Action::Oops);
    assert_eq!((rig.playhead().as_deref(), fading(rig)), (Some(number), vec![]));
    let on_way = heard(rig, 100);
    assert!((on_way - was).abs() > 0.01 && (on_way - stood).abs() > 0.001, "{stood}, {on_way}, {was}");
    if snaps {
        rig.act(Action::Oops);
        near(heard(rig, 80), was);
    } else {
        near(heard(rig, 480), was);
    }
    near(heard(rig, 1500), was);
    assert_eq!(rig.active(), ["1"]);
    no_trouble(rig);
}

#[test]
fn the_fader_of_a_bus_goes_back() {
    each_way(|after, snaps| {
        let next = with_follow(fade_cue("2", "foyer", SILENCE_DB, 1.0), FollowWhen::End);
        let mut rig = rig_of(vec![next, fade_cue("3", "main", -20.0, 0.0)]);
        go_on(&mut rig, "2");
        rig.run(after);
        take_back(&mut rig, "2", snaps, |rig, ms| gain_on(rig, 2, ms), 1.0);
        assert_eq!(gain_on(&mut rig, 0, 10), 1.0, "and what followed it");
        assert_eq!(states(&rig), [(0.0, false, false); 2]);
    });
}

#[test]
fn a_live_level_from_before_is_what_a_bus_goes_back_to() {
    let mut rig = rig_of(vec![fade_cue("2", "foyer", -6.0, 0.0), fade_cue("3", "foyer", -20.0, 0.0)]);
    go_on(&mut rig, "2");
    rig.run(50);
    go_on(&mut rig, "3");
    rig.run(50);
    take_back(&mut rig, "3", false, |rig, ms| gain_on(rig, 2, ms), db_to_gain(-6.0));
}

#[test]
fn a_send_goes_back() {
    each_way(|after, snaps| {
        let mut rig = rig_of(vec![send_out("2", 1.0)]);
        go_on(&mut rig, "2");
        rig.run(after);
        take_back(&mut rig, "2", snaps, |rig, ms| gains(rig, ms)[1], 1.0);
        super::sends::stands_still(&mut rig);
    });
}

#[test]
fn an_effect_goes_back() {
    each_way(|after, snaps| {
        let mut rig = through(vec![shelf(-2.0)], vec![shelf_to("2", -14.0, 1.0)]);
        take_half_a_second(&mut rig);
        go_on(&mut rig, "2");
        rig.run(after);
        let was = db_to_gain(-2.0);
        take_back(&mut rig, "2", snaps, |rig, ms| db_to_gain(db(rig, ms) as f32), was);
        super::effect_cues::stands_still(&mut rig);
        assert_eq!(active_state(&rig, "1").unwrap().effects, [], "as saved");
    });
}

#[test]
fn an_effect_a_cue_has_added_goes_again() {
    each_way(|after, snaps| {
        let mut rig = through(vec![], vec![shelf_to("2", -14.0, 1.0)]);
        take_half_a_second(&mut rig);
        go_on(&mut rig, "2");
        rig.run(after);
        take_back(&mut rig, "2", snaps, |rig, ms| db_to_gain(db(rig, ms) as f32), 1.0);
        assert_eq!(active_state(&rig, "1").unwrap().effects, []);
    });
}

#[test]
fn an_effect_of_a_bus_goes_back() {
    each_way(|after, snaps| {
        let foyer = Targets::BusEffects { bus_effects: "foyer".into() };
        let mut rig = rig_of(vec![effect_cue("2", foyer, vec![shelf(-14.0)], 1.0)]);
        edit_show(&mut rig, |show| show.busses[1].effects = vec![shelf(0.0)].into());
        rig.run(100);
        go_on(&mut rig, "2");
        rig.run(after);
        take_back(&mut rig, "2", snaps, |rig, ms| gain_on(rig, 2, ms), 1.0);
        about(db(&mut rig, 10), 0.0);
        assert!(!rig.runner.state(rig.now()).busses[1].effects[0].differs);
    });
}

/// What the operator does to a value after the oops stands.
#[test]
fn a_fader_moved_after_the_oops_stays() {
    let mut rig = rig_of(vec![fade_cue("2", "foyer", -20.0, 0.0)]);
    go_on(&mut rig, "2");
    rig.run(50);
    rig.act(Action::Oops);
    rig.run(1000);
    super::live::to(&mut rig, "foyer", -6.0);
    rig.run(50);
    rig.act(Action::Oops);
    near(gain_on(&mut rig, 2, 1000), db_to_gain(-6.0));
}

/// Only the GO is taken back, not a cue started by hand since.
#[test]
fn a_cue_started_by_hand_is_no_go() {
    let mut rig = rig_of(vec![fade_cue("2", "foyer", -20.0, 0.0), fade_cue("3", "main", -20.0, 0.0)]);
    go_on(&mut rig, "2");
    rig.run(50);
    start(&mut rig, "3");
    rig.run(50);
    rig.act(Action::Oops);
    near(gain_on(&mut rig, 2, 1000), 1.0);
    near(gain_on(&mut rig, 0, 10), db_to_gain(-20.0));
}

/// A paused target has its value back at once, unheard.
#[test]
fn a_paused_cue_gets_its_sends_back() {
    let mut rig = rig_of(vec![send_out("2", 0.0)]);
    go_on(&mut rig, "2");
    rig.run(50);
    with_cue(&mut rig, "1", Action::PauseCue);
    rig.run(50);
    rig.act(Action::Oops);
    rig.run(1000);
    with_cue(&mut rig, "1", Action::ResumeCue);
    near(gains(&mut rig, 200)[1], 1.0);
}
