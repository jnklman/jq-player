//! The curves of fades in the UI: how one reads, where its levels lie ([`share_of`], [`level_of`]), the button that
//! shows one and opens the editor ([`button`]), and the editor itself ([`editor`], what a pull on the drawn line does in
//! [`edit`]). Every fade that has a curve is edited here.

pub mod button;
mod edit;
pub mod editor;
mod morph;
mod plot;
mod presets;

use gpui_kit::{App, Entity};
use jq_engine::{fader_db, fader_position};
use jq_show::{FadeCurve, FadeDomain, FadeShape, LevelLimits, OthersAction, OthersEffect, SILENCE_DB};

use crate::i18n::t;
use crate::store::Store;

/// What a curve is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Way {
    /// A fade up from silence.
    In,
    /// A fade down to silence.
    Out,
    /// A fade to a level, up or down as it comes; drawn downwards.
    Level,
    /// A change of a value that is no level (pan, rate); it has no domain. Drawn upwards.
    Value,
}

impl Way {
    /// Whether it is drawn going up.
    pub fn rising(self) -> bool {
        matches!(self, Self::In | Self::Value)
    }

    /// `curve` as a cue has it for this: one that is slow at a level as ease in or out where the way is known, one of
    /// a value without a domain.
    pub fn fitted(self, curve: FadeCurve) -> FadeCurve {
        match self {
            Self::In => curve.along(true),
            Self::Out => curve.along(false),
            Self::Level => curve,
            Self::Value => curve.along(true).plain(),
        }
    }

    /// Whether `one` and `other` sound the same.
    pub fn same(self, one: &FadeCurve, other: &FadeCurve) -> bool {
        self.fitted(one.unnoted()) == self.fitted(other.unnoted())
    }
}

/// The domains in the order they are offered.
pub const DOMAINS: [FadeDomain; 3] = [FadeDomain::Fader, FadeDomain::Decibel, FadeDomain::Amplitude];

pub fn domain_text(domain: FadeDomain) -> String {
    match domain {
        FadeDomain::Fader => t!("curve.domain.fader"),
        FadeDomain::Decibel => t!("curve.domain.decibel"),
        FadeDomain::Amplitude => t!("curve.domain.amplitude"),
    }
}

/// What a domain means for the ear.
fn domain_hint(domain: FadeDomain) -> String {
    match domain {
        FadeDomain::Fader => t!("curve.domain.fader_hint"),
        FadeDomain::Decibel => t!("curve.domain.decibel_hint"),
        FadeDomain::Amplitude => t!("curve.domain.amplitude_hint"),
    }
}

pub fn shape_text(shape: &FadeShape) -> String {
    match shape {
        FadeShape::Linear => t!("curve.shape.linear"),
        FadeShape::SCurve => t!("curve.shape.s_curve"),
        FadeShape::EaseIn => t!("curve.shape.ease_in"),
        FadeShape::EaseOut => t!("curve.shape.ease_out"),
        FadeShape::SlowTop => t!("curve.shape.slow_top"),
        FadeShape::SlowBottom => t!("curve.shape.slow_bottom"),
        FadeShape::Custom(_) => t!("curve.shape.custom"),
    }
}

/// A curve in a few words: its preset's name, else domain and shape (`level`: it is one of levels).
pub fn curve_text(curve: &FadeCurve, level: bool) -> String {
    match &curve.preset {
        Some(preset) if !preset.name.is_empty() => preset.name.clone(),
        _ if level => {
            t!("curve.named", domain = domain_text(curve.domain), shape = shape_text(&curve.shape))
        }
        _ => shape_text(&curve.shape),
    }
}

/// What the curve of `others` is for.
pub fn others_way(others: &OthersEffect) -> Way {
    if others.effect == OthersAction::Duck { Way::Level } else { Way::Out }
}

/// Gives `others` the `curve`, none of its own for the one it has anyway.
pub fn set_others_curve(others: &mut OthersEffect, curve: FadeCurve) {
    others.curve = (curve != others.default_curve()).then_some(curve);
}

/// The minimum level of the open show, from which fades leave silence.
pub fn floor_of(store: &Entity<Store>, cx: &App) -> f64 {
    let show = store.read(cx).show.as_ref();
    show.map_or_else(LevelLimits::default, |show| show.view.show.level_limits).min_db
}

/// The level at `share` (0…1) of the way from silence to 0 dB, dB; `floor_db`: the show's minimum level, from which a
/// fade in dB or of a fader leaves silence.
pub fn level_of(domain: FadeDomain, share: f64, floor_db: f64) -> f64 {
    if share <= 0.0 {
        return SILENCE_DB;
    }
    let share = share.min(1.0);
    match domain {
        FadeDomain::Fader => {
            let (low, high) = (fader_position(floor_db), fader_position(0.0));
            fader_db(low + share * (high - low))
        }
        FadeDomain::Decibel => floor_db * (1.0 - share),
        FadeDomain::Amplitude => 20.0 * share.log10(),
    }
}

/// Where `db` lies between silence (0) and 0 dB (1): [`level_of`] the other way round.
pub fn share_of(domain: FadeDomain, db: f64, floor_db: f64) -> f64 {
    let share = match domain {
        FadeDomain::Fader => {
            let (low, high) = (fader_position(floor_db), fader_position(0.0));
            (fader_position(db) - low) / (high - low)
        }
        FadeDomain::Decibel => 1.0 - db / floor_db,
        FadeDomain::Amplitude => 10f64.powf(db / 20.0),
    };
    if share.is_nan() { 0.0 } else { share.clamp(0.0, 1.0) }
}

/// The gain (0…1) of a fade up from silence (`rising`) or down to it at `t` (0…1) of its time.
pub fn gain_at(curve: &FadeCurve, t: f64, rising: bool, floor_db: f64) -> f64 {
    let way = curve.shape.at(t, rising);
    let share = if rising { way } else { 1.0 - way };
    if curve.domain == FadeDomain::Amplitude {
        return share.clamp(0.0, 1.0);
    }
    let db = level_of(curve.domain, share, floor_db);
    if share <= 0.0 { 0.0 } else { 10f64.powf(db / 20.0) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn levels_and_shares_are_each_others_inverse() {
        for domain in DOMAINS {
            assert_eq!(level_of(domain, 0.0, -60.0), SILENCE_DB);
            assert!(level_of(domain, 1.0, -60.0).abs() < 1e-9);
            for share in [0.1, 0.5, 0.9] {
                let back = share_of(domain, level_of(domain, share, -60.0), -60.0);
                assert!((back - share).abs() < 1e-9, "{domain:?} {share} → {back}");
            }
        }
        assert_eq!(level_of(FadeDomain::Decibel, 0.5, -60.0), -30.0);
        // Half the travel up to unity is still well above half the dB.
        assert!(level_of(FadeDomain::Fader, 0.5, -60.0) > -21.0);
    }

    #[test]
    fn fades_begin_and_end_where_they_should() {
        for domain in DOMAINS {
            for shape in [FadeShape::Linear, FadeShape::EaseIn, FadeShape::SlowTop] {
                let curve = FadeCurve::new(domain, shape);
                let gains = |rising| [0.0, 1.0].map(|t| gain_at(&curve, t, rising, -60.0));
                assert_eq!(gains(true), [0.0, 1.0]);
                assert_eq!(gains(false), [1.0, 0.0]);
            }
        }
    }
}
