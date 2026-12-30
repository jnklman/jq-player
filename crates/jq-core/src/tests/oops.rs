//! Taking back the last GO, by what kind of cue it was. (Values by their samples: `busses/oops.rs`.)

use super::*;

/// An oops takes 0.2 s.
fn rig_of(cues: Vec<Cue>) -> Rig {
    let mut rig = Rig::new(cues);
    rig.runner.set_settings(LocalSettings { panic_fade: 0.2, ..rig.runner.settings().clone() });
    rig
}

/// Cue 1 has played for `ms`, then the GO on cue 2 came.
fn after(cues: Vec<Cue>, ms: u64) -> Rig {
    let mut rig = rig_of(cues);
    go_on(&mut rig, "1");
    rig.run(ms);
    go_on(&mut rig, "2");
    rig
}

fn long(number: &str) -> Cue {
    sound(number, "len20000.wav")
}

fn on(cue: &Cue) -> Targets {
    Targets::Cues(vec![cue.id])
}

fn late(rig: &mut Rig) -> Vec<String> {
    let notices = rig.runner.take_notices().into_iter();
    let late = notices.filter_map(|notice| match notice {
        Notice::TooLateToTakeBack { cue } => Some(cue.number),
        _ => None,
    });
    late.collect()
}

/// An oops takes back the GO on cue `number`.
#[track_caller]
fn oops(rig: &mut Rig, number: &str) {
    rig.act(Action::Oops);
    assert_eq!(late(rig), [""; 0]);
    assert_eq!(rig.playhead().as_deref(), Some(number));
}

/// An oops says that it is too late for cue `number`, and does nothing.
#[track_caller]
fn too_late(rig: &mut Rig, number: &str) {
    let before = (rig.playhead(), rig.active());
    rig.act(Action::Oops);
    assert_eq!(late(rig), [number]);
    assert_eq!((rig.playhead(), rig.active()), before);
}

#[track_caller]
fn near(got: f64, want: f64, by: f64) {
    assert!((got - want).abs() <= by, "{got}, not {want}");
}

#[test]
fn a_level_goes_back_and_snaps_when_asked_again() {
    for done in [false, true] {
        for snaps in [false, true] {
            let one = long("1");
            let mut fades = fade("2", on(&one), VolumeAction::FadeTo, Some(0.5));
            let CueKind::Volume(volume) = &mut fades.kind else { panic!() };
            volume.volume_db = Some(-20.0);
            let mut rig = after(vec![one, fades, long("3")], 100);
            rig.run(if done { 1000 } else { 250 });
            let low = frame(&mut rig)[0];
            oops(&mut rig, "2");
            rig.run(50);
            let on_way = frame(&mut rig)[0];
            assert!(low < on_way && on_way < 0.49, "{low}, {on_way}");
            if snaps {
                oops(&mut rig, "2");
                rig.run(20);
            } else {
                rig.run(200);
            }
            near(frame(&mut rig)[0].into(), 0.5, 1e-3);
            near(level_db(&rig).into(), 0.0, 1e-3);
            rig.act(Action::Oops);
            assert_eq!((late(&mut rig).len(), rig.playhead().as_deref()), (0, Some("2")), "done already");
        }
    }
}

#[test]
fn pan_and_rate_go_back() {
    let one = long("1");
    let pans = with_follow(pan_cue("2", on(&one), -1.0, 0.3), FollowWhen::Start);
    let rates = rate_cue("3", on(&one), Some(200.0), None, 0.3);
    for ms in [150, 1000] {
        let mut rig = after(vec![one.clone(), pans.clone(), rates.clone()], 100);
        rig.run(ms);
        let state = active_state(&rig, "1").unwrap();
        assert!(state.pan < -0.2 && state.rate > 110.0, "{state:?}");
        oops(&mut rig, "2");
        rig.run(300);
        let state = active_state(&rig, "1").unwrap();
        near(state.pan.into(), 0.0, 1e-3);
        near(state.rate.into(), 100.0, 0.1);
        let [left, right] = frame(&mut rig);
        near(left.into(), right.into(), 1e-3);
    }
}

#[test]
fn a_reset_is_taken_back() {
    let one = long("1");
    let reset = control("2", CueKind::Reset(ResetCue { targets: on(&one), duration: 0.1 }));
    let mut rig = rig_of(vec![one, reset]);
    go_on(&mut rig, "1");
    let cue = id_of(&rig, "1");
    let now = rig.now();
    rig.runner.control(Control::Volume { cue, db: -12.0, fade: 0.0, relative: false }, now);
    rig.run(100);
    go_on(&mut rig, "2");
    rig.run(300);
    near(level_db(&rig).into(), 0.0, 1e-3);
    oops(&mut rig, "2");
    rig.run(300);
    near(level_db(&rig).into(), -12.0, 0.01);
}

#[test]
fn a_fade_out_goes_up_again_with_what_followed() {
    let one = with_follow(sound("1", "len3000.wav"), FollowWhen::End);
    let mut rig = rig_of(vec![one.clone(), long("5"), fade("2", on(&one), VolumeAction::FadeOut, Some(1.0))]);
    go_on(&mut rig, "1");
    rig.run(200);
    go_on(&mut rig, "2");
    rig.run(500);
    oops(&mut rig, "2");
    rig.run(300);
    near(frame(&mut rig)[0].into(), 0.5, 1e-3);
    rig.run(1000);
    assert_eq!(rig.active(), ["1"]);
    rig.run(1100);
    assert_eq!(rig.active(), ["5"], "its follow comes as well");
}

#[test]
fn what_an_exclusive_cue_fades_out_comes_back() {
    let two = with_others(long("2"), effect(OthersAction::FadeOut, 1.0));
    let mut rig = after(vec![long("1"), two], 100);
    rig.run(500);
    oops(&mut rig, "2");
    rig.run(1500);
    assert_eq!(rig.active(), ["1"]);
    near(frame(&mut rig)[0].into(), 0.5, 1e-3);
}

#[test]
fn pauses_are_turned_round() {
    let one = long("1");
    let pause = pause_cue("2", on(&one), PauseAction::Pause);
    let resume = pause_cue("3", on(&one), PauseAction::Resume);
    let mut rig = after(vec![one, pause, resume], 100);
    rig.run(200);
    assert_eq!(paused(&rig), [true]);
    oops(&mut rig, "2");
    rig.run(200);
    assert_eq!(paused(&rig), [false]);
    near(frame(&mut rig)[0].into(), 0.5, 1e-3);
    go_on(&mut rig, "2");
    rig.run(100);
    go_on(&mut rig, "3");
    rig.run(100);
    assert_eq!(paused(&rig), [false]);
    oops(&mut rig, "3");
    rig.run(100);
    assert_eq!(paused(&rig), [true]);
}

#[test]
fn a_jump_goes_back_to_where_it_came_from() {
    let one = long("1");
    let jump = position_cue("2", one.id, PositionTo::Absolute { secs: 15.0 });
    let mut rig = after(vec![one, jump], 1000);
    rig.run(500);
    near(elapsed(&rig, "1"), 15.5, 0.05);
    oops(&mut rig, "2");
    rig.run(200);
    near(elapsed(&rig, "1"), 1.2, 0.05);
}

/// Cue 1 loops from 0.5 to 1.5 s of 3 s.
fn vamping() -> Cue {
    vamped("1", "len3000.wav", &[(0.5, 1.5)], &[])
}

#[test]
fn a_loop_holds_again_while_playback_is_in_it() {
    let one = vamping();
    let exit = exit_loop("2", one.id, ExitMode::LoopEnd);
    let mut rig = after(vec![one.clone(), exit.clone()], 1000);
    rig.run(200);
    oops(&mut rig, "2");
    rig.run(5000);
    assert_eq!(rig.active(), ["1"], "it loops on");
    near(frame(&mut rig)[0].into(), 0.5, 1e-3);
    // Left for good the next time.
    go_on(&mut rig, "2");
    rig.run(3000);
    assert_eq!(rig.active(), [""; 0]);

    let mut rig = after(vec![one, exit, long("3")], 1000);
    rig.run(900);
    too_late(&mut rig, "2");
    rig.run(1500);
    assert_eq!(rig.active(), [""; 0]);
}

#[test]
fn a_follow_on_a_loop_exit_goes_with_it() {
    let one = with_follow(vamping(), FollowWhen::LoopExit { of: None });
    let mut rig = rig_of(vec![one.clone(), long("5"), exit_loop("2", one.id, ExitMode::LoopEnd)]);
    go_on(&mut rig, "1");
    rig.run(1000);
    go_on(&mut rig, "2");
    rig.run(200);
    oops(&mut rig, "2");
    rig.run(3000);
    assert_eq!(rig.active(), ["1"]);
}

#[test]
fn a_stopwatch_goes_on_as_if_nothing_had_been_done() {
    let act = |number, action| {
        control(number, CueKind::Stopwatch(StopwatchCue { stopwatch: Some("w".into()), action }))
    };
    let mut rig = rig_of(vec![act("1", StopwatchAction::Start), act("2", StopwatchAction::Reset)]);
    let mut show = rig.runner.show().clone();
    show.stopwatches.push(Stopwatch { id: "w".into(), name: "w".into(), countdown: None });
    rig.runner.set_show(show);
    let watch = |rig: &Rig| rig.runner.state(rig.now()).stopwatches[0].clone();
    go_on(&mut rig, "1");
    rig.run(2000);
    go_on(&mut rig, "2");
    rig.run(1000);
    assert!(!watch(&rig).running);
    oops(&mut rig, "2");
    let watch = watch(&rig);
    assert_eq!((watch.running, watch.elapsed), (true, 3));
}

#[test]
fn what_was_sent_is_sent() {
    let messages = vec![MidiMessage::NoteOff { channel: 0, note: 1 }];
    let midi = control("2", CueKind::Midi(MidiCue { messages }));
    let go = |midi: Cue, has_output: bool| {
        let mut rig = rig_of(vec![long("1"), midi, long("3")]);
        if has_output {
            rig.runner.set_midi_out(Some(Box::new(super::devices::MidiRecorder::default())));
        }
        go_on(&mut rig, "1");
        rig.run(100);
        go_on(&mut rig, "2");
        rig.run(50);
        rig
    };
    too_late(&mut go(midi.clone(), true), "2");
    // Nothing was sent: there is only the playhead to put back.
    oops(&mut go(midi.clone(), false), "2");
    // With more in its chain, that is taken back.
    let mut rig = go(with_follow(midi, FollowWhen::Start), true);
    assert_eq!(rig.active(), ["1", "3"]);
    oops(&mut rig, "2");
    rig.run(300);
    assert_eq!(rig.active(), ["1"]);
}

#[test]
fn a_sound_that_is_over_is_too_late() {
    let mut rig = rig_of(vec![sound("1", "len100.wav"), long("2")]);
    go_on(&mut rig, "1");
    rig.run(300);
    too_late(&mut rig, "1");
    // The GO before is not reached for.
    rig.act(Action::Go);
    rig.run(50);
    oops(&mut rig, "2");
}

#[test]
fn a_go_that_did_nothing_and_a_wait_only_move_the_playhead() {
    let one = long("1");
    let nothing = pause_cue("2", on(&one), PauseAction::Pause);
    let mut rig = rig_of(vec![one, nothing, wait("3", 0.5), long("4")]);
    go_on(&mut rig, "2");
    rig.run(50);
    oops(&mut rig, "2");
    go_on(&mut rig, "3");
    rig.run(100);
    oops(&mut rig, "3");
    rig.run(1000);
    assert_eq!(rig.active(), [""; 0]);
}

/// A cue that repeats: the GO that paused it is taken back, not the one that started it.
#[test]
fn each_go_on_a_repeating_cue_is_one_of_its_own() {
    let mut rig = rig_of(vec![with_repeat(long("1"), Repeat::Forever, SecondTrigger::Pause)]);
    rig.act(Action::Go);
    rig.run(100);
    let passes = repeat_state(&rig);
    rig.act(Action::Go);
    rig.run(100);
    assert_eq!(paused(&rig), [true]);
    oops(&mut rig, "1");
    rig.run(500);
    assert_eq!((paused(&rig), repeat_state(&rig)), (vec![false], passes));
}

/// What STOP ALL, FADE ALL or a panic ended does not come back with an oops.
#[test]
fn an_oops_brings_nothing_back_that_was_stopped_since() {
    for stop in [Action::StopAll, Action::FadeAll, Action::Panic] {
        let one = with_follow(long("1"), FollowWhen::After { secs: 2.0 });
        let out = fade("2", on(&one), VolumeAction::FadeOut, Some(1.0));
        let mut rig = rig_of(vec![one, long("5"), out]);
        go_on(&mut rig, "1");
        rig.run(100);
        go_on(&mut rig, "2");
        rig.run(200);
        rig.act(stop);
        rig.run(50);
        rig.act(Action::Oops);
        rig.run(4000);
        assert_eq!(rig.active(), [""; 0], "{stop:?}");
    }
}

#[test]
fn a_start_is_taken_back() {
    let one = long("1");
    let mut rig = rig_of(vec![start_cue("2", on(&one), None), one]);
    go_on(&mut rig, "2");
    rig.run(50);
    assert_eq!(rig.active(), ["1"]);
    oops(&mut rig, "2");
    rig.run(300);
    assert_eq!(rig.active(), [""; 0]);
}

/// What its triggers have started goes with the GO of the music.
#[test]
fn what_triggers_have_started_goes_with_their_cue() {
    let hit = long("2");
    let music = with_sound(long("1"), |sound| sound.marks = vec![triggers::starts(0.3, &hit)]);
    // Also before it is heard.
    for ms in [290, 500] {
        let mut rig = rig_of(vec![music.clone(), hit.clone()]);
        rig.wait_armed(hit.id);
        rig.act(Action::Go);
        rig.run(ms);
        assert_eq!(rig.active(), ["1", "2"]);
        oops(&mut rig, "1");
        rig.run(300);
        assert_eq!(rig.active(), [""; 0]);
    }
}

/// Stopped at any moment around a trigger and brought back, a cue does each of them once.
#[test]
fn a_cue_that_plays_on_does_none_of_its_triggers_twice() {
    for fades in [None, Some(0.1)] {
        for ms in (850..=1050).step_by(10) {
            let sent = triggers::midi("2");
            let marks = [0.5, 1.0, 1.5].map(|at| triggers::starts(at, &sent)).to_vec();
            let music = with_sound(long("1"), |sound| sound.marks = marks);
            let stop = match fades {
                None => stop_cue("3", on(&music)),
                fades => fade("3", on(&music), VolumeAction::FadeOut, fades),
            };
            let mut rig = rig_of(vec![music, sent, stop]);
            let recorder = devices::MidiRecorder::default();
            rig.runner.set_midi_out(Some(Box::new(recorder.clone())));
            go_on(&mut rig, "1");
            rig.run(ms);
            go_on(&mut rig, "3");
            rig.run(500);
            assert_eq!(rig.active(), [""; 0]);
            let before = recorder.count();
            oops(&mut rig, "3");
            rig.run(1500);
            assert_eq!(rig.active(), ["1"]);
            // (What it passes on its way out starts nothing.)
            let passed = fades.is_some() && (910..1000).contains(&ms);
            let all = recorder.count();
            assert_eq!((before.max(1), all), (before, if passed { 2 } else { 3 }), "{fades:?} at {ms}");
        }
    }
}

/// Tells by its sample where in each second of the file it is.
fn place(rig: &mut Rig) -> f64 {
    f64::from(frame(rig)[0]) * 2.0
}

#[test]
fn a_stopped_cue_plays_on_where_it_stopped() {
    for snaps in [false, true] {
        let one = sound("1", "place20.wav");
        let mut rig = after(vec![one.clone(), stop_cue("2", on(&one)), long("3")], 3300);
        rig.run(1000);
        assert_eq!(rig.active(), [""; 0]);
        oops(&mut rig, "2");
        assert_eq!(rig.active(), ["1"]);
        near(elapsed(&rig, "1"), 3.3, 0.02);
        rig.run(50);
        assert!(place(&mut rig) < 0.3, "comes up from silence");
        if snaps {
            oops(&mut rig, "2");
            rig.run(50);
            near(place(&mut rig), 0.4, 0.02);
        }
        rig.run(200);
        near(elapsed(&rig, "1"), if snaps { 3.6 } else { 3.55 }, 0.03);
        near(place(&mut rig), if snaps { 0.6 } else { 0.55 }, 0.03);
        assert_eq!(rig.active(), ["1"], "once");
        rig.act(Action::Oops);
        assert_eq!((late(&mut rig).len(), rig.active().len()), (0, 1), "done already");
    }
}

#[test]
fn a_cue_faded_out_plays_on_where_it_fell_silent() {
    let one = with_follow(sound("1", "place20.wav"), FollowWhen::AfterEnd { secs: 0.0 });
    let out = fade("2", on(&one), VolumeAction::FadeOut, Some(0.5));
    let mut rig = rig_of(vec![one, long("5"), out]);
    go_on(&mut rig, "1");
    rig.run(1000);
    go_on(&mut rig, "2");
    rig.run(3000);
    assert_eq!(rig.active(), [""; 0]);
    oops(&mut rig, "2");
    rig.run(300);
    near(elapsed(&rig, "1"), 1.8, 0.05);
    near(place(&mut rig), 0.8, 0.05);
    rig.run(18_400);
    assert_eq!(rig.active(), ["5"], "with what follows it");
}

#[test]
fn a_stopped_cue_has_the_state_it_had() {
    let one = with_speed(long("1"), 100.0, false, 0.0);
    let mut rig = rig_of(vec![one.clone(), stop_cue("2", on(&one))]);
    go_on(&mut rig, "1");
    let cue = id_of(&rig, "1");
    let now = rig.now();
    for control in [
        Control::Volume { cue, db: -12.0, fade: 0.0, relative: false },
        Control::Pan { cue, pan: 0.5, fade: 0.0, relative: false },
        Control::Rate { cue, rate: Some(150.0), transpose: None, fade: 0.0, relative: false },
    ] {
        rig.runner.control(control, now);
    }
    rig.run(1000);
    let sounds = frame(&mut rig);
    let before = active_state(&rig, "1").unwrap();
    for is_paused in [false, true] {
        if is_paused {
            rig.act(Action::PauseCue(cue));
            rig.run(50);
        }
        go_on(&mut rig, "2");
        rig.run(500);
        assert_eq!(rig.active(), [""; 0]);
        oops(&mut rig, "2");
        rig.run(300);
        let state = active_state(&rig, "1").unwrap();
        assert_eq!(state.paused, is_paused);
        near(state.level_db.into(), before.level_db.into(), 0.01);
        near(state.pan.into(), 0.5, 1e-3);
        near(state.rate.into(), 150.0, 0.1);
        if is_paused {
            let stands = state.elapsed;
            rig.run(200);
            near(elapsed(&rig, "1"), stands, 1e-6);
            rig.act(Action::ResumeCue(cue));
            rig.run(100);
        }
        let now = frame(&mut rig);
        near(now[0].into(), sounds[0].into(), 1e-3);
        near(now[1].into(), sounds[1].into(), 1e-3);
    }
}

#[test]
fn a_stopped_loop_goes_on_in_its_pass() {
    let counted = with_sound(sound("1", "place1.wav"), |sound| sound.loop_mode = Repeat::Times(5));
    let mut rig = after(vec![counted.clone(), stop_cue("2", on(&counted))], 2500);
    rig.run(700);
    oops(&mut rig, "2");
    rig.run(300);
    assert_eq!(active_state(&rig, "1").unwrap().pass.map(|pass| pass.pass), Some(3));
    near(place(&mut rig), 0.8, 0.03);
    rig.run(2000);
    assert_eq!(rig.active(), ["1"]);
    rig.run(300);
    assert_eq!(rig.active(), [""; 0], "after five passes in all");

    // One that was left goes on to leave it.
    let one = vamping();
    let exit = with_follow(exit_loop("2", one.id, ExitMode::LoopEnd), FollowWhen::After { secs: 0.2 });
    let mut rig = rig_of(vec![one.clone(), exit, long("4"), stop_cue("3", on(&one))]);
    go_on(&mut rig, "1");
    rig.run(1000);
    rig.act(Action::ExitLoopCue(one.id));
    rig.run(100);
    go_on(&mut rig, "3");
    rig.run(500);
    oops(&mut rig, "3");
    rig.run(2100);
    assert_eq!(rig.active(), [""; 0], "it was told to leave the loop");
}

#[test]
fn a_stopped_playlist_goes_on_with_its_items() {
    let files = ["len1000.wav", "len2000.wav", "len3000.wav"];
    let one = playlist("1", &files, 0.0, false);
    let out = fade("2", on(&one), VolumeAction::FadeOut, Some(0.2));
    for by in [stop_cue("2", on(&one)), out] {
        let mut rig = after(vec![one.clone(), by, long("3")], 1500);
        rig.run(1000);
        assert_eq!(rig.active(), [""; 0]);
        oops(&mut rig, "2");
        rig.run(300);
        let item = |rig: &Rig| active_state(rig, "1").unwrap().item.unwrap().index;
        let second = item(&rig);
        rig.run(1500);
        assert_eq!(item(&rig), second + 1, "the next one follows");
        rig.run(3000);
        assert_eq!(rig.active(), [""; 0]);
    }
}

/// The time to what follows stands while the cue is stopped.
#[test]
fn what_was_to_follow_a_stopped_cue_waits_as_long_as_before() {
    let one = with_follow(long("1"), FollowWhen::After { secs: 2.0 });
    let mut rig = rig_of(vec![one.clone(), long("5"), stop_cue("2", on(&one))]);
    go_on(&mut rig, "1");
    rig.run(500);
    go_on(&mut rig, "2");
    rig.run(5000);
    oops(&mut rig, "2");
    rig.run(1400);
    assert_eq!(rig.active(), ["1"]);
    rig.run(200);
    assert_eq!(sorted(rig.active()), ["1", "5"]);
}

#[test]
fn a_restarted_cue_goes_on_with_its_earlier_run() {
    let one = with_second(sound("1", "place20.wav"), SecondTrigger::Restart);
    for snaps in [false, true] {
        let mut rig = rig_of(vec![one.clone(), long("2")]);
        go_on(&mut rig, "1");
        rig.run(5300);
        go_on(&mut rig, "1");
        rig.run(1000);
        near(elapsed(&rig, "1"), 1.0, 0.02);
        oops(&mut rig, "1");
        if snaps {
            rig.run(50);
            oops(&mut rig, "1");
        }
        rig.run(300);
        assert_eq!(rig.active(), ["1"]);
        near(elapsed(&rig, "1"), if snaps { 5.65 } else { 5.6 }, 0.03);
    }
}

#[test]
fn an_exclusive_cue_gives_way_to_what_it_has_ended() {
    let two = with_others(long("2"), effect(OthersAction::FadeOut, 0.3));
    let mut rig = after(vec![long("1"), two], 1000);
    rig.run(2000);
    assert_eq!(rig.active(), ["2"]);
    oops(&mut rig, "2");
    rig.run(300);
    assert_eq!(rig.active(), ["1"]);
    near(frame(&mut rig)[0].into(), 0.5, 1e-3);
}

/// Started by hand since, or no longer what it was: it is too late.
#[test]
fn a_stopped_cue_does_not_come_back_twice_or_as_another() {
    let one = long("1");
    let stopped = || {
        let mut rig = after(vec![one.clone(), stop_cue("2", on(&one)), long("3")], 500);
        rig.run(100);
        rig
    };
    let mut rig = stopped();
    rig.act(Action::StartCue(one.id));
    rig.run(50);
    too_late(&mut rig, "2");
    let mut rig = stopped();
    edit_sound(&mut rig, "1", |sound| sound.file = "len9000.wav".into());
    too_late(&mut rig, "2");
    let mut rig = stopped();
    rig.act(Action::StopAll);
    too_late(&mut rig, "2");
}

/// Its file stays loaded until the next GO.
#[test]
fn a_stopped_cue_comes_back_without_reading_its_file_again() {
    let one = sound("1", "len8000.wav");
    let cues = vec![one.clone(), stop_cue("2", on(&one)), long("3"), long("4")];
    let mut rig = rig_of(cues);
    // A GO while the loader thread is still at the file would read it on the spot as well.
    rig.wait_armed(one.id);
    go_on(&mut rig, "1");
    rig.run(500);
    go_on(&mut rig, "2");
    rig.run(1000);
    // Whatever is no longer needed is let go of after an edit.
    edit_sound(&mut rig, "4", |sound| sound.file = "len9000.wav".into());
    oops(&mut rig, "2");
    rig.run(50);
    assert_eq!((rig.active(), loaded(&rig, "len8000.wav")), (vec!["1".to_owned()], 1));
}

#[test]
fn a_fade_out_past_the_end_of_the_file_is_too_late() {
    let one = sound("1", "len1000.wav");
    let out = fade("2", on(&one), VolumeAction::FadeOut, Some(2.0));
    let mut rig = after(vec![one, out, long("3")], 500);
    rig.run(1000);
    too_late(&mut rig, "2");
}
