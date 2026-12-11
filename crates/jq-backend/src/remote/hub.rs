//! Hands the show thread's events to the remote clients without ever making
//! it wait. Each event kind is a `watch` channel holding the latest frame: a
//! slow client skips states it could not send in time, and since a `show`
//! event carries the whole view (with its revision) nothing is lost by that.
//! Nothing is serialized while no client listens.

use std::sync::Arc;

use serde::Serialize;
use tokio::sync::watch;

use super::{protocol, view};
use crate::backend::{EVENT_SHOW, EVENT_STATE, RuntimeState, ShowEvent};
use crate::language::EVENT_LANGUAGE_CHANGED;

/// The latest frame of one event kind; `None` until one came while a client
/// listened.
pub type Frame = Option<Arc<str>>;

/// The latest `show` frame, by what a device may do: only one that operates
/// gets the soundboard's buttons.
#[derive(Clone, Debug)]
pub struct ShowFrame {
    pub watching: Arc<str>,
    pub operating: Arc<str>,
}

#[derive(Clone)]
pub struct Hub(Arc<Feeds<watch::Sender<Frame>, watch::Sender<Option<ShowFrame>>>>);

/// One of each event kind the clients get.
pub struct Feeds<T, S> {
    pub state: T,
    pub show: S,
    pub language: T,
}

/// The receivers of one client.
pub type Receivers = Feeds<watch::Receiver<Frame>, watch::Receiver<Option<ShowFrame>>>;

impl Default for Hub {
    fn default() -> Self {
        let feed = || watch::Sender::new(None);
        Self(Arc::new(Feeds { state: feed(), show: watch::Sender::new(None), language: feed() }))
    }
}

impl Hub {
    /// The runtime state of `show` (up to 20 times a second).
    pub fn state(&self, state: &RuntimeState, show: &jq_show::Show) {
        feed(&self.0.state, || frame(EVENT_STATE, &view::State::of(state, show)));
    }

    /// The show view with its revision.
    pub fn show(&self, event: &ShowEvent) {
        feed(&self.0.show, || {
            let watching = frame(EVENT_SHOW, &view::ShowEvent::of(event, false))?;
            let operating = match view::has_board(event) {
                true => frame(EVENT_SHOW, &view::ShowEvent::of(event, true))?,
                false => watching.clone(),
            };
            Some(ShowFrame { watching, operating })
        });
    }

    pub fn language(&self, info: &impl Serialize) {
        feed(&self.0.language, || frame(EVENT_LANGUAGE_CHANGED, info));
    }

    /// Receivers for a new client; they see the latest frames as unchanged.
    pub fn subscribe(&self) -> Receivers {
        Feeds {
            state: self.0.state.subscribe(),
            show: self.0.show.subscribe(),
            language: self.0.language.subscribe(),
        }
    }
}

/// An event's frame.
fn frame(name: &str, payload: &impl Serialize) -> Frame {
    serde_json::to_string(payload).ok().map(|payload| Arc::from(protocol::event(name, &payload)))
}

/// Puts the event's frame into `sender` if anyone listens, else forgets the
/// last one: a client coming later asks for the show (and with it the state)
/// itself, and must not get a stale one first.
fn feed<T>(sender: &watch::Sender<Option<T>>, frame: impl FnOnce() -> Option<T>) {
    if sender.receiver_count() == 0 {
        if sender.borrow().is_some() {
            sender.send_replace(None);
        }
        return;
    }
    sender.send_replace(frame());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_is_serialized_without_listeners() {
        let sender: watch::Sender<Frame> = watch::Sender::new(None);
        feed(&sender, || panic!("serialized without a listener"));
        assert!(sender.borrow().is_none());
    }

    #[test]
    fn a_slow_receiver_gets_only_the_latest() {
        let hub = Hub::default();
        let mut feeds = hub.subscribe();
        for n in 0..100 {
            hub.language(&serde_json::json!({ "n": n }));
        }
        assert!(feeds.language.has_changed().unwrap());
        let frame = feeds.language.borrow_and_update().clone().unwrap();
        assert_eq!(&*frame, r#"{"type":"event","name":"language_changed","payload":{"n":99}}"#);
        assert!(!feeds.language.has_changed().unwrap(), "the 99 before it are gone");
    }

    #[test]
    fn a_frame_from_before_the_last_listener_left_is_dropped() {
        let hub = Hub::default();
        let feeds = hub.subscribe();
        hub.language(&1);
        drop(feeds);
        hub.language(&2);
        assert!(hub.subscribe().language.borrow().is_none());
    }
}
