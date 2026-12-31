//! Cues that the triggers of a sound cue have of their own: copying, editing and what is found about them.

use std::collections::HashSet;

use jq_show::{CueStart, MarkTrigger};

use super::*;

fn sound(file: &str, title: &str) -> Cue {
    Cue { title: title.into(), ..Cue::new(CueKind::Sound(SoundCue::new(file))) }
}

/// A sound cue "Rain" with number 12 whose triggers at 1 s, 2 s, … have `own`.
fn rain(own: Vec<Cue>) -> Cue {
    let mut cue = Cue { number: "12".into(), ..sound("rain.wav", "Rain") };
    let CueKind::Sound(sound) = &mut cue.kind else { unreachable!() };
    let trigger = |(i, cue): (usize, Cue)| Mark::trigger(i as f64 + 1.0, Some(CueStart::Own(Box::new(cue))));
    sound.marks = own.into_iter().enumerate().map(trigger).collect();
    cue
}

fn show_with(session: &mut Session, cues: Vec<Cue>) {
    session.editor.change(|show| show.cues = cues);
    session.show_changed();
}

/// Changes the own cues of the first cue in `cue`, and sends that as an edit of it.
fn edit_own(session: &mut Session, change: impl Fn(&mut Cue)) -> Result<(), Error> {
    let mut cue = session.editor.show().cues[0].clone();
    cue.change_triggers(&mut |trigger: &mut MarkTrigger| {
        if let Some(own) = trigger.own_cue_mut() {
            change(own);
        }
    });
    edit(session, EditOp::UpdateCue { cue: Box::new(cue) })
}

fn all_ids(session: &Session) -> Vec<CueId> {
    session.editor.show().all().into_iter().map(|cue| cue.id).collect()
}

#[test]
fn copies_and_instances_have_own_cues_with_ids_of_their_own() {
    let dir = tempdir("own-copies");
    let (writer, _) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    let group = CueKind::Group(GroupCue { cues: vec![sound("b.wav", "Bang")], ..GroupCue::default() });
    let music = rain(vec![sound("a.wav", "Thunder"), Cue::new(group)]);
    let (id, own) = (music.id, music.own_cues()[0].id);
    show_with(&mut session, vec![music]);

    edit(&mut session, EditOp::Copy { ids: vec![id] }).unwrap();
    for linked in [false, true] {
        edit(&mut session, EditOp::Paste { after: None, linked }).unwrap();
    }
    edit(&mut session, EditOp::Duplicate { id, linked: true }).unwrap();
    let ids = all_ids(&session);
    assert_eq!(ids.len(), 4 * 4);
    assert_eq!(ids.iter().collect::<HashSet<_>>().len(), ids.len(), "none twice");
    edit_own(&mut session, |own| own.color = Some("#ff0000".into())).unwrap();
    let red = |cue: &Cue| cue.own_cues().iter().all(|own| own.color.is_some());
    let cues = &session.editor.show().cues;
    assert_eq!(cues.iter().filter(|cue| red(cue)).count(), 3, "the instances follow, the copy does not");
    assert_eq!(all_ids(&session), ids);

    // It stays with its trigger, but a copy of it goes anywhere.
    let stays = Err(ShowError::OwnCueStays.into());
    assert_eq!(edit(&mut session, EditOp::Duplicate { id: own, linked: false }), stays);
    edit(&mut session, EditOp::Copy { ids: vec![own] }).unwrap();
    assert_eq!(edit(&mut session, EditOp::Paste { after: Some(own), linked: false }), stays);
    assert_eq!(edit(&mut session, EditOp::PasteReplace { ids: vec![own], swap: true }), stays);
    assert_eq!(all_ids(&session), ids);
    edit(&mut session, EditOp::Paste { after: None, linked: true }).unwrap();
    let last = session.editor.show().cues.last().unwrap();
    assert_eq!((last.title.as_str(), last.link), ("Thunder", None), "an own cue has no link");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn an_own_cue_is_checked_like_any_when_its_cue_is_edited() {
    let dir = tempdir("own-checks");
    let (writer, _) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    let inner = sound("a.wav", "Inner");
    let group = Cue::new(CueKind::Group(GroupCue { cues: vec![inner.clone()], ..GroupCue::default() }));
    let music = rain(vec![Cue::new(CueKind::GoTo(GoToCue::default()))]);
    let own = music.own_cues()[0].id;
    show_with(&mut session, vec![music, group]);

    let to = |target| move |own: &mut Cue| own.kind = CueKind::GoTo(GoToCue { target, start: true });
    assert_eq!(edit_own(&mut session, to(Some(inner.id))), Err(AppError::GotoTopLevel.into()));
    assert_eq!(edit_own(&mut session, to(Some(own))), Err(AppError::GotoTopLevel.into()));
    let next = |own: &mut Cue| own.second_trigger = SecondTrigger::NextItem;
    assert_eq!(edit_own(&mut session, next), Err(AppError::NextItemPlaylistOnly.into()));

    // By itself, as from the cue dialog.
    let cue = session.editor.show().cue(own).unwrap().clone();
    let keyed = Cue { hotkey: Some(Chord::new("F5", "")), ..cue.clone() };
    let update = EditOp::UpdateCue { cue: Box::new(keyed) };
    assert_eq!(edit(&mut session, update), Err(AppError::HotkeyMainOnly.into()));
    assert!(session.midi_learn(Some(LearnTarget::Cue { cue: own })).is_err());
    let titled = Cue { title: "Lights".into(), ..cue };
    edit(&mut session, EditOp::UpdateCue { cue: Box::new(titled) }).unwrap();
    assert_eq!(session.editor.show().cues[0].own_cues()[0].title, "Lights");
    edit(&mut session, EditOp::Undo).unwrap();
    assert_eq!(session.editor.show().cues[0].own_cues()[0].title, "");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn the_files_of_own_cues_count_as_the_shows() {
    let dir = tempdir("own-files");
    let (writer, _) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    let music = rain(vec![sound("gone.wav", "Thunder")]);
    let (id, own) = (music.id, music.own_cues()[0].id);
    std::fs::write(session.file.media_dir().join("rain.wav"), b"x").unwrap();
    let new = session.file.media_dir().join("new.wav");
    std::fs::write(&new, b"x").unwrap();
    show_with(&mut session, vec![music]);
    let missing = |session: &Session| session.missing_files().contains(&"gone.wav".to_owned());
    tick_until(&mut session, &mut Vec::new(), missing);

    // Told where the music cue is shown, as its own cues are nowhere else.
    let view = session.view();
    assert!(view.cue_info[&own].missing && !view.cue_info[&id].missing);
    let of_own = |problem| Problem::OwnCue {
        place: MarkPlace { item: None, at: 1.0 },
        title: "Thunder".into(),
        problem: Box::new(problem),
    };
    assert!(view.cue_info[&id].problems.contains(&of_own(Problem::Cue(CueProblem::FileMissing))));

    // Kept for a cue that was cut, too.
    edit(&mut session, EditOp::Copy { ids: vec![id] }).unwrap();
    assert_eq!(media_in(std::iter::empty(), &session.clipboard), ["gone.wav", "rain.wav"]);

    session.editor.change(|show| show.normalize_on_import = true);
    edit(&mut session, EditOp::Duplicate { id, linked: true }).unwrap();
    let relink = EditOp::RelinkFile { old_path: "gone.wav".into(), path: new, import: Import::default() };
    edit(&mut session, relink).unwrap();
    let loudness = Some(Loudness { lufs: Some(-10.0), peak_db: Some(-6.0) });
    let measured = MediaFile { loudness, probing: false, ..MediaFile::new(false) };
    session.media.insert("new.wav".into(), measured);
    session.run_auto_normalize();
    for cue in &session.editor.show().cues {
        let CueKind::Sound(sound) = &cue.own_cues()[0].kind else { panic!("no sound") };
        assert_eq!(sound.file, "new.wav");
        assert!(sound.normalize_db.is_some(), "both instances");
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn what_is_wrong_with_an_own_cue_is_told_at_its_trigger() {
    let dir = tempdir("own-problems");
    let (writer, _) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    let gone = GoToCue { target: Some(CueId::new()), start: true };
    let mut thunder = sound("a.wav", "Thunder");
    let CueKind::Sound(sound) = &mut thunder.kind else { unreachable!() };
    sound.busses = vec![BusSend::new("foyer")];
    let mut group = GroupCue { cues: vec![Cue::new(CueKind::GoTo(gone))], ..GroupCue::default() };
    group.cues[0].title = "Back".into();
    let music = rain(vec![Cue::new(CueKind::Group(group)), thunder]);
    let id = music.id;
    session.editor.change(|show| show.busses.push(Bus::new("foyer", "Foyer")));
    show_with(&mut session, vec![music]);
    let at = |time, title: &str, problem| Problem::OwnCue {
        place: MarkPlace { item: None, at: time },
        title: title.into(),
        problem: Box::new(Problem::Cue(problem)),
    };
    let found = &session.view().cue_info[&id].problems;
    assert!(found.contains(&at(1.0, "Back", CueProblem::TargetDeleted)), "{found:?}");

    // A bus it plays on cannot go, and it is named by its cue.
    let busses = session.editor.show().busses[..1].to_vec();
    let Err(Error::App(AppError::BusInUse { cue, .. })) = edit(&mut session, EditOp::SetBusses { busses })
    else {
        panic!("the bus is in use")
    };
    let of = CueName { number: "12".into(), title: "Rain".into(), trigger_of: None };
    assert_eq!(cue, CueName { title: "Thunder".into(), trigger_of: Some(Box::new(of)), ..number("") });
    std::fs::remove_dir_all(&dir).unwrap();
}
