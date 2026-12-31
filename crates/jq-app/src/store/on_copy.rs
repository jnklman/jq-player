//! A second store, on the working copy of a trigger's own cue ([`WorkingEvent`]): the views of the cue dialog show and edit
//! the copy with it as they do the show with the main one. What edits or previews a cue goes to the copy, all else where the
//! main store sends it. Notices are shown by the main store and dialogs for the whole show opened from it; questions and the
//! other dialogs are the cue dialog's to open, with this store.

use gpui_kit::{App, AppContext, Context, Entity, Subscription, Task};
use jq_backend::backend::Request;
use jq_backend::session::{
    EditOp, WorkingDone, WorkingEnd, WorkingEvent, WorkingId, WorkingRequest, WorkingView,
};
use jq_core::Action;
use jq_core::error::Error;
use jq_show::{CueId, MarkPlace};

use super::Store;
use crate::dialogs::DialogKind;
use crate::model::ShowModel;

/// What a store on a working copy knows besides the show with the copy in it.
pub struct OnCopy {
    id: WorkingId,
    main: Entity<Store>,
    /// The [`WorkingEvent::revision`] seen last.
    revision: u64,
    /// Where the trigger is, in cue time.
    pub at: MarkPlace,
    /// The cue that is edited.
    pub own: CueId,
    /// Its files are being copied: nothing can be changed meanwhile.
    pub applying: bool,
    /// It is over: whatever is still sent for it goes nowhere.
    pub over: bool,
    _follows: Subscription,
}

impl Store {
    /// The store on the working copy of `event`, unless that is over by now.
    pub fn on_copy(main: &Entity<Store>, event: WorkingEvent, cx: &mut App) -> Option<Entity<Store>> {
        let newer = main.update(cx, |main, _| {
            main.working.take_if(|newer| newer.id == event.id && newer.revision > event.revision)
        });
        if main.read(cx).working.as_ref().is_some_and(|other| other.revision > event.revision) {
            return None;
        }
        let WorkingEvent { id, revision, shown } = newer.unwrap_or(event);
        let WorkingView { view, at, own, applying, .. } = *shown.ok()?;
        let from = main.read(cx);
        let (backend, failures) = (from.backend.clone(), from.failures.clone());
        let (libraries, copied_effects) = (from.libraries.clone(), from.copied_effects.clone());
        Some(cx.new(|cx| {
            let follows = cx.observe(main, |this: &mut Self, main, cx| this.follow_main(&main, cx));
            let copy = OnCopy {
                id,
                main: main.clone(),
                revision,
                at,
                own,
                applying,
                over: false,
                _follows: follows,
            };
            let mut store = Self::new(backend, None);
            (store.failures, store.libraries, store.copied_effects) = (failures, libraries, copied_effects);
            store.copy = Some(copy);
            store.follow_main(main, cx);
            store.set_show(Some(ShowModel { revision, ..ShowModel::new(*view) }), cx);
            store
        }))
    }

    /// The working copy it is on; `None` for the main store.
    pub fn copy(&self) -> Option<&OnCopy> {
        self.copy.as_ref()
    }

    /// Whether what it shows is only held back, not in show mode: its files are being copied.
    pub fn applying(&self) -> bool {
        self.copy.as_ref().is_some_and(|copy| copy.applying)
    }

    /// Takes over what the main store has got: the runtime state, the libraries, the copy as it is now.
    fn follow_main(&mut self, main: &Entity<Store>, cx: &mut Context<Self>) {
        let event = main.update(cx, |main, _| {
            self.state = main.state.clone();
            self.library_view.clone_from(&main.library_view);
            let copy = self.copy.as_mut()?;
            // Another one was opened, which ended this.
            copy.over |= main.working.as_ref().is_some_and(|e| e.id != copy.id && e.revision > copy.revision);
            main.working.take_if(|event| event.id == copy.id && event.revision > copy.revision)
        });
        if let (Some(WorkingEvent { revision, shown, .. }), Some(copy)) = (event, &mut self.copy) {
            copy.revision = revision;
            match shown {
                Ok(shown) => {
                    (copy.at, copy.applying) = (shown.at, shown.applying);
                    self.set_show(Some(ShowModel { revision, ..ShowModel::new(*shown.view) }), cx);
                }
                Err(WorkingEnd::Closed | WorkingEnd::CueGone | WorkingEnd::ShowGone) => copy.over = true,
            }
        }
        self.settle_control(cx);
        cx.notify();
    }

    /// Nothing more is to be done with the copy: it was cancelled, or has gone where it belongs.
    pub fn end_copy(&mut self, cx: &mut Context<Self>) {
        if let Some(copy) = &mut self.copy {
            copy.over = true;
            cx.notify();
        }
    }

    /// Asks for the end of the copy by "Done"; `None` if it is over or the answer never comes.
    pub fn finish_copy(&self, cx: &App) -> Task<Option<Result<WorkingDone, Error>>> {
        let Some(id) = self.copy.as_ref().filter(|copy| !copy.over).map(|copy| copy.id) else {
            return Task::ready(None);
        };
        self.request(|reply| Request::Working(id, WorkingRequest::Done(reply)), cx)
    }

    /// Ends the copy without a trace, unless it is over.
    pub fn cancel_copy(&mut self, cx: &mut Context<Self>) {
        if let Some(copy) = self.copy.as_ref().filter(|copy| !copy.over) {
            let _ = self.backend.send(Request::Working(copy.id, WorkingRequest::Cancel));
            self.end_copy(cx);
        }
    }

    /// Sends a request to the show thread, one that is about the cues of a working copy to that. Whether it was sent.
    pub(super) fn give(&self, request: Request) -> bool {
        let Some(request) = (match &self.copy {
            Some(copy) => copy.addressed(request),
            None => Some(request),
        }) else {
            return false;
        };
        self.backend.send(request).is_ok()
    }

    /// Has the main store do `what`, where this one is on a copy: not at once, as that may be at work itself.
    pub(super) fn on_main(
        &self,
        what: impl FnOnce(&mut Store, &mut Context<Store>) + 'static,
        cx: &mut Context<Self>,
    ) {
        if let Some(copy) = &self.copy {
            let main = copy.main.clone();
            cx.defer(move |cx| main.update(cx, what));
        }
    }
}

impl OnCopy {
    /// `request` as the copy is asked; `None` for what it has no use for.
    fn addressed(&self, request: Request) -> Option<Request> {
        let asked = match request {
            _ if self.over => return None,
            Request::Edit(op, reply) => WorkingRequest::Edit(op, reply),
            Request::EditInRun(op, run, reply) => WorkingRequest::EditInRun(op, run, reply),
            // (Its own triggers start only cues of the list, which bring nothing along.)
            Request::UpdateCue(cue, _, reply) => {
                WorkingRequest::Edit(Box::new(EditOp::UpdateCue { cue }), reply)
            }
            Request::LiveCue(cue) => WorkingRequest::LiveCue(cue),
            Request::PreviewAt(cue, at, until) => WorkingRequest::PreviewAt(cue, at, until),
            Request::Action(Action::Preview(cue)) => WorkingRequest::Preview(cue),
            // What is picked in its dialogs moves no playhead.
            Request::Action(Action::SetPlayhead(_)) | Request::StopUpdate(_) | Request::DraftOver(_) => {
                return None;
            }
            other => return Some(other),
        };
        Some(Request::Working(self.id, asked))
    }
}

impl DialogKind {
    /// Whether it is about the whole show or the computer, not about one cue.
    pub(super) fn is_of_the_show(self) -> bool {
        match self {
            Self::About
            | Self::NewShow
            | Self::SaveAs
            | Self::Settings(_)
            | Self::Inputs
            | Self::Busses
            | Self::Devices
            | Self::Relink
            | Self::Stopwatches
            | Self::LibraryImport
            | Self::LibraryEditor(_)
            | Self::Redundancy(_) => true,
            Self::Group(_)
            | Self::Waveform(_)
            | Self::ItemWaveform(..)
            | Self::OwnCue
            | Self::Library(_)
            | Self::SavePreset(_)
            | Self::LoadAt(_)
            | Self::FlagNote
            | Self::SaveChain => false,
        }
    }
}
