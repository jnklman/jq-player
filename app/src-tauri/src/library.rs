//! The Tauri commands of the cue libraries (`jq_backend::library`).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use jq_library::{Library, Text};
use tauri::State;
use uuid::Uuid;

pub use jq_backend::library::*;

use crate::error::{AppError, Error};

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
    let dir = libraries.dir().map(Path::to_path_buf).ok_or(AppError::NoLibraryFolder)?;
    tauri::async_runtime::spawn_blocking(move || {
        std::fs::create_dir_all(&dir)
            .map_err(|e| AppError::LibraryIo { path: dir.display().to_string(), error: e.to_string() })?;
        crate::media::open_folder(&dir)
    })
    .await
    .map_err(|e| Error::from(e.to_string()))?
}
