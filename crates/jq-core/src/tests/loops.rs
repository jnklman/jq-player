//! Where a cue is in its file: loops and vamps, leaving them, jumps, parts, and the progress shown.

use super::*;

#[test]
fn loop_times_reports_remaining_over_all_passes() {
    let mut c = sound("1", "len1000.wav");
    if let CueKind::Sound(s) = &mut c.kind {
        s.loop_mode = Repeat::Times(3);
    }
    let mut rig = Rig::new(vec![c]);
    rig.act(Action::Go);
    rig.run(500);
    let a = &rig.runner.state(rig.now()).active[0];
    assert!((a.remaining.unwrap() - 2.5).abs() < 0.02, "three passes in all: {:?}", a.remaining);
    assert_eq!(a.pass, Some(PassState { pass: 1, count: Some(3), vamp: None }));
    rig.run(1000);
    assert_eq!(active_state(&rig, "1").unwrap().pass.map(|p| p.pass), Some(2));
    rig.run(1400);
    assert_eq!(rig.active(), ["1"], "still in the third pass");
    rig.run(200);
    assert!(rig.active().is_empty());
}

#[test]
fn a_loop_gap_counts_between_the_passes() {
    // 0.5 s of silence after each pass, or the next pass 0.25 s early.
    for (delay, total) in [(0.5, 2.5), (-0.25, 1.75)] {
        let mut c = counted("1", 2);
        if let CueKind::Sound(s) = &mut c.kind {
            s.loop_gap = delay;
        }
        let mut rig = Rig::new(vec![c]);
        rig.act(Action::Go);
        rig.run(500);
        let a = &rig.runner.state(rig.now()).active[0];
        assert!((a.remaining.unwrap() - (total - 0.5)).abs() < 0.02, "{delay}: {:?}", a.remaining);
        rig.run(((total - 0.5) * 1000.0) as u64 - 100);
        assert_eq!(rig.active(), ["1"], "{delay}: still playing");
        rig.run(200);
        assert!(rig.active().is_empty(), "{delay}: ended");
    }
}

#[test]
fn the_silence_between_passes_counts_down() {
    let mut c = counted("1", 2);
    if let CueKind::Sound(s) = &mut c.kind {
        s.loop_gap = 0.5;
    }
    let mut rig = Rig::new(vec![c]);
    rig.act(Action::Go);
    rig.run(900);
    assert_eq!(rig.runner.state(rig.now()).active[0].loop_gap, None, "still the first pass");
    rig.run(300);
    let a = &rig.runner.state(rig.now()).active[0];
    let gap = a.loop_gap.expect("in the silence");
    assert!((gap.remaining - 0.3).abs() < 0.03, "{gap:?}");
    assert!((gap.progress - 0.4).abs() < 0.06, "{gap:?}");
    assert_eq!(a.pass.map(|p| p.pass), Some(1), "the next pass is still to come");
    rig.run(400);
    let a = &rig.runner.state(rig.now()).active[0];
    assert_eq!((a.loop_gap, a.pass.map(|p| p.pass)), (None, Some(2)));
}

#[test]
fn a_jump_back_on_the_last_pass_of_a_counted_loop_stays_on_it() {
    let mut c = sound("1", "len1000.wav");
    let id = c.id;
    if let CueKind::Sound(s) = &mut c.kind {
        s.loop_mode = Repeat::Times(3);
    }
    let mut rig = Rig::new(vec![c]);
    let mut settings = rig.runner.settings().clone();
    settings.jump_back = 0.25;
    rig.runner.set_settings(settings);
    rig.act(Action::Go);
    rig.run(2500);
    rig.act(Action::JumpBack(id));
    rig.run(100);
    let a = active_state(&rig, "1").unwrap();
    assert_eq!(a.pass.map(|p| p.pass), Some(3), "still the last pass");
    assert!((a.remaining.unwrap() - 0.65).abs() < 0.05, "{:?}", a.remaining);
    rig.run(700);
    assert!(rig.active().is_empty(), "ends as shown, not three passes later");
}

#[test]
fn vamp_pass_counts_up_without_an_end() {
    let mut c = sound("1", "len5000.wav");
    if let CueKind::Sound(s) = &mut c.kind {
        s.vamps = vec![Vamp { start: 1.0, end: 1.5 }, Vamp { start: 2.0, end: 3.0 }];
    }
    let mut rig = Rig::new(vec![c]);
    rig.act(Action::Go);
    rig.run(500);
    assert_eq!(active_state(&rig, "1").unwrap().pass, None, "not in a vamp yet");
    rig.run(1300);
    assert_eq!(
        active_state(&rig, "1").unwrap().pass,
        Some(PassState { pass: 2, count: None, vamp: Some(1) })
    );
}

#[test]
fn exit_loop_cue_releases_vamps_one_after_the_other() {
    let song = vamped("1", "len500.wav", &[(0.1, 0.2), (0.3, 0.4)], &[]);
    let id = song.id;
    let mut rig =
        Rig::new(vec![song, exit_loop("2", id, ExitMode::LoopEnd), exit_loop("3", id, ExitMode::LoopEnd)]);
    rig.wait_armed(id);
    rig.act(Action::Go);
    rig.run(1000);
    assert_eq!(rig.active(), ["1"], "vamps until left");
    assert!(rig.runner.state(rig.now()).active[0].looping);
    assert_eq!(remaining(&rig), None);

    rig.act(Action::Go);
    rig.run(1000);
    assert_eq!(rig.active(), ["1"], "held in vamp 2");
    assert_eq!(remaining(&rig), None);

    rig.act(Action::Go);
    rig.run(20);
    let left = remaining(&rig).expect("known once all vamps are released");
    assert!(left > 0.0 && left <= 0.2, "{left}");
    rig.run(200);
    assert!(rig.active().is_empty());
    assert!(rig.runner.take_notices().is_empty());
}

#[test]
fn exit_loop_immediate_and_at_mark_leave_early() {
    for (mode, max_ms) in [(ExitMode::Immediate, 120), (ExitMode::NextMark, 220)] {
        // Vamp 0.1–0.4 s, marks every 0.1 s; the rest after the vamp is 0.1 s.
        let song = vamped("1", "len500.wav", &[(0.1, 0.4)], &[0.1, 0.2, 0.3]);
        let id = song.id;
        let mut rig = Rig::new(vec![song, exit_loop("2", id, mode)]);
        rig.act(Action::Go);
        rig.run(150);
        rig.act(Action::Go);
        rig.run(max_ms);
        assert!(rig.active().is_empty(), "{mode:?} still running");
    }
}

#[test]
fn exit_loop_without_running_target_succeeds_and_follows() {
    let song = vamped("1", "len500.wav", &[(0.1, 0.2)], &[]);
    let id = song.id;
    let mut rig = Rig::new(vec![
        song,
        with_follow(exit_loop("2", id, ExitMode::LoopEnd), FollowWhen::End),
        sound("3", "len300.wav"),
    ]);
    rig.act(Action::SetPlayhead(rig.runner.show().cues[1].id));
    rig.wait_armed(rig.runner.show().cues[2].id);
    rig.act(Action::Go);
    rig.run(20);
    assert_eq!(rig.active(), ["3"]);
    assert!(rig.runner.take_notices().is_empty());
}

#[test]
fn endless_loop_can_be_left() {
    let mut song = sound("1", "len200.wav");
    if let CueKind::Sound(s) = &mut song.kind {
        s.loop_mode = Repeat::Forever;
    }
    let id = song.id;
    let mut rig = Rig::new(vec![song, exit_loop("2", id, ExitMode::LoopEnd)]);
    rig.act(Action::Go);
    rig.run(1000);
    assert_eq!(rig.active(), ["1"]);
    rig.act(Action::Go);
    rig.run(300);
    assert!(rig.active().is_empty());
}

#[test]
fn exit_loop_ends_a_counted_loop_after_the_pass_it_is_on() {
    let song = counted("1", 5);
    let id = song.id;
    let mut rig = Rig::new(vec![song, exit_loop("2", id, ExitMode::LoopEnd)]);
    rig.act(Action::Go);
    rig.run(1300);
    let a = active_state(&rig, "1").unwrap();
    assert_eq!(a.pass, Some(PassState { pass: 2, count: Some(5), vamp: None }));
    assert!((a.remaining.unwrap() - 3.7).abs() < 0.03, "{:?}", a.remaining);
    rig.act(Action::Go);
    rig.run(100);
    let a = active_state(&rig, "1").unwrap();
    assert_eq!(a.pass, Some(PassState { pass: 2, count: Some(2), vamp: None }), "now the last pass");
    assert!((a.remaining.unwrap() - 0.6).abs() < 0.03, "{:?}", a.remaining);
    assert!((a.progress - 0.4).abs() < 0.02, "{}", a.progress);
    rig.run(550);
    assert_eq!(rig.active(), ["1"], "the pass plays to its end");
    rig.run(100);
    assert!(rig.active().is_empty(), "not three passes later");
}

#[test]
fn a_counted_loop_left_early_follows_at_its_new_end() {
    // The next cue follows at the end.
    let song = with_follow(counted("1", 5), FollowWhen::End);
    let id = song.id;
    let mut rig = Rig::new(vec![song, sound("2", "len500.wav")]);
    rig.act(Action::Go);
    rig.run(1300);
    rig.act(Action::ExitLoopCue(id));
    rig.run(100);
    let follow = rig.runner.state(rig.now()).following;
    assert_eq!(follow.len(), 1);
    assert!((follow[0].remaining.unwrap() - 0.6).abs() < 0.03, "{follow:?}");
    rig.run(550);
    assert_eq!(rig.active(), ["1"]);
    rig.run(100);
    assert_eq!(rig.active(), ["2"]);

    // Before the end: the near end comes on the pass that is now the last.
    let song = with_follow(counted("1", 5), FollowWhen::BeforeEnd { secs: 0.2 });
    let id = song.id;
    let mut rig = Rig::new(vec![song, sound("2", "len500.wav")]);
    rig.act(Action::Go);
    rig.run(1300);
    rig.act(Action::ExitLoopCue(id));
    rig.run(100);
    let follow = rig.runner.state(rig.now()).following;
    assert!((follow[0].remaining.unwrap() - 0.4).abs() < 0.03, "{follow:?}");
    rig.run(350);
    assert_eq!(rig.active(), ["1"]);
    rig.run(100);
    assert_eq!(sorted(rig.active()), ["1", "2"]);
}

#[test]
fn the_loop_exit_of_a_counted_loop_waits_for_the_end_of_its_pass() {
    let song = counted("1", 5);
    let id = song.id;
    let mut rig = Rig::new(vec![
        song,
        with_loop_exit(exit_loop("2", id, ExitMode::LoopEnd), None),
        sound("3", "len500.wav"),
    ]);
    rig.act(Action::Go);
    rig.run(1300);
    rig.act(Action::Go);
    rig.run(650);
    assert_eq!(rig.active(), ["1"], "not at the exit");
    rig.run(100);
    assert_eq!(rig.active(), ["3"], "at the end of the pass, when the cue ends");
}

#[test]
fn exit_loop_on_the_last_pass_of_a_counted_loop_leaves_nothing() {
    let song = counted("1", 3);
    let id = song.id;
    let mut rig = Rig::new(vec![
        song,
        with_loop_exit(exit_loop("2", id, ExitMode::Immediate), None),
        sound("3", "len2000.wav"),
    ]);
    rig.act(Action::Go);
    rig.run(2300);
    rig.act(Action::Go);
    rig.run(20);
    assert_eq!(sorted(rig.active()), ["1", "3"], "nothing to leave: the chain goes on at once");
    let a = active_state(&rig, "1").unwrap();
    assert_eq!(a.pass, Some(PassState { pass: 3, count: Some(3), vamp: None }));
    assert!((a.remaining.unwrap() - 0.68).abs() < 0.03, "{:?}", a.remaining);
    rig.run(650);
    assert_eq!(sorted(rig.active()), ["1", "3"], "the pass plays on");
    rig.run(50);
    assert_eq!(rig.active(), ["3"]);
}

#[test]
fn a_jump_back_holds_a_counted_loop_left_early_again() {
    let song = counted("1", 5);
    let id = song.id;
    let mut rig = Rig::new(vec![song]);
    let mut settings = rig.runner.settings().clone();
    (settings.jump_back, settings.jump_forward) = (0.5, 0.25);
    rig.runner.set_settings(settings);
    rig.act(Action::Go);
    rig.run(1300);
    rig.act(Action::ExitLoopCue(id));
    rig.run(100);
    // Forward the exit stays.
    rig.act(Action::JumpForward(id));
    rig.run(20);
    let a = active_state(&rig, "1").unwrap();
    assert_eq!(a.pass, Some(PassState { pass: 2, count: Some(2), vamp: None }));
    assert!((a.remaining.unwrap() - 0.33).abs() < 0.03, "{:?}", a.remaining);
    // Back the loop holds again, on the pass it is on.
    rig.act(Action::JumpBack(id));
    rig.run(20);
    let a = active_state(&rig, "1").unwrap();
    assert_eq!(a.pass, Some(PassState { pass: 2, count: Some(5), vamp: None }));
    assert!((a.remaining.unwrap() - 3.81).abs() < 0.05, "{:?}", a.remaining);
    rig.run(3760);
    assert_eq!(rig.active(), ["1"], "the passes it had left");
    rig.run(80);
    assert!(rig.active().is_empty(), "ends as shown");
}

#[test]
fn jumps_move_within_the_running_cue() {
    let cue = sound("1", "len2000.wav");
    let id = cue.id;
    let mut rig = Rig::new(vec![cue]);
    let mut settings = rig.runner.settings().clone();
    (settings.jump_back, settings.jump_forward, settings.jump_end) = (0.25, 0.5, 0.5);
    rig.runner.set_settings(settings);
    rig.act(Action::Go);
    rig.run(100);
    rig.act(Action::JumpEnd(id));
    rig.run(20);
    let left = remaining(&rig).unwrap();
    assert!((left - 0.48).abs() < 0.05, "{left}");
    rig.act(Action::JumpBack(id));
    rig.run(20);
    let left = remaining(&rig).unwrap();
    assert!((left - 0.71).abs() < 0.06, "{left}");
    rig.act(Action::JumpForward(id));
    rig.act(Action::JumpForward(id));
    rig.run(20);
    assert!(rig.active().is_empty(), "jumped past the end");
}

#[test]
fn jump_over_a_vamp_counts_as_left() {
    let song = vamped("1", "len3000.wav", &[(0.2, 0.4)], &[]);
    let id = song.id;
    let mut rig = Rig::new(vec![song]);
    let mut settings = rig.runner.settings().clone();
    settings.jump_end = 0.5;
    rig.runner.set_settings(settings);
    rig.act(Action::Go);
    rig.run(500);
    assert_eq!(remaining(&rig), None);
    rig.act(Action::JumpEnd(id));
    rig.run(20);
    assert!(remaining(&rig).is_some());
    rig.run(10_000);
    assert!(rig.active().is_empty());
}

#[test]
fn exit_loop_cue_can_leave_all_vamps_at_once() {
    let song = vamped("1", "len3000.wav", &[(0.1, 0.3), (0.5, 0.7)], &[]);
    let id = song.id;
    let mut d = exit_loop("2", id, ExitMode::LoopEnd);
    if let CueKind::ExitLoop(d) = &mut d.kind {
        d.exit.level = LoopLevel::All;
    }
    let mut rig = Rig::new(vec![song, d]);
    rig.act(Action::Go);
    rig.run(200);
    rig.act(Action::Go);
    rig.run(500);
    assert!(remaining(&rig).is_some(), "out of both vamps");
    rig.run(2400);
    assert!(rig.active().is_empty());
}

#[test]
fn a_jump_past_the_point_while_paused_starts_on_resume() {
    let mut rig = Rig::new(vec![
        with_follow(sound("1", "len3000.wav"), FollowWhen::BeforeEnd { secs: 0.5 }),
        sound("2", "len500.wav"),
    ]);
    rig.runner.set_settings(LocalSettings { go_lockout: 0.0, jump_end: 0.2, ..LocalSettings::default() });
    let first = id_of(&rig, "1");
    rig.act(Action::Go);
    rig.run(100);
    rig.act(Action::PauseCue(first));
    rig.run(50);
    rig.act(Action::JumpEnd(first));
    rig.run(500);
    assert_eq!(rig.active(), ["1"]);
    rig.act(Action::ResumeCue(first));
    rig.run(20);
    assert_eq!(sorted(rig.active()), ["1", "2"]);
}

#[test]
fn the_loop_exit_starts_the_next_cue_when_the_vamp_is_left() {
    let song = vamped("1", "len1000.wav", &[(0.1, 0.4)], &[]);
    let id = song.id;
    let mut rig = Rig::new(vec![
        song,
        with_loop_exit(exit_loop("2", id, ExitMode::LoopEnd), None),
        sound("3", "len500.wav"),
        sound("4", "len500.wav"),
    ]);
    rig.act(Action::Go);
    rig.run(150);
    rig.act(Action::Go);
    assert_eq!(rig.playhead().as_deref(), Some("4"));
    rig.run(200);
    assert_eq!(rig.active(), ["1"], "not at the exit");
    rig.run(70);
    assert_eq!(sorted(rig.active()), ["1", "3"], "at the end of the vamp's pass");
    let notices = rig.runner.take_notices();
    assert!(notices.iter().all(|n| matches!(n, Notice::NotPreloaded { .. })), "{notices:?}");
}

#[test]
fn the_loop_exit_without_a_running_target_goes_on_at_once() {
    let song = vamped("1", "len1000.wav", &[(0.1, 0.4)], &[]);
    let id = song.id;
    let mut rig = Rig::new(vec![
        song,
        with_loop_exit(exit_loop("2", id, ExitMode::LoopEnd), None),
        sound("3", "len500.wav"),
    ]);
    rig.act(Action::SetPlayhead(id_of(&rig, "2")));
    rig.act(Action::Go);
    rig.run(10);
    assert_eq!(rig.active(), ["3"]);
}

#[test]
fn the_loop_exit_waits_for_the_chosen_cue_or_the_first() {
    // Two vamps in the target group: 1a is out at 200 ms, 1b at 500 ms.
    for (of, at_ms) in [(Some("1b"), 500), (None, 200), (Some("2"), 200)] {
        let group = group_of(
            "1",
            GroupMode::All,
            vec![
                vamped("1a", "len1000.wav", &[(0.1, 0.2)], &[]),
                vamped("1b", "len1000.wav", &[(0.1, 0.5)], &[]),
            ],
        );
        let target = group.id;
        let mut rig =
            Rig::new(vec![group, exit_loop("2", target, ExitMode::LoopEnd), sound("3", "len500.wav")]);
        let exit_cue = id_of(&rig, "2");
        let of = of.map(|number| id_of(&rig, number));
        let mut show = rig.runner.show().clone();
        if let Some(c) = show.cue_mut(exit_cue) {
            c.follow = Follow::new(FollowWhen::LoopExit { of });
        }
        rig.runner.set_show(show);
        let next = id_of(&rig, "3");
        let started = |rig: &Rig| rig.runner.state(rig.now()).active.iter().any(|a| a.cue == next);
        rig.act(Action::Go);
        rig.run(150);
        rig.act(Action::Go);
        rig.run(at_ms - 170);
        assert!(!started(&rig), "{of:?}");
        rig.run(40);
        assert!(started(&rig), "{of:?}");
    }
}

#[test]
fn a_loop_exit_with_stop_ends_the_cue_there() {
    let mut song = vamped("1", "len1000.wav", &[(0.1, 0.3)], &[]);
    song.second_trigger = SecondTrigger::ExitLoop {
        exit: ExitLoop { mode: ExitMode::LoopEnd, stop: true, ..Default::default() },
    };
    let id = song.id;
    let mut rig = Rig::new(vec![song]);
    rig.act(Action::Go);
    rig.run(150);
    rig.act(Action::StartCue(id));
    rig.run(140);
    assert_eq!(rig.active(), ["1"]);
    rig.run(40);
    assert!(rig.active().is_empty(), "ended at the exit (300 ms) plus the stop blend");
}

#[test]
fn following_is_unknown_at_an_open_vamp_and_empty_after_stop_all() {
    let mut rig = Rig::new(vec![
        with_follow(vamped("1", "len1000.wav", &[(0.1, 0.4)], &[]), FollowWhen::End),
        sound("2", "len500.wav"),
    ]);
    rig.act(Action::Go);
    rig.run(200);
    assert_eq!(following(&rig)[0].remaining, None);
    rig.act(Action::StopAll);
    assert!(following(&rig).is_empty());
}

/// The progress bar of the only cue playing, and where it says it will be in `ahead` ms.
fn bar(rig: &Rig, ahead: u64) -> (f32, f32) {
    let a = &rig.runner.state(rig.now()).active[0];
    (a.progress, a.progress + a.progress_per_sec * ahead as f32 / 1000.0)
}

/// Asserts that the bar moves on as it said, also between two position reports.
fn assert_steady(rig: &mut Rig) {
    for ms in [3, 7, 20, 40] {
        let (now, then) = bar(rig, ms);
        let later = rig.runner.state(rig.now() + Duration::from_millis(ms)).active[0].progress;
        assert!((later - then).abs() < 1e-4, "{ms} ms on: {later}, not {then}");
        assert!(later > now);
        let (_, then) = bar(rig, 50);
        rig.run(50);
        assert!((progress(rig) - then).abs() < 0.003, "{}, not {then}", progress(rig));
    }
}

#[test]
fn the_progress_moves_on_steadily_between_position_reports() {
    let mut rig = Rig::new(vec![sound("1", "len5000.wav")]);
    rig.act(Action::Go);
    rig.run(500);
    assert!((progress(&rig) - 0.1).abs() < 0.005, "{}", progress(&rig));
    assert_steady(&mut rig);
    let id = cue_id(&rig, "1");
    rig.act(Action::PauseCue(id));
    rig.run(50);
    let (now, then) = bar(&rig, 1000);
    assert_eq!(now, then, "paused, the bar stands");
    rig.act(Action::ResumeCue(id));
    rig.run(50);
    assert_steady(&mut rig);
    // A jump shows at once, not with the next report.
    rig.act(Action::JumpForward(id));
    assert!(progress(&rig) > 0.99, "{}", progress(&rig));
}

#[test]
fn the_progress_of_a_loop_moves_on_steadily_in_each_pass() {
    let mut rig = Rig::new(vec![counted("1", 3)]);
    rig.act(Action::Go);
    rig.run(1200);
    assert!((progress(&rig) - 0.2).abs() < 0.03, "the second pass: {}", progress(&rig));
    assert_steady(&mut rig);
}

/// Reports read now and then later than others do not shake the bar (a loop's goes by the reports).
#[test]
fn positions_read_late_do_not_shake_the_progress() {
    let mut rig = Rig::new(vec![counted("1", 2)]);
    rig.act(Action::Go);
    rig.run(100);
    let mut last = progress(&rig);
    let mut out = vec![0.0; 10 * 2];
    for late in [0, 8, 0, 5, 9, 0, 7, 3, 0, 8] {
        rig.mixer.process(&mut out);
        rig.ms += 10;
        let read = rig.now() + Duration::from_millis(late);
        rig.runner.tick(read);
        let shown = rig.runner.state(rig.now() + Duration::from_millis(9)).active[0].progress;
        let step = if last < 0.105 { 0.019 } else { 0.01 };
        assert!((shown - last - step).abs() < 0.0015, "{late} ms late: {last} to {shown}");
        last = shown;
    }
}

#[test]
fn position_cue_jumps_absolute_relative_and_to_marks() {
    let song = vamped("1", "len5000.wav", &[], &[1.0, 3.0]);
    let id = song.id;
    let mut rig = Rig::new(vec![
        song,
        position_cue("2", id, PositionTo::Absolute { secs: 2.0 }),
        position_cue("3", id, PositionTo::Relative { secs: -0.5 }),
        position_cue("4", id, PositionTo::NextMark),
        position_cue("5", id, PositionTo::PreviousMark),
        position_cue("6", id, PositionTo::Mark { index: 2 }),
        position_cue("7", id, PositionTo::Mark { index: 3 }),
        position_cue("8", id, PositionTo::Absolute { secs: 99.0 }),
    ]);
    rig.act(Action::Go);
    rig.run(20);
    rig.runner.take_notices();
    // The previous mark is the one before a mark just passed.
    for (expect, number) in [(0.4, "2"), (0.3, "3"), (0.6, "4"), (0.2, "5"), (0.6, "6")] {
        go_on(&mut rig, number);
        rig.run(20);
        assert!((progress(&rig) - expect).abs() < 0.01, "cue {number}: {}", progress(&rig));
    }
    go_on(&mut rig, "7");
    rig.run(20);
    assert!((progress(&rig) - 0.6).abs() < 0.01, "no mark 3: stays");
    assert_eq!(rig.runner.take_notices(), [Notice::MarkMissing { cue: number("1") }]);
    go_on(&mut rig, "8");
    rig.run(20);
    assert!(rig.active().is_empty(), "to the end, which ends it");
}

#[test]
fn a_jump_back_before_a_vamp_left_holds_it_again() {
    let song = vamped("1", "len3000.wav", &[(0.5, 0.7)], &[]);
    let id = song.id;
    let mut rig = Rig::new(vec![
        song,
        exit_loop("2", id, ExitMode::Immediate),
        position_cue("3", id, PositionTo::Absolute { secs: 0.2 }),
    ]);
    rig.act(Action::Go);
    rig.run(600);
    rig.act(Action::Go);
    rig.run(200);
    assert!(remaining(&rig).is_some(), "out of the vamp");
    rig.act(Action::Go);
    rig.run(1000);
    assert_eq!(remaining(&rig), None, "the vamp holds again");
    assert_eq!(rig.active(), ["1"]);
    // So do the rehearsal jumps.
    rig.act(Action::ExitLoopCue(id));
    rig.run(300);
    assert!(remaining(&rig).is_some());
    rig.act(Action::JumpBack(id));
    rig.run(1000);
    assert_eq!(remaining(&rig), None);
}

#[test]
fn position_cue_leaves_a_paused_cue_paused() {
    let song = sound("1", "len5000.wav");
    let id = song.id;
    let mut rig = Rig::new(vec![song, position_cue("2", id, PositionTo::Absolute { secs: 2.0 })]);
    rig.act(Action::Go);
    rig.run(500);
    rig.act(Action::PauseCue(id));
    rig.run(50);
    rig.act(Action::Go);
    rig.run(200);
    let state = rig.runner.state(rig.now());
    assert!(state.active[0].paused);
    assert!((state.active[0].elapsed - 2.0).abs() < 0.05, "elapsed follows: {}", state.active[0].elapsed);
}

#[test]
fn a_cue_with_parts_plays_its_arrangement() {
    let first = with_follow(arranged("1", "len2000.wav", arrangement()), FollowWhen::End);
    let mut rig = Rig::new(vec![first, sound("2", "len500.wav")]);
    rig.act(Action::Go);
    rig.run(50);
    let a = active_state(&rig, "1").unwrap();
    let left = a.remaining.unwrap();
    assert!((left - 1.25).abs() < 0.03, "the arrangement's length: {left}");
    assert!((a.progress - 0.05 / 1.3).abs() < 0.02, "{a:?}");
    rig.run(1200);
    assert_eq!(rig.active(), ["1"]);
    rig.run(100);
    assert_eq!(rig.active(), ["2"], "the next one follows the arrangement's end");

    // "Before the end" counts from the arrangement's end too.
    let first = with_follow(arranged("1", "len2000.wav", arrangement()), FollowWhen::BeforeEnd { secs: 0.3 });
    let mut rig = Rig::new(vec![first, sound("2", "len500.wav")]);
    rig.act(Action::Go);
    rig.run(950);
    assert_eq!(rig.active(), ["1"]);
    rig.run(100);
    assert_eq!(rig.active(), ["1", "2"]);
}

#[test]
fn start_end_vamps_and_marks_of_a_cue_with_parts_are_cue_time() {
    // Start and end in cue time: 0.2 to 1.0 of the 1.3 s.
    let mut cue = arranged("1", "len2000.wav", arrangement());
    if let CueKind::Sound(s) = &mut cue.kind {
        (s.start, s.end) = (0.2, Some(1.0));
    }
    let mut rig = Rig::new(vec![cue]);
    rig.act(Action::Go);
    rig.run(50);
    let left = remaining(&rig).unwrap();
    assert!((left - 0.75).abs() < 0.03, "{left}");

    // A vamp over the repeat; a jump to a mark past it.
    let mut cue = vamped("1", "len2000.wav", &[(0.7, 1.0)], &[1.1]);
    if let CueKind::Sound(s) = &mut cue.kind {
        s.parts = arrangement();
    }
    let id = cue.id;
    let mut rig = Rig::new(vec![cue, position_cue("2", id, PositionTo::Mark { index: 1 })]);
    rig.act(Action::Go);
    rig.run(2000);
    let a = active_state(&rig, "1").expect("held in the vamp");
    assert_eq!((a.remaining, a.pass.and_then(|p| p.vamp)), (None, Some(1)));
    rig.act(Action::ExitLoopCue(id));
    rig.act(Action::Go);
    rig.run(20);
    let left = remaining(&rig).unwrap();
    assert!((left - 0.18).abs() < 0.03, "from the mark at 1.1 s of 1.3 s: {left}");
}

#[test]
fn parts_play_at_their_levels_within_the_show_maximum() {
    let parts = vec![Part::file(0.0, 1.0).gain(12.0), Part::file(1.0, 2.0).gain(-6.0)];
    let mut rig = Rig::new(vec![arranged("1", "len2000.wav", parts)]);
    rig.act(Action::Go);
    rig.run(100);
    assert!((level_db(&rig) - 6.0).abs() < 0.01, "capped at +6 with its loudest part: {}", level_db(&rig));
    let mut out = vec![0.0; 2];
    rig.mixer.process(&mut out);
    let loud = out[0];
    // Played at +6 dB: what the file's 0.5 gives at +6 dB.
    rig.run(1200);
    rig.mixer.process(&mut out);
    let quiet = out[0];
    let db = 20.0 * (quiet / loud).log10();
    assert!((db + 18.0).abs() < 0.01, "18 dB below the first part: {db}");
}
