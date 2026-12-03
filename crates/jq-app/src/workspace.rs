//! The main view's panels (`app/src/components/layout/Workspace.svelte`, `LayoutTree.svelte`), placed by the
//! layout of the current mode. Every panel's view lives as long as the window, so a panel keeps its state (its
//! scroll position, say) when the layout changes. A pane given 0 % is as large as its panel needs.

use std::collections::HashMap;

use gpui_kit::prelude::*;
use gpui_kit::{AnyView, Context, Entity, Window, div, px};

use crate::layout::{Direction, Node};
use crate::panels::PanelId;
use crate::panels::active::ActiveCues;
use crate::panels::cues::CueList;
use crate::panels::inspector::Inspector;
use crate::panels::playhead::PlayheadCue;
use crate::panels::stopwatches::StopwatchesPanel;
use crate::panels::transport::Transport;
use crate::store::Store;
use crate::theme::space;

/// Room between two panes, where the web UI has its divider (`HANDLE_PX`).
const HANDLE: f32 = 16.0;

pub struct Workspace {
    store: Entity<Store>,
    panels: HashMap<PanelId, AnyView>,
}

impl Workspace {
    pub fn new(store: Entity<Store>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.observe(&store, |_, _, cx| cx.notify()).detach();
        let panels = PanelId::ALL
            .into_iter()
            .map(|id| {
                let view: AnyView = match id {
                    PanelId::Transport => cx.new(|cx| Transport::new(store.clone(), cx)).into(),
                    PanelId::Cues => cx.new(|cx| CueList::new(store.clone(), window, cx)).into(),
                    PanelId::Active => cx.new(|cx| ActiveCues::new(store.clone(), cx)).into(),
                    PanelId::Playhead => cx.new(|cx| PlayheadCue::new(store.clone(), cx)).into(),
                    PanelId::Stopwatches => cx.new(|cx| StopwatchesPanel::new(store.clone(), cx)).into(),
                    PanelId::Inspector => cx.new(|cx| Inspector::new(store.clone(), window, cx)).into(),
                };
                (id, view)
            })
            .collect();
        Self { store, panels }
    }

    fn node(&self, node: &Node) -> gpui_kit::AnyElement {
        match node {
            Node::Panel(id) => {
                div().size_full().flex().flex_col().children(self.panels.get(id).cloned()).into_any_element()
            }
            Node::Split { direction, children, sizes } => {
                let split = match direction {
                    Direction::Horizontal => div().flex().flex_row(),
                    Direction::Vertical => div().flex().flex_col(),
                };
                split
                    .size_full()
                    .min_h_0()
                    .min_w_0()
                    .gap(px(HANDLE))
                    .children(children.iter().zip(sizes).map(|(child, &size)| {
                        let pane = div().flex().flex_col().min_h_0().min_w_0();
                        let pane = if size > 0.0 {
                            let mut pane = pane.flex_basis(px(0.0));
                            pane.style().flex_grow = Some(size as f32);
                            pane.style().flex_shrink = Some(1.0);
                            pane
                        } else {
                            pane.flex_none()
                        };
                        let least = least_width(child);
                        pane.when(*direction == Direction::Horizontal && least > 0.0, |pane| {
                            pane.min_w(px(least))
                        })
                        .child(self.node(child))
                    }))
                    .into_any_element()
            }
        }
    }
}

/// Least width (px) of a part of the layout: side by side the widths add up, stacked the largest counts.
fn least_width(node: &Node) -> f32 {
    match node {
        Node::Panel(id) => id.min_width().unwrap_or(0.0),
        Node::Split { direction, children, .. } => {
            let parts = children.iter().map(least_width);
            match direction {
                Direction::Horizontal => parts.sum::<f32>() + HANDLE * (children.len() - 1) as f32,
                Direction::Vertical => parts.fold(0.0, f32::max),
            }
        }
    }
}

impl Render for Workspace {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let root = self.store.read(cx).layout.root.clone();
        div().flex_1().min_h_0().px(space(5.0)).py(space(4.0)).child(self.node(&root))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::{Mode, default_layout, panel, split};

    #[test]
    fn the_cue_list_keeps_its_least_width_beside_other_panels() {
        // The cue list plus the divider to the panels beside it.
        assert_eq!(least_width(&default_layout(Mode::Show).root), 720.0 + HANDLE);
        let side_by_side =
            split(Direction::Horizontal, [(panel(PanelId::Cues), 50.0), (panel(PanelId::Cues), 50.0)]);
        assert_eq!(least_width(&side_by_side), 2.0 * 720.0 + HANDLE);
    }
}
