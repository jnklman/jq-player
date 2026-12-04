//! Opening shows and leaving the open one (`app/src/lib/shows.ts`). Replacing the open show asks first in show mode,
//! while cues run or files are copied in, or with unsaved changes (`replaceShow`, the `LeaveDialog`); that dialog is
//! not ported yet, so where it would ask, nothing is replaced: the menu entries are disabled then.

use std::path::{Path, PathBuf};

use gpui_kit::{App, Entity, Task, Window};
use jq_backend::backend::Request;
use jq_show::SHOW_FILE_EXTENSION;

use crate::i18n::t;
use crate::model::{RunState, View};
use crate::pick::{self, Filter, Pick};
use crate::store::Store;

/// Whether replacing or closing the open show asks first (`CloseCheck` in `replaceShow`).
pub fn asks_first(view: &View, state: &RunState) -> bool {
    let running = state.active.len() + state.waiting.len() + state.gaps.len();
    view.settings.show_mode || view.dirty || running > 0 || !state.imports.is_empty()
}

/// [`asks_first`] for the store's show; without one nothing asks.
pub fn store_asks_first(store: &Store) -> bool {
    store.show.as_ref().is_some_and(|show| asks_first(&show.view, &store.state))
}

/// A useful folder for show pickers to start in (`showsDir`): the folder of the open show's folder where the show
/// file is named after its folder, else the show file's folder.
pub fn shows_dir(path: &str) -> Option<PathBuf> {
    let path = Path::new(path);
    let folder = path.parent()?;
    let named_after = folder.file_name().is_some_and(|name| {
        path.file_name() == Some(format!("{}.{SHOW_FILE_EXTENSION}", name.to_string_lossy()).as_ref())
    });
    if named_after { folder.parent().map(Path::to_path_buf) } else { Some(folder.to_path_buf()) }
}

/// Picks a show file with the system's picker (`pickShowFile`: show files only, starting in [`shows_dir`]) and opens
/// it in place of the open show (`openShow`), unless that would ask first by the time a file is picked. The task ends
/// when it is done (or left); a refusal is an error notice.
pub fn open_show(store: &Entity<Store>, window: &Window, cx: &mut App) -> Task<()> {
    let start = store.read(cx).show.as_ref().and_then(|show| shows_dir(&show.view.path));
    let filter = Filter { name: t!("shows.file_filter"), extensions: &[SHOW_FILE_EXTENSION] };
    let chosen = pick::files(store, Pick { title: None, filter: Some(filter), start }, false, window, cx);
    let store = store.clone();
    cx.spawn(async move |cx| {
        let Some(path) = chosen.await.into_iter().next() else {
            return;
        };
        let answer = store.update(cx, |store, cx| {
            (!store_asks_first(store)).then(|| store.request(|reply| Request::Open(path, reply), cx))
        });
        if let Some(answer) = answer
            && let Some(Err(e)) = answer.await
        {
            store.update(cx, |store, cx| store.fail(&e, cx));
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Import;

    #[test]
    fn show_pickers_start_beside_the_show_folder() {
        assert_eq!(shows_dir("/shows/Hamlet/Hamlet.jqshow"), Some(PathBuf::from("/shows")));
        assert_eq!(shows_dir("/shows/Hamlet/old.jqshow"), Some(PathBuf::from("/shows/Hamlet")));
        assert_eq!(shows_dir(""), None);
    }

    #[test]
    fn replacing_asks_with_changes_in_show_mode_and_while_something_runs() {
        let mut view = View::default();
        let mut state = RunState::default();
        assert!(!asks_first(&view, &state));
        view.dirty = true;
        assert!(asks_first(&view, &state));
        view.dirty = false;
        view.settings.show_mode = true;
        assert!(asks_first(&view, &state));
        view.settings.show_mode = false;
        state.imports.push(Import { file: "a.wav".into(), progress: 0.5 });
        assert!(asks_first(&view, &state));
    }
}
