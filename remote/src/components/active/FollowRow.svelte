<script lang="ts">
  import { Badge } from '$lib/components/ui/badge';
  import { buttonVariants } from '$lib/components/ui/button';
  import { Tooltip } from '$lib/components/ui/tooltip';

  import { api, type FollowState } from '../../lib/api';
  import { fmtTime } from '../../lib/format';
  import { t } from '../../lib/i18n/index.svelte';
  import { canControl, cueById, cueLabel } from '../../lib/store.svelte';
  import CueNumber from './CueNumber.svelte';

  // A cue a chain starts next, dimmed, with the time until then; its button breaks the chain off here.
  let { follow }: { follow: FollowState } = $props();

  const cue = $derived(cueById(follow.cue));
  const name = $derived(cue ? cueLabel(cue) : '');
  const after = $derived(cueById(follow.after));
</script>

<div class="flex items-center gap-2.5 border-b border-line py-2 pr-4 pl-8 opacity-70">
  <CueNumber cue={follow.cue} class="text-muted-foreground" />
  <span class="min-w-0 grow truncate text-fg-2">{cue?.title}</span>
  <span class="shrink-0 text-xs text-muted-foreground">
    {t('active.after', { number: after ? cueLabel(after) : '–' })}
  </span>
  <Badge variant="outline" class={follow.paused ? 'text-pause-soft' : 'text-muted-foreground'}>
    {follow.paused ? t('active.paused_lower') : t('active.follows')}
    {#if follow.remaining != null}{t('active.in')} <span class="font-mono">{fmtTime(follow.remaining)}</span>{/if}
  </Badge>
  <Tooltip
    tip={t('active.halt_tip', { number: name, after: after ? cueLabel(after) : '' })}
    class={buttonVariants({ class: 'h-6 bg-transparent px-2 text-xs text-fg-2 hover:bg-hover' })}
    aria-label={t('active.halt_label', { number: name })}
    disabled={!canControl()}
    onclick={() => api.action({ action: 'cancel_follow', cue: follow.after })}
  >
    {t('active.halt')}
  </Tooltip>
</div>
