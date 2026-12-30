//! Triggers of a voice: places in the file that are told shortly before they are heard ([`crate::Event::TriggerAhead`]).
//!
//! Once per callback, before anything is rendered, a copy of the read head goes ahead ([`Head::leap`]) as far as the voice
//! may read in this callback or triggers are told by now, and notes what it passes. What the head has not read by the next
//! callback is worked out anew, so whatever is done to the voice meanwhile counts. The rendering knows nothing of all this.

use std::cmp::Ordering;
use std::sync::Arc;

use rtrb::Producer;

use super::head::{Head, Leap};
use super::params::{LoopRegion, VoiceId};
use crate::loops::LoopState;
use crate::memory::room_for;
use crate::messages::Event;

/// Most that one voice tells in a callback; the rest follows in the next.
pub(crate) const PER_CALLBACK: usize = 8;

/// Triggers noted but not told yet. With more, a voice in a very short loop leaves some out.
const NOTED: usize = 64;

/// A place in a voice's buffer to be told when it is about to be heard.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Trigger {
    /// Its frame. One at a loop's end belongs to what follows the loop.
    pub at: usize,
    /// The passes, from 1 and sorted, through the loop it lies in on which it counts; `None` = all. Without effect on one in
    /// no loop.
    pub passes: Option<Arc<[u32]>>,
}

impl Trigger {
    /// One that counts on every pass.
    pub fn new(at: usize) -> Self {
        Self { at, passes: None }
    }

    /// Index of the first of `triggers` from frame `at` on.
    pub fn first_from(triggers: &[Self], at: usize) -> usize {
        triggers.partition_point(|trigger| trigger.at < at)
    }

    /// The pass as which it is told when playback comes to it at `place`, if it counts there.
    pub fn counts_at(&self, (part, pass): Place, loops: &[LoopRegion]) -> Option<u32> {
        if !loops.get(part).is_some_and(|l| (l.start..l.end).contains(&self.at)) {
            return Some(1);
        }
        self.passes.as_ref().is_none_or(|passes| passes.binary_search(&pass).is_ok()).then_some(pass)
    }
}

/// How far a voice has got with telling its triggers ([`Event::Position`]), for another one to go on from there
/// ([`crate::VoiceParams::triggers_from`]). That is not always up to where it is heard: what was told ahead lies before
/// it, and so does what a small shift back plays again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TriggerCursor {
    /// Index of the loop playback was in or came to.
    pub part: usize,
    /// The pass through it, from 1.
    pub pass: u32,
    /// Index of the first trigger still to come on that pass, of all of the voice.
    pub next: usize,
    /// The same for the pass before, which plays on under this one where they overlap.
    pub before: usize,
}

/// Nothing is left of the pass before.
const ALL: usize = usize::MAX;

impl TriggerCursor {
    /// At `place`, with trigger `next` still to come.
    pub fn new((part, pass): Place, next: usize) -> Self {
        Self { part, pass, next, before: ALL }
    }

    /// For a voice that starts at `place`, where trigger `first` is the first from its start on: what is behind that, or
    /// was told already as `given` says, is done.
    pub fn starting(given: Option<Self>, place: Place, first: usize) -> Self {
        let Some(given) = given else { return Self::new(place, first) };
        match given.place().cmp(&place) {
            Ordering::Less => Self::new(place, first),
            Ordering::Equal => Self { next: given.next.max(first), ..given },
            Ordering::Greater if given.is_before(place) => Self { before: given.before.max(first), ..given },
            Ordering::Greater => given,
        }
    }

    /// Loops hold again, as `state` says: what comes after the first that does is still to come, also if it was told.
    /// `first_from` gives the first trigger from a frame on.
    pub fn hold(&mut self, state: &LoopState, loops: &[LoopRegion], first_from: impl Fn(usize) -> usize) {
        let part = state.released.max(state.current);
        let Some(l) = loops.get(part).filter(|_| self.part > part) else { return };
        let pass = if part == state.current { state.pass } else { 1 };
        *self = Self::new((part, pass), first_from(l.end));
    }

    /// Where a pass begins, however far in it playback is.
    pub fn start_of((part, pass): Place, loops: &[LoopRegion]) -> usize {
        match loops.get(part) {
            Some(l) if pass > 1 => l.start,
            _ => part.checked_sub(1).and_then(|i| loops.get(i)).map_or(0, |l| l.end),
        }
    }

    pub fn place(&self) -> Place {
        (self.part, self.pass)
    }

    /// Whether `place` is the pass before the one it is at.
    fn is_before(&self, (part, pass): Place) -> bool {
        self.part == part && self.pass.checked_sub(1) == Some(pass)
    }

    /// The first trigger still to come at `place`: none if that is over.
    pub fn next_at(&self, place: Place) -> usize {
        if place == self.place() {
            self.next
        } else if self.is_before(place) {
            self.before
        } else {
            ALL
        }
    }

    /// Goes on to `place` if that comes later, where `first` is the first trigger.
    pub fn enter(&mut self, place: Place, first: usize) {
        if place > self.place() {
            let before = if Self::new(place, 0).is_before(self.place()) { self.next } else { ALL };
            *self = Self { before, ..Self::new(place, first) };
        }
    }

    /// All before `next` at `place` is done.
    pub fn pass(&mut self, place: Place, next: usize) {
        self.enter(place, next);
        if place == self.place() {
            self.next = self.next.max(next);
        } else if self.is_before(place) {
            self.before = self.before.max(next);
        }
    }
}

/// A loop (or what comes before it) and the pass through it: playback only ever gets to later ones, but by a seek or if a
/// loop holds again.
type Place = (usize, u32);

#[derive(Clone, Copy, Debug)]
struct Noted {
    index: usize,
    place: Place,
    /// As it is told.
    pass: u32,
    /// The head reads it as its so many-th frame (see `Voice::reads`).
    read_at: usize,
    /// Heard at this frame of the voice.
    at: i64,
    /// Where the noting was before it.
    from: TriggerCursor,
}

/// The triggers of one voice and what is noted of them. Made and freed on the control thread.
#[derive(Debug)]
pub(crate) struct Track {
    list: Vec<Trigger>,
    /// How far they are noted, and how far told.
    noted: TriggerCursor,
    pub(super) told: TriggerCursor,
    /// In the order in which they are heard; the capacity is never exceeded.
    due: Vec<Noted>,
    /// After a seek: where telling goes on once so many of `due`, from before it, are told.
    moved: Option<(usize, TriggerCursor)>,
    /// The engine's frame at the voice's frame 0, had it played without a break.
    pub(super) origin: i64,
    /// Told is what is heard before this frame of the engine.
    pub(super) until: i64,
}

impl Track {
    /// `None` without triggers.
    pub(crate) fn new(list: Vec<Trigger>, from: Option<TriggerCursor>) -> Option<Box<Self>> {
        // (Where it starts is only known with its head, see `Track::begin`.)
        let cursor = from.unwrap_or(TriggerCursor::new((0, 0), 0));
        (!list.is_empty()).then(|| {
            let due = room_for(NOTED);
            Box::new(Self { list, noted: cursor, told: cursor, due, moved: None, origin: 0, until: 0 })
        })
    }

    /// Index of the first trigger from frame `at` on.
    fn first_from(&self, at: usize) -> usize {
        Trigger::first_from(&self.list, at)
    }

    /// The voice starts with `head` at frame `start`; what is behind that, or was told already, is done.
    pub(super) fn begin(&mut self, head: &Head, loops: &[LoopRegion], start: usize) {
        let first = self.first_from(start);
        self.told = TriggerCursor::starting(Some(self.told), head.place(loops), first);
        self.noted = self.told;
    }

    /// Notes what `head` passes within `most` frames, the next one being its `reads`-th. `heard` gives when the frame
    /// so many ahead is heard; it is asked in order. With `again`, first of those read but not heard at `clock`, which the
    /// rate still moves.
    pub(super) fn look_ahead(
        &mut self,
        mut head: Head,
        loops: &[LoopRegion],
        reads: usize,
        most: usize,
        (clock, again): (i64, bool),
        mut heard: impl FnMut(i64) -> i64,
    ) {
        self.recall(reads);
        for noted in self.due.iter_mut().filter(|noted| again && noted.at >= clock) {
            noted.at = heard(noted.read_at as i64 - reads as i64);
        }
        let mut gone = 0;
        while gone < most
            && let Some(leap) = head.leap(loops, most - gone)
        {
            if !self.note(&leap, loops, gone, reads, &mut heard) || self.is_idle(&head, loops) {
                return;
            }
            gone += leap.frames;
        }
    }

    /// A stretcher has got its next block: `inputs` frames of input that are heard from the voice's frame `at` on, over
    /// `outputs` frames. The first is the head's `from`-th, each `step` of its frames after the one before.
    pub(super) fn fed(&mut self, from: f64, step: f64, inputs: usize, at: i64, outputs: usize) {
        for noted in &mut self.due {
            let input = ((noted.read_at as f64 - from) / step).ceil();
            if input >= 0.0 && input < inputs as f64 {
                noted.at = at + (input * outputs as f64 / inputs as f64).ceil() as i64;
            }
        }
    }

    /// Whether `head` stays in a loop without triggers until something is done to it.
    fn is_idle(&self, head: &Head, loops: &[LoopRegion]) -> bool {
        let state = &head.loops;
        state.loops_left.is_none()
            && state.holds()
            && loops
                .get(state.current)
                .is_some_and(|l| head.pos >= l.start && self.first_from(l.start) == self.first_from(l.end))
    }

    /// Notes what lies in `leap`, `gone` frames ahead; false if there is no room for more.
    fn note(
        &mut self,
        leap: &Leap,
        loops: &[LoopRegion],
        gone: usize,
        reads: usize,
        heard: &mut impl FnMut(i64) -> i64,
    ) -> bool {
        let (part, pass) = leap.place;
        if leap.head.is_some() {
            self.noted.enter(leap.place, self.first_from(TriggerCursor::start_of(leap.place, loops)));
        }
        // The pass that ends, then the one that plays: of two at once in this order.
        let mut runs = [(&leap.under, (part, pass.saturating_sub(1))), (&leap.head, leap.place)].map(
            |(frames, place)| {
                let frames = frames.clone().unwrap_or_default();
                let next = self.noted.next_at(place);
                (next..self.first_from(frames.end), frames.start, place)
            },
        );
        loop {
            let ahead = |(left, from, _): &(std::ops::Range<usize>, usize, Place)| {
                let trigger = (!left.is_empty()).then(|| self.list.get(left.start)).flatten()?;
                // (One passed already, as after a shift, is late.)
                Some(trigger.at.saturating_sub(*from))
            };
            let run = match (ahead(&runs[0]), ahead(&runs[1])) {
                (None, None) => return true,
                (Some(under), Some(head)) if head < under => (1, head),
                (Some(under), _) => (0, under),
                (None, Some(head)) => (1, head),
            };
            let (left, _, place) = &mut runs[run.0];
            let (index, place, ahead) = (left.start, *place, gone + run.1);
            if let Some(pass) = self.list.get(index).and_then(|trigger| trigger.counts_at(place, loops)) {
                if self.due.len() >= self.due.capacity().min(NOTED) {
                    return false;
                }
                let (read_at, at) = (reads + ahead, heard(ahead as i64));
                self.due.push(Noted { index, place, pass, read_at, at, from: self.noted });
            }
            left.start += 1;
            self.noted.pass(place, index + 1);
        }
    }

    /// Forgets what is noted from the `keep`th on, to be noted anew.
    fn cut(&mut self, keep: usize) {
        if let Some(first) = self.due.get(keep) {
            self.noted = first.from;
            self.due.truncate(keep);
        }
        if let Some((after, _)) = &mut self.moved {
            *after = keep.min(*after);
        }
        self.arrive();
    }

    /// Forgets what the head, which has read `reads` frames, has not come to.
    pub(super) fn recall(&mut self, reads: usize) {
        self.cut(self.due.partition_point(|noted| noted.read_at < reads));
    }

    /// What was read but is not heard by the voice's frame `clock` is dropped, and read again if the head goes back.
    pub(super) fn drop_unheard(&mut self, clock: i64) {
        self.cut(self.due.partition_point(|noted| noted.at < clock));
        self.due.iter_mut().for_each(|noted| noted.read_at = 0);
    }

    /// Playback goes on at frame `to`, with `head` there: what lies from there on comes (again), what was read before is
    /// still heard.
    pub(super) fn seek(&mut self, head: &Head, loops: &[LoopRegion], to: usize) {
        self.noted = TriggerCursor::new(head.place(loops), self.first_from(to));
        self.moved = Some((self.due.len(), self.noted));
        self.arrive();
    }

    /// Goes on from where a seek went once all from before it is told.
    fn arrive(&mut self) {
        if let Some((_, told)) = self.moved.take_if(|(after, _)| *after == 0) {
            self.told = told;
        }
    }

    /// Loops hold again: what comes after the first that does is still to come, also if it was told.
    pub(super) fn hold(&mut self, head: &Head, loops: &[LoopRegion]) {
        let list = &self.list;
        let first_from = |at| Trigger::first_from(list, at);
        self.noted.hold(&head.loops, loops, first_from);
        self.told.hold(&head.loops, loops, first_from);
    }

    /// Whether something heard before the voice's frame `clock` is still to be told.
    pub(super) fn owes(&self, clock: i64) -> bool {
        self.due.first().is_some_and(|noted| noted.at < clock)
    }

    /// Tells what is heard soon, as far as `events` has room; the engine has given out `given_out` frames by now.
    pub(super) fn tell(&mut self, id: VoiceId, given_out: u64, events: &mut Producer<Event>) {
        let (origin, until) = (self.origin, self.until);
        self.take(PER_CALLBACK, |noted, told| {
            let at = origin + noted.at;
            let event = Event::TriggerAhead {
                id,
                index: noted.index,
                pass: noted.pass,
                at: u64::try_from(at).unwrap_or(0),
                given_out,
                told,
            };
            at < until && events.push(event).is_ok()
        });
    }

    /// What is heard before the voice's frame `clock` counts as told.
    pub(super) fn pass_over(&mut self, clock: i64) {
        self.take(NOTED, |noted, _| noted.at < clock);
    }

    /// Takes away the first of what is noted, at most `most`, as long as `told` says that they are, given where that
    /// brings the telling to.
    fn take(&mut self, most: usize, mut told: impl FnMut(&Noted, TriggerCursor) -> bool) {
        let mut taken = 0;
        while taken < most
            && let Some(noted) = self.due.get(taken)
        {
            let mut cursor = self.told;
            cursor.pass(noted.place, noted.index + 1);
            let mut moved = self.moved.map(|(after, to)| (after.saturating_sub(1), to));
            if let Some((_, to)) = moved.take_if(|(after, _)| *after == 0) {
                cursor = to;
            }
            if !told(noted, cursor) {
                break;
            }
            (self.told, self.moved) = (cursor, moved);
            taken += 1;
        }
        self.due.drain(..taken);
    }
}

/// The triggers of a voice that is gone, on their way to be freed.
#[derive(Debug)]
pub struct Triggers(#[expect(dead_code, reason = "it is only there to be dropped")] pub(crate) Box<Track>);
