<script lang="ts">
  import type { Snippet } from 'svelte';

  import { ScrollArea } from '$lib/components/ui/scroll-area';

  import { panelHead, panelTitle } from '../../lib/ui';

  // The frame of a panel: title row (optionally with actions on the right) over the content, which handles its own
  // scrolling. The title keeps its width (up to 3/5 of the row); the actions wrap instead. With `fit`, the content
  // keeps its natural height and scrolls in a ScrollArea the frame brings along where the room is short.
  let {
    title,
    label = title,
    fit = false,
    actions,
    children,
  }: { title: string; label?: string; fit?: boolean; actions?: Snippet; children: Snippet } = $props();
</script>

<section
  class="flex h-full min-h-0 min-w-0 flex-col overflow-hidden rounded-xl border border-line bg-panel"
  data-slot="panel-frame"
  aria-label={label}
>
  <div class={panelHead}>
    <h2 class="{panelTitle} max-w-3/5 shrink-0 truncate">{title}</h2>
    {@render actions?.()}
  </div>
  {#if fit}
    <ScrollArea class="flex-1">{@render children()}</ScrollArea>
  {:else}
    {@render children()}
  {/if}
</section>
