<script lang="ts" module>
  /** The second tap of a double tap on "Fade" comes within this (ms); it is no change of mind. */
  const DOUBLE_TAP = 500;
</script>

<script lang="ts">
  import { Button, buttonVariants } from '$lib/components/ui/button';
  import { Tooltip } from '$lib/components/ui/tooltip';

  import { api, type CueId } from '../../lib/api';
  import { t } from '../../lib/i18n/index.svelte';
  import { canControl } from '../../lib/store.svelte';
  import { tw } from '../../lib/ui';

  // Pause or resume, fade (optional; `fading`: it fades out to a stop, and the button keeps it) and stop of one running cue.
  let {
    cue,
    number,
    paused,
    fade = false,
    fading = false,
  }: { cue: CueId; number: string | undefined; paused: boolean; fade?: boolean; fading?: boolean } = $props();

  const small = tw`bg-transparent px-3 text-xs font-semibold hover:bg-hover`;

  /** When the cue was faded from here, on the clock of `event.timeStamp`. */
  let faded = -Infinity;

  function fadeOrKeep(event: MouseEvent) {
    if (!fading) {
      faded = event.timeStamp;
      void api.action({ action: 'fade_cue', cue });
    } else if (event.timeStamp - faded > DOUBLE_TAP) {
      void api.action({ action: 'keep_cue', cue });
    }
  }
</script>

{#if fade}
  <!-- One button, so it keeps the focus. -->
  <Tooltip
    tip={fading ? t('active.keep_tip') : null}
    class={buttonVariants({ class: [small, fading ? 'border-go-bg text-go' : 'border-fade-line text-fade'] })}
    aria-label={t(fading ? 'active.keep_cue' : 'active.fade_cue', { number: number ?? '' })}
    disabled={!canControl()}
    onclick={fadeOrKeep}
  >
    {fading ? t('active.keep') : t('type.fade')}
  </Tooltip>
{/if}
<Button
  class="{small} min-w-17 border-pause-line text-pause-soft"
  aria-label={t(paused ? 'active.resume_cue' : 'active.pause_cue', { number: number ?? '' })}
  disabled={!canControl()}
  onclick={() => api.action({ action: 'toggle_pause_cue', cue })}
>
  {paused ? t('active.resume') : t('control.pause')}
</Button>
<Button
  class="{small} border-stop-line text-stop-soft"
  aria-label={t('active.stop_cue', { number: number ?? '' })}
  disabled={!canControl()}
  onclick={() => api.action({ action: 'stop_cue', cue })}
>
  {t('type.stop')}
</Button>
