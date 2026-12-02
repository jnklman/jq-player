<script lang="ts">
  import ArrowDown from '~icons/ph/arrow-down-bold';
  import ArrowUp from '~icons/ph/arrow-up-bold';
  import CaretRight from '~icons/ph/caret-right-bold';
  import XMark from '~icons/ph/x-bold';
  import { Button } from '$lib/components/ui/button';
  import { Input } from '$lib/components/ui/input';
  import { Label } from '$lib/components/ui/label';
  import { ScrollArea } from '$lib/components/ui/scroll-area';
  import { Tooltip } from '$lib/components/ui/tooltip';

  import { api, type Library, type LibraryParam, type LibraryPreset } from '../../lib/api';
  import { i18n, t } from '../../lib/i18n/index.svelte';
  import { exportLibrary, libraryLanguages, localized, presetTitle, setView } from '../../lib/library.svelte';
  import { hasText, keywordText, parseKeywords } from '../../lib/presetDraft';
  import { attempt } from '../../lib/store.svelte';
  import { field, hint } from '../../lib/ui';
  import EditDialog from '../EditDialog.svelte';
  import NumberField from '../fields/NumberField.svelte';
  import SimpleSelect from '../SimpleSelect.svelte';
  import LanguageTabs from './LanguageTabs.svelte';
  import LocalizedField from './LocalizedField.svelte';

  // One of the operator's own libraries as a draft: its name and details, categories, network devices and presets
  // (order, texts, parameter labels and ranges). Applying stores it; the revisions of what changed go up, so cues
  // made from a changed preset offer the update. The cues of the presets are changed by saving a cue over them.
  let { id, onclose }: { id: string; onclose: () => void } = $props();

  let initial = $state<string | null>(null);
  let draft = $state<Library | null>(null);
  let languages = $state<string[]>([i18n.locale]);
  let lang = $state<string>(i18n.locale);
  /** Keywords as typed, by preset and language. */
  let keywords = $state<Record<string, Record<string, string>>>({});
  let open = $state<string | null>(null);

  // svelte-ignore state_referenced_locally
  attempt(api.library(id)).then((library) => {
    if (!library) return onclose();
    initial = JSON.stringify(library);
    draft = library;
    keywords = Object.fromEntries(library.presets.map((preset) => [preset.id, keywordText(preset.keywords)]));
    const known = libraryLanguages(library);
    languages = [i18n.locale, ...known.filter((code) => code !== i18n.locale)];
    lang = known.includes(i18n.locale) || !known.length ? i18n.locale : known[0];
  });

  /** The draft as it will be stored (keywords parsed). */
  function result(): Library {
    const library = $state.snapshot(draft!) as Library;
    for (const preset of library.presets) preset.keywords = parseKeywords(keywords[preset.id] ?? {});
    return library;
  }

  const dirty = $derived.by(() => !!draft && initial !== null && JSON.stringify(result()) !== initial);

  /** Device templates some preset sends to. */
  const usedDevices = $derived.by(() => {
    const used: string[] = [];
    const walk = (cue: Record<string, unknown>) => {
      if (cue.type === 'osc' && typeof cue.device === 'string') used.push(cue.device);
      if (Array.isArray(cue.cues)) cue.cues.forEach((inner) => walk(inner as Record<string, unknown>));
    };
    draft?.presets.forEach((preset) => walk(preset.cue));
    return used;
  });

  const problem = $derived.by(() => {
    if (!draft) return null;
    if (!hasText(draft.name)) return t('library_edit.need_name');
    const untitled = draft.presets.find((preset) => !hasText(preset.title));
    if (untitled) return t('library_edit.need_title', { preset: untitled.id });
    for (const preset of draft.presets) {
      for (const param of preset.params) {
        if (!hasText(param.label)) return t('save_preset.need_label', { id: param.id });
        if (
          (param.type === 'int' || param.type === 'float') &&
          !(param.min <= param.default && param.default <= param.max)
        ) {
          return t('save_preset.bad_range', { id: param.id });
        }
      }
    }
    return null;
  });

  function move(index: number, step: number) {
    const presets = draft!.presets;
    const [preset] = presets.splice(index, 1);
    presets.splice(index + step, 0, preset);
  }

  function removePreset(index: number) {
    draft!.presets.splice(index, 1);
  }

  function addCategory() {
    const taken = draft!.categories.map((category) => category.id);
    let number = draft!.categories.length + 1;
    while (taken.includes(`category-${number}`)) number++;
    draft!.categories.push({ id: `category-${number}`, name: { [lang]: t('library_edit.new_category') } });
  }

  function removeCategory(index: number) {
    const [removed] = draft!.categories.splice(index, 1);
    for (const preset of draft!.presets) if (preset.category === removed.id) preset.category = null;
  }

  function setParam(preset: LibraryPreset, index: number, change: Partial<LibraryParam>) {
    preset.params[index] = { ...preset.params[index], ...change } as LibraryParam;
  }

  async function apply(): Promise<boolean> {
    const view = await attempt(api.saveLibrary(result()));
    if (!view) return false;
    setView(view);
    const stored = await attempt(api.library(id));
    if (stored) {
      initial = JSON.stringify(stored);
      draft = stored;
    }
    return true;
  }

  const categoryOptions = $derived([
    { value: '', label: t('save_preset.no_category') },
    ...(draft?.categories ?? []).map((category) => ({ value: category.id, label: localized(category.name) })),
  ]);
</script>

<EditDialog
  title={t('library_edit.title', { name: draft ? localized(draft.name) : '…' })}
  class="h-[min(48rem,calc(100%-2rem))] max-w-200"
  {dirty}
  valid={problem === null}
  invalidTip={problem ?? undefined}
  closeOnApply={false}
  onapply={apply}
  {onclose}
>
  {#snippet status()}
    {#if draft}
      <Button
        size="sm"
        variant="ghost"
        disabled={dirty}
        onclick={() => exportLibrary(id, localized(draft!.name, 'en'))}
      >
        {t('library_tab.export')}
      </Button>
    {/if}
  {/snippet}
  <ScrollArea class="min-h-0 flex-1">
    {#if draft}
      <div class="flex flex-col gap-5 p-4">
        <LanguageTabs bind:languages bind:lang />

        <section class="flex flex-col gap-3">
          <h3 class="m-0 border-b border-line pb-1.5 text-xs font-semibold text-fg-2">{t('library_edit.details')}</h3>
          <div class="grid grid-cols-2 gap-3 max-sm:grid-cols-1">
            <LocalizedField bind:value={draft.name} {lang} label={t('library_edit.name')} />
            <Label class={field}>{t('library_edit.author')}<Input bind:value={draft.author} /></Label>
          </div>
          <LocalizedField bind:value={draft.description} {lang} multiline label={t('library_edit.description')} />
          <Label class={field}>
            {t('library_edit.homepage')}<Input class="font-mono" bind:value={draft.homepage} />
          </Label>
          <span class={hint}>{t('library.revision', { revision: draft.revision })}</span>
        </section>

        <section class="flex flex-col gap-2">
          <h3 class="m-0 flex items-center border-b border-line pb-1.5 text-xs font-semibold text-fg-2">
            {t('library_edit.categories')}
            <Button class="ml-auto" size="sm" variant="ghost" onclick={addCategory}>
              {t('library_edit.add_category')}
            </Button>
          </h3>
          {#each draft.categories as category, index (category.id)}
            <div class="flex items-end gap-2">
              <LocalizedField class="grow" bind:value={category.name} {lang} label={t('library_edit.category_name')} />
              <Button
                variant="ghost"
                size="icon-sm"
                aria-label={t('library_edit.remove_category', { name: localized(category.name) })}
                onclick={() => removeCategory(index)}
              >
                <XMark />
              </Button>
            </div>
          {:else}
            <p class="{hint} m-0">{t('library_edit.no_categories')}</p>
          {/each}
        </section>

        <section class="flex flex-col gap-2">
          <h3 class="m-0 border-b border-line pb-1.5 text-xs font-semibold text-fg-2">{t('library_edit.devices')}</h3>
          <p class="{hint} m-0">{t('library_edit.devices_hint')}</p>
          {#each draft.devices as device, index (device.id)}
            {@const used = usedDevices.includes(device.id)}
            <div class="grid grid-cols-[minmax(0,1fr)_7rem_auto] items-end gap-2">
              <LocalizedField bind:value={device.name} {lang} label={t('library_edit.device_name')} />
              <NumberField
                label="Port"
                value={device.port}
                min={1}
                max={65535}
                integer
                onchange={(port) => (device.port = port)}
              />
              <Tooltip tip={used ? t('library_edit.device_used') : undefined}>
                {#snippet child({ props })}
                  <span {...props} class="inline-flex">
                    <Button
                      variant="ghost"
                      size="icon-sm"
                      disabled={used}
                      aria-label={t('library_edit.remove_device', { name: localized(device.name) })}
                      onclick={() => draft!.devices.splice(index, 1)}
                    >
                      <XMark />
                    </Button>
                  </span>
                {/snippet}
              </Tooltip>
            </div>
          {:else}
            <p class="{hint} m-0">{t('library_edit.no_devices')}</p>
          {/each}
        </section>

        <section class="flex flex-col gap-1">
          <h3 class="m-0 border-b border-line pb-1.5 text-xs font-semibold text-fg-2">
            {t('library_edit.presets', { count: draft.presets.length })}
          </h3>
          {#each draft.presets as preset, index (preset.id)}
            {@const expanded = open === preset.id}
            <div class={['rounded', expanded && 'bg-panel-2']}>
              <div class="flex items-center gap-1.5 px-1 py-1">
                <button
                  type="button"
                  class="flex min-w-0 grow items-center gap-2 text-left text-[13px]"
                  aria-expanded={expanded}
                  onclick={() => (open = expanded ? null : preset.id)}
                >
                  <CaretRight
                    class={['size-3 shrink-0 text-muted-foreground transition-transform', expanded && 'rotate-90']}
                  />
                  <span class="truncate">{presetTitle(preset, undefined, lang)}</span>
                  <span class="shrink-0 font-mono text-[11px] text-muted-foreground">{preset.id}</span>
                </button>
                <Button
                  variant="ghost"
                  size="icon-sm"
                  disabled={index === 0}
                  aria-label={t('library_edit.move_up', { title: presetTitle(preset) })}
                  onclick={() => move(index, -1)}
                >
                  <ArrowUp />
                </Button>
                <Button
                  variant="ghost"
                  size="icon-sm"
                  disabled={index === draft.presets.length - 1}
                  aria-label={t('library_edit.move_down', { title: presetTitle(preset) })}
                  onclick={() => move(index, 1)}
                >
                  <ArrowDown />
                </Button>
                <Button
                  variant="ghost"
                  size="icon-sm"
                  aria-label={t('library_edit.remove_preset', { title: presetTitle(preset) })}
                  onclick={() => removePreset(index)}
                >
                  <XMark />
                </Button>
              </div>
              {#if expanded}
                <div class="flex flex-col gap-3 px-6 pt-1 pb-3">
                  <div class="grid grid-cols-[minmax(0,1fr)_12rem] gap-3 max-sm:grid-cols-1">
                    <LocalizedField bind:value={preset.title} {lang} label={t('save_preset.preset_title')} />
                    <Label class={field}>
                      {t('save_preset.category')}
                      <SimpleSelect
                        aria-label={t('save_preset.category')}
                        value={preset.category ?? ''}
                        options={categoryOptions}
                        onchange={(category) => (preset.category = category || null)}
                      />
                    </Label>
                  </div>
                  <LocalizedField
                    bind:value={preset.description}
                    {lang}
                    multiline
                    label={t('save_preset.description')}
                  />
                  <Label class={field}>
                    {t('save_preset.keywords')}
                    <Input
                      value={keywords[preset.id]?.[lang] ?? ''}
                      placeholder={t('save_preset.keywords_hint')}
                      oninput={(e) =>
                        (keywords = {
                          ...keywords,
                          [preset.id]: { ...keywords[preset.id], [lang]: e.currentTarget.value },
                        })}
                    />
                  </Label>
                  {#each preset.params as param, number (param.id)}
                    <div class="grid grid-cols-[minmax(0,1fr)_6rem_6rem_6rem] items-end gap-2 max-sm:grid-cols-2">
                      <LocalizedField
                        bind:value={() => param.label, (label) => setParam(preset, number, { label })}
                        {lang}
                        label={t('library_edit.param_label', { id: param.id })}
                      />
                      {#if param.type === 'int' || param.type === 'float'}
                        {@const integer = param.type === 'int'}
                        <NumberField
                          label={t('save_preset.min')}
                          value={param.min}
                          {integer}
                          disabled={!!param.map?.length}
                          onchange={(min) => setParam(preset, number, { min })}
                        />
                        <NumberField
                          label={t('save_preset.max')}
                          value={param.max}
                          {integer}
                          disabled={!!param.map?.length}
                          onchange={(max) => setParam(preset, number, { max })}
                        />
                        <NumberField
                          label={t('library_edit.default')}
                          value={param.default}
                          {integer}
                          onchange={(value) => setParam(preset, number, { default: value })}
                        />
                      {/if}
                    </div>
                  {/each}
                  <span class={hint}>
                    {t('library.revision', { revision: preset.revision })} · {t('library_edit.preset_hint')}
                  </span>
                </div>
              {/if}
            </div>
          {:else}
            <p class="{hint} m-0">{t('library_edit.no_presets')}</p>
          {/each}
        </section>
      </div>
    {:else}
      <p class="{hint} m-0 p-4">{t('library.reading')}</p>
    {/if}
  </ScrollArea>
</EditDialog>
