import { describe, expect, it } from 'vitest';

import { control, group, live, scene, sound, timecode, wait } from '../test/fixtures';
import type { Cue, FollowWhen } from './api';
import { effectiveWhen, followBadge } from './follow';
import { i18n } from './i18n/index.svelte';

const at = (cue: Cue, point: FollowWhen): Cue => ({ ...cue, follow: { active: true, when: point } }) as Cue;

describe('effectiveWhen', () => {
  it('keeps start and after as they are', () => {
    expect(effectiveWhen(at(control('x', 'pause'), { at: 'after', secs: 3 }))).toEqual({ at: 'after', secs: 3 });
  });

  it('reads a fade-in point without a fade-in as the start', () => {
    expect(effectiveWhen(at(sound('s', { fade_in: 2 }), { at: 'after_fade_in' }))).toEqual({ at: 'after_fade_in' });
    expect(effectiveWhen(at(sound('s'), { at: 'after_fade_in' }))).toEqual({ at: 'start' });
    expect(effectiveWhen(at(wait('w'), { at: 'after_fade_in' }))).toEqual({ at: 'start' });
  });

  it('reads a loop exit point on other cues as start or end', () => {
    const exit = { at: 'loop_exit', of: null } as const;
    expect(effectiveWhen(at(control('x', 'exit_loop'), exit))).toEqual(exit);
    expect(effectiveWhen(at(control('x', 'pause'), exit))).toEqual({ at: 'start' });
    expect(effectiveWhen(at(sound('s'), exit))).toEqual({ at: 'end' });
  });

  it('reads end points of instant cues as the start', () => {
    expect(effectiveWhen(at(control('x', 'position'), { at: 'end' }))).toEqual({ at: 'start' });
    expect(effectiveWhen(at(scene('s'), { at: 'end' }))).toEqual({ at: 'start' });
  });

  it('knows the end of a timecode cue before only with a duration', () => {
    const before: FollowWhen = { at: 'before_end', secs: 2 };
    expect(
      effectiveWhen({ ...timecode('t', { duration: 9 }), follow: { ...timecode('t').follow, when: before } }),
    ).toEqual(before);
    expect(effectiveWhen({ ...timecode('t'), follow: { ...timecode('t').follow, when: before } })).toEqual({
      at: 'end',
    });
  });

  it('knows the end of a live cue before only with a duration', () => {
    const points = [{ at: 'before_end', secs: 2 }, { at: 'before_fade_out' }] as const;
    for (const point of points) {
      expect(effectiveWhen(at(live('l', { duration: 9, fade_out: 1 }), point))).toEqual(point);
      expect(effectiveWhen(at(live('l'), point))).toEqual({ at: 'end' });
    }
    expect(effectiveWhen(at(live('l', { duration: 9 }), points[1]))).toEqual({ at: 'end' });
    expect(effectiveWhen(at(live('l', { fade_in: 1 }), { at: 'after_fade_in' }))).toEqual({ at: 'after_fade_in' });
  });

  it('needs an end fade for "before fade-out"', () => {
    const fade = sound('s', { end_fade: true, fade_out: 2 });
    expect(effectiveWhen(at(fade, { at: 'before_fade_out' }))).toEqual({ at: 'before_fade_out' });
    expect(effectiveWhen(at(sound('s'), { at: 'before_fade_out' }))).toEqual({ at: 'end' });
  });

  it('reads "before end" as the end where the type has no such point', () => {
    expect(effectiveWhen(at(group('g', []), { at: 'before_end', secs: 2 }))).toEqual({ at: 'end' });
    expect(effectiveWhen(at(wait('w'), { at: 'before_end', secs: 2 }))).toEqual({ at: 'before_end', secs: 2 });
    expect(effectiveWhen(at(group('g', []), { at: 'after_end', secs: 2 }))).toEqual({ at: 'after_end', secs: 2 });
    expect(effectiveWhen(at(control('x', 'position'), { at: 'after_end', secs: 2 }))).toEqual({ at: 'after', secs: 2 });
  });
});

describe('followBadge', () => {
  it('labels each point', () => {
    expect(followBadge({ at: 'start' })).toBe('Start');
    expect(followBadge({ at: 'after', secs: 5.04 })).toBe('+5 s');
    expect(followBadge({ at: 'after_fade_in' })).toBe('Fade-in');
    expect(followBadge({ at: 'end' })).toBe('End');
    expect(followBadge({ at: 'before_fade_out' })).toBe('Fade-out');
    expect(followBadge({ at: 'before_end', secs: 2.5 })).toBe('End −2.5 s');
    expect(followBadge({ at: 'after_end', secs: 2 })).toBe('End +2 s');
    expect(followBadge({ at: 'loop_exit', of: null })).toBe('Vamp');
  });

  it('follows the language', () => {
    i18n.locale = 'de';
    expect(followBadge({ at: 'after', secs: 2.5 })).toBe('+2,5 s');
  });
});
