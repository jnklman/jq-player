//! Which loop of a voice playback is in or comes to next, how often it still repeats, and which it was told to leave.
//! It knows no read position and makes no jump: what reads the file ([`crate::Mixer`]'s voices, or a fast-forward that
//! only works out where a voice would be) asks it and tells it what happened. Nothing here allocates.

use crate::voice::{LoopExit, LoopPass, LoopRegion, VoiceParams};

/// The state of a voice's loops. The loops themselves ([`VoiceParams::loops`]) are passed in, always the same ones.
#[derive(Clone, Copy, Debug)]
pub struct LoopState {
    /// Where playback ends (exclusive), never past the buffer's frames.
    pub end: usize,
    /// Index of the first loop not yet passed.
    pub current: usize,
    /// Loops with an index below this are released.
    pub released: usize,
    /// Repeats left in the current loop; `None` = until released.
    pub loops_left: Option<u32>,
    /// Pending exit at a mark: jump to the current loop's end here, with this crossfade.
    pub jump_at: Option<(usize, u32)>,
    /// Loops with an index below this were released by [`LoopState::exit_loop`]
    /// (not by running out of repeats); leaving one is reported.
    pub exit_released: usize,
    /// End at the exit of a released loop instead of playing on.
    pub stop_on_exit: bool,
    /// Released loops left so far, and whether the latest was the last
    /// released one (or the voice stops there).
    pub exit_total: u64,
    pub exit_last: bool,
    /// A loop was left with `stop_on_exit`; the voice stops when it hears it.
    pub stop_request: bool,
    /// Pass through the loop at `current`, from 1.
    pub pass: u32,
}

impl LoopState {
    /// At the start of a voice: loops that end before its start position are passed already.
    pub fn new(p: &VoiceParams) -> Self {
        let current = p.loops.iter().position(|l| l.end > p.start).unwrap_or(p.loops.len());
        let mut state = Self {
            end: p.end_frame(),
            current,
            released: current,
            loops_left: None,
            jump_at: None,
            exit_released: 0,
            stop_on_exit: false,
            exit_total: 0,
            exit_last: false,
            stop_request: false,
            pass: 1,
        };
        state.enter_loop(&p.loops);
        if p.loops.get(current).is_some_and(|l| l.start <= p.start) {
            state.pass = p.pass.max(1);
        }
        state
    }

    /// The end of the loop a voice starts in the silence after a pass of ([`VoiceParams::gap`]), if it does.
    pub fn starts_in_gap(&self, p: &VoiceParams) -> Option<usize> {
        let around = self.current_loop(&p.loops).filter(|l| l.start <= p.start);
        around.filter(|l| p.gap > 0 && l.gap() > 0 && self.holds()).map(|l| l.end)
    }

    /// Sets up the counters for the loop at `current`.
    fn enter_loop(&mut self, loops: &[LoopRegion]) {
        let Some(l) = loops.get(self.current) else { return };
        self.pass = 1;
        self.loops_left = l.repeats;
        if l.repeats == Some(0) {
            self.released = self.released.max(self.current + 1);
        }
    }

    /// The loop at `current`, up to where playback ends at the latest: one to
    /// the end of a stream wraps where the file really ends.
    #[inline]
    pub fn current_loop(&self, loops: &[LoopRegion]) -> Option<LoopRegion> {
        let mut l = loops.get(self.current).copied()?;
        if self.end > l.start {
            l.end = l.end.min(self.end);
        }
        Some(l)
    }

    /// The loop at `current` if the position `at` is in it; at its end the jump back is still to come.
    fn loop_around(&self, loops: &[LoopRegion], at: f64) -> Option<LoopRegion> {
        self.current_loop(loops).filter(|l| (l.start as f64..=l.end as f64).contains(&at))
    }

    /// The loop and pass the position `at` is in.
    pub fn loop_pass(&self, loops: &[LoopRegion], at: f64) -> Option<LoopPass> {
        self.loop_around(loops, at).map(|_| LoopPass { index: self.current, pass: self.pass })
    }

    /// Whether the position `at` is in a loop on a pass after its first.
    pub fn is_later_pass(&self, loops: &[LoopRegion], at: f64) -> bool {
        self.pass > 1 && self.current_loop(loops).is_some_and(|l| at >= l.start as f64)
    }

    /// Whether the position `at` is in a loop that still repeats.
    pub fn is_looping(&self, loops: &[LoopRegion], at: f64) -> bool {
        self.holds() && self.loop_around(loops, at).is_some()
    }

    /// Whether the loop at `current` jumps back at its end: it is not released.
    #[inline]
    pub fn holds(&self) -> bool {
        self.released <= self.current
    }

    /// True while a loop that is not released lies ahead or around the position.
    #[inline]
    pub fn loop_ahead(&self, loops: &[LoopRegion]) -> bool {
        self.released < loops.len()
    }

    /// Releases the next loop not released yet (with `all` also those after it), playback being at `at`. Returns the
    /// frame to jump to right away, with its crossfade, if the loop is to be left at once.
    pub fn exit_loop(
        &mut self,
        loops: &[LoopRegion],
        marks: &[usize],
        exit: LoopExit,
        all: bool,
        stop: bool,
        at: f64,
    ) -> Option<(usize, u32)> {
        let target = self.released;
        let l = loops.get(target).copied()?;
        self.released = if all { loops.len() } else { target + 1 };
        self.exit_released = self.released;
        self.stop_on_exit = stop;
        // Only a loop that playback is inside of can be left early.
        if target != self.current || !(l.start as f64..l.end as f64).contains(&at) {
            return None;
        }
        match exit {
            LoopExit::AtLoopEnd => None,
            LoopExit::Immediate { crossfade_frames } => Some((l.end, crossfade_frames)),
            LoopExit::AtNextMark { crossfade_frames } => {
                let next = marks.partition_point(|&m| m as f64 <= at);
                if let Some(&mark) = marks.get(next).filter(|&&m| m < l.end) {
                    self.jump_at = Some((mark, crossfade_frames));
                }
                None
            }
        }
    }

    /// Takes back what [`LoopState::exit_loop`] released: the loops from index `from` on hold again, but for those
    /// playback has left by now, and a counted one that is on its last pass by itself.
    pub fn hold_again(&mut self, from: usize) {
        let from = from.max(self.current + usize::from(self.loops_left == Some(0)));
        if self.released <= from {
            return;
        }
        self.released = from;
        self.exit_released = self.exit_released.min(from);
        if from <= self.current {
            self.jump_at = None;
        }
        self.stop_on_exit &= self.exit_released > self.current;
    }

    /// Playback moved to `to`. Loops before it count as passed; with `rearm`, those
    /// from it on hold again even if released before. A jump within the
    /// counted loop it is in keeps the pass (as on any earlier pass), so a
    /// counted loop that is on its last pass stays there, and one released
    /// early holds again for the passes it had left. A jump back before the
    /// loop counts it from the start again.
    pub fn seek(&mut self, loops: &[LoopRegion], to: usize, rearm: bool) {
        self.jump_at = None;
        let current = loops.iter().position(|l| l.end > to).unwrap_or(loops.len());
        let within_counted = current == self.current
            && loops.get(current).is_some_and(|l| l.repeats.is_some() && l.start <= to);
        let before_current = current == self.current && loops.get(current).is_some_and(|l| to < l.start);
        if rearm && within_counted && self.loops_left == Some(0) {
            // Out of repeats: only the loops after it hold again.
            self.released = current + 1;
            self.exit_released = self.exit_released.min(current);
        } else if rearm && self.released > current {
            self.current = current;
            self.released = current;
            self.exit_released = self.exit_released.min(current);
            if !within_counted {
                self.enter_loop(loops);
            }
        } else if current != self.current {
            self.current = current;
            self.released = self.released.max(current);
            self.enter_loop(loops);
        } else if before_current {
            self.enter_loop(loops);
        }
    }

    /// A jump back to the loop start was made: one pass more, one repeat less.
    pub fn count_pass(&mut self) {
        self.pass = self.pass.saturating_add(1);
        if let Some(n) = self.loops_left.as_mut() {
            *n = n.saturating_sub(1);
            if *n == 0 {
                self.released = self.current + 1;
            }
        }
    }

    /// Playback passed the end of the released loop at `current`: the next loop (if any) takes over.
    pub fn leave_loop(&mut self, loops: &[LoopRegion]) {
        if self.current < self.exit_released {
            self.exit_total += 1;
            self.exit_last = self.stop_on_exit || self.current + 1 >= self.exit_released;
            self.stop_request |= self.stop_on_exit;
        }
        self.current += 1;
        self.enter_loop(loops);
    }
}
