import { describe, expect, it } from 'vitest';

import { info, sound, wait } from '../test/fixtures';
import { isPlaceholder, loopLabel, passLabel, vampSpans } from './cue';

describe('vampSpans', () => {
  it('places vamps within the played range', () => {
    const cue = sound('s', {
      start: 10,
      end: 30,
      vamps: [
        { start: 15, end: 20 },
        { start: 5, end: 40 },
      ],
    });
    expect(vampSpans(cue, info())).toEqual([
      { left: 0.25, width: 0.25 },
      { left: 0, width: 1 },
    ]);
  });

  it('takes the file length without an end, and gives nothing without a range', () => {
    const cue = sound('s', { vamps: [{ start: 30, end: 45 }] });
    expect(vampSpans(cue, info({ file_duration: 60 }))).toEqual([{ left: 0.5, width: 0.25 }]);
    expect(vampSpans(cue, info({ file_duration: null }))).toEqual([]);
    expect(vampSpans(sound('s', { start: 5, end: 5, vamps: [{ start: 1, end: 2 }] }), info())).toEqual([]);
    expect(vampSpans(sound('s'), info())).toEqual([]);
    expect(vampSpans(wait('w'), info())).toEqual([]);
  });
});

describe('labels', () => {
  it('names passes, loops and vamps', () => {
    expect(passLabel({ pass: 2, count: 3, vamp: null })).toBe('Loop 2/3');
    expect(passLabel({ pass: 4, count: null, vamp: 1 })).toBe('Vamp 1 · 4/∞');
    expect(loopLabel(sound('s', { vamps: [{ start: 1, end: 2 }] }))).toBe('Vamp');
    expect(loopLabel(sound('s'))).toBe('Loop');
    expect(loopLabel(undefined)).toBe('Loop');
  });
});

describe('links', () => {
  it('tells placeholders', () => {
    expect(isPlaceholder(sound('s', { placeholder: true }))).toBe(true);
    expect(isPlaceholder(sound('s'))).toBe(false);
    expect(isPlaceholder(wait('w'))).toBe(false);
  });
});
