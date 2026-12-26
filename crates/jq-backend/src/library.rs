//! Cue libraries (`.jqlibrary`, see `jq-library`): the bundled ones, built
//! into the program, and those the operator installed, copied into the
//! `libraries` folder in the app's config folder. What the operator chose
//! about them (disabled, favorites, recently used) is in `libraries.json`
//! there, apart from the show settings, so it works without a show open.
//!
//! Shows never depend on a library: a cue made from a preset holds all of
//! its data. Libraries are only read to insert, reset and update cues, and
//! to bring effects that follow a preset up to date (`session/follow.rs`).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};

use jq_core::command::{LibraryChain, LibraryCurve};
use jq_core::error::{AppError, Error};
use jq_library::{Library, LibraryError, PresetDraft, SavedPreset, Text};
use jq_show::paths::{has_extension, real_or_given};
use jq_show::{ChainRef, Cue, CurveRef, Effect, FadeCurve, NetDevice};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::writer::{Key, Writer};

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
    /// The one of them a curve or a chain of effects was stored in last.
    pub curve_library: Option<Uuid>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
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
#[derive(Clone, Debug)]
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
    /// Curves for fades.
    pub curves: usize,
    /// Chains of effects.
    pub chains: usize,
    pub languages: Vec<String>,
    pub enabled: bool,
    /// The one in use among files with the same id (the newest revision,
    /// the installed one of equal ones).
    pub active: bool,
    /// One of the operator's own libraries (see [`Prefs::own`]).
    pub own: bool,
}

#[derive(Clone, Debug)]
pub struct LibrariesView {
    pub libraries: Vec<LibrarySummary>,
    pub prefs: Prefs,
    /// Where installed libraries go (`None`: no config folder).
    pub folder: Option<PathBuf>,
}

/// How a library file compares with what is installed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Comparison {
    New,
    Newer,
    Same,
    Older,
}

#[derive(Clone, Debug)]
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
    /// Counts how often the libraries were read (see [`Libraries::reading`]).
    readings: AtomicU64,
    writer: Option<Writer>,
    on_change: Option<OnChange>,
}

/// Told the new view whenever the libraries or their preferences change.
pub type OnChange = Box<dyn Fn(LibrariesView) + Send + Sync>;

impl Libraries {
    /// Reads the bundled libraries and those installed in `dir`.
    pub fn load(dir: Option<PathBuf>, writer: Option<Writer>, on_change: Option<OnChange>) -> Self {
        let prefs =
            dir.as_ref().map(|dir| jq_show::files::read_json(&dir.join(PREFS_FILE))).unwrap_or_default();
        let store = RwLock::new(Store { entries: Vec::new(), prefs });
        let libraries = Self { dir, store, readings: AtomicU64::new(0), writer, on_change };
        libraries.reread();
        libraries
    }

    /// The folder installed libraries are copied to; `None` = none can be installed.
    pub fn dir(&self) -> Option<&Path> {
        self.dir.as_deref()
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
        Self {
            dir: None,
            store: RwLock::default(),
            readings: AtomicU64::new(0),
            writer: None,
            on_change: None,
        }
    }

    fn read(&self) -> std::sync::RwLockReadGuard<'_, Store> {
        self.store.read().unwrap_or_else(|e| e.into_inner())
    }

    fn write(&self) -> std::sync::RwLockWriteGuard<'_, Store> {
        self.store.write().unwrap_or_else(|e| e.into_inner())
    }

    /// Reads the libraries again; the preferences stay as they are.
    fn reread(&self) {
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
                .filter(|path| has_extension(path, jq_library::EXTENSION))
                .collect();
            files.sort();
            entries.extend(files.into_iter().map(|path| Entry {
                source: Source::Installed,
                library: read_file(&path).map(Arc::new),
                path,
            }));
        }
        self.write().entries = entries;
        self.readings.fetch_add(1, Ordering::Release);
    }

    /// Another number each time what is in the libraries may have changed.
    pub fn reading(&self) -> u64 {
        self.readings.load(Ordering::Acquire)
    }

    /// Reads the folder again (a file was copied in by hand).
    pub fn rescan(&self) {
        self.reread();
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
                        curves: lib.curves.len(),
                        chains: lib.chains.len(),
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
                        curves: 0,
                        chains: 0,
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
        let target = library_file(dir, library.id);
        // Other files with this id (copied in by hand) would compete with it; they go once it is there.
        let others: Vec<PathBuf> = (self.read().entries.iter())
            .filter(|entry| {
                entry.source == Source::Installed
                    && entry.path != target
                    && entry.library.as_ref().is_ok_and(|other| other.id == library.id)
            })
            .map(|entry| entry.path.clone())
            .collect();
        self.write_file(library.id, &bytes)?;
        // (Not the new one under another spelling, where case makes no difference.)
        let written = real_or_given(&target);
        for file in others.iter().filter(|file| real_or_given(file) != written) {
            std::fs::remove_file(file).map_err(|e| io_error(file, &e))?;
        }
        if !others.is_empty() {
            self.rescan();
        }
        self.change_prefs(|prefs| prefs.disabled.retain(|id| *id != library.id));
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
            std::fs::remove_file(&file).map_err(|e| io_error(&file, &e))?;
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

    /// The curves of all libraries in use, library by library, by the names they have in the program's language.
    pub fn curves(&self) -> Vec<LibraryCurve> {
        self.of_each(|lib, library, lang| {
            let curve = |preset| LibraryCurve { library: library.into(), curve: noted(preset, lib.id, lang) };
            lib.curves.iter().map(curve).collect()
        })
    }

    /// The chains of effects of all libraries in use, as [`Libraries::curves`].
    pub fn chains(&self) -> Vec<LibraryChain> {
        self.of_each(|lib, library, lang| {
            let chain = |preset: &jq_library::ChainPreset| LibraryChain {
                library: library.into(),
                chain: preset.noted(lib.id, lang),
            };
            lib.chains.iter().map(chain).collect()
        })
    }

    /// What `read` finds in each library in use, given its name and the program's language too.
    fn of_each<T>(&self, read: impl Fn(&Library, &str, &str) -> Vec<T>) -> Vec<T> {
        let lang = jq_i18n::language().code();
        let store = self.read();
        let used = store.entries.iter().filter(|entry| {
            let library = entry.library.as_ref().ok();
            library.is_some_and(|lib| {
                !store.prefs.disabled.contains(&lib.id)
                    && active(&store.entries, lib.id).is_some_and(|winner| std::ptr::eq(winner, *entry))
            })
        });
        let used = used.filter_map(|entry| entry.library.as_ref().ok());
        used.flat_map(|lib| read(lib, lib.name.get(lang), lang)).collect()
    }

    /// The curve `from` names as its library has it now; `None` if there is no such library or curve (any more).
    pub fn curve(&self, from: &CurveRef) -> Option<FadeCurve> {
        let library = self.library(from.library)?;
        library.curve(&from.preset).map(|preset| noted(preset, library.id, jq_i18n::language().code()))
    }

    /// The chain `from` names as its library has it now, in use or not; `None` if there is no such library or chain (any
    /// more), or nothing is in it.
    pub fn chain(&self, from: &ChainRef) -> Option<ChainRef> {
        let library = self.library(from.library)?;
        let preset = library.chain(&from.preset).filter(|preset| !preset.effects.is_empty())?;
        Some(preset.noted(library.id, jq_i18n::language().code()))
    }

    /// Adds `curve` as `name` to the operator's library `id`, or replaces the one of this name there; returns it with the
    /// note of where it is.
    pub fn save_curve(&self, id: Uuid, name: &str, curve: FadeCurve) -> Result<FadeCurve, Error> {
        let mut library = (*self.own(id)?).clone();
        let preset = jq_library::add_curve(&mut library, name, curve.clone(), jq_i18n::language().code())
            .map_err(|error| AppError::Preset { error })?;
        self.write().prefs.curve_library = Some(id);
        self.write_own(&library)?;
        let preset = CurveRef { library: id, preset, name: name.trim().to_owned() };
        Ok(FadeCurve { preset: Some(preset), ..curve })
    }

    /// Takes the curve `from` names out of its library, one of the operator's own.
    pub fn remove_curve(&self, from: &CurveRef) -> Result<(), Error> {
        let mut library = (*self.own(from.library)?).clone();
        if jq_library::remove_curve(&mut library, &from.preset) {
            self.write_own(&library)?;
        }
        Ok(())
    }

    /// Adds the chain `effects` as `name` to the operator's library `id`, or replaces the one of this name there; returns
    /// it as a cue or bus takes it.
    pub fn save_chain(&self, id: Uuid, name: &str, effects: &[Effect]) -> Result<ChainRef, Error> {
        let mut library = (*self.own(id)?).clone();
        let lang = jq_i18n::language().code();
        let preset = jq_library::add_chain(&mut library, name, effects, lang)
            .map_err(|error| AppError::Preset { error })?;
        self.write().prefs.curve_library = Some(id);
        self.write_own(&library)?;
        let stored = library.chain(&preset).map(|preset| preset.noted(id, lang));
        Ok(stored.ok_or(AppError::PresetNotFound)?)
    }

    /// Puts `effects` in place of those of the chain `from` names, in one of the operator's own libraries.
    pub fn replace_chain(&self, from: &ChainRef, effects: &[Effect]) -> Result<(), Error> {
        let mut library = (*self.own(from.library)?).clone();
        if !jq_library::replace_chain(&mut library, &from.preset, effects) {
            return Err(AppError::PresetNotFound.into());
        }
        self.write_own(&library)
    }

    /// Writes library `id` (any, bundled too) to `path`, for others to install.
    pub fn export(&self, id: Uuid, path: &Path) -> Result<(), Error> {
        let library = self.library(id).ok_or(AppError::LibraryNotFound)?;
        let mut path = path.to_path_buf();
        if !has_extension(&path, jq_library::EXTENSION) {
            path.as_mut_os_string().push(format!(".{}", jq_library::EXTENSION));
        }
        jq_show::files::write_atomic(&path, &library_json(&library)).map_err(|e| io_error(&path, &e).into())
    }

    /// The operator's own library `id`.
    fn own(&self, id: Uuid) -> Result<Arc<Library>, Error> {
        let library = self.library(id).ok_or(AppError::LibraryNotFound)?;
        if self.is_own(id) { Ok(library) } else { Err(AppError::LibraryNotOwn.into()) }
    }

    /// Whether the library `id` is one of the operator's own, which can be changed.
    pub fn is_own(&self, id: Uuid) -> bool {
        let store = self.read();
        store.prefs.own.contains(&id)
            && active(&store.entries, id).is_some_and(|entry| entry.source == Source::Installed)
    }

    /// Writes the library `id` into the folder, which is made if it is missing, and reads the folder again.
    fn write_file(&self, id: Uuid, bytes: &[u8]) -> Result<(), Error> {
        let dir = self.dir.as_ref().ok_or(AppError::NoLibraryFolder)?;
        std::fs::create_dir_all(dir)
            .and_then(|()| jq_show::files::write_atomic(&library_file(dir, id), bytes))
            .map_err(|e| io_error(dir, &e))?;
        self.reread();
        Ok(())
    }

    /// Writes one of the operator's own libraries into the folder as
    /// `<id>.jqlibrary` and reads the folder again.
    fn write_own(&self, library: &Library) -> Result<(), Error> {
        self.write_file(library.id, &library_json(library))?;
        self.change_prefs(|prefs| {
            if !prefs.own.contains(&library.id) {
                prefs.own.push(library.id);
            }
        });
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
        std::fs::remove_file(&path).map_err(|e| io_error(&path, &e))?;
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

    /// Takes a preset off the recently used ones.
    pub fn forget_recent(&self, key: &PresetKey) {
        self.change_prefs(|prefs| prefs.recent.retain(|recent| recent != key));
    }

    /// Empties the recently used presets.
    pub fn clear_recent(&self) {
        self.change_prefs(|prefs| prefs.recent.clear());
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
            jq_show::files::write_json(&path, &prefs)
                .map_err(|e| jq_core::Notice::SettingsNotSaved { error: e.into() })
        });
    }

    fn changed(&self) {
        if let Some(on_change) = &self.on_change {
            on_change(self.view());
        }
    }
}

/// The curve of `preset`, with the note that it is from `library`.
fn noted(preset: &jq_library::CurvePreset, library: Uuid, lang: &str) -> FadeCurve {
    let name = preset.name.get(lang).to_owned();
    let from = CurveRef { library, preset: preset.id.clone(), name };
    FadeCurve { preset: Some(from), ..preset.curve.clone() }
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
/// gets every field), and the version is the lowest that holds it all.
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
        map.insert("version".into(), jq_library::needed_version(library).into());
        tidy(map, &["description", "author", "homepage", "devices", "categories"]);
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

/// Where the library `id` is in the folder `dir`.
fn library_file(dir: &Path, id: Uuid) -> PathBuf {
    dir.join(format!("{id}.{}", jq_library::EXTENSION))
}

/// `path`, a library's file or the folder of them, could not be written or removed.
fn io_error(path: &Path, error: &std::io::Error) -> AppError {
    AppError::LibraryIo { path: path.display().to_string(), error: error.to_string() }
}

fn file_error(path: &Path, error: LibraryError) -> Error {
    AppError::LibraryFile { path: path.display().to_string(), error }.into()
}

pub type Shared = Arc<Libraries>;

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use jq_show::{EffectKind, EffectType};

    use super::*;
    use crate::testing::tempdir;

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
    fn a_library_that_cannot_be_written_leaves_the_installed_one() {
        let (dir, downloads) = (tempdir("unwritable"), tempdir("unwritable-downloads"));
        let by_hand = file(&dir, "x32.jqlibrary", 2, "By hand");
        let libraries = Libraries::load(Some(dir.clone()), None, None);
        let x32 = libraries.view().libraries[0].id.unwrap();
        let newer = file(&downloads, "x32.jqlibrary", 3, "Newer");
        // A folder in its place, which no file replaces.
        let target = library_file(&dir, x32);
        std::fs::create_dir(&target).unwrap();
        assert!(libraries.install(&newer).is_err());
        assert!(by_hand.is_file());
        std::fs::remove_dir(&target).unwrap();
        libraries.install(&newer).unwrap();
        assert!(!by_hand.exists(), "replaced");
        let title = libraries.library(x32).unwrap().presets[0].title.get("en").to_owned();
        assert_eq!((title.as_str(), libraries.view().libraries.len()), ("Newer", BUNDLED.len() + 1));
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
    fn curves_are_stored_in_own_libraries_and_found_by_their_note() {
        let dir = tempdir("curves");
        let libraries = Libraries::load(Some(dir.clone()), None, None);
        let name = |text: &str| Text(BTreeMap::from([("en".to_string(), text.to_string())]));
        let id = libraries.create(name("Mine"), String::new()).unwrap();
        let stored = libraries.save_curve(id, " Slow burn ", FadeCurve::FADE_OUT).unwrap();
        let from = stored.preset.clone().unwrap();
        assert_eq!((from.library, from.name.as_str()), (id, "Slow burn"));
        assert_eq!(libraries.view().prefs.curve_library, Some(id));
        let all = libraries.curves();
        assert_eq!((all.len(), all[0].library.as_str(), &all[0].curve), (1, "Mine", &stored));
        // Under the same name it is the same curve, changed: a cue that has it finds the new one.
        libraries.save_curve(id, "Slow burn", FadeCurve::LINEAR).unwrap();
        assert_eq!(libraries.curve(&from).unwrap().unnoted(), FadeCurve::LINEAR);
        libraries.set_enabled(id, false);
        assert!(libraries.curves().is_empty(), "not offered");
        assert!(libraries.curve(&from).is_some(), "but still known");
        // Read back from the folder, as on the next start.
        let again = Libraries::load(Some(dir), None, None);
        assert_eq!(again.library(id), libraries.library(id));
        libraries.remove_curve(&from).unwrap();
        assert_eq!(libraries.curve(&from), None);
        let bundled = libraries.view().libraries.iter().find_map(|summary| summary.id).unwrap();
        assert!(matches!(
            libraries.save_curve(bundled, "x", FadeCurve::LINEAR),
            Err(Error::App(AppError::LibraryNotOwn))
        ));
    }

    #[test]
    fn chains_are_stored_in_own_libraries() {
        let dir = tempdir("chains");
        let libraries = Libraries::load(Some(dir.clone()), None, None);
        let name = |text: &str| Text(BTreeMap::from([("en".to_string(), text.to_string())]));
        let id = libraries.create(name("Mine"), String::new()).unwrap();
        let reverb = Effect::new(EffectKind::new(EffectType::Reverb, false));
        let eq = Effect::new(EffectKind::new(EffectType::Eq, false));
        libraries.save_chain(id, " Hall ", &[eq.clone(), reverb.clone()]).unwrap();
        let all = libraries.chains();
        assert_eq!((all.len(), all[0].library.as_str(), all[0].name()), (1, "Mine", "Hall"));
        let kinds: Vec<_> = all[0].chain.effects.iter().map(|effect| &effect.kind).collect();
        assert_eq!(kinds, [&eq.kind, &reverb.kind]);
        assert_eq!(libraries.view().prefs.curve_library, Some(id));
        // Under the same name it is the same chain, changed.
        libraries.save_chain(id, "Hall", &[reverb]).unwrap();
        assert_eq!((libraries.chains().len(), libraries.chains()[0].chain.effects.len()), (1, 1));
        let summary =
            |id: Uuid| libraries.view().libraries.into_iter().find(|summary| summary.id == Some(id)).unwrap();
        assert_eq!((summary(id).chains, summary(id).curves), (1, 0));
        libraries.set_enabled(id, false);
        assert!(libraries.chains().is_empty(), "not offered");
        let again = Libraries::load(Some(dir), None, None);
        assert_eq!(again.library(id), libraries.library(id), "read back from the folder");
        let bundled = libraries.view().libraries.iter().find_map(|summary| summary.id).unwrap();
        assert!(matches!(
            libraries.save_chain(bundled, "x", &[eq]),
            Err(Error::App(AppError::LibraryNotOwn))
        ));
    }

    #[test]
    fn unreadable_prefs_are_backed_up_before_they_are_written_again() {
        let dir = tempdir("prefs");
        let id = Uuid::from_u128(1);
        let text = format!(r#"{{"own": ["no id", "{id}"]}}"#);
        std::fs::write(dir.join(PREFS_FILE), &text).unwrap();
        let (writer, _notices) = Writer::spawn();
        let libraries = Libraries::load(Some(dir.clone()), Some(writer.clone()), None);
        libraries.set_enabled(Uuid::nil(), false);
        writer.flush_all();
        assert_eq!(std::fs::read_to_string(dir.join("libraries.json.bak")).unwrap(), text);
        let prefs = libraries.view().prefs;
        assert_eq!(
            (&prefs.own, &prefs.disabled),
            (&vec![id], &vec![Uuid::nil()]),
            "only what is no id is gone"
        );
        assert_eq!(jq_show::files::read_json::<Prefs>(&dir.join(PREFS_FILE)), prefs);
        std::fs::remove_dir_all(dir).unwrap();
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
