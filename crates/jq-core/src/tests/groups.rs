//! Groups and what ends or goes on with them.

use super::*;

#[test]
fn group_starts_all_its_cues_on_one_go() {
    let mut rig = Rig::new(vec![
        group_of(
            "1",
            GroupMode::All,
            vec![
                // Continue settings do not apply inside an all-at-once group.
                with_follow(sound("1a", "len300.wav"), FollowWhen::Start),
                sound("1b", "len300.wav"),
            ],
        ),
        sound("2", "len300.wav"),
    ]);
    rig.act(Action::Go);
    rig.run(20);
    let mut active = rig.active();
    active.sort();
    assert_eq!(active, ["1a", "1b"]);
    assert_eq!(rig.playhead().as_deref(), Some("2"));
    assert!(rig.runner.take_notices().iter().all(|n| !matches!(n, Notice::AlreadyRunning { .. })));
}

#[test]
fn sequence_group_chains_its_cues_and_follows_when_done() {
    let mut rig = Rig::new(vec![
        with_follow(
            group_of(
                "1",
                GroupMode::Sequence,
                vec![with_follow(sound("1a", "len200.wav"), FollowWhen::End), sound("1b", "len200.wav")],
            ),
            FollowWhen::End,
        ),
        sound("2", "len300.wav"),
    ]);
    rig.act(Action::Go);
    rig.run(100);
    assert_eq!(rig.active(), ["1a"]);
    rig.run(150);
    assert_eq!(rig.active(), ["1b"], "inside the group, one follows the other");
    rig.run(200);
    assert_eq!(rig.active(), ["2"], "the group's own follow after its last cue");
}

#[test]
fn fade_out_on_a_group_ends_its_cues_not_started_yet() {
    let mut waiting = sound("2b", "len2000.wav");
    waiting.pre_wait = 0.5;
    let sequence = group_of(
        "1",
        GroupMode::Sequence,
        vec![with_follow(sound("1a", "len300.wav"), FollowWhen::End), sound("1b", "len2000.wav")],
    );
    let all = group_of("2", GroupMode::All, vec![sound("2a", "len2000.wav"), waiting]);
    let targets = Targets::Cues(vec![sequence.id, all.id]);
    let mut rig = Rig::new(vec![
        with_follow(sequence, FollowWhen::Start),
        all,
        fade("3", targets, VolumeAction::FadeOut, Some(0.1)),
    ]);
    rig.act(Action::Go);
    rig.run(100);
    let mut active = rig.active();
    active.sort();
    assert_eq!(active, ["1a", "2a"]);
    rig.act(Action::Go);
    rig.run(600);
    assert!(rig.active().is_empty(), "1b and 2b must not start: {:?}", rig.active());
}

#[test]
fn stopping_or_fading_a_group_reaches_its_cues() {
    let group = group_of("1", GroupMode::All, vec![sound("1a", "len2000.wav"), sound("1b", "len2000.wav")]);
    let id = group.id;
    let mut rig = Rig::new(vec![group.clone()]);
    rig.act(Action::Go);
    rig.run(20);
    rig.act(Action::StartCue(id));
    // Swallowed silently (second trigger "ignore").
    assert!(!rig.runner.take_notices().iter().any(|n| matches!(n, Notice::AlreadyRunning { .. })));
    rig.act(Action::StopCue(id));
    rig.run(20);
    assert!(rig.active().is_empty());

    let mut rig =
        Rig::new(vec![group, fade("2", Targets::Cues(vec![id]), VolumeAction::FadeOut, Some(0.05))]);
    rig.act(Action::Go);
    rig.run(20);
    rig.act(Action::Go);
    rig.run(100);
    assert!(rig.active().is_empty(), "a fade cue aimed at the group fades its cues");
}

#[test]
fn cue_after_a_following_group_is_armed() {
    let mut rig = Rig::new(vec![
        with_follow(
            group_of(
                "1",
                GroupMode::Sequence,
                vec![with_follow(sound("1a", "len200.wav"), FollowWhen::End), sound("1b", "len201.wav")],
            ),
            FollowWhen::End,
        ),
        sound("2", "len300.wav"),
    ]);
    let (group, second) = (rig.runner.show().cues[0].id, rig.runner.show().cues[1].id);
    rig.wait_armed(group);
    rig.act(Action::Go);
    rig.runner.finish_loading();
    assert!(rig.runner.is_armed(second));
    rig.run(500);
    assert_eq!(rig.active(), ["2"]);
    assert_eq!(not_armed_warnings(&mut rig), []);
}

#[test]
fn toggling_a_group_pauses_all_of_it_while_anything_plays() {
    let mut rig = Rig::new(vec![group_of(
        "G",
        GroupMode::All,
        vec![sound("a", "len1000.wav"), sound("b", "len1000.wav")],
    )]);
    rig.act(Action::Go);
    rig.run(50);
    rig.act(Action::PauseCue(id_of(&rig, "a")));
    rig.act(Action::TogglePauseCue(id_of(&rig, "G")));
    let paused = |rig: &Rig| rig.runner.state(rig.now()).active.iter().map(|a| a.paused).collect::<Vec<_>>();
    assert_eq!(paused(&rig), [true, true]);
    rig.act(Action::TogglePauseCue(id_of(&rig, "G")));
    assert_eq!(paused(&rig), [false, false]);
}

#[test]
fn a_sequence_group_chains_by_mixed_points() {
    let mut rig = Rig::new(vec![group_of(
        "1",
        GroupMode::Sequence,
        vec![
            with_follow(sound("1a", "len1000.wav"), FollowWhen::After { secs: 0.2 }),
            with_follow(sound("1b", "len300.wav"), FollowWhen::BeforeEnd { secs: 0.1 }),
            sound("1c", "len300.wav"),
        ],
    )]);
    rig.act(Action::Go);
    rig.run(190);
    assert_eq!(rig.active(), ["1a"]);
    rig.run(20);
    assert_eq!(sorted(rig.active()), ["1a", "1b"]);
    rig.run(200);
    assert_eq!(sorted(rig.active()), ["1a", "1b", "1c"], "100 ms before 1b ends");
}

#[test]
fn a_go_to_cue_starts_a_group_whole() {
    let group = group_of("2", GroupMode::All, vec![sound("2a", "len300.wav"), sound("2b", "len300.wav")]);
    let mut rig = Rig::new(vec![go_to("1", Some(group.id), true), group, sound("3", "len300.wav")]);
    rig.act(Action::Go);
    rig.run(20);
    assert_eq!(sorted(rig.active()), ["2a", "2b"]);
    assert_eq!(rig.playhead().as_deref(), Some("3"));
}

#[test]
fn a_group_keeps_its_later_cues_armed_while_it_starts() {
    // The outer group starts 6.3.1 before the wait in 6.3.2 sets its timer;
    // arming in between dropped the inner group's files.
    let inner = group_of(
        "6.3.2.2",
        GroupMode::All,
        vec![sound("6.3.2.2.1", "len5000.wav"), sound("6.3.2.2.2", "len8000.wav")],
    );
    let sequence = group_of(
        "6.3.2",
        GroupMode::Sequence,
        vec![with_follow(wait("6.3.2.1", 0.5), FollowWhen::End), inner],
    );
    let outer = group_of("6.3", GroupMode::All, vec![sound("6.3.1", "len20000.wav"), sequence]);
    let id = outer.id;
    let mut rig = Rig::new(vec![outer, sound("6.4", "len300.wav")]);
    rig.wait_armed(id);
    rig.act(Action::Go);
    rig.run(1000);
    assert_eq!(sorted(rig.active()), ["6.3.1", "6.3.2.2.1", "6.3.2.2.2"]);
    let notices = rig.runner.take_notices();
    assert!(notices.is_empty(), "{notices:?}");
    assert_eq!(rig.loader.loads.lock().unwrap().len(), 4, "every file loaded once");
}

#[test]
fn pause_cue_holds_a_group_and_toggle_decides_for_all_targets() {
    let a = sound("a", "len5000.wav");
    let b = sound("b", "len5000.wav");
    let (ida, idb) = (a.id, b.id);
    let group = control("1", CueKind::Group(GroupCue { mode: GroupMode::All, cues: vec![a, b] }));
    let gid = group.id;
    let mut rig = Rig::new(vec![
        group,
        pause_cue("2", Targets::Cues(vec![gid]), PauseAction::Pause),
        pause_cue("3", Targets::Cues(vec![ida, idb]), PauseAction::Toggle),
        pause_cue("4", Targets::All(AllKeyword::All), PauseAction::Resume),
    ]);
    rig.act(Action::Go);
    rig.run(50);
    rig.act(Action::Go);
    rig.run(20);
    assert_eq!(paused(&rig), [true, true]);
    rig.act(Action::ResumeCue(ida));
    rig.run(20);
    rig.act(Action::Go);
    rig.run(20);
    assert_eq!(paused(&rig), [true, true], "one played, so toggle pauses both");
    rig.act(Action::Go);
    rig.run(20);
    assert_eq!(paused(&rig), [false, false]);
}

#[test]
fn running_roots_are_the_cues_in_no_group_that_run() {
    let mut group =
        Cue::new(CueKind::Group(GroupCue { cues: vec![sound("2.1", "len1000.wav")], ..GroupCue::default() }));
    group.number = "2".into();
    let ids = [sound("1", "len1000.wav"), group, sound("3", "len1000.wav")];
    let wanted = [ids[0].id, ids[1].id];
    let mut rig = Rig::new(ids.to_vec());
    assert!(rig.runner.running_roots().is_empty());
    rig.act(Action::Go);
    rig.act(Action::Go);
    rig.run(100);
    assert_eq!(rig.runner.running_roots(), wanted, "the group, not the cue in it");
    rig.act(Action::PauseAll);
    rig.run(100);
    assert_eq!(rig.runner.running_roots(), wanted, "paused ones too");
    rig.act(Action::StopAll);
    rig.run(100);
    assert!(rig.runner.running_roots().is_empty());
}

#[test]
fn a_group_whose_cues_are_stopped_for_another_starts_no_next_cue() {
    let stops = [
        with_others(sound("3", "len5000.wav"), effect(OthersAction::FadeOut, 0.1)),
        stop_cue("3", Targets::Bus { bus: "main".into() }),
        fade("3", Targets::All(AllKeyword::All), VolumeAction::FadeOut, Some(0.1)),
    ];
    for stop in stops {
        let group = with_follow(
            group_of("1", GroupMode::Sequence, vec![sound("a", "len5000.wav"), sound("b", "len5000.wav")]),
            FollowWhen::End,
        );
        let mut rig = Rig::new(vec![group, sound("2", "len5000.wav"), stop]);
        rig.act(Action::Go);
        rig.run(100);
        rig.act(Action::Go);
        rig.run(300);
        assert!(!rig.active().contains(&"2".to_string()), "{:?}", rig.active());
        assert!(!rig.active().contains(&"a".to_string()));
    }
}

#[test]
fn a_group_goes_on_where_only_one_of_its_busses_is_stopped() {
    let other = with_sound(sound("b", "len400.wav"), |s| s.busses = vec![BusSend::new("b")]);
    let group =
        with_follow(group_of("1", GroupMode::All, vec![sound("a", "len5000.wav"), other]), FollowWhen::End);
    let stop = stop_cue("3", Targets::Bus { bus: "main".into() });
    let mut rig = Rig::new(vec![group, sound("2", "len5000.wav"), stop]);
    rig.add_busses(&["b"]);
    rig.act(Action::Go);
    rig.run(100);
    rig.act(Action::Go);
    rig.run(100);
    assert_eq!(rig.active(), ["b"]);
    rig.run(400);
    assert_eq!(rig.active(), ["2"], "follows the end of the rest");
}

#[test]
fn a_group_is_not_over_while_a_follow_timer_in_it_runs() {
    let a = with_follow(sound("a", "len200.wav"), FollowWhen::After { secs: 0.5 });
    let group =
        with_follow(group_of("1", GroupMode::Sequence, vec![a, sound("b", "len200.wav")]), FollowWhen::End);
    let id = group.id;
    let mut rig = Rig::new(vec![group, sound("2", "len5000.wav")]);
    rig.act(Action::Go);
    rig.run(300);
    assert!(rig.active().is_empty(), "a is over, b still to come: {:?}", rig.active());
    rig.act(Action::StartCue(id));
    rig.run(50);
    assert!(rig.active().is_empty(), "the group runs already");
    rig.run(250);
    assert_eq!(rig.active(), ["b"]);
    rig.run(200);
    assert_eq!(rig.active(), ["2"]);
}

#[test]
fn deleting_a_running_group_starts_nothing() {
    let group =
        with_follow(group_of("1", GroupMode::Sequence, vec![sound("a", "len500.wav")]), FollowWhen::End);
    let mut rig = Rig::new(vec![group, sound("2", "len5000.wav")]);
    rig.act(Action::Go);
    rig.run(100);
    let mut show = rig.runner.show().clone();
    show.cues.remove(0);
    rig.runner.set_show(show);
    rig.run(20);
    assert_eq!(rig.runner.state(rig.now()).active.len(), 1, "only the cue that was running");
    rig.run(600);
    assert!(rig.active().is_empty());
}

#[test]
fn deleting_a_cue_that_waits_ends_its_wait() {
    let mut late = sound("1", "len500.wav");
    late.pre_wait = 60.0;
    let mut rig = Rig::new(vec![late, sound("2", "len500.wav")]);
    rig.act(Action::Go);
    rig.run(20);
    assert!(!rig.runner.is_quiet());
    let mut show = rig.runner.show().clone();
    show.cues.remove(0);
    rig.runner.set_show(show);
    rig.run(20);
    assert!(rig.runner.is_quiet());
}

/// Deleted, or moved out to the end of the list.
#[test]
fn taking_the_only_running_cue_out_of_a_group_starts_nothing() {
    for moved in [false, true] {
        let inside = vec![sound("a", "len3000.wav"), sound("b", "len100.wav")];
        let group = with_follow(group_of("1", GroupMode::All, inside), FollowWhen::End);
        let mut rig = Rig::new(vec![group, sound("2", "len9000.wav")]);
        rig.act(Action::Go);
        rig.run(300);
        let mut show = rig.runner.show().clone();
        let CueKind::Group(group) = &mut show.cues[0].kind else { panic!("not a group") };
        let taken = group.cues.remove(0);
        if moved {
            show.cues.push(taken);
        }
        rig.runner.set_show(show);
        rig.run(100);
        assert_eq!(rig.runner.state(rig.now()).active.len(), 1, "only the cue that was running");
    }
}

#[test]
fn stopping_the_only_running_cue_of_a_group_starts_no_next_cue() {
    type Stop = fn(CueId) -> Action;
    let stops: [Stop; 2] = [Action::StopCue, Action::FadeCue];
    for (mode, stop) in [GroupMode::All, GroupMode::Sequence].into_iter().flat_map(|m| stops.map(|s| (m, s)))
    {
        for at in [FollowWhen::End, FollowWhen::After { secs: 0.3 }] {
            let inner = with_follow(group_of("g", mode, vec![sound("a", "len5000.wav")]), FollowWhen::End);
            let outer =
                with_follow(group_of("1", GroupMode::Sequence, vec![inner, sound("b", "len5000.wav")]), at);
            let mut rig = Rig::new(vec![outer, sound("2", "len5000.wav")]);
            rig.runner.set_settings(LocalSettings { fade_all: 0.1, ..rig.runner.settings().clone() });
            rig.act(Action::Go);
            rig.run(100);
            rig.act(stop(id_of(&rig, "a")));
            assert!(rig.runner.state(rig.now()).following.is_empty());
            rig.run(500);
            assert!(rig.active().is_empty(), "{mode:?} {at:?}: {:?}", rig.active());
        }
    }
}

#[test]
fn a_stop_cue_a_gap_or_a_wait_in_a_group_ends_its_chain_too() {
    for (inside, runs) in [
        (sound("a", "len5000.wav"), 100),
        (playlist("a", &["len100.wav", "len100.wav"], 1.0, false), 300),
        (wait("a", 5.0), 100),
    ] {
        let stops = [
            stop_cue("3", Targets::Cues(vec![inside.id])),
            fade("3", Targets::Cues(vec![inside.id]), VolumeAction::FadeOut, Some(0.1)),
        ];
        for stop in stops {
            let group = group_of("1", GroupMode::All, vec![inside.clone()]);
            let mut rig =
                Rig::new(vec![with_follow(group, FollowWhen::End), sound("2", "len5000.wav"), stop]);
            rig.act(Action::Go);
            rig.run(runs);
            rig.act(Action::Go);
            rig.run(300);
            assert!(rig.active().is_empty(), "{:?}", rig.active());
        }
    }
}

#[test]
fn a_group_goes_on_after_a_stop_while_something_in_it_still_runs_by_itself() {
    let group = group_of("1", GroupMode::All, vec![sound("a", "len5000.wav"), sound("b", "len400.wav")]);
    let mut rig = Rig::new(vec![with_follow(group, FollowWhen::End), sound("2", "len5000.wav")]);
    rig.act(Action::Go);
    rig.run(100);
    rig.act(Action::StopCue(id_of(&rig, "a")));
    rig.run(100);
    assert_eq!(rig.active(), ["b"]);
    rig.run(300);
    assert_eq!(rig.active(), ["2"], "b ended by itself");
}

#[test]
fn a_group_that_stops_its_own_cue_goes_on_as_built() {
    let music = with_follow(sound("a", "len5000.wav"), FollowWhen::After { secs: 0.1 });
    let targets = || Targets::Cues(vec![music.id]);
    for last in [stop_cue("b", targets()), fade("b", targets(), VolumeAction::FadeOut, Some(0.1))] {
        let group = group_of("1", GroupMode::Sequence, vec![music.clone(), last]);
        let mut rig = Rig::new(vec![with_follow(group, FollowWhen::End), sound("2", "len5000.wav")]);
        rig.act(Action::Go);
        rig.run(400);
        assert_eq!(rig.active(), ["2"]);
    }
}

#[test]
fn stopping_a_cue_a_fade_in_the_group_moves_ends_the_chain() {
    let a = with_follow(sound("a", "len5000.wav"), FollowWhen::Start);
    let mut down = fade("b", Targets::Cues(vec![a.id]), VolumeAction::FadeTo, Some(3.0));
    if let CueKind::Volume(v) = &mut down.kind {
        v.volume_db = Some(-20.0);
    }
    let group = group_of("1", GroupMode::Sequence, vec![a, down]);
    let mut rig = Rig::new(vec![with_follow(group, FollowWhen::End), sound("2", "len5000.wav")]);
    rig.act(Action::Go);
    rig.run(100);
    rig.act(Action::StopCue(id_of(&rig, "a")));
    rig.run(300);
    assert!(rig.active().is_empty() && rig.runner.state(rig.now()).fading.is_empty());
}

#[test]
fn the_playhead_and_jumps_take_the_group_of_a_cue() {
    let group = group_of("2", GroupMode::All, vec![sound("2.1", "len2000.wav"), sound("2.2", "len2000.wav")]);
    let (id, inner) = (group.id, group_cues(&group)[1].id);
    let mut rig = Rig::new(vec![sound("1", "len100.wav"), group]);
    rig.act(Action::SetPlayhead(inner));
    assert_eq!(rig.runner.playhead_cue(), Some(id), "the group it is in");
    rig.act(Action::Go);
    rig.run(1000);
    let mut settings = rig.runner.settings().clone();
    settings.jump_back = 0.5;
    rig.runner.set_settings(settings);
    let before = elapsed(&rig, "2.1");
    rig.act(Action::JumpBack(id));
    for cue in ["2.1", "2.2"] {
        assert!((before - elapsed(&rig, cue) - 0.5).abs() < 0.05, "{cue}");
    }
}

/// A cue that is to follow one outside the group was moved into it: the group counts as running by it.
#[test]
fn a_group_started_anew_drops_what_a_cue_outside_is_still_to_start_in_it() {
    let before = with_follow(wait("A", 0.1), FollowWhen::AfterEnd { secs: 5.0 });
    let moved = sound("B", "len1000.wav");
    let inside = vec![sound("C", "len3000.wav")];
    let group = with_second(group_of("G", GroupMode::All, inside), SecondTrigger::Restart);
    let id = group.id;
    let mut rig = Rig::new(vec![before, moved.clone(), group]);
    rig.act(Action::Go);
    rig.run(500);
    let mut show = rig.runner.show().clone();
    show.cues.remove(1);
    let CueKind::Group(group) = &mut show.cues[1].kind else { panic!("not a group") };
    group.cues.push(moved);
    rig.runner.set_show(show);
    rig.act(Action::StartCue(id));
    rig.run(100);
    assert_eq!(rig.active(), ["C", "B"]);
}

/// Or the audio device might be opened again meanwhile, and the next cue never started.
#[test]
fn nothing_is_idle_while_a_group_with_a_wait_is_still_to_be_followed() {
    let group = with_follow(group_of("1", GroupMode::All, vec![wait("a", 0.3)]), FollowWhen::End);
    let mut rig = Rig::new(vec![group, sound("2", "len100.wav")]);
    rig.act(Action::Go);
    rig.run(100);
    assert!(!rig.runner.is_idle());
    rig.run(250);
    assert_eq!(rig.active(), ["2"]);
    rig.run(200);
    assert!(rig.runner.is_idle());
}
