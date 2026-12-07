//! The missing media files, each relinked on its own (`RelinkDialog.svelte`, opened by the footer's "Relink …"): a
//! row per missing file with its stored path, the cues using it and "Choose file …", which picks one audio file
//! (`pickAudio`, so a file from outside the media folder is offered to be copied in) and replaces the path in every
//! cue using it (`relink_file`). The list follows the show: a relinked file leaves it, and with none left the text
//! says so. Choosing works only in edit mode and not while files are searched for, one file at a time ("Linking …"
//! on its button meanwhile).

use gpui_kit::prelude::*;
use gpui_kit::{
    App, Context, DismissEvent, Entity, EventEmitter, FocusHandle, Render, ScrollHandle, SharedString,
    Subscription, TestSupportExt, WeakEntity, Window, div, px, rgb,
};
use jq_backend::session::EditOp;

use crate::assets::Icon;
use crate::i18n::t;
use crate::layout::Mode;
use crate::media::{self, MissingFile, missing_files};
use crate::store::Store;
use crate::theme::{StyleExt, color, font, radius, space, text};
use crate::widgets::{
    DialogView, HoverBar, close_button, dialog_body, dialog_box, dialog_footer, dialog_header, icon, outline,
    outline_content, primary,
};

/// `max-w-150`.
const WIDTH: f32 = 600.0;

pub struct RelinkDialog {
    store: Entity<Store>,
    /// The path whose new file is being chosen or linked (`busyKey`).
    busy: Option<String>,
    close: FocusHandle,
    scroll: ScrollHandle,
    bar: HoverBar,
    _observe: Subscription,
}

impl EventEmitter<DismissEvent> for RelinkDialog {}

impl RelinkDialog {
    pub fn new(store: Entity<Store>, cx: &mut Context<Self>) -> Self {
        let observe = cx.observe(&store, |_, _, cx| cx.notify());
        Self {
            store,
            busy: None,
            close: cx.focus_handle(),
            scroll: ScrollHandle::new(),
            bar: HoverBar::default(),
            _observe: observe,
        }
    }

    /// Whether a file can be chosen now (`canRelink`): in edit mode, not while files are searched for.
    fn can_relink(store: &Store) -> bool {
        store.show.as_ref().is_some_and(|show| show.mode() == Mode::Edit) && !store.state.searching
    }

    fn files(&self, cx: &App) -> Vec<MissingFile> {
        self.store.read(cx).show.as_ref().map(missing_files).unwrap_or_default()
    }

    /// `chooseFile`: picks the new file and relinks every use of `path` to it.
    fn choose(&mut self, path: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy.is_some() || !Self::can_relink(self.store.read(cx)) {
            return;
        }
        self.busy = Some(path.clone());
        cx.notify();
        let picked = media::pick_audio(&self.store, false, window, cx);
        let store = self.store.clone();
        cx.spawn(async move |this, cx| {
            let picked = picked.await;
            let Some(media::Picked { paths, import }) = picked else {
                let _ = this.update(cx, |this, cx| this.done(cx));
                return;
            };
            let Some(new) = paths.into_iter().next() else {
                let _ = this.update(cx, |this, cx| this.done(cx));
                return;
            };
            let op = EditOp::RelinkFile { old_path: path, path: new, import };
            let (shown, refused) = (this.clone(), this.clone());
            store.update(cx, |store, cx| {
                store.edit_or(
                    op,
                    move |_, cx| Self::done_later(shown, cx),
                    move |_, cx| Self::done_later(refused, cx),
                    cx,
                );
            });
        })
        .detach();
    }

    /// Ends [`RelinkDialog::choose`] from inside the store's update, where the dialog can't be reached at once.
    fn done_later(this: WeakEntity<Self>, cx: &mut Context<Store>) {
        cx.spawn(async move |_, cx| {
            let _ = this.update(cx, |this, cx| this.done(cx));
        })
        .detach();
    }

    fn done(&mut self, cx: &mut Context<Self>) {
        self.busy = None;
        cx.notify();
    }

    fn row(
        &self,
        i: usize,
        file: &MissingFile,
        can_relink: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let path = file.path.clone();
        let uses = file.uses.iter().map(|(_, label)| label.as_str()).collect::<Vec<_>>().join(", ");
        let label = if self.busy.as_deref() == Some(file.path.as_str()) {
            t!("relink.linking")
        } else {
            t!("relink.choose")
        };
        let muted =
            |child: String| div().text(text::XS).text_color(rgb(color::MUTED_FOREGROUND)).child(child);
        div()
            .id(("relink-file", i))
            .flex()
            .min_w_0()
            .items_center()
            .gap(space(3.0))
            .rounded(radius::MD)
            .border_1()
            .border_color(rgb(color::LINE))
            .p(space(3.0))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .min_w_0()
                    .flex_grow(1.0)
                    .child(muted(file.path.clone()).font_family(font::MONO))
                    .child(muted(t!("relink.used_in", cues = uses))),
            )
            .child(
                outline(("relink-choose", i), can_relink && self.busy.is_none())
                    .flex_none()
                    .accessibility_label(label.clone())
                    .on_click(cx.listener(move |this, _, window, cx| this.choose(path.clone(), window, cx)))
                    .child(outline_content().child(icon(Icon::Link, px(16.0))).child(label)),
            )
            .test_support()
    }
}

impl DialogView for RelinkDialog {
    fn label(&self, _: &App) -> SharedString {
        t!("relink.title").into()
    }

    fn initial_focus(&self, _: &App) -> FocusHandle {
        self.close.clone()
    }

    fn request_close(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(DismissEvent);
    }
}

impl Render for RelinkDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let files = self.files(cx);
        let can_relink = Self::can_relink(self.store.read(cx));
        let description = if files.is_empty() { t!("relink.all_done") } else { t!("relink.text") };
        let rows: Vec<_> = files
            .iter()
            .enumerate()
            .map(|(i, file)| self.row(i, file, can_relink, cx).into_any_element())
            .collect();
        let content = div().flex().flex_col().gap(space(2.0)).p(space(4.0)).map(|this| {
            if rows.is_empty() {
                this.child(
                    div()
                        .id("relink-none")
                        .p(space(2.0))
                        .text_color(rgb(color::MUTED_FOREGROUND))
                        .child(t!("relink.none"))
                        .test_support(),
                )
            } else {
                this.children(rows)
            }
        });
        let body = dialog_body(&self.scroll, |this: &mut Self| &mut this.bar, &self.bar, content, cx)
            .max_h(window.viewport_size().height * 0.6);
        dialog_box("relink-dialog", px(WIDTH), window)
            .child(
                dialog_header(t!("relink.title")).child(
                    close_button(&self.close)
                        .on_click(cx.listener(|this, _, window, cx| this.request_close(window, cx))),
                ),
            )
            .child(
                div()
                    .id("relink-text")
                    .px(space(4.0))
                    .pt(space(3.0))
                    .text(text::SM)
                    .text_color(rgb(color::MUTED_FOREGROUND))
                    .child(description),
            )
            .child(body)
            .child(
                dialog_footer().child(
                    primary("relink-done")
                        .min_h(space(8.0))
                        .px(space(3.0))
                        .accessibility_label(t!("common.close"))
                        .on_click(cx.listener(|this, _, window, cx| this.request_close(window, cx)))
                        .child(outline_content().child(t!("common.close"))),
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
    use jq_show::{Cue, CueKind, Show, SoundCue};

    use super::*;
    use crate::model::{CueInfo, ShowModel, View};

    fn dialog(
        cx: &mut TestAppContext,
        missing: bool,
        show_mode: bool,
    ) -> (WindowHandle<RelinkDialog>, Entity<Store>, Receiver<Request>) {
        crate::theme::init_test(cx);
        let (tx, rx) = std::sync::mpsc::channel();
        let mut cue = Cue::new(CueKind::Sound(SoundCue::new("gone.wav")));
        cue.number = "3".into();
        let mut view = View { show: Show { cues: vec![cue.clone()], ..Show::default() }, ..View::default() };
        view.cue_info.insert(cue.id, CueInfo { missing, ..CueInfo::default() });
        view.settings.show_mode = show_mode;
        let store = cx.new(|_| Store::new(Backend::new(tx), Some(ShowModel::new(view))));
        let window = cx.add_window({
            let store = store.clone();
            |_, cx| RelinkDialog::new(store, cx)
        });
        (window, store, rx)
    }

    /// A row per missing file with the cues using it; without any, the text says all are relinked.
    #[gpui_kit::test]
    fn lists_the_missing_files(cx: &mut TestAppContext) {
        let (window, _, _) = dialog(cx, true, false);
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find(("relink-file", 0usize)).is_some());
            assert_ne!(window.find(("relink-choose", 0usize)).disabled(), Some(true));
            assert!(window.try_find("relink-none").is_none());
        })
        .unwrap();
        let (window, _, _) = dialog(cx, false, false);
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find(("relink-file", 0usize)).is_none());
            assert!(window.try_find("relink-none").is_some());
        })
        .unwrap();
    }

    /// Show mode: a file can't be chosen.
    #[gpui_kit::test]
    fn show_mode_locks_choosing(cx: &mut TestAppContext) {
        let (window, _, _) = dialog(cx, true, true);
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(window.find(("relink-choose", 0usize)).disabled(), Some(true));
        })
        .unwrap();
    }
}
