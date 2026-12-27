//! What a frontend is shown of the two computers. No key is in it, and no text: the frontend words it.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::SystemTime;

use jq_core::{CueName, OutgoingMessage, RedundancyRole, TakeoverMode};
use jq_i18n::Detail;
use jq_link::{Found, Lost, PairingError, Refusal};
use jq_show::CueId;
use serde::{Deserialize, Serialize};

use super::media::{MediaProblem, Trial};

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
    /// The primary has been started anew while cues still run here: follow it at once? Otherwise as soon as none runs.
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
    pub error: Option<Detail>,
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

#[derive(Clone, Debug, Default, PartialEq)]
pub struct RedundancyState {
    pub role: RedundancyRole,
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
    /// On the backup, while it has a show of the primary's.
    pub media: Option<MediaCopy>,
    pub unsent: Arc<Vec<Unsent>>,
    pub last_go: Option<LastGo>,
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
    /// The computers that answer while they are searched for.
    pub found: Vec<Found>,
}
