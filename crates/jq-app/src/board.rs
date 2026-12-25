//! The soundboard as the operator edits it: what of it is selected ([`Pick`]), and its commands, shared by the panel,
//! its menus, the inspector and the keys. A button's own cue is edited like any other; what changes pages and buttons
//! goes through `EditOp::Board`.
//!
//! The soundboard and the cue list share one selection as far as the inspector and the keys go: selecting on the one
//! takes it from the other. Where the list's selection follows the playhead, it does so again once nothing is selected
//! on the soundboard.
//!
//! Cues of the list dragged by their handles onto a cell become buttons there ([`ListDrag`]).

use std::collections::HashSet;

use gpui_kit::{App, AppContext, Context, Entity, Global, Pixels, Point, WindowId};
use jq_backend::session::{BoardOp, EditOp};
use jq_core::Action;
use jq_show::{BoardAction, BoardButton, BoardPage, ButtonContent, ButtonId, Cell, CueId, PageId, Show};

use crate::cue::cue_label;
use crate::format;
use crate::i18n::t;
use crate::layout::Placement;
use crate::model::ShowModel;
use crate::panels::PanelId;
use crate::panels::board::page_name;
use crate::selection::Selection;
use crate::store::{Scroll, Store, StoreEvent};

/// Where new buttons go: this cell and the free ones after it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BoardCell {
    /// `None`: the soundboard has no page yet, so a first one is made.
    pub page: Option<PageId>,
    pub cell: Cell,
}

/// Cues of the list being dragged by their handles, shared by the cue list and the soundboard: the list says which
/// and where the pointer is, the soundboard (in the same window, in edit mode) the cell under it. Let go there, the
/// list adds buttons for them ([`add_cues`]) instead of moving them.
#[derive(Default)]
pub struct ListDrag {
    pub over: Option<CuesDragged>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CuesDragged {
    /// In list order.
    pub cues: Vec<CueId>,
    /// The pointer (window).
    pub at: Point<Pixels>,
    pub window: WindowId,
    /// Buttons with copies of their own instead of ones that start them (Ctrl held).
    pub copy: bool,
    /// The cell under the pointer, set by the soundboard.
    pub target: Option<BoardCell>,
}

struct SharedListDrag(Entity<ListDrag>);

impl Global for SharedListDrag {}

/// The program's one [`ListDrag`].
pub fn list_drag(cx: &mut App) -> Entity<ListDrag> {
    if !cx.has_global::<SharedListDrag>() {
        let drag = cx.new(|_| ListDrag::default());
        cx.set_global(SharedListDrag(drag));
    }
    cx.global::<SharedListDrag>().0.clone()
}

/// The cues of the list being dragged, if any.
pub fn list_drag_read(cx: &App) -> Option<Vec<CueId>> {
    let shared = cx.try_global::<SharedListDrag>()?;
    Some(shared.0.read(cx).over.as_ref()?.cues.clone())
}

/// How many buttons the cues `ids` of the list become: scene markers become none.
pub fn buttons_for(show: &ShowModel, ids: &[CueId]) -> usize {
    show.cues().iter().filter(|cue| ids.contains(&cue.id) && !cue.is_scene()).count()
}

/// Adds buttons at `at` and the free cells after it for the list's cues `cues`: ones that start them, or with
/// copies of their own (`copy`).
pub fn add_cues(store: &mut Store, at: BoardCell, cues: Vec<CueId>, copy: bool, cx: &mut Context<Store>) {
    let BoardCell { page, cell } = at;
    let op = match copy {
        true => BoardOp::AddCopies { page, cell, cues },
        false => BoardOp::AddLinks { page, cell, cues },
    };
    edit(store, EditOp::Board(op), cx);
}

/// What is selected on the soundboard.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pick {
    /// An empty cell.
    Cell(PageId, Cell),
    Button(ButtonId),
    /// A page itself, for its settings.
    Page(PageId),
}

/// What an action does, as its button says it; "PAUSE ALL" also where it would resume.
pub fn action_name(action: BoardAction, show: &ShowModel) -> String {
    match action {
        BoardAction::Go => t!("action.go"),
        BoardAction::FadeAll => t!("action.fade_all"),
        BoardAction::TogglePauseAll => t!("action.pause_all"),
        BoardAction::StopAll => t!("action.stop_all"),
        BoardAction::Panic => t!("action.panic"),
        BoardAction::Oops => t!("action.oops"),
        BoardAction::ResetShow => t!("action.reset_show"),
        BoardAction::PlayheadNext => t!("action.playhead_next"),
        BoardAction::PlayheadPrev => t!("action.playhead_prev"),
        BoardAction::SceneNext => t!("action.scene_next"),
        BoardAction::ScenePrev => t!("action.scene_prev"),
        BoardAction::PlayheadToRunning => t!("action.playhead_to_running"),
        BoardAction::FadeBoard => t!("board.fade"),
        BoardAction::StopBoard => t!("board.stop"),
        BoardAction::PageNext => t!("action.page_next"),
        BoardAction::PagePrev => t!("action.page_prev"),
        BoardAction::OpenPage(id) => {
            let mut pages = show.pages().iter().enumerate();
            match pages.find(|(_, page)| page.id == id) {
                Some((i, page)) => t!("board.open_named", page = page_name(page, i)),
                None => t!("board.page_deleted"),
            }
        }
        BoardAction::LoadAt { cue, secs, start } => match loadable(show, cue) {
            Some(cue) if start => t!("board.start_at", cue = cue_label(cue), time = format::time(Some(secs))),
            Some(cue) => t!("board.load_at", cue = cue_label(cue), time = format::time(Some(secs))),
            None => t!("board.cue_deleted"),
        },
    }
}

/// The cue of the list that a button may load at a time: none once it is deleted or no longer in the list.
pub fn loadable(show: &ShowModel, cue: CueId) -> Option<&jq_show::Cue> {
    show.position(cue).and_then(|at| show.cues().get(at)).filter(|cue| !cue.is_scene())
}

/// The actions a button can do, under the heading of their group, with their names. A load at a time loads the list's
/// first cue at its start, and opening a page opens the first page other than `own` (the button's): each is one
/// choice, whatever it loads or opens, set in the button's inspector.
pub fn action_choices(show: &ShowModel, own: Option<PageId>) -> Vec<ActionChoice> {
    use BoardAction::*;
    let first = show.cues().iter().find(|cue| !cue.is_scene());
    let load = first.map(|cue| (BoardAction::load_at(cue.id, 0.0, false), t!("board.load_at_choice")));
    let pages = show.pages();
    let other = pages.iter().find(|page| Some(page.id) != own).or(pages.first());
    let open = other.map(|page| (OpenPage(page.id), t!("board.open_page_choice")));
    let named =
        |actions: &[BoardAction]| actions.iter().map(|&action| (action, action_name(action, show))).collect();
    let groups: [(String, Vec<(BoardAction, String)>); 4] = [
        (t!("board.actions_list"), [named(&[Go, Oops, ResetShow]), Vec::from_iter(load)].concat()),
        (
            t!("board.actions_playhead"),
            named(&[PlayheadNext, PlayheadPrev, SceneNext, ScenePrev, PlayheadToRunning]),
        ),
        (t!("board.actions_all"), named(&[FadeAll, TogglePauseAll, StopAll, Panic])),
        (
            t!("board.actions_board"),
            [named(&[FadeBoard, StopBoard, PageNext, PagePrev]), Vec::from_iter(open)].concat(),
        ),
    ];
    groups
        .into_iter()
        .flat_map(|(heading, actions)| {
            actions.into_iter().map(move |(action, name)| ActionChoice {
                heading: heading.clone(),
                action,
                name,
            })
        })
        .collect()
}

/// An action a button can do, as [`action_choices`] offers it.
#[derive(Clone, Debug, PartialEq)]
pub struct ActionChoice {
    /// The heading of its group.
    pub heading: String,
    pub action: BoardAction,
    pub name: String,
}

/// Whether `a` and `b` are the same choice of [`action_choices`]: a load at a time or a page opening is one, whatever
/// it loads or opens.
pub fn same_choice(a: BoardAction, b: BoardAction) -> bool {
    match (a, b) {
        (BoardAction::LoadAt { .. }, BoardAction::LoadAt { .. }) => true,
        (BoardAction::OpenPage(_), BoardAction::OpenPage(_)) => true,
        _ => a == b,
    }
}

/// Shows the soundboard if it is hidden.
fn show_panel(store: &mut Store, cx: &mut Context<Store>) {
    if store.layout.placement(PanelId::Soundboard) == Placement::Hidden {
        store.change_layout(|layout| layout.toggle(PanelId::Soundboard), cx);
    }
}

/// The page a pick is on.
fn page_of(show: &Show, pick: Pick) -> Option<PageId> {
    match pick {
        Pick::Cell(page, _) | Pick::Page(page) => Some(page),
        Pick::Button(id) => show.button_on_page(id).map(|(page, _)| page.id),
    }
}

/// What stays selected when the show changes from `old` to `new`: a button that is gone leaves its cell selected, a
/// cell that was filled its button.
fn settled(pick: Pick, old: Option<&Show>, new: &Show) -> Option<Pick> {
    let (page, cell) = match pick {
        Pick::Page(page) => return new.page(page).map(|page| Pick::Page(page.id)),
        Pick::Button(id) if new.button(id).is_some() => return Some(pick),
        Pick::Button(id) => {
            let (page, button) = old?.button_on_page(id)?;
            (page.id, button.cell)
        }
        Pick::Cell(page, cell) => (page, cell),
    };
    let on = new.page(page)?;
    match on.at(cell) {
        Some(button) => Some(Pick::Button(button.id)),
        None => (cell.column < on.columns && cell.row < on.rows).then_some(Pick::Cell(page, cell)),
    }
}

impl Store {
    /// The soundboard's open page.
    pub fn open_page(&self) -> Option<&BoardPage> {
        let pages = self.show.as_ref()?.pages();
        pages.iter().find(|page| Some(page.id) == self.state.page).or(pages.first())
    }

    /// The selected button with its page.
    pub fn picked_button(&self) -> Option<(&BoardPage, &BoardButton)> {
        match self.board? {
            Pick::Button(id) => self.show.as_ref()?.view.show.button_on_page(id),
            _ => None,
        }
    }

    /// Where the selection is on the soundboard: a cell, empty or with the selected button. Of a page its first.
    pub fn picked_cell(&self) -> Option<BoardCell> {
        let (page, cell) = match self.board? {
            Pick::Cell(page, cell) => (page, cell),
            Pick::Page(page) => (page, Cell::new(0, 0)),
            Pick::Button(_) => self.picked_button().map(|(page, button)| (page.id, button.cell))?,
        };
        Some(BoardCell { page: Some(page), cell })
    }

    /// The cue the actions on the selected cue act on: the one the selected button starts, else the cue list's.
    pub fn target_cue(&self) -> Option<CueId> {
        match self.board {
            Some(_) => self.picked_button().and_then(|(_, button)| button.cue_id()),
            None => self.selection.selected,
        }
    }

    /// All selected cues, which an OSC message acts on: the one the selected button starts, else the cue list's (of a
    /// group and cues inside it, the group).
    pub fn target_cues(&self) -> Vec<CueId> {
        match self.board {
            Some(_) => self.target_cue().into_iter().collect(),
            None => self.selected_outer(),
        }
    }

    /// Selects something of the soundboard, and nothing in the list.
    pub fn pick(&mut self, pick: Pick, cx: &mut Context<Self>) {
        self.board = Some(pick);
        self.bus = None;
        self.selection = Selection::default();
        cx.notify();
    }

    /// Selects a cue that was added and shows it: its row in the list, or its button.
    pub fn show_cue(&mut self, id: CueId, cx: &mut Context<Self>) {
        let button = self.show.as_ref().and_then(|show| {
            let (_, button) = show.view.show.button_of(id)?;
            Some(button.id)
        });
        match button {
            Some(button) => self.pick(Pick::Button(button), cx),
            None => {
                self.open_around(id, cx);
                self.select(Some(id), cx);
                cx.emit(StoreEvent::Reveal(id, Scroll::Smooth));
            }
        }
    }

    /// The show changed from `old`: the soundboard's selection follows; there is none in show mode.
    pub(crate) fn settle_pick(&mut self, old: Option<&Show>) {
        let Some(show) = self.show.as_ref() else {
            self.board = None;
            return;
        };
        let Some(pick) = self.board else { return };
        self.board =
            (show.mode() == crate::layout::Mode::Edit).then(|| settled(pick, old, &show.view.show)).flatten();
        if self.board.is_none() {
            self.follow_playhead();
        }
    }

    /// Another page was opened (a key, MIDI, OSC, its tab): what is selected on the one before is not any more; a
    /// selected page gives way to the new one.
    pub(crate) fn page_opened(&mut self, page: Option<PageId>) {
        let on = self.board.and_then(|pick| page_of(&self.show.as_ref()?.view.show, pick));
        if on.is_some() && on != page {
            self.board = match (self.board, page) {
                (Some(Pick::Page(_)), Some(page)) => Some(Pick::Page(page)),
                _ => None,
            };
            if self.board.is_none() {
                self.follow_playhead();
            }
        }
    }
}

/// Where the soundboard's add menu and "Paste" put buttons: the selected cell, else the first free one of the open
/// page.
pub fn target_cell(store: &Store) -> BoardCell {
    store
        .picked_cell()
        .unwrap_or_else(|| BoardCell { page: store.open_page().map(|page| page.id), cell: Cell::new(0, 0) })
}

/// Sends an edit of the soundboard; the first button it added is selected.
fn edit(store: &mut Store, op: EditOp, cx: &mut Context<Store>) {
    let before = button_ids(store);
    store.edit(
        op,
        move |store, cx| {
            let new = store.show.as_ref().and_then(|show| {
                show.view.show.buttons().map(|button| button.id).find(|id| !before.contains(id))
            });
            if let Some(new) = new {
                store.pick(Pick::Button(new), cx);
            }
        },
        cx,
    );
}

fn button_ids(store: &Store) -> HashSet<ButtonId> {
    let show = store.show.as_ref();
    show.map_or_else(HashSet::new, |show| show.view.show.buttons().map(|button| button.id).collect())
}

/// Copies the cue of the selected button: its own, or the list's it starts.
pub fn copy(store: &mut Store, cx: &mut Context<Store>) {
    if let Some(id) = store.picked_button().and_then(|(_, button)| button.cue_id()) {
        store.edit(EditOp::Copy { ids: vec![id] }, |_, _| {}, cx);
    }
}

/// Whether the selected button can be cut: one without a cue of its own has nothing to put on the clipboard.
pub fn can_cut(store: &Store) -> bool {
    store.picked_button().is_some_and(|(_, button)| button.own_cue().is_some())
}

/// Deletes or cuts the selected button; its cell stays selected.
pub fn remove(store: &mut Store, cut: bool, cx: &mut Context<Store>) {
    let Some((_, button)) = store.picked_button() else {
        return;
    };
    let op = match button.own_cue() {
        Some(cue) if cut => EditOp::Cut { ids: vec![cue.id] },
        None if cut => return,
        _ => EditOp::Board(BoardOp::DeleteButtons { buttons: vec![button.id] }),
    };
    store.edit(op, |_, _| {}, cx);
}

/// Pastes into the [`target_cell`] and the free ones after it; `linked`: as instances of the originals.
pub fn paste(store: &mut Store, linked: bool, cx: &mut Context<Store>) {
    let BoardCell { page, cell } = target_cell(store);
    let op = Box::new(EditOp::Paste { after: None, linked });
    edit(store, EditOp::Board(BoardOp::Fill { page, cell, op }), cx);
}

/// Replaces the selected button's own cue with the clipboard ([`can_cut`]: only that can go onto it); `swap` puts the
/// cue there.
pub fn paste_over(store: &mut Store, swap: bool, cx: &mut Context<Store>) {
    if let Some(cue) = store.picked_button().and_then(|(_, button)| button.own_cue()) {
        let ids = vec![cue.id];
        edit(store, EditOp::PasteReplace { ids, swap }, cx);
    }
}

/// Whether the selected button's own cue can be linked to its copy.
pub fn can_link(store: &Store) -> bool {
    store.picked_button().and_then(|(_, button)| button.own_cue()).is_some_and(jq_show::Cue::can_link)
}

/// Duplicates the selected button into the next free cell. `linked`: the copy's cue is an instance of the original;
/// a button without a cue of its own that can be linked is left alone.
pub fn duplicate(store: &mut Store, linked: bool, cx: &mut Context<Store>) {
    if linked && !can_link(store) {
        return;
    }
    let Some((page, button)) = store.picked_button() else {
        return;
    };
    let op = match &button.content {
        ButtonContent::Cue(cue) => EditOp::Duplicate { id: cue.id, linked },
        ButtonContent::Link(link) => {
            EditOp::Board(BoardOp::AddLinks { page: Some(page.id), cell: button.cell, cues: vec![link.cue] })
        }
        ButtonContent::Action(action) => EditOp::Board(BoardOp::AddAction {
            page: Some(page.id),
            cell: button.cell,
            action: action.action,
        }),
    };
    edit(store, op, cx);
}

/// Adds a button at `at` that starts the list's cue `cue`.
pub fn add_link(store: &mut Store, at: BoardCell, cue: CueId, cx: &mut Context<Store>) {
    let op = BoardOp::AddLinks { page: at.page, cell: at.cell, cues: vec![cue] };
    edit(store, EditOp::Board(op), cx);
}

/// Adds a button at `at` that does `action`.
pub fn add_action(store: &mut Store, at: BoardCell, action: BoardAction, cx: &mut Context<Store>) {
    edit(store, EditOp::Board(BoardOp::AddAction { page: at.page, cell: at.cell, action }), cx);
}

/// Whether buttons can start any of the cue list's selected cues: a cue in no group that is no scene marker.
pub fn can_add_selected(store: &Store) -> bool {
    let Some(show) = store.show.as_ref() else {
        return false;
    };
    store
        .selected()
        .iter()
        .any(|&id| show.position(id).is_some_and(|at| show.cues().get(at).is_some_and(|cue| !cue.is_scene())))
}

/// Adds buttons that start the cue list's selected cues to the open page, and shows the panel if it is hidden. The
/// list keeps its selection.
pub fn add_selected(store: &mut Store, cx: &mut Context<Store>) {
    if !can_add_selected(store) {
        return;
    }
    // Buttons start cues in no group.
    let main = |id: &CueId| store.show.as_ref().is_some_and(|show| show.position(*id).is_some());
    let cues: Vec<CueId> = store.selected().into_iter().filter(main).collect();
    let page = store.open_page().map(|page| page.id);
    let op = EditOp::Board(BoardOp::AddLinks { page, cell: Cell::new(0, 0), cues });
    store.edit(op, show_panel, cx);
}

/// Moves a button to a cell; what is there goes to the cell it came from.
pub fn move_button(store: &mut Store, button: ButtonId, page: PageId, cell: Cell, cx: &mut Context<Store>) {
    move_button_or(store, button, page, cell, cx, |_| {});
}

/// [`move_button`] that also says when it was refused ([`Store::edit_or`]).
pub fn move_button_or(
    store: &mut Store,
    button: ButtonId,
    page: PageId,
    cell: Cell,
    cx: &mut Context<Store>,
    refused: impl FnOnce(&mut Context<Store>) + 'static,
) {
    let op = EditOp::Board(BoardOp::MoveButton { button, page, cell });
    store.edit_or(op, |_, _| {}, move |_, cx| refused(cx), cx);
}

/// Moves a button to the first free cell of another page. Nothing happens on a full one.
pub fn move_to_page(store: &mut Store, button: ButtonId, page: PageId, cx: &mut Context<Store>) {
    let free = store.show.as_ref().and_then(|show| {
        let page = show.view.show.page(page)?;
        // On its own page it stays.
        let on_it = page.buttons.iter().any(|each| each.id == button);
        page.free_from(Cell::new(0, 0)).first().copied().filter(|_| !on_it)
    });
    if let Some(cell) = free {
        move_button(store, button, page, cell, cx);
    }
}

/// The selection one cell on in a direction, from a page itself to its first cell; it stops at the grid's edges.
pub fn step(store: &mut Store, columns: i8, rows: i8, cx: &mut Context<Store>) {
    let Some(pick) = store.board else {
        return;
    };
    let Some(BoardCell { page: Some(page), cell }) = store.picked_cell() else {
        return;
    };
    let Some(on) = store.show.as_ref().and_then(|show| show.view.show.page(page)) else {
        return;
    };
    let to = if matches!(pick, Pick::Page(_)) {
        cell
    } else {
        let along = |at: u8, by: i8, count: u8| at.saturating_add_signed(by).min(count.saturating_sub(1));
        Cell::new(along(cell.column, columns, on.columns), along(cell.row, rows, on.rows))
    };
    let next = on.at(to).map_or(Pick::Cell(page, to), |button| Pick::Button(button.id));
    store.pick(next, cx);
}

/// Opens a page; while editing it is selected, so the inspector shows its settings.
pub fn open_page(store: &mut Store, page: PageId, select: bool, cx: &mut Context<Store>) {
    store.act(Action::OpenPage(page));
    if select {
        store.pick(Pick::Page(page), cx);
    }
}

/// Sends an edit that adds a page, which is opened and selected.
fn edit_adding_page(store: &mut Store, op: BoardOp, cx: &mut Context<Store>) {
    let ids = |store: &Store| -> Vec<PageId> {
        store.show.as_ref().map_or_else(Vec::new, |show| show.pages().iter().map(|page| page.id).collect())
    };
    let before = ids(store);
    store.edit(
        EditOp::Board(op),
        move |store, cx| {
            if let Some(new) = ids(store).into_iter().find(|id| !before.contains(id)) {
                open_page(store, new, true, cx);
            }
        },
        cx,
    );
}

pub fn add_page(store: &mut Store, cx: &mut Context<Store>) {
    edit_adding_page(store, BoardOp::AddPage, cx);
}

pub fn duplicate_page(store: &mut Store, page: PageId, cx: &mut Context<Store>) {
    edit_adding_page(store, BoardOp::DuplicatePage { page }, cx);
}

/// Deletes a page with its buttons.
pub fn delete_page(store: &mut Store, page: PageId, cx: &mut Context<Store>) {
    store.edit(EditOp::Board(BoardOp::DeletePage { page }), |_, _| {}, cx);
}

/// Moves a page `by` places among the pages.
pub fn move_page(store: &mut Store, page: PageId, by: isize, cx: &mut Context<Store>) {
    let Some(show) = store.show.as_ref() else {
        return;
    };
    let pages = show.pages();
    let to = pages.iter().position(|each| each.id == page).and_then(|at| at.checked_add_signed(by));
    if let Some(to) = to.filter(|to| *to < pages.len()) {
        store.edit(EditOp::Board(BoardOp::MovePage { page, to }), |_, _| {}, cx);
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::sync::mpsc::Receiver;

    use gpui_kit::{Entity, TestAppContext};
    use jq_backend::backend::Request;

    use jq_show::{Cue, CueKind, SoundCue};

    use super::*;
    use crate::commands;
    use crate::model::{ShowModel, View};
    use crate::selection::Move;

    pub(crate) fn sound(title: &str) -> Cue {
        Cue { title: title.into(), ..Cue::new(CueKind::Sound(SoundCue::new(format!("{title}.wav")))) }
    }

    /// Cue 1 in the list. Page "Stings": a sound and a button that starts cue 1; page "Beds": empty.
    pub(crate) fn board() -> Show {
        let listed = Cue { number: "1".into(), ..sound("Rain") };
        let mut stings = BoardPage::new("Stings".into());
        stings.buttons = vec![
            BoardButton::own(Cell::new(0, 0), sound("Boom")),
            BoardButton::link(Cell::new(1, 0), listed.id),
        ];
        Show {
            cues: vec![listed],
            soundboard: vec![stings, BoardPage::new("Beds".into())],
            ..Show::default()
        }
    }

    pub(crate) fn model(show: Show) -> ShowModel {
        ShowModel::new(View { show, ..View::default() })
    }

    pub(crate) fn store(cx: &mut TestAppContext, show: Show) -> (Entity<Store>, Receiver<Request>) {
        crate::testing::store_on(model(show), cx)
    }

    /// The edits among the requests, as the backend prints them.
    pub(crate) fn edits(requests: &Receiver<Request>) -> Vec<String> {
        requests
            .try_iter()
            .filter_map(|request| match request {
                Request::Edit(op, _) => Some(format!("{op:?}")),
                _ => None,
            })
            .collect()
    }

    /// Every action is offered once, in a group, and the pages to open as one choice.
    #[test]
    fn each_action_is_offered_once_in_a_group() {
        let show = model(board());
        let stings = show.pages()[0].id;
        let choices = action_choices(&show, Some(stings));
        for action in BoardAction::ALL {
            assert_eq!(choices.iter().filter(|choice| choice.action == action).count(), 1, "{action:?}");
        }
        let opens: Vec<_> =
            choices.iter().filter(|choice| matches!(choice.action, BoardAction::OpenPage(_))).collect();
        assert_eq!(opens.len(), 1, "one choice for all pages");
        assert_eq!(opens[0].action, BoardAction::OpenPage(show.pages()[1].id), "another page than its own");
        assert!(choices.iter().any(|choice| matches!(choice.action, BoardAction::LoadAt { .. })));
        let mut headings: Vec<_> = choices.iter().map(|choice| &choice.heading).collect();
        headings.dedup();
        assert_eq!(headings.len(), 4, "groups follow one another: {headings:?}");
    }

    #[test]
    fn the_selection_settles_on_what_is_there() {
        let old = board();
        let (page, button) = (old.soundboard[0].id, old.soundboard[0].buttons[0].id);
        let mut new = old.clone();
        new.soundboard[0].buttons.remove(0);
        let cell = Pick::Cell(page, Cell::new(0, 0));
        assert_eq!(settled(Pick::Button(button), Some(&old), &new), Some(cell), "deleted: its cell");
        assert_eq!(settled(cell, Some(&new), &old), Some(Pick::Button(button)), "filled: its button");
        new.soundboard[0].columns = 1;
        assert_eq!(settled(Pick::Cell(page, Cell::new(2, 0)), None, &new), None, "outside the grid");
        new.soundboard.remove(0);
        assert_eq!(settled(Pick::Button(button), Some(&old), &new), None);
        assert_eq!(settled(Pick::Page(page), Some(&old), &new), None);
    }

    /// One selection for the inspector and the keys: what is selected last, on the soundboard or in the list.
    #[gpui_kit::test]
    fn the_list_and_the_soundboard_take_the_selection_from_each_other(cx: &mut TestAppContext) {
        let show = board();
        let (listed, page) = (show.cues[0].id, show.soundboard[0].id);
        let (own, link) = (show.soundboard[0].buttons[0].clone(), show.soundboard[0].buttons[1].clone());
        let (store, _requests) = store(cx, show);
        store.update(cx, |store, cx| {
            store.select(Some(listed), cx);
            store.pick(Pick::Button(own.id), cx);
            assert!(store.selected().is_empty());
            assert_eq!(store.target_cue(), own.cue_id());
            step(store, 1, 0, cx);
            assert_eq!(store.board, Some(Pick::Button(link.id)));
            assert_eq!(store.target_cue(), Some(listed), "the cue it starts");
            step(store, 0, 1, cx);
            assert_eq!(store.board, Some(Pick::Cell(page, Cell::new(1, 1))));
            assert_eq!(store.target_cue(), None);
            store.move_selection(Move::Start, false, cx);
            assert_eq!((store.board, store.target_cue()), (None, Some(listed)));
        });
    }

    /// With the selection following the playhead, a button still takes it from the list; the playhead moves on without
    /// it, until nothing is selected on the soundboard.
    #[gpui_kit::test]
    fn a_button_takes_a_following_selection(cx: &mut TestAppContext) {
        let show = board();
        let (listed, button) = (show.cues[0].id, show.soundboard[0].buttons[0].id);
        let (store, requests) = store(cx, show.clone());
        store.update(cx, |store, cx| {
            store.show.as_mut().unwrap().view.settings.selection_mode = jq_core::SelectionMode::Linked;
            store.state.playhead = Some(listed);
            store.follow_playhead();
            assert_eq!(store.selected(), [listed]);
            store.pick(Pick::Button(button), cx);
            store.follow_playhead();
            assert_eq!((store.selected(), store.board), (Vec::new(), Some(Pick::Button(button))));
            // The list's toolbar has nothing to act on, but pastes into the list.
            commands::remove_cues(store, false, cx);
            commands::copy_cues(store, cx);
            commands::paste_cues(store, false, cx);
            store.page_opened(Some(show.soundboard[1].id));
            assert_eq!((store.selected(), store.board), (vec![listed], None));
        });
        let sent = edits(&requests);
        assert!(sent.len() == 1 && sent[0].starts_with("Paste"), "{sent:?}");
    }

    /// Opening another page leaves nothing selected that is out of sight; show mode ends the selection.
    #[gpui_kit::test]
    fn the_selection_stays_on_the_open_page(cx: &mut TestAppContext) {
        let show = board();
        let (first, second) = (show.soundboard[0].id, show.soundboard[1].id);
        let button = show.soundboard[0].buttons[0].id;
        let (store, _requests) = store(cx, show.clone());
        store.update(cx, |store, cx| {
            store.pick(Pick::Button(button), cx);
            store.page_opened(Some(first));
            assert_eq!(store.board, Some(Pick::Button(button)));
            store.page_opened(Some(second));
            assert_eq!(store.board, None);
            store.pick(Pick::Page(first), cx);
            store.page_opened(Some(second));
            assert_eq!(store.board, Some(Pick::Page(second)));
            let mut locked = model(show);
            locked.view.settings.show_mode = true;
            store.set_show(Some(locked), cx);
            assert_eq!(store.board, None);
        });
    }

    /// The commands of the clipboard act on the selected button.
    #[gpui_kit::test]
    fn the_clipboard_acts_on_the_button(cx: &mut TestAppContext) {
        let show = board();
        let (own, link) = (show.soundboard[0].buttons[0].id, show.soundboard[0].buttons[1].id);
        let (store, requests) = store(cx, show);
        store.update(cx, |store, cx| {
            store.pick(Pick::Button(own), cx);
            commands::copy(store, cx);
            commands::remove(store, true, cx);
            commands::remove(store, false, cx);
            commands::paste(store, false, cx);
            store.pick(Pick::Button(link), cx);
            assert!(!can_cut(store));
            commands::remove(store, true, cx);
        });
        let sent = edits(&requests);
        let kinds: Vec<&str> = sent.iter().filter_map(|op| op.split([' ', '{']).next()).collect();
        assert_eq!(kinds, ["Copy", "Cut", "Board(DeleteButtons", "Board(Fill"]);
    }
}
