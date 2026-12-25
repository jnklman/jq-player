// What the remote page and the program's remote server exchange. The backend owns all show state; the page renders
// what it receives and sends commands. Commands and events go over the page's WebSocket (`lib/transport.ts`,
// `socket.ts`); the server lets only `get_show`, `get_language`, `action`, `stopwatch`, `hold_cue`,
// `set_own_keys`, `set_own_board` and `local_preview` through, by the device's role (`crates/jq-backend/src/remote/protocol.rs`), and sends `show`,
// `state`, `language_changed` and `preview_progress`.
//
// Show and state mirror crates/jq-backend/src/remote/view.rs, which sends nothing but what stands here: a field the page
// needs besides is added there, here and in that file's tests. No paths, file names or device names reach the page.

import { invoke, listen, type UnlistenFn } from './transport';

export type CueId = string;
export type PageId = string;
export type ButtonId = string;

/** Whether the next cue (its next sibling) starts by itself, and when. `when` is kept while not `active`. */
export interface Follow {
  active: boolean;
  when: FollowWhen;
}

/**
 * When the next cue starts. Offer only what suits the cue type; the backend reads a point that does not suit as
 * the nearest one that does (after_fade_in without a fade-in = start; end of an instant cue = start;
 * before_fade_out without an end fade = end). Instant cues: osc, midi, goto, start_stop, pause, position,
 * exit_loop, stopwatch.
 * - start: together with this cue (all types)
 * - after: `secs` after its start, also past its end (post-wait; all types)
 * - after_fade_in: once the fade-in is done (sound; playlist: the first item's)
 * - end: once it has ended (sound, playlist: last item, group: nothing inside runs any more, wait, volume, pan,
 *   reset)
 * - before_fade_out: when the end fade begins (sound with end_fade and a fade-out time)
 * - before_end: `secs` before the end (sound, playlist: last item, wait, volume, pan, reset); at the start if
 *   shorter
 * - after_end: `secs` after the end (as `end`); of an instant cue as `after`
 * - loop_exit: when the target actually leaves its loop (exit_loop only): the first target to do so (`of` null) or
 *   the sound cue `of` inside the target (offer sound cues with vamps or an endless loop). Nothing running to
 *   leave = at once.
 */
export type FollowWhen =
  | { at: 'start' }
  | { at: 'after'; secs: number }
  | { at: 'after_fade_in' }
  | { at: 'end' }
  | { at: 'before_fade_out' }
  | { at: 'before_end'; secs: number }
  | { at: 'after_end'; secs: number }
  | { at: 'loop_exit'; of: CueId | null };

/** Passes through start–end: 0 (and 1) = off, n ≥ 2 = n passes, "forever" = until stopped or left by an exit. */
export type LoopMode = number | 'forever';

interface CueBase {
  id: CueId;
  number: string;
  title: string;
  script_ref: string;
  notes: string;
  color: string | null;
  follow: Follow;
}

/** How a loop is left (loop exit cue, second trigger). innermost: the next loop/vamp not left yet; all: all at once. */
export interface ExitLoop {
  mode: ExitMode;
  level: 'innermost' | 'all';
}

export interface SoundFields extends SpeedFields {
  type: 'sound';
  /** Without a file yet: a GO plays nothing and its chain goes on as if it had ended at once. Not `missing`, no
   * `file_duration`. */
  placeholder: boolean;
  start: number;
  end: number | null;
  /** Ignored while the cue has vamps. */
  loop: LoopMode;
  /** Regions (seconds in the file) repeated until a loop exit cue releases them, in order. */
  vamps: Vamp[];
  fade_in: number;
  fade_out: number;
  end_fade: boolean;
}

/** Plays what comes in from outside (a microphone, another program). It has nothing of a file: no positions, no rate. */
export interface LiveFields {
  type: 'live';
  /** Seconds; null: until it is stopped. */
  duration: number | null;
  fade_in: number;
  /** Seconds of the fade before its end; 0 without one. */
  fade_out: number;
}

/** How fast and at what pitch a sound or playlist cue plays. Start, end, vamps and position cues stay in file time;
 * fades, "n s before the end" and remaining times are real time at the rate. */
export interface SpeedFields {
  /** Percent of the original speed. */
  rate: number;
  /** Semitones up or down, fractions allowed. */
  transpose: number;
}

export interface Vamp {
  start: number;
  end: number;
}

/**
 * What a control cue acts on: cue ids (a group: everything in it), "all" running cues, the nearest previous sibling
 * that can receive changes (a sound, playlist, or group containing one), every running cue that goes to one bus, or
 * (a volume cue that fades to a level or by a step) the fader of a bus itself.
 * "all" means all, also the control cue's own group. A start cue starts only chosen cues (or the previous target);
 * "all" and a bus start nothing.
 */
export type Targets = CueId[] | 'all' | 'previous' | { bus: string } | { bus_fader: string };

/** The control cue types (`add_control`, `set_cue_type`). */
export type ControlKind =
  'start_stop' | 'pause' | 'volume' | 'pan' | 'rate' | 'position' | 'exit_loop' | 'reset' | 'stopwatch';

export type VolumeAction = 'fade_to' | 'fade_by' | 'fade_out';

/** Fades its targets to a level, by a step, or out and stops them; to a level or by a step also how loud they go to
 * single busses. */
export interface VolumeFields {
  type: 'volume';
  targets: Targets;
  action: VolumeAction;
  /** Target level for "fade_to" (null: silence), the step for "fade_by". */
  volume_db: number | null;
  /** The targets' own level stays as it is, only `sends` are faded (`volume_db` is null then). */
  keep_level: boolean;
  /** The busses it fades its targets' level to, each to `level_db` ("fade_to") or by it ("fade_by"). */
  sends: { bus: string; level_db: number }[];
  /** null = the target cue's own fade-out time; for the fader of a bus: at once. */
  duration: number | null;
}

/** Starts its targets (not running: with pre-wait and chain, playhead untouched; paused: resumes them; running:
 * plays on with a warning, no second trigger) or stops them at once with what they would still start. */
export interface StartStopFields {
  type: 'start_stop';
  targets: Targets;
  action: 'start' | 'stop';
  /** Start: sound cues play from here (seconds in the file, within start–end) instead of their start. */
  from?: number | null;
}

/** toggle: pauses all targets if anything of them still plays, else resumes them. */
export interface PauseFields {
  type: 'pause';
  targets: Targets;
  action: 'pause' | 'resume' | 'toggle';
}

/** Moves the balance of its targets over `duration` (0 = at once, smoothed); pausing it holds the move. The next
 * playlist item keeps the pan. */
export interface PanFields {
  type: 'pan';
  targets: Targets;
  /** −1 (left) … +1 (right). */
  pan: number;
  /** `pan` is a step from where each target is. */
  relative: boolean;
  duration: number;
}

/** Moves rate and transposition of its targets over `duration` (0 = at once, smoothed); pausing it holds the move. */
export interface RateFields {
  type: 'rate';
  targets: Targets;
  /** Percent; null leaves the rate as it is. Default 100. */
  rate: number | null;
  /** Semitones; null leaves the transposition as it is. Default null. */
  transpose: number | null;
  /** Both are steps from where each target is, `rate` in points. */
  relative: boolean;
  duration: number;
}

/**
 * absolute: seconds in the file (like marks); relative: ahead (negative: back) of the current position; mark: the
 * cue's mark number `index` (from 1); next_mark / previous_mark from the current position (within 0.5 s after a
 * mark, previous goes to the one before). Clamped to start–end. A playlist takes only relative (in its item).
 */
export type PositionTo =
  | { kind: 'absolute'; secs: number }
  | { kind: 'relative'; secs: number }
  | { kind: 'mark'; index: number }
  | { kind: 'next_mark' }
  | { kind: 'previous_mark' };

/** Jumps within running targets; a paused one stays paused, one not running is left alone. A jump back before a
 * vamp left already holds there again. */
export interface PositionFields {
  type: 'position';
  targets: Targets;
  to: PositionTo;
}

/** Brings level, pan, rate and transposition of its targets back to their cues' own (fade_to, pan and rate cues
 * undone) over `duration`; cues fading out to a stop are left alone. */
export interface ResetFields {
  type: 'reset';
  targets: Targets;
  duration: number;
}

/** A named stopwatch of the show (e.g. performance time, interval). Its time runs for the session only; STOP ALL,
 * FADE ALL, panic and PAUSE ALL leave it running. */
export interface Stopwatch {
  id: string;
  name: string;
  /** Seconds a countdown starts from (> 0, at most 100 h); it runs on past 0 into overtime (`remaining` negative).
   * Absent = counts up. */
  countdown?: number;
}

/** start: runs on from its time; stop: stands still; reset: to 0, standing; restart: from 0, running. */
export type StopwatchAction = 'start' | 'stop' | 'reset' | 'restart';

export interface StopwatchFields {
  type: 'stopwatch';
  /** Id of a show stopwatch; null = not set. */
  stopwatch: string | null;
  action: StopwatchAction;
}

/** loop_end: finish the pass; next_mark: at the next mark; immediate: 50 ms crossfade now. */
export type ExitMode = 'loop_end' | 'next_mark' | 'immediate';

export interface OscFields {
  type: 'osc';
  /** Id of a show device; null = not set. */
  device: string | null;
  /** Of its first message, e.g. "/pb/1/go"; null without one. */
  address: string | null;
}

export type MscCommand = 'go' | 'stop' | 'resume';

/** Channels are 0-based (shown as 1–16), values 0–127. */
export type MidiMessage =
  | { kind: 'program_change'; channel: number; program: number }
  | { kind: 'control_change'; channel: number; controller: number; value: number }
  | { kind: 'note_on'; channel: number; note: number }
  | { kind: 'note_off'; channel: number; note: number }
  /** MIDI Show Control; cue "" = the receiver's next cue. */
  | { kind: 'msc'; command: MscCommand; cue: string };

export interface MidiFields {
  type: 'midi';
  messages: MidiMessage[];
}

/** Several files one after the other as one cue (walk-in, interval); rate and pitch apply to every item. */
export interface PlaylistFields extends SpeedFields {
  type: 'playlist';
  /** How many. */
  items: number;
  fade_in: number;
  /** Starts over after the last item. */
  loop: boolean;
}

/** all: every cue starts on the group's GO (their follow settings do not apply);
 * sequence: the first starts, the others follow by their follow settings. */
export type GroupMode = 'all' | 'sequence';

/** Cues that run as one. Its follow point "end" waits until all are done. */
export interface GroupFields {
  type: 'group';
  mode: GroupMode;
  cues: Cue[];
}

/** Network target of OSC cues. */
export interface NetDevice {
  id: string;
  name: string;
}

/** Leaves the loop or vamp of running targets (each one releases the next vamp); none running = no-op. */
export interface ExitLoopFields extends ExitLoop {
  type: 'exit_loop';
  targets: Targets;
}

/** A scene marker: a heading in the main list (act, scene) to structure it; playback passes over it. */
export interface SceneFields {
  type: 'scene';
}

export interface WaitFields {
  type: 'wait';
  /** Seconds; with the follow point "end" the next cue starts afterwards. */
  duration: number;
}

/** Jumps in the list: selects (start false) or starts its target like a GO on it, the playhead going past the
 * target's chain. Only top-level cues (a group as a whole) are targets; a deleted one stays set. */
export interface GoToFields {
  type: 'goto';
  target: CueId | null;
  start: boolean;
}

export type SoundCue = CueBase & SoundFields;
export type LiveCue = CueBase & LiveFields;
export type VolumeCue = CueBase & VolumeFields;
export type ExitLoopCue = CueBase & ExitLoopFields;
export type StartStopCue = CueBase & StartStopFields;
export type PauseCue = CueBase & PauseFields;
export type PanCue = CueBase & PanFields;
export type RateCue = CueBase & RateFields;
export type PositionCue = CueBase & PositionFields;
export type ResetCue = CueBase & ResetFields;
export type StopwatchCue = CueBase & StopwatchFields;
export type WaitCue = CueBase & WaitFields;
export type OscCue = CueBase & OscFields;
export type MidiCue = CueBase & MidiFields;
export type PlaylistCue = CueBase & PlaylistFields;
export type GroupCue = CueBase & GroupFields;
export type GoToCue = CueBase & GoToFields;
export type SceneCue = CueBase & SceneFields;
export type Cue =
  | SoundCue
  | LiveCue
  | VolumeCue
  | ExitLoopCue
  | StartStopCue
  | PauseCue
  | PanCue
  | RateCue
  | PositionCue
  | ResetCue
  | StopwatchCue
  | WaitCue
  | OscCue
  | MidiCue
  | PlaylistCue
  | GroupCue
  | GoToCue
  | SceneCue;
/** Cues with `targets`. */
export type ControlCue = VolumeCue | ExitLoopCue | StartStopCue | PauseCue | PanCue | RateCue | PositionCue | ResetCue;

export interface Show {
  busses: Bus[];
  level_limits: LevelLimits;
  devices: NetDevice[];
  stopwatches: Stopwatch[];
  cues: Cue[];
  /** The soundboard's pages with the cues their buttons have of their own, in no order; pages without any are left out. */
  board: BoardPage[];
  /** The soundboard's buttons: only for a device that operates, and only if there is one. */
  soundboard?: Soundboard;
}

export interface Soundboard {
  /** The show's id, by which the device's own arrangement is kept (`OwnBoard`). */
  show: string;
  /** All pages, also empty ones. */
  pages: ButtonPage[];
}

export interface ButtonPage {
  id: PageId;
  name: string;
  color: string | null;
  columns: number;
  rows: number;
  /** In no order. */
  buttons: SoundboardButton[];
}

/** A place on a page's grid, from 0. */
export interface BoardCell {
  column: number;
  row: number;
}

export type SoundboardButton = BoardCell & {
  id: ButtonId;
  /** Instead of the cue's title and color, or the action's name. */
  label: string | null;
  color: string | null;
} & ButtonDoes;

/** What a button does: starts a cue of its own or one of the list (`link`; it may be deleted), or an action. */
export type ButtonDoes = { cue: CueId } | { link: CueId } | { action: BoardAction };

/** The plain ones are `Action`s of the same name, but for the pages': a device turns its own. `open_page`: the page may
 * be deleted. `load_at`: loads a cue of the list as if its GO had been `secs` ago, held paused until its next GO, or
 * with `start` plays it from there at once (a start point for rehearsals); the cue may be deleted. */
export type BoardAction =
  | 'go'
  | 'oops'
  | 'fade_all'
  | 'toggle_pause_all'
  | 'stop_all'
  | 'panic'
  | 'reset_show'
  | 'playhead_next'
  | 'playhead_prev'
  | 'scene_next'
  | 'scene_prev'
  | 'playhead_to_running'
  | 'fade_board'
  | 'stop_board'
  | 'page_next'
  | 'page_prev'
  | { open_page: PageId }
  | { load_at: { cue: CueId; secs: number; start: boolean } };

/** Where this device has the buttons it moved, by page, in the show with the id `show`. */
export interface OwnBoard {
  show: string;
  pages: Record<PageId, Record<ButtonId, BoardCell>>;
}

export interface BoardPage {
  name: string;
  cues: Cue[];
}

/**
 * Loudest level a cue plays at (volume plus normalization, also fade targets), and the level at or below which a
 * volume is silence; dB. Default +6 / −60.
 */
export interface LevelLimits {
  max_db: number;
  min_db: number;
}

/** What cues are mixed on. */
export interface Bus {
  id: string;
  name: string;
}

/** Those of the host's settings the page goes by. */
export interface LocalSettings {
  /** FADE ALL time in seconds. */
  fade_all: number;
  /** Rehearsal jump steps and the "jump to end" lead time in seconds (> 0 each). */
  jump_back: number;
  jump_forward: number;
  jump_end: number;
  /** Seconds before its end from which a running cue shows the warning colour (≥ 0; 0 = never). */
  end_warning: number;
  /** What Esc does while a dialog, menu or list is open. */
  escape: EscapeMode;
  /** The host's shortcuts for the actions the page carries out (`REMOTE_ACTIONS` in `src/keys.ts`). Esc is always
   * panic (fixed); keys bound to `panic` come on top of it. */
  keys: KeyBinding[];
}

/** A cue's preview for a remote device, rendered as it is played (`localPreview`). */
export interface LocalPreview {
  id: string;
  /** Of the WAV, on the remote server (`/media/<id>.wav`); the device's cookie goes along. */
  url: string;
  /** Seconds. */
  duration: number;
}

/** How far a remote device's preview is rendered (`preview_progress`, every second of sound and at the end). The
 * player can only move to what is rendered: a request past it waits. */
export interface PreviewProgress {
  /** Of the preview (`LocalPreview.id`). */
  id: string;
  /** Seconds from the start. */
  rendered: number;
  done: boolean;
  /** It stopped with an error; the rest never comes. */
  failed: boolean;
}

/** Esc while a dialog, menu or list is open: panics and leaves it open (`stop_all`) or only closes it (`close_first`). */
export type EscapeMode = 'stop_all' | 'close_first';

/** A key by its physical position (`KeyboardEvent.code`) and modifiers; Cmd counts as Ctrl. `label` is the key's text
 * when recorded (`KeyboardEvent.key`), shown where the current layout cannot be asked. Compared without the label. */
export interface Chord {
  code: string;
  ctrl: boolean;
  shift: boolean;
  alt: boolean;
  label: string;
}

/**
 * Global actions for keys and MIDI. The ones from `preview` on work on the selected cues: keys only (the UI sends the
 * matching `Action` with the selection). `focus_goto` and `load_at_cue` are the UI's own (keys only, too): they
 * focus the "Go to" field or ask for a time, and send nothing.
 */
export type ControlAction =
  | 'go'
  | 'stop_all'
  | 'panic'
  | 'oops'
  | 'reset_show'
  | 'fade_all'
  | 'pause_all'
  | 'resume_all'
  | 'toggle_pause_all'
  | 'playhead_next'
  | 'playhead_prev'
  | 'scene_next'
  | 'scene_prev'
  | 'playhead_to_running'
  | 'page_next'
  | 'page_prev'
  | 'stop_preview'
  | 'preview'
  | 'toggle_pause_cue'
  | 'stop_cue'
  | 'fade_cue'
  | 'restart_cue'
  | 'exit_loop_cue'
  | 'next_item'
  | 'keep_cue'
  | 'cancel_follow_cue'
  | 'jump_back'
  | 'jump_forward'
  | 'jump_end'
  | 'volume_up'
  | 'volume_down'
  | 'pan_left'
  | 'pan_right'
  | 'rate_up'
  | 'rate_down'
  | 'focus_goto'
  | 'load_at_cue';

export interface KeyBinding {
  chord: Chord;
  action: ControlAction;
}

/**
 * A device name (and description) the program gives itself: the silent output that stands in when no device opens,
 * and PipeWire's default output. `deviceName` (lib/format.ts) words them; any other is the system's.
 */
export const SILENT_DEVICE = '@silent';
export const DEFAULT_DEVICE = '@default';

export interface CueInfo {
  /** Seconds a sound cue's time line lasts (its parts end to end, else its file), which its start, end and vamps
   * count in. */
  file_duration: number | null;
  /** Including loops, real time at the cue's rate; null if unknown or endless. */
  duration: number | null;
  missing: boolean;
  /** The file's length is still being read in the background; `file_duration` and `duration` follow. */
  probing: boolean;
  /** The file is still being copied into the media folder (a sound cue's progress: `RuntimeState.imports`); not
   * `missing` meanwhile, it plays once done. */
  importing: boolean;
  /** Something keeps the cue from playing as set (a missing or unreadable file, times that do not fit it, a level beyond
   * the limits, a trigger that never fires, …); what it is, the program on the host says. */
  warning: boolean;
  /** Go-to cue: its target was deleted or moved into a group. Control cue: no target left (all deleted).
   * Stopwatch cue: its stopwatch was removed. Loop exit cue: its loop_exit `of` is no longer in its target (it then
   * waits for the first exit). */
  target_missing: boolean;
}

/** A setting a number is checked for. */
export type CheckedSetting =
  'fade_all' | 'end_warning' | 'panic_fade' | 'go_lockout' | 'volume_step' | 'pan_step' | 'rate_step';

/**
 * Why a command failed (a command's rejection; `lib/errors.ts` words it), or a `Detail` of one. `error` fields that are
 * `string` hold a system's text, `path` only a file's name (the server leaves out its folder).
 */
export type CommandError =
  // The app and its show thread
  | { kind: 'no_show' }
  | { kind: 'no_reply' }
  | { kind: 'thread_ended' }
  | { kind: 'writer_panicked' }
  | { kind: 'peak_cache_not_cleared'; error: string }
  | { kind: 'media_dir_not_found'; path: string }
  // Cue libraries
  | { kind: 'library_file'; path: string; error: LibraryError }
  | { kind: 'library_io'; path: string; error: string }
  | { kind: 'no_library_folder' }
  | { kind: 'library_not_found' }
  | { kind: 'preset_not_found' }
  | { kind: 'library_built_in' }
  | { kind: 'preset'; error: LibraryError }
  | { kind: 'not_from_preset' }
  | { kind: 'library_not_own' }
  // Editing and the show's folders
  | { kind: 'show_mode_locked' }
  | { kind: 'media_dir_busy_cue' }
  | { kind: 'media_dir_busy_files' }
  | { kind: 'decide_recovery' }
  | { kind: 'media_dir_unreachable'; error: string }
  | { kind: 'not_a_folder'; path: string }
  | { kind: 'show_dir_unreachable'; error: string }
  | { kind: 'media_dir_not_storable'; path: string }
  | { kind: 'media_dir_has_show' }
  | { kind: 'name_empty' }
  | { kind: 'save_as_busy_cue' }
  | { kind: 'save_as_busy_files' }
  | { kind: 'save_as_changed' }
  | { kind: 'media_not_copied'; error: Detail }
  | { kind: 'convert_control_only' }
  | { kind: 'countdown_range'; name: string }
  | { kind: 'stopwatch_id'; id: string }
  | { kind: 'stopwatch_name' }
  | { kind: 'device_id'; id: string }
  | { kind: 'device_address'; name: string }
  | { kind: 'playlist_not_found' }
  | { kind: 'item_not_found' }
  | { kind: 'sound_not_found' }
  | { kind: 'file_unused' }
  | { kind: 'loudness_range'; min: number; max: number }
  | { kind: 'search_running' }
  | { kind: 'invalid_file_name' }
  | { kind: 'no_group_in_group' }
  | { kind: 'group_not_found' }
  | { kind: 'bus_id'; id: string }
  | { kind: 'bus_name' }
  | { kind: 'bus_not_found' }
  | { kind: 'main_bus' }
  | { kind: 'too_many_busses'; max: number }
  | { kind: 'bus_level'; bus: string; min: number; max: number }
  | { kind: 'bus_in_use'; bus: string; cue: CueName }
  | { kind: 'input_id'; id: string }
  | { kind: 'input_name' }
  | { kind: 'too_many_inputs'; max: number }
  | { kind: 'input_in_use'; input: string; cue: CueName }
  | { kind: 'level_limits'; min: number; max: number }
  | { kind: 'level_gap' }
  | { kind: 'next_item_playlist_only' }
  | { kind: 'scene_main_only' }
  | { kind: 'goto_top_level' }
  | { kind: 'others_fade'; max: number }
  | { kind: 'others_duck' }
  | { kind: 'others_key' }
  | { kind: 'hotkey_main_only' }
  // The soundboard
  | { kind: 'not_on_board' }
  | { kind: 'board_full'; free: number; wanted: number }
  | { kind: 'button_not_found' }
  | { kind: 'page_not_found' }
  | { kind: 'hotkey_fixed'; key: Chord }
  | { kind: 'hotkey_global'; key: Chord; action: ControlAction }
  | { kind: 'midi_main_only' }
  | { kind: 'midi_global'; action: ControlAction }
  | { kind: 'no_midi_input' }
  | { kind: 'keyboard_only'; action: ControlAction }
  // Settings
  | { kind: 'setting_negative'; setting: CheckedSetting }
  | { kind: 'setting_positive'; setting: CheckedSetting }
  | { kind: 'jump_times' }
  | { kind: 'keep_alive_level'; min: number; max: number }
  | { kind: 'preload_memory'; min: number; max: number }
  | { kind: 'msc_device' }
  | { kind: 'buffer_size'; min: number; max: number }
  | { kind: 'osc_port' }
  | { kind: 'osc_sender'; entry: string }
  | { kind: 'remote_port' }
  | { kind: 'channels_from_one' }
  | { kind: 'route_level'; min: number; max: number }
  | { kind: 'min_channels' }
  | { kind: 'input_channels'; input: string }
  | { kind: 'input_gain'; input: string; min: number; max: number }
  | { kind: 'input_program'; input: string }
  | { kind: 'settings_show_mode_locked' }
  | { kind: 'audio_device_busy' }
  | { kind: 'device_too_few_channels'; name: string; max: number; channels: number }
  /** A bus (its name; `null`: the preview) on channels the device `name` lacks: it is set to (`set`) or has `limit`. */
  | {
      kind: 'channels_missing';
      bus: string | null;
      /** From 1. */
      missing: number[];
      name: string;
      limit: number;
      set: boolean;
    }
  // Web remote
  /** The device's role does not allow the call, or no device may make it. */
  | { kind: 'remote_not_allowed' }
  | { kind: 'remote_bad_call'; error: string }
  | { kind: 'remote_crashed' }
  | { kind: 'remote_too_many_requests' }
  | { kind: 'remote_name_missing' }
  | { kind: 'remote_bad_role' }
  | { kind: 'remote_unknown_client' }
  /** Previews only while no cue runs (the host's remote setting `preview_idle_only`). */
  | { kind: 'remote_preview_busy' }
  | { kind: 'remote_preview_slow' }
  /** A device's own keys are only for the actions of the whole show. */
  | { kind: 'remote_key_action'; action: ControlAction }
  | { kind: 'preview_not_sound' }
  | { kind: 'preview_placeholder' }
  // Updates
  | { kind: 'update_check_failed'; error: Detail }
  | { kind: 'update_install_failed'; error: Detail }
  | { kind: 'update_busy' }
  | { kind: 'update_locked' }
  | { kind: 'update_unsaved' }
  | { kind: 'update_none_pending' }
  | { kind: 'update_writes_pending' }
  | { kind: 'update_portable' }
  | { kind: 'update_not_bundled' }
  // Show edits and show files
  | { kind: 'cue_not_found' }
  | { kind: 'link_needs_two' }
  | { kind: 'link_not_groups' }
  | { kind: 'link_same_type' }
  | { kind: 'nothing_selected' }
  | { kind: 'group_main_only' }
  | { kind: 'group_not_scenes' }
  | { kind: 'group_not_nested' }
  | { kind: 'file_io'; path: string; error: string }
  | { kind: 'file_invalid'; path: string; error: string }
  | { kind: 'file_wrong_format'; path: string; found: string }
  | { kind: 'file_too_new'; path: string; found: number; current: number }
  | { kind: 'original_not_kept'; path: string; error: string }
  | { kind: 'invalid_name'; name: string }
  | { kind: 'exists'; path: string }
  // Key bindings
  | { kind: 'key_missing'; action: ControlAction }
  | { kind: 'key_fixed'; key: Chord }
  | { kind: 'key_taken'; key: Chord; action: ControlAction }
  | { kind: 'too_many_keys'; action: ControlAction; max: number }
  | LayerMessage;

/** What the backend's layers (audio, engine, media files, MIDI, OSC, playback) say, worded by `lib/errors.ts`. */
export type LayerMessage =
  // Audio devices
  | { kind: 'audio_host_unavailable'; name: string; available: string }
  | { kind: 'audio_no_default_device' }
  | { kind: 'audio_device_not_found'; name: string }
  | { kind: 'audio_unsupported_format'; format: string }
  | { kind: 'audio_cpal'; error: string }
  | { kind: 'audio_stopped' }
  | { kind: 'audio_channels' }
  | { kind: 'audio_xruns'; count: number }
  | { kind: 'audio_device_gone' }
  | { kind: 'audio_stream_invalidated' }
  | { kind: 'audio_host_lost' }
  | { kind: 'audio_default_changed' }
  | { kind: 'audio_no_data' }
  | { kind: 'audio_lost_recovering'; reason: Detail }
  | { kind: 'audio_lost_last_attempt'; reason: Detail; error: Detail }
  | { kind: 'audio_no_default_input' }
  | { kind: 'audio_input_not_found'; name: string }
  | { kind: 'audio_input_denied' }
  | { kind: 'audio_input_channel'; channel: number; channels: number }
  | { kind: 'audio_asio_inputs_closed' }
  | { kind: 'audio_asio_other_driver'; name: string }
  | { kind: 'audio_asio_output_down' }
  | { kind: 'audio_no_program_capture' }
  | { kind: 'audio_program_capture_too_old' }
  | { kind: 'audio_program_not_running'; name: string }
  | { kind: 'audio_program_own' }
  | { kind: 'audio_program_parent'; name: string }
  | { kind: 'audio_program_capture'; error: string }
  // Audio engine
  | { kind: 'engine_queue_full' }
  | { kind: 'engine_sample_rate_mismatch'; buffer: number; engine: number }
  | {
      kind: 'engine_invalid_region';
      problem: 'start_after_end' | 'loop_backwards' | 'loop_past_end' | 'loops_unordered' | 'marks_unsorted';
    }
  | { kind: 'engine_output_channel'; first: number; second: number; channels: number }
  // Media files
  | { kind: 'media_file'; path: string; reason: Detail }
  | { kind: 'media_no_audio_track' }
  | { kind: 'media_unsupported_codec'; codec: string }
  | { kind: 'media_midi' }
  | { kind: 'media_resample_failed'; message: string }
  | { kind: 'media_cancelled' }
  | { kind: 'media_read_error'; error: string }
  | { kind: 'media_unsupported' }
  | { kind: 'media_corrupt' }
  | { kind: 'media_seek_failed' }
  | { kind: 'media_too_large' }
  | { kind: 'media_decode_error' }
  | { kind: 'copy_no_file_name' }
  | { kind: 'copy_cancelled' }
  | { kind: 'outside_media' }
  // MIDI
  | { kind: 'midi_unavailable'; error: string }
  | { kind: 'midi_no_input'; name: string }
  | { kind: 'midi_input_error'; name: string; error: string }
  | { kind: 'midi_no_output'; name: string }
  | { kind: 'midi_output_error'; name: string; error: string }
  | { kind: 'midi_output_hangs'; name: string }
  | { kind: 'midi_msc_no_cue'; number: string }
  | {
      kind: 'midi_out_of_range';
      what: 'program' | 'controller' | 'value' | 'note' | 'velocity' | 'msc_device';
      value: number;
    }
  | { kind: 'midi_bad_channel'; channel: number }
  | { kind: 'midi_msc_cue_digits'; text: string }
  // OSC
  | { kind: 'osc_sender_stopped'; target: string }
  | { kind: 'osc_address_not_found'; target: string }
  | { kind: 'osc_address_slash'; address: string }
  | { kind: 'osc_encode_failed'; error: string }
  // Playback
  | { kind: 'runner_still_copying' }
  | { kind: 'runner_file_not_loadable'; error: Detail }
  | { kind: 'runner_no_osc_device' }
  | { kind: 'runner_osc_device_missing'; device: string }
  /** The device (by name) has no address yet (added by a library preset). */
  | { kind: 'runner_osc_no_address'; device: string }
  | { kind: 'runner_osc_unavailable' }
  | { kind: 'runner_no_midi_output' };

/** What the UI words (`errorText`): a message of a kind, or a system's text shown as it is. */
export type Detail = string | CommandError;

/**
 * Number of a show view, counted up by the backend for every view it sends (from 1, across shows, until the program
 * ends); a higher one is newer. A command's reply and its `show` event can arrive in either order.
 */
export type Revision = number;

/** The `show` event and `getShow`'s answer. `getShow` builds the view when asked and reports the revision of the
 * last `show` event; of a view and an event with the same revision either will do, an older one is stale. */
export interface ShowEvent {
  revision: Revision;
  /** null: no show open. */
  view: ShowView | null;
}

export interface ShowView {
  name: string;
  show: Show;
  settings: LocalSettings;
  /** Sound, playlist and group cues have an entry, others only with `target_missing` or `repeat_blocked`. */
  cue_info: Record<CueId, CueInfo>;
}

export interface ActiveState {
  cue: CueId;
  elapsed: number;
  /** Until a fade-out under way or the cue's own end is over, whichever comes first; null for endless loops. */
  remaining: number | null;
  /** Position within start–end, 0…1; stands at 1 for a live cue without a duration. */
  progress: number;
  level_db: number | null;
  /** Balance as it plays now (−1 … +1), also while a pan cue moves it. */
  pan: number;
  /** Rate as it plays now, percent (100 = original), also while a rate cue moves it. */
  rate: number;
  /** Transposition as it plays now, semitones (beyond what the rate does to the pitch). */
  transpose: number;
  looping: boolean;
  /** Item of a playlist cue. */
  item: ItemState | null;
  /** A playlist item another one follows (and not already fading out to it, unless paused): `next_item` goes on. */
  has_next: boolean;
  /** Pass (from 1) through the loop or vamp playback is in; `count` null = until left or stopped; `vamp`: its
   * number (from 1), null for a loop over the whole range. Null between vamps and without loops. */
  pass: PassState | null;
  /** In the silence between two passes of a loop with a delay (`loop_gap` > 0): `progress` stands at 1 then, and
   * `pass` is still the pass before. Null otherwise. */
  loop_gap: LoopGapState | null;
  /** Held by a pause; elapsed and remaining stand still. */
  paused: boolean;
  /** Waits (at most 2 s) for its streamed file's start to be read, instead of playing silence; elapsed stays 0. */
  loading: boolean;
  /** A fade-out under way that ends the cue ('stop') or only the playlist's item ('next_item'), over when `remaining`
   * is; not the cue's own fade-out at its end. */
  fading_out: 'stop' | 'next_item' | null;
  /** A live cue that should be heard, but its input is not: missing, silent or without a signal. */
  dry: boolean;
}

/** A playlist item: `index` its position in the playing order (0-based, counted anew each pass). */
export interface ItemState {
  index: number;
  count: number;
}

export interface LoopGapState {
  /** Seconds until the next pass starts. */
  remaining: number;
  /** How much of the silence is over, 0…1. */
  progress: number;
}

export interface PassState {
  pass: number;
  count: number | null;
  vamp: number | null;
}

/** A playlist cue in the gap between two items: nothing of it plays, but it still runs. */
export interface GapState {
  cue: CueId;
  /** Seconds until `next` starts. */
  remaining: number;
  /** The item that starts then. */
  next: ItemState;
  paused: boolean;
}

export interface FadingState {
  cue: CueId;
  elapsed: number;
  remaining: number;
  /** 0…1. */
  progress: number;
  paused: boolean;
}

/** A cue waiting to start by a chain; only the next one of each chain. */
export interface FollowState {
  cue: CueId;
  /** Starts once this cue reaches its follow point. */
  after: CueId;
  /** First cue of the chain (the one its GO started); list the row under it. */
  root: CueId;
  /** `after` is paused; `remaining` stands. */
  paused: boolean;
  /** Seconds; null while unknown (open vamp, loop exit). */
  remaining: number | null;
}

export interface RuntimeState {
  playhead: CueId | null;
  active: ActiveState[];
  /** Cues in their pre-wait; `root`: first cue of their chain (the cue itself when its GO started it). */
  waiting: { cue: CueId; remaining: number; paused: boolean; root: CueId }[];
  /** Volume, pan, reset and wait cues in progress; not part of `active`. */
  fading: FadingState[];
  /** Playlist cues between two items; not part of `active`. */
  gaps: GapState[];
  playhead_armed: boolean;
  /** GOs dropped by the GO lockout so far; flash GO when it changes. */
  go_rejected: number;
  /** The soundboard page open in the program. */
  page: PageId | null;
  /** Something is paused; the PAUSE ALL toggle then resumes. */
  any_paused: boolean;
  following: FollowState[];
  /** Sound cues whose file is being copied into the media folder, 0…1. */
  imports: { cue: CueId; progress: number }[];
  /** `localPreview` is refused now: cues run and the host lets devices preview only while none does. */
  preview_busy: boolean;
  /** The show's stopwatches in its order, in whole seconds as shown (so the state changes only once a second while
   * one runs): `elapsed` since the last reset (rounded down), `remaining` a countdown's time left (rounded up, 0 for
   * the second it runs out, negative in overtime; null for one counting up). */
  stopwatches: { id: string; elapsed: number; remaining: number | null; running: boolean }[];
}

/** How an error names a cue (`cueName` in lib/format.ts builds the label). */
export type CueName = { number: string; title: string };

export type Action =
  | { action: 'go' }
  | { action: 'stop_all' }
  /** Esc: fades everything over the host's setting `panic_fade`; a second panic during the fade stops at once. */
  | { action: 'panic' }
  /** Takes back the last GO: fades out what it started over the panic time and puts the playhead back on its cue; a
   * second one during that fade stops at once. */
  | { action: 'oops' }
  /** Stops everything at once, puts the playhead on the first cue, resets the stopwatches and brings the busses back to
   * their saved levels, unmuted (the show's edits stay). */
  | { action: 'reset_show' }
  | { action: 'fade_all' }
  /** Fades out or stops what the soundboard's buttons play of their own. */
  | { action: 'fade_board' }
  | { action: 'stop_board' }
  | { action: 'playhead_next' }
  | { action: 'playhead_prev' }
  /** The playhead to the first cue of the next scene, or of this one (the one before if it is there already). */
  | { action: 'scene_next' }
  | { action: 'scene_prev' }
  /** The playhead to the first cue of the list that runs, is paused or waits to start. */
  | { action: 'playhead_to_running' }
  | { action: 'set_playhead'; cue: CueId }
  /** The playhead to a cue of the list, then GO, as one GO (the GO lockout refuses it as a whole). */
  | { action: 'go_cue'; cue: CueId }
  /** What a soundboard button's `load_at` does: the cue at a time in whole milliseconds after its GO. */
  | { action: 'load_at'; cue: [CueId, number] }
  /** A button's page that was deleted (the program says so); a device turns to the others itself. */
  | { action: 'open_page'; cue: PageId }
  | { action: 'start_at'; cue: [CueId, number] }
  /** Starts a cue (with its pre-wait) without moving the playhead, e.g. by hotkey. */
  | { action: 'start_cue'; cue: CueId }
  | { action: 'stop_cue'; cue: CueId }
  /** Fade-out with the cue's own time (FADE ALL time if 0), then stop. */
  | { action: 'fade_cue'; cue: CueId }
  /** Breaks off the cue's fade-out to a stop, whatever started it: it comes back to its level and plays on. */
  | { action: 'keep_cue'; cue: CueId }
  /** Rehearsal jumps in a running cue by `settings.jump_back` / `jump_forward` seconds. */
  | { action: 'jump_back'; cue: CueId }
  | { action: 'jump_forward'; cue: CueId }
  /** To `settings.jump_end` seconds before the end; vamps jumped over count as left. */
  | { action: 'jump_end'; cue: CueId }
  /** A playlist goes on to its next item: the one playing fades out with its fade-out time (at once without one),
   * then the gap runs; in the gap, the next item starts at once. Paused, the next item starts at once (no fade, no
   * gap) and stays paused at its start. Nothing on the last item (without repeat). */
  | { action: 'next_item'; cue: CueId }
  /** Plays a sound cue on the preview output, or stops it if it is playing there; never touches the show. */
  | { action: 'preview'; cue: CueId }
  | { action: 'stop_preview' }
  /** Holds a running cue (a group: all of it) with its pre-wait and playlist gap; resume plays on. */
  | { action: 'pause_cue'; cue: CueId }
  | { action: 'resume_cue'; cue: CueId }
  /** Pauses if anything of the cue still plays, else resumes. */
  | { action: 'toggle_pause_cue'; cue: CueId }
  | { action: 'pause_all' }
  | { action: 'resume_all' }
  /** Pauses everything if anything still plays, else resumes everything. */
  | { action: 'toggle_pause_all' }
  /** Stops a cue and starts it again from the top. */
  | { action: 'restart_cue'; cue: CueId }
  /** Leaves the innermost loop or vamp of a cue at its end. */
  | { action: 'exit_loop_cue'; cue: CueId }
  /** The cue's hotkey or MIDI control was released: fires its second trigger if it has `release_trigger`. */
  | { action: 'release_cue'; cue: CueId }
  /** Breaks off what a running cue (a group: anything in it) would still start by its follow points; it plays on. */
  | { action: 'cancel_follow'; cue: CueId }
  /** Moves a running cue's level, pan or rate by the host's settings `volume_step` / `pan_step` / `rate_step`. */
  | { action: 'volume_up'; cue: CueId }
  | { action: 'volume_down'; cue: CueId }
  | { action: 'pan_left'; cue: CueId }
  | { action: 'pan_right'; cue: CueId }
  | { action: 'rate_up'; cue: CueId }
  | { action: 'rate_down'; cue: CueId };

/** What is wrong with a library file or a preset's parameters; worded by `lib/errors.ts`. */
export type LibraryError =
  | { kind: 'too_large'; max: number }
  | { kind: 'invalid'; error: string }
  | { kind: 'wrong_format'; found: string }
  | { kind: 'too_new'; found: number; current: number }
  | { kind: 'duplicate'; part: 'preset' | 'param' | 'category' | 'device'; id: string }
  | { kind: 'unknown_category'; preset: string; category: string }
  | { kind: 'param'; preset: string; param: string; problem: ParamProblem }
  | { kind: 'template'; preset: string; error: TemplateError }
  | { kind: 'cue'; preset: string; problem: PresetCueProblem }
  /** The library has no name in any language. */
  | { kind: 'no_name' }
  /** A preset has no title in any language. */
  | { kind: 'no_title'; preset: string }
  /** Saving a cue as a preset: the draft does not fit the cue. */
  | { kind: 'draft'; problem: DraftProblem };

export type DraftProblem =
  | { kind: 'no_value'; pointer: string }
  | { kind: 'no_segment'; pointer: string; segment: number }
  | { kind: 'taken'; pointer: string }
  | { kind: 'no_preset'; preset: string };

export type ParamProblem =
  | { kind: 'range' }
  | { kind: 'map' }
  | { kind: 'pattern' }
  | { kind: 'choices' }
  | { kind: 'wrong_type' }
  | { kind: 'out_of_range'; min: number; max: number }
  | { kind: 'required' }
  | { kind: 'too_long'; max: number }
  | { kind: 'no_match' }
  | { kind: 'not_a_choice' };

export type TemplateError =
  | { kind: 'syntax'; text: string }
  | { kind: 'unknown_param'; param: string }
  | { kind: 'no_label'; param: string }
  | { kind: 'not_a_number'; param: string };

export type PresetCueProblem =
  | { kind: 'invalid'; error: string }
  | { kind: 'media' }
  | { kind: 'stopwatch' }
  | { kind: 'trigger' }
  | { kind: 'outside_target' }
  | { kind: 'unknown_device'; device: string };

/** The language setting and what it resolves to; the language in use is always one of the offered. */
export interface LanguageInfo {
  /** "auto" or a language code, as in the host's setting `language`. */
  setting: string;
  resolved: string;
}

export const api = {
  /** The language setting and the language in use; works without a show. */
  getLanguage: () => invoke<LanguageInfo>('get_language'),
  /** Also sends the current `state` event first; listen to it before calling (on start, after a reload). */
  getShow: () => invoke<ShowEvent>('get_show'),
  /** Fire-and-forget; GO never waits for a reply. */
  action: (action: Action) => invoke<void>('action', { action }),
  /** Fire-and-forget: starts, stops or resets a stopwatch of the show (by id). */
  stopwatch: (id: string, action: StopwatchAction) => invoke<void>('stopwatch', { id, action }),
  /** A soundboard button that starts `cue` is pressed (`held`), or let go of; each press is followed by its end. What is
   * held is let go of by the program when the page is gone (see `holds.svelte.ts`). */
  holdCue: (cue: CueId, held: boolean) => invoke<void>('hold_cue', { cue, held }),
  /** Role `control`: all buttons the device moved on a page of the soundboard (none: the page is as in the show again);
   * without a page every page is reset. */
  setOwnBoard: (show: string, page: PageId | null, cells: Record<ButtonId, BoardCell> = {}) =>
    invoke<void>('set_own_board', { show, page, cells }),
  /** Role `control`: the device's own keys, which replace the host's there; only for the show's
   * global actions (`REMOTE_ACTIONS` in `src/keys.ts`) and by the rules of `settings.keys`, else refused
   * with the reason. null = the host's again. */
  setOwnKeys: (keys: KeyBinding[] | null) => invoke<void>('set_own_keys', { keys }),
  /** If the host lets the device preview (`RemoteClient.preview`): a sound cue rendered as the
   * host's preview plays it (part, level, balance, speed, pitch; no fades, loops or other cues), at most 20 minutes.
   * Refused while cues run if the host's remote setting `preview_idle_only` is on. A new one replaces the device's last. */
  localPreview: (cue: CueId) => invoke<LocalPreview>('local_preview', { cue }),
};

export const events = {
  /** The language setting changed on the host. */
  onLanguageChanged: (handler: (info: LanguageInfo) => void): Promise<UnlistenFn> =>
    listen<LanguageInfo>('language_changed', handler),
  /** After every change; see `ShowEvent`. */
  onShow: (handler: (event: ShowEvent) => void): Promise<UnlistenFn> => listen<ShowEvent>('show', handler),
  /** Sent only when the state changed (up to 20 times a second), and with `getShow`. */
  onState: (handler: (state: RuntimeState) => void): Promise<UnlistenFn> => listen<RuntimeState>('state', handler),
  /** How far the device's preview is rendered. */
  onPreviewProgress: (handler: (progress: PreviewProgress) => void): Promise<UnlistenFn> =>
    listen<PreviewProgress>('preview_progress', handler),
};
