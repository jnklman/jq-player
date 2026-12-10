// Advance points (when the next cue starts) as the inspector offers them and
// the cue list's chain arrows show them.

import type { AdvanceAt, Cue } from './api';
import { fmtNumber, t } from './i18n/index.svelte';

/** Cue types that are over as soon as they fire. */
const INSTANT: Cue['type'][] = ['osc', 'midi', 'exit_loop', 'goto', 'start_stop', 'pause', 'position', 'stopwatch'];

/**
 * The point as the backend reads it for the cue's type (runner.rs `effective_at`); "before_fade_out" stays as it
 * is while the cue has an end fade.
 */
export function effectiveAt(cue: Cue): AdvanceAt {
  const at = cue.advance.at;
  const instant = INSTANT.includes(cue.type);
  switch (at.at) {
    case 'start':
    case 'after':
      return at;
    case 'after_fade_in':
      return (cue.type === 'sound' || cue.type === 'playlist') && cue.fade_in > 0 ? at : { at: 'start' };
    case 'loop_exit':
      return cue.type === 'exit_loop' ? at : instant ? { at: 'start' } : { at: 'end' };
    case 'after_end':
      return instant ? { at: 'after', secs: at.secs } : at;
    default:
      if (instant) return { at: 'start' };
      if (at.at === 'before_fade_out') {
        return cue.type === 'sound' && cue.end_fade && cue.fade_out > 0 ? at : { at: 'end' };
      }
      if (
        at.at === 'before_end' &&
        !['sound', 'playlist', 'wait', 'volume', 'pan', 'rate', 'reset'].includes(cue.type)
      ) {
        return { at: 'end' };
      }
      return at;
  }
}

const secs = (value: number) => `${fmtNumber(Math.round(value * 10) / 10)} s`;

/** Short label on a chain arrow: "Start", "+5 s", "Fade-In", "End", "End −2 s", "End +2 s", "Fade-Out", "Vamp". */
export function advanceBadge(at: AdvanceAt): string {
  switch (at.at) {
    case 'start':
      return t('advance.badge_start');
    case 'after':
      return `+${secs(at.secs)}`;
    case 'after_fade_in':
      return t('advance.badge_fade_in');
    case 'end':
      return t('advance.badge_end');
    case 'before_fade_out':
      return t('advance.badge_fade_out');
    case 'before_end':
      return `${t('advance.badge_end')} −${secs(at.secs)}`;
    case 'after_end':
      return `${t('advance.badge_end')} +${secs(at.secs)}`;
    case 'loop_exit':
      return t('advance.badge_vamp');
  }
}
