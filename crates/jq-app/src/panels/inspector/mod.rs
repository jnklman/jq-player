//! The inspector (`app/src/components/inspector/Inspector.svelte`): the selected cue's fields, or the shared fields
//! of several selected cues of the main list. Its head shows "locked" in show mode and, for a sound cue with a
//! file, Preview / Stop (fire and forget; previewing never touches the show, so it works in show mode too).
//!
//! It follows the selection: every other set of cues (or a cue of another type) gets a new [`InspectorBody`], so
//! fields always edit the cues they were made for. The body that goes is kept for one more frame: a field being
//! typed in loses the focus as it goes and commits to the cue it was made for (the web UI blurs it first).
//!
//! The web UI's error boundary around the body (a failing field must not take the panel with it) has no native
//! equivalent: a panic in GPUI takes the process down, so the native code must not panic instead.
//!
//! Step 1 of the port: the shell (head, header, notices, tabs, rows); see `crates/jq-app/PORTING.md` for what is
//! still open.

mod body;
mod control_main;
mod edit;
mod effect;
mod fades;
mod flow_tab;
mod goto;
mod header;
mod item_overrides;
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
mod trigger_tab;

use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::prelude::*;
use gpui_kit::{Context, Entity, Role, Subscription, TestSupportExt, Window, div, px, rgb};
use jq_core::Action;
use jq_core::keys::ControlAction;
use jq_show::{Cue, CueId, CueKind};

pub use body::InspectorBody;
pub use tabs::InspectorTab;

use super::PanelId;
use super::frame::PanelFrame;
use crate::assets::Icon;
use crate::cue::is_placeholder;
use crate::i18n::t;
use crate::keys::bound_keys;
use crate::layout::Mode;
use crate::store::Store;
use crate::theme::{StyleExt, color, space, text};
use crate::widgets::{Tip, TipExt, icon, outline, outline_content};

pub struct Inspector {
    store: Entity<Store>,
    body: Option<Entity<InspectorBody>>,
    /// The key of the cues the body was made for.
    key: String,
    /// The body that went last frame, until its fields have committed.
    retired: Option<Entity<InspectorBody>>,
    /// The tab chosen last, shared by every body of every inspector (`inspectorView.tab`).
    remembered: Rc<Cell<InspectorTab>>,
    /// The one cue it shows (`cueId`, the group dialog's), instead of following the selection.
    pinned: Option<CueId>,
    _subscription: Subscription,
}

thread_local! {
    /// The tab chosen last (`inspectorView`), for every inspector of the UI thread.
    static REMEMBERED: Rc<Cell<InspectorTab>> = Rc::new(Cell::new(InspectorTab::default()));
}

impl Inspector {
    /// The inspector that follows the selection.
    pub fn new(store: Entity<Store>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self::with(store, None, window, cx)
    }

    /// The inspector of the one cue `id`, whatever is selected (`cueId`).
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
            key: String::new(),
            retired: None,
            remembered: REMEMBERED.with(Rc::clone),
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

    /// The cues to inspect: the pinned cue; else the selection of the main list if it has several, else the
    /// selected cue (`cues`).
    fn cues(&self, store: &Store) -> Vec<Cue> {
        let Some(show) = store.show.as_ref() else {
            return Vec::new();
        };
        if let Some(id) = self.pinned {
            return show.cue(id).cloned().into_iter().collect();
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

    /// A new body when the cues changed (`{#key key}`).
    fn follow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let cues = self.cues(self.store.read(cx));
        let key = edit::key_of(&cues);
        if key == self.key {
            return;
        }
        self.key = key;
        self.retired = self.body.take();
        if !cues.is_empty() {
            let (store, remembered) = (self.store.clone(), self.remembered.clone());
            self.body = Some(cx.new(|cx| InspectorBody::new(store, cues, remembered, window, cx)));
        }
        cx.notify();
    }

    /// The one sound cue with a file the head offers to preview.
    fn previewable(&self, cx: &Context<Self>) -> Option<Cue> {
        let store = self.store.read(cx);
        let cues = self.cues(store);
        match cues.as_slice() {
            [cue] if matches!(cue.kind, CueKind::Sound(_)) && !is_placeholder(cue) => Some(cue.clone()),
            _ => None,
        }
    }

    /// "locked" in show mode (`hint flex items-center gap-1.5 whitespace-nowrap`, the lock at 1.2 em) and Preview /
    /// Stop (`buttonVariants()`, pressed while the cue is previewed).
    fn head_actions(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let store = self.store.read(cx);
        let locked = store.show.as_ref().is_some_and(|show| show.mode() == Mode::Show);
        let lock = locked.then(|| {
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
                .accessibility_label(label.clone())
                .toggled(playing)
                .on_click(move |_, _, cx| store.read(cx).act(Action::Preview(id)))
                .child(outline_content().child(icon(glyph, px(size))).child(label))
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
        let content = match &self.body {
            Some(body) => div().flex().flex_col().flex_1().min_h_0().child(body.clone()),
            // `empty`: `p-4 text-[13px] text-muted-foreground`.
            None => div().flex().flex_col().child(
                div()
                    .id("inspector-empty")
                    .role(Role::Label)
                    .p(space(4.0))
                    .text(text::arbitrary(13.0))
                    .text_color(rgb(color::MUTED_FOREGROUND))
                    .child(t!("inspector.click_cue"))
                    .test_support(),
            ),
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
