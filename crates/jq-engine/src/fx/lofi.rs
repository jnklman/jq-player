//! What an old or cheap device does to a sound: the drive of a small speaker or a carbon microphone, the noise it makes
//! by itself, and crackle. It stands before an equalizer, which narrows what it gives.
//!
//! The curve of the drive ([`Drive`]) is worked out between one sample and the next and not at each (antiderivative
//! anti-aliasing): far less of what it adds is folded back from above half the sample rate, without a delay and at the
//! cost of a square root. In place of oversampling, whose filters would shift the phase of what the dry signal is heard
//! beside.
//!
//! Behind it come few samples and bits ([`Grit`]), as in a telephone line, whose microphone was distorted before. Noise and
//! crackle are added last and stay clean of both.
//!
//! They are the same on both sides, as from a device with a single speaker. They are heard only while
//! something is given to the chain ([`Bed`]), so they make no tail.

use crate::bus::Frame;

use super::grit::Grit;
use super::line::{Glide, one_pole};
use super::settings::Values;

/// The level (−14 dBFS) that comes out as loud as it goes in whatever the drive: what is quieter is raised by it, what
/// is louder lowered. Speech and music at usual levels stay about as loud.
const PIVOT: f64 = 0.2;

/// How far the curve leans to one side, which gives even harmonics as well, strongest at a medium drive.
const LEAN: f64 = 0.4;

/// Below this (Hz) what the drive adds is taken away: a curve that leans shifts the middle of the signal.
const LOWEST: f32 = 10.0;

/// How loud something is by its share, 0 … 1: up to the middle that of a good old device, heard in rests only, and from
/// there on up to a broken one.
struct Scale {
    /// What it grows by evenly: nearly all there is up to the middle.
    faint: f32,
    /// What it reaches at the end, by so high a power that it is about even steps in dB from the middle on.
    most: f32,
    power: i32,
}

impl Scale {
    fn at(&self, share: f32) -> f32 {
        self.faint * share + self.most * share.powi(self.power)
    }
}

/// The RMS of the noise: −94 dBFS in the middle, −40 at the end.
const NOISE: Scale = Scale { faint: 2.2e-5, most: 0.01, power: 10 };
/// What brings that of [`Hiss`] to 1.
const HISS_RMS: f32 = 1.101;

/// The peak of the loudest clicks: −57 dBFS in the middle, −22 at the end.
const CLICK: Scale = Scale { faint: 0.0024, most: 0.08, power: 8 };
/// Clicks per second at most. (Old records have up to 2000, of which only the strongest are heard one by one.)
const CLICKS: f32 = 340.0;
/// How far the quietest are below the loudest, 40 dB: half as loud, there are twice as many. So most of them are a rustle
/// and few stand out.
const SPREAD: f32 = 100.0;

/// Up to this what is left of a click or of the middle of the signal is none.
const NOTHING: f32 = 1e-9;

/// The curve for a drive: `a` is how far a sample goes along it, `gain` what comes out of it at the end.
#[derive(Clone, Copy)]
struct Drive {
    a: f64,
    gain: f64,
}

/// The curve itself, soft and without a corner; [`Drive::between`] knows its integral.
fn bent(x: f64) -> f64 {
    x / (1.0 + x * x).sqrt()
}

impl Drive {
    /// Of a drive of 0 … 1.
    fn of(drive: f32) -> Self {
        let a = (f64::from(drive) * 5.0).exp2() - 1.0;
        let way = bent(a * PIVOT + LEAN) - bent(LEAN - a * PIVOT);
        // (Of none at all what the way there comes to.)
        let gain = if a > 0.0 { 2.0 * PIVOT * a / way } else { (1.0 + LEAN * LEAN).powf(1.5) };
        Self { a, gain }
    }

    /// The mean of the curve from the sample `before` to `now`.
    #[inline]
    fn between(self, before: f64, now: f64) -> f64 {
        let Self { a, gain } = self;
        let (from, to) = (a * before + LEAN, a * now + LEAN);
        let mean = (from + to) / ((1.0 + from * from).sqrt() + (1.0 + to * to).sqrt());
        // The mean itself takes a little treble: as much as is not bent yet is given back.
        gain * (mean - bent(LEAN)) / a + (now - before) * 0.5 / (1.0 + a)
    }
}

/// Random numbers, always the same for a seed.
struct Dice(u64);

impl Dice {
    fn new(seed: u64) -> Self {
        // (Neighbouring seeds give nothing alike, and 0 would stay 0.)
        let mixed = (seed ^ 0x9e37_79b9_7f4a_7c15).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        Self((mixed ^ mixed >> 31) | 1)
    }

    /// Two numbers, 0 … 1.
    #[inline]
    fn roll(&mut self) -> [f32; 2] {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        // (The lowest bits are the poorest.)
        [self.0 >> 40, self.0 >> 16 & 0xff_ffff].map(|bits| bits as f32 / (1 << 24) as f32)
    }
}

/// Noise that falls by 3 dB per octave, as that of tapes, valves and radio does and as hearing takes for even, without
/// the rumble below 100 Hz.
struct Hiss {
    shares: [f32; 3],
    held: [f32; 3],
    level: f32,
}

impl Hiss {
    fn new(rate: f32) -> Self {
        Self {
            shares: [250.0, 3900.0, 100.0].map(|hz| one_pole(hz, rate)),
            held: [0.0; 3],
            // As loud at each frequency whatever the sample rate.
            level: (rate / 48_000.0).sqrt() / HISS_RMS,
        }
    }

    /// The next sample from a random number, −1 … 1; its RMS is 1.
    #[inline]
    fn next(&mut self, white: f32) -> f32 {
        let white = white * self.level;
        let [low, high, rumble] = &mut self.held;
        *low += self.shares[0] * (white - *low);
        *high += self.shares[1] * (white - *high);
        let pink = 8.0 * *low + 2.45 * *high + 0.185 * white;
        *rumble += self.shares[2] * (pink - *rumble);
        pink - *rumble
    }
}

/// Clicks: each sets off with a jump, swings to the other side and is gone, so that nothing of it stays as DC.
struct Clicks {
    /// What is left of each per frame, of the thin and of the thicker clicks: the jump, and the swing back.
    keeps: [[f32; 2]; 2],
    held: [[f32; 2]; 2],
}

impl Clicks {
    fn new(rate: f32) -> Self {
        let keep = |seconds: f32| (-1.0 / (seconds * rate)).exp();
        Self { keeps: [[0.0001, 0.0006], [0.0005, 0.003]].map(|of| of.map(keep)), held: [[0.0; 2]; 2] }
    }

    fn is_over(&self) -> bool {
        self.held == [[0.0; 2]; 2]
    }

    /// Sets one off that begins at `peak`, `thick` of it (0 … 1) as a thicker one.
    fn begin(&mut self, peak: f32, thick: f32) {
        for ((held, [jump, swing]), share) in self.held.iter_mut().zip(self.keeps).zip([1.0 - thick, thick]) {
            // (The one is as large below as the other above, and both together begin at the peak.)
            let back = (1.0 - swing) / (1.0 - jump);
            let whole = peak * share / (1.0 - back);
            held[0] += whole;
            held[1] += whole * back;
        }
    }

    #[inline]
    fn next(&mut self) -> f32 {
        let mut sum = 0.0;
        for (held, keeps) in self.held.iter_mut().zip(self.keeps) {
            sum += held[0] - held[1];
            for (held, keep) in held.iter_mut().zip(keeps) {
                *held *= keep;
                if held.abs() < NOTHING {
                    *held = 0.0;
                }
            }
        }
        sum
    }
}

pub(super) struct Lofi {
    /// [`Drive`] while it glides.
    a: Glide,
    gain: Glide,
    before: Frame,
    /// What the drive has shifted the middle of each side by.
    middle: Frame,
    settle: f32,
    grit: Grit,
    noise: Glide,
    hiss: Hiss,
    /// How likely a click is in a frame, and the peak of the loudest.
    likely: Glide,
    loudest: Glide,
    clicks: Clicks,
    dice: Dice,
    rate: f32,
}

impl Lofi {
    /// Its noise is another one for each `seed`; `blend`: frames of a short blend, against clicks.
    pub(super) fn new(rate: f32, seed: u64, blend: u32) -> Self {
        Self {
            a: Glide::default(),
            gain: Glide::default(),
            before: [0.0; 2],
            middle: [0.0; 2],
            settle: one_pole(LOWEST, rate),
            grit: Grit::new(rate, blend),
            noise: Glide::default(),
            hiss: Hiss::new(rate),
            likely: Glide::default(),
            loudest: Glide::default(),
            clicks: Clicks::new(rate),
            dice: Dice::new(seed),
            rate,
        }
    }

    pub(super) fn aim(&mut self, values: &Values, frames: u32) {
        let [drive, noise, crackle, bit_depth, sample_rate, ..] = *values;
        let curve = Drive::of(drive);
        self.a.aim(curve.a as f32, frames);
        self.gain.aim(curve.gain as f32, frames);
        self.grit.aim(bit_depth, sample_rate, frames);
        self.noise.aim(NOISE.at(noise), frames);
        self.likely.aim(CLICKS * crackle * crackle / self.rate, frames);
        self.loudest.aim(CLICK.at(crackle), frames);
    }

    /// `bed`: the level of noise and crackle in each frame ([`Bed`]).
    pub(super) fn run(&mut self, frames: &mut [Frame], bed: &[f32]) {
        self.bend(frames);
        self.grit.run(frames);
        if self.is_noisy() {
            for (frame, level) in frames.iter_mut().zip(bed) {
                let sound = self.sound() * level;
                *frame = frame.map(|sample| sample + sound);
            }
        }
    }

    fn bend(&mut self, frames: &mut [Frame]) {
        if self.a.rests_at(0.0) && self.middle == [0.0; 2] {
            self.before = frames.last().copied().unwrap_or(self.before);
            return;
        }
        for frame in frames {
            let drive = Drive { a: self.a.next().into(), gain: self.gain.next().into() };
            for ((sample, before), middle) in frame.iter_mut().zip(&mut self.before).zip(&mut self.middle) {
                let own = *sample;
                let added = if drive.a > 0.0 {
                    (drive.between(f64::from(*before), f64::from(own)) - f64::from(own)) as f32
                } else {
                    0.0
                };
                *middle += self.settle * (added - *middle);
                if middle.abs() < NOTHING {
                    *middle = 0.0;
                }
                (*before, *sample) = (own, own + (added - *middle));
            }
        }
    }

    /// The next sample of noise and crackle.
    #[inline]
    fn sound(&mut self) -> f32 {
        let [white, luck] = self.dice.roll();
        let hiss = self.hiss.next(white * 2.0 - 1.0) * self.noise.next();
        let (likely, loudest) = (self.likely.next(), self.loudest.next());
        if luck < likely {
            let ([size, thick], [side, _]) = (self.dice.roll(), self.dice.roll());
            let peak = loudest / (1.0 + (SPREAD - 1.0) * size);
            self.clicks.begin(if side < 0.5 { peak } else { -peak }, thick);
        }
        hiss + self.clicks.next()
    }

    /// It makes something by itself, now or soon.
    pub(super) fn is_noisy(&self) -> bool {
        !(self.noise.rests_at(0.0) && self.likely.rests_at(0.0) && self.clicks.is_over())
    }

    /// Frames for which silence may come out of it, beside its noise, before what it still holds does.
    pub(super) fn memory(&self) -> u32 {
        self.grit.memory().max(u32::from(self.middle != [0.0; 2]))
    }

    pub(super) fn clear(&mut self) {
        (self.before, self.middle, self.clicks.held) = ([0.0; 2], [0.0; 2], [[0.0; 2]; 2]);
        self.grit.clear();
    }

    /// Lowers what it still holds of what it has heard to `level` of that.
    pub(super) fn lower(&mut self, level: f32) {
        for held in [&mut self.before, &mut self.middle] {
            *held = held.map(|held| held * level);
        }
        self.grit.lower(level);
    }
}

/// The level of what effects make by themselves (noise, crackle): up while a chain is given something, down after it.
/// It belongs to the chain, as the tail of one effect must not keep the noise of the next.
#[derive(Clone, Copy)]
pub(super) struct Bed {
    level: f32,
    /// How much of the way each frame is, up and at the end of a source, and down on a bus.
    step: f32,
    slow: f32,
    /// Frames it still stays up on a bus, and at most.
    left: u32,
    stay: u32,
}

/// The way up, and down at the end of a source, in seconds.
const EDGE: f32 = 0.02;
/// On a bus it stays for a rest between two sounds that long, and then goes in that time.
const REST: f32 = 0.5;
const FALL: f32 = 0.2;

impl Bed {
    pub(super) fn new(rate: f32) -> Self {
        let step = |seconds: f32| 1.0 / (seconds * rate).max(1.0);
        Self { level: 0.0, step: step(EDGE), slow: step(FALL), left: 0, stay: (REST * rate) as u32 }
    }

    pub(super) fn close(&mut self) {
        (self.level, self.left) = (0.0, 0);
    }

    /// Frames until it is silent if nothing more comes.
    pub(super) fn left(&self) -> u32 {
        // (Never too few: the steps add up to a little less or more than the way.)
        if self.level > 0.0 { self.left + (self.level / self.slow).ceil() as u32 + 1 } else { 0 }
    }

    /// Whether the next frame is `fed`; at the end of a `source` nothing more is to come.
    #[inline]
    pub(super) fn next(&mut self, fed: bool, source: bool) -> f32 {
        self.left = match (fed, source) {
            (true, false) => self.stay,
            (_, true) => 0,
            (false, false) => self.left.saturating_sub(1),
        };
        self.level = if fed || self.left > 0 {
            (self.level + self.step).min(1.0)
        } else {
            (self.level - if source { self.step } else { self.slow }).max(0.0)
        };
        self.level
    }
}
