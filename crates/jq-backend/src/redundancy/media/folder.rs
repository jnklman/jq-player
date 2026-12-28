//! The folders in which a show's media files may be on the backup: what is in one, and what of the show is there. All of
//! it reads the disk, so never on the show thread.

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use jq_core::free_space;
use jq_i18n::Detail;
use jq_show::paths::{self, file_detail};
use jq_show::{Apart, MediaPlace, Outside, SHOW_FILE_EXTENSION, ShowFile, is_inside};

use super::hashes::{Hashes, Pace};
use super::{ContentHash, Media, MediaFile};

/// In the media folder: files from outside the media folder of the other computer.
const OUTSIDE: &str = "jq-player-outside";
/// In the media folder: files that were there before and differed.
pub const REPLACED: &str = "jq-player-replaced";
/// How much of a folder is searched.
const DEEPEST: usize = 16;
const MOST: usize = 50_000;

/// The place of the files of another computer's show whose media folder here is `dir`.
pub fn place_in(dir: PathBuf) -> MediaPlace {
    place_with(dir, BTreeSet::new())
}

/// [`place_in`], but `own` of them are this computer's own outside the media folder.
pub fn place_with(dir: PathBuf, own: BTreeSet<String>) -> MediaPlace {
    let outside = Outside { folder: dir.join(OUTSIDE), which: Apart::AllBut(own) };
    MediaPlace { dir, outside: Some(Arc::new(outside)) }
}

/// Of a show of this computer's own, the files `apart` are not looked up where it says.
pub fn place_but(dir: PathBuf, apart: BTreeSet<String>) -> MediaPlace {
    let outside = Outside { folder: dir.join(OUTSIDE), which: Apart::Only(apart) };
    MediaPlace { dir, outside: Some(Arc::new(outside)) }
}

/// Where a computer with a show file of its own has the file `stored` if not in its media folder.
pub fn own_path(stored: &str) -> Option<PathBuf> {
    let path = Path::new(stored);
    (!is_inside(stored) && path.is_absolute()).then(|| path.to_owned())
}

/// The place of a show sent by another computer while that is not there to say what its files hold: one of `stored` that
/// did not come from it is this computer's own, if it has it.
pub fn place_alone<'a>(dir: PathBuf, stored: impl IntoIterator<Item = &'a String>) -> MediaPlace {
    let place = place_in(dir.clone());
    let is_own = |stored: &&String| {
        own_path(stored).is_some_and(|own| own.is_file()) && !place.resolve(stored).is_file()
    };
    place_with(dir, stored.into_iter().filter(is_own).cloned().collect())
}

/// Which files a folder has, by their size.
#[derive(Default)]
pub struct Index(HashMap<u64, Vec<PathBuf>>);

impl Index {
    /// Of `folder` and those in it, but not of linked or hidden ones.
    pub fn of(folder: &Path, pace: &Pace) -> Self {
        let mut index = Self::default();
        let mut left = vec![(folder.to_owned(), 0)];
        let mut count = 0;
        while let Some((folder, depth)) = left.pop() {
            let Ok(entries) = std::fs::read_dir(&folder) else { continue };
            for entry in entries.filter_map(Result::ok) {
                if pace.is_over() || count >= MOST {
                    return index;
                }
                let Ok(kind) = entry.file_type() else { continue };
                if entry.file_name().to_string_lossy().starts_with('.') {
                    continue;
                }
                if kind.is_dir() && depth < DEEPEST {
                    left.push((entry.path(), depth + 1));
                } else if kind.is_file()
                    && let Ok(metadata) = entry.metadata()
                {
                    count += 1;
                    index.add(metadata.len(), entry.path());
                }
            }
        }
        index
    }

    pub fn add(&mut self, size: u64, path: PathBuf) {
        self.0.entry(size).or_default().push(path);
    }

    /// A file with these contents, but not `except`.
    pub fn find(
        &self,
        size: u64,
        hash: ContentHash,
        except: &Path,
        hashes: &Hashes,
        pace: &Pace,
    ) -> Option<PathBuf> {
        let same_size = self.0.get(&size)?.iter().filter(|path| *path != except);
        let same =
            |path: &&PathBuf| hashes.of(path, &|bytes| pace.spend(bytes)).is_ok_and(|(_, of)| of == hash);
        same_size.into_iter().find(same).cloned()
    }
}

/// What the user is told of a folder before anything is copied into it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Trial {
    /// The folder that was picked, or suggested.
    pub folder: PathBuf,
    /// The program has found it by itself.
    pub suggested: bool,
    /// The media folder in it, once that is known.
    pub media: Option<PathBuf>,
    /// This computer's own file of the show, if there is one.
    pub original: Option<PathBuf>,
    /// How many files the show has.
    pub files: usize,
    /// So many are there, by path and size, and what they hold is not known to differ.
    pub here: usize,
    pub missing: usize,
    pub different: usize,
    /// Of those missing or different, so many are in the folder under another name.
    pub elsewhere: usize,
    /// What would have to be copied from the primary, in bytes.
    pub bytes: u64,
    /// So much room all that is copied takes, from there or from elsewhere in the folder, ...
    pub needed: u64,
    /// ... and so much the drive has left; `None`: it does not say.
    pub free: Option<u64>,
    /// So many files have been compared by what they hold.
    pub compared: usize,
    /// Nothing more is found out.
    pub done: bool,
    /// The folder cannot be read.
    pub error: Option<Detail>,
}

impl Trial {
    /// Whether the drive has no room for what is to be copied.
    pub fn is_short(&self) -> bool {
        self.free.is_some_and(|free| free < self.needed)
    }
}

/// Why no new folder was made for the show.
#[derive(Clone, Debug, PartialEq)]
pub enum NoFolder {
    Unwritable(Detail),
    /// The drive has only so many bytes left of those needed.
    NoSpace {
        needed: u64,
        free: u64,
    },
}

/// A trial under way.
pub struct Trying {
    shared: Arc<Mutex<Trial>>,
    pace: Pace,
}

impl Drop for Trying {
    fn drop(&mut self) {
        self.pace.end();
    }
}

/// What is looked for in a folder.
pub struct Wanted {
    pub media: Media,
    /// The media folder as the show has it.
    pub media_root: String,
}

impl Trying {
    /// Tries `folder`: a show's folder, or the media folder itself.
    pub fn folder(
        folder: PathBuf,
        wanted: Wanted,
        hashes: Arc<Hashes>,
        pace: &Pace,
        wake: impl Fn() + Send + 'static,
    ) -> Self {
        Self::again(Trial { folder, ..Trial::default() }, wanted, hashes, pace, wake)
    }

    /// Tries the folder of `trial` once more; until more is known that stands.
    pub fn again(
        trial: Trial,
        wanted: Wanted,
        hashes: Arc<Hashes>,
        pace: &Pace,
        wake: impl Fn() + Send + 'static,
    ) -> Self {
        let trial = Trial { done: false, ..trial };
        Self::start(trial, pace, move |shared, pace| {
            try_folder(shared, &wanted, &hashes, pace, &wake);
        })
    }

    /// Looks for the show among `recent` ones, then in the folder it has on the primary, and tries what is found. Nothing
    /// found: the trial has no folder.
    pub fn suggestion(
        recent: Vec<PathBuf>,
        there: String,
        wanted: Wanted,
        hashes: Arc<Hashes>,
        pace: &Pace,
        wake: impl Fn() + Send + 'static,
    ) -> Self {
        let trial = Trial { suggested: true, ..Trial::default() };
        Self::start(trial, pace, move |shared, pace| {
            let own = recent.into_iter().find(|path| is_show(path, &wanted.media.show));
            let folder = own.and_then(|path| path.parent().map(Path::to_owned)).or_else(|| {
                let there = PathBuf::from(there);
                (there.is_absolute() && there.is_dir()).then_some(there)
            });
            match folder {
                Some(folder) => {
                    shared.lock().unwrap_or_else(PoisonError::into_inner).folder = folder;
                    try_folder(shared, &wanted, &hashes, pace, &wake);
                }
                None => {
                    shared.lock().unwrap_or_else(PoisonError::into_inner).done = true;
                    wake();
                }
            }
        })
    }

    fn start(trial: Trial, pace: &Pace, run: impl FnOnce(&Mutex<Trial>, &Pace) + Send + 'static) -> Self {
        let (shared, pace) = (Arc::new(Mutex::new(trial)), pace.task());
        let (into, own) = (shared.clone(), pace.clone());
        let spawned = std::thread::Builder::new().name("jq-media-try".into()).spawn(move || run(&into, &own));
        if let Err(e) = spawned {
            let mut trial = shared.lock().unwrap_or_else(PoisonError::into_inner);
            (trial.done, trial.error) = (true, Some(Detail::text(e.to_string())));
        }
        Self { shared, pace }
    }

    pub fn so_far(&self) -> Trial {
        self.shared.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }
}

/// How a file of the show is found in a folder.
#[derive(Clone, Copy, PartialEq)]
enum Found {
    Here,
    Missing,
    Different,
}

fn try_folder(shared: &Mutex<Trial>, wanted: &Wanted, hashes: &Hashes, pace: &Pace, wake: &dyn Fn()) {
    let change = |change: &mut dyn FnMut(&mut Trial)| {
        change(&mut shared.lock().unwrap_or_else(PoisonError::into_inner));
        wake();
    };
    let folder = shared.lock().unwrap_or_else(PoisonError::into_inner).folder.clone();
    let files = &wanted.media.files;
    if let Err(e) = std::fs::read_dir(&folder) {
        let error = file_detail(folder.display(), Detail::text(e.to_string()));
        change(&mut |trial| (trial.done, trial.error) = (true, Some(error.clone())));
        return;
    }
    let (media, original) = media_folder(&folder, wanted);
    let is_own = |file: &&MediaFile| {
        let stamp = own_path(&file.stored).and_then(|own| paths::stamp(&own));
        original.is_some() && stamp.is_some_and(|stamp| stamp.len == file.size)
    };
    let own = files.iter().filter(is_own).map(|file| file.stored.clone()).collect();
    let place = place_with(media.clone(), own);
    let mut found: Vec<Found> = files.iter().map(|file| by_size(&place, file)).collect();
    let mut elsewhere: Vec<bool> = vec![false; files.len()];
    let count = |trial: &mut Trial, found: &[Found], elsewhere: &[bool], compared: usize| {
        let many = |of: Found| found.iter().filter(|found| **found == of).count();
        (trial.here, trial.missing, trial.different) =
            (many(Found::Here), many(Found::Missing), many(Found::Different));
        trial.elsewhere = elsewhere.iter().filter(|elsewhere| **elsewhere).count();
        // (Two with the same contents are copied once.)
        let mut hashes = BTreeSet::new();
        let copied = files.iter().zip(found).zip(elsewhere).filter(|((file, found), elsewhere)| {
            **found != Found::Here && !**elsewhere && file.hash.is_none_or(|hash| hashes.insert(hash))
        });
        trial.bytes = copied.map(|((file, _), _)| file.size).fold(0, u64::saturating_add);
        let lacks = files.iter().zip(found).filter(|(_, found)| **found != Found::Here);
        trial.needed = lacks.map(|(file, _)| file.size).fold(0, u64::saturating_add);
        trial.compared = compared;
    };
    let free = free_space(&media);
    change(&mut |trial| {
        trial.free = free;
        (trial.media, trial.original, trial.files) = (Some(media.clone()), original.clone(), files.len());
        count(trial, &found, &elsewhere, 0);
    });
    let index = Index::of(&folder, pace);
    let mut compared = 0;
    for (i, file) in files.iter().enumerate() {
        if pace.is_over() {
            return;
        }
        // (Not read there yet either: the size has to do.)
        let Some(hash) = file.hash else { continue };
        let path = place.resolve(&file.stored);
        if found[i] == Found::Here
            && hashes.of(&path, &|bytes| pace.spend(bytes)).is_ok_and(|(_, own)| own != hash)
        {
            found[i] = Found::Different;
        }
        if found[i] != Found::Here {
            elsewhere[i] = index.find(file.size, hash, &path, hashes, pace).is_some();
        }
        compared += 1;
        change(&mut |trial| count(trial, &found, &elsewhere, compared));
    }
    hashes.save();
    change(&mut |trial| trial.done = true);
}

fn by_size(place: &MediaPlace, file: &MediaFile) -> Found {
    match paths::stamp(&place.resolve(&file.stored)) {
        None => Found::Missing,
        Some(stamp) if stamp.len != file.size => Found::Different,
        Some(_) => Found::Here,
    }
}

/// The media folder meant by `folder`: that of the show's own file in it or beside it (which is given as well), the one the
/// show names in it, or `folder` itself, whichever has more of the files.
fn media_folder(folder: &Path, wanted: &Wanted) -> (PathBuf, Option<PathBuf>) {
    let own = [Some(folder), folder.parent()].into_iter().flatten().find_map(|dir| own_file(dir, wanted));
    if let Some((media, path)) = own {
        return (media, Some(path));
    }
    let here = |dir: &Path| {
        let place = place_in(dir.to_owned());
        wanted.media.files.iter().filter(|file| by_size(&place, file) == Found::Here).count()
    };
    let root = &wanted.media_root;
    let inner = Some(paths::resolve(folder, root)).filter(|dir| is_inside(root) && dir.is_dir());
    match inner {
        Some(inner) if here(&inner) >= here(folder) => (inner, None),
        _ => (folder.to_owned(), None),
    }
}

/// The file of the show in `dir`, changed last if there are several, and its media folder.
fn own_file(dir: &Path, wanted: &Wanted) -> Option<(PathBuf, PathBuf)> {
    let entries = std::fs::read_dir(dir).ok()?.filter_map(Result::ok).map(|entry| entry.path());
    let shows = entries.filter(|path| {
        paths::has_extension(path, SHOW_FILE_EXTENSION) && !is_kept_version(path) && path.is_file()
    });
    // (A folder full of shows is hardly the one of this show.)
    let same = shows.take(200).filter(|path| is_show(path, &wanted.media.show));
    let last = same.max_by_key(|path| paths::stamp(path).and_then(|stamp| stamp.modified))?;
    let media = ShowFile::load(&last).ok()?.media_dir();
    media.is_dir().then_some((media, last))
}

/// Whether `path` is one that [`ShowFile::keep_version`] has made.
pub fn is_kept_version(path: &Path) -> bool {
    let title = paths::title_of(path);
    title.rsplit_once(".version-").is_some_and(|(_, number)| {
        !number.is_empty() && number.chars().all(|char| char.is_ascii_digit() || char == '-')
    })
}

fn is_show(path: &Path, id: &str) -> bool {
    ShowFile::load(path).is_ok_and(|file| file.show.id.to_string() == id)
}

/// Makes a new folder for the show `name` in `dir`, with a media folder in it, which is returned, if there is room for the
/// `needed` bytes.
pub fn make(dir: &Path, name: &str, needed: u64) -> Result<PathBuf, NoFolder> {
    if let Some(free) = free_space(dir).filter(|free| *free < needed) {
        return Err(NoFolder::NoSpace { needed, free });
    }
    let name: String = name
        .chars()
        .map(|char| if char.is_control() || r#"<>:"/\|?*"#.contains(char) { '_' } else { char })
        .collect();
    let name = name.trim().trim_end_matches('.').trim_start_matches('.');
    // (A device's name on Windows is none for a folder either.)
    let name = if name.is_empty() || !is_inside(name) { "Show" } else { name };
    let folder = dir.join(paths::free_name(dir, name, |_| false));
    let media = folder.join("media");
    let made = std::fs::create_dir(&folder).and_then(|()| std::fs::create_dir(&media));
    made.map_err(|e| NoFolder::Unwritable(file_detail(media.display(), Detail::text(e.to_string()))))?;
    Ok(media)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::tempdir;

    /// Nothing is made where not all has room.
    #[test]
    fn a_new_folder_needs_room() {
        let dir = tempdir("folder-room");
        let refused = make(&dir, "Hamlet", 1 << 60);
        assert!(
            matches!(refused, Err(NoFolder::NoSpace { needed, free }) if needed == 1 << 60 && free < needed)
        );
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
        assert_eq!(make(&dir, "Hamlet", 1), Ok(dir.join("Hamlet/media")));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
