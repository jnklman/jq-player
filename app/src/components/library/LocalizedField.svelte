<script lang="ts">
  import { Input } from '$lib/components/ui/input';
  import { Label } from '$lib/components/ui/label';
  import { Textarea } from '$lib/components/ui/textarea';

  import type { LocalizedText } from '../../lib/api';
  import { localized } from '../../lib/library.svelte';
  import { field } from '../../lib/ui';

  // A text of a library in the language being written (`lang`); empty, it shows the text of another language as a
  // hint. An emptied language is left out.
  let {
    value = $bindable(),
    lang,
    label,
    multiline = false,
    mono = false,
    class: className = '',
    onkeydown,
  }: {
    value: LocalizedText;
    lang: string;
    label: string;
    multiline?: boolean;
    mono?: boolean;
    class?: string;
    onkeydown?: (e: KeyboardEvent) => void;
  } = $props();

  const other = $derived(localized(value, lang));

  function set(text: string) {
    const next = { ...value };
    if (text.trim()) next[lang] = text;
    else delete next[lang];
    value = next;
  }
</script>

<Label class={[field, className]}>
  {label}
  {#if multiline}
    <Textarea
      class="min-h-16"
      value={value[lang] ?? ''}
      placeholder={other}
      oninput={(e) => set(e.currentTarget.value)}
    />
  {:else}
    <Input
      class={mono ? 'font-mono' : ''}
      value={value[lang] ?? ''}
      placeholder={other}
      oninput={(e) => set(e.currentTarget.value)}
      {onkeydown}
    />
  {/if}
</Label>
