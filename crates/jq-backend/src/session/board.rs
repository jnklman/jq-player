//! Editing the soundboard: its pages and buttons. A button's own cue is edited like any other (`EditOp::UpdateCue`).

use jq_core::{LocalSettings, Notice, keys, midi};
use jq_i18n::t;
use jq_show::{
    BoardAction, BoardButton, BoardPage, ButtonAction, ButtonContent, ButtonId, ButtonLink, Cell, Chord, Cue,
    CueId, CueKind, MidiTrigger, PageId, SecondTrigger, Show,
};

use super::{EditOp, Session};
use crate::error::{AppError, Error};

#[derive(Debug)]
pub enum BoardOp {
    /// Carries out `op`, which adds cues, with the new ones on buttons instead of in the list: in `cell` and the next
    /// free ones. Without a page a first one is made.
    Fill {
        page: Option<PageId>,
        cell: Cell,
        op: Box<EditOp>,
    },
    /// Adds buttons that start these cues of the list, in the same cells as [`BoardOp::Fill`].
    AddLinks {
        page: Option<PageId>,
        cell: Cell,
        cues: Vec<CueId>,
    },
    /// Adds buttons with copies of these cues of the list of their own, in the same cells as [`BoardOp::Fill`].
    AddCopies {
        page: Option<PageId>,
        cell: Cell,
        cues: Vec<CueId>,
    },
    /// What a button that starts a cue of the list has of its own.
    SetLink {
        button: ButtonId,
        link: ButtonLink,
    },
    /// Adds a button that does `action`, in the same cell as [`BoardOp::Fill`] would.
    AddAction {
        page: Option<PageId>,
        cell: Cell,
        action: BoardAction,
    },
    /// What a button without a cue does, and what it has of its own.
    SetAction {
        button: ButtonId,
        action: ButtonAction,
    },
    /// To another cell; a button there takes its place.
    MoveButton {
        button: ButtonId,
        page: PageId,
        cell: Cell,
    },
    /// Deletes buttons, with the cues they have of their own.
    DeleteButtons {
        buttons: Vec<ButtonId>,
    },
    /// Adds an empty page after the last one.
    AddPage,
    /// Replaces a page's settings; its buttons stay. The grid keeps room for them.
    SetPage {
        page: BoardPage,
    },
    DuplicatePage {
        page: PageId,
    },
    DeletePage {
        page: PageId,
    },
    /// To place `to` among the other pages.
    MovePage {
        page: PageId,
        to: usize,
    },
}

/// Where new cues go instead of into the list.
#[derive(Clone, Copy)]
pub(super) struct Place {
    page: Option<PageId>,
    cell: Cell,
}

impl Session {
    pub(super) fn edit_board(&mut self, op: BoardOp, notices: &mut Vec<Notice>) -> Result<(), Error> {
        match op {
            BoardOp::Fill { page, cell, op } => {
                let adds = matches!(
                    *op,
                    EditOp::AddSounds { .. }
                        | EditOp::AddControl { .. }
                        | EditOp::AddPreset { .. }
                        | EditOp::AddOsc { .. }
                        | EditOp::AddMidi { .. }
                        | EditOp::AddPlaylist { .. }
                        | EditOp::AddPlaceholder { .. }
                        | EditOp::AddGoto { .. }
                        | EditOp::AddGroup { .. }
                        | EditOp::Paste { .. }
                );
                if !adds {
                    return Err(AppError::NotOnBoard.into());
                }
                self.on_board(Place { page, cell }, |session| session.edit(*op, notices))?;
            }
            BoardOp::AddLinks { page, cell, cues } => {
                let show = self.editor.show();
                // In list order, whatever the order they were picked in.
                let listed = show.cues.iter().filter(|cue| cues.contains(&cue.id) && !cue.is_scene());
                let buttons: Vec<BoardButton> =
                    listed.map(|cue| BoardButton::link(Cell::new(0, 0), cue.id)).collect();
                if buttons.is_empty() {
                    return Err(AppError::NotOnBoard.into());
                }
                self.put_buttons(Place { page, cell }, buttons, |_| {})?;
            }
            BoardOp::AddCopies { page, cell, cues } => {
                let show = self.editor.show();
                let listed = show.cues.iter().filter(|cue| cues.contains(&cue.id) && !cue.is_scene());
                let buttons = BoardButton::copies(listed);
                if buttons.is_empty() {
                    return Err(AppError::NotOnBoard.into());
                }
                self.put_buttons(Place { page, cell }, buttons, |_| {})?;
            }
            BoardOp::SetLink { button, mut link } => {
                check_trigger(&self.settings, &mut link.hotkey, link.midi_trigger)?;
                link.label = link.label.filter(|label| !label.trim().is_empty());
                self.set_content(button, ButtonContent::Link(link))?;
            }
            BoardOp::AddAction { page, cell, action } => {
                let action = valid_time(action);
                self.put_buttons(Place { page, cell }, vec![BoardButton::action(cell, action)], |_| {})?;
            }
            BoardOp::SetAction { button, mut action } => {
                action.action = valid_time(action.action);
                check_trigger(&self.settings, &mut action.hotkey, action.midi_trigger)?;
                action.label = action.label.filter(|label| !label.trim().is_empty());
                self.set_content(button, ButtonContent::Action(action))?;
            }
            BoardOp::MoveButton { button, page, cell } => self.move_button(button, page, cell)?,
            BoardOp::DeleteButtons { buttons } => {
                let show = self.editor.show();
                let own: Vec<CueId> = show
                    .buttons()
                    .filter(|button| buttons.contains(&button.id))
                    .filter_map(|button| button.own_cue().map(|cue| cue.id))
                    .collect();
                self.editor.delete(&own);
                self.editor.change(|show| {
                    for page in &mut show.soundboard {
                        page.buttons.retain(|button| !buttons.contains(&button.id));
                    }
                });
                self.editor.join_last();
            }
            BoardOp::AddPage => {
                let page = new_page(self.editor.show());
                self.editor.change(|show| show.soundboard.push(page));
            }
            BoardOp::SetPage { mut page } => {
                check_trigger(&self.settings, &mut page.hotkey, page.midi_trigger)?;
                let old = self.editor.show().page(page.id).ok_or(AppError::PageNotFound)?;
                let (columns, rows) = old.least_size();
                page.columns = page.columns.clamp(columns, BoardPage::MAX_COLUMNS);
                page.rows = page.rows.clamp(rows, BoardPage::MAX_ROWS);
                self.editor.change(|show| {
                    if let Some(old) = show.page_mut(page.id) {
                        let buttons = std::mem::take(&mut old.buttons);
                        *old = BoardPage { buttons, ..page };
                    }
                });
            }
            BoardOp::DuplicatePage { page } => {
                let show = self.editor.show();
                let index =
                    show.soundboard.iter().position(|old| old.id == page).ok_or(AppError::PageNotFound)?;
                let mut copy = show.soundboard[index].duplicate();
                copy.name = t!("session.title.page_copy", name = copy.name);
                self.editor.change(|show| show.soundboard.insert(index + 1, copy));
            }
            BoardOp::DeletePage { page } => {
                let old = self.editor.show().page(page).ok_or(AppError::PageNotFound)?;
                let own: Vec<CueId> =
                    old.buttons.iter().filter_map(|button| button.own_cue().map(|cue| cue.id)).collect();
                // So that no cue keeps one of them as its target.
                self.editor.delete(&own);
                self.editor.change(|show| show.soundboard.retain(|old| old.id != page));
                self.editor.join_last();
            }
            BoardOp::MovePage { page, to } => {
                let pages = &self.editor.show().soundboard;
                let from = pages.iter().position(|old| old.id == page).ok_or(AppError::PageNotFound)?;
                let to = to.min(pages.len() - 1);
                if from != to {
                    self.editor.change(|show| {
                        let page = show.soundboard.remove(from);
                        show.soundboard.insert(to, page);
                    });
                }
            }
        }
        Ok(())
    }

    /// Gives a button without a cue of its own new content of the same kind.
    fn set_content(&mut self, id: ButtonId, content: ButtonContent) -> Result<(), Error> {
        let old = self.editor.show().button(id).ok_or(AppError::ButtonNotFound)?;
        if std::mem::discriminant(&old.content) != std::mem::discriminant(&content) {
            return Err(AppError::ButtonNotFound.into());
        }
        self.editor.change(|show| {
            if let Some(button) = show.button_mut(id) {
                button.content = content;
            }
        });
        Ok(())
    }

    /// Does `edit` with new cues going to `place`.
    fn on_board(
        &mut self,
        place: Place,
        edit: impl FnOnce(&mut Self) -> Result<(), Error>,
    ) -> Result<(), Error> {
        self.board_place = Some(place);
        let done = edit(self);
        self.board_place = None;
        done
    }

    /// The place of the button whose own cue `id` is: where a copy of it or what is pasted after it goes.
    fn place_of(&self, id: CueId) -> Option<Place> {
        let (page, button) = self.editor.show().button_of(id)?;
        (button.cue_id() == Some(id)).then_some(Place { page: Some(page.id), cell: button.cell })
    }

    /// A copy of a button's own cue `id` in the next free cell. `None`: it is no such cue.
    pub(super) fn duplicate_button(&mut self, id: CueId, linked: bool) -> Option<Result<(), Error>> {
        let place = self.place_of(id)?;
        let original = self.editor.show().cue(id)?;
        let mut copy = original.clone();
        copy.renew_ids();
        (copy.hotkey, copy.midi_trigger) = (None, None);
        let link = (linked && copy.can_link()).then(|| original.link.unwrap_or_default());
        copy.link = link;
        let button = BoardButton::own(place.cell, copy);
        Some(self.put_buttons(place, vec![button], |show| {
            if let Some(original) = show.cue_mut(id) {
                original.link = link.or(original.link);
            }
        }))
    }

    /// Pastes after a button's own cue `id`, or in place of it once it was deleted from `place`.
    pub(super) fn paste_on_board(&mut self, id: CueId, linked: bool) -> Option<Result<(), Error>> {
        let place = self.place_of(id)?;
        Some(self.on_board(place, |session| session.paste_at(None, None, linked)))
    }

    /// Like [`Session::paste_replace`] where the first of `ids` is a button's own cue.
    pub(super) fn replace_on_board(&mut self, first: CueId, ids: &[CueId]) -> Option<Result<(), Error>> {
        let place = self.place_of(first)?;
        self.editor.delete(ids);
        let pasted = self.on_board(place, |session| session.paste_at(None, None, false));
        match &pasted {
            Ok(()) => self.editor.join_last(),
            Err(_) => self.editor.revert(),
        }
        Some(pasted)
    }

    /// New cues as buttons at `place`, one undo step with what `also` does.
    pub(super) fn place_on_board(
        &mut self,
        place: Place,
        cues: Vec<Cue>,
        also: impl FnOnce(&mut Show),
    ) -> Result<(), Error> {
        if cues.iter().any(|cue| matches!(cue.kind, CueKind::Scene(_) | CueKind::Wait(_))) {
            return Err(AppError::NotOnBoard.into());
        }
        let buttons = cues
            .into_iter()
            .map(|mut cue| {
                let plays = matches!(cue.kind, CueKind::Sound(_) | CueKind::Playlist(_) | CueKind::Group(_));
                if plays && cue.second_trigger == SecondTrigger::Ignore {
                    cue.second_trigger = SecondTrigger::Restart;
                }
                BoardButton::own(place.cell, cue)
            })
            .collect();
        self.put_buttons(place, buttons, also)
    }

    /// Puts `buttons` into the free cells from `place` on; the page gets more rows where they do not suffice.
    fn put_buttons(
        &mut self,
        place: Place,
        mut buttons: Vec<BoardButton>,
        also: impl FnOnce(&mut Show),
    ) -> Result<(), Error> {
        let show = self.editor.show();
        let mut page = match place.page {
            Some(id) => show.page(id).ok_or(AppError::PageNotFound)?.clone(),
            None => new_page(show),
        };
        let mut cells = page.free_from(place.cell);
        while cells.len() < buttons.len() && page.rows < BoardPage::MAX_ROWS {
            page.rows += 1;
            cells = page.free_from(place.cell);
        }
        if cells.len() < buttons.len() {
            return Err(AppError::BoardFull { free: cells.len(), wanted: buttons.len() }.into());
        }
        for (button, cell) in buttons.iter_mut().zip(cells) {
            button.cell = cell;
        }
        page.buttons.extend(buttons);
        self.editor.change(|show| {
            match show.page_mut(page.id) {
                Some(old) => *old = page,
                None => show.soundboard.push(page),
            }
            also(show);
        });
        Ok(())
    }

    fn move_button(&mut self, id: ButtonId, page: PageId, cell: Cell) -> Result<(), Error> {
        let show = self.editor.show();
        let on = |show: &Show| {
            let mut pages = show.soundboard.iter();
            pages.find(|page| page.buttons.iter().any(|button| button.id == id)).map(|page| page.id)
        };
        let (from, old) =
            on(show).zip(show.button(id).map(|button| button.cell)).ok_or(AppError::ButtonNotFound)?;
        let to = show.page(page).ok_or(AppError::PageNotFound)?;
        if cell.column >= to.columns || cell.row >= to.rows {
            return Err(AppError::ButtonNotFound.into());
        }
        if (from, old) == (page, cell) {
            return Ok(());
        }
        self.editor.change(|show| {
            let mut take = |page: PageId, wanted: &dyn Fn(&BoardButton) -> bool| {
                let buttons = &mut show.page_mut(page)?.buttons;
                buttons.iter().position(wanted).map(|index| buttons.remove(index))
            };
            let moved = take(from, &|button| button.id == id);
            let displaced = take(page, &|button| button.cell == cell);
            for (button, page, cell) in [(moved, page, cell), (displaced, from, old)] {
                if let Some((mut button, page)) = button.zip(show.page_mut(page)) {
                    button.cell = cell;
                    page.buttons.push(button);
                }
            }
        });
        Ok(())
    }
}

/// A load at a time no earlier than the GO (an invalid time is 0); other actions as they are.
fn valid_time(action: BoardAction) -> BoardAction {
    match action {
        BoardAction::LoadAt { cue, secs, start } => BoardAction::load_at(cue, secs, start),
        other => other,
    }
}

/// An empty page named after its place.
fn new_page(show: &Show) -> BoardPage {
    BoardPage::new(t!("session.title.page", number = show.soundboard.len() + 1))
}

/// Refuses a hotkey or MIDI trigger that the app or a global shortcut uses; an empty hotkey becomes none.
pub(super) fn check_trigger(
    settings: &LocalSettings,
    hotkey: &mut Option<Chord>,
    trigger: Option<MidiTrigger>,
) -> Result<(), Error> {
    *hotkey = hotkey.take().filter(|key| !key.code.trim().is_empty());
    if let Some(key) = hotkey {
        if keys::is_fixed(key) {
            return Err(AppError::HotkeyFixed { key: key.clone() }.into());
        }
        if let Some(action) = keys::bound(&settings.keys, key) {
            return Err(AppError::HotkeyGlobal { key: key.clone(), action }.into());
        }
    }
    if let Some(action) = trigger.and_then(|trigger| midi::bound(&settings.midi, trigger)) {
        return Err(AppError::MidiGlobal { action }.into());
    }
    Ok(())
}
