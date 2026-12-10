//! The shows opened last, for opening them again: kept in `recent-shows.json` in the app's config folder, apart from the
//! settings, so the list works without a show open. The show thread notes every show it opens, creates or saves under
//! another path or name; the program reads the list in place (nothing here touches a show file).

use std::path::{Path, PathBuf};
use std::sync::RwLock;

use jq_core::Notice;
use serde::{Deserialize, Serialize};

use crate::writer::{Key, Writer};

/// In the app's config folder.
pub const FILE: &str = "recent-shows.json";
/// Shows kept.
const MAX: usize = 10;

/// A show of the list.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecentShow {
    pub path: PathBuf,
    /// The show's name when it was last open.
    pub name: String,
}

impl RecentShow {
    /// A show of which only its file is known: named after it.
    fn of(path: &Path) -> Self {
        let name = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
        Self { path: path.to_path_buf(), name }
    }
}

/// The shows opened last, most recent first.
#[derive(Default)]
pub struct RecentShows {
    shows: RwLock<Vec<RecentShow>>,
    /// The file and what writes it; `None` = kept for this run only.
    store: Option<(PathBuf, Writer)>,
}

impl RecentShows {
    /// Reads the list in `config`. Without a file yet it begins with `last`, the show opened last.
    pub fn load(config: Option<&Path>, writer: Writer, last: Option<&Path>) -> Self {
        let Some(path) = config.map(|dir| dir.join(FILE)) else {
            return Self::default();
        };
        let shows = match std::fs::read(&path) {
            Ok(text) => serde_json::from_slice(&text).unwrap_or_else(|_| {
                jq_show::keep_backup(&path);
                Vec::new()
            }),
            Err(_) => last.map(RecentShow::of).into_iter().collect(),
        };
        Self { shows: RwLock::new(shows), store: Some((path, writer)) }
    }

    /// Most recent first.
    pub fn list(&self) -> Vec<RecentShow> {
        self.shows.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Puts an open show first; nothing is written if it is there already.
    pub fn note(&self, path: &Path, name: &str) {
        let there = {
            let shows = self.shows.read().unwrap_or_else(|e| e.into_inner());
            shows.first().is_some_and(|first| first.path == path && first.name == name)
        };
        if there {
            return;
        }
        self.change(|shows| {
            shows.retain(|show| show.path != path);
            shows.insert(0, RecentShow { path: path.to_path_buf(), name: name.to_owned() });
            shows.truncate(MAX);
        });
    }

    /// Takes a show off the list; its file stays.
    pub fn remove(&self, path: &Path) {
        self.change(|shows| shows.retain(|show| show.path != path));
    }

    /// Empties the list, but for the show that is `open`.
    pub fn clear(&self, open: Option<&Path>) {
        self.change(|shows| shows.retain(|show| Some(show.path.as_path()) == open));
    }

    fn change(&self, change: impl FnOnce(&mut Vec<RecentShow>)) {
        // Submitted under the lock, so the last change is also the last written.
        let mut shows = self.shows.write().unwrap_or_else(|e| e.into_inner());
        change(&mut shows);
        let Some((path, writer)) = &self.store else { return };
        let (path, shows) = (path.clone(), shows.clone());
        writer.submit(Some(Key::new(path.clone(), "recent")), move || {
            let failed = |error: String| Notice::SettingsNotSaved {
                error: format!("{}: {error}", path.display()).into(),
            };
            let text = serde_json::to_vec_pretty(&shows).map_err(|e| failed(e.to_string()))?;
            if let Some(dir) = path.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            jq_show::write_atomic(&path, &text).map_err(|e| failed(e.to_string()))
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(shows: &RecentShows) -> Vec<String> {
        shows.list().into_iter().map(|show| show.name).collect()
    }

    #[test]
    fn keeps_the_last_shows_across_starts() {
        let dir = std::env::temp_dir().join(format!("jq-backend-recent-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (writer, _writes) = Writer::spawn();
        let load = |last: &str| RecentShows::load(Some(&dir), writer.clone(), Some(Path::new(last)));
        // The first start with the list: the settings know one show.
        let shows = load("/shows/Hamlet.jqshow");
        assert_eq!(names(&shows), ["Hamlet"]);
        shows.note(Path::new("/shows/Faust.jqshow"), "Faust I");
        shows.note(Path::new("/shows/Hamlet.jqshow"), "Hamlet");
        shows.note(Path::new("/shows/Faust.jqshow"), "Faust II");
        assert_eq!(names(&shows), ["Faust II", "Hamlet"], "each once, under its present name");
        writer.flush_all();
        let shows = load("/shows/other.jqshow");
        assert_eq!(names(&shows), ["Faust II", "Hamlet"]);
        shows.remove(Path::new("/shows/Faust.jqshow"));
        assert_eq!(names(&shows), ["Hamlet"]);
        shows.clear(None);
        writer.flush_all();
        assert!(load("/shows/other.jqshow").list().is_empty(), "stays empty once cleared");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn has_a_limit_and_keeps_the_open_show_when_cleared() {
        let shows = RecentShows::default();
        for n in 0..MAX + 3 {
            shows.note(Path::new(&format!("/{n}.jqshow")), &n.to_string());
        }
        assert_eq!(shows.list().len(), MAX);
        let open = shows.list()[0].path.clone();
        shows.clear(Some(&open));
        assert_eq!(shows.list().iter().map(|show| &show.path).collect::<Vec<_>>(), [&open]);
    }
}
