//! The cues of a group, edited in a dialog of their own (opened by the inspector's "Edit group …"): on the left the
//! group's cues as a list to pick from, with up, down, duplicate and delete for the picked one and the add buttons
//! (sound, volume and the add menu without groups and scene markers), each new cue going after the picked one and
//! becoming picked; on the right an inspector pinned to the picked cue. The first cue is picked when it opens.
//!
//! "Edit group" of a nested group in its inspector switches the dialog to that group (there is one group dialog).
//!
//! Audio files dragged from the file manager onto the list become sound cues of the group where they are dropped (as
//! the cue list takes them: `panels::cues::drag::FileDrop`), the first one picked.
//!
//! The dialog edits the show directly: undo and redo stay the show's, Delete removes the picked cue
//! (not while typing or in show mode), and a group deleted meanwhile closes it. Show mode locks the buttons; the
//! inspector locks itself.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gpui_kit::prelude::*;
use gpui_kit::{
    Anchor, App, Bounds, Context, DismissEvent, Entity, EventEmitter, FocusHandle, FontWeight, KeyDownEvent,
    Pixels, Render, Role, ScrollHandle, SharedString, Subscription, TestSupportExt, WeakEntity, Window,
    canvas, div, point, px, relative, rgb,
};
use jq_backend::session::EditOp;
use jq_show::{ControlKind, Cue, CueId, CueKind, GroupMode};

use crate::assets::Icon;
use crate::commands::{self, Add, Adding, Place};
use crate::control::type_label;
use crate::i18n::t;
use crate::layout::Mode;
use crate::panels::cues::drag::{self, FileDrag, FileDrop, FilesLook};
use crate::panels::cues::toolbar::{Adds, add_groups};
use crate::panels::inspector::Inspector;
use crate::store::Store;
use crate::theme::{StyleExt, alpha, color, font, radius, space, text};
use crate::widgets::{
    DialogView, HoverBar, KEY_CAPTURE, Menu, MenuExt, MenuItem, Tip, TipExt, button, close_button,
    commit_typing, destructive, dialog_body, dialog_box, dialog_footer, dialog_header_with, ghost, hint,
    icon, outline, outline_content, primary,
};

/// The dialog's width.
const WIDTH: f32 = 1152.0;
/// The dialog's height, at most the window less 32 px.
const HEIGHT: f32 = 760.0;

pub struct GroupDialog {
    store: Entity<Store>,
    group: CueId,
    /// The groups it was opened on before going into a nested one, the outermost first: the back button goes up to the
    /// last.
    outer: Vec<CueId>,
    /// The cue picked on the left, shown in the inspector.
    selected: Option<CueId>,
    inspector: Option<Entity<Inspector>>,
    close: FocusHandle,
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

/// Whether `id` is one of `cues`, or inside one of their groups.
fn holds(cues: &[Cue], id: CueId) -> bool {
    cues.iter()
        .any(|cue| cue.id == id || matches!(&cue.kind, CueKind::Group(group) if holds(&group.cues, id)))
}

/// How a group is named in the title and the back button: "Group 3 · Title".
fn group_name(cue: Option<&Cue>) -> String {
    let number = cue.map(|cue| cue.number.clone()).unwrap_or_default();
    let title = cue
        .map(|cue| cue.title.clone())
        .filter(|title| !title.is_empty())
        .unwrap_or_else(|| t!("group.untitled"));
    format!("{} · {title}", t!("group.title", number = number))
}

/// The group `id`'s cues, `None` if it is no group (any more).
fn cues_of(store: &Store, id: CueId) -> Option<&[Cue]> {
    match &store.show.as_ref()?.cue(id)?.kind {
        CueKind::Group(group) => Some(&group.cues),
        _ => None,
    }
}

impl GroupDialog {
    pub fn new(store: Entity<Store>, group: CueId, cx: &mut Context<Self>) -> Self {
        let observe = cx.observe(&store, |this: &mut Self, store, cx| {
            // A group deleted meanwhile (undo, another edit) goes back to the group around it, else closes the dialog.
            if cues_of(store.read(cx), this.group).is_none() && !this.back(cx) {
                cx.emit(DismissEvent);
            }
            cx.notify();
        });
        let selected = cues_of(store.read(cx), group).and_then(|cues| cues.first()).map(|cue| cue.id);
        Self {
            store,
            group,
            outer: Vec::new(),
            selected,
            inspector: None,
            close: cx.focus_handle(),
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

    /// Shows the group `group` from now on, its first cue picked. A group inside the shown one is gone into (the back
    /// button returns), one around it is gone back to, any other starts afresh.
    pub fn show_group(&mut self, group: CueId, cx: &mut Context<Self>) {
        if group == self.group {
            return;
        }
        let store = self.store.read(cx);
        if let Some(at) = self.outer.iter().position(|&outer| outer == group) {
            self.outer.truncate(at);
        } else if cues_of(store, self.group).is_some_and(|cues| holds(cues, group)) {
            self.outer.push(self.group);
        } else {
            self.outer.clear();
        }
        self.group = group;
        // Files dropped onto the group before go there without a row here.
        self.dropped = None;
        self.selected = cues_of(self.store.read(cx), group).and_then(|cues| cues.first()).map(|cue| cue.id);
        cx.notify();
    }

    /// Back to the group around the shown one that still is one, the group it came from picked (else the first cue).
    /// False if there is none.
    fn back(&mut self, cx: &mut Context<Self>) -> bool {
        let came_from = self.group;
        while let Some(outer) = self.outer.pop() {
            let Some(cues) = cues_of(self.store.read(cx), outer) else {
                continue;
            };
            let picked = if holds(cues, came_from) {
                cues.iter().find(|cue| holds(std::slice::from_ref(cue), came_from)).map(|cue| cue.id)
            } else {
                cues.first().map(|cue| cue.id)
            };
            self.group = outer;
            self.dropped = None;
            self.selected = picked;
            cx.notify();
            return true;
        }
        false
    }

    /// The back button (a ghost button, as the ×): up to the group the shown one was opened from; there at the top
    /// level too, disabled, so the title stays in its place.
    fn back_button(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let label = match self.outer.last() {
            Some(&outer) => {
                let name = group_name(self.store.read(cx).show.as_ref().and_then(|show| show.cue(outer)));
                t!("group.back", group = name)
            }
            None => t!("group.up"),
        };
        ghost("group-back", !self.outer.is_empty())
            .size(space(7.0))
            .flex_none()
            .rounded(radius::MD)
            .accessibility_label(label.clone())
            .on_click(cx.listener(|this, _, _, cx| {
                this.back(cx);
            }))
            .child(div().flex().child(icon(Icon::ArrowElbowLeftUp, px(16.0))))
            .with_tip(Tip::new(label))
    }

    fn children(&self, cx: &App) -> Vec<Cue> {
        cues_of(self.store.read(cx), self.group).map(<[Cue]>::to_vec).unwrap_or_default()
    }

    fn locked(&self, cx: &App) -> bool {
        self.store.read(cx).show.as_ref().is_none_or(|show| show.mode() == Mode::Show)
    }

    /// Where the picked cue is among the group's cues.
    fn index(&self, children: &[Cue]) -> Option<usize> {
        let selected = self.selected?;
        children.iter().position(|cue| cue.id == selected)
    }

    /// The picked cue, while it is one of the group's: an undo can take it out of the group.
    fn picked(&self, children: &[Cue]) -> Option<CueId> {
        self.selected.filter(|_| self.index(children).is_some())
    }

    fn select(&mut self, id: Option<CueId>, cx: &mut Context<Self>) {
        self.selected = id;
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
        if self.locked(cx) {
            return;
        }
        let children = self.children(cx);
        let index = self.index(&children).map_or(children.len(), |at| at + 1);
        let place = Place { index: Some(index), group: Some(self.group) };
        let added = commands::add_cue(&self.store, what, place, window, cx);
        self.select_added(added, cx);
    }

    /// The library dialog, to add a cue from a preset after the picked one.
    fn add_from_library(&mut self, cx: &mut Context<Self>) {
        if self.locked(cx) {
            return;
        }
        let children = self.children(cx);
        let index = self.index(&children).map_or(children.len(), |at| at + 1);
        let place = Place { index: Some(index), group: Some(self.group) };
        self.store.update(cx, |store, cx| store.open_dialog(crate::dialogs::DialogKind::Library(place), cx));
    }

    /// The copy goes right after the original, with what is typed in the inspector, and becomes picked.
    fn duplicate(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.picked(&self.children(cx)).filter(|_| !self.locked(cx)) else {
            return;
        };
        commit_typing(window, cx);
        let copied = self.store.update(cx, |store, cx| commands::duplicate_cue(store, id, cx));
        self.select_added(copied, cx);
    }

    /// The picked cue one place up (`by` −1) or down.
    fn shift(&mut self, by: isize, cx: &mut Context<Self>) {
        let children = self.children(cx);
        let (Some(id), Some(at)) = (self.selected, self.index(&children)) else {
            return;
        };
        let Some(to) = at.checked_add_signed(by).filter(|to| *to < children.len()) else {
            return;
        };
        if !self.locked(cx) {
            self.edit(EditOp::Move { ids: vec![id], to }, cx);
        }
    }

    /// Deletes the picked cue; the next one (else the one before) is picked.
    fn remove(&mut self, cx: &mut Context<Self>) {
        let children = self.children(cx);
        let (Some(id), false) = (self.picked(&children), self.locked(cx)) else {
            return;
        };
        let next = self
            .index(&children)
            .and_then(|at| children.get(at + 1).or_else(|| children.get(at.checked_sub(1)?)));
        self.edit(EditOp::Delete { ids: vec![id] }, cx);
        self.select(next.map(|cue| cue.id), cx);
    }

    /// Where files over the list go: their index among the group's cues, found as the cue list finds it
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

    /// Files let go over the list become sound cues of the group there, the first one picked; the row standing for
    /// them stays until they are shown (in the same update), or goes when nothing is added.
    fn files_dropped(&mut self, files: FileDrag, _: &mut Window, cx: &mut Context<Self>) {
        self.files.drag = Some(files);
        let target = self.files_index();
        let files = self.files.drag.take();
        let (Some(index), Some(files)) = (target.filter(|_| !self.locked(cx)), files) else {
            return;
        };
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
        let place = Place { index: Some(index), group: Some(self.group) };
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

    /// Scrolls the list while files are near its top or bottom edge, faster closer to it.
    fn files_scroll(&mut self, window: &mut Window) {
        let Some(at) = self.files.over() else {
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

    /// Delete removes the picked cue: not while typing (a text field, a key field recording), not in a
    /// menu, not with modifiers. The dialog only gets the key while it is on top and the focus is inside it.
    fn on_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let keys = &e.keystroke;
        if keys.key != "delete" || keys.modifiers.modified() {
            return;
        }
        let typing = window.context_stack().iter().any(|context| {
            context.contains("Input") || context.contains("PopupMenu") || context.contains(KEY_CAPTURE)
        });
        if typing || self.picked(&self.children(cx)).is_none() || self.locked(cx) {
            return;
        }
        cx.stop_propagation();
        if !e.is_held {
            self.remove(cx);
        }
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

    /// A cue of the list (an option): number, title, type; on `selected` when picked, else on `hover` while hovered.
    ///
    /// The line under it (`row_line`) is on a wrapper: GPUI paints a box's border over its children, so on the row it
    /// would cover the ring's bottom. A row at the list's top (`first`) or, when the rows fill the list, at its bottom
    /// (`last`, without its line there: the list's border is) takes the list's rounded corners, so its background and
    /// ring follow them instead of being cut off by them.
    fn row(&self, i: usize, cue: &Cue, first: bool, last: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let picked = self.selected == Some(cue.id);
        // The list's `radius::LG` inside its 1 px border.
        let corner = radius::LG - px(1.0);
        let title = if cue.title.is_empty() { t!("group.untitled") } else { cue.title.clone() };
        let id = cue.id;
        // Picked, it keeps `selected` under the pointer and while pressed (no hover colour of its own).
        let row = button(
            ("group-cue", i),
            color::FOREGROUND,
            Some(if picked { color::SELECTED } else { color::HOVER }),
        )
        .option(picked)
        // The focus ring inside the row.
        .ring_offset(-2.0)
        .accessibility_label(format!("{} {title}", cue.number))
        .w_full()
        .rounded(px(0.0))
        .when(first, |this| this.rounded_t(corner))
        .when(last, |this| this.rounded_b(corner))
        .when(picked, |this| this.bg(rgb(color::SELECTED)))
        .px(space(3.0))
        .py(space(2.0))
        .on_click(cx.listener(move |this, _, _, cx| this.select(Some(id), cx)))
        .child(
            div()
                .flex()
                .w_full()
                .min_w_0()
                .items_center()
                .gap(space(2.0))
                .text(text::arbitrary(13.0))
                .child(
                    // 40 px, but a longer number widens it (up to 40 % of the row, then cut with an ellipsis) instead
                    // of running over the title.
                    div()
                        .min_w(space(10.0))
                        .max_w(relative(0.4))
                        .flex_none()
                        .truncate()
                        .font_family(font::MONO)
                        .text_color(rgb(color::MUTED_FOREGROUND))
                        .child(cue.number.clone()),
                )
                .child(div().min_w_0().flex_grow(1.0).truncate().child(title))
                .child(div().text(text::XS).text_color(rgb(color::MUTED_FOREGROUND)).child(type_label(cue))),
        );
        let measured = self.row_bounds.clone();
        div()
            .relative()
            .when(!last, |this| this.border_b_1().border_color(rgb(color::ROW_LINE)))
            .child(row)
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

    /// The buttons below the list, `locked` in show mode.
    fn buttons(&self, children: &[Cue], locked: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let index = self.index(children);
        let picked = index.is_some() && !locked;
        let up = outline("group-up", !locked && index.is_some_and(|at| at > 0))
            .accessibility_label(t!("group.move_up"))
            .on_click(cx.listener(|this, _, _, cx| this.shift(-1, cx)))
            .child(outline_content().child(icon(Icon::CaretUp, px(16.0))));
        let down = outline("group-down", !locked && index.is_some_and(|at| at + 1 < children.len()))
            .accessibility_label(t!("group.move_down"))
            .on_click(cx.listener(|this, _, _, cx| this.shift(1, cx)))
            .child(outline_content().child(icon(Icon::CaretDown, px(16.0))));
        let duplicate = outline("group-duplicate", picked)
            .accessibility_label(t!("group.duplicate"))
            .on_click(cx.listener(|this, _, window, cx| this.duplicate(window, cx)))
            .child(outline_content().child(t!("group.duplicate")));
        let delete = destructive("group-delete", picked)
            .accessibility_label(t!("common.delete"))
            .on_click(cx.listener(|this, _, _, cx| this.remove(cx)))
            .child(outline_content().child(t!("common.delete")));
        let sound =
            outline("group-add-sound", !locked)
                .accessibility_label(t!("group.add_sound"))
                .on_click(cx.listener(|this, _, window, cx| {
                    this.add(Adding::Files(commands::Files::Sounds), window, cx)
                }))
                .child(outline_content().child(t!("group.add_sound")));
        let volume = outline("group-add-volume", !locked)
            .accessibility_label(t!("group.add_volume"))
            .on_click(cx.listener(|this, _, window, cx| {
                this.add(Adding::Cue(Add::Control(ControlKind::Volume)), window, cx);
            }))
            .child(outline_content().child(t!("group.add_volume")));
        let this = cx.entity().downgrade();
        let more =
            outline("group-add-more", !locked)
                .accessibility_label(t!("group.add_more"))
                .child(outline_content().child(t!("group.add_more")).child(
                    div().text_color(rgb(color::MUTED_FOREGROUND)).child(icon(Icon::CaretDown, px(14.0))),
                ))
                .menu(Anchor::TopLeft, move |menu, _, _| add_menu(menu, this.clone()));
        div()
            .flex()
            .flex_col()
            .gap(space(2.0))
            .child(div().flex().gap(space(1.5)).child(up).child(down).child(duplicate).child(delete))
            .child(div().flex().flex_wrap().gap(space(1.5)).child(sound).child(volume).child(more))
    }
}

/// The entries of a group's add menu (the cue list's without what only the main list takes): headings with their names
/// and what each adds, groups left out where none is left.
fn group_entries() -> Vec<(String, Vec<(String, Adds)>)> {
    add_groups()
        .into_iter()
        .map(|(heading, entries)| {
            let entries = entries
                .into_iter()
                .filter(|(_, _, adds)| !matches!(adds, Adds::Cue(add) if commands::main_list_only(*add)))
                .map(|(label, _, adds)| (label, adds))
                .collect::<Vec<_>>();
            (heading, entries)
        })
        .filter(|(_, entries)| !entries.is_empty())
        .collect()
}

/// The add menu of a group: [`group_entries`] without icons.
fn add_menu(menu: Menu, dialog: WeakEntity<GroupDialog>) -> Menu {
    let mut menu = menu.accessibility_label(t!("group.add_more"));
    for (i, (heading, entries)) in group_entries().into_iter().enumerate() {
        if i > 0 {
            menu = menu.separator();
        }
        menu = menu.heading(heading);
        for (label, adds) in entries {
            let dialog = dialog.clone();
            menu = menu.item(MenuItem::new(label).on_click(move |window, cx| {
                let what = match adds {
                    Adds::Cue(add) => Adding::Cue(add),
                    Adds::Files(files) => Adding::Files(files),
                    Adds::Library => {
                        let _ = dialog.update(cx, |dialog, cx| dialog.add_from_library(cx));
                        return;
                    }
                };
                let _ = dialog.update(cx, |dialog, cx| dialog.add(what, window, cx));
            }));
        }
    }
    menu
}

/// The row standing for audio files dragged over the list, where they would go (as in the cue list, `rows::files_row`):
/// tinted with `primary` at 10 %, with the sound cue a file becomes at 30 %, or only the count of several.
fn files_row(look: &FilesLook, first: bool, last: bool) -> impl IntoElement + use<> {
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
        .px(space(3.0))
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
                .child(
                    div()
                        .min_w(space(10.0))
                        .max_w(relative(0.4))
                        .flex_none()
                        .truncate()
                        .font_family(font::MONO)
                        .text_color(rgb(color::MUTED_FOREGROUND))
                        .children(look.number.clone()),
                )
                .child(div().min_w_0().flex_grow(1.0).truncate().child(look.title.clone()))
                .child(div().text(text::XS).text_color(rgb(color::MUTED_FOREGROUND)).child(t!("type.sound"))),
        )
        .children(look.count.clone().map(|count| {
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .text(text::arbitrary(13.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(color::PRIMARY))
                .child(count)
        }))
        .test_support()
}

impl DialogView for GroupDialog {
    fn label(&self, cx: &App) -> SharedString {
        group_name(self.store.read(cx).show.as_ref().and_then(|show| show.cue(self.group))).into()
    }

    fn initial_focus(&self, _: &App) -> FocusHandle {
        self.close.clone()
    }

    fn request_close(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(DismissEvent);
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
        let children = self.children(cx);
        let locked = self.locked(cx);
        let group = self.store.read(cx).show.as_ref().and_then(|show| show.cue(self.group)).cloned();
        let all = matches!(group.as_ref().map(|cue| &cue.kind), Some(CueKind::Group(inner)) if inner.mode == GroupMode::All);
        let shown = self.index(&children).and(self.selected);
        self.sync_inspector(shown, window, cx);
        self.files_scroll(window);
        self.row_bounds.borrow_mut().truncate(children.len());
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
        let mut rows: Vec<_> = children
            .iter()
            .enumerate()
            .map(|(i, cue)| {
                let first = i == 0 && files_at != Some(0);
                let last = fills && i + 1 == children.len() && files_at != Some(children.len());
                self.row(i, cue, first, last, cx).into_any_element()
            })
            .collect();
        let look = match (&self.dropped, &self.files.drag) {
            (Some((_, look, _)), _) => Some(look.clone()),
            (None, Some(files)) => Some(files.look()),
            (None, None) => None,
        };
        if let (Some(at), Some(mut look)) = (files_at, look) {
            let at = at.min(rows.len());
            if look.count.is_none() {
                let show = self.store.read(cx).show.as_ref();
                look.number = show.and_then(|show| commands::new_number(show, Some(self.group), at));
            }
            let row = files_row(&look, at == 0, fills && at == rows.len());
            rows.insert(at, row.into_any_element());
        }
        let list_content = div().id("group-cues").role(Role::ListBox).flex().flex_col().map(|this| {
            if rows.is_empty() {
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
                this.children(rows)
            }
        });
        let measured = self.list_bounds.clone();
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
            .child(canvas(move |bounds, _, _| measured.set(bounds), |_, _, _, _| {}).absolute().inset_0());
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
        let left = div()
            .id("group-left")
            .role(Role::Group)
            .aria_label(t!("group.cues_label"))
            .flex()
            .flex_col()
            .w(space(80.0))
            .flex_none()
            .gap(space(2.0))
            .child(list)
            .child(self.buttons(&children, locked, cx))
            .child(hint(if all { t!("group.hint_all") } else { t!("group.hint_sequence") }));
        let right = div().flex().flex_col().flex_1().min_w_0().map(|this| match &self.inspector {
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
        dialog_box("group-dialog", px(WIDTH), window)
            .h(height)
            .on_key_down(cx.listener(Self::on_key))
            .child(
                dialog_header_with(
                    div().flex().items_center().gap(space(2.0)).child(self.back_button(cx)).child(title),
                )
                .child(
                    close_button(&self.close)
                        .on_click(cx.listener(|this, _, window, cx| this.request_close(window, cx))),
                ),
            )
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

    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{TestAppContext, WindowHandle};
    use jq_backend::backend::Request;
    use jq_backend::channel::Backend;
    use jq_show::{GroupCue, Show, WaitCue};

    use super::*;
    use crate::model::{ShowModel, View};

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
            // The number the new cue gets between 1.1 and 1.2, and its title.
            assert_eq!(window.find("files-row").label(), Some("1.15 Rain"));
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
        window.update(cx, |dialog, _, _| assert_eq!(dialog.selected, Some(ids[2]))).unwrap();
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

    /// New cues go into the group after the picked one; the add menu leaves out groups and scene markers.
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
        let entries: Vec<Adds> =
            group_entries().into_iter().flat_map(|(_, entries)| entries).map(|(_, adds)| adds).collect();
        assert!(!entries.contains(&Adds::Cue(Add::Group)) && !entries.contains(&Adds::Cue(Add::Scene)));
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

    /// "Edit group" of a nested group switches the dialog to it, its first cue picked; the back button returns to the
    /// outer group with the nested one picked, as does deleting the nested group.
    #[gpui_kit::test]
    fn goes_into_a_nested_group_and_back(cx: &mut TestAppContext) {
        crate::theme::init_test(cx);
        let (tx, _requests) = std::sync::mpsc::channel();
        let first = wait("1.1.1");
        let first_id = first.id;
        let nested = Cue::new(CueKind::Group(GroupCue { cues: vec![first], ..GroupCue::default() }));
        let nested_id = nested.id;
        let outer =
            Cue::new(CueKind::Group(GroupCue { cues: vec![wait("1.1"), nested], ..GroupCue::default() }));
        let outer_id = outer.id;
        let view = View { show: Show { cues: vec![outer.clone()], ..Show::default() }, ..View::default() };
        let store = cx.new(|_| Store::new(Backend::new(tx), Some(ShowModel::new(view))));
        let window = cx.add_window({
            let store = store.clone();
            move |_, cx| GroupDialog::new(store, outer_id, cx)
        });
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(window.find("group-back").disabled(), Some(true), "nothing to go back to");
        })
        .unwrap();
        let into_nested = |cx: &mut TestAppContext| {
            window
                .update(cx, |dialog, _, cx| {
                    dialog.show_group(nested_id, cx);
                    assert_eq!((dialog.group, dialog.selected), (nested_id, Some(first_id)));
                })
                .unwrap();
        };
        into_nested(cx);
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find(("group-cue", 1usize)).is_none());
            assert_ne!(window.find("group-back").disabled(), Some(true));
            window.click("group-back", cx);
        })
        .unwrap();
        window
            .update(cx, |dialog, _, _| {
                assert_eq!((dialog.group, dialog.selected), (outer_id, Some(nested_id)));
                assert!(dialog.outer.is_empty());
            })
            .unwrap();
        // The nested group deleted (here: the outer one holds only its first cue now).
        into_nested(cx);
        let mut without = outer;
        if let CueKind::Group(group) = &mut without.kind {
            group.cues.truncate(1);
        }
        store.update(cx, |store, cx| {
            store.show = Some(ShowModel::new(View {
                show: Show { cues: vec![without], ..Show::default() },
                ..View::default()
            }));
            cx.notify();
        });
        cx.run_until_parked();
        window.update(cx, |dialog, _, _| assert_eq!(dialog.group, outer_id)).unwrap();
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
