//! What is told to be wrong with a cue, and how long it lasts.

use super::*;
use jq_show::VolumeAction;

#[test]
fn triggers_are_checked_against_fixed_and_global_keys() {
    let settings = LocalSettings::default();
    let mut cue = Cue::new(CueKind::Sound(SoundCue::new("a.wav")));
    let inner = Cue::new(CueKind::Sound(SoundCue::new("b.wav")));
    let group = Cue::new(CueKind::Group(GroupCue { cues: vec![inner.clone()], ..GroupCue::default() }));
    let show = Show { cues: vec![cue.clone(), group], ..Show::default() };
    let check = |mut cue: Cue| check_triggers(&show, &settings, &mut cue).map(|()| cue);

    cue.hotkey = Some(Chord::new("Space", " ").ctrl());
    assert!(check(cue.clone()).is_ok(), "Ctrl+Space is free");
    cue.hotkey = Some(Chord::new("Space", " "));
    assert_eq!(
        check(cue.clone()).unwrap_err(),
        AppError::HotkeyGlobal { key: Chord::new("Space", " "), action: ControlAction::Go }.into()
    );
    cue.hotkey = Some(Chord::new("KeyY", "z").ctrl());
    assert!(check(cue.clone()).is_err(), "Ctrl+Z (QWERTZ) undoes");
    cue.hotkey = Some(Chord::new("", ""));
    assert_eq!(check(cue.clone()).unwrap().hotkey, None, "an empty key is none");
    let mut nested = inner.clone();
    nested.hotkey = Some(Chord::new("F5", ""));
    assert!(check(nested).is_err(), "main list only");

    // A trigger bound globally is refused, and a problem once the binding comes later.
    let note = jq_core::midi::MidiTrigger::Note { channel: 0, note: 60 };
    cue.hotkey = Some(Chord::new("F5", ""));
    cue.midi_trigger = Some(note);
    assert!(check(cue.clone()).is_ok());
    assert_eq!(trigger_problems(&show, &settings, &cue), []);
    let mut bound = settings.clone();
    midi::learn(&mut bound.midi, ControlAction::Go, note);
    bound.keys.push(keys::KeyBinding { chord: Chord::new("F5", ""), action: ControlAction::StopAll });
    assert_eq!(
        trigger_problems(&show, &bound, &cue),
        [
            CueProblem::HotkeyTakenGlobally { key: Chord::new("F5", ""), action: ControlAction::StopAll },
            CueProblem::MidiTakenGlobally { action: ControlAction::Go },
        ]
    );
    cue.release_trigger = true;
    assert_eq!(trigger_problems(&show, &settings, &cue), [CueProblem::ReleaseIgnored]);
    cue.hotkey = Some(Chord::new("", "ab"));
    assert_eq!(trigger_problems(&show, &settings, &cue)[0], CueProblem::HotkeyNoKey);
}

#[test]
fn go_to_targets_stay_at_the_top_level_and_may_go_missing() {
    let inner = Cue::new(CueKind::Sound(SoundCue::new("a.wav")));
    let inner_id = inner.id;
    let group = Cue::new(CueKind::Group(GroupCue { cues: vec![inner], ..GroupCue::default() }));
    let group_id = group.id;
    let show = Show { cues: vec![group], ..Show::default() };
    let go_to = |target| Cue::new(CueKind::GoTo(GoToCue { target: Some(target), start: false }));
    assert!(check_go_to(&show, &go_to(group_id)).is_ok());
    assert!(check_go_to(&show, &go_to(inner_id)).is_err());
    let gone = CueId::new();
    assert!(check_go_to(&show, &go_to(gone)).is_ok(), "deleted meanwhile");
    assert!(!target_missing(&show, &go_to(group_id)));
    assert!(target_missing(&show, &go_to(inner_id)) && target_missing(&show, &go_to(gone)));

    let mut exit = Cue::new(CueKind::control(ControlKind::ExitLoop, Targets::Cues(vec![group_id])));
    exit.follow = Follow::new(FollowWhen::LoopExit { of: Some(inner_id) });
    assert!(!target_missing(&show, &exit));
    exit.follow.when = FollowWhen::LoopExit { of: Some(gone) };
    assert!(target_missing(&show, &exit));
}

#[test]
fn control_cues_without_a_target_count_as_missing() {
    let mut show = Show::default();
    let empty = Cue::new(CueKind::control(ControlKind::Pan, Targets::Cues(vec![])));
    assert!(target_missing(&show, &empty));
    let previous = Cue::new(CueKind::control(ControlKind::Pan, Targets::Previous(PreviousKeyword::Previous)));
    assert!(!target_missing(&show, &previous));
    let mut watch = Cue::new(CueKind::control(ControlKind::Stopwatch, Targets::Cues(vec![])));
    assert!(!target_missing(&show, &watch), "none chosen yet is no missing one");
    if let CueKind::Stopwatch(w) = &mut watch.kind {
        w.stopwatch = Some("w".into());
    }
    assert!(target_missing(&show, &watch));
    show.stopwatches.push(Stopwatch { id: "w".into(), name: "Vorstellung".into(), countdown: None });
    assert!(!target_missing(&show, &watch));
}

#[test]
fn a_start_from_past_the_end_is_a_problem() {
    let mut sound = Cue::new(CueKind::Sound(SoundCue { start: 1.0, ..SoundCue::new("kurz.wav") }));
    sound.number = "1".into();
    let mut cut = Cue::new(CueKind::Sound(SoundCue { end: Some(4.0), ..SoundCue::new("lang.wav") }));
    cut.number = "2".into();
    let mut wait = Cue::new(CueKind::Wait(WaitCue { duration: 1.0 }));
    wait.number = "3".into();
    let ids = vec![sound.id, cut.id, wait.id];
    let start = |from: f64, targets: Targets| {
        let mut c = Cue::new(CueKind::control(ControlKind::StartStop, targets));
        if let CueKind::StartStop(s) = &mut c.kind {
            s.from = Some(from);
        }
        c
    };
    let show = Show { cues: vec![sound, cut, wait], ..Show::default() };
    let length = |file: &String| Some(if file == "kurz.wav" { 2.2 } else { 300.0 });
    assert_eq!(
        start_from_problems(&show, &start(3.0, Targets::Cues(ids.clone())), length),
        [
            CueProblem::StartFromAfterEnd { time: 3.0, cue: number("1"), end: 2.2 },
            CueProblem::StartFromSoundOnly { cue: number("3") },
        ]
    );
    assert_eq!(
        start_from_problems(&show, &start(5.0, Targets::Cues(ids.clone())), length)[1],
        CueProblem::StartFromAfterEnd { time: 5.0, cue: number("2"), end: 4.0 },
        "its own end, not the file's"
    );
    assert_eq!(
        start_from_problems(&show, &start(0.5, Targets::Cues(vec![ids[0]])), length),
        [CueProblem::StartFromBeforeStart { time: 0.5, cue: number("1"), start: 1.0 }]
    );
    assert!(start_from_problems(&show, &start(1.5, Targets::Cues(vec![ids[0]])), length).is_empty());
    assert!(
        start_from_problems(&show, &start(9.0, Targets::Cues(vec![ids[0]])), |_| None).is_empty(),
        "length not known yet"
    );
}

#[test]
fn unusable_targets_are_problems() {
    let sound = Cue::new(CueKind::Sound(SoundCue::new("a.wav")));
    let sound_id = sound.id;
    let control = |kind, targets| Cue::new(CueKind::control(kind, targets));
    let mut show = Show { cues: vec![sound], ..Show::default() };
    let check = |show: &Show, cue: &Cue| target_problems(show, cue);
    let first = control(ControlKind::Pan, Targets::Previous(PreviousKeyword::Previous));
    assert_eq!(check(&show, &first), [CueProblem::NoPrevious]);
    assert!(check(&show, &control(ControlKind::Pan, Targets::Cues(vec![]))).is_empty());
    let gone = CueId::new();
    assert_eq!(
        check(&show, &control(ControlKind::Pan, Targets::Cues(vec![gone]))),
        [CueProblem::TargetDeleted]
    );
    assert_eq!(
        check(&show, &control(ControlKind::Pan, Targets::Cues(vec![sound_id, gone]))),
        [CueProblem::TargetsDeleted { gone: 1, total: 2 }]
    );
    assert!(check(&show, &control(ControlKind::Pan, Targets::All(jq_show::AllKeyword::All))).is_empty());
    assert_eq!(
        check(&show, &control(ControlKind::Volume, Targets::Bus { bus: "weg".into() })),
        [CueProblem::BusMissing { bus: "weg".into() }]
    );
    assert!(check(&show, &control(ControlKind::Volume, Targets::Bus { bus: "main".into() })).is_empty());
    let fader = |bus: &str| control(ControlKind::Volume, Targets::BusFader { bus_fader: bus.into() });
    assert_eq!(check(&show, &fader("weg")), [CueProblem::BusMissing { bus: "weg".into() }]);
    assert!(check(&show, &fader("main")).is_empty() && !target_missing(&show, &fader("main")));
    let mut start_all = control(ControlKind::StartStop, Targets::All(jq_show::AllKeyword::All));
    assert_eq!(check(&show, &start_all), [CueProblem::StartNeedsChosen]);
    if let CueKind::StartStop(s) = &mut start_all.kind {
        s.action = jq_show::StartStopAction::Stop;
    }
    assert!(check(&show, &start_all).is_empty(), "stopping all is fine");

    // Start cues starting themselves, directly or in a ring; a pre-wait breaks the ring.
    let mut own = control(ControlKind::StartStop, Targets::Cues(vec![]));
    if let CueKind::StartStop(s) = &mut own.kind {
        s.targets = Targets::Cues(vec![own.id]);
    }
    let mut a = control(ControlKind::StartStop, Targets::Cues(vec![]));
    let b = control(ControlKind::StartStop, Targets::Cues(vec![a.id]));
    if let CueKind::StartStop(s) = &mut a.kind {
        s.targets = Targets::Cues(vec![b.id]);
    }
    show.cues.extend([own.clone(), a.clone(), b]);
    let looping = CueProblem::StartsItself;
    assert_eq!(check(&show, &own), std::slice::from_ref(&looping));
    assert_eq!(check(&show, &a), [looping]);
    show.cues.last_mut().unwrap().pre_wait = 1.0;
    assert!(check(&show, &a).is_empty(), "b waits before it starts a again");
    let stopwatch = |watch: Option<&str>| {
        let mut c = control(ControlKind::Stopwatch, Targets::Cues(vec![]));
        if let CueKind::Stopwatch(w) = &mut c.kind {
            w.stopwatch = watch.map(Into::into);
        }
        c
    };
    assert_eq!(check(&show, &stopwatch(None)), [CueProblem::NoStopwatch]);
    assert_eq!(check(&show, &stopwatch(Some("weg"))), [CueProblem::StopwatchDeleted]);
}

/// With parts a sound cue lasts as long as they do; the file keeps its own length, and the loudest part
/// counts into the show's maximum.
#[test]
fn a_cue_with_parts_lasts_as_long_as_they_do() {
    let dir = tempdir("parts-length");
    let (writer, _) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    let parts = vec![jq_show::Part::file(2.0, 4.0).times(2), jq_show::Part::silence(1.0)];
    let mut cue = Cue::new(CueKind::Sound(SoundCue { parts, ..SoundCue::new("a.wav") }));
    cue.number = "1".into();
    let id = cue.id;
    let mut jump = Cue::new(CueKind::control(ControlKind::Position, Targets::Cues(vec![id])));
    if let CueKind::Position(p) = &mut jump.kind {
        p.to = PositionTo::Absolute { secs: 6.0 };
    }
    session.editor.change(|show| show.cues = vec![cue, jump.clone()]);
    session.media.insert("a.wav".into(), MediaFile { duration: Some(30.0), ..MediaFile::new(false) });
    let info = |session: &Session| {
        session.cue_info(session.looked(), session.editor.show().cue(id).unwrap()).unwrap()
    };
    let i = info(&session);
    assert_eq!((i.file_duration, i.cue_length, i.duration), (Some(30.0), Some(5.0), Some(5.0)));
    assert!(!i.level_capped);
    let problems = session.problems(session.looked(), session.editor.show().cue(jump.id).unwrap());
    assert_eq!(
        problems,
        [Problem::Cue(CueProblem::PositionAfterEnd { time: 6.0, cue: number("1"), end: 5.0 })],
        "past the end of the parts"
    );
    // Its loudest part at +12 dB: above the show's maximum of +6.
    session.editor.change(|show| {
        if let CueKind::Sound(s) = &mut show.cues[0].kind {
            s.parts[0] = s.parts[0].gain(12.0);
        }
    });
    assert!(info(&session).level_capped);
    drop(session);
    writer.flush_all();
    let _ = std::fs::remove_dir_all(dir);
}

/// The same for a playlist's items: each lasts as long as its parts from its start, its file keeps its length and
/// version, and its loudest part counts into the show's maximum.
#[test]
fn a_playlist_item_with_parts_lasts_as_long_as_they_do() {
    let dir = tempdir("item-parts-length");
    let (writer, _) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    let mut list = PlaylistCue::new(vec!["a.wav".into(), "b.wav".into()]);
    list.items[0].parts = vec![jq_show::Part::file(2.0, 4.0).times(2), jq_show::Part::silence(1.0)];
    list.items[0].overrides.start = 1.0;
    list.gap = 0.5;
    let cue = Cue::new(CueKind::Playlist(list));
    let id = cue.id;
    session.editor.change(|show| show.cues = vec![cue]);
    let file = |duration, version| MediaFile { duration: Some(duration), version, ..MediaFile::new(false) };
    session.media.insert("a.wav".into(), file(30.0, 3));
    session.media.insert("b.wav".into(), file(2.0, 1));
    let info = |session: &Session| {
        session.cue_info(session.looked(), session.editor.show().cue(id).unwrap()).unwrap()
    };
    let i = info(&session);
    assert_eq!(i.duration, Some(4.0 + 0.5 + 2.0), "5 s of parts from 1 s on, the gap, the second file");
    assert_eq!((i.item_durations, i.item_versions), (vec![Some(30.0), Some(2.0)], vec![3, 1]));
    assert!(i.item_timing.iter().all(Vec::is_empty) && !i.level_capped);
    session.editor.change(|show| {
        if let CueKind::Playlist(p) = &mut show.cues[0].kind {
            p.items[0].parts[0] = p.items[0].parts[0].gain(12.0);
        }
    });
    assert!(info(&session).level_capped);
    drop(session);
    writer.flush_all();
    let _ = std::fs::remove_dir_all(dir);
}

/// Rate, position and loops are a file's.
#[test]
fn a_live_cue_as_target_is_a_problem_of_what_it_does_not_have() {
    let cue = live("1", LiveCue { duration: Some(10.0), ..LiveCue::new("mic") });
    let id = cue.id;
    let show = Show { cues: vec![cue], ..Show::default() };
    let of = |kind| Cue::new(CueKind::control(kind, Targets::Cues(vec![id])));
    let target = [CueProblem::TargetLive { cue: number("1") }];
    for kind in [ControlKind::Rate, ControlKind::ExitLoop] {
        assert_eq!(target_problems(&show, &of(kind)), target, "{kind:?}");
    }
    for kind in [ControlKind::Volume, ControlKind::Pan, ControlKind::Pause, ControlKind::Position] {
        assert_eq!(target_problems(&show, &of(kind)), [], "{kind:?}");
    }
    assert_eq!(position_problems(&show, &of(ControlKind::Position), |_| None), target);
    let start = |from| {
        let mut cue = of(ControlKind::StartStop);
        let CueKind::StartStop(start) = &mut cue.kind else { unreachable!() };
        start.from = Some(from);
        start_from_problems(&show, &cue, |_| None)
    };
    assert_eq!(start(5.0), []);
    assert_eq!(start(10.0), [CueProblem::StartFromAfterEnd { time: 10.0, cue: number("1"), end: 10.0 }]);
}

#[test]
fn a_live_cue_tells_its_length_and_what_is_wrong_with_its_input() {
    let dir = tempdir("live");
    let (writer, _) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    let cue = LiveCue { duration: Some(10.0), volume_db: 40.0, ..LiveCue::new("mic") };
    session.editor.change(|show| show.cues = vec![live("1", cue)]);
    session.runner.set_show(session.editor.show().clone());
    let info =
        |session: &Session| session.cue_info(session.looked(), &session.editor.show().cues[0]).unwrap();
    let unknown = Problem::Value(ValueIssue::InputUnknown { input: "mic".into() });
    assert_eq!(info(&session).problems, [unknown], "said once");
    assert_eq!((info(&session).duration, info(&session).level_capped), (Some(10.0), true));
    session.editor.change(|show| show.inputs = vec![jq_show::Input::new("mic", "Lectern")]);
    session.runner.set_show(session.editor.show().clone());
    let why = InputProblem::NotAssigned;
    assert_eq!(info(&session).problems, [Problem::Cue(CueProblem::Input { input: "Lectern".into(), why })]);
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn position_jumps_that_cannot_be_made_are_problems() {
    let mut sound = Cue::new(CueKind::Sound(SoundCue {
        marks: Mark::jumps([4.0, 8.0]),
        start: 1.0,
        ..SoundCue::new("a.wav")
    }));
    sound.number = "1".into();
    let mut bare = Cue::new(CueKind::Sound(SoundCue::new("b.wav")));
    bare.number = "2".into();
    let mut list = Cue::new(CueKind::Playlist(PlaylistCue::new(vec!["a.wav".into()])));
    list.number = "3".into();
    let ids = [sound.id, bare.id, list.id];
    let group = Cue::new(CueKind::Group(GroupCue { cues: vec![sound, bare, list], ..GroupCue::default() }));
    let group_id = group.id;
    let show = Show { cues: vec![group], ..Show::default() };
    let length = |_: &String| Some(30.0);
    let check = |to: PositionTo, targets: Vec<CueId>| {
        let mut c = Cue::new(CueKind::control(ControlKind::Position, Targets::Cues(targets)));
        if let CueKind::Position(p) = &mut c.kind {
            p.to = to;
        }
        position_problems(&show, &c, length)
    };
    assert_eq!(
        check(PositionTo::Absolute { secs: 99.0 }, vec![ids[0]]),
        [CueProblem::PositionAfterEnd { time: 99.0, cue: number("1"), end: 30.0 }]
    );
    assert_eq!(
        check(PositionTo::Absolute { secs: 0.5 }, vec![ids[0]]),
        [CueProblem::PositionBeforeStart { time: 0.5, cue: number("1"), start: 1.0 }]
    );
    assert!(check(PositionTo::Absolute { secs: 10.0 }, vec![ids[0]]).is_empty());
    assert_eq!(
        check(PositionTo::Mark { index: 3 }, vec![ids[0]]),
        [CueProblem::MarkMissing { index: 3, cue: number("1"), count: 2 }]
    );
    assert!(check(PositionTo::Mark { index: 2 }, vec![ids[0]]).is_empty());
    assert_eq!(check(PositionTo::NextMark, vec![ids[1]]), [CueProblem::NoMarks { cue: number("2") }]);
    assert!(check(PositionTo::Relative { secs: 5.0 }, vec![ids[2]]).is_empty());
    let playlist = check(PositionTo::Absolute { secs: 5.0 }, vec![ids[2]]);
    assert_eq!(playlist, [CueProblem::PositionPlaylist { cue: number("3") }]);
    // A group as target: what is inside.
    assert_eq!(check(PositionTo::PreviousMark, vec![group_id]).len(), 2, "no marks on 2, playlist 3");
}

#[test]
fn repeat_is_blocked_for_endless_cues_that_ignore_a_go() {
    let mut cue = Cue::new(CueKind::Sound(SoundCue { loop_mode: Repeat::Forever, ..SoundCue::new("a.wav") }));
    cue.repeat = Repeat::Times(2);
    assert!(repeat_blocked(&cue));
    cue.second_trigger = SecondTrigger::Restart;
    assert!(!repeat_blocked(&cue));
}

#[test]
fn previous_targets_are_found_as_playback_finds_them() {
    let sound = Cue::new(CueKind::Sound(SoundCue::new("a.wav")));
    let previous = || Targets::Previous(PreviousKeyword::Previous);
    let fade = Cue::new(CueKind::control(ControlKind::Volume, previous()));
    let mut position = Cue::new(CueKind::control(ControlKind::Position, previous()));
    if let CueKind::Position(p) = &mut position.kind {
        p.to = PositionTo::NextMark;
    }
    let show = Show { cues: vec![sound.clone(), fade.clone(), position.clone()], ..Show::default() };
    assert_eq!(chosen_targets(&show, &position), [sound.id], "the fade cue in between is passed over");
    assert!(target_problems(&show, &position).is_empty());
    assert_eq!(position_problems(&show, &position, |_| Some(10.0)).len(), 1, "the sound has no marks");

    let wait = Cue::new(CueKind::Wait(WaitCue { duration: 1.0 }));
    let show = Show { cues: vec![wait, fade.clone()], ..Show::default() };
    assert_eq!(target_problems(&show, &fade), [CueProblem::NoPrevious]);
}

#[test]
fn triggers_that_start_nothing_or_lead_back_are_reported() {
    use jq_show::CueStart;
    let at = |at| MarkPlace { item: None, at };
    let link = |at, cue| Mark::trigger(at, Some(CueStart::Link(cue)));
    let sound = |marks| Cue::new(CueKind::Sound(SoundCue { marks, ..SoundCue::new("a.wav") }));
    let started = sound(Vec::new());
    let mut music = sound(vec![Mark::jump(0.5), Mark::trigger(1.0, None), link(2.0, started.id)]);
    let mut show = Show { cues: vec![started.clone()], ..Show::default() };
    assert_eq!(mark_problems(&show, &music), [CueProblem::TriggerEmpty { place: at(1.0) }]);
    music = Cue { kind: sound(vec![link(2.0, started.id), link(3.0, CueId::new())]).kind, ..music };
    assert_eq!(mark_problems(&show, &music), [CueProblem::TriggerDeleted { place: at(3.0) }]);
    // The one started starts it in turn.
    show.cues[0].kind = sound(vec![link(1.0, music.id)]).kind;
    show.cues.push(music.clone());
    let both = [CueProblem::TriggerDeleted { place: at(3.0) }, CueProblem::TriggerCircle];
    assert_eq!(mark_problems(&show, &music), both);
    assert_eq!(mark_problems(&show, &show.cues[0]), [CueProblem::TriggerCircle]);

    // Of a playlist with the item, a circle through any of them.
    let mut list = PlaylistCue::new(vec!["a.wav".into(), "b.wav".into()]);
    list.items[1].marks = vec![Mark::trigger(1.0, None), link(2.0, show.cues[0].id)];
    let list = Cue { id: music.id, ..Cue::new(CueKind::Playlist(list)) };
    show.cues[1] = list.clone();
    let place = MarkPlace { item: Some(1), at: 1.0 };
    assert_eq!(mark_problems(&show, &list), [CueProblem::TriggerEmpty { place }, CueProblem::TriggerCircle]);
}

/// A cue that sends timecode from `start`, for so long.
fn timecode(name: &str, start: &str, duration: Option<f64>) -> Cue {
    let timecode = jq_show::TimecodeCue { start: start.parse().unwrap(), duration };
    Cue { number: name.into(), ..Cue::new(CueKind::Timecode(timecode)) }
}

#[test]
fn timecode_that_goes_nowhere_or_twice_is_a_problem() {
    let with = |mut sound: SoundCue, start: &str| {
        let start = start.parse().unwrap();
        sound.timecode = Some(jq_show::SoundTimecode { start, ..jq_show::SoundTimecode::default() });
        Cue { number: "s".into(), ..Cue::new(CueKind::Sound(sound)) }
    };
    let mut settings = LocalSettings::default();
    settings.ltc.channel = Some(2);
    let first = timecode("1", "01:00:00:00", Some(20.0));
    let of = |settings: &LocalSettings, others: Vec<Cue>, secs: Option<f64>| {
        let show = Show { cues: [vec![first.clone()], others].concat(), ..Show::default() };
        timecode_problems(&show, settings, 2, &show.cues[0], |_| secs)
    };
    let overlap = |cue: &str| [CueProblem::TimecodeOverlap { cue: number(cue) }];
    assert_eq!(of(&settings, vec![timecode("2", "01:00:20:00", Some(5.0))], None), []);
    assert_eq!(of(&settings, vec![timecode("2", "01:00:19:00", Some(5.0))], None), overlap("2"));
    // Nobody knows how far these go.
    let open = vec![timecode("2", "01:00:10:00", None), timecode("3", "time_of_day", Some(60.0))];
    assert_eq!(of(&settings, open, None), []);
    let sound = || with(SoundCue::new("a.wav"), "00:59:50:00");
    assert_eq!(of(&settings, vec![sound()], Some(10.0)), []);
    assert_eq!(of(&settings, vec![sound()], Some(11.0)), overlap("s"));
    assert_eq!(of(&settings, vec![sound()], None), [], "its length is not known yet");
    // The same again is meant to be the same.
    let mut show =
        Show { cues: vec![first.clone(), timecode("2", "01:00:00:00", Some(1.0))], ..Show::default() };
    let link = Some(jq_show::LinkId::new());
    show.cues.iter_mut().for_each(|cue| cue.link = link);
    assert_eq!(timecode_problems(&show, &settings, 2, &show.cues[0], |_| None), []);

    for (channel, channels, wrong) in [(None, 8, true), (Some(3), 2, true), (Some(3), 3, false)] {
        settings.ltc.channel = channel;
        let found = timecode_problems(&show, &settings, channels, &show.cues[0], |_| None);
        assert_eq!(found, if wrong { vec![CueProblem::TimecodeOutput { channel }] } else { vec![] });
    }
    settings.ltc.channel = None;
    let silent = Cue::new(CueKind::Sound(SoundCue::new("a.wav")));
    assert_eq!(timecode_problems(&show, &settings, 2, &silent, |_| None), []);
}

/// It makes no sound to change, but can be started, stopped, paused and faded out.
#[test]
fn a_timecode_cue_as_target_is_a_problem_of_what_changes_sound() {
    let cue = timecode("1", "01:00:00:00", Some(10.0));
    let id = cue.id;
    let show = Show { cues: vec![cue], ..Show::default() };
    let of = |kind| Cue::new(CueKind::control(kind, Targets::Cues(vec![id])));
    let target = [CueProblem::TargetTimecode { cue: number("1") }];
    for kind in [ControlKind::Pan, ControlKind::Rate, ControlKind::ExitLoop, ControlKind::Position] {
        assert_eq!(target_problems(&show, &of(kind)), target, "{kind:?}");
    }
    assert_eq!(position_problems(&show, &of(ControlKind::Position), |_| None), [], "said once");
    let mut fade = of(ControlKind::Volume);
    for (action, found) in [(VolumeAction::FadeOut, &[][..]), (VolumeAction::FadeTo, &target[..])] {
        let CueKind::Volume(volume) = &mut fade.kind else { unreachable!() };
        volume.action = action;
        assert_eq!(target_problems(&show, &fade), found);
    }
    for kind in [ControlKind::Pause, ControlKind::StartStop] {
        assert_eq!(target_problems(&show, &of(kind)), [], "{kind:?}");
    }
    let mut start = of(ControlKind::StartStop);
    let CueKind::StartStop(from) = &mut start.kind else { unreachable!() };
    from.from = Some(10.0);
    let after = CueProblem::StartFromAfterEnd { time: 10.0, cue: number("1"), end: 10.0 };
    assert_eq!(start_from_problems(&show, &start, |_| None), [after]);
}
