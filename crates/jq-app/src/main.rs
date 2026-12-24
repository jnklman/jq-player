//! jQ Player (GPUI through gpui-kit). It runs the show thread (`jq-backend`) in the same process, renders its
//! `show`/`state` events and sends requests; it holds no show state of its own.
//!
//! Usage: `jq-player [show file]`.

// A release build is a window program on Windows: no console window opens with it.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

// GPUI's derives (`#[derive(IntoElement)]`) name the crate `gpui`; gpui-kit's documented alias.
extern crate gpui_kit as gpui;

mod assets;
mod attention;
mod audio_setup;
mod board;
mod bridge;
mod commands;
mod control;
mod cue;
mod curve;
mod dialogs;
mod draft_history;
mod errors;
mod fader;
mod footer;
mod format;
mod header;
mod i18n;
mod input;
mod key_labels;
mod keys;
mod layout;
mod library;
mod live_inputs;
mod main_window;
mod media;
mod meters;
mod midi;
mod model;
mod no_focus;
mod not_answering;
mod notices;
mod options;
mod panel_windows;
mod panels;
mod panes;
mod paths;
mod pick;
mod preset_draft;
mod problems;
mod rich_text;
mod running;
mod selection;
mod show_settings;
mod shows;
mod single_instance;
mod sound_times;
mod stopwatches;
mod store;
mod theme;
mod update;
mod waveform;
mod welcome;
mod widgets;
mod window_base;
mod workspace;

use gpui_kit::prelude::*;
use gpui_kit::{
    App, Context, Entity, KeyDownEvent, Subscription, TitlebarOptions, Window, WindowDecorations,
    WindowOptions, div, px, rgb, size,
};
use jq_backend::backend::Request;
use jq_core::keys::ControlAction;

use footer::Footer;
use header::Header;
use keys::Key;
use model::ShowModel;
use store::{Store, StoreEvent};
use theme::{StyleExt, color, font, text};
use welcome::Welcome;
use window_base::WindowBase;
use workspace::Workspace;

/// The main window: header, the panels, footer.
struct Root {
    store: Entity<Store>,
    /// Focus, keys, dialogs, notices (see [`window_base`]).
    base: WindowBase,
    header: Entity<Header>,
    workspace: Entity<Workspace>,
    /// Shown in place of header, panels and footer while no show is open.
    welcome: Entity<Welcome>,
    footer: Entity<Footer>,
    _subscriptions: Vec<Subscription>,
}

impl Root {
    /// `library`: a cue library file given on the command line, shown to be installed.
    fn new(
        started: bridge::Started,
        library: Option<std::path::PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let bridge::Started {
            backend,
            mailbox,
            wake,
            wake_meters,
            peaks,
            registry,
            writer,
            offer,
            libraries,
            recent,
            config,
            check_updates,
            new_show,
            ..
        } = started;
        main_window::keep(config.map(|dir| dir.join(main_window::FILE)), writer.clone(), cx);
        cx.set_global(waveform::peaks::Peaks::new(peaks));
        // On start: the show now, the state with the next event.
        let (reply, view) = std::sync::mpsc::channel();
        let _ = backend.send(Request::View(reply));
        let show = match view.recv() {
            Ok(Ok(event)) => ShowModel::of(event),
            _ => None,
        };
        let store = cx.new(|_| {
            let mut store = Store::new(backend, show)
                .with_registry(registry)
                .with_writer(writer)
                .with_libraries(libraries)
                .with_recent(recent);
            store.startup_offer = offer;
            store.library_import = library;
            store.new_show = new_show;
            store
        });
        update::check_at_startup(check_updates, store.clone(), cx);
        // The meters go past the store: what shows the show must not be drawn again for them.
        let (meters, peaks) = (meters::shared_meters(cx), mailbox.clone());
        cx.spawn(async move |_, cx| {
            while wake_meters.recv().await.is_ok() {
                let taken = peaks.take_meters();
                meters.update(cx, |meters, cx| meters.receive(taken, cx));
            }
        })
        .detach();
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
        let base = WindowBase::new(&store, true, window, cx);
        Store::watch_failures(&store, cx);
        panel_windows::set_main(window.window_handle(), cx);
        // Closing the window (Alt+F4, the system's caption button, the window manager) asks first where it would
        // interrupt something; the program ends from there.
        let closing = store.clone();
        window.on_window_should_close(cx, move |window, cx| {
            shows::quit(&closing, window, cx);
            false
        });
        let subscriptions = vec![
            // The recovery question while the show has an autosave to decide on (`RecoveryDialog`); the panel
            // windows of the current layout.
            cx.observe_in(&store, window, |this, store, window, cx| {
                dialogs::ask_recovery(&store, &this.base.dialogs, window, cx);
                panel_windows::sync(&store, window.display(cx).map(|display| display.id()), cx);
            }),
            // The keyboard layout may have been switched while another program had the keys.
            cx.observe_window_activation(window, |_, window, cx| {
                if window.is_window_active() {
                    key_labels::load(cx);
                }
            }),
            // Moved, resized, maximized: kept for the next start.
            cx.observe_window_bounds(window, |_, window, cx| main_window::moved(window, cx)),
            cx.subscribe_in(&store, window, |this, store, event: &StoreEvent, window, cx| match *event {
                // Also asked for in a panel window: this window comes to the front for it.
                StoreEvent::OpenDialog(kind) => {
                    dialogs::open(kind, store, &this.base.dialogs, window, cx);
                    window.activate_window();
                }
                // A question asked in the panel window the operator works in is asked there.
                StoreEvent::Ask => {
                    let take = if panel_windows::panel_window_active(cx) {
                        dialogs::Take::Leave
                    } else {
                        dialogs::Take::All
                    };
                    dialogs::ask_waiting(store, &this.base.dialogs, take, window, cx)
                }
                StoreEvent::ShowReplaced => {
                    dialogs::show_replaced(&this.base.dialogs, window, cx);
                    meters::shared_meters(cx).update(cx, |meters, cx| meters.clear(cx));
                }
                _ => {}
            }),
        ];
        dialogs::ask_recovery(&store, &base.dialogs, window, cx);
        if store.read(cx).library_import.is_some() {
            dialogs::open(dialogs::DialogKind::LibraryImport, &store, &base.dialogs, window, cx);
        }
        panel_windows::sync(&store, window.display(cx).map(|display| display.id()), cx);
        Self {
            header: cx.new(|cx| Header::new(store.clone(), cx)),
            workspace: cx.new(|cx| Workspace::new(store.clone(), window, cx)),
            welcome: cx.new(|cx| Welcome::new(store.clone(), window, cx)),
            footer: cx.new(|cx| Footer::new(store.clone(), cx)),
            base,
            store,
            _subscriptions: subscriptions,
        }
    }

    fn on_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(key) = self.base.on_key(&self.store, e, window, cx) {
            self.main_key(key, window, cx);
        }
    }

    /// The keys that belong to the main window (also pressed in a panel window); what the focused field holds is
    /// sent first.
    fn main_key(&mut self, key: Key, window: &mut Window, cx: &mut Context<Self>) {
        match key {
            Key::Save => self.header.update(cx, |header, cx| header.save(window, cx)),
            Key::SaveAs => {
                self.store.update(cx, |store, cx| store.open_dialog(dialogs::DialogKind::SaveAs, cx))
            }
            Key::NewShow => {
                self.store.update(cx, |store, cx| store.open_dialog(dialogs::DialogKind::NewShow, cx))
            }
            Key::OpenShow => shows::open_show(&self.store, window, cx),
            Key::CloseShow => shows::close_show(&self.store, window, cx),
            Key::Ui(ControlAction::FullScreen) => window.toggle_fullscreen(),
            _ => {}
        }
    }
}

impl Root {
    /// What a second start handed over: a library file is shown to be installed, the window comes
    /// to the front, a show file is opened in place of the open show (asking first as opening does).
    fn forwarded(
        &mut self,
        forwarded: single_instance::Forwarded,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(path) = forwarded.library() {
            self.store.update(cx, |store, cx| {
                store.library_import = Some(path);
                cx.notify();
            });
            dialogs::open(dialogs::DialogKind::LibraryImport, &self.store, &self.base.dialogs, window, cx);
        }
        window.activate_window();
        if let Some(path) = forwarded.show() {
            shows::open_show_file(&self.store, path, window, cx);
        }
    }
}

/// Calls `act` with the main window's view, while that window is open.
fn with_main(cx: &mut App, act: impl FnOnce(&mut Root, &mut Window, &mut Context<Root>)) {
    let Some(main) = panel_windows::main_window(cx) else { return };
    let _ = main.update(cx, |root, window, cx| {
        let Ok(root) = root.downcast::<gpui_kit::base::Root>() else { return };
        let Ok(view) = root.read(cx).view().clone().downcast::<Root>() else { return };
        view.update(cx, |view, cx| act(view, window, cx));
    });
}

/// Runs a key that belongs to the main window, pressed in another window: the main window comes to the front for the
/// ones that pick a file.
pub fn run_in_main(key: Key, cx: &mut App) {
    with_main(cx, |view, window, cx| {
        if key != Key::Save {
            window.activate_window();
        }
        view.main_key(key, window, cx);
    });
}

impl Render for Root {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Before anything inside is built: the buttons' focus rings follow it.
        WindowBase::track(window, cx);
        let layers = self.base.layers(&self.store, false, window, cx);
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(color::BACKGROUND))
            .text_color(rgb(color::FOREGROUND))
            .font_family(font::SANS)
            .text(text::SM)
            .track_focus(&self.base.focus)
            .capture_key_down(cx.listener(Self::on_key))
            .capture_key_up(cx.listener(|this, e, _, cx| this.base.on_key_up(&this.store, e, cx)))
            .map(|this| {
                if self.store.read(cx).show.is_some() {
                    this.child(self.header.clone())
                        .child(self.workspace.clone())
                        .child(self.footer.clone())
                        .child(Workspace::overlay(&self.workspace, window, cx))
                } else {
                    this.child(self.welcome.clone())
                }
            })
            .children(layers)
    }
}

/// The program's identity for the system: the Linux desktop entry's name (`jq-player.desktop`, the window's app id) and
/// the Windows AppUserModelID; the Tauri builds' identifier.
pub const APP_ID: &str = "jq-player";

fn main() {
    // A program the updater started again waits until the one it replaces has ended.
    update::wait_for_previous();
    paths::prepare();
    // A program already running takes this start's files and comes to the front; this start ends.
    let forwards = match single_instance::claim(&single_instance::Forwarded::this_start()) {
        single_instance::Claim::First(forwards) => Some(forwards),
        single_instance::Claim::Forwarded => return,
        single_instance::Claim::Unreachable(error) => {
            eprintln!("jQ Player is already running but does not answer: {error}");
            let config = paths::config_dir();
            not_answering::tell(&jq_backend::backend::settings_file(config.as_deref()));
            std::process::exit(1);
        }
        single_instance::Claim::Alone(error) => {
            eprintln!("could not check for another running jQ Player: {error}");
            None
        }
    };
    let cwd = std::env::current_dir().unwrap_or_default();
    let started = bridge::start(jq_backend::startup::show_arg(std::env::args_os().skip(1), &cwd));
    let library = jq_backend::startup::library_arg(std::env::args_os().skip(1), &cwd);
    gpui_kit::application().with_assets(assets::Assets).run(move |cx: &mut App| {
        // Windows: the AppUserModelID the installers give the shortcuts, so the taskbar groups them with the window.
        cx.set_app_identity(APP_ID, "jQ Player");
        gpui_kit::init(cx);
        // Rendered previews of remote devices are only for this run.
        let previews = started.previews.clone();
        cx.on_app_quit(move |_| {
            previews.clear();
            // The show thread ends with the process, without closing its inputs.
            jq_audio::release_programs();
            async {}
        })
        .detach();
        panel_windows::find_overlays(cx);
        keys::bind_overlay_keys(cx);
        key_labels::init(cx);
        jq_core::keys::set_layout(key_labels::label);
        theme::load_fonts(cx);
        theme::style_components(cx);
        let place = started.config.as_ref().map(|dir| dir.join(main_window::FILE));
        // Where it was last time, else in the middle of the main screen.
        let bounds = main_window::initial(place.as_deref(), cx);
        // Shown at once, a maximized window would show at its normal size first and then grow; hidden, it is
        // shown maximized when activated below (see `main_window::opens_hidden`).
        let hidden = main_window::opens_hidden(bounds);
        let options = WindowOptions {
            window_bounds: Some(bounds),
            show: !hidden,
            // No system title bar: the header is one.
            titlebar: Some(TitlebarOptions {
                title: Some("jQ Player".into()),
                appears_transparent: true,
                traffic_light_position: None,
            }),
            window_decorations: Some(WindowDecorations::Client),
            app_owns_titlebar_drag: true,
            window_min_size: Some(size(px(main_window::MIN_SIZE.0), px(main_window::MIN_SIZE.1))),
            app_id: Some(APP_ID.into()),
            ..Default::default()
        };
        // The window opens on a later turn of the loop; without it there is nothing to show, so the app ends.
        let opened = gpui_kit::open_window(options, cx, move |window, cx| {
            if hidden {
                window.activate_window();
            }
            cx.new(|cx| Root::new(started, library, window, cx))
        });
        cx.spawn(async move |cx| {
            if let Err(error) = opened.await {
                eprintln!("could not open the window: {error:#}");
                cx.update(|cx| cx.quit());
                return;
            }
            // Later starts, once the window is there to take them.
            if let Some(forwards) = forwards {
                while let Ok(forwarded) = forwards.recv().await {
                    cx.update(|cx| with_main(cx, |view, window, cx| view.forwarded(forwarded, window, cx)));
                }
            }
        })
        .detach();
        // The main window closes itself on Windows (its close button is the system's caption button): then the app
        // ends. A panel window closing leaves it running.
        cx.on_window_closed(|cx, closed| {
            if panel_windows::main_window(cx).is_none_or(|main| main.window_id() == closed) {
                cx.quit();
            }
        })
        .detach();
        cx.activate(true);
    });
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::Receiver;

    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{AnyWindowHandle, ElementId, TestAppContext};
    use jq_core::EscapeMode;

    use crate::i18n::t;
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
        let opened = cx.update(|cx| {
            let store = store.clone();
            gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                cx.new(|cx| Root::with_store(store, window, cx))
            })
        });
        // It opens on a later turn of the loop.
        cx.run_until_parked();
        use std::future::Future as _;
        let mut opened = std::pin::pin!(opened);
        let std::task::Poll::Ready(opened) =
            opened.as_mut().poll(&mut std::task::Context::from_waker(std::task::Waker::noop()))
        else {
            panic!("the window did not open");
        };
        let window = opened.unwrap().0;
        (window, store, rx)
    }

    /// The main window without a show, offering `offer` as the last show.
    fn open_empty(
        cx: &mut TestAppContext,
        offer: Option<std::path::PathBuf>,
    ) -> (AnyWindowHandle, Entity<Store>, Receiver<Request>) {
        theme::init_test(cx);
        let (tx, rx) = std::sync::mpsc::channel();
        let store = cx.new(|_| {
            let mut store = Store::new(Backend::new(tx), None);
            store.startup_offer = offer;
            store
        });
        let opened = cx.update(|cx| {
            let store = store.clone();
            gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                cx.new(|cx| Root::with_store(store, window, cx))
            })
        });
        cx.run_until_parked();
        use std::future::Future as _;
        let mut opened = std::pin::pin!(opened);
        let std::task::Poll::Ready(opened) =
            opened.as_mut().poll(&mut std::task::Context::from_waker(std::task::Waker::noop()))
        else {
            panic!("the window did not open");
        };
        (opened.unwrap().0, store, rx)
    }

    /// Without a show the start screen stands in for header, panels and footer; "Create new show" opens its
    /// dialog.
    #[gpui_kit::test]
    fn without_a_show_the_start_screen_is_shown(cx: &mut TestAppContext) {
        let (window, _store, rx) = open_empty(cx, None);
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("header").is_none());
            assert!(window.try_find("welcome").is_some());
            assert!(window.try_find("answer").is_none(), "nothing offered, nothing asked");
            // Keys do nothing without a show.
            window.press("space", cx);
            window.click("welcome-create", cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("new-show-dialog").is_some());
        })
        .unwrap();
        assert!(requests(&rx).is_empty());
    }

    /// The last show offered at start is asked about once; "Not now" leaves the start screen as it is. Esc does not
    /// answer it: without a show there is no setting that lets Esc close dialogs.
    #[gpui_kit::test]
    fn the_start_screen_offers_the_last_show_once(cx: &mut TestAppContext) {
        let (window, store, rx) = open_empty(cx, Some("/shows/Hamlet/Hamlet.jqshow".into()));
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(window.find(("answer", 0usize)).focused(), Some(true), "Open is the default answer");
            window.press("escape", cx);
            window.render_frame(cx);
            assert!(window.try_find(("answer", 1usize)).is_some());
            window.click(("answer", 1usize), cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.executor().advance_clock(widgets::MOTION);
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("question").is_none());
            assert!(window.try_find("welcome").is_some());
        })
        .unwrap();
        assert!(store.read_with(cx, |store, _| store.startup_offer.is_none()));
        assert!(requests(&rx).is_empty());
    }

    /// A show thread that answers: `check` to what leaving would interrupt, yes to opening and closing a show. Returns
    /// what it was asked for of the latter.
    fn answering(
        rx: Receiver<Request>,
        check: Option<jq_backend::backend::CloseCheck>,
    ) -> Receiver<Option<std::path::PathBuf>> {
        let (asked, asks) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for request in rx {
                match request {
                    Request::CloseCheck(reply) => drop(reply.send(check)),
                    Request::Open(path, reply) => {
                        let _ = asked.send(Some(path));
                        let _ = reply.send(Ok(1));
                    }
                    Request::CloseShow(reply) => {
                        let _ = asked.send(None);
                        let _ = reply.send(Ok(1));
                    }
                    _ => {}
                }
            }
        });
        asks
    }

    /// The start screen lists the shows opened last: one opens with a click, × takes it off the list, "Clear list"
    /// takes all.
    #[gpui_kit::test]
    fn the_start_screen_lists_the_shows_opened_last(cx: &mut TestAppContext) {
        use jq_backend::recent::RecentShows;
        let (window, store, rx) = open_empty(cx, None);
        let opened = answering(rx, None);
        let recent = std::sync::Arc::new(RecentShows::default());
        for name in ["Macbeth", "Faust", "Hamlet"] {
            recent.note(std::path::Path::new(&format!("/shows/{name}.jqshow")), name);
        }
        let list = recent.clone();
        store.update(cx, |store, cx| {
            let mut other = Store::new(store.backend().clone(), None).with_recent(list);
            std::mem::swap(store, &mut other);
            cx.notify();
        });
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window.click(("welcome-forget", 1usize), cx);
            window.render_frame(cx);
            assert!(window.try_find(("welcome-recent", 2usize)).is_none());
            window.click(("welcome-recent", 1usize), cx);
        })
        .unwrap();
        cx.run_until_parked();
        // Nothing is open, so nothing is asked.
        assert_eq!(opened.try_iter().collect::<Vec<_>>(), [Some("/shows/Macbeth.jqshow".into())]);
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window.click("welcome-clear-recent", cx);
            window.render_frame(cx);
            assert!(window.try_find(("welcome-recent", 0usize)).is_none());
            assert!(window.try_find("welcome-clear-recent").is_none());
        })
        .unwrap();
        assert!(recent.list().is_empty());
    }

    /// "Close show" (Ctrl+W) asks with unsaved changes; confirmed, the show thread closes it and the start screen
    /// shows, with nothing of the show left.
    #[gpui_kit::test]
    fn closing_the_show_goes_to_the_start_screen(cx: &mut TestAppContext) {
        use jq_backend::backend::CloseCheck;
        let (window, store, rx) = open(cx);
        let check =
            CloseCheck { show_mode: false, show_mode_locked: false, dirty: true, running: 0, imports: 0 };
        let closed = answering(rx, Some(check));
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("welcome").is_none());
            window.press("ctrl-w", cx);
        })
        .unwrap();
        cx.run_until_parked();
        assert!(closed.try_recv().is_err(), "asked first");
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            // Without saving.
            window.click(("leave-choice", 0usize), cx);
        })
        .unwrap();
        cx.run_until_parked();
        assert_eq!(closed.try_iter().collect::<Vec<_>>(), [None]);
        store.update(cx, |store, cx| {
            store.set_show(None, cx);
            cx.notify();
        });
        cx.run_until_parked();
        cx.executor().advance_clock(widgets::MOTION);
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("welcome").is_some());
            assert!(window.try_find("leave").is_none());
        })
        .unwrap();
        assert!(store.read_with(cx, |store, _| store.state.playhead.is_none() && !store.opening));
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
                Request::HearMatrix(_) => "HearMatrix".to_owned(),
                _ => "another request".to_owned(),
            })
            .collect()
    }

    /// Space with a header button focused is one GO, and the button does not click as well; Enter still clicks it.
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

    /// The mixer's fader keeps the arrows once Tab brought the focus there, and nothing else: GO plays from it, also on a
    /// key that would move it (a presenter's remote). After a click anywhere the arrows are the cue list's again.
    #[gpui_kit::test]
    fn a_focused_fader_keeps_only_its_keys(cx: &mut TestAppContext) {
        let (window, store, rx) = open(cx);
        // What a press sent: a bus's level, an action. The requests go (with their reply channels) before the tasks that
        // wait for the replies run.
        let sent = |cx: &mut TestAppContext, key: &str| -> Vec<String> {
            cx.update_window(window, |_, window, cx| window.press(key, cx)).unwrap();
            let sent = rx
                .try_iter()
                .map(|request| match request {
                    Request::EditInRun(op, ..)
                        if matches!(*op, jq_backend::session::EditOp::SetBusLevel { .. }) =>
                    {
                        "level".to_owned()
                    }
                    Request::Action(action) => format!("{action:?}"),
                    _ => "another request".to_owned(),
                })
                .collect();
            cx.run_until_parked();
            sent
        };
        store.update(cx, |store, cx| {
            let show = store.show.as_mut().unwrap();
            show.view.show.busses = vec![jq_show::Bus::new("main", "Main")];
            show.view.settings.keys = jq_core::keys::default_keys();
            show.view.settings.keys.push(jq_core::keys::KeyBinding {
                chord: jq_show::Chord::new("PageDown", ""),
                action: ControlAction::Go,
            });
            // Only here: `change_layout` would send it to be stored.
            store.layout.place(panels::PanelId::Mixer, layout::Placement::Main);
            cx.notify();
        });
        cx.run_until_parked();
        cx.simulate_window_resize(window, gpui_kit::size(px(1600.0), px(1000.0)));
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window.render_frame(cx);
            for _ in 0..80 {
                let on_fader = window.context_stack().iter().any(|context| context.contains(widgets::FADER));
                if on_fader {
                    return;
                }
                window.press("tab", cx);
            }
            panic!("Tab never reached the fader");
        })
        .unwrap();
        rx.try_iter().for_each(drop);
        cx.run_until_parked();
        assert_eq!(sent(cx, "up"), ["level"]);
        assert_eq!(sent(cx, "pageup"), ["level"]);
        assert_eq!(sent(cx, "pagedown"), ["Go"], "set to GO");
        assert_eq!(sent(cx, "space"), ["Go"]);
        cx.update_window(window, |_, window, cx| window.click("meter", cx)).unwrap();
        assert!(!sent(cx, "up").contains(&"level".to_owned()));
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

    /// A cue hotkey starts every top-level cue that has it, once per press; its release releases those with a release
    /// trigger, also when Shift was let go first.
    #[gpui_kit::test]
    fn cue_hotkeys_start_and_release(cx: &mut TestAppContext) {
        use gpui_kit::test::TestEventExt;
        use jq_show::{Chord, Cue, CueKind, WaitCue};
        let (window, store, rx) = open(cx);
        let hotkey = |chord: Chord, release| Cue {
            hotkey: Some(chord),
            release_trigger: release,
            ..Cue::new(CueKind::Wait(WaitCue { duration: 1.0 }))
        };
        let cues = [
            hotkey(Chord::new("KeyR", "r").shift(), true),
            hotkey(Chord::new("KeyR", "r").shift(), false),
            hotkey(Chord::new("KeyR", "r"), true),
        ];
        let (a, b) = (cues[0].id, cues[1].id);
        store.update(cx, |store, cx| {
            if let Some(show) = store.show.as_mut() {
                show.view.show.cues = cues.to_vec();
            }
            cx.notify();
        });
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window.key_down("shift-r", false, cx);
            window.key_down("shift-r", true, cx);
        })
        .unwrap();
        let start = |id| format!("{:?}", Action::StartCue(id));
        assert_eq!(requests(&rx), [start(a), start(b)]);
        cx.update_window(window, |_, window, cx| {
            window.key_up("r", cx);
            window.key_up("r", cx);
        })
        .unwrap();
        assert_eq!(requests(&rx), [format!("{:?}", Action::ReleaseCue(a))], "released once");
        cx.run_until_parked();
    }

    /// Dispatches a key press (`down`) or release as a platform backend does, with its physical key
    /// (`gpui_kit::PhysicalKeyScope`): `key` is GPUI's keystroke, `modifiers` every modifier held.
    fn physical_key(
        window: &mut Window,
        key: &'static str,
        code: &'static str,
        modifiers: gpui_kit::Modifiers,
        down: bool,
        cx: &mut App,
    ) {
        use gpui_kit::{InputEvent, KeyUpEvent, Keystroke, PhysicalKeyScope};
        let keystroke = Keystroke::parse(key).unwrap();
        let input = if down {
            KeyDownEvent { keystroke, is_held: false, prefer_character_input: false }.to_platform_input()
        } else {
            KeyUpEvent { keystroke }.to_platform_input()
        };
        window.render_frame(cx);
        let _physical = PhysicalKeyScope::new(&input, Some(code), modifiers);
        window.dispatch_event(input, cx);
        window.render_frame(cx);
    }

    /// Hotkeys go by the physical key: Num 1 is not 1, and Shift+1 (which GPUI names "!" without Shift) is the chord
    /// "Shift+1"; its release is told by the key, also when Shift was let go first.
    #[gpui_kit::test]
    fn cue_hotkeys_by_the_physical_key(cx: &mut TestAppContext) {
        use gpui_kit::Modifiers;
        use jq_show::{Chord, Cue, CueKind, WaitCue};
        let (window, store, rx) = open(cx);
        let hotkey = |chord: Chord| Cue {
            hotkey: Some(chord),
            release_trigger: true,
            ..Cue::new(CueKind::Wait(WaitCue { duration: 1.0 }))
        };
        let cues = [hotkey(Chord::new("Numpad1", "1")), hotkey(Chord::new("Digit1", "!").shift())];
        let (numpad, shifted) = (cues[0].id, cues[1].id);
        store.update(cx, |store, cx| {
            if let Some(show) = store.show.as_mut() {
                show.view.show.cues = cues.to_vec();
            }
            cx.notify();
        });
        let start = |id| format!("{:?}", Action::StartCue(id));
        let release = |id| format!("{:?}", Action::ReleaseCue(id));
        cx.update_window(window, |_, window, cx| {
            physical_key(window, "1", "Numpad1", Modifiers::none(), true, cx);
            physical_key(window, "1", "Numpad1", Modifiers::none(), false, cx);
        })
        .unwrap();
        assert_eq!(requests(&rx), [start(numpad), release(numpad)]);
        cx.update_window(window, |_, window, cx| {
            physical_key(window, "1", "Digit1", Modifiers::none(), true, cx);
        })
        .unwrap();
        assert!(requests(&rx).is_empty(), "the top row's 1 is not Num 1");
        cx.update_window(window, |_, window, cx| {
            physical_key(window, "!", "Digit1", Modifiers::shift(), true, cx);
            physical_key(window, "1", "Digit1", Modifiers::none(), false, cx);
        })
        .unwrap();
        assert_eq!(requests(&rx), [start(shifted), release(shifted)]);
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

    /// A show with an autosave to decide on asks about it (`RecoveryDialog`); Esc does not answer it, and it closes
    /// once the show no longer has the recovery.
    #[gpui_kit::test]
    fn a_pending_recovery_is_asked_until_decided(cx: &mut TestAppContext) {
        let (window, store, _rx) = open(cx);
        set_escape(cx, &store, EscapeMode::CloseFirst);
        let recovery = |cx: &mut TestAppContext, at: Option<u64>| {
            store.update(cx, |store, cx| {
                if let Some(show) = store.show.as_mut() {
                    show.view.recovery = at;
                }
                cx.notify();
            });
            cx.run_until_parked();
            cx.executor().advance_clock(widgets::MOTION);
            cx.update_window(window, |_, window, cx| {
                window.render_frame(cx);
                window.try_find("recovery-dialog").is_some()
            })
            .unwrap()
        };
        assert!(recovery(cx, Some(1_700_000_000_000)), "asked");
        cx.update_window(window, |_, window, cx| {
            assert_eq!(window.find("recovery-discard").focused(), Some(true));
            window.press("escape", cx);
        })
        .unwrap();
        assert!(recovery(cx, Some(1_700_000_000_000)), "Esc does not answer it");
        assert!(!recovery(cx, None), "closed once decided");
    }

    /// Opens the stopwatches dialog as the show menu does and draws it.
    fn open_dialog(cx: &mut TestAppContext, window: AnyWindowHandle, store: &Entity<Store>) {
        store.update(cx, |store, cx| store.open_dialog(dialogs::DialogKind::Stopwatches, cx));
        cx.run_until_parked();
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("stopwatches-dialog").is_some(), "the dialog is open");
            window.render_frame(cx);
        })
        .unwrap();
    }

    /// Whether the dialog is there once a closing one has faded out.
    fn dialog_open(cx: &mut TestAppContext, window: AnyWindowHandle) -> bool {
        cx.executor().advance_clock(widgets::MOTION);
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window.try_find("stopwatches-dialog").is_some()
        })
        .unwrap()
    }

    fn set_escape(cx: &mut TestAppContext, store: &Entity<Store>, escape: EscapeMode) {
        store.update(cx, |store, cx| {
            if let Some(show) = store.show.as_mut() {
                show.view.settings.escape = escape;
            }
            cx.notify();
        });
    }

    /// The settings' matrix has the keys that move in it and set levels, before the window's own, once Tab brought the
    /// focus there; a click does not. After a click Space stays GO.
    #[gpui_kit::test]
    fn the_matrix_has_its_keys_after_tab(cx: &mut TestAppContext) {
        use dialogs::settings::SettingsTab;
        let (window, store, rx) = open(cx);
        store.update(cx, |store, cx| {
            if let Some(show) = store.show.as_mut() {
                show.view.show.busses = vec![jq_show::Bus::new(jq_show::Bus::MAIN, "Main")];
                show.view.settings.channels = Some(4);
            }
            store.open_dialog(dialogs::DialogKind::Settings(Some(SettingsTab::Routing)), cx);
        });
        cx.run_until_parked();
        requests(&rx);
        let id = |id: &'static str| gpui_kit::ElementId::Name(id.into());
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window.click(id("matrix-0-3"), cx);
            let press = |keys: &[&str], window: &mut Window, cx: &mut App| {
                for key in keys {
                    window.render_frame(cx);
                    window.press(key, cx);
                }
                window.render_frame(cx);
            };
            let off = |name, window: &mut Window| {
                window.find(id(name)).label().is_some_and(|label| label.ends_with(&t!("common.off")))
            };
            press(&["left", "left", "delete", "space"], window, cx);
            assert!(!off("matrix-0-1", window) && !off("matrix-0-3", window), "only clicked");
            let context = dialogs::settings::matrix::CONTEXT;
            let there = (0..80).any(|_| {
                press(&["tab"], window, cx);
                window.context_stack().iter().any(|on| on.contains(context))
            });
            assert!(there, "Tab never reached the matrix");
            // From the crosspoint clicked last.
            press(&["left", "left", "delete"], window, cx);
            assert!(off("matrix-0-1", window), "moved there and switched off");
            assert!(!off("matrix-0-3", window));
        })
        .unwrap();
        assert_eq!(requests(&rx), [format!("{:?}", Action::Go), "HearMatrix".to_owned()]);
        cx.run_until_parked();
    }

    /// GO, the transport keys and panic reach the show while a dialog is open (`KeyboardScope`); the focus starts on
    /// its × and Esc (panic by default) leaves it open.
    #[gpui_kit::test]
    fn go_and_panic_work_with_a_dialog_open(cx: &mut TestAppContext) {
        let (window, store, rx) = open(cx);
        open_dialog(cx, window, &store);
        cx.update_window(window, |_, window, cx| {
            assert_eq!(window.find("dialog-close").focused(), Some(true), "the focus moved in");
            let host = window.find("dialog-0");
            assert_eq!(host.role(), Some(gpui_kit::Role::Dialog));
            assert_eq!(host.label(), Some(t!("stopwatches.title").as_str()));
            // A press on the dialog: the focus there counts as placed by the pointer, Space is GO.
            window.click("stopwatches-dialog", cx);
            window.press("space", cx);
            window.press("f", cx);
            window.press("escape", cx);
            // The cue list behind it keeps still.
            window.press("down", cx);
        })
        .unwrap();
        let (go, fade, panic) =
            (format!("{:?}", Action::Go), format!("{:?}", Action::FadeAll), format!("{:?}", Action::Panic));
        assert_eq!(requests(&rx), [go, fade, panic]);
        assert!(dialog_open(cx, window), "Esc panics, the dialog stays");
        cx.run_until_parked();
    }

    /// In show mode Space is GO even on a dialog's button reached with Tab; Tab stays inside the dialog.
    #[gpui_kit::test]
    fn tab_stays_in_the_dialog_and_show_mode_keeps_go(cx: &mut TestAppContext) {
        let (window, store, rx) = open(cx);
        store.update(cx, |store, cx| {
            if let Some(show) = store.show.as_mut() {
                show.view.settings.show_mode = true;
            }
            cx.notify();
        });
        open_dialog(cx, window, &store);
        cx.update_window(window, |_, window, cx| {
            let mut reached = Vec::new();
            for _ in 0..12 {
                window.press("tab", cx);
                window.render_frame(cx);
                for id in ["dialog-close", "dialog-cancel", "keep-awake-switch"] {
                    if window.try_find(id).and_then(|found| found.focused()) == Some(true) {
                        reached.push(id);
                    }
                }
            }
            assert!(reached.contains(&"dialog-cancel"), "{reached:?}");
            assert!(!reached.contains(&"keep-awake-switch"), "Tab left the dialog: {reached:?}");
            window.press("space", cx);
        })
        .unwrap();
        assert_eq!(requests(&rx), [format!("{:?}", Action::Go)]);
        assert!(dialog_open(cx, window));
        cx.run_until_parked();
    }

    /// In edit mode a dialog's button reached with Tab keeps Space (it clicks: × closes the unchanged dialog).
    #[gpui_kit::test]
    fn a_tabbed_button_keeps_space_in_edit_mode(cx: &mut TestAppContext) {
        let (window, store, rx) = open(cx);
        open_dialog(cx, window, &store);
        cx.update_window(window, |_, window, cx| {
            window.press("tab", cx);
            window.press("shift-tab", cx);
            assert_eq!(window.find("dialog-close").focused(), Some(true));
            window.press("space", cx);
        })
        .unwrap();
        assert!(requests(&rx).is_empty(), "no GO");
        cx.run_until_parked();
        assert!(!dialog_open(cx, window));
    }

    /// With "close first" Esc closes the dialog instead of panicking; with changes it asks first, and Esc keeps
    /// editing; "Discard" closes it.
    #[gpui_kit::test]
    fn esc_closes_with_close_first_and_asks_about_changes(cx: &mut TestAppContext) {
        let (window, store, rx) = open(cx);
        set_escape(cx, &store, EscapeMode::CloseFirst);
        open_dialog(cx, window, &store);
        cx.update_window(window, |_, window, cx| window.press("escape", cx)).unwrap();
        cx.run_until_parked();
        assert!(!dialog_open(cx, window));
        open_dialog(cx, window, &store);
        cx.update_window(window, |_, window, cx| {
            window.click("watch-add", cx);
            window.render_frame(cx);
            window.press("escape", cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("question").is_some(), "asks about the changes");
            window.press("escape", cx);
        })
        .unwrap();
        cx.run_until_parked();
        // The question fades out; until then it takes the clicks.
        cx.executor().advance_clock(widgets::MOTION);
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("question").is_none());
            assert!(window.try_find(("watch-row", 0usize)).is_some(), "the draft is kept");
            window.click("dialog-close", cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window.click(("answer", 1usize), cx);
        })
        .unwrap();
        cx.run_until_parked();
        assert!(!dialog_open(cx, window));
        assert!(requests(&rx).is_empty(), "nothing panicked or applied");
        // The keys are the window's again.
        cx.update_window(window, |_, window, cx| window.press("space", cx)).unwrap();
        assert_eq!(requests(&rx), [format!("{:?}", Action::Go)]);
        cx.run_until_parked();
    }

    /// Quitting with unsaved changes asks (the show thread says what would be lost), once however often it is asked
    /// for, with Cancel focused; Cancel keeps the program. A save that fails keeps the question and the show open.
    #[gpui_kit::test]
    fn quitting_with_changes_asks_first(cx: &mut TestAppContext) {
        use jq_backend::backend::CloseCheck;
        use jq_backend::error::{AppError, Error};

        let (window, store, rx) = open(cx);
        let dirty =
            CloseCheck { show_mode: false, show_mode_locked: false, dirty: true, running: 0, imports: 0 };
        let quit_and_answer = |cx: &mut TestAppContext| {
            cx.update_window(window, |_, window, cx| shows::quit(&store, window, cx)).unwrap();
            let checks: Vec<_> = rx
                .try_iter()
                .filter_map(|request| match request {
                    Request::CloseCheck(reply) => Some(reply),
                    _ => None,
                })
                .collect();
            for reply in &checks {
                reply.send(Some(dirty)).unwrap();
            }
            cx.run_until_parked();
            checks.len()
        };
        assert_eq!(quit_and_answer(cx), 1);
        assert_eq!(quit_and_answer(cx), 0, "one question at a time");
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(window.find("leave-cancel").focused(), Some(true));
            assert!(window.try_find(("leave-choice", 1usize)).is_some(), "save and quit");
            window.click("leave-cancel", cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.executor().advance_clock(widgets::MOTION);
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("leave").is_none());
        })
        .unwrap();
        assert!(!store.read_with(cx, |store, _| store.quitting));

        assert_eq!(quit_and_answer(cx), 1);
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window.click(("leave-choice", 1usize), cx);
        })
        .unwrap();
        let saves: Vec<_> = rx
            .try_iter()
            .filter_map(|request| match request {
                Request::Save(reply) => Some(reply),
                _ => None,
            })
            .collect();
        assert_eq!(saves.len(), 1);
        saves[0].send(Err(Error::from(AppError::NoReply))).unwrap();
        cx.run_until_parked();
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("leave-cancel").is_some(), "the show stays open");
        })
        .unwrap();
        assert_eq!(store.read_with(cx, |store, _| store.notices.shown().len()), 1);
    }

    /// A region's question and a choice per clashing file reach the window's dialogs, and their answers the asker.
    #[gpui_kit::test]
    fn questions_asked_through_the_store_are_answered(cx: &mut TestAppContext) {
        use std::cell::RefCell;
        use std::rc::Rc;

        use dialogs::clash::{Choices, Clash};
        use dialogs::question::{Answer, Ask};
        use jq_backend::session::OnClash;

        let (window, store, _rx) = open(cx);
        let answered: Rc<RefCell<Option<Option<usize>>>> = Rc::default();
        let question = Ask {
            title: "Copy?".into(),
            text: "Text".into(),
            answers: vec![Answer::new("No".into()), Answer::focused("Yes".into())],
            escape: Some(0),
        };
        let answer = store.update(cx, |store, cx| store.ask(question, cx));
        let into = answered.clone();
        cx.spawn(async move |_| *into.borrow_mut() = Some(answer.await)).detach();
        cx.run_until_parked();
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window.click(("answer", 1usize), cx);
        })
        .unwrap();
        cx.run_until_parked();
        assert_eq!(*answered.borrow(), Some(Some(1)));

        let chosen: Rc<RefCell<Option<Option<Choices>>>> = Rc::default();
        let clashes = ["/a/x.wav", "/b/x.wav"]
            .map(|path| Clash { path: path.into(), existing: "x.wav".into(), picked: false })
            .to_vec();
        let answer = store.update(cx, |store, cx| store.ask_clashes(clashes, cx));
        let into = chosen.clone();
        cx.spawn(async move |_| *into.borrow_mut() = Some(answer.await)).detach();
        cx.run_until_parked();
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find(("clash", 1usize)).is_some());
            window.click("clash-all-Skip", cx);
            window.render_frame(cx);
            window.click("clash-apply", cx);
        })
        .unwrap();
        cx.run_until_parked();
        let chosen = chosen.borrow().clone().flatten().expect("an answer");
        assert!(chosen.values().all(|choice| *choice == OnClash::Skip) && chosen.len() == 2);
    }

    /// The panel windows open (another window than the main one).
    fn panel_windows(cx: &mut TestAppContext, main: AnyWindowHandle) -> Vec<AnyWindowHandle> {
        cx.update(|cx| cx.windows()).into_iter().filter(|window| *window != main).collect()
    }

    /// Lets the windows follow a layout stored meanwhile: the requests (storing it) are taken first, so the tasks
    /// waiting for their replies end.
    fn settle(cx: &mut TestAppContext, rx: &Receiver<Request>) -> Vec<String> {
        let sent = requests(rx);
        cx.run_until_parked();
        sent
    }

    fn place(
        cx: &mut TestAppContext,
        store: &Entity<Store>,
        id: crate::panels::PanelId,
        to: crate::layout::Placement,
    ) {
        store.update(cx, |store, cx| store.change_layout(|layout| layout.place(id, to), cx));
    }

    /// A panel put into a window of its own opens one, with the window menu in its title row; the keys work there as
    /// in the main window; "Back to the main window" closes it and puts the panel back, closing the window hides
    /// the panel.
    #[gpui_kit::test]
    fn a_panel_goes_into_a_window_of_its_own_and_back(cx: &mut TestAppContext) {
        use crate::layout::Placement;
        use crate::panels::PanelId;

        let (main, store, rx) = open(cx);
        place(cx, &store, PanelId::Active, Placement::Window);
        settle(cx, &rx);
        let opened = panel_windows(cx, main);
        assert_eq!(opened.len(), 1, "one panel window");
        let panel = opened[0];
        cx.update_window(panel, |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("window-menu").is_some(), "the window menu in the title row");
            window.press("space", cx);
            window.click("window-menu", cx);
            window.render_frame(cx);
            window.click("window-back", cx);
        })
        .unwrap();
        assert_eq!(settle(cx, &rx)[0], format!("{:?}", Action::Go));
        assert!(panel_windows(cx, main).is_empty(), "the window closed");
        assert_eq!(store.read_with(cx, |store, _| store.layout.placement(PanelId::Active)), Placement::Main);

        place(cx, &store, PanelId::Active, Placement::Window);
        settle(cx, &rx);
        let panel = panel_windows(cx, main)[0];
        cx.update_window(panel, |_, window, cx| {
            window.render_frame(cx);
            window.click("window-Close", cx);
        })
        .unwrap();
        settle(cx, &rx);
        assert!(panel_windows(cx, main).is_empty());
        assert_eq!(
            store.read_with(cx, |store, _| store.layout.placement(PanelId::Active)),
            Placement::Hidden
        );
    }

    /// Without a show no panel window stays open.
    #[gpui_kit::test]
    fn panel_windows_close_with_the_show(cx: &mut TestAppContext) {
        use crate::layout::Placement;
        use crate::panels::PanelId;

        let (main, store, rx) = open(cx);
        place(cx, &store, PanelId::Stopwatches, Placement::Window);
        settle(cx, &rx);
        assert_eq!(panel_windows(cx, main).len(), 1);
        store.update(cx, |store, cx| {
            store.set_show(None, cx);
            cx.notify();
        });
        settle(cx, &rx);
        assert!(panel_windows(cx, main).is_empty(), "closed with the show");
    }

    /// A question asked while a panel window has the keyboard is asked there; the main window asks the others.
    #[gpui_kit::test]
    fn a_question_is_asked_in_the_active_panel_window(cx: &mut TestAppContext) {
        use crate::dialogs::question::{Answer, Ask};
        use crate::layout::Placement;
        use crate::panels::PanelId;

        let (main, store, rx) = open(cx);
        place(cx, &store, PanelId::Cues, Placement::Window);
        settle(cx, &rx);
        let panel = panel_windows(cx, main)[0];
        cx.update_window(panel, |_, window, _| window.activate_window()).unwrap();
        cx.run_until_parked();
        let question = Ask {
            title: "Delete?".into(),
            text: "Text".into(),
            answers: vec![Answer::focused("OK".into())],
            escape: None,
        };
        let _answer = store.update(cx, |store, cx| store.ask(question, cx));
        cx.run_until_parked();
        let asked_in = |cx: &mut TestAppContext, window: AnyWindowHandle| {
            cx.update_window(window, |_, window, cx| {
                window.render_frame(cx);
                window.try_find("question").is_some()
            })
            .unwrap()
        };
        assert!(asked_in(cx, panel), "asked in the panel window");
        assert!(!asked_in(cx, main));
    }

    /// An overlay's window lets through what lies behind it: gpui-component's root background is taken away (and put
    /// back for a normal window).
    #[gpui_kit::test]
    fn an_overlay_has_no_root_background(cx: &mut TestAppContext) {
        use crate::layout::Placement;
        use crate::panels::PanelId;

        if !panel_windows::overlays() {
            return;
        }
        let (main, store, rx) = open(cx);
        let background = |cx: &mut TestAppContext, window: AnyWindowHandle| {
            cx.update_window(window, |_, window, cx| {
                gpui_kit::base::Root::update(window, cx, |root, _, _| root.style().background.clone())
            })
            .unwrap()
        };
        place(cx, &store, PanelId::Active, Placement::Overlay);
        settle(cx, &rx);
        let panel = panel_windows(cx, main)[0];
        assert_eq!(background(cx, panel), Some(gpui_kit::transparent_black().into()));
        place(cx, &store, PanelId::Active, Placement::Window);
        settle(cx, &rx);
        assert_eq!(background(cx, panel), Some(rgb(color::BACKGROUND).into()));
    }

    /// While no window of the program has the keyboard focus, every window gets the red edge and the main window the
    /// warning, once the loss has settled; not when the setting is off, and not once a window has it again.
    #[gpui_kit::test]
    fn without_keyboard_focus_the_windows_warn(cx: &mut TestAppContext) {
        use crate::layout::Placement;
        use crate::panels::PanelId;

        let (main, store, rx) = open(cx);
        place(cx, &store, PanelId::Stopwatches, Placement::Window);
        settle(cx, &rx);
        let panel = panel_windows(cx, main)[0];
        cx.update_window(main, |_, window, _| window.activate_window()).unwrap();
        cx.run_until_parked();
        cx.executor().advance_clock(no_focus::SETTLE);
        let shown = |cx: &mut TestAppContext, window: AnyWindowHandle| {
            cx.update_window(window, |_, window, cx| {
                window.render_frame(cx);
                (window.try_find("no-focus").is_some(), window.try_find("no-focus-warning").is_some())
            })
            .unwrap()
        };
        assert_eq!(shown(cx, main), (false, false));
        assert_eq!(shown(cx, panel), (false, false));
        // Another program takes the focus.
        gpui_kit::VisualTestContext::from_window(main, cx).deactivate_window();
        assert_eq!(shown(cx, main), (false, false), "not before the loss has settled");
        cx.executor().advance_clock(no_focus::SETTLE);
        cx.run_until_parked();
        assert_eq!(shown(cx, main), (true, true));
        assert_eq!(shown(cx, panel), (true, false), "the edge only");
        // The setting is off.
        store.update(cx, |store, cx| {
            store.show.as_mut().unwrap().view.settings.focus_warning = false;
            cx.notify();
        });
        assert_eq!(shown(cx, main), (false, false));
        store.update(cx, |store, cx| {
            store.show.as_mut().unwrap().view.settings.focus_warning = true;
            cx.notify();
        });
        // The panel window gets the focus: at once there, settled in the main window.
        cx.update_window(panel, |_, window, _| window.activate_window()).unwrap();
        cx.run_until_parked();
        assert_eq!(shown(cx, panel), (false, false));
        cx.executor().advance_clock(no_focus::SETTLE);
        cx.run_until_parked();
        assert_eq!(shown(cx, main), (false, false));
    }

    /// The main window's taskbar button blinks while the program is without the focus and needs the operator: briefly for
    /// the focus warning, steadily for a question, or an error or request reported meanwhile; not for a dialog left open.
    #[gpui_kit::test]
    fn the_taskbar_button_blinks_while_the_operator_is_needed(cx: &mut TestAppContext) {
        use attention::Blink::{Briefly, Off, Steadily};

        let (main, store, _rx) = open(cx);
        let warn = |cx: &mut TestAppContext, on: bool| {
            store.update(cx, |store, cx| {
                store.show.as_mut().unwrap().view.settings.focus_warning = on;
                cx.notify();
            });
            cx.run_until_parked();
        };
        let blinks = |cx: &mut TestAppContext| {
            cx.run_until_parked();
            let mut blink = Off;
            cx.update(|cx| with_main(cx, |root, _, cx| blink = root.base.attention.read(cx).blink()));
            blink
        };
        let leave = |cx: &mut TestAppContext| {
            gpui_kit::VisualTestContext::from_window(main, cx).deactivate_window();
            cx.run_until_parked();
            cx.executor().advance_clock(no_focus::SETTLE);
        };
        let back = |cx: &mut TestAppContext| {
            cx.update_window(main, |_, window, _| window.activate_window()).unwrap();
        };
        back(cx);
        assert_eq!(blinks(cx), Off);
        // The focus warning, which the setting turns off.
        leave(cx);
        assert_eq!(blinks(cx), Briefly);
        warn(cx, false);
        assert_eq!(blinks(cx), Off);
        warn(cx, true);
        assert_eq!(blinks(cx), Briefly);
        back(cx);
        assert_eq!(blinks(cx), Off, "at once, before the gain has settled");
        warn(cx, false);
        // An error seen before does not blink, a new one does until the program has the focus.
        store.update(cx, |store, cx| store.notify(jq_core::Notice::TooManyVoices, cx));
        leave(cx);
        assert_eq!(blinks(cx), Off);
        store.update(cx, |store, cx| {
            store.notify(jq_core::Notice::RemoteJoinRequest { name: "Phone".into() }, cx)
        });
        assert_eq!(blinks(cx), Steadily);
        back(cx);
        assert_eq!(blinks(cx), Off);
        leave(cx);
        assert_eq!(blinks(cx), Off, "seen meanwhile");
        // A dialog to edit something waits for nobody, a question does, until it is gone.
        store.update(cx, |store, cx| store.open_dialog(dialogs::DialogKind::Stopwatches, cx));
        cx.run_until_parked();
        leave(cx);
        assert_eq!(blinks(cx), Off);
        let check = jq_backend::backend::CloseCheck {
            show_mode: false,
            show_mode_locked: false,
            dirty: true,
            running: 0,
            imports: 0,
        };
        let proceed: shows::Proceed = std::rc::Rc::new(|_, _| gpui_kit::Task::ready(Ok(())));
        let leaving = shows::Leaving { kind: shows::LeaveKind::Quit, check, proceed };
        store.update(cx, |store, cx| store.leave(leaving, cx));
        assert_eq!(blinks(cx), Steadily);
        warn(cx, true);
        assert_eq!(blinks(cx), Steadily, "the question counts, not the warning");
        warn(cx, false);
        cx.update(|cx| {
            with_main(cx, |root, window, cx| {
                root.base
                    .dialogs
                    .update(cx, |host, cx| host.close_all::<dialogs::leave::LeaveDialog>(window, cx));
            })
        });
        assert_eq!(blinks(cx), Off);
    }
}
