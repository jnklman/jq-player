//! What the UI words: a message of a kind with its data, or a text from the
//! system (a device, file or network error) that is shown as it is. The
//! backend's layers build these instead of texts; the UI has the wording
//! (`detail_text` in `crates/jq-app/src/errors.rs`, which names every kind).
//! The remote page gets those that reach a device as JSON (`{ "kind": …, … }` or a string; its
//! `remote/src/lib/errors.ts`, with `Detail` in its `lib/api.ts`).

use std::fmt;

use serde::Serialize;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Detail {
    // Audio devices (`jq-audio`)
    AudioHostUnavailable {
        name: String,
        available: String,
    },
    AudioNoDefaultDevice,
    AudioDeviceNotFound {
        name: String,
    },
    AudioUnsupportedFormat {
        format: String,
    },
    AudioCpal {
        error: String,
    },
    AudioStopped,
    /// It does not come back from opening or closing the device.
    AudioDriverHangs,
    AudioChannels,
    AudioDeviceGone,
    AudioStreamInvalidated,
    AudioHostLost,
    AudioDefaultChanged,
    AudioNoData,
    AudioXruns {
        count: u32,
    },
    AudioLostRecovering {
        reason: Box<Detail>,
    },
    /// `error`: why the last attempt to open the device again failed.
    AudioLostLastAttempt {
        reason: Box<Detail>,
        error: Box<Detail>,
    },
    AudioNoDefaultInput,
    AudioInputNotFound {
        name: String,
    },
    /// The system's privacy settings.
    AudioInputDenied,
    /// The input has fewer; from 1.
    AudioInputChannel {
        channel: u16,
        channels: u16,
    },
    /// The output's ASIO driver has to be opened again, with its inputs.
    AudioAsioInputsClosed,
    /// The one that is in use.
    AudioAsioOtherDriver {
        name: String,
    },
    AudioAsioOutputDown,
    /// What another program plays cannot be captured on this system.
    AudioNoProgramCapture,
    /// This Windows is too old for it.
    AudioProgramCaptureTooOld,
    AudioProgramNotRunning {
        name: String,
    },
    /// The program to capture is this one.
    AudioProgramOwn,
    /// It has started this program, which would be captured with it.
    AudioProgramParent {
        name: String,
    },
    AudioProgramCapture {
        error: String,
    },

    // Engine
    EngineQueueFull,
    EngineSampleRateMismatch {
        buffer: u32,
        engine: u32,
    },
    EngineInvalidRegion {
        problem: RegionProblem,
    },
    /// Channels counted from 1.
    EngineOutputChannel {
        first: usize,
        second: usize,
        channels: usize,
    },

    // Media files
    MediaFile {
        path: String,
        reason: Box<Detail>,
    },
    MediaNoAudioTrack,
    MediaUnsupportedCodec {
        codec: String,
    },
    MediaMidi,
    MediaResampleFailed {
        message: String,
    },
    MediaCancelled,
    MediaReadError {
        error: String,
    },
    /// The drive or network folder it is on does not respond.
    MediaNoAnswer,
    MediaUnsupported,
    MediaCorrupt,
    MediaSeekFailed,
    MediaTooLarge,
    MediaDecodeError,
    CopyNoFileName,
    CopyCancelled,
    Exists {
        path: String,
    },
    OutsideMedia,

    // MIDI and OSC
    MidiUnavailable {
        error: String,
    },
    MidiNoInput {
        name: String,
    },
    MidiInputError {
        name: String,
        error: String,
    },
    MidiNoOutput {
        name: String,
    },
    MidiOutputError {
        name: String,
        error: String,
    },
    /// The device of the port was there and is not any more.
    MidiPortGone {
        name: String,
    },
    /// The port takes nothing (any more).
    MidiOutputHangs {
        name: String,
    },
    MidiMscNoCue {
        number: String,
    },
    MidiOutOfRange {
        what: MidiValue,
        value: u8,
    },
    /// From 1.
    MidiBadChannel {
        channel: u16,
    },
    MidiMscCueDigits {
        text: String,
    },
    OscSenderStopped {
        target: String,
    },
    OscAddressNotFound {
        target: String,
    },
    OscAddressSlash {
        address: String,
    },
    OscEncodeFailed {
        error: String,
    },

    // Running cues
    RunnerStillCopying,
    RunnerFileNotLoadable {
        error: Box<Detail>,
    },
    RunnerNoOscDevice,
    RunnerOscNoAddress {
        device: String,
    },
    RunnerOscDeviceMissing {
        device: String,
    },
    RunnerOscUnavailable,
    RunnerNoMidiOutput,

    // The program's own updater
    UpdateNoDownload,
    UpdateBadSignature,
    UpdateWrongFormat,
    UpdatePackageFailed,
    UpdateTooLarge,
    UpdateNotBundled,

    /// A text from the system, shown as it is.
    #[serde(untagged)]
    Text(String),
}

/// What is wrong with the playback region of a voice.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RegionProblem {
    StartAfterEnd,
    LoopBackwards,
    LoopPastEnd,
    LoopsUnordered,
    MarksUnsorted,
}

/// A value of an outgoing MIDI message.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MidiValue {
    Program,
    Controller,
    Value,
    Note,
    Velocity,
    MscDevice,
}

impl Detail {
    /// A text from the system, shown as it is.
    pub fn text(text: impl Into<String>) -> Self {
        Self::Text(text.into())
    }
}

impl From<String> for Detail {
    fn from(text: String) -> Self {
        Self::Text(text)
    }
}

impl From<&str> for Detail {
    fn from(text: &str) -> Self {
        Self::text(text)
    }
}

/// For logs: a text as it is, a message as its data.
impl fmt::Display for Detail {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Text(text) => f.write_str(text),
            other => write!(f, "{other:?}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    /// What the remote page reads.
    #[test]
    fn a_message_is_sent_with_its_kind_and_data_and_a_text_as_text() {
        let sent = |detail: Detail| serde_json::to_value(detail).unwrap();
        assert_eq!(sent(Detail::MediaCorrupt), json!({ "kind": "media_corrupt" }));
        let reason = Box::new(Detail::text("disk full"));
        assert_eq!(
            sent(Detail::MediaFile { path: "a.wav".into(), reason }),
            json!({ "kind": "media_file", "path": "a.wav", "reason": "disk full" })
        );
        assert_eq!(
            sent(Detail::MidiOutOfRange { what: MidiValue::MscDevice, value: 200 }),
            json!({ "kind": "midi_out_of_range", "what": "msc_device", "value": 200 })
        );
        assert_eq!(
            sent(Detail::EngineInvalidRegion { problem: RegionProblem::LoopPastEnd }),
            json!({ "kind": "engine_invalid_region", "problem": "loop_past_end" })
        );
    }

    #[test]
    fn a_text_reads_as_it_is_in_logs() {
        assert_eq!(Detail::text("disk full").to_string(), "disk full");
        assert_eq!(Detail::MediaMidi.to_string(), "MediaMidi");
    }
}
