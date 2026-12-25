//! The soundboard.

use super::*;

fn board(session: &mut Session, op: BoardOp) -> Result<(), Error> {
    edit(session, EditOp::Board(op))
}

/// Carries out an op that adds cues with them on buttons.
fn fill(session: &mut Session, cell: Cell, op: EditOp) -> Result<(), Error> {
    let page = session.show().soundboard.first().map(|page| page.id);
    board(session, BoardOp::Fill { page, cell, op: Box::new(op) })
}

/// The cells of the first page's buttons and the titles of their cues, row by row.
fn board_titles(session: &Session) -> Vec<(u8, u8, String)> {
    let show = session.show();
    let mut titles: Vec<_> = show.soundboard[0]
        .buttons
        .iter()
        .map(|b| (b.cell.row, b.cell.column, show.cue(b.cue_id().unwrap()).unwrap().title.clone()))
        .collect();
    titles.sort();
    titles
}

#[test]
fn files_dropped_on_the_board_fill_cells_and_are_known_everywhere() {
    let dir = tempdir("board-files");
    let (writer, _) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    let media = session.media_dir();
    std::fs::create_dir_all(&media).unwrap();
    let paths: Vec<PathBuf> = ["a.wav", "b.wav", "c.wav"].iter().map(|name| media.join(name)).collect();
    paths.iter().for_each(|path| std::fs::write(path, b"x").unwrap());
    let sounds = |paths: &[PathBuf]| EditOp::AddSounds {
        paths: paths.to_vec(),
        index: None,
        import: Import::default(),
        group: None,
    };
    fill(&mut session, Cell::new(4, 0), sounds(&paths[..2])).unwrap();
    let show = session.show();
    assert_eq!((show.soundboard.len(), show.cues.len()), (1, 0), "a first page, nothing in the list");
    assert_eq!(board_titles(&session), [(0, 4, "a".into()), (1, 0, "b".into())]);
    let cue = session.show().board_cues().next().unwrap().clone();
    assert_eq!((cue.number.as_str(), cue.second_trigger), ("", SecondTrigger::Restart));
    let used = session.used_media().unwrap().files;
    assert_eq!(used, ["a.wav", "b.wav"], "the clean-up leaves them");
    assert!(session.media.contains_key("a.wav"), "their lengths are read");

    // Relinked like a cue of the list.
    let op =
        EditOp::RelinkFile { old_path: "a.wav".into(), path: paths[2].clone(), import: Import::default() };
    edit(&mut session, op).unwrap();
    assert_eq!(session.show().cue(cue.id).unwrap().media_files(), ["c.wav"]);

    save(&mut session, &writer).unwrap();
    let before = session.show().clone();
    drop(session);
    let mut session = open_session(&dir, &writer);
    assert_eq!(session.show(), &before, "saved and read again");
    edit(&mut session, EditOp::Delete { ids: vec![cue.id] }).unwrap();
    assert_eq!(session.show().buttons().count(), 1);
    assert!(session.used_media().unwrap().files.contains(&"c.wav".to_owned()), "undo brings it back");
    edit(&mut session, EditOp::Undo).unwrap();
    assert_eq!(session.show(), &before);
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn cues_move_between_the_list_and_the_board_by_the_clipboard() {
    let dir = tempdir("board-clipboard");
    let (writer, _) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    let placeholder = || EditOp::AddPlaceholder { index: None, group: None };
    edit(&mut session, placeholder()).unwrap();
    let listed = session.show().cues[0].id;
    edit(&mut session, EditOp::Copy { ids: vec![listed] }).unwrap();
    let paste = || EditOp::Paste { after: None, linked: false };
    fill(&mut session, Cell::new(1, 1), paste()).unwrap();
    let own = session.show().board_cues().next().unwrap().id;
    assert_ne!(own, listed);

    // A copy of the button and what is pasted "after" it go beside it, never into the list.
    edit(&mut session, EditOp::Duplicate { id: own, linked: false }).unwrap();
    edit(&mut session, EditOp::Paste { after: Some(own), linked: false }).unwrap();
    let cells: Vec<Cell> = session.show().buttons().map(|button| button.cell).collect();
    assert_eq!(cells, [Cell::new(1, 1), Cell::new(2, 1), Cell::new(3, 1)]);
    assert_eq!(session.show().cues.len(), 1);

    // In place of a button, as one step.
    edit(&mut session, EditOp::PasteReplace { ids: vec![own], swap: false }).unwrap();
    assert!(session.show().cue(own).is_none());
    assert!(session.show().soundboard[0].at(Cell::new(1, 1)).is_some());
    edit(&mut session, EditOp::Undo).unwrap();
    assert!(session.show().cue(own).is_some());

    // Back into the list it gets a number again.
    edit(&mut session, EditOp::Cut { ids: vec![own] }).unwrap();
    edit(&mut session, paste()).unwrap();
    assert_eq!(numbers(&session.show().cues), ["1", "2"]);
    assert_eq!(session.show().buttons().count(), 2);
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn buttons_swap_and_pages_keep_room_for_them() {
    let dir = tempdir("board-cells");
    let (writer, _) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    let goto = || EditOp::AddGoto { index: None, group: None };
    fill(&mut session, Cell::new(0, 0), goto()).unwrap();
    fill(&mut session, Cell::new(4, 3), goto()).unwrap();
    board(&mut session, BoardOp::AddPage).unwrap();
    let (first, second) = (session.show().soundboard[0].id, session.show().soundboard[1].id);
    let ids: Vec<ButtonId> = session.show().buttons().map(|button| button.id).collect();
    let place = |session: &Session, id: ButtonId| {
        let page = session.show().soundboard.iter().position(|p| p.buttons.iter().any(|b| b.id == id));
        (page.unwrap(), session.show().button(id).unwrap().cell)
    };
    let step = |button, page, cell| BoardOp::MoveButton { button, page, cell };
    board(&mut session, step(ids[0], first, Cell::new(4, 3))).unwrap();
    assert_eq!(place(&session, ids[0]), (0, Cell::new(4, 3)));
    assert_eq!(place(&session, ids[1]), (0, Cell::new(0, 0)));
    board(&mut session, step(ids[0], second, Cell::new(2, 2))).unwrap();
    assert_eq!(place(&session, ids[0]), (1, Cell::new(2, 2)));
    assert!(board(&mut session, step(ids[0], second, Cell::new(5, 0))).is_err(), "outside the grid");

    let small = BoardPage { columns: 1, rows: 1, ..session.show().soundboard[1].clone() };
    board(&mut session, BoardOp::SetPage { page: BoardPage { buttons: vec![], ..small } }).unwrap();
    let page = &session.show().soundboard[1];
    assert_eq!((page.columns, page.rows, page.buttons.len()), (3, 3, 1));

    board(&mut session, BoardOp::DuplicatePage { page: second }).unwrap();
    board(&mut session, BoardOp::MovePage { page: second, to: 0 }).unwrap();
    assert_eq!(session.show().soundboard[0].id, second);
    board(&mut session, BoardOp::DeletePage { page: second }).unwrap();
    assert_eq!(session.show().soundboard.len(), 2);
    edit(&mut session, EditOp::Undo).unwrap();
    assert_eq!(session.show().soundboard[0].buttons.len(), 1, "page and buttons in one step");
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_full_page_grows_and_then_refuses() {
    let dir = tempdir("board-full");
    let (writer, _) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    let placeholder = || EditOp::AddPlaceholder { index: None, group: None };
    for _ in 0..21 {
        fill(&mut session, Cell::new(0, 0), placeholder()).unwrap();
    }
    assert_eq!(session.show().soundboard[0].rows, 5);
    for _ in 21..50 {
        fill(&mut session, Cell::new(0, 0), placeholder()).unwrap();
    }
    let refused = fill(&mut session, Cell::new(0, 0), placeholder());
    assert!(matches!(refused, Err(Error::App(AppError::BoardFull { free: 0, wanted: 1 }))));
    let wait = EditOp::AddWait { index: None, group: None };
    assert!(matches!(fill(&mut session, Cell::new(0, 0), wait), Err(Error::App(AppError::NotOnBoard))));
    // A refused one leaves nothing behind that would send the next cue to the board.
    edit(&mut session, placeholder()).unwrap();
    assert_eq!(session.show().cues.len(), 1);
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_button_starting_a_listed_cue_has_triggers_of_its_own() {
    let dir = tempdir("board-link");
    let (writer, _) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    edit(&mut session, EditOp::AddPlaceholder { index: None, group: None }).unwrap();
    let listed = session.show().cues[0].id;
    let links = BoardOp::AddLinks { page: None, cell: Cell::new(0, 0), cues: vec![listed] };
    board(&mut session, links).unwrap();
    let button = session.show().buttons().next().unwrap().id;
    let key = Chord::new("KeyB", "b");
    let with = |hotkey: &Chord| BoardOp::SetLink {
        button,
        link: ButtonLink { hotkey: Some(hotkey.clone()), ..ButtonLink::new(listed) },
    };
    assert!(board(&mut session, with(&Chord::new("Space", " "))).is_err(), "GO's key");
    board(&mut session, with(&key)).unwrap();
    assert_eq!(session.show().buttons().next().unwrap().hotkey(), Some(&key));
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn listed_cues_are_copied_onto_buttons_with_their_references() {
    let dir = tempdir("board-copies");
    let (writer, _) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    for _ in 0..2 {
        edit(&mut session, EditOp::AddPlaceholder { index: None, group: None }).unwrap();
    }
    edit(&mut session, EditOp::AddGoto { index: None, group: None }).unwrap();
    let ids: Vec<CueId> = session.show().cues.iter().map(|cue| cue.id).collect();
    let (first, stop, goto) = (ids[0], ids[1], ids[2]);
    session.editor.change(|show| {
        show.cues[0].hotkey = Some(Chord::new("KeyB", "b"));
        show.cues[1].kind = CueKind::StartStop(jq_show::StartStopCue::new(
            Targets::Cues(vec![first]),
            jq_show::StartStopAction::Stop,
        ));
        if let CueKind::GoTo(go) = &mut show.cues[2].kind {
            go.target = Some(first);
        }
    });
    let copies = BoardOp::AddCopies { page: None, cell: Cell::new(0, 0), cues: vec![goto, stop, first] };
    board(&mut session, copies).unwrap();
    let show = session.show();
    assert_eq!(show.cues.len(), 3, "the list keeps its cues");
    let own: Vec<&Cue> = show.board_cues().collect();
    assert_eq!(own.len(), 3);
    assert!(own.iter().all(|cue| cue.number.is_empty() && cue.hotkey.is_none()), "no number, no key");
    assert!(own.iter().all(|cue| !ids.contains(&cue.id)));
    let CueKind::StartStop(control) = &own[1].kind else { panic!("in list order: {:?}", own[1].kind) };
    assert_eq!(control.targets, Targets::Cues(vec![own[0].id]), "it acts on the copy");
    let CueKind::GoTo(go) = &own[2].kind else { panic!("{:?}", own[2].kind) };
    assert_eq!(go.target, Some(first), "only the list's cues can be gone to");
    assert_eq!(show.cues[0].hotkey, Some(Chord::new("KeyB", "b")), "the original keeps its key");
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_button_can_do_an_action_instead_of_starting_a_cue() {
    let dir = tempdir("board-action");
    let (writer, _) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    let add = |page, action| BoardOp::AddAction { page, cell: Cell::new(1, 0), action };
    board(&mut session, add(None, jq_show::BoardAction::FadeAll)).unwrap();
    let page = session.show().soundboard[0].id;
    board(&mut session, add(Some(page), jq_show::BoardAction::OpenPage(page))).unwrap();
    let buttons: Vec<_> = session.show().buttons().map(|b| (b.id, b.cell, b.content.clone())).collect();
    assert_eq!(buttons[1].1, Cell::new(2, 0), "the next free cell");

    let (button, ButtonContent::Action(action)) = (buttons[0].0, &buttons[0].2) else { unreachable!() };
    let with = |hotkey, label: &str| BoardOp::SetAction {
        button,
        action: ButtonAction { hotkey: Some(hotkey), label: Some(label.into()), ..action.clone() },
    };
    assert!(board(&mut session, with(Chord::new("Space", " "), "")).is_err(), "GO's key");
    board(&mut session, with(Chord::new("KeyB", "b"), " ")).unwrap();
    session.learning = Some(LearnTarget::Button { button });
    session.handle_midi(&[0x90, 60, 100], &mut Vec::new(), &mut Vec::new());
    let ButtonContent::Action(action) = &session.show().button(button).unwrap().content else {
        unreachable!()
    };
    assert_eq!((action.label.as_deref(), action.action), (None, jq_show::BoardAction::FadeAll));
    assert!(action.hotkey.is_some() && action.midi_trigger.is_some());
    let link = ButtonLink::new(CueId::new());
    assert!(board(&mut session, BoardOp::SetLink { button, link }).is_err(), "it stays an action");
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}
