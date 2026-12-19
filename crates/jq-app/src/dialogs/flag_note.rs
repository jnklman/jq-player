//! The note on the flag of one or several cues, from pressing the flag key twice or the cue list's menu in show mode.
//! Enter or "Save" flags the cues with it; closing the dialog leaves them as they are. Cues whose notes differ start
//! with an empty field and keep their own notes unless something is typed.

use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::*;
use gpui_kit::{
    App, Context, DismissEvent, Entity, EventEmitter, FocusHandle, Focusable, Render, SharedString,
    Subscription, TestSupportExt, Window, div, px,
};

use crate::commands::{self, Flags};
use crate::cue::cue_label;
use crate::i18n::t;
use crate::store::Store;
use crate::theme::space;
use crate::widgets::{
    DialogView, close_button, dialog_box, dialog_footer, dialog_header, hint, outline_content, primary,
    show_placeholder, text_input,
};

/// The key context around the field of a flag's note, by which the window's keys know it.
pub const FLAG_NOTE: &str = "FlagNote";

/// The dialog's width.
const WIDTH: f32 = 420.0;

/// The cues a note is asked for.
#[derive(Clone, Debug, PartialEq)]
pub struct Noting {
    /// Each with its flag as it is now.
    pub flags: Flags,
    /// The run of edits the flagging before belongs to: one undo step with the note.
    pub run: Option<u64>,
}

impl Noting {
    /// The note all the cues have; empty where they differ or have none.
    fn shared(&self) -> String {
        let mut notes = self.flags.iter().map(|(_, flag)| flag.as_deref().unwrap_or_default());
        let first = notes.next().unwrap_or_default();
        if notes.all(|note| note == first) { first.to_owned() } else { String::new() }
    }

    /// The flags with the note `typed`.
    fn with(&self, typed: &str) -> Flags {
        let keep = typed == self.shared();
        let note = |flag: &Option<String>| {
            if keep { flag.clone().unwrap_or_default() } else { typed.to_owned() }
        };
        self.flags.iter().map(|(id, flag)| (*id, Some(note(flag)))).collect()
    }
}

pub struct FlagNoteDialog {
    store: Entity<Store>,
    noting: Noting,
    note: Entity<InputState>,
    close: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<DismissEvent> for FlagNoteDialog {}

impl FlagNoteDialog {
    pub fn new(store: Entity<Store>, noting: Noting, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let note = cx.new(|cx| InputState::new(window, cx).default_value(noting.shared()));
        let subscriptions = vec![
            cx.subscribe(&note, |this, _, event: &InputEvent, cx| {
                if let InputEvent::PressEnter { .. } = event {
                    this.save(cx);
                }
            }),
            // A cue gone from the show (undone, deleted) leaves the others; without any there is nothing to note.
            cx.observe(&store, |this, store, cx| {
                let show = store.read(cx).show.as_ref();
                this.noting.flags.retain(|(id, _)| show.is_some_and(|show| show.cue(*id).is_some()));
                if this.noting.flags.is_empty() {
                    cx.emit(DismissEvent);
                }
            }),
        ];
        Self { store, noting, note, close: cx.focus_handle(), _subscriptions: subscriptions }
    }

    /// Flags the cues with the note and closes.
    fn save(&mut self, cx: &mut Context<Self>) {
        let flags = self.noting.with(self.note.read(cx).value().trim());
        if flags != self.noting.flags {
            let run = self.noting.run;
            self.store.update(cx, |store, cx| commands::set_flags(store, flags, run, cx));
        }
        cx.emit(DismissEvent);
    }
}

impl DialogView for FlagNoteDialog {
    fn label(&self, _: &App) -> SharedString {
        t!("header_cue.flag_note").into()
    }

    fn initial_focus(&self, cx: &App) -> FocusHandle {
        self.note.focus_handle(cx)
    }

    fn request_close(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(DismissEvent);
    }
}

impl Render for FlagNoteDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        show_placeholder(&self.note, t!("header_cue.flag_note_hint"), window, cx);
        let show = self.store.read(cx).show.as_ref();
        let name = match self.noting.flags.as_slice() {
            [(id, _)] => {
                show.and_then(|show| show.cue(*id)).map(|cue| t!("flag_note.cue", cue = cue_label(cue)))
            }
            several => Some(t!("header_cue.selected", count = several.len())),
        };
        let input = text_input(&self.note, false).aria_label(t!("header_cue.flag_note"));
        let content = div()
            .flex()
            .flex_col()
            .gap(space(2.0))
            .p(space(4.0))
            .child(div().key_context(FLAG_NOTE).child(input))
            .children(name.map(hint));
        let footer = dialog_footer().child(
            primary("flag-note-save")
                .min_h(space(8.0))
                .px(space(3.0))
                .accessibility_label(t!("common.save"))
                .on_click(cx.listener(|this, _, _, cx| this.save(cx)))
                .child(outline_content().child(t!("common.save"))),
        );
        dialog_box("flag-note-dialog", px(WIDTH), window)
            .child(
                dialog_header(t!("header_cue.flag_note")).child(
                    close_button(&self.close)
                        .on_click(cx.listener(|this, _, window, cx| this.request_close(window, cx))),
                ),
            )
            .child(content)
            .child(footer)
            .test_support()
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::TestAppContext;
    use gpui_kit::test::TestWindowExt;
    use jq_backend::backend::Request;
    use jq_backend::channel::Backend;
    use jq_backend::session::EditOp;
    use jq_show::{Cue, CueId, CueKind};

    use super::*;
    use crate::model::{ShowModel, View};

    #[test]
    fn notes_that_differ_stay_unless_one_is_typed() {
        let (a, b) = (CueId::new(), CueId::new());
        let noting = Noting { flags: vec![(a, Some("loud".into())), (b, None)], run: None };
        assert_eq!(noting.shared(), "");
        assert_eq!(noting.with(""), [(a, Some("loud".into())), (b, Some(String::new()))]);
        assert_eq!(noting.with("late"), [(a, Some("late".into())), (b, Some("late".into()))]);
        // One shared note can be taken away.
        let noting = Noting { flags: vec![(a, Some("loud".into()))], run: None };
        assert_eq!(noting.shared(), "loud");
        assert_eq!(noting.with(""), [(a, Some(String::new()))]);
    }

    /// Enter saves what was typed in the run of the flagging; nothing typed sends nothing.
    #[gpui_kit::test]
    fn enter_saves_the_note(cx: &mut TestAppContext) {
        crate::theme::init_test(cx);
        for typed in ["too loud", ""] {
            let cue = Cue::new(CueKind::Scene(Default::default()));
            let id = cue.id;
            let mut view = View::default();
            view.show.cues = vec![cue];
            let (tx, rx) = std::sync::mpsc::channel();
            let store = cx.new(|_| Store::new(Backend::new(tx), Some(ShowModel::new(view))));
            let noting = Noting { flags: vec![(id, Some(String::new()))], run: Some(7) };
            let window = cx.add_window(|window, cx| FlagNoteDialog::new(store, noting, window, cx));
            cx.update_window(window.into(), |root, window, cx| {
                let dialog = root.downcast::<FlagNoteDialog>().unwrap();
                let note = dialog.read(cx).note.clone();
                note.update(cx, |note, cx| note.focus(window, cx));
                window.render_frame(cx);
                if !typed.is_empty() {
                    window.input(typed, cx);
                }
                window.press("enter", cx);
            })
            .unwrap();
            let sent: Vec<_> = rx
                .try_iter()
                .filter_map(|request| match request {
                    Request::EditInRun(op, 7, _) => match *op {
                        EditOp::SetFlags { flags } => Some(flags),
                        _ => None,
                    },
                    _ => None,
                })
                .collect();
            let expected: Vec<Flags> =
                if typed.is_empty() { Vec::new() } else { vec![vec![(id, Some(typed.into()))]] };
            assert_eq!(sent, expected);
            cx.run_until_parked();
        }
    }
}
