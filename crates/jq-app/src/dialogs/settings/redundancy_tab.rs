//! The redundancy tab: what this computer is beside another one with the same show, how the two are connected, when the
//! backup takes over, the pilot tones, and whether all is as it should be. The one tab that is there without a show too.
//! Its status says how the two stand; a switch turns redundancy on, and while it is off the rest stays in view, disabled,
//! with the role it would have.
//!
//! What is set is part of the draft and applied with the dialog, but not among the other settings
//! ([`Call::Set`], and [`Call::Rename`] for this computer's name, which the dialog keeps apart: [`renamed`]): the two
//! computers are apart from the show. Pairing, removing the other computer and searching for primaries act at once.
//!
//! Applying another role while something runs or the other computer is connected asks first, and so does another port or
//! address while it is connected ([`asks_first`]).

use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Context, Entity, FontWeight, SharedString, Subscription, Window, div, rgb};
use jq_backend::backend::Request;
use jq_backend::redundancy::{Call, Found, LinkState, NotReady, RedundancyState, Sends};
use jq_core::{LocalSettings, PilotTone, RedundancyRole, RedundancySettings, TakeoverMode, ToneInput};

use super::SettingsDialog;
use super::inputs::{InputLists, asio_output, channel_choices as input_channels, usable};
use super::search::{Badge, Panel};
use super::tabs::{
    SELECT_WIDTH, draft_select, draft_switch_with, live_input, short_field_with, show_live, status_bar,
    with_hints,
};
use crate::audio_setup::{bus_channels, known_name, positive_or_none};
use crate::format::{db, device_name};
use crate::i18n::t;
use crate::model::View;
use crate::redundancy::texts::{self, Said, Tone, other};
use crate::store::Store;
use crate::theme::{StyleExt, color, font, space, text};
use crate::widgets::{
    Choice, NumberSpec, SliderField, SliderSpec, Status, Toggle, ToggleLook, destructive, hint, outline,
    primary, select, status_line, text_input, toggle_group_with, with_missing,
};

/// Channels offered of an output that does not tell how many it has.
const UNKNOWN_CHANNELS: usize = 32;

/// What the tab keeps between frames.
pub struct RedundancyFields {
    pub(super) port: Entity<InputState>,
    pub(super) address: Entity<InputState>,
    address_port: Entity<InputState>,
    name: Entity<InputState>,
    /// The name typed, where it is not the one the computer has: applied with the rest.
    pub(super) typed_name: Option<String>,
    pub(super) code: Entity<InputState>,
    level: Entity<SliderField>,
    /// The audio host to choose the tone's input from while none is set; `None`: the default one.
    host: Option<String>,
    /// Primaries are being looked for.
    searching: bool,
    /// The role shown while redundancy is off, and taken when it is turned on: the one it had last.
    role: RedundancyRole,
}

/// `state` as a port typed; an entry that is none keeps the one before.
fn port_field(
    of: fn(&mut RedundancySettings) -> &mut u16,
    subscriptions: &mut Vec<Subscription>,
    window: &mut Window,
    cx: &mut Context<SettingsDialog>,
) -> Entity<InputState> {
    live_input(
        move |draft, typed| {
            if let Some(port) = positive_or_none(typed) {
                *of(&mut draft.redundancy) = port;
            }
        },
        move |draft| of(&mut draft.redundancy.clone()).to_string(),
        subscriptions,
        window,
        cx,
    )
}

impl RedundancyFields {
    pub fn new(
        subscriptions: &mut Vec<Subscription>,
        window: &mut Window,
        cx: &mut Context<SettingsDialog>,
    ) -> Self {
        let port = port_field(|settings| &mut settings.port, subscriptions, window, cx);
        let address_port = port_field(|settings| &mut settings.address_port, subscriptions, window, cx);
        let address = cx.new(|cx| InputState::new(window, cx));
        subscriptions.push(cx.subscribe(&address, |this, address, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                let typed = address.read(cx).value().trim().to_owned();
                this.draft.redundancy.address = Some(typed).filter(|typed| !typed.is_empty());
                cx.notify();
            }
        }));
        let name = cx.new(|cx| InputState::new(window, cx));
        subscriptions.push(cx.subscribe(&name, |this, name, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                let typed = name.read(cx).value().trim().to_owned();
                let differs = typed != this.store.read(cx).state.redundancy.name;
                this.fields.redundancy.typed_name = differs.then_some(typed);
                cx.notify();
            }
        }));
        let code = cx.new(|cx| InputState::new(window, cx));
        subscriptions.push(cx.subscribe(&code, |this, _, event: &InputEvent, cx| match event {
            InputEvent::PressEnter { .. } => pair(this, cx),
            InputEvent::Change => cx.notify(),
            _ => {}
        }));
        let (range, default) = (PilotTone::LEVEL_RANGE, PilotTone::default().level_db);
        let write = |draft: &mut LocalSettings, level| draft.redundancy.tone.level_db = level;
        let level = level_slider(t!("redundancy.tab.level"), range, default, write, window, cx);
        Self {
            port,
            address,
            address_port,
            name,
            typed_name: None,
            code,
            level,
            host: None,
            searching: false,
            role: RedundancyRole::Primary,
        }
    }

    /// The audio host whose inputs are offered for the other computer's tone.
    fn host<'a>(&'a self, tone: &'a PilotTone) -> Option<&'a str> {
        tone.input.as_ref().map_or(self.host.as_deref(), |input| input.host.as_deref())
    }
}

/// A slider for the level (dBFS, in `range`) of a signal on a channel of its own, which `write` puts into the draft.
pub(super) fn level_slider(
    name: String,
    range: std::ops::RangeInclusive<f64>,
    default: f64,
    write: fn(&mut LocalSettings, f64),
    window: &mut Window,
    cx: &mut Context<SettingsDialog>,
) -> Entity<SliderField> {
    let (min, max) = range.into_inner();
    let number = NumberSpec { min: Some(min), max: Some(max), step: 1.0, integer: false, optional: false };
    let slider = cx.new(|cx| {
        let spec = SliderSpec { min, max, step: 1.0, reset: Some(default) };
        SliderField::new(name, spec, number, window, cx)
    });
    let dialog = cx.weak_entity();
    slider.update(cx, |slider, cx| {
        let set = move |level: f64, cx: &mut App| {
            let _ = dialog.update(cx, |this, cx| {
                write(&mut this.draft, level.clamp(min, max));
                cx.notify();
            });
        };
        let (live, commit, typed) = (set.clone(), set.clone(), set);
        slider.on_change(move |level, _, cx| live(level, cx));
        slider.on_commit(move |level, _, cx| commit(level, cx));
        slider.on_number(move |level, _, cx| typed(level, cx), cx);
        slider.number(number, Some("dBFS".into()), window, cx);
        slider.format(|level| format!("{}FS", db(Some(level))));
    });
    slider
}

/// The [`level_slider`] at `level`, which stands beside it.
pub(super) fn level_line(
    slider: &Entity<SliderField>,
    name: String,
    level: f64,
    disabled: bool,
    window: &mut Window,
    cx: &mut Context<SettingsDialog>,
) -> AnyElement {
    slider.update(cx, |slider, cx| {
        slider.set_name(name, cx);
        slider.show(level, level, disabled, window, cx);
    });
    let shown = mono(format!("{}FS", db(Some(level)))).flex_none().text(text::XS);
    div()
        .flex()
        .items_center()
        .gap(space(3.0))
        .child(div().w_full().max_w(space(SELECT_WIDTH)).child(slider.clone()))
        .child(shown)
        .into_any_element()
}

/// What can be chosen for a signal on a channel of its own: none, or one of the `limit` the output has (`None`: unknown);
/// one it lacks (`current`) stays, marked.
pub(super) fn channel_choices(limit: Option<usize>, current: Option<usize>) -> Vec<Choice<Option<usize>>> {
    let label = |channel: usize| t!("routing.channel", channel = channel);
    let mut choices = vec![Choice::new(None, t!("redundancy.tab.no_channel"))];
    choices.extend((1..=limit.unwrap_or(UNKNOWN_CHANNELS)).map(|at| Choice::new(Some(at), label(at))));
    let own = current.map(|channel| {
        if limit.is_none_or(|limit| channel <= limit) {
            label(channel)
        } else {
            format!("{} ({})", label(channel), t!("routing.is_missing"))
        }
    });
    with_missing(choices, current.map(Some).as_ref(), own.unwrap_or_default())
}

fn call(this: &SettingsDialog, call: Call, cx: &mut Context<SettingsDialog>) {
    this.store.read(cx).send(|reply| Request::Redundancy(call, reply), cx);
}

fn pair(this: &mut SettingsDialog, cx: &mut Context<SettingsDialog>) {
    let code = this.fields.redundancy.code.read(cx).value().trim().to_owned();
    let state = &this.store.read(cx).state.redundancy;
    if !code.is_empty() && is_applied(this, state) {
        call(this, Call::Pair(code), cx);
    }
}

fn search(this: &mut SettingsDialog, on: bool, cx: &mut Context<SettingsDialog>) {
    this.fields.redundancy.searching = on;
    call(this, Call::Search(on), cx);
    cx.notify();
}

/// The name to apply, if one was typed: `None` in it is the computer's own name.
pub fn renamed(this: &SettingsDialog) -> Option<Call> {
    let typed = this.fields.redundancy.typed_name.clone()?;
    Some(Call::Rename(Some(typed).filter(|typed| !typed.is_empty())))
}

/// Ends what is only there while the tab is looked at: the search, and the code.
pub fn leave(this: &SettingsDialog, cx: &App) {
    let store = this.store.read(cx);
    let ends = [
        (this.fields.redundancy.searching, Call::Search(false)),
        (store.state.redundancy.pairing_code.is_some(), Call::ShowCode(false)),
    ];
    for (_, call) in ends.into_iter().filter(|(is_on, _)| *is_on) {
        store.send(|reply| Request::Redundancy(call, reply), cx);
    }
}

/// What the connection is made by: with anything else here it is another one.
fn connection(of: &RedundancySettings) -> (RedundancyRole, Option<&str>, u16) {
    match of.role {
        RedundancyRole::Standalone => (of.role, None, 0),
        RedundancyRole::Primary => (of.role, None, of.port),
        RedundancyRole::Backup => (of.role, of.address.as_deref(), of.address_port),
    }
}

/// Whether the connection is set up as the draft has it: only then can the two be paired.
fn is_applied(this: &SettingsDialog, state: &RedundancyState) -> bool {
    let draft = &this.draft.redundancy;
    connection(draft) == connection(&state.settings)
        && (draft.role != RedundancyRole::Backup || draft.address.is_some())
}

/// What the draft would cut off if it were applied now: the question before that, its text and the answer that does it.
pub fn asks_first(draft: &RedundancySettings, store: &Store) -> Option<(String, String, String)> {
    let state = &store.state.redundancy;
    let is_connected = state.role != RedundancyRole::Standalone && state.link == LinkState::Connected;
    if draft.role == state.settings.role {
        let cuts = is_connected && connection(draft) != connection(&state.settings);
        return cuts.then(|| {
            let text_ = t!("redundancy.tab.link_connected", name = other(state));
            (t!("redundancy.tab.change_link"), text_, t!("redundancy.tab.change_link_now"))
        });
    }
    let running = store.state.active.len();
    let (title, change) = match draft.role {
        RedundancyRole::Standalone if is_connected => {
            (t!("redundancy.tab.disconnect"), t!("redundancy.tab.disconnect_now"))
        }
        RedundancyRole::Standalone => (t!("redundancy.tab.turn_off"), t!("redundancy.tab.turn_off_now")),
        RedundancyRole::Primary | RedundancyRole::Backup => {
            (t!("redundancy.tab.change_role"), t!("redundancy.tab.change_role_now"))
        }
    };
    let text_ = if is_connected {
        t!("redundancy.tab.role_connected", name = other(state))
    } else if running > 0 {
        t!("redundancy.tab.role_running", count = running)
    } else {
        return None;
    };
    Some((title, text_, change))
}

/// Keeps the settings of the two computers as they are now where the draft has not changed them, whoever else has.
pub fn follow(this: &mut SettingsDialog, cx: &App) {
    let now = &this.store.read(cx).state.redundancy.settings;
    let (draft, initial) = (&mut this.draft.redundancy, &mut this.initial.redundancy);
    if initial == now {
        return;
    }
    macro_rules! keep {
        ($($field:ident),*) => { $(if draft.$field == initial.$field { draft.$field = now.$field.clone(); })* };
    }
    keep!(role, port, address, address_port, takeover, tone);
    *initial = now.clone();
}

/// Looks for the audio inputs once one is to be chosen.
pub(super) fn wanted_host(this: &SettingsDialog) -> Option<Option<&str>> {
    let settings = &this.draft.redundancy;
    settings.tone.on.then(|| this.fields.redundancy.host(&settings.tone))
}

pub fn redundancy_tab(
    this: &mut SettingsDialog,
    panel: &mut Panel,
    window: &mut Window,
    cx: &mut Context<SettingsDialog>,
) {
    let state = this.store.read(cx).state.redundancy.clone();
    let draft = this.draft.redundancy.clone();
    let off = draft.role == RedundancyRole::Standalone;
    if !off {
        this.fields.redundancy.role = draft.role;
    }
    let role = this.fields.redundancy.role;
    panel.status(|| status(this, &state, cx));
    panel.group(None);
    panel.row(t!("redundancy.tab.enabled"), t!("redundancy.tab.role_keywords"), || {
        let label = t!("redundancy.tab.enable");
        let write = move |draft: &mut LocalSettings, on| {
            draft.redundancy.role = if on { role } else { RedundancyRole::Standalone };
        };
        draft_switch_with("redundancy-enabled", !off, false, label, write, window, cx)
    });
    panel.row(t!("redundancy.tab.role"), t!("redundancy.tab.role_keywords"), || {
        let weak = cx.weak_entity();
        let roles = [RedundancyRole::Primary, RedundancyRole::Backup];
        let items = roles.map(|role| Toggle { value: role, label: texts::role_name(role).into() }).into();
        let set = move |role, _: &mut Window, cx: &mut App| {
            let _ = weak.update(cx, |this, cx| {
                this.draft.redundancy.role = role;
                cx.notify();
            });
        };
        let look = ToggleLook { disabled: off, ..ToggleLook::default() };
        let toggle = toggle_group_with("redundancy-role", items, Some(role), look, set, window, cx)
            .aria_label(SharedString::from(t!("redundancy.tab.role")));
        div().flex().child(toggle).into_any_element()
    });
    panel.row(t!("redundancy.tab.name"), String::new(), || {
        let input = this.fields.redundancy.name.clone();
        if this.fields.redundancy.typed_name.is_none() {
            show_live(&input, state.name.clone(), window, cx);
        }
        let label = SharedString::from(t!("redundancy.tab.name"));
        div().w_full().max_w(space(60.0)).child(text_input(&input, off).aria_label(label)).into_any_element()
    });
    panel.group(Some(t!("redundancy.tab.connection")));
    match role {
        RedundancyRole::Backup => backup_rows(this, panel, &state, off, window, cx),
        RedundancyRole::Primary | RedundancyRole::Standalone => {
            primary_rows(this, panel, &state, off, window, cx);
        }
    }
    tone_rows(this, panel, &state, off, window, cx);
}

/// The status above the tab: off, or the connection and what else is to be known of the two.
fn status(this: &SettingsDialog, state: &RedundancyState, cx: &App) -> AnyElement {
    if state.role == RedundancyRole::Standalone {
        return status_bar(Status::Off, t!("redundancy.tab.off"));
    }
    let (tone, link) = texts::link_text(state);
    let connected = state.link == LinkState::Connected;
    let is_backup = state.role == RedundancyRole::Backup;
    // What the link says already, and the rows under it, is not said again.
    let said_elsewhere =
        |lack: &NotReady| matches!(lack, NotReady::NoAddress | NotReady::NotPaired | NotReady::NotConnected);
    let mut said: Vec<Said> = match (is_backup, &state.peer) {
        (true, _) if state.phase.leads() => vec![(Tone::Good, t!("redundancy.status.in_control"))],
        (true, _) if state.lacks.iter().all(said_elsewhere) => {
            connected.then(|| (Tone::Good, t!("redundancy.status.ready"))).into_iter().collect()
        }
        (true, _) => {
            let lacks = state.lacks.iter().filter(|lack| !said_elsewhere(lack));
            lacks.map(|lack| (Tone::Warning, texts::not_ready(*lack))).collect()
        }
        (false, Some(peer)) if connected => texts::backup_text(state, peer),
        (false, _) => Vec::new(),
    };
    // The primary's "Connected to …" is the link's own line.
    said.retain(|(_, text_)| *text_ != link);
    let show = this.store.read(cx).show.as_ref().filter(|_| is_backup);
    let unheard =
        show.map(|show| unheard(&this.draft, &show.view, this.setup.main_limit(&this.draft, &show.view)));
    let line = |bus: String| (Tone::Warning, t!("redundancy.tab.no_output", name = bus));
    said.extend(unheard.into_iter().flatten().map(line));
    let limits = state.limits.as_ref().map(|limits| texts::limits_text(limits, &other(state), false));
    said.extend(limits.into_iter().flatten().map(|limit| (Tone::Plain, limit)));
    let worst = said.iter().map(|(tone, _)| *tone).fold(tone, |worst, tone| match (worst, tone) {
        (Tone::Warning, _) | (_, Tone::Warning) => Tone::Warning,
        (Tone::Good, _) | (_, Tone::Good) => Tone::Good,
        _ => Tone::Plain,
    });
    // A good word joins the link's line; the rest stand under it, warnings in their colour.
    let (good, rest): (Vec<Said>, Vec<Said>) = said.into_iter().partition(|(tone, _)| *tone == Tone::Good);
    let first = std::iter::once(link).chain(good.into_iter().map(|(_, text_)| text_)).collect::<Vec<_>>();
    let line = |(at, (tone, text_)): (usize, Said)| {
        let colour = if tone == Tone::Warning { color::FADE_SOFT } else { color::FG_2 };
        div().id(("redundancy-status", at)).text_color(rgb(colour)).child(text_)
    };
    let content = div()
        .flex()
        .flex_col()
        .gap(space(1.0))
        .child(div().child(first.join(" · ")))
        .children(rest.into_iter().enumerate().map(line));
    status_bar(status_of(worst), content)
}

/// The busses that are not heard on this computer: without a channel that the output has.
fn unheard(draft: &LocalSettings, view: &View, limit: Option<u16>) -> Vec<String> {
    let is_heard = |id: &str| {
        bus_channels(draft, id).any(|channel| limit.is_none_or(|limit| channel <= usize::from(limit)))
    };
    view.show.busses.iter().filter(|bus| !is_heard(&bus.id)).map(|bus| bus.name.clone()).collect()
}

fn status_of(tone: Tone) -> Status {
    match tone {
        Tone::Good => Status::Running,
        Tone::Plain => Status::Off,
        Tone::Warning => Status::Warning,
    }
}

fn lines(id: &'static str, said: impl IntoIterator<Item = Said>) -> AnyElement {
    let line = |(at, (tone, text_)): (usize, Said)| status_line((id, at), status_of(tone), text_);
    div()
        .flex()
        .flex_col()
        .gap(space(1.5))
        .pt(space(1.5))
        .children(said.into_iter().enumerate().map(line))
        .into_any_element()
}

fn mono(text_: impl Into<SharedString>) -> gpui_kit::Div {
    div().font_family(font::MONO).text_color(rgb(color::FG)).child(text_.into())
}

/// Where the backup finds this computer, and what lets it in.
fn primary_rows(
    this: &mut SettingsDialog,
    panel: &mut Panel,
    state: &RedundancyState,
    off: bool,
    window: &mut Window,
    cx: &mut Context<SettingsDialog>,
) {
    let applied = is_applied(this, state) && !off;
    if applied && !state.addresses.is_empty() {
        panel.row(t!("redundancy.tab.address"), t!("redundancy.tab.address_keywords"), || {
            div()
                .flex()
                .flex_wrap()
                .gap_x(space(5.0))
                .pt(space(1.5))
                .text(text::arbitrary(13.0))
                .children(state.addresses.iter().cloned().map(mono))
                .into_any_element()
        });
    }
    panel.row(t!("midi_tab.port"), t!("redundancy.tab.address_keywords"), || {
        let port = this.draft.redundancy.port;
        let input = &this.fields.redundancy.port;
        show_live(input, port.to_string(), window, cx);
        short_field_with(input, off, t!("midi_tab.port"), 1, Some(65535)).into_any_element()
    });
    if state.paired {
        paired_row(panel, state, RedundancyRole::Primary, off, cx);
        return;
    }
    panel.row_with(t!("redundancy.tab.code"), t!("redundancy.tab.code_keywords"), Some(Badge::Now), || {
        let shown = state.pairing_code.clone().filter(|_| applied);
        let is_shown = shown.is_some();
        let label = if is_shown { t!("redundancy.tab.hide_code") } else { t!("redundancy.tab.show_code") };
        let button = outline("redundancy-code", applied)
            .small(label)
            .on_click(cx.listener(move |this, _, _, cx| call(this, Call::ShowCode(!is_shown), cx)));
        let code = shown.map(|code| mono(code).text(text::XL).font_weight(FontWeight::SEMIBOLD));
        let line = div().flex().flex_wrap().items_center().gap(space(4.0)).children(code).child(button);
        with_hints(line.into_any_element(), pairing_note(state, applied, off))
    });
}

/// Why pairing failed, or cannot begin (nothing while redundancy is off).
fn pairing_note(state: &RedundancyState, applied: bool, off: bool) -> Option<AnyElement> {
    if off {
        return None;
    }
    if !applied {
        return Some(hint(t!("redundancy.tab.apply_first")).into_any_element());
    }
    let error = state.pairing_error.as_ref()?;
    Some(lines("redundancy-pairing-error", [(Tone::Warning, texts::pairing_error_text(error))]))
}

/// The other computer, once the two are paired.
fn paired_row(
    panel: &mut Panel,
    state: &RedundancyState,
    role: RedundancyRole,
    off: bool,
    cx: &mut Context<SettingsDialog>,
) {
    let label = match role {
        RedundancyRole::Backup => t!("redundancy.role.primary"),
        RedundancyRole::Primary | RedundancyRole::Standalone => t!("redundancy.role.backup"),
    };
    panel.row_with(label, t!("redundancy.tab.code_keywords"), Some(Badge::Now), || {
        let peer = state.peer.as_ref();
        let name = div().text(text::arbitrary(13.0)).font_weight(FontWeight::MEDIUM).child(other(state));
        let address = peer.and_then(|peer| peer.address.clone()).map(hint);
        let remove = destructive("redundancy-unpair", !off)
            .small(t!("remote_tab.remove"))
            .on_click(cx.listener(|this, _, window, cx| ask_unpair(this, window, cx)));
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(space(3.0))
            .child(name)
            .children(address)
            .child(remove)
            .into_any_element()
    });
}

/// Removing the other computer ends the redundancy at once: asked first.
fn ask_unpair(this: &mut SettingsDialog, window: &mut Window, cx: &mut Context<SettingsDialog>) {
    use crate::dialogs::question::{Answer, Ask, ask};
    let Some(host) = this.host.upgrade() else { return };
    let name = other(&this.store.read(cx).state.redundancy);
    let question = Ask {
        title: t!("redundancy.tab.unpair", name = name),
        text: t!("redundancy.tab.unpair_text"),
        answers: vec![Answer::focused(t!("common.cancel")), Answer::danger(t!("remote_tab.remove"))],
        escape: Some(0),
    };
    let store = this.store.clone();
    let answered = move |answer, _: &mut Window, cx: &mut App| {
        if answer == 1 {
            store.read(cx).send(|reply| Request::Redundancy(Call::Unpair, reply), cx);
        }
    };
    ask(&host, question, answered, window, cx);
}

/// Where the primary is, what the backup does without it, and where the show's files are here.
fn backup_rows(
    this: &mut SettingsDialog,
    panel: &mut Panel,
    state: &RedundancyState,
    off: bool,
    window: &mut Window,
    cx: &mut Context<SettingsDialog>,
) {
    let applied = is_applied(this, state) && !off;
    let draft = this.draft.redundancy.clone();
    panel.row(t!("redundancy.tab.primary_address"), t!("redundancy.tab.address_keywords"), || {
        let fields = &this.fields.redundancy;
        show_live(&fields.address, draft.address.clone().unwrap_or_default(), window, cx);
        show_live(&fields.address_port, draft.address_port.to_string(), window, cx);
        let label = SharedString::from(t!("redundancy.tab.primary_address"));
        let address = div().w(space(44.0)).child(text_input(&fields.address, off).aria_label(label));
        let port = short_field_with(&fields.address_port, off, t!("midi_tab.port"), 1, Some(65535));
        let searching = fields.searching;
        let label = if searching { t!("redundancy.tab.stop_search") } else { t!("redundancy.tab.search") };
        let button = outline("redundancy-search", !off)
            .labelled(label)
            .on_click(cx.listener(move |this, _, _, cx| search(this, !searching, cx)));
        let line = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(space(2.0))
            .child(address)
            .child(hint(t!("midi_tab.port")))
            .child(port)
            .child(button);
        let found = (searching && !off).then(|| found_list(&state.found, cx));
        with_hints(line.into_any_element(), found)
    });
    if state.paired {
        paired_row(panel, state, RedundancyRole::Backup, off, cx);
    } else {
        panel.row_with(
            t!("redundancy.tab.code"),
            t!("redundancy.tab.code_keywords"),
            Some(Badge::Now),
            || {
                let input = this.fields.redundancy.code.clone();
                let label = SharedString::from(t!("redundancy.tab.code"));
                let typed = !input.read(cx).value().trim().is_empty();
                let button = primary("redundancy-pair")
                    .labelled(t!("redundancy.tab.pair"))
                    .map(|button| gpui_kit::component::Disableable::disabled(button, !(applied && typed)))
                    .on_click(cx.listener(|this, _, _, cx| pair(this, cx)));
                let line = div()
                    .flex()
                    .items_center()
                    .gap(space(2.0))
                    .child(div().w(space(36.0)).child(text_input(&input, !applied).aria_label(label)))
                    .child(button);
                with_hints(line.into_any_element(), pairing_note(state, applied, off))
            },
        );
    }
    if let Some(media) = state.media.as_ref().filter(|media| media.folder.is_some()) {
        panel.row(t!("redundancy.tab.media"), t!("redundancy.tab.media_keywords"), || {
            let folder = media.folder.as_ref().map(|folder| folder.display().to_string()).unwrap_or_default();
            let folder = div().pt(space(1.5)).text(text::arbitrary(13.0)).break_all().child(folder);
            let said = texts::media_text(media).map(|said| lines("redundancy-media", [said]));
            with_hints(folder.into_any_element(), said)
        });
    }
    panel.group(Some(t!("redundancy.tab.takeover")));
    panel.row(t!("redundancy.tab.on_failure"), t!("redundancy.tab.takeover_keywords"), || {
        let weak = cx.weak_entity();
        let items = [
            (TakeoverMode::Manual, t!("redundancy.tab.manual")),
            (TakeoverMode::Ask, t!("redundancy.tab.ask")),
            (TakeoverMode::Automatic, t!("redundancy.tab.automatic")),
        ];
        let items = items.map(|(value, label)| Toggle { value, label: label.into() }).into();
        let set = move |mode, _: &mut Window, cx: &mut App| {
            let _ = weak.update(cx, |this, cx| {
                this.draft.redundancy.takeover = mode;
                cx.notify();
            });
        };
        let look = ToggleLook { disabled: off, ..ToggleLook::default() };
        let toggle =
            toggle_group_with("redundancy-takeover", items, Some(draft.takeover), look, set, window, cx)
                .aria_label(SharedString::from(t!("redundancy.tab.on_failure")));
        div().flex().child(toggle).into_any_element()
    });
}

/// The primaries that answer the search; choosing one puts it into the draft.
fn found_list(found: &[Found], cx: &mut Context<SettingsDialog>) -> AnyElement {
    if found.is_empty() {
        return hint(t!("redundancy.tab.searching")).into_any_element();
    }
    let row = |(at, found): (usize, &Found)| {
        let (address, port) = (found.address.to_string(), found.port);
        let chosen = address.clone();
        let choose = outline(("redundancy-found", at), true)
            .small(t!("redundancy.tab.choose"))
            .accessibility_label(format!("{} {address}", found.name))
            .on_click(cx.listener(move |this, _, window, cx| {
                let settings = &mut this.draft.redundancy;
                (settings.address, settings.address_port) = (Some(chosen.clone()), port);
                // Shown at once, though a field has the focus, which keeps what is typed in it otherwise.
                let fields = &this.fields.redundancy;
                let shown = [(&fields.address, chosen.clone()), (&fields.address_port, port.to_string())];
                for (input, text_) in shown {
                    input.update(cx, |input, cx| input.set_value(text_, window, cx));
                }
                search(this, false, cx);
            }));
        // Only of one that does not fit is the version of interest.
        let version = (found.version != env!("CARGO_PKG_VERSION"))
            .then(|| texts::other_version(&found.version))
            .map(|text_| div().text(text::XS).text_color(rgb(color::FADE_SOFT)).child(text_));
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(space(3.0))
            .child(div().font_weight(FontWeight::MEDIUM).child(found.name.clone()))
            .child(mono(address).text(text::XS))
            .children(version)
            .child(choose)
    };
    div()
        .flex()
        .flex_col()
        .gap(space(1.5))
        .text(text::arbitrary(13.0))
        .children(found.iter().enumerate().map(row).collect::<Vec<_>>())
        .into_any_element()
}

/// The pilot tone: where it goes out while this computer is in control, and where the other one's comes in.
fn tone_rows(
    this: &mut SettingsDialog,
    panel: &mut Panel,
    state: &RedundancyState,
    off: bool,
    window: &mut Window,
    cx: &mut Context<SettingsDialog>,
) {
    let tone = this.draft.redundancy.tone.clone();
    let pilot = state.pilot.as_ref().filter(|_| tone.on);
    let keywords = || t!("redundancy.tab.tone_keywords");
    panel.group(Some(t!("redundancy.tab.tone")));
    panel.row(t!("redundancy.tab.tone"), keywords(), || {
        let label = t!("redundancy.tab.tone_on");
        let write = |draft: &mut LocalSettings, on| draft.redundancy.tone.on = on;
        draft_switch_with("redundancy-tone", tone.on, off, label, write, window, cx)
    });
    if !tone.on {
        return;
    }
    let limit = {
        let show = this.store.read(cx).show.as_ref();
        show.and_then(|show| this.setup.main_limit(&this.draft, &show.view)).map(usize::from)
    };
    panel.row(t!("redundancy.tab.output"), keywords(), || {
        let choices = channel_choices(limit, tone.channel);
        let name = t!("redundancy.tab.output");
        let output = draft_select(
            "redundancy-output",
            choices,
            &tone.channel,
            off,
            name,
            |this, channel, _| this.draft.redundancy.tone.channel = channel,
            cx,
        );
        let mut said: Vec<Said> = pilot
            .filter(|pilot| pilot.sends != Sends::Off(jq_backend::redundancy::Silence::NoChannelSet))
            .map(|pilot| {
                let (tone, text_) = texts::sends_text(pilot.sends);
                (
                    tone,
                    if pilot.sends == Sends::On {
                        format!("{text_} · {:.0} Hz", jq_backend::redundancy::PILOT_TONE)
                    } else {
                        text_
                    },
                )
            })
            .into_iter()
            .collect();
        said.extend(pilot.iter().flat_map(|pilot| {
            pilot.crossed.iter().map(|crossed| (Tone::Warning, texts::crossed_text(crossed)))
        }));
        with_hints(output, (!said.is_empty()).then(|| lines("redundancy-sends", said)))
    });
    panel.row(t!("redundancy.tab.level"), keywords(), || {
        let slider = this.fields.redundancy.level.clone();
        let disabled = off || tone.channel.is_none();
        level_line(&slider, t!("redundancy.tab.level"), tone.level_db, disabled, window, cx)
    });
    panel.row(t!("redundancy.tab.input"), keywords(), || {
        let input = tone_input(this, &tone, off, cx);
        let name = other(state);
        let listens = pilot.and_then(|pilot| pilot.listens.as_ref()).filter(|_| tone.input.is_some());
        let said = listens.map(|listens| {
            let (tone, mut text_) = texts::hears_text(listens.hears, &name);
            if let Some(level) = listens.level_db {
                text_ = format!("{text_} · {level} dBFS");
            }
            let input = texts::input_problem(&listens.input).map(|text_| (Tone::Warning, text_));
            lines("redundancy-hears", [Some((tone, text_)), input].into_iter().flatten())
        });
        with_hints(input, said)
    });
}

/// The selects of the input the other computer's tone comes in on: host where there are several, device, channel.
fn tone_input(
    this: &SettingsDialog,
    tone: &PilotTone,
    off: bool,
    cx: &mut Context<SettingsDialog>,
) -> AnyElement {
    let lists: &InputLists = this.fields.inputs.lists();
    let set = tone.input.as_ref();
    let host = this.fields.redundancy.host(tone);
    let shown_host = lists.name_of(host).map(str::to_owned);
    let listed = lists.devices(host);
    let loading = lists.is_loading(host);
    let view = this.store.read(cx).show.as_ref().map(|show| &show.view);
    let driver = view.and_then(|view| asio_output(&this.draft, view));
    let offered = usable(listed.unwrap_or_default(), shown_host.as_deref(), driver.as_deref());
    let mut devices = vec![Choice::new(None, t!("redundancy.tab.no_input"))];
    devices.extend(offered.iter().map(|info| Choice::new(Some(info.id.clone()), device_name(&info.name))));
    let device = set.and_then(|input| input.device.clone());
    let own = device.as_ref().map(|device| match listed {
        Some(listed) => match listed.iter().find(|info| info.id == *device) {
            Some(info) => device_name(&info.name),
            None => {
                let names = view.map(|view| known_name(&view.settings.input_names, device));
                t!("device.not_found", name = names.unwrap_or_else(|| device.clone()))
            }
        },
        None => device.clone(),
    });
    let stored = device.clone().map(Some);
    let devices = with_missing(devices, stored.as_ref(), own.unwrap_or_default());
    let count =
        listed.and_then(|listed| listed.iter().find(|info| Some(&info.id) == device.as_ref())?.channels);
    let (weak, host_name) = (cx.weak_entity(), shown_host.clone());
    let channel = set.map_or(1, |input| input.channel);
    let source = select(
        "redundancy-input",
        devices,
        &device,
        off || loading,
        t!("redundancy.tab.input"),
        move |device: Option<String>, _, cx| {
            let host = host_name.clone();
            let _ = weak.update(cx, |this, cx| {
                this.fields.redundancy.host.clone_from(&host);
                this.draft.redundancy.tone.input =
                    device.map(|device| ToneInput { host, device: Some(device), channel });
                cx.notify();
            });
        },
    );
    let hosts = shown_host.filter(|_| lists.hosts.len() > 1).map(|host| {
        let hosts = lists.hosts.iter().map(|host| Choice::new(host.clone(), host.clone())).collect();
        let hosts = with_missing(hosts, Some(&host), t!("device.not_available", name = host));
        let weak = cx.weak_entity();
        let name = t!("device.host");
        let select = select("redundancy-host", hosts, &host, off || loading, name, move |host, _, cx| {
            let _ = weak.update(cx, |this, cx| {
                this.fields.redundancy.host = Some(host);
                this.draft.redundancy.tone.input = None;
                cx.notify();
            });
        });
        div().flex_none().w(space(32.0)).child(select)
    });
    let channel = set.map(|input| {
        let choices = input_channels(input.channel, count);
        let weak = cx.weak_entity();
        let name = t!("redundancy.tab.input_channel");
        let select =
            select("redundancy-channel", choices, &input.channel, off, name, move |channel, _, cx| {
                let _ = weak.update(cx, |this, cx| {
                    if let Some(input) = &mut this.draft.redundancy.tone.input {
                        input.channel = channel;
                    }
                    cx.notify();
                });
            });
        div().flex_none().w(space(32.0)).child(select)
    });
    div()
        .flex()
        .flex_wrap()
        .gap(space(2.0))
        .children(hosts)
        .child(div().flex_1().min_w(space(48.0)).child(source))
        .children(channel)
        .into_any_element()
}

/// Whether the tab has a problem to show in the tab list.
pub fn has_problem(state: &RedundancyState) -> bool {
    let link = match state.link {
        LinkState::NotListening(_)
        | LinkState::Refused(_)
        | LinkState::Unreachable(_)
        | LinkState::Lost(_) => true,
        LinkState::Off | LinkState::Listening | LinkState::Connecting | LinkState::Connected => false,
    };
    let tone = state
        .pilot
        .as_ref()
        .is_some_and(|pilot| !pilot.crossed.is_empty() || !texts::tone_warnings(pilot, "").is_empty());
    link || tone
}
