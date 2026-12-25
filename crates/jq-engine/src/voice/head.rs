//! Where a voice reads in its buffer ([`Head`]): its position, the loops around it, jumps with their crossfades, gaps and the
//! short fades at the edges.

use super::params::{LoopExit, LoopPass, LoopRegion, VoiceParams};
use crate::buffer::AudioBuffer;
use crate::edges::Edges;
use crate::loops::LoopState;
use crate::pool::Heard;

/// Secondary read head that keeps playing the material after a jump point
/// while it fades out, so jumps crossfade instead of clicking.
#[derive(Clone, Copy, Debug)]
struct Tail {
    pos: usize,
    remaining: u32,
    total: u32,
}

/// The pass before, playing on under the next one (a negative loop delay),
/// or the end of a pass fading out into the silence of a gap: at full level
/// for `full` frames, then fading out over `total`. Unlike a [`Tail`] it is
/// added on top; the head fades in by itself ([`Head::rise`]).
#[derive(Clone, Copy, Debug)]
struct Layer {
    pos: usize,
    full: usize,
    remaining: u32,
    total: u32,
}

impl Layer {
    /// The weight of the frame at `pos`, then one ahead.
    #[inline]
    fn step(&mut self) -> f32 {
        let w = if self.full > 0 {
            self.full -= 1;
            1.0
        } else {
            let w = self.remaining as f32 / self.total as f32;
            self.remaining -= 1;
            w
        };
        self.pos += 1;
        w
    }

    fn done(&self) -> bool {
        self.full == 0 && self.remaining == 0
    }
}

/// The read head: walks through the file in file time, sample-exactly
/// through loops (vamps), marks, jumps and their crossfades, and reads each
/// frame at the level the fade-in and end fade give its place ([`Edges`]).
/// It knows nothing else about levels, nor the rate.
#[derive(Clone, Copy)]
pub(super) struct Head {
    pub(super) pos: usize,
    /// Which loop it is in or comes to, and where playback ends (see [`Head::limit`]).
    pub(super) loops: LoopState,
    crossfade: u32,
    tail: Option<Tail>,
    /// The pass before under the current one, or a pass end fading into a gap.
    layer: Option<Layer>,
    /// Fade-in of the head after a gap or an overlapping jump back: frames
    /// done, of how many.
    rise: Option<(u32, u32)>,
    /// Waiting at the end of the current loop (a positive delay): silent
    /// frames left before the jump back.
    pub(super) gap: Option<usize>,
    /// Jumps made so far, of any kind.
    jumps: u32,
    edges: Edges,
    /// The fade-in counts (not on a later pass of a loop).
    fade_in_on: bool,
    /// On the last pass (no loop that still repeats ahead), so the end fade
    /// counts; `None` until known after a start or seek.
    last_pass: Option<bool>,
    /// The end fade began part-way, here (see [`VoiceParams::end_fade_from`]).
    end_from: Option<usize>,
    /// Level of the fades at the last frame read.
    pub(super) edge: f32,
}

impl Head {
    pub(super) fn new(p: &VoiceParams) -> Self {
        Self {
            pos: p.start,
            loops: LoopState::new(p),
            crossfade: p.loop_crossfade_frames,
            tail: None,
            layer: None,
            rise: None,
            gap: None,
            jumps: 0,
            edges: Edges::new(p),
            fade_in_on: true,
            last_pass: None,
            end_from: p.end_fade_from,
            edge: 1.0,
        }
    }

    /// Notes which fades count where the head is now. A loop released
    /// inside the end fade starts it there, from full level.
    #[inline]
    fn update_edges(&mut self, loops: &[LoopRegion]) {
        if self.edges.is_none() {
            return;
        }
        let last = !self.loops.loop_ahead(loops);
        if !last {
            self.end_from = None;
        } else if self.last_pass == Some(false)
            && self.end_from.is_none()
            && self.edges.in_end_fade(self.pos as f64, self.loops.end as f64)
        {
            self.end_from = Some(self.pos);
        }
        self.last_pass = Some(last);
        self.fade_in_on =
            self.loops.pass <= 1 || self.loops.current_loop(loops).is_none_or(|l| self.pos < l.start);
    }

    /// The level of the fades at file frame `at`.
    #[inline]
    fn level_at(&self, at: usize) -> f32 {
        let end = self.loops.end as f64;
        let fade = (self.last_pass == Some(true))
            .then(|| (self.end_from.map_or(self.edges.end_fade_from(end), |from| from as f64), end));
        self.edges.level(at as f64, self.fade_in_on, fade)
    }

    /// A stream may turn out shorter than its header said: the end moves
    /// to its last frame.
    pub(super) fn limit(&mut self, frames: usize) {
        self.loops.end = self.loops.end.min(frames);
    }

    pub(super) fn loop_pass(&self, loops: &[LoopRegion]) -> Option<LoopPass> {
        self.loops.loop_pass(loops, self.pos as f64)
    }

    pub(super) fn is_looping(&self, loops: &[LoopRegion]) -> bool {
        self.loops.is_looping(loops, self.pos as f64)
    }

    pub(super) fn exit_loop(
        &mut self,
        loops: &[LoopRegion],
        marks: &[usize],
        exit: LoopExit,
        all: bool,
        stop: bool,
    ) {
        if let Some((to, crossfade)) = self.loops.exit_loop(loops, marks, exit, all, stop, self.pos as f64) {
            self.jump(to, crossfade);
        }
    }

    /// Moves to `to`, see [`LoopState::seek`].
    pub(super) fn seek(&mut self, loops: &[LoopRegion], to: usize, crossfade: u32, rearm: bool) {
        self.jump(to, crossfade);
        self.loops.seek(loops, to, rearm);
        // The fades as they are there.
        (self.last_pass, self.end_from) = (None, None);
        self.update_edges(loops);
    }

    /// The same for two places that playback simply runs between: no jump
    /// was made and no loop left since.
    pub(super) fn section(&self) -> (u32, usize) {
        (self.jumps, self.loops.current)
    }

    /// Back to the place `heard`, with loops and marks as they are now; false
    /// if playback did not simply run from there.
    pub(super) fn step_back(&mut self, heard: Heard) -> bool {
        let ran = heard.section == self.section() && heard.pos <= self.pos;
        if !ran || heard.gap.is_some() || self.gap.is_some() || self.layer.is_some() {
            return false;
        }
        self.pos = heard.pos;
        (self.tail, self.rise) = (None, None);
        true
    }

    fn jump(&mut self, to: usize, crossfade: u32) {
        self.jumps = self.jumps.wrapping_add(1);
        // A pass playing on under this one fades out with the crossfade.
        if let Some(layer) = self.layer.as_mut()
            && layer.full > 0
        {
            layer.full = 0;
            layer.remaining = crossfade;
            layer.total = crossfade;
        }
        self.layer = self.layer.filter(|l| !l.done());
        if self.gap.take().is_some() {
            // Silent until now: nothing to crossfade from, the head fades in.
            self.rise = (crossfade > 0).then_some((0, crossfade));
        } else {
            self.tail =
                (crossfade > 0).then_some(Tail { pos: self.pos, remaining: crossfade, total: crossfade });
            self.rise = None;
        }
        self.pos = to;
    }

    /// Back to the start of loop `l` for a new pass, fading in over the
    /// crossfade: after a gap, or with the pass before playing on (`layer`).
    fn restart_pass(&mut self, l: LoopRegion, layer: Option<Layer>) {
        if layer.is_some() {
            self.layer = layer;
        }
        self.jumps = self.jumps.wrapping_add(1);
        self.gap = None;
        self.rise = (self.crossfade > 0).then_some((0, self.crossfade));
        self.pos = l.start;
        self.loops.count_pass();
    }

    /// The loop was released during its gap: playback goes on past its end,
    /// from where the pass's end fading into the gap has got to (rising from
    /// its level), or else from the end, fading in.
    fn leave_gap(&mut self, loops: &[LoopRegion]) {
        self.gap = None;
        let next_start = loops.get(self.loops.current + 1).map_or(usize::MAX, |n| n.start);
        match self.layer {
            Some(layer) if layer.full == 0 && layer.pos <= next_start => {
                self.layer = None;
                self.pos = layer.pos;
                self.rise = (layer.remaining < layer.total).then_some((layer.remaining, layer.total));
            }
            _ => self.rise = (self.crossfade > 0).then_some((0, self.crossfade)),
        }
    }

    /// Takes jumps at a mark and at a loop end; false once the end is reached.
    #[inline]
    pub(super) fn prepare(&mut self, loops: &[LoopRegion]) -> bool {
        if let Some((at, crossfade)) = self.loops.jump_at
            && self.pos == at
        {
            self.loops.jump_at = None;
            if let Some(l) = self.loops.current_loop(loops) {
                self.jump(l.end, crossfade);
            }
        }
        // A negative delay: the next pass starts before this one ends, and
        // this one plays on under it.
        if let Some(l) = self.loops.current_loop(loops)
            && self.loops.holds()
            && let overlap = l.overlap(self.crossfade)
            && overlap > 0
            && self.pos == l.end - overlap
        {
            let layer =
                Layer { pos: self.pos, full: overlap, remaining: self.crossfade, total: self.crossfade };
            self.restart_pass(l, Some(layer));
        }
        // (Past it only if the end of a stream moved.)
        if let Some(l) = self.loops.current_loop(loops)
            && self.pos >= l.end
        {
            if !self.loops.holds() {
                if self.gap.is_some() {
                    self.leave_gap(loops);
                }
                self.loops.leave_loop(loops);
            } else if l.gap() > 0 {
                match self.gap {
                    // The pass is over: silence, while its end fades out.
                    None => {
                        self.gap = Some(l.gap());
                        self.layer = (self.crossfade > 0).then_some(Layer {
                            pos: l.end,
                            full: 0,
                            remaining: self.crossfade,
                            total: self.crossfade,
                        });
                    }
                    Some(0) => self.restart_pass(l, None),
                    Some(_) => {}
                }
            } else {
                self.jump(l.start, self.crossfade);
                self.loops.count_pass();
            }
        }
        self.update_edges(loops);
        self.gap.is_some() || self.pos < self.loops.end
    }

    /// The frame at the position (blended with a jump's tail, silent in a
    /// gap, with a layer added), then one ahead.
    #[inline]
    pub(super) fn read(&mut self, buffer: &AudioBuffer) -> (f32, f32) {
        if self.layer.is_none() && self.rise.is_none() && self.gap.is_none() {
            self.read_head(buffer)
        } else {
            self.read_layered(buffer)
        }
    }

    /// [`Head::read`] in a gap, during a rise or with a layer under the head.
    fn read_layered(&mut self, buffer: &AudioBuffer) -> (f32, f32) {
        let (mut l, mut r) = match self.gap.as_mut() {
            Some(left) if *left > 0 => {
                *left -= 1;
                (0.0, 0.0)
            }
            _ => {
                let (l, r) = self.read_head(buffer);
                match self.rise.as_mut() {
                    Some((done, total)) => {
                        let w = *done as f32 / *total as f32;
                        *done += 1;
                        if *done >= *total {
                            self.rise = None;
                        }
                        (l * w, r * w)
                    }
                    None => (l, r),
                }
            }
        };
        if let Some(layer) = self.layer {
            let (ll, lr) = if layer.pos < buffer.frames() { buffer.frame(layer.pos) } else { (0.0, 0.0) };
            let w = if self.edges.is_none() { 1.0 } else { self.level_at(layer.pos) };
            let Some(layer) = self.layer.as_mut() else { return (l, r) };
            let w = w * layer.step();
            l += ll * w;
            r += lr * w;
            if layer.done() {
                self.layer = None;
            }
        }
        (l, r)
    }

    /// The frame at the position (blended with a jump's tail), then one ahead.
    #[inline]
    fn read_head(&mut self, buffer: &AudioBuffer) -> (f32, f32) {
        let frames = buffer.frames();
        let (mut l, mut r) = buffer.frame(self.pos);
        // Off, the frames are read untouched.
        let faded = !self.edges.is_none();
        if faded {
            self.edge = self.level_at(self.pos);
            (l, r) = (l * self.edge, r * self.edge);
        }
        let tail_level = match self.tail {
            Some(t) if faded => self.level_at(t.pos),
            _ => 1.0,
        };
        if let Some(t) = self.tail.as_mut() {
            let (tl, tr) = if t.pos < frames { buffer.frame(t.pos) } else { (0.0, 0.0) };
            let (tl, tr) = (tl * tail_level, tr * tail_level);
            let w = t.remaining as f32 / t.total as f32;
            l = l * (1.0 - w) + tl * w;
            r = r * (1.0 - w) + tr * w;
            t.pos += 1;
            t.remaining -= 1;
            if t.remaining == 0 {
                self.tail = None;
            }
        }
        self.pos += 1;
        (l, r)
    }

    /// The level of the fades at the position of a live input, then one ahead:
    /// [`Head::read_head`] without a file. A jump only crossfades that level,
    /// as what is heard stays the same input.
    #[inline]
    pub(super) fn pass(&mut self) -> f32 {
        let faded = !self.edges.is_none();
        if faded {
            self.edge = self.level_at(self.pos);
        }
        let mut level = self.edge;
        if let Some(t) = self.tail {
            let tail = if faded { self.level_at(t.pos) } else { 1.0 };
            level += (tail - level) * (t.remaining as f32 / t.total as f32);
            self.tail = (t.remaining > 1).then_some(Tail { pos: t.pos + 1, remaining: t.remaining - 1, ..t });
        }
        self.pos += 1;
        level
    }
}
