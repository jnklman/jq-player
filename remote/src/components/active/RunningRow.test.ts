// A running cue in the list of running cues: what it shows while it plays.

import { screen } from '@testing-library/svelte';
import { describe, expect, it } from 'vitest';

import { backend } from '../../test/backend';
import { active, live, runtime, sound, timecode, view } from '../../test/fixtures';
import { renderUi } from '../../test/render';
import { asControl, loadShow } from '../../test/store';
import ActiveCues from './ActiveCues.svelte';
import RunningRow from './RunningRow.svelte';

/** The fill of the progress bar (the bar next to the times). */
const fill = (container: HTMLElement) => container.querySelector<HTMLElement>('[style*="scaleX"]')!;

describe('RunningRow', () => {
  it('fills the bar with the silence between two loop passes', async () => {
    await loadShow(view([sound('s', { loop: 3 })]), runtime());
    const pass = { pass: 1, count: 3, vamp: null };
    const playing = active('s', { progress: 0.5, pass, looping: true });
    const first = await renderUi(RunningRow, { running: playing });
    expect(fill(first.container).style.transform).toBe('scaleX(0.5)');
    expect(screen.queryByText(/Pause before pass/)).toBeNull();
    expect(first.container).toHaveTextContent('Loop 1/3');
    first.unmount();

    const silent = { ...playing, progress: 1, loop_gap: { remaining: 1.5, progress: 0.25 } };
    const { container } = await renderUi(RunningRow, { running: silent });
    expect(fill(container).style.transform).toBe('scaleX(0.25)');
    expect(fill(container)).toHaveClass('bg-vamp-soft/50');
    expect(screen.getByText(/Pause before pass 2/)).toHaveTextContent('1.5 s');
    // It takes the place of the pass badge.
    expect(container).not.toHaveTextContent('Loop 1/3');
  });

  it('says that the cue fades out and offers to keep it', async () => {
    await loadShow(view([sound('s')]), runtime());
    asControl();
    const fading = active('s', { remaining: 2.4, fading_out: 'stop' });
    const first = await renderUi(RunningRow, { running: fading });
    expect(screen.getByText(/Fading out/)).toHaveTextContent('2.4 s');
    expect(fill(first.container)).toHaveClass('bg-fade');
    expect(screen.queryByRole('button', { name: /^Fade out cue/ })).toBeNull();
    await first.user.click(screen.getByRole('button', { name: /^Keep cue/ }));
    expect(backend.actions).toEqual([{ action: 'keep_cue', cue: 's' }]);
    first.unmount();

    // A playlist on its way to its next item can still be faded out.
    await renderUi(RunningRow, { running: { ...fading, fading_out: 'next_item' } });
    expect(screen.getByText(/Next item/)).toBeInTheDocument();
    expect(screen.getByRole('button', { name: /^Fade out cue/ })).toBeEnabled();
  });

  it('shows a timecode cue without a level and nothing to jump in', async () => {
    await loadShow(view([timecode('tc', { number: '1', duration: 60 })]), runtime());
    asControl();
    const { container } = await renderUi(RunningRow, {
      running: active('tc', { elapsed: 5, remaining: 55, progress: 0.1 }),
    });
    expect(container).toHaveTextContent('5.0 s');
    expect(container).not.toHaveTextContent('dB');
    expect(screen.queryByRole('group')).toBeNull();
    expect(screen.getByRole('button', { name: 'Stop cue 1' })).toBeEnabled();
  });

  it('shows a live cue until it is stopped with a full bar in the colour of loops, and that it has no signal', async () => {
    const cues = [live('mic', { number: '1' }), live('timed', { number: '2', duration: 60 })];
    await loadShow(view(cues), runtime());
    asControl();
    const playing = active('mic', { elapsed: 5, remaining: null, progress: 1, dry: true });
    const first = await renderUi(RunningRow, { running: playing });
    expect(first.container).toHaveTextContent('5.0 s');
    expect(first.container).toHaveTextContent('−∞');
    expect(fill(first.container).style.transform).toBe('scaleX(1)');
    expect(fill(first.container)).toHaveClass('bg-vamp');
    expect(first.container.firstElementChild).toHaveClass('bg-row-vamp');
    expect(screen.queryByRole('group')).toBeNull();
    expect(screen.getByText('No signal')).toHaveClass('text-stop-soft');
    expect(screen.getByRole('button', { name: 'Stop cue 1' })).toBeEnabled();
    first.unmount();

    // Fading out it has a time left, but still nothing to jump in.
    const second = await renderUi(RunningRow, {
      running: { ...playing, dry: false, remaining: 2, fading_out: 'stop' as const },
    });
    expect(second.container).toHaveTextContent('−2.0 s');
    expect(fill(second.container)).toHaveClass('bg-fade');
    expect(second.container.firstElementChild).not.toHaveClass('bg-row-vamp');
    expect(screen.queryByRole('group')).toBeNull();
    expect(screen.queryByText('No signal')).toBeNull();
    second.unmount();

    await renderUi(RunningRow, { running: active('timed') });
    expect(screen.getByRole('group')).toBeInTheDocument();
  });

  it('does not take a double tap on "Fade" for a change of mind', async () => {
    await loadShow(view([sound('s', { number: '1' })]), runtime({ active: [active('s')] }));
    asControl();
    const { user } = await renderUi(ActiveCues);
    await user.click(screen.getByRole('button', { name: 'Fade out cue 1' }));
    await backend.state(runtime({ active: [active('s', { fading_out: 'stop' })] }));
    await user.click(screen.getByRole('button', { name: 'Keep cue 1 running' }));
    expect(backend.actions).toEqual([{ action: 'fade_cue', cue: 's' }]);
  });
});

describe('the own cue of a trigger', () => {
  it('shows whose trigger it is instead of a number and is named by its title', async () => {
    const music = sound('Rain', { number: '12' });
    await loadShow(view([music], { show: { triggered: [{ of: music.id, cue: sound('Thunder') }] } }), runtime());
    await renderUi(RunningRow, { running: active('Thunder') });
    expect(screen.getByRole('img', { name: 'Trigger of 12' })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: /^Stop .*Thunder/ })).toBeInTheDocument();
  });
});

describe('a soundboard sound', () => {
  it('shows the soundboard icon with its page instead of a number and is named by its title', async () => {
    await loadShow(view([], { show: { board: [{ name: 'Stings', cues: [sound('Thunder')] }] } }), runtime());
    await renderUi(RunningRow, { running: active('Thunder') });
    expect(screen.getByRole('img', { name: 'Soundboard, page “Stings”' })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: /^Stop .*Thunder/ })).toBeInTheDocument();
  });
});
