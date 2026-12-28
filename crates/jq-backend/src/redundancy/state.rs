//! What a frontend is shown of the two computers. No key is in it, and no text: the frontend words it.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::SystemTime;

use jq_core::{Commanded, CueName, OutgoingMessage, RedundancyRole, RedundancySettings, TakeoverMode};
use jq_i18n::Detail;
use jq_link::{Found, Lost, PairingError, Refusal};
use jq_show::CueId;
use serde::{Deserialize, Serialize};

use super::alarm::{Failure, Sound, Tone};
use super::media::{MediaProblem, NoFolder, Trial};
use crate::session::InputState;

/// Which part this computer has at the moment.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Phase {
    /// There is no other one.
    #[default]
    Alone,
    /// It is operated, and the other one follows it.
    Leading,
    /// The primary that the backup has taken over from: it plays on, but is not operated.
    StoodDown,
    /// The backup, not yet with all it needs to follow.
    Preparing,
    /// The backup does what the primary does.
    Following,
    /// The backup plays on by itself, having lost the primary.
    OnItsOwn,
}

impl Phase {
    /// Whether this computer is operated: its controls work, and it sends MIDI and OSC.
    pub fn leads(self) -> bool {
        matches!(self, Self::Alone | Self::Leading)
    }

    /// Whether it does as the other one does, or did until it was lost.
    pub fn is_backup(self) -> bool {
        matches!(self, Self::Preparing | Self::Following | Self::OnItsOwn)
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub enum LinkState {
    /// Nothing is to be connected: it works alone, or has no address.
    #[default]
    Off,
    /// The primary waits for the backup.
    Listening,
    /// The primary cannot; it is tried again.
    NotListening(Detail),
    Connecting,
    Unreachable(Detail),
    Refused(Refusal),
    Connected,
    /// It was, and is tried again.
    Lost(Lost),
}

/// What the backup still lacks to be able to take over at any moment.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum NotReady {
    NoAddress,
    NotPaired,
    NotConnected,
    /// No show is open on the primary.
    NoShow,
    /// The primary has yet to decide about changes lost in a crash.
    Undecided,
    /// The versions of the show differ, and the primary has to choose one.
    Question,
    /// The show is on its way.
    Show,
    /// The primary was started anew, and this computer plays on what that knows nothing of.
    PlaysOn,
    /// So many media files are not there.
    MediaMissing(usize),
    /// Media files are still being looked at.
    MediaUnread,
    /// The user has yet to say where the show's files are on this computer, or that folder is not there.
    Folder,
    /// So many media files are not the same as on the primary.
    MediaWrong(usize),
    /// So many are still to come from there.
    MediaCopying {
        files: usize,
        bytes: u64,
    },
    /// So many cannot be brought to their place; it is tried again.
    MediaFailed(usize),
    /// The cue that the next GO starts is still being loaded.
    NotLoaded,
    /// It cannot be: a file of it is missing on the primary as well.
    NextMissing,
    /// It has no audio output.
    NoAudio,
}

/// One of the two versions of the show.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VersionInfo {
    /// Of its last change, in ms since 1970.
    pub at: u64,
    /// How many changes the other one has not.
    pub changes: usize,
}

/// What the user has to decide ([`super::Call::Answer`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Question {
    /// The backup has a version of the show that this one is not newer than. `diverged`: both have changes of their own.
    Version { mine: VersionInfo, theirs: VersionInfo, diverged: bool },
    /// The primary has been started anew while cues still run here: follow it at once, which stops them? Otherwise as soon
    /// as none runs.
    PrimaryRestarted,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    /// This computer's version; the other is kept as a copy there.
    Mine,
    /// The other one's; this one is kept as a copy.
    Theirs,
    Follow,
}

/// Where the show's media files are on this computer, asked before anything is copied: answered by
/// [`super::Call::AcceptFolder`] or [`super::Call::CopyAll`].
#[derive(Clone, Debug, PartialEq)]
pub struct FolderQuestion {
    pub show: String,
    /// How many files it needs, and how large they are together.
    pub files: usize,
    pub bytes: u64,
    /// The folder that was in use and is not there. It is used again once it is back.
    pub gone: Option<PathBuf>,
    /// What came of the folder suggested, or tried last ([`super::Call::TryFolder`]).
    pub trial: Option<Trial>,
    /// Why no new folder could be made.
    pub error: Option<NoFolder>,
}

/// The media files of the primary's show on this backup.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MediaCopy {
    pub question: Option<FolderQuestion>,
    /// Where they are, once the user has said so.
    pub folder: Option<PathBuf>,
    /// What is still to come from the primary.
    pub left: usize,
    pub bytes: u64,
    /// So many are there, but not yet compared by what they hold.
    pub unread: usize,
    /// A file that cannot be brought to its place, and why; it is tried again.
    pub problem: Option<(String, MediaProblem)>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PeerState {
    pub name: String,
    /// While connected.
    pub address: Option<String>,
    /// One way, in ms.
    pub latency_ms: Option<u32>,
    /// It has taken over, or leads as the primary.
    pub leads: bool,
    /// What the backup lacks, as it tells the primary; `None`: it has not yet.
    pub lacks: Option<Vec<NotReady>>,
    /// While it is connected.
    pub health: Option<Health>,
}

/// Something a MIDI or OSC cue would have sent after the other computer was last heard of.
#[derive(Clone, Debug, PartialEq)]
pub struct Unsent {
    pub id: u64,
    pub cue: CueId,
    pub name: CueName,
    pub message: OutgoingMessage,
    pub at: SystemTime,
    /// Why it cannot be sent from here.
    pub problem: Option<Detail>,
}

/// The last GO of the primary that this backup has done as well.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LastGo {
    pub cue: CueId,
    pub at: SystemTime,
}

/// The last thing done on the primary that this backup has heard of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LastCommand {
    pub what: Commanded,
    pub at: SystemTime,
}

/// Something is wrong with the primary.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Trouble {
    pub failure: Failure,
    pub since: SystemTime,
    /// The user is to say whether this computer takes over: [`super::Call::TakeOver`] or [`super::Call::KeepWaiting`]. Else it
    /// is only shown.
    pub asks: bool,
}

/// Why this computer took over.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TakenBy {
    /// Its user clicked on it, or typed the command.
    User,
    /// A key, MIDI or OSC.
    Control,
    /// Nobody: the primary failed, and it is set to do so.
    Itself(Failure),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Taken {
    pub by: TakenBy,
    pub at: SystemTime,
}

/// How well this backup follows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Together {
    /// How far the cue that is furthest from where the primary has it is off; `None`: none plays on both.
    pub apart_ms: Option<u32>,
    /// Cues that run there and cannot here, as their files are missing or cannot be read, or as they were deleted from the
    /// show while they ran.
    pub lacks: Vec<CueId>,
    /// How many differences had to be set right since it began to follow.
    pub repairs: u32,
}

/// How the other computer is doing by its last heartbeat.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Health {
    pub sound: Sound,
    /// Its program stands still.
    pub hangs: bool,
    /// It stands still as well, but waits for an audio driver or a show being opened.
    pub waits: bool,
}

/// Why this computer sends no pilot tone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Silence {
    /// No channel is set for it.
    NoChannelSet,
    /// Without a show there is no audio output.
    NoShow,
    /// The audio output is not there.
    NoDevice,
    /// The output is open with only so many. If the device has more, they are opened when settings are applied while no cue
    /// runs.
    NoChannel { channels: usize },
    /// The other computer has taken over.
    StoodDown,
    /// This backup does not yet do what the primary does.
    Preparing,
    /// Just started, this primary looks for the backup first, for some seconds.
    Meeting,
    /// Just started, and the backup plays on what ran before ([`Question::PrimaryRestarted`] there).
    BackupPlaysOn,
    /// The program stood still and has just come back.
    Hung,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sends {
    On,
    Off(Silence),
}

/// What is heard where the other computer's pilot tone is expected.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Hears {
    /// No tone so far.
    #[default]
    Nothing,
    Other,
    /// The other one's, and this computer's own.
    Both,
    /// Only this computer's own: it is wired or routed to itself. Nothing is known of the other one.
    Itself,
    /// The other one's is gone.
    Gone,
    /// It is gone, but the other computer says that it sends none.
    Stopped,
    /// It is missing, but the input itself is in question: digital silence on all channels, or dropouts.
    Unsure,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Listens {
    /// How the input does.
    pub input: InputState,
    pub hears: Hears,
    /// Of the tone heard, in dBFS.
    pub level_db: Option<i32>,
}

/// What is routed onto the pilot tone's channel, and not heard there for as long as that is set.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Crossed {
    /// A bus, by its name.
    Bus(String),
    Preview,
}

/// The pilot tones, while they are on and there is another computer for them.
#[derive(Clone, Debug, PartialEq)]
pub struct Pilot {
    /// This computer's own.
    pub sends: Sends,
    /// The other one's; `None`: no input is set, or no show is open, without which no device is.
    pub listens: Option<Listens>,
    pub crossed: Vec<Crossed>,
}

/// How many of something cues get at once; `None`: any number.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limit {
    /// This computer has room for so many, ...
    pub own: Option<usize>,
    /// ... the other one for so many.
    pub other: Option<usize>,
}

impl Limit {
    /// What counts on both.
    pub fn agreed(self) -> Option<usize> {
        self.own.into_iter().chain(self.other).min()
    }

    /// It is the other one that has room for fewer.
    pub fn is_by_other(self) -> bool {
        self.agreed() != self.own
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    pub reverbs: Limit,
    pub stretchers: Limit,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct RedundancyState {
    pub role: RedundancyRole,
    /// What is set on this computer, also while no show is open.
    pub settings: RedundancySettings,
    pub phase: Phase,
    pub takeover: TakeoverMode,
    /// How others see this computer.
    pub name: String,
    pub link: LinkState,
    pub paired: bool,
    /// The one it is paired with.
    pub peer: Option<PeerState>,
    /// What this backup lacks; empty: it is ready to take over.
    pub lacks: Vec<NotReady>,
    pub question: Option<Question>,
    /// On the backup: the primary has failed, or seems to have.
    pub trouble: Option<Trouble>,
    /// Whether the other one's pilot tone is heard.
    pub tone: Tone,
    /// Both tones in detail; `None`: they are off.
    pub pilot: Option<Pilot>,
    /// The two have changed places and each has kept its tone ([`super::tones_of`]).
    pub tones_swapped: bool,
    /// Of this computer's last takeover, as long as it leads by it.
    pub taken: Option<Taken>,
    /// On the backup, while it follows.
    pub together: Option<Together>,
    /// What both agreed on, while a show is open and the other one has said what it has room for.
    pub limits: Option<Limits>,
    /// On the backup, while it has a show of the primary's.
    pub media: Option<MediaCopy>,
    /// What was held back here and may not have been sent by the other computer: on a backup that hears nothing of the
    /// primary what it is so far, after a takeover what can be sent ([`super::Call::SendUnsent`]).
    pub unsent: Arc<Vec<Unsent>>,
    /// While this computer does not lead: the cues whose messages were held back here since the last GO or other start by
    /// hand, each once.
    pub held: Vec<CueId>,
    pub last_go: Option<LastGo>,
    pub last_command: Option<LastCommand>,
    /// The primary's show has changes that are not in its file.
    pub unsaved_there: bool,
    /// The number of the last takeover, of either.
    pub term: u64,
    /// How often a control was refused as this computer does not lead.
    pub refused: u32,
    /// Where the primary is found.
    pub addresses: Vec<String>,
    pub port: u16,
    /// The code to be typed on the backup.
    pub pairing_code: Option<String>,
    pub pairing_error: Option<PairingError>,
    /// On the primary: the other computer, by this name, is one as well, so the two never meet.
    pub also_primary: Option<String>,
    /// The computers that answer while they are searched for.
    pub found: Vec<Found>,
}
