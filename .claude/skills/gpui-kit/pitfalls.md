# Pitfalls (met in jq-app or verified in the 0.13.0 sources)

## Elements and styling

- **Hover needs identity and a style.** GPUI updates an element's hover state only while it has an `.id()` and a
  `.hover(..)` style or hover listener. An element that drops its hover style (e.g. the chosen toggle) keeps a stale
  hover. Either always register the hover style (gpui-component's Button does) or keep the hovered item in state via
  `.on_hover` (as `widgets::toggle_group` does).
- **Group hover and text colour.** `group_hover` on a child works for paint-time styles; a gpui-component `Icon` takes
  its colour while laid out, so a colour that must follow a group hover goes on a wrapper with its own `.id()`
  (`icon_button`), or the glyph is drawn only while a keyed hover state says so (`window_controls`).
- **`Button` and the pressed foreground.** `ButtonCustomVariant` has `hover_foreground` but no active foreground:
  while pressed the text falls back to `foreground`.
- **Button lays out a row with a gap** (`gap_2`, `items_center`, `line_height(1.25)`); give it one child for exact
  web spacing, and `.h_auto().p_0()` before your own geometry.
- **Clipping is rectangular.** `overflow_hidden` clips to the box, not its rounded corners: children touching a rounded
  edge round themselves (toggle group highlight).
- **Font weights.** Register static weight files (`jQSans-SemiBold.ttf`, ...): GPUI shapes a variable font with its
  default advances. Hinted TrueType renders some sizes a pixel taller than the browser: bundle unhinted fonts.
- **Font fallback.** A character the font lacks comes from the system's fonts (cosmic-text's list on Linux, DirectWrite's
  on Windows), so it looks different per machine; GPUI's `font_fallbacks` don't reach bundled fonts on Windows. Hence
  jQ Sans has the symbols baked in: a missing one goes into `RANGES` in `fonts/build.py`, not into a fallback list.
- **Text size vs line height.** `text_size` doesn't set a line height; Tailwind's `text-sm` is 14/20 px →
  `StyleExt::text(text::SM)`. Arbitrary sizes (`text-[13px]`) keep the inherited line height.
- **rem.** GPUI's `p_4()`, `text_sm()`, `rounded_md()` etc. are rem-based and the component Root sets the rem from
  `theme.font_size`: changing `font_size` rescales every component. jq-app uses px via `space()`, so keep 16 px.
- **Overlays don't inherit your root's styles.** Root's dialog/sheet/notification layers are siblings of the app view;
  they take font and colours from the theme (`theme.font_family`, `foreground`), not from the main view's div.

- **`v_virtual_list` items get the list's width as available space, not as their width**: an item without `w_full()`
  shrinks to its content (its first frame also measures at min-content). Give each row `.w_full()`.
- A row can't draw into the row below it (the next one paints over it); draw a connector from the lower row upwards
  (the cue list's chain arrows). The list clips to its bounds (`with_content_mask`).
- **What reaches past its box is covered by the next sibling** (siblings paint in order; no z-index). CSS draws an
  outline above them; here `widgets::layered` paints it in a scene layer (`Window::paint_layer`), which a layer
  around the siblings (a button group) draws above all of them, still clipped by the content mask. `deferred` would
  drop the mask, and its priority is global, so it would go beneath the dialog or popover it is in. One layer's
  primitives draw by kind (quads, paths, text), not in paint order: only for boxes that meet at their edges.
- `ScrollWheelEvent` is deprecated in GPUI (gpui 0.3.0): `ScrollEvent`. To take the wheel before a scrolling child,
  register `window.on_mouse_event(|e: &ScrollEvent, phase, ..| ..)` from an absolute `canvas`'s paint, act on
  `DispatchPhase::Capture` within its bounds and `cx.stop_propagation()`.
- **`overflow_y_scroll` needs `.restrict_scroll_to_axis()`** (`overflow_x_scroll` too, unless the wheel is meant to
  scroll it): without it GPUI turns a scroll along the other axis into one along the area's own.
- **`window.request_animation_frame()` and `window.current_view()` only while rendering** (render, prepaint, paint).
  In an event listener they panic, and the whole app dies. There, `cx.notify()` and let the render ask for the frames.

## Macros and imports

- **GPUI derives name `gpui::...`** (`#[derive(IntoElement)]`, `Action`, `Render`...). gpui-kit renames the crate;
  `use gpui_kit::*` brings a hidden `gpui` alias, but named imports don't. Fix once per crate:
  `extern crate gpui_kit as gpui;` at the crate root (the alias gpui-kit's own `lib.rs` recommends). For actions use
  `gpui_kit::actions!` (gpui-kit's own macro).
- `use gpui_kit::*` in a test module also imports GPUI's `test` macro and shadows `#[test]`: import types explicitly.
- `TestSupportExt` (`.test_support()`) is available without `test-support` and is a no-op there; with it, call it
  before `.track_focus(..)`, else `focused()` panics with "binding missed". In test builds it wraps the element
  (`Observed<Stateful<Div>>`): a function returning `Stateful<Div>` can't call it; call it last and return
  `impl IntoElement`, or give a builder that callers style further (a grid cell) an absolute `size_full` child with
  the id to find it by (`panels/cues/grid.rs`).
- A function returning `impl Fn(..)` (a click handler) that takes a reference captures that lifetime under edition
  2024: write `-> impl Fn(&ClickEvent, &mut Window, &mut App) + use<>` once it clones what it needs.

## Entities

- **No entity may be updated while it is already being updated.** `entity.update(..)` on an entity whose update is
  still on the stack panics ("cannot update … while it is already being updated"). It happens on the UI thread inside
  the platform's event loop, so the panic can't unwind and the whole app dies (a segfault on Linux), sound included.
  The usual way in is a callback that runs *at once* inside another update and reaches back:
  ```rust
  // WRONG: `when_shown` runs `settle` at once when the view is there already (and `store.fail` + `settle` on a
  // refusal), i.e. inside the outer update of `menu`, and `settle` updates `menu` again.
  cx.spawn(async move |this, cx| {
      let answer = answer.await;
      this.update(cx, |menu, cx| menu.store.update(cx, |store, cx| store.when_shown(rev, settle_menu, cx)))
  });
  // RIGHT: clone the store before the spawn and update it outside any update of the view; the callback then
  // updates the view through its weak handle while only the store is being updated.
  let store = self.store.clone();
  cx.spawn(async move |this, cx| {
      let answer = answer.await;
      store.update(cx, |store, cx| store.when_shown(rev, move |_, cx| { let _ = this.update(cx, settle); }, cx));
  });
  ```
  What runs at once and what is deferred:
  - At once: closures you call yourself, `Store::when_shown` (when the revision has arrived), `Store::set_show`'s
    waiting callbacks, menu item handlers (inside the `Menu` entity's update: a handler must not update that menu),
    `focus_handle.dispatch_action` (below).
  - Deferred, so safe to reach back from: `cx.notify()` → observers, `cx.emit` → subscribers, `window.defer`,
    `window.dispatch_action`, `cx.spawn`.
  - A listener made with `cx.listener` runs inside its view's update: from there, call the view's methods directly,
    never `this_handle.update(..)`. A plain closure (`move |_, window, cx|`) is outside every update.
  When in doubt, don't nest: finish one update, then start the next. Test the refusal path too (a refused request settles at once):
  `header/audio_menu.rs` `a_refused_host_change_settles_the_menu` is the template.

## Keys and focus

- **Bindings beat listeners.** A matching key binding consumes the key before any `on_key_down`/`capture_key_down`
  runs (e.g. `Popover`'s trigger binds `space`; `PopupMenu`/`List`/`Dialog` bind `escape`, arrows, `enter`).
- **Enter/Space click a focused element** on key-up (GPUI `div.rs`): a Tab-focused button would also fire while GO
  is handled in bubble phase. Handle GO in capture and `window.prevent_default()`.
- **Hidden focused element = dead shortcuts.** When the focused element stops rendering, keys dispatch from the root
  node only; register `cx.on_focus_lost` on the main view and refocus.
- **Keys on a dialog's box die once the focus leaves it.** Key listeners and key contexts only hear keys when the
  focused element is at or inside them: a handler on an ancestor of the focus, never on a sibling or a parent's other
  branch. The dialog host's own focus (`DialogHost`'s container) sits *around* the box, and it takes a press that no
  control takes, a `window.blur` and a focused control that went away (`fallback_focus`). So a dialog with
  `on_key_down`/`key_context` on its `dialog_box` (Ctrl+F in the settings, arrows in the library) went deaf after a
  click on a blank spot or after Enter left a field; a click on a button kept working because the button took the
  focus. A dialog that listens on its box tracks a focus of its own there and returns it from
  `DialogView::own_focus` (`.track_focus(&self.focus)` on the box); the host then gives it that focus instead. To
  leave a field inside such a dialog, `window.focus(&self.focus, cx)`, not `window.blur(cx)`. Test it through a real
  `DialogHost` (click a blank spot, then press the key), not with the dialog as the window's root, where an unfocused
  window dispatches to the root and hides the bug.
- **The test platform types a newline for Enter.** `simulate_keystrokes("enter")` (and `dispatch_keystroke`) adds the
  key character `\n` (`Keystroke::with_simulated_ime`); a single-line input lets Enter propagate, so the newline goes
  to the input handler and replaces a selection with nothing. Windows sends no character for Enter. To press Enter
  over selected text in a test, `window.dispatch_event(PlatformInput::KeyDown(..))` with the parsed keystroke.
- **Raw `on_key_down` gets repeats** (`e.is_held`): GO only once per press. Interceptors (`cx.intercept_keystrokes`)
  don't know `is_held`.
- **gpui-component's overlays bind Space and Esc**: `Popover` (context "Popover") binds `space`/`escape`,
  "PopoverContent" and `PopupMenu` bind `escape`, so with a dropdown menu open (or its trigger focused) GO and panic
  never reach the root's capture listener. `keys::bind_overlay_keys` adds `NoAction` bindings for them in those
  contexts after `gpui_kit::init` (they outrank the components'); the window then closes a menu on Esc itself where
  the settings say so (`window.dispatch_action(Box::new(gpui_kit::base::actions::Cancel), cx)`).
- `InputState`'s `Escape` action propagates; Enter is `InputEvent::PressEnter`, focus changes `Focus`/`Blur`
  (subscribe with `cx.subscribe_in(&state, window, ..)`). `window.blur(cx)` leaves a field; the root's
  `on_focus_lost` takes the focus back (in a dialog: see "Keys on a dialog's box" above). Events reach a
  subscription only after the dispatch that emitted them: the key's own handling (and text input) is done by then.
- `KeyBinding::new` panics on an unparsable key string or context; `KeyBinding::load` is the fallible one.
- `focus_handle.dispatch_action` runs immediately: don't call it from a `cx.listener` of the entity that handles it
  (double borrow panic); use a plain closure or `window.dispatch_action` (deferred).

## Windows and platforms

- **`start_window_move` does nothing on Windows**; mark the draggable area `.window_control_area(WindowControlArea::Drag)`
  (and caption buttons `Min`/`Max`/`Close`) like gpui-component's `TitleBar`, and `.occlude()` every control inside
  the drag area: Windows takes the first control area under the pointer in paint order, the parent's `Drag`.
- On macOS a title-bar double click should call `window.titlebar_double_click()` (honours the system setting).
- The test platform's `start_window_move` is `unimplemented!()`: don't trigger a window move in tests.

## Tests

- **Resizing a test window**: `window.resize(..)` inside `update_window` does not change the layout's viewport; use
  `cx.simulate_window_resize(handle.into(), size)` and render two frames when a view measures its own width.
- Laid-out sizes are not rounded (`152.5px`): compare flexible widths with a tolerance.

- **No text widths** in the default test platform: text has no width, so layouts can't be checked for text-driven
  sizes; check structure and fixed geometry.
- `WindowHandle::update` borrows the root view: use `cx.update_window(handle.into(), ..)` to render frames.
- Query after `window.render_frame(cx)`; re-query after every interaction (snapshots are immutable).
- GPUI `with_animation` runs on wall-clock time: `advance_clock` doesn't finish it. Base motion (`transition`) and
  executor timers do follow the test clock.
- `cx.run_until_parked()` outside `update_window` to let deferred work and spawned tasks run.
- `std::sync::mpsc` replies from the backend: tests hold the receiver; a request whose reply sender is dropped
  resolves to `None`/`Err` without waiting. Take the requests out of the receiver (dropping their reply senders)
  **before** `cx.run_until_parked()`: the test executor runs `Store::request`'s waiting task on its own thread, and a
  reply sender still in the channel blocks it, and the test, forever.
- `line_clamp(n)` alone cuts the last line without an ellipsis (it only wraps and clips): add `.text_ellipsis()` for
  Tailwind's `line-clamp-n` (the text element then truncates the n-th line with "…" given a definite width).
- `Input` paints its background before the caller's style: `.bg(..)`, `.px(..)` on the `Input` override it (its default
  fill is the theme's `input` at 30 %, not the web UI's `bg-background`).
- A `ScrollDelta::Lines` notch is multiplied by the line height of the scrolling element; to control the step (or
  animate it) take `ScrollEvent` in capture phase from a canvas and `stop_propagation`. Smooth scrolling = a position
  eased over time and applied to the scroll handle each frame (`window.request_animation_frame()` while it runs); see
  `panels/cues/glide.rs`. Detect the user moving the list meanwhile by comparing with what was last applied.

## Lifetimes

- Dropping a `Task` cancels it; `cx.spawn(..);` as a bare statement cancels immediately. Store or `.detach()`.
- Dropping a `Subscription` unsubscribes. Keep them in a field; `.detach()` only when the subscriber outlives nothing.
- Never keep `&mut Window`/`&mut App`/`&mut Context`; keep `Entity`, `WeakEntity`, `FocusHandle`, window handles.
- `window.request_animation_frame()` must be called while a view renders (it captures the current view).
- Changing a locale or other global read in `render` needs `cx.refresh_windows()` (and a notify for cached views).
  What a field keeps from when it was made is not read again: set placeholders and names while drawing
  (`widgets::show_placeholder`, the fields' `set_name`); `i18n::testing::follows_the_language` checks a view.
