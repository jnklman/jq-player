// Derived cue facts shared by the cue list and the running cues.

import type { Cue, CueInfo, PassState } from './api';
import { t } from './i18n/index.svelte';

/** Vamp regions as fractions of the played range, for marking progress bars. */
export function vampSpans(cue: Cue | undefined, info: CueInfo | undefined): { left: number; width: number }[] {
  if (cue?.type !== 'sound' || cue.vamps.length === 0) return [];
  const end = cue.end ?? info?.file_duration;
  if (end == null || end <= cue.start) return [];
  const range = end - cue.start;
  return cue.vamps.map((vamp) => {
    const left = Math.max(0, (vamp.start - cue.start) / range);
    const right = Math.min(1, (vamp.end - cue.start) / range);
    return { left, width: Math.max(0, right - left) };
  });
}

/** "Loop 2/3", "Loop 4/∞", "Vamp 1 · 3/∞". */
export function passLabel(pass: PassState): string {
  const of = `${pass.pass}/${pass.count ?? '∞'}`;
  return pass.vamp != null ? t('status.vamp_pass', { vamp: pass.vamp, pass: of }) : t('status.loop_pass', { pass: of });
}

/** "Vamp" for cues with vamps, "Loop" for a loop over the whole range. */
export function loopLabel(cue: Cue | undefined): string {
  return cue?.type === 'sound' && cue.vamps.length > 0 ? t('status.vamp') : t('status.loop');
}

/** A sound cue without a file yet. */
export function isPlaceholder(cue: Cue | null | undefined): boolean {
  return cue?.type === 'sound' && cue.placeholder;
}
