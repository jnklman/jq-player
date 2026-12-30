//! The fields of one cue (or of several cues) under a fixed head, in tabs that every cue type has in the same order.
//! The inspector makes a new body for every other set of cues (or another type), so the fields always edit the cues
//! they were made for; a body keeps following its own cues in the show (not the selection), and keeps the last ones
//! when they are gone or changed type.
//!
//! Under the head ([`super::header`]): the preview's progress, the notices ([`super::notices`]), the tab bar and the
//! tab's rows in a scroll area (hover scrollbar), all disabled in show mode. A notice with a place opens its tab,
//! scrolls its row into the middle and highlights it.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Instant;

use gpui_kit::Focusable;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, Entity, Pixels, Role, ScrollHandle, Subscription, TestSupportExt, TextAlign,
    Window, div, point, px, rgb,
};
use jq_backend::backend::Request;
use jq_backend::session::EditOp;
use jq_show::{Cue, CueId};

use super::edit::{CueEdit, Outcome, Patch};
use super::effects::{ChainView, Chains};
use super::rows::{Places, Reveal, Rows, Setter, groups};
use super::tabs::{
    InspectorTab, Notice, TabDef, inspector_tabs, notices_of, problem_tabs, shown_tab, tab_bar,
};
use super::{effect_state, effects_tab, flow_tab, main_tab, notes_tab, notices, sound_tab, trigger_tab};
use crate::commands;
use crate::cue::linked_cues;
use crate::i18n::t;
use crate::layout::Mode;
use crate::model::CueInfo;
use crate::store::Store;
use crate::theme::{color, radius, space};
use crate::widgets::{
    Glider, HoverBar, Part, Tip, TipExt, duration_for, fill_bar, measured_width, scroll_area, sends_on_blur,
    show_placeholder,
};

/// The panel's padding on both sides together, which the rows' width query leaves out.
const PADDING: Pixels = px(32.0);

/// A field a notice reveals, and whether its tab has been drawn since it was asked for.
#[derive(Clone, Copy)]
struct Pending {
    field: &'static str,
    drawn: bool,
}

pub struct InspectorBody {
    pub(super) store: Entity<Store>,
    pub(super) edit: CueEdit,
    /// The tab chosen last, shared by every body.
    remembered: Rc<Cell<InspectorTab>>,
    pub(super) number: Entity<InputState>,
    pub(super) title: Entity<InputState>,
    pub(super) script: Entity<InputState>,
    /// The note of the flag.
    pub(super) flag: Entity<InputState>,
    /// The texts last put into the number, title, script and flag fields (another one was typed, not yet committed).
    synced: [String; 4],
    /// The notice box is open.
    pub(super) notices_open: bool,
    scroll: ScrollHandle,
    bar: HoverBar,
    tabs_scroll: ScrollHandle,
    /// The tab whose button was last scrolled into view.
    scrolled_tab: Option<InspectorTab>,
    /// The tab panel's width as last drawn.
    width: Option<Pixels>,
    places: Places,
    /// A field to reveal once its row was drawn.
    pending: Option<Pending>,
    pub(super) reveal: Option<Reveal>,
    serial: usize,
    glider: Glider,
    /// The cue a MIDI control is learned for while its trigger tab shows.
    learning_for: Option<CueId>,
    /// Where a cue made from a library preset came from, made once one is shown.
    preset_box: Option<Entity<super::preset_box::PresetBox>>,
    /// The effects of the cues, made once their tab is shown.
    chain: Option<Entity<ChainView>>,
    _subscriptions: Vec<Subscription>,
}

impl InspectorBody {
    /// The view of `chains`, made once one is shown.
    fn chain(&mut self, chains: Chains, rows: &Rows, cx: &mut Context<Self>) -> AnyElement {
        let store = self.store.clone();
        let view = self.chain.get_or_insert_with(|| cx.new(|_| ChainView::new(store)));
        view.update(cx, |view, _| view.show(chains, rows.clone()));
        view.clone().into_any_element()
    }

    /// A body for `cues` (one, or several of the main list).
    pub fn new(
        store: Entity<Store>,
        cues: Vec<Cue>,
        remembered: Rc<Cell<InspectorTab>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let locked = store.read(cx).locked();
        let edit = CueEdit::new(cues, locked);
        let number = cx.new(|cx| {
            let mut input = InputState::new(window, cx);
            input.set_text_align(TextAlign::Center, cx);
            input
        });
        let title = cx.new(|cx| InputState::new(window, cx));
        let script = cx.new(|cx| InputState::new(window, cx));
        let flag = cx.new(|cx| InputState::new(window, cx));
        let mut subscriptions = vec![
            cx.observe(&store, |this, _, cx| this.refresh(cx)),
            // A body that goes ends a learn for its cue, and a drag, whose slider no longer tells.
            cx.on_release(|this, cx| {
                this.stop_learning(None, cx);
                this.end_drag(cx);
            }),
        ];
        let texts =
            [(&number, Text::Number), (&title, Text::Title), (&script, Text::Script), (&flag, Text::Flag)];
        for (state, which) in texts {
            subscriptions.push(cx.subscribe_in(
                state,
                window,
                move |this, input, event: &InputEvent, window, cx| {
                    let commit = move |this: &mut Self, _: &mut Window, cx: &mut Context<Self>| {
                        this.commit_text(which, cx);
                    };
                    if matches!(event, InputEvent::PressEnter { .. }) {
                        // Enter sends the text and leaves the field, so the keys go to the cue list again.
                        commit(this, window, cx);
                        window.blur(cx);
                    } else if sends_on_blur(input.entity_id(), event, commit, cx) {
                        commit(this, window, cx);
                    }
                },
            ));
        }
        let mut body = Self {
            store,
            edit,
            remembered,
            number,
            title,
            script,
            flag,
            synced: Default::default(),
            notices_open: true,
            scroll: ScrollHandle::new(),
            bar: HoverBar::default(),
            tabs_scroll: ScrollHandle::new(),
            scrolled_tab: None,
            width: None,
            places: Rc::new(RefCell::new(HashMap::new())),
            pending: None,
            reveal: None,
            serial: 0,
            glider: Glider::default(),
            learning_for: None,
            preset_box: None,
            chain: None,
            _subscriptions: subscriptions,
        };
        body.sync_texts(window, cx);
        body
    }

    /// Follows the show: its own cues as they are now, show mode.
    fn refresh(&mut self, cx: &mut Context<Self>) {
        let store = self.store.read(cx);
        let Some(show) = store.show.as_ref() else {
            return;
        };
        self.edit.lock(show.mode() == Mode::Show);
        let cues: Option<Vec<&Cue>> = self.edit.ids().iter().map(|&id| show.cue(id)).collect();
        if let Some(cues) = cues {
            self.edit.refresh(&cues);
        }
        cx.notify();
    }

    /// Leaving the cue's trigger tab (another tab, another cue) ends a learn still pending for it, so the next
    /// control does not bind to a cue no longer shown; `now` is the cue learned for while the tab shows.
    fn stop_learning(&mut self, now: Option<CueId>, cx: &mut App) {
        let before = std::mem::replace(&mut self.learning_for, now);
        let Some(cue) = before.filter(|&cue| Some(cue) != now) else {
            return;
        };
        if trigger_tab::learning_cue(self.store.read(cx)) == Some(cue) {
            trigger_tab::midi_learn(&self.store, None, cx);
        }
    }

    /// Writes what a drag has changed so far into the show: what is heard would else stay different from it.
    fn end_drag(&mut self, cx: &mut App) {
        if !self.edit.is_dragged() {
            return;
        }
        if let Outcome::Update(cue) = self.edit.set(Rc::new(|_| {}), false) {
            self.store.update(cx, |store, cx| {
                if store.show.as_ref().is_some_and(|show| show.cue(cue.id).is_some()) {
                    store.edit(EditOp::UpdateCue { cue }, |_, _| {}, cx);
                }
            });
        }
    }

    /// Writes into the edited cues; see [`CueEdit::set`].
    pub fn set(&mut self, change: Patch, live: bool, cx: &mut Context<Self>) {
        let outcome = self.edit.set(change, live);
        let this = cx.entity().downgrade();
        let refused = move |_: &mut Store, cx: &mut Context<Store>| {
            let _ = this.update(cx, |body, cx| {
                body.edit.refused();
                cx.notify();
            });
        };
        match outcome {
            Outcome::Update(cue) => {
                // The cue may be gone when a field commits as the body goes.
                if self.store.read(cx).show.as_ref().and_then(|show| show.cue(cue.id)).is_none() {
                    return;
                }
                self.store
                    .update(cx, |store, cx| store.edit_or(EditOp::UpdateCue { cue }, |_, _| {}, refused, cx));
            }
            Outcome::Live(cue) => self.store.read(cx).post(Request::LiveCue(cue)),
            Outcome::UpdateAll(cues) => {
                self.store.update(cx, |store, cx| commands::update_cues(store, cues, refused, cx));
            }
        }
        cx.notify();
    }

    /// Changes the cues' flags with `change`; in show mode too, where nothing else of them can be changed.
    pub(super) fn set_flag(
        &mut self,
        change: impl Fn(Option<String>) -> Option<String> + 'static,
        cx: &mut Context<Self>,
    ) {
        if !self.edit.locked() {
            return self.set(Rc::new(move |cue| cue.flag = change(cue.flag.take())), false, cx);
        }
        let flags = self.edit.cues().iter().map(|cue| (cue.id, change(cue.flag.clone()))).collect();
        self.store.update(cx, |store, cx| commands::set_flags(store, flags, None, cx));
    }

    /// The writer the rows use; it reaches this body through its handle, so a row's handler must not run inside
    /// this body's own update (none does: they are plain closures).
    pub fn setter(cx: &Context<Self>) -> Setter {
        let this = cx.entity().downgrade();
        let reader = this.clone();
        Setter::new(
            move |change, live, cx| {
                let _ = this.update(cx, |body, cx| body.set(change, live, cx));
            },
            move |cx, found| {
                if let Some(body) = reader.upgrade() {
                    found(body.read(cx).edit.cues());
                }
            },
        )
    }

    fn input(&self, which: Text) -> &Entity<InputState> {
        match which {
            Text::Number => &self.number,
            Text::Title => &self.title,
            Text::Script => &self.script,
            Text::Flag => &self.flag,
        }
    }

    /// What a text field shows: the cues' value, empty when mixed.
    fn text_value(&self, which: Text) -> String {
        let value = self.edit.value(|cue| match which {
            Text::Number => cue.number.clone(),
            Text::Title => cue.title.clone(),
            Text::Script => cue.script_ref.clone(),
            Text::Flag => cue.flag.clone().unwrap_or_default(),
        });
        value.shown().unwrap_or_default()
    }

    /// The text fields show the cues as they are, unless being typed in.
    pub(super) fn sync_texts(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mixed = |mixed: bool| if mixed { t!("field.mixed") } else { String::new() };
        let script = mixed(self.edit.value(|cue| cue.script_ref.clone()).is_mixed());
        let flag = mixed(self.edit.value(|cue| cue.flag.clone()).is_mixed());
        show_placeholder(&self.title, t!("cue.untitled"), window, cx);
        show_placeholder(&self.script, script, window, cx);
        show_placeholder(&self.flag, flag, window, cx);
        for which in [Text::Number, Text::Title, Text::Script, Text::Flag] {
            let input = self.input(which).clone();
            // Not while typed in, nor while what was typed waits for the field's blur (it comes after the frame
            // that draws the field without the focus).
            let current = input.read(cx).value();
            if input.focus_handle(cx).is_focused(window) || current.as_ref() != self.synced[which as usize] {
                continue;
            }
            let shown = self.text_value(which);
            if current.as_ref() != shown {
                self.synced[which as usize] = shown.clone();
                input.update(cx, |input, cx| input.set_value(shown, window, cx));
            }
        }
    }

    /// A text field was left or Enter pressed: a text typed there is written. One left as it was shows what the cue
    /// has by now.
    fn commit_text(&mut self, which: Text, cx: &mut Context<Self>) {
        let typed = self.input(which).read(cx).value().to_string();
        if typed == self.synced[which as usize] {
            cx.notify();
            return;
        }
        self.synced[which as usize] = typed.clone();
        if typed == self.text_value(which) {
            return;
        }
        if which == Text::Flag {
            // A flag taken off meanwhile stays off.
            return self.set_flag(move |flag| flag.map(|_| typed.clone()), cx);
        }
        let change: Patch = Rc::new(move |cue: &mut Cue| match which {
            Text::Number => cue.number = typed.clone(),
            Text::Title => cue.title = typed.clone(),
            Text::Script => cue.script_ref = typed.clone(),
            Text::Flag => {}
        });
        self.set(change, false, cx);
    }

    /// The tabs for the edited cues.
    pub(super) fn tabs(&self, cx: &App) -> Vec<TabDef> {
        let top_level = self
            .edit
            .single()
            .is_some_and(|cue| self.store.read(cx).show.as_ref().is_some_and(|show| show.takes_keys(cue.id)));
        inspector_tabs(self.edit.cues(), top_level)
    }

    fn notices(&self, cx: &App) -> Vec<Notice> {
        let Some(cue) = self.edit.single() else {
            return Vec::new();
        };
        let store = self.store.read(cx);
        let Some(show) = store.show.as_ref() else {
            return Vec::new();
        };
        notices_of(cue, show.info(cue.id), show.view.show.level_limits.max_db)
    }

    /// The preset box of a single cue made from a library preset.
    fn preset_box(&mut self, cx: &mut Context<Self>) -> Option<Entity<super::preset_box::PresetBox>> {
        use super::preset_box::{PresetBox, Shown};
        let cue = self.edit.single()?;
        let reference = cue.preset.clone()?;
        let shown = Shown {
            cue: cue.id,
            reference,
            state: self.info(cx).and_then(|info| info.preset),
            locked: self.edit.locked(),
        };
        let store = self.store.clone();
        let preset_box =
            self.preset_box.get_or_insert_with(|| cx.new(|cx| PresetBox::new(store, cx))).clone();
        preset_box.update(cx, |preset_box, cx| preset_box.set(shown, cx));
        Some(preset_box)
    }

    /// What the backend found out about the one cue edited.
    fn info(&self, cx: &App) -> Option<CueInfo> {
        let cue = self.edit.single()?;
        self.store.read(cx).show.as_ref()?.info(cue.id).cloned()
    }

    /// The other cues linked with the one edited.
    pub(super) fn linked(&self, cx: &App) -> Vec<Cue> {
        let (Some(cue), Some(show)) = (self.edit.single(), self.store.read(cx).show.as_ref()) else {
            return Vec::new();
        };
        linked_cues(cue, &show.all_cues()).into_iter().cloned().collect()
    }

    pub(super) fn select_tab(&mut self, tab: InspectorTab, cx: &mut Context<Self>) {
        self.remembered.set(tab);
        cx.notify();
    }

    /// Opens the notice's tab and shows its field, briefly highlighted.
    pub(super) fn reveal(&mut self, notice: &Notice, cx: &mut Context<Self>) {
        if let Some(tab) = notice.tab {
            self.remembered.set(tab);
        }
        self.places.borrow_mut().clear();
        self.pending = notice.field.map(|field| Pending { field, drawn: false });
        cx.notify();
    }

    pub(super) fn toggle_notices(&mut self, cx: &mut Context<Self>) {
        self.notices_open = !self.notices_open;
        cx.notify();
    }

    /// Moves a glide on, and scrolls to a field to reveal once its row has been drawn.
    fn scroll_frame(&mut self, window: &mut Window, cx: &App) {
        let now = Instant::now();
        let mut current = -f32::from(self.scroll.offset().y);
        if let Some(position) = self.glider.frame(current, now) {
            self.scroll.set_offset(point(self.scroll.offset().x, px(-position)));
            // A new glide starts from here (see `CueList::scroll`).
            current = position;
        }
        if self.glider.active() {
            window.request_animation_frame();
        }
        let Some(Pending { field, drawn }) = self.pending else {
            return;
        };
        let Some(row) = self.places.borrow().get(field).copied() else {
            // The next frame knows where this one drew it; a tab without the field shows nothing.
            self.pending = (!drawn).then_some(Pending { field, drawn: true });
            if !drawn {
                window.request_animation_frame();
            }
            return;
        };
        self.pending = None;
        self.serial += 1;
        self.reveal = Some(Reveal { field, serial: self.serial });
        let area = self.scroll.bounds();
        let most = f32::from(self.scroll.max_offset().y).max(0.0);
        let target =
            reveal_target(row.top() - area.top() + px(current), row.size.height, area.size.height, most);
        if cx.reduce_motion() {
            self.glider.cancel();
            self.scroll.set_offset(point(self.scroll.offset().x, px(-target)));
        } else {
            self.glider.glide_to(current, target, now, duration_for(target - current));
            window.request_animation_frame();
        }
    }

    /// The preview's progress under the head, with its tooltip.
    fn preview_bar(&self, cx: &App) -> Option<AnyElement> {
        let cue = self.edit.single()?;
        let state = &self.store.read(cx).state;
        let preview = state.preview.as_ref().filter(|preview| preview.cue == cue.id)?;
        let tip =
            if preview.playing { t!("inspector.preview_playing") } else { t!("inspector.preview_loading") };
        let bar = div()
            .id("preview-progress")
            .role(Role::ProgressIndicator)
            .aria_label(tip.clone())
            .mx(space(4.0))
            .mb(space(2.5))
            .child(fill_bar(
                space(1.5),
                radius::FULL,
                [Part::fill(state.preview_progress(preview), rgb(color::PRIMARY))],
            ))
            .with_tip(Tip::new(tip))
            .test_support();
        Some(bar.into_any_element())
    }
}

/// How far to scroll (from the top) so a row at `top` (in the content) of `height` sits in the middle of a
/// `viewport`, within 0 … `most`.
pub fn reveal_target(top: Pixels, height: Pixels, viewport: Pixels, most: f32) -> f32 {
    let target = f32::from(top + height / 2.0 - viewport / 2.0);
    target.clamp(0.0, most)
}

/// The text fields of the head.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Text {
    Number,
    Title,
    Script,
    Flag,
}

impl Render for InspectorBody {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_texts(window, cx);
        self.scroll_frame(window, cx);
        let tabs = self.tabs(cx);
        let tab = shown_tab(&tabs, self.remembered.get());
        if self.scrolled_tab != Some(tab) {
            self.scrolled_tab = Some(tab);
            if let Some(at) = tabs.iter().position(|other| other.id == tab) {
                self.tabs_scroll.scroll_to_item(at);
            }
        }
        let notices = self.notices(cx);
        let problems = problem_tabs(&notices);
        let linked = self.linked(cx);
        let rows = Rows {
            narrow: self.width.is_some_and(|width| Rows::narrow_at(width - PADDING)),
            linked: !linked.is_empty(),
            locked: self.edit.locked(),
            setter: Self::setter(cx),
            reveal: self.reveal,
            places: self.places.clone(),
            store: self.store.clone(),
        };
        let content: Vec<AnyElement> = match tab {
            InspectorTab::Main => {
                let found = main_tab::main_tab(&self.edit, &rows, &self.store, window, cx);
                let mut found = groups(found, &rows, cx);
                if let Some(state) = effect_state::chains(&self.edit, &rows, cx) {
                    // Under the targets.
                    found.insert(found.len().min(1), self.chain(state, &rows, cx));
                }
                found
            }
            InspectorTab::Sound => {
                let info = self.info(cx);
                let found = sound_tab::sound_tab(&self.edit, &rows, &self.store, info.as_ref(), window, cx);
                groups(found, &rows, cx)
            }
            InspectorTab::Effects => {
                let chains = effects_tab::chains(&self.edit, &rows, cx);
                vec![self.chain(chains, &rows, cx)]
            }
            InspectorTab::Flow => {
                let info = self.info(cx);
                let found = flow_tab::flow_tab(&self.edit, &rows, &self.store, info.as_ref(), window, cx);
                groups(found, &rows, cx)
            }
            InspectorTab::Trigger => {
                let found = trigger_tab::trigger_tab(&self.edit, &rows, &self.store, window, cx);
                groups(found, &rows, cx)
            }
            InspectorTab::Notes => vec![notes_tab::notes_tab(&self.edit, &rows, window, cx)],
        };
        let learning = (tab == InspectorTab::Trigger)
            .then(|| self.edit.single().map(|cue| cue.id))
            .flatten()
            .filter(|&cue| trigger_tab::learning_cue(self.store.read(cx)) == Some(cue));
        self.stop_learning(learning, cx);
        let label =
            tabs.iter().find(|other| other.id == tab).map(|other| other.label.clone()).unwrap_or_default();
        let this = cx.entity().downgrade();
        let bar = tab_bar(
            &tabs,
            tab,
            &problems,
            &self.tabs_scroll,
            move |next, _, cx| {
                let _ = this.update(cx, |body, cx| body.select_tab(next, cx));
            },
            crate::widgets::keyboard_input(cx),
        );
        let panel = div()
            .id("inspector-tabpanel")
            .role(Role::TabPanel)
            .aria_label(label)
            .flex()
            .flex_col()
            .px(space(4.0))
            .pb(space(4.0))
            .children(content)
            .test_support();
        let area = scroll_area(
            div().id("inspector-area").flex_1().child(measured_width(|this: &mut Self| &mut this.width, cx)),
            &self.scroll,
            &self.bar,
            |this: &mut Self| &mut this.bar,
            div().id("inspector-scroll").child(panel),
            cx,
        );
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .child(self.header(&linked, cx))
            .children(self.preview_bar(cx))
            .children(notices::notices(self, &notices, &tabs, cx))
            .children(self.preset_box(cx))
            .child(bar)
            .child(area)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_revealed_row_comes_to_the_middle() {
        // A row at 500 px in the content, 40 px high, in a 200 px area: scrolled to 420.
        assert_eq!(reveal_target(px(500.0), px(40.0), px(200.0), 1000.0), 420.0);
        assert_eq!(reveal_target(px(20.0), px(40.0), px(200.0), 1000.0), 0.0, "not above the top");
        assert_eq!(reveal_target(px(980.0), px(40.0), px(200.0), 800.0), 800.0, "not past the end");
    }
}
