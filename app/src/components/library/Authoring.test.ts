// Making libraries of one's own: saving a cue as a preset and editing a library.

import { screen, within } from '@testing-library/svelte';
import { afterEach, beforeEach, describe, expect, it, type MockInstance, vi } from 'vitest';

import type { Cue, EditOp, LibrariesView, Library } from '../../lib/api';
import { libraries, setView } from '../../lib/library.svelte';
import { backend } from '../../test/backend';
import { runtime, view, wait } from '../../test/fixtures';
import { renderUi } from '../../test/render';
import { loadShow, settle } from '../../test/store';
import LibraryEditorDialog from './LibraryEditorDialog.svelte';
import SavePresetDialog from './SavePresetDialog.svelte';

const osc = {
  ...wait('o'),
  title: 'Mute 5',
  type: 'osc',
  device: 'lx',
  messages: [{ address: '/ch/05/mix/on', args: [{ int: 0 }] }],
} as unknown as Cue;

const mine: Library = {
  format: 'jqlibrary',
  version: 1,
  id: 'mine',
  revision: 3,
  name: { en: 'Mine' },
  description: {},
  author: '',
  homepage: '',
  min_app: '',
  devices: [{ id: 'desk', name: { en: 'Desk' }, port: 9000 }],
  categories: [{ id: 'mutes', name: { en: 'Mutes' } }],
  presets: [
    {
      id: 'mute',
      revision: 1,
      category: 'mutes',
      title: { en: 'Mute {ch}' },
      description: {},
      keywords: {},
      params: [{ id: 'ch', label: { en: 'Channel' }, type: 'int', min: 1, max: 32, default: 5 }],
      cue: { type: 'osc', device: 'desk', messages: [{ address: '/ch/{ch:02}/mix/on', args: [{ int: 0 }] }] },
    },
    {
      id: 'go',
      revision: 2,
      category: null,
      title: { en: 'Go' },
      description: {},
      keywords: { en: ['start'] },
      params: [],
      cue: { type: 'wait', duration: 1 },
    },
  ],
};

const summary = (own: boolean): LibrariesView['libraries'][number] => ({
  id: 'mine',
  source: 'installed',
  file: 'mine.jqlibrary',
  error: null,
  name: mine.name,
  description: {},
  author: '',
  homepage: '',
  revision: 3,
  presets: 2,
  languages: ['en'],
  enabled: true,
  active: true,
  own,
});
const librariesView = (own = true): LibrariesView => ({
  libraries: own ? [summary(true)] : [],
  prefs: { disabled: [], recent: [], favorites: [], own: own ? ['mine'] : [] },
  folder: '/config/libraries',
});

const lastEdit = <K extends EditOp['op']>(op: K) =>
  backend.edits.filter((edit): edit is Extract<EditOp, { op: K }> => edit.op === op).at(-1);

let errors: MockInstance;
beforeEach(() => {
  errors = vi.spyOn(console, 'error').mockImplementation(() => {});
  backend.on('library_presets', () => ({ mine }));
  backend.on('library', () => structuredClone(mine));
  libraries.loaded = {};
});
afterEach(() => {
  expect(errors).not.toHaveBeenCalled();
  vi.restoreAllMocks();
});

async function openSave(own = true) {
  setView(librariesView(own));
  await loadShow(view([osc]), runtime());
  const onclose = vi.fn();
  const result = await renderUi(SavePresetDialog, { cueId: 'o', onclose });
  await settle(5);
  return { ...result, dialog: screen.getByRole('dialog'), onclose };
}

describe('SavePresetDialog', () => {
  it('saves a cue with a parameter, a title using it and a new category, linked to the cue', async () => {
    const { user, dialog, onclose } = await openSave();
    await user.click(within(dialog).getByRole('checkbox', { name: /address part 2/ }));
    await settle();
    expect(within(dialog).getByRole('textbox', { name: 'Placeholder' })).toHaveValue('ch');
    const title = within(dialog).getByRole('textbox', { name: 'Title' });
    await user.clear(title);
    await user.type(title, 'Mute');
    await user.click(within(dialog).getByRole('button', { name: '{ch}' }));
    await settle();
    expect(within(dialog).getByText('Inserted as: Mute 5')).toBeInTheDocument();
    await user.click(within(dialog).getByRole('button', { name: 'Save preset' }));
    await settle(5);
    expect(lastEdit('save_preset')).toEqual({
      op: 'save_preset',
      id: 'o',
      library: 'mine',
      link: true,
      draft: expect.objectContaining({
        replace: null,
        category: null,
        title: { en: 'Mute {ch}' },
        params: [
          expect.objectContaining({
            id: 'ch',
            type: 'int',
            default: 5,
            targets: [{ pointer: '/messages/0/address', segment: 2 }],
          }),
        ],
      }),
    });
    expect(onclose).toHaveBeenCalled();
  });

  it('makes the first library of one’s own on the way', async () => {
    backend.on('create_library', () => ({ id: 'new', view: librariesView() }));
    const { user, dialog } = await openSave(false);
    expect(within(dialog).getByText(/You have no library of your own yet/)).toBeInTheDocument();
    expect(within(dialog).getByRole('textbox', { name: 'Name of the new library' })).toHaveValue('My presets');
    await user.click(within(dialog).getByRole('button', { name: 'Save preset' }));
    await settle(5);
    expect(backend.invoked('create_library')).toEqual([{ name: { en: 'My presets' }, author: '' }]);
    expect(lastEdit('save_preset')).toMatchObject({ library: 'new', draft: { title: { en: 'Mute 5' } } });
  });

  it('cannot save without a title or with a placeholder used twice', async () => {
    const { user, dialog } = await openSave();
    await user.clear(within(dialog).getByRole('textbox', { name: 'Title' }));
    await settle();
    expect(within(dialog).getByRole('button', { name: 'Save preset' })).toBeDisabled();
    await user.type(within(dialog).getByRole('textbox', { name: 'Title' }), 'X');
    await user.click(within(dialog).getByRole('checkbox', { name: /address part 2/ }));
    await user.click(within(dialog).getByRole('checkbox', { name: /Argument 1/ }));
    await settle();
    const [, second] = within(dialog).getAllByRole('textbox', { name: 'Placeholder' });
    await user.clear(second);
    await user.type(second, 'ch');
    await settle();
    expect(within(dialog).getByRole('button', { name: 'Save preset' })).toBeDisabled();
  });
});

describe('LibraryEditorDialog', () => {
  it('renames, reorders, removes and edits presets and stores the library', async () => {
    backend.on('save_library', () => librariesView());
    setView(librariesView());
    await loadShow(view([osc]), runtime());
    const { user } = await renderUi(LibraryEditorDialog, { id: 'mine', onclose: vi.fn() });
    await settle(5);
    const dialog = screen.getByRole('dialog');
    const name = within(dialog).getByRole('textbox', { name: 'Name' });
    await user.clear(name);
    await user.type(name, 'Band');
    await user.click(within(dialog).getByRole('button', { name: 'Move “Go” up' }));
    await user.click(within(dialog).getByRole('button', { name: /Mute 5/, expanded: false }));
    await settle();
    const max = within(dialog).getByRole('spinbutton', { name: 'Maximum' });
    await user.clear(max);
    await user.type(max, '16');
    await user.tab();
    await user.click(within(dialog).getByRole('button', { name: 'Remove category “Mutes”' }));
    // The device is used by a preset: it cannot go.
    expect(within(dialog).getByRole('button', { name: 'Remove device “Desk”' })).toBeDisabled();
    await settle();
    await user.click(within(dialog).getByRole('button', { name: 'Apply' }));
    await settle(5);
    const [{ library }] = backend.invoked('save_library') as [{ library: Library }];
    expect(library.name).toEqual({ en: 'Band' });
    expect(library.categories).toEqual([]);
    expect(library.presets.map((preset) => preset.id)).toEqual(['go', 'mute']);
    expect(library.presets[1]).toMatchObject({ category: null, params: [{ max: 16 }] });
    expect(library.presets[0].keywords).toEqual({ en: ['start'] });
  });
});
