//! Edits of the list and the busses.

use jq_show::{Effect, EffectId, EffectKind, EffectType, EffectValue};

use super::*;

#[test]
fn scene_markers_stay_in_the_main_list_and_drop_what_plays() {
    let mut marker = Cue::new(CueKind::Scene(SceneCue {}));
    marker.follow = Follow::new(FollowWhen::Start);
    marker.pre_wait = 2.0;
    marker.hotkey = Some(Chord::new("KeyA", "a"));
    marker.repeat = Repeat::Forever;
    let group = Cue::new(CueKind::Group(GroupCue { cues: vec![marker.clone()], ..GroupCue::default() }));
    let show = Show { cues: vec![marker.clone()], ..Show::default() };
    let mut cue = marker.clone();
    check_scene(&show, &mut cue).unwrap();
    assert_eq!(
        (cue.follow, cue.pre_wait, cue.hotkey, cue.repeat),
        (Follow::default(), 0.0, None, Repeat::Off)
    );
    let show = Show { cues: vec![group], ..Show::default() };
    assert_eq!(check_scene(&show, &mut marker.clone()), Err(AppError::SceneMainOnly.into()));
}

#[test]
fn a_new_live_cue_takes_the_only_input() {
    let dir = tempdir("add-live");
    let (writer, _) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    let add = |session: &mut Session, inputs: &[&str]| {
        let inputs = inputs.iter().map(|id| Input::new(*id, *id)).collect();
        session.editor.change(|show| show.inputs = inputs);
        edit(session, EditOp::AddLive { index: None, group: None }).unwrap();
        let cue = session.editor.show().cues.last().unwrap();
        let CueKind::Live(live) = &cue.kind else { panic!("a live cue") };
        (cue.title.clone(), live.clone())
    };
    let title = t!("session.title.live");
    assert_eq!(add(&mut session, &[]), (title.clone(), LiveCue::new("")), "none to take");
    assert_eq!(add(&mut session, &["mic"]), (title.clone(), LiveCue::new("mic")));
    assert_eq!(add(&mut session, &["mic", "line"]), (title, LiveCue::new("")), "which is not known");
    // Into a group, and onto the soundboard.
    edit(&mut session, EditOp::AddGroup { index: None, group: None }).unwrap();
    let group = session.editor.show().cues.last().unwrap().id;
    edit(&mut session, EditOp::AddLive { index: None, group: Some(group) }).unwrap();
    assert!(matches!(group_cues(&session, group)[0].kind, CueKind::Live(_)));
    let op = Box::new(EditOp::AddLive { index: None, group: None });
    edit(&mut session, EditOp::Board(BoardOp::Fill { page: None, cell: jq_show::Cell::new(0, 0), op }))
        .unwrap();
    let button = &session.editor.show().soundboard[0].buttons[0];
    assert!(matches!(&button.content, ButtonContent::Cue(cue) if matches!(cue.kind, CueKind::Live(_))));
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}

/// What a device plays itself is rendered from a file.
#[test]
fn a_live_cue_is_no_preview_for_a_remote_device() {
    let dir = tempdir("remote-live");
    let (writer, _) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    edit(&mut session, EditOp::AddLive { index: None, group: None }).unwrap();
    let id = session.editor.show().cues[0].id;
    assert!(matches!(session.remote_preview(id), Err(Error::App(AppError::PreviewNotSound))));
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn busses_in_use_and_main_stay() {
    let bus = |id: &str, name: &str| Bus::new(id, name);
    let mut show = Show::default();
    show.busses.push(bus("mon", "Monitor"));
    let mut cue = Cue::new(CueKind::Sound(SoundCue {
        busses: vec![BusSend::new("main"), BusSend::new("mon")],
        ..SoundCue::new("a.wav")
    }));
    cue.number = "3".into();
    show.cues.push(cue);

    let renamed = [bus("main", "Saal"), bus("mon", "Bühne"), bus("foyer", "Foyer")];
    assert!(check_busses(&show, &renamed).is_ok());
    assert_eq!(
        check_busses(&show, &[bus("main", "Main")]),
        Err(AppError::BusInUse { bus: "Monitor".into(), cue: number("3") }.into())
    );
    // Also by a cue that acts on what goes to it, or fades it.
    for targets in [
        Targets::Bus { bus: "mon".into() },
        Targets::BusFader { bus_fader: "mon".into() },
        Targets::BusEffects { bus_effects: "mon".into() },
    ] {
        let mut stop = Cue::new(CueKind::control(ControlKind::Volume, targets));
        stop.number = "4".into();
        let acting = Show { cues: vec![stop], ..show.clone() };
        assert_eq!(
            check_busses(&acting, &[bus("main", "Main")]),
            Err(AppError::BusInUse { bus: "Monitor".into(), cue: number("4") }.into())
        );
    }
    // Or fades how loud others go to it, in a group too.
    let all = Targets::All(jq_show::AllKeyword::All);
    let mut fade = Cue::new(CueKind::control(ControlKind::Volume, all));
    fade.number = "5".into();
    let CueKind::Volume(volume) = &mut fade.kind else { unreachable!() };
    volume.set_action(jq_show::VolumeAction::FadeTo);
    volume.sends = vec![BusSend::new("mon")];
    let group = Cue::new(CueKind::Group(GroupCue { cues: vec![fade.clone()], ..GroupCue::default() }));
    for cue in [fade, group] {
        let fading = Show { cues: vec![cue], ..show.clone() };
        assert_eq!(
            check_busses(&fading, &[bus("main", "Main")]),
            Err(AppError::BusInUse { bus: "Monitor".into(), cue: number("5") }.into())
        );
    }
    assert!(check_busses(&show, &[bus("mon", "Monitor")]).is_err(), "main stays");
    assert!(check_busses(&show, &[bus("main", "A"), bus("main", "B")]).is_err(), "unique");
    assert!(check_busses(&show, &[bus("main", " ")]).is_err(), "named");
}

#[test]
fn busses_have_a_limit_and_levels_within_theirs() {
    let busses = |count: usize| -> Vec<Bus> {
        let more = (1..count).map(|n| Bus::new(format!("b{n}"), format!("Bus {n}")));
        std::iter::once(Bus::new("main", "Main")).chain(more).collect()
    };
    let mut show = Show::default();
    let too_many = Err(AppError::TooManyBusses { max: MAX_BUSSES }.into());
    assert!(check_busses(&show, &busses(MAX_BUSSES)).is_ok());
    assert_eq!(check_busses(&show, &busses(MAX_BUSSES + 1)), too_many);
    // A show that has more can be changed, but gets none.
    show.busses = busses(MAX_BUSSES + 2);
    assert!(check_busses(&show, &busses(MAX_BUSSES + 2)).is_ok());
    assert!(check_busses(&show, &busses(MAX_BUSSES + 1)).is_ok());
    assert_eq!(check_busses(&show, &busses(MAX_BUSSES + 3)), too_many);

    let mut show = Show::default();
    let main = |level_db| [Bus { level_db, ..Bus::new("main", "Hall") }];
    for level in [6.0, 0.0, -70.0, SILENCE_DB] {
        assert!(check_busses(&show, &main(level)).is_ok(), "{level}");
    }
    let refused = Err(AppError::BusLevel { bus: "Hall".into(), min: SILENCE_DB, max: 6.0 }.into());
    for level in [6.1, -121.0, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        assert_eq!(check_busses(&show, &main(level)), refused, "{level}");
    }
    // One read from the file stays until it is changed.
    show.busses[0].level_db = 9.0;
    assert!(check_busses(&show, &main(9.0)).is_ok());
    assert_eq!(check_busses(&show, &main(8.0)), refused);
    // However low the cues are kept, a bus can stand at 0 dB.
    show.level_limits = LevelLimits { min_db: -60.0, max_db: -10.0 };
    assert!(check_busses(&show, &main(0.0)).is_ok());
    assert!(check_busses(&show, &main(0.5)).is_err());
}

#[test]
fn quick_steps_of_a_field_are_one_undo_step() {
    let dir = tempdir("run");
    let (writer, _) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    let (first, second) = (add_wait(&mut session), add_wait(&mut session));
    let pre_wait = |session: &Session, id| session.editor.show().cue(id).unwrap().pre_wait;
    let step = |session: &mut Session, id, secs, run| {
        let mut cue = session.editor.show().cue(id).unwrap().clone();
        cue.pre_wait = secs;
        let op = EditOp::UpdateCue { cue: Box::new(cue) };
        session.edit_in_run(op, run, &mut Vec::new()).unwrap();
    };
    step(&mut session, first, 1.0, 1);
    step(&mut session, first, 2.0, 1);
    step(&mut session, first, 3.0, 1);
    step(&mut session, first, 4.0, 2);
    // The same run on another cue is another change.
    step(&mut session, second, 5.0, 2);
    edit(&mut session, EditOp::Undo).unwrap();
    assert_eq!((pre_wait(&session, first), pre_wait(&session, second)), (4.0, 0.0));
    edit(&mut session, EditOp::Undo).unwrap();
    assert_eq!(pre_wait(&session, first), 3.0);
    // After an undo, or with another edit in between, the run starts anew.
    step(&mut session, first, 6.0, 2);
    add_wait(&mut session);
    step(&mut session, first, 7.0, 2);
    edit(&mut session, EditOp::Undo).unwrap();
    assert_eq!(pre_wait(&session, first), 6.0);
    for _ in 0..3 {
        edit(&mut session, EditOp::Undo).unwrap();
    }
    assert_eq!(pre_wait(&session, first), 0.0, "the first run at once");
    assert_eq!(session.editor.show().cues.len(), 2);
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_dragged_bus_fader_is_one_undo_step() {
    let dir = tempdir("bus-level");
    let (writer, _) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    edit(&mut session, EditOp::SetBusses { busses: vec![Bus::new("main", "Main"), Bus::new("b", "B")] })
        .unwrap();
    // Saved, and as it is heard.
    let levels = |session: &Session| {
        let state = session.runner.state(Instant::now()).busses;
        let saved = session.editor.show().busses.iter().map(|bus| bus.level_db);
        saved.zip(state).map(|(saved, bus)| (saved, bus.level_db)).collect::<Vec<_>>()
    };
    let live = |session: &mut Session, db: f64| {
        let level = jq_core::Control::BusLevel { bus: "main".into(), db, fade: 0.0, relative: false };
        session.control(level, Instant::now());
    };
    let to = |bus: &str, level_db: f64| EditOp::SetBusLevel { bus: bus.into(), level_db };
    let drag = |session: &mut Session, bus: &str, run: u64, dbs: &[f64]| {
        for &db in dbs {
            session.edit_in_run(to(bus, db), run, &mut Vec::new()).unwrap();
        }
    };
    live(&mut session, -30.0);
    assert_eq!(levels(&session), [(0.0, -30.0), (0.0, 0.0)]);
    // The first move is where it stands: no step, but it is heard there.
    let revision = session.editor.revision();
    drag(&mut session, "main", 1, &[0.0]);
    assert_eq!((session.editor.revision(), levels(&session)[0]), (revision, (0.0, 0.0)));
    drag(&mut session, "main", 1, &[-1.0, -2.0, -2.0, -3.0]);
    drag(&mut session, "b", 1, &[-4.0, -5.0]);
    drag(&mut session, "b", 2, &[-6.0]);
    assert_eq!(levels(&session), [(-3.0, -3.0), (-6.0, -6.0)]);
    live(&mut session, -30.0);
    for want in [[-3.0, -5.0], [-3.0, 0.0], [0.0, 0.0]] {
        edit(&mut session, EditOp::Undo).unwrap();
        let saved: Vec<f64> = levels(&session).iter().map(|(saved, _)| *saved).collect();
        assert_eq!(saved, want);
    }
    assert_eq!(levels(&session)[0], (0.0, 0.0), "the undo of its level replaced the live one");
    assert_eq!(session.editor.show().busses.len(), 2, "the step before is still there");
    edit(&mut session, EditOp::Redo).unwrap();
    assert_eq!(levels(&session)[0], (-3.0, -3.0));

    assert_eq!(edit(&mut session, to("gone", 0.0)), Err(AppError::BusNotFound.into()));
    for db in [6.5, -121.0, f64::NAN, f64::INFINITY] {
        let refused = AppError::BusLevel { bus: "Main".into(), min: SILENCE_DB, max: 6.0 };
        assert_eq!(edit(&mut session, to("main", db)), Err(refused.into()), "{db}");
    }
    // Show mode takes no edit, but live moves.
    session.settings.show_mode = true;
    assert_eq!(edit(&mut session, to("main", -8.0)), Err(AppError::ShowModeLocked.into()));
    let refused = session.edit_in_run(to("main", -8.0), 3, &mut Vec::new());
    assert_eq!(refused, Err(AppError::ShowModeLocked.into()));
    live(&mut session, -9.0);
    assert_eq!(levels(&session)[0], (-3.0, -9.0));
    assert!(!session.editor.show().busses.iter().any(|bus| bus.level_db == -9.0));
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn the_effects_of_a_bus_are_edited_as_a_chain_and_switched_one_by_one() {
    let dir = tempdir("bus-effects");
    let (writer, _) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    let main = || Bus::MAIN.to_owned();
    let set = |effects: &[Effect]| EditOp::SetBusEffects { bus: main(), effects: effects.to_vec().into() };
    let chain = |session: &Session| {
        let effects = session.editor.show().busses[0].effects.clone();
        assert_eq!(session.runner.show().busses[0].effects, effects, "the runner follows");
        effects
    };
    let [eq, reverb] = [EffectType::Eq, EffectType::Reverb].map(|kind| EffectKind::new(kind, true));
    let made = [eq, reverb].map(Effect::new);
    edit(&mut session, set(&made)).unwrap();
    assert_eq!(chain(&session)[..], made);

    // A dragged value is one step, and one that stays is none.
    let revision = session.editor.revision();
    let wet = |to: f64| {
        let mut effects = made.clone();
        assert!(effects[1].kind.set_value(EffectValue::Wet, to));
        effects
    };
    session.edit_in_run(set(&made), 1, &mut Vec::new()).unwrap();
    assert_eq!(session.editor.revision(), revision);
    for to in [0.9, 0.7, 0.5] {
        session.edit_in_run(set(&wet(to)), 1, &mut Vec::new()).unwrap();
    }
    assert_eq!(chain(&session)[..], wet(0.5));
    edit(&mut session, EditOp::Undo).unwrap();
    assert_eq!(chain(&session)[..], made);

    let switch =
        |bus: &str, effect: EffectId, off: bool| EditOp::SetBusEffectOff { bus: bus.into(), effect, off };
    edit(&mut session, switch("main", made[1].id, true)).unwrap();
    let revision = session.editor.revision();
    edit(&mut session, switch("main", made[1].id, true)).unwrap();
    assert_eq!(session.editor.revision(), revision, "it is off already");
    let is_off = |session: &Session| chain(session).iter().map(|effect| effect.off).collect::<Vec<_>>();
    assert_eq!(is_off(&session), [false, true]);
    edit(&mut session, EditOp::Undo).unwrap();
    assert_eq!(is_off(&session), [false, false]);
    // It takes the place of a live switch, also if that changes nothing saved.
    let live = |session: &mut Session| {
        let state = session.runner.state(Instant::now()).busses[0].effects[1].clone();
        (state.off, state.differs)
    };
    let off = jq_core::Control::BusEffectOff { bus: main(), effect: made[1].id, off: Some(true) };
    session.runner.control(off, Instant::now());
    assert_eq!((live(&mut session), is_off(&session)), ((true, true), vec![false, false]));
    edit(&mut session, switch("main", made[1].id, false)).unwrap();
    assert_eq!(live(&mut session), (false, false));

    // What cannot be is brought into what can, also with the list of busses.
    let same = vec![Effect { id: made[0].id, ..made[1].clone() }; jq_show::MAX_EFFECTS + 1];
    let busses = vec![Bus { effects: same.clone().into(), ..Bus::new("main", "Main") }];
    for op in [set(&same), EditOp::SetBusses { busses }] {
        edit(&mut session, op).unwrap();
        let ids: std::collections::HashSet<_> = chain(&session).iter().map(|effect| effect.id).collect();
        assert_eq!((chain(&session).len(), ids.len()), (jq_show::MAX_EFFECTS, jq_show::MAX_EFFECTS));
        edit(&mut session, EditOp::Undo).unwrap();
    }

    let gone = EditOp::SetBusEffects { bus: "gone".into(), effects: Vec::new().into() };
    assert_eq!(edit(&mut session, gone), Err(AppError::BusNotFound.into()));
    assert_eq!(edit(&mut session, switch("gone", made[0].id, true)), Err(AppError::BusNotFound.into()));
    assert_eq!(
        edit(&mut session, switch("main", EffectId::new(), true)),
        Err(AppError::EffectNotFound.into())
    );
    session.settings.show_mode = true;
    for op in [set(&[]), switch("main", made[0].id, true)] {
        assert_eq!(edit(&mut session, op), Err(AppError::ShowModeLocked.into()));
    }
    assert_eq!(chain(&session)[..], made);
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_new_effect_cue_takes_its_time_and_the_state_of_its_target() {
    let dir = tempdir("add-effect-cue");
    let (writer, _) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    let kind = ControlKind::Effect;
    let add = |targets| EditOp::AddControl { kind, index: None, targets, group: None };
    edit(&mut session, add(None)).unwrap();
    let held = |session: &Session| match &session.editor.show().cues.last().unwrap().kind {
        CueKind::Effect(effect) => effect.clone(),
        other => panic!("{other:?}"),
    };
    assert_eq!((held(&session).duration, held(&session).chain.len()), (3.0, 0));
    assert_eq!(session.editor.show().cues.last().unwrap().title, control_title(kind));

    let mut target = Cue::new(CueKind::Sound(SoundCue::placeholder()));
    let reverb = Effect::new(EffectKind::new(EffectType::Reverb, false));
    *target.kind.effects_mut().unwrap() = vec![reverb.clone()].into();
    let id = target.id;
    session.editor.change(|show| show.cues.push(target));
    // The one before it, or a chosen one: both in one step.
    for targets in [None, Some(vec![id])] {
        let before = session.editor.show().clone();
        edit(&mut session, add(targets)).unwrap();
        assert_eq!(held(&session).chain[0].kind, reverb.kind);
        edit(&mut session, EditOp::Undo).unwrap();
        assert_eq!(*session.editor.show(), before);
    }
    // Made of another control cue as well.
    let kind = ControlKind::Pan;
    edit(&mut session, EditOp::AddControl { kind, index: None, targets: None, group: None }).unwrap();
    let ids = vec![session.editor.show().cues.last().unwrap().id];
    edit(&mut session, EditOp::SetCueType { ids, kind: ControlKind::Effect }).unwrap();
    assert_eq!(held(&session).chain[0].kind, reverb.kind);
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn new_cues_are_numbered_as_the_show_reads_numbers() {
    let dir = tempdir("numbering");
    let (writer, _) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    add_wait(&mut session);
    add_wait(&mut session);
    edit(&mut session, EditOp::AddWait { index: Some(1), group: None }).unwrap();
    edit(&mut session, EditOp::SetNumbering { numbering: Numbering::Parts }).unwrap();
    edit(&mut session, EditOp::AddWait { index: Some(1), group: None }).unwrap();
    assert_eq!(numbers(&session.editor.show().cues), ["1", "1.1", "1.5", "2"], "numbers given stay");
    edit(&mut session, EditOp::Undo).unwrap();
    edit(&mut session, EditOp::Undo).unwrap();
    assert_eq!(session.editor.show().numbering, Numbering::Decimal, "an undo step of its own");
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn new_cues_are_numbered_where_they_go() {
    let dir = tempdir("add");
    let (writer, _) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    let first = add_wait(&mut session);
    add_wait(&mut session);
    edit(&mut session, EditOp::AddWait { index: Some(1), group: None }).unwrap();
    edit(&mut session, EditOp::AddGroup { index: None, group: None }).unwrap();
    let group = session.editor.show().cues.last().unwrap().id;
    edit(&mut session, EditOp::AddPlaceholder { index: None, group: Some(group) }).unwrap();
    edit(&mut session, EditOp::AddGoto { index: None, group: Some(group) }).unwrap();
    edit(&mut session, EditOp::AddScene { index: Some(0) }).unwrap();
    let cues = &session.editor.show().cues;
    assert_eq!(numbers(cues), ["", "1", "1.5", "2", "3"], "scene markers get no number");
    assert_eq!(numbers(group_cues(&session, group)), ["3.1", "3.2"]);
    let wait = session.editor.show().cue(first).unwrap();
    assert_eq!((wait.title.as_str(), wait.follow.when), ("Wait", FollowWhen::End));

    // A control cue on one target is named after it.
    edit(
        &mut session,
        EditOp::AddControl {
            kind: ControlKind::Volume,
            index: None,
            targets: Some(vec![first]),
            group: None,
        },
    )
    .unwrap();
    let fade = session.editor.show().cues.last().unwrap();
    assert_eq!(fade.title, format!("{} Wait", control_title(ControlKind::Volume)));
    assert!(
        matches!(&fade.kind, CueKind::Volume(v) if v.duration == Some(3.0) && v.targets == Targets::Cues(vec![first]))
    );
    let watch = Stopwatch { id: "w".into(), name: "Vorstellung".into(), countdown: None };
    edit(&mut session, EditOp::SetStopwatches { stopwatches: vec![watch] }).unwrap();
    edit(
        &mut session,
        EditOp::AddControl { kind: ControlKind::Stopwatch, index: None, targets: None, group: None },
    )
    .unwrap();
    let stopwatch = session.editor.show().cues.last().unwrap();
    assert!(matches!(&stopwatch.kind, CueKind::Stopwatch(w) if w.stopwatch.as_deref() == Some("w")));
    assert_eq!(stopwatch.title, control_title(ControlKind::Stopwatch), "no single target");

    // Each addition is one undo step; the runner follows.
    let count = session.editor.show().cues.len();
    edit(&mut session, EditOp::Undo).unwrap();
    assert_eq!(session.editor.show().cues.len(), count - 1);
    assert_eq!(session.runner.show().cues.len(), count - 1);
    assert!(edit(&mut session, EditOp::AddWait { index: None, group: Some(CueId::new()) }).is_err());
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn revert_to_saved_undoes_the_edits_since_in_one_step() {
    let dir = tempdir("revert");
    let (writer, _) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    add_wait(&mut session);
    add_wait(&mut session);
    let revision = session.editor.revision();
    assert!(session.editor.is_dirty());
    edit(&mut session, EditOp::RevertToSaved).unwrap();
    assert!(session.editor.show().cues.is_empty() && !session.editor.is_dirty());
    assert!(session.runner.show().cues.is_empty(), "the runner follows");
    edit(&mut session, EditOp::RevertToSaved).unwrap();
    assert_eq!(session.editor.revision(), revision + 1, "nothing to revert: no step");
    edit(&mut session, EditOp::Undo).unwrap();
    assert_eq!(session.editor.show().cues.len(), 2, "one undo brings both back");

    // In show mode while not locked; the lock stays as it is.
    session.settings.show_mode = true;
    edit(&mut session, EditOp::RevertToSaved).unwrap();
    assert!(session.editor.show().cues.is_empty());
    session.settings.show_mode = false;
    edit(&mut session, EditOp::Undo).unwrap();
    edit(&mut session, EditOp::LockShowMode { locked: true }).unwrap();
    assert_eq!(edit(&mut session, EditOp::RevertToSaved), Err(AppError::ShowModeLocked.into()));
    session.settings.show_mode = false;
    edit(&mut session, EditOp::RevertToSaved).unwrap();
    assert!(session.editor.show().cues.is_empty() && session.editor.show().show_mode_locked);
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn nudge_moves_level_pan_and_rate_within_their_limits() {
    let dir = tempdir("nudge");
    let (writer, _) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    edit(&mut session, EditOp::AddPlaceholder { index: None, group: None }).unwrap();
    let id = session.editor.show().cues[0].id;
    let sound = |session: &Session| match &session.editor.show().cue(id).unwrap().kind {
        CueKind::Sound(s) => (s.volume_db, s.pan, s.speed.rate),
        _ => unreachable!(),
    };
    let nudge = |session: &mut Session, volume_db, pan, rate| {
        edit(session, EditOp::Nudge { cues: vec![id], volume_db, pan, rate }).unwrap();
    };
    let (db, ..) = sound(&session);
    nudge(&mut session, 1.0, 0.1, 1.0);
    let (after, pan, rate) = sound(&session);
    assert!((after - (db + 1.0)).abs() < 1e-9 && (pan - 0.1).abs() < 1e-9 && (rate - 101.0).abs() < 1e-9);
    nudge(&mut session, 100.0, 5.0, 100.0);
    let limits = session.editor.show().level_limits;
    assert_eq!(sound(&session), (limits.max_db, 1.0, 150.0), "within the limits");
    nudge(&mut session, -200.0, 0.0, 0.0);
    assert_eq!(sound(&session).0, jq_show::SILENCE_DB, "at the minimum it is silence");
    nudge(&mut session, 1.0, 0.0, 0.0);
    assert_eq!(sound(&session).0, limits.min_db + 1.0, "from silence it starts at the minimum");
    edit(&mut session, EditOp::Undo).unwrap();
    assert_eq!(sound(&session).0, jq_show::SILENCE_DB, "each nudge is an undo step");
    assert!(
        edit(&mut session, EditOp::Nudge { cues: vec![CueId::new()], volume_db: 1.0, pan: 0.0, rate: 0.0 })
            .is_err()
    );
    // Quick steps (one run, as the program sends them) are one undo step.
    let before = sound(&session);
    let step = |session: &mut Session, volume_db: f64, pan: f64| {
        let op = EditOp::Nudge { cues: vec![id], volume_db, pan, rate: 0.0 };
        session.edit_in_run(op, 7, &mut Vec::new()).unwrap();
    };
    step(&mut session, 1.0, 0.0);
    step(&mut session, 1.0, 0.0);
    step(&mut session, 0.0, -0.1);
    assert_ne!(sound(&session), before);
    edit(&mut session, EditOp::Undo).unwrap();
    assert_eq!(sound(&session), before, "one undo takes back the whole run");
    nudge(&mut session, 0.0, 0.0, 200.0);
    let revision = session.editor.revision();
    nudge(&mut session, 0.0, 0.0, 1.0);
    assert_eq!(session.editor.revision(), revision, "at the limit already: no step");
    session.settings.show_mode = true;
    assert!(
        edit(&mut session, EditOp::Nudge { cues: vec![id], volume_db: 1.0, pan: 0.0, rate: 0.0 }).is_err()
    );
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}

/// A slider still held as show mode begins is not written any more: what it was dragged to is not played on.
#[test]
fn show_mode_takes_back_a_drag() {
    let dir = tempdir("live-drag");
    let (writer, _) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    let id = add_wait(&mut session);
    let mut dragged = session.editor.show().cue(id).unwrap().clone();
    let before = dragged.pre_wait;
    dragged.pre_wait = 7.0;
    session.live_cue(dragged);
    assert_eq!(session.runner.show().cue(id).unwrap().pre_wait, 7.0);
    session.set_show_mode(true, &mut Vec::new()).unwrap();
    assert_eq!(session.runner.show().cue(id).unwrap().pre_wait, before);
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn nudge_moves_level_and_pan_of_a_live_cue() {
    let mut cue = live("1", LiveCue::new("mic"));
    nudge(&mut cue, LevelLimits::default(), Nudge { volume_db: -2.0, pan: 0.5, rate: 10.0 }, &|_| None);
    assert_eq!(cue.kind, CueKind::Live(LiveCue { volume_db: -2.0, pan: 0.5, ..LiveCue::new("mic") }));
}

#[test]
fn nudge_on_a_playlist_moves_what_is_heard() {
    let mut list = jq_show::PlaylistCue::new(vec!["a.wav".into(), "b.wav".into()]);
    list.items[1].overrides.pan = Some(-1.0);
    list.items[1].overrides.rate = Some(80.0);
    let mut cue = Cue::new(CueKind::Playlist(list));
    let limits = LevelLimits::default();
    let by = Nudge { volume_db: 1.0, pan: 0.5, rate: 10.0 };
    let values = |cue: &Cue| match &cue.kind {
        CueKind::Playlist(p) => {
            let own = &p.items[1].overrides;
            (p.volume_db, p.pan, p.speed.rate, own.pan, own.rate)
        }
        _ => unreachable!(),
    };
    let (db, ..) = values(&cue);
    nudge(&mut cue, limits, by, &|_| Some(1));
    assert_eq!(values(&cue), (db + 1.0, 0.0, 100.0, Some(-0.5), Some(90.0)), "the item's own pan and rate");
    nudge(&mut cue, limits, by, &|_| Some(0));
    assert_eq!(
        values(&cue),
        (db + 2.0, 0.5, 110.0, Some(-0.5), Some(90.0)),
        "an item without: the playlist's"
    );
    nudge(&mut cue, limits, by, &|_| None);
    assert_eq!(values(&cue), (db + 3.0, 1.0, 120.0, Some(-0.5), Some(90.0)), "none plays: the playlist's");
}

/// Flags are set in show mode, also in a locked show; the note after the flag is one undo step with it, and a cue
/// that is gone refuses them all.
#[test]
fn flags_are_set_in_show_mode() {
    let dir = tempdir("flags");
    let (writer, _) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    let id = add_wait(&mut session);
    session.settings.show_mode = true;
    let flag = |note: &str| EditOp::SetFlags { flags: vec![(id, Some(note.into()))] };
    let now = |session: &Session| session.editor.show().cue(id).unwrap().flag.clone();
    session.edit_in_run(flag(""), 1, &mut Vec::new()).unwrap();
    assert_eq!(now(&session).as_deref(), Some(""));
    session.edit_in_run(flag("too loud"), 1, &mut Vec::new()).unwrap();
    assert_eq!(now(&session).as_deref(), Some("too loud"));
    let gone = EditOp::SetFlags { flags: vec![(id, None), (CueId::new(), None)] };
    assert_eq!(edit(&mut session, gone), Err(ShowError::CueNotFound.into()));
    session.settings.show_mode = false;
    edit(&mut session, EditOp::Undo).unwrap();
    assert_eq!(now(&session), None, "flag and note");
    edit(&mut session, EditOp::LockShowMode { locked: true }).unwrap();
    edit(&mut session, flag("late")).unwrap();
    assert_eq!(now(&session).as_deref(), Some("late"));
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_locked_show_takes_no_edits() {
    let dir = tempdir("locked");
    let (writer, _) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    add_wait(&mut session);
    edit(&mut session, EditOp::LockShowMode { locked: true }).unwrap();
    assert!(session.settings.show_mode, "locking enters show mode");
    assert_eq!(
        edit(&mut session, EditOp::AddWait { index: None, group: None }),
        Err(AppError::ShowModeLocked.into())
    );
    assert_eq!(edit(&mut session, EditOp::Undo), Err(AppError::ShowModeLocked.into()));
    assert_eq!(session.editor.show().cues.len(), 1);

    // Unlocking is an edit show mode takes.
    edit(&mut session, EditOp::LockShowMode { locked: false }).unwrap();
    assert!(session.settings.show_mode, "unlocking does not leave show mode");
    session.settings.show_mode = false;
    // An undo that brings the lock back enters show mode again.
    edit(&mut session, EditOp::Undo).unwrap();
    assert!(session.editor.show().show_mode_locked && session.settings.show_mode);
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn cue_edits_are_checked_and_capped() {
    let dir = tempdir("update");
    let (writer, _) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    edit(&mut session, EditOp::AddPlaceholder { index: None, group: None }).unwrap();
    let mut sound = session.editor.show().cues[0].clone();
    let wait = add_wait(&mut session);

    if let CueKind::Sound(s) = &mut sound.kind {
        s.volume_db = 20.0;
    }
    edit(&mut session, EditOp::UpdateCue { cue: Box::new(sound.clone()) }).unwrap();
    let volume = |session: &Session| match &session.editor.show().cues[0].kind {
        CueKind::Sound(s) => s.volume_db,
        _ => panic!(),
    };
    assert_eq!(volume(&session), LevelLimits::default().max_db, "capped at the show's maximum");
    let unknown = Cue::new(CueKind::Wait(WaitCue { duration: 1.0 }));
    assert_eq!(
        edit(&mut session, EditOp::UpdateCue { cue: Box::new(unknown.clone()) }),
        Err(ShowError::CueNotFound.into())
    );
    assert_eq!(
        edit(&mut session, EditOp::UpdateCues { cues: vec![sound.clone(), unknown] }),
        Err(ShowError::CueNotFound.into())
    );
    sound.hotkey = Some(Chord::new("Space", " "));
    assert!(edit(&mut session, EditOp::UpdateCue { cue: Box::new(sound.clone()) }).is_err(), "GO's key");

    // New limits bring the volumes in at once.
    assert!(
        edit(&mut session, EditOp::SetLevelLimits { limits: LevelLimits { max_db: 0.0, min_db: -3.0 } })
            .is_err()
    );
    edit(&mut session, EditOp::SetLevelLimits { limits: LevelLimits { max_db: -6.0, min_db: -60.0 } })
        .unwrap();
    assert_eq!(volume(&session), -6.0);
    edit(&mut session, EditOp::Undo).unwrap();
    assert_eq!(volume(&session), 6.0, "with the limits, in one step");

    assert_eq!(
        edit(&mut session, EditOp::SetCueType { ids: vec![wait], kind: ControlKind::Pan }),
        Err(AppError::ConvertControlOnly.into())
    );
    edit(
        &mut session,
        EditOp::AddControl { kind: ControlKind::Volume, index: None, targets: None, group: None },
    )
    .unwrap();
    let fade = session.editor.show().cues.last().unwrap().id;
    edit(&mut session, EditOp::SetCueType { ids: vec![fade], kind: ControlKind::Pan }).unwrap();
    assert!(matches!(session.editor.show().cue(fade).unwrap().kind, CueKind::Pan(_)));
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_timecode_cue_is_added_anywhere_and_the_rate_is_the_shows() {
    let dir = tempdir("add-timecode");
    let (writer, _) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    edit(&mut session, EditOp::AddTimecode { index: None, group: None }).unwrap();
    let cue = session.editor.show().cues[0].clone();
    assert_eq!(cue.title, t!("session.title.timecode"));
    assert_eq!(cue.kind, CueKind::Timecode(jq_show::TimecodeCue::default()));
    // On a button it is started again, as what sounds there is.
    let op = Box::new(EditOp::AddTimecode { index: None, group: None });
    edit(&mut session, EditOp::Board(BoardOp::Fill { page: None, cell: jq_show::Cell::new(0, 0), op }))
        .unwrap();
    let button = &session.editor.show().soundboard[0].buttons[0];
    let ButtonContent::Cue(own) = &button.content else { panic!("its own cue") };
    assert_eq!(own.second_trigger, SecondTrigger::Restart);
    let rate = jq_show::FrameRate::F30;
    edit(&mut session, EditOp::SetTimecodeRate { rate }).unwrap();
    assert_eq!((session.editor.show().timecode_rate, session.runner.show().timecode_rate), (rate, rate));
    edit(&mut session, EditOp::Undo).unwrap();
    assert_eq!(session.editor.show().timecode_rate, jq_show::FrameRate::default());
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}
