# Patched crates

Copies of published crates with a small fix, wired in through `[patch.crates-io]` in the root
`Cargo.toml`. Each is the crate exactly as published (only the top-level entries it keeps) plus the change listed
here (marked `jq-player patch` in the source), recorded as a diff in `patches/<crate>.diff`. `scripts/vendor-patches.mjs`
keeps the two in step (the release comes from cargo's cache or crates.io; line endings are ignored):

- After changing a patch: `node scripts/vendor-patches.mjs` records the diffs again; describe the change below.
- `node scripts/vendor-patches.mjs --check` fails when a copy is not its release plus its diff (CI runs it).
- To move to another release: `node scripts/vendor-patches.mjs upgrade <crate> <version>` replaces the copy and
  applies the diff, leaving `.rej` files for hunks that no longer fit. Carry those over by hand (or drop a patch
  upstream now has), delete the `.rej` files, record the diff, update the version here and build; the other
  GPUI crates and `gpui-kit` must agree with the new version in `Cargo.lock`.

## cpal 0.18.2 (Apache-2.0, audio devices; used by `crates/jq-audio`)

Kept: the manifest, licence, README (the crate's docs include it), `build.rs` and `src`. Only the PipeWire host is
changed (`src/host/pipewire/`), so nothing on Windows:

- `device.rs`: no stream gets the `node.group` that cpal gives to all of them. The nodes of a group have one driver, so
  opening or closing an input or a second output (for previews) on another device than the output's gave the output
  another clock, and it was silent for a buffer each time (22 ms at 1024 frames). The live inputs correct the drift
  between the devices themselves.
- `device.rs`, `utils.rs`: sources of the class `Audio/Source/Virtual`, as effects programs make them, are listed.
- `device.rs`, `stream.rs`: an output with a fixed buffer size forces it (`node.force-quantum`) for its first second, and has
  PipeWire look at it twice more in that time, as it may take the card's size for the wanted one at first. A card in
  the "Pro Audio" profile otherwise keeps the size of the program that came first until nothing runs on it any more.
- `device.rs`: a node that has only `audio.position` and no `audio.channels`, as many virtual ones, has the channels it names,
  not 2.

## gpui 0.3.0 (Apache-2.0, GPUI itself; used by `crates/jq-app`)

Kept: the manifest, licence, README (the crate's docs include it), `build.rs` with its `resources` and `src`;
the published docs, examples, benches, tests and test fonts are left out (`vendor/` is not part of the workspace, so
its own tests are not built).

An element can be painted scaled (CSS `scale`, uniform), for shadcn's `zoom-in-95`/`zoom-out-95` on menus, popovers
and dialogs (`crates/jq-app/src/widgets/reveal.rs`): `Style::scale` and `Style::transform_origin` (fractions of the
element's size, its middle by default; `Styled::scale`, `Styled::transform_origin`), applied by `Div` around all it
paints, as its opacity is (`src/elements/div.rs`). `Window::with_element_scale` pushes an `ElementTransform` (in
`src/scene.rs`: a point `p` in device pixels is painted at `p * scale + offset`) onto the scene, which applies it to
every primitive `Scene::insert_primitive` takes (bounds, content masks, corner radii, border widths, shadows' blur;
sprites through their transformation matrix, also each pose of an animated one); a replay inserts primitives as they
were painted. Paths are binned into tiles before they reach the scene, so `Window::paint_path` scales the outline
first (`Path::transformed` in `src/path_builder.rs`). A cached view's key holds the transform as it holds the opacity
(`src/view.rs`). Only painting changes: layout, hitboxes and element bounds stay, so the pointer hits where the
element would be unscaled; glyphs and images are stretched as rasterized; deferred children (popovers) are not
scaled with their parent, as a portal is not on the web; native views are not scaled. A clip set outside the scaled
element is scaled with what it clips, so an element scaled up could reach past it (jq-app only scales down).

Key events tell the physical key (`src/physical_key.rs`, exported from `src/gpui.rs`): `Keystroke::key` names a key by
what it means or by the character the layout gives it, and its modifiers leave out Shift where Shift made the character
(Shift+1 is `!`), so which key was pressed is lost. The backends (below) hold a `PhysicalKeyScope` while they dispatch
a key press or release: the key as the web's `KeyboardEvent.code` (`KeyY`, `Numpad1`, `NumpadEnter`, as Chromium names
them) with every modifier held. A key listener asks `physical_key(&keystroke)`; it answers only for the keystroke being
dispatched, so a keystroke GPUI replays later (after a pending multi-key binding) has none. jq-app matches key bindings
and cue hotkeys by it, as the remote page's `sameChord` does (`crates/jq-app/src/keys/`). A thread-local, not a field:
a field of `Keystroke` or the key events would break their struct literals in gpui-component, gpui-base and gpui-kit,
which would then have to be vendored too. `Keystroke`, the key events and GPUI's binding matching are unchanged.

The keyboard layout's characters (`layout_labels`, in `src/physical_key.rs`): what each key types unshifted on the
layout in use, by the same codes, so jq-app names a key by what is printed on it (`crates/jq-app/src/key_labels.rs`).
A backend that reads the layout itself sets it (`set_layout_labels`); Linux does (below); Windows leaves it empty, as
jq-app asks the system there.

A fill whose edge moves without a redraw (`Window::paint_moving_fill` with a `FillMotion`, in `src/window.rs` and
`src/scene.rs`), for progress bars (`crates/jq-app/src/widgets/bar.rs`), which fill from the left, and level meters
(`crates/jq-app/src/meters/view.rs`), which fill from the bottom (`upward`): redrawing the window at
the display's rate costs far more than presenting it. The scene keeps the fills as it keeps its animated sprites, moves
their edges in `Scene::advance_animations` right before each present and asks for the next one when the fastest edge
has moved a quarter of a device pixel. A fill is one rounded quad with a gradient to transparent across the pixel its edge lies in,
so no shader changes; its number is in the `pad` of the quad's `Background` (`src/color.rs`), which the shaders ignore.

An element can take touch drags itself (`InteractiveElement::touch_drag` in `src/elements/div.rs`), as the web's
`touch-action: none` says: a finger that comes down on it arrives as the mouse instead of scrolling the area around it.
The element's hitbox is noted for the frame (`Window::insert_touch_drag_hitbox` in `src/window.rs`, for an element
without `Interactivity`), and `Window::takes_touch_drag` answers for a position, by the hit test of the last frame, so
what lies in front counts. A backend asks through `PlatformWindow::on_hit_test_touch_claim` (`src/platform.rs`, does
nothing by default); only Windows does (below). jq-app marks every slider, handle, divider, scrollbar and grip.

Or a finger presses an element as it comes down and holds it until it lifts (`InteractiveElement::touch_press`), as the
soundboard's buttons need it; in an area that scrolls, one that moves at once scrolls instead. Which of these an element
wants is its `TouchClaim` (`src/window.rs`; `Window::touch_claim` answers for a position). The first finger arrives as
the mouse; each further one on such an element as a `TouchPressEvent` (`src/gestures.rs`, `PlatformInput::TouchPress` in
`src/interactive.rs`) with an id of its own, which leaves the mouse where it is: the element hears of its start
(`InteractiveElement::on_touch_press`), a listener of the window (`Window::on_mouse_event`) of its end.

A pointer that left the window (`MouseExited`) hovers nothing until it comes back (`Window::pointer_outside` and
`pointer_hit_test` in `src/window.rs`): upstream kept hit-testing at the last position seen inside the window, so the
next frame hovered the element there again, and its tooltip stayed open while the pointer was on another window.

A scroll gesture stays with what it began on (`src/window/scroll_latch.rs`, used by `Window::dispatch_mouse_event` and
`HitboxId::should_handle_scroll`): upstream hit-tests each event anew, so a touchpad's gliding on went over to whatever
area the pointer was moved to. Only hitboxes that were under the pointer at the gesture's beginning may take its later
events (recognized by their visible bounds, as ids are new in each frame), and once the pointer leaves the area that
scrolled last, the rest of the gesture reaches no listener. That area is the first hitbox asked for by the listener that
stopped the event, or the one GPUI's own scrolling has moved (`Window::note_scrolled` in `src/elements/div.rs`), so a
listener for scroll events has to ask `should_handle_scroll` of its own hitbox first. A gesture goes from
`TouchPhase::Started` to `Ended`; without phases (a wheel, Wayland) 200 ms without an event end it.

Two elements with one id are a duplicate accessibility node, which ends a debug build, but only once an accessibility
client is connected (on Windows a touch or the file picker connects one). A window of the test platform therefore has
one from the start (`a11y_init` in `src/platform/test/window.rs`), so every test that draws such elements fails, and
the panic names their id and where they were made (`A11yNodeBuilder::assert_new` in `src/window/a11y.rs`, called in
`src/element.rs`) instead of a hash.

Lines can break anywhere, as with the web's `word-break: break-all` and `line-break: anywhere`, for paths: `Styled::break_all`
(`TextStyle::word_break`, a `WordBreak`, in `src/style.rs`). The wrapping then gets no preferred places to break
(`LineWrapper::preferred_breaks`), so each line ends before the character that no longer fits, which upstream does only
within a word longer than a line; a clamped text with an ellipsis breaks the same way. It is part of the key of the
wrapped lines' cache (`src/text_system/line_layout.rs`). `shape_text` and `truncate_wrapped_line` keep their arguments,
as gpui-base calls the former; the ones that take a `WordBreak` are beside them (`…_with`).

## gpui_platform_windows 0.3.0 (Apache-2.0, GPUI's Windows backend; used by `crates/jq-app`)

`src/direct_manipulation.rs` (`on_pointer_down`) and `src/events.rs` (`WM_POINTERDOWN`): touchscreen
contacts are handed to Direct Manipulation like touchpad ones, so a finger drag pans scroll areas
(with inertia) instead of acting as a mouse drag. Windows sends `DM_POINTERHITTEST`, upstream's only
hook, for touchpad contacts alone; a finger arrives as `WM_POINTERDOWN`. The gesture's position is
the touch point, since the cursor does not follow such a finger.

`src/touch.rs`, `src/events.rs` (`WM_POINTERDOWN`, `WM_POINTERUPDATE`, `WM_POINTERUP`, `WM_POINTERCAPTURECHANGED`,
`handle_mouse_move_msg`) and `src/window.rs` (`WindowsWindowState::touches`, `on_hit_test_touch_claim`): a finger that
comes down on an element that takes touch drags (`gpui`'s `touch_drag`, above) is not handed to Direct Manipulation
but becomes the mouse. Nothing is sent until it has moved 6 px (then the press where it came down and the moves), so a
second finger before that makes a pinch of it, reckoned here; a finger lifted before that is a click, or a right click
when it was held half a second. The contact is answered without `DefWindowProc`, which would make mouse messages of it
as well. A drag the system takes away ends with a move without the button, by which jq-app drops nothing. The fingers of
one gesture go where its first one went. After a press the window is drawn at once, as listeners for the pointer
are in place only from the next drawing on.

A finger on an element that is pressed (`touch_press`) is the mouse's button from the moment it comes down. Where it may
scroll instead (`TouchClaim::PressOrPan`), Direct Manipulation gets it as well and takes it away
(`WM_POINTERCAPTURECHANGED`) when it scrolls; it presses when it has rested for 150 ms (a window timer; Direct
Manipulation then lets go of it) or lifts before. One that comes down while the last scrolling runs on only stops that.
Further fingers do the same by themselves (`Press` in `src/touch.rs`), as `TouchPressEvent`s. Whenever a finger comes
down, presses of fingers Windows no longer knows are ended (`end_lost_presses`), so nothing stays held.

`src/touchpad.rs`, `src/direct_manipulation.rs` (`listen_to_touchpad`, `on_touchpad_report`), `src/events.rs`
(`WM_INPUT`) and two features of `windows` in `Cargo.toml`: a finger laid on the touchpad stops a scroll that glides on.
Direct Manipulation is only handed fingers Windows sends `DM_POINTERHITTEST` for, so one that rests or taps did not
reach it. The precision touchpad's own reports (raw input) tell of each finger by its contact id; one that was not there
in the frame before stops the viewport while it is in inertia. They are listened to only while something scrolls and a
second after, as they come with every touch of the touchpad in any program. The click Windows makes of a tap that
stopped a scroll is kept from the app (`StoppingTap`): the first press within 500 ms of that finger and its release,
unless the touchpad reports its own button as pressed down.

`src/window.rs` (`WindowsDragDropHandler`): files dragged over a window from outside may be dropped only where the
app prevented the default of the drag's move or release (`DispatchEventResult::default_prevented`), as a web page
accepts a drop in `dragover`; the cursor shows a copy there and "no" elsewhere. Upstream reports a copy over the whole
window. The move is dispatched before the drop target helper hears of it, so the helper gets the app's answer. jq-app's
cue list and group dialog prevent it over their lists (`panels/cues/drag.rs`, `FileDrop`). Linux: below.

`src/events.rs` (`handle_mouse_leave_msg`, `handle_mouse_up_msg`): the pointer leaving the window (`WM_MOUSELEAVE`)
is told to the app as `MouseExited`, as the other backends do; upstream sent nothing, so what was hovered stayed
hovered (a tooltip stayed open over another window). Not while the window holds the mouse (a press that went down in
it), and not when the pointer only crossed between the client area and the frame (the title bar's caption area,
`WindowFromPoint` still names the window). A press released outside the window tracks the pointer anew, which posts
the leave at once.

`src/util.rs` (`load_cursor`): `CursorStyle::OpenHand` and `ClosedHand` show the move cursor (`IDC_SIZEALL`)
instead of the arrow. Windows has no grab cursors of its own (browsers bring theirs); jq-app shows them while the
layout is edited (a panel's title, dragging a panel). Linux and macOS have them already.

`src/events.rs` (`handle_cursor_changed`): a new cursor is shown at once. Upstream only keeps it for the next
`WM_SETCURSOR`, which Windows sends when the mouse moves and not at all while a window holds the mouse, i.e. while a
button is down. A cursor that a press brings (jq-app's bus fader pressed beside its cap) was not seen during the drag.

`src/events.rs` (`parse_immutable`): `VK_PAUSE` is named `pause` and `VK_SCROLL` `scrolllock`. Keys without a name
there are named by the character they type, and these type none, so their presses were dropped; jq-app binds them
(`crates/jq-app/src/keys/`).

`src/events.rs` (`physical_key_code`, `handle_keydown_msg`, `handle_keyup_msg`, `handle_syskeyup_msg`): the physical
key of each key message (`gpui`'s `physical_key`, above), from its scan code and extended-key flag (`lparam`), so
Numpad Enter (`VK_RETURN`, extended) is told from Enter and the numpad's keys from the top row's, with the modifiers
held (`current_modifiers`). Input synthesized by virtual key, without a scan code, has none.

`src/window.rs` (`set_window_placement`): a window opened hidden (`show: false`) to be maximized is shown maximized at
once, its normal place kept for restoring. Upstream placed it at its normal size and then maximized it, so it showed
there for a few frames; jq-app opens its main window that way when it was maximized last time
(`crates/jq-app/src/main_window.rs`).

## gpui_platform_linux 0.3.0 (Apache-2.0, GPUI's Linux backend; used by `crates/jq-app` on Linux)

Kept as `gpui_platform_windows` is. Not built on Windows: check it with `cargo check -p gpui_platform_linux --target
x86_64-unknown-linux-gnu` (the C of its dependencies' build scripts needs a compiler for that target, but nothing is
linked; on Windows msys2's gcc does: `CC_x86_64_unknown_linux_gnu`, `CXX_…`, `AR_…`, plus `RUST_FONTCONFIG_DLOPEN=1`
and `FREETYPE2_NO_PKG_CONFIG=1`).

`src/linux/platform.rs` (`physical_key_code`), `src/linux/x11/client.rs` (`KeyPress`, `KeyRelease`) and
`src/linux/wayland/client.rs` (`wl_keyboard` key, and its repeat timer): the physical key of each key press and release
(`gpui`'s `physical_key`, above), from the XKB keycode (the evdev code + 8, on X11 and Wayland alike), with the
modifiers held, which `keystroke_from_xkb` reduces.

`src/linux/x11/property.rs` and `src/linux/x11/client.rs` (`xdnd_read_data`, `SelectionNotify`, `PropertyNotify`,
`handle_dragged_files`, and `INCR` among `window.rs`'s atoms): the list of the files dragged over an X11 window is read
to its end, also one the source sends in parts (`INCR`), and the property is deleted as the protocol asks for. Upstream
reads the first 4096 bytes, so many files or long paths lost some. The list is asked for once per drag, as two transfers
into the one property would mix. A list that arrives after the drag has left is dropped: upstream began the drag again
with it, and nothing ended it.

`src/linux/x11/held_keys.rs` and `src/linux/x11/client.rs` (start-up, `process_x11_events`, `KeyPress`): a key press
says whether it is an automatic repeat (`KeyDownEvent::is_held`), as on Wayland and the other systems; upstream never
does on X11. The server is asked for detectable auto-repeat (a held key repeats as presses without releases), and a
press of a key that is already down is a repeat. The keys are noted as the server sends them, before an input method
takes or delays them, and forgotten when the keyboard focus is lost. jq-app starts a cue only once per press by it
(`crates/jq-app/src/window_base.rs`). Of two keys released at about the same time, `process_x11_events` passes on both
releases: upstream lost the first if they were read together, so the key counted as still down and its next press as a
repeat.

`src/linux/platform.rs` (`publish_layout_labels`), `src/linux/x11/client.rs` (start-up and
`handle_keyboard_layout_change`) and `src/linux/wayland/client.rs` (`handle_keyboard_layout_change`, which also runs
when the keymap arrives): `gpui`'s `layout_labels`, the unshifted character of every key with a physical key code on
the effective layout group, from the XKB state, set before the layout change observers run.

`src/linux/x11/client.rs` (`xdnd_send_status`, `XdndPosition`, `SelectionNotify`), `src/linux/wayland/client.rs`
(`answer_drag`, `wl_data_device` enter and motion) and both `window.rs` (`handle_drag_input`): files dragged over a
window from outside may be dropped (as a copy) only where the app prevented the default of the drag's move, as on
Windows above; elsewhere X11's `XdndStatus` refuses them and Wayland's offer is not accepted, so the drop is
cancelled there. Upstream accepts them everywhere. The answer is given again when the files arrive (X11's
`SelectionNotify`, Wayland's read of the file list), since the app sees the drag only from then on. A drop Wayland
delivers though the offer was refused last (the two crossed) ends as a drag that left (`DragState::handle_drop`):
finishing a refused offer is a protocol error, which would end the program.

`src/linux/x11/window.rs` (`WmSizeHints`): a window's least size is given to the window manager in device pixels.
Upstream passes the logical size, so on a scaled display a window could be made smaller than the app allows.

## symphonia-codec-vorbis 0.6.1 (MPL-2.0, Ogg Vorbis; used by `crates/jq-media` through symphonia)

Kept: the manifest, licence, README and `src`. Surround files played distorted. Upstream has fixed both reasons since 0.6.1:
drop this copy once a release has them.

- `lib.rs`: channels coupled in several steps are taken apart from the last step to the first
  (https://github.com/pdeljanov/Symphonia/pull/604).
- `residue.rs`: the classes read for one channel do not run on into those of the next
  (https://github.com/pdeljanov/Symphonia/pull/592, without its part for more than 8 channels).
- `residue.rs`: a pair of channels that does not begin with the first one is not taken for another, or beyond the last
  (https://github.com/pdeljanov/Symphonia/pull/685, open).
