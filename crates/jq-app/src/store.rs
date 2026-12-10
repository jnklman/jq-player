//! The UI's copy of what the backend last sent, shared by all views: the open show and the runtime state, replaced
//! by every event (the UI holds no show state of its own), and the layout of the current mode, read from the
//! settings. Besides, the window's own view state that several regions share: the cue list's selection. Views
//! observe it; requests go to the show thread through [`Store::act`], edits through [`Store::edit`].

use gpui_kit::{App, Context, Entity, EventEmitter, Task};
use jq_backend::backend::{Reply, Request};
use jq_backend::channel::Backend;
use jq_backend::error::Error;
use jq_backend::library::{Libraries, LibrariesView};
use jq_backend::recent::{RecentShow, RecentShows};
use jq_backend::remote::{Registry, RemoteStatus};
use jq_backend::session::EditOp;
use jq_backend::writer::Writer;
use jq_core::{Action, NewShowOptions, Notice, SelectionMode};
use jq_show::CueId;

use crate::board::Pick;
use crate::bridge::Inbox;
use crate::dialogs::DialogKind;
use crate::dialogs::clash::{Choices, Clash};
use crate::dialogs::question::Ask;
use crate::layout::{self, Layout, Mode};
use crate::model::{RunState, ShowModel};
use crate::notices::{Shelf, WARNING_TIME};
use crate::selection::{Move, Selection, selection_follows};
use crate::shows::Leaving;

/// Wait after the last resize before storing the layout.
const LAYOUT_SAVE_DELAY: std::time::Duration = std::time::Duration::from_millis(400);

/// What runs once the view showing an edit has arrived: given the store with that view.
type AfterEdit = Box<dyn FnOnce(&mut Store, &mut Context<Store>)>;

pub struct Store {
    backend: Backend,
    pub show: Option<ShowModel>,
    pub state: RunState,
    /// The current mode's layout: the stored one, changed here first and then stored ([`Store::change_layout`],
    /// [`Store::change_layout_later`]).
    pub layout: Layout,
    /// The mode and stored layouts the layout was last read from: read again only when they change, so a show event
    /// that leaves them alone keeps a layout whose change is still on its way.
    layout_seen: Option<(Mode, Option<serde_json::Value>)>,
    /// A resize waits [`LAYOUT_SAVE_DELAY`] to be stored, so dragging a divider (or moving a panel window) stores once.
    layout_save: Option<Task<()>>,
    /// The notices on screen.
    pub notices: Shelf,
    /// The web remote's server and devices.
    pub remote: RemoteStatus,
    /// Where the web remote's devices are let in, given roles and removed.
    registry: Option<Registry>,
    /// Rejections of commands answered off the UI thread, until [`Store::watch_failures`] shows them.
    failures: (async_channel::Sender<Error>, async_channel::Receiver<Error>),
    /// The cue list's selection (view state of this window).
    pub selection: Selection,
    /// What is selected on the soundboard (edit mode); while something is, the list's selection is not the one the
    /// inspector and the keys go by.
    pub board: Option<Pick>,
    /// Waiting for the view of the revision a command answered with.
    after_edit: Vec<(u64, AfterEdit)>,
    /// Questions waiting for the main view to put them on screen.
    pub asked: Vec<Asked>,
    /// A show is being picked, created or opened: one at a time.
    pub opening: bool,
    /// The show is being saved as a new one.
    pub saving_as: bool,
    /// Closing the window is being checked or asked about: one question at a time, however often × is clicked.
    pub quitting: bool,
    /// The show the start screen offers to open; taken when it asks.
    pub startup_offer: Option<std::path::PathBuf>,
    /// How the last new show was created, as the program started; once a show is open its settings say it
    /// ([`Store::new_show_options`]).
    pub new_show: NewShowOptions,
    /// A cue library file to show to be installed, taken by its dialog
    /// ([`DialogKind::LibraryImport`]).
    pub library_import: Option<std::path::PathBuf>,
    /// Where the settings and autosave writes go, flushed before the program ends.
    writer: Option<Writer>,
    /// The cue libraries, read and changed in place: they live in memory.
    libraries: Option<std::sync::Arc<Libraries>>,
    /// The shows opened last, read and changed in place; `None` in tests that have none.
    recent: Option<std::sync::Arc<RecentShows>>,
    /// The libraries as last listed, kept current by their changes.
    pub library_view: Option<LibrariesView>,
}

/// A question a region asks the operator, with where its answer goes; a dialog closed without an answer drops the
/// sender, which reads as no answer.
pub enum Asked {
    /// `ask`: the index of the answer.
    Question(Ask, async_channel::Sender<usize>),
    /// Asks what to do with files whose names are taken: a choice per clashing file, `None` if cancelled.
    Clashes(Vec<Clash>, async_channel::Sender<Option<Choices>>),
    /// Whether to leave the show (the leave dialog).
    Leave(Leaving),
}

/// How the cue list scrolls to a row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scroll {
    Instant,
    Smooth,
}

/// What views react to beyond a redraw.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StoreEvent {
    /// Show this cue's row (the selection moved there, it was added or pasted), `Smooth` after pasting, duplicating,
    /// grouping and adding.
    Reveal(CueId, Scroll),
    /// The "Go to" key: the cue list's field takes the focus.
    FocusGoto,
    /// The Menu key: the cue list, or the soundboard where something of it is selected, opens its context menu there.
    CueMenu,
    /// Open this dialog (the main view does, on the window's dialog host).
    OpenDialog(DialogKind),
    /// A question waits in [`Store::asked`] (the main view puts it on its dialog host).
    Ask,
    /// The open show was closed or another opened in its place: what belongs to the old one closes.
    ShowReplaced,
}

impl EventEmitter<StoreEvent> for Store {}

impl Store {
    pub fn new(backend: Backend, show: Option<ShowModel>) -> Self {
        let layout = Self::layout_of(show.as_ref());
        let layout_seen = Self::layout_key(show.as_ref());
        Self {
            backend,
            show,
            state: RunState::default(),
            layout,
            layout_seen,
            layout_save: None,
            notices: Shelf::default(),
            remote: RemoteStatus::default(),
            registry: None,
            failures: async_channel::unbounded(),
            selection: Selection::default(),
            board: None,
            after_edit: Vec::new(),
            asked: Vec::new(),
            opening: false,
            saving_as: false,
            quitting: false,
            startup_offer: None,
            new_show: NewShowOptions::default(),
            library_import: None,
            writer: None,
            libraries: None,
            recent: None,
            library_view: None,
        }
    }

    /// With the cue libraries, as they are now.
    pub fn with_libraries(mut self, libraries: std::sync::Arc<Libraries>) -> Self {
        self.library_view = Some(libraries.view());
        self.libraries = Some(libraries);
        self
    }

    /// With the list of the shows opened last.
    pub fn with_recent(mut self, recent: std::sync::Arc<RecentShows>) -> Self {
        self.recent = Some(recent);
        self
    }

    /// The shows opened last but for the open one, most recent first.
    pub fn recent_shows(&self) -> Vec<RecentShow> {
        let mut shows = self.recent.as_ref().map(|recent| recent.list()).unwrap_or_default();
        if let Some(open) = &self.show {
            shows.retain(|show| show.path != open.view.path);
        }
        shows
    }

    /// Takes a show off the list of those opened last.
    pub fn forget_show(&mut self, path: &std::path::Path, cx: &mut Context<Self>) {
        if let Some(recent) = &self.recent {
            recent.remove(path);
            cx.notify();
        }
    }

    /// Empties the list of the shows opened last, but for the open one.
    pub fn clear_recent_shows(&mut self, cx: &mut Context<Self>) {
        if let Some(recent) = &self.recent {
            recent.clear(self.show.as_ref().map(|show| show.view.path.as_path()));
            cx.notify();
        }
    }

    /// The cue libraries; `None` in tests that have none.
    pub fn libraries(&self) -> Option<&std::sync::Arc<Libraries>> {
        self.libraries.as_ref()
    }

    /// Changes the cue libraries or their preferences (a favorite, …) and shows them as they are then; a refusal is
    /// an error notice. Their change event brings the same view again.
    pub fn change_libraries(
        &mut self,
        change: impl FnOnce(&Libraries) -> Result<(), Error>,
        cx: &mut Context<Self>,
    ) {
        let Some(libraries) = self.libraries.clone() else {
            return;
        };
        match change(&libraries) {
            Ok(()) => {
                self.library_view = Some(libraries.view());
                cx.notify();
            }
            Err(e) => self.fail(e, cx),
        }
    }

    /// With the writer of the settings and autosave, which [`Store::writer`] gives for flushing on exit.
    pub fn with_writer(mut self, writer: Writer) -> Self {
        self.writer = Some(writer);
        self
    }

    pub fn writer(&self) -> Option<Writer> {
        self.writer.clone()
    }

    /// Asks whether to leave the show.
    pub fn leave(&mut self, leaving: Leaving, cx: &mut Context<Self>) {
        self.asked.push(Asked::Leave(leaving));
        cx.emit(StoreEvent::Ask);
    }

    /// With the web remote's devices, as they are now.
    pub fn with_registry(mut self, registry: Registry) -> Self {
        self.remote = registry.status();
        self.registry = Some(registry);
        self
    }

    /// Changes the web remote's devices (role, preview, removal); applied at once, in show mode too. A refusal is an
    /// error notice.
    pub fn change_remote(
        &mut self,
        change: impl FnOnce(&Registry) -> Result<(), Error>,
        cx: &mut Context<Self>,
    ) {
        if let Some(Err(e)) = self.registry.as_ref().map(change) {
            self.fail(e, cx);
        }
    }

    /// The machine's selection mode.
    pub fn selection_mode(&self) -> SelectionMode {
        self.show.as_ref().map_or_else(SelectionMode::default, |show| show.view.settings.selection_mode)
    }

    /// The selected cues of the main list, in list order.
    pub fn selected(&self) -> Vec<CueId> {
        self.show.as_ref().map_or_else(Vec::new, |show| self.selection.ids(show.cues()))
    }

    fn send_action(&self, action: Option<Action>) {
        if let Some(action) = action {
            self.act(action);
        }
    }

    /// Selects one cue or none.
    pub fn select(&mut self, id: Option<CueId>, cx: &mut Context<Self>) {
        self.board = None;
        let action = self.selection.select(id, self.selection_mode(), self.state.playhead);
        self.send_action(action);
        cx.notify();
    }

    /// Selects these cues, the first the selected one.
    pub fn select_all(&mut self, ids: &[CueId], cx: &mut Context<Self>) {
        self.board = None;
        self.selection.select_all(ids);
        cx.notify();
    }

    /// Ctrl-click.
    pub fn toggle_selected(&mut self, id: CueId, cx: &mut Context<Self>) {
        self.board = None;
        self.selection.toggle(id);
        cx.notify();
    }

    /// Shift-click.
    pub fn extend_selection(&mut self, to: CueId, cx: &mut Context<Self>) {
        self.board = None;
        let mode = self.selection_mode();
        let Some(show) = self.show.as_ref() else {
            return;
        };
        let action = self.selection.extend(to, show.cues(), mode, self.state.playhead);
        self.send_action(action);
        cx.notify();
    }

    /// Selects a scene marker with its cues.
    pub fn select_scene(&mut self, id: CueId, cx: &mut Context<Self>) {
        self.board = None;
        if let Some(show) = self.show.as_ref() {
            self.selection.select_scene(id, show.cues());
            cx.notify();
        }
    }

    /// The selection keys; the row the selection reaches scrolls into view.
    pub fn move_selection(&mut self, to: Move, extend: bool, cx: &mut Context<Self>) {
        self.board = None;
        let mode = self.selection_mode();
        let Some(show) = self.show.as_ref() else {
            return;
        };
        let (action, reveal) = self.selection.move_by(to, extend, show.cues(), mode, self.state.playhead);
        self.send_action(action);
        if let Some(id) = reveal {
            cx.emit(StoreEvent::Reveal(id, Scroll::Instant));
        }
        cx.notify();
    }

    /// The "Go to" field: whether there is a cue with the number.
    pub fn goto_cue(&mut self, number: &str, cx: &mut Context<Self>) -> bool {
        let mode = self.selection_mode();
        let Some(show) = self.show.as_ref() else {
            return false;
        };
        let Some((action, id)) = self.selection.goto(number, show.cues(), mode, self.state.playhead) else {
            return false;
        };
        self.board = None;
        self.send_action(action);
        cx.emit(StoreEvent::Reveal(id, Scroll::Instant));
        cx.notify();
        true
    }

    /// Shows a notice from the backend; a warning goes away by itself.
    pub fn notify(&mut self, notice: Notice, cx: &mut Context<Self>) {
        let id = self.notices.notify(notice);
        self.expire(id, cx);
        cx.notify();
    }

    /// Shows a warning of the UI's own: the text of `key`, worded when drawn.
    pub fn warn(&mut self, key: &'static str, cx: &mut Context<Self>) {
        let id = self.notices.warn(key);
        self.expire(id, cx);
        cx.notify();
    }

    /// [`Store::warn`] with values filled into the text (`library.installed` with the name).
    pub fn warn_with(
        &mut self,
        key: &'static str,
        args: Vec<(&'static str, String)>,
        cx: &mut Context<Self>,
    ) {
        let id = self.notices.warn_with(key, args);
        self.expire(id, cx);
        cx.notify();
    }

    /// Shows an info notice of the UI's own, perhaps with a link (the update found at start); it stays until dismissed.
    pub fn inform(
        &mut self,
        key: &'static str,
        args: Vec<(&'static str, String)>,
        link: Option<(&'static str, crate::notices::Link)>,
        cx: &mut Context<Self>,
    ) {
        self.notices.inform(key, args, link);
        cx.notify();
    }

    /// Shows an error of the UI's own: the text of `key`, worded when drawn.
    pub fn fail_key(&mut self, key: &'static str, cx: &mut Context<Self>) {
        self.fail_with(key, Vec::new(), cx);
    }

    /// [`Store::fail_key`] with values filled into the text.
    pub fn fail_with(
        &mut self,
        key: &'static str,
        args: Vec<(&'static str, String)>,
        cx: &mut Context<Self>,
    ) {
        self.notices.fail_with(key, args);
        cx.notify();
    }

    /// Shows the rejection of a command as an error notice.
    pub fn fail(&mut self, error: impl Into<Error>, cx: &mut Context<Self>) {
        self.notices.fail(error.into());
        cx.notify();
    }

    /// Takes a warning away after [`WARNING_TIME`]; errors stay until dismissed.
    fn expire(&self, id: u64, cx: &mut Context<Self>) {
        use crate::notices::Level;
        if !self.notices.shown().iter().any(|notice| notice.id == id && notice.level == Level::Warning) {
            return;
        }
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(WARNING_TIME).await;
            let _ = this.update(cx, |store, cx| store.dismiss(id, cx));
        })
        .detach();
    }

    pub fn dismiss(&mut self, id: u64, cx: &mut Context<Self>) {
        self.notices.dismiss(id);
        cx.notify();
    }

    /// Shows what [`Store::send`] finds refused, from the UI thread (call once, with the window's store).
    pub fn watch_failures(store: &Entity<Store>, cx: &mut App) {
        let failures = store.read(cx).failures.1.clone();
        let store = store.downgrade();
        cx.spawn(async move |cx| {
            while let Ok(error) = failures.recv().await {
                if store.update(cx, |store, cx| store.fail(error, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    /// Sends an edit; once the view showing it has arrived, `then` runs with it (not at all if the edit was refused,
    /// which is shown as an error notice).
    pub fn edit(
        &self,
        op: EditOp,
        then: impl FnOnce(&mut Store, &mut Context<Store>) + 'static,
        cx: &mut Context<Self>,
    ) {
        self.edit_or(op, then, |_, _| {}, cx);
    }

    /// [`Store::edit`] that also says when the edit was refused: `refused` runs after the
    /// refusal is shown, never at once (always from a task, outside any update but the store's).
    pub fn edit_or(
        &self,
        op: EditOp,
        then: impl FnOnce(&mut Store, &mut Context<Store>) + 'static,
        refused: impl FnOnce(&mut Store, &mut Context<Store>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let op = Box::new(op);
        // Quick steps of a number field are taken back together.
        let answer = match crate::widgets::step_run(cx) {
            Some(run) => self.request(|reply| Request::EditInRun(op, run, reply), cx),
            None => self.request(|reply| Request::Edit(op, reply), cx),
        };
        cx.spawn(async move |this, cx| {
            let revision = match answer.await {
                Some(Ok(revision)) => revision,
                Some(Err(e)) => {
                    let _ = this.update(cx, |store, cx| {
                        store.fail(e, cx);
                        refused(store, cx);
                    });
                    return;
                }
                None => return,
            };
            let _ = this.update(cx, |store, cx| store.when_shown(revision, then, cx));
        })
        .detach();
    }

    /// Runs `then` once the view of `revision` (a command's answer) has arrived, at once if it has.
    pub fn when_shown(
        &mut self,
        revision: u64,
        then: impl FnOnce(&mut Store, &mut Context<Store>) + 'static,
        cx: &mut Context<Self>,
    ) {
        if self.show.as_ref().is_some_and(|show| show.revision >= revision) {
            then(self, cx);
        } else {
            self.after_edit.push((revision, Box::new(then)));
        }
    }

    /// Takes a new view: forgets selected cues that are gone and runs what waited for it.
    pub fn set_show(&mut self, model: Option<ShowModel>, cx: &mut Context<Self>) {
        let following = selection_follows(self.selection_mode());
        if model.is_none() {
            // The show was closed: nothing can be stored any more, nothing runs, and the next new show starts from what
            // its settings say.
            self.layout_save = None;
            self.new_show = self.new_show_options();
            self.state = RunState::default();
        }
        let seen = Self::layout_key(model.as_ref());
        if seen != self.layout_seen {
            // A resize waiting to be stored belongs to the layout it was made in.
            if self.layout_seen.as_ref().map(|(mode, _)| *mode) != seen.as_ref().map(|(mode, _)| *mode) {
                self.flush_layout(cx).detach();
            }
            if self.layout_save.is_none() {
                self.layout = Self::layout_of(model.as_ref());
            }
            self.layout_seen = seen;
        }
        let old = std::mem::replace(&mut self.show, model);
        self.settle_pick(old.as_ref().map(|old| &old.view.show));
        let Some(show) = self.show.as_ref() else {
            self.selection = Selection::default();
            self.after_edit.clear();
            return;
        };
        self.selection.prune(show.cues());
        if selection_follows(self.selection_mode()) && !following {
            self.selection.select(self.state.playhead, SelectionMode::Separate, None);
        }
        let revision = show.revision;
        let (due, waiting): (Vec<_>, Vec<_>) =
            std::mem::take(&mut self.after_edit).into_iter().partition(|(wanted, _)| *wanted <= revision);
        self.after_edit = waiting;
        for (_, then) in due {
            then(self, cx);
        }
    }

    fn layout_key(show: Option<&ShowModel>) -> Option<(Mode, Option<serde_json::Value>)> {
        show.map(|show| (show.mode(), show.view.settings.layout.clone()))
    }

    /// Changes the current mode's layout and stores it at once (a choice in the layout menu, a moved panel), if
    /// `change` changed anything.
    pub fn change_layout(&mut self, change: impl FnOnce(&mut Layout) -> bool, cx: &mut Context<Self>) {
        if self.show.is_none() || !change(&mut self.layout) {
            return;
        }
        cx.notify();
        self.layout_save = None;
        self.store_layout(cx).detach();
    }

    /// New sizes of the split at `path` (a divider dragged or moved with the keys), stored once they stay still
    /// for a moment.
    pub fn resize_layout(&mut self, path: &[usize], sizes: Vec<f64>, cx: &mut Context<Self>) {
        self.change_layout_later(|layout| layout.resize(path, sizes), cx);
    }

    /// Changes the current mode's layout and stores it once it stays still for a moment (a divider dragged, a panel
    /// window moved, an overlay's opacity slid), if `change` changed anything.
    pub fn change_layout_later(&mut self, change: impl FnOnce(&mut Layout) -> bool, cx: &mut Context<Self>) {
        if self.show.is_none() || !change(&mut self.layout) {
            return;
        }
        cx.notify();
        self.layout_save = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(LAYOUT_SAVE_DELAY).await;
            let _ = this.update(cx, |store, cx| store.flush_layout(cx).detach());
        }));
    }

    /// Stores a resize still waiting to be stored right away; done once the show thread has it.
    pub fn flush_layout(&mut self, cx: &mut Context<Self>) -> Task<()> {
        if self.layout_save.take().is_none() {
            return Task::ready(());
        }
        self.store_layout(cx)
    }

    /// Sends the current mode's layout to be stored with the machine settings.
    fn store_layout(&self, cx: &App) -> Task<()> {
        let Some(show) = self.show.as_ref() else {
            return Task::ready(());
        };
        let stored = layout::stored_with(show.view.settings.layout.as_ref(), show.mode(), &self.layout);
        let answer = self.request(|reply| Request::SetLayout(Some(stored), reply), cx);
        let failures = self.failures.0.clone();
        cx.background_executor().spawn(async move {
            if let Some(Err(e)) = answer.await {
                let _ = failures.try_send(e);
            }
        })
    }

    fn layout_of(show: Option<&ShowModel>) -> Layout {
        match show {
            Some(show) => layout::restore(show.view.settings.layout.as_ref(), show.mode()),
            None => layout::default_layout(Mode::Show),
        }
    }

    /// Shows a cue library file to be installed.
    pub fn import_library(&mut self, path: std::path::PathBuf, cx: &mut Context<Self>) {
        self.library_import = Some(path);
        self.open_dialog(DialogKind::LibraryImport, cx);
    }

    /// What a new show starts from: how the last one was created.
    pub fn new_show_options(&self) -> NewShowOptions {
        self.show.as_ref().map_or(&self.new_show, |show| &show.view.settings.new_show).clone()
    }

    /// Opens a dialog.
    pub fn open_dialog(&mut self, kind: DialogKind, cx: &mut Context<Self>) {
        cx.emit(StoreEvent::OpenDialog(kind));
    }

    /// Another show is open now, or none ([`StoreEvent::ShowReplaced`]); questions still waiting were about the old one
    /// and go unanswered.
    pub fn show_replaced(&mut self, cx: &mut Context<Self>) {
        self.asked.retain(|asked| matches!(asked, Asked::Leave(_)));
        cx.emit(StoreEvent::ShowReplaced);
    }

    /// Asks in a question dialog; the answer's index, `None` if the dialog went without one.
    pub fn ask(&mut self, ask: Ask, cx: &mut Context<Self>) -> impl Future<Output = Option<usize>> + use<> {
        let (sender, answer) = async_channel::bounded(1);
        self.asked.push(Asked::Question(ask, sender));
        cx.emit(StoreEvent::Ask);
        async move { answer.recv().await.ok() }
    }

    /// Asks what to do with each file whose name is taken; `None` if cancelled.
    pub fn ask_clashes(
        &mut self,
        clashes: Vec<Clash>,
        cx: &mut Context<Self>,
    ) -> impl Future<Output = Option<Choices>> + use<> {
        let (sender, answer) = async_channel::bounded(1);
        self.asked.push(Asked::Clashes(clashes, sender));
        cx.emit(StoreEvent::Ask);
        async move { answer.recv().await.ok().flatten() }
    }

    /// The way into the show thread's queue, for work that waits for it off the UI thread ("save as").
    pub fn backend(&self) -> &Backend {
        &self.backend
    }

    /// Fire and forget: the show thread never answers an action.
    pub fn act(&self, action: Action) {
        let _ = self.backend.send(Request::Action(action));
    }

    /// A request that has no answer (a stopwatch's action), fire and forget.
    pub fn post(&self, request: Request) {
        let _ = self.backend.send(request);
    }

    /// Sends a request that answers (`make` puts the reply channel in); the answer is awaited off the UI thread, so
    /// the UI never waits for the show thread. `None`: the show thread has ended. What the request changes arrives
    /// as the next `show`/`state` event anyway; the task is for what the answer itself says.
    pub fn request<T: Send + 'static>(
        &self,
        make: impl FnOnce(Reply<T>) -> Request,
        cx: &App,
    ) -> Task<Option<Result<T, Error>>> {
        let (reply, answer) = std::sync::mpsc::channel();
        if self.backend.send(make(reply)).is_err() {
            return Task::ready(None);
        }
        cx.background_executor().spawn(async move { answer.recv().ok() })
    }

    /// [`Store::request`] whose answer only matters when it is a refusal, which is shown as an error notice.
    pub fn send<T: Send + 'static>(&self, make: impl FnOnce(Reply<T>) -> Request, cx: &App) {
        let answer = self.request(make, cx);
        let failures = self.failures.0.clone();
        cx.background_executor()
            .spawn(async move {
                if let Some(Err(e)) = answer.await {
                    let _ = failures.try_send(e);
                }
            })
            .detach();
    }

    pub fn receive(&mut self, inbox: Inbox, cx: &mut Context<Self>) {
        let following = selection_follows(self.selection_mode());
        if let Some(show) = inbox.show {
            self.set_show(ShowModel::of(show), cx);
        }
        if let Some((state, at)) = inbox.state {
            let (before, page) = (self.state.playhead, self.state.page);
            self.state = RunState::new(state, at);
            if self.state.page != page {
                self.page_opened(self.state.page);
            }
            let playhead = self.state.playhead;
            // The selection follows the playhead: whenever it moves (or the mode is chosen), its cue is selected; past
            // the end, none is.
            let now_following = selection_follows(self.selection_mode());
            if now_following && (playhead != before || !following) {
                self.selection.select(playhead, SelectionMode::Separate, None);
            }
        }
        if let Some(remote) = inbox.remote {
            self.remote = remote;
        }
        if let Some(view) = inbox.libraries {
            self.library_view = Some(view);
        }
        if let Some(offer) = inbox.offer {
            // If the start screen has not asked yet.
            self.startup_offer.get_or_insert(offer);
        }
        for notice in inbox.notices {
            self.notify(notice, cx);
        }
        if inbox.language {
            // Every text is read again.
            cx.refresh_windows();
        }
        cx.notify();
    }
}
