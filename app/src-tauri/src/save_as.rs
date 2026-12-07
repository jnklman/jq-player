//! "Save as" (`jq_backend::save_as`): the copying runs on a blocking
//! thread, never on the show thread or the async runtime's own.

use std::path::PathBuf;

use jq_backend::save_as::{MediaChoice, save_as};
use tauri::State;

use crate::Backend;
use crate::error::Error;

/// Saves the show as `<dir>/<name>/<name>.jqshow` and goes on there.
/// Fails in show mode, while cues run or files are being copied in.
#[tauri::command]
pub async fn save_show_as(
    backend: State<'_, Backend>,
    dir: PathBuf,
    name: String,
    media: MediaChoice,
) -> Result<serde_json::Value, Error> {
    let backend = backend.inner().clone();
    tauri::async_runtime::spawn_blocking(move || save_as(&backend, &dir, &name, media))
        .await
        .map_err(|e| Error::from(e.to_string()))?
}
