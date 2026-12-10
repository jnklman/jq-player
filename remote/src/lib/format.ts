// Display formatting; numbers follow the language (decimal comma in German, point in English).

import { type CueName, DEFAULT_DEVICE, type LevelLimits, SILENT_DEVICE } from './api';
import { fmtNumber, i18n, t } from './i18n/index.svelte';

/** How a message names a cue: number and title, else the one it has. */
export function cueName({ number, title }: CueName): string {
  if (number && title) return t('notice.cue_both', { number, title });
  return number || t('cue.quoted', { title: title || t('cue.untitled') });
}

export function fmtTime(secs: number | null | undefined): string {
  if (secs == null || !isFinite(secs)) return '∞';
  const total = Math.max(0, secs);
  // Rounded to the shown precision first, so 59.96 s turns over to "1:00" instead of printing "60.0 s".
  const tenths = Math.round(total * 10) / 10;
  if (tenths < 60) return `${fmtNumber(tenths, 1)} s`;
  const whole = Math.round(total);
  return `${Math.floor(whole / 60)}:${String(whole % 60).padStart(2, '0')}`;
}

/**
 * Elapsed and remaining time of a running cue, as `fmtTime`, turning over
 * together. Rounded each on its own, they would tick apart by the fraction
 * of a step in the cue's length. The remaining time counts down (rounded up,
 * it reaches 0 at the end); the elapsed time is rounded down on a grid
 * shifted by that fraction, so it ticks with the remaining time and is at
 * most one step (0.1 s, from a minute 1 s) ahead.
 */
export function fmtRunning(elapsed: number, remaining: number | null | undefined): [string, string] {
  // Displayed steps per second, as `fmtTime` shows the value.
  const perSec = (secs: number) => (secs < 60 ? 10 : 1);
  // Absorbs floating-point noise at the turnover.
  const EPS = 1e-6;
  const steps = perSec(elapsed);
  let shift = 0;
  if (remaining != null && isFinite(remaining)) {
    const total = (elapsed + remaining) * steps;
    shift = Math.ceil(total - EPS) - total;
  }
  const shownElapsed = Math.floor(elapsed * steps + shift + EPS) / steps;
  if (remaining == null || !isFinite(remaining)) return [fmtTime(shownElapsed), fmtTime(remaining)];
  const down = perSec(remaining);
  return [fmtTime(shownElapsed), fmtTime(Math.ceil(remaining * down - EPS) / down)];
}

/** A running cue shows the warning colour from `warning` seconds (`settings.end_warning`; 0 = never) before its end. */
export function nearEnd(remaining: number | null | undefined, warning: number): boolean {
  return remaining != null && warning > 0 && remaining <= warning;
}

export function fmtSecs(secs: number): string {
  return `${fmtNumber(secs, 1)} s`;
}

export function fmtDb(db: number | null | undefined): string {
  if (db == null || !isFinite(db) || db <= -120) return '−∞ dB';
  const tenths = Math.round(db * 10) / 10; // a sign only for what the rounded number shows
  return `${tenths < 0 ? '−' : tenths > 0 ? '+' : ''}${fmtNumber(Math.abs(tenths), 1)} dB`;
}

/** Meter width for a level: -60 dB … 0 dB → 0 … 100 %. */
export function meterPercent(db: number | null | undefined, limits: LevelLimits): number {
  if (db == null || !isFinite(db) || db <= limits.min_db) return 0;
  const range = limits.max_db - limits.min_db;
  return Math.max(0, Math.min(100, ((db - limits.min_db) / range) * 100));
}

/** A device's name; the program's own (`SILENT_DEVICE`, `DEFAULT_DEVICE`) in the current language. */
export function deviceName(name: string): string {
  if (name === SILENT_DEVICE) return t('device_name.silent');
  return name === DEFAULT_DEVICE ? t('device_name.default') : name;
}

export function clock(date: Date): string {
  return date.toLocaleTimeString(i18n.locale, { hour12: false });
}

/** Stopwatch time: "0:07", "12:34", "1:02:03" (whole seconds, rounded down). */
export function fmtClock(secs: number): string {
  const total = Math.max(0, Math.floor(secs));
  const [h, m, s] = [Math.floor(total / 3600), Math.floor(total / 60) % 60, total % 60];
  const pad = (n: number) => String(n).padStart(2, '0');
  return h > 0 ? `${h}:${pad(m)}:${pad(s)}` : `${m}:${pad(s)}`;
}

/** A countdown's time left as `fmtClock`, rounded up (it shows 0:00 for the second it runs out); in overtime with a
 * minus: "−0:12". */
export function fmtCountdown(remaining: number): string {
  const secs = Math.ceil(remaining - 1e-6);
  return secs < 0 ? `−${fmtClock(-secs)}` : fmtClock(secs);
}

/** `text` split into its numbers, with their sign and what joins their digits ("1:05", "−2,5", "2/∞"), and the rest. */
export function numberRuns(text: string): { text: string; number: boolean }[] {
  return text
    .split(/([+\-−×]?[\d∞]+(?:[.,:/][\d∞]+)*)/)
    .map((run, i) => ({ text: run, number: i % 2 === 1 }))
    .filter((run) => run.text);
}
