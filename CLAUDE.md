# jQ Player – Notes for working on the code

## Rules

- **Reliability before features.** GO must always react immediately; a crash during a
  performance is the worst failure.
- **Audio thread (`Mixer::process` and everything below it):** no allocation, no locks,
  no I/O, no `println!`, no panics from indexing errors. Communication only through the
  `rtrb` queues; buffers are handed back via `Event::Finished` and freed in the control thread.
- The engine knows no cues, only voices. Cue logic belongs in a separate layer above it.
- Engine behaviour (loops, fades, devamp) is tested sample-accurately in `crates/jq-engine/src/tests.rs`;
  new engine features need a test there.
- **Localisation (German/English):** No text is hard-coded. Backend: `t!("key", name = value)`
  from `crates/jq-i18n`, texts in `crates/jq-i18n/locales/{en,de}.txt` (`key = text`, plurals via `key.one`/`key.other`
  and `count`); the language is global (`set_language`), never call it on the audio thread. UI: `t('key', {…})` from
  `app/src/lib/i18n` (reactive), texts in `en.ts` (authoritative, defines the keys) and `de.ts` (must have all of them);
  constants outside components hold keys or `labels()`/`options()`/getters, never finished texts.
  Multi-word abbreviations ("z. B.") take a narrow no-break space (U+202F: `\u202f` in `.ts`, the
  character itself in `.txt`).
  What the backend tells the operator is typed (a kind with data) and worded by the UI, never by `t!`: notices
  (`jq_core::Notice` → `app/src/lib/notices.ts`, which also gives the key by which a newer notice replaces a shown
  one), command errors (`crates/jq-backend/src/error.rs` `Error`, built from `AppError`, `jq_show::ShowError` and
  `jq_core::keys::KeyError` → `lib/errors.ts`; text from below as `AppError::Other`) and a cue's problems and timing
  issues in `CueInfo` (→ `lib/problems.ts`). The layers below (audio, engine, media, MIDI, OSC, playback, paths) report
  a `jq_i18n::Detail` (`detail!("kind", name = value)`, or `Detail::text` for a system's error text), worded in
  `lib/errors.ts`; never turn one into text with `to_string`/`format!` for the UI (their `Display` is for logs). The
  program's own device names are `SILENT_DEVICE`/`DEFAULT_DEVICE` (`deviceName` in `lib/format.ts`). Backend `t!` is
  left only for what never reaches the web UI (native dialogs, the OS) or is stored data (default cue titles).
  English is the fallback. The setting `LocalSettings.language` (`auto`/`en`/`de`) lives in the config file, not
  in localStorage. New language: add a catalog on each side, extend `Lang`/`LANGUAGES`. Code, comments and documentation
  are in English (German texts live only in the catalogs and the installer).
- The show thread and what it owns (session, request queue, libraries, web remote) are `crates/jq-backend`, which knows
  no frontend: it sends through `backend::EventSink` (the app's `WindowSink` emits Tauri events) and gets the shared
  parts as `backend::Services`. `app/src-tauri` keeps the Tauri commands, windows, paths and updates.
- Division of labour: core/backend/engine (Rust) is mostly Claude's, the UI (`app/src`)
  mostly the user's. The contract is `app/src/lib/api.ts`; every change to commands,
  events or serde types must be reflected there.
- UI styling exclusively with Tailwind CSS v4 (utility classes in the markup, no
  `<style>` blocks). Colours/fonts as theme tokens in `app/src/styles.css` (`@theme`),
  class sets used more than once in `app/src/lib/ui.ts`.
- UI building blocks are shadcn-svelte components in `app/src/lib/components/ui` (add new ones with
  `cd app && npx shadcn-svelte@latest add <name>`). The shadcn tokens (`primary`, `muted-foreground`,
  `popover`, …) are mapped onto the app palette in `styles.css`; `accent`/`muted` are hover
  surfaces there, the app blue is called `primary`. Icons from Phosphor (`~icons/ph/…`), not lucide.
  Many of these components are modified (classes, `preventOverflowTextSelection`, and the Esc behaviour:
  `escapeKeydownBehavior={dialogEscape()}` in dialog, menu, popover and select contents, `"ignore"` in
  alert dialogs). Never overwrite one (`add --overwrite`, re-adding) without diffing it first and carrying
  the modifications over.
- No `title` attribute: tooltips via `Tooltip` with `tip` (`app/src/lib/components/ui/tooltip/tooltip.svelte`; in button groups `ButtonGroup.Button` with `tip`), selection lists via
  `SimpleSelect`.
- Panels of the main view (movable, resizable) are registered in
  `app/src/components/layout/panels.ts` and build on `PanelFrame`; the backend stores the layout
  in the machine settings (`LocalSettings.layout`, only via `setLayout`).
- The UI holds no show state: it renders `show`/`state` events and sends
  commands. GO is fire-and-forget (`action`).
- App logic belongs in `app/src/lib`, not in components: operating commands (copy, paste,
  delete, add, undo, …) in `lib/commands.ts`, keyboard in `lib/shortcuts.ts`, so that a button
  and a shortcut do the same. Selection lists used more than once in `lib/options.ts`, number fields via
  `components/fields/NumberField.svelte`, dialogs with a draft via `components/EditDialog.svelte`.
- **Licence:** GPL-3.0-or-later (`LICENSE`). After changes to dependencies (`Cargo.lock`,
  `package-lock.json`) run `cd app && npm run licenses`: it generates `app/src/lib/licenses.json`
  (About dialog) and `THIRD_PARTY_LICENSES.md`; CI checks with `-- --check`. New dependencies
  must be GPLv3-compatible (no GPL-2.0-only, no proprietary or "non-commercial" licences).

- **Version:** The source is `[workspace.package] version` in `Cargo.toml` (all crates inherit it).
  Never change it by hand, use `node scripts/version.mjs <x.y.z|patch|minor|major>`: it updates
  `package.json`, `package-lock.json`, `tauri.conf.json` and `Cargo.lock` (`--check` verifies, CI
  does that). Release: start the "Release" workflow in GitHub Actions (it sets the version, commits, tags
  and triggers the build, which creates the GitHub release with NSIS, MSI, portable .exe, deb and AppImage files;
  the installers come in English and German).

- **Changelog:** `CHANGELOG.md` (English only, shown on GitHub, not in the app). Every change users
  notice gets a line under `## Unreleased` (`### Added`/`### Changed`/`### Removed`/`### Fixed`) in the
  same commit, written for users, not about the code. The Release workflow refuses an empty "Unreleased"
  and turns it into the version's section, which becomes the GitHub release text
  (`scripts/changelog.mjs`; a pre-release uses "Unreleased" as it is). CI checks the structure.

- **Self-update:** `tauri-plugin-updater` (Rust side only, `app/src-tauri/src/updates.rs`; the UI is the
  button in the About dialog, never automatic). It reads `latest.json` from the latest GitHub release, which the
  Build workflow's release job generates (`scripts/updater-manifest.mjs`) from the `.sig` files that
  `tauri.release.conf.json` (`createUpdaterArtifacts`, CI only) makes. Installing is refused while show mode is
  locked, cues run, files are copied in or with unsaved changes (idle show mode allows it). The public key is in `tauri.conf.json`; the private key is the repository
  secret `TAURI_SIGNING_PRIVATE_KEY` (+ `_PASSWORD`). If the key is lost, installed copies can never update again.
  Updates work for the NSIS installer and the MSI (Windows; `windows-x86_64-msi` in `latest.json`, the English
  one), the AppImage and the deb package (Linux; `dpkg -i` via pkexec, `linux-x86_64-deb`), not for the
  portable .exe (feature `portable`: config, cache and webview data in `jQ Player Data` next to the exe,
  see `app/src-tauri/src/paths.rs`; `install_update` refuses).

- **Web remote** (`crates/jq-backend/src/remote/`, its Tauri commands in `app/src-tauri/src/remote.rs`; `app/src/remote/`): a server on a thread and tokio runtime of its
  own (`server.rs`, axum) serves `remote.html` (a second Vite entry) and a WebSocket. The show thread feeds it only
  through `hub.rs` (`watch` channels: latest frame wins, nothing serialized without a client) and never waits for it;
  calls go into the same request queue as Tauri's commands (`channel.rs`, `Backend`); a reply's `err` and a
  refused join are the same typed `Error` as a command's rejection (worded by `lib/errors.ts`). What a role may call is a
  whitelist in `protocol.rs`, checked on the server: never edits, never the host's preview. Devices and roles live
  in `clients.rs` (`remote-clients.json` in the config folder, only token hashes, plus a device's own keys, set by
  `set_own_keys` and limited to `REMOTE_ACTIONS`); the token is an HttpOnly cookie,
  WebSocket and join check `Origin`. The UI reaches the backend only through `lib/transport.ts` (Tauri by default,
  the remote page's `socket.ts` with `useTransport`); the remote page must not import Tauri or window/edit modules
  (ESLint `no-restricted-imports` for `src/remote`). Buttons of panels it reuses take `disabled={!canControl()}`
  (always true in the app). A device's own preview (`render.rs`): the show thread only says how the cue sounds
  (`PreviewSound`, the same as the host's preview); a thread of the server opens the file itself, renders it with an
  offline engine into a WAV file (cache folder, `remote-previews`, emptied at start and on `RunEvent::Exit`) and
  serves it (`/media/<id>.wav`, ranges) while rendering. In a development
  build the server takes the page from the Vite dev server.

- **Native frontend** (`crates/jq-app`, binary `jq-app`; GPUI through `gpui-kit`, which needs Rust 1.100): the
  port of the web UI, region by region, to replace `app/` once it does everything; not shipped yet (no installer,
  updater or licence list for it). It starts the show thread in its own process like the Tauri setup
  (`bridge.rs`: an `EventSink` that keeps the newest `show`/`state` in a mailbox and wakes the UI, never waiting for
  it) and must look, read and behave like the web UI. The web UI's rules map onto it: theme tokens of `styles.css`
  are `theme::color` (plus `text`, `radius`, `space`, `font`; jQ Sans, i.e. Inter with the symbols it lacks baked in,
  and JetBrains Mono are bundled in `fonts/`, OFL, built by `fonts/build.py` from pinned upstream releases); texts
  are the web UI's own catalogs, read from `app/src/lib/i18n/{en,de}.ts` by `build.rs` (`t!` in `src/i18n.rs`, never a hard-coded text; a key must exist in `en.ts`); the data it reads are mirrored from
  `lib/api.ts` as `Deserialize` structs in `model.rs`, only what a region uses; panels are `panels::PanelId`, each
  a view on `panels::frame::PanelFrame`, placed by the same stored layout (`layout.rs`); shared state is the
  `store::Store` entity, which views observe; GO and other actions are fire-and-forget (`Store::act`). One module
  per region, tests for its logic (GPUI's headless test platform checks structure, not text widths). The Svelte
  UI stays as it is.
  UI building blocks: like the web UI takes shadcn-svelte's, the native one takes gpui-component's
  (`gpui_kit::component`: button, toggle, switch, tooltip, kbd, icon, menu, popover, dialog, select, input,
  slider, scroll, table, list, tabs, notification, title bar, progress, …; source in
  `~/.cargo/registry/src/*/gpui-component-*/src`). Before building a widget, look there first and style the premade
  one to match its shadcn counterpart (our palette is mapped onto gpui-component's theme colours in `theme.rs`,
  the rest by style overrides); where its look or behaviour can't be matched, take gpui-base's unstyled primitive
  (`gpui_kit::base`: role, focus, keyboard) and draw it ourselves. Build one from scratch only where neither works,
  and say why in its doc comment. Shared widgets live in `src/widgets/`, so later regions reuse them. Every
  control has an accessible name (`accessibility_label`; a tooltip is not one). The skill `.claude/skills/gpui-kit`
  has the details. What is ported, what differs and what is left: `crates/jq-app/PORTING.md`, updated in the commit
  that ports or changes a region.

## Commands

- `cargo test`, `cargo clippy --all-targets`, `cargo fmt`, `cargo coverage` (alias in `.cargo/config.toml`
  for `cargo llvm-cov`; once: `cargo install cargo-llvm-cov`, `rustup component add llvm-tools-preview`;
  report in `target/llvm-cov/html/`)
- UI: `cd app && npm run lint` (ESLint; `lint:fix` fixes), `npm run format` (Prettier, check only;
  `format:fix` writes and also sorts Tailwind classes), `npm run check` (types), `npm test` (Vitest),
  `npm run app` (app in development mode), `npm run coverage` (report in `app/coverage/`). UI tests run in jsdom
  against a fake backend (`app/src/test/backend.ts`: records every `invoke`, `backend.on`/`fail`/`onEdit` answer
  commands, `backend.show`/`state`/`emit` send events); `test/fixtures.ts` builds cues and views, `loadShow` puts
  a show into the store, `renderUi` mounts a component inside the tooltip provider, `test/operate.ts` operates
  every control of a form once (`controls`, `operate`). Mark class strings outside
  `class=` with the `tw` tag from `app/src/lib/ui.ts`.
- Linux needs `libasound2-dev` (cpal/midir: `jq-audio`, `jq-midi`, app), the
  WebKitGTK packages for Tauri and `libxkbcommon-x11-dev` for `jq-app`; `jq-engine`, `jq-media`, `jq-show`, `jq-core` build without them but need
  clang and a C++ compiler (Signalsmith Stretch in `jq-stretch`, via bindgen) and CMake (libopus, built
  by `opusic-sys` for `jq-media`; on Windows as well, on the `PATH`, e.g. the one in the VS Build Tools).
- On Linux the audio hosts PipeWire, JACK and PulseAudio are additionally built in; for that
  `libjack-jackd2-dev`, `libpipewire-0.3-dev` and clang. ASIO (Windows) is the feature `asio`
  (ASIO SDK in `CPAL_ASIO_DIR`, LLVM). cpal picks the default host (Linux: PipeWire, PulseAudio,
  otherwise ALSA). PulseAudio is not offered next to PipeWire (cpal sets a fixed
  surround channel layout, `aux` sinks then mix everything down to 1/2).
