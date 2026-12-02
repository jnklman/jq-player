// Saving a cue as a library preset: which of its values can become parameters (OSC address parts and arguments,
// MIDI numbers, durations and levels), with a parameter suggested for each, and the draft sent with `save_preset`.

import type { Cue, LibraryParam, LocalizedText, MidiMessage, ParamDraft, PresetDraft } from './api';
import { i18n, t, type TextKey } from './i18n/index.svelte';

/** A value of the cue that can become a parameter. */
export interface PresetCandidate {
  /** Unique within the cue: the pointer, with the address part. */
  key: string;
  pointer: string;
  segment: number | null;
  /** Where the value is, in words ("Message 1, address part 2"). */
  place: string;
  /** The value as the cue has it (a MIDI channel as shown, 1–16). */
  shown: string;
  /** The parameter suggested for it; its default is the cue's value. */
  param: LibraryParam;
}

/** Cue types a preset can be made of: none that needs media files or the show's stopwatches. */
export function canSaveAsPreset(cue: Cue | undefined): boolean {
  if (!cue) return false;
  switch (cue.type) {
    case 'sound':
      return !cue.file;
    case 'playlist':
    case 'stopwatch':
      return false;
    case 'group':
      return cue.cues.every(canSaveAsPreset);
    default:
      return true;
  }
}

const MIDI_FIELDS: Record<string, [number, number]> = {
  program: [0, 127],
  controller: [0, 127],
  value: [0, 127],
  note: [0, 127],
  velocity: [0, 127],
  device: [0, 127],
};

/** A label in the language in use (it is stored in the library as written). */
const label = (text: string): LocalizedText => ({ [i18n.locale]: text });

const FIELD_NAMES: Record<string, TextKey> = {
  channel: 'save_preset.field.channel',
  program: 'save_preset.field.program',
  controller: 'save_preset.field.controller',
  value: 'save_preset.field.value',
  note: 'save_preset.field.note',
  velocity: 'save_preset.field.velocity',
  device: 'save_preset.field.device',
  cue: 'save_preset.field.cue',
  list: 'save_preset.field.list',
  duration: 'save_preset.field.duration',
  volume_db: 'save_preset.field.level',
};

/** A field's name in the language in use. */
const fieldName = (field: string): string => (FIELD_NAMES[field] ? t(FIELD_NAMES[field]) : field);

function intParam(value: number, min: number, max: number, extra: Partial<LibraryParam> = {}): LibraryParam {
  return {
    id: '',
    label: {},
    type: 'int',
    min: Math.min(min, value),
    max: Math.max(max, value),
    default: value,
    ...extra,
  } as LibraryParam;
}

function numberParam(value: number, min: number, max: number): LibraryParam {
  if (Number.isInteger(value)) return intParam(value, min, max);
  return { id: '', label: {}, type: 'float', min: Math.min(min, value), max: Math.max(max, value), default: value };
}

function textParam(value: string): LibraryParam {
  return { id: '', label: {}, type: 'text', default: value, required: value !== '' };
}

/** A name for a parameter from the text around its value ("ch" for the "05" of "/ch/05/mix"). */
function nameFor(parts: string[], index: number): string {
  const before = parts[index - 1];
  return before && !/^\d+$/.test(before) ? before : '';
}

function oscCandidates(cue: Extract<Cue, { type: 'osc' }>, prefix: string, where: string): PresetCandidate[] {
  return cue.messages.flatMap((message, number) => {
    const at = `${prefix}/messages/${number}`;
    const messagePlace = t('save_preset.message', { number: number + 1 });
    const parts = message.address.split('/');
    const segments = parts.flatMap((part, index): PresetCandidate[] => {
      if (!part) return [];
      const numeric = /^\d+$/.test(part);
      const param = numeric
        ? intParam(Number(part), part.length > 1 && part.startsWith('0') ? 0 : 1, 10 ** Math.max(2, part.length) - 1)
        : textParam(part);
      param.label = label(nameFor(parts, index) || t('save_preset.part', { number: index }));
      return [
        {
          key: `${at}/address#${index}`,
          pointer: `${at}/address`,
          segment: index,
          place: `${where}${messagePlace}, ${t('save_preset.address_part', { number: index })}`,
          shown: part,
          param,
        },
      ];
    });
    const args = message.args.map((arg, index): PresetCandidate => {
      const [kind, value] = Object.entries(arg)[0] as ['int' | 'float' | 'string', number | string];
      const param =
        kind === 'string'
          ? textParam(value as string)
          : kind === 'int'
            ? intParam(value as number, 0, 1000)
            : numberParam(value as number, 0, 1);
      if (kind === 'float' && param.type === 'int') Object.assign(param, { type: 'float' });
      param.label = label(t('save_preset.argument', { number: index + 1 }));
      return {
        key: `${at}/args/${index}/${kind}`,
        pointer: `${at}/args/${index}/${kind}`,
        segment: null,
        place: `${where}${messagePlace}, ${t('save_preset.argument', { number: index + 1 })}`,
        shown: String(value),
        param,
      };
    });
    return [...segments, ...args];
  });
}

function midiCandidates(messages: MidiMessage[], prefix: string, where: string): PresetCandidate[] {
  return messages.flatMap((message, number) => {
    const at = `${prefix}/messages/${number}`;
    const messagePlace = t('save_preset.message', { number: number + 1 });
    return Object.entries(message).flatMap(([field, value]): PresetCandidate[] => {
      if (field === 'kind' || field === 'command') return [];
      const place = `${where}${messagePlace}, ${fieldName(field)}`;
      const base = { key: `${at}/${field}`, pointer: `${at}/${field}`, segment: null, place };
      if (field === 'channel' && typeof value === 'number') {
        // Shown 1–16, stored 0–15.
        const param = intParam(value + 1, 1, 16, {
          map: [
            [1, 0],
            [16, 15],
          ],
        } as Partial<LibraryParam>);
        param.label = label(fieldName(field));
        return [{ ...base, shown: String(value + 1), param }];
      }
      if (typeof value === 'number') {
        const [min, max] = MIDI_FIELDS[field] ?? [0, 127];
        const param = intParam(value, min, max);
        param.label = label(fieldName(field));
        return [{ ...base, shown: String(value), param }];
      }
      if (typeof value === 'string') {
        const param = textParam(value);
        // MSC cue numbers and lists: digits and points, or empty.
        if (param.type === 'text') Object.assign(param, { pattern: '(\\d+(\\.\\d+)?)?', required: false });
        param.label = label(fieldName(field));
        return [{ ...base, shown: value || '–', param }];
      }
      return [];
    });
  });
}

/** The values of `cue` that can become parameters, in the order they appear. */
export function presetCandidates(cue: Cue, prefix = '', where = ''): PresetCandidate[] {
  const record = cue as unknown as Record<string, unknown>;
  const timed = (field: string, max: number): PresetCandidate[] => {
    const value = record[field];
    const name = fieldName(field);
    if (typeof value !== 'number') return [];
    const param = numberParam(value, 0, max);
    param.label = label(name);
    return [
      {
        key: `${prefix}/${field}`,
        pointer: `${prefix}/${field}`,
        segment: null,
        place: `${where}${name}`,
        shown: String(value),
        param,
      },
    ];
  };
  switch (cue.type) {
    case 'osc':
      return oscCandidates(cue, prefix, where);
    case 'midi':
      return midiCandidates(cue.messages, prefix, where);
    case 'group':
      return cue.cues.flatMap((inner, index) =>
        presetCandidates(inner, `${prefix}/cues/${index}`, `${t('save_preset.inner_cue', { number: index + 1 })}: `),
      );
    case 'volume': {
      const level = record.volume_db;
      const levels: PresetCandidate[] =
        typeof level === 'number'
          ? [
              {
                key: `${prefix}/volume_db`,
                pointer: `${prefix}/volume_db`,
                segment: null,
                place: `${where}${fieldName('volume_db')}`,
                shown: String(level),
                param: {
                  id: '',
                  label: label(fieldName('volume_db')),
                  type: 'float',
                  min: -60,
                  max: 12,
                  default: level,
                  unit: 'dB',
                },
              },
            ]
          : [];
      return [...levels, ...timed('duration', 600)];
    }
    default:
      return timed('duration', 600);
  }
}

/** Parameter ids are letters, digits and "_" (they are the placeholders `{id}`). */
export const PARAM_ID = /^[A-Za-z0-9_]+$/;

/** An id for a parameter named `name`, not among `taken`. */
export function paramId(name: string, taken: string[]): string {
  const base =
    name
      .normalize('NFD')
      .replace(/\p{M}/gu, '')
      .toLowerCase()
      .replace(/[^a-z0-9]+/g, '_')
      .replace(/^_+|_+$/g, '') || 'value';
  let id = base;
  for (let number = 2; taken.includes(id); number++) id = `${base}${number}`;
  return id;
}

/** A parameter the operator made of a candidate. */
export interface ChosenParam {
  candidate: PresetCandidate;
  param: LibraryParam;
}

/** The parameters of a draft from the chosen candidates. */
export function draftParams(chosen: ChosenParam[]): ParamDraft[] {
  return chosen.map(({ candidate, param }) => ({
    ...param,
    targets: [{ pointer: candidate.pointer, segment: candidate.segment }],
  }));
}

/** Keywords as typed ("aus, stumm") by language, as a draft has them. */
export function parseKeywords(text: Record<string, string>): Record<string, string[]> {
  return Object.fromEntries(
    Object.entries(text)
      .map(
        ([lang, words]) =>
          [
            lang,
            words
              .split(',')
              .map((word) => word.trim())
              .filter(Boolean),
          ] as const,
      )
      .filter(([, words]) => words.length),
  );
}

/** Keywords by language as one text each, to edit. */
export function keywordText(keywords: Record<string, string[]> | undefined): Record<string, string> {
  return Object.fromEntries(Object.entries(keywords ?? {}).map(([lang, words]) => [lang, words.join(', ')]));
}

/** Whether a localized text has some text. */
export function hasText(text: LocalizedText | undefined): boolean {
  return Object.values(text ?? {}).some((value) => value.trim() !== '');
}

export type { PresetDraft };
