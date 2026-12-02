//! A panel whose region is not ported yet: its frame and title only.

use gpui_kit::prelude::*;
use gpui_kit::{Context, Window};

use super::PanelId;
use super::frame::PanelFrame;

pub struct NotYet {
    id: PanelId,
}

impl NotYet {
    pub fn new(id: PanelId) -> Self {
        Self { id }
    }
}

impl Render for NotYet {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        PanelFrame::new(self.id.title())
    }
}
