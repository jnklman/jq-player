//! The dialog of a trigger's own cue over the waveform dialog and the inspector: "Done", "Cancel" and undo at each level, a
//! copy that ends while it is open, files that cannot be copied. The show thread is played by the tests.

use std::sync::mpsc::Receiver;

use gpui_kit::{AnyElement, TestAppContext, WindowHandle};
use jq_backend::backend::{Reply, Request};
use jq_backend::session::{
    Brought, EditOp, OpenWorking, Problem, WorkingDraft, WorkingEnd, WorkingEvent, WorkingHost, WorkingId,
    WorkingRequest, WorkingView,
};
use jq_core::Action;
use jq_core::error::{AppError, Error};
use jq_show::{
    Cue, CueId, CueKind, CueStart, GroupCue, Mark, MarkPlace, MarkTrigger, Show, SoundCue, WaitCue,
};

use super::*;
use crate::bridge::Inbox;
use crate::dialogs::group::GroupDialog;
use crate::dialogs::waveform::WaveformDialog;
use crate::dialogs::{DialogKind, show_replaced};
use crate::model::{CueInfo, View};
use crate::own_cues;
use crate::testing::{click, draw, found};

/// The part of the main view that opens dialogs.
struct Main {
    dialogs: Entity<DialogHost>,
    _opens: Subscription,
}

impl Render for Main {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let dialogs: AnyElement = self.dialogs.clone().into_any_element();
        div().size_full().child(dialogs)
    }
}

/// Lets all that is due happen, an answer given since too.
fn settle(cx: &mut TestAppContext) {
    cx.run_until_parked();
    cx.executor().advance_clock(std::time::Duration::from_millis(2));
    cx.run_until_parked();
}

struct Rig {
    window: WindowHandle<Main>,
    store: Entity<Store>,
    dialogs: Entity<DialogHost>,
    sent: Receiver<Request>,
    view: View,
    music: CueId,
    trigger: MarkTrigger,
    /// Counts the events of the copies.
    revision: u64,
}

fn titled(title: &str, kind: CueKind) -> Cue {
    Cue { title: title.into(), ..Cue::new(kind) }
}

fn wait(title: &str) -> Cue {
    titled(title, CueKind::Wait(WaitCue { duration: 1.0 }))
}

fn sound(file: &str, marks: Vec<Mark>) -> CueKind {
    CueKind::Sound(SoundCue { marks, ..SoundCue::new(file) })
}

/// A cue "Song" with a trigger at 5 s that starts `starts`, and a cue "Lights" after it.
fn rig(starts: Option<CueStart>, cx: &mut TestAppContext) -> Rig {
    let mark = Mark::trigger(5.0, starts);
    let trigger = mark.as_trigger().unwrap().clone();
    let song = Cue { number: "1".into(), ..titled("Song", sound("song.wav", vec![mark])) };
    let music = song.id;
    let show = Show { cues: vec![song, wait("Lights")], ..Show::default() };
    let mut view = View { show, media_dir: "media".into(), ..View::default() };
    view.cue_info.insert(music, CueInfo { file_duration: Some(40.0), ..CueInfo::default() });
    let (store, sent) = crate::testing::store_of(view.clone(), cx);
    cx.update(|cx| {
        cx.set_reduce_motion(true);
        cx.set_global(crate::testing::AnswersLater);
    });
    let window = cx.add_window({
        let store = store.clone();
        move |window, cx| {
            let dialogs = cx.new(|_| DialogHost::default());
            let opens = cx.subscribe_in(&store, window, |this: &mut Main, store, event, window, cx| {
                if let StoreEvent::OpenDialog(kind) = *event {
                    super::super::open(kind, store, &this.dialogs, window, cx);
                }
            });
            Main { dialogs, _opens: opens }
        }
    });
    let dialogs = window.read_with(cx, |main, _| main.dialogs.clone()).unwrap();
    Rig { window, store, dialogs, sent, view, music, trigger, revision: 0 }
}

/// A working copy as the show thread has it.
struct Copy {
    id: WorkingId,
    own: Cue,
    dirty: bool,
}

impl Rig {
    /// The requests sent since, but what is only looked up.
    fn requests(&self, cx: &mut TestAppContext) -> Vec<Request> {
        draw(self.window, cx);
        settle(cx);
        self.sent.try_iter().filter(|request| !matches!(request, Request::WatchEffects(_))).collect()
    }

    fn request(&self, cx: &mut TestAppContext) -> Request {
        let mut requests = self.requests(cx);
        assert_eq!(requests.len(), 1);
        requests.remove(0)
    }

    fn open(&self, kind: DialogKind, cx: &mut TestAppContext) {
        self.store.update(cx, |store, cx| store.open_dialog(kind, cx));
        settle(cx);
        draw(self.window, cx);
    }

    /// The waveform dialog of the song, its trigger selected.
    fn open_waveform(&self, cx: &mut TestAppContext) {
        self.open(DialogKind::Waveform(self.music), cx);
        self.waveform(cx).update(cx, |waveform, cx| waveform.select_mark(0, cx));
        // The second frame has the card of what was selected in the first.
        draw(self.window, cx);
        draw(self.window, cx);
    }

    fn top<V: 'static>(&self, cx: &mut TestAppContext) -> Option<Entity<V>> {
        self.dialogs.read_with(cx, |dialogs, _| dialogs.find::<V>())
    }

    fn waveform(&self, cx: &mut TestAppContext) -> Entity<WaveformDialog> {
        self.top(cx).expect("the waveform dialog")
    }

    fn dialog(&self, cx: &mut TestAppContext) -> Entity<OwnCueDialog> {
        self.top(cx).expect("the dialog of the own cue")
    }

    /// The store on the copy.
    fn copy_store(&self, cx: &mut TestAppContext) -> Entity<Store> {
        self.dialog(cx).read_with(cx, |dialog, _| dialog.store.clone())
    }

    /// What the show thread tells of `copy`: the show with it, or that it is over.
    fn event(&mut self, copy: &Copy, applying: bool, end: Option<WorkingEnd>) -> WorkingEvent {
        self.revision += 1;
        let mut view = self.view.clone();
        view.dirty = copy.dirty;
        view.can_undo = copy.dirty;
        let CueKind::Sound(sound) = &mut view.show.cues[0].kind else { panic!("the song") };
        sound.marks[0].as_trigger_mut().unwrap().starts = Some(CueStart::Own(Box::new(copy.own.clone())));
        let shown = WorkingView {
            view: Box::new(view),
            host: self.music,
            trigger: self.trigger.id,
            at: MarkPlace { item: None, at: 5.0 },
            own: copy.own.id,
            is_new: copy.dirty,
            applying,
        };
        let shown = end.map_or(Ok(Box::new(shown)), Err);
        WorkingEvent { id: copy.id, revision: self.revision, shown }
    }

    fn tell(&self, event: WorkingEvent, cx: &mut TestAppContext) {
        let inbox = Inbox { working: vec![event], ..Inbox::default() };
        self.store.update(cx, |store, cx| {
            store.receive(inbox, cx);
            cx.notify();
        });
        settle(cx);
        draw(self.window, cx);
    }

    /// Answers the opening asked for by `ask` with a copy of `own`; gives what was asked.
    fn opened(&mut self, own: Cue, dirty: bool, cx: &mut TestAppContext) -> (OpenWorking, Copy) {
        let Request::OpenWorking(open, reply) = self.request(cx) else { panic!("asks for a copy") };
        let copy = Copy { id: WorkingId::unique(), own, dirty };
        let event = self.event(&copy, false, None);
        reply.send(Ok(Some(event))).unwrap();
        settle(cx);
        draw(self.window, cx);
        (*open, copy)
    }

    /// Presses "Done" in the topmost dialog of `V`, whatever is over it.
    fn done(&self, cx: &mut TestAppContext) -> Reply<WorkingDone> {
        let dialog = self.dialog(cx);
        self.window
            .update(cx, |_, window, cx| dialog.update(cx, |dialog, cx| dialog.apply(window, cx)))
            .unwrap();
        match self.request(cx) {
            Request::Working(_, WorkingRequest::Done(reply)) => reply,
            _ => panic!("not Done"),
        }
    }

    fn waveform_done(&self, cx: &mut TestAppContext) -> (Cue, Reply) {
        let waveform = self.waveform(cx);
        self.window
            .update(cx, |_, window, cx| waveform.update(cx, |this, cx| this.press_done(window, cx)))
            .unwrap();
        match self.request(cx) {
            Request::UpdateCue(cue, _, reply) => (*cue, reply),
            _ => panic!("not Done"),
        }
    }

    fn undo<V: DialogView>(&self, dialog: &Entity<V>, redo: bool, cx: &mut TestAppContext) {
        self.window
            .update(cx, |_, window, cx| dialog.update(cx, |this, cx| this.undo(redo, window, cx)))
            .unwrap();
        settle(cx);
    }

    /// The title of the trigger's own cue in the waveform's draft.
    fn drafted(&self, cx: &mut TestAppContext) -> Option<String> {
        self.waveform(cx).read_with(cx, |waveform, _| {
            waveform.marks()[0].as_trigger()?.own_cue().map(|cue| cue.title.clone())
        })
    }

    fn notices(&self, cx: &mut TestAppContext) -> usize {
        self.store.read_with(cx, |store, _| store.notices.shown().len())
    }

    /// Makes a new own cue "Thunder" from the waveform and presses "Done".
    fn thunder(&mut self, cx: &mut TestAppContext) -> Cue {
        self.make(cx);
        let own = wait("Thunder");
        let (_, copy) = self.opened(own.clone(), true, cx);
        let reply = self.done(cx);
        let problems = vec![self.problem("Thunder")];
        let draft = WorkingDraft { own: own.clone(), brought: Brought::default(), problems };
        // The show thread tells of the end first.
        let over = self.event(&copy, false, Some(WorkingEnd::Closed));
        self.tell(over, cx);
        assert!(self.top::<OwnCueDialog>(cx).is_some(), "waits for the answer");
        reply.send(Ok(WorkingDone::Draft(Box::new(draft)))).unwrap();
        settle(cx);
        draw(self.window, cx);
        assert!(self.top::<OwnCueDialog>(cx).is_none());
        own
    }

    fn problem(&self, title: &str) -> Problem {
        let problem = Box::new(Problem::Cue(jq_backend::session::CueProblem::FileMissing));
        Problem::OwnCue { place: MarkPlace { item: None, at: 5.0 }, title: title.into(), problem }
    }

    /// Asks for a new wait cue for the trigger of the waveform's draft.
    fn make(&self, cx: &mut TestAppContext) {
        let place = self.waveform(cx).update(cx, |waveform, cx| waveform.own_place(self.trigger.id, cx));
        let op = EditOp::AddWait { index: None, group: None };
        cx.update(|cx| own_cues::open(&self.store, place, Some(op), cx));
        settle(cx);
    }
}

fn failed() -> Error {
    AppError::ShowModeLocked.into()
}

/// A new cue is one step of the waveform's draft and goes into the show with its "Done"; refused there, all stays.
#[gpui_kit::test]
fn a_new_cue_comes_into_the_show_with_the_waveform(cx: &mut TestAppContext) {
    let mut rig = rig(None, cx);
    rig.open_waveform(cx);
    assert!(!found(rig.window, ("own-cue-edit", 0usize), cx));
    let own = rig.thunder(cx);
    assert_eq!(rig.drafted(cx).as_deref(), Some("Thunder"));
    assert!(found(rig.window, ("own-cue-edit", 0usize), cx));
    assert!(found(rig.window, "wf-selection-problems", cx), "told with it");

    let waveform = rig.waveform(cx);
    rig.undo(&waveform, false, cx);
    assert_eq!(rig.drafted(cx), None);
    assert!(!found(rig.window, "wf-selection-problems", cx));
    rig.undo(&waveform, true, cx);
    assert_eq!(rig.drafted(cx).as_deref(), Some("Thunder"));
    assert!(rig.requests(cx).is_empty(), "nothing of it is in the show");

    let (cue, reply) = rig.waveform_done(cx);
    let CueKind::Sound(sound) = &cue.kind else { panic!("the song") };
    assert_eq!(sound.marks[0].as_trigger().unwrap().own_cue(), Some(&own));
    rig.undo(&waveform, false, cx);
    assert_eq!(rig.drafted(cx).as_deref(), Some("Thunder"), "locked while files are copied");
    reply.send(Err(failed())).unwrap();
    settle(cx);
    assert_eq!((rig.notices(cx), rig.drafted(cx).as_deref()), (1, Some("Thunder")));

    drop(waveform);
    let (_, reply) = rig.waveform_done(cx);
    reply.send(Ok(2)).unwrap();
    settle(cx);
    assert!(rig.top::<WaveformDialog>(cx).is_none());
    let over = rig.requests(cx);
    assert!(matches!(over[..], [Request::DraftOver(cue)] if cue == rig.music));
}

/// "Cancel" while the waveform's "Done" copies files gives that up; the refusal that follows is no error.
#[gpui_kit::test]
fn cancelling_the_waveform_stops_its_copies(cx: &mut TestAppContext) {
    let mut rig = rig(None, cx);
    rig.open_waveform(cx);
    rig.thunder(cx);
    let (_, reply) = rig.waveform_done(cx);
    click(rig.window, "dialog-cancel", cx);
    settle(cx);
    assert!(rig.top::<WaveformDialog>(cx).is_none());
    let sent = rig.requests(cx);
    assert!(matches!(sent[..], [Request::StopUpdate(_), Request::DraftOver(_)]));
    let _ = reply.send(Err(failed()));
    settle(cx);
    assert_eq!(rig.notices(cx), 0);
}

/// "Cancel" leaves the draft as it was. The copy gets the draft and what it has brought.
#[gpui_kit::test]
fn cancel_leaves_nothing_of_the_cue(cx: &mut TestAppContext) {
    let mut rig = rig(None, cx);
    rig.open_waveform(cx);
    rig.make(cx);
    let (open, copy) = rig.opened(wait("Thunder"), true, cx);
    assert!(matches!(open.host, WorkingHost::Draft(cue) if cue.id == rig.music));
    assert_eq!(open.trigger, rig.trigger.id);
    assert!(matches!(open.make.as_deref(), Some(EditOp::AddWait { .. })));
    let label = rig.dialog(cx).read_with(cx, |dialog, cx| dialog.label(cx));
    assert_eq!(label.as_ref(), t!("own_cue.title", time = position(5.0), title = "Thunder"));
    // Of a playlist's trigger with its item.
    let mut event = rig.event(&copy, false, None);
    event.shown.as_mut().unwrap().at = MarkPlace { item: Some(1), at: 5.0 };
    rig.tell(event, cx);
    let label = rig.dialog(cx).read_with(cx, |dialog, cx| dialog.label(cx));
    let of_track = t!("own_cue.title_item", number = 2, time = position(5.0), title = "Thunder");
    assert_eq!(label.as_ref(), of_track);
    let dialog = rig.dialog(cx);
    rig.window.update(cx, |_, window, cx| dialog.update(cx, |this, cx| this.cancel(window, cx))).unwrap();
    settle(cx);
    let sent = rig.request(cx);
    assert!(matches!(sent, Request::Working(id, WorkingRequest::Cancel) if id == copy.id));
    assert!(rig.top::<OwnCueDialog>(cx).is_none());
    assert_eq!(rig.drafted(cx), None);
}

/// What is edited in the dialog goes to the copy, undo and redo too, and only what is about it.
#[gpui_kit::test]
fn edits_go_to_the_copy(cx: &mut TestAppContext) {
    let own = wait("Thunder");
    let mut rig = rig(Some(CueStart::Own(Box::new(own.clone()))), cx);
    let place = own_cues::OwnPlace::in_show(rig.music, rig.trigger.id);
    cx.update(|cx| own_cues::open(&rig.store, place, None, cx));
    settle(cx);
    let (open, mut copy) = rig.opened(own, false, cx);
    assert!(matches!(open.host, WorkingHost::Show(cue) if cue == rig.music) && open.make.is_none());
    // Nothing to undo yet.
    let store = rig.copy_store(cx);
    store.update(cx, |store, cx| store.edit(EditOp::Undo, |_, _| {}, cx));
    let sent = rig.request(cx);
    assert!(matches!(&sent, Request::Working(id, WorkingRequest::Edit(op, _)) if *id == copy.id
        && matches!(**op, EditOp::Undo)));
    store.update(cx, |store, _| {
        store.act(Action::Preview(copy.own.id));
        store.act(Action::SetPlayhead(copy.own.id));
        store.act(Action::StopPreview);
    });
    let sent = rig.requests(cx);
    assert!(matches!(
        &sent[..],
        [Request::Working(_, WorkingRequest::Preview(_)), Request::Action(Action::StopPreview),]
    ),);
    // A notice is the main window's.
    store.update(cx, |store, cx| store.fail(failed(), cx));
    settle(cx);
    assert_eq!(rig.notices(cx), 1);
    // What the copy has come to is shown.
    copy.own.title = "Rain".into();
    copy.dirty = true;
    let event = rig.event(&copy, false, None);
    rig.tell(event, cx);
    let label = rig.dialog(cx).read_with(cx, |dialog, cx| dialog.label(cx));
    assert!(label.ends_with("Rain"), "{label}");
    assert_eq!(
        rig.store.read_with(cx, |store, _| store
            .show
            .as_ref()
            .unwrap()
            .cue(copy.own.id)
            .unwrap()
            .title
            .clone()),
        "Thunder"
    );
    // An own cue can start only cues of the list.
    let place = own_cues::OwnPlace::in_show(rig.music, rig.trigger.id);
    cx.update(|cx| {
        assert!(own_cues::buttons(0, &rig.trigger, place.clone(), false, false, &store, cx).is_none());
        assert!(own_cues::buttons(0, &rig.trigger, place, false, false, &rig.store, cx).is_some());
    });

    let reply = rig.done(cx);
    reply.send(Ok(WorkingDone::Written(9))).unwrap();
    settle(cx);
    assert!(rig.top::<OwnCueDialog>(cx).is_none());
    assert!(rig.requests(cx).is_empty(), "over, there is nothing to cancel");
}

/// A file that cannot be copied leaves the dialog open with everything in it; while it is copied nothing can be changed, and
/// "Cancel" gives it up.
#[gpui_kit::test]
fn a_failed_copy_leaves_the_dialog_open(cx: &mut TestAppContext) {
    let mut rig = rig(None, cx);
    rig.open_waveform(cx);
    rig.make(cx);
    let (_, copy) = rig.opened(titled("Thunder", sound("/else/thunder.wav", Vec::new())), true, cx);
    let locked =
        |rig: &Rig, cx: &mut TestAppContext| rig.copy_store(cx).read_with(cx, |store, _| store.locked());
    let reply = rig.done(cx);
    let event = rig.event(&copy, true, None);
    rig.tell(event, cx);
    assert!(locked(&rig, cx));
    assert!(!found(rig.window, "inspector-locked", cx), "it is not show mode");
    reply.send(Err(failed())).unwrap();
    let event = rig.event(&copy, false, None);
    rig.tell(event, cx);
    assert!(!locked(&rig, cx));
    assert_eq!((rig.notices(cx), rig.drafted(cx)), (1, None));

    let reply = rig.done(cx);
    let dialog = rig.dialog(cx);
    rig.window
        .update(cx, |_, window, cx| dialog.update(cx, |this, cx| this.request_close(window, cx)))
        .unwrap();
    drop(dialog);
    settle(cx);
    assert!(rig.top::<OwnCueDialog>(cx).is_none(), "without a question");
    assert!(matches!(rig.request(cx), Request::Working(_, WorkingRequest::Cancel)));
    let _ = reply.send(Err(failed()));
    settle(cx);
    assert_eq!((rig.notices(cx), rig.drafted(cx)), (1, None));
}

/// An own sound opens its waveform over the dialog, an own group the group dialog, each on the copy. When the copy is over,
/// all of them close; the waveform with the trigger stays.
#[gpui_kit::test]
fn what_lies_over_a_copy_goes_with_it(cx: &mut TestAppContext) {
    let mut rig = rig(None, cx);
    rig.open_waveform(cx);
    let inner = titled("Rain", sound("rain.wav", Vec::new()));
    let group =
        titled("Storm", CueKind::Group(GroupCue { cues: vec![inner.clone()], ..GroupCue::default() }));
    rig.make(cx);
    let (_, copy) = rig.opened(group.clone(), true, cx);
    let store = rig.copy_store(cx);
    for kind in [DialogKind::Group(group.id), DialogKind::Waveform(inner.id), DialogKind::Waveform(inner.id)]
    {
        store.update(cx, |store, cx| store.open_dialog(kind, cx));
        settle(cx);
    }
    let open = |rig: &Rig, cx: &mut TestAppContext| {
        rig.dialogs.read_with(cx, |dialogs, _| {
            let groups = dialogs.all_of::<GroupDialog>().len();
            (dialogs.all_of::<WaveformDialog>().len(), dialogs.all_of::<OwnCueDialog>().len(), groups)
        })
    };
    assert_eq!(open(&rig, cx), (2, 1, 1), "one waveform dialog for each cue");
    // The whole show's dialogs are the main store's.
    store.update(cx, |store, cx| store.open_dialog(DialogKind::Busses, cx));
    settle(cx);
    let busses = rig.top::<super::super::busses::BussesDialog>(cx);
    assert!(busses.is_some());

    // One of a copy that is long over changes nothing.
    let other = Copy { id: WorkingId::unique(), own: wait("Old"), dirty: false };
    let mut late = rig.event(&other, false, Some(WorkingEnd::Closed));
    late.revision = 0;
    rig.tell(late, cx);
    assert_eq!(open(&rig, cx), (2, 1, 1));
    let gone = rig.event(&copy, false, Some(WorkingEnd::CueGone));
    rig.tell(gone, cx);
    assert_eq!(open(&rig, cx), (1, 0, 0));
    assert!(rig.requests(cx).iter().all(|sent| !matches!(sent, Request::Working(..))), "it is over already");
}

/// Another show ends the copy and closes everything.
#[gpui_kit::test]
fn another_show_closes_all(cx: &mut TestAppContext) {
    let mut rig = rig(None, cx);
    rig.open_waveform(cx);
    rig.make(cx);
    let (_, copy) = rig.opened(wait("Thunder"), true, cx);
    let reply = rig.done(cx);
    let gone = rig.event(&copy, false, Some(WorkingEnd::ShowGone));
    rig.tell(gone, cx);
    rig.window
        .update(cx, |main, window, cx| {
            let dialogs = main.dialogs.clone();
            show_replaced(&dialogs, window, cx)
        })
        .unwrap();
    settle(cx);
    assert!(!rig.dialogs.read_with(cx, |dialogs, _| dialogs.is_open()));
    // An answer that still comes meets nobody.
    let draft = WorkingDraft { own: wait("Thunder"), brought: Brought::default(), problems: Vec::new() };
    let _ = reply.send(Ok(WorkingDone::Draft(Box::new(draft))));
    settle(cx);
    assert_eq!(rig.notices(cx), 0);
}

/// A refused opening is an error notice, and a copy that was over before its dialog opened opens none.
#[gpui_kit::test]
fn a_copy_that_is_over_at_once_opens_nothing(cx: &mut TestAppContext) {
    let mut rig = rig(None, cx);
    rig.open_waveform(cx);
    rig.make(cx);
    let Request::OpenWorking(_, reply) = rig.request(cx) else { panic!("asks for a copy") };
    reply.send(Err(failed())).unwrap();
    settle(cx);
    assert_eq!(rig.notices(cx), 1);
    rig.make(cx);
    let Request::OpenWorking(_, reply) = rig.request(cx) else { panic!("asks for a copy") };
    let copy = Copy { id: WorkingId::unique(), own: wait("Thunder"), dirty: true };
    let event = rig.event(&copy, false, None);
    let over = rig.event(&copy, false, Some(WorkingEnd::CueGone));
    rig.tell(over, cx);
    reply.send(Ok(Some(event))).unwrap();
    settle(cx);
    assert!(rig.top::<OwnCueDialog>(cx).is_none());
}
