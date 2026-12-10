//! The "Notes" tab: the detail text in the formatted text field.

use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, ElementId, SharedString, Window, div};

use super::edit::{CueEdit, Shared};
use super::rows::Rows;
use crate::i18n::t;
use crate::theme::space;
use crate::widgets::RichTextField;

/// The tab's content: the field; for several cues with different texts it is empty, with "mixed" as its placeholder.
pub fn notes_tab(edit: &CueEdit, rows: &Rows, window: &mut Window, cx: &mut App) -> AnyElement {
    let notes = edit.value(|cue| cue.notes.clone());
    let (value, placeholder): (String, SharedString) = match notes {
        Shared::Same(text) => (text, t!("notes.placeholder").into()),
        Shared::Mixed => (String::new(), t!("field.mixed").into()),
    };
    let field = window.use_keyed_state(ElementId::Name("notes-field".into()), cx, |window, cx| {
        RichTextField::new(t!("inspector.tab.notes"), window, cx)
    });
    field.update(cx, |field, cx| {
        field.on_change(rows.setter.write(|cue, text: &String| cue.notes = text.clone()));
        field.set_name(t!("inspector.tab.notes"), cx);
        field.show(&value, placeholder, rows.locked, window, cx);
    });
    div().mt(space(3.0)).child(field).into_any_element()
}
