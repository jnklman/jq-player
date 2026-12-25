# Patterns (gpui-kit 1.0.0, gpui 0.3.0)

Snippets use the names as they exist in 0.13.0 (jq-app's code using them builds with 1.0.0); ones marked *(unverified)* were not compiled.

## App setup

```rust
extern crate gpui_kit as gpui; // crate root: lets GPUI derives (`#[derive(IntoElement)]`) resolve `gpui::...`

gpui_kit::application().with_assets(assets::Assets).run(move |cx: &mut App| {
    gpui_kit::init(cx);                 // component + base; registers their key bindings
    theme::load_fonts(cx);              // cx.text_system().add_fonts(..) before any text is measured
    theme::style_components(cx);        // Theme::change(Dark) then Theme::update(..)
    // cx.bind_keys([...]) here, after init (later bindings win at equal context depth)
    let opened = gpui_kit::open_window(options, cx, |window, cx| cx.new(|cx| Main::new(window, cx)));
    cx.spawn(async move |cx| {
        if let Err(error) = opened.await {
            eprintln!("could not open the window: {error:#}");
            cx.update(|cx| cx.quit());
        }
    })
    .detach();
});
```

- `open_window` is asynchronous: it returns a `Task<Result<(AnyWindowHandle, Entity<V>)>>` (the window opens on a
  later turn of the loop; dropping the task cancels it), takes a `'static` builder (move what it needs in, no
  borrowed locals) and wraps `V` in `gpui_kit::base::Root`; the component layer's
  Root plugin sets the window's rem size from `theme.font_size`, and the surface's font, background and text colour
  from the theme.
- Assets: an `AssetSource` that serves the app's own paths and falls through to `gpui_kit::assets::Assets` (see
  `assets.rs`). Icons implement `component::IconNamed` (`fn path(self) -> SharedString`).
- Window without system decorations: `WindowDecorations::Client`, `titlebar.appears_transparent = true`,
  `app_owns_titlebar_drag = true`; gpui-component draws the frame (shadow, resize edges, `theme.window_radius`).
- In tests, `TestAppContext::add_window` stays synchronous. To go through `open_window` itself (as `root/tests.rs`
  does), `cx.run_until_parked()` and then poll the task once with a no-op waker; `block_test` needs GPUI's own
  test-support feature, which gpui-kit's does not turn on.
- Closing: the app owns it. `window.on_window_should_close(cx, |window, cx| -> bool)` guards the platform close (do
  it in the `open_window` builder); `cx.on_window_closed(|cx, window_id| ...)` (keep the `Subscription`) to quit when
  the last window closed.

## Theming

```rust
use gpui_kit::component::{Theme, ThemeMode};
Theme::change(ThemeMode::Dark, None, cx);     // loads the dark theme: must come before colour edits
Theme::update(cx, |theme| {                   // keeps colors/tokens/base projection in step, refreshes windows
    theme.colors.primary = rgb(color::PRIMARY).into();
    theme.font_family = font::SANS.into();    // after load_fonts; family name inside the font file
    theme.mono_font_family = font::MONO.into();
    // theme.font_size stays 16 px: it is the rem size (Tailwind's rem)
    theme.window_radius = px(10.0);
});
```

Never edit through `Theme::global_mut` (it skips the token/base sync). Our own drawing uses `theme::color` /
`text` / `radius` / `space` (the web UI's Tailwind tokens); components read `cx.theme()` (`ActiveTheme`).

## State and views

- One `Entity<T>` per retained thing; a view = an entity whose `T: Render`. Views are created once (`cx.new`) and kept
  (`Workspace` keeps every panel's view so scroll state survives layout changes).
- `store::Store` is the shared model; views `cx.observe(&store, |_, _, cx| cx.notify())` and react to typed facts via
  `cx.subscribe(&store, |this, store, event, cx| ...)` (`StoreEvent`). Keep returned `Subscription`s in a field
  (`_subscriptions: Vec<Subscription>`); `.detach()` is acceptable only for observers that live as long as the source.
- Reusable pieces: functions returning elements, or a `RenderOnce` struct + `#[derive(IntoElement)]`.
- Small per-element state between frames: `window.use_keyed_state(key, cx, |_, _| init)` → `Entity<S>`; GPUI observes
  it and re-renders the current view when it is notified, so update with
  `state.update(cx, |s, cx| { *s = v; cx.notify() })` rather than `window.refresh()`. The key must be stable and
  unique under the nearest keyed ancestor; list rows keyed by domain id (`("cue", cue_id)`), not index.
- Async: `cx.spawn(async move |this, cx| ...)` (foreground; `this: WeakEntity`), `cx.spawn_in(window, ..)` when the
  window is needed, `cx.background_spawn` / `cx.background_executor().spawn` for blocking or CPU work. Dropping a
  `Task` cancels it: store recurring tasks (`_ticker: Task<()>`), `.detach()` only one-shots. Timers:
  `cx.background_executor().timer(duration).await` (test clock aware).

## Keys, actions, focus

Dispatch order of a key-down (GPUI `window.rs` `dispatch_key_event`):
1. `cx.intercept_keystrokes` callbacks (app-wide, every window, before anything; `KeystrokeEvent` has the keystroke
   and the focused `context_stack`, **no** `is_held`); `cx.stop_propagation()` ends dispatch.
2. Key bindings matched against the focused path's key contexts → their Action is dispatched along that path; a
   handler that does not call `cx.propagate()` consumes the key (no key listener sees it).
3. Key listeners, capture phase root → focused (`.capture_key_down`), then bubble focused → root (`.on_key_down`).
4. On key-up, a focused element with `on_click` turns an unmodified Enter/Space into a keyboard click, unless its
   key-down was `window.prevent_default()`ed.

If the focused element is no longer rendered, the dispatch path is just the window's root node (base `Root`): the app
view's listeners and contexts are not on it. Restore focus with `cx.on_focus_lost(window, |this, window, cx| ...)`.

GO/panic in jq-app (show-critical) therefore belong in a **capture** listener on the main view, which
`prevent_default`s and `stop_propagation`s the keys it takes (so a Tab-focused button doesn't also click), plus an
`on_focus_lost` restore; overlays in Root's layers (dialogs, sheets) are outside the main view's path, so a region that
adds them must route GO through `cx.intercept_keystrokes` or a handler on the overlay *(design note, unverified)*:

```rust
div()
    .track_focus(&self.focus)
    .key_context("Main")
    .capture_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
        if let Some(action) = this.global_key(e, window, cx) {   // see crate::keys
            window.prevent_default();
            cx.stop_propagation();
            if !e.is_held { this.store.read(cx).act(action); }
        }
    }))
// in new(): self._focus_lost = cx.on_focus_lost(window, |this, window, cx| this.focus.focus(window, cx));
```

Fixed app commands (save, undo/redo, copy/paste, list navigation) fit GPUI Actions, which menus and `Kbd` then show
with their shortcut:

```rust
gpui_kit::actions!(jq, [Save, Undo, Redo]);                       // gpui-kit's macro (GPUI's names `gpui::Action`)
cx.bind_keys([KeyBinding::new("ctrl-s", Save, Some("Main"))]);    // KeyBinding::new panics on a bad string
div().key_context("Main").on_action(cx.listener(|this, _: &Save, window, cx| this.save(cx)))
window.dispatch_action(Box::new(Save), cx);                       // from a button/menu: same handler
```

Key names: `space`, `escape`, `enter`, `up`, `down`, `tab`; modifiers `ctrl-`, `alt-`, `shift-`, `cmd-`, `secondary-`
(only via `KeyBinding::load`). Contexts: declare `"Editor mode=normal"`, test `"Editor && mode == normal"`,
`"Main > Editor"`, `"!Input"`. Components' contexts that matter: `Input` (text fields), `PopupMenu`, `Popover`
(space/enter), `List`, `Table`, `Dialog`.

The physical key (our GPUI patch, `vendor/README.md`): `Keystroke::key` is a name or the layout's character and its
modifiers drop Shift where Shift made the character (Shift+1 is `!`). Inside a key listener,
`gpui_kit::physical_key(&e.keystroke)` gives the web's `KeyboardEvent.code` ("Numpad1", "NumpadEnter", "KeyY") with
every modifier held, on Windows and Linux; `None` elsewhere and in tests. jq-app wraps it as `keys::Press`; chords
(bindings, hotkeys, the key field) go through that, never through `keystroke.key`. A test supplies one by
dispatching inside `gpui_kit::PhysicalKeyScope::new(&input, Some(code), modifiers)` (`root/tests.rs`, `physical_key`).

Focus: a `FocusHandle` lives in an entity (`cx.focus_handle().tab_stop(true)` to be a Tab stop), `.track_focus(&h)` in
render; Tab/Shift-Tab are handled by base `Root`. gpui-component `Button`s are Tab stops by default (`.tab_stop(false)`
to opt out) and never take focus from a click. Mouse-down on a tracked element focuses it unless a handler called
`window.prevent_default()`.

## Animation

- Changing target (switch thumb, sliding highlight): `gpui_kit::base::transition((id, "prop"), target,
  Transition::new(d).easing(Easing::CubicBezier { x1, y1, x2, y2 }), window, cx)` every render while mounted;
  `transition_with_status` also returns `MotionStatus`; a value type needs `base::animation::Lerp` (see `Paint` in
  `widgets/controls.rs`). First render adopts the target without animating. Reduced motion is honoured by base.
- One-shot on mount (tooltip fade): `element.with_animation(id, Animation::new(d).with_easing(f), |el, t| ...)`; a new
  id replays. Uses wall-clock time: the test clock does not advance it.
- Tailwind easings: `transition` default `cubic-bezier(0.4, 0, 0.2, 1)`, `ease-out` `(0, 0, 0.2, 1)`; tw-animate's
  `animate-in/out` 150 ms CSS `ease` (`Easing::Ease`).
- Exit animations: `base::Presence::new(id, present).transition(..).sample(window, cx)`; render while
  `should_render()`.
- Scale (`zoom-in-95`): `.scale(f32)` and `.transform_origin(point(x, y))` (fractions of the element's size, middle by
  default) exist only through our patched GPUI (`vendor/README.md`); only painting is scaled, not layout or hit
  testing, and a `deferred` child is not scaled with its parent. Menus, popovers and dialogs use it via
  `widgets/reveal.rs` (`reveal`, `zoom_in`, `origin`; `leaving` for the exit, while the owner keeps drawing the
  closed surface, input-free, on the executor's clock: tests `advance_clock(widgets::MOTION)` past it).

## Tooltips, popups, overlays

- jq-app: `element.with_tip(Tip::new(t!("...")).keys("Strg + S").side(Side::Bottom))` on a `Stateful<Div>` or
  `Button`; `window_base.rs` renders `widgets::tip_layer(window, cx)` over each window's content.
- Placement: `Positioner::side(trigger_bounds).placement(Placement::Bottom).offset(px(6.0)).child(content)` inside
  `deferred(..).with_priority(n)`. Measure a trigger with an absolutely positioned `canvas` in its box.
- Dialogs/sheets/notifications: `window.open_dialog(cx, |dialog, window, cx| dialog.title(..).child(..))`,
  `window.push_notification(..)` (`component::WindowExt`); they render in Root's layers.

## Title bar (custom header)

`window.start_window_move()` is a no-op on Windows (GPUI's default `PlatformWindow` impl); Windows moves windows
only through hit-testing. Follow gpui-component's `TitleBar`:

```rust
div().id("title")
    .window_control_area(WindowControlArea::Drag)                       // Windows: HTCAPTION
    .on_mouse_down(MouseButton::Left, cx.listener(|this, _, window, _| this.should_move = !window.default_prevented()))
    .on_mouse_down_out(cx.listener(|this, _, _, _| this.should_move = false))
    .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, window, _| {
        if e.pressed_button == Some(MouseButton::Left) && std::mem::take(&mut this.should_move) {
            window.start_window_move();                                 // macOS, Linux
        }
    }))
    // double click: Linux `window.zoom_window()`, macOS `window.titlebar_double_click()` (system preference)
    // Linux client-side decorations: right click → `window.show_window_menu(e.position)`
// caption buttons on Windows: .window_control_area(WindowControlArea::Min / Max / Close)
```

Windows asks GPUI which control area is under the pointer and takes the **first** registered one (paint order, so
the parent's `Drag` before its children's areas) whose hitbox is in the mouse hit test. A control inside the drag area
therefore needs `.occlude()` (its hitbox then hides the parent's), or Windows treats a press on it as a caption drag
and the control never sees it (`header/mod.rs`, `header/window_controls.rs`). A caption `Close` closes the window
through the system: quit in `cx.on_window_closed`.

## Tests

```rust
#[gpui_kit::test]
fn sends_undo(cx: &mut TestAppContext) {
    crate::theme::init_test(cx);                                  // gpui_kit::init + theme
    let window = cx.add_window(|_, cx| Header::new(store, cx));
    cx.update_window(window.into(), |_, window, cx| {             // untyped handle: lets the frame render
        window.render_frame(cx);                                  // before the first query
        window.click("undo", cx);
        window.within("mode").click(("toggle", 1usize), cx);
        assert!(window.try_find("locked").is_none());
    }).unwrap();
    cx.run_until_parked();                                        // deferred work, outside update_window
    cx.executor().advance_clock(Duration::from_millis(500));      // timers
}
```

- Import `gpui_kit::test::TestWindowExt` (and `TestEventExt` for `pointer_down/move/up`, `key_down(key, is_held)`);
  import types explicitly in test modules (`use gpui_kit::*` would shadow `#[test]`).
- Findable: Kit controls by their id; custom elements need `.id(..).test_support()` (before `.track_focus`).
  `find` panics on absent/ambiguous; `within(scope)` narrows; snapshots: `bounds()`, `visible()`, `role()`,
  `label()`, `checked()`, `selected()`, `focused()` (`None` = unavailable, not false).
- `window.press("space", cx)`, `window.input("text", cx)`, `window.hover(id, cx)`, `window.scroll(id, delta, cx)`.
- Final geometry with motion: `cx.update(|cx| cx.set_reduce_motion(true))`.
- No text widths in the default test platform: assert structure (columns line up, ids exist), not text-driven widths.
  Real widths (Linux, macOS): `HeadlessAppContext::new(gpui_kit::platform::current_platform(true).text_system())` with
  `theme::load_fonts`, see `panels/title_rows.rs`. Pictures: `HeadlessAppContext::with_platform(text_system,
  Arc::new(Assets), gpui_kit::platform::current_headless_renderer)`, then `cx.capture_screenshot(window)` (done on Linux).
  Draw a few frames first, as measured widths are known only from the second.

## Performance

- Every `cx.notify()` on `Store` re-renders all observers; keep render cheap, split notifications if a view only needs
  part of the state (e.g. a typed `StoreEvent`), consider `entity.cached(StyleRefinement::default().size_full())` for
  a stable, sized panel (a cached view must be notified by everything it reads).
- Long lists: `uniform_list(id, count, cx.processor(|this, range, window, cx| ...)).track_scroll(&handle)` for equal
  rows; `gpui_kit::list(ListState::new(count, ListAlignment::Top, overdraw), render)` (measures each drawn item) or
  `base::v_virtual_list` (sizes up front) for unequal heights: `v_virtual_list(cx.entity(), id, Rc<Vec<Size>>,
  |this, range, window, cx| ..).track_scroll(&VirtualListScrollHandle)`; its handle derefs to `ScrollHandle`
  (`offset`/`set_offset`/`bounds`), so scrolling a row into view by its own rule is offset arithmetic from the row
  tops (`panels/cues/mod.rs`). The scrollbar: `widgets::HoverBar` (the web UI's bits-ui
  `ScrollArea`: shown while the pointer is over the area, 100 ms hold, 200 ms fade, nothing on programmatic
  scrolls). gpui-base's own `ScrollbarMode::Hover` reacts to its thin track only and lingers 2 s; feed `HoverBar`
  the area's `on_hover` and capture-phase presses and add `bar.scrollbar(&handle, now)` as a child of the area's
  relative container (`panels/cues/mod.rs`). `theme::style_components` sets every scrollbar's timing to the web
  UI's (`style_scrollbars`, after gpui-component's theme, which projects its own).
- A redraw rebuilds the whole window (some 6-15 ms of CPU with the main window), a present alone costs well under 1 ms.
  The show's state therefore stays at 20 a second (`STATE_INTERVAL` in jq-backend), and what must move smoothly moves
  between redraws: progress bars through `window.paint_moving_fill` (our patch, `widgets/bar.rs`), from a position, a
  speed and the time the position was right.
- No unconditional `cx.notify()` / `window.refresh()` / `request_animation_frame()` in `render`.
- Blocking waits (`std::sync::mpsc::Receiver::recv`) only on the background executor, never in a foreground task.
