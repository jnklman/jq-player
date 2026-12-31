import { flushSync } from 'svelte';
import { toStore } from 'svelte/store';
import { describe, expect, it, vi } from 'vitest';

import { backend } from '../test/backend';
import { active, control, group, playlist, runtime, sound, view, wait } from '../test/fixtures';
import { loadShow } from '../test/store';
import { i18n } from './i18n/index.svelte';
import {
  activeFor,
  attempt,
  besideNotices,
  cueById,
  cueLabel,
  dismiss,
  fadingFor,
  gapFor,
  impliedTarget,
  importFor,
  initLanguage,
  isRunning,
  noticeMessage,
  notifyError,
  previousOf,
  ui,
  waitingFor,
} from './store.svelte';

describe('cueLabel', () => {
  it('is the number, without one the title in quotes', () => {
    expect(cueLabel(sound('a', { number: '4', title: 'Rain' }))).toBe('4');
    expect(cueLabel(sound('a', { number: '', title: 'Rain' }))).toBe('“Rain”');
    expect(cueLabel(sound('a', { number: '', title: '' }))).toBe('“untitled”');
  });
});

describe('show events', () => {
  it('takes the view of a show event and the runtime state', async () => {
    await loadShow(view([sound('a')]), runtime({ playhead: 'a' }));
    expect(ui.view?.show.cues.map((cue) => cue.id)).toEqual(['a']);
    expect(ui.runtime?.playhead).toBe('a');
    expect(ui.started).toBe(true);
  });

  it('ignores a view older than the one shown', async () => {
    await loadShow(view([sound('new')]));
    const stale = backend.revision - 1;
    await backend.emit('show', { revision: stale, view: view([sound('old')]) });
    expect(ui.view?.show.cues[0].id).toBe('new');
  });

  it('takes the same revision again, as `getShow` reports it', async () => {
    await loadShow(view([sound('a')]));
    await backend.emit('show', { revision: backend.revision, view: view([sound('b')]) });
    expect(ui.view?.show.cues.map((cue) => cue.id)).toEqual(['b']);
  });
});

describe('notices', () => {
  it('keeps the latest five, a repeated failure once', () => {
    for (let i = 0; i < 7; i++) notifyError(`e${i}`);
    expect(ui.notices.map((n) => n.message)).toEqual(['e2', 'e3', 'e4', 'e5', 'e6']);
    notifyError('e4');
    expect(ui.notices.map((n) => n.message)).toEqual(['e2', 'e3', 'e5', 'e6', 'e4']);
    dismiss(ui.notices[0].id);
    expect(ui.notices).toHaveLength(4);
  });

  it('words a command error when shown', () => {
    notifyError({ kind: 'no_show' });
    expect(ui.notices.map(noticeMessage)).toEqual(['no show open']);
  });

  it('`attempt` turns a failure into an error notice', async () => {
    expect(await attempt(Promise.resolve(3))).toBe(3);
    expect(await attempt(Promise.reject('nope'))).toBeUndefined();
    expect(ui.notices.at(-1)).toMatchObject({ message: 'nope' });
  });
});

describe('language', () => {
  it('takes the backend language and follows its changes, rewording command errors', async () => {
    backend.on('get_language', () => ({ setting: 'de', resolved: 'de' }));
    await initLanguage();
    expect(i18n.locale).toBe('de');
    expect(i18n.setting).toBe('de');
    notifyError('old');
    notifyError({ kind: 'no_show' });
    expect(ui.notices.map(noticeMessage)).toEqual(['old', 'keine Show geöffnet']);
    await backend.emit('language_changed', { setting: 'auto', resolved: 'en' });
    expect(i18n.locale).toBe('en');
    expect(ui.notices.map(noticeMessage)).toEqual(['no show open']);
  });
});

describe('cue lookup', () => {
  const show = () => [sound('a'), group('g', [wait('g1'), sound('g2'), wait('g3')]), wait('w'), playlist('p', 1)];

  it('finds the previous cue that control cues can act on', async () => {
    await loadShow(view(show()));
    expect(previousOf('w')?.id).toBe('g');
    expect(previousOf('g3')?.id).toBe('g2');
    expect(previousOf('g1')).toBeUndefined();
    expect(previousOf('a')).toBeUndefined();
  });

  it('finds the cue that a control cue does not name', async () => {
    const music = sound('music');
    const own = group('own', [control('inside', 'pause', { targets: 'trigger' })]);
    const next = control('next', 'pause');
    await loadShow(view([music, next], { show: { triggered: [{ of: 'music', cue: own }] } }));
    expect(impliedTarget(cueById('inside')!)?.id).toBe('music');
    expect(impliedTarget(next)?.id).toBe('music');
    expect(impliedTarget(music)).toBeUndefined();
  });

  it('reads the runtime state per cue', async () => {
    const state = runtime({
      active: [active('a')],
      fading: [{ cue: 'w', elapsed: 1, remaining: 1, progress: 0.5, paused: false }],
      gaps: [{ cue: 'p', remaining: 2, next: { index: 1, count: 2 }, paused: false }],
      waiting: [{ cue: 'g1', remaining: 3, paused: false, root: 'g1' }],
      imports: [{ cue: 'g2', progress: 0.4 }],
    });
    await loadShow(view(show()), state);
    expect(activeFor('a')?.elapsed).toBe(10);
    expect(fadingFor('w')?.progress).toBe(0.5);
    expect(gapFor('p')?.remaining).toBe(2);
    expect(waitingFor('g1')).toBe(3);
    expect(importFor('g2')).toBe(0.4);
    expect(isRunning(cueById('g')!)).toBe(true);
    expect(isRunning(cueById('g2')!)).toBe(false);
  });
});

describe('besideNotices', () => {
  it('keeps a dialog open for clicks into the notices only', () => {
    document.body.innerHTML = '<div data-notices><button>x</button></div><p>outside</p>';
    const own = vi.fn();
    const outside = besideNotices(own);
    const click = (target: Element) => {
      const event = new Event('pointerup', { cancelable: true }) as PointerEvent;
      Object.defineProperty(event, 'target', { value: target });
      outside(event);
      return event;
    };
    expect(click(document.querySelector('button')!).defaultPrevented).toBe(true);
    expect(own).not.toHaveBeenCalled();
    expect(click(document.querySelector('p')!).defaultPrevented).toBe(false);
    expect(own).toHaveBeenCalledOnce();
    document.body.innerHTML = '';
  });
});

describe('the runtime state', () => {
  it('is only followed by those that ask for a cue in it, or every row of a long list were worked out anew each time', () => {
    ui.runtime = runtime({ active: [active('a')] });
    const asked = { a: 0, b: 0 };
    const watch = (id: 'a' | 'b') =>
      toStore(() => {
        asked[id]++;
        return activeFor(id)?.elapsed ?? null;
      });
    const seen: Record<string, number | null> = {};
    const ends = (['a', 'b'] as const).map((id) => watch(id).subscribe((elapsed) => (seen[id] = elapsed)));
    flushSync();
    asked.b = 0;
    for (const elapsed of [1, 2, 3]) {
      ui.runtime = runtime({ active: [active('a', { elapsed })] });
      flushSync();
    }
    expect(seen).toEqual({ a: 3, b: null });
    expect(asked.b).toBe(0);
    ui.runtime = runtime({ active: [active('b', { elapsed: 4 })] });
    flushSync();
    expect(seen, 'one ended, the other began').toEqual({ a: null, b: 4 });
    ends.forEach((end) => end());
  });
});
