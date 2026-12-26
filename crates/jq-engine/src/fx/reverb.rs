//! The reverb: first single reflections, others on each side, then sixteen delay lines feeding each other (a feedback
//! delay network) behind a few all-passes that blur what goes in. Only the room comes out of it.
//!
//! How fast it fades is set for the middle; the treble fades sooner by the damping, the bass always a little. Each line
//! loses what its length stands for, so all of them fade alike at each frequency.

use crate::bus::Frame;
use crate::filter::Cuts;

use super::fill::Onset;
use super::line::{Glide, Glides, Line, flushed, one_pole};
use super::settings::{MAX_PRE_DELAY, Values};

const LINES: usize = 16;
type Lines = [f32; LINES];

/// Lengths of the lines in the largest room, in seconds, in an order in which neighbours differ. The more they are
/// together, the closer the tones the room can ring at lie, and the less one of them is heard by itself.
const LENGTHS: Lines = [
    0.0503, 0.1121, 0.0671, 0.1399, 0.0577, 0.0899, 0.1297, 0.0773, 0.0541, 0.1207, 0.0719, 0.1493, 0.0619,
    0.0967, 0.1039, 0.0833,
];

/// The lines of the smallest room are that much of [`LENGTHS`].
const SMALLEST: f32 = 0.2;

/// First reflections of each side in the largest room, in seconds: ever closer, up to where the lines have set in.
const EARLY: usize = 12;
/// Those that come back upside down.
const TURNED: [[bool; EARLY]; 2] = {
    const T: bool = true;
    const F: bool = false;
    [[F, T, F, F, T, T, F, T, F, F, T, T], [T, F, F, T, F, T, T, F, T, F, F, T]]
};
const REFLECTIONS: [[f32; EARLY]; 2] = [
    [0.0091, 0.0173, 0.0246, 0.0302, 0.0369, 0.0413, 0.0468, 0.0519, 0.0562, 0.0617, 0.0661, 0.0713],
    [0.0119, 0.0158, 0.0227, 0.0288, 0.0341, 0.0395, 0.0442, 0.0497, 0.0548, 0.0590, 0.0643, 0.0692],
];
/// Up to when they stand for what the room gives back.
const EARLY_END: f32 = 0.074;

/// Lengths of the all-passes in seconds: four for each side of what goes into the lines, three for the reflections.
const BLURS: [[f32; 4]; 2] = [[0.0030, 0.0051, 0.0089, 0.0139], [0.0034, 0.0047, 0.0095, 0.0130]];
const EARLY_BLURS: [[f32; 3]; 2] = [[0.0013, 0.0029, 0.0059], [0.0016, 0.0025, 0.0067]];

/// How much an all-pass lets through at once.
const BLUR: f32 = 0.6;

/// Below about this (Hz) it fades in that share of its time.
const BASS_HZ: f32 = 150.0;
const BASS_TIME: f32 = 0.8;

/// Where the damping is what it says (Hz).
const TREBLE_HZ: f32 = 8000.0;

/// Blend over to another pre-delay or size, in seconds.
const BLEND: f32 = 0.05;

/// While a line is read at two places it loses more than it should. So a size on its way is taken up once it stands still
/// for so many frames, or after that many seconds.
const STILL: usize = 2 * CELL;
const PATIENCE: f32 = 0.15;

/// Each line sways by so many seconds either way and by its own number of times per second, so that no tone is left to
/// ring: at most 2 hundredths of a semitone.
const SWAY: f32 = 0.0003;
const SWAYS_PER_SECOND: Lines =
    [0.31, 0.53, 0.42, 0.61, 0.37, 0.57, 0.47, 0.34, 0.59, 0.39, 0.51, 0.29, 0.44, 0.55, 0.33, 0.49];

/// Frames worked out at a time: fewer than any line is long.
const CELL: usize = 32;

/// One value for each frame of a cell, and those of both sides.
type Cell = [f32; CELL];
type Sides = [Cell; 2];

/// How each line takes in its side (even ones the left), and how much of each both sides hear: no two alike, so that
/// both sides differ.
const INTO: Lines = [-1.0, -1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, -1.0, 1.0, -1.0, 1.0, 1.0, -1.0, 1.0, 1.0];
const OUT: [Lines; 2] = [
    [1.0, -1.0, 1.0, -1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, -1.0, -1.0, 1.0, 1.0, -1.0],
    [1.0, 1.0, 1.0, 1.0, -1.0, 1.0, -1.0, -1.0, 1.0, 1.0, -1.0, 1.0, 1.0, 1.0, 1.0, -1.0],
];

/// How much of a level is left after `seconds` if it falls by 60 dB in `decay`.
fn left_after(seconds: f32, decay: f32) -> f32 {
    10f32.powf(-3.0 * seconds / decay)
}

struct AllPass(Line<f32>);

impl AllPass {
    fn new(seconds: f32, rate: f32) -> Self {
        Self(Line::new((seconds * rate).round() as usize))
    }

    fn run(&mut self, samples: &mut [f32]) {
        let length = self.0.len();
        for samples in samples.chunks_mut(length.min(CELL)) {
            let mut held = [0.0; CELL];
            let held = &mut held[..samples.len()];
            self.0.read_on(length, held);
            for (sample, held) in samples.iter_mut().zip(held.iter_mut()) {
                let into = *sample - BLUR * *held;
                *sample = *held + BLUR * into;
                *held = into;
            }
            self.0.write_on(held);
        }
    }
}

/// Where the reflections and the lines are read, in frames.
#[derive(Clone, Copy, PartialEq)]
struct Places {
    size: f32,
    pre_delay: usize,
    reflections: [[usize; EARLY]; 2],
    lines: [usize; LINES],
}

/// How large a room of `size` (0 … 1) is against the largest.
fn scale(size: f32) -> f32 {
    SMALLEST + (1.0 - SMALLEST) * size
}

impl Places {
    fn new(size: f32, pre_delay: f32, rate: f32) -> Self {
        let frames = |seconds: f32| (seconds * scale(size) * rate).round() as usize;
        Self {
            size,
            pre_delay: (pre_delay * rate).round() as usize,
            reflections: REFLECTIONS.map(|side| side.map(frames)),
            // (Never shorter than a cell with what is read around it.)
            lines: LENGTHS.map(|length| frames(length).max(CELL + 4)),
        }
    }
}

pub(super) struct Reverb {
    before: [Line<f32>; 2],
    blurs: [[AllPass; 4]; 2],
    early_blurs: [[AllPass; 3]; 2],
    lines: [Line<f32>; LINES],
    /// Where it is read. It moves by blending over to `next`, and goes on to the newest one asked for once that is done.
    now: Places,
    next: Places,
    wanted: Places,
    blend_left: usize,
    /// Frames since the size wanted moved last, and since it is another than that of the lines.
    still: usize,
    waited: usize,
    /// The decay and damping aimed at last.
    room: Option<[f32; 2]>,
    /// Of each line, where its sway is (0 … 1), how far (frames) it is now, and at the end of the cell.
    sways: Lines,
    from: Lines,
    to: Lines,
    /// Frames of the cell that are over.
    cell: usize,
    /// How much of the treble each line keeps to itself, what of its level it keeps, and what of its bass it loses.
    dull: Glides<LINES>,
    kept: Glides<LINES>,
    lean: Glides<LINES>,
    treble: Lines,
    bass: Lines,
    bass_share: f32,
    /// The levels of the reflections, and how dull they are.
    early: [Glides<EARLY>; 2],
    early_dull: Glide,
    early_treble: Frame,
    /// Level of what goes into it.
    intake: Glide,
    /// Level of what goes into the lines.
    level: Glide,
    cuts: Cuts,
    rate: f32,
}

/// Less than this share of its treble no line keeps: it then lets through what is below 8 Hz. All held back would stand
/// still in it for ever.
const DULLEST: f32 = 1e-3;

/// How much of a line's treble is held back per frame, for it to have only the share `treble` of the middle left at
/// [`TREBLE_HZ`] after one pass.
fn dullness(treble: f32, rate: f32) -> f32 {
    let turn = (std::f32::consts::TAU * TREBLE_HZ.min(rate * 0.49) / rate).cos();
    let power = treble.max(DULLEST).powi(2);
    let (a, b) = (1.0 - power, 1.0 - power * turn);
    // (b² − a², whose difference would get lost in the last digits.)
    a / (b + (power * (1.0 - turn) * (a + b)).sqrt())
}

/// Weights of four neighbouring frames for the place `at` (0 … 1) between the middle ones, the oldest first.
fn between(at: f32) -> [f32; 4] {
    let (a, b, c) = (at + 1.0, at - 1.0, at - 2.0);
    [a * at * b / 6.0, -a * at * c / 2.0, a * b * c / 2.0, -at * b * c / 6.0]
}

/// Every line into all others, which keeps the energy as it is (a Hadamard matrix), in two steps of four times four.
#[inline]
fn mix(lines: &Lines) -> Lines {
    let four = |[a, b, c, d]: [[f32; 4]; 4]| -> [[f32; 4]; 4] {
        let sums: [[f32; 4]; 4] =
            std::array::from_fn(|i| [a[i] + b[i], a[i] - b[i], c[i] + d[i], c[i] - d[i]]);
        std::array::from_fn(|i| {
            let [one, two, three, four] = sums[i];
            [one + three, two + four, one - three, two - four].map(|sum| sum * 0.5)
        })
    };
    let mut rows = [[0.0; 4]; 4];
    rows.as_flattened_mut().copy_from_slice(lines);
    // (Each step turns rows into columns.)
    let mut mixed = [0.0; LINES];
    mixed.copy_from_slice(four(four(rows)).as_flattened());
    mixed
}

/// The sum of the lines, each with its sign.
#[inline]
fn sum(lines: &Lines, signs: &Lines) -> f32 {
    let mut sums = [0.0; 4];
    for (lines, signs) in lines.as_chunks::<4>().0.iter().zip(signs.as_chunks::<4>().0) {
        sums = std::array::from_fn(|i| sums[i] + lines[i] * signs[i]);
    }
    sums.iter().sum()
}

/// Levels of the reflections, and by how much each of them changes per frame.
type Passed = ([f32; EARLY], [f32; EARLY]);

impl Reverb {
    pub(super) fn new(rate: f32) -> Self {
        let places = Places::new(1.0, MAX_PRE_DELAY, rate);
        let swayed = (2.0 * SWAY * rate) as usize + CELL + 8;
        let latest = places.pre_delay + (EARLY_END * rate) as usize;
        Self {
            before: std::array::from_fn(|_| Line::new(latest + CELL + 2)),
            blurs: BLURS.map(|side| side.map(|length| AllPass::new(length, rate))),
            early_blurs: EARLY_BLURS.map(|side| side.map(|length| AllPass::new(length, rate))),
            lines: places.lines.map(|length| Line::new(length + swayed)),
            now: places,
            next: places,
            wanted: places,
            blend_left: 0,
            still: 0,
            waited: 0,
            room: None,
            // (Each somewhere else.)
            sways: std::array::from_fn(|i| (i as f32 * 0.381_966).fract()),
            from: [0.0; LINES],
            to: [0.0; LINES],
            cell: 0,
            dull: Glides::default(),
            kept: Glides::default(),
            lean: Glides::default(),
            treble: [0.0; LINES],
            bass: [0.0; LINES],
            bass_share: one_pole(BASS_HZ, rate),
            early: [Glides::default(); 2],
            early_dull: Glide::default(),
            early_treble: [0.0; 2],
            intake: Glide::at(1.0),
            level: Glide::default(),
            cuts: Cuts::new(rate, (BLEND * rate) as u32),
            rate,
        }
    }

    pub(super) fn aim(&mut self, values: &Values, frames: u32) {
        let [decay, pre_delay, size, damping, low_cut, high_cut, ..] = *values;
        self.cuts.aim(low_cut, high_cut, frames);
        if size != self.wanted.size {
            self.still = 0;
        }
        self.wanted = Places::new(size, pre_delay, self.rate);
        if frames == 0 {
            (self.now, self.next) = (self.wanted, self.wanted);
            (self.blend_left, self.waited) = (0, 0);
        }
        let room = [decay, damping];
        if self.room.replace(room) != Some(room) || frames == 0 {
            self.aim_room(frames);
        }
    }

    /// Sets all that follows from the decay, the damping and the size the lines have, or are on their way to.
    fn aim_room(&mut self, frames: u32) {
        let Some([decay, damping]) = self.room else { return };
        let (decay, size) = (decay.exp2(), self.next.size);
        let treble_decay = decay * (1.0 - damping);
        // What of a level the treble loses beside the middle.
        let treble = |seconds: f32| left_after(seconds, treble_decay) / left_after(seconds, decay).max(1e-30);
        let lengths = LENGTHS.map(|length| length * scale(size));
        let kept = lengths.map(|length| left_after(length, decay));
        self.kept.aim(kept, frames);
        self.dull.aim(lengths.map(|length| dullness(treble(length), self.rate)), frames);
        let lean = lengths.map(|length| left_after(length, decay * BASS_TIME) / left_after(length, decay));
        self.lean.aim(lean.map(|bass| 1.0 - bass), frames);

        // They change no quicker than what is in the lines, so that both together stay as loud all along.
        let turns = if frames == 0 { 0 } else { frames.max((decay * self.rate * 0.15) as u32) };
        // The first reflections have what the room would give back until the lines have set in, each up to half way to
        // the next.
        let after = |seconds: f32| left_after(seconds * scale(size), decay).powi(2);
        for ((levels, times), turned) in self.early.iter_mut().zip(REFLECTIONS).zip(TURNED) {
            let until = |i: usize| times.get(i + 1).map_or(EARLY_END, |next| (times[i] + next) / 2.0);
            levels.aim(
                std::array::from_fn(|i| {
                    let before = if i == 0 { 0.0 } else { until(i - 1) };
                    let level = (after(before) - after(until(i))).max(0.0).sqrt();
                    if turned[i] { -level } else { level }
                }),
                turns,
            );
        }
        self.early_dull.aim(dullness(treble(EARLY_END / 2.0 * scale(size)), self.rate), frames);
        // A long decay gathers more sound, and a side hears all lines: this way the whole is about as loud as what goes
        // in. It is set on the way in, so that what the lines hold stays as loud when the room changes.
        let kept = kept.iter().map(|kept| kept * kept).sum::<f32>() / LINES as f32;
        self.level.aim(((1.0 - kept).max(0.0) / LINES as f32 * after(EARLY_END)).sqrt(), frames);
    }

    pub(super) fn run(&mut self, mut frames: &mut [Frame]) {
        while !frames.is_empty() {
            let wait = self.set_off();
            if self.cell == 0 {
                self.sway();
            }
            let mut count = frames.len().min(CELL - self.cell);
            for end in [self.blend_left, wait, self.early[0].left()] {
                count = if end > 0 { count.min(end) } else { count };
            }
            let (now, later) = frames.split_at_mut(count);
            self.run_cell(now);
            frames = later;
            self.cell = (self.cell + count) % CELL;
            self.still = self.still.saturating_add(count);
            self.waited = if self.wanted.size == self.next.size { 0 } else { self.waited + count };
            if self.blend_left > 0 {
                self.blend_left -= count;
                if self.blend_left == 0 {
                    self.now = self.next;
                }
            }
        }
    }

    /// Begins to blend over to where it is wanted, if it is time for that; gives the frames to wait for it, or 0.
    fn set_off(&mut self) -> usize {
        if self.blend_left > 0 || self.wanted == self.now {
            return 0;
        }
        let patience = (PATIENCE * self.rate) as usize;
        let wait = STILL.saturating_sub(self.still).min(patience.saturating_sub(self.waited));
        let resizes = self.wanted.size != self.now.size && wait == 0;
        let next =
            Places { pre_delay: self.wanted.pre_delay, ..if resizes { self.wanted } else { self.now } };
        if next == self.now {
            return wait;
        }
        (self.next, self.blend_left) = (next, ((BLEND * self.rate) as usize).max(1));
        if resizes {
            self.waited = 0;
            self.aim_room(self.blend_left as u32);
        }
        0
    }

    /// Where the sway of each line goes in the next cell.
    fn sway(&mut self) {
        let depth = SWAY * self.rate;
        self.from = self.to;
        for ((to, at), speed) in self.to.iter_mut().zip(&mut self.sways).zip(SWAYS_PER_SECOND) {
            *at = (*at + speed * CELL as f32 / self.rate).fract();
            // Two parabolas, as good as a sine.
            let turn = 2.0 * *at - 1.0;
            *to = depth * (1.0 + 4.0 * turn * (1.0 - turn.abs()));
        }
    }

    /// What comes out of the lines in the frames of a cell from now on, read at `places`.
    fn read(&self, count: usize, places: &Places, back: &mut [Lines; CELL]) {
        let mut heard = [0.0; CELL + 3];
        for i in 0..LINES {
            let (from, to) = (self.from[i], self.to[i]);
            let whole = from.min(to) as usize;
            let (first, last) = (between(from - whole as f32), between(to - whole as f32));
            let step: [f32; 4] = std::array::from_fn(|k| (last[k] - first[k]) / CELL as f32);
            self.lines[i].read_on(places.lines[i] + whole + 2, &mut heard[..count + 3]);
            let mut sound = [0.0; CELL];
            for (k, (first, step)) in first.into_iter().zip(step).enumerate() {
                let start = first + step * self.cell as f32;
                for (at, sound) in sound.iter_mut().enumerate() {
                    *sound += heard[at + k] * (start + step * at as f32);
                }
            }
            back[..count].iter_mut().zip(sound).for_each(|(back, sound)| back[i] = sound);
        }
    }

    /// Adds the reflections at `places` to `heard`, by the share of them that `shares` gives for each frame.
    fn reflect(&self, places: &Places, levels: &[Passed; 2], shares: &Cell, count: usize, heard: &mut Sides) {
        let mut part = [0.0; CELL];
        for side in 0..2 {
            for (i, &at) in places.reflections[side].iter().enumerate() {
                // Some come across the room.
                let of = if i % 3 == 1 { 1 - side } else { side };
                self.before[of].read_on(places.pre_delay + at + count, &mut part[..count]);
                let (level, step) = (levels[side].0[i], levels[side].1[i]);
                for at in 0..CELL {
                    heard[side][at] += part[at] * (level + step * at as f32) * shares[at];
                }
            }
        }
    }

    /// What goes into the lines, and the reflections.
    fn enter(&mut self, frames: &[Frame], shares: &Cell) -> (Sides, Sides) {
        let count = frames.len();
        let (mut into, mut early) = ([[0.0; CELL]; 2], [[0.0; CELL]; 2]);
        for (at, frame) in frames.iter().enumerate() {
            let intake = self.intake.next();
            (into[0][at], into[1][at]) = (frame[0] * intake, frame[1] * intake);
        }
        let levels = self.early.each_mut().map(|levels| levels.pass(count));
        for (before, into) in self.before.iter_mut().zip(&mut into) {
            before.write_on(&into[..count]);
            before.read_on(self.now.pre_delay + count, &mut into[..count]);
        }
        if self.blend_left > 0 {
            self.reflect(&self.now, &levels, &shares.map(|share| 1.0 - share), count, &mut early);
            self.reflect(&self.next, &levels, shares, count, &mut early);
            for (before, into) in self.before.iter().zip(&mut into) {
                let mut other = [0.0; CELL];
                before.read_on(self.next.pre_delay + count, &mut other[..count]);
                for ((into, other), share) in into.iter_mut().zip(other).zip(shares) {
                    *into += (other - *into) * share;
                }
            }
        } else {
            self.reflect(&self.now, &levels, &[1.0; CELL], count, &mut early);
        }
        for (sound, blurs) in into.iter_mut().zip(&mut self.blurs) {
            blurs.iter_mut().for_each(|blur| blur.run(&mut sound[..count]));
        }
        for at in 0..count {
            let dull = self.early_dull.next();
            for (treble, sound) in self.early_treble.iter_mut().zip(&mut early) {
                *treble = flushed(*treble * dull + sound[at] * (1.0 - dull));
                sound[at] = *treble;
            }
        }
        for (sound, blurs) in early.iter_mut().zip(&mut self.early_blurs) {
            blurs.iter_mut().for_each(|blur| blur.run(&mut sound[..count]));
        }
        (into, early)
    }

    fn run_cell(&mut self, frames: &mut [Frame]) {
        let count = frames.len();
        // How far it has blended over.
        let length = ((BLEND * self.rate) as usize).max(1) as f32;
        let gone = length - self.blend_left as f32;
        let shares: Cell = std::array::from_fn(|at| (gone + at as f32) / length);
        let (into, early) = self.enter(frames, &shares);

        let mut back = [[0.0; LINES]; CELL];
        self.read(count, &self.now, &mut back);
        if self.blend_left > 0 && self.next.size != self.now.size {
            let mut other = [[0.0; LINES]; CELL];
            self.read(count, &self.next, &mut other);
            for ((back, other), share) in back.iter_mut().zip(&other).zip(shares) {
                back.iter_mut().zip(other).for_each(|(back, other)| *back += (other - *back) * share);
            }
        }
        for (at, (frame, back)) in frames.iter_mut().zip(&mut back).enumerate() {
            let (dull, kept, lean) = (self.dull.next(), self.kept.next(), self.lean.next());
            for i in 0..LINES {
                self.treble[i] = self.treble[i] * dull[i] + back[i] * (1.0 - dull[i]);
                let sound = self.treble[i] * kept[i];
                self.bass[i] += self.bass_share * (sound - self.bass[i]);
                back[i] = sound - lean[i] * self.bass[i];
            }
            for side in 0..2 {
                frame[side] = early[side][at] + sum(&self.treble, &OUT[side]);
            }
            let level = self.level.next();
            let mixed = mix(back);
            for i in 0..LINES {
                back[i] = mixed[i] + into[i % 2][at] * level * INTO[i];
            }
        }
        for (i, line) in self.lines.iter_mut().enumerate() {
            let sound: Cell = std::array::from_fn(|at| back[at][i]);
            line.write_on(&sound[..count]);
        }
        for held in self.treble.iter_mut().chain(&mut self.bass) {
            *held = flushed(*held);
        }
        self.cuts.run(frames);
    }

    /// How its echoes set in, if it begins with up to this decay and pre-delay (in seconds).
    pub(super) fn onset(&self, decay: f32, pre_delay: f32) -> Onset {
        let pre_delay = self.now.pre_delay.max(self.next.pre_delay).max((pre_delay * self.rate) as usize);
        let first = REFLECTIONS.map(|side| side[0]).into_iter().fold(0.0, f32::max) * scale(self.now.size);
        let decay = self.room.map_or(decay, |[now, ..]| now.exp2().max(decay));
        Onset {
            first: pre_delay as u32 + (first * self.rate) as u32,
            keep: left_after(1.0 / self.rate, decay).powi(2),
        }
    }

    /// Takes in what it hears from now on from silence up, over `frames`: what begins in the middle of a sound would
    /// otherwise click each time it comes back.
    pub(super) fn begin(&mut self, frames: u32) {
        self.intake = Glide::at(0.0);
        self.intake.aim(1.0, frames);
    }

    pub(super) fn clear(&mut self) {
        self.before.iter_mut().for_each(Line::clear);
        let blurs = self.blurs.as_flattened_mut().iter_mut().chain(self.early_blurs.as_flattened_mut());
        blurs.for_each(|blur| blur.0.clear());
        self.lines.iter_mut().for_each(Line::clear);
        (self.treble, self.bass, self.early_treble) = ([0.0; LINES], [0.0; LINES], [0.0; 2]);
        self.cuts.clear();
        // There is nothing to blend from any more.
        if self.wanted != self.now {
            (self.now, self.next, self.blend_left, self.waited) = (self.wanted, self.wanted, 0, 0);
            self.aim_room(0);
        }
    }

    /// Lowers the room as it still sounds to `level` of what it is.
    pub(super) fn lower(&mut self, level: f32) {
        self.before.iter_mut().for_each(|line| line.lower(level));
        let blurs = self.blurs.as_flattened_mut().iter_mut().chain(self.early_blurs.as_flattened_mut());
        blurs.for_each(|blur| blur.0.lower(level));
        self.lines.iter_mut().for_each(|line| line.lower(level));
        let held = self.treble.iter_mut().chain(&mut self.bass).chain(&mut self.early_treble);
        held.for_each(|held| *held *= level);
        self.cuts.lower(level);
    }

    /// The pre-delay and the way through the longest line and the all-passes.
    pub(super) fn memory(&self) -> u32 {
        let blurs = self.blurs[1].iter().map(|blur| blur.0.len()).sum::<usize>();
        let places = [&self.now, &self.next, &self.wanted].into_iter();
        let way = |places: &Places| places.pre_delay + places.lines.iter().max().copied().unwrap_or(0);
        let swayed = (2.0 * SWAY * self.rate) as usize + 2;
        (places.map(way).max().unwrap_or(0) + swayed + blurs) as u32
    }
}
