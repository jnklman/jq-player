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
mod dialogs;
mod draft_history;
mod errors;
mod fader;
mod footer;
mod format;
mod header;
mod i18n;
mod input;
mod keys;
mod layout;
mod library;
mod media;
mod midi;
mod model;
mod notices;
mod options;
mod osc;
mod panels;
mod panes;
mod pick;
mod problems;
mod rich_text;
mod running;
mod selection;
mod shows;
mod sound_times;
mod stopwatches;
mod store;
mod theme;
mod waveform;
mod welcome;
mod widgets;
mod workspace;

use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::prelude::*;
use gpui_kit::{
    App, Bounds, Context, DispatchPhase, Entity, FocusHandle, KeyDownEvent, MouseDownEvent, Subscription,
    TitlebarOptions, Window, WindowBounds, WindowDecorations, WindowOptions, canvas, div, px, rgb, size,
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
use welcome::Welcome;
use widgets::DialogHost;
use workspace::Workspace;

/// The main window: header, the panels, footer.
struct Root {
    store: Entity<Store>,
    /// The window's own focus, which the global keys go through (see [`keys`]); it comes back whenever the focused
    /// element is gone, so they never stop working.
    focus: FocusHandle,
    header: Entity<Header>,
    workspace: Entity<Workspace>,
    /// Shown in place of header, panels and footer while no show is open.
    welcome: Entity<Welcome>,
    footer: Entity<Footer>,
    notices: Entity<Notices>,
    /// The open dialogs, inside this view so the global keys see every key while one is open.
    dialogs: Entity<DialogHost>,
    /// The last focus was placed by the pointer, not by Tab (`pointerFocus` of `shortcuts.ts`).
    pointer: Rc<Cell<bool>>,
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
        let bridge::Started { backend, mailbox, wake, peaks, registry, writer, offer, libraries } = started;
        cx.set_global(waveform::peaks::Peaks::new(peaks));
        // As the web UI asks on start: the show now, the state with the next event.
        let (reply, view) = std::sync::mpsc::channel();
        let _ = backend.send(Request::View(reply));
        let show = match view.recv() {
            Ok(Ok(json)) => ShowModel::parse(&json.to_string()).ok().flatten(),
            _ => None,
        };
        let store = cx.new(|_| {
            let mut store = Store::new(backend, show)
                .with_registry(registry)
                .with_writer(writer)
                .with_libraries(libraries);
            store.startup_offer = offer;
            store.library_import = library;
            store
        });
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
        let dialogs = cx.new(|_| DialogHost::default());
        // Closing the window (Alt+F4, the system's caption button, the window manager) asks first where it would
        // interrupt something; the program ends from there.
        let closing = store.clone();
        window.on_window_should_close(cx, move |window, cx| {
            shows::quit(&closing, window, cx);
            false
        });
        let pointer = Rc::new(Cell::new(false));
        let tabbing = pointer.clone();
        let subscriptions = vec![
            // Back to the window (or to the open dialog, so Tab stays in it) when what had the focus is gone.
            cx.on_focus_lost(window, |this, window, cx| {
                let focus = this.dialogs.read(cx).fallback_focus().unwrap_or_else(|| this.focus.clone());
                window.focus(&focus, cx);
            }),
            // The recovery question while the show has an autosave to decide on (`RecoveryDialog`).
            cx.observe_in(&store, window, |this, store, window, cx| {
                dialogs::ask_recovery(&store, &this.dialogs, window, cx)
            }),
            cx.subscribe_in(&store, window, |this, store, event: &StoreEvent, window, cx| match *event {
                StoreEvent::OpenDialog(kind) => dialogs::open(kind, store, &this.dialogs, window, cx),
                StoreEvent::Ask => dialogs::ask_waiting(store, &this.dialogs, window, cx),
                _ => {}
            }),
            // Tab is bound (gpui-base's Root moves the focus), so no key listener sees it.
            cx.intercept_keystrokes(move |e, _, _| {
                if e.keystroke.key == "tab" {
                    tabbing.set(false);
                }
            }),
        ];
        dialogs::ask_recovery(&store, &dialogs, window, cx);
        if store.read(cx).library_import.is_some() {
            dialogs::open(dialogs::DialogKind::LibraryImport, &store, &dialogs, window, cx);
        }
        Self {
            header: cx.new(|cx| Header::new(store.clone(), cx)),
            workspace: cx.new(|cx| Workspace::new(store.clone(), window, cx)),
            welcome: cx.new(|cx| Welcome::new(store.clone(), window, cx)),
            footer: cx.new(|cx| Footer::new(store.clone(), cx)),
            notices: cx.new(|cx| Notices::new(store.clone(), cx)),
            dialogs,
            pointer,
            store,
            focus,
            _subscriptions: subscriptions,
        }
    }

    /// Takes a global key before the focused element (capture phase): marked handled, so a focused button does not
    /// turn its release into a click, and kept from everything below.
    fn on_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        // A key field records this press.
        if widgets::capturing(cx) {
            return;
        }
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
        let modifiers = &e.keystroke.modifiers;
        let escape =
            e.keystroke.key == "escape" && !(modifiers.control || modifiers.platform || modifiers.alt);
        let closes = escape && settings.escape == EscapeMode::CloseFirst;
        // Esc closes an open menu or popover instead of panicking if the settings say so (`escapeCloses`).
        if closes && in_menu {
            window.dispatch_action(Box::new(gpui_kit::base::actions::Cancel), cx);
            window.prevent_default();
            cx.stop_propagation();
            return;
        }
        let dialogs = self.dialogs.read(cx);
        // So does the topmost dialog (`dialogEscape`), if Esc closes it (a question only with an answer for Esc).
        if closes && let Some(close) = dialogs.escape(cx) {
            window.prevent_default();
            cx.stop_propagation();
            if !e.is_held {
                close(window, cx);
            }
            return;
        }
        let in_dialog = dialogs.is_open();
        let tabbed = !self.pointer.get() && dialogs.control_focused(window, cx);
        // A panel divider reached with Tab keeps its keys as a field does (`isTyping`); a clicked one leaves them.
        let divider =
            window.context_stack().iter().any(|context| context.contains(workspace::DIVIDER_CONTEXT));
        let focused =
            if divider && !self.pointer.get() { Focused::TextField } else { Focused::of(window, tabbed) };
        let now = Situation {
            mode: show.mode(),
            focused,
            keys: &settings.keys,
            selected: store.selection.selected,
            has_selection: !store.selected().is_empty(),
            in_dialog,
            dialog_undo: dialogs.undo().is_some(),
            player: dialogs.space().is_some(),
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
        // The show's own keys: what the focused field holds is sent first.
        match key {
            Key::Save => {
                self.header.update(cx, |header, cx| header.save(window, cx));
                return;
            }
            Key::SaveAs => return shows::save_show_as(&self.store, window, cx),
            Key::NewShow => return shows::create_show(&self.store, window, cx),
            Key::OpenShow => return shows::open_show(&self.store, window, cx),
            Key::Nothing => return,
            _ => {}
        }
        // The topmost dialog's own keys: its player, its draft's history.
        let dialogs = self.dialogs.read(cx);
        match key {
            Key::Player => {
                if let Some(space) = dialogs.space() {
                    space(window, cx);
                }
                return;
            }
            Key::Undo | Key::Redo if in_dialog => {
                if let Some(undo) = dialogs.undo() {
                    undo(key == Key::Redo, window, cx);
                }
                return;
            }
            _ => {}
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
            Key::Player | Key::Save | Key::SaveAs | Key::NewShow | Key::OpenShow | Key::Nothing => {}
        });
        // Esc leaves a text field (the "Go to" field's `blur`), so the keys are the window's again.
        if key == Key::Act(jq_core::Action::Panic) && focused == Focused::TextField {
            window.focus(&self.focus, cx);
        }
    }
}

impl Render for Root {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Before anything inside is built: the buttons' focus rings follow it.
        widgets::track_input(window, cx);
        widgets::track_focus_moves(window, cx);
        let tips = widgets::tip_layer(window, cx);
        // Every press, wherever it lands (also on a dialog's overlay, which hides this view from the pointer).
        let pointer = self.pointer.clone();
        let presses = canvas(
            |_, _, _| {},
            move |_, _, window, _| {
                window.on_mouse_event(move |_: &MouseDownEvent, phase, window, cx| {
                    if phase == DispatchPhase::Capture {
                        pointer.set(true);
                        widgets::pointer_pressed(window, cx);
                    }
                })
            },
        )
        .absolute()
        .size_0();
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
            .child(self.notices.clone())
            .child(self.dialogs.clone())
            .child(tips)
            .child(presses)
    }
}

fn main() {
    let cwd = std::env::current_dir().unwrap_or_default();
    let started = bridge::start(jq_backend::startup::show_arg(std::env::args().skip(1), &cwd));
    let library = jq_backend::startup::library_arg(std::env::args().skip(1), &cwd);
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
        // The window opens on a later turn of the loop; without it there is nothing to show, so the app ends.
        let opened = gpui_kit::open_window(options, cx, |window, cx| {
            cx.new(|cx| Root::new(started, library, window, cx))
        });
        cx.spawn(async move |cx| {
            if let Err(error) = opened.await {
                eprintln!("could not open the window: {error:#}");
                cx.update(|cx| cx.quit());
            }
        })
        .detach();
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

    /// Without a show the start screen stands in for header, panels and footer; a new show needs a name.
    #[gpui_kit::test]
    fn without_a_show_the_start_screen_is_shown(cx: &mut TestAppContext) {
        let (window, _store, rx) = open_empty(cx, None);
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("header").is_none());
            assert!(window.try_find("welcome").is_some());
            assert_eq!(window.find("welcome-create").disabled(), Some(true));
            assert!(window.try_find("answer").is_none(), "nothing offered, nothing asked");
            // Keys do nothing without a show.
            window.press("space", cx);
        })
        .unwrap();
        assert!(requests(&rx).is_empty());
    }

    /// The last show offered at start is asked about once; "Not now" leaves the start screen as it is. Esc does not
    /// answer it: without a show there is no setting that lets Esc close dialogs (`escapeCloses`).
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
}
