//! What MIDI and OSC cues send, held back while another computer sends it: the cues take their course as usual, and what
//! they would have sent is listed.

use std::collections::VecDeque;
use std::time::Instant;

use jq_i18n::Detail;
use jq_show::{Cue, CueId, CueKind, MidiCue, OscCue};

use super::Runner;
use crate::notice::CueName;
use crate::{midi, osc};

/// How many are kept; the oldest go first.
pub(super) const MOST_HELD: usize = 200;

/// What a cue sends.
#[derive(Clone, Debug, PartialEq)]
pub enum OutgoingMessage {
    Osc(OscCue),
    Midi(MidiCue),
}

/// What a cue would have sent ([`Runner::hold_messages`]).
#[derive(Clone, Debug, PartialEq)]
pub struct HeldMessage {
    pub cue: CueId,
    pub name: CueName,
    pub message: OutgoingMessage,
    pub at: Instant,
    /// Why it could not have been sent from here anyway (no MIDI output, say).
    pub problem: Option<Detail>,
}

#[derive(Default)]
pub(super) struct HeldMessages {
    held: bool,
    list: VecDeque<HeldMessage>,
}

impl HeldMessages {
    pub(super) fn are_held(&self) -> bool {
        self.held
    }
}

impl Runner {
    /// Holds back what MIDI and OSC cues send from now on, or lets them send again. Those listed so far stay listed.
    /// Who sends follows nobody: as soon as it does, what was still to be brought in line with another runner is left as it
    /// is, but for cues that only wait for their files, and what was read faster or slower to stay with it glides to its
    /// own speed.
    pub fn hold_messages(&mut self, held: bool) {
        let were_held = std::mem::replace(&mut self.messages.held, held);
        if were_held && !held {
            self.follow_no_longer();
            self.let_voices_go();
        }
    }

    /// What was held back, the latest last.
    pub fn held_messages(&self) -> impl ExactSizeIterator<Item = &HeldMessage> {
        self.messages.list.iter()
    }

    /// The same, which are no longer listed then.
    pub fn take_held_messages(&mut self) -> Vec<HeldMessage> {
        std::mem::take(&mut self.messages.list).into()
    }

    /// Sends something that was held back, whether or not others still are.
    pub fn send_held(&mut self, held: &HeldMessage) -> Result<(), Detail> {
        match &held.message {
            OutgoingMessage::Osc(osc) => self.send_osc(osc),
            OutgoingMessage::Midi(midi) => self.send_midi(&held.name, midi),
        }
    }

    /// Lists what `cue` sends. No notice tells what is wrong with it: nothing was to be sent from here.
    pub(super) fn hold_message(&mut self, cue: &Cue, now: Instant) {
        let (message, problem) = match &cue.kind {
            CueKind::Osc(osc) => (OutgoingMessage::Osc(osc.clone()), self.osc_problem(osc)),
            CueKind::Midi(midi) => (OutgoingMessage::Midi(midi.clone()), self.midi_problem(midi)),
            _ => return,
        };
        if self.messages.list.len() >= MOST_HELD {
            self.messages.list.pop_front();
        }
        let (cue, name) = (cue.id, CueName::of(&self.show, cue));
        self.messages.list.push_back(HeldMessage { cue, name, message, at: now, problem });
    }

    fn osc_problem(&self, cue: &OscCue) -> Option<Detail> {
        let out = self.osc_out.as_ref().map(|_| ()).ok_or(Detail::RunnerOscUnavailable);
        let sent = |message| osc::encode(message).map(|_| ());
        self.osc_target(cue).and(out).and_then(|()| cue.messages.iter().try_for_each(sent)).err()
    }

    fn midi_problem(&self, cue: &MidiCue) -> Option<Detail> {
        let out = self.midi_out.as_ref().map(|_| ()).ok_or(Detail::RunnerNoMidiOutput);
        out.and_then(|()| cue.messages.iter().try_for_each(|message| midi::encode(message).map(|_| ()))).err()
    }
}
