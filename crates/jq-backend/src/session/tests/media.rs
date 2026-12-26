//! Files: found, copied in, relinked, locked and normalized.

use super::*;

/// A load at a time does not wait for the lengths read in the background: one still being read is read at once.
#[test]
fn a_load_reads_the_lengths_still_being_read() {
    let dir = tempdir("lengths");
    let (writer, _notices) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    let media = session.file.media_dir();
    std::fs::create_dir_all(&media).unwrap();
    let frames = crate::remote::render::RATE as usize / 2;
    let mut wav = crate::remote::render::wav_header(frames).to_vec();
    wav.resize(wav.len() + frames * 4, 0);
    std::fs::write(media.join("Half.wav"), wav).unwrap();
    session.media.insert("Half.wav".into(), MediaFile::new(false));
    let lengths = session.file_lengths();
    assert_eq!(lengths.get(&paths::resolve(&media, "Half.wav")), Some(&0.5));
    let _ = std::fs::remove_dir_all(&dir);
}

/// A pipe nobody writes into is a file that never answers.
#[cfg(unix)]
#[test]
fn a_load_does_not_wait_for_a_file_that_does_not_answer() {
    let dir = tempdir("lengths-hang");
    let (writer, _notices) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    let pipe = session.file.media_dir().join("pipe.wav");
    assert!(std::process::Command::new("mkfifo").arg(&pipe).status().unwrap().success());
    session.media.insert("pipe.wav".into(), MediaFile::new(false));
    session.media.insert("known.wav".into(), MediaFile { duration: Some(3.0), ..MediaFile::new(false) });
    let asked = Instant::now();
    let lengths = session.file_lengths();
    assert!(asked.elapsed() < Duration::from_secs(4));
    assert_eq!(lengths.into_values().collect::<Vec<_>>(), [3.0]);
    // The other end ends the thread's waiting.
    drop(std::fs::OpenOptions::new().write(true).open(&pipe));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn what_edits_change_about_files_is_looked_up_in_the_background() {
    let dir = tempdir("background-check");
    let (writer, _notices) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    let media = dir.join("media");
    std::fs::write(media.join("Wind.wav"), b"x").unwrap();
    let mut ids = Vec::new();
    for file in ["Wind.wav", "gone.wav"] {
        let cue = Cue::new(CueKind::Sound(SoundCue::new(file)));
        ids.push(cue.id);
        session.editor.change(|show| show.cues.push(cue));
    }
    let mut notices = Vec::new();
    session.show_changed();
    let missing = |session: &Session| {
        let view = session.view();
        ids.iter().filter(|id| view.cue_info[id].missing).copied().collect::<Vec<_>>()
    };
    assert!(missing(&session).is_empty(), "not looked yet");
    tick_until(&mut session, &mut notices, |s| !missing(s).is_empty());
    assert_eq!(missing(&session), [ids[1]]);
    tick_until(&mut session, &mut notices, |s| s.media.values().all(|m| !m.probing));
    assert!(notices.is_empty(), "an edit is no change on disk: {notices:?}");

    // The folder going away and coming back.
    assert!(session.view().media_dir_exists);
    std::fs::remove_dir_all(&media).unwrap();
    tick_until(&mut session, &mut notices, |s| !s.view().media_dir_exists && missing(s).len() == 2);
    assert!(notices.contains(&Notice::FileNowMissing { file: "Wind.wav".into() }), "{notices:?}");
    std::fs::create_dir(&media).unwrap();
    std::fs::write(media.join("Wind.wav"), b"x").unwrap();
    tick_until(&mut session, &mut notices, |s| s.view().media_dir_exists && missing(s) == [ids[1]]);
    assert!(notices.contains(&Notice::FileBack { file: "Wind.wav".into() }), "{notices:?}");
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}

#[cfg(windows)]
#[test]
fn a_file_copied_in_during_show_mode_is_locked_too() {
    let dir = tempdir("lock-copied");
    let (writer, _notices) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    let picked = dir.join("picked.wav");
    std::fs::write(&picked, b"x").unwrap();
    let import = Import { copy_outside: true, ..Import::default() };
    edit(&mut session, EditOp::AddSounds { paths: vec![picked], index: None, import, group: None }).unwrap();
    // Show mode as it began before the copy was there.
    session.settings.show_mode = true;
    let deadline = Instant::now() + Duration::from_secs(5);
    while !session.copies.is_empty() {
        assert!(Instant::now() < deadline, "not copied in time");
        std::thread::sleep(Duration::from_millis(5));
        session.media_tick(&mut Vec::new());
    }
    let copied = session.media_dir().join("picked.wav");
    assert!(std::fs::write(&copied, b"y").is_err(), "held like the others");
    session.set_show_mode(false, &mut Vec::new()).unwrap();
    std::fs::write(&copied, b"y").unwrap();
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn missing_files_found_during_show_mode_are_taken_once_it_ends() {
    let dir = tempdir("search-show-mode");
    let (writer, _notices) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    let sounds = dir.join("sounds");
    std::fs::create_dir(&sounds).unwrap();
    std::fs::write(sounds.join("a.wav"), b"a").unwrap();
    session.editor.change(|show| show.cues.push(Cue::new(CueKind::Sound(SoundCue::new("gone/a.wav")))));
    let file = |session: &Session| match &session.editor.show().cues[0].kind {
        CueKind::Sound(s) => s.file.clone(),
        _ => unreachable!(),
    };
    let mut notices = Vec::new();
    session.edit(EditOp::Relink { dir: sounds, copy_outside: false }, &mut notices).unwrap();
    session.set_show_mode(true, &mut notices).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while session.searching() {
        assert!(Instant::now() < deadline);
        session.media_tick(&mut notices);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(file(&session), "gone/a.wav", "show mode changes no cue");
    session.set_show_mode(false, &mut notices).unwrap();
    assert!(file(&session).ends_with("sounds/a.wav"), "{}", file(&session));
    edit(&mut session, EditOp::Undo).unwrap();
    assert_eq!(file(&session), "gone/a.wav", "one undo step");
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn relinking_media_path_replaces_all_cue_uses() {
    let quieter = jq_show::ItemOverrides { gain_db: -6.0, ..Default::default() };
    let sound =
        Cue::new(CueKind::Sound(SoundCue { normalize_db: Some(1.0), ..SoundCue::new("missing.wav") }));
    let mut list = PlaylistCue::new(vec!["missing.wav".into(), "missing.wav".into(), "other.wav".into()]);
    list.items.iter_mut().zip([2.0, 2.0, 3.0]).for_each(|(item, db)| item.normalize_db = Some(db));
    list.items[1].overrides = quieter;
    let playlist = Cue::new(CueKind::Playlist(list));
    let mut group = Cue::new(CueKind::Group(GroupCue {
        cues: vec![sound.clone(), playlist.clone()],
        ..GroupCue::default()
    }));

    assert_eq!(media_users([&group], "missing.wav"), [sound.id, playlist.id]);

    let mut kept = group.clone();
    replace_media_path(&mut kept, "missing.wav", "replacement.wav", false);
    let CueKind::Group(kept) = kept.kind else { panic!("expected group") };
    let CueKind::Playlist(playlist) = &kept.cues[1].kind else { panic!("expected playlist cue") };
    let offsets: Vec<_> = playlist.items.iter().map(|item| item.normalize_db).collect();
    assert_eq!(offsets, [Some(2.0), Some(2.0), Some(3.0)], "kept without automatic normalization");

    replace_media_path(&mut group, "missing.wav", "replacement.wav", true);
    let CueKind::Group(group) = group.kind else { panic!("expected group") };
    let CueKind::Sound(sound) = &group.cues[0].kind else { panic!("expected sound cue") };
    assert_eq!(sound.file, "replacement.wav");
    assert_eq!(sound.normalize_db, None);
    let CueKind::Playlist(playlist) = &group.cues[1].kind else { panic!("expected playlist cue") };
    let items: Vec<_> =
        playlist.items.iter().map(|item| (item.file.as_str(), item.normalize_db, item.overrides)).collect();
    let none = jq_show::ItemOverrides::default();
    assert_eq!(
        items,
        [("replacement.wav", None, none), ("replacement.wav", None, quieter), ("other.wav", Some(3.0), none)],
        "the entries keep their overrides"
    );
}

#[test]
fn normalization_sets_measured_offsets() {
    let sound = |file: &str, db: Option<f64>| {
        Cue::new(CueKind::Sound(SoundCue { normalize_db: db, ..SoundCue::new(file) }))
    };
    let (fresh, done, silent, pending) =
        (sound("a.wav", None), sound("a.wav", Some(-2.0)), sound("s.wav", None), sound("p.wav", None));
    let mut playlist = PlaylistCue::new(vec!["a.wav".into(), "b.wav".into()]);
    playlist.items[1].normalize_db = Some(1.0);
    let list = Cue::new(CueKind::Playlist(playlist));
    let group = Cue::new(CueKind::Group(GroupCue { cues: vec![pending], ..GroupCue::default() }));
    let ids = [fresh.id, done.id, silent.id, list.id, group.id];
    let show = Show { cues: vec![fresh, done, silent, list, group], ..Show::default() };
    let offset = |file: &str| match file {
        "a.wav" => Some(Some(-4.0)),
        "b.wav" => Some(Some(3.0)),
        "s.wav" => Some(None),
        _ => None,
    };

    let (changes, waiting) = normalization(&show, &ids, false, offset);
    let changed: Vec<(CueId, &str, f64)> = changes.iter().map(|(id, f, db)| (*id, f.as_str(), *db)).collect();
    assert_eq!(
        changed,
        [(ids[0], "a.wav", -4.0), (ids[1], "a.wav", -4.0), (ids[3], "a.wav", -4.0), (ids[3], "b.wav", 3.0)]
    );
    assert_eq!(waiting, 1, "the group's cue is not measured yet");

    // Automatic: only what has no offset yet.
    let (changes, _) = normalization(&show, &ids, true, offset);
    let changed: Vec<(CueId, &str)> = changes.iter().map(|(id, f, _)| (*id, f.as_str())).collect();
    assert_eq!(changed, [(ids[0], "a.wav"), (ids[3], "a.wav")]);
}

#[test]
fn media_in_use_covers_the_undo_and_redo_history() {
    let sound = |file: &str| Cue::new(CueKind::Sound(SoundCue::new(file)));
    let (kept, deleted) = (sound("bleibt.wav"), sound("geloescht.wav"));
    let id = deleted.id;
    let mut editor = Editor::new(Show { cues: vec![kept, deleted], ..Show::default() });
    editor.mark_saved(editor.show().clone());
    editor.delete(&[id]);
    editor.mark_saved(editor.show().clone());
    // Deleted and saved: only undo can bring it back, so its file stays.
    assert_eq!(media_in(editor.history(), &[]), ["bleibt.wav", "geloescht.wav"]);
    editor.undo();
    editor.change(|s| s.cues.clear());
    editor.undo();
    assert_eq!(
        media_in(editor.history(), &[sound("ablage.wav")]),
        ["ablage.wav", "bleibt.wav", "geloescht.wav"]
    );
}

#[test]
fn automatic_offsets_join_the_history_and_keep_redo() {
    let mut manual = SoundCue::new("b.wav");
    manual.normalize_db = Some(2.0);
    let (auto, manual) = (Cue::new(CueKind::Sound(SoundCue::new("a.wav"))), Cue::new(CueKind::Sound(manual)));
    let (auto_id, manual_id) = (auto.id, manual.id);
    let mut editor = Editor::new(Show { cues: vec![auto, manual], ..Show::default() });
    editor.change(|s| s.name = "eins".into());
    editor.change(|s| s.name = "zwei".into());
    editor.undo();
    let changes = vec![(auto_id, "a.wav".to_string(), -3.0), (manual_id, "b.wav".to_string(), -5.0)];
    editor.amend(|show| set_offsets(show, &changes, true));
    let offset = |show: &Show, id| match &show.cue(id).unwrap().kind {
        CueKind::Sound(s) => s.normalize_db,
        _ => None,
    };
    assert!(editor.can_redo(), "redo is kept");
    assert!(editor.is_dirty());
    assert_eq!(offset(editor.show(), auto_id), Some(-3.0));
    assert_eq!(offset(editor.show(), manual_id), Some(2.0), "a set offset stays");
    editor.undo();
    assert_eq!(offset(editor.show(), auto_id), Some(-3.0), "undo does not take it back");
    editor.redo();
    editor.redo();
    assert_eq!((editor.show().name.as_str(), offset(editor.show(), auto_id)), ("zwei", Some(-3.0)));
}

/// A cue gets its automatic offset also if its file is measured while it is undone, and keeps it when an edit is made
/// from a view that does not show it yet.
#[test]
fn automatic_offsets_survive_undo_and_edits_from_an_older_view() {
    let dir = tempdir("auto-normalize");
    let (writer, _) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    session.editor.change(|show| show.normalize_on_import = true);
    std::fs::write(session.file.media_dir().join("a.wav"), b"x").unwrap();
    let paths = vec![session.file.media_dir().join("a.wav")];
    edit(&mut session, EditOp::AddSounds { paths, index: None, import: Import::default(), group: None })
        .unwrap();
    let measured = || {
        let loudness = Some(Loudness { lufs: Some(-10.0), peak_db: Some(-6.0) });
        MediaFile { loudness, probing: false, ..MediaFile::new(false) }
    };
    let offset = |session: &Session| match &session.editor.show().cues[0].kind {
        CueKind::Sound(s) => s.normalize_db,
        _ => None,
    };
    let seen = session.editor.show().cues[0].clone();
    edit(&mut session, EditOp::Undo).unwrap();
    session.run_auto_normalize();
    session.media.insert("a.wav".into(), measured());
    edit(&mut session, EditOp::Redo).unwrap();
    session.media.insert("a.wav".into(), measured());
    session.run_auto_normalize();
    assert!(offset(&session).is_some(), "measured while undone");

    let louder = Cue { title: "Louder".into(), ..seen };
    edit(&mut session, EditOp::UpdateCue { cue: Box::new(louder) }).unwrap();
    assert_eq!(session.editor.show().cues[0].title, "Louder");
    assert!(offset(&session).is_some(), "the view did not have it yet");
    // Once it is seen, an edit may take it out.
    session.media.insert("a.wav".into(), measured());
    session.run_auto_normalize();
    session.unseen_offsets.clear();
    let mut without = session.editor.show().cues[0].clone();
    let CueKind::Sound(sound) = &mut without.kind else { panic!() };
    sound.normalize_db = None;
    edit(&mut session, EditOp::UpdateCue { cue: Box::new(without) }).unwrap();
    assert_eq!(offset(&session), None);
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn picked_files_are_stored_relative_linked_or_copied() {
    let dir = tempdir("import");
    let (writer, _) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    let media = session.file.media_dir();
    let outside = dir.join("outside");
    std::fs::create_dir_all(&outside).unwrap();
    for path in [
        media.join("inside.wav"),
        media.join("clash.wav"),
        outside.join("clash.wav"),
        outside.join("far.wav"),
    ] {
        std::fs::write(&path, path.to_string_lossy().as_bytes()).unwrap();
    }
    let add = |session: &mut Session, path: PathBuf, import: Import| {
        let mut notices = Vec::new();
        session
            .edit(EditOp::AddSounds { paths: vec![path], index: None, import, group: None }, &mut notices)
            .unwrap();
        notices
    };
    let last_file = |session: &Session| match &session.editor.show().cues.last().unwrap().kind {
        CueKind::Sound(s) => s.file.clone(),
        _ => panic!(),
    };
    let copy = |choice: Option<OnClash>| Import {
        copy_outside: true,
        on_clash: choice.map(|c| (outside.join("clash.wav"), c)).into_iter().collect(),
    };

    assert!(add(&mut session, media.join("inside.wav"), Import::default()).is_empty());
    assert_eq!(last_file(&session), "inside.wav");
    assert_eq!(session.editor.show().cues[0].title, "inside");

    let notices = add(&mut session, outside.join("far.wav"), Import::default());
    assert!(
        matches!(&notices[..], [Notice::OutsideShowFolder { path }] if path.contains("far.wav")),
        "{notices:?}"
    );
    let linked = last_file(&session);
    assert!(Path::new(&linked).is_absolute() && !linked.contains('\\'), "{linked}");

    let count = session.editor.show().cues.len();
    assert!(add(&mut session, outside.join("clash.wav"), copy(Some(OnClash::Skip))).is_empty());
    assert_eq!(session.editor.show().cues.len(), count, "skipped");
    add(&mut session, outside.join("clash.wav"), copy(Some(OnClash::UseExisting)));
    assert_eq!(last_file(&session), "clash.wav");
    assert!(session.copies.is_empty(), "the file there is used");

    let notices = add(&mut session, outside.join("clash.wav"), copy(None));
    let renamed = last_file(&session);
    assert_ne!(renamed, "clash.wav");
    assert!(matches!(&notices[..], [Notice::NameTaken { stored, .. }] if stored == &renamed), "{notices:?}");
    assert!(session.view().cue_info.values().any(|i| i.importing), "plays once copied");
    let deadline = Instant::now() + Duration::from_secs(10);
    while !session.copies.is_empty() && Instant::now() < deadline {
        session.media_tick(&mut Vec::new());
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(
        std::fs::read(media.join(&renamed)).unwrap(),
        std::fs::read(outside.join("clash.wav")).unwrap()
    );
    let gone = EditOp::AddSounds {
        paths: vec![outside.join("gone.wav")],
        index: None,
        import: Import::default(),
        group: None,
    };
    let error = edit(&mut session, gone).unwrap_err();
    assert!(error.to_string().contains("gone.wav"), "{error}");
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}
