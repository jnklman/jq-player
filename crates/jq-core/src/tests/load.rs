//! Loading and starting a cue at a time.

use super::*;

/// The fade-in and end fade are part of the file: a cue started inside one is at its level there.
#[test]
fn a_start_inside_a_fade_is_at_its_level_there() {
    let mut cue = sound("1", "len3000.wav");
    if let CueKind::Sound(s) = &mut cue.kind {
        (s.fade_in, s.fade_out, s.end_fade) = (1.0, 1.0, true);
        s.curves = FadeCurves::both(FadeCurve::LINEAR);
    }
    let mut rig = Rig::new(vec![cue]);
    know_lengths(&mut rig, &["len3000.wav"]);
    load_at(&mut rig, "1", 0.5, true);
    rig.run(20);
    let a = active_state(&rig, "1").expect("playing");
    let level = 10f32.powf(a.level_db / 20.0);
    let want = a.elapsed as f32;
    assert!((level - want).abs() < 0.05, "half way into the fade-in: {level} at {}", a.elapsed);
    rig.act(Action::StopAll);
    rig.run(50);
    load_at(&mut rig, "1", 2.5, true);
    rig.run(20);
    let a = active_state(&rig, "1").expect("playing");
    let level = 10f32.powf(a.level_db / 20.0);
    let want = (3.0 - a.elapsed) as f32;
    assert!((level - want).abs() < 0.05, "half way into the end fade: {level} at {}", a.elapsed);
}

/// A load puts the cue where it would be, paused, with the playhead on it; GO plays on from there.
#[test]
fn a_load_holds_the_cue_where_it_would_be_and_go_plays_on() {
    let mut rig = Rig::new(vec![sound("1", "len2000.wav"), sound("2", "len2000.wav")]);
    know_lengths(&mut rig, &["len2000.wav"]);
    rig.act(Action::SetPlayhead(id_of(&rig, "2")));
    load_at(&mut rig, "1", 0.5, false);
    let a = active_state(&rig, "1").expect("loaded");
    assert!(a.paused && (a.elapsed - 0.5).abs() < 0.015, "{a:?}");
    assert_eq!(rig.playhead().as_deref(), Some("1"));
    rig.run(500);
    assert!((elapsed(&rig, "1") - 0.5).abs() < 0.015, "it waits");
    rig.act(Action::Go);
    rig.run(200);
    let a = active_state(&rig, "1").unwrap();
    assert!(!a.paused && (a.elapsed - 0.7).abs() < 0.025, "{a:?}");
    assert_eq!(rig.playhead().as_deref(), Some("2"));
    assert_eq!(rig.active(), ["1"], "the GO resumed the load and started nothing else");
}

/// A soundboard button that loads a start point does what the load at a time does.
#[test]
fn a_board_button_loads_its_cue_at_its_time() {
    let mut rig = Rig::new(vec![sound("1", "len2000.wav"), sound("2", "len2000.wav")]);
    know_lengths(&mut rig, &["len2000.wav"]);
    let press = Action::from(jq_show::BoardAction::load_at(id_of(&rig, "2"), 1.25, false));
    assert_eq!(press, Action::LoadAt(id_of(&rig, "2"), 1250));
    rig.act(press);
    rig.run(20);
    let a = active_state(&rig, "2").expect("loaded");
    assert!(a.paused && (a.elapsed - 1.25).abs() < 0.015, "{a:?}");
    assert_eq!(rig.playhead().as_deref(), Some("2"));
    rig.act(Action::Go);
    rig.run(100);
    assert!(!active_state(&rig, "2").unwrap().paused, "GO plays on");
}

/// One that starts plays from there at once, as a start at a time does.
#[test]
fn a_board_button_starts_its_cue_at_its_time() {
    let mut rig = Rig::new(vec![sound("1", "len2000.wav"), sound("2", "len2000.wav")]);
    know_lengths(&mut rig, &["len2000.wav"]);
    let press = Action::from(jq_show::BoardAction::load_at(id_of(&rig, "1"), 0.5, true));
    assert_eq!(press, Action::StartAt(id_of(&rig, "1"), 500));
    rig.act(press);
    rig.run(200);
    let a = active_state(&rig, "1").expect("started");
    assert!(!a.paused && (a.elapsed - 0.7).abs() < 0.025, "{a:?}");
    assert_eq!(rig.playhead().as_deref(), Some("2"), "the playhead moves on, as after a GO");
}

/// The time counts the chain: a cue that has ended by then has handed on to the one it continues to; GO on the
/// loaded cue plays that on.
#[test]
fn a_load_follows_the_chain() {
    let mut rig = Rig::new(vec![
        with_follow(sound("1", "len500.wav"), FollowWhen::End),
        sound("2", "len2000.wav"),
        sound("3", "len2000.wav"),
    ]);
    know_lengths(&mut rig, &["len500.wav", "len2000.wav"]);
    load_at(&mut rig, "1", 1.2, false);
    assert_eq!(rig.active(), ["2"]);
    let a = active_state(&rig, "2").unwrap();
    assert!(a.paused && (a.elapsed - 0.7).abs() < 0.02, "{a:?}");
    rig.act(Action::Go);
    rig.run(100);
    let a = active_state(&rig, "2").unwrap();
    assert!(!a.paused && (a.elapsed - 0.8).abs() < 0.03, "{a:?}");
    assert_eq!(rig.playhead().as_deref(), Some("3"));
}

/// A start at a time plays at once, as a GO would.
#[test]
fn a_start_at_a_time_plays_at_once() {
    let mut rig = Rig::new(vec![sound("1", "len2000.wav"), sound("2", "len2000.wav")]);
    know_lengths(&mut rig, &["len2000.wav"]);
    load_at(&mut rig, "1", 1.0, true);
    rig.run(200);
    let a = active_state(&rig, "1").unwrap();
    assert!(!a.paused && (a.elapsed - 1.22).abs() < 0.03, "{a:?}");
    assert_eq!(rig.playhead().as_deref(), Some("2"));
    rig.run(800);
    assert!(rig.active().is_empty(), "ends where it would");
}

/// An endless loop is where it would be by now: in its eleventh pass, where a GO 2.1 s before and a pause now leave
/// it.
#[test]
fn a_load_lands_inside_an_endless_loop() {
    let looping = || {
        let mut song = sound("1", "len200.wav");
        if let CueKind::Sound(s) = &mut song.kind {
            s.loop_mode = Repeat::Forever;
        }
        song
    };
    let mut played = Rig::new(vec![looping()]);
    played.act(Action::Go);
    played.run(2100);
    played.act(Action::PauseAll);
    played.run(20);
    let expected = active_state(&played, "1").unwrap();
    let mut rig = Rig::new(vec![looping()]);
    know_lengths(&mut rig, &["len200.wav"]);
    load_at(&mut rig, "1", 2.1, false);
    let a = active_state(&rig, "1").unwrap();
    assert_eq!(a.pass.map(|p| p.pass), Some(11), "{a:?}");
    assert!((a.progress - expected.progress).abs() < 0.02, "{a:?} against {expected:?}");
}

/// A running cue is not loaded; a new load replaces the one before.
#[test]
fn a_load_needs_a_cue_that_does_not_run_and_replaces_the_one_before() {
    let mut rig = Rig::new(vec![sound("1", "len2000.wav"), sound("2", "len2000.wav")]);
    know_lengths(&mut rig, &["len2000.wav"]);
    rig.act(Action::Go);
    rig.run(50);
    rig.runner.take_notices();
    load_at(&mut rig, "1", 0.5, false);
    assert!(
        rig.runner
            .take_notices()
            .iter()
            .any(|n| matches!(n, Notice::LoadRefused { why: LoadRefusal::Running, .. }))
    );
    rig.act(Action::StopAll);
    rig.run(50);
    load_at(&mut rig, "1", 0.5, false);
    load_at(&mut rig, "2", 0.3, false);
    assert_eq!(rig.active(), ["2"]);
    assert_eq!(rig.playhead().as_deref(), Some("2"));
}

/// A playlist is on the item it would be on, the gaps counted; GO plays the rest of the list on.
#[test]
fn a_load_finds_a_playlists_item() {
    let mut rig = Rig::new(vec![playlist("P", &["len500.wav", "len500.wav", "len500.wav"], 0.2, false)]);
    know_lengths(&mut rig, &["len500.wav"]);
    // 0.5 played, 0.2 gap, then 0.3 into the second item.
    load_at(&mut rig, "P", 1.0, false);
    let a = active_state(&rig, "P").unwrap();
    assert_eq!(a.item.map(|i| i.index), Some(1), "{a:?}");
    assert!(a.paused && (a.progress - 0.6).abs() < 0.03, "{a:?}");
    rig.act(Action::Go);
    rig.run(150);
    assert_eq!(active_state(&rig, "P").unwrap().item.map(|i| i.index), Some(1));
    // Its 0.2 s left, then the gap of 0.2 s.
    rig.run(400);
    assert_eq!(active_state(&rig, "P").unwrap().item.map(|i| i.index), Some(2), "the gap, then the third");
}

/// A pan move a load lands in the middle of goes on from there once the GO plays the load on, not at once.
#[test]
fn a_load_goes_on_with_a_move_it_landed_in() {
    let target = with_follow(sound("1", "len5000.wav"), FollowWhen::Start);
    let id = target.id;
    let mut rig =
        Rig::new(vec![target, pan_cue("2", Targets::Cues(vec![id]), -1.0, 2.0), sound("3", "len5000.wav")]);
    know_lengths(&mut rig, &["len5000.wav"]);
    load_at(&mut rig, "1", 1.0, false);
    rig.run(200);
    let a = active_state(&rig, "1").unwrap();
    assert!(a.paused && (a.pan + 0.5).abs() < 0.03, "halfway and held: {a:?}");
    rig.act(Action::Go);
    rig.run(500);
    let a = active_state(&rig, "1").unwrap();
    assert!(!a.paused && (a.pan + 0.75).abs() < 0.03, "on from there: {a:?}");
    rig.run(600);
    assert!((active_state(&rig, "1").unwrap().pan + 1.0).abs() < 1e-3);
}

/// A cue the time would have started that runs already is not started a second time: the load is refused.
#[test]
fn a_load_that_would_start_a_running_cue_is_refused() {
    let mut rig =
        Rig::new(vec![with_follow(sound("1", "len2000.wav"), FollowWhen::Start), sound("2", "len5000.wav")]);
    know_lengths(&mut rig, &["len2000.wav", "len5000.wav"]);
    rig.act(Action::StartCue(id_of(&rig, "2")));
    rig.run(50);
    rig.runner.take_notices();
    load_at(&mut rig, "1", 0.5, false);
    assert_eq!(rig.active(), ["2"]);
    let notices = rig.runner.take_notices();
    assert!(
        notices.iter().any(|n| matches!(n, Notice::LoadRefused { why: LoadRefusal::Running, .. })),
        "{notices:?}"
    );
}

/// A load played on some other way (resume all) is a running cue like any other: the next load leaves it alone, and a
/// GO on it is its second trigger.
#[test]
fn a_load_resumed_otherwise_is_no_longer_held() {
    let mut c = sound("1", "len5000.wav");
    c.second_trigger = SecondTrigger::Stop;
    let mut rig = Rig::new(vec![c, sound("2", "len5000.wav")]);
    know_lengths(&mut rig, &["len5000.wav"]);
    load_at(&mut rig, "1", 0.5, false);
    rig.act(Action::ResumeAll);
    rig.run(50);
    load_at(&mut rig, "2", 0.5, false);
    assert_eq!(sorted(rig.active()), ["1", "2"], "the first plays on");
    assert!(!active_state(&rig, "1").unwrap().paused);
    rig.act(Action::StartCue(id_of(&rig, "1")));
    rig.run(50);
    assert_eq!(rig.active(), ["2"], "its second trigger stopped it");
}

/// An oops after the GO that played a load on takes the load back.
#[test]
fn oops_takes_back_a_load_played_on() {
    let mut rig = Rig::new(vec![sound("1", "len5000.wav"), sound("2", "len5000.wav")]);
    rig.runner.set_settings(LocalSettings { panic_fade: 0.0, ..rig.runner.settings().clone() });
    know_lengths(&mut rig, &["len5000.wav"]);
    load_at(&mut rig, "1", 1.0, false);
    rig.act(Action::Go);
    rig.run(100);
    assert_eq!(rig.active(), ["1"]);
    rig.act(Action::Oops);
    rig.run(50);
    assert!(rig.active().is_empty());
    assert_eq!(rig.playhead().as_deref(), Some("1"));
}

/// A cue with nothing to play ends at once, also in a fast-forward: what follows its end starts then.
#[test]
fn a_load_goes_on_past_a_cue_with_nothing_to_play() {
    let mut rig =
        Rig::new(vec![with_follow(sound("1", "len0.wav"), FollowWhen::End), sound("2", "len5000.wav")]);
    know_lengths(&mut rig, &["len0.wav", "len5000.wav"]);
    load_at(&mut rig, "1", 1.0, false);
    let a = active_state(&rig, "2").expect("followed");
    assert!(a.paused && (a.elapsed - 1.0).abs() < 0.015, "{a:?}");
}

/// A start at a time does to the cues that ran already what the cues on its way did, as far as it would have come:
/// an effect on the others over by now is done at once, one part-way takes the rest of its time. A load leaves them be.
#[test]
fn a_start_at_a_time_acts_on_the_cues_that_run_already() {
    let rig_with = |fade: f64| {
        let mut exclusive = sound("2", "len5000.wav");
        exclusive.others = Some(OthersEffect { effect: OthersAction::FadeOut, fade, ..Default::default() });
        let mut rig = Rig::new(vec![sound("1", "len20000.wav"), exclusive]);
        know_lengths(&mut rig, &["len20000.wav", "len5000.wav"]);
        rig.act(Action::Go);
        rig.run(50);
        rig
    };
    let mut rig = rig_with(1.0);
    load_at(&mut rig, "2", 3.0, true);
    rig.run(30);
    assert_eq!(rig.active(), ["2"], "its fade over, cue 1 stopped at once");

    let mut rig = rig_with(1.0);
    load_at(&mut rig, "2", 0.5, true);
    rig.run(300);
    let mut active = rig.active();
    active.sort();
    assert_eq!(active, ["1", "2"], "still fading");
    rig.run(300);
    assert_eq!(rig.active(), ["2"], "for the rest of the fade");

    let mut rig = rig_with(1.0);
    load_at(&mut rig, "2", 3.0, false);
    rig.run(1500);
    let a = active_state(&rig, "1").expect("a load leaves it be");
    assert!(!a.paused && a.level_db > -1.0, "{a:?}");
}

/// A volume cue on the way of a start at a time fades a cue that ran already for the rest of its time.
/// The stretcher takes a moment before anything is heard, which must not end what is just fading out.
#[test]
fn a_start_inside_a_fade_out_of_a_stretched_cue_is_heard_to_its_end() {
    let first = with_speed(sound("1", "len9000.wav"), 80.0, true, 0.0);
    let first = with_follow(first, FollowWhen::After { secs: 1.0 });
    let out = fade("2", Targets::Cues(vec![first.id]), VolumeAction::FadeOut, Some(2.0));
    let mut rig = Rig::new(vec![first, out]);
    know_lengths(&mut rig, &["len9000.wav"]);
    load_at(&mut rig, "1", 2.0, true);
    rig.run(300);
    assert!(rig.active().contains(&"1".to_owned()), "{:?}", rig.active());
    rig.run(1200);
    assert!(rig.active().is_empty(), "{:?}", rig.active());
}

#[test]
fn a_start_at_a_time_goes_on_with_a_fade_of_a_cue_that_ran_already() {
    let target = sound("1", "len20000.wav");
    let f = fade("2", Targets::Cues(vec![target.id]), VolumeAction::FadeOut, Some(2.0));
    let mut rig = Rig::new(vec![target, f]);
    know_lengths(&mut rig, &["len20000.wav"]);
    rig.act(Action::Go);
    rig.run(50);
    load_at(&mut rig, "2", 1.0, true);
    rig.run(700);
    assert_eq!(rig.active(), ["1"], "1 s of the fade left");
    rig.run(500);
    assert!(rig.active().is_empty(), "faded out");
}

/// A cue a pause cue on the way paused stays paused after a start at a time, where it was paused.
#[test]
fn a_start_at_a_time_keeps_what_was_paused_on_the_way_paused() {
    let first = with_follow(sound("1", "len5000.wav"), FollowWhen::After { secs: 0.5 });
    let pause = pause_cue("2", Targets::Cues(vec![first.id]), PauseAction::Pause);
    let mut rig = Rig::new(vec![first, pause]);
    know_lengths(&mut rig, &["len5000.wav"]);
    load_at(&mut rig, "1", 2.0, true);
    rig.run(300);
    let a = active_state(&rig, "1").expect("held");
    assert!(a.paused && (a.elapsed - 0.5).abs() < 0.02, "{a:?}");
}

/// The rest of a move a paused cue is to get once it is resumed outlasts another load.
#[test]
fn a_cue_held_in_a_move_goes_on_with_it_after_another_load() {
    for other_load in [false, true] {
        let first = with_follow(sound("1", "len9000.wav"), FollowWhen::Start);
        let target = || Targets::Cues(vec![first.id]);
        let pan = with_follow(pan_cue("2", target(), -1.0, 4.0), FollowWhen::Start);
        let mut pause = pause_cue("3", target(), PauseAction::Pause);
        pause.pre_wait = 0.5;
        let mut rig = Rig::new(vec![first, pan, pause, sound("4", "len9000.wav")]);
        know_lengths(&mut rig, &["len9000.wav"]);
        load_at(&mut rig, "1", 1.0, true);
        if other_load {
            load_at(&mut rig, "4", 1.0, false);
        }
        rig.act(Action::TogglePauseCue(id_of(&rig, "1")));
        rig.run(4500);
        let a = active_state(&rig, "1").unwrap();
        assert!(!a.paused && (a.pan + 1.0).abs() < 0.01, "{other_load}: {a:?}");
    }
}

/// The stopwatch cues on the way of a load act once it plays on, as long after its GO as they were before the time
/// it was loaded at; a start at a time sets them at once.
#[test]
fn stopwatches_on_the_way_of_a_load_start_with_its_go() {
    let rig_with = || {
        let watch = control(
            "1",
            CueKind::Stopwatch(StopwatchCue { stopwatch: Some("w".into()), action: StopwatchAction::Start }),
        );
        let mut rig = Rig::new(vec![with_follow(watch, FollowWhen::Start), sound("2", "len20000.wav")]);
        know_lengths(&mut rig, &["len20000.wav"]);
        let mut show = rig.runner.show().clone();
        show.stopwatches.push(Stopwatch { id: "w".into(), name: "Show".into(), countdown: None });
        rig.runner.set_show(show);
        rig
    };
    let watch = |rig: &Rig| rig.runner.state(rig.now()).stopwatches[0].clone();
    let mut rig = rig_with();
    load_at(&mut rig, "1", 2.5, false);
    rig.run(1000);
    assert_eq!((watch(&rig).elapsed, watch(&rig).running), (0, false), "held with the load");
    rig.act(Action::Go);
    rig.run(600);
    assert_eq!(
        (watch(&rig).elapsed, watch(&rig).running),
        (3, true),
        "2.5 s before the load and 0.6 s since its GO"
    );

    let mut rig = rig_with();
    load_at(&mut rig, "1", 2.5, true);
    assert_eq!((watch(&rig).elapsed, watch(&rig).running), (2, true), "at once");

    // A stop all ends the load and what it held.
    let mut rig = rig_with();
    load_at(&mut rig, "1", 2.5, false);
    rig.act(Action::StopAll);
    rig.run(100);
    rig.act(Action::ResumeAll);
    assert_eq!((watch(&rig).elapsed, watch(&rig).running), (0, false), "a stop all ends the load");
}

/// A load far into a repeating playlist jumps over its whole passes: it lands where playing them through would, in no
/// time.
#[test]
fn a_load_far_into_a_repeating_playlist_jumps_its_passes() {
    let state_after = |files: &[&str], secs: f64, skip: bool| {
        let mut rig = Rig::new(vec![playlist("P", files, 0.5, true)]);
        know_lengths(&mut rig, &["len1000.wav"]);
        rig.runner.skip_repeats = skip;
        let took = std::time::Instant::now();
        load_at(&mut rig, "P", secs, false);
        let took = took.elapsed();
        let a = active_state(&rig, "P").expect("loaded");
        // Its rest, the gap of 0.5 s, then into the next.
        rig.act(Action::Go);
        rig.run(1200);
        let later = rig.runner.state(rig.now()).active.first().cloned();
        (a, later, took)
    };
    // Into an item: each item starts a frame (1 ms at the tests' rate) after the one before ended.
    // Passes of three items of 1 s, each with a gap of 0.5 s after it; of one item, 1.501 s.
    let three = ["len1000.wav", "len1000.wav", "len1000.wav"];
    for (files, secs) in [(&three[..], 4.503 * 300.0 + 2.0), (&three[..1], 1.501 * 900.0 + 0.5)] {
        let (through, through_later, _) = state_after(files, secs, false);
        let (jumped, jumped_later, _) = state_after(files, secs, true);
        assert_eq!(through.item, jumped.item, "{through:?} {jumped:?}");
        assert!(jumped.paused && (through.elapsed - jumped.elapsed).abs() < 0.003, "{through:?} {jumped:?}");
        let item = |state: &Option<ActiveState>| state.as_ref().and_then(|a| a.item);
        assert_eq!(item(&through_later), item(&jumped_later), "{through_later:?} {jumped_later:?}");
    }
    let (_, _, took) = state_after(&three, 86_400.0, true);
    assert!(took < Duration::from_millis(500), "a day in no time: {took:?}");
    // Shuffled anew for each pass, it jumps as well.
    let mut shuffled = playlist("P", &three, 0.5, true);
    if let CueKind::Playlist(p) = &mut shuffled.kind {
        p.shuffle = Shuffle::PerPass;
    }
    let mut rig = Rig::new(vec![shuffled]);
    know_lengths(&mut rig, &["len1000.wav"]);
    let took = std::time::Instant::now();
    load_at(&mut rig, "P", 86_400.0, false);
    assert!(took.elapsed() < Duration::from_millis(500), "{:?}", took.elapsed());
    assert!(rig.runner.take_notices().is_empty());
}

#[test]
fn a_load_at_a_time_counts_in_the_parts() {
    let mut rig = Rig::new(vec![arranged("1", "len2000.wav", arrangement()), sound("2", "len2000.wav")]);
    know_lengths(&mut rig, &["len2000.wav"]);
    load_at(&mut rig, "1", 0.9, false);
    let a = active_state(&rig, "1").expect("loaded");
    assert!(a.paused && (a.elapsed - 0.9).abs() < 0.015, "{a:?}");
    let left = a.remaining.unwrap();
    assert!((left - 0.4).abs() < 0.02, "{left}");
    rig.act(Action::Go);
    rig.run(300);
    assert_eq!(rig.active(), ["1"]);
    rig.run(150);
    assert!(rig.active().is_empty(), "over with the arrangement");
}

/// What is to start before the end of a cue shorter than that starts with it, on the way of a load too.
#[test]
fn a_load_starts_what_comes_before_the_end_of_a_short_cue_at_once() {
    let short = with_follow(sound("1", "len300.wav"), FollowWhen::BeforeEnd { secs: 0.4 });
    let mut rig = Rig::new(vec![short, sound("2", "len5000.wav")]);
    know_lengths(&mut rig, &["len300.wav", "len5000.wav"]);
    load_at(&mut rig, "1", 2.0, false);
    assert!((elapsed(&rig, "2") - 2.0).abs() < 0.02, "{}", elapsed(&rig, "2"));
}

/// A group that is empty, or whose cues take no time, holds up a load no more than a GO.
#[test]
fn a_load_goes_on_behind_a_group_that_takes_no_time() {
    for inside in [vec![], vec![osc_cue("a", None, &["/a"])]] {
        let group = with_follow(group_of("1", GroupMode::All, inside), FollowWhen::End);
        let mut rig = Rig::new(vec![group, sound("2", "len5000.wav")]);
        know_lengths(&mut rig, &["len5000.wav"]);
        load_at(&mut rig, "1", 2.0, false);
        assert!((elapsed(&rig, "2") - 2.0).abs() < 0.02, "{}", elapsed(&rig, "2"));
    }
}

/// Cues that start each other for ever without taking any time are found out at once.
#[test]
fn a_load_into_a_loop_that_takes_no_time_is_refused_at_once() {
    let group = with_follow(group_of("1", GroupMode::All, vec![]), FollowWhen::End);
    let back = go_to("2", Some(group.id), true);
    let mut rig = Rig::new(vec![group, back]);
    let began = Instant::now();
    load_at(&mut rig, "1", 2.0, false);
    assert!(began.elapsed() < Duration::from_secs(2), "{:?}", began.elapsed());
    let refused = |n: &Notice| matches!(n, Notice::LoadRefused { why: LoadRefusal::Endless, .. });
    assert!(rig.runner.take_notices().iter().any(refused));
}

/// Its length was known, but it cannot be read (any more).
#[test]
fn a_start_at_a_time_tells_of_a_file_that_cannot_be_read() {
    let mut rig = Rig::new(vec![sound("1", "missing.wav")]);
    let path = jq_show::paths::resolve(Path::new("media"), "missing.wav");
    rig.runner.set_file_lengths([(path, 5.0)].into());
    load_at(&mut rig, "1", 1.0, true);
    assert!(rig.active().is_empty());
    let notices = rig.runner.take_notices();
    assert!(notices.iter().any(|n| matches!(n, Notice::CueFailed { .. })), "{notices:?}");
}

/// Nothing has reported where the first cue is until the second nears its end, which sets the jump off.
#[test]
fn a_jump_on_the_way_of_a_load_goes_by_where_the_cue_is_then() {
    let first = with_follow(sound("1", "len5000.wav"), FollowWhen::Start);
    let jump = position_cue("3", first.id, PositionTo::Relative { secs: 1.0 });
    let second = with_follow(sound("2", "len600.wav"), FollowWhen::BeforeEnd { secs: 0.1 });
    let mut rig = Rig::new(vec![first, second, jump]);
    know_lengths(&mut rig, &["len5000.wav", "len600.wav"]);
    load_at(&mut rig, "1", 2.0, false);
    let progress = active_state(&rig, "1").unwrap().progress;
    assert!((progress - 0.6).abs() < 0.01, "2 s and the 1 s jumped, of 5: {progress}");
}
