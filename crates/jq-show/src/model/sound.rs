//! Cues that play files: sound cues, playlists, and the speed they play at.

use std::ops::RangeInclusive;

use serde::{Deserialize, Serialize};

use super::follow::Repeat;
use super::written::{default_true, is_true, is_zero, omit_default_sends, omit_in_file};
use crate::bus::{BusSend, default_sends};
use crate::curve::FadeCurves;
use crate::effect::Effect;
use crate::parts::Part;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SoundCue {
    /// Path relative to the media folder, always with `/` separators; empty
    /// for a placeholder ([`SoundCue::is_placeholder`]).
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub file: String,
    /// Where it goes and how loud: never empty, no bus twice.
    #[serde(default = "default_sends", skip_serializing_if = "omit_default_sends")]
    pub busses: Vec<BusSend>,
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub volume_db: f64,
    /// Added to `volume_db` so the file plays at the show's loudness
    /// target; `None` = not normalized.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub normalize_db: Option<f64>,
    /// -1 (left) … +1 (right).
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub pan: f64,
    /// Start position, seconds in cue time (the file's time without
    /// [`SoundCue::parts`]).
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub start: f64,
    /// End position, seconds in cue time; `None` = the end of the parts (of the file).
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub end: Option<f64>,
    /// Repeats of the start–end range; ignored while the cue has vamps.
    #[serde(default, rename = "loop", skip_serializing_if = "omit_in_file")]
    pub loop_mode: Repeat,
    /// Seconds (cue time) between two passes of the loop: silence after
    /// each pass, or, negative, the next pass starts this long before the
    /// current one ends and both overlap (by at most half the range).
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub loop_gap: f64,
    /// Regions repeated until an exit-loop cue releases them, in cue time, in order.
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub vamps: Vec<Vamp>,
    /// Points in cue time (seconds) where an exit "at next mark" may leave
    /// a vamp, e.g. bar starts.
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub marks: Vec<f64>,
    /// The parts of the file the cue plays, in order;
    /// none: the whole file. See [`crate::parts`].
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub parts: Vec<Part>,
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub fade_in: f64,
    /// Fade time used when this cue is faded without an explicit time, and
    /// for the end fade.
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub fade_out: f64,
    /// Fade out automatically before the end position.
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub end_fade: bool,
    /// Of the fade-in and the fade-out.
    #[serde(flatten)]
    pub curves: FadeCurves,
    /// Rate, pitch preservation and transposition.
    #[serde(flatten)]
    pub speed: Speed,
    /// What it goes through before its level, in this order; at most [`MAX_EFFECTS`](crate::MAX_EFFECTS).
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub effects: Vec<Effect>,
}

impl SoundCue {
    /// Whether it plays until its loop is left or it is stopped: it has vamps or loops forever.
    pub fn loops_on(&self) -> bool {
        !self.vamps.is_empty() || self.loop_mode == Repeat::Forever
    }

    /// A placeholder: a sound cue without a file yet (`file` empty), set in
    /// the list before the sound exists. It plays nothing.
    pub fn placeholder() -> Self {
        Self::new("")
    }

    pub fn is_placeholder(&self) -> bool {
        self.file.is_empty()
    }

    /// Seconds (file time) each jump back of the loop over a range of
    /// `range` seconds adds: the gap, an overlap of at most half the range.
    pub fn pass_gap(&self, range: f64) -> f64 {
        if self.loop_gap.is_finite() { self.loop_gap.max(-range / 2.0) } else { 0.0 }
    }

    pub fn new(file: impl Into<String>) -> Self {
        Self {
            file: file.into(),
            busses: default_sends(),
            volume_db: 0.0,
            normalize_db: None,
            pan: 0.0,
            start: 0.0,
            end: None,
            loop_mode: Repeat::Off,
            loop_gap: 0.0,
            vamps: Vec::new(),
            marks: Vec::new(),
            parts: Vec::new(),
            fade_in: 0.0,
            fade_out: 0.0,
            end_fade: false,
            curves: FadeCurves::default(),
            speed: Speed::default(),
            effects: Vec::new(),
        }
    }
}

/// A vamp region, seconds in cue time.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Vamp {
    pub start: f64,
    pub end: f64,
}

/// Seconds rounded to whole milliseconds, as times in a file are kept.
pub fn round_ms(secs: f64) -> f64 {
    (secs * 1000.0).round() / 1000.0
}

/// Marks as a sound cue keeps them: sorted, each time (to the millisecond) once.
pub fn tidy_marks(marks: impl IntoIterator<Item = f64>) -> Vec<f64> {
    let mut marks: Vec<f64> = marks.into_iter().map(round_ms).collect();
    marks.sort_by(f64::total_cmp);
    marks.dedup();
    marks
}

/// A pan, from left to right.
pub const PAN_RANGE: RangeInclusive<f64> = -1.0..=1.0;
/// Lowest and highest rate a cue plays at, percent.
pub const RATE_MIN: f64 = 50.0;
pub const RATE_MAX: f64 = 150.0;
/// The largest step of a rate, points: from one end of the range to the other.
pub const RATE_STEP_MAX: f64 = RATE_MAX - RATE_MIN;
/// Largest transposition up or down, semitones.
pub const TRANSPOSE_MAX: f64 = 12.0;

/// How fast and at what pitch a sound or playlist cue plays.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Speed {
    /// Percent of the original speed (100 = original), 50–150.
    #[serde(default = "default_rate", skip_serializing_if = "is_default_rate")]
    pub rate: f64,
    /// The pitch stays when the rate changes (like QLab); off, it follows
    /// the rate like a tape (varispeed).
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    pub preserve_pitch: bool,
    /// Semitones up (positive) or down, −12…+12, also fractions.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub transpose: f64,
}

impl Default for Speed {
    fn default() -> Self {
        Self { rate: default_rate(), preserve_pitch: true, transpose: 0.0 }
    }
}

impl Speed {
    /// Within the ranges playback allows (NaN as the default).
    pub fn clamped(self) -> Self {
        let rate = if self.rate.is_nan() { default_rate() } else { self.rate.clamp(RATE_MIN, RATE_MAX) };
        let transpose =
            if self.transpose.is_nan() { 0.0 } else { self.transpose.clamp(-TRANSPOSE_MAX, TRANSPOSE_MAX) };
        Self { rate, transpose, ..self }
    }

    /// Rate (file time per real time) and pitch (frequency factor) for the
    /// engine; equal for varispeed.
    pub fn factors(self) -> (f64, f64) {
        let s = self.clamped();
        let rate = s.rate / 100.0;
        let shift = 2f64.powf(s.transpose / 12.0);
        (rate, if s.preserve_pitch { shift } else { rate * shift })
    }
}

pub(super) fn default_rate() -> f64 {
    100.0
}

fn is_default_rate(rate: &f64) -> bool {
    *rate == 100.0
}

/// Several files played one after the other as one cue (walk-in, interval).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PlaylistCue {
    /// Played in this order.
    pub items: Vec<PlaylistItem>,
    /// Where it goes and how loud: never empty, no bus twice.
    #[serde(default = "default_sends", skip_serializing_if = "omit_default_sends")]
    pub busses: Vec<BusSend>,
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub volume_db: f64,
    /// -1 (left) … +1 (right), for every item.
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub pan: f64,
    /// Fade-in of every item.
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub fade_in: f64,
    /// Fade time when the cue is faded without an explicit time.
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub fade_out: f64,
    /// Silence between items, seconds.
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub gap: f64,
    /// Start over after the last item.
    #[serde(default, rename = "loop", skip_serializing_if = "omit_in_file")]
    pub looping: bool,
    /// Play the items in a random order instead of the list's.
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub shuffle: Shuffle,
    /// Of the fade-in and the fade-out.
    #[serde(flatten)]
    pub curves: FadeCurves,
    /// Rate, pitch preservation and transposition of every item.
    #[serde(flatten)]
    pub speed: Speed,
    /// What every item goes through before its level, in this order; at most [`MAX_EFFECTS`](crate::MAX_EFFECTS).
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub effects: Vec<Effect>,
}

/// One entry of a playlist: its file, the parts of it that play, and what it
/// plays with instead of the playlist's settings.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PlaylistItem {
    /// Path relative to the media folder.
    pub file: String,
    /// Normalization offset of the file, added to the volume; `None` = not
    /// normalized.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub normalize_db: Option<f64>,
    /// The parts of the file the item plays, in order,
    /// as a sound cue's ([`SoundCue::parts`]); none: the whole file. They
    /// make the item's own cue time, in which its start and end count.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parts: Vec<Part>,
    #[serde(flatten)]
    pub overrides: ItemOverrides,
}

impl PlaylistItem {
    pub fn new(file: impl Into<String>) -> Self {
        Self { file: file.into(), normalize_db: None, parts: Vec::new(), overrides: ItemOverrides::default() }
    }

    /// Whether it plays with any setting of its own; a gain or start of 0 is none.
    pub fn has_overrides(&self) -> bool {
        self.overrides != ItemOverrides::default()
    }
}

/// What one playlist item plays with instead of the playlist's settings;
/// every field left out keeps the playlist's.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ItemOverrides {
    /// Added to the playlist's volume (like a normalization offset), so the
    /// item stays this much louder or quieter when the playlist's volume is
    /// changed or faded.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub gain_db: f64,
    /// Start position, seconds in the item's cue time (the file's time
    /// without [`PlaylistItem::parts`]; a playlist plays its items from their
    /// start).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub start: f64,
    /// End position, seconds in the item's cue time; `None` = the end of the
    /// parts (of the file).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end: Option<f64>,
    /// -1 (left) … +1 (right).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pan: Option<f64>,
    /// Percent, like [`Speed::rate`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rate: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preserve_pitch: Option<bool>,
    /// Semitones, like [`Speed::transpose`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transpose: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fade_in: Option<f64>,
    /// Fade time when the item is faded without an explicit time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fade_out: Option<f64>,
}

impl ItemOverrides {
    /// Of `gain_db`, as it is offered.
    pub const GAIN_RANGE: RangeInclusive<f64> = -60.0..=24.0;

    /// `speed` with the overridden values instead.
    pub fn speed_over(&self, speed: Speed) -> Speed {
        Speed {
            rate: self.rate.unwrap_or(speed.rate),
            preserve_pitch: self.preserve_pitch.unwrap_or(speed.preserve_pitch),
            transpose: self.transpose.unwrap_or(speed.transpose),
        }
    }
}

impl PlaylistCue {
    pub fn new(files: Vec<String>) -> Self {
        Self {
            items: files.into_iter().map(PlaylistItem::new).collect(),
            busses: default_sends(),
            volume_db: 0.0,
            pan: 0.0,
            fade_in: 0.0,
            fade_out: 0.0,
            gap: 0.0,
            looping: false,
            shuffle: Shuffle::Off,
            curves: FadeCurves::default(),
            speed: Speed::default(),
            effects: Vec::new(),
        }
    }

    /// Item `index` as a sound cue with the playlist's settings and the
    /// item's own (its parts too); the volume includes the item's gain.
    pub fn item(&self, index: usize) -> Option<SoundCue> {
        let item = self.items.get(index)?;
        let o = &item.overrides;
        Some(SoundCue {
            busses: self.busses.clone(),
            volume_db: self.volume_db + o.gain_db,
            normalize_db: item.normalize_db,
            pan: o.pan.unwrap_or(self.pan),
            fade_in: o.fade_in.unwrap_or(self.fade_in),
            fade_out: o.fade_out.unwrap_or(self.fade_out),
            curves: self.curves.clone(),
            speed: o.speed_over(self.speed),
            start: o.start,
            end: o.end,
            parts: item.parts.clone(),
            effects: self.effects.clone(),
            ..SoundCue::new(item.file.clone())
        })
    }

    /// Takes the parts, start and end of item `index` from `sound`, the item as
    /// [`PlaylistCue::item`] gives it after an edit of its parts (which moves
    /// start and end along with their material). Nothing for an item not there.
    pub fn set_item_parts(&mut self, index: usize, sound: &SoundCue) {
        if let Some(item) = self.items.get_mut(index) {
            item.parts.clone_from(&sound.parts);
            (item.overrides.start, item.overrides.end) = (sound.start, sound.end);
        }
    }
}

/// Random playing order of a playlist.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Shuffle {
    /// In the list's order.
    #[default]
    Off,
    /// Drawn anew at every start; a repeating playlist keeps it for all passes.
    PerStart,
    /// Drawn anew for every pass of a repeating playlist (a pass never
    /// starts with the item just played); without repeat like `PerStart`.
    PerPass,
}

impl Shuffle {
    pub fn is_off(&self) -> bool {
        *self == Shuffle::Off
    }
}
