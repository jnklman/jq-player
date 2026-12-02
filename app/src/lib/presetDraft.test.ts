import { afterEach, describe, expect, it } from 'vitest';

import { group, sound, wait } from '../test/fixtures';
import type { Cue } from './api';
import { setLanguage } from './i18n/index.svelte';
import { canSaveAsPreset, draftParams, paramId, parseKeywords, presetCandidates } from './presetDraft';

const osc = {
  ...wait('o'),
  type: 'osc',
  device: 'lx',
  messages: [{ address: '/ch/05/mix/on', args: [{ int: 0 }, { float: 0.75 }, { string: 'go' }] }],
} as unknown as Cue;
const midi = {
  ...wait('m'),
  type: 'midi',
  messages: [
    { kind: 'program_change', channel: 2, program: 7 },
    { kind: 'msc', device: 127, command: 'go', cue: '12.5', list: '' },
  ],
} as unknown as Cue;

afterEach(() => setLanguage({ setting: 'en', resolved: 'en' }));

describe('saving a cue as a preset', () => {
  it('offers the parts of OSC addresses and the arguments as parameters', () => {
    const found = presetCandidates(osc);
    expect(found.map((candidate) => [candidate.pointer, candidate.segment, candidate.shown])).toEqual([
      ['/messages/0/address', 1, 'ch'],
      ['/messages/0/address', 2, '05'],
      ['/messages/0/address', 3, 'mix'],
      ['/messages/0/address', 4, 'on'],
      ['/messages/0/args/0/int', null, '0'],
      ['/messages/0/args/1/float', null, '0.75'],
      ['/messages/0/args/2/string', null, 'go'],
    ]);
    // "05" after "ch": a channel from 0 to 99, named after the part before it.
    expect(found[1].param).toMatchObject({ type: 'int', min: 0, max: 99, default: 5, label: { en: 'ch' } });
    expect(found[0].param).toMatchObject({ type: 'text', default: 'ch' });
    expect(found[5].param).toMatchObject({ type: 'float', default: 0.75 });
  });

  it('offers MIDI values, channels as shown (1–16), and the values of a group’s cues', () => {
    const found = presetCandidates(midi);
    const channel = found.find((candidate) => candidate.pointer === '/messages/0/channel')!;
    expect(channel.shown).toBe('3');
    expect(channel.param).toMatchObject({
      type: 'int',
      min: 1,
      max: 16,
      default: 3,
      map: [
        [1, 0],
        [16, 15],
      ],
    });
    expect(found.map((candidate) => candidate.pointer)).toContain('/messages/1/cue');
    expect(found.some((candidate) => candidate.pointer.endsWith('/command'))).toBe(false);
    const inner = presetCandidates(group('g', [osc, wait('w', { duration: 2 })] as Cue[]));
    expect(inner.map((candidate) => candidate.pointer)).toContain('/cues/0/messages/0/args/0/int');
    expect(inner.at(-1)!.place).toMatch(/^Cue 2: Duration/);
  });

  it('takes no cue that needs media files', () => {
    expect(canSaveAsPreset(osc)).toBe(true);
    expect(canSaveAsPreset(sound('s'))).toBe(false);
    expect(canSaveAsPreset(sound('p', { file: '' }))).toBe(true);
    expect(canSaveAsPreset(group('g', [osc, sound('s')]))).toBe(false);
  });

  it('makes ids, keywords and the draft’s parameters', () => {
    expect(paramId('Kanal Nr.', [])).toBe('kanal_nr');
    expect(paramId('ch', ['ch', 'ch2'])).toBe('ch3');
    expect(paramId('ÄÖ', [])).toBe('ao');
    expect(paramId('—', [])).toBe('value');
    expect(parseKeywords({ en: 'mute, off ,', de: ' ' })).toEqual({ en: ['mute', 'off'] });
    const [candidate] = presetCandidates(osc).slice(1);
    expect(draftParams([{ candidate, param: { ...candidate.param, id: 'ch' } }])).toEqual([
      expect.objectContaining({ id: 'ch', targets: [{ pointer: '/messages/0/address', segment: 2 }] }),
    ]);
  });
});
