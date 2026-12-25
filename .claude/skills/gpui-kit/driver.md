# Driving the running program (gpui-kit's driver)

`gpui_kit::driver` (gpui-kit 1.0) drives jq-app's real windows from a script: clicks, keys, typed text and queries of
the accessibility tree, in-process, without moving the system pointer. Use it to check a change in the real program
(focus, menus, dialogs, keys, what a control is named and holds) where a headless test can't reach. Its elements are
found as `gpui_kit::test` finds them, so a driver `click` sends what `TestWindowExt::click` sends.

## Build and start

The feature is off in every normal build; switch it on from the command line, into a target folder of its own (it also
turns on GPUI's `test-support`, which would otherwise rebuild the ordinary dev build; the first build takes ~3 min):

```sh
cargo build -p jq-app --features gpui-kit/driver --target-dir target/driver
```

It starts only in a debug build with `GPUI_KIT_DRIVER` set (`stdin`, or `socket:<path>` for a Unix socket), at the first
`gpui_kit::open_window`, which every window of jq-app goes through, so the program needs no change:

```sh
S=/tmp/…/scratchpad
XDG_CONFIG_HOME=$S/profile/config XDG_CACHE_HOME=$S/profile/cache \
GPUI_KIT_DRIVER=socket:$S/drv.sock GPUI_KIT_DRIVER_SIZE=1280x800 \
  target/driver/debug/jq-player &
```

- Without the two `XDG_` folders it runs with the user's own settings, last show, layout and panel windows, and what
  it does is real: GO plays through the real outputs, edits reach the autosave. A fresh profile starts at the welcome
  screen and writes nothing until something is saved.
- No other copy may run: a second start hands its command line to the running one and ends (`single_instance.rs`).
  Don't move `XDG_RUNTIME_DIR` to get around that; PipeWire and Wayland live there.
- `GPUI_KIT_DRIVER_SIZE` fixes the size of every window it opens.

## Protocol

One command per line, one line of JSON back (`{"ok":true,…}` or `{"ok":false,"error":"…"}`). A client for the socket:

```python
import socket, sys
s = socket.socket(socket.AF_UNIX); s.connect(sys.argv[1]); f = s.makefile('rw')
for line in sys.argv[2:]:
    f.write(line + "\n"); f.flush(); print(f.readline().strip())
```

Run it with `python3 -I drive.py $S/drv.sock "click label:App-Menü" "wait 300" "find role:menuitem"`.

Checked with jq-app:

| Command | What it does |
| --- | --- |
| `windows` | the open windows (`id`, size, which is the `target`); the main window comes first |
| `target <id>` | the window later commands go to (e.g. a panel window) |
| `find <selector>` | matching elements: `role`, `label`, `value` (a text field's text), `bounds`, `visible`, `focused`, `disabled`, `path` (element ids from the window down) |
| `click <target>` | a click at the element's middle (or `x y`) |
| `key <keystroke>…` | key presses, GPUI's names: `space`, `escape`, `enter`, `ctrl-z`, … |
| `type <text>` | text into the focused field (umlauts too; `\n` presses Enter) |
| `wait <ms>` | lets the program run (animations, the show thread's answer) |
| `quit` | ends the program |

Also there, not tried here: `move`, `down`/`up`, `drag`, `scroll`, `frame`, `resize`, `appearance light|dark`,
`foreground`, `record start|stop`, `screenshot` (below).

Selectors are `id:<element id>`, `label:<accessible name>` and `role:<role>` (lower case: `button`, `menuitem`,
`dialog`, `textinput`). A label must match whole and is in the program's language (the settings' `auto` follows the
system), e.g. `label:App-Menü`; quote one with spaces: `'label:Cue 0.1 stoppen'`. A soundboard button is named by its
title, duration and key (`'label:Hahn, 3,0 s, 1'`). An element without an accessible name can't be found by label,
which is also a quick check that a control has one.

State is read through `find`: after `key space` (GO), `find role:button` lists the running cue's controls
(`Cue 0.1 stoppen`, …); a text field's `value` is its text.

## Limits

- **No screenshots or recordings on Linux:** `screenshot` answers `render_to_image not implemented for this platform`
  (GPUI 0.3.0's WGPU renderer has no readback; only the Windows backend has one). For a picture, start the program on
  X11 (`env -u WAYLAND_DISPLAY …`), find its window (`xwininfo -root -tree | grep "jQ Player"`) and take it with
  `xwd -id <window> -out shot.xwd && convert xwd:shot.xwd shot.png`.
- **Keys carry no physical key:** the driver dispatches keystrokes as a headless test does, outside the backends'
  `PhysicalKeyScope` (`vendor/README.md`), so `physical_key` is `None` and `keys/chord.rs` matches bindings and hotkeys by
  GPUI's key name. Space, Escape, letters and the like work; the numpad's keys can't be told from the top row's, nor
  Numpad Enter from Enter, nor a chord that depends on the keyboard layout. Test those with `physical(..)` presses in
  the unit tests in `keys/tests.rs`.
- Debug builds only; a release build ignores `GPUI_KIT_DRIVER`.
