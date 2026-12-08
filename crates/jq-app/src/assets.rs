//! The app's own assets, embedded: the Phosphor icons the web UI uses (`~icons/ph/<name>`; the SVGs in `icons/`,
//! MIT, see `icons/Phosphor-LICENSE.txt`) and the app icon (`icons/app-icon.svg`). Every other path goes to
//! gpui-kit's bundle, so gpui-component keeps its icons.

use std::borrow::Cow;

use gpui_kit::component::IconNamed;
use gpui_kit::{AssetSource, Result, SharedString};

/// A Phosphor icon, named as in the web UI's imports (`~icons/ph/floppy-disk-bold` → `FloppyDisk`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    ArrowClockwise,
    ArrowCounterClockwise,
    ArrowCounterClockwiseRegular,
    ArrowDown,
    ArrowElbowDownRight,
    ArrowElbowLeftUp,
    ArrowLineLeft,
    ArrowLineRight,
    ArrowLineDown,
    ArrowLineUp,
    Checks,
    PencilSimple,
    ArrowSquareIn,
    ArrowSquareOut,
    ArrowUUpLeft,
    ArrowUUpRight,
    ArrowUp,
    ArrowsInSimple,
    ArrowsLeftRight,
    ArrowsOutLineHorizontal,
    ArrowsOutSimple,
    Books,
    Broadcast,
    Broom,
    CaretDown,
    CaretRight,
    CaretUp,
    CircleNotch,
    Check,
    Clipboard,
    ClockCountdown,
    Copy,
    Crosshair,
    CursorClick,
    DotsSixVertical,
    FileDashed,
    FilePlus,
    FilmSlate,
    FloppyDisk,
    FloppyDiskBack,
    FolderOpen,
    Gauge,
    GearSix,
    Hourglass,
    Info,
    Layout,
    Link,
    LinkSimple,
    LinkSimpleBreak,
    ListNumbers,
    Lock,
    LockSimple,
    MagnifyingGlass,
    MagnifyingGlassMinus,
    MagnifyingGlassPlus,
    Minus,
    MouseScroll,
    Network,
    Pause,
    PauseFill,
    PianoKeys,
    PianoKeysBold,
    PlayFill,
    Playlist,
    Plus,
    Power,
    Repeat,
    RowsPlusBottom,
    Scissors,
    SelectionPlus,
    SelectionSlash,
    SignOut,
    SkipBackFill,
    SkipForward,
    SkipForwardFill,
    SlidersHorizontal,
    SpeakerHigh,
    SpeakerHighFill,
    Stack,
    StopFill,
    Swap,
    TextB,
    TextItalic,
    TextStrikethrough,
    TextUnderline,
    Textbox,
    Timer,
    Trash,
    Warning,
    WarningFill,
    Waveform,
    ArrowsSplit,
    BooksRegular,
    BroadcastRegular,
    CursorClickRegular,
    DeviceTablet,
    Keyboard,
    Play,
    SpeakerHifi,
    WaveformRegular,
    ArrowCircleUp,
    CheckCircle,
    ClockCounterClockwise,
    SquaresFour,
    Star,
    StarFill,
    X,
}

impl Icon {
    const ALL: [Icon; 107] = [
        Icon::ArrowClockwise,
        Icon::ArrowCounterClockwise,
        Icon::ArrowCounterClockwiseRegular,
        Icon::ArrowElbowDownRight,
        Icon::ArrowElbowLeftUp,
        Icon::ArrowLineLeft,
        Icon::ArrowLineRight,
        Icon::ArrowLineDown,
        Icon::ArrowLineUp,
        Icon::Checks,
        Icon::PencilSimple,
        Icon::ArrowSquareIn,
        Icon::ArrowSquareOut,
        Icon::ArrowUUpLeft,
        Icon::ArrowUUpRight,
        Icon::ArrowsInSimple,
        Icon::ArrowsLeftRight,
        Icon::ArrowsOutLineHorizontal,
        Icon::ArrowsOutSimple,
        Icon::Books,
        Icon::Broadcast,
        Icon::Broom,
        Icon::CaretDown,
        Icon::CaretRight,
        Icon::CaretUp,
        Icon::ArrowDown,
        Icon::ArrowUp,
        Icon::CircleNotch,
        Icon::Check,
        Icon::Clipboard,
        Icon::ClockCountdown,
        Icon::Copy,
        Icon::Crosshair,
        Icon::CursorClick,
        Icon::DotsSixVertical,
        Icon::FileDashed,
        Icon::FilePlus,
        Icon::FilmSlate,
        Icon::FloppyDisk,
        Icon::FloppyDiskBack,
        Icon::FolderOpen,
        Icon::Gauge,
        Icon::GearSix,
        Icon::Hourglass,
        Icon::Info,
        Icon::Layout,
        Icon::Link,
        Icon::LinkSimple,
        Icon::LinkSimpleBreak,
        Icon::ListNumbers,
        Icon::Lock,
        Icon::LockSimple,
        Icon::MagnifyingGlass,
        Icon::MagnifyingGlassMinus,
        Icon::MagnifyingGlassPlus,
        Icon::Minus,
        Icon::MouseScroll,
        Icon::Network,
        Icon::Pause,
        Icon::PauseFill,
        Icon::PianoKeys,
        Icon::PianoKeysBold,
        Icon::PlayFill,
        Icon::Playlist,
        Icon::Plus,
        Icon::Power,
        Icon::Repeat,
        Icon::RowsPlusBottom,
        Icon::Scissors,
        Icon::SelectionPlus,
        Icon::SelectionSlash,
        Icon::SignOut,
        Icon::SkipBackFill,
        Icon::SkipForward,
        Icon::SkipForwardFill,
        Icon::SlidersHorizontal,
        Icon::SpeakerHigh,
        Icon::SpeakerHighFill,
        Icon::Stack,
        Icon::StopFill,
        Icon::Swap,
        Icon::TextB,
        Icon::TextItalic,
        Icon::TextStrikethrough,
        Icon::TextUnderline,
        Icon::Textbox,
        Icon::Timer,
        Icon::Trash,
        Icon::Warning,
        Icon::WarningFill,
        Icon::Waveform,
        Icon::ArrowsSplit,
        Icon::BooksRegular,
        Icon::BroadcastRegular,
        Icon::CursorClickRegular,
        Icon::DeviceTablet,
        Icon::Keyboard,
        Icon::Play,
        Icon::SpeakerHifi,
        Icon::WaveformRegular,
        Icon::ArrowCircleUp,
        Icon::CheckCircle,
        Icon::ClockCounterClockwise,
        Icon::SquaresFour,
        Icon::Star,
        Icon::StarFill,
        Icon::X,
    ];

    fn file(self) -> (&'static str, &'static [u8]) {
        macro_rules! ph {
            ($name:literal) => {
                (concat!("ph/", $name, ".svg"), include_bytes!(concat!("../icons/", $name, ".svg")))
            };
        }
        match self {
            Icon::ArrowsSplit => ph!("arrows-split"),
            Icon::ArrowCounterClockwiseRegular => ph!("arrow-counter-clockwise"),
            Icon::BooksRegular => ph!("books"),
            Icon::BroadcastRegular => ph!("broadcast"),
            Icon::CursorClickRegular => ph!("cursor-click"),
            Icon::DeviceTablet => ph!("device-tablet"),
            Icon::Keyboard => ph!("keyboard"),
            Icon::Play => ph!("play"),
            Icon::SpeakerHifi => ph!("speaker-hifi"),
            Icon::WaveformRegular => ph!("waveform"),
            Icon::ArrowLineLeft => ph!("arrow-line-left-bold"),
            Icon::ArrowLineRight => ph!("arrow-line-right-bold"),
            Icon::ArrowLineDown => ph!("arrow-line-down-bold"),
            Icon::ArrowLineUp => ph!("arrow-line-up-bold"),
            Icon::Checks => ph!("checks-bold"),
            Icon::PencilSimple => ph!("pencil-simple-bold"),
            Icon::ArrowsOutLineHorizontal => ph!("arrows-out-line-horizontal-bold"),
            Icon::MagnifyingGlassMinus => ph!("magnifying-glass-minus-bold"),
            Icon::MagnifyingGlassPlus => ph!("magnifying-glass-plus-bold"),
            Icon::MouseScroll => ph!("mouse-scroll-bold"),
            Icon::SkipBackFill => ph!("skip-back-fill"),
            Icon::SkipForwardFill => ph!("skip-forward-fill"),
            Icon::Crosshair => ph!("crosshair-bold"),
            Icon::ArrowClockwise => ph!("arrow-clockwise-bold"),
            Icon::ArrowCounterClockwise => ph!("arrow-counter-clockwise-bold"),
            Icon::ArrowElbowDownRight => ph!("arrow-elbow-down-right-bold"),
            Icon::ArrowSquareIn => ph!("arrow-square-in-bold"),
            Icon::ArrowSquareOut => ph!("arrow-square-out-bold"),
            Icon::ArrowUUpLeft => ph!("arrow-u-up-left-bold"),
            Icon::ArrowUUpRight => ph!("arrow-u-up-right-bold"),
            Icon::ArrowsInSimple => ph!("arrows-in-simple-bold"),
            Icon::ArrowsLeftRight => ph!("arrows-left-right-bold"),
            Icon::ArrowsOutSimple => ph!("arrows-out-simple-bold"),
            Icon::Books => ph!("books-bold"),
            Icon::Broadcast => ph!("broadcast-bold"),
            Icon::Broom => ph!("broom-bold"),
            Icon::CaretDown => ph!("caret-down-bold"),
            Icon::CaretRight => ph!("caret-right-bold"),
            Icon::CaretUp => ph!("caret-up-bold"),
            Icon::ArrowDown => ph!("arrow-down-bold"),
            Icon::ArrowUp => ph!("arrow-up-bold"),
            Icon::CircleNotch => ph!("circle-notch-bold"),
            Icon::ArrowElbowLeftUp => ph!("arrow-elbow-left-up-bold"),
            Icon::Check => ph!("check-bold"),
            Icon::Clipboard => ph!("clipboard-bold"),
            Icon::ClockCountdown => ph!("clock-countdown-bold"),
            Icon::Copy => ph!("copy-bold"),
            Icon::CursorClick => ph!("cursor-click-bold"),
            Icon::DotsSixVertical => ph!("dots-six-vertical"),
            Icon::FileDashed => ph!("file-dashed-bold"),
            Icon::FilePlus => ph!("file-plus-bold"),
            Icon::FilmSlate => ph!("film-slate-bold"),
            Icon::FloppyDisk => ph!("floppy-disk-bold"),
            Icon::FloppyDiskBack => ph!("floppy-disk-back-bold"),
            Icon::FolderOpen => ph!("folder-open-bold"),
            Icon::Gauge => ph!("gauge-bold"),
            Icon::GearSix => ph!("gear-six-bold"),
            Icon::Hourglass => ph!("hourglass-bold"),
            Icon::Info => ph!("info-bold"),
            Icon::Layout => ph!("layout-bold"),
            Icon::Link => ph!("link-bold"),
            Icon::LinkSimple => ph!("link-simple-bold"),
            Icon::LinkSimpleBreak => ph!("link-simple-break-bold"),
            Icon::ListNumbers => ph!("list-numbers-bold"),
            Icon::Lock => ph!("lock-bold"),
            Icon::LockSimple => ph!("lock-simple-bold"),
            Icon::MagnifyingGlass => ph!("magnifying-glass"),
            Icon::Minus => ph!("minus-bold"),
            Icon::Network => ph!("network-bold"),
            Icon::Pause => ph!("pause-bold"),
            Icon::PauseFill => ph!("pause-fill"),
            Icon::PianoKeys => ph!("piano-keys"),
            Icon::PianoKeysBold => ph!("piano-keys-bold"),
            Icon::PlayFill => ph!("play-fill"),
            Icon::Playlist => ph!("playlist-bold"),
            Icon::Plus => ph!("plus-bold"),
            Icon::Power => ph!("power-bold"),
            Icon::Repeat => ph!("repeat-bold"),
            Icon::RowsPlusBottom => ph!("rows-plus-bottom-bold"),
            Icon::Scissors => ph!("scissors-bold"),
            Icon::SelectionPlus => ph!("selection-plus-bold"),
            Icon::SelectionSlash => ph!("selection-slash-bold"),
            Icon::SignOut => ph!("sign-out-bold"),
            Icon::SkipForward => ph!("skip-forward-bold"),
            Icon::SlidersHorizontal => ph!("sliders-horizontal-bold"),
            Icon::SpeakerHigh => ph!("speaker-high-bold"),
            Icon::SpeakerHighFill => ph!("speaker-high-fill"),
            Icon::Stack => ph!("stack-bold"),
            Icon::StopFill => ph!("stop-fill"),
            Icon::Swap => ph!("swap-bold"),
            Icon::TextB => ph!("text-b"),
            Icon::TextItalic => ph!("text-italic"),
            Icon::TextStrikethrough => ph!("text-strikethrough"),
            Icon::TextUnderline => ph!("text-underline"),
            Icon::Textbox => ph!("textbox-bold"),
            Icon::Timer => ph!("timer-bold"),
            Icon::Trash => ph!("trash-bold"),
            Icon::Warning => ph!("warning-bold"),
            Icon::WarningFill => ph!("warning-fill"),
            Icon::Waveform => ph!("waveform-bold"),
            Icon::ArrowCircleUp => ph!("arrow-circle-up-bold"),
            Icon::CheckCircle => ph!("check-circle-bold"),
            Icon::ClockCounterClockwise => ph!("clock-counter-clockwise-bold"),
            Icon::SquaresFour => ph!("squares-four-bold"),
            Icon::Star => ph!("star-bold"),
            Icon::StarFill => ph!("star-fill"),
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
const APP_ICON_SVG: &[u8] = include_bytes!("../icons/app-icon.svg");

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
