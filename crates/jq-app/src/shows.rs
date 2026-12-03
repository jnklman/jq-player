//! Opening shows and leaving the open one (`app/src/lib/shows.ts`). Replacing the open show asks first in show mode,
//! while cues run or files are copied in, or with unsaved changes (`replaceShow`, the `LeaveDialog`); that dialog is
//! not ported yet, so where it would ask, nothing is replaced: the menu entries are disabled then.

use gpui_kit::{App, Entity, PathPromptOptions, Task};
use jq_backend::backend::Request;

use crate::model::{RunState, View};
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

/// Picks a show file with the system's picker and opens it in place of the open show (`openShow`), unless that
/// would ask first by the time a file is picked. The task ends when it is done (or left); a refusal is an error
/// notice. The picker cannot filter by extension: another file is refused by the backend.
pub fn open_show(store: &Entity<Store>, cx: &mut App) -> Task<()> {
    let chosen = cx.prompt_for_paths(PathPromptOptions {
        files: true,
        directories: false,
        multiple: false,
        prompt: None,
    });
    let store = store.clone();
    cx.spawn(async move |cx| {
        let path = match chosen.await {
            Ok(Ok(Some(paths))) => paths.into_iter().next(),
            Ok(Err(e)) => {
                store.update(cx, |store, cx| store.fail_text(e.to_string(), cx));
                None
            }
            _ => None,
        };
        let Some(path) = path else {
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
