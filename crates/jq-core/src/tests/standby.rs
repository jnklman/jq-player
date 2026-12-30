//! What is kept loaded, and files that are missing, slow, changed or damaged.

use super::*;

#[test]
fn playhead_moves_and_arms_ahead() {
    let cues: Vec<Cue> = (1..=6).map(|i| sound(&i.to_string(), &format!("len{}.wav", 100 + i))).collect();
    let (third, sixth) = (cues[2].id, cues[5].id);
    let mut rig = Rig::new(cues);
    rig.act(Action::PlayheadNext);
    rig.act(Action::PlayheadNext);
    assert_eq!(rig.playhead().as_deref(), Some("3"));
    rig.act(Action::PlayheadPrev);
    rig.act(Action::SetPlayhead(third));
    rig.wait_armed(third);
    rig.act(Action::Go);
    assert!(rig.runner.take_notices().is_empty(), "GO used the armed buffer");
    rig.wait_armed(sixth);
    let loads = rig.loader.loads.lock().unwrap();
    assert_eq!(loads.iter().filter(|p| p.ends_with("len103.wav")).count(), 1);
}

/// A list with `count` cues of 25 s (200 KB) with hotkeys, far behind the playhead.
fn with_hotkeys(count: usize) -> (Rig, Vec<CueId>) {
    let mut cues: Vec<Cue> = (1..=10).map(|i| sound(&i.to_string(), "len100.wav")).collect();
    for i in 0..count {
        let mut cue = sound(&format!("h{i}"), &format!("len{}.wav", 25_000 + i));
        cue.hotkey = Some(Chord::new("KeyH", "h"));
        cues.push(cue);
    }
    let ids = cues[10..].iter().map(|cue| cue.id).collect();
    (Rig::new(cues), ids)
}

#[test]
fn cues_with_a_trigger_are_loaded_wherever_the_playhead_is() {
    let (mut rig, ids) = with_hotkeys(2);
    ids.iter().for_each(|&id| rig.wait_armed(id));
    let mut show = rig.runner.show().clone();
    (show.cues[10].hotkey, show.cues[11].hotkey) = (None, None);
    show.cues[11].keep_loaded = true;
    rig.runner.set_show(show);
    assert!(!rig.runner.is_armed(ids[0]), "no longer started directly");
    assert!(rig.runner.is_armed(ids[1]), "kept by hand");
    rig.act(Action::StartCue(ids[1]));
    assert!(rig.runner.take_notices().is_empty());
}

#[test]
fn what_a_triggered_start_cue_starts_is_loaded_as_well() {
    let target = sound("9", "len900.wav");
    let id = target.id;
    let mut start = start_cue("8", Targets::Cues(vec![id]), None);
    start.hotkey = Some(Chord::new("KeyH", "h"));
    let mut cues: Vec<Cue> = (1..=7).map(|i| sound(&i.to_string(), "len100.wav")).collect();
    cues.extend([start, target]);
    Rig::new(cues).wait_armed(id);
}

#[test]
fn the_memory_limit_keeps_the_first_triggered_cues() {
    let (mut rig, ids) = with_hotkeys(8);
    let mut settings = rig.runner.settings().clone();
    settings.preload_memory_mb = 2;
    rig.runner.set_settings(settings.clone());
    // A file never read needs room for its start (1 MB); so six of 200 KB fit.
    rig.wait_armed(ids[5]);
    assert!(ids[..6].iter().all(|&id| rig.runner.is_armed(id)));
    assert!(!rig.runner.is_armed(ids[7]));
    settings.preload_memory_mb = 64;
    rig.runner.set_settings(settings);
    ids.iter().for_each(|&id| rig.wait_armed(id));
    assert_eq!(rig.runner.preload().left_out, 0);
}

#[test]
fn a_cue_started_before_it_is_loaded_is_not_decoded_first() {
    let mut cues: Vec<Cue> = (1..=10).map(|i| sound(&i.to_string(), "len100.wav")).collect();
    cues.push(sound("11", "len700.wav"));
    let id = cues[10].id;
    let mut rig = Rig::new(cues);
    rig.act(Action::StartCue(id));
    let (loads, holds) = (rig.loader.loads.lock().unwrap(), rig.loader.holds.lock().unwrap());
    let at = loads.iter().position(|path| path.ends_with("len700.wav")).unwrap();
    assert_eq!(holds[at], Hold::Start);
}

#[test]
fn moved_media_dir_arms_from_new_place() {
    let cue = sound("1", "len100.wav");
    let id = cue.id;
    let mut rig = Rig::new(vec![cue]);
    rig.wait_armed(id);
    rig.runner.set_media_place(PathBuf::from("renamed/media"));
    rig.wait_armed(id);
    let loads = rig.loader.loads.lock().unwrap();
    assert_eq!(loads.last().unwrap(), &Path::new("renamed/media").join("len100.wav"));
}

#[test]
fn streamed_cue_is_armed_only_where_loaded_and_reports_underruns() {
    let mut early = sound("1", "stream.wav");
    let mut late = sound("2", "stream.wav");
    if let (CueKind::Sound(a), CueKind::Sound(b)) = (&mut early.kind, &mut late.kind) {
        a.start = 1.0;
        b.start = 70.0; // chunk 1 at 1000 Hz
    }
    let (early_id, late_id) = (early.id, late.id);
    let mut rig = Rig::new(vec![early, late]);
    rig.runner.set_settings(LocalSettings { underrun_warning: true, ..rig.runner.settings().clone() });
    rig.wait_armed(early_id);
    assert!(!rig.runner.is_armed(late_id), "start chunk not loaded");
    rig.act(Action::StartCue(late_id));
    // The chunk never comes (no reader thread): after the start wait, silence
    // for as long as it plays.
    let silences = |rig: &mut Rig| {
        let notices = rig.runner.take_notices();
        notices.iter().filter(|n| matches!(n, Notice::Underrun { .. })).count()
    };
    rig.run(1000);
    assert!(active_state(&rig, "2").unwrap().loading);
    rig.run(1500);
    assert!(!active_state(&rig, "2").unwrap().loading, "plays after waiting 2 s");
    assert_eq!(silences(&mut rig), 0, "not one warning per tick while the silence lasts");
    rig.run(5000);
    assert_eq!(silences(&mut rig), 1, "a long stretch is reported anyway");
    rig.act(Action::StopCue(late_id));
    rig.run(1000);
    assert_eq!(silences(&mut rig), 1, "the rest once it is over");
    rig.run(1000);
    assert_eq!(silences(&mut rig), 0);
}

#[test]
fn underruns_are_not_reported_by_default() {
    let mut early = sound("1", "stream.wav");
    let mut late = sound("2", "stream.wav");
    if let (CueKind::Sound(a), CueKind::Sound(b)) = (&mut early.kind, &mut late.kind) {
        a.start = 1.0;
        b.start = 70.0;
    }
    let (early_id, late_id) = (early.id, late.id);
    let mut rig = Rig::new(vec![early, late]);
    assert!(!rig.runner.settings().underrun_warning);
    rig.wait_armed(early_id);
    rig.act(Action::StartCue(late_id));
    rig.run(8000);
    rig.act(Action::StopCue(late_id));
    rig.run(2000);
    let notices = rig.runner.take_notices();
    assert!(!notices.iter().any(|n| matches!(n, Notice::Underrun { .. })), "{notices:?}");
    // Turned on later, the silence from before is not reported.
    rig.runner.set_settings(LocalSettings { underrun_warning: true, ..rig.runner.settings().clone() });
    rig.run(1000);
    assert!(!rig.runner.take_notices().iter().any(|n| matches!(n, Notice::Underrun { .. })));
}

#[test]
fn changed_file_is_read_again_and_running_cue_reported() {
    let mut rig = Rig::new(vec![sound("1", "len500.wav"), sound("2", "len500.wav")]);
    let (first, second) = (rig.runner.show().cues[0].id, rig.runner.show().cues[1].id);
    rig.wait_armed(first);
    rig.act(Action::Go);
    rig.run(50);
    let path = PathBuf::from("media").join("len500.wav");
    let loads = |rig: &Rig| rig.loader.loads.lock().unwrap().iter().filter(|p| **p == path).count();
    assert_eq!(loads(&rig), 1);

    // Unchanged: the fake files do not exist, so the watcher sees `None`.
    let missing: Stamps = Arc::new([(path.clone(), None)].into());
    assert!(rig.runner.media_changed(missing.clone()).is_empty());

    let stamp = jq_show::paths::FileStamp { len: 1, modified: None, id: (0, 0, 0, 0) };
    let changed: Stamps = Arc::new([(path.clone(), Some(stamp))].into());
    assert_eq!(rig.runner.media_changed(changed), [first]);
    assert!(!rig.runner.is_armed(second), "the old buffer is dropped");
    // The reload reads a stamp (`None`) other than the watcher's: the watcher
    // is asked to look again, and the file is not read over and over
    // meanwhile; the running cue goes on.
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut suspects = Vec::new();
    while suspects.is_empty() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
        rig.run(10);
        suspects = rig.runner.take_suspect_files();
    }
    assert_eq!(suspects, std::slice::from_ref(&path));
    std::thread::sleep(Duration::from_millis(20));
    rig.run(50);
    assert!(rig.runner.take_suspect_files().is_empty(), "asked once");
    assert!(!rig.runner.is_armed(second));
    assert_eq!(rig.active(), ["1"]);
    assert_eq!(loads(&rig), 2);

    // Once the watcher agrees with what was read, the cue is armed again.
    rig.runner.media_changed(missing);
    rig.wait_armed(second);
    assert_eq!(loads(&rig), 3);
}

#[test]
fn a_whole_chain_of_follows_is_armed() {
    let cues: Vec<Cue> = (1..=4)
        .map(|i| with_follow(sound(&i.to_string(), &format!("len{}.wav", 200 + i)), FollowWhen::End))
        .collect();
    let fourth = cues[3].id;
    let mut rig = Rig::new(cues);
    rig.wait_armed(rig.runner.show().cues[2].id);
    rig.act(Action::Go);
    // Past the playhead, the chain still loads what comes in turn.
    rig.wait_armed(fourth);
    rig.run(1000);
    assert_eq!(rig.active(), Vec::<String>::new());
    assert_eq!(not_armed_warnings(&mut rig), []);
    let loads = rig.loader.loads.lock().unwrap();
    assert_eq!(loads.len(), 4, "every file read once: {loads:?}");
}

#[test]
fn direct_start_of_an_unarmed_cue_warns_only_with_the_underrun_warning() {
    for warn in [false, true] {
        let mut cues: Vec<Cue> =
            (1..=4).map(|i| sound(&i.to_string(), &format!("len{}.wav", 200 + i))).collect();
        // Without a trigger it is not kept ready: started by OSC, say.
        let direct = sound("5", "len600.wav");
        let id = direct.id;
        cues.push(direct);
        let mut rig = Rig::new(cues);
        rig.runner.set_settings(LocalSettings { underrun_warning: warn, ..rig.runner.settings().clone() });
        rig.wait_armed(rig.runner.show().cues[2].id);
        assert!(!rig.runner.is_armed(id), "beyond what is armed");
        rig.act(Action::StartCue(id));
        rig.run(100);
        assert_eq!(rig.active(), ["5"]);
        assert_eq!(not_armed_warnings(&mut rig).len(), usize::from(warn), "warning {warn}");
    }
}

#[test]
fn streamed_cue_waits_for_its_start_instead_of_playing_silence() {
    let mut cue = sound("1", "stream.wav");
    if let CueKind::Sound(s) = &mut cue.kind {
        s.start = 70.0; // chunk 1 at 1000 Hz, not read yet
    }
    let mut rig = Rig::new(vec![cue]);
    rig.act(Action::Go);
    rig.run(500);
    let state = active_state(&rig, "1").expect("running");
    assert!(state.loading);
    assert_eq!(state.elapsed, 0.0, "the clock waits too");
    // The file may have been read twice (armed in the background meanwhile).
    let streams = rig.loader.streams.lock().unwrap().clone();
    for data in &streams {
        data.store(1, vec![0.5; jq_engine::stream::CHUNK_FRAMES * 2]);
    }
    rig.run(300);
    let state = active_state(&rig, "1").expect("running");
    assert!(!state.loading && state.elapsed > 0.2, "{state:?}");
    assert!(streams.iter().all(|d| d.underruns() == 0), "no silence played");
    assert!(!rig.runner.take_notices().iter().any(|n| matches!(n, Notice::Underrun { .. })));
}

#[test]
fn position_cues_to_come_keep_their_fixed_targets_loaded() {
    let mut cue = sound("1", "stream.wav");
    if let CueKind::Sound(s) = &mut cue.kind {
        s.marks = Mark::jumps([70.0, 120.0]);
    }
    let id = cue.id;
    let mut rig = Rig::new(vec![
        cue,
        position_cue("2", id, PositionTo::Absolute { secs: 100.0 }),
        position_cue("3", id, PositionTo::Mark { index: 2 }),
        // Moves with playback: not hinted.
        position_cue("4", id, PositionTo::NextMark),
    ]);
    rig.act(Action::Go);
    rig.run(50);
    assert_eq!(rig.active(), ["1"]);
    // The stream the cue plays (the file may have been read twice).
    let hints = |rig: &Rig| -> Vec<usize> {
        let streams = rig.loader.streams.lock().unwrap();
        streams.iter().find(|d| d.has_voices()).expect("playing").hints()
    };
    let mut armed = hints(&rig);
    armed.sort_unstable();
    assert_eq!(armed, [100_000, 120_000]);
    rig.act(Action::Go);
    rig.run(500);
    assert_eq!(hints(&rig), [120_000], "the jump done is not kept");
    // Once the jumps are done, nothing is kept for them any more.
    for _ in 0..2 {
        rig.act(Action::Go);
        rig.run(500);
    }
    assert_eq!(rig.playhead(), None);
    assert!(hints(&rig).is_empty());
}

#[test]
fn file_being_copied_is_neither_loaded_nor_played_until_done() {
    let mut rig = Rig::new(vec![sound("1", "len100.wav")]);
    let id = rig.runner.show().cues[0].id;
    let path = PathBuf::from("media").join("len100.wav");
    rig.runner.set_importing([path].into());
    rig.run(50);
    rig.act(Action::Go);
    let notices = rig.runner.take_notices();
    assert!(
        matches!(&notices[..], [Notice::CueFailed { error, .. }] if *error == jq_i18n::Detail::RunnerStillCopying),
        "{notices:?}"
    );

    rig.runner.set_importing(Default::default());
    rig.act(Action::SetPlayhead(id));
    rig.wait_armed(id);
    rig.act(Action::Go);
    rig.run(20);
    assert_eq!(rig.active(), ["1"]);
}

#[test]
fn a_chain_with_the_start_is_armed_whole() {
    let cues = (1..=6)
        .map(|i| with_follow(sound(&i.to_string(), &format!("len{}.wav", 300 + i)), FollowWhen::Start));
    let mut cues: Vec<Cue> = cues.collect();
    cues[5].follow = Follow::default();
    let mut rig = Rig::new(cues);
    rig.wait_armed(id_of(&rig, "6"));
    // Each once, and in the order they start.
    let loads = rig.loader.loads.lock().unwrap().clone();
    assert_eq!(
        loads,
        (1..=6).map(|i| Path::new("media").join(format!("len{}.wav", 300 + i))).collect::<Vec<_>>()
    );
}

#[test]
fn the_cue_before_the_end_stays_armed_while_its_predecessor_runs_and_pauses() {
    let mut rig = Rig::new(vec![
        with_follow(sound("1", "len3000.wav"), FollowWhen::BeforeEnd { secs: 0.5 }),
        sound("2", "len311.wav"),
        sound("3", "len312.wav"),
        sound("4", "len313.wav"),
        sound("5", "len314.wav"),
    ]);
    let next = id_of(&rig, "2");
    rig.wait_armed(next);
    rig.act(Action::Go);
    assert_eq!(rig.playhead().as_deref(), Some("3"));
    rig.act(Action::PauseAll);
    rig.wait_armed(id_of(&rig, "5"));
    assert!(rig.runner.is_armed(next));
    assert_eq!(loaded(&rig, "len311.wav"), 1);
}

#[test]
fn arming_follows_go_to_cues_and_stops_at_a_loop() {
    let mut rig = Rig::new(vec![
        sound("1", "len321.wav"),
        go_to("2", None, false),
        sound("3", "len323.wav"),
        sound("4", "len324.wav"),
        sound("5", "len325.wav"),
        sound("6", "len326.wav"),
        go_to("7", None, true),
    ]);
    let mut show = rig.runner.show().clone();
    show.cues[1].kind = CueKind::GoTo(GoToCue { target: Some(show.cues[4].id), start: false });
    show.cues[6].kind = CueKind::GoTo(GoToCue { target: Some(show.cues[4].id), start: true });
    rig.runner.set_show(show);
    rig.wait_armed(id_of(&rig, "6"));
    assert_eq!(loaded(&rig, "len323.wav"), 0, "the go-to leads past it");
    // From 5 on the walk comes back to 5 by the go-to cue 7, and ends.
    rig.act(Action::SetPlayhead(id_of(&rig, "5")));
    rig.wait_armed(id_of(&rig, "6"));
}

#[test]
fn the_cue_at_the_loop_exit_stays_armed_until_it_starts() {
    let song = vamped("1", "len3000.wav", &[(0.1, 2.0)], &[]);
    let id = song.id;
    let mut rig = Rig::new(vec![
        song,
        with_loop_exit(exit_loop("2", id, ExitMode::LoopEnd), None),
        sound("3", "len331.wav"),
        sound("4", "len332.wav"),
        sound("5", "len333.wav"),
        sound("6", "len334.wav"),
        sound("7", "len335.wav"),
    ]);
    let next = id_of(&rig, "3");
    rig.wait_armed(next);
    rig.act(Action::Go);
    rig.run(150);
    rig.act(Action::Go);
    rig.wait_armed(id_of(&rig, "6"));
    assert!(rig.runner.is_armed(next));
    assert_eq!(loaded(&rig, "len331.wav"), 1);
}

#[test]
fn a_repeat_cue_is_not_loaded_again() {
    let mut rig =
        Rig::new(vec![with_repeat(sound("1", "len341.wav"), Repeat::Times(3), SecondTrigger::Ignore)]);
    rig.wait_armed(id_of(&rig, "1"));
    rig.act(Action::Go);
    rig.run(400);
    rig.act(Action::Go);
    rig.run(100);
    assert_eq!(loaded(&rig, "len341.wav"), 1);
    assert!(rig.runner.take_notices().is_empty());
}

#[test]
fn start_cue_on_previous_entry_and_arms_it() {
    let mut rig = Rig::new(vec![
        sound("1", "len5000.wav"),
        pause_cue("2", Targets::Previous(PreviousKeyword::Previous), PauseAction::Pause),
        start_cue("3", Targets::Previous(PreviousKeyword::Previous), None),
    ]);
    let id = cue_id(&rig, "1");
    rig.act(Action::SetPlayhead(cue_id(&rig, "3")));
    rig.wait_armed(id);
    rig.act(Action::Go);
    rig.run(20);
    assert_eq!(rig.active(), ["1"]);
    assert!(rig.runner.take_notices().is_empty(), "armed before");
}

#[test]
fn disarmed_cues_are_not_loaded() {
    let cues = vec![sound("1", "len200.wav"), disarmed(sound("2", "len300.wav")), sound("3", "len400.wav")];
    let last = cues[2].id;
    let mut rig = Rig::new(cues);
    rig.wait_armed(last);
    assert!(!rig.loader.loads.lock().unwrap().iter().any(|path| path.ends_with("len300.wav")));
}

#[test]
fn a_decoder_that_panics_fails_its_file_only() {
    let mut rig = Rig::new(vec![sound("1", "panic.wav"), sound("2", "len500.wav")]);
    // The loader thread goes on with the next file.
    rig.wait_armed(id_of(&rig, "2"));
    // Loaded on the spot by the GO.
    rig.act(Action::Go);
    rig.act(Action::Go);
    rig.run(20);
    assert_eq!(rig.active(), ["2"]);
    let notices = rig.runner.take_notices();
    assert!(matches!(&notices[..], [Notice::CueFailed { cue, .. }] if cue.number == "1"), "{notices:?}");
}

/// Runs until the loader thread has nothing left to do (in real time).
fn wait_loaded(rig: &mut Rig) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while rig.runner.is_lively() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(1));
        rig.run(10);
    }
    assert!(!rig.runner.is_lively());
}

#[test]
fn a_file_known_to_fail_is_read_again_in_the_background_only() {
    let read_here = |rig: &Rig| {
        let threads = rig.loader.threads.lock().unwrap();
        threads.iter().filter(|name| name.as_deref() == Some("jq-load-now")).count()
    };
    let loads =
        |rig: &Rig| rig.loader.loads.lock().unwrap().iter().filter(|p| p.ends_with("missing.wav")).count();
    let failed = |rig: &mut Rig| {
        let notices = rig.runner.take_notices();
        notices.iter().filter(|n| matches!(n, Notice::CueFailed { .. })).count()
    };
    // On the playhead, read ahead of its GO, and started directly, where the
    // first start has to read it on the spot.
    for armed in [true, false] {
        let mut cues: Vec<Cue> =
            (0..5).map(|i| sound(&i.to_string(), &format!("len{}.wav", 500 + i))).collect();
        cues.insert(if armed { 0 } else { 5 }, sound("broken", "missing.wav"));
        let mut rig = Rig::new(cues);
        let id = id_of(&rig, "broken");
        wait_loaded(&mut rig);
        rig.act(if armed { Action::Go } else { Action::StartCue(id) });
        let first = usize::from(!armed);
        assert_eq!((failed(&mut rig), read_here(&rig)), (1, first));
        for again in 1..4 {
            wait_loaded(&mut rig);
            let before = loads(&rig);
            rig.act(Action::StartCue(id));
            assert_eq!((failed(&mut rig), read_here(&rig)), (1, first), "told at once, {again}");
            wait_loaded(&mut rig);
            assert_eq!(loads(&rig), before + 1, "read again once, {again}");
        }
        // Repaired: read again by this start, it plays at the next.
        rig.loader.repaired.store(true, std::sync::atomic::Ordering::Relaxed);
        rig.act(Action::StartCue(id));
        wait_loaded(&mut rig);
        rig.act(Action::StartCue(id));
        rig.run(20);
        assert_eq!(rig.active(), ["broken"]);
    }
}

/// A drive or network folder that does not answer holds up a GO for a moment only, and STOP ALL with it; once it
/// answers, the cue plays.
#[test]
fn a_file_that_does_not_answer_does_not_hold_up_the_show() {
    let mut cues: Vec<Cue> = (0..5).map(|i| sound(&i.to_string(), &format!("len{}.wav", 500 + i))).collect();
    cues.extend(["a", "b"].map(|name| sound(name, &format!("hanging-{name}.wav"))));
    let mut rig = Rig::new(cues);
    let (a, b) = (id_of(&rig, "a"), id_of(&rig, "b"));
    wait_loaded(&mut rig);
    let loader = rig.loader.clone();
    let hang = loader.hang.lock().unwrap();
    let mut failing = |cue| {
        let asked = Instant::now();
        rig.act(Action::StartCue(cue));
        let notices = rig.runner.take_notices();
        assert!(matches!(&notices[..], [Notice::CueFailed { .. }]), "{notices:?}");
        asked.elapsed()
    };
    assert!(failing(a) < Duration::from_secs(4));
    assert!(failing(a) < Duration::from_millis(50), "known by now");
    assert!(failing(b) < Duration::from_secs(1), "no such wait for each file");
    drop(hang);
    wait_loaded(&mut rig);
    rig.act(Action::StartCue(a));
    rig.run(20);
    assert_eq!(rig.active(), ["a"]);
}

#[test]
fn a_repaired_file_is_armed_once_the_playhead_comes_back() {
    let cues = ["missing.wav", "len1.wav", "len2.wav", "len3.wav", "len4.wav"];
    let mut rig = Rig::new(cues.iter().enumerate().map(|(i, f)| sound(&i.to_string(), f)).collect());
    wait_loaded(&mut rig);
    rig.act(Action::PlayheadNext);
    rig.loader.repaired.store(true, std::sync::atomic::Ordering::Relaxed);
    rig.act(Action::PlayheadPrev);
    rig.wait_armed(id_of(&rig, "0"));
}

/// A short first part on a streamed file: the next part's start is held loaded too, and the cue is armed only
/// once both are.
#[test]
fn a_short_first_part_holds_the_next_ones_start_loaded() {
    // Chunk 1 of `stream.wav` (from 65.5 s at 1000 Hz) is not read.
    let cue = arranged("1", "stream.wav", vec![Part::file(1.0, 1.5), Part::file(70.0, 80.0)]);
    let id = cue.id;
    let mut rig = Rig::new(vec![cue]);
    let hinted = |rig: &Rig| {
        rig.loader.streams.lock().unwrap().iter().any(|d| sorted(d.hints()) == [1000, 70_000 - 5])
    };
    let deadline = Instant::now() + Duration::from_secs(2);
    while !hinted(&rig) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(2));
        rig.run(10);
    }
    assert!(hinted(&rig), "both starts held");
    assert!(!rig.runner.is_armed(id), "the second part's start is not loaded");
    let streams = rig.loader.streams.lock().unwrap().clone();
    for data in &streams {
        data.store(1, vec![0.5; jq_engine::stream::CHUNK_FRAMES * 2]);
    }
    assert!(rig.runner.is_armed(id));
}
