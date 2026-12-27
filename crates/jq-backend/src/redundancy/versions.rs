//! Which of two versions of a show is the newer one: each computer keeps what versions it has had, in their order, and
//! one that the other had already is the older.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// How many versions are remembered. From then on those that were soon replaced by another go first.
const MOST: usize = 500;
/// A version replaced sooner than this (ms) was only a step of an edit, such as a fader being dragged.
const STEP: u64 = 1000;

/// A version of a show as it was at some time.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Version {
    /// The number of the takeover since which it was edited.
    pub term: u64,
    /// Counts up with every edit.
    pub edits: u64,
    /// Of the show as it is written to its file.
    pub hash: String,
    /// In ms since 1970.
    pub at: u64,
}

impl Version {
    fn is(&self, other: &Self) -> bool {
        (self.term, self.edits, &self.hash) == (other.term, other.edits, &other.hash)
    }
}

/// The hash by which versions are told apart.
pub fn hash(json: &[u8]) -> String {
    crate::random::hex(&Sha256::digest(json)[..16])
}

/// What two computers have of a show, seen from one of them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Relation {
    Same,
    MineNewer,
    TheirsNewer,
    /// Each was edited without the other.
    Diverged,
}

/// Compares the versions two computers have had, the last being the present one.
pub fn relation(mine: &[Version], theirs: &[Version]) -> Relation {
    let (Some(my_last), Some(their_last)) = (mine.last(), theirs.last()) else {
        return match (mine.is_empty(), theirs.is_empty()) {
            (true, true) => Relation::Same,
            (true, false) => Relation::TheirsNewer,
            (false, _) => Relation::MineNewer,
        };
    };
    let has = |list: &[Version], last: &Version| list.iter().any(|version| version.is(last));
    match (has(mine, their_last), has(theirs, my_last)) {
        _ if my_last.hash == their_last.hash => Relation::Same,
        (true, false) => Relation::MineNewer,
        (false, true) => Relation::TheirsNewer,
        _ => Relation::Diverged,
    }
}

/// How many versions `mine` has had since the last one `theirs` knows.
pub fn changes_since(mine: &[Version], theirs: &[Version]) -> usize {
    let known = |version: &Version| theirs.iter().any(|other| other.is(version));
    mine.iter().rev().take_while(|version| !known(version)).count()
}

/// The versions of a show this computer has had.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct History {
    /// The oldest first.
    versions: Vec<Version>,
    /// How many of them lead up to the present one. Those after it were lost, as when a show is opened as it was saved
    /// before a crash.
    present: usize,
}

impl History {
    /// Those up to the present one.
    pub fn versions(&self) -> &[Version] {
        &self.versions[..self.present.min(self.versions.len())]
    }

    pub fn present(&self) -> Option<&Version> {
        self.versions().last()
    }

    /// The show was opened with this `hash`. One that is not known might be anything: it has no past.
    pub fn open(&mut self, hash: &str, term: u64, now: u64) {
        if let Some(i) = self.versions.iter().rposition(|version| version.hash == hash) {
            self.present = i + 1;
            return;
        }
        let edits = self.versions.last().map_or(0, |last| last.edits) + 1;
        self.versions = vec![Version { term, edits, hash: hash.to_owned(), at: now }];
        self.present = 1;
    }

    /// The show was edited and has this `hash` now. If that is one that was lost, as after restoring an autosave, it is
    /// that one again.
    pub fn edit(&mut self, hash: &str, term: u64, now: u64) {
        if self.present().is_some_and(|present| present.hash == hash) {
            return;
        }
        let lost = self.versions.iter().rposition(|version| version.hash == hash);
        if let Some(i) = lost.filter(|i| *i >= self.present) {
            self.present = i + 1;
            return;
        }
        let edits = self.present().map_or(0, |present| present.edits) + 1;
        self.add(Version { term, edits, hash: hash.to_owned(), at: now });
    }

    /// The other computer's version `version`, which follows the present one.
    pub fn add(&mut self, version: Version) {
        self.versions.truncate(self.present);
        if self.versions.last().is_none_or(|last| !last.is(&version)) {
            self.versions.push(version);
        }
        while self.versions.len() > MOST {
            let is_step = |pair: &[Version]| pair[1].at.saturating_sub(pair[0].at) < STEP;
            // (Not the last few: the other computer may be a little behind.)
            let step = self.versions[..MOST / 2].windows(2).position(is_step);
            self.versions.remove(step.unwrap_or(0));
        }
        self.present = self.versions.len();
    }

    /// Goes on with the other computer's versions.
    pub fn take(&mut self, versions: Vec<Version>) {
        self.present = versions.len();
        self.versions = versions;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn history(hashes: &[&str]) -> History {
        let mut history = History::default();
        hashes.iter().enumerate().for_each(|(i, hash)| history.edit(hash, 0, i as u64 * 10_000));
        history
    }

    #[test]
    fn the_one_that_has_had_the_other_is_newer() {
        let (old, new) = (history(&["a", "b"]), history(&["a", "b", "c"]));
        assert_eq!(relation(old.versions(), old.versions()), Relation::Same);
        assert_eq!(relation(old.versions(), new.versions()), Relation::TheirsNewer);
        assert_eq!(relation(new.versions(), old.versions()), Relation::MineNewer);
        assert_eq!(relation(&[], new.versions()), Relation::TheirsNewer);
        assert_eq!(changes_since(new.versions(), old.versions()), 1);
        let other = history(&["a", "b", "d"]);
        assert_eq!(relation(new.versions(), other.versions()), Relation::Diverged);
        assert_eq!(relation(new.versions(), history(&["x"]).versions()), Relation::Diverged);
    }

    /// Taking an edit back is an edit, although the show is as it was before.
    #[test]
    fn an_undo_is_newer_than_what_it_took_back() {
        let (before, after) = (history(&["a", "b"]), history(&["a", "b", "a"]));
        assert_eq!(relation(after.versions(), before.versions()), Relation::MineNewer);
        assert_eq!(relation(before.versions(), after.versions()), Relation::TheirsNewer);
    }

    #[test]
    fn a_show_opened_as_saved_before_a_crash_is_the_older_one() {
        let backup = history(&["a", "b", "c"]);
        let mut primary = backup.clone();
        primary.open("a", 0, 0);
        assert_eq!(relation(primary.versions(), backup.versions()), Relation::TheirsNewer);
        // With the autosave restored it is what it was.
        let mut restored = primary.clone();
        restored.edit("c", 0, 0);
        assert_eq!(relation(restored.versions(), backup.versions()), Relation::Same);
        // Edited instead, both have changes.
        primary.edit("d", 0, 0);
        assert_eq!(relation(primary.versions(), backup.versions()), Relation::Diverged);
    }

    #[test]
    fn a_file_nobody_knows_has_no_past() {
        let backup = history(&["a", "b"]);
        let mut primary = backup.clone();
        primary.open("x", 0, 0);
        assert_eq!(relation(primary.versions(), backup.versions()), Relation::Diverged);
        assert_eq!(primary.present().unwrap().edits, 3);
    }

    #[test]
    fn a_long_drag_does_not_push_out_what_was_there_before() {
        let mut history = history(&["a", "b", "c"]);
        for i in 0..2000 {
            history.edit(&format!("step {i}"), 0, 30_000 + i * 20);
        }
        assert_eq!(history.versions().len(), MOST);
        for hash in ["a", "b", "step 1999", "step 1900"] {
            assert!(history.versions().iter().any(|version| version.hash == hash), "{hash}");
        }
    }
}
