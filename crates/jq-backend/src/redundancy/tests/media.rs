//! The media files of the show on the backup.

use std::collections::BTreeMap;

use super::*;
use crate::session::Import;

/// `seconds` of 16-bit stereo, all samples `level`: silent ones and others have the same size.
pub(super) fn wav(seconds: f64, level: u8) -> Vec<u8> {
    let frames = (seconds * 48000.0) as usize;
    let mut wav = remote::render::wav_header(frames).to_vec();
    wav.resize(wav.len() + frames * 4, level);
    wav
}

pub(super) fn sound(file: &str) -> Cue {
    Cue::new(CueKind::Sound(jq_show::SoundCue::new(file.to_owned())))
}

/// All files in `dir` by their paths in it, hidden ones too.
fn files(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut found = BTreeMap::new();
    let mut left = vec![dir.to_owned()];
    while let Some(folder) = left.pop() {
        for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
            let path = entry.path();
            match path.is_dir() {
                true => left.push(path),
                false => {
                    let name = path.strip_prefix(dir).unwrap().to_string_lossy().replace('\\', "/");
                    found.insert(name, std::fs::read(path).unwrap());
                }
            }
        }
    }
    found
}

/// The show "Hamlet" in `dir` with these files, one cue for each.
pub(super) fn write_show(dir: &Path, media: &[(&str, Vec<u8>)]) -> PathBuf {
    let folder = dir.join("Hamlet");
    std::fs::create_dir_all(folder.join("media")).unwrap();
    for (name, bytes) in media {
        let path = jq_show::paths::resolve(&folder.join("media"), name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }
    let cues = media.iter().map(|(name, _)| sound(name)).collect();
    let path = folder.join("Hamlet.jqshow");
    ShowFile::new(path.clone(), Show { name: "Hamlet".into(), cues, ..Show::default() }).save().unwrap();
    path
}

/// Two that are paired, the primary with [`write_show`]'s show, and nowhere on the backup's way to find its folder.
pub(super) fn with_media(name: &str, media: &[(&str, Vec<u8>)]) -> Pair {
    let (pair, _) = pair(&format!("media-{name}"));
    let path = write_show(&pair.dir.join("primary/show"), media);
    pair.primary.backend.ask_blocking(|reply| Request::Open(path, reply), PATIENCE).unwrap();
    pair.primary.edits();
    pair.backup
        .until("the show", |told| told.view.as_ref().is_some_and(|view| view.show.cues.len() == media.len()));
    pair.backup.until_phase(Phase::Following);
    pair
}

fn there(pair: &Pair) -> PathBuf {
    pair.dir.join("primary/show/Hamlet/media")
}

fn question(state: &RedundancyState) -> Option<&FolderQuestion> {
    state.media.as_ref()?.question.as_ref()
}

impl Computer {
    /// Has all copied into a new folder, which is returned once it is known.
    pub(super) fn copy_all(&self) -> PathBuf {
        self.until_state("a folder is asked for", |state| question(state).is_some());
        std::fs::create_dir_all(self.dir.join("shows")).unwrap();
        self.call(Call::CopyAll(self.dir.join("shows"))).unwrap();
        self.until_state("a folder", |state| {
            state.media.as_ref().is_some_and(|media| media.folder.is_some())
        });
        self.state().media.as_ref().unwrap().folder.clone().unwrap()
    }

    #[track_caller]
    pub(super) fn until_ready(&self) {
        self.until_state("ready", |state| state.lacks == [NotReady::NoAudio]);
    }

    #[track_caller]
    fn until_file(&self, path: &Path, bytes: &[u8]) {
        self.until(&path.display().to_string(), |_| std::fs::read(path).is_ok_and(|read| read == bytes));
    }

    /// The folder tried is compared.
    #[track_caller]
    fn tried(&self, folder: &Path) -> Trial {
        self.call(Call::TryFolder(folder.into())).unwrap();
        let of = |state: &RedundancyState| question(state).and_then(|question| question.trial.clone());
        self.until_state("tried", |state| {
            of(state).is_some_and(|trial| {
                trial.folder == folder
                    && trial.done
                    && (trial.compared == trial.files || trial.error.is_some())
            })
        });
        of(&self.state()).unwrap()
    }
}

#[test]
fn nothing_is_copied_before_the_user_has_said_where() {
    let media = [("a.wav", wav(0.5, 0)), ("Act 1/Größe.wav", wav(0.2, 1)), ("same.wav", wav(0.5, 0))];
    let pair = with_media("asks", &media);
    let (primary, backup) = (&pair.primary, &pair.backup);
    backup.until_state("a folder is asked for", |state| question(state).is_some());
    let state = backup.state();
    let asked = question(&state).unwrap();
    let size: usize = media.iter().map(|(_, bytes)| bytes.len()).sum();
    assert_eq!((asked.show.as_str(), asked.files, asked.bytes), ("Hamlet", 3, size as u64));
    // Both are on one computer here: its folder is there, is suggested, and is used without being touched.
    backup.until_state("suggested", |state| {
        question(state).unwrap().trial.as_ref().is_some_and(|trial| trial.suggested && trial.here == 3)
    });
    backup.until_state("only the folder", |state| state.lacks == [NotReady::Folder, NotReady::NoAudio]);
    primary.until_state("told so", |state| {
        state.peer.as_ref().unwrap().lacks == Some(vec![NotReady::Folder, NotReady::NoAudio])
    });
    let trial = backup.tried(backup.dir.as_path());
    assert_eq!((trial.here, trial.missing), (0, 3));
    assert_eq!(trial.bytes, (media[0].1.len() + media[1].1.len()) as u64, "what two hold is copied once");
    assert!(backup.tried(&pair.dir.join("nowhere")).error.is_some());

    let folder = backup.copy_all();
    assert_eq!(folder, backup.dir.join("shows/Hamlet/media"));
    backup.until_ready();
    assert_eq!(files(&folder), files(&there(&pair)));
    assert_eq!(files(&there(&pair)).len(), 3);
    let state = backup.state();
    let media = state.media.as_ref().unwrap();
    assert_eq!((&media.question, media.left, media.bytes), (&None, 0, 0));
    assert!(
        !backup.has_notice(|notice| matches!(notice, Notice::FileMissing { .. } | Notice::FileBack { .. }))
    );
    assert!(backup.told.lock().unwrap().view.as_ref().unwrap().media_dir == folder);
    pair.end();
}

#[test]
fn a_folder_the_user_has_copied_is_compared_and_mended() {
    let (long, short) = (wav(0.5, 0), wav(0.3, 0));
    let media = [
        ("same.wav", long.clone()),
        ("corrupt.wav", wav(0.5, 1)),
        ("shorter.wav", wav(0.4, 2)),
        ("Act 1/moved.wav", wav(0.6, 3)),
        ("gone.wav", wav(0.7, 4)),
    ];
    let pair = with_media("mended", &media);
    let backup = &pair.backup;
    // The show's folder as it was copied some time ago, without its file.
    let folder = backup.dir.join("Hamlet of last year");
    let put = |name: &str, bytes: &[u8]| {
        let path = folder.join("media").join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    };
    put("same.wav", &long);
    put("corrupt.wav", &wav(0.5, 9));
    put("shorter.wav", &short);
    put("old/name.wav", &media[3].1);
    put("extra.wav", b"mine");
    backup.until_state("a folder is asked for", |state| question(state).is_some());
    let trial = backup.tried(&folder);
    assert_eq!(trial.media, Some(folder.join("media")));
    assert_eq!((trial.here, trial.missing, trial.different, trial.elsewhere), (1, 2, 2, 1));
    let copied: usize = [1, 2, 4].map(|i: usize| media[i].1.len()).iter().sum();
    assert_eq!(trial.bytes, copied as u64);

    backup.call(Call::AcceptFolder).unwrap();
    backup.until_ready();
    let mut expected: BTreeMap<String, Vec<u8>> =
        media.iter().map(|(name, bytes)| ((*name).to_owned(), bytes.clone())).collect();
    expected.insert("old/name.wav".into(), media[3].1.clone());
    expected.insert("extra.wav".into(), b"mine".to_vec());
    expected.insert("jq-player-replaced/corrupt.wav".into(), wav(0.5, 9));
    expected.insert("jq-player-replaced/shorter.wav".into(), short);
    assert_eq!(files(&folder.join("media")), expected);

    // Damaged later, with the same size: it is noticed, and the right one comes again.
    std::thread::sleep(Duration::from_millis(50));
    std::fs::write(folder.join("media/gone.wav"), wav(0.7, 8)).unwrap();
    backup.until_file(&folder.join("media/gone.wav"), &media[4].1);
    backup.until_ready();
    assert_eq!(files(&folder.join("media/jq-player-replaced")).len(), 3);
    pair.end();
}

#[test]
fn media_added_by_edits_come_without_asking_and_before_the_show() {
    let pair = with_media("edits", &[("a.wav", wav(0.2, 0))]);
    let (primary, backup) = (&pair.primary, &pair.backup);
    let folder = backup.copy_all();
    backup.until_ready();
    let source = pair.dir.join("new.wav");
    std::fs::write(&source, wav(1.0, 5)).unwrap();
    let add = |name: &str| {
        let source = source.with_file_name(name);
        let import = Import { copy_outside: true, ..Import::default() };
        primary.edit(EditOp::AddSounds { paths: vec![source], index: None, import, group: None }).unwrap();
    };
    add("new.wav");
    backup.until("the new cue", |told| {
        let has = told.view.as_ref().unwrap().show.cues.len() == 2;
        assert!(!has || folder.join("new.wav").is_file(), "the show came first");
        has
    });
    backup.until_ready();
    assert_eq!(std::fs::read(folder.join("new.wav")).unwrap(), wav(1.0, 5));

    // What was replaced on the primary is replaced here.
    std::fs::write(there(&pair).join("new.wav"), wav(1.0, 6)).unwrap();
    backup.until_file(&folder.join("new.wav"), &wav(1.0, 6));
    backup.until_file(&folder.join("jq-player-replaced/new.wav"), &wav(1.0, 5));

    // A GO does not wait for a file.
    let wait = primary.add_wait();
    backup.until("the wait", |told| told.view.as_ref().unwrap().show.cues.len() == 3);
    pair.lan.network.set_delay(Duration::from_millis(1), Duration::from_millis(1));
    std::fs::write(source.with_file_name("large.wav"), wav(300.0, 7)).unwrap();
    primary.act(Action::StartCue(wait));
    backup.until_runs(wait, true);
    add("large.wav");
    primary.until("the large one", |told| told.view.as_ref().unwrap().show.cues.len() == 4);
    primary.until("copied", |told| told.state.imports.is_empty());
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(backup.cues().len(), 3, "its file is not there");
    primary.act(Action::StopAll);
    backup.until_runs(wait, false);
    assert_eq!(backup.cues().len(), 4);
    backup.until_ready();
    pair.end();
}

#[test]
fn copying_goes_on_after_a_cut_in_the_middle_of_a_file_and_a_restart() {
    let large = wav(120.0, 1);
    let pair = with_media("cut", &[("large.wav", large.clone())]);
    let (primary, backup) = (&pair.primary, &pair.backup);
    // Slowly, as a cue runs.
    let wait = primary.add_wait();
    primary.act(Action::StartCue(wait));
    backup.until_runs(wait, true);
    let folder = backup.copy_all();
    let come = |least: usize| {
        let come = |bytes: &Vec<u8>| bytes.len() >= least && bytes.len() < large.len();
        files(&folder).iter().any(|(name, bytes)| name.starts_with(".jq-") && come(bytes))
    };
    backup.until("a part", |_| come(1_000_000));
    primary.until_state("sees how much is left", |state| {
        let lacks = state.peer.as_ref().unwrap().lacks.clone().unwrap();
        lacks.iter().any(|lack| matches!(lack, NotReady::MediaCopying { files: 1, .. }))
    });
    pair.lan.network.cut();
    backup.until_phase(Phase::OnItsOwn);
    pair.lan.network.rejoin();
    backup.until_phase(Phase::Following);
    backup.until("more", |_| come(4_000_000));

    // The backup is started anew.
    let Pair { primary, backup, lan, dir } = pair;
    let place = backup.crash();
    let backup = start(&lan, "backup", &place);
    backup.until("still more", |_| {
        assert!(come(4_000_000) || folder.join("large.wav").exists(), "it began anew");
        come(6_000_000) || folder.join("large.wav").exists()
    });
    primary.act(Action::StopAll);
    backup.until_ready();
    assert_eq!(files(&folder), BTreeMap::from([("large.wav".to_owned(), large)]));
    Pair { primary, backup, lan, dir }.end();
}

#[test]
fn a_file_changed_on_the_primary_while_it_is_copied_comes_as_it_is_then() {
    let pair = with_media("changed", &[("a.wav", wav(60.0, 1))]);
    let (primary, backup) = (&pair.primary, &pair.backup);
    let wait = primary.add_wait();
    primary.act(Action::StartCue(wait));
    backup.until_runs(wait, true);
    let folder = backup.copy_all();
    backup.until("a part", |_| files(&folder).values().any(|bytes| bytes.len() > 1_000_000));
    std::fs::write(there(&pair).join("a.wav"), wav(50.0, 2)).unwrap();
    primary.act(Action::StopAll);
    backup.until_file(&folder.join("a.wav"), &wav(50.0, 2));
    backup.until_ready();
    assert_eq!(files(&folder).len(), 1, "nothing is left of the other: {:?}", files(&folder).keys());
    pair.end();
}

#[test]
fn files_from_anywhere_go_nowhere_else_on_the_backup() {
    let (pair, _) = pair("media-hostile");
    let (primary, backup) = (&pair.primary, &pair.backup);
    let path = write_show(&pair.dir.join("primary/show"), &[("a.wav", wav(0.1, 0))]);
    let absolute = pair.dir.join("primary/sounds/abs.wav");
    std::fs::create_dir_all(absolute.parent().unwrap()).unwrap();
    std::fs::write(&absolute, wav(0.1, 1)).unwrap();
    std::fs::write(pair.dir.join("primary/up.wav"), wav(0.1, 2)).unwrap();
    let absolute = absolute.to_string_lossy().into_owned();
    let mut file = ShowFile::load(&path).unwrap();
    // (From its media folder that is the one above.)
    let up = "../../../up.wav";
    file.show.cues.extend([sound(&absolute), sound(up), sound("C:\\..\\gone.wav")]);
    file.save().unwrap();
    primary.backend.ask_blocking(|reply| Request::Open(path, reply), PATIENCE).unwrap();
    backup.until("the show", |told| told.view.as_ref().is_some_and(|view| view.show.cues.len() == 4));
    let folder = backup.copy_all();
    // The one that the primary lacks as well is no reason not to be ready, unless it is next.
    backup.until_ready();
    let cues: Vec<CueId> = primary.cues().iter().map(|cue| cue.id).collect();
    primary.act(Action::SetPlayhead(cues[3]));
    backup.until_state("the next is missing", |state| {
        state.lacks == [NotReady::NextMissing, NotReady::NoAudio]
    });
    primary.act(Action::SetPlayhead(cues[0]));
    backup.until_ready();
    let came = files(&folder);
    assert_eq!(came.len(), 3, "{:?}", came.keys());
    assert_eq!(came["a.wav"], wav(0.1, 0));
    let view = backup.told.lock().unwrap().view.clone().unwrap();
    for (stored, level) in [(absolute.as_str(), 1), (up, 2)] {
        assert_eq!(view.show.cues.iter().filter(|cue| cue.media_files() == [stored]).count(), 1);
        let here = PathBuf::from(view.media_file(stored));
        assert_eq!(here.parent().unwrap(), folder.join("jq-player-outside"));
        assert_eq!(std::fs::read(here).unwrap(), wav(0.1, level));
    }

    // Saved as a show of its own it has them all.
    backup.call(Call::TakeOver { by_control: false }).unwrap();
    primary.until_phase(Phase::StoodDown);
    backup.edits();
    let options = jq_core::SaveAsOptions::default();
    crate::save_as::save_as(&backup.backend, &backup.dir, "Mine", options).unwrap();
    let saved = ShowFile::load(&backup.dir.join("Mine/Mine.jqshow")).unwrap();
    for (cue, level) in saved.show.cues.iter().zip([0, 1, 2]) {
        let file = saved.media_dir().join(cue.media_files()[0]);
        assert_eq!(std::fs::read(&file).unwrap(), wav(0.1, level), "{}", file.display());
    }
    pair.end();
}

#[test]
fn the_folder_known_is_used_again_and_asked_for_if_it_is_gone() {
    let pair = with_media("known", &[("a.wav", wav(0.1, 0))]);
    let backup = &pair.backup;
    let folder = backup.copy_all();
    backup.until_ready();
    // Another show, and back.
    let first = there(&pair).with_file_name("Hamlet.jqshow");
    pair.primary.new_show("Lear");
    backup.until("Lear", |told| told.view.as_ref().is_some_and(|view| view.name == "Lear"));
    backup.until_state("nothing is asked", |state| {
        state.media.as_ref().is_some_and(|media| media.question.is_none()) && state.phase == Phase::Following
    });
    let away = folder.with_file_name("away");
    std::fs::rename(&folder, &away).unwrap();
    pair.primary.backend.ask_blocking(|reply| Request::Open(first, reply), PATIENCE).unwrap();
    backup.until_state("it is gone", |state| {
        question(state).is_some_and(|question| question.gone.as_ref() == Some(&folder))
    });
    assert!(backup.state().lacks.contains(&NotReady::Folder));
    assert!(!folder.exists());
    std::fs::rename(&away, &folder).unwrap();
    backup.until_ready();
    pair.end();
}

/// The one that had the show was started anew and has nothing open: it still knows where the files of its own show are.
#[test]
fn a_restarted_primary_is_not_asked_for_the_folder_of_its_own_show() {
    let pair = with_media("restarted", &[("a.wav", wav(0.1, 0))]);
    let own = there(&pair);
    let Pair { primary, backup, lan, dir } = pair;
    backup.copy_all();
    backup.until_ready();
    let folder = primary.crash();
    backup.until_phase(Phase::OnItsOwn);
    backup.call(Call::TakeOver { by_control: false }).unwrap();
    backup.edits();
    backup.add_wait();
    let primary = start(&lan, "primary", &folder);
    primary.until_phase(Phase::StoodDown);
    primary.call(Call::Join).unwrap();
    primary.until("the show", |told| told.view.as_ref().is_some_and(|view| view.show.cues.len() == 2));
    primary.until_ready();
    assert_eq!(primary.state().media.as_ref().unwrap().folder, Some(own));
    Pair { primary, backup, lan, dir }.end();
}

/// The one that had the show goes on in its own file, and its file before is kept.
#[test]
fn a_show_that_was_this_computers_own_is_so_again_once_it_leads() {
    let pair = with_media("own", &[("a.wav", wav(0.1, 0))]);
    let (primary, backup) = (&pair.primary, &pair.backup);
    let folder = backup.copy_all();
    backup.until_ready();
    let original = there(&pair).with_file_name("Hamlet.jqshow");
    let before = std::fs::read(&original).unwrap();

    backup.call(Call::TakeOver { by_control: false }).unwrap();
    primary.until_phase(Phase::StoodDown);
    primary.call(Call::Join).unwrap();
    primary.until_phase(Phase::Following);
    primary.until_ready();
    backup.edits();
    let wait = backup.add_wait();
    std::fs::write(folder.join("b.wav"), wav(0.2, 3)).unwrap();
    backup
        .edit(EditOp::AddSounds {
            paths: vec![folder.join("b.wav")],
            index: None,
            import: Import::default(),
            group: None,
        })
        .unwrap();
    let is_copy = |of: &Computer| {
        of.told.lock().unwrap().view.as_ref().unwrap().path.starts_with(of.dir.join("copies"))
    };
    primary.until("the edits", |told| told.view.as_ref().unwrap().show.cues.len() == 3);
    primary.until_file(&there(&pair).join("b.wav"), &wav(0.2, 3));
    primary.until_ready();
    assert!(is_copy(primary) && is_copy(backup));
    assert_eq!(std::fs::read(&original).unwrap(), before);
    // What is unsaved here is so on the computer that leads, which asks about it.
    let is_dirty = |of: &Computer| {
        let (reply, check) = std::sync::mpsc::channel();
        of.backend.send(Request::CloseCheck(reply)).unwrap();
        check.recv_timeout(PATIENCE).unwrap().unwrap().dirty
    };
    assert_eq!((is_dirty(primary), is_dirty(backup)), (false, true));
    // The copy has it all, whatever happens.
    primary.writer.flush_all();
    let copy = primary.told.lock().unwrap().view.as_ref().unwrap().path.clone();
    assert_eq!(ShowFile::load(&copy).unwrap().show.cues.len(), 3);

    primary.call(Call::TakeOver { by_control: false }).unwrap();
    backup.until_phase(Phase::StoodDown);
    primary.until("its own file again", |told| {
        told.view
            .as_ref()
            .is_some_and(|view| view.path == original && view.dirty && view.show.cues.len() == 3)
    });
    assert_eq!(std::fs::read(&original).unwrap(), before, "not saved yet");
    assert!(is_dirty(primary));
    primary.edits();
    primary.backend.ask_blocking(Request::Save, PATIENCE).unwrap();
    let saved = ShowFile::load(&original).unwrap();
    assert!(saved.show.cues.iter().any(|cue| cue.id == wait));
    let kept: Vec<_> = files(original.parent().unwrap())
        .into_iter()
        .filter(|(name, _)| name.starts_with("Hamlet.version-"))
        .collect();
    assert_eq!(kept.len(), 1, "{kept:?}");
    assert_eq!(kept[0].1, before);
    assert_eq!(primary.settings().last_show, Some(original));
    pair.end();
}

#[test]
fn a_backup_started_alone_has_the_primarys_settings() {
    let (pair, cues) = pair("media-settings");
    pair.primary.set(|settings| settings.fade_all = 7.5);
    let shared = |told: &Told| told.view.as_ref().is_some_and(|view| view.settings.fade_all == 7.5);
    pair.backup.until("the primary's time", shared);
    let Pair { primary, backup, lan, dir } = pair;
    primary.machine.crash();
    let place = backup.crash();
    let backup = start(&lan, "backup", &place);
    backup.until_cues(&cues);
    backup.until("still the primary's time", shared);
    backup.call(Call::TakeOver { by_control: false }).unwrap();
    backup.until_phase(Phase::Leading);
    backup.until("still", shared);
    backup.writer.flush_all();
    let own = LocalSettings::load_general(&backup.dir.join("settings.json")).unwrap();
    assert_ne!(own.fade_all, 7.5);
    Pair { primary, backup, lan, dir }.end();
}

/// A computer that had the show already: its file of it is found with the folder.
#[test]
fn a_show_folder_that_was_copied_is_this_computers_own() {
    let (pair, _) = pair("media-found");
    let (primary, backup) = (&pair.primary, &pair.backup);
    let path = write_show(&pair.dir.join("primary/show"), &[("a.wav", wav(0.1, 0))]);
    // Both have this one at the same place, as they are one computer.
    let absolute = pair.dir.join("both.wav");
    std::fs::write(&absolute, wav(0.1, 1)).unwrap();
    let mut file = ShowFile::load(&path).unwrap();
    file.show.cues.push(sound(&absolute.to_string_lossy()));
    file.save().unwrap();
    let copied = write_show(&backup.dir.join("usb"), &[("a.wav", wav(0.1, 0))]);
    std::fs::copy(&path, &copied).unwrap();
    std::fs::write(copied.with_file_name("Hamlet.version-3.jqshow"), std::fs::read(&path).unwrap()).unwrap();

    primary.backend.ask_blocking(|reply| Request::Open(path, reply), PATIENCE).unwrap();
    primary.edits();
    backup.until_state("a folder is asked for", |state| question(state).is_some());
    let trial = backup.tried(&copied.with_file_name("media"));
    assert_eq!(trial.original, Some(copied.clone()));
    backup.call(Call::AcceptFolder).unwrap();
    backup.until_ready();
    let folder = copied.with_file_name("media");
    assert_eq!(files(&folder).len(), 1, "the other one is taken from where it is");
    let wait = primary.add_wait();
    backup.until("the edit", |told| told.view.as_ref().unwrap().show.cues.len() == 3);

    // It is found there without the primary, too, and after the role is given up.
    let Pair { primary, backup, lan, dir } = pair;
    primary.machine.crash();
    let place = backup.crash();
    let backup = start(&lan, "backup", &place);
    backup.until("the copy", |told| {
        told.view.as_ref().is_some_and(|view| view.show.cues.len() == 3 && view.path != copied)
    });
    backup.until_state("no file is missing", |state| {
        state.lacks == [NotReady::NotConnected, NotReady::NoAudio]
    });
    backup.become_role(RedundancyRole::Standalone);
    backup.until("its own", |told| told.view.as_ref().is_some_and(|view| view.path == copied && view.dirty));
    assert!(backup.state().media.is_none());
    backup.edits();
    backup.backend.ask_blocking(Request::Save, PATIENCE).unwrap();
    assert_eq!(ShowFile::load(&copied).unwrap().show.cues[2].id, wait);
    let view = backup.told.lock().unwrap().view.clone().unwrap();
    assert_eq!(view.media_file(&absolute.to_string_lossy()), absolute.to_string_lossy());
    assert_eq!(view.media_dir, folder);
    Pair { primary, backup, lan, dir }.end();
}
