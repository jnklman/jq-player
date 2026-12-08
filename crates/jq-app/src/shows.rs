//! Opening, creating and saving shows and leaving the open one (`app/src/lib/shows.ts`), and quitting (the Tauri
//! app's `close.rs` with `listenAsMain`'s close question).
//!
//! Replacing the open show and quitting ask first in show mode, while cues run or files are copied in, or with unsaved
//! changes (`replaceShow`, the `LeaveDialog`, [`crate::dialogs::leave`]). What leaving would interrupt is asked of the
//! show thread (`CloseCheck`), behind whatever the field being typed in sent as it was left, so the answer has it. A
//! show thread that does not answer in time counts as something running: closing never ends a performance unasked.
//! Before the program ends, the settings and autosave writes still queued are flushed.

use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::Duration;

use gpui_kit::{App, AsyncApp, Entity, Task, Window};
use jq_backend::backend::{CloseCheck, Request};
use jq_backend::error::{AppError, Error};
use jq_backend::save_as::{MediaChoice, save_as};
use jq_show::SHOW_FILE_EXTENSION;

use crate::dialogs::question::{Answer, Ask};
use crate::i18n::t;
use crate::pick::{self, Filter, Pick};
use crate::store::Store;
use crate::widgets::commit_typing;

/// How long the show thread has to say what closing would interrupt.
const CHECK_TIMEOUT: Duration = Duration::from_secs(2);
/// How long the writes still queued may take on quitting.
const FLUSH_TIMEOUT: Duration = Duration::from_secs(10);

/// What leaving does to the program.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LeaveKind {
    /// The program ends (closing the window, "Quit").
    Quit,
    /// Another show replaces the open one.
    Switch,
}

/// Leaves, saving first if asked (`true`); a failure keeps the show open, and leaving can be tried again.
pub type Proceed = Rc<dyn Fn(bool, &mut App) -> Task<Result<(), Error>>>;

/// A pending question before the show is closed or replaced (`Leaving`).
pub struct Leaving {
    pub kind: LeaveKind,
    pub check: CloseCheck,
    pub proceed: Proceed,
}

/// Opens a show: what replaces the open one, answered once it is open.
type Load = Rc<dyn Fn(&mut App) -> Task<Result<(), Error>>>;

/// Whether leaving asks first.
pub fn asks(check: &CloseCheck) -> bool {
    check.show_mode || check.dirty || check.running > 0 || check.imports > 0
}

/// The check that stands for a show thread that does not answer: something may be running.
const UNANSWERED: CloseCheck =
    CloseCheck { show_mode: true, show_mode_locked: true, dirty: false, running: 1, imports: 0 };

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

fn store_shows_dir(store: &Entity<Store>, cx: &App) -> Option<PathBuf> {
    store.read(cx).show.as_ref().and_then(|show| shows_dir(&show.view.path))
}

/// The show's name for a path chosen in a save dialog (`showName`): its file name without a show file's extension.
pub fn show_name(path: &Path) -> String {
    let name = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
    let suffix = format!(".{SHOW_FILE_EXTENSION}");
    match name.len().checked_sub(suffix.len()) {
        Some(cut) if name.is_char_boundary(cut) && name[cut..].eq_ignore_ascii_case(&suffix) => {
            name[..cut].to_owned()
        }
        _ => name,
    }
}

/// Runs `task` unless another one is under way (`exclusive`), so a slow load cannot be started twice. What is typed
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

/// Replaces the open show with what `load` opens (`replaceShow`). Asks first where leaving would interrupt
/// something; a refusal is an error notice.
async fn replace_show(store: Entity<Store>, load: Load, cx: &mut AsyncApp) {
    let check = cx.update(|cx| close_check(&store, cx)).await;
    if let Some(check) = check.filter(asks) {
        let proceed = switch_proceed(store.clone(), load);
        store.update(cx, |store, cx| store.leave(Leaving { kind: LeaveKind::Switch, check, proceed }, cx));
        return;
    }
    if let Err(e) = cx.update(|cx| load(cx)).await {
        store.update(cx, |store, cx| store.fail(&e, cx));
    }
}

/// Saves if asked, then loads; a show is being opened meanwhile (confirmed after [`exclusive`] has returned, so it
/// locks again itself).
fn switch_proceed(store: Entity<Store>, load: Load) -> Proceed {
    Rc::new(move |save, cx| {
        set_opening(&store, true, cx);
        let saved = save.then(|| store.read(cx).request(Request::Save, cx));
        let (store, load) = (store.clone(), load.clone());
        cx.spawn(async move |cx| {
            let result = match saved {
                Some(saved) => answered(saved.await).map(drop),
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

/// A [`Load`] that sends `make`'s request and waits for its answer.
fn load(store: &Entity<Store>, make: impl Fn(jq_backend::backend::Reply) -> Request + 'static) -> Load {
    let store = store.clone();
    Rc::new(move |cx| {
        let answer = store.read(cx).request(&make, cx);
        cx.spawn(async move |_| answered(answer.await).map(drop))
    })
}

/// Picks a show file with the system's picker (`pickShowFile`: show files only, starting in [`shows_dir`]) and opens
/// it in place of the open show (`openShow`).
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
            replace_show(store, open, cx).await;
        })
    });
}

/// Opens a show file chosen outside the program (the start screen's offer of the last show) in place of the open show
/// (`openShowFile`). Left alone while the program is about to close.
pub fn open_show_file(store: &Entity<Store>, path: PathBuf, window: &mut Window, cx: &mut App) {
    if store.read(cx).quitting {
        return;
    }
    exclusive(store, window, cx, |_, cx| {
        let open = load(store, move |reply| Request::Open(path.clone(), reply));
        let store = store.clone();
        cx.spawn(async move |cx| replace_show(store, open, cx).await)
    });
}

/// Picks a folder with the system's picker and creates the show `name` in a show folder of its own there
/// (`create_folder`) or directly there (`newShow`, the start screen).
pub fn new_show(store: &Entity<Store>, name: String, create_folder: bool, window: &mut Window, cx: &mut App) {
    exclusive(store, window, cx, |window, cx| {
        let title = if create_folder { t!("shows.pick_dir_folder") } else { t!("shows.pick_dir_files") };
        let pick = Pick { title: Some(title), filter: None, start: store_shows_dir(store, cx) };
        let chosen = pick::folder(store, pick, window, cx);
        let store = store.clone();
        cx.spawn(async move |cx| {
            let Some(dir) = chosen.await else {
                return;
            };
            let new = load(&store, move |reply| Request::New {
                dir: dir.clone(),
                name: name.clone(),
                create_folder,
                reply,
            });
            replace_show(store, new, cx).await;
        })
    });
}

/// Asks for the new show's place and name in one save dialog, then whether it gets a show folder of its own, and
/// creates it in place of the open show (`createShow`).
pub fn create_show(store: &Entity<Store>, window: &mut Window, cx: &mut App) {
    exclusive(store, window, cx, |window, cx| {
        let start = store_shows_dir(store, cx);
        let pick = Pick { title: Some(t!("shows.new_title")), filter: None, start };
        let chosen = pick::save(store, pick, t!("shows.new_name"), window, cx);
        let store = store.clone();
        cx.spawn(async move |cx| {
            let Some(path) = chosen.await else {
                return;
            };
            let ask = Ask {
                title: t!("shows.new_title"),
                text: t!("shows.new_where"),
                answers: vec![
                    Answer::new(t!("common.cancel")),
                    Answer::new(t!("shows.new_here")),
                    Answer::focused(t!("shows.new_folder")),
                ],
                escape: Some(0),
            };
            let create_folder = match store.update(cx, |store, cx| store.ask(ask, cx)).await {
                Some(1) => false,
                Some(2) => true,
                _ => return,
            };
            let (dir, name) = (path.parent().map(Path::to_path_buf).unwrap_or_default(), show_name(&path));
            let new = load(&store, move |reply| Request::New {
                dir: dir.clone(),
                name: name.clone(),
                create_folder,
                reply,
            });
            replace_show(store, new, cx).await;
        })
    });
}

/// Saves the open show in a new show folder, asked for like a new show, after asking whether its media are copied
/// along or the current media folder is linked (`saveShowAs`). Not in show mode.
pub fn save_show_as(store: &Entity<Store>, window: &mut Window, cx: &mut App) {
    let Some(show) = store.read(cx).show.as_ref() else {
        return;
    };
    if show.view.settings.show_mode {
        return;
    }
    let suggested = t!("shows.copy_name", name = show.view.name.clone());
    exclusive(store, window, cx, |window, cx| {
        let start = store_shows_dir(store, cx);
        let pick = Pick { title: Some(t!("shows.save_as_title")), filter: None, start };
        let chosen = pick::save(store, pick, suggested, window, cx);
        let store = store.clone();
        cx.spawn(async move |cx| {
            let Some(path) = chosen.await else {
                return;
            };
            let ask = Ask {
                title: t!("shows.media_title"),
                text: t!("shows.media_text"),
                answers: vec![
                    Answer::new(t!("common.cancel")),
                    Answer::new(t!("shows.media_link")),
                    Answer::focused(t!("shows.media_copy")),
                ],
                escape: Some(0),
            };
            let media = match store.update(cx, |store, cx| store.ask(ask, cx)).await {
                Some(1) => MediaChoice::Link,
                Some(2) => MediaChoice::Copy,
                _ => return,
            };
            let (dir, name) = (path.parent().map(Path::to_path_buf).unwrap_or_default(), show_name(&path));
            let backend = store.update(cx, |store, cx| {
                store.saving_as = true;
                cx.notify();
                store.backend().clone()
            });
            // Copying may take long: off the UI thread.
            let saved =
                cx.background_executor().spawn(async move { save_as(&backend, &dir, &name, media) }).await;
            store.update(cx, |store, cx| {
                store.saving_as = false;
                if let Err(e) = saved {
                    store.fail(&e, cx);
                }
                cx.notify();
            });
        })
    });
}

/// Closing the window or "Quit": asks first where that would interrupt something (`close_requested`), else ends the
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
            store.update(cx, |store, cx| store.leave(Leaving { kind: LeaveKind::Quit, check, proceed }, cx));
        }
        None => exit(&store, cx).await,
    })
    .detach();
}

/// Saves (only quitting if that works) or drops the autosave, then ends the program (`confirm_close`).
fn quit_proceed(store: Entity<Store>) -> Proceed {
    Rc::new(move |save, cx| {
        let answer = if save {
            store.read(cx).request(Request::Save, cx)
        } else {
            store.read(cx).request(Request::DiscardAutosave, cx)
        };
        let store = store.clone();
        cx.spawn(async move |cx| {
            answered(answer.await)?;
            exit(&store, cx).await;
            Ok(())
        })
    })
}

/// Ends the program once the settings and autosave writes still queued are on disk. If the disk does not respond
/// within [`FLUSH_TIMEOUT`], the operator decides (`flush_writes`): wait longer (also Esc) or quit and possibly lose
/// them.
async fn exit(store: &Entity<Store>, cx: &mut AsyncApp) {
    // A resize still waiting to be stored goes first, into the writes flushed below.
    store.update(cx, |store, cx| store.flush_layout(cx)).await;
    cx.update(crate::main_window::flush);
    if let Some(writer) = store.read_with(cx, |store, _| store.writer()) {
        loop {
            let writer = writer.clone();
            if cx.background_executor().spawn(async move { writer.flush(FLUSH_TIMEOUT) }).await {
                break;
            }
            let question = Ask {
                title: t!("leave.writes_pending_title"),
                text: t!("leave.writes_pending"),
                answers: vec![
                    Answer::focused(t!("leave.keep_waiting")),
                    Answer::danger(t!("leave.quit_now")),
                ],
                escape: Some(0),
            };
            if store.update(cx, |store, cx| store.ask(question, cx)).await == Some(1) {
                break;
            }
        }
    }
    cx.update(|cx| cx.quit());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn show_pickers_start_beside_the_show_folder() {
        assert_eq!(shows_dir("/shows/Hamlet/Hamlet.jqshow"), Some(PathBuf::from("/shows")));
        assert_eq!(shows_dir("/shows/Hamlet/old.jqshow"), Some(PathBuf::from("/shows/Hamlet")));
        assert_eq!(shows_dir(""), None);
    }

    #[test]
    fn a_new_show_is_named_after_the_chosen_file_without_its_extension() {
        assert_eq!(show_name(Path::new("/shows/Hamlet")), "Hamlet");
        assert_eq!(show_name(Path::new("/shows/Hamlet.jqshow")), "Hamlet");
        assert_eq!(show_name(Path::new("/shows/Hamlet.JQSHOW")), "Hamlet");
        assert_eq!(show_name(Path::new("/shows/Hamlet 2.0")), "Hamlet 2.0");
        assert_eq!(show_name(Path::new("/shows/Ü.jqshow")), "Ü");
    }

    #[test]
    fn leaving_asks_with_changes_in_show_mode_and_while_something_runs() {
        let calm =
            CloseCheck { show_mode: false, show_mode_locked: false, dirty: false, running: 0, imports: 0 };
        assert!(!asks(&calm));
        assert!(asks(&CloseCheck { dirty: true, ..calm }));
        assert!(asks(&CloseCheck { show_mode: true, ..calm }));
        assert!(asks(&CloseCheck { running: 2, ..calm }));
        assert!(asks(&CloseCheck { imports: 1, ..calm }));
        assert!(asks(&UNANSWERED), "a show thread that does not answer may be running cues");
    }
}
