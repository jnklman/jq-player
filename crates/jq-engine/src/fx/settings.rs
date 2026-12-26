//! What an effect is set to, in units of its own, and as the plain numbers that glide on the audio thread.

use crate::ramp::{Curve, Ramp};

/// Effects in one chain; those beyond are left out.
pub const MAX_EFFECTS: usize = 8;

/// Bands of one equalizer.
pub const MAX_BANDS: usize = 8;

/// The steepest cut: 48 dB per octave.
pub const MAX_ORDER: u32 = 8;

/// Tells the effects of a chain apart, so that a change reaches the right one while it sounds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct EffectId(pub u64);

/// One effect of a chain.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EffectParams {
    pub id: EffectId,
    /// Off, the signal passes it unchanged, and its tail is gone.
    pub on: bool,
    pub settings: EffectSettings,
}

/// What an effect does ([`EffectKind`]) and how much of it is heard. Values out of range are brought into it.
///
/// A limiter and a stereo have no levels: what is set there counts for nothing. Beside the signal itself the ceiling of the
/// one would not hold, and what the other inverts would cancel it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EffectSettings {
    pub kind: EffectKind,
    /// Level of the signal without the effect, 0 … 1.
    pub dry: f32,
    /// Level of what the effect makes of it, 0 … 1. None of them delays the signal, so both fit together.
    pub wet: f32,
}

/// Only the effect.
impl From<EffectKind> for EffectSettings {
    fn from(kind: EffectKind) -> Self {
        kind.mixed(0.0, 1.0)
    }
}

/// The kind of an effect and its values.
///
/// Times are in seconds, frequencies in Hz.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum EffectKind {
    Eq([Option<Band>; MAX_BANDS]),
    /// `time` 0.01 … 4, `feedback` 0 … 0.95; above `high_cut` an echo has less than the one
    /// before it; it is off at 20000.
    Delay {
        time: f32,
        feedback: f32,
        high_cut: f32,
        ping_pong: bool,
    },
    /// `decay` is the time to −60 dB, 0.2 … 12, `pre_delay` 0 … 0.2, `size` (0 … 1) how far its walls are apart,
    /// `damping` (0 … 0.95) by what share of the decay the treble is gone sooner. `low_cut` and `high_cut` act on all
    /// that comes out of it and are off at 20 and 20000.
    Reverb {
        decay: f32,
        pre_delay: f32,
        size: f32,
        damping: f32,
        low_cut: f32,
        high_cut: f32,
    },
    /// `ratio` 1 … 20, `knee_db` 0 … 24: how wide the bend at the threshold is. It goes by what `detector` lets it hear.
    Compressor {
        threshold_db: f32,
        ratio: f32,
        knee_db: f32,
        attack: f32,
        release: f32,
        gain_db: f32,
        detector: DetectorSettings,
    },
    /// Lowers what is quieter than `threshold_db` by `range_db`, −80 … 0, where −80 ([`GATE_SILENCE_DB`]) is silence. It
    /// opens over `attack` (0.0005 … 0.5) and closes over `release` (the time to −60 dB), once the level has been
    /// [`GATE_HYSTERESIS_DB`] below the threshold for `hold` (0.01 … 5). The shortest attack is one that does not click, the
    /// shortest hold one that bass does not fall through between its waves. It goes by what `detector` lets it hear; if
    /// that is [`Key::Nothing`], it stays open. As an expander (`mode`) it lowers by as much as [`GateMode::Expander`] says,
    /// at most by `range_db`.
    Gate {
        mode: GateMode,
        threshold_db: f32,
        range_db: f32,
        attack: f32,
        hold: f32,
        release: f32,
        detector: DetectorSettings,
    },
    /// What an old device makes of a sound: `drive` (0 … 1) bends it; then it is held at `sample_rate` (Hz, 1000 …
    /// [`FULL_SAMPLE_RATE`], where that is off) in steps of `bit_depth` (3 … [`FULL_BIT_DEPTH`], where they are off);
    /// `noise` and `crackle` (0 … 1) are added while there is one: at 0.5 as of a good device, hardly heard. At 0 or off
    /// each changes nothing.
    Lofi {
        drive: f32,
        bit_depth: f32,
        sample_rate: f32,
        noise: f32,
        crackle: f32,
    },
    /// No sample leaves it above `ceiling_db`.
    Limiter {
        ceiling_db: f32,
        release: f32,
    },
    /// The sides changed as `choices` say, then their difference to `width`, 0 (mono) … 2, where 1 changes nothing and
    /// the middle always stays as loud.
    Stereo {
        width: f32,
        choices: StereoChoices,
    },
}

/// What an [`EffectKind::Stereo`] does with the sides, in the order of the fields. By default nothing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StereoChoices {
    pub source: StereoSource,
    /// Left is heard on the right and the other way round.
    pub swap: bool,
    /// The left and the right that come out are inverted in polarity.
    pub invert: [bool; 2],
}

/// Which sides are heard.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StereoSource {
    /// Each where it is.
    #[default]
    Both,
    /// Only the left one, on both sides.
    Left,
    /// Only the right one, on both sides.
    Right,
}

/// So many bits, and samples per second, of a Lo-Fi are all there are: the signal stays as it is.
pub const FULL_BIT_DEPTH: f32 = 16.0;
pub const FULL_SAMPLE_RATE: f32 = 40_000.0;

/// So much below 0 dB the range of a gate is silence.
pub const GATE_SILENCE_DB: f32 = 80.0;

/// By so much the level has to fall below the threshold of a gate for it to close.
pub const GATE_HYSTERESIS_DB: f32 = 4.0;

/// How a gate lowers what is quieter than its threshold.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum GateMode {
    /// All of it by its range.
    #[default]
    Gate,
    /// The more the further it is below: each dB there comes out as so many, 2 … 10.
    Expander(u32),
}

impl GateMode {
    /// So many times what a level lies below the threshold is it lowered; `None` for a gate.
    pub(super) fn power(self) -> Option<i32> {
        match self {
            Self::Gate => None,
            Self::Expander(ratio) => Some(ratio.clamp(2, 10) as i32 - 1),
        }
    }
}

/// What an effect that acts by level hears; nothing of it is heard itself.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DetectorSettings {
    /// Hz, 20 … 20000, where the first is off for the low and the last for the high cut.
    pub low_cut: f32,
    pub high_cut: f32,
    pub key: Key,
}

impl DetectorSettings {
    /// All of the signal.
    pub const WHOLE: Self = Self { low_cut: LOWEST_HZ, high_cut: HIGHEST_HZ, key: Key::Own };
}

/// Where the detector of an effect listens (its side-chain).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Key {
    /// To the signal the effect works on.
    #[default]
    Own,
    /// To the bus in this slot, as it leaves: behind its effects, fader and mute. It is heard 256 frames late,
    /// whatever the busses' order and the length of a callback; so a bus may listen to itself.
    Bus(usize),
    /// To silence, as there is no such bus: a compressor lowers nothing, and a gate stays open.
    Nothing,
}

/// Where in [`Values`] the cuts of a detector are.
const LOW_CUT: usize = 4;
const HIGH_CUT: usize = 5;
/// Where in [`Values`] the width of a stereo is.
pub(super) const WIDTH: usize = 0;
/// Where in [`Values`] the hold of a gate is.
pub(super) const HOLD: usize = 6;

/// The cuts of the detector of an effect that has one.
pub(super) fn detector_cuts(values: &Values) -> [f32; 2] {
    [values[LOW_CUT], values[HIGH_CUT]]
}

/// A band of the equalizer.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Band {
    pub shape: BandShape,
    /// Hz, 20 … 20000.
    pub freq: f32,
    /// −18 … +18; without effect on a cut and a notch.
    pub gain_db: f32,
    /// 0.1 … 10. Of a cut, how far it rises at its frequency: 0.71 makes the flattest one, however steep. Without effect
    /// on one of the first order.
    pub q: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BandShape {
    /// Of that order, 1 … [`MAX_ORDER`]: 6 dB per octave for each.
    LowCut(u32),
    LowShelf,
    Bell,
    /// Takes its frequency out altogether, the less around it the higher the Q.
    Notch,
    HighShelf,
    /// As [`BandShape::LowCut`].
    HighCut(u32),
}

/// Numbers of the kind with the most of them: three for each band, and the levels without and with the effect.
pub(crate) const VALUES: usize = WET + 1;

/// Where in [`Values`] the levels are; of a kind without any always 0 and 1.
pub(crate) const DRY: usize = MAX_BANDS * 3;
pub(crate) const WET: usize = DRY + 1;

/// An effect's values in even steps of what is heard (frequencies, the sample rate, Q and decay as the logarithm
/// to base 2), each in the place [`EffectPart::index`] gives.
pub(crate) type Values = [f32; VALUES];

/// What of an effect can be moved by itself: whether it is on, or one of its numbers. Bands are counted from 0.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum EffectPart {
    /// Between off and on it moves by how much of it is heard, 0 … 1.
    On,
    BandFreq(usize),
    BandGain(usize),
    BandQ(usize),
    Time,
    Feedback,
    Decay,
    PreDelay,
    Size,
    Damping,
    LowCut,
    HighCut,
    Threshold,
    Ratio,
    Knee,
    Range,
    Attack,
    Hold,
    Release,
    Gain,
    Ceiling,
    Drive,
    BitDepth,
    SampleRate,
    Noise,
    Crackle,
    Width,
    Dry,
    Wet,
}

impl EffectPart {
    /// Its place in [`Values`]; that behind them for [`EffectPart::On`]. Those of different kinds share places.
    fn index(self) -> usize {
        match self {
            Self::On => VALUES,
            // (A band that does not exist has the bits of none.)
            Self::BandFreq(band) | Self::BandGain(band) | Self::BandQ(band) if band >= MAX_BANDS => {
                usize::MAX
            }
            Self::BandFreq(band) => band * 3,
            Self::BandGain(band) => band * 3 + 1,
            Self::BandQ(band) => band * 3 + 2,
            Self::Time | Self::Decay | Self::Threshold | Self::Ceiling | Self::Drive => 0,
            Self::Width => WIDTH,
            Self::Feedback | Self::PreDelay | Self::Ratio | Self::Noise | Self::Range => 1,
            Self::Attack | Self::Size | Self::Crackle => 2,
            Self::Release | Self::Damping | Self::BitDepth => 3,
            Self::SampleRate => 4,
            Self::LowCut => LOW_CUT,
            Self::HighCut => HIGH_CUT,
            Self::Gain => 6,
            Self::Hold => HOLD,
            Self::Knee => 7,
            Self::Dry => DRY,
            Self::Wet => WET,
        }
    }

    /// `value` (in the unit of the setting) as a [`Ramp`] of it moves: in even steps of what is heard.
    pub fn scaled(self, value: f32) -> f32 {
        if self.by_factors() { value.max(f32::MIN_POSITIVE).log2() } else { value }
    }

    /// The inverse of [`EffectPart::scaled`].
    pub fn unscaled(self, value: f32) -> f32 {
        if self.by_factors() { value.exp2() } else { value }
    }

    fn by_factors(self) -> bool {
        use EffectPart::*;
        matches!(self, BandFreq(_) | BandQ(_) | Decay | LowCut | HighCut | SampleRate)
    }
}

/// Some [`EffectPart`]s of one effect, whose kind says which numbers they stand for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct EffectParts(u32);

impl EffectParts {
    pub const NONE: Self = Self(0);
    pub(crate) const ALL: Self = Self((1 << (VALUES + 1)) - 1);

    #[must_use]
    pub fn with(self, part: EffectPart) -> Self {
        self.with_index(part.index())
    }

    pub fn contains(self, part: EffectPart) -> bool {
        self.has(part.index())
    }

    pub fn is_empty(self) -> bool {
        self.0 == 0
    }

    #[must_use]
    pub(crate) fn with_index(self, index: usize) -> Self {
        if index <= VALUES { Self(self.0 | 1 << index) } else { self }
    }

    pub(crate) fn has(self, index: usize) -> bool {
        index <= VALUES && self.0 & 1 << index != 0
    }

    #[must_use]
    pub(crate) fn and(self, others: Self) -> Self {
        Self(self.0 | others.0)
    }

    #[must_use]
    pub(crate) fn without(self, others: Self) -> Self {
        Self(self.0 & !others.0)
    }

    /// Takes the first of them out.
    pub(crate) fn pop(&mut self) -> Option<usize> {
        let index = (self.0 != 0).then(|| self.0.trailing_zeros() as usize)?;
        self.0 &= self.0 - 1;
        Some(index)
    }
}

impl FromIterator<EffectPart> for EffectParts {
    fn from_iter<T: IntoIterator<Item = EffectPart>>(parts: T) -> Self {
        parts.into_iter().fold(Self::NONE, Self::with)
    }
}

/// An effect a chain is made with.
#[derive(Clone, Copy)]
pub(crate) struct NewEffect {
    pub(crate) params: EffectParams,
    /// What it has different from the one in the chain before that goes on in its place.
    pub(crate) changed: EffectParts,
    /// Seconds of memory for a delay (see [`EffectSettings::memory`]).
    pub(crate) memory: f32,
}

impl From<EffectParams> for NewEffect {
    fn from(params: EffectParams) -> Self {
        Self { params, changed: EffectParts::ALL, memory: params.settings.memory() }
    }
}

/// What happens to one effect of a chain while that runs.
#[derive(Clone, Copy, Debug)]
pub(crate) enum EffectChange {
    /// Moves `parts` over `frames` to what `params` says; the others go on as they are. What is not heard is there at
    /// once, but for a `fade`.
    Set { params: EffectParams, parts: EffectParts, frames: u32, curve: Curve, fade: bool },
    /// Holds the moves of these parts where they are, or lets them go on. A new move lets go of a part.
    Hold { parts: EffectParts, held: bool },
    /// Ends the moves of these parts where they are, each answered by [`crate::Event::EffectFrozen`].
    Freeze(EffectParts),
    /// Puts a part where the ramp is, to go on along that.
    Put { part: EffectPart, ramp: Ramp },
}

impl EffectParams {
    /// What `next`, of the same kind, has different.
    pub(crate) fn changes(&self, next: &Self) -> EffectParts {
        let (before, after) = (self.settings.values(), next.settings.values());
        let values = (0..VALUES).filter(|&i| before[i] != after[i]);
        let changed = values.fold(EffectParts::NONE, EffectParts::with_index);
        if self.on == next.on { changed } else { changed.with(EffectPart::On) }
    }
}

/// `value` between `min` and `max`, NaN as `min`.
fn sane(value: f32, min: f32, max: f32) -> f32 {
    if value.is_nan() { min } else { value.clamp(min, max) }
}

/// The range of frequencies.
pub(crate) const LOWEST_HZ: f32 = 20.0;
pub(crate) const HIGHEST_HZ: f32 = 20_000.0;

fn log_hz(freq: f32) -> f32 {
    sane(freq, LOWEST_HZ, HIGHEST_HZ).log2()
}

/// The longest delay time and pre-delay.
pub(crate) const MAX_DELAY: f32 = 4.0;
pub(crate) const MAX_PRE_DELAY: f32 = 0.2;

impl EffectKind {
    /// With the signal itself at `dry` and the effect at `wet`.
    pub const fn mixed(self, dry: f32, wet: f32) -> EffectSettings {
        EffectSettings { kind: self, dry, wet }
    }
}

impl EffectSettings {
    /// Whether [`EffectSettings::dry`] and [`EffectSettings::wet`] count.
    fn has_levels(&self) -> bool {
        !matches!(self.kind, EffectKind::Limiter { .. } | EffectKind::Stereo { .. })
    }

    pub(crate) fn values(&self) -> Values {
        let mut values = [0.0; VALUES];
        (values[DRY], values[WET]) =
            if self.has_levels() { (sane(self.dry, 0.0, 1.0), sane(self.wet, 0.0, 1.0)) } else { (0.0, 1.0) };
        let mut put = |list: &[f32]| values[..list.len()].copy_from_slice(list);
        match self.kind {
            EffectKind::Eq(bands) => {
                for (values, band) in values.as_chunks_mut::<3>().0.iter_mut().zip(bands) {
                    if let Some(band) = band {
                        *values = [
                            log_hz(band.freq),
                            sane(band.gain_db, -18.0, 18.0),
                            sane(band.q, 0.1, 10.0).log2(),
                        ];
                    }
                }
            }
            EffectKind::Delay { time, feedback, high_cut, ping_pong } => put(&[
                sane(time, 0.01, MAX_DELAY),
                sane(feedback, 0.0, 0.95),
                0.0,
                f32::from(ping_pong),
                0.0,
                log_hz(high_cut),
            ]),
            EffectKind::Reverb { decay, pre_delay, size, damping, low_cut, high_cut } => put(&[
                sane(decay, 0.2, 12.0).log2(),
                sane(pre_delay, 0.0, MAX_PRE_DELAY),
                sane(size, 0.0, 1.0),
                sane(damping, 0.0, 0.95),
                log_hz(low_cut),
                log_hz(high_cut),
            ]),
            EffectKind::Compressor { threshold_db, ratio, knee_db, attack, release, gain_db, detector } => {
                put(&[
                    sane(threshold_db, -60.0, 0.0),
                    sane(ratio, 1.0, 20.0),
                    sane(attack, 0.0001, 0.5),
                    sane(release, 0.005, 5.0),
                    log_hz(detector.low_cut),
                    log_hz(detector.high_cut),
                    sane(gain_db, 0.0, 24.0),
                    sane(knee_db, 0.0, 24.0),
                ])
            }
            EffectKind::Gate { threshold_db, range_db, attack, hold, release, detector, .. } => put(&[
                sane(threshold_db, -80.0, 0.0),
                sane(range_db, -GATE_SILENCE_DB, 0.0),
                sane(attack, 0.0005, 0.5),
                sane(release, 0.005, 5.0),
                log_hz(detector.low_cut),
                log_hz(detector.high_cut),
                sane(hold, 0.01, 5.0),
            ]),
            EffectKind::Lofi { drive, bit_depth, sample_rate, noise, crackle } => {
                let [drive, noise, crackle] = [drive, noise, crackle].map(|share| sane(share, 0.0, 1.0));
                let sample_rate = sane(sample_rate, 1000.0, FULL_SAMPLE_RATE).log2();
                put(&[drive, noise, crackle, sane(bit_depth, 3.0, FULL_BIT_DEPTH), sample_rate]);
            }
            EffectKind::Limiter { ceiling_db, release } => {
                put(&[sane(ceiling_db, -24.0, 0.0), 0.0, 0.0, sane(release, 0.005, 5.0)]);
            }
            EffectKind::Stereo { width, .. } => {
                // (What is no number is no reason to be mono.)
                values[WIDTH] = if width.is_nan() { 1.0 } else { sane(width, 0.0, 2.0) };
            }
        }
        values
    }

    /// The part whose value is in the place `index`, if effects of this kind have one there.
    pub(crate) fn part_at(&self, index: usize) -> Option<EffectPart> {
        use EffectPart as P;
        match index {
            VALUES => return Some(P::On),
            DRY => return self.has_levels().then_some(P::Dry),
            WET => return self.has_levels().then_some(P::Wet),
            _ => {}
        }
        let parts: &[P] = match self.kind {
            EffectKind::Eq(_) => {
                let band = index / 3;
                return (band < MAX_BANDS)
                    .then(|| [P::BandFreq(band), P::BandGain(band), P::BandQ(band)][index % 3]);
            }
            EffectKind::Delay { .. } => &[P::Time, P::Feedback, P::HighCut],
            EffectKind::Reverb { .. } => &[P::Decay, P::PreDelay, P::Size, P::Damping, P::LowCut, P::HighCut],
            EffectKind::Compressor { .. } => {
                &[P::Threshold, P::Ratio, P::Knee, P::Attack, P::Release, P::Gain, P::LowCut, P::HighCut]
            }
            EffectKind::Gate { .. } => {
                &[P::Threshold, P::Range, P::Attack, P::Hold, P::Release, P::LowCut, P::HighCut]
            }
            EffectKind::Lofi { .. } => &[P::Drive, P::BitDepth, P::SampleRate, P::Noise, P::Crackle],
            EffectKind::Limiter { .. } => &[P::Ceiling, P::Release],
            EffectKind::Stereo { .. } => &[P::Width],
        };
        parts.iter().copied().find(|part| part.index() == index)
    }

    /// Sets one of its numbers; without effect if it has none such.
    pub(crate) fn set(&mut self, part: EffectPart, to: f32) {
        use EffectPart as P;
        let number = match (&mut self.kind, part) {
            (EffectKind::Limiter { .. } | EffectKind::Stereo { .. }, P::Dry | P::Wet) => return,
            (_, P::Dry) => &mut self.dry,
            (_, P::Wet) => &mut self.wet,
            (EffectKind::Eq(bands), P::BandFreq(band) | P::BandGain(band) | P::BandQ(band)) => {
                let Some(Some(set)) = bands.get_mut(band) else { return };
                match part {
                    P::BandFreq(_) => &mut set.freq,
                    P::BandGain(_) => &mut set.gain_db,
                    _ => &mut set.q,
                }
            }
            (EffectKind::Delay { time, .. }, P::Time) => time,
            (EffectKind::Delay { feedback, .. }, P::Feedback) => feedback,
            (EffectKind::Reverb { decay, .. }, P::Decay) => decay,
            (EffectKind::Reverb { pre_delay, .. }, P::PreDelay) => pre_delay,
            (EffectKind::Reverb { size, .. }, P::Size) => size,
            (EffectKind::Reverb { damping, .. }, P::Damping) => damping,
            (EffectKind::Reverb { low_cut, .. }, P::LowCut) => low_cut,
            (EffectKind::Reverb { high_cut, .. } | EffectKind::Delay { high_cut, .. }, P::HighCut) => {
                high_cut
            }
            (
                EffectKind::Compressor { threshold_db, .. } | EffectKind::Gate { threshold_db, .. },
                P::Threshold,
            ) => threshold_db,
            (EffectKind::Compressor { ratio, .. }, P::Ratio) => ratio,
            (EffectKind::Compressor { knee_db, .. }, P::Knee) => knee_db,
            (EffectKind::Compressor { attack, .. } | EffectKind::Gate { attack, .. }, P::Attack) => attack,
            (
                EffectKind::Compressor { release, .. }
                | EffectKind::Limiter { release, .. }
                | EffectKind::Gate { release, .. },
                P::Release,
            ) => release,
            (EffectKind::Gate { range_db, .. }, P::Range) => range_db,
            (EffectKind::Gate { hold, .. }, P::Hold) => hold,
            (EffectKind::Compressor { gain_db, .. }, P::Gain) => gain_db,
            (EffectKind::Compressor { detector, .. } | EffectKind::Gate { detector, .. }, P::LowCut) => {
                &mut detector.low_cut
            }
            (EffectKind::Compressor { detector, .. } | EffectKind::Gate { detector, .. }, P::HighCut) => {
                &mut detector.high_cut
            }
            (EffectKind::Lofi { drive, .. }, P::Drive) => drive,
            (EffectKind::Lofi { bit_depth, .. }, P::BitDepth) => bit_depth,
            (EffectKind::Lofi { sample_rate, .. }, P::SampleRate) => sample_rate,
            (EffectKind::Lofi { noise, .. }, P::Noise) => noise,
            (EffectKind::Lofi { crackle, .. }, P::Crackle) => crackle,
            (EffectKind::Limiter { ceiling_db, .. }, P::Ceiling) => ceiling_db,
            (EffectKind::Stereo { width, .. }, P::Width) => width,
            _ => return,
        };
        *number = to;
    }

    /// Where its detector listens, if it has one.
    pub(crate) fn key(&self) -> Key {
        match self.kind {
            EffectKind::Compressor { detector, .. } | EffectKind::Gate { detector, .. } => detector.key,
            _ => Key::Own,
        }
    }

    /// How it lowers, if it is a gate.
    pub(crate) fn gate_mode(&self) -> GateMode {
        if let EffectKind::Gate { mode, .. } = self.kind { mode } else { GateMode::Gate }
    }

    /// What it does with the sides, if it is of the kind for that.
    pub(crate) fn stereo_choices(&self) -> Option<StereoChoices> {
        if let EffectKind::Stereo { choices, .. } = self.kind { Some(choices) } else { None }
    }

    /// Whether what is no number of it (shapes of bands, where it listens, how a gate lowers, what is done with the sides) is the same as in
    /// `other`.
    pub(crate) fn same_choices(&self, other: &Self) -> bool {
        self.key() == other.key()
            && self.shapes() == other.shapes()
            && self.gate_mode() == other.gate_mode()
            && self.stereo_choices() == other.stereo_choices()
    }

    /// The bands' shapes; all `None` for another kind.
    pub(crate) fn shapes(&self) -> [Option<BandShape>; MAX_BANDS] {
        match self.kind {
            EffectKind::Eq(bands) => bands.map(|band| {
                band.map(|band| match band.shape {
                    BandShape::LowCut(order) => BandShape::LowCut(order.clamp(1, MAX_ORDER)),
                    BandShape::HighCut(order) => BandShape::HighCut(order.clamp(1, MAX_ORDER)),
                    shape => shape,
                })
            }),
            _ => [None; MAX_BANDS],
        }
    }

    /// Whether the value at `i` says where delay lines are read, which blend over to another place by themselves (see
    /// `Tap`): a short glide on top would make them blend twice.
    pub(crate) fn blends_itself(&self, i: usize) -> bool {
        matches!((self.kind, i), (EffectKind::Delay { .. }, 0) | (EffectKind::Reverb { .. }, 1 | 2))
    }

    pub(crate) fn same_kind(&self, other: &Self) -> bool {
        std::mem::discriminant(&self.kind) == std::mem::discriminant(&other.kind)
    }

    /// Seconds of memory a delay of these settings is made with: more than it needs, so that small changes of its time
    /// do not need another. 0 for the other kinds, whose memory is always the same.
    pub(crate) fn memory(&self) -> f32 {
        let EffectKind::Delay { time, .. } = self.kind else { return 0.0 };
        [0.5, 1.0, 2.0].into_iter().find(|&step| time <= step).unwrap_or(MAX_DELAY)
    }
}
