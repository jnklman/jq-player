//! Outgoing MIDI messages: their kinds and a fresh message of a kind.

use jq_show::{MidiMessage, MscCommand};

use crate::i18n::t;
use crate::widgets::Choice;

/// The kind of a [`MidiMessage`] (`MidiMessage['kind']`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MidiKind {
    ProgramChange,
    ControlChange,
    NoteOn,
    NoteOff,
    Msc,
}

/// Every kind with its name.
pub fn midi_kinds() -> Vec<Choice<MidiKind>> {
    vec![
        Choice::new(MidiKind::ProgramChange, t!("midi.kind.program_change")),
        Choice::new(MidiKind::ControlChange, t!("midi.kind.control_change")),
        Choice::new(MidiKind::NoteOn, t!("midi.kind.note_on")),
        Choice::new(MidiKind::NoteOff, t!("midi.kind.note_off")),
        Choice::new(MidiKind::Msc, t!("midi.kind.msc")),
    ]
}

/// The kind of `message`.
pub fn kind_of(message: &MidiMessage) -> MidiKind {
    match message {
        MidiMessage::ProgramChange { .. } => MidiKind::ProgramChange,
        MidiMessage::ControlChange { .. } => MidiKind::ControlChange,
        MidiMessage::NoteOn { .. } => MidiKind::NoteOn,
        MidiMessage::NoteOff { .. } => MidiKind::NoteOff,
        MidiMessage::Msc { .. } => MidiKind::Msc,
    }
}

/// The channel of a message that has one (0-based).
pub fn channel_of(message: &MidiMessage) -> Option<u8> {
    match *message {
        MidiMessage::ProgramChange { channel, .. }
        | MidiMessage::ControlChange { channel, .. }
        | MidiMessage::NoteOn { channel, .. }
        | MidiMessage::NoteOff { channel, .. } => Some(channel),
        MidiMessage::Msc { .. } => None,
    }
}

/// A fresh message of `kind`, keeping the channel of `from` where both have one.
pub fn midi_message_of(kind: MidiKind, from: Option<&MidiMessage>) -> MidiMessage {
    let channel = from.and_then(channel_of).unwrap_or(0);
    match kind {
        MidiKind::ProgramChange => MidiMessage::ProgramChange { channel, program: 0 },
        MidiKind::ControlChange => MidiMessage::ControlChange { channel, controller: 0, value: 127 },
        MidiKind::NoteOn => MidiMessage::NoteOn { channel, note: 60, velocity: 127 },
        MidiKind::NoteOff => MidiMessage::NoteOff { channel, note: 60 },
        MidiKind::Msc => {
            MidiMessage::Msc { device: 127, command: MscCommand::Go, cue: String::new(), list: String::new() }
        }
    }
}

/// The MSC commands a message can send, with their names (not translated).
pub fn msc_commands() -> Vec<Choice<MscCommand>> {
    vec![
        Choice::new(MscCommand::Go, msc_name(MscCommand::Go)),
        Choice::new(MscCommand::Stop, msc_name(MscCommand::Stop)),
        Choice::new(MscCommand::Resume, msc_name(MscCommand::Resume)),
    ]
}

/// An MSC command's name, the same in every language.
pub fn msc_name(command: MscCommand) -> &'static str {
    match command {
        MscCommand::Go => "GO",
        MscCommand::Stop => "STOP",
        MscCommand::Resume => "RESUME",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_kind_keeps_the_channel() {
        let note = MidiMessage::NoteOn { channel: 5, note: 61, velocity: 3 };
        assert_eq!(
            midi_message_of(MidiKind::ProgramChange, Some(&note)),
            MidiMessage::ProgramChange { channel: 5, program: 0 }
        );
        assert_eq!(
            midi_message_of(MidiKind::ControlChange, None),
            MidiMessage::ControlChange { channel: 0, controller: 0, value: 127 }
        );
        let msc = midi_message_of(MidiKind::Msc, Some(&note));
        assert_eq!(kind_of(&msc), MidiKind::Msc);
        assert_eq!(channel_of(&msc), None);
        // From an MSC message the channel starts at 0.
        assert_eq!(
            midi_message_of(MidiKind::NoteOff, Some(&msc)),
            MidiMessage::NoteOff { channel: 0, note: 60 }
        );
        assert_eq!(midi_kinds().len(), 5);
    }
}
