---
name: gpui-kit
description: How to work with GPUI through gpui-kit 1.0.0 (gpui 0.3.0, gpui-component, gpui-base) in this repository. Use for any work on crates/jq-app (the native frontend), and whenever writing or reviewing GPUI, gpui-component or gpui-base code - porting a region of the Svelte UI, building a widget, theming, keys/focus, animation, accessibility or UI tests.
---

# gpui-kit in jq-app

`crates/jq-app` is the native port of the former Svelte/shadcn UI (`app/src`, removed after commit `a67968a`: read it
with `git show a67968a:app/src/…`). It must look and behave like that UI, but its doc comments describe the program as
it is, in its own terms (theme tokens, not Tailwind classes or Svelte names), without citing the former UI;
read `CLAUDE.md` ("The program") first. Everything here was checked against the 0.13.0 sources; those in use now are
`~/.cargo/registry/src/*/{gpui-kit-1.0.0,gpui-component-1.0.0,gpui-base-1.0.0}` and `vendor/gpui`; the website
(https://gpui-kit.com/docs, `/component`, `/base`; all of it as one file: https://gpui-kit.com/llms-full.txt) documents
the latest release. When in doubt, grep the sources: they are the ground truth, the docs are sometimes ahead or vaguer.

## The layers

| Path | Crate | What it is |
| --- | --- | --- |
| `gpui_kit::*` | gpui 0.3.0 (Zed's standalone GPUI release, patched with an element `scale`, a fill that moves without a redraw and the physical key of key events, `physical_key`: `vendor/README.md`) | runtime, entities, elements, layout, text, windows |
| `gpui_kit::base` | gpui-base | **unstyled** behaviour: Switch, Toggle, ToggleGroup, Tooltip(Overlay), Positioner, Popover, Select, Tabs, Slider, VirtualList, Motion (`transition`, `spring`, `Presence`), `Root`, `TestSupportExt` |
| `gpui_kit::component` | gpui-component | **styled** shadcn-like components (Button, Kbd, Icon, Input, Select, PopupMenu, Dialog, Notification, Theme, ...) built on base |
| `gpui_kit::assets` | gpui-kit-assets | gpui-component's icon bundle |
| `gpui_kit::test` | (test-support) | `TestWindowExt` (`find`, `within`, `click`, `hover`, `press`, `input`), `TestEventExt`, `TestQueryExt` |

## Choosing a building block (in this order)

1. **A gpui-component component**, styled to the shadcn original via its builder (style refinements, its own
   options). Buttons are the exception: `widgets::Button` (gpui-base's, drawn as gpui-component's, with our ring). Our palette is mapped onto `Theme` in
   `theme.rs`; map further tokens there when a component reads them (see `components.md`).
2. **A gpui-base primitive** when the styled component's *look or motion* can't be reached: it brings role, focus,
   Tab stop, Enter/Space activation, disabled handling and AccessKit state, and leaves every visual to you
   (e.g. `base::Switch` + your own track/thumb with `transition`; `base::ToggleGroup` + `base::Toggle`).
3. **A hand-built element** only when neither reaches the web UI's behaviour. Say why in its doc comment, and give it
   what the primitive would have: `.id()`, `.role()`, `.aria_label()`/state, a focus handle (`tab_stop(true)`),
   keyboard activation. Shared widgets go to `src/widgets/`.

Known gaps and our replacements are listed in `components.md` ("Known gaps").

## Must-knows (details in the other files)

- Setup: `gpui_kit::init(cx)` once, then fonts/theme, then `gpui_kit::open_window` (wraps the view in
  `gpui_kit::base::Root`; never build another Root). `patterns.md` → App setup.
- Theme: `Theme::change(ThemeMode::Dark, None, cx)` **then** a separate `Theme::update(cx, |t| ...)`. Set
  `font_family`/`mono_font_family` there too (overlays rendered by Root don't inherit our root div's font). Keep
  `font_size` at 16 px: Root sets the window's rem size from it, and Tailwind's rem is 16 px.
- Keys: binding match runs **before** any key listener; key listeners run capture (root → focused) then bubble; a
  focused element with `on_click` turns Enter/Space key-up into a click unless the key-down was `prevent_default`ed.
  GO must never depend on what has focus: `patterns.md` → Keys. A listener hears keys only while the focus is at or
  inside its element: a dialog that listens on its box needs `DialogView::own_focus`; `pitfalls.md` → Keys and focus.
- Never update an entity from inside its own update (a callback that runs at once and reaches back): it panics
  and takes the whole app down, sound included; `pitfalls.md` → Entities.
- Hover: GPUI tracks hover only for elements with an `.id()` **and** a hover style/listener; `pitfalls.md`.
- `#[derive(IntoElement)]` and other GPUI derives emit `gpui::...` paths: add `extern crate gpui_kit as gpui;` at the
  crate root (gpui-kit's documented alias) instead of hand-writing the impl.
- Trying a change in the running program (clicks, keys, typing, reading names and values): gpui-kit's driver,
  `driver.md`.
- Tests: `#[gpui_kit::test]`, `cx.update_window(handle.into(), |_, window, cx| { window.render_frame(cx); ... })`,
  `.test_support()` on custom divs **before** `.track_focus`. The test platform has no real text widths.
- Accessibility: icon-only buttons need `.accessibility_label(...)`; a tooltip is not a name. Bare `.child("text")` is
  not in the AccessKit tree (`Label` is).

## Updating gpui-kit

- Pin the new version in `crates/jq-app/Cargo.toml` (`=x.y.z`, both entries), `cargo update -p gpui-kit`. Release notes:
  `gh release view vX.Y.Z -R longbridge/gpui-kit` (breaking changes first); the sources are the ground truth.
- `vendor/gpui`, `vendor/gpui_platform_windows` and `vendor/gpui_platform_linux` (all in `vendor/README.md`) must match
  the new GPUI: `node scripts/vendor-patches.mjs upgrade <crate> <version>` carries the `jq-player patch` hunks over,
  or cargo drops the patch with a warning.
- Then run `node scripts/licenses.mjs` and commit the changed licence files with the update.
- Then update the versions in these skill files and re-check "Known gaps" in `components.md` against the release.

## Files

- `components.md`: catalogue of the components/primitives worth knowing, how they map to shadcn, theme tokens, known
  gaps found in this project.
- `patterns.md`: app setup, theming, state/entities, keys/actions/focus, animation, tooltips, title bar, tests, assets,
  performance; snippets verified against 0.13.0.
- `pitfalls.md`: GPUI gotchas met in this project.
- `driver.md`: driving the running program from a script (gpui-kit's driver): build, start, commands, limits.
