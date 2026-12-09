# Porting status of the native frontend

What of the former web UI (`app/src`) the native frontend (`crates/jq-app`) does, what is left and where it knowingly
differs. The web UI and its Tauri shell were removed after commit `a67968a`; `app/…` paths here and in doc comments
refer to it there (`git show a67968a:app/src/…`). Only the web remote's page lives on, in `remote/`. Update this file
in the commit that ports or changes a region; keep it an overview (no file-by-file detail, no pixel notes). How the
port is done is in `CLAUDE.md` ("The program") and `.claude/skills/gpui-kit`.

Status: **done** (ported, reviewed, committed), **partial** (the rest is listed), **open** (nothing yet).

## Process per region

1. A subagent ports the region from its Svelte files (at `a67968a`), following the skill, and checked it with
   screenshots against the Tauri app while that existed (`spike/shots.sh`, not committed).
2. The user tries the build and reviews; findings are fixed before the commit.
3. One commit per region; this file is updated in it.

## Overview

| Region | Status | Left to do |
| --- | --- | --- |
| Foundation (bridge, store, theme, fonts, texts, layout, keys, commands) | done | — |
| Header and its menus | done | — |
| Transport | done | — |
| Cue list | done | — |
| Running cues | done | — |
| Playhead cue | done | — |
| Footer and notices | done | — |
| Stopwatches panel and dialog | done | — |
| Inspector | done | — |
| Waveform (inspector and dialog) | done | Compare on screen |
| Settings dialog (all tabs) | done | — |
| Other dialogs | done | — |
| Start screen, leaving the show | done | — |
| Panel windows, moving/resizing panels | done | Try on screen; overlays on X11 untried |
| Keyboard | done | — |
| Outside the UI | partial | See below |

## Shared pieces

In `src/widgets/` and beside it, reused by every region: tooltip, buttons (ghost, primary, destructive, icon, link,
pill, ledge), badge, switch, checkbox, toggle group, select, text/number/rich-text fields, textarea, slider and fader,
colour field, key capture and `kbd`, resize grip, dropdown and context menu with submenus, popover, modal dialog with
question, clash and edit-dialog footers, scroll areas (hover scrollbar, smooth wheel scrolling, nested scrolling,
stick to bottom, focus scrolled into view), focus rings as `:focus-visible`, menu/popover/dialog open-close animations
(`reveal.rs`, with the vendored GPUI `scale`), one uniform disabled look (`theme::DISABLED`, `controls::scrim`), the
system file/folder pickers (`pick.rs`), Phosphor icons in `icons/` (only those used).

## Open items by region

**Layout and windows**
- Overlay windows on Linux (X11, `_NET_WM_STATE` above and skip-taskbar) are written but untried; on Wayland and
  macOS panel windows open as normal ones, as the web UI's do on Wayland.

## Outside the UI — open

- Linux: file drop, pickers, keys, overlay windows and the single-instance socket tried on Wayland; X11 not yet.
- Packaging (`cargo xtask bundle`), the updater (`src/update/`), the portable build (`src/paths.rs`) and the remote
  page in the release program file are done. On Windows the NSIS installer and the MSI install over a Tauri install.
  On Linux the deb and AppImage build, the AppImage starts (KDE, Wayland) and apt resolves the deb as an upgrade of a
  Tauri install; untried: installing the deb for real, an update end to end (needs two packaged releases). The licence list is jq-app's own (`scripts/licenses.mjs`).
- Accessibility beyond names and roles (screen reader check).
- Re-measure resources with `jq-bench` (procedure in `spike/README.md`) every few regions.
- Compare on screen with the web UI: most regions since the waveform were checked in tests only.

## Notable differences

Deliberate or accepted; small layout deviations (1–3 px, flex instead of grid) are not listed.

- **Not in the web UI:** the colour field draws its own picker (not the system dialog); the group dialog takes
  dropped audio files and has a back button to the outer group; file-drop shows a placeholder row where files would
  go; the remote tab has a copy button per URL; a stop cue also offers "all running" / "on an output"; the show
  menu sets how cue numbers read (`Show::numbering`: decimals or parts); text fields have a context menu of
  our own in the program's language (the WebView's was the system's); the About dialog's source address is a link.
- **Keyboard path of the library dialog:** the preset list is one Tab stop (Up, Down, Home, End move the pick, Enter
  inserts, the picked row shows the ring) and only the picked row's star follows it; the web UI stops at every row's
  hidden star and never at the list.
- **Menu key:** the Menu key (also with Shift) and Shift+F10 open the cue list's context menu at the selected cue
  (edit mode, no dialog open); they are fixed keys (`jq_core::keys::fixed_keys`), so nothing can be bound to them. Ctrl+F (the settings' search) became a fixed key as well.
  The web UI's settings were left as they are: they still treat F10 without Shift as fixed.
- **Rich-text editor:** its grip only makes the box taller, never shorter than it starts.
- **Missing vs. the web UI:** the narrow (`max-sm`/`max-md`) layouts of settings and library dialogs, which never
  apply in the desktop app (its windows are at least 900 px wide; they serve narrow web pages); no "Use host keys" in
  the remote tab (on purpose); no native fallback question when the UI hangs on quitting (the UI and quitting run on
  the same thread, so a hang stops both; the Tauri app asks natively when its WebView hangs); no error boundary (a
  panic ends the process — native code must not panic); the window and the red edge without keyboard focus are
  square on Linux (GPUI cannot clip what the window paints to rounded corners).
- **Platform/GPUI limits:** keys are matched by their physical key only where the backend tells it (Windows and
  Linux, through the vendored GPUI; not on macOS, nor for input synthesized without a scan code), else by name or
  character as before; GPUI's `opacity` fades layers separately (follow rows,
  overlays, dialog shadows); GPUI text is not selectable outside `SelectableText` (notices, error texts);
  Windows shows the move cursor for grab cursors.
- **Updates:** the update found at start is an info notice (stays until dismissed) with a link to the About dialog,
  not a warning that tells to go there; a development build does not look at start. The program finds out which
  installer it came from by a marker the packaging writes into the program file (as Tauri's bundler did).
- **Behaviour:** the disabled look is more uniform than the web UI's; with a menu open, a click on another trigger
  only closes it; dropdowns that fit on neither side stay on their side and scroll; the drag-and-drop gap is placed
  from row heights rather than SortableJS's swap rule; notices (also a panel window's refusals) show in the main
  window only; questions asked while one is open wait their turn instead of replacing it; a slider swapped for its
  number field in the inspector stays a number field on the next cue (per field: volume, pan, rate, …); dates follow
  the program's language, not the system locale.
- **Single instance:** a second start hands its command line to the running program over a named pipe (Windows) or a
  Unix socket, not through `tauri-plugin-single-instance`; the native program and the Tauri app don't hand over to
  each other. A running program that does not answer ends the second start (two would drive the same outputs).
- **Storage:** the main window's size and place are kept in `main-window.json` in the config folder, not in the Tauri
  app's `.window-state.json` (another format), so the two programs don't share them.
