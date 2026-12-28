//! What this computer knows of itself and of the one it is paired with (`redundancy.json` in the config folder). Not part
//! of the settings, as the key is in it.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use jq_core::Notice;
use jq_link::Key;
use jq_show::files;
use serde::{Deserialize, Serialize};

use super::limits::Able;
use super::versions::History;
use crate::random::random_hex;
use crate::writer::{self, Writer};

/// Of a show that was open while there were two computers.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct KnownShow {
    pub history: History,
    /// Where its media files are on this computer, as the user has said. Anything may be copied there.
    pub folder: Option<PathBuf>,
    /// This computer's own file of the show, and which version is in it.
    pub original: Option<PathBuf>,
    pub original_version: u64,
    /// The media folder of that file, which is this computer's own as well.
    pub original_media: Option<PathBuf>,
    /// Of the files that file has outside the media folder, those that came with the other computer's version: what is at such
    /// a path here is another matter, and is neither played nor given out.
    pub apart: BTreeSet<String>,
    /// This computer's own copy of it, by the name of its file in the show's folder among the copies.
    pub copy: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Known {
    /// This computer's id.
    pub machine: String,
    /// What the user calls it; `None`: as the system does.
    pub name: Option<String>,
    pub key: Option<Key>,
    /// The name of the one it is paired with.
    pub peer: Option<String>,
    /// What that has room for.
    pub other_able: Option<Able>,
    /// This computer has become the primary for the one it took over from, which has not been its backup yet and may not even
    /// know.
    pub unsure: bool,
    /// The two have changed places since the user gave them their roles, and each has kept its pilot tone: what listens to
    /// them, a changeover unit, still has the same computers on the same inputs. The same on both, the primary's counting.
    pub tones_swapped: bool,
    /// The number of this computer's last takeover: the one with the higher leads.
    pub term: u64,
    /// The highest number heard of.
    pub seen_term: u64,
    /// The show the backup had last, by its id.
    pub last: Option<String>,
    pub shows: BTreeMap<String, KnownShow>,
}

/// [`Known`] with its file, written in the background.
pub struct KnownFile {
    path: PathBuf,
    writer: Writer,
    pub known: Known,
}

impl KnownFile {
    /// Reads it; the first time there is a new id in it.
    pub fn read(path: PathBuf, writer: Writer) -> Self {
        let mut known: Known = files::read_json(&path);
        if known.machine.is_empty() {
            known.machine = random_hex(16);
        }
        Self { path, writer, known }
    }

    pub fn save(&self) {
        let (path, known) = (self.path.clone(), self.known.clone());
        self.writer.submit(Some(writer::Key::new(path.clone(), "known")), move || {
            let failed = |error: String| Notice::RedundancyNotSaved { error: error.into() };
            let json = serde_json::to_vec_pretty(&known).map_err(|e| failed(e.to_string()))?;
            let folder = path.parent().map_or(Ok(()), std::fs::create_dir_all);
            folder
                .and_then(|()| files::write_private(&path, &json))
                .map_err(|e| failed(format!("{}: {e}", path.display())))
        });
    }

    /// The name others see.
    pub fn name(&self) -> String {
        let own = self.known.name.clone().filter(|name| !name.trim().is_empty());
        own.unwrap_or_else(|| gethostname::gethostname().to_string_lossy().into_owned())
    }

    pub fn show(&mut self, id: &str) -> &mut KnownShow {
        self.known.shows.entry(id.to_owned()).or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::tempdir;

    #[test]
    fn what_is_known_is_kept_and_only_the_users() {
        let path = tempdir("known").join("redundancy.json");
        let (writer, _notices) = Writer::spawn();
        let mut file = KnownFile::read(path.clone(), writer.clone());
        let machine = file.known.machine.clone();
        assert_eq!(machine.len(), 32);
        file.known.term = 3;
        file.known.key = serde_json::from_value("ab".repeat(32).into()).unwrap();
        file.show("hamlet").history.edit("a", 3, 0);
        file.save();
        writer.flush_all();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        }
        assert_eq!(KnownFile::read(path.clone(), writer.clone()).known, file.known);

        // A key that cannot be read costs only the pairing.
        let text = std::fs::read_to_string(&path).unwrap().replace(&"ab".repeat(32), "none");
        std::fs::write(&path, text).unwrap();
        let read = KnownFile::read(path, writer).known;
        assert_eq!((read.key, read.term, read.machine), (None, 3, machine));
    }
}
