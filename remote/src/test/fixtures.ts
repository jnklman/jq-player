// Builders for the data the backend sends (`api.ts` types), with plain defaults; a test sets only what it is about.

import type {
  Chord,
  ControlKind,
  Cue,
  CueId,
  CueInfo,
  GroupCue,
  LiveCue,
  LocalSettings,
  PlaylistCue,
  RuntimeState,
  Show,
  ShowView,
  SoundCue,
  TimecodeCue,
} from '$lib/api';

type Partial2<T> = { [K in keyof T]?: T[K] extends object ? Partial<T[K]> | T[K] : T[K] };

const base = (id: CueId) => ({
  id,
  number: '',
  title: id,
  script_ref: '',
  notes: '',
  color: null,
  disarmed: false,
  follow: { active: false, when: { at: 'end' as const } },
});

export function sound(id: CueId, extra: Partial<SoundCue> = {}): SoundCue {
  return {
    ...base(id),
    type: 'sound',
    placeholder: false,
    start: 0,
    end: null,
    loop: 0,
    vamps: [],
    fade_in: 0,
    fade_out: 0,
    end_fade: false,
    rate: 100,
    transpose: 0,
    ...extra,
  };
}

export function live(id: CueId, extra: Partial<LiveCue> = {}): LiveCue {
  return { ...base(id), type: 'live', duration: null, fade_in: 0, fade_out: 0, ...extra };
}

export function timecode(id: CueId, extra: Partial<TimecodeCue> = {}): TimecodeCue {
  return { ...base(id), type: 'timecode', start: '01:00:00:00', duration: null, ...extra };
}

export function playlist(id: CueId, items: number, extra: Partial<PlaylistCue> = {}): PlaylistCue {
  return {
    ...base(id),
    type: 'playlist',
    items,
    fade_in: 0,
    loop: false,
    rate: 100,
    transpose: 0,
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
    volume: { targets: 'previous', action: 'fade_to', volume_db: -10, keep_level: false, sends: [], duration: 3 },
    pan: { targets: 'previous', pan: 0, relative: false, duration: 0 },
    rate: { targets: 'previous', rate: 100, transpose: null, relative: false, duration: 0 },
    effect: { targets: 'previous', effects: [], duration: 0 },
    position: { targets: 'previous', to: { kind: 'absolute', secs: 0 } },
    exit_loop: { targets: 'previous', mode: 'loop_end', level: 'innermost' },
    reset: { targets: 'previous', duration: 0 },
    stopwatch: { stopwatch: null, action: 'start' },
  };
  return { ...base(id), type: kind, ...fields[kind], ...extra } as Cue;
}

export function chord(code: string, mods: Partial<Chord> = {}): Chord {
  return { code, ctrl: false, shift: false, alt: false, label: code.replace(/^Key/, '').toLowerCase(), ...mods };
}

export function settings(extra: Partial<LocalSettings> = {}): LocalSettings {
  return {
    fade_all: 2,
    jump_back: 5,
    jump_forward: 5,
    jump_end: 10,
    end_warning: 10,
    go_resets_at_end: false,
    escape: 'stop_all',
    keys: [{ chord: chord('Space', { label: ' ' }), action: 'go' }],
    ...extra,
  };
}

export function info(extra: Partial<CueInfo> = {}): CueInfo {
  return {
    file_duration: 60,
    duration: 60,
    missing: false,
    probing: false,
    importing: false,
    warning: false,
    target_missing: false,
    ...extra,
  };
}

export function show(cues: Cue[], extra: Partial<Show> = {}): Show {
  return {
    busses: [
      { id: 'main', name: 'Main' },
      { id: 'monitor', name: 'Monitor' },
    ],
    level_limits: { max_db: 6, min_db: -60 },
    devices: [],
    stopwatches: [],
    cues,
    board: [],
    triggered: [],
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
    following: [],
    imports: [],
    preview_busy: false,
    page: null,
    standby: null,
    computer: null,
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
    fading_out: null,
    dry: false,
    ...extra,
  };
}
