//! Where the mixer is, and the thread that runs it while no device does.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use jq_engine::Mixer;

use crate::lock;

/// The mixer, wherever it runs: a stream callback or the null thread lends
/// it, and dropping them (with the stream or thread) puts it back home.
pub(super) type Home = Arc<Mutex<Option<Mixer>>>;

pub(super) struct Lent {
    pub(super) mixer: Option<Mixer>,
    pub(super) home: Home,
}

impl Lent {
    pub(super) fn take(home: &Home) -> Option<Self> {
        let mixer = lock(home).take()?;
        Some(Self { mixer: Some(mixer), home: home.clone() })
    }

    pub(super) fn process(&mut self, out: &mut [f32]) {
        if let Some(mixer) = &mut self.mixer {
            mixer.process(out);
        }
    }
}

impl Drop for Lent {
    // Runs when the stream is torn down, never inside a callback.
    fn drop(&mut self) {
        if let Some(mixer) = self.mixer.take() {
            *lock(&self.home) = Some(mixer);
        }
    }
}

/// Longest the null output may fall behind before it gives up catching up.
const MAX_LAG: Duration = Duration::from_millis(100);

/// The deadline after the block that was due at `next`. Short delays are
/// made up for; after a stall (suspend/resume, a stopped process) the clock
/// restarts at `now`, so cues do not race through the time that was lost.
fn pace(next: Instant, now: Instant, block: Duration) -> Instant {
    let next = next + block;
    if now.saturating_duration_since(next) > MAX_LAG { now + block } else { next }
}

/// Runs the mixer at real-time pace into nowhere.
pub(super) struct NullThread {
    pub(super) stop: Arc<AtomicBool>,
    pub(super) handle: Option<JoinHandle<()>>,
}

impl NullThread {
    pub(super) fn start(mut lent: Lent, sample_rate: u32, channels: u16) -> Self {
        const BLOCK: usize = 480;
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let handle = std::thread::Builder::new()
            .name("jq-null-output".into())
            .spawn(move || {
                let mut buf = vec![0.0f32; BLOCK * channels as usize];
                let block = Duration::from_secs_f64(BLOCK as f64 / sample_rate as f64);
                let mut next = Instant::now();
                while !flag.load(Ordering::Relaxed) {
                    lent.process(&mut buf);
                    next = pace(next, Instant::now(), block);
                    std::thread::sleep(next.saturating_duration_since(Instant::now()));
                }
            })
            .expect("spawn null output thread");
        Self { stop, handle: Some(handle) }
    }

    /// Runs the callback of a device at real-time pace into `sink`.
    #[cfg(any(test, feature = "sim"))]
    pub(super) fn start_into(
        mut player: super::stream::Player,
        sample_rate: u32,
        channels: u16,
        mut sink: impl FnMut(&[f32]) + Send + 'static,
    ) -> Self {
        const BLOCK: usize = 480;
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let handle = std::thread::Builder::new()
            .name("jq-sink-output".into())
            .spawn(move || {
                let mut buf = vec![0.0f32; BLOCK * channels as usize];
                let block = Duration::from_secs_f64(BLOCK as f64 / sample_rate as f64);
                let mut next = Instant::now();
                while !flag.load(Ordering::Relaxed) {
                    player.fill(&mut buf);
                    sink(&buf);
                    next = pace(next, Instant::now(), block);
                    std::thread::sleep(next.saturating_duration_since(Instant::now()));
                }
            })
            .expect("spawn sink output thread");
        Self { stop, handle: Some(handle) }
    }
}

impl Drop for NullThread {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use jq_engine::EngineConfig;

    use super::*;

    #[test]
    fn mixer_comes_home_from_the_null_thread() {
        let (_controller, mixer) = jq_engine::engine(EngineConfig::new(48_000, 2));
        let home = Home::new(Mutex::new(Some(mixer)));
        for _ in 0..2 {
            let lent = Lent::take(&home).expect("mixer at home");
            assert!(Lent::take(&home).is_none());
            drop(NullThread::start(lent, 48_000, 2));
            assert!(home.lock().unwrap().is_some());
        }
    }

    #[test]
    fn null_output_pace_resyncs_after_a_stall() {
        let block = Duration::from_millis(10);
        let t0 = Instant::now();
        // On time and slightly late: the deadline just advances.
        assert_eq!(pace(t0, t0, block), t0 + block);
        assert_eq!(pace(t0, t0 + MAX_LAG / 2, block), t0 + block);
        // After a long stall the clock restarts instead of catching up.
        let now = t0 + Duration::from_secs(30);
        assert_eq!(pace(t0, now, block), now + block);
    }
}
