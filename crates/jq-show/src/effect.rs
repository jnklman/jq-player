//! Effects: chains of up to [`MAX_EFFECTS`] that a sound, live or playlist cue goes through before its level, and a bus
//! before its fader ([`Effect`]).
//!
//! The ids of effects tell those of one chain apart, no more: linked cues and copies of a cue have the same ones. What
//! names an effect of any chain, as an [`EffectCue`] does, is an [`EffectRef`].

use std::collections::HashSet;
use std::ops::RangeInclusive;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::model::{Cue, CueKind, Show, new_id, omit_in_file, omit_one};

mod chain;
mod cue;
mod presets;
mod response;

#[cfg(test)]
mod tests;

pub use chain::{Chain, ChainOwner, ChainRef};
pub use cue::EffectCue;
pub use presets::{EFFECT_PRESETS, EffectPreset};
pub use response::{Echo, TREBLE};

/// Most effects in one chain. The engine has as many, and as many bands (checked in `jq-core`, which knows both).
pub const MAX_EFFECTS: usize = 8;
/// Most bands of one equalizer.
pub const MAX_BANDS: usize = 8;

new_id! {
    /// Tells the effects of one chain apart, so that a change reaches the right one while it sounds.
    EffectId
}

impl EffectId {
    /// Of an effect that is in no chain, as in a library: it has no id in the file and gets one in a chain
    /// ([`mend_effects`]).
    pub const NONE: Self = Self(Uuid::nil());

    fn none() -> Self {
        Self::NONE
    }

    fn is_none(&self) -> bool {
        *self == Self::NONE
    }
}

/// One effect of a chain.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Effect {
    #[serde(default = "EffectId::none", skip_serializing_if = "EffectId::is_none")]
    pub id: EffectId,
    /// The signal passes it unchanged.
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub off: bool,
    #[serde(flatten)]
    pub kind: EffectKind,
}

impl Effect {
    pub fn new(kind: EffectKind) -> Self {
        Self { id: EffectId::new(), off: false, kind }
    }

    /// The same settings under an id of its own.
    pub fn copy(&self) -> Self {
        Self { id: EffectId::new(), ..self.clone() }
    }
}

/// The kinds of effects.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EffectType {
    Eq,
    Delay,
    Reverb,
    Compressor,
    Gate,
    Limiter,
    Lofi,
    Stereo,
}

impl EffectType {
    /// All of them, in the order they are offered.
    pub const ALL: [Self; 8] = [
        Self::Eq,
        Self::Delay,
        Self::Reverb,
        Self::Compressor,
        Self::Gate,
        Self::Limiter,
        Self::Lofi,
        Self::Stereo,
    ];

    /// As it is called in the file, in commands and in the keys of texts.
    pub fn name(self) -> &'static str {
        match self {
            Self::Eq => "eq",
            Self::Delay => "delay",
            Self::Reverb => "reverb",
            Self::Compressor => "compressor",
            Self::Gate => "gate",
            Self::Limiter => "limiter",
            Self::Lofi => "lofi",
            Self::Stereo => "stereo",
        }
    }

    /// It has the levels `dry` and `wet` ([`Equalizer::dry`]): beside the signal itself the ceiling of a limiter would not
    /// hold, and what a stereo inverts would cancel it.
    pub fn has_levels(self) -> bool {
        !matches!(self, Self::Limiter | Self::Stereo)
    }

    /// It can go by the level of a bus ([`EffectKind::side_chain`]).
    pub fn has_side_chain(self) -> bool {
        matches!(self, Self::Compressor | Self::Gate)
    }
}

/// An effect's kind with its settings; the `kind` field selects the variant. A setting missing in the file has its
/// default. Most kinds have the levels `dry` and `wet` ([`EffectType::has_levels`]).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum EffectKind {
    Eq(Equalizer),
    Delay(Delay),
    Reverb(Reverb),
    Compressor(Compressor),
    Gate(Gate),
    Limiter(Limiter),
    Lofi(Lofi),
    Stereo(Stereo),
}

/// Up to [`MAX_BANDS`] filters in a row.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Equalizer {
    pub bands: Vec<EqBand>,
    /// Level of the signal itself beside what the effect makes of it, 0 to 1; both come at the same moment.
    pub dry: f64,
    /// Level of what the effect makes of it, 0 to 1.
    pub wet: f64,
}

/// Four bands that change nothing yet.
impl Default for Equalizer {
    fn default() -> Self {
        let band = |shape, freq, q| EqBand { shape, freq, q, ..EqBand::default() };
        Self {
            bands: vec![
                band(BandShape::LowShelf, 120.0, 0.7),
                band(BandShape::Bell, 500.0, 1.0),
                band(BandShape::Bell, 2500.0, 1.0),
                band(BandShape::HighShelf, 8000.0, 0.7),
            ],
            dry: 0.0,
            wet: 1.0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct EqBand {
    pub shape: BandShape,
    /// Hz.
    pub freq: f64,
    /// Kept, but without effect on a cut and a notch ([`BandShape::has_gain`]).
    pub gain_db: f64,
    /// Of a cut how far it rises at its frequency, 0.71 being the flattest, however steep it is; kept, but without
    /// effect on the least steep one ([`EqBand::has_q`]).
    pub q: f64,
    /// Kept, but without effect on a band that is no cut ([`BandShape::has_slope`]).
    #[serde(skip_serializing_if = "omit_in_file")]
    pub slope: Slope,
    #[serde(skip_serializing_if = "omit_in_file")]
    pub off: bool,
}

impl Default for EqBand {
    fn default() -> Self {
        Self {
            shape: BandShape::Bell,
            freq: 1000.0,
            gain_db: 0.0,
            q: 1.0,
            slope: Slope::default(),
            off: false,
        }
    }
}

impl EqBand {
    pub fn has_q(&self) -> bool {
        !(self.shape.has_slope() && self.slope == Slope::Db6)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BandShape {
    LowCut,
    LowShelf,
    Bell,
    /// Takes its frequency out altogether.
    Notch,
    HighShelf,
    HighCut,
}

impl BandShape {
    /// All of them, from low to high.
    pub const ALL: [Self; 6] =
        [Self::LowCut, Self::LowShelf, Self::Bell, Self::Notch, Self::HighShelf, Self::HighCut];

    pub fn has_gain(self) -> bool {
        !self.has_slope() && self != Self::Notch
    }

    /// It is a cut, as steep as is chosen.
    pub fn has_slope(self) -> bool {
        matches!(self, Self::LowCut | Self::HighCut)
    }
}

/// How steep a cut is, in dB per octave; in the file as that number. Another one there counts as the nearest of these.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "f64", into = "u32")]
pub enum Slope {
    Db6,
    #[default]
    Db12,
    Db18,
    Db24,
    Db36,
    Db48,
}

impl Slope {
    /// All of them, the steepest last.
    pub const ALL: [Self; 6] = [Self::Db6, Self::Db12, Self::Db18, Self::Db24, Self::Db36, Self::Db48];

    /// dB per octave.
    pub fn db(self) -> u32 {
        match self {
            Self::Db6 => 6,
            Self::Db12 => 12,
            Self::Db18 => 18,
            Self::Db24 => 24,
            Self::Db36 => 36,
            Self::Db48 => 48,
        }
    }

    /// The order of the filter that is so steep.
    pub fn order(self) -> u32 {
        self.db() / 6
    }
}

impl From<f64> for Slope {
    fn from(db: f64) -> Self {
        let away = |slope: &Self| (f64::from(slope.db()) - db).abs();
        let nearest = Self::ALL.into_iter().min_by(|one, other| away(one).total_cmp(&away(other)));
        nearest.unwrap_or_default()
    }
}

impl From<Slope> for u32 {
    fn from(slope: Slope) -> Self {
        slope.db()
    }
}

/// Echoes.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Delay {
    /// Seconds from one echo to the next.
    pub time: f64,
    /// How much of an echo the next one has, 0 to below 1.
    pub feedback: f64,
    /// Above this an echo has less than the one before it, Hz; off at the highest it can be
    /// ([`EffectValue::is_off_at`]).
    pub high_cut: f64,
    /// The echoes go from side to side.
    #[serde(skip_serializing_if = "omit_in_file")]
    pub ping_pong: bool,
    /// Level of the signal itself beside the echoes, 0 to 1.
    pub dry: f64,
    /// Level of the echoes, 0 to 1.
    pub wet: f64,
}

impl Default for Delay {
    fn default() -> Self {
        Self { time: 0.375, feedback: 0.45, high_cut: 5000.0, ping_pong: false, dry: 1.0, wet: 0.3 }
    }
}

/// A room.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Reverb {
    /// Seconds until it is 60 dB quieter.
    pub decay: f64,
    /// Seconds until it begins.
    pub pre_delay: f64,
    /// How far its walls are apart, 0 to 1.
    pub size: f64,
    /// By what share of the decay its treble ([`TREBLE`]) is gone sooner, 0 to below 1.
    pub damping: f64,
    /// Below this nothing of it is heard, Hz; off at the lowest it can be ([`EffectValue::is_off_at`]).
    pub low_cut: f64,
    /// Above this nothing of it is heard, Hz; off at the highest it can be.
    pub high_cut: f64,
    /// Level of the signal itself beside the room, 0 to 1.
    pub dry: f64,
    /// Level of the room, 0 to 1; at 1 it is about as loud as what it hears.
    pub wet: f64,
}

impl Default for Reverb {
    fn default() -> Self {
        Self {
            decay: 2.2,
            pre_delay: 0.02,
            size: 0.5,
            damping: 0.6,
            low_cut: 20.0,
            high_cut: 20_000.0,
            dry: 1.0,
            wet: 0.3,
        }
    }
}

/// Evens out levels.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Compressor {
    /// What is louder is lowered, dBFS.
    pub threshold_db: f64,
    /// To one part in so many of what lies above the threshold.
    pub ratio: f64,
    /// Width of the bend at the threshold, dB; at 0 it sets in there at once.
    pub knee_db: f64,
    /// Seconds of the way down.
    pub attack: f64,
    /// Seconds of the way back.
    pub release: f64,
    /// Added to all, dB.
    pub gain_db: f64,
    /// Below this nothing counts for the level it goes by, Hz, though it is lowered with the rest; off at the lowest it
    /// can be ([`EffectValue::is_off_at`]).
    pub low_cut: f64,
    /// Likewise above this; off at the highest it can be.
    pub high_cut: f64,
    /// Whose level it goes by: the bus with this id as it leaves, behind its effects, fader and mute; `None` for the
    /// signal it lowers. A bus the show does not have, as [`EffectKind::NO_BUS`], is silent, so it lowers nothing.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub side_chain: Option<String>,
    /// Level of the signal itself beside the effect, 0 to 1.
    pub dry: f64,
    /// Level of the effect, 0 to 1.
    pub wet: f64,
}

impl Default for Compressor {
    fn default() -> Self {
        Self {
            threshold_db: -20.0,
            ratio: 4.0,
            knee_db: 6.0,
            attack: 0.01,
            release: 0.2,
            gain_db: 4.0,
            low_cut: 20.0,
            high_cut: 20_000.0,
            side_chain: None,
            dry: 0.0,
            wet: 1.0,
        }
    }
}

/// Lets through what is loud enough and keeps back the rest, as the noise of a microphone nobody speaks into. It opens as
/// soon as its threshold is reached and closes once the level has been [`Gate::HYSTERESIS_DB`] below for as long as it
/// holds.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Gate {
    #[serde(skip_serializing_if = "omit_in_file")]
    pub mode: GateMode,
    /// It opens from this level on, dBFS.
    pub threshold_db: f64,
    /// How far it lowers what it keeps back, as an expander at most, dB; at the lowest it can be to silence ([`EffectValue::is_silent_at`]).
    pub range_db: f64,
    /// Seconds in which it opens.
    pub attack: f64,
    /// Seconds it stays open after what opened it.
    pub hold: f64,
    /// Seconds in which it closes.
    pub release: f64,
    /// As [`Compressor::low_cut`].
    pub low_cut: f64,
    /// As [`Compressor::high_cut`].
    pub high_cut: f64,
    /// As [`Compressor::side_chain`]; by a bus the show does not have it stays open, so that nobody is unheard for a
    /// setting.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub side_chain: Option<String>,
    /// Level of the signal itself beside the effect, 0 to 1.
    pub dry: f64,
    /// Level of the effect, 0 to 1.
    pub wet: f64,
}

impl Gate {
    /// So far below its threshold the level still keeps it open, dB, or it would chatter with one that is right there.
    /// The engine's is the same (checked in `jq-core`).
    pub const HYSTERESIS_DB: f64 = 4.0;

    /// Below this level it closes, dBFS. An expander has no such distance, as it lowers by nothing right at its threshold.
    pub fn closing_db(&self) -> f64 {
        self.threshold_db - if self.mode == GateMode::Gate { Self::HYSTERESIS_DB } else { 0.0 }
    }
}

impl Default for Gate {
    /// For somebody who speaks into a microphone.
    fn default() -> Self {
        Self {
            mode: GateMode::Gate,
            threshold_db: -45.0,
            range_db: -30.0,
            attack: 0.002,
            hold: 0.15,
            release: 0.25,
            low_cut: 20.0,
            high_cut: 20_000.0,
            side_chain: None,
            dry: 0.0,
            wet: 1.0,
        }
    }
}

/// How a gate lowers what is quieter than its threshold.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GateMode {
    /// All of it by the range.
    #[default]
    Gate,
    /// Expanders: the more the further it is below, to so many dB for each, and at most by the range.
    Exp2,
    Exp3,
    Exp4,
}

impl GateMode {
    /// All of them, the gentlest expander first after the gate.
    pub const ALL: [Self; 4] = [Self::Gate, Self::Exp2, Self::Exp3, Self::Exp4];

    /// Each dB below the threshold comes out of an expander as so many; `None` for a gate.
    pub fn ratio(self) -> Option<u32> {
        match self {
            Self::Gate => None,
            Self::Exp2 => Some(2),
            Self::Exp3 => Some(3),
            Self::Exp4 => Some(4),
        }
    }
}

/// Lets nothing be louder than its ceiling: so it has no level for the signal itself, beside which that would not hold.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Limiter {
    /// dBFS.
    pub ceiling_db: f64,
    /// Seconds of the way back.
    pub release: f64,
}

impl Default for Limiter {
    fn default() -> Self {
        Self { ceiling_db: -1.0, release: 0.1 }
    }
}

/// The sound of an old or cheap device, such as a telephone or a radio: distorted, coarse and noisy, in this order. An
/// equalizer behind it narrows it.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Lofi {
    /// How far it is overdriven, 0 (not at all) to 1; speech and music stay about as loud.
    pub drive: f64,
    /// Bits of a sample, in steps that are finer the quieter it is, as on telephone lines; 16 is off.
    pub bit_depth: f64,
    /// So many samples a second, each held until the next, in Hz; 40000 is off.
    pub sample_rate: f64,
    /// Steady noise, 0 (none) to 1 (−40 dBFS), in the middle that of a good device (−94), as long as there is something
    /// to hear on a bus, or as the cue plays.
    pub noise: f64,
    /// Clicks at random, 0 (none) to 1, louder and more often the higher it is; as long as the noise.
    pub crackle: f64,
    /// Level of the signal itself beside the effect, 0 to 1.
    pub dry: f64,
    /// Level of the effect with its noise and crackle, 0 to 1.
    pub wet: f64,
}

impl Default for Lofi {
    /// With all bits and samples, and without noise and crackle: what is heard in every rest is only there if it is asked
    /// for.
    fn default() -> Self {
        Self {
            drive: 0.4,
            bit_depth: 16.0,
            sample_rate: 40_000.0,
            noise: 0.0,
            crackle: 0.0,
            dry: 0.0,
            wet: 1.0,
        }
    }
}

/// Which side is heard where, and how far the sides are apart: in the order of the fields. It has no dry and wet.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Stereo {
    #[serde(skip_serializing_if = "omit_in_file")]
    pub source: StereoSource,
    /// Left is heard on the right and the other way round.
    #[serde(skip_serializing_if = "omit_in_file")]
    pub swap: bool,
    /// The polarity of the left that comes out is inverted.
    #[serde(skip_serializing_if = "omit_in_file")]
    pub invert_left: bool,
    #[serde(skip_serializing_if = "omit_in_file")]
    pub invert_right: bool,
    /// How much of the difference of the sides there is, 0 (mono) to 2; 1 is as it was. The middle, half the sum of
    /// both, stays as loud.
    pub width: f64,
}

/// One that changes nothing.
impl Default for Stereo {
    fn default() -> Self {
        Self { source: StereoSource::Both, swap: false, invert_left: false, invert_right: false, width: 1.0 }
    }
}

/// Which sides of a signal are heard.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StereoSource {
    #[default]
    Both,
    /// Only the left one, on both sides.
    Left,
    /// Only the right one, on both sides.
    Right,
}

impl StereoSource {
    pub const ALL: [Self; 3] = [Self::Both, Self::Left, Self::Right];
}

/// One of the numbers an effect is set to, which can be faded; what is chosen (a band's shape and slope, ping-pong, a
/// side-chain, the mode of a gate, what is done with the sides) is none.
/// Bands are counted from 1.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "value", rename_all = "snake_case")]
pub enum EffectValue {
    BandFreq {
        band: usize,
    },
    #[serde(rename = "band_gain_db")]
    BandGain {
        band: usize,
    },
    BandQ {
        band: usize,
    },
    Time,
    Feedback,
    Decay,
    PreDelay,
    Size,
    Damping,
    LowCut,
    HighCut,
    #[serde(rename = "threshold_db")]
    Threshold,
    Ratio,
    #[serde(rename = "knee_db")]
    Knee,
    /// How far a gate lowers.
    #[serde(rename = "range_db")]
    Range,
    Attack,
    Hold,
    Release,
    #[serde(rename = "gain_db")]
    Gain,
    #[serde(rename = "ceiling_db")]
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

impl EffectValue {
    /// What it can be in any kind of effect, in the unit of the setting.
    pub fn range(self) -> RangeInclusive<f64> {
        match self {
            Self::BandFreq { .. } => 20.0..=20_000.0,
            Self::BandGain { .. } => -18.0..=18.0,
            Self::BandQ { .. } => 0.1..=10.0,
            Self::Time => 0.01..=4.0,
            Self::Feedback => 0.0..=0.95,
            Self::Decay => 0.2..=12.0,
            Self::PreDelay => 0.0..=0.2,
            Self::Size => 0.0..=1.0,
            Self::Damping => 0.0..=0.9,
            Self::LowCut => 20.0..=10_000.0,
            Self::HighCut => 500.0..=20_000.0,
            Self::Threshold => -60.0..=0.0,
            Self::Ratio => 1.0..=20.0,
            Self::Knee => 0.0..=24.0,
            Self::Range => -80.0..=0.0,
            Self::Attack => 0.0001..=0.2,
            Self::Hold => 0.01..=2.0,
            Self::Release => 0.01..=2.0,
            Self::Gain => 0.0..=24.0,
            Self::Ceiling => -24.0..=0.0,
            Self::BitDepth => 3.0..=16.0,
            Self::SampleRate => 1000.0..=40_000.0,
            Self::Width => 0.0..=2.0,
            Self::Drive | Self::Noise | Self::Crackle | Self::Dry | Self::Wet => 0.0..=1.0,
        }
    }

    /// What it can be in an effect of `kind`: a gate opens no faster than without a click, and of a room nothing would be
    /// left above some cut, while a side-chain can go by nothing but sibilants.
    pub fn range_in(self, kind: EffectType) -> RangeInclusive<f64> {
        match (self, kind) {
            (Self::Attack, EffectType::Gate) => 0.0005..=0.2,
            (Self::LowCut, EffectType::Reverb) => 20.0..=2000.0,
            _ => self.range(),
        }
    }

    /// `value` brought into its range in `kind`; NaN as the lowest.
    pub fn clamp_in(self, kind: EffectType, value: f64) -> f64 {
        let (min, max) = self.range_in(kind).into_inner();
        if value.is_nan() { min } else { value.clamp(min, max) }
    }

    /// Whether it is heard, and so moves in a fade, by even factors and not by even steps. The engine glides it alike.
    pub fn by_factors(self) -> bool {
        use EffectValue::*;
        matches!(self, BandFreq { .. } | BandQ { .. } | Decay | LowCut | HighCut | SampleRate)
    }

    /// Whether what it sets is not there at `value`: a cut, or a bit depth or sample rate, at the end of its range.
    pub fn is_off_at(self, value: f64) -> bool {
        match self {
            Self::LowCut => value <= *self.range().start(),
            Self::HighCut | Self::BitDepth | Self::SampleRate => value >= *self.range().end(),
            _ => false,
        }
    }

    /// Whether `value` stands for −∞ dB, which is no number of a file: a gate's range at its lowest.
    pub fn is_silent_at(self, value: f64) -> bool {
        self == Self::Range && value <= *self.range().start()
    }

    /// The band it is of, from 1.
    pub fn band(self) -> Option<usize> {
        match self {
            Self::BandFreq { band } | Self::BandGain { band } | Self::BandQ { band } => Some(band),
            _ => None,
        }
    }

    /// Whether effects of this kind have it (an equalizer: if it has as many bands).
    pub fn is_of(self, kind: EffectType) -> bool {
        match kind {
            _ if matches!(self, Self::Dry | Self::Wet) => kind.has_levels(),
            EffectType::Eq => self.band().is_some_and(|band| (1..=MAX_BANDS).contains(&band)),
            EffectType::Delay => matches!(self, Self::Time | Self::Feedback | Self::HighCut),
            EffectType::Reverb => {
                matches!(
                    self,
                    Self::Decay | Self::Size | Self::PreDelay | Self::Damping | Self::LowCut | Self::HighCut
                )
            }
            EffectType::Compressor => {
                matches!(
                    self,
                    Self::Threshold
                        | Self::Ratio
                        | Self::Knee
                        | Self::Attack
                        | Self::Release
                        | Self::Gain
                        | Self::LowCut
                        | Self::HighCut
                )
            }
            EffectType::Gate => {
                matches!(
                    self,
                    Self::Threshold
                        | Self::Range
                        | Self::Attack
                        | Self::Hold
                        | Self::Release
                        | Self::LowCut
                        | Self::HighCut
                )
            }
            EffectType::Limiter => matches!(self, Self::Ceiling | Self::Release),
            EffectType::Lofi => {
                matches!(self, Self::Drive | Self::BitDepth | Self::SampleRate | Self::Noise | Self::Crackle)
            }
            EffectType::Stereo => self == Self::Width,
        }
    }
}

impl EffectKind {
    /// In [`EffectKind::side_chain`]: a bus that is still to be chosen. A library names no other, as busses are the
    /// show's.
    pub const NO_BUS: &str = "";

    /// One of `kind` as it is added to a cue or, `on_bus`, to a bus: there of a reverb and a delay only the effect is
    /// heard, as the cues go to another bus without it.
    pub fn new(kind: EffectType, on_bus: bool) -> Self {
        match kind {
            EffectType::Eq => Self::Eq(Equalizer::default()),
            EffectType::Delay if on_bus => Self::Delay(Delay { dry: 0.0, wet: 1.0, ..Delay::default() }),
            EffectType::Delay => Self::Delay(Delay::default()),
            EffectType::Reverb if on_bus => Self::Reverb(Reverb { dry: 0.0, wet: 1.0, ..Reverb::default() }),
            EffectType::Reverb => Self::Reverb(Reverb::default()),
            EffectType::Compressor => Self::Compressor(Compressor::default()),
            EffectType::Gate => Self::Gate(Gate::default()),
            EffectType::Limiter => Self::Limiter(Limiter::default()),
            EffectType::Lofi => Self::Lofi(Lofi::default()),
            EffectType::Stereo => Self::Stereo(Stereo::default()),
        }
    }

    pub fn of(&self) -> EffectType {
        match self {
            Self::Eq(_) => EffectType::Eq,
            Self::Delay(_) => EffectType::Delay,
            Self::Reverb(_) => EffectType::Reverb,
            Self::Compressor(_) => EffectType::Compressor,
            Self::Gate(_) => EffectType::Gate,
            Self::Limiter(_) => EffectType::Limiter,
            Self::Lofi(_) => EffectType::Lofi,
            Self::Stereo(_) => EffectType::Stereo,
        }
    }

    /// Its numbers, in the order they are offered.
    pub fn values(&self) -> Vec<(EffectValue, f64)> {
        let mut kind = self.clone();
        kind.values_mut().into_iter().map(|(value, number)| (value, *number)).collect()
    }

    fn values_mut(&mut self) -> Vec<(EffectValue, &mut f64)> {
        use EffectValue as V;
        let (mut values, dry, wet) = match self {
            Self::Eq(eq) => {
                let bands = (1..)
                    .zip(&mut eq.bands)
                    .flat_map(|(band, set)| {
                        [
                            (V::BandFreq { band }, &mut set.freq),
                            (V::BandGain { band }, &mut set.gain_db),
                            (V::BandQ { band }, &mut set.q),
                        ]
                    })
                    .collect();
                (bands, &mut eq.dry, &mut eq.wet)
            }
            Self::Delay(delay) => (
                vec![
                    (V::Time, &mut delay.time),
                    (V::Feedback, &mut delay.feedback),
                    (V::HighCut, &mut delay.high_cut),
                ],
                &mut delay.dry,
                &mut delay.wet,
            ),
            Self::Reverb(reverb) => (
                vec![
                    (V::Decay, &mut reverb.decay),
                    (V::Size, &mut reverb.size),
                    (V::PreDelay, &mut reverb.pre_delay),
                    (V::Damping, &mut reverb.damping),
                    (V::LowCut, &mut reverb.low_cut),
                    (V::HighCut, &mut reverb.high_cut),
                ],
                &mut reverb.dry,
                &mut reverb.wet,
            ),
            Self::Compressor(compressor) => (
                vec![
                    (V::Threshold, &mut compressor.threshold_db),
                    (V::Ratio, &mut compressor.ratio),
                    (V::Knee, &mut compressor.knee_db),
                    (V::Attack, &mut compressor.attack),
                    (V::Release, &mut compressor.release),
                    (V::Gain, &mut compressor.gain_db),
                    (V::LowCut, &mut compressor.low_cut),
                    (V::HighCut, &mut compressor.high_cut),
                ],
                &mut compressor.dry,
                &mut compressor.wet,
            ),
            Self::Gate(gate) => (
                vec![
                    (V::Threshold, &mut gate.threshold_db),
                    (V::Range, &mut gate.range_db),
                    (V::Attack, &mut gate.attack),
                    (V::Hold, &mut gate.hold),
                    (V::Release, &mut gate.release),
                    (V::LowCut, &mut gate.low_cut),
                    (V::HighCut, &mut gate.high_cut),
                ],
                &mut gate.dry,
                &mut gate.wet,
            ),
            Self::Lofi(lofi) => (
                vec![
                    (V::Drive, &mut lofi.drive),
                    (V::BitDepth, &mut lofi.bit_depth),
                    (V::SampleRate, &mut lofi.sample_rate),
                    (V::Noise, &mut lofi.noise),
                    (V::Crackle, &mut lofi.crackle),
                ],
                &mut lofi.dry,
                &mut lofi.wet,
            ),
            Self::Limiter(limiter) => {
                return vec![(V::Ceiling, &mut limiter.ceiling_db), (V::Release, &mut limiter.release)];
            }
            Self::Stereo(stereo) => return vec![(V::Width, &mut stereo.width)],
        };
        values.extend([(V::Dry, dry), (V::Wet, wet)]);
        values
    }

    /// The number `value` is set to; `None` if it has none such.
    pub fn value(&self, value: EffectValue) -> Option<f64> {
        self.values().into_iter().find(|(own, _)| *own == value).map(|(_, number)| number)
    }

    /// Sets `value` to `to`, brought into its range; whether it has such a value.
    pub fn set_value(&mut self, value: EffectValue, to: f64) -> bool {
        let kind = self.of();
        let own = self.values_mut().into_iter().find(|(own, _)| *own == value);
        own.map(|(_, number)| *number = value.clamp_in(kind, to)).is_some()
    }

    /// Whether what is chosen in both, beside the numbers, is the same: the bands with their shapes, slopes and switches,
    /// ping-pong, the side-chain, the mode of a gate, what is done with the sides.
    pub fn has_choices_of(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Eq(own), Self::Eq(other)) => {
                let same = |(own, other): (&EqBand, &EqBand)| {
                    (own.shape, own.slope, own.off) == (other.shape, other.slope, other.off)
                };
                own.bands.len() == other.bands.len() && own.bands.iter().zip(&other.bands).all(same)
            }
            (Self::Delay(own), Self::Delay(other)) => own.ping_pong == other.ping_pong,
            (Self::Stereo(own), Self::Stereo(other)) => {
                Stereo { width: 1.0, ..*own } == Stereo { width: 1.0, ..*other }
            }
            (Self::Gate(own), Self::Gate(other)) => {
                (own.mode, &own.side_chain) == (other.mode, &other.side_chain)
            }
            _ => self.of() == other.of() && self.side_chain() == other.side_chain(),
        }
    }

    /// It with what is chosen in `other`, of the same kind; a band it does not have comes with its numbers.
    #[must_use]
    pub fn with_choices_of(&self, other: &Self) -> Self {
        let mut kind = other.clone();
        for (value, number) in self.values() {
            kind.set_value(value, number);
        }
        kind
    }

    /// The bus (its id) whose level it goes by; `None` if that is its own signal ([`Compressor::side_chain`]).
    pub fn side_chain(&self) -> Option<&str> {
        match self {
            Self::Compressor(compressor) => compressor.side_chain.as_deref(),
            Self::Gate(gate) => gate.side_chain.as_deref(),
            _ => None,
        }
    }

    /// Lets it go by the bus `bus` or, with `None`, by its own signal; without effect on a kind that has no choice.
    pub fn set_side_chain(&mut self, bus: Option<String>) {
        match self {
            Self::Compressor(compressor) => compressor.side_chain = bus,
            Self::Gate(gate) => gate.side_chain = bus,
            _ => {}
        }
    }

    /// It without the name of the bus it goes by, if it goes by one: as a library has it.
    #[must_use]
    pub fn nameless(mut self) -> Self {
        if self.side_chain().is_some() {
            self.set_side_chain(Some(Self::NO_BUS.into()));
        }
        self
    }

    /// Whether all but the side-chain is the same.
    pub(crate) fn is_like(&self, other: &Self) -> bool {
        let mut other = other.clone();
        other.set_side_chain(self.side_chain().map(str::to_owned));
        *self == other
    }

    /// Brings it into what can be set: every number in its range, no band too many.
    fn mend(&mut self) {
        if let Self::Eq(eq) = self {
            eq.bands.truncate(MAX_BANDS);
        }
        let kind = self.of();
        for (value, number) in self.values_mut() {
            *number = value.clamp_in(kind, *number);
        }
    }
}

/// Brings a chain into what can be set, as a file edited by hand may differ: values in their ranges, at most
/// [`MAX_EFFECTS`] (the first count), and an id of its own for each.
pub fn mend_effects(effects: &mut Vec<Effect>) {
    effects.truncate(MAX_EFFECTS);
    let mut seen = HashSet::from([EffectId::NONE]);
    for effect in effects {
        if !seen.insert(effect.id) {
            effect.id = EffectId::new();
            seen.insert(effect.id);
        }
        effect.kind.mend();
    }
}

/// Gives the effects of `new`, which takes the place of the chain `old`, the ids of their counterparts there (the
/// first reverb that of the first reverb), so that they go on sounding.
pub fn keep_effect_ids(new: &mut [Effect], old: &[Effect]) {
    let kept: Vec<_> = EffectRef::all(new).iter().map(|name| name.find(old).map(|old| old.id)).collect();
    // (One without a counterpart may have an id that is given away here.)
    for (effect, id) in new.iter_mut().zip(kept) {
        effect.id = id.unwrap_or_default();
    }
}

/// Lets those effects of `new` that go by a bus without a name go by that of their counterparts in the chain `old`, whose
/// place it takes and whose ids it has ([`keep_effect_ids`]).
pub fn keep_side_chains(new: &mut [Effect], old: &[Effect]) {
    for effect in new.iter_mut().filter(|effect| effect.kind.side_chain() == Some(EffectKind::NO_BUS)) {
        let before = old.iter().find(|before| before.id == effect.id);
        if let Some(bus) = before.and_then(|before| before.kind.side_chain()) {
            effect.kind.set_side_chain(Some(bus.to_owned()));
        }
    }
}

/// An effect by its place in a chain, whichever chain that is: the first reverb, the second equalizer. So it means the
/// same in each of several targets, and after the chain was edited, copied or replaced by a similar one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct EffectRef {
    pub kind: EffectType,
    /// Which of its kind, from 1.
    #[serde(default = "first", skip_serializing_if = "omit_one")]
    pub number: u32,
}

fn first() -> u32 {
    1
}

impl EffectRef {
    /// The first of `kind`.
    pub fn first(kind: EffectType) -> Self {
        Self { kind, number: 1 }
    }

    /// The names of all effects of a chain, in its order.
    pub fn all(effects: &[Effect]) -> Vec<Self> {
        let count = |i: usize| {
            let kind = effects[i].kind.of();
            let number = effects[..=i].iter().filter(|effect| effect.kind.of() == kind).count();
            Self { kind, number: number as u32 }
        };
        (0..effects.len()).map(count).collect()
    }

    /// The name of the effect `id` of a chain.
    pub fn of(effects: &[Effect], id: EffectId) -> Option<Self> {
        let at = effects.iter().position(|effect| effect.id == id)?;
        Self::all(effects).get(at).copied()
    }

    /// Where in a chain it is.
    pub fn place(self, effects: &[Effect]) -> Option<usize> {
        Self::all(effects).iter().position(|name| *name == self)
    }

    /// The effect it means in a chain.
    pub fn find(self, effects: &[Effect]) -> Option<&Effect> {
        self.place(effects).map(|i| &effects[i])
    }
}

impl CueKind {
    /// The effects a sound, live or playlist cue goes through; `None` for one that cannot have any, a group too.
    pub fn effects(&self) -> Option<&[Effect]> {
        self.chain().map(|chain| &chain[..])
    }

    /// [`CueKind::chain`], to be changed.
    pub fn effects_mut(&mut self) -> Option<&mut Chain> {
        match self {
            CueKind::Sound(sound) => Some(&mut sound.effects),
            CueKind::Live(live) => Some(&mut live.effects),
            CueKind::Playlist(playlist) => Some(&mut playlist.effects),
            _ => None,
        }
    }

    /// Whether a cue of this type can go through effects.
    pub fn can_have_effects(&self) -> bool {
        self.effects().is_some()
    }
}

impl Cue {
    /// Brings its effects, those of a group's cues and the state of an effect cue into what can be set
    /// ([`Chain::mend`]).
    pub fn mend_effects(&mut self) {
        if let Some(chain) = self.kind.effects_mut() {
            chain.mend();
        }
        match &mut self.kind {
            CueKind::Effect(cue) => cue.mend(),
            CueKind::Group(group) => group.cues.iter_mut().for_each(Cue::mend_effects),
            _ => {}
        }
    }
}

impl Show {
    /// [`Cue::mend_effects`] of every cue, and the effects of the busses.
    pub(crate) fn mend_effects(&mut self) {
        self.roots_mut().for_each(Cue::mend_effects);
        self.busses.iter_mut().for_each(|bus| bus.effects.mend());
    }
}
