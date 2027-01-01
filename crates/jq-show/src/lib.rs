//! Show model of jQ Player: cues, the JSON show file and portable media paths.

mod board;
mod bus;
mod checks;
mod curve;
mod edit;
mod effect;
mod error;
mod file;
pub mod files;
mod input;
pub mod migrate;
mod model;
mod number;
pub mod parts;
pub mod paths;
mod place;
mod timecode;
mod timing;

pub use board::*;
pub use bus::*;
pub use checks::{TimeField, ValueIssue, check_values};
pub use curve::*;
pub use edit::Editor;
pub use effect::*;
pub use error::ShowError;
pub use file::{SHOW_FILE_EXTENSION, ShowFile, ShowFileError};
pub use input::{Input, LiveCue, MAX_INPUTS};
pub use model::*;
pub use number::{new_numbers, number_inside};
pub use parts::{Material, Part, Pass, Remap};
pub use place::{Apart, MediaPlace, Outside, is_inside};
pub use timecode::{
    Address, FrameRate, NotAnAddress, OnPass, SoundTimecode, TimecodeCue, TimecodeSpan, TimecodeStart,
};
pub use timing::{TimingIssue, check_timing};
