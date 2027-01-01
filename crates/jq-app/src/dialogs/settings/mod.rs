//! The machine settings in tabs. Edited as a draft and sent on "Apply", which keeps the dialog open; the backend saves
//! and applies them. Only the fields the dialog edits are sent, the rest as the backend has them. Left: the search
//! field (Ctrl+F; Enter leaves it, Esc clears and leaves it, its × clears it) and the tab list under its group
//! headings, each tab with its hits while searching, a red dot for a problem and a blue one for changes; right: the
//! open tab, or while searching every tab with hits, showing only what was found. The footer counts the changes.
//!
//! Without a show the tabs are there that set nothing of one ([`SettingsTab::needs_show`]), without the state of what only
//! a show opens (audio, MIDI, OSC).
//!
//! The tabs: audio device, flow, operation, files and memory (`tabs.rs`), inputs (`inputs/`), routing (`routing.rs`, its
//! matrix `matrix.rs`, its timecode output `timecode.rs`), keys (`keys_tab.rs`), MIDI and OSC (`ports.rs`), web remote
//! (`remote_tab.rs`), cue libraries
//! (`library_tab.rs`), redundancy (`redundancy_tab.rs`).

mod crosspoints;
mod inputs;
mod key_rules;
mod keys_tab;
mod library_tab;
pub mod matrix;
mod outputs;
mod ports;
mod redundancy_tab;
mod remote_tab;
mod routing;
mod rules;
mod search;
mod tabs;
mod timecode;

use crate::widgets::scroll_scope;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::*;
use gpui_kit::{
    App, AsyncApp, Axis, BoxShadow, Context, DismissEvent, Entity, EventEmitter, FocusHandle, Focusable,
    FontWeight, KeyDownEvent, Pixels, Render, ScrollHandle, SharedString, Subscription, TestSupportExt,
    WeakEntity, Window, div, point, px, rgb,
};
use jq_backend::backend::Request;
use jq_backend::redundancy::Call;
use jq_core::error::{AppError, Error};
use jq_core::{InputPatches, LocalSettings, OutputMatrix};

use self::rules::{changed_fields, tab_problems, take_changes, with_edits};
pub use self::search::SettingsTab;
use self::search::{GROUPS, Panel, Search};
use self::tabs::Fields;
use super::edit::{Draft, edit_footer_status, leave};
use super::question;
use crate::audio_setup::{AudioSetup, ListsDevices, follow_lists};
use crate::i18n::t;
use crate::store::Store;
use crate::theme::{StyleExt, color, radius, space, text};
use crate::widgets::{
    DialogHost, DialogView, HoverBar, HoverBarExt, Tip, TipExt, closing_header, icon, icon_button, kbd,
    show_placeholder, smooth_wheel, tall_dialog_box, text_input,
};

/// The dialog's width.
const WIDTH: Pixels = px(960.0);
/// The dialog's height, at most the window less 32 px.
const HEIGHT: Pixels = px(704.0);

/// The settings `sent` were refused, as cues run and the audio device has to be opened again: asks whether to stop them,
/// and if so sends the settings again. `None`: not to be stopped, so nothing is set.
async fn ask_to_stop(
    store: &Entity<Store>,
    sent: &LocalSettings,
    cx: &mut AsyncApp,
) -> Option<Result<u64, Error>> {
    let question = question::Ask {
        title: t!("settings.stop_title"),
        text: t!("settings.stop_text"),
        answers: vec![
            question::Answer::focused(t!("common.cancel")),
            question::Answer::danger(t!("settings.stop_and_apply")),
        ],
        escape: Some(0),
    };
    if store.update(cx, |store, cx| store.ask(question, cx)).await != Some(1) {
        return None;
    }
    let answer = store.update(cx, |store, cx| {
        let settings = with_edits(&store.settings_view().settings, sent);
        store.request(|reply| Request::StopAndSetSettings(Box::new(settings), reply), cx)
    });
    answer.await
}

/// The settings as they are, also without a show.
fn settings_now(store: &Store) -> LocalSettings {
    let settings = store.settings_view().settings.clone();
    LocalSettings { redundancy: store.state.redundancy.settings.clone(), ..settings }
}

/// What of the draft is heard before it is applied; `None`: what was applied.
#[derive(Default)]
struct Tried {
    matrix: Option<OutputMatrix>,
    preview_level: Option<f64>,
    inputs: Option<InputPatches>,
    timecode: Option<timecode::Test>,
}

pub struct SettingsDialog {
    store: Entity<Store>,
    host: WeakEntity<DialogHost>,
    /// What was last applied (the baseline of "changed").
    initial: LocalSettings,
    draft: LocalSettings,
    /// The draft is one without a show ([`SettingsDialog::take_show`]).
    bare: bool,
    setup: AudioSetup,
    tab: SettingsTab,
    search: Entity<InputState>,
    fields: Fields,
    close: FocusHandle,
    /// The dialog itself: a press that no control took the focus with.
    focus: FocusHandle,
    saving: bool,
    /// Heard instead of what was applied ([`SettingsDialog::hear`]).
    tried: Tried,
    scroll: ScrollHandle,
    bar: HoverBar,
    nav_scroll: ScrollHandle,
    /// Where the scroll area was drawn (for the keys table's head that sticks to its top).
    viewport: std::rc::Rc<std::cell::Cell<gpui_kit::Bounds<Pixels>>>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<DismissEvent> for SettingsDialog {}

impl ListsDevices for SettingsDialog {
    fn listing(&mut self) -> (&mut AudioSetup, &Option<String>, &Entity<Store>) {
        (&mut self.setup, &self.draft.host, &self.store)
    }
}

impl SettingsDialog {
    /// Opened at `tab` (the device tab from the audio menu), else at the first.
    pub fn new(
        store: Entity<Store>,
        host: WeakEntity<DialogHost>,
        tab: Option<SettingsTab>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let initial = settings_now(store.read(cx));
        let search = cx.new(|cx| InputState::new(window, cx));
        let mut subscriptions = vec![
            cx.observe_in(&store, window, |this, _, window, cx| {
                this.take_show(window, cx);
                inputs::follow_show(this, window, cx);
                redundancy_tab::follow(this, cx);
                timecode::follow(this, cx);
                cx.notify();
            }),
            // Whatever changes the draft notifies.
            cx.observe_self(|this, cx| {
                this.hear(cx);
                inputs::list_devices(this, cx);
            }),
            cx.subscribe_in(&search, window, |this, _, event: &InputEvent, window, cx| match event {
                InputEvent::Change => cx.notify(),
                // Enter leaves the field and keeps what it found.
                InputEvent::PressEnter { .. } => this.leave_search(window, cx),
                _ => {}
            }),
            // Leaving the dialog ends a pending learn and what was only tried.
            cx.on_release(|this, cx| {
                redundancy_tab::leave(this, cx);
                let store = this.store.read(cx);
                if this.tried.matrix.is_some() {
                    let _ = store.backend().send(Request::HearMatrix(None));
                }
                if this.tried.preview_level.is_some() {
                    let _ = store.backend().send(Request::HearPreviewLevel(None));
                }
                if this.tried.inputs.is_some() {
                    let _ = store.backend().send(Request::HearInputs(None));
                }
                if this.tried.timecode.is_some() {
                    let _ = store.backend().send(Request::TestTimecode(None));
                }
                if store.show.as_ref().is_some_and(|show| show.view.midi.learning.is_some()) {
                    store.send(|reply| Request::MidiLearn(None, reply), cx);
                }
            }),
        ];
        let fields = Fields::new(&mut subscriptions, window, cx);
        let bare = store.read(cx).show.is_none();
        let mut dialog = Self {
            store,
            bare,
            host,
            draft: initial.clone(),
            initial,
            setup: AudioSetup::default(),
            tab: tab.unwrap_or_default(),
            search,
            fields,
            close: cx.focus_handle(),
            focus: cx.focus_handle(),
            saving: false,
            tried: Tried::default(),
            scroll: ScrollHandle::new(),
            bar: HoverBar::default(),
            nav_scroll: ScrollHandle::new(),
            viewport: std::rc::Rc::default(),
            _subscriptions: subscriptions,
        };
        inputs::follow_show(&mut dialog, window, cx);
        follow_lists(cx, |this: &mut Self, watch, cx| {
            let mut reading = inputs::refresh_lists(this, watch, cx);
            reading.extend(this.refresh_devices(watch, cx));
            reading
        });
        dialog.load_devices(cx);
        dialog.fields.load_peak_size(cx);
        ports::load_ports(cx);
        dialog
    }

    /// Lets the draft's matrix, preview level and inputs be heard where they differ from what was applied, and that again
    /// where they no longer do. Not a matrix for another device that is chosen but not open yet: its channels are not
    /// those of the one that plays.
    ///
    /// The inputs also while their tab is the open one, for the meters. That opens the device of every input that is
    /// patched, whether a cue uses it or not; the settings opened for anything else open none.
    fn hear(&mut self, cx: &App) {
        let (draft, initial) = (&self.draft, &self.initial);
        let open = (&draft.host, &draft.device) == (&initial.host, &initial.device);
        let differs = open
            && (&draft.output_routing, &draft.output_levels)
                != (&initial.output_routing, &initial.output_levels);
        let known = match &self.tried.matrix {
            Some(tried) => differs && tried.is_of(draft),
            None => !differs,
        };
        let backend = self.store.read(cx).backend();
        if !known {
            self.tried.matrix = differs.then(|| OutputMatrix::of(draft));
            let _ = backend.send(Request::HearMatrix(self.tried.matrix.clone().map(Box::new)));
        }
        let level = (draft.preview_level_db != initial.preview_level_db).then_some(draft.preview_level_db);
        if level != self.tried.preview_level {
            self.tried.preview_level = level;
            let _ = backend.send(Request::HearPreviewLevel(level));
        }
        let inputs = inputs::heard(self, cx);
        if inputs != self.tried.inputs {
            self.tried.inputs.clone_from(&inputs);
            let _ = self.store.read(cx).backend().send(Request::HearInputs(inputs));
        }
        timecode::hear(self, cx);
    }

    fn query(&self, cx: &App) -> String {
        self.search.read(cx).value().to_string()
    }

    /// How many fields differ from what was applied, by tab (tabs without changes left out); this computer's name among them.
    fn changes(&self) -> Vec<(SettingsTab, usize)> {
        let mut changes = changed_fields(&self.draft, &self.initial);
        if self.fields.redundancy.typed_name.is_some() {
            match changes.iter_mut().find(|(tab, _)| *tab == SettingsTab::Redundancy) {
                Some((_, count)) => *count += 1,
                None => {
                    changes.push((SettingsTab::Redundancy, 1));
                    let order = |tab: &SettingsTab| SettingsTab::all().position(|other| other == *tab);
                    changes.sort_by_key(|(tab, _)| order(tab));
                }
            }
        }
        changes
    }

    fn draft_state(&self, cx: &App) -> Draft {
        let valid = self.setup.channels_valid(&self.draft, self.store.read(cx).settings_view());
        Draft { dirty: !self.changes().is_empty(), valid, locked: false, saving: self.saving, stays: true }
    }

    /// Whether `tab` is there: one that sets something of the show only with one.
    fn has_tab(&self, tab: SettingsTab, cx: &App) -> bool {
        !tab.needs_show() || self.store.read(cx).show.is_some()
    }

    /// Opens `tab` and ends the search; it starts at its top.
    pub(super) fn open_tab(&mut self, tab: SettingsTab, window: &mut Window, cx: &mut Context<Self>) {
        if !self.has_tab(tab, cx) {
            return;
        }
        if !self.query(cx).is_empty() {
            self.search.update(cx, |search, cx| search.set_value("", window, cx));
        }
        if tab != self.tab {
            self.scroll.set_offset(gpui_kit::Point::default());
        }
        self.tab = tab;
        cx.notify();
    }

    /// Fills `panel` with its tab's settings.
    fn panel(&mut self, panel: &mut Panel, window: &mut Window, cx: &mut Context<Self>) {
        tabs::fill(self, panel, window, cx);
    }

    fn cancel(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(DismissEvent);
    }

    /// Sends the settings; the dialog stays open, and what the backend runs then is the new baseline (and draft), so
    /// nothing counts as changed. Refused: the refusal shows as a notice, the draft stays. Asks before the two
    /// computers are parted, and before cues are stopped to open the audio device again ([`ask_to_stop`]).
    fn apply(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.draft_state(cx).can_apply() {
            return;
        }
        let cut_off = redundancy_tab::asks_first(&self.draft.redundancy, self.store.read(cx));
        let Some((host, (title, text_, change))) = self.host.upgrade().zip(cut_off) else {
            self.send(cx);
            return;
        };
        let ask = question::Ask {
            title,
            text: text_,
            answers: vec![question::Answer::focused(t!("common.cancel")), question::Answer::danger(change)],
            escape: Some(0),
        };
        let this = cx.entity().downgrade();
        let answered = move |answer, _: &mut Window, cx: &mut App| {
            if answer == 1 {
                let _ = this.update(cx, |this, cx| this.send(cx));
            }
        };
        question::ask(&host, ask, answered, window, cx);
    }

    fn send(&mut self, cx: &mut Context<Self>) {
        let store = self.store.read(cx);
        // What is about the two computers goes by itself, the rest if it differs.
        let redundancy = (self.draft.redundancy != self.initial.redundancy).then(|| {
            let call = Call::Set(self.draft.redundancy.clone());
            store.request(|reply| Request::Redundancy(call, reply), cx)
        });
        let renamed = redundancy_tab::renamed(self)
            .map(|call| store.request(|reply| Request::Redundancy(call, reply), cx));
        let others =
            changed_fields(&self.draft, &self.initial).iter().any(|(tab, _)| *tab != SettingsTab::Redundancy);
        let bare = store.show.is_none();
        let settings = others.then(|| {
            let settings = with_edits(&store.settings_view().settings, &self.draft);
            store.request(|reply| store.settings_request(settings, reply), cx)
        });
        let sent = self.draft.clone();
        self.saving = true;
        cx.notify();
        let store = self.store.clone();
        cx.spawn(async move |this, cx| {
            let refused = match redundancy {
                Some(answer) => answer.await.and_then(Result::err),
                None => None,
            };
            if let Some(answer) = renamed {
                if let Some(e) = answer.await.and_then(Result::err) {
                    store.update(cx, |store, cx| store.fail(e, cx));
                }
                let _ = this.update(cx, |this, cx| {
                    this.fields.redundancy.typed_name = None;
                    cx.notify();
                });
            }
            let set = refused.is_none();
            if let Some(e) = refused {
                store.update(cx, |store, cx| store.fail(e, cx));
            }
            let answer = match settings {
                Some(answer) => match answer.await {
                    Some(Err(Error::App(AppError::AudioDeviceBusy)))
                        if store.read_with(cx, |store, _| store.operated()) =>
                    {
                        ask_to_stop(&store, &sent, cx).await
                    }
                    answer => answer,
                },
                None => {
                    let _ = this.update(cx, |this, cx| this.settle(None, set.then_some(&sent), cx));
                    return;
                }
            };
            // Not inside an update of the dialog: `settle` updates it, at once where the view is there already.
            let dialog = this.clone();
            let settle = move |sent: LocalSettings, done: bool| {
                move |store: &mut Store, cx: &mut Context<Store>| {
                    let view = store.show.as_ref().filter(|_| done).map(|show| show.view.settings.clone());
                    let _ = dialog.update(cx, |dialog, cx| {
                        dialog.settle(view.map(|view| (view, &sent)), set.then_some(&sent), cx);
                    });
                }
            };
            store.update(cx, |store, cx| match answer {
                // Without a show no view comes to wait for: what was sent is what holds.
                Some(Ok(_)) if bare => {
                    let _ = this.update(cx, |this, cx| {
                        let applied = this.bare.then(|| (sent.clone(), &sent));
                        this.settle(applied, set.then_some(&sent), cx);
                    });
                }
                Some(Ok(revision)) => store.when_shown(revision, settle(sent, true), cx),
                Some(Err(e)) => {
                    store.fail(e, cx);
                    settle(sent, false)(store, cx);
                }
                None => settle(sent, false)(store, cx),
            });
        })
        .detach();
    }

    /// After applying (`applied`: what the backend runs now and the draft as it was sent; `set`: the draft of which what is
    /// about the two computers was taken): what the backend runs is the baseline, and the draft too unless it was edited
    /// meanwhile.
    fn settle(
        &mut self,
        applied: Option<(LocalSettings, &LocalSettings)>,
        set: Option<&LocalSettings>,
        cx: &mut Context<Self>,
    ) {
        self.saving = false;
        // (What came of it is in the state, which may still be on its way: see `redundancy_tab::follow`.)
        let two = set.map_or_else(|| self.initial.redundancy.clone(), |sent| sent.redundancy.clone());
        if let Some((mut settings, sent)) = applied {
            settings.redundancy = two.clone();
            if self.draft == *sent {
                self.draft = LocalSettings { redundancy: self.draft.redundancy.clone(), ..settings.clone() };
            }
            self.initial = settings;
            self.follow_host(cx);
        }
        self.initial.redundancy = two;
        cx.notify();
    }

    /// A show was opened while the settings were open without one, as the other computer may do at any time: goes on with
    /// its settings, and with what was changed here.
    fn take_show(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.bare || self.store.read(cx).show.is_none() {
            return;
        }
        let edited = std::mem::take(&mut self.draft);
        let before = std::mem::take(&mut self.initial);
        self.draft.redundancy.clone_from(&edited.redundancy);
        self.initial.redundancy.clone_from(&before.redundancy);
        self.start_anew(window, cx);
        take_changes(&mut self.draft, &edited, &before);
    }

    /// Another show was opened, or the show closed, while the tab about the two computers is open, which often comes from
    /// what is set there: goes on with the settings as they are now, and what was changed on that tab. `false`: the draft
    /// belongs to the show before, and the dialog has to go.
    pub fn renew(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.tab != SettingsTab::Redundancy {
            return false;
        }
        self.start_anew(window, cx);
        true
    }

    /// Takes the settings as they are now for baseline and draft, but for what is about the two computers.
    fn start_anew(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.bare = self.store.read(cx).show.is_none();
        let redundancy = std::mem::take(&mut self.draft.redundancy);
        let before = std::mem::take(&mut self.initial.redundancy);
        self.initial = settings_now(self.store.read(cx));
        self.initial.redundancy = before;
        self.draft = LocalSettings { redundancy, ..self.initial.clone() };
        redundancy_tab::follow(self, cx);
        self.saving = false;
        self.setup = AudioSetup::default();
        inputs::follow_show(self, window, cx);
        self.load_devices(cx);
        cx.notify();
    }

    /// The search's clear button: no query, the focus in the field.
    fn clear_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search.update(cx, |search, cx| {
            search.set_value("", window, cx);
            search.focus(window, cx);
        });
        cx.notify();
    }

    /// Leaves the search field for the dialog itself: not for no focus at all, where Ctrl+F would not be heard.
    fn leave_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
    }

    /// Ctrl+F puts the focus into the search field, its text selected.
    fn on_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let modifiers = &e.keystroke.modifiers;
        if (modifiers.control || modifiers.platform) && !modifiers.alt && e.keystroke.key == "f" {
            window.prevent_default();
            cx.stop_propagation();
            self.search.update(cx, |search, cx| {
                search.focus(window, cx);
                search.select_all(window, cx);
            });
        }
    }

    /// The search field and the tab list.
    fn nav(
        &self,
        panels: &[(SettingsTab, usize)],
        search: &Search,
        cx: &mut Context<Self>,
    ) -> gpui_kit::AnyElement {
        let muted = rgb(color::MUTED_FOREGROUND);
        let query_empty = self.query(cx).is_empty();
        let field = div()
            .relative()
            .p(space(2.5))
            .child(
                text_input(&self.search, false)
                    .pl(space(7.0))
                    .pr(space(14.0))
                    .aria_label(SharedString::from(t!("settings.search"))),
            )
            .child(
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left(space(5.0))
                    .flex()
                    .items_center()
                    .text_color(muted)
                    .child(icon(crate::assets::Icon::MagnifyingGlass, px(14.0))),
            )
            .when(query_empty, |this| {
                this.child(
                    div()
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .right(space(4.5))
                        .flex()
                        .items_center()
                        .child(kbd(format!("{} + F", t!("key.ctrl")))),
                )
            })
            .when(!query_empty, |this| {
                // Clears the search and leaves the focus in the field, to type the next one.
                let clear = icon_button("settings-search-clear", crate::assets::Icon::X, 14.0, true)
                    .accessibility_label(t!("settings.clear_search"))
                    .with_tip(Tip::new(t!("settings.clear_search")))
                    .on_click(cx.listener(|this, _, window, cx| this.clear_search(window, cx)));
                this.child(
                    div().absolute().top_0().bottom_0().right(space(3.5)).flex().items_center().child(clear),
                )
            });
        let changed = self.changes();
        let store = self.store.read(cx);
        let view = store.settings_view();
        let mut problems = tab_problems(view, &self.draft, &self.setup, &store.remote, &store.state.inputs);
        if redundancy_tab::has_problem(&store.state.redundancy) {
            problems.push(SettingsTab::Redundancy);
        }
        let keyboard = crate::widgets::keyboard_input(cx);
        let there: Vec<SettingsTab> = SettingsTab::all().filter(|tab| self.has_tab(*tab, cx)).collect();
        let total = there.len();
        let mut items: Vec<gpui_kit::AnyElement> = Vec::new();
        let mut position = 0;
        for (index, (heading, tabs)) in GROUPS.into_iter().enumerate() {
            items.push(
                div()
                    .px(space(2.0))
                    .pb(space(1.0))
                    .pt(if index == 0 { space(0.5) } else { space(3.0) })
                    .text_size(px(10.5))
                    .line_height(px(15.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(muted)
                    .child(crate::i18n::translate(heading, &[]).to_uppercase())
                    .into_any_element(),
            );
            for tab in tabs.iter().copied().filter(|tab| there.contains(tab)) {
                position += 1;
                let hits = search
                    .active()
                    .then(|| panels.iter().find(|(shown, _)| *shown == tab).map_or(0, |(_, hits)| *hits));
                let selected = !search.active() && self.tab == tab;
                let problem = problems.contains(&tab);
                let changed = hits.is_none() && changed.iter().any(|(changed, _)| *changed == tab);
                items.push(self.nav_tab(
                    tab,
                    selected,
                    hits,
                    problem,
                    changed,
                    (position, total),
                    keyboard,
                    cx,
                ));
            }
        }
        let this = cx.entity().downgrade();
        let tab = self.tab;
        let list = gpui_kit::base::Tabs::new("settings-tabs")
            .axis(Axis::Vertical)
            .aria_label(t!("settings.sections"))
            .on_key_down(move |e: &KeyDownEvent, window, cx| {
                if e.keystroke.modifiers.modified() {
                    return;
                }
                let next = match e.keystroke.key.as_str() {
                    "down" => Some(tab.step(1, &there)),
                    "up" => Some(tab.step(-1, &there)),
                    "home" => there.first().copied(),
                    "end" => there.last().copied(),
                    _ => None,
                };
                let Some(next) = next else { return };
                let _ = this.update(cx, |this, cx| this.open_tab(next, window, cx));
            })
            .flex()
            .flex_col()
            .min_h_0()
            .flex_1()
            .gap(px(1.0))
            .px(space(2.0))
            .pb(space(3.0))
            .overflow_y_scroll()
            .restrict_scroll_to_axis()
            .track_scroll(&self.nav_scroll)
            .children(items);
        div()
            .flex()
            .flex_col()
            .flex_none()
            .w(space(56.0))
            .min_h_0()
            .border_r_1()
            .border_color(rgb(color::LINE))
            .bg(rgb(color::PANEL_2))
            .child(field)
            .child(list)
            .into_any_element()
    }

    /// A tab of the list (medium 13 px): the open one in `fg` on `mode` with its icon in `primary`, the others in
    /// `fg_2`, on `hover` while hovered; a tab without hits at 40 %. After the title its hits (11 px, `primary`), the
    /// problem dot and the changed dot (7 px).
    #[allow(clippy::too_many_arguments)]
    fn nav_tab(
        &self,
        tab: SettingsTab,
        selected: bool,
        hits: Option<usize>,
        problem: bool,
        changed: bool,
        (position, total): (usize, usize),
        keyboard: bool,
        cx: &mut Context<Self>,
    ) -> gpui_kit::AnyElement {
        let dot = |kind: &str, colour: u32, label: String| {
            tabs::dot(
                gpui_kit::ElementId::Name(format!("settings-{kind}-{}", tab.key()).into()),
                colour,
                label,
            )
        };
        let marks = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(space(1.0))
            .children(hits.filter(|hits| *hits > 0).map(|hits| {
                div().text_size(px(11.0)).text_color(rgb(color::PRIMARY)).child(hits.to_string())
            }))
            .when(problem, |this| this.child(dot("problem", color::STOP_SOFT, t!("settings.problem"))))
            .when(changed, |this| this.child(dot("changed", color::PRIMARY, t!("settings.changed"))));
        gpui_kit::base::Tab::new(gpui_kit::ElementId::Name(format!("settings-tab-{}", tab.key()).into()))
            .selected(selected || (hits.is_some() && self.tab == tab))
            .set_position(position, total)
            .accessibility_label(SharedString::from(tab.title()))
            .on_click(cx.listener(move |this, _, window, cx| this.open_tab(tab, window, cx)))
            .flex()
            .flex_none()
            .items_center()
            .gap(space(2.5))
            .rounded(radius::MD)
            .px(space(2.0))
            .py(space(1.5))
            .text(text::arbitrary(13.0))
            .font_weight(FontWeight::MEDIUM)
            .whitespace_nowrap()
            .cursor_pointer()
            .map(|this| {
                if selected {
                    this.bg(rgb(color::MODE)).text_color(rgb(color::FG))
                } else {
                    this.text_color(rgb(color::FG_2)).hover(|style| style.bg(rgb(color::HOVER)))
                }
            })
            .when(hits == Some(0), |this| this.opacity(0.4))
            .when(keyboard, |this| {
                this.focus(|style| {
                    style.shadow(vec![BoxShadow {
                        color: rgb(color::RING).into(),
                        offset: point(px(0.0), px(0.0)),
                        blur_radius: px(0.0),
                        spread_radius: px(2.0),
                        inset: false,
                    }])
                })
            })
            .child(
                div()
                    .flex()
                    .flex_none()
                    .text_color(rgb(if selected { color::PRIMARY } else { color::MUTED_FOREGROUND }))
                    .child(icon(tab.icon(), px(16.0))),
            )
            .child(div().flex_1().min_w_0().truncate().child(tab.title()))
            .child(marks)
            .into_any_element()
    }
}

impl DialogView for SettingsDialog {
    fn label(&self, _: &App) -> SharedString {
        t!("header.settings").into()
    }

    fn initial_focus(&self, _: &App) -> FocusHandle {
        self.close.clone()
    }

    fn own_focus(&self) -> Option<FocusHandle> {
        Some(self.focus.clone())
    }

    fn request_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        leave(Self::draft_state, &self.host, Self::apply, window, cx);
    }

    /// Esc in the search field with a query clears it and leaves the field instead of closing the dialog; in the
    /// matrix's field for a level it closes that one.
    fn escape(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.fields.routing.matrix.editing() {
            self.close_level(window, cx);
            return;
        }
        let searching = self.search.focus_handle(cx).is_focused(window) && !self.query(cx).is_empty();
        if searching {
            self.search.update(cx, |search, cx| search.set_value("", window, cx));
            self.leave_search(window, cx);
            cx.notify();
        } else {
            self.request_close(window, cx);
        }
    }
}

impl Render for SettingsDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // (The show was closed at a tab of it: the dialog is on its way out.)
        if !self.has_tab(self.tab, cx) {
            return div().into_any_element();
        }
        let query = self.query(cx);
        let search = Search::new(&query);
        let mut shown = Vec::new();
        let mut hits = Vec::new();
        let there: Vec<SettingsTab> = SettingsTab::all().filter(|tab| self.has_tab(*tab, cx)).collect();
        for tab in there {
            let mut panel = Panel::new(tab, tab == self.tab, &search);
            self.panel(&mut panel, window, cx);
            hits.push((tab, panel.hits()));
            if panel.shown() {
                shown.push(panel.render());
            }
        }
        let nothing = (search.active() && shown.is_empty()).then(|| {
            div()
                .px(space(5.0))
                .py(space(12.0))
                .text_center()
                .text(text::arbitrary(13.0))
                .text_color(rgb(color::MUTED_FOREGROUND))
                .child(t!("settings.nothing_found", query = self.query(cx).trim()))
        });
        let viewport = self.viewport.clone();
        let measure =
            gpui_kit::canvas(move |bounds, _, _| viewport.set(bounds), |_, _, _, _| {}).absolute().inset_0();
        let stuck = (self.tab == SettingsTab::Keys && !search.active())
            .then(|| keys_tab::stuck_head(&self.fields.keys, &self.scroll, self.viewport.get(), window))
            .flatten();
        let content = div()
            .id("settings-content")
            .relative()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .child(smooth_wheel("settings-wheel", &self.scroll))
            .child(scroll_scope(
                &self.scroll,
                div()
                    .id("settings-scroll")
                    .size_full()
                    .overflow_y_scroll()
                    .restrict_scroll_to_axis()
                    .track_scroll(&self.scroll)
                    .children(shown)
                    .children(nothing),
            ))
            .child(measure)
            .children(stuck)
            .children(self.bar.scrollbar(&self.scroll, std::time::Instant::now()))
            .hover_bar(|this: &mut Self| &mut this.bar, cx);
        show_placeholder(&self.search, t!("common.search"), window, cx);
        let nav = self.nav(&hits, &search, cx);
        let draft = self.draft_state(cx);
        let changes: usize = self.changes().iter().map(|(_, count)| count).sum();
        let status = div().text(text::XS).text_color(rgb(color::MUTED_FOREGROUND)).map(|this| {
            if changes > 0 {
                this.flex()
                    .gap(px(4.0))
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(color::PRIMARY))
                            .child(changes.to_string()),
                    )
                    .child(t!("settings.changes", count = changes))
            } else {
                this.child(t!("settings.machine_only"))
            }
        });
        // Its own focus takes a press no control takes (see [`DialogView::own_focus`]).
        tall_dialog_box("settings-dialog", WIDTH, HEIGHT, window)
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key))
            .child(closing_header(t!("header.settings"), &self.close, cx))
            .child(div().flex().flex_1().min_h_0().child(nav).child(content))
            .child(edit_footer_status(
                draft,
                t!("common.apply"),
                t!("settings.channels_invalid"),
                Some(status.into_any_element()),
                Self::cancel,
                Self::apply,
                cx,
            ))
            .test_support()
            .into_any_element()
    }
}

#[cfg(test)]
mod tests;
