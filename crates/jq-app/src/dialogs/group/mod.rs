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

mod edits;
mod files;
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
use jq_core::SelectionMode;
use jq_show::{ControlKind, Cue, CueId, CueKind, GroupMode};

use crate::assets::Icon;
use crate::commands::{self, Add, Adding};
use crate::cue::type_label;
use crate::i18n::t;
use crate::panels::cues::drag::{self, FileDrop, FilesLook};
use crate::panels::cues::entries::{add_buttons, group_caret};
use crate::panels::cues::rows::{CARET, rail_colour};
use crate::panels::inspector::Inspector;
use crate::selection::Selection;
use crate::store::Store;
use crate::theme::{StyleExt, color, radius, space, text};
use crate::widgets::{
    DialogView, HoverBar, KEY_CAPTURE, button, closer, context_menu, destructive, dialog_body, dialog_footer,
    dialog_header_with, hint, icon, outline, outline_content, primary, tall_dialog_box,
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

    /// Picks the one cue `id`, or none.
    fn select(&mut self, id: Option<CueId>, cx: &mut Context<Self>) {
        self.selection = Selection { selected: id, ..Selection::default() };
        cx.notify();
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

    /// The list of the rows with the one standing for dragged files, taking audio files (not while locked) and a right
    /// click.
    fn list(
        &self,
        rows: &[Row],
        locked: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let files_at = self.files_at;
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
            let row = files::files_row(&look, depth, at == 0, fills && at == shown.len());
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
        context_menu("group-menu", move |menu, _, cx| menu::context_menu(menu, &dialog, cx))
            .enabled(!locked)
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .child(list)
    }

    /// The right side: the inspector of the picked cue, or that one is to be picked.
    fn inspector_side(&self) -> impl IntoElement + use<> {
        div().key_context(INSPECTOR_CONTEXT).flex().flex_col().flex_1().min_w_0().map(|this| {
            match &self.inspector {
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
            }
        })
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
                .child(hint(type_label(cue))),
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
            .labelled(t!("group.duplicate"))
            .on_click(cx.listener(|this, _, window, cx| this.duplicate(window, cx)));
        let delete = destructive("group-delete", picked)
            .labelled(t!("common.delete"))
            .on_click(cx.listener(|this, _, _, cx| this.remove(false, cx)));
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

        let title = div().flex().items_baseline().child(self.label(cx).to_string()).child(
            div()
                .ml(space(2.0))
                .font_weight(FontWeight::NORMAL)
                .text_color(rgb(color::MUTED_FOREGROUND))
                .child(if all { t!("status.simultaneous") } else { t!("status.sequential") }),
        );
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
            .child(self.list(&rows, locked, window, cx))
            .child(self.buttons(locked, cx))
            .child(hint(if all { t!("group.hint_all") } else { t!("group.hint_sequence") }));
        // Its own focus takes a press no control takes (see [`DialogView::own_focus`]).
        tall_dialog_box("group-dialog", px(WIDTH), px(HEIGHT), window)
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key))
            .child(dialog_header_with(title).child(closer(&self.close, cx)))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .gap(space(4.0))
                    .p(space(4.0))
                    .child(left)
                    .child(self.inspector_side()),
            )
            .child(
                dialog_footer().child(
                    primary("group-done")
                        .labelled(t!("common.done"))
                        .on_click(cx.listener(|this, _, window, cx| this.request_close(window, cx))),
                ),
            )
            .test_support()
    }
}

#[cfg(test)]
mod tests;
