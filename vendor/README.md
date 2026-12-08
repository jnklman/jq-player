# Patched crates

Copies of published crates with a small fix, wired in through `[patch.crates-io]` in the root
`Cargo.toml`. Each is the crate exactly as published plus the change listed here (marked
`jq-player patch` in the source). When the pinned version changes, copy the new release from
`~/.cargo/registry/src/*/` and carry the change over, or drop the patch once upstream has it.

## gpui-pre 0.3.16 (Apache-2.0, GPUI itself; used by `crates/jq-app`)

Kept: the manifest, licence, README (the crate's docs include it), `build.rs` with its `resources` and `src`;
the published examples, benches, tests and test fonts are left out (its own tests need Zed's workspace).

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
scaled with their parent, as a portal is not on the web; native views are not scaled.

## gpui-pre-windows 0.3.16 (Apache-2.0, GPUI's Windows backend; used by `crates/jq-app`)

`src/direct_manipulation.rs` (`on_pointer_down`) and `src/events.rs` (`WM_POINTERDOWN`): touchscreen
contacts are handed to Direct Manipulation like touchpad ones, so a finger drag pans scroll areas
(with inertia) instead of acting as a mouse drag. Windows sends `DM_POINTERHITTEST`, upstream's only
hook, for touchpad contacts alone; a finger arrives as `WM_POINTERDOWN`. The gesture's position is
the touch point, since the cursor does not follow such a finger.

`src/window.rs` (`WindowsDragDropHandler`): files dragged over a window from outside may be dropped only where the
app prevented the default of the drag's move or release (`DispatchEventResult::default_prevented`), as a web page
accepts a drop in `dragover`; the cursor shows a copy there and "no" elsewhere. Upstream reports a copy over the whole
window. The move is dispatched before the drop target helper hears of it, so the helper gets the app's answer. jq-app's
cue list and group dialog prevent it over their lists (`panels/cues/drag.rs`, `FileDrop`). Linux is not patched.

`src/util.rs` (`load_cursor`): `CursorStyle::OpenHand` and `ClosedHand` show the move cursor (`IDC_SIZEALL`)
instead of the arrow. Windows has no grab cursors of its own (browsers bring theirs); jq-app shows them while the
layout is edited (a panel's title, dragging a panel). Linux and macOS have them already.

`src/events.rs` (`parse_immutable`): `VK_PAUSE` is named `pause` and `VK_SCROLL` `scrolllock`. Keys without a name
there are named by the character they type, and these type none, so their presses were dropped; jq-app binds them
(`crates/jq-app/src/keys.rs`).
