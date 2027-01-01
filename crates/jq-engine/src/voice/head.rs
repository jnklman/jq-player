//! Where a voice reads in its buffer ([`Head`]): its position, the loops around it, jumps with their crossfades, gaps and the
//! short fades at the edges.

use std::ops::Range;

use super::params::{LoopExit, LoopPass, LoopRegion, VoiceParams};
use crate::arrange::READY_AHEAD;
use crate::buffer::AudioBuffer;
use crate::edges::Edges;
use crate::loops::LoopState;
use crate::pool::Heard;
use crate::resample::Spot;

/// The fades at the edges as they count: how far the fade-in is ahead of the file, and the end fade from where to where.
#[derive(Clone, Copy, Debug)]
struct Fades {
    ahead: i64,
    end: Option<(f64, f64)>,
}

/// The way on past the end of a loop that holds, for what fades out so near it that the file has not enough left: back to
/// its start, or into its gap, as it would have been heard without the jump it fades out for.
#[derive(Clone, Copy, Debug)]
struct Onward {
    /// The loop's; without a start its gap follows.
    start: Option<usize>,
    end: usize,
    /// Frames the file has past the loop's end for the fade there, at most as many as that takes.
    blend: usize,
}

impl Onward {
    /// The frame at `at`, which counts on past the loop's end.
    fn frame(&self, buffer: &AudioBuffer, at: usize) -> (f32, f32) {
        let frame = |at: usize| if at < buffer.frames() { buffer.frame(at) } else { (0.0, 0.0) };
        let Some(past) = at.checked_sub(self.end) else { return frame(at) };
        let next = self.start.map(|start| start + past % (self.end - start).max(1));
        let (l, r) = next.map_or((0.0, 0.0), frame);
        if past >= self.blend {
            return (l, r);
        }
        let (from_l, from_r) = frame(at);
        let w = (self.blend - past) as f32 / self.blend as f32;
        (l * (1.0 - w) + from_l * w, r * (1.0 - w) + from_r * w)
    }
}

/// Secondary read head that keeps playing the material after a jump point
/// while it fades out, so jumps crossfade instead of clicking.
#[derive(Clone, Copy, Debug)]
struct Tail {
    /// With a way `onward` counted on past the loop's end.
    pos: usize,
    onward: Option<Onward>,
    /// As they counted before the jump.
    fades: Fades,
    /// How far it had come in itself ([`Head::rise`]).
    level: f32,
    remaining: u32,
    total: u32,
}

impl Tail {
    /// Its frame. Where the file is over and nothing goes on, the last one is held: from there it fades without a step.
    #[inline]
    fn frame(&self, buffer: &AudioBuffer) -> (f32, f32) {
        match (self.onward, buffer.frames().checked_sub(1)) {
            (Some(onward), _) => onward.frame(buffer, self.pos),
            (None, Some(last)) => buffer.frame(self.pos.min(last)),
            (None, None) => (0.0, 0.0),
        }
    }

    /// How much of it is heard.
    #[inline]
    fn weight(&self) -> f32 {
        self.remaining as f32 / self.total as f32
    }
}

/// Jumps that can fade out at once: one within the crossfade of another, which goes on.
const TAILS: usize = 4;

/// The pass before, playing on under the next one (a negative loop delay),
/// or the end of a pass fading out into the silence of a gap: at full level
/// for `full` frames, then fading out over `total`. Unlike a [`Tail`] it is
/// added on top; the head fades in by itself ([`Head::rise`]).
#[derive(Clone, Copy, Debug)]
struct Layer {
    pos: usize,
    fades: Fades,
    /// How much of the head was heard beside its tails.
    level: f32,
    full: usize,
    remaining: u32,
    total: u32,
}

impl Layer {
    /// How much of it is heard.
    fn weight(&self) -> f32 {
        self.level * if self.full > 0 { 1.0 } else { self.remaining as f32 / self.total as f32 }
    }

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

    /// As after so many [`Layer::step`]s.
    fn skip(&mut self, frames: usize) {
        let fading = frames - frames.min(self.full);
        self.full -= frames - fading;
        self.remaining = self.remaining.saturating_sub(u32::try_from(fading).unwrap_or(u32::MAX));
        self.pos += frames;
    }
}

/// Layers before the newest that can still sound: a pass ends again so soon only after a seek to near its end.
const OLDER: usize = 3;

/// A way that a head runs on without a jump ([`Head::leap`]).
pub(super) struct Leap {
    pub(super) frames: usize,
    /// The loop it is in or comes to and the pass through it.
    pub(super) place: (usize, u32),
    /// What it plays; `None` in the silence between two passes.
    pub(super) head: Option<Range<usize>>,
    /// What it plays of the pass before, under the current one.
    pub(super) under: Option<Range<usize>>,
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
    /// Frames of the file, after which a jump has nothing left to fade out.
    file_end: usize,
    /// Oldest first, then empty places.
    tails: [Option<Tail>; TAILS],
    /// The pass before under the current one, or a pass end fading into a gap.
    layer: Option<Layer>,
    /// Layers that still faded when `layer` took their place. Oldest first, then empty places.
    older: [Option<Layer>; OLDER],
    /// Fade-in of the head after a gap or an overlapping jump back: frames
    /// done, of how many.
    rise: Option<(u32, u32)>,
    /// The place it jumped to is not loaded yet: what was heard before plays on in full and the crossfade waits, at most
    /// for so many more frames.
    held: usize,
    /// Waiting at the end of the current loop (a positive delay): silent
    /// frames left before the jump back.
    pub(super) gap: Option<usize>,
    /// File frames of the blend at the voice's end ([`VoiceParams::end_blend_frames`]).
    end_blend: usize,
    /// It jumped to the end, or into the blend there: it plays on where it was for so many more frames, for that blend.
    outro: Option<usize>,
    /// How that goes on where too little is left for it, and the frames it is past the end of the loop, where `pos` stays.
    onward: Option<Onward>,
    past: usize,
    /// Jumps made so far, of any kind.
    jumps: u32,
    /// Those of them that were asked for by [`Head::seek`].
    pub(super) seeks: u32,
    edges: Edges,
    /// How far the fade-in is ahead of the file by the loops played (see [`VoiceParams::fade_in_ahead`]).
    ahead: i64,
    /// How far the time that runs on through loops is ahead of the place in the file (see [`VoiceParams::repeated`]), in
    /// the silence between two passes without what of it is over.
    repeated: i64,
    /// On the last pass (no loop that still repeats ahead), so the end fade
    /// counts; `None` until known after a start or seek.
    last_pass: Option<bool>,
    /// The end fade began part-way, here (see [`VoiceParams::end_fade_from`]).
    end_from: Option<usize>,
    /// Level of the fades at the last frame read.
    pub(super) edge: f32,
}

/// The level of `fades` at file frame `at`.
#[inline]
fn level_of(edges: &Edges, at: usize, fades: Fades) -> f32 {
    edges.level(at as f64, fades.ahead as f64, fades.end)
}

/// What is over of the silence after a pass with `left` still to come.
fn gap_over(l: &LoopRegion, left: usize) -> i64 {
    l.gap().saturating_sub(left) as i64
}

impl Head {
    pub(super) fn new(p: &VoiceParams) -> Self {
        let loops = LoopState::new(p);
        let silent = loops.starts_in_gap(p);
        // (Told with what is over of the silence it starts in.)
        let over = silent.and_then(|_| loops.current_loop(&p.loops)).map_or(0, |l| gap_over(&l, p.gap));
        let mut head = Self {
            pos: silent.unwrap_or(p.start),
            loops,
            crossfade: p.loop_crossfade_frames,
            file_end: p.buffer.frames(),
            tails: [None; TAILS],
            layer: None,
            older: [None; OLDER],
            rise: None,
            held: 0,
            gap: silent.map(|_| p.gap),
            end_blend: 0,
            outro: None,
            onward: None,
            past: 0,
            jumps: 0,
            seeks: 0,
            edges: Edges::new(p),
            ahead: p.fade_in_ahead,
            repeated: p.repeated - over,
            last_pass: None,
            end_from: p.end_fade_from,
            edge: 1.0,
        };
        // Told as it is there also before anything is read, as of a voice that is started paused.
        head.update_edges(&p.loops);
        head.edge = head.level_at(head.pos, head.fades());
        head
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
    }

    /// The fades that count where the head is.
    #[inline]
    fn fades(&self) -> Fades {
        let end = self.loops.end as f64;
        let fade = (self.last_pass == Some(true))
            .then(|| (self.end_from.map_or(self.edges.end_fade_from(end), |from| from as f64), end));
        Fades { ahead: self.ahead, end: fade }
    }

    /// The level of `fades` at file frame `at`.
    #[inline]
    fn level_at(&self, at: usize, fades: Fades) -> f32 {
        level_of(&self.edges, at, fades)
    }

    /// A stream may turn out shorter than its header said: the end moves
    /// to its last frame.
    pub(super) fn limit(&mut self, frames: usize) {
        self.file_end = frames;
        self.loops.end = self.loops.end.min(frames);
    }

    /// The blend at the voice's end, `frames` long at the output, at the rate of now.
    pub(super) fn blend_end(&mut self, frames: u32, rate: f32) {
        self.end_blend = (f64::from(frames) * f64::from(rate)).ceil() as usize;
    }

    /// File frames up to where playback ends (without loops, so from a gap as if that were left now).
    #[inline]
    pub(super) fn left(&self, loops: &[LoopRegion]) -> usize {
        self.outro.unwrap_or_else(|| {
            let from = self.gap.and_then(|_| self.fading_end(loops)).map_or(self.pos, |layer| layer.pos);
            self.loops.end.saturating_sub(from)
        })
    }

    /// The end of a pass that fades into the gap, if playback can go on from there: not past the start of the next loop.
    fn fading_end(&self, loops: &[LoopRegion]) -> Option<Layer> {
        let next_start = loops.get(self.loops.current + 1).map_or(usize::MAX, |next| next.start);
        self.layer.filter(|layer| layer.full == 0 && layer.pos <= next_start)
    }

    pub(super) fn loop_pass(&self, loops: &[LoopRegion]) -> Option<LoopPass> {
        self.loops.loop_pass(loops, self.pos as f64)
    }

    /// Where it reads next, for what delivers the frame later than it is read. Call after [`Head::prepare`].
    #[inline]
    pub(super) fn spot(&self, loops: &[LoopRegion]) -> Spot {
        let gap = self.gap.map_or(0, |gap| u32::try_from(gap).unwrap_or(u32::MAX));
        Spot {
            pos: self.pos,
            current: self.loops.current as u32,
            pass: self.loops.pass,
            gap,
            seeks: self.seeks,
            repeated: self.repeated(loops),
        }
    }

    /// How far the time that runs on through loops is ahead of the position, file frames.
    #[inline]
    pub(super) fn repeated(&self, loops: &[LoopRegion]) -> i64 {
        let over = self.gap.and_then(|left| loops.get(self.loops.current).map(|l| gap_over(l, left)));
        self.repeated + over.unwrap_or(0)
    }

    /// The loop and pass the head was in at `spot`.
    pub(super) fn pass_at(&self, loops: &[LoopRegion], spot: Spot) -> Option<LoopPass> {
        let there = LoopState { current: spot.current as usize, pass: spot.pass, ..self.loops };
        there.loop_pass(loops, spot.pos as f64)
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
        let onward = self.way_on(loops);
        if let Some((to, crossfade)) = self.loops.exit_loop(loops, marks, exit, all, stop, self.pos as f64) {
            self.leave_by_jump(loops, to, crossfade, onward);
        } else if onward.is_some()
            && self.outro.is_none()
            && !self.loops.loop_ahead(loops)
            && self.left(loops) < self.end_blend
        {
            // Too near the end for the blend there: that goes past it.
            self.loops.jump_at = None;
            (self.outro, self.onward) = (Some(self.end_blend), onward);
            self.loops.leave_loop(loops);
        }
    }

    /// See [`LoopState::hold_again`]. Not once the fade at the end is heard: the level would jump.
    pub(super) fn hold_loops(&mut self, from: usize) {
        let fades =
            self.last_pass == Some(true) && self.edges.in_end_fade(self.pos as f64, self.loops.end as f64);
        if !fades && self.outro.is_none() {
            self.loops.hold_again(from);
        }
    }

    /// How what is heard goes on past the end of the loop it is in, if that holds. To be asked before the loops are told
    /// of a jump.
    fn way_on(&self, loops: &[LoopRegion]) -> Option<Onward> {
        if self.outro.is_some() {
            return self.onward;
        }
        let l = self.loops.current_loop(loops).filter(|l| (l.start..=l.end).contains(&self.pos))?;
        let blend = self.file_end.saturating_sub(l.end).min(self.crossfade as usize);
        let start = (l.gap() == 0).then_some(l.start);
        (self.loops.holds() && self.gap.is_none()).then_some(Onward { start, end: l.end, blend })
    }

    /// Jumps to the end `to` of the loop it is in, which is released.
    fn leave_by_jump(&mut self, loops: &[LoopRegion], to: usize, crossfade: u32, onward: Option<Onward>) {
        let over = self.repeated(loops) - self.repeated;
        self.jump_near(to, crossfade, self.loops.current + 1 < loops.len(), onward);
        if self.gap.is_none() {
            self.repeated += over;
        }
        if self.outro.is_some() {
            self.loops.leave_loop(loops);
        }
    }

    /// Moves to `to`, see [`LoopState::seek`]. The crossfade waits up to `wait` frames until `to` is loaded:
    /// into silence it would click where that ends.
    pub(super) fn seek(
        &mut self,
        loops: &[LoopRegion],
        to: usize,
        crossfade: u32,
        rearm: bool,
        buffer: &AudioBuffer,
        wait: usize,
    ) {
        self.seeks = self.seeks.wrapping_add(1);
        let onward = self.way_on(loops);
        let repeated = self.repeated;
        self.loops.seek(loops, to, rearm);
        self.jump_near(to, crossfade, self.loops.loop_ahead(loops), onward);
        // (Within a later pass the time goes along.)
        self.repeated = if self.loops.is_later_pass(loops, to as f64) { repeated } else { 0 };
        if self.held == 0
            && !self.is_loaded(buffer)
            && self.outro.is_none()
            && (self.tails[0].is_some() || self.rise.is_some())
        {
            self.held = wait;
        }
        if self.outro.is_some() {
            return;
        }
        // The fades as they are there; on a later pass the fade-in goes on.
        (self.last_pass, self.end_from) = (None, None);
        if !self.loops.is_later_pass(loops, self.pos as f64) {
            self.ahead = 0;
        }
        self.update_edges(loops);
    }

    /// Reads on `by` frames from where it is, crossfading, with everything else as it was: loops, their passes, pending
    /// exits and the fades. Only where playback simply runs around both places, and all of it is loaded; false where
    /// nothing was done.
    pub(super) fn shift(
        &mut self,
        loops: &[LoopRegion],
        by: i64,
        crossfade: u32,
        buffer: &AudioBuffer,
    ) -> bool {
        let blended = self.tails[0].is_some() || self.is_layered() || self.rise.is_some();
        if blended || self.held > 0 || self.gap.is_some() || self.outro.is_some() || self.loops.stop_request {
            return false;
        }
        let Some(to) = usize::try_from(by)
            .map_or_else(|_| self.pos.checked_sub(by.unsigned_abs() as usize), |by| self.pos.checked_add(by))
        else {
            return false;
        };
        let first = to.min(self.pos);
        let Some(last) = to.max(self.pos).checked_add(crossfade as usize) else { return false };
        let mut from = self.loops.current.checked_sub(1).and_then(|i| loops.get(i)).map_or(0, |l| l.end);
        let mut until = self.loops.end.saturating_sub(self.end_blend);
        if let Some(l) = self.loops.current_loop(loops) {
            until = until.min(l.end - l.overlap(self.crossfade).min(l.end));
            if self.loops.is_later_pass(loops, self.pos as f64) {
                from = l.start;
            }
        }
        if let Some((mark, _)) = self.loops.jump_at {
            until = until.min(mark);
        }
        let ready = |at: usize| buffer.is_ready_at(at);
        if first < from
            || last >= until
            || ![to, to.saturating_add(READY_AHEAD).min(last)].into_iter().all(ready)
        {
            return false;
        }
        if crossfade > 0 {
            let (pos, fades) = (self.pos, self.fades());
            self.add_tail(Tail {
                pos,
                onward: None,
                fades,
                level: 1.0,
                remaining: crossfade,
                total: crossfade,
            });
        }
        self.jumps = self.jumps.wrapping_add(1);
        self.pos = to;
        true
    }

    /// Lets the crossfade of a jump begin once the place it went to is loaded.
    pub(super) fn follow_data(&mut self, buffer: &AudioBuffer) {
        if self.held > 0 && self.is_loaded(buffer) {
            self.held = 0;
        }
    }

    /// Whether it can play from where it is, also if that is shortly before a part of its own.
    fn is_loaded(&self, buffer: &AudioBuffer) -> bool {
        let soon = (self.pos + READY_AHEAD).min(self.loops.end.saturating_sub(1)).max(self.pos);
        buffer.is_ready_at(self.pos) && buffer.is_ready_at(soon)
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
        if !ran || self.held > 0 || heard.gap.is_some() || self.gap.is_some() || self.is_layered() {
            return false;
        }
        self.pos = heard.pos;
        (self.tails, self.rise) = ([None; TAILS], None);
        true
    }

    /// Jumps to `to`, or to the end where nothing but the blend there follows (and no `loop_ahead`): that is no more to
    /// crossfade to than the end itself.
    fn jump_near(&mut self, to: usize, crossfade: u32, loop_ahead: bool, onward: Option<Onward>) {
        let near = crossfade > 0 && !loop_ahead && to + self.end_blend > self.loops.end;
        self.jump(if near { self.loops.end } else { to }, crossfade, onward);
    }

    /// Jumps to `to`. What fades out goes `onward` if the file ends before that is done.
    fn jump(&mut self, to: usize, crossfade: u32, onward: Option<Onward>) {
        self.jumps = self.jumps.wrapping_add(1);
        // What still sounds in a gap is the pass that fades out there, and what jumps before it left.
        let left = match self.gap {
            Some(_) => {
                let tails = self.tails.iter().flatten().map(|tail| tail.remaining);
                tails.chain(self.layers().map(|layer| layer.remaining)).max().unwrap_or(0) as usize
            }
            None => self.outro.unwrap_or(self.loops.end.saturating_sub(self.pos)),
        };
        let past = std::mem::take(&mut self.past);
        (self.outro, self.onward) = (None, None);
        if crossfade > 0 && self.end_blend > 0 && (left > 0 || onward.is_some()) && to >= self.loops.end {
            // Nothing follows that it could crossfade to.
            if past > 0 || left < self.end_blend {
                (self.onward, self.past) = (onward, past);
            }
            self.outro = Some(if self.onward.is_some() { self.end_blend } else { self.end_blend.min(left) });
            self.gap = self.gap.map(|_| left);
            return;
        }
        // A pass playing on under this one fades out with the crossfade.
        for layer in self.older.iter_mut().chain([&mut self.layer]).flatten().filter(|layer| layer.full > 0) {
            let there = self.file_end.saturating_sub(layer.pos);
            layer.full = 0;
            layer.remaining = u32::try_from(there).map_or(crossfade, |there| crossfade.min(there));
            layer.total = layer.remaining;
        }
        self.drop_done_layers();
        if crossfade == 0 {
            self.held = 0;
        }
        if self.held > 0 {
            // Nothing was heard yet of where it is, so it crossfades from what still is.
            self.gap = None;
        } else if self.gap.take().is_some() {
            // Silent until now: nothing to crossfade from, the head fades in.
            self.rise = (crossfade > 0).then_some((0, crossfade));
        } else {
            let there = u32::try_from(self.file_end.saturating_sub(self.pos)).unwrap_or(u32::MAX);
            let onward = onward.filter(|_| past > 0 || there < crossfade);
            let (pos, fades) = (self.pos + past, self.fades());
            if crossfade > 0 {
                let level = self.risen();
                self.add_tail(Tail { pos, onward, fades, level, remaining: crossfade, total: crossfade });
            } else {
                self.tails = [None; TAILS];
            }
            self.rise = None;
        }
        self.go_to(to);
    }

    /// Moves to `to`, where the fade-in goes on.
    fn go_to(&mut self, to: usize) {
        self.ahead += self.pos as i64 - to as i64;
        self.repeated += self.pos as i64 - to as i64;
        self.pos = to;
    }

    /// How far the head has come in after a gap or under another pass.
    fn risen(&self) -> f32 {
        self.rise.map_or(1.0, |(done, total)| done as f32 / total as f32)
    }

    /// How much of the head is heard beside its tails.
    fn head_level(&self) -> f32 {
        self.tails.iter().flatten().fold(self.risen(), |level, tail| level * (1.0 - tail.weight()))
    }

    /// With no place left the faintest makes room.
    fn add_tail(&mut self, tail: Tail) {
        let free = self.tails.iter().position(Option::is_none).unwrap_or_else(|| {
            let weights = self.tails.iter().map(|tail| tail.map_or(0.0, |tail| tail.weight()));
            let faintest = weights.enumerate().min_by(|(_, a), (_, b)| a.total_cmp(b));
            self.tails[faintest.map_or(0, |(i, _)| i)..].rotate_left(1);
            TAILS - 1
        });
        self.tails[free] = Some(tail);
    }

    /// All that is added on top.
    fn layers(&self) -> impl Iterator<Item = &Layer> {
        self.older.iter().chain([&self.layer]).flatten()
    }

    #[inline]
    fn is_layered(&self) -> bool {
        self.layer.is_some() || self.older[0].is_some()
    }

    /// Puts `layer` in the place of the one there, which goes on until it is over. With no place left the faintest is
    /// dropped.
    fn set_layer(&mut self, layer: Option<Layer>) {
        if let Some(before) = std::mem::replace(&mut self.layer, layer) {
            let free = self.older.iter().position(Option::is_none).unwrap_or_else(|| {
                let weights = self.older.iter().map(|older| older.map_or(0.0, |older| older.weight()));
                let faintest = weights.enumerate().min_by(|(_, a), (_, b)| a.total_cmp(b));
                self.older[faintest.map_or(0, |(i, _)| i)..].rotate_left(1);
                OLDER - 1
            });
            self.older[free] = Some(before);
        }
    }

    fn drop_done_layers(&mut self) {
        self.layer = self.layer.filter(|layer| !layer.done());
        let mut kept = 0;
        for i in 0..OLDER {
            let Some(layer) = self.older[i].take() else { break };
            if !layer.done() {
                self.older[kept] = Some(layer);
                kept += 1;
            }
        }
    }

    /// All tails one frame on.
    #[inline]
    fn step_tails(&mut self) {
        if self.held > 0 {
            self.tails.iter_mut().flatten().for_each(|tail| tail.pos += 1);
            return;
        }
        let mut kept = 0;
        for i in 0..TAILS {
            let Some(tail) = self.tails[i].take() else { break };
            if tail.remaining > 1 {
                self.tails[kept] = Some(Tail { pos: tail.pos + 1, remaining: tail.remaining - 1, ..tail });
                kept += 1;
            }
        }
    }

    /// Back to the start of loop `l` for a new pass, fading in over the
    /// crossfade: after a gap, or with the pass before playing on (`layer`).
    fn restart_pass(&mut self, l: LoopRegion, layer: Option<Layer>) {
        if layer.is_some() {
            self.set_layer(layer);
        }
        self.jumps = self.jumps.wrapping_add(1);
        if self.gap.take().is_some() {
            self.repeated += l.gap() as i64;
        }
        self.rise = (self.crossfade > 0).then_some((0, self.crossfade));
        self.go_to(l.start);
        self.loops.count_pass();
    }

    /// The loop was released during its gap: playback goes on past its end,
    /// from where the pass's end fading into the gap has got to (rising from
    /// its level), or else from the end, fading in. Where that end was not
    /// heard in full, or beside the tails of a jump, it fades on while the
    /// same frames come in over it.
    fn leave_gap(&mut self, loops: &[LoopRegion]) {
        if self.pos >= self.loops.end {
            return self.jump(self.loops.end, self.crossfade, None);
        }
        let (from, over) = (self.pos, self.repeated(loops) - self.repeated);
        self.gap = None;
        match self.fading_end(loops) {
            Some(layer) if layer.level < 1.0 || self.tails[0].is_some() => {
                self.pos = layer.pos;
                self.rise = Some((0, layer.total));
            }
            Some(layer) => {
                self.layer = None;
                self.pos = layer.pos;
                self.rise = (layer.remaining < layer.total).then_some((layer.remaining, layer.total));
            }
            None => self.rise = (self.crossfade > 0).then_some((0, self.crossfade)),
        }
        self.repeated += over + from as i64 - self.pos as i64;
    }

    /// Takes jumps at a mark and at a loop end; false once the end is reached.
    #[inline]
    pub(super) fn prepare(&mut self, loops: &[LoopRegion]) -> bool {
        if let Some((at, crossfade)) = self.loops.jump_at
            && self.pos == at
        {
            self.loops.jump_at = None;
            if let Some(l) = self.loops.current_loop(loops) {
                self.leave_by_jump(loops, l.end, crossfade, None);
            }
        }
        if self.outro.is_some() {
            // (The fades count as they did.)
            let goes_on = self.gap.is_some() || self.onward.is_some() || self.pos < self.loops.end;
            return self.outro != Some(0) && goes_on;
        }
        // A negative delay: the next pass starts before this one ends, and
        // this one plays on under it.
        if let Some(l) = self.loops.current_loop(loops)
            && self.loops.holds()
            && let overlap = l.overlap(self.crossfade)
            && overlap > 0
            && self.pos == l.end - overlap
        {
            let layer = Layer {
                pos: self.pos,
                fades: self.fades(),
                level: self.head_level(),
                full: overlap,
                remaining: self.crossfade,
                total: self.crossfade,
            };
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
                if self.outro.is_some() {
                    return true;
                }
            } else if l.gap() > 0 {
                match self.gap {
                    // The pass is over: silence, while its end fades out.
                    None => {
                        self.gap = Some(l.gap());
                        let layer = (self.crossfade > 0).then_some(Layer {
                            pos: l.end,
                            fades: self.fades(),
                            level: self.head_level(),
                            full: 0,
                            remaining: self.crossfade,
                            total: self.crossfade,
                        });
                        self.set_layer(layer);
                    }
                    Some(0) => self.restart_pass(l, None),
                    Some(_) => {}
                }
            } else {
                // Only as long as there is something to fade out. With nothing at all the pass before goes on as the new
                // one does, so that a loop of the whole file has no dip and only the fades' level blends.
                let (crossfade, onward) = match u32::try_from(self.file_end.saturating_sub(self.pos)) {
                    Ok(0) => (self.crossfade, self.way_on(loops)),
                    Ok(there) => (self.crossfade.min(there), None),
                    Err(_) => (self.crossfade, None),
                };
                self.jump(l.start, crossfade, onward);
                self.loops.count_pass();
            }
        }
        self.update_edges(loops);
        self.gap.is_some() || self.pos < self.loops.end
    }

    /// The loop it is in or comes to and the pass through it (1 behind the last loop).
    pub(super) fn place(&self, loops: &[LoopRegion]) -> (usize, u32) {
        (self.loops.current, if self.loops.current < loops.len() { self.loops.pass } else { 1 })
    }

    /// Goes ahead at once, at most `most` frames, to where it would jump next, without reading (for a copy that is only
    /// to find out where the head will be: its fades are not kept up). `None` once nothing follows but the blend at the
    /// end, or where the voice stops.
    pub(super) fn leap(&mut self, loops: &[LoopRegion], most: usize) -> Option<Leap> {
        if !self.prepare(loops) || self.outro.is_some() || self.loops.stop_request {
            return None;
        }
        let run = match self.gap {
            Some(left) => left,
            None => {
                let around = self.loops.current_loop(loops);
                let next_pass = around
                    .filter(|_| self.loops.holds())
                    .map(|l| l.end - l.overlap(self.crossfade).min(l.end - l.start));
                let mark = self.loops.jump_at.map(|(mark, _)| mark);
                let ends = [around.map(|l| l.end), next_pass, mark, Some(self.loops.end)];
                ends.into_iter().flatten().filter(|end| *end > self.pos).min()? - self.pos
            }
        };
        let frames = run.min(most);
        let leap = Leap {
            frames,
            place: self.place(loops),
            head: self.gap.is_none().then(|| self.pos..self.pos + frames),
            under: self.layer.filter(|l| l.full > 0).map(|l| l.pos..l.pos + l.full.min(frames)),
        };
        match &mut self.gap {
            Some(left) => *left -= frames,
            None => self.pos += frames,
        }
        self.older.iter_mut().chain([&mut self.layer]).flatten().for_each(|layer| layer.skip(frames));
        self.drop_done_layers();
        Some(leap)
    }

    /// The frame at the position (silent in a gap, blended with the tails of
    /// jumps, with a layer added), then one ahead.
    #[inline]
    pub(super) fn read(&mut self, buffer: &AudioBuffer) -> (f32, f32) {
        if self.gap.is_none() && self.rise.is_none() && !self.is_layered() && self.tails[0].is_none() {
            let (sample, level) = self.read_head(buffer);
            // Without fades the frames are read untouched.
            if self.edges.is_none() { sample } else { (sample.0 * level, sample.1 * level) }
        } else {
            self.read_blended(buffer)
        }
    }

    /// The frame at the position and the level the fades give it, then one ahead.
    #[inline]
    fn read_head(&mut self, buffer: &AudioBuffer) -> ((f32, f32), f32) {
        let sample = match self.onward {
            _ if self.held > 0 => (0.0, 0.0),
            Some(onward) => onward.frame(buffer, self.pos + self.past),
            None => buffer.frame(self.pos),
        };
        if !self.edges.is_none() {
            self.edge = self.level_at(self.pos, self.fades());
        }
        self.step();
        (sample, self.edge)
    }

    /// [`Head::read`] in a gap, during a rise, with tails or with a layer.
    fn read_blended(&mut self, buffer: &AudioBuffer) -> (f32, f32) {
        let frames = buffer.frames();
        let faded = !self.edges.is_none();
        if self.held > 0 {
            // What plays on must still have room for its crossfade.
            let end = self.loops.end.min(frames);
            let room = self
                .tails
                .iter()
                .flatten()
                .all(|tail| tail.onward.is_some() || tail.pos + (tail.remaining as usize) < end);
            self.held = if room { self.held - 1 } else { 0 };
        }
        let (head, mut level) = match self.gap.as_mut() {
            Some(left) if *left > 0 => {
                *left -= 1;
                self.outro = self.outro.map(|left| left.saturating_sub(1));
                ((0.0, 0.0), 1.0)
            }
            _ => self.read_head(buffer),
        };
        if self.gap.is_none()
            && let Some((done, total)) = self.rise
        {
            level *= done as f32 / total as f32;
            if self.held == 0 {
                self.rise = (done + 1 < total).then_some((done + 1, total));
            }
        }
        let (mut l, mut r) = (head.0 * level, head.1 * level);
        if self.tails[0].is_some() {
            // Each crossfades with what is heard of the jumps after it.
            for tail in self.tails.iter().rev().flatten() {
                let (tl, tr) = tail.frame(buffer);
                let level = tail.level * if faded { self.level_at(tail.pos, tail.fades) } else { 1.0 };
                let w = tail.weight();
                l = l * (1.0 - w) + tl * level * w;
                r = r * (1.0 - w) + tr * level * w;
            }
            self.step_tails();
        }
        if self.is_layered() {
            let edges = &self.edges;
            for layer in self.older.iter_mut().chain([&mut self.layer]).flatten() {
                let (ll, lr) = if layer.pos < frames { buffer.frame(layer.pos) } else { (0.0, 0.0) };
                let fades = if faded { level_of(edges, layer.pos, layer.fades) } else { 1.0 };
                let w = layer.level * fades * layer.step();
                l += ll * w;
                r += lr * w;
            }
            self.drop_done_layers();
        }
        (l, r)
    }

    #[inline]
    fn step(&mut self) {
        if self.onward.is_some_and(|onward| self.pos >= onward.end) {
            self.past += 1;
        } else {
            self.pos += 1;
        }
        if let Some(left) = &mut self.outro {
            *left = left.saturating_sub(1);
        }
    }

    /// The level of the fades at the position of a live input, then one ahead:
    /// [`Head::read_head`] without a file. A jump only crossfades that level,
    /// as what is heard stays the same input.
    #[inline]
    pub(super) fn pass(&mut self) -> f32 {
        let faded = !self.edges.is_none();
        if faded {
            self.edge = self.level_at(self.pos, self.fades());
        }
        let mut level = self.edge;
        if self.tails[0].is_some() {
            for tail in self.tails.iter().rev().flatten() {
                let of_it = if faded { self.level_at(tail.pos, tail.fades) } else { 1.0 };
                level += (of_it - level) * tail.weight();
            }
            self.step_tails();
        }
        self.step();
        level
    }
}
