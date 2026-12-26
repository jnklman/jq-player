//! What goes into an effect and what comes out of it, copied for whoever shows it: a queue the audio thread writes whole
//! blocks into. A block there is no room for is left out, so nothing ever waits for the reader; and an effect nobody looks
//! at has none.
//!
//! The control thread makes a tap and frees it again: with the chain it ends in, or by [`crate::Event::TapClosed`].

use std::sync::{Arc, Weak};

use rtrb::{Consumer, Producer};

use crate::bus::Frame;
use crate::memory::queue;

/// A frame at an effect.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct TapFrame {
    /// What goes in, and what comes out. The same while the effect is off.
    pub before: [f32; 2],
    pub after: [f32; 2],
    /// The most a compressor, limiter or gate took away in the block this frame is of, in dB; 0 for any other effect.
    pub reduction_db: f32,
    /// The loudest on each side in that block of what the detector of a compressor or gate goes by; `None` if that is what goes
    /// in, and for any other effect.
    pub heard: Option<[f32; 2]>,
}

/// What an effect that acts by level did in a block, as in [`TapFrame`].
#[derive(Clone, Copy, Default)]
pub(super) struct Acted {
    pub(super) reduction_db: f32,
    pub(super) heard: Option<[f32; 2]>,
}

pub(crate) struct Tap {
    frames: Producer<TapFrame>,
    /// For [`TapHandle`]; freed with the tap.
    _open: Arc<()>,
}

/// Tells what has become of the two ends of a tap.
#[derive(Clone, Debug)]
pub struct TapHandle {
    tap: Weak<()>,
    reader: Weak<()>,
}

impl TapHandle {
    /// The tap is still somewhere in the engine.
    pub fn is_open(&self) -> bool {
        self.tap.strong_count() > 0
    }

    /// Its reader is still there.
    pub fn is_read(&self) -> bool {
        self.reader.strong_count() > 0
    }
}

impl std::fmt::Debug for Tap {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Tap")
    }
}

/// A tap no longer in use, on its way to be freed.
#[derive(Debug)]
pub struct ClosedTap(#[expect(dead_code, reason = "it is only there to be dropped")] pub(crate) Box<Tap>);

/// The other end of a tap ([`crate::Controller::tap_effect`]). Dropping it is enough for the audio thread to write no
/// more.
pub struct TapReader {
    frames: Consumer<TapFrame>,
    sample_rate: u32,
    handle: TapHandle,
    /// For [`TapHandle`]; freed with the reader.
    _reads: Arc<()>,
}

impl TapReader {
    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    pub fn handle(&self) -> TapHandle {
        self.handle.clone()
    }

    /// Gives what has come since the last call, oldest first, in one or two pieces.
    pub fn read(&mut self, mut each: impl FnMut(&[TapFrame])) {
        if let Ok(chunk) = self.frames.read_chunk(self.frames.slots()) {
            let (first, second) = chunk.as_slices();
            each(first);
            each(second);
            chunk.commit_all();
        }
    }

    /// Nothing more will come: the effect or its voice is gone, or the tap was taken away.
    pub fn is_closed(&self) -> bool {
        // (In this order: what is written before the end is still there after it.)
        self.frames.is_abandoned() && self.frames.is_empty()
    }
}

/// A tap with room for half a second.
pub(crate) fn tap(sample_rate: u32) -> (Box<Tap>, TapReader) {
    let (writer, frames) = queue((sample_rate / 2).max(1) as usize);
    let (open, reads) = (Arc::new(()), Arc::new(()));
    let handle = TapHandle { tap: Arc::downgrade(&open), reader: Arc::downgrade(&reads) };
    let reader = TapReader { frames, sample_rate, handle, _reads: reads };
    (Box::new(Tap { frames: writer, _open: open }), reader)
}

impl Tap {
    /// Lets `run` work on `frames` and notes them before and after, with what it says it did.
    pub(super) fn around(&mut self, frames: &mut [Frame], run: impl FnOnce(&mut [Frame]) -> Acted) {
        let chunk =
            if self.frames.is_abandoned() { None } else { self.frames.write_chunk(frames.len()).ok() };
        let Some(mut chunk) = chunk else {
            run(frames);
            return;
        };
        let (first, second) = chunk.as_mut_slices();
        for (noted, frame) in first.iter_mut().chain(&mut *second).zip(frames.iter()) {
            noted.before = *frame;
        }
        let Acted { reduction_db, heard } = run(frames);
        for (noted, frame) in first.iter_mut().chain(second).zip(frames.iter()) {
            (noted.after, noted.reduction_db, noted.heard) = (*frame, reduction_db, heard);
        }
        chunk.commit_all();
    }
}
