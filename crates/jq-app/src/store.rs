//! The UI's copy of what the backend last sent, shared by all views: the open show and the runtime state, replaced
//! by every event (the UI holds no show state of its own), and the layout of the current mode, read from the
//! settings. Views observe it; requests go to the show thread through [`Store::act`].

use gpui_kit::{Context, EventEmitter};
use jq_backend::backend::Request;
use jq_backend::channel::Backend;
use jq_core::Action;
use jq_show::CueId;

use crate::bridge::Inbox;
use crate::layout::{self, Layout, Mode};
use crate::model::{RunState, ShowModel};

pub struct Store {
    backend: Backend,
    pub show: Option<ShowModel>,
    pub state: RunState,
    pub layout: Layout,
    /// The newest notice, as JSON, until notices are worded and shown.
    pub notice: Option<serde_json::Value>,
}

/// What views react to beyond a redraw.
pub enum StoreEvent {
    /// The playhead moved to this cue (the cue list scrolls to it).
    PlayheadMoved(CueId),
}

impl EventEmitter<StoreEvent> for Store {}

impl Store {
    pub fn new(backend: Backend, show: Option<ShowModel>) -> Self {
        let layout = Self::layout_of(show.as_ref());
        Self { backend, show, state: RunState::default(), layout, notice: None }
    }

    fn layout_of(show: Option<&ShowModel>) -> Layout {
        match show {
            Some(show) => layout::restore(show.view.settings.layout.as_ref(), show.mode()),
            None => layout::default_layout(Mode::Show),
        }
    }

    /// Fire and forget, like GO from the web UI: the show thread never answers an action.
    pub fn act(&self, action: Action) {
        let _ = self.backend.send(Request::Action(action));
    }

    pub fn receive(&mut self, inbox: Inbox, cx: &mut Context<Self>) {
        if let Some(show) = inbox.show {
            match ShowModel::parse(show.get()) {
                Ok(model) => {
                    self.layout = Self::layout_of(model.as_ref());
                    self.show = model;
                }
                Err(e) => eprintln!("show event: {e}"),
            }
        }
        if let Some(state) = inbox.state {
            let before = self.state.playhead;
            match serde_json::from_value::<RunState>(state) {
                Ok(state) => self.state = state,
                Err(e) => eprintln!("state event: {e}"),
            }
            if let Some(playhead) = self.state.playhead
                && Some(playhead) != before
            {
                cx.emit(StoreEvent::PlayheadMoved(playhead));
            }
        }
        if let Some(last) = inbox.notices.into_iter().last() {
            self.notice = Some(last);
        }
        if inbox.language {
            // Every text is read again.
            cx.refresh_windows();
        }
        cx.notify();
    }
}
