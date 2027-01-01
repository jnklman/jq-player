//! Varispeed: reading a voice faster or slower, pitch following, by
//! band-limited (windowed sinc) interpolation between the frames the read
//! head delivers. At a rate of exactly 1 and phase 0 every frame comes out
//! unchanged, so a voice can switch from direct playback without a seam.

use std::f64::consts::PI;
use std::sync::Arc;

/// Zero crossings of the kernel on each side at a rate of at most 1.
const HALF_BASE: usize = 16;
/// Most taps on each side (rates up to [`crate::voice::MAX_RATE`]).
pub(crate) const HALF_MAX: usize = 64;
/// Table resolution: kernel values per zero crossing.
const RESOLUTION: usize = 256;
/// Frames kept around the read position; a power of two.
const RING: usize = 256;
/// Faster than 1, the cutoff sits a little below the new Nyquist frequency,
/// so the kernel's transition band does not fold back.
const ALIAS_MARGIN: f64 = 0.97;

/// One side of the kernel, `sinc(u)` under a Blackman window, for `u` from 0
/// to [`HALF_BASE`] in steps of `1 / RESOLUTION`; exactly 0 at whole `u > 0`.
pub(crate) fn kernel_table() -> Arc<[f32]> {
    (0..=HALF_BASE * RESOLUTION + 1)
        .map(|i| {
            if i == 0 {
                return 1.0;
            }
            if i % RESOLUTION == 0 {
                return 0.0;
            }
            let u = i as f64 / RESOLUTION as f64;
            let t = (u / HALF_BASE as f64).min(1.0);
            let window = 0.42 + 0.5 * (PI * t).cos() + 0.08 * (2.0 * PI * t).cos();
            ((PI * u).sin() / (PI * u) * window) as f32
        })
        .collect()
}

#[inline]
fn kernel(table: &[f32], u: f64) -> f64 {
    let x = u.abs() * RESOLUTION as f64;
    let i = x as usize;
    match (table.get(i), table.get(i + 1)) {
        (Some(&a), Some(&b)) => {
            let f = x - i as f64;
            a as f64 + (b as f64 - a as f64) * f
        }
        _ => 0.0,
    }
}

/// The taps on one side of the output, a frame each from the next, for the kernel at its full width.
struct Taps {
    /// Where the first one is in the table, and how far on to the next value.
    first: usize,
    between: f64,
}

impl Taps {
    /// The first one is `distance` (0…1) away.
    #[inline]
    fn from(distance: f64) -> Self {
        let at = distance * RESOLUTION as f64;
        Self { first: at as usize, between: at - (at as usize) as f64 }
    }

    /// [`kernel`] at the `tap`th.
    #[inline]
    fn weight(&self, table: &[f32], tap: usize) -> f64 {
        let i = self.first + tap * RESOLUTION;
        match table.get(i..i + 2) {
            Some(&[a, b]) => a as f64 + (b as f64 - a as f64) * self.between,
            _ => 0.0,
        }
    }
}

/// How wide the kernel is for a rate, so that nothing folds back.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Band {
    cutoff: f64,
    /// Taps on each side.
    pub(crate) half: usize,
}

impl Band {
    #[inline]
    pub(crate) fn of(rate: f64) -> Self {
        let cutoff = if rate > 1.0 { ALIAS_MARGIN / rate } else { 1.0 };
        Self { cutoff, half: ((HALF_BASE as f64 / cutoff).ceil() as usize).min(HALF_MAX) }
    }
}

/// Where in the file and its loops the head was at a frame it delivered.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Spot {
    pub(crate) pos: usize,
    /// The loop it was in or came to, and the pass through it.
    pub(crate) current: u32,
    pub(crate) pass: u32,
    /// File frames left of the silence between two passes, from this one on; 0 outside of it.
    pub(crate) gap: u32,
    /// Seeks made by then.
    pub(crate) seeks: u32,
    /// How far the time that runs on through loops was ahead of `pos`.
    pub(crate) repeated: i64,
}

/// Frames around the read position, the fractional phase between the
/// frame at `center` and the next, and the place of each frame.
#[derive(Clone, Copy)]
pub(crate) struct Resampler {
    frames: [(f32, f32); RING],
    spots: [Spot; RING],
    /// Frames pushed so far (the next one goes to `pushed % RING`).
    pushed: usize,
    /// Index (in pushed frames) of the frame the output stands at.
    center: usize,
    phase: f64,
    /// Index of the first frame after the voice's end (silence pushed after
    /// it); `None` while the head delivers.
    ended_at: Option<usize>,
}

impl Resampler {
    pub(crate) fn new() -> Self {
        Self {
            frames: [(0.0, 0.0); RING],
            spots: [Spot::default(); RING],
            pushed: 0,
            center: 0,
            phase: 0.0,
            ended_at: None,
        }
    }

    /// Adds the next frame the head delivered (direct playback keeps this
    /// up to date, so a later switch has the frames before the position).
    #[inline]
    pub(crate) fn push(&mut self, frame: (f32, f32), spot: Spot) {
        let i = self.pushed % RING;
        self.frames[i] = frame;
        self.spots[i] = spot;
        self.pushed += 1;
    }

    /// The head has nothing more: what follows is silence.
    pub(crate) fn push_end(&mut self, spot: Spot) {
        if self.ended_at.is_none() {
            self.ended_at = Some(self.pushed);
        }
        self.push((0.0, 0.0), spot);
    }

    /// Starts interpolating at the frame after the last one pushed (where
    /// direct playback would go on); the caller then pushes [`HALF_MAX`]
    /// frames of lookahead and up to one more per output frame.
    pub(crate) fn engage(&mut self) {
        self.center = self.pushed;
        self.phase = 0.0;
    }

    /// Frames still to push before [`Resampler::next_in`] can run.
    #[inline]
    pub(crate) fn wanted(&self) -> usize {
        (self.center + HALF_MAX + 1).saturating_sub(self.pushed)
    }

    /// Frames pushed so far.
    pub(crate) fn pushed(&self) -> usize {
        self.pushed
    }

    /// How far the output is behind the frame pushed next.
    pub(crate) fn behind(&self) -> f64 {
        self.pushed as f64 - self.center as f64 - self.phase
    }

    /// Frames pushed that the output has not reached yet (without the silence
    /// after the end).
    pub(crate) fn ahead(&self) -> usize {
        self.ended_at.unwrap_or(self.pushed).saturating_sub(self.center)
    }

    /// True once the output has passed the last real frame.
    pub(crate) fn drained(&self) -> bool {
        self.ended_at.is_some_and(|end| self.center >= end)
    }

    /// The head delivers again (a seek back from its end): the silence
    /// pushed after the end that the output has not reached yet is pushed
    /// again with what the head delivers now.
    pub(crate) fn resume_delivery(&mut self) {
        if let Some(end) = self.ended_at.take() {
            self.pushed = self.pushed.min(end.max(self.center));
        }
    }

    /// Starts afresh at the frame the head delivers next, as if engaged on
    /// silence (a seek while nothing is heard): the lookahead pushed from
    /// before is dropped.
    pub(crate) fn restart(&mut self) {
        self.frames = [(0.0, 0.0); RING];
        self.ended_at = None;
        self.engage();
    }

    /// The place the output stands at, which the head has passed already;
    /// `None` while the frame there is not pushed yet (right after engaging).
    pub(crate) fn spot(&self) -> Option<Spot> {
        (self.center < self.pushed).then(|| self.spots[self.center % RING])
    }

    /// [`Resampler::wanted`] for [`Resampler::next_in`] alone, which looks ahead no further than `band` needs.
    #[inline]
    pub(crate) fn wanted_by(&self, band: &Band) -> usize {
        (self.center + band.half + 1).saturating_sub(self.pushed)
    }

    /// Goes to the frame the output stands at if it is less than `within` past it: at a rate of exactly 1 every frame
    /// then comes out unchanged.
    #[inline]
    pub(crate) fn snap(&mut self, within: f64) -> bool {
        let near = self.phase < within;
        if near {
            self.phase = 0.0;
        }
        near
    }

    /// Goes to the nearest frame if the output stands less than `within` off it, before or after: as [`Resampler::snap`]
    /// for a rate that comes near 1 from either side.
    #[inline]
    pub(crate) fn settle(&mut self, within: f64) -> bool {
        if self.phase > 1.0 - within {
            self.center += 1;
            self.phase = 0.0;
        }
        self.snap(within)
    }

    /// Whether the head has nothing more to deliver.
    pub(crate) fn is_ending(&self) -> bool {
        self.ended_at.is_some()
    }

    /// The output frame at the current position, then steps `rate` frames
    /// ahead. Call only with [`Resampler::wanted`] at 0, or [`Resampler::wanted_by`] for `band`. That is given apart, as for
    /// a rate that moves a little around a nominal one it stays that of the nominal one, or the sound would change with it.
    #[inline]
    pub(crate) fn next_in(&mut self, table: &[f32], rate: f64, band: &Band) -> (f32, f32) {
        let out = if self.phase == 0.0 && rate == 1.0 {
            self.frames[self.center % RING]
        } else {
            let Band { cutoff, half } = *band;
            let (mut l, mut r, mut sum) = (0.0f64, 0.0f64, 0.0f64);
            let mut add = |offset: isize, weight: f64| {
                let (fl, fr) = self.frames[(self.center as isize + offset) as usize % RING];
                l += fl as f64 * weight;
                r += fr as f64 * weight;
                sum += weight;
            };
            if cutoff == 1.0 {
                // The taps are whole steps of the table apart, so all of a side lie at the same place between two values.
                let before = Taps::from(self.phase);
                let after = Taps::from(1.0 - self.phase);
                for tap in 0..half {
                    add(-(tap as isize), before.weight(table, tap));
                    add(tap as isize + 1, after.weight(table, tap));
                }
            } else {
                for k in 0..2 * half {
                    let offset = k as isize - half as isize + 1;
                    add(offset, kernel(table, (offset as f64 - self.phase) * cutoff));
                }
            }
            // Normalized, so the level stays exact at every phase.
            if sum.abs() > 1e-9 { ((l / sum) as f32, (r / sum) as f32) } else { (0.0, 0.0) }
        };
        self.phase += rate;
        let whole = self.phase.floor();
        self.center += whole as usize;
        self.phase -= whole;
        out
    }
}
