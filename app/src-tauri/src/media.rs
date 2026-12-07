//! Media-folder operations. File-system work happens in the background,
//! never on the show thread.

use std::process::Command;

use jq_backend::clean_media::{self as tidy, Cleaned, UnusedFile};
use tauri::State;

use crate::Backend;
use crate::backend::Request;
use crate::error::{AppError, Error};

/// Files in the media folder that neither the show (as edited or as saved)
/// nor the clipboard uses. Fails in show mode.
#[tauri::command]
pub async fn unused_media(backend: State<'_, Backend>) -> Result<Vec<UnusedFile>, Error> {
    let backend = backend.inner().clone();
    tauri::async_runtime::spawn_blocking(move || tidy::unused_media(&backend))
        .await
        .map_err(|e| Error::from(e.to_string()))?
}

/// Deletes `files` (from `unused_media`) for good, leaving out those the
/// show has started using meanwhile, and the folders left empty.
#[tauri::command]
pub async fn clean_media(backend: State<'_, Backend>, files: Vec<String>) -> Result<Cleaned, Error> {
    let backend = backend.inner().clone();
    tauri::async_runtime::spawn_blocking(move || tidy::clean_media(&backend, files))
        .await
        .map_err(|e| Error::from(e.to_string()))?
}

/// Opens the selected media folder in the system file manager.
#[tauri::command]
pub async fn open_media_dir(backend: State<'_, Backend>) -> Result<(), Error> {
    let dir = backend.ask(Request::MediaDir).await?;

    tauri::async_runtime::spawn_blocking(move || {
        if !dir.is_dir() {
            return Err(AppError::MediaDirNotFound { path: dir.display().to_string() }.into());
        }
        open_folder(&dir)
    })
    .await
    .map_err(|e| Error::from(e.to_string()))?
}

/// Opens a folder in the system file manager.
pub fn open_folder(dir: &std::path::Path) -> Result<(), Error> {
    #[cfg(target_os = "windows")]
    let mut command = {
        let mut command = Command::new("explorer");
        command.arg(dir);
        command
    };
    #[cfg(not(target_os = "windows"))]
    let mut command = {
        let mut command = Command::new("xdg-open");
        command.arg(dir);
        command
    };
    command.spawn().map(|_| ()).map_err(|e| Error::from(AppError::FileManagerFailed { error: e.to_string() }))
}
