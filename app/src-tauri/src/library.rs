//! Cue libraries (`.jqlibrary`, see `jq-library`): the bundled ones, built
//! into the program, and those the operator installed, copied into the
//! `libraries` folder in the app's config folder. What the operator chose
//! about them (disabled, favorites, recently used) is in `libraries.json`
//! there, apart from the show settings, so it works without a show open.
//!
//! Shows never depend on a library: a cue made from a preset holds all of
//! its data. Libraries are only read to insert, reset and update cues.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

use jq_library::{Library, LibraryError, PresetDraft, SavedPreset, Text};
use jq_show::{Cue, NetDevice};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, State};
use uuid::Uuid;

use crate::error::{AppError, Error};
use crate::writer::{Key, Writer};

/// Sent to all windows when the libraries or their preferences change; the
/// payload is a [`LibrariesView`].
pub const EVENT_LIBRARIES: &str = "libraries";

/// What the operator chose, in the libraries folder.
const PREFS_FILE: &str = "libraries.json";
/// Recently used presets kept.
const RECENT_MAX: usize = 20;

/// The libraries that come with the program.
const BUNDLED: [(&str, &[u8]); 2] = [
    ("x32.jqlibrary", include_bytes!("../libraries/x32.jqlibrary")),
    ("magicq.jqlibrary", include_bytes!("../libraries/magicq.jqlibrary")),
];

/// A preset by its library and id.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PresetKey {
    pub library: Uuid,
    pub preset: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Prefs {
    /// Libraries not offered when adding cues (they still reset and update
    /// cues made from them).
    pub disabled: Vec<Uuid>,
    /// Most recent first.
    pub recent: Vec<PresetKey>,
    pub favorites: Vec<PresetKey>,
    /// The operator's own libraries, made on this machine: they can be edited.
    pub own: Vec<Uuid>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    Bundled,
    Installed,
}

/// One library file, read or not.
#[derive(Clone, Debug)]
struct Entry {
    source: Source,
    /// The file (bundled: its name).
    path: PathBuf,
    library: Result<Arc<Library>, LibraryError>,
}

/// A library as the settings list it.
#[derive(Clone, Debug, Serialize)]
pub struct LibrarySummary {
    /// `None` for a file that cannot be read.
    pub id: Option<Uuid>,
    pub source: Source,
    /// File name.
    pub file: String,
    pub error: Option<LibraryError>,
    pub name: jq_library::Text,
    pub description: jq_library::Text,
    pub author: String,
    pub homepage: String,
    pub revision: u32,
    pub presets: usize,
    pub languages: Vec<String>,
    pub enabled: bool,
    /// The one in use among files with the same id (the newest revision,
    /// the installed one of equal ones).
    pub active: bool,
    /// One of the operator's own libraries (see [`Prefs::own`]).
    pub own: bool,
}

/// A library or preset just made, and the libraries as they are now.
#[derive(Clone, Debug, Serialize)]
pub struct Made {
    pub id: String,
    pub view: LibrariesView,
}

#[derive(Clone, Debug, Serialize)]
pub struct LibrariesView {
    pub libraries: Vec<LibrarySummary>,
    pub prefs: Prefs,
    /// Where installed libraries go (`None`: no config folder).
    pub folder: Option<PathBuf>,
}

/// How a library file compares with what is installed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Comparison {
    New,
    Newer,
    Same,
    Older,
}

#[derive(Clone, Debug, Serialize)]
pub struct Inspection {
    pub library: Library,
    pub comparison: Comparison,
    /// Revision of the one in use with the same id.
    pub installed: Option<u32>,
}

#[derive(Default)]
struct Store {
    entries: Vec<Entry>,
    prefs: Prefs,
}

pub struct Libraries {
    /// Installed libraries and the preferences; `None` = none can be installed.
    dir: Option<PathBuf>,
    store: RwLock<Store>,
    writer: Option<Writer>,
    app: Option<AppHandle>,
}

impl Libraries {
    /// Reads the bundled libraries and those installed in `dir`.
    pub fn load(dir: Option<PathBuf>, writer: Option<Writer>, app: Option<AppHandle>) -> Self {
        let libraries = Self { dir, store: RwLock::default(), writer, app };
        let prefs =
            libraries.dir.as_ref().and_then(|dir| read_prefs(&dir.join(PREFS_FILE))).unwrap_or_default();
        libraries.rescan_with(prefs);
        libraries
    }

    /// Only the bundled libraries, nothing saved (tests).
    #[cfg(test)]
    pub fn bundled() -> Self {
        Self::load(None, None, None)
    }

    /// No libraries at all, not even the bundled ones (tests: a machine
    /// without the library a show's cues came from).
    #[cfg(test)]
    pub fn none() -> Self {
        Self { dir: None, store: RwLock::default(), writer: None, app: None }
    }

    fn read(&self) -> std::sync::RwLockReadGuard<'_, Store> {
        self.store.read().unwrap_or_else(|e| e.into_inner())
    }

    fn write(&self) -> std::sync::RwLockWriteGuard<'_, Store> {
        self.store.write().unwrap_or_else(|e| e.into_inner())
    }

    fn rescan_with(&self, prefs: Prefs) {
        let mut entries: Vec<Entry> = BUNDLED
            .iter()
            .map(|(name, bytes)| Entry {
                source: Source::Bundled,
                path: PathBuf::from(name),
                library: jq_library::parse(bytes).map(Arc::new),
            })
            .collect();
        if let Some(dir) = &self.dir
            && let Ok(list) = std::fs::read_dir(dir)
        {
            let mut files: Vec<PathBuf> = list
                .flatten()
                .map(|item| item.path())
                .filter(|path| path.extension().is_some_and(|ext| ext == jq_library::EXTENSION))
                .collect();
            files.sort();
            entries.extend(files.into_iter().map(|path| Entry {
                source: Source::Installed,
                library: read_file(&path).map(Arc::new),
                path,
            }));
        }
        let mut store = self.write();
        store.entries = entries;
        store.prefs = prefs;
    }

    /// Reads the folder again (a file was copied in by hand).
    pub fn rescan(&self) {
        let prefs = self.read().prefs.clone();
        self.rescan_with(prefs);
        self.changed();
    }

    /// The library in use with this id, enabled or not.
    pub fn library(&self, id: Uuid) -> Option<Arc<Library>> {
        let store = self.read();
        active(&store.entries, id).and_then(|entry| entry.library.clone().ok())
    }

    pub fn view(&self) -> LibrariesView {
        let store = self.read();
        let libraries = store
            .entries
            .iter()
            .map(|entry| {
                let file = entry
                    .path
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default();
                match &entry.library {
                    Ok(lib) => LibrarySummary {
                        id: Some(lib.id),
                        source: entry.source,
                        file,
                        error: None,
                        name: lib.name.clone(),
                        description: lib.description.clone(),
                        author: lib.author.clone(),
                        homepage: lib.homepage.clone(),
                        revision: lib.revision,
                        presets: lib.presets.len(),
                        languages: lib.languages(),
                        enabled: !store.prefs.disabled.contains(&lib.id),
                        active: active(&store.entries, lib.id)
                            .is_some_and(|winner| std::ptr::eq(winner, entry)),
                        own: entry.source == Source::Installed && store.prefs.own.contains(&lib.id),
                    },
                    Err(error) => LibrarySummary {
                        id: None,
                        source: entry.source,
                        file,
                        error: Some(error.clone()),
                        name: Default::default(),
                        description: Default::default(),
                        author: String::new(),
                        homepage: String::new(),
                        revision: 0,
                        presets: 0,
                        languages: Vec::new(),
                        enabled: false,
                        active: false,
                        own: false,
                    },
                }
            })
            .collect();
        LibrariesView { libraries, prefs: store.prefs.clone(), folder: self.dir.clone() }
    }

    /// Reads a library file and compares it with what is installed.
    pub fn inspect(&self, path: &Path) -> Result<Inspection, Error> {
        let library = read_file(path).map_err(|error| file_error(path, error))?;
        let installed = self.library(library.id).map(|lib| lib.revision);
        let comparison = match installed {
            None => Comparison::New,
            Some(revision) if library.revision > revision => Comparison::Newer,
            Some(revision) if library.revision == revision => Comparison::Same,
            Some(_) => Comparison::Older,
        };
        Ok(Inspection { library, comparison, installed })
    }

    /// Copies a library file into the folder as `<id>.jqlibrary`, replacing
    /// an installed one with the same id.
    pub fn install(&self, path: &Path) -> Result<(), Error> {
        let dir = self.dir.as_ref().ok_or(AppError::NoLibraryFolder)?;
        let bytes = read_bytes(path).map_err(|error| file_error(path, error))?;
        let library = jq_library::parse(&bytes).map_err(|error| file_error(path, error))?;
        let io =
            |e: std::io::Error| AppError::LibraryIo { path: dir.display().to_string(), error: e.to_string() };
        std::fs::create_dir_all(dir).map_err(io)?;
        let target = dir.join(format!("{}.{}", library.id, jq_library::EXTENSION));
        // Other files with this id (copied in by hand) would compete with it.
        for entry in self.read().entries.iter() {
            if entry.source == Source::Installed
                && entry.path != target
                && entry.library.as_ref().is_ok_and(|other| other.id == library.id)
            {
                std::fs::remove_file(&entry.path).map_err(io)?;
            }
        }
        jq_show::write_atomic(&target, &bytes).map_err(io)?;
        let mut prefs = self.read().prefs.clone();
        prefs.disabled.retain(|id| *id != library.id);
        self.rescan_with(prefs);
        self.save_prefs();
        self.changed();
        Ok(())
    }

    /// Removes the installed files of library `id`; a bundled one cannot be.
    pub fn remove(&self, id: Uuid) -> Result<(), Error> {
        let files: Vec<PathBuf> = self
            .read()
            .entries
            .iter()
            .filter(|entry| {
                entry.source == Source::Installed && entry.library.as_ref().is_ok_and(|lib| lib.id == id)
            })
            .map(|entry| entry.path.clone())
            .collect();
        if files.is_empty() {
            return Err(if self.library(id).is_some() {
                AppError::LibraryBuiltIn
            } else {
                AppError::LibraryNotFound
            }
            .into());
        }
        for file in files {
            std::fs::remove_file(&file).map_err(|e| AppError::LibraryIo {
                path: file.display().to_string(),
                error: e.to_string(),
            })?;
        }
        self.write().prefs.own.retain(|own| *own != id);
        self.save_prefs();
        self.rescan();
        Ok(())
    }

    /// A new, empty library of the operator's own; returns its id.
    pub fn create(&self, name: Text, author: String) -> Result<Uuid, Error> {
        let library = jq_library::new_library(name, author);
        jq_library::validate(&library).map_err(|error| AppError::Preset { error })?;
        self.write_own(&library)?;
        Ok(library.id)
    }

    /// A copy of library `id` as one of the operator's own, to change.
    pub fn duplicate(&self, id: Uuid, name: Text) -> Result<Uuid, Error> {
        let library = self.library(id).ok_or(AppError::LibraryNotFound)?;
        let copy = jq_library::copy_library(&library, name);
        jq_library::validate(&copy).map_err(|error| AppError::Preset { error })?;
        self.write_own(&copy)?;
        Ok(copy.id)
    }

    /// Stores an edited library of the operator's own; the revisions of what
    /// changed go up (see [`jq_library::raise_revisions`]).
    pub fn save(&self, mut library: Library) -> Result<(), Error> {
        let old = self.own(library.id)?;
        library.format = jq_library::FORMAT.into();
        library.version = jq_library::VERSION;
        jq_library::raise_revisions(&old, &mut library);
        jq_library::validate(&library).map_err(|error| AppError::Preset { error })?;
        self.write_own(&library)
    }

    /// Adds `cue` (or replaces a preset with it) to the operator's library
    /// `id` as the preset `draft` describes.
    pub fn save_preset(
        &self,
        id: Uuid,
        cue: &Cue,
        devices: &[NetDevice],
        draft: PresetDraft,
    ) -> Result<SavedPreset, Error> {
        let mut library = (*self.own(id)?).clone();
        let saved =
            jq_library::add_preset_from_cue(&mut library, cue, devices, draft, jq_i18n::language().code())
                .map_err(|error| AppError::Preset { error })?;
        self.write_own(&library)?;
        Ok(saved)
    }

    /// Writes library `id` (any, bundled too) to `path`, for others to install.
    pub fn export(&self, id: Uuid, path: &Path) -> Result<(), Error> {
        let library = self.library(id).ok_or(AppError::LibraryNotFound)?;
        let mut path = path.to_path_buf();
        if path.extension().is_none_or(|ext| ext != jq_library::EXTENSION) {
            path.as_mut_os_string().push(format!(".{}", jq_library::EXTENSION));
        }
        jq_show::write_atomic(&path, &library_json(&library)).map_err(|e| {
            AppError::LibraryIo { path: path.display().to_string(), error: e.to_string() }.into()
        })
    }

    /// The operator's own library `id`.
    fn own(&self, id: Uuid) -> Result<Arc<Library>, Error> {
        let library = self.library(id).ok_or(AppError::LibraryNotFound)?;
        if !self
            .view()
            .libraries
            .iter()
            .any(|summary| summary.id == Some(id) && summary.active && summary.own)
        {
            return Err(AppError::LibraryNotOwn.into());
        }
        Ok(library)
    }

    /// Writes one of the operator's own libraries into the folder as
    /// `<id>.jqlibrary` and reads the folder again.
    fn write_own(&self, library: &Library) -> Result<(), Error> {
        let dir = self.dir.as_ref().ok_or(AppError::NoLibraryFolder)?;
        let io =
            |e: std::io::Error| AppError::LibraryIo { path: dir.display().to_string(), error: e.to_string() };
        std::fs::create_dir_all(dir).map_err(io)?;
        let target = dir.join(format!("{}.{}", library.id, jq_library::EXTENSION));
        jq_show::write_atomic(&target, &library_json(library)).map_err(io)?;
        let mut prefs = self.read().prefs.clone();
        if !prefs.own.contains(&library.id) {
            prefs.own.push(library.id);
        }
        self.rescan_with(prefs);
        self.save_prefs();
        self.changed();
        Ok(())
    }

    /// Removes an installed file that cannot be read.
    pub fn remove_file(&self, file: &str) -> Result<(), Error> {
        let path = self
            .read()
            .entries
            .iter()
            .find(|entry| {
                entry.source == Source::Installed && entry.path.file_name().is_some_and(|name| name == file)
            })
            .map(|entry| entry.path.clone())
            .ok_or(AppError::LibraryNotFound)?;
        std::fs::remove_file(&path)
            .map_err(|e| AppError::LibraryIo { path: path.display().to_string(), error: e.to_string() })?;
        self.rescan();
        Ok(())
    }

    pub fn set_enabled(&self, id: Uuid, enabled: bool) {
        self.change_prefs(|prefs| {
            prefs.disabled.retain(|disabled| *disabled != id);
            if !enabled {
                prefs.disabled.push(id);
            }
        });
    }

    pub fn set_favorite(&self, key: PresetKey, favorite: bool) {
        self.change_prefs(|prefs| {
            prefs.favorites.retain(|favorite| *favorite != key);
            if favorite {
                prefs.favorites.push(key);
            }
        });
    }

    /// Puts a preset first among the recently used.
    pub fn used(&self, key: PresetKey) {
        self.change_prefs(|prefs| {
            prefs.recent.retain(|recent| *recent != key);
            prefs.recent.insert(0, key);
            prefs.recent.truncate(RECENT_MAX);
        });
    }

    fn change_prefs(&self, change: impl FnOnce(&mut Prefs)) {
        change(&mut self.write().prefs);
        self.save_prefs();
        self.changed();
    }

    fn save_prefs(&self) {
        let (Some(dir), Some(writer)) = (&self.dir, &self.writer) else {
            return;
        };
        let path = dir.join(PREFS_FILE);
        let prefs = self.read().prefs.clone();
        let key = Key::new(path.clone(), "libraries");
        writer.submit(Some(key), move || {
            let text = serde_json::to_vec_pretty(&prefs).expect("prefs serialize");
            if let Some(dir) = path.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            jq_show::write_atomic(&path, &text).map_err(|e| jq_core::Notice::SettingsNotSaved {
                error: format!("{}: {e}", path.display()).into(),
            })
        });
    }

    fn changed(&self) {
        if let Some(app) = &self.app {
            let _ = app.emit(EVENT_LIBRARIES, self.view());
        }
    }
}

/// Among the readable files with library `id`: the newest revision, the
/// installed one of equal ones.
fn active(entries: &[Entry], id: Uuid) -> Option<&Entry> {
    entries.iter().filter(|entry| entry.library.as_ref().is_ok_and(|lib| lib.id == id)).max_by_key(|entry| {
        (entry.library.as_ref().map_or(0, |lib| lib.revision), entry.source == Source::Installed)
    })
}

fn read_bytes(path: &Path) -> Result<Vec<u8>, LibraryError> {
    let size = std::fs::metadata(path).map_err(|e| LibraryError::Invalid { error: e.to_string() })?.len();
    if size > jq_library::MAX_FILE_SIZE {
        return Err(LibraryError::TooLarge { max: jq_library::MAX_FILE_SIZE });
    }
    std::fs::read(path).map_err(|e| LibraryError::Invalid { error: e.to_string() })
}

fn read_file(path: &Path) -> Result<Library, LibraryError> {
    jq_library::parse(&read_bytes(path)?)
}

/// A library as its file has it: fields left empty are left out (the UI
/// gets every field).
fn library_json(library: &Library) -> Vec<u8> {
    fn tidy(map: &mut serde_json::Map<String, serde_json::Value>, keys: &[&str]) {
        let empty = |value: &serde_json::Value| match value {
            serde_json::Value::Null => true,
            serde_json::Value::String(text) => text.is_empty(),
            serde_json::Value::Array(items) => items.is_empty(),
            serde_json::Value::Object(fields) => fields.is_empty(),
            _ => false,
        };
        map.retain(|key, value| !(keys.contains(&key.as_str()) && empty(value)));
    }
    let mut value = serde_json::to_value(library).expect("library serializes");
    if let serde_json::Value::Object(map) = &mut value {
        tidy(map, &["description", "author", "homepage", "min_app", "devices", "categories"]);
        if let Some(serde_json::Value::Array(presets)) = map.get_mut("presets") {
            for preset in presets {
                if let serde_json::Value::Object(fields) = preset {
                    tidy(fields, &["category", "description", "keywords", "params"]);
                }
            }
        }
    }
    let mut json = serde_json::to_vec_pretty(&value).expect("library serializes");
    json.push(b'\n');
    json
}

fn read_prefs(path: &Path) -> Option<Prefs> {
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

fn file_error(path: &Path, error: LibraryError) -> Error {
    AppError::LibraryFile { path: path.display().to_string(), error }.into()
}

pub type Shared = Arc<Libraries>;

#[tauri::command]
pub fn libraries(libraries: State<'_, Shared>) -> LibrariesView {
    libraries.view()
}

/// A library with all its texts (the UI picks the language).
#[tauri::command]
pub fn library(libraries: State<'_, Shared>, id: Uuid) -> Result<Library, Error> {
    libraries.library(id).map(|lib| (*lib).clone()).ok_or_else(|| AppError::LibraryNotFound.into())
}

/// Several libraries at once, keyed by id; unknown ids are left out.
#[tauri::command]
pub fn library_presets(libraries: State<'_, Shared>, ids: Vec<Uuid>) -> BTreeMap<Uuid, Library> {
    ids.into_iter().filter_map(|id| Some((id, (*libraries.library(id)?).clone()))).collect()
}

#[tauri::command]
pub async fn inspect_library(libraries: State<'_, Shared>, path: PathBuf) -> Result<Inspection, Error> {
    let libraries = libraries.inner().clone();
    tauri::async_runtime::spawn_blocking(move || libraries.inspect(&path))
        .await
        .map_err(|e| Error::from(e.to_string()))?
}

#[tauri::command]
pub async fn install_library(libraries: State<'_, Shared>, path: PathBuf) -> Result<LibrariesView, Error> {
    let libraries = libraries.inner().clone();
    tauri::async_runtime::spawn_blocking(move || libraries.install(&path).map(|()| libraries.view()))
        .await
        .map_err(|e| Error::from(e.to_string()))?
}

#[tauri::command]
pub fn remove_library(libraries: State<'_, Shared>, id: Uuid) -> Result<LibrariesView, Error> {
    libraries.remove(id).map(|()| libraries.view())
}

#[tauri::command]
pub fn remove_library_file(libraries: State<'_, Shared>, file: String) -> Result<LibrariesView, Error> {
    libraries.remove_file(&file).map(|()| libraries.view())
}

#[tauri::command]
pub fn rescan_libraries(libraries: State<'_, Shared>) -> LibrariesView {
    libraries.rescan();
    libraries.view()
}

#[tauri::command]
pub fn set_library_enabled(libraries: State<'_, Shared>, id: Uuid, enabled: bool) -> LibrariesView {
    libraries.set_enabled(id, enabled);
    libraries.view()
}

#[tauri::command]
pub fn set_preset_favorite(
    libraries: State<'_, Shared>,
    library: Uuid,
    preset: String,
    favorite: bool,
) -> LibrariesView {
    libraries.set_favorite(PresetKey { library, preset }, favorite);
    libraries.view()
}

#[tauri::command]
pub fn create_library(libraries: State<'_, Shared>, name: Text, author: String) -> Result<Made, Error> {
    let id = libraries.create(name, author)?;
    Ok(Made { id: id.to_string(), view: libraries.view() })
}

#[tauri::command]
pub fn duplicate_library(libraries: State<'_, Shared>, id: Uuid, name: Text) -> Result<Made, Error> {
    let id = libraries.duplicate(id, name)?;
    Ok(Made { id: id.to_string(), view: libraries.view() })
}

#[tauri::command]
pub fn save_library(libraries: State<'_, Shared>, library: Library) -> Result<LibrariesView, Error> {
    libraries.save(library).map(|()| libraries.view())
}

#[tauri::command]
pub async fn export_library(libraries: State<'_, Shared>, id: Uuid, path: PathBuf) -> Result<(), Error> {
    let libraries = libraries.inner().clone();
    tauri::async_runtime::spawn_blocking(move || libraries.export(id, &path))
        .await
        .map_err(|e| Error::from(e.to_string()))?
}

#[tauri::command]
pub async fn open_library_folder(libraries: State<'_, Shared>) -> Result<(), Error> {
    let dir = libraries.dir.clone().ok_or(AppError::NoLibraryFolder)?;
    tauri::async_runtime::spawn_blocking(move || {
        std::fs::create_dir_all(&dir)
            .map_err(|e| AppError::LibraryIo { path: dir.display().to_string(), error: e.to_string() })?;
        crate::media::open_folder(&dir)
    })
    .await
    .map_err(|e| Error::from(e.to_string()))?
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tempdir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("jq-libraries-{name}-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn file(dir: &Path, name: &str, revision: u32, preset_title: &str) -> PathBuf {
        let mut lib: serde_json::Value = serde_json::from_slice(BUNDLED[0].1).unwrap();
        lib["revision"] = revision.into();
        lib["presets"][0]["title"]["en"] = preset_title.into();
        let path = dir.join(name);
        std::fs::write(&path, serde_json::to_vec(&lib).unwrap()).unwrap();
        path
    }

    #[test]
    fn bundled_libraries_load() {
        let libraries = Libraries::bundled();
        let view = libraries.view();
        assert_eq!(view.libraries.len(), BUNDLED.len());
        assert!(
            view.libraries.iter().all(|summary| summary.error.is_none() && summary.active && summary.enabled)
        );
    }

    #[test]
    fn the_newest_revision_is_used_and_installing_replaces() {
        let (dir, downloads) = (tempdir("dir"), tempdir("downloads"));
        let libraries = Libraries::load(Some(dir.clone()), None, None);
        let x32 = libraries.view().libraries[0].id.unwrap();
        let newer = file(&downloads, "x32-new.jqlibrary", 2, "Newer");
        let inspected = libraries.inspect(&newer).unwrap();
        assert_eq!((inspected.comparison, inspected.installed), (Comparison::Newer, Some(1)));
        libraries.install(&newer).unwrap();
        assert_eq!(libraries.library(x32).unwrap().presets[0].title.get("en"), "Newer");
        assert!(dir.join(format!("{x32}.jqlibrary")).is_file());
        // An older installed file loses against the bundled one.
        let older = file(&downloads, "x32-old.jqlibrary", 0, "Older");
        assert_eq!(libraries.inspect(&older).unwrap().comparison, Comparison::Older);
        libraries.install(&older).unwrap();
        assert_eq!(libraries.library(x32).unwrap().revision, 1);
        let view = libraries.view();
        assert_eq!(view.libraries.iter().filter(|summary| summary.id == Some(x32)).count(), 2);
        assert_eq!(
            view.libraries.iter().filter(|summary| summary.id == Some(x32) && summary.active).count(),
            1
        );
        // Removing it leaves the bundled one.
        libraries.remove(x32).unwrap();
        assert_eq!(libraries.view().libraries.len(), BUNDLED.len());
        assert!(matches!(libraries.remove(x32), Err(Error::App(AppError::LibraryBuiltIn))));
    }

    #[test]
    fn broken_files_are_listed_and_refused() {
        let dir = tempdir("broken");
        std::fs::write(dir.join("bad.jqlibrary"), b"{ nope").unwrap();
        let libraries = Libraries::load(Some(dir.clone()), None, None);
        let view = libraries.view();
        let bad = view.libraries.iter().find(|summary| summary.file == "bad.jqlibrary").unwrap();
        assert!(matches!(bad.error, Some(LibraryError::Invalid { .. })));
        assert!(matches!(
            libraries.inspect(&dir.join("bad.jqlibrary")),
            Err(Error::App(AppError::LibraryFile { .. }))
        ));
        libraries.remove_file("bad.jqlibrary").unwrap();
        assert_eq!(libraries.view().libraries.len(), BUNDLED.len());
    }

    #[test]
    fn own_libraries_are_made_edited_and_exported() {
        let dir = tempdir("own");
        let libraries = Libraries::load(Some(dir.clone()), None, None);
        let name = |text: &str| Text(BTreeMap::from([("en".to_string(), text.to_string())]));
        let id = libraries.create(name("Mine"), "Op".into()).unwrap();
        let summary =
            |id| libraries.view().libraries.into_iter().find(|summary| summary.id == Some(id)).unwrap();
        assert!(summary(id).own);
        // Saving a cue as a preset, then editing its title: its revision goes up.
        let cue = Cue::new(jq_show::CueKind::Wait(jq_show::WaitCue { duration: 2.0 }));
        let draft = PresetDraft {
            replace: None,
            category: None,
            new_category: None,
            title: name("Pause"),
            description: Text::default(),
            keywords: BTreeMap::new(),
            params: Vec::new(),
        };
        let saved = libraries.save_preset(id, &cue, &[], draft).unwrap();
        let mut edited = (*libraries.library(id).unwrap()).clone();
        edited.presets[0].title = name("Short pause");
        libraries.save(edited).unwrap();
        let stored = libraries.library(id).unwrap();
        assert_eq!((stored.revision, stored.preset(&saved.preset).unwrap().revision), (3, 2));
        // Read back from the folder, as on the next start.
        let again = Libraries::load(Some(dir.clone()), None, None);
        assert_eq!(*again.library(id).unwrap(), *stored);
        // Others' libraries are copied to be changed, never changed in place.
        let x32 = libraries
            .view()
            .libraries
            .iter()
            .find(|summary| summary.source == Source::Bundled)
            .unwrap()
            .id
            .unwrap();
        assert!(matches!(
            libraries.save((*libraries.library(x32).unwrap()).clone()),
            Err(Error::App(AppError::LibraryNotOwn))
        ));
        let copy = libraries.duplicate(x32, name("My X32")).unwrap();
        assert!(summary(copy).own && copy != x32);
        // Exported as a file that installs elsewhere.
        let export = dir.join("export/mine");
        std::fs::create_dir_all(export.parent().unwrap()).unwrap();
        libraries.export(id, &export).unwrap();
        let file = export.with_extension("jqlibrary");
        assert_eq!(libraries.inspect(&file).unwrap().comparison, Comparison::Same);
        libraries.remove(id).unwrap();
        assert!(!libraries.view().prefs.own.contains(&id));
    }

    #[test]
    fn prefs_keep_recent_presets_first() {
        let libraries = Libraries::bundled();
        let key = |preset: &str| PresetKey { library: Uuid::nil(), preset: preset.into() };
        for preset in ["a", "b", "a"] {
            libraries.used(key(preset));
        }
        assert_eq!(libraries.view().prefs.recent, vec![key("a"), key("b")]);
        libraries.set_favorite(key("b"), true);
        libraries.set_enabled(Uuid::nil(), false);
        let prefs = libraries.view().prefs;
        assert_eq!((prefs.favorites, prefs.disabled), (vec![key("b")], vec![Uuid::nil()]));
    }
}
