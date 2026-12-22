//! The big, zoomable waveform of one sound cue or playlist item, with its time fields, for setting start, end, fades,
//! vamps and marks by ear, and for arranging the parts of its file it plays: the preview plays the draft from any
//! position, and around a vamp's loop point. Edits stay in the dialog's draft until "Done" applies them as one undo step (`update_cue`); meanwhile undo
//! and redo step through the draft ([`DraftHistory`]) and Space works the player instead of GO (where GO does not win:
//! `crate::keys`), I, O and M set the start, the end and a mark where it plays or the cursor is; S splits the part
//! there, Delete, Ctrl+D and Alt+Left/Right remove, copy and move the selected part. The selected part's level and the
//! fade into it are set in fields (or on the waveform), and a line under them says how it joins the part before. Before
//! "Done" notes say which position cues now land elsewhere in the cue and which fades shifted by hand lie inside a vamp.
//! A cue deleted meanwhile closes it; closing it stops the cue's preview. In show mode nothing can be changed, but the
//! cue can be played.
//!
//! A playlist item has no vamps, marks, end fade or curve of its own, so it shows none; a fade changed here becomes the
//! item's own. The dialog closes when another item comes to its place.

use std::rc::Rc;

use gpui_kit::component::Disableable;
use gpui_kit::prelude::*;
use gpui_kit::{
    App, ClickEvent, Context, DismissEvent, Entity, EventEmitter, FocusHandle, Render, ScrollHandle,
    SharedString, Subscription, TestSupportExt, WeakEntity, Window, div, px, rgb,
};
use jq_backend::backend::Request;
use jq_backend::session::EditOp;
use jq_core::Action;
use jq_show::parts::{DEFAULT_LEVEL_FADE, Join, MIN_FADE, PART_GAIN_MAX, PART_GAIN_MIN, moved_position_cues};
use jq_show::{Cue, CueId, CueKind, Material, Remap, SoundCue, Vamp};

use super::edit::{Draft, edit_footer_with, leave, send_edit};
use crate::assets::Icon;
use crate::cue::{cue_label, rate_label};
use crate::draft_history::DraftHistory;
use crate::format::position as fmt_position;
use crate::i18n::t;
use crate::input::round_ms;
use crate::keys::PlayerKey;
use crate::options::curve_choices;
use crate::store::Store;
use crate::theme::{StyleExt, color, font, radius, space, text};
use crate::waveform::parts::{self as part_edit, bounds, part_at, sound_of};
use crate::waveform::peaks::{Peaks, audible_range};
use crate::waveform::timeline::{Shown, Timeline, TimelineEvent};
use crate::waveform::{Edge, Times, trim_times};
use crate::widgets::{
    DialogHost, DialogView, HoverBar, NumberField, NumberSpec, Tip, TipExt, checkbox, closer, commit_typing,
    dialog_body, dialog_box, dialog_header_with, field, ghost, hint, icon, kbd, mark_list, outline,
    outline_content, outline_icon, primary, select, step_run, with_mark,
};

/// "Before the end" plays from this many seconds before the end.
const END_LEAD: f64 = 5.0;
/// "Play the join" plays from this many seconds before the selected part's start to as many after it.
const JOIN_LEAD: f64 = 2.0;
/// A vamp's "Play the loop point" plays this many seconds up to its end, the jump back and as many from its start.
const LOOP_LEAD: f64 = 2.0;
/// The dialog's width.
const WIDTH: f32 = 1280.0;
/// The dialog's height, at most the window less 32 px.
const HEIGHT: f32 = 820.0;

pub struct WaveformDialog {
    store: Entity<Store>,
    host: WeakEntity<DialogHost>,
    cue: CueId,
    /// The playlist's item it shows, by its place, with its file when the dialog opened; `None` for a sound cue.
    item: Option<(usize, String)>,
    /// The cue's values when the dialog opened, and the edited ones.
    initial: Times,
    draft: Times,
    history: DraftHistory<Times>,
    timeline: Entity<Timeline>,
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

/// Where a sound with `times` ends: its end, at most the file's (of `duration` seconds).
fn end_of(times: &Times, duration: f64) -> f64 {
    times.end.unwrap_or(duration).min(duration)
}

/// Puts the start at `at`, before the end (of a file of `duration` seconds).
fn start_at(times: &mut Times, at: f64, duration: f64) {
    times.start = at.min(end_of(times, duration) - 0.01);
}

/// Puts the end at `at`, after the start.
fn end_at(times: &mut Times, at: f64) {
    times.end = Some(at.max(times.start + 0.01));
}

/// Where the vamp drawn as the `i`th of `before` is in `times` now. What was typed in a vamp's field since may have
/// changed one vamp and sorted them anew: if it is not there as drawn, it is the one that was not drawn.
fn vamp_at(times: &Times, before: &[Vamp], i: usize) -> Option<usize> {
    let same = times.vamps.iter().position(|vamp| *vamp == before[i]);
    same.or_else(|| times.vamps.iter().position(|vamp| !before.contains(vamp)))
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
                TimelineEvent::Commit(times) => this.commit(times.clone(), cx),
                TimelineEvent::Scrub(secs) => {
                    if this.preview(cx).is_some() {
                        this.play_from(*secs, cx);
                    }
                }
            }),
            // Closing it stops its preview.
            cx.on_release(move |this, cx| {
                let store = this.store.read(cx);
                if store.state.preview.as_ref().is_some_and(|preview| preview.cue == this.cue) {
                    store.act(Action::StopPreview);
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
            saving: false,
            trimming: false,
            focus: cx.focus_handle(),
            close: cx.focus_handle(),
            scroll: ScrollHandle::new(),
            bar: HoverBar::default(),
            _subscriptions: subscriptions,
        }
    }

    fn locked(&self, cx: &App) -> bool {
        self.store.read(cx).locked()
    }

    /// The place of the playlist item it shows; `None` for a sound cue.
    fn index(&self) -> Option<usize> {
        self.item.as_ref().map(|(index, _)| *index)
    }

    /// What it shows as the show has it now: the sound cue, or the item as a sound cue.
    fn current(&self, cx: &App) -> Option<SoundCue> {
        subject(self.store.read(cx).show.as_ref()?.cue(self.cue)?, self.index())
    }

    fn draft_state(&self, cx: &App) -> Draft {
        let locked = self.locked(cx);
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

    /// Into the draft, which moved the cue's positions by `remap`.
    fn commit_moved(&mut self, next: Times, remap: Option<&Remap>, cx: &mut Context<Self>) {
        if self.locked(cx) {
            return;
        }
        let parts_changed = next.parts != self.draft.parts;
        let before = std::mem::replace(&mut self.draft, next);
        self.history.record(before, &self.draft, step_run(cx));
        if parts_changed {
            self.replay(remap, cx);
        }
        cx.notify();
    }

    /// The file's length once read; 0 before.
    fn file_secs(&self, cx: &App) -> f64 {
        self.timeline.read(cx).file_duration(cx)
    }

    /// The selected part, if the draft has parts.
    fn selected(&self, cx: &App) -> Option<usize> {
        self.timeline.read(cx).selected().filter(|&part| part < self.draft.parts.len())
    }

    /// Changes the parts with `change` (given the draft and the file's length); the cursor goes along with its
    /// material, and `select` says which part is selected after it.
    fn edit_parts(
        &mut self,
        change: impl FnOnce(&Times, f64) -> (Times, Remap),
        select: impl FnOnce(&Times, &Remap, f64) -> Option<usize>,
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
        let selected = select(&next, &remap, file);
        let length = part_edit::length(&next, file);
        let cursor = self.timeline.read(cx).cursor().map(|at| remap.place(at).unwrap_or(at).min(length));
        self.timeline.update(cx, |timeline, cx| {
            timeline.select(selected, cx);
            timeline.set_cursor(cursor.map(round_ms), cx);
        });
        self.commit_moved(next, Some(&remap), cx);
    }

    /// Splits the part at `at` (the first cut without parts); the part after the split is selected.
    fn split(&mut self, at: f64, cx: &mut Context<Self>) {
        self.edit_parts(
            |times, file| part_edit::split(times, at, file),
            |next, remap, file| remap.place(at).and_then(|at| part_at(&next.parts, at, file)),
            cx,
        );
    }

    /// Splits the parts at every mark (the first cut without parts).
    fn split_at_marks(&mut self, cx: &mut Context<Self>) {
        let selected = self.selected(cx);
        self.edit_parts(
            |times, file| part_edit::edit(times, |sound| sound.split_at_marks(file)),
            |next, _, _| selected.map(|part| part.min(next.parts.len().saturating_sub(1))).or(Some(0)),
            cx,
        );
    }

    /// An edit of the selected part `edit` (given it and the file's length), after which part `then` (given it) is
    /// selected.
    fn on_selected(
        &mut self,
        edit: impl FnOnce(&mut SoundCue, usize, f64) -> Remap,
        then: impl FnOnce(usize, usize) -> usize,
        cx: &mut Context<Self>,
    ) {
        let Some(part) = self.selected(cx) else { return };
        self.edit_parts(
            |times, file| part_edit::edit(times, |sound| edit(sound, part, file)),
            |next, _, _| Some(then(part, next.parts.len()).min(next.parts.len().saturating_sub(1))),
            cx,
        );
    }

    fn remove_part(&mut self, cx: &mut Context<Self>) {
        if self.draft.parts.len() > 1 {
            self.on_selected(|sound, part, file| sound.remove_part(part, file), |part, _| part, cx);
        }
    }

    /// Removes all parts, as `set parts none` does: the file plays as it is again, from where the cue began to where
    /// it ended; marks and vamps stay with their material.
    fn reset_parts(&mut self, cx: &mut Context<Self>) {
        self.edit_parts(
            |times, file| part_edit::edit(times, |sound| sound.set_parts(Vec::new(), file)),
            |_, _, _| None,
            cx,
        );
    }

    fn silence_part(&mut self, cx: &mut Context<Self>) {
        self.on_selected(|sound, part, file| sound.silence_part(part, file), |part, _| part, cx);
    }

    fn duplicate_part(&mut self, cx: &mut Context<Self>) {
        self.on_selected(|sound, part, file| sound.duplicate_part(part, file), |part, _| part + 1, cx);
    }

    /// Moves the selected part one place earlier (`later` false) or later.
    fn move_part(&mut self, later: bool, cx: &mut Context<Self>) {
        let Some(part) = self.selected(cx) else { return };
        let Some(to) = (if later { part.checked_add(1) } else { part.checked_sub(1) })
            .filter(|&to| to < self.draft.parts.len())
        else {
            return;
        };
        self.on_selected(|sound, part, file| sound.move_part(part, to, file), |_, _| to, cx);
    }

    /// Inserts the stretch picked on the file lane where it plays or the cursor is (else at the end).
    fn insert_pick(&mut self, cx: &mut Context<Self>) {
        let Some((from, to)) = self.timeline.read(cx).pick() else { return };
        let at = self.here(cx).unwrap_or_else(|| part_edit::length(&self.draft, self.file_secs(cx)));
        self.edit_parts(
            |times, file| part_edit::edit(times, |sound| sound.insert_part(at, from, to, file)),
            // The new part: the one of that range ending where the material that was at `at` is now.
            |next, remap, file| {
                let end = remap.place(at).unwrap_or(0.0);
                let inserted = jq_show::Part::file(from, to);
                (0..next.parts.len()).filter(|&i| next.parts[i] == inserted).min_by(|&a, &b| {
                    let off =
                        |i| bounds(&next.parts, i, file).map_or(f64::INFINITY, |(_, e)| (e - end).abs());
                    off(a).total_cmp(&off(b))
                })
            },
            cx,
        );
    }

    /// Puts a vamp over exactly the selected part (its first pass).
    fn vamp_part(&mut self, cx: &mut Context<Self>) {
        let (Some(part), file) = (self.selected(cx), self.file_secs(cx)) else { return };
        self.change(|times| *times = part_edit::vamp_part(times, part, file), cx);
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
        if sound && file > 0.0 && (before.parts != after.parts || before.marks != after.marks) {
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

    /// Changes the draft with `change`.
    fn change(&mut self, change: impl FnOnce(&mut Times), cx: &mut Context<Self>) {
        let mut next = self.draft.clone();
        change(&mut next);
        self.commit(next, cx);
    }

    /// Where the sound ends: its end, else the file's.
    fn end(&self, cx: &App) -> f64 {
        end_of(&self.shown(cx), self.timeline.read(cx).duration(cx))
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

    /// The cue (or item) as the draft has it, which the preview plays.
    fn draft_sound(&self, cx: &App) -> Option<SoundCue> {
        let mut sound = self.current(cx)?;
        self.draft.apply_to(&mut sound);
        Some(sound)
    }

    /// Plays the draft from `secs` to `until` (default: its end), in its cue time.
    fn play_range(&self, secs: f64, until: Option<f64>, cx: &App) {
        if let Some(sound) = self.draft_sound(cx) {
            let request = Request::PreviewDraft(self.cue, Box::new(sound), secs.max(0.0), until);
            self.store.read(cx).post(request);
        }
    }

    fn play_from(&self, secs: f64, cx: &App) {
        self.play_range(secs, None, cx);
    }

    /// Plays the draft's `vamp` around its loop point: [`LOOP_LEAD`] seconds up to its end, the jump back to its start
    /// as the show makes it, and as long from there.
    fn play_loop(&self, vamp: Vamp, cx: &App) {
        if let Some(sound) = self.draft_sound(cx) {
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
        let (media_dir, file) = (show.view.media_dir.clone(), file.file);
        let cache = Peaks::cache(cx);
        self.trimming = true;
        cx.notify();
        let range = within.map(|(_, range)| range);
        let reading =
            cx.background_executor().spawn(async move { audible_range(&cache, &media_dir, &file, range) });
        cx.spawn(async move |this, cx| {
            let audible = reading.await;
            let _ = this.update(cx, |this, cx| {
                this.trimming = false;
                match audible {
                    Ok(Some(audible)) => match within {
                        Some((index, (from, to))) => {
                            let (from, to) = match edge {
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
                                    |_, _, _| Some(index),
                                    cx,
                                );
                            }
                        }
                        None => {
                            let duration = this.timeline.read(cx).duration(cx);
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

    fn cancel(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(DismissEvent);
    }

    /// "Done": the draft onto the cue as it is now, as one undo step; nothing changed, it just closes.
    fn apply(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        let draft = self.draft_state(cx);
        if !draft.can_apply() {
            return;
        }
        if !draft.dirty {
            cx.emit(DismissEvent);
            return;
        }
        let Some(mut cue) = self.store.read(cx).show.as_ref().and_then(|show| show.cue(self.cue)).cloned()
        else {
            return;
        };
        match (&mut cue.kind, self.index()) {
            (CueKind::Sound(sound), None) => self.draft.apply_to(sound),
            (CueKind::Playlist(playlist), Some(index)) => {
                self.draft.apply_to_item(&self.initial, playlist, index)
            }
            _ => return,
        }
        self.saving = true;
        let op = EditOp::UpdateCue { cue: Box::new(cue) };
        send_edit(&self.store, op, |this: &mut Self| this.saving = false, cx);
    }

    /// Play/Stop, from the start, before the end, the range; trimming; where it plays or the cursor; the zoom.
    fn toolbar(&self, duration: f64, locked: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let preview_set = self.preview_set(cx);
        let preview = self.preview(cx);
        let small = |glyph: Icon| icon(glyph, px(14.0));
        let tipped = |id: &'static str, tip: String, button: crate::widgets::Button| {
            div().id(id).flex().with_tip(Tip::new(tip)).child(button)
        };

        let (glyph, label) = if preview.is_some() {
            (Icon::StopFill, t!("type.stop"))
        } else {
            (Icon::PlayFill, t!("wave.play"))
        };
        let play_tip = if preview_set {
            Tip::new(t!("wave.play_tip")).keys(t!("key.space"))
        } else {
            Tip::new(t!("runner.no_preview_output"))
        };
        let play = div().id("wave-play-tip").flex().with_tip(play_tip).child(
            primary("wave-play")
                .min_h(space(8.0))
                .px(space(3.0))
                .accessibility_label(label.clone())
                .toggled(preview.is_some())
                .disabled(!preview_set)
                .on_click(Self::on_press(Self::toggle_play, cx))
                .child(outline_content().child(small(glyph)).child(label)),
        );
        let from_start = tipped(
            "wave-from-start-tip",
            t!("wave.from_start_tip"),
            outline("wave-from-start", preview_set)
                .accessibility_label(t!("wave.from_start"))
                .on_click(Self::on_press(|this, cx| this.play_from(this.shown(cx).start, cx), cx))
                .child(outline_content().child(small(Icon::SkipBackFill)).child(t!("wave.from_start"))),
        );
        let before_end = tipped(
            "wave-before-end-tip",
            t!("wave.before_end_tip", secs = END_LEAD),
            outline("wave-before-end", preview_set && duration > 0.0)
                .accessibility_label(t!("shortcuts.before_end"))
                .on_click(Self::on_press(|this, cx| this.play_from(this.end(cx) - END_LEAD, cx), cx))
                .child(
                    outline_content().child(small(Icon::SkipForwardFill)).child(t!("shortcuts.before_end")),
                ),
        );
        let range = tipped(
            "wave-range-tip",
            t!("wave.range_tip"),
            ghost("wave-range", preview_set && duration > 0.0)
                .min_h(space(8.0))
                .px(space(3.0))
                .accessibility_label(t!("wave.range"))
                .on_click(Self::on_press(
                    |this, cx| {
                        let (start, end) = (this.shown(cx).start, this.end(cx));
                        this.play_range(start, Some(end), cx);
                    },
                    cx,
                ))
                .child(
                    outline_content().child(icon(Icon::SpeakerHighFill, px(16.0))).child(t!("wave.range")),
                ),
        );
        // With parts the first part's start and the last part's end, where they play the file.
        let has_parts = !self.draft.parts.is_empty();
        let can_trim = |edge: Edge| {
            !locked && !self.trimming && duration > 0.0 && (!has_parts || self.trimmed_part(edge).is_some())
        };
        let (start_tip, end_tip) = if has_parts {
            (t!("wave.trim_part_start_tip"), t!("wave.trim_part_end_tip"))
        } else {
            (t!("wave.trim_start_tip"), t!("wave.trim_end_tip"))
        };
        let trim_start = tipped(
            "wave-trim-start-tip",
            start_tip,
            outline("wave-trim-start", can_trim(Edge::Start))
                .accessibility_label(t!("wave.trim_start"))
                .on_click(Self::on_press(|this, cx| this.trim(Edge::Start, cx), cx))
                .child(outline_content().child(small(Icon::ArrowLineRight)).child(t!("wave.trim_start"))),
        )
        .ml(space(3.0));
        let trim_end = tipped(
            "wave-trim-end-tip",
            end_tip,
            outline("wave-trim-end", can_trim(Edge::End))
                .accessibility_label(t!("wave.trim_end"))
                .on_click(Self::on_press(|this, cx| this.trim(Edge::End, cx), cx))
                .child(outline_content().child(small(Icon::ArrowLineLeft)).child(t!("wave.trim_end"))),
        );
        let playhead = preview.filter(|preview| preview.playing).map(|preview| preview.position);
        let cursor = self.timeline.read(cx).cursor();
        let status = div()
            .id("wave-status")
            .ml(space(3.0))
            .font_family(font::MONO)
            .text(text::arbitrary(13.0))
            .text_color(rgb(color::FG_2))
            .map(|this| match (playhead, cursor) {
                (Some(at), _) => {
                    this.child(div().text_color(rgb(color::GO)).child(format!("▶ {}", fmt_position(at))))
                }
                (None, Some(at)) => this.child(t!("wave.cursor", time = fmt_position(at))),
                (None, None) => {
                    this.child(div().text_color(rgb(color::MUTED_FOREGROUND)).child(t!("wave.cursor_hint")))
                }
            })
            .test_support();

        let timeline = self.timeline.read(cx);
        let (zoom, max_zoom) = (timeline.zoom(), timeline.max_zoom(cx));
        let zoom_button = |id: &'static str, glyph: Icon, label: String, enabled: bool, to: f64| {
            let timeline = self.timeline.clone();
            tipped(
                id,
                label.clone(),
                ghost(SharedString::from(format!("{id}-button")), enabled)
                    .size(space(7.0))
                    .rounded(radius::MD)
                    .accessibility_label(label)
                    .on_click(move |_, _, cx| {
                        timeline.update(cx, |timeline, cx| timeline.set_zoom(to, None, cx))
                    })
                    .child(div().flex().child(icon(glyph, px(19.2)))),
            )
        };
        let zooms = div()
            .ml_auto()
            .flex()
            .items_center()
            .gap(space(1.0))
            .child(zoom_button(
                "wave-zoom-out",
                Icon::MagnifyingGlassMinus,
                t!("wave.zoom_out"),
                zoom > 1.0,
                zoom / 2.0,
            ))
            .child(zoom_button(
                "wave-zoom-in",
                Icon::MagnifyingGlassPlus,
                t!("wave.zoom_in"),
                zoom < max_zoom,
                zoom * 2.0,
            ))
            .child(zoom_button(
                "wave-zoom-all",
                Icon::ArrowsOutLineHorizontal,
                t!("wave.whole_file"),
                zoom > 1.0,
                1.0,
            ));

        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(space(1.5))
            .child(play)
            .child(from_start)
            .child(before_end)
            .child(range)
            .child(trim_start)
            .child(trim_end)
            .child(status)
            .child(zooms)
    }

    /// A button that sets a value to `here`.
    #[allow(clippy::too_many_arguments)]
    fn at_here(
        &self,
        id: &str,
        tip: Tip,
        label: String,
        here: Option<f64>,
        locked: bool,
        apply: impl Fn(&mut Times, f64) + 'static,
        cx: &mut Context<Self>,
    ) -> gpui_kit::AnyElement {
        let enabled = here.is_some() && !locked;
        div()
            .id(SharedString::from(format!("{id}-tip")))
            .flex()
            .flex_none()
            .with_tip(tip)
            .child(
                outline_icon(SharedString::from(id.to_owned()), Icon::Crosshair, enabled)
                    .accessibility_label(label)
                    .on_click(Self::on_press(
                        move |this, cx| {
                            if let Some(at) = here {
                                this.change(|times| apply(times, at), cx);
                            }
                        },
                        cx,
                    )),
            )
            .into_any_element()
    }

    /// A number field in seconds (to the millisecond, in steps of 0.01, optional, up to `max`) bound to the draft by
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
        set: impl Fn(&mut Times, Option<f64>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<NumberField> {
        let spec = NumberSpec { min: Some(0.0), max, step: 0.01, integer: false, optional: true };
        let value = value.map(round_ms);
        self.number(key, name, placeholder, spec, value, max, locked, set, window, cx)
    }

    /// A number field of `spec` bound to the draft by `set`; empty, a step starts at `step_from`.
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
        set: impl Fn(&mut Times, Option<f64>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<NumberField> {
        let name: SharedString = name.into();
        let field = window.use_keyed_state(SharedString::from(key.to_owned()), cx, |window, cx| {
            NumberField::new(name.clone(), NumberSpec::default(), window, cx)
        });
        let this = cx.entity().downgrade();
        field.update(cx, |field, cx| {
            field.on_change(move |secs, _, cx| {
                let set = &set;
                let _ = this.update(cx, |this, cx| this.change(|times| set(times, secs), cx));
            });
            field.configure(spec, None, placeholder.into(), window, cx);
            field.step_from(step_from);
            field.set_name(name, cx);
            field.show(value, locked, window, cx);
        });
        field
    }

    /// The parts: split (the first cut without parts), and with parts what the selected part can do, the list of
    /// them to select one by the keyboard, and the selected part's place in the file and how often it plays.
    fn parts_bar(
        &self,
        here: Option<f64>,
        locked: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let file = self.file_secs(cx);
        let parts = self.shown(cx).parts;
        let has_parts = !parts.is_empty();
        let selected = self.selected(cx).filter(|_| has_parts);
        let can = !locked && file > 0.0;
        let tipped = |id: &'static str, tip: Tip, button: crate::widgets::Button| {
            div().id(id).flex().with_tip(tip).child(button)
        };
        let action = |id: &'static str,
                      tip: Tip,
                      label: String,
                      glyph: Option<Icon>,
                      enabled: bool,
                      run: fn(&mut Self, &mut Context<Self>)| {
            let content =
                outline_content().children(glyph.map(|glyph| icon(glyph, px(14.0)))).child(label.clone());
            tipped(
                id,
                tip,
                outline(SharedString::from(format!("{id}-button")), enabled)
                    .accessibility_label(label)
                    .on_click(Self::on_press(run, cx))
                    .child(content),
            )
        };
        let split = {
            let enabled = can && here.is_some();
            let this = cx.entity().downgrade();
            let label = t!("wave.split");
            tipped(
                "wf-split",
                Tip::new(t!("wave.split_tip")).keys(PlayerKey::Split.name()),
                outline("wf-split-button", enabled)
                    .accessibility_label(label.clone())
                    .on_click(move |_, window, cx| {
                        commit_typing(window, cx);
                        let _ = this.update(cx, |this, cx| {
                            if let Some(at) = this.here(cx) {
                                this.split(at, cx);
                            }
                        });
                    })
                    .child(outline_content().child(icon(Icon::Scissors, px(14.0))).child(label)),
            )
        };
        // A playlist item has no marks and no vamps.
        let sound = self.item.is_none();
        let split_marks = sound.then(|| {
            action(
                "wf-split-marks",
                Tip::new(t!("wave.split_marks_tip")),
                t!("wave.split_marks"),
                Some(Icon::ArrowsSplit),
                can && !self.draft.marks.is_empty(),
                Self::split_at_marks,
            )
        });
        let mut row =
            div().flex().flex_wrap().items_center().gap(space(1.5)).child(split).children(split_marks);
        if has_parts {
            let on = can && selected.is_some();
            let count = parts.len();
            let first_or_last =
                |later: bool| selected.is_some_and(|part| if later { part + 1 >= count } else { part == 0 });
            row = row
                .child(action(
                    "wf-part-remove",
                    Tip::new(t!("wave.remove_part_tip")).keys(PlayerKey::Remove.name()),
                    t!("wave.remove_part"),
                    Some(Icon::Trash),
                    on && count > 1,
                    Self::remove_part,
                ))
                .child(action(
                    "wf-part-silence",
                    Tip::new(t!("wave.silence_part_tip")),
                    t!("wave.silence_part"),
                    None,
                    on && selected.is_some_and(|part| !parts[part].is_silence()),
                    Self::silence_part,
                ))
                .child(action(
                    "wf-part-duplicate",
                    Tip::new(t!("wave.duplicate_part_tip")).keys(PlayerKey::Duplicate.name()),
                    t!("wave.duplicate_part"),
                    Some(Icon::Copy),
                    on,
                    Self::duplicate_part,
                ))
                .child(action(
                    "wf-part-earlier",
                    Tip::new(t!("wave.earlier_tip")).keys(PlayerKey::Earlier.name()),
                    t!("wave.earlier"),
                    None,
                    on && !first_or_last(false),
                    |this, cx| this.move_part(false, cx),
                ))
                .child(action(
                    "wf-part-later",
                    Tip::new(t!("wave.later_tip")).keys(PlayerKey::Later.name()),
                    t!("wave.later"),
                    None,
                    on && !first_or_last(true),
                    |this, cx| this.move_part(true, cx),
                ))
                .children(sound.then(|| {
                    action(
                        "wf-part-vamp",
                        Tip::new(t!("wave.vamp_part_tip")),
                        t!("wave.vamp_part"),
                        None,
                        on,
                        Self::vamp_part,
                    )
                }))
                .child(action(
                    "wf-play-join",
                    Tip::new(t!("wave.play_join_tip", secs = JOIN_LEAD)),
                    t!("wave.play_join"),
                    Some(Icon::SpeakerHighFill),
                    self.preview_set(cx) && selected.is_some_and(|part| part > 0),
                    Self::play_join,
                ))
                .child(action(
                    "wf-insert",
                    Tip::new(t!("wave.insert_tip")),
                    t!("wave.insert"),
                    Some(Icon::Plus),
                    can && self.timeline.read(cx).pick().is_some(),
                    Self::insert_pick,
                ))
                .child(action(
                    "wf-reset-parts",
                    Tip::new(t!("wave.reset_parts_tip")),
                    t!("wave.reset_parts"),
                    Some(Icon::ArrowCounterClockwise),
                    can,
                    Self::reset_parts,
                ));
        }
        let bar = div().flex().flex_col().gap(space(2.0)).child(row);
        if !has_parts {
            return bar;
        }

        let timeline = self.timeline.clone();
        let list = div()
            .id("wf-parts")
            .flex()
            .flex_wrap()
            .gap(space(1.0))
            .role(gpui_kit::Role::Group)
            .aria_label(SharedString::from(t!("wave.parts")))
            .children(parts.iter().enumerate().map(|(i, part)| {
                let label = part_edit::label(i, part);
                let on = selected == Some(i);
                let timeline = timeline.clone();
                let mut colour = part_edit::colour(part, 0, file);
                colour.a = if on { 1.0 } else { 0.6 };
                outline(("wf-part", i), true)
                    .min_h(space(7.0))
                    .px(space(2.0))
                    .accessibility_label(label.clone())
                    .toggled(on)
                    .when(on, |this| this.bg(rgb(color::SELECTED)).border_color(rgb(color::PRIMARY)))
                    .on_click(move |_, _, cx| {
                        timeline.update(cx, |timeline, cx| timeline.select(Some(i), cx))
                    })
                    .child(
                        outline_content()
                            .gap(space(1.5))
                            .text(text::XS)
                            .child(div().w(space(1.0)).h(space(3.5)).rounded_full().bg(colour))
                            .child(label),
                    )
                    .into_any_element()
            }));

        let fields = selected.map(|part| {
            let item = parts[part];
            let mut fields = div().flex().items_end().gap(space(3.0));
            let column = |label: String, control: Entity<NumberField>| {
                div().w(space(28.0)).child(field(div().child(label), control))
            };
            match item.material {
                Material::File { from, to, times, .. } => {
                    let from_field = self.seconds(
                        "wf-part-from",
                        t!("wave.part_from_s"),
                        String::new(),
                        Some(from),
                        Some(file),
                        locked,
                        move |t, v| {
                            if let Some(v) = v {
                                *t = part_edit::edit(t, |s| s.trim_part(part, round_ms(v), to, file)).0;
                            }
                        },
                        window,
                        cx,
                    );
                    let to_field = self.seconds(
                        "wf-part-to",
                        t!("wave.part_to_s"),
                        String::new(),
                        Some(to),
                        Some(file),
                        locked,
                        move |t, v| {
                            if let Some(v) = v {
                                *t = part_edit::edit(t, |s| s.trim_part(part, from, round_ms(v), file)).0;
                            }
                        },
                        window,
                        cx,
                    );
                    let spec = NumberSpec {
                        min: Some(1.0),
                        max: Some(999.0),
                        step: 1.0,
                        integer: true,
                        optional: false,
                    };
                    let times_field = self.number(
                        "wf-part-times",
                        t!("wave.part_plays"),
                        String::new(),
                        spec,
                        Some(f64::from(times)),
                        None,
                        locked,
                        move |t, v| {
                            if let Some(v) = v {
                                let n = v.round().clamp(1.0, 999.0) as u32;
                                *t = part_edit::edit(t, |s| s.set_part_times(part, n, file)).0;
                            }
                        },
                        window,
                        cx,
                    );
                    let spec = NumberSpec {
                        min: Some(PART_GAIN_MIN),
                        max: Some(PART_GAIN_MAX),
                        step: 0.5,
                        integer: false,
                        optional: false,
                    };
                    let level_field = self.number(
                        "wf-part-level",
                        t!("wave.part_level"),
                        String::new(),
                        spec,
                        Some(item.gain_db()),
                        None,
                        locked,
                        move |t, v| {
                            if let Some(v) = v {
                                *t = part_edit::with_gain(t, part, v);
                            }
                        },
                        window,
                        cx,
                    );
                    fields = fields
                        .child(column(t!("wave.part_from_s"), from_field))
                        .child(column(t!("wave.part_to_s"), to_field))
                        .child(column(t!("wave.part_plays"), times_field))
                        .child(column(t!("wave.part_level"), level_field));
                }
                Material::Silence { silence } => {
                    let length = self.seconds(
                        "wf-part-length",
                        t!("wave.part_length_s"),
                        String::new(),
                        Some(silence),
                        None,
                        locked,
                        move |t, v| {
                            if let Some(v) = v.filter(|v| *v > 0.0) {
                                *t = part_edit::edit(t, |s| s.trim_part(part, 0.0, round_ms(v), file)).0;
                            }
                        },
                        window,
                        cx,
                    );
                    fields = fields.child(column(t!("wave.part_length_s"), length));
                }
            }
            let (fade, before, status) = self.fade_fields(&parts, part, file, locked, window, cx);
            let fields = fields.child(fade).child(before);
            div().flex().flex_col().gap(space(2.0)).child(fields).child(status)
        });
        bar.child(list).children(fields)
    }

    /// The fields of the fade into part `part` (its length, empty the default, and how much of it lies before the
    /// split, empty placed by itself; in ms, named by the kind of join, off where the file only goes on), and the line
    /// saying how the part joins the one before.
    fn fade_fields(
        &self,
        parts: &[jq_show::Part],
        part: usize,
        file: f64,
        locked: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (impl IntoElement, impl IntoElement, impl IntoElement) {
        let shown = self.shown(cx);
        let join = sound_of(&shown).join_into(part, file);
        let item = parts[part];
        let kind = join.map(|(kind, _)| kind);
        let off = locked || matches!(kind, None | Some(Join::Same));
        let (default, label) = match kind {
            Some(Join::Level) => (DEFAULT_LEVEL_FADE, t!("wave.level_fade_ms")),
            _ => (MIN_FADE, t!("wave.crossfade_ms")),
        };
        let ms = |secs: f64| (secs * 1000.0).round();
        let spec =
            NumberSpec { min: Some(0.0), max: Some(60_000.0), step: 1.0, integer: true, optional: true };
        let auto = |value: f64| t!("wave.auto_ms", ms = ms(value));
        let fade = self.number(
            "wf-part-fade",
            label.clone(),
            auto(default),
            spec,
            item.fade.map(ms),
            Some(ms(default)),
            off,
            move |t, v| {
                let before = t.parts.get(part).and_then(|part| part.fade_before);
                *t = part_edit::with_fade(t, part, v.map(|ms| ms / 1000.0), before);
            },
            window,
            cx,
        );
        let resolved_before = join.map_or(0.0, |(_, pass)| pass.before);
        let before = self.number(
            "wf-part-fade-before",
            t!("wave.fade_before_ms"),
            auto(resolved_before),
            spec,
            item.fade_before.map(ms),
            Some(ms(resolved_before)),
            off,
            move |t, v| {
                let fade = t.parts.get(part).and_then(|part| part.fade);
                *t = part_edit::with_fade(t, part, fade, v.map(|ms| ms / 1000.0));
            },
            window,
            cx,
        );
        let column = |label: String, control: Entity<NumberField>| {
            div().w(space(40.0)).child(field(div().child(label), control))
        };
        let message = match kind {
            _ if part == 0 => t!("wave.join_first"),
            Some(Join::Same) => t!("wave.join_same"),
            Some(Join::Level) => t!("wave.join_level"),
            Some(Join::Jump) => t!("wave.join_jump", number = part),
            None => String::new(),
        };
        let status = div()
            .id("wf-join")
            .role(gpui_kit::Role::Status)
            .aria_value(SharedString::from(message.clone()))
            .text(text::XS)
            .text_color(rgb(color::MUTED_FOREGROUND))
            .child(message)
            .test_support();
        (column(label, fade), column(t!("wave.fade_before_ms"), before), status)
    }

    /// The fields: start, end, the fades, the end fade and curve; beside them vamps and marks. A playlist item has only
    /// start, end and the fades (its fade-out is no end fade, so it is not placed on the waveform).
    fn times(
        &self,
        here: Option<f64>,
        duration: f64,
        locked: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui_kit::AnyElement {
        let times = self.shown(cx);
        // Start and end lie within the file, once its length is known.
        let length = (duration > 0.0).then_some(duration);
        let row = |field: Entity<NumberField>, button: gpui_kit::AnyElement| {
            div().flex().gap(space(1.5)).child(div().flex_1().min_w_0().child(field)).child(button)
        };
        let start_field = self.seconds(
            "wf-start",
            t!("wave.start_s"),
            t!("overrides.file_start"),
            Some(times.start),
            length,
            locked,
            |t, v| t.start = round_ms(v.unwrap_or(0.0)),
            window,
            cx,
        );
        let end_field = self.seconds(
            "wf-end",
            t!("wave.end_s"),
            t!("overrides.file_end"),
            times.end,
            length,
            locked,
            |t, v| t.end = v.map(round_ms),
            window,
            cx,
        );
        let fade_in_field = self.seconds(
            "wf-fade-in",
            t!("wave.fade_in_s"),
            String::new(),
            Some(times.fade_in),
            None,
            locked,
            |t, v| t.fade_in = round_ms(v.unwrap_or(0.0)),
            window,
            cx,
        );
        let fade_out_field = self.seconds(
            "wf-fade-out",
            t!("wave.fade_out_s"),
            String::new(),
            Some(times.fade_out),
            None,
            locked,
            |t, v| t.fade_out = round_ms(v.unwrap_or(0.0)),
            window,
            cx,
        );
        let start_here = self
            .at_here(
                "wf-start-here",
                Tip::new(t!("wave.set_start")).keys(PlayerKey::Start.name()),
                t!("wave.start_to_pos"),
                here,
                locked,
                move |t, at| start_at(t, at, duration),
                cx,
            )
            .into_any_element();
        let end_here = self
            .at_here(
                "wf-end-here",
                Tip::new(t!("wave.set_end")).keys(PlayerKey::End.name()),
                t!("wave.end_to_pos"),
                here,
                locked,
                end_at,
                cx,
            )
            .into_any_element();
        let fade_in_here = self
            .at_here(
                "wf-fade-in-here",
                Tip::new(t!("wave.set_fade_in")),
                t!("wave.fade_in_to_pos"),
                here,
                locked,
                |t, at| t.fade_in = round_ms((at - t.start).max(0.0)),
                cx,
            )
            .into_any_element();
        let fade_out_here = self
            .at_here(
                "wf-fade-out-here",
                Tip::new(t!("wave.set_fade_out")),
                t!("wave.fade_out_from_pos"),
                here,
                locked,
                move |t, at| {
                    t.fade_out = round_ms((end_of(t, duration) - at).max(0.0));
                    t.end_fade = true;
                },
                cx,
            )
            .into_any_element();
        let this = cx.entity().downgrade();
        let end_fade =
            checkbox("wf-end-fade", times.end_fade, locked, t!("wave.end_fade"), move |on, _, cx| {
                let _ = this.update(cx, |this, cx| this.change(|times| times.end_fade = on, cx));
            });
        let this = cx.entity().downgrade();
        let curve = select(
            "wf-curve",
            curve_choices(),
            &times.curve,
            locked,
            t!("field.curve"),
            move |curve, _, cx| {
                let _ = this.update(cx, |this, cx| this.change(|times| times.curve = curve, cx));
            },
        );
        let label = |text_: String| div().child(text_);
        let grid = div()
            .grid()
            .grid_cols(2)
            .content_start()
            .gap(space(3.0))
            .child(field(label(t!("wave.start_s")), row(start_field, start_here)))
            .child(field(label(t!("wave.end_s")), row(end_field, end_here)))
            .child(field(label(t!("wave.fade_in_s")), row(fade_in_field, fade_in_here)));
        if self.item.is_some() {
            let fade_out = div().flex().child(div().flex_1().min_w_0().child(fade_out_field));
            let left = grid.child(field(label(t!("wave.fade_out_s")), fade_out));
            return div().grid().grid_cols(2).gap(space(6.0)).min_w_0().child(left).into_any_element();
        }
        let left = grid
            .child(field(label(t!("wave.fade_out_s")), row(fade_out_field, fade_out_here)))
            .child(div().self_end().pb(space(2.0)).child(end_fade))
            .child(field(label(t!("field.curve")), curve));

        let vamps: Vec<_> = (0..times.vamps.len())
            .map(|i| self.vamp_row(i, &times.vamps, here, locked, window, cx).into_any_element())
            .collect();
        let add_vamp = div().id("wf-vamp-add-tip").flex().with_tip(Tip::new(t!("wave.add_vamp_tip"))).child(
            outline("wf-vamp-add", !locked)
                .accessibility_label(t!("sound_main.add_vamp"))
                .on_click(Self::on_press(
                    move |this, cx| {
                        this.change(
                            |times| {
                                // At the position (or after the last vamp), 4 s long.
                                let after = times.vamps.last().map_or(times.start, |vamp| vamp.end);
                                let from = here.unwrap_or(after);
                                times.vamps.push(Vamp { start: from, end: round_ms(from + 4.0) });
                                times.vamps.sort_by(|left, right| left.start.total_cmp(&right.start));
                            },
                            cx,
                        );
                    },
                    cx,
                ))
                .child(outline_content().child(t!("sound_main.add_vamp"))),
        );
        let this = cx.entity().downgrade();
        let marks = mark_list(
            "wf",
            &times.marks,
            here,
            Tip::new(t!("wave.mark_tip")).keys(PlayerKey::Mark.name()),
            locked,
            move |marks, _, cx| {
                let _ = this.update(cx, |this, cx| this.change(|times| times.marks = marks, cx));
            },
            window,
            cx,
        );
        let caption =
            |text_: String| div().text(text::XS).text_color(rgb(color::MUTED_FOREGROUND)).child(text_);
        let lists = div()
            .flex()
            .flex_col()
            .gap(space(3.0))
            .p(space(1.0))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(space(1.5))
                    .child(caption(t!("wave.vamps_s")))
                    .children(vamps)
                    .child(div().flex().child(add_vamp)),
            )
            .child(div().flex().flex_col().gap(space(1.5)).child(caption(t!("wave.marks_for"))).child(marks));
        let right = dialog_body(&self.scroll, |this: &mut Self| &mut this.bar, &self.bar, lists, cx)
            .id("wf-lists")
            .m(-space(1.0))
            .max_h(space(56.0))
            .min_w_0();
        div().grid().grid_cols(2).gap(space(6.0)).min_w_0().child(left).child(right).into_any_element()
    }

    fn vamp_row(
        &self,
        i: usize,
        vamps: &[Vamp],
        here: Option<f64>,
        locked: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let (number, vamp) = (i + 1, vamps[i]);
        let before: Rc<[Vamp]> = vamps.into();
        let set_edge = |times: &mut Times, at: usize, start: bool, value: f64| {
            if let Some(vamp) = times.vamps.get_mut(at) {
                if start {
                    vamp.start = value;
                } else {
                    vamp.end = value;
                }
            }
            times.vamps.sort_by(|left, right| left.start.total_cmp(&right.start));
        };
        let edge = |start: bool, window: &mut Window, cx: &mut Context<Self>| {
            let (key, name, value) = if start {
                (format!("wf-vamp-{i}-start"), t!("sound_main.vamp_start", number = number), vamp.start)
            } else {
                (format!("wf-vamp-{i}-end"), t!("sound_main.vamp_end", number = number), vamp.end)
            };
            let field = self.seconds(
                &key,
                name,
                String::new(),
                Some(value),
                None,
                locked,
                move |times, secs| {
                    if let Some(secs) = secs {
                        set_edge(times, i, start, round_ms(secs));
                    }
                },
                window,
                cx,
            );
            div().w(space(24.0)).flex_none().child(field)
        };
        let start_field = edge(true, window, cx);
        let end_field = edge(false, window, cx);
        let start_here = self.at_here(
            &format!("wf-vamp-{i}-start-here"),
            Tip::new(t!("wave.set_vamp_start")),
            t!("wave.vamp_start_to_pos", number = number),
            here,
            locked,
            {
                let before = before.clone();
                move |times, at| {
                    if let Some(i) = vamp_at(times, &before, i) {
                        set_edge(times, i, true, at);
                    }
                }
            },
            cx,
        );
        let end_here = self.at_here(
            &format!("wf-vamp-{i}-end-here"),
            Tip::new(t!("wave.set_vamp_end")),
            t!("wave.vamp_end_to_pos", number = number),
            here,
            locked,
            {
                let before = before.clone();
                move |times, at| {
                    if let Some(i) = vamp_at(times, &before, i) {
                        set_edge(times, i, false, at);
                    }
                }
            },
            cx,
        );
        let play = div()
            .id(("wf-vamp-play-tip", i))
            .flex()
            .with_tip(Tip::new(t!("wave.play_loop_tip", secs = LOOP_LEAD)))
            .child(
                ghost(("wf-vamp-play", i), self.preview_set(cx) && vamp.start < vamp.end)
                    .size(space(7.0))
                    .flex_none()
                    .rounded(radius::MD)
                    .accessibility_label(t!("wave.play_loop", number = number))
                    .on_click(Self::on_press(
                        {
                            let before = before.clone();
                            move |this, cx| {
                                // Where the vamp is once what was typed is in the draft.
                                if let Some(vamp) =
                                    vamp_at(&this.draft, &before, i).map(|at| this.draft.vamps[at])
                                {
                                    this.play_loop(vamp, cx);
                                }
                            }
                        },
                        cx,
                    ))
                    .child(div().flex().child(icon(Icon::SpeakerHighFill, px(16.0)))),
            );
        let remove = ghost(("wf-vamp-remove", i), !locked)
            .size(space(7.0))
            .flex_none()
            .rounded(radius::MD)
            .accessibility_label(t!("sound_main.vamp_remove", number = number))
            .on_click(Self::on_press(
                move |this, cx| {
                    this.change(
                        |times| {
                            if let Some(i) = vamp_at(times, &before, i) {
                                times.vamps.remove(i);
                            }
                        },
                        cx,
                    )
                },
                cx,
            ))
            .child(div().flex().child(icon(Icon::X, px(16.0))));
        div()
            .id(("wf-vamp", i))
            .flex()
            .items_center()
            .gap(space(1.5))
            .child(
                div()
                    .w(space(14.0))
                    .flex_none()
                    .text(text::XS)
                    .text_color(rgb(color::VAMP_SOFT))
                    .child(t!("sound_main.vamp", number = number)),
            )
            .child(start_field)
            .child(start_here)
            .child(div().text_color(rgb(color::MUTED_FOREGROUND)).child("–"))
            .child(end_field)
            .child(end_here)
            .child(play)
            .child(remove)
            .test_support()
    }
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
            let name = file.rsplit(['/', '\\']).next().unwrap_or_default();
            format!(" · {}", t!("overrides.item", number = index + 1, file = name))
        });
        format!("{} · {title}{}", t!("wave.title", number = number), item.unwrap_or_default()).into()
    }

    fn initial_focus(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }

    fn own_focus(&self) -> Option<FocusHandle> {
        Some(self.focus.clone())
    }

    fn request_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        leave(Self::draft_state, &self.host, Self::apply, window, cx);
    }

    fn claims_undo(&self) -> bool {
        true
    }

    /// One step of the draft's history; not while a handle is dragged.
    fn undo(&mut self, redo: bool, _: &mut Window, cx: &mut Context<Self>) {
        if self.locked(cx) || self.timeline.read(cx).dragged().is_some() {
            return;
        }
        let current = self.draft.clone();
        let next = if redo { self.history.redo(current) } else { self.history.undo(current) };
        if let Some(next) = next {
            let parts_changed = next.parts != self.draft.parts;
            self.draft = next;
            if parts_changed {
                self.replay(None, cx);
            }
            cx.notify();
        }
    }

    fn has_player(&self) -> bool {
        true
    }

    fn player(&mut self, key: PlayerKey, _: &mut Window, cx: &mut Context<Self>) {
        let duration = self.timeline.read(cx).duration(cx);
        let here = self.here(cx);
        match key {
            PlayerKey::Play => {
                if self.preview_set(cx) {
                    self.toggle_play(cx);
                }
            }
            PlayerKey::Mark if self.item.is_some() => {}
            PlayerKey::Start | PlayerKey::End | PlayerKey::Mark => {
                let Some(at) = here else { return };
                self.change(
                    |times| match key {
                        PlayerKey::Start => start_at(times, at, duration),
                        PlayerKey::End => end_at(times, at),
                        _ => times.marks = with_mark(&times.marks, at),
                    },
                    cx,
                );
            }
            PlayerKey::Split => {
                if let Some(at) = here {
                    self.split(at, cx);
                }
            }
            PlayerKey::Remove => self.remove_part(cx),
            PlayerKey::Duplicate => self.duplicate_part(cx),
            PlayerKey::Earlier => self.move_part(false, cx),
            PlayerKey::Later => self.move_part(true, cx),
        }
    }
}

impl Render for WaveformDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let draft = self.draft_state(cx);
        let locked = draft.locked;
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
            file: sound.file.clone(),
            version,
            file_duration,
            times: self.draft.clone(),
            locked,
            marks: self.item.is_none(),
            playhead: store
                .state
                .preview
                .as_ref()
                .filter(|p| p.cue == self.cue && p.playing)
                .map(|p| p.position),
            floor_db: show.view.show.level_limits.min_db,
        };
        let rate = sound.speed.rate;
        let title = self.label(cx);
        self.timeline.update(cx, |timeline, cx| timeline.show(shown, cx));
        let duration = self.timeline.read(cx).duration(cx);
        let here = self.here(cx);

        let header_title = div().flex().items_baseline().child(title).when(locked, |this| {
            this.child(
                div()
                    .ml(space(2.0))
                    .font_weight(gpui_kit::FontWeight::NORMAL)
                    .text_color(rgb(color::MUTED_FOREGROUND))
                    .child(t!("wave.locked")),
            )
        });
        let hints = div()
            .text(text::XS)
            .text_color(rgb(color::MUTED_FOREGROUND))
            .flex()
            .flex_wrap()
            .items_center()
            .gap(space(1.0))
            .when(self.item.is_none(), |this| this.child(format!("{} ·", t!("wave.hint_double"))))
            .child(kbd_with(format!("{} +", t!("key.ctrl")), icon(Icon::MouseScroll, px(12.0))))
            .child(format!("{} ·", t!("wave.hint_zoom")))
            .child(kbd(t!("key.space")))
            .child(t!("wave.hint_play"));
        let rate_hint = (rate != 100.0)
            .then(|| hint(t!("wave.rate_hint", rate = rate_label(rate))).text_color(rgb(color::FADE)));
        let warnings = if locked { Vec::new() } else { self.warnings(cx) };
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

        let body = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .gap(space(3.0))
            .p(space(4.0))
            .child(self.toolbar(duration, locked, cx))
            .child(self.timeline.clone())
            .child(self.parts_bar(here, locked, window, cx))
            .child(hints)
            .children(rate_hint)
            .child(self.times(here, duration, locked, window, cx))
            .children(warnings);
        let height = (window.viewport_size().height - space(8.0)).min(px(HEIGHT));
        dialog_box("waveform-dialog", px(WIDTH), window)
            .track_focus(&self.focus)
            .h(height)
            .child(dialog_header_with(header_title).child(closer(&self.close, cx)))
            .child(body)
            .child(edit_footer_with(draft, t!("common.done"), String::new(), Self::cancel, Self::apply, cx))
            .test_support()
            .into_any_element()
    }
}

/// A key with a text and an icon in it, drawn as [`kbd`] draws one.
fn kbd_with(label: String, glyph: impl IntoElement) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .gap(space(1.0))
        .rounded(radius::SM)
        .border_1()
        .border_color(rgb(color::INPUT))
        .px(space(1.5))
        .py(px(1.0))
        .font_family(font::MONO)
        .text_size(px(11.0))
        .line_height(px(16.5))
        .whitespace_nowrap()
        .text_color(rgb(color::FOREGROUND))
        .child(label)
        .child(glyph)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::mpsc::Receiver;

    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{
        Bounds, Modifiers, PinchEvent, Pixels, PlatformInput, ScrollDelta, ScrollEvent, TestAppContext,
        WindowHandle, point,
    };
    use jq_backend::channel::Backend;

    use super::*;
    use crate::model::{CueInfo, ShowModel, View};
    use crate::waveform::Stretch;
    use crate::waveform::peaks::Load;

    /// The dialog on a sound cue of 40 s with an end fade, its peaks read.
    fn dialog(
        cx: &mut TestAppContext,
        show_mode: bool,
    ) -> (WindowHandle<WaveformDialog>, Receiver<Request>, CueId) {
        let kind =
            serde_json::json!({ "type": "sound", "file": "rain.wav", "end_fade": true, "fade_out": 2.0 });
        dialog_of(cx, show_mode, kind)
    }

    /// The dialog on a sound cue of 40 s with 0–10, 20–30 and 30–40 s of the file as its parts.
    fn dialog_with_parts(
        cx: &mut TestAppContext,
        show_mode: bool,
    ) -> (WindowHandle<WaveformDialog>, Receiver<Request>, CueId) {
        let kind = serde_json::json!({
            "type": "sound",
            "file": "rain.wav",
            "parts": [{ "from": 0, "to": 10 }, { "from": 20, "to": 30 }, { "from": 30, "to": 40 }],
        });
        dialog_of(cx, show_mode, kind)
    }

    fn dialog_of(
        cx: &mut TestAppContext,
        show_mode: bool,
        kind: serde_json::Value,
    ) -> (WindowHandle<WaveformDialog>, Receiver<Request>, CueId) {
        dialog_and(cx, show_mode, kind, |_| Vec::new())
    }

    /// [`dialog_of`] with the cues `others` gives (for the id of the sound cue) after it in the show.
    fn dialog_and(
        cx: &mut TestAppContext,
        show_mode: bool,
        kind: serde_json::Value,
        others: impl FnOnce(CueId) -> Vec<Cue>,
    ) -> (WindowHandle<WaveformDialog>, Receiver<Request>, CueId) {
        crate::theme::init_test(cx);
        let cue = Cue::new(serde_json::from_value(kind).unwrap());
        let id = cue.id;
        let (tx, rx) = std::sync::mpsc::channel();
        let mut view = View { media_dir: "media".into(), ..View::default() };
        view.show.cues = std::iter::once(cue).chain(others(id)).collect();
        view.settings.show_mode = show_mode;
        view.settings.preview_channel = Some(1);
        view.cue_info
            .insert(id, CueInfo { file_duration: Some(40.0), file_version: 1, ..CueInfo::default() });
        let store = cx.new(|_| Store::new(Backend::new(tx), Some(ShowModel::new(view))));
        let peaks = Stretch { from: 0.0, to: 40.0, peaks: vec![0.5; 8000] };
        cx.update(|cx| {
            Peaks::put(std::path::Path::new("media"), "rain.wav", 1, 8000, Load::Ready(Arc::new(peaks)), cx)
        });
        let window =
            cx.add_window(|_, cx| WaveformDialog::new(store, WeakEntity::new_invalid(), id, None, cx));
        cx.update_window(window.into(), |_, window, cx| {
            // The first frame lays the timeline out, the second places what is on it.
            window.render_frame(cx);
            window.render_frame(cx);
        })
        .unwrap();
        (window, rx, id)
    }

    /// The middle of the file lane above a cue with parts, below the timeline's top border.
    const FILE_LANE_MIDDLE: f32 = 22.0;

    /// Window x of `secs` on the whole file's timeline (inside its 1 px border).
    fn x_of(area: Bounds<Pixels>, secs: f32) -> Pixels {
        area.origin.x + px(1.0) + (area.size.width - px(2.0)) * (secs / 40.0)
    }

    /// Window x of cue time `secs` on the timeline of a cue `length` seconds long.
    fn x_in(area: Bounds<Pixels>, secs: f32, length: f32) -> Pixels {
        area.origin.x + px(1.0) + (area.size.width - px(2.0)) * (secs / length)
    }

    fn parts(window: WindowHandle<WaveformDialog>, cx: &mut TestAppContext) -> Vec<(f64, f64)> {
        let parts = window.read_with(cx, |dialog, _| dialog.draft.parts.clone()).unwrap();
        parts
            .iter()
            .map(|part| {
                part.range(40.0)
                    .map(|(from, to)| ((from * 100.0).round() / 100.0, (to * 100.0).round() / 100.0))
                    .unwrap()
            })
            .collect()
    }

    fn selected(window: WindowHandle<WaveformDialog>, cx: &mut TestAppContext) -> Option<usize> {
        window.read_with(cx, |dialog, cx| dialog.timeline.read(cx).selected()).unwrap()
    }

    fn press(window: WindowHandle<WaveformDialog>, key: PlayerKey, cx: &mut TestAppContext) {
        window.update(cx, |dialog, window, cx| dialog.player(key, window, cx)).unwrap();
        cx.update_window(window.into(), |_, window, cx| window.render_frame(cx)).unwrap();
    }

    fn updates(rx: &Receiver<Request>) -> Vec<Cue> {
        rx.try_iter()
            .filter_map(|request| match request {
                Request::Edit(op, _) => match *op {
                    EditOp::UpdateCue { cue } => Some(*cue),
                    _ => None,
                },
                _ => None,
            })
            .collect()
    }

    /// A fade handle dragged goes into the draft only; undo and redo step through it; "Done" sends it as one edit.
    #[gpui_kit::test]
    fn a_dragged_fade_is_undone_and_applied_once(cx: &mut TestAppContext) {
        let (window, rx, _) = dialog(cx, false);
        cx.update_window(window.into(), |_, window, cx| {
            for id in ["timeline-start", "timeline-end", "timeline-fade-in", "timeline-fade-out", "wave-play"]
            {
                assert!(window.try_find(id).is_some(), "{id}");
            }
            let area = window.find("timeline").bounds();
            let from = window.find("timeline-fade-in").bounds().center();
            window.drag(from, point(x_of(area, 4.0), from.y), cx);
        })
        .unwrap();
        let fade_in =
            |cx: &mut TestAppContext| window.read_with(cx, |dialog, _| dialog.draft.fade_in).unwrap();
        assert!((fade_in(cx) - 4.0).abs() < 0.1, "{}", fade_in(cx));
        assert!(updates(&rx).is_empty(), "only the draft");
        window.update(cx, |dialog, window, cx| dialog.undo(false, window, cx)).unwrap();
        assert_eq!(fade_in(cx), 0.0);
        window.update(cx, |dialog, window, cx| dialog.undo(true, window, cx)).unwrap();
        assert!((fade_in(cx) - 4.0).abs() < 0.1);
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.click("dialog-apply", cx);
        })
        .unwrap();
        let sent = updates(&rx);
        let [cue] = sent.as_slice() else { panic!("one update: {sent:?}") };
        let CueKind::Sound(sound) = &cue.kind else { panic!("a sound cue") };
        assert!((sound.fade_in - 4.0).abs() < 0.1);
        assert_eq!(sound.fade_out, 2.0);
    }

    /// A click places the cursor; the crosshair sets the start there; Space plays from it; the zoom doubles.
    #[gpui_kit::test]
    fn the_cursor_sets_the_start_and_space_plays_from_it(cx: &mut TestAppContext) {
        let (window, rx, id) = dialog(cx, false);
        cx.update_window(window.into(), |_, window, cx| {
            let area = window.find("timeline").bounds();
            window.click_at("timeline", point(x_of(area, 10.0) - area.origin.x, area.size.height / 2.0), cx);
            window.render_frame(cx);
            window.click("wf-start-here", cx);
        })
        .unwrap();
        let (cursor, start) = window
            .read_with(cx, |dialog, cx| (dialog.timeline.read(cx).cursor(), dialog.draft.start))
            .unwrap();
        let cursor = cursor.expect("a cursor");
        assert!((cursor - 10.0).abs() < 0.1, "{cursor}");
        assert_eq!(start, cursor);
        rx.try_iter().for_each(drop);
        window.update(cx, |dialog, window, cx| dialog.player(PlayerKey::Play, window, cx)).unwrap();
        let played: Vec<_> = rx
            .try_iter()
            .filter_map(|request| match request {
                Request::PreviewDraft(cue, _, at, until) => Some((cue, at, until)),
                _ => None,
            })
            .collect();
        assert_eq!(played, [(id, cursor, None)]);
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.click("wave-zoom-in-button", cx);
            window.render_frame(cx);
        })
        .unwrap();
        assert_eq!(window.read_with(cx, |dialog, cx| dialog.timeline.read(cx).zoom()).unwrap(), 2.0);
    }

    /// Zoomed in, a wheel's notch glides sideways; Ctrl+wheel and a pinch zoom, the time under the pointer staying.
    /// A finger drags the handles and the scrollbar; elsewhere on the waveform it scrolls or pinches.
    #[gpui_kit::test]
    fn handles_and_scrollbar_take_a_finger(cx: &mut TestAppContext) {
        for show_mode in [false, true] {
            let (window, _rx, _) = dialog(cx, show_mode);
            cx.update_window(window.into(), |_, window, _| {
                let area = window.find("timeline").bounds();
                let start = point(x_of(area, 0.0) + px(1.0), area.center().y);
                assert_eq!(window.takes_touch_drag(start), !show_mode, "locked in show mode");
                assert!(!window.takes_touch_drag(area.center()));
            })
            .unwrap();
            window
                .update(cx, |dialog, _, cx| {
                    dialog.timeline.update(cx, |timeline, cx| timeline.set_zoom(4.0, None, cx))
                })
                .unwrap();
            cx.update_window(window.into(), |_, window, cx| {
                window.hover("timeline", cx);
                window.render_frame(cx);
                let bar = window.find("timeline-scrollbar").bounds();
                assert!(window.takes_touch_drag(bar.center()));
            })
            .unwrap();
        }
    }

    #[gpui_kit::test]
    fn the_wheel_scrolls_and_a_pinch_zooms(cx: &mut TestAppContext) {
        let (window, _rx, _) = dialog(cx, false);
        let area = cx.update_window(window.into(), |_, window, _| window.find("timeline").bounds()).unwrap();
        let at = point(x_of(area, 10.0), area.center().y);
        let send = |cx: &mut TestAppContext, event: PlatformInput| {
            cx.update_window(window.into(), |_, window, cx| {
                window.dispatch_event(event, cx);
                window.render_frame(cx);
            })
            .unwrap();
        };
        let wheel = |lines: f32, modifiers: Modifiers| {
            PlatformInput::Scroll(ScrollEvent {
                position: at,
                delta: ScrollDelta::Lines(point(0.0, lines)),
                modifiers,
                ..Default::default()
            })
        };
        let pinch =
            |delta: f32| PlatformInput::Pinch(PinchEvent { position: at, delta, ..Default::default() });
        let zoom = |cx: &mut TestAppContext| {
            window.read_with(cx, |dialog, cx| dialog.timeline.read(cx).zoom()).unwrap()
        };
        // The cursor a click at the pointer sets: the time there.
        let time = |cx: &mut TestAppContext| {
            cx.update_window(window.into(), |_, window, cx| {
                window.click_at("timeline", at - area.origin, cx);
                window.render_frame(cx);
            })
            .unwrap();
            window.read_with(cx, |dialog, cx| dialog.timeline.read(cx).cursor()).unwrap().expect("a cursor")
        };

        send(cx, wheel(-3.0, Modifiers::default()));
        assert_eq!(zoom(cx), 1.0);
        send(cx, pinch(1.0));
        assert!((zoom(cx) - 2.0).abs() < 1e-6, "{}", zoom(cx));
        assert!((time(cx) - 10.0).abs() < 0.1, "{}", time(cx));

        send(cx, wheel(-3.0, Modifiers::default()));
        std::thread::sleep(crate::widgets::WHEEL_GLIDE * 2);
        cx.update_window(window.into(), |_, window, cx| {
            window.refresh();
            window.render_frame(cx);
        })
        .unwrap();
        assert!(time(cx) > 10.5, "later in the file: {}", time(cx));

        send(cx, pinch(-0.5));
        assert!((zoom(cx) - 1.0).abs() < 1e-6, "{}", zoom(cx));
        send(cx, wheel(3.0, Modifiers::control()));
        assert!(zoom(cx) > 1.0);
    }

    /// I, O and M set the start, the end and a mark at the cursor; nothing in show mode, nor without a cursor.
    #[gpui_kit::test]
    fn the_keys_set_times_at_the_cursor(cx: &mut TestAppContext) {
        for show_mode in [false, true] {
            let (window, _rx, _) = dialog(cx, show_mode);
            let press = |key: PlayerKey, cx: &mut TestAppContext| {
                window.update(cx, |dialog, window, cx| dialog.player(key, window, cx)).unwrap();
                window.read_with(cx, |dialog, _| dialog.draft.clone()).unwrap()
            };
            let click = |secs: f32, cx: &mut TestAppContext| {
                cx.update_window(window.into(), |_, window, cx| {
                    let area = window.find("timeline").bounds();
                    let at = point(x_of(area, secs) - area.origin.x, area.size.height / 2.0);
                    window.click_at("timeline", at, cx);
                    window.render_frame(cx);
                })
                .unwrap();
            };
            let before = press(PlayerKey::Mark, cx);
            assert!(before.marks.is_empty(), "no cursor");
            click(10.0, cx);
            press(PlayerKey::Start, cx);
            click(20.0, cx);
            press(PlayerKey::Mark, cx);
            let times = press(PlayerKey::End, cx);
            if show_mode {
                assert_eq!(times, before);
                continue;
            }
            assert!((times.start - 10.0).abs() < 0.1, "{times:?}");
            assert!(times.end.is_some_and(|end| (end - 20.0).abs() < 0.1), "{times:?}");
            assert_eq!(times.marks, [times.end.unwrap()]);
        }
    }

    /// Show mode: no handles, nothing changes, the file still plays.
    #[gpui_kit::test]
    fn show_mode_only_plays(cx: &mut TestAppContext) {
        let (window, rx, _) = dialog(cx, true);
        cx.update_window(window.into(), |_, window, cx| {
            assert!(window.try_find("timeline-start").is_none());
            assert!(window.try_find("wave-play").is_some());
            let area = window.find("timeline").bounds();
            window.click_at("timeline", point(x_of(area, 10.0) - area.origin.x, area.size.height / 2.0), cx);
            window.render_frame(cx);
            window.click("wf-start-here", cx);
            window.click("dialog-apply", cx);
        })
        .unwrap();
        assert_eq!(window.read_with(cx, |dialog, _| dialog.draft.start).unwrap(), 0.0);
        assert!(updates(&rx).is_empty());
    }

    /// A time still being typed goes with "Done".
    #[gpui_kit::test]
    fn done_takes_the_time_being_typed(cx: &mut TestAppContext) {
        let (window, rx, _) = dialog(cx, false);
        crate::dialogs::test_support::type_into_field(window, &t!("wave.start_s"), "5", cx);
        cx.update_window(window.into(), |_, window, cx| window.click("dialog-apply", cx)).unwrap();
        let sent = updates(&rx);
        let [cue] = sent.as_slice() else { panic!("one update: {sent:?}") };
        let CueKind::Sound(sound) = &cue.kind else { panic!("a sound cue") };
        assert_eq!(sound.start, 5.0);
    }

    /// Removing a vamp while a time of another is being typed: the typed one stays with its new time.
    #[gpui_kit::test]
    fn removing_a_vamp_keeps_the_time_typed_in_another(cx: &mut TestAppContext) {
        let (window, _rx, _) = dialog(cx, false);
        window
            .update(cx, |dialog, _, cx| {
                dialog.draft.vamps = vec![Vamp { start: 4.0, end: 8.0 }, Vamp { start: 10.0, end: 12.0 }];
                cx.notify();
            })
            .unwrap();
        // Typed so that the second vamp comes before the first.
        crate::dialogs::test_support::type_into_field(
            window,
            &t!("sound_main.vamp_start", number = 2),
            "2",
            cx,
        );
        cx.update_window(window.into(), |_, window, cx| window.click(("wf-vamp-remove", 0usize), cx))
            .unwrap();
        cx.run_until_parked();
        let vamps = window.read_with(cx, |dialog, _| dialog.draft.vamps.clone()).unwrap();
        assert_eq!(vamps, [Vamp { start: 2.0, end: 12.0 }]);
    }

    /// A vamp's play button plays its loop point in the draft, also in show mode; the vamp is the one whose time was
    /// just typed, wherever it sorts to.
    #[gpui_kit::test]
    fn a_vamp_plays_its_loop_point(cx: &mut TestAppContext) {
        for show_mode in [false, true] {
            let (window, rx, id) = dialog(cx, show_mode);
            window
                .update(cx, |dialog, _, cx| {
                    dialog.draft.vamps = vec![Vamp { start: 4.0, end: 8.0 }, Vamp { start: 10.0, end: 12.0 }];
                    cx.notify();
                })
                .unwrap();
            if !show_mode {
                // Typed so that the second vamp comes before the first.
                crate::dialogs::test_support::type_into_field(
                    window,
                    &t!("sound_main.vamp_start", number = 2),
                    "2",
                    cx,
                );
            }
            rx.try_iter().for_each(drop);
            cx.update_window(window.into(), |_, window, cx| window.click(("wf-vamp-play", 1usize), cx))
                .unwrap();
            cx.run_until_parked();
            let played: Vec<_> = rx
                .try_iter()
                .filter_map(|request| match request {
                    Request::PreviewVamp(cue, sound, vamp, lead) => {
                        Some((cue, sound.vamps.len(), vamp, lead))
                    }
                    _ => None,
                })
                .collect();
            let vamp =
                if show_mode { Vamp { start: 10.0, end: 12.0 } } else { Vamp { start: 2.0, end: 12.0 } };
            assert_eq!(played, [(id, 2, vamp, LOOP_LEAD)], "show mode: {show_mode}");
        }
    }

    /// S splits where the cursor is (the first cut first), Ctrl+D copies the selected part, Alt+arrows move it,
    /// Delete removes it; undo and redo step through it; the preview plays the draft; "Done" sends the parts once.
    #[gpui_kit::test]
    fn the_keys_split_copy_move_and_remove_parts(cx: &mut TestAppContext) {
        let (window, rx, id) = dialog(cx, false);
        cx.update_window(window.into(), |_, window, cx| {
            assert!(window.try_find("wf-part-remove-button").is_none(), "no parts yet");
            let area = window.find("timeline").bounds();
            window.click_at("timeline", point(x_of(area, 10.0) - area.origin.x, area.size.height / 2.0), cx);
            window.render_frame(cx);
        })
        .unwrap();
        press(window, PlayerKey::Split, cx);
        assert_eq!(parts(window, cx), [(0.0, 10.0), (10.0, 40.0)]);
        assert_eq!(selected(window, cx), Some(1), "the part after the split");
        cx.update_window(window.into(), |_, window, _| {
            for id in ["timeline-pick", "timeline-selected", "timeline-part-start", "timeline-part-end"] {
                assert_eq!(window.try_find(id).is_some(), id != "timeline-pick", "{id}");
            }
            assert!(window.try_find(("timeline-header", 1usize)).is_some());
            assert!(window.try_find(("wf-part", 1usize)).is_some(), "the list of parts");
        })
        .unwrap();
        press(window, PlayerKey::Duplicate, cx);
        assert_eq!(parts(window, cx), [(0.0, 10.0), (10.0, 40.0), (10.0, 40.0)]);
        assert_eq!(selected(window, cx), Some(2));
        cx.update_window(window.into(), |_, window, cx| window.click(("wf-part", 0usize), cx)).unwrap();
        assert_eq!(selected(window, cx), Some(0), "selected in the list");
        press(window, PlayerKey::Later, cx);
        assert_eq!(parts(window, cx), [(10.0, 40.0), (0.0, 10.0), (10.0, 40.0)]);
        assert_eq!(selected(window, cx), Some(1));
        press(window, PlayerKey::Earlier, cx);
        press(window, PlayerKey::Earlier, cx);
        assert_eq!(parts(window, cx), [(0.0, 10.0), (10.0, 40.0), (10.0, 40.0)], "not before the first");
        press(window, PlayerKey::Remove, cx);
        assert_eq!(parts(window, cx), [(10.0, 40.0), (10.0, 40.0)]);
        window.update(cx, |dialog, window, cx| dialog.undo(false, window, cx)).unwrap();
        assert_eq!(parts(window, cx), [(0.0, 10.0), (10.0, 40.0), (10.0, 40.0)]);
        window.update(cx, |dialog, window, cx| dialog.undo(true, window, cx)).unwrap();
        assert_eq!(parts(window, cx), [(10.0, 40.0), (10.0, 40.0)]);

        rx.try_iter().for_each(drop);
        press(window, PlayerKey::Play, cx);
        let draft = window.read_with(cx, |dialog, _| dialog.draft.parts.clone()).unwrap();
        let played: Vec<_> = rx
            .try_iter()
            .filter_map(|request| match request {
                Request::PreviewDraft(cue, sound, _, _) => Some((cue, sound.parts)),
                _ => None,
            })
            .collect();
        assert_eq!(played, [(id, draft.clone())], "the draft plays");
        cx.update_window(window.into(), |_, window, cx| window.click("dialog-apply", cx)).unwrap();
        let sent = updates(&rx);
        let [cue] = sent.as_slice() else { panic!("one update: {sent:?}") };
        let CueKind::Sound(sound) = &cue.kind else { panic!("a sound cue") };
        assert_eq!(sound.parts, draft);
    }

    /// A part dragged by its header goes to the join nearest the pointer; an edge dragged trims it.
    #[gpui_kit::test]
    fn parts_move_by_their_header_and_trim_by_their_edges(cx: &mut TestAppContext) {
        let (window, _rx, _) = dialog_with_parts(cx, false);
        cx.update_window(window.into(), |_, window, cx| {
            let area = window.find("timeline").bounds();
            let from = window.find(("timeline-header", 0usize)).bounds().center();
            window.drag(from, point(x_in(area, 29.0, 30.0), from.y), cx);
        })
        .unwrap();
        assert_eq!(parts(window, cx), [(20.0, 30.0), (30.0, 40.0), (0.0, 10.0)]);
        assert_eq!(selected(window, cx), Some(2));
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            let area = window.find("timeline").bounds();
            let from = window.find("timeline-part-start").bounds().center();
            window.drag(from, point(x_in(area, 23.0, 30.0), from.y), cx);
        })
        .unwrap();
        let trimmed = parts(window, cx);
        assert!((trimmed[2].0 - 3.0).abs() < 0.1, "{trimmed:?}");
        assert_eq!(trimmed[..2], [(20.0, 30.0), (30.0, 40.0)]);
    }

    /// A stretch dragged across the file lane is inserted at the cursor.
    #[gpui_kit::test]
    fn a_stretch_of_the_file_goes_in_at_the_cursor(cx: &mut TestAppContext) {
        let (window, _rx, _) = dialog_with_parts(cx, false);
        cx.update_window(window.into(), |_, window, cx| {
            let area = window.find("timeline").bounds();
            window.click_at(
                "timeline",
                point(x_in(area, 5.0, 30.0) - area.origin.x, area.size.height - px(20.0)),
                cx,
            );
            window.render_frame(cx);
            let lane = area.origin.y + px(1.0 + FILE_LANE_MIDDLE);
            window.drag(point(x_in(area, 12.0, 40.0), lane), point(x_in(area, 16.0, 40.0), lane), cx);
            window.render_frame(cx);
            assert!(window.try_find("timeline-pick").is_some());
            window.click("wf-insert-button", cx);
        })
        .unwrap();
        let inserted = parts(window, cx);
        assert_eq!(inserted.len(), 5, "{inserted:?}");
        assert_eq!((inserted[0], inserted[2], inserted[3]), ((0.0, 5.0), (5.0, 10.0), (20.0, 30.0)));
        assert!((inserted[1].0 - 12.0).abs() < 0.1 && (inserted[1].1 - 16.0).abs() < 0.1, "{inserted:?}");
        assert_eq!(selected(window, cx), Some(1));
    }

    /// Show mode: the parts show and can be selected and played, but nothing changes.
    #[gpui_kit::test]
    fn show_mode_leaves_the_parts_alone(cx: &mut TestAppContext) {
        let (window, rx, _) = dialog_with_parts(cx, true);
        cx.update_window(window.into(), |_, window, cx| {
            window.click(("wf-part", 1usize), cx);
            window.render_frame(cx);
            assert!(window.try_find("timeline-selected").is_some());
            assert!(window.try_find("timeline-part-start").is_none(), "no edges to drag");
            let area = window.find("timeline").bounds();
            let from = window.find(("timeline-header", 1usize)).bounds().center();
            window.drag(from, point(x_in(area, 1.0, 30.0), from.y), cx);
        })
        .unwrap();
        for key in [PlayerKey::Split, PlayerKey::Remove, PlayerKey::Duplicate, PlayerKey::Earlier] {
            press(window, key, cx);
        }
        assert_eq!(parts(window, cx), [(0.0, 10.0), (20.0, 30.0), (30.0, 40.0)]);
        cx.update_window(window.into(), |_, window, cx| window.click("dialog-apply", cx)).unwrap();
        assert!(updates(&rx).is_empty());
    }
    /// Types `typed` into the field named `name` and presses Enter.
    fn type_in(window: WindowHandle<WaveformDialog>, name: &str, typed: &str, cx: &mut TestAppContext) {
        crate::dialogs::test_support::type_into_field(window, name, typed, cx);
        cx.update_window(window.into(), |_, window, cx| {
            window.press("enter", cx);
            window.render_frame(cx);
        })
        .unwrap();
    }

    fn draft(window: WindowHandle<WaveformDialog>, cx: &mut TestAppContext) -> Times {
        window.read_with(cx, |dialog, _| dialog.draft.clone()).unwrap()
    }

    /// The text field named `name`.
    fn text_field(window: &mut Window, name: &str) -> gpui_kit::test::ElementSnapshot {
        use gpui_kit::test::TestQueryExt;
        window
            .find_all_by_label(name)
            .into_iter()
            .find(|e| e.role() == Some(gpui_kit::Role::TextInput))
            .expect(name)
    }

    /// The selected part's level: dragged on its line (near 0 dB onto it, beyond the top the highest level), typed in
    /// its field; the waveform's line is only there for the selected part, and not in show mode.
    #[gpui_kit::test]
    fn a_parts_level_is_dragged_on_its_line_and_typed(cx: &mut TestAppContext) {
        let (window, _rx, _) = dialog_of(
            cx,
            false,
            serde_json::json!({ "type": "sound", "file": "rain.wav",
                "parts": [{ "from": 0, "to": 10 }, { "from": 20, "to": 30, "gain_db": -6 }] }),
        );
        cx.update_window(window.into(), |_, window, _| {
            assert!(window.try_find("timeline-level").is_none(), "nothing selected");
        })
        .unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            window.click(("wf-part", 1usize), cx);
            window.render_frame(cx);
        })
        .unwrap();
        let line_y = |db: f64, cx: &mut TestAppContext| {
            window.read_with(cx, |dialog, cx| dialog.timeline.read(cx).line_y(db)).unwrap()
        };
        let (near_zero, top, at) = (line_y(0.6, cx), line_y(30.0, cx), line_y(-6.0, cx));
        cx.update_window(window.into(), |_, window, cx| {
            let area = window.find("timeline").bounds();
            let line = window.find("timeline-level");
            assert_eq!(line.label(), Some(t!("wave.part_level_line", number = 2).as_str()));
            let from = line.bounds().center();
            assert!((f32::from(from.y - area.origin.y) - 1.0 - at).abs() < 1.0, "on its level");
            window.drag(from, point(from.x, area.origin.y + px(1.0 + near_zero)), cx);
        })
        .unwrap();
        assert_eq!(draft(window, cx).parts[1].gain_db(), 0.0, "snapped to 0 dB");
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            let area = window.find("timeline").bounds();
            let from = window.find("timeline-level").bounds().center();
            window.drag(from, point(from.x, area.origin.y + px(top - 40.0)), cx);
        })
        .unwrap();
        assert_eq!(draft(window, cx).parts[1].gain_db(), 12.0, "at most +12 dB");
        assert_eq!(draft(window, cx).parts[0].gain_db(), 0.0, "the other part stays");
        type_in(window, &t!("wave.part_level"), "-8", cx);
        assert_eq!(draft(window, cx).parts[1].gain_db(), -8.0);
        // Undo steps back through it.
        window.update(cx, |dialog, window, cx| dialog.undo(false, window, cx)).unwrap();
        assert_eq!(draft(window, cx).parts[1].gain_db(), 12.0);
    }

    /// The fade into the selected part: its fields are named by the kind of join and off where the file only goes on;
    /// its bar shifts it around the split (snapping to the middle, never off the split); a line says how it joins.
    #[gpui_kit::test]
    fn the_fade_into_a_part_is_set_in_its_fields_and_shifted_on_its_bar(cx: &mut TestAppContext) {
        let (window, _rx, _) = dialog_of(
            cx,
            false,
            serde_json::json!({ "type": "sound", "file": "rain.wav", "parts": [
                { "from": 0, "to": 10 },
                { "from": 10, "to": 20 },
                { "from": 20, "to": 30, "gain_db": -6 },
                { "from": 35, "to": 40, "fade": 2.0 },
            ] }),
        );
        let select = |part: usize, cx: &mut TestAppContext| {
            cx.update_window(window.into(), |_, window, cx| {
                window.click(("wf-part", part), cx);
                window.render_frame(cx);
                window.render_frame(cx);
            })
            .unwrap();
        };
        let join = |cx: &mut TestAppContext| {
            cx.update_window(window.into(), |_, window, _| window.find("wf-join").value().map(str::to_owned))
                .unwrap()
        };
        select(0, cx);
        assert_eq!(join(cx), Some(t!("wave.join_first")));
        assert!(
            cx.update_window(window.into(), |_, window, _| window.try_find("timeline-fade-bar").is_none())
                .unwrap()
        );
        select(1, cx);
        assert_eq!(join(cx), Some(t!("wave.join_same")));
        cx.update_window(window.into(), |_, window, _| {
            assert_eq!(
                text_field(window, &t!("wave.crossfade_ms")).disabled(),
                Some(true),
                "nothing to fade"
            );
            assert!(window.try_find("timeline-fade-bar").is_none());
        })
        .unwrap();
        select(2, cx);
        assert_eq!(join(cx), Some(t!("wave.join_level")));
        cx.update_window(window.into(), |_, window, _| {
            let field = text_field(window, &t!("wave.level_fade_ms"));
            assert_ne!(field.disabled(), Some(true));
            assert_eq!(field.placeholder(), Some(t!("wave.auto_ms", ms = 300).as_str()));
            assert!(window.try_find("timeline-fade-bar").is_some());
        })
        .unwrap();
        type_in(window, &t!("wave.level_fade_ms"), "1000", cx);
        assert_eq!(draft(window, cx).parts[2].fade, Some(1.0));

        // A jump: a crossfade of 2 s, before the split; the bar dragged half its width later centres it.
        select(3, cx);
        assert_eq!(join(cx), Some(t!("wave.join_jump", number = 3)));
        cx.update_window(window.into(), |_, window, cx| {
            let bar = window.find("timeline-fade-bar").bounds();
            let from = bar.center();
            window.drag(from, point(from.x + bar.size.width * 0.45, from.y), cx);
        })
        .unwrap();
        assert_eq!(draft(window, cx).parts[3].fade_before, Some(1.0), "snapped to the middle");
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            let from = window.find("timeline-fade-bar").bounds().center();
            window.drag(from, point(from.x + px(400.0), from.y), cx);
        })
        .unwrap();
        assert_eq!(draft(window, cx).parts[3].fade_before, Some(0.0), "all after the split, no further");
        type_in(window, &t!("wave.fade_before_ms"), "500", cx);
        assert_eq!(draft(window, cx).parts[3].fade_before, Some(0.5));
        assert_eq!(draft(window, cx).parts[3].fade, Some(2.0), "the length stays");
    }

    /// "Vamp this part" puts a vamp over exactly the selected part; a fade shifted into it is noted before "Done".
    #[gpui_kit::test]
    fn a_part_is_vamped_and_a_fade_inside_the_vamp_is_noted(cx: &mut TestAppContext) {
        let (window, _rx, _) = dialog_of(
            cx,
            false,
            serde_json::json!({ "type": "sound", "file": "rain.wav", "parts": [
                { "from": 0, "to": 10 },
                { "from": 20, "to": 30, "fade": 1.0, "fade_before": 1.0 },
            ] }),
        );
        cx.update_window(window.into(), |_, window, cx| {
            assert!(window.try_find("wf-warnings").is_none());
            window.click(("wf-part", 0usize), cx);
            window.render_frame(cx);
            window.click("wf-part-vamp-button", cx);
            window.render_frame(cx);
        })
        .unwrap();
        assert_eq!(draft(window, cx).vamps, [Vamp { start: 0.0, end: 10.0 }]);
        let note = cx
            .update_window(window.into(), |_, window, _| {
                window.find("wf-warnings").value().map(str::to_owned)
            })
            .unwrap();
        assert_eq!(note, Some(t!("wave.fade_in_vamp", number = 2)));
    }

    /// Position cues that land elsewhere after the parts changed are named before "Done" (and stay as they are).
    #[gpui_kit::test]
    fn position_cues_that_now_land_elsewhere_are_named(cx: &mut TestAppContext) {
        use jq_show::{PositionCue, PositionTo, Targets};
        let (window, _rx, _) = dialog_and(
            cx,
            false,
            serde_json::json!({ "type": "sound", "file": "rain.wav",
                "parts": [{ "from": 0, "to": 10 }, { "from": 20, "to": 30 }, { "from": 30, "to": 40 }] }),
            |id| {
                let to = |secs: f64, number: &str| {
                    let mut cue = Cue::new(CueKind::Position(PositionCue {
                        targets: Targets::Cues(vec![id]),
                        to: PositionTo::Absolute { secs },
                        crossfade_ms: 20.0,
                    }));
                    cue.number = number.into();
                    cue
                };
                vec![to(15.0, "7"), to(5.0, "8")]
            },
        );
        cx.update_window(window.into(), |_, window, cx| {
            window.click(("wf-part", 1usize), cx);
            window.render_frame(cx);
        })
        .unwrap();
        press(window, PlayerKey::Later, cx);
        let note = cx
            .update_window(window.into(), |_, window, _| {
                window.find("wf-warnings").value().map(str::to_owned)
            })
            .unwrap();
        assert_eq!(note, Some(t!("wave.moved_positions", cues = "7", count = 1)));
    }

    /// The dialog on item 2 of a playlist (a 10 s file, then the 40 s `rain.wav`), its peaks read; the store too.
    fn item_dialog(
        cx: &mut TestAppContext,
    ) -> (WindowHandle<WaveformDialog>, Receiver<Request>, CueId, Entity<Store>) {
        crate::theme::init_test(cx);
        let mut list = jq_show::PlaylistCue::new(vec!["intro.wav".into(), "rain.wav".into()]);
        list.fade_in = 1.0;
        let mut cue = Cue::new(CueKind::Playlist(list));
        cue.number = "4".into();
        let id = cue.id;
        let (tx, rx) = std::sync::mpsc::channel();
        let mut view = View { media_dir: "media".into(), ..View::default() };
        view.show.cues = vec![cue];
        view.settings.preview_channel = Some(1);
        let info = CueInfo {
            item_durations: vec![Some(10.0), Some(40.0)],
            item_versions: vec![1, 1],
            missing_items: vec![false, false],
            ..CueInfo::default()
        };
        view.cue_info.insert(id, info);
        let store = cx.new(|_| Store::new(Backend::new(tx), Some(ShowModel::new(view))));
        assert!(cx.read(|cx| can_open_item(store.read(cx), id, 1)));
        assert!(!cx.read(|cx| can_open_item(store.read(cx), id, 2)), "no third item");
        assert!(!cx.read(|cx| can_open(store.read(cx), id)), "a playlist has no waveform of its own");
        let peaks = Stretch { from: 0.0, to: 40.0, peaks: vec![0.5; 8000] };
        cx.update(|cx| {
            Peaks::put(std::path::Path::new("media"), "rain.wav", 1, 8000, Load::Ready(Arc::new(peaks)), cx)
        });
        let own = store.clone();
        let window =
            cx.add_window(|_, cx| WaveformDialog::new(own, WeakEntity::new_invalid(), id, Some(1), cx));
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.render_frame(cx);
        })
        .unwrap();
        (window, rx, id, store)
    }

    /// An item shows only what it has: no vamps, marks, end fade or curve; a double-click and M set no mark. Its parts
    /// are split as a sound cue's, the preview plays the draft under the playlist, and "Done" writes the item: its
    /// parts, its start, and as its own the fade changed.
    #[gpui_kit::test]
    fn an_items_parts_are_arranged_and_written_to_it(cx: &mut TestAppContext) {
        let (window, rx, id, _) = item_dialog(cx);
        cx.update_window(window.into(), |_, window, cx| {
            for gone in
                ["wf-vamp-add", "wf-end-fade", "wf-curve", "wf-split-marks-button", "wf-fade-out-here"]
            {
                assert!(window.try_find(gone).is_none(), "{gone}");
            }
            assert!(window.try_find("wf-fade-in-here").is_some());
            let area = window.find("timeline").bounds();
            let at = point(x_of(area, 10.0) - area.origin.x, area.size.height / 2.0);
            window.click_at("timeline", at, cx);
            window.click_at("timeline", at, cx);
            window.render_frame(cx);
        })
        .unwrap();
        press(window, PlayerKey::Mark, cx);
        assert!(draft(window, cx).marks.is_empty(), "no marks");
        let title = window.read_with(cx, |dialog, cx| dialog.label(cx)).unwrap();
        assert!(title.ends_with(&t!("overrides.item", number = 2, file = "rain.wav")), "{title}");

        press(window, PlayerKey::Split, cx);
        assert_eq!(parts(window, cx), [(0.0, 10.0), (10.0, 40.0)]);
        cx.update_window(window.into(), |_, window, _| {
            assert!(window.try_find("wf-part-vamp-button").is_none(), "no vamps");
            assert!(window.try_find("wf-part-remove-button").is_some());
        })
        .unwrap();
        press(window, PlayerKey::Later, cx);
        assert_eq!(parts(window, cx), [(0.0, 10.0), (10.0, 40.0)], "the second part is the last");
        cx.update_window(window.into(), |_, window, cx| window.click(("wf-part", 0usize), cx)).unwrap();
        press(window, PlayerKey::Later, cx);
        assert_eq!(parts(window, cx), [(10.0, 40.0), (0.0, 10.0)]);
        type_in(window, &t!("wave.start_s"), "2", cx);
        type_in(window, &t!("wave.fade_out_s"), "3", cx);

        rx.try_iter().for_each(drop);
        press(window, PlayerKey::Play, cx);
        let played: Vec<_> = rx
            .try_iter()
            .filter_map(|request| match request {
                Request::PreviewDraft(cue, sound, _, _) => Some((cue, sound.file, sound.parts.len())),
                _ => None,
            })
            .collect();
        assert_eq!(played, [(id, "rain.wav".to_owned(), 2)], "the draft of the item, under the playlist");
        cx.update_window(window.into(), |_, window, cx| window.click("dialog-apply", cx)).unwrap();
        let sent = updates(&rx);
        let [cue] = sent.as_slice() else { panic!("one update: {sent:?}") };
        let CueKind::Playlist(list) = &cue.kind else { panic!("the playlist") };
        let (first, second) = (&list.items[0], &list.items[1]);
        assert!(first.parts.is_empty() && first.overrides == jq_show::ItemOverrides::default(), "{first:?}");
        assert_eq!(second.parts, [jq_show::Part::file(10.0, 40.0), jq_show::Part::file(0.0, 10.0)]);
        assert_eq!(second.overrides.start, 2.0);
        assert_eq!(
            (second.overrides.fade_in, second.overrides.fade_out),
            (None, Some(3.0)),
            "the fade-in stays the list's"
        );
    }

    /// "Reset parts" takes all parts away as `set parts none` does: the file plays from where the cue began to where it
    /// ended; undo brings them back, and "Done" sends the cue without them.
    #[gpui_kit::test]
    fn reset_parts_plays_the_file_as_it_is(cx: &mut TestAppContext) {
        let (window, rx, _) = dialog_with_parts(cx, false);
        type_in(window, &t!("wave.start_s"), "2", cx);
        let before = draft(window, cx);
        assert_eq!(before.start, 2.0);
        cx.update_window(window.into(), |_, window, cx| window.click("wf-reset-parts-button", cx)).unwrap();
        cx.update_window(window.into(), |_, window, cx| window.render_frame(cx)).unwrap();
        let after = draft(window, cx);
        assert!(after.parts.is_empty());
        assert_eq!((after.start, after.end), (2.0, None), "from 2 s in the file to the end of the last part");
        cx.update_window(window.into(), |_, window, _| {
            assert!(window.try_find("wf-reset-parts-button").is_none(), "nothing left to reset");
        })
        .unwrap();
        window.update(cx, |dialog, window, cx| dialog.undo(false, window, cx)).unwrap();
        assert_eq!(draft(window, cx), before);
        window.update(cx, |dialog, window, cx| dialog.undo(true, window, cx)).unwrap();

        rx.try_iter().for_each(drop);
        cx.update_window(window.into(), |_, window, cx| window.click("dialog-apply", cx)).unwrap();
        let sent = updates(&rx);
        let [cue] = sent.as_slice() else { panic!("one update: {sent:?}") };
        let CueKind::Sound(sound) = &cue.kind else { panic!("a sound cue") };
        assert!(sound.parts.is_empty());
        assert_eq!((sound.start, sound.end), (2.0, None));
    }

    /// A playlist item is reset as a sound cue: "Done" writes it without parts, its end where its last part ended.
    #[gpui_kit::test]
    fn reset_parts_of_an_item(cx: &mut TestAppContext) {
        let (window, rx, _, _) = item_dialog(cx);
        cx.update_window(window.into(), |_, window, cx| {
            let area = window.find("timeline").bounds();
            window.click_at("timeline", point(x_of(area, 10.0) - area.origin.x, area.size.height / 2.0), cx);
            window.render_frame(cx);
        })
        .unwrap();
        press(window, PlayerKey::Split, cx);
        cx.update_window(window.into(), |_, window, cx| window.click(("wf-part", 1usize), cx)).unwrap();
        press(window, PlayerKey::Remove, cx);
        assert_eq!(parts(window, cx), [(0.0, 10.0)]);
        cx.update_window(window.into(), |_, window, cx| window.click("wf-reset-parts-button", cx)).unwrap();
        assert!(draft(window, cx).parts.is_empty());

        rx.try_iter().for_each(drop);
        cx.update_window(window.into(), |_, window, cx| window.click("dialog-apply", cx)).unwrap();
        let sent = updates(&rx);
        let [cue] = sent.as_slice() else { panic!("one update: {sent:?}") };
        let CueKind::Playlist(list) = &cue.kind else { panic!("the playlist") };
        let item = &list.items[1];
        assert!(item.parts.is_empty(), "{item:?}");
        assert_eq!((item.overrides.start, item.overrides.end), (0.0, Some(10.0)));
    }

    /// Another item at its place (moved, removed) closes the dialog.
    #[gpui_kit::test]
    fn another_item_at_its_place_closes_it(cx: &mut TestAppContext) {
        let (window, _rx, _, store) = item_dialog(cx);
        let dismissed = Rc::new(std::cell::Cell::new(false));
        let seen = dismissed.clone();
        window
            .update(cx, |_, _, cx| {
                cx.subscribe(&cx.entity(), move |_, _, _: &DismissEvent, _| seen.set(true)).detach()
            })
            .unwrap();
        let change = |cx: &mut TestAppContext, f: fn(&mut jq_show::PlaylistCue)| {
            store.update(cx, |store, cx| {
                let show = store.show.as_mut().unwrap();
                if let CueKind::Playlist(list) = &mut show.view.show.cues[0].kind {
                    f(list);
                }
                cx.notify();
            });
            cx.run_until_parked();
        };
        change(cx, |list| list.gap = 2.0);
        assert!(!dismissed.get(), "the playlist's settings change nothing");
        change(cx, |list| list.items.swap(0, 1));
        assert!(dismissed.get());
    }

    /// With parts, trimming acts on the first part's start and the last part's end, where they play the file.
    #[gpui_kit::test]
    fn trimming_with_parts_takes_the_first_and_last_part(cx: &mut TestAppContext) {
        let (window, _rx, _) = dialog_of(
            cx,
            false,
            serde_json::json!({ "type": "sound", "file": "rain.wav",
                "parts": [{ "from": 0, "to": 10 }, { "silence": 2 }] }),
        );
        let trimmed = window
            .read_with(cx, |dialog, _| (dialog.trimmed_part(Edge::Start), dialog.trimmed_part(Edge::End)))
            .unwrap();
        assert_eq!(trimmed, (Some((0, (0.0, 10.0))), None), "a silence has nothing to trim");
        cx.update_window(window.into(), |_, window, _| {
            assert_ne!(window.find("wave-trim-start").disabled(), Some(true));
            assert_eq!(window.find("wave-trim-end").disabled(), Some(true));
        })
        .unwrap();
    }
}
