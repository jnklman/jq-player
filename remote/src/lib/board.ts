// This device's own arrangement of a soundboard page, put together with the show's. The program keeps only the buttons
// the device moved (`crates/jq-backend/src/remote/boards.rs`); the rest, and whatever is new, follows the show.

import type { BoardCell, ButtonId, ButtonPage, SoundboardButton } from './api';

export type Cells = Record<ButtonId, BoardCell>;

const key = ({ column, row }: BoardCell) => `${column},${row}`;
const same = (a: BoardCell, b: BoardCell) => a.column === b.column && a.row === b.row;
const byCell = (a: BoardCell, b: BoardCell) => a.row - b.row || a.column - b.column;

/** The page's cells row by row. */
export function cellsOf({ columns, rows }: { columns: number; rows: number }): BoardCell[] {
  return Array.from({ length: columns * rows }, (_, i) => ({ column: i % columns, row: Math.floor(i / columns) }));
}

/**
 * The page's buttons where this device has them, row by row. A moved button is in its cell of the device (if the page
 * still has that), any other in the show's; where that is taken on the device, in the first free one.
 */
export function arranged(page: ButtonPage, own: Cells | undefined): SoundboardButton[] {
  const buttons = [...page.buttons].sort(byCell);
  const taken = new Set<string>();
  const placed: SoundboardButton[] = [];
  const put = (button: SoundboardButton, { column, row }: BoardCell) => {
    const inside = column < page.columns && row < page.rows;
    if (!inside || taken.has(key({ column, row }))) return false;
    taken.add(key({ column, row }));
    placed.push({ ...button, column, row });
    return true;
  };
  const left = buttons.filter((button) => !own?.[button.id] || !put(button, own[button.id]));
  const homeless = left.filter((button) => !put(button, button));
  const free = cellsOf(page).filter((cell) => !taken.has(key(cell)));
  homeless.forEach((button, i) => put(button, free[i] ?? button));
  return placed.sort(byCell);
}

/**
 * What the device keeps once `button` goes to the cell `to`, and what is there to the cell it came from: the buttons
 * that are then elsewhere than in the show.
 */
export function moved(page: ButtonPage, own: Cells | undefined, button: ButtonId, to: BoardCell): Cells {
  const now = arranged(page, own);
  const from = now.find((each) => each.id === button);
  const cells: Cells = {};
  for (const each of now) {
    const cell = !from ? each : each.id === button ? to : same(each, to) ? from : each;
    const home = page.buttons.find((other) => other.id === each.id);
    if (home && !same(home, cell)) cells[each.id] = { column: cell.column, row: cell.row };
  }
  return cells;
}
