//! The working copy as the program has it: by requests, and shown in events of its own.

use jq_show::{CueKind, CueStart, Mark, TriggerId};

use super::*;
use crate::session::{Import, WorkingDraft, WorkingHost, WorkingView};

impl Running {
    /// A show with a sound that is not heard and an empty trigger in it.
    fn with_trigger(&self) -> (Cue, TriggerId) {
        let mut cue = self.with_sound(|_| 1);
        let CueKind::Sound(sound) = &mut cue.kind else { panic!() };
        sound.marks = vec![Mark::trigger(0.1, None)];
        self.edit(EditOp::UpdateCue { cue: Box::new(cue) }).unwrap();
        let cue = self.shows.try_iter().last().unwrap().view.unwrap().show.cues[0].clone();
        let trigger = cue.triggers().next().unwrap().1.id;
        (cue, trigger)
    }

    fn edit(&self, op: EditOp) -> Result<u64, Error> {
        self.backend.ask_blocking(|reply| Request::Edit(Box::new(op), reply), PATIENCE)
    }

    fn open_working(
        &self,
        host: WorkingHost,
        trigger: TriggerId,
        make: EditOp,
    ) -> Result<Option<WorkingEvent>, Error> {
        let open = OpenWorking { host, trigger, make: Some(Box::new(make)), brought: Brought::default() };
        self.backend.ask_blocking(|reply| Request::OpenWorking(Box::new(open), reply), PATIENCE)
    }

    fn working<T: Send + 'static>(
        &self,
        id: WorkingId,
        request: impl FnOnce(Reply<T>) -> WorkingRequest,
    ) -> Result<T, Error> {
        self.backend.ask_blocking(|reply| Request::Working(id, request(reply)), PATIENCE)
    }
}

fn shown(event: WorkingEvent) -> WorkingView {
    *event.shown.expect("open")
}

fn add_wait() -> EditOp {
    EditOp::AddWait { index: None, group: None }
}

/// The answer names the event that shows what was done, the show's own event does not come, and the remote devices get
/// nothing at all.
#[test]
fn a_working_copy_is_shown_only_to_the_program() {
    let dir = tempdir("working-events");
    let running = running(&dir);
    let (cue, trigger) = running.with_trigger();
    let mut feeds = running.hub.subscribe();
    running.backend.ask_blocking(Request::View, PATIENCE).unwrap();
    feeds.show.mark_unchanged();

    let host = WorkingHost::Draft(Box::new(cue.clone()));
    let opened = running.open_working(host, trigger, add_wait()).unwrap().unwrap();
    let (id, first) = (opened.id, opened.revision);
    let view = shown(opened);
    assert_eq!((view.host, view.trigger, view.is_new), (cue.id, trigger, true));
    assert_eq!(running.working.recv_timeout(PATIENCE).unwrap().revision, first);
    let own = view.view.show.cue(view.own).unwrap().clone();
    let titled = Box::new(EditOp::UpdateCue { cue: Box::new(Cue { title: "Lights".into(), ..own.clone() }) });
    let revision = running.working(id, |reply| WorkingRequest::Edit(titled, reply)).unwrap();
    let event = running.working.recv_timeout(PATIENCE).unwrap();
    assert_eq!(event.revision, revision);
    assert_eq!(shown(event).view.show.cue(own.id).unwrap().title, "Lights");
    assert!(running.shows.try_recv().is_err() && !feeds.show.has_changed().unwrap());

    // An edit of the show is seen in it.
    running.edit(add_wait()).unwrap();
    let event = running.working.recv_timeout(PATIENCE).unwrap();
    assert_eq!(shown(event).view.show.cues.len(), 2);
    let feed = format!("{:?}", feeds.show.borrow_and_update());
    assert!(!feed.contains("Lights"));

    let undo = Box::new(EditOp::Undo);
    running.working(id, |reply| WorkingRequest::Edit(undo, reply)).unwrap();
    assert_eq!(running.shows.try_iter().last().unwrap().view.unwrap().show.cues.len(), 2, "not the show's");
    let Ok(WorkingDone::Draft(draft)) = running.working(id, WorkingRequest::Done) else { panic!() };
    let WorkingDraft { own, brought, .. } = *draft;
    assert_eq!(running.working.try_iter().last().unwrap().shown.unwrap_err(), WorkingEnd::Closed);
    assert!(running.shows.try_recv().is_err(), "the draft has it, not the show");
    let mut cue = cue;
    cue.trigger_mut(trigger).unwrap().starts = Some(CueStart::Own(Box::new(own.clone())));
    let update = |reply| Request::UpdateCue(Box::new(cue), Box::new(brought), reply);
    let revision = running.backend.ask_blocking(update, PATIENCE).unwrap();
    let event = running.shows.try_iter().last().unwrap();
    assert_eq!((event.revision, event.view.unwrap().show.cue(own.id).is_some()), (revision, true));
    assert!(running.working.try_recv().is_err());
    assert_eq!(running.failures.load(Ordering::Relaxed), 0);
    drop(running);
    let _ = std::fs::remove_dir_all(dir);
}

/// "Done" is answered once the files are there and the show has the cue; closing the show ends a copy.
#[test]
fn done_waits_for_the_files_and_a_closed_show_ends_it() {
    let dir = tempdir("working-done");
    let running = running(&dir);
    let (cue, trigger) = running.with_trigger();
    let elsewhere = dir.join("elsewhere.wav");
    std::fs::copy(dir.join("quiet.wav"), &elsewhere).unwrap();
    let import = Import { copy_outside: true, ..Default::default() };
    let add = EditOp::AddSounds { paths: vec![elsewhere], index: None, import, group: None };
    let opened = running.open_working(WorkingHost::Show(cue.id), trigger, add).unwrap().unwrap();
    let (id, own) = (opened.id, shown(opened).own);
    running.shows.try_iter().for_each(drop);
    let Ok(WorkingDone::Written(revision)) = running.working(id, WorkingRequest::Done) else { panic!() };
    let event = running.shows.try_iter().find(|event| event.revision == revision).unwrap();
    let view = event.view.unwrap();
    let file = view.media_dir.join(view.show.cue(own).unwrap().media_files()[0]);
    assert!(file.is_file());
    let events: Vec<_> = running.working.try_iter().collect();
    assert!(events.iter().any(|event| event.shown.as_ref().is_ok_and(|view| view.applying)));
    assert_eq!(*events.last().unwrap().shown.as_ref().unwrap_err(), WorkingEnd::Closed);

    let opened = running.open_working(WorkingHost::Show(cue.id), trigger, add_wait()).unwrap().unwrap();
    running.backend.ask_blocking(Request::CloseShow, PATIENCE).unwrap();
    let last =
        std::iter::from_fn(|| running.working.recv_timeout(PATIENCE).ok()).find(|event| event.shown.is_err());
    let last = last.unwrap();
    assert_eq!((last.id, last.shown.unwrap_err()), (opened.id, WorkingEnd::ShowGone));
    let undo = Box::new(EditOp::Undo);
    let late = running.working(opened.id, |reply| WorkingRequest::Edit(undo, reply));
    assert_eq!(late, Err(AppError::NoShow.into()));
    drop(running);
    let _ = std::fs::remove_dir_all(dir);
}
