<script lang="ts">
  import { numberRuns } from '../lib/format';

  // Text whose numbers are in the monospaced font, so it does not move while they count.
  let { text }: { text: string } = $props();
</script>

<span>
  {#each numberRuns(text) as run, i (i)}<span class={run.number ? 'font-mono' : undefined}>{run.text}</span>{/each}
</span>
