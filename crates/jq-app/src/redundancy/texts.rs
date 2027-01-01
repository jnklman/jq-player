//! What is said of the two computers with the same show: every kind the backend tells of, worded for the indicator,
//! the dialogs and the settings.

use std::time::SystemTime;

use jq_backend::redundancy::{
    Crossed, Failure, Hears, Limit, Limits, LinkState, Lost, MediaCopy, MediaProblem, NoFolder, NotReady,
    PairingError, PeerState, Pilot, RedundancyState, Refusal, Sends, Silence, Trial,
};
use jq_backend::session::InputState;
use jq_core::{Commanded, InputStatus, OutgoingMessage, RedundancyRole};
use jq_show::CueId;

use crate::cue::cue_label;
use crate::errors::detail_text;
use crate::format::{file_size, joined, midi_message, time_of_day};
use crate::i18n::t;
use crate::model::ShowModel;

/// How something said is meant.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Good,
    Plain,
    Warning,
}

pub type Said = (Tone, String);

/// The other computer by its name, else by its role.
pub fn other(state: &RedundancyState) -> String {
    match (&state.peer, state.role) {
        (Some(peer), _) => peer.name.clone(),
        (None, RedundancyRole::Backup) => role_name(RedundancyRole::Primary),
        (None, RedundancyRole::Primary | RedundancyRole::Standalone) => role_name(RedundancyRole::Backup),
    }
}

/// The time of day at a moment, "20:41:07".
pub fn clock(at: SystemTime) -> String {
    let zoned = jiff::Timestamp::try_from(at).map(|at| at.to_zoned_datetime(jiff::tz::TimeZone::system()));
    zoned.map_or_else(|_| String::new(), |at| time_of_day(at.time()))
}

pub fn role_name(role: RedundancyRole) -> String {
    match role {
        RedundancyRole::Standalone => t!("redundancy.role.standalone"),
        RedundancyRole::Primary => t!("redundancy.role.primary"),
        RedundancyRole::Backup => t!("redundancy.role.backup"),
    }
}

pub fn not_ready(lack: NotReady) -> String {
    match lack {
        NotReady::NoAddress => t!("redundancy.lacks.address"),
        NotReady::NotPaired => t!("redundancy.lacks.pairing"),
        NotReady::NotConnected => t!("redundancy.lacks.connection"),
        NotReady::NoShow => t!("redundancy.lacks.show_there"),
        NotReady::Undecided => t!("redundancy.lacks.recovery"),
        NotReady::Question => t!("redundancy.lacks.version"),
        NotReady::Show => t!("redundancy.lacks.show"),
        NotReady::PlaysOn => t!("redundancy.lacks.plays_on"),
        NotReady::MediaMissing(count) => t!("redundancy.lacks.missing", count = count),
        NotReady::MediaUnread => t!("redundancy.lacks.unread"),
        NotReady::Folder => t!("redundancy.lacks.folder"),
        NotReady::MediaWrong(count) => t!("redundancy.lacks.different", count = count),
        NotReady::MediaCopying { files, bytes } => {
            t!("redundancy.lacks.copying", count = files, size = file_size(bytes))
        }
        NotReady::MediaFailed(count) => t!("redundancy.lacks.failed", count = count),
        NotReady::NotLoaded => t!("redundancy.lacks.loading"),
        NotReady::NextMissing => t!("redundancy.lacks.next_missing"),
        NotReady::NoAudio => t!("redundancy.lacks.audio"),
    }
}

/// What the backup lacks, as said where there is little room: files that are being copied are also missing or
/// different, which says nothing more.
pub fn lacks_in_short(lacks: &[NotReady]) -> Vec<String> {
    let copying = lacks.iter().any(|lack| matches!(lack, NotReady::MediaCopying { .. }));
    let says_more =
        |lack: &&NotReady| !(copying && matches!(lack, NotReady::MediaMissing(_) | NotReady::MediaWrong(_)));
    lacks.iter().filter(says_more).map(|lack| not_ready(*lack)).collect()
}

pub fn lost_text(lost: Lost) -> String {
    match lost {
        Lost::Left => t!("redundancy.lost.left"),
        Lost::Closed => t!("redundancy.lost.closed"),
        Lost::Silent => t!("redundancy.lost.silent"),
        Lost::TooSlow => t!("redundancy.lost.too_slow"),
        Lost::Broken => t!("redundancy.lost.broken"),
        Lost::Overrun => t!("redundancy.lost.overrun"),
        Lost::Replaced => t!("redundancy.lost.replaced"),
    }
}

/// The other computer has another version of the program, with which this one does not work together.
pub fn other_version(version: &str) -> String {
    t!("redundancy.refused.version", version = version)
}

pub fn refusal_text(refusal: &Refusal) -> String {
    match refusal {
        Refusal::Version { theirs } => other_version(theirs),
        Refusal::NotPaired => t!("redundancy.refused.not_paired"),
        Refusal::WrongKey => t!("redundancy.refused.wrong_key"),
        Refusal::Busy => t!("redundancy.refused.busy"),
        Refusal::SameMachine => t!("redundancy.refused.same_machine"),
    }
}

pub fn pairing_error_text(error: &PairingError) -> String {
    match error {
        PairingError::WrongCode { left: 0 } => t!("redundancy.pairing.void"),
        PairingError::WrongCode { left } => t!("redundancy.pairing.wrong_code", count = *left),
        PairingError::NotOpen => t!("redundancy.pairing.not_open"),
        PairingError::Refused { why } => refusal_text(why),
        PairingError::Unreachable { error } => {
            t!("redundancy.link.unreachable", error = detail_text(error))
        }
        PairingError::Cut => t!("redundancy.pairing.cut"),
    }
}

/// The two never meet as both are the primary.
fn twin_text(state: &RedundancyState) -> Option<Said> {
    let name = state.also_primary.as_ref()?;
    Some((Tone::Warning, t!("redundancy.link.also_primary", name = name)))
}

/// How the connection stands.
pub fn link_text(state: &RedundancyState) -> Said {
    if let Some(twin) = twin_text(state) {
        return twin;
    }
    match &state.link {
        LinkState::Off => (Tone::Plain, t!("redundancy.link.off")),
        LinkState::Listening => (Tone::Plain, t!("redundancy.link.listening")),
        LinkState::NotListening(error) => {
            (Tone::Warning, t!("redundancy.link.no_port", port = state.port, error = detail_text(error)))
        }
        LinkState::Connecting => (Tone::Plain, t!("redundancy.link.connecting")),
        LinkState::Unreachable(error) => {
            (Tone::Warning, t!("redundancy.link.unreachable", error = detail_text(error)))
        }
        LinkState::Refused(refusal) => (Tone::Warning, refusal_text(refusal)),
        LinkState::Connected => {
            let latency = state.peer.as_ref().and_then(|peer| peer.latency_ms).map(latency_text);
            let connected = t!("redundancy.link.connected", name = other(state));
            (Tone::Good, joined(std::iter::once(connected).chain(latency)))
        }
        LinkState::Lost(lost) => (Tone::Warning, lost_text(*lost)),
    }
}

/// The other computer, its address and the latency, "FOH-2 · 192.168.10.3 · Latency < 1 ms", while the two are connected.
pub fn connection_text(state: &RedundancyState) -> Option<String> {
    let peer = state.peer.as_ref().filter(|_| state.link == LinkState::Connected)?;
    let latency = peer.latency_ms.map(|ms| t!("redundancy.status.latency", time = latency_text(ms)));
    Some(joined([peer.name.clone()].into_iter().chain(peer.address.clone()).chain(latency)))
}

fn latency_text(ms: u32) -> String {
    if ms == 0 { "< 1 ms".to_owned() } else { format!("{ms} ms") }
}

/// The title and the text of the question about a failure of the primary.
pub fn failure_question(failure: Failure, name: &str, since: SystemTime) -> (String, String) {
    let since = clock(since);
    match failure {
        Failure::Crashed => {
            (t!("redundancy.failure.line"), t!("redundancy.failure.crashed", name = name, time = since))
        }
        Failure::Silent => {
            (t!("redundancy.failure.line"), t!("redundancy.failure.silent", name = name, time = since))
        }
        Failure::Dead => {
            (t!("redundancy.failure.dead"), t!("redundancy.failure.dead_text", name = name, time = since))
        }
        Failure::Hangs => {
            (t!("redundancy.failure.hangs"), t!("redundancy.failure.hangs_text", name = name, time = since))
        }
        Failure::SoundLost => {
            (t!("redundancy.failure.sound"), t!("redundancy.failure.sound_lost", name = name, time = since))
        }
        Failure::SoundStands => {
            (t!("redundancy.failure.sound"), t!("redundancy.failure.sound_stands", name = name, time = since))
        }
        Failure::ToneGone => {
            (t!("redundancy.failure.tone"), t!("redundancy.failure.tone_text", name = name, time = since))
        }
    }
}

pub fn problem_text(problem: &MediaProblem) -> String {
    match problem {
        MediaProblem::Unwritable(error) => t!("redundancy.media.unwritable", error = detail_text(error)),
        MediaProblem::NoSpace { needed, free } => no_space(*needed, *free),
        MediaProblem::Unreadable(error) => t!("redundancy.media.unreadable", error = detail_text(error)),
        MediaProblem::Corrupt => t!("redundancy.media.corrupt"),
        MediaProblem::SameName => t!("redundancy.media.same_name"),
        MediaProblem::LinkedOut => t!("redundancy.media.linked_out"),
    }
}

pub fn no_folder_text(error: &NoFolder) -> String {
    match error {
        NoFolder::Unwritable(error) => detail_text(error),
        NoFolder::NoSpace { needed, free } => no_space(*needed, *free),
    }
}

pub fn no_space(needed: u64, free: u64) -> String {
    t!("error.no_space", needed = file_size(needed), free = file_size(free))
}

/// What of the show's files is in a folder that is tried, and what would be copied.
pub fn trial_text(trial: &Trial) -> Vec<Said> {
    if let Some(error) = &trial.error {
        return vec![(Tone::Warning, detail_text(error))];
    }
    if trial.media.is_none() {
        return Vec::new();
    }
    let mut said = Vec::new();
    if trial.here > 0 {
        said.push((Tone::Good, t!("redundancy.trial.here", count = trial.here)));
    }
    if trial.missing + trial.different > 0 {
        let mut lacks = Vec::new();
        if trial.missing > 0 {
            lacks.push(t!("redundancy.trial.missing", count = trial.missing));
        }
        if trial.different > 0 {
            lacks.push(t!("redundancy.trial.different", count = trial.different));
        }
        let size = file_size(trial.bytes);
        said.push((Tone::Warning, t!("redundancy.trial.to_copy", files = lacks.join(", "), size = size)));
    }
    if let Some(free) = trial.free.filter(|_| trial.is_short()) {
        said.push((Tone::Warning, no_space(trial.needed, free)));
    }
    said
}

/// How far the show's files are on the backup; `None`: they are all there.
pub fn media_text(media: &MediaCopy) -> Option<Said> {
    if let Some((file, problem)) = &media.problem {
        return Some((Tone::Warning, format!("{file}: {}", problem_text(problem))));
    }
    if media.left > 0 {
        let copying = NotReady::MediaCopying { files: media.left, bytes: media.bytes };
        return Some((Tone::Warning, not_ready(copying)));
    }
    (media.unread > 0).then(|| (Tone::Plain, not_ready(NotReady::MediaUnread)))
}

/// What cues get less of than this computer has room for, as the other one has less, or the other way round. `short`: only
/// the first, for the computer whose cues may sound otherwise than they were made there.
pub fn limits_text(limits: &Limits, name: &str, short: bool) -> Vec<String> {
    let count = |count: Option<usize>| count.map_or_else(|| "\u{221e}".to_owned(), |count| count.to_string());
    let line = |limit: &Limit, is_reverbs: bool| {
        let to = limit.agreed()?;
        let (own, theirs) = (count(limit.own), count(limit.other));
        let is_by_other = limit.is_by_other();
        if !is_by_other && (short || limit.other == Some(to)) {
            return None;
        }
        Some(match (is_by_other, short, is_reverbs) {
            (true, true, true) => t!("redundancy.limits.reverbs", to = to, own = own),
            (true, true, false) => t!("redundancy.limits.stretchers", to = to, own = own),
            (true, false, true) => t!("redundancy.limits.reverbs_by", to = to, name = name, own = own),
            (true, false, false) => t!("redundancy.limits.stretchers_by", to = to, name = name, own = own),
            (false, _, true) => t!("redundancy.limits.reverbs_there", to = to, name = name, theirs = theirs),
            (false, _, false) => {
                t!("redundancy.limits.stretchers_there", to = to, name = name, theirs = theirs)
            }
        })
    };
    [line(&limits.reverbs, true), line(&limits.stretchers, false)].into_iter().flatten().collect()
}

pub fn silence_text(silence: Silence) -> String {
    match silence {
        Silence::NoChannelSet => t!("redundancy.silence.no_channel_set"),
        Silence::NoShow => t!("redundancy.silence.no_show"),
        Silence::NoDevice => t!("redundancy.silence.no_device"),
        Silence::NoChannel { channels } => t!("redundancy.silence.no_channel", count = channels),
        Silence::NotInControl => t!("redundancy.silence.not_in_control"),
        Silence::Meeting => t!("redundancy.silence.meeting"),
        Silence::BackupPlaysOn => t!("redundancy.silence.backup_plays_on"),
        Silence::Hung => t!("redundancy.silence.hung"),
    }
}

/// How this computer's own tone does.
pub fn sends_text(sends: Sends) -> Said {
    match sends {
        Sends::On => (Tone::Good, t!("redundancy.tone.on")),
        Sends::Off(silence) => {
            let tone = if is_wrong(silence) { Tone::Warning } else { Tone::Plain };
            (tone, t!("redundancy.tone.off", reason = silence_text(silence)))
        }
    }
}

/// Whether somebody has to do something about it; else it has a reason that passes.
fn is_wrong(silence: Silence) -> bool {
    match silence {
        Silence::NoDevice | Silence::NoChannel { .. } | Silence::Hung => true,
        Silence::NoChannelSet
        | Silence::NoShow
        | Silence::NotInControl
        | Silence::Meeting
        | Silence::BackupPlaysOn => false,
    }
}

/// What is heard where the other computer's tone is expected.
pub fn hears_text(hears: Hears, name: &str) -> Said {
    match hears {
        Hears::Nothing => (Tone::Plain, t!("redundancy.hears.nothing")),
        Hears::Other => (Tone::Good, t!("redundancy.hears.other", name = name)),
        Hears::Gone => (Tone::Warning, t!("redundancy.hears.gone", name = name)),
        Hears::Stopped => (Tone::Plain, t!("redundancy.hears.stopped", name = name)),
        Hears::Unsure => (Tone::Warning, t!("redundancy.hears.unsure")),
    }
}

/// What is wrong with the input itself on which the tone is expected.
pub fn input_problem(input: &InputState) -> Option<String> {
    match &input.status {
        InputStatus::NotFound(reason) => Some(t!("inputs.not_found", reason = detail_text(reason))),
        InputStatus::Failed(reason) => Some(t!("inputs.failed", reason = detail_text(reason))),
        InputStatus::Opening | InputStatus::Running | InputStatus::Silent | InputStatus::Muted => None,
    }
}

pub fn crossed_text(crossed: &Crossed) -> String {
    match crossed {
        Crossed::Bus(name) => t!("redundancy.crossed.bus", name = name),
        Crossed::Preview => t!("redundancy.crossed.preview"),
        Crossed::Timecode => t!("redundancy.crossed.timecode"),
    }
}

/// What is wrong with the pilot tone, for the indicator.
pub fn tone_warnings(pilot: &Pilot, name: &str) -> Vec<String> {
    let sends = match pilot.sends {
        Sends::Off(silence) if is_wrong(silence) => {
            Some(t!("redundancy.tone.own_silent", reason = silence_text(silence)))
        }
        _ => None,
    };
    let hears = pilot.listens.as_ref().and_then(|listens| match hears_text(listens.hears, name) {
        (Tone::Warning, text) => Some(text),
        _ => None,
    });
    sends.into_iter().chain(hears).collect()
}

fn label(show: Option<&ShowModel>, cue: CueId) -> String {
    show.and_then(|show| show.cue(cue)).map_or_else(|| "?".to_owned(), cue_label)
}

/// Cues by their numbers, at most four.
pub fn cue_labels(show: Option<&ShowModel>, cues: &[CueId]) -> String {
    let shown: Vec<_> = cues.iter().take(4).map(|cue| label(show, *cue)).collect();
    let more = if cues.len() > shown.len() { ", \u{2026}" } else { "" };
    format!("{}{more}", shown.join(", "))
}

pub fn commanded_text(what: Commanded, show: Option<&ShowModel>) -> String {
    let of = |cue| label(show, cue);
    match what {
        Commanded::Go(cue) => t!("redundancy.did.go", cue = of(cue)),
        Commanded::Start(cue) => t!("redundancy.did.start", cue = of(cue)),
        Commanded::Stop(cue) => t!("redundancy.did.stop", cue = of(cue)),
        Commanded::Fade(cue) => t!("redundancy.did.fade", cue = of(cue)),
        Commanded::Pause(cue) => t!("redundancy.did.pause", cue = of(cue)),
        Commanded::Resume(cue) => t!("redundancy.did.resume", cue = of(cue)),
        Commanded::Load(cue) => t!("redundancy.did.load", cue = of(cue)),
        Commanded::Oops(cue) => t!("redundancy.did.oops", cue = of(cue)),
        Commanded::PauseAll => t!("action.pause_all"),
        Commanded::ResumeAll => t!("action.resume_all"),
        Commanded::StopAll => t!("action.stop_all"),
        Commanded::FadeAll => t!("action.fade_all"),
        Commanded::Panic => t!("action.panic"),
        Commanded::ResetShow => t!("redundancy.did.reset"),
        Commanded::Playhead(Some(cue)) => t!("redundancy.did.playhead", cue = of(cue)),
        Commanded::Playhead(None) => t!("redundancy.did.playhead_end"),
        Commanded::Other => t!("redundancy.did.other"),
    }
}

/// What a cue would have sent: "OSC /pb/1/go", "MIDI PC 5 · Channel 1".
pub fn message_text(message: &OutgoingMessage) -> String {
    match message {
        OutgoingMessage::Osc(osc) => {
            let addresses: Vec<_> = osc.messages.iter().map(|message| message.address.as_str()).collect();
            format!("OSC {}", addresses.join(", "))
        }
        OutgoingMessage::Midi(midi) => {
            let messages: Vec<_> = midi.messages.iter().map(midi_message).collect();
            format!("MIDI {}", messages.join(", "))
        }
    }
}

/// How the backup stands, as the primary knows it.
pub fn backup_text(state: &RedundancyState, peer: &PeerState) -> Vec<Said> {
    let name = &peer.name;
    if state.link != LinkState::Connected {
        let (tone, text) = match &state.link {
            LinkState::NotListening(_) | LinkState::Refused(_) => link_text(state),
            _ if state.also_primary.is_some() => link_text(state),
            _ => (Tone::Warning, t!("redundancy.status.not_connected", name = name)),
        };
        return vec![(tone, text)];
    }
    match peer.lacks.as_deref() {
        None => vec![(Tone::Plain, t!("redundancy.link.connected", name = name))],
        Some([]) => vec![(Tone::Good, t!("redundancy.status.backup_ready", name = name))],
        Some(lacks) => {
            let lacks = lacks_in_short(lacks).join(", ");
            vec![(Tone::Warning, t!("redundancy.status.backup_lacks", name = name, lacks = lacks))]
        }
    }
}
