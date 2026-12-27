//! What the two computers tell each other.

use jq_core::{RedundancyRole, SharedSettings, Told};
use jq_show::{CueId, PageId};
use serde::{Deserialize, Serialize};

use super::media::Media;
use super::state::NotReady;
use super::versions::Version;

/// In what order what is said: each tells how it stands (`Standing`) as they connect and whenever that changes. The one
/// that leads offers its show (`Offer`). The other takes it ([`Message::Want`], [`Message::Show`]) unless it has it, or
/// a newer one ([`Message::Newer`], which the leading side's user decides about), and says that it follows. From
/// [`Message::Begin`] on it is told all that is done, and gets the show and the settings whenever they change, in the order
/// in which it happened.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Message {
    Standing(Standing),
    Offer(Offer),
    /// The versions of a show that is not older than the one offered.
    Newer(Vec<Version>),
    /// The show offered is to be sent.
    Want,
    /// The newer one is to be sent.
    Give,
    Show(Box<SentShow>),
    Settings(Box<SharedSettings>),
    Follows,
    Begin(Place),
    Told(Box<Told>),
    /// Whether the show has changes that are not in its file.
    Unsaved(bool),
    /// What the backup still lacks.
    Readiness(Vec<NotReady>),
    /// The files that the open show needs.
    Media(Box<Media>),
    /// These came otherwise than listed.
    LookAgain(Vec<String>),
    /// The one that was taken over from asks to be the backup from now on.
    Join,
    /// Granted: the other one listens as the primary.
    Swapped,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Standing {
    pub role: RedundancyRole,
    pub leads: bool,
    /// It takes the other's show and commands if that one leads.
    pub follows: bool,
    /// The number of its last takeover.
    pub term: u64,
    /// Where it listens as the primary.
    pub port: u16,
    /// Its user has already chosen the other's show, whatever versions there are.
    pub yields: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Offer {
    /// None is open.
    NoShow,
    /// The user has yet to say whether changes lost in a crash are to be restored.
    Undecided,
    Show {
        id: String,
        /// Up to the present one.
        versions: Vec<Version>,
        /// It is to be taken even in place of a newer one.
        chosen: bool,
    },
}

/// A show as it is written to its file.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SentShow {
    pub id: String,
    pub version: Version,
    pub json: String,
    /// The name of its file.
    pub file: String,
    /// The media folder there.
    pub media_dir: String,
}

/// Where the list and the soundboard stand.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Place {
    pub playhead: Option<CueId>,
    pub page: Option<PageId>,
}
