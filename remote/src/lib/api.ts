// What the remote page and the program's remote server exchange. The backend owns all show state; the page renders
// what it receives and sends commands. Commands and events go over the page's WebSocket (`lib/transport.ts`,
// `socket.ts`); the server lets only `get_show`, `get_language`, `action`, `stopwatch`, `set_own_keys` and
// `local_preview` through, by the device's role (`crates/jq-backend/src/remote/protocol.rs`), and sends `show`,
// `state`, `language_changed` and `preview_progress`. Only what the page uses is mirrored here.
//
// Types mirror the Rust serde types in crates/jq-show/src/model.rs,
// crates/jq-core/src/runner.rs and crates/jq-backend/src/session.rs.

import { invoke, listen, type UnlistenFn } from './transport';

export type CueId = string;

/** Whether the next cue (its next sibling) starts by itself, and when. `at` is kept without `start_next`. */
export interface Advance {
  start_next: boolean;
  at: AdvanceAt;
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
 * - loop_exit: when the target actually leaves its loop (exit_loop only): the first target to do so (`of` null) or
 *   the sound cue `of` inside the target (offer sound cues with vamps or an endless loop). Nothing running to
 *   leave = at once.
 */
export type AdvanceAt =
  | { at: 'start' }
  | { at: 'after'; secs: number }
  | { at: 'after_fade_in' }
  | { at: 'end' }
  | { at: 'before_fade_out' }
  | { at: 'before_end'; secs: number }
  | { at: 'loop_exit'; of: CueId | null };

/** Passes through start–end: 0 (and 1) = off, n ≥ 2 = n passes, "forever" = until stopped or devamped. */
export type LoopMode = number | 'forever';

interface CueBase {
  id: CueId;
  number: string;
  title: string;
  script_ref: string;
  notes: string;
  color: string | null;
  advance: Advance;
}

/** How a loop is left (loop exit cue, second trigger). innermost: the next loop/vamp not left yet; all: all at once. */
export interface ExitLoop {
  mode: DevampMode;
  level: 'innermost' | 'all';
}

export interface SoundFields extends SpeedFields {
  type: 'sound';
  /** Relative to the media folder, `/`-separated. "" = placeholder (`add_placeholder`): a cue without a sound yet;
   * a GO plays nothing (warning „Platzhalter ohne Datei“) and its chain goes on as if it had ended at once. Give it a
   * file with `set_file`. Not `missing`, no `file_duration`. */
  file: string;
  /** A changed volume is capped at `show.level_limits.max_db`; at or below `min_db` silent; −120 = silence. */
  volume_db: number;
  pan: number;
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

/**
 * How fast and at what pitch a sound or playlist cue plays (fields of `SoundFields` and `PlaylistFields`). Absent
 * fields have their default; the backend leaves defaults out. Start, end, vamps, marks and position cues stay in file
 * time; fades, "n s before the end" and remaining times are real time at the rate.
 */
export interface SpeedFields {
  /** Percent of the original speed, 50–150 (outside: clamped, reported in `checks`). Default 100. */
  rate?: number;
  /** The pitch stays when the rate changes; false: it follows the rate like a tape (varispeed). Default true. */
  preserve_pitch?: boolean;
  /** Semitones up or down, −12…+12, fractions allowed. Default 0. */
  transpose?: number;
}

export interface Vamp {
  start: number;
  end: number;
}

/**
 * What a control cue acts on: cue ids (a group: everything in it), "all" running cues, the nearest previous sibling
 * that can receive changes (a sound, playlist, or group containing one), or every cue running on one output. "all"
 * means all, also the control cue's own group. A start cue starts only chosen cues (or the previous target); "all"
 * and an output start nothing.
 */
export type Targets = CueId[] | 'all' | 'previous' | { output: string };

/** The control cue types (`add_control`, `set_cue_type`). */
export type ControlKind =
  'start_stop' | 'pause' | 'volume' | 'pan' | 'rate' | 'position' | 'exit_loop' | 'reset' | 'stopwatch';

export type VolumeAction = 'fade_to' | 'fade_stop';

/** Fades its targets to a level, or out and stops them. */
export interface VolumeFields {
  type: 'volume';
  targets: Targets;
  action: VolumeAction;
  /** Target level for "fade_to". */
  volume_db: number | null;
  /** null = the target cue's own fade-out time. */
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
  duration: number;
}

/** Moves rate and transposition of its targets over `duration` (0 = at once, smoothed); pausing it holds the move.
 * Whether the pitch follows the rate stays each target's own `preserve_pitch`. The next playlist item keeps what it
 * set; a reset cue takes it back. A change to a cue keeping its pitch is heard about 0.15 s later (the stretcher's
 * latency). */
export interface RateFields {
  type: 'rate';
  targets: Targets;
  /** Percent; null leaves the rate as it is. Default 100. */
  rate: number | null;
  /** Semitones; null leaves the transposition as it is. Default null. */
  transpose: number | null;
  duration: number;
}

/**
 * absolute: seconds in the file (like marks); relative: ahead (negative: back) of the current position; mark: the
 * cue's mark number `index` (from 1); next_mark / previous_mark from the current position (within 0.5 s after a
 * mark, previous goes to the one before). Clamped to start–end. A playlist takes only relative (in its item).
 */
export type PositionTo =
  | { to: 'absolute'; secs: number }
  | { to: 'relative'; secs: number }
  | { to: 'mark'; index: number }
  | { to: 'next_mark' }
  | { to: 'previous_mark' };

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
  watch: string | null;
  action: StopwatchAction;
}

/** loop_end: finish the pass; next_mark: at the next mark; immediate: 50 ms crossfade now. */
export type DevampMode = 'loop_end' | 'next_mark' | 'immediate';

export interface OscMessage {
  /** e.g. "/pb/1/go". */
  address: string;
}

export interface OscFields {
  type: 'osc';
  /** Id of a show device; null = not set. */
  device: string | null;
  messages: OscMessage[];
}

export type MscCommand = 'go' | 'stop' | 'resume';

/** Channels are 0-based (shown as 1–16), values 0–127. */
export type MidiMessage =
  | { kind: 'program_change'; channel: number; program: number }
  | { kind: 'control_change'; channel: number; controller: number; value: number }
  | { kind: 'note_on'; channel: number; note: number; velocity: number }
  | { kind: 'note_off'; channel: number; note: number }
  /** MIDI Show Control; device 127 = all; cue "" = the receiver's next cue. */
  | { kind: 'msc'; device: number; command: MscCommand; cue: string; list: string };

export interface MidiFields {
  type: 'midi';
  /** Sent to the host's MIDI output (setting `midi_out`). */
  messages: MidiMessage[];
}

/** Several files one after the other as one cue (walk-in, interval); rate and pitch apply to every item. */
export interface PlaylistFields extends SpeedFields {
  type: 'playlist';
  /** In playing order. */
  items: PlaylistItem[];
  volume_db: number;
  /** −1 (left) … +1 (right), for every item. */
  pan: number;
  fade_in: number;
  fade_out: number;
  /** Silence between items, seconds. */
  gap: number;
  repeat: boolean;
}

/** One entry of a playlist: its file, its normalization and what it plays with instead of the playlist's settings
 * (e.g. one song quieter). Everything stays with the entry when it is moved; a file listed twice has entries of its
 * own. */
export interface PlaylistItem extends ItemOverrides {
  /** Relative to the media folder, `/`-separated. */
  file: string;
}

/** What one playlist item plays with instead of the playlist's settings; a field left out (or null) keeps the
 * playlist's. Live edits move the item playing; a pan, rate or fade cue's value goes on to the next item as before.
 * Values out of range are clamped and reported in `checks` („Titel 2: …“). */
export interface ItemOverrides {
  /** Start position in the file, seconds (the playlist has none of its own: 0 = file start). Applies on the item's
   * next start, not to the item playing. Default 0. */
  start?: number;
  /** End position in the file, seconds; absent or null = end of file. Like `start`, not live. */
  end?: number | null;
  /** −1 (left) … +1 (right). */
  pan?: number | null;
  /** Percent, 50–150. */
  rate?: number | null;
  preserve_pitch?: boolean | null;
  /** Semitones, −12…+12. */
  transpose?: number | null;
  fade_in?: number | null;
  /** Fade time when the item is faded without an explicit time. */
  fade_out?: number | null;
}

/** all: every cue starts on the group's GO (their advance settings do not apply);
 * sequence: the first starts, the others follow by their advance settings. */
export type GroupMode = 'all' | 'sequence';

/** Cues that run as one. Its advance "end" waits until all are done. */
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

/** A scene marker: a heading in the main list (act, scene) to structure it, only title, notes and colour count
 * (`add_scene`, no number). Playback passes over it: the playhead never stands on it (`set_playhead`, a go-to, MSC or
 * a GO's move go on to the first cue after it; playhead_prev back to the one before), a chain runs on to the cue
 * after it, starting it does nothing. `update_cue` refuses it inside a group and drops advance, passes, pre_wait,
 * hotkey, midi_trigger, second_trigger, release_trigger, others and link. */
export interface SceneFields {
  type: 'scene';
}

export interface WaitFields {
  type: 'wait';
  /** Seconds; with advance "end" the next cue starts afterwards. */
  duration: number;
}

/** Jumps in the list: selects (start false) or starts its target like a GO on it, the playhead going past the
 * target's chain. Targets only top-level cues (a group as a whole); `update_cue` refuses others. A deleted target
 * stays set and counts as missing (`CueInfo.target_missing`; firing reports „Ziel fehlt“, the chain goes on); so does a target inside a group, reported as
 * such. */
export interface GoToFields {
  type: 'goto';
  target: CueId | null;
  start: boolean;
}

export type SoundCue = CueBase & SoundFields;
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
  /** Stable identity; the machine settings for this show are filed under it. */
  id: string;
  /** Name shown in the app, independent of the file and folder names. */
  name: string;
  outputs: Output[];
  /** Set with `set_level_limits`. */
  level_limits: LevelLimits;
  devices: NetDevice[];
  /** Set with `set_stopwatches`. */
  stopwatches: Stopwatch[];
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

/** Logical output; which channels it plays on is a machine setting (`LocalSettings.outputs`). */
export interface Output {
  id: string;
  name: string;
}

/**
 * Machine-specific, stored in the program's config folder, never in the show folder.
 * `outputs` is kept per show, everything else applies to all shows.
 */
export interface LocalSettings {
  /** Part of the device description or its id; null = system default. */
  device: string | null;
  /** Output id → first channel (1-based). */
  outputs: Record<string, number>;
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
  /** Global shortcuts; at most two keys per action, no key twice, no fixed key (the backend refuses others). Esc is
   * always panic (fixed); keys bound to `panic` come on top of it. */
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
 * Global actions for keys and MIDI. The ones from `preview` on work on the selected cue: keys only (the UI sends the
 * matching `Action` with the selection). `focus_goto` is the UI's own (keys only, too): it
 * focuses the "Go to" field and sends nothing.
 */
export type ControlAction =
  | 'go'
  | 'stop_all'
  | 'panic'
  | 'fade_all'
  | 'pause_all'
  | 'resume_all'
  | 'toggle_pause_all'
  | 'playhead_next'
  | 'playhead_prev'
  | 'stop_preview'
  | 'preview'
  | 'toggle_pause_cue'
  | 'stop_cue'
  | 'fade_cue'
  | 'restart_cue'
  | 'exit_loop_cue'
  | 'next_item'
  | 'jump_back'
  | 'jump_forward'
  | 'jump_end'
  | 'volume_up'
  | 'volume_down'
  | 'pan_left'
  | 'pan_right'
  | 'rate_up'
  | 'rate_down'
  | 'focus_goto';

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
  file_duration: number | null;
  /** Including loops, real time at the cue's rate; null if unknown or endless. */
  duration: number | null;
  missing: boolean;
  case_mismatch: string | null;
  /** Positions and fade times that do not fit the file (sound cues). */
  timing: TimingWarning[];
  /** The file's length is still being read in the background; `file_duration` and `duration` follow. */
  probing: boolean;
  /** The file is still being copied into the media folder (progress: `RuntimeState.imports`); not `missing` meanwhile, it plays once done. */
  importing: boolean;
  /** Volume plus normalization is above `level_limits.max_db`; the cue (or a playlist item) plays at the maximum. */
  level_capped: boolean;
  /** The volume is below `level_limits.min_db` without being set to silence (−120), so the cue is silent; e.g. after
   * editing the show file by hand. */
  level_silenced: boolean;
  /** Further problems (worded by `lib/problems.ts`): values only a hand-edited show file has (negative times, pan out
   * of range, unknown output), a hotkey or MIDI trigger that never fires (inside a group, fixed key, bound globally) or
   * a release that does nothing, a file that is there but no audio, a start cue's `from` past a target's end or before
   * its start (or on a target that is no sound cue), control-cue targets that act on nothing (none chosen, deleted, no
   * previous entry, unknown output, "all"/output on a start cue, a deleted or unset stopwatch) and start cues starting
   * themselves without a pre-wait, and position jumps a target cannot make (past its end, a mark it lacks, anything
   * but a relative jump on a playlist). */
  problems: Problem[];
  /** Go-to cue: its target was deleted or moved into a group. Control cue: no target left (all deleted).
   * Stopwatch cue: its stopwatch was removed. Loop exit cue: its loop_exit `of` is no longer in its target (it then
   * waits for the first exit). */
  target_missing: boolean;
}

/** Playback clamps these on its own; they say what will sound different. */
export type TimingIssue =
  | { kind: 'start_past_end' }
  | { kind: 'end_past_file' }
  | { kind: 'vamp_empty'; index: number }
  | { kind: 'vamp_before_start'; index: number }
  | { kind: 'vamp_past_end'; index: number }
  | { kind: 'vamp_overlap'; index: number; other: number }
  | { kind: 'vamp_cut'; index: number }
  | { kind: 'mark_outside'; index: number }
  | { kind: 'mark_duplicate'; index: number }
  | { kind: 'fade_in_too_long' }
  | { kind: 'end_fade_too_long' }
  | { kind: 'loop_overlap_cut' };

/** `index`/`other` count from 0. */
export type TimingWarning = TimingIssue;

/** A time field a hand-edited show file can hold a negative value in. */
export type TimeField =
  | 'pre_wait'
  | 'follow_time'
  | 'start'
  | 'fade_in'
  | 'fade_out'
  | 'gap'
  | 'duration'
  | 'fade_duration'
  | 'start_from'
  | 'crossfade'
  | 'wait';

/** A value only a hand-edited show file holds; `item`: of a playlist item's overrides (from 1). */
export type ValueIssue =
  | { kind: 'negative'; field: TimeField; item: number | null }
  | { kind: 'pan_range'; item: number | null }
  | { kind: 'rate_range'; item: number | null; min: number; max: number }
  | { kind: 'transpose_range'; item: number | null; max: number }
  | { kind: 'output_unknown'; output: string }
  | { kind: 'next_item_only_playlist' };

/** `time`, `end`, `start` in seconds; `index` of a mark from 1, `item` of a playlist from 1. */
export type CueProblem =
  | { kind: 'start_from_sound_only'; cue: CueName }
  | { kind: 'start_from_after_end'; time: number; cue: CueName; end: number }
  | { kind: 'start_from_before_start'; time: number; cue: CueName; start: number }
  | { kind: 'no_stopwatch' }
  | { kind: 'stopwatch_deleted' }
  | { kind: 'target_deleted' }
  | { kind: 'targets_deleted'; gone: number; total: number }
  | { kind: 'no_previous' }
  | { kind: 'start_needs_chosen' }
  | { kind: 'output_missing'; output: string }
  | { kind: 'starts_itself' }
  | { kind: 'position_playlist'; cue: CueName }
  | { kind: 'position_after_end'; time: number; cue: CueName; end: number }
  | { kind: 'position_before_start'; time: number; cue: CueName; start: number }
  | { kind: 'no_marks'; cue: CueName }
  | { kind: 'mark_missing'; index: number; cue: CueName; count: number }
  | { kind: 'hotkey_no_key' }
  | { kind: 'hotkey_outside_main'; key: Chord }
  | { kind: 'hotkey_reserved'; key: Chord }
  | { kind: 'hotkey_taken_globally'; key: Chord; action: ControlAction }
  | { kind: 'midi_outside_main' }
  | { kind: 'midi_taken_globally'; action: ControlAction }
  | { kind: 'release_ignored' }
  | { kind: 'file_unreadable'; item: number | null; reason: Detail };

export type Problem = ValueIssue | CueProblem;

/** A setting a number is checked for. */
export type CheckedSetting =
  'fade_all' | 'end_warning' | 'panic_fade' | 'go_lockout' | 'volume_step' | 'pan_step' | 'rate_step';

/**
 * Why a command failed (a command's rejection; `lib/errors.ts` words it), or a `Detail` of one. `error` fields that are
 * `string` hold a system's text.
 */
export type CommandError =
  // The app and its show thread
  | { kind: 'no_show' }
  | { kind: 'no_reply' }
  | { kind: 'backend_locked' }
  | { kind: 'thread_ended' }
  | { kind: 'writer_panicked' }
  | { kind: 'peak_cache_not_cleared'; error: string }
  | { kind: 'media_dir_not_found'; path: string }
  | { kind: 'file_manager_failed'; error: string }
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
  | { kind: 'output_id'; id: string }
  | { kind: 'output_name' }
  | { kind: 'main_output' }
  | { kind: 'output_in_use'; output: string; cue: CueName }
  | { kind: 'level_limits'; min: number; max: number }
  | { kind: 'level_gap' }
  | { kind: 'next_item_playlist_only' }
  | { kind: 'scene_main_only' }
  | { kind: 'goto_top_level' }
  | { kind: 'others_fade'; max: number }
  | { kind: 'others_duck' }
  | { kind: 'hotkey_main_only' }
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
  | { kind: 'msc_device' }
  | { kind: 'buffer_size'; min: number; max: number }
  | { kind: 'osc_port' }
  | { kind: 'remote_port' }
  | { kind: 'channels_from_one' }
  | { kind: 'min_channels' }
  | { kind: 'settings_show_mode_locked' }
  | { kind: 'audio_device_busy' }
  | { kind: 'device_too_few_channels'; name: string; max: number; channels: number }
  /** An output (`null`: the preview) on channels the device `name` lacks: it is set to (`set`) or has `limit`. */
  | {
      kind: 'pair_missing';
      output: string | null;
      first: number;
      second: number;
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
  | { kind: 'update_installing' }
  | { kind: 'update_unsaved' }
  | { kind: 'update_none_pending' }
  | { kind: 'update_writes_pending' }
  | { kind: 'update_portable' }
  | { kind: 'update_rpm' }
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
  remaining: number | null;
  /** Position within start–end, 0…1. */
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
  /** Pass (from 1) through the loop or vamp playback is in; `count` null = until devamped or stopped; `vamp`: its
   * number (from 1), null for a loop over the whole range. Null between vamps and without loops. */
  pass: PassState | null;
  /** In the silence between two passes of a loop with a delay (`loop_delay` > 0): `progress` stands at 1 then, and
   * `pass` is still the pass before. Null otherwise. */
  loop_gap: LoopGapState | null;
  /** Held by a pause; elapsed and remaining stand still. */
  paused: boolean;
  /** Waits (at most 2 s) for its streamed file's start to be read, instead of playing silence; elapsed stays 0. */
  loading: boolean;
}

/** A playlist item: `index` its position in the playing order (0-based, counted anew each pass), `file` its place
 * in `files` (0-based; differs from `index` when shuffled). */
export interface ItemState {
  index: number;
  file: number;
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
  /** Starts once this cue reaches its advance point. */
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
  /** Something is paused; the PAUSE ALL toggle then resumes. */
  any_paused: boolean;
  /** GOs taken on the playhead cue if it has Repeat (`count` null = forever); null otherwise. */
  repeat: { done: number; count: number | null } | null;
  following: FollowState[];
  /** Files being copied into the media folder, in copy order; `file` is the stored path the cues use. */
  imports: { file: string; progress: number }[];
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
  | { action: 'fade_all' }
  | { action: 'playhead_next' }
  | { action: 'playhead_prev' }
  | { action: 'set_playhead'; cue: CueId }
  /** Starts a cue (with its pre-wait) without moving the playhead, e.g. by hotkey. */
  | { action: 'start_cue'; cue: CueId }
  | { action: 'stop_cue'; cue: CueId }
  /** Fade-out with the cue's own time (FADE ALL time if 0), then stop. */
  | { action: 'fade_cue'; cue: CueId }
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
  /** Brings a cue's level and pan back to its own at once. */
  | { action: 'reset_cue'; cue: CueId }
  /** The cue's hotkey or MIDI control was released: fires its second trigger if it has `release_trigger`. */
  | { action: 'release_cue'; cue: CueId }
  /** Breaks off what a running cue (a group: anything in it) would still start by its advance; it plays on. */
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
  | { kind: 'preset_not_found'; preset: string }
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
