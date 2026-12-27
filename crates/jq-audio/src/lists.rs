//! Tells when the lists of devices and programs may have changed, for views that show them: [`ListWatch`].
//!
//! It only counts. Reading a list again is up to the view, as that is slow and only of use while it is seen.
//!
//! **Devices**: of WASAPI by its notifications (`com.rs`), of PipeWire by its registry. The other hosts are not
//! followed: ASIO tells nothing, and listing it loads the drivers, which must never happen by itself; of ALSA, JACK and
//! PulseAudio cpal passes nothing on.
//!
//! **Programs**: on Linux by the same registry. On Windows each output would have to be asked for its sessions, and each
//! session for its end, so there it is simply time to look again every [`PROGRAMS_AGE`].

#[cfg(target_os = "linux")]
use std::sync::Arc;
#[cfg(target_os = "linux")]
use std::sync::atomic::{AtomicU64, Ordering};
#[cfg(windows)]
use std::time::{Duration, Instant};

/// How old the list of programs may get.
#[cfg(windows)]
const PROGRAMS_AGE: Duration = Duration::from_secs(2);

/// Follows the devices and programs for as long as it is there. Making and dropping it waits for nothing.
pub struct ListWatch {
    #[cfg(windows)]
    began: Instant,
    /// The changes there had been before.
    #[cfg(windows)]
    before: u64,
    #[cfg(target_os = "linux")]
    counts: Arc<Counts>,
}

/// What the thread that follows PipeWire has counted.
#[cfg(target_os = "linux")]
#[derive(Default)]
struct Counts {
    devices: AtomicU64,
    programs: AtomicU64,
}

impl ListWatch {
    #[allow(clippy::new_without_default, reason = "it starts something")]
    pub fn new() -> Self {
        Self {
            #[cfg(windows)]
            began: Instant::now(),
            #[cfg(windows)]
            before: crate::com::list_changes(),
            #[cfg(target_os = "linux")]
            counts: follow(),
        }
    }

    /// Goes up when the devices of `host`, inputs or outputs, may have changed. `None`: it does not tell, so its list has
    /// to be asked for by hand.
    pub fn devices(&self, host: &str) -> Option<u64> {
        #[cfg(windows)]
        return (host == "WASAPI").then(|| crate::com::list_changes() - self.before);
        #[cfg(target_os = "linux")]
        return (host == "PipeWire").then(|| self.counts.devices.load(Ordering::Relaxed));
        #[cfg(not(any(windows, target_os = "linux")))]
        {
            let _ = host;
            None
        }
    }

    /// Goes up when the programs may have changed; never where they cannot be captured.
    pub fn programs(&self) -> u64 {
        #[cfg(windows)]
        return self.began.elapsed().as_secs() / PROGRAMS_AGE.as_secs();
        #[cfg(target_os = "linux")]
        return self.counts.programs.load(Ordering::Relaxed);
        #[cfg(not(any(windows, target_os = "linux")))]
        0
    }
}

/// Starts the thread that follows PipeWire, until the counts are let go of. What it finds first counts as a change, as
/// the lists may have been read before; so does what is different once the server is back.
#[cfg(target_os = "linux")]
fn follow() -> Arc<Counts> {
    use std::time::Duration;

    /// Between two attempts to reach the server.
    const RETRY: Duration = Duration::from_secs(2);

    /// Counts if `now` is not what was there last.
    fn compare<T: PartialEq>(last: &mut Option<T>, now: T, count: &AtomicU64) {
        if last.as_ref() != Some(&now) {
            *last = Some(now);
            count.fetch_add(1, Ordering::Relaxed);
        }
    }

    let counts = Arc::new(Counts::default());
    let held = Arc::downgrade(&counts);
    // (Without the thread nothing is followed, and the lists are asked for by hand.)
    let _ = std::thread::Builder::new().name("jq-lists".into()).spawn(move || {
        let (mut devices, mut programs) = (None, None);
        while held.strong_count() > 0 {
            crate::capture::follow_graph(|now_devices, now_programs| {
                let Some(counts) = held.upgrade() else { return false };
                compare(&mut devices, now_devices, &counts.devices);
                compare(&mut programs, now_programs, &counts.programs);
                true
            });
            if held.strong_count() > 0 {
                std::thread::sleep(RETRY);
            }
        }
    });
    counts
}

#[cfg(all(test, windows))]
mod tests {
    use super::ListWatch;

    #[test]
    fn only_hosts_that_tell_are_followed() {
        let watch = ListWatch::new();
        assert!(watch.devices("WASAPI").is_some());
        assert_eq!(watch.devices("ASIO"), None, "listing it loads drivers");
    }
}
