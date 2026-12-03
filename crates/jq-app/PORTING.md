# Porting status of the native frontend

What of the web UI (`app/src`) the native frontend (`crates/jq-app`) already does, what differs and what is left.
Update this file in the commit that ports or changes a region. How the port is done (rules, building blocks, theme,
texts) is in `CLAUDE.md` ("Native frontend") and the skill `.claude/skills/gpui-kit`.

Status words: **done** (ported, reviewed and committed), **partial** (some of it works; the rest is listed),
**stand-in** (a placeholder so the layout is complete), **open** (nothing yet).

## Process per region

1. A subagent ports the region from its Svelte files, following the skill, and checks it with screenshots against
   the Tauri app (`spike/shots.sh`, not committed; see `spike/NEXT-SESSION.md`).
2. The user tries the release build and reviews; findings are fixed before the commit.
3. One commit per region; this file is updated in it.

## Foundation — done

| Web UI | Native | Notes |
| --- | --- | --- |
| Tauri setup, events (`lib/api.ts`, `lib/transport.ts`) | `bridge.rs`, `store.rs`, `model.rs` | Show thread in process; newest `show`/`state` kept in a mailbox; requests via `Store`. `model.rs` mirrors only what ported regions read. |
| Theme (`styles.css`, `lib/ui.ts`) | `theme.rs` | All colour tokens, text sizes, radii, spacing; palette mapped onto gpui-component's theme; scrollbar timing. |
| Fonts | `fonts/`, `fonts/build.py` | jQ Sans (Inter 4.1 with symbols baked in) and JetBrains Mono, unhinted, OFL, built from pinned releases. |
| Texts (`lib/i18n`) | `build.rs`, `i18n.rs` | The web UI's own catalogs, read at build time; `t!`. |
| Layout (`lib/layout.svelte.ts`, `layout/Workspace`, `PanelHost`, `LayoutTree`, `PanelFrame`) | `layout.rs`, `workspace.rs`, `panels/frame.rs`, `panels/mod.rs` | Reads the stored layout of both modes and draws the split tree. Panel frames clip inside the border and keep content out of the rounded corners. Moving/resizing panels, hiding them and panel windows are open (see "Layout and windows"). |
| Keyboard (`lib/shortcuts.ts`, `lib/keys.svelte.ts`) | `keys.rs` | Global keys in the capture phase, bound from the settings; see "Keyboard" for what is left. |
| Commands (`lib/commands.ts`), selection, cue helpers (`lib/cue.ts`, `lib/control.ts`, `lib/problems.ts`, `lib/format.ts`, `lib/errors.ts`) | `commands.rs`, `selection.rs`, `cue.rs`, `control.rs`, `problems.rs`, `format.rs`, `errors.rs` | Only what the ported regions use. |

Shared widgets (`src/widgets/`): tooltip (bits-ui timing), button, pill, icon button, switch, toggle group, badge,
progress, letter-spaced text, transport buttons, dropdown menu in shadcn metrics (`menu.rs`), hover scrollbar
(`scroll.rs`). Icons: Phosphor SVGs in `icons/` (only those used so far).

## Main view

### Header (`Header.svelte`, `WindowControls`, `Stopwatches`) — partial

Done: app name and logo, show name, undo/redo, save with the unsaved mark, clock, window buttons (drag, double click,
Windows caption areas), Edit/Show toggle and the show-mode lock, stopwatch pills with their times, audio status,
keep awake, layout and settings buttons, tooltips, keyboard reachability, accessible names.

Open:
- The menus behind the app name (`AppMenu`), the show name (`ShowMenu`), the audio status (`AudioMenu`), layout
  (`layout/LayoutMenu`) and settings: the buttons are there, nothing opens.
- The stopwatch popover (start/stop, reset).
- Closing asks nothing yet (unsaved changes, running cues: `LeaveDialog`, `CloseCheck`): the window just quits.

Known differences: the focus ring is gpui-component's; the mode toggle's items are announced as toggle buttons, not
radio items; Windows (drag, caption buttons) is untested.

### Transport (`Transport.svelte`) — done

GO with its keys and the GO-lockout flash, next cue (number, title, script ref, control target, loading, end of
list), FADE ALL / PAUSE–RESUME ALL / STOP ALL with keys and fade time, three layouts by panel width.

Known differences: the ALL buttons' labels sit about 1 px lower; the control badge can shrink and cut its text;
numpad digits are not told apart from the top row; the Pause key may not arrive on Windows.

### Cue list (`cuelist/`) — partial

Done: rows at full fidelity (number, title with notes line, script ref, type label and colour, status with
progress, colour stripe, playhead marker, running/paused/done looks, chain arrows, badges with tooltips, drag handle
drawn), scene markers sticking to the top, header row, selection (click; Ctrl/Shift in edit mode; arrows,
Home/End), playhead by double click, following the playhead and revealing cues with smooth scrolling, wheel modes
(scroll/selection/playhead), hover scrollbar, toolbar (count, Go to field, selection-mode picker; in edit mode copy,
cut, paste and its menu, duplicate, delete, link menu, group/ungroup, renumber, add menus with every entry),
edit-mode shortcuts (Ctrl+Z/Y/C/X/V/A, Delete), the actions on the selected cue.

Open:
- Adding sound and playlist cues and "from the library": entries and the Sound button are there but do nothing
  (they need the file picker and the library dialog).
- Context menu (`CueMenu.svelte`).
- Drag and drop of rows (reorder, into groups) and dropping files (`lib/fileDrop.ts`, `lib/sortable.ts`).
- Cue hotkeys (shown as badges, not taken as keys).

Known differences: the last visible row can be partly cut off at the bottom; no sideways scrolling below ~700 px
(the layout never makes the panel that narrow); the header row sits outside the scroller.

### Running cues (`active/`) — stand-in

`panels/active.rs` lists running cues with number, title, time and progress. Open: the real panel (`ActiveCues`,
`RunningRow`, `PreWaitRow`, `GapRow`, `FollowRow`, `CueButtons`, `NextItemButton`, `PanMeter`), "Nichts aktiv."
and the count in the title row.

### Playhead cue (`PlayheadCue.svelte`) — open

Stand-in panel only (`panels/empty.rs`).

### Footer and notices (`Footer.svelte`, `Notices.svelte`) — stand-in

`footer.rs` shows the cue count (the web footer shows the media folder status there). Open: the real footer and the
notices (`lib/notices.ts`).

### Stopwatches panel (`StopwatchesPanel.svelte`) — open

Stand-in panel only. Also open: `StopwatchesDialog`.

## Editing

### Inspector (`inspector/`) — open

Stand-in panel only. Everything open: `Inspector`, `InspectorTabs`, `CueHeader`, the tabs (`MainTab`, `SoundTab`,
`FlowTab`, `TriggerTab`, `NotesTab`), the field rows and kinds (`SoundMain`, `PlaylistMain`, `ControlMain`,
`FadeRows`, `EffectRows`, `GroupFields`, `GoToFields`, `ExitLoopFields`, `MidiFields`, `MidiMessageFields`,
`OscFields`, `ItemOverrides`, `Normalization`, `PresetBox`, `OwnMark`, `Notices`), the fields (`fields/`:
`NumberField`, `SliderField`, `ColorField`, `RichTextField`; `RichText`, `MarkList`, `MidiLabel`, `KeyCapture`),
`EditDialog` drafts (`lib/draftHistory.ts`, `lib/cueEdit.ts`).

### Waveform (`waveform/`) — open

`Waveform`, `WaveformTimeline`, `WaveformTimes`, `WaveformDialog`, peak tiles (`lib/peakTiles.svelte.ts`,
`lib/waveformCanvas.ts`).

## Dialogs and other screens — open

`Welcome` (no show open), `settings/` (all tabs: device, routing, media, MIDI, OSC, remote, library, shortcuts,
show, UI), `DevicesDialog`, `OutputsDialog`, `ReloadDevices`, `library/` (library, editor, import, save preset),
`AboutDialog` (licences), `RecoveryDialog`, `RelinkDialog`, `ClashDialog`, `GroupDialog`, `LeaveDialog`,
`QuestionDialog`, file pickers. Dialogs must keep GO and panic reachable (as `KeyboardScope` does).

## Layout and windows — open

Moving and resizing panels, showing/hiding them (`LayoutMenu`), saving the layout (`setLayout`), panel windows and
overlay windows (`layout/PanelWindow`, `PanelWindowMenu`, `lib/windows.svelte.ts`), the main window's size and place.
Note: the panel frame paints its corners in the main window's background; a panel window needs its own.

## Keyboard

Done: GO, FADE/PAUSE/STOP ALL, panic, playhead and stop-preview keys from the settings, the selection and
selected-cue actions, edit shortcuts, Esc closing a menu first when the settings say so, GO/panic reachable while a
menu is open. Open: cue hotkeys, keys inside dialogs and fields of later regions.

## Outside the UI — open

- Windows: build and test there (drag areas, caption buttons, fonts, keys); resource figures.
- Packaging (installer, updater, licence list for jq-app's dependencies in `app/scripts/licenses.mjs`), changelog
  lines once it ships.
- Accessibility beyond names and roles (screen reader check).
- Re-measure resources with `jq-bench` (procedure in `spike/README.md`) every few regions.

## Suggested order

Running cues and playhead cue → footer and notices → header menus and stopwatch popover → inspector (largest; split
by tab) → waveform → dialogs (settings first) → layout editing and panel windows → context menu, drag and drop,
file drop → Welcome, close check, Windows.
