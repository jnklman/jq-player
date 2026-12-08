# Patched crates

Copies of published crates with a small fix, wired in through `[patch.crates-io]` in the root
`Cargo.toml`. Each is the crate exactly as published plus the change listed here (marked
`jq-player patch` in the source). When the pinned version changes, copy the new release from
`~/.cargo/registry/src/*/` and carry the change over, or drop the patch once upstream has it.

## gpui-pre-windows 0.3.16 (Apache-2.0, GPUI's Windows backend; used by `crates/jq-app`)

`src/direct_manipulation.rs` (`on_pointer_down`) and `src/events.rs` (`WM_POINTERDOWN`): touchscreen
contacts are handed to Direct Manipulation like touchpad ones, so a finger drag pans scroll areas
(with inertia) instead of acting as a mouse drag. Windows sends `DM_POINTERHITTEST`, upstream's only
hook, for touchpad contacts alone; a finger arrives as `WM_POINTERDOWN`. The gesture's position is
the touch point, since the cursor does not follow such a finger.

`src/util.rs` (`load_cursor`): `CursorStyle::OpenHand` and `ClosedHand` show the move cursor (`IDC_SIZEALL`)
instead of the arrow. Windows has no grab cursors of its own (browsers bring theirs); jq-app shows them while the
layout is edited (a panel's title, dragging a panel). Linux and macOS have them already.
