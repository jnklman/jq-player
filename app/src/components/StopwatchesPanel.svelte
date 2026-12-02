<script lang="ts">
  import ArrowCounterClockwise from '~icons/ph/arrow-counter-clockwise-bold';
  import Pause from '~icons/ph/pause-fill';
  import Play from '~icons/ph/play-fill';
  import { Button } from '$lib/components/ui/button';
  import { ScrollArea } from '$lib/components/ui/scroll-area';

  import { api } from '../lib/api';
  import { t } from '../lib/i18n/index.svelte';
  import { watchViews } from '../lib/stopwatches';
  import { attempt, canControl, ui } from '../lib/store.svelte';
  import { empty } from '../lib/ui';
  import PanelFrame from './layout/PanelFrame.svelte';

  // The show's stopwatches and countdowns large, e.g. as an overlay on the
  // second screen; the header shows them small. They run in the backend, also without the UI.
  // A row wraps the buttons under the time where both don't fit: the column is at least as wide as the time, while
  // the name (`w-0 min-w-full`) takes the column's width without widening it and is truncated.
  const watches = $derived(watchViews());
</script>

<PanelFrame title={t('stopwatches.title')}>
  <ScrollArea class="flex-1">
    {#if watches.length}
      <div class="flex flex-col gap-3 px-4 py-3">
        {#each watches as watch (watch.id)}
          <div class="flex flex-wrap items-center gap-x-4 gap-y-2">
            <div class="flex flex-1 flex-col">
              <span
                class={['w-0 min-w-full truncate text-[13px] font-semibold', !watch.running && 'text-muted-foreground']}
              >
                {watch.name}{#if watch.overtime}<span class="font-normal text-stop-soft">
                    · {t('stopwatches.overtime')}
                  </span>{/if}
              </span>
              <span
                class={[
                  'font-mono text-4xl leading-tight font-semibold tabular-nums',
                  watch.overtime ? 'text-stop-soft' : watch.running ? 'text-fg' : 'text-muted-foreground',
                ]}
              >
                {watch.time}
              </span>
            </div>
            <div class="flex flex-wrap gap-1.5">
              {#if watch.running}
                <Button disabled={!canControl()} onclick={() => attempt(api.stopwatch(watch.id, 'stop'))}>
                  <Pause class="size-3.5" />
                  {t('stopwatch_action.stop')}
                </Button>
              {:else}
                <Button disabled={!canControl()} onclick={() => attempt(api.stopwatch(watch.id, 'start'))}>
                  <Play class="size-3.5" />
                  {t('stopwatch_action.start')}
                </Button>
              {/if}
              <Button disabled={!canControl()} onclick={() => attempt(api.stopwatch(watch.id, 'restart'))}>
                {t('stopwatches.restart')}
              </Button>
              <Button
                variant="ghost"
                disabled={!canControl()}
                onclick={() => attempt(api.stopwatch(watch.id, 'reset'))}
              >
                <ArrowCounterClockwise class="size-3.5" />
                {t('common.reset')}
              </Button>
            </div>
          </div>
        {/each}
      </div>
    {:else}
      <div class={empty}>
        {t('stopwatches.none')}
        <!-- Creating them is editing: not on the remote page. -->
        {#if !ui.remote}
          <Button variant="link" class="min-h-0 p-0 text-[13px]" onclick={() => (ui.stopwatchesOpen = true)}>
            {t('stopwatches.create')}
          </Button>
        {/if}
      </div>
    {/if}
  </ScrollArea>
</PanelFrame>
