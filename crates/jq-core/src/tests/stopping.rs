//! Fades to a stop, what they leave behind, and stopping cues that move others.

use super::*;

#[test]
fn volume_edit_keeps_fade_out_running() {
    let mut target = sound("1", "len5000.wav");
    if let CueKind::Sound(s) = &mut target.kind {
        s.volume_db = -6.0;
    }
    let f = fade("2", Targets::Cues(vec![target.id]), VolumeAction::FadeOut, Some(0.2));
    let mut rig = Rig::new(vec![target, f]);
    rig.act(Action::Go);
    rig.run(50);
    rig.act(Action::Go);
    rig.run(50);
    edit_sound(&mut rig, "1", |s| s.volume_db = 0.0);
    rig.run(250);
    assert!(rig.active().is_empty());
}

#[test]
fn a_fade_out_to_a_stop_shows_when_it_ends_the_cue() {
    let forever = || with_sound(sound("1", "len5000.wav"), |s| s.loop_mode = Repeat::Forever);
    // Whatever starts it.
    type Start = fn(&mut Rig);
    let started: [(&str, Start); 4] = [
        ("fade", |rig| rig.act(Action::FadeCue(id_of(rig, "1")))),
        ("fade all", |rig| rig.act(Action::FadeAll)),
        ("panic", |rig| rig.act(Action::Panic)),
        ("volume cue or exclusive", |rig| rig.act(Action::Go)),
    ];
    for exclusive in [false, true] {
        for (name, start) in started {
            let target = forever();
            let mut second = match exclusive {
                true => sound("2", "len5000.wav"),
                false => fade("2", Targets::Cues(vec![target.id]), VolumeAction::FadeOut, Some(0.4)),
            };
            if exclusive {
                second.others = Some(effect(OthersAction::FadeOut, 0.4));
            }
            let mut rig = Rig::new(vec![target, second]);
            let mut settings = rig.runner.settings().clone();
            (settings.fade_all, settings.panic_fade) = (0.4, 0.4);
            rig.runner.set_settings(settings);
            rig.act(Action::Go);
            rig.run(100);
            let before = active_state(&rig, "1").unwrap();
            assert_eq!((before.fading_out, before.remaining), (None, None), "{name}");
            start(&mut rig);
            rig.run(100);
            let found = fading_out(&rig, "1");
            assert!(about(found, FadeOut::Stop, 0.3), "{name}: {found:?}");
            rig.run(350);
            assert!(active_state(&rig, "1").is_none(), "{name}: over when it said");
        }
    }
}

#[test]
fn the_time_left_of_a_fade_out_stands_while_paused_and_ends_with_the_file() {
    let target = sound("1", "len1000.wav");
    let out = fade("2", Targets::Cues(vec![target.id]), VolumeAction::FadeOut, Some(0.5));
    let mut rig = Rig::new(vec![target, out]);
    rig.act(Action::Go);
    rig.run(50);
    rig.act(Action::Go);
    rig.run(100);
    // The cue, the volume cue, and both at once.
    let (cue, by) = (id_of(&rig, "1"), id_of(&rig, "2"));
    rig.act(Action::PauseCue(cue));
    rig.run(200);
    assert!(about(fading_out(&rig, "1"), FadeOut::Stop, 0.4), "{:?}", fading_out(&rig, "1"));
    rig.act(Action::PauseCue(by));
    rig.act(Action::ResumeCue(cue));
    rig.run(200);
    assert!(about(fading_out(&rig, "1"), FadeOut::Stop, 0.4), "{:?}", fading_out(&rig, "1"));
    rig.act(Action::ResumeCue(by));
    rig.run(100);
    assert!(about(fading_out(&rig, "1"), FadeOut::Stop, 0.3), "{:?}", fading_out(&rig, "1"));
    // Stopping the volume cue keeps the cue: no word of an end any more.
    rig.act(Action::StopCue(by));
    rig.run(50);
    assert_eq!(active_state(&rig, "1").unwrap().fading_out, None);

    // The file ends before the fade.
    let mut rig = Rig::new(vec![sound("1", "len500.wav")]);
    let mut settings = rig.runner.settings().clone();
    settings.fade_all = 5.0;
    rig.runner.set_settings(settings);
    rig.act(Action::Go);
    rig.run(100);
    rig.act(Action::FadeAll);
    rig.run(100);
    assert!(about(fading_out(&rig, "1"), FadeOut::Stop, 0.3), "{:?}", fading_out(&rig, "1"));
}

#[test]
fn keeping_a_cue_breaks_its_fade_out_off_and_brings_its_level_back() {
    let started: [fn(&mut Rig); 3] = [
        |rig| rig.act(Action::FadeCue(id_of(rig, "1"))),
        |rig| rig.act(Action::Panic),
        // The volume cue.
        |rig| rig.act(Action::Go),
    ];
    for start in started {
        let target = sound("1", "len5000.wav");
        let out = fade("2", Targets::Cues(vec![target.id]), VolumeAction::FadeOut, Some(0.4));
        let mut rig = Rig::new(vec![target, out]);
        let mut settings = rig.runner.settings().clone();
        (settings.fade_all, settings.panic_fade) = (0.4, 0.4);
        rig.runner.set_settings(settings);
        rig.act(Action::Go);
        rig.run(50);
        let id = id_of(&rig, "1");
        // The level a volume cue or remote control set is the one it comes back to.
        rig.runner.control(Control::Volume { cue: id, db: -6.0, fade: 0.0, relative: false }, rig.now());
        rig.run(50);
        start(&mut rig);
        rig.run(200);
        assert!(level_of(&rig, "1") < -6.5, "{}", level_of(&rig, "1"));
        rig.act(Action::KeepCue(id));
        assert_eq!(active_state(&rig, "1").unwrap().fading_out, None);
        rig.run(1000);
        assert_eq!(rig.active(), ["1"]);
        assert!((level_of(&rig, "1") + 6.0).abs() < 0.05, "{}", level_of(&rig, "1"));
        assert!(rig.runner.state(rig.now()).fading.is_empty(), "nothing left to the volume cue");
        // A panic fades it again, as after a GO.
        rig.act(Action::Panic);
        rig.run(100);
        assert_eq!(rig.active(), ["1"]);
    }
}

#[test]
fn keeping_a_paused_cue_leaves_it_paused_and_one_not_fading_alone() {
    let mut rig = Rig::new(vec![sound("1", "len5000.wav")]);
    let id = id_of(&rig, "1");
    rig.act(Action::Go);
    rig.run(50);
    rig.act(Action::KeepCue(id));
    rig.act(Action::FadeCue(id));
    rig.run(200);
    rig.act(Action::PauseCue(id));
    rig.run(50);
    rig.act(Action::KeepCue(id));
    rig.run(50);
    assert!(active_state(&rig, "1").unwrap().paused);
    rig.act(Action::ResumeCue(id));
    rig.run(100);
    assert!(level_of(&rig, "1").abs() < 0.05, "{}", level_of(&rig, "1"));
}

#[test]
fn stopping_a_cue_ends_its_follow_timer() {
    for stop in [Action::StopCue, Action::FadeCue] {
        let mut rig = Rig::new(vec![
            with_follow(sound("1", "len2000.wav"), FollowWhen::After { secs: 0.3 }),
            sound("2", "len500.wav"),
        ]);
        rig.act(Action::Go);
        rig.run(100);
        rig.act(stop(id_of(&rig, "1")));
        rig.run(500);
        assert!(!rig.active().contains(&"2".to_string()));
    }
}

#[test]
fn before_the_fade_out_starts_with_the_end_fade() {
    let song = with_sound(sound("1", "len1000.wav"), |s| (s.end_fade, s.fade_out) = (true, 0.3));
    let mut rig = Rig::new(vec![with_follow(song, FollowWhen::BeforeFadeOut), sound("2", "len500.wav")]);
    rig.act(Action::Go);
    rig.run(680);
    assert_eq!(rig.active(), ["1"]);
    rig.run(40);
    assert_eq!(sorted(rig.active()), ["1", "2"]);

    // Without an end fade it means the end.
    let mut rig = Rig::new(vec![
        with_follow(sound("1", "len300.wav"), FollowWhen::BeforeFadeOut),
        sound("2", "len500.wav"),
    ]);
    rig.act(Action::Go);
    rig.run(280);
    assert_eq!(rig.active(), ["1"]);
    rig.run(40);
    assert_eq!(rig.active(), ["2"]);
}

#[test]
fn reset_leaves_a_cue_fading_out_to_a_stop() {
    let target = sound("1", "len5000.wav");
    let id = target.id;
    let mut rig = Rig::new(vec![target]);
    rig.act(Action::Go);
    rig.run(20);
    rig.runner.take_notices();
    rig.act(Action::FadeCue(id));
    rig.runner.control(Control::Reset { cue: id, fade: 0.0 }, rig.now());
    assert_eq!(
        rig.runner.take_notices(),
        [Notice::FadingNoEffect { cue: number("1"), ignores: FadingIgnores::Reset }]
    );
    rig.run(5200);
    assert!(rig.active().is_empty());
}

#[test]
fn fade_to_on_a_cue_fading_out_warns_and_leaves_it() {
    let target = sound("1", "len5000.wav");
    let id = target.id;
    let mut up = fade("2", Targets::Cues(vec![id]), VolumeAction::FadeTo, Some(0.1));
    if let CueKind::Volume(f) = &mut up.kind {
        f.volume_db = Some(0.0);
    }
    let mut everything = fade("3", Targets::All(AllKeyword::All), VolumeAction::FadeTo, Some(0.1));
    if let CueKind::Volume(f) = &mut everything.kind {
        f.volume_db = Some(0.0);
    }
    let mut rig = Rig::new(vec![target, up, everything]);
    rig.act(Action::Go);
    rig.run(20);
    rig.runner.take_notices();
    rig.act(Action::FadeCue(id));
    rig.act(Action::Go);
    assert_eq!(
        rig.runner.take_notices(),
        [Notice::FadingNoEffect { cue: number("1"), ignores: FadingIgnores::FadeToLevel }]
    );
    rig.act(Action::Go);
    assert_eq!(rig.runner.take_notices(), [], "all running cues: no warning");
    rig.run(5200);
    assert!(rig.active().is_empty(), "the fade out went on");
}

#[test]
fn stopping_a_wait_cue_ends_it() {
    for stop in [Action::StopCue, Action::FadeCue] {
        let waiting = with_follow(wait("a", 5.0), FollowWhen::End);
        let group = group_of("1", GroupMode::Sequence, vec![waiting, sound("b", "len500.wav")]);
        for target in [group.id, group_cues(&group)[0].id] {
            let mut rig = Rig::new(vec![group.clone()]);
            rig.act(Action::Go);
            rig.run(100);
            assert_eq!(rig.runner.state(rig.now()).fading.len(), 1);
            rig.act(stop(target));
            let state = rig.runner.state(rig.now());
            assert!(state.fading.is_empty() && state.following.is_empty(), "{state:?}");
            // Started again, it runs from the top.
            rig.act(Action::StartCue(group.id));
            rig.run(100);
            assert!((rig.runner.state(rig.now()).fading[0].elapsed - 0.1).abs() < 0.02);
        }
    }
}

/// A sound cue "1" and `cue` aimed at it, both started; `cue` is stopped
/// after `ms` of its time.
fn stopped_after(cue: impl Fn(CueId) -> Cue, ms: u64) -> Rig {
    let target = sound("1", "len9000.wav");
    let cue = with_follow(cue(target.id), FollowWhen::End);
    let id = cue.id;
    let mut rig = Rig::new(vec![target, cue, sound("3", "len9000.wav")]);
    rig.act(Action::Go);
    rig.run(50);
    rig.act(Action::Go);
    rig.run(ms);
    rig.act(Action::StopCue(id));
    let state = rig.runner.state(rig.now());
    assert!(state.fading.is_empty() && state.following.is_empty(), "the cue is over: {state:?}");
    rig
}

#[test]
fn stopping_a_volume_cue_holds_the_level() {
    let down = |target| {
        let mut f = fade("2", Targets::Cues(vec![target]), VolumeAction::FadeTo, Some(1.0));
        if let CueKind::Volume(v) = &mut f.kind {
            (v.volume_db, v.curve) = (Some(-40.0), FadeCurve::DECIBEL);
        }
        f
    };
    let mut rig = stopped_after(down, 500);
    rig.run(20);
    let held = level_of(&rig, "1");
    assert!((held + 20.0).abs() < 0.5, "halfway: {held}");
    rig.run(2000);
    assert_eq!(rig.active(), ["1"]);
    assert!((level_of(&rig, "1") - held).abs() < 0.01);
    // A step counts from the level held.
    let step = rig.runner.settings().volume_step_db;
    rig.act(Action::VolumeUp(id_of(&rig, "1")));
    rig.run(100);
    assert!((level_of(&rig, "1") - held - step as f32).abs() < 0.05, "{}", level_of(&rig, "1"));
}

#[test]
fn stopping_a_fade_out_keeps_the_cue_running_where_it_is() {
    let out = |target| fade("2", Targets::Cues(vec![target]), VolumeAction::FadeOut, Some(0.4));
    let mut rig = stopped_after(out, 200);
    rig.run(20);
    let held = level_of(&rig, "1");
    rig.run(1000);
    assert_eq!(rig.active(), ["1"]);
    assert!((level_of(&rig, "1") - held).abs() < 0.01);
    // No longer on its way to a stop: a reset brings it back.
    rig.runner.control(Control::Reset { cue: id_of(&rig, "1"), fade: 0.0 }, rig.now());
    rig.run(100);
    assert!(level_of(&rig, "1").abs() < 0.01);
}

#[test]
fn stopping_a_pan_rate_or_reset_cue_holds_the_value() {
    let mut rig = stopped_after(|t| pan_cue("2", Targets::Cues(vec![t]), -1.0, 1.0), 500);
    rig.run(1000);
    let pan = active_state(&rig, "1").unwrap().pan;
    assert!((pan + 0.5).abs() < 0.02, "{pan}");
    rig.act(Action::PanLeft(id_of(&rig, "1")));
    rig.run(100);
    let step = rig.runner.settings().pan_step as f32;
    assert!((active_state(&rig, "1").unwrap().pan - pan + step).abs() < 0.01);

    let mut rig = stopped_after(|t| rate_cue("2", Targets::Cues(vec![t]), Some(140.0), None, 1.0), 500);
    rig.run(500);
    let state = active_state(&rig, "1").unwrap();
    assert!((state.rate - 120.0).abs() < 3.0 && state.transpose == 0.0, "{state:?}");
    rig.act(Action::RateUp(id_of(&rig, "1")));
    rig.run(100);
    let step = rig.runner.settings().rate_step as f32;
    assert!((active_state(&rig, "1").unwrap().rate - state.rate - step).abs() < 0.05);

    let reset = |t| control("2", CueKind::Reset(ResetCue { targets: Targets::Cues(vec![t]), duration: 1.0 }));
    let target = sound("1", "len9000.wav");
    let (id, cue) = (target.id, reset(target.id));
    let reset_id = cue.id;
    let mut rig = Rig::new(vec![target, cue]);
    rig.act(Action::Go);
    rig.run(20);
    rig.runner.control(Control::Pan { cue: id, pan: 1.0, fade: 0.0, relative: false }, rig.now());
    rig.run(100);
    rig.act(Action::Go);
    rig.run(500);
    rig.act(Action::StopCue(reset_id));
    rig.run(1000);
    let state = active_state(&rig, "1").unwrap();
    assert!((state.pan - 0.5).abs() < 0.02 && state.level_db.abs() < 0.01, "{state:?}");
}

#[test]
fn moves_taken_over_by_newer_cues_end_and_keep_what_follows() {
    let target = sound("1", "len9000.wav");
    let hit = || Targets::Cues(vec![target.id]);
    let level = |number: &str, secs: f64| {
        let mut cue = fade(number, hit(), VolumeAction::FadeTo, Some(secs));
        if let CueKind::Volume(v) = &mut cue.kind {
            v.volume_db = Some(-20.0);
        }
        cue
    };
    let fading = |rig: &Rig| -> Vec<String> {
        let state = rig.runner.state(rig.now());
        state.fading.iter().map(|f| rig.runner.show().cue(f.cue).unwrap().number.clone()).collect()
    };
    let start = |rig: &mut Rig, number: &str| {
        rig.act(Action::StartCue(id_of(rig, number)));
        rig.run(50);
    };
    let reset = control("reset", CueKind::Reset(ResetCue { targets: hit(), duration: 0.3 }));
    let mut rig = Rig::new(vec![
        target.clone(),
        with_follow(level("down", 1.0), FollowWhen::End),
        sound("next", "len9000.wav"),
        pan_cue("pan", hit(), -1.0, 1.0),
        rate_cue("rate", hit(), Some(120.0), None, 1.0),
        level("newer", 1.0),
        reset,
    ]);
    for number in ["1", "down", "pan", "rate"] {
        start(&mut rig, number);
    }
    assert_eq!(fading(&rig), ["down", "pan", "rate"]);
    start(&mut rig, "newer");
    assert_eq!(fading(&rig), ["pan", "rate", "newer"], "only the older volume cue ends");
    start(&mut rig, "reset");
    assert_eq!(fading(&rig), ["reset"], "a reset takes over everything");
    rig.run(600);
    assert_eq!(rig.active(), ["1"], "what follows does not come early");
    assert!(level_of(&rig, "1").abs() < 0.1);
    rig.run(300);
    assert_eq!(rig.active(), ["1", "next"], "but when the fade would have ended");
}

#[test]
fn a_fade_goes_on_while_it_still_moves_something() {
    let (a, b) = (with_follow(sound("a", "len9000.wav"), FollowWhen::Start), sound("b", "len9000.wav"));
    let a_id = a.id;
    let down = fade("down", Targets::All(AllKeyword::All), VolumeAction::FadeTo, Some(1.0));
    let down_id = down.id;
    let mut rig = Rig::new(vec![a, b, down]);
    rig.act(Action::Go);
    rig.run(50);
    rig.act(Action::Go);
    rig.run(100);
    rig.runner.control(Control::Reset { cue: a_id, fade: 0.1 }, rig.now());
    rig.run(50);
    assert_eq!(rig.runner.state(rig.now()).fading[0].cue, down_id, "b still fades");
}

#[test]
fn stopping_a_fade_leaves_a_newer_one_alone() {
    let target = sound("1", "len9000.wav");
    let mut down = fade("2", Targets::Cues(vec![target.id]), VolumeAction::FadeTo, Some(2.0));
    if let CueKind::Volume(v) = &mut down.kind {
        v.volume_db = Some(-20.0);
    }
    let (id, down_id) = (target.id, down.id);
    let mut rig = Rig::new(vec![target, down]);
    rig.runner.set_settings(LocalSettings { fade_all: 0.3, ..rig.runner.settings().clone() });
    rig.act(Action::Go);
    rig.act(Action::Go);
    rig.run(100);
    rig.act(Action::FadeCue(id));
    rig.run(50);
    rig.act(Action::StopCue(down_id));
    rig.run(400);
    assert!(rig.active().is_empty(), "the fade to a stop goes on");
}

/// The stop's short blend is no reason to leave the cue out.
#[test]
fn a_cue_stopped_and_started_in_one_chain_plays_from_its_start() {
    let music = sound("A", "len9000.wav");
    let id = music.id;
    let hit = || Targets::Cues(vec![id]);
    let all = Targets::All(AllKeyword::All);
    let start = control("3", CueKind::StartStop(StartStopCue::new(hit(), StartStopAction::Start)));
    let to = go_to("3", Some(id), true);
    for (stopped, last) in [(hit(), start.clone()), (hit(), to.clone()), (all.clone(), start), (all, to)] {
        let stop = with_follow(stop_cue("2", stopped), FollowWhen::Start);
        let mut rig = Rig::new(vec![music.clone(), stop, last]);
        rig.act(Action::Go);
        rig.run(1000);
        rig.act(Action::Go);
        rig.run(500);
        assert_eq!(rig.active(), ["A"]);
        let position = active_state(&rig, "A").unwrap().elapsed;
        assert!((position - 0.5).abs() < 0.05, "{position}");
    }
}

/// The fade is over when its cue is, though the engine may tell of that a little later.
#[test]
fn a_cue_faded_out_starts_again_right_after_the_fade() {
    for ms in 0..20 {
        let music = sound("A", "len9000.wav");
        let id = music.id;
        let out = fade("2", Targets::Cues(vec![id]), VolumeAction::FadeOut, Some(0.4));
        let last = control(
            "3",
            CueKind::StartStop(StartStopCue::new(Targets::Cues(vec![id]), StartStopAction::Start)),
        );
        let mut rig = Rig::new(vec![music, with_follow(out, FollowWhen::End), last]);
        rig.act(Action::Go);
        rig.run(1000);
        rig.act(Action::Go);
        // (The callbacks come that much later.)
        rig.ms += ms;
        rig.run(900);
        let refused = |notice: &Notice| matches!(notice, Notice::AlreadyRunning { .. });
        assert!(!rig.runner.take_notices().iter().any(refused), "{ms}");
        let position = active_state(&rig, "A").unwrap().elapsed;
        assert!((position - 0.5).abs() < 0.05, "{ms}: {position}");
    }
}
