use std::sync::Arc;
use std::time::Duration;

use crate::arrange::{Arrangement, Piece};
use crate::stream::StreamData;

/// Stereo audio, interleaved L/R, at the engine's sample rate: fully
/// decoded in RAM, streamed from disk in chunks (long files), or another
/// buffer played as an [`Arrangement`] of its parts (whose frames are then
/// cue frames). Or no audio of its own at all, but a live input, or silence.
///
/// Buffers are shared with the audio thread via `Arc` and never mutated
/// after construction (a stream's chunks change, its identity does not).
pub struct AudioBuffer {
    sample_rate: u32,
    data: Data,
}

enum Data {
    Memory(Vec<f32>),
    Stream(Arc<StreamData>),
    Arranged(Arrangement),
    /// What comes from an input slot meanwhile, for so many frames.
    Live {
        slot: usize,
        frames: usize,
    },
    /// Nothing, for so many frames.
    Silent(usize),
}

impl std::fmt::Debug for AudioBuffer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let kind = match &self.data {
            Data::Memory(_) => "memory",
            Data::Stream(_) => "stream",
            Data::Arranged(_) => "arranged",
            Data::Live { .. } => "live",
            Data::Silent(_) => "silent",
        };
        write!(f, "AudioBuffer({kind}, {} frames @ {} Hz)", self.frames(), self.sample_rate)
    }
}

impl AudioBuffer {
    pub const CHANNELS: usize = 2;

    /// Frames of a live input or a silence without a duration: centuries. Few enough that a
    /// position is still exact as a floating point number.
    pub const ENDLESS: usize = usize::MAX >> 12;

    /// Wraps interleaved stereo samples. A trailing odd sample is dropped.
    pub fn from_interleaved_stereo(sample_rate: u32, mut samples: Vec<f32>) -> Self {
        samples.truncate(samples.len() - samples.len() % Self::CHANNELS);
        Self { sample_rate, data: Data::Memory(samples) }
    }

    /// A buffer whose chunks a reader thread loads into `stream`.
    pub fn streamed(sample_rate: u32, stream: Arc<StreamData>) -> Self {
        Self { sample_rate, data: Data::Stream(stream) }
    }

    /// `source` played as `pieces`, laid end to end; see [`Arrangement::new`]
    /// for how their fades are clamped. Control thread (allocates).
    pub fn arranged(source: Arc<AudioBuffer>, pieces: &[Piece]) -> Self {
        Self { sample_rate: source.sample_rate, data: Data::Arranged(Arrangement::new(source, pieces)) }
    }

    /// What the engine's input slot `slot` (see
    /// [`crate::Controller::connect_input`]) delivers while a voice plays this,
    /// for `frames` frames ([`AudioBuffer::ENDLESS`]: until it is stopped).
    ///
    /// It holds no audio: a frame here is only the time elapsed, and what a
    /// voice plays is always what comes in at that moment. So a pause holds the
    /// time and throws away what comes in meanwhile, a seek moves the time, and
    /// a start frame counts as elapsed already; the fades follow the time as
    /// they do in a file. Loops, marks, rate and pitch have no meaning and are
    /// left out ([`crate::VoiceParams`]); changing them later does nothing.
    /// While the slot is empty or its input dry, the voice is silent and goes
    /// on counting. Any number of voices can play one slot.
    pub fn live(sample_rate: u32, slot: usize, frames: usize) -> Self {
        Self { sample_rate, data: Data::Live { slot, frames: frames.min(Self::ENDLESS) } }
    }

    /// Silence of `frames` frames ([`AudioBuffer::ENDLESS`]: until it is stopped), for a voice that is there for its
    /// time alone, as for the timecode it sends. It is played as a file is.
    pub fn silent(sample_rate: u32, frames: usize) -> Self {
        Self { sample_rate, data: Data::Silent(frames.min(Self::ENDLESS)) }
    }

    /// The input slot this plays, if it is live.
    pub fn live_slot(&self) -> Option<usize> {
        match self.data {
            Data::Live { slot, .. } => Some(slot),
            _ => None,
        }
    }

    /// The stream a reader fills: this buffer's own, or for an arrangement
    /// that of its source (a voice on it then holds a position slot there,
    /// reports cue frames and gives the slot the arrangement's route);
    /// `None` in memory, live and silent.
    pub fn stream(&self) -> Option<&Arc<StreamData>> {
        match &self.data {
            Data::Stream(s) => Some(s),
            Data::Arranged(a) => a.source().stream(),
            Data::Memory(_) | Data::Live { .. } | Data::Silent(_) => None,
        }
    }

    /// The arrangement this buffer plays, if it is one.
    pub fn arrangement(&self) -> Option<&Arrangement> {
        match &self.data {
            Data::Arranged(a) => Some(a),
            _ => None,
        }
    }

    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    pub fn frames(&self) -> usize {
        match &self.data {
            Data::Memory(s) => s.len() / Self::CHANNELS,
            Data::Stream(s) => s.frames(),
            Data::Arranged(a) => a.frames(),
            Data::Live { frames, .. } | Data::Silent(frames) => *frames,
        }
    }

    pub fn duration(&self) -> Duration {
        Duration::from_secs_f64(self.frames() as f64 / self.sample_rate as f64)
    }

    /// The decoded samples; empty for all but a buffer in memory.
    pub fn samples(&self) -> &[f32] {
        match &self.data {
            Data::Memory(s) => s,
            Data::Stream(_) | Data::Arranged(_) | Data::Live { .. } | Data::Silent(_) => &[],
        }
    }

    /// Returns the (left, right) pair of `frame`. Panics if out of range in
    /// memory; a streamed buffer gives silence where nothing is loaded, an
    /// arranged one out of range, a live or silent one always.
    #[inline]
    pub fn frame(&self, frame: usize) -> (f32, f32) {
        match &self.data {
            Data::Memory(s) => {
                let i = frame * Self::CHANNELS;
                (s[i], s[i + 1])
            }
            Data::Stream(s) => s.frame(frame),
            Data::Arranged(a) => a.frame(frame),
            Data::Live { .. } | Data::Silent(_) => (0.0, 0.0),
        }
    }

    /// Lets a stream's reader follow the voice in `slot` (an arrangement
    /// reports the cue frame to its source's stream, whose reader follows
    /// the slot's route); no-op in memory.
    #[inline]
    pub fn report_position(&self, slot: usize, frame: usize) {
        match &self.data {
            Data::Stream(s) => s.report_position(slot, frame),
            Data::Arranged(a) => a.source().report_position(slot, frame),
            Data::Memory(_) | Data::Live { .. } | Data::Silent(_) => {}
        }
    }

    /// True if playback can start at `frame` without waiting for the disk.
    pub fn is_ready_at(&self, frame: usize) -> bool {
        match &self.data {
            Data::Memory(_) | Data::Live { .. } | Data::Silent(_) => true,
            Data::Stream(s) => s.is_ready_at(frame),
            Data::Arranged(a) => a.is_ready_at(frame),
        }
    }
}

impl Drop for AudioBuffer {
    fn drop(&mut self) {
        // The reader thread ends and frees the chunks; never on the audio
        // thread, which hands its buffers back via `Event::Finished`. An
        // arrangement only lets go of its source, whose own drop stops it.
        if let Data::Stream(s) = &self.data {
            s.stop();
        }
    }
}
