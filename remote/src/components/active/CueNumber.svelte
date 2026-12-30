<script lang="ts">
  import SquaresFour from '~icons/ph/squares-four-bold';
  import Waveform from '~icons/ph/waveform-bold';
  import { Tooltip } from '$lib/components/ui/tooltip';

  import type { CueId } from '../../lib/api';
  import { t } from '../../lib/i18n/index.svelte';
  import { boardPageOf, cueById, cueLabel, triggerOf } from '../../lib/store.svelte';

  // The cue's number; the own cue of a soundboard button or a trigger has none and shows where it belongs instead.
  let { cue, class: tone = 'text-primary' }: { cue: CueId; class?: string } = $props();

  const page = $derived(boardPageOf(cue));
  const trigger = $derived(triggerOf(cue));
  const place = $derived.by(() => {
    if (trigger) return t('triggers.of', { cue: cueLabel(trigger) });
    return page === undefined ? undefined : t('board.page_of', { page });
  });
</script>

{#if place !== undefined}
  <Tooltip tip={place}>
    {#snippet child({ props })}
      <span {...props} role="img" aria-label={place} class="flex shrink-0 text-muted-foreground">
        {#if trigger}
          <Waveform class="size-4" />
        {:else}
          <SquaresFour class="size-4" />
        {/if}
      </span>
    {/snippet}
  </Tooltip>
{:else}
  <span class={['font-mono font-semibold', tone]}>{cueById(cue)?.number}</span>
{/if}
