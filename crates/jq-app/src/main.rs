//! jQ Player's native frontend (GPUI through gpui-kit), meant to replace the Tauri app (`app/`) once it does all
//! the web UI does; not shipped yet. It runs the show thread (`jq-backend`) in the same process, renders its
//! `show`/`state` events and sends requests; it holds no show state of its own.
//!
//! Usage: `jq-app [show file]`.

// GPUI's derives (`#[derive(IntoElement)]`) name the crate `gpui`; gpui-kit's documented alias.
extern crate gpui_kit as gpui;

mod assets;
mod audio_setup;
mod bridge;
mod commands;
mod control;
mod cue;
mod errors;
mod footer;
mod format;
mod header;
mod i18n;
mod input;
mod keys;
mod layout;
mod media;
mod model;
mod notices;
mod panels;
mod problems;
mod rich_text;
mod running;
mod selection;
mod shows;
mod store;
mod theme;
mod widgets;
mod workspace;

use std::path::PathBuf;

use gpui_kit::prelude::*;
use gpui_kit::{
    App, Bounds, Context, Entity, FocusHandle, KeyDownEvent, Subscription, TitlebarOptions, Window,
    WindowBounds, WindowDecorations, WindowOptions, div, px, rgb, size,
};
use jq_backend::backend::Request;
use jq_core::EscapeMode;

use footer::Footer;
use header::Header;
use keys::{Focused, Key, Situation, global_key};
use model::ShowModel;
use notices::Notices;
use store::{Store, StoreEvent};
use theme::{StyleExt, color, font, text};
use workspace::Workspace;

/// The main window: header, the panels, footer.
struct Root {
    store: Entity<Store>,
    /// The window's own focus, which the global keys go through (see [`keys`]); it comes back whenever the focused
    /// element is gone, so they never stop working.
    focus: FocusHandle,
    header: Entity<Header>,
    workspace: Entity<Workspace>,
    footer: Entity<Footer>,
    notices: Entity<Notices>,
    _focus_lost: Subscription,
}

impl Root {
    /// `failed`: why the show given on the command line could not be opened.
    fn new(
        started: bridge::Started,
        failed: Option<serde_json::Value>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let bridge::Started { backend, mailbox, wake } = started;
        // As the web UI asks on start: the show now, the state with the next event.
        let (reply, view) = std::sync::mpsc::channel();
        let _ = backend.send(Request::View(reply));
        let show = match view.recv() {
            Ok(Ok(json)) => ShowModel::parse(&json.to_string()).ok().flatten(),
            _ => None,
        };
        let store = cx.new(|_| Store::new(backend, show));
        if let Some(error) = failed {
            store.update(cx, |store, cx| store.show_failure(error, cx));
        }
        let receiver = store.downgrade();
        cx.spawn(async move |_, cx| {
            while wake.recv().await.is_ok() {
                let inbox = mailbox.take();
                if receiver.update(cx, |store, cx| store.receive(inbox, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        Self::with_store(store, window, cx)
    }

    fn with_store(store: Entity<Store>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        Store::watch_failures(&store, cx);
        let _focus_lost = cx.on_focus_lost(window, |this, window, cx| window.focus(&this.focus, cx));
        Self {
            header: cx.new(|cx| Header::new(store.clone(), cx)),
            workspace: cx.new(|cx| Workspace::new(store.clone(), window, cx)),
            footer: cx.new(|cx| Footer::new(store.clone(), cx)),
            notices: cx.new(|cx| Notices::new(store.clone(), cx)),
            store,
            focus,
            _focus_lost,
        }
    }

    /// Takes a global key before the focused element (capture phase): marked handled, so a focused button does not
    /// turn its release into a click, and kept from everything below.
    fn on_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let store = self.store.read(cx);
        // Without a show no key acts (`onKeydown`).
        let Some(show) = store.show.as_ref() else {
            return;
        };
        let settings = &show.view.settings;
        let in_menu = window
            .context_stack()
            .iter()
            .any(|context| context.contains("PopupMenu") || context.contains("PopoverContent"));
        // Esc closes an open menu or popover instead of panicking if the settings say so (`escapeCloses`).
        if e.keystroke.key == "escape" && in_menu && settings.escape == EscapeMode::CloseFirst {
            window.dispatch_action(Box::new(gpui_kit::base::actions::Cancel), cx);
            window.prevent_default();
            cx.stop_propagation();
            return;
        }
        let focused = Focused::of(window);
        let now = Situation {
            mode: show.mode(),
            focused,
            keys: &settings.keys,
            selected: store.selection.selected,
            has_selection: !store.selected().is_empty(),
        };
        let Some(key) = global_key(&e.keystroke, &now) else {
            return;
        };
        window.prevent_default();
        cx.stop_propagation();
        // A held key repeats: GO only once per press.
        if e.is_held && !key.repeats() {
            return;
        }
        self.store.update(cx, |store, cx| match key {
            Key::Act(action) | Key::Step(action) => store.act(action),
            Key::Move(to, extend) => store.move_selection(to, extend, cx),
            Key::Delete => commands::remove(store, false, cx),
            Key::FocusGoto => cx.emit(StoreEvent::FocusGoto),
            Key::Copy => commands::copy(store, cx),
            Key::Cut => commands::remove(store, true, cx),
            Key::Paste(linked) => commands::paste(store, linked, cx),
            Key::SelectAll => commands::select_every_cue(store, cx),
            Key::Undo => commands::undo(store, false, cx),
            Key::Redo => commands::undo(store, true, cx),
        });
        // Esc leaves a text field (the "Go to" field's `blur`), so the keys are the window's again.
        if key == Key::Act(jq_core::Action::Panic) && focused == Focused::TextField {
            window.focus(&self.focus, cx);
        }
    }
}

impl Render for Root {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tips = widgets::tip_layer(window, cx);
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(color::BACKGROUND))
            .text_color(rgb(color::FOREGROUND))
            .font_family(font::SANS)
            .text(text::SM)
            .track_focus(&self.focus)
            .capture_key_down(cx.listener(Self::on_key))
            .child(self.header.clone())
            .child(self.workspace.clone())
            .child(self.footer.clone())
            .child(self.notices.clone())
            .child(tips)
    }
}

fn main() {
    let show = std::env::args_os().nth(1).map(PathBuf::from);
    let started = bridge::start();
    // Shown as an error notice once the window is there.
    let failed = show.and_then(|path| bridge::open(&started.backend, path).err());
    gpui_kit::application().with_assets(assets::Assets).run(move |cx: &mut App| {
        gpui_kit::init(cx);
        keys::bind_overlay_keys(cx);
        theme::load_fonts(cx);
        theme::style_components(cx);
        let bounds = Bounds::centered(None, size(px(1440.0), px(900.0)), cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            // As the app's window (tauri.conf.json): no system title bar, the header is one.
            titlebar: Some(TitlebarOptions {
                title: Some("jQ Player".into()),
                appears_transparent: true,
                traffic_light_position: None,
            }),
            window_decorations: Some(WindowDecorations::Client),
            app_owns_titlebar_drag: true,
            window_min_size: Some(size(px(900.0), px(600.0))),
            ..Default::default()
        };
        gpui_kit::open_window(options, cx, |window, cx| cx.new(|cx| Root::new(started, failed, window, cx)))
            .expect("open the window");
        // The window closes itself on Windows (its close button is the system's caption button): then the app ends.
        cx.on_window_closed(|cx, _| cx.quit()).detach();
        cx.activate(true);
    });
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::Receiver;

    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{AnyWindowHandle, ElementId, TestAppContext};
    use jq_backend::channel::Backend;
    use jq_core::Action;

    use super::*;
    use crate::model::View;

    /// The main window as `main` opens it (in gpui-kit's Root, which moves the focus with Tab), on a show in edit
    /// mode (save shown).
    fn open(cx: &mut TestAppContext) -> (AnyWindowHandle, Entity<Store>, Receiver<Request>) {
        theme::init_test(cx);
        let (tx, rx) = std::sync::mpsc::channel();
        let view = View { name: "Show".into(), ..View::default() };
        let store = cx.new(|_| Store::new(Backend::new(tx), Some(ShowModel::new(view))));
        let window = cx
            .update(|cx| {
                let store = store.clone();
                gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                    cx.new(|cx| Root::with_store(store, window, cx))
                })
            })
            .unwrap()
            .0;
        (window, store, rx)
    }

    /// Moves the focus with Tab until `id` has it.
    fn tab_to(cx: &mut TestAppContext, window: AnyWindowHandle, id: impl Into<ElementId>) {
        let id = id.into();
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            for _ in 0..20 {
                if window.find(id.clone()).focused() == Some(true) {
                    return;
                }
                window.press("tab", cx);
            }
            panic!("Tab never reached {id:?}");
        })
        .unwrap();
    }

    fn requests(rx: &Receiver<Request>) -> Vec<String> {
        rx.try_iter()
            .map(|request| match request {
                Request::Action(action) => format!("{action:?}"),
                Request::Save(_) => "Save".to_owned(),
                Request::SetKeepAwake(..) => "SetKeepAwake".to_owned(),
                Request::SetShowMode(..) => "SetShowMode".to_owned(),
                _ => "another request".to_owned(),
            })
            .collect()
    }

    /// Space with a header button focused is one GO, and the button does not click as well (`onKeyup` in
    /// `shortcuts.ts`); Enter still clicks it.
    #[gpui_kit::test]
    fn space_on_a_focused_button_is_one_go(cx: &mut TestAppContext) {
        let (window, _store, rx) = open(cx);
        tab_to(cx, window, "save");
        cx.update_window(window, |_, window, cx| window.press("space", cx)).unwrap();
        assert_eq!(requests(&rx), [format!("{:?}", Action::Go)]);
        cx.run_until_parked();
        cx.update_window(window, |_, window, cx| window.press("enter", cx)).unwrap();
        // Taken (and their reply channels dropped) before the tasks that wait for the replies run.
        assert_eq!(requests(&rx), ["Save"]);
        cx.run_until_parked();
    }

    /// The keys bound in the settings act from anywhere: FADE ALL's (F by default), once per press.
    #[gpui_kit::test]
    fn bound_keys_act(cx: &mut TestAppContext) {
        let (window, _store, rx) = open(cx);
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window.press("f", cx);
            window.press("ctrl-f", cx);
        })
        .unwrap();
        assert_eq!(requests(&rx), [format!("{:?}", Action::FadeAll)]);
        cx.run_until_parked();
    }

    /// The focused button disappears (show mode hides save): Space is still GO, the window takes the focus back.
    #[gpui_kit::test]
    fn go_survives_the_focused_element(cx: &mut TestAppContext) {
        let (window, store, rx) = open(cx);
        tab_to(cx, window, "save");
        store.update(cx, |store, cx| {
            if let Some(show) = store.show.as_mut() {
                show.view.settings.show_mode = true;
            }
            cx.notify();
        });
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("save").is_none());
            window.render_frame(cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(window, |_, window, cx| window.press("space", cx)).unwrap();
        assert_eq!(requests(&rx), [format!("{:?}", Action::Go)]);
        cx.run_until_parked();
    }

    /// The mode toggle and the keep-awake switch are Tab stops; Enter works them, Space stays GO.
    #[gpui_kit::test]
    fn toggles_and_switches_take_enter_but_not_space(cx: &mut TestAppContext) {
        let (window, _store, rx) = open(cx);
        tab_to(cx, window, "keep-awake-switch");
        cx.update_window(window, |_, window, cx| {
            assert_eq!(window.find("keep-awake-switch").checked(), Some(false));
            window.press("space", cx);
            window.press("enter", cx);
        })
        .unwrap();
        assert_eq!(requests(&rx), [format!("{:?}", Action::Go), "SetKeepAwake".to_owned()]);
        cx.run_until_parked();
        // In edit mode the chosen item, Edit, is the group's Tab stop; the arrow moves on to Show.
        tab_to(cx, window, ("toggle", 0usize));
        cx.update_window(window, |_, window, cx| {
            window.press("right", cx);
            assert_eq!(window.within("mode").find(("toggle", 1usize)).focused(), Some(true));
            window.press("space", cx);
            window.press("enter", cx);
        })
        .unwrap();
        assert_eq!(requests(&rx), [format!("{:?}", Action::Go), "SetShowMode".to_owned()]);
        cx.run_until_parked();
    }
}
