//! Cues that send OSC and MIDI, and the devices OSC goes to.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::written::omit_in_file;

/// A named network target, e.g. "Lighting desk" → 192.168.1.20:8000.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NetDevice {
    pub id: String,
    pub name: String,
    /// IP address (or host name; resolving it may take a moment).
    pub host: String,
    pub port: u16,
    /// The library device template this device was made from; cues from
    /// that library's presets go to it.
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub template: Option<DeviceTemplateRef>,
}

/// A device template of a cue library.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceTemplateRef {
    pub library: Uuid,
    pub device: String,
}

/// Sends OSC messages over UDP to one device.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct OscCue {
    /// [`NetDevice::id`]; `None` = not set yet.
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub device: Option<String>,
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub messages: Vec<OscMessage>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct OscMessage {
    /// e.g. `/pb/1/go`.
    pub address: String,
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub args: Vec<OscArg>,
}

/// Stored tagged, `{"int": 1}`, `{"float": 1.0}`, `{"string": "go"}`, so a
/// float 1.0 stays apart from an int 1 even where the number is written `1`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OscArg {
    Int(i32),
    #[serde(deserialize_with = "finite_f32")]
    Float(f32),
    String(String),
}

/// A float beyond what OSC can send becomes the largest one: infinity would
/// be saved as `null`, which no show file can be read with again.
fn finite_f32<'de, D: serde::Deserializer<'de>>(d: D) -> Result<f32, D::Error> {
    Ok((f64::deserialize(d)? as f32).clamp(f32::MIN, f32::MAX))
}

/// Sends MIDI messages to the machine's MIDI output (machine settings).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MidiCue {
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub messages: Vec<MidiMessage>,
}

/// One outgoing message; channels are 0-based (shown as 1–16).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum MidiMessage {
    ProgramChange {
        channel: u8,
        program: u8,
    },
    ControlChange {
        channel: u8,
        controller: u8,
        value: u8,
    },
    NoteOn {
        channel: u8,
        note: u8,
        velocity: u8,
    },
    NoteOff {
        channel: u8,
        note: u8,
    },
    /// MIDI Show Control, e.g. GO on cue 12.5 of a lighting desk.
    Msc {
        /// Device id of the receiver; 127 = all devices.
        device: u8,
        command: MscCommand,
        /// Cue number, digits and `.`; empty = the receiver's next cue.
        #[serde(default, skip_serializing_if = "omit_in_file")]
        cue: String,
        /// Optional cue list.
        #[serde(default, skip_serializing_if = "omit_in_file")]
        list: String,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MscCommand {
    Go,
    Stop,
    Resume,
}
