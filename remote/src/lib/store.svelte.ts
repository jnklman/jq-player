// The page's state. Show data comes only from the backend (`show`/`state` events); what lives here is view state:
// notices and what the host lets this device do.

import {
  type ActiveState,
  api,
  type CommandError,
  type Cue,
  type CueId,
  events,
  type FadingState,
  type FollowState,
  type GapState,
  type KeyBinding,
  type OwnBoard,
  type RuntimeState,
  type ShowEvent,
  type ShowView,
} from './api';
import { errorText, isCommandError } from './errors';
import { setLanguage, t } from './i18n/index.svelte';

/** A failure shown to the operator: a command's error, worded when shown (so it follows the language), or the text of
 * another failure. */
export interface ShownNotice {
  id: number;
  /** A newer notice with the same key takes its place. */
  key: string;
  error?: CommandError;
  message?: string;
}

/** What the host lets this device do and whether it is connected; null until the device has joined. */
export interface RemoteState {
  role: 'pending' | 'view' | 'control';
  connected: boolean;
  /** The operator locked the controls on this device (against a GO from a pocket). */
  locked: boolean;
  /** The device's own keys for the show's global actions, in place of the host's; null = the host's. */
  keys: KeyBinding[] | null;
  /** The host lets the device preview cues on itself (`api.localPreview`). */
  preview: boolean;
  /** How the device has arranged the soundboard, per show. */
  boards: OwnBoard[];
}

// The backend replaces these whole (a large show's view is several hundred
// kB, the runtime state comes ~30×/s), so they are not made deeply reactive:
// wrapping every cue in a proxy made each update, and rendering the cue list,
// several times slower. Never change them in place, only assign new ones.
let view = $state.raw<ShowView | null>(null);
let runtime = $state.raw<RuntimeState | null>(null);

export const ui = $state({
  get view() {
    return view;
  },
  set view(next: ShowView | null) {
    view = next;
  },
  get runtime() {
    return runtime;
  },
  set runtime(next: RuntimeState | null) {
    runtime = next;
  },
  /** The first `getShow` has answered. Before, `view` is null also when a show is still being opened. */
  started: false,
  notices: [] as ShownNotice[],
  remote: null as RemoteState | null,
});

/** Whether the controls operate the show: only with the role "control", while connected, not locked on the
 * device, and on the computer that is operated. */
export function canControl(): boolean {
  const remote = ui.remote;
  return !!remote && remote.role === 'control' && remote.connected && !remote.locked && !ui.runtime?.standby;
}

/** Whether PAUSE ALL resumes, as the backend's toggle: nothing plays and something is paused. */
export function pauseResumes(): boolean {
  const { runtime } = ui;
  if (!runtime?.any_paused) return false;
  return ![...runtime.active, ...runtime.waiting, ...runtime.fading, ...runtime.gaps].some((each) => !each.paused);
}

/** The keys of the global actions here: the device's own if it has them, else the show's (`settings.keys`). */
export function globalKeys(): KeyBinding[] {
  return ui.remote?.keys ?? ui.view?.settings.keys ?? [];
}

/** The revision of `ui.view` (see `Revision`); 0 before the first. */
let shownRevision = 0;

/** Forgets the revision shown, for a backend that counts from the start again (the remote page's host restarted):
 * its views would all look older. */
export function resetRevision() {
  shownRevision = 0;
}

/** Asks for the current view (and state) again, e.g. after a connection was lost. */
export async function reloadShow() {
  const shown = await attempt(api.getShow());
  if (shown) showView(shown);
}

/** Shows a view from the backend unless a newer one is shown already (a late `getShow` answer); the same revision again,
 * as `getShow` reports it, is taken. */
function showView({ revision, view: next }: ShowEvent) {
  if (revision < shownRevision) return;
  shownRevision = revision;
  ui.view = next;
}

let noticeId = 0;

/** Shows why something failed, in place of a shown notice of the same failure: a repeated one does not pile up. */
export function notifyError(error: unknown) {
  const shown: ShownNotice = isCommandError(error)
    ? { id: ++noticeId, key: `error:${JSON.stringify(error)}`, error }
    : { id: ++noticeId, key: `text:${String(error)}`, message: String(error) };
  ui.notices = [...ui.notices.filter((other) => other.key !== shown.key).slice(-4), shown];
}

/** The text of a shown notice, in the current language. */
export function noticeMessage(notice: ShownNotice): string {
  return notice.error ? errorText(notice.error) : (notice.message ?? '');
}

export function dismiss(id: number) {
  ui.notices = ui.notices.filter((notice) => notice.id !== id);
}

/** Runs a backend call and shows a failure as an error notice. */
export async function attempt<T>(promise: Promise<T>): Promise<T | undefined> {
  try {
    return await promise;
  } catch (error) {
    notifyError(error);
    return undefined;
  }
}

/**
 * How dialogs, menus, lists and popovers take Esc: with `settings.escape = "close_first"` they close, else they
 * ignore it and Esc stays a panic. The ui components (`dialog-content`, `*-menu-content`, `popover-content`,
 * `select-content`) set it by default; questions (`alert-dialog-content`) ignore it: they need an answer, unless they name one
 * for Esc (`Question.escape`).
 */
export function dialogEscape(): 'close' | 'ignore' {
  return escapeCloses() ? 'close' : 'ignore';
}

/**
 * `onInteractOutside` for dialog and popover contents: a click into the notices (`data-notices`, above dialogs) leaves
 * them open; any other calls the content's own `handler`.
 */
export function besideNotices(handler?: (event: PointerEvent) => void) {
  return (event: PointerEvent) => {
    const target = event.target;
    if (target instanceof Element && target.closest('[data-notices]')) event.preventDefault();
    else handler?.(event);
  };
}

/** Esc closes the open dialog or menu (instead of panicking): only with "close_first". */
export function escapeCloses(): boolean {
  return ui.view?.settings.escape === 'close_first';
}

/** Takes the language from the backend's settings (the config file) and follows its changes; awaited before the UI is mounted. */
export async function initLanguage() {
  await events.onLanguageChanged((info) => {
    // Texts of failures are in the old language; command errors are worded when shown.
    ui.notices = ui.notices.filter((notice) => notice.error);
    setLanguage(info);
  });
  const language = await attempt(api.getLanguage());
  if (language) setLanguage(language);
}

/** Follows the backend's events. */
export async function init() {
  await events.onShow(showView);
  // Replaced whole: `runtime` is raw state, a change inside it would go unnoticed.
  await events.onState((state) => {
    ui.runtime = state;
  });
  // Answers after a show the backend opens at start (same queue).
  const shown = await attempt(api.getShow());
  if (shown) showView(shown);
  ui.started = true;
}

export function cues(): Cue[] {
  return ui.view?.show.cues ?? [];
}

/** Every cue (groups' cues and those of soundboard buttons included) and a lookup by id, rebuilt only when the show changes. */
const index = $derived.by(() => {
  const all: Cue[] = [];
  const walk = (list: Cue[]) =>
    list.forEach((cue) => {
      all.push(cue);
      if (cue.type === 'group') walk(cue.cues);
    });
  walk(cues());
  const pages = (ui.view?.show.board ?? []).flatMap((page) => {
    const before = all.length;
    walk(page.cues);
    return all.slice(before).map((cue) => [cue.id, page.name] as const);
  });
  const triggers = (ui.view?.show.triggered ?? []).flatMap(({ of, cue }) => {
    const before = all.length;
    walk([cue]);
    return all.slice(before).map((own) => [own.id, of] as const);
  });
  const byId = new Map(all.map((cue) => [cue.id, cue]));
  return { all, byId, pages: new Map(pages), triggers: new Map(triggers) };
});

/** Every cue, groups' cues included. */
export function allCues(): Cue[] {
  return index.all;
}

/** Also finds cues inside groups. */
export function cueById(id: CueId | null | undefined): Cue | undefined {
  return id ? index.byId.get(id) : undefined;
}

/** The soundboard page with the button whose own cue this is (or is in); undefined for a cue of the list. */
export function boardPageOf(id: CueId): string | undefined {
  return index.pages.get(id);
}

/** The cue whose trigger has this one of its own (or in its group); undefined for any other. */
export function triggerOf(id: CueId): Cue | undefined {
  return cueById(index.triggers.get(id));
}

/** How texts name the cue, as the program does (`cue_label` in jq-app): its number, without one its title in quotes. */
export function cueLabel(cue: Cue): string {
  return cue.number || t('cue.quoted', { title: cue.title || t('cue.untitled') });
}

/** The list holding cue `id`: the main list or a group's; empty if there is no such cue. */
export function siblingsOf(id: CueId): Cue[] {
  function find(list: Cue[]): Cue[] | undefined {
    if (list.some((cue) => cue.id === id)) return list;
    for (const cue of list) {
      if (cue.type === 'group') {
        const found = find(cue.cues);
        if (found) return found;
      }
    }
    return undefined;
  }

  return find(cues()) ?? [];
}

function acceptsControlChanges(cue: Cue): boolean {
  switch (cue.type) {
    case 'sound':
    case 'live':
    case 'playlist':
      return true;
    case 'group':
      return cue.cues.some(acceptsControlChanges);
    default:
      return false;
  }
}

/** The nearest previous sibling that can receive control-cue changes. */
export function previousOf(id: CueId): Cue | undefined {
  const siblings = siblingsOf(id);
  const index = siblings.findIndex((cue) => cue.id === id);
  return index < 1 ? undefined : siblings.slice(0, index).reverse().find(acceptsControlChanges);
}

/** The cue that a control cue acts on without naming it: the triggering one or the previous one. */
export function impliedTarget(cue: Cue): Cue | undefined {
  return 'targets' in cue && cue.targets === 'trigger' ? triggerOf(cue.id) : previousOf(cue.id);
}

/** True if the cue (or, for a group, anything in it) plays, fades or waits. A group runs as well while a chain in it
 * waits to go on. */
export function isRunning(cue: Cue): boolean {
  const runs = (id: CueId) => !!(activeFor(id) || fadingFor(id) || gapFor(id) || waitingFor(id) != null);
  return runs(cue.id) || (cue.type === 'group' && cue.cues.some((inner) => isRunning(inner) || !!followFor(inner.id)));
}

/** The cues the runtime state says anything of, as a text: the state comes ~30×/s, but this stays the same until a cue
 * starts or ends. */
const busyIds = $derived.by(() => {
  const { runtime } = ui;
  if (!runtime) return '';
  const { active, fading, gaps, waiting, following, imports } = runtime;
  return [active, fading, gaps, waiting, following, imports].flatMap((list) => list.map(({ cue }) => cue)).join(' ');
});
const busy = $derived(new Set(busyIds.split(' ')));

/** What `list` picks of the runtime state says of the cue. Only what asks for a cue that is in there follows each new
 * state: in a long show every row of the cue list would otherwise be worked out anew ~30×/s, which a tablet cannot
 * keep up with. */
function stateOf<T extends { cue: CueId }>(id: CueId, list: (runtime: RuntimeState) => T[]): T | undefined {
  if (!busy.has(id) || !ui.runtime) return undefined;
  return list(ui.runtime).find(({ cue }) => cue === id);
}

export function activeFor(id: CueId): ActiveState | undefined {
  return stateOf(id, (runtime) => runtime.active);
}

export function fadingFor(id: CueId): FadingState | undefined {
  return stateOf(id, (runtime) => runtime.fading);
}

export function gapFor(id: CueId): GapState | undefined {
  return stateOf(id, (runtime) => runtime.gaps);
}

/** The chain a cue waits for to be started by. */
export function followFor(id: CueId): FollowState | undefined {
  return stateOf(id, (runtime) => runtime.following);
}

/** How far a sound cue's file is copied into the media folder (0…1), while it is. */
export function importFor(id: CueId): number | undefined {
  return stateOf(id, (runtime) => runtime.imports)?.progress;
}

export function waitingFor(id: CueId): number | undefined {
  return stateOf(id, (runtime) => runtime.waiting)?.remaining;
}
