//! Whether a stream still plays or records: what its callbacks tell the thread that looks after it, for outputs and
//! captures alike.

use std::sync::Arc;
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use jq_i18n::Detail;

/// How often the supervisor looks at the stream.
pub(crate) const CHECK_INTERVAL: Duration = Duration::from_millis(50);

/// A stream whose callback has not run for this long counts as lost (the
/// largest callback buffer lasts under 200 ms).
const STALL: Duration = Duration::from_secs(1);

/// A stream that has not called back at all after this long never will.
const START_TIMEOUT: Duration = Duration::from_secs(10);

/// Pause between attempts to open a lost device again.
pub(crate) const RETRY_INTERVAL: Duration = Duration::from_secs(1);

/// What a stream's callbacks tell the supervisor; atomics only.
#[derive(Default)]
pub(crate) struct Pulse {
    /// Data callbacks so far.
    pub(crate) beats: AtomicU64,
    /// Fatal error seen, see [`failure_code`]; 0 while fine.
    pub(crate) failure: AtomicU8,
}

/// Codes beyond those of [`failure_code`]: the system's default device is another one now, ...
pub(crate) const DEFAULT_CHANGED: u8 = 4;

/// ... the system denies access to an input (see [`is_denied`]), ...
pub(crate) const INPUT_DENIED: u8 = 5;

/// ... an output needs the ASIO driver a capture is on.
pub(crate) const TAKEN_BACK: u8 = 6;

/// Errors after which a stream plays no more and must be built again.
pub(crate) fn failure_code(kind: cpal::ErrorKind) -> u8 {
    match kind {
        cpal::ErrorKind::DeviceNotAvailable => 1,
        cpal::ErrorKind::StreamInvalidated => 2,
        cpal::ErrorKind::HostUnavailable => 3,
        _ => 0,
    }
}

/// Whether the system denies access, as with the microphone switched off in the privacy settings. For WASAPI cpal has no
/// kind for that, but its text ends with the system's code (E_ACCESSDENIED).
pub(crate) fn is_denied(err: &cpal::Error) -> bool {
    err.kind() == cpal::ErrorKind::PermissionDenied
        || (cfg!(windows) && err.to_string().contains("(os error -2147024891)"))
}

pub(crate) fn failure_detail(code: u8) -> Detail {
    match code {
        1 => Detail::AudioDeviceGone,
        2 => Detail::AudioStreamInvalidated,
        3 => Detail::AudioHostLost,
        DEFAULT_CHANGED => Detail::AudioDefaultChanged,
        INPUT_DENIED => Detail::AudioInputDenied,
        _ => Detail::AudioNoData,
    }
}

/// What the supervisor last saw of a stream.
pub(crate) struct Watch {
    pulse: Arc<Pulse>,
    beats: u64,
    since: Instant,
}

impl Watch {
    pub(crate) fn new(pulse: Arc<Pulse>, now: Instant) -> Self {
        Self { pulse, beats: 0, since: now }
    }

    /// Why the stream no longer plays, if it does not. Stalled callbacks
    /// count once it has played; before that, as some devices take long to
    /// start, only after [`START_TIMEOUT`]. The answer is a [`failure_code`].
    pub(crate) fn failure(&mut self, now: Instant) -> Option<u8> {
        let code = self.pulse.failure.load(Ordering::Relaxed);
        if code != 0 {
            return Some(code);
        }
        let beats = self.pulse.beats.load(Ordering::Relaxed);
        let limit = if beats > 0 { STALL } else { START_TIMEOUT };
        if beats != self.beats {
            (self.beats, self.since) = (beats, now);
        } else if now.duration_since(self.since) > limit {
            return Some(0);
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn watch_reports_errors_and_stalls() {
        let t0 = Instant::now();
        let pulse = Arc::new(Pulse::default());
        let mut watch = Watch::new(pulse.clone(), t0);
        // Not started yet: no stall until the start timeout.
        assert_eq!(watch.failure(t0 + STALL * 5), None);
        assert_eq!(Watch::new(pulse.clone(), t0).failure(t0 + START_TIMEOUT * 2), Some(0));
        pulse.beats.store(1, Ordering::Relaxed);
        assert_eq!(watch.failure(t0 + STALL * 5), None);
        assert_eq!(watch.failure(t0 + STALL * 5 + STALL / 2), None);
        assert_eq!(watch.failure(t0 + STALL * 7), Some(0));
        pulse.beats.store(2, Ordering::Relaxed);
        assert_eq!(watch.failure(t0 + STALL * 7), None);

        assert_eq!(failure_code(cpal::ErrorKind::Xrun), 0);
        let code = failure_code(cpal::ErrorKind::StreamInvalidated);
        pulse.failure.store(code, Ordering::Relaxed);
        assert_eq!(watch.failure(t0 + STALL * 7), Some(code));
    }
}
