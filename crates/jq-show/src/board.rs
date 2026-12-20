//! The soundboard: buttons on the grids of named pages. A button holds a cue of its own, which is in no list and has no
//! number, starts one of the cue list, or does something to the whole show.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::model::{
    AllKeyword, Chord, Cue, CueId, CueKind, MidiTrigger, Show, StartStopAction, Targets, omit_in_file,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct PageId(pub Uuid);

impl PageId {
    pub fn new() -> Self {
        Self(Uuid::new_v4())
    }
}

impl Default for PageId {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ButtonId(pub Uuid);

impl ButtonId {
    pub fn new() -> Self {
        Self(Uuid::new_v4())
    }
}

impl Default for ButtonId {
    fn default() -> Self {
        Self::new()
    }
}

/// A place on a page's grid, both counted from 0.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Cell {
    pub column: u8,
    pub row: u8,
}

impl Cell {
    pub fn new(column: u8, row: u8) -> Self {
        Self { column, row }
    }
}

/// One page with its own grid.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BoardPage {
    pub id: PageId,
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub name: String,
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub color: Option<String>,
    pub columns: u8,
    pub rows: u8,
    /// Opens the page.
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub hotkey: Option<Chord>,
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub midi_trigger: Option<MidiTrigger>,
    /// In no order; what counts is the cell.
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub buttons: Vec<BoardButton>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BoardButton {
    pub id: ButtonId,
    #[serde(flatten)]
    pub cell: Cell,
    #[serde(flatten)]
    pub content: ButtonContent,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ButtonContent {
    /// A cue of the button's own, with its title, color, triggers and second trigger.
    Cue(Box<Cue>),
    /// Starts a cue of the list, with that one's second trigger.
    Link(ButtonLink),
    /// Does something to the whole show or the soundboard.
    Action(ButtonAction),
}

/// What a button that starts a cue of the list has of its own.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ButtonLink {
    pub cue: CueId,
    /// Instead of the cue's title and color.
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub color: Option<String>,
    /// Besides the cue's own.
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub hotkey: Option<Chord>,
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub midi_trigger: Option<MidiTrigger>,
}

impl ButtonLink {
    pub fn new(cue: CueId) -> Self {
        Self { cue, label: None, color: None, hotkey: None, midi_trigger: None }
    }
}

/// What a button without a cue does when it is pressed.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BoardAction {
    Go,
    FadeAll,
    /// Pauses everything if anything still plays, else resumes everything.
    TogglePauseAll,
    StopAll,
    Panic,
    /// Takes back the last GO (show file version 4).
    Oops,
    /// Stops everything and puts the playhead on the first cue (show file version 4).
    ResetShow,
    PlayheadNext,
    PlayheadPrev,
    /// The playhead by scenes, and to the first cue that runs (show file version 4).
    SceneNext,
    ScenePrev,
    PlayheadToRunning,
    /// Fades out what the buttons play of their own.
    FadeBoard,
    StopBoard,
    PageNext,
    PagePrev,
    /// Opens this page; it does nothing once that is deleted.
    OpenPage(PageId),
    /// Loads a cue of the list as if its GO had been `secs` ago, held paused until its next GO, or with `start`
    /// plays it from there at once: a start point for a rehearsal (show file version 4). It does nothing once the cue
    /// is deleted.
    LoadAt {
        cue: CueId,
        secs: f64,
        #[serde(default, skip_serializing_if = "omit_in_file")]
        start: bool,
    },
}

impl BoardAction {
    /// Every action but opening a certain page, in the order they are offered.
    pub const ALL: [Self; 16] = [
        Self::Go,
        Self::Oops,
        Self::FadeAll,
        Self::TogglePauseAll,
        Self::StopAll,
        Self::Panic,
        Self::ResetShow,
        Self::PlayheadNext,
        Self::PlayheadPrev,
        Self::SceneNext,
        Self::ScenePrev,
        Self::PlayheadToRunning,
        Self::FadeBoard,
        Self::StopBoard,
        Self::PageNext,
        Self::PagePrev,
    ];

    /// Came with show file version 4: a program before refuses the show.
    pub fn since_version_4(self) -> bool {
        matches!(
            self,
            Self::Oops
                | Self::ResetShow
                | Self::SceneNext
                | Self::ScenePrev
                | Self::PlayheadToRunning
                | Self::LoadAt { .. }
        )
    }

    /// A load of `cue` at `secs` (not before its GO; an invalid time is 0), played at once if `start`.
    pub fn load_at(cue: CueId, secs: f64, start: bool) -> Self {
        Self::LoadAt { cue, secs: if secs.is_finite() { secs.max(0.0) } else { 0.0 }, start }
    }

    /// The cue it loads, if it does.
    pub fn loaded_cue(self) -> Option<CueId> {
        match self {
            Self::LoadAt { cue, .. } => Some(cue),
            _ => None,
        }
    }
}

/// A button that does a [`BoardAction`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ButtonAction {
    pub action: BoardAction,
    /// Instead of the action's name.
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub color: Option<String>,
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub hotkey: Option<Chord>,
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub midi_trigger: Option<MidiTrigger>,
}

impl ButtonAction {
    pub fn new(action: BoardAction) -> Self {
        Self { action, label: None, color: None, hotkey: None, midi_trigger: None }
    }
}

impl BoardButton {
    /// A button with a cue of its own. The cue loses what only the cue list has: numbers, passes and the next cue.
    pub fn own(cell: Cell, mut cue: Cue) -> Self {
        fn unnumbered(cue: &mut Cue) {
            cue.number.clear();
            if let CueKind::Group(group) = &mut cue.kind {
                group.cues.iter_mut().for_each(unnumbered);
            }
        }
        unnumbered(&mut cue);
        cue.passes = Default::default();
        cue.advance = Default::default();
        Self { id: ButtonId::new(), cell, content: ButtonContent::Cue(Box::new(cue)) }
    }

    /// Buttons with copies of `cues` of their own, without the hotkeys and MIDI triggers, which stay with the
    /// originals. References between the copies follow, but a go-to cue keeps leading to the list's cue: only those
    /// can be gone to. A copy is no instance of its original.
    pub fn copies<'a>(cues: impl IntoIterator<Item = &'a Cue>) -> Vec<Self> {
        fn keep_go_to(copy: &mut Cue, original: &Cue) {
            match (&mut copy.kind, &original.kind) {
                (CueKind::GoTo(copy), CueKind::GoTo(original)) => copy.target = original.target,
                (CueKind::Group(copy), CueKind::Group(original)) => {
                    copy.cues
                        .iter_mut()
                        .zip(&original.cues)
                        .for_each(|(copy, original)| keep_go_to(copy, original));
                }
                _ => {}
            }
        }
        let originals: Vec<&Cue> = cues.into_iter().collect();
        let mut map = std::collections::HashMap::new();
        let mut copies: Vec<Cue> = originals
            .iter()
            .map(|cue| {
                let mut copy = (*cue).clone();
                copy.assign_new_ids(&mut map);
                (copy.hotkey, copy.midi_trigger) = (None, None);
                copy
            })
            .collect();
        for (copy, original) in copies.iter_mut().zip(&originals) {
            copy.remap_references(&map);
            keep_go_to(copy, original);
        }
        copies.into_iter().map(|copy| Self::own(Cell::new(0, 0), copy)).collect()
    }

    pub fn link(cell: Cell, cue: CueId) -> Self {
        Self { id: ButtonId::new(), cell, content: ButtonContent::Link(ButtonLink::new(cue)) }
    }

    pub fn action(cell: Cell, action: BoardAction) -> Self {
        Self { id: ButtonId::new(), cell, content: ButtonContent::Action(ButtonAction::new(action)) }
    }

    /// The cue of its own.
    pub fn own_cue(&self) -> Option<&Cue> {
        match &self.content {
            ButtonContent::Cue(cue) => Some(cue),
            ButtonContent::Link(_) | ButtonContent::Action(_) => None,
        }
    }

    fn own_cue_mut(&mut self) -> Option<&mut Cue> {
        match &mut self.content {
            ButtonContent::Cue(cue) => Some(cue),
            ButtonContent::Link(_) | ButtonContent::Action(_) => None,
        }
    }

    /// The cue it starts, if it does.
    pub fn cue_id(&self) -> Option<CueId> {
        match &self.content {
            ButtonContent::Cue(cue) => Some(cue.id),
            ButtonContent::Link(link) => Some(link.cue),
            ButtonContent::Action(_) => None,
        }
    }

    pub fn hotkey(&self) -> Option<&Chord> {
        match &self.content {
            ButtonContent::Cue(cue) => cue.hotkey.as_ref(),
            ButtonContent::Link(link) => link.hotkey.as_ref(),
            ButtonContent::Action(action) => action.hotkey.as_ref(),
        }
    }

    pub fn midi_trigger(&self) -> Option<MidiTrigger> {
        match &self.content {
            ButtonContent::Cue(cue) => cue.midi_trigger,
            ButtonContent::Link(link) => link.midi_trigger,
            ButtonContent::Action(action) => action.midi_trigger,
        }
    }

    fn clear_triggers(&mut self) {
        match &mut self.content {
            ButtonContent::Cue(cue) => (cue.hotkey, cue.midi_trigger) = (None, None),
            ButtonContent::Link(link) => (link.hotkey, link.midi_trigger) = (None, None),
            ButtonContent::Action(action) => (action.hotkey, action.midi_trigger) = (None, None),
        }
    }
}

impl BoardPage {
    pub const MAX_COLUMNS: u8 = 12;
    pub const MAX_ROWS: u8 = 10;

    pub fn new(name: String) -> Self {
        Self {
            id: PageId::new(),
            name,
            color: None,
            columns: 5,
            rows: 4,
            hotkey: None,
            midi_trigger: None,
            buttons: Vec::new(),
        }
    }

    pub fn at(&self, cell: Cell) -> Option<&BoardButton> {
        self.buttons.iter().find(|button| button.cell == cell)
    }

    /// The cells row by row.
    pub fn cells(&self) -> impl Iterator<Item = Cell> + use<> {
        let columns = self.columns;
        (0..self.rows).flat_map(move |row| (0..columns).map(move |column| Cell { column, row }))
    }

    /// The free cells, those from `from` on first, then the ones before it.
    pub fn free_from(&self, from: Cell) -> Vec<Cell> {
        let free = |cell: &Cell| self.at(*cell).is_none();
        let (before, after): (Vec<Cell>, Vec<Cell>) =
            self.cells().filter(free).partition(|cell| (cell.row, cell.column) < (from.row, from.column));
        after.into_iter().chain(before).collect()
    }

    /// The fewest columns and rows that keep every button.
    pub fn least_size(&self) -> (u8, u8) {
        self.buttons.iter().fold((1, 1), |(columns, rows), button| {
            (columns.max(button.cell.column + 1), rows.max(button.cell.row + 1))
        })
    }

    /// A copy with new ids and without triggers (they would open both). References between its cues follow.
    pub fn duplicate(&self) -> Self {
        let mut page = Self { id: PageId::new(), hotkey: None, midi_trigger: None, ..self.clone() };
        let mut map = std::collections::HashMap::new();
        for button in &mut page.buttons {
            button.id = ButtonId::new();
            button.clear_triggers();
            if let Some(cue) = button.own_cue_mut() {
                cue.assign_new_ids(&mut map);
            }
        }
        page.buttons
            .iter_mut()
            .filter_map(BoardButton::own_cue_mut)
            .for_each(|cue| cue.remap_references(&map));
        page
    }
}

/// Something a hotkey or MIDI control starts.
#[derive(Clone, Copy, Debug)]
pub struct Trigger<'a> {
    pub hotkey: Option<&'a Chord>,
    pub midi: Option<MidiTrigger>,
    /// The button that has them, if none of the list's cues does.
    pub button: Option<ButtonId>,
    pub does: Triggered<'a>,
}

/// What a [`Trigger`] does.
#[derive(Clone, Copy, Debug)]
pub enum Triggered<'a> {
    Cue(&'a Cue),
    /// A button whose cue was deleted.
    Gone(CueId),
    /// Presses the soundboard button with this action.
    Action(&'a ButtonAction),
}

impl<'a> Trigger<'a> {
    /// The cue it starts, if it does.
    pub fn cue(&self) -> Option<&'a Cue> {
        match self.does {
            Triggered::Cue(cue) => Some(cue),
            Triggered::Gone(_) | Triggered::Action(_) => None,
        }
    }
}

impl Show {
    /// The buttons of all pages.
    pub fn buttons(&self) -> impl Iterator<Item = &BoardButton> {
        self.soundboard.iter().flat_map(|page| &page.buttons)
    }

    /// The cues the buttons have of their own.
    pub fn board_cues(&self) -> impl Iterator<Item = &Cue> {
        self.buttons().filter_map(BoardButton::own_cue)
    }

    pub fn button(&self, id: ButtonId) -> Option<&BoardButton> {
        self.buttons().find(|button| button.id == id)
    }

    /// The button `id` with its page.
    pub fn button_on_page(&self, id: ButtonId) -> Option<(&BoardPage, &BoardButton)> {
        self.soundboard.iter().find_map(|page| {
            let button = page.buttons.iter().find(|button| button.id == id)?;
            Some((page, button))
        })
    }

    pub fn button_mut(&mut self, id: ButtonId) -> Option<&mut BoardButton> {
        self.soundboard.iter_mut().flat_map(|page| &mut page.buttons).find(|button| button.id == id)
    }

    pub fn page(&self, id: PageId) -> Option<&BoardPage> {
        self.soundboard.iter().find(|page| page.id == id)
    }

    pub fn page_mut(&mut self, id: PageId) -> Option<&mut BoardPage> {
        self.soundboard.iter_mut().find(|page| page.id == id)
    }

    /// The page and button whose own cue `id` is, or that has it in its group.
    pub fn button_of(&self, id: CueId) -> Option<(&BoardPage, &BoardButton)> {
        self.soundboard.iter().find_map(|page| {
            let holds = |cue: &Cue| cue.id == id || cue.descendants().contains(&id);
            let button = page.buttons.iter().find(|button| button.own_cue().is_some_and(holds))?;
            Some((page, button))
        })
    }

    /// The cues that stand by themselves, in no group: the main list's, then the buttons' own.
    pub fn roots(&self) -> impl Iterator<Item = &Cue> {
        self.cues.iter().chain(self.board_cues())
    }

    pub fn roots_mut(&mut self) -> impl Iterator<Item = &mut Cue> {
        let buttons = self.soundboard.iter_mut().flat_map(|page| &mut page.buttons);
        self.cues.iter_mut().chain(buttons.filter_map(BoardButton::own_cue_mut))
    }

    /// Cues outside groups can have a hotkey and MIDI trigger.
    pub fn is_root(&self, id: CueId) -> bool {
        self.roots().any(|cue| cue.id == id)
    }

    /// All that is started by a hotkey or MIDI control of its own, in the order of the list and the pages.
    pub fn triggers(&self) -> impl Iterator<Item = Trigger<'_>> {
        let cues = self.cues.iter().map(|cue| Trigger {
            hotkey: cue.hotkey.as_ref(),
            midi: cue.midi_trigger,
            button: None,
            does: Triggered::Cue(cue),
        });
        let buttons = self.buttons().map(|button| {
            let does = match &button.content {
                ButtonContent::Cue(cue) => Triggered::Cue(cue),
                ButtonContent::Link(link) => {
                    self.cue(link.cue).map_or(Triggered::Gone(link.cue), Triggered::Cue)
                }
                ButtonContent::Action(action) => Triggered::Action(action),
            };
            Trigger { hotkey: button.hotkey(), midi: button.midi_trigger(), button: Some(button.id), does }
        });
        cues.chain(buttons).filter(|trigger| trigger.hotkey.is_some() || trigger.midi.is_some())
    }

    /// What one press starts, of the [`Show::triggers`] that `is_pressed` finds: the actions of buttons, which come
    /// before the cues (a key that fades everything out and starts a cue leaves that cue playing), and the cues, one
    /// with the trigger and a button that starts it only once (also one a button had that was deleted, which is an error).
    pub fn triggered(&self, is_pressed: impl Fn(&Trigger) -> bool) -> (Vec<&ButtonAction>, Vec<CueId>) {
        let (mut actions, mut cues) = (Vec::new(), Vec::new());
        for trigger in self.triggers().filter(is_pressed) {
            let cue = match trigger.does {
                Triggered::Cue(cue) => cue.id,
                Triggered::Gone(cue) => cue,
                Triggered::Action(button) => {
                    actions.push(button);
                    continue;
                }
            };
            if !cues.contains(&cue) {
                cues.push(cue);
            }
        }
        (actions, cues)
    }

    /// Gives the control cues on buttons targets they can have ([`without_previous`]); those in a button's group can
    /// have an entry before them. A linked one keeps what it shares: the cues linked with it would take the change.
    pub(crate) fn settle_targets(&mut self) {
        let buttons = self.soundboard.iter_mut().flat_map(|page| &mut page.buttons);
        buttons
            .filter_map(BoardButton::own_cue_mut)
            .filter(|cue| cue.link.is_none())
            .for_each(without_previous);
    }

    /// Repairs what a show file edited by hand can have: pages or buttons with the same id, a grid too large or too
    /// small for its buttons, two buttons in one cell. No button is dropped.
    pub(crate) fn mend_board(&mut self) {
        let (mut pages, mut buttons) = (std::collections::HashSet::new(), std::collections::HashSet::new());
        for page in &mut self.soundboard {
            if !pages.insert(page.id) {
                page.id = PageId::new();
                pages.insert(page.id);
            }
            let (max_column, max_row) = (BoardPage::MAX_COLUMNS - 1, BoardPage::MAX_ROWS - 1);
            for button in &mut page.buttons {
                if !buttons.insert(button.id) {
                    button.id = ButtonId::new();
                    buttons.insert(button.id);
                }
                button.cell.column = button.cell.column.min(max_column);
                button.cell.row = button.cell.row.min(max_row);
            }
            let (columns, rows) = page.least_size();
            page.columns = page.columns.clamp(columns, BoardPage::MAX_COLUMNS);
            page.rows = page.rows.clamp(rows, BoardPage::MAX_ROWS);
            for button in std::mem::take(&mut page.buttons) {
                let mut button = button;
                while page.at(button.cell).is_some() {
                    match page.free_from(button.cell).first() {
                        Some(cell) => button.cell = *cell,
                        None if page.rows < BoardPage::MAX_ROWS => page.rows += 1,
                        None if page.columns < BoardPage::MAX_COLUMNS => page.columns += 1,
                        // More buttons than a page can have: it stays in the same cell, behind the first.
                        None => break,
                    }
                }
                page.buttons.push(button);
            }
        }
    }
}

/// The targets of a control cue on a button, which has no entry before it: what would act on that one acts on
/// everything that runs, and a start cue, which cannot start that, has its cues yet to be chosen.
fn without_previous(cue: &mut Cue) {
    let starts = matches!(&cue.kind, CueKind::StartStop(control) if control.action == StartStopAction::Start);
    if let Some(targets @ Targets::Previous(_)) = cue.kind.targets_mut() {
        *targets = if starts { Targets::Cues(Vec::new()) } else { Targets::All(AllKeyword::All) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::edit::Editor;
    use crate::model::{ControlKind, GoToCue, GroupCue, PreviousKeyword, ResetCue, SoundCue};

    fn sound(file: &str) -> Cue {
        Cue::new(CueKind::Sound(SoundCue::new(file)))
    }

    /// Cues 1 and 2 in the list; a page with a sound, a button that starts cue 1 and a group with a sound inside.
    fn show() -> Show {
        let mut show = Show { cues: vec![sound("1.wav"), sound("2.wav")], ..Show::default() };
        let group =
            Cue::new(CueKind::Group(GroupCue { cues: vec![sound("inner.wav")], ..GroupCue::default() }));
        let mut page = BoardPage::new("Stings".into());
        page.buttons = vec![
            BoardButton::own(Cell::new(0, 0), sound("board.wav")),
            BoardButton::link(Cell::new(1, 0), show.cues[0].id),
            BoardButton::own(Cell::new(2, 1), group),
        ];
        show.soundboard.push(page);
        show
    }

    fn own(show: &Show, index: usize) -> Cue {
        show.soundboard[0].buttons[index].own_cue().unwrap().clone()
    }

    #[test]
    fn board_cues_are_found_like_those_of_the_list_but_are_not_in_it() {
        let show = show();
        let (first, group) = (own(&show, 0), own(&show, 2));
        let inner = group.descendants()[0];
        assert!(show.cue(first.id).is_some() && show.cue(inner).is_some());
        assert_eq!(show.parent(inner).map(|cue| cue.id), Some(group.id));
        assert_eq!(show.all().len(), 5);
        assert_eq!((show.index_of(first.id), show.next_after(first.id)), (None, None));
        assert!(show.is_root(first.id) && !show.is_root(inner));
        assert_eq!(show.button_of(inner).and_then(|(_, button)| button.cue_id()), Some(group.id));
        let files: Vec<_> = show.roots().flat_map(Cue::media_files).collect();
        assert_eq!(files, ["1.wav", "2.wav", "board.wav", "inner.wav"]);
    }

    #[test]
    fn deleting_a_cue_takes_its_button_along_but_not_one_that_starts_it() {
        let mut show = show();
        let (listed, first, group) = (show.cues[0].id, own(&show, 0).id, own(&show, 2));
        show.cues[1].kind = CueKind::Reset(ResetCue { targets: Targets::Cues(vec![first]), duration: 1.0 });
        let mut editor = Editor::new(show);
        editor.delete(&[listed, first, group.descendants()[0]]);
        let show = editor.show();
        let left: Vec<CueId> = show.buttons().filter_map(BoardButton::cue_id).collect();
        assert_eq!(left, [listed, group.id], "the button of the deleted cue says so");
        assert!(own(show, 1).descendants().is_empty());
        assert_eq!(show.cues[0].kind.targets(), Some(&Targets::Cues(vec![])));
        editor.undo();
        assert_eq!(editor.show().buttons().count(), 3);
    }

    #[test]
    fn a_copied_page_has_ids_of_its_own_and_no_triggers() {
        let mut show = show();
        let first = own(&show, 0).id;
        let page = &mut show.soundboard[0];
        page.hotkey = Some(Chord::new("F1", "F1"));
        let stop = ResetCue { targets: Targets::Cues(vec![first]), duration: 1.0 };
        page.buttons.push(BoardButton::own(Cell::new(3, 3), Cue::new(CueKind::Reset(stop))));
        page.buttons[0].own_cue_mut().unwrap().hotkey = Some(Chord::new("KeyA", "a"));
        let copy = page.duplicate();
        assert!(copy.hotkey.is_none() && copy.buttons.iter().all(|button| button.hotkey().is_none()));
        let copied = copy.buttons[0].cue_id();
        assert_ne!(copied, Some(first));
        let targets = copy.buttons[3].own_cue().unwrap().kind.targets();
        assert_eq!(targets, Some(&Targets::Cues(vec![copied.unwrap()])), "acts on the copy beside it");
        assert_eq!(copy.buttons[1].cue_id(), Some(show.cues[0].id), "still starts the cue of the list");
    }

    #[test]
    fn buttons_follow_cues_into_groups_and_out() {
        let show = show();
        let (first, second) = (show.cues[0].id, show.cues[1].id);
        let mut editor = Editor::new(show);
        let group = editor.group(&[first, second]).unwrap();
        assert_eq!(editor.show().soundboard[0].buttons[1].cue_id(), Some(group));
        editor.ungroup(&[group]);
        assert_eq!(editor.show().soundboard[0].buttons[1].cue_id(), Some(first));
    }

    #[test]
    fn a_damaged_board_is_repaired_without_losing_a_button() {
        let mut show = show();
        let page = &mut show.soundboard[0];
        (page.columns, page.rows) = (0, 200);
        page.buttons[1].cell = Cell::new(0, 0);
        page.buttons[1].id = page.buttons[0].id;
        page.buttons[2].cell = Cell::new(99, 0);
        let twin = page.clone();
        show.soundboard.push(twin);
        show.separate_ids();
        show.mend_board();
        for page in &show.soundboard {
            assert_eq!((page.columns, page.rows), (12, 10));
            let cells: std::collections::HashSet<Cell> =
                page.buttons.iter().map(|button| button.cell).collect();
            assert_eq!(cells.len(), 3);
        }
        let ids: std::collections::HashSet<ButtonId> = show.buttons().map(|button| button.id).collect();
        assert_eq!(ids.len(), 6);
        assert_ne!(show.soundboard[0].id, show.soundboard[1].id);
        let cues: std::collections::HashSet<CueId> = show.all().iter().map(|cue| cue.id).collect();
        assert_eq!(cues.len(), show.all().len());
    }

    #[test]
    fn a_buttons_cue_drops_what_only_the_list_has() {
        let mut cue = sound("a.wav");
        (cue.number, cue.advance.start_next) = ("12".into(), true);
        let button = BoardButton::own(Cell::new(0, 0), cue);
        let cue = button.own_cue().unwrap();
        assert!(cue.number.is_empty() && !cue.advance.start_next);
    }

    #[test]
    fn a_buttons_control_cue_has_no_previous_cue_to_act_on() {
        let previous = || Targets::Previous(PreviousKeyword::Previous);
        let reset = || Cue::new(CueKind::Reset(ResetCue { targets: previous(), duration: 1.0 }));
        let mut start = Cue::new(CueKind::control(ControlKind::StartStop, previous()));
        let CueKind::StartStop(control) = &mut start.kind else { unreachable!() };
        control.action = StartStopAction::Start;
        let (listed, own, inner) = (reset(), reset(), reset());
        let ids = [listed.id, own.id, start.id, inner.id];
        let group = GroupCue { cues: vec![sound("inner.wav"), inner], ..GroupCue::default() };
        let mut editor = Editor::new(show());
        editor.change(|show| {
            show.cues.push(listed);
            for (row, cue) in [own, start, Cue::new(CueKind::Group(group))].into_iter().enumerate() {
                show.soundboard[0].buttons.push(BoardButton::own(Cell::new(4, row as u8), cue));
            }
        });
        let targets = |editor: &Editor| ids.map(|id| editor.show().cue(id).unwrap().kind.targets().cloned());
        let all = Targets::All(AllKeyword::All);
        let settled = [previous(), all, Targets::Cues(Vec::new()), previous()].map(Some);
        assert_eq!(targets(&editor), settled, "only those that stand on a button");

        // Linked with one of the list it keeps that one's, and so does that one.
        editor.link(ids[0], &[ids[1]]).unwrap();
        assert_eq!(targets(&editor)[..2], [Some(previous()), Some(previous())]);
        editor.unlink(&ids[..2]);
        assert_eq!(targets(&editor), settled);
    }

    #[test]
    fn free_cells_start_at_the_one_pointed_at() {
        let show = show();
        let cells = show.soundboard[0].free_from(Cell::new(1, 1));
        assert_eq!(cells[..2], [Cell::new(1, 1), Cell::new(3, 1)]);
        assert_eq!(cells.last(), Some(&Cell::new(0, 1)));
        assert_eq!(cells.len(), 17);
    }

    #[test]
    fn a_press_starts_each_cue_once_after_the_actions() {
        let mut show = show();
        let key = Chord::new("KeyR", "r");
        // Cue 1 and the button that starts it have the same key, and so has an action further down.
        show.cues[0].hotkey = Some(key.clone());
        let (first, page) = (show.cues[0].id, &mut show.soundboard[0]);
        let ButtonContent::Link(link) = &mut page.buttons[1].content else { panic!("a link") };
        link.hotkey = Some(key.clone());
        page.buttons.push(BoardButton::action(Cell::new(3, 0), BoardAction::FadeAll));
        let ButtonContent::Action(fade) = &mut page.buttons[3].content else { panic!("an action") };
        fade.hotkey = Some(key.clone());
        let (actions, cues) = show.triggered(|trigger| trigger.hotkey == Some(&key));
        assert_eq!(actions.iter().map(|button| button.action).collect::<Vec<_>>(), [BoardAction::FadeAll]);
        assert_eq!(cues, [first]);
        show.cues.remove(0);
        assert_eq!(
            show.triggered(|trigger| trigger.hotkey == Some(&key)).1,
            [first],
            "deleted: the press says so"
        );
        let (actions, cues) = show.triggered(|trigger| trigger.midi.is_some());
        assert!(actions.is_empty() && cues.is_empty());
    }

    #[test]
    fn triggers_name_the_cue_a_button_starts_or_its_action() {
        let mut show = show();
        let goto = Cue::new(CueKind::GoTo(GoToCue::default()));
        show.soundboard[0].buttons.push(BoardButton::own(Cell::new(4, 0), goto));
        let listed = show.cues[0].id;
        let ButtonContent::Link(link) = &mut show.soundboard[0].buttons[1].content else { unreachable!() };
        link.hotkey = Some(Chord::new("KeyA", "a"));
        let mut fade = BoardButton::action(Cell::new(4, 1), BoardAction::FadeAll);
        let ButtonContent::Action(action) = &mut fade.content else { unreachable!() };
        action.midi_trigger = Some(MidiTrigger::Note { channel: 0, note: 60 });
        show.soundboard[0].buttons.push(fade);
        let triggers: Vec<_> = show.triggers().collect();
        assert_eq!(triggers.len(), 2);
        assert_eq!(triggers[0].cue().map(|cue| cue.id), Some(listed));
        let Triggered::Action(action) = triggers[1].does else { panic!("{triggers:?}") };
        assert_eq!(action.action, BoardAction::FadeAll);
    }
}
