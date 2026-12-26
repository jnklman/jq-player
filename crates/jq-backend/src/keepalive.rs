//! Keeps the machine and display awake while a show is open. Started by the show thread, not the UI, so it holds even
//! when the UI hangs.

use std::io;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::mpsc::{self, Sender};
use std::time::Duration;

use serde::Serialize;

/// How long the show thread waits for the system's answer, which usually comes within milliseconds.
const PATIENCE: Duration = Duration::from_secs(1);

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(tag = "state", content = "error", rename_all = "snake_case")]
pub enum KeepAliveState {
    #[default]
    Off,
    Active,
    /// The inhibitor could not be set (e.g. no D-Bus service); shown as a
    /// clear warning instead of failing silently.
    Failed(String),
}

pub struct KeepAlive {
    /// Keeps the inhibitor until it is dropped.
    held: Option<Sender<()>>,
    state: KeepAliveState,
}

impl KeepAlive {
    pub fn new() -> Self {
        Self { held: None, state: KeepAliveState::Off }
    }

    pub fn state(&self) -> &KeepAliveState {
        &self.state
    }

    pub fn set_enabled(&mut self, enabled: bool) -> &KeepAliveState {
        if !enabled {
            self.held = None;
            self.state = KeepAliveState::Off;
        } else if self.held.is_none() {
            let builder = keepawake::Builder::default()
                .display(true)
                .idle(true)
                .reason(jq_i18n::t!("keepalive.reason"))
                .app_name("jQ Player")
                .app_reverse_domain("de.jqplayer.app")
                .clone();
            match hold(move || builder.create().map_err(|e| e.to_string())) {
                Ok(held) => {
                    self.held = Some(held);
                    self.state = KeepAliveState::Active;
                }
                Err(e) => self.state = KeepAliveState::Failed(e),
            }
        }
        &self.state
    }
}

impl Default for KeepAlive {
    fn default() -> Self {
        Self::new()
    }
}

/// Holds what `create` makes until the sender is dropped, on a thread of its own: on Linux both creating and dropping it
/// wait for a D-Bus service, however long that takes, and dropping it panics if the service has gone meanwhile.
fn hold<G>(create: impl FnOnce() -> Result<G, String> + Send + 'static) -> Result<Sender<()>, String> {
    let (answer, answered) = mpsc::channel();
    let (held, released) = mpsc::channel::<()>();
    std::thread::Builder::new()
        .name("jq-keep-awake".into())
        .spawn(move || match create() {
            Ok(guard) => {
                let _ = answer.send(Ok(()));
                let _ = released.recv();
                let _ = catch_unwind(AssertUnwindSafe(|| drop(guard)));
            }
            Err(e) => drop(answer.send(Err(e))),
        })
        .map_err(|e| e.to_string())?;
    let late = |_| Err(io::Error::from(io::ErrorKind::TimedOut).to_string());
    answered.recv_timeout(PATIENCE).unwrap_or_else(late).map(|()| held)
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use super::*;

    /// Says when it is dropped, and then fails as the real one does without its service.
    struct Guard(Sender<()>);

    impl Drop for Guard {
        fn drop(&mut self) {
            let _ = self.0.send(());
            panic!("the service is gone");
        }
    }

    /// Neither a service that is gone when the inhibitor is let go nor one that does not answer reaches the show thread.
    #[test]
    fn a_failing_or_hanging_service_does_not_harm_the_show_thread() {
        let (dropped, drops) = mpsc::channel();
        let guard = Guard(dropped.clone());
        let held = hold(move || Ok(guard)).unwrap();
        assert!(drops.recv_timeout(Duration::from_millis(50)).is_err(), "held");
        drop(held);
        drops.recv_timeout(Duration::from_secs(10)).unwrap();

        let (answer, answers) = mpsc::channel::<()>();
        let asked = Instant::now();
        let hanging = hold(move || {
            let _ = answers.recv();
            Ok(Guard(dropped))
        });
        assert_eq!(hanging.err().as_deref(), Some("timed out"));
        assert!(asked.elapsed() < PATIENCE * 5);
        drop(answer);
        drops.recv_timeout(Duration::from_secs(10)).expect("one that comes too late is let go");

        assert_eq!(hold(|| Err::<(), _>("no service".into())).err().as_deref(), Some("no service"));
    }
}
