//! What an effect is set to, in units of its own, and as the plain numbers that glide on the audio thread.

/// Effects in one chain; those beyond are left out.
pub const MAX_EFFECTS: usize = 8;

/// Bands of one equalizer.
pub const MAX_BANDS: usize = 8;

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
    /// `ratio` 1 … 20.
    Compressor {
        threshold_db: f32,
        ratio: f32,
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
    /// −18 … +18; without effect on a cut.
    pub gain_db: f32,
    /// 0.1 … 10.
    pub q: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BandShape {
    LowCut,
    LowShelf,
    Bell,
    HighShelf,
    HighCut,
}

/// Numbers of the kind with the most of them: three for each band.
pub(crate) const VALUES: usize = MAX_BANDS * 3;

/// An effect's values in even steps of what is heard (frequencies, Q and decay as the logarithm to base 2).
pub(crate) type Values = [f32; VALUES];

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
                sane(mix, 0.0, 1.0),
            ]),
            Self::Compressor { threshold_db, ratio, attack, release, gain_db } => put(&[
                sane(threshold_db, -60.0, 0.0),
                sane(ratio, 1.0, 20.0),
                sane(attack, 0.0001, 0.5),
                sane(release, 0.005, 5.0),
                sane(gain_db, 0.0, 24.0),
            ]),
            Self::Limiter { ceiling_db, release } => {
                put(&[sane(ceiling_db, -24.0, 0.0), sane(release, 0.005, 5.0)]);
            }
        }
        values
    }

    /// The bands' shapes; all `None` for another kind.
    pub(crate) fn shapes(&self) -> [Option<BandShape>; MAX_BANDS] {
        match self {
            Self::Eq(bands) => bands.map(|band| band.map(|band| band.shape)),
            _ => [None; MAX_BANDS],
        }
    }

    /// Whether the value at `i` is a place in a delay line, which blends over to another by itself (see `Tap`): a glide
    /// on top would make it blend twice.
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
