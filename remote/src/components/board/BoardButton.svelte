<script lang="ts">
  import type { HTMLButtonAttributes } from 'svelte/elements';

  import CursorClick from '~icons/ph/cursor-click-bold';
  import LinkSimple from '~icons/ph/link-simple-bold';
  import Prohibit from '~icons/ph/prohibit-bold';
  import Warning from '~icons/ph/warning-fill';

  import { OWN_POINTERS } from '../../lib/pointers';
  import { type ButtonLook, faceStyle, lookLabel } from '../../lib/soundboard.svelte';

  // A button of the soundboard as the program draws it: a face in the colour of its cue on a ledge it sinks onto while
  // it is down, the part played behind the title, the time left below. Its texts grow with it.
  let { look, down = false, ...rest }: { look: ButtonLook; down?: boolean } & HTMLButtonAttributes = $props();
</script>

<button
  type="button"
  aria-label={lookLabel(look)}
  {...{ [OWN_POINTERS]: '' }}
  data-down={down || undefined}
  style={faceStyle(look)}
  class="@container relative isolate flex size-full min-w-0 flex-col justify-between overflow-hidden rounded-lg bg-(--fill) p-2 text-left text-fg shadow-[0_4px_0_var(--ledge)] transition-[translate,box-shadow] duration-75 [-webkit-touch-callout:none] disabled:opacity-50 data-down:translate-y-1 data-down:shadow-[0_0_0_var(--ledge)]"
  {...rest}
>
  {#if look.progress !== null}
    <span class="absolute inset-y-0 left-0 -z-10 bg-(--played)" style="width:{look.progress * 100}%"></span>
  {/if}
  <span
    class={[
      'line-clamp-2 w-full text-[13px] leading-4 font-semibold break-words @[8rem]:text-[15px] @[8rem]:leading-5 @[12rem]:text-xl',
      look.disarmed && 'text-dim line-through',
    ]}
  >
    {look.title}
  </span>
  <span
    class={[
      'flex w-full min-w-0 items-center gap-1 font-mono text-[11px] leading-4 tabular-nums @[8rem]:text-xs @[12rem]:text-[15px]',
      look.bad ? 'text-stop-soft' : 'text-fg/80',
    ]}
  >
    {#if look.mark === 'link'}<LinkSimple class="shrink-0" />{/if}
    {#if look.mark === 'action'}<CursorClick class="shrink-0" />{/if}
    {#if look.disarmed}<Prohibit class="shrink-0" />{/if}
    {#if look.warning || look.bad}<Warning class="shrink-0 text-stop-soft" />{/if}
    <span class="truncate">{look.status}</span>
  </span>
</button>
