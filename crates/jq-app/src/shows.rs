//! Opening, creating and saving shows and leaving the open one, and quitting.
//!
//! Replacing the open show and quitting ask first in show mode, while cues run or files are copied in, or with unsaved
//! changes ([`crate::dialogs::leave`]). What leaving would interrupt is asked of the show thread (`CloseCheck`), behind
//! whatever the field being typed in sent as it was left, so the answer has it. A show thread that does not answer in
//! time counts as something running: closing never ends a performance unasked. Before the program ends, the settings
//! and autosave writes still queued are flushed.

use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::Duration;

use gpui_kit::{App, AsyncApp, Entity, FutureExt, Task, Window};
use jq_backend::backend::{CloseCheck, Request};
use jq_backend::save_as::save_as;
use jq_core::error::{AppError, Error};
use jq_core::{NewShowOptions, SaveAsOptions};
use jq_show::paths::free_name;
use jq_show::{SHOW_FILE_EXTENSION, ShowError};

use crate::dialogs::question::{Answer, Ask};
use crate::i18n::t;
use crate::pick::{self, Filter, Pick};
use crate::store::Store;
use crate::widgets::commit_typing;

/// How long the show thread has to say what closing would interrupt, and to answer what quitting still asks of it.
const CHECK_TIMEOUT: Duration = Duration::from_secs(2);
/// How long quitting waits for MIDI cues still to be sent.
const MIDI_TIMEOUT: Duration = Duration::from_secs(1);
/// How long the writes still queued may take before the program ends.
const FLUSH_TIMEOUT: Duration = Duration::from_secs(10);

/// What leaving does to the program.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LeaveKind {
    /// The program ends (closing the window, "Quit").
    Quit,
    /// Another show replaces the open one.
    Switch,
    /// The show closes, none is open then ("Close show").
    Close,
}

/// Leaves, saving first if asked (`true`); a failure keeps the show open, and leaving can be tried again.
pub type Proceed = Rc<dyn Fn(bool, &mut App) -> Task<Result<(), Error>>>;

/// A pending question before the show is closed or replaced.
pub struct Leaving {
    pub kind: LeaveKind,
    pub check: CloseCheck,
    /// This computer is a backup, which closing disconnects.
    pub parts: bool,
    pub proceed: Proceed,
}

/// Opens a show: what replaces the open one, answered once it is open; or closes it, answered once it is.
type Load = Rc<dyn Fn(&mut App) -> Task<Result<(), Error>>>;

/// Whether leaving asks first.
pub fn asks(check: &CloseCheck) -> bool {
    check.show_mode || check.dirty || check.running > 0 || check.imports > 0 || check.other_lacks_changes
}

/// The check that stands for a show thread that does not answer: something may be running.
const UNANSWERED: CloseCheck = CloseCheck {
    show_mode: true,
    show_mode_locked: true,
    dirty: false,
    running: 1,
    imports: 0,
    other_lacks_changes: false,
};

/// What leaving the show would interrupt, asked of the show thread behind what was sent before; `None` without a show
/// (or a show thread that has ended: nothing is left to lose).
pub fn close_check(store: &Entity<Store>, cx: &App) -> Task<Option<CloseCheck>> {
    let (reply, answer) = mpsc::channel();
    store.read(cx).post(Request::CloseCheck(reply));
    cx.background_executor().spawn(async move {
        match answer.recv_timeout(CHECK_TIMEOUT) {
            Ok(check) => check,
            Err(RecvTimeoutError::Disconnected) => None,
            Err(RecvTimeoutError::Timeout) => Some(UNANSWERED),
        }
    })
}

/// A request's answer, `ThreadEnded` when the show thread is gone.
fn answered<T>(answer: Option<Result<T, Error>>) -> Result<T, Error> {
    answer.unwrap_or_else(|| Err(Error::from(AppError::ThreadEnded)))
}

/// Saves the open show. If somebody else has changed its file since, asks first whether to save
/// beside it, where the show then goes on, or over it; the refusal is the answer if neither.
pub fn save_show(store: &Entity<Store>, cx: &mut App) -> Task<Result<(), Error>> {
    let saved = store.read(cx).request(Request::Save, cx);
    let store = store.clone();
    cx.spawn(async move |cx| {
        let refused = match answered(saved.await) {
            Err(e) if is_changed_elsewhere(&e) => e,
            result => return result.map(drop),
        };
        let question = Ask {
            title: t!("overwrite.title"),
            text: t!("overwrite.text"),
            answers: vec![
                Answer::new(t!("common.cancel")),
                Answer::danger(t!("overwrite.save")),
                Answer::focused(t!("overwrite.copy")),
            ],
            escape: Some(0),
        };
        let saved = match store.update(cx, |store, cx| store.ask(question, cx)).await {
            Some(1) => store.read_with(cx, |store, cx| store.request(Request::SaveOver, cx)),
            Some(2) => {
                let path =
                    store.read_with(cx, |store, _| store.show.as_ref().map(|show| show.view.path.clone()));
                let Some(path) = path else { return Err(refused) };
                // Looks at the disk: off the UI thread.
                let copy = cx.background_executor().spawn(async move { copy_path(&path) }).await;
                store.read_with(cx, |store, cx| store.request(|reply| Request::SaveCopy(copy, reply), cx))
            }
            _ => return Err(refused),
        };
        answered(saved.await).map(drop)
    })
}

/// A free name beside the show file `path`.
fn copy_path(path: &Path) -> PathBuf {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    path.with_file_name(free_name(path.parent().unwrap_or(Path::new("")), &name, |_| false))
}

/// Saving was refused as somebody else has changed the show file.
pub fn is_changed_elsewhere(error: &Error) -> bool {
    matches!(error, Error::Show(ShowError::FileChangedElsewhere { .. }))
}

/// A useful folder for show pickers to start in: the folder of the open show's folder where the show file is named
/// after its folder, else the show file's folder.
pub fn shows_dir(path: &Path) -> Option<PathBuf> {
    let folder = path.parent()?;
    let named_after = folder.file_name().is_some_and(|name| {
        path.file_name() == Some(format!("{}.{SHOW_FILE_EXTENSION}", name.to_string_lossy()).as_ref())
    });
    if named_after { folder.parent().map(Path::to_path_buf) } else { Some(folder.to_path_buf()) }
}

fn store_shows_dir(store: &Entity<Store>, cx: &App) -> Option<PathBuf> {
    store.read(cx).show.as_ref().and_then(|show| shows_dir(&show.view.path))
}

/// Runs `task` unless another one is under way, so a slow load cannot be started twice. What is typed
/// in a field is sent first, so it is saved or asked about like any change.
fn exclusive(
    store: &Entity<Store>,
    window: &mut Window,
    cx: &mut App,
    task: impl FnOnce(&mut Window, &mut App) -> Task<()>,
) {
    if store.read(cx).opening {
        return;
    }
    set_opening(store, true, cx);
    commit_typing(window, cx);
    let done = task(window, cx);
    let store = store.clone();
    cx.spawn(async move |cx| {
        done.await;
        cx.update(|cx| set_opening(&store, false, cx));
    })
    .detach();
}

fn set_opening(store: &Entity<Store>, opening: bool, cx: &mut App) {
    store.update(cx, |store, cx| {
        store.opening = opening;
        cx.notify();
    });
}

/// Replaces the open show with what `load` opens, or closes it (`kind`). Asks first where leaving would interrupt
/// something; a refusal is an error notice.
async fn replace_show(store: Entity<Store>, kind: LeaveKind, load: Load, cx: &mut AsyncApp) {
    let check = cx.update(|cx| close_check(&store, cx)).await;
    let parts = kind == LeaveKind::Close && store.read_with(cx, |store, _| !store.operated());
    if let Some(check) = check.filter(|check| parts || asks(check)) {
        let proceed = switch_proceed(store.clone(), load);
        store.update(cx, |store, cx| store.leave(Leaving { kind, check, parts, proceed }, cx));
        return;
    }
    if let Err(e) = cx.update(|cx| load(cx)).await {
        store.update(cx, |store, cx| store.fail(e, cx));
    }
}

/// Saves if asked, then loads; a show is being opened meanwhile (confirmed after [`exclusive`] has returned, so it
/// locks again itself).
fn switch_proceed(store: Entity<Store>, load: Load) -> Proceed {
    Rc::new(move |save, cx| {
        set_opening(&store, true, cx);
        let saved = save.then(|| save_show(&store, cx));
        let (store, load) = (store.clone(), load.clone());
        cx.spawn(async move |cx| {
            let result = match saved {
                Some(saved) => saved.await,
                None => Ok(()),
            };
            let result = match result {
                Ok(()) => cx.update(|cx| load(cx)).await,
                failed => failed,
            };
            cx.update(|cx| set_opening(&store, false, cx));
            result
        })
    })
}

/// A [`Load`] that sends `make`'s request and waits for its answer; what belongs to the show before it then closes.
fn load(store: &Entity<Store>, make: impl Fn(jq_backend::backend::Reply) -> Request + 'static) -> Load {
    let store = store.clone();
    Rc::new(move |cx| {
        let answer = store.read(cx).request(&make, cx);
        let store = store.clone();
        cx.spawn(async move |cx| {
            answered(answer.await)?;
            store.update(cx, |store, cx| store.show_replaced(cx));
            Ok(())
        })
    })
}

/// Picks a show file with the system's picker (show files only, starting in [`shows_dir`]) and opens it in place of the
/// open show.
pub fn open_show(store: &Entity<Store>, window: &mut Window, cx: &mut App) {
    exclusive(store, window, cx, |window, cx| {
        let start = store_shows_dir(store, cx);
        let filter = Filter { name: t!("shows.file_filter"), extensions: &[SHOW_FILE_EXTENSION] };
        let chosen = pick::files(store, Pick { title: None, filter: Some(filter), start }, false, window, cx);
        let store = store.clone();
        cx.spawn(async move |cx| {
            let Some(path) = chosen.await.into_iter().next() else {
                return;
            };
            let open = load(&store, move |reply| Request::Open(path.clone(), reply));
            replace_show(store, LeaveKind::Switch, open, cx).await;
        })
    });
}

/// Opens a show file already known (one opened before, or given by a second start) in place of the open show.
/// Left alone while the program is about to close.
pub fn open_show_file(store: &Entity<Store>, path: PathBuf, window: &mut Window, cx: &mut App) {
    if store.read(cx).quitting {
        return;
    }
    exclusive(store, window, cx, |_, cx| {
        let open = load(store, move |reply| Request::Open(path.clone(), reply));
        let store = store.clone();
        cx.spawn(async move |cx| replace_show(store, LeaveKind::Switch, open, cx).await)
    });
}

/// "Close show": the start screen then, also on the next start.
pub fn close_show(store: &Entity<Store>, window: &mut Window, cx: &mut App) {
    if store.read(cx).show.is_none() || store.read(cx).quitting {
        return;
    }
    exclusive(store, window, cx, |_, cx| {
        // A resize of the layout still waiting to be stored needs the show.
        store.update(cx, |store, cx| store.flush_layout(cx).detach());
        let close = load(store, Request::CloseShow);
        let store = store.clone();
        cx.spawn(async move |cx| replace_show(store, LeaveKind::Close, close, cx).await)
    });
}

/// Creates the show `name` as `options` say, in place of the open show.
pub fn create_show(
    store: &Entity<Store>,
    name: String,
    options: NewShowOptions,
    window: &mut Window,
    cx: &mut App,
) {
    exclusive(store, window, cx, |_, cx| {
        let new = load(store, move |reply| Request::New {
            name: name.clone(),
            options: Box::new(options.clone()),
            reply,
        });
        let store = store.clone();
        cx.spawn(async move |cx| replace_show(store, LeaveKind::Switch, new, cx).await)
    });
}

/// Saves the open show as the new show `name` in `dir`, as `options` say, and goes on there. Not in show mode.
pub fn save_show_as(
    store: &Entity<Store>,
    dir: PathBuf,
    name: String,
    options: SaveAsOptions,
    window: &mut Window,
    cx: &mut App,
) {
    if !store.read(cx).editing() {
        return;
    }
    exclusive(store, window, cx, |_, cx| {
        let backend = store.update(cx, |store, cx| {
            store.saving_as = true;
            cx.notify();
            store.backend().clone()
        });
        // Copying may take long: off the UI thread.
        let saving = cx.background_executor().spawn(async move { save_as(&backend, &dir, &name, options) });
        let store = store.clone();
        cx.spawn(async move |cx| {
            let saved = saving.await;
            store.update(cx, |store, cx| {
                store.saving_as = false;
                if let Err(e) = saved {
                    store.fail(e, cx);
                }
                cx.notify();
            });
        })
    });
}

/// Closing the window or "Quit": asks first where that would interrupt something, else ends the
/// program. One question at a time, however often it is asked for.
pub fn quit(store: &Entity<Store>, window: &mut Window, cx: &mut App) {
    if store.read(cx).quitting {
        return;
    }
    store.update(cx, |store, _| store.quitting = true);
    // Text typed in a field is not in the show yet; without it closing would not ask about it.
    commit_typing(window, cx);
    let check = close_check(store, cx);
    let store = store.clone();
    cx.spawn(async move |cx| match check.await.filter(asks) {
        Some(check) => {
            let proceed = quit_proceed(store.clone());
            store.update(cx, |store, cx| {
                store.leave(Leaving { kind: LeaveKind::Quit, check, parts: false, proceed }, cx)
            });
        }
        None => exit(&store, cx).await,
    })
    .detach();
}

/// Saves (only quitting if that works) or drops the autosave, then ends the program. A show thread that does not answer
/// in time does not keep the program open: the autosave is then offered on the next start.
fn quit_proceed(store: Entity<Store>) -> Proceed {
    Rc::new(move |save, cx| {
        let saved = save.then(|| save_show(&store, cx));
        let discarded = (!save).then(|| store.read(cx).request(Request::DiscardAutosave, cx));
        let store = store.clone();
        cx.spawn(async move |cx| {
            if let Some(saved) = saved {
                saved.await?;
            }
            if let Some(discarded) = discarded {
                let executor = cx.background_executor().clone();
                if let Ok(discarded) = discarded.with_timeout(CHECK_TIMEOUT, &executor).await {
                    answered(discarded)?;
                }
            }
            exit(&store, cx).await;
            Ok(())
        })
    })
}

/// Queues what still waits to be stored before the program ends: a resize of the layout and the main window's place,
/// lets MIDI cues just fired go out and says goodbye to a second computer. A show thread that does not answer in time loses the resize, a hanging MIDI
/// output its cues.
pub async fn queue_pending(store: &Entity<Store>, cx: &mut AsyncApp) {
    let layout = store.update(cx, |store, cx| store.flush_layout(cx));
    let executor = cx.background_executor().clone();
    let _ = layout.with_timeout(CHECK_TIMEOUT, &executor).await;
    let midi = store.read_with(cx, |store, cx| store.request(Request::FlushMidi, cx));
    let _ = midi.with_timeout(MIDI_TIMEOUT, &executor).await;
    // A second computer learns that this one has not crashed.
    let link = store.read_with(cx, |store, cx| store.request(Request::FinishLink, cx));
    let _ = link.with_timeout(CHECK_TIMEOUT, &executor).await;
    cx.update(crate::main_window::flush);
}

/// Waits until the settings and autosave writes still queued are on disk; `false` if that takes longer than
/// [`FLUSH_TIMEOUT`].
pub async fn written(store: &Entity<Store>, cx: &AsyncApp) -> bool {
    match store.read_with(cx, |store, _| store.writer()) {
        Some(writer) => cx.background_executor().spawn(async move { writer.flush(FLUSH_TIMEOUT) }).await,
        None => true,
    }
}

/// Ends the program once the settings and autosave writes still queued are on disk. If the disk does not respond
/// within [`FLUSH_TIMEOUT`], the operator decides: wait longer (also Esc) or quit and possibly lose them.
async fn exit(store: &Entity<Store>, cx: &mut AsyncApp) {
    queue_pending(store, cx).await;
    while !written(store, cx).await {
        let question = Ask {
            title: t!("leave.writes_pending_title"),
            text: t!("leave.writes_pending"),
            answers: vec![Answer::focused(t!("leave.keep_waiting")), Answer::danger(t!("leave.quit_now"))],
            escape: Some(0),
        };
        if store.update(cx, |store, cx| store.ask(question, cx)).await == Some(1) {
            break;
        }
    }
    cx.update(|cx| cx.quit());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn show_pickers_start_beside_the_show_folder() {
        assert_eq!(shows_dir(Path::new("/shows/Hamlet/Hamlet.jqshow")), Some(PathBuf::from("/shows")));
        assert_eq!(shows_dir(Path::new("/shows/Hamlet/old.jqshow")), Some(PathBuf::from("/shows/Hamlet")));
        assert_eq!(shows_dir(Path::new("")), None);
    }

    #[test]
    fn leaving_asks_with_changes_in_show_mode_and_while_something_runs() {
        let calm = CloseCheck {
            show_mode: false,
            show_mode_locked: false,
            dirty: false,
            running: 0,
            imports: 0,
            other_lacks_changes: false,
        };
        assert!(!asks(&calm));
        assert!(asks(&CloseCheck { dirty: true, ..calm }));
        assert!(asks(&CloseCheck { show_mode: true, ..calm }));
        assert!(asks(&CloseCheck { running: 2, ..calm }));
        assert!(asks(&CloseCheck { imports: 1, ..calm }));
        assert!(asks(&CloseCheck { other_lacks_changes: true, ..calm }));
        assert!(asks(&UNANSWERED), "a show thread that does not answer may be running cues");
    }
}
