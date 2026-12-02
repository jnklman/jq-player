<script lang="ts">
  import { untrack } from 'svelte';

  import { Checkbox } from '$lib/components/ui/checkbox';
  import { Input } from '$lib/components/ui/input';
  import { Label } from '$lib/components/ui/label';
  import { ScrollArea } from '$lib/components/ui/scroll-area';

  import { api, type CueId, type LibraryParam, type LibraryPreset, type LocalizedText } from '../../lib/api';
  import { edit } from '../../lib/commands';
  import { cueLabel } from '../../lib/cue';
  import { i18n, t } from '../../lib/i18n/index.svelte';
  import {
    libraries,
    libraryLanguages,
    loadLibraries,
    localized,
    ownLibraries,
    presetTitle,
    setView,
  } from '../../lib/library.svelte';
  import {
    draftParams,
    hasText,
    keywordText,
    PARAM_ID,
    paramId,
    parseKeywords,
    presetCandidates,
  } from '../../lib/presetDraft';
  import { attempt, cueById, mode, notify } from '../../lib/store.svelte';
  import { check, field, hint } from '../../lib/ui';
  import EditDialog from '../EditDialog.svelte';
  import NumberField from '../fields/NumberField.svelte';
  import SimpleSelect from '../SimpleSelect.svelte';
  import LanguageTabs from './LanguageTabs.svelte';
  import LocalizedField from './LocalizedField.svelte';

  // Saves a cue as a preset of one of the operator's own libraries (a new one if there is none): its texts in any
  // languages, a category, and which of its values become parameters to fill in when the preset is inserted.
  let { cueId, onclose }: { cueId: CueId; onclose: () => void } = $props();

  // The cue as it was when the dialog opened.
  const cue = untrack(() => $state.snapshot(cueById(cueId))!);
  const candidates = untrack(() => presetCandidates(cue));

  /** Stands for "new" in the selects ("" is "none"). */
  const NEW = '\u0000new';

  const own = $derived(ownLibraries());
  let target = $state(untrack(() => ownLibraries()[0]?.id ?? NEW));
  let newName = $state<LocalizedText>({ [i18n.locale]: t('library.my_presets') });
  $effect(() => {
    if (target !== NEW) void loadLibraries([target]).catch(() => {});
  });
  const library = $derived(target === NEW ? null : (libraries.loaded[target] ?? null));

  let languages = $state<string[]>([i18n.locale]);
  let lang = $state<string>(i18n.locale);
  // The library's languages join those being written.
  $effect(() => {
    if (!library) return;
    const known = libraryLanguages(library);
    untrack(() => {
      const missing = known.filter((code) => !languages.includes(code));
      if (missing.length) languages = [...languages, ...missing];
    });
  });

  let replace = $state('');
  let category = $state('');
  let newCategory = $state<LocalizedText>({});
  let title = $state<LocalizedText>({ [i18n.locale]: cue.title });
  let description = $state<LocalizedText>({});
  let keywords = $state<Record<string, string>>({});
  let link = $state(true);
  /** The parameters by their candidate's key. */
  let chosen = $state<Record<string, LibraryParam>>({});

  function pickTarget(id: string) {
    target = id;
    replace = '';
    category = '';
  }

  // Replacing a preset starts from its texts.
  function pickReplace(id: string) {
    replace = id;
    const old = library?.presets.find((preset) => preset.id === id);
    if (!old) return;
    title = { ...old.title };
    description = { ...old.description };
    keywords = keywordText(old.keywords);
    category = old.category ?? '';
  }

  function toggle(key: string, on: boolean) {
    const candidate = candidates.find((other) => other.key === key)!;
    if (!on) {
      chosen = Object.fromEntries(Object.entries(chosen).filter(([other]) => other !== key));
      return;
    }
    const param = structuredClone($state.snapshot(candidate.param)) as LibraryParam;
    const taken = Object.values(chosen).map((other) => other.id);
    param.id = paramId(localized(param.label), taken);
    chosen = { ...chosen, [key]: param };
  }

  function insertPlaceholder(id: string) {
    const text = title[lang] ?? '';
    title = { ...title, [lang]: `${text}${text && !text.endsWith(' ') ? ' ' : ''}{${id}}` };
  }

  const params = $derived(candidates.filter((candidate) => chosen[candidate.key]));
  const preview = $derived(
    presetTitle(
      { title, params: params.map((candidate) => chosen[candidate.key]) } as unknown as LibraryPreset,
      undefined,
      lang,
    ),
  );

  const problem = $derived.by(() => {
    if (target === NEW && !hasText(newName)) return t('save_preset.need_library');
    if (!hasText(title)) return t('save_preset.need_title');
    if (category === NEW && !hasText(newCategory)) return t('save_preset.need_category');
    const ids = Object.values(chosen).map((param) => param.id);
    for (const param of Object.values(chosen)) {
      if (!PARAM_ID.test(param.id) || ids.filter((id) => id === param.id).length > 1) {
        return t('save_preset.bad_id', { id: param.id });
      }
      if (!hasText(param.label)) return t('save_preset.need_label', { id: param.id });
      if (
        (param.type === 'int' || param.type === 'float') &&
        !(param.min <= param.default && param.default <= param.max)
      ) {
        return t('save_preset.bad_range', { id: param.id });
      }
    }
    return null;
  });

  const libraryOptions = $derived([
    ...own.map((summary) => ({ value: summary.id!, label: localized(summary.name) })),
    { value: NEW, label: t('save_preset.new_library') },
  ]);
  const presetOptions = $derived([
    { value: '', label: t('save_preset.new_preset') },
    ...(library?.presets ?? []).map((preset) => ({
      value: preset.id,
      label: t('save_preset.replace', { title: presetTitle(preset) }),
    })),
  ]);
  const categoryOptions = $derived([
    { value: '', label: t('save_preset.no_category') },
    ...(library?.categories ?? []).map((other) => ({ value: other.id, label: localized(other.name) })),
    { value: NEW, label: t('save_preset.new_category') },
  ]);

  async function save(): Promise<boolean> {
    let id = target;
    if (target === NEW) {
      const made = await attempt(api.createLibrary($state.snapshot(newName), ''));
      if (!made) return false;
      setView(made.view);
      id = target = made.id;
    }
    const draft = {
      replace: replace || null,
      category: category && category !== NEW ? category : null,
      new_category: category === NEW ? $state.snapshot(newCategory) : null,
      title: $state.snapshot(title),
      description: $state.snapshot(description),
      keywords: parseKeywords($state.snapshot(keywords)),
      params: draftParams(params.map((candidate) => ({ candidate, param: $state.snapshot(chosen[candidate.key]) }))),
    };
    const done = await edit({ op: 'save_preset', id: cue.id, library: id, draft, link });
    if (!done) return false;
    const name = localized(ownLibraries().find((summary) => summary.id === id)?.name ?? newName);
    notify({ level: 'warning', message: t('save_preset.saved', { title: localized(draft.title), library: name }) });
    return true;
  }
</script>

<EditDialog
  title={t('save_preset.title', { cue: cueLabel(cue) })}
  class="h-[min(46rem,calc(100%-2rem))] max-w-180"
  dirty
  valid={problem === null}
  invalidTip={problem ?? undefined}
  locked={mode() === 'show'}
  applyLabel={t('save_preset.save')}
  onapply={save}
  {onclose}
>
  <ScrollArea class="min-h-0 flex-1">
    <div class="flex flex-col gap-4 p-4">
      <div class="grid grid-cols-2 gap-3 max-sm:grid-cols-1">
        <Label class={field}>
          {t('save_preset.library')}
          <SimpleSelect
            aria-label={t('save_preset.library')}
            value={target}
            options={libraryOptions}
            onchange={pickTarget}
          />
        </Label>
        {#if target === NEW}
          <LocalizedField bind:value={newName} {lang} label={t('save_preset.library_name')} />
        {:else}
          <Label class={field}>
            {t('save_preset.save_as')}
            <SimpleSelect
              aria-label={t('save_preset.save_as')}
              value={replace}
              options={presetOptions}
              onchange={pickReplace}
            />
          </Label>
        {/if}
      </div>

      <LanguageTabs bind:languages bind:lang />

      <div class="flex flex-col gap-1">
        <LocalizedField bind:value={title} {lang} label={t('save_preset.preset_title')} />
        <span class={hint}>
          {params.length ? t('save_preset.title_hint') : t('save_preset.title_hint_none')}
          {#each params as candidate (candidate.key)}
            {@const id = chosen[candidate.key].id}
            <button
              type="button"
              class="mx-0.5 rounded border border-line px-1 font-mono text-[11px] text-fg-2 hover:bg-hover"
              onclick={() => insertPlaceholder(id)}
            >
              {`{${id}}`}
            </button>
          {/each}
        </span>
        <span class={hint}>{t('save_preset.preview', { title: preview })}</span>
      </div>
      <LocalizedField bind:value={description} {lang} multiline label={t('save_preset.description')} />
      <Label class={field}>
        {t('save_preset.keywords')}
        <Input
          value={keywords[lang] ?? ''}
          placeholder={t('save_preset.keywords_hint')}
          oninput={(e) => (keywords = { ...keywords, [lang]: e.currentTarget.value })}
        />
      </Label>
      <div class="grid grid-cols-2 gap-3 max-sm:grid-cols-1">
        <Label class={field}>
          {t('save_preset.category')}
          <SimpleSelect
            aria-label={t('save_preset.category')}
            value={category}
            options={categoryOptions}
            onchange={(id) => (category = id)}
          />
        </Label>
        {#if category === NEW}
          <LocalizedField bind:value={newCategory} {lang} label={t('save_preset.category_name')} />
        {/if}
      </div>

      <section class="flex flex-col gap-2">
        <h3 class="m-0 border-b border-line pb-1.5 text-xs font-semibold text-fg-2">{t('save_preset.params')}</h3>
        {#if candidates.length}
          <p class="{hint} m-0">{t('save_preset.params_hint')}</p>
          <ul class="m-0 flex list-none flex-col gap-1 p-0">
            {#each candidates as candidate (candidate.key)}
              {@const param = chosen[candidate.key]}
              <li class={['rounded px-2 py-1.5', param && 'bg-panel-2']}>
                <Label class={check}>
                  <Checkbox checked={!!param} onCheckedChange={(on) => toggle(candidate.key, on)} />
                  <span class="min-w-0 grow truncate">{candidate.place}</span>
                  <span class="shrink-0 font-mono text-xs text-muted-foreground">{candidate.shown}</span>
                </Label>
                {#if param}
                  <div
                    class="mt-2 grid grid-cols-[8rem_minmax(0,1fr)_6rem_6rem] items-end gap-2 pl-6 max-sm:grid-cols-2"
                  >
                    <Label class={field}>
                      {t('save_preset.param_id')}
                      <Input
                        class="font-mono"
                        value={param.id}
                        aria-invalid={PARAM_ID.test(param.id) ? undefined : 'true'}
                        oninput={(e) =>
                          (chosen = { ...chosen, [candidate.key]: { ...param, id: e.currentTarget.value } })}
                      />
                    </Label>
                    <LocalizedField
                      bind:value={
                        () => param.label, (label) => (chosen = { ...chosen, [candidate.key]: { ...param, label } })
                      }
                      {lang}
                      label={t('save_preset.param_label')}
                    />
                    {#if (param.type === 'int' || param.type === 'float') && !param.map}
                      <NumberField
                        label={t('save_preset.min')}
                        value={param.min}
                        integer={param.type === 'int'}
                        onchange={(min) => (chosen = { ...chosen, [candidate.key]: { ...param, min } })}
                      />
                      <NumberField
                        label={t('save_preset.max')}
                        value={param.max}
                        integer={param.type === 'int'}
                        onchange={(max) => (chosen = { ...chosen, [candidate.key]: { ...param, max } })}
                      />
                    {/if}
                  </div>
                {/if}
              </li>
            {/each}
          </ul>
        {:else}
          <p class="{hint} m-0">{t('save_preset.no_candidates')}</p>
        {/if}
      </section>

      <Label class={check}>
        <Checkbox bind:checked={link} />
        {t('save_preset.link')}
      </Label>
      {#if own.length === 0 && target === NEW}
        <p class="{hint} m-0">{t('save_preset.first_library')}</p>
      {/if}
    </div>
  </ScrollArea>
</EditDialog>
