//! OSC and MIDI, in and out: the ports, what comes in on them, and learning a control.

use std::sync::Arc;
use std::sync::mpsc::Sender;
use std::time::Instant;

use jq_core::error::{AppError, Error};
use jq_core::keys::ControlAction;
use jq_core::midi::MidiDecoder;
use jq_core::osc::{self, FlagTo, OscListener, Received, SenderRange, UdpOut};
use jq_core::{Control, EffectTo, Notice, PortKind, Runner, midi};
use jq_i18n::Detail;
use jq_show::{ButtonAction, ButtonContent, ButtonId, ButtonLink, CueId, PageId};

use super::board::BoardOp;
use super::edit::EditOp;
use super::view::OscPortView;
use super::{Session, is_new};
use crate::backend::{Reply, Request};
use crate::midi_out::MidiOutput;
use crate::midi_port::{MidiInput, PortNews};

/// What the next MIDI control is learned for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LearnTarget {
    Action {
        action: ControlAction,
    },
    Cue {
        cue: CueId,
    },
    /// A soundboard button without a cue of its own.
    Button {
        button: ButtonId,
    },
    /// Opens a page of the soundboard.
    Page {
        page: PageId,
    },
}

/// What is held down and may have started cues that sound only meanwhile ([`jq_show::Cue::release_trigger`]).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) enum Held {
    Midi(midi::MidiTrigger),
    /// A soundboard button, as its address names it ([`osc::Incoming::Press`]).
    Osc(String),
}

/// Notes and tells what became of a MIDI port: the name of the open one, or why there is none.
fn take_news(
    news: PortNews,
    port: PortKind,
    open: &mut Option<String>,
    error: &mut Option<Detail>,
    notices: &mut Vec<Notice>,
) {
    match news {
        PortNews::Open(name) => {
            if error.take().is_some() {
                notices.push(Notice::MidiBack { port, name: name.clone() });
            }
            *open = Some(name);
        }
        PortNews::Lost(name) => {
            *open = None;
            *error = Some(Detail::MidiPortGone { name: name.clone() });
            notices.push(Notice::MidiLost { port, name });
        }
        PortNews::Failed(e) => {
            *open = None;
            *error = Some(e.clone());
            notices.push(Notice::MidiFailed { port, error: e });
        }
    }
}

impl Session {
    /// In show mode no cue learns a MIDI control (the show cannot change): the
    /// next one pressed does what it is there for.
    pub(super) fn end_cue_learning(&mut self) {
        if self.settings.show_mode && matches!(self.learning, Some(LearnTarget::Cue { .. })) {
            self.learning = None;
        }
    }

    /// Listens for OSC on the configured ports; one that listens as set stays open.
    pub(super) fn listen_osc(&mut self, notices: &mut Vec<Notice>) {
        let (settings, tx) = (&self.settings, &self.midi_tx);
        // Checked as they were set and read; should one be no address after all, only this computer may send.
        let allowed = settings.osc_senders().unwrap_or_else(|_| Some(Vec::new()));
        let packets = (&mut self.osc_in, settings.osc_listen, osc::decode as Decode);
        let text = (&mut self.osc_text_in, settings.osc_text_listen, osc::decode_text as Decode);
        let mut changed: Vec<_> =
            [packets, text].into_iter().filter(|(open, port, _)| open.differs(*port, &allowed)).collect();
        // All old ones first: the ports may have been exchanged.
        for (open, ..) in &mut changed {
            open.listener = None;
        }
        for (open, port, decode) in changed {
            open.listen(port, allowed.clone(), decode, tx.clone(), notices);
        }
    }

    /// Opens the MIDI output for MIDI cues (closing the one before first, if it
    /// is another) and hands it to the runner. It opens in the background, and
    /// again when its device was gone; how it is comes in with [`Self::midi_tick`].
    pub(super) fn connect_midi_out(&mut self) {
        if self.midi_out.is_none() || self.midi_out_setting != self.settings.midi_out {
            (self.midi_out, self.midi_out_news) = (None, None);
            (self.midi_out_name, self.midi_out_error) = (None, None);
            // The runner's too, or the old port would stay open.
            self.runner.set_midi_out(None);
            self.midi_out_setting = self.settings.midi_out.clone();
            if let Some(port) = &self.settings.midi_out {
                let (out, news) = MidiOutput::connect(port, self.midi_out_failed.0.clone());
                (self.midi_out, self.midi_out_news) = (Some(out), Some(news));
            }
        }
        self.runner.set_midi_out(self.midi_out.clone().map(|out| Box::new(out) as _));
    }

    /// Takes what became of the MIDI ports, and reports it and MIDI cues that
    /// could not be sent. Returns true if the show view changed.
    pub fn midi_tick(&mut self, notices: &mut Vec<Notice>) -> bool {
        notices.extend(self.midi_out_failed.1.try_iter());
        let input: Vec<PortNews> = self.midi.iter().flat_map(|(_, news)| news.try_iter()).collect();
        let output: Vec<PortNews> = self.midi_out_news.iter().flat_map(|news| news.try_iter()).collect();
        let changed = !input.is_empty() || !output.is_empty();
        for news in input {
            if matches!(news, PortNews::Lost(_)) {
                self.let_go_of_midi();
            }
            take_news(news, PortKind::Input, &mut self.midi_name, &mut self.midi_error, notices);
        }
        for news in output {
            let (name, error) = (&mut self.midi_out_name, &mut self.midi_out_error);
            take_news(news, PortKind::Output, name, error, notices);
        }
        changed
    }

    /// The controls held on a MIDI device that is gone will never tell that they are let go.
    fn let_go_of_midi(&mut self) {
        let held: Vec<Held> =
            self.held.keys().filter(|held| matches!(held, Held::Midi(_))).cloned().collect();
        held.iter().for_each(|held| self.let_go(held));
        self.midi_decoder = MidiDecoder::default();
    }

    /// Answers `done` once the MIDI cues fired so far are sent; at once
    /// without an output.
    pub fn flush_midi(&self, done: Reply<()>) {
        if let Some(out) = &self.midi_out {
            out.flush(done);
        }
    }

    /// Runs the actions of incoming OSC messages. Returns true if the show changed (`/reset/edits`, `/cue/{no}/armed`,
    /// `/cue/{no}/flag`). A message about the selected cues goes into `for_ui`: only the UI knows them, and sends it back
    /// ([`Self::osc_message`]).
    pub fn handle_osc(
        &mut self,
        messages: Vec<osc::Message>,
        notices: &mut Vec<Notice>,
        for_ui: &mut Vec<osc::Message>,
    ) -> bool {
        let mut changed = false;
        for message in messages {
            changed |= self.osc_message(message, None, notices, for_ui);
        }
        changed
    }

    /// Runs the actions of one OSC message, as [`Self::handle_osc`]; `selected`: the selected cues, if they are known.
    pub fn osc_message(
        &mut self,
        message: osc::Message,
        selected: Option<&[CueId]>,
        notices: &mut Vec<Notice>,
        for_ui: &mut Vec<osc::Message>,
    ) -> bool {
        let (address, args) = &message;
        let running = || self.runner.running_roots();
        let named = osc::Named { playhead: self.runner.playhead_cue(), active: &running, selected };
        let incoming = osc::incoming(self.runner.show(), &named, address, args);
        if incoming.contains(&osc::Incoming::OnSelected) {
            for_ui.push(message);
            return false;
        }
        for one in &incoming {
            match one {
                osc::Incoming::Press(button, cue) => {
                    self.held.insert(Held::Osc(button.clone()), vec![*cue]);
                }
                osc::Incoming::LetGo(button) => self.let_go(&Held::Osc(button.clone())),
                _ => {}
            }
        }
        // Arming is refused in show mode, where the show is not edited.
        self.run_incoming(incoming, notices).unwrap_or(false)
    }

    /// Releases the cues that what `held` names started when it was pressed, whatever it is for by now.
    fn let_go(&mut self, held: &Held) {
        let now = Instant::now();
        for cue in self.held.remove(held).unwrap_or_default() {
            self.act(jq_core::Action::ReleaseCue(cue), now);
        }
    }

    /// Does an action to several cues at once. Toggling their pause makes them alike: paused if any of them plays, else
    /// all resumed.
    pub fn act_all(&mut self, actions: Vec<jq_core::Action>, now: Instant) {
        use jq_core::Action;
        let toggled = actions.iter().filter_map(|action| match action {
            Action::TogglePauseCue(cue) => Some(*cue),
            _ => None,
        });
        let toggled: Vec<CueId> = toggled.collect();
        let pauses = self.runner.toggling_pauses(&toggled);
        for action in actions {
            let action = match action {
                Action::TogglePauseCue(cue) if pauses => Action::PauseCue(cue),
                Action::TogglePauseCue(cue) => Action::ResumeCue(cue),
                other => other,
            };
            self.act(action, now);
        }
    }

    /// Does what OSC messages or a command ask for. Whether the show changed; an error if arming was refused.
    pub(super) fn run_incoming(
        &mut self,
        incoming: Vec<osc::Incoming>,
        notices: &mut Vec<Notice>,
    ) -> Result<bool, Error> {
        let mut changed = false;
        let mut armed = Vec::new();
        // Toggling makes several cues alike: armed, unless all are. A scene marker is never disarmed.
        let toggled = incoming.iter().filter_map(|one| match one {
            osc::Incoming::Arm(cue, None) => self.editor.show().cue(*cue),
            _ => None,
        });
        let arm = jq_show::all_armed(toggled) == Some(false);
        // Flags as well: off if all have one, otherwise all flagged.
        let mut flags = Vec::new();
        let unflag = incoming.iter().all(|one| match one {
            osc::Incoming::Flag(cue, FlagTo::Toggle) => {
                self.editor.show().cue(*cue).is_none_or(|cue| cue.flag.is_some())
            }
            _ => true,
        });
        // And effects: off if they are all on.
        let switched = incoming.iter().filter_map(|one| match one {
            osc::Incoming::Control(Control::CueEffect { cue, effect, to: EffectTo::On(None), .. }) => {
                Some((*cue, *effect))
            }
            _ => None,
        });
        let effects_on = !self.runner.effects_are_on(&switched.collect::<Vec<_>>());
        let mut actions = Vec::new();
        for incoming in incoming {
            let now = Instant::now();
            match incoming {
                // Together, after the loop: each message or command asks for actions or for something else.
                osc::Incoming::Action(action) => actions.push(action),
                osc::Incoming::Press(_, cue) => self.act(jq_core::Action::StartCue(cue), now),
                // Done by [`Self::osc_message`], which knows what was pressed.
                osc::Incoming::LetGo(_) => {}
                osc::Incoming::Control(Control::CueEffect { cue, effect, to: EffectTo::On(None), fade }) => {
                    let to = EffectTo::On(Some(effects_on));
                    self.control(Control::CueEffect { cue, effect, to, fade }, now);
                }
                osc::Incoming::Control(control) => self.control(control, now),
                // Asked of the UI before ([`Self::osc_message`]).
                osc::Incoming::OnSelected => {}
                // Where it can take over that is done before (`crate::redundancy::gate`).
                osc::Incoming::TakeOver => return Err(AppError::NothingToTakeOver.into()),
                osc::Incoming::Arm(cue, to) => {
                    let disarmed = !to.unwrap_or(arm);
                    armed.extend(self.editor.show().cue(cue).and_then(|cue| cue.with_disarmed(disarmed)));
                }
                osc::Incoming::Flag(id, to) => {
                    let Some(cue) = self.editor.show().cue(id) else { continue };
                    let flag = match to {
                        FlagTo::Off => None,
                        FlagTo::Toggle if unflag => None,
                        // Keeps the note it has.
                        FlagTo::On | FlagTo::Toggle => Some(cue.flag.clone().unwrap_or_default()),
                        FlagTo::Note(note) => Some(note),
                    };
                    if flag != cue.flag {
                        flags.push((id, flag));
                    }
                }
                osc::Incoming::ResetEdits => {
                    let before = self.editor.revision();
                    // A locked show keeps its edits; the rest of the reset happens all the same.
                    let _ = self.edit(EditOp::RevertToSaved, notices);
                    changed |= self.editor.revision() != before;
                    self.act(jq_core::Action::ResetShow, now);
                }
            }
        }
        self.act_all(actions, Instant::now());
        if !armed.is_empty() {
            self.edit(EditOp::UpdateCues { cues: armed }, notices)?;
            changed = true;
        }
        if !flags.is_empty() {
            self.edit(EditOp::SetFlags { flags }, notices)?;
            changed = true;
        }
        Ok(changed)
    }

    /// Opens the configured MIDI input, as [`Self::connect_midi_out`] does the output.
    pub(super) fn connect_midi(&mut self) {
        self.let_go_of_midi();
        (self.midi, self.midi_name, self.midi_error) = (None, None, None);
        let Some(port) = &self.settings.midi_in else { return };
        let tx = self.midi_tx.clone();
        self.midi = Some(MidiInput::connect(port, move |message| {
            let _ = tx.send(Request::Midi(message.to_vec()));
        }));
    }

    /// Runs what a MIDI message does (MSC, a global binding, cue triggers),
    /// or learns it. Returns true if the show view changed (something was
    /// learned). An action on the selected cue goes into `for_ui`: only the UI
    /// knows the selection.
    pub fn handle_midi(
        &mut self,
        message: &[u8],
        notices: &mut Vec<Notice>,
        for_ui: &mut Vec<ControlAction>,
    ) -> bool {
        let now = Instant::now();
        if let Some(device) = self.settings.msc_device
            && let Some(command) = midi::msc(message, device)
        {
            match midi::msc_actions(self.editor.show(), &command) {
                Ok(actions) => actions.into_iter().for_each(|a| self.act(a, now)),
                Err(error) => notices.push(Notice::MscFailed { error }),
            }
            return false;
        }
        let Some(event) = self.midi_decoder.event(message) else { return false };
        if event.pressed
            && let Some(target) = self.learning.take()
        {
            match target {
                LearnTarget::Action { action } => {
                    midi::learn(&mut self.settings.midi, action, event.trigger);
                    self.save_settings();
                    self.runner.set_settings(self.settings.clone());
                }
                LearnTarget::Cue { cue } => {
                    let Some(mut learned) = self.editor.show().cue(cue).cloned() else { return true };
                    learned.midi_trigger = Some(event.trigger);
                    self.learn(EditOp::UpdateCue { cue: Box::new(learned) }, notices);
                }
                LearnTarget::Button { button } => {
                    let midi_trigger = Some(event.trigger);
                    let op = match self.editor.show().button(button).map(|button| button.content.clone()) {
                        Some(ButtonContent::Link(link)) => {
                            BoardOp::SetLink { button, link: ButtonLink { midi_trigger, ..link } }
                        }
                        Some(ButtonContent::Action(action)) => {
                            BoardOp::SetAction { button, action: ButtonAction { midi_trigger, ..action } }
                        }
                        Some(ButtonContent::Cue(_)) | None => return true,
                    };
                    self.learn(EditOp::Board(op), notices);
                }
                LearnTarget::Page { page } => {
                    let Some(mut page) = self.editor.show().page(page).cloned() else { return true };
                    page.midi_trigger = Some(event.trigger);
                    self.learn(EditOp::Board(BoardOp::SetPage { page }), notices);
                }
            }
            return true;
        }
        for_ui.extend(midi::on_selected_cue(&self.settings.midi, event));
        let held = Held::Midi(event.trigger);
        if !event.pressed {
            self.let_go(&held);
            return false;
        }
        let actions = midi::actions(self.editor.show(), &self.settings.midi, event);
        let started = actions.iter().filter_map(|action| match action {
            jq_core::Action::StartCue(cue) => Some(*cue),
            _ => None,
        });
        self.held.insert(held, started.collect());
        for action in actions {
            self.act(action, now);
        }
        false
    }

    fn learn(&mut self, op: EditOp, notices: &mut Vec<Notice>) {
        if let Err(error) = self.edit(op, notices) {
            notices.push(Notice::LearnFailed { error });
        }
    }

    /// Waits for the next MIDI control to bind it to a global action or a
    /// cue; `None` cancels.
    pub fn midi_learn(&mut self, target: Option<LearnTarget>) -> Result<(), Error> {
        // (One that is still being opened will do.)
        if target.is_some() && (self.midi.is_none() || self.midi_error.is_some()) {
            return Err(AppError::NoMidiInput.into());
        }
        match target {
            Some(LearnTarget::Action { action }) if action.keys_only() => {
                return Err(AppError::KeyboardOnly { action }.into());
            }
            Some(LearnTarget::Cue { cue }) => {
                if self.settings.show_mode {
                    return Err(AppError::ShowModeLocked.into());
                }
                if !self.editor.show().takes_keys(cue) {
                    return Err(AppError::MidiMainOnly.into());
                }
            }
            Some(LearnTarget::Button { .. } | LearnTarget::Page { .. }) if self.settings.show_mode => {
                return Err(AppError::ShowModeLocked.into());
            }
            _ => {}
        }
        self.learning = target;
        Ok(())
    }
}

/// Gives the runner a UDP socket for OSC cues.
pub(super) fn attach_osc_out(runner: &mut Runner, notices: &mut Vec<Notice>) {
    match UdpOut::new() {
        Ok(out) => runner.set_osc_out(Box::new(out)),
        Err(e) => notices.push(Notice::OscSendUnavailable { error: e.to_string().into() }),
    }
}

/// Packets of an OSC port that may wait for the show thread; more are dropped, as the system does with what nobody
/// fetches. Far more than a desk sends at once: only a flood that never ends, such as two computers whose cues set each
/// other off, gets here, and would take up memory and hold up the rest without end.
pub(super) const MAX_WAITING_PACKETS: usize = 10_000;

/// Reads the messages out of what an OSC port received.
type Decode = fn(&[u8]) -> Vec<osc::Message>;

/// A port incoming OSC is received on, if one is set.
#[derive(Default)]
pub(super) struct OscPort {
    listener: Option<OscListener>,
    /// Whom the listener takes OSC from (see [`OscListener::start`]).
    pub(super) allowed: Option<Vec<SenderRange>>,
    /// The port that could not be opened, and why.
    pub(super) error: Option<(u16, Detail)>,
}

impl OscPort {
    /// Whether it does not listen on `port` to `allowed` as set; one that failed is tried again.
    fn differs(&self, port: Option<u16>, allowed: &Option<Vec<SenderRange>>) -> bool {
        let listening = self.listener.as_ref().map(OscListener::port);
        self.error.is_some() || port != listening || (port.is_some() && *allowed != self.allowed)
    }

    /// Listens on `port`, the old one closed first; what comes in goes to the show thread.
    pub(super) fn listen(
        &mut self,
        port: Option<u16>,
        allowed: Option<Vec<SenderRange>>,
        decode: Decode,
        tx: Sender<Request>,
        notices: &mut Vec<Notice>,
    ) {
        self.listener = None;
        self.allowed.clone_from(&allowed);
        let previous = self.error.take();
        let Some(port) = port else { return };
        // One share per packet that waits, given back once it is dealt with.
        let waiting = Arc::new(());
        let mut told = false;
        let on_packet = move |received: Received<'_>| {
            let packet = match received {
                Received::Packet(packet) => packet,
                Received::Own => {
                    if !std::mem::replace(&mut told, true) {
                        let _ = tx.send(Request::OscFromSelf);
                    }
                    return;
                }
            };
            if Arc::strong_count(&waiting) > MAX_WAITING_PACKETS {
                return;
            }
            let messages = decode(packet);
            if !messages.is_empty() {
                let _ = tx.send(Request::Osc(messages, waiting.clone()));
            }
        };
        match OscListener::start(port, allowed, on_packet) {
            Ok(listener) => self.listener = Some(listener),
            Err(e) => {
                let error = (port, Detail::text(e.to_string()));
                if is_new(previous.as_ref(), &error) {
                    notices.push(Notice::OscListenFailed { port, error: error.1.clone() });
                }
                self.error = Some(error);
            }
        }
    }

    pub(super) fn view(&self) -> OscPortView {
        OscPortView { listening: self.listener.as_ref().map(OscListener::port), error: self.error.clone() }
    }
}
