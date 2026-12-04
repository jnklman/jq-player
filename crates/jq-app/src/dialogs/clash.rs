//! What to do with picked files whose name is taken in the media folder (`ClashDialog.svelte`, `askClashes`): per
//! file rename the copy (keep both, the default), use the existing file (not for a name taken by another file of the
//! same pick) or skip it; with several files the same choice for all at once. "Apply" (focused) answers with a
//! choice per file, "Cancel" (and Esc where the settings let it close dialogs) cancels the whole pick. A question:
//! no ×, the overlay does not close it.

use std::collections::HashMap;
use std::path::PathBuf;

use gpui_kit::prelude::*;
use gpui_kit::{
    App, Context, DismissEvent, EventEmitter, FocusHandle, Render, ScrollHandle, SharedString,
    TestSupportExt, Window, div, px, rgb,
};
use jq_backend::session::OnClash;

use crate::i18n::t;
use crate::theme::{StyleExt, color, space, text};
use crate::widgets::{
    Choice, DialogView, HoverBar, Tip, TipExt, dialog_body, dialog_box, dialog_description, dialog_footer,
    dialog_header, hint, outline, outline_content, primary, select,
};

/// `max-w-160`.
const WIDTH: gpui_kit::Pixels = px(640.0);

/// A picked file whose name is taken when copied in (`ImportClash`).
#[derive(Clone, Debug, PartialEq)]
pub struct Clash {
    pub path: PathBuf,
    /// The stored path of the file that has the name.
    pub existing: String,
    /// Taken by an earlier file of the same pick, not by one in the media folder.
    pub picked: bool,
}

/// A choice per clashing path.
pub type Choices = HashMap<PathBuf, OnClash>;

type OnAnswer = Box<dyn FnOnce(Option<Choices>, &mut Window, &mut App)>;

/// The choices in their order, with their names.
fn choices() -> [(OnClash, String); 3] {
    [
        (OnClash::Rename, t!("clash.rename")),
        (OnClash::UseExisting, t!("clash.use_existing")),
        (OnClash::Skip, t!("clash.skip")),
    ]
}

/// A path's file name and its folder.
fn split(path: &str) -> (String, String) {
    match path.rfind(['/', '\\']) {
        Some(at) => (path[at + 1..].to_owned(), path[..at].to_owned()),
        None => (path.to_owned(), String::new()),
    }
}

/// `setAll`: `choice` for every clash it makes sense for (using the existing file not for one taken by the pick).
pub fn set_all(choices: &mut Choices, clashes: &[Clash], choice: OnClash) {
    for clash in clashes {
        if choice != OnClash::UseExisting || !clash.picked {
            choices.insert(clash.path.clone(), choice);
        }
    }
}

/// The answer: each clash's choice, renaming where none was made.
pub fn answer_of(choices: &Choices, clashes: &[Clash]) -> Choices {
    clashes
        .iter()
        .map(|clash| (clash.path.clone(), choices.get(&clash.path).copied().unwrap_or(OnClash::Rename)))
        .collect()
}

pub struct ClashDialog {
    clashes: Vec<Clash>,
    choices: Choices,
    on_answer: Option<OnAnswer>,
    accept: FocusHandle,
    scroll: ScrollHandle,
    bar: HoverBar,
}

impl EventEmitter<DismissEvent> for ClashDialog {}

impl ClashDialog {
    pub fn new(
        clashes: Vec<Clash>,
        on_answer: impl FnOnce(Option<Choices>, &mut Window, &mut App) + 'static,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            clashes,
            choices: Choices::new(),
            on_answer: Some(Box::new(on_answer)),
            accept: cx.focus_handle(),
            scroll: ScrollHandle::new(),
            bar: HoverBar::default(),
        }
    }

    fn answer(&mut self, choices: Option<Choices>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(on_answer) = self.on_answer.take() else {
            return;
        };
        cx.emit(DismissEvent);
        on_answer(choices, window, cx);
    }

    fn choice_of(&self, clash: &Clash) -> OnClash {
        self.choices.get(&clash.path).copied().unwrap_or(OnClash::Rename)
    }

    fn row(&self, i: usize, clash: &Clash, cx: &mut Context<Self>) -> impl IntoElement {
        let full = clash.path.to_string_lossy().to_string();
        let (name, dir) = split(&full);
        let offered: Vec<Choice<OnClash>> = choices()
            .into_iter()
            .filter(|(choice, _)| *choice != OnClash::UseExisting || !clash.picked)
            .map(|(choice, label)| Choice::new(choice, label))
            .collect();
        let this = cx.entity().downgrade();
        let path = clash.path.clone();
        let chooser = select(
            ("clash-choice", i),
            offered,
            &self.choice_of(clash),
            false,
            t!("clash.action_for", name = name.as_str()),
            move |choice, _, cx| {
                let path = path.clone();
                let _ = this.update(cx, |this, cx| {
                    this.choices.insert(path, choice);
                    cx.notify();
                });
            },
            cx,
        );
        let what = if clash.picked {
            t!("clash.same_picked")
        } else {
            t!("clash.existing", name = clash.existing.as_str())
        };
        div()
            .id(("clash", i))
            .flex()
            .items_center()
            .gap(space(3.0))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .gap(space(0.5))
                    .child(
                        div()
                            .id(("clash-name", i))
                            .truncate()
                            .text(text::arbitrary(13.0))
                            .text_color(rgb(color::FG))
                            .child(name)
                            .with_tip(Tip::new(full)),
                    )
                    .child(div().id(("clash-dir", i)).child(hint(what).truncate()).with_tip(Tip::new(dir))),
            )
            .child(div().w(space(56.0)).flex_none().child(chooser))
            .test_support()
    }
}

impl DialogView for ClashDialog {
    fn label(&self, _: &App) -> SharedString {
        t!("clash.title").into()
    }

    fn initial_focus(&self, _: &App) -> FocusHandle {
        self.accept.clone()
    }

    /// Esc (with `close_first`) cancels the pick.
    fn request_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.answer(None, window, cx);
    }

    fn alert(&self) -> bool {
        true
    }
}

impl Render for ClashDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let for_all = (self.clashes.len() > 1).then(|| {
            let buttons = choices().into_iter().map(|(choice, label)| {
                outline(SharedString::from(format!("clash-all-{choice:?}")), true, cx)
                    .accessibility_label(label.clone())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        set_all(&mut this.choices, &this.clashes, choice);
                        cx.notify();
                    }))
                    .child(outline_content().child(label))
            });
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(space(2.0))
                .px(space(4.0))
                .pt(space(3.0))
                .child(hint(t!("clash.for_all")))
                .children(buttons)
        });
        let rows: Vec<_> = self
            .clashes
            .iter()
            .enumerate()
            .map(|(i, clash)| self.row(i, clash, cx).into_any_element())
            .collect();
        let list = div().flex().flex_col().gap(space(3.0)).p(space(4.0)).children(rows);
        let body = dialog_body(&self.scroll, |this: &mut Self| &mut this.bar, &self.bar, list, cx);
        let footer = dialog_footer()
            .child(
                outline("clash-cancel", true, cx)
                    .accessibility_label(t!("common.cancel"))
                    .on_click(cx.listener(|this, _, window, cx| this.answer(None, window, cx)))
                    .child(outline_content().child(t!("common.cancel"))),
            )
            .child(
                primary("clash-apply", cx)
                    .track_focus(&self.accept)
                    .min_h(space(8.0))
                    .px(space(3.0))
                    .accessibility_label(t!("common.apply"))
                    .on_click(cx.listener(|this, _, window, cx| {
                        let answer = answer_of(&this.choices, &this.clashes);
                        this.answer(Some(answer), window, cx);
                    }))
                    .child(outline_content().child(t!("common.apply"))),
            );
        dialog_box("clash-dialog", WIDTH, window)
            .child(dialog_header(t!("clash.title")))
            .child(dialog_description(t!("clash.text", count = self.clashes.len())).pb_0())
            .children(for_all)
            .child(body)
            .child(footer)
            .test_support()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clash(path: &str, picked: bool) -> Clash {
        Clash { path: path.into(), existing: "a.wav".into(), picked }
    }

    #[test]
    fn renaming_is_the_default_and_a_choice_for_all_fits_each() {
        let clashes = [clash("/x/a.wav", false), clash("/y/a.wav", true)];
        let mut choices = Choices::new();
        assert_eq!(answer_of(&choices, &clashes).get(&PathBuf::from("/y/a.wav")), Some(&OnClash::Rename));
        set_all(&mut choices, &clashes, OnClash::UseExisting);
        let answer = answer_of(&choices, &clashes);
        assert_eq!(answer.get(&PathBuf::from("/x/a.wav")), Some(&OnClash::UseExisting));
        assert_eq!(answer.get(&PathBuf::from("/y/a.wav")), Some(&OnClash::Rename), "not for one of the pick");
        set_all(&mut choices, &clashes, OnClash::Skip);
        assert!(answer_of(&choices, &clashes).values().all(|choice| *choice == OnClash::Skip));
    }

    #[test]
    fn a_path_splits_into_name_and_folder() {
        assert_eq!(split("/a/b.wav"), ("b.wav".into(), "/a".into()));
        assert_eq!(split("C:\\x\\b.wav"), ("b.wav".into(), "C:\\x".into()));
        assert_eq!(split("b.wav"), ("b.wav".into(), String::new()));
    }
}
