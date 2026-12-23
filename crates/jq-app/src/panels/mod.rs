//! The panels of the main view. A panel is a view of its own, built on [`frame::PanelFrame`]; the workspace places it
//! by its [`PanelId`].

pub mod active;
pub mod board;
pub mod commands;
pub mod cues;
pub mod frame;
pub mod inspector;
pub mod mixer;
pub mod playhead;
pub mod stopwatches;
pub mod transport;

use gpui_kit::{AnyView, App, AppContext, Entity, Window};
use jq_core::keys::ControlAction;

use crate::i18n::t;
use crate::store::Store;

/// A panel of the main view.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PanelId {
    Transport,
    Cues,
    Active,
    Inspector,
    Playhead,
    Stopwatches,
    Soundboard,
    Mixer,
    Commands,
}

impl PanelId {
    /// In the order of the "View" menu.
    pub const ALL: [PanelId; 9] = [
        PanelId::Transport,
        PanelId::Cues,
        PanelId::Active,
        PanelId::Inspector,
        PanelId::Playhead,
        PanelId::Stopwatches,
        PanelId::Soundboard,
        PanelId::Mixer,
        PanelId::Commands,
    ];

    /// The id in stored layouts; never rename.
    pub fn key(self) -> &'static str {
        match self {
            PanelId::Transport => "transport",
            PanelId::Cues => "cues",
            PanelId::Active => "active",
            PanelId::Inspector => "inspector",
            PanelId::Playhead => "playhead",
            PanelId::Stopwatches => "stopwatches",
            PanelId::Soundboard => "soundboard",
            PanelId::Mixer => "mixer",
            PanelId::Commands => "commands",
        }
    }

    pub fn from_key(key: &str) -> Option<PanelId> {
        PanelId::ALL.into_iter().find(|id| id.key() == key)
    }

    /// Name in the "View" menu and the panel's title row.
    pub fn title(self) -> String {
        match self {
            PanelId::Transport => t!("transport.title"),
            PanelId::Cues => t!("cuelist.title"),
            PanelId::Active => t!("active.title"),
            PanelId::Inspector => t!("inspector.title"),
            PanelId::Playhead => t!("playhead.title"),
            PanelId::Stopwatches => t!("stopwatches.title"),
            PanelId::Soundboard => t!("board.title"),
            PanelId::Mixer => t!("mixer.title"),
            PanelId::Commands => t!("command.title"),
        }
    }

    /// The shortcut action that shows or hides it.
    pub fn toggle(self) -> ControlAction {
        match self {
            PanelId::Transport => ControlAction::ToggleTransport,
            PanelId::Cues => ControlAction::ToggleCues,
            PanelId::Active => ControlAction::ToggleActive,
            PanelId::Inspector => ControlAction::ToggleInspector,
            PanelId::Playhead => ControlAction::TogglePlayhead,
            PanelId::Stopwatches => ControlAction::ToggleStopwatches,
            PanelId::Soundboard => ControlAction::ToggleSoundboard,
            PanelId::Mixer => ControlAction::ToggleMixer,
            PanelId::Commands => ControlAction::ToggleCommands,
        }
    }

    /// Least width (px) the layout gives the panel where the window has room for it.
    pub fn min_width(self) -> Option<f32> {
        match self {
            // Wide enough for the rows' columns without scrolling sideways.
            PanelId::Cues => Some(720.0),
            _ => None,
        }
    }
}

/// A new view of panel `id`, for the main window's workspace or a panel window.
pub fn view(id: PanelId, store: &Entity<Store>, window: &mut Window, cx: &mut App) -> AnyView {
    let store = store.clone();
    match id {
        PanelId::Transport => cx.new(|cx| transport::Transport::new(store, cx)).into(),
        PanelId::Cues => cx.new(|cx| cues::CueList::new(store, window, cx)).into(),
        PanelId::Active => cx.new(|cx| active::ActiveCues::new(store, cx)).into(),
        PanelId::Playhead => cx.new(|cx| playhead::PlayheadCue::new(store, cx)).into(),
        PanelId::Stopwatches => cx.new(|cx| stopwatches::StopwatchesPanel::new(store, cx)).into(),
        PanelId::Soundboard => cx.new(|cx| board::Soundboard::new(store, window, cx)).into(),
        PanelId::Mixer => cx.new(|cx| mixer::Mixer::new(store, window, cx)).into(),
        PanelId::Commands => cx.new(|cx| commands::CommandLine::new(store, window, cx)).into(),
        PanelId::Inspector => cx.new(|cx| inspector::Inspector::new(store, window, cx)).into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_go_back_and_forth() {
        for id in PanelId::ALL {
            assert_eq!(PanelId::from_key(id.key()), Some(id));
        }
        assert_eq!(PanelId::from_key("nope"), None);
    }

    #[test]
    fn every_panel_has_a_title() {
        for id in PanelId::ALL {
            assert!(!id.title().contains('.'), "{id:?}: {}", id.title());
        }
    }
}
