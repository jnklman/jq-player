//! What a cue does to the others while it runs: fading them out or ducking them, by itself or by the show's exclusive mode.

use std::ops::RangeInclusive;

use serde::{Deserialize, Serialize};

use crate::curve::FadeCurve;

/// What a cue does to the others (outside its own tree and the cues started by the same GO): fading out hits those that
/// run when it starts, ducking lowers all of them for as long as it runs, also those that start later.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct OthersEffect {
    pub effect: OthersAction,
    /// Lowering while ducking, dB (negative).
    pub duck_db: f64,
    /// Seconds of the fade out, or of the duck and its return (of a duck with a `key`: see there).
    pub fade: f64,
    pub scope: OthersScope,
    /// The curve of the fade out or the duck (its return goes the same way backwards); `None`: the effect's own
    /// ([`OthersEffect::curve`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub curve: Option<FadeCurve>,
    /// Ducks only while the cue sounds; `None`: for its whole run. It has a meaning for a duck only.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub key: Option<DuckKey>,
}

impl OthersEffect {
    /// Of `duck_db`.
    pub const DUCK_RANGE: RangeInclusive<f64> = -60.0..=0.0;
    /// Of `fade`, and of the [`Exclusive`] mode's, seconds.
    pub const FADE_RANGE: RangeInclusive<f64> = 0.0..=600.0;

    /// The curve it moves the others along.
    pub fn curve(&self) -> FadeCurve {
        self.curve.clone().unwrap_or_else(|| self.default_curve())
    }

    /// The curve without one of its own.
    pub fn default_curve(&self) -> FadeCurve {
        match self.effect {
            OthersAction::Duck => FadeCurve::DECIBEL_S,
            _ => FadeCurve::FADE_OUT,
        }
    }
}

impl Default for OthersEffect {
    fn default() -> Self {
        Self {
            effect: OthersAction::None,
            duck_db: -10.0,
            fade: 2.0,
            scope: OthersScope::All,
            curve: None,
            key: None,
        }
    }
}

/// When a cue that ducks only while it sounds counts as sounding, and how fast the others follow. Its level is the peak
/// of all it plays, with its volume and fades, before its pan and busses.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DuckKey {
    /// The others go down once it reaches this, dBFS.
    pub threshold_db: f64,
    /// They stay down until it is this far below the threshold, dB.
    pub hysteresis_db: f64,
    /// Seconds of the way down, in place of the effect's fade.
    pub attack: f64,
    /// Seconds they stay down after it fell silent.
    pub hold: f64,
    /// Seconds of the way back, in place of the effect's fade.
    pub release: f64,
    /// What lies below about 100 Hz (rumble, handling noise) does not count.
    pub low_cut: bool,
}

impl DuckKey {
    /// Of `threshold_db`.
    pub const THRESHOLD_RANGE: RangeInclusive<f64> = -60.0..=0.0;
    /// Of `hysteresis_db`.
    pub const HYSTERESIS_RANGE: RangeInclusive<f64> = 0.0..=24.0;
    /// Of `attack`, `hold` and `release`, seconds.
    pub const TIME_RANGE: RangeInclusive<f64> = 0.0..=60.0;

    /// With values in their ranges (a show file edited by hand may have others); NaN is the default.
    pub fn clamped(self) -> Self {
        let within = |value: f64, range: RangeInclusive<f64>, default: f64| {
            if value.is_nan() { default } else { value.clamp(*range.start(), *range.end()) }
        };
        let default = Self::default();
        Self {
            threshold_db: within(self.threshold_db, Self::THRESHOLD_RANGE, default.threshold_db),
            hysteresis_db: within(self.hysteresis_db, Self::HYSTERESIS_RANGE, default.hysteresis_db),
            attack: within(self.attack, Self::TIME_RANGE, default.attack),
            hold: within(self.hold, Self::TIME_RANGE, default.hold),
            release: within(self.release, Self::TIME_RANGE, default.release),
            low_cut: self.low_cut,
        }
    }
}

impl Default for DuckKey {
    fn default() -> Self {
        Self { threshold_db: -40.0, hysteresis_db: 4.0, attack: 0.1, hold: 0.8, release: 1.0, low_cut: true }
    }
}

/// The show's exclusive mode: while on, a starting cue without a setting of its own fades out and stops the cues
/// already running.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Exclusive {
    pub on: bool,
    /// Seconds of the fade out.
    pub fade: f64,
    pub scope: OthersScope,
    /// The curve of the fade out; `None`: [`FadeCurve::FADE_OUT`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub curve: Option<FadeCurve>,
}

impl Exclusive {
    /// The curve it fades the others out along.
    pub fn curve(&self) -> FadeCurve {
        self.curve.clone().unwrap_or(FadeCurve::FADE_OUT)
    }

    /// The same as a cue's effect on the others: what a cue without one of its own does, and where one of its own
    /// starts from.
    pub fn effect(&self) -> OthersEffect {
        OthersEffect {
            effect: if self.on { OthersAction::FadeOut } else { OthersAction::None },
            fade: self.fade,
            scope: self.scope,
            curve: self.curve.clone(),
            ..OthersEffect::default()
        }
    }
}

impl Default for Exclusive {
    fn default() -> Self {
        Self { on: false, fade: 2.0, scope: OthersScope::All, curve: None }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OthersAction {
    /// Others keep playing.
    #[default]
    None,
    /// Exclusive: others fade out and stop.
    FadeOut,
    /// Others are lowered by `duck_db` while this cue runs (with a key: while it sounds), then come back.
    Duck,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OthersScope {
    #[default]
    All,
    /// Only cues that share a bus with it.
    Bus,
    /// Only what the soundboard's buttons play of their own, so one sound of the board replaces another while the
    /// cue list plays on.
    Board,
}
