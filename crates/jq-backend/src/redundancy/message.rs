//! What the two computers tell each other.

use jq_core::{RedundancyRole, SharedSettings, Told};
use serde::{Deserialize, Serialize};

use super::limits::Able;
use super::media::Media;
use super::reports::Report;
use super::state::NotReady;
use super::versions::Version;

/// In what order what is said: each tells how it stands (`Standing`) as they connect and whenever that changes. The one
/// that leads offers its show (`Offer`). The other takes it ([`Message::Want`], [`Message::Show`]) unless it has it, or
/// a newer one ([`Message::Newer`], which the leading side's user decides about), and says that it follows. It
/// begins with all that runs ([`Message::Begin`]), is told from there on all that is done, and gets the show and the settings
/// whenever they change, in the order in which it happened. Reports of what runs go along with that.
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
    /// The backup has the show, or has lost track: it is to be told all that runs, and from then on all that is done.
    Follows,
    Begin(Box<Report>),
    Told(Box<Told>),
    /// What runs; only the latest counts.
    Report(Box<Report>),
    /// Something could not be done here: a report is wanted at once.
    Compare,
    /// What the computer has room for.
    Able(Able),
    /// The one that says so is no part of the pair any more.
    Leaves,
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
    /// Its [`super::known::Known::tones_swapped`].
    pub tones_swapped: bool,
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
