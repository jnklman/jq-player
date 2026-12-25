<script lang="ts">
  import { tick } from 'svelte';

  import ClockCountdown from '~icons/ph/clock-countdown-bold';
  import CrosshairSimple from '~icons/ph/crosshair-simple-bold';
  import Headphones from '~icons/ph/headphones-bold';
  import Play from '~icons/ph/play-fill';
  import Prohibit from '~icons/ph/prohibit-bold';
  import Warning from '~icons/ph/warning-bold';
  import { Button } from '$lib/components/ui/button';
  import { Tooltip } from '$lib/components/ui/tooltip';

  import PanelFrame from './components/layout/PanelFrame.svelte';
  import Numbers from './components/Numbers.svelte';
  import { api, type Cue, type CueId } from './lib/api';
  import { typeColors, typeLabel } from './lib/control';
  import { isPlaceholder } from './lib/cue';
  import { chainArrow, cueStatus, isQueued, rowRunning } from './lib/cueStatus';
  import { t } from './lib/i18n/index.svelte';
  import { plainText } from './lib/richText';
  import { attempt, canControl, cueById, cues, isRunning, ui } from './lib/store.svelte';
  import { bar, empty } from './lib/ui';
  import PreviewPlayer from './PreviewPlayer.svelte';

  // The cue list for a touch screen: two lines a cue, the playhead marked, following it unless the operator
  // scrolls. Tapping a cue only picks it here (never on the host); the bar below can put the playhead on it or GO from
  // it, only for a device that operates, so a stray tap starts nothing (it takes the bar's button). A device the host lets preview plays a sound cue on itself
  // (rendered by the host, see `api.localPreview`), in a player under the bar.

  const list = $derived(cues());
  const playhead = $derived(ui.runtime?.playhead ?? null);
  const headIndex = $derived(list.findIndex((cue) => cue.id === playhead));

  let picked = $state<CueId | null>(null);
  const pickedCue = $derived(cueById(picked));
  // A picked cue that is gone (deleted on the host) is forgotten.
  $effect(() => {
    if (picked && !pickedCue) picked = null;
  });
  const operates = $derived(ui.remote?.role === 'control');

  const mayPreview = $derived(ui.remote?.preview ?? false);
  const previewable = $derived(pickedCue?.type === 'sound' && !isPlaceholder(pickedCue));
  /** Refused now: a cue runs (as the host's settings say). */
  const previewBusy = $derived(ui.runtime?.preview_busy ?? false);
  /** The cue being previewed here and its WAV. */
  let listening = $state<{ cue: CueId; id: string; url: string; duration: number } | null>(null);
  let asking = $state(false);
  const listened = $derived(cueById(listening?.cue));
  // The host took the leave back.
  $effect(() => {
    if (!mayPreview) listening = null;
  });

  async function listen() {
    const cue = picked;
    if (!cue) return;
    asking = true;
    const found = await attempt(api.localPreview(cue));
    asking = false;
    if (!found) return;
    listening = { cue, id: found.id, url: found.url, duration: found.duration };
  }

  let scroller = $state<HTMLElement>();
  /** The list keeps the playhead in view until the operator scrolls it. */
  let following = $state(true);

  async function reveal(id: CueId | null, behavior: ScrollBehavior = 'smooth') {
    await tick();
    if (!id || !scroller) return;
    scroller.querySelector<HTMLElement>(`[data-remote-cue="${id}"]`)?.scrollIntoView({ block: 'center', behavior });
  }

  $effect(() => {
    if (following) void reveal(playhead);
  });

  function follow() {
    following = true;
    void reveal(playhead);
  }

  function rowClass(cue: Cue, index: number) {
    const status = cueStatus(cue, isRunning(cue));
    return [
      'w-full border-b border-line px-3 py-2 text-left',
      // Tinted like the app's list (whose tint also wins over the others), with a stronger outline for a glance.
      cue.id === playhead
        ? 'bg-row-next outline-2 -outline-offset-2 outline-primary'
        : status.vamp
          ? 'bg-row-vamp'
          : rowRunning(cue)
            ? 'bg-row-running'
            : cue.id === picked
              ? 'bg-selected'
              : '',
      // Above the playhead and over.
      headIndex >= 0 && index < headIndex && !rowRunning(cue) && !isQueued(cue) && 'text-muted-foreground',
    ];
  }

  /** Puts the playhead on the picked cue; the pick has done its job and is let go (closing the bar). */
  function setNext() {
    if (!picked) return;
    void api.action({ action: 'set_playhead', cue: picked }).catch(() => {});
    picked = null;
  }

  /** Puts the playhead on the picked cue and GOes, as one GO (the GO lockout refuses it as a whole); the pick is let
   * go. */
  function goFrom() {
    if (!picked) return;
    void api.action({ action: 'go_cue', cue: picked }).catch(() => {});
    picked = null;
  }
</script>

<PanelFrame title={t('cuelist.title')}>
  {#snippet actions()}
    {#if !following}
      <!-- No higher than the title line, so the header keeps its height. -->
      <Button size="xs" variant="ghost" class="-my-0.5" onclick={follow}>
        <CrosshairSimple class="size-3.5" />{t('remote.to_playhead')}
      </Button>
    {/if}
  {/snippet}
  <div
    bind:this={scroller}
    class="min-h-0 flex-1 overflow-y-auto overscroll-contain"
    role="listbox"
    tabindex="-1"
    aria-label={t('cuelist.title')}
    onwheel={() => (following = false)}
    ontouchmove={() => (following = false)}
  >
    {#each list as cue, index (cue.id)}
      {#if cue.type === 'scene'}
        <div
          class="sticky top-0 z-1 border-b border-line-strong bg-panel-2 px-3 py-1.5 text-[13px] font-semibold"
          style:box-shadow={cue.color ? `inset 6px 0 0 ${cue.color}` : undefined}
          data-remote-cue={cue.id}
        >
          {cue.title || t('group.untitled')}
        </div>
      {:else}
        {const status = $derived(cueStatus(cue, isRunning(cue)))}
        {const arrow = $derived(chainArrow(cue, list[index + 1]))}
        <button
          type="button"
          class={rowClass(cue, index)}
          style:box-shadow={cue.color ? `inset 6px 0 0 ${cue.color}` : undefined}
          data-remote-cue={cue.id}
          role="option"
          aria-selected={cue.id === picked}
          onclick={() => (picked = picked === cue.id ? null : cue.id)}
        >
          <span class="flex min-w-0 items-center gap-2">
            <span class="w-4 shrink-0 text-primary">
              {#if cue.id === playhead}
                <Play class="size-3.5" />
              {:else if isQueued(cue)}
                <ClockCountdown class="size-3.5 opacity-70" />
              {/if}
            </span>
            <span class={['shrink-0 font-mono font-semibold', cue.disarmed && 'text-dim']}>{cue.number}</span>
            <span class={['min-w-0 grow truncate font-medium', cue.disarmed && 'text-dim line-through']}>
              {cue.title || t('group.untitled')}
            </span>
            {#if cue.disarmed}
              <span role="img" aria-label={t('cuerow.disarmed_tip')} class="shrink-0 text-dim">
                <Prohibit class="size-3.5" />
              </span>
            {/if}
            {#if ui.view?.cue_info[cue.id]?.warning}<Warning class="size-3.5 shrink-0 text-stop-soft" />{/if}
            <span class="shrink-0 text-xs font-semibold {typeColors[cue.type]}">{typeLabel(cue)}</span>
          </span>
          <span class="mt-0.5 flex min-w-0 items-center gap-2 pl-6 text-xs text-fg-2">
            <span
              class={[
                'min-w-0 truncate font-mono',
                (status.bad || status.dry) && 'text-stop-soft',
                status.warn && 'font-semibold text-fade',
              ]}
            >
              {status.text}
            </span>
            {#if status.info}
              <!-- On two lines where it is long (the levels of a fade), so the target beside it can still be read. -->
              <span
                class={[
                  'line-clamp-2 max-w-1/2 shrink-0 font-semibold wrap-break-word',
                  status.paused
                    ? 'text-pause-soft'
                    : status.fadingOut
                      ? 'text-fade'
                      : status.dry
                        ? 'text-stop-soft'
                        : 'text-primary',
                ]}
              >
                <Numbers text={status.info} />
              </span>
            {/if}
            <span class="grow"></span>
            {#if arrow}<span class="shrink-0 text-[11px] text-muted-foreground">↓ {arrow}</span>{/if}
          </span>
          {#if status.progress != null}
            <span class="{bar} mt-1 ml-6">
              <span
                class={[
                  'block h-full w-full origin-left',
                  status.paused
                    ? 'bg-pause'
                    : status.fadingOut
                      ? 'bg-fade'
                      : status.silent
                        ? 'bg-vamp-soft/50'
                        : status.vamp
                          ? 'bg-vamp'
                          : 'bg-progress',
                ]}
                style:transform="scaleX({status.progress})"
              ></span>
            </span>
          {/if}
          {#if cue.notes}
            <span class="mt-0.5 block truncate pl-6 text-xs text-muted-foreground">
              {plainText(cue.notes.split('\n')[0])}
            </span>
          {/if}
        </button>
      {/if}
    {:else}
      <div class={empty}>{t('transport.no_cues')}</div>
    {/each}
  </div>
  {#if pickedCue && (operates || (mayPreview && previewable))}
    <div class="flex flex-wrap items-center gap-2 border-t border-line px-3 py-2">
      <span class="min-w-0 grow truncate text-[13px] font-semibold">
        <span class="font-mono">{pickedCue.number}</span>
        {pickedCue.title || t('group.untitled')}
      </span>
      {#if mayPreview && previewable}
        <Tooltip tip={previewBusy ? t('error.remote_preview_busy') : null}>
          {#snippet child({ props })}
            <span {...props}>
              <Button
                size="sm"
                variant="outline"
                disabled={asking || previewBusy || !ui.remote?.connected}
                onclick={listen}
              >
                <Headphones class="size-3.5" />{t('remote.listen')}
              </Button>
            </span>
          {/snippet}
        </Tooltip>
      {/if}
      {#if operates}
        <Button size="sm" disabled={!canControl()} onclick={setNext}>{t('remote.set_next')}</Button>
        <Button size="sm" variant="go" class="font-bold" disabled={!canControl()} onclick={goFrom}>
          {t('remote.go_from')}
        </Button>
      {/if}
    </div>
  {/if}
  {#if listening}
    {const name = $derived(listened ? `${listened.number} ${listened.title || t('group.untitled')}`.trim() : '')}
    <!-- A new preview (also of the same cue) starts with a player of its own. -->
    {#key listening.url}
      <PreviewPlayer
        id={listening.id}
        url={listening.url}
        duration={listening.duration}
        {name}
        onclose={() => (listening = null)}
      />
    {/key}
  {/if}
</PanelFrame>
