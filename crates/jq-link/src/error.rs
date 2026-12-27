//! What can go wrong, by kind, for the owner to act on and the UI to word.

use jq_i18n::Detail;
use serde::{Deserialize, Serialize};

/// Why a link is over.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Lost {
    /// The peer has said goodbye: it was closed on purpose.
    Left,
    /// The connection has ended without that, as when the program crashes.
    Closed,
    /// Nothing was heard for [`crate::SILENCE`].
    Silent,
    /// The peer does not take what is sent to it fast enough.
    TooSlow,
    /// What came in makes no sense.
    Broken,
    /// This side's owner has not taken what came in.
    Overrun,
    /// The same machine has connected anew, or a new pairing has begun.
    Replaced,
}

/// Why one side does not take the other.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Refusal {
    /// The other side runs another version of the program.
    Version { theirs: String },
    /// The listening side is not paired with anybody.
    NotPaired,
    /// The two keys differ: it is paired with another machine.
    WrongKey,
    /// Another machine is connected.
    Busy,
    /// Both sides have the same machine id.
    SameMachine,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PairingError {
    /// `left`: how many more attempts the code is good for. With none it is void.
    WrongCode {
        left: u32,
    },
    /// The listening side shows no code (any more).
    NotOpen,
    Refused {
        why: Refusal,
    },
    Unreachable {
        error: Detail,
    },
    /// The connection has ended half-way.
    Cut,
}

/// Why a file did not come. Some of it is told by the peer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FileError {
    /// The peer does not give it away, or does not know it.
    NotOffered,
    /// The peer cannot read it; the system's text.
    Unreadable { error: String },
    /// It cannot be written here; the system's text.
    Unwritable { error: String },
    /// It has another size than expected, or was changed while it was read.
    Changed,
    /// Its contents have another hash than expected.
    Corrupt,
}
