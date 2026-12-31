//! A working copy on one of two computers: the other never hears of it, and a takeover locks it.

use jq_show::{CueKind, CueStart, Mark, SoundCue};

use super::*;
use crate::session::{Brought, OpenWorking, WorkingDone, WorkingHost, WorkingId, WorkingRequest};

fn ask<T: Send + 'static>(
    computer: &Computer,
    id: WorkingId,
    request: impl FnOnce(Reply<T>) -> WorkingRequest,
) -> Result<T, Error> {
    computer.backend.ask_blocking(|reply| Request::Working(id, request(reply)), PATIENCE)
}

#[test]
fn the_backup_gets_nothing_of_a_working_copy_until_it_is_done() {
    let (pair, mut cues) = pair("working");
    let (primary, backup) = (&pair.primary, &pair.backup);
    let mut music = Cue::new(CueKind::Sound(SoundCue::placeholder()));
    let own = Some(CueStart::Own(Box::new(primary.cues()[0].copy())));
    let CueKind::Sound(sound) = &mut music.kind else { panic!() };
    sound.marks = vec![Mark::trigger(1.0, own)];
    let id = {
        primary.edit(EditOp::AddPlaceholder { index: None, group: None }).unwrap();
        primary.cues().last().unwrap().id
    };
    cues.push(id);
    primary.edit(EditOp::UpdateCue { cue: Box::new(Cue { id, ..music }) }).unwrap();
    pair.follows(&cues);
    let trigger = primary.cues()[2].triggers().next().unwrap().1.id;
    let same = || backup.until("the show", |told| told.view.as_ref().unwrap().show.cues == primary.cues());
    same();

    let open = |make: Option<EditOp>| {
        let (host, make) = (WorkingHost::Show(id), make.map(Box::new));
        let open = Box::new(OpenWorking { host, trigger, make, brought: Brought::default() });
        primary.backend.ask_blocking(|reply| Request::OpenWorking(open, reply), PATIENCE)
    };
    let title = |event: &WorkingEvent, title: &str| {
        let view = event.shown.as_ref().unwrap();
        let own = view.view.show.cue(view.own).unwrap().clone();
        Box::new(EditOp::UpdateCue { cue: Box::new(Cue { title: title.into(), ..own }) })
    };
    let opened = open(None).unwrap().unwrap();
    let before = (primary.cues(), backup.told.lock().unwrap().view.as_ref().unwrap().show.clone());
    ask(primary, opened.id, |reply| WorkingRequest::Edit(title(&opened, "Lights"), reply)).unwrap();
    // Something told after it has arrived, and nothing of the edit with it.
    primary.act(Action::StartCue(cues[0]));
    backup.until_runs(cues[0], true);
    let now = (primary.cues(), backup.told.lock().unwrap().view.as_ref().unwrap().show.clone());
    assert!(now == before);
    assert!(matches!(ask(primary, opened.id, WorkingRequest::Done), Ok(WorkingDone::Written(_))));
    assert_eq!(primary.cues()[2].own_cues()[0].title, "Lights");
    same();

    // Taken over from, it stays to be looked at, but nothing of it can come into the show.
    let opened = open(None).unwrap().unwrap();
    backup.call(Call::TakeOver { by_control: false }).unwrap();
    primary.until_phase(Phase::Following);
    let refused = Err(AppError::IsBackup.into());
    let edit = title(&opened, "Late");
    assert_eq!(ask(primary, opened.id, |reply| WorkingRequest::Edit(edit, reply)), refused);
    assert_eq!(ask(primary, opened.id, WorkingRequest::Done).map(drop), Err(AppError::IsBackup.into()));
    let make = EditOp::AddWait { index: None, group: None };
    assert_eq!(open(Some(make)).map(drop), Err(AppError::IsBackup.into()));
    let update = |reply| Request::UpdateCue(Box::new(primary.cues()[2].clone()), Default::default(), reply);
    assert_eq!(primary.backend.ask_blocking(update, PATIENCE), refused);
    assert!(open(None).unwrap().is_some());
    primary.backend.send(Request::Working(opened.id, WorkingRequest::Cancel)).unwrap();
    same();
    pair.end();
}
