//! GO, stop, FADE ALL, panic, oops, pausing, resuming and second triggers.

use super::*;

#[test]
fn cues_layer_instead_of_replacing_each_other() {
    let mut rig = Rig::new(vec![sound("1", "len500.wav"), sound("2", "len500.wav")]);
    rig.act(Action::Go);
    rig.run(50);
    rig.act(Action::Go);
    rig.run(50);
    assert_eq!(rig.active(), ["1", "2"]);
}

#[test]
fn fade_cue_fades_and_stops_target() {
    let target = sound("1", "len5000.wav");
    let other = sound("2", "len5000.wav");
    let f = fade("3", Targets::Cues(vec![target.id]), VolumeAction::FadeOut, Some(0.1));
    let mut rig = Rig::new(vec![target, other, f]);
    rig.act(Action::Go);
    rig.act(Action::Go);
    rig.run(50);
    rig.act(Action::Go);
    rig.run(200);
    assert_eq!(rig.active(), ["2"]);
}

#[test]
fn linked_fade_cues_each_fade_their_predecessor() {
    let link = Some(jq_show::LinkId::new());
    let previous =
        || fade("", Targets::Previous(PreviousKeyword::Previous), VolumeAction::FadeOut, Some(0.05));
    let (mut f1, mut f2) = (previous(), previous());
    (f1.number, f2.number, f1.link, f2.link) = ("2".into(), "4".into(), link, link);
    let mut rig = Rig::new(vec![
        sound("1", "len5000.wav"),
        f1,
        sound("3", "len5000.wav"),
        f2,
        sound("5", "len5000.wav"),
    ]);
    // 1, 3 and 5 run; GO on 2 fades out only 1.
    for i in [0, 2, 4] {
        let id = rig.runner.show().cues[i].id;
        rig.act(Action::StartCue(id));
    }
    rig.run(50);
    let second = rig.runner.show().cues[1].id;
    rig.act(Action::StartCue(second));
    rig.run(200);
    assert_eq!(rig.active(), ["3", "5"]);
    let fourth = rig.runner.show().cues[3].id;
    rig.act(Action::StartCue(fourth));
    rig.run(200);
    assert_eq!(rig.active(), ["5"]);
}

#[test]
fn stop_all_cancels_pre_wait_and_follow() {
    let mut waiting = sound("2", "len500.wav");
    waiting.pre_wait = 0.1;
    let mut rig = Rig::new(vec![
        with_follow(sound("1", "len300.wav"), FollowWhen::End),
        sound("x", "len500.wav"),
        waiting,
    ]);
    rig.act(Action::Go);
    rig.act(Action::Go);
    rig.run(50);
    rig.act(Action::StopAll);
    rig.run(400);
    assert!(rig.active().is_empty());
    assert!(rig.runner.state(rig.now()).waiting.is_empty());
}

#[test]
fn fade_all_fades_everything() {
    let mut rig = Rig::new(vec![sound("1", "len5000.wav"), sound("2", "len5000.wav")]);
    rig.runner.set_settings(LocalSettings { fade_all: 0.1, ..rig.runner.settings().clone() });
    rig.act(Action::Go);
    rig.act(Action::Go);
    rig.run(50);
    rig.act(Action::FadeAll);
    rig.run(50);
    assert_eq!(rig.active().len(), 2, "still fading");
    rig.run(100);
    assert!(rig.active().is_empty());
}

/// FADE ALL again does not drag out what fades already; a cue started meanwhile gets the whole time.
#[test]
fn fade_all_again_keeps_the_fades_under_way() {
    let mut rig = Rig::new(vec![sound("1", "len5000.wav"), sound("2", "len5000.wav")]);
    rig.runner.set_settings(LocalSettings { fade_all: 0.4, ..rig.runner.settings().clone() });
    rig.act(Action::Go);
    rig.run(50);
    rig.act(Action::FadeAll);
    rig.run(250);
    rig.act(Action::Go);
    rig.run(50);
    rig.act(Action::FadeAll);
    let left: Vec<f64> = rig.runner.state(rig.now()).active.iter().filter_map(|a| a.remaining).collect();
    assert!((left[0] - 0.1).abs() < 0.03 && (left[1] - 0.4).abs() < 0.03, "{left:?}");
    rig.run(150);
    assert_eq!(rig.active(), ["2"]);
    rig.run(200);
    assert_eq!(rig.active(), ["2"], "the whole time");
    rig.run(100);
    assert!(rig.active().is_empty());
}

#[test]
fn fade_all_and_fade_cue_over_a_time_given() {
    let mut rig = Rig::new(vec![sound("1", "len5000.wav"), sound("2", "len5000.wav")]);
    rig.runner.set_settings(LocalSettings { fade_all: 10.0, ..rig.runner.settings().clone() });
    rig.act(Action::Go);
    rig.act(Action::Go);
    rig.run(50);
    let now = rig.now();
    rig.runner.control(Control::FadeCue { cue: id_of(&rig, "1"), time: 0.1 }, now);
    rig.run(50);
    assert_eq!(rig.active(), ["1", "2"], "still fading");
    rig.run(100);
    assert_eq!(rig.active(), ["2"], "over the time given, not the FADE ALL time");
    let now = rig.now();
    rig.runner.control(Control::FadeAll { time: 0.1 }, now);
    rig.run(50);
    assert_eq!(rig.active(), ["2"]);
    rig.run(100);
    assert!(rig.active().is_empty());
}

#[test]
fn oops_fades_out_what_the_last_go_started_and_puts_the_playhead_back() {
    let mut rig = Rig::new(vec![
        sound("1", "len5000.wav"),
        with_follow(sound("2", "len5000.wav"), FollowWhen::Start),
        sound("3", "len5000.wav"),
        sound("4", "len5000.wav"),
    ]);
    rig.runner.set_settings(LocalSettings { panic_fade: 0.1, ..rig.runner.settings().clone() });
    rig.act(Action::Go);
    rig.act(Action::Go);
    rig.run(50);
    assert_eq!(rig.active(), ["1", "2", "3"]);
    assert_eq!(rig.playhead().as_deref(), Some("4"));
    rig.act(Action::Oops);
    assert_eq!(rig.playhead().as_deref(), Some("2"), "back on the cue of the GO");
    rig.run(50);
    assert_eq!(rig.active(), ["1", "2", "3"], "still fading");
    rig.run(100);
    assert_eq!(rig.active(), ["1"], "what an earlier GO started plays on");
    rig.act(Action::Go);
    rig.run(20);
    assert_eq!(rig.active(), ["1", "2", "3"], "fired again");
}

#[test]
fn reset_show_stops_everything_and_starts_over() {
    let mut rig = Rig::new(vec![
        sound("1", "len5000.wav"),
        with_follow(sound("2", "len100.wav"), FollowWhen::End),
        sound("3", "len5000.wav"),
    ]);
    let mut show = rig.runner.show().clone();
    show.stopwatches.push(Stopwatch { id: "w".into(), name: "Vorstellung".into(), countdown: None });
    rig.runner.set_show(show);
    let now = rig.now();
    rig.runner.stopwatch("w", StopwatchAction::Start, now);
    rig.act(Action::Go);
    rig.act(Action::Go);
    rig.run(50);
    let id = id_of(&rig, "1");
    rig.runner.control(Control::Volume { cue: id, db: -20.0, fade: 0.0, relative: false }, rig.now());
    rig.act(Action::ResetShow);
    rig.run(200);
    assert!(rig.active().is_empty(), "stopped, and what the chain would start too: {:?}", rig.active());
    assert_eq!(rig.playhead().as_deref(), Some("1"));
    let watch = &rig.runner.state(rig.now()).stopwatches[0];
    assert!(!watch.running && watch.elapsed == 0);
    rig.act(Action::Oops);
    assert_eq!(rig.playhead().as_deref(), Some("1"), "nothing to take back");
}

#[test]
fn go_and_oops_again_while_an_oops_fades() {
    let mut rig = Rig::new(vec![
        sound("1", "len5000.wav"),
        with_follow(sound("2", "len5000.wav"), FollowWhen::Start),
        sound("3", "len5000.wav"),
        sound("4", "len5000.wav"),
    ]);
    rig.runner.set_settings(LocalSettings { panic_fade: 0.2, ..rig.runner.settings().clone() });
    rig.act(Action::SetPlayhead(id_of(&rig, "2")));
    rig.act(Action::Go);
    rig.run(50);
    rig.act(Action::Oops);
    rig.run(50);
    // GO again while it fades: the whole GO starts anew, its chain too.
    rig.act(Action::Go);
    rig.run(20);
    assert_eq!(rig.active(), ["2", "3"]);
    rig.run(300);
    assert_eq!(rig.active(), ["2", "3"], "the new ones are not caught by the first oops' fade");
    assert_eq!(rig.playhead().as_deref(), Some("4"));
    // An oops right after: it takes back the new GO with a fade of its own, not at once.
    rig.act(Action::Oops);
    rig.run(50);
    assert_eq!(rig.active(), ["2", "3"], "fading");
    assert_eq!(rig.playhead().as_deref(), Some("2"));
    rig.run(200);
    assert!(rig.active().is_empty());
}

#[test]
fn a_second_oops_while_it_fades_stops_at_once() {
    let mut rig = Rig::new(vec![sound("1", "len5000.wav"), sound("2", "len5000.wav")]);
    rig.runner.set_settings(LocalSettings { panic_fade: 10.0, ..rig.runner.settings().clone() });
    rig.act(Action::Go);
    rig.act(Action::Go);
    rig.run(50);
    rig.act(Action::Oops);
    rig.run(50);
    assert_eq!(rig.active(), ["1", "2"]);
    rig.act(Action::Oops);
    rig.run(20);
    assert_eq!(rig.active(), ["1"]);
    assert_eq!(rig.playhead().as_deref(), Some("2"));
}

#[test]
fn oops_breaks_off_what_the_go_would_still_start() {
    let mut rig = Rig::new(vec![
        with_follow(sound("1", "len100.wav"), FollowWhen::End),
        sound("2", "len5000.wav"),
        sound("3", "len5000.wav"),
    ]);
    rig.runner.set_settings(LocalSettings { panic_fade: 0.0, ..rig.runner.settings().clone() });
    rig.act(Action::Go);
    rig.run(50);
    assert_eq!(rig.playhead().as_deref(), Some("3"));
    rig.act(Action::Oops);
    rig.run(200);
    assert!(rig.active().is_empty(), "{:?}", rig.active());
    assert_eq!(rig.playhead().as_deref(), Some("1"));
    rig.act(Action::Oops);
    assert_eq!(rig.playhead().as_deref(), Some("1"), "nothing more to take back");
}

#[test]
fn panic_fades_and_a_second_panic_stops_at_once() {
    let cues = ["1", "2", "3"].map(|n| sound(n, "len5000.wav"));
    let mut rig = Rig::new(cues.into());
    let mut settings = rig.runner.settings().clone();
    settings.panic_fade = 0.2;
    rig.runner.set_settings(settings);
    rig.act(Action::Go);
    rig.run(50);
    rig.act(Action::Panic);
    rig.run(50);
    assert_eq!(rig.active().len(), 1, "still fading");
    rig.act(Action::Panic);
    rig.run(20);
    assert!(rig.active().is_empty(), "second panic during the fade");

    // After the fade has ended, a panic fades again.
    rig.act(Action::Go);
    rig.run(50);
    rig.act(Action::Panic);
    rig.run(300);
    assert!(rig.active().is_empty());
    rig.act(Action::Go);
    rig.run(50);
    rig.act(Action::Panic);
    rig.run(50);
    assert_eq!(rig.active().len(), 1, "fades again");
}

#[test]
fn a_panic_after_an_emergency_stop_fades_again() {
    let cues = ["1", "2", "3"].map(|n| sound(n, "len5000.wav"));
    let mut rig = Rig::new(cues.into());
    let mut settings = rig.runner.settings().clone();
    settings.panic_fade = 0.2;
    rig.runner.set_settings(settings);
    rig.act(Action::Go);
    rig.run(50);
    rig.act(Action::Panic);
    rig.act(Action::Panic);
    rig.run(20);
    assert!(rig.active().is_empty());
    for _ in 0..2 {
        rig.run(500);
        rig.act(Action::Go);
        rig.run(50);
        rig.act(Action::Panic);
        rig.run(50);
        assert_eq!(rig.active().len(), 1, "fades, does not stop at once");
        rig.run(300);
        assert!(rig.active().is_empty());
    }
}

#[test]
fn panic_without_fade_time_stops_at_once() {
    let mut rig = Rig::new(vec![sound("1", "len5000.wav")]);
    let mut settings = rig.runner.settings().clone();
    settings.panic_fade = 0.0;
    rig.runner.set_settings(settings);
    rig.act(Action::Go);
    rig.run(50);
    rig.act(Action::Panic);
    rig.run(20);
    assert!(rig.active().is_empty());
}

#[test]
fn go_lockout_drops_a_second_go_too_soon() {
    let mut rig =
        Rig::new(vec![sound("1", "len5000.wav"), sound("2", "len5000.wav"), sound("3", "len5000.wav")]);
    let mut settings = rig.runner.settings().clone();
    settings.go_lockout = 0.3;
    rig.runner.set_settings(settings);
    rig.act(Action::Go);
    rig.run(100);
    rig.act(Action::Go);
    rig.run(20);
    assert_eq!(rig.active(), ["1"]);
    assert_eq!(rig.playhead().as_deref(), Some("2"));
    assert_eq!(rig.runner.state(rig.now()).go_rejected, 1);
    // Counted from the last GO taken, not the dropped one.
    rig.run(200);
    rig.act(Action::Go);
    rig.run(20);
    assert_eq!(rig.active(), ["1", "2"]);
    assert_eq!(rig.playhead().as_deref(), Some("3"));
    assert_eq!(rig.runner.state(rig.now()).go_rejected, 1);
}

#[test]
fn go_past_the_last_cue_resets_the_show_if_set() {
    for resets in [false, true] {
        let mut rig = Rig::new(vec![sound("1", "len5000.wav"), sound("2", "len5000.wav")]);
        let settings =
            LocalSettings { go_lockout: 0.3, go_resets_at_end: resets, ..rig.runner.settings().clone() };
        rig.runner.set_settings(settings);
        rig.act(Action::Go);
        rig.run(400);
        rig.act(Action::Go);
        let bus = Control::BusLevel { bus: "main".into(), db: -20.0, fade: 0.0, relative: false };
        rig.runner.control(bus, rig.now());
        rig.run(100);
        rig.act(Action::Go);
        rig.run(20);
        assert_eq!((rig.active().len(), rig.playhead()), (2, None), "too soon after the last cue's");
        rig.run(300);
        rig.act(Action::Go);
        rig.run(200);
        let level = rig.runner.state(rig.now()).busses[0].level_db;
        if !resets {
            assert_eq!((rig.active().len(), rig.playhead(), level), (2, None, -20.0));
            continue;
        }
        assert!(rig.active().is_empty());
        assert_eq!((rig.playhead().as_deref(), level), (Some("1"), 0.0));
        rig.act(Action::Go);
        rig.run(20);
        assert!(rig.active().is_empty(), "the lockout counts from the reset");
        rig.run(200);
        rig.act(Action::Go);
        rig.run(20);
        assert_eq!(rig.active(), ["1"]);
    }
}

#[test]
fn only_a_go_at_the_end_of_a_list_with_cues_resets_the_show() {
    let settings = LocalSettings { go_lockout: 0.0, go_resets_at_end: true, ..LocalSettings::default() };
    let mut scene = sound("S", "len5000.wav");
    scene.kind = CueKind::Scene(Default::default());
    let id = scene.id;
    let mut rig = Rig::new(vec![sound("1", "len5000.wav"), scene]);
    rig.runner.set_settings(settings.clone());
    rig.act(Action::Go);
    rig.act(Action::GoCue(id));
    rig.run(20);
    assert_eq!(
        (rig.active(), rig.playhead()),
        (vec!["1".to_owned()], None),
        "a GO on a cue is none at the end"
    );

    let mut rig = Rig::new(Vec::new());
    rig.runner.set_settings(settings);
    let bus = Control::BusLevel { bus: "main".into(), db: -20.0, fade: 0.0, relative: false };
    rig.runner.control(bus, rig.now());
    rig.act(Action::Go);
    rig.run(200);
    assert_eq!(rig.runner.state(rig.now()).busses[0].level_db, -20.0, "a show without a list");
}

#[test]
fn go_lockout_leaves_hotkeys_alone() {
    let first = sound("1", "len5000.wav");
    let second = sound("2", "len5000.wav");
    let id = second.id;
    let mut rig = Rig::new(vec![first, second]);
    let mut settings = rig.runner.settings().clone();
    settings.go_lockout = 0.3;
    rig.runner.set_settings(settings);
    rig.act(Action::Go);
    rig.act(Action::StartCue(id));
    rig.run(20);
    assert_eq!(rig.active(), ["1", "2"]);
}

#[test]
fn stop_cue_stops_only_that_cue() {
    let one = sound("1", "len5000.wav");
    let id = one.id;
    let mut rig = Rig::new(vec![one, sound("2", "len5000.wav")]);
    rig.act(Action::Go);
    rig.act(Action::Go);
    rig.run(20);
    rig.act(Action::StopCue(id));
    rig.run(20);
    assert_eq!(rig.active(), ["2"]);
}

#[test]
fn fade_cue_action_takes_the_time_of_fade_all() {
    let mut one = sound("1", "len5000.wav");
    if let CueKind::Sound(s) = &mut one.kind {
        s.fade_out = 3.0;
    }
    let id = one.id;
    let mut rig = Rig::new(vec![one, sound("2", "len5000.wav")]);
    rig.runner.set_settings(LocalSettings { fade_all: 0.1, ..rig.runner.settings().clone() });
    rig.act(Action::Go);
    rig.act(Action::Go);
    rig.run(20);
    rig.act(Action::FadeCue(id));
    rig.run(50);
    assert_eq!(rig.active(), ["1", "2"], "still fading");
    rig.run(100);
    assert_eq!(rig.active(), ["2"]);
}

#[test]
fn fade_cue_reports_progress_until_done() {
    let target = sound("1", "len5000.wav");
    let f = fade("2", Targets::Cues(vec![target.id]), VolumeAction::FadeTo, Some(0.2));
    let fade_id = f.id;
    let mut rig = Rig::new(vec![target, f]);
    rig.act(Action::Go);
    rig.run(50);
    rig.act(Action::Go);
    rig.run(100);
    let state = rig.runner.state(rig.now());
    assert_eq!(state.fading.len(), 1);
    assert_eq!(state.fading[0].cue, fade_id);
    assert!((state.fading[0].progress - 0.5).abs() < 0.01, "{}", state.fading[0].progress);
    assert_eq!(rig.active(), ["1"], "fade cue is not an active cue");
    rig.run(110);
    assert!(rig.runner.state(rig.now()).fading.is_empty());
}

#[test]
fn stop_all_ends_fade_progress() {
    let target = sound("1", "len5000.wav");
    let f = fade("2", Targets::Cues(vec![target.id]), VolumeAction::FadeOut, Some(1.0));
    let mut rig = Rig::new(vec![target, f]);
    rig.act(Action::Go);
    rig.run(50);
    rig.act(Action::Go);
    rig.run(50);
    rig.act(Action::StopAll);
    assert!(rig.runner.state(rig.now()).fading.is_empty());
}

#[test]
fn running_cue_is_not_triggered_twice() {
    let mut rig = Rig::new(vec![sound("1", "len500.wav")]);
    rig.act(Action::Go);
    rig.run(50);
    rig.act(Action::SetPlayhead(rig.runner.show().cues[0].id));
    rig.act(Action::Go);
    rig.run(50);
    assert_eq!(rig.active(), ["1"]);
    assert!(
        !rig.runner.take_notices().iter().any(|n| matches!(n, Notice::AlreadyRunning { .. })),
        "a GO on a running cue is swallowed silently"
    );
    assert_eq!(rig.playhead(), None, "GO still advances the playhead");
    rig.run(450);
    assert!(rig.active().is_empty());
    rig.act(Action::SetPlayhead(rig.runner.show().cues[0].id));
    rig.act(Action::Go);
    rig.run(50);
    assert_eq!(rig.active(), ["1"], "can be triggered again once it has ended");
}

#[test]
fn waiting_cue_is_not_triggered_twice() {
    let mut c = sound("1", "len500.wav");
    c.pre_wait = 0.2;
    let mut rig = Rig::new(vec![c]);
    rig.act(Action::Go);
    rig.run(50);
    rig.act(Action::SetPlayhead(rig.runner.show().cues[0].id));
    rig.act(Action::Go);
    assert_eq!(rig.runner.state(rig.now()).waiting.len(), 1);
    rig.run(200);
    assert_eq!(rig.active(), ["1"]);
}

#[test]
fn fading_cue_is_not_triggered_twice() {
    let target = sound("1", "len5000.wav");
    let f = fade("2", Targets::Cues(vec![target.id]), VolumeAction::FadeTo, Some(0.2));
    let fade_id = f.id;
    let mut rig = Rig::new(vec![target, f]);
    rig.act(Action::Go);
    rig.run(50);
    rig.act(Action::Go);
    rig.run(100);
    rig.act(Action::SetPlayhead(fade_id));
    rig.act(Action::Go);
    let state = rig.runner.state(rig.now());
    assert!((state.fading[0].progress - 0.5).abs() < 0.01, "fade was not restarted");
}

#[test]
fn fade_cue_ends_with_its_targets() {
    let mut f = fade("2", Targets::All(AllKeyword::All), VolumeAction::FadeTo, Some(1.0));
    if let CueKind::Volume(fc) = &mut f.kind {
        fc.volume_db = Some(-20.0);
    }
    let mut rig = Rig::new(vec![sound("1", "len200.wav"), f]);
    rig.act(Action::Go);
    rig.act(Action::Go);
    rig.run(100);
    assert_eq!(rig.runner.state(rig.now()).fading.len(), 1);
    rig.run(300);
    assert!(rig.runner.state(rig.now()).fading.is_empty(), "nothing left to fade");
    assert!(rig.runner.is_quiet() && !rig.runner.is_lively());
}

#[test]
fn pause_holds_the_cue_and_resume_plays_on() {
    let mut rig = Rig::new(vec![sound("1", "len1000.wav")]);
    let id = id_of(&rig, "1");
    rig.act(Action::Go);
    rig.run(200);
    let level = level_of(&rig, "1");
    rig.act(Action::PauseCue(id));
    let (at, remaining) = (elapsed(&rig, "1"), active_state(&rig, "1").unwrap().remaining.unwrap());
    rig.run(2000);
    let paused = active_state(&rig, "1").expect("a paused cue stays in the list");
    assert!(paused.paused && rig.runner.state(rig.now()).any_paused);
    assert_eq!((paused.elapsed, paused.remaining), (at, Some(remaining)), "time stands still");
    assert_eq!(paused.level_db, level, "keeps its level");
    rig.act(Action::ResumeCue(id));
    rig.run(100);
    assert!((elapsed(&rig, "1") - at - 0.1).abs() < 0.015);
    assert!(!rig.runner.state(rig.now()).any_paused);
    rig.run(650);
    assert_eq!(rig.active(), ["1"], "plays the rest after the pause");
    rig.run(150);
    assert!(rig.active().is_empty());
}

/// A GO or direct start on a paused cue resumes it, whatever its second trigger.
#[test]
fn go_on_a_paused_cue_resumes_it() {
    for second in [SecondTrigger::Ignore, SecondTrigger::Stop, SecondTrigger::Restart, SecondTrigger::FadeOut]
    {
        for direct in [false, true] {
            let mut c = sound("1", "len1000.wav");
            c.second_trigger = second;
            let mut rig = Rig::new(vec![c]);
            let id = id_of(&rig, "1");
            rig.act(Action::Go);
            rig.run(200);
            rig.act(Action::PauseCue(id));
            rig.run(500);
            if direct {
                rig.act(Action::StartCue(id));
            } else {
                rig.act(Action::SetPlayhead(id));
                rig.act(Action::Go);
            }
            rig.run(100);
            let a = active_state(&rig, "1").expect("still running");
            assert!(!a.paused && (a.elapsed - 0.3).abs() < 0.015, "{second:?}, direct {direct}: {a:?}");
        }
    }
}

/// The GO that resumes a paused cue resumes what its GO started with it: the follow cues of its chain.
#[test]
fn go_on_a_paused_cue_resumes_its_chain() {
    let mut post = with_follow(sound("2", "len1000.wav"), FollowWhen::After { secs: 0.3 });
    post.pre_wait = 0.0;
    let mut rig = Rig::new(vec![
        with_follow(sound("1", "len1000.wav"), FollowWhen::Start),
        post,
        sound("3", "len1000.wav"),
        sound("4", "len1000.wav"),
    ]);
    rig.act(Action::Go);
    rig.act(Action::Go);
    rig.run(100);
    rig.act(Action::PauseAll);
    rig.run(500);
    rig.act(Action::SetPlayhead(id_of(&rig, "1")));
    rig.act(Action::Go);
    rig.run(50);
    // The chain is 1, 2 and (0.3 s after 2) 3; the second GO started 4.
    assert_eq!(sorted(rig.active()), ["1", "2", "4"], "4 was started by another GO and stays paused");
    let paused: Vec<bool> = ["1", "2", "4"].iter().map(|n| active_state(&rig, n).unwrap().paused).collect();
    assert_eq!(paused, [false, false, true]);
    rig.run(100);
    assert_eq!(sorted(rig.active()), ["1", "2", "4"], "the follow timer of 2 stood while paused");
    rig.run(100);
    assert_eq!(sorted(rig.active()), ["1", "2", "3", "4"], "and then runs out");
}

/// While some of a cue still plays, a GO on it is its second trigger, not a resume.
#[test]
fn go_on_a_partly_paused_cue_is_its_second_trigger() {
    let mut g = group_of("G", GroupMode::All, vec![sound("a", "len1000.wav"), sound("b", "len1000.wav")]);
    g.second_trigger = SecondTrigger::Stop;
    let mut rig = Rig::new(vec![g]);
    rig.act(Action::Go);
    rig.run(50);
    rig.act(Action::PauseCue(id_of(&rig, "a")));
    rig.act(Action::StartCue(id_of(&rig, "G")));
    rig.run(20);
    assert!(rig.active().is_empty(), "stopped");
}

#[test]
fn pause_holds_a_pre_wait() {
    let mut c = sound("1", "len500.wav");
    c.pre_wait = 0.2;
    let mut rig = Rig::new(vec![c]);
    rig.act(Action::Go);
    rig.run(100);
    rig.act(Action::PauseAll);
    rig.run(1000);
    let waiting = &rig.runner.state(rig.now()).waiting[0];
    assert!(waiting.paused && (waiting.remaining - 0.1).abs() < 0.015, "{waiting:?}");
    assert!(rig.active().is_empty());
    rig.act(Action::ResumeAll);
    rig.run(60);
    assert!(rig.active().is_empty());
    rig.run(60);
    assert_eq!(rig.active(), ["1"]);
}

#[test]
fn a_follow_waits_for_the_resume() {
    let mut rig =
        Rig::new(vec![with_follow(sound("1", "len300.wav"), FollowWhen::End), sound("2", "len300.wav")]);
    rig.act(Action::Go);
    rig.run(100);
    rig.act(Action::TogglePauseAll);
    rig.run(1000);
    assert_eq!(rig.active(), ["1"]);
    rig.act(Action::TogglePauseAll);
    rig.run(250);
    assert_eq!(rig.active(), ["2"]);
}

#[test]
fn stop_fade_and_panic_end_paused_cues_at_once() {
    for action in [Action::StopAll, Action::FadeAll, Action::Panic] {
        let mut c = sound("2", "len1000.wav");
        c.pre_wait = 0.5;
        let mut rig = Rig::new(vec![sound("1", "len1000.wav"), c]);
        rig.act(Action::Go);
        rig.act(Action::Go);
        rig.run(50);
        rig.act(Action::PauseAll);
        rig.run(50);
        rig.act(action);
        rig.run(20);
        let state = rig.runner.state(rig.now());
        assert!(state.active.is_empty() && state.waiting.is_empty(), "{action:?}");
    }
}

#[test]
fn fade_cue_on_a_paused_cue_applies_at_once() {
    let target = sound("1", "len5000.wav");
    let mut to = fade("2", Targets::Cues(vec![target.id]), VolumeAction::FadeTo, Some(2.0));
    if let CueKind::Volume(f) = &mut to.kind {
        f.volume_db = Some(-6.0);
    }
    let stop = fade("3", Targets::Cues(vec![target.id]), VolumeAction::FadeOut, Some(2.0));
    let mut rig = Rig::new(vec![target, to, stop]);
    rig.act(Action::Go);
    rig.run(50);
    rig.act(Action::PauseAll);
    rig.act(Action::Go);
    rig.act(Action::ResumeCue(id_of(&rig, "1")));
    rig.run(50);
    assert!((level_db(&rig) + 6.0).abs() < 0.1, "level set at once: {}", level_db(&rig));
    rig.act(Action::PauseCue(id_of(&rig, "1")));
    rig.act(Action::Go);
    rig.run(20);
    assert!(rig.active().is_empty(), "fade & stop stops at once");
}

#[test]
fn second_trigger_modes() {
    let start = |rig: &mut Rig| {
        let id = id_of(rig, "1");
        rig.act(Action::StartCue(id));
    };
    // Ignore: nothing happens, no warning.
    let mut rig = Rig::new(vec![sound("1", "len1000.wav")]);
    start(&mut rig);
    rig.run(100);
    start(&mut rig);
    rig.run(100);
    assert!((elapsed(&rig, "1") - 0.2).abs() < 0.015);
    assert!(rig.runner.take_notices().iter().all(|n| !matches!(n, Notice::AlreadyRunning { .. })));

    let mut rig = Rig::new(vec![with_second(sound("1", "len1000.wav"), SecondTrigger::Pause)]);
    start(&mut rig);
    rig.run(100);
    start(&mut rig);
    assert!(active_state(&rig, "1").unwrap().paused);
    start(&mut rig);
    assert!(!active_state(&rig, "1").unwrap().paused);

    let mut rig = Rig::new(vec![with_second(sound("1", "len1000.wav"), SecondTrigger::Stop)]);
    start(&mut rig);
    rig.run(100);
    start(&mut rig);
    rig.run(20);
    assert!(rig.active().is_empty());

    let mut c = with_second(sound("1", "len1000.wav"), SecondTrigger::FadeOut);
    if let CueKind::Sound(s) = &mut c.kind {
        s.fade_out = 0.2;
    }
    let mut rig = Rig::new(vec![c]);
    start(&mut rig);
    rig.run(100);
    start(&mut rig);
    rig.run(100);
    assert_eq!(rig.active(), ["1"], "still fading");
    // A third trigger breaks the fade off and starts the cue from the top.
    rig.runner.take_notices();
    start(&mut rig);
    rig.run(20);
    assert!(elapsed(&rig, "1") < 0.05, "from the top");
    rig.run(200);
    assert_eq!(rig.active(), ["1"], "the fade is gone");
    assert!((level_db(&rig) - 0.0).abs() < 0.1, "at full level: {}", level_db(&rig));
    assert_eq!(rig.runner.take_notices(), []);

    let mut rig = Rig::new(vec![with_second(
        vamped("1", "len2000.wav", &[(0.1, 0.3)], &[]),
        SecondTrigger::ExitLoop { exit: ExitLoop::default() },
    )]);
    start(&mut rig);
    rig.run(200);
    assert_eq!(remaining(&rig), None);
    start(&mut rig);
    rig.run(20);
    assert!(remaining(&rig).is_some(), "left the vamp");
}

#[test]
fn release_trigger_fires_the_second_trigger_on_release() {
    let held = |mode| {
        let mut c = with_second(sound("1", "len2000.wav"), mode);
        c.release_trigger = true;
        if let CueKind::Sound(s) = &mut c.kind {
            s.fade_out = 0.2;
        }
        let id = c.id;
        (Rig::new(vec![c]), id)
    };
    // Stop: plays while the key is held.
    let (mut rig, id) = held(SecondTrigger::Stop);
    rig.act(Action::StartCue(id));
    rig.run(100);
    assert_eq!(rig.active(), ["1"]);
    rig.act(Action::ReleaseCue(id));
    rig.run(20);
    assert!(rig.active().is_empty());
    // Releasing a cue that does not run does nothing.
    rig.act(Action::ReleaseCue(id));
    rig.run(20);
    assert!(rig.active().is_empty());

    // Fade out: ends after its fade-out time; a press meanwhile breaks the
    // fade off and starts again.
    let (mut rig, id) = held(SecondTrigger::FadeOut);
    rig.act(Action::StartCue(id));
    rig.run(100);
    rig.act(Action::ReleaseCue(id));
    rig.run(300);
    assert!(rig.active().is_empty(), "faded out");
    rig.act(Action::StartCue(id));
    rig.run(100);
    rig.act(Action::ReleaseCue(id));
    rig.run(100);
    assert_eq!(rig.active(), ["1"], "still fading");
    rig.act(Action::StartCue(id));
    rig.run(300);
    assert_eq!(rig.active(), ["1"], "started again, no fade");
    assert!(elapsed(&rig, "1") < 0.35);

    // Pause: release pauses, the next press (its second trigger) resumes.
    let (mut rig, id) = held(SecondTrigger::Pause);
    rig.act(Action::StartCue(id));
    rig.run(100);
    rig.act(Action::ReleaseCue(id));
    assert!(active_state(&rig, "1").unwrap().paused);
    rig.act(Action::StartCue(id));
    assert!(!active_state(&rig, "1").unwrap().paused);

    // Released during its pre-wait: it never starts.
    let mut c = with_second(sound("1", "len2000.wav"), SecondTrigger::Stop);
    (c.release_trigger, c.pre_wait) = (true, 0.2);
    let id = c.id;
    let mut rig = Rig::new(vec![c]);
    rig.act(Action::StartCue(id));
    rig.run(50);
    rig.act(Action::ReleaseCue(id));
    rig.run(300);
    assert!(rig.active().is_empty(), "the pre-wait was broken off");

    // Without the setting a release does nothing.
    let c = with_second(sound("1", "len2000.wav"), SecondTrigger::Stop);
    let id = c.id;
    let mut rig = Rig::new(vec![c]);
    rig.act(Action::StartCue(id));
    rig.run(100);
    rig.act(Action::ReleaseCue(id));
    rig.run(20);
    assert_eq!(rig.active(), ["1"]);
}

#[test]
fn a_go_on_a_cue_fading_out_starts_it_again() {
    // GO on the playhead after FADE ALL.
    let mut rig = Rig::new(vec![sound("1", "len5000.wav"), sound("2", "len5000.wav")]);
    rig.act(Action::Go);
    rig.run(100);
    rig.act(Action::FadeAll);
    rig.run(100);
    rig.act(Action::SetPlayhead(id_of(&rig, "1")));
    rig.act(Action::Go);
    rig.run(50);
    assert_eq!(rig.active(), ["1"]);
    assert!(elapsed(&rig, "1") < 0.1, "from the top");
    rig.run(1000);
    assert!(level_db(&rig).abs() < 0.1, "the FADE ALL no longer applies: {}", level_db(&rig));

    // The Fade button on a fading cue is no GO: it still only warns.
    let c = sound("1", "len5000.wav");
    let id = c.id;
    let mut rig = Rig::new(vec![c]);
    rig.runner.set_settings(LocalSettings { fade_all: 0.5, ..rig.runner.settings().clone() });
    rig.act(Action::Go);
    rig.run(100);
    rig.act(Action::FadeCue(id));
    rig.run(100);
    rig.act(Action::FadeCue(id));
    assert!(rig.runner.take_notices().contains(&Notice::AlreadyFading { cue: number("1") }));
    rig.run(500);
    assert!(rig.active().is_empty());

    // A repeat cue fading out: the GO starts it anew, as a pass.
    let mut c = with_second(sound("1", "len5000.wav"), SecondTrigger::FadeOut);
    c.repeat = Repeat::Times(3);
    if let CueKind::Sound(s) = &mut c.kind {
        s.fade_out = 0.5;
    }
    let mut rig = Rig::new(vec![c, sound("2", "len200.wav")]);
    rig.act(Action::Go);
    rig.run(100);
    rig.act(Action::Go); // second trigger: fade out
    rig.run(100);
    rig.act(Action::Go); // fading: starts again (pass 2)
    rig.run(50);
    assert_eq!(rig.active(), ["1"]);
    assert!(elapsed(&rig, "1") < 0.1);
    assert_eq!(rig.playhead().as_deref(), Some("1"), "pass 2 of 3");
}

#[test]
fn second_trigger_restart_starts_over_without_the_old_follow() {
    let mut rig = Rig::new(vec![
        with_follow(with_second(sound("1", "len300.wav"), SecondTrigger::Restart), FollowWhen::End),
        sound("2", "len300.wav"),
    ]);
    let id = id_of(&rig, "1");
    rig.act(Action::StartCue(id));
    rig.run(200);
    rig.act(Action::StartCue(id));
    rig.run(50);
    assert!(elapsed(&rig, "1") < 0.07, "started again");
    rig.run(150);
    assert_eq!(rig.active(), ["1"], "the old run's follow is gone");
    rig.run(150);
    assert_eq!(rig.active(), ["2"], "the new run follows");
}

#[test]
fn second_trigger_by_go_on_the_playhead_and_not_by_auto_continue() {
    let mut rig = Rig::new(vec![
        with_follow(sound("0", "len100.wav"), FollowWhen::Start),
        with_second(sound("1", "len1000.wav"), SecondTrigger::Stop),
        sound("2", "len1000.wav"),
    ]);
    let id = id_of(&rig, "1");
    rig.act(Action::StartCue(id));
    rig.run(50);
    rig.act(Action::Go);
    rig.run(50);
    assert_eq!(sorted(rig.active()), ["0", "1"], "a follow does not stop it");
    assert!(rig.runner.take_notices().contains(&Notice::AlreadyRunning { cue: number("1") }));
    rig.act(Action::SetPlayhead(id));
    rig.act(Action::Go);
    rig.run(100);
    assert!(rig.active().is_empty(), "GO on the playhead stops it");
    assert_eq!(rig.playhead().as_deref(), Some("2"), "and the playhead moves on");
}

#[test]
fn a_single_cue_fades_out_as_fade_all_does() {
    let own = |number: &str, fade_out: f64| {
        let mut cue = sound(number, "len5000.wav");
        if let CueKind::Sound(s) = &mut cue.kind {
            (s.fade_out, s.curves.fade_out) = (fade_out, FadeCurve::DECIBEL);
        }
        cue
    };
    let half_way = |fade: &[&dyn Fn(&Rig) -> Action]| {
        let mut rig = Rig::new(vec![own("1", 2.0), own("2", 0.0)]);
        let fade_all_curve = FadeCurve::new(FadeDomain::Decibel, FadeShape::EaseIn);
        let settings = LocalSettings { fade_all: 0.4, fade_all_curve, ..rig.runner.settings().clone() };
        rig.runner.set_settings(settings);
        rig.act(Action::Go);
        rig.act(Action::Go);
        rig.run(100);
        for action in fade {
            let action = action(&rig);
            rig.act(action);
        }
        rig.run(200);
        let floor = rig.runner.show().level_limits.min_db as f32;
        let shares = [level_of(&rig, "1") / floor, level_of(&rig, "2") / floor];
        rig.run(500);
        assert!(rig.active().is_empty());
        shares.map(|share| (share * 20.0).round() / 20.0)
    };
    let each = |number: &'static str| move |rig: &Rig| Action::FadeCue(id_of(rig, number));
    assert_eq!(half_way(&[&each("1"), &each("2")]), [0.25, 0.25], "not as their own fade-outs");
    assert_eq!(half_way(&[&|_| Action::FadeAll]), [0.25, 0.25], "FADE ALL is one fade");
}

#[test]
fn pausing_a_fade_cue_holds_its_fade() {
    let target = sound("1", "len5000.wav");
    let out = fade("2", Targets::Cues(vec![target.id]), VolumeAction::FadeOut, Some(0.4));
    let mut rig = Rig::new(vec![target, out]);
    rig.act(Action::Go);
    rig.run(50);
    rig.act(Action::Go);
    rig.run(200);
    let fade_id = id_of(&rig, "2");
    rig.act(Action::PauseCue(fade_id));
    rig.run(20);
    let level = level_of(&rig, "1");
    rig.run(1000);
    assert_eq!(rig.active(), ["1"], "the target plays on");
    assert!(!active_state(&rig, "1").unwrap().paused);
    assert!((level_of(&rig, "1") - level).abs() < 0.01, "at the level the fade was held at");
    assert!(rig.runner.state(rig.now()).fading[0].paused);
    rig.act(Action::ResumeCue(fade_id));
    rig.run(250);
    assert!(rig.active().is_empty(), "the fade goes on and stops it");
}

#[test]
fn a_second_trigger_on_a_repeat_cue_is_no_pass() {
    let mut cue = with_repeat(sound("1", "len20000.wav"), Repeat::Times(2), SecondTrigger::FadeOut);
    if let CueKind::Sound(s) = &mut cue.kind {
        s.fade_out = 0.2;
    }
    let mut rig = Rig::new(vec![cue, sound("2", "len100.wav")]);
    rig.act(Action::Go);
    rig.run(100);
    rig.act(Action::Go);
    assert_eq!(repeat_state(&rig).map(|r| r.done), Some(1), "the fade-out is no pass");
    assert_eq!(rig.playhead().as_deref(), Some("1"));
    rig.run(400);
    assert!(rig.active().is_empty(), "faded out");
    rig.act(Action::Go);
    rig.run(20);
    assert_eq!(rig.active(), ["1"], "the second pass starts it again");
    assert_eq!(rig.playhead().as_deref(), Some("2"));
}

#[test]
fn start_cue_resumes_a_paused_target_and_leaves_a_running_one() {
    let target = sound("1", "len5000.wav");
    let id = target.id;
    let mut rig = Rig::new(vec![target, start_cue("2", Targets::Cues(vec![id]), None)]);
    rig.act(Action::Go);
    rig.run(50);
    rig.runner.take_notices();
    rig.act(Action::PauseCue(id));
    rig.run(50);
    assert_eq!(paused(&rig), [true]);
    go_on(&mut rig, "2");
    rig.run(20);
    assert_eq!(paused(&rig), [false]);
    assert_eq!(rig.runner.take_notices(), []);
    let elapsed = rig.runner.state(rig.now()).active[0].elapsed;
    go_on(&mut rig, "2");
    rig.run(20);
    let state = rig.runner.state(rig.now());
    assert!(state.active[0].elapsed > elapsed, "plays on, no restart");
    assert_eq!(rig.runner.take_notices(), [Notice::AlreadyRunning { cue: number("1") }]);
}

#[test]
fn consecutive_control_cues_target_the_previous_sound() {
    let mut rig = Rig::new(vec![
        sound("1", "len5000.wav"),
        pause_cue("2", Targets::Previous(PreviousKeyword::Previous), PauseAction::Pause),
        pause_cue("3", Targets::Previous(PreviousKeyword::Previous), PauseAction::Resume),
    ]);

    go_on(&mut rig, "1");
    rig.run(20);
    go_on(&mut rig, "2");
    assert!(active_state(&rig, "1").unwrap().paused);
    go_on(&mut rig, "3");
    assert!(!active_state(&rig, "1").unwrap().paused);
}

#[test]
fn stop_cue_on_a_bus_stops_only_that_bus() {
    let mut other = sound("2", "len5000.wav");
    if let CueKind::Sound(s) = &mut other.kind {
        s.busses = vec![BusSend::new("b")];
    }
    let mut rig = Rig::new(vec![
        with_follow(sound("1", "len5000.wav"), FollowWhen::Start),
        other,
        stop_cue("3", Targets::Bus { bus: "main".into() }),
    ]);
    rig.add_busses(&["b"]);
    rig.act(Action::Go);
    rig.run(50);
    rig.act(Action::Go);
    rig.run(50);
    assert_eq!(rig.active(), ["2"]);
}

/// Cues share a bus if any of theirs is the same, whatever else they go to.
#[test]
fn a_cue_on_several_busses_is_reached_by_each() {
    let on = |number: &str, busses: &[&str]| {
        let busses = busses.iter().map(|bus| BusSend::new(*bus)).collect();
        with_sound(sound(number, "len5000.wav"), |s| s.busses = busses)
    };
    let rig = |last: Cue| {
        let cues = vec![on("1", &["main", "foyer"]), on("2", &["foyer", "side"]), on("3", &["side"]), last];
        let mut rig = Rig::new(cues);
        rig.add_busses(&["foyer", "side", "x"]);
        (0..3).for_each(|_| rig.act(Action::Go));
        rig.run(50);
        rig.act(Action::Go);
        rig
    };
    for (bus, left) in
        [("main", &["2", "3"][..]), ("foyer", &["3"]), ("side", &["1"]), ("x", &["1", "2", "3"])]
    {
        let mut stopped = rig(stop_cue("4", Targets::Bus { bus: bus.into() }));
        stopped.run(50);
        assert_eq!(sorted(stopped.active()), left, "{bus}");
    }

    let paused = rig(pause_cue("4", Targets::Bus { bus: "foyer".into() }, PauseAction::Pause));
    let is_paused = |number: &str| active_state(&paused, number).unwrap().paused;
    assert_eq!(["1", "2", "3"].map(is_paused), [true, true, false]);

    let on_its_busses = |action| OthersEffect { scope: OthersScope::Bus, ..effect(action, 0.05) };
    let mut faded = rig(with_others(on("4", &["x", "main"]), on_its_busses(OthersAction::FadeOut)));
    faded.run(200);
    assert_eq!(sorted(faded.active()), ["2", "3", "4"]);
    let duck = OthersEffect { duck_db: -20.0, ..on_its_busses(OthersAction::Duck) };
    let mut ducked = rig(with_others(on("4", &["side", "x"]), duck));
    ducked.run(200);
    let level = |number: &str| level_of(&ducked, number).round() as i32;
    assert_eq!(["1", "2", "3"].map(level), [0, -20, -20]);
}

#[test]
fn control_cues_without_playing_targets_end_at_once() {
    let target = sound("1", "len5000.wav");
    let id = target.id;
    let reset = ResetCue { targets: Targets::Cues(vec![id]), duration: 2.0 };
    let mut rig = Rig::new(vec![
        target,
        with_follow(pan_cue("2", Targets::Cues(vec![id]), -1.0, 2.0), FollowWhen::End),
        with_follow(rate_cue("3", Targets::Cues(vec![id]), Some(120.0), None, 2.0), FollowWhen::End),
        control("4", CueKind::Reset(reset)),
    ]);
    rig.act(Action::SetPlayhead(cue_id(&rig, "2")));
    rig.act(Action::Go);
    rig.run(20);
    let state = rig.runner.state(rig.now());
    assert!(state.fading.is_empty(), "nothing plays, nothing to move");
    assert!(rig.runner.is_quiet() && !rig.runner.is_lively());
}

#[test]
fn control_cues_on_paused_targets_end_at_once() {
    let target = sound("1", "len5000.wav");
    let id = target.id;
    let mut volume = fade("5", Targets::Cues(vec![id]), VolumeAction::FadeTo, Some(2.0));
    if let CueKind::Volume(v) = &mut volume.kind {
        v.volume_db = Some(-20.0);
    }
    let reset = ResetCue { targets: Targets::Cues(vec![id]), duration: 2.0 };
    let mut rig = Rig::new(vec![
        target,
        with_follow(pan_cue("2", Targets::Cues(vec![id]), -1.0, 2.0), FollowWhen::End),
        with_follow(rate_cue("3", Targets::Cues(vec![id]), Some(120.0), None, 2.0), FollowWhen::End),
        with_follow(control("4", CueKind::Reset(reset)), FollowWhen::End),
        volume,
    ]);
    rig.act(Action::Go);
    rig.run(20);
    rig.act(Action::PauseCue(id));
    rig.act(Action::SetPlayhead(cue_id(&rig, "2")));
    rig.act(Action::Go);
    rig.run(20);
    let state = rig.runner.state(rig.now());
    assert!(state.fading.is_empty(), "a paused voice takes the end value at once");
    assert_eq!(rig.active(), ["1"]);
}

#[test]
fn restart_starts_a_running_cue_from_the_top() {
    let target = sound("1", "len5000.wav");
    let id = target.id;
    let mut rig = Rig::new(vec![target]);
    rig.act(Action::Go);
    rig.run(500);
    rig.act(Action::RestartCue(id));
    rig.run(50);
    assert!(rig.runner.state(rig.now()).active[0].elapsed < 0.1);
}

#[test]
fn a_release_goes_by_the_cue_as_it_was_pressed() {
    let mut cue = with_second(sound("1", "len2000.wav"), SecondTrigger::Stop);
    cue.release_trigger = true;
    let id = cue.id;
    let mut rig = Rig::new(vec![cue.clone()]);
    rig.act(Action::StartCue(id));
    rig.run(50);
    // Edited while it is held: it still ends with the release.
    cue.release_trigger = false;
    rig.runner.set_show(Show { cues: vec![cue.clone()], ..Show::default() });
    rig.act(Action::ReleaseCue(id));
    rig.run(50);
    assert!(rig.active().is_empty());
    // Pressed without it, one it gets meanwhile does not count.
    rig.act(Action::StartCue(id));
    rig.run(50);
    cue.release_trigger = true;
    rig.runner.set_show(Show { cues: vec![cue], ..Show::default() });
    rig.act(Action::ReleaseCue(id));
    rig.run(50);
    assert_eq!(rig.active(), ["1"]);
}

#[test]
fn what_is_gone_is_reported() {
    let mut rig = Rig::new(vec![sound("1", "len2000.wav")]);
    rig.act(Action::StartCue(CueId::new()));
    rig.act(Action::LoadAt(CueId::new(), 0));
    rig.act(Action::OpenPage(jq_show::PageId::new()));
    let notices = rig.runner.take_notices();
    assert_eq!(notices, [Notice::CueGone, Notice::CueGone, Notice::PageGone]);
}

/// With a stretcher the old place is heard for a while longer. The bar went to the new one, back, and there again.
#[test]
fn a_jump_moves_the_bar_once() {
    for (rate, preserve_pitch) in [(100.0, false), (50.0, false), (50.0, true), (150.0, true)] {
        let cue = with_speed(sound("1", "len9000.wav"), rate, preserve_pitch, 0.0);
        let id = cue.id;
        let mut rig = Rig::new(vec![cue]);
        rig.wait_armed(id);
        rig.act(Action::Go);
        rig.run(1000);
        let place = |rig: &Rig| f64::from(rig.runner.state(rig.now()).active[0].progress) * 9.0;
        // The second one comes before the first is heard.
        for (target, wait) in [(6.0, 50), (2.0, 600), (5.0, 600)] {
            rig.runner
                .control(Control::Position { cue: id, to: PositionTo::Absolute { secs: target } }, rig.now());
            let mut last = place(&rig);
            assert!((last - target).abs() < 0.001, "{rate} %: {last} at once");
            for _ in 0..wait / 10 {
                rig.run(10);
                let at = place(&rig);
                // (Clock and engine are up to a block of 10 ms apart here.)
                assert!((-0.016..0.08).contains(&(at - last)), "{rate} %: from {last} to {at}");
                last = at;
            }
        }
        // The times go by what is heard.
        let state = rig.runner.state(rig.now()).active[0].clone();
        let left = (9.0 - rig.runner.snapshot(rig.now()).voices[0].at.secs) / (rate / 100.0);
        assert!((state.remaining.unwrap() - left).abs() < 0.03, "{rate} %: {:?}, {left}", state.remaining);
    }
}

/// Paused before the jump is heard, the bar stays at the new place, and goes on from there.
#[test]
fn a_pause_right_after_a_jump_keeps_the_bar_there() {
    let cue = with_speed(sound("1", "len9000.wav"), 50.0, true, 0.0);
    let id = cue.id;
    let mut rig = Rig::new(vec![cue]);
    rig.wait_armed(id);
    rig.act(Action::Go);
    rig.run(1000);
    rig.runner.control(Control::Position { cue: id, to: PositionTo::Absolute { secs: 6.0 } }, rig.now());
    rig.run(20);
    rig.act(Action::PauseCue(id));
    let place = |rig: &Rig| f64::from(rig.runner.state(rig.now()).active[0].progress) * 9.0;
    for _ in 0..200 {
        rig.run(10);
        assert!((place(&rig) - 6.0).abs() < 0.01, "{}", place(&rig));
    }
    rig.act(Action::ResumeCue(id));
    rig.run(1000);
    assert!((6.3..6.55).contains(&place(&rig)), "{}", place(&rig));
}
