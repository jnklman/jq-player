// Builders for the data the backend sends (`api.ts` types), with plain defaults; a test sets only what it is about.

import type {
  Chord,
  ControlKind,
  Cue,
  CueId,
  CueInfo,
  GroupCue,
  LocalSettings,
  PlaylistCue,
  RuntimeState,
  Show,
  ShowView,
  SoundCue,
} from '$lib/api';

type Partial2<T> = { [K in keyof T]?: T[K] extends object ? Partial<T[K]> | T[K] : T[K] };

const base = (id: CueId) => ({
  id,
  number: '',
  title: id,
  script_ref: '',
  notes: '',
  color: null,
  advance: { start_next: false, at: { at: 'end' as const } },
});

export function sound(id: CueId, extra: Partial<SoundCue> = {}): SoundCue {
  return {
    ...base(id),
    type: 'sound',
    file: `${id}.wav`,
    volume_db: 0,
    pan: 0,
    start: 0,
    end: null,
    loop: 0,
    vamps: [],
    fade_in: 0,
    fade_out: 0,
    end_fade: false,
    ...extra,
  };
}

export function playlist(id: CueId, files: string[], extra: Partial<PlaylistCue> = {}): PlaylistCue {
  return {
    ...base(id),
    type: 'playlist',
    items: files.map((file) => ({ file })),
    volume_db: 0,
    pan: 0,
    fade_in: 0,
    fade_out: 0,
    gap: 0,
    repeat: false,
    ...extra,
  };
}

export function group(id: CueId, cues: Cue[], extra: Partial<GroupCue> = {}): GroupCue {
  return { ...base(id), type: 'group', mode: 'all', cues, ...extra };
}

export function wait(id: CueId, extra: object = {}): Cue {
  return { ...base(id), type: 'wait', duration: 5, ...extra } as Cue;
}

export function scene(id: CueId, extra: object = {}): Cue {
  return { ...base(id), type: 'scene', ...extra } as Cue;
}

export function goto(id: CueId, target: CueId | null, extra: object = {}): Cue {
  return { ...base(id), type: 'goto', target, start: false, ...extra } as Cue;
}

/** A control cue of `kind` with the backend's defaults; `extra` overrides them. */
export function control(id: CueId, kind: ControlKind, extra: object = {}): Cue {
  const fields: Record<ControlKind, object> = {
    start_stop: { targets: 'previous', action: 'start', from: null },
    pause: { targets: 'previous', action: 'pause' },
    volume: { targets: 'previous', action: 'fade_to', volume_db: -10, duration: 3, curve: 'decibel_slow_top' },
    pan: { targets: 'previous', pan: 0, duration: 0, curve: 's_curve' },
    rate: { targets: 'previous', rate: 100, transpose: null, duration: 0, curve: 's_curve' },
    position: { targets: 'previous', to: { to: 'absolute', secs: 0 }, crossfade_ms: 20 },
    exit_loop: { targets: 'previous', mode: 'loop_end', level: 'innermost' },
    reset: { targets: 'previous', duration: 0 },
    stopwatch: { watch: null, action: 'start' },
  };
  return { ...base(id), type: kind, ...fields[kind], ...extra } as Cue;
}

export function chord(code: string, mods: Partial<Chord> = {}): Chord {
  return { code, ctrl: false, shift: false, alt: false, label: code.replace(/^Key/, '').toLowerCase(), ...mods };
}

export function settings(extra: Partial<LocalSettings> = {}): LocalSettings {
  return {
    device: null,
    outputs: { main: 1 },
    fade_all: 2,
    jump_back: 5,
    jump_forward: 5,
    jump_end: 10,
    end_warning: 10,
    escape: 'stop_all',
    keys: [
      { chord: chord('Space', { label: ' ' }), action: 'go' },
      { chord: chord('KeyP'), action: 'preview' },
      { chord: chord('Equal', { label: '=' }), action: 'volume_up' },
      { chord: chord('KeyG', { ctrl: true }), action: 'focus_goto' },
    ],
    ...extra,
  };
}

export function info(extra: Partial<CueInfo> = {}): CueInfo {
  return {
    file_duration: 60,
    duration: 60,
    missing: false,
    case_mismatch: null,
    timing: [],
    probing: false,
    importing: false,
    level_capped: false,
    level_silenced: false,
    problems: [],
    target_missing: false,
    ...extra,
  };
}

export function show(cues: Cue[], extra: Partial<Show> = {}): Show {
  return {
    id: 'show-1',
    name: 'Test Show',
    outputs: [
      { id: 'main', name: 'Main' },
      { id: 'monitor', name: 'Monitor' },
    ],
    level_limits: { max_db: 6, min_db: -60 },
    devices: [],
    stopwatches: [],
    cues,
    ...extra,
  };
}

/** A show view of `cues`; sound and playlist cues get a `cue_info` entry (found files, 60 s). */
export function view(
  cues: Cue[] = [],
  extra: Partial2<Omit<ShowView, 'show' | 'settings'>> & {
    show?: Partial<Show>;
    settings?: Partial<LocalSettings>;
  } = {},
): ShowView {
  const infos: Record<CueId, CueInfo> = {};
  const walk = (list: Cue[]) =>
    list.forEach((cue) => {
      if (cue.type === 'sound') infos[cue.id] = info();
      if (cue.type === 'playlist') infos[cue.id] = info();
      if (cue.type === 'group') {
        infos[cue.id] = info();
        walk(cue.cues);
      }
    });
  walk(cues);
  const { show: showExtra, settings: settingsExtra, cue_info, ...rest } = extra;
  return {
    name: 'Test Show',
    show: show(cues, showExtra),
    settings: settings(settingsExtra),
    cue_info: { ...infos, ...(cue_info as Record<CueId, CueInfo>) },
    ...(rest as Partial<ShowView>),
  };
}

export function runtime(extra: Partial<RuntimeState> = {}): RuntimeState {
  return {
    playhead: null,
    active: [],
    waiting: [],
    fading: [],
    gaps: [],
    playhead_armed: false,
    go_rejected: 0,
    any_paused: false,
    repeat: null,
    following: [],
    imports: [],
    stopwatches: [],
    ...extra,
  };
}

/** A running sound cue's state. */
export function active(
  cue: CueId,
  extra: Partial<RuntimeState['active'][number]> = {},
): RuntimeState['active'][number] {
  return {
    cue,
    elapsed: 10,
    remaining: 50,
    progress: 1 / 6,
    level_db: 0,
    pan: 0,
    rate: 100,
    transpose: 0,
    looping: false,
    item: null,
    has_next: false,
    pass: null,
    loop_gap: null,
    paused: false,
    loading: false,
    ...extra,
  };
}
