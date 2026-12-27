<script lang="ts">
  import { MediaQuery } from 'svelte/reactivity';

  import Keyboard from '~icons/ph/keyboard-bold';
  import LockSimple from '~icons/ph/lock-simple-bold';
  import LockSimpleOpen from '~icons/ph/lock-simple-open-bold';
  import WifiSlash from '~icons/ph/wifi-slash-bold';
  import { Badge } from '$lib/components/ui/badge';
  import { Button } from '$lib/components/ui/button';
  import * as ToggleGroup from '$lib/components/ui/toggle-group';
  import * as Tooltip from '$lib/components/ui/tooltip';

  import ActiveCues from './components/active/ActiveCues.svelte';
  import Soundboard from './components/board/Soundboard.svelte';
  import Notices from './components/Notices.svelte';
  import PlayheadCue from './components/PlayheadCue.svelte';
  import StopwatchesPanel from './components/StopwatchesPanel.svelte';
  import Transport from './components/Transport.svelte';
  import JoinView from './JoinView.svelte';
  import { onRemoteKey } from './keys';
  import KeysDialog from './KeysDialog.svelte';
  import { i18n, t, type TextKey } from './lib/i18n/index.svelte';
  import { keyboard } from './lib/keys.svelte';
  import { tapWithEveryFinger } from './lib/pointers';
  import { soundboard } from './lib/soundboard.svelte';
  import { ui } from './lib/store.svelte';
  import { remote, setLocked } from './remote.svelte';
  import RemoteCueList from './RemoteCueList.svelte';

  // The remote page: a status bar, then the panels laid out by the screen, every panel reachable on every size. Up to
  // a tablet the transport is on top and the rest in tabs (stacked panels leave each too little height under the
  // transport's buttons); a wide screen has the cue list or the soundboard on the left and the transport on the right, over the other
  // panels stacked where the screen is tall enough and in tabs where not (a tablet in landscape). Without a connection
  // everything is covered: frozen times would mislead.

  type Tab = 'active' | 'cues' | 'board' | 'playhead' | 'stopwatches';
  let tab = $state<Tab>('active');
  const allTabs = [
    { id: 'active', key: 'active.title' },
    { id: 'cues', key: 'cuelist.title' },
    { id: 'playhead', key: 'playhead.title' },
    { id: 'board', key: 'board.title' },
    { id: 'stopwatches', key: 'stopwatches.title' },
  ] as const satisfies { id: Tab; key: TextKey }[];

  const role = $derived(ui.remote?.role ?? 'pending');
  const connected = $derived(ui.remote?.connected ?? false);
  const standby = $derived(ui.runtime?.standby);
  const locked = $derived(ui.remote?.locked ?? false);
  // The device's own keys: only where it operates and has a keyboard.
  let keysOpen = $state(false);
  const keysOffered = $derived(role === 'control' && connected && !!ui.view && keyboard.present);
  $effect(() => {
    if (!keysOffered) keysOpen = false;
  });

  const hasWatches = $derived(!!ui.view?.show.stopwatches.length);

  // Tailwind's `lg`; one layout is rendered, not several hidden ones following every state.
  const wide = new MediaQuery('(min-width: 64rem)');
  const tall = new MediaQuery('(min-height: 56rem)');
  // A phone held sideways: the full transport would leave the list next to nothing.
  const low = new MediaQuery('(max-height: 30rem)');
  // The soundboard: where the device operates and the show has one.
  const hasBoard = $derived(!!soundboard());
  // On a wide screen the cue list and the soundboard share the left side and have no tab.
  let left = $state<'cues' | 'board'>('cues');
  const tabs = $derived(
    allTabs.filter(({ id }) => (id === 'cues' ? !wide.current : id !== 'board' || (hasBoard && !wide.current))),
  );
  const shown = $derived(tabs.some((item) => item.id === tab) ? tab : 'active');

  // While one finger holds a sound the others must reach every button.
  $effect(() => tapWithEveryFinger());

  let now = $state(new Date());
  $effect(() => {
    const timer = setInterval(() => (now = new Date()), 1000);
    return () => clearInterval(timer);
  });
  const clock = $derived(
    now.toLocaleTimeString(i18n.locale, { hour: '2-digit', minute: '2-digit', second: '2-digit' }),
  );
</script>

<svelte:window onkeydown={onRemoteKey} />

{#snippet tabbed()}
  <ToggleGroup.Root
    type="single"
    value={shown}
    onValueChange={(value) => value && (tab = value as Tab)}
    class="w-full flex-none [scrollbar-width:none] overflow-x-auto"
    aria-label={t('remote.views')}
  >
    {#each tabs as item (item.id)}
      <ToggleGroup.Item value={item.id} class="flex-[1_0_auto] px-2 text-xs">
        {t(item.key)}
      </ToggleGroup.Item>
    {/each}
  </ToggleGroup.Root>
  <div class="min-h-0 flex-1">
    {#if shown === 'active'}
      <ActiveCues />
    {:else if shown === 'cues'}
      <RemoteCueList />
    {:else if shown === 'board'}
      <Soundboard />
    {:else if shown === 'playhead'}
      <PlayheadCue />
    {:else}
      <StopwatchesPanel />
    {/if}
  </div>
{/snippet}

<Tooltip.Provider delayDuration={500} ignoreNonKeyboardFocus>
  <div class="flex h-dvh touch-manipulation flex-col bg-canvas text-fg [-webkit-tap-highlight-color:transparent]">
    {#if remote.phase === 'starting'}
      <div class="m-auto p-4 text-center text-[13px] text-muted-foreground">
        {remote.unreachable ? t('remote.unreachable') : t('remote.connecting')}
      </div>
    {:else if remote.phase === 'join'}
      <JoinView />
    {:else}
      <header class="flex items-center gap-3 border-b border-line bg-panel px-4 py-2">
        <span class="min-w-0 grow truncate text-sm font-semibold">{ui.view?.name ?? 'jQ Player'}</span>
        <Badge variant="outline" class={connected ? 'text-go' : 'text-stop-soft'}>
          {connected ? t('remote.connected') : t('remote.disconnected_short')}
        </Badge>
        {#if ui.runtime?.computer}
          <span class="max-w-32 truncate text-xs text-muted-foreground">{ui.runtime.computer}</span>
        {/if}
        {#if standby}
          <Badge variant="outline" class="text-fade">{t(`remote.standby.${standby}`)}</Badge>
        {:else}
          <Badge variant="outline" class="hidden sm:inline-flex">{t(`remote.role.${role}`)}</Badge>
        {/if}
        {#if keysOffered}
          <Button size="sm" variant="outline" aria-label={t('remote.keys_title')} onclick={() => (keysOpen = true)}>
            <Keyboard class="size-3.5" />
            <span class="hidden sm:inline">{t('remote.keys')}</span>
          </Button>
        {/if}
        {#if role === 'control'}
          <Button
            size="sm"
            variant={locked ? 'default' : 'outline'}
            aria-pressed={locked}
            onclick={() => setLocked(!locked)}
          >
            {#if locked}<LockSimple class="size-3.5" />{:else}<LockSimpleOpen class="size-3.5" />{/if}
            <span class="hidden sm:inline">{locked ? t('remote.unlock') : t('remote.lock')}</span>
          </Button>
        {/if}
        <span class="shrink-0 font-mono text-sm text-fg-2 tabular-nums">{clock}</span>
      </header>

      <main class="relative flex min-h-0 flex-1 flex-col">
        {#if role === 'pending'}
          <div class="m-auto max-w-md p-4 text-center">
            <h1 class="mb-2 text-lg font-semibold">{t('remote.waiting_title')}</h1>
            <p class="text-[13px] text-muted-foreground">{t('remote.waiting_text', { name: remote.name })}</p>
          </div>
        {:else if !ui.started}
          <div class="m-auto p-4 text-[13px] text-muted-foreground">{t('remote.connecting')}</div>
        {:else if !ui.view}
          <div class="m-auto p-4 text-[13px] text-muted-foreground">{t('remote.no_show')}</div>
        {:else}
          {#if wide.current}
            <!-- Wide: cue list or soundboard left, the transport and the rest on the right. -->
            <div class="grid min-h-0 flex-1 grid-cols-[minmax(0,3fr)_minmax(0,2fr)] gap-2 p-2">
              <div class="flex min-h-0 min-w-0 flex-col gap-2">
                {#if hasBoard}
                  <ToggleGroup.Root
                    type="single"
                    value={left}
                    onValueChange={(value) => value && (left = value as typeof left)}
                    aria-label={t('remote.views')}
                  >
                    <ToggleGroup.Item value="cues" class="px-4 text-xs">{t('cuelist.title')}</ToggleGroup.Item>
                    <ToggleGroup.Item value="board" class="px-4 text-xs">{t('board.title')}</ToggleGroup.Item>
                  </ToggleGroup.Root>
                {/if}
                <div class="min-h-0 flex-1">
                  {#if hasBoard && left === 'board'}<Soundboard />{:else}<RemoteCueList />{/if}
                </div>
              </div>
              <div class="flex min-h-0 flex-col gap-2">
                <div class="flex-none"><Transport /></div>
                {#if tall.current}
                  <!-- Shares of what the transport leaves, not of the column: a fixed basis left the running cues
                       nothing under a tall transport. -->
                  <div class="min-h-0 flex-[2_1_0]"><ActiveCues /></div>
                  {#if hasWatches}<div class="min-h-0 flex-[1_1_0]"><StopwatchesPanel /></div>{/if}
                  <div class="min-h-0 flex-[1_1_0]"><PlayheadCue /></div>
                {:else}
                  {@render tabbed()}
                {/if}
              </div>
            </div>
          {:else}
            <!-- Phone and tablet: transport on top (low above the soundboard and on a low screen), the rest in tabs. -->
            <div class="flex min-h-0 flex-1 flex-col gap-2 p-2">
              <div class="flex-none"><Transport compact={shown === 'board' || low.current} /></div>
              {@render tabbed()}
            </div>
          {/if}
        {/if}

        {#if !connected}
          <div
            class="absolute inset-0 z-40 flex flex-col items-center justify-center gap-2 bg-canvas/85 p-4 text-center backdrop-blur-sm"
            role="alert"
          >
            <WifiSlash class="size-10 text-stop-soft" />
            <span class="text-lg font-semibold text-stop-soft">{t('remote.disconnected')}</span>
            <span class="text-[13px] text-muted-foreground">{t('remote.reconnecting')}</span>
          </div>
        {/if}
      </main>
    {/if}
  </div>
  {#if keysOpen}<KeysDialog onclose={() => (keysOpen = false)} />{/if}
  <Notices />
</Tooltip.Provider>
