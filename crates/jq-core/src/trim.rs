//! Gives the memory of sounds no longer held back to the system. glibc keeps freed memory for later use unless it lies
//! at the very end of its heap, so the program would go on holding as much as it ever needed at once, also after the
//! preload limit was lowered. Elsewhere the system's allocator gives large blocks back by itself, and this does nothing.

use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::Duration;

/// How long nothing more must be freed before memory is given back: a show that frees as it plays is trimmed once it
/// settles, not after every cue, and seldom right as a cue is started.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
const QUIET: Duration = Duration::from_secs(1);

/// The memory of a sound is freed (or about to be, by the caller): it is given back to the system once nothing more was
/// freed for a while, on a thread of its own.
pub fn soon() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        use std::sync::OnceLock;
        use std::sync::mpsc::{self, Sender};

        static TRIMMER: OnceLock<Option<Sender<()>>> = OnceLock::new();
        let trimmer = TRIMMER.get_or_init(|| {
            let (sender, signals) = mpsc::channel();
            let thread = std::thread::Builder::new().name("jq-trim".into());
            thread.spawn(move || run(&signals, QUIET, trim)).ok().map(|_| sender)
        });
        if let Some(sender) = trimmer {
            let _ = sender.send(());
        }
    }
}

/// Gives the free pages of all of glibc's heaps back to the system.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
fn trim() {
    // SAFETY: takes no pointers and leaves every allocation as it is.
    unsafe { libc::malloc_trim(0) };
}

/// Calls `trim` each time signals were followed by `quiet` without one; ends with the channel.
#[cfg_attr(not(all(target_os = "linux", target_env = "gnu")), allow(dead_code))]
fn run(signals: &Receiver<()>, quiet: Duration, mut trim: impl FnMut()) {
    while signals.recv().is_ok() {
        loop {
            match signals.recv_timeout(quiet) {
                Ok(()) => {}
                Err(RecvTimeoutError::Timeout) => break,
                Err(RecvTimeoutError::Disconnected) => return,
            }
        }
        trim();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::Instant;

    #[test]
    fn signals_close_together_trim_once_when_they_stop() {
        // Well above what a busy computer keeps a thread waiting.
        const QUIET: Duration = Duration::from_millis(300);
        const PATIENCE: Duration = Duration::from_secs(10);
        let (sender, signals) = mpsc::channel();
        let (trimmed, trims) = mpsc::channel();
        let thread = std::thread::spawn(move || {
            run(&signals, QUIET, || trimmed.send(Instant::now()).unwrap());
        });
        let mut last = Instant::now();
        for _ in 0..5 {
            std::thread::sleep(Duration::from_millis(10));
            last = Instant::now();
            sender.send(()).unwrap();
        }
        assert!(trims.recv_timeout(PATIENCE).unwrap() >= last + QUIET, "not before it was quiet");
        last = Instant::now();
        sender.send(()).unwrap();
        assert!(trims.recv_timeout(PATIENCE).unwrap() >= last + QUIET, "one trim per burst");
        drop(sender);
        thread.join().unwrap();
        assert!(trims.recv().is_err(), "no other trim");
    }

    /// Whatever platform, a signal must never fail or block.
    #[test]
    fn a_signal_returns_at_once() {
        let start = Instant::now();
        soon();
        soon();
        assert!(start.elapsed() < Duration::from_millis(100));
    }
}
