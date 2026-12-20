// Rules of the machine settings as the settings dialog edits them.

import type { ControlAction } from './api';
import { ACTION_NAMES } from './keys.svelte';

/** The name of a global action. */
export const actionName = (action: ControlAction) => ACTION_NAMES[action] ?? action;
