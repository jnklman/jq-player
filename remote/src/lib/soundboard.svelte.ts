// The soundboard on this device: which page it shows (its own, or the program's while it follows that), its own
// arrangement of the buttons, and what a button does and shows.

import {
  api,
  type BoardAction,
  type BoardCell,
  type ButtonId,
  type ButtonPage,
  type Cue,
  type CueId,
  type OwnBoard,
  type PageId,
  type Soundboard,
  type SoundboardButton,
} from './api';
import { type Cells, moved } from './board';
import { typeTitles } from './control';
import { type CueStatus, cueStatus, isOpenEnded } from './cueStatus';
import { fmtRunning, fmtTime } from './format';
import { t, type TextKey } from './i18n/index.svelte';
import { activeFor, attempt, cueById, cueLabel, cues, isRunning, pauseResumes, ui, waitingFor } from './store.svelte';

/** Where following the program's page is remembered on this device; a convenience, so it may be lost. */
const FOLLOW_KEY = 'jq-remote-board-follow';

function storedFollow(): boolean {
  try {
    return localStorage.getItem(FOLLOW_KEY) === '1';
  } catch {
    return false;
  }
}

const own = $state({ page: null as PageId | null, follows: storedFollow() });

/** The soundboard to operate: only where the device may, and once the show has a button. */
export function soundboard(): Soundboard | null {
  return ui.remote?.role === 'control' ? (ui.view?.show.soundboard ?? null) : null;
}

/** Whether the device shows the page open in the program. */
export function followsProgram(): boolean {
  return own.follows;
}

/** Shows the page open in the program from now on, or stays on the one it shows. */
export function setFollows(follows: boolean) {
  if (!follows) own.page = openPage()?.id ?? null;
  own.follows = follows;
  try {
    localStorage.setItem(FOLLOW_KEY, follows ? '1' : '0');
  } catch {
    // Not remembered; it still applies until the page is reloaded.
  }
}

/** The page this device shows. */
export function openPage(): ButtonPage | undefined {
  const pages = soundboard()?.pages ?? [];
  const id = own.follows ? ui.runtime?.page : own.page;
  return pages.find((page) => page.id === id) ?? pages[0];
}

/** Turns to a page on this device; that ends following the program. */
export function turnTo(id: PageId) {
  if (own.follows) setFollows(false);
  own.page = id;
}

function step(by: 1 | -1) {
  const pages = soundboard()?.pages ?? [];
  const open = openPage()?.id;
  const next = pages[pages.findIndex((page) => page.id === open) + by];
  if (next) turnTo(next.id);
}

/** The cue of the list a button loads at a time; none once it is deleted or no longer in the list. */
function loadable(cue: CueId): Cue | undefined {
  return cues().find((listed) => listed.id === cue && listed.type !== 'scene');
}

/** Does what a button without a cue is for. A device turns its own page, not the program's. */
export function act(action: BoardAction) {
  if (typeof action === 'object') {
    if ('load_at' in action) {
      const { cue, secs, start } = action.load_at;
      const ms = Math.round(Math.max(0, secs) * 1000);
      void api.action({ action: start ? 'start_at' : 'load_at', cue: [cue, ms] }).catch(() => {});
    } else if (soundboard()?.pages.some((page) => page.id === action.open_page)) turnTo(action.open_page);
    // Deleted: the program says so.
    else void api.action({ action: 'open_page', cue: action.open_page }).catch(() => {});
  } else if (action === 'page_next') step(1);
  else if (action === 'page_prev') step(-1);
  else void api.action({ action }).catch(() => {});
}

// --- The device's own arrangement ---

/** The buttons the device moved on `page`. */
export function ownCells(page: PageId): Cells | undefined {
  const show = soundboard()?.show;
  return ui.remote?.boards.find((board) => board.show === show)?.pages[page];
}

/** Whether the device has arranged any page of the show. */
export function arrangedAny(): boolean {
  const show = soundboard()?.show;
  return !!ui.remote?.boards.some((board) => board.show === show && Object.keys(board.pages).length > 0);
}

/** Keeps `cells` for `page` (none: as in the show), or without a page resets all: at once here, and with the program. */
function keep(page: PageId | null, cells: Cells) {
  const show = soundboard()?.show;
  if (!show || !ui.remote) return;
  const before = ui.remote.boards;
  const pages = { ...before.find((board) => board.show === show)?.pages };
  if (page && Object.keys(cells).length) pages[page] = cells;
  else if (page) delete pages[page];
  const now: OwnBoard = { show, pages: page ? pages : {} };
  ui.remote = { ...ui.remote, boards: [...before.filter((board) => board.show !== show), now] };
  void attempt(api.setOwnBoard(show, page, cells).then(() => true)).then((kept) => {
    if (!kept && ui.remote) ui.remote = { ...ui.remote, boards: before };
  });
}

/** Moves a button on this device; what is in the cell goes where it came from. */
export function moveButton(page: ButtonPage, button: ButtonId, to: BoardCell) {
  keep(page.id, moved(page, ownCells(page.id), button, to));
}

/** Brings back the show's arrangement, of one page or of all. */
export function resetBoard(page: PageId | null) {
  keep(page, {});
}

// --- What a button shows ---

const ACTION_LABELS = {
  go: 'action.go',
  oops: 'action.oops',
  fade_all: 'action.fade_all',
  toggle_pause_all: 'action.pause_all',
  stop_all: 'action.stop_all',
  panic: 'action.panic',
  reset_show: 'action.reset_show',
  playhead_next: 'action.playhead_next',
  playhead_prev: 'action.playhead_prev',
  scene_next: 'action.scene_next',
  scene_prev: 'action.scene_prev',
  playhead_to_running: 'action.playhead_to_running',
  fade_board: 'board.fade',
  stop_board: 'board.stop',
  page_next: 'action.page_next',
  page_prev: 'action.page_prev',
} as const satisfies Record<Exclude<BoardAction, object>, TextKey>;

export function pageName(page: ButtonPage, index: number): string {
  return page.name.trim() || t('board.page_number', { number: index + 1 });
}

/** What a button shows and what pressing it does. */
export interface ButtonLook {
  /** The cue it starts. */
  cue: CueId | null;
  /** Else what it does; null: the cue or page it was for was deleted. */
  action: BoardAction | null;
  title: string;
  /** The line under the title: the time left while it plays, else what it is set to. */
  status: string;
  /** What else there is to say of a running cue, for screen readers. */
  info?: string;
  color: string | null;
  mark: 'link' | 'action' | null;
  /** It sounds: its face is lit. */
  lit: boolean;
  /** 0…1. */
  progress: number | null;
  /** Cannot play as set, or runs without being heard (no signal). */
  bad: boolean;
  warning: boolean;
  /** Its cue is disarmed: a press does nothing. */
  disarmed: boolean;
}

function actionLook(button: SoundboardButton, action: BoardAction): ButtonLook {
  const pages = soundboard()?.pages ?? [];
  let name: string;
  let color = button.color;
  let bad = false;
  if (typeof action === 'object' && 'load_at' in action) {
    const cue = loadable(action.load_at.cue);
    bad = !cue;
    const point = cue && { cue: cueLabel(cue), time: fmtTime(action.load_at.secs) };
    name = point ? t(action.load_at.start ? 'board.start_at' : 'board.load_at', point) : t('board.cue_deleted');
    color ??= cue?.color ?? null;
  } else if (typeof action === 'object') {
    const index = pages.findIndex((page) => page.id === action.open_page);
    bad = index < 0;
    name = bad ? t('board.page_deleted') : t('board.open_named', { page: pageName(pages[index], index) });
    color ??= pages[index]?.color ?? null;
  } else {
    // What the press would do now.
    name = t(action === 'toggle_pause_all' && pauseResumes() ? 'action.resume_all' : ACTION_LABELS[action]);
  }
  const base = {
    cue: null,
    action,
    mark: 'action',
    lit: false,
    progress: null,
    warning: false,
    disarmed: false,
  } as const;
  return { ...base, title: button.label || name, status: button.label ? name : '', color, bad };
}

function runningText(cue: Cue, status: CueStatus): string {
  // That comes first: a button has room for one thing.
  if (status.dry) return t('status.no_signal');
  const active = activeFor(cue.id);
  return active && !isOpenEnded(cue, active) ? `−${fmtRunning(active.elapsed, active.remaining)[1]}` : status.text;
}

export function lookOf(button: SoundboardButton): ButtonLook {
  if ('action' in button) return actionLook(button, button.action);
  const mark = 'link' in button ? 'link' : null;
  const cue = cueById('link' in button ? button.link : button.cue);
  if (!cue) {
    // A press still goes to the program, which says that the cue is gone.
    const id = 'link' in button ? button.link : button.cue;
    const gone = { cue: id, action: null, color: null, lit: false, progress: null, bad: true } as const;
    return {
      ...gone,
      warning: false,
      disarmed: false,
      title: button.label ?? '',
      status: t('board.cue_deleted'),
      mark,
    };
  }
  const live = isRunning(cue);
  const status = cueStatus(cue, live);
  // In its pre-wait it has not begun; a playlist in the gap between two items has.
  const queued = !activeFor(cue.id) && waitingFor(cue.id) != null;
  const disarmed = cue.disarmed && !live;
  return {
    cue: cue.id,
    action: null,
    title: button.label || cue.title || typeTitles[cue.type],
    status: disarmed ? t('cuerow.disarmed') : live ? runningText(cue, status) : status.text,
    info: live ? status.info : undefined,
    color: button.color ?? cue.color,
    mark,
    lit: live && !status.paused && !queued,
    progress: live || status.copying ? (status.progress ?? null) : null,
    bad: !!(status.bad || status.dry),
    warning: ui.view?.cue_info[cue.id]?.warning ?? false,
    disarmed,
  };
}

/** The accessible name: title, status and what else there is to say. */
export function lookLabel({ title, status, info }: ButtonLook): string {
  // Without a signal both say so.
  return [title, status, info === status ? '' : info].filter(Boolean).join(', ');
}

/** A button's colours as CSS variables: in the hue of its cue, dark enough for white text, or neutral; lighter while it
 * sounds (as `Face` in `crates/jq-app/src/panels/board/look.rs`). */
export function faceStyle({ color, lit, bad }: Pick<ButtonLook, 'color' | 'lit' | 'bad'>): string {
  const style = (fill: string, played: string, ledge: string) => `--fill:${fill};--played:${played};--ledge:${ledge}`;
  if (bad) return style('#2a1416', 'var(--color-stop-line)', '#1a0c0d');
  const tint = hueOf(color);
  if (!tint) {
    return lit
      ? style('var(--color-line-strong)', '#4b5768', '#0a0c0e')
      : style('var(--color-hover)', '#394250', '#0a0c0e');
  }
  const shade = (lightness: number) => `hsl(${tint.hue} ${tint.saturation}% ${lightness}%)`;
  return lit ? style(shade(29), shade(42), shade(13)) : style(shade(24), shade(37), shade(13));
}

/** Hue (degrees) and saturation (percent, at most half) of `#rrggbb`; a grey stays one. */
function hueOf(color: string | null): { hue: number; saturation: number } | null {
  const hex = /^#([0-9a-f]{2})([0-9a-f]{2})([0-9a-f]{2})$/i.exec(color ?? '');
  if (!hex) return null;
  const [r, g, b] = hex.slice(1).map((part) => parseInt(part, 16) / 255);
  const [max, min] = [Math.max(r, g, b), Math.min(r, g, b)];
  const spread = max - min;
  if (spread === 0) return { hue: 0, saturation: 0 };
  const sector = max === r ? ((g - b) / spread + 6) % 6 : max === g ? (b - r) / spread + 2 : (r - g) / spread + 4;
  const saturation = spread / (1 - Math.abs(max + min - 1));
  return { hue: Math.round(sector * 60), saturation: Math.round(Math.min(saturation, 0.5) * 100) };
}
