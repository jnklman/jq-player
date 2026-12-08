// Rules of the machine settings as the settings dialog edits them.

import type { ControlAction, KeyBinding } from './api';
import { ACTION_NAMES } from './keys.svelte';

/** The name of a global action. */
export const actionName = (action: ControlAction) => ACTION_NAMES[action] ?? action;

/** The keys of `action`, in order. */
export const keysOf = (keys: KeyBinding[], action: ControlAction) =>
  keys.filter((binding) => binding.action === action).map((binding) => binding.chord);
