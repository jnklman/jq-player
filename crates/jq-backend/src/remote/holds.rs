//! The soundboard buttons an open page holds down. A cue may sound only while its button is held, so it must be released
//! whatever becomes of the page: when its connection ends, when its device may no longer operate, and when the page is
//! not heard of any more, which a network that vanished shows much sooner than its connection ends.

use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::Duration;

use jq_core::Action;
use jq_core::error::Error;
use jq_show::CueId;
use tokio::time::Instant;

use crate::backend::Request;
use crate::channel::Backend;

/// A page that holds a button says so every second (`HOLDING_INTERVAL` in `remote/src/lib/holds.svelte.ts`); silent for
/// this long it is taken to hold nothing any more.
pub const HOLD_LOST: Duration = Duration::from_secs(3);

struct State {
    cues: Vec<CueId>,
    /// When the page was last heard of.
    heard: Instant,
    /// A task waits for its silence.
    watched: bool,
}

/// What one connection holds. Dropping it releases that.
pub struct Holds(Arc<Shared>);

struct Shared {
    backend: Backend,
    state: Mutex<State>,
}

impl Holds {
    pub fn new(backend: Backend) -> Self {
        let state = State { cues: Vec::new(), heard: Instant::now(), watched: false };
        Self(Arc::new(Shared { backend, state: Mutex::new(state) }))
    }

    /// Presses the button of `cue`: starts it, and holds it until [`Self::release`]. Needs the runtime.
    pub fn press(&self, cue: CueId) -> Result<(), Error> {
        self.0.backend.send(Request::Action(Action::StartCue(cue)))?;
        let mut state = self.0.lock();
        state.heard = Instant::now();
        if !state.cues.contains(&cue) {
            state.cues.push(cue);
        }
        if !std::mem::replace(&mut state.watched, true) {
            tokio::spawn(watch(Arc::downgrade(&self.0)));
        }
        Ok(())
    }

    /// Lets go of `cue`, unless that has happened already.
    pub fn release(&self, cue: CueId) -> Result<(), Error> {
        let mut state = self.0.lock();
        let Some(at) = state.cues.iter().position(|held| *held == cue) else { return Ok(()) };
        state.cues.remove(at);
        drop(state);
        self.0.backend.send(Request::Action(Action::ReleaseCue(cue)))
    }

    /// The page is there.
    pub fn heard(&self) {
        self.0.lock().heard = Instant::now();
    }

    pub fn release_all(&self) {
        self.0.release_all();
    }
}

impl Drop for Holds {
    fn drop(&mut self) {
        self.release_all();
    }
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn release_all(&self) {
        let cues = std::mem::take(&mut self.lock().cues);
        for cue in cues {
            // Without a show thread nothing sounds either.
            let _ = self.backend.send(Request::Action(Action::ReleaseCue(cue)));
        }
    }
}

/// Releases everything once the page was silent for [`HOLD_LOST`]; ends when nothing is held. On its own, as the
/// connection's task may be waiting for a frame to go out to a device that is gone.
async fn watch(shared: Weak<Shared>) {
    loop {
        let until = {
            let Some(shared) = shared.upgrade() else { return };
            let mut state = shared.lock();
            if state.cues.is_empty() {
                state.watched = false;
                return;
            }
            state.heard + HOLD_LOST
        };
        if Instant::now() >= until {
            let Some(shared) = shared.upgrade() else { return };
            shared.release_all();
        } else {
            tokio::time::sleep_until(until).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::{Receiver, channel};

    use super::*;

    fn holds() -> (Holds, Receiver<Request>) {
        let (tx, rx) = channel();
        (Holds::new(Backend::new(tx)), rx)
    }

    fn actions(requests: &Receiver<Request>) -> Vec<Action> {
        let action = |request| match request {
            Request::Action(action) => action,
            _ => panic!("another request"),
        };
        requests.try_iter().map(action).collect()
    }

    #[tokio::test]
    async fn a_cue_is_released_once_however_the_hold_ends() {
        let (holds, requests) = holds();
        let (a, b) = (CueId::new(), CueId::new());
        holds.press(a).unwrap();
        holds.press(b).unwrap();
        holds.release(a).unwrap();
        holds.release(a).unwrap();
        let expected = [Action::StartCue(a), Action::StartCue(b), Action::ReleaseCue(a)];
        assert_eq!(actions(&requests), expected);
        drop(holds);
        assert_eq!(actions(&requests), [Action::ReleaseCue(b)], "the connection ended");
    }

    /// In real time, as the runtime's paused clock is not among the features built in.
    #[tokio::test]
    async fn a_silent_page_holds_nothing_any_more() {
        let (holds, requests) = holds();
        let cue = CueId::new();
        holds.press(cue).unwrap();
        for _ in 0..2 {
            tokio::time::sleep(HOLD_LOST - Duration::from_secs(1)).await;
            holds.heard();
        }
        assert_eq!(actions(&requests), [Action::StartCue(cue)], "held as long as it says so");
        tokio::time::sleep(HOLD_LOST + Duration::from_millis(500)).await;
        assert_eq!(actions(&requests), [Action::ReleaseCue(cue)]);
        holds.release(cue).unwrap();
        assert!(actions(&requests).is_empty(), "its release comes late");
    }
}
