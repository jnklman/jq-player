<script lang="ts">
  import type { Snippet } from 'svelte';

  import { settingsView } from '../../lib/settingsView.svelte';

  // The state of what a settings tab sets up (the audio device, the web remote), above its settings: a dot (green
  // running, red failed, grey off) and the text; left out while a search runs.
  let { state, children }: { state: 'running' | 'error' | 'off'; children: Snippet } = $props();

  const settings = settingsView();
</script>

{#if !settings.searching}
  <div
    class={[
      'flex flex-wrap items-center gap-2.5 rounded-lg border bg-panel-2 px-3 py-2.5 text-xs text-fg-2 tabular-nums',
      state === 'error' ? 'border-stop-line' : 'border-line',
    ]}
  >
    <span
      class={[
        'size-2 shrink-0 rounded-full',
        state === 'error'
          ? 'bg-stop-soft ring-3 ring-stop-soft/15'
          : state === 'running'
            ? 'bg-go ring-3 ring-go/15'
            : 'bg-muted-foreground ring-3 ring-muted-foreground/15',
      ]}
    ></span>
    {@render children()}
  </div>
{/if}
