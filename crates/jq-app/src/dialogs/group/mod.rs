//! The cues of a soundboard button's own group, edited in a dialog of their own (opened by the inspector's or the
//! button menu's "Edit group …"; a group of the cue list shows its cues in the list instead): on the left the
//! group's cues as a list to pick from, a group among them showing its own cues under it once its caret opens it
//! (indented, a line beside them; closed again, a cue picked inside it gives way to it), with up, down, duplicate and
//! delete for the picked one and the add buttons (sound, volume and the add menu without scene markers), each new cue
//! going after the picked one, in its list, and becoming picked; on the right an inspector pinned to the picked cue.
//! The first cue is picked when it opens. Soundboard cues have no numbers, so the rows have none; the caret takes that
//! place.
//!
//! Ctrl- and Shift-clicks pick several cues, as in the cue list; a right click opens the menu of the picked cues
//! ([`menu`]: add above and below, copy, cut, paste, duplicate, group, delete), and Ctrl+C, Ctrl+X, Ctrl+V and Delete
//! do the same. The clipboard is the cue list's. Up and Down pick the row above or below (with Shift, the rows up to
//! it), Right opens the picked group and Left closes it (or the group around the picked cue), unless the focus is in
//! the inspector, whose fields may take those keys. Rows are dragged to another place, also into an open group ([`row_drag`]),
//! as far as groups may nest.
//!
//! Opening the dialog on a group inside the shown one opens it there (there is one group dialog).
//!
//! Audio files dragged from the file manager onto the list become sound cues where they are dropped (as the cue list
//! takes them: `panels::cues::drag::FileDrop`), the first one picked.
//!
//! The dialog edits the show directly: undo and redo stay the show's, the keys act on the picked cues
//! (not while typing or in show mode), and a group deleted meanwhile closes it. Show mode locks the buttons; the
//! inspector locks itself.

mod menu;
mod row_drag;

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::rc::Rc;

use gpui_kit::prelude::*;
use gpui_kit::{
    Anchor, App, Bounds, ClickEvent, Context, DismissEvent, Entity, EventEmitter, FocusHandle, FontWeight,
    KeyDownEvent, Modifiers, MouseButton, MouseDownEvent, Pixels, Render, Role, ScrollHandle, SharedString,
    Subscription, TestSupportExt, Window, canvas, div, point, px, rgb,
};
use jq_backend::session::EditOp;
use jq_core::SelectionMode;
use jq_show::{ControlKind, Cue, CueId, CueKind, GroupMode};

use crate::assets::Icon;
use crate::commands::{self, Add, Adding, Place};
use crate::cue::type_label;
use crate::i18n::t;
use crate::panels::cues::drag::{self, FileDrag, FileDrop, FilesLook};
use crate::panels::cues::entries::{add_buttons, group_caret};
use crate::panels::cues::rows::{CARET, drag_count, rail_colour};
use crate::panels::inspector::Inspector;
use crate::selection::Selection;
use crate::store::Store;
use crate::theme::{StyleExt, alpha, color, radius, space, text};
use crate::widgets::{
    DialogView, HoverBar, KEY_CAPTURE, button, closer, commit_typing, context_menu, destructive, dialog_body,
    dialog_box, dialog_footer, dialog_header_with, hint, icon, outline, outline_content, primary,
};

/// The dialog's width.
const WIDTH: f32 = 1152.0;
/// The dialog's height, at most the window less 32 px.
const HEIGHT: f32 = 760.0;
/// The key context of the inspector's side, where the arrow keys are the fields'.
const INSPECTOR_CONTEXT: &str = "GroupInspector";
/// How far a group's cues are indented under it and the rows' padding at the left.
const INDENT: f32 = 16.0;
const PADDING: f32 = 12.0;

pub struct GroupDialog {
    store: Entity<Store>,
    group: CueId,
    /// The groups inside it that show their cues.
    open: HashSet<CueId>,
    /// The cues picked on the left; the selected one is shown in the inspector.
    selection: Selection,
    /// Rows being dragged (see [`row_drag`]).
    drag: Option<row_drag::RowDrag>,
    /// The release that ended a drag is no click on the row under it.
    suppress_click: bool,
    inspector: Option<Entity<Inspector>>,
    close: FocusHandle,
    /// The dialog itself: it has the focus after a click that no control took, so its keys still work.
    focus: FocusHandle,
    scroll: ScrollHandle,
    bar: HoverBar,
    /// Audio files dragged over the window.
    files: FileDrop,
    /// Where the row standing for the files over the list was drawn last: its index among the rows.
    files_at: Option<usize>,
    /// Files let go over the list: where they go and what their row shows, until their cues are shown (or nothing is
    /// added), and which drop it was.
    dropped: Option<(usize, FilesLook, u64)>,
    drops: u64,
    /// Where the list (inside its border) and each row were drawn (window).
    list_bounds: Rc<Cell<Bounds<Pixels>>>,
    row_bounds: Rc<RefCell<Vec<Bounds<Pixels>>>>,
    _observe: Subscription,
}

impl EventEmitter<DismissEvent> for GroupDialog {}

/// The picked cue and where it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Picked {
    id: CueId,
    /// The group whose list holds it: the dialog's or one inside.
    parent: CueId,
    at: usize,
    len: usize,
}

/// A row of the list: a cue of the group, or of an open group inside it.
#[derive(Clone)]
struct Row {
    cue: Cue,
    /// How many open groups are around it inside the dialog's.
    depth: usize,
    /// The group whose list holds it.
    parent: CueId,
}

/// The rows of `cues` (of the group `parent`), each open group's under it.
fn rows_of(cues: &[Cue], parent: CueId, depth: usize, open: &HashSet<CueId>, rows: &mut Vec<Row>) {
    for cue in cues {
        rows.push(Row { cue: cue.clone(), depth, parent });
        if let CueKind::Group(inner) = &cue.kind
            && open.contains(&cue.id)
        {
            rows_of(&inner.cues, cue.id, depth + 1, open, rows);
        }
    }
}

/// How a group is named in the title: "Group 3 · Title" ("Group · Title" without a number).
fn group_name(cue: Option<&Cue>) -> String {
    let number = cue.map(|cue| cue.number.clone()).unwrap_or_default();
    let title = cue
        .map(|cue| cue.title.clone())
        .filter(|title| !title.is_empty())
        .unwrap_or_else(|| t!("group.untitled"));
    format!("{} · {title}", t!("group.title", number = number).trim_end())
}

/// The group `id`'s cues, `None` if it is no group (any more).
fn cues_of(store: &Store, id: CueId) -> Option<&[Cue]> {
    store.show.as_ref()?.view.show.list_of(Some(id))
}

impl GroupDialog {
    pub fn new(store: Entity<Store>, group: CueId, cx: &mut Context<Self>) -> Self {
        let observe = cx.observe(&store, |this: &mut Self, store, cx| {
            // A group deleted meanwhile (undo, another edit) closes the dialog.
            if cues_of(store.read(cx), this.group).is_none() {
                cx.emit(DismissEvent);
            }
            cx.notify();
        });
        let selected = cues_of(store.read(cx), group).and_then(|cues| cues.first()).map(|cue| cue.id);
        Self {
            store,
            group,
            open: HashSet::new(),
            selection: Selection { selected, ..Selection::default() },
            drag: None,
            suppress_click: false,
            inspector: None,
            close: cx.focus_handle(),
            focus: cx.focus_handle(),
            scroll: ScrollHandle::new(),
            bar: HoverBar::default(),
            files: FileDrop::default(),
            files_at: None,
            dropped: None,
            drops: 0,
            list_bounds: Rc::default(),
            row_bounds: Rc::default(),
            _observe: observe,
        }
    }

    /// The dialog opened on `group`: a group inside the shown one opens there (with the groups around it), picked; any
    /// other is shown from now on, closed, its first cue picked.
    pub fn show_group(&mut self, group: CueId, cx: &mut Context<Self>) {
        if group == self.group {
            return;
        }
        let store = self.store.read(cx);
        let around = store.show.as_ref().map(|show| show.view.show.groups_around(group)).unwrap_or_default();
        if let Some(at) = around.iter().position(|&outer| outer == self.group) {
            self.open.extend(&around[at + 1..]);
            self.open.insert(group);
            self.selection = Selection { selected: Some(group), ..Selection::default() };
        } else {
            self.group = group;
            self.open.clear();
            // Files dropped onto the group before go there without a row here.
            self.dropped = None;
            let first = cues_of(self.store.read(cx), group).and_then(|cues| cues.first()).map(|cue| cue.id);
            self.selection = Selection { selected: first, ..Selection::default() };
        }
        cx.notify();
    }

    /// Shows the cues of the group `id` (inside the dialog's) under it, or hides them; the cues picked among them give
    /// way to the group.
    fn set_open(&mut self, id: CueId, open: bool, cx: &mut Context<Self>) {
        if open {
            self.open.insert(id);
        } else {
            self.open.remove(&id);
            let show = self.store.read(cx).show.as_ref();
            let inside = show.and_then(|show| show.cue(id)).map(Cue::descendants).unwrap_or_default();
            let hidden = |picked: &CueId| inside.contains(picked);
            let selection = &mut self.selection;
            let had = selection.selected.as_ref().is_some_and(hidden) || selection.marked.iter().any(hidden);
            selection.marked.retain(|picked| !hidden(picked));
            if selection.selected.as_ref().is_some_and(hidden) {
                selection.selected = Some(id);
            } else if had && selection.selected != Some(id) && !selection.marked.contains(&id) {
                selection.marked.push(id);
            }
            selection.range_end = None;
        }
        cx.notify();
    }

    /// The picked cues inside the group, in its order, without those inside a picked group (they go with it).
    fn picked_outer(&self, cx: &App) -> Vec<CueId> {
        fn walk(cues: &[Cue], selection: &Selection, ids: &mut Vec<CueId>) {
            for cue in cues {
                if selection.contains(cue.id) {
                    ids.push(cue.id);
                } else if let CueKind::Group(inner) = &cue.kind {
                    walk(&inner.cues, selection, ids);
                }
            }
        }
        let mut ids = Vec::new();
        walk(cues_of(self.store.read(cx), self.group).unwrap_or_default(), &self.selection, &mut ids);
        ids
    }

    /// A click on the row of `id`: picks it; with Ctrl adds it or takes it out, with Shift picks the rows from the
    /// selected one to it.
    fn click_row(&mut self, id: CueId, modifiers: Modifiers, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.suppress_click) {
            return;
        }
        if modifiers.control || modifiers.platform {
            self.selection.toggle(id);
        } else if modifiers.shift {
            let rows: Vec<Cue> = self.rows(cx).into_iter().map(|row| row.cue).collect();
            self.selection.extend(id, &rows, SelectionMode::Separate, None);
        } else {
            self.selection = Selection { selected: Some(id), ..Selection::default() };
        }
        cx.notify();
    }

    /// A right click on a row outside the picked ones picks it first, so the menu acts on the cue under the pointer.
    fn pick_for_menu(&mut self, id: CueId, cx: &mut Context<Self>) {
        if !self.selection.contains(id) {
            self.select(Some(id), cx);
        }
    }

    /// What picks the first cue inside the group whose id is not in `before` once the show has it (what was pasted or
    /// grouped), as an edit's answer.
    fn pick_new(&self, cx: &Context<Self>) -> impl FnOnce(&mut Store, &mut Context<Store>) + 'static {
        let (this, group) = (cx.entity().downgrade(), self.group);
        let inside = move |store: &Store| {
            let group = store.show.as_ref().and_then(|show| show.cue(group));
            group.map(Cue::descendants).unwrap_or_default()
        };
        let before = inside(self.store.read(cx));
        move |store: &mut Store, cx: &mut Context<Store>| {
            let new = inside(store).into_iter().find(|id| !before.contains(id));
            if let Some(new) = new {
                let _ = this.update(cx, |this, cx| this.select(Some(new), cx));
            }
        }
    }

    /// The dialog's group's own cues.
    fn cues(&self, cx: &App) -> Vec<Cue> {
        cues_of(self.store.read(cx), self.group).map(<[Cue]>::to_vec).unwrap_or_default()
    }

    /// The rows of the list: the group's cues, each open group's under it.
    fn rows(&self, cx: &App) -> Vec<Row> {
        let mut rows = Vec::new();
        if let Some(cues) = cues_of(self.store.read(cx), self.group) {
            rows_of(cues, self.group, 0, &self.open, &mut rows);
        }
        rows
    }

    fn locked(&self, cx: &App) -> bool {
        !self.store.read(cx).editing()
    }

    /// The picked cue and where it is, while it is inside the group: an undo can take it out.
    fn picked(&self, cx: &App) -> Option<Picked> {
        let show = &self.store.read(cx).show.as_ref()?.view.show;
        let id = self.selection.selected.filter(|&id| show.groups_around(id).contains(&self.group))?;
        let (parent, at) = show.place_of(id)?;
        Some(Picked { id, parent: parent?, at, len: show.list_of(parent)?.len() })
    }

    /// Where new cues go: after the picked one, in its list; else at the end of the group.
    fn new_place(&self, cx: &App) -> Place {
        match self.picked(cx) {
            Some(picked) => Place::in_group(picked.parent, picked.at + 1),
            None => Place::in_group(self.group, self.cues(cx).len()),
        }
    }

    /// Picks the one cue `id`, or none.
    fn select(&mut self, id: Option<CueId>, cx: &mut Context<Self>) {
        self.selection = Selection { selected: id, ..Selection::default() };
        cx.notify();
    }

    /// Picks the cue `added` gives once it is there, unless the dialog shows another group by then.
    fn select_added(&self, added: impl Future<Output = Option<CueId>> + 'static, cx: &mut Context<Self>) {
        let group = self.group;
        cx.spawn(async move |this, cx| {
            if let Some(id) = added.await {
                let _ = this.update(cx, |this, cx| {
                    if this.group == group {
                        this.select(Some(id), cx);
                    }
                });
            }
        })
        .detach();
    }

    /// New cues go after the picked one (else at the end) and become picked.
    fn add(&mut self, what: Adding, window: &mut Window, cx: &mut Context<Self>) {
        let place = self.new_place(cx);
        self.add_at(what, place, window, cx);
    }

    /// New cues go to `place` and become picked.
    fn add_at(&mut self, what: Adding, place: Place, window: &mut Window, cx: &mut Context<Self>) {
        if self.locked(cx) {
            return;
        }
        let added = commands::add_cue(&self.store, what, place, window, cx);
        self.select_added(added, cx);
    }

    /// The library dialog, to add a cue from a preset at `place` (default: after the picked one).
    fn add_from_library(&mut self, place: Option<Place>, cx: &mut Context<Self>) {
        if self.locked(cx) {
            return;
        }
        let place = place.unwrap_or_else(|| self.new_place(cx));
        self.store.update(cx, |store, cx| store.open_dialog(crate::dialogs::DialogKind::Library(place), cx));
    }

    /// The copy goes right after the original, with what is typed in the inspector, and becomes picked.
    fn duplicate(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(picked) = self.picked(cx).filter(|_| !self.locked(cx)) else {
            return;
        };
        commit_typing(window, cx);
        let copied = self.store.update(cx, |store, cx| commands::duplicate_cue(store, picked.id, cx));
        self.select_added(copied, cx);
    }

    /// The picked cue one place up (`by` −1) or down in its list.
    fn shift(&mut self, by: isize, cx: &mut Context<Self>) {
        let Some(picked) = self.picked(cx) else {
            return;
        };
        let Some(to) = picked.at.checked_add_signed(by).filter(|to| *to < picked.len) else {
            return;
        };
        if !self.locked(cx) {
            self.edit(EditOp::Move { ids: vec![picked.id], to }, cx);
        }
    }

    /// Deletes the picked cues (`cut`: onto the clipboard); the cue after the selected one in its list (else the one
    /// before, else the group holding it) is picked, if it stays.
    fn remove(&mut self, cut: bool, cx: &mut Context<Self>) {
        let ids = self.picked_outer(cx);
        if ids.is_empty() || self.locked(cx) {
            return;
        }
        let next = self.picked(cx).and_then(|picked| {
            let list = cues_of(self.store.read(cx), picked.parent).unwrap_or_default();
            let stays = |cue: &&Cue| !ids.contains(&cue.id);
            let after = list[picked.at + 1..].iter().find(stays);
            let before = list[..picked.at].iter().rev().find(stays);
            after.or(before).map(|cue| cue.id).or(Some(picked.parent).filter(|&parent| parent != self.group))
        });
        let op = if cut { EditOp::Cut { ids } } else { EditOp::Delete { ids } };
        self.edit(op, cx);
        self.select(next, cx);
    }

    /// Copies the picked cues onto the clipboard the cue list shares.
    fn copy(&mut self, cx: &mut Context<Self>) {
        let ids = self.picked_outer(cx);
        if !ids.is_empty() {
            self.edit(EditOp::Copy { ids }, cx);
        }
    }

    /// Pastes the clipboard after the last picked cue, in its list (else at the end of the group); what comes is
    /// picked.
    fn paste(&mut self, cx: &mut Context<Self>) {
        if self.locked(cx) || !self.can_paste(cx) {
            return;
        }
        let op = match self.picked_outer(cx).last() {
            Some(&after) => EditOp::Paste { after: Some(after), linked: false },
            None => EditOp::PasteInto { group: Some(self.group), index: None, linked: false },
        };
        let picked = self.pick_new(cx);
        self.store.update(cx, |store, cx| store.edit(op, picked, cx));
    }

    fn can_paste(&self, cx: &App) -> bool {
        self.store.read(cx).show.as_ref().is_some_and(|show| show.view.can_paste)
    }

    /// What grouping offers for the picked cues: a single group is dissolved, cues of one list grouped as far as groups
    /// may nest ([`jq_show::MAX_GROUP_DEPTH`]); `None` where neither can be.
    fn grouping(&self, cx: &App) -> Option<bool> {
        let ids = self.picked_outer(cx);
        let store = self.store.read(cx);
        let show = &store.show.as_ref()?.view.show;
        let cues: Vec<&Cue> = ids.iter().filter_map(|&id| show.cue(id)).collect();
        if let [one] = cues.as_slice()
            && matches!(one.kind, CueKind::Group(_))
        {
            return Some(true);
        }
        show.can_group(&ids).then_some(false)
    }

    /// Groups the picked cues, or dissolves the one picked group; what comes out is picked.
    fn toggle_group(&mut self, cx: &mut Context<Self>) {
        let (Some(ungroup), false) = (self.grouping(cx), self.locked(cx)) else {
            return;
        };
        let ids = self.picked_outer(cx);
        let op = if ungroup { EditOp::Ungroup { ids } } else { EditOp::Group { ids } };
        let picked = self.pick_new(cx);
        self.store.update(cx, |store, cx| store.edit(op, picked, cx));
    }

    /// Where files over the list go: their index among the rows, found as the cue list finds it
    /// (`drag::slot_at`, the row standing for them as high as a cue's), from where the rows were drawn with that row
    /// among them, so it stays put while the pointer is over it.
    fn files_index(&self) -> Option<usize> {
        if let Some((index, _, _)) = &self.dropped {
            return Some(*index);
        }
        let at = self.files.over()?;
        let rows = self.row_bounds.borrow();
        let Some(first) = rows.first() else {
            return Some(0);
        };
        let height = first.size.height;
        let top = if self.files_at == Some(0) { first.top() - height } else { first.top() };
        let heights = rows.iter().map(|row| f32::from(row.size.height));
        Some(drag::slot_at(heights, f32::from(height), f32::from(at.y - top)))
    }

    /// Where files put at row `slot` go: before the cue of that row, in its list; below the last row at the end of the
    /// group.
    fn files_place(&self, slot: usize, cx: &App) -> Place {
        let rows = self.rows(cx);
        let at = rows.get(slot).and_then(|row| {
            let list = cues_of(self.store.read(cx), row.parent)?;
            Some(Place::in_group(row.parent, list.iter().position(|cue| cue.id == row.cue.id)?))
        });
        at.unwrap_or_else(|| Place::in_group(self.group, self.cues(cx).len()))
    }

    /// Files let go over the list become sound cues there, the first one picked; the row standing for them stays until
    /// they are shown (in the same update), or goes when nothing is added.
    fn files_dropped(&mut self, files: FileDrag, _: &mut Window, cx: &mut Context<Self>) {
        self.files.drag = Some(files);
        let target = self.files_index();
        let files = self.files.drag.take();
        let (Some(index), Some(files)) = (target.filter(|_| !self.locked(cx)), files) else {
            return;
        };
        let place = self.files_place(index, cx);
        self.drops += 1;
        let drop = self.drops;
        self.dropped = Some((index, files.look(), drop));
        let this = cx.entity().downgrade();
        let shown = {
            let this = this.clone();
            move |cx: &mut App| {
                let _ = this.update(cx, |this, cx| this.files_landed(drop, cx));
            }
        };
        let group = self.group;
        let added = commands::add_dropped_audio(&self.store, files.paths, place, shown, cx);
        cx.spawn(async move |_, cx| {
            let added = added.await;
            let _ = this.update(cx, |this, cx| {
                this.files_landed(drop, cx);
                if let Some(id) = added.filter(|_| this.group == group) {
                    this.select(Some(id), cx);
                }
            });
        })
        .detach();
    }

    /// The cues of drop `drop` are shown, or nothing was added: its row goes.
    fn files_landed(&mut self, drop: u64, cx: &mut Context<Self>) {
        if self.dropped.as_ref().is_some_and(|(_, _, each)| *each == drop) {
            self.dropped = None;
            self.files_at = None;
            cx.notify();
        }
    }

    /// Scrolls the list while files or dragged rows are near its top or bottom edge, faster closer to it.
    fn edge_scroll(&mut self, window: &mut Window) {
        let pointer = self.drag.as_ref().filter(|drag| drag.started).map(|drag| drag.at);
        let Some(at) = pointer.or(self.files.over()) else {
            return;
        };
        let list = self.list_bounds.get();
        let speed = drag::edge_speed(f32::from(list.top()), f32::from(list.bottom()), f32::from(at.y), 0.0);
        if speed == 0.0 {
            return;
        }
        window.request_animation_frame();
        let offset = self.scroll.offset();
        let most = self.scroll.max_offset().y;
        let y = (offset.y - px(speed)).clamp(-most, px(0.0));
        self.scroll.set_offset(point(offset.x, y));
    }

    fn edit(&self, op: EditOp, cx: &mut Context<Self>) {
        self.store.update(cx, |store, cx| store.edit(op, |_, _| {}, cx));
    }

    /// The editing keys on the picked cues: Delete, Ctrl+C, Ctrl+X and Ctrl+V. Not while typing (a text field, a key
    /// field recording), not in a menu, not with other modifiers. The dialog only gets them while it is on top and the
    /// focus is inside it.
    fn on_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let keys = &e.keystroke;
        let modifiers = keys.modifiers;
        if self.arrow_key(e, window, cx) {
            return;
        }
        let ctrl = (modifiers.control || modifiers.platform) && !modifiers.alt && !modifiers.shift;
        let what = match keys.key.as_str() {
            "delete" if !modifiers.modified() => Some(None),
            key @ ("c" | "x" | "v") if ctrl => Some(Some(key.to_owned())),
            _ => None,
        };
        let Some(what) = what else {
            return;
        };
        let typing = window.context_stack().iter().any(|context| {
            context.contains("Input") || context.contains("PopupMenu") || context.contains(KEY_CAPTURE)
        });
        if typing || self.locked(cx) {
            return;
        }
        if what.as_deref() != Some("v") && self.picked_outer(cx).is_empty() {
            return;
        }
        cx.stop_propagation();
        if e.is_held {
            return;
        }
        match what.as_deref() {
            None => self.remove(false, cx),
            Some("c") => self.copy(cx),
            Some("x") => self.remove(true, cx),
            _ => self.paste(cx),
        }
    }

    /// Up and Down pick the row above or below (Shift: the rows up to it), Right opens the picked group, Left closes it
    /// or the group around the picked cue. Not while the focus is in the inspector or a menu, nor with Ctrl or Alt.
    /// Whether the key was one of them.
    fn arrow_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let keys = &e.keystroke;
        let modifiers = keys.modifiers;
        if modifiers.control || modifiers.platform || modifiers.alt || modifiers.function {
            return false;
        }
        let key = keys.key.as_str();
        let arrow = matches!(key, "up" | "down") || (matches!(key, "left" | "right") && !modifiers.shift);
        let elsewhere = window.context_stack().iter().any(|context| {
            context.contains(INSPECTOR_CONTEXT) || context.contains("Input") || context.contains("PopupMenu")
        });
        if !arrow || elsewhere {
            return false;
        }
        cx.stop_propagation();
        window.prevent_default();
        match key {
            "up" | "down" => self.step(if key == "up" { -1 } else { 1 }, modifiers.shift, cx),
            _ => self.open_picked(key == "right", cx),
        }
        true
    }

    /// Picks the row `by` rows from the selected one (none picked: down the first, up the last); `extend` picks the
    /// rows from the selected one to it. The row scrolls into view.
    fn step(&mut self, by: isize, extend: bool, cx: &mut Context<Self>) {
        let rows: Vec<Cue> = self.rows(cx).into_iter().map(|row| row.cue).collect();
        let Some(last) = rows.len().checked_sub(1) else {
            return;
        };
        let from = if extend {
            self.selection.range_end.or(self.selection.selected)
        } else {
            self.selection.selected
        };
        let next = match from.and_then(|from| rows.iter().position(|cue| cue.id == from)) {
            Some(at) => at.saturating_add_signed(by).min(last),
            None if by > 0 => 0,
            None => last,
        };
        let id = rows[next].id;
        if extend && self.selection.selected.is_some() {
            self.selection.extend(id, &rows, SelectionMode::Separate, None);
        } else {
            self.selection = Selection { selected: Some(id), ..Selection::default() };
        }
        self.reveal(next);
        cx.notify();
    }

    /// Right opens the picked group; Left closes it, or the group around the picked cue (which picks that group).
    fn open_picked(&mut self, open: bool, cx: &mut Context<Self>) {
        let Some(picked) = self.picked(cx) else {
            return;
        };
        let group = self.store.read(cx).show.as_ref().and_then(|show| show.cue(picked.id));
        let is_group = group.is_some_and(|cue| matches!(cue.kind, CueKind::Group(_)));
        match (open, is_group) {
            (true, true) => self.set_open(picked.id, true, cx),
            (false, true) if self.open.contains(&picked.id) => self.set_open(picked.id, false, cx),
            (false, _) if picked.parent != self.group => self.set_open(picked.parent, false, cx),
            _ => {}
        }
    }

    /// Scrolls the list so that row `i` is in it, as it was drawn last.
    fn reveal(&mut self, i: usize) {
        let Some(row) = self.row_bounds.borrow().get(i).copied() else {
            return;
        };
        let list = self.list_bounds.get();
        let offset = self.scroll.offset();
        let y = if row.top() < list.top() {
            offset.y + (list.top() - row.top())
        } else if row.bottom() > list.bottom() {
            offset.y - (row.bottom() - list.bottom())
        } else {
            return;
        };
        let most = self.scroll.max_offset().y;
        self.scroll.set_offset(point(offset.x, y.clamp(-most, px(0.0))));
    }

    /// The inspector follows the picked cue; it goes while none of the group's cues is picked.
    fn sync_inspector(&mut self, shown: Option<CueId>, window: &mut Window, cx: &mut Context<Self>) {
        match (shown, &self.inspector) {
            (None, _) => self.inspector = None,
            (Some(id), Some(inspector)) => {
                inspector.update(cx, |inspector, cx| inspector.pin(id, window, cx))
            }
            (Some(id), None) => {
                let store = self.store.clone();
                self.inspector = Some(cx.new(|cx| Inspector::pinned(store, id, window, cx)));
            }
        }
    }

    /// A cue of the list (an option): title and type, after the caret of a group (where the cue list has the number:
    /// soundboard cues have none), indented by the open groups around it with a line beside it for each; on
    /// `selected` when picked, else on `hover` while hovered.
    ///
    /// The line under it (`row_line`) is on a wrapper: GPUI paints a box's border over its children, so on the row it
    /// would cover the ring's bottom. A row at the list's top (`first`) or, when the rows fill the list, at its bottom
    /// (`last`, without its line there: the list's border is) takes the list's rounded corners, so its background and
    /// ring follow them instead of being cut off by them.
    fn row(&self, i: usize, row: &Row, first: bool, last: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let cue = &row.cue;
        let picked = self.selection.contains(cue.id);
        // The list's `radius::LG` inside its 1 px border.
        let corner = radius::LG - px(1.0);
        let title = if cue.title.is_empty() { t!("group.untitled") } else { cue.title.clone() };
        let id = cue.id;
        let caret = matches!(cue.kind, CueKind::Group(_)).then(|| {
            let open = self.open.contains(&id);
            group_caret(
                ("group-caret", i),
                open,
                cx.listener(move |this, _, _, cx| this.set_open(id, !open, cx)),
            )
        });
        // Picked, it keeps `selected` under the pointer and while pressed (no hover colour of its own).
        let button = button(
            ("group-cue", i),
            color::FOREGROUND,
            Some(if picked { color::SELECTED } else { color::HOVER }),
        )
        .option(picked)
        // The focus ring inside the row.
        .ring_offset(-2.0)
        .accessibility_label(title.clone())
        .w_full()
        .rounded(px(0.0))
        .when(first, |this| this.rounded_t(corner))
        .when(last, |this| this.rounded_b(corner))
        .when(picked, |this| this.bg(rgb(color::SELECTED)))
        .pl(px(PADDING + row.depth as f32 * INDENT))
        .pr(space(3.0))
        .py(space(2.0))
        .on_click(cx.listener(move |this, e: &ClickEvent, _, cx| this.click_row(id, e.modifiers(), cx)))
        .child(
            div()
                .flex()
                .w_full()
                .min_w_0()
                .items_center()
                .gap(space(2.0))
                .text(text::arbitrary(13.0))
                .child(div().flex().flex_none().size(px(CARET)).children(caret))
                .child(div().min_w_0().flex_grow(1.0).truncate().child(title))
                .child(div().text(text::XS).text_color(rgb(color::MUTED_FOREGROUND)).child(type_label(cue))),
        );
        let measured = self.row_bounds.clone();
        let dragged = self.drag.as_ref().is_some_and(|drag| drag.started && drag.hidden.contains(&id));
        div()
            .relative()
            .when(!last, |this| this.border_b_1().border_color(rgb(color::ROW_LINE)))
            .when(dragged, |this| this.opacity(0.4))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, e: &MouseDownEvent, _, cx| this.press_row(id, e.position, cx)),
            )
            .on_mouse_down(MouseButton::Right, cx.listener(move |this, _, _, cx| this.pick_for_menu(id, cx)))
            .child(button)
            .children(rails(row.depth))
            .child(
                canvas(
                    move |bounds, _, _| {
                        let mut rows = measured.borrow_mut();
                        if rows.len() <= i {
                            rows.resize(i + 1, Bounds::default());
                        }
                        rows[i] = bounds;
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            )
    }

    /// The buttons below the list that act on the picked cue, `locked` in show mode.
    fn buttons(&self, locked: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let place = self.picked(cx);
        let picked = place.is_some() && !locked;
        let up = outline("group-up", !locked && place.is_some_and(|place| place.at > 0))
            .accessibility_label(t!("group.move_up"))
            .on_click(cx.listener(|this, _, _, cx| this.shift(-1, cx)))
            .child(outline_content().child(icon(Icon::CaretUp, px(16.0))));
        let down = outline("group-down", !locked && place.is_some_and(|place| place.at + 1 < place.len))
            .accessibility_label(t!("group.move_down"))
            .on_click(cx.listener(|this, _, _, cx| this.shift(1, cx)))
            .child(outline_content().child(icon(Icon::CaretDown, px(16.0))));
        let duplicate = outline("group-duplicate", picked)
            .accessibility_label(t!("group.duplicate"))
            .on_click(cx.listener(|this, _, window, cx| this.duplicate(window, cx)))
            .child(outline_content().child(t!("group.duplicate")));
        let delete = destructive("group-delete", picked)
            .accessibility_label(t!("common.delete"))
            .on_click(cx.listener(|this, _, _, cx| this.remove(false, cx)))
            .child(outline_content().child(t!("common.delete")));
        div().flex().gap(space(1.5)).child(up).child(down).child(duplicate).child(delete)
    }

    /// The add buttons above the list (after the picked cue, else at the end of the group), `locked` in show mode.
    fn adding(&self, locked: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.entity().downgrade();
        add_buttons(
            ["group-add-sound", "group-add-volume", "group-add-more"],
            !locked,
            cx.listener(|this, _, window, cx| this.add(Adding::Files(commands::Files::Sounds), window, cx)),
            cx.listener(|this, _, window, cx| {
                this.add(Adding::Cue(Add::Control(ControlKind::Volume)), window, cx)
            }),
            Anchor::TopLeft,
            move |menu, _, cx| menu::add_menu(menu, &this, cx),
        )
    }
}

/// The lines beside a row inside `depth` open groups, one under each group's caret.
fn rails(depth: usize) -> Vec<gpui_kit::Div> {
    (0..depth)
        .map(|level| {
            let x = PADDING + level as f32 * INDENT + (CARET - 2.0) / 2.0;
            div().absolute().top_0().bottom_0().left(px(x)).w(px(2.0)).bg(rail_colour())
        })
        .collect()
}

/// The row standing for audio files dragged over the list, where they would go (as in the cue list, `rows::files_row`):
/// tinted with `primary` at 10 %, with the sound cue a file becomes at 30 %, or only the count of several; indented as
/// the row it goes before.
fn files_row(look: &FilesLook, depth: usize, first: bool, last: bool) -> impl IntoElement + use<> {
    let corner = radius::LG - px(1.0);
    let content = if look.count.is_some() { 0.0 } else { 0.3 };
    div()
        .id("files-row")
        .role(Role::ListBoxOption)
        .aria_label(look.label())
        .relative()
        .when(!last, |this| this.border_b_1().border_color(rgb(color::ROW_LINE)))
        .when(first, |this| this.rounded_t(corner))
        .when(last, |this| this.rounded_b(corner))
        .bg(alpha(color::PRIMARY, 0.1))
        .pl(px(PADDING + depth as f32 * INDENT))
        .pr(space(3.0))
        .py(space(2.0))
        .child(
            div()
                .flex()
                .w_full()
                .min_w_0()
                .items_center()
                .gap(space(2.0))
                .text(text::arbitrary(13.0))
                .opacity(content)
                .child(div().flex_none().size(px(CARET)))
                .child(div().min_w_0().flex_grow(1.0).truncate().child(look.title.clone()))
                .child(div().text(text::XS).text_color(rgb(color::MUTED_FOREGROUND)).child(t!("type.sound"))),
        )
        .children(rails(depth))
        .children(look.count.as_deref().map(drag_count))
        .test_support()
}

impl DialogView for GroupDialog {
    fn label(&self, cx: &App) -> SharedString {
        group_name(self.store.read(cx).show.as_ref().and_then(|show| show.cue(self.group))).into()
    }

    fn initial_focus(&self, _: &App) -> FocusHandle {
        self.close.clone()
    }

    fn own_focus(&self) -> Option<FocusHandle> {
        Some(self.focus.clone())
    }

    /// Undo and redo are the show's, also while the dialog is open.
    fn claims_undo(&self) -> bool {
        true
    }

    fn undo(&mut self, redo: bool, _: &mut Window, cx: &mut Context<Self>) {
        self.store.update(cx, |store, cx| commands::undo(store, redo, cx));
    }
}

impl Render for GroupDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let rows = self.rows(cx);
        let locked = self.locked(cx);
        let group = self.store.read(cx).show.as_ref().and_then(|show| show.cue(self.group)).cloned();
        let all = matches!(group.as_ref().map(|cue| &cue.kind), Some(CueKind::Group(inner)) if inner.mode == GroupMode::All);
        let shown = self.picked(cx).map(|picked| picked.id);
        self.sync_inspector(shown, window, cx);
        self.edge_scroll(window);
        self.row_bounds.borrow_mut().truncate(rows.len());
        self.files_at = if locked { None } else { self.files_index() };
        let files_at = self.files_at;

        let title = div().flex().items_baseline().child(self.label(cx).to_string()).child(
            div()
                .ml(space(2.0))
                .font_weight(FontWeight::NORMAL)
                .text_color(rgb(color::MUTED_FOREGROUND))
                .child(if all { t!("status.simultaneous") } else { t!("status.sequential") }),
        );
        // The rows fill the list (it scrolls): the last one lies on its bottom edge.
        let fills = self.scroll.max_offset().y > px(0.0);
        let mut shown: Vec<_> = rows
            .iter()
            .enumerate()
            .map(|(i, row)| {
                let first = i == 0 && files_at != Some(0);
                let last = fills && i + 1 == rows.len() && files_at != Some(rows.len());
                self.row(i, row, first, last, cx).into_any_element()
            })
            .collect();
        let look = match (&self.dropped, &self.files.drag) {
            (Some((_, look, _)), _) => Some(look.clone()),
            (None, Some(files)) => Some(files.look()),
            (None, None) => None,
        };
        if let (Some(at), Some(look)) = (files_at, look) {
            let at = at.min(shown.len());
            let depth = rows.get(at).map_or(0, |row| row.depth);
            let row = files_row(&look, depth, at == 0, fills && at == shown.len());
            shown.insert(at, row.into_any_element());
        }
        let list_content = div().id("group-cues").role(Role::ListBox).flex().flex_col().map(|this| {
            if shown.is_empty() {
                this.child(
                    div()
                        .id("group-empty")
                        .p(space(4.0))
                        .text(text::arbitrary(13.0))
                        .text_color(rgb(color::MUTED_FOREGROUND))
                        .child(t!("group.empty"))
                        .test_support(),
                )
            } else {
                this.children(shown)
            }
        });
        let measured = self.list_bounds.clone();
        let line = self.drag_line(self.list_bounds.get().top());
        let list = div()
            .id("group-list")
            .relative()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .rounded(radius::LG)
            .border_1()
            .border_color(rgb(color::LINE))
            .overflow_hidden()
            .child(dialog_body(&self.scroll, |this: &mut Self| &mut this.bar, &self.bar, list_content, cx))
            .child(canvas(move |bounds, _, _| measured.set(bounds), |_, _, _, _| {}).absolute().inset_0())
            .children(line)
            .when(self.drag.is_some(), |this| this.child(self.drag_listeners(cx)));
        // Dropped audio files (not while locked): the outline and the hint while they are over the window.
        let list = if locked {
            list
        } else {
            let (shown, over) = (self.files.drag.is_some(), self.files.over().is_some());
            let zone =
                drag::drop_zone("group-list", shown, over, None, Some(radius::LG - px(1.0)), window, cx);
            let listeners = self.files.listeners(|this: &mut Self| &mut this.files, Self::files_dropped, cx);
            FileDrop::watch(list, |this: &mut Self| &mut this.files, cx).child(listeners).children(zone)
        };
        // The context menu over the list, also where it has no rows.
        let dialog = cx.entity().downgrade();
        let list = context_menu("group-menu", move |menu, _, cx| menu::context_menu(menu, &dialog, cx))
            .enabled(!locked)
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .child(list);
        let left = div()
            .id("group-left")
            .role(Role::Group)
            .aria_label(t!("group.cues_label"))
            .flex()
            .flex_col()
            .w(space(80.0))
            .flex_none()
            .gap(space(2.0))
            .child(self.adding(locked, cx))
            .child(list)
            .child(self.buttons(locked, cx))
            .child(hint(if all { t!("group.hint_all") } else { t!("group.hint_sequence") }));
        let right =
            div().key_context(INSPECTOR_CONTEXT).flex().flex_col().flex_1().min_w_0().map(|this| match &self
                .inspector
            {
                Some(inspector) => this.child(inspector.clone()),
                None => this.child(
                    div()
                        .id("group-select-left")
                        .flex_1()
                        .rounded(radius::XL)
                        .border_1()
                        .border_color(rgb(color::LINE))
                        .bg(rgb(color::PANEL))
                        .p(space(4.0))
                        .text(text::arbitrary(13.0))
                        .text_color(rgb(color::MUTED_FOREGROUND))
                        .child(t!("group.select_left"))
                        .test_support(),
                ),
            });
        let height = (window.viewport_size().height - space(8.0)).min(px(HEIGHT));
        // A press that no control took the focus with gives it to the dialog itself (not to the window's dialog
        // layer, outside the box, where its keys would not be heard).
        let focus = self.focus.clone();
        dialog_box("group-dialog", px(WIDTH), window)
            .track_focus(&self.focus)
            .on_any_mouse_down(move |_, window, cx| {
                if !window.default_prevented() {
                    window.focus(&focus, cx);
                    window.prevent_default();
                }
            })
            .h(height)
            .on_key_down(cx.listener(Self::on_key))
            .child(dialog_header_with(title).child(closer(&self.close, cx)))
            .child(div().flex().flex_1().min_h_0().gap(space(4.0)).p(space(4.0)).child(left).child(right))
            .child(
                dialog_footer().child(
                    primary("group-done")
                        .min_h(space(8.0))
                        .px(space(3.0))
                        .accessibility_label(t!("common.done"))
                        .on_click(cx.listener(|this, _, window, cx| this.request_close(window, cx)))
                        .child(outline_content().child(t!("common.done"))),
                ),
            )
            .test_support()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::Receiver;

    use gpui_kit::test::{TestEventExt, TestWindowExt};
    use gpui_kit::{TestAppContext, WindowHandle};
    use jq_backend::backend::Request;
    use jq_backend::channel::Backend;
    use jq_show::{GroupCue, Show, WaitCue};

    use super::*;
    use crate::model::{ShowModel, View};
    use crate::panels::cues::toolbar::{Adds, add_groups_at};

    fn wait(number: &str) -> Cue {
        let mut cue = Cue::new(CueKind::Wait(WaitCue { duration: 1.0 }));
        cue.number = number.into();
        cue
    }

    /// The dialog on a group of `cues`; its id and the cues'.
    fn dialog(
        cx: &mut TestAppContext,
        cues: usize,
        show_mode: bool,
    ) -> (WindowHandle<GroupDialog>, Entity<Store>, Receiver<Request>, CueId, Vec<CueId>) {
        crate::theme::init_test(cx);
        let (tx, rx) = std::sync::mpsc::channel();
        let inner: Vec<Cue> = (1..=cues).map(|n| wait(&format!("1.{n}"))).collect();
        let ids = inner.iter().map(|cue| cue.id).collect();
        let group = Cue::new(CueKind::Group(GroupCue { cues: inner, ..GroupCue::default() }));
        let id = group.id;
        let mut view = View { show: Show { cues: vec![group], ..Show::default() }, ..View::default() };
        view.settings.show_mode = show_mode;
        let store = cx.new(|_| Store::new(Backend::new(tx), Some(ShowModel::new(view))));
        let window = cx.add_window({
            let store = store.clone();
            move |_, cx| GroupDialog::new(store, id, cx)
        });
        (window, store, rx, id, ids)
    }

    fn edits(requests: &Receiver<Request>) -> Vec<EditOp> {
        requests
            .try_iter()
            .filter_map(|request| match request {
                Request::Edit(op, _) => Some(*op),
                _ => None,
            })
            .collect()
    }

    /// Audio files dropped onto the list become sound cues of the group where they are let go, a row standing where
    /// they would go; the drop is welcome only over the list.
    #[gpui_kit::test]
    fn audio_files_dropped_onto_the_list_join_the_group(cx: &mut TestAppContext) {
        use gpui_kit::{ExternalPaths, FileDropEvent, PlatformInput};
        let media = std::env::temp_dir().join(format!("jq-group-drop-{}", std::process::id()));
        std::fs::create_dir_all(&media).unwrap();
        let file = media.join("Rain.wav");
        std::fs::write(&file, b"RIFF").unwrap();
        crate::theme::init_test(cx);
        let (tx, requests) = std::sync::mpsc::channel();
        // The edit is sent while the test waits (after the import), and the store waits for its answer on the test
        // thread: a thread of its own takes the requests and drops their replies, which answers them at once.
        let (edited, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for request in requests {
                if let Request::Edit(op, _) = request {
                    let _ = edited.send(*op);
                }
            }
        });
        let group = Cue::new(CueKind::Group(GroupCue {
            cues: vec![wait("1.1"), wait("1.2")],
            ..GroupCue::default()
        }));
        let id = group.id;
        let mut view = View { show: Show { cues: vec![group], ..Show::default() }, ..View::default() };
        view.settings.show_mode = false;
        view.media_dir = media.clone();
        let store = cx.new(|_| Store::new(Backend::new(tx), Some(ShowModel::new(view))));
        let window = cx.add_window({
            let store = store.clone();
            move |_, cx| GroupDialog::new(store, id, cx)
        });
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            let row = window.find(("group-cue", 1usize)).bounds();
            let at = point(row.center().x, row.top() + px(2.0));
            let paths = ExternalPaths([file.clone()].into_iter().collect());
            let entered = window
                .dispatch_event(PlatformInput::FileDrop(FileDropEvent::Entered { position: at, paths }), cx);
            assert!(entered.default_prevented);
            window.render_frame(cx);
            assert!(window.try_find("drop-zone").is_some());
            // The row standing for the file takes the second row's place, which makes room; it stays put.
            for _ in 0..2 {
                window.render_frame(cx);
                assert_eq!(window.find("files-row").bounds().top(), row.top());
                assert!(window.find(("group-cue", 1usize)).bounds().top() > row.top());
            }
            // The new cue's title (a soundboard cue gets no number).
            assert_eq!(window.find("files-row").label(), Some("Rain"));
            let elsewhere =
                PlatformInput::FileDrop(FileDropEvent::Pending { position: point(px(900.0), px(300.0)) });
            assert!(!window.dispatch_event(elsewhere, cx).default_prevented, "not over the inspector");
            window.dispatch_event(PlatformInput::FileDrop(FileDropEvent::Pending { position: at }), cx);
            window.render_frame(cx);
            window.dispatch_event(PlatformInput::FileDrop(FileDropEvent::Submit { position: at }), cx);
            window.render_frame(cx);
            assert!(window.try_find("drop-zone").is_none());
        })
        .unwrap();
        cx.run_until_parked();
        let ops: Vec<EditOp> = rx.recv_timeout(std::time::Duration::from_secs(5)).into_iter().collect();
        assert!(
            matches!(&ops[..], [EditOp::AddSounds { paths, index: Some(1), group: Some(group), .. }] if paths == std::slice::from_ref(&file) && *group == id),
            "{ops:?}"
        );
        let _ = std::fs::remove_dir_all(&media);
    }

    /// The first cue is picked and in the inspector; up is disabled for it, down moves it one place on.
    #[gpui_kit::test]
    fn the_first_cue_is_picked_and_moves(cx: &mut TestAppContext) {
        let (window, _, requests, _, ids) = dialog(cx, 3, false);
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find(("group-cue", 2usize)).is_some());
            assert!(window.try_find("group-select-left").is_none(), "the inspector shows the picked cue");
            assert_eq!(window.find("group-up").disabled(), Some(true));
            window.click("group-down", cx);
        })
        .unwrap();
        let ops = edits(&requests);
        assert!(matches!(&ops[..], [EditOp::Move { ids: moved, to: 1 }] if moved == &ids[..1]), "{ops:?}");
        cx.run_until_parked();
    }

    /// Delete (button or key) removes the picked cue and picks the next one; duplicate copies it.
    #[gpui_kit::test]
    fn delete_and_duplicate_the_picked_cue(cx: &mut TestAppContext) {
        let (window, _, requests, _, ids) = dialog(cx, 3, false);
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.click(("group-cue", 1usize), cx);
            window.render_frame(cx);
            window.click("group-duplicate", cx);
            window.click("group-delete", cx);
        })
        .unwrap();
        let ops = edits(&requests);
        assert!(matches!(ops[0], EditOp::Duplicate { id, linked: false } if id == ids[1]), "{:?}", ops[0]);
        assert!(matches!(&ops[1], EditOp::Delete { ids: gone } if gone == &ids[1..2]), "{:?}", ops[1]);
        window.update(cx, |dialog, _, _| assert_eq!(dialog.selection.selected, Some(ids[2]))).unwrap();
        let close = window.update(cx, |dialog, _, _| dialog.close.clone()).unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.focus(&close, cx);
            window.press("delete", cx);
        })
        .unwrap();
        assert!(matches!(&edits(&requests)[..], [EditOp::Delete { ids: gone }] if gone == &ids[2..]));
        cx.run_until_parked();
    }

    /// In the group of a soundboard button, too, the copy is picked once the show has it.
    #[gpui_kit::test]
    fn a_copy_in_a_buttons_group_is_picked(cx: &mut TestAppContext) {
        let (window, store, requests, group, ids) = dialog(cx, 2, false);
        store.update(cx, |store, _| {
            let mut view = store.show.as_ref().unwrap().view.clone();
            let own = view.show.cues.remove(0);
            let mut page = jq_show::BoardPage::new("Page".into());
            page.buttons.push(jq_show::BoardButton::own(jq_show::Cell::new(0, 0), own));
            view.show.soundboard.push(page);
            store.show = Some(ShowModel::new(view));
        });
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.click("group-duplicate", cx);
        })
        .unwrap();
        window
            .update(cx, |dialog, _, cx| assert_eq!(dialog.grouping(cx), Some(false), "can be grouped"))
            .unwrap();
        let reply = requests.try_iter().find_map(|request| match request {
            Request::Edit(op, reply) if matches!(*op, EditOp::Duplicate { id, .. } if id == ids[0]) => {
                Some(reply)
            }
            _ => None,
        });
        let copy = wait("");
        let picked = copy.id;
        store.update(cx, |store, _| {
            let mut view = store.show.as_ref().unwrap().view.clone();
            let Some(CueKind::Group(inner)) = view.show.cue_mut(group).map(|cue| &mut cue.kind) else {
                panic!("a group");
            };
            inner.cues.insert(1, copy);
            store.show = Some(ShowModel::new(view));
        });
        reply.expect("the edit was sent").send(Ok(0)).unwrap();
        // The answer comes from another thread.
        cx.executor().allow_parking();
        cx.run_until_parked();
        window.update(cx, |dialog, _, _| assert_eq!(dialog.selection.selected, Some(picked))).unwrap();
    }

    /// New cues go into the group after the picked one; the add menu leaves out scene markers (groups nest).
    #[gpui_kit::test]
    fn adds_into_the_group(cx: &mut TestAppContext) {
        let (window, _, requests, group, _) = dialog(cx, 2, false);
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.click("group-add-volume", cx);
        })
        .unwrap();
        let ops = edits(&requests);
        cx.run_until_parked();
        assert!(
            matches!(ops[..], [EditOp::AddControl { kind: ControlKind::Volume, index: Some(1), targets: None, group: Some(g) }] if g == group),
            "{ops:?}"
        );
        let entries: Vec<Adds> = add_groups_at(Place::in_group(group, 0))
            .into_iter()
            .flat_map(|(_, entries)| entries)
            .map(|(_, _, adds)| adds)
            .collect();
        assert!(entries.contains(&Adds::Cue(Add::Group)) && !entries.contains(&Adds::Cue(Add::Scene)));
        assert!(
            entries.contains(&Adds::Cue(Add::Wait))
                && entries.contains(&Adds::Files(commands::Files::Playlist))
        );
    }

    /// Show mode locks every button; an empty group says so and asks to pick a cue.
    #[gpui_kit::test]
    fn show_mode_and_an_empty_group(cx: &mut TestAppContext) {
        let (window, _, _, _, _) = dialog(cx, 2, true);
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            for id in ["group-down", "group-duplicate", "group-delete", "group-add-sound", "group-add-more"] {
                assert_eq!(window.find(id).disabled(), Some(true), "{id}");
            }
        })
        .unwrap();
        let (window, _, _, _, _) = dialog(cx, 0, false);
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("group-empty").is_some());
            assert!(window.try_find("group-select-left").is_some());
            assert_eq!(window.find("group-delete").disabled(), Some(true));
        })
        .unwrap();
    }

    /// A group deleted meanwhile closes the dialog.
    #[gpui_kit::test]
    fn closes_when_the_group_goes(cx: &mut TestAppContext) {
        let (window, store, _, _, _) = dialog(cx, 1, false);
        let closed = std::rc::Rc::new(std::cell::Cell::new(false));
        let entity = window.root(cx).unwrap();
        cx.update(|cx| {
            let closed = closed.clone();
            cx.subscribe(&entity, move |_, _: &DismissEvent, _| closed.set(true)).detach();
        });
        store.update(cx, |store, cx| {
            store.show = Some(ShowModel::new(View::default()));
            cx.notify();
        });
        cx.run_until_parked();
        assert!(closed.get());
    }

    /// A nested group's caret shows its cues under it, indented, without picking it; they are picked, moved and added
    /// to in their own list. Closed with one of them picked, the group is picked. Opening the dialog on a nested group
    /// opens it in place, picked.
    #[gpui_kit::test]
    fn a_nested_group_opens_in_the_list(cx: &mut TestAppContext) {
        crate::theme::init_test(cx);
        let (tx, requests) = std::sync::mpsc::channel();
        let (first, second) = (wait(""), wait(""));
        let (first_id, second_id) = (first.id, second.id);
        let nested = Cue::new(CueKind::Group(GroupCue { cues: vec![first, second], ..GroupCue::default() }));
        let nested_id = nested.id;
        let outer =
            Cue::new(CueKind::Group(GroupCue { cues: vec![wait(""), nested], ..GroupCue::default() }));
        let outer_id = outer.id;
        let mut view = View { show: Show { cues: vec![outer], ..Show::default() }, ..View::default() };
        view.settings.show_mode = false;
        let store = cx.new(|_| Store::new(Backend::new(tx), Some(ShowModel::new(view))));
        let window = cx.add_window({
            let store = store.clone();
            move |_, cx| GroupDialog::new(store, outer_id, cx)
        });
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find(("group-cue", 2usize)).is_none(), "closed");
            assert!(window.try_find(("group-caret", 0usize)).is_none(), "no caret on a cue");
            window.click(("group-caret", 1usize), cx);
            window.render_frame(cx);
            assert!(window.try_find(("group-cue", 3usize)).is_some(), "its two cues under it");
            window.click(("group-cue", 3usize), cx);
            window.render_frame(cx);
            assert_eq!(window.find("group-down").disabled(), Some(true), "the last of its list");
            window.click("group-up", cx);
            window.click("group-add-volume", cx);
        })
        .unwrap();
        let ops = edits(&requests);
        assert!(matches!(&ops[0], EditOp::Move { ids, to: 0 } if ids == &[second_id]), "{:?}", ops[0]);
        assert!(
            matches!(ops[1], EditOp::AddControl { index: Some(2), group: Some(g), .. } if g == nested_id),
            "after it, in the nested group: {:?}",
            ops[1]
        );
        window
            .update(cx, |dialog, _, cx| {
                assert_eq!(dialog.selection.selected, Some(second_id));
                dialog.set_open(nested_id, false, cx);
                assert_eq!(dialog.selection.selected, Some(nested_id), "closed, the group is picked");
                dialog.select(Some(first_id), cx);
                dialog.show_group(nested_id, cx);
                assert_eq!((dialog.group, dialog.selection.selected), (outer_id, Some(nested_id)));
                assert!(dialog.open.contains(&nested_id));
            })
            .unwrap();
        cx.run_until_parked();
    }

    /// A nested group in the dialog's (open) and two cues before it; their ids, the window, the store and the
    /// requests sent.
    #[allow(clippy::type_complexity)]
    fn nested(
        cx: &mut TestAppContext,
    ) -> (WindowHandle<GroupDialog>, Entity<Store>, Receiver<Request>, CueId, CueId, Vec<CueId>) {
        crate::theme::init_test(cx);
        let (tx, requests) = std::sync::mpsc::channel();
        let inner = Cue::new(CueKind::Group(GroupCue { cues: vec![wait("")], ..GroupCue::default() }));
        let inner_id = inner.id;
        let cues = vec![wait(""), wait(""), inner];
        let ids: Vec<CueId> = cues.iter().map(|cue| cue.id).collect();
        let outer = Cue::new(CueKind::Group(GroupCue { cues, ..GroupCue::default() }));
        let outer_id = outer.id;
        let mut view = View { show: Show { cues: vec![outer], ..Show::default() }, ..View::default() };
        view.settings.show_mode = false;
        view.can_paste = true;
        let store = cx.new(|_| Store::new(Backend::new(tx), Some(ShowModel::new(view))));
        let window = cx.add_window({
            let store = store.clone();
            move |_, cx| GroupDialog::new(store, outer_id, cx)
        });
        window.update(cx, |dialog, _, cx| dialog.set_open(inner_id, true, cx)).unwrap();
        (window, store, requests, outer_id, inner_id, ids)
    }

    /// Ctrl and Shift pick several cues; Delete, Ctrl+C and Ctrl+X act on them all, Ctrl+V pastes after the last.
    #[gpui_kit::test]
    fn the_keys_act_on_the_picked_cues(cx: &mut TestAppContext) {
        let (window, _, requests, _, _, ids) = nested(cx);
        let close = window.update(cx, |dialog, _, _| dialog.close.clone()).unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.click(("group-cue", 0usize), cx);
            window.render_frame(cx);
            window.click_with_modifiers(("group-cue", 1usize), gpui_kit::Modifiers::shift(), cx);
            window.render_frame(cx);
            window.focus(&close, cx);
            for key in ["ctrl-c", "ctrl-x", "ctrl-v", "delete"] {
                window.press(key, cx);
            }
        })
        .unwrap();
        let ops = edits(&requests);
        let two = &ids[..2];
        assert!(matches!(&ops[0], EditOp::Copy { ids } if ids == two), "{:?}", ops[0]);
        assert!(matches!(&ops[1], EditOp::Cut { ids } if ids == two), "{:?}", ops[1]);
        assert!(
            matches!(ops[2], EditOp::Paste { after: Some(after), linked: false } if after == ids[2]),
            "{:?}",
            ops[2]
        );
        assert!(matches!(&ops[3], EditOp::Delete { ids: gone } if gone == &ids[2..]), "{:?}", ops[3]);
        cx.run_until_parked();
    }

    /// A right click opens the menu of the cue under the pointer, which pastes into the group when nothing is picked.
    #[gpui_kit::test]
    fn the_context_menu_acts_on_the_cue_under_the_pointer(cx: &mut TestAppContext) {
        let (window, _, requests, outer, _, ids) = nested(cx);
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.right_click(("group-cue", 1usize), cx);
            window.render_frame(cx);
            // Above, below, a separator, copy.
            assert_eq!(window.find(("menu-item", 3usize)).label(), Some(t!("cuemenu.copy").as_str()));
            window.click(("menu-item", 3usize), cx);
        })
        .unwrap();
        assert!(matches!(&edits(&requests)[..], [EditOp::Copy { ids: copied }] if copied == &ids[1..2]));
        window
            .update(cx, |dialog, _, cx| {
                dialog.select(None, cx);
                dialog.paste(cx);
            })
            .unwrap();
        let ops = edits(&requests);
        assert!(
            matches!(ops[..], [EditOp::PasteInto { group: Some(group), index: None, linked: false }] if group == outer),
            "{ops:?}"
        );
        cx.run_until_parked();
    }

    /// A row dragged between the nested group's cue and the end goes into the nested group; the line shows where.
    #[gpui_kit::test]
    fn rows_are_dragged_into_a_nested_group(cx: &mut TestAppContext) {
        let (window, _, requests, _, inner, ids) = nested(cx);
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            let from = window.find(("group-cue", 0usize)).bounds().center();
            window.pointer_down(from, MouseButton::Left, cx);
            window.pointer_move(from + point(px(0.0), px(10.0)), Some(MouseButton::Left), cx);
            window.render_frame(cx);
            // The lower half of the nested group's last cue (row 3): after it, still in the group.
            let last = window.find(("group-cue", 3usize)).bounds();
            let at = point(from.x, last.bottom() - px(3.0));
            window.pointer_move(at, Some(MouseButton::Left), cx);
            window.render_frame(cx);
            assert!(window.try_find("group-drag-line").is_some());
            window.pointer_up(at, MouseButton::Left, cx);
        })
        .unwrap();
        let ops = edits(&requests);
        assert!(
            matches!(&ops[..], [EditOp::MoveInto { ids: moved, group: Some(g), to: 1 }] if moved == &ids[..1] && *g == inner),
            "{ops:?}"
        );
        cx.run_until_parked();
    }

    /// Down and Up pick the next and previous row (Shift: the rows up to it), Left closes the nested group around the
    /// picked cue, Right opens the picked group; not from inside the inspector.
    /// A click that no control takes (here on the inspector's placeholder) leaves the focus in the dialog: its keys
    /// still work.
    #[gpui_kit::test]
    fn the_keys_work_after_a_click_on_no_control(cx: &mut TestAppContext) {
        let (window, _, _, _, ids) = dialog(cx, 2, false);
        window
            .update(cx, |dialog, _, cx| {
                dialog.selection = Selection::default();
                cx.notify();
            })
            .unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.render_frame(cx);
            window.click("group-select-left", cx);
            window.press("down", cx);
        })
        .unwrap();
        let (focused, picked) = cx
            .update_window(window.into(), |_, window, cx| {
                let dialog = window.root::<GroupDialog>().unwrap().unwrap();
                let dialog = dialog.read(cx);
                (dialog.focus.is_focused(window), dialog.selection.selected)
            })
            .unwrap();
        assert!(focused, "the dialog has the focus");
        assert_eq!(picked, Some(ids[0]));
    }

    #[gpui_kit::test]
    fn the_arrow_keys_walk_the_rows(cx: &mut TestAppContext) {
        let (window, _, _, _, inner, ids) = nested(cx);
        let close = window.update(cx, |dialog, _, _| dialog.close.clone()).unwrap();
        let picked =
            |cx: &mut TestAppContext| window.update(cx, |dialog, _, _| dialog.selection.clone()).unwrap();
        let press = |key: &str, cx: &mut TestAppContext| {
            cx.update_window(window.into(), |_, window, cx| {
                window.render_frame(cx);
                window.focus(&close, cx);
                window.press(key, cx);
            })
            .unwrap();
        };
        assert_eq!(picked(cx).selected, Some(ids[0]), "the first row, picked when it opens");
        press("down", cx);
        assert_eq!(picked(cx).selected, Some(ids[1]));
        for _ in 0..2 {
            press("down", cx);
        }
        let in_inner = picked(cx).selected.unwrap();
        assert!(!ids.contains(&in_inner), "the nested group's cue");
        press("left", cx);
        assert_eq!(picked(cx).selected, Some(inner), "its group closed and picked");
        press("right", cx);
        assert!(window.update(cx, |dialog, _, _| dialog.open.contains(&inner)).unwrap());
        press("up", cx);
        press("shift-up", cx);
        let selection = picked(cx);
        assert!(selection.contains(ids[0]) && selection.contains(ids[1]), "{selection:?}");
    }

    /// A group fits into a group with room for one level more, as the add menus show.
    #[gpui_kit::test]
    fn a_group_is_added_only_where_it_fits(cx: &mut TestAppContext) {
        let (_, store, _, outer, inner, _) = nested(cx);
        let deepest = Cue::new(CueKind::Group(GroupCue::default()));
        let deepest_id = deepest.id;
        store.update(cx, |store, _| {
            let mut view = store.show.as_ref().unwrap().view.clone();
            let Some(CueKind::Group(group)) = view.show.cue_mut(inner).map(|cue| &mut cue.kind) else {
                panic!("a group")
            };
            group.cues.push(deepest);
            store.show = Some(ShowModel::new(view));
        });
        store.read_with(cx, |store, _| {
            let fits = |group| commands::fits(store, Add::Group, Place::in_group(group, 0));
            assert!(fits(outer) && fits(inner));
            assert!(!fits(deepest_id), "a fourth level");
            assert!(commands::fits(store, Add::Wait, Place::in_group(deepest_id, 0)));
        });
    }

    /// The picked cue leaves the group (an undo): nothing is picked any more, so Delete does nothing.
    #[gpui_kit::test]
    fn a_cue_gone_from_the_group_is_not_acted_on(cx: &mut TestAppContext) {
        let (window, store, requests, group, ids) = dialog(cx, 2, false);
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.click(("group-cue", 1usize), cx);
        })
        .unwrap();
        store.update(cx, |store, cx| {
            let mut view = store.show.as_ref().unwrap().view.clone();
            let cue = view.show.cues.iter_mut().find(|cue| cue.id == group).unwrap();
            let CueKind::Group(inner) = &mut cue.kind else { panic!("a group") };
            let moved = inner.cues.pop().unwrap();
            assert_eq!(moved.id, ids[1]);
            view.show.cues.push(moved);
            store.show = Some(ShowModel::new(view));
            cx.notify();
        });
        let close = window.update(cx, |dialog, _, _| dialog.close.clone()).unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(window.find("group-delete").disabled(), Some(true));
            assert_eq!(window.find("group-duplicate").disabled(), Some(true));
            window.focus(&close, cx);
            window.press("delete", cx);
        })
        .unwrap();
        assert!(edits(&requests).is_empty());
    }
}
