// A fake of the backend for tests, put in place of the page's WebSocket (`lib/transport.ts`; installed once per test
// file by `lib/test-setup.ts`): every `invoke` lands here, is recorded, and is answered by a handler of the test or a
// plain default. Events go to the listeners the store registered, as the socket's would.

import { tick } from 'svelte';

import type { Action, Revision, RuntimeState, ShowView } from '$lib/api';
import { type Transport, useTransport } from '$lib/transport';

type Args = Record<string, unknown>;
type Handler = (args: Args) => unknown;

export interface Call {
  cmd: string;
  args: Args;
}

class Backend implements Transport {
  calls: Call[] = [];
  view: ShowView | null = null;
  revision: Revision = 0;
  private handlers = new Map<string, Handler>();
  private listeners = new Map<string, Set<(payload: unknown) => void>>();

  /** Forgets calls and handlers and closes the show (the revision keeps counting, as the backend's does). */
  reset() {
    this.calls = [];
    this.held = 0;
    this.handlers.clear();
    this.view = null;
  }

  /** Answers `cmd` with `handler` (a thrown error or rejected promise makes the command fail). */
  on(cmd: string, handler: Handler) {
    this.handlers.set(cmd, handler);
    return this;
  }

  /** Sends a new view as the `show` event, as the backend does after a change; returns its revision. */
  show(view: ShowView | null): Revision {
    this.view = view;
    this.revision += 1;
    this.dispatch('show', { revision: this.revision, view });
    return this.revision;
  }

  /** Sends the `state` event and waits for the UI to render it. */
  async state(state: RuntimeState | null) {
    this.dispatch('state', state);
    await tick();
  }

  /** Sends any event (`language_changed`, `preview_progress`, …). */
  async emit(event: string, payload?: unknown) {
    this.dispatch(event, payload);
    await tick();
  }

  /** The args of every call of `cmd`, in order. */
  invoked(cmd: string): Args[] {
    return this.calls.filter((call) => call.cmd === cmd).map((call) => call.args);
  }

  /** The actions sent (`api.action`). */
  get actions(): Action[] {
    return this.invoked('action').map((args) => args.action as Action);
  }

  invoke<T>(cmd: string, args?: Args): Promise<T> {
    return this.handle(cmd, args ?? {}) as Promise<T>;
  }

  /** How often the page said that it holds a button. */
  held = 0;

  holding() {
    this.held += 1;
  }

  listen<T>(event: string, handler: (payload: T) => void): Promise<() => void> {
    const listeners = this.listeners.get(event) ?? new Set();
    this.listeners.set(event, listeners);
    const listener = handler as (payload: unknown) => void;
    listeners.add(listener);
    return Promise.resolve(() => listeners.delete(listener));
  }

  private dispatch(event: string, payload: unknown) {
    for (const listener of [...(this.listeners.get(event) ?? [])]) listener(payload);
  }

  async handle(cmd: string, args: Args): Promise<unknown> {
    this.calls.push({ cmd, args });
    const handler = this.handlers.get(cmd);
    if (handler) return handler(args);
    if (cmd === 'get_show') return { revision: this.revision, view: this.view };
    if (cmd === 'get_language') return { setting: 'auto', resolved: 'en' };
    // Fire-and-forget commands (action, stopwatch, …).
    return null;
  }
}

export const backend = new Backend();

/** Installs the fake for this test file; called once by the setup file, before any app module is used. */
export function installBackend() {
  useTransport(backend);
}
