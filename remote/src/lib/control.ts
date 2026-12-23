// Control cues (start/stop, pause, volume, pan, rate, position, loop exit,
// reset, stopwatch): names, the add menu and what the cue list shows of them.

import type { ControlCue, ControlKind, Cue, PositionTo, Show, StopwatchCue, Targets } from './api';
import { fmtDb, fmtSecs, fmtTime } from './format';
import { labels, t, type TextKey } from './i18n/index.svelte';
import { rateLabel, rateStepLabel, transposeLabel } from './speed';

export type AnyControl = ControlCue | StopwatchCue;

/** Control types in menu order, with their name. */
export const controlLabels = labels<ControlKind>({
  start_stop: 'control.start_stop',
  pause: 'control.pause',
  volume: 'control.volume',
  pan: 'control.pan',
  rate: 'control.rate',
  position: 'control.position',
  exit_loop: 'control.exit_loop',
  reset: 'control.reset',
  stopwatch: 'control.stopwatch',
});

export function isControl(cue: Cue | null | undefined): cue is AnyControl {
  return !!cue && cue.type in controlLabels;
}

/** Short type name in the list's type column. */
export function typeLabel(cue: Cue): string {
  switch (cue.type) {
    case 'start_stop':
      return cue.action === 'start' ? t('type.start') : t('type.stop');
    case 'volume':
      return t('type.fade');
    case 'exit_loop':
      return t('type.exit_loop');
    case 'reset':
      return t('type.reset');
    case 'stopwatch':
      return t('type.stopwatch');
    default:
      return otherLabels[cue.type];
  }
}

const otherLabels = labels({
  sound: 'type.sound',
  playlist: 'type.playlist',
  wait: 'type.wait',
  osc: 'type.osc',
  midi: 'type.midi',
  group: 'type.group',
  goto: 'type.goto',
  scene: 'type.scene',
  pause: 'type.pause',
  pan: 'type.pan',
  rate: 'type.rate',
  position: 'type.position',
});

export const typeColors: Record<Cue['type'], string> = {
  sound: 'text-primary',
  playlist: 'text-primary',
  wait: 'text-fg-2',
  osc: 'text-go',
  midi: 'text-go',
  group: 'text-fg',
  goto: 'text-fg-2',
  scene: 'text-fg',
  start_stop: 'text-go',
  pause: 'text-pause',
  volume: 'text-fade',
  pan: 'text-fade',
  rate: 'text-fade',
  position: 'text-progress',
  exit_loop: 'text-vamp',
  reset: 'text-fade',
  stopwatch: 'text-fg-2',
};

/** "L 50 %", "Center", "R 100 %". */
export function panLabel(pan: number): string {
  if (Math.abs(pan) < 0.005) return t('pan.center');
  return `${pan < 0 ? 'L' : 'R'} ${Math.round(Math.abs(pan) * 100)} %`;
}

function positionInfo(to: PositionTo): string {
  switch (to.kind) {
    case 'absolute':
      return t('position.info_absolute', { time: fmtTime(to.secs) });
    case 'relative':
      return `${to.secs < 0 ? '−' : '+'}${fmtSecs(Math.abs(to.secs))}`;
    case 'mark':
      return t('position.info_mark', { index: to.index });
    case 'next_mark':
      return t('position.info_next_mark');
    case 'previous_mark':
      return t('position.info_previous_mark');
  }
}

const exitKeys = {
  loop_end: 'exit.loop_end',
  next_mark: 'exit.next_mark',
  immediate: 'exit.immediate',
} as const satisfies Record<string, TextKey>;

/**
 * "→ 3", "→ 3, 5", "→ all", "→ Main" (the cues on that bus), "→ fader: Main", "→ 2" (previous entry); `bad` without a
 * target.
 */
function targetsText(targets: Targets, previous: Cue | undefined, all: Cue[], show: Show) {
  if (targets === 'all') return { text: t('target.all') };
  if (targets === 'previous') {
    return previous ? { text: `→ ${previous.number || previous.title}` } : noTarget();
  }
  if (!Array.isArray(targets)) {
    const name = (id: string) => show.busses.find((bus) => bus.id === id)?.name ?? id;
    if ('bus_fader' in targets) return { text: t('target.bus_fader', { bus: name(targets.bus_fader) }) };
    return { text: `→ ${name(targets.bus)}` };
  }
  const named = targets.map((id) => all.find((cue) => cue.id === id)).filter((cue) => cue !== undefined);
  if (named.length === 0) return noTarget();
  if (named.length === 1) return { text: `→ ${named[0].number} ${named[0].title}`.trimEnd() };
  return { text: `→ ${named.map((cue) => cue.number || '?').join(', ')}` };
}

const noTarget = () => ({ text: t('status.no_target'), bad: true });

/** What the cue list shows for a control cue that is not running. */
export function controlStatus(
  cue: AnyControl,
  previous: Cue | undefined,
  all: Cue[],
  show: Show,
  targetMissing: boolean,
): { text: string; info?: string; bad?: boolean } {
  if (cue.type === 'stopwatch') {
    const watch = show.stopwatches.find((w) => w.id === cue.stopwatch);
    const action = t(`stopwatch_action.${cue.action}`);
    if (!cue.stopwatch) return { text: t('status.no_stopwatch'), bad: true };
    return watch ? { text: watch.name, info: action } : { text: t('status.stopwatch_missing'), bad: true };
  }
  const target = targetsText(cue.targets, previous, all, show);
  const bad = ('bad' in target && target.bad) || targetMissing;
  const within = (duration: number | null) =>
    duration != null && duration > 0 ? ` ${t('control.in', { time: fmtSecs(duration) })}` : '';
  const info = (() => {
    switch (cue.type) {
      case 'start_stop':
        return cue.action === 'start' && cue.from != null ? t('control.from', { time: fmtTime(cue.from) }) : undefined;
      case 'pause':
        return t(`pause_action.${cue.action}`);
      case 'volume':
        if (cue.action === 'fade_out') {
          return cue.duration != null
            ? t('control.fade_out_in', { time: fmtSecs(cue.duration) })
            : t('control.target_fade');
        }
        if (cue.action === 'fade_by') {
          return `${t('control.by', { step: fmtDb(cue.volume_db ?? 0) })}${within(cue.duration)}`;
        }
        return cue.duration != null
          ? t('control.to_level_in', { level: fmtDb(cue.volume_db), time: fmtSecs(cue.duration) })
          : t('control.to_level', { level: fmtDb(cue.volume_db) });
      case 'pan': {
        const step = Math.abs(cue.pan) < 0.005 ? t('control.no_change') : t('control.by', { step: panLabel(cue.pan) });
        return `${cue.relative ? step : panLabel(cue.pan)}${within(cue.duration)}`;
      }
      case 'rate': {
        const parts = [
          cue.rate != null ? (cue.relative ? rateStepLabel : rateLabel)(cue.rate) : null,
          cue.transpose != null ? transposeLabel(cue.transpose) : null,
        ].filter((part) => part !== null);
        const values = parts.join(', ');
        const what = !values ? t('control.no_change') : cue.relative ? t('control.by', { step: values }) : values;
        return `${what}${within(cue.duration)}`;
      }
      case 'position':
        return positionInfo(cue.to);
      case 'exit_loop':
        return `${t(exitKeys[cue.mode])}${cue.level === 'all' ? t('control.exit_all') : ''}`;
      case 'reset':
        return cue.duration > 0 ? t('control.in', { time: fmtSecs(cue.duration) }) : t('control.at_once');
    }
  })();
  return { text: target.text, info, bad };
}
