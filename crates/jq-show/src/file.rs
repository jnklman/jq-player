//! Loading and saving show files. A show file is next to its media folder,
//! so copying their folder moves the whole show. The file name and folder
//! name are independent of the show's display name.

use std::fs;
use std::hash::Hasher;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::SystemTime;

use crate::files::write_atomic;
use crate::model::{BASE_VERSION, FORMAT, Show, VERSION};
use crate::place::MediaPlace;

pub const SHOW_FILE_EXTENSION: &str = "jqshow";

#[derive(Debug)]
pub enum ShowFileError {
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    Parse {
        path: PathBuf,
        source: serde_json::Error,
    },
    WrongFormat {
        path: PathBuf,
        found: String,
    },
    TooNew {
        path: PathBuf,
        found: u32,
    },
    /// The copy `path` of a show file in an older format could not be made; the file was not written over.
    OriginalNotKept {
        path: PathBuf,
        source: std::io::Error,
    },
    /// Not what was read from it or saved to it last: another program or computer has written it since.
    ChangedElsewhere(PathBuf),
    InvalidName(String),
    Exists(PathBuf),
}

/// For logs; the UI words it from [`ShowError`](crate::ShowError).
impl std::fmt::Display for ShowFileError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io { path, source } | Self::OriginalNotKept { path, source } => {
                write!(f, "{}: {source}", path.display())
            }
            Self::Parse { path, source } => write!(f, "{}: {source}", path.display()),
            other => write!(f, "{other:?}"),
        }
    }
}

impl std::error::Error for ShowFileError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io { source, .. } | Self::OriginalNotKept { source, .. } => Some(source),
            Self::Parse { source, .. } => Some(source),
            _ => None,
        }
    }
}

/// A show together with where it lives on disk.
#[derive(Clone, Debug)]
pub struct ShowFile {
    pub path: PathBuf,
    pub show: Show,
    /// The version the file has on disk if it is below [`BASE_VERSION`]: `show` was converted from it. [`ShowFile::save`]
    /// keeps a copy of such a file.
    pub converted: Option<u32>,
    /// The media folder on this computer, if it is another than the show says (a copy of a show from elsewhere).
    pub media_at: Option<MediaPlace>,
    /// What the file held when it was read or saved last.
    seen: Seen,
    /// The file holds another version of the show, with this number, that the next save keeps beside it. Shared like
    /// [`Self::seen`].
    other_version: Arc<Mutex<Option<u64>>>,
}

/// The contents of a show file, shared by the copies of its [`ShowFile`], as saves are queued one after the other: by
/// their hash, `None` as long as nothing was read or saved.
#[derive(Clone, Debug, Default)]
struct Seen(Arc<Mutex<Option<u64>>>);

impl Seen {
    fn note(&self, contents: &[u8]) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = Some(Self::hash(contents));
    }

    fn differs(&self, contents: &[u8]) -> bool {
        let seen = *self.0.lock().unwrap_or_else(PoisonError::into_inner);
        seen.is_some_and(|seen| seen != Self::hash(contents))
    }

    fn hash(contents: &[u8]) -> u64 {
        let mut hasher = std::hash::DefaultHasher::new();
        hasher.write(contents);
        hasher.finish()
    }
}

impl ShowFile {
    /// `show` to be written to `path`.
    pub fn new(path: PathBuf, show: Show) -> Self {
        Self {
            path,
            show,
            converted: None,
            media_at: None,
            seen: Seen::default(),
            other_version: Arc::default(),
        }
    }

    /// Reads the show in `path`; one in an older format is converted, and the file stays as it is.
    pub fn load(path: &Path) -> Result<Self, ShowFileError> {
        let text = read_text(path)?;
        let (show, converted) = parse_show(path, &text)?;
        let seen = Seen::default();
        seen.note(text.as_bytes());
        Ok(Self {
            path: path.to_owned(),
            show,
            converted,
            media_at: None,
            seen,
            other_version: Arc::default(),
        })
    }

    /// Unsaved changes, written next to the show file while editing.
    pub fn autosave_path(&self) -> PathBuf {
        autosave_path(&self.path)
    }

    /// Writes `show` to the autosave file (atomically, like [`ShowFile::save`]).
    pub fn write_autosave(&self, show: &Show) -> Result<(), ShowFileError> {
        let path = self.autosave_path();
        write_atomic(&path, &crate::model::show_file_json(show))
            .map_err(|source| ShowFileError::Io { path, source })
    }

    /// The autosave and when it was written, if it is newer than the show
    /// file and differs from it, i.e. holds changes lost in a crash.
    pub fn load_autosave(&self) -> Result<Option<(Show, SystemTime)>, ShowFileError> {
        let path = self.autosave_path();
        let modified = |p: &Path| fs::metadata(p).and_then(|m| m.modified());
        let Ok(saved_at) = modified(&path) else { return Ok(None) };
        if modified(&self.path).is_ok_and(|show_time| show_time >= saved_at) {
            return Ok(None);
        }
        let (show, _) = parse_show(&path, &read_text(&path)?)?;
        Ok((show != self.show).then_some((show, saved_at)))
    }

    /// Deletes the autosave; a missing one is fine.
    pub fn remove_autosave(&self) -> Result<(), ShowFileError> {
        let path = self.autosave_path();
        match fs::remove_file(&path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(ShowFileError::Io { path, source: e }),
            _ => Ok(()),
        }
    }

    /// Saves atomically: write a temporary file next to the target, then
    /// rename it over the target, so a crash never leaves a half-written show.
    /// A file in an older format is copied first (see `original_copy`); if that
    /// fails, it stays as it is and nothing is saved. Nor is it if the file is
    /// no longer what was read or saved last (see [`ShowFile::save_over`]).
    pub fn save(&self) -> Result<(), ShowFileError> {
        self.write(false)
    }

    /// [`ShowFile::save`], also over what somebody else has made of the file since.
    pub fn save_over(&self) -> Result<(), ShowFileError> {
        self.write(true)
    }

    fn write(&self, over: bool) -> Result<(), ShowFileError> {
        let json = crate::model::show_file_json(&self.show);
        // One that is gone or cannot be read is written anew.
        let changed = |now: Vec<u8>| self.seen.differs(&now) && now != json;
        if !over && fs::read(&self.path).is_ok_and(changed) {
            return Err(ShowFileError::ChangedElsewhere(self.path.clone()));
        }
        self.keep_original()?;
        self.keep_other_version(&json)?;
        write_atomic(&self.path, &json)
            .map_err(|source| ShowFileError::Io { path: self.path.clone(), source })?;
        self.seen.note(&json);
        Ok(())
    }

    /// Writes `json`, a show as [`Show::file_json`] gives it, over whatever the file holds.
    pub fn save_json(&self, json: &[u8]) -> Result<(), ShowFileError> {
        write_atomic(&self.path, json)
            .map_err(|source| ShowFileError::Io { path: self.path.clone(), source })?;
        self.seen.note(json);
        Ok(())
    }

    /// Keeps `json`, another version of the show, in a file of its own beside this one (`Show.version-12.jqshow`), never
    /// over an existing one. Returns where.
    pub fn keep_version(&self, version: u64, json: &[u8]) -> Result<PathBuf, ShowFileError> {
        let stem = self.path.file_stem().unwrap_or_default().to_string_lossy();
        let mut same = 1;
        loop {
            let name = match same {
                1 => format!("{stem}.version-{version}.{SHOW_FILE_EXTENSION}"),
                _ => format!("{stem}.version-{version}-{same}.{SHOW_FILE_EXTENSION}"),
            };
            let path = self.path.with_file_name(name);
            match fs::read(&path) {
                Ok(kept) if kept == json => return Ok(path),
                Ok(_) => same += 1,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    return match write_atomic(&path, json) {
                        Ok(()) => Ok(path),
                        Err(source) => Err(ShowFileError::Io { path, source }),
                    };
                }
                Err(source) => return Err(ShowFileError::Io { path, source }),
            }
        }
    }

    /// The file holds version `version` of the show, and [`Self::show`] is another one: the next save keeps it beside the
    /// file, or is refused.
    pub fn replaces_version(&self, version: u64) {
        *self.other_version.lock().unwrap_or_else(PoisonError::into_inner) = Some(version);
    }

    fn keep_other_version(&self, json: &[u8]) -> Result<(), ShowFileError> {
        let mut other = self.other_version.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(version) = *other else { return Ok(()) };
        match fs::read(&self.path) {
            Ok(before) if before != json => {
                self.keep_version(version, &before).map_err(|e| match e {
                    ShowFileError::Io { path, source } => ShowFileError::OriginalNotKept { path, source },
                    other => other,
                })?;
            }
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(source) => {
                return Err(ShowFileError::OriginalNotKept { path: self.path.clone(), source });
            }
        }
        *other = None;
        Ok(())
    }

    /// Keeps a copy of the file about to be written over if it is in an older
    /// format. What counts is the file as it is now, not as it was opened: of
    /// saves queued one after the other only the first replaces it.
    fn keep_original(&self) -> Result<(), ShowFileError> {
        let failed = |path: &Path, source| ShowFileError::OriginalNotKept { path: path.to_owned(), source };
        let bytes = match fs::read(&self.path) {
            Ok(bytes) => bytes,
            Err(e) if self.converted.is_some() && e.kind() != std::io::ErrorKind::NotFound => {
                return Err(failed(&self.path, e));
            }
            // Nothing there, or writing it says what is wrong.
            Err(_) => return Ok(()),
        };
        let header = std::str::from_utf8(&bytes).ok().and_then(|text| Header::read(text).ok());
        let found = header.filter(|header| header.format == FORMAT).map(|header| header.version);
        // A file that has become unreadable since it was opened is kept as well.
        match found.or(self.converted) {
            Some(version) if version < BASE_VERSION => {
                copy_original(&self.path, version, &bytes).map_err(|(path, e)| failed(&path, e))
            }
            _ => Ok(()),
        }
    }

    /// Folder holding the show file.
    pub fn dir(&self) -> &Path {
        self.path.parent().unwrap_or(Path::new("."))
    }

    pub fn media_dir(&self) -> PathBuf {
        self.media_place().dir
    }

    /// Where the files of its cues are.
    pub fn media_place(&self) -> MediaPlace {
        let own = || crate::paths::resolve(self.dir(), &self.show.media_root).into();
        self.media_at.clone().unwrap_or_else(own)
    }

    /// Saves the new `show` in `<dir>/<name>/` (`create_folder`) or directly
    /// in `dir`, the initial file name being its name; later renames only
    /// change the display name stored in the show. `create_media` creates its
    /// media folder, which must not exist yet; otherwise it uses the one its
    /// `media_root` names. On failure nothing is left behind.
    pub fn create(
        dir: &Path,
        mut show: Show,
        create_folder: bool,
        create_media: bool,
    ) -> Result<Self, ShowFileError> {
        show.name = show.name.trim().to_owned();
        let path = if create_folder {
            Self::create_folder(dir, &show.name)?
        } else {
            Self::path_in(dir, &show.name)?
        };
        let file = Self::new(path, show);
        if let Err(error) = file.write_new(create_media) {
            if create_folder {
                let _ = fs::remove_dir(file.dir());
            }
            return Err(error);
        }
        Ok(file)
    }

    /// Creates the media folder (`create_media`) and saves the show; if that
    /// fails, the folder goes again.
    fn write_new(&self, create_media: bool) -> Result<(), ShowFileError> {
        let media_dir = self.media_dir();
        if create_media && let Err(source) = fs::create_dir(&media_dir) {
            return Err(if source.kind() == std::io::ErrorKind::AlreadyExists {
                ShowFileError::Exists(media_dir)
            } else {
                ShowFileError::Io { path: media_dir, source }
            });
        }
        self.save().inspect_err(|_| {
            if create_media {
                let _ = fs::remove_dir(&media_dir);
            }
        })
    }

    /// The path of a new show file `name` directly in `dir`. Refuses a name
    /// that is taken.
    pub fn path_in(dir: &Path, name: &str) -> Result<PathBuf, ShowFileError> {
        let name = name.trim();
        if !valid_folder_name(name) {
            return Err(ShowFileError::InvalidName(name.into()));
        }
        let path = dir.join(format!("{name}.{SHOW_FILE_EXTENSION}"));
        if path.exists() { Err(ShowFileError::Exists(path)) } else { Ok(path) }
    }

    /// Creates the empty show folder `<dir>/<name>/` for saving a show
    /// under a new name and returns the show file's path in it. Refuses a
    /// folder that exists already.
    pub fn create_folder(dir: &Path, name: &str) -> Result<PathBuf, ShowFileError> {
        let name = name.trim();
        if !valid_folder_name(name) {
            return Err(ShowFileError::InvalidName(name.into()));
        }
        let folder = dir.join(name);
        match fs::create_dir(&folder) {
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Err(ShowFileError::Exists(folder)),
            Err(source) => Err(ShowFileError::Io { path: folder, source }),
            Ok(()) => Ok(named_path(&folder)),
        }
    }
}

/// The show file's path in `folder` when named after the folder.
fn named_path(folder: &Path) -> PathBuf {
    let name = folder.file_name().unwrap_or_default().to_string_lossy();
    folder.join(format!("{name}.{SHOW_FILE_EXTENSION}"))
}

fn autosave_path(show_file: &Path) -> PathBuf {
    let mut path = show_file.as_os_str().to_owned();
    path.push(".autosave");
    path.into()
}

/// Rejects names that are not a single folder on Windows or Linux.
fn valid_folder_name(name: &str) -> bool {
    const FORBIDDEN: &[char] = &['/', '\\', ':', '*', '?', '"', '<', '>', '|'];
    !name.is_empty()
        && name != "."
        && name != ".."
        && !name.ends_with('.')
        && !name.chars().any(|c| FORBIDDEN.contains(&c) || c.is_control())
}

/// Where the copy of the show file `path` in format `version` goes that is kept before the show is saved in the current
/// format: `Show.format-5.jqshow.bak`, or with a number (`Show.format-5-2.jqshow.bak`) for the `n`th one. Not a show
/// file by its extension, so it is not mistaken for the show; without the `.bak` it is one again.
fn original_copy(path: &Path, version: u32, n: u32) -> PathBuf {
    let mut name = path.file_stem().unwrap_or_default().to_owned();
    name.push(format!(".format-{version}"));
    if n > 1 {
        name.push(format!("-{n}"));
    }
    if let Some(extension) = path.extension() {
        name.push(".");
        name.push(extension);
    }
    name.push(".bak");
    path.with_file_name(name)
}

/// Writes `bytes`, the show file `path` in format `version`, to the first [`original_copy`] that is free, never over
/// an existing file. One that holds the same already (of a save that failed after it) will do. The error names the copy
/// that could not be made; nothing is left of it.
fn copy_original(path: &Path, version: u32, bytes: &[u8]) -> Result<(), (PathBuf, std::io::Error)> {
    let mut n = 1;
    loop {
        let copy = original_copy(path, version, n);
        match fs::OpenOptions::new().write(true).create_new(true).open(&copy) {
            Ok(mut file) => {
                let written = file.write_all(bytes).and_then(|()| file.sync_all());
                drop(file);
                return written.map_err(|e| {
                    let _ = fs::remove_file(&copy);
                    (copy, e)
                });
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                if fs::read(&copy).is_ok_and(|kept| kept == bytes) {
                    return Ok(());
                }
                n += 1;
            }
            Err(e) => return Err((copy, e)),
        }
    }
}

impl Show {
    /// The show as it is written to its file. Equal shows give the same bytes.
    pub fn file_json(&self) -> Vec<u8> {
        crate::model::show_file_json(self)
    }

    /// Reads what [`Show::file_json`] has given; `path`: whose it is, for the error.
    pub fn from_file_json(path: &Path, json: &str) -> Result<Self, ShowFileError> {
        parse_show(path, json).map(|(show, _)| show)
    }
}

fn read_text(path: &Path) -> Result<String, ShowFileError> {
    fs::read_to_string(path).map_err(|source| ShowFileError::Io { path: path.to_owned(), source })
}

/// The show in `text`, what `path` holds, and the version of the file if it had to be converted.
fn parse_show(path: &Path, text: &str) -> Result<(Show, Option<u32>), ShowFileError> {
    let parse = |source| ShowFileError::Parse { path: path.to_owned(), source };
    // Checked before the rest, which a foreign or newer file may not match.
    let header = Header::read(text).map_err(parse)?;
    if header.format != FORMAT {
        return Err(ShowFileError::WrongFormat { path: path.to_owned(), found: header.format });
    }
    if header.version > VERSION {
        return Err(ShowFileError::TooNew { path: path.to_owned(), found: header.version });
    }
    let converted = (header.version < BASE_VERSION).then_some(header.version);
    let mut show: Show = if converted.is_some() {
        let mut json = serde_json::from_str(without_mark(text)).map_err(parse)?;
        crate::migrate::show(&mut json);
        serde_json::from_value(json).map_err(parse)?
    } else {
        serde_json::from_str(without_mark(text)).map_err(parse)?
    };
    show.version = VERSION;
    show.settle_own_cues();
    show.separate_ids(None);
    show.mend_board();
    show.mend_busses();
    show.mend_effects();
    show.change_roots(crate::Cue::mend_marks);
    show.settle_targets();
    Ok((show, converted))
}

/// Some editors put a byte order mark at the start, which is no JSON.
fn without_mark(text: &str) -> &str {
    text.trim_start_matches('\u{feff}')
}

#[derive(serde::Deserialize)]
struct Header {
    format: String,
    version: u32,
}

impl Header {
    fn read(text: &str) -> Result<Self, serde_json::Error> {
        serde_json::from_str(without_mark(text))
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};

    use super::*;
    use crate::board::*;
    use crate::bus::*;
    use crate::curve::*;
    use crate::effect::*;
    use crate::input::*;
    use crate::model::show_file_json;
    use crate::model::*;
    use crate::parts::Part;
    use crate::paths::tests::tempdir;
    use crate::timecode::*;

    /// A new show `name` with a media folder of its own.
    fn create(dir: &Path, name: &str, create_folder: bool) -> Result<ShowFile, ShowFileError> {
        ShowFile::create(dir, Show { name: name.into(), ..Show::default() }, create_folder, true)
    }

    #[test]
    fn another_version_is_kept_beside_the_show() {
        let dir = tempdir("version-kept");
        let file =
            ShowFile::create(&dir, Show { name: "Hamlet".into(), ..Show::default() }, true, true).unwrap();
        let name = |path: PathBuf| path.file_name().unwrap().to_string_lossy().into_owned();
        assert_eq!(name(file.keep_version(12, b"one").unwrap()), "Hamlet.version-12.jqshow");
        assert_eq!(name(file.keep_version(12, b"one").unwrap()), "Hamlet.version-12.jqshow", "the same");
        assert_eq!(name(file.keep_version(12, b"two").unwrap()), "Hamlet.version-12-2.jqshow");
        assert_eq!(fs::read(file.path.with_file_name("Hamlet.version-12.jqshow")).unwrap(), b"one");
    }

    #[test]
    fn the_version_in_the_file_is_kept_by_the_first_save_over_it() {
        let dir = tempdir("version-replaced");
        let file = create(&dir, "Show", false).unwrap();
        let before = fs::read(&file.path).unwrap();
        let mut newer = file.clone();
        newer.show.name = "Newer".into();
        newer.replaces_version(4);
        let mut newest = newer.clone();
        newest.show.name = "Newest".into();
        newer.save().unwrap();
        newest.save().unwrap();
        assert_eq!(fs::read(dir.join("Show.version-4.jqshow")).unwrap(), before);
        assert!(!dir.join("Show.version-4-2.jqshow").exists());
        assert_eq!(ShowFile::load(&file.path).unwrap().show.name, "Newest");
    }

    #[test]
    fn a_show_from_elsewhere_is_saved_and_finds_its_media_here() {
        let dir = tempdir("from-elsewhere");
        let show = Show { name: "Hamlet".into(), ..Show::default() };
        let mut file = ShowFile::new(dir.join("Hamlet.jqshow"), show.clone());
        assert_eq!(file.media_dir(), dir.join("media"));
        file.media_at = Some(dir.join("elsewhere").into());
        assert_eq!(file.media_dir(), dir.join("elsewhere"));
        let json = show.file_json();
        file.save_json(&json).unwrap();
        let read = Show::from_file_json(&file.path, std::str::from_utf8(&json).unwrap()).unwrap();
        assert_eq!((&read, read.file_json()), (&show, json));
        // It counts as the one saved last.
        file.show.name = "Macbeth".into();
        file.save().unwrap();
        assert_eq!(ShowFile::load(&file.path).unwrap().show.name, "Macbeth");
    }

    #[test]
    fn changing_display_name_keeps_file_and_folder_paths() {
        let dir = tempdir("rename");
        let mut file = create(&dir, "Alt", true).unwrap();
        fs::write(file.media_dir().join("a.wav"), b"x").unwrap();
        file.write_autosave(&file.show).unwrap();
        file.show.name = "Neu".into();
        file.save().unwrap();
        assert_eq!(file.path, dir.join("Alt").join("Alt.jqshow"));
        assert!(file.autosave_path().is_file());
        assert!(dir.join("Alt").exists());
        assert!(file.media_dir().join("a.wav").is_file());
        assert_eq!(ShowFile::load(&file.path).unwrap().show.name, "Neu");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn creates_show_in_folder_or_selected_directory() {
        let dir = tempdir("create-show");
        let folder_show = create(&dir, "Show", true).unwrap();
        assert_eq!(folder_show.path, dir.join("Show/Show.jqshow"));
        assert_eq!(folder_show.show.name, "Show");
        assert!(folder_show.media_dir().is_dir());
        assert!(matches!(create(&dir, "Show", true), Err(ShowFileError::Exists(_))));

        let direct = dir.join("Direkt");
        fs::create_dir(&direct).unwrap();
        let direct_show = create(&direct, "Name", false).unwrap();
        assert_eq!(direct_show.path, direct.join("Name.jqshow"));
        assert_eq!(direct_show.media_dir(), direct.join("media"));
        assert_eq!(ShowFile::load(&direct_show.path).unwrap().show.name, "Name");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_new_show_can_use_an_existing_media_folder() {
        let dir = tempdir("create-existing-media");
        let sounds = dir.join("sounds");
        fs::create_dir(&sounds).unwrap();
        let show = |name: &str, media_root: &str| Show {
            name: name.into(),
            media_root: media_root.into(),
            ..Show::default()
        };
        let direct = ShowFile::create(&dir, show("A", "sounds"), false, false).unwrap();
        assert_eq!(direct.media_dir(), sounds);
        assert!(!dir.join("media").exists());
        let absolute = sounds.to_str().unwrap().replace('\\', "/");
        let own = ShowFile::create(&dir, show("B", &absolute), true, false).unwrap();
        assert_eq!(own.path, dir.join("B/B.jqshow"));
        assert!(!dir.join("B/media").exists());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn show_name_is_required() {
        let dir = tempdir("missing-name");
        let path = dir.join("Show.jqshow");
        fs::write(&path, r#"{"format":"jqshow","version":1,"id":"9b2f4c1e-7a3d-4e8b-a5c6-1d2e3f4a5b6c"}"#)
            .unwrap();
        assert!(matches!(ShowFile::load(&path), Err(ShowFileError::Parse { .. })));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn creates_a_folder_for_saving_as() {
        let dir = tempdir("save-as");
        let path = ShowFile::create_folder(&dir, " Kopie ").unwrap();
        assert_eq!(path, dir.join("Kopie").join("Kopie.jqshow"));
        assert!(dir.join("Kopie").is_dir() && !path.exists());
        assert!(matches!(ShowFile::create_folder(&dir, "Kopie"), Err(ShowFileError::Exists(_))));
        assert!(matches!(ShowFile::create_folder(&dir, "a/b"), Err(ShowFileError::InvalidName(_))));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn autosave_is_offered_only_when_newer_and_different() {
        let dir = tempdir("autosave");
        let mut file = create(&dir, "Show", true).unwrap();
        assert!(file.load_autosave().unwrap().is_none());

        let mut changed = file.show.clone();
        changed.cues.push(Cue::new(CueKind::Sound(SoundCue::new("a.wav"))));
        // File times can be coarse; make the autosave clearly newer.
        std::thread::sleep(std::time::Duration::from_millis(20));
        file.write_autosave(&changed).unwrap();
        assert!(file.autosave_path().ends_with("Show.jqshow.autosave"));
        let (found, _) = file.load_autosave().unwrap().expect("newer autosave");
        assert_eq!(found, changed);

        file.write_autosave(&file.show).unwrap();
        assert!(file.load_autosave().unwrap().is_none(), "same as the show");

        file.write_autosave(&changed).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        file.show = changed;
        file.save().unwrap();
        assert!(file.load_autosave().unwrap().is_none(), "older than the show file");

        file.remove_autosave().unwrap();
        file.remove_autosave().unwrap();
        assert!(!file.autosave_path().exists());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn parses_design_doc_example() {
        let json = r#"{
          "format": "jqshow", "version": 7, "id": "9b2f4c1e-7a3d-4e8b-a5c6-1d2e3f4a5b6c",
          "name": "Designbeispiel",
          "media_root": "media",
          "busses": [{ "id": "main", "name": "Main" }],
          "cues": [
            { "id": "4f1c0000-0000-4000-8000-000000000000", "number": "1", "title": "Einlassmusik",
              "script_ref": "vor Beginn", "continue": "none",
              "type": "sound", "file": "musik/einlass.mp3", "busses": [{ "bus": "main" }],
              "volume_db": -6, "fade_in": 0, "fade_out": 5, "loop": 0 },
            { "id": "9a2e0000-0000-4000-8000-000000000000", "number": "2", "title": "Einlass aus",
              "type": "volume", "targets": ["4f1c0000-0000-4000-8000-000000000000"],
              "action": "fade_out", "duration": 5 }
          ]
        }"#;
        let show: Show = serde_json::from_str(json).unwrap();
        assert_eq!(show.cues[0].follow, Follow::default(), "the old continue field is dropped");
        let CueKind::Sound(s) = &show.cues[0].kind else { panic!() };
        assert_eq!((s.volume_db, s.fade_out, s.loop_mode), (-6.0, 5.0, Repeat::Off));
        assert_eq!(s.normalize_db, None);
        assert_eq!((&s.busses, &show.busses), (&vec![BusSend::new("main")], &vec![Bus::new("main", "Main")]));
        assert_eq!((show.level_limits, show.loudness_target), (LevelLimits::default(), -20.0));
        let CueKind::Volume(f) = &show.cues[1].kind else { panic!() };
        assert_eq!(f.targets, Targets::Cues(vec![show.cues[0].id]));
        assert_eq!((f.action, f.duration), (VolumeAction::FadeOut, Some(5.0)));
    }

    /// A show with a cue of every kind and most variants of their settings.
    fn every_kind() -> Show {
        let mut show = Show::default();
        let mut sound = SoundCue::new("atmo/wind.wav");
        sound.loop_mode = Repeat::Forever;
        sound.end = Some(108.5);
        sound.reversed = true;
        sound.curves = FadeCurves::both(FadeCurve::DECIBEL_S);
        let mut cue = Cue::new(CueKind::Sound(sound));
        cue.follow = Follow::new(FollowWhen::BeforeEnd { secs: 2.5 });
        cue.repeat = Repeat::Times(3);
        cue.pre_wait = 1.5;
        cue.color = Some("#5b4a8a".into());
        cue.hotkey = Some(Chord::new("Numpad1", "1").ctrl());
        cue.midi_trigger = Some(MidiTrigger::Program { channel: 3, program: 12 });
        cue.release_trigger = true;
        cue.keep_loaded = true;
        cue.ignore_others = true;
        cue.flag = Some("Too loud?".into());
        cue.disarmed = true;
        show.cues.push(cue);
        for targets in [
            Targets::Previous(PreviousKeyword::Previous),
            Targets::All(AllKeyword::All),
            Targets::Bus { bus: "main".into() },
            Targets::BusFader { bus_fader: "foyer".into() },
            Targets::Cues(vec![show.cues[0].id]),
        ] {
            show.cues.push(Cue::new(CueKind::Volume(VolumeCue {
                targets,
                action: VolumeAction::FadeTo,
                volume_db: Some(-12.0),
                duration: None,
                curve: FadeCurve::LINEAR,
                sends: Vec::new(),
                keep_level: false,
            })));
        }
        show.cues.push(Cue::new(CueKind::Volume(VolumeCue {
            targets: Targets::All(AllKeyword::All),
            action: VolumeAction::FadeBy,
            volume_db: None,
            duration: Some(2.0),
            curve: FadeCurve::LINEAR,
            sends: vec![BusSend::new("foyer"), BusSend { bus: "main".into(), level_db: -6.0 }],
            keep_level: true,
        })));
        show.busses[0].level_db = -3.0;
        show.busses.push(Bus::new("foyer", "Foyer"));
        let mut trigger = Mark::trigger(14.0, Some(CueStart::Link(show.cues[0].id)));
        trigger.as_trigger_mut().unwrap().passes = Passes::only([2, 5]);
        let own = Mark::trigger(
            15.0,
            Some(CueStart::Own(Box::new(Cue::new(CueKind::Wait(WaitCue { duration: 1.0 }))))),
        );
        show.cues.push(Cue::new(CueKind::Sound(SoundCue {
            busses: vec![BusSend::new("foyer"), BusSend { bus: "main".into(), level_db: -6.0 }],
            loop_mode: Repeat::Times(3),
            loop_gap: -0.75,
            vamps: vec![Vamp { start: 12.0, end: 24.5 }],
            marks: vec![Mark::jump(12.0), trigger, own, Mark::jump(18.25)],
            normalize_db: Some(-4.5),
            parts: vec![
                Part::file(0.0, 16.0),
                Part::file(24.0, 32.0).times(2).gain(-8.0).fade(Some(1.5), Some(1.0)),
                Part::silence(1.5).fade(Some(0.25), None),
                Part::file(40.0, 44.0).reversed(true),
            ],
            timecode: Some(SoundTimecode { start: "10:00:00:12".parse().unwrap(), on_pass: OnPass::RunOn }),
            ..SoundCue::new("x.wav")
        })));
        show.inputs = vec![Input::new("mic", "Handheld"), Input::new("line", "Line")];
        show.cues.push(Cue::new(CueKind::Live(LiveCue::new("mic"))));
        show.cues.push(Cue::new(CueKind::Live(LiveCue {
            duration: Some(90.0),
            busses: vec![BusSend { bus: "foyer".into(), level_db: -6.0 }],
            volume_db: -4.0,
            pan: -0.25,
            fade_in: 0.5,
            fade_out: 1.5,
            end_fade: true,
            curves: FadeCurves::both(FadeCurve::DECIBEL_S),
            ..LiveCue::new("line")
        })));
        show.cues.push(Cue::new(CueKind::Timecode(TimecodeCue {
            start: TimecodeStart::TimeOfDay,
            duration: Some(90.0),
        })));
        show.timecode_rate = FrameRate::F29_97Drop;
        show.exclusive =
            Exclusive { on: true, fade: 2.5, scope: OthersScope::Bus, curve: Some(FadeCurve::DECIBEL) };
        show.show_mode_locked = true;
        show.level_limits = LevelLimits { max_db: 0.0, min_db: -50.0 };
        show.loudness_target = -16.0;
        show.normalize_on_import = true;
        show.devices.push(NetDevice {
            id: "lx".into(),
            name: "Lichtpult".into(),
            host: "192.168.1.20".into(),
            port: 8000,
            template: None,
        });
        show.cues.push(Cue::new(CueKind::Group(GroupCue {
            mode: GroupMode::Sequence,
            cues: vec![
                Cue::new(CueKind::Wait(WaitCue { duration: 1.0 })),
                Cue::new(CueKind::Sound(SoundCue::new("a.wav"))),
            ],
        })));
        let own = Mark::trigger(
            3.0,
            Some(CueStart::Own(Box::new(Cue::new(CueKind::Wait(WaitCue { duration: 1.0 }))))),
        );
        let mut trigger = Mark::trigger(4.5, Some(CueStart::Link(show.cues[0].id)));
        trigger.as_trigger_mut().unwrap().passes = Passes::only([2]);
        show.cues.push(Cue::new(CueKind::Playlist(PlaylistCue {
            busses: vec![BusSend::new("foyer")],
            gap: 2.0,
            looping: true,
            items: vec![
                PlaylistItem::new("einlass/a.mp3"),
                PlaylistItem {
                    normalize_db: Some(3.0),
                    overrides: ItemOverrides {
                        gain_db: -4.0,
                        fade_in: Some(1.5),
                        ..ItemOverrides::default()
                    },
                    parts: vec![Part::file(2.0, 30.0), Part::silence(0.5)],
                    marks: vec![own, trigger],
                    ..PlaylistItem::new("einlass/b.mp3")
                },
            ],
            speed: Speed { rate: 90.0, preserve_pitch: false, transpose: 2.5 },
            ..PlaylistCue::new(vec![])
        })));
        show.cues.push(Cue::new(CueKind::Midi(MidiCue {
            messages: vec![
                MidiMessage::ProgramChange { channel: 0, program: 5 },
                MidiMessage::Msc {
                    device: 127,
                    command: MscCommand::Go,
                    cue: "12.5".into(),
                    list: String::new(),
                },
            ],
        })));
        show.cues.push(Cue::new(CueKind::Osc(OscCue {
            device: Some("lx".into()),
            messages: vec![OscMessage {
                address: "/pb/1/go".into(),
                args: vec![
                    OscArg::Int(1),
                    OscArg::Float(0.5),
                    OscArg::Float(1.0),
                    OscArg::String("x".into()),
                ],
            }],
        })));
        show.cues.push(Cue::new(CueKind::Wait(WaitCue { duration: 4.0 })));
        show.cues.push(Cue::new(CueKind::ExitLoop(ExitLoopCue {
            targets: Targets::Cues(vec![show.cues[0].id]),
            exit: ExitLoop { mode: ExitMode::NextMark, level: LoopLevel::All, stop: true },
        })));
        let exit = show.cues.len() - 1;
        show.cues[exit].follow = Follow::new(FollowWhen::LoopExit { of: Some(show.cues[0].id) });
        show.cues.push(Cue::new(CueKind::GoTo(GoToCue { target: Some(show.cues[1].id), start: true })));
        let first = Targets::Cues(vec![show.cues[0].id]);
        show.cues.push(Cue::new(CueKind::StartStop(StartStopCue {
            from: Some(12.5),
            start_fade: StartFade::File,
            fade_in: Some(1.5),
            ..StartStopCue::new(first.clone(), StartStopAction::Start)
        })));
        show.cues.push(Cue::new(CueKind::Pause(PauseCue {
            targets: Targets::All(AllKeyword::All),
            action: PauseAction::Toggle,
        })));
        show.cues.push(Cue::new(CueKind::Pan(PanCue {
            targets: first.clone(),
            pan: -0.5,
            relative: true,
            duration: 3.0,
            curve: FadeCurve::LINEAR,
        })));
        show.cues.push(Cue::new(CueKind::Rate(RateCue {
            targets: first.clone(),
            rate: Some(80.0),
            transpose: None,
            relative: true,
            duration: 2.0,
            curve: FadeCurve::S_CURVE,
        })));
        for to in [
            PositionTo::Absolute { secs: 30.0 },
            PositionTo::Relative { secs: -5.0 },
            PositionTo::Mark { index: 2 },
            PositionTo::NextMark,
            PositionTo::PreviousMark,
        ] {
            show.cues.push(Cue::new(CueKind::Position(PositionCue {
                targets: first.clone(),
                to,
                crossfade_ms: 0.0,
            })));
        }
        let chain = || {
            let kinds = EffectType::ALL.iter().map(|&kind| Effect::new(EffectKind::new(kind, false)));
            let mut chain = Chain::from(ChainRef {
                library: uuid::Uuid::new_v4(),
                preset: "all".into(),
                revision: 2,
                name: "All".into(),
                declined: Some(3),
                effects: kinds.collect(),
            });
            for effect in chain.iter_mut() {
                effect.kind.set_value(EffectValue::Release, 0.5);
                effect.kind.set_side_chain(Some("main".into()));
            }
            chain
        };
        for targets in [first.clone(), Targets::BusEffects { bus_effects: "foyer".into() }] {
            let chain = chain();
            show.cues.push(Cue::new(CueKind::Effect(EffectCue {
                left_alone: vec![chain[1].id],
                chain,
                duration: 3.0,
                curve: FadeCurve::LINEAR,
                ..EffectCue::new(targets)
            })));
        }
        show.cues.push(Cue::new(CueKind::Reset(ResetCue { targets: first, duration: 2.0 })));
        show.stopwatches.push(Stopwatch { id: "show".into(), name: "Vorstellung".into(), countdown: None });
        show.stopwatches.push(Stopwatch { id: "pause".into(), name: "Pause".into(), countdown: Some(900.0) });
        show.cues.push(Cue::new(CueKind::Scene(SceneCue {})));
        show.cues.push(Cue::new(CueKind::Sound(SoundCue::placeholder())));
        show.cues.push(Cue::new(CueKind::Stopwatch(StopwatchCue {
            stopwatch: Some("show".into()),
            action: StopwatchAction::Restart,
        })));
        show.busses[1].effects = chain();
        for effects in show.cues.iter_mut().filter_map(|cue| cue.kind.effects_mut()) {
            *effects = chain();
            effects[1].off = true;
        }
        show.cues[1].repeat = Repeat::Forever;
        show.cues[0].second_trigger = SecondTrigger::ExitLoop { exit: ExitLoop::default() };
        let library = uuid::Uuid::new_v4();
        let mut points = FadeShape::SCurve.points(true);
        points
            .insert(1, CurvePoint { x: 0.5, y: 0.25, before: [-0.1, 0.0], after: [0.1, 0.25], corner: true });
        let drawn = FadeCurve {
            preset: Some(CurveRef { library, preset: "slow".into(), name: "Slow burn".into() }),
            ..FadeCurve::new(FadeDomain::Fader, FadeShape::Custom(points))
        };
        show.cues[1].others = Some(OthersEffect {
            effect: OthersAction::Duck,
            scope: OthersScope::Bus,
            curve: Some(drawn.clone()),
            key: Some(DuckKey::default()),
            ..Default::default()
        });
        let curves = FadeCurves { fade_in: drawn, fade_out: FadeCurve::LINEAR };
        show.cues
            .push(Cue::new(CueKind::Sound(SoundCue { curves: curves.clone(), ..SoundCue::new("y.wav") })));
        let list = PlaylistCue { curves, ..PlaylistCue::new(vec!["a.wav".into()]) };
        show.cues.push(Cue::new(CueKind::Playlist(list)));
        let mut page = BoardPage::new("Stings".into());
        page.color = Some("#5b4a8a".into());
        page.hotkey = Some(Chord::new("F2", "F2"));
        page.midi_trigger = Some(MidiTrigger::Program { channel: 0, program: 1 });
        let mut link = BoardButton::link(Cell::new(1, 2), show.cues[0].id);
        link.content = ButtonContent::Link(ButtonLink {
            label: Some("Rain".into()),
            color: Some("#5b4a8a".into()),
            hotkey: Some(Chord::new("F3", "F3")),
            midi_trigger: Some(MidiTrigger::Program { channel: 0, program: 2 }),
            ..ButtonLink::new(show.cues[0].id)
        });
        let mut action = BoardButton::action(Cell::new(2, 2), BoardAction::OpenPage(page.id));
        action.content = ButtonContent::Action(ButtonAction {
            label: Some("Stings".into()),
            color: Some("#5b4a8a".into()),
            hotkey: Some(Chord::new("F4", "F4")),
            midi_trigger: Some(MidiTrigger::Program { channel: 0, program: 3 }),
            ..ButtonAction::new(BoardAction::OpenPage(page.id))
        });
        page.buttons = vec![
            BoardButton::own(Cell::new(0, 0), Cue::new(CueKind::GoTo(GoToCue::default()))),
            link,
            action,
            BoardButton::action(Cell::new(3, 2), BoardAction::FadeAll),
            BoardButton::action(Cell::new(1, 0), BoardAction::Oops),
            BoardButton::action(Cell::new(2, 0), BoardAction::load_at(show.cues[0].id, 90.5, true)),
        ];
        show.soundboard.push(page);
        show
    }

    #[test]
    fn round_trips_all_variants() {
        let show = every_kind();
        let json = serde_json::to_string_pretty(&show).unwrap();
        assert!(json.contains(r#""loop": "forever""#), "{json}");
        assert!(json.contains(r#""targets": "all""#), "{json}");
        assert!(json.contains(r#""mode": "next_mark""#), "{json}");
        assert!(json.contains(r#""type": "goto""#), "{json}");
        assert!(json.contains(r#""type": "scene""#), "{json}");
        assert!(json.contains(r#""countdown": 900.0"#), "{json}");
        assert!(json.contains(r#""repeat": "forever""#), "{json}");
        let compact = json.replace([' ', '\n'], "");
        assert!(compact.contains(r#""fade_in_curve":{"domain":"decibel","shape":"s_curve"}"#), "{json}");
        assert!(
            compact.contains(r#""follow":{"active":true,"when":{"at":"before_end","secs":2.5}}"#),
            "{json}"
        );
        assert!(json.contains(r#""kind": "program_change""#), "{json}");
        assert!(
            compact.contains(r#""args":[{"int":1},{"float":0.5},{"float":1.0},{"string":"x"}]"#),
            "ints, floats and strings stay apart: {json}"
        );
        // A float written as a whole number.
        let arg: OscArg = serde_json::from_str(r#"{"float": 1}"#).unwrap();
        assert_eq!(arg, OscArg::Float(1.0));
        assert_eq!(serde_json::from_str::<Show>(&json).unwrap(), show);
        let file = String::from_utf8(show_file_json(&show)).unwrap();
        assert_eq!(serde_json::from_str::<Show>(&file).unwrap(), show, "{file}");
    }

    /// The pointers of all values in `json` but the whole.
    fn pointers(json: &serde_json::Value, at: &str, all: &mut Vec<String>) {
        let inner: Vec<(String, &serde_json::Value)> = match json {
            serde_json::Value::Object(map) => map.iter().map(|(key, value)| (key.clone(), value)).collect(),
            serde_json::Value::Array(list) => {
                list.iter().enumerate().map(|(i, value)| (i.to_string(), value)).collect()
            }
            _ => return,
        };
        for (key, value) in inner {
            let pointer = format!("{at}/{key}");
            pointers(value, &pointer, all);
            all.push(pointer);
        }
    }

    /// Damages a value anywhere: an odd number, one of another place, something left out or there twice.
    fn damage(json: &mut serde_json::Value, random: &mut fastrand::Rng) {
        use serde_json::{Value, json};
        let mut all = Vec::new();
        pointers(json, "", &mut all);
        let (at, other) = (random.choice(&all).unwrap(), random.choice(&all).unwrap());
        let other = json.pointer(other).unwrap().clone();
        let odd =
            [json!(0), json!(-1), json!(1e300), json!(-1e300), json!(1e39), json!(u32::MAX), json!(0.1)];
        let (index, way) = (random.usize(..), random.u8(..4));
        match json.pointer_mut(at).unwrap() {
            number @ Value::Number(_) => *number = random.choice(odd).unwrap(),
            Value::Array(list) if !list.is_empty() => match (index % list.len(), way) {
                (index, 0) => drop(list.remove(index)),
                (index, 1) => list.push(list[index].clone()),
                (_, 2) => list.reverse(),
                _ => list.clear(),
            },
            Value::Object(map) if way > 0 && !map.is_empty() => {
                let key = map.keys().nth(index % map.len()).unwrap().clone();
                map.remove(&key);
            }
            value => *value = other,
        }
    }

    #[test]
    fn a_damaged_show_is_refused_or_read_the_same_again_once_saved() {
        let (dir, mut random) = (tempdir("damaged"), fastrand::Rng::with_seed(7));
        let path = dir.join("Show.jqshow");
        let whole: serde_json::Value = serde_json::from_slice(&show_file_json(&every_kind())).unwrap();
        let mut read = 0;
        for round in 0..300 {
            let mut json = whole.clone();
            (0..random.u8(1..4)).for_each(|_| damage(&mut json, &mut random));
            fs::write(&path, serde_json::to_vec(&json).unwrap()).unwrap();
            let Ok(file) = ShowFile::load(&path) else { continue };
            read += 1;
            for cue in file.show.all() {
                crate::check_values(cue, &file.show);
                if let CueKind::Sound(sound) = &cue.kind {
                    crate::check_timing(sound, 60.0);
                    sound.resolve(60.0);
                }
            }
            file.save().unwrap();
            assert!(ShowFile::load(&path).unwrap().show == file.show, "round {round}");
        }
        assert!(read > 30, "{read}");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn numbers_come_back_as_they_were_written() {
        // Steps on the selected cues and dragged marks are not rounded.
        for number in [0.9855635238598527, 3.6361274984012364, -11.999668728239387, 1219.5269682021199] {
            let sound =
                SoundCue { marks: vec![Mark::jump(number)], volume_db: number, ..SoundCue::new("a.wav") };
            let show = Show { cues: vec![Cue::new(CueKind::Sound(sound))], ..Show::default() };
            assert_eq!(serde_json::from_slice::<Show>(&show_file_json(&show)).unwrap(), show);
        }
    }

    #[test]
    fn the_file_leaves_out_defaults() {
        let mut show = Show { name: "Show".into(), ..Default::default() };
        let sound = Cue::new(CueKind::Sound(SoundCue::new("a.wav")));
        show.cues.push(sound.clone());
        let file: serde_json::Value = serde_json::from_slice(&show_file_json(&show)).unwrap();
        // Sorted: with serde_json's `preserve_order` (which GPUI enables in a workspace build) maps keep their order.
        let keys = |value: &serde_json::Value| {
            let mut keys = value.as_object().unwrap().keys().cloned().collect::<Vec<_>>();
            keys.sort();
            keys
        };
        assert_eq!(keys(&file), ["cues", "format", "id", "name", "version"]);
        assert_eq!(keys(&file["cues"][0]), ["file", "id", "type"]);
        // The UI still gets every field.
        let full = serde_json::to_value(&sound).unwrap();
        assert_eq!(full["notes"], "");
        assert_eq!(full["busses"], serde_json::json!([{ "bus": "main", "level_db": 0.0 }]));

        // Values that differ from a non-empty default are kept.
        show.media_root = String::new();
        show.busses.clear();
        show.loudness_target = -23.0;
        show.exclusive.fade = 0.0;
        show.cues[0].follow.when = FollowWhen::Start;
        let CueKind::Sound(cue) = &mut show.cues[0].kind else { unreachable!() };
        cue.busses[0].level_db = -4.0;
        cue.speed.rate = 100.0;
        let mut group = GroupCue::default();
        group.cues.push(Cue::new(CueKind::Playlist(PlaylistCue::new(vec!["b.wav".into()]))));
        group.cues.push(Cue::new(CueKind::GoTo(GoToCue::default())));
        group.cues.push(Cue::new(CueKind::Osc(OscCue::default())));
        group.cues.push(Cue::new(CueKind::Midi(MidiCue::default())));
        group.cues.push(Cue::new(CueKind::Scene(SceneCue {})));
        show.cues.push(Cue::new(CueKind::Group(group)));
        show.cues.push(Cue::new(CueKind::Position(PositionCue {
            targets: Targets::Previous(PreviousKeyword::Previous),
            to: PositionTo::NextMark,
            crossfade_ms: 20.0,
        })));
        let file = String::from_utf8(show_file_json(&show)).unwrap();
        let read = Show { version: VERSION, ..serde_json::from_str(&file).unwrap() };
        assert_eq!(read, show, "{file}");
        assert!(!file.contains("crossfade_ms"), "{file}");

        // A bus and a send at 0 dB have no level in the file.
        show.busses = vec![Bus::new("main", "Hall"), Bus { level_db: -3.0, ..Bus::new("foyer", "Foyer") }];
        let CueKind::Sound(cue) = &mut show.cues[0].kind else { unreachable!() };
        cue.busses = vec![BusSend::new("foyer"), BusSend { bus: "main".into(), level_db: SILENCE_DB }];
        let file: serde_json::Value = serde_json::from_slice(&show_file_json(&show)).unwrap();
        assert_eq!(
            (&file["busses"], &file["cues"][0]["busses"]),
            (
                &serde_json::json!([{ "id": "main", "name": "Hall" }, { "id": "foyer", "name": "Foyer", "level_db": -3.0 }]),
                &serde_json::json!([{ "bus": "foyer" }, { "bus": "main", "level_db": -120.0 }])
            )
        );

        // What a volume cue fades only where it says more than the level.
        let mut volume = CueKind::control(ControlKind::Volume, Targets::All(AllKeyword::All));
        show.cues = vec![Cue::new(volume.clone())];
        let CueKind::Volume(fade) = &mut volume else { unreachable!() };
        fade.set_action(VolumeAction::FadeTo);
        (fade.sends, fade.keep_level) = (vec![BusSend::new("foyer")], true);
        show.cues.push(Cue::new(volume));
        let file: serde_json::Value = serde_json::from_slice(&show_file_json(&show)).unwrap();
        assert_eq!(keys(&file["cues"][0]), ["action", "id", "targets", "type"]);
        assert_eq!(
            keys(&file["cues"][1]),
            ["action", "id", "keep_level", "sends", "targets", "type", "volume_db"]
        );
        assert_eq!(file["cues"][1]["sends"], serde_json::json!([{ "bus": "foyer" }]));
        let read = Show { version: VERSION, ..serde_json::from_value(file).unwrap() };
        assert_eq!(read, show);
    }

    #[test]
    fn level_limits_cap_and_silence() {
        let limits = LevelLimits::default();
        assert_eq!(limits.level(-6.0, 0.0), Some(-6.0));
        assert_eq!(limits.level(-6.0, -4.0), Some(-10.0));
        assert_eq!(limits.level(10.0, 0.0), Some(6.0));
        assert_eq!(limits.level(0.0, 9.0), Some(6.0), "the offset is capped too");
        assert_eq!(limits.level(-60.0, 20.0), None, "the minimum is silence");
        assert_eq!(limits.level(f64::NEG_INFINITY, 0.0), None);
        assert_eq!(limits.level(f64::NAN, 0.0), None);
        assert_eq!(limits.level(-55.0, -10.0), Some(-65.0), "above the minimum, offsets may go below it");
        assert!(limits.caps(3.0, 4.0) && !limits.caps(3.0, 3.0));

        assert!(limits.silences(-70.0) && limits.silences(-60.0));
        assert!(!limits.silences(SILENCE_DB) && !limits.silences(-59.0), "set to silence, or audible");
    }

    fn sound_at(db: f64) -> Cue {
        Cue::new(CueKind::Sound(SoundCue { volume_db: db, ..SoundCue::new("a.wav") }))
    }

    fn volume(show: &Show, i: usize) -> f64 {
        show.cues[i].levels()[0].1
    }

    #[test]
    fn only_changed_levels_are_capped() {
        let read = sound_at(12.0);
        // Another field changed: the volume from the file stays.
        let mut edited = read.clone();
        edited.title = "neu".into();
        edited.cap_changed_levels(Some(&read), LevelLimits::default());
        assert_eq!(edited.levels()[0].1, 12.0);
        // The volume changed (still too high): capped, also inside groups.
        let group = Cue::new(CueKind::Group(GroupCue { mode: GroupMode::All, cues: vec![read] }));
        let mut louder = group.clone();
        let CueKind::Group(g) = &mut louder.kind else { panic!() };
        let CueKind::Sound(s) = &mut g.cues[0].kind else { panic!() };
        s.volume_db = 20.0;
        louder.cap_changed_levels(Some(&group), LevelLimits::default());
        assert_eq!(louder.levels()[0].1, 6.0);
        let mut new = sound_at(9.0);
        new.cap_changed_levels(None, LevelLimits::default());
        assert_eq!(new.levels()[0].1, 6.0);
    }

    #[test]
    fn new_limits_clamp_levels_and_keep_silence_silent() {
        let fade = Cue::new(CueKind::Volume(VolumeCue {
            targets: Targets::All(AllKeyword::All),
            action: VolumeAction::FadeTo,
            volume_db: Some(-55.0),
            duration: None,
            curve: FadeCurve::LINEAR,
            sends: Vec::new(),
            keep_level: false,
        }));
        let cues = vec![
            sound_at(4.0),
            sound_at(-55.0),
            sound_at(-58.0),
            sound_at(SILENCE_DB),
            sound_at(-65.0),
            fade,
        ];
        let ids: Vec<CueId> = cues.iter().map(|c| c.id).collect();
        let mut show = Show { cues, ..Show::default() };
        let old = show.level_limits;
        let new = LevelLimits { max_db: 0.0, min_db: -56.0 };
        let changes = show.clamp_levels(old, new);
        assert_eq!(changes.capped, [ids[0]]);
        assert_eq!(changes.silenced, [ids[2]], "-55 stays audible, -58 goes silent; -65 was silent already");
        let levels: Vec<f64> = (0..5).map(|i| volume(&show, i)).collect();
        assert_eq!(levels, [0.0, -55.0, SILENCE_DB, SILENCE_DB, SILENCE_DB]);
        assert_eq!(show.cues[5].levels()[0].1, -55.0);

        // Lowering the minimum again brings nothing back.
        show.level_limits = new;
        let changes = show.clamp_levels(new, LevelLimits { max_db: 0.0, min_db: -80.0 });
        assert_eq!(changes, LevelChanges::default());
        assert_eq!(volume(&show, 2), SILENCE_DB);
    }

    #[test]
    fn create_save_load() {
        let dir = tempdir("file");
        let mut file = create(&dir, "Meine-Show", true).unwrap();
        assert!(dir.join("Meine-Show/media").is_dir());
        file.show.cues.push(Cue::new(CueKind::Sound(SoundCue::new("a.wav"))));
        file.save().unwrap();
        assert!(!dir.join("Meine-Show/Meine-Show.jqshow.tmp").exists());

        let loaded = ShowFile::load(&dir.join("Meine-Show/Meine-Show.jqshow")).unwrap();
        assert_eq!(loaded.show, file.show);
        assert_eq!(loaded.media_dir(), dir.join("Meine-Show").join("media"));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn opens_files_edited_by_hand() {
        let dir = tempdir("by-hand");
        let path = dir.join("Show.jqshow");
        let sound = Cue::new(CueKind::Sound(SoundCue::new("a.wav")));
        // A cue copied with its id, saved with a byte order mark.
        let show = Show { cues: vec![sound.clone(), sound.clone()], ..Show::default() };
        fs::write(&path, [b"\xEF\xBB\xBF".as_slice(), &show_file_json(&show)].concat()).unwrap();
        let loaded = ShowFile::load(&path).unwrap().show;
        assert_eq!(loaded.cues[0], sound);
        assert_ne!(loaded.cues[1].id, sound.id);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn sends_edited_by_hand_are_mended_wherever_the_cue_is() {
        let dir = tempdir("sends");
        let path = dir.join("Show.jqshow");
        let main = BusSend::new(Bus::MAIN);
        let foyer = |level_db| BusSend { bus: "foyer".into(), level_db };
        let sound =
            |busses: Vec<BusSend>| Cue::new(CueKind::Sound(SoundCue { busses, ..SoundCue::new("a.wav") }));
        let inner = vec![sound(vec![foyer(-3.0), main.clone(), foyer(2.0)])];
        let mut page = BoardPage::new("Page".into());
        page.buttons.push(BoardButton::own(Cell::new(0, 0), sound(vec![])));
        let show = Show {
            cues: vec![
                sound(vec![]),
                Cue::new(CueKind::Group(GroupCue { mode: GroupMode::All, cues: inner })),
                sound(vec![foyer(20.0)]),
            ],
            soundboard: vec![page],
            ..Show::default()
        };
        fs::write(&path, show_file_json(&show)).unwrap();
        let read = ShowFile::load(&path).unwrap().show;
        let busses: Vec<_> = read.all().into_iter().filter_map(|cue| cue.kind.busses()).collect();
        assert_eq!(
            busses,
            [vec![main.clone()], vec![foyer(-3.0), main.clone()], vec![foyer(20.0)], vec![main]],
            "a level out of range is kept and reported"
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn rejects_foreign_and_newer_files() {
        let dir = tempdir("reject");
        let p = dir.join("x.jq");
        fs::write(&p, r#"{"format": "other", "version": 1}"#).unwrap();
        assert!(matches!(ShowFile::load(&p), Err(ShowFileError::WrongFormat { .. })));
        // Also when the rest is nothing this program knows.
        fs::write(&p, r#"{"cues": [{"type": "laser"}], "format": "jqshow", "version": 99}"#).unwrap();
        assert!(matches!(ShowFile::load(&p), Err(ShowFileError::TooNew { found: 99, .. })));
        fs::remove_dir_all(dir).unwrap();
    }

    /// A case of `needed_version` (none yet) goes here with a show that needs it, one that does not, and one that has it
    /// inside a group or on the soundboard.
    #[test]
    fn a_show_is_written_with_the_lowest_version_that_holds_it() {
        let dir = tempdir("version");
        let written = |show: Show| {
            let file = ShowFile::new(dir.join("Show.jqshow"), show);
            file.save().unwrap();
            let read = ShowFile::load(&file.path).unwrap();
            assert_eq!(
                (read.converted, &read.show),
                (None, &file.show),
                "the same in memory, whatever version"
            );
            let json: serde_json::Value = serde_json::from_slice(&fs::read(&file.path).unwrap()).unwrap();
            json["version"].as_u64().unwrap()
        };
        assert_eq!(written(Show { name: "Show".into(), ..Show::default() }), u64::from(BASE_VERSION));
        assert_eq!(written(every_kind()), u64::from(BASE_VERSION));
        fs::remove_dir_all(dir).unwrap();
    }

    const OLD: &[u8] = include_bytes!("migrate/fixtures/format-5.jqshow");

    fn names(dir: &Path) -> Vec<String> {
        let mut names: Vec<_> = fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn an_older_show_is_converted_and_the_original_kept_on_saving() {
        let dir = tempdir("converted");
        let path = dir.join("Show.jqshow");
        // A byte order mark is kept as well: the copy is the file as it was.
        let old = [b"\xEF\xBB\xBF", OLD].concat();
        fs::write(&path, &old).unwrap();
        let file = ShowFile::load(&path).unwrap();
        assert_eq!((file.converted, file.show.version), (Some(5), VERSION));
        assert_eq!(fs::read(&path).unwrap(), old, "opening changes nothing");
        assert_eq!(names(&dir), ["Show.jqshow"]);

        // Not told by the caller that it was converted: the file counts.
        ShowFile::new(path.clone(), file.show.clone()).save().unwrap();
        let copy = dir.join("Show.format-5.jqshow.bak");
        assert_eq!(fs::read(&copy).unwrap(), old);
        let saved = ShowFile::load(&path).unwrap();
        assert_eq!((saved.converted, &saved.show), (None, &file.show));

        // Saves after that, also one queued before the first was done, keep nothing more.
        file.save_over().unwrap();
        saved.save().unwrap();
        assert_eq!(names(&dir), ["Show.format-5.jqshow.bak", "Show.jqshow"]);

        // An older program's show in its place again: a copy already there is never written over.
        let other = String::from_utf8(OLD.to_vec()).unwrap().replace("Every kind", "Other");
        fs::write(&path, &other).unwrap();
        file.save_over().unwrap();
        assert_eq!(fs::read(&copy).unwrap(), old);
        assert_eq!(fs::read_to_string(dir.join("Show.format-5-2.jqshow.bak")).unwrap(), other);
        // One with the same content does.
        fs::write(&path, &old).unwrap();
        file.save_over().unwrap();
        assert_eq!(names(&dir).len(), 3);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn without_a_copy_of_the_original_nothing_is_saved() {
        let dir = tempdir("not-kept");
        // As long as names can be; that of the copy is too long.
        let path = dir.join(format!("{}.jqshow", "x".repeat(245)));
        fs::write(&path, OLD).unwrap();
        let file = ShowFile::load(&path).unwrap();
        let error = file.save().unwrap_err();
        assert!(
            matches!(&error, ShowFileError::OriginalNotKept { path: copy, .. } if *copy != path),
            "{error}"
        );
        assert_eq!(fs::read(&path).unwrap(), OLD, "as it was");
        assert_eq!(names(&dir).len(), 1);

        // Nor if it cannot be read any more.
        let gone = dir.join("Folder.jqshow");
        fs::create_dir(&gone).unwrap();
        let converted = ShowFile { path: gone.clone(), ..file.clone() };
        assert!(matches!(converted.save(), Err(ShowFileError::OriginalNotKept { path, .. }) if path == gone));
        // Damaged meanwhile it is kept, and one that was deleted leaves nothing to keep.
        let damaged = ShowFile { path: dir.join("Damaged.jqshow"), ..file.clone() };
        fs::write(&damaged.path, "{ damaged").unwrap();
        damaged.save_over().unwrap();
        assert_eq!(fs::read(dir.join("Damaged.format-5.jqshow.bak")).unwrap(), b"{ damaged");
        ShowFile { path: dir.join("New.jqshow"), ..file }.save().unwrap();
        assert!(!dir.join("New.format-5.jqshow.bak").exists());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn an_autosave_of_an_older_program_is_converted() {
        let dir = tempdir("old-autosave");
        let path = dir.join("Show.jqshow");
        fs::write(&path, OLD).unwrap();
        // File times can be coarse; make the autosave clearly newer.
        std::thread::sleep(std::time::Duration::from_millis(20));
        let file = ShowFile::load(&path).unwrap();
        fs::write(file.autosave_path(), OLD).unwrap();
        assert!(file.load_autosave().unwrap().is_none(), "same as the show");
        let other = String::from_utf8(OLD.to_vec()).unwrap().replace("Every kind", "Other");
        fs::write(file.autosave_path(), other).unwrap();
        let (found, _) = file.load_autosave().unwrap().unwrap();
        assert_eq!(found, Show { name: "Other".into(), ..file.show.clone() });
        fs::remove_dir_all(dir).unwrap();
    }

    /// Every field of a show file, by where it is; those of every cue under `scene`.
    const FIELDS: &str = "
action: action color hotkey label load_at midi_trigger open_page
args: float int string
bands: freq gain_db off q shape slope
busses: bus effect_presets effects id level_db name
buttons: action column cue id link row
curve: domain points preset shape
devices: host id name port template
effect: curve duration effect_presets effects left_alone targets
effect_presets: declined ids library name original preset revision
effects: attack bands bit_depth ceiling_db crackle damping decay drive dry feedback gain_db high_cut hold id invert_left invert_right kind knee_db low_cut mode noise off ping_pong pre_delay range_db ratio release sample_rate side_chain size source swap threshold_db time wet width
exclusive: curve fade on scope
exit: level mode stop
exit_loop: level mode stop targets
fade_in_curve: domain points preset shape
fade_out_curve: domain shape
follow: active when
goto: start target
group: cues mode
hotkey: alt code ctrl label shift
inputs: id name
items: fade_in file gain_db marks normalize_db parts
key: attack hold hysteresis_db low_cut release threshold_db
level_limits: max_db min_db
link: color cue hotkey label midi_trigger
live: busses duration effect_presets effects end_fade fade_in fade_in_curve fade_out fade_out_curve input pan volume_db
load_at: cue secs start
marks: at trigger
messages: address args channel command cue device kind list program
midi: messages
midi_trigger: channel kind program
osc: device messages
others: curve duck_db effect fade key scope
pan: curve duration pan relative targets
parts: fade fade_before from gain_db reversed silence times to
pause: action targets
playlist: busses effect_presets effects fade_in fade_in_curve fade_out fade_out_curve gap items loop pan preserve_pitch rate shuffle transpose volume_db
points: after before corner x y
position: crossfade_ms targets to
preset: library name preset
rate: curve duration rate relative targets transpose
reset: duration targets
scene: color disarmed flag follow hotkey id ignore_others keep_loaded midi_trigger notes number others pre_wait preset release_trigger repeat script_ref second_trigger title type
second_trigger: action exit
sends: bus level_db
show: busses cues devices exclusive format id inputs level_limits loudness_target media_root name normalize_on_import numbering show_mode_locked soundboard stopwatches timecode_rate version
sound: busses effect_presets effects end end_fade fade_in fade_in_curve fade_out fade_out_curve file loop loop_gap marks normalize_db pan parts reversed start timecode vamps volume_db
soundboard: buttons color columns hotkey id midi_trigger name rows
start_stop: action fade_in from start_fade targets
starts: cue link
stopwatch: action stopwatch
stopwatches: countdown id name
targets: bus bus_effects bus_fader
timecode: duration on_pass start
to: index kind secs
trigger: id passes starts
vamps: end start
volume: action curve duration keep_level sends targets volume_db
wait: duration
when: at of secs
";

    /// If this fails because of a new field, programs already out would lose
    /// it: raise [`VERSION`] (unless that was done since the last release),
    /// add the field to `needed_version`, then to [`FIELDS`].
    #[test]
    fn the_fields_of_the_file_are_those_its_version_stands_for() {
        fn collect(at: &str, value: &serde_json::Value, found: &mut BTreeMap<String, BTreeSet<String>>) {
            match value {
                serde_json::Value::Object(map) => {
                    // Each kind of cue has fields of its own.
                    let kind = map.get("type").and_then(|kind| kind.as_str()).unwrap_or_default();
                    let at = if matches!(at, "cues" | "cue") { kind } else { at };
                    for (key, value) in map {
                        found.entry(at.to_owned()).or_default().insert(key.clone());
                        // (Of a chain's preset: effects as well.)
                        collect(if key == "original" { "effects" } else { key }, value, found);
                    }
                }
                serde_json::Value::Array(list) => list.iter().for_each(|value| collect(at, value, found)),
                _ => {}
            }
        }
        let mut found = BTreeMap::new();
        collect("show", &serde_json::to_value(every_kind()).unwrap(), &mut found);
        // What every cue has is listed once, with the scene marker, which has nothing more.
        let common = found["scene"].clone();
        let found: Vec<String> = found
            .into_iter()
            .map(|(at, mut keys)| {
                if at != "scene" && keys.is_superset(&common) {
                    keys.retain(|key| !common.contains(key));
                }
                format!("{at}: {}", keys.into_iter().collect::<Vec<_>>().join(" "))
            })
            .collect();
        assert_eq!(found.join("\n"), FIELDS.trim());
    }

    #[test]
    fn errors_name_the_file_and_the_cause() {
        use crate::ShowError;
        let dir = tempdir("errors");
        let p = dir.join("x.jq");
        let shown = p.display().to_string();
        let error = |e: ShowFileError| ShowError::from(e);

        assert!(
            matches!(error(ShowFile::load(&p).unwrap_err()), ShowError::FileIo { path, .. } if path == shown)
        );
        fs::write(&p, "{").unwrap();
        assert!(matches!(
            error(ShowFile::load(&p).unwrap_err()),
            ShowError::FileInvalid { path, error } if path == shown && !error.is_empty()
        ));
        fs::write(&p, r#"{"format": "other", "version": 1}"#).unwrap();
        assert_eq!(
            error(ShowFile::load(&p).unwrap_err()),
            ShowError::FileWrongFormat { path: shown.clone(), found: "other".into() }
        );
        fs::write(&p, r#"{"format": "jqshow", "version": 99}"#).unwrap();
        assert_eq!(
            error(ShowFile::load(&p).unwrap_err()),
            ShowError::FileTooNew { path: shown, found: 99, current: VERSION }
        );
        assert_eq!(
            error(create(&dir, "a/b", true).unwrap_err()),
            ShowError::InvalidName { name: "a/b".into() }
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_second_show_in_the_same_folder_is_refused() {
        let dir = tempdir("same-folder");
        let first = create(&dir, "Eins", false).unwrap();
        let again = create(&dir, "Eins", false).unwrap_err();
        assert!(matches!(&again, ShowFileError::Exists(p) if *p == first.path));
        // Its media folder is taken by the first show.
        assert!(matches!(
            create(&dir, "Zwei", false),
            Err(ShowFileError::Exists(p)) if p == dir.join("media")
        ));
        assert!(!dir.join("Zwei.jqshow").exists(), "nothing is left behind");
        assert_eq!(ShowFile::load(&first.path).unwrap().show.name, "Eins");
        fs::remove_dir_all(dir).unwrap();
    }

    /// A show file that somebody else has written since it was read or saved is not written over unasked; one with other
    /// dates but the same contents, as a synchronised folder leaves it, is, as is one that is gone.
    #[test]
    fn a_file_changed_elsewhere_is_not_written_over_unasked() {
        let dir = tempdir("elsewhere");
        let path = dir.join("Show.jqshow");
        let named = |name: &str| Show { name: name.into(), ..Show::default() };
        ShowFile::new(path.clone(), named("One")).save().unwrap();
        let mut ours = ShowFile::load(&path).unwrap();
        fs::write(&path, fs::read(&path).unwrap()).unwrap();
        ours.show.name = "Two".into();
        ours.save().unwrap();
        // The next save, by a copy made before the last one was written.
        let queued = ours.clone();
        ours.show.name = "Three".into();
        ours.save().unwrap();
        queued.save().unwrap();

        let mut theirs = ShowFile::load(&path).unwrap();
        theirs.show.name = "Theirs".into();
        theirs.save().unwrap();
        assert!(matches!(ours.save(), Err(ShowFileError::ChangedElsewhere(at)) if at == path));
        assert_eq!(ShowFile::load(&path).unwrap().show.name, "Theirs");
        ours.save_over().unwrap();
        ours.save().unwrap();
        assert_eq!(ShowFile::load(&path).unwrap().show.name, "Three");
        // The same as theirs is no conflict.
        theirs.show.name = "Three".into();
        theirs.save().unwrap();
        fs::remove_file(&path).unwrap();
        ours.save().unwrap();
        assert_eq!(ShowFile::load(&path).unwrap().show.name, "Three");
    }
}
