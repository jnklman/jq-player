import { describe, expect, it } from 'vitest';

import { chord } from '../test/fixtures';
import { i18n } from './i18n/index.svelte';
import { boundKeys, chordOf, isPanicKey, keyName, keyParts, keyText, sameChord } from './keys.svelte';

const press = (init: KeyboardEventInit) => new KeyboardEvent('keydown', init);

describe('chords', () => {
  it('takes the physical key and the modifiers, Cmd as Ctrl', () => {
    expect(chordOf(press({ code: 'KeyA', key: 'a', metaKey: true, shiftKey: true }))).toEqual({
      code: 'KeyA',
      ctrl: true,
      shift: true,
      alt: false,
      label: 'a',
    });
    expect(chordOf(press({ code: 'ShiftLeft', key: 'Shift' }))).toBeNull();
    expect(chordOf(press({ code: 'Unidentified', key: 'x' }))).toBeNull();
    expect(chordOf(press({ code: '', key: 'x' }))).toBeNull();
  });

  it('compares without the label', () => {
    expect(sameChord(chord('KeyA', { label: 'a' }), chord('KeyA', { label: 'q' }))).toBe(true);
    expect(sameChord(chord('KeyA'), chord('KeyA', { alt: true }))).toBe(false);
  });

  it('treats Esc with or without Shift as panic', () => {
    expect(isPanicKey(chord('Escape'))).toBe(true);
    expect(isPanicKey(chord('Escape', { shift: true }))).toBe(true);
    expect(isPanicKey(chord('Escape', { ctrl: true }))).toBe(false);
  });
});

describe('key names', () => {
  it('names special keys, function keys and the number pad', () => {
    expect(keyName(chord('Space'))).toBe('Space');
    expect(keyName(chord('F5'))).toBe('F5');
    expect(keyName(chord('Numpad3'))).toBe('Num 3');
    expect(keyName(chord('ArrowUp'))).toBe('↑');
  });

  it('joins the modifiers in a fixed order, in the language shown', () => {
    const ctrlShift = chord('F5', { ctrl: true, shift: true, alt: true });
    expect(keyParts(ctrlShift)).toEqual(['Ctrl', 'Alt', 'Shift', 'F5']);
    expect(keyText(ctrlShift)).toBe('Ctrl + Alt + Shift + F5');
    i18n.locale = 'de';
    expect(keyText(chord('Space', { ctrl: true }))).toBe('Strg + Leertaste');
  });
});

describe('boundKeys', () => {
  it('lists the keys of the first action that has any; panic always has Esc', () => {
    const keys = [
      { chord: chord('Space'), action: 'go' as const },
      { chord: chord('F1'), action: 'go' as const },
      { chord: chord('F12'), action: 'panic' as const },
    ];
    expect(boundKeys(keys, 'go')).toBe('Space / F1');
    expect(boundKeys(keys, 'stop_all', 'go')).toBe('Space / F1');
    expect(boundKeys(keys, 'panic')).toBe('Esc / F12');
    expect(boundKeys([], 'stop_all')).toBe('');
  });
});
