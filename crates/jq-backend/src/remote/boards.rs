//! How a device has arranged the soundboard's buttons for itself, per show. Only where a button is on that device
//! changes: the show, its keys and the other devices stay as they are. Kept are the buttons the device moved, not where
//! all of them are, so what it left alone follows the show; the page puts both together (`remote/src/lib/board.ts`).

use std::collections::BTreeMap;

use jq_show::{BoardPage, ButtonId, Cell, PageId};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use jq_core::error::{AppError, Error};

/// Where a device has the buttons it moved on one page.
pub type Cells = BTreeMap<ButtonId, Cell>;

/// Shows whose arrangement a device keeps; the one arranged longest ago goes first.
const MAX_SHOWS: usize = 20;
/// Arranged pages of one show.
const MAX_PAGES: usize = 100;
/// Buttons of one page.
const MAX_BUTTONS: usize = BoardPage::MAX_COLUMNS as usize * BoardPage::MAX_ROWS as usize;

/// A device's arrangement of one show's soundboard.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct OwnBoard {
    /// The show's id.
    pub show: Uuid,
    /// Only pages with a button that was moved.
    pub pages: BTreeMap<PageId, Cells>,
}

/// A change to a device's arrangement of `show`.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct BoardChange {
    pub show: Uuid,
    /// The page arranged; `None`: every page is as in the show again.
    pub page: Option<PageId>,
    /// All buttons moved on it; none: it is as in the show again.
    #[serde(default)]
    pub cells: Cells,
}

/// Refuses cells no page has, and more than a page can have.
pub fn check(change: &BoardChange) -> Result<(), Error> {
    let fits = |cell: &Cell| cell.column < BoardPage::MAX_COLUMNS && cell.row < BoardPage::MAX_ROWS;
    if change.cells.len() > MAX_BUTTONS || !change.cells.values().all(fits) {
        return Err(AppError::RemoteBadCall { error: "cells".into() }.into());
    }
    Ok(())
}

/// Takes `change` into a device's arrangements.
pub fn arrange(boards: &mut Vec<OwnBoard>, change: BoardChange) {
    let BoardChange { show, page, cells } = change;
    let known = boards.iter().position(|board| board.show == show).map(|at| boards.remove(at));
    let mut board = known.unwrap_or(OwnBoard { show, pages: BTreeMap::new() });
    match page {
        None => board.pages.clear(),
        Some(page) if cells.is_empty() => drop(board.pages.remove(&page)),
        Some(page) => {
            while board.pages.len() >= MAX_PAGES && !board.pages.contains_key(&page) {
                board.pages.pop_first();
            }
            board.pages.insert(page, cells);
        }
    }
    if !board.pages.is_empty() {
        boards.push(board);
    }
    let over = boards.len().saturating_sub(MAX_SHOWS);
    boards.drain(..over);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn change(show: Uuid, page: Option<PageId>, cells: &[(ButtonId, Cell)]) -> BoardChange {
        BoardChange { show, page, cells: cells.iter().copied().collect() }
    }

    #[test]
    fn pages_are_arranged_and_reset_one_by_one_or_all() {
        let (show, first, second) = (Uuid::new_v4(), PageId::new(), PageId::new());
        let moved = [(ButtonId::new(), Cell::new(2, 1))];
        let mut boards = Vec::new();
        arrange(&mut boards, change(show, Some(first), &moved));
        arrange(&mut boards, change(show, Some(second), &moved));
        assert_eq!((boards.len(), boards[0].pages.len()), (1, 2));
        arrange(&mut boards, change(show, Some(first), &[]));
        assert_eq!(boards[0].pages.keys().collect::<Vec<_>>(), [&second]);
        arrange(&mut boards, change(show, None, &[]));
        assert!(boards.is_empty(), "nothing kept for a show as it is");
    }

    #[test]
    fn the_shows_arranged_last_are_kept() {
        let page = PageId::new();
        let moved = [(ButtonId::new(), Cell::new(0, 0))];
        let shows: Vec<Uuid> = (0..MAX_SHOWS + 1).map(|_| Uuid::new_v4()).collect();
        let mut boards = Vec::new();
        for show in &shows[..MAX_SHOWS] {
            arrange(&mut boards, change(*show, Some(page), &moved));
        }
        arrange(&mut boards, change(shows[0], Some(page), &moved));
        arrange(&mut boards, change(shows[MAX_SHOWS], Some(page), &moved));
        let kept = |show| boards.iter().any(|board| board.show == show);
        assert_eq!(boards.len(), MAX_SHOWS);
        assert!(kept(shows[0]) && !kept(shows[1]) && kept(shows[MAX_SHOWS]));
    }

    #[test]
    fn cells_outside_every_grid_are_refused() {
        let page = Some(PageId::new());
        let at = |column, row| change(Uuid::nil(), page, &[(ButtonId::new(), Cell::new(column, row))]);
        assert!(check(&at(11, 9)).is_ok());
        assert!(check(&at(12, 0)).is_err() && check(&at(0, 10)).is_err());
        let many: Vec<_> = (0..=MAX_BUTTONS).map(|_| (ButtonId::new(), Cell::new(0, 0))).collect();
        assert!(check(&change(Uuid::nil(), page, &many)).is_err());
    }
}
