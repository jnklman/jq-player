import { describe, expect, it } from 'vitest';

import type { BoardCell, ButtonPage } from './api';
import { arranged, moved } from './board';

const at = (column: number, row: number): BoardCell => ({ column, row });

function page(cells: Record<string, BoardCell>, columns = 3, rows = 2): ButtonPage {
  const buttons = Object.entries(cells).map(([id, cell]) => ({ id, ...cell, label: null, color: null, cue: id }));
  return { id: 'p', name: '', color: null, columns, rows, buttons };
}

const places = (shown: ButtonPage, own?: Record<string, BoardCell>) =>
  Object.fromEntries(arranged(shown, own).map(({ id, column, row }) => [id, at(column, row)]));

describe('a device’s own arrangement', () => {
  const shown = page({ a: at(0, 0), b: at(1, 0), c: at(0, 1) });

  it('is the show’s until a button was moved, row by row', () => {
    expect(arranged(shown, undefined).map(({ id }) => id)).toEqual(['a', 'b', 'c']);
    expect(places(shown)).toEqual({ a: at(0, 0), b: at(1, 0), c: at(0, 1) });
  });

  it('keeps only what was moved: to an empty cell, or two that changed places', () => {
    expect(moved(shown, undefined, 'a', at(2, 1))).toEqual({ a: at(2, 1) });
    const swapped = moved(shown, undefined, 'a', at(1, 0));
    expect(swapped).toEqual({ a: at(1, 0), b: at(0, 0) });
    expect(moved(shown, swapped, 'a', at(0, 0))).toEqual({});
  });

  it('puts a new button into its cell, or the first free one where that is taken', () => {
    const own = { a: at(2, 0) };
    expect(places(page({ a: at(0, 0), b: at(1, 0), n: at(2, 0) }), own)).toEqual({
      a: at(2, 0),
      b: at(1, 0),
      n: at(0, 0),
    });
  });

  it('loses no button when the page got smaller or another one was deleted', () => {
    expect(places(page({ a: at(0, 0), b: at(1, 0) }, 2, 1), { a: at(2, 1) })).toEqual({ a: at(0, 0), b: at(1, 0) });
    expect(places(page({ a: at(0, 0) }), { a: at(1, 1), gone: at(0, 0) })).toEqual({ a: at(1, 1) });
  });
});
