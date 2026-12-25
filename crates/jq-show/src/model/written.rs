//! How a show is written to its file: which fields are left out there, as reading gives them the same value.

use super::control::default_crossfade_ms;
use super::{Show, needed_version};
use crate::bus::{Bus, BusSend, default_sends};
use crate::curve::FadeCurve;

pub(super) fn default_loudness_target() -> f64 {
    -20.0
}

pub(super) fn default_media_root() -> String {
    "media".into()
}

pub(super) fn default_busses() -> Vec<Bus> {
    vec![Bus::new(Bus::MAIN, "Main")]
}

pub(super) fn default_true() -> bool {
    true
}

pub(super) fn is_true(b: &bool) -> bool {
    *b
}

pub(super) fn is_zero(x: &f64) -> bool {
    *x == 0.0
}

thread_local! {
    /// Set while [`show_file_json`] runs on this thread.
    static WRITING_FILE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// The show as written to its file: fields at the value they get when
/// missing are left out, and the version is the lowest that holds it all.
/// Everywhere else (the UI) every field is sent.
pub(crate) fn show_file_json(show: &Show) -> Vec<u8> {
    let show = Show { version: needed_version(show), ..show.clone() };
    WRITING_FILE.set(true);
    let json = serde_json::to_vec_pretty(&show);
    WRITING_FILE.set(false);
    json.expect("show serializes")
}

/// Whether [`show_file_json`] runs on this thread.
pub(crate) fn writing_file() -> bool {
    WRITING_FILE.get()
}

/// The curve of a pan, rate or effect cue without one in the file.
pub(crate) fn default_plain_curve() -> FadeCurve {
    FadeCurve::S_CURVE
}

pub(crate) fn omit_default_plain_curve(curve: &FadeCurve) -> bool {
    WRITING_FILE.get() && *curve == default_plain_curve()
}

/// For fields with `#[serde(default)]`; each must match what reading a
/// missing field gives, or a saved show would load changed.
pub(crate) fn omit_in_file<T: Default + PartialEq>(value: &T) -> bool {
    WRITING_FILE.get() && *value == T::default()
}

/// For a count that is 1 when missing.
pub(crate) fn omit_one(value: &u32) -> bool {
    WRITING_FILE.get() && *value == 1
}

pub(super) fn omit_default_media_root(value: &String) -> bool {
    WRITING_FILE.get() && *value == default_media_root()
}

pub(super) fn omit_default_busses(value: &Vec<Bus>) -> bool {
    WRITING_FILE.get() && *value == default_busses()
}

pub(super) fn omit_default_loudness_target(value: &f64) -> bool {
    WRITING_FILE.get() && *value == default_loudness_target()
}

pub(crate) fn omit_default_sends(value: &Vec<BusSend>) -> bool {
    WRITING_FILE.get() && *value == default_sends()
}

pub(super) fn omit_default_crossfade_ms(value: &f64) -> bool {
    WRITING_FILE.get() && *value == default_crossfade_ms()
}
