//! The main window's view: header, panels and footer (without a show the start screen), and what only this window does,
//! asked for anywhere in the program: its keys ([`run_in_main`]), dialogs, files a second start hands over.

use gpui_kit::prelude::*;
use gpui_kit::{App, Context, Entity, KeyDownEvent, Subscription, Window, div, rgb};
use jq_backend::backend::Request;
use jq_core::keys::ControlAction;

use crate::footer::Footer;
use crate::header::Header;
use crate::keys::Key;
use crate::model::ShowModel;
use crate::redundancy::{self, RedundancyBar};
use crate::store::{Store, StoreEvent};
use crate::theme::{StyleExt, color, font, text};
use crate::welcome::Welcome;
use crate::window_base::WindowBase;
use crate::workspace::Workspace;
use crate::{
    bridge, dialogs, key_labels, main_window, meters, panel_windows, shows, single_instance, update, waveform,
};

/// The main window: header, the panels, footer.
pub struct Root {
    store: Entity<Store>,
    /// Focus, keys, dialogs, notices (see [`crate::window_base`]).
    base: WindowBase,
    header: Entity<Header>,
    /// Which part this computer has beside another one, whatever else is shown.
    redundancy: Entity<RedundancyBar>,
    workspace: Entity<Workspace>,
    /// Shown in place of header, panels and footer while no show is open.
    welcome: Entity<Welcome>,
    footer: Entity<Footer>,
    _subscriptions: Vec<Subscription>,
}

impl Root {
    /// `library`: a cue library file given on the command line, shown to be installed.
    pub fn new(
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
            wake_displays,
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
        let (displays, shown) = (meters::shared_displays(cx), mailbox.clone());
        cx.spawn(async move |_, cx| {
            while wake_displays.recv().await.is_ok() {
                let taken = shown.take_displays();
                displays.update(cx, |displays, cx| displays.receive(taken, cx));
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

    pub(crate) fn with_store(store: Entity<Store>, window: &mut Window, cx: &mut Context<Self>) -> Self {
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
                redundancy::ask(&store, &this.base.dialogs, window, cx);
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
                    meters::shared_displays(cx).update(cx, |displays, cx| displays.clear(cx));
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
            redundancy: cx.new(|cx| RedundancyBar::new(store.clone(), base.dialogs.clone(), true, cx)),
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
    pub fn forwarded(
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
pub fn with_main(cx: &mut App, act: impl FnOnce(&mut Root, &mut Window, &mut Context<Root>)) {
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
                        .child(self.redundancy.clone())
                        .child(self.workspace.clone())
                        .child(self.footer.clone())
                        .child(Workspace::overlay(&self.workspace, window, cx))
                } else {
                    this.child(self.welcome.clone()).child(self.redundancy.clone())
                }
            })
            .children(layers)
    }
}

#[cfg(test)]
mod tests;
