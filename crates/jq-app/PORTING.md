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
| Layout (`lib/layout.svelte.ts`, `layout/Workspace`, `PanelHost`, `LayoutTree`, `PanelFrame`) | `layout.rs`, `workspace.rs`, `panes.rs`, `panels/frame.rs`, `panels/mod.rs` | Reads the stored layout of both modes and draws the split tree. Panel frames clip inside the border and keep content out of the rounded corners. Hiding, moving and resizing panels, panel windows and resetting from the layout menu (see "Layout and windows"). |
| Keyboard (`lib/shortcuts.ts`, `lib/keys.svelte.ts`) | `keys.rs` | Global keys in the capture phase, bound from the settings; see "Keyboard" for what is left. |
| Commands (`lib/commands.ts`), selection, cue helpers (`lib/cue.ts`, `lib/control.ts`, `lib/problems.ts`, `lib/format.ts`, `lib/errors.ts`) | `commands.rs`, `selection.rs`, `cue.rs`, `control.rs`, `problems.rs`, `format.rs`, `errors.rs` | Only what the ported regions use; `errors.rs` is the whole of `errors.ts` (every kind, library errors, cue/key/action names, nested details). |

Shared widgets (`src/widgets/`): tooltip (bits-ui timing), button, pill, icon button, clear outline, ghost and primary
buttons, switch, toggle group, badge (also with a time), fill bar (fill and marks cut to its rounded ends, `bar.rs`),
baseline, letter-spaced text, transport buttons, dropdown menu in shadcn metrics with labels, submenus and radio or
checkbox items (`menu.rs`; a menu opens below its trigger, above it where all of it fits only there; where it fits on
neither side it stays on its own side, as tall as the room there and scrolling, unless that side has room for fewer
than about three items; never over the trigger; submenus open beside the menu, at its left where the window has no
room on the right),
popover (`popover.rs`; never taller than the room below its trigger, a long one scrolls with the browser's always-shown
scrollbar, the colour field too), the opening of menus, submenus and popovers (`reveal.rs`: fading in and sliding 8 px out of the
trigger's side in 100 ms, the shadow after the surface), form fields: checkbox, select, text input (disabled: a still box in `text-fg-2`, as gpui-base would
draw its text at half alpha), number field
(`fields.rs`), colour field (`color_field.rs`), hover scrollbar and sticking to the bottom (`scroll.rs`), smooth scrolling (`smooth.rs`: a mouse
wheel's notch glides in every scroll area, as in WebKitGTK/WebView2; a touchpad goes straight through, as does a finger on a touchscreen: on Windows only through our patched GPUI backend, `vendor/README.md`), focus rings
as the web UI's `:focus-visible` outline (2 px `ring`, 1 px outside the border, round the corners; `focus_ring` in
`controls.rs`, the same on every control) on buttons only after keyboard input and kept while the pointer moves, until a
press (`track_input`; buttons are `widgets::Button`, gpui-base's `Button` drawn as gpui-component's, whose own ring
has another look and goes with any mouse move) and on text fields only when the keyboard brought
the focus (`field_focus_visible`, as WebKit's `:focus-visible` on an input; a click doesn't ring it), a control the
keyboard focuses scrolled into view (`focus_scroll.rs`: scroll areas in a `scroll_scope`, controls in a `reveal_focus`;
the browser's `block: 'nearest'`, only for keyboard focus; tabs and the cue list scroll their own), shadows as
Tailwind's (`theme::shadow`: GPUI takes `blur_radius` as the Gaussian's sigma, half CSS's blur, so it is halved), modal dialogs (`dialog.rs`: the window's
`DialogHost`, box, header with ×, body, description, footer; see "Dialogs" below), slider field (`slider.rs`:
`SliderField` on gpui-base's `Slider`, live while dragged and set when let go, double-click resets, the tooltip with
the value while hovered or dragged, the "type a value" toggle to a `NumberField`, which unlike the web UI's stays usable while the field is disabled, to read
the exact value; the value tooltip, too, shows on a disabled slider), `TextField` (commits on Enter or
leaving, only when changed; the inspector's fields that commit on leaving register with `typing.rs`, so the switch to
show mode sends what a focused field holds before its own request: GPUI delivers the blur a frame late, where the web
UI's input blurs on the button's `mousedown`), `checkbox_with` (a checkbox whose label is any element), `link` (shadcn's link
button), `Button::option` (a button announced as a list box's option), `Button::ring_offset` (`outline-offset`, the ring
inside a list's row), `KeyCapture` and `kbd` (`key_capture.rs`), the formatted text field (`rich_text_field.rs`). Nested scroll areas (`smooth.rs`): a notch goes to the innermost area that can still move that way, so a
list inside the inspector scrolls before the inspector. Notices layer and footer are regions of their own (below). Icons: Phosphor SVGs in `icons/` (only those used so far).

## Main view

### Header (`Header.svelte`, `WindowControls`, `Stopwatches`, the header menus) — partial

Done: app name and logo, show name, undo/redo, save with the unsaved mark, clock, window buttons (drag, double click,
Windows caption areas), Edit/Show toggle and the show-mode lock, stopwatch pills with their times, audio status,
keep awake, layout and settings buttons, tooltips, keyboard reachability, accessible names. The menus:

- App menu (`header/app_menu.rs`, `AppMenu.svelte`): every entry with its icon and shortcut text; Open (system file
  picker, `Open`; "Opening …" meanwhile), Save, Quit. `shows.rs` (`lib/shows.ts`): whether replacing or closing the
  show would ask first.
- Show menu (`header/show_menu.rs`, `ShowMenu.svelte`, a popover): name with rename (Enter or the check button),
  the show's path, show-mode lock, the setup rows with their counts, the effect on other cues (select, fade, ducking,
  scope), level limits, loudness target, "normalize new cues", "normalize all", the locks and tooltips of show mode.
- Audio menu (`header/audio_menu.rs`, `AudioMenu.svelte`, a popover; `audio_setup.rs` = `lib/audioSetup.svelte.ts`
  without the routing): the open device or its error, host, device (listed off the UI thread, "list again"),
  channels, buffer with latencies, each change applied at once (one at a time, never while cues run, locked by a
  locked show mode), retry after a failure, the busy/too-many-channels/hint line.
- Layout menu (`header/layout_menu.rs`, `layout/LayoutMenu.svelte`): per panel a submenu main/window/overlay/hidden
  with the short note, the panel dimmed when hidden; switching panels off and on, the last one stays; "reset"; stored
  with `SetLayout` for the current mode (`layout.rs`: `place`, `can_leave`, `without`, `to_json`, `stored_with`, panel
  windows' rects kept). The menu stays open on a choice and follows the change.
- Stopwatch popover (`header/stopwatches.rs`): Start/Stop, Restart, Reset; stays open and follows the watch.

Shared widgets added: `widgets/popover.rs` (shadcn popover content, `PopoverExt::popover` on a button, the view made
per opening, Esc/click outside close it), `widgets/fields.rs` (field and hint, checkbox, select over the shared menu,
text input box, `NumberField` with step arrows; `input.rs` = `lib/input.ts`), `menu.rs` now has labels, submenus,
hints, dimmed labels, items that keep the menu open, `Menu::follow` and a minimum width; `controls.rs` has the ghost
and primary buttons.

The show menu's setup rows open the outputs, devices and stopwatches dialogs, "clean up media folder" asks (below);
the settings button and the audio menu's "More settings" (at the device tab) open the settings dialog.

The web remote's badge (devices connected or waiting, opening the settings at the web remote tab) is done with the
settings' remote tab.

Known differences: the mode toggle's items are announced as toggle buttons, not
radio items; Windows (drag, caption buttons) is untested. A select's menu (`min-w-36`, its viewport as wide as the
trigger at least) is centred under it, as bits-ui's `align="center"` puts it; the device select has no tooltip with the device's description; number fields take a minus sign also
where the minimum is 0 and have no unit; with a popover or menu open, a click on another trigger first only closes it. Menus and popovers open
and close as shadcn's (`fade-in-0 zoom-in-95` with the slide from the trigger's side, context menus without it;
`fade-out-0 zoom-out-95` without a slide; about bits-ui's transform origin: the trigger's side and the
call site's `align`, a select's centre; with the vendored GPUI's `scale`,
`vendor/README.md`); a closed one is drawn by its owner, taking no input, until its 100 ms are over. Dialogs fade in growing from 95 % about
their middle and play it backwards closing (`zoom-in-95`/`zoom-out-95`); their opening starts once their first frame
is drawn (a large one's first frame could otherwise take the whole 100 ms). The menus and popovers are
checked headlessly against the shadcn classes; on screen only the show menu was seen (opened with a scripted click).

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

Adding sound and playlist cues (the menu entries and the Sound button) picks files (`commands::add_files`,
`media::pick_audio` and `import_audio`); "From the library …" opens the library dialog after the selection
(`commands::open_library`).

The context menu is done (`panels/cues/menu.rs` = `CueMenu.svelte`, on `widgets::context_menu`): in edit mode a
right click on the header, the rows or the empty list opens it at the pointer (`min-w-56`, at its right 2 px off, on
the left where the right has no room); a right click on a cue outside the selection selects it first. For one
selected cue its type's entries come first (group: "Edit group" opening the group dialog; playlist: "Add item …";
sound: "Edit waveform …" where the waveform dialog can show it, "Replace file …" / "Choose file …"), then "Add above"
(only with a selected cue of the main list) and "Add below" as submenus of the add menu with its headings (the place
taken when an entry is chosen; files, library and control cues as the toolbar's), copy, cut, paste with their keys,
"paste replacing" and "paste swapping" (inset), duplicate, group/ungroup, the link submenu (the toolbar's link menu's
entries, now shared), "Save as preset …" (one cue that can become a preset; "Other dialogs"), select all, renumber, and Delete in red. Esc (when the settings let it close menus), a click
outside, a choice, a dialog opening or show mode close it; the focus goes back where it was unless something took it.
Another right click while it is open moves it to the new place, rebuilt for the cue there but shown at once (no fade,
and on Windows the open menu stays until the release), so it looks as if the menu moved; released outside the list,
it closes. bits-ui closes and opens it again, fading.
New shared pieces: `widgets::context_menu` (`ContextMenu`: opens on the right button's release on Windows and its
press elsewhere, as the browser's `contextmenu` event), `SubMenu` (submenus with headings and separators, scrolling
where taller than the window), `MenuItem::inset`/`destructive`, a context menu's look for submenus (triggers as items
with their icon, the entries `min-w-40 border-input shadow-2xl`; menu and submenus only fade in, as shadcn's context
menu has no `slide-in-from-*`, `reveal::fade_in`), `commands::add_at`/`add_files_at`/`open_library_at`
and `place_before_selection`. New icons: arrow-line-up, arrow-line-down, checks, pencil-simple.
Known differences: the menu does not open from
the keyboard (neither does the web UI's, whose list is not focusable); a scrolling submenu shows no scrollbar. Checked
in tests only (opening, selecting first, a choice, show mode, focus), not on screen next to the web UI.

Drag and drop is done (`panels/cues/drag.rs` = `lib/sortable.ts` with SortableJS's behaviour and `lib/fileDrop.ts`;
the list in `panels/cues/mod.rs`). In edit mode a press on a row's handle becomes a drag after 3 px (shorter, it is a
click on the row); the selected cues move when the pressed one is among them, else that cue alone, the others hidden
meanwhile. The pressed row stays as the gap (`bg-primary/10`, its content at 30 %, for several cues only their count)
and moves to where the pointer is, the rows between sliding there in 150 ms (CSS's `ease`; not with reduced motion); a
copy follows the pointer anywhere in the window (`bg-panel-2`, `rounded-md`, `ring-1 ring-primary/60`, `shadow-2xl`, at
80 %; for several cues the two cards behind it and the count; without chain arrows), with the grabbing cursor over the
whole window; the handle's tooltip closes as the drag starts (the gap and the copy have none). Near the
list's top or bottom (within 30 px either side of the edge) it scrolls 10 px every 24 ms, the gap following. Let go, the
cues go there as one `move` (a single cue only if it moved, a group always) and the list shows the new order until the
show's answer (a refusal puts it back); the release is no click. The window losing the focus, a release it did not
hear, show mode or a moving cue deleted meanwhile drop nothing. Audio files dragged onto the window from the file
manager (GPUI's `ExternalPaths` drag) outline the list (`ring-2 ring-primary/70`, the bottom corners rounded but in a
panel window; not tinted as the web UI's `bg-primary/5` is) with "Drop audio files here" at the bottom (sliding up and
fading in, the other way out; the web UI's pill just appears), dimmed over the list, where a row stands in the place they
would go (not in the web UI, which draws a 2 px line between rows): the gap's look with the sound cue a file becomes,
titled by the file's name and with the number it will get (`jq_show::new_numbers`, as the backend numbers it), or the
count of several (audio files only), staying after the drop until the new cues are shown (in the same update) or
nothing is added, placed among the rows as a dragged row's gap
is, the rows making room by sliding, the chain arrow of the row above pointing into it; near the top or bottom the list scrolls, faster closer to the
edge (`edgeSpeed`). The drop is welcome only over the list: there the drag's move and release have their default
prevented, which our patched Windows backend turns into the copy cursor, "no" elsewhere (`vendor/README.md`; the web
UI's webview shows a copy over the whole window; Linux unpatched, not checked). Under a dialog the list is not
outlined. Dropped, they become sound cues there (`commands::add_dropped_audio` = `addDroppedAudio`: the copy
question as for picked files, other files left out with a warning, the first new cue selected and shown). Files
without an audio file show nothing. Not in the web UI: the group dialog's list takes dropped audio files the same
way (`dialogs/group.rs`; outlined round its rounded corners, the row standing for the files among its rows (which make room without sliding), scrolling near its edges),
adding them to the group there (`add_sounds` with the group), the first one picked. New shared pieces:
`drag::FileDrop` (following files over the window for a list), `drag::FileDrag::look`, `rows::files_row`, `drag::drop_zone`,
`widgets::hide_tips`, `widgets::dialog_open`, `media::is_audio_file`, `frame::in_panel_window`, the rows'
`Phase` (normal, gap, floating) and `Hooks` (the handle's press, the click after a drag).
Known differences: where the gap goes is worked out from the pointer and the rows' heights (past the middle of the row
and the gap together), where SortableJS swaps with the row the pointer enters and keeps a row of another height from
swapping back by its "last target" rule: the same for rows of one height, a few px apart next to scene markers; the
rows sliding do not shorten an interrupted slide as SortableJS does (`calculateRealTime`); the floating copy is drawn
from the cue as it is (SortableJS clones the row once) and has its own chain arrows, drawn over its rounded frame so they reach out of it uncut, as the clone's do; while rows are dragged a chain arrow goes with the row it starts from, pointing into whatever row is shown below it now, as the web UI's rows draw their own (a row here draws the arrow from the row shown above, faded and sliding as that row is, so rows below never paint over it; an arrow pointing into a scene marker or the end row is not drawn, the web UI's would reach over it); a scene marker's gap keeps its tint (as the web UI's gradient does) under the faded content. Checked in
tests only (moving one and several cues, a click on the handle, a lost release, files over and onto the list), not
on screen next to the web UI; dropping files not tried on Windows yet.

Open:
- Cue hotkeys (shown as badges, not taken as keys).
- Check the cue numbering (`jq_show::new_numbers`, which the backend uses and the row standing for dropped files
  shows): between 1.9 and 1.10 a new cue gets 18. "1.10" reads as the value 1.1, below 1.9, so nothing fits between
  them and the largest whole number in the list + 1 is taken.

Known differences: the last visible row can be partly cut off at the bottom; no sideways scrolling below ~700 px
(the layout never makes the panel that narrow); the header row sits outside the scroller.

### Running cues (`active/`) — partial

`panels/active/` (`ActiveCues`, rows in `rows.rs`), `running.rs` (`lib/running.ts`), `widgets::StickToBottom`
(`lib/stick.ts`). Done: the count in the title row ("x aktiv · y in der Lücke · …"), "Nichts aktiv.", playing rows
(number, title, badges for item, loop/vamp pass, the pause before the next pass with its time, speed, loading, paused;
times with the end warning, progress bar coloured paused/gap/looping/warning/normal with vamp regions; level meter,
pan meter and pan label; jump group −back/+forward/End with the settings' seconds; next-item button; fade,
pause/resume and stop), playlist gap rows, pre-wait rows (nested under their chain or on their own), follow rows
(dimmed, time until start, halt), row backgrounds (paused, vamp), tooltips and accessible names, sticking to the
bottom while rows are added, hover scrollbar. Every button is fire-and-forget through the store.

Known differences: the follow row's 70 % opacity fades each layer on its own; the pan meter is announced as a meter but its value text is not checked with a screen
reader. Open: disabled buttons for remote roles (`canControl`) belong to the web remote, not ported.

### Playhead cue (`PlayheadCue.svelte`) — partial

`panels/playhead.rs`, `rich_text.rs` (`lib/richText.ts`, also `plain_text` for the cue list). Done: number and title
on one baseline (title or "(unbenannt)" dimmed), script reference and detail text with their letter-spaced captions,
the detail text's formatting (bold, italic, underline, strike-through, nested), nothing cut off (texts wrap, the panel
scrolls with the hover scrollbar), "Ende der Cueliste." / "Keine Cues.", selecting and copying the texts
(gpui-base's `SelectableText`; Ctrl+C copies the selection before the cue list's copy, as in the web UI).

Known differences: each text is selected on its own (a drag does not run from the title into the notes); the
selection colour is gpui-base's default; a word longer than the line breaks where GPUI breaks it.

### Footer and notices (`Footer.svelte`, `Notices.svelte`) — partial

`footer.rs`, `media.rs` (`lib/media.ts`: missing files, copy progress, the folder actions), `notices/` (`mod.rs`: the
shown notices and their replacement by key, 5 at most, warnings gone after 8 s; `text.rs`: `lib/notices.ts`, the
wording of every kind and `noticeKey`; `layer.rs`: the column at the bottom right, a deferred layer above tooltips).

Done: the footer's copy progress, search message, media folder name with its menu (choose another folder with the
system's folder picker and `SetMediaDir`, open in the file manager, rescan; the entries enabled as the web UI does),
the status (folder not found / n files missing / all found, red when something is wrong), the Relink link (shown
as the web UI shows it, opening the relink dialog). Notices from the backend (`EventSink::notice`, also the remote's) and the rejection of every command
sent through `Store::send`/`Store::edit` are shown as notices (warning/error colours, dismiss button, replaced by
key), worded when drawn so they follow the language. The shared menu now marks disabled items disabled for
accessibility clients.

Open:
- The update notice (`update.available_notice`) comes with the update check (jq-app has no updater yet).
- Requests sent with `Store::request` directly (not `send`/`edit`) show their refusal themselves.

Known differences: a notice's text cannot be selected (GPUI text has no selection; the selectable `TextView` reads
markdown); the folder name is underlined solid, not dotted; the menu is the shared dropdown menu (content-wide, 30 px
items) where the web UI has a `w-56` popover of buttons; the
folder is opened with `open_with_system` (the platform's opener) where the web UI runs `xdg-open`/`explorer`.
Notices at start-up are seen by the native frontend (it listens from the start), the web UI's window sometimes
misses those sent before its listener is up.

### Stopwatches panel and dialog (`StopwatchesPanel.svelte`, `StopwatchesDialog.svelte`) — partial

`panels/stopwatches.rs`, `dialogs/stopwatches.rs`, `stopwatches.rs` (`lib/stopwatches.ts`, shared with the header's
pills; the dialog's naming and countdown limits), `input.rs` (`parseClock`). Done: per watch its name (dimmed when
stopped, " · overtime" in red), the time large (`text-4xl` mono, red in overtime, dimmed when stopped), Start/Stop,
Restart, Reset (fire and forget), the buttons wrapping under the time where both don't fit, the hover scrollbar;
without watches "The show has no stopwatches." with the link that opens the dialog. The dialog: hint, a row per
watch (name, kind select, countdown start typed as minutes, `m:ss` or `h:mm:ss`, put back when unreadable, 0 or over
100 h; remove), "+ Stopwatch" with the next free name, applied as one `set_stopwatches`; Apply disabled without a
name (with the tooltip), while sending and in show mode, where everything is disabled; closing with changes asks
(`askUnsaved`: keep editing / discard / apply). Opened from the panel's link and the show menu's row.

Known differences: the name and " · overtime" are two texts in a row: a long name is cut before the overtime note,
which always shows (the web UI cuts the whole line); the panel's link sits a space after the text in a wrapping
row. The dialog's grid is a row of fixed widths (`1fr 8rem 6rem auto` as flex). The panel matches the web UI on screen
within 2–3 px (rows a little lower); the dialog was seen only in the native app (opening it in the web UI needs a
click), checked against the shadcn classes.

## Editing

### Inspector (`inspector/`) — partial

`panels/inspector/`: `mod.rs` (`Inspector.svelte`), `body.rs` (`InspectorBody`, `context.ts`), `edit.rs`
(`lib/cueEdit.ts`), `header.rs` (`CueHeader`), `notices.rs` (`Notices`), `tabs.rs` (`InspectorTabs`, `inspectorTabs`,
`shownTab`, `noticesOf`), `rows.rs` (`FieldGroup`, `FieldRow`, `OwnMark`, `SelectRow`, `SwitchRow`, `NumberRow`,
`CountRow`, `toggle_row`, `switch_line`), `main_tab.rs` (`MainTab`), `control_main.rs` (`ControlMain`), `effect.rs`
(`EffectRows`, `ExitLoopFields`), `fades.rs` (`FadeRows`), `goto.rs` (`GoToFields`), `midi_fields.rs` (`MidiFields`,
`MidiMessageFields`), `osc_fields.rs` (`OscFields`); `options.rs` (`lib/options.ts`: outputs, loop/repeat counts,
group modes, actions, curves), `control.rs` (`lib/control.ts`: target modes, positions, pan curves), `midi.rs`
(`lib/midi.ts`: message kinds, MSC commands), `osc.rs` (`lib/osc.ts`: typed arguments); `sound_main.rs` (`SoundMain`),
`playlist_main.rs` (`PlaylistMain`), `item_overrides.rs` (`ItemOverrides`), `others_group.rs` (`OthersGroup`),
`widgets/mark_list.rs` (`MarkList`), `sound_times.rs` (next mark, next vamp, tidy marks), `media.rs` (`pickAudio`,
`importAudio`), `commands.rs` (`replaceSoundFile`, `replacePlaylistFile`, `addToPlaylist`); `notes_tab.rs` (`NotesTab`),
`widgets/rich_text_field.rs` (`RichTextField`, `lib/richTextEditor.ts`), `rich_text.rs` (`parsePieces`, `toggleFormat`).

Step 1, the shell, is done: the panel title; "locked" with its tooltip in show mode; Preview/Stop for one sound cue
with a file (pressed while previewed, tooltip with the bound keys, fire and forget); "Click a cue …" without one;
following the selection (several cues of the main list, else the selected cue) with a new body per set of cues,
the old one kept a frame so a field being typed in commits to its own cue. The edit model: a draft for one cue,
shared values or "mixed" for several; one cue → `update_cue` (a refusal puts the draft back), several →
`update_cues` (a refusal resets), a drag → `live_cue` and kept across show events. The preview progress bar with its
tooltip. The header: colour swatch (stripes for none/mixed) opening the colour field, number (not for scenes),
title, the control type select (`set_cue_type`) or the type badge, script reference, the scene hint; for several
cues the count, "n × Type" badges and the script reference; the linked box with Unlink or the hint for several cues.
Notices (open at first, caret, a notice with a place opens its tab, scrolls its field into view and flashes it
1400 ms ease-out from the stop colour, no flash with reduced motion). The tabs: which exist, the remembered tab, the
problem dots (with their accessible name), arrows move and open, the chosen tab scrolled into view, focus ring; the
tab panel scrolls with the hover scrollbar and is disabled in show mode. The row pieces (7rem label, indented sub
rows, the label on top where the panel is 22rem or narrower, measured). Main tab: a group's fields (start mode
rows excepted) and the Output select.

Step 2a, the main tab of cues without media, is done, arranged as `MainTab` does (fades for audio cues, a group's
fields, control, MIDI, OSC, GoTo, Wait, the Effect group for several of one type, Output). `ControlMain`: the stopwatch
and its action with "Stopwatches …" opening the dialog and "deleted" when the watch is gone; "Acts on" (previous entry
with its hint, chosen cues, all, an output); the cue picker with its filter (every word), the checkboxes (number in
mono primary, title cut off), its own scroll area and hover scrollbar, "n chosen", "No target" / "Target missing".
`EffectRows`: start/stop with "start at", pause, volume (fade to level / by / mute …), pan with the slider (one cue)
and its curve, rate, position (seconds, mark, to the end), exit loop (`ExitLoopFields`: how, level, end the cue),
reset, wait, group; duration and curve where the action fades. `FadeRows`: fade-in (with the playlist's hint),
fade-out with the end fade beside it for sound cues, curve. `GoToFields`: the target (cues of the list, a deleted one
named as missing) and "select only" / "select and start". `MidiFields`: "to <output>" or the hint, a box per message
(kind, channel from 1, program, controller and value, note and velocity, MSC device with its tooltip, command, cue and
list), remove, "+ Message" (a copy of the last one's channel). `OscFields`: the device (or none) with "create
devices", per message address and arguments in mono (typed as `1`, `1.0`, `"text"`), remove, "+ Message".

Step 2b, the main tab of sound and playlist cues, is done. `SoundMain`: the file (name read-only with the path as
tooltip, "Choose file" for a placeholder, replace with the retitle question), the range with its timing warnings
(start/end, for several cues the shared range), `FadeRows`, loop count and delay, the vamps (start/end, remove,
"+ Vamp" at the next free place), the marks (`MarkList`: mono fields, remove, "+ Mark" at the preview's position or
after the last mark, with its tooltip). `PlaylistMain`: the items with number (a warning while the file is missing),
name with the path or "missing" as tooltip, `ItemOverrides` (tinted while an item has settings of its own; the
popover with its own start, end, fades, curve, volume, pitch, rate, reset), replace, up, down, remove, "+ Item"; the
count; gap, repeat, shuffle; the fades with the per-item hint. `OthersGroup` for every cue with media: the show's
default or an effect of its own, with fade, scope and reduction for one cue. Picking files: the copy question
(Cancel / Don't copy / Copy), `ClashDialog`, the retitle question; questions from a region go through `Store::ask`
(`StoreEvent::Ask`, answered by the main view's dialog host).

Step 3a, the Sound and Flow tabs, is done. `SoundTab` (`sound_tab.rs`): for one cue the level on a fader slider
(`fader.rs` = `lib/fader.ts`: the taper between the show's level limits as the slider's value mapping, in tenths of a
dB, the bottom silence, back to 0 dB on a double click; dB in the number field), the warnings below it (silenced,
capped), pan, rate and transposition as sliders (each with its number field and unit), for several cues number
fields; "preserve pitch"; the rate hint. `Normalization` (`normalization.rs`): loudness and true peak, the offset or
the suggestion, "Measuring …" / "Not known", a playlist's measured and normalized counts, the stale warning,
Normalize / Recalculate (`normalize`) and Remove. `FlowTab` (`flow_tab.rs`): pre-wait; "start the next cue" (own
mark), the point every edited cue offers (`cue.rs`: `advance_points`, `advance_at` keeping the seconds,
`AdvanceKind`), its seconds after the start or before the end with the hint, "counts as" where the cue type reads the
point otherwise; a loop exit cue's "exit of" (`loop_cues`, the missing one named, the warning when it is no longer in
the target); Repeat for top-level cues with "blocked" or "ignored" below it. Compared on screen with the web UI
(Windows, a sound cue of the demo show, the inspector in the narrow layout): the fader thumb sits where the web UI's
does; rows run about 1 px (slider rows 2 px) taller each, as in the earlier steps.

Step 3b, the Trigger tab, is done. `TriggerTab` (`trigger_tab.rs`): for one top-level cue the keys table (the
captions, the hotkey field, the MIDI cell, the hint, "the same key also starts …" from `hotkey_shared`, the group's
own mark while linked); the MIDI cell learns (`midi_learn`, disabled with its tooltip without a MIDI input), shows
"Press on the controller …" pulsing (`animate-pulse`, still with reduced motion) with Cancel while learning, else the
learned control short (`midi_trigger_short` = `fmtMidiShort`, the full one as tooltip and accessible name) with its
×; leaving the tab or the cue (or the body going) ends a learn still pending for it. "Trigger on release" with what
releasing does; "Second trigger" ("Next item" only for playlists, "mixed" for several) and the exit's rows for "Exit
loop". `widgets/key_capture.rs` (`KeyCapture.svelte`): click, press; Delete removes; a second click or leaving
cancels; while it records the window's keys rest (`capturing`, `keyCapture.active`; Esc, Tab and Ctrl+C are recorded
too, as in the web UI); the keys as `kbd`s; an optional ×. `keys::chord_of` (`chordOf`): named keys by their code, a
character key by the code of the key that types it on the current layout (asked from Windows, as the Tauri app's
`key_labels.rs`; elsewhere the US place, or the character itself where the US layout has none), `key_parts`.

Step 3c, the Notes tab, is done. `NotesTab` (`notes_tab.rs`): the detail text in `RichTextField`
(`widgets/rich_text_field.rs`), `h-72`, "mixed" as placeholder for several cues with different texts. The field: the
formatting bar (a button group of bold, italic, underline, strike-through with their tooltips and keys; a press keeps
the focus in the editor), the editor (gpui-component's `Textarea`: undo, pasting, input methods, soft wrap) with the
formats drawn as you type and the markers faint (`rich_text::editor_highlights`, text decorations, so bold runs wrap
where they are drawn), Ctrl+B/I/U and Ctrl+Shift+X (`formatShortcut`), a format switched for the selection as one
undo step (`toggle_format` = `toggleFormat`); the text is sent when the field is left and only when it changed;
read-only in `text-fg-2` with the not-allowed cursor in show mode; the focus ring only where the keyboard brought
the focus. Compared on screen with the web UI (a playlist cue of the demo show): within 1–3 px.

The preset box is done (`preset_box.rs` = `PresetBox.svelte`, its own view under the notices, made once a single cue
from a library preset is shown): closed at first; the summary with the books icon, "From preset:", the title and how
the cue compares (as in the preset, n fields changed, revision n available with its icon, no longer fits, library not
installed), the caret; open: library and revision, the preset's problem in red, the parameters (`PresetParams`, the
cue's values again whenever the cue, its values or the installed preset change) with "Apply parameters" (enabled once
changed and valid), the changed fields each with its reset (ghost icon button, tooltip), "Update to revision n" or
"Reset all", "Detach" with its tooltip, the update text; show mode locks it. `CueInfo.preset` is mirrored in
`model.rs` (`PresetState`). Known differences: the caret swaps up/down instead of rotating (as the notices'); checked in
tests only, not on screen.

Open: `EditDialog` drafts
(`lib/draftHistory.ts`). The `cueId` prop is `Inspector::pinned` (the group dialog's; its frame's corners are painted
in the dialog's card colour, `PanelFrame::on`). Step 3b is checked in tests only, not yet on screen next to the web UI.

Known differences: no error boundary (a panic in GPUI ends the process; the native code must not panic instead);
a count row (loop, repeat) is always as tall as its number field, where the web UI's grows by 4 px when "n times"
shows the field;
the colour field draws its own picker in the popover (a saturation/brightness area, a hue slider, presets and a hex
field) where the web UI opens the system's colour dialog (`<input type="color">`); the item overrides popover reads the cue's draft, so it follows
edits made while it is open; a dropdown that fits on neither side of its trigger stays on its own side and scrolls where bits-ui
would take the side with more room; in the linked box the "unlink" glyph sits after the text block, not inline at the end of
its last line; the notices' caret swaps up/down instead of rotating; a number field with a unit shows its arrows only
while focused. Step 2a: the slider's thumb grows (12 → 13.8 px) where shadcn scales it; the cue filter's placeholder
is set once per field and not re-translated on a language change; the placeholder of an editable text field without a
unit is in the field's own font (gpui-base draws it so), not in `text-xs` sans; an OSC
integer beyond i32 is sent as a float (the web UI's number has no limit); rows of the cue picker are 25 px where the
browser lays out 24.6 px without rounding. Compared on screen with the web UI for pan, volume, MIDI, OSC, GoTo, exit
loop, start/stop, position and fade cues (in show mode, the inspector moved into the show layout): within 1–3 px. A stop cue (a start/stop cue that stops) also offers "all running" and "on an output" as targets, which the
web UI leaves out although the backend stops them; switching it to "start" puts such a target back to the previous
entry.

Step 3c's known differences: the editor has no `resize-y` grip; a line wraps only at spaces, where the browser
also breaks after a hyphen; in show mode
the editor is read-only (it can take the focus), where CodeMirror's locked content cannot; the placeholder is in
gpui-component's muted colour, not `text-dim`.

Step 3b's known differences: the key field's resting border is solid, not dashed (it shows only under the
pointer); GPUI does not tell the numpad's keys from the top row's, nor a key's place on Linux, so a character key
recorded there carries the US code (a German Z is `KeyZ` where the web UI records `KeyY`).

New shared pieces: `widgets/color_field.rs` (`ColorField`, `parse_hex`), `select_or` (a select with a placeholder
for no or mixed value), `toggle_group_with` (`ToggleLook`: small, disabled, no item picked), `NumberField` unit,
placeholder and `on_change`, `Store::edit_or` (a callback on refusal), `commands::unlink_cues`/`update_cues`.
The stand-in `panels/empty.rs` is gone.

### Waveform (`waveform/`) — done

`src/waveform/`: `mod.rs` (`lib/waveform.ts`: `Times`, handles and dragging them, `settleTimes`, `toggleMark`, the fade
envelope with `fadeGains` of `lib/cue.ts`, `levelOf`, `trimTimes`, `rulerTicks`, `rulerLabel`), `peaks.rs`
(`overviewPeaks`, `lib/peakTiles.svelte.ts` and the Tauri commands behind them: a global over the peak cache the show
thread uses, read off the UI thread, overviews kept per file version and resolution, views redraw when the peaks
arrive; a failed read is tried again when the file is shown anew; detail `Tiles`; `audible_range`), `view.rs`
(`Waveform.svelte`), `timeline.rs` (`WaveformTimeline.svelte`, `lib/waveformCanvas.ts`); `dialogs/waveform.rs`
(`WaveformDialog.svelte`, `WaveformTimes.svelte`); `draft_history.rs` (`lib/draftHistory.ts`); `format::position`
(`fmtPosition`).

Step 1, the inspector's waveform, is done: under the file in `SoundMain` (not while the file is missing or being
copied), `h-20` on the canvas colour with the line border; "Computing …" or the error until the peaks are there; the
peaks one column per pixel, mirrored; the fade-in and end fade shaded with their curve in the fade colour (in dB from
the show's minimum level); vamps, the dimmed parts before the start and after the end, marks, the running cue's
position; handles for start, end, vamp edges and marks (the diamond) with their tooltips and accessible names, dragged
anywhere in the window and sent as one `update_cue` when let go (a click without a move sends nothing; an end within
5 ms of the file's end becomes "to the end"); a double-click sets a mark or removes the one within 8 px; in show mode
no handles and no hint. The hint and the "Expand" button below it, which opens the dialog.

Step 2, the waveform dialog, is done (`DialogKind::Waveform`, opened where `canOpenWaveform` allows): the title with the
cue's number and title and "locked" in show mode, `max-w-7xl`, `h-[min(820px,100%-2rem)]`, the focus on the dialog
first. The toolbar: Play/Stop (pressed while previewing, the tooltip with Space or "no preview output"), from the
start, 5 s before the end, the range, trimming silence off the start or end (from the file's peaks off the UI thread;
"silent" as a warning), the playing position or the cursor or its hint, zoom out/in/whole file. The timeline: the
ruler with steps that leave room for their labels, the peaks one column per pixel at about 200 per second, detail tiles
fetched around the view when zoomed in further (nearest first, three at a time, 128 kept), fades shaded with their
curves, vamps with their labels, dimmed outside start–end, marks, the cursor, the preview's position (followed when it
runs out of sight); handles for start and end (with their tags), vamp edges, marks and both fades, dragged anywhere in
the window; a click places the cursor and a scrub ends playing from there while the preview runs; a double-click sets
or removes a mark; Ctrl+wheel zooms around the pointer, the wheel scrolls sideways when zoomed (a notch glides); the
hover scrollbar's thumb (`role=scrollbar`, dragged, a press beside it jumps there, arrows, Shift, Page Up/Down,
Home/End when focused). The hints, the rate hint. The fields: start, end, fades (each with the crosshair that sets it to
where the preview plays, else the cursor), the end fade, the curve; the vamps (fields, crosshairs, remove, "+ Vamp" at
the position) and marks (`MarkList`, "+ Mark" at the position) in a scroll area. Edits stay in a draft, "Done" sends one
`update_cue` (nothing changed: it just closes), closing otherwise asks about unsaved changes; undo and redo step
through the draft while it is on top (`DialogView::claims_undo`, `claimUndo`); Space works the player (not from a
field, nor from a control reached with Tab while editing; GO wins in show mode; `DialogView::takes_space`); a cue
deleted meanwhile closes it, closing stops its preview. In show mode only playing works. New shared pieces:
`dialog_header_with`, `edit_footer_with` (an apply button's own label), `Store::warn` (a warning of the UI's own,
`notify({ level, message })`, worded when drawn), `DialogView::own_focus`; icons for the toolbar and the crosshair.

Known differences: the peaks are drawn one column per pixel (the inspector's: the web UI scales 1000 strokes into the
box); the time under the pointer is measured inside the border, where the web UI's includes it (under 1 px). The
dialog's timeline keeps its own scroll offset instead of scrolling a wide element; a wheel notch zooming with Ctrl
counts as 100 px of `deltaY`; the thumb shows while the pointer is over the timeline, not also for a moment after
scrolling. Neither step is compared on screen with the web UI yet.

## Dialogs and other screens — partial

The dialog widget (`widgets/dialog.rs`) and the shared parts of edit dialogs (`dialogs/edit.rs`: `EditDialog`'s
footer and `leave`) and questions (`dialogs/question.rs`: `QuestionDialog`, `ask`, `askUnsaved`) are done; a region
asks for a dialog with `Store::open_dialog` (`dialogs::DialogKind`), the main view opens it on its `DialogHost`.
Done: overlay (`bg-black/55`, closes on a click unless a question), the box in the window's middle with shadcn's
classes, fade in (100 ms), focus moves in (the ×; a question's default answer) and back on close, Tab and Shift-Tab
stay inside (gpui-base's focus trap), role dialog/alert dialog with the title as name, modal; Esc as
`dialogEscape()` (closes with "close first", a question only with an Esc answer; otherwise panic); GO, panic and the
transport keys work while one is open (the host is inside the main view); behind a dialog the cue list's keys,
clipboard, undo/redo and "Go to" do nothing (`inDialog`); a dialog's control reached with Tab keeps Space in edit
mode (`isTabbedControl`). Known differences: GPUI's `opacity` fades the box's shadow on its own; while it grows
the pointer hits it where it will rest (the scale only changes what is painted). Draft undo (`claimUndo`, `DraftHistory`): a dialog claims it with `DialogView::claims_undo` (the waveform
dialog). An edit dialog can stay open on applying (`Draft::stays`, `closeOnApply={false}`) and show a status
in its footer (`edit_footer_status`); a dialog can take Esc itself before closing (`DialogView::escape`).

### Settings (`settings/`) — done

`dialogs/settings/`: `mod.rs` (`Settings.svelte`, `SettingsNav.svelte`), `search.rs` (`SETTINGS_GROUPS`,
`settingsView.svelte.ts`, `SettingsPanel`, `SettingGroup`, `SettingRow`, `SettingsBadge`), `rules.rs`
(`lib/settings.ts`: `TAB_FIELDS`, `withEdits`, `changedFields`, `tabProblems`), `tabs.rs` (`DeviceTab`, `ShowTab`,
`UiTab`, `MediaTab`, `StatusBar`); `audio_setup.rs` now has the routing rules (`fits`, `mainLimit`, `previewLimit`,
`previewMode`, `routingChanged`, `channelsValid`, `previewOverlaps`); `format::megabytes`, `format::default_config`.

Step 1, the shell and four tabs, is done: `max-w-240`, `h-[min(44rem,100%-2rem)]`; the draft of the machine settings,
"Apply" sends only the dialog's fields (`withEdits`) and stays open, what the backend runs then is the new baseline;
nothing changed: Apply disabled and "Close" in place of "Cancel"; Apply disabled with its tooltip while channels do not
fit; closing with changes asks (`askUnsaved`); the footer counts the changes or says the settings are this computer's.
The nav: the search field with its icon and the `Ctrl + F` key (Ctrl+F focuses it, Enter opens the first hit's tab,
Esc with `close_first` clears a query before it closes the dialog), the tab list (gpui-base's vertical `Tabs`) under
its group headings with icons, the open tab, the hits while searching (no hits: 40 %), the problem dot (device failed
or too many channels, routing pairs that do not fit or a failed preview device, MIDI or OSC ports that failed) and
the changed dot; Up/Down/Home/End open the tab they move to. The panels: title and description, while searching
every tab with hits showing only the rows found (their group headings with them) and "Nothing found for …"; a new tab
starts at its top. The rows: 11rem label with its badge ("At once" with its tooltip), the control with its hints.
Tabs: audio device (status bar running/failed with rate, channels, buffer and "requested …"; host, device with "list
again", channels typed live with the device's default format and "up to n" or "only n", buffer with the JACK hint,
disk underruns, keep-alive signal with its level slider in dBFS), flow (FADE ALL, panic fade, GO lockout, warning
time, in seconds with their hints), operation (language, start-up, wheel, Esc with the link to the keys tab, focus
warning, updates), media files (watching, the peak cache's size and bar, "Clear peak cache" at once).

Step 2, the routing, MIDI and OSC tabs, is done (`routing.rs`, `ports.rs`). The panel's groups now take a badge
("This show") and a note at the title's right (`badge`, `aside`), a text while they have no rows, and the panel a note
under its title; the status bar has its grey "off" state; `tabs::live_input`/`show_live` are `liveNumber` (the
channels field uses them too). Routing: per output of the show its first channel (written as typed, an emptied field
writes nothing, shown again when left; "Channels n/n+1", red with "do not exist (n channels)" where the device lacks
them), "The show has no outputs."; the preview's output (off, a pair on the audio device, its own device:
`AudioSetup::set_preview_mode` = `setPreviewMode`) with the preview device's error, its device (a stored one that is
gone stays, named as not found) and first channel with the overlap warning. MIDI: the note with the link to the keys
tab, the status (input and output, each with its error), the input port with "opened on Apply" while it differs, the
MSC device ID, the output port; the ports listed off the UI thread when the dialog opens (`jq_midi`, a failure is an
error notice). OSC: the status (listening on, error, not listening), the port, the commands as `kbd`s, and for each
device of the show its address on this machine (mono, the show's address as placeholder, emptied = removed).

Step 3, the keys tab, is done (`keys_tab.rs`, `key_rules.rs` = `ACTION_GROUPS`, `keysOf`, `bindKey`, `keysChanged`,
`resetKeys`, `displacedText`, `isFixed`). The filter (all, assigned, changed; not while searching) and "Keys to
default"; the table head; per group its title, what it acts on and the step sizes (jumps in s, volume in dB, pan and
rate in %, `h-7` number fields that cannot go below their minimum, so `settingsProblem` has nothing to catch); per
action its name with Esc as panic's reserved key (tooltip) and the changed dot, two key fields (`KeyCapture`, the second
disabled without a first), the MIDI cell ("keys only", the learned control with its ×, removed at once with
`set_settings`; "Learn", disabled with its tooltip without a MIDI input in the draft; "Press on the controller …" with
Cancel), the reset to its default keys, the note on the last change (a reserved key refused in red, keys taken from
other actions in the fade colour while they are not applied); "no action is assigned" / "all keys are as in the
default"; the table head sticking to the top while the table scrolls under it (`stuck_head`); the reserved keys,
folded, the caret turning in 150 ms (still with reduced motion). Learning with a MIDI input chosen but not applied first opens it alone
(`openMidiPort`; its failure is an error notice) and then learns; closing the dialog ends a pending learn. Rows are
found by their keys and learned control too. New shared pieces: `widgets/midi.rs` (`learning_note`, `midi_label`, now
also the Trigger tab's), `NumberField::set_height`, `Store::fail_key` (an error of the UI's own, worded when drawn); the
panel takes tables of rows that draw themselves (`table`, `plain_row`, `table_empty`), groups with a scope and fields
(`group_of`) and pieces above and below the settings.

Step 4, the web remote tab, is done (`remote_tab.rs`). The bridge now keeps the remote's devices as the Tauri setup
does (`remote-clients.json` in the config folder, loaded at start and saved through the writer; a join request is a
notice; status changes go to `Store::remote`, `ui.remoteStatus`), and `Store::change_remote` lets devices in, gives
roles, keys and preview and removes them (the Tauri app's remote commands; a refusal is an error notice). The tab: the
status (listening on, off, the error as its notice), the server on or off and its port (in the draft), the addresses
with their QR codes (asked off the UI thread whenever the port the server listens on changes), the preview while idle
with its hint, the security and firewall notes; the requests with Watch, Operate and Decline, the address and "probably
a known device"; the devices with their role, preview, Remove, when
they were last seen (green while connected) and their own keys; "No devices yet". The remote's error is the tab's
problem dot. The header's remote badge (`Header.svelte`): shown while a device is connected or asks to join, the
count and "+n" waiting, the tooltip, opening the settings at this tab. New shared pieces: `destructive` (the
destructive button), `format::date_time` (`toLocaleString`). The remote page is the web UI's: the bridge serves it
like the Tauri app, in a development build from the Vite dev server first (`remote::server::dev_server_asset`, shared
with it), else from the built `app/dist` of the source tree (`cd app && npm run build` refreshes it). Packaging must
embed those files instead.

The libraries tab is done (`library_tab.rs` = `LibraryTab.svelte`; the operations in `library.rs` =
`lib/library.svelte.ts`): the description; "Libraries" with the "now" badge, a row per bundled or installed library
(named by its name, or its file when it cannot be read; found by its file and author too), the outline badges "Built in"
and "Own" (`Badge::Bundled`, `Badge::Own`), why it cannot be used (warning icon, `text-stop-soft`) or its description,
facts (author, revision, presets, languages) and "not in use" when a newer revision is installed; "Offer when adding
cues" (a switch, its text a label that switches too), "Edit …" (own) or "Copy to edit" (the others, with its tooltip;
the copy named "… (own copy)" in English and German, "… (2)" in other languages) opening the editor, "Export …" (the
system's save dialog with the English name as file name, written off the UI thread), "Remove" (installed ones; asks,
Cancel focused, Delete destructive). "Add": "New library" ("My presets", opened in the editor), "Install library …"
(picks a `.jqlibrary` and opens the import dialog), "Open folder" (made first), "Read again", the libraries folder in
mono. Everything applies at once, also in show mode. When the list changes length while the "Add" rows are in view,
the area scrolls by as much, so they stay under the pointer (the browser's scroll anchoring; `ListAnchor`, corrected
one frame later). Rows with the same label (two libraries named alike) get ids of their own (`Panel`), which an
accessibility client needs. Not compared on screen with the web UI yet.

Known differences: Enter on a hit opens its tab but does not put the focus on its first control or scroll it into
view; Left/Right do not move between the tabs (the vertical tab list takes Up/Down, Home/End also open the tab);
while searching the open tab stays announced as selected; the badge is not reachable with Tab and its uppercase text has
no `tracking-wide`; the escape hint's link sits on its own line where the text wraps; the narrow layout (`max-sm`,
nav above the panel) is not there; the device select has no tooltip with the device's description. Step 2: the
number fields (channel pairs, MSC ID, OSC port) are text fields without the browser's step arrows, as the channels
field; an MSC ID above 126 is not taken (the web UI writes any whole number its field reads); the preview device's
error is worded (`errors.rs`) where the web UI prints the detail as it is. Step 3: the grid's columns are flex parts of the row
(the same widths where no minimum applies); the key fields' accessible names are set when the dialog opens and do not
follow a language change made while it is open; the table head sticks to the top as a copy drawn over the scroll area
(placed from the last frame's layout, as the cue list's scene marker). Step 4: no "Use host keys" button (on purpose;
a device resets its own keys itself); a URL cannot be selected (`select-text`), but a button next to it copies it (a
check for a moment; not in the web UI); a date is written as the program's language writes it, not the system's
locale. Not compared on screen with the web UI yet.

### Other dialogs — partial

Open: the other file pickers.

Saving a cue as a preset is done (`dialogs/library/save_preset.rs` = `SavePresetDialog.svelte`, `preset_draft.rs` =
`lib/presetDraft.ts`, `DialogKind::SavePreset(cue)`, one at a time): opened by the cue menu's "Save as preset …" for one
selected cue that can become a preset (`can_save_as_preset`: no sound cue with a file, playlist or stopwatch cue, a
group only of such), the cue taken as it was then. `max-w-180`, `h-[min(46rem,100%-2rem)]`, titled with the cue's
label; the library (the operator's own ones in use, the first chosen, or "New library …" with its name, "My presets"
to start), beside it "Save as" (a new preset or "Replace …" one of the library's, which takes its title, description,
search words and category); the language tabs (the chosen library's languages joining), the title with its
placeholder buttons (`{id}` put at its end) and "Inserted as: …" filled with the defaults, description, search words,
category (none, the library's, or "New category …" with its name); "Parameters": every value that can become one
(`candidates`: OSC address parts and arguments, MIDI numbers with the channel shown 1–16, MSC cue and list, durations,
a volume cue's level, inside a group by its cue) with its place and value, chosen ones `bg-panel-2` with their
placeholder (mono, `border-destructive` while not letters, digits and "_"), label and, for numbers without a map,
minimum and maximum; "Link this cue to the preset", and the hint when a library is made for it. "Save preset" is
disabled with the reason as its tooltip (a library name, a title, a category name, placeholders used once, labels,
the value within its range) and in show mode; it makes the new library first (kept as the target if the save is then
refused), sends `save_preset` and, done, says "Preset … saved to …" and closes; closing otherwise asks (always
changed, as the web UI's `dirty`). New shared pieces: `dialogs/library/languages.rs` (`LanguageTabs.svelte` as
`language_tabs` over the `Languages` trait, `library_languages`, `set_text`; the library editor uses it now),
`preset_draft::parse_keywords`/`keyword_text`.
Known differences: the two-column rows stay two columns in a narrow window (the web UI's `max-sm:grid-cols-1`), the
grids are flex rows of the same widths; the placeholder buttons have accessible names of their own text. Checked in
tests only (making a library and saving into it, the checks, replacing a preset, the menu entry), not on screen next
to the web UI.

The import dialog is done (`dialogs/library/import.rs` = `LibraryImportDialog.svelte`, `DialogKind::LibraryImport` with
the file in `Store::library_import`): opened by the settings' "Install library …" and at start with a library file on
the command line (`startup::library_arg`), also without a show; a second file while it is open takes its place.
`max-w-160`, `h-[min(38rem,100%-2rem)]`; "Reading the library …" with its turning circle (not with reduced motion)
while the file is read off the UI thread; why it cannot be installed (`role="alert"` box), or the books icon, name,
facts with the devices and ports, description, website in mono and how it compares with what is installed (older in
`text-stop-soft`), then the presets by category (the type's icon, the title with the default values, description;
"Other" for those without a known category); the file name in the footer, Cancel and "Install"/"Replace" (disabled
while reading or installing; done, the notice "Cue library … installed" and the dialog closes, a refusal is an error
notice). A notice of the UI's own can now carry values (`Store::warn_with`). New icon: circle-notch.
Known differences: a library file opened while the program runs (the Tauri app's single instance passes it on) is not
taken: jq-app has no single-instance handling yet; the website and the error text cannot be selected.

The library editor is done (`dialogs/library/editor.rs` = `LibraryEditorDialog.svelte` with `LanguageTabs.svelte` and
`LocalizedField.svelte`, `DialogKind::LibraryEditor(id)`, one at a time): `max-w-200`, `h-[min(48rem,100%-2rem)]`, the
title with the library's name; the language buttons (pressed state, the one written in `border-primary bg-primary/15`),
"Add language" (a select of the 15 offered languages not there yet), the hint to add English; "Library" (name and
author side by side, description, website in mono, revision), "Categories" ("+ Category" as "category-n" named "New
category"; each with its remove button, its presets then without one), "Network devices" (name, port 1–65535,
remove disabled with its tooltip while a preset sends to it), the presets (caret, title in the language written in,
id in mono, up, down, remove; unfolded on `bg-panel-2`: title and category, description, search words, a row per
parameter with its label and for a number minimum, maximum (disabled for a mapped one) and default, the revision
with the hint). Every text is written in the language chosen (an emptied one left out), an empty field shows another
language's text as its placeholder; Apply stores it and stays (the stored library the new baseline), with the problem
as the tooltip of the disabled button; "Export …" in the footer while nothing is changed; closing with changes asks.
Language names are new catalog keys (`library_edit.lang.<code>`, the names `Intl.DisplayNames` gives in English and
German), as there is no `Intl` here. New shared widget: `widgets/textarea.rs` (`textarea.svelte`, growing from two to
twelve lines). New icons: arrow-up, arrow-down.
Known differences: the narrow layout (`max-sm`, one column) is not there; the caret turns at once, without the
transition; a text field shows the stored text after Apply (the same as typed, unless it was only blanks). Checked in
tests only, not on screen next to the web UI.


The library dialog is done (`dialogs/library/` = `LibraryDialog.svelte` and `PresetParams.svelte`, `library.rs` =
`lib/library.svelte.ts`, `DialogKind::Library(Place)`, opened by "From the library …" of the cue list's add menu and
the group dialog's, the cue going after the selection or the group's picked cue): `max-w-264`,
`h-[min(42rem,100%-2rem)]`; the scopes (all, recently used, favorites, each library under a line with its
categories indented, each with its icon and count, the scope `bg-selected` while nothing is searched for; recently
used is the scope at first once there are some); the search field with its icon, focused on opening (titles filled
in, descriptions, keywords, category and library names in the language and English, the cue type, every word, case
and accents ignored); the presets as a list box (the type's icon, the title with the default values, library and
category, the library left out in its own scope; picked `bg-selected`, else the hover colour; the star shown under
the pointer, while a favorite (primary, filled) or focused with the keyboard, its tooltip, applied at once); the
first shown picked whenever the picked one is not; Up/Down from the search field (anywhere in the dialog that leaves
them) move the pick and scroll to it, Enter in the search field or a usable text parameter inserts, as does a double
click; the empty list says why (none enabled, nothing found, no recent, no favorites, empty); on the right the title
with the parameters, library and category, the description, the parameters (two to a row, a text a row of its own;
numbers with their range, step and unit, texts typed live, choices; each problem in red under its field), the device
an OSC preset sends to (used, or added with its port), "Insert" (disabled with its tooltip in show mode or with
parameters that cannot be used; the dialog closes once the cue is in, which is selected and scrolled to; a refusal is
an error notice). The libraries are read in this process (`Store::libraries`, the bridge's `Libraries` with its
change callback), so nothing is loaded first ("Loading libraries …" never shows); favorites go through
`Store::change_libraries`. The parameter check is the backend's (`jq_library::value_problem`). New icons: star (bold
and fill), clock-counter-clockwise, squares-four, arrow-circle-up.
Known differences: the narrow layout (`max-md`, one column) is not there; accents are folded for Latin letters only
(the web UI decomposes every letter); a wrong-type value says "Enter a number" for any parameter (the web UI says
"Pick one of the choices" for a choice), an integer with a fraction says the range; Enter on a focused star toggles
it, where the web UI inserts; a text parameter's `max_len` does not stop typing (its problem says so). Checked in tests
only, not on screen next to the web UI.
To revise: the keyboard path through the dialog. With Tab a preset cannot be picked to insert (the rows are no Tab
stops; only Up/Down from the search field move the pick), and Tab stops at every row's star, hidden until focused,
which feels unintuitive.

The group dialog is done (`dialogs/group.rs` = `GroupDialog.svelte`, `DialogKind::Group`, opened by the inspector's
"Edit group (n) …"): the title with the group's number and title and "simultaneous"/"sequential", `max-w-6xl`,
`h-[min(760px,100%-2rem)]`; the group's cues as a list box (number in mono, title, type; picked `bg-selected`, else
the hover colour), the first picked at first, "No cues yet …" while empty; up, down, duplicate (the copy picked),
delete (the next cue picked, else the one before; also the Delete key, not while typing, in a menu or recording a
key), "+ Sound" (picks files), "+ Volume", "+ More" (the add menu without groups and scene markers, no icons;
"From the library …" opens the library dialog for the place, as the web UI's `addCue`), each new cue after the picked one and picked (`commands::add_cue`, `Place`, the web
UI's `addCue` with a group); the hint for the group's mode; on the right an inspector pinned to the picked cue
(`Inspector::pinned`, the web UI's `cueId`; the tab chosen last is shared by every inspector, as `inspectorView`) or
"Select a cue on the left."; Done. Undo and redo stay the show's while it is open (`claimUndo` with `SHOW_HISTORY`); "Edit group"
of a nested group in its inspector switches it to that group (one group dialog, `ui.groupOpen`), and a back button
before the title (not in the web UI, which has no way back; disabled at the top level, named by the new keys
`group.back` and `group.up`) goes up to the
group it came from, the nested group picked; a nested group deleted meanwhile goes back up, the outermost closes it; show mode locks the buttons. Known differences: the list's rows are buttons in the
Tab order (as the web UI's), announced as options; a long cue number widens its column (up to 40 % of the row, then
cut with an ellipsis) where the web UI's runs over the title; not compared on screen with the web UI yet.

The remaining questions are done: new level limits that would lower or silence cues ask first (`setLevelLimits`: the
cues named, six at most, "Adjust" applies, Cancel focused; cancelled, the fields show the limits again), and "clean up
media folder" (`cleanMediaFolder`, `media::clean_media_folder`): "all used", else the count, size and first eight
files with Delete as the destructive answer, then what was deleted and what was not, with its reason. The folder is
read and the files deleted off the UI thread by `jq_backend::clean_media`, shared with the Tauri app now. A question's
answer can be destructive (`Answer::danger`). Known difference: the files that could not be deleted are worded with
their reason, where the web UI lists them as "[object Object]".

The relink, recovery and About dialogs are done. Relink (`dialogs/relink.rs` = `RelinkDialog.svelte`, from the
footer's "Relink …"): a row per missing file (`media::missing_files`, now with the cues using it as `cueLabel` names
them), "Choose file …" picking one audio file (`pickAudio`, the copy question included) and sending `relink_file`;
"Linking …" and every button disabled meanwhile; only in edit mode and not while searching; the list follows the
show ("All missing files have been relinked." once empty); the list scrolls within 60 % of the window's height.
Recovery (`dialogs/recovery.rs` = `RecoveryDialog.svelte`): opened by the main view whenever the show has an autosave
not yet decided on (`view.recovery`, also at start), closing itself once it has none; the time as
`dateStyle: 'medium', timeStyle: 'short'` writes it (`format::date_time_short`); no ×, Esc and the overlay do not answer
it; both buttons disabled from the choice on (a refusal is an error notice and enables them again); the focus starts
on "Discard", as bits-ui's alert dialog focuses its first button. About (`dialogs/about.rs` = `AboutDialog.svelte`, from
the app menu and the start screen; it opens without a show too): icon, "jQ", "Player" and the version on one
baseline, tagline, copyright, the licence paragraph with the source's address in mono, the tabs "GNU GPL v3" and
"Libraries used (n)" (the open one primary, the other ghost), the GPL's text and the sections of packages, each
unfolding its repository, note and licence texts (the texts and the repository selectable). The licence data is
`app/src/lib/licenses.json`, embedded and parsed off the UI thread when the dialog first opens.
Known differences: no update check, status line or "Check for updates" button (jq-app has no updater yet); the
libraries listed are the Tauri app's (`licenses.json`), not jq-app's (its own list comes with packaging); the source's
address in the licence paragraph is a link (primary, underlined while hovered) that opens in the browser, where the web
UI has it as selectable text (a selectable text here has one font); it is not reachable with Tab; a package's row lines up its
parts at their bottoms, not on one baseline. Not compared on screen with the web UI yet.

The outputs and network devices dialogs are done (`dialogs/outputs.rs` = `OutputsDialog.svelte`,
`dialogs/devices.rs` = `DevicesDialog.svelte`), as the stopwatches dialog: a draft applied as one `set_outputs` /
`set_devices`, Apply disabled with its tooltip while invalid, closing with changes asks, everything disabled in show
mode. Outputs: a name per output, the main output's remove button disabled with "The main output stays" on a
wrapper, "+ Output" as "Output n"; one still used by cues is refused by the backend (a notice) and the dialog stays.
Devices: name, address (mono), port, remove, "No devices yet.", "+ Device" (lighting desk at 192.168.1.20:8000); a
port is valid as a whole number from 1 to 65535. Opened from the show menu's rows and (devices) the OSC cue's "create
devices" link. The "Port" caption is the new key `devices.port` (the web UI has it hard-coded). `ReloadDevices` was
already done as the audio menu's and device tab's "list again". Known differences: the port is a text field without
the browser's step arrows (as the settings' number fields); the columns are flex parts of the row (`2fr 2fr 1fr
auto`, `1fr auto`). Not compared on screen with the web UI yet.

Leaving the show is done (`shows.rs` = `lib/shows.ts` with the Tauri app's `close.rs`, `dialogs/leave.rs` =
`LeaveDialog.svelte`): New show (the system's save dialog in the shows folder with "New show", then "in the chosen
folder" / "in a new show folder"), Open, Save as (the save dialog with "<name> copy", then copy or link the media;
"Saving …" meanwhile; the copying, `jq_backend::save_as`, is shared with the Tauri app now) and Quit, from the app
menu and Ctrl+N, Ctrl+O, Ctrl+Shift+S (Ctrl+S saves; all four from a field too, its text sent first; N and O do
nothing behind a dialog). One at a time (`ui.openingShow`), the typed text sent first. Replacing the show and
closing the window (the close button, Alt+F4, the system's caption button, the window manager: GPUI's
`on_window_should_close`) ask the show thread what leaving would interrupt (`CloseCheck`, behind the text sent;
no answer in 2 s counts as cues running) and ask in the `LeaveDialog` where it would: the reasons, Cancel focused,
"… without saving" and "Save and …" with changes, else "Quit"/"Switch"; Esc cancels with "close first"; a failed save
is an error notice and keeps the show; one close question however often × is pressed. Before the program ends the
queued settings and autosave writes are flushed (the native frontend did not wait for them before).
A question (the leave dialog and `QuestionDialog`) grows wider than its `max-w-110` where its buttons need it to stay
in one row (`fit_buttons`); the web UI wraps the last of the German leave buttons to a row of its own.
Known differences: no native question in place of the dialog when the UI hangs (the Tauri app's `ask_natively`: here
the dialog and the UI share one thread); writes that take longer than 10 s on quitting are left, where the Tauri
app asks whether to wait longer; replacing the show asks the show thread what it would interrupt, where the web UI
reads its own copy of the state (the same answer, a moment later). Not yet tried on screen or on Windows.

The start screen is done (`welcome.rs` = `Welcome.svelte`): shown in place of header, panels and footer while no
show is open; the icon, "jQ" and "Player" on one baseline with their tracking, the tagline behind GO's dot, the intro
with the extension in mono, "Open show …" in GO's look on its ledge (`ledge_button`, `rounded-lg`; "Opening show …"
and disabled while a show is being opened), the new show's name (Enter creates), "a folder of its own" and "Create new
show …" (disabled without a name; `shows::new_show` = `newShow`: the system's folder picker titled for the choice), the
About link (opens the About dialog). A strip at the top is the title bar with the window's
buttons (`header/drag.rs`, now shared with the header). The start is the Tauri app's (`jq_backend::startup`, shared
with it now): the show file on the command line, else the last show opened at once or offered as the settings say; a
show opened at start that does not run for 5 s is only offered on the next start; one that cannot be opened is an error
notice and offered. The start screen asks once, "Open the last show?" with its path, Open focused
(`shows::open_show_file` = `openShowFile`). As in the web UI, Esc does not answer it (without a show there is no
setting that lets Esc close dialogs). Known differences: none found yet; not compared on screen with the web UI.

Done as well: `ClashDialog` (`dialogs/clash.rs`: per file rename / use existing / skip, "for all" with several,
Cancel, Apply focused, Esc cancels) and questions asked from async flows (`Store::ask`, `Store::ask_clashes`), the
audio file picker (`media::pick_audio`). The system's file and folder pickers (`pick.rs`: the desktop portal through
ashpd on Linux, as GPUI's own picker, rfd elsewhere, as Tauri's dialog plugin) offer the web UI's file types (each
extension in both cases, as the portal tells case apart), start where the web UI's do and belong to the main window.
Not tried on Windows yet.

## Layout and windows — partial

Done: showing/hiding panels and resetting the layout from the layout menu, saved with `setLayout`. Open: the main
window's size and place.

Panel windows are done (`panel_windows/`: `mod.rs` = `lib/windows.svelte.ts` with the Tauri app's `panel_windows.rs`,
`view.rs` = `PanelWindow.svelte`, `menu.rs` = `PanelWindowMenu.svelte`, `platform.rs`; `window_base.rs`, what every
window has). The layout menu's "In its own window" and "Overlay" put a panel into a window of its own; the main window
opens and closes the windows to match the current mode's layout (`sync`: create, change the kind in place, close; none
without a show), where they were if their title row is still on a screen, else 480 × 360 in the middle of the main
window's screen, at least 200 × 120. Each window makes its own view of the panel and shares the store, so selection,
show and state are the same everywhere without being sent between windows. The panel's frame fills the window, square
and without a border; its title row is the title bar (moves the window, double click maximizes) with the window menu
(the sliders button: window/overlay, the overlay's opacity as a slider with "Opacity · n %", "Back to the main window")
and the window's buttons (an overlay only ×) at its end (`PanelFrame` reads the window's chrome, `set_chrome`); a
panel there is not movable by its title and does not report its height. Every key works as in the main window
(`WindowBase::on_key`, shared with it); save, save as, new and open show run in the main window (`run_in_main`; it comes
to the front for the pickers). Dialogs open in the main window, which comes to the front; a question or clash choice
asked while a panel window has the keyboard is asked there (`dialogs::Take`), whether to leave the show always in the
main window. Notices show in the main window only, where the Tauri app sends the backend's. Moving or resizing a window is kept in the layout (the restore place of a
maximized one; stored once it stays still, as a resize); closing it (×, Alt+F4, the system) puts the panel back into the
main window, what its field holds sent first; closing a panel window no longer ends the program, only the main window's.
An overlay stays above other programs and is not in the taskbar (Windows: `WS_EX_TOPMOST`-style z-order and a tool
window, set through the window's handle, as GPUI has no such window; the window is transparent, and so is gpui-base's
`Root`, which gpui-component's root plugin would paint in the theme's background; without the system menu, so the
system's caption buttons do not show through, and without the system's frame drawing: no shadow, top line or Windows
11 edge), and lets through what
lies behind it by its opacity (5–100 %) until the pointer is in the window, fading in 300 ms (the window's own hover,
which the system reports for the title row, its caption, too); while the window menu is
open it keeps the opacity, which changes at once. The window's title is "<panel> – jQ Player", following the language.
New shared pieces: `SliderField::bare` (the slider without its number-field button), `window_controls::controls` (the
window buttons with any close), `panels::view`, `Store::change_layout_later`, `Layout::window_moved`/`set_opacity`. New
icon: arrow-square-in.
Known differences: overlays only on Windows; elsewhere (Linux, X11 too) they are not offered and an overlay of the layout
opens as a normal window, as the web UI does on Wayland (GPUI keeps no window above others there; the web UI's X11
overlays would need `_NET_WM_STATE_ABOVE` sent ourselves); the native title bar on Wayland (`native_frame`) is not
needed, GPUI's client decorations move the window there. GPUI's `opacity` fades each layer on its own, so text over the
panel's background shows a little of the background where the browser fades the panel as one picture. A short window
cuts off a panel that keeps its height (the transport) where the web UI's scrolls. The red window edge without the
keyboard focus is not ported (nor in the main window). A refusal of something done in a panel window shows in the
main window (the web UI's panel window shows its own requests' refusals). The panel views of the main window's workspace stay alive while
their panel is in a window (they are not drawn). Checked in tests only (opening, keys, back to the main window, closing,
questions, without a show); not yet tried on screen, the overlay's transparency and z-order not at all.

Resizing and moving panels is done (`workspace.rs` = `Workspace.svelte` and `LayoutTree.svelte`, `panes.rs` =
paneforge's sizing with `fit.svelte.ts`, `layout.rs` has `moved`, `docked` and resizing a split by its path). The
panes take their stored shares, each held at its least share (high enough for the transport, which reports its
natural height from its frame, `PanelFrame::panel(id).fit()`; wide enough for the cue list; 8 % otherwise; shared out
in proportion where the window is too small), as paneforge's `validatePaneGroupLayout` does, so a pane stored at 0 %
is as large as it needs. The dividers (`w-4`/`h-4`, the 2 px line `bg-line-strong` while hovered, the ring colour
focused from the keyboard, primary while dragged; column/row resize cursor, kept over the whole window while dragged)
move the panes beside them as paneforge's `adjustLayoutByDelta` does (the panes beyond give way at their least
shares); reached with Tab they take the arrow keys (10 %, with Shift all the way), Home and End and keep them from
the global keys as a field does (a clicked one leaves them; role splitter, named by the new key `layout.divider`). A
resize is stored once it stays still for 400 ms, and before the program ends. "Edit layout" in the layout menu
(not saved, independent of the mode): a panel's title gets the grip and the tooltip and moves it once the pointer
travels 6 px: onto another panel near an edge (its outer third) beside it, its middle swaps the two, within 12 px of the
workspace's margin docked along that edge (30 %); the box it would take in `border-2 border-primary bg-primary/15`,
its name at the pointer with "· swap" / "· to the edge", the grabbing cursor everywhere; the window losing the
focus or a release the window did not hear drops nothing. The hint at the bottom with "Done". The group dialog's
inspector is not movable.
The drop box slides from place to place (`transition-all duration-100`) and the divider's line fades between its
colours (`transition-colors`), both with Tailwind's default easing (gpui-base's value transitions).
Known differences: on Windows the grab cursors are the move cursor (four arrows), as Windows has no grab cursors of
its own (the browser brings its own; `vendor/gpui-pre-windows`, see `vendor/README.md`); Linux and macOS show the
grab cursors. A drag moves the panes with the pointer (the web UI's by its travel as a share of the whole split,
dividers included, a little less); no "can't go further" cursors at a pane's limit; the divider's accessible name is
new (the web UI's has none) and it reports no value. Checked in tests only, not on screen next to the web UI.
Note: the panel frame paints its corners in the main window's background unless told another (`PanelFrame::on`); in
a panel window it is square and paints none.

## Keyboard

Done: GO, FADE/PAUSE/STOP ALL, panic, playhead and stop-preview keys from the settings, the selection and
selected-cue actions, edit shortcuts, Ctrl+S, Ctrl+Shift+S, Ctrl+N, Ctrl+O, Esc closing a menu or dialog first when the settings say so, GO/panic reachable
while a menu or dialog is open, the keys a dialog keeps (above), a key field taking every press while it records; Space for the waveform dialog's player and undo/redo of its draft.
Open: cue hotkeys, keys inside dialogs and fields of later regions.

## Across regions

Done: one disabled look for every control (`theme::DISABLED`), deliberately more uniform than the web UI's (which
fades by 40 to 60 % and leaves some cursors and labels as they are): a control that acts (button, toggle group,
switch, checkbox box, menu item and submenu, slider, colour picker, key capture) fades as a whole to 45 %; a field with
a value (text and number input, select, rich text, the inspector's cue filter) keeps its box and turns its text
`fg-2`. Both show the not-allowed cursor, also over a checkbox's or switch row's label, which stays unfaded; no hover,
press, focus or tooltip of their own; the rich text shows a selectable paragraph (`SelectableText`) in place of its editor. Buttons draw it themselves (`widgets::Button`,
`Button::field` for a select's trigger); callers only say `disabled`. GPUI's `opacity` fades each part of an element
on its own, so where parts lie on each other (a slider's thumb on its track, a switch, a checkbox, the toggle group,
a filled button's text, the colour picker, key capture) the control is covered by its surface (`panel`) at 55 %
instead (`controls::scrim`, in a layer of its own nested in one around a bordered control, as GPUI paints a border
after the children and a layer outside any other is drawn under what follows), which is what the
browser draws on panels, dialogs and popovers.

## Outside the UI — open

- Windows: build and test there (drag areas, caption buttons, fonts, keys); resource figures.
- Packaging (installer, updater, licence list for jq-app's dependencies in `app/scripts/licenses.mjs`), changelog
  lines once it ships.
- Accessibility beyond names and roles (screen reader check).
- Re-measure resources with `jq-bench` (procedure in `spike/README.md`) every few regions.

## Suggested order

Running cues and playhead cue → footer and notices → header menus and stopwatch popover → stopwatches panel and
dialog (done) → inspector (largest; split
by tab) → waveform (done) → dialogs (settings first) → layout editing and panel windows (done) → context menu, drag and
drop, file drop → close check, Windows.
