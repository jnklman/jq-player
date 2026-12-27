//! Where the program keeps its own files. Installed, those are the user's folders, the same ones the Tauri builds used
//! (Linux: `~/.config/jq-player`, `~/.cache/jq-player`; Windows: `%APPDATA%\jq-player`, `%LOCALAPPDATA%\jq-player`).
//! The portable build (feature `portable`) keeps everything in a folder next to the program file instead, so the
//! program and its settings travel together on a stick.

use std::path::PathBuf;

/// Name of the portable data folder next to the program file.
#[cfg(feature = "portable")]
const PORTABLE_FOLDER: &str = "jQ Player Data";

/// The app's folder inside one of the user's folders.
const APP_FOLDER: &str = "jq-player";

/// The portable data folder (`None` in the installed build, or if the program file's location is unknown, which falls
/// back to the user's folders).
#[cfg(feature = "portable")]
fn portable_dir() -> Option<&'static PathBuf> {
    static DIR: std::sync::LazyLock<Option<PathBuf>> = std::sync::LazyLock::new(|| {
        let exe = std::env::current_exe().ok()?;
        Some(exe.parent()?.join(PORTABLE_FOLDER))
    });
    DIR.as_ref()
}

#[cfg(not(feature = "portable"))]
fn portable_dir() -> Option<&'static PathBuf> {
    None
}

/// Whether this is the portable build (which the updater leaves alone: it would install instead of replacing the file).
pub const fn portable() -> bool {
    cfg!(feature = "portable")
}

/// Settings, libraries, the web remote's devices, the main window's place.
pub fn config_dir() -> Option<PathBuf> {
    match portable_dir() {
        Some(dir) => Some(dir.join("config")),
        None => dirs::config_dir().map(|dir| dir.join(APP_FOLDER)),
    }
}

/// Copies of the shows of another computer that this one is the backup of.
pub fn data_dir() -> Option<PathBuf> {
    match portable_dir() {
        Some(dir) => Some(dir.join("data")),
        None => dirs::data_local_dir().map(|dir| dir.join(APP_FOLDER)),
    }
}

/// Waveform peaks, rendered previews of remote devices.
pub fn cache_dir() -> Option<PathBuf> {
    match portable_dir() {
        Some(dir) => Some(dir.join("cache")),
        None => dirs::cache_dir().map(|dir| dir.join(APP_FOLDER)),
    }
}

/// Creates the portable folder's config folder, which the settings writer expects to exist. Failing (a read-only
/// medium) shows up later as settings that cannot be saved.
pub fn prepare() {
    if let Some(dir) = portable_dir() {
        let _ = std::fs::create_dir_all(dir.join("config"));
    }
}
