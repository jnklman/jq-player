//! The big, zoomable waveform of one sound cue or playlist item, for setting start, end, fades, vamps and marks by ear,
//! and for arranging the parts of its file it plays: the preview plays the draft from any position, a section or part of
//! it, and around a vamp's loop point.
//!
//! What changes the cue as a whole and what changes one thing in it are apart: at the top the player and the zoom
//! ([`transport`]), then the timeline with a lane for each kind of thing ([`Timeline`]), under it at the left always the
//! cue as a whole ([`cue`]) and at the right what is selected on the timeline with its times and what can be done with it
//! ([`selection`]). A section dragged across the waveform becomes a vamp or a part, or is silenced or removed.
//!
//! Edits stay in the dialog's draft until "Done" applies them as one undo step (`Request::UpdateCue`), with the own cues that
//! triggers got ([`crate::own_cues`]): files of those are copied first, while all stays open and locked. Meanwhile undo and redo
//! step through the draft ([`DraftHistory`]) and Space works the player instead of GO (where GO does not win:
//! `crate::keys`). I, O, M and T set the start, the end, a mark to jump to and a trigger where it plays or the cursor is; S splits the part there,
//! V makes a vamp of the selected section or part, Delete removes what is selected, Ctrl+D and Alt+Left/Right copy and
//! move the selected part. Before "Done" notes say which position cues now land elsewhere in the cue and which fades
//! shifted by hand lie inside a vamp. A cue deleted meanwhile closes it; closing it stops the cue's preview. In show mode
//! nothing can be changed, but the cue can be played and what is in it selected.
//!
//! A playlist item has triggers, but no vamps, marks to jump to, end fade or curve of its own; a fade changed here becomes the
//! item's own. The dialog closes when another item comes to its place.

mod cue;
mod marks;
mod selection;
mod transport;

use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::component::Disableable;
use gpui_kit::prelude::*;
use gpui_kit::{
    App, ClickEvent, Context, DismissEvent, Div, Entity, EventEmitter, FocusHandle, Render, ScrollHandle,
    SharedString, Stateful, Subscription, TestSupportExt, WeakEntity, Window, div, px, rgb,
};
use jq_backend::backend::Request;
use jq_backend::session::{Brought, Problem};
use jq_core::Action;
use jq_show::parts::moved_position_cues;
use jq_show::paths::file_name;
use jq_show::{Cue, CueId, CueKind, Mark, Material, Remap, Repeat, SoundCue, Vamp, round_ms, sort_marks};

use super::edit::{Draft, edit_footer_status, leave, step_buttons};
use crate::assets::Icon;
use crate::cue::{cue_label, rate_label};
use crate::draft_history::DraftHistory;
use crate::i18n::t;
use crate::keys::PlayerKey;
use crate::store::Store;
use crate::theme::{color, radius, space};
use crate::timecode::Scale;
use crate::triggers::TriggerLooks;
use crate::waveform::parts::{self as part_edit, bounds, part_at};
use crate::waveform::peaks::{Peaks, audible_range};
use crate::waveform::selection::Selection;
use crate::waveform::timeline::{SectionAction, Shown, Timeline, TimelineEvent};
use crate::waveform::{Edge, Handle, Times, drag_handle, trim_times};
use crate::widgets::{
    DialogHost, DialogView, HoverBar, NumberField, NumberSpec, Tip, TipExt, closer, commit_typing,
    destructive, dialog_body_filled, dialog_header_with, field, filled, hint, icon, outline, step_run,
    tall_dialog_box,
};

/// "Last 5 s" plays from this many seconds before the end.
const END_LEAD: f64 = 5.0;
/// "Play the join" plays from this many seconds before the selected part's start to as many after it.
const JOIN_LEAD: f64 = 2.0;
/// A vamp's "Play the loop point" plays this many seconds up to its end, the jump back and as many from its start.
const LOOP_LEAD: f64 = 2.0;
/// The dialog's width.
const WIDTH: f32 = 1280.0;
/// The dialog's height, at most the window less 32 px.
const HEIGHT: f32 = 820.0;
/// Height of the cards under the timeline, and the width of the cue's.
const CARDS: f32 = 254.0;
const CUE_CARD: f32 = 460.0;

pub struct WaveformDialog {
    pub(super) store: Entity<Store>,
    host: WeakEntity<DialogHost>,
    cue: CueId,
    /// The playlist's item it shows, by its place, with its file when the dialog opened; `None` for a sound cue.
    item: Option<(usize, String)>,
    /// The cue's values when the dialog opened, and the edited ones.
    initial: Times,
    draft: Times,
    history: DraftHistory<Times>,
    timeline: Entity<Timeline>,
    /// What the own cues in the draft bring into the show, as the last of them said.
    brought: Brought,
    /// Own cues that came into the draft, with what is wrong with them.
    told: Vec<(Cue, Vec<Problem>)>,
    /// The draft was given away for an own cue: the show thread keeps the files of that until it hears that the draft is over.
    drafted: Rc<Cell<bool>>,
    saving: bool,
    trimming: bool,
    /// The dialog itself, which has the focus first.
    focus: FocusHandle,
    close: FocusHandle,
    scroll: ScrollHandle,
    bar: HoverBar,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<DismissEvent> for WaveformDialog {}

/// What the dialog shows of `cue`: the sound cue, or its playlist's item at place `item` as a sound cue (with the
/// playlist's settings and its own).
fn subject(cue: &Cue, item: Option<usize>) -> Option<SoundCue> {
    match (&cue.kind, item) {
        (CueKind::Sound(sound), None) => Some(sound.clone()),
        (CueKind::Playlist(playlist), Some(index)) => playlist.item(index),
        _ => None,
    }
}

/// Whether the waveform dialog can show `cue`: a sound cue whose file is there.
pub fn can_open(store: &Store, cue: CueId) -> bool {
    let Some(show) = store.show.as_ref() else {
        return false;
    };
    let Some(cue) = show.cue(cue) else {
        return false;
    };
    if subject(cue, None).is_none() || cue.is_placeholder() {
        return false;
    }
    show.view.cue_info.get(&cue.id).is_none_or(|info| !info.missing && !info.importing)
}

/// Whether the waveform dialog can show item `item` (by its place) of playlist `cue`: one whose file is there.
pub fn can_open_item(store: &Store, cue: CueId, item: usize) -> bool {
    let Some(show) = store.show.as_ref() else {
        return false;
    };
    let Some(sound) = show.cue(cue).and_then(|cue| subject(cue, Some(item))) else {
        return false;
    };
    let importing = store.state.imports.iter().any(|import| import.file == sound.file);
    let missing = show.view.cue_info.get(&cue).and_then(|info| info.missing_items.get(item).copied());
    !sound.is_placeholder() && !importing && missing != Some(true)
}

impl WaveformDialog {
    /// The dialog on sound cue `cue`, or on its item at place `item` if it is a playlist.
    pub fn new(
        store: Entity<Store>,
        host: WeakEntity<DialogHost>,
        cue: CueId,
        item: Option<usize>,
        cx: &mut Context<Self>,
    ) -> Self {
        let shown =
            store.read(cx).show.as_ref().and_then(|show| show.cue(cue)).and_then(|cue| subject(cue, item));
        let item =
            item.map(|index| (index, shown.as_ref().map(|sound| sound.file.clone()).unwrap_or_default()));
        let initial = Times::of(&shown.unwrap_or_else(SoundCue::placeholder));
        let timeline = cx.new(Timeline::new);
        let subscriptions = vec![
            // A cue deleted meanwhile (undo, another edit) closes the dialog, and so does another item at its place.
            cx.observe(&store, move |this, store, cx| {
                let gone = store.read(cx).show.as_ref().and_then(|show| show.cue(this.cue)).is_none_or(
                    |cue| match (subject(cue, this.index()), &this.item) {
                        (None, _) => true,
                        (Some(sound), Some((_, file))) => sound.file != *file,
                        (Some(_), None) => false,
                    },
                );
                if gone {
                    cx.emit(DismissEvent);
                }
                cx.notify();
            }),
            cx.observe(&timeline, |_, _, cx| cx.notify()),
            cx.subscribe(&timeline, |this, _, event: &TimelineEvent, cx| match event {
                TimelineEvent::Commit(times) => this.commit((**times).clone(), cx),
                TimelineEvent::Scrub(secs) => {
                    if this.preview(cx).is_some() {
                        this.play_from(*secs, cx);
                    }
                }
                TimelineEvent::Section(action) => match action {
                    SectionAction::Vamp => this.make_vamp(cx),
                    SectionAction::Play => this.play_selection(cx),
                    SectionAction::Loop => this.try_loop(cx),
                },
            }),
            // Closing it stops its preview.
            cx.on_release(move |this, cx| {
                let store = this.store.read(cx);
                if store.state.preview.as_ref().is_some_and(|preview| preview.cue == this.cue) {
                    store.act(Action::StopPreview);
                }
                if this.saving {
                    store.post(Request::StopUpdate(this.cue));
                }
                if this.drafted.get() {
                    store.post(Request::DraftOver(this.cue));
                }
            }),
        ];
        Self {
            store,
            host,
            cue,
            item,
            draft: initial.clone(),
            initial,
            history: DraftHistory::default(),
            timeline,
            brought: Brought::default(),
            told: Vec::new(),
            drafted: Rc::default(),
            saving: false,
            trimming: false,
            focus: cx.focus_handle(),
            close: cx.focus_handle(),
            scroll: ScrollHandle::new(),
            bar: HoverBar::default(),
            _subscriptions: subscriptions,
        }
    }

    /// Nothing can be changed: in show mode, or while "Done" is on its way.
    fn locked(&self, cx: &App) -> bool {
        self.saving || self.store.read(cx).locked()
    }

    /// The place of the playlist item it shows; `None` for a sound cue.
    fn index(&self) -> Option<usize> {
        self.item.as_ref().map(|(index, _)| *index)
    }

    /// How often the playlist of the item it shows plays all of them; `None` for a sound cue.
    fn item_repeats(&self, cx: &App) -> Option<Repeat> {
        self.index()?;
        match &self.store.read(cx).show.as_ref()?.cue(self.cue)?.kind {
            CueKind::Playlist(playlist) => Some(playlist.repeats()),
            _ => None,
        }
    }

    /// What it shows as the show has it now: the sound cue, or the item as a sound cue.
    fn current(&self, cx: &App) -> Option<SoundCue> {
        subject(self.store.read(cx).show.as_ref()?.cue(self.cue)?, self.index())
    }

    fn draft_state(&self, cx: &App) -> Draft {
        let locked = self.store.read(cx).locked();
        Draft {
            dirty: !locked && self.draft != self.initial,
            valid: true,
            locked,
            saving: self.saving,
            stays: false,
        }
    }

    fn preview_set(&self, cx: &App) -> bool {
        self.store.read(cx).show.as_ref().is_some_and(|show| show.view.settings.preview_enabled())
    }

    /// The cue's preview, if it runs.
    fn preview(&self, cx: &App) -> Option<crate::model::Preview> {
        self.store.read(cx).state.preview.clone().filter(|preview| preview.cue == self.cue)
    }

    /// What the times show: the dragged copy while a handle moves, else the draft.
    fn shown(&self, cx: &App) -> Times {
        self.timeline.read(cx).dragged().cloned().unwrap_or_else(|| self.draft.clone())
    }

    /// Where the preview plays, else the cursor (what the position buttons take).
    fn here(&self, cx: &App) -> Option<f64> {
        match self.preview(cx).filter(|preview| preview.playing) {
            Some(preview) => Some(round_ms(preview.position)),
            None => self.timeline.read(cx).cursor(),
        }
    }

    /// Into the draft only; "Done" sends it.
    fn commit(&mut self, next: Times, cx: &mut Context<Self>) {
        self.commit_moved(next, None, cx);
    }

    /// Into the draft, which moved the cue's positions by `remap`. The first parts bring up the source file's lane: who
    /// cuts a file goes on working with it.
    fn commit_moved(&mut self, next: Times, remap: Option<&Remap>, cx: &mut Context<Self>) {
        if self.locked(cx) {
            return;
        }
        let parts_changed = next.parts != self.draft.parts;
        let first_parts = self.draft.parts.is_empty() && !next.parts.is_empty();
        let before = std::mem::replace(&mut self.draft, next);
        self.history.record(before, &self.draft, step_run(cx));
        self.timeline.update(cx, |timeline, cx| {
            timeline.put(&self.draft, cx);
            if first_parts {
                timeline.show_file_lane(true, cx);
            }
        });
        if parts_changed {
            self.replay(remap, cx);
        }
        cx.notify();
    }

    /// The file's length once read; 0 before.
    fn file_secs(&self, cx: &App) -> f64 {
        self.timeline.read(cx).file_duration(cx)
    }

    fn selection(&self, cx: &App) -> Selection {
        self.timeline.read(cx).selection()
    }

    fn select(&self, selection: Selection, cx: &mut Context<Self>) {
        self.timeline.update(cx, |timeline, cx| timeline.select(selection, cx));
    }

    /// The selected part, if the draft has parts.
    fn selected(&self, cx: &App) -> Option<usize> {
        self.timeline.read(cx).selected().filter(|&part| part < self.draft.parts.len())
    }

    /// Changes the parts with `change` (given the draft and the file's length); the cursor goes along with its
    /// material, and `select` says what is selected after it.
    fn edit_parts(
        &mut self,
        change: impl FnOnce(&Times, f64) -> (Times, Remap),
        select: impl FnOnce(&Times, &Remap, f64) -> Selection,
        cx: &mut Context<Self>,
    ) {
        let file = self.file_secs(cx);
        if self.locked(cx) || file <= 0.0 {
            return;
        }
        let (next, remap) = change(&self.draft, file);
        if next == self.draft {
            return;
        }
        let selection = select(&next, &remap, file);
        let length = part_edit::length(&next, file);
        let cursor = self.timeline.read(cx).cursor().map(|at| remap.place(at).unwrap_or(at).min(length));
        self.commit_moved(next, Some(&remap), cx);
        self.timeline.update(cx, |timeline, cx| {
            timeline.select(selection, cx);
            timeline.set_cursor(cursor.map(round_ms), cx);
        });
    }

    /// Splits the part at `at` (the first cut without parts); the part after the split is selected.
    fn split(&mut self, at: f64, cx: &mut Context<Self>) {
        self.edit_parts(
            |times, file| part_edit::split(times, at, file),
            |next, remap, file| {
                let part = remap.place(at).and_then(|at| part_at(&next.parts, at, file));
                part.map_or(Selection::Cursor, Selection::Part)
            },
            cx,
        );
    }

    fn split_here(&mut self, cx: &mut Context<Self>) {
        if let Some(at) = self.here(cx) {
            self.split(at, cx);
        }
    }

    /// Splits the parts at every mark (the first cut without parts).
    fn split_at_marks(&mut self, cx: &mut Context<Self>) {
        self.edit_parts(
            |times, file| part_edit::edit(times, |sound| sound.split_at_marks(file)),
            |_, _, _| Selection::Cue,
            cx,
        );
    }

    /// An edit of the selected part `edit` (given it and the file's length), after which part `then` (given it) is
    /// selected.
    fn on_selected(
        &mut self,
        edit: impl FnOnce(&mut SoundCue, usize, f64) -> Remap,
        then: impl FnOnce(usize) -> usize,
        cx: &mut Context<Self>,
    ) {
        let Some(part) = self.selected(cx) else { return };
        self.edit_parts(
            |times, file| part_edit::edit(times, |sound| edit(sound, part, file)),
            |next, _, _| Selection::Part(then(part).min(next.parts.len().saturating_sub(1))),
            cx,
        );
    }

    /// Makes a vamp of the selected section, or over exactly the selected part (its first pass); vamps it overlaps give
    /// way, and it is selected.
    fn make_vamp(&mut self, cx: &mut Context<Self>) {
        if self.locked(cx) || self.item.is_some() {
            return;
        }
        let stretch = match self.selection(cx) {
            Selection::Section { from, to } => Some((from, to)),
            Selection::Part(part) => part_edit::first_pass(&self.draft, part, self.file_secs(cx)),
            _ => None,
        };
        let Some((from, to)) = stretch else { return };
        let (next, at) = part_edit::with_vamp(&self.draft, from, to);
        self.commit(next, cx);
        self.select(Selection::Vamp(at), cx);
    }

    /// Sets the start or end of vamp `i`; it stays selected wherever it sorts to.
    fn set_vamp(&mut self, i: usize, edge: Edge, at: f64, cx: &mut Context<Self>) {
        let mut next = self.draft.clone();
        let Some(vamp) = next.vamps.get_mut(i).filter(|_| !self.locked(cx)) else { return };
        match edge {
            Edge::Start => vamp.start = round_ms(at),
            Edge::End => vamp.end = round_ms(at),
        }
        let vamp = *vamp;
        next.vamps.sort_by(|left, right| left.start.total_cmp(&right.start));
        let place = next.vamps.iter().position(|other| *other == vamp).unwrap_or(i);
        self.commit(next, cx);
        self.select(Selection::Vamp(place), cx);
    }

    /// Moves mark `i` to `at`; it stays selected.
    fn set_mark(&mut self, i: usize, at: f64, cx: &mut Context<Self>) {
        if self.locked(cx) || i >= self.draft.marks.len() {
            return;
        }
        self.replace_mark(i, Mark { at: round_ms(at), ..self.draft.marks[i].clone() }, cx);
    }

    /// Makes mark `i` a trigger that starts nothing yet, or a place to jump to, which drops what it was as a trigger; it
    /// stays selected.
    fn set_mark_trigger(&mut self, i: usize, trigger: bool, cx: &mut Context<Self>) {
        let Some(mark) = self.draft.marks.get(i).filter(|_| !self.locked(cx)) else { return };
        if mark.is_jump() == trigger {
            let mark = if trigger { Mark::trigger(mark.at, None) } else { Mark::jump(mark.at) };
            self.replace_mark(i, mark, cx);
        }
    }

    /// Puts `mark` in the place of mark `i`, in order, and selects it.
    fn replace_mark(&mut self, i: usize, mark: Mark, cx: &mut Context<Self>) {
        let mut next = self.draft.clone();
        next.marks.remove(i);
        if mark.is_jump() {
            next.add_mark(mark.at);
        } else {
            next.marks.push(mark.clone());
            sort_marks(&mut next.marks);
        }
        let place = next.marks.iter().position(|other| *other == mark).unwrap_or(i);
        self.commit(next, cx);
        self.select(Selection::Mark(place), cx);
    }

    /// Sets a trigger where it plays or the cursor is and selects it, for its cue to be chosen; one there that starts
    /// nothing yet is taken in place of another.
    fn trigger_here(&mut self, cx: &mut Context<Self>) {
        let Some(at) = self.here(cx).filter(|_| !self.locked(cx)) else { return };
        let at = round_ms(at);
        let empty =
            |mark: &Mark| mark.at == at && mark.as_trigger().is_some_and(|trigger| trigger.starts.is_none());
        let mut next = self.draft.clone();
        if !next.marks.iter().any(empty) {
            next.marks.push(Mark::trigger(at, None));
            sort_marks(&mut next.marks);
        }
        let place = next.marks.iter().position(empty);
        self.commit(next, cx);
        self.select(place.map_or(Selection::Cursor, Selection::Mark), cx);
    }

    /// Sets a mark to jump to where it plays or the cursor is.
    fn mark_here(&mut self, cx: &mut Context<Self>) {
        if let Some(at) = self.here(cx).filter(|_| self.item.is_none()) {
            self.change(|times| times.add_mark(at), cx);
        }
    }

    /// Cuts the selected section out into a part of its own, which is selected.
    fn section_to_part(&mut self, cx: &mut Context<Self>) {
        let Selection::Section { from, to } = self.selection(cx) else { return };
        let file = self.file_secs(cx);
        if self.locked(cx) || file <= 0.0 {
            return;
        }
        let (next, remap, parts) = part_edit::own_part(&self.draft, from, to, file);
        if !parts.is_empty() {
            self.edit_parts(|_, _| (next, remap), |_, _, _| Selection::Part(parts.start), cx);
            // Also where it was one already.
            self.select(Selection::Part(parts.start), cx);
        }
    }

    /// The cue from the start to the end of the selected section.
    fn section_to_cue(&mut self, cx: &mut Context<Self>) {
        let Selection::Section { from, to } = self.selection(cx) else { return };
        let duration = self.timeline.read(cx).duration(cx);
        if self.locked(cx) {
            return;
        }
        self.change(
            |times| {
                times.start = from;
                times.end = Some(to).filter(|&to| to < duration - 0.0005);
            },
            cx,
        );
        self.select(Selection::Cue, cx);
    }

    /// Turns the selected part round.
    fn reverse_part(&mut self, cx: &mut Context<Self>) {
        self.on_selected(|sound, part, file| sound.reverse_parts(part..part + 1, file), |part| part, cx);
    }

    /// Replaces the selected section with as much silence.
    fn silence_section(&mut self, cx: &mut Context<Self>) {
        let Selection::Section { from, to } = self.selection(cx) else { return };
        let at = std::cell::Cell::new(0);
        self.edit_parts(
            |times, file| {
                let (next, remap, silence) = part_edit::silenced(times, from, to, file);
                at.set(silence);
                (next, remap)
            },
            |_, _, _| Selection::Part(at.get()),
            cx,
        );
    }

    /// Removes what is selected: a section (what follows closes up), a part, a vamp (its section stays selected) or a
    /// mark.
    fn remove_selected(&mut self, cx: &mut Context<Self>) {
        if self.locked(cx) {
            return;
        }
        match self.selection(cx) {
            Selection::Part(_) => self.remove_part(cx),
            Selection::Section { from, to } => self.edit_parts(
                |times, file| part_edit::without(times, from, to, file),
                |_, _, _| Selection::Cursor,
                cx,
            ),
            Selection::Vamp(i) if i < self.draft.vamps.len() => {
                let mut next = self.draft.clone();
                let vamp = next.vamps.remove(i);
                self.commit(next, cx);
                self.select(Selection::section(vamp.start, vamp.end).unwrap_or_default(), cx);
            }
            Selection::Mark(i) if i < self.draft.marks.len() => {
                self.change(
                    |times| {
                        times.marks.remove(i);
                    },
                    cx,
                );
                self.select(Selection::Cursor, cx);
            }
            _ => {}
        }
    }

    fn remove_part(&mut self, cx: &mut Context<Self>) {
        if self.draft.parts.len() > 1 {
            self.on_selected(|sound, part, file| sound.remove_part(part, file), |part| part, cx);
        }
    }

    /// Removes all parts, as `set parts none` does: the file plays as it is again, from where the cue began to where
    /// it ended; marks and vamps stay with their material.
    fn reset_parts(&mut self, cx: &mut Context<Self>) {
        self.edit_parts(
            |times, file| part_edit::edit(times, |sound| sound.set_parts(Vec::new(), file)),
            |_, _, _| Selection::Cue,
            cx,
        );
    }

    fn silence_part(&mut self, cx: &mut Context<Self>) {
        self.on_selected(|sound, part, file| sound.silence_part(part, file), |part| part, cx);
    }

    fn duplicate_part(&mut self, cx: &mut Context<Self>) {
        self.on_selected(|sound, part, file| sound.duplicate_part(part, file), |part| part + 1, cx);
    }

    /// Moves the selected part one place earlier (`later` false) or later.
    fn move_part(&mut self, later: bool, cx: &mut Context<Self>) {
        let Some(part) = self.selected(cx) else { return };
        let Some(to) = (if later { part.checked_add(1) } else { part.checked_sub(1) })
            .filter(|&to| to < self.draft.parts.len())
        else {
            return;
        };
        self.on_selected(|sound, part, file| sound.move_part(part, to, file), |_| to, cx);
    }

    /// Inserts the stretch selected on the file lane where it plays or the cursor is (else at the end).
    fn insert_pick(&mut self, cx: &mut Context<Self>) {
        let Selection::Stretch { from, to } = self.selection(cx) else { return };
        let at = self.here(cx).unwrap_or_else(|| part_edit::length(&self.draft, self.file_secs(cx)));
        self.edit_parts(
            |times, file| part_edit::edit(times, |sound| sound.insert_part(at, from, to, file)),
            // The new part: the one of that range ending where the material that was at `at` is now.
            |next, remap, file| {
                let end = remap.place(at).unwrap_or(0.0);
                let inserted = jq_show::Part::file(from, to);
                let off = |i| bounds(&next.parts, i, file).map_or(f64::INFINITY, |(_, e)| (e - end).abs());
                (0..next.parts.len())
                    .filter(|&i| next.parts[i] == inserted)
                    .min_by(|&a, &b| off(a).total_cmp(&off(b)))
                    .map_or(Selection::Cursor, Selection::Part)
            },
            cx,
        );
    }

    /// What to know before "Done": the position cues that now land elsewhere in this cue (they stay as they are), and
    /// the parts whose fade, shifted by hand, lies inside a vamp.
    fn warnings(&self, cx: &App) -> Vec<String> {
        let file = self.file_secs(cx);
        let store = self.store.read(cx);
        let Some(show) = store.show.as_ref() else { return Vec::new() };
        let Some(before) = self.current(cx) else { return Vec::new() };
        let mut after = before.clone();
        self.draft.apply_to(&mut after);
        let mut notes = Vec::new();
        // Position cues move a playlist within whichever item plays.
        let sound = self.item.is_none();
        if sound && file > 0.0 && (before.parts != after.parts || before.jump_marks() != after.jump_marks()) {
            // Where the material went, matched through the file.
            let remap = before.clone().set_parts(after.parts.clone(), file);
            let remap = if before.parts == after.parts { Remap::identity() } else { remap };
            let moved = moved_position_cues(&show.view.show, self.cue, &before, &after, &remap);
            if !moved.is_empty() {
                let names: Vec<String> = moved.iter().filter_map(|id| show.cue(*id)).map(cue_label).collect();
                notes.push(t!("wave.moved_positions", cues = names.join(", "), count = names.len()));
            }
        }
        if file > 0.0 {
            for part in after.fades_in_vamps(file) {
                notes.push(t!("wave.fade_in_vamp", number = part + 1));
            }
        }
        notes
    }

    /// Plays from shortly before the selected part's start to shortly after it.
    fn play_join(&mut self, cx: &mut Context<Self>) {
        let file = self.file_secs(cx);
        let Some((start, _)) = self.selected(cx).and_then(|part| bounds(&self.draft.parts, part, file))
        else {
            return;
        };
        let length = part_edit::length(&self.draft, file);
        self.play_range((start - JOIN_LEAD).max(0.0), Some((start + JOIN_LEAD).min(length)), cx);
    }

    /// Plays the selected section, or the whole selected part with all its passes; while the preview runs, stops it.
    fn play_selection(&mut self, cx: &mut Context<Self>) {
        if self.preview(cx).is_some() {
            self.store.read(cx).act(Action::StopPreview);
            return;
        }
        let stretch = match self.selection(cx) {
            Selection::Section { from, to } => Some((from, to)),
            Selection::Part(part) => bounds(&self.draft.parts, part, self.file_secs(cx)),
            _ => None,
        };
        if let Some((from, to)) = stretch {
            self.play_range(from, Some(to), cx);
        }
    }

    /// Plays the loop point the selected section would have as a vamp.
    fn try_loop(&mut self, cx: &mut Context<Self>) {
        if let Selection::Section { from, to } = self.selection(cx) {
            let (times, at) = part_edit::with_vamp(&self.draft, from, to);
            self.play_loop(&times, times.vamps[at], cx);
        }
    }

    /// Changes the draft with `change`.
    fn change(&mut self, change: impl FnOnce(&mut Times), cx: &mut Context<Self>) {
        let mut next = self.draft.clone();
        change(&mut next);
        self.commit(next, cx);
    }

    /// Where the sound ends: its end, else the file's.
    fn end(&self, cx: &App) -> f64 {
        self.shown(cx).end_in(self.timeline.read(cx).duration(cx))
    }

    /// A click handler running `f` once what a field still holds is in the draft, which would otherwise follow later
    /// and undo what `f` did.
    fn on_press(
        f: impl Fn(&mut Self, &mut Context<Self>) + 'static,
        cx: &Context<Self>,
    ) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
        let this = cx.entity().downgrade();
        move |_, window, cx| {
            // Outside the dialog's update: the field writes into the draft at once.
            commit_typing(window, cx);
            let _ = this.update(cx, |this, cx| f(this, cx));
        }
    }

    /// The cue (or item) with `times`.
    fn sound_with(&self, times: &Times, cx: &App) -> Option<SoundCue> {
        let mut sound = self.current(cx)?;
        times.apply_to(&mut sound);
        Some(sound)
    }

    /// Plays the draft from `secs` to `until` (default: its end), in its cue time.
    fn play_range(&self, secs: f64, until: Option<f64>, cx: &App) {
        if let Some(sound) = self.sound_with(&self.draft, cx) {
            let request = Request::PreviewDraft(self.cue, Box::new(sound), secs.max(0.0), until);
            self.store.read(cx).post(request);
        }
    }

    fn play_from(&self, secs: f64, cx: &App) {
        self.play_range(secs, None, cx);
    }

    /// Plays `vamp` of `times` around its loop point: [`LOOP_LEAD`] seconds up to its end, the jump back to its start as
    /// the show makes it, and as long from there.
    fn play_loop(&self, times: &Times, vamp: Vamp, cx: &App) {
        if let Some(sound) = self.sound_with(times, cx) {
            let request = Request::PreviewVamp(self.cue, Box::new(sound), vamp, LOOP_LEAD);
            self.store.read(cx).post(request);
        }
    }

    /// The parts changed while the preview plays: it goes on with the new draft where the material it played is now
    /// (`remap`), else at the same time.
    fn replay(&self, remap: Option<&Remap>, cx: &App) {
        let Some(preview) = self.preview(cx).filter(|preview| preview.playing) else {
            return;
        };
        let at = remap.and_then(|remap| remap.place(preview.position)).unwrap_or(preview.position);
        if at < part_edit::length(&self.draft, self.file_secs(cx)) {
            self.play_from(at, cx);
        } else {
            self.store.read(cx).act(Action::StopPreview);
        }
    }

    fn toggle_play(&mut self, cx: &mut Context<Self>) {
        if self.preview(cx).is_some() {
            self.store.read(cx).act(Action::StopPreview);
        } else {
            let from = self.timeline.read(cx).cursor().unwrap_or(self.shown(cx).start);
            self.play_from(from, cx);
        }
    }

    /// Moves the start or end onto the file's audible part (found from its peaks); a silent file says so. With parts
    /// it trims the first part's start or the last part's end onto what of the file is audible in that part.
    fn trim(&mut self, edge: Edge, cx: &mut Context<Self>) {
        let within = self.trimmed_part(edge);
        if within.is_none() && !self.draft.parts.is_empty() {
            return;
        }
        let (Some(show), Some(file)) = (self.store.read(cx).show.as_ref(), self.current(cx)) else {
            return;
        };
        let (media_dir, file) = (show.view.media_dir.clone(), show.view.media_file(&file.file));
        let cache = Peaks::cache(cx);
        self.trimming = true;
        cx.notify();
        let range = within.map(|(_, range)| range);
        let heard = within.and_then(|(index, _)| part_edit::heard(&self.draft, index));
        let side = heard.map_or(edge, |part| part_edit::file_edge(&part, edge));
        let reading =
            cx.background_executor().spawn(async move { audible_range(&cache, &media_dir, &file, range) });
        cx.spawn(async move |this, cx| {
            let audible = reading.await;
            let _ = this.update(cx, |this, cx| {
                this.trimming = false;
                match audible {
                    Ok(Some(audible)) => match within {
                        Some((index, (from, to))) => {
                            let (from, to) = match side {
                                Edge::Start => (((audible.start * 1000.0).floor() / 1000.0).max(from), to),
                                Edge::End => (
                                    from,
                                    audible.end.map_or(to, |end| ((end * 1000.0).ceil() / 1000.0).min(to)),
                                ),
                            };
                            if to - from >= part_edit::MIN_PART {
                                this.edit_parts(
                                    |times, file| {
                                        part_edit::edit(times, |s| s.trim_part(index, from, to, file))
                                    },
                                    |_, _, _| Selection::Part(index),
                                    cx,
                                );
                            }
                        }
                        None => {
                            let duration = this.timeline.read(cx).duration(cx);
                            let audible =
                                if this.draft.reversed { audible.reversed(duration) } else { audible };
                            let next = trim_times(&this.draft, edge, audible, duration);
                            this.commit(next, cx);
                        }
                    },
                    Ok(None) => {
                        let key = if within.is_some() { "wave.trim_silent_part" } else { "wave.trim_silent" };
                        this.store.update(cx, |store, cx| store.note(key, Vec::new(), cx))
                    }
                    Err(detail) => this.store.update(cx, |store, cx| store.fail(detail, cx)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The part trimming `edge` changes with parts: the first (or last), if it plays a stretch of the file; its index
    /// and that stretch.
    fn trimmed_part(&self, edge: Edge) -> Option<(usize, (f64, f64))> {
        let index = match edge {
            Edge::Start => 0,
            Edge::End => self.draft.parts.len().checked_sub(1)?,
        };
        match self.draft.parts.get(index)?.material {
            Material::File { from, to, .. } => Some((index, (from, to))),
            Material::Silence { .. } => None,
        }
    }

    /// "Cancel", also of a "Done" on its way: nothing gets into the show.
    fn cancel(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.saving) {
            self.store.read(cx).post(Request::StopUpdate(self.cue));
        }
        cx.emit(DismissEvent);
    }

    /// The cue as it is now with the draft.
    fn drafted_cue(&self, cx: &App) -> Option<Cue> {
        let mut cue = self.store.read(cx).show.as_ref()?.cue(self.cue)?.clone();
        match (&mut cue.kind, self.index()) {
            (CueKind::Sound(sound), None) => self.draft.apply_to(sound),
            (CueKind::Playlist(playlist), Some(index)) => {
                self.draft.apply_to_item(&self.initial, playlist, index)
            }
            _ => return None,
        }
        Some(cue)
    }

    /// "Done": the draft onto the cue as it is now, as one undo step, once the files of own cues are there; nothing changed,
    /// it just closes. Refused, it stays with everything in it.
    fn apply(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        let draft = self.draft_state(cx);
        if !draft.can_apply() {
            return;
        }
        if !draft.dirty {
            cx.emit(DismissEvent);
            return;
        }
        let Some(cue) = self.drafted_cue(cx).map(Box::new) else { return };
        self.saving = true;
        cx.notify();
        let brought = Box::new(self.brought.clone());
        let update = |reply| Request::UpdateCue(cue, brought, reply);
        let answer = self.store.read(cx).request(update, cx);
        cx.spawn(async move |this, cx| {
            let answer = answer.await;
            let _ = this.update(cx, |this, cx| {
                // Cancelled meanwhile: the refusal is what was asked for.
                if !std::mem::take(&mut this.saving) {
                    return;
                }
                match answer {
                    Some(Ok(_)) => cx.emit(DismissEvent),
                    Some(Err(e)) => this.store.update(cx, |store, cx| store.fail(e, cx)),
                    None => {}
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Puts `handle` where the cursor is (or the preview, while it plays), as dragging it there does; a fade-out put
    /// there is on.
    fn put_here(&mut self, handle: Handle, cx: &mut Context<Self>) {
        let Some(at) = self.here(cx) else { return };
        let duration = self.timeline.read(cx).duration(cx);
        self.change(
            |times| {
                drag_handle(times, handle, at, duration);
                times.end_fade |= handle == Handle::FadeOut;
            },
            cx,
        );
    }

    /// A button of the cards under the timeline, `run` on a click; what a field still holds goes into the draft first.
    #[allow(clippy::too_many_arguments)]
    fn action(
        &self,
        id: &'static str,
        look: Look,
        glyph: Option<Icon>,
        label: String,
        tip: Tip,
        enabled: bool,
        run: impl Fn(&mut Self, &mut Context<Self>) + 'static,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let button_id = SharedString::from(format!("{id}-button"));
        let button = match look {
            Look::Plain => outline(button_id, enabled),
            Look::Vamp => filled(button_id, color::VAMP, color::CANVAS).disabled(!enabled),
            Look::Danger => destructive(button_id, enabled),
        };
        let button = match glyph {
            Some(glyph) => button.labelled_with(icon(glyph, px(14.0)), label),
            None => button.labelled(label),
        };
        // The tooltip also explains a disabled button, so it sits on a wrapper.
        div().id(id).flex().flex_none().with_tip(tip).child(button.on_click(Self::on_press(run, cx)))
    }

    /// A number field in seconds (to the millisecond, in steps of 0.01, optional, up to `max`) whose value goes to
    /// `set`; empty, a step starts at `max` (an end left at the file's end).
    #[allow(clippy::too_many_arguments)]
    fn seconds(
        &self,
        key: &str,
        name: String,
        placeholder: String,
        value: Option<f64>,
        max: Option<f64>,
        locked: bool,
        set: impl Fn(&mut Self, Option<f64>, &mut Context<Self>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<NumberField> {
        let spec = NumberSpec { min: Some(0.0), max, step: 0.01, integer: false, optional: true };
        let value = value.map(round_ms);
        self.number(key, name, placeholder, spec, value, max, locked, set, window, cx)
    }

    /// A number field of `spec` whose value goes to `set`; empty, a step starts at `step_from`.
    #[allow(clippy::too_many_arguments)]
    fn number(
        &self,
        key: &str,
        name: String,
        placeholder: String,
        spec: NumberSpec,
        value: Option<f64>,
        step_from: Option<f64>,
        locked: bool,
        set: impl Fn(&mut Self, Option<f64>, &mut Context<Self>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<NumberField> {
        let name: SharedString = name.into();
        let field = window.use_keyed_state(SharedString::from(key.to_owned()), cx, |window, cx| {
            NumberField::new(name.clone(), NumberSpec::default(), window, cx)
        });
        let this = cx.entity().downgrade();
        field.update(cx, |field, cx| {
            field.on_change(move |value, _, cx| {
                let _ = this.update(cx, |this, cx| set(this, value, cx));
            });
            field.configure(spec, None, placeholder.into(), window, cx);
            field.step_from(step_from);
            field.set_name(name, cx);
            field.show(value, locked, window, cx);
        });
        field
    }

    /// The left of the footer: undo and redo in the draft, and what the pointer does on the waveform.
    fn footer_status(&self, locked: bool, cx: &mut Context<Self>) -> gpui_kit::AnyElement {
        let this = cx.entity().downgrade();
        let step = move |redo, window: &mut Window, cx: &mut App| {
            commit_typing(window, cx);
            let _ = this.update(cx, |this, cx| this.undo(redo, window, cx));
        };
        let works = (self.history.can_undo() && !locked, self.history.can_redo() && !locked);
        let copying = self.saving.then(|| t!("own_cue.copying"));
        let marks = self.item.is_none() && !locked;
        let hints = [t!("wave.hint_click"), t!("wave.hint_drag")]
            .into_iter()
            .chain(marks.then(|| t!("wave.hint_mark")))
            .collect::<Vec<_>>()
            .join(" · ");
        div()
            .flex()
            .items_center()
            .gap(space(1.0))
            .child(step_buttons("wave", works, step))
            .child(hint(copying.unwrap_or(hints)).ml(space(2.0)))
            .into_any_element()
    }
}

/// How an [`WaveformDialog::action`] looks.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Look {
    Plain,
    /// It makes a vamp: filled in the colour of vamps.
    Vamp,
    /// It takes something away.
    Danger,
}

/// A card under the timeline: `title` with `note` beside it over `content`, its border in `border`, a swatch of
/// `swatch` before the title.
fn card(
    id: &'static str,
    title: String,
    note: String,
    border: gpui_kit::Hsla,
    swatch: Option<gpui_kit::Hsla>,
) -> Stateful<Div> {
    let heading = div()
        .flex()
        .items_center()
        .gap(space(2.0))
        .children(swatch.map(|colour| div().flex_none().size(px(10.0)).rounded(px(3.0)).bg(colour)))
        .child(div().font_weight(gpui_kit::FontWeight::SEMIBOLD).child(title.clone()))
        .child(hint(note));
    div()
        .id(id)
        .role(gpui_kit::Role::Group)
        .aria_label(SharedString::from(title))
        .flex()
        .flex_col()
        .gap(space(2.5))
        .min_w_0()
        .rounded(radius::LG)
        .border_1()
        .border_color(border)
        .bg(rgb(color::PANEL_2))
        .px(space(3.5))
        .py(space(3.0))
        .child(heading)
}

/// `control` with its `label` above it, `width` wide.
fn column(label: String, width: f32, control: impl IntoElement) -> Div {
    div().w(px(width)).flex_none().child(field(div().whitespace_nowrap().child(label), control))
}

impl DialogView for WaveformDialog {
    fn label(&self, cx: &App) -> SharedString {
        let cue = self.store.read(cx).show.as_ref().and_then(|show| show.cue(self.cue));
        let number = cue.map(|cue| cue.number.clone()).unwrap_or_default();
        let title = cue
            .map(|cue| cue.title.clone())
            .filter(|title| !title.is_empty())
            .unwrap_or_else(|| t!("group.untitled"));
        let item = self.item.as_ref().map(|(index, file)| {
            let name = file_name(file);
            format!(" · {}", t!("overrides.item", number = index + 1, file = name))
        });
        format!("{} · {title}{}", t!("wave.title", number = number).trim_end(), item.unwrap_or_default())
            .into()
    }

    fn initial_focus(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }

    fn own_focus(&self) -> Option<FocusHandle> {
        Some(self.focus.clone())
    }

    fn request_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.saving {
            return self.cancel(window, cx);
        }
        leave(Self::draft_state, &self.host, Self::apply, window, cx);
    }

    fn claims_undo(&self) -> bool {
        true
    }

    /// One step of the draft's history; not while a handle or a part is dragged.
    fn undo(&mut self, redo: bool, _: &mut Window, cx: &mut Context<Self>) {
        if self.locked(cx) || self.timeline.read(cx).is_dragging() {
            return;
        }
        let current = self.draft.clone();
        let next = if redo { self.history.redo(current) } else { self.history.undo(current) };
        if let Some(next) = next {
            let parts_changed = next.parts != self.draft.parts;
            self.draft = next;
            self.timeline.update(cx, |timeline, cx| timeline.put(&self.draft, cx));
            if parts_changed {
                self.replay(None, cx);
            }
            cx.notify();
        }
    }

    fn has_player(&self) -> bool {
        true
    }

    /// Not while a handle or a part is dragged, but for playing: the drag goes on with the times it began with.
    fn player(&mut self, key: PlayerKey, _: &mut Window, cx: &mut Context<Self>) {
        if key != PlayerKey::Play && self.timeline.read(cx).is_dragging() {
            return;
        }
        match key {
            PlayerKey::Play => {
                if self.preview_set(cx) {
                    self.toggle_play(cx);
                }
            }
            PlayerKey::Mark => self.mark_here(cx),
            PlayerKey::Trigger => self.trigger_here(cx),
            PlayerKey::Start => self.put_here(Handle::Start, cx),
            PlayerKey::End => self.put_here(Handle::End, cx),
            PlayerKey::Split => self.split_here(cx),
            PlayerKey::Vamp => self.make_vamp(cx),
            PlayerKey::Remove => self.remove_selected(cx),
            PlayerKey::Duplicate => self.duplicate_part(cx),
            PlayerKey::Earlier => self.move_part(false, cx),
            PlayerKey::Later => self.move_part(true, cx),
        }
    }
}

impl Render for WaveformDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let draft = self.draft_state(cx);
        let locked = self.locked(cx);
        let store = self.store.read(cx);
        let Some((show, cue)) =
            store.show.as_ref().and_then(|show| show.cue(self.cue).map(|cue| (show, cue)))
        else {
            return div().into_any_element();
        };
        let Some(sound) = subject(cue, self.index()) else {
            return div().into_any_element();
        };
        let info = show.view.cue_info.get(&self.cue).cloned().unwrap_or_default();
        // An item's file is the playlist's file at its place.
        let (version, file_duration) = match self.index() {
            Some(index) => (
                info.item_versions.get(index).copied().unwrap_or_default(),
                info.item_durations.get(index).copied().flatten(),
            ),
            None => (info.file_version, info.file_duration),
        };
        let shown = Shown {
            media_dir: show.view.media_dir.clone(),
            file: show.view.media_file(&sound.file),
            version,
            file_duration,
            times: self.draft.clone(),
            locked,
            jumps: self.item.is_none(),
            triggers: TriggerLooks::of(&show.view.show, &self.draft.marks),
            audible: self.preview_set(cx),
            previewing: self.preview(cx).is_some(),
            playhead: self.preview(cx).filter(|preview| preview.playing).map(|preview| preview.position),
            floor_db: show.view.show.level_limits.min_db,
            // (The tracks of a playlist send none.)
            timecode: sound.timecode.filter(|_| self.item.is_none()).map(|timecode| Scale {
                rate: show.view.show.timecode_rate,
                start: timecode.start,
                from: self.draft.start,
            }),
        };
        let rate = sound.speed.rate;
        let title = self.label(cx);
        self.timeline.update(cx, |timeline, cx| timeline.show(shown, cx));
        let duration = self.timeline.read(cx).duration(cx);

        let header_title = div().flex().items_baseline().child(title).when(draft.locked, |this| {
            this.child(
                div()
                    .ml(space(2.0))
                    .font_weight(gpui_kit::FontWeight::NORMAL)
                    .text_color(rgb(color::MUTED_FOREGROUND))
                    .child(t!("wave.locked")),
            )
        });
        let rate_hint = (rate != 100.0)
            .then(|| hint(t!("wave.rate_hint", rate = rate_label(rate))).text_color(rgb(color::FADE)));
        let warnings = if draft.locked { Vec::new() } else { self.warnings(cx) };
        let warnings = (!warnings.is_empty()).then(|| {
            let all = warnings.join(" ");
            div()
                .id("wf-warnings")
                .role(gpui_kit::Role::Status)
                .aria_value(SharedString::from(all))
                .flex()
                .flex_col()
                .gap(space(1.0))
                .children(warnings.into_iter().map(|line| hint(line).text_color(rgb(color::FADE))))
                .test_support()
        });

        // What a field still holds goes into the draft before a press on the timeline changes it or selects another
        // thing, which would show in that field.
        let timeline = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h(self.timeline.read(cx).min_height())
            .capture_any_mouse_down(|_, window, cx| commit_typing(window, cx))
            .child(self.timeline.clone());
        // Side by side, as high as the fullest needs, so the timeline keeps its height whatever is selected.
        let cards = div()
            .flex()
            .gap(space(3.0))
            .min_h(px(CARDS))
            .child(self.cue_card(duration, locked, window, cx).w(px(CUE_CARD)).flex_none())
            .child(self.selection_card(locked, window, cx).flex_1());
        // In a low window all of it below the player scrolls.
        let content = div()
            .gap(space(3.0))
            .px(space(4.0))
            .pb(space(3.0))
            .child(timeline)
            .child(cards)
            .children(rate_hint)
            .children(warnings);
        let body = dialog_body_filled(&self.scroll, |this: &mut Self| &mut this.bar, &self.bar, content, cx);
        let status = Some(self.footer_status(locked, cx));
        let done = t!("common.done");
        tall_dialog_box("waveform-dialog", px(WIDTH), px(HEIGHT), window)
            .track_focus(&self.focus)
            .child(dialog_header_with(header_title).child(closer(&self.close, cx)))
            .child(div().flex_none().px(space(4.0)).py(space(3.0)).child(self.transport(duration, cx)))
            .child(body)
            .child(edit_footer_status(draft, done, String::new(), status, Self::cancel, Self::apply, cx))
            .test_support()
            .into_any_element()
    }
}

#[cfg(test)]
mod tests;
