// Outgoing MIDI messages: defaults per kind and a short description.

import type { MidiMessage } from './api';
import { t } from './i18n/index.svelte';

/** e.g. "PC 5 · Channel 1" (raw program 0 … 127, channels from 1), "MSC GO 12.5". */
export function midiSummary(message: MidiMessage): string {
  switch (message.kind) {
    case 'program_change':
      return `PC ${message.program} · ${t('midi.channel', { channel: message.channel + 1 })}`;
    case 'control_change':
      return `CC ${message.controller}=${message.value} · ${t('midi.channel', { channel: message.channel + 1 })}`;
    case 'note_on':
      return `${t('midi.note_on', { note: message.note })} · ${t('midi.channel', { channel: message.channel + 1 })}`;
    case 'note_off':
      return `${t('midi.note_off', { note: message.note })} · ${t('midi.channel', { channel: message.channel + 1 })}`;
    case 'msc':
      return `MSC ${message.command.toUpperCase()} ${message.cue || t('midi.msc_next')}`.trim();
  }
}
