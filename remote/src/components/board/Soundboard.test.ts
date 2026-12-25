import { fireEvent, screen } from '@testing-library/svelte';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

import type { ButtonPage, Cue, SoundboardButton } from '../../lib/api';
import { HOLDING_INTERVAL } from '../../lib/holds.svelte';
import { setFollows, soundboard } from '../../lib/soundboard.svelte';
import { ui } from '../../lib/store.svelte';
import { remote } from '../../remote.svelte';
import RemoteApp from '../../RemoteApp.svelte';
import { backend } from '../../test/backend';
import { active, live, playlist, runtime, sound, view } from '../../test/fixtures';
import { renderUi } from '../../test/render';
import { asControl, loadShow, settle } from '../../test/store';
import Soundboard from './Soundboard.svelte';

const face = { label: null, color: null };
const cue = (id: string, column: number): SoundboardButton => ({ id, column, row: 0, ...face, cue: id });

function pages(): ButtonPage[] {
  const size = { color: null, columns: 4, rows: 2 };
  return [
    {
      id: 'p1',
      name: 'Act 1',
      ...size,
      buttons: [
        cue('bell', 0),
        cue('horn', 1),
        { id: 'b-link', column: 2, row: 0, ...face, link: 'listed' },
        { id: 'b-fade', column: 3, row: 0, ...face, action: 'fade_all' },
        { id: 'b-open', column: 0, row: 1, ...face, action: { open_page: 'p2' } },
        { id: 'b-load', column: 1, row: 1, ...face, action: { load_at: { cue: 'listed', secs: 90.5, start: false } } },
        { id: 'b-start', column: 2, row: 1, ...face, action: { load_at: { cue: 'listed', secs: 5, start: true } } },
      ],
    },
    { id: 'p2', name: 'Act 2', ...size, buttons: [cue('wind', 0)] },
  ];
}

async function load(state = runtime(), cues: Cue[] = [sound('listed', { title: 'Rain' })]) {
  const own = (id: string, title: string) => sound(id, { title });
  const board = [
    { id: 'p1', cues: [own('bell', 'Bell'), own('horn', 'Horn')] },
    { id: 'p2', cues: [own('wind', 'Wind')] },
  ];
  await loadShow(view(cues, { show: { board, soundboard: { show: 's', pages: pages() } } as never }), state);
}

const button = (name: RegExp) => screen.getByRole('button', { name });
const down = (element: Element, pointerId: number) =>
  fireEvent.pointerDown(element, { pointerId, pointerType: 'touch', button: 0 });
const up = (pointerId: number) => fireEvent.pointerUp(window, { pointerId, pointerType: 'touch' });
const held = () => backend.invoked('hold_cue').map(({ cue, held }) => `${held ? '+' : '-'}${cue as string}`);

describe('Soundboard', () => {
  beforeEach(async () => {
    asControl();
    setFollows(false);
    await load();
  });
  afterEach(() => vi.useRealTimers());

  it('shows the time of a live cue until it is stopped, and first of all that it has no signal', async () => {
    const cues = [live('listed', { title: 'Host' })];
    const playing = active('listed', { elapsed: 5, remaining: null });
    await load(runtime({ active: [playing] }), cues);
    await renderUi(Soundboard);
    expect(button(/^Host/)).toHaveAccessibleName('Host, 5.0 s');
    await backend.state(runtime({ active: [{ ...playing, dry: true }] }));
    expect(button(/^Host/)).toHaveAccessibleName('Host, No signal');
    expect(screen.getByText('No signal').parentElement).toHaveClass('text-stop-soft');
  });

  it('shows a playlist in its gap as running, but no cue in its pre-wait', async () => {
    const lit = () => button(/^Rain/).getAttribute('style');
    const cues = [playlist('listed', 2, { title: 'Rain' })];
    await load(runtime(), cues);
    await renderUi(Soundboard);
    const dark = lit();
    await backend.state(runtime({ waiting: [{ cue: 'listed', remaining: 2, progress: 0, paused: false }] } as never));
    expect(lit()).toBe(dark);
    const gap = { cue: 'listed', remaining: 2, next: { index: 1, count: 2 }, paused: false };
    await backend.state(runtime({ gaps: [gap] }));
    expect(lit()).not.toBe(dark);
    await backend.state(runtime({ gaps: [{ ...gap, paused: true }] }));
    expect(lit()).toBe(dark);
  });

  it('names an untitled cue by its type in full, and says only to screen readers what it is doing', async () => {
    await load(runtime(), [sound('listed', { title: '' })]);
    await renderUi(Soundboard);
    expect(button(/^Sound cue/)).toBeInTheDocument();
    await backend.state(runtime({ active: [active('listed', { elapsed: 5, remaining: 55, paused: true })] }));
    const name = button(/^Sound cue/).getAttribute('aria-label') ?? '';
    expect(name).toMatch(/paused/i);
    expect(button(/^Sound cue/)).not.toHaveTextContent(/paused/i);
  });

  it('marks a disarmed cue, unless it still runs', async () => {
    const cues = [sound('listed', { title: 'Rain', disarmed: true })];
    await load(runtime(), cues);
    await renderUi(Soundboard);
    expect(button(/^Rain/)).toHaveAccessibleName('Rain, Disarmed');
    expect(screen.getByText('Rain')).toHaveClass('line-through');
    await backend.state(runtime({ active: [active('listed')] }));
    expect(screen.getByText('Rain')).not.toHaveClass('line-through');
  });

  it('holds each button as long as its own finger is down', async () => {
    await renderUi(Soundboard);
    await down(button(/^Bell/), 1);
    await down(button(/^Horn/), 2);
    await down(button(/^Rain/), 3);
    expect(held()).toEqual(['+bell', '+horn', '+listed']);
    expect(button(/^Horn/)).toHaveAttribute('data-down');
    await up(2);
    expect(held().slice(3)).toEqual(['-horn']);
    expect(button(/^Horn/)).not.toHaveAttribute('data-down');
    expect(button(/^Bell/)).toHaveAttribute('data-down');
    await up(1);
    await up(3);
    expect(held().slice(4)).toEqual(['-bell', '-listed']);
  });

  it('lets go of a button only with the last of its fingers', async () => {
    await renderUi(Soundboard);
    await down(button(/^Bell/), 1);
    await down(button(/^Bell/), 2);
    await up(1);
    expect(held()).toEqual(['+bell', '+bell']);
    await up(2);
    expect(held().at(-1)).toBe('-bell');
  });

  it('tells the program that it still holds, until it no longer does', async () => {
    await renderUi(Soundboard);
    vi.useFakeTimers();
    await down(button(/^Bell/), 1);
    vi.advanceTimersByTime(3 * HOLDING_INTERVAL);
    expect(backend.held).toBe(3);
    await up(1);
    vi.advanceTimersByTime(3 * HOLDING_INTERVAL);
    expect(backend.held).toBe(3);
  });

  it('lets go when the controls are locked or the panel goes', async () => {
    const { unmount } = await renderUi(Soundboard);
    await down(button(/^Bell/), 1);
    ui.remote!.locked = true;
    await settle();
    expect(held()).toEqual(['+bell', '-bell']);
    expect(button(/^Bell/)).toBeDisabled();
    ui.remote!.locked = false;
    await settle();
    await down(button(/^Horn/), 2);
    unmount();
    expect(held().at(-1)).toBe('-horn');
  });

  it('turns its own page with a button, while another finger holds a sound', async () => {
    await renderUi(Soundboard);
    await down(button(/^Bell/), 1);
    await down(button(/Act 2/), 2);
    await settle();
    expect(button(/^Wind/)).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: /^Bell/ })).not.toBeInTheDocument();
    expect(held()).toEqual(['+bell']);
    expect(backend.actions).toEqual([]);
    await up(2);
    await up(1);
    expect(held()).toEqual(['+bell', '-bell']);
  });

  it('sends the action of a button once as it goes down', async () => {
    await renderUi(Soundboard);
    await down(button(/^FADE ALL/), 1);
    expect(backend.actions).toEqual([{ action: 'fade_all' }]);
    await up(1);
    expect(backend.actions).toHaveLength(1);
    expect(held()).toEqual([]);
  });

  it('loads a cue of the list at its time, and says when the cue is gone', async () => {
    await renderUi(Soundboard);
    await down(button(/^Load .+ at 1:31/), 1);
    expect(backend.actions).toEqual([{ action: 'load_at', cue: ['listed', 90500] }]);
    await up(1);
    await down(button(/^Start .+ at 5\.0 s/), 1);
    expect(backend.actions.at(-1), 'plays at once').toEqual({ action: 'start_at', cue: ['listed', 5000] });
    await up(1);
    await load(runtime(), []);
    expect(screen.queryByRole('button', { name: /^Load / })).not.toBeInTheDocument();
    const gone = screen.getAllByRole('button', { name: /^Cue deleted/ });
    expect(gone, 'the link, the load and the start').toHaveLength(3);
    await down(gone[1], 2);
    expect(backend.actions.at(-1), 'the program says that it is gone').toEqual({
      action: 'load_at',
      cue: ['listed', 90500],
    });
    await up(2);
    await down(gone[0], 3);
    expect(held(), 'the link too').toEqual(['+listed']);
  });

  it('is held with Enter, and started by a click no pointer made', async () => {
    await renderUi(Soundboard);
    await fireEvent.keyDown(button(/^Bell/), { key: 'Enter' });
    await fireEvent.keyDown(button(/^Bell/), { key: 'Enter', repeat: true });
    await fireEvent.keyUp(button(/^Bell/), { key: 'Enter' });
    expect(held()).toEqual(['+bell', '-bell']);
    await fireEvent.click(button(/^Bell/), { detail: 0 });
    expect(backend.actions).toEqual([{ action: 'start_cue', cue: 'bell' }]);
    await fireEvent.click(button(/^Bell/), { detail: 1 });
    expect(backend.actions).toHaveLength(1);
  });

  it('follows the program’s page until the device turns one', async () => {
    const { user } = await renderUi(Soundboard);
    await backend.state(runtime({ page: 'p2' }));
    expect(button(/^Bell/)).toBeInTheDocument();
    setFollows(true);
    await settle();
    expect(button(/^Wind/)).toBeInTheDocument();
    await user.click(screen.getByRole('radio', { name: 'Act 1' }));
    await backend.state(runtime({ page: 'p2' }));
    expect(button(/^Bell/)).toBeInTheDocument();
  });

  it('fades and stops the board while it sounds', async () => {
    const { user } = await renderUi(Soundboard);
    expect(button(/^FADE BOARD/i)).toBeDisabled();
    await backend.state(runtime({ active: [active('bell')] }));
    await user.click(button(/^FADE BOARD/i));
    await user.click(button(/^STOP BOARD/i));
    expect(backend.actions).toEqual([{ action: 'fade_board' }, { action: 'stop_board' }]);
  });

  it('arranges the buttons without firing them, and resets them', async () => {
    const { user } = await renderUi(Soundboard);
    await user.click(button(/^Arrange/));
    await down(button(/^Bell/), 1);
    await up(1);
    expect(button(/^Bell/)).toHaveAttribute('aria-pressed', 'true');
    await down(button(/^Horn/), 1);
    await up(1);
    const cells = { bell: { column: 1, row: 0 }, horn: { column: 0, row: 0 } };
    expect(backend.invoked('set_own_board')).toEqual([{ show: 's', page: 'p1', cells }]);
    expect(held()).toEqual([]);
    const names = [...document.querySelectorAll('[data-cell] button')].map((each) => each.textContent.trim());
    expect(names[0]).toMatch(/^Horn/);

    // A show sent meanwhile does not break off what was picked.
    await down(button(/^Bell/), 1);
    await up(1);
    await load();
    await settle();
    expect(button(/^Bell/)).toHaveAttribute('aria-pressed', 'true');

    await user.click(button(/^Reset page/));
    expect(backend.invoked('set_own_board').at(-1)).toEqual({ show: 's', page: 'p1', cells: {} });
    await user.click(button(/^Done/));
    await down(button(/^Bell/), 1);
    expect(held()).toEqual(['+bell']);
    await up(1);
  });

  it('puts the buttons back where the program refuses the arrangement', async () => {
    const { user } = await renderUi(Soundboard);
    backend.on('set_own_board', () => Promise.reject({ kind: 'remote_not_allowed' }));
    await user.click(button(/^Arrange/));
    await down(button(/^Bell/), 1);
    await up(1);
    await down(button(/^Horn/), 1);
    await up(1);
    await settle();
    expect(ui.remote!.boards).toEqual([]);
  });

  it('has a view of its own only where the device operates and the show has buttons', async () => {
    remote.phase = 'live';
    const { user } = await renderUi(RemoteApp);
    await user.click(screen.getByRole('radio', { name: 'Soundboard' }));
    expect(button(/^Bell/)).toBeEnabled();
    expect(button(/^GO/)).toBeInTheDocument();
    ui.remote!.role = 'view';
    await settle();
    expect(soundboard()).toBeNull();
    expect(screen.queryByRole('radio', { name: 'Soundboard' })).not.toBeInTheDocument();
    expect(screen.queryByRole('button', { name: /^Bell/ })).not.toBeInTheDocument();
  });
});
