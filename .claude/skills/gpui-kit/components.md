# Components and primitives (gpui-kit 1.2.0)

Paths: `gpui_kit::component::<module>::<Type>` (styled) and `gpui_kit::base::<Type>` (unstyled). Builder method lists
are the public ones in the 1.0.0 source (1.1 and 1.2 break none of them); grep the file before relying on a signature.

## Styled components that map onto the web UI's shadcn ones

| shadcn (web) | gpui-component | Notes for matching the web look |
| --- | --- | --- |
| `button` | `button::Button` (`button/button.rs`) | jq-app does not use it: `widgets::Button` (`widgets/button.rs`) is gpui-base's `Button` drawn as this one draws `.custom(ButtonCustomVariant)` (same root defaults `h-8 px-2.5`, theme radius, line height 1.25; same state colours, given as `widgets::Colors::new().color(..).foreground(..).hover(..).active(..).hover_foreground(..)`; same clipping content box `text-sm gap-2`), with the web UI's focus ring on the root; the root never clips (a caller's `overflow_hidden` is dropped, the content box clips), or the ring outside the border would be cut off. gpui-component's own puts the caller's children into that clipping `label` box (so a ring among them is cut at the padding), draws its ring in its own look and, since 0.13, only while `last_input_was_keyboard()`. The helpers in `widgets/controls.rs` (`outline`, `ghost`, `primary`, `pill`, ...) build `widgets::Button`s and need no `cx`. |
| `toggle` / `toggle-group` | `button::Toggle`, `button::ToggleGroup` (`.single()`, `.segmented()`, `.outline()`) | No sliding indicator; hover fills the item; in `single()` a click on the checked item clears it. jq-app uses its own `widgets::toggle_group` (see Known gaps). |
| `switch` | `switch::Switch` (`.checked()`, `.on_click`, `.label()`, `.label_side()`, `.color()`, `.accessibility_label()`) | Thumb has one colour, moves on a spring (`motion_tokens().spring_move`), track colour switches instantly. For shadcn's look use `base::Switch` + own visuals. |
| `kbd` | `kbd::Kbd` (`Kbd::label(text)`, `Kbd::new(keystroke)`, `.outline()`, `.appearance(bool)`, `Kbd::binding_for_action[_in]`, `Kbd::format`) | Styled like the web's `kbd.svelte` via refinements (see `widgets/tooltip.rs`). |
| `tooltip` | `tooltip::Tooltip` (content view; `.action()`, `.key_binding()`) | The *managed* attach API (`ManagedTooltipExt::managed_tooltip*`) is `pub(crate)`; outside the crate only components' own `.tooltip()` and GPUI's `.tooltip()` exist. jq-app: `widgets::tooltip` (`TipExt::with_tip`). |
| icons (`~icons/ph/*`) | `Icon` / `IconNamed` (`icon.rs`) | `Icon::new(impl IconNamed).size(px)`; colour = inherited text colour unless `.text_color()`. jq-app's Phosphor set: `assets::Icon` + `widgets::icon`. |
| `dropdown-menu` / `context-menu` | `menu::{PopupMenu, DropdownMenu (trait), ContextMenuExt}` | Items: `.item()`, `.menu(label, action)`, `.menu_with_check`, `.separator()`, `.submenu()`; shortcuts shown from the keymap (needs Actions + KeyBindings). Bindings: escape/up/down/enter in context `PopupMenu`. |
| `popover` | `popover::Popover` (`.trigger()`, `.content()`, `.anchor()`, `.open()`, `.on_open_change()`, `.overlay_closable()`) | Base `Popover` binds `space`/`enter` (Confirm) on its trigger context: a focused trigger eats Space (GO!). |
| `dialog` / `alert-dialog` | `dialog::Dialog`, `AlertDialog`; open with `window.open_dialog(cx, |dialog, window, cx| ...)` (`WindowExt`) | Rendered in Root's overlay layer, **outside** the app view's dispatch path (the main view's capture listener never sees GO while it has the focus); fixed paddings/gaps, a tenth from the top, an English "Close". jq-app: `widgets::DialogHost` on gpui-base's `Dialog`/`AlertDialog` (see Known gaps). |
| `select` | `select::{Select, SelectState}` | Entity state; `.placeholder()`, `.title_prefix()`; built-in placeholder/empty texts are English only. |
| `input` / `textarea` | `input::{Input, InputState}` | `InputState` is an Entity created in the owner (`cx.new(|cx| InputState::new(window, cx))`); subscribe to `InputEvent`. Key context `Input`. |
| `slider` | `slider::Slider` | role/value/Increment/Decrement built in. |
| `progress` | `progress::Progress` (`.value()`, `.color()`, `.loading()`, `.accessibility_label()`) | Track = fill colour at 20 %, eases to new values; the web's bar follows the playhead: jq-app's `widgets::progress_fill`. |
| `scroll-area` | `scroll::Scrollable`, `ScrollableElement::overflow_y_scrollbar()` | Pairs a visible scrollbar with a scroll owner. |
| `tabs` | `tab::{TabBar, Tab}` | Tab index is its id. |
| toast (`sonner`) | `notification::Notification`, `window.push_notification(...)` | Root layer. |
| `checkbox`, `radio-group`, `label` | `checkbox::Checkbox`, `radio::{Radio, RadioGroup}`, `label::Label` | `Label` is an AccessKit node (plain `.child("text")` is not). |
| title bar | `TitleBar` (`title_bar.rs`) | Fixed 34 px, gradient background, its own caption buttons: not usable for the header; copy its drag logic instead (`patterns.md` → Title bar). |

Others available (not used yet): Accordion, Collapsible, Calendar/DatePicker/TimeField, Combobox, Command palette,
DataTable/Table, Tree, List, VirtualList, Resizable, Sheet, Sidebar, StatusBar, Toolbar, Tag, Badge, Spinner,
Skeleton, ColorPicker, NumberInput, Editor, Dock. Catalogue: https://gpui-kit.com/component.

## Unstyled primitives (gpui-base) worth reaching for

| Primitive | Gives you | Leaves to you |
| --- | --- | --- |
| `base::Switch` (+ `SwitchTrack`, `SwitchThumb`, `.styles(|s| s.checked(..).disabled(..))`) | `Role::Switch`, `aria_toggled`, keyed focus handle (Tab stop), click + Enter/Space, `.on_change(|next, event, window, cx|)`, `.accessibility_label()`, test `checked()` | every visual: children are yours, so a whole labelled pill can be the switch |
| `base::Toggle` (`.pressed()`, `.on_change()`, `.styles()`), `base::ToggleGroup` (`Role::Toolbar`, `.axis()`) | button role + pressed state, focus, activation | look, sliding indicator, exclusivity (controlled by you) |
| `base::Button` | role, focus, activation, disabled gating (`gpui_kit::base::Button`) | all styling |
| `base::Tooltip::new(id)` | a `Role::Tooltip` node to put tooltip content in | everything else |
| `base::TooltipOverlay` + `TooltipRequest` + `TooltipDefaults` (500 ms delay, 300 ms grace) | per-window tooltip lifecycle, placement, `render_with` custom transition | its grace period *keeps* a tooltip 300 ms after leave and slides between triggers (bits-ui closes at once and fades): see Known gaps |
| `base::Positioner` / `Placement` / `TooltipPositioner` | side placement, flip, clamp to window | content |
| `base::Popover`, `base::Select`, `base::Tabs`, `base::Slider`, `base::Dialog`, `base::Sheet`, `base::Toast` | behaviour + semantics | visuals |
| `base::{v_virtual_list, VirtualListScrollHandle}` | virtualised list with per-item sizes | sizes up front; for equal rows GPUI's `uniform_list` is fine |
| Motion: `transition`, `transition_with_status`, `TransitionState`, `spring`/`Spring`, `Presence`, `Keyframes`, `Sequence`, `Easing` | keyed, retargetable values, reduced-motion handling | applying the value to a style |
| `base::Root` | window root: overlay layers, Tab/Shift-Tab, focus traps, text selection | (created by `gpui_kit::open_window`) |

## Theme tokens (`component::Theme`, `theme.colors: ThemeColor`)

`theme.rs` maps: background, foreground, popover(+_foreground), primary(+_foreground), secondary(+_foreground,
_hover), muted(+_foreground), accent(+_foreground), danger, border, input, ring, progress_bar, success, warning,
switch, window_border; `window_radius = 10px`. Not mapped yet (still gpui-component's dark defaults), map when a
region uses a component that reads them: `primary_hover/_active`, all `button_*`, `danger_*`, `selection`, `caret`,
`list*`, `table*`, `tab*`, `scrollbar*`, `overlay`, `title_bar*`, `slider_*`, `switch_thumb`, `link*`, `sidebar*`.
Non-colour fields: `font_family` (default `.SystemUIFont`), `mono_font_family`, `font_size` (16 px; also the rem size),
`mono_font_size` (13), `radius`, `radius_lg`, `shadow`, `focus_ring`, `scrollbar_mode`, `motion` (`MotionTokens`).

## Known gaps found in this project (0.13.0; dialogs and `Button`'s pressed style re-checked for 1.1.0, tooltips, toggle groups and the locales for 1.2.0)

- Managed tooltips are `pub(crate)` → `widgets::tooltip` (bits-ui timing: 500 ms delay, 300 ms skip-delay, fade in with
  8 px slide only after a delayed open, fade out where it was). The Base `TooltipOverlay` cannot express "close now
  but skip the delay for 300 ms" nor a fade-out beside the next tooltip.
- `ToggleGroup` (styled): no sliding highlight, hover fills, re-click unchecks → `widgets::toggle_group`.
- `Switch` (styled): single-colour thumb, spring, instant track colour → `widgets::switch`.
- `Progress`: 20 % track, eased fill → `widgets::progress_fill`.
- `TitleBar`: fixed geometry/look and own caption buttons → header draws its own (`header/window_controls.rs`).
- `Button` pressed state resets the foreground (`widgets::Button` keeps that) → `icon_button` drives the icon colour by a group hover.
- Focus ring: gpui-component's `Button` draws its own (`focus_style`: a 3 px band at 50 % `ring`, or a 1 px line),
  not the web UI's 2 px `ring` outline 1 px outside, inside a box that clips children, and since 0.13 only while
  `window.last_input_was_keyboard()`, which any mouse move ends → `widgets::Button` (see the table). Every control
  draws the web's ring with `focus_ring(corners, border, offset)` / `focus_outline(radius, offset)` /
  `focus_outline_bordered` in `widgets/controls.rs` (an absolute child sits inside the border, so the ring reaches past
  it) while `focus_visible(focus, window, cx)`: focused and `keyboard_input` (set by a key press, kept through pointer
  moves, cleared by a press, as `:focus-visible`). Box shadows can't draw it (they fill under a transparent control).
- `base::ToggleGroup` has no accessible name setter. Since 1.2 it is one Tab stop and moves the focus with the arrows, Home
  and End itself; `widgets::toggle_group` lets only the chosen item be that stop (`tab_stop`), as bits-ui does.
- gpui-component's built-in strings have no German (`locales/ui.yml`: en, zh-*, it, ja, ko, pt-BR, ru, es, fr, da, ar, uk): pass texts explicitly
  (`ok_text`, `placeholder`, ...) from `t!`.
- `Button` (styled) sets its own `active` style (colours only) and replaces any the caller gives; since 1.0
  `Button::active(|style| ..)` adds a pressed style of the caller's, but it is not animated, so a press can't move
  or reshape it in a `transition` → `widgets::transport_button` is `base::Button` with its pressed state kept in keyed state (moved in a
  `transition`). A `prevent_default` in the caller's `on_mouse_down` (no focus on click) does not stop GPUI's own
  `active` state: element listeners registered later run first in the bubble phase.
- No `letter-spacing` in GPUI's text → `widgets::tracked` (shapes the text once, keeps its kerning, places each
  character at its shaped x plus the spacing before it). One div per character drifts (each re-shaped alone).
- `items_baseline()` has no text baselines to align (GPUI's text gives taffy only a size) → compute the offset from
  `window.text_system().shape_line(..)`'s `ascent`/`descent` (`(line - ascent - descent) / 2 + ascent`, as GPUI paints
  it). Shape the actual text: a character the font lacks (box drawing "─") comes from a taller fallback font and
  moves the baseline; the font's own metrics (`baseline_offset`) miss that.
- No container queries → measure the panel with an absolute `canvas` in prepaint, keep the width in the view and
  `cx.notify()` when it changed (layout follows one frame later); see `panels/transport.rs`.
- Sticky rows: no `position: sticky` → the cue list draws the stuck scene marker as a copy over the list, placed from
  the scroll offset each render (`panels/cues/places.rs`, `Places::stuck`); the header sits outside the scroller.
- `Tooltip` has no `keepOpen` → `widgets::pinned(bounds, &tip)` draws one at measured bounds while the caller wants
  (the "Go to" field's error).
- `ButtonGroup`: none → `widgets::grouped(button, at, count)` squares the inner corners and drops the inner left
  borders; plain buttons are `widgets::outline`/`outline_icon` (`buttonVariants()`).
- Dropdown menus: `widgets::Menu` (`widgets/menu.rs`), not gpui-component's `PopupMenu`: that one fixes the item
  height (1.625 rem, an element item keeps it as a minimum), the 2 px gap between items, a 2 px thick separator and
  14 px text, none of which a style reaches, so shadcn's metrics (`py-1.5` items, `my-1 h-px` separators,
  `px-1.5 py-1` headings, `shadow-2xl`) cannot be had with it. Use `button.menu(Anchor::TopRight, |menu, window, cx|
  menu.heading(..).item(MenuItem::new(..).icon(..).keys("Strg + V").checked(..).disabled(..).on_click(|window, cx|
  ..)).separator())` (trait `MenuExt`); the builder runs on each open, so read the store inside it. It keeps the
  `PopupMenu` key context (Esc is bound there and closed by the window), Up/Down/Enter via the base actions, hover
  highlight, roles/labels, and gpui-component's `Popover` for anchoring and focus restore.
- Outline badge (`badge.svelte`): `widgets::badge` (gpui-component's `Tag`/`Badge` don't take `border-current`).
- Dialogs: `widgets::DialogHost` (`widgets/dialog.rs`), a child view of the main view, draws what gpui-base's
  `Dialog`/`AlertDialog` host is (role, name, modal while topmost, `focus_trap("dialog-{layer}", ..)` from
  `base::FocusTrapElement`, no key context, so the window decides Esc) with our own overlay and box, but not with
  them: up to 1.0 base `Dialog` deferred at a fixed 10 + layer, under every popup (`POPUP_PRIORITY`, 100), so a
  popover open under a dialog drew over it and kept the pointer. Since 1.1 it paints above those, and popups rendered in
  it above it (`base::layer_priority`; 0 is added outside a base dialog, so also in ours). Being inside the main view, the window's capture key
  listener keeps GO and panic. The overlay handles its own press and the box `occlude()`s; the findable id of the
  host is its focus trap's, `"dialog-{layer}"`.
  **Deferred order:** paint is sorted by priority across all nesting, ties in the order things were deferred; layout
  and hit testing (the last inserted on top) go one depth of nesting after the other, so something nested deeper
  takes the pointer from a shallower one whatever its priority. Hence a dialog defers at `POPUP_PRIORITY` and once
  more per dialog below it (capped: GPUI panics past ten depths), a menu closes when a dialog opens over it
  (`dialog::observe_opened`), and a covered popover stays open, inert, ignoring presses in the dialog
  (`dialog::covers`). Menus and submenus defer at `POPUP_PRIORITY + 1`/`+ 2`. A dialog's view is told apart by
  `AnyView::entity_type()` (`DialogHost::shows::<V>()`). Tab is bound in base Root's context, so no key listener sees
  it: watch it with `cx.intercept_keystrokes`.
