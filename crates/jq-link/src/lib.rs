//! The connection between two computers that run the same show. It knows neither show nor runner: it carries the
//! messages its owner defines (`M`), a small state sent with every heartbeat (`B`), and files.
//!
//! One side listens, the other connects and connects again when the link was lost. Both know each other by a key they
//! have agreed on once with a short code ([`Link::start_pairing`], [`Link::pair`]); without it nothing is answered but
//! the program's version. There is one peer at a time.
//!
//! A [`Link`] is made to be asked by a thread that must never wait: every call returns at once, whatever the network
//! does, and what happens is an [`Event`] of the next [`Link::poll`]. The work is done by threads of the link's own,
//! which go on (with heartbeats and files) while the owner is busy.

mod clock;
mod discovery;
mod error;
mod files;
mod handshake;
mod key;
mod link;
mod net;
mod record;
mod shared;
#[cfg(any(test, feature = "sim"))]
pub mod sim;
mod state;
#[cfg(test)]
mod tests;
mod wire;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use jq_i18n::Detail;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

pub use clock::{ClockEstimate, Stamp};
pub use discovery::{Found, Search};
pub use error::{FileError, Lost, PairingError, Refusal};
pub use handshake::tidy_name;
pub use key::Key;
pub use link::{Link, Opener, Tcp};

/// Where a listening side is found unless its owner chooses another port (TCP, and UDP for [`Search`]).
pub const DEFAULT_PORT: u16 = 47650;

/// How often a heartbeat is sent, and how long a silence ends the link.
pub const BEAT_EVERY: Duration = Duration::from_millis(100);
pub const SILENCE: Duration = Duration::from_secs(1);

/// A rate for [`Link::set_file_rate`] that slows nothing down.
pub const UNLIMITED: u64 = u64::MAX;

/// Longest name of a file as it is asked for, in bytes.
pub const MAX_FILE_NAME: usize = 4096;

/// What a link can carry.
pub trait Payload: Serialize + DeserializeOwned + Send + 'static {}
impl<T: Serialize + DeserializeOwned + Send + 'static> Payload for T {}

/// What a machine says of itself when a link begins.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hello {
    /// The machine's fixed id.
    pub machine: String,
    pub name: String,
    /// New with each start of the program.
    pub run: String,
    /// The number of its last takeover.
    pub term: u64,
}

/// Who is at the other end.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Peer {
    pub hello: Hello,
    /// Without the port.
    pub address: String,
}

/// Called by the link's threads when there is something to [`Link::poll`]. It must return at once.
pub type Wake = Arc<dyn Fn() + Send + Sync>;

/// What the next heartbeat tells of this side. Asked by the link's threads, also while the owner stands still; it must
/// return at once and not call the link.
pub type Tell<B> = Arc<dyn Fn() -> B + Send + Sync>;

/// What a link is opened with.
#[derive(Clone)]
pub struct Config<B> {
    /// The program's, which both sides must have the same of.
    pub version: String,
    pub hello: Hello,
    /// `None`: not paired yet.
    pub key: Option<Key>,
    pub beat: Tell<B>,
    pub wake: Option<Wake>,
}

/// What the heartbeats tell of the peer.
#[derive(Clone, Debug, PartialEq)]
pub struct PeerBeat<B> {
    /// As it was there at that moment ([`Config::beat`]).
    pub value: B,
    /// How long the peer's owner had not polled its link when this was sent: its standstill.
    pub idle: Duration,
    /// When it came.
    pub at: Instant,
}

/// A file asked for by [`Link::fetch`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FileId(pub(crate) u64);

/// A file the peer asks for ([`Event::FileWanted`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct WantedId(pub(crate) u64);

/// A file to get from the peer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fetch {
    /// What the peer's owner knows it by; not a path the peer would open.
    pub name: String,
    /// Where it is written; the owner moves it to its place once it is there. What a cut transfer has left at this path
    /// is gone on with if `sha256` is known or `resume` is set, else overwritten.
    pub to: PathBuf,
    /// If given, a file of another size is not taken.
    pub size: Option<u64>,
    /// If given, contents with another hash are not taken.
    pub sha256: Option<[u8; 32]>,
    /// What is at `to` was left of the same file: the owner knows, and checks the whole itself.
    pub resume: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Event<M> {
    Connected(Peer),
    /// From [`Link::send`] or [`Link::report`], in the order they were sent.
    Message(M),
    /// The link is over. The connecting side tries again by itself.
    Lost(Lost),
    /// One side does not take the other. On the listening side `from` is the address of who tried; the connecting side
    /// goes on trying and tells only of a change.
    Refused {
        from: Option<String>,
        why: Refusal,
    },
    /// The connecting side finds nobody there. It goes on trying and tells only of a change.
    Unreachable(Detail),
    /// To be stored; the link already uses the key.
    Paired {
        key: Key,
        peer: Peer,
    },
    PairingFailed(PairingError),
    /// The peer asks for a file, to be answered with [`Link::serve`]. `name` is whatever the peer has sent: look it up
    /// among the files that may be given away, never use it as a path.
    FileWanted {
        id: WantedId,
        name: String,
    },
    FileProgress {
        id: FileId,
        bytes: u64,
        size: u64,
    },
    /// All of it is at [`Fetch::to`], checked and on the disk.
    FileDone {
        id: FileId,
        size: u64,
        sha256: [u8; 32],
    },
    FileFailed {
        id: FileId,
        error: FileError,
    },
}
