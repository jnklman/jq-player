//! A dialog that edits a list of the show (its inputs, busses, devices or stopwatches) as a whole in a draft, a row per entry,
//! and applies it as one undo step: each row has its fields and a remove button, "+ …" adds an entry. In show mode
//! everything is disabled. What an entry is and which fields it has says its [`DraftRow`], also whether the entries can be
//! put in another order, how many there may be and which dialog goes on from here.

use std::collections::HashMap;

use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, DismissEvent, Entity, EventEmitter, FocusHandle, Pixels, Render, ScrollHandle,
    SharedString, Subscription, TestSupportExt, WeakEntity, Window, div, px,
};
use jq_backend::session::EditOp;
use jq_show::Show;

use super::DialogKind;
use super::edit::{Draft, after_typing, edit_footer, leave, send_edit, send_edit_then};
use crate::assets::Icon;
use crate::store::Store;
use crate::theme::{radius, space};
use crate::widgets::{
    DialogHost, DialogView, HoverBar, Tip, TipExt, closing_header, dialog_body, dialog_box, ghost, hint,
    icon, outline, outline_content,
};

/// What a [`RowsDialog`] says and the ids of its elements.
pub struct Look {
    pub dialog: &'static str,
    pub width: Pixels,
    pub title: String,
    /// The hint above the rows.
    pub text: String,
    /// The id and text of the hint shown without a row.
    pub empty: Option<(&'static str, String)>,
    pub row: &'static str,
    pub remove: &'static str,
    pub add: &'static str,
    pub add_label: String,
    /// Why the draft can't be applied.
    pub invalid_tip: String,
}

/// The button beside "+ …" that closes the dialog and opens another one, which only knows what is applied: so it applies
/// the draft first, and is disabled only while that can't be done.
pub struct Onward {
    pub id: &'static str,
    pub label: String,
    pub tip: String,
    pub to: DialogKind,
}

/// An entry of the draft, being edited.
pub trait DraftRow: Sized + 'static {
    /// The entry as the show keeps it.
    type Item: Clone + PartialEq + 'static;

    fn look() -> Look;

    /// The entries of the show.
    fn items(show: &Show) -> &[Self::Item];

    /// The edit that puts `items` in place of them.
    fn edit(items: Vec<Self::Item>) -> EditOp;

    fn new(item: Self::Item, window: &mut Window, cx: &mut Context<RowsDialog<Self>>) -> Self;

    /// The entry added to `rows`.
    fn added(rows: &[Self], cx: &App) -> Self::Item;

    fn id(&self) -> &str;

    fn name(&self) -> &Entity<InputState>;

    /// The entry as edited; `None` while a field can't be read.
    fn item(&self, cx: &App) -> Option<Self::Item>;

    /// Whether the show can have the entry.
    fn is_valid(item: &Self::Item) -> bool;

    /// Why the entry can't be removed.
    fn stays(&self) -> Option<String> {
        None
    }

    /// Why no entry can be added to `rows`.
    fn full(_rows: &[Self]) -> Option<String> {
        None
    }

    /// The name of the button that moves the entry `name` up or down; `None` where the order says nothing.
    fn move_label(_name: &str, _up: bool) -> Option<String> {
        None
    }

    /// The dialog that goes on from here.
    fn onward() -> Option<Onward> {
        None
    }

    /// The name of the remove button of the entry `name`.
    fn remove_label(name: &str) -> String;

    /// The fields of row `i`, the name's first.
    fn fields(&self, i: usize, locked: bool, cx: &mut Context<RowsDialog<Self>>) -> Vec<AnyElement>;
}

pub struct RowsDialog<R: DraftRow> {
    pub(super) store: Entity<Store>,
    host: WeakEntity<DialogHost>,
    /// The entries it was opened with.
    initial: Vec<R::Item>,
    pub(super) rows: Vec<R>,
    /// The focus of each entry's buttons up and down, by its id: it goes along with the entry.
    pub(super) moves: HashMap<String, [FocusHandle; 2]>,
    close: FocusHandle,
    saving: bool,
    scroll: ScrollHandle,
    bar: HoverBar,
    _observe: Subscription,
}

impl<R: DraftRow> EventEmitter<DismissEvent> for RowsDialog<R> {}

impl<R: DraftRow> RowsDialog<R> {
    pub fn new(
        store: Entity<Store>,
        host: WeakEntity<DialogHost>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let show = store.read(cx).show.as_ref();
        let initial = show.map(|show| R::items(&show.view.show).to_vec()).unwrap_or_default();
        let rows = initial.iter().map(|item| R::new(item.clone(), window, cx)).collect();
        let observe = cx.observe(&store, |_, _, cx| cx.notify());
        Self {
            store,
            host,
            initial,
            rows,
            moves: HashMap::new(),
            close: cx.focus_handle(),
            saving: false,
            scroll: ScrollHandle::new(),
            bar: HoverBar::default(),
            _observe: observe,
        }
    }

    /// The draft as the show keeps it; `None` while a field can't be read.
    fn items(&self, cx: &App) -> Option<Vec<R::Item>> {
        self.rows.iter().map(|row| row.item(cx)).collect()
    }

    pub(super) fn draft(&self, cx: &App) -> Draft {
        let items = self.items(cx);
        Draft {
            dirty: items.as_ref() != Some(&self.initial),
            valid: items.is_some_and(|items| items.iter().all(R::is_valid)),
            locked: self.store.read(cx).locked(),
            saving: self.saving,
            stays: false,
        }
    }

    pub(super) fn add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if R::full(&self.rows).is_some() {
            return;
        }
        let item = R::added(&self.rows, cx);
        let row = R::new(item, window, cx);
        self.rows.push(row);
        cx.notify();
    }

    pub(super) fn remove(&mut self, id: &str, cx: &mut Context<Self>) {
        self.rows.retain(|row| row.id() != id || row.stays().is_some());
        cx.notify();
    }

    /// Moves an entry one place up or down.
    pub(super) fn shift(&mut self, id: &str, up: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(from) = self.rows.iter().position(|row| row.id() == id) else {
            return;
        };
        let last = self.rows.len() - 1;
        if from == if up { 0 } else { last } {
            return;
        }
        let to = if up { from - 1 } else { from + 1 };
        self.rows.swap(from, to);
        // At the end the button is disabled: the other one goes on.
        if to == if up { 0 } else { last }
            && let Some(handles) = self.moves.get(id)
            && handles[usize::from(!up)].is_focused(window)
        {
            window.focus(&handles[usize::from(up)], cx);
        }
        cx.notify();
    }

    /// Applies what was changed, closes the dialog and opens the one that goes on from here. Refused, the dialog stays;
    /// in show mode, where nothing can be applied, the draft is dropped as on closing ([`leave`]).
    fn go_on(&mut self, to: DialogKind, cx: &mut Context<Self>) {
        let draft = self.draft(cx);
        if !can_go_on(draft) {
            return;
        }
        if !draft.dirty || draft.locked {
            cx.emit(DismissEvent);
            self.store.update(cx, |store, cx| store.open_dialog(to, cx));
        } else if let Some(items) = self.items(cx) {
            self.saving = true;
            let open = move |store: &mut Store, cx: &mut Context<Store>| store.open_dialog(to, cx);
            send_edit_then(&self.store, R::edit(items), |this: &mut Self| this.saving = false, open, cx);
        }
    }

    fn cancel(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(DismissEvent);
    }

    /// Sends the draft; done, the dialog closes, refused, the refusal shows as a notice and the dialog stays.
    fn apply(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        if !self.draft(cx).can_apply() {
            return;
        }
        let Some(items) = self.items(cx) else {
            return;
        };
        self.saving = true;
        send_edit(&self.store, R::edit(items), |this: &mut Self| this.saving = false, cx);
    }

    /// The buttons that move row `i` up and down, where its entries have an order.
    fn move_buttons(&self, i: usize, locked: bool, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let row = &self.rows[i];
        let name = row.name().read(cx).value().to_string();
        let button = |up: bool| {
            let id = row.id().to_owned();
            let focus = &self.moves.get(&id)?[usize::from(!up)];
            let (button, end, sign) = if up {
                ("row-up", 0, Icon::CaretUp)
            } else {
                ("row-down", self.rows.len() - 1, Icon::CaretDown)
            };
            let label = R::move_label(&name, up)?;
            let button = ghost((button, i), !locked && i != end)
                .size(space(7.0))
                .flex_none()
                .rounded(radius::MD)
                .track_focus(focus)
                .accessibility_label(label.clone())
                .with_tip(Tip::new(label))
                .on_click(cx.listener(move |this, _, window, cx| this.shift(&id, up, window, cx)))
                .child(div().flex().child(icon(sign, px(14.0))));
            Some(button.into_any_element())
        };
        [true, false].into_iter().filter_map(button).collect()
    }

    /// Below the rows: "+ …" and the button to the dialog that goes on from here.
    fn below(&self, look: &Look, draft: Draft, cx: &mut Context<Self>) -> AnyElement {
        let full = R::full(&self.rows);
        let add = outline(look.add, !draft.locked && full.is_none())
            .accessibility_label(look.add_label.clone())
            .on_click(cx.listener(|this, _, window, cx| this.add(window, cx)))
            .child(outline_content().child(look.add_label.clone()));
        // The tooltip explains the disabled button, so it sits on a wrapper.
        let add =
            div().id("add-wrap").flex().when_some(full, |this, why| this.with_tip(Tip::new(why))).child(add);
        let onward = R::onward().map(|onward| {
            let to = onward.to;
            let ready = can_go_on(draft);
            let button = outline(onward.id, ready)
                .accessibility_label(onward.label.clone())
                .on_click(cx.listener(move |_, _, window, cx| {
                    after_typing(window, cx, move |this, _, cx| this.go_on(to, cx));
                }))
                .child(outline_content().child(onward.label));
            div()
                .id("onward-wrap")
                .flex()
                .with_tip(Tip::new(if ready || draft.valid { onward.tip } else { look.invalid_tip.clone() }))
                .child(button)
        });
        div()
            .flex()
            .flex_wrap()
            .justify_between()
            .gap(space(2.0))
            .child(add)
            .children(onward)
            .into_any_element()
    }

    /// Row `i`: its fields, then the buttons that move and remove it.
    fn row_view(&self, i: usize, look: &Look, locked: bool, cx: &mut Context<Self>) -> AnyElement {
        let row = &self.rows[i];
        let name = row.name().read(cx).value().to_string();
        let id = row.id().to_owned();
        let stays = row.stays();
        let remove = ghost((look.remove, i), !locked && stays.is_none())
            .size(space(7.0))
            .flex_none()
            .rounded(radius::MD)
            .accessibility_label(R::remove_label(&name))
            .on_click(cx.listener(move |this, _, _, cx| this.remove(&id, cx)))
            .child(div().flex().child(icon(Icon::X, px(19.2))));
        // The tooltip explains the disabled button, so it sits on a wrapper.
        let remove = div()
            .id(("remove-wrap", i))
            .flex()
            .flex_none()
            .when_some(stays, |this, why| this.with_tip(Tip::new(why)))
            .child(remove);
        div()
            .id((look.row, i))
            .flex()
            .items_end()
            .gap(space(2.0))
            .children(row.fields(i, locked, cx))
            .children(self.move_buttons(i, locked, cx))
            .child(remove)
            .test_support()
            .into_any_element()
    }
}

/// Whether the button to the next dialog works: unless there are changes that can't be applied.
fn can_go_on(draft: Draft) -> bool {
    !draft.saving && (!draft.dirty || draft.locked || draft.valid)
}

/// Draws the dialog anew with each character typed into `input`.
pub fn follow_typing<V: 'static>(input: &Entity<InputState>, cx: &mut Context<V>) -> Subscription {
    cx.subscribe(input, |_, _, event: &InputEvent, cx| {
        if matches!(event, InputEvent::Change) {
            cx.notify();
        }
    })
}

impl<R: DraftRow> DialogView for RowsDialog<R> {
    fn label(&self, _: &App) -> SharedString {
        R::look().title.into()
    }

    fn initial_focus(&self, _: &App) -> FocusHandle {
        self.close.clone()
    }

    fn request_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        leave(Self::draft, &self.host, Self::apply, window, cx);
    }
}

impl<R: DraftRow> Render for RowsDialog<R> {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let draft = self.draft(cx);
        let look = R::look();
        for row in &self.rows {
            if !self.moves.contains_key(row.id()) {
                self.moves.insert(row.id().to_owned(), [cx.focus_handle(), cx.focus_handle()]);
            }
        }
        let rows: Vec<_> = (0..self.rows.len()).map(|i| self.row_view(i, &look, draft.locked, cx)).collect();
        let below = self.below(&look, draft, cx);
        let empty = look.empty.filter(|_| rows.is_empty());
        let content = div()
            .flex()
            .flex_col()
            .gap(space(3.0))
            .p(space(4.0))
            .child(hint(look.text))
            .children(empty.map(|(id, text)| hint(text).id(id).test_support()))
            .children(rows)
            .child(below);
        let body = dialog_body(&self.scroll, |this: &mut Self| &mut this.bar, &self.bar, content, cx);
        dialog_box(look.dialog, look.width, window)
            .child(closing_header(look.title, &self.close, cx))
            .child(body)
            .child(edit_footer(draft, look.invalid_tip, Self::cancel, Self::apply, cx))
            .test_support()
    }
}
