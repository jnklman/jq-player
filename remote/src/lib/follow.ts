// Follow points (when the next cue starts) as the cue list's chain arrows show them.

import type { Cue, FollowWhen } from './api';
import { fmtNumber, t } from './i18n/index.svelte';

/** Cue types that are over as soon as they fire: those without an "end" in `CueKind::follow_points` in jq-show. */
const INSTANT: Cue['type'][] = [
  'osc',
  'midi',
  'exit_loop',
  'goto',
  'start_stop',
  'pause',
  'position',
  'stopwatch',
  'scene',
];

/**
 * The point as the backend reads it for the cue: the same rule as `Cue::effective_follow` in jq-show, kept in step by
 * hand.
 */
export function effectiveWhen(cue: Cue): FollowWhen {
  const at = cue.follow.when;
  const instant = INSTANT.includes(cue.type);
  switch (at.at) {
    case 'start':
    case 'after':
      return at;
    case 'after_fade_in':
      return (cue.type === 'sound' || cue.type === 'live' || cue.type === 'playlist') && cue.fade_in > 0
        ? at
        : { at: 'start' };
    case 'loop_exit':
      return cue.type === 'exit_loop' ? at : instant ? { at: 'start' } : { at: 'end' };
    case 'after_end':
      return instant ? { at: 'after', secs: at.secs } : at;
    default:
      if (instant) return { at: 'start' };
      if (at.at === 'before_fade_out') {
        const fades = cue.type === 'live' || (cue.type === 'sound' && cue.end_fade);
        return fades && cue.fade_out > 0 ? at : { at: 'end' };
      }
      // Without a duration its end is not known before.
      if (cue.type === 'live' || cue.type === 'timecode') return cue.duration !== null ? at : { at: 'end' };
      if (
        at.at === 'before_end' &&
        !['sound', 'playlist', 'wait', 'volume', 'pan', 'rate', 'effect', 'reset'].includes(cue.type)
      ) {
        return { at: 'end' };
      }
      return at;
  }
}

const secs = (value: number) => `${fmtNumber(Math.round(value * 10) / 10)} s`;

/** Short label on a chain arrow: "Start", "+5 s", "Fade-In", "End", "End −2 s", "End +2 s", "Fade-Out", "Vamp". */
export function followBadge(at: FollowWhen): string {
  switch (at.at) {
    case 'start':
      return t('follow.badge_start');
    case 'after':
      return `+${secs(at.secs)}`;
    case 'after_fade_in':
      return t('follow.badge_fade_in');
    case 'end':
      return t('follow.badge_end');
    case 'before_fade_out':
      return t('follow.badge_fade_out');
    case 'before_end':
      return `${t('follow.badge_end')} −${secs(at.secs)}`;
    case 'after_end':
      return `${t('follow.badge_end')} +${secs(at.secs)}`;
    case 'loop_exit':
      return t('follow.badge_vamp');
  }
}
