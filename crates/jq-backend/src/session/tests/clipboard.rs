//! Copying, pasting and swapping cues.

use super::*;

#[test]
fn pasted_copies_get_new_ids_numbers_and_no_triggers() {
    let dir = tempdir("paste");
    let (writer, _) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    let a = add_wait(&mut session);
    add_wait(&mut session);
    edit(&mut session, EditOp::AddGroup { index: None, group: None }).unwrap();
    let group = session.editor.show().cues.last().unwrap().id;
    edit(&mut session, EditOp::AddWait { index: None, group: Some(group) }).unwrap();
    let inner = group_cues(&session, group)[0].id;
    let mut cue = session.editor.show().cue(a).unwrap().clone();
    cue.hotkey = Some(Chord::new("F5", ""));
    cue.midi_trigger = Some(jq_core::midi::MidiTrigger::Note { channel: 0, note: 60 });
    edit(&mut session, EditOp::UpdateCue { cue: Box::new(cue) }).unwrap();

    assert!(!session.view().can_paste);
    assert_eq!(
        edit(&mut session, EditOp::Copy { ids: vec![CueId::new()] }),
        Err(ShowError::CueNotFound.into())
    );
    edit(&mut session, EditOp::Copy { ids: vec![a] }).unwrap();
    assert!(session.view().can_paste);
    edit(&mut session, EditOp::Undo).unwrap();
    assert!(session.editor.show().cue(a).unwrap().hotkey.is_none(), "copying was no undo step");
    edit(&mut session, EditOp::Redo).unwrap();

    edit(&mut session, EditOp::Paste { after: Some(a), linked: false }).unwrap();
    let copy = &session.editor.show().cues[1];
    assert_ne!(copy.id, a);
    assert_eq!((copy.number.as_str(), copy.hotkey.clone(), copy.midi_trigger), ("1.5", None, None));
    assert_eq!(copy.link, None);
    edit(&mut session, EditOp::Paste { after: Some(inner), linked: false }).unwrap();
    assert_eq!(numbers(group_cues(&session, group)), ["3.1", "3.2"], "a number of the group");

    edit(&mut session, EditOp::Paste { after: None, linked: true }).unwrap();
    let linked = session.editor.show().cues.last().unwrap();
    assert!(linked.link.is_some());
    assert_eq!(linked.link, session.editor.show().cue(a).unwrap().link, "the original is linked too");

    // Groups go into groups, three deep at most.
    edit(&mut session, EditOp::Copy { ids: vec![group] }).unwrap();
    edit(&mut session, EditOp::Paste { after: Some(inner), linked: false }).unwrap();
    let in_copy = group_cues(&session, group)
        .iter()
        .find_map(|cue| match &cue.kind {
            CueKind::Group(copy) => copy.cues.first().map(|cue| cue.id),
            _ => None,
        })
        .expect("the copy in the group");
    edit(&mut session, EditOp::Copy { ids: vec![group] }).unwrap();
    assert_eq!(
        edit(&mut session, EditOp::Paste { after: Some(in_copy), linked: false }),
        Err(AppError::NoGroupInGroup.into()),
        "two levels into the second"
    );
    // Scene markers stay out of groups.
    edit(&mut session, EditOp::AddScene { index: None }).unwrap();
    let scene = session.editor.show().cues.last().unwrap().id;
    edit(&mut session, EditOp::Copy { ids: vec![scene] }).unwrap();
    assert_eq!(
        edit(&mut session, EditOp::Paste { after: Some(inner), linked: false }),
        Err(AppError::SceneMainOnly.into())
    );
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_pasted_groups_cues_are_numbered_after_it() {
    let dir = tempdir("paste-group");
    let (writer, _) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    add_wait(&mut session);
    edit(&mut session, EditOp::AddGroup { index: None, group: None }).unwrap();
    let group = session.editor.show().cues[1].id;
    for _ in 0..3 {
        edit(&mut session, EditOp::AddWait { index: None, group: Some(group) }).unwrap();
    }
    let mut bare = group_cues(&session, group)[1].clone();
    bare.number.clear();
    edit(&mut session, EditOp::UpdateCue { cue: Box::new(bare) }).unwrap();
    let numbers = |session: &Session, index: usize| {
        let cue = &session.editor.show().cues[index];
        (cue.number.clone(), group_cues(session, cue.id).iter().map(|c| c.number.clone()).collect::<Vec<_>>())
    };
    let expected = |group: &str, inside: [&str; 3]| (group.to_owned(), inside.map(str::to_owned).to_vec());
    assert_eq!(numbers(&session, 1), expected("2", ["2.1", "", "2.3"]));

    edit(&mut session, EditOp::Copy { ids: vec![group] }).unwrap();
    edit(&mut session, EditOp::Paste { after: None, linked: false }).unwrap();
    edit(&mut session, EditOp::Paste { after: None, linked: false }).unwrap();
    assert_eq!(numbers(&session, 1), expected("2", ["2.1", "", "2.3"]));
    assert_eq!(numbers(&session, 2), expected("3", ["3.1", "", "3.2"]));
    assert_eq!(numbers(&session, 3), expected("4", ["4.1", "", "4.2"]));

    // Moved by cutting: nothing has its numbers, so it keeps them.
    edit(&mut session, EditOp::Cut { ids: vec![group] }).unwrap();
    edit(&mut session, EditOp::Paste { after: None, linked: false }).unwrap();
    assert_eq!(numbers(&session, 3), expected("2", ["2.1", "", "2.3"]));
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn cut_and_paste_replace_swap_cues_in_one_step() {
    let dir = tempdir("replace");
    let (writer, _) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    let (a, b, c) = (add_wait(&mut session), add_wait(&mut session), add_wait(&mut session));
    let title = |session: &mut Session, id: CueId, title: &str| {
        let mut cue = session.editor.show().cue(id).unwrap().clone();
        cue.title = title.into();
        edit(session, EditOp::UpdateCue { cue: Box::new(cue) }).unwrap();
    };
    title(&mut session, a, "A");
    title(&mut session, c, "C");
    let titles = |session: &Session| -> Vec<String> {
        session.editor.show().cues.iter().map(|c| c.title.clone()).collect()
    };

    edit(&mut session, EditOp::Cut { ids: vec![c] }).unwrap();
    assert_eq!(titles(&session), ["A", "Wait"]);
    edit(&mut session, EditOp::PasteReplace { ids: vec![a], swap: true }).unwrap();
    assert_eq!(titles(&session), ["C", "Wait"]);
    assert_eq!(session.editor.show().cues[1].id, b);
    // The replaced cue is on the clipboard now.
    edit(&mut session, EditOp::Paste { after: None, linked: false }).unwrap();
    assert_eq!(titles(&session), ["C", "Wait", "A"]);

    edit(&mut session, EditOp::Undo).unwrap();
    edit(&mut session, EditOp::Undo).unwrap();
    assert_eq!(titles(&session), ["A", "Wait"], "deleting and pasting were one step");
    edit(&mut session, EditOp::PasteReplace { ids: vec![], swap: false }).unwrap();
    assert_eq!(titles(&session), ["A", "Wait"], "nothing to replace");
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}
