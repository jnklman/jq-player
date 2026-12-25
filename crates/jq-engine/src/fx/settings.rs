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

/// The kind of an effect and its values. Values out of range are brought into it.
///
/// `mix` goes from 0 (only the signal without the effect) to 1 (only the effect); in the middle both are at full level.
/// `tone` is the frequency above which the echoes lose their treble, in Hz. Times are in seconds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum EffectSettings {
    Eq([Option<Band>; MAX_BANDS]),
    /// `time` 0.01 … 4, `feedback` 0 … 0.95.
    Delay {
        time: f32,
        feedback: f32,
        tone: f32,
        ping_pong: bool,
        mix: f32,
    },
    /// `decay` is the time to −60 dB, 0.2 … 12, `pre_delay` 0 … 0.2.
    Reverb {
        decay: f32,
        pre_delay: f32,
        tone: f32,
        mix: f32,
    },
    /// `ratio` 1 … 20, `knee_db` 0 … 24: how wide the bend at the threshold is.
    Compressor {
        threshold_db: f32,
        ratio: f32,
        knee_db: f32,
        attack: f32,
        release: f32,
        gain_db: f32,
    },
    /// No sample leaves it above `ceiling_db`.
    Limiter {
        ceiling_db: f32,
        release: f32,
    },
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

/// Numbers of the kind with the most of them: three for each band.
pub(crate) const VALUES: usize = MAX_BANDS * 3;

/// An effect's values in even steps of what is heard (frequencies, Q and decay as the logarithm to base 2), each in the
/// place [`EffectPart::index`] gives.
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
    Tone,
    Mix,
    Threshold,
    Ratio,
    Knee,
    Attack,
    Release,
    Gain,
    Ceiling,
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
            Self::Time | Self::Decay | Self::Threshold | Self::Ceiling => 0,
            Self::Feedback | Self::PreDelay | Self::Ratio => 1,
            Self::Tone | Self::Attack => 2,
            Self::Release => 3,
            Self::Mix | Self::Gain => 4,
            Self::Knee => 5,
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
        matches!(self, Self::BandFreq(_) | Self::BandQ(_) | Self::Tone | Self::Decay)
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

fn log_hz(freq: f32) -> f32 {
    sane(freq, 20.0, 20_000.0).log2()
}

/// The longest delay time and pre-delay.
pub(crate) const MAX_DELAY: f32 = 4.0;
pub(crate) const MAX_PRE_DELAY: f32 = 0.2;

impl EffectSettings {
    pub(crate) fn values(&self) -> Values {
        let mut values = [0.0; VALUES];
        let mut put = |list: &[f32]| values[..list.len()].copy_from_slice(list);
        match *self {
            Self::Eq(bands) => {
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
            Self::Delay { time, feedback, tone, ping_pong, mix } => put(&[
                sane(time, 0.01, MAX_DELAY),
                sane(feedback, 0.0, 0.95),
                log_hz(tone),
                f32::from(ping_pong),
                sane(mix, 0.0, 1.0),
            ]),
            Self::Reverb { decay, pre_delay, tone, mix } => put(&[
                sane(decay, 0.2, 12.0).log2(),
                sane(pre_delay, 0.0, MAX_PRE_DELAY),
                log_hz(tone),
                0.0,
                sane(mix, 0.0, 1.0),
            ]),
            Self::Compressor { threshold_db, ratio, knee_db, attack, release, gain_db } => put(&[
                sane(threshold_db, -60.0, 0.0),
                sane(ratio, 1.0, 20.0),
                sane(attack, 0.0001, 0.5),
                sane(release, 0.005, 5.0),
                sane(gain_db, 0.0, 24.0),
                sane(knee_db, 0.0, 24.0),
            ]),
            Self::Limiter { ceiling_db, release } => {
                put(&[sane(ceiling_db, -24.0, 0.0), 0.0, 0.0, sane(release, 0.005, 5.0)]);
            }
        }
        values
    }

    /// The part whose value is in the place `index`, if effects of this kind have one there.
    pub(crate) fn part_at(&self, index: usize) -> Option<EffectPart> {
        use EffectPart as P;
        if index == VALUES {
            return Some(P::On);
        }
        let parts: &[P] = match self {
            Self::Eq(_) => {
                let band = index / 3;
                return (band < MAX_BANDS)
                    .then(|| [P::BandFreq(band), P::BandGain(band), P::BandQ(band)][index % 3]);
            }
            Self::Delay { .. } => &[P::Time, P::Feedback, P::Tone, P::Mix],
            Self::Reverb { .. } => &[P::Decay, P::PreDelay, P::Tone, P::Mix],
            Self::Compressor { .. } => &[P::Threshold, P::Ratio, P::Knee, P::Attack, P::Release, P::Gain],
            Self::Limiter { .. } => &[P::Ceiling, P::Release],
        };
        parts.iter().copied().find(|part| part.index() == index)
    }

    /// Sets one of its numbers; without effect if it has none such.
    pub(crate) fn set(&mut self, part: EffectPart, to: f32) {
        use EffectPart as P;
        let number = match (self, part) {
            (Self::Eq(bands), P::BandFreq(band) | P::BandGain(band) | P::BandQ(band)) => {
                let Some(Some(set)) = bands.get_mut(band) else { return };
                match part {
                    P::BandFreq(_) => &mut set.freq,
                    P::BandGain(_) => &mut set.gain_db,
                    _ => &mut set.q,
                }
            }
            (Self::Delay { time, .. }, P::Time) => time,
            (Self::Delay { feedback, .. }, P::Feedback) => feedback,
            (Self::Delay { tone, .. } | Self::Reverb { tone, .. }, P::Tone) => tone,
            (Self::Delay { mix, .. } | Self::Reverb { mix, .. }, P::Mix) => mix,
            (Self::Reverb { decay, .. }, P::Decay) => decay,
            (Self::Reverb { pre_delay, .. }, P::PreDelay) => pre_delay,
            (Self::Compressor { threshold_db, .. }, P::Threshold) => threshold_db,
            (Self::Compressor { ratio, .. }, P::Ratio) => ratio,
            (Self::Compressor { knee_db, .. }, P::Knee) => knee_db,
            (Self::Compressor { attack, .. }, P::Attack) => attack,
            (Self::Compressor { release, .. } | Self::Limiter { release, .. }, P::Release) => release,
            (Self::Compressor { gain_db, .. }, P::Gain) => gain_db,
            (Self::Limiter { ceiling_db, .. }, P::Ceiling) => ceiling_db,
            _ => return,
        };
        *number = to;
    }

    /// The bands' shapes; all `None` for another kind.
    pub(crate) fn shapes(&self) -> [Option<BandShape>; MAX_BANDS] {
        match self {
            Self::Eq(bands) => bands.map(|band| {
                band.map(|band| match band.shape {
                    BandShape::LowCut(order) => BandShape::LowCut(order.clamp(1, MAX_ORDER)),
                    BandShape::HighCut(order) => BandShape::HighCut(order.clamp(1, MAX_ORDER)),
                    shape => shape,
                })
            }),
            _ => [None; MAX_BANDS],
        }
    }

    /// Whether the value at `i` is a place in a delay line, which blends over to another by itself (see `Tap`): a short
    /// glide on top would make it blend twice.
    pub(crate) fn blends_itself(&self, i: usize) -> bool {
        matches!((self, i), (Self::Delay { .. }, 0) | (Self::Reverb { .. }, 1))
    }

    pub(crate) fn same_kind(&self, other: &Self) -> bool {
        std::mem::discriminant(self) == std::mem::discriminant(other)
    }

    /// Seconds of memory a delay of these settings is made with: more than it needs, so that small changes of its time
    /// do not need another. 0 for the other kinds, whose memory is always the same.
    pub(crate) fn memory(&self) -> f32 {
        let Self::Delay { time, .. } = *self else { return 0.0 };
        [0.5, 1.0, 2.0].into_iter().find(|&step| time <= step).unwrap_or(MAX_DELAY)
    }
}
