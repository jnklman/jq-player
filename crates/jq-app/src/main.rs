//! jQ Player's native frontend (GPUI through gpui-kit), meant to replace the Tauri app (`app/`) once it does all
//! the web UI does; not shipped yet. It runs the show thread (`jq-backend`) in the same process, renders its
//! `show`/`state` events and sends requests; it holds no show state of its own.
//!
//! Usage: `jq-app [show file]`.

mod assets;
mod bridge;
mod errors;
mod footer;
mod format;
mod header;
mod i18n;
mod layout;
mod model;
mod panels;
mod store;
mod theme;
mod widgets;
mod workspace;

use std::path::PathBuf;

use gpui_kit::prelude::*;
use gpui_kit::{
    App, Bounds, Context, Entity, FocusHandle, KeyDownEvent, TitlebarOptions, Window, WindowBounds,
    WindowDecorations, WindowOptions, div, px, rgb, size,
};
use jq_backend::backend::Request;
use jq_core::Action;

use footer::Footer;
use header::Header;
use model::ShowModel;
use store::Store;
use theme::{StyleExt, color, font, text};
use workspace::Workspace;

/// The main window: header, the panels, footer.
struct Root {
    store: Entity<Store>,
    focus: FocusHandle,
    header: Entity<Header>,
    workspace: Entity<Workspace>,
    footer: Entity<Footer>,
}

impl Root {
    fn new(started: bridge::Started, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let bridge::Started { backend, mailbox, wake } = started;
        // As the web UI asks on start: the show now, the state with the next event.
        let (reply, view) = std::sync::mpsc::channel();
        let _ = backend.send(Request::View(reply));
        let show = match view.recv() {
            Ok(Ok(json)) => ShowModel::parse(&json.to_string()).ok().flatten(),
            _ => None,
        };
        let store = cx.new(|_| Store::new(backend, show));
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
        Self {
            header: cx.new(|cx| Header::new(store.clone(), cx)),
            workspace: cx.new(|cx| Workspace::new(store.clone(), cx)),
            footer: cx.new(|cx| Footer::new(store.clone(), cx)),
            store,
            focus,
        }
    }

    fn on_key(&mut self, e: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        // A held key repeats: GO only once per press.
        if e.is_held {
            return;
        }
        let action = match e.keystroke.key.as_str() {
            "space" => Action::Go,
            "escape" => Action::Panic,
            "down" => Action::PlayheadNext,
            "up" => Action::PlayheadPrev,
            _ => return,
        };
        self.store.read(cx).act(action);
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
            .on_key_down(cx.listener(Self::on_key))
            .child(self.header.clone())
            .child(self.workspace.clone())
            .child(self.footer.clone())
            .child(tips)
    }
}

fn main() {
    let show = std::env::args_os().nth(1).map(PathBuf::from);
    let started = bridge::start();
    if let Some(path) = show
        && let Err(e) = bridge::open(&started.backend, path)
    {
        eprintln!("could not open the show: {e}");
    }
    gpui_kit::application().with_assets(assets::Assets).run(move |cx: &mut App| {
        gpui_kit::init(cx);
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
        gpui_kit::open_window(options, cx, |window, cx| cx.new(|cx| Root::new(started, window, cx)))
            .expect("open the window");
        cx.activate(true);
    });
}
