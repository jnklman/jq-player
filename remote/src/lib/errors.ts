// Why a command of the page failed (`Detail` in api.ts). A message of a kind is worded here; a text (a system's error,
// an exception) is shown as it is.

import type { CommandError } from './api';
import { t } from './i18n/index.svelte';
import { ACTION_NAMES, keyText } from './keys.svelte';

/** True for a command's typed rejection. */
export function isCommandError(e: unknown): e is CommandError {
  return typeof e === 'object' && e !== null && typeof (e as { kind?: unknown }).kind === 'string';
}

/** What went wrong, in the current language. */
export function errorText(e: unknown): string {
  return isCommandError(e) ? commandErrorText(e) : String(e);
}

function commandErrorText(e: CommandError): string {
  switch (e.kind) {
    case 'no_show':
      return t('error.no_show');
    case 'no_reply':
      return t('error.no_reply');
    case 'thread_ended':
      return t('error.thread_ended');
    case 'remote_not_allowed':
      return t('error.remote_not_allowed');
    case 'remote_bad_call':
      return t('error.remote_bad_call', { error: e.error });
    case 'remote_crashed':
      return t('error.remote_crashed');
    case 'remote_too_many_requests':
      return t('error.remote_too_many_requests');
    case 'remote_name_missing':
      return t('error.remote_name_missing');
    case 'remote_unknown_client':
      return t('error.remote_unknown_client');
    case 'remote_too_late':
      return t('error.remote_too_late');
    case 'remote_preview_busy':
      return t('error.remote_preview_busy');
    case 'preview_not_sound':
      return t('error.preview_not_sound');
    case 'preview_placeholder':
      return t('notice.preview_placeholder');
    case 'key_missing':
      return t('error.key_missing', { action: ACTION_NAMES[e.action] });
    case 'key_fixed':
      return t('error.key_fixed', { key: keyText(e.key) });
    case 'key_taken':
      return t('error.key_taken', { key: keyText(e.key), action: ACTION_NAMES[e.action] });
    case 'too_many_keys':
      return t('error.too_many_keys', { action: ACTION_NAMES[e.action], max: e.max });
    case 'media_file':
      return t('error.media_file', { path: e.path, reason: errorText(e.reason) });
    case 'media_no_audio_track':
      return t('error.media_no_audio_track');
    case 'media_unsupported_codec':
      return t('error.media_unsupported_codec', { codec: e.codec });
    case 'media_midi':
      return t('error.media_midi');
    case 'media_resample_failed':
      return t('error.media_resample_failed', { message: e.message });
    case 'media_cancelled':
      return t('error.media_cancelled');
    case 'media_read_error':
      return t('error.media_read_error', { error: e.error });
    case 'media_unsupported':
      return t('error.media_unsupported');
    case 'media_corrupt':
      return t('error.media_corrupt');
    case 'media_seek_failed':
      return t('error.media_seek_failed');
    case 'media_too_large':
      return t('error.media_too_large');
    case 'media_decode_error':
      return t('error.media_decode_error');
    default:
      // A kind this page does not word: its data says the most.
      return JSON.stringify(e);
  }
}
