<script lang="ts">
  import SquaresFour from '~icons/ph/squares-four-bold';
  import { Tooltip } from '$lib/components/ui/tooltip';

  import type { CueId } from '../../lib/api';
  import { t } from '../../lib/i18n/index.svelte';
  import { boardPageOf, cueById } from '../../lib/store.svelte';

  // The cue's number; a soundboard button's own cue has none and shows where it belongs instead.
  let { cue, class: tone = 'text-primary' }: { cue: CueId; class?: string } = $props();

  const page = $derived(boardPageOf(cue));
</script>

{#if page !== undefined}
  {const label = $derived(t('board.page_of', { page }))}
  <Tooltip tip={label}>
    {#snippet child({ props })}
      <span {...props} role="img" aria-label={label} class="flex shrink-0 text-muted-foreground">
        <SquaresFour class="size-4" />
      </span>
    {/snippet}
  </Tooltip>
{:else}
  <span class={['font-mono font-semibold', tone]}>{cueById(cue)?.number}</span>
{/if}
