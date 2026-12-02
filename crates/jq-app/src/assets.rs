//! The app's own assets, embedded: the Phosphor icons the web UI uses (`~icons/ph/<name>`; the SVGs in `icons/`,
//! MIT, see `icons/Phosphor-LICENSE.txt`) and the app icon (`app/assets/app-icon.svg`). Every other path goes to
//! gpui-kit's bundle, so gpui-component keeps its icons.

use std::borrow::Cow;

use gpui_kit::component::IconNamed;
use gpui_kit::{AssetSource, Result, SharedString};

/// A Phosphor icon, named as in the web UI's imports (`~icons/ph/floppy-disk-bold` → `FloppyDisk`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    ArrowUUpLeft,
    ArrowUUpRight,
    ArrowsInSimple,
    ArrowsOutSimple,
    CaretDown,
    ClockCountdown,
    FloppyDisk,
    GearSix,
    Layout,
    LockSimple,
    Minus,
    Timer,
    X,
}

impl Icon {
    const ALL: [Icon; 13] = [
        Icon::ArrowUUpLeft,
        Icon::ArrowUUpRight,
        Icon::ArrowsInSimple,
        Icon::ArrowsOutSimple,
        Icon::CaretDown,
        Icon::ClockCountdown,
        Icon::FloppyDisk,
        Icon::GearSix,
        Icon::Layout,
        Icon::LockSimple,
        Icon::Minus,
        Icon::Timer,
        Icon::X,
    ];

    fn file(self) -> (&'static str, &'static [u8]) {
        macro_rules! ph {
            ($name:literal) => {
                (concat!("ph/", $name, ".svg"), include_bytes!(concat!("../icons/", $name, ".svg")))
            };
        }
        match self {
            Icon::ArrowUUpLeft => ph!("arrow-u-up-left-bold"),
            Icon::ArrowUUpRight => ph!("arrow-u-up-right-bold"),
            Icon::ArrowsInSimple => ph!("arrows-in-simple-bold"),
            Icon::ArrowsOutSimple => ph!("arrows-out-simple-bold"),
            Icon::CaretDown => ph!("caret-down-bold"),
            Icon::ClockCountdown => ph!("clock-countdown-bold"),
            Icon::FloppyDisk => ph!("floppy-disk-bold"),
            Icon::GearSix => ph!("gear-six-bold"),
            Icon::Layout => ph!("layout-bold"),
            Icon::LockSimple => ph!("lock-simple-bold"),
            Icon::Minus => ph!("minus-bold"),
            Icon::Timer => ph!("timer-bold"),
            Icon::X => ph!("x-bold"),
        }
    }
}

/// gpui-component's `Icon` draws it from its asset path.
impl IconNamed for Icon {
    fn path(self) -> SharedString {
        self.file().0.into()
    }
}

/// The app icon, in its colours (`img(APP_ICON)`).
pub const APP_ICON: &str = "jq/app-icon.svg";
const APP_ICON_SVG: &[u8] = include_bytes!("../../../app/assets/app-icon.svg");

/// The app's assets in front of gpui-kit's.
pub struct Assets;

impl Assets {
    fn own(path: &str) -> Option<&'static [u8]> {
        if path == APP_ICON {
            return Some(APP_ICON_SVG);
        }
        Icon::ALL.iter().map(|icon| icon.file()).find(|(file, _)| *file == path).map(|(_, bytes)| bytes)
    }
}

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        match Self::own(path) {
            Some(bytes) => Ok(Some(Cow::Borrowed(bytes))),
            None => gpui_kit::assets::Assets.load(path),
        }
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut paths = gpui_kit::assets::Assets.list(path)?;
        let own = Icon::ALL.iter().map(|icon| icon.file().0).chain([APP_ICON]);
        paths.extend(own.filter(|file| file.starts_with(path)).map(SharedString::from));
        Ok(paths)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_icon_loads_and_others_fall_through() {
        for icon in Icon::ALL {
            let bytes = Assets.load(icon.file().0).unwrap().unwrap();
            assert!(bytes.starts_with(b"<svg"), "{icon:?}");
        }
        assert!(Assets.load(APP_ICON).unwrap().is_some());
        assert!(Assets.list("ph/").unwrap().len() == Icon::ALL.len());
        // gpui-kit's own bundle is still there.
        assert!(Assets.list("icons/").unwrap().iter().any(|path| path.ends_with(".svg")));
    }
}
