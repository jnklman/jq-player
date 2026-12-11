// The soundboard buttons pressed on this device, by the fingers (or the key) that press them. The cue of a button is
// started as it goes down and let go of as the last of its fingers lifts: whether it goes by that (a sound that plays
// only while its button is held) the program knows. As long as one is held the page says so every second; the program
// lets go of everything itself once it hears nothing more (`crates/jq-backend/src/remote/holds.rs`).

import { SvelteMap } from 'svelte/reactivity';

import { api, type ButtonId, type CueId } from './api';
import { holding } from './transport';

/** How often the page says that it holds a button, in ms; well within the program's patience (`HOLD_LOST`). */
export const HOLDING_INTERVAL = 1000;

/** The Enter key as a finger. */
export const KEY_FINGER = -1;

/** What each finger presses; `cue`: the one to let go of, none for a button with an action. */
const pressed = new SvelteMap<number, { button: ButtonId; cue: CueId | null }>();
let beat: ReturnType<typeof setInterval> | undefined;

const holds = () => [...pressed.values()].some(({ cue }) => cue !== null);

/** Whether a finger is on the button. */
export function isDown(button: ButtonId): boolean {
  for (const press of pressed.values()) if (press.button === button) return true;
  return false;
}

/** `finger` presses a button that starts `cue`, or without one does something else. */
export function press(finger: number, button: ButtonId, cue: CueId | null) {
  release(finger);
  pressed.set(finger, { button, cue });
  if (cue === null) return;
  // Offline: nothing starts, and the page says so.
  void api.holdCue(cue, true).catch(() => {});
  beat ??= setInterval(holding, HOLDING_INTERVAL);
}

/** `finger` lifts. A cue another one still holds goes on. */
export function release(finger: number) {
  const press = pressed.get(finger);
  if (!press) return;
  pressed.delete(finger);
  const { cue } = press;
  if (cue !== null && ![...pressed.values()].some((other) => other.cue === cue)) {
    // Offline: the program has let go by itself.
    void api.holdCue(cue, false).catch(() => {});
  }
  if (!holds()) {
    clearInterval(beat);
    beat = undefined;
  }
}

/** Every finger counts as lifted. */
export function releaseAll() {
  for (const finger of [...pressed.keys()]) release(finger);
}
