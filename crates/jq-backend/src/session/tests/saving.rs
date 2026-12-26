//! Saving, saving as, the autosave and shows of older formats.

use super::*;

#[test]
fn an_unreadable_autosave_is_backed_up_before_it_is_overwritten() {
    let dir = tempdir("autosave-unreadable");
    let (writer, _notices) = Writer::spawn();
    drop(open_session(&dir, &writer));
    std::thread::sleep(Duration::from_millis(20));
    std::fs::write(dir.join("Show.jqshow.autosave"), "{ damaged").unwrap();
    let mut notices = Vec::new();
    let mut session = open_session_with(&dir, &writer, Libraries::bundled(), &mut notices);
    let backup = dir.join("Show.jqshow.autosave.bak");
    let shown = backup.display().to_string();
    assert!(
        notices
            .iter()
            .any(|n| matches!(n, Notice::AutosaveUnreadable { backup: Some(b), .. } if *b == shown)),
        "{notices:?}"
    );
    edit_and_autosave(&mut session, "Changed");
    writer.flush_all();
    assert!(session.file.load_autosave().unwrap().is_some(), "overwritten");
    assert_eq!(std::fs::read_to_string(backup).unwrap(), "{ damaged");
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_show_saved_as_has_its_own_id_and_machine_settings() {
    let dir = tempdir("save-as-id");
    let (writer, _notices) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    let old = session.file.show.id;
    session.settings.set_pair("main", 3);
    session.settings.osc_hosts.insert("desk".into(), "10.0.0.5:8000".into());
    session.save_settings();
    session.rename("Changed").unwrap();
    let prepared = Prepared {
        path: dir.join("Copy.jqshow"),
        media_root: "media".into(),
        created: None,
        copied: None,
        warnings: Vec::new(),
    };
    save_as(&mut session, &writer, prepared).unwrap();
    let new = session.editor.show().id;
    assert_ne!(new, old);
    assert_eq!(session.runner.show().id, new, "still the same show for a reopened device");
    assert_eq!(ShowFile::load(&dir.join("Copy.jqshow")).unwrap().show.id, new);
    assert_eq!(ShowFile::load(&dir.join("Show.jqshow")).unwrap().show.id, old);
    writer.flush_all();
    let of = |id: uuid::Uuid| LocalSettings::load(&dir.join("settings.json"), &id.to_string()).unwrap();
    assert_eq!((of(new).output_routing, of(new).osc_hosts), (of(old).output_routing, of(old).osc_hosts));
    assert_eq!(of(new).pair_of("main"), Some(3));

    // From now on each has its own.
    session.settings.set_pair("main", 5);
    session.save_settings();
    writer.flush_all();
    assert_eq!((of(new).pair_of("main"), of(old).pair_of("main")), (Some(5), Some(3)));
    // An undo does not bring the old show's id back.
    edit(&mut session, EditOp::Undo).unwrap();
    assert_eq!(session.editor.show().id, new);
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}

/// Saving directly in a folder the operator chose: if it is refused, only
/// what was made for the new show goes, never the folder.
#[test]
fn a_refused_save_as_leaves_the_chosen_folder_alone() {
    let dir = tempdir("save-as-refused");
    let (writer, _notices) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    let target = dir.join("Other");
    std::fs::create_dir_all(target.join("media")).unwrap();
    std::fs::write(target.join("notes.txt"), b"x").unwrap();
    let prepared = || Prepared {
        path: target.join("Copy.jqshow"),
        media_root: "media".into(),
        created: Some(target.join("media")),
        copied: Some(Vec::new()),
        warnings: Vec::new(),
    };
    session.settings.show_mode = true;
    assert!(save_as(&mut session, &writer, prepared()).is_err());
    assert!(!target.join("media").exists());
    assert!(target.join("notes.txt").is_file());

    session.settings.show_mode = false;
    std::fs::create_dir(target.join("media")).unwrap();
    save_as(&mut session, &writer, prepared()).unwrap();
    assert_eq!(session.file.path, target.join("Copy.jqshow"));
    assert_eq!(ShowFile::load(&session.file.path).unwrap().show.name, "Copy");
    assert!(target.join("notes.txt").is_file());
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn an_explicit_save_comes_after_a_queued_autosave() {
    let dir = tempdir("save-order");
    let (writer, notices) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    let autosave = session.file.autosave_path();
    let release = writer.hold();
    edit_and_autosave(&mut session, "Neu");
    assert!(!autosave.exists(), "queued, not written yet");
    // Queued behind the autosave, which it removes.
    let (reply, answer) = mpsc::channel();
    session.save(false, reply);
    drop(release);
    saved(&mut session, &writer, &answer).unwrap();
    assert!(!autosave.exists(), "the older autosave did not land after the save");
    assert_eq!(ShowFile::load(&session.file.path).unwrap().show.name, "Neu");
    assert!(!session.close_check(Instant::now()).dirty);

    // Leaving without saving removes an autosave still queued as well.
    edit_and_autosave(&mut session, "Verworfen");
    let (reply, gone) = mpsc::channel();
    session.discard_autosave(Some(reply));
    gone.recv().unwrap().unwrap();
    assert!(!autosave.exists());

    // Reopening reads back what is still queued: the autosave is offered.
    let release = writer.hold();
    edit_and_autosave(&mut session, "Absturz");
    drop(session);
    drop(release);
    let reopened = open_session(&dir, &writer);
    assert_eq!(reopened.recovery.as_ref().map(|(show, _)| show.name.as_str()), Some("Absturz"));
    assert!(notices.try_iter().next().is_none());
    drop(reopened);
    std::fs::remove_dir_all(dir).unwrap();
}

/// Refused, the show stays unsaved and its autosave due; asked to, the save goes over the other one.
#[test]
fn a_show_file_changed_elsewhere_is_saved_over_only_when_asked_to() {
    let dir = tempdir("save-elsewhere");
    let (writer, _notices) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    save(&mut session, &writer).unwrap();
    let path = session.file.path.clone();
    let mut theirs = ShowFile::load(&path).unwrap();
    theirs.show.name = "Theirs".into();
    theirs.save().unwrap();
    session.rename("Ours").unwrap();
    let refused = save(&mut session, &writer);
    assert!(matches!(refused, Err(Error::Show(ShowError::FileChangedElsewhere { .. }))), "{refused:?}");
    assert!(session.editor.is_dirty());
    assert_eq!(ShowFile::load(&path).unwrap().show.name, "Theirs");
    let (reply, answer) = mpsc::channel();
    session.save(true, reply);
    saved(&mut session, &writer, &answer).unwrap();
    assert!(!session.editor.is_dirty());
    assert_eq!(ShowFile::load(&path).unwrap().show.name, "Ours");
    session.rename("Again").unwrap();
    save(&mut session, &writer).unwrap();
}

/// The show goes on in the copy; the changed file stays, and offers no autosave of changes that are in the copy.
#[test]
fn a_show_file_changed_elsewhere_can_be_left_for_a_copy() {
    let dir = tempdir("save-copy");
    let (writer, _notices) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    save(&mut session, &writer).unwrap();
    let path = session.file.path.clone();
    let mut theirs = ShowFile::load(&path).unwrap();
    theirs.show.name = "Theirs".into();
    theirs.save().unwrap();
    let autosave = session.file.autosave_path();
    edit_and_autosave(&mut session, "Ours");
    let media = session.file.media_dir();
    let copy = path.with_file_name("Copy.jqshow");
    let (reply, answer) = mpsc::channel();
    session.save_copy(copy.clone(), reply);
    assert!(session.is_moving());
    saved(&mut session, &writer, &answer).unwrap();
    writer.flush(Duration::from_secs(5));
    assert!(!session.is_moving() && !session.editor.is_dirty() && !autosave.exists());
    assert_eq!((&session.file.path, session.file.media_dir()), (&copy, media));
    assert_eq!(session.settings.last_show.as_ref(), Some(&copy));
    session.rename("Later").unwrap();
    save(&mut session, &writer).unwrap();
    let name = |path| ShowFile::load(path).unwrap().show.name;
    assert_eq!((name(&path), name(&copy)), ("Theirs".to_owned(), "Later".to_owned()));
}

#[test]
fn edits_while_a_save_is_under_way_stay_unsaved() {
    let dir = tempdir("save-edit");
    let (writer, notices) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    let autosave = session.file.autosave_path();
    let release = writer.hold();
    session.rename("Saved").unwrap();
    let (reply, answer) = mpsc::channel();
    session.save(false, reply);
    assert!(session.collect_saves(&mut Vec::new()).is_empty() && answer.try_recv().is_err());
    assert!(session.editor.is_dirty(), "not saved before it is on disk");
    // Edited, and autosaved behind the save.
    edit_and_autosave(&mut session, "Newer");
    drop(release);
    saved(&mut session, &writer, &answer).unwrap();
    assert!(session.editor.is_dirty());
    assert_eq!(ShowFile::load(&session.file.path).unwrap().show.name, "Saved");
    let kept = std::fs::read_to_string(&autosave).unwrap();
    assert!(kept.contains("Newer"), "the save did not take the newer autosave with it: {kept}");
    // Back to what was written: nothing is unsaved.
    edit(&mut session, EditOp::Undo).unwrap();
    assert!(!session.editor.is_dirty());

    // Two saves in a row end in their order.
    let release = writer.hold();
    let ((first, one), (second, two)) = (mpsc::channel(), mpsc::channel());
    session.rename("First").unwrap();
    session.save(false, first);
    session.rename("Second").unwrap();
    session.save(false, second);
    drop(release);
    saved(&mut session, &writer, &one).unwrap();
    two.try_recv().unwrap().unwrap();
    assert_eq!(ShowFile::load(&session.file.path).unwrap().show.name, "Second");
    assert!(!session.editor.is_dirty() && !autosave.exists() && !session.is_saving());
    assert!(notices.try_iter().next().is_none());
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}

/// A show as 0.10 wrote it, and where the copy of it goes that is kept next to `Show.jqshow`.
const OLD_SHOW: &str = include_str!("../../../../jq-show/src/migrate/fixtures/format-1.jqshow");
const OLD_COPY: &str = "Show.format-1.jqshow.bak";

/// The show files in `dir`: names and contents, without the media folder and the settings.
fn show_files(dir: &Path) -> BTreeMap<String, String> {
    let files = std::fs::read_dir(dir).unwrap().map(|entry| entry.unwrap().path());
    files
        .filter(|path| path.is_file() && !path.ends_with("settings.json"))
        .map(|path| {
            let name = path.file_name().unwrap().to_str().unwrap().to_owned();
            (name, std::fs::read_to_string(path).unwrap())
        })
        .collect()
}

/// Opens [`OLD_SHOW`], converted, which is told and changes nothing on disk.
fn open_old_show(dir: &Path, writer: &Writer) -> Session {
    let mut notices = Vec::new();
    let session = open_session_with(dir, writer, Libraries::bundled(), &mut notices);
    assert!(notices.contains(&Notice::ShowConverted), "{notices:?}");
    assert_eq!(show_files(dir)["Show.jqshow"], OLD_SHOW);
    assert!(session.view().dirty && session.close_check(Instant::now()).dirty, "counts as unsaved");
    session
}

#[test]
fn a_converted_show_is_unsaved_until_a_save_that_keeps_the_original() {
    let dir = tempdir("converted");
    let (writer, notices) = Writer::spawn();
    std::fs::write(dir.join("Show.jqshow"), OLD_SHOW).unwrap();
    let mut session = open_old_show(&dir, &writer);
    let now = Instant::now();
    session.autosave_tick(now);
    session.autosave_tick(now + AUTOSAVE_DELAY * 2);
    writer.flush_all();
    assert_eq!(show_files(&dir).len(), 1, "not edited, no autosave");

    // Whatever is undone, it is not what the file holds.
    session.rename("Edited").unwrap();
    edit(&mut session, EditOp::Undo).unwrap();
    assert!(session.editor.is_dirty() && !session.editor.is_edited());
    let revision = session.editor.revision();
    edit(&mut session, EditOp::RevertToSaved).unwrap();
    assert_eq!(session.editor.revision(), revision, "nothing to revert: no step");
    session.rename("Edited").unwrap();
    edit(&mut session, EditOp::RevertToSaved).unwrap();
    assert_eq!(session.editor.show().name, "Old show");
    assert!(session.editor.is_dirty());

    // Two saves in a row keep it once.
    let release = writer.hold();
    let ((first, one), (second, two)) = (mpsc::channel(), mpsc::channel());
    session.save(false, first);
    session.rename("Saved").unwrap();
    session.save(false, second);
    drop(release);
    saved(&mut session, &writer, &one).unwrap();
    two.try_recv().unwrap().unwrap();
    assert!(!session.editor.is_dirty() && session.file.converted.is_none());
    let files = show_files(&dir);
    assert_eq!(files.keys().collect::<Vec<_>>(), [OLD_COPY, "Show.jqshow"]);
    assert_eq!(files[OLD_COPY], OLD_SHOW);
    session.rename("Again").unwrap();
    save(&mut session, &writer).unwrap();
    assert_eq!(show_files(&dir).len(), 2);
    assert!(notices.try_iter().next().is_none());
    drop(session);

    let mut told = Vec::new();
    let session = open_session_with(&dir, &writer, Libraries::bundled(), &mut told);
    assert!(!told.contains(&Notice::ShowConverted) && !session.editor.is_dirty());
    assert_eq!(session.editor.show().name, "Again");
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_converted_show_is_not_saved_without_a_copy_of_the_original() {
    let dir = tempdir("converted-refused");
    let (writer, _notices) = Writer::spawn();
    std::fs::write(dir.join("Show.jqshow"), OLD_SHOW).unwrap();
    let mut session = open_old_show(&dir, &writer);
    // As long as names can be; that of the copy is too long.
    let path = dir.join(format!("{}.jqshow", "x".repeat(245)));
    std::fs::rename(dir.join("Show.jqshow"), &path).unwrap();
    session.file.path.clone_from(&path);
    let refused = save(&mut session, &writer);
    assert!(matches!(refused, Err(Error::Show(ShowError::OriginalNotKept { .. }))), "{refused:?}");
    assert!(session.editor.is_dirty() && session.file.converted.is_some());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), OLD_SHOW);
    assert_eq!(show_files(&dir).len(), 1);
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_converted_show_saved_as_another_leaves_the_original_alone() {
    let dir = tempdir("converted-save-as");
    let (writer, _notices) = Writer::spawn();
    std::fs::write(dir.join("Show.jqshow"), OLD_SHOW).unwrap();
    let mut session = open_old_show(&dir, &writer);
    let prepared = Prepared {
        path: dir.join("Copy.jqshow"),
        media_root: "media".into(),
        created: None,
        copied: None,
        warnings: Vec::new(),
    };
    save_as(&mut session, &writer, prepared).unwrap();
    assert!(!session.editor.is_dirty());
    save(&mut session, &writer).unwrap();
    let files = show_files(&dir);
    assert_eq!(files.keys().collect::<Vec<_>>(), ["Copy.jqshow", "Show.jqshow"]);
    assert_eq!(files["Show.jqshow"], OLD_SHOW);
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_converted_show_is_recovered_from_an_autosave_of_either_format() {
    let dir = tempdir("converted-recover");
    let (writer, _notices) = Writer::spawn();
    std::fs::write(dir.join("Show.jqshow"), OLD_SHOW).unwrap();
    // File times can be coarse; make the autosaves clearly newer.
    std::thread::sleep(Duration::from_millis(20));
    let autosave = dir.join("Show.jqshow.autosave");
    std::fs::write(&autosave, OLD_SHOW.replace("Old show", "Crashed in 0.10")).unwrap();
    let mut session = open_old_show(&dir, &writer);
    session.recover(true, &mut Vec::new());
    assert_eq!(session.editor.show().name, "Crashed in 0.10");
    edit_and_autosave(&mut session, "Crashed again");
    drop(session);

    let mut session = open_old_show(&dir, &writer);
    assert!(std::fs::read_to_string(&autosave).unwrap().contains("\"version\": 7"));
    session.recover(true, &mut Vec::new());
    assert_eq!(session.editor.show().name, "Crashed again");
    edit(&mut session, EditOp::Undo).unwrap();
    assert!(session.editor.is_dirty(), "as opened, but not in the file");
    edit(&mut session, EditOp::Redo).unwrap();
    save(&mut session, &writer).unwrap();
    let files = show_files(&dir);
    assert_eq!(files.keys().collect::<Vec<_>>(), [OLD_COPY, "Show.jqshow"]);
    assert_eq!(files[OLD_COPY], OLD_SHOW);
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_failed_save_is_told_and_autosaved() {
    let dir = tempdir("save-failed");
    let (writer, _notices) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    let (path, autosave) = (session.file.path.clone(), session.file.autosave_path());
    std::fs::remove_file(&path).unwrap();
    std::fs::create_dir(&path).unwrap();
    session.rename("Unsaved").unwrap();
    assert!(matches!(save(&mut session, &writer), Err(Error::Show(ShowError::FileIo { .. }))));
    assert!(session.editor.is_dirty());
    let now = Instant::now();
    session.autosave_tick(now);
    session.autosave_tick(now + AUTOSAVE_DELAY * 2);
    writer.flush_all();
    assert!(std::fs::read_to_string(&autosave).unwrap().contains("Unsaved"));

    // Told also if the show is left meanwhile.
    let release = writer.hold();
    let (reply, answer) = mpsc::channel();
    session.save(false, reply);
    drop(session);
    drop(release);
    assert!(answer.recv().unwrap().is_err());
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}

/// A cue started while the new show is written goes on in the old one: the media folder cannot change under it.
#[test]
fn a_go_during_save_as_is_not_held_up_and_the_old_show_stays() {
    let dir = tempdir("save-as-go");
    let (writer, _notices) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    let wait = add_wait(&mut session);
    add_wait(&mut session);
    let target = dir.join("Copy");
    let prepared = || {
        std::fs::create_dir_all(&target).unwrap();
        Prepared {
            path: target.join("Copy.jqshow"),
            media_root: "media".into(),
            created: Some(target.clone()),
            copied: None,
            warnings: Vec::new(),
        }
    };
    let release = writer.hold();
    let (reply, answer) = mpsc::channel();
    session.save_as(prepared(), SaveAsOptions::default(), reply);
    assert!(session.is_moving());
    session.runner.handle(jq_core::Action::SetPlayhead(wait), Instant::now());
    session.runner.handle(jq_core::Action::Go, Instant::now());
    drop(release);
    let result = saved(&mut session, &writer, &answer);
    assert!(matches!(result, Err(Error::App(AppError::SaveAsBusyCue))), "{result:?}");
    writer.flush_all();
    assert_eq!(session.file.path, dir.join("Show.jqshow"));
    assert!(!target.exists() && session.editor.is_dirty() && !session.is_saving());

    // Edits made meanwhile are unsaved in the new show.
    session.runner.handle(jq_core::Action::Panic, Instant::now());
    session.runner.tick(Instant::now() + Duration::from_secs(60));
    let release = writer.hold();
    let (reply, answer) = mpsc::channel();
    session.save_as(prepared(), SaveAsOptions::default(), reply);
    add_wait(&mut session);
    drop(release);
    saved(&mut session, &writer, &answer).unwrap();
    assert_eq!(session.file.path, target.join("Copy.jqshow"));
    assert_eq!(ShowFile::load(&session.file.path).unwrap().show.cues.len(), 2);
    assert!(session.editor.is_dirty());
    edit(&mut session, EditOp::Undo).unwrap();
    assert!(!session.editor.is_dirty());
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_restored_autosave_brings_its_media_folder() {
    let dir = tempdir("recover-media");
    let (writer, _notices) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    let sounds = dir.join("sounds");
    std::fs::create_dir(&sounds).unwrap();
    std::fs::write(sounds.join("a.wav"), b"x").unwrap();
    session.set_media_dir(sounds.clone()).unwrap();
    let import = Import { copy_outside: false, ..Import::default() };
    let add = EditOp::AddSounds { paths: vec![sounds.join("a.wav")], index: None, import, group: None };
    edit(&mut session, add).unwrap();
    // File times can be coarse; make the autosave clearly newer.
    std::thread::sleep(Duration::from_millis(20));
    edit_and_autosave(&mut session, "Absturz");
    drop(session);

    let mut session = open_session(&dir, &writer);
    session.recover(true, &mut Vec::new());
    assert_eq!(session.media_dir(), sounds);
    assert!(session.issues.is_empty(), "its file is there: {:?}", session.issues);
    let cue = session.editor.show().cues[0].id;
    assert_eq!(session.runner.preview_sound(cue).unwrap().path, sounds.join("a.wav"), "playback too");
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}

/// What is on disk still needs its files if saving the show without them
/// failed.
#[test]
fn a_failed_save_keeps_the_saved_shows_files_in_use() {
    let dir = tempdir("failed-save");
    let (writer, _notices) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    let cue = Cue::new(CueKind::Sound(SoundCue::new("a.wav")));
    let id = cue.id;
    session.editor.change(|show| show.cues.push(cue));
    save(&mut session, &writer).unwrap();
    edit(&mut session, EditOp::Delete { ids: vec![id] }).unwrap();
    let path = session.file.path.clone();
    std::fs::remove_file(&path).unwrap();
    std::fs::create_dir(&path).unwrap();
    assert!(save(&mut session, &writer).is_err());
    assert_eq!(session.file.show.cues.len(), 1, "as last saved");
    assert!(session.editor.is_dirty());
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}
