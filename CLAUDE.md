# jQ Player – Notes for working on the code

## Rules

- **Reliability before features.** GO must always react immediately; a crash during a
  performance is the worst failure.
- **Audio thread (`Mixer::process` and everything below it):** no allocation, no locks,
  no I/O, no `println!`, no panics from indexing errors. Communication only through the
  `rtrb` queues; buffers are handed back via `Event::Finished` and freed in the control thread. Memory it writes to is
  made by `memory.rs` of jq-engine, which touches it beforehand, or the system would have to find it in the callback.
- The engine knows no cues, only voices. Cue logic belongs in a separate layer above it.
- What a cue can have or be read as (follow points, targets, loops) is a method in `jq-show`, asked by the runner, commands,
  checks and the UI alike; the UI adds only the wording.
- Engine behaviour (loops, fades, leaving loops) is tested sample-accurately in `crates/jq-engine/src/tests/`;
  new engine features need a test there.
- **Localisation (German/English):** No text is hard-coded. Backend: `t!("key", name = value)`
  from `crates/jq-i18n`, texts in `crates/jq-i18n/locales/{en,de}.txt` (`key = text`, plurals via `key.one`/`key.other`
  and `count`); the language is global (`set_language`), never call it on the audio thread. UI: the catalogs
  `crates/jq-app/locales/{en,de}.txt` (same format; `en.txt` is authoritative and defines the keys, `de.txt` must
  have all of them with the same placeholders; checked by jq-app's `build.rs`). The program: `t!("key", name = value)`
  from `crates/jq-app/src/i18n.rs`. The remote page: `t('key', {…})` from `remote/src/lib/i18n` (reactive), over
  catalogs generated from the same files with only the texts the page uses (`remote/scripts/catalogs.mjs`, not in
  git; a key counts as used when it is a string literal in the page's sources, or starts with the fixed part of a
  template literal); constants outside components hold keys or getters, never finished texts.
  Multi-word abbreviations ("z. B.") take a narrow no-break space (U+202F, the character itself).
  **Terms:** the users are technical people with a background in sound. Use the term that is established among them, as on
  mixing desks and in plugins, in German too where that is the English one ("Mix", "Threshold", "Ceiling", never "Mischung",
  "Schwelle", "Obergrenze"); no paraphrase where there is a term, no translation nobody uses, and one term for one thing
  everywhere (UI, commands, OSC, README). Sound is faded ("Fade", "ausfaden"); only panels and the like are "ausgeblendet".
  Established German terms stay ("Pegel", "Frequenzgang", "Kennlinie", "Vorhören").
  What the backend tells the operator is typed (a kind with data) and worded by the UI, never by `t!`: notices
  (`jq_core::Notice` → `crates/jq-app/src/notices/text.rs`, which also gives the key by which a newer notice replaces
  a shown one), command errors (`crates/jq-core/src/error.rs` `Error`, built from `AppError`, `jq_show::ShowError`
  and `jq_core::keys::KeyError` → `crates/jq-app/src/errors.rs`; text from below as `AppError::Other`) and a cue's
  problems and timing issues in `CueInfo` (→ `crates/jq-app/src/problems.rs`). The layers below (audio, engine, media,
  MIDI, OSC, playback, paths) report a `jq_i18n::Detail` (an enum: a variant per kind with its data, `Detail::text` for
  a system's error text), worded by `detail_text` in `errors.rs`; never turn one into text with `to_string`/`format!`
  for the UI (their `Display` is for logs). The remote page words the command errors that reach it the same
  way in `remote/src/lib/errors.ts`; of a cue's problems it only gets that there are some. The program's own device names are
  `SILENT_DEVICE`/`DEFAULT_DEVICE`. Backend `t!` is left only for what the UI never words (the OS, e.g. the
  keep-awake reason) or is stored data (default cue titles).
  English is the fallback. The setting `LocalSettings.language` (`auto`/`en`/`de`) lives in the config file. New
  language: add a catalog on each side, extend `Lang`/`LANGUAGES`. Code, comments and documentation are in English
  (German texts live only in the catalogs and the installer).
- The show thread and what it owns (session, request queue, libraries, web remote) are `crates/jq-backend`, which knows
  no frontend: it sends through `backend::EventSink` (jq-app's `bridge.rs` `Sink`) and gets the shared parts as
  `backend::Services`. Between it and the program go the Rust types themselves (`ShowEvent`, `RuntimeState`, `Notice`,
  `Reply<T>`), never JSON: that is only for files, the web remote, the stored layout and library presets.
- Division of labour: core/backend/engine (Rust) is mostly Claude's, the remote page (`remote/src`) mostly the
  user's. What the page and the remote server exchange is `remote/src/lib/api.ts` (only what the page uses); every
  change to the remote's commands, events or `crates/jq-backend/src/remote/view.rs` must be reflected there.
- Remote page styling exclusively with Tailwind CSS v4 (utility classes in the markup, no `<style>` blocks).
  Colours/fonts as theme tokens in `remote/src/styles.css` (`@theme`, the same palette as jq-app's `theme.rs`), class
  sets used more than once in `remote/src/lib/ui.ts`.
- The page's building blocks are shadcn-svelte components in `remote/src/lib/components/ui` (add new ones with
  `cd remote && npx shadcn-svelte@latest add <name>`). The shadcn tokens (`primary`, `muted-foreground`,
  `popover`, …) are mapped onto the app palette in `styles.css`; `accent`/`muted` are hover
  surfaces there, the app blue is called `primary`. Icons from Phosphor (`~icons/ph/…`), not lucide.
  Many of these components are modified (classes, `preventOverflowTextSelection`, and the Esc behaviour:
  `escapeKeydownBehavior={dialogEscape()}` in dialog contents). Never overwrite one (`add --overwrite`, re-adding)
  without diffing it first and carrying the modifications over.
- No `title` attribute: tooltips via `Tooltip` with `tip` (`remote/src/lib/components/ui/tooltip/tooltip.svelte`).
- The UI holds no show state: it renders `show`/`state` events and sends commands. GO is fire-and-forget (`action`).
- **Licence:** GPL-3.0-or-later (`LICENSE`). After changes to dependencies (`Cargo.lock`,
  `remote/package-lock.json`) or to the bundled fonts and icons run `node scripts/licenses.mjs`: it generates
  `crates/jq-app/licenses.json` (About dialog) and `THIRD_PARTY_LICENSES.md`; CI checks with `--check`. New
  dependencies must be GPLv3-compatible (no GPL-2.0-only, no proprietary or "non-commercial" licences).

- **Patched crates:** `vendor/` holds copies of cpal and GPUI crates with our fixes (`[patch.crates-io]`). Mark a change there
  with `jq-player patch`, describe it in `vendor/README.md` and record it with `node scripts/vendor-patches.mjs` (CI checks
  with `--check`); the same script upgrades a crate.

- **Version:** The source is `[workspace.package] version` in `Cargo.toml` (all crates inherit it).
  Never change it by hand, use `node scripts/version.mjs <x.y.z|patch|minor|major>`: it updates
  `remote/package.json`, `remote/package-lock.json` and `Cargo.lock` (`--check` verifies, CI
  does that). Release: start the "Release" workflow in GitHub Actions (it sets the version, commits, tags
  and triggers the build, which creates the GitHub release).

- **Show file version:** it counts from 7 (`BASE_VERSION` in `crates/jq-show/src/model.rs`), the lowest version read as
  it is and written. Files of versions 1 to 6 (programs up to 0.10) are converted on opening, on the raw JSON, by
  `crates/jq-show/src/migrate.rs`, the only place that knows their forms: the model never reads or writes one. A
  converted show counts as unsaved (`ShowFile::converted`, `Editor::mark_converted`, `Notice::ShowConverted`), and the
  save that writes over a file below the base keeps a copy of it first (`Show.format-5.jqshow.bak`) or is refused. The
  conversion's fixtures are files released programs wrote; never regenerate them with the current one.
  From the base on, only a minor or major release may change what is written to a show file, never a patch
  release. Whatever is added (a field, a cue type, a value of a setting) and would be lost or refused by programs
  already released raises `VERSION` in `model.rs` (once per release) and is added as a case to
  `needed_version` there: a show is written with the lowest version that holds all it uses, and a program refuses a
  version above its own as too new before it reads the rest. What a missing field means never changes. The test
  `the_fields_of_the_file_are_those_its_version_stands_for` fails on a new field. The same rule holds for
  `.jqlibrary` files (`VERSION`, `BASE_VERSION` and `needed_version` in `crates/jq-library/src/format.rs`; older ones
  are converted with the same module each time they are read).
  A file somebody else has changed since it was opened or saved (`Seen`, a hash of its contents) is not written over:
  `ShowFile::save` refuses, and the program (`shows::save_show`) asks whether to go on in a copy beside it
  (`Request::SaveCopy`) or to write over it (`SaveOver`).

- **Files per computer** (`settings.json`, `remote-clients.json`, `libraries.json`, `recent-shows.json`, …): only their
  present form is read, without old keys or conversions; a renamed setting is back at its default (a changelog line if
  users notice). What cannot be read costs only itself in the settings and never stops the program (`SettingsFile` in
  `crates/jq-core/src/settings.rs`); a file that cannot be read at all is copied to `.bak` before it is written over.

- **Settings without a show**: the show thread keeps the general settings then (`general_settings` in `backend.rs`) and sends them
  in `ShowEvent::settings`; they are set by `Request::SetGeneralSettings`, never `SetSettings`, which would take a show's own
  (matrix, inputs, OSC hosts) along. The settings dialog reads `Store::settings_view`, which is there with and without a show; a
  tab that sets something of the show is named in `SettingsTab::needs_show`.

- **Changelog:** `CHANGELOG.md` (English only, shown on GitHub, not in the app). Every change users
  notice gets a line under `## Unreleased` (`### Added`/`### Changed`/`### Removed`/`### Fixed`) in the
  same commit, written for users, not about the code. The Release workflow refuses an empty "Unreleased"
  and turns it into the version's section, which becomes the GitHub release text
  (`scripts/changelog.mjs`; a pre-release uses "Unreleased" as it is). CI checks the structure.

- **Packaging and self-update** are our own, compatible with installed copies of the Tauri builds: product
  "jQ Player", identifier `jq-player` (also the AppUserModelID and the Linux app id), the same install folder and
  registry keys, the MSI's UpgradeCode and component GUID, the binary `jq-player`, `latest.json` in the latest GitHub
  release (`scripts/updater-manifest.mjs`) and the minisign key (public key in `crates/jq-app/packaging/updater.pub`,
  private key the repository secret `TAURI_SIGNING_PRIVATE_KEY` + `_PASSWORD`; if it is lost, installed copies can
  never update again). `cargo xtask bundle` (`xtask/`) builds the page and the release program, writes the installer's
  name into each copy (the marker in `crates/jq-app/src/update/bundle.rs`, which the updater reads) and makes the
  NSIS installer, the MSIs (WiX 3), the portable program file (feature `portable`, `src/paths.rs`), the deb package and
  the AppImage, signing the updater files (the trusted comment names the version, which the updater requires). Their
  sources are in `crates/jq-app/packaging/` (the NSIS script and WiX source are Tauri's templates, filled in; no
  `nsis_tauri_utils` plugin, which Defender flags). The updater (`crates/jq-app/src/update/`) installs as Tauri's
  plugin did and refuses while the show could be disturbed.

- **Web remote** (`crates/jq-backend/src/remote/`; the page is `remote/`): a server on a thread and tokio runtime of
  its own (`server.rs`, axum) serves the built page (`remote/dist`, `index.html`) and a WebSocket. The show thread
  feeds it only through `hub.rs` (`watch` channels: latest frame wins, nothing serialized without a client) and never
  waits for it; calls go into the same request queue as the program's own (`channel.rs`, `Backend`); a reply's `err`
  and a refused join are the same typed `Error` as a command's rejection (worded by `lib/errors.ts`). What a role may
  call is a whitelist in `protocol.rs`, checked on the server: never edits, never the host's preview. Devices and
  roles live in `clients.rs` (`remote-clients.json` in the config folder, only token hashes, plus a device's own
  keys, set by `set_own_keys` and limited to `REMOTE_ACTIONS`). `connections.rs` limits how many connections are open
  and how long one may do nothing; a full server ends the one that matters least, never that of a device that still
  answers. The token is an HttpOnly cookie, WebSocket and join
  check `Origin`. The page reaches the backend only through `lib/transport.ts` (its `socket.ts`, put in place with
  `useTransport`; tests put the fake backend there). Buttons take `disabled={!canControl()}`. What devices get of the show and
  its state is a view of its own (`view.rs`: structs with only what the page shows, the same for every role but for the
  soundboard's buttons, which only devices that operate get): no paths,
  file or audio/MIDI device names, addresses or other settings. A field is added only if the page shows it, also in
  `api.ts` and in the field lists of `view/tests.rs`; an error names a file without its folder. A device's own preview
  (`render.rs`): the show thread only says how the cue sounds (`PreviewSound`, the same as the host's preview); a
  thread of the server opens the file itself, renders it with an offline engine into a WAV file (cache folder,
  `remote-previews`) and serves it (`/media/<id>.wav`, ranges) while rendering. A soundboard button
  is held by its device (`hold_cue`): `holds.rs` lets go of whatever a connection holds when it ends, says nothing for 3 s
  (the page sends `holding` every second) or may no longer operate. A device's own arrangement of the buttons
  (`boards.rs`, `set_own_board`) is kept in `clients.rs`, only those it moved. On the page `lib/pointers.ts` follows each
  finger by itself (`click` is only for the first) and `lib/holds.svelte.ts` what they hold. In a development build the server
  takes the page from the Vite dev server (`cd remote && npm run dev`, port 1420).

- **The program** (`crates/jq-app`, binary `jq-player`; GPUI through `gpui-kit`, which needs Rust 1.100): the port of
  the former Svelte/Tauri UI, which it must look, read and behave like. That UI was removed after commit `a67968a`
  (read it with `git show a67968a:app/src/lib/cue.ts`). Doc comments say what the program is and
  does, in its own terms (theme tokens such as `space(7)` or `text::XS`, not Tailwind classes), and cite neither the
  former UI nor its files; the remote page's twin of a module (`remote/src/lib/errors.ts`) may be named. It
  starts the show thread in its own process (`bridge.rs`: an `EventSink` that keeps the newest `show`/`state` in a
  mailbox and wakes the UI, never waiting for it). Theme tokens are `theme::color` (plus `text`, `radius`, `space`,
  `font`; jQ Sans, i.e. Inter with the symbols it lacks baked in, and JetBrains Mono are bundled in `fonts/`, OFL,
  built by `fonts/build.py` from pinned upstream releases); texts come from the UI catalogs (`t!` in `src/i18n.rs`,
  never a hard-coded text; a key must exist in the English catalog); the data it reads are the backend's own types,
  named for the UI in `model.rs`; panels are `panels::PanelId`, each a view on `panels::frame::PanelFrame`,
  placed by the stored layout (`layout.rs`; `LocalSettings.layout`, only via `Request::SetLayout`), none smaller
  than its `PanelId::min_size` while there is room; shared state is the `store::Store` entity, which views
  observe; GO and other actions are fire-and-forget (`Store::act`). One module per region, tests for its logic (GPUI's headless test platform checks structure, not text widths; a store on a show,
  clicks, the edits sent and folders of their own come from `src/testing.rs`).
  UI building blocks: gpui-component's (`gpui_kit::component`: button, toggle, switch, tooltip, kbd, icon, menu,
  popover, dialog, select, input, slider, scroll, table, list, tabs, notification, title bar, progress, …; source in
  `~/.cargo/registry/src/*/gpui-component-*/src`). Before building a widget, look there first and style the premade
  one to match the former UI's shadcn look (our palette is mapped onto gpui-component's theme colours in `theme.rs`,
  the rest by style overrides); where its look or behaviour can't be matched, take gpui-base's unstyled primitive
  (`gpui_kit::base`: role, focus, keyboard) and draw it ourselves. Build one from scratch only where neither works,
  and say why in its doc comment. Shared widgets live in `src/widgets/`, so later regions reuse them. Every
  control has an accessible name (`accessibility_label`; a tooltip is not one). A field's placeholder says what it
  means empty ("Off", "Default", what it searches), never an example value to be mistaken for one set. The skill `.claude/skills/gpui-kit`
  has the details.

- **Soundboard** (`Show::soundboard`, `crates/jq-show/src/board.rs`): pages of buttons, each with a cue of its own, a
  link to a cue of the list or an action (`BoardAction`; such a button has no `cue_id`). `show.cues`, `index_of` and `ShowModel::position` are the main list only; what concerns
  every cue in no group (media, checks) goes over `Show::roots()`/`is_root`, which also has the own cues of triggers. Own cues have no number, so name
  a cue with `cue_label`. Edits are `EditOp::Board` (an add command goes into a cell inside `BoardOp::Fill`); the open
  page is the program's, not the show's. List and soundboard are never both selected (`Store::pick`): each has a toolbar and commands of its own over
  one clipboard, and only the keys go by which of them is selected (`commands::copy` and so on). In jq-app, `board.rs` has the selection and commands, `panels/board/` the panel
  and `panels/inspector/board.rs` the fields of links, empty cells and pages.

- **Busses** (`Bus`, `BusSend`: `crates/jq-show/src/bus.rs`; the engine's part: `crates/jq-engine/src/bus.rs`): a
  voice goes through its sends into one or more stereo busses, then fader and mute → meter → matrix → device; previews
  go straight to their channels, past all of it (`VoiceOut::Direct`). Effects of a bus belong in `Strip::finish`, on
  the sum before the fader: they run on the audio thread, so its rules hold (what they need is made beforehand and
  handed over by the queue), and one with a tail keeps its strip `fed` until it is over. Their settings belong to
  `Bus` in the show, which raises the file version by the rule above. There is no master bus; the main one
  (`Bus::MAIN`) is only the one that always exists. "Same bus" and "the cues of a bus" mean any shared bus
  (`share_bus`, `sends_to`). The engine knows slots, not ids: `Slots` (`crates/jq-core/src/busses.rs`) gives each bus
  one and sends only what differs, so call `Runner::sync_busses` after whatever may change them. The saved level
  (`Bus::level_db`) is written by edits only (`EditOp::SetBusses`, `SetBusLevel`); over it lie the live level and the
  mute (`Faders`, `crates/jq-core/src/faders.rs`), which `Control::BusLevel`/`BusMute`/`BusReset` (mixer, OSC, `live`
  commands) and volume cues set and which are never saved. Editing the saved level replaces the live one,
  `Action::ResetShow` takes back all, stops leave them. A volume cue also fades single sends of its targets
  (`VolumeCue::faded_sends`, `fades_level`: read these, not `sends` and `keep_level`), never adding one;
  `CueKind::busses()` is where a cue sounds, so it has none for a volume cue. In the `Runner` a live send lies over the
  cue's own (`Active::live_sends`, dropped when that send is edited), `Active::sends` is what the engine was told (of a
  fade, where it goes), and a level becomes a gain only through `send_gain`, as equal gains are not sent again. In the
  inspector they are `fade_levels.rs`, with the lines of `busses.rs`. A fast-forward (`load_at`) moves no fader: it
  records what its cues do (`BusLog`) and that is done once the load plays. The matrix is `LocalSettings.output_routing`, per computer and
  show, never in the show file (a bus without an entry plays on 1/2, one with an empty list nowhere). Over it lie the
  levels of the device's channels and of the whole matrix (`LocalSettings.output_levels`, kept the same way), which
  `Slots` works into the crosspoints' gains (`OutputLevels::heard`), so the engine knows nothing of them; previews don't
  get them. The preview output's level (`LocalSettings.preview_level_db`, per computer like its device) is the trim of the
  preview's voice; remote devices' own previews don't get it. All of these are ordinary parts of the settings dialog's
  draft, as are the crosspoints, stored only by "Apply"; what the draft has different is heard at once in place of the
  settings' (`SettingsDialog::hear` → `Request::HearMatrix`, `HearPreviewLevel`; in the `Runner`, never saved) until the
  dialog goes. Not a matrix for another device that is only chosen. Mixer and matrix share
  the strip (`widgets/level_strip.rs`) and the meters (jq-app's `src/meters/`). Meters (`LevelMeter`: of a bus, of a
  channel of the device as it goes out, with previews that play there, or of a key, what a cue ducks by) travel apart from `State` (`EventSink::meters`, a mailbox of their own in `bridge.rs`), or every panel would be drawn again
  at their rate; the web remote gets neither them nor the live levels.

- **Effects in the engine** (`crates/jq-engine/src/fx.rs`, `fx/`): a voice and a bus can have a `Chain` of up to 8
  `Unit`s (one effect each: a `Ramp` per value, worked out every 32 frames from the start of a move, and a share of
  on/off), none of which delays the signal. An effect (`EffectKind`) gives only what it makes of the signal;
  `EffectSettings` adds the levels `dry` and `wet`, which `Unit::play` alone mixes, and at 0 and 1 not at all, so the
  signal stays bit-exact; a limiter has none, or its ceiling would not hold, nor has a stereo, which takes the place of the signal. Every filter of the engine is
  one of `filter.rs`: what needs a cut, shelf or bell takes it from there, only one-pole smoothing is `one_pole` in
  `fx/line.rs`. `Controller::set_effects` takes the whole wanted list as often as anything
  may have changed and sends only what differs: values as `Command::ChangeEffect`, anything else as a whole new chain
  made on the control thread, which takes the running units over by id (`Chain::take_over`; one that moves begins anew
  but for the way of its values, a delay that needs more memory keeps the ones before beside it and reads its echoes
  there, as copying them would take too long) and goes back to be freed in `Event::EffectsReplaced`, `Finished` or
  `Rejected`. With a chain a voice's block takes three passes (`Voice::render_chained`): the source, only as far as it
  will be heard (`audible`), the effects, then the level (`mix`), so ducks hear it with its effects; without one
  nothing changes. `idle_effects_change_nothing_whatever_is_done` holds the two against each other: anything new a
  voice can do belongs in there. At the source's own end only the tail is left: `Event::SourceEnded` once, then
  `Finished` when `Chain::rings` is over (`Finished` alone: stopped, or it never had effects); a stop cuts the tail as
  well. All ends of a callback are told in one place (`Mixer::tell_of_ends`), in the order the voices were started in: what
  they set off must not depend on effects. With all voices taken, a new one takes the place of the oldest tail. A bus's tail keeps its strip `fed`; only
  `StopAll`, and `FadeAll` once it is over, silence it (`Chain::silence`). No tail outlasts `LONGEST_TAIL` (`fx/longest.rs`: 30 s,
  the last 5 a fade): of a voice from the end of its source, of a bus from the last sample above −140 dB fed to it, so an open
  microphone always feeds and a paused or silent voice never. Fed again in that fade, a bus plays the new sound in full:
  what the effects hold is lowered to where the fade was (`Unit::lower`, in a `Line` only as it is read), which an effect
  with a new kind of memory has to do as well. What begins to hear a sound in its middle
  takes it in from silence up (`begin`), or it would click at each echo. An effect with echoes that is blended in, or whose
  dry and wet cross, leaves the signal until its echoes have gathered (`fx/fill.rs`), at most until the sound is
  followed by half a second of silence: nothing an effect cue does may dip, and nothing of the signal may pass where
  nothing is blended in, which `tests/effect_gaps.rs` holds for all orders. The reverb (`fx/reverb.rs`) is reflections of its own and 16
  lines; `fx/tests/room.rs` measures what makes it a room (begin, density, decay by octave, ring, flutter, sides,
  level; `--nocapture` prints it), and `cargo run --release -p jq-engine --example rooms <folder>` renders sounds
  through the ready-made ones to listen to: do both after changes to it. The Lo-Fi (`fx/lofi.rs`) is a drive without
  latency (its curve's antiderivative keeps folded frequencies down), then few samples and bits (`fx/grit.rs`: cut, held,
  in mu-law steps; `fx/tests/grit.rs` measures them), then noise and crackle. How far these sound is up
  to the chain (`Bed`): of a voice while its source plays, of a bus while it is fed; they are never a tail. `--example
  lofi <folder>` renders and measures it. The engine is optimised in development builds too, or one reverb would be over
  the budget there. `reverb_cost` measures a reverb on this machine; `cargo run --release -p jq-engine --example
  callback_cost [frames] [rate]` a callback with many chains and all changes at once: run it after changes to what a
  callback does. The stereo (`fx/stereo.rs`) blends its choices within 20 ms however long the move takes, only the width
  goes the whole way: an inverted side blended slowly would stand where the sides cancel. The gate (`fx/gate.rs`) begins closed with its sound and open where it is blended into one, closes
  `GATE_HYSTERESIS_DB` below its threshold (as an expander, `GateMode`, it has no such second threshold and goes by the
  loudest of its hold), and reports no reduction while nothing goes through it, or a closed one at
  rest would report for ever; −80 dB of range is exact silence, in the show too (`EffectValue::is_silent_at`), as JSON
  has no infinity. Single values, and the share of on/off (`EffectPart`), move over a time of their own, as sends do:
  `fade_effects` (the whole list with what moves how), `hold_effect`, `freeze_effect` (answered by
  `Event::EffectFrozen`), `set_effect_ramp` for one part-way. A list whose goal for a value is the same leaves its move
  alone, held or not; another goal ends it.
- **Side-chains**: what an effect goes by is `fx/detector.rs` (cuts, key, level; one piece for all that need it, never
  heard). The key is its own signal or a bus as it leaves (`fx/keys.rs`), read exactly `BLOCK_FRAMES` later, as with ducks,
  so neither the order of the busses nor the callback's length matters; only busses that are listened to are noted
  (`Keys::listen_to`). A keyed effect goes on following its key while nothing plays through it (`Unit::attend`). In the
  show it is a choice, `side_chain`: a bus's id, `EffectKind::NO_BUS` where one is still to be chosen (chains of libraries
  name none, `EffectKind::nameless`), and it hears nothing if the bus is not there: a compressor then lowers nothing, a gate stays open. It is no change of a preset by hand
  and is kept by what follows one (`Chain::take`). `effects::params` needs the slots of the busses: when one comes or
  goes, `Slots::take_moved` has the voices told again. Previews hear no key (`effects::previewed`).
- **Effects in the show** (`crates/jq-show/src/effect.rs`, `effect/`): sound, live and playlist cues
  (`CueKind::effects`) and busses have a chain of `Effect`s. Every number of one is an `EffectValue`, whose `range` (in a
  kind: `range_in`) is the one definition of what can be set (within the engine's own limits); `mend_effects` brings a chain into it
  wherever one comes in from outside (file, edit, library). A new kind or value goes into `EffectType`/`EffectValue`,
  `values_mut`, `is_of` and jq-core's `effects::params`, which makes the engine's chain. An `EffectId` is unique only
  in its chain (linked cues and copies share them); a chain that takes the place of another gets its ids by
  `keep_effect_ids`, so what sounds goes on. Across chains an effect goes by `EffectRef`, its kind and which of that
  kind it is: so does the effect cue. `EffectCue` holds a state: a whole `Chain` of its own, of which it leaves alone
  what is in `left_alone` and fades its targets to the rest (`included`); on or off is part of it, single values cannot be
  left out, and what a target lacks is added there live. `CueKind::own_chain` is the chain a cue goes through or holds
  (presets, editing), `effects`/`chain` only the former. `Show::fill_effect_cue` gives an empty one its target's chain:
  call it wherever targets are chosen. `Targets::BusEffects` is the chain of a bus itself, `Targets::Bus` the cues on it.
  `Equalizer::response_db` is the curve to draw, held
  against the engine's filters by a test in jq-core. A bus's chain is edited by `EditOp::SetBusEffects`, one switch by
  `SetBusEffectOff`. The ready-made chains (`EFFECT_PRESETS`) are data with a key; they are not followed, as a
  release may change them. A library's (`Library.chains`) have no ids.
- **Effects follow their library preset**: a `Chain` (`effect/chain.rs` in jq-show) is the effects and, per preset in it,
  a `ChainRef`: library, preset, revision and the effects as the preset had them, with the ids they have here. Whether
  something was changed by hand is never flagged but found by comparing (`Chain::is_changed`), so changing it back
  follows again; effects before or after those of the preset are no change. `Session::follow_presets`
  (`crates/jq-backend/src/session/follow.rs`) brings what is unchanged to a later revision, only in edit mode, as one
  undo step with one notice; never to an earlier one. What an undo took back is `ChainRef::declined`, in the file too. A
  changed chain that equals the library's version is noted as from there (`adopt`), so storing a change in the preset is
  only an edit of the library (`Libraries::replace_chain`). Whoever makes a chain from another keeps the notes
  (`Chain::copy`, `append`, `keep_ids`), never by way of a `Vec<Effect>`. Cue presets of libraries name no chain preset
  (`Cue::detach_chains`). The line in the inspector is `panels/inspector/effects/presets.rs`.
- **Effects while the show runs** (`crates/jq-core/src/runner/effects.rs`): a cue is over when what it plays is
  (`Event::SourceEnded`, or `Finished` without one before it; `Runner::end_source` is the one place for what comes
  then), whether or not its effects still ring. Its voice then moves from `Runner::active` to `tails`: whatever asks
  what runs, waits or takes time asks `active` only, so timing is the same with and without effects, while whatever is
  done to a sounding voice (stops, fades, pauses, levels, pans, sends, ducks, edits, busses in use) goes over both
  (`find_voice`, `stop_tails`, `fade_tails`, `pause`); decide this for each new use of `active`. A fast-forward has no
  tails. `Runner::is_quiet` also waits for the tails of busses. `crates/jq-core/src/tests/long_run.rs` does anything
  in any order to a show with effects: what is new for the operator to do belongs in `meddle` (the long run is
  ignored; run it after larger changes). The chain of a voice is what `Runner::sync_effects` works out and sends, call
  it after whatever may change it; `Active::effects` is what the engine was told. Reverbs of cues may take 15 % of
  real time together (`effects::Budget`, by `EngineConfig::reverb_cost`, 0 in tests); one too many is off in what the
  engine is told and stays so (`Active::dry`), never a reason to hold up a GO. Chains of busses are sent by
  `Slots::sync`. What effect cues and live switches (`Control::BusEffectOff`) make of a chain is `LiveEffects`
  (`crates/jq-core/src/effects/live.rs`), over the saved one: of a voice in `Active::live_effects` (gone with the
  voice, but for the next item of a playlist), of a bus in `Faders`, where it goes the way of a live level. That may also
  be effects the saved chain lacks (`Added`: placed as in the cue's chain, blended in from off, taken out once a reset has
  blended them out; with `MAX_EFFECTS` reached they are refused with a notice) and other choices in one it has (`Chosen`:
  band shapes, slopes, number of bands, ping-pong, the side-chain, which change at once over the short smoothing, while a band new to the
  equalizer comes in from where it changes nothing). `settle` takes out what is over: call it where time passes. An edit
  drops it for the value that was edited. It knows the way of each value by the clock, `tell` alone brings the engine
  in line with it, and what a call has no room for stays due. A cue's moves have a number (`Fading::chains`), by which
  they are held, frozen or found taken over. It is told in `EffectState` (all effects of a bus, of a cue only those
  that differ; `added` names one that is not in the show). `State::tails` is what rings, for the program only. Reductions travel as `LevelMeter`s in dB
  (`MeterOf::is_reduction`). A preview (`PreviewSound::effects`) has the cue's own chain and its tail; a remote
  device's is as long as `PreviewSound::tail` says, at most `LONGEST_TAIL`.
- **Drivers that hang** (`crates/jq-audio/src/output/patience.rs`): the show thread waits for one to open, close or answer
  only `LIMIT`; the stuck thread is left behind, and until it is back nothing else is asked of that driver. Whatever else
  the show thread has a driver do goes through there.
- **Lists that follow the system** (`ListWatch`, `crates/jq-audio/src/lists.rs`): it only counts changes of devices (WASAPI's
  notifications in `com.rs`, PipeWire's registry) and programs (the same registry; on Windows simply every 2 s). The audio
  menu and the settings compare the counts while they are open (`follow_lists`, `Seen` in jq-app's `audio_setup.rs`) and read
  the list again without a loading state or an error notice. A host that does not tell gives `None` and is only listed by
  hand: never list ASIO by itself, as that loads drivers.
- **Effects in the program**: how a value is shown and set (unit, step, slider's spread, name) is
  `crates/jq-app/src/effects/values.rs` alone, what is said of and done to whole chains `chain.rs` beside it, the
  equalizer's curve `eq_plot.rs`. A chain is edited by one view, `ChainView` (`panels/inspector/effects/`), which
  knows neither cue nor show: it is given `Chains` (whose, how to write) each time the panel around it is drawn, by
  `effects_tab.rs` for cues and `bus.rs` for a bus. It writes by place, as the ids of several cues differ, and tells
  effects apart by id on screen. While a value of a bus is dragged only one edit is on its way (`BusBody::write`).
  `Store::bus` is the bus in the inspector (`inspect_bus`): in edit mode there is no selection then, in show mode the
  list keeps its own; whatever selects something takes it away. The state of an effect cue is edited by the same view
  (`effect_state.rs` gives it `Chains::state`: what is left alone, and the chains to copy). A reduction is a `ReductionMeter`, never a level meter. The mixer lists those of a bus
  (`panels/mixer/effects.rs`) from `BusState.effects`, which is what is heard; one that was added is only ever switched live. `Plan` lays out all strips alike (below
  the fader or, in a low panel, right under or beside the row that folds the list; folding never changes which); `Layout::bus_effects` folds the lists of all busses. A switch is
  `EditOp::SetBusEffectOff` in edit mode and `Control::BusEffectOff` in show mode; a live one stays when the mode
  changes. What rings on after its cue is `RunState::tails`, a row of its own among the running cues, without buttons
  where its cue runs again, as an action on a cue reaches both. `cue::effects_mark` is the "FX" of list and
  soundboard, of what is saved.

- **Ducking by level** (`crates/jq-engine/src/duck.rs`): 64 slots, each a detector and one gain. A voice carries two masks,
  the slots it `feeds` (heard summed, before its pan and any duck) and those it `obeys` (the strongest counts, its own
  `set_duck` among them). A slot acts exactly `BLOCK_FRAMES` after what it hears, so neither the order of the voices nor
  the callback's length matters. Set a slot before links to it (bits of slots not in use are dropped), and use one that
  was let go for something else only after its `Event::DuckFree`.
  Who ducks whom is `crates/jq-core/src/ducks.rs`: a duck lasts as long as its cue runs and reaches every cue in its scope,
  whenever that starts, but its own tree, its GO and what ignores the others (`Cue::ignore_others`, asked in
  `Reach::hits`, so for exclusive cues alike); of two that would duck each other one gives way (a key wins, else the
  later). `Ducks::wanted` says what a voice needs, `Active::ducked` is what the engine was told, `Runner::sync_ducks`
  sends the difference: call it (with how the voices move) after whatever may change them; a tick only looks for ducks
  that are over. A duck without a key (`OthersEffect.key`, `DuckKey`) is the voice's own `set_duck`, one with a key has a
  slot (all 64 taken: it lowers all along until one is free). A new voice gets all of it in its `VoiceParams`, so it is at
  its level from the first frame. Edits reach running ducks (`follow_duck_edits`), a load ducks only once it plays
  (`Duck::held`), and nothing in a fast-forward ducks anything else in it, as that is one GO.
- **Displays of effects**: only what somebody looks at is listened to. The inspector says what (`watch_displays` in
  jq-app's `meters/displays.rs`, each time the chain is drawn: the open blocks of one cue or bus, while the window can
  be seen; of several cues none) by `Request::WatchEffects`; the runner taps those effects (`runner/taps.rs`), the
  engine copies what goes in and comes out in whole blocks into a queue (`fx/tap.rs`; dropped when it is full, and
  without a tap there is nothing to do). The thread "jq-displays" (`crates/jq-backend/src/displays.rs`; FFT by
  `realfft`) works out spectra, levels and history, never the show thread. They travel in a mailbox of their own
  (`DisplayFeed`, `Mailbox::take_displays`), not in `State` and never to the web remote. What can be reckoned from the
  settings (curves, echoes, a room's fading) is `effect/response.rs` in jq-show, held against the engine in jq-core's
  `effects.rs`: draw from it, never from a formula in the UI. The pictures are `eq_plot.rs`, `dynamics_plot.rs`,
  `time_plot.rs`, `drive_plot.rs` and `stereo_plot.rs` (points and correlation from `displays/field.rs`) in jq-app's `effects/`; the levels in them are the meters' `Side`s.
- **Effects by name** (commands, OSC): how an effect and its parts are called and in which unit they are typed is
  `crates/jq-core/src/effects/typed.rs` (`EffectPart`) alone; a new value gets its name there. By hand they are moved
  by `Control::CueEffect` and `BusEffect`, as an effect cue would, and taken back by the same resets, in both
  modes. In commands a part is `Field::Effect` and the whole chain `Field::Effects` (`setting/effects.rs`), of cues and busses
  alike; `Edit::Bus` carries a bus's level and effects as one undo step.
- **Live inputs** (`crates/jq-engine/src/input.rs`): 32 input slots, each fed by a capture thread through `input_queue` (its
  `InputWriter` may be used in a device's callback; the `InputReader` goes to `Controller::connect_input` and comes back
  in `Event::InputClosed`). A connected slot reads one block per `BLOCK_FRAMES` whether or not a voice uses it, and all
  voices on it play that block. What is controlled is the fill left once a callback has been read, so it does not depend on
  the callback's length; the target is `InputSettings::reserve` plus what the slot needs itself (`Slot::least`: the blend
  and the kernel's lookahead), and every state change must leave that much, or the blend to silence would run out of signal
  and click. Without drift nothing is interpolated (`Follow::Whole`, bit-exact); otherwise a slow loop corrects the
  reading speed by at most 0.15 %. Every gap (dry, too full, frames lost in a full queue, another connection) goes through
  the same way: blend out, drop what is old, wait for the target, blend in. A voice is live if its buffer is
  (`AudioBuffer::live`): it has no samples, its frames are the time elapsed (`Voice::render_live`, `Head::pass`), so
  nothing that came in earlier can ever be played; never add a way to keep it. An engine reads its own queue: a preview
  on a separate device needs a second one from the same capture. The tests push packets by a simulated clock
  (`input_tests.rs`).
- **Captures** (`crates/jq-audio/src/capture.rs`): what feeds the live inputs. A `Capture` is one source, open once, with
  routes that pick its channels, each for one slot of one engine. Its thread opens, watches and reopens the source; the
  owner polls `state` and `take_readers` and connects each reader to its slot, also the new ones after a reopening. A
  further kind of source is a `CaptureSource` and an implementation of `Source`, which gives all it gets to `Feed::push`
  (audio thread rules). Packet sizes are measured, never believed. **ASIO** has one driver for outputs and captures
  (`asio.rs`): any change of its buffers stops the output, so a capture only joins one opened with
  `OutputSpec::asio_inputs`, and captures leave the driver before the first output opens and before the last closes
  (cpal keeps a closed stream's buffers; one with more channels would read past them). **ALSA** captures leave as well
  (`Captures::leave_devices`), as on some cards all streams share rate and buffer size. Whatever loads, opens or closes a
  driver holds the `Gate`. Never open an input in a test: `capture/tests.rs` has a source of its own, and
  `cargo run -p jq-audio --example capture_default` is for trying a real one by hand.
  **Programs** (`capture/program.rs`): a program goes by its executable's name in any case (`capture_of` gives all inputs of
  one the same spelling, so they share a capture). `ProgramSource` picks the process (`processes.rs`: topmost of the name,
  of several the one that has run longest) and watches it over the trait `System`, which tests replace; it never captures
  jQ Player itself or what has started it. Windows (`program/windows.rs`) does it by process loopback; macOS reports
  `NoProgramCapture` and `list_programs` gives `None`. Tests with the real system are `#[ignore]`d (`windows/tests/real.rs`)
  and capture only a copy of themselves.
  Linux (`program/linux.rs`) does it through PipeWire: `graph.rs` is what the registry tells (whose stream is whose),
  `tap.rs` decides what to link and move; both are plain logic, tested everywhere, and `linux.rs` only carries it out.
  All streams of the program are summed. A copy links them additionally into a stream of ours; taking over (`take_over`)
  points them by `target.object` in the "default" metadata at a silent sink of ours and puts them back on closing. Links
  and sink belong to our connection, so a crash leaves nothing behind; a normal quit puts back through
  `release_programs`. If this program itself plays into that sink (it becomes the default output when no other is left),
  the capture passes on silence (`Graph::is_fed_back`), or the cue would feed itself back. A stream the user has moved
  meanwhile is left alone, one that must not be moved is copied. A program is taken over as a whole: `Captures::agree`
  gives all its inputs the one capture, and the settings set all its patches (`set_take_over`). Our nodes are named
  `OWN_NODES…` and never offered as outputs.
  Display names of devices and programs are kept under `InputSource::name_key`.
  Whether a program is also heard past its capture (`DirectSound`, `program/direct.rs`: plain logic) is only looked up,
  never changed: on Windows by a thread beside the capture (`Lookout`, every 1.5 s, as walking the sessions is slow), on
  Linux from the links and the "Props" of the nodes in `Graph`. It comes with `CaptureState::direct`; `state_of` in the
  session compares the outputs with the show's (`OutputInfo::is_on`, by `device_id`; never the same with ASIO, and the
  preview's is one like any other). `InputState::direct` is for the state lines only; the runner gets
  `set_input_doubled` for one notice per run of its cues, and `InputStatus::Muted` in place of `Silent`. None of it is a
  problem of a cue (`input_problem`), as it comes and goes with each pause of the program.
  The session owns the captures (`crates/jq-backend/src/session/inputs.rs`, `Captures::sync` after each runner tick): one per
  `CaptureSource`, closed 2 s after the last route went and at once with the show, each dropped on a thread of its own. They
  come from an `InputOpener` (`Services::inputs`), which tests replace by `FakeInputs`; never open a `Capture` past it. A new
  kind of source goes into `capture_of`. The output is opened with `asio_inputs` if `needs_asio_inputs` says so; needed only
  later, it is opened again once: outside show mode after 2 s in which nothing played, in show mode when settings are applied.

- **Oops** (`crates/jq-core/src/runner/undo.rs`): what a GO on the list did is found by comparing all that a cue can change
  (`Moment`) before and after whatever it or its chain does (`Runner::start_chain`), so no kind of cue has code of its own
  there. Something new that a cue can change goes into `Moment`, `note_undo`, `is_undoable` and what takes it back; what
  cannot be taken back (sent) says so by `done_for_good`. A voice the GO has ended is kept as it was then (`Gone`: a
  `ToldVoice`, as in a `Snapshot`; of a fade-out noted when that is over) with its file loaded until the next GO, and
  started again there by `resume_voice` of `repair.rs`; it takes the place of a later run of its cue, as none runs twice. If nothing is left to take back, the oops does
  nothing but tell (`Notice::TooLateToTakeBack`). STOP ALL, FADE ALL and a panic call off what an oops would bring back.
  `Undo` is in no `Snapshot`. Tests: `tests/oops.rs`, `tests/busses/oops.rs`.

- **Fade curves** (`FadeCurve`, `crates/jq-show/src/curve.rs`): a domain (fader, dB, amplitude), a shape (a made one or
  points with handles) and optionally the library's curve it was taken from (`CurveRef`, only to name it and to offer an
  update; playing uses the values). `FadeShape::at` is the one definition of a shape, which the engine's tables
  (`jq_engine::Curve`) and the UI are made from. The UI edits every curve with `crates/jq-app/src/curve/` (`curve_button`
  opens the editor); a new fade with a curve uses it. Libraries hold curves beside presets (`Library.curves`).

- **Marks** (`Mark`, `crates/jq-show/src/model/mark.rs`): a list with two functions, places to jump to (a plain number in the
  file) and triggers, which start a cue of the list or one of their own (`CueStart`). Whatever means a place to jump to, or a mark's number, asks
  `SoundCue::jump_marks` and writes `set_jump_marks`, never `marks`; snapping and splitting go by both. A `TriggerId` is
  unique in its cue only: copies of a cue and linked cues share it, a copy that parts make within the cue gets its own. A link
  is kept when its cue is deleted (`Show::started_by` is then none); presets of libraries have none (`Cue::forget_links`,
  `keep_triggers`). In which loop a place lies and how many passes that has is `SoundCue::repeat_at` alone; where it is `Off`,
  the passes of a trigger do not count. In the program, how a trigger looks, what is wrong with it (also in a draft,
  `Show::lead_back`) and changes to one by its id are `crates/jq-app/src/triggers.rs`, for the waveform dialog and the
  inspector alike; whatever picks a cue to start uses `start_select` or, for a trigger, `trigger_select` (`cue_picker.rs`).
  **Items of a playlist** (`PlaylistItem::marks`) have triggers only: `Cue::settle_own_cues` takes jump marks out of them, and
  the timeline goes by `Shown::jumps`. Ids are unique in the whole playlist. Where a trigger is in a cue is a `MarkPlace` (item
  and time): whatever goes over the triggers of a cue uses `Cue::triggers`/`trigger`, never the marks of a sound cue. Their
  passes are those of the playlist (`PlaylistCue::repeats`); `item_on_pass` gives an item as a sound with the triggers due on that
  one, which count no passes any more, so the engine, oops, snapshots and the fast-forward need nothing of their own for items.
- **Steps of a playlist** (`Item::step`): a playing item is known by a number counted through all passes, of which pass and place
  are reckoned with the length of the list. So an edit of the list gives all steps new numbers (`Renumbering` in
  `crates/jq-core/src/order.rs`, done by `runner/renumber.rs`), by nothing but the step and the two lists: both computers of a pair
  do it alike, untold. Whatever new keeps a step beyond the moment has to be renumbered there, and what goes by "the next one" asks
  `Item::next`, as an item that was taken out has the step after it.
- **Playing backwards** (`crates/jq-show/src/parts.rs`): a part is set to (`Material::File::reversed`), and so is a sound cue as a
  whole (`SoundCue::reversed`), which turns each part round once more. All positions, and the order of the parts, count in what is
  heard, so what changes the cue's switch goes by `SoundCue::set_reversed`, never by writing the field. How a part is heard is
  `Part::heard`, all of a cue `heard_parts` and `spans`; these, not `has_parts`, say whether its file plays as it is, as a reversed cue
  without parts is one reversed pass. `Span::from` and `Pass::from` are always the lower edge of the range in the file (ask
  `Span::file_at` what plays), but `Piece::from` of the engine is the frame it begins with. The stream's reader goes by
  `Route::readings`, which know the direction.
  In the UI the waveforms stay the way round they are set: of a reversed cue the time, and the playhead, run from right to left
  (`Lanes::x`, `Timeline::along`), and a part is named and its button worded by how it is set, not by how it is heard.
- **Own cues of triggers** (`CueStart::Own`, `crates/jq-show/src/model/own.rs`, shared with the soundboard's buttons): of any type,
  in no list, without number, follow, repeat, keys or link; the triggers in them only link to cues of the list.
  `Cue::settle_own_cues` sees to that wherever cues come in (file, every edit, presets). They are cues beside the
  one with the trigger: `Show::roots`, `all` and lookups by id have them, but what a cue has inside it (`with_inner`,
  `descendants`, stops, ducks) does not. Whatever puts a whole cue right or in order goes over `Cue::visit_mut` or `with_own`, whatever changes
  all of a show's over `Show::change_roots` (they lie in others, so there is no list of `&mut`), and keys ask
  `Show::takes_keys`, not `is_root`. No two cues of a show have one id: copies get new ones, linked cues share the
  trigger but keep their own ids in it (`Cue::copy_shared`, by `TriggerId`; what refers there to the cue or its own cues
  is about this instance's), and `Editor::change` gives new ones where an id comes twice (`separate_ids`); a random test holds that for all
  edits. An own cue is edited by its id, deleted (its trigger then starts nothing) and copied anywhere, but
  never leaves its trigger, nor do cues its group (`ShowError::OwnCueStays`). Its target can be the "triggering cue"
  (`Targets::Trigger`, also in its group), found by `chosen_targets` and never stored as an id; "previous", which it has none of,
  becomes that, and outside of a trigger it becomes chosen cues, none yet. What an edit offers is `Show::target_modes`. It is named by `CueName::of(show, cue)` with the cue
  whose trigger it is, and its problems are told at that one as well (`Problem::OwnCue`), as it is shown nowhere else.

- **Working copy** (`crates/jq-backend/src/session/working.rs`): the own cue of a trigger while its dialog is open, apart from the show
  until "Done". Only versions of that one cue are kept (with the devices presets brought); each edit is the ordinary
  `Session::apply` of an `EditOp`, run on an `Editor` of its own over the show with the copy in it (`WorkingCopy::compose`,
  `Session::on_copy`), of which only what became of the cue is taken. So `apply` may only touch the editor and what `on_copy` swaps: whatever
  an edit does beside that (runner, copies, files watched) belongs in `Session::edit` after it. A new `EditOp` is sorted into `check_op`: only what
  edits the cue or what is in it. The runner, the backup and the remote devices get nothing of it, also no
  `State`; the program gets `WorkingEvent`s (`EventSink::working`). It follows the show (`follow_show`) and is over if its cue or
  trigger is gone; in show mode, or if this computer does not lead, it stays but is locked. `view_of(Looked)`, `cue_info`
  and `problems` look at either show. What a draft brings along is `Brought` (`session/bringing.rs`): files from outside the media folder
  play from where they are and are copied (`jobs::CopyAll`, all or none) when the cue comes into the show, by `Session::bring`, with its
  devices and in one undo step; whatever ends that before leaves none of them. Until `Request::DraftOver` the clean-up of the
  media folder leaves alone what a draft has got (`Session::drafts`). Tests: `session/tests/working.rs` does any edit in any order
  (a new one belongs in its `any_edit`; more with `WORKING_SEEDS=0..300`).
- **The dialog of an own cue** (jq-app's `dialogs/own_cue.rs`) is a pinned inspector on a second `Store` (`Store::on_copy`,
  `store/on_copy.rs`), which shows the working copy as the main one shows the show. `OnCopy::addressed` marks what is about the
  copy, all else goes where the main store sends it: a new `Request` that is about a cue has to be sorted in there. Notices are always the main
  store's; a new `DialogKind` says in `is_of_the_show` whose dialog it is, and one about a cue is opened over it with the store on the copy.
  So a dialog that may be open twice (waveform, group) is one per store. If the copy ends, all from that dialog upward closes
  (`DialogHost::close_from`). Whatever shows a trigger offers its own cue by `own_cues.rs`: an `OwnPlace` says whose trigger it is and
  where the cue goes with "Done" (into the show, or into a dialog's draft, as one step of its undo). A dialog with such a draft keeps the
  last `Brought` beside it, applies with `Request::UpdateCue`, stays open and locked until that is answered (`StopUpdate` if cancelled meanwhile), and says
  `DraftOver` when it goes. A test that answers requests itself sets `testing::AnswersLater`.

- **Triggers in the engine** (`crates/jq-engine/src/voice/triggers.rs`): `VoiceParams::triggers` are places told ahead by
  `Event::TriggerAhead`, two callbacks and `TRIGGER_LEAD` before they are heard, with the exact frame of the output (`at`, counted
  as `Event::Position::at`), which `VoiceParams::begin_at` of another voice takes to begin on that very frame. The render path knows
  nothing of it: once per callback a copy of the read head goes ahead with the head's own `prepare` (`Head::leap`), so
  whatever makes the head jump belongs there, and what the head has not read by the next callback is worked out anew. It has to look at least as far
  as the head reads in one callback (`Voice::note_triggers`): something new that reads further ahead has to be counted in there and in
  `Voice::reads`. Told is told, also if the voice then stops or jumps. Nothing is told twice: a `TriggerCursor` (loop, pass, next
  trigger) only goes on, also over `shift` and corrections, until a real seek or loops that hold again. It comes with each `Position`
  as `triggers`, moved on by each `TriggerAhead` after it, and as `VoiceParams::triggers_from` has another voice go on from there. Paused, a voice
  tells nothing until the resume; on its way to a stop (also a held fade to one) it passes them over; with more than 8 due the rest
  comes in the next callback, before its `Finished`. The triggers are freed on the control thread like the effects. A voice that waits for its
  `begin_at` has not started (`Event::Started` comes when it does) but already sends `Position`s, which stand still: nothing may
  reckon its drift from them. A stop or a fade to one ends it unheard, a seek moves where it begins, a pause
  does not put the frame off, and moves of its values begin with it. A stretcher slowed to half or less is random by itself: compare bits only above that.

- **Triggers in the runner** (`crates/jq-core/src/runner/triggers.rs`): `Runner::trigger_ahead` starts what a trigger links to or has of its own (`started_by`), by the
  GO of the cue it belongs to, as a direct start (a second trigger counts). Where a trigger is and on which passes it counts is what the
  voice was started with (`Active::triggers`), what it starts is asked when it is told. Only what sounds is started ahead,
  and only where nothing that comes before it could act on it or change whether it starts (`starts_ahead`); all else is a
  `TimerKind::Trigger` at the moment itself, held and called off with the music, and those of one moment are all done, in their order.
  `Runner::begin` is the moment, set only while something is started ahead: sounds get it as `begin_at`, a cue beside them that does
  something else waits for it as a `Fire` timer (`waits_for_begin`), what starts with that one (`followed`) does not wait for the timer;
  a new kind of cue has to be sorted in there. A voice that waits (`Active::waits`, `begins`) has no
  `started` yet. What is restarted is only stopped when its next run begins (`stop_for_next`). Circles without time between them end by the
  start depth (`Active::depth`), and the files of what they start are armed with the cue (`standby.rs`, `add_triggered`). On its way to
  a stop a cue starts nothing. Of a playlist the cues of the current item and of the next one
  are armed; one with triggers skips no passes in a fast-forward (`repeat_mark` in `load.rs`). `Active::triggers_told` is the cursor as last told; `None`, as after a jump: by the place. A
  fast-forward tells triggers with the engine's own `Trigger` and `TriggerCursor` when it is there, not ahead, and hands the cursor over: a random
  test in `forward.rs` holds the two against each other. Both computers of a pair fire by themselves, nothing is told; a voice started
  anew by a repair or an oops goes on with the triggers and the cursor of the one whose place it takes (`ToldTriggers`), so none is done
  twice, also if it was a little ahead itself (`told_further`).
  The runner finds cues by an index (`Shown`, `runner/shown.rs`), as each start looks up all that may come: hand on `&Shown`, not `&Show`, where
  many are looked up.

- **Live cues** (`LiveCue`, `Show::inputs`: `crates/jq-show/src/input.rs`; the engine's part: `crates/jq-engine/src/input.rs`):
  a cue plays an input of the show, whose device or program (`InputSource`) and gain are per computer and show
  (`LocalSettings.input_routing`), never in the show file. It plays as a sound cue without a file (`inputs::as_sound`), so a new
  setting of sound cues has to be sorted in there. It has no media files: ask `Cue::makes_sound` or `is_sounding`, not
  `media_files`, whether something is heard, and it has no rate, position or loops (`Active::plays_file`). Without a
  duration it lasts `AudioBuffer::ENDLESS` frames (`Active::is_endless`): no remaining time, no progress, and no follow point
  before its end. The runner opens no device: `Inputs` (`crates/jq-core/src/inputs.rs`) gives each input a slot in the main
  engine, and in the preview's while it is previewed, and says what is needed as routes (`Runner::input_routes`); whoever
  has the devices hands in a reader for each new route id (`connect_input`) and says how the input is doing
  (`set_input_status`). A new source or engine is a new route, a gain is not. A cue whose input is missing runs in
  silence and joins in when it comes; the input is read at the GO, so another one chosen meanwhile is heard from the next.
  What is wrong with an input is an `InputProblem`, for notices and `CueInfo` alike (but a silent program is none in
  `CueInfo`). A library preset never names an input (`Cue::change_live` clears it, `in_place_of` in jq-library keeps the
  cue's own); a cue made from one gets `Show::only_input`, as a new one does. For the settings there is more in
  `RuntimeState.inputs` (`InputState`: status, device, dropouts), which never goes to the web remote. The names of
  devices that are not there are `LocalSettings.input_names`, per show and set only by the backend.
  The list has a dialog of its own (jq-app's `dialogs/inputs.rs`, `EditOp::SetInputs`), which shares its rows with that of
  the busses (`Named` in `dialogs/named.rs`). Settings › Input routing (`dialogs/settings/inputs/`) only patches: its rows follow
  the show (`follow_show`), and the patches are part of the settings' draft, tried by `Request::HearInputs` while they
  differ or the tab is open, which alone may open a device for it. Host and device are stored by the names they
  are listed under, as two spellings of one device would be two captures. In its tests take `Request::ListInputs` out of
  the queue before `run_until_parked`.

- **Timecode**: `crates/jq-timecode` is the arithmetic (`FrameRate`, `Address`; engine, show and UI count frames only by it).
  In the show: `SoundCue::timecode` (`SoundTimecode`), `CueKind::Timecode` and `Show::timecode_rate` (`crates/jq-show/src/timecode.rs`);
  the channel and level are `LocalSettings.ltc`, per computer and show, never in the show file. Items of playlists have none.
  **Engine** (`crates/jq-engine/src/timecode.rs`): a voice carries a `VoiceTimecode`, and of those that play or are paused the one
  with the highest `order` sends. Once per block it tells where it is heard (`Voice::pulse`), the `Generator` counts on from
  there; a small error is evened out by speed, a jump begins a new word. Whatever makes a head jump or a pass begin belongs in
  `repeated` as well (`VoiceParams::repeated`, `Event::Position`), by which a timecode that runs on counts. LTC replaces what is
  on its channel (`LocalSettings::taken_channels`: nothing else goes there, and the pilot tone wins over it).
  `tests/timecode/` reads the signal back with a decoder of its own: a new thing a voice can do is tested with that.
  **Runner** (`runner/timecode.rs`): `Sender` is what a voice sends, `sync_timecode` tells the engine the difference (call it after
  whatever may change it), `Runner::sending` goes by the engine's rule. What a load holds has no turn until it plays; that is
  asked of `held_effects`, not of `loaded`, which may outlast it. The time of day stays what it was at the start of its cue
  (no jump with summer time) and is brought in line every second, but at the rates that drift from the clock, which count on by themselves. A backup takes
  the order and the time of day from the reports (`agree_timecode`), without a repair.
  A timecode cue is a voice that plays silence (`Active::silent`, `Active::sounds`, `ActiveState::silent`): it is stopped, paused and followed as others,
  but nothing that changes a sound reaches it (volume but for a fade-out, pan, effects, reset, ducks, exclusive cues), and
  such a target is `CueProblem::TargetTimecode`. Ask `Cue::has_voice` whether it runs as a voice, `is_sounding` whether it is heard.
  The test signal (`Runner::test_timecode`) is a voice without a cue; it ends as soon as a cue sends, with STOP ALL and with the settings dialog.
  In the program the rate is an edit of the show, made in the show menu, the output a part of the settings' draft (Settings › Output routing, `dialogs/settings/timecode.rs`);
  names, the running address and the marks of a ruler are `src/timecode.rs`, the fields `panels/inspector/timecode.rs`.
  The web remote gets the cue type only, no running address. MTC is not there yet.

- **Redundancy**: two computers run the same show, a primary and a backup. `crates/jq-link` is the connection between them; it
  knows neither show nor runner, its owner defines the messages and what a heartbeat carries. Every call of a `Link`
  returns at once, whatever the network does (threads of its own do the work, what happens is an `Event` of `poll`), and
  `send` never waits: who falls behind loses the connection. What a link does is in `state.rs` and `files.rs`, without
  sockets or a clock, so that TCP (`net.rs`) and the simulated network (`sim.rs`, feature `sim`, for tests: time passes only by
  `Network::advance`) behave alike: something new goes there, not into one of the two. Nobody without the key gets more
  than the version (`handshake.rs`; its first exchange must never change its form), and whatever comes in is limited in size and
  number. A file is asked for by a name, which only the giving side's owner turns into a path. Times travel as `Stamp`s and
  are read with `Link::instant`. Its errors are enums of its own (`error.rs`), to be worded by the UI.
  What one runner does the other does by `mirror` (`crates/jq-core/src/mirror.rs`, `runner/mirror.rs`): the first notes what came
  of each command (`Told`: a `Did`, with the `Choice`s taken on the way), `Runner::obey` does just that. A new `Action` or
  `Control` is decided in `resolve_action`/`resolve_control`: resolve what depends on settings, playhead or the moment, give
  `None` if it has no effect. Where a command's code asks what runs just now (a new second trigger, a toggle, a relative step), it
  notes the answer as a `Choice` and takes the told one while obeying. Follows, waits and all else cues do by themselves are not
  told, except for shuffled orders (`Did::Drawn`), as both do them alike. `handle` and `control` are for commands from outside;
  inside the runner call `act` and `apply`. `tests/mirror/anything.rs` does anything in any order to a pair: what is new for the
  operator to do belongs in its `act` (run the ignored long one after larger changes). A show it finds is played again by
  `SEEDS=1953 cargo test -p jq-core replay -- --ignored --nocapture`; what was wrong gets a small test in
  `tests/mirror/rare.rs`. It is sent as MessagePack with names,
  never JSON, as levels can be −∞. `hold_messages` has MIDI and OSC cues take their course without sending.
  Where the two come apart all the same, a `Snapshot` of all that runs (`mirror/snapshot.rs`, made by `Runner::snapshot`) brings the
  second back (`runner/repair.rs`): `take_over_state` at once, `compare` only what two reports in a row find different. It
  takes `Active`, `Timer`, `Fading` and the like apart in full: a new field is told there, and compared and set right in
  `repair.rs`, or left out with a reason. A repair never goes through `fire` or `trigger` (nothing follows it, nothing is sent), a
  voice that is right already is not touched, and whatever is read is brought within the show's limits first (`Snapshot::sane`,
  `sane_…`). A `Told` with counts or places no runner could have told is not obeyed (`Told::is_sane`): a new number by which something is
  reckoned or kept has to be checked there. A wait is moved only by `Timer::nudge`, so that `add_timer` still knows it,
  and one that is over here (`Repairs::over`) is not set again from a report that still has it, nor is taken away what came of it.
  A voice whose file an edit has taken from its cue cannot be started anew: where only its place is wrong, it jumps (`jump_there`).
  What still waits for its file when this computer takes over starts all the same
  (`Repairs::awaited`), but for what the operator does meanwhile. Fades are
  looked up by their cue, so one never has two (`Fading::with` joins them). What a voice's triggers have started is as late as the voice until that is shifted (`Late`): never bring it to its time by itself.
  Where the engine moves a voice's gain, pan, speed or sends, `runner/ways.rs` notes the way, as the engine does not
  tell it: a new command that moves one has to go there as well. Places in files are told (`Offset`), and up to 0.15 s
  apart corrected by speed. Tested in `tests/mirror/repair.rs`.
  `runner/drift.rs` (pure logic) says how much faster or slower each voice is read, at most `MAX_CORRECTION`, and learns from all of them how the
  two sound cards differ, so that the next voice is right from its first frame; `runner/follow.rs` has the engine do it, shifts a voice that is
  more than 50 ms off (`Controller::shift`: one crossfade, no other effect), and brings timers, fades and stopwatches along. It ends by itself
  without reports and with `hold_messages(false)`. In the engine a correction lies beside the rate: whatever goes by the rate (remaining time, near end) goes on
  by that alone, and once it is over every frame is that of the file again (`Voice::settle`). Positions are told with the
  engine's count of frames (`Event::Position::at`), of which `runner/clock.rs` makes the time; what each output adds until it is heard is
  `AudioOutput::latency`. `Runner::set_stretchers` limits the stretchers, so that both computers have as many; who gets one is told
  (`Choice::Stretches`). `tests/mirror/drift.rs` measures the sound of two computers with clocks of their own: run it (also the ignored one) after
  changes to any of this.
  `Redundancy` (`crates/jq-backend/src/redundancy.rs`) belongs to the show thread's loop and has the link: `poll` before the runner's
  tick, `tell` after it. Who leads is `course.rs` (the higher number of takeovers wins), which version of a show is newer
  `versions.rs`; both know neither link nor show. A show goes over only packed by a thread of its own (`packer.rs`) and in one
  queue with the commands (`lead.rs`), as a GO after an edit needs the edit; never serialize or hash one on the show thread.
  A computer that does not lead does nothing by itself: each `Request` is decided in `gate.rs`, without a catch-all, so a
  new one has to be sorted in there. Closing the show there turns redundancy off (`leave_with_show`). The backup's show is a copy in the program's own folder (`Session::is_copy`,
  `ShowFile::media_at` says where its media files are), which is no show of this computer: not in the recent ones, not opened at the
  next start. If this computer has a file of the show itself (`KnownShow::original`), it goes on in that one as soon as it leads
  (`Session::go_on_as_own`), unsaved. What both share of the settings is `SharedSettings`; it lies over the backup's own and is never written to its
  file, but beside the copy for a start without the primary. No version of a show is lost: one that gives way is kept beside
  it (`ShowFile::keep_version`), else among the copies, else in memory until it can be written (`old.rs`).
  What a computer knows of the shows (`known.rs`, `redundancy.json`) is written after each edit: only so many shows and versions are
  remembered, a `KnownShow` is copied only if it changes, and forgetting one costs at worst a question. `Message::is_sane` refuses
  numbers of versions and takeovers nobody can have come to: a new one in a `Message` belongs there.
  The show's media files are `redundancy/media.rs`: the leading side lists them with their hashes (`media/stock.rs`), the backup
  brings the folder its user has confirmed to that (`media/keeper.rs`; before that, `media/folder.rs` only looks). All reading and
  writing is done on threads of these, never on the show thread, which only has the link and says whether a file is in use
  (`Wish`, `Order`). Nothing of the user's is deleted or written over: what differs is moved into a folder of its own, once the right
  one is there and checked. Where a stored path leads is always asked of `MediaPlace::resolve` (`jq-show`), never of
  `paths::resolve`: a path from the other computer must not lead out of the media folder.
  All that is written, moved or removed goes through `media/writes.rs`, which refuses whatever is not really in the media folder, links
  included. What this computer has of the show outside it is only read: the keeper uses it if it holds the same as the primary's, else
  the primary's comes into `jq-player-outside`, which the show names once this computer goes on in its own file. Of a version
  taken from the backup (`Session::take_version`), paths this computer's own did not have are not looked up here
  (`KnownShow::apart`) until the user picks the file, and never given out. A show with new files waits for them for a
  moment (`Redundancy::hold`), but never holds up what was done after it: a new ordered `Message` has to let it go. The key is only in
  `redundancy.json`, never in a state, log or error.
  How well the two follow is `redundancy/reports.rs`: `Message::Begin` carries all that runs, and so does a report four times a second
  (`Link::report`, the latest wins, never while something is still to be told); what the backup cannot do or loses track of leads to a report
  at once or to `Follows` again, which is always answered with the show as it is, if need be, and all that runs. What a computer tells of itself with each
  heartbeat is `Beat` (`pulse.rs`), read by the link's threads also while the show thread stands still: whatever has the show thread wait for
  long holds a `jq_audio::this_thread_waits()`, or it counts as hanging. What counts as a failure, how long it has to last and what each `TakeoverMode`
  makes of it is `alarm.rs`, pure rules with the tables as tests: never take over by itself on a mere lost link. What both have room for (reverbs,
  stretchers) is agreed in `limits.rs` and kept until the pair is given up. One that was taken
  over from joins as the backup by itself as soon as the two are connected (`Phase::StoodDown` is only the way there), without
  giving up what was edited only there. Changing places (`Join`) is
  a message that may be lost: `Redundancy::take_turns` has the two meet again whatever each believes. `redundancy/tests.rs` runs two show threads over the simulated network,
  with the output device `@silent`, which never exists: new behaviour of the two belongs there; what they cannot have (sound, a pilot tone, a slow machine) is
  pretended (`pulse::Pretended`), and `tests/anything.rs` does anything in any order (run the ignored long one after larger changes).
  **Pilot tone**: the output's callback plays `ToneOut` (`output/pilot.rs` in jq-audio) in place of whatever is on its channel, only as
  long as the show thread gives signs (`AudioOutput::give_sign`, after the other computer's news were read, so one that was taken over
  from while it hung stays silent). The other one's comes in through `Captures::listen` to an `Ear` (`pilot.rs`; `pilot/detector.rs`
  is tested with synthetic signals: run the ignored tests, which count false ones, after changes). When it is sent and what a
  missing one means is `redundancy/tone.rs`: it is gone only if the other computer said that it sends (`Beat::sends`), so whatever
  silences it on purpose is a `Silence`. Only the computer in control sends one, only the backup
  listens; how the backup does the primary knows from the network alone. In tests `sinks::plug_in` makes an output whose callback plays into the test, and
  `FakeInputs::feed` is what comes in.
  In the program it is `crates/jq-app/src/redundancy/`: the indicator in the header, left of the audio device, and on the start
  screen, with its popover (`status.rs`, `Overview::of` is what it says and offers; "Take over", the question that waits, the unsent
  messages and the settings are in the popover), the questions (`matter.rs`), the unsent messages (`unsent.rs`) and all words for
  the typed kinds (`texts.rs`, matches without a catch-all). Panel windows show none. No key presses "Take over". A question is a `Matter`, the most urgent first, one at a time; it comes and goes with the backend's state,
  takes no click for the first `GUARD` and no key of the show, and on a computer in control it never comes up by itself in show mode or
  while something runs (the popover has a button then). `Store::operated` says whether this computer is in control: without it the show is
  in show mode (`ShowModel::guided`), so all that is edited is locked by `Store::locked`; a new live control asks `operated` itself.
  GO, the ALL buttons and the soundboard only look disabled: the press is sent and refused, which lights up the indicator. The settings
  (`dialogs/settings/redundancy_tab.rs`) are part of the dialog's draft but go by `Call::Set`, and the computer's name by `Call::Rename`, both on
  "Apply"; pairing and search act at once. The states for tests are in `redundancy/fixtures.rs`.

- **OSC in** (`incoming` in `crates/jq-core/src/osc.rs`): a new or changed address also goes into the README's table and
  `OSC_COMMANDS` (Settings › OSC, jq-app's `dialogs/settings/ports.rs`). What the program has sent itself is not
  taken (`is_own`, by the ports of `OwnSocket`): cues play cues by triggers and cue types, never by OSC to ourselves.

- **MIDI ports** are each watched on the thread of the port (`crates/jq-backend/src/midi_port.rs`), which tells of a device that went and
  connects it again when it is back; the show thread never looks for ports itself.

- **Default keys** (`crates/jq-core/src/keys.rs`): one added after a release goes into `added_default_keys` in a new round
  (`KEYS_ROUND`), so machines with settings get it only where the key is free. The README lists them.

- **Command line** (`crates/jq-core/src/command/`; the panel is jq-app's `panels/commands/`): a line is who, verb,
  property, value, options (`cue 1 thru 5 live volume by -3 and pan -10 over 2`; README, "Command line"). The commands are
  one table (`FORMS` in `grammar.rs`), read by parsing, suggestions and help alike, each standing for an OSC address (a
  new one gets a form there and a text `command.about.{key}`) or, where OSC has none, an `Act` that becomes an `Edit`,
  which `Session::command_edit` does with the same `EditOp`s as the UI (what only the UI can do, `Edit::Ui`, and `help` are
  the panel's: `panels/commands/own.rs`). `set`, `add` and `remove` write the show and never only play, `live` never writes
  it; the flag and arming have verbs of their own (`flag`, `armed`) and are no properties of `set`. Toggling several cues makes them
  alike everywhere (keys, menus, OSC, commands): off if all are on, otherwise on. One line is one
  undo step, all or nothing. A cue's settings are `Field`s in `setting.rs`: `access` in `setting/access.rs` is the one
  reader and writer of each (`bus` and effects are two things: what a cue has, and what a volume or effect cue
  fades; `Takers` decides between them in one line); a new setting of a cue gets a `Field`, a row in `FIELDS` and a name
  `command.field.{name}`, a new kind of value its spelling in `value.rs`. `Command::check` says what a line does at the moment; the panel shows
  it, the show thread (`Session::command`) checks again and does it. What a wrong line was probably meant to be is
  `fix.rs`: only lines that parse, and only offered, never done. Its words are not translated, its problems are typed
  (`Problem`) and worded in the panel's `text.rs`.

## Commands

- `cargo run` (the program), `cargo test --workspace`, `cargo clippy --workspace --all-targets` (without
  `--workspace` they leave out `xtask`), `cargo fmt`, rustdoc as CI runs it (`RUSTDOCFLAGS="-D warnings" cargo doc
  --workspace --no-deps --document-private-items`), `cargo coverage` (alias in `.cargo/config.toml`
  for `cargo llvm-cov`; once: `cargo install cargo-llvm-cov`, `rustup component add llvm-tools-preview`;
  report in `target/llvm-cov/html/`)
- `cargo run -p jq-backend --example computer -- <folder>`: the program without its window, operated by lines of JSON, to try
  two of them as real processes (redundancy).
- Remote page: `cd remote && npm run lint` (ESLint; `lint:fix` fixes), `npm run format` (Prettier, check only;
  `format:fix` writes and also sorts Tailwind classes), `npm run check` (types), `npm test` (Vitest),
  `npm run dev` (dev server for a development build of the program), `npm run build` (into `remote/dist`),
  `npm run coverage` (report in `remote/coverage/`). Tests run in jsdom against a fake backend
  (`remote/src/test/backend.ts`: records every `invoke`, `backend.on` answers commands, `backend.show`/`state`/`emit`
  send events); `test/fixtures.ts` builds cues and views, `loadShow` puts a show into the store, `asControl` makes
  the device one that operates, `renderUi` mounts a component inside the tooltip provider. Mark class strings
  outside `class=` with the `tw` tag from `remote/src/lib/ui.ts`.
- Linux needs `libasound2-dev` (cpal/midir: `jq-audio`, `jq-midi`, `jq-app`) and `libxkbcommon-x11-dev`,
  `libfontconfig-dev` and `libwayland-dev` for `jq-app` (GPUI); `jq-engine`, `jq-media`, `jq-show`, `jq-core`
  build without them but need clang and a C++ compiler (Signalsmith Stretch in `jq-stretch`, via bindgen) and CMake (libopus, built
  by `opusic-sys` for `jq-media`; on Windows as well, on the `PATH`, e.g. the one in the VS Build Tools).
- On Linux the audio hosts PipeWire, JACK and PulseAudio are additionally built in; for that
  `libjack-jackd2-dev`, `libpipewire-0.3-dev` and clang. ASIO (Windows) is the feature `asio`
  (ASIO SDK in `CPAL_ASIO_DIR`, LLVM). cpal picks the default host (Linux: PipeWire, PulseAudio,
  otherwise ALSA). PulseAudio is not offered next to PipeWire (cpal sets a fixed
  surround channel layout, `aux` sinks then mix everything down to 1/2).
