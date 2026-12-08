// The web remote's page (`index.html`): served by the program's remote server to browsers on other devices.
// Everything goes over the WebSocket (`socket.ts`).

import '@fontsource-variable/inter';
import '@fontsource-variable/jetbrains-mono';
import './styles.css';

import { mount } from 'svelte';

import { trackKeyboard } from './lib/keys.svelte';
import { start } from './remote.svelte';
import RemoteApp from './RemoteApp.svelte';

trackKeyboard();
void start();

export default mount(RemoteApp, { target: document.getElementById('app')! });
