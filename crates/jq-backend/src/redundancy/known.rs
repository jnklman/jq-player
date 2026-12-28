//! What this computer knows of itself and of the one it is paired with (`redundancy.json` in the config folder). Not part
//! of the settings, as the key is in it.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::Arc;

use jq_core::Notice;
use jq_link::Key;
use jq_show::files;
use serde::{Deserialize, Serialize};

use super::limits::Able;
use super::versions::History;
use crate::random::random_hex;
use crate::writer::{self, Writer};

/// So many shows are remembered, those used last,
const MOST_SHOWS: usize = 100;
/// and so many of them with all their versions.
const BUSY_SHOWS: usize = 10;

/// Of a show that was open while there were two computers.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct KnownShow {
    pub history: History,
    /// When it was last edited, taken or opened here, in ms since 1970.
    pub used: u64,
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
    /// Its id.
    pub peer_machine: Option<String>,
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
    pub shows: BTreeMap<String, Arc<KnownShow>>,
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
        let mut file = Self { path, writer, known };
        file.tidy();
        file
    }

    /// Forgets the shows used longest ago, and most of the versions of those not used lately: the file is written after
    /// each edit.
    fn tidy(&mut self) {
        let last = self.known.last.clone();
        let mut used: Vec<(bool, u64, String)> = self
            .known
            .shows
            .iter()
            .map(|(id, show)| (last.as_ref() == Some(id), show.used, id.clone()))
            .collect();
        used.sort_unstable_by(|one, other| other.cmp(one));
        for (i, (.., id)) in used.into_iter().enumerate().skip(BUSY_SHOWS) {
            if i >= MOST_SHOWS {
                self.known.shows.remove(&id);
            } else {
                self.show(&id).history.go_idle();
            }
        }
    }

    /// Writes it in the background: what is known of each show is shared until it changes, so little is copied here.
    pub fn save(&self) {
        let (path, known) = (self.path.clone(), self.known.clone());
        self.writer.submit(Some(writer::Key::new(path.clone(), "known")), move || {
            let failed = |error: String| Notice::RedundancyNotSaved { error: error.into() };
            let json = serde_json::to_vec(&known).map_err(|e| failed(e.to_string()))?;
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

    /// What is known of the show `id`, if anything is.
    pub fn of(&self, id: &str) -> Option<&KnownShow> {
        self.known.shows.get(id).map(|show| &**show)
    }

    /// The same, to change it.
    pub fn show(&mut self, id: &str) -> &mut KnownShow {
        if !self.known.shows.contains_key(id) {
            let new = KnownShow { used: super::now_ms(), ..KnownShow::default() };
            self.known.shows.insert(id.to_owned(), Arc::new(new));
            self.tidy();
        }
        Arc::make_mut(self.known.shows.entry(id.to_owned()).or_default())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::tempdir;

    /// It is written after every edit.
    #[test]
    fn it_does_not_grow_without_end() {
        let path = tempdir("known-many").join("redundancy.json");
        let (writer, _notices) = Writer::spawn();
        let mut file = KnownFile::read(path.clone(), writer.clone());
        for show in 0..300 {
            let id = format!("show {show}");
            for edit in 0..200 {
                file.show(&id).history.edit(&format!("{edit:032}"), 1, edit * 10_000);
            }
            file.show(&id).used = show;
            if show == 0 {
                file.known.last = Some(id);
            }
        }
        file.save();
        writer.flush_all();
        assert_eq!(file.known.shows.len(), MOST_SHOWS);
        // The one the backup opens at the next start stays, whatever its age.
        assert!(file.of("show 0").is_some() && file.of("show 1").is_none());
        assert_eq!(file.of("show 299").unwrap().history.versions().len(), 200);
        let len = std::fs::metadata(&path).unwrap().len();
        assert!(len < 1_000_000, "{len}");
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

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
