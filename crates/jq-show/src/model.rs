//! The show as it is stored: a [`Show`] of [`Cue`]s, each type of cue with its settings.

use std::ops::RangeInclusive;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::board::BoardPage;
use crate::bus::Bus;
use crate::input::Input;
use crate::timecode::FrameRate;

mod control;
mod cue;
mod follow;
mod levels;
mod list;
mod mark;
mod message;
mod others;
mod own;
mod sound;
mod written;

pub use control::{
    AllKeyword, ExitLoop, ExitLoopCue, ExitMode, GoToCue, LoopLevel, MAX_COUNTDOWN, PanCue, PauseAction,
    PauseCue, PositionCue, PositionTo, PreviousKeyword, RateCue, ResetCue, StartFade, StartStopAction,
    StartStopCue, Stopwatch, StopwatchAction, StopwatchCue, TargetMode, Targets, TriggerKeyword,
    VolumeAction, VolumeCue,
};
pub use cue::{
    Chord, ControlKind, Cue, CueKind, GroupCue, GroupMode, MidiTrigger, ParamValue, PresetRef, SceneCue,
    SecondTrigger, WaitCue, color_value,
};
pub use follow::{Follow, FollowKind, FollowWhen, Repeat};
pub use levels::{LevelChanges, LevelLimits, SILENCE_DB};
pub use list::{all_armed, scene_start, with_inner};
pub use mark::{
    CueStart, Mark, MarkFunction, MarkPlace, MarkTrigger, Passes, TriggerId, jump_marks, keep_triggers,
    sort_marks, tidy_marks, with_jump_marks,
};
pub use message::{
    DeviceTemplateRef, MidiCue, MidiMessage, MscCommand, NetDevice, OscArg, OscCue, OscMessage,
};
pub use others::{DuckKey, Exclusive, OthersAction, OthersEffect, OthersScope};
pub use own::OwnPlace;
pub use sound::{
    ItemOverrides, PAN_RANGE, PlaylistCue, PlaylistItem, RATE_MAX, RATE_MIN, RATE_STEP_MAX, Shuffle,
    SoundCue, Speed, TRANSPOSE_MAX, Vamp, round_ms,
};
use written::{
    default_busses, default_loudness_target, default_media_root, omit_default_busses,
    omit_default_loudness_target, omit_default_media_root,
};
pub(crate) use written::{
    default_plain_curve, omit_default_plain_curve, omit_default_sends, omit_in_file, omit_one,
    show_file_json, writing_file,
};

pub const FORMAT: &str = "jqshow";
/// Version of the show file, raised when a minor or major release adds
/// something that programs before it would lose on saving; what a patch
/// release writes never changes. A show with a higher version is refused as
/// too new; one below [`BASE_VERSION`] is converted on opening. A show is
/// written with the lowest version that holds all of it (`needed_version`),
/// so older programs still open what they know completely.
pub const VERSION: u32 = 7;
/// The lowest version read as it is and the lowest written. Files of the
/// versions before are converted by [`crate::migrate`], the only place that
/// knows them.
pub const BASE_VERSION: u32 = 7;

/// How deep groups nest: a group in a group in a group, no deeper.
pub const MAX_GROUP_DEPTH: usize = 3;

/// The lowest file version that knows everything `show` uses. Whatever is
/// added to the show file after the release of [`BASE_VERSION`] is a case
/// here, under the version raised for it, with a line saying what it was.
fn needed_version(_show: &Show) -> u32 {
    BASE_VERSION
}

/// An id of its own type: random, stored as a UUID.
macro_rules! new_id {
    ($(#[$doc:meta])* $name:ident) => {
        $(#[$doc])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name(pub Uuid);

        impl $name {
            pub fn new() -> Self {
                Self(Uuid::new_v4())
            }
        }

        impl Default for $name {
            fn default() -> Self {
                Self::new()
            }
        }
    };
}
pub(crate) use new_id;

/// A new id for something of a show that is known by a short text: a bus, an input, a stopwatch, a device.
pub fn short_id() -> String {
    let mut id = Uuid::new_v4().simple().to_string();
    id.truncate(8);
    id
}

new_id! {
    /// Stable internal cue identity; references between cues use it, never the number.
    CueId
}

new_id! {
    /// Cues sharing one are instances of each other: the editor keeps
    /// everything but their identity, labels and list position identical (see
    /// [`Cue::copy_shared`]).
    LinkId
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Show {
    pub format: String,
    /// [`VERSION`]; in the file the one needed.
    pub version: u32,
    /// Stable identity; this machine's settings for the show (output and
    /// input routing, OSC addresses) are filed under it.
    pub id: Uuid,
    /// Name shown in the app; independent of the show file and folder names.
    pub name: String,
    /// Media folder, relative to the show file's folder.
    #[serde(default = "default_media_root", skip_serializing_if = "omit_default_media_root")]
    pub media_root: String,
    /// At most [`MAX_BUSSES`](crate::MAX_BUSSES).
    #[serde(default = "default_busses", skip_serializing_if = "omit_default_busses")]
    pub busses: Vec<Bus>,
    /// What live cues can play, at most [`MAX_INPUTS`](crate::MAX_INPUTS). What each is on a machine is up to its
    /// settings.
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub inputs: Vec<Input>,
    /// Whether a cue that sounds fades out the cues already running when it
    /// starts, unless it has a setting of its own ([`Cue::others`]).
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub exclusive: Exclusive,
    /// Keeps the show in show mode until unlocked (against slipping into
    /// edit mode during a performance).
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub show_mode_locked: bool,
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub level_limits: LevelLimits,
    /// Loudness that normalized cues are brought to, LUFS.
    #[serde(default = "default_loudness_target", skip_serializing_if = "omit_default_loudness_target")]
    pub loudness_target: f64,
    /// How cue numbers read, and so which number a new cue gets.
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub numbering: Numbering,
    /// New sound and playlist cues are normalized as soon as their files are
    /// measured.
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub normalize_on_import: bool,
    /// Of the timecode its cues send. The receiver has to be set to the same one.
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub timecode_rate: FrameRate,
    /// Network targets of OSC cues; a machine can override the address in
    /// its settings.
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub devices: Vec<NetDevice>,
    /// Named stopwatches (performance time, interval length); their time
    /// runs in the show controller, for the session only.
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub stopwatches: Vec<Stopwatch>,
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub cues: Vec<Cue>,
    /// The pages of the soundboard; their buttons' own cues are in no list.
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub soundboard: Vec<BoardPage>,
}

impl Default for Show {
    fn default() -> Self {
        Self {
            format: FORMAT.into(),
            version: VERSION,
            id: Uuid::new_v4(),
            name: String::new(),
            media_root: default_media_root(),
            busses: default_busses(),
            inputs: Vec::new(),
            exclusive: Exclusive::default(),
            show_mode_locked: false,
            level_limits: LevelLimits::default(),
            loudness_target: default_loudness_target(),
            numbering: Numbering::default(),
            normalize_on_import: false,
            timecode_rate: FrameRate::default(),
            devices: Vec::new(),
            stopwatches: Vec::new(),
            cues: Vec::new(),
            soundboard: Vec::new(),
        }
    }
}

/// The settings a new show can start with: how the show behaves, apart from
/// its busses, devices and cues.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ShowPreset {
    pub exclusive: Exclusive,
    pub numbering: Numbering,
    pub level_limits: LevelLimits,
    pub loudness_target: f64,
    pub normalize_on_import: bool,
    pub timecode_rate: FrameRate,
}

impl Default for ShowPreset {
    fn default() -> Self {
        Self::of(&Show::default())
    }
}

impl ShowPreset {
    /// Range of the loudness target, LUFS.
    pub const LOUDNESS_TARGETS: RangeInclusive<f64> = -40.0..=-6.0;

    /// The settings `show` has.
    pub fn of(show: &Show) -> Self {
        Self {
            exclusive: show.exclusive.clone(),
            numbering: show.numbering,
            level_limits: show.level_limits,
            loudness_target: show.loudness_target,
            normalize_on_import: show.normalize_on_import,
            timecode_rate: show.timecode_rate,
        }
    }

    /// Gives a new `show` these settings (cues in it are left as they are).
    pub fn apply(self, show: &mut Show) {
        show.exclusive = self.exclusive;
        show.numbering = self.numbering;
        show.level_limits = self.level_limits;
        show.loudness_target = self.loudness_target;
        show.normalize_on_import = self.normalize_on_import;
        show.timecode_rate = self.timecode_rate;
    }
}

/// How cue numbers read (see [`crate::new_numbers`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Numbering {
    /// A decimal number: 1.10 is 1.1, and between 2 and 3 is room for 2.5.
    #[default]
    Decimal,
    /// Whole numbers joined by dots, each counted on its own: 1.10 comes
    /// after 1.9, and between 2 and 3 a cue gets 2.1.
    Parts,
}

#[cfg(test)]
mod tests;
