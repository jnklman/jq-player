//! Lines of the command panel.

use jq_show::{Effect, EffectKind, EffectType, EffectValue};

use super::*;

/// `set` writes a bus's level into the show as one undo step and never only plays; the other lines never write it.
#[test]
fn commands_mix_the_busses() {
    let dir = tempdir("command-bus");
    let (writer, _) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    edit(&mut session, EditOp::SetBusses { busses: vec![Bus::new("main", "Main"), Bus::new("b", "Foyer")] })
        .unwrap();
    edit(&mut session, EditOp::AddPlaceholder { index: None, group: None }).unwrap();
    let run = |session: &mut Session, line: &str| {
        let command = command::parse(line).unwrap().unwrap();
        let (changed, done) = session.command(&command, &[], &mut Vec::new());
        done.unwrap().map(|_| changed)
    };
    let foyer = |session: &Session| {
        let state = session.runner.state(Instant::now()).busses.swap_remove(1);
        (session.editor.show().busses[1].level_db, state.level_db, state.muted)
    };
    let show = |session: &Session| session.editor.show().clone();
    for show_mode in [false, true] {
        session.settings.show_mode = show_mode;
        let (before, revision) = (show(&session), session.editor.revision());
        for (line, after) in [
            ("bus 'foyer' live volume -20", (0.0, -20.0, false)),
            ("bus 'foyer' live volume by 5", (0.0, -15.0, false)),
            ("bus 'foyer' mute", (0.0, -15.0, true)),
            ("bus 'foyer' mute toggle", (0.0, -15.0, false)),
            ("bus 'foyer' mute toggle", (0.0, -15.0, true)),
            ("bus 'foyer' mute off", (0.0, -15.0, false)),
            ("bus 'foyer' mute on", (0.0, -15.0, true)),
            ("bus 'foyer' reset", (0.0, 0.0, false)),
        ] {
            assert_eq!(run(&mut session, line), Ok(false), "{line}");
            assert_eq!(foyer(&session), after, "{line}");
        }
        assert_eq!((show(&session), session.editor.revision()), (before, revision), "none is an edit");
    }
    assert_eq!(run(&mut session, "bus 'Foyer' set volume -3"), Err(command::Problem::ShowMode));
    session.settings.show_mode = false;

    assert_eq!(run(&mut session, "bus 'Foyer' set volume -3"), Ok(true));
    assert_eq!(foyer(&session), (-3.0, -3.0, false));
    assert_eq!(run(&mut session, "bus 'Foyer' set volume by -3"), Ok(true));
    assert_eq!(foyer(&session).0, -6.0);
    run(&mut session, "undo").unwrap();
    assert_eq!(foyer(&session).0, -3.0, "each its own step");
    // What it is already: no step, and it plays on as it does.
    run(&mut session, "bus 'Foyer' live volume -30").unwrap();
    assert_eq!(run(&mut session, "bus 'Foyer' set volume -3"), Ok(false));
    assert_eq!(foyer(&session), (-3.0, -30.0, false));
    assert_eq!(run(&mut session, "bus 'Foyer' set volume 90"), Ok(true));
    assert_eq!(foyer(&session).0, session.editor.show().level_limits.of_busses().max_db);

    for line in
        ["cue 1 set bus 'Foyer'", "cue 1 add bus 'Foyer' at -6", "cue 1 set bus 'Main' at -1 + 'Foyer'"]
    {
        let same = show(&session);
        assert_eq!(run(&mut session, line), Ok(true), "{line}");
        assert_ne!(show(&session), same, "{line}");
        run(&mut session, "undo").unwrap();
        assert_eq!(show(&session), same, "{line} is one undo step");
    }
    run(&mut session, "cue 1 add bus 'Foyer' at -6").unwrap();
    assert_eq!(run(&mut session, "cue 1 add bus 'Foyer'"), Ok(false), "it keeps its level there");
    assert_eq!(run(&mut session, "cue 1 remove bus 'Main'"), Ok(true));
    assert_eq!(run(&mut session, "cue 1 remove bus 'Foyer'"), Err(command::Problem::LastBus));

    // The sends a volume cue fades, with all else in the line.
    let kind = ControlKind::Volume;
    edit(&mut session, EditOp::AddControl { kind, index: None, targets: None, group: None }).unwrap();
    let id = session.editor.show().cues[1].id;
    edit(&mut session, EditOp::Renumber).unwrap();
    let same = show(&session);
    let line = "cue 2 set action fade-to and bus 'Foyer' at -10 and volume none";
    assert_eq!(run(&mut session, line), Ok(true));
    let CueKind::Volume(volume) = &session.editor.show().cue(id).unwrap().kind else { panic!() };
    assert_eq!((volume.sends[0].level_db, volume.fades_level()), (-10.0, false));
    assert_eq!(run(&mut session, line), Ok(false), "it is that already");
    let after = show(&session);
    let nothing = "cue 2 set duration 9 and bus none";
    assert_eq!(run(&mut session, nothing), Err(command::Problem::FadesNothing));
    assert_eq!(show(&session), after, "all or nothing");
    run(&mut session, "undo").unwrap();
    assert_eq!(show(&session), same, "one undo step");
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}

/// A line about the level and the effects of a bus is one undo step; a saved switch takes the place of a live one, and
/// a chain of a library is found by its name.
#[test]
fn commands_set_the_effects_of_busses_and_cues() {
    let dir = tempdir("command-effects");
    let (writer, _) = Writer::spawn();
    let libraries = Libraries::load(Some(dir.join("libraries")), None, None);
    let mut session = open_session_with(&dir, &writer, libraries, &mut Vec::new());
    edit(&mut session, EditOp::SetBusses { busses: vec![Bus::new("main", "Main"), Bus::new("b", "Foyer")] })
        .unwrap();
    edit(&mut session, EditOp::AddPlaceholder { index: None, group: None }).unwrap();
    let name = jq_library::Text(BTreeMap::from([("en".into(), "Mine".into())]));
    let library = session.libraries.create(name, String::new()).unwrap();
    let limiter = Effect::new(EffectKind::new(EffectType::Limiter, false));
    session.libraries.save_chain(library, "Safe", &[limiter]).unwrap();
    let run = |session: &mut Session, line: &str| {
        let command = command::parse(line).unwrap().unwrap();
        let (changed, done) = session.command(&command, &[], &mut Vec::new());
        done.unwrap().map(|_| changed)
    };
    let show = |session: &Session| session.editor.show().clone();
    assert_eq!(run(&mut session, "bus 'Foyer' add effects reverb + 'safe'"), Ok(true));
    let before = show(&session);
    assert_eq!(before.busses[1].effects.len(), 2);
    assert_eq!(run(&mut session, "bus 'Foyer' set reverb decay 4 and volume -6"), Ok(true));
    let after = show(&session);
    assert_eq!(after.busses[1].level_db, -6.0);
    assert_eq!(after.busses[1].effects[0].kind.value(EffectValue::Decay), Some(4.0));
    assert_eq!(run(&mut session, "bus 'Foyer' set reverb decay 4 and volume -6"), Ok(false), "it is so");
    run(&mut session, "undo").unwrap();
    assert_eq!(show(&session), before, "one step");

    let is_off =
        |session: &Session| session.runner.state(Instant::now()).busses.swap_remove(1).effects[0].off;
    assert_eq!(run(&mut session, "bus 'Foyer' live reverb off"), Ok(false));
    assert!(is_off(&session) && show(&session) == before);
    run(&mut session, "bus 'Foyer' live reverb on").unwrap();
    assert_eq!(run(&mut session, "bus 'Foyer' set reverb off"), Ok(true));
    assert!(is_off(&session), "as saved now");

    session.settings.show_mode = true;
    let saved = show(&session);
    assert_eq!(run(&mut session, "bus 'Foyer' live reverb toggle"), Ok(false));
    assert!(!is_off(&session));
    assert_eq!(run(&mut session, "bus 'Foyer' live reverb wet 5"), Ok(false));
    let live = session.runner.state(Instant::now()).busses.swap_remove(1).effects.swap_remove(0);
    assert_eq!(live.values.iter().map(|value| value.value).collect::<Vec<_>>(), [EffectValue::Wet]);
    for line in ["bus 'Foyer' set reverb on", "cue 1 add effects 'safe'"] {
        assert_eq!(run(&mut session, line), Err(command::Problem::ShowMode), "{line}");
    }
    assert_eq!(show(&session), saved);
    session.settings.show_mode = false;
    assert_eq!(run(&mut session, "cue 1 add effects 'safe' + echo"), Ok(true));
    assert!(show(&session).cues[0].kind.effects().unwrap().len() >= 2);
}

/// What the command line does to the show is one undo step each; what it does comes back with the answer.
#[test]
fn commands_edit_and_play() {
    let dir = tempdir("command");
    let (writer, _) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    for _ in 0..2 {
        edit(&mut session, EditOp::AddPlaceholder { index: None, group: None }).unwrap();
    }
    let ids: Vec<CueId> = session.editor.show().cues.iter().map(|cue| cue.id).collect();
    let levels = |session: &Session| -> Vec<(f64, f64)> {
        let cues = session.editor.show().cues.iter();
        cues.filter_map(|cue| match &cue.kind {
            CueKind::Sound(s) => Some((s.volume_db, s.speed.transpose)),
            _ => None,
        })
        .collect()
    };
    let run = |session: &mut Session, line: &str| {
        let command = command::parse(line).unwrap().unwrap();
        let (changed, done) = session.command(&command, &ids, &mut Vec::new());
        done.unwrap().map(|done| (changed, done))
    };
    let before = levels(&session);
    let (changed, done) = run(&mut session, "set volume -12 and transpose by -2").unwrap();
    assert!(changed && done.plan.edits && done.plan.cues == ids);
    assert_eq!(levels(&session), [(-12.0, -2.0); 2]);
    edit(&mut session, EditOp::Undo).unwrap();
    assert_eq!(levels(&session), before, "all of it is one undo step");
    run(&mut session, "selected set volume 90").unwrap();
    assert_eq!(levels(&session)[0].0, session.editor.show().level_limits.max_db);
    run(&mut session, "set volume -inf").unwrap();
    assert_eq!(levels(&session)[1].0, jq_show::SILENCE_DB);
    assert!(run(&mut session, "armed toggle").unwrap().0);
    assert!(session.editor.show().cues.iter().all(|cue| cue.disarmed));
    let problem = run(&mut session, "selected stop").unwrap_err();
    assert_eq!(problem, command::Problem::NotRunning { cues: ids.clone() });

    let show = |session: &Session| session.editor.show().clone();
    let numbers = |session: &Session| -> Vec<String> {
        session.editor.show().cues.iter().map(|cue| cue.number.clone()).collect()
    };
    let before = show(&session);
    for line in [
        "cue 1 thru 2 set title 'Both'",
        "cue 1 set number 7",
        "cue 2 set notes \"quiet please\"",
        "flag 'again'",
        "flag",
        "set pre-wait by 2 and volume -8 and color #abc",
        "set follow end by 3",
        "set fade-in 1.5",
        "cue 1 set midi 'note 1 60'",
        "cue 1 set loop forever",
        "cue 1 add marks 2 + 3",
        "cue 1 move after cue 2",
        "cue 1 link to cue 2",
        "cue 1 thru 2 group",
        "cue 1 duplicate",
        "cue 1 duplicate linked",
        "cue 1 duplicate linked after cue 2",
        "cue 1 thru 2 duplicate before cue 1",
        "cue 1 delete",
        "cue 1 cut",
        "paste",
        "paste before cue 1",
        "duplicate",
        "cut",
        "cue 2 replace",
    ] {
        let same = show(&session);
        let (changed, _) = run(&mut session, line).unwrap_or_else(|problem| panic!("{line}: {problem:?}"));
        assert!(changed, "{line}");
        assert_ne!(show(&session), same, "{line}");
        assert!(run(&mut session, "undo").unwrap().0);
        assert_eq!(show(&session), same, "{line} is one undo step");
    }
    assert_eq!(show(&session), before);
    for line in
        ["cue 1 set number 1", "cue 1 set bus 'main'", "cue 1 set volume -inf and pan 0", "cue 1 copy"]
    {
        assert!(!run(&mut session, line).unwrap().0, "{line} changes nothing: no undo step");
    }
    assert_eq!(show(&session), before);
    // All or nothing.
    assert!(run(&mut session, "set volume -3 and number 5").is_err());
    assert_eq!(show(&session), before);

    run(&mut session, "cue 1 move after cue 2").unwrap();
    assert_eq!(numbers(&session), ["2", "1"]);
    run(&mut session, "show renumber").unwrap();
    assert_eq!(numbers(&session), ["1", "2"]);
    run(&mut session, "undo 2").unwrap();
    assert_eq!(numbers(&session), ["1", "2"]);
    assert_eq!(show(&session), before);
    run(&mut session, "cue 1 set pre-wait 99:59:59").unwrap();
    run(&mut session, "cue 1 set pre-wait by 99:00:00").unwrap();
    let pre_wait = |session: &Session| session.editor.show().cue(ids[0]).unwrap().pre_wait;
    assert_eq!(pre_wait(&session), command::MAX_SECS, "not beyond the longest time");
    run(&mut session, "undo 2").unwrap();
    assert_eq!(pre_wait(&session), 0.0);
    let (_, done) = run(&mut session, "redo 9").unwrap();
    assert_eq!(done.plan.edit, Some(command::Edit::Redo(2)), "as many as there were");
    run(&mut session, "undo 2").unwrap();

    // What is new is named, to be selected; a group without what is in it.
    for (line, count) in
        [("cue 1 duplicate", 1), ("cue 1 thru 2 duplicate after cue 2", 2), ("cue 1 thru 2 group", 1)]
    {
        let (_, done) = run(&mut session, line).unwrap();
        assert_eq!(done.added.len(), count, "{line}");
        assert!(done.added.iter().all(|id| session.editor.show().index_of(*id).is_some()));
        run(&mut session, "undo").unwrap();
    }

    run(&mut session, "show set locked on").unwrap();
    assert!(session.settings.show_mode && session.editor.show().show_mode_locked);
    assert_eq!(run(&mut session, "show set mode edit"), Err(command::Problem::ModeLocked));
    run(&mut session, "show set locked off and mode edit").unwrap();
    assert!(!session.settings.show_mode && !session.editor.show().show_mode_locked);

    let wait = add_wait(&mut session);
    assert!(run(&mut session, "show set mode show").unwrap().0);
    assert!(session.settings.show_mode);
    assert!(run(&mut session, "cue 1 flag 'loud'").unwrap().0, "also during the show");
    for line in ["undo", "armed", "set volume 0"] {
        assert_eq!(run(&mut session, line), Err(command::Problem::ShowMode), "{line}");
    }
    let command = command::parse("selected start").unwrap().unwrap();
    let (changed, done) = session.command(&command, &[wait], &mut Vec::new());
    assert!(!changed && done.unwrap().is_ok());
    assert!(session.runner.runs(wait));
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}

/// `normalized on` takes the offsets from what was measured, in the same undo step as the rest of the line, and says
/// how many files are not measured yet.
#[test]
fn a_command_normalizes() {
    let dir = tempdir("command-normalize");
    let (writer, _) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    let inner = Cue::new(CueKind::Sound(SoundCue::new("a.wav")));
    let group = Cue::new(CueKind::Group(GroupCue { cues: vec![inner.clone()], ..GroupCue::default() }));
    let playlist = Cue::new(CueKind::Playlist(PlaylistCue::new(vec!["b.wav".into()])));
    let cues = vec![group.clone(), playlist.clone()];
    session.editor.change(|show| show.cues.clone_from(&cues));
    // Any edit: the runner gets the show with it.
    edit(&mut session, EditOp::SetNumbering { numbering: Numbering::default() }).unwrap();
    let loud = Loudness { lufs: Some(-10.0), peak_db: Some(-6.0) };
    session.media.insert("a.wav".into(), MediaFile { loudness: Some(loud), ..MediaFile::new(false) });
    let before = session.editor.show().clone();
    let command = command::parse("set volume -3 and normalized on").unwrap().unwrap();
    let mut notices = Vec::new();
    let (changed, done) = session.command(&command, &[group.id, inner.id, playlist.id], &mut notices);
    done.unwrap().unwrap();
    assert!(changed);
    assert_eq!(notices, [Notice::NormalizeWaiting { count: 1 }]);
    let CueKind::Sound(sound) = &session.editor.show().cue(inner.id).unwrap().kind else { unreachable!() };
    let target = session.editor.show().loudness_target;
    assert_eq!((sound.volume_db, sound.normalize_db), (-3.0, loud.offset(target, NORMALIZE_CEILING)));
    assert!(sound.normalize_db.is_some());
    edit(&mut session, EditOp::Undo).unwrap();
    assert_eq!(*session.editor.show(), before);
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}
