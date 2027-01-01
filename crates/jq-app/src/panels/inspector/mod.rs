//! The inspector: the selected cue's fields, or the shared fields of several selected cues of the main list. Its head
//! shows "locked" in show mode and, for a sound cue with a file or a live cue, Preview / Stop (fire and forget; previewing never
//! touches the show, so it works in show mode too).
//!
//! It follows the selection: every other set of cues (or a cue of another type) gets a new [`InspectorBody`], so fields
//! always edit the cues they were made for. The body that goes is kept for one more frame: a field being typed in loses
//! the focus as it goes and commits to the cue it was made for.
//!
//! What is selected on the soundboard and is no cue (a button that starts one of the list, an empty cell, a page) has
//! fields of its own ([`board`]), and so has a bus opened from the mixer ([`bus`]).
//!
//! There is no boundary that keeps a failing field from taking the panel with it: a panic in GPUI takes the process
//! down, so the code must not panic.

mod board;
mod body;
mod bus;
mod busses;
mod control_main;
mod curves;
mod edit;
mod effect;
mod effect_state;
mod effects;
mod effects_tab;
mod fade_levels;
mod fades;
mod flow_tab;
mod goto;
mod header;
mod item_overrides;
mod live_main;
mod main_tab;
mod midi_fields;
mod normalization;
mod notes_tab;
mod notices;
mod osc_fields;
mod others_group;
mod playlist_main;
mod preset_box;
mod rows;
mod sound_main;
mod sound_tab;
mod tabs;
mod timecode;
mod trigger_tab;

use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::prelude::*;
use gpui_kit::{
    AnyEntity, AnyView, Context, Entity, Role, Subscription, TestSupportExt, Window, div, px, rgb,
};
use jq_core::Action;
use jq_core::keys::ControlAction;
use jq_show::{Cue, CueId, CueKind};

use board::BoardBody;
pub use body::InspectorBody;
use bus::BusBody;
pub use tabs::InspectorTab;

use super::PanelId;
use super::frame::{PanelFrame, empty_note};
use crate::assets::Icon;
use crate::i18n::t;
use crate::keys::bound_keys;
use crate::layout::Mode;
use crate::store::Store;
use crate::theme::{StyleExt, color, space, text};
use crate::widgets::{Tip, TipExt, icon, outline};

pub struct Inspector {
    store: Entity<Store>,
    body: Option<Entity<InspectorBody>>,
    /// Instead of `body`: what is selected on the soundboard and is no cue of its own.
    board: Option<Entity<BoardBody>>,
    /// Instead of either: the bus opened from the mixer.
    bus: Option<Entity<BusBody>>,
    /// The key of the cues the body was made for.
    key: String,
    /// The body that went last frame, until its fields have committed.
    retired: Option<AnyEntity>,
    /// The tab chosen last, shared by every body of the inspectors that follow the selection, or of those pinned to a
    /// cue (the group dialog's): the two choose theirs apart.
    remembered: Rc<Cell<InspectorTab>>,
    /// The one cue it shows (the group dialog's), instead of following the selection.
    pinned: Option<CueId>,
    _subscription: Subscription,
}

thread_local! {
    /// The tab chosen last, for the inspectors of the UI thread that follow the selection.
    static REMEMBERED: Rc<Cell<InspectorTab>> = Rc::new(Cell::new(InspectorTab::default()));
    /// The same for the pinned ones.
    static REMEMBERED_PINNED: Rc<Cell<InspectorTab>> = Rc::new(Cell::new(InspectorTab::default()));
}

impl Inspector {
    /// The inspector that follows the selection.
    pub fn new(store: Entity<Store>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self::with(store, None, window, cx)
    }

    /// The inspector of the one cue `id`, whatever is selected.
    pub fn pinned(store: Entity<Store>, id: CueId, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self::with(store, Some(id), window, cx)
    }

    fn with(
        store: Entity<Store>,
        pinned: Option<CueId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let subscription = cx.observe_in(&store, window, |this, _, window, cx| this.follow(window, cx));
        let mut inspector = Self {
            store,
            body: None,
            board: None,
            bus: None,
            key: String::new(),
            retired: None,
            remembered: if pinned.is_some() {
                REMEMBERED_PINNED.with(Rc::clone)
            } else {
                REMEMBERED.with(Rc::clone)
            },
            pinned,
            _subscription: subscription,
        };
        inspector.follow(window, cx);
        inspector
    }

    /// Shows the cue `id` from now on (an inspector made with [`Inspector::pinned`]).
    pub fn pin(&mut self, id: CueId, window: &mut Window, cx: &mut Context<Self>) {
        self.pinned = Some(id);
        self.follow(window, cx);
    }

    /// The cues to inspect: the pinned cue; else none for a bus; else the own cue of the button selected on the
    /// soundboard; else the selection of the main list if it has several, else the selected cue.
    fn cues(&self, store: &Store) -> Vec<Cue> {
        let Some(show) = store.show.as_ref() else {
            return Vec::new();
        };
        if let Some(id) = self.pinned {
            return show.cue(id).cloned().into_iter().collect();
        }
        if store.bus.is_some() {
            return Vec::new();
        }
        if store.board.is_some() {
            let own = store.picked_button().and_then(|(_, button)| button.own_cue());
            return own.cloned().into_iter().collect();
        }
        let ids = store.selected();
        if ids.len() > 1 {
            let many: Vec<Cue> = ids.iter().filter_map(|&id| show.cue(id)).cloned().collect();
            if many.len() > 1 {
                return many;
            }
        }
        store.selection.selected.and_then(|id| show.cue(id)).cloned().into_iter().collect()
    }

    /// A new body when the cues changed.
    fn follow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let cues = self.cues(self.store.read(cx));
        // What of the soundboard is no cue.
        let pick = self.store.read(cx).board.filter(|_| self.pinned.is_none() && cues.is_empty());
        let bus = self.store.read(cx).bus.clone().filter(|_| self.pinned.is_none());
        let key = match (&bus, pick) {
            (Some(bus), _) => format!("bus {bus}"),
            (None, Some(pick)) => format!("{pick:?}"),
            (None, None) => edit::key_of(&cues),
        };
        if key == self.key {
            return;
        }
        self.key = key;
        let body = self.body.take().map(Entity::into_any);
        let board = self.board.take().map(Entity::into_any);
        self.retired = body.or(board).or(self.bus.take().map(Entity::into_any));
        if let Some(bus) = bus {
            let store = self.store.clone();
            self.bus = Some(cx.new(|cx| BusBody::new(store, bus, cx)));
        } else if let Some(pick) = pick {
            let store = self.store.clone();
            self.board = Some(cx.new(|cx| BoardBody::new(store, pick, cx)));
        }
        if !cues.is_empty() {
            let (store, remembered) = (self.store.clone(), self.remembered.clone());
            self.body = Some(cx.new(|cx| InspectorBody::new(store, cues, remembered, window, cx)));
        }
        cx.notify();
    }

    /// The one cue the head offers to preview: a sound cue with a file or a live cue.
    fn previewable(&self, cx: &Context<Self>) -> Option<Cue> {
        let store = self.store.read(cx);
        let cues = self.cues(store);
        match cues.as_slice() {
            [cue] => {
                let sounds = matches!(cue.kind, CueKind::Sound(_) | CueKind::Live(_));
                (sounds && !cue.is_placeholder()).then(|| cue.clone())
            }
            _ => None,
        }
    }

    /// "locked" in show mode (a hint, the lock at 1.2 em) and Preview / Stop (an outline button, pressed while the cue
    /// is previewed).
    fn head_actions(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let store = self.store.read(cx);
        let locked = store.locked();
        // (While its files are copied a working copy is only held back.)
        let lock = (locked && !store.applying()).then(|| {
            div()
                .id("inspector-locked")
                .flex()
                .items_center()
                .gap(space(1.5))
                .whitespace_nowrap()
                .text(text::XS)
                .text_color(rgb(color::MUTED_FOREGROUND))
                .child(icon(Icon::Lock, px(14.4)))
                .child(t!("inspector.locked"))
                .with_tip(Tip::new(t!("inspector.locked_tip")))
                .test_support()
        });
        let preview = self.previewable(cx).map(|cue| {
            let store = self.store.read(cx);
            let playing = store.state.preview.as_ref().is_some_and(|preview| preview.cue == cue.id);
            let keys = store
                .show
                .as_ref()
                .map(|show| bound_keys(&show.view.settings.keys, &[ControlAction::Preview]))
                .unwrap_or_default();
            let (glyph, size, label) = if playing {
                (Icon::StopFill, 14.0, t!("type.stop"))
            } else {
                (Icon::SpeakerHighFill, 16.0, t!("action.preview"))
            };
            let tip = Tip::new(t!("inspector.preview_tip"));
            let tip = if keys.is_empty() { tip } else { tip.keys(keys) };
            let store = self.store.clone();
            let id = cue.id;
            outline("preview", true)
                .labelled_with(icon(glyph, px(size)), label)
                .toggled(playing)
                .on_click(move |_, _, cx| store.read(cx).act(Action::Preview(id)))
                .with_tip(tip)
        });
        // As tall as the Preview button with or without it, so the head keeps its height when the selection moves
        // between a sound cue and any other.
        div().flex().items_center().min_h(space(8.0)).gap(space(3.0)).children(lock).children(preview)
    }
}

impl Render for Inspector {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.retired.is_some() {
            // Drawn without it: its fields have their blur in this frame's draw; it goes once the draw is done.
            cx.spawn_in(window, async move |this, cx| {
                let _ = this.update(cx, |this, _| this.retired = None);
            })
            .detach();
        }
        // In show mode a click on a button plays it.
        let buttons = self
            .store
            .read(cx)
            .show
            .as_ref()
            .is_some_and(|show| show.mode() == Mode::Edit && !show.pages().is_empty());
        let empty = if buttons { t!("inspector.click_cue_or_button") } else { t!("inspector.click_cue") };
        let board = self.board.clone().map(AnyView::from);
        let shown = self.body.clone().map(AnyView::from).or(board).or(self.bus.clone().map(AnyView::from));
        let content = match shown {
            Some(body) => div().flex().flex_col().flex_1().min_h_0().child(body),
            // 13 px in `muted_foreground`, `space(4)` around it.
            None => div()
                .flex()
                .flex_col()
                .child(empty_note("inspector-empty", empty).role(Role::Label).test_support()),
        };
        // A pinned inspector is the group dialog's, on its card.
        let surface = if self.pinned.is_some() { color::CARD } else { color::BACKGROUND };
        PanelFrame::new(PanelId::Inspector.title())
            .when(self.pinned.is_none(), |frame| frame.panel(PanelId::Inspector))
            .on(surface)
            .actions(self.head_actions(cx))
            .child(content)
    }
}

#[cfg(test)]
mod tests;
