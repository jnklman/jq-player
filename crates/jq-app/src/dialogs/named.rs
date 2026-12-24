//! The rows of a [`RowsDialog`] whose entries only have a name to edit, and an order: the show's busses and inputs
//! ([`Named`]). Every entry needs a name, a new one gets a number in it, and there is a most a show can have.

use gpui_kit::component::input::InputState;
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Context, Entity, SharedString, Subscription, Window};
use jq_backend::session::EditOp;
use jq_show::Show;

use super::rows::{DraftRow, Look, Onward, RowsDialog, follow_typing};
use crate::i18n::t;
use crate::widgets::{field, text_input};

/// A named thing of the show. What else it has is kept as it is.
pub trait Named: Clone + PartialEq + 'static {
    /// How many a show can have.
    const MAX: usize;

    fn look() -> Look;

    /// Those of the show.
    fn items(show: &Show) -> &[Self];

    /// The edit that puts `items` in place of them.
    fn edit(items: Vec<Self>) -> EditOp;

    /// A new one with `number` in its name.
    fn numbered(number: usize) -> Self;

    fn id(&self) -> &str;

    fn name(&mut self) -> &mut String;

    /// Why it can't be removed.
    fn stays(&self) -> Option<String> {
        None
    }

    /// What says that the show has [`Named::MAX`] of them.
    fn full() -> String;

    /// The dialog that says what they are on this computer.
    fn onward() -> Onward;
}

/// One of them in the draft.
pub struct NamedRow<T> {
    /// As it was; its name is the field's.
    item: T,
    pub(super) name: Entity<InputState>,
    _subscription: Subscription,
}

impl<T: Named> DraftRow for NamedRow<T> {
    type Item = T;

    fn look() -> Look {
        T::look()
    }

    fn items(show: &Show) -> &[T] {
        T::items(show)
    }

    fn edit(items: Vec<T>) -> EditOp {
        T::edit(items)
    }

    fn new(mut item: T, window: &mut Window, cx: &mut Context<RowsDialog<Self>>) -> Self {
        let shown = item.name().clone();
        let name = cx.new(|cx| InputState::new(window, cx).default_value(shown));
        let subscription = follow_typing(&name, cx);
        Self { item, name, _subscription: subscription }
    }

    fn added(rows: &[Self], _: &App) -> T {
        T::numbered(rows.len() + 1)
    }

    fn id(&self) -> &str {
        self.item.id()
    }

    fn name(&self) -> &Entity<InputState> {
        &self.name
    }

    fn item(&self, cx: &App) -> Option<T> {
        let mut item = self.item.clone();
        *item.name() = self.name.read(cx).value().to_string();
        Some(item)
    }

    fn is_valid(item: &T) -> bool {
        !item.clone().name().trim().is_empty()
    }

    fn stays(&self) -> Option<String> {
        self.item.stays()
    }

    fn full(rows: &[Self]) -> Option<String> {
        (rows.len() >= T::MAX).then(T::full)
    }

    fn move_label(name: &str, up: bool) -> Option<String> {
        Some(if up { t!("busses.move_up", name = name) } else { t!("busses.move_down", name = name) })
    }

    fn onward() -> Option<Onward> {
        Some(T::onward())
    }

    fn remove_label(name: &str) -> String {
        t!("busses.remove", name = name)
    }

    fn fields(&self, _: usize, locked: bool, _: &mut Context<RowsDialog<Self>>) -> Vec<AnyElement> {
        let name = text_input(&self.name, locked).aria_label(SharedString::from(t!("busses.name")));
        vec![field(t!("busses.name"), name).flex_1().min_w_0().into_any_element()]
    }
}
