//! What the tests of the program's views share: a store on a show with the requests it sends, and
//! clicking and typing in a window. For the language see [`crate::i18n::testing`].

use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::time::Duration;

use gpui_kit::prelude::*;
use gpui_kit::test::{TestQueryExt, TestWindowExt};
use gpui_kit::{
    App, ElementId, Entity, Global, Keystroke, Modifiers, Role, Task, TestAppContext, VisualTestContext,
    WindowHandle,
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
pub fn libraries() -> Arc<Libraries> {
    Arc::new(Libraries::load(Some(jq_testdir::folder("jq-app-test")), None, None))
}

/// Set where the test itself answers requests, after the program has begun to wait: all runs on its one thread, so a wait that
/// blocks would never end. The program then looks for answers as the clock goes on. (Not where another thread answers, which
/// the clock does not wait for.)
pub struct AnswersLater;

impl Global for AnswersLater {}

/// The answer to a request as [`AnswersLater`] has it; `None` if none can come any more.
pub fn answered<T: Send + 'static>(answer: Receiver<T>, cx: &App) -> Task<Option<T>> {
    let clock = cx.background_executor().clone();
    cx.background_executor().spawn(async move {
        loop {
            match answer.try_recv() {
                Ok(answer) => return Some(answer),
                Err(TryRecvError::Disconnected) => return None,
                Err(TryRecvError::Empty) => clock.timer(Duration::from_millis(1)).await,
            }
        }
    })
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
            Request::SetSettings(settings, _) | Request::SetGeneralSettings(settings, _) => Some(*settings),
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
