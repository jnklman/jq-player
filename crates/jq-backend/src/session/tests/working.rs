//! The working copy of a trigger's own cue: nothing of it reaches the show before "Done", and then all in one step.

use std::collections::HashSet;

use jq_show::{CueStart, MidiCue, MidiMessage, OscMessage, TriggerId};

use super::super::bringing::{Answer, Write};
use super::super::working::Finished;
use super::*;

/// What an edit of the working copy must leave alone.
#[derive(PartialEq)]
struct Untouched {
    show: Show,
    history: Vec<Show>,
    revision: u64,
    undo: (bool, bool),
    unsaved: bool,
    autosaved: u64,
    runs: Show,
    files: Vec<PathBuf>,
    used: Vec<String>,
}

fn untouched(session: &Session) -> Untouched {
    let editor = &session.editor;
    let mut files: Vec<PathBuf> =
        std::fs::read_dir(session.file.media_dir()).unwrap().map(|file| file.unwrap().path()).collect();
    files.sort();
    Untouched {
        show: editor.show().clone(),
        history: editor.history().cloned().collect(),
        revision: editor.revision(),
        undo: (editor.can_undo(), editor.can_redo()),
        unsaved: editor.is_dirty(),
        autosaved: session.autosaved,
        runs: session.runner.show().clone(),
        files,
        used: session.used_files().cloned().collect(),
    }
}

fn wav(path: &Path, frames: usize) {
    let mut wav = crate::remote::render::wav_header(frames).to_vec();
    (0..frames).for_each(|i| wav.extend([(i % 50) as i16 * 100; 2].map(i16::to_le_bytes).as_flattened()));
    std::fs::write(path, wav).unwrap();
}

/// A session with a sound cue "Rain" whose trigger at 1 s starts nothing and whose trigger at 2 s has a wait cue of its
/// own, a second cue, and three sounds outside the media folder: one whose name is taken in it.
struct Desk {
    dir: PathBuf,
    writer: Writer,
    session: Session,
    notices: Vec<Notice>,
    music: CueId,
    empty: TriggerId,
    full: TriggerId,
    other: CueId,
    sounds: Vec<PathBuf>,
}

impl Drop for Desk {
    fn drop(&mut self) {
        self.writer.flush_all();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn desk(name: &str) -> Desk {
    desk_on(name, false)
}

/// With `playlist`, "Rain" is one, with its triggers in two items.
fn desk_on(name: &str, playlist: bool) -> Desk {
    let dir = tempdir(&format!("working-{name}"));
    // (No device has that name: what is previewed is not heard.)
    let settings = r#"{"device": "@silent", "preview_channel": 1}"#;
    std::fs::write(dir.join("settings.json"), settings).unwrap();
    let (writer, _) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    let media = session.file.media_dir();
    let outside = dir.join("elsewhere");
    std::fs::create_dir_all(&outside).unwrap();
    let sounds: Vec<PathBuf> =
        ["thunder.wav", "bang.wav", "rain.wav"].iter().map(|name| outside.join(name)).collect();
    sounds.iter().enumerate().for_each(|(i, path)| wav(path, 2000 + 500 * i));
    wav(&media.join("rain.wav"), 9000);
    wav(&media.join("inside.wav"), 1000);
    let wait = Cue { title: "Pause".into(), ..Cue::new(CueKind::Wait(WaitCue { duration: 1.0 })) };
    let own = Some(CueStart::Own(Box::new(wait)));
    let marks = vec![Mark::trigger(1.0, None), Mark::trigger(2.0, own)];
    let kind = if playlist {
        let files = ["rain.wav", "inside.wav"].map(String::from).to_vec();
        let mut list = PlaylistCue { looping: true, ..PlaylistCue::new(files) };
        list.items.iter_mut().zip(marks).for_each(|(item, mark)| item.marks = vec![mark]);
        CueKind::Playlist(list)
    } else {
        CueKind::Sound(SoundCue { marks, ..SoundCue::new("rain.wav") })
    };
    let mut rain = Cue { number: "12".into(), title: "Rain".into(), ..Cue::new(kind) };
    rain.mend_marks();
    let ids: Vec<TriggerId> = rain.triggers().map(|(_, trigger)| trigger.id).collect();
    let other = Cue { number: "13".into(), ..Cue::new(CueKind::Wait(WaitCue { duration: 2.0 })) };
    let (music, other_id) = (rain.id, other.id);
    session.editor.change(|show| show.cues = vec![rain, other]);
    session.show_changed();
    let mut desk = Desk {
        dir,
        writer,
        session,
        notices: Vec::new(),
        music,
        empty: ids[0],
        full: ids[1],
        other: other_id,
        sounds,
    };
    assert_eq!(save(&mut desk.session, &desk.writer), Ok(()));
    desk.session.autosaved = desk.session.editor.revision();
    desk
}

impl Desk {
    fn cue(&self) -> Cue {
        self.session.show().cue(self.music).unwrap().clone()
    }

    fn open(
        &mut self,
        host: WorkingHost,
        trigger: TriggerId,
        make: Option<EditOp>,
        brought: Brought,
    ) -> Result<Option<WorkingId>, Error> {
        let open = OpenWorking { host, trigger, make: make.map(Box::new), brought };
        self.session.open_working(open, &mut self.notices)
    }

    /// A new cue for the empty trigger, in a draft of the music cue or directly in the show.
    fn make(&mut self, draft: bool, op: EditOp) -> Result<Option<WorkingId>, Error> {
        let host =
            if draft { WorkingHost::Draft(Box::new(self.cue())) } else { WorkingHost::Show(self.music) };
        self.open(host, self.empty, Some(op), Brought::default())
    }

    fn edit(&mut self, id: WorkingId, op: EditOp) -> Result<(), Error> {
        self.session.edit_working(id, op, None, &mut self.notices)
    }

    fn view(&mut self) -> WorkingView {
        self.session.working_view().expect("a working copy")
    }

    fn own(&mut self) -> Cue {
        let view = self.view();
        view.view.show.cue(view.own).unwrap().clone()
    }

    /// Writes a cue into the show, waiting for its files.
    fn bring(&mut self, write: Write, brought: Brought) -> Result<(), Error> {
        let copied: Vec<String> =
            brought.picks.0.iter().filter(|p| p.copy.is_some()).map(|p| p.stored.clone()).collect();
        let (reply, _answer) = mpsc::channel();
        let mut done = self.session.bring(write, brought, Answer::Show(reply), &mut self.notices);
        let deadline = Instant::now() + Duration::from_secs(10);
        while done.is_none() {
            assert!(Instant::now() < deadline, "the files are not copied");
            std::thread::sleep(Duration::from_millis(1));
            done = self.session.collect_brought(None, &mut self.notices);
        }
        let done = done.unwrap().1;
        if done.is_ok() {
            assert!(!self.session.used_files().any(|file| copied.contains(file)), "still played from there");
        }
        done
    }

    /// The dialog's "Done", and with a draft the waveform's as well.
    fn done(&mut self, id: WorkingId) -> Result<(), Error> {
        match self.session.finish_working(id)? {
            Finished::Unchanged => Ok(()),
            Finished::Write(write, brought) => self.bring(write, brought),
            Finished::Draft(draft) => {
                let mut cue = self.cue();
                cue.trigger_mut(self.empty).unwrap().starts =
                    Some(CueStart::Own(Box::new(draft.own.clone())));
                self.bring(Write::Cue(Box::new(cue)), draft.brought)
            }
        }
    }

    fn add_sounds(&self, sounds: &[usize], on_clash: Option<OnClash>, group: Option<CueId>) -> EditOp {
        let paths: Vec<PathBuf> = sounds.iter().map(|i| self.sounds[*i].clone()).collect();
        let on_clash =
            on_clash.iter().flat_map(|clash| paths.iter().map(|path| (path.clone(), *clash))).collect();
        EditOp::AddSounds { paths, index: None, import: Import { copy_outside: true, on_clash }, group }
    }

    fn media(&self, name: &str) -> bool {
        self.session.file.media_dir().join(name).exists()
    }
}

fn add_group() -> EditOp {
    EditOp::AddGroup { index: None, group: None }
}

/// A file picked for a cue plays from where it is, and is only copied once the cue comes into the show.
#[test]
fn a_new_cue_comes_with_its_file_in_one_step_or_not_at_all() {
    for draft in [true, false] {
        let mut desk = desk("new");
        let before = untouched(&desk.session);
        let op = desk.add_sounds(&[0], None, None);
        let id = desk.make(draft, op).unwrap().unwrap();
        let own = desk.own();
        assert_eq!((own.title.as_str(), own.second_trigger), ("thunder", SecondTrigger::Restart));
        assert_eq!(own.media_files(), [&desk.sounds[0].to_string_lossy().into_owned()]);
        let view = desk.view();
        assert!(view.is_new && view.view.dirty && !view.view.can_undo && view.at.at == 1.0);

        // Its length is read as the show's are.
        let file = own.media_files()[0].clone();
        let length = |session: &Session| session.media.get(&file).is_some_and(|file| file.duration.is_some());
        tick_until(&mut desk.session, &mut desk.notices, length);
        let view = desk.view().view;
        assert!(view.cue_info[&own.id].file_duration.is_some() && !view.cue_info[&own.id].missing);
        assert!(before == untouched(&desk.session));
        desk.session.cancel_working(id);
        assert!(before == untouched(&desk.session) && desk.session.working_view().is_none());
        assert_eq!(desk.session.working_end(id), Some(WorkingEnd::Closed));
        assert_eq!(desk.edit(id, EditOp::Undo), Err(AppError::WorkingCopyGone.into()));

        let op = desk.add_sounds(&[0], None, None);
        let id = desk.make(draft, op).unwrap().unwrap();
        desk.done(id).unwrap();
        let cue = desk.cue();
        assert_eq!(cue.trigger(desk.empty).unwrap().1.own_cue().unwrap().media_files(), ["thunder.wav"]);
        assert!(desk.media("thunder.wav") && desk.session.editor.is_dirty());
        assert_eq!(desk.session.runner.show(), desk.session.show());
        edit(&mut desk.session, EditOp::Undo).unwrap();
        assert!(*desk.session.show() == before.show && desk.session.editor.can_redo());
    }
}

/// The cue of a playlist's item says which item it is of, in the copy and in what is wrong with it.
#[test]
fn a_playlists_item_can_have_the_trigger() {
    let mut desk = desk_on("playlist", true);
    let id = desk.make(true, desk.add_sounds(&[0], None, None)).unwrap().unwrap();
    assert_eq!(desk.view().at, MarkPlace { item: Some(0), at: 1.0 });
    let Finished::Draft(draft) = desk.session.finish_working(id).unwrap() else { panic!("a draft") };
    assert_eq!(draft.own.media_files().len(), 1);

    let place = MarkPlace { item: Some(1), at: 2.0 };
    let (music, full) = (desk.music, desk.full);
    let id = desk.open(WorkingHost::Show(music), full, None, Brought::default()).unwrap().unwrap();
    assert_eq!(desk.view().at, place);
    let gone = CueKind::Sound(SoundCue::new("gone.wav"));
    let cue = Cue { kind: gone, ..desk.own() };
    desk.edit(id, EditOp::UpdateCue { cue: Box::new(cue) }).unwrap();
    desk.done(id).unwrap();
    let missing = |session: &Session| session.missing_files().contains(&"gone.wav".to_owned());
    tick_until(&mut desk.session, &mut Vec::new(), missing);
    let problem = Box::new(Problem::Cue(CueProblem::FileMissing));
    let own = Problem::OwnCue { place, title: "Pause".into(), problem };
    let empty = Problem::Cue(CueProblem::TriggerEmpty { place: MarkPlace { item: Some(0), at: 1.0 } });
    assert_eq!(desk.session.view().cue_info[&music].problems, [empty, own]);
    // The file goes with the show's, and the other items keep theirs.
    assert!(desk.session.used_files().any(|file| file == "gone.wav"));
    let CueKind::Playlist(list) = desk.cue().kind else { panic!("a playlist") };
    assert_eq!(list.items.iter().map(|item| item.marks.len()).collect::<Vec<_>>(), [1, 1]);
}

#[test]
fn a_taken_name_is_dealt_with_as_was_said_when_it_was_picked() {
    let cases = [
        (None, "rain-2.wav", true),
        (Some(OnClash::Rename), "rain-2.wav", false),
        (Some(OnClash::UseExisting), "rain.wav", false),
    ];
    for (clash, name, told) in cases {
        let mut desk = desk("clash");
        let op = desk.add_sounds(&[2], clash, None);
        let id = desk.make(true, op).unwrap().unwrap();
        assert!(desk.notices.is_empty() && !desk.media("rain-2.wav"));
        desk.done(id).unwrap();
        assert_eq!(desk.cue().trigger(desk.empty).unwrap().1.own_cue().unwrap().media_files(), [name]);
        assert_eq!(desk.media("rain-2.wav"), name == "rain-2.wav");
        assert_eq!(desk.notices.iter().any(|notice| matches!(notice, Notice::NameTaken { .. })), told);
    }
    let mut desk = desk("skip");
    let op = desk.add_sounds(&[2], Some(OnClash::Skip), None);
    assert_eq!(desk.make(true, op), Ok(None), "no cue, no dialog");
    let op = desk.add_sounds(&[0, 1], None, None);
    assert_eq!(desk.make(true, op), Err(AppError::OneOwnCue.into()));
    assert_eq!(desk.make(true, EditOp::AddScene { index: None }), Err(AppError::OnlyOwnCue.into()));
    assert!(desk.session.working_id().is_none());
}

/// If one file cannot be copied, nothing is done, none of the others stays, and the dialog can go on.
#[test]
fn a_copy_that_fails_leaves_nothing_half_done() {
    let mut desk = desk("fails");
    let before = untouched(&desk.session);
    let id = desk.make(false, add_group()).unwrap().unwrap();
    let group = desk.own().id;
    let op = desk.add_sounds(&[0, 1], None, Some(group));
    desk.edit(id, op).unwrap();
    let gone = |error: Result<(), Error>| matches!(error, Err(Error::App(AppError::MediaNotCopied { .. })));

    // Gone before.
    let kept = std::fs::read(&desk.sounds[1]).unwrap();
    std::fs::remove_file(&desk.sounds[1]).unwrap();
    assert!(gone(desk.done(id)));
    assert!(before == untouched(&desk.session));
    // It cannot be read, which is only found out while copying.
    std::fs::create_dir(&desk.sounds[1]).unwrap();
    assert!(gone(desk.done(id)));
    assert!(before == untouched(&desk.session), "the first file is gone again");
    assert!(!desk.view().applying && desk.own().media_files().len() == 2);

    std::fs::remove_dir(&desk.sounds[1]).unwrap();
    std::fs::write(&desk.sounds[1], kept).unwrap();
    desk.done(id).unwrap();
    assert!(desk.media("thunder.wav") && desk.media("bang.wav"));
    edit(&mut desk.session, EditOp::Undo).unwrap();
    assert!(*desk.session.show() == before.show);
}

/// While the files are copied nothing can be edited; show mode, another computer that leads and "Cancel" all stop it.
#[test]
fn what_ends_the_editing_while_files_are_copied_leaves_none() {
    for how in 0..3 {
        let mut desk = desk("stopped");
        let before = untouched(&desk.session);
        let op = desk.add_sounds(&[0, 1], None, None);
        assert!(desk.make(false, op).is_err());
        let op = desk.add_sounds(&[0], None, None);
        let id = desk.make(false, op).unwrap().unwrap();
        let Finished::Write(write, brought) = desk.session.finish_working(id).unwrap() else { panic!() };
        let (reply, answer) = mpsc::channel();
        assert!(desk.session.bring(write, brought, Answer::Show(reply), &mut Vec::new()).is_none());
        assert!(desk.view().applying);
        assert_eq!(desk.session.close_check(Instant::now()).imports, 1);
        let used = desk.session.used_media().unwrap().files;
        assert!(used.contains(&"thunder.wav".to_owned()), "the clean-up leaves it");
        let busy = Err(AppError::WorkingCopyBusy.into());
        assert_eq!(desk.edit(id, EditOp::Undo), busy);
        assert_eq!(desk.session.finish_working(id).map(drop), busy);
        // (The copy is done in its own time.)
        let deadline = Instant::now() + Duration::from_secs(10);
        while desk.session.bringing.as_ref().unwrap().files().any(|copy| copy.progress() < 1.0) {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(1));
        }
        let refused = match how {
            0 => {
                desk.session.cancel_working(id);
                answer.try_recv().unwrap().unwrap_err()
            }
            1 => {
                desk.session.set_show_mode(true, &mut Vec::new()).unwrap();
                let mut done = None;
                while done.is_none() {
                    done = desk.session.collect_brought(None, &mut Vec::new());
                }
                desk.session.set_show_mode(false, &mut Vec::new()).unwrap();
                done.unwrap().1.unwrap_err()
            }
            _ => {
                let refusal = Some(AppError::NoShow.into());
                desk.session.collect_brought(refusal, &mut Vec::new()).unwrap().1.unwrap_err()
            }
        };
        let expected = [AppError::WorkingCopyGone, AppError::ShowModeLocked, AppError::NoShow][how].clone();
        assert_eq!(refused, expected.into());
        // (The thread may be about to remove what it has just copied.)
        while desk.media("thunder.wav") {
            assert!(Instant::now() < deadline, "the file stays");
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(before == untouched(&desk.session), "{how}");
        assert_eq!(desk.session.working_id().is_some(), how != 0, "it can be tried again");
    }
}

/// A preset's device is in the show in the same step, and the one of the show is used if it has got it meanwhile.
#[test]
fn devices_of_a_preset_come_along() {
    let preset = || EditOp::AddPreset {
        library: "ddad2594-fb4e-4094-9c37-e7f283ecf29f".parse().unwrap(),
        preset: "ch-mute".into(),
        params: BTreeMap::from([("ch".to_owned(), ParamValue::Number(5.0))]),
        index: None,
        group: None,
    };
    let device_of = |cue: &Cue| match &cue.kind {
        CueKind::Osc(osc) => osc.device.clone(),
        other => panic!("{other:?}"),
    };
    let taken =
        NetDevice { id: "x32".into(), name: "Desk".into(), host: "10.0.0.9".into(), port: 1, template: None };
    // Nothing meanwhile, the same preset in the show, another device with the id.
    for (meanwhile, device, count) in [(0, "x32", 1), (1, "x32", 1), (2, "x32-2", 2)] {
        for draft in [true, false] {
            let mut desk = desk("devices");
            let id = desk.make(draft, preset()).unwrap().unwrap();
            assert!(desk.session.show().devices.is_empty() && desk.notices.is_empty());
            assert_eq!(desk.view().view.show.devices.len(), 1, "seen in the dialog");
            match meanwhile {
                1 => edit(&mut desk.session, preset()).unwrap(),
                2 => edit(&mut desk.session, EditOp::SetDevices { devices: vec![taken.clone()] }).unwrap(),
                _ => {}
            }
            let before = desk.session.show().clone();
            desk.done(id).unwrap();
            let own = desk.cue().trigger(desk.empty).unwrap().1.own_cue().unwrap().clone();
            assert_eq!(device_of(&own).as_deref(), Some(device), "{meanwhile}");
            assert_eq!(desk.session.show().devices.len(), count);
            let told = desk.notices.iter().filter(|n| matches!(n, Notice::LibraryDeviceAdded { .. })).count();
            assert_eq!(told, usize::from(meanwhile != 1));
            edit(&mut desk.session, EditOp::Undo).unwrap();
            assert!(*desk.session.show() == before);
        }
    }
    // One that the cue no longer needs does not come.
    let mut desk = desk("no-device");
    let id = desk.make(true, preset()).unwrap().unwrap();
    let own = desk.own();
    let update = Cue { kind: CueKind::Wait(WaitCue { duration: 3.0 }), preset: None, ..own };
    desk.edit(id, EditOp::UpdateCue { cue: Box::new(update) }).unwrap();
    desk.done(id).unwrap();
    assert!(desk.session.show().devices.is_empty());
}

/// Two dialogs one after the other on one draft: what the first brought is not lost with the second.
#[test]
fn a_draft_keeps_what_its_cues_bring_along() {
    let mut desk = desk("two");
    let before = desk.session.show().clone();
    let op = desk.add_sounds(&[0], None, None);
    let id = desk.make(true, op).unwrap().unwrap();
    let Ok(Finished::Draft(first)) = desk.session.finish_working(id) else { panic!() };
    let mut draft = desk.cue();
    draft.trigger_mut(desk.empty).unwrap().starts = Some(CueStart::Own(Box::new(first.own)));

    let make = desk.add_sounds(&[1], None, None);
    let host = WorkingHost::Draft(Box::new(draft.clone()));
    let id = desk.open(host, desk.full, Some(make), first.brought).unwrap().unwrap();
    assert_eq!(desk.view().view.show.own_cues().len(), 2, "the draft is seen with the first");
    let Ok(Finished::Draft(second)) = desk.session.finish_working(id) else { panic!() };
    draft.trigger_mut(desk.full).unwrap().starts = Some(CueStart::Own(Box::new(second.own)));
    assert!(*desk.session.show() == before);
    desk.bring(Write::Cue(Box::new(draft)), second.brought).unwrap();
    let files: Vec<String> =
        desk.cue().own_cues().iter().flat_map(|own| own.media_files()).cloned().collect();
    assert_eq!(files, ["thunder.wav", "bang.wav"]);
    edit(&mut desk.session, EditOp::Undo).unwrap();
    assert!(*desk.session.show() == before);
}

/// A file that only a draft uses, whose dialog has closed its working copy, is not found unused before the draft is over.
#[test]
fn the_clean_up_leaves_the_files_of_a_draft() {
    let mut desk = desk("drafted");
    let import = Import { copy_outside: true, on_clash: HashMap::new() };
    let paths = vec![desk.session.file.media_dir().join("inside.wav")];
    let before = desk.session.used_media().unwrap().files;
    assert!(!before.contains(&"inside.wav".to_owned()));
    let add = EditOp::AddSounds { paths, index: None, import, group: None };
    let id = desk.make(true, add).unwrap().unwrap();
    assert!(matches!(desk.session.finish_working(id), Ok(Finished::Draft(_))));
    let id = desk.make(true, add_group()).unwrap().unwrap();
    assert!(matches!(desk.session.finish_working(id), Ok(Finished::Draft(_))));
    let used = |desk: &Desk| desk.session.used_media().unwrap().files;
    assert!(used(&desk).contains(&"inside.wav".to_owned()), "an undo in the dialog brings it back");
    desk.session.draft_over(desk.music);
    assert_eq!(used(&desk), before);
}

/// What changes elsewhere is seen in it, and it is over with its cue or trigger.
#[test]
fn it_follows_the_show() {
    let mut desk = desk("follows");
    let id = desk.open(WorkingHost::Show(desk.music), desk.full, None, Brought::default()).unwrap().unwrap();
    let title =
        |cue: Cue, title: &str| EditOp::UpdateCue { cue: Box::new(Cue { title: title.into(), ..cue }) };
    let own = desk.own();
    desk.edit(id, title(own.clone(), "Mine")).unwrap();

    let busses = vec![Bus::new(Bus::MAIN, "Main"), Bus::new("b", "Foyer")];
    edit(&mut desk.session, EditOp::SetBusses { busses }).unwrap();
    let renamed = title(desk.cue(), "Storm");
    edit(&mut desk.session, renamed).unwrap();
    let view = desk.view().view;
    assert_eq!((view.show.busses.len(), view.show.cue(own.id).unwrap().title.as_str()), (2, "Mine"));
    assert_eq!(view.show.cue(desk.music).unwrap().title, "Storm");
    let to_foyer = Cue {
        kind: CueKind::Sound(SoundCue { busses: vec![BusSend::new("b")], ..SoundCue::new("inside.wav") }),
        ..desk.own()
    };
    desk.edit(id, EditOp::UpdateCue { cue: Box::new(to_foyer) }).unwrap();

    // Only its own cue is written: what the music cue has got meanwhile stays.
    desk.done(id).unwrap();
    let cue = desk.cue();
    assert_eq!((cue.title.as_str(), cue.own_cues()[0].title.as_str()), ("Storm", "Mine"));
    edit(&mut desk.session, EditOp::Undo).unwrap();
    assert_eq!((desk.cue().title.as_str(), desk.cue().own_cues()[0].title.as_str()), ("Storm", "Pause"));

    // An unchanged one makes no step.
    let revision = desk.session.editor.revision();
    let id = desk.open(WorkingHost::Show(desk.music), desk.full, None, Brought::default()).unwrap().unwrap();
    assert!(matches!(desk.session.finish_working(id), Ok(Finished::Unchanged)));
    assert_eq!(desk.session.editor.revision(), revision);

    for of_trigger in [true, false] {
        let id =
            desk.open(WorkingHost::Show(desk.music), desk.full, None, Brought::default()).unwrap().unwrap();
        if of_trigger {
            let mut cue = desk.cue();
            let CueKind::Sound(sound) = &mut cue.kind else { panic!() };
            sound.marks.pop();
            edit(&mut desk.session, EditOp::UpdateCue { cue: Box::new(cue) }).unwrap();
        } else {
            edit(&mut desk.session, EditOp::Delete { ids: vec![desk.music] }).unwrap();
        }
        assert!(desk.session.working_view().is_none());
        assert_eq!(desk.session.working_end(id), Some(WorkingEnd::CueGone));
        assert!(matches!(desk.session.finish_working(id), Err(Error::App(AppError::WorkingCopyGone))));
        edit(&mut desk.session, EditOp::Undo).unwrap();
    }
}

/// In show mode it can be looked at and heard, and what was begun before goes on afterwards.
#[test]
fn show_mode_locks_it() {
    let mut desk = desk("show-mode");
    let id = desk.make(true, add_group()).unwrap().unwrap();
    let locked = || Err(AppError::ShowModeLocked.into());
    desk.session.set_show_mode(true, &mut Vec::new()).unwrap();
    assert!(desk.view().view.settings.show_mode);
    assert_eq!(desk.edit(id, EditOp::Undo), locked());
    assert_eq!(desk.session.finish_working(id).map(drop), locked());
    assert_eq!(desk.make(true, add_group()).map(drop), locked());
    assert_eq!(desk.session.working_id(), Some(id), "still there");
    let other =
        desk.open(WorkingHost::Show(desk.music), desk.full, None, Brought::default()).unwrap().unwrap();
    assert_eq!(desk.own().title, "Pause");
    desk.session.set_show_mode(false, &mut Vec::new()).unwrap();
    let kind = EditOp::SetFlags { flags: vec![(desk.own().id, Some("later".into()))] };
    desk.edit(other, kind).unwrap();
    desk.done(other).unwrap();
}

/// Undo and redo go through the copy's own edits, those of one run at once.
#[test]
fn it_has_a_history_of_its_own() {
    let mut desk = desk("history");
    let id = desk.open(WorkingHost::Show(desk.music), desk.full, None, Brought::default()).unwrap().unwrap();
    let own = desk.own();
    let lasts = |secs: f64| EditOp::UpdateCue {
        cue: Box::new(Cue { kind: CueKind::Wait(WaitCue { duration: secs }), ..own.clone() }),
    };
    for (secs, run) in [(2.0, 1), (3.0, 1), (4.0, 1), (5.0, 2)] {
        desk.session.edit_working(id, lasts(secs), Some(run), &mut Vec::new()).unwrap();
    }
    desk.edit(id, lasts(5.0)).unwrap();
    let mut seen = Vec::new();
    while desk.view().view.can_undo {
        desk.edit(id, EditOp::Undo).unwrap();
        let CueKind::Wait(wait) = desk.own().kind else { panic!() };
        seen.push(wait.duration);
    }
    assert_eq!(seen, [4.0, 1.0], "one that changes nothing is no step");
    assert!(!desk.view().view.dirty);
    desk.edit(id, EditOp::Redo).unwrap();
    assert!(desk.view().view.can_redo && desk.view().view.can_undo);
}

/// Cues copied from the dialog bring their files wherever they are pasted.
#[test]
fn copied_cues_take_their_files_along() {
    let mut desk = desk("clipboard");
    let op = desk.add_sounds(&[2], Some(OnClash::Rename), None);
    let id = desk.make(true, op).unwrap().unwrap();
    let own = desk.own().id;
    let before = untouched(&desk.session);
    desk.edit(id, EditOp::Copy { ids: vec![own] }).unwrap();
    assert!(before == untouched(&desk.session));
    desk.session.cancel_working(id);

    // In another draft it is not copied yet.
    let paste = || EditOp::Paste { after: None, linked: false };
    let id = desk.make(true, paste()).unwrap().unwrap();
    assert_ne!(desk.own().id, own);
    assert!(before == untouched(&desk.session));
    desk.done(id).unwrap();
    assert!(desk.media("rain-2.wav"));
    assert_eq!(desk.cue().trigger(desk.empty).unwrap().1.own_cue().unwrap().media_files(), ["rain-2.wav"]);
    // What is on the clipboard has the same file now.
    edit(&mut desk.session, paste()).unwrap();
    assert_eq!(desk.session.show().cues.last().unwrap().media_files(), ["rain-2.wav"]);
    assert!(desk.session.copies.is_empty() && !desk.media("rain-3.wav"));

    // Straight into the show.
    let op = desk.add_sounds(&[1], None, None);
    let id = desk.make(false, op).unwrap().unwrap();
    let own = desk.own().id;
    desk.edit(id, EditOp::Copy { ids: vec![own] }).unwrap();
    desk.session.cancel_working(id);
    edit(&mut desk.session, paste()).unwrap();
    assert_eq!(desk.session.show().cues.last().unwrap().media_files(), ["bang.wav"]);
    tick_until(&mut desk.session, &mut Vec::new(), |session| session.copies.is_empty());
    assert!(desk.media("bang.wav"));
}

/// Problems of the draft are found as the show's are, and normalizing waits for the measurement as there.
#[test]
fn drafts_are_checked_and_normalized() {
    let mut desk = desk("checks");
    edit(&mut desk.session, EditOp::SetNormalization { target: -20.0, on_import: true }).unwrap();
    let before = untouched(&desk.session);
    let op = desk.add_sounds(&[0], None, None);
    let id = desk.make(true, op).unwrap().unwrap();
    let own = desk.own();
    desk.edit(id, EditOp::SetFlags { flags: vec![(own.id, Some("x".into()))] }).unwrap();
    let file = own.media_files()[0].clone();
    tick_until(&mut desk.session, &mut Vec::new(), |session| {
        session.media.get(&file).is_some_and(|file| !file.probing)
    });
    let loud = Loudness { lufs: Some(-26.0), peak_db: Some(-20.0) };
    let known = desk.session.media.get_mut(&file).unwrap();
    (known.loudness, known.measuring) = (Some(loud), false);
    assert!(desk.session.normalize_working());
    let offset = |cue: Cue| match cue.kind {
        CueKind::Sound(sound) => sound.normalize_db,
        _ => panic!(),
    };
    assert_eq!(offset(desk.own()), Some(6.0));
    desk.edit(id, EditOp::Undo).unwrap();
    assert_eq!(offset(desk.own()), Some(6.0), "no step of its own");
    assert!(before == untouched(&desk.session));

    let gone = Cue { kind: CueKind::Sound(SoundCue::new("gone.wav")), ..desk.own() };
    desk.edit(id, EditOp::UpdateCue { cue: Box::new(gone) }).unwrap();
    tick_until(&mut desk.session, &mut Vec::new(), |session| session.states.contains_key("gone.wav"));
    desk.session.find_issues();
    assert!(desk.view().view.cue_info[&own.id].missing);
    assert!(desk.session.missing_files().is_empty(), "none that the show lacks");
    let Ok(Finished::Draft(draft)) = desk.session.finish_working(id) else { panic!() };
    let missing = Problem::OwnCue {
        place: MarkPlace { item: None, at: 1.0 },
        title: "thunder".into(),
        problem: Box::new(Problem::Cue(CueProblem::FileMissing)),
    };
    assert!(draft.problems.contains(&missing), "{:?}", draft.problems);
}

/// A preview is heard from the copy and is over with it.
#[test]
fn cues_of_the_copy_are_previewed() {
    let mut desk = desk("preview");
    let op = desk.add_sounds(&[0], None, None);
    let id = desk.make(true, op).unwrap().unwrap();
    let own = desk.own().id;
    let previewed =
        |desk: &Desk| desk.session.runner.state(Instant::now()).preview.map(|preview| preview.cue);
    desk.session.preview_working(id, desk.other, None);
    assert_eq!(previewed(&desk), None, "not one of the copy");
    desk.session.preview_working(id, own, None);
    assert_eq!(previewed(&desk), Some(own));
    desk.session.cancel_working(id);
    assert_eq!(previewed(&desk), None);
}

/// Something the dialog may ask for, or should not.
fn any_edit(desk: &mut Desk, dice: &mut fastrand::Rng) -> EditOp {
    let own = desk.own();
    let inside: Vec<Cue> = jq_show::with_inner([&own]).into_iter().cloned().collect();
    let some = |dice: &mut fastrand::Rng| match dice.usize(..12) {
        0 => desk.other,
        1 => desk.music,
        2 => CueId::new(),
        _ => dice.choice(&inside).unwrap().id,
    };
    let (one, two) = (some(dice), some(dice));
    let cue =
        inside.iter().find(|cue| cue.id == one).cloned().unwrap_or_else(|| Cue { id: one, ..own.clone() });
    let groups: Vec<CueId> = inside.iter().filter(|cue| cue.is_group()).map(|cue| cue.id).collect();
    let group = dice.choice(&groups).copied().filter(|_| dice.usize(..8) > 0);
    let index = dice.bool().then(|| dice.usize(..4));
    let picked = desk.sounds[dice.usize(..3)].clone();
    let clash = *dice
        .choice(&[None, Some(OnClash::Rename), Some(OnClash::UseExisting), Some(OnClash::Skip)])
        .unwrap();
    let on_clash = clash.into_iter().map(|clash| (picked.clone(), clash)).collect();
    let import = Import { copy_outside: dice.usize(..5) > 0, on_clash };
    let library: uuid::Uuid = "ddad2594-fb4e-4094-9c37-e7f283ecf29f".parse().unwrap();
    let params = BTreeMap::from([("ch".to_owned(), ParamValue::Number(f64::from(dice.u8(1..=32))))]);
    let kinds = [
        ControlKind::Volume,
        ControlKind::StartStop,
        ControlKind::Pause,
        ControlKind::Effect,
        ControlKind::Stopwatch,
    ];
    let kind = *dice.choice(&kinds).unwrap();
    match dice.usize(..46) {
        0 | 1 => EditOp::AddSounds { paths: vec![picked], index, import, group },
        2 => EditOp::AddPlaylist { paths: vec![picked.clone(), picked], index, import, group },
        3 => EditOp::AddToPlaylist { id: one, paths: vec![picked], index, import },
        4 => EditOp::SetFile { id: one, path: picked, item: None, retitle: dice.bool(), import },
        5 => EditOp::SetFile { id: one, path: picked, item: Some(0), retitle: false, import },
        6 => EditOp::RelinkFile {
            old_path: cue.media_files().first().map_or_else(|| "rain.wav".into(), |file| file.to_string()),
            path: picked,
            import,
        },
        7 => EditOp::AddControl { kind, index, targets: dice.bool().then(|| vec![desk.other, two]), group },
        8 => EditOp::AddPreset { library, preset: "ch-mute".into(), params, index, group },
        9 => EditOp::ResetToPreset { ids: vec![one], fields: None },
        10 => EditOp::SetPresetParams { id: one, params },
        11 => EditOp::DetachPreset { ids: vec![one, two] },
        12 => EditOp::AddOsc { index, group },
        13 => EditOp::AddMidi { index, group },
        14 => EditOp::AddWait { index, group },
        15 => EditOp::AddPlaceholder { index, group },
        16 if dice.bool() => EditOp::AddTimecode { index, group },
        16 => EditOp::AddLive { index, group },
        17 => EditOp::AddGoto { index, group },
        18 | 19 => EditOp::AddGroup { index, group },
        20 => EditOp::SetCueType { ids: vec![one], kind },
        21 => EditOp::SetFlags { flags: vec![(one, Some("flag".into())), (two, None)] },
        22 => EditOp::Nudge { cues: vec![one, two], volume_db: -1.0, pan: 0.1, rate: 0.0 },
        23 => EditOp::Normalize { ids: vec![one] },
        24 => EditOp::Delete { ids: vec![one, two] },
        25 => EditOp::Move { ids: vec![one, two], to: dice.usize(..4) },
        26 => EditOp::MoveInto { ids: vec![one], group, to: 0 },
        27 => EditOp::Duplicate { id: one, linked: dice.bool() },
        28 => EditOp::DuplicateInto { ids: vec![one, two], group, index: 0, linked: dice.bool() },
        29 => EditOp::Copy { ids: vec![one, two] },
        30 => EditOp::Cut { ids: vec![one] },
        31 => EditOp::Paste { after: Some(one), linked: dice.bool() },
        32 => EditOp::PasteReplace { ids: vec![one], swap: dice.bool() },
        33 => EditOp::PasteInto { group, index, linked: dice.bool() },
        34 => EditOp::Group { ids: vec![one, two] },
        35 => EditOp::Ungroup { ids: vec![one] },
        36 | 37 => EditOp::Undo,
        38 => EditOp::Redo,
        // Whole other cues in place of one, with the triggers and ids they bring.
        39 => EditOp::UpdateCue { cue: Box::new(Cue { id: one, ..desk.cue() }) },
        40 => EditOp::UpdateCues {
            cues: vec![Cue { title: format!("{}", dice.u8(..)), hotkey: Some(Chord::new("F5", "")), ..cue }],
        },
        41 => {
            let message = OscMessage { address: "/x".into(), args: vec![] };
            let osc = OscCue { device: Some("x32".into()), messages: vec![message] };
            let midi = MidiCue { messages: vec![MidiMessage::ProgramChange { channel: 0, program: 1 }] };
            let kind = if dice.bool() { CueKind::Osc(osc) } else { CueKind::Midi(midi) };
            EditOp::UpdateCue { cue: Box::new(Cue { kind, ..cue }) }
        }
        42 => EditOp::UpdateCue { cue: Box::new(Cue { kind: CueKind::Scene(SceneCue {}), ..cue }) },
        43 => EditOp::LinkCues { source: one, ids: vec![two] },
        44 => EditOp::Renumber,
        _ => EditOp::RevertToSaved,
    }
}

/// Returns how many edits were done and how many refused.
fn storm(seed: u64) -> (usize, usize) {
    let mut dice = fastrand::Rng::with_seed(seed);
    let mut desk = desk_on("storm", seed % 2 == 1);
    if dice.bool() {
        edit(&mut desk.session, EditOp::SetNormalization { target: -20.0, on_import: true }).unwrap();
    }
    if dice.bool() {
        let (id, linked) = (desk.music, true);
        edit(&mut desk.session, EditOp::Duplicate { id, linked }).unwrap();
    }
    let (mut done, mut refused) = (0, 0);
    for round in 0..6 {
        let draft = dice.bool();
        let make = match dice.usize(..4) {
            0 => desk.add_sounds(&[0], None, None),
            1 => EditOp::AddWait { index: None, group: None },
            _ => add_group(),
        };
        let Some(id) = desk.make(draft, make).unwrap() else { continue };
        let mut before = untouched(&desk.session);
        for step in 0..dice.usize(5..30) {
            let at = format!("{seed}/{round}/{step}");
            let shown = desk.view().view.show;
            let op = any_edit(&mut desk, &mut dice);
            let what = format!("{at} {op:?}");
            let run = dice.bool().then(|| dice.u64(..2));
            match desk.session.edit_working(id, op, run, &mut desk.notices) {
                Ok(()) => done += 1,
                Err(_) => {
                    refused += 1;
                    assert!(desk.view().view.show == shown, "{what}: half done");
                }
            }
            assert!(before == untouched(&desk.session), "{what}: it reached the show");
            let view = desk.view();
            let mut seen = HashSet::new();
            assert!(view.view.show.all().iter().all(|cue| seen.insert(cue.id)), "{what}: an id twice");
            let mut others = view.view.show.clone();
            others.devices.retain(|device| before.show.devices.iter().any(|known| known.id == device.id));
            for show in [&mut others, &mut before.show] {
                show.cue_mut(desk.music).unwrap().trigger_mut(desk.empty).unwrap().starts = None;
                show.cue_mut(desk.music).unwrap().link = None;
            }
            assert!(others == before.show, "{what}: something else is seen changed");
            // As if a copy had come with a measurement.
            desk.session.media_tick(&mut desk.notices);
            if dice.usize(..6) == 0 {
                edit(&mut desk.session, EditOp::AddWait { index: None, group: None }).unwrap();
            }
            before = untouched(&desk.session);
        }
        assert!(!desk.notices.iter().any(|notice| matches!(notice, Notice::LibraryDeviceAdded { .. })));
        // Back to the beginning and forth again.
        let own = desk.own();
        let mut steps = 0;
        while desk.view().view.can_undo {
            desk.edit(id, EditOp::Undo).unwrap();
            steps += 1;
        }
        (0..steps).for_each(|_| desk.edit(id, EditOp::Redo).unwrap());
        assert!(desk.own() == own, "{seed}/{round}: redo");
        assert!(before == untouched(&desk.session));
        if dice.bool() {
            desk.session.cancel_working(id);
            assert!(before == untouched(&desk.session), "{seed}/{round}: cancelled");
        } else {
            desk.done(id).unwrap();
            assert_eq!(desk.session.show(), desk.session.runner.show());
            let mut seen = HashSet::new();
            assert!(desk.session.show().all().iter().all(|cue| seen.insert(cue.id)), "{seed}/{round}: ids");
            let outside = |file: &&String| !jq_show::is_inside(file);
            // (Some were picked to stay where they are.)
            assert!(desk.session.used_files().filter(outside).all(|file| Path::new(file).is_file()));
            let after = desk.session.show().clone();
            edit(&mut desk.session, EditOp::Undo).unwrap();
            assert!(*desk.session.show() == before.show, "{seed}/{round}: more than one step");
            edit(&mut desk.session, EditOp::Redo).unwrap();
            assert!(*desk.session.show() == after);
        }
        desk.notices.clear();
    }
    (done, refused)
}

/// `WORKING_SEEDS=from..to` tries others and more of them.
#[test]
fn no_edit_reaches_the_show_before_done_and_then_all_do_at_once() {
    let seeds = std::env::var("WORKING_SEEDS").ok();
    let seeds = seeds.as_deref().and_then(|seeds| seeds.split_once("..")).unwrap_or(("0", "8"));
    let (mut done, mut refused) = (0, 0);
    for seed in seeds.0.parse().unwrap()..seeds.1.parse().unwrap() {
        let of = storm(seed);
        (done, refused) = (done + of.0, refused + of.1);
    }
    assert!(done > refused / 3 && refused > done / 10, "{done} done, {refused} refused");
}
