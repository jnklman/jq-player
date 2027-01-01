// What the cue list shows of a cue besides its fields: the status column
// (running time, countdowns, duration, target) and chain arrows.

import type { ActiveState, Cue } from './api';
import { controlStatus, isControl } from './control';
import { isPlaceholder, loopLabel, passLabel } from './cue';
import { effectiveWhen, followBadge } from './follow';
import { fmtRunning, fmtSecs, fmtTime, nearEnd } from './format';
import { t } from './i18n/index.svelte';
import { midiSummary } from './midi';
import { speedSummary } from './speed';
import {
  activeFor,
  allCues,
  cues,
  fadingFor,
  followFor,
  gapFor,
  impliedTarget,
  importFor,
  isRunning,
  ui,
  waitingFor,
} from './store.svelte';

export interface CueStatus {
  text: string;
  /** Shown to the right of `text`, e.g. "Paused", "2/5", "Loop". */
  info?: string;
  /** 0…1 for a progress bar. */
  progress?: number;
  /** In a loop or vamp, or a live or timecode cue that lasts until it is stopped. */
  vamp?: boolean;
  /** Cannot play as set (no file, no target). */
  bad?: boolean;
  /** A live cue that is not heard (a group: one in it): `info` says so. */
  dry?: boolean;
  /** Close to the end (`settings.end_warning`), or fading out. */
  warn?: boolean;
  /** The progress bar shows copying, not playback. */
  copying?: boolean;
  paused?: boolean;
  /** The progress bar shows the silence between two loop passes, not the position. */
  silent?: boolean;
  /** On its way out: `info` says so. */
  fadingOut?: boolean;
}

/**
 * The status column of a cue: while it runs its times, else what it is set to. `live: false` says the cue does not
 * run (`isRunning`): then the status only reads from the runtime state whether a chain is to start it.
 */
export function cueStatus(cue: Cue, live = true): CueStatus {
  const running = live ? runningStatus(cue) : undefined;
  if (running) return running;
  const resting = restingStatus(cue, live);
  const follow = followFor(cue.id);
  if (!follow || (live && isRunning(cue))) return resting;
  // A cue a chain starts next: as at rest, with the time until then.
  const info =
    follow.remaining != null ? t('status.follows_in', { time: fmtTime(follow.remaining) }) : t('status.follows');
  return { ...resting, info, paused: follow.paused };
}

/** True while a running cue fades out to a stop; a group: all that runs in it, with nothing to come. */
function fadingOut(cue: Cue): boolean {
  const active = activeFor(cue.id);
  if (active) return active.fading_out === 'stop';
  if (cue.type !== 'group') return false;
  const live = cue.cues.filter((inner) => isRunning(inner) || followFor(inner.id));
  return live.length > 0 && live.every(fadingOut);
}

/** A live or timecode cue that lasts until it is stopped: it has no time left and nothing to go through. */
export function isOpenEnded(cue: Cue | undefined, active: ActiveState): boolean {
  return (cue?.type === 'live' || cue?.type === 'timecode') && active.remaining === null;
}

/** Whether a running cue goes on until it is told otherwise, which tints it: in a loop or vamp, or an open-ended live
 * or timecode cue, and not on its way out. */
export function goesOn(cue: Cue | undefined, active: ActiveState): boolean {
  return (active.looping || isOpenEnded(cue, active)) && !active.fading_out;
}

/** Whether something in a group is live but not heard. */
function dryInside(cue: Cue): boolean {
  return cue.type === 'group' ? cue.cues.some(dryInside) : !!activeFor(cue.id)?.dry;
}

function runningStatus(cue: Cue): CueStatus | undefined {
  const active = activeFor(cue.id);
  if (active) {
    const [elapsed, remaining] = fmtRunning(active.elapsed, active.remaining);
    const open = isOpenEnded(cue, active);
    return {
      text: open ? elapsed : `${elapsed} / −${remaining}`,
      info: active.paused
        ? t('status.paused')
        : active.fading_out
          ? t(active.fading_out === 'stop' ? 'status.fading_out' : 'status.next_item')
          : active.dry
            ? t('status.no_signal')
            : active.loop_gap
              ? t('status.loop_gap', { time: fmtSecs(active.loop_gap.remaining) })
              : active.loading
                ? t('status.loading')
                : active.item
                  ? `${active.item.index + 1}/${active.item.count}`
                  : active.pass
                    ? passLabel(active.pass)
                    : active.looping
                      ? loopLabel(cue)
                      : undefined,
      progress: active.loop_gap?.progress ?? active.progress,
      dry: active.dry,
      // On its way out, that is what counts.
      silent: !!active.loop_gap && !active.fading_out,
      vamp: goesOn(cue, active),
      warn: !!active.fading_out || nearEnd(active.remaining, ui.view?.settings.end_warning ?? 10),
      paused: active.paused,
      fadingOut: !!active.fading_out,
    };
  }
  const fading = fadingFor(cue.id);
  if (fading) {
    const [elapsed, remaining] = fmtRunning(fading.elapsed, fading.remaining);
    return {
      text: `${elapsed} / −${remaining}`,
      progress: fading.progress,
      info: fading.paused ? t('status.paused') : undefined,
      paused: fading.paused,
    };
  }
  const gap = gapFor(cue.id);
  if (gap) {
    return {
      text: t('status.gap', { time: fmtSecs(gap.remaining) }),
      info: gap.paused ? t('status.paused') : `${gap.next.index + 1}/${gap.next.count}`,
      paused: gap.paused,
    };
  }
  const wait = ui.runtime?.waiting.find((waiting) => waiting.cue === cue.id);
  if (wait) {
    return {
      text: t('status.pre_wait', { time: fmtSecs(wait.remaining) }),
      info: wait.paused ? t('status.paused') : undefined,
      paused: wait.paused,
    };
  }
  return undefined;
}

function restingStatus(cue: Cue, live: boolean): CueStatus {
  const view = ui.view;
  if (!view) return { text: '' };
  const info = view.cue_info[cue.id];
  switch (cue.type) {
    case 'sound': {
      if (isPlaceholder(cue)) return { text: t('status.no_file'), info: t('status.placeholder') };
      if (info?.missing) return { text: t('status.file_missing'), bad: true };
      if (info?.importing) {
        const progress = importFor(cue.id) ?? 0;
        return { text: t('status.copying'), info: `${Math.round(progress * 100)} %`, progress, copying: true };
      }
      const speed = speedSummary(cue) || undefined;
      if (cue.vamps.length > 0 || cue.loop === 'forever') {
        const label = loopLabel(cue);
        return { text: '∞', info: speed ? `${label} · ${speed}` : label };
      }
      return { text: info?.duration != null ? fmtTime(info.duration) : info?.probing ? '…' : '—', info: speed };
    }
    case 'live':
      return { text: cue.duration === null ? '∞' : fmtTime(cue.duration) };
    case 'timecode':
      return {
        text: cue.duration === null ? '∞' : fmtTime(cue.duration),
        info: cue.start ?? t('timecode.time_of_day'),
      };
    case 'wait':
      return { text: fmtSecs(cue.duration) };
    case 'group': {
      const mode = cue.mode === 'all' ? t('status.simultaneous') : t('status.sequential');
      if (live && fadingOut(cue)) {
        return { text: t('status.running'), info: t('status.fading_out'), warn: true, fadingOut: true };
      }
      if (live && dryInside(cue)) return { text: t('status.running'), info: t('status.no_signal'), dry: true };
      if (live && isRunning(cue)) return { text: t('status.running'), info: mode };
      return { text: t('status.cues', { count: cue.cues.length }), info: mode, bad: info?.missing };
    }
    case 'playlist': {
      if (info?.missing) return { text: t('status.file_missing'), bad: true };
      const speed = speedSummary(cue);
      const titles = `${t('status.items', { count: cue.items })}${speed ? ` · ${speed}` : ''}`;
      if (info?.importing) return { text: t('status.copying'), info: titles };
      const length = info?.duration != null ? fmtTime(info.duration) : info?.probing ? '…' : '—';
      return { text: cue.loop ? '∞' : length, info: titles };
    }
    case 'midi': {
      const count = cue.messages.length;
      return { text: count === 1 ? midiSummary(cue.messages[0]) : t('status.messages', { count }), bad: count === 0 };
    }
    case 'osc': {
      const device = view.show.devices.find((other) => other.id === cue.device);
      if (!device) return { text: t('status.no_device'), bad: true };
      return { text: `→ ${device.name} · ${cue.address ?? '–'}` };
    }
    case 'goto': {
      // The target instead of an arrow, so the list stays calm.
      if (!cue.target) return { text: t('status.no_target'), bad: true };
      const target = cues().find((other) => other.id === cue.target);
      if (!target) {
        const inner = allCues().find((other) => other.id === cue.target);
        return { text: inner ? t('status.in_group', { number: inner.number }) : t('status.target_missing'), bad: true };
      }
      return {
        text: `→ ${target.number} ${target.title}`,
        info: cue.start ? t('status.goto_starts') : t('status.goto_selects'),
      };
    }
  }
  if (isControl(cue)) return controlStatus(cue, impliedTarget(cue), allCues(), view.show, !!info?.target_missing);
  return { text: '' };
}

/** The label of the chain arrow from `cue` to `next`, if it starts that one by itself; null without an arrow. */
export function chainArrow(cue: Cue, next: Cue | undefined): string | null {
  if (!cue.follow.active || !next) return null;
  return followBadge(effectiveWhen(cue));
}

/** True while the cue plays, fades or sits in a playlist gap (a group: anything in it). Unlike `isRunning`, a
 * pre-wait does not count: the row is not tinted as running yet. */
export function rowRunning(cue: Cue): boolean {
  return !!(activeFor(cue.id) || fadingFor(cue.id) || gapFor(cue.id)) || (cue.type === 'group' && isRunning(cue));
}

/** True while the cue is yet to start by itself: a chain starts it, or its pre-wait counts down. */
export function isQueued(cue: Cue): boolean {
  return !rowRunning(cue) && (waitingFor(cue.id) != null || !!followFor(cue.id));
}
