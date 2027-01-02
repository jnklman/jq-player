//! Shared state of a streamed buffer: the file split into chunks, of which a
//! reader thread (in `jq-media`) keeps loaded what playback needs next.
//!
//! The audio thread only loads chunk pointers and stores positions; it never
//! allocates, locks or frees. The reader frees an evicted chunk only after a
//! grace period ([`GRACE`]), long after any audio callback that could still
//! be reading it has returned.
//!
//! The reader follows positions only while a voice holds a slot; otherwise
//! nothing it must load can change without the control thread saying so
//! ([`StreamData::wait_for_change`]), so an idle stream costs nothing.
//!
//! A voice on an arrangement of the file reports *cue* frames; the control
//! thread gives its slot a [`Route`] (the arrangement's pieces as file
//! ranges in cue order), along which the reader looks ahead.

use std::ops::Range;
use std::ptr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

/// Frames per chunk (about 1.4 s at 48 kHz).
pub const CHUNK_FRAMES: usize = 1 << 16;
/// How long an evicted chunk stays alive before it is freed.
pub const GRACE: Duration = Duration::from_secs(2);
/// Voices that can report their position per buffer; more voices on one
/// buffer play, but the reader does not follow them.
pub(crate) const POSITION_SLOTS: usize = 16;
/// Marks a free position slot.
pub const NO_POSITION: usize = usize::MAX;

type Chunk = Vec<f32>;

pub struct StreamData {
    /// Total frames; an estimate from the file header until the reader finds the end.
    frames: AtomicUsize,
    /// Frames per chunk as a power of two ([`CHUNK_FRAMES`] but in tests).
    chunk_shift: u32,
    chunks: Box<[AtomicPtr<Chunk>]>,
    /// Positions of the voices playing this buffer, by slot.
    positions: [AtomicUsize; POSITION_SLOTS],
    /// Voice id holding each slot; 0 = free. Claimed and released by the
    /// control thread, so two voices never share a slot.
    owners: [AtomicU64; POSITION_SLOTS],
    /// Frame ranges that must stay loaded (loop and vamp regions), by slot.
    /// Only the control and reader threads touch this.
    pins: Mutex<[Vec<Range<usize>>; POSITION_SLOTS]>,
    /// The route of a slot whose voice plays an arrangement (its positions
    /// are then cue frames). Only the control and reader threads touch this.
    routes: Mutex<[Option<Arc<Route>>; POSITION_SLOTS]>,
    /// Frames to keep ready while nothing plays there (the start points of
    /// the cues that may come next), so GO starts at once.
    /// Only the control and reader threads touch this.
    hints: Mutex<Vec<usize>>,
    /// Frames played as silence because their chunk was not loaded.
    underruns: AtomicU64,
    stop: AtomicBool,
    /// Counts the control thread's changes of slots, pins, hints and stop,
    /// so an idle reader can sleep until the next one. Never touched by the
    /// audio thread.
    changes: Mutex<u64>,
    changed: Condvar,
}

impl StreamData {
    pub fn new(frames: usize) -> Self {
        Self::with_chunk_frames(frames, CHUNK_FRAMES)
    }

    /// A stream in chunks of `chunk_frames` (rounded up to a power of two),
    /// so tests can run short files over many chunks.
    pub fn with_chunk_frames(frames: usize, chunk_frames: usize) -> Self {
        let chunk_shift = chunk_frames.max(1).next_power_of_two().trailing_zeros();
        // Room for header estimates that are a little short.
        let count = (frames >> chunk_shift) + 3;
        Self {
            frames: AtomicUsize::new(frames),
            chunk_shift,
            chunks: (0..count).map(|_| AtomicPtr::new(ptr::null_mut())).collect(),
            positions: std::array::from_fn(|_| AtomicUsize::new(NO_POSITION)),
            owners: std::array::from_fn(|_| AtomicU64::new(0)),
            pins: Mutex::new(std::array::from_fn(|_| Vec::new())),
            routes: Mutex::new(std::array::from_fn(|_| None)),
            hints: Mutex::new(vec![0]),
            underruns: AtomicU64::new(0),
            stop: AtomicBool::new(false),
            changes: Mutex::new(0),
            changed: Condvar::new(),
        }
    }

    pub fn frames(&self) -> usize {
        self.frames.load(Ordering::Relaxed)
    }

    /// Called by the reader when it reaches the real end of the file.
    pub fn set_frames(&self, frames: usize) {
        self.frames.store(frames.min(self.chunks.len() << self.chunk_shift), Ordering::Relaxed);
    }

    pub fn chunk_count(&self) -> usize {
        self.chunks.len()
    }

    /// Frames per chunk.
    pub fn chunk_frames(&self) -> usize {
        1 << self.chunk_shift
    }

    /// The chunk that holds `frame`.
    #[inline]
    pub fn chunk_of(&self, frame: usize) -> usize {
        frame >> self.chunk_shift
    }

    /// True if the chunk that holds `frame` is loaded.
    #[inline]
    pub fn is_ready_at(&self, frame: usize) -> bool {
        self.is_loaded(self.chunk_of(frame))
    }

    /// Audio thread: the (left, right) pair of `frame`, or silence if its
    /// chunk is not loaded (counted as an underrun).
    #[inline]
    pub fn frame(&self, frame: usize) -> (f32, f32) {
        let Some(slot) = self.chunks.get(self.chunk_of(frame)) else { return (0.0, 0.0) };
        let chunk = slot.load(Ordering::Acquire);
        // SAFETY: a non-null pointer came from `Box::into_raw` in `store` and
        // is freed only `GRACE` after it was swapped out (see `evict`).
        match unsafe { chunk.as_ref() } {
            Some(c) => {
                let i = (frame & (self.chunk_frames() - 1)) * 2;
                match (c.get(i), c.get(i + 1)) {
                    (Some(&l), Some(&r)) => (l, r),
                    _ => (0.0, 0.0),
                }
            }
            None => {
                self.underruns.fetch_add(1, Ordering::Relaxed);
                (0.0, 0.0)
            }
        }
    }

    pub fn is_loaded(&self, chunk: usize) -> bool {
        self.chunks.get(chunk).is_some_and(|c| !c.load(Ordering::Acquire).is_null())
    }

    /// Reader: installs a decoded chunk (interleaved stereo). Returns the
    /// chunk it replaced, which the caller must keep for [`GRACE`].
    pub fn store(&self, chunk: usize, samples: Vec<f32>) -> Option<Retired> {
        let slot = self.chunks.get(chunk)?;
        let old = slot.swap(Box::into_raw(Box::new(samples)), Ordering::AcqRel);
        (!old.is_null()).then(|| Retired(old))
    }

    /// Reader: unloads a chunk; keep the result for [`GRACE`].
    pub fn evict(&self, chunk: usize) -> Option<Retired> {
        let old = self.chunks.get(chunk)?.swap(ptr::null_mut(), Ordering::AcqRel);
        (!old.is_null()).then(|| Retired(old))
    }

    /// Control thread: a free position slot for voice `owner` (non-zero),
    /// `None` if all are taken.
    pub fn claim_slot(&self, owner: u64) -> Option<usize> {
        let slot = self
            .owners
            .iter()
            .position(|o| o.compare_exchange(0, owner, Ordering::AcqRel, Ordering::Relaxed).is_ok());
        if slot.is_some() {
            self.notify();
        }
        slot
    }

    /// Control thread: frees the slot of voice `owner` along with its
    /// position, pins and route.
    pub fn release_slot(&self, owner: u64) {
        let Some(slot) = self.owners.iter().position(|o| o.load(Ordering::Acquire) == owner) else { return };
        self.set_pins(slot, Vec::new());
        self.set_route(slot, None);
        self.report_position(slot, NO_POSITION);
        self.owners[slot].store(0, Ordering::Release);
        self.notify();
    }

    /// Whether a voice holds a slot: then positions move without notice.
    pub fn has_voices(&self) -> bool {
        self.owners.iter().any(|o| o.load(Ordering::Acquire) != 0)
    }

    /// Audio thread: where the voice in `slot` plays ([`NO_POSITION`] = none).
    #[inline]
    pub fn report_position(&self, slot: usize, frame: usize) {
        if let Some(p) = self.positions.get(slot) {
            p.store(frame, Ordering::Relaxed);
        }
    }

    /// The positions of [`Self::followed`] alone.
    #[cfg(test)]
    pub(crate) fn positions(&self) -> impl Iterator<Item = usize> {
        self.followed().into_iter().map(|(position, _)| position)
    }

    /// Where the voices holding a slot play, each with its route if it has
    /// one (then the position is a cue frame). (A mixer whose controller is
    /// gone already may still report for a slot given back.) Reader thread
    /// (allocates).
    pub fn followed(&self) -> Vec<(usize, Option<Arc<Route>>)> {
        let routes = self.routes.lock().map(|r| r.clone()).unwrap_or_else(|_| std::array::from_fn(|_| None));
        let owned = self.owners.iter().map(|o| o.load(Ordering::Acquire) != 0);
        owned
            .zip(&self.positions)
            .zip(routes)
            .filter(|((owned, _), _)| *owned)
            .map(|((_, p), route)| (p.load(Ordering::Relaxed), route))
            .filter(|(p, _)| *p != NO_POSITION)
            .collect()
    }

    /// Control thread: the route the voice in `slot` plays the file along
    /// (`None`: it plays the file itself, reporting file frames). Set it
    /// before the first position.
    pub fn set_route(&self, slot: usize, route: Option<Arc<Route>>) {
        if let Ok(mut routes) = self.routes.lock()
            && let Some(r) = routes.get_mut(slot)
        {
            *r = route;
        }
        self.notify();
    }

    /// Control thread: frame ranges the voice in `slot` loops through, in
    /// the file (a voice on a route has its loops translated through it).
    pub fn set_pins(&self, slot: usize, ranges: Vec<Range<usize>>) {
        if let Ok(mut pins) = self.pins.lock()
            && let Some(p) = pins.get_mut(slot)
        {
            *p = ranges;
        }
        self.notify();
    }

    pub fn pins(&self) -> Vec<Range<usize>> {
        self.pins.lock().map(|p| p.iter().flatten().cloned().collect()).unwrap_or_default()
    }

    /// Control thread: start frames to keep loaded.
    pub fn set_hints(&self, frames: Vec<usize>) {
        if let Ok(mut hints) = self.hints.lock() {
            *hints = frames;
        }
        self.notify();
    }

    pub fn hints(&self) -> Vec<usize> {
        self.hints.lock().map(|h| h.clone()).unwrap_or_default()
    }

    pub fn underruns(&self) -> u64 {
        self.underruns.load(Ordering::Relaxed)
    }

    /// Asks the reader thread to end.
    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
        self.notify();
    }

    pub fn is_stopped(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }

    /// Reader: the count of changes so far, taken before looking at what to
    /// load and handed to [`Self::wait_for_change`].
    pub fn changes(&self) -> u64 {
        *self.lock_changes()
    }

    /// Reader: sleeps until the control thread changed something since
    /// `seen` (at once if it did already), or `timeout` passed.
    pub fn wait_for_change(&self, seen: u64, timeout: Option<Duration>) {
        let changes = self.lock_changes();
        let unchanged = |c: &mut u64| *c == seen;
        match timeout {
            Some(t) => drop(self.changed.wait_timeout_while(changes, t, unchanged)),
            None => drop(self.changed.wait_while(changes, unchanged)),
        }
    }

    /// Control thread: wakes an idle reader.
    fn notify(&self) {
        *self.lock_changes() += 1;
        self.changed.notify_all();
    }

    /// The counter never guards anything a panic could leave half-changed.
    fn lock_changes(&self) -> MutexGuard<'_, u64> {
        self.changes.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Drop for StreamData {
    fn drop(&mut self) {
        // Nobody can read any more: the last owner is never the audio thread.
        for slot in self.chunks.iter() {
            let chunk = slot.swap(ptr::null_mut(), Ordering::AcqRel);
            if !chunk.is_null() {
                drop(Retired(chunk));
            }
        }
    }
}

/// A chunk taken out of the stream; frees it when dropped.
pub struct Retired(*mut Chunk);

// SAFETY: the chunk is plain data owned by this handle alone.
unsafe impl Send for Retired {}

impl Drop for Retired {
    fn drop(&mut self) {
        // SAFETY: the pointer came from `Box::into_raw` and is owned only here.
        drop(unsafe { Box::from_raw(self.0) });
    }
}

/// A stretch of a [`Route`]: cue frames `at..end` read the file from `file`
/// on (cue frame `at` is file frame `file`), or down from it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Leg {
    pub at: usize,
    pub end: usize,
    pub file: usize,
    pub reversed: bool,
}

impl Leg {
    /// The file frames this leg reads of the cue frames `cue`, if any.
    fn read(&self, cue: &Range<usize>) -> Option<Reading> {
        let (from, to) = (cue.start.max(self.at), cue.end.min(self.end));
        if from >= to {
            return None;
        }
        let (from, to) = (from - self.at, to - self.at);
        let frames = if self.reversed {
            // One past the first it reads, down to the last.
            let top = self.file.saturating_add(1);
            top.saturating_sub(to)..top.saturating_sub(from)
        } else {
            self.file.saturating_add(from)..self.file.saturating_add(to)
        };
        (!frames.is_empty()).then_some(Reading { frames, reversed: self.reversed })
    }
}

/// A range of the file that is read, from its start on or from its end down.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reading {
    pub frames: Range<usize>,
    pub reversed: bool,
}

impl Reading {
    /// The frame it begins with.
    pub fn first(&self) -> usize {
        if self.reversed { self.frames.end.saturating_sub(1) } else { self.frames.start }
    }
}

/// Where in the file a voice on an arrangement reads, by cue frame: the
/// arrangement's pieces of the file (silence has none), each widened by the
/// frames the fades at its two ends read before and past it. Legs overlap in
/// cue time where a crossfade reads both sides. Built on the control thread
/// (`Arrangement::route`), read by the stream's reader to load ahead along
/// it and to translate loop regions into the file.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Route {
    /// In cue order: starts and ends both ascending.
    legs: Box<[Leg]>,
}

impl Route {
    /// `legs` in cue order, both their starts and their ends ascending (as
    /// an arrangement's are: a fade never reaches past half a piece); empty
    /// ones are dropped.
    pub(crate) fn new(legs: impl IntoIterator<Item = Leg>) -> Self {
        let legs: Box<[Leg]> = legs.into_iter().filter(|l| l.at < l.end).collect();
        debug_assert!(legs.windows(2).all(|w| w[0].at <= w[1].at && w[0].end <= w[1].end), "{legs:?}");
        Self { legs }
    }

    #[cfg(test)]
    pub(crate) fn legs(&self) -> &[Leg] {
        &self.legs
    }

    /// What the cue frames `cue` read of the file, in cue order (at a
    /// crossfade, both sides).
    pub fn readings(&self, cue: Range<usize>) -> impl Iterator<Item = Reading> + '_ {
        let first = self.legs.partition_point(|l| l.end <= cue.start);
        self.legs[first..].iter().take_while(move |l| l.at < cue.end).filter_map(move |l| l.read(&cue))
    }

    /// The file ranges of [`Route::readings`].
    pub fn file_ranges(&self, cue: Range<usize>) -> impl Iterator<Item = Range<usize>> + '_ {
        self.readings(cue).map(|reading| reading.frames)
    }

    /// The one file frame that cue frame `n` reads (the earlier side in a
    /// crossfade); `None` in silence or past the end.
    pub fn reading_at(&self, n: usize) -> Option<Reading> {
        self.readings(n..n.saturating_add(1)).next()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn route() -> Route {
        // Cue 0..100 reads file 1000..1100 (and on to 1110 for the fade);
        // cue 90..200 reads file 490..600 (from 10 before its start);
        // silence at cue 200..300; cue 300..400 reads file 1000..1100 again.
        Route::new([
            Leg { at: 0, end: 110, file: 1000, reversed: false },
            Leg { at: 90, end: 200, file: 490, reversed: false },
            Leg { at: 300, end: 400, file: 1000, reversed: false },
        ])
    }

    #[test]
    fn a_route_maps_cue_frames_to_the_file_in_cue_order() {
        let r = route();
        assert_eq!(r.file_ranges(0..50).collect::<Vec<_>>(), vec![(1000..1050)]);
        assert_eq!(
            r.file_ranges(80..120).collect::<Vec<_>>(),
            [1080..1110, 490..520],
            "both sides of the fade"
        );
        assert_eq!(
            r.file_ranges(150..350).collect::<Vec<_>>(),
            [550..600, 1000..1050],
            "silence reads nothing"
        );
        assert_eq!(r.file_ranges(400..500).count(), 0, "past the end");
        assert_eq!(r.file_ranges(0..0).count(), 0);
        assert_eq!(
            [5, 95, 150, 250].map(|n| r.reading_at(n).map(|reading| reading.first())),
            [Some(1005), Some(1095), Some(550), None]
        );
        let empty = Leg { at: 5, end: 5, file: 0, reversed: false };
        assert_eq!(Route::new([empty]).legs().len(), 0, "empty legs dropped");
    }

    #[test]
    fn a_reversed_leg_reads_down_from_its_first_frame() {
        // Cue 10..110 reads file 499 down to 400; the last leg runs out of the file.
        let r = Route::new([
            Leg { at: 10, end: 110, file: 499, reversed: true },
            Leg { at: 110, end: 130, file: 9, reversed: true },
        ]);
        assert_eq!(r.file_ranges(0..30).collect::<Vec<_>>(), vec![(480..500)]);
        assert_eq!(r.file_ranges(100..115).collect::<Vec<_>>(), [400..410, 5..10]);
        assert_eq!(r.file_ranges(115..130).collect::<Vec<_>>(), vec![(0..5)], "up to the file's start");
        assert_eq!(r.file_ranges(125..130).count(), 0);
        assert_eq!(r.reading_at(12).map(|reading| (reading.first(), reading.reversed)), Some((497, true)));
    }

    #[test]
    fn a_short_chunk_size_is_a_power_of_two() {
        let data = StreamData::with_chunk_frames(10_000, 1000);
        assert_eq!(data.chunk_frames(), 1024);
        assert_eq!((data.chunk_of(1023), data.chunk_of(1024)), (0, 1));
        assert!(data.chunk_count() >= 10);
        data.store(1, (0..2048).map(|i| i as f32).collect());
        assert_eq!(data.frame(1025), (2.0, 3.0));
        assert!(data.is_ready_at(1024) && !data.is_ready_at(1023));
    }
}
