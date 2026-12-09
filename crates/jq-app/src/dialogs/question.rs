//! A question in a dialog of its own (`QuestionDialog.svelte`, `ask` of `lib/store.svelte.ts`): title, text and its
//! answers as buttons, the default one focused (and drawn as the primary button). It is an alert dialog: no ×, the
//! overlay does not close it, and Esc answers only where the question names an answer for Esc (and the settings let
//! Esc close dialogs); otherwise Esc stays a panic.

use crate::widgets::Button;
use gpui_kit::prelude::*;
use gpui_kit::{
    App, Context, DismissEvent, Entity, EventEmitter, FocusHandle, Render, SharedString, TestSupportExt,
    Window,
};

use crate::i18n::t;
use crate::theme::space;
use crate::widgets::{
    DialogHost, DialogView, destructive, dialog_box, dialog_description, dialog_footer, dialog_header,
    fit_buttons, outline, outline_content, primary,
};

/// An answer (`Choice`).
pub struct Answer {
    pub label: String,
    /// The default answer: focused, the primary button.
    pub focus: bool,
    /// Destroys something (`danger`): the destructive button.
    pub danger: bool,
}

impl Answer {
    pub fn new(label: String) -> Self {
        Self { label, focus: false, danger: false }
    }

    pub fn focused(label: String) -> Self {
        Self { label, focus: true, danger: false }
    }

    pub fn danger(label: String) -> Self {
        Self { label, focus: false, danger: true }
    }
}

type OnAnswer = Box<dyn FnOnce(usize, &mut Window, &mut App)>;

pub struct Question {
    title: String,
    text: String,
    answers: Vec<Answer>,
    /// The answer Esc gives.
    escape: Option<usize>,
    on_answer: Option<OnAnswer>,
    focus: Vec<FocusHandle>,
}

impl EventEmitter<DismissEvent> for Question {}

/// What a question asks.
pub struct Ask {
    pub title: String,
    pub text: String,
    /// The first should be the one that changes nothing.
    pub answers: Vec<Answer>,
    /// The answer Esc gives (with `close_first`).
    pub escape: Option<usize>,
}

/// Asks in a dialog on `host`; `on_answer` gets the index of the answer chosen.
pub fn ask(
    host: &Entity<DialogHost>,
    ask: Ask,
    on_answer: impl FnOnce(usize, &mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let Ask { title, text, answers, escape } = ask;
    let question = cx.new(|cx| Question {
        title,
        text,
        focus: answers.iter().map(|_| cx.focus_handle()).collect(),
        answers,
        escape,
        on_answer: Some(Box::new(on_answer)),
    });
    host.update(cx, |host, cx| host.open(question, window, cx));
}

/// `askUnsaved`: whether to keep editing (Esc, the default), discard the changes or (when they can be) apply them.
pub fn ask_unsaved(
    host: &Entity<DialogHost>,
    can_apply: bool,
    on_answer: impl FnOnce(Unsaved, &mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let mut answers = vec![Answer::focused(t!("unsaved.stay")), Answer::new(t!("unsaved.discard"))];
    if can_apply {
        answers.push(Answer::new(t!("unsaved.apply")));
    }
    let answered = move |i: usize, window: &mut Window, cx: &mut App| {
        let answer = match i {
            1 => Unsaved::Discard,
            2 => Unsaved::Apply,
            _ => Unsaved::Stay,
        };
        on_answer(answer, window, cx);
    };
    let question = Ask { title: t!("unsaved.title"), text: t!("unsaved.text"), answers, escape: Some(0) };
    ask(host, question, answered, window, cx);
}

/// The answers of [`ask_unsaved`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unsaved {
    Stay,
    Discard,
    Apply,
}

impl Question {
    fn default_answer(&self) -> usize {
        self.answers.iter().position(|answer| answer.focus).unwrap_or(0)
    }

    fn answer(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(on_answer) = self.on_answer.take() else {
            return;
        };
        cx.emit(DismissEvent);
        on_answer(i, window, cx);
    }
}

impl DialogView for Question {
    fn label(&self, _: &App) -> SharedString {
        self.title.clone().into()
    }

    fn initial_focus(&self, _: &App) -> FocusHandle {
        self.focus[self.default_answer()].clone()
    }

    fn request_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(escape) = self.escape {
            self.answer(escape, window, cx);
        }
    }

    fn closes_on_escape(&self, _: &App) -> bool {
        self.escape.is_some()
    }

    fn alert(&self) -> bool {
        true
    }
}

impl Render for Question {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let buttons: Vec<Button> = self
            .answers
            .iter()
            .enumerate()
            .map(|(i, answer)| {
                let id = ("answer", i);
                let button = if answer.danger {
                    destructive(id, true)
                } else if answer.focus {
                    primary(id).min_h(space(8.0)).px(space(3.0))
                } else {
                    outline(id, true)
                };
                button
                    .track_focus(&self.focus[i])
                    .accessibility_label(answer.label.clone())
                    .on_click(cx.listener(move |this, _, window, cx| this.answer(i, window, cx)))
                    .child(outline_content().child(answer.label.clone()))
            })
            .collect();
        let width =
            fit_buttons(self.answers.iter().map(|answer| (answer.label.as_str(), answer.focus)), window);
        dialog_box("question", width, window)
            .child(dialog_header(self.title.clone()))
            .child(dialog_description(self.text.clone()))
            .child(dialog_footer().children(buttons))
            .test_support()
    }
}
