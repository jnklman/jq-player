//! The bar that says which part this computer has while there is another one with the same show, over the whole width of a
//! window: quiet on the primary, violet on the backup, red on a primary that was taken over from. It stays as long as there
//! is a second computer, whatever else is open: dialogs leave it free ([`DialogHost::spare`]), so that "Take over"
//! takes one click at any time. No key presses that button, not even one that has the focus: it takes none, as Space and
//! Enter may be GO.
//!
//! What is pressed on a computer that is not in control is refused by the backend, and the bar lights up.

use std::time::{Duration, Instant};

use gpui_kit::component::Disableable;
use gpui_kit::prelude::*;
use gpui_kit::{
    Context, Div, Entity, FontWeight, Role, SharedString, Subscription, TestSupportExt, Window, canvas, div,
    px, rgb,
};
use jq_backend::backend::Request;
use jq_backend::redundancy::{Call, Hears, LinkState, NotReady, Phase, RedundancyState};
use jq_core::RedundancyRole;

use super::matter::{Matter, waiting};
use super::texts::{self, Said, Tone, other};
use super::unsent::UnsentList;
use crate::assets::Icon;
use crate::dialogs::DialogKind;
use crate::dialogs::settings::SettingsTab;
use crate::i18n::t;
use crate::store::Store;
use crate::theme::{StyleExt, color, radius, space, text};
use crate::widgets::{Button, DialogHost, Side, Tip, TipExt, filled, icon, icon_button, pill};

/// How long the bar lights up when something was refused.
const FLASH: Duration = Duration::from_millis(350);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Look {
    /// The primary: all is as it should be, or a line says what is not.
    Quiet,
    Backup,
    /// Another computer has taken the show over from this one.
    Alarm,
}

/// What the bar says and offers.
#[derive(Clone, Debug, PartialEq)]
pub struct Bar {
    pub look: Look,
    pub headline: String,
    pub said: Vec<Said>,
    pub take_over: Option<TakeOver>,
    /// The other computer has the show, and this one can become its backup; `false`: not at the moment.
    pub join: Option<bool>,
    /// A question that waits and has no dialog open.
    pub question: Option<Matter>,
    /// So many messages of cues can be sent, as the other computer may not have.
    pub unsent: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TakeOver {
    /// What this computer is there for.
    First,
    /// Possible, but something else is meant to be done.
    Second,
}

fn warning(text: String) -> Said {
    (Tone::Warning, text)
}

impl Bar {
    /// `None`: there is no second computer.
    pub fn of(store: &Store) -> Option<Self> {
        let state = &*store.state.redundancy;
        if state.role == RedundancyRole::Standalone {
            return None;
        }
        let bar = Self {
            look: Look::Quiet,
            headline: String::new(),
            said: Vec::new(),
            take_over: None,
            join: None,
            question: waiting(store),
            unsent: if state.phase.leads() { state.unsent.len() } else { 0 },
        };
        let name = other(state);
        Some(match state.phase {
            Phase::Alone | Phase::Leading => bar.leading(state, &name),
            Phase::StoodDown => Self {
                look: Look::Alarm,
                headline: t!("redundancy.bar.stood_down", name = name),
                said: stood_down(state, &name),
                take_over: store.show.is_some().then_some(TakeOver::Second),
                join: Some(
                    state.link == LinkState::Connected && state.peer.as_ref().is_some_and(|peer| peer.leads),
                ),
                ..bar
            },
            Phase::Preparing | Phase::Following | Phase::OnItsOwn => bar.backup(store, state, &name),
        })
    }

    /// In control of the show: the primary, or a backup that has taken over.
    fn leading(self, state: &RedundancyState, name: &str) -> Self {
        let mut said = Vec::new();
        let is_primary = state.role == RedundancyRole::Primary;
        match &state.peer {
            Some(peer) if is_primary => said.extend(texts::backup_text(state, peer)),
            Some(_) if state.link == LinkState::Connected => {
                said.push((Tone::Plain, t!("redundancy.bar.locked_there", name = name)));
            }
            Some(_) => said.push(warning(t!("redundancy.bar.not_connected", name = name))),
            None => match &state.link {
                LinkState::NotListening(_) => said.push(texts::link_text(state)),
                _ => said.push((Tone::Plain, t!("redundancy.bar.not_paired"))),
            },
        }
        if let Some(limits) = &state.limits {
            said.extend(texts::limits_text(limits, name, true).into_iter().map(warning));
        }
        if let Some(pilot) = &state.pilot {
            said.extend(texts::tone_warnings(pilot, name).into_iter().map(warning));
        }
        let headline = match (is_primary, &state.taken) {
            (true, _) => texts::role_name(RedundancyRole::Primary),
            (false, Some(taken)) => t!("redundancy.bar.in_control_since", time = texts::clock(taken.at)),
            (false, None) => t!("redundancy.bar.in_control"),
        };
        Self { look: if is_primary { Look::Quiet } else { Look::Backup }, headline, said, ..self }
    }

    fn backup(self, store: &Store, state: &RedundancyState, name: &str) -> Self {
        let show = store.show.as_ref();
        let mut said = Vec::new();
        let headline = match state.phase {
            Phase::Following => t!("redundancy.bar.following", name = name),
            Phase::OnItsOwn => t!("redundancy.bar.on_its_own"),
            _ => t!("redundancy.role.backup"),
        };
        if state.phase == Phase::OnItsOwn {
            said.push(warning(match state.trouble {
                Some(trouble) => {
                    t!("redundancy.bar.lost_since", name = name, time = texts::clock(trouble.since))
                }
                None => t!("redundancy.bar.not_connected", name = name),
            }));
        }
        if state.lacks.is_empty() {
            said.push((Tone::Good, t!("redundancy.bar.ready")));
        } else {
            // (That it is not connected is said already.)
            let lacks = state.lacks.iter().copied();
            let lacks: Vec<_> = lacks
                .filter(|lack| state.phase != Phase::OnItsOwn || *lack != NotReady::NotConnected)
                .collect();
            said.extend(texts::lacks_in_short(&lacks).into_iter().map(warning));
        }
        if let Some(together) = state.together.as_ref().filter(|_| state.phase == Phase::Following) {
            if !together.lacks.is_empty() {
                let cues = texts::cue_labels(show, &together.lacks);
                said.push(warning(t!("redundancy.bar.cues_missing", cues = cues)));
            }
            if let Some(ms) = together.apart_ms {
                said.push((Tone::Plain, t!("redundancy.bar.apart", ms = ms)));
            }
        }
        if state.phase == Phase::OnItsOwn && !state.unsent.is_empty() {
            said.push(warning(t!("redundancy.unsent.count", count = state.unsent.len())));
        }
        if let Some(go) = state.last_go {
            let cue = texts::cue_labels(show, &[go.cue]);
            said.push((Tone::Plain, t!("redundancy.bar.last_go", cue = cue)));
        }
        if let Some(trouble) = state.trouble.filter(|_| state.phase != Phase::OnItsOwn) {
            said.push(warning(texts::failure_question(trouble.failure, name, trouble.since).0));
        }
        if let Some((file, problem)) = state.media.as_ref().and_then(|media| media.problem.as_ref()) {
            said.push(warning(format!("{file}: {}", texts::problem_text(problem))));
        }
        if let Some(pilot) = &state.pilot {
            // (A tone that is gone is said already.)
            let gone = pilot.listens.as_ref().is_some_and(|listens| listens.hears == Hears::Gone);
            if !gone || state.trouble.is_none() {
                said.extend(texts::tone_warnings(pilot, name).into_iter().map(warning));
            }
        }
        if state.unsaved_there {
            said.push((Tone::Plain, t!("redundancy.bar.unsaved_there", name = name)));
        }
        let take_over = match (show, state.phase) {
            (None, _) => None,
            (Some(_), Phase::Preparing) => Some(TakeOver::Second),
            (Some(_), _) => Some(TakeOver::First),
        };
        Self { look: Look::Backup, headline, said, take_over, ..self }
    }
}

fn stood_down(state: &RedundancyState, name: &str) -> Vec<Said> {
    let mut said = vec![(Tone::Plain, t!("redundancy.bar.controls_locked"))];
    if state.link != LinkState::Connected {
        said.push(warning(t!("redundancy.bar.not_connected", name = name)));
    }
    said
}

fn dot() -> Div {
    div().flex_none().text_color(rgb(color::DIM)).child("·")
}

/// The bar of one window.
pub struct RedundancyBar {
    store: Entity<Store>,
    dialogs: Entity<DialogHost>,
    /// In the main window; a panel in a window of its own has less room, and says nothing while all is quiet.
    main: bool,
    refused: u32,
    lit: Option<Instant>,
    /// The messages that were not sent, while they are unfolded.
    unsent: Option<Entity<UnsentList>>,
    _observe: Subscription,
}

impl RedundancyBar {
    pub fn new(
        store: Entity<Store>,
        dialogs: Entity<DialogHost>,
        main: bool,
        cx: &mut Context<Self>,
    ) -> Self {
        let refused = store.read(cx).state.redundancy.refused;
        let observe = cx.observe(&store, |this: &mut Self, store, cx| {
            let refused = store.read(cx).state.redundancy.refused;
            if refused > this.refused {
                this.light_up(cx);
            }
            this.refused = refused;
            // Nothing left of them: later ones are folded again.
            let state = &store.read(cx).state.redundancy;
            if state.unsent.is_empty() || !state.phase.leads() {
                this.unsent = None;
            }
            cx.notify();
        });
        Self { store, dialogs, main, refused, lit: None, unsent: None, _observe: observe }
    }

    fn light_up(&mut self, cx: &mut Context<Self>) {
        self.lit = Some(cx.background_executor().now());
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(FLASH).await;
            let _ = this.update(cx, |_, cx| cx.notify());
        })
        .detach();
    }

    pub(super) fn is_lit(&self, cx: &Context<Self>) -> bool {
        let now = cx.background_executor().now();
        self.lit.is_some_and(|lit| now.saturating_duration_since(lit) < FLASH)
    }

    fn call(&self, call: Call, cx: &mut Context<Self>) {
        self.store.read(cx).send(|reply| Request::Redundancy(call, reply), cx);
    }

    /// The size of the bar's large buttons, less where there is little room.
    fn large(&self, button: Button, label: String) -> Button {
        let (height, padding) = if self.main { (11.0, 6.0) } else { (9.0, 4.0) };
        button
            .tab_stop(false)
            .flex_none()
            .min_h(space(height))
            .px(space(padding))
            .text(if self.main { text::BASE } else { text::SM })
            .accessibility_label(label.clone())
            .child(label)
    }

    fn take_over(&self, which: TakeOver, cx: &mut Context<Self>) -> Button {
        let button = match which {
            TakeOver::First => filled("take-over", color::VAMP, color::BACKUP_FG),
            TakeOver::Second => {
                pill("take-over", color::FG).rounded(radius::LG).font_weight(FontWeight::SEMIBOLD)
            }
        };
        let takes_again = self.store.read(cx).state.redundancy.phase == Phase::StoodDown;
        let label = if takes_again { t!("redundancy.take_over_again") } else { t!("redundancy.take_over") };
        self.large(button, label).on_click(cx.listener(|this, click, _, cx| {
            if !crate::widgets::by_key(click) {
                this.call(Call::TakeOver { by_control: false }, cx);
            }
        }))
    }
}

impl Render for RedundancyBar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let bar = Bar::of(self.store.read(cx)).filter(|bar| self.main || bar.look != Look::Quiet);
        let Some(bar) = bar else {
            self.dialogs.update(cx, |dialogs, _| dialogs.spare(None, window));
            return div().into_any_element();
        };
        let lit = self.is_lit(cx);
        let (fill, line) = match (bar.look, lit) {
            (Look::Quiet, false) => (color::PANEL, color::LINE),
            (Look::Quiet, true) => (color::MODE, color::LINE),
            (Look::Backup, false) => (color::ROW_VAMP, color::BACKUP_LINE),
            (Look::Backup, true) => (color::BACKUP_LIT, color::VAMP),
            (Look::Alarm, false) => (color::STOP_BG, color::STOP_BG),
            (Look::Alarm, true) => (color::STOP, color::STOP_SOFT),
        };
        let quiet = bar.look == Look::Quiet;
        let headline = div()
            .id("redundancy-headline")
            .text(if quiet || !self.main { text::SM } else { text::BASE })
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(rgb(if bar.look == Look::Backup { color::VAMP_SOFT } else { color::FG }))
            .child(bar.headline.clone())
            .test_support();
        let colour = |tone| match (tone, bar.look) {
            (Tone::Good, _) => color::GO,
            (Tone::Plain, Look::Alarm) => color::FG,
            (Tone::Plain, _) => color::FG_2,
            (Tone::Warning, _) => color::FADE_SOFT,
        };
        let mut said = div().id("redundancy-said").flex().flex_wrap().gap_x(space(2.0)).text(if self.main {
            text::SM
        } else {
            text::XS
        });
        // The dot between two goes with the one before it: a line that is full ends with one, and none begins with one.
        let last = bar.said.len().saturating_sub(1);
        for (at, (tone, text_)) in bar.said.iter().enumerate() {
            said = said.child(
                div()
                    .flex()
                    .min_w_0()
                    .gap(space(2.0))
                    .child(div().min_w_0().text_color(rgb(colour(*tone))).child(text_.clone()))
                    .when(at < last, |this| this.child(dot())),
            );
        }
        let words = [bar.headline.clone()].into_iter().chain(bar.said.iter().map(|(_, text_)| text_.clone()));
        let words = div()
            .id("redundancy-words")
            .role(Role::Status)
            .aria_label(SharedString::from(crate::format::joined(words)))
            .flex()
            .flex_1()
            .flex_basis(space(75.0))
            .min_w_0()
            .map(
                |this| {
                    if quiet { this.flex_wrap().items_center().gap_x(space(2.0)) } else { this.flex_col() }
                },
            )
            .child(headline)
            .children((quiet && !bar.said.is_empty()).then(dot))
            .child(said.test_support())
            .test_support();
        // In the quiet bar no higher than its other content, or the bar would grow as they come.
        let small = if quiet { 6.0 } else { 9.0 };
        let question = bar.question.map(|matter| {
            let button = pill("redundancy-question", color::FADE_SOFT)
                .rounded(radius::LG)
                .tab_stop(false)
                .min_h(space(small))
                .px(space(3.0))
                .text(text::SM)
                .accessibility_label(matter.short())
                .child(matter.short());
            button.on_click(cx.listener(move |this, _, _, cx| {
                this.store.update(cx, |store, cx| super::matter::open(store, matter, cx));
            }))
        });
        let unsent = (bar.unsent > 0).then(|| {
            let label = t!("redundancy.unsent.count", count = bar.unsent);
            let caret = if self.unsent.is_some() { Icon::CaretUp } else { Icon::CaretDown };
            pill("redundancy-unsent", color::FADE_SOFT)
                .rounded(radius::LG)
                .tab_stop(false)
                .min_h(space(small))
                .px(space(3.0))
                .text(text::SM)
                .accessibility_label(label.clone())
                .toggled(self.unsent.is_some())
                .child(div().flex().items_center().gap(space(2.0)).child(label).child(icon(caret, px(12.0))))
                .on_click(cx.listener(|this, _, _, cx| {
                    let store = this.store.clone();
                    let folded = this.unsent.take().is_none();
                    this.unsent = folded.then(|| cx.new(|cx| UnsentList::new(store, cx)));
                    cx.notify();
                }))
        });
        let join = bar.join.map(|possible| {
            let label = t!("redundancy.join");
            self.large(filled("redundancy-join", color::FG, color::STOP_FG), label)
                .disabled(!possible)
                .on_click(cx.listener(|this, _, _, cx| this.call(Call::Join, cx)))
        });
        let take_over = bar.take_over.map(|which| self.take_over(which, cx));
        let settings = self.main.then(|| {
            let label = t!("redundancy.settings");
            icon_button("redundancy-settings", Icon::GearSix, 16.0, true)
                .tab_stop(false)
                .accessibility_label(label.clone())
                .with_tip(Tip::new(label).side(Side::Bottom))
                .on_click(cx.listener(|this, _, _, cx| {
                    let settings = DialogKind::Settings(Some(SettingsTab::Redundancy));
                    this.store.update(cx, |store, cx| store.open_dialog(settings, cx));
                }))
        });
        let any =
            [question.is_some(), unsent.is_some(), join.is_some(), take_over.is_some(), settings.is_some()];
        // Together: in a narrow window all of them go below, at the right.
        let buttons = any.contains(&true).then(|| {
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_end()
                .ml_auto()
                .gap(space(3.0))
                .children(question)
                .children(unsent)
                .children(join)
                .children(take_over)
                .children(settings)
        });
        // Dialogs are laid out around it.
        let dialogs = self.dialogs.clone();
        let place = canvas(
            move |bounds, window, cx| dialogs.update(cx, |dialogs, _| dialogs.spare(Some(bounds), window)),
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0();
        let padding = if quiet { 1.0 } else { 2.5 };
        let bar = div()
            .id("redundancy-bar")
            .relative()
            .flex()
            .flex_none()
            .flex_wrap()
            .w_full()
            .min_h(px(if quiet { 34.0 } else { 0.0 }))
            .items_center()
            .gap_x(space(3.0))
            .gap_y(space(2.0))
            .px(space(if self.main { 5.0 } else { 3.0 }))
            .py(space(padding))
            .bg(rgb(fill))
            .border_y_1()
            .border_color(rgb(line))
            .child(place)
            .child(words)
            .children(buttons)
            .test_support();
        div()
            .flex()
            .flex_none()
            .flex_col()
            .w_full()
            .child(bar)
            .children(self.unsent.clone())
            .into_any_element()
    }
}
