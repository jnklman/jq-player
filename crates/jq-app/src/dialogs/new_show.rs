//! The dialogs that create a show file: a new show ([`NewShowDialog`]) and the open one saved as a new one
//! ([`SaveAsDialog`]). Both ask for the name, the folder and whether the show gets a folder of its own there, and say
//! which file that makes. A new show has a new media folder or an existing one, and the settings of the show menu it
//! starts with, folded away until asked for; a saved one copies the media or links the folder. What was chosen is
//! remembered by the backend once the show was created, and the next dialog starts from it.
//!
//! A dialog stays open if the show cannot be created (the error is a notice), so the choices can be corrected; it closes
//! once another show is open.

use std::path::{Path, PathBuf};

use gpui_kit::base::Button as BaseButton;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, DismissEvent, Entity, EventEmitter, FocusHandle, Focusable, MouseButton,
    Render, ScrollHandle, SharedString, Subscription, TestSupportExt, Window, div, px, radians, rgb,
};
use jq_core::{NewShowOptions, SaveAsOptions};
use jq_show::{SHOW_FILE_EXTENSION, ShowPreset};

use super::edit::{Draft, edit_footer_with};
use crate::assets::Icon;
use crate::i18n::t;
use crate::pick::{self, Pick};
use crate::show_settings::{Change, SettingsFields, SettingsOwner};
use crate::shows;
use crate::store::Store;
use crate::theme::{StyleExt, color, space, text};
use crate::widgets::{
    DialogView, HoverBar, Toggle, close_button, commit_typing, dialog_body, dialog_box, dialog_header, field,
    folder_input, hint, icon, text_input, toggle_group,
};

/// The dialogs' width.
const WIDTH: f32 = 520.0;

/// The show file that `name` in `dir` makes; `None` while one of them is missing.
fn show_file(dir: Option<&Path>, name: &str, create_folder: bool) -> Option<PathBuf> {
    let name = name.trim();
    let dir = dir.filter(|_| !name.is_empty())?;
    let folder = if create_folder { dir.join(name) } else { dir.to_path_buf() };
    Some(folder.join(format!("{name}.{SHOW_FILE_EXTENSION}")))
}

/// The folder a new show is suggested in: the one `remembered` from the last new show, else the one `beside` the open
/// show, each only while it `exists` (a stick may be unplugged), else the user's `documents`.
fn start_dir(
    remembered: Option<PathBuf>,
    beside: Option<PathBuf>,
    documents: Option<PathBuf>,
    exists: impl Fn(&Path) -> bool,
) -> Option<PathBuf> {
    [remembered, beside].into_iter().flatten().find(|dir| exists(dir)).or(documents)
}

/// The open show's file.
fn open_path(store: &Entity<Store>, cx: &App) -> Option<PathBuf> {
    store.read(cx).show.as_ref().map(|show| show.view.path.clone())
}

/// The name field, the folder field, "own folder" or not, and the file they make.
fn place<V: 'static>(
    name: &Entity<InputState>,
    dir: Option<&Path>,
    create_folder: bool,
    choose: fn(&mut V, &mut Window, &mut Context<V>),
    set_create_folder: fn(&mut V, bool),
    window: &mut Window,
    cx: &mut Context<V>,
) -> AnyElement {
    let file = show_file(dir, &name.read(cx).value(), create_folder);
    let file = match file {
        Some(file) => t!("shows.file", path = file.display().to_string()),
        None => t!("shows.file_open"),
    };
    let this = cx.entity().downgrade();
    let places = vec![
        Toggle { value: true, label: t!("shows.own_folder").into() },
        Toggle { value: false, label: t!("shows.chosen_folder").into() },
    ];
    let own = toggle_group(
        "show-place",
        places,
        create_folder,
        move |own, _, cx| {
            let _ = this.update(cx, |this, cx| {
                set_create_folder(this, own);
                cx.notify();
            });
        },
        window,
        cx,
    );
    div()
        .flex()
        .flex_col()
        .gap(space(3.0))
        .child(field(t!("shows.name"), text_input(name, false).aria_label(t!("shows.name"))))
        .child(field(
            t!("shows.folder"),
            folder_input("show-dir", t!("shows.folder"), dir)
                .on_click(cx.listener(move |this, _, window, cx| choose(this, window, cx))),
        ))
        .child(field(t!("shows.place"), div().flex().child(own)))
        .child(hint(file).mt(space(-1.0)))
        .into_any_element()
}

/// Asks for a folder with the system's picker and hands it to `set`.
fn choose_dir<V: 'static>(
    store: &Entity<Store>,
    title: String,
    start: Option<PathBuf>,
    set: fn(&mut V, PathBuf),
    window: &Window,
    cx: &mut Context<V>,
) {
    let chosen = pick::folder(store, Pick { title: Some(title), filter: None, start }, window, cx);
    cx.spawn(async move |this, cx| {
        if let Some(dir) = chosen.await {
            let _ = this.update(cx, |this, cx| {
                set(this, dir);
                cx.notify();
            });
        }
    })
    .detach();
}

/// Closes the dialog once another show than `opened_on` is open (the one it created, as a rule).
fn close_with_show<V: EventEmitter<DismissEvent>>(
    store: &Entity<Store>,
    cx: &mut Context<V>,
) -> Subscription {
    let opened_on = open_path(store, cx);
    cx.observe(store, move |_, store, cx| {
        if open_path(&store, cx) != opened_on {
            cx.emit(DismissEvent);
        }
        cx.notify();
    })
}

pub struct NewShowDialog {
    store: Entity<Store>,
    name: Entity<InputState>,
    options: NewShowOptions,
    fields: SettingsFields,
    /// The show's settings are unfolded.
    more: bool,
    close: FocusHandle,
    scroll: ScrollHandle,
    bar: HoverBar,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<DismissEvent> for NewShowDialog {}

impl SettingsOwner for NewShowDialog {
    fn settings(&self, _: &App) -> Option<ShowPreset> {
        Some(self.options.show)
    }

    fn change(&mut self, change: Change, cx: &mut Context<Self>) {
        change.apply(&mut self.options.show);
        cx.notify();
    }
}

impl NewShowDialog {
    /// Starts from how the last new show was created, in the folder [`start_dir`] finds. Whether a folder is there is
    /// asked in the background: a network drive that is gone answers only after seconds, which must not hold up GO.
    pub fn new(store: Entity<Store>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut options = store.read(cx).new_show_options();
        let beside = open_path(&store, cx).and_then(|path| shows::shows_dir(&path));
        let (remembered, documents) = (options.dir.take(), dirs::document_dir());
        options.dir = start_dir(remembered.clone(), beside.clone(), documents.clone(), |_| true);
        let suggested = options.dir.clone();
        let found = cx
            .background_executor()
            .spawn(async move { start_dir(remembered, beside, documents, Path::is_dir) });
        cx.spawn(async move |this, cx| {
            let found = found.await;
            let _ = this.update(cx, |this, cx| {
                // Not over a folder chosen meanwhile.
                if this.options.dir == suggested {
                    this.options.dir = found;
                    cx.notify();
                }
            });
        })
        .detach();
        let name = cx.new(|cx| InputState::new(window, cx).placeholder(t!("shows.new_name")));
        let subscriptions = vec![
            close_with_show(&store, cx),
            cx.subscribe_in(&name, window, |this, _, event: &InputEvent, window, cx| match event {
                InputEvent::PressEnter { .. } => this.create(window, cx),
                InputEvent::Change => cx.notify(),
                _ => {}
            }),
        ];
        Self {
            fields: SettingsFields::new(window, cx),
            store,
            name,
            options,
            more: false,
            close: cx.focus_handle(),
            scroll: ScrollHandle::new(),
            bar: HoverBar::default(),
            _subscriptions: subscriptions,
        }
    }

    fn draft(&self, cx: &App) -> Draft {
        let options = &self.options;
        let placed =
            show_file(options.dir.as_deref(), &self.name.read(cx).value(), options.create_folder).is_some();
        Draft {
            valid: placed && (options.create_media || options.media_dir.is_some()),
            saving: self.store.read(cx).opening,
            ..Draft::default()
        }
    }

    /// Creates the show. A number still being typed is taken first, which reaches the options only after this event.
    fn create(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        commit_typing(window, cx);
        cx.defer_in(window, |this, window, cx| {
            if this.draft(cx).can_apply() {
                let name = this.name.read(cx).value().trim().to_owned();
                shows::create_show(&this.store, name, this.options.clone(), window, cx);
            }
        });
    }

    fn choose_dir(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let start = self.options.dir.clone();
        let set = |this: &mut Self, dir| this.options.dir = Some(dir);
        choose_dir(&self.store, t!("shows.choose_folder"), start, set, window, cx);
    }

    fn choose_media(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let start = self.options.media_dir.clone().or_else(|| self.options.dir.clone());
        let set = |this: &mut Self, dir| this.options.media_dir = Some(dir);
        choose_dir(&self.store, t!("media.choose_folder"), start, set, window, cx);
    }

    /// A new media folder or an existing one, then with its field.
    fn media(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let create = self.options.create_media;
        let this = cx.entity().downgrade();
        let choices = vec![
            Toggle { value: true, label: t!("shows.media_new").into() },
            Toggle { value: false, label: t!("shows.media_existing").into() },
        ];
        let choice = toggle_group(
            "show-media",
            choices,
            create,
            move |create, _, cx| {
                let _ = this.update(cx, |this, cx| {
                    this.options.create_media = create;
                    cx.notify();
                });
            },
            window,
            cx,
        );
        div()
            .flex()
            .flex_col()
            .gap(space(2.0))
            .child(field(t!("shows.media"), div().flex().child(choice)))
            .when(!create, |this| {
                this.child(
                    folder_input("show-media-dir", t!("shows.media"), self.options.media_dir.as_deref())
                        .on_click(cx.listener(|this, _, window, cx| this.choose_media(window, cx))),
                )
            })
            .child(hint(if create { t!("shows.media_new_hint") } else { t!("shows.media_existing_hint") }))
            .into_any_element()
    }

    /// The row that unfolds the show's settings; folded, it says if they are not the usual ones, as those remembered
    /// from the last new show would otherwise apply unseen.
    fn more(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let open = self.more;
        let changed = !open && self.options.show != ShowPreset::default();
        let label = if changed { t!("shows.more_changed") } else { t!("shows.more") };
        let caret = icon(Icon::CaretRight, px(12.0)).rotate(radians(if open {
            std::f32::consts::FRAC_PI_2
        } else {
            0.0
        }));
        BaseButton::new("show-more")
            .accessibility_label(label.clone())
            .aria_expanded(open)
            .on_click(cx.listener(|this, _, window, cx| {
                // Folded away, a field could no longer send what was typed.
                commit_typing(window, cx);
                this.more = !this.more;
                cx.notify();
            }))
            .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
            .flex()
            .items_center()
            .justify_start()
            .gap(space(1.5))
            .cursor_pointer()
            .text(text::XS)
            .text_color(rgb(color::MUTED_FOREGROUND))
            .child(div().flex().flex_none().child(caret))
            .child(label)
    }
}

impl DialogView for NewShowDialog {
    fn label(&self, _: &App) -> SharedString {
        t!("shows.new_title").into()
    }

    fn initial_focus(&self, cx: &App) -> FocusHandle {
        self.name.focus_handle(cx)
    }

    fn request_close(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(DismissEvent);
    }
}

impl Render for NewShowDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let settings = self.options.show;
        self.fields.show(&settings, false, window, cx);
        let place = place(
            &self.name,
            self.options.dir.as_deref(),
            self.options.create_folder,
            Self::choose_dir,
            |this, own| this.options.create_folder = own,
            window,
            cx,
        );
        let media = self.media(window, cx);
        let content = div()
            .flex()
            .flex_col()
            .gap(space(4.0))
            .p(space(4.0))
            .child(place)
            .child(media)
            .child(self.more(cx))
            .when(self.more, |this| {
                this.child(self.fields.cue_start(&settings, false, None, window, cx))
                    .child(self.fields.numbering(&settings, false, None, window, cx))
                    .child(self.fields.limits(None, window))
                    .child(self.fields.normalization(&settings, false, None, window, cx))
            });
        let body = dialog_body(&self.scroll, |this: &mut Self| &mut this.bar, &self.bar, content, cx);
        let footer = edit_footer_with(
            self.draft(cx),
            t!("shows.create"),
            t!("shows.incomplete"),
            |this: &mut Self, window, cx| this.request_close(window, cx),
            Self::create,
            cx,
        );
        dialog_box("new-show-dialog", px(WIDTH), window)
            .child(
                dialog_header(t!("shows.new_title")).child(
                    close_button(&self.close)
                        .on_click(cx.listener(|this, _, window, cx| this.request_close(window, cx))),
                ),
            )
            .child(body)
            .child(footer)
            .test_support()
    }
}

pub struct SaveAsDialog {
    store: Entity<Store>,
    name: Entity<InputState>,
    dir: Option<PathBuf>,
    options: SaveAsOptions,
    close: FocusHandle,
    scroll: ScrollHandle,
    bar: HoverBar,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<DismissEvent> for SaveAsDialog {}

impl SaveAsDialog {
    /// Suggests a copy beside the open show, made like the last one.
    pub fn new(store: Entity<Store>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let show = store.read(cx).show.as_ref().map(|show| &show.view);
        let suggested = show.map(|view| t!("shows.copy_name", name = view.name.clone())).unwrap_or_default();
        let dir = show.and_then(|view| shows::shows_dir(&view.path));
        let options = show.map(|view| view.settings.save_as).unwrap_or_default();
        let name = cx.new(|cx| InputState::new(window, cx).default_value(suggested));
        name.update(cx, |name, cx| name.select_all(window, cx));
        let subscriptions = vec![
            close_with_show(&store, cx),
            cx.subscribe_in(&name, window, |this, _, event: &InputEvent, window, cx| match event {
                InputEvent::PressEnter { .. } => this.save(window, cx),
                InputEvent::Change => cx.notify(),
                _ => {}
            }),
        ];
        Self {
            store,
            name,
            dir,
            options,
            close: cx.focus_handle(),
            scroll: ScrollHandle::new(),
            bar: HoverBar::default(),
            _subscriptions: subscriptions,
        }
    }

    fn draft(&self, cx: &App) -> Draft {
        let store = self.store.read(cx);
        Draft {
            valid: show_file(self.dir.as_deref(), &self.name.read(cx).value(), self.options.create_folder)
                .is_some(),
            locked: store.show.as_ref().is_some_and(|show| show.view.settings.show_mode),
            saving: store.opening || store.saving_as,
            ..Draft::default()
        }
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dir) = self.dir.clone().filter(|_| self.draft(cx).can_apply()) else {
            return;
        };
        let name = self.name.read(cx).value().trim().to_owned();
        shows::save_show_as(&self.store, dir, name, self.options, window, cx);
    }

    fn choose_dir(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let set = |this: &mut Self, dir| this.dir = Some(dir);
        choose_dir(&self.store, t!("shows.choose_folder"), self.dir.clone(), set, window, cx);
    }

    /// The media copied along or the folder linked.
    fn media(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let copy = self.options.copy_media;
        let this = cx.entity().downgrade();
        let choices = vec![
            Toggle { value: true, label: t!("shows.media_copy").into() },
            Toggle { value: false, label: t!("shows.media_link").into() },
        ];
        let choice = toggle_group(
            "save-media",
            choices,
            copy,
            move |copy, _, cx| {
                let _ = this.update(cx, |this, cx| {
                    this.options.copy_media = copy;
                    cx.notify();
                });
            },
            window,
            cx,
        );
        div()
            .flex()
            .flex_col()
            .gap(space(2.0))
            .child(field(t!("shows.media"), div().flex().child(choice)))
            .child(hint(if copy { t!("shows.media_copy_hint") } else { t!("shows.media_link_hint") }))
            .into_any_element()
    }
}

impl DialogView for SaveAsDialog {
    fn label(&self, _: &App) -> SharedString {
        t!("shows.save_as_title").into()
    }

    fn initial_focus(&self, cx: &App) -> FocusHandle {
        self.name.focus_handle(cx)
    }

    fn request_close(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(DismissEvent);
    }
}

impl Render for SaveAsDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let place = place(
            &self.name,
            self.dir.as_deref(),
            self.options.create_folder,
            Self::choose_dir,
            |this, own| this.options.create_folder = own,
            window,
            cx,
        );
        let media = self.media(window, cx);
        let content = div().flex().flex_col().gap(space(4.0)).p(space(4.0)).child(place).child(media);
        let body = dialog_body(&self.scroll, |this: &mut Self| &mut this.bar, &self.bar, content, cx);
        let saving = self.store.read(cx).saving_as;
        let footer = edit_footer_with(
            self.draft(cx),
            if saving { t!("appmenu.saving") } else { t!("common.save") },
            t!("shows.incomplete"),
            |this: &mut Self, window, cx| this.request_close(window, cx),
            Self::save,
            cx,
        );
        dialog_box("save-as-dialog", px(WIDTH), window)
            .child(
                dialog_header(t!("shows.save_as_title")).child(
                    close_button(&self.close)
                        .on_click(cx.listener(|this, _, window, cx| this.request_close(window, cx))),
                ),
            )
            .child(body)
            .child(footer)
            .test_support()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::Receiver;

    use gpui_kit::TestAppContext;
    use gpui_kit::test::TestWindowExt;
    use jq_backend::backend::Request;
    use jq_backend::channel::Backend;
    use jq_show::Numbering;

    use super::*;
    use crate::model::{ShowModel, View};

    /// A store on the show "Hamlet" with these remembered choices.
    fn store(
        new_show: NewShowOptions,
        save_as: SaveAsOptions,
        cx: &mut TestAppContext,
    ) -> (Entity<Store>, Receiver<Request>) {
        crate::theme::init_test(cx);
        let (tx, requests) = std::sync::mpsc::channel();
        let mut view =
            View { name: "Hamlet".into(), path: "/shows/Hamlet/Hamlet.jqshow".into(), ..View::default() };
        view.settings.new_show = new_show;
        view.settings.save_as = save_as;
        (cx.new(|_| Store::new(Backend::new(tx), Some(ShowModel::new(view)))), requests)
    }

    #[test]
    fn the_show_file_needs_a_folder_and_a_name() {
        let dir = Some(Path::new("/shows"));
        assert_eq!(show_file(dir, " Hamlet ", true), Some(PathBuf::from("/shows/Hamlet/Hamlet.jqshow")));
        assert_eq!(show_file(dir, "Hamlet", false), Some(PathBuf::from("/shows/Hamlet.jqshow")));
        assert_eq!(show_file(dir, "  ", true), None);
        assert_eq!(show_file(None, "Hamlet", true), None);
    }

    /// The dialog starts from the last new show's choices, needs a name, and sends all of it.
    #[gpui_kit::test]
    fn a_new_show_starts_from_the_last_ones_choices(cx: &mut TestAppContext) {
        let last = NewShowOptions {
            dir: Some(std::env::temp_dir()),
            create_folder: false,
            create_media: false,
            media_dir: Some("/sounds".into()),
            show: ShowPreset { numbering: Numbering::Parts, ..ShowPreset::default() },
        };
        let (store, requests) = store(last.clone(), SaveAsOptions::default(), cx);
        // A show thread that has no show to ask about; the new show goes to the test.
        let (sent, created) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for request in requests {
                match request {
                    Request::CloseCheck(reply) => drop(reply.send(None)),
                    // Unanswered, its reply is dropped: the executor waits for one.
                    Request::New { name, options, .. } => drop(sent.send((name, options))),
                    _ => {}
                }
            }
        });
        let window = cx.add_window(|window, cx| NewShowDialog::new(store, window, cx));
        gpui_kit::VisualTestContext::from_window(window.into(), cx)
            .simulate_resize(gpui_kit::size(px(800.0), px(1600.0)));
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("show-media-dir").is_some());
            assert_eq!(window.find("dialog-apply").disabled(), Some(true), "no name yet");
        })
        .unwrap();
        window
            .update(cx, |dialog, window, cx| {
                dialog.name.update(cx, |name, cx| name.set_value("Macbeth", window, cx));
                cx.notify();
            })
            .unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("normalize-new").is_none(), "the show's settings are folded away");
            window.click("show-more", cx);
            window.render_frame(cx);
            window.click("normalize-new", cx);
            window.render_frame(cx);
            window.click("dialog-apply", cx);
        })
        .unwrap();
        cx.run_until_parked();
        let (name, options) = created.try_recv().expect("creates the show");
        let show = ShowPreset { normalize_on_import: true, ..last.show };
        assert_eq!((name.as_str(), *options), ("Macbeth", NewShowOptions { show, ..last }));
    }

    #[test]
    fn a_new_show_is_suggested_in_a_folder_that_is_there() {
        let dir = |path: &str| Some(PathBuf::from(path));
        let start = |remembered, beside, gone: &'static str| {
            start_dir(remembered, beside, dir("/documents"), |path| path != Path::new(gone))
        };
        assert_eq!(start(dir("/stick"), dir("/shows"), ""), dir("/stick"));
        assert_eq!(start(dir("/stick"), dir("/shows"), "/stick"), dir("/shows"));
        assert_eq!(start(None, dir("/shows"), ""), dir("/shows"));
        assert_eq!(start(dir("/stick"), None, "/stick"), dir("/documents"));
        assert_eq!(start(None, None, ""), dir("/documents"));
    }

    /// "Save as" suggests a copy beside the show; show mode locks it.
    #[gpui_kit::test]
    fn save_as_suggests_a_copy_beside_the_show(cx: &mut TestAppContext) {
        let last = SaveAsOptions { create_folder: false, copy_media: false };
        let (store, _requests) = store(NewShowOptions::default(), last, cx);
        let window = cx.add_window({
            let store = store.clone();
            |window, cx| SaveAsDialog::new(store, window, cx)
        });
        window
            .update(cx, |dialog, _, cx| {
                assert_eq!(dialog.options, last);
                let file = show_file(dialog.dir.as_deref(), &dialog.name.read(cx).value(), false);
                let copy = t!("shows.copy_name", name = "Hamlet");
                assert_eq!(file, Some(Path::new("/shows").join(format!("{copy}.jqshow"))));
                assert!(dialog.draft(cx).can_apply());
            })
            .unwrap();
        store.update(cx, |store, cx| {
            store.show.as_mut().unwrap().view.settings.show_mode = true;
            cx.notify();
        });
        window.update(cx, |dialog, _, cx| assert!(!dialog.draft(cx).can_apply())).unwrap();
    }

    /// The dialog goes once another show is open, not on any other change.
    #[gpui_kit::test]
    fn closes_once_another_show_is_open(cx: &mut TestAppContext) {
        let (store, _requests) = store(NewShowOptions::default(), SaveAsOptions::default(), cx);
        let window = cx.add_window({
            let store = store.clone();
            |window, cx| NewShowDialog::new(store, window, cx)
        });
        let closed = std::rc::Rc::new(std::cell::Cell::new(false));
        let dialog = window.root(cx).unwrap();
        let _watch = cx.update(|cx| {
            let closed = closed.clone();
            cx.subscribe(&dialog, move |_, _: &DismissEvent, _| closed.set(true))
        });
        store.update(cx, |_, cx| cx.notify());
        cx.run_until_parked();
        assert!(!closed.get());
        store.update(cx, |store, cx| {
            store.show.as_mut().unwrap().view.path = "/shows/Macbeth/Macbeth.jqshow".into();
            cx.notify();
        });
        cx.run_until_parked();
        assert!(closed.get());
    }
}
