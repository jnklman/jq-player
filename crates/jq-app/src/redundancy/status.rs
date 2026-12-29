//! The state of the two computers in the header, left of the audio device and drawn as its status, while there is a second
//! one: a dot ([`Overview::dot`]: violet on the backup, red on a primary that was taken over from, until it follows as the
//! backup) and a short line ([`Overview::headline`]); the connection's state in the tooltip. A click opens the popover ([`RedundancyMenu`]) with what there is to know, the question that
//! waits, the messages that may not have been sent, "Take over" and the settings.
//!
//! "Take over" takes no key, not even with the focus: it is no Tab stop, and Space and Enter may be GO.
//!
//! What is pressed on a computer that is not in control is refused by the backend, and the indicator's text lights up.

use std::ops::Range;
use std::time::{Duration, Instant};

use gpui_kit::prelude::*;
use gpui_kit::{
    Anchor, App, Context, DismissEvent, Entity, EventEmitter, FocusHandle, Focusable, FontWeight,
    ScrollHandle, StyledText, Subscription, TestSupportExt, Window, div, px, rgb,
};
use jq_backend::backend::Request;
use jq_backend::redundancy::{Call, Hears, LinkState, NotReady, Phase, RedundancyState};
use jq_core::RedundancyRole;

use super::matter::{Matter, waiting};
use super::texts::{self, Said, Tone, other};
use super::unsent::UnsentList;
use crate::dialogs::DialogKind;
use crate::dialogs::settings::SettingsTab;
use crate::format::joined;
use crate::i18n::t;
use crate::store::Store;
use crate::theme::{StyleExt, color, radius, space, text};
use crate::widgets::{
    Button, PopoverExt, Side, Tip, TipExt, button, by_key, filled, ghost, hint, outline, pill,
    scrolling_panel,
};

/// How long the indicator lights up when something was refused.
const FLASH: Duration = Duration::from_millis(350);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Look {
    /// The primary.
    Quiet,
    Backup,
    /// Another computer has taken the show over from this one.
    Alarm,
}

/// What is said of the two computers and offered.
#[derive(Clone, Debug, PartialEq)]
pub struct Overview {
    pub look: Look,
    /// What the indicator says.
    pub headline: String,
    /// The role and name of this computer, "Primary · FOH-1".
    pub computer: String,
    /// The other computer and how it is reached, while the two are connected.
    pub connection: Option<String>,
    pub said: Vec<Said>,
    pub take_over: Option<TakeOver>,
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

impl Overview {
    /// `None`: there is no second computer.
    pub fn of(store: &Store) -> Option<Self> {
        let state = &*store.state.redundancy;
        if state.role == RedundancyRole::Standalone {
            return None;
        }
        let overview = Self {
            look: Look::Quiet,
            headline: String::new(),
            computer: joined([texts::role_name(state.role), state.name.clone()]),
            connection: texts::connection_text(state),
            said: Vec::new(),
            take_over: None,
            question: waiting(store),
            unsent: if state.phase.leads() { state.unsent.len() } else { 0 },
        };
        let name = other(state);
        Some(match state.phase {
            Phase::Alone | Phase::Leading => overview.leading(state, &name),
            Phase::StoodDown => Self {
                look: Look::Alarm,
                headline: t!("redundancy.status.stood_down", name = name),
                said: stood_down(state, &name),
                take_over: store.show.is_some().then_some(TakeOver::Second),
                ..overview
            },
            Phase::Preparing | Phase::Following | Phase::OnItsOwn => overview.backup(store, state, &name),
        })
    }

    /// The colour of the dot: what is wrong before what this computer is.
    pub fn dot(&self) -> u32 {
        let warns = self.question.is_some()
            || self.unsent > 0
            || self.said.iter().any(|(tone, _)| *tone == Tone::Warning);
        let good = self.said.iter().any(|(tone, _)| *tone == Tone::Good);
        match self.look {
            Look::Alarm => color::STOP_SOFT,
            _ if warns => color::FADE,
            Look::Backup => color::VAMP,
            Look::Quiet if good => color::GO,
            Look::Quiet => color::MUTED_FOREGROUND,
        }
    }

    /// In control of the show: the primary, or a backup that has taken over.
    fn leading(self, state: &RedundancyState, name: &str) -> Self {
        let mut said = Vec::new();
        let is_primary = state.role == RedundancyRole::Primary;
        match &state.peer {
            Some(peer) if is_primary => said.extend(texts::backup_text(state, peer)),
            Some(_) if state.link == LinkState::Connected => {
                said.push((Tone::Plain, t!("redundancy.status.locked_there", name = name)));
            }
            Some(_) => said.push(warning(t!("redundancy.status.not_connected", name = name))),
            None => match &state.link {
                LinkState::NotListening(_) => said.push(texts::link_text(state)),
                _ => said.push((Tone::Plain, t!("redundancy.status.not_paired"))),
            },
        }
        if let Some(taken) = state.taken {
            said.push((Tone::Plain, t!("redundancy.status.took_over", time = texts::clock(taken.at))));
        }
        if let Some(limits) = &state.limits {
            said.extend(texts::limits_text(limits, name, true).into_iter().map(warning));
        }
        if let Some(pilot) = &state.pilot {
            said.extend(texts::tone_warnings(pilot, name).into_iter().map(warning));
        }
        let (look, headline) = if is_primary {
            (Look::Quiet, texts::role_name(RedundancyRole::Primary))
        } else {
            (Look::Backup, t!("redundancy.status.in_control"))
        };
        Self { look, headline, said, ..self }
    }

    fn backup(self, store: &Store, state: &RedundancyState, name: &str) -> Self {
        let show = store.show.as_ref();
        let mut said = Vec::new();
        let headline = match state.phase {
            Phase::Following => t!("redundancy.status.following", name = name),
            Phase::OnItsOwn => t!("redundancy.status.on_its_own"),
            _ => t!("redundancy.role.backup"),
        };
        // (It may be back, started anew, while this one plays on.)
        if state.phase == Phase::OnItsOwn && (state.trouble.is_some() || state.link != LinkState::Connected) {
            said.push(warning(match state.trouble {
                Some(trouble) => {
                    t!("redundancy.status.lost_since", name = name, time = texts::clock(trouble.since))
                }
                None => t!("redundancy.status.not_connected", name = name),
            }));
        }
        if state.lacks.is_empty() {
            said.push((Tone::Good, t!("redundancy.status.ready")));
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
                said.push(warning(t!("redundancy.status.cues_missing", cues = cues)));
            }
            if let Some(ms) = together.apart_ms {
                said.push((Tone::Plain, t!("redundancy.status.apart", ms = ms)));
            }
        }
        if state.phase == Phase::OnItsOwn && !state.unsent.is_empty() {
            said.push(warning(t!("redundancy.unsent.count", count = state.unsent.len())));
        }
        if let Some(go) = state.last_go {
            let cue = texts::cue_labels(show, &[go.cue]);
            said.push((Tone::Plain, t!("redundancy.status.last_go", cue = cue)));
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
            said.push((Tone::Plain, t!("redundancy.status.unsaved_there", name = name)));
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
    let mut said = vec![
        warning(t!("redundancy.status.stood_down", name = name)),
        (Tone::Plain, t!("redundancy.status.controls_locked")),
    ];
    if state.link != LinkState::Connected {
        said.push(warning(t!("redundancy.status.not_connected", name = name)));
    }
    said
}

/// The indicator of one window.
pub struct RedundancyStatus {
    store: Entity<Store>,
    refused: u32,
    lit: Option<Instant>,
    _observe: Subscription,
}

impl RedundancyStatus {
    pub fn new(store: Entity<Store>, cx: &mut Context<Self>) -> Self {
        let refused = store.read(cx).state.redundancy.refused;
        let observe = cx.observe(&store, |this: &mut Self, store, cx| {
            let refused = store.read(cx).state.redundancy.refused;
            if refused > this.refused {
                this.light_up(cx);
            }
            this.refused = refused;
            cx.notify();
        });
        Self { store, refused, lit: None, _observe: observe }
    }

    /// Whether there is anything to show: a second computer.
    pub fn shown(store: &Store) -> bool {
        store.state.redundancy.role != RedundancyRole::Standalone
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
}

impl Render for RedundancyStatus {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(overview) = Overview::of(self.store.read(cx)) else {
            return div().into_any_element();
        };
        // Drawn as the audio device's status: no surface of its own; a refused press lights up its text.
        let foreground = if self.is_lit(cx) { color::FG } else { color::MUTED_FOREGROUND };
        let label = t!("redundancy.status.label", state = overview.headline.as_str());
        let (_, connection) = texts::link_text(&self.store.read(cx).state.redundancy);
        let trigger = button("redundancy", foreground, None)
            .accessibility_label(label)
            .min_w_0()
            .max_w(px(320.0))
            .with_tip(Tip::new(connection).side(Side::Bottom))
            .child(
                div()
                    .flex()
                    .min_w_0()
                    .items_center()
                    .gap(space(1.5))
                    .text(text::XS)
                    .child(div().size(space(2.0)).flex_none().rounded(radius::FULL).bg(rgb(overview.dot())))
                    .child(div().min_w_0().truncate().child(overview.headline)),
            );
        let store = self.store.clone();
        div()
            .flex()
            .min_w_0()
            .child(trigger.popover(Anchor::TopRight, move |window, cx| {
                let store = store.clone();
                cx.new(|cx| RedundancyMenu::new(store, window, cx))
            }))
            .into_any_element()
    }
}

/// The popover, laid out as the audio device's: this computer's role and name, the other one, what is said of the two computers, the question that waits, the messages that may not have been sent,
/// the settings and "Take over".
pub struct RedundancyMenu {
    store: Entity<Store>,
    focus: FocusHandle,
    scroll: ScrollHandle,
    unsent: Entity<UnsentList>,
    _observe: Subscription,
}

impl EventEmitter<DismissEvent> for RedundancyMenu {}

impl Focusable for RedundancyMenu {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl RedundancyMenu {
    pub fn new(store: Entity<Store>, _: &mut Window, cx: &mut Context<Self>) -> Self {
        let observe = cx.observe(&store, |_: &mut Self, store, cx| {
            // Nothing left to show: the second computer is gone.
            if Overview::of(store.read(cx)).is_none() {
                cx.emit(DismissEvent);
            }
            cx.notify();
        });
        let unsent = cx.new(|cx| UnsentList::new(store.clone(), cx));
        Self { store, focus: cx.focus_handle(), scroll: ScrollHandle::new(), unsent, _observe: observe }
    }

    fn take_over(&self, which: TakeOver, cx: &mut Context<Self>) -> Button {
        let button = match which {
            TakeOver::First => filled("take-over", color::VAMP, color::BACKUP_FG),
            TakeOver::Second => outline("take-over", true),
        };
        button.small(t!("redundancy.take_over")).flex_none().tab_stop(false).on_click(cx.listener(
            |this, click, _, cx| {
                if !by_key(click) {
                    let call = Call::TakeOver { by_control: false };
                    this.store.read(cx).send(|reply| Request::Redundancy(call, reply), cx);
                    cx.emit(DismissEvent);
                }
            },
        ))
    }
}

/// All that is said in one line, and where the warnings are in it (in bytes).
pub(super) fn in_one_line(said: &[Said]) -> (String, Vec<Range<usize>>) {
    let line = joined(said.iter().map(|(_, text)| text.clone()));
    let mut warnings = Vec::new();
    let mut from = 0;
    for (tone, text) in said {
        // (Each is in there, in this order.)
        let start = line[from..].find(text.as_str()).map_or(from, |at| from + at);
        from = start + text.len();
        if *tone == Tone::Warning {
            warnings.push(start..from);
        }
    }
    (line, warnings)
}

impl Render for RedundancyMenu {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let title = t!("settings.tab.redundancy");
        let Some(overview) = Overview::of(self.store.read(cx)) else {
            return scrolling_panel("redundancy-panel", title, &self.focus, &self.scroll, [], cx)
                .w(space(96.0))
                .test_support();
        };
        let (said, warnings) = in_one_line(&overview.said);
        let told = joined(
            [overview.computer.clone()].into_iter().chain(overview.connection.clone()).chain([said.clone()]),
        );
        // As the audio device's popover begins: the title, what it is, the details.
        let state = div()
            .id("redundancy-state")
            .role(gpui_kit::Role::Status)
            .aria_label(told)
            .flex()
            .flex_col()
            .gap(space(1.0))
            .child(div().font_weight(FontWeight::MEDIUM).child(title.clone()))
            .child(div().text(text::XS).text_color(rgb(color::FG_2)).child(overview.computer.clone()))
            .children(overview.connection.clone().map(hint))
            .children((!said.is_empty()).then(|| {
                let warnings = warnings.into_iter().map(|range| (range, rgb(color::FADE_SOFT).into()));
                div()
                    .text(text::XS)
                    .text_color(rgb(color::FG_2))
                    .child(StyledText::new(said).with_highlights(warnings))
            }))
            .test_support();
        let question = overview.question.map(|matter| {
            pill("redundancy-question", color::FADE_SOFT)
                .small(matter.short())
                .tab_stop(false)
                .self_start()
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.emit(DismissEvent);
                    this.store.update(cx, |store, cx| super::matter::open(store, matter, cx));
                }))
        });
        let unsent = (overview.unsent > 0).then(|| self.unsent.clone());
        // Closes the popover and opens the settings at the tab of the two computers.
        let settings = ghost("redundancy-settings", true).small(t!("redundancy.status.settings")).on_click(
            cx.listener(|this, _, _, cx| {
                cx.emit(DismissEvent);
                let settings = DialogKind::Settings(Some(SettingsTab::Redundancy));
                this.store.update(cx, |store, cx| store.open_dialog(settings, cx));
            }),
        );
        let take_over = overview.take_over.map(|which| self.take_over(which, cx));
        let footer =
            div().flex().items_center().justify_between().gap(space(2.0)).child(settings).children(take_over);
        let content = [Some(state.into_any_element())]
            .into_iter()
            .chain([question.map(IntoElement::into_any_element), unsent.map(IntoElement::into_any_element)])
            .chain([Some(footer.into_any_element())])
            .flatten();
        scrolling_panel("redundancy-panel", title, &self.focus, &self.scroll, content, cx)
            .w(space(96.0))
            .test_support()
    }
}
