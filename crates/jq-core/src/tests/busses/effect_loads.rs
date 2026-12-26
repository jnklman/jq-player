//! Loads and starts at a time in the middle of effect cues, on cues and on busses: by the samples that come out.

use super::effect_cues::{GAIN, about, db, effect_cue, off, set_chain, shelf, stands_still};
use super::fades::{fading, idle, left, no_trouble, paused, start, with_cue};
use super::sends::all;
use super::*;

/// What the cues move: the shelf of cue 5 (and what else plays), or that of the foyer.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Of {
    Cues,
    Bus,
}

const BOTH: [Of; 2] = [Of::Cues, Of::Bus];

impl Of {
    fn cue(self, number: &str, state: Effect, secs: f64) -> Cue {
        let targets = match self {
            Self::Cues => all(),
            Self::Bus => Targets::BusEffects { bus_effects: "foyer".into() },
        };
        effect_cue(number, targets, vec![state], secs)
    }

    fn to(self, number: &str, db: f64, secs: f64) -> Cue {
        self.cue(number, shelf(db), secs)
    }

    /// Switches the shelf off.
    fn out(self, number: &str, secs: f64) -> Cue {
        self.cue(number, off(shelf(0.0)), secs)
    }

    /// Cue 5 plays on both busses; `cues` follow 1 s after it started. Cue 1 stands before it.
    fn list(self, gain_db: f64, cues: Vec<Cue>) -> Rig {
        let first = on_busses("5", &[send("main", 0.0), send("foyer", 0.0)]);
        let first = with_follow(first, FollowWhen::After { secs: 1.0 });
        let mut rig = idle(std::iter::once(first).chain(cues).collect());
        edit_show(&mut rig, |show| show.cues.iter_mut().for_each(|cue| cue.others = None));
        match self {
            Self::Cues => set_chain(&mut rig, "5", vec![shelf(gain_db)]),
            Self::Bus => edit_show(&mut rig, |show| show.busses[1].effects = vec![shelf(gain_db)].into()),
        }
        rig
    }
}

#[test]
fn a_start_in_a_move_goes_on_with_it() {
    for of in BOTH {
        for (secs, gain) in [(0.5, 0.0), (1.4, -4.0), (2.5, -10.0)] {
            let mut rig = of.list(0.0, vec![of.to("6", -10.0, 1.0)]);
            load_at(&mut rig, "5", secs, true);
            // From the first samples on: nothing blends there. (`load_at` ran 20 ms.)
            about(db(&mut rig, 10), if secs == 1.4 { -4.3 } else { gain });
            if secs == 1.4 {
                assert_eq!(fading(&rig), left("6", 0.57), "{of:?}");
                about(db(&mut rig, 270), -7.0);
            }
            rig.run(2000);
            about(db(&mut rig, 10), -10.0);
            assert_eq!(fading(&rig), []);
            stands_still(&mut rig);
            no_trouble(&mut rig);
        }
    }
}

#[test]
fn a_load_in_a_move_goes_on_with_it_once_it_plays() {
    for of in BOTH {
        for (secs, gain) in [(0.5, 0.0), (1.4, -4.0), (2.5, -10.0)] {
            let mut rig = of.list(0.0, vec![of.to("6", -10.0, 1.0)]);
            load_at(&mut rig, "5", secs, false);
            rig.run(500);
            if secs == 1.4 {
                assert_eq!(fading(&rig), paused("6", 0.6));
            }
            if of == Of::Bus {
                assert!(!rig.runner.state(rig.now()).busses[1].effects[0].differs, "not before it plays");
            }
            rig.act(Action::Go);
            about(db(&mut rig, 50), if secs == 1.4 { -4.5 } else { gain });
            if secs == 1.4 {
                about(db(&mut rig, 250), -7.0);
                // The cue has the value.
                with_cue(&mut rig, "6", Action::PauseCue);
                let stands = db(&mut rig, 50);
                about(db(&mut rig, 300), stands);
                with_cue(&mut rig, "6", Action::ResumeCue);
            }
            rig.run(2000);
            about(db(&mut rig, 10), -10.0);
            assert_eq!(fading(&rig), [], "{of:?} loaded at {secs}");
            stands_still(&mut rig);
            no_trouble(&mut rig);
        }
    }
}

#[test]
fn an_effect_blended_out_on_the_way_goes_on_so() {
    let wet = f64::from(db_to_gain(-12.0));
    let blend = |share: f64| 20.0 * (1.0 - share * (1.0 - wet)).log10();
    for of in BOTH {
        for begin in [true, false] {
            let mut rig = of.list(-12.0, vec![of.out("6", 1.0)]);
            load_at(&mut rig, "5", 1.4, begin);
            if !begin {
                rig.act(Action::Go);
                rig.run(20);
            }
            about(db(&mut rig, 80), blend(0.5));
            about(db(&mut rig, 600), 0.0);
            stands_still(&mut rig);
        }
    }
}

/// What the cues on the way do to a move: a pause holds it, a stop ends it there, a newer cue takes it over.
#[test]
fn cues_on_the_way_pause_stop_and_take_over() {
    for of in BOTH {
        let play = |act: fn(Targets) -> CueKind, begin: bool| {
            let fade = with_follow(of.to("6", -10.0, 1.0), FollowWhen::After { secs: 0.3 });
            let act = Cue { number: "7".into(), ..Cue::new(act(Targets::Cues(vec![fade.id]))) };
            let mut rig = of.list(0.0, vec![fade, act]);
            load_at(&mut rig, "5", 1.6, begin);
            rig
        };
        for begin in [true, false] {
            let stop = |targets| CueKind::StartStop(StartStopCue::new(targets, StartStopAction::Stop));
            let mut rig = play(stop, begin);
            assert_eq!(fading(&rig), []);
            if !begin {
                rig.act(Action::Go);
            }
            about(db(&mut rig, 50), -3.0);
            about(db(&mut rig, 1000), -3.0);
            stands_still(&mut rig);

            let pause = |targets| CueKind::Pause(PauseCue { targets, action: PauseAction::Pause });
            let mut rig = play(pause, begin);
            assert_eq!(fading(&rig), paused("6", 0.7));
            if begin {
                about(db(&mut rig, 500), -3.0);
                stands_still(&mut rig);
                with_cue(&mut rig, "6", Action::ResumeCue);
            } else {
                rig.act(Action::Go);
            }
            about(db(&mut rig, 200), -5.0);
            assert_eq!(fading(&rig), left("6", 0.5), "{of:?}");
            no_trouble(&mut rig);
        }

        let first = with_follow(of.to("6", -10.0, 1.0), FollowWhen::After { secs: 0.3 });
        let mut rig = of.list(0.0, vec![first, of.to("7", 0.0, 0.6)]);
        load_at(&mut rig, "5", 1.6, true);
        assert_eq!(fading(&rig), left("7", 0.28));
        about(db(&mut rig, 80), -1.0);
        rig.run(250);
        about(db(&mut rig, 50), 0.0);
        stands_still(&mut rig);
    }
}

/// The move of a load is stopped before it plays: the value stays where that had it by then.
#[test]
fn a_move_stopped_while_loaded_stays_where_it_was_loaded() {
    for of in BOTH {
        let mut rig = of.list(0.0, vec![of.to("6", -10.0, 1.0)]);
        load_at(&mut rig, "5", 1.4, false);
        with_cue(&mut rig, "6", Action::StopCue);
        rig.run(100);
        with_cue(&mut rig, "5", Action::ResumeCue);
        about(db(&mut rig, 100), -4.0);
        about(db(&mut rig, 1000), -4.0);
        stands_still(&mut rig);
    }
}

/// Its cue goes on, the move stays paused.
#[test]
fn a_move_of_a_load_stands_until_its_cue_goes_on() {
    for of in BOTH {
        let mut rig = of.list(0.0, vec![of.to("6", -10.0, 1.0)]);
        load_at(&mut rig, "5", 1.4, false);
        with_cue(&mut rig, "5", Action::ResumeCue);
        about(db(&mut rig, 500), -4.0);
        stands_still(&mut rig);
        assert_eq!(fading(&rig), paused("6", 0.6), "{of:?}");
        with_cue(&mut rig, "6", Action::ResumeCue);
        about(db(&mut rig, 300), -7.0);
        assert_eq!(fading(&rig), left("6", 0.3));
    }
}

#[test]
fn an_abandoned_load_leaves_no_trace_on_the_bus() {
    let drops: [fn(&mut Rig); 4] = [
        |rig| rig.act(Action::StopAll),
        |rig| {
            with_cue(rig, "5", Action::StopCue);
            with_cue(rig, "6", Action::StopCue);
        },
        |rig| load_at(rig, "1", 1.0, false),
        |rig| rig.act(Action::ResetShow),
    ];
    for (i, abandon) in drops.into_iter().enumerate() {
        for secs in [1.4, 2.5] {
            let mut rig = Of::Bus.list(0.0, vec![Of::Bus.to("6", -10.0, 1.0)]);
            load_at(&mut rig, "5", secs, false);
            abandon(&mut rig);
            rig.run(200);
            assert_eq!(fading(&rig), [], "{i}");
            with_cue(&mut rig, "1", Action::StopCue);
            start(&mut rig, "1");
            about(db(&mut rig, 100), 0.0);
            assert!(!rig.runner.state(rig.now()).busses[1].effects[0].differs, "{i} at {secs}");
        }
    }
}

/// What sounds on the bus gets there smoothly, from where it is when the load plays.
#[test]
fn a_load_moves_a_bus_that_sounds_without_a_click() {
    for secs in [1.4, 2.5] {
        let mut rig = Of::Bus.list(0.0, vec![Of::Bus.to("6", -10.0, 1.0)]);
        start(&mut rig, "1");
        rig.run(100);
        load_at(&mut rig, "5", secs, false);
        with_cue(&mut rig, "6", Action::ResumeCue);
        with_cue(&mut rig, "5", Action::ResumeCue);
        let steps: Vec<f32> = rig.render(100).chunks(4).map(|frame| frame[2]).collect();
        assert!(steps.windows(2).all(|s| (s[1] - s[0]).abs() < 0.12), "{steps:?}");
        rig.run(1000);
        // Two cues play there.
        about(db(&mut rig, 10), -10.0 + 6.02);
        stands_still(&mut rig);
    }
}

#[test]
fn a_playlist_carries_a_value_over_on_the_way() {
    for begin in [true, false] {
        for (secs, gain) in [(0.9, -4.0), (1.3, -10.0), (3.0, -10.0)] {
            let mut items = playlist("5", &["len1000.wav", "len1000.wav", "len60000.wav"], 0.1, false);
            *items.kind.busses_mut().unwrap() = vec![send("foyer", 0.0)];
            *items.kind.effects_mut().unwrap() = vec![shelf(0.0)].into();
            let items = with_follow(items, FollowWhen::After { secs: 0.5 });
            let mut rig = idle(vec![items, Of::Cues.to("6", -10.0, 1.0)]);
            know_lengths(&mut rig, &["len1000.wav", "len60000.wav"]);
            load_at(&mut rig, "5", secs, begin);
            if !begin {
                rig.act(Action::Go);
                rig.run(20);
            }
            about(db(&mut rig, 30), gain - if secs == 0.9 { 0.5 } else { 0.0 });
            rig.run(270);
            about(db(&mut rig, 50), -10.0);
        }
    }
}

/// Whole passes of a repeating list are jumped over with a value that was moved in the first.
#[test]
fn a_jump_over_a_playlists_passes_keeps_the_value() {
    let mut items = playlist("5", &["len1000.wav"], 0.0, true);
    *items.kind.busses_mut().unwrap() = vec![send("foyer", 0.0)];
    *items.kind.effects_mut().unwrap() = vec![shelf(0.0)].into();
    let items = with_follow(items, FollowWhen::After { secs: 0.5 });
    let mut rig = idle(vec![items, Of::Cues.to("6", -10.0, 0.2)]);
    know_lengths(&mut rig, &["len1000.wav"]);
    load_at(&mut rig, "5", 5000.3, false);
    rig.act(Action::Go);
    about(db(&mut rig, 100), -10.0);
    no_trouble(&mut rig);
}

/// The cues on the way do to the effects of a cue that ran already what they would have done by now.
#[test]
fn a_start_acts_on_the_effects_of_the_cues_that_run_already() {
    let running = |secs: f64| {
        let mut rig = Of::Cues.list(0.0, vec![Of::Cues.to("6", -10.0, 1.0)]);
        // Cue 5 plays on the main bus alone, so the foyer is cue 1's.
        edit_show(&mut rig, |show| show.cues[1].kind.busses_mut().unwrap().truncate(1));
        set_chain(&mut rig, "5", vec![]);
        set_chain(&mut rig, "1", vec![shelf(0.0)]);
        let first = Targets::Cues(vec![id_of(&rig, "1")]);
        edit_show(&mut rig, |show| show.cues[2].kind.set_targets(first));
        start(&mut rig, "1");
        rig.run(100);
        load_at(&mut rig, "5", secs, true);
        rig
    };
    let mut rig = running(2.5);
    about(db(&mut rig, 80), -10.0);
    stands_still(&mut rig);
    let mut rig = running(1.6);
    about(db(&mut rig, 180), -5.0);
    assert_eq!(fading(&rig), left("6", 0.2));
    with_cue(&mut rig, "6", Action::PauseCue);
    let stands = db(&mut rig, 50);
    about(db(&mut rig, 300), stands);
    with_cue(&mut rig, "6", Action::ResumeCue);
    rig.run(250);
    about(db(&mut rig, 50), -10.0);
    no_trouble(&mut rig);
}

#[test]
fn an_edit_while_loaded_takes_the_value_of_a_cue_back() {
    for of in BOTH {
        let mut rig = of.list(0.0, vec![of.to("6", -10.0, 1.0)]);
        load_at(&mut rig, "5", 1.4, false);
        match of {
            Of::Cues => set_chain(&mut rig, "5", vec![shelf(-7.0)]),
            Of::Bus => edit_show(&mut rig, |show| {
                show.busses[1].effects[0].kind.set_value(GAIN, -7.0);
            }),
        }
        rig.run(50);
        rig.act(Action::Go);
        rig.run(1000);
        // (That of the bus is done only now, over what is saved by then.)
        about(db(&mut rig, 100), if of == Of::Cues { -7.0 } else { -10.0 });
    }
}
