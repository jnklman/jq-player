//! The panels of the main view (`app/src/components/layout/panels.ts`). A panel is a view of its own, built on
//! [`frame::PanelFrame`]; the workspace places it by its [`PanelId`].

pub mod active;
pub mod cues;
pub mod frame;
pub mod inspector;
pub mod playhead;
pub mod stopwatches;
pub mod transport;

use crate::i18n::t;

/// A panel of the main view.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PanelId {
    Transport,
    Cues,
    Active,
    Inspector,
    Playhead,
    Stopwatches,
}

impl PanelId {
    /// In the web UI's order, which is the order of the "View" menu.
    pub const ALL: [PanelId; 6] = [
        PanelId::Transport,
        PanelId::Cues,
        PanelId::Active,
        PanelId::Inspector,
        PanelId::Playhead,
        PanelId::Stopwatches,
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
