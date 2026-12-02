<script lang="ts">
  import { Input } from '$lib/components/ui/input';

  import { api, type LocalSettings } from '../../lib/api';
  import { errorText } from '../../lib/errors';
  import { t } from '../../lib/i18n/index.svelte';
  import { liveNumber } from '../../lib/input';
  import { withMissing } from '../../lib/options';
  import { idOrNull } from '../../lib/settings';
  import { settingsView } from '../../lib/settingsView.svelte';
  import { attempt, ui } from '../../lib/store.svelte';
  import { hint } from '../../lib/ui';
  import SimpleSelect from '../SimpleSelect.svelte';
  import SettingGroup from './SettingGroup.svelte';
  import SettingRow from './SettingRow.svelte';
  import SettingsPanel from './SettingsPanel.svelte';
  import StatusBar from './StatusBar.svelte';

  // MIDI input and output, MSC. The learned bindings are in the shortcut table.
  let { draft = $bindable() }: { draft: LocalSettings } = $props();

  const view = $derived(ui.view!);
  const settings = settingsView();
  const midiState = $derived(
    view.midi.error || view.midi.out_error ? 'error' : view.midi.port || view.midi.out ? 'running' : 'off',
  );

  let inputs = $state<string[]>([]);
  let outputs = $state<string[]>([]);
  attempt(api.midiPorts()).then((ports) => {
    inputs = ports?.inputs ?? [];
    outputs = ports?.outputs ?? [];
  });

  const portOptions = (ports: string[], none: string, current: string | null) =>
    withMissing(
      [{ value: '', label: none }, ...ports.map((port) => ({ value: port, label: port }))],
      current,
      t('device.not_found', { name: current ?? '' }),
    );
</script>

<SettingsPanel tab="midi">
  {#if !settings.searching}
    <p class="{hint} -mt-3 mb-0">
      {t('midi_tab.bindings_before')}
      <button class="cursor-pointer text-primary hover:underline" onclick={() => settings.open('keys')}>
        {t('settings.tab.keys')}
      </button>.
    </p>
  {/if}
  <StatusBar state={midiState}>
    {#if view.midi.error}
      <span class="text-stop-soft">{t('midi_tab.status_input_error', { error: errorText(view.midi.error) })}</span>
    {:else if view.midi.port}
      {t('midi_tab.status_input', { name: view.midi.port })}
    {:else}
      {t('midi_tab.status_no_input')}
    {/if}
    ·
    {#if view.midi.out_error}
      <span class="text-stop-soft">{t('midi_tab.status_output_error', { error: errorText(view.midi.out_error) })}</span>
    {:else if view.midi.out}
      {t('midi_tab.status_output', { name: view.midi.out })}
    {:else}
      {t('midi_tab.status_no_output')}
    {/if}
  </StatusBar>
  <SettingGroup title={t('midi_tab.input')}>
    <SettingRow label={t('midi_tab.port')} keywords={t('midi_tab.input_keywords')}>
      <SimpleSelect
        class="w-full max-w-90"
        aria-label={t('midi_tab.input_label')}
        value={draft.midi_port ?? ''}
        options={portOptions(inputs, t('midi_tab.no_midi'), draft.midi_port)}
        onchange={(port) => (draft.midi_port = port || null)}
      />
      {#if draft.midi_port !== view.settings.midi_port}
        <span class={hint}>{t('midi_tab.opens_on_apply')}</span>
      {/if}
    </SettingRow>
    <SettingRow label={t('midi_tab.msc_id')} keywords="MIDI Show Control">
      <Input
        class="w-24"
        type="number"
        min="0"
        max="126"
        placeholder={t('common.off')}
        aria-label={t('midi_tab.msc_id')}
        value={draft.msc_device ?? ''}
        {...liveNumber(
          () => draft.msc_device,
          (text) => (draft.msc_device = idOrNull(text)),
        )}
      />
      <span class={hint}>{t('midi_tab.msc_hint')}</span>
    </SettingRow>
  </SettingGroup>

  <SettingGroup title={t('midi_tab.output')}>
    <SettingRow label={t('midi_tab.out_port')} keywords={t('midi_tab.output_keywords')}>
      <SimpleSelect
        class="w-full max-w-90"
        aria-label={t('midi_tab.output_label')}
        value={draft.midi_out ?? ''}
        options={portOptions(outputs, t('midi_tab.no_output'), draft.midi_out)}
        onchange={(port) => (draft.midi_out = port || null)}
      />
    </SettingRow>
  </SettingGroup>
</SettingsPanel>
