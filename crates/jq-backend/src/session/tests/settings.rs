//! Settings: checked, applied, stored, and what is only tried.

use super::*;

#[test]
fn settings_are_written_in_the_background() {
    let dir = tempdir("settings");
    let (writer, notices) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    let release = writer.hold();
    session.set_layout(Some(serde_json::json!({ "root": "cues" })));
    session.set_selection_mode(SelectionMode::PlayheadFollows);
    session.set_audio_dir(Some(dir.clone()));
    // The show thread went on without waiting for the disk.
    let path = dir.join("settings.json");
    assert_eq!(LocalSettings::load(&path, "x").unwrap().layout, None);
    drop(release);
    writer.flush_all();
    let saved = LocalSettings::load(&path, &session.file.show.id.to_string()).unwrap();
    assert_eq!(saved.layout, Some(serde_json::json!({ "root": "cues" })));
    assert_eq!((saved.selection_mode, saved.audio_dir), (SelectionMode::PlayheadFollows, Some(dir.clone())));
    assert!(notices.try_iter().next().is_none());

    // A failed write is reported, not lost silently.
    std::fs::remove_file(&path).unwrap();
    std::fs::create_dir(&path).unwrap();
    session.set_audio_dir(None);
    writer.flush_all();
    let failed: Vec<Notice> = notices.try_iter().collect();
    assert!(matches!(&failed[..], [Notice::SettingsNotSaved { .. }]), "{failed:?}");
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn how_shows_are_created_is_remembered() {
    let dir = tempdir("remember");
    let (writer, _notices) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    let new_show = NewShowOptions { dir: Some(dir.clone()), create_media: false, ..Default::default() };
    let save_as = SaveAsOptions { create_folder: false, copy_media: false };
    session.remember_new_show(new_show.clone());
    session.remember_save_as(save_as);
    // Settings sent by the UI leave them alone.
    session.set_settings(LocalSettings::default(), &mut Vec::new()).unwrap();
    writer.flush_all();
    let saved = LocalSettings::load_general(&dir.join("settings.json")).unwrap();
    assert_eq!((saved.new_show, saved.save_as), (new_show, save_as));
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn level_limits_of_a_show_edited_by_hand_are_brought_into_range() {
    let dir = tempdir("limits");
    let (writer, _notices) = Writer::spawn();
    let show = |max_db, min_db| Show {
        name: "Show".into(),
        level_limits: LevelLimits { max_db, min_db },
        ..Show::default()
    };
    let path = dir.join("Show.jqshow");
    let open = |show: Show| {
        std::fs::create_dir_all(dir.join("media")).unwrap();
        ShowFile::new(path.clone(), show).save().unwrap();
        let mut notices = Vec::new();
        let session = open_session_with(&dir, &writer, Libraries::bundled(), &mut notices);
        let corrected = notices.iter().any(|n| matches!(n, Notice::LevelLimitsCorrected { .. }));
        (session, corrected)
    };
    let (mut session, corrected) = open(show(100.0, -60.0));
    let limits = LevelLimits { max_db: 24.0, min_db: -60.0 };
    assert_eq!((session.editor.show().level_limits, corrected), (limits, true));
    assert_eq!(session.runner.show().level_limits, limits);
    // So are those of a restored autosave.
    session.recovery = Some((show(3.0, 3.0), SystemTime::now()));
    let mut notices = Vec::new();
    session.recover(true, &mut notices);
    let limits = LevelLimits { max_db: 3.0, min_db: -3.0 };
    assert_eq!(session.editor.show().level_limits, limits);
    assert!(matches!(notices[..], [Notice::LevelLimitsCorrected { min_db: -3.0, max_db: 3.0 }]));
    assert!(session.check_level_limits(limits).is_ok(), "as the settings accept them");

    let (session, corrected) = open(show(24.0, -100.0));
    assert_eq!((session.editor.show().level_limits.max_db, corrected), (24.0, false));
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn routing_a_device_lacks_stays_silent_unless_set_now() {
    let dir = tempdir("missing-channels");
    let (writer, _notices) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    session.output = AudioOutput::null(48_000, 2, 1).0;
    session.audio_error = None;
    // As after switching from a bigger device: the preview pair is gone.
    session.settings.channels = Some(2);
    session.settings.preview_channel = Some(3);
    let mut notices = Vec::new();
    let settings = LocalSettings { fade_all: 2.0, ..session.settings.clone() };
    assert!(session.set_settings(settings, &mut notices).is_ok());
    assert!(
        notices
            .iter()
            .any(|n| matches!(n, Notice::BusChannels { bus: None, missing, .. } if *missing == [3, 4])),
        "{notices:?}"
    );
    assert_eq!(session.settings.fade_all, 2.0);

    // Routing set now must exist.
    let settings = LocalSettings { preview_channel: Some(5), ..session.settings.clone() };
    assert!(session.set_settings(settings, &mut Vec::new()).is_err());
    assert_eq!(session.settings.preview_channel, Some(3));
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_tried_preview_level_is_not_stored() {
    let dir = tempdir("preview-level");
    let (writer, _notices) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    let stored = || {
        writer.flush_all();
        LocalSettings::load_general(&dir.join("settings.json")).unwrap().preview_level_db
    };
    let at =
        |level: f64, session: &Session| LocalSettings { preview_level_db: level, ..session.settings.clone() };
    session.set_settings(at(-6.0, &session), &mut Vec::new()).unwrap();
    assert_eq!(stored(), -6.0);
    session.hear_preview_level(Some(-20.0));
    // Something else is stored meanwhile.
    session.set_audio_dir(Some(dir.clone()));
    assert_eq!((stored(), session.settings.preview_level_db), (-6.0, -6.0));
    for db in [12.5, -121.0, f64::NAN] {
        let refused = AppError::RouteLevel { min: SILENCE_DB, max: Route::MAX_DB };
        assert_eq!(session.set_settings(at(db, &session), &mut Vec::new()), Err(refused.into()));
    }
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_tried_matrix_is_not_stored() {
    use jq_core::OutputLevels;
    let dir = tempdir("output-levels");
    let (writer, _notices) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    let id = session.file.show.id.to_string();
    let stored = || {
        writer.flush_all();
        OutputMatrix::of(&LocalSettings::load(&dir.join("settings.json"), &id).unwrap())
    };
    let with = |levels: &OutputLevels, session: &Session| LocalSettings {
        output_levels: levels.clone(),
        ..session.settings.clone()
    };
    let set = OutputLevels { overall: -6.0, channels: [(2, -20.0)].into() };
    session.set_settings(with(&set, &session), &mut Vec::new()).unwrap();
    let before = stored();
    assert_eq!(before.levels, set);
    let levels = OutputLevels { overall: -30.0, ..set.clone() };
    let routing = [(Bus::MAIN.to_owned(), Vec::new())].into();
    session.hear_matrix(Some(OutputMatrix { routing, levels }));
    // Something else is stored meanwhile.
    session.set_audio_dir(Some(dir.clone()));
    assert_eq!(stored(), before);
    assert!(before.is_of(&session.settings));
    for db in [12.5, -121.0, f64::NAN] {
        let refused = AppError::RouteLevel { min: SILENCE_DB, max: Route::MAX_DB };
        for levels in [
            OutputLevels { overall: db, ..OutputLevels::default() },
            OutputLevels { overall: 0.0, channels: [(2, db)].into() },
        ] {
            let result = session.set_settings(with(&levels, &session), &mut Vec::new());
            assert_eq!(result, Err(refused.clone().into()));
        }
    }
    let none = OutputLevels { overall: 0.0, channels: [(0, 1.0)].into() };
    let result = session.set_settings(with(&none, &session), &mut Vec::new());
    assert_eq!(result, Err(AppError::ChannelsFromOne.into()));
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn crosspoints_must_exist_when_they_are_set() {
    let dir = tempdir("crosspoints");
    let (writer, _notices) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    session.output = AudioOutput::null(48_000, 2, 1).0;
    session.audio_error = None;
    session.settings.channels = Some(2);
    let mut set = |change: &dyn Fn(&mut LocalSettings)| {
        let mut settings = session.settings.clone();
        change(&mut settings);
        let mut notices = Vec::new();
        session.set_settings(settings, &mut notices)?;
        assert_eq!(session.runner.settings().output_routing, session.settings.output_routing);
        Ok::<_, Error>(notices)
    };
    let route = |channel, db| Route { side: BusSide::Left, channel, level_db: db };
    let main = |routes: Vec<Route>| {
        move |settings: &mut LocalSettings| {
            settings.output_routing.insert(Bus::MAIN.into(), routes.clone());
        }
    };
    assert_eq!(set(&main(vec![route(2, -6.0)])), Ok(vec![]));
    assert_eq!(set(&main(vec![route(1, 0.0), route(3, SILENCE_DB)])), Ok(vec![]), "silent, so not used");
    assert_eq!(set(&main(vec![])), Ok(vec![]), "nowhere, on purpose");
    let missing = |missing: &[usize]| AppError::ChannelsMissing {
        bus: Some("Main".into()),
        missing: missing.to_vec(),
        name: jq_audio::SILENT_DEVICE.into(),
        limit: 2,
        set: true,
    };
    assert_eq!(
        set(&main(vec![route(4, 0.0), route(1, 0.0), route(3, -20.0), route(4, 1.0)])),
        Err(missing(&[3, 4]).into())
    );
    assert_eq!(set(&main(vec![route(0, 0.0)])), Err(AppError::ChannelsFromOne.into()));
    for db in [12.5, -121.0, f64::NAN] {
        let refused = AppError::RouteLevel { min: SILENCE_DB, max: Route::MAX_DB };
        assert_eq!(set(&main(vec![route(1, db)])), Err(refused.into()), "{db}");
    }
    // Set for a bigger device: it stays, and what is silent is named.
    session.settings.output_routing.insert(Bus::MAIN.into(), vec![route(1, 0.0), route(8, 0.0)]);
    let mut notices = Vec::new();
    let settings = LocalSettings { fade_all: 2.0, ..session.settings.clone() };
    session.set_settings(settings, &mut notices).unwrap();
    let expected = Notice::BusChannels { bus: Some("Main".into()), missing: vec![8], channels: 2 };
    assert_eq!(notices, [expected]);
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn channels_must_fit_the_device() {
    let ag08 = device(Some(8));
    let used = |monitor: &[usize]| {
        vec![(Some("Main".to_string()), vec![1, 2]), (Some("Monitor".to_string()), monitor.to_vec())]
    };
    assert!(check_used(&ag08, None, used(&[7, 8])).is_ok());
    assert_eq!(
        check_used(&ag08, None, used(&[8, 9, 10])),
        Err(AppError::ChannelsMissing {
            bus: Some("Monitor".into()),
            missing: vec![9, 10],
            name: "AG08".into(),
            limit: 8,
            set: false
        }
        .into())
    );
    assert!(check_used(&device(None), None, vec![(None, vec![31, 32])]).is_ok(), "unknown passes");
}

#[test]
fn channels_must_fit_a_set_channel_count() {
    let ag08 = device(Some(8));
    assert_eq!(
        check_used(&ag08, Some(4), vec![(Some("Main".to_string()), vec![4, 5])]),
        Err(AppError::ChannelsMissing {
            bus: Some("Main".into()),
            missing: vec![5],
            name: "AG08".into(),
            limit: 4,
            set: true
        }
        .into())
    );
    assert_eq!(
        check_used(&ag08, Some(10), vec![(Some("Main".to_string()), vec![1, 2])]),
        Err(AppError::DeviceTooFewChannels { name: "AG08".into(), max: 8, channels: 10 }.into())
    );
}

#[test]
fn show_settings_are_checked_before_they_change() {
    let dir = tempdir("show-settings");
    let (writer, _) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    let watch = |id: &str, name: &str, countdown| Stopwatch { id: id.into(), name: name.into(), countdown };
    for bad in [
        vec![watch("w", "Pause", Some(0.0))],
        vec![watch("w", "Pause", Some(MAX_COUNTDOWN + 1.0))],
        vec![watch("w", "Pause", None), watch("w", "Akt", None)],
        vec![watch(" ", "Pause", None)],
        vec![watch("w", " ", None)],
    ] {
        assert!(edit(&mut session, EditOp::SetStopwatches { stopwatches: bad.clone() }).is_err(), "{bad:?}");
    }
    assert!(session.editor.show().stopwatches.is_empty());
    let fine = vec![watch("w", "Pause", Some(900.0)), watch("v", "Akt", None)];
    edit(&mut session, EditOp::SetStopwatches { stopwatches: fine.clone() }).unwrap();
    assert_eq!(session.editor.show().stopwatches, fine);

    let device = |id: &str, host: &str, port| NetDevice {
        id: id.into(),
        name: "Licht".into(),
        host: host.into(),
        port,
        template: None,
    };
    for bad in [
        vec![device("l", "", 8000)],
        vec![device("l", "10.0.0.2", 0)],
        vec![device("l", "10.0.0.2", 8000), device("l", "10.0.0.3", 8000)],
    ] {
        assert!(edit(&mut session, EditOp::SetDevices { devices: bad.clone() }).is_err(), "{bad:?}");
    }
    edit(&mut session, EditOp::SetDevices { devices: vec![device("l", "10.0.0.2", 8000)] }).unwrap();
    edit(&mut session, EditOp::AddOsc { index: None, group: None }).unwrap();
    let osc = session.editor.show().cues.last().unwrap();
    assert!(matches!(&osc.kind, CueKind::Osc(o) if o.device.as_deref() == Some("l")), "the first device");

    assert!(edit(&mut session, EditOp::SetNormalization { target: -50.0, on_import: true }).is_err());
    edit(&mut session, EditOp::SetNormalization { target: -23.0, on_import: true }).unwrap();
    let show = session.editor.show();
    assert_eq!((show.loudness_target, show.normalize_on_import), (-23.0, true));

    let fade = Exclusive { on: true, fade: -1.0, ..Exclusive::default() };
    assert!(edit(&mut session, EditOp::SetExclusive { exclusive: fade }).is_err(), "no negative fade");
    let mut cue = session.editor.show().cues.last().unwrap().clone();
    cue.others = Some(jq_show::OthersEffect { duck_db: 5.0, ..Default::default() });
    let changed = EditOp::UpdateCue { cue: Box::new(cue.clone()) };
    assert!(edit(&mut session, changed).is_err(), "ducking lowers");
    for (threshold_db, fits) in [(3.0, false), (f64::NAN, false), (-30.0, true)] {
        let key = Some(jq_show::DuckKey { threshold_db, ..Default::default() });
        cue.others = Some(jq_show::OthersEffect { key, ..Default::default() });
        let changed = EditOp::UpdateCue { cue: Box::new(cue.clone()) };
        assert_eq!(edit(&mut session, changed).is_ok(), fits, "{threshold_db}");
    }
    let on = Exclusive { on: true, ..Exclusive::default() };
    edit(&mut session, EditOp::SetExclusive { exclusive: on.clone() }).unwrap();
    assert_eq!(session.editor.show().exclusive, on);
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}
