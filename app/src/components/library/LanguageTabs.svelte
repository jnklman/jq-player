<script lang="ts">
  import { i18n, t } from '../../lib/i18n/index.svelte';
  import { languageName, OFFERED_LANGUAGES } from '../../lib/library.svelte';
  import SimpleSelect from '../SimpleSelect.svelte';

  // The language the texts of a library are being written in, out of those it has; more can be added. Every
  // localized field of the form shows and edits this one.
  let { languages = $bindable(), lang = $bindable() }: { languages: string[]; lang: string } = $props();

  const more = $derived(
    OFFERED_LANGUAGES.filter((code) => !languages.includes(code)).map((code) => ({
      value: code,
      label: languageName(code),
    })),
  );
</script>

<div class="flex flex-wrap items-center gap-1.5" role="group" aria-label={t('library_edit.languages')}>
  <span class="mr-1 text-xs text-muted-foreground">{t('library_edit.languages')}</span>
  {#each languages as code (code)}
    <button
      type="button"
      class={[
        'rounded border px-2 py-0.5 text-xs',
        code === lang ? 'border-primary bg-primary/15 text-fg' : 'border-line text-fg-2 hover:bg-hover',
      ]}
      aria-pressed={code === lang}
      onclick={() => (lang = code)}
    >
      {languageName(code)}
    </button>
  {/each}
  {#if more.length}
    <SimpleSelect
      class="h-7 w-40 text-xs"
      aria-label={t('library_edit.add_language')}
      placeholder={t('library_edit.add_language')}
      value=""
      options={more}
      onchange={(code) => {
        if (!code) return;
        languages = [...languages, code];
        lang = code;
      }}
    />
  {/if}
  {#if languages.length > 1 && !languages.includes('en') && i18n.locale !== 'en'}
    <span class="text-xs text-muted-foreground">{t('library_edit.english_hint')}</span>
  {/if}
</div>
