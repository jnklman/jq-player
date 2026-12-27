//! What the owner's [`crate::Link`] and the threads behind it share.

use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use crate::Wake;
use crate::clock::{Stamp, micros};
use crate::state::State;

/// This side's clock.
pub(crate) enum Time {
    Real {
        epoch: Instant,
    },
    /// Given from outside: microseconds since `epoch`, and by how much and how fast (in millionths) this side's stamps
    /// are off.
    #[cfg_attr(not(any(test, feature = "sim")), expect(dead_code))]
    Given {
        epoch: Instant,
        now: Arc<AtomicI64>,
        offset: i64,
        drift: i64,
    },
}

impl Time {
    pub fn now(&self) -> Stamp {
        match self {
            Self::Real { .. } => self.stamp(Instant::now()),
            Self::Given { now, offset, drift, .. } => {
                let now = now.load(Ordering::Relaxed);
                Stamp(now + offset + now * drift / 1_000_000)
            }
        }
    }

    pub fn stamp(&self, at: Instant) -> Stamp {
        let since = |epoch: Instant| match at.checked_duration_since(epoch) {
            Some(later) => micros(later),
            None => -micros(epoch.saturating_duration_since(at)),
        };
        match self {
            Self::Real { epoch } => Stamp(since(*epoch)),
            Self::Given { epoch, offset, drift, .. } => {
                let since = since(*epoch);
                Stamp(since + offset + since * drift / 1_000_000)
            }
        }
    }

    /// `None` if no `Instant` can be that far off.
    pub fn instant(&self, stamp: Stamp) -> Option<Instant> {
        let (epoch, since) = match self {
            Self::Real { epoch } => (*epoch, stamp.0),
            Self::Given { epoch, offset, drift, .. } => {
                let since = stamp.0.checked_sub(*offset)?;
                (*epoch, (i128::from(since) * 1_000_000 / i128::from(1_000_000 + drift)) as i64)
            }
        };
        let distance = Duration::from_micros(since.unsigned_abs());
        if since >= 0 { epoch.checked_add(distance) } else { epoch.checked_sub(distance) }
    }
}

pub(crate) struct Shared<M, B> {
    state: Mutex<State<M, B>>,
    /// There is something to send, or the connection has come or gone.
    pub work: Condvar,
    /// The same for files.
    pub file_work: Condvar,
    pub time: Time,
    wake: Option<Wake>,
}

impl<M, B> Shared<M, B> {
    pub fn new(state: State<M, B>, time: Time, wake: Option<Wake>) -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(state),
            work: Condvar::new(),
            file_work: Condvar::new(),
            time,
            wake,
        })
    }

    /// Nobody holds it for long: neither files nor sockets are read or written, and no message is encoded meanwhile.
    pub fn lock(&self) -> MutexGuard<'_, State<M, B>> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Does something to the state and tells everybody whom it may concern.
    pub fn with<T>(&self, change: impl FnOnce(&mut State<M, B>) -> T) -> T {
        let mut state = self.lock();
        let before = state.told();
        let result = change(&mut state);
        let told = state.told() != before;
        drop(state);
        self.work.notify_all();
        self.file_work.notify_all();
        if let Some(wake) = self.wake.as_ref().filter(|_| told) {
            wake();
        }
        result
    }

    pub fn wait<'state>(
        condition: &Condvar,
        state: MutexGuard<'state, State<M, B>>,
        time: Duration,
    ) -> MutexGuard<'state, State<M, B>> {
        condition.wait_timeout(state, time).unwrap_or_else(PoisonError::into_inner).0
    }
}
