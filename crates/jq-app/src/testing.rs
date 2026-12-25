//! What the tests of the program's views share: a store on a show with the requests it sends, folders of their own, and
//! clicking and typing in a window. For the language see [`crate::i18n::testing`].

use std::ops::Deref;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};

use gpui_kit::prelude::*;
use gpui_kit::test::{TestQueryExt, TestWindowExt};
use gpui_kit::{
    ElementId, Entity, Keystroke, Modifiers, Role, TestAppContext, VisualTestContext, WindowHandle,
};
use jq_backend::backend::Request;
use jq_backend::channel::Backend;
use jq_backend::library::Libraries;
use jq_backend::session::EditOp;
use jq_core::LocalSettings;

use crate::model::{ShowModel, View};
use crate::store::Store;

/// A store on the show of `view` and what it sends to the backend, with the widgets set up.
pub fn store_of(view: View, cx: &mut TestAppContext) -> (Entity<Store>, Receiver<Request>) {
    store_on(ShowModel::new(view), cx)
}

/// A [`store_of`] a show that is a model already.
pub fn store_on(show: ShowModel, cx: &mut TestAppContext) -> (Entity<Store>, Receiver<Request>) {
    store_with(Some(show), |store| store, cx)
}

/// A [`store_of`] without a show.
pub fn empty_store(cx: &mut TestAppContext) -> (Entity<Store>, Receiver<Request>) {
    store_with(None, |store| store, cx)
}

/// A store on a show or none, made ready by `with` (libraries, devices of the web remote).
pub fn store_with(
    show: Option<ShowModel>,
    with: impl FnOnce(Store) -> Store,
    cx: &mut TestAppContext,
) -> (Entity<Store>, Receiver<Request>) {
    crate::theme::init_test(cx);
    let (requests, sent) = channel();
    let store = cx.new(|_| with(Store::new(Backend::new(requests), show)));
    (store, sent)
}

/// The bundled libraries and a folder for the operator's own, which goes when the test ends.
pub fn libraries(cx: &mut TestAppContext) -> Arc<Libraries> {
    let dir = TempDir::new();
    let libraries = Arc::new(Libraries::load(Some(dir.to_path_buf()), None, None));
    cx.on_quit(move || drop(dir));
    libraries
}

/// The edits sent since last asked (their replies dropped).
pub fn edits(sent: &Receiver<Request>) -> Vec<EditOp> {
    sent.try_iter()
        .filter_map(|request| match request {
            Request::Edit(op, _) => Some(*op),
            _ => None,
        })
        .collect()
}

/// The settings sent since last asked (their replies dropped).
pub fn settings(sent: &Receiver<Request>) -> Vec<LocalSettings> {
    sent.try_iter()
        .filter_map(|request| match request {
            Request::SetSettings(settings, _) => Some(*settings),
            _ => None,
        })
        .collect()
}

/// Draws a frame of the window.
pub fn draw<V: 'static>(window: WindowHandle<V>, cx: &mut TestAppContext) {
    cx.update_window(window.into(), |_, window, cx| window.render_frame(cx)).unwrap();
}

/// Clicks the element `id` of the window as it is drawn now, and draws it again.
pub fn click<V: 'static>(window: WindowHandle<V>, id: impl Into<ElementId>, cx: &mut TestAppContext) {
    let id = id.into();
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click(id, cx);
        window.render_frame(cx);
    })
    .unwrap();
}

/// Whether the window, drawn now, has the element `id`.
pub fn found<V: 'static>(window: WindowHandle<V>, id: impl Into<ElementId>, cx: &mut TestAppContext) -> bool {
    let id = id.into();
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.try_find(id).is_some()
    })
    .unwrap()
}

/// Clicks into the field named `name` and types `typed` in place of its text, leaving the focus in it.
pub fn type_into_field<V: 'static>(
    window: WindowHandle<V>,
    name: &str,
    typed: &str,
    cx: &mut TestAppContext,
) {
    let mut visual = VisualTestContext::from_window(window.into(), cx);
    let at = visual.update(|window, cx| {
        // Focus events need an active window.
        window.activate_window();
        window.render_frame(cx);
        window.render_frame(cx);
        let named = window.find_all_by_label(name);
        let field = named.iter().find(|element| element.role() == Some(Role::TextInput));
        field.expect(name).bounds().center()
    });
    visual.simulate_click(at, Modifiers::default());
    visual.update(|window, cx| {
        window.render_frame(cx);
        window.dispatch_keystroke(Keystroke::parse("ctrl-a").unwrap(), cx);
        window.input(typed, cx);
        window.render_frame(cx);
    });
    visual.run_until_parked();
}

/// An empty folder of a test's own, gone with it.
pub struct TempDir(PathBuf);

impl TempDir {
    pub fn new() -> Self {
        let dir = std::env::temp_dir().join(format!("jq-app-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}

impl Deref for TempDir {
    type Target = Path;

    fn deref(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
