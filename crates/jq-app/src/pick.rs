//! The system's file and folder pickers: with the file types to offer, a folder to start in and a title, belonging to
//! our window. GPUI's own `prompt_for_paths` can do none of these.
//!
//! On Linux the desktop portal (KDE's or GNOME's own dialog) through ashpd, the client GPUI's picker uses, run the same
//! way (on the UI thread's executor, which only waits for D-Bus). Elsewhere rfd, with the system's dialog.

use std::path::{Path, PathBuf};

use gpui_kit::{App, Entity, Task, Window};

use crate::store::Store;

/// File types to offer: the filter's name and the extensions it lets through (without the dot, lower case).
pub struct Filter {
    pub name: String,
    pub extensions: &'static [&'static str],
}

/// What to pick.
pub struct Pick {
    pub title: Option<String>,
    pub filter: Option<Filter>,
    /// Where the dialog starts; left out when the folder is gone.
    pub start: Option<PathBuf>,
}

/// The extensions to offer for `extensions`: each in lower and upper case, as the desktop portal's patterns (`*.wav`)
/// tell case apart and `TAKE.WAV` would not be offered otherwise.
pub fn patterns(extensions: &[&str]) -> Vec<String> {
    extensions
        .iter()
        .flat_map(|extension| {
            let upper = extension.to_uppercase();
            let lower = extension.to_lowercase();
            if upper == lower { vec![lower] } else { vec![lower, upper] }
        })
        .collect()
}

impl Pick {
    fn start(&self) -> Option<&Path> {
        self.start.as_deref().filter(|start| start.is_dir())
    }
}

/// Lets the operator pick files (with `multiple` false at most one); empty when cancelled. A picker that cannot open
/// is an error notice.
pub fn files(
    store: &Entity<Store>,
    pick: Pick,
    multiple: bool,
    window: &Window,
    cx: &mut App,
) -> Task<Vec<PathBuf>> {
    let picked = system::open(pick, false, multiple, window, cx);
    let store = store.clone();
    cx.spawn(async move |cx| match picked.await {
        Ok(paths) => paths,
        Err(text) => {
            store.update(cx, |store, cx| store.fail(text, cx));
            Vec::new()
        }
    })
}

/// Lets the operator pick a folder; `None` when cancelled. A picker that cannot open is an error notice.
pub fn folder(store: &Entity<Store>, pick: Pick, window: &Window, cx: &mut App) -> Task<Option<PathBuf>> {
    let picked = system::open(pick, true, false, window, cx);
    let store = store.clone();
    cx.spawn(async move |cx| match picked.await {
        Ok(paths) => paths.into_iter().next(),
        Err(text) => {
            store.update(cx, |store, cx| store.fail(text, cx));
            None
        }
    })
}

/// Lets the operator choose where a new file or folder goes and its name, starting in `pick.start` with `name` filled
/// in; `None` when cancelled. A picker that cannot open is an error notice.
pub fn save(
    store: &Entity<Store>,
    pick: Pick,
    name: String,
    window: &Window,
    cx: &mut App,
) -> Task<Option<PathBuf>> {
    let picked = system::save(pick, name, window, cx);
    let store = store.clone();
    cx.spawn(async move |cx| match picked.await {
        Ok(path) => path,
        Err(text) => {
            store.update(cx, |store, cx| store.fail(text, cx));
            None
        }
    })
}

#[cfg(target_os = "linux")]
mod system {
    use std::path::PathBuf;

    use ashpd::WindowIdentifier;
    use ashpd::desktop::file_chooser::{FileFilter, OpenFileRequest, SaveFileRequest};
    use gpui_kit::{App, Task, Window};
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};

    use super::{Filter, Pick, patterns};

    fn portal_filter(filter: &Filter) -> FileFilter {
        patterns(filter.extensions)
            .iter()
            .fold(FileFilter::new(&filter.name), |all, extension| all.glob(&format!("*.{extension}")))
    }

    /// Our window as the portal knows it; none on Wayland, where it would take the surface's exported handle.
    fn identifier(window: &Window) -> Option<WindowIdentifier> {
        // `Window` has a `window_handle` of its own (GPUI's handle), so the trait's is named.
        match HasWindowHandle::window_handle(window).ok()?.as_raw() {
            RawWindowHandle::Xlib(handle) => Some(WindowIdentifier::from_xid(handle.window)),
            RawWindowHandle::Xcb(handle) => Some(WindowIdentifier::from_xid(handle.window.get().into())),
            _ => None,
        }
    }

    /// The picked paths, empty when cancelled; the system's text when no picker opens.
    pub fn open(
        pick: Pick,
        directory: bool,
        multiple: bool,
        window: &Window,
        cx: &mut App,
    ) -> Task<Result<Vec<PathBuf>, String>> {
        let mut request = OpenFileRequest::default()
            .identifier(identifier(window))
            .modal(true)
            .title(pick.title.as_deref())
            .multiple(multiple)
            .directory(directory);
        if let Some(filter) = &pick.filter {
            request = request.filter(portal_filter(filter));
        }
        let start = pick.start().map(PathBuf::from);
        cx.spawn(async move |_| {
            let request = match start {
                // Only a path with a NUL byte is refused, which no folder has.
                Some(start) => request.current_folder::<PathBuf>(Some(start)).map_err(|e| e.to_string())?,
                None => request,
            };
            let response = request.send().await.and_then(|request| request.response());
            match response {
                Ok(files) => Ok(files
                    .uris()
                    .iter()
                    .filter_map(|uri| url::Url::parse(uri.as_str()).ok()?.to_file_path().ok())
                    .collect()),
                // Cancelled (or closed).
                Err(ashpd::Error::Response(_)) => Ok(Vec::new()),
                Err(e) => Err(e.to_string()),
            }
        })
    }

    /// The path chosen, `None` when cancelled; the system's text when no picker opens.
    pub fn save(
        pick: Pick,
        name: String,
        window: &Window,
        cx: &mut App,
    ) -> Task<Result<Option<PathBuf>, String>> {
        let mut request = SaveFileRequest::default()
            .identifier(identifier(window))
            .modal(true)
            .title(pick.title.as_deref())
            .current_name(name.as_str());
        if let Some(filter) = &pick.filter {
            request = request.filter(portal_filter(filter));
        }
        let start = pick.start().map(PathBuf::from);
        cx.spawn(async move |_| {
            let request = match start {
                Some(start) => request.current_folder::<PathBuf>(Some(start)).map_err(|e| e.to_string())?,
                None => request,
            };
            let response = request.send().await.and_then(|request| request.response());
            match response {
                Ok(files) => Ok(files
                    .uris()
                    .iter()
                    .find_map(|uri| url::Url::parse(uri.as_str()).ok()?.to_file_path().ok())),
                Err(ashpd::Error::Response(_)) => Ok(None),
                Err(e) => Err(e.to_string()),
            }
        })
    }
}

#[cfg(not(target_os = "linux"))]
mod system {
    use std::path::PathBuf;

    use gpui_kit::{App, Task, Window};
    use rfd::AsyncFileDialog;

    use super::{Pick, patterns};

    /// The picked paths, empty when cancelled (rfd tells no failure apart from that; it logs it).
    pub fn open(
        pick: Pick,
        directory: bool,
        multiple: bool,
        window: &Window,
        cx: &mut App,
    ) -> Task<Result<Vec<PathBuf>, String>> {
        let mut dialog = AsyncFileDialog::new().set_parent(window);
        if let Some(title) = &pick.title {
            dialog = dialog.set_title(title);
        }
        if let Some(filter) = &pick.filter {
            dialog = dialog.add_filter(&filter.name, &patterns(filter.extensions));
        }
        if let Some(start) = pick.start() {
            dialog = dialog.set_directory(start);
        }
        cx.spawn(async move |_| {
            let handles = match (directory, multiple) {
                (true, _) => dialog.pick_folder().await.into_iter().collect(),
                (false, true) => dialog.pick_files().await.unwrap_or_default(),
                (false, false) => dialog.pick_file().await.into_iter().collect(),
            };
            Ok(handles.iter().map(|handle| handle.path().to_path_buf()).collect())
        })
    }

    /// The path chosen, `None` when cancelled.
    pub fn save(
        pick: Pick,
        name: String,
        window: &Window,
        cx: &mut App,
    ) -> Task<Result<Option<PathBuf>, String>> {
        let mut dialog = AsyncFileDialog::new().set_parent(window).set_file_name(name);
        if let Some(title) = &pick.title {
            dialog = dialog.set_title(title);
        }
        if let Some(filter) = &pick.filter {
            dialog = dialog.add_filter(&filter.name, &patterns(filter.extensions));
        }
        if let Some(start) = pick.start() {
            dialog = dialog.set_directory(start);
        }
        cx.spawn(async move |_| Ok(dialog.save_file().await.map(|handle| handle.path().to_path_buf())))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_extension_is_offered_in_both_cases() {
        assert_eq!(patterns(&["wav", "mp3"]), ["wav", "WAV", "mp3", "MP3"]);
        assert_eq!(patterns(&["7z"]), ["7z", "7Z"]);
        assert_eq!(patterns(&["123"]), ["123"]);
    }

    #[test]
    fn a_folder_that_is_gone_is_not_started_in() {
        let gone = Pick { title: None, filter: None, start: Some(PathBuf::from("/no/such/folder/anywhere")) };
        assert_eq!(gone.start(), None);
        let here = Pick { title: None, filter: None, start: Some(std::env::temp_dir()) };
        assert!(here.start().is_some());
    }
}
