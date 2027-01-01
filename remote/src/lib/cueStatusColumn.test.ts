// The status column for each cue type (see also cueStatus.test.ts).

import { describe, expect, it } from 'vitest';

import {
  active,
  control,
  goto,
  group,
  info,
  live,
  playlist,
  runtime,
  sound,
  timecode,
  view,
  wait,
} from '../test/fixtures';
import type { Cue, CueInfo, RuntimeState, ShowView } from './api';
import { cueStatus, isQueued, rowRunning } from './cueStatus';
import { ui } from './store.svelte';

function showing(cues: Cue[], infos: Record<string, Partial<CueInfo>> = {}, extra: Partial<ShowView> = {}) {
  const v = view(cues);
  for (const [id, patch] of Object.entries(infos)) v.cue_info[id] = info(patch);
  ui.view = { ...v, ...extra };
}

describe('a running cue', () => {
  const s = sound('s');

  it('shows its times and what it is doing', () => {
    showing([s]);
    const at = (state: Partial<RuntimeState['active'][number]>) => {
      ui.runtime = runtime({ active: [active('s', state)] });
      return cueStatus(s);
    };
    expect(at({})).toMatchObject({ text: '10.0 s / −50.0 s', progress: 1 / 6, warn: false });
    expect(at({ remaining: 5 }).warn).toBe(true);
    expect(at({ paused: true })).toMatchObject({ info: 'Paused', paused: true });
    expect(at({ loading: true }).info).toBe('loading');
    expect(at({ item: { index: 1, count: 3 } }).info).toBe('2/3');
    expect(at({ pass: { pass: 2, count: 4, vamp: null } }).info).toBe('Loop 2/4');
    expect(at({ looping: true })).toMatchObject({ info: 'Loop', vamp: true });
    // Between two loop passes the bar shows the silence.
    expect(at({ progress: 1, loop_gap: { remaining: 1.25, progress: 0.4 } })).toMatchObject({
      info: 'Pause 1.3 s',
      progress: 0.4,
      silent: true,
    });
  });

  it('shows fades, playlist gaps and pre-waits', () => {
    showing([s]);
    ui.runtime = runtime({ fading: [{ cue: 's', elapsed: 1, remaining: 2, progress: 0.3, paused: true }] });
    expect(cueStatus(s)).toMatchObject({ text: '1.0 s / −2.0 s', info: 'Paused', progress: 0.3 });
    ui.runtime = runtime({ gaps: [{ cue: 's', remaining: 2, next: { index: 2, count: 4 }, paused: false }] });
    expect(cueStatus(s)).toMatchObject({ text: 'Gap 2.0 s', info: '3/4' });
    ui.runtime = runtime({ gaps: [{ cue: 's', remaining: 2, next: { index: 2, count: 4 }, paused: true }] });
    expect(cueStatus(s).info).toBe('Paused');
    ui.runtime = runtime({ waiting: [{ cue: 's', remaining: 1.5, paused: false, root: 's' }] });
    expect(cueStatus(s)).toMatchObject({ text: 'Pre-wait 1.5 s', info: undefined });
    ui.runtime = runtime({ waiting: [{ cue: 's', remaining: 1.5, paused: true, root: 's' }] });
    expect(cueStatus(s).info).toBe('Paused');
  });

  it('says that it fades out, and to what end', () => {
    const other = sound('o');
    const g = group('g', [s, other]);
    showing([g]);
    const fading = active('s', { looping: true, remaining: 30, fading_out: 'stop' });
    ui.runtime = runtime({ active: [fading] });
    expect(cueStatus(s)).toMatchObject({ info: 'Fading out', fadingOut: true, warn: true, vamp: false });
    expect(cueStatus(g)).toMatchObject({ text: 'running', info: 'Fading out' });
    // A group in which something plays on, or is still to come, does not end.
    ui.runtime = runtime({ active: [fading, active('o')] });
    expect(cueStatus(g).fadingOut).toBeUndefined();
    ui.runtime = runtime({
      active: [fading],
      following: [{ cue: 'o', after: 's', root: 's', paused: false, remaining: 1 }],
    });
    expect(cueStatus(g).fadingOut).toBeUndefined();
    ui.runtime = runtime({ active: [{ ...fading, fading_out: 'next_item' }] });
    expect(cueStatus(s).info).toBe('Next item');
    ui.runtime = runtime({ active: [{ ...fading, paused: true }] });
    expect(cueStatus(s).info).toBe('Paused');
  });

  it('says when a chain starts it', () => {
    const g = group('g', [sound('i')]);
    showing([s, g]);
    expect(isQueued(s)).toBe(false);
    const follow = { cue: 's', after: 'x', root: 'x', paused: false, remaining: 4 };
    ui.runtime = runtime({ following: [follow] });
    expect(isQueued(s)).toBe(true);
    expect(rowRunning(s)).toBe(false);
    expect(cueStatus(s, false)).toMatchObject({ text: '1:00', info: 'Follows in 4.0 s' });
    ui.runtime = runtime({ following: [{ ...follow, remaining: null, paused: true }] });
    expect(cueStatus(s, false)).toMatchObject({ info: 'Follows', paused: true });
    // Playing already, that is what counts.
    ui.runtime = runtime({ active: [active('s')], following: [follow] });
    expect(isQueued(s)).toBe(false);
    expect(cueStatus(s).info).toBeUndefined();
    // A pre-wait counts as well, and a group runs while its chain waits to go on.
    ui.runtime = runtime({ waiting: [{ cue: 's', remaining: 1, paused: false, root: 's' }] });
    expect(isQueued(s)).toBe(true);
    ui.runtime = runtime({ following: [{ ...follow, cue: 'i' }] });
    expect(rowRunning(g)).toBe(true);
  });

  it('is tinted only while it plays, fades or waits in a gap', () => {
    const g = group('g', [s]);
    showing([g]);
    ui.runtime = runtime({ waiting: [{ cue: 's', remaining: 1, paused: false, root: 's' }] });
    expect(rowRunning(s)).toBe(false);
    expect(rowRunning(g)).toBe(true);
    ui.runtime = runtime({ active: [active('s')] });
    expect(rowRunning(s)).toBe(true);
  });
});

describe('a running live cue', () => {
  const mic = live('mic');
  const at = (state: Partial<RuntimeState['active'][number]>) => {
    ui.runtime = runtime({ active: [active('mic', { remaining: null, progress: 1, ...state })] });
    return cueStatus(mic);
  };

  it('shows only its time so far until it is stopped', () => {
    showing([mic]);
    expect(at({})).toMatchObject({ text: '10.0 s', progress: 1, vamp: true, info: undefined, dry: false });
    expect(at({ remaining: 50, progress: 1 / 6 })).toMatchObject({
      text: '10.0 s / −50.0 s',
      progress: 1 / 6,
      vamp: false,
    });
    expect(at({ remaining: 2, fading_out: 'stop' }).vamp).toBe(false);
  });

  it('says that it has no signal, also on the group it is in', () => {
    const g = group('g', [mic, sound('s')]);
    showing([g]);
    expect(at({ dry: true })).toMatchObject({ text: '10.0 s', info: 'No signal', dry: true });
    expect(cueStatus(g)).toMatchObject({ text: 'running', info: 'No signal', dry: true });
    expect(at({ dry: true, fading_out: 'stop', remaining: 2 }).info).toBe('Fading out');
    expect(at({ dry: false }).dry).toBe(false);
    expect(cueStatus(g).dry).toBeUndefined();
  });
});

describe('a resting cue', () => {
  it('shows nothing without a show', () => {
    expect(cueStatus(sound('s'))).toEqual({ text: '' });
  });

  it('shows a sound cue by its file', () => {
    const cues = [
      sound('ok', { rate: 80 }),
      sound('p', { placeholder: true }),
      sound('gone'),
      sound('copy'),
      sound('loop', { loop: 'forever', transpose: 2 }),
      sound('vamp', { vamps: [{ start: 1, end: 2 }] }),
      sound('probe'),
      sound('unknown'),
    ];
    showing(cues, {
      gone: { missing: true },
      copy: { importing: true },
      probe: { duration: null, probing: true },
      unknown: { duration: null },
    });
    ui.runtime = runtime({ imports: [{ cue: 'copy', progress: 0.25 }] });
    const status = Object.fromEntries(cues.map((cue) => [cue.id, cueStatus(cue, false)]));
    expect(status.ok).toEqual({ text: '1:00', info: '80 %' });
    expect(status.p).toEqual({ text: 'no file', info: 'Placeholder' });
    expect(status.gone).toEqual({ text: 'File missing', bad: true });
    expect(status.copy).toEqual({ text: 'being copied', info: '25 %', progress: 0.25, copying: true });
    expect(status.loop).toEqual({ text: '∞', info: 'Loop · +2 st' });
    expect(status.vamp).toEqual({ text: '∞', info: 'Vamp' });
    expect(status.probe.text).toBe('…');
    expect(status.unknown.text).toBe('—');
  });

  it('shows the length of a live cue', () => {
    const [timed, open] = [live('a', { duration: 90 }), live('b')];
    showing([timed, open]);
    expect(cueStatus(timed)).toEqual({ text: '1:30' });
    expect(cueStatus(open)).toEqual({ text: '∞' });
  });

  it('shows the length and the start of a timecode cue', () => {
    const [timed, clock] = [timecode('a', { duration: 90 }), timecode('b', { start: null })];
    showing([timed, clock]);
    expect(cueStatus(timed)).toEqual({ text: '1:30', info: '01:00:00:00' });
    expect(cueStatus(clock)).toEqual({ text: '∞', info: 'Time of day' });
    ui.runtime = runtime({ active: [active('b', { remaining: null, progress: 1 })] });
    expect(cueStatus(clock)).toMatchObject({ text: '10.0 s', vamp: true });
  });

  it('shows a copy without progress yet at 0 %', () => {
    showing([sound('c')], { c: { importing: true } });
    expect(cueStatus(sound('c')).info).toBe('0 %');
  });

  it('shows waits, groups and playlists', () => {
    const list = playlist('p', 2, { rate: 90 });
    const g = group('g', [wait('w1'), wait('w2')], { mode: 'sequence' });
    showing([wait('w', { duration: 2.5 }), g, list]);
    expect(cueStatus(wait('w', { duration: 2.5 }))).toEqual({ text: '2.5 s' });
    expect(cueStatus(g)).toMatchObject({ text: '2 cues', info: 'in sequence' });
    expect(cueStatus(list)).toEqual({ text: '1:00', info: '2 items · 90 %' });
    expect(cueStatus({ ...list, loop: true }).text).toBe('∞');

    showing([list], { p: { missing: true } });
    expect(cueStatus(list)).toEqual({ text: 'File missing', bad: true });
    showing([list], { p: { importing: true } });
    expect(cueStatus(list).text).toBe('being copied');
    showing([list], { p: { duration: null, probing: true } });
    expect(cueStatus(list).text).toBe('…');
    showing([list], { p: { duration: null } });
    expect(cueStatus(list).text).toBe('—');
  });

  it('shows MIDI and OSC messages', () => {
    const midi = (messages: unknown[]) => ({ ...wait('m'), type: 'midi', messages }) as unknown as Cue;
    const osc = (device: string | null) => ({ ...wait('o'), type: 'osc', device, address: '/go' }) as unknown as Cue;
    showing([], {}, {});
    ui.view!.show.devices = [{ id: 'd', name: 'Desk' }];
    expect(cueStatus(midi([]))).toEqual({ text: '0 messages', bad: true });
    expect(cueStatus(midi([{ kind: 'program_change', channel: 0, program: 3 }])).text).toBe('PC 3 · Channel 1');
    expect(cueStatus(midi([{}, {}])).text).toBe('2 messages');
    expect(cueStatus(osc('d')).text).toBe('→ Desk · /go');
    expect(cueStatus({ ...osc('d'), address: null } as unknown as Cue).text).toBe('→ Desk · –');
    expect(cueStatus(osc(null))).toEqual({ text: 'no device', bad: true });
  });

  it('shows the target of a go-to cue', () => {
    const target = sound('t', { number: '5', title: 'Storm' });
    const inner = sound('i', { number: '7' });
    showing([target, group('g', [inner])]);
    expect(cueStatus(goto('x', null))).toEqual({ text: 'no target', bad: true });
    expect(cueStatus(goto('x', 't'))).toEqual({ text: '→ 5 Storm', info: 'selects' });
    expect(cueStatus(goto('x', 't', { start: true })).info).toBe('starts');
    expect(cueStatus(goto('x', 'i'))).toEqual({ text: '7 in group', bad: true });
    expect(cueStatus(goto('x', 'deleted'))).toEqual({ text: 'target missing', bad: true });
  });

  it('shows the target of a control cue, and nothing for a scene marker', () => {
    const s = sound('s', { number: '1' });
    const fade = control('f', 'volume');
    showing([s, fade], { f: { target_missing: true } });
    expect(cueStatus(fade)).toMatchObject({ text: '→ 1', bad: true });
    expect(cueStatus({ ...wait('x'), type: 'scene' } as Cue)).toEqual({ text: '' });
  });
});
