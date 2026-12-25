//! Panel windows: panels of the main view taken out into windows of their own, as a normal window (on a second screen,
//! say) or as an overlay that stays above other programs and lets through what lies behind it. The layout of the
//! current mode says which ones exist and where they were ([`crate::layout::Detached`]); [`sync`] makes the open
//! windows match it whenever it changes, and each window reports back where the operator moved it and when it was
//! closed ([`view::PanelWindow`]).
//!
//! The windows share the main window's store, so the selection, the show and the state are the same in all of them
//! without being sent between them. Dialogs open in the main window, which comes to the front for them; a question
//! is asked in the window the operator works in.
//!
//! Overlays need the window kept above the others, which GPUI does not offer: on Windows the window's styles are set
//! directly, on Linux under X11 the window manager is asked ([`platform`]). Elsewhere (Wayland, macOS) overlays are not
//! offered ([`find_overlays`]): an overlay of the layout opens as a normal window.

mod menu;
mod platform;
pub(crate) mod view;

use std::collections::HashMap;

use gpui_kit::prelude::*;
use gpui_kit::{
    AnyWindowHandle, App, Bounds, DisplayId, Entity, Global, Pixels, TitlebarOptions,
    WindowBackgroundAppearance, WindowBounds, WindowDecorations, WindowOptions, point, px, size,
};

use crate::layout::Mode;
use crate::panels::cues::toolbar;
use crate::panels::{PanelId, board};
use crate::store::Store;
use view::PanelWindow;

#[cfg(windows)]
pub use platform::windows::hwnd;

/// Size of a panel window without a stored one, logical pixels.
pub const DEFAULT_SIZE: (f32, f32) = (480.0, 360.0);
/// What the window menu and buttons at the end of a window's title row take beside the panel's own actions, about.
pub const CHROME: f32 = 160.0;
/// The part of a window at its top left (its title row) that must lie on a screen for a stored position to be used.
const GRIP: (f32, f32) = (120.0, 32.0);

/// Whether overlays can be offered here: on Windows, and on Linux where the windows are
/// X11's (also under XWayland), decided at start ([`find_overlays`]).
static OVERLAYS: std::sync::OnceLock<bool> = std::sync::OnceLock::new();

/// Whether overlays can be offered here ([`OVERLAYS`]); before the start decided, as on Windows.
pub fn overlays() -> bool {
    *OVERLAYS.get().unwrap_or(&cfg!(windows))
}

/// Decides at start whether overlays can be offered: GPUI's windows on Linux are X11's or Wayland's.
pub fn find_overlays(cx: &App) {
    let x11 = cfg!(target_os = "linux") && cx.compositor_name() == "X11";
    let _ = OVERLAYS.set(cfg!(windows) || x11);
}

/// The app's windows: the main window and the open panel windows.
#[derive(Default)]
struct Windows {
    main: Option<AnyWindowHandle>,
    open: HashMap<PanelId, Open>,
}

impl Global for Windows {}

/// A panel window as opened here: whether it is an overlay, and its handle once the window is there.
struct Open {
    overlay: bool,
    handle: Option<AnyWindowHandle>,
}

/// Notes the main window, for [`main_window`].
pub fn set_main(handle: AnyWindowHandle, cx: &mut App) {
    cx.default_global::<Windows>().main = Some(handle);
}

/// The main window, once it is open.
pub fn main_window(cx: &App) -> Option<AnyWindowHandle> {
    cx.try_global::<Windows>().and_then(|windows| windows.main)
}

/// Whether the active window (the one with the keyboard) is a panel window.
pub fn panel_window_active(cx: &App) -> bool {
    let Some(active) = cx.active_window() else {
        return false;
    };
    cx.try_global::<Windows>()
        .is_some_and(|windows| windows.open.values().any(|open| open.handle == Some(active)))
}

/// How a panel's window is opened and changed.
#[derive(Debug, PartialEq)]
enum Step {
    Create(PanelId, bool),
    SetKind(PanelId, bool),
    Close(PanelId),
}

/// What turns the `open` windows (panel and whether an overlay) into the `wanted` ones. A changed kind changes the
/// window in place; where an open window is, is the operator's.
fn plan(open: &HashMap<PanelId, bool>, wanted: &[(PanelId, bool)]) -> Vec<Step> {
    let mut steps: Vec<Step> = wanted
        .iter()
        .filter_map(|&(panel, overlay)| match open.get(&panel) {
            None => Some(Step::Create(panel, overlay)),
            Some(&kind) if kind != overlay => Some(Step::SetKind(panel, overlay)),
            Some(_) => None,
        })
        .collect();
    let mut closing: Vec<PanelId> =
        open.keys().filter(|panel| !wanted.iter().any(|(wanted, _)| wanted == *panel)).copied().collect();
    closing.sort_by_key(|panel| panel.key());
    steps.extend(closing.into_iter().map(Step::Close));
    steps
}

/// The panel windows the store's layout wants: none without a show; without overlays here, each a normal window.
fn wanted(store: &Store) -> Vec<(PanelId, bool)> {
    if store.show.is_none() {
        return Vec::new();
    }
    store.layout.windows.iter().map(|window| (window.panel, window.overlay && overlays())).collect()
}

/// Makes the panel windows match the store's layout: opens missing ones where they were (`main_display`: where a
/// window without a stored place opens, the main window's screen), changes the kind of open ones and closes the
/// others.
pub fn sync(store: &Entity<Store>, main_display: Option<DisplayId>, cx: &mut App) {
    let wanted = wanted(store.read(cx));
    let open: HashMap<PanelId, bool> = cx
        .try_global::<Windows>()
        .map(|windows| windows.open.iter().map(|(panel, open)| (*panel, open.overlay)).collect())
        .unwrap_or_default();
    for step in plan(&open, &wanted) {
        match step {
            Step::Create(panel, overlay) => {
                cx.default_global::<Windows>().open.insert(panel, Open { overlay, handle: None });
                create(store, panel, overlay, main_display, cx);
            }
            Step::SetKind(panel, overlay) => {
                let windows = cx.default_global::<Windows>();
                let Some(open) = windows.open.get_mut(&panel) else { continue };
                open.overlay = overlay;
                if let Some(handle) = open.handle {
                    let _ = handle.update(cx, |_, window, cx| platform::set_overlay(window, overlay, cx));
                }
            }
            Step::Close(panel) => {
                let handle = cx.default_global::<Windows>().open.remove(&panel).and_then(|open| open.handle);
                if let Some(handle) = handle {
                    let _ = handle.update(cx, |_, window, _| window.remove_window());
                }
            }
        }
    }
}

/// The screens' areas, without the task bar.
pub(crate) fn screens(cx: &App) -> Vec<Bounds<Pixels>> {
    cx.displays().iter().map(|display| display.visible_bounds()).collect()
}

/// A stored window rectangle if its title row still lies on one of the `screens` (a second screen may be gone);
/// `None` otherwise. Without any screen known, the rectangle is taken as it is.
pub(crate) fn placed(rect: Bounds<Pixels>, screens: &[Bounds<Pixels>]) -> Option<Bounds<Pixels>> {
    if screens.is_empty() {
        return Some(rect);
    }
    let grip = point(
        rect.origin.x + rect.size.width.min(px(GRIP.0)) / 2.0,
        rect.origin.y + rect.size.height.min(px(GRIP.1)) / 2.0,
    );
    screens.iter().any(|screen| screen.contains(&grip)).then_some(rect)
}

/// Where panel window `rect` (as stored: `x`, `y`, `width`, `height`) opens: where it was if that is still on a
/// screen, else in the middle of the main window's screen.
fn initial_bounds(
    rect: [Option<f64>; 4],
    least: (f32, f32),
    main_display: Option<DisplayId>,
    cx: &App,
) -> Bounds<Pixels> {
    let [x, y, width, height] = rect;
    let width = px((width.unwrap_or(f64::from(DEFAULT_SIZE.0)) as f32).max(least.0));
    let height = px((height.unwrap_or(f64::from(DEFAULT_SIZE.1)) as f32).max(least.1));
    let stored = match (x, y) {
        (Some(x), Some(y)) => {
            placed(Bounds::new(point(px(x as f32), px(y as f32)), size(width, height)), &screens(cx))
        }
        _ => None,
    };
    stored.unwrap_or_else(|| Bounds::centered(main_display, size(width, height), cx))
}

/// The width (px) panel `id`'s title row needs for its title and actions, without the window's own buttons, in the mode
/// that needs more.
fn title_row(id: PanelId) -> f32 {
    match id {
        PanelId::Cues => toolbar::BRIEF_ROW,
        PanelId::Soundboard => board::BRIEF_ROW,
        // The title and how many cues run and follow.
        PanelId::Active => 270.0,
        PanelId::Inspector => 230.0,
        PanelId::Mixer => 240.0,
        PanelId::Transport | PanelId::Playhead | PanelId::Stopwatches | PanelId::Commands => 120.0,
    }
}

/// The least size of panel `id`'s window: as in the layout, with room for the window's buttons in the title row. The same
/// in both modes, as it can't be changed while the window is open.
pub(crate) fn min_size(id: PanelId) -> (f32, f32) {
    let (width, height) = id.min_size(Mode::Show);
    let height = match id {
        // In one row; a narrow window needs more for its rows and scrolls until it is higher.
        PanelId::Transport => 190.0,
        _ => height,
    };
    (width.max(title_row(id) + CHROME), height)
}

/// The title of panel `id`'s window (in the taskbar and the window switcher).
pub fn title(id: PanelId) -> String {
    format!("{} – jQ Player", id.title())
}

fn create(
    store: &Entity<Store>,
    panel: PanelId,
    overlay: bool,
    main_display: Option<DisplayId>,
    cx: &mut App,
) {
    let rect = store.read(cx).layout.window(panel).map_or([None; 4], |window| window.rect);
    let least = min_size(panel);
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(initial_bounds(rect, least, main_display, cx))),
        // As the main window: no system title bar, the panel's title row is one.
        titlebar: Some(TitlebarOptions {
            title: Some(title(panel).into()),
            appears_transparent: true,
            traffic_light_position: None,
        }),
        window_decorations: Some(WindowDecorations::Client),
        app_owns_titlebar_drag: true,
        window_min_size: Some(size(px(least.0), px(least.1))),
        window_background: if overlay {
            WindowBackgroundAppearance::Transparent
        } else {
            WindowBackgroundAppearance::Opaque
        },
        app_id: Some(crate::APP_ID.into()),
        ..Default::default()
    };
    let store = store.clone();
    let failed = store.clone();
    let opening = gpui_kit::open_window(options, cx, move |window, cx| {
        cx.new(|cx| PanelWindow::new(store, panel, window, cx))
    });
    cx.spawn(async move |cx| {
        let opened = opening.await;
        cx.update(|cx| {
            let windows = cx.default_global::<Windows>();
            let open = windows.open.get_mut(&panel).filter(|open| open.handle.is_none());
            match (opened, open) {
                (Ok((handle, _)), Some(open)) => {
                    open.handle = Some(handle);
                    let overlay = open.overlay;
                    let _ = handle.update(cx, |_, window, cx| platform::set_overlay(window, overlay, cx));
                }
                // Not wanted any more (closed, or opened again meanwhile).
                (Ok((handle, _)), None) => {
                    let _ = handle.update(cx, |_, window, _| window.remove_window());
                }
                (Err(error), _) => {
                    windows.open.remove(&panel);
                    let args = vec![("panels", format!("{}: {error:#}", panel.title()))];
                    failed.update(cx, |store, cx| store.fail_with("error.panels_not_opened", args, cx));
                }
            }
        });
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn open(list: &[(PanelId, bool)]) -> HashMap<PanelId, bool> {
        list.iter().copied().collect()
    }

    #[test]
    fn plan_creates_changes_and_closes() {
        let wanted = [(PanelId::Active, true), (PanelId::Cues, false), (PanelId::Transport, false)];
        let steps = plan(
            &open(&[(PanelId::Cues, false), (PanelId::Transport, true), (PanelId::Inspector, false)]),
            &wanted,
        );
        assert_eq!(
            steps,
            [
                Step::Create(PanelId::Active, true),
                Step::SetKind(PanelId::Transport, false),
                Step::Close(PanelId::Inspector),
            ]
        );
        assert!(plan(&open(&wanted), &wanted).is_empty(), "nothing to do the second time");
        assert_eq!(
            plan(&open(&[(PanelId::Stopwatches, false), (PanelId::Active, true)]), &[]),
            [Step::Close(PanelId::Active), Step::Close(PanelId::Stopwatches)]
        );
    }

    fn rect(x: f32, y: f32, width: f32, height: f32) -> Bounds<Pixels> {
        Bounds::new(point(px(x), px(y)), size(px(width), px(height)))
    }

    #[test]
    fn a_stored_place_is_kept_while_its_title_is_on_a_screen() {
        let screens = [rect(0.0, 0.0, 1920.0, 1040.0), rect(1920.0, 0.0, 1280.0, 1024.0)];
        for kept in [
            rect(100.0, 100.0, 400.0, 300.0),
            rect(3000.0, 500.0, 400.0, 300.0),
            rect(2000.0, 10.0, 400.0, 300.0),
        ] {
            assert_eq!(placed(kept, &screens), Some(kept));
        }
        let one = [rect(0.0, 0.0, 1920.0, 1040.0)];
        // The second screen was unplugged; the title above the screen; off to the left.
        for dropped in [
            rect(2000.0, 100.0, 400.0, 300.0),
            rect(100.0, -200.0, 400.0, 300.0),
            rect(-500.0, 100.0, 400.0, 300.0),
        ] {
            assert_eq!(placed(dropped, &one), None);
        }
        let anywhere = rect(-5000.0, 0.0, 10.0, 10.0);
        assert_eq!(placed(anywhere, &[]), Some(anywhere));
    }
}
