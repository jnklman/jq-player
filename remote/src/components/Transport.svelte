<script lang="ts">
  import { untrack } from 'svelte';

  import { Badge } from '$lib/components/ui/badge';
  import { Button } from '$lib/components/ui/button';
  import { Tooltip } from '$lib/components/ui/tooltip';

  import { api } from '../lib/api';
  import { controlStatus, isControl, typeColors, typeLabel } from '../lib/control';
  import { fmtSecs } from '../lib/format';
  import { t } from '../lib/i18n/index.svelte';
  import { boundKeys, keyboard } from '../lib/keys.svelte';
  import { onPress } from '../lib/pointers';
  import { allCues, canControl, cueById, cues, globalKeys, impliedTarget, pauseResumes, ui } from '../lib/store.svelte';
  import { tw } from '../lib/ui';
  import PanelFrame from './layout/PanelFrame.svelte';

  // GO, the next cue and the global stops.

  // `compact`: one low row of buttons, so the soundboard has the room on a small screen.
  let { compact = false }: { compact?: boolean } = $props();

  const next = $derived(cueById(ui.runtime?.playhead));
  /** Past the last cue, where a GO resets the show. */
  const resets = $derived(!next && cues().length > 0 && !!ui.view?.settings.go_resets_at_end);
  const armed = $derived(ui.runtime?.playhead_armed ?? true);
  const fadeAll = $derived(ui.view?.settings.fade_all ?? 5);
  const resumes = $derived(pauseResumes());

  // Show "loading" only once arming takes noticeably long, so stepping through
  // cues doesn't flash the badge; the delay restarts with every new playhead.
  const LOADING_DELAY_MS = 400;
  const nextId = $derived(next?.id);
  let slowLoad = $state(false);
  $effect(() => {
    slowLoad = false;
    if (nextId === undefined || armed) return;
    const timer = setTimeout(() => (slowLoad = true), LOADING_DELAY_MS);
    return () => clearTimeout(timer);
  });

  // A GO dropped by the GO lockout flashes the button; the count only grows.
  const REJECTED_FLASH_MS = 400;
  const rejectedCount = $derived(ui.runtime?.go_rejected ?? 0);
  // Starts at the count of the moment the panel opens, so a panel mounted later does not flash for old rejections.
  let seenRejected = untrack(() => rejectedCount);
  let rejected = $state(false);
  $effect(() => {
    const count = rejectedCount;
    if (count <= seenRejected) {
      seenRejected = count;
      return;
    }
    seenRejected = count;
    rejected = true;
    const timer = setTimeout(() => (rejected = false), REJECTED_FLASH_MS);
    return () => clearTimeout(timer);
  });

  /** What the next cue acts on, if it is a control cue: "Fade → 3 Musik". */
  const controls = $derived.by(() => {
    if (!isControl(next) || !ui.view) return null;
    const status = controlStatus(next, impliedTarget(next), allCues(), ui.view.show, false);
    return { text: `${typeLabel(next)} ${status.text}`, color: typeColors[next.type] };
  });

  // The keys as set in the settings (or for this remote device). The pause button toggles, so a key that only pauses or only resumes counts
  // when it fits; the stop button stops at once, so without a key of its own it shows the panic key (Esc).
  // None without a physical keyboard (a phone or tablet): there they would only take room.
  const keys = $derived(globalKeys());
  const shown = (text: string) => (keyboard.present ? text : '');
  const goKeys = $derived(shown(boundKeys(keys, 'go')));
  const fadeKeys = $derived(shown(boundKeys(keys, 'fade_all')));
  const pauseKeys = $derived(shown(boundKeys(keys, 'toggle_pause_all', resumes ? 'resume_all' : 'pause_all')));
  const stopKeys = $derived(shown(boundKeys(keys, 'stop_all', 'panic')));

  // With a keyboard an unbound button keeps an empty second line, so all labels line up; without one there are no
  // keys at all, so the line is left out and the label sits in the middle.
  const hint = (text: string) => text || (keyboard.present ? '\u00a0' : '');
  const goHint = $derived(hint(rejected ? t('transport.too_fast') : goKeys));
  const pauseHint = $derived(hint(pauseKeys));
  const stopHint = $derived(hint(stopKeys));

  const sub = tw`text-xs font-medium tracking-normal`;
  // Equally wide; in a narrow panel the label wraps instead of overflowing. Under GO (portrait) they are lower and
  // smaller, so the panel doesn't take the whole height.
  const compactButton = tw`h-12 min-w-0 touch-none px-1.5 text-center text-xs leading-tight font-bold whitespace-normal sm:text-sm`;
  const stopButton = tw`min-h-16 min-w-0 touch-none px-2 text-center text-[15px] leading-tight whitespace-normal @[40rem]:min-h-24 @[40rem]:text-[17px] @[60rem]:min-w-30`;
</script>

<!-- Laid out by the panel's width: in one row where all fits; else the next cue on top and all buttons
     in a row below it; in a narrow (portrait) panel the next cue, GO and the three stop buttons in a row each. -->
{#if compact}
  <section
    class="grid grid-cols-[minmax(0,1.4fr)_repeat(3,minmax(0,1fr))] gap-2 rounded-xl border border-line bg-panel p-2"
    aria-label={t('transport.title')}
  >
    <Button
      variant="go"
      class={['h-12 min-w-0 touch-none gap-2 px-2 text-xl font-bold', rejected && 'ring-4 ring-stop-soft']}
      disabled={!(next || resets) || !canControl()}
      {...onPress(() => api.action({ action: 'go' }))}
    >
      GO{#if next?.number}<span class="truncate font-mono text-sm font-medium">{next.number}</span>{/if}
    </Button>
    <Button
      variant="fade"
      class={compactButton}
      disabled={!canControl()}
      {...onPress(() => api.action({ action: 'fade_all' }))}
    >
      {t('action.fade_all')}
    </Button>
    <Button
      variant="pause"
      class={compactButton}
      disabled={!canControl()}
      {...onPress(() => api.action({ action: 'toggle_pause_all' }))}
    >
      {resumes ? t('action.resume_all') : t('action.pause_all')}
    </Button>
    <Button
      variant="stop"
      class={compactButton}
      disabled={!canControl()}
      {...onPress(() => api.action({ action: 'stop_all' }))}
    >
      {t('action.stop_all')}
    </Button>
  </section>
{:else}
  {@render full()}
{/if}

{#snippet full()}
  <PanelFrame title={t('transport.title')} fit>
    <div class="@container">
      <div
        class="grid grid-cols-3 gap-3 px-4 py-3 @[40rem]:grid-cols-[minmax(200px,2fr)_repeat(3,minmax(0,1fr))] @[60rem]:grid-cols-[auto_minmax(0,1fr)_repeat(3,auto)]"
      >
        <Button
          variant="go"
          size="transport"
          class={[
            'col-span-3 touch-none text-[34px] tracking-[2px] @[40rem]:col-span-1 @[60rem]:min-w-50',
            rejected && 'ring-4 ring-stop-soft',
          ]}
          disabled={!(next || resets) || !canControl()}
          {...onPress(() => api.action({ action: 'go' }))}
        >
          GO{#if goHint}<span class={sub}>{goHint}</span>{/if}
        </Button>

        <!-- Fixed-height rows that never wrap, so stepping through cues doesn't shift the layout. -->
        <div
          class="order-first col-span-3 flex min-w-0 flex-col justify-center gap-1.5 rounded-xl border border-input bg-secondary px-4.5 py-3.5 @[40rem]:col-span-4 @[60rem]:order-none @[60rem]:col-span-1"
        >
          <div class="flex h-5 min-w-0 items-center gap-2">
            <span class="shrink-0 text-[11px] font-semibold tracking-[1px] text-muted-foreground uppercase">
              {t('transport.next_cue')}
            </span>
            {#if controls}
              <Tooltip tip={controls.text}>
                {#snippet child({ props })}
                  <Badge {...props} variant="outline" class="block min-w-0 truncate {controls.color}">
                    {controls.text}
                  </Badge>
                {/snippet}
              </Tooltip>
            {/if}
            {#if next && !armed && slowLoad}
              <Tooltip tip={t('transport.loading_tip')}>
                {#snippet child({ props })}
                  <Badge {...props} variant="outline" class="text-stop-soft">{t('transport.loading')}</Badge>
                {/snippet}
              </Tooltip>
            {/if}
          </div>
          <div class="flex h-9 min-w-0 items-baseline gap-3.5 leading-9">
            {#if next}
              <span class="shrink-0 font-mono text-[28px] font-semibold text-primary">{next.number}</span>
              <Tooltip tip={next.title}>
                {#snippet child({ props })}
                  <span {...props} class="min-w-0 truncate text-2xl font-semibold">
                    {next.title || t('group.untitled')}
                  </span>
                {/snippet}
              </Tooltip>
            {:else if resets}
              <span class="shrink-0 font-mono text-[28px] font-semibold text-primary">{t('cuelist.end')}</span>
              <span class="min-w-0 truncate text-2xl font-semibold">{t('transport.end_resets')}</span>
            {:else}
              <span class="truncate text-2xl font-semibold text-muted-foreground">
                {cues().length ? t('transport.end_of_list') : t('transport.no_cues')}
              </span>
            {/if}
          </div>
          <div class="h-5 truncate text-[15px] leading-5 text-fg-2">
            {next?.script_ref ?? ''}
          </div>
        </div>

        <Button
          variant="fade"
          size="transport"
          class={stopButton}
          disabled={!canControl()}
          {...onPress(() => api.action({ action: 'fade_all' }))}
        >
          {t('action.fade_all')}<span class={sub}>{fadeKeys ? `${fadeKeys} · ` : ''}{fmtSecs(fadeAll)}</span>
        </Button>
        <Button
          variant="pause"
          size="transport"
          class={stopButton}
          disabled={!canControl()}
          {...onPress(() => api.action({ action: 'toggle_pause_all' }))}
        >
          {resumes ? t('action.resume_all') : t('action.pause_all')}{#if pauseHint}<span class={sub}>
              {pauseHint}
            </span>{/if}
        </Button>
        <Button
          variant="stop"
          size="transport"
          class={stopButton}
          disabled={!canControl()}
          {...onPress(() => api.action({ action: 'stop_all' }))}
        >
          {t('action.stop_all')}{#if stopHint}<span class={sub}>{stopHint}</span>{/if}
        </Button>
      </div>
    </div>
  </PanelFrame>
{/snippet}
