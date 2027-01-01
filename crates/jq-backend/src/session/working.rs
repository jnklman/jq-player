//! The working copy: the own cue of a trigger while the cue dialog is open for it. It is edited by the same [`EditOp`]s as
//! the show, but nothing of it gets to the show, its history, the runner, the autosave, the media folder or a second
//! computer until the dialog's "Done".
//!
//! Seen through it, the show is the open one as it is at the moment, with this cue in place of the trigger's
//! ([`WorkingCopy::compose`]). Each edit runs on an [`Editor`] of its own over that, and only what became of the cue is
//! kept: so no edit can change anything else, and the history has the cue alone.

use std::collections::HashSet;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::sync::atomic::{AtomicU64, Ordering};

use jq_core::Notice;
use jq_core::error::{AppError, Error};
use jq_show::paths::{self, MediaIssue};
use jq_show::{
    Cue, CueId, CueKind, CueStart, DeviceTemplateRef, Editor, MarkPlace, NetDevice, SecondTrigger, Show,
    ShowError, TriggerId,
};

use super::Session;
use super::board::NewPlace;
use super::bringing::{Brought, Picks, Write, add_devices};
use super::edit::{EditOp, LastRun};
use super::loudness::{normalization, set_cue_offset};
use super::problems::Problem;
use super::saving::bring_inside;
use super::view::{Looked, ShowView};
use crate::backend::Reply;

/// How many edits can be undone, as in the show.
const UNDO_LIMIT: usize = 200;

/// Which working copy a request is for: each that is opened has another, so a late request never meets the wrong one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct WorkingId(u64);

impl WorkingId {
    /// Another one than all before. (A frontend needs it only for tests of its own.)
    pub fn unique() -> Self {
        static OPENED: AtomicU64 = AtomicU64::new(0);
        Self(OPENED.fetch_add(1, Ordering::Relaxed) + 1)
    }
}

/// The cue whose trigger has the own cue.
#[derive(Debug)]
pub enum WorkingHost {
    /// As a dialog has it that is not done itself (the waveform's draft). "Done" gives the own cue back for it.
    Draft(Box<Cue>),
    /// As the show has it. "Done" writes to the show.
    Show(CueId),
}

#[derive(Debug)]
pub struct OpenWorking {
    pub host: WorkingHost,
    pub trigger: TriggerId,
    /// Makes a new cue, in place of what the trigger starts: an edit that adds one (its group and index do not count).
    /// `None`: the one it has is edited.
    pub make: Option<Box<EditOp>>,
    /// What the draft brings along so far.
    pub brought: Brought,
}

/// What is asked of a working copy.
#[derive(Debug)]
pub enum WorkingRequest {
    /// As [`crate::backend::Request::Edit`], answered with the [`WorkingEvent::revision`] that shows it. Only the own cue
    /// and what is in it can be edited; undo and redo go through its edits.
    Edit(Box<EditOp>, Reply),
    /// As [`crate::backend::Request::EditInRun`].
    EditInRun(Box<EditOp>, u64, Reply),
    /// The cue while a value is dragged: a preview of it follows.
    LiveCue(Box<Cue>),
    /// Previews a cue of the copy from its start, or stops that.
    Preview(CueId),
    /// As [`crate::backend::Request::PreviewAt`].
    PreviewAt(CueId, f64, Option<f64>),
    /// Ends it. Files may have to be copied first; if it cannot be done, the copy stays as it is.
    Done(Reply<WorkingDone>),
    /// Ends it without a trace.
    Cancel,
}

/// What came of [`WorkingRequest::Done`].
#[derive(Clone, Debug)]
pub enum WorkingDone {
    /// For the dialog that has the draft.
    Draft(Box<WorkingDraft>),
    /// It is in the show, as of this revision of its view.
    Written(u64),
}

#[derive(Clone, Debug)]
pub struct WorkingDraft {
    pub own: Cue,
    /// To be kept with the draft in place of what it had.
    pub brought: Brought,
    /// What is wrong with the cue, as the music cue's problems have it ([`Problem::OwnCue`]).
    pub problems: Vec<Problem>,
}

/// The working copy as it is now, or that it is over.
#[derive(Clone, Debug)]
pub struct WorkingEvent {
    pub id: WorkingId,
    /// Counts these events, apart from those of the show.
    pub revision: u64,
    pub shown: Result<Box<WorkingView>, WorkingEnd>,
}

#[derive(Clone, Debug)]
pub struct WorkingView {
    /// The show with the copy in it. Whether it is `dirty` and can undo or redo is said of the copy.
    pub view: Box<ShowView>,
    /// The cue with the trigger.
    pub host: CueId,
    pub trigger: TriggerId,
    /// Where the trigger is.
    pub at: MarkPlace,
    /// The cue that is edited.
    pub own: CueId,
    /// It was made for the trigger when this was opened.
    pub is_new: bool,
    /// "Done" copies its files; nothing can be edited meanwhile.
    pub applying: bool,
}

/// Why a working copy is over.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorkingEnd {
    /// By "Done" or "Cancel", or as another one was opened.
    Closed,
    /// The cue with the trigger, or the trigger, is no longer in the show.
    CueGone,
    /// Another show was opened, or none is open.
    ShowGone,
}

/// Where a new own cue goes.
#[derive(Clone, Copy)]
pub(super) struct TriggerPlace {
    host: CueId,
    trigger: TriggerId,
}

/// The cue at one point of its history, with what only the presets used until then have brought.
#[derive(Clone, PartialEq)]
struct Version {
    own: Cue,
    devices: Vec<NetDevice>,
    templates: Vec<(String, DeviceTemplateRef)>,
}

pub(super) struct WorkingCopy {
    id: WorkingId,
    host: CueId,
    trigger: TriggerId,
    /// The host as its dialog has it; `None`: the show's counts.
    draft: Option<Box<Cue>>,
    picks: Picks,
    is_new: bool,
    /// As it was opened.
    opened: Version,
    now: Version,
    undo: Vec<Version>,
    redo: Vec<Version>,
    /// Counts the changes, for [`LastRun`].
    changes: u64,
    last_run: Option<LastRun>,
    /// As the session's.
    auto_normalize: HashSet<CueId>,
    pub(super) unseen_offsets: HashSet<CueId>,
    /// The show with the copy in it, and the revision of the show it was made from.
    show: Show,
    made_from: u64,
    issues: Vec<MediaIssue>,
    applying: bool,
}

impl WorkingCopy {
    /// The show with the copy in it.
    pub(super) fn show(&self) -> &Show {
        &self.show
    }

    /// The show `real` with the copy in it; `None` if it has no place there any more.
    fn compose(&self, real: &Show) -> Option<Show> {
        let mut show = real.clone();
        let host = put_host(&mut show, self.host, self.draft.as_deref())?;
        host.trigger_mut(self.trigger)?.starts = Some(CueStart::Own(Box::new(self.now.own.clone())));
        add_devices(&mut show, &self.now.devices, &self.now.templates);
        Some(show)
    }

    /// Takes what `edited` has of the copy; `real`: the open show.
    fn version(&self, edited: &Show, real: &Show) -> Option<Version> {
        let own = own_cue(edited, self.host, self.trigger)?.clone();
        Some(Version { own, ..brought_in(edited, real, &self.now) })
    }

    fn versions_mut(&mut self) -> impl Iterator<Item = &mut Version> {
        [&mut self.opened, &mut self.now].into_iter().chain(&mut self.undo).chain(&mut self.redo)
    }

    /// Changes the cues in it, at each point of the history and in the draft around it.
    fn change_all(&mut self, change: &mut dyn FnMut(&mut Cue)) {
        self.versions_mut().for_each(|version| change(&mut version.own));
        self.draft.iter_mut().for_each(|draft| change(draft));
    }

    /// All cues that it has now or an undo or redo brings back, with those of the draft.
    fn cues(&self) -> impl Iterator<Item = &Cue> {
        let versions = [&self.opened, &self.now].into_iter().chain(&self.undo).chain(&self.redo);
        versions.map(|version| &version.own).chain(self.draft.as_deref())
    }

    fn is_changed(&self) -> bool {
        self.is_new || self.now != self.opened
    }

    /// A step of the history; `joins`: it belongs to the last one.
    fn step(&mut self, version: Version, joins: bool) {
        let before = std::mem::replace(&mut self.now, version);
        if !joins {
            self.undo.push(before);
            if self.undo.len() > UNDO_LIMIT {
                self.undo.remove(0);
            }
        }
        self.redo.clear();
        self.changes += 1;
    }

    fn step_back(&mut self, redo: bool) {
        let (from, to) = match redo {
            false => (&mut self.undo, &mut self.redo),
            true => (&mut self.redo, &mut self.undo),
        };
        if let Some(version) = from.pop() {
            to.push(std::mem::replace(&mut self.now, version));
            self.changes += 1;
        }
    }

    fn brought(&self) -> Brought {
        let Version { devices, templates, .. } = self.now.clone();
        Brought { picks: self.picks.clone(), devices, templates, normalize: self.auto_normalize.clone() }
    }
}

/// Puts the draft of the cue `id`, if there is one, into the show. It has no link there, so that it is changed alone and
/// takes nothing from the cues it is linked with.
fn put_host<'a>(show: &'a mut Show, id: CueId, draft: Option<&Cue>) -> Option<&'a mut Cue> {
    let host = show.cue_mut(id)?;
    if let Some(draft) = draft {
        host.clone_from(draft);
    }
    host.link = None;
    Some(host)
}

fn own_cue(show: &Show, host: CueId, trigger: TriggerId) -> Option<&Cue> {
    show.cue(host)?.trigger(trigger)?.1.own_cue()
}

/// The devices and templates that `edited` has and the open show `real` does not, after `before`.
fn brought_in(edited: &Show, real: &Show, before: &Version) -> Version {
    let in_show = |id: &str| real.devices.iter().find(|device| device.id == id);
    // One whose id the show has given to another meanwhile is not in `edited`; it gets a new one in the end.
    let hidden = before.devices.iter().filter(|device| in_show(&device.id).is_some());
    let devices = hidden.chain(edited.devices.iter().filter(|device| in_show(&device.id).is_none())).cloned();
    let template = |device: &NetDevice| {
        in_show(&device.id).filter(|known| known.template.is_none())?;
        Some((device.id.clone(), device.template.clone()?))
    };
    let templates = edited.devices.iter().filter_map(template).collect();
    Version { own: before.own.clone(), devices: devices.collect(), templates }
}

impl Session {
    /// Opens a working copy in place of the one there is; `None` if no cue was made for it (a file that is left out).
    pub(crate) fn open_working(
        &mut self,
        open: OpenWorking,
        notices: &mut Vec<Notice>,
    ) -> Result<Option<WorkingId>, Error> {
        let OpenWorking { host, trigger, make, brought } = open;
        if self.working.as_ref().is_some_and(|copy| copy.applying) {
            return Err(AppError::WorkingCopyBusy.into());
        }
        let (host, draft) = match host {
            WorkingHost::Draft(cue) => (cue.id, Some(cue)),
            WorkingHost::Show(id) => (id, None),
        };
        let real = self.editor.show();
        if real.own_place(host).is_some() {
            return Err(AppError::OnlyOwnCue.into());
        }
        let mut show = real.clone();
        put_host(&mut show, host, draft.as_deref()).ok_or(ShowError::CueNotFound)?;
        add_devices(&mut show, &brought.devices, &brought.templates);
        let (_, found) =
            show.cue(host).and_then(|cue| cue.trigger(trigger)).ok_or(AppError::WorkingCopyGone)?;
        let own = match (&make, found.own_cue()) {
            (Some(_), _) => Cue::new(CueKind::Group(Default::default())),
            (None, Some(own)) => own.clone(),
            (None, None) => return Err(AppError::WorkingCopyGone.into()),
        };
        let opened = Version { own, devices: brought.devices, templates: brought.templates };
        let mut copy = WorkingCopy {
            id: WorkingId::unique(),
            host,
            trigger,
            draft,
            picks: brought.picks,
            is_new: make.is_some(),
            now: opened.clone(),
            opened,
            undo: Vec::new(),
            redo: Vec::new(),
            changes: 0,
            last_run: None,
            auto_normalize: brought.normalize,
            unseen_offsets: HashSet::new(),
            show,
            made_from: self.editor.revision(),
            issues: Vec::new(),
            applying: false,
        };
        if let Some(op) = make {
            if self.settings.show_mode {
                return Err(AppError::ShowModeLocked.into());
            }
            if !op.makes_own_cue() && !matches!(*op, EditOp::AddWait { .. }) {
                return Err(AppError::OnlyOwnCue.into());
            }
            let place = NewPlace::Trigger(TriggerPlace { host, trigger });
            let made = self.on_copy(&mut copy, notices, |session, notices| {
                session.new_place = Some(place);
                let changed = session.apply(*op, notices)?;
                // (Nothing was placed, as from an empty clipboard.)
                Ok(changed && session.editor.can_undo())
            })?;
            let (true, edited) = made else { return Ok(None) };
            copy.now = copy.version(&edited, self.editor.show()).ok_or(AppError::OnlyOwnCue)?;
            copy.opened = copy.now.clone();
        }
        self.end_working(WorkingEnd::Closed);
        let id = copy.id;
        self.working = Some(copy);
        self.working_changed();
        Ok(Some(id))
    }

    pub(crate) fn working_id(&self) -> Option<WorkingId> {
        self.working.as_ref().map(|copy| copy.id)
    }

    /// Runs `run` with the show as the copy has it in place of the open one, which it cannot reach; returns what became of
    /// it as well.
    fn on_copy<R>(
        &mut self,
        copy: &mut WorkingCopy,
        notices: &mut Vec<Notice>,
        run: impl FnOnce(&mut Self, &mut Vec<Notice>) -> Result<R, Error>,
    ) -> Result<(R, Show), Error> {
        let real = std::mem::replace(&mut self.editor, Editor::new(copy.show.clone()));
        std::mem::swap(&mut self.auto_normalize, &mut copy.auto_normalize);
        std::mem::swap(&mut self.unseen_offsets, &mut copy.unseen_offsets);
        // (With those before, which a cue that is copied takes along.)
        self.picks = Some(copy.picks.clone());
        let mut told = Vec::new();
        // The show has to come back whatever happens.
        let done = catch_unwind(AssertUnwindSafe(|| run(self, &mut told)));
        let edited = std::mem::replace(&mut self.editor, real);
        std::mem::swap(&mut self.auto_normalize, &mut copy.auto_normalize);
        std::mem::swap(&mut self.unseen_offsets, &mut copy.unseen_offsets);
        let picks = self.picks.take().unwrap_or_default();
        self.new_place = None;
        let done = done.unwrap_or_else(|panic| resume_unwind(panic))?;
        copy.picks = picks;
        // Devices are told of when they come into the show.
        told.retain(|notice| !matches!(notice, Notice::LibraryDeviceAdded { .. }));
        notices.append(&mut told);
        Ok((done, edited.show().clone()))
    }

    /// The copy `id`, in line with the show, out of its place: whoever takes it puts it back.
    fn take_working(&mut self, id: WorkingId) -> Result<WorkingCopy, Error> {
        self.follow_show();
        self.working.take_if(|copy| copy.id == id).ok_or(AppError::WorkingCopyGone.into())
    }

    /// Edits the working copy `id`; `run` as in [`Session::edit_in_run`].
    pub(crate) fn edit_working(
        &mut self,
        id: WorkingId,
        op: EditOp,
        run: Option<u64>,
        notices: &mut Vec<Notice>,
    ) -> Result<(), Error> {
        if self.settings.show_mode {
            return Err(AppError::ShowModeLocked.into());
        }
        let mut copy = self.take_working(id)?;
        let done = self.edit_copy(&mut copy, op, run, notices);
        self.working = Some(copy);
        done?;
        self.working_changed();
        Ok(())
    }

    fn edit_copy(
        &mut self,
        copy: &mut WorkingCopy,
        op: EditOp,
        run: Option<u64>,
        notices: &mut Vec<Notice>,
    ) -> Result<(), Error> {
        if copy.applying {
            return Err(AppError::WorkingCopyBusy.into());
        }
        check_op(&op, &copy.now.own)?;
        if let EditOp::Undo | EditOp::Redo = op {
            copy.step_back(matches!(op, EditOp::Redo));
            return Ok(());
        }
        let mut this = run.map(|run| LastRun::of(run, &op, copy.changes));
        let ((), edited) =
            self.on_copy(copy, notices, |session, notices| session.apply(op, notices).map(drop))?;
        // (None: it has become something a trigger cannot have, a scene marker.)
        let version = copy.version(&edited, self.editor.show()).ok_or(AppError::SceneMainOnly)?;
        if version == copy.now {
            return Ok(());
        }
        let joins = this.is_some() && copy.last_run == this;
        copy.step(version, joins);
        if let Some(this) = &mut this {
            this.revision = copy.changes;
        }
        copy.last_run = this;
        Ok(())
    }

    /// Brings what is made of the copy in line with it after a change.
    fn working_changed(&mut self) {
        self.normalize_working();
        if let Some(copy) = &mut self.working {
            // (Its place is there, as the show has not changed.)
            copy.show = copy.compose(self.editor.show()).unwrap_or_else(|| copy.show.clone());
            jq_show::with_inner([&copy.now.own]).into_iter().for_each(|cue| self.runner.edit_previewed(cue));
        }
        self.refresh_media(false);
    }

    /// Brings the copy in line with the show if that has changed; it is over if it has no place there any more.
    pub(super) fn follow_show(&mut self) {
        let revision = self.editor.revision();
        let Some(copy) = self.working.as_mut().filter(|copy| copy.made_from != revision) else { return };
        match copy.compose(self.editor.show()) {
            Some(show) => (copy.show, copy.made_from) = (show, revision),
            None => self.end_working(WorkingEnd::CueGone),
        }
    }

    /// The cues of the working copy, also those that an undo there brings back.
    pub(super) fn working_cues(&self) -> impl Iterator<Item = &Cue> {
        self.working.iter().flat_map(WorkingCopy::cues)
    }

    /// Does `change` to all of them.
    pub(super) fn change_working(&mut self, mut change: impl FnMut(&mut Cue)) {
        if let Some(copy) = &mut self.working {
            copy.change_all(&mut change);
            if let Some(show) = copy.compose(self.editor.show()) {
                copy.show = show;
            }
        }
    }

    /// Finds out anew which files are missing, of the show and the copy. Returns whether anything is new of the copy's.
    pub(super) fn find_issues(&mut self) -> bool {
        self.issues = paths::media_issues(self.editor.show(), &self.states);
        let Some(copy) = &mut self.working else { return false };
        let issues = paths::media_issues(&copy.show, &self.states);
        let is_new = copy.issues != issues;
        copy.issues = issues;
        is_new
    }

    /// [`Session::run_auto_normalize`] for the copy. Returns whether it changed.
    pub(super) fn normalize_working(&mut self) -> bool {
        let Some(copy) = self.working.as_ref().filter(|_| !self.settings.show_mode) else { return false };
        // (Others are of the draft around it, which the show normalizes once it has them.)
        let is_own = |id: &CueId| copy.now.own.holds(*id);
        let ids: Vec<CueId> = copy.auto_normalize.iter().copied().filter(is_own).collect();
        if ids.is_empty() {
            return false;
        }
        let Some(show) = copy.compose(self.editor.show()) else { return false };
        let (changes, _) = normalization(&show, &ids, true, |file| self.file_offset(file));
        let media = &self.media;
        let waits = |id: &CueId| {
            let files = show.cue(*id).map(Cue::media_files).unwrap_or_default();
            files.iter().any(|file| media.get(*file).is_none_or(|file| file.probing || file.measuring))
        };
        let done: Vec<CueId> = ids.into_iter().filter(|id| !waits(id)).collect();
        let Some(copy) = &mut self.working else { return false };
        copy.auto_normalize.retain(|id| !done.contains(id));
        if changes.is_empty() {
            return false;
        }
        // As if the cue had come with it: at each point of the history, and never a step.
        copy.versions_mut().for_each(|version| {
            version.own.visit_mut(&mut |cue| {
                let id = cue.id;
                for (_, file, db) in changes.iter().filter(|(of, ..)| *of == id) {
                    set_cue_offset(cue, file, *db, true);
                }
            });
        });
        copy.unseen_offsets.extend(changes.iter().map(|(id, ..)| *id));
        if let Some(show) = copy.compose(self.editor.show()) {
            copy.show = show;
        }
        true
    }

    /// The own cue is dragged: only a preview of it follows.
    pub(crate) fn live_working(&mut self, id: WorkingId, cue: &Cue) {
        let is_own = |copy: &WorkingCopy| copy.id == id && !copy.applying && copy.now.own.holds(cue.id);
        if !self.settings.show_mode && self.working.as_ref().is_some_and(is_own) {
            self.runner.edit_previewed(cue);
        }
    }

    /// Previews a cue of the copy, `from` a position to an end or as [`jq_core::Action::Preview`] does.
    pub(crate) fn preview_working(&mut self, id: WorkingId, cue: CueId, from: Option<(f64, Option<f64>)>) {
        self.follow_show();
        let copy = self.working.as_ref().filter(|copy| copy.id == id && copy.now.own.holds(cue));
        let Some(cue) = copy.and_then(|copy| copy.show.cue(cue)).cloned() else { return };
        match from {
            Some((at, until)) => self.runner.preview_cue_at(cue, at, until),
            None => self.runner.preview_cue(cue),
        }
    }

    /// What "Done" of the copy `id` comes to. One of a draft is over with it.
    pub(crate) fn finish_working(&mut self, id: WorkingId) -> Result<Finished, Error> {
        if self.settings.show_mode {
            return Err(AppError::ShowModeLocked.into());
        }
        let copy = self.take_working(id)?;
        let (applying, host) = (copy.applying, copy.host);
        let finished = match (copy.draft.is_some(), copy.is_changed()) {
            (true, _) => {
                let of = Looked { show: &copy.show, issues: &copy.issues };
                let at = copy.show.cue(copy.host).and_then(|host| host.trigger(copy.trigger));
                let at = at.map_or(MarkPlace { item: None, at: 0.0 }, |(at, _)| at);
                let problems = self.own_problems(of, at, &copy.now.own);
                let own = copy.now.own.clone();
                Finished::Draft(Box::new(WorkingDraft { own, brought: copy.brought(), problems }))
            }
            (false, false) => Finished::Unchanged,
            (false, true) => {
                let WorkingCopy { host, trigger, .. } = copy;
                let own = Box::new(copy.now.own.clone());
                Finished::Write(Write::Own { host, trigger, own, working: id }, copy.brought())
            }
        };
        self.working = Some(copy);
        if applying {
            return Err(AppError::WorkingCopyBusy.into());
        }
        if let Finished::Draft(draft) = &finished {
            // Nothing else here knows of it from now on.
            let files = draft.own.with_own().into_iter().flat_map(Cue::media_files).cloned();
            self.drafts.entry(host).or_default().extend(files);
        }
        if !matches!(finished, Finished::Write(..)) {
            self.close_working(id);
            self.refresh_media(false);
        }
        Ok(finished)
    }

    /// The dialog with the draft of the cue `host` has closed: what only that used is in use no more.
    pub(crate) fn draft_over(&mut self, host: CueId) {
        self.drafts.remove(&host);
    }

    /// Drops the copy `id` and all that came of it.
    pub(crate) fn cancel_working(&mut self, id: WorkingId) {
        if self.working_id() == Some(id) {
            self.end_working(WorkingEnd::Closed);
            self.refresh_media(false);
        }
    }

    /// The copy `id` has come into the show or its draft.
    pub(super) fn close_working(&mut self, id: WorkingId) {
        if self.working_id() == Some(id) {
            self.end_working(WorkingEnd::Closed);
        }
    }

    fn end_working(&mut self, end: WorkingEnd) {
        let Some(copy) = self.working.take() else { return };
        self.working_end = Some((copy.id, end));
        self.runner.stop_previewed_draft();
        self.stop_bringing_own(copy.id);
    }

    /// Why the copy `id`, which was there, is over.
    pub(crate) fn working_end(&self, id: WorkingId) -> Option<WorkingEnd> {
        self.working_end.filter(|(ended, _)| *ended == id).map(|(_, end)| end)
    }

    /// Whether "Done" of the copy `id` is under way.
    pub(super) fn mark_applying(&mut self, id: Option<WorkingId>, applying: bool) {
        if let Some(copy) = self.working.as_mut().filter(|copy| Some(copy.id) == id) {
            copy.applying = applying;
        }
    }

    /// The copy as it is shown now, in line with the show.
    pub(crate) fn working_view(&mut self) -> Option<WorkingView> {
        self.follow_show();
        let copy = self.working.as_ref()?;
        let mut view = self.view_of(Looked { show: &copy.show, issues: &copy.issues });
        (view.dirty, view.can_undo, view.can_redo) =
            (copy.is_changed(), !copy.undo.is_empty(), !copy.redo.is_empty());
        let (at, _) = copy.show.cue(copy.host)?.trigger(copy.trigger)?;
        Some(WorkingView {
            view: Box::new(view),
            host: copy.host,
            trigger: copy.trigger,
            at,
            own: copy.now.own.id,
            is_new: copy.is_new,
            applying: copy.applying,
        })
    }

    /// Has the copy find the files that `place` keeps apart as the show does ([`bring_inside`]).
    pub(super) fn bring_working_inside(&mut self, place: &jq_show::MediaPlace) {
        self.change_working(|cue| bring_inside(cue, place));
    }

    /// Makes the one new cue the own one of a trigger, with `also` applied in the same undo step.
    pub(super) fn place_on_trigger(
        &mut self,
        place: TriggerPlace,
        cues: Vec<Cue>,
        also: impl FnOnce(&mut Show),
    ) -> Result<(), Error> {
        let [mut cue] = <[Cue; 1]>::try_from(cues).map_err(|_| AppError::OneOwnCue)?;
        if cue.is_scene() {
            return Err(AppError::SceneMainOnly.into());
        }
        // As on a button: each time the trigger is passed the cue is heard.
        if cue.has_voice() && cue.second_trigger == SecondTrigger::Ignore {
            cue.second_trigger = SecondTrigger::Restart;
        }
        self.editor.change(|show| {
            let host = show.cue_mut(place.host);
            if let Some(trigger) = host.and_then(|host| host.trigger_mut(place.trigger)) {
                trigger.starts = Some(CueStart::Own(Box::new(cue)));
            }
            also(show);
        });
        Ok(())
    }
}

/// See [`Session::finish_working`].
pub(crate) enum Finished {
    Draft(Box<WorkingDraft>),
    /// It has to come into the show ([`Session::bring`]).
    Write(Write, Brought),
    /// The show has it like that already.
    Unchanged,
}

/// Whether `op` edits nothing but the cue `own` and what is in it.
fn check_op(op: &EditOp, own: &Cue) -> Result<(), Error> {
    let elsewhere = || Err(AppError::OnlyOwnCue.into());
    let within = |ids: &[CueId]| match ids.iter().all(|id| own.holds(*id)) {
        true => Ok(()),
        false => elsewhere(),
    };
    // It belongs to its trigger; what is in it can go anywhere in it.
    let inside = |ids: &[CueId]| match ids.contains(&own.id) {
        true => Err(ShowError::OwnCueStays.into()),
        false => within(ids),
    };
    let into = |group: &Option<CueId>| group.map_or_else(elsewhere, |group| within(&[group]));
    match op {
        EditOp::UpdateCue { cue } => within(&[cue.id]),
        EditOp::UpdateCues { cues } => within(&cues.iter().map(|cue| cue.id).collect::<Vec<_>>()),
        EditOp::SetFlags { flags } => within(&flags.iter().map(|(id, _)| *id).collect::<Vec<_>>()),
        EditOp::AddToPlaylist { id, .. }
        | EditOp::SetFile { id, .. }
        | EditOp::SetPresetParams { id, .. }
        | EditOp::SavePreset { id, .. } => within(&[*id]),
        EditOp::SetCueType { ids, .. }
        | EditOp::ResetToPreset { ids, .. }
        | EditOp::DetachPreset { ids }
        | EditOp::Normalize { ids }
        | EditOp::Nudge { cues: ids, .. }
        | EditOp::Copy { ids } => within(ids),
        EditOp::Delete { ids }
        | EditOp::Cut { ids }
        | EditOp::Move { ids, .. }
        | EditOp::Group { ids }
        | EditOp::Ungroup { ids }
        | EditOp::PasteReplace { ids, .. } => inside(ids),
        EditOp::Duplicate { id, .. } => inside(&[*id]),
        EditOp::Paste { after, .. } => after.map_or_else(elsewhere, |after| inside(&[after])),
        EditOp::MoveInto { ids, group, .. } => inside(ids).and_then(|()| into(group)),
        EditOp::DuplicateInto { ids, group, .. } => within(ids).and_then(|()| into(group)),
        EditOp::AddSounds { group, .. }
        | EditOp::AddControl { group, .. }
        | EditOp::AddPreset { group, .. }
        | EditOp::AddOsc { group, .. }
        | EditOp::AddMidi { group, .. }
        | EditOp::AddPlaylist { group, .. }
        | EditOp::AddWait { group, .. }
        | EditOp::AddPlaceholder { group, .. }
        | EditOp::AddLive { group, .. }
        | EditOp::AddTimecode { group, .. }
        | EditOp::AddGoto { group, .. }
        | EditOp::PasteInto { group, .. }
        | EditOp::AddGroup { group, .. } => into(group),
        EditOp::RelinkFile { old_path, .. } => match own.media_files().contains(&old_path) {
            true => Ok(()),
            false => Err(AppError::FileUnused.into()),
        },
        EditOp::Undo | EditOp::Redo => Ok(()),
        EditOp::Board(_)
        | EditOp::SetStopwatches { .. }
        | EditOp::SetDevices { .. }
        | EditOp::SetBusses { .. }
        | EditOp::SetInputs { .. }
        | EditOp::SetBusLevel { .. }
        | EditOp::SetBusEffects { .. }
        | EditOp::SetBusEffectOff { .. }
        | EditOp::AddScene { .. }
        | EditOp::SetExclusive { .. }
        | EditOp::SetNumbering { .. }
        | EditOp::SetTimecodeRate { .. }
        | EditOp::SetNormalization { .. }
        | EditOp::SetLevelLimits { .. }
        | EditOp::LockShowMode { .. }
        | EditOp::RevertToSaved
        | EditOp::LinkCues { .. }
        | EditOp::UnlinkCues { .. }
        | EditOp::Relink { .. }
        | EditOp::Renumber => elsewhere(),
    }
}
