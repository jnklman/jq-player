//! Drivers that hang. Whoever waits for one here is the show thread, and an operator who sees a program that stands
//! still cannot even stop it. So a driver is only ever waited for a while; the thread that is stuck in it is left alone,
//! and until it is back nothing else is asked of that driver, which would only get stuck as well.

use std::cell::RefCell;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, SyncSender, channel, sync_channel};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use super::OutputSpec;
use crate::error::AudioError;
use crate::lock;

/// Longest that a driver may take to open or close. Some do take seconds: those of large ASIO interfaces, and a
/// Bluetooth headset that has to be connected first.
pub(super) const LIMIT: Duration = Duration::from_secs(10);

/// The threads that were left in a driver.
static LEFT: Mutex<Vec<(OutputSpec, JoinHandle<()>)>> = Mutex::new(Vec::new());

thread_local! {
    /// Where this thread tells that it waits.
    static TELLS: RefCell<Option<Waits>> = const { RefCell::new(None) };
}

/// Whether a thread that others watch waits for something that may take its time, so that it does not hang. Clones are of
/// the same thread.
#[derive(Clone, Debug, Default)]
pub struct Waits(Arc<AtomicU32>);

/// As long as it is there the thread counts as waiting.
pub struct Waiting(Waits);

impl Waits {
    /// The thread that calls this is the one: whenever it waits for a driver from now on, that is told here.
    pub fn follow_this_thread(&self) {
        TELLS.with(|tells| tells.replace(Some(self.clone())));
    }

    /// Those that follow the thread that calls this, or else that of nobody.
    pub(super) fn of_this_thread() -> Self {
        TELLS.try_with(|tells| tells.borrow().clone()).ok().flatten().unwrap_or_default()
    }

    pub fn is_waiting(&self) -> bool {
        self.0.load(Ordering::Relaxed) > 0
    }

    /// The thread begins to wait for something else.
    #[must_use]
    pub fn begin(&self) -> Waiting {
        self.0.fetch_add(1, Ordering::Relaxed);
        Waiting(self.clone())
    }
}

impl Drop for Waiting {
    fn drop(&mut self) {
        self.0.0.fetch_sub(1, Ordering::Relaxed);
    }
}

/// Tells for as long as the result is there that this thread waits, if somebody wants to know ([`Waits::follow_this_thread`]).
pub fn this_thread_waits() -> Option<Waiting> {
    // (An output may be closed as the thread ends.)
    TELLS.try_with(|tells| tells.borrow().as_ref().map(Waits::begin)).ok().flatten()
}

/// Whether both go through the same driver. Of ASIO there can be only one at a time, whichever it is.
fn shares_driver(one: &OutputSpec, other: &OutputSpec) -> bool {
    (one.is_asio() && other.is_asio()) || (&one.host, &one.device) == (&other.host, &other.device)
}

/// Whether a thread is still stuck in a driver. For the end of the process.
#[cfg(target_os = "linux")]
pub(crate) fn is_any_stuck() -> bool {
    lock(&LEFT).iter().any(|(_, thread)| !thread.is_finished())
}

/// Refuses at once if a thread is still stuck in the driver of `spec`.
fn is_free(spec: &OutputSpec) -> Result<(), AudioError> {
    let mut left = lock(&LEFT);
    left.retain(|(_, thread)| !thread.is_finished());
    if left.iter().any(|(stuck, _)| shares_driver(stuck, spec)) {
        Err(AudioError::DriverHangs)
    } else {
        Ok(())
    }
}

/// What `ask` says of the driver of `spec`, asked on a thread of its own.
pub(super) fn ask<T: Send + 'static>(
    spec: &OutputSpec,
    limit: Duration,
    ask: impl FnOnce(&OutputSpec) -> Result<T, AudioError> + Send + 'static,
) -> Result<T, AudioError> {
    is_free(spec)?;
    let _waiting = this_thread_waits();
    let (tell, told) = channel();
    let asked = spec.clone();
    let thread = std::thread::Builder::new()
        .name("jq-audio-probe".into())
        .spawn(move || {
            let _ = tell.send(ask(&asked));
        })
        .map_err(|_| AudioError::Stopped)?;
    match told.recv_timeout(limit) {
        Ok(answer) => answer,
        Err(RecvTimeoutError::Timeout) => {
            lock(&LEFT).push((spec.clone(), thread));
            Err(AudioError::DriverHangs)
        }
        Err(RecvTimeoutError::Disconnected) => Err(AudioError::Stopped),
    }
}

/// Handle of the supervisor thread; dropping it stops the thread and the stream with it.
pub(super) struct Supervisor {
    spec: OutputSpec,
    limit: Duration,
    stop: Option<Sender<()>>,
    /// Closed when the thread is through.
    ended: Receiver<()>,
    handle: Option<JoinHandle<()>>,
}

impl Supervisor {
    /// Runs `supervise` on a thread of its own, which first tells how opening went, then goes on until its receiver is
    /// closed. If it opens only after `limit`, there is nobody to tell any more, and it has to close again.
    pub(super) fn start<T: Send + 'static>(
        spec: &OutputSpec,
        limit: Duration,
        supervise: impl FnOnce(OutputSpec, SyncSender<Result<T, AudioError>>, Receiver<()>) + Send + 'static,
    ) -> Result<(Self, T), AudioError> {
        is_free(spec)?;
        let (ready, opened) = sync_channel(1);
        let (stop, stopped) = channel();
        let (end, ended) = channel::<()>();
        let own = spec.clone();
        let handle = std::thread::Builder::new()
            .name("jq-audio-output".into())
            .spawn(move || {
                let _end = end;
                supervise(own, ready, stopped);
            })
            .map_err(|_| AudioError::Stopped)?;
        let mut this = Self { spec: spec.clone(), limit, stop: Some(stop), ended, handle: Some(handle) };
        let _waiting = this_thread_waits();
        match opened.recv_timeout(limit) {
            Ok(opened) => Ok((this, opened?)),
            Err(RecvTimeoutError::Disconnected) => Err(AudioError::Stopped),
            Err(RecvTimeoutError::Timeout) => {
                // It has been waited for already.
                this.limit = Duration::ZERO;
                Err(AudioError::DriverHangs)
            }
        }
    }
}

impl Drop for Supervisor {
    fn drop(&mut self) {
        self.stop.take();
        let Some(thread) = self.handle.take() else { return };
        let _waiting = this_thread_waits();
        if self.ended.recv_timeout(self.limit) == Err(RecvTimeoutError::Timeout) {
            lock(&LEFT).push((self.spec.clone(), thread));
        } else {
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use super::*;

    const SHORT: Duration = Duration::from_millis(50);
    /// So long that only a driver that hangs reaches it.
    const LONG: Duration = Duration::from_secs(60);

    fn spec(device: &str) -> OutputSpec {
        OutputSpec { host: Some("ALSA".into()), device: Some(device.into()), ..OutputSpec::default() }
    }

    fn start(
        spec: &OutputSpec,
        limit: Duration,
        supervise: impl FnOnce(SyncSender<Result<u8, AudioError>>, Receiver<()>) + Send + 'static,
    ) -> Result<(Supervisor, u8), AudioError> {
        Supervisor::start(spec, limit, |_, ready, stop| supervise(ready, stop))
    }

    /// Opens and closes as a driver should.
    fn well(ready: SyncSender<Result<u8, AudioError>>, stop: Receiver<()>) {
        if ready.send(Ok(7)).is_ok() {
            let _ = stop.recv();
        }
    }

    fn hangs<T>(opened: Result<T, AudioError>) -> bool {
        matches!(opened, Err(AudioError::DriverHangs))
    }

    /// Waits until the driver may be asked again.
    fn until_free(spec: &OutputSpec) {
        let since = Instant::now();
        while is_free(spec).is_err() {
            assert!(since.elapsed() < LONG, "still stuck");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn a_driver_that_hangs_on_opening_is_left_alone_until_it_is_back() {
        let hung = spec("hangs on opening");
        let (go_on, goes_on) = channel::<()>();
        let (tell, told) = channel();
        let late = start(&hung, SHORT, move |ready, _| {
            let _ = goes_on.recv();
            let _ = tell.send(ready.send(Ok(1)).is_err());
        });
        assert!(hangs(late));
        // Nothing waits for it a second time, neither to open nor to ask; other devices are not concerned.
        let since = Instant::now();
        assert!(hangs(start(&hung, LONG, well)) && hangs(ask(&hung, LONG, |_| Ok(()))));
        assert!(since.elapsed() < LONG / 2);
        assert_eq!(start(&spec("another"), LONG, well).ok().map(|(_, opened)| opened), Some(7));

        drop(go_on);
        assert_eq!(told.recv_timeout(LONG), Ok(true), "opened too late, it knows that nobody wants it");
        until_free(&hung);
        assert!(start(&hung, LONG, well).is_ok());
    }

    #[test]
    fn a_driver_that_hangs_on_closing_holds_nobody_up() {
        let hung = spec("hangs on closing");
        let (go_on, goes_on) = channel::<()>();
        let (output, _) = start(&hung, SHORT, move |ready, stop| {
            well(ready, stop);
            let _ = goes_on.recv();
        })
        .unwrap();
        drop(output);
        assert!(hangs(start(&hung, LONG, well)));
        drop(go_on);
        until_free(&hung);
    }

    #[test]
    fn an_answer_is_waited_for_only_so_long() {
        let hung = spec("hangs when asked");
        assert_eq!(ask(&hung, LONG, |spec| Ok(spec.device.clone())).unwrap(), hung.device);
        assert!(matches!(ask::<()>(&hung, LONG, |_| Err(AudioError::Channels)), Err(AudioError::Channels)));
        let (go_on, goes_on) = channel::<()>();
        assert!(hangs(ask(&hung, SHORT, move |_| Ok(goes_on.recv().is_ok()))));
        drop(go_on);
        until_free(&hung);
    }

    #[test]
    fn a_thread_that_waits_for_a_driver_says_so() {
        let slow = spec("takes its time");
        let waits = Waits::default();
        waits.follow_this_thread();
        let is_waiting = waits.clone();
        // It is told while the driver opens, and while it closes.
        let (output, _) = start(&slow, LONG, move |ready, stop| {
            while !is_waiting.is_waiting() {
                std::thread::yield_now();
            }
            well(ready, stop);
            while !is_waiting.is_waiting() {
                std::thread::yield_now();
            }
        })
        .unwrap();
        assert!(!waits.is_waiting());
        let other = waits.begin();
        drop(output);
        assert!(waits.is_waiting(), "for something else");
        drop(other);
        assert!(!waits.is_waiting());
        assert!(ask(&slow, LONG, move |_| Ok(waits.is_waiting())).unwrap());
    }

    #[test]
    fn what_fails_to_open_is_told_and_over() {
        let broken = spec("broken");
        let fails = |ready: SyncSender<Result<u8, AudioError>>, _| {
            let _ = ready.send(Err(AudioError::Channels));
        };
        assert!(matches!(start(&broken, LONG, fails), Err(AudioError::Channels)));
        assert!(matches!(start(&broken, LONG, |_, _| ()), Err(AudioError::Stopped)));
        assert!(is_free(&broken).is_ok());
    }

    #[test]
    fn all_asio_devices_share_a_driver() {
        let of = |host: Option<&str>, device: &str| OutputSpec {
            host: host.map(str::to_owned),
            device: Some(device.into()),
            ..OutputSpec::default()
        };
        assert!(shares_driver(&of(Some("ASIO"), "Desk"), &of(None, "asio:Other")));
        assert!(!shares_driver(&of(Some("WASAPI"), "Desk"), &of(Some("WASAPI"), "Other")));
        assert!(!shares_driver(&of(Some("WASAPI"), "Desk"), &of(Some("ASIO"), "Desk")));
    }
}
