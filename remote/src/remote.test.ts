import { afterEach, expect, it, vi } from 'vitest';

import { ui } from './lib/store.svelte';
import { start } from './remote.svelte';
import { view } from './test/fixtures';
import { settle } from './test/store';

/** The host behind the page's WebSocket: a program run with its own count of views. */
class Host {
  static all: Host[] = [];
  static role = 'view';
  static run = { instance: 'run-1', revision: 9, name: 'Before' };
  onmessage: ((message: { data: string }) => void) | null = null;
  onclose: ((event: { code: number }) => void) | null = null;

  constructor() {
    Host.all.push(this);
    void Promise.resolve().then(() => {
      const { instance } = Host.run;
      const device = { client: 'c1', name: 'Tablet', role: Host.role };
      this.frame({ type: 'hello', instance, ...device, keys: null, preview: false, boards: [] });
    });
  }

  frame(frame: object) {
    this.onmessage?.({ data: JSON.stringify(frame) });
  }

  send(text: string) {
    const { id, cmd } = JSON.parse(text) as { id: number; cmd: string };
    const { revision, name } = Host.run;
    const language = { setting: 'en', resolved: 'en' };
    const ok = cmd === 'get_show' ? { revision, view: { ...view([]), name } } : language;
    void Promise.resolve().then(() => this.frame({ type: 'reply', id, ok }));
  }

  close() {}
}

afterEach(() => vi.unstubAllGlobals());

it('shows the show of a host that was restarted before it let the device in again', async () => {
  const me = () => Response.json({ id: 'c1', name: 'Tablet', role: Host.role });
  vi.stubGlobal(
    'fetch',
    vi.fn(async () => me()),
  );
  await start({ WebSocket: Host as unknown as typeof WebSocket });
  await vi.waitFor(() => expect(ui.view?.name).toBe('Before'));

  Host.role = 'pending';
  Host.run = { instance: 'run-2', revision: 1, name: 'After' };
  Host.all[0].onclose?.({ code: 1006 });
  await vi.waitFor(() => expect(ui.remote).toMatchObject({ connected: true, role: 'pending' }));
  Host.all[1].frame({ type: 'role', role: 'view' });
  await settle();
  expect(ui.view?.name).toBe('After');
});
