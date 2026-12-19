// Rate and transposition of sound and playlist cues as they are shown.

import type { SpeedFields } from './api';
import { fmtNumber, t } from './i18n/index.svelte';

/** "80 %", "102,5 %". */
export function rateLabel(rate: number): string {
  return `${fmtNumber(Math.round(rate * 10) / 10)} %`;
}

/** A step of the rate: "+5 %", "−2,5 %", "±0 %". */
export function rateStepLabel(points: number): string {
  const rounded = Math.round(points * 10) / 10;
  return `${rounded > 0 ? '+' : rounded < 0 ? '−' : '±'}${rateLabel(Math.abs(rounded))}`;
}

/** "+3 st", "−1,5 st", "±0 st" (German: HT, for Halbton). */
export function transposeLabel(semitones: number): string {
  const rounded = Math.round(semitones * 100) / 100;
  const unit = t('speed.semitones');
  if (rounded === 0) return `±0 ${unit}`;
  return `${rounded > 0 ? '+' : '−'}${fmtNumber(Math.abs(rounded))} ${unit}`;
}

/** Short summary for the cue list: "80 %", "+3 HT", "80 % · +3 HT"; empty at the original speed and pitch. */
export function speedSummary(cue: SpeedFields): string {
  return [cue.rate !== 100 ? rateLabel(cue.rate) : null, cue.transpose !== 0 ? transposeLabel(cue.transpose) : null]
    .filter((part) => part !== null)
    .join(' · ');
}
