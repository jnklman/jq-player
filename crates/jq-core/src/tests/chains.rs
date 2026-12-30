//! What starts after what: waits, follows, go-to cues, repeats, and the way of the playhead.

use super::*;

#[test]
fn go_plays_cue_and_advances_playhead() {
    let mut rig = Rig::new(vec![sound("1", "len200.wav"), sound("2", "len200.wav")]);
    assert_eq!(rig.playhead().as_deref(), Some("1"));
    rig.act(Action::Go);
    assert_eq!(rig.playhead().as_deref(), Some("2"));
    rig.run(50);
    assert_eq!(rig.active(), ["1"]);
    rig.run(200);
    assert!(rig.active().is_empty());
    rig.act(Action::Go);
    assert_eq!(rig.playhead(), None, "past the last cue");
    rig.act(Action::Go);
}

#[test]
fn auto_continue_starts_next_cue_together() {
    let mut rig = Rig::new(vec![
        with_follow(sound("1", "len500.wav"), FollowWhen::Start),
        sound("2", "len500.wav"),
        sound("3", "len500.wav"),
    ]);
    rig.act(Action::Go);
    assert_eq!(rig.playhead().as_deref(), Some("3"));
    rig.run(20);
    assert_eq!(rig.active(), ["1", "2"]);
}

#[test]
fn a_follow_starts_the_next_cue_after_end() {
    let mut rig =
        Rig::new(vec![with_follow(sound("1", "len100.wav"), FollowWhen::End), sound("2", "len500.wav")]);
    rig.act(Action::Go);
    assert_eq!(rig.playhead(), None);
    rig.run(50);
    assert_eq!(rig.active(), ["1"]);
    rig.run(100);
    assert_eq!(rig.active(), ["2"]);
}

#[test]
fn the_next_cue_starts_some_time_after_the_end() {
    let after = FollowWhen::AfterEnd { secs: 0.2 };
    let first = || sound("a", "len100.wav");
    let wait = || Cue::new(CueKind::Wait(WaitCue { duration: 0.1 }));
    let list = playlist("1", &["len50.wav", "len50.wav"], 0.0, false);
    for cue in [first(), wait(), list, group_of("1", GroupMode::All, vec![first(), wait()])] {
        let kind = cue.kind.type_name();
        let mut rig = Rig::new(vec![with_follow(cue, after), sound("2", "len500.wav")]);
        rig.act(Action::Go);
        rig.run(80);
        let left = rig.runner.state(rig.now()).following[0].remaining.unwrap();
        assert!((0.2..0.25).contains(&left), "{kind}: the wait counts too: {left}");
        rig.run(160);
        assert!(rig.active().is_empty(), "{kind}: over, the next one waits");
        assert_eq!(rig.runner.state(rig.now()).following.len(), 1, "{kind}");
        rig.run(100);
        assert_eq!(rig.active(), ["2"], "{kind}");
    }
}

#[test]
fn a_wait_after_the_end_is_held_and_cancelled_with_its_cue() {
    let cues = || {
        let first = with_follow(sound("1", "len100.wav"), FollowWhen::AfterEnd { secs: 0.2 });
        vec![first, sound("2", "len500.wav")]
    };
    let mut rig = Rig::new(cues());
    rig.act(Action::Go);
    rig.run(150);
    rig.act(Action::PauseAll);
    rig.run(500);
    assert!(rig.active().is_empty(), "paused");
    rig.act(Action::ResumeAll);
    rig.run(250);
    assert_eq!(rig.active(), ["2"]);

    let mut rig = Rig::new(cues());
    rig.act(Action::Go);
    rig.run(150);
    rig.act(Action::CancelFollow(id_of(&rig, "1")));
    rig.run(500);
    assert!(rig.active().is_empty(), "cancelled");

    // Stopped, the cue starts nothing.
    let mut rig = Rig::new(cues());
    rig.act(Action::Go);
    rig.run(50);
    rig.act(Action::StopCue(id_of(&rig, "1")));
    rig.run(500);
    assert!(rig.active().is_empty());
}

#[test]
fn after_the_end_of_an_instant_cue_counts_from_its_start() {
    let stop = stop_cue("1", Targets::All(AllKeyword::All));
    let next = sound("2", "len500.wav");
    let mut rig = Rig::new(vec![with_follow(stop, FollowWhen::AfterEnd { secs: 0.2 }), next]);
    rig.act(Action::Go);
    rig.run(150);
    assert!(rig.active().is_empty());
    rig.run(100);
    assert_eq!(rig.active(), ["2"]);
}

#[test]
fn pre_wait_delays_start() {
    let mut c = sound("1", "len500.wav");
    c.pre_wait = 0.2;
    let mut rig = Rig::new(vec![c]);
    rig.act(Action::Go);
    rig.run(100);
    assert!(rig.active().is_empty());
    assert_eq!(rig.runner.state(rig.now()).waiting.len(), 1);
    rig.run(150);
    assert_eq!(rig.active(), ["1"]);
}

#[test]
fn fade_cue_without_running_target_succeeds_and_follows() {
    let mut rig = Rig::new(vec![
        with_follow(stop_cue("1", Targets::Bus { bus: "main".into() }), FollowWhen::End),
        sound("2", "len500.wav"),
    ]);
    let second = rig.runner.show().cues[1].id;
    rig.wait_armed(second);
    rig.act(Action::Go);
    rig.run(20);
    assert_eq!(rig.active(), ["2"]);
    assert!(rig.runner.take_notices().is_empty());
}

#[test]
fn broken_cue_reports_error_and_keeps_chain() {
    let mut rig =
        Rig::new(vec![with_follow(sound("1", "missing.wav"), FollowWhen::End), sound("2", "len500.wav")]);
    let second = rig.runner.show().cues[1].id;
    rig.wait_armed(second);
    rig.act(Action::Go);
    rig.run(20);
    assert_eq!(rig.active(), ["2"]);
    let notices = rig.runner.take_notices();
    assert!(matches!(&notices[..], [Notice::CueFailed { cue, .. }] if cue.number == "1"), "{notices:?}");
}

#[test]
fn set_show_keeps_playhead_on_its_cue() {
    let mut rig = Rig::new(vec![sound("1", "len100.wav"), sound("2", "len100.wav")]);
    rig.act(Action::PlayheadNext);
    let mut show = rig.runner.show().clone();
    show.cues.insert(0, sound("0", "len100.wav"));
    rig.runner.set_show(show);
    assert_eq!(rig.playhead().as_deref(), Some("2"));
}

#[test]
fn blocked_cue_keeps_auto_continue_chain() {
    let mut rig = Rig::new(vec![
        with_follow(sound("1", "len100.wav"), FollowWhen::Start),
        with_follow(sound("2", "len500.wav"), FollowWhen::Start),
        sound("3", "len100.wav"),
    ]);
    let second = rig.runner.show().cues[1].id;
    rig.act(Action::StartCue(second));
    rig.run(50);
    assert_eq!(rig.active(), ["2", "3"]);
    rig.run(100);
    assert_eq!(rig.active(), ["2"]);
    rig.act(Action::Go);
    rig.run(50);
    let mut active = rig.active();
    active.sort();
    assert_eq!(active, ["1", "2", "3"]);
    assert!(rig.runner.take_notices().contains(&Notice::AlreadyRunning { cue: number("2") }));
}

#[test]
fn idle_only_without_running_or_waiting_cues() {
    let mut waiting = sound("2", "len200.wav");
    waiting.pre_wait = 0.1;
    let mut rig = Rig::new(vec![sound("1", "len200.wav"), waiting]);
    assert!(rig.runner.is_idle());
    rig.act(Action::Go);
    rig.run(10);
    assert!(!rig.runner.is_idle());
    rig.run(300);
    assert!(rig.runner.is_idle());
    rig.act(Action::Go);
    assert!(!rig.runner.is_idle(), "pre-wait counts as busy");
    rig.act(Action::StopAll);
    assert!(rig.runner.is_idle());
}

#[test]
fn running_wait_cue_keeps_runner_lively() {
    let mut rig = Rig::new(vec![wait("1", 0.5)]);
    rig.act(Action::Go);
    rig.run(100);
    assert!(rig.runner.is_quiet());
    assert!(rig.runner.is_lively(), "the wait cue still runs");
    rig.run(500);
    assert!(!rig.runner.is_lively());
}

#[test]
fn wait_cue_delays_the_next_cue_and_shows_progress() {
    let mut rig = Rig::new(vec![with_follow(wait("1", 0.2), FollowWhen::End), sound("2", "len300.wav")]);
    rig.act(Action::Go);
    rig.run(100);
    assert!(rig.active().is_empty());
    let fading = rig.runner.state(rig.now()).fading;
    assert_eq!(fading.len(), 1);
    assert!((fading[0].progress - 0.5).abs() < 0.06, "{}", fading[0].progress);
    rig.run(120);
    assert_eq!(rig.active(), ["2"]);
    assert!(rig.runner.state(rig.now()).fading.is_empty());
}

#[test]
fn start_cue_leaves_the_playhead_alone() {
    let mut rig =
        Rig::new(vec![sound("1", "len300.wav"), sound("2", "len300.wav"), sound("3", "len300.wav")]);
    let third = rig.runner.show().cues[2].id;
    rig.act(Action::StartCue(third));
    rig.run(20);
    assert_eq!(rig.active(), ["3"]);
    assert_eq!(rig.playhead().as_deref(), Some("1"));
}

#[test]
fn absurd_times_neither_panic_nor_hang() {
    let mut early = sound("1", "len100.wav");
    early.pre_wait = -5.0;
    let mut late = with_follow(wait("2", 1e300), FollowWhen::Start);
    late.pre_wait = f64::MAX;
    let mut rig = Rig::new(vec![
        with_follow(early, FollowWhen::Start),
        late,
        fade("3", Targets::All(AllKeyword::All), VolumeAction::FadeTo, Some(1e300)),
        wait("4", 1e300),
    ]);
    rig.runner.set_settings(LocalSettings { fade_all: 1e300, ..rig.runner.settings().clone() });
    rig.act(Action::Go);
    rig.run(20);
    assert_eq!(rig.active(), ["1"], "a negative pre-wait is none");
    rig.act(Action::Go);
    rig.act(Action::Go);
    rig.act(Action::FadeAll);
    rig.run(20);
    let _ = rig.runner.state(rig.now());
}

#[test]
fn a_follow_timer_starts_the_next_cue_after_its_time_even_past_the_end() {
    let mut rig = Rig::new(vec![
        with_follow(sound("1", "len100.wav"), FollowWhen::After { secs: 0.3 }),
        sound("2", "len500.wav"),
    ]);
    rig.act(Action::Go);
    assert_eq!(rig.playhead(), None, "the chain is skipped");
    rig.run(280);
    assert!(rig.active().is_empty());
    rig.run(30);
    assert_eq!(rig.active(), ["2"]);
}

#[test]
fn a_follow_timer_stands_still_while_its_cue_is_paused() {
    let mut rig = Rig::new(vec![
        with_follow(sound("1", "len5000.wav"), FollowWhen::After { secs: 0.5 }),
        sound("2", "len500.wav"),
    ]);
    let first = id_of(&rig, "1");
    rig.act(Action::Go);
    rig.run(200);
    rig.act(Action::PauseCue(first));
    rig.run(1000);
    assert_eq!(rig.active(), ["1"]);
    rig.act(Action::ResumeCue(first));
    rig.run(290);
    assert_eq!(rig.active(), ["1"]);
    rig.run(20);
    assert_eq!(sorted(rig.active()), ["1", "2"]);
}

#[test]
fn after_the_fade_in_waits_for_it_and_its_pause() {
    let mut rig = Rig::new(vec![
        with_follow(sound("1", "len2000.wav"), FollowWhen::AfterFadeIn),
        sound("2", "len500.wav"),
    ]);
    rig.act(Action::Go);
    rig.run(10);
    assert_eq!(sorted(rig.active()), ["1", "2"], "without a fade-in at once");

    let mut rig = Rig::new(vec![
        with_follow(with_sound(sound("1", "len2000.wav"), |s| s.fade_in = 0.2), FollowWhen::AfterFadeIn),
        sound("2", "len500.wav"),
    ]);
    rig.act(Action::Go);
    rig.run(100);
    rig.act(Action::PauseAll);
    rig.run(500);
    rig.act(Action::ResumeAll);
    rig.run(90);
    assert_eq!(rig.active(), ["1"]);
    rig.run(20);
    assert_eq!(sorted(rig.active()), ["1", "2"]);
}

#[test]
fn the_playhead_skips_the_whole_chain_before_it_starts() {
    let mut rig = Rig::new(vec![
        with_follow(sound("1", "len200.wav"), FollowWhen::Start),
        with_follow(sound("2", "len200.wav"), FollowWhen::After { secs: 0.1 }),
        sound("3", "len200.wav"),
        sound("4", "len200.wav"),
    ]);
    rig.act(Action::Go);
    assert_eq!(rig.playhead().as_deref(), Some("4"));
    rig.run(120);
    assert_eq!(sorted(rig.active()), ["1", "2", "3"]);
}

#[test]
fn pause_all_holds_a_chain_of_three_points() {
    let mut rig = Rig::new(vec![
        with_follow(sound("1", "len300.wav"), FollowWhen::End),
        with_follow(sound("2", "len1000.wav"), FollowWhen::After { secs: 0.2 }),
        with_follow(sound("3", "len500.wav"), FollowWhen::BeforeEnd { secs: 0.1 }),
        sound("4", "len500.wav"),
    ]);
    rig.act(Action::Go);
    rig.run(400);
    assert_eq!(rig.active(), ["2"]);
    rig.act(Action::PauseAll);
    rig.run(1000);
    rig.act(Action::ResumeAll);
    rig.run(80);
    assert_eq!(rig.active(), ["2"]);
    rig.run(40);
    assert_eq!(sorted(rig.active()), ["2", "3"]);
    rig.act(Action::PauseAll);
    rig.run(1000);
    rig.act(Action::ResumeAll);
    rig.run(370);
    assert_eq!(sorted(rig.active()), ["2", "3"]);
    rig.run(40);
    assert_eq!(sorted(rig.active()), ["2", "3", "4"]);
}

#[test]
fn before_the_end_starts_the_next_cue_ahead_of_it() {
    let mut rig = Rig::new(vec![
        with_follow(sound("1", "len1000.wav"), FollowWhen::BeforeEnd { secs: 0.2 }),
        sound("2", "len500.wav"),
    ]);
    rig.act(Action::Go);
    rig.run(780);
    assert_eq!(rig.active(), ["1"]);
    rig.run(40);
    assert_eq!(sorted(rig.active()), ["1", "2"]);
}

#[test]
fn stop_prevents_the_start_before_the_end() {
    let mut rig = Rig::new(vec![
        with_follow(sound("1", "len1000.wav"), FollowWhen::BeforeEnd { secs: 0.2 }),
        sound("2", "len500.wav"),
    ]);
    rig.act(Action::Go);
    rig.run(300);
    rig.act(Action::StopCue(id_of(&rig, "1")));
    rig.run(1000);
    assert!(rig.active().is_empty());
}

#[test]
fn a_wait_cue_starts_before_its_end_and_holds_while_paused() {
    let mut rig = Rig::new(vec![
        with_follow(wait("1", 0.5), FollowWhen::BeforeEnd { secs: 0.2 }),
        sound("2", "len500.wav"),
    ]);
    rig.act(Action::Go);
    rig.run(100);
    rig.act(Action::PauseCue(id_of(&rig, "1")));
    rig.run(500);
    rig.act(Action::ResumeCue(id_of(&rig, "1")));
    rig.run(180);
    assert!(rig.active().is_empty());
    rig.run(40);
    assert_eq!(rig.active(), ["2"]);
}

#[test]
fn a_go_to_cue_only_selects_its_target() {
    let mut rig = Rig::new(vec![go_to("1", None, false), sound("2", "len300.wav"), sound("3", "len300.wav")]);
    let target = id_of(&rig, "3");
    let mut show = rig.runner.show().clone();
    show.cues[0].kind = CueKind::GoTo(GoToCue { target: Some(target), start: false });
    rig.runner.set_show(show);
    rig.act(Action::Go);
    rig.run(20);
    assert!(rig.active().is_empty());
    assert_eq!(rig.playhead().as_deref(), Some("3"));
}

#[test]
fn a_go_to_cue_starts_its_target_and_skips_the_targets_chain() {
    let mut rig = Rig::new(vec![
        go_to("1", None, true),
        sound("2", "len300.wav"),
        with_follow(sound("3", "len300.wav"), FollowWhen::Start),
        sound("4", "len300.wav"),
        sound("5", "len300.wav"),
    ]);
    let mut show = rig.runner.show().clone();
    show.cues[0].kind = CueKind::GoTo(GoToCue { target: Some(show.cues[2].id), start: true });
    rig.runner.set_show(show);
    rig.act(Action::Go);
    rig.run(20);
    assert_eq!(sorted(rig.active()), ["3", "4"]);
    assert_eq!(rig.playhead().as_deref(), Some("5"));
}

#[test]
fn a_go_to_cue_late_in_a_chain_overrides_the_playhead() {
    let mut rig = Rig::new(vec![
        with_follow(sound("1", "len100.wav"), FollowWhen::End),
        go_to("2", None, false),
        sound("3", "len300.wav"),
    ]);
    let mut show = rig.runner.show().clone();
    show.cues[1].kind = CueKind::GoTo(GoToCue { target: Some(show.cues[0].id), start: false });
    rig.runner.set_show(show);
    rig.act(Action::Go);
    assert_eq!(rig.playhead().as_deref(), Some("3"));
    rig.run(150);
    assert_eq!(rig.playhead().as_deref(), Some("1"));
}

#[test]
fn a_missing_go_to_target_is_reported_and_keeps_the_chain() {
    let mut rig = Rig::new(vec![
        with_follow(go_to("1", Some(CueId::new()), true), FollowWhen::Start),
        sound("2", "len300.wav"),
    ]);
    rig.act(Action::Go);
    rig.run(20);
    assert_eq!(rig.active(), ["2"]);
    let notices = rig.runner.take_notices();
    assert!(notices.iter().any(|n| matches!(n, Notice::TargetMissing { .. })), "{notices:?}");

    let mut rig = Rig::new(vec![go_to("1", None, true)]);
    rig.act(Action::Go);
    assert!(matches!(rig.runner.take_notices()[..], [Notice::NoTarget { .. }]));

    // A cue inside a group is there, but no valid target.
    let group = group_of("2", GroupMode::All, vec![sound("2a", "len300.wav")]);
    let inner = group_cues(&group)[0].id;
    let mut rig = Rig::new(vec![go_to("1", Some(inner), true), group]);
    rig.act(Action::Go);
    rig.run(20);
    assert!(rig.active().is_empty());
    let notices = rig.runner.take_notices();
    assert!(
        notices.iter().any(|n| matches!(n, Notice::TargetInGroup { target, .. } if target.number == "2a")),
        "{notices:?}"
    );
}

#[test]
fn a_go_to_loop_without_a_pause_is_broken_off() {
    let mut rig = Rig::new(vec![go_to("1", None, true), sound("2", "len300.wav")]);
    let mut show = rig.runner.show().clone();
    show.cues[0].kind = CueKind::GoTo(GoToCue { target: Some(show.cues[0].id), start: true });
    rig.runner.set_show(show);
    rig.act(Action::Go);
    let notices = rig.runner.take_notices();
    assert!(
        notices.iter().any(|n| matches!(n, Notice::GotoLoop { .. } | Notice::StartLoop { .. })),
        "{notices:?}"
    );
}

#[test]
fn a_go_to_loop_over_a_zero_timer_is_broken_off() {
    // The timer fires in the same tick it is set in, so the loop runs over
    // the timers, not by recursion: it must still end, and GO go on working.
    let instant_fade = fade("1", Targets::Cues(Vec::new()), VolumeAction::FadeTo, Some(0.0));
    for first in [
        with_follow(wait("1", 0.0), FollowWhen::After { secs: 0.0 }),
        with_follow(instant_fade, FollowWhen::End),
    ] {
        let mut rig = Rig::new(vec![first, go_to("2", None, true), sound("3", "len300.wav")]);
        let mut show = rig.runner.show().clone();
        show.cues[1].kind = CueKind::GoTo(GoToCue { target: Some(show.cues[0].id), start: true });
        rig.runner.set_show(show);
        rig.act(Action::Go);
        rig.run(20);
        let notices = rig.runner.take_notices();
        assert!(
            notices.iter().any(|n| matches!(n, Notice::GotoLoop { .. } | Notice::StartLoop { .. })),
            "{notices:?}"
        );
        rig.run(20);
        assert!(rig.runner.take_notices().is_empty(), "the loop is over");
        rig.act(Action::SetPlayhead(rig.runner.show().cues[2].id));
        rig.act(Action::Go);
        rig.run(20);
        assert_eq!(rig.active(), ["3"]);
    }
}

#[test]
fn repeat_holds_the_playhead_for_its_passes() {
    let mut rig = Rig::new(vec![
        with_repeat(sound("1", "len100.wav"), Repeat::Times(3), SecondTrigger::Ignore),
        sound("2", "len100.wav"),
    ]);
    for done in 1..3 {
        rig.act(Action::Go);
        assert_eq!(rig.playhead().as_deref(), Some("1"));
        assert_eq!(repeat_state(&rig), Some(RepeatState { done, count: Some(3) }));
        rig.run(200);
    }
    rig.act(Action::Go);
    assert_eq!(rig.playhead().as_deref(), Some("2"));
    assert_eq!(repeat_state(&rig), None);
}

#[test]
fn repeat_forever_stays_until_the_playhead_moves_and_a_move_resets_it() {
    let mut rig = Rig::new(vec![
        with_repeat(sound("1", "len100.wav"), Repeat::Forever, SecondTrigger::Ignore),
        sound("2", "len100.wav"),
    ]);
    for _ in 0..5 {
        rig.act(Action::Go);
        rig.run(200);
    }
    assert_eq!(rig.playhead().as_deref(), Some("1"));
    assert_eq!(repeat_state(&rig), Some(RepeatState { done: 5, count: None }));
    rig.act(Action::PlayheadNext);
    rig.act(Action::PlayheadPrev);
    assert_eq!(repeat_state(&rig), Some(RepeatState { done: 0, count: None }));
}

#[test]
fn a_restarting_repeat_cue_counts_each_go() {
    let mut rig =
        Rig::new(vec![with_repeat(sound("1", "len500.wav"), Repeat::Times(3), SecondTrigger::Restart)]);
    rig.act(Action::Go);
    rig.run(100);
    rig.act(Action::Go);
    assert_eq!(repeat_state(&rig).map(|r| r.done), Some(2));
    rig.run(450);
    assert_eq!(rig.active(), ["1"], "started anew");
}

#[test]
fn an_ignored_go_is_no_pass() {
    let mut rig = Rig::new(vec![
        with_repeat(sound("1", "len500.wav"), Repeat::Times(2), SecondTrigger::Ignore),
        sound("2", "len100.wav"),
    ]);
    rig.act(Action::Go);
    rig.run(100);
    rig.act(Action::Go);
    assert_eq!(repeat_state(&rig).map(|r| r.done), Some(1));
    rig.run(500);
    rig.act(Action::Go);
    assert_eq!(rig.playhead().as_deref(), Some("2"), "after its end the GO counts");
}

#[test]
fn a_repeat_cue_starts_its_chain_on_every_pass() {
    let mut rig = Rig::new(vec![
        with_follow(
            with_repeat(sound("1", "len100.wav"), Repeat::Times(2), SecondTrigger::Ignore),
            FollowWhen::End,
        ),
        sound("2", "len100.wav"),
        sound("3", "len100.wav"),
    ]);
    rig.act(Action::Go);
    rig.run(150);
    assert_eq!(rig.active(), ["2"]);
    rig.run(100);
    rig.act(Action::Go);
    assert_eq!(rig.playhead().as_deref(), Some("3"));
    rig.run(150);
    assert_eq!(rig.active(), ["2"]);
}

#[test]
fn following_shows_a_timer_running_down_and_paused() {
    let mut rig = Rig::new(vec![
        with_follow(sound("1", "len5000.wav"), FollowWhen::After { secs: 1.0 }),
        sound("2", "len500.wav"),
    ]);
    let (first, second) = (id_of(&rig, "1"), id_of(&rig, "2"));
    rig.act(Action::Go);
    rig.run(300);
    let f = following(&rig);
    assert_eq!((f.len(), f[0].cue, f[0].after, f[0].root, f[0].paused), (1, second, first, first, false));
    assert!((f[0].remaining.unwrap() - 0.7).abs() < 0.02, "{f:?}");
    rig.act(Action::PauseCue(first));
    rig.run(500);
    let f = following(&rig);
    assert!(f[0].paused && (f[0].remaining.unwrap() - 0.7).abs() < 0.02, "{f:?}");
}

#[test]
fn following_at_the_end_shows_the_rest_of_the_cue_before() {
    let mut rig = Rig::new(vec![
        sound("0", "len3000.wav"),
        with_follow(sound("1", "len1000.wav"), FollowWhen::Start),
        with_follow(sound("2", "len1000.wav"), FollowWhen::End),
        sound("3", "len500.wav"),
    ]);
    rig.act(Action::SetPlayhead(id_of(&rig, "1")));
    rig.act(Action::Go);
    rig.run(400);
    let f = following(&rig);
    assert_eq!(f.len(), 1);
    assert_eq!((f[0].cue, f[0].after, f[0].root), (id_of(&rig, "3"), id_of(&rig, "2"), id_of(&rig, "1")));
    let rest = rig.runner.state(rig.now()).active.iter().find(|a| a.cue == f[0].after).unwrap().remaining;
    assert_eq!(f[0].remaining, rest);
}

#[test]
fn a_pre_wait_knows_the_chain_it_belongs_to() {
    let mut next = sound("2", "len500.wav");
    next.pre_wait = 0.5;
    let mut rig = Rig::new(vec![with_follow(sound("1", "len1000.wav"), FollowWhen::Start), next]);
    rig.act(Action::Go);
    rig.run(100);
    let waiting = rig.runner.state(rig.now()).waiting;
    assert_eq!((waiting.len(), waiting[0].cue, waiting[0].root), (1, id_of(&rig, "2"), id_of(&rig, "1")));
}

#[test]
fn start_cue_starts_its_target_with_pre_wait_and_chain_without_the_playhead() {
    let mut first = with_follow(sound("1", "len5000.wav"), FollowWhen::Start);
    first.pre_wait = 0.1;
    let id = first.id;
    let mut rig =
        Rig::new(vec![first, sound("2", "len5000.wav"), start_cue("3", Targets::Cues(vec![id]), None)]);
    go_on(&mut rig, "3");
    assert_eq!(rig.playhead(), None, "on past the start cue, not to its target");
    rig.run(50);
    assert!(rig.active().is_empty(), "pre-wait");
    rig.run(100);
    assert_eq!(rig.active(), ["1", "2"]);
}

#[test]
fn start_cue_plays_a_sound_from_its_position() {
    let target = sound("1", "len5000.wav");
    let id = target.id;
    let mut rig = Rig::new(vec![target, start_cue("2", Targets::Cues(vec![id]), Some(2.0))]);
    go_on(&mut rig, "2");
    rig.run(50);
    assert!((progress(&rig) - 0.41).abs() < 0.02, "{}", progress(&rig));
}

/// A start cue's target started later in its file fades in there over its own fade-in time, or over the start cue's,
/// or as its file has it: from inside its fade-in at the level there, past it at full level.
#[test]
fn a_start_cue_chooses_how_its_target_fades_in_where_it_starts_it() {
    let level_after = |from: f64, fade: StartFade, fade_in: Option<f64>, ms: u64| {
        let mut target = sound("1", "len5000.wav");
        if let CueKind::Sound(s) = &mut target.kind {
            (s.fade_in, s.curves) = (2.0, FadeCurves::both(FadeCurve::LINEAR));
        }
        let mut start = start_cue("2", Targets::Cues(vec![target.id]), Some(from));
        if let CueKind::StartStop(c) = &mut start.kind {
            (c.start_fade, c.fade_in) = (fade, fade_in);
        }
        let mut rig = Rig::new(vec![target, start]);
        go_on(&mut rig, "2");
        rig.run(ms);
        10f32.powf(level_of(&rig, "1") / 20.0)
    };
    let here = level_after(1.0, StartFade::Here, None, 500);
    assert!((here - 0.25).abs() < 0.03, "a quarter into its own 2 s: {here}");
    let own = level_after(1.0, StartFade::Here, Some(1.0), 500);
    assert!((own - 0.5).abs() < 0.03, "half into the start cue's 1 s: {own}");
    let file = level_after(0.5, StartFade::File, None, 500);
    assert!((file - 0.5).abs() < 0.03, "1 s into the file's 2 s fade-in: {file}");
    let past = level_after(3.0, StartFade::File, Some(1.0), 20);
    assert!(past > 0.99, "past the file's fade-in, at once: {past}");
}

#[test]
fn a_sound_started_from_a_position_counts_its_time_left_from_there() {
    let target = with_follow(sound("1", "len5000.wav"), FollowWhen::BeforeEnd { secs: 0.5 });
    let id = target.id;
    let mut rig =
        Rig::new(vec![target, sound("2", "len5000.wav"), start_cue("3", Targets::Cues(vec![id]), Some(4.0))]);
    go_on(&mut rig, "3");
    rig.run(50);
    let state = rig.runner.state(rig.now());
    let left = state.active[0].remaining.unwrap();
    assert!((left - 0.95).abs() < 0.02, "the rest after 4 s, not the whole file: {left}");
    assert!((state.active[0].elapsed - 4.05).abs() < 0.02, "{}", state.active[0].elapsed);
    let follow = state.following[0].remaining.unwrap();
    assert!((follow - 0.45).abs() < 0.02, "{follow}");
}

#[test]
fn stop_cue_ends_its_targets_follow_timer() {
    let first = with_follow(sound("1", "len5000.wav"), FollowWhen::After { secs: 0.3 });
    let id = first.id;
    let mut rig = Rig::new(vec![first, sound("2", "len500.wav"), stop_cue("3", Targets::Cues(vec![id]))]);
    rig.act(Action::Go);
    rig.run(50);
    assert_eq!(rig.playhead().as_deref(), Some("3"));
    rig.act(Action::Go);
    rig.run(400);
    assert!(rig.active().is_empty(), "stopped, and its next cue never started");
}

#[test]
fn start_cues_starting_each_other_are_broken_off() {
    let mut a = start_cue("1", Targets::Cues(vec![]), None);
    let b = start_cue("2", Targets::Cues(vec![a.id]), None);
    if let CueKind::StartStop(s) = &mut a.kind {
        s.targets = Targets::Cues(vec![b.id]);
    }
    let own = start_cue("3", Targets::Cues(vec![]), None);
    let mut own = own;
    let own_id = own.id;
    if let CueKind::StartStop(s) = &mut own.kind {
        s.targets = Targets::Cues(vec![own_id]);
    }
    let mut rig = Rig::new(vec![a, b, own]);
    rig.act(Action::Go);
    rig.run(20);
    let notices = rig.runner.take_notices();
    assert!(matches!(&notices[..], [Notice::StartLoop { .. }]), "{notices:?}");
    go_on(&mut rig, "3");
    rig.run(20);
    assert_eq!(rig.runner.take_notices(), [Notice::StartLoop { cue: number("3") }]);
}

#[test]
fn cancel_follow_breaks_off_the_chain_and_the_cue_plays_on() {
    let mut rig = Rig::new(vec![
        with_follow(sound("1", "len1000.wav"), FollowWhen::After { secs: 0.5 }),
        with_follow(sound("2", "len1000.wav"), FollowWhen::End),
        sound("3", "len500.wav"),
    ]);
    rig.act(Action::Go);
    rig.run(100);
    rig.act(Action::CancelFollow(id_of(&rig, "1")));
    assert!(following(&rig).is_empty());
    rig.run(600);
    assert_eq!(rig.active(), ["1"]);
    // At the end it starts nothing either.
    rig.act(Action::StartCue(id_of(&rig, "2")));
    rig.run(100);
    rig.act(Action::CancelFollow(id_of(&rig, "2")));
    rig.run(1100);
    assert!(rig.active().is_empty(), "{:?}", rig.active());
}

fn scene(title: &str) -> Cue {
    let mut c = Cue::new(CueKind::Scene(SceneCue {}));
    c.title = title.into();
    c
}

#[test]
fn the_playhead_passes_over_scene_markers() {
    let cues = vec![
        scene("Akt 1"),
        sound("1", "len200.wav"),
        scene("Akt 2"),
        scene("Szene 1"),
        sound("2", "len200.wav"),
    ];
    let (act2, last) = (cues[2].id, cues[3].id);
    let mut rig = Rig::new(cues);
    assert_eq!(rig.playhead().as_deref(), Some("1"), "not on the first marker");
    rig.act(Action::Go);
    assert_eq!(rig.playhead().as_deref(), Some("2"), "past both markers");
    rig.act(Action::PlayheadPrev);
    assert_eq!(rig.playhead().as_deref(), Some("1"));
    rig.act(Action::PlayheadPrev);
    assert_eq!(rig.playhead().as_deref(), Some("1"), "nothing but a marker before it");
    rig.act(Action::PlayheadNext);
    assert_eq!(rig.playhead().as_deref(), Some("2"));
    rig.act(Action::SetPlayhead(act2));
    assert_eq!(rig.playhead().as_deref(), Some("2"), "a marker hands on to the cue after it");
    rig.runner.take_notices();
    rig.act(Action::StartCue(last));
    rig.run(20);
    assert_eq!(rig.active(), ["1"], "starting a marker does nothing");
    assert!(rig.runner.take_notices().is_empty());

    let mut rig = Rig::new(vec![sound("1", "len200.wav"), scene("Ende")]);
    rig.act(Action::Go);
    assert_eq!(rig.playhead(), None, "a marker at the end is not stood on");
}

#[test]
fn the_playhead_passes_over_disarmed_cues() {
    let cues = vec![
        disarmed(sound("1", "len200.wav")),
        sound("2", "len200.wav"),
        disarmed(sound("3", "len200.wav")),
        sound("4", "len200.wav"),
        scene("II"),
        disarmed(sound("5", "len200.wav")),
        sound("6", "len200.wav"),
        sound("7", "len200.wav"),
    ];
    let ids: Vec<CueId> = cues.iter().map(|c| c.id).collect();
    let mut rig = Rig::new(cues);
    assert_eq!(rig.playhead().as_deref(), Some("2"));
    rig.act(Action::Go);
    assert_eq!((rig.active(), rig.playhead().as_deref()), (vec!["2".to_owned()], Some("4")));
    rig.act(Action::PlayheadPrev);
    assert_eq!(rig.playhead().as_deref(), Some("2"));
    rig.act(Action::SetPlayhead(ids[2]));
    assert_eq!(rig.playhead().as_deref(), Some("4"));
    // By scenes: to the first cue that can play, and back out of the scene again.
    rig.act(Action::SceneNext);
    assert_eq!(rig.playhead().as_deref(), Some("6"));
    rig.act(Action::ScenePrev);
    assert_eq!(rig.playhead().as_deref(), Some("2"));
    // Disarming the cue at the playhead passes it on; a cue that runs plays on.
    rig.runner.set_show({
        let mut show = rig.runner.show().clone();
        show.cues[1].disarmed = true;
        show
    });
    assert_eq!((rig.active(), rig.playhead().as_deref()), (vec!["2".to_owned()], Some("4")));
}

#[test]
fn a_disarmed_cue_started_by_hand_does_nothing() {
    let start = CueKind::StartStop(StartStopCue::new(Targets::Cues(vec![]), StartStopAction::Start));
    let out = disarmed(with_follow(sound("1", "len200.wav"), FollowWhen::Start));
    let mut starts = Cue::new(start);
    if let CueKind::StartStop(c) = &mut starts.kind {
        c.targets = Targets::Cues(vec![out.id]);
    }
    let (id, starts_id) = (out.id, starts.id);
    let mut rig = Rig::new(vec![out, sound("2", "len200.wav"), starts]);
    for action in
        [Action::StartCue(id), Action::GoCue(id), Action::StartAt(id, 50), Action::StartCue(starts_id)]
    {
        rig.act(action);
        assert!(rig.active().is_empty(), "{action:?}");
        assert_eq!(rig.runner.take_notices(), [Notice::Disarmed { cue: number("1") }], "{action:?}");
    }
    assert_eq!(rig.playhead().as_deref(), Some("2"), "where the playhead passes on to");
}

#[test]
fn a_chain_runs_on_past_a_disarmed_cue_with_its_waits() {
    let mut waits = disarmed(with_follow(sound("2", "len5000.wav"), FollowWhen::After { secs: 0.2 }));
    waits.pre_wait = 0.1;
    let cues = vec![
        with_follow(sound("1", "len1000.wav"), FollowWhen::Start),
        waits,
        with_follow(sound("3", "len1000.wav"), FollowWhen::Start),
        // Its end is now.
        disarmed(with_follow(sound("4", "len5000.wav"), FollowWhen::End)),
        sound("5", "len1000.wav"),
        with_follow(sound("6", "len1000.wav"), FollowWhen::Start),
        // A chain ends at a disarmed cue that starts nothing.
        disarmed(sound("7", "len1000.wav")),
        sound("8", "len1000.wav"),
    ];
    let mut rig = Rig::new(cues);
    rig.act(Action::Go);
    assert_eq!((rig.active(), rig.playhead().as_deref()), (vec!["1".to_owned()], Some("6")));
    rig.run(290);
    assert_eq!(rig.active(), ["1"]);
    rig.run(20);
    assert_eq!(rig.active(), ["1", "3", "5"]);
    rig.act(Action::Go);
    assert_eq!((rig.active().last().map(String::as_str), rig.playhead().as_deref()), (Some("6"), Some("8")));
}

#[test]
fn the_playhead_moves_by_scenes() {
    let mut rig = Rig::new(vec![
        sound("1", "len200.wav"),
        sound("2", "len200.wav"),
        scene("Akt 2"),
        scene("Szene 1"),
        sound("3", "len200.wav"),
        sound("4", "len200.wav"),
        scene("Szene 2"),
        sound("5", "len200.wav"),
        sound("6", "len200.wav"),
    ]);
    rig.act(Action::SceneNext);
    assert_eq!(rig.playhead().as_deref(), Some("3"), "past both markers");
    rig.act(Action::SceneNext);
    assert_eq!(rig.playhead().as_deref(), Some("5"));
    rig.act(Action::SceneNext);
    assert_eq!(rig.playhead().as_deref(), Some("6"), "past the last scene's start: its last cue");
    rig.act(Action::ScenePrev);
    assert_eq!(rig.playhead().as_deref(), Some("5"), "to the start of its own scene");
    rig.act(Action::ScenePrev);
    assert_eq!(rig.playhead().as_deref(), Some("3"), "from a scene's start, to the one before");
    rig.act(Action::ScenePrev);
    assert_eq!(rig.playhead().as_deref(), Some("1"), "the cues before the first marker are a scene");
    rig.act(Action::ScenePrev);
    assert_eq!(rig.playhead().as_deref(), Some("1"));
    rig.act(Action::SetPlayhead(id_of(&rig, "6")));
    rig.act(Action::Go);
    assert_eq!(rig.playhead(), None);
    rig.act(Action::SceneNext);
    assert_eq!(rig.playhead(), None, "at the end it stays");
    rig.act(Action::ScenePrev);
    assert_eq!(rig.playhead().as_deref(), Some("5"));
}

#[test]
fn the_playhead_goes_to_the_first_cue_that_runs() {
    let mut rig =
        Rig::new(vec![sound("1", "len200.wav"), sound("2", "len5000.wav"), sound("3", "len5000.wav")]);
    rig.act(Action::PlayheadToRunning);
    assert_eq!(rig.playhead().as_deref(), Some("1"), "nothing runs: it stays");
    rig.act(Action::SetPlayhead(id_of(&rig, "2")));
    rig.act(Action::Go);
    rig.act(Action::Go);
    rig.run(20);
    rig.act(Action::PauseCue(id_of(&rig, "2")));
    assert_eq!(rig.playhead(), None);
    rig.act(Action::PlayheadToRunning);
    assert_eq!(rig.playhead().as_deref(), Some("2"), "a paused cue counts");
}

#[test]
fn go_to_a_cue_moves_the_playhead_and_goes_unless_locked_out() {
    let mut rig =
        Rig::new(vec![sound("1", "len5000.wav"), sound("2", "len5000.wav"), sound("3", "len5000.wav")]);
    let mut settings = rig.runner.settings().clone();
    settings.go_lockout = 0.3;
    rig.runner.set_settings(settings);
    rig.act(Action::GoCue(id_of(&rig, "2")));
    rig.run(20);
    assert_eq!(rig.active(), ["2"]);
    assert_eq!(rig.playhead().as_deref(), Some("3"));
    rig.act(Action::GoCue(id_of(&rig, "1")));
    rig.run(20);
    assert_eq!(rig.active(), ["2"]);
    assert_eq!(rig.playhead().as_deref(), Some("3"), "a refused GO leaves the playhead too");
    assert_eq!(rig.runner.state(rig.now()).go_rejected, 1);
}

#[test]
fn chains_run_on_past_scene_markers() {
    let mut rig = Rig::new(vec![
        with_follow(sound("1", "len500.wav"), FollowWhen::Start),
        scene("Akt 2"),
        with_follow(sound("2", "len100.wav"), FollowWhen::End),
        scene("Szene 2"),
        sound("3", "len500.wav"),
        sound("4", "len500.wav"),
    ]);
    rig.act(Action::Go);
    assert_eq!(rig.playhead().as_deref(), Some("4"), "past the whole chain");
    rig.run(20);
    assert_eq!(rig.active(), ["1", "2"]);
    rig.run(150);
    assert_eq!(rig.active(), ["1", "3"]);
}

#[test]
fn a_go_to_on_a_scene_marker_goes_to_the_cue_after_it() {
    let act = scene("Akt 2");
    let target = act.id;
    let go_to = |start| {
        let mut c = control("1", CueKind::GoTo(GoToCue { target: Some(target), start }));
        c.title = "Gehe zu".into();
        c
    };
    let mut rig =
        Rig::new(vec![go_to(false), sound("2", "len500.wav"), act.clone(), sound("3", "len500.wav")]);
    rig.act(Action::Go);
    assert_eq!(rig.playhead().as_deref(), Some("3"));
    let mut rig = Rig::new(vec![go_to(true), sound("2", "len500.wav"), act, sound("3", "len500.wav")]);
    rig.act(Action::Go);
    rig.run(20);
    assert_eq!(rig.active(), ["3"]);
    assert_eq!(rig.playhead(), None);
}

#[test]
fn a_placeholder_plays_nothing_and_keeps_the_chain() {
    let mut placeholder = with_follow(sound("1", ""), FollowWhen::End);
    placeholder.title = "Gewitter".into();
    let mut rig = Rig::new(vec![placeholder, sound("2", "len500.wav")]);
    let (first, second) = (rig.runner.show().cues[0].id, rig.runner.show().cues[1].id);
    assert!(rig.runner.is_armed(first), "nothing to load");
    rig.wait_armed(second);
    rig.act(Action::Go);
    rig.run(20);
    assert_eq!(rig.active(), ["2"]);
    let notices = rig.runner.take_notices();
    assert_eq!(
        notices,
        [Notice::Placeholder {
            cue: CueName { number: "1".into(), title: "Gewitter".into(), trigger_of: None }
        }]
    );
    assert!(rig.loader.loads.lock().unwrap().iter().all(|p| p.ends_with("len500.wav")), "loads no file");
}

#[test]
fn a_start_past_the_end_of_the_file_fails_the_start_cue_only() {
    let target = with_sound(sound("1", "len1000.wav"), |s| s.start = 5.0);
    let start = start_cue("2", Targets::Cues(vec![target.id]), Some(0.5));
    let mut rig = Rig::new(vec![start, target]);
    rig.act(Action::Go);
    rig.run(20);
    assert!(rig.active().is_empty());
    let notices = rig.runner.take_notices();
    assert!(
        notices.iter().any(|n| matches!(n, Notice::CueFailed { cue, .. } if cue.number == "1")),
        "{notices:?}"
    );
}

#[test]
fn a_long_chain_of_instant_cues_does_not_overflow_the_stack() {
    let cues = (0..2000).map(|i| with_follow(osc_cue(&i.to_string(), None, &["/a"]), FollowWhen::Start));
    let mut rig = Rig::new(cues.chain([sound("last", "len500.wav")]).collect());
    rig.act(Action::Go);
    rig.run(20);
    assert_eq!(rig.active(), ["last"]);
}

#[test]
fn start_cues_branching_into_a_loop_are_broken_off_at_once() {
    // Four cues each starting their own group: every way through would be 4^16.
    let mut group = group_of("1", GroupMode::All, Vec::new());
    let id = group.id;
    if let CueKind::Group(g) = &mut group.kind {
        g.cues = (0..4).map(|i| start_cue(&i.to_string(), Targets::Cues(vec![id]), None)).collect();
    }
    let mut rig = Rig::new(vec![group, sound("2", "len500.wav")]);
    rig.act(Action::Go);
    assert_eq!(rig.runner.take_notices(), [Notice::StartLoop { cue: number("0") }]);
    rig.act(Action::Go);
    rig.run(20);
    assert_eq!(rig.active(), ["2"]);
}

#[test]
fn timers_due_together_fire_in_the_order_they_were_due() {
    let after = |number: &str, secs: f64| {
        let mut c = sound(number, "len5000.wav");
        c.pre_wait = secs;
        c
    };
    let mut rig = Rig::new(vec![after("1", 0.3), after("2", 0.1), after("3", 0.2)]);
    (0..3).for_each(|_| rig.act(Action::Go));
    // The show thread stalls past all three.
    rig.ms += 500;
    rig.run(10);
    assert_eq!(rig.active(), ["2", "3", "1"]);
}

#[test]
fn the_waits_of_a_long_chain_do_not_drift() {
    // Waits of 15 ms, looked at every 10 ms; in groups and alone, as a
    // cue's own time and as a pre-wait.
    let mut cues = Vec::new();
    for i in 0..10 {
        cues.push(with_follow(wait(&i.to_string(), 0.015), FollowWhen::End));
        let inside = group_of("g", GroupMode::All, vec![wait("w", 0.015)]);
        cues.push(with_follow(inside, FollowWhen::End));
        let mut late = osc_cue("o", None, &["/a"]);
        late.pre_wait = 0.015;
        cues.push(with_follow(late, FollowWhen::After { secs: 0.015 }));
    }
    cues.push(sound("last", "len500.wav"));
    let mut rig = Rig::new(cues);
    rig.act(Action::Go);
    // 10 · 4 · 15 ms.
    rig.run(590);
    assert!(rig.active().is_empty());
    rig.run(20);
    assert_eq!(rig.active(), ["last"]);
}

#[test]
fn after_a_long_stall_a_chain_counts_from_now() {
    let step = |number: &str| with_follow(wait(number, 0.1), FollowWhen::End);
    let mut rig = Rig::new(vec![step("1"), step("2"), step("3"), sound("4", "len500.wav")]);
    rig.act(Action::Go);
    rig.run(50);
    rig.ms += 1000;
    rig.run(10);
    assert_eq!(rig.runner.state(rig.now()).fading[0].cue, id_of(&rig, "2"), "not all at once");
    rig.run(190);
    assert!(rig.active().is_empty());
    rig.run(20);
    assert_eq!(rig.active(), ["4"]);
}

#[test]
fn a_wait_or_fade_that_starts_itself_again_goes_on() {
    let music = with_follow(sound("0", "len9000.wav"), FollowWhen::Start);
    let to_music = Targets::Cues(vec![music.id]);
    for step in [wait("1", 0.3), fade("1", to_music, VolumeAction::FadeTo, Some(0.3))] {
        let step = with_follow(step, FollowWhen::End);
        let id = step.id;
        let mut rig = Rig::new(vec![music.clone(), step, go_to("2", Some(id), true)]);
        rig.act(Action::Go);
        for _ in 0..5 {
            rig.run(300);
            assert_eq!(rig.runner.state(rig.now()).fading.len(), 1);
        }
        let notices = rig.runner.take_notices();
        assert!(!notices.iter().any(|n| matches!(n, Notice::AlreadyRunning { .. })), "{notices:?}");
    }
}

/// Each of its two targets leads back to it, in no time or after a while: that must not double with each round.
#[test]
fn a_start_cue_that_comes_back_in_two_ways_does_not_hold_up_the_program() {
    for (when, ms) in [(FollowWhen::BeforeEnd { secs: 0.0 }, 100), (FollowWhen::AfterEnd { secs: 0.1 }, 4000)]
    {
        // (With nothing to fade it is over at once.)
        let step = with_follow(pan_cue("1", Targets::Cues(vec![]), 0.5, 0.2), when);
        let back = start_cue("2", Targets::Cues(vec![step.id, step.id]), None);
        let mut rig = Rig::new(vec![step, back]);
        let began = Instant::now();
        rig.act(Action::Go);
        rig.run(ms);
        assert!(began.elapsed() < Duration::from_secs(2), "{when:?}: {:?}", began.elapsed());
        assert!(following(&rig).len() <= 1);
    }
}
