//! The main window on a computer beside another one: what the indicator, its popover and the dialogs say, and what their buttons send.

mod dialogs;
mod settings;
mod status;
mod words;

use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use gpui_kit::prelude::*;
use gpui_kit::test::TestWindowExt;
use gpui_kit::{ElementId, Entity, TestAppContext, WindowHandle};
use jq_backend::backend::{CloseCheck, Request, RuntimeState};
use jq_backend::redundancy::{Call, RedundancyState};

use super::fixtures::{model, put};
use super::matter::GUARD;
use crate::bridge::Inbox;
use crate::model::View;
use crate::root::Root;
use crate::store::Store;
use crate::testing;

/// Takes what the program sends, on a thread of its own: no answer comes, but nothing waits for one either.
fn taken(requests: Receiver<Request>) -> Arc<Mutex<Sent>> {
    let sent = Arc::new(Mutex::new(Sent::default()));
    let own = sent.clone();
    std::thread::spawn(move || {
        for request in requests {
            match request {
                Request::Redundancy(call, _) => own.lock().unwrap().calls.push(call),
                Request::Action(action) => own.lock().unwrap().actions.push(action),
                // (Asked by `Window::sent`, to know that all before it has been taken.)
                Request::CloseCheck(reply) => drop(reply.send(Some(CALM))),
                Request::CloseShow(_) => own.lock().unwrap().closed = true,
                _ => {}
            }
        }
    });
    sent
}

struct Window {
    handle: WindowHandle<gpui_kit::component::Root>,
    store: Entity<Store>,
    sent: Arc<Mutex<Sent>>,
}

/// What was sent since last asked.
#[derive(Debug, Default, PartialEq)]
struct Sent {
    calls: Vec<Call>,
    actions: Vec<jq_core::Action>,
    /// The show was to be closed.
    closed: bool,
}

/// Closing would interrupt nothing.
const CALM: CloseCheck = CloseCheck {
    show_mode: false,
    show_mode_locked: false,
    dirty: false,
    running: 0,
    imports: 0,
    other_lacks_changes: false,
};

impl Window {
    /// The main window on `view` with the storm running if `runs`, or without a show.
    fn new(view: Option<View>, state: RedundancyState, runs: bool, cx: &mut TestAppContext) -> Self {
        let guided = !state.phase.leads();
        let show = view.map(|view| model(view, guided));
        let with = |mut store: Store| {
            put(&mut store, state, runs);
            store
        };
        let (store, sent) = testing::store_with(show, with, cx);
        let own = store.clone();
        let handle = cx.add_window(move |window, cx| {
            let root = cx.new(|cx| Root::with_store(own, window, cx));
            gpui_kit::component::Root::new(root, window, cx)
        });
        let this = Self { handle, store, sent: taken(sent) };
        this.settle(cx);
        cx.update_window(this.handle.into(), |_, window, _| window.activate_window()).unwrap();
        this.changed(|_| {}, cx);
        this
    }

    /// Until what was opened or closed is there or gone, and the dialogs' buttons take clicks.
    fn settle(&self, cx: &mut TestAppContext) {
        cx.run_until_parked();
        testing::draw(self.handle, cx);
        cx.executor().advance_clock(GUARD.max(crate::widgets::MOTION));
        cx.run_until_parked();
        testing::draw(self.handle, cx);
        testing::draw(self.handle, cx);
    }

    /// The state comes from the backend, `change`d.
    fn changed(&self, change: impl FnOnce(&mut RedundancyState), cx: &mut TestAppContext) {
        self.arrives(change, cx);
        self.settle(cx);
    }

    /// [`Window::changed`], as it is at that moment.
    fn arrives(&self, change: impl FnOnce(&mut RedundancyState), cx: &mut TestAppContext) {
        self.store.update(cx, |store, cx| {
            let mut redundancy = (*store.state.redundancy).clone();
            change(&mut redundancy);
            let run = jq_core::State {
                playhead: store.state.playhead,
                active: store.state.active.clone(),
                ..Default::default()
            };
            let state = RuntimeState { run, redundancy: Arc::new(redundancy), ..Default::default() };
            store.receive(Inbox { state: Some((state, Instant::now())), ..Inbox::default() }, cx);
            cx.notify();
        });
        cx.run_until_parked();
        testing::draw(self.handle, cx);
    }

    fn click(&self, id: impl Into<ElementId>, cx: &mut TestAppContext) {
        testing::click(self.handle, id, cx);
    }

    fn found(&self, id: impl Into<ElementId>, cx: &mut TestAppContext) -> bool {
        testing::found(self.handle, id, cx)
    }

    fn press(&self, key: &str, cx: &mut TestAppContext) {
        cx.update_window(self.handle.into(), |_, window, cx| {
            window.render_frame(cx);
            window.press(key, cx);
            window.render_frame(cx);
        })
        .unwrap();
        cx.run_until_parked();
    }

    fn sent(&self, cx: &TestAppContext) -> Sent {
        let (reply, answer) = std::sync::mpsc::channel();
        self.store.read_with(cx, |store, _| store.backend().send(Request::CloseCheck(reply)).unwrap());
        answer.recv().unwrap();
        std::mem::take(&mut *self.sent.lock().unwrap())
    }

    fn calls(&self, cx: &TestAppContext) -> Vec<Call> {
        self.sent(cx).calls
    }

    /// Opens the popover of the indicator.
    fn open_popover(&self, cx: &mut TestAppContext) {
        self.click("redundancy", cx);
        self.settle(cx);
        assert!(self.found("redundancy-panel", cx), "the popover is open");
    }
}
