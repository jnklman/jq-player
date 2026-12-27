//! Hearing the pilot tone of another computer: a [`Detector`] for samples as they come, and the thread that feeds it from a
//! capture ([`Ear`]).
//!
//! Each part has a frequency of its own, so that a computer that hears itself by a wrong connection notices. Both lie in the
//! middle of the audible range, which transformers, converters at any rate and level detectors pass alike, far from where a
//! filter at either end begins. They are between two notes and between the harmonics of 50 and 60 Hz mains, no round
//! number that a test tone or an oscillator of a desk would have, and neither a harmonic of the other. A third apart, they are
//! told apart by far even in a short piece of the signal.

use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use jq_engine::InputReader;

use crate::lock;

mod detector;

pub use detector::Detector;

/// The pilot tone of the primary, in Hz.
pub const PRIMARY_TONE: f64 = 2_563.0;
/// That of the backup.
pub const BACKUP_TONE: f64 = 3_229.0;

/// How often what has come in is looked at.
const LISTEN: Duration = Duration::from_millis(30);
/// So long without any samples the input itself is in question, not what it hears.
const DRY: Duration = Duration::from_millis(300);

/// Whether one tone is heard.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Sense {
    /// It has not been heard steadily yet, or something louder covers where it was.
    #[default]
    Never,
    Heard,
    /// It was, and is not any more.
    Gone,
}

/// What is heard on an input.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Heard {
    /// The tone listened for, ...
    pub other: Sense,
    /// ... and this computer's own.
    pub own: Sense,
    /// Peak of the one listened for in dBFS, or else of the own one, while it is heard.
    pub level_db: Option<f64>,
    /// Nothing but digital silence comes in.
    pub blank: bool,
}

/// Listens to an input on a thread of its own, until it is dropped.
pub struct Ear {
    readers: Sender<InputReader>,
    heard: Arc<Mutex<Heard>>,
}

impl Ear {
    /// For the tone at `other` Hz, noticing the one at `own` as well. Without an input it hears nothing.
    pub fn new(other: f64, own: f64) -> Self {
        let (readers, came) = channel();
        let heard = Arc::<Mutex<Heard>>::default();
        let tells = heard.clone();
        // (Without a thread it never hears anything.)
        let _ = std::thread::Builder::new()
            .name("jq-pilot-tone".into())
            .spawn(move || listen(&came, &tells, |rate| Detector::new(rate, other, own)));
        Self { readers, heard }
    }

    /// Listens to this input from now on. What was heard before does not count: a source opened anew may be another one.
    pub fn connect(&self, reader: InputReader) {
        let _ = self.readers.send(reader);
    }

    /// (With one that has just gone it may be up to a third of a second old.)
    pub fn heard(&self) -> Heard {
        *lock(&self.heard)
    }
}

fn listen(readers: &Receiver<InputReader>, tells: &Mutex<Heard>, detector: impl Fn(u32) -> Detector) {
    let mut input: Option<(InputReader, Detector, Instant)> = None;
    let mut frames = Vec::new();
    loop {
        match readers.recv_timeout(LISTEN) {
            Ok(reader) => {
                let detector = detector(reader.settings().sample_rate);
                input = Some((reader, detector, Instant::now()));
                *lock(tells) = Heard::default();
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
        let Some((reader, listens, since)) = &mut input else { continue };
        frames.clear();
        if reader.read(&mut frames) {
            listens.interrupt();
        }
        if !frames.is_empty() {
            *since = Instant::now();
            listens.push(frames.iter().map(|[left, _]| *left));
        } else if since.elapsed() >= DRY {
            // (It begins anew each time, until there is something.)
            *listens = detector(reader.settings().sample_rate);
            *since = Instant::now();
        }
        *lock(tells) = listens.heard();
    }
}

#[cfg(test)]
mod tests {
    use jq_engine::{InputSettings, input_queue};

    use super::*;

    const PATIENCE: Duration = Duration::from_secs(10);

    #[test]
    fn the_ear_hears_a_connected_input_and_begins_anew_with_another() {
        let ear = Ear::new(PRIMARY_TONE, BACKUP_TONE);
        assert_eq!(ear.heard(), Heard::default());
        let connect = || {
            let (writer, reader) = input_queue(InputSettings::new(48_000, 4_800));
            ear.connect(reader);
            writer
        };
        let mut writer = connect();
        let mut at = 0u32;
        let mut push = |writer: &mut jq_engine::InputWriter| {
            let sine =
                |i: u32| (f64::from(i) * PRIMARY_TONE / 48_000.0 * std::f64::consts::TAU).sin() as f32 * 0.1;
            let frames: Vec<[f32; 2]> = (at..at + 4_800).map(|i| [sine(i); 2]).collect();
            at += 4_800;
            // (Faster than real time.)
            while writer.push_frames(frames.iter().copied()) > 0 {
                std::thread::sleep(Duration::from_millis(5));
            }
            std::thread::sleep(Duration::from_millis(40));
        };
        let start = Instant::now();
        while ear.heard().other != Sense::Heard {
            push(&mut writer);
            assert!(start.elapsed() < PATIENCE);
        }
        assert!((ear.heard().level_db.unwrap() + 20.0).abs() < 0.5);
        // It delivers nothing any more: nothing is known, rather than that the tone is gone.
        while ear.heard() != Heard::default() {
            std::thread::sleep(Duration::from_millis(5));
            assert_ne!(ear.heard().other, Sense::Gone);
            assert!(start.elapsed() < PATIENCE);
        }
        let mut writer = connect();
        while ear.heard().other != Sense::Heard {
            push(&mut writer);
            assert!(start.elapsed() < 2 * PATIENCE);
        }
    }
}
