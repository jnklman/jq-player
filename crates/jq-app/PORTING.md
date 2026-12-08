# Porting status of the native frontend

What of the web UI (`app/src`) the native frontend (`crates/jq-app`) does, what is left and where it knowingly
differs. Update this file in the commit that ports or changes a region; keep it an overview (no file-by-file
detail, no pixel notes). How the port is done is in `CLAUDE.md` ("Native frontend") and `.claude/skills/gpui-kit`.

Status: **done** (ported, reviewed, committed), **partial** (the rest is listed), **open** (nothing yet).

## Process per region

1. A subagent ports the region from its Svelte files, following the skill, and checks it with screenshots against
   the Tauri app (`spike/shots.sh`, not committed; see `spike/NEXT-SESSION.md`).
2. The user tries the build and reviews; findings are fixed before the commit.
3. One commit per region; this file is updated in it.

## Overview

| Region | Status | Left to do |
| --- | --- | --- |
| Foundation (bridge, store, theme, fonts, texts, layout, keys, commands) | done | — |
| Header and its menus | done | — |
| Transport | done | — |
| Cue list | partial | Check cue numbering |
| Running cues | done | — |
| Playhead cue | done | — |
| Footer and notices | partial | Update notice (needs the updater) |
| Stopwatches panel and dialog | done | — |
| Inspector | done | — |
| Waveform (inspector and dialog) | done | Compare on screen |
| Settings dialog (all tabs) | done | Narrow layout |
| Other dialogs | partial | Library dialog's keyboard path |
| Start screen, leaving the show | done | — |
| Panel windows, moving/resizing panels | done | Try on screen |
| Keyboard | partial | Keys of later regions |
| Outside the UI | open | See below |

## Shared pieces

In `src/widgets/` and beside it, reused by every region: tooltip, buttons (ghost, primary, destructive, icon, link,
pill, ledge), badge, switch, checkbox, toggle group, select, text/number/rich-text fields, textarea, slider and fader,
colour field, key capture and `kbd`, dropdown and context menu with submenus, popover, modal dialog with question,
clash and edit-dialog footers, scroll areas (hover scrollbar, smooth wheel scrolling, nested scrolling, stick to
bottom, focus scrolled into view), focus rings as `:focus-visible`, menu/popover/dialog open-close animations
(`reveal.rs`, with the vendored GPUI `scale`), one uniform disabled look (`theme::DISABLED`, `controls::scrim`), the
system file/folder pickers (`pick.rs`), Phosphor icons in `icons/` (only those used).

## Open items by region

**Cue list**
- Check numbering (`jq_show::new_numbers`): between 1.9 and 1.10 a new cue gets 18, as "1.10" reads as 1.1.

**Footer and notices**
- The update notice comes with an updater.
- Requests sent with `Store::request` directly (not `send`/`edit`) show their refusal themselves.

**Dialogs**
- Library dialog: rework the keyboard path (rows are no Tab stops, Tab stops at every hidden star).
- A library file opened while the program runs is not taken (no single-instance handling).

**Layout and windows**
- Overlay windows only on Windows (elsewhere they open as normal windows, as the web UI on Wayland).

**Keyboard**
- Keys inside dialogs and fields of later regions.

## Outside the UI — open

- Linux: most of the port was built and tried on Windows; Linux (file drop, pickers, keys) is less tried.
- Packaging: installer, updater (and the About dialog's update check), licence list for jq-app's dependencies
  (`app/scripts/licenses.mjs`; About lists the Tauri app's for now), embedding the remote page (now served from
  `app/dist` or the Vite dev server), changelog lines once it ships.
- Single-instance handling.
- Accessibility beyond names and roles (screen reader check).
- Re-measure resources with `jq-bench` (procedure in `spike/README.md`) every few regions.
- Compare on screen with the web UI: most regions since the waveform were checked in tests only.

## Notable differences

Deliberate or accepted; small layout deviations (1–3 px, flex instead of grid) are not listed.

- **Not in the web UI:** the colour field draws its own picker (not the system dialog); the group dialog takes
  dropped audio files and has a back button to the outer group; file-drop shows a placeholder row where files would
  go; the remote tab has a copy button per URL; a stop cue also offers "all running" / "on an output".
- **Missing vs. the web UI:** narrow (`max-sm`/`max-md`) layouts of settings and library dialogs; the rich-text
  editor's resize grip; no "Use host keys" in the remote tab (on purpose); no native fallback question when the UI
  hangs on quitting, no "wait longer" for slow writes; no error boundary (a panic ends the process — native code
  must not panic); the red edge without keyboard focus is square on Linux (the window draws no rounded edge of its
  own there).
- **Platform/GPUI limits:** keys are matched by their physical key only where the backend tells it (Windows and
  Linux, through the vendored GPUI; not on macOS, nor for input synthesized without a scan code), else by name or
  character as before; GPUI's `opacity` fades layers separately (follow rows,
  overlays, dialog shadows); GPUI text is not selectable outside `SelectableText` (notices, error texts);
  Windows shows the move cursor for grab cursors.
- **Behaviour:** the disabled look is more uniform than the web UI's; with a menu open, a click on another trigger
  only closes it; dropdowns that fit on neither side stay on their side and scroll; the drag-and-drop gap is placed
  from row heights rather than SortableJS's swap rule; panel-window refusals show in the main window; dates follow
  the program's language, not the system locale.
- **Storage:** the main window's size and place are kept in `main-window.json` in the config folder, not in the Tauri
  app's `.window-state.json` (another format), so the two programs don't share them.
