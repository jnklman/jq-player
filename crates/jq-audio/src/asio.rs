//! ASIO, whose driver outputs and captures share.
//!
//! Only one driver can be loaded at a time, and one runs all its channels, inputs and outputs, in the same buffers.
//! Changing which it uses means stopping it, so an input that joins a running output would interrupt it. cpal adds
//! traps: it keeps the buffers of a closed stream for as long as the driver is loaded, whatever the next one asks for
//! (one with more channels would read past them, in the driver's callback), and the driver goes on playing what the
//! last output left in its buffers. Hence:
//!
//! - An output has precedence. While one is wanted, captures only join the driver it runs on, and only if it was opened
//!   with the inputs ([`crate::OutputSpec::asio_inputs`]): their buffers are there then, and nothing is stopped.
//! - Before the first output opens and as the last one closes, captures leave the driver (each on its own thread, which
//!   loaded it), so that it is unloaded. They come back by themselves.

use std::sync::atomic::Ordering;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use cpal::Device;

use crate::devices::{describe, device_id};
use crate::watch::{Pulse, TAKEN_BACK};
use crate::{AudioError, lock};

/// How long an output waits for the captures to leave the driver; they look every
/// [`CHECK_INTERVAL`](crate::watch::CHECK_INTERVAL).
const LEAVE_TIMEOUT: Duration = Duration::from_secs(1);

/// Whether these settings name an ASIO device.
pub(crate) fn is_meant(host: Option<&str>, device: Option<&str>) -> bool {
    match host {
        Some(host) => host.eq_ignore_ascii_case("ASIO"),
        None => device.is_some_and(|d| d.starts_with("asio:")),
    }
}

/// What is known of the driver in use.
#[derive(Default)]
struct Driver<D> {
    /// Someone opens or closes a stream, or lists the drivers.
    busy: bool,
    /// Outputs that are wanted, running or not.
    wanted: usize,
    outputs: Vec<User<D>>,
    captures: Vec<User<D>>,
    next: u64,
}

/// A running stream on the driver.
struct User<D> {
    key: u64,
    id: String,
    name: String,
    device: D,
    sample_rate: u32,
    /// The driver runs with its inputs.
    inputs: bool,
    /// Tells a capture to leave.
    pulse: Arc<Pulse>,
}

/// Where a capture finds its driver.
#[derive(Debug, PartialEq)]
enum Place<D> {
    /// No driver is loaded: it loads its own.
    Alone,
    /// The driver runs already, at this rate.
    Beside(D, u32),
}

impl<D: Clone> Driver<D> {
    fn place(&self, wanted: Option<&str>) -> Result<Place<D>, AudioError> {
        let users = if self.outputs.is_empty() { &self.captures } else { &self.outputs };
        let Some(first) = users.first() else {
            // The output is about to open, or its driver is gone; this one would be in its way.
            return if self.wanted > 0 { Err(AudioError::AsioOutputDown) } else { Ok(Place::Alone) };
        };
        // Only one driver is loaded, so they all are on the same.
        let same =
            wanted.is_none_or(|w| w == first.id || first.name.to_lowercase().contains(&w.to_lowercase()));
        if !same {
            return Err(AudioError::AsioOtherDriver(first.name.clone()));
        }
        match users.iter().find(|user| user.inputs) {
            Some(user) => Ok(Place::Beside(user.device.clone(), user.sample_rate)),
            None => Err(AudioError::AsioInputsClosed),
        }
    }
}

static DRIVER: Mutex<Driver<Device>> =
    Mutex::new(Driver { busy: false, wanted: 0, outputs: Vec::new(), captures: Vec::new(), next: 0 });
static CHANGED: Condvar = Condvar::new();

fn driver() -> MutexGuard<'static, Driver<Device>> {
    lock(&DRIVER)
}

/// An output is wanted on ASIO, for as long as this lives.
pub(crate) struct Claim(());

impl Claim {
    pub(crate) fn new() -> Self {
        driver().wanted += 1;
        Self(())
    }
}

impl Drop for Claim {
    fn drop(&mut self) {
        let mut driver = driver();
        driver.wanted = driver.wanted.saturating_sub(1);
    }
}

/// The right to load, open and close; one at a time. Never held by a thread that has it already.
pub(crate) struct Gate(());

impl Gate {
    fn enter() -> Self {
        let mut driver = CHANGED.wait_while(driver(), |d| d.busy).unwrap_or_else(PoisonError::into_inner);
        driver.busy = true;
        Self(())
    }

    /// For an output: with no other one running, the captures have left the driver.
    pub(crate) fn for_output() -> Self {
        let gate = Self::enter();
        gate.clear();
        gate
    }

    /// For an output that closes, see [`Gate::remove_output`].
    pub(crate) fn for_closing() -> Self {
        Self::enter()
    }

    /// For a capture on the driver `wanted`: with the device and its rate if it runs already.
    pub(crate) fn for_capture(wanted: Option<&str>) -> Result<(Self, Option<(Device, u32)>), AudioError> {
        let gate = Self::enter();
        let place = driver().place(wanted)?;
        Ok(match place {
            Place::Alone => (gate, None),
            Place::Beside(device, sample_rate) => (gate, Some((device, sample_rate))),
        })
    }

    /// Has the captures leave, unless an output runs.
    fn clear(&self) {
        let driver = driver();
        if !driver.outputs.is_empty() || driver.captures.is_empty() {
            return;
        }
        for capture in &driver.captures {
            capture.pulse.failure.store(TAKEN_BACK, Ordering::Relaxed);
        }
        let left = CHANGED.wait_timeout_while(driver, LEAVE_TIMEOUT, |d| !d.captures.is_empty());
        drop(left.unwrap_or_else(PoisonError::into_inner));
    }

    /// No output runs.
    pub(crate) fn is_first(&self) -> bool {
        driver().outputs.is_empty()
    }

    /// An output runs, which had the driver opened with its `inputs` unless it was already.
    pub(crate) fn add_output(&self, device: &Device, sample_rate: u32, inputs: bool) -> u64 {
        let inputs = inputs || driver().outputs.iter().any(|user| user.inputs);
        add(device, sample_rate, inputs, Arc::default(), |driver| &mut driver.outputs)
    }

    /// The output `key` is about to close: if it is the last, the captures leave first.
    pub(crate) fn remove_output(&self, key: u64) {
        driver().outputs.retain(|user| user.key != key);
        self.clear();
    }

    /// A capture runs on the driver, until the answer is dropped: after its stream.
    pub(crate) fn add_capture(&self, device: &Device, sample_rate: u32, pulse: Arc<Pulse>) -> Joined {
        Joined(add(device, sample_rate, true, pulse, |driver| &mut driver.captures))
    }
}

impl Drop for Gate {
    fn drop(&mut self) {
        driver().busy = false;
        CHANGED.notify_all();
    }
}

fn add(
    device: &Device,
    sample_rate: u32,
    inputs: bool,
    pulse: Arc<Pulse>,
    list: impl FnOnce(&mut Driver<Device>) -> &mut Vec<User<Device>>,
) -> u64 {
    let (id, name) = (device_id(device), describe(device).0);
    let mut driver = driver();
    driver.next += 1;
    let key = driver.next;
    list(&mut driver).push(User { key, id, name, device: device.clone(), sample_rate, inputs, pulse });
    key
}

/// A capture's place on the driver.
pub(crate) struct Joined(u64);

impl Drop for Joined {
    fn drop(&mut self) {
        driver().captures.retain(|user| user.key != self.0);
        CHANGED.notify_all();
    }
}

/// The device `id` if it is in use: with its driver loaded, cpal lists no driver that comes after another one.
pub(crate) fn in_use(id: &str) -> Option<Device> {
    let driver = driver();
    driver.outputs.iter().chain(&driver.captures).find(|user| user.id == id).map(|user| user.device.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn user(id: &str, inputs: bool) -> User<u8> {
        let (id, name) = (format!("asio:{id}"), id.to_owned());
        User { key: 1, id, name, device: 7, sample_rate: 44_100, inputs, pulse: Arc::default() }
    }

    fn place(driver: &Driver<u8>, wanted: Option<&str>) -> Result<Place<u8>, String> {
        driver.place(wanted).map_err(|e| e.to_string())
    }

    #[test]
    fn a_capture_never_stands_in_the_way_of_an_output() {
        let mut driver = Driver::<u8>::default();
        assert_eq!(place(&driver, None), Ok(Place::Alone));
        // Wanted but not running: the output comes first.
        driver.wanted = 1;
        assert!(matches!(driver.place(None), Err(AudioError::AsioOutputDown)));
        // Running without the inputs: joining would stop it.
        driver.outputs.push(user("Desk", false));
        assert!(matches!(driver.place(Some("asio:Desk")), Err(AudioError::AsioInputsClosed)));
        driver.outputs[0].inputs = true;
        for wanted in [None, Some("asio:Desk"), Some("desk")] {
            assert_eq!(place(&driver, wanted), Ok(Place::Beside(7, 44_100)));
        }
        assert!(
            matches!(driver.place(Some("asio:Other")), Err(AudioError::AsioOtherDriver(n)) if n == "Desk")
        );
    }

    #[test]
    fn captures_share_a_driver_without_an_output() {
        let mut driver = Driver::<u8>::default();
        driver.captures.push(user("Desk", true));
        assert_eq!(place(&driver, Some("asio:Desk")), Ok(Place::Beside(7, 44_100)));
        assert!(matches!(driver.place(Some("asio:Other")), Err(AudioError::AsioOtherDriver(_))));
    }

    #[test]
    fn asio_is_told_by_the_host_or_the_id() {
        assert!(is_meant(Some("asio"), None));
        assert!(is_meant(None, Some("asio:Desk")));
        assert!(!is_meant(Some("WASAPI"), Some("asio:Desk")));
        assert!(!is_meant(None, None));
    }
}
