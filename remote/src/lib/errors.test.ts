import { afterEach, describe, expect, it } from 'vitest';

import type { Chord, CommandError } from './api';
import { errorText, isCommandError } from './errors';
import { setLanguage } from './i18n/index.svelte';

type Data<T extends { kind: string }> = { [K in T['kind']]: Omit<Extract<T, { kind: K }>, 'kind'> };

const key: Chord = { code: 'F5', label: '', ctrl: false, shift: false, alt: false };
const error = 'disk gone';

/** One command error of every kind (the compiler checks the list is complete). */
const errors: Data<CommandError> = {
  no_show: {},
  no_reply: {},
  thread_ended: {},
  remote_not_allowed: {},
  remote_bad_call: { error },
  remote_crashed: {},
  remote_too_many_requests: {},
  remote_name_missing: {},
  remote_unknown_client: {},
  remote_too_late: {},
  remote_preview_busy: {},
  preview_not_sound: {},
  preview_placeholder: {},
  key_missing: { action: 'go' },
  key_fixed: { key },
  key_taken: { key, action: 'go' },
  too_many_keys: { action: 'go', max: 2 },
  media_file: { path: '/m/a.wav', reason: { kind: 'media_corrupt' } },
  media_no_audio_track: {},
  media_unsupported_codec: { codec: 'WMA' },
  media_midi: {},
  media_resample_failed: { message: 'ratio' },
  media_cancelled: {},
  media_read_error: { error },
  media_unsupported: {},
  media_corrupt: {},
  media_seek_failed: {},
  media_too_large: {},
  media_decode_error: {},
};

const all = <T>(data: Record<string, object>) => Object.entries(data).map(([kind, d]) => ({ kind, ...d }) as T);

afterEach(() => setLanguage({ setting: 'en', resolved: 'en' }));

describe('wording', () => {
  it.each(['en', 'de'])('words every error with all its data (%s)', (language) => {
    setLanguage({ setting: language, resolved: language });
    const texts = [...all<CommandError>(errors).map(errorText)];
    for (const text of texts) expect(text).not.toMatch(/[{}]|^$/);
  });

  it('fills in keys, actions and numbers', () => {
    expect(errorText({ kind: 'key_taken', key, action: 'go' })).toBe('F5 is already assigned to “GO”');
    expect(errorText({ kind: 'too_many_keys', action: 'stop_all', max: 2 })).toBe('“STOP ALL”: at most 2 keys');
  });

  it('words why a file cannot be read, nested', () => {
    expect(errorText({ kind: 'media_file', path: '/m/a.wav', reason: { kind: 'media_unsupported' } })).toBe(
      '/m/a.wav: not a supported audio format',
    );
    expect(errorText({ kind: 'media_file', path: 'a.wav', reason: 'gone' })).toBe('a.wav: gone');
  });

  it('shows what is no command error as it is', () => {
    expect(isCommandError({ kind: 'no_show' })).toBe(true);
    expect(isCommandError('refused')).toBe(false);
    expect(errorText('refused')).toBe('refused');
    expect(errorText(new Error('boom'))).toBe('Error: boom');
    expect(errorText({ kind: 'from_a_newer_backend', x: 1 })).toBe('{"kind":"from_a_newer_backend","x":1}');
  });
});
