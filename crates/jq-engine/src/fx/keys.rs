//! What effects hear of the busses ([`Key::Bus`](super::Key)): each bus as it leaves, exactly [`BLOCK_FRAMES`] late, as
//! with the duck slots. So neither the order of the busses nor the length of a callback matters, and busses may be
//! keyed by each other or by themselves. A bus nobody listens to is not noted.

use crate::bits;
use crate::bus::{BLOCK_FRAMES, Frame, MAX_BUSSES};
use crate::memory::filled;
use crate::voice::sane_sample;

/// What is read lies one block before what is written, and neither is longer than that.
const RING: usize = BLOCK_FRAMES * 2;

pub(crate) struct Keys {
    /// [`RING`] frames for each bus, one after the other.
    noted: Box<[Frame]>,
    /// Where in the rings the current block begins.
    at: usize,
    /// A bit for each bus that is listened to.
    used: u64,
}

impl Keys {
    pub(crate) fn new() -> Self {
        Self { noted: filled([0.0; 2], RING * MAX_BUSSES).into(), at: 0, used: 0 }
    }

    fn ring(&mut self, slot: usize) -> &mut [Frame] {
        &mut self.noted[slot * RING..][..RING]
    }

    /// The busses listened to from now on. One nobody has listened to before begins with silence.
    pub(crate) fn listen_to(&mut self, slots: u64) {
        for slot in bits(slots & !self.used) {
            self.ring(slot).fill([0.0; 2]);
        }
        self.used = slots;
    }

    /// What there is to hear in the current block.
    pub(crate) fn now(&self) -> KeyAt<'_> {
        KeyAt { keys: Some(self), from: 0 }
    }

    /// Notes a block of `frames`: what each bus gives, `None` if that is nothing.
    pub(crate) fn finish_block<'a>(&mut self, frames: usize, bus: impl Fn(usize) -> Option<&'a [Frame]>) {
        for slot in bits(self.used) {
            let at = self.at;
            let given = bus(slot).unwrap_or_default();
            let (end, begin) = self.ring(slot).split_at_mut(at);
            let ring = begin.iter_mut().chain(end).take(frames);
            let given = given.iter().map(|frame| frame.map(sane_sample)).chain(std::iter::repeat([0.0; 2]));
            ring.zip(given).for_each(|(noted, frame)| *noted = frame);
        }
        self.at = (self.at + frames) % RING;
    }
}

/// What can be heard of the busses from some frame of the current block on.
#[derive(Clone, Copy)]
pub(crate) struct KeyAt<'a> {
    keys: Option<&'a Keys>,
    from: usize,
}

impl KeyAt<'_> {
    /// All busses are silent.
    pub(crate) const NONE: Self = Self { keys: None, from: 0 };

    #[must_use]
    pub(crate) fn from(self, frames: usize) -> Self {
        Self { from: self.from + frames, ..self }
    }

    /// Fills `heard` with what the bus in `slot` gave; with silence if there is none or it is not listened to.
    pub(super) fn read(&self, slot: usize, heard: &mut [Frame]) {
        let Some(keys) = self.keys.filter(|keys| slot < MAX_BUSSES && keys.used & 1 << slot != 0) else {
            heard.fill([0.0; 2]);
            return;
        };
        let ring = &keys.noted[slot * RING..][..RING];
        let (end, begin) = ring.split_at((keys.at + BLOCK_FRAMES + self.from) % RING);
        heard.iter_mut().zip(begin.iter().chain(end)).for_each(|(heard, frame)| *heard = *frame);
    }
}
