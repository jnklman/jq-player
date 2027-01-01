//! The rows of the running cues: a playing cue, a playlist between two items, a cue whose effects ring on, a cue in its
//! pre-wait and a cue a chain starts next, with their buttons and meters. Every button is fire-and-forget through the
//! store. What a row shows is worked out apart from drawing it ([`badges`], [`bar_fill`], [`speed_label`]), so it can
//! be tested without a window.

use crate::widgets::{Button, layered};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, ClickEvent, Div, ElementId, Entity, FontWeight, Hsla, Pixels, Role, SharedString,
    Stateful, TestSupportExt, Window, div, px, relative, rgb,
};
use jq_core::{Action, CueName};
use jq_show::{Cue, CueId, CueKind};

use crate::assets::Icon;
use crate::control::pan_label;
use crate::cue::{cue_label, cue_name, loop_label, pass_label, rate_label, transpose_label, vamp_spans};
use crate::format;
use crate::i18n::t;
use crate::model::{Active, FadeOut, Following, Gap, RunState, ShowModel, Tail, Waiting};
use crate::panels::board::page_name;
use crate::panels::cues::status::{goes_on, is_dry, is_endless};
use crate::store::Store;
use crate::theme::{StyleExt, alpha, color, radius, space, text};
use crate::timecode::address_now;
use crate::widgets::{
    Part, Tip, TipExt, clear_outline, clear_outline_content, fill_bar, grouped, icon, number_badge,
    timed_badge,
};

/// The columns beside a running cue's bars and the gap to them, the same for the progress and for the level and pan under
/// it, so that the bars line up. The columns fit the widest usual times ("59.9 s", "−" and "59.9 s"), which else push
/// the progress in.
const BAR_LEFT: Pixels = px(52.0);
const BAR_RIGHT: Pixels = px(56.0);
const BAR_GAP: Pixels = px(10.0);

/// The room number, title and badge of a cue that rings on need beside its buttons, else these go under them.
const TAIL_HEAD: Pixels = px(230.0);

/// What the rows read: the show (cues, settings), the state they are of and the store to send actions to.
pub struct Rows<'a> {
    pub show: Option<&'a ShowModel>,
    pub state: &'a RunState,
    pub store: &'a Entity<Store>,
    /// This computer is in control; else the buttons are disabled.
    pub operated: bool,
}

/// A badge as a row shows it: text, an optional time after it in the monospaced font, colour.
#[derive(Clone, Debug, PartialEq)]
pub struct BadgeLook {
    pub text: String,
    pub time: Option<String>,
    pub color: u32,
}

impl BadgeLook {
    fn new(text: String, color: u32) -> Self {
        Self { text, time: None, color }
    }

    fn timed(text: String, time: f64, color: u32) -> Self {
        Self { text, time: Some(format::time(Some(time))), color }
    }

    fn draw(self, id: impl Into<ElementId>) -> Stateful<Div> {
        match self.time {
            Some(time) => timed_badge(id, self.text, time, self.color),
            None => number_badge(id, self.text, self.color),
        }
    }
}

/// What the fade button of a running cue does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FadeButton {
    Fade,
    /// The cue fades out to a stop: break that off.
    Keep,
}

impl FadeButton {
    fn of(active: &Active) -> Self {
        // A playlist fading to its next item can still be faded out.
        if active.fading_out == Some(FadeOut::Stop) { Self::Keep } else { Self::Fade }
    }
}

/// Rate in whole percent and transposition in tenths as a cue plays now ("80 % · +3 st"); `None` at the original
/// speed and pitch.
pub fn speed_label(active: &Active) -> Option<String> {
    let rate = f64::from(active.rate).round();
    let transpose = (f64::from(active.transpose) * 10.0).round() / 10.0;
    let mut parts = Vec::new();
    if rate != 100.0 {
        parts.push(rate_label(rate));
    }
    if transpose != 0.0 {
        parts.push(transpose_label(transpose));
    }
    (!parts.is_empty()).then(|| parts.join(" · "))
}

/// The badges after a running cue's title: a live input that is not heard, playlist item, loop (or the silence before
/// the next pass), speed, loading, fading out to a stop (or to the next item), paused.
pub fn badges(active: &Active, cue: Option<&Cue>) -> Vec<BadgeLook> {
    let mut badges = Vec::new();
    if is_dry(active) {
        badges.push(BadgeLook::new(t!("status.no_signal"), color::STOP_SOFT));
    }
    if let Some(item) = active.item {
        let text = t!("active.item", index = item.index + 1, count = item.count);
        badges.push(BadgeLook::new(text, color::PRIMARY));
    }
    match (active.loop_gap, active.pass) {
        (Some(gap), Some(pass)) => {
            let text = t!("active.loop_gap", pass = pass.pass + 1);
            badges.push(BadgeLook::timed(text, gap.remaining, color::MUTED_FOREGROUND));
        }
        (_, Some(pass)) => {
            let tint = if active.looping { color::VAMP_SOFT } else { color::MUTED_FOREGROUND };
            badges.push(BadgeLook::new(pass_label(&pass), tint));
        }
        (_, None) if active.looping => {
            let text = cue.map_or_else(|| t!("status.loop"), loop_label);
            badges.push(BadgeLook::new(text, color::VAMP_SOFT));
        }
        _ => {}
    }
    if let Some(speed) = speed_label(active) {
        badges.push(BadgeLook::new(speed, color::FADE));
    }
    if active.loading {
        badges.push(BadgeLook::new(t!("status.loading"), color::MUTED_FOREGROUND));
    }
    if let Some(fade) = active.fading_out {
        let text = match fade {
            FadeOut::Stop => t!("status.fading_out"),
            FadeOut::NextItem => t!("status.next_item"),
        };
        badges.push(match active.remaining {
            Some(remaining) => BadgeLook::timed(text, remaining, color::FADE),
            None => BadgeLook::new(text, color::FADE),
        });
    }
    if active.paused {
        badges.push(BadgeLook::new(t!("status.paused"), color::PAUSE_SOFT));
    }
    badges
}

/// The badge of what rings on: that it does, paused, or fading out with the time left.
pub fn tail_badge(tail: &Tail) -> BadgeLook {
    match tail.fading_out {
        _ if tail.paused => BadgeLook::new(t!("active.ringing_paused"), color::PAUSE_SOFT),
        Some(left) => BadgeLook::timed(t!("status.fading_out"), left, color::FADE),
        None => BadgeLook::new(t!("active.ringing"), color::VAMP_SOFT),
    }
}

/// The progress bar's fill: paused, fading out to a stop, in the silence between two loop passes, looping or endless,
/// near its end, else playing.
pub fn bar_fill(active: &Active, warn: bool) -> Hsla {
    if active.paused {
        rgb(color::PAUSE).into()
    } else if active.fading_out.is_some() {
        rgb(color::FADE).into()
    } else if active.loop_gap.is_some() {
        alpha(color::VAMP_SOFT, 0.5)
    } else if goes_on(active) {
        rgb(color::VAMP).into()
    } else if warn {
        rgb(color::FADE).into()
    } else {
        rgb(color::PROGRESS).into()
    }
}

/// The pan as the meter shows it: rounded to whole percent, within −1 … +1.
pub fn shown_pan(pan: f64) -> f64 {
    (pan.clamp(-1.0, 1.0) * 100.0).round() / 100.0
}

/// A click that sends `action`.
fn send(
    store: &Entity<Store>,
    action: Action,
) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static + use<> {
    let store = store.clone();
    move |_, _, cx| store.read(cx).act(action)
}

/// A row's frame, a `line` under it, keyed by its cue.
fn row(kind: &'static str, cue: CueId) -> Stateful<Div> {
    div()
        .id(ElementId::NamedChild(ElementId::Uuid(cue.0).into(), kind.into()))
        .flex()
        .flex_none()
        .items_center()
        .gap(space(2.5))
        .border_b_1()
        .border_color(rgb(color::LINE))
}

/// The cue's title, taking the room left and cut off at its end.
fn title_cell(title: &str) -> Div {
    div().min_w_0().flex_1().truncate().child(title.to_owned())
}

impl Rows<'_> {
    fn cue(&self, id: CueId) -> Option<&Cue> {
        self.show.and_then(|show| show.cue(id))
    }

    /// How texts name a cue (its number, without one its title) and its title (empty if it is gone).
    fn names(&self, id: CueId) -> (String, String) {
        self.cue(id).map_or_else(Default::default, |cue| (cue_label(cue), cue.title.clone()))
    }

    /// The cue's number, monospaced and semibold; of a cue of the soundboard or of a trigger, which has none, an icon
    /// with where it belongs in its tooltip.
    fn number_cell(&self, id: CueId, tint: u32) -> AnyElement {
        let place = self.show.and_then(|show| {
            if let Some(place) = show.view.show.own_place(id) {
                let of = cue_name(&CueName::of(&show.view.show, place.of));
                return Some(("from-trigger", Icon::Waveform, t!("triggers.of", cue = of)));
            }
            let on = show.board_page(id)?;
            let at = show.pages().iter().position(|page| page.id == on.id)?;
            Some(("from-board", Icon::SquaresFour, t!("board.page_of", page = page_name(on, at))))
        });
        match place {
            Some((name, sign, place)) => div()
                .id(name)
                .role(Role::Image)
                .aria_label(place.clone())
                .flex()
                .flex_none()
                .text_color(rgb(tint))
                .child(icon(sign, px(16.0)))
                .with_tip(Tip::new(place))
                .test_support()
                .into_any_element(),
            None => div()
                .flex_none()
                .mono()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(tint))
                .children(self.cue(id).map(|cue| cue.number.clone()))
                .into_any_element(),
        }
    }

    /// Fade (only with `fade`), pause or resume and stop of one running cue.
    fn cue_buttons(
        &self,
        cue: CueId,
        number: &str,
        paused: bool,
        fade: Option<FadeButton>,
    ) -> Vec<AnyElement> {
        let small = |id: &'static str, foreground: u32, border: u32| {
            clear_outline(id, foreground, border, self.operated)
                .px(space(3.0))
                .font_weight(FontWeight::SEMIBOLD)
        };
        let mut buttons = Vec::new();
        // One button (one id, so it keeps the focus) that turns the fade back while it runs.
        let fade = fade.map(|fade| match fade {
            FadeButton::Fade => small("fade", color::FADE, color::FADE_LINE)
                .accessibility_label(t!("active.fade_cue", number = number))
                .child(clear_outline_content().child(t!("type.fade")))
                .on_click(send(self.store, Action::FadeCue(cue))),
            FadeButton::Keep => {
                let keep = send(self.store, Action::KeepCue(cue));
                small("fade", color::GO, color::GO_BG)
                    .accessibility_label(t!("active.keep_cue", number = number))
                    .child(clear_outline_content().child(t!("active.keep")))
                    .with_tip(Tip::new(t!("active.keep_tip")))
                    .on_click(move |e: &ClickEvent, window: &mut Window, cx: &mut App| {
                        // The second press of a double click on "Fade" is no change of mind.
                        if e.click_count() < 2 {
                            keep(e, window, cx);
                        }
                    })
            }
        });
        buttons.extend(fade.map(IntoElement::into_any_element));
        let (pause_name, pause_label) = if paused {
            (t!("active.resume_cue", number = number), t!("active.resume"))
        } else {
            (t!("active.pause_cue", number = number), t!("control.pause"))
        };
        buttons.push(
            small("pause", color::PAUSE_SOFT, color::PAUSE_LINE)
                .min_w(space(17.0))
                .accessibility_label(pause_name)
                .child(clear_outline_content().child(pause_label))
                .on_click(send(self.store, Action::TogglePauseCue(cue)))
                .into_any_element(),
        );
        buttons.push(
            small("stop", color::STOP_SOFT, color::STOP_LINE)
                .accessibility_label(t!("active.stop_cue", number = number))
                .child(clear_outline_content().child(t!("type.stop")))
                .on_click(send(self.store, Action::StopCue(cue)))
                .into_any_element(),
        );
        buttons
    }

    /// Goes on to a playlist's next item; stays, disabled, while none can follow.
    fn next_item(&self, cue: CueId, number: &str, enabled: bool) -> Button {
        clear_outline("next-item", color::FG_2, color::INPUT, enabled && self.operated)
            .px(space(2.0))
            .accessibility_label(t!("active.next_item_label", number = number))
            .child(clear_outline_content().child(icon(Icon::SkipForward, px(14.0))).child(t!("active.next")))
            .with_tip(Tip::new(t!("action.next_item")))
            .on_click(send(self.store, Action::NextItem(cue)))
    }

    /// The address of a cue that sends timecode, green while it is this one that goes out.
    fn timecode(&self, active: &Active) -> Option<impl IntoElement> {
        let (timecode, show) = (active.timecode.as_ref()?, self.show?);
        let (colour, tip) = if timecode.sends {
            (color::GO, t!("timecode.sends"))
        } else {
            (color::MUTED_FOREGROUND, t!("timecode.waits"))
        };
        let look = BadgeLook { text: "TC".into(), time: Some(address_now(timecode, show)), color: colour };
        Some(look.draw("timecode").with_tip(Tip::new(tip)).test_support())
    }

    /// A playing cue: times and progress, level and pan as they play now, rehearsal jumps and its
    /// buttons.
    pub fn running(&self, active: &Active) -> Stateful<Div> {
        let id = active.cue;
        let cue = self.cue(id);
        let (number, title) = self.names(id);
        let settings = self.show.map(|show| &show.view.settings);
        let warn = active.fading_out.is_some()
            || format::near_end(active.remaining, settings.map_or(10.0, |settings| settings.end_warning));
        // Until it is stopped, a live cue has no position to jump from, also while it fades out and has a time left; nor is
        // there anything to go to in a timecode cue.
        let jumps_in = !is_endless(active)
            && !active.silent
            && !cue.is_some_and(|cue| matches!(&cue.kind, CueKind::Live(live) if live.length().is_none()));
        let (elapsed, remaining) = format::running(active.elapsed, active.remaining);
        let spans = match (cue, self.show) {
            (Some(cue), Some(show)) => vamp_spans(cue, show.info(id)),
            _ => Vec::new(),
        };
        let limits = self.show.map(|show| show.view.show.level_limits).unwrap_or_default();
        let pan = shown_pan(active.pan.into());

        let head = div()
            .flex()
            .items_center()
            .gap(space(2.5))
            .child(self.number_cell(id, color::PRIMARY))
            .child(title_cell(&title).font_weight(FontWeight::SEMIBOLD))
            .children(badges(active, cue).into_iter().enumerate().map(|(i, look)| look.draw(("badge", i))))
            .children(self.timecode(active));

        let time = text::scaled(13.0);
        let times = div()
            .flex()
            .items_center()
            .gap(BAR_GAP)
            .child(div().flex_none().min_w(BAR_LEFT).mono().text(time).child(elapsed))
            .child(
                fill_bar(
                    px(6.0),
                    radius::FULL,
                    std::iter::once(Part::fill(self.state.active_progress(active), bar_fill(active, warn)))
                        .chain(spans.into_iter().map(Part::vamp)),
                )
                .flex_1(),
            )
            .child(
                div()
                    .id("remaining")
                    .flex_none()
                    .min_w(BAR_RIGHT)
                    .flex()
                    .justify_end()
                    .mono()
                    .text(time)
                    .when(warn, |this| this.font_weight(FontWeight::SEMIBOLD).text_color(rgb(color::FADE)))
                    .when(!warn, |this| this.text_color(rgb(color::MUTED_FOREGROUND)))
                    .child(format!("\u{2212}{remaining}"))
                    .test_support(),
            );

        let small = text::scaled(11.0);
        let level_db = f64::from(active.level_db);
        let meters = div()
            .flex()
            .items_center()
            .gap(BAR_GAP)
            .child(
                div()
                    .flex_none()
                    .w(BAR_LEFT)
                    .text(small)
                    .text_color(rgb(color::MUTED_FOREGROUND))
                    .child(format::db(Some(level_db))),
            )
            .child(
                fill_bar(
                    space(1.0),
                    radius::SM,
                    [Part::standing(format::meter(Some(level_db), limits), rgb(color::GO))],
                )
                .flex_1()
                .min_w_0(),
            )
            .child(pan_meter(pan, t!("active.pan_label", number = number.as_str())))
            .child(
                div()
                    .flex_none()
                    .w(BAR_RIGHT)
                    .flex()
                    .justify_end()
                    .text(small)
                    .text_color(rgb(color::MUTED_FOREGROUND))
                    .child(pan_label(pan)),
            );

        let secs = |value: f64| format::number(value, None);
        let (back, forward, to_end) = settings.map_or_else(
            || (secs(10.0), secs(10.0), secs(10.0)),
            |settings| (secs(settings.jump_back), secs(settings.jump_forward), secs(settings.jump_end)),
        );
        let jump = |id: &'static str, at: usize, text: String, name: String, tip: String, action: Action| {
            grouped(clear_outline(id, color::FG_2, color::INPUT, self.operated).px(space(2.0)), at, 3)
                .accessibility_label(name)
                .child(clear_outline_content().child(text))
                .with_tip(Tip::new(tip))
                .on_click(send(self.store, action))
        };
        // In a layer, so that each button's focus ring is drawn above its neighbours.
        let jumps = layered(
            div()
                .id("jump")
                .role(Role::Group)
                .aria_label(t!("active.jump_group"))
                .flex()
                .child(jump(
                    "jump-back",
                    0,
                    format!("\u{2212}{back}"),
                    t!("active.jump_back_label", number = number.as_str(), secs = back.as_str()),
                    t!("active.jump_back_tip", secs = back.as_str()),
                    Action::JumpBack(id),
                ))
                .child(jump(
                    "jump-forward",
                    1,
                    format!("+{forward}"),
                    t!("active.jump_forward_label", number = number.as_str(), secs = forward.as_str()),
                    t!("active.jump_forward_tip", secs = forward.as_str()),
                    Action::JumpForward(id),
                ))
                .child(jump(
                    "jump-end",
                    2,
                    t!("active.end"),
                    t!("active.jump_end_label", number = number.as_str(), secs = to_end.as_str()),
                    t!("active.jump_end_tip", secs = to_end.as_str()),
                    Action::JumpEnd(id),
                )),
        );
        let actions = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(space(1.5))
            .when(jumps_in, |this| this.child(jumps))
            .when(active.item.is_some(), |this| this.child(self.next_item(id, &number, active.has_next)))
            .child(div().flex_1())
            // Together: in a narrow panel all three go below, not only the last.
            .child(div().flex().gap(space(1.5)).children(self.cue_buttons(
                id,
                &number,
                active.paused,
                Some(FadeButton::of(active)),
            )));

        row("running", id)
            .flex_col()
            .items_stretch()
            .gap(space(2.0))
            .px(space(4.0))
            .py(space(3.0))
            .when(active.paused, |this| this.bg(rgb(color::ROW_PAUSED)))
            .when(!active.paused && goes_on(active), |this| this.bg(rgb(color::ROW_VAMP)))
            .child(head)
            .child(times)
            // (Nothing is heard of a timecode cue.)
            .when(!active.silent, |this| this.child(meters))
            .child(actions)
    }

    /// A playlist between two items: nothing plays, but it still runs until the next item.
    pub fn gap(&self, gap: &Gap) -> Stateful<Div> {
        let (number, title) = self.names(gap.cue);
        let item = t!("active.item", index = gap.next.index + 1, count = gap.next.count);
        let left = if gap.paused {
            BadgeLook::timed(t!("active.gap_paused"), gap.remaining, color::PAUSE_SOFT)
        } else {
            BadgeLook::timed(t!("active.gap_left"), gap.remaining, color::MUTED_FOREGROUND)
        };
        row("gap", gap.cue)
            .px(space(4.0))
            .py(space(3.0))
            .when(gap.paused, |this| this.bg(rgb(color::ROW_PAUSED)))
            .child(self.number_cell(gap.cue, color::PRIMARY))
            .child(title_cell(&title).font_weight(FontWeight::SEMIBOLD))
            .child(number_badge("item", item, color::PRIMARY))
            .child(left.draw("left"))
            .child(self.next_item(gap.cue, &number, true))
            .children(self.cue_buttons(gap.cue, &number, gap.paused, None))
    }

    /// A cue whose sound is over while its effects ring on, for as long as they are heard. `nested` under the cue where it
    /// runs again: its buttons are for both, so there are none here, nor while it is in its pre-wait.
    pub fn tail(&self, tail: &Tail, nested: bool) -> Stateful<Div> {
        let (number, title) = self.names(tail.cue);
        let fade = if tail.fading_out.is_some() { FadeButton::Keep } else { FadeButton::Fade };
        let shared = nested || self.state.waiting(tail.cue).is_some();
        let buttons = (!shared).then(|| {
            let buttons = self.cue_buttons(tail.cue, &number, tail.paused, Some(fade));
            div().ml_auto().flex().flex_none().gap(space(2.5)).children(buttons)
        });
        let head = div()
            .flex()
            .flex_1()
            .min_w(TAIL_HEAD)
            .items_center()
            .gap(space(2.5))
            .child(self.number_cell(tail.cue, color::VAMP_SOFT))
            .child(title_cell(&title).font_weight(FontWeight::SEMIBOLD))
            .child(tail_badge(tail).draw("state"));
        // In a narrow panel the buttons go under the title, so that it stays to be read.
        row("tail", tail.cue)
            .flex_wrap()
            .py(space(2.0))
            .pr(space(4.0))
            .pl(space(if nested { 8.0 } else { 4.0 }))
            .bg(rgb(if tail.paused { color::ROW_PAUSED } else { color::ROW_VAMP }))
            .child(head)
            .children(buttons)
    }

    /// A cue counting down its pre-wait; `nested` under the running cue of its chain.
    pub fn pre_wait(&self, wait: &Waiting, nested: bool) -> Stateful<Div> {
        let (number, title) = self.names(wait.cue);
        let left = if wait.paused {
            BadgeLook::timed(t!("active.pre_wait_paused"), wait.remaining, color::PAUSE_SOFT)
        } else {
            BadgeLook::timed(t!("active.pre_wait_left"), wait.remaining, color::PRIMARY)
        };
        row("pre-wait", wait.cue)
            .py(space(2.0))
            .pr(space(4.0))
            .pl(space(if nested { 8.0 } else { 4.0 }))
            .when(wait.paused, |this| this.bg(rgb(color::ROW_PAUSED)))
            .child(self.number_cell(wait.cue, color::PRIMARY))
            .child(title_cell(&title).font_weight(FontWeight::SEMIBOLD))
            .child(left.draw("left"))
            .children(self.cue_buttons(wait.cue, &number, wait.paused, None))
    }

    /// A cue a chain starts next, dimmed, with the time until then; its button breaks the chain off here.
    pub fn follow(&self, follow: &Following) -> Stateful<Div> {
        let (number, title) = self.names(follow.cue);
        let after = self.cue(follow.after).map(cue_label);
        let tint = if follow.paused { color::PAUSE_SOFT } else { color::MUTED_FOREGROUND };
        let state = if follow.paused { t!("active.paused_lower") } else { t!("active.follows") };
        let look = match follow.remaining {
            Some(remaining) => BadgeLook::timed(format!("{state} {}", t!("active.in")), remaining, tint),
            None => BadgeLook::new(state, tint),
        };
        let halt = clear_outline("halt", color::FG_2, color::INPUT, self.operated)
            .px(space(2.0))
            .accessibility_label(t!("active.halt_label", number = number.as_str()))
            .child(clear_outline_content().child(t!("active.halt")))
            .with_tip(Tip::new(t!(
                "active.halt_tip",
                number = number.as_str(),
                after = after.as_deref().unwrap_or_default()
            )))
            .on_click(send(self.store, Action::CancelFollow(follow.after)));
        row("follow", follow.cue)
            .py(space(2.0))
            .pr(space(4.0))
            .pl(space(8.0))
            .opacity(0.7)
            .child(self.number_cell(follow.cue, color::MUTED_FOREGROUND))
            .child(title_cell(&title).text_color(rgb(color::FG_2)))
            .child(
                div()
                    .flex_none()
                    .text(text::XS)
                    .text_color(rgb(color::MUTED_FOREGROUND))
                    .child(t!("active.after", number = after.as_deref().unwrap_or("–"))),
            )
            .child(look.draw("state"))
            .child(halt)
    }
}

/// The pan from the middle out, as it plays now: a 4 px track in `line` with the share from the middle in `fade`, a
/// tick at the middle and a thumb at the pan, both a little taller than the track.
fn pan_meter(pan: f64, label: String) -> Stateful<Div> {
    let half = pan as f32 * 0.5;
    let taller = px(2.0);
    div()
        .id("pan")
        .role(Role::Meter)
        .aria_label(label)
        .aria_min_numeric_value(-1.0)
        .aria_max_numeric_value(1.0)
        .aria_numeric_value(pan)
        .aria_value(SharedString::from(pan_label(pan)))
        .relative()
        .flex_1()
        .min_w_0()
        .h(space(1.0))
        .rounded(radius::SM)
        .bg(rgb(color::LINE))
        .child(
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .left(relative(0.5 + half.min(0.0)))
                .w(relative(half.abs()))
                .bg(rgb(color::FADE)),
        )
        .child(
            div()
                .absolute()
                .top(-taller)
                .bottom(-taller)
                .left(relative(0.5))
                .ml(px(-0.5))
                .w(px(1.0))
                .bg(rgb(color::DIM)),
        )
        .child(
            div()
                .absolute()
                .top(-taller)
                .bottom(-taller)
                .left(relative(0.5 + half))
                .ml(px(-1.0))
                .w(px(2.0))
                .rounded(radius::FULL)
                .bg(rgb(color::FADE_SOFT)),
        )
}

#[cfg(test)]
mod tests {
    use jq_core::LoopGapState;

    use crate::model::Pass;

    use super::*;

    #[test]
    fn the_bar_colour_says_what_the_cue_does() {
        let playing = Active::default();
        assert_eq!(bar_fill(&playing, false), rgb(color::PROGRESS).into());
        assert_eq!(bar_fill(&playing, true), rgb(color::FADE).into());
        let looping = Active { looping: true, ..Active::default() };
        assert_eq!(bar_fill(&looping, true), rgb(color::VAMP).into());
        let live = Active { live: Some(Default::default()), ..Active::default() };
        assert_eq!(bar_fill(&live, false), rgb(color::VAMP).into());
        let timed = Active { remaining: Some(40.0), ..live };
        assert_eq!(bar_fill(&timed, false), rgb(color::PROGRESS).into(), "it has an end");
        let silent = Active {
            loop_gap: Some(LoopGapState { remaining: 1.0, ..LoopGapState::default() }),
            ..looping.clone()
        };
        assert_eq!(bar_fill(&silent, true), alpha(color::VAMP_SOFT, 0.5));
        let fading = Active { fading_out: Some(FadeOut::Stop), ..silent.clone() };
        assert_eq!(bar_fill(&fading, false), rgb(color::FADE).into());
        let paused = Active { paused: true, ..fading };
        assert_eq!(bar_fill(&paused, true), rgb(color::PAUSE).into());
    }

    /// As the remote page's `RunningRow.test.ts`: in the silence between two passes the badge says so, in place of the
    /// pass.
    #[test]
    fn badges_of_a_looping_cue() {
        let pass = Pass { pass: 1, count: Some(3), vamp: None };
        let playing = Active { pass: Some(pass), looping: true, ..Active::default() };
        let texts =
            |active: &Active| badges(active, None).into_iter().map(|look| look.text).collect::<Vec<_>>();
        assert_eq!(texts(&playing), [pass_label(&pass)]);
        assert_eq!(badges(&playing, None)[0].color, color::VAMP_SOFT);
        let silent =
            Active { loop_gap: Some(LoopGapState { remaining: 1.5, ..LoopGapState::default() }), ..playing };
        let look = &badges(&silent, None)[0];
        assert_eq!(look.text, t!("active.loop_gap", pass = 2));
        assert_eq!(look.time.as_deref().map(|time| time.replace(',', ".")), Some("1.5 s".to_owned()));
        let endless = Active { looping: true, ..Active::default() };
        assert_eq!(texts(&endless), [t!("status.loop")]);
    }

    #[test]
    fn a_live_cue_that_is_not_heard_has_a_badge() {
        let live = Some(jq_core::LiveState { dry: true });
        let dry = Active { live, ..Active::default() };
        let look = badges(&dry, None).remove(0);
        assert_eq!((look.text, look.color), (t!("status.no_signal"), color::STOP_SOFT));
        let paused = badges(&Active { paused: true, ..dry }, None);
        assert_eq!(paused.len(), 1, "only that it is paused");
        assert!(badges(&Active { live: Some(Default::default()), ..Active::default() }, None).is_empty());
    }

    #[test]
    fn badges_for_item_speed_loading_and_pause() {
        let active = Active {
            item: Some(jq_core::ItemState { index: 1, count: 4, ..jq_core::ItemState::default() }),
            rate: 80.2,
            transpose: 0.04,
            loading: true,
            paused: true,
            ..Active::default()
        };
        let looks = badges(&active, None);
        let texts: Vec<_> = looks.iter().map(|look| look.text.clone()).collect();
        assert_eq!(
            texts,
            [
                t!("active.item", index = 2, count = 4),
                rate_label(80.0),
                t!("status.loading"),
                t!("status.paused")
            ]
        );
        assert_eq!(looks[1].color, color::FADE);
        assert_eq!(speed_label(&Active::default()), None);
        let both = Active { rate: 120.0, transpose: -1.5, ..Active::default() };
        assert_eq!(speed_label(&both), Some(format!("{} · {}", rate_label(120.0), transpose_label(-1.5))));
    }

    #[test]
    fn a_fade_out_to_a_stop_has_a_badge_with_the_time_left() {
        let badge = |fading_out| {
            let active = Active { fading_out, remaining: Some(2.4), ..Active::default() };
            badges(&active, None).pop()
        };
        let stops = badge(Some(FadeOut::Stop)).unwrap();
        assert_eq!((stops.text, stops.color), (t!("status.fading_out"), color::FADE));
        assert_eq!(stops.time, Some(format::time(Some(2.4))));
        assert_eq!(badge(Some(FadeOut::NextItem)).unwrap().text, t!("status.next_item"));
        assert_eq!(badge(None), None);
    }

    #[test]
    fn what_rings_on_says_how() {
        let tail = Tail { cue: CueId::new(), level_db: 0.0, paused: false, fading_out: None };
        let badge = |tail: &Tail| (tail_badge(tail).text, tail_badge(tail).color);
        assert_eq!(badge(&tail), (t!("active.ringing"), color::VAMP_SOFT));
        let fading = Tail { fading_out: Some(1.2), ..tail };
        assert_eq!(badge(&fading), (t!("status.fading_out"), color::FADE));
        assert_eq!(tail_badge(&fading).time, Some(format::time(Some(1.2))));
        assert_eq!(badge(&Tail { paused: true, ..fading }).0, t!("active.ringing_paused"));
    }

    #[test]
    fn pan_is_rounded_and_kept_in_range() {
        assert_eq!(shown_pan(0.333), 0.33);
        assert_eq!(shown_pan(-1.7), -1.0);
        assert_eq!(shown_pan(0.004), 0.0);
    }
}
