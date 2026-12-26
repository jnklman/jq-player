//! The main window's size and place between runs: size, place, maximized, full screen. Kept in [`FILE`] in the config
//! folder. A place no longer on any screen (a second screen gone) is dropped for the default: the window in the middle
//! of the main screen.
//!
//! Stored once the window stays still for a moment ([`SAVE_DELAY`]) through the settings' writer, off the UI thread,
//! and before the program ends ([`flush`]). A place that cannot be stored is not worth a notice.

use std::path::{Path, PathBuf};
use std::time::Duration;

use gpui_kit::{App, Bounds, Global, Pixels, Size, Task, Window, WindowBounds, point, px, size};
use jq_backend::writer::{Key, Writer};
use serde::{Deserialize, Serialize};

use crate::panel_windows::{placed, screens};

/// The file in the config folder.
pub const FILE: &str = "main-window.json";
/// The window's size on the first run.
pub const DEFAULT_SIZE: (f32, f32) = (1440.0, 900.0);
/// The smallest the window gets, where the screens have the room: every panel of the default layouts has its least size.
const MIN_SIZE: (f32, f32) = (1220.0, 690.0);
/// A move or resize is stored once it stays still this long, so dragging the window stores once.
const SAVE_DELAY: Duration = Duration::from_millis(400);

/// The window's place as stored, in logical pixels; for a maximized or full-screen window the place it goes back to.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Place {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    #[serde(default)]
    pub maximized: bool,
    #[serde(default)]
    pub fullscreen: bool,
}

/// The smallest the window gets on these `screens`: [`MIN_SIZE`], but no larger than any of them.
pub fn min_size(screens: &[Bounds<Pixels>]) -> Size<Pixels> {
    let least = size(px(MIN_SIZE.0), px(MIN_SIZE.1));
    screens.iter().fold(least, |least, screen| least.min(&screen.size))
}

impl Place {
    /// The place of a window that is at `bounds`.
    pub fn of(bounds: WindowBounds) -> Self {
        let rect = bounds.get_bounds();
        Self {
            x: rect.origin.x.into(),
            y: rect.origin.y.into(),
            width: rect.size.width.into(),
            height: rect.size.height.into(),
            maximized: matches!(bounds, WindowBounds::Maximized(_)),
            fullscreen: matches!(bounds, WindowBounds::Fullscreen(_)),
        }
    }

    /// Where the window opens, if its title row still lies on one of the `screens`; never smaller than
    /// [`min_size`].
    pub fn bounds(self, screens: &[Bounds<Pixels>]) -> Option<WindowBounds> {
        let finite = [self.x, self.y, self.width, self.height].iter().all(|value| value.is_finite());
        if !finite {
            return None;
        }
        let rect = Bounds::new(
            point(px(self.x), px(self.y)),
            size(px(self.width), px(self.height)).max(&min_size(screens)),
        );
        let rect = placed(rect, screens)?;
        Some(if self.fullscreen {
            WindowBounds::Fullscreen(rect)
        } else if self.maximized {
            WindowBounds::Maximized(rect)
        } else {
            WindowBounds::Windowed(rect)
        })
    }
}

/// The stored place in `file`, if there is a readable one.
pub fn load(file: &Path) -> Option<Place> {
    serde_json::from_slice(&std::fs::read(file).ok()?).ok()
}

/// Where the main window opens: where it was (stored in `file`) if that is still on a screen, else in the middle of
/// the main screen at [`DEFAULT_SIZE`].
pub fn initial(file: Option<&Path>, cx: &App) -> WindowBounds {
    file.and_then(load).and_then(|place| place.bounds(&screens(cx))).unwrap_or_else(|| {
        WindowBounds::Windowed(Bounds::centered(None, size(px(DEFAULT_SIZE.0), px(DEFAULT_SIZE.1)), cx))
    })
}

/// Whether the main window opens hidden and is shown by activating it. On Windows GPUI shows a window at its normal
/// size and maximizes it afterwards, so it flashes there for a few frames; opened hidden, activating it shows it
/// maximized at once (vendored `gpui_platform_windows`, `set_window_placement`). Elsewhere the system places it itself.
pub fn opens_hidden(bounds: WindowBounds) -> bool {
    cfg!(windows) && matches!(bounds, WindowBounds::Maximized(_))
}

/// Where the place goes and what is still waiting to be stored.
struct Keeper {
    file: PathBuf,
    writer: Writer,
    /// The newest place and the timer that stores it.
    pending: Option<(Place, Task<()>)>,
    /// The place last sent to be stored, so an unchanged one is not written again.
    stored: Option<Place>,
}

impl Global for Keeper {}

/// Keeps the main window's place in `file` from now on, written through `writer`; `None` (no config folder) keeps
/// nothing.
pub fn keep(file: Option<PathBuf>, writer: Writer, cx: &mut App) {
    if let Some(file) = file {
        let stored = load(&file);
        cx.set_global(Keeper { file, writer, pending: None, stored });
    }
}

/// The main window moved, was resized, maximized or put full screen: stored once it stays still.
pub fn moved(window: &Window, cx: &mut App) {
    // Minimized, Windows parks the window off every screen and reports it as not maximized: that is not where it
    // goes back to.
    let screens = screens(cx);
    if placed(window.bounds(), &screens).is_none() {
        return;
    }
    let place = Place::of(window.window_bounds());
    let Some(keeper) = cx.try_global::<Keeper>() else { return };
    if keeper.stored == Some(place) && keeper.pending.is_none() {
        return;
    }
    let timer = cx.spawn(async move |cx| {
        cx.background_executor().timer(SAVE_DELAY).await;
        cx.update(flush);
    });
    cx.global_mut::<Keeper>().pending = Some((place, timer));
}

/// Stores a place still waiting to be stored right away (into the writer, which the program flushes before it ends).
pub fn flush(cx: &mut App) {
    let Some(keeper) = cx.try_global::<Keeper>() else { return };
    if keeper.pending.is_none() {
        return;
    }
    let keeper = cx.global_mut::<Keeper>();
    let Some((place, _timer)) = keeper.pending.take() else { return };
    if keeper.stored == Some(place) {
        return;
    }
    keeper.stored = Some(place);
    let path = keeper.file.clone();
    keeper.writer.submit(Some(Key::new(path.clone(), "window")), move || {
        if let (Ok(json), Some(dir)) = (serde_json::to_vec_pretty(&place), path.parent()) {
            let _ = std::fs::create_dir_all(dir).and_then(|()| std::fs::write(&path, json));
        }
        Ok(())
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: f32, y: f32, width: f32, height: f32) -> Bounds<Pixels> {
        Bounds::new(point(px(x), px(y)), size(px(width), px(height)))
    }

    fn place(x: f32, y: f32, width: f32, height: f32) -> Place {
        Place { x, y, width, height, maximized: false, fullscreen: false }
    }

    #[test]
    fn a_place_round_trips_through_its_window_bounds() {
        let screens = [rect(0.0, 0.0, 1920.0, 1080.0)];
        for bounds in [
            WindowBounds::Windowed(rect(100.0, 50.0, 1300.0, 800.0)),
            WindowBounds::Maximized(rect(100.0, 50.0, 1300.0, 800.0)),
            WindowBounds::Fullscreen(rect(100.0, 50.0, 1300.0, 800.0)),
        ] {
            assert_eq!(Place::of(bounds).bounds(&screens), Some(bounds));
        }
    }

    #[test]
    fn a_place_off_every_screen_is_dropped() {
        let screens = [rect(0.0, 0.0, 1920.0, 1080.0), rect(1920.0, 0.0, 1920.0, 1080.0)];
        assert!(place(2000.0, 100.0, 1200.0, 800.0).bounds(&screens).is_some(), "on the second screen");
        assert_eq!(place(4000.0, 100.0, 1200.0, 800.0).bounds(&screens), None, "a third screen gone");
        assert_eq!(place(100.0, -500.0, 1200.0, 800.0).bounds(&screens), None, "title row above the screens");
        assert_eq!(place(f32::NAN, 0.0, 1200.0, 800.0).bounds(&screens), None);
    }

    #[test]
    fn a_place_is_never_smaller_than_the_window_may_be() {
        let screens = [rect(0.0, 0.0, 1920.0, 1080.0)];
        let opened = place(10.0, 10.0, 200.0, 100.0).bounds(&screens).unwrap().get_bounds();
        assert_eq!(opened.size, size(px(MIN_SIZE.0), px(MIN_SIZE.1)));
        // A small screen beside it: the window fits there too.
        let screens = [screens[0], rect(1920.0, 0.0, 1097.0, 617.0)];
        let opened = place(10.0, 10.0, 200.0, 100.0).bounds(&screens).unwrap().get_bounds();
        assert_eq!(opened.size, size(px(1097.0), px(617.0)));
    }

    #[test]
    fn the_default_layouts_fit_the_smallest_window() {
        use crate::layout::{Direction, Mode, default_layout};
        use crate::panels::PanelId;
        use crate::panes::{FitHeights, Needs, need};

        for mode in [Mode::Edit, Mode::Show] {
            // The transport in one row; the header and what the workspace leaves free around the panels.
            let needs = Needs { fit: FitHeights::from([(PanelId::Transport, 190.0)]), mode };
            let root = default_layout(mode).root;
            let width = need(&root, Direction::Horizontal, &needs).least + 40.0;
            let height = need(&root, Direction::Vertical, &needs).least + 51.0 + 32.0;
            assert!(width <= MIN_SIZE.0 && height <= MIN_SIZE.1, "{mode:?}: {width} x {height}");
        }
    }

    /// A move is written once the window stays still, and again only when the place changed.
    #[gpui_kit::test]
    fn a_moved_window_is_stored_once_it_stays_still(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::{AppContext as _, Empty, WindowOptions};

        let dir = jq_testdir::folder("jq-app-test");
        let file = dir.join("not-yet-made").join(FILE);
        let (writer, _writes) = Writer::spawn();
        cx.update(|cx| keep(Some(file.clone()), writer.clone(), cx));
        let bounds = WindowBounds::Windowed(rect(100.0, 80.0, 1000.0, 700.0));
        let options = WindowOptions { window_bounds: Some(bounds), ..Default::default() };
        cx.update(|cx| cx.open_window(options, |_, cx| cx.new(|_| Empty)).detach());
        // It opens on a later turn of the loop.
        cx.run_until_parked();
        let window = cx.update(|cx| cx.windows()[0]);
        cx.update_window(window, |_, window, cx| moved(window, cx)).unwrap();
        writer.flush(Duration::from_secs(5));
        assert_eq!(load(&file), None, "not while it may still move");
        cx.executor().advance_clock(SAVE_DELAY);
        cx.run_until_parked();
        writer.flush(Duration::from_secs(5));
        let stored = cx.update_window(window, |_, window, _| Place::of(window.window_bounds())).unwrap();
        assert_eq!(load(&file), Some(stored));
        // The same place again stores nothing new.
        std::fs::remove_file(&file).unwrap();
        cx.update_window(window, |_, window, cx| moved(window, cx)).unwrap();
        cx.update(flush);
        writer.flush(Duration::from_secs(5));
        assert_eq!(load(&file), None);
    }

    #[test]
    fn a_stored_place_reads_back_and_bad_files_are_ignored() {
        let dir = jq_testdir::folder("jq-app-test");
        let file = dir.join(FILE);
        let stored = Place { maximized: true, ..place(1.0, 2.0, 1000.0, 700.0) };
        std::fs::write(&file, serde_json::to_vec(&stored).unwrap()).unwrap();
        assert_eq!(load(&file), Some(stored));
        std::fs::write(&file, b"{").unwrap();
        assert_eq!(load(&file), None);
        std::fs::write(&file, br#"{"x":1,"y":2,"width":3,"height":4}"#).unwrap();
        assert_eq!(load(&file), Some(place(1.0, 2.0, 3.0, 4.0)), "the flags may be left out");
        assert_eq!(load(&dir.join("missing.json")), None);
    }
}
