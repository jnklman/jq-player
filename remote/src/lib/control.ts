// Control cues (start/stop, pause, volume, pan, rate, effect, position, loop exit,
// reset, stopwatch): names and what the cue list shows of them.

import type {
  ControlCue,
  ControlKind,
  Cue,
  EffectFields,
  EffectType,
  PositionTo,
  Show,
  StopwatchCue,
  Targets,
  VolumeFields,
} from './api';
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
  effect: 'control.effect',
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
  live: 'type.live',
  timecode: 'type.timecode',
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
  effect: 'type.effect',
  position: 'type.position',
});

/** A cue type's full name, the title of an untitled cue on the soundboard (as `type_title` in jq-app). */
export const typeTitles = labels<Cue['type']>({
  sound: 'type_title.sound',
  live: 'type_title.live',
  timecode: 'type_title.timecode',
  playlist: 'type_title.playlist',
  group: 'type_title.group',
  wait: 'type_title.wait',
  osc: 'type_title.osc',
  midi: 'type_title.midi',
  goto: 'type_title.goto',
  scene: 'type_title.scene',
  start_stop: 'type_title.start_stop',
  pause: 'type_title.pause',
  volume: 'type_title.volume',
  pan: 'type_title.pan',
  rate: 'type_title.rate',
  effect: 'type_title.effect',
  position: 'type_title.position',
  exit_loop: 'type_title.exit_loop',
  reset: 'type_title.reset',
  stopwatch: 'type_title.stopwatch',
});

export const typeColors: Record<Cue['type'], string> = {
  sound: 'text-primary',
  live: 'text-primary',
  timecode: 'text-go',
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
  effect: 'text-fade',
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
      return t('position.info_relative', { step: `${to.secs < 0 ? '−' : '+'}${fmtSecs(Math.abs(to.secs))}` });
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
 * "→ 3", "→ 3, 5", "→ all", "→ Main" (the cues on that bus), "→ fader: Main", "→ 2" (`implied`: the previous entry or the triggering cue); `bad` without a
 * target.
 */
function targetsText(targets: Targets, implied: Cue | undefined, all: Cue[], show: Show) {
  if (targets === 'all') return { text: t('target.all') };
  if (targets === 'previous' || targets === 'trigger') {
    return implied ? { text: `→ ${implied.number || implied.title}` } : noTarget();
  }
  if (!Array.isArray(targets)) {
    if ('bus_fader' in targets) return { text: t('target.bus_fader', { bus: busName(targets.bus_fader, show) }) };
    if ('bus_effects' in targets) return { text: t('target.bus_effects', { bus: busName(targets.bus_effects, show) }) };
    return { text: `→ ${busName(targets.bus, show)}` };
  }
  const named = targets.map((id) => all.find((cue) => cue.id === id)).filter((cue) => cue !== undefined);
  if (named.length === 0) return noTarget();
  if (named.length === 1) return { text: `→ ${named[0].number} ${named[0].title}`.trimEnd() };
  return { text: `→ ${named.map((cue) => cue.number || '?').join(', ')}` };
}

/** The id of a bus the show does not have. */
const busName = (id: string, show: Show) => show.busses.find((bus) => bus.id === id)?.name ?? id;

const noTarget = () => ({ text: t('status.no_target'), bad: true });

/** " in 2.0 s" after a change that takes time. */
const within = (duration: number | null) =>
  duration != null && duration > 0 ? ` ${t('control.in', { time: fmtSecs(duration) })}` : '';

/**
 * What a volume cue does: "to −6.0 dB, Foyer to −∞ dB in 3.0 s", the level of its targets (or a bus's fader) before the
 * sends; only how many levels where there are more than two.
 */
function volumeInfo(cue: VolumeFields, show: Show): string {
  if (cue.action === 'fade_out') {
    return cue.duration != null ? t('control.fade_out_in', { time: fmtSecs(cue.duration) }) : t('control.target_fade');
  }
  const byStep = cue.action === 'fade_by';
  const parts = cue.sends.map((send) => {
    const [bus, level] = [busName(send.bus, show), fmtDb(send.level_db)];
    return byStep ? t('control.send_by', { bus, step: level }) : t('control.send_to', { bus, level });
  });
  if (!cue.keep_level) {
    parts.unshift(
      byStep
        ? t('control.by', { step: fmtDb(cue.volume_db ?? 0) })
        : t('control.to_level', { level: fmtDb(cue.volume_db) }),
    );
  }
  if (parts.length === 0) return t('control.no_change');
  const what = parts.length > 2 ? t('control.levels', { count: parts.length }) : parts.join(', ');
  // A step is done at once unless it has a time.
  if (byStep) return `${what}${within(cue.duration)}`;
  return cue.duration != null ? `${what} ${t('control.in', { time: fmtSecs(cue.duration) })}` : what;
}

const effectLabels = labels<EffectType>({
  eq: 'fx.eq',
  delay: 'fx.delay',
  reverb: 'fx.reverb',
  compressor: 'fx.compressor',
  gate: 'fx.gate',
  limiter: 'fx.limiter',
  lofi: 'fx.lofi',
  stereo: 'fx.stereo',
});

/** "Reverb, EQ 2 in 3.0 s", the effects an effect cue changes; only how many where there are more than two. */
function effectsInfo(cue: EffectFields): string {
  const count = cue.effects.length;
  if (count === 0) return t('control.no_change');
  const names = cue.effects.map(({ kind, number }) =>
    number ? `${effectLabels[kind]} ${number}` : effectLabels[kind],
  );
  return `${count > 2 ? t('control.effects', { count }) : names.join(', ')}${within(cue.duration)}`;
}

/** What the cue list shows for a control cue that is not running; `implied` as `impliedTarget` finds it. */
export function controlStatus(
  cue: AnyControl,
  implied: Cue | undefined,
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
  const target = targetsText(cue.targets, implied, all, show);
  const bad = ('bad' in target && target.bad) || targetMissing;
  const info = (() => {
    switch (cue.type) {
      case 'start_stop':
        return cue.action === 'start' && cue.from != null ? t('control.from', { time: fmtTime(cue.from) }) : undefined;
      case 'pause':
        return t(`pause_action.${cue.action}`);
      case 'volume':
        return volumeInfo(cue, show);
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
      case 'effect':
        return effectsInfo(cue);
      case 'reset':
        return cue.duration > 0 ? t('control.in', { time: fmtSecs(cue.duration) }) : t('control.at_once');
    }
  })();
  return { text: target.text, info, bad };
}
