//! The UI's copy of what the backend last sent, shared by all views: the open show and the runtime state, replaced
//! by every event (the UI holds no show state of its own), and the layout of the current mode, read from the
//! settings. Besides, the window's own view state that several regions share: the cue list's selection and which groups
//! it shows open. Views observe it; a second store shows the working copy of a trigger's own cue ([`Store::on_copy`]).
//! Requests go to the show thread through [`Store::act`], edits through [`Store::edit`].

mod on_copy;

use gpui_kit::{App, Context, Entity, EventEmitter, Task};
use jq_backend::backend::{Reply, Request};
use jq_backend::channel::Backend;
use jq_backend::library::{Libraries, LibrariesView};
use jq_backend::recent::{RecentShow, RecentShows};
use jq_backend::remote::{Registry, RemoteStatus};
use jq_backend::session::{EditOp, WorkingEvent};
use jq_backend::writer::Writer;
use jq_core::error::Error;
use jq_core::keys::ControlAction;
use jq_core::osc::cue_numbered;
use jq_core::{Action, LocalSettings, NewShowOptions, Notice, SelectionMode};
use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;
use std::time::{Duration, Instant};

use jq_show::CueId;

use crate::board::Pick;
use crate::bridge::Inbox;
use crate::commands::FlagPress;
use crate::dialogs::DialogKind;
use crate::dialogs::clash::{Choices, Clash};
use crate::dialogs::flag_note::Noting;
use crate::dialogs::question::Ask;
use crate::dialogs::save_chain::SavingChain;
use crate::layout::{self, Layout, Mode, Placement};
use crate::model::{ListRow, RunState, ShowModel, View};
use crate::notices::Shelf;
use crate::own_cues::{Opened, OwnPlace};
use crate::panels::PanelId;
use crate::panels::commands::Entry;
use crate::redundancy::Asking;
use crate::selection::{Move, Selection, keys_move_playhead, selection_follows};
use crate::shows::Leaving;

/// Wait after the last resize before storing the layout.
const LAYOUT_SAVE_DELAY: std::time::Duration = std::time::Duration::from_millis(400);

/// What runs once the view showing an edit has arrived: given the store with that view.
type AfterEdit = Box<dyn FnOnce(&mut Store, &mut Context<Store>)>;

pub struct Store {
    backend: Backend,
    pub show: Option<ShowModel>,
    /// What stands for the show's view in the settings while no show is open: this computer's settings, and nothing of a
    /// show ([`Store::settings_view`]).
    bare: Box<View>,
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
    /// The groups the cue list shows open, their cues under them (view state of this window; groups start closed).
    pub open_groups: HashSet<CueId>,
    /// Counts the changes of `open_groups`, so the list knows when its rows change.
    pub open_revision: u64,
    /// What is selected on the soundboard (edit mode); while something is, the list's selection is not the one the
    /// inspector and the keys go by.
    pub board: Option<Pick>,
    /// The bus in the inspector, by its id ([`Store::inspect_bus`]); never together with a selection of the soundboard.
    pub bus: Option<String>,
    /// The chain of effects copied last, to paste on a cue or a bus; one for all stores.
    pub copied_effects: Rc<RefCell<Option<jq_show::Chain>>>,
    /// The working copy this store is on ([`Store::on_copy`]).
    copy: Option<on_copy::OnCopy>,
    /// The newest of the working copy that no store on it has taken yet.
    working: Option<WorkingEvent>,
    /// The own cue of a trigger to edit, taken by its dialog ([`DialogKind::OwnCue`]).
    pub own_cue: Option<Opened>,
    /// The trigger the library dialog makes a cue for ([`crate::commands::Place::on_trigger`]).
    pub making: Option<OwnPlace>,
    /// Waiting for the view of the revision a command answered with.
    after_edit: Vec<(u64, AfterEdit)>,
    /// Questions waiting for the main view to put them on screen.
    pub asked: Vec<Asked>,
    /// How far the operator is with what has to be decided about the two computers.
    pub asking: Asking,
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
    /// The run of quick steps the step keys last made in edit mode, the cues and when ([`Store::act_on_selected`]).
    nudges: Option<(u64, Vec<CueId>, Instant)>,
    /// The last press of the flag key ([`crate::commands::press_flag`]).
    pub flag_press: Option<FlagPress>,
    /// The cues whose flags' note is to be asked for, taken by the dialog ([`DialogKind::FlagNote`]).
    pub noting: Option<Noting>,
    /// The chain to store in a library, taken by the dialog ([`DialogKind::SaveChain`]).
    pub saving_chain: Option<SavingChain>,
    /// What was done from the command line, the newest last, until another show is opened.
    pub commands: Vec<Entry>,
    /// The command line is to take the focus, also once it is on screen ([`StoreEvent::FocusCommands`]).
    pub focus_commands: bool,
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
    /// The command line takes the focus, if [`Store::focus_commands`] still says so.
    FocusCommands,
    /// Ctrl+F: the cue list opens the field that finds a cue.
    Find,
    /// Esc in that field, where the settings let it close things: it closes.
    CloseFind,
    /// The Menu key: the cue list, or the soundboard where something of it is selected, opens its context menu there.
    CueMenu,
    /// A key that presses a focused button went up, wherever the focus is by now: a soundboard button it holds is let go.
    ClickKeyUp(ClickKey),
    /// Open this dialog (the main view does, on the window's dialog host).
    OpenDialog(DialogKind),
    /// A question waits in [`Store::asked`] (the main view puts it on its dialog host).
    Ask,
    /// The open show was closed or another opened in its place: what belongs to the old one closes.
    ShowReplaced,
}

/// A key that presses the focused button.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClickKey {
    Enter,
    Space,
}

impl ClickKey {
    /// The one GPUI calls `key`.
    pub fn of(key: &str) -> Option<Self> {
        match key {
            "enter" => Some(Self::Enter),
            "space" => Some(Self::Space),
            _ => None,
        }
    }
}

impl EventEmitter<StoreEvent> for Store {}

/// A view of `settings` and nothing of a show, as in a session without one.
fn bare_view(settings: LocalSettings) -> View {
    View {
        settings,
        fixed_keys: jq_core::keys::fixed_keys(),
        default_keys: jq_core::keys::default_keys(),
        ..View::default()
    }
}

impl Store {
    /// Whether a show is open and can be edited (in edit mode).
    pub fn editing(&self) -> bool {
        self.show.as_ref().is_some_and(|show| show.mode() == Mode::Edit)
    }

    /// Whether the show open is in show mode, where nothing can be edited.
    pub fn locked(&self) -> bool {
        self.show.as_ref().is_some_and(|show| show.mode() == Mode::Show)
    }

    /// Whether this computer is in control: it is the only one, or the one that leads. Otherwise its controls are locked, and
    /// what is pressed all the same is refused by the backend.
    pub fn operated(&self) -> bool {
        self.state.redundancy.phase.leads()
    }

    /// Whether there are cues on the backend's clipboard.
    pub fn can_paste(&self) -> bool {
        self.show.as_ref().is_some_and(|show| show.view.can_paste)
    }

    pub fn new(backend: Backend, show: Option<ShowModel>) -> Self {
        let layout = Self::layout_of(show.as_ref());
        let layout_seen = Self::layout_key(show.as_ref());
        Self {
            backend,
            show,
            bare: Box::new(bare_view(LocalSettings::default())),
            state: RunState::default(),
            layout,
            layout_seen,
            layout_save: None,
            notices: Shelf::default(),
            remote: RemoteStatus::default(),
            registry: None,
            failures: async_channel::unbounded(),
            selection: Selection::default(),
            open_groups: HashSet::new(),
            open_revision: 0,
            board: None,
            bus: None,
            copied_effects: Rc::default(),
            copy: None,
            working: None,
            own_cue: None,
            making: None,
            after_edit: Vec::new(),
            asked: Vec::new(),
            asking: Asking::default(),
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
            nudges: None,
            flag_press: None,
            noting: None,
            saving_chain: None,
            commands: Vec::new(),
            focus_commands: false,
        }
    }

    /// With the settings that hold while no show is open.
    pub fn with_settings(mut self, settings: LocalSettings) -> Self {
        *self.bare = bare_view(settings);
        self
    }

    /// The view with the settings: the show's, or without one a view of nothing else.
    pub fn settings_view(&self) -> &View {
        self.show.as_ref().map_or(&self.bare, |show| &show.view)
    }

    /// The request that sets `settings`, with a show open or without one.
    pub fn settings_request(&self, settings: LocalSettings, reply: Reply) -> Request {
        if self.show.is_some() {
            Request::SetSettings(Box::new(settings), reply)
        } else {
            Request::SetGeneralSettings(Box::new(settings), reply)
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

    /// The selected cues of the main list and its groups, in show order (a group before its cues).
    pub fn selected(&self) -> Vec<CueId> {
        self.show.as_ref().map_or_else(Vec::new, |show| self.selection.ids(&show.tree()))
    }

    /// [`Store::selected`] without the cues inside a selected group, which go with it (copying, deleting).
    pub fn selected_outer(&self) -> Vec<CueId> {
        let selected = self.selected();
        match self.show.as_ref() {
            Some(show) => show.view.show.outermost(selected),
            None => selected,
        }
    }

    /// The cue list's rows: the main list with the cues of the open groups under them.
    pub fn rows(&self) -> Vec<ListRow<'_>> {
        self.show.as_ref().map_or_else(Vec::new, |show| show.rows(&self.open_groups))
    }

    /// The cues of the cue list's rows, in order.
    fn shown_cues(&self) -> Vec<&jq_show::Cue> {
        self.rows().into_iter().map(|row| row.cue).collect()
    }

    /// Whether the list shows the group `id` open.
    pub fn is_open(&self, id: CueId) -> bool {
        self.open_groups.contains(&id)
    }

    /// Opens or closes the group `id` in the cue list. Closed, the selected cues inside it give way to the group.
    pub fn set_open(&mut self, id: CueId, open: bool, cx: &mut Context<Self>) {
        let is_group = self.show.as_ref().and_then(|show| show.cue(id)).is_some_and(|cue| cue.is_group());
        if !is_group || self.is_open(id) == open {
            return;
        }
        if open {
            self.open_groups.insert(id);
        } else {
            self.open_groups.remove(&id);
            let inside = self.show.as_ref().and_then(|show| show.cue(id)).map(jq_show::Cue::descendants);
            if let Some(inside) = inside {
                let swap = |each: CueId| if inside.contains(&each) { id } else { each };
                let selected = self.selection.selected.map(swap);
                let mut marked: Vec<CueId> = Vec::new();
                for each in self.selected().into_iter().map(swap) {
                    if Some(each) != selected && !marked.contains(&each) {
                        marked.push(each);
                    }
                }
                if selected != self.selection.selected || marked != self.selection.marked {
                    self.selection = Selection { selected, marked, range_end: None };
                }
            }
        }
        self.open_revision += 1;
        cx.notify();
    }

    /// Left and Right: opens the selected group in the list (`open`), or closes it, or else the group around the
    /// selected cue, which then takes the selection. The selected row stays in view.
    pub fn open_selected(&mut self, open: bool, cx: &mut Context<Self>) {
        let Some(selected) = self.selection.selected.filter(|_| self.board.is_none()) else {
            return;
        };
        let Some(show) = self.show.as_ref().filter(|show| show.top_of(selected).is_some()) else {
            return;
        };
        let is_group = show.cue(selected).is_some_and(|cue| cue.is_group());
        let group = match (open, is_group) {
            (true, true) => Some(selected),
            (true, false) => None,
            (false, true) if self.is_open(selected) => Some(selected),
            (false, _) => show.view.show.parent(selected).map(|parent| parent.id),
        };
        if let Some(group) = group {
            self.set_open(group, open, cx);
        }
        if let Some(shown) = self.selection.selected {
            cx.emit(StoreEvent::Reveal(shown, Scroll::Instant));
        }
    }

    /// Opens every group in the list, or closes them all; the selected row stays in view.
    pub fn open_all(&mut self, open: bool, cx: &mut Context<Self>) {
        let groups: Vec<CueId> = self.show.as_ref().map_or_else(Vec::new, |show| {
            let groups = show.tree().into_iter().filter(|cue| cue.is_group());
            groups.map(|cue| cue.id).collect()
        });
        for group in groups {
            self.set_open(group, open, cx);
        }
        if let Some(shown) = self.selection.selected {
            cx.emit(StoreEvent::Reveal(shown, Scroll::Instant));
        }
    }

    /// Opens every group around the cue `id`, so the list has a row for it.
    pub fn open_around(&mut self, id: CueId, cx: &mut Context<Self>) {
        let around = self.show.as_ref().map(|show| show.groups_around(id)).unwrap_or_default();
        for group in around {
            self.set_open(group, true, cx);
        }
    }

    /// What selecting does to the playhead: nothing for a cue inside a group or a disarmed one, where the playhead
    /// never stands (its group, or the next cue, would take the selection back, were it to follow the playhead), and nothing
    /// where another computer is in control.
    fn playhead_at(&self, action: Option<Action>) -> Option<Action> {
        match action {
            Some(Action::SetPlayhead(id))
                if !self.operated()
                    || self.show.as_ref().is_some_and(|show| {
                        show.position(id).is_none() || show.cue(id).is_some_and(|cue| cue.disarmed)
                    }) =>
            {
                None
            }
            other => other,
        }
    }

    fn send_action(&self, action: Option<Action>) {
        if let Some(action) = action {
            self.act(action);
        }
    }

    /// Selects one cue or none.
    pub fn select(&mut self, id: Option<CueId>, cx: &mut Context<Self>) {
        self.deselect();
        let action = self.selection.select(id, self.selection_mode(), self.state.playhead);
        self.send_action(self.playhead_at(action));
        cx.notify();
    }

    /// Selects these cues, the first the selected one.
    pub fn select_all(&mut self, ids: &[CueId], cx: &mut Context<Self>) {
        self.deselect();
        self.selection.select_all(ids);
        cx.notify();
    }

    /// Ctrl-click.
    pub fn toggle_selected(&mut self, id: CueId, cx: &mut Context<Self>) {
        self.deselect();
        self.selection.toggle(id);
        cx.notify();
    }

    /// Shift-click.
    pub fn extend_selection(&mut self, to: CueId, cx: &mut Context<Self>) {
        self.deselect();
        let mode = self.selection_mode();
        if self.show.is_none() {
            return;
        }
        let rows = self.shown_cues();
        let mut selection = self.selection.clone();
        let action = selection.extend(to, &rows, mode, self.state.playhead);
        self.selection = selection;
        self.send_action(self.playhead_at(action));
        cx.notify();
    }

    /// Selects a scene marker with its cues.
    pub fn select_scene(&mut self, id: CueId, cx: &mut Context<Self>) {
        self.deselect();
        if self.show.is_some() {
            let rows = self.shown_cues();
            let mut selection = self.selection.clone();
            selection.select_scene(id, &rows);
            self.selection = selection;
            cx.notify();
        }
    }

    /// The selection keys; the row the selection reaches scrolls into view.
    pub fn move_selection(&mut self, to: Move, extend: bool, cx: &mut Context<Self>) {
        self.deselect();
        let mode = self.selection_mode();
        let following = !extend && keys_move_playhead(mode);
        let past_end = following && matches!(to, Move::By(by) if by > 0) && self.at_the_end();
        if past_end {
            // As "Playhead to next cue"; the selection follows it.
            self.act(Action::PlayheadNext);
            return;
        }
        if following
            && let Move::By(by) = to
            && let Some((id, main)) = self.step_through_groups(by)
        {
            // Only the selection goes inside a group; back in the main list the playhead takes it along again.
            self.selection.select(Some(id), SelectionMode::Separate, None);
            if main && self.state.playhead != Some(id) {
                self.act(Action::SetPlayhead(id));
            }
            cx.emit(StoreEvent::Reveal(id, Scroll::Instant));
            cx.notify();
            return;
        }
        let Some(show) = self.show.as_ref() else {
            return;
        };
        // Moving the playhead, the keys go through the main list: the playhead is never inside a group.
        let rows: Vec<&jq_show::Cue> =
            if following { show.cues().iter().collect() } else { self.shown_cues() };
        let mut selection = self.selection.clone();
        if following {
            // From a cue inside a group, as from the group.
            selection.selected = selection.selected.map(|id| show.top_of(id).unwrap_or(id));
        }
        let (action, reveal) = selection.move_by(to, extend, &rows, mode, self.state.playhead);
        self.selection = selection;
        self.send_action(self.playhead_at(action));
        if let Some(id) = reveal {
            cx.emit(StoreEvent::Reveal(id, Scroll::Instant));
        }
        cx.notify();
    }

    /// Whether Down, moving the playhead, goes past the end of the list: the playhead stands there already, or on the
    /// last cue it can stand on, and nothing it would go to comes after the selected cue.
    fn at_the_end(&self) -> bool {
        let Some(show) = self.show.as_ref() else {
            return false;
        };
        let Some(playhead) = self.state.playhead else {
            return self.selection.selected.is_none();
        };
        let last = show.cues().iter().rfind(|cue| cue.is_playable()).map(|cue| cue.id);
        let from = self.selection.selected.unwrap_or(playhead);
        if last != Some(playhead) || show.top_of(from) != last {
            return false;
        }
        // Within an open group there may be more rows to go to.
        let rows = self.shown_cues();
        let after = rows.iter().skip_while(|cue| cue.id != from).skip(1);
        !after.into_iter().any(|cue| show.position(cue.id).is_none())
    }

    /// Up and Down while selection and playhead are linked and a group shows its cues: the step through the rows as
    /// shown (over scene markers), from the selected cue, and whether it lands in the main list. `None` with no group
    /// open, or nothing selected among the rows: the keys then move the playhead through the main list.
    fn step_through_groups(&self, by: i32) -> Option<(CueId, bool)> {
        let show = self.show.as_ref().filter(|_| !self.open_groups.is_empty())?;
        let rows = self.shown_cues();
        let from = self.selection.selected.or(self.state.playhead)?;
        let at = rows.iter().position(|cue| cue.id == from)?;
        let step = if by < 0 { -1 } else { 1 };
        let playable = |i: i64| {
            usize::try_from(i)
                .ok()
                .and_then(|i| rows.get(i).copied())
                // In the main list the playhead goes along, which passes over disarmed cues.
                .filter(|cue| cue.is_playable() || (!cue.is_scene() && show.position(cue.id).is_none()))
        };
        let mut i = (at as i64 + i64::from(by)).clamp(0, rows.len() as i64 - 1);
        while (0..rows.len() as i64).contains(&i) && playable(i).is_none() {
            i += step;
        }
        // Past the end over scene markers: where it was.
        let cue = playable(i).unwrap_or(rows[at]);
        Some((cue.id, show.position(cue.id).is_some()))
    }

    /// The "Go to" field: moves the playhead to the cue with the number, whatever the selection mode (for a cue inside a
    /// group to the group, from a disarmed cue on to the next cue). The selection goes along only
    /// where it follows the playhead. Whether there is such a cue.
    pub fn goto_cue(&mut self, number: &str, cx: &mut Context<Self>) -> bool {
        let Some(show) = self.show.as_ref() else {
            return false;
        };
        let Some(id) = cue_numbered(&show.view.show, number).map(|cue| cue.id) else {
            return false;
        };
        let top = show.top_of(id).unwrap_or(id);
        let list = show.cues();
        let stands = show
            .position(top)
            .and_then(|at| list.iter().skip(at).find(|cue| cue.is_playable()))
            .map(|cue| cue.id);
        self.act(Action::SetPlayhead(top));
        if selection_follows(self.selection_mode()) {
            // Here too, as the playhead may be there already and only the selection elsewhere.
            self.deselect();
            self.selection.select(stands, SelectionMode::Separate, None);
        }
        cx.emit(StoreEvent::Reveal(stands.unwrap_or(top), Scroll::Instant));
        cx.notify();
        true
    }

    /// Shows a notice from the backend; a warning, and news that leads nowhere, goes away by itself.
    pub fn notify(&mut self, notice: Notice, cx: &mut Context<Self>) {
        if self.copy.is_some() {
            return self.on_main(move |store, cx| store.notify(notice, cx), cx);
        }
        let id = self.notices.notify(notice);
        self.expire(id, cx);
        cx.notify();
    }

    /// Shows a warning of the UI's own: the text of `key` with `args` (`media.drop_skipped` with the count), worded
    /// when drawn.
    pub fn warn_with(
        &mut self,
        key: &'static str,
        args: Vec<(&'static str, String)>,
        cx: &mut Context<Self>,
    ) {
        if self.copy.is_some() {
            return self.on_main(move |store, cx| store.warn_with(key, args, cx), cx);
        }
        let id = self.notices.warn_with(key, args);
        self.expire(id, cx);
        cx.notify();
    }

    /// Shows an info notice of the UI's own that goes away by itself (a library installed): the text of `key` with
    /// `args`, worded when drawn.
    pub fn note(&mut self, key: &'static str, args: Vec<(&'static str, String)>, cx: &mut Context<Self>) {
        if self.copy.is_some() {
            return self.on_main(move |store, cx| store.note(key, args, cx), cx);
        }
        let id = self.notices.note(key, args);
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
        if self.copy.is_some() {
            return self.on_main(move |store, cx| store.inform(key, args, link, cx), cx);
        }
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
        if self.copy.is_some() {
            return self.on_main(move |store, cx| store.fail_with(key, args, cx), cx);
        }
        self.notices.fail_with(key, args);
        cx.notify();
    }

    /// Shows the rejection of a command as an error notice.
    pub fn fail(&mut self, error: impl Into<Error>, cx: &mut Context<Self>) {
        let error: Error = error.into();
        if self.copy.is_some() {
            return self.on_main(move |store, cx| store.fail(error, cx), cx);
        }
        self.notices.fail(error);
        cx.notify();
    }

    /// Takes a notice that fades away after [`crate::notices::WARNING_TIME`]; errors and notices with a link stay until dismissed.
    fn expire(&mut self, id: u64, cx: &mut Context<Self>) {
        let now = cx.background_executor().now();
        if let Some(left) = self.notices.start(id, now) {
            Self::take_away(id, left, cx);
        }
    }

    /// Takes the notice away after `left` if its time is up then (it may have been paused since, and a later timer
    /// is then left to do it).
    fn take_away(id: u64, left: Duration, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(left).await;
            let _ = this.update(cx, |store, cx| {
                if store.notices.due(id, cx.background_executor().now()) {
                    store.dismiss(id, cx);
                }
            });
        })
        .detach();
    }

    /// The pointer came over a notice (its time stops) or left it (its time runs on).
    pub fn hover_notice(&mut self, id: u64, hovered: bool, cx: &mut Context<Self>) {
        let now = cx.background_executor().now();
        if hovered {
            self.notices.pause(id, now);
        } else if let Some(left) = self.notices.resume(id, now) {
            Self::take_away(id, left, cx);
        }
        cx.notify();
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
    pub fn set_show(&mut self, mut model: Option<ShowModel>, cx: &mut Context<Self>) {
        let following = selection_follows(self.selection_mode());
        if let Some(model) = &mut model {
            model.guided = !self.operated() || self.applying();
        }
        let id = |show: &ShowModel| show.view.show.id;
        let replaced = self.show.is_some() && self.show.as_ref().map(id) != model.as_ref().map(id);
        if model.is_none() {
            // The show was closed: nothing can be stored any more, nothing runs, and the next new show starts from what
            // its settings say.
            self.layout_save = None;
            self.new_show = self.new_show_options();
            self.state = RunState { redundancy: self.state.redundancy.clone(), ..RunState::default() };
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
        // (Opened or closed here, that is told once it is done.)
        if replaced && !self.opening && !self.saving_as {
            self.show_replaced(cx);
        }
        self.settle_pick(old.as_ref().map(|old| &old.view.show));
        self.settle_bus();
        let Some(show) = self.show.as_ref() else {
            self.selection = Selection::default();
            self.after_edit.clear();
            return;
        };
        self.selection.prune(&show.tree());
        let before = self.open_groups.len();
        self.open_groups.retain(|&id| show.cue(id).is_some_and(|cue| cue.is_group()));
        if self.open_groups.len() != before {
            self.open_revision += 1;
        }
        let revision = show.revision;
        if !following {
            self.follow_playhead();
        }
        let (due, waiting): (Vec<_>, Vec<_>) =
            std::mem::take(&mut self.after_edit).into_iter().partition(|(wanted, _)| *wanted <= revision);
        self.after_edit = waiting;
        for (_, then) in due {
            then(self, cx);
        }
    }

    /// This computer has come to be in control, or is no longer: with it the mode may be another one, with its layout.
    fn settle_control(&mut self, cx: &mut Context<Self>) {
        let guided = !self.operated() || self.applying();
        if self.show.as_ref().is_none_or(|show| show.guided == guided) {
            return;
        }
        // (The mode of the layout that waits to be stored is the one before.)
        self.flush_layout(cx).detach();
        if let Some(show) = &mut self.show {
            show.guided = guided;
        }
        self.layout = Self::layout_of(self.show.as_ref());
        self.layout_seen = Self::layout_key(self.show.as_ref());
        let shown = self.show.as_ref().map(|show| show.view.show.clone());
        self.settle_pick(shown.as_ref());
        self.settle_bus();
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
        if self.copy.is_some() && kind.is_of_the_show() {
            return self.on_main(move |store, cx| store.open_dialog(kind, cx), cx);
        }
        cx.emit(StoreEvent::OpenDialog(kind));
    }

    /// Another show is open now, or none ([`StoreEvent::ShowReplaced`]); questions still waiting were about the old one
    /// and go unanswered.
    pub fn show_replaced(&mut self, cx: &mut Context<Self>) {
        self.asked.retain(|asked| matches!(asked, Asked::Leave(_)));
        self.commands.clear();
        self.bus = None;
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
        self.give(Request::Action(action));
    }

    /// A control with values (a cue loaded at a time …), fire-and-forget as [`Self::act`].
    pub fn control(&self, control: jq_core::Control) {
        let _ = self.backend.send(Request::Control(control));
    }

    /// An action of the keys or of MIDI on the selected cues. In edit mode the step actions change the cues themselves
    /// (their level, pan or rate by the steps of the settings, saved with the show): quick steps on the same cues are one
    /// undo step. In show mode, and any other action, it is sent to be done.
    pub fn act_on_selected(&mut self, action: ControlAction, cx: &mut Context<Self>) {
        let cues = self.target_cues();
        let Some(show) = self.show.as_ref().filter(|_| !cues.is_empty()) else {
            return;
        };
        let settings = &show.view.settings;
        let (volume, pan, rate) =
            (settings.volume_step_db.abs(), settings.pan_step.abs(), settings.rate_step.abs());
        let step = match action {
            ControlAction::VolumeUp => (volume, 0.0, 0.0),
            ControlAction::VolumeDown => (-volume, 0.0, 0.0),
            ControlAction::PanRight => (0.0, pan, 0.0),
            ControlAction::PanLeft => (0.0, -pan, 0.0),
            ControlAction::RateUp => (0.0, 0.0, rate),
            ControlAction::RateDown => (0.0, 0.0, -rate),
            _ => return self.act_all(action.on_cues(&cues)),
        };
        if show.mode() != Mode::Edit {
            return self.act_all(action.on_cues(&cues));
        }
        let (volume_db, pan, rate) = step;
        let now = Instant::now();
        let run = match &self.nudges {
            Some((run, on, last))
                if *on == cues && now.saturating_duration_since(*last) <= crate::widgets::RUN_GAP =>
            {
                *run
            }
            _ => crate::widgets::new_step_run(cx),
        };
        self.nudges = Some((run, cues.clone(), now));
        let nudge = EditOp::Nudge { cues, volume_db, pan, rate };
        crate::widgets::in_step_run(Some(run), cx, |cx| self.edit(nudge, |_, _| {}, cx));
    }

    /// Several actions that belong together, fire and forget as [`Self::act`].
    fn act_all(&self, actions: Vec<Action>) {
        match actions[..] {
            [] => {}
            [one] => self.act(one),
            _ => self.post(Request::Actions(actions)),
        }
    }

    /// A request that has no answer (several actions at once), fire and forget.
    pub fn post(&self, request: Request) {
        self.give(request);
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
        if !self.give(make(reply)) {
            return Task::ready(None);
        }
        #[cfg(test)]
        if cx.has_global::<crate::testing::AnswersLater>() {
            return crate::testing::answered(answer, cx);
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

    /// Nothing of the soundboard is selected and no bus is in the inspector any more, as something else is selected.
    fn deselect(&mut self) {
        self.board = None;
        self.bus = None;
    }

    /// Shows the bus `id` in the inspector, which is switched on if it is off; once more takes it away again. As the
    /// soundboard's selection it is there instead of the list's, so that no key acts on cues that are not shown; in show
    /// mode, where nothing is edited, the list keeps its own.
    pub fn inspect_bus(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.bus.as_deref() == Some(id) {
            self.bus = None;
            self.follow_playhead();
        } else {
            self.board = None;
            self.bus = Some(id.to_owned());
            self.settle_bus();
            if self.layout.placement(PanelId::Inspector) == Placement::Hidden {
                self.change_layout(|layout| layout.toggle(PanelId::Inspector), cx);
            }
        }
        cx.notify();
    }

    /// The show or its mode changed: a bus that is gone is not in the inspector any more, and while one is there in edit
    /// mode no cue is selected.
    fn settle_bus(&mut self) {
        let Some(id) = &self.bus else { return };
        let there = self.show.as_ref().is_some_and(|show| show.view.show.bus(id).is_some());
        if !there {
            self.bus = None;
            self.follow_playhead();
        } else if self.editing() {
            self.selection = Selection::default();
        } else if self.selection.selected.is_none() {
            self.follow_playhead();
        }
    }

    /// Selects the playhead's cue (none at the end of the list) where the selection follows it; not while the
    /// soundboard has the selection, or a bus that is edited the inspector.
    pub(crate) fn follow_playhead(&mut self) {
        let elsewhere = self.board.is_some() || (self.bus.is_some() && self.editing());
        if !elsewhere && selection_follows(self.selection_mode()) {
            self.selection.select(self.state.playhead, SelectionMode::Separate, None);
        }
    }

    pub fn receive(&mut self, inbox: Inbox, cx: &mut Context<Self>) {
        let following = selection_follows(self.selection_mode());
        if let Some(mut show) = inbox.show {
            if let Some(settings) = show.settings.take() {
                *self.bare = bare_view(*settings);
            }
            self.set_show(ShowModel::of(show), cx);
        }
        if let Some((state, at)) = inbox.state {
            let (before, page) = (self.state.playhead, self.state.page);
            let state = RunState::new(state, at);
            self.notices.settle(&self.state.redundancy, &state.redundancy);
            self.state = state;
            self.settle_control(cx);
            if self.state.page != page {
                self.page_opened(self.state.page);
            }
            let playhead = self.state.playhead;
            // The selection follows the playhead: whenever it moves (or the mode is chosen), its cue is selected; past
            // the end, none is.
            if playhead != before || !following {
                self.follow_playhead();
            }
        }
        if let Some(event) = inbox.working.into_iter().max_by_key(|event| event.revision) {
            self.working = Some(event);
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
        // A MIDI control's action on the selected cues, after the state above has moved a following selection.
        for control in inbox.controls {
            self.act_on_selected(control, cx);
        }
        // An OSC message about the selected cues goes back with them.
        for message in inbox.osc {
            self.post(Request::OscOnSelected(message, self.target_cues()));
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

#[cfg(test)]
mod tests {
    use gpui_kit::TestAppContext;
    use jq_core::keys::ControlAction;
    use jq_show::{Cue, CueKind, Show};

    use super::*;
    use crate::model::View;

    /// A MIDI control bound to an action on the selected cue acts on the selection, as its key does; the UI's own
    /// actions take no MIDI.
    #[gpui_kit::test]
    fn midi_controls_act_on_the_selected_cue(cx: &mut TestAppContext) {
        let cue = Cue::new(CueKind::Scene(Default::default()));
        let id = cue.id;
        let model =
            ShowModel::new(View { show: Show { cues: vec![cue], ..Show::default() }, ..View::default() });
        let (store, rx) = crate::testing::store_on(model, cx);
        let controls =
            || Inbox { controls: vec![ControlAction::FadeCue, ControlAction::FocusGoto], ..Inbox::default() };
        store.update(cx, |store, cx| {
            store.receive(controls(), cx);
            store.selection.select(Some(id), SelectionMode::Separate, None);
            store.receive(controls(), cx);
        });
        let acted: Vec<Action> = rx
            .try_iter()
            .filter_map(|request| match request {
                Request::Action(action) => Some(action),
                _ => None,
            })
            .collect();
        assert_eq!(acted, [Action::FadeCue(id)], "nothing without a selected cue");
    }

    /// With several cues selected a key or MIDI control acts on them all, of a group and a cue in it on the group; the
    /// steps of edit mode change them in one edit.
    #[gpui_kit::test]
    fn actions_take_every_selected_cue(cx: &mut TestAppContext) {
        let wait = || Cue::new(CueKind::Wait(jq_show::WaitCue { duration: 1.0 }));
        let inner = wait();
        let group = jq_show::GroupCue { cues: vec![inner.clone()], ..Default::default() };
        let cues = vec![Cue::new(CueKind::Group(group)), wait(), wait()];
        let [group, _, last] = [cues[0].id, cues[1].id, cues[2].id];
        let model = ShowModel::new(View { show: Show { cues, ..Show::default() }, ..View::default() });
        let (store, rx) = crate::testing::store_on(model, cx);
        store.update(cx, |store, cx| {
            store.select_all(&[last, inner.id, group], cx);
            store.act_on_selected(ControlAction::FadeCue, cx);
            store.act_on_selected(ControlAction::Preview, cx);
            store.act_on_selected(ControlAction::VolumeUp, cx);
        });
        let sent: Vec<Request> = rx.try_iter().collect();
        assert!(matches!(&sent[0], Request::Actions(all) if *all == [group, last].map(Action::FadeCue)));
        assert!(matches!(sent[1], Request::Action(Action::Preview(id)) if id == group), "one at a time");
        let Request::EditInRun(op, ..) = &sent[2] else { panic!("an edit") };
        assert!(matches!(&**op, EditOp::Nudge { cues, .. } if *cues == [group, last]));
    }

    /// With selection and playhead linked, Down goes past the last cue, as "Playhead forward" does, and stays there.
    #[gpui_kit::test]
    fn down_goes_past_the_last_cue(cx: &mut TestAppContext) {
        let wait = || Cue::new(CueKind::Wait(jq_show::WaitCue { duration: 1.0 }));
        let (first, inner) = (wait(), wait());
        let group = jq_show::GroupCue { cues: vec![inner.clone()], ..Default::default() };
        let last = Cue::new(CueKind::Group(group));
        let off = Cue { disarmed: true, ..wait() };
        let (a, b) = (first.id, last.id);
        let mut view =
            View { show: Show { cues: vec![first, last, off], ..Show::default() }, ..View::default() };
        view.settings.selection_mode = SelectionMode::Linked;
        let (store, rx) = crate::testing::store_of(view, cx);
        let mut down = |selected: Option<CueId>, playhead: Option<CueId>, open: bool| {
            store.update(cx, |store, cx| {
                store.set_open(b, open, cx);
                store.state.playhead = playhead;
                store.selection.select(selected, SelectionMode::Separate, None);
                store.move_selection(Move::By(1), false, cx);
            });
            let actions = rx.try_iter().filter_map(|request| match request {
                Request::Action(action) => Some(action),
                _ => None,
            });
            actions.collect::<Vec<_>>()
        };
        assert_eq!(down(Some(a), Some(a), false), [Action::SetPlayhead(b)]);
        assert_eq!(down(Some(b), Some(b), false), [Action::PlayheadNext], "only a disarmed cue after it");
        assert_eq!(down(None, None, false), [Action::PlayheadNext], "there already: not back to the top");
        assert_eq!(down(Some(b), Some(b), true), [], "into the open group");
    }

    /// An OSC message about the selected cues goes back to the show thread with all of them.
    #[gpui_kit::test]
    fn osc_on_the_selected_cues_goes_back_with_them(cx: &mut TestAppContext) {
        let cues: Vec<Cue> = (0..3).map(|_| Cue::new(CueKind::Scene(Default::default()))).collect();
        let ids: Vec<CueId> = cues.iter().map(|cue| cue.id).collect();
        let model = ShowModel::new(View { show: Show { cues, ..Show::default() }, ..View::default() });
        let (store, rx) = crate::testing::store_on(model, cx);
        let message = ("/cue/selected/stop".to_owned(), Vec::new());
        store.update(cx, |store, cx| {
            store.selection.select(Some(ids[0]), SelectionMode::Separate, None);
            store.selection.toggle(ids[2]);
            store.receive(Inbox { osc: vec![message.clone()], ..Inbox::default() }, cx);
        });
        let sent = rx.try_iter().find_map(|request| match request {
            Request::OscOnSelected(message, cues) => Some((message, cues)),
            _ => None,
        });
        assert_eq!(sent, Some((message, vec![ids[0], ids[2]])));
    }
}
