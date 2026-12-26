<script lang="ts">
  import { untrack } from 'svelte';
  import { MediaQuery } from 'svelte/reactivity';

  import Reset from '~icons/ph/arrow-counter-clockwise-bold';
  import Arrange from '~icons/ph/arrows-out-cardinal-bold';
  import Check from '~icons/ph/check-bold';
  import Monitor from '~icons/ph/monitor-bold';
  import { Button, buttonVariants } from '$lib/components/ui/button';
  import * as ToggleGroup from '$lib/components/ui/toggle-group';
  import { Tooltip } from '$lib/components/ui/tooltip';

  import { api, type BoardCell, type ButtonId, type SoundboardButton } from '../../lib/api';
  import { arranged, cellsOf } from '../../lib/board';
  import { isDown, KEY_FINGER, press, release, releaseAll } from '../../lib/holds.svelte';
  import { t } from '../../lib/i18n/index.svelte';
  import { onPress, OWN_POINTERS, type Point, Pointers } from '../../lib/pointers';
  import {
    act,
    arrangedAny,
    followsProgram,
    lookOf,
    moveButton,
    openPage,
    ownCells,
    pageName,
    resetBoard,
    setFollows,
    soundboard,
    turnTo,
  } from '../../lib/soundboard.svelte';
  import { canControl, isRunning, ui } from '../../lib/store.svelte';
  import { hint, tw } from '../../lib/ui';
  import PanelFrame from '../layout/PanelFrame.svelte';
  import BoardButton from './BoardButton.svelte';

  // The soundboard on the device: a page's grid as in the program (arranged as this device has it), on a phone its
  // buttons in three columns in the same order. A button acts as a finger comes down and is held until that finger lifts,
  // each finger by itself (`Pointers`, `holds`). "Arrange" is a mode: there the buttons move and do not act.

  const pages = $derived(soundboard()?.pages ?? []);
  const page = $derived(openPage());
  const pageId = $derived(page?.id);
  const buttons = $derived(page ? arranged(page, ownCells(page.id)) : []);
  const operates = $derived(canControl());

  const grid = new MediaQuery('(min-width: 40rem)');

  const sounding = $derived((ui.view?.show.board ?? []).some((each) => each.cues.some(isRunning)));
  /** How many of a page's own cues run. */
  const running = (buttonsOf: SoundboardButton[]) =>
    buttonsOf.filter((button) => 'cue' in button && lookOf(button).progress !== null).length;

  // Whether the buttons scroll: then a finger that moves at once scrolls instead of pressing.
  let area = $state({ height: 0, width: 0 });
  let content = $state({ height: 0, width: 0 });
  const scrolls = $derived(content.height > area.height + 1 || content.width > area.width + 1);

  // --- Pressing ---

  function pressed(button: SoundboardButton, finger: number) {
    const { cue, action } = lookOf(button);
    press(finger, button.id, cue);
    if (action) act(action);
  }

  const fingers = new Pointers<SoundboardButton>({ press: pressed, end: (_, finger) => release(finger) });

  // Locked, offline, no longer allowed to: nothing is held any more.
  $effect(() => {
    if (operates) return;
    untrack(() => {
      fingers.endAll();
      releaseAll();
    });
    arranging = false;
  });
  $effect(() => () => releaseAll());

  function keyDown(event: KeyboardEvent, button: SoundboardButton) {
    if (event.key !== 'Enter') return;
    event.preventDefault();
    if (!event.repeat) pressed(button, KEY_FINGER);
  }

  /** A click no pointer made (Space, a screen reader): a press nothing holds. */
  function clicked(event: MouseEvent, button: SoundboardButton) {
    if (event.detail !== 0) return;
    const { cue, action } = lookOf(button);
    if (cue) void api.action({ action: 'start_cue', cue }).catch(() => {});
    else if (action) act(action);
  }

  // --- Arranging ---

  interface Spot {
    cell: BoardCell;
    button: ButtonId | null;
  }

  let arranging = $state(false);
  /** The button tapped to be moved. */
  let picked = $state<ButtonId | null>(null);
  /** The button a finger drags, from where, how far and over which cell. */
  let drag = $state<{ finger: number; button: ButtonId; from: Point; by: Point; over: string | null } | null>(null);
  /** From here on a finger drags, in px. */
  const DRAG = 8;

  $effect(() => {
    // Another page, or the mode left or entered: what was under way is over.
    void [pageId, arranging];
    untrack(() => {
      movers.endAll();
      picked = null;
      drag = null;
    });
  });

  const cellKey = ({ column, row }: BoardCell) => `${column},${row}`;

  function cellUnder({ x, y }: Point): string | null {
    const spot = document.elementFromPoint(x, y)?.closest<HTMLElement>('[data-cell]');
    return spot?.dataset.cell ?? null;
  }

  /** The button picked before goes where was tapped; else a tapped button is picked. */
  function tapped({ cell, button }: Spot) {
    if (page && picked && picked !== button) {
      moveButton(page, picked, cell);
      picked = null;
    } else picked = picked === button ? null : button;
  }

  const movers = new Pointers<Spot>({
    press({ button }, finger, from) {
      if (button && !drag) drag = { finger, button, from, by: { x: 0, y: 0 }, over: null };
    },
    move(_, finger, at) {
      if (drag?.finger !== finger) return;
      const by = { x: at.x - drag.from.x, y: at.y - drag.from.y };
      if (drag.over === null && Math.hypot(by.x, by.y) < DRAG) return;
      drag = { ...drag, by, over: cellUnder(at) ?? '' };
    },
    end(spot, finger, cancelled) {
      const dragged = drag?.finger === finger ? drag : null;
      if (dragged) drag = null;
      if (cancelled) return;
      if (!dragged || dragged.over === null) {
        // Another finger's tap while one drags does nothing.
        if (!drag) tapped(spot);
        return;
      }
      const to = page && cellsOf(page).find((cell) => cellKey(cell) === dragged.over);
      picked = null;
      if (page && to && cellKey(to) !== cellKey(spot.cell)) moveButton(page, dragged.button, to);
    },
  });

  const tool = tw`min-h-8 px-3 text-xs font-semibold`;
  /** Around a button and the ledge below it, over both but under what is dragged. */
  const ring = tw`relative after:pointer-events-none after:absolute after:-inset-x-1 after:-top-1 after:-bottom-2 after:z-5 after:rounded-xl after:border-2 after:border-primary`;
</script>

{#snippet actions()}
  <div class="flex flex-wrap items-center justify-end gap-1.5">
    {#if arranging && page}
      {#if grid.current}
        <Button class={tool} disabled={!ownCells(page.id)} onclick={() => page && resetBoard(page.id)}>
          {t('remote.arrange_reset_page')}
        </Button>
        {#if pages.length > 1}
          <Button class={tool} disabled={!arrangedAny()} onclick={() => resetBoard(null)}>
            {t('remote.arrange_reset_all')}
          </Button>
        {/if}
      {:else}
        <!-- A phone has room for the open page's only. -->
        <Tooltip
          tip={t('remote.arrange_reset_page')}
          aria-label={t('remote.arrange_reset_page')}
          class={buttonVariants({ size: 'icon' })}
          disabled={!ownCells(page.id)}
          onclick={() => page && resetBoard(page.id)}
        >
          <Reset />
        </Tooltip>
      {/if}
      <Tooltip
        tip={t('remote.arrange_done')}
        aria-label={t('remote.arrange_done')}
        class={buttonVariants({ size: 'icon', variant: 'default' })}
        onclick={() => (arranging = false)}
      >
        <Check />
      </Tooltip>
    {:else}
      <Tooltip
        tip={t('board.fade_tip')}
        aria-label={t('board.fade')}
        class={buttonVariants({ class: [tool, 'touch-none border-fade-line bg-transparent text-fade'] })}
        disabled={!operates || !sounding}
        {...onPress(() => api.action({ action: 'fade_board' }))}
      >
        {t('type.fade')}
      </Tooltip>
      <Tooltip
        tip={t('board.stop_tip')}
        aria-label={t('board.stop')}
        class={buttonVariants({ class: [tool, 'touch-none border-stop-line bg-transparent text-stop-soft'] })}
        disabled={!operates || !sounding}
        {...onPress(() => api.action({ action: 'stop_board' }))}
      >
        {t('type.stop')}
      </Tooltip>
      {#if pages.length > 1}
        <Tooltip
          tip={t('remote.follow_page')}
          aria-label={t('remote.follow_page')}
          aria-pressed={followsProgram()}
          class={buttonVariants({ size: 'icon', variant: followsProgram() ? 'default' : 'outline' })}
          onclick={() => setFollows(!followsProgram())}
        >
          <Monitor />
        </Tooltip>
      {/if}
      <Tooltip
        tip={t('remote.arrange')}
        aria-label={t('remote.arrange')}
        class={buttonVariants({ size: 'icon' })}
        disabled={!operates}
        onclick={() => (arranging = true)}
      >
        <Arrange />
      </Tooltip>
    {/if}
  </div>
{/snippet}

{#snippet spot(cell: BoardCell, button: SoundboardButton | undefined)}
  {const key = $derived(cellKey(cell))}
  {const dragged = $derived(!!button && drag?.button === button.id && drag.over !== null)}
  <!-- Its place stays; what is dragged moves out of it. -->
  <div
    data-cell={key}
    class={['min-h-0 min-w-0', (drag?.over === key || (button && picked === button.id)) && ring]}
    style={grid.current ? `grid-area:${cell.row + 1}/${cell.column + 1}` : undefined}
  >
    {#if !button}
      {#if arranging}
        <button
          type="button"
          {...{ [OWN_POINTERS]: '' }}
          aria-label={t('board.empty_cell', { column: cell.column + 1, row: cell.row + 1 })}
          class="size-full rounded-lg border border-dashed border-line-strong"
          onpointerdown={(event) => movers.down(event, { cell, button: null }, scrolls)}
          onclick={(event) => event.detail === 0 && tapped({ cell, button: null })}
        ></button>
      {:else}
        <div class="size-full rounded-lg border border-row-line"></div>
      {/if}
    {:else if arranging}
      <div
        class={['size-full', dragged && 'pointer-events-none relative z-10']}
        style={dragged ? `translate:${drag?.by.x}px ${drag?.by.y}px` : undefined}
      >
        <BoardButton
          look={lookOf(button)}
          aria-pressed={picked === button.id}
          onpointerdown={(event) => movers.down(event, { cell, button: button.id }, scrolls)}
          onclick={(event) => event.detail === 0 && tapped({ cell, button: button.id })}
        />
      </div>
    {:else}
      <BoardButton
        look={lookOf(button)}
        down={isDown(button.id)}
        disabled={!operates}
        onpointerdown={(event) => fingers.down(event, button, scrolls)}
        onmousedown={(event) => event.preventDefault()}
        onkeydown={(event) => keyDown(event, button)}
        onkeyup={(event) => event.key === 'Enter' && release(KEY_FINGER)}
        onblur={() => release(KEY_FINGER)}
        onclick={(event) => clicked(event, button)}
      />
    {/if}
  </div>
{/snippet}

<PanelFrame title={arranging ? t('remote.arrange') : t('board.title')} label={t('board.title')} {actions}>
  {#if pages.length > 1 && page}
    <div class="flex-none overflow-x-auto px-3 pt-2">
      <ToggleGroup.Root
        type="single"
        value={page.id}
        onValueChange={(id) => id && turnTo(id)}
        aria-label={t('board.pages')}
      >
        {#each pages as each, index (each.id)}
          {const count = $derived(running(each.buttons))}
          <ToggleGroup.Item value={each.id} class="px-3 text-xs">
            {#if each.color}
              <span class="size-2 shrink-0 rounded-full" style="background:{each.color}"></span>
            {/if}
            {pageName(each, index)}
            {#if count}
              <span class="min-w-4.5 rounded-full bg-go-bg px-1 text-center font-mono text-[11px] text-fg">
                {count}
              </span>
            {/if}
          </ToggleGroup.Item>
        {/each}
      </ToggleGroup.Root>
    </div>
  {/if}
  {#if arranging}<p class="{hint} flex-none px-4 pt-2">{t('remote.arrange_hint')}</p>{/if}
  <!-- Nothing but the buttons takes a finger here: no zoom, no menu of a long press, no pull to reload. -->
  <div
    class={['min-h-0 flex-1 overflow-auto overscroll-contain', scrolls ? 'touch-pan-x touch-pan-y' : 'touch-none']}
    bind:clientHeight={area.height}
    bind:clientWidth={area.width}
    {@attach fingers.guard}
    {@attach movers.guard}
  >
    {#if page}
      <div
        class={['grid gap-3 p-3 pb-4', grid.current ? 'min-h-full min-w-fit' : 'auto-rows-[4.75rem] grid-cols-3']}
        style={grid.current
          ? `grid-template-columns:repeat(${page.columns},minmax(5.75rem,1fr));grid-template-rows:repeat(${page.rows},minmax(4rem,1fr))`
          : undefined}
        bind:offsetHeight={content.height}
        bind:offsetWidth={content.width}
      >
        {#if grid.current}
          {#each cellsOf(page) as cell (cellKey(cell))}
            {@render spot(
              cell,
              buttons.find((button) => cellKey(button) === cellKey(cell)),
            )}
          {/each}
        {:else}
          {#each buttons as button (button.id)}{@render spot(button, button)}{/each}
        {/if}
      </div>
    {/if}
  </div>
</PanelFrame>
