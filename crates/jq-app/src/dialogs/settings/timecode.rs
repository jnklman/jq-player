//! The timecode group of the routing tab: where timecode goes out as LTC on this computer, part of the draft: the channel of
//! the output and the level. "Test" sends some there as the draft has it, until it is pressed again, a cue sends its own or the dialog goes.
//! The frame rate is the show's and set in the show menu; it is only named here, as the receiver needs it.

use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, Entity, SharedString, Window, div};
use jq_backend::backend::Request;
use jq_core::LtcOut;

use super::SettingsDialog;
use super::redundancy_tab::{channel_choices, level_line, level_slider};
use super::search::{Badge, Panel};
use super::tabs::{draft_select, with_hints};
use crate::audio_setup::{PreviewMode, bus_channels};
use crate::i18n::t;
use crate::theme::space;
use crate::timecode::rate_text;
use crate::widgets::{SliderField, hint, outline, warning};

/// What the group keeps between frames.
pub struct TimecodeFields {
    level: Entity<SliderField>,
}

impl TimecodeFields {
    pub fn new(window: &mut Window, cx: &mut Context<SettingsDialog>) -> Self {
        let (range, default) = (LtcOut::LEVEL_RANGE, LtcOut::default().level_db);
        let write = |draft: &mut jq_core::LocalSettings, level| draft.ltc.level_db = level;
        Self { level: level_slider(t!("timecode.tab.level"), range, default, write, window, cx) }
    }
}

/// The test signal this dialog has asked for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Test {
    out: LtcOut,
    /// It was seen running: once it no longer does, something else has ended it.
    runs: bool,
}

/// Starts the test signal, or ends it if it runs.
fn toggle_test(this: &mut SettingsDialog, cx: &mut Context<SettingsDialog>) {
    let out = match this.tried.timecode.take() {
        Some(_) => None,
        None => Some(this.draft.ltc),
    };
    this.tried.timecode = out.map(|out| Test { out, runs: false });
    let _ = this.store.read(cx).backend().send(Request::TestTimecode(out));
    cx.notify();
}

/// Has the test signal go where the draft now says, and ends it with the channel. Called with every change of the draft.
pub fn hear(this: &mut SettingsDialog, cx: &gpui_kit::App) {
    let Some(test) = &mut this.tried.timecode else { return };
    let out = this.draft.ltc;
    if test.out == out {
        return;
    }
    test.out = out;
    let wanted = out.channel.is_some().then_some(out);
    if wanted.is_none() {
        this.tried.timecode = None;
    }
    let _ = this.store.read(cx).backend().send(Request::TestTimecode(wanted));
}

/// Forgets a test signal that something else has ended: a cue that sends, STOP ALL, another rate.
pub fn follow(this: &mut SettingsDialog, cx: &gpui_kit::App) {
    let Some(test) = &mut this.tried.timecode else { return };
    let runs = this.store.read(cx).state.timecode.is_some_and(|timecode| timecode.cue.is_none());
    if test.runs && !runs {
        this.tried.timecode = None;
    } else {
        test.runs = runs;
    }
}

/// What the draft has on the channel of the timecode, which is not heard there.
fn crossed(this: &SettingsDialog, cx: &gpui_kit::App) -> Vec<String> {
    let Some(channel) = this.draft.ltc.channel else { return Vec::new() };
    let show = this.store.read(cx).show.as_ref();
    let busses = show.map(|show| show.view.show.busses.as_slice()).unwrap_or_default();
    let on = |id: &str| bus_channels(&this.draft, id).any(|other| other == channel);
    let busses = busses.iter().filter(|bus| on(&bus.id));
    let mut said: Vec<String> =
        busses.map(|bus| t!("redundancy.crossed.bus", name = bus.name.as_str())).collect();
    let first = this.draft.preview_channel.unwrap_or(1);
    if PreviewMode::of(&this.draft) == PreviewMode::Main
        && (channel == first || channel == first.saturating_add(1))
    {
        said.push(t!("redundancy.crossed.preview"));
    }
    if this.draft.tone_channel() == Some(channel) {
        said.push(t!("timecode.tab.tone"));
    }
    said
}

/// Adds the group to the routing tab.
pub fn timecode_group(
    this: &mut SettingsDialog,
    panel: &mut Panel,
    window: &mut Window,
    cx: &mut Context<SettingsDialog>,
) {
    let store = this.store.read(cx);
    let Some(show) = store.show.as_ref() else { return };
    let rate = show.view.show.timecode_rate;
    let operated = store.operated();
    let sends = store.state.timecode.is_some_and(|timecode| timecode.cue.is_some());
    let limit = this.setup.main_limit(&this.draft, &show.view).map(usize::from);
    let keywords = || t!("timecode.tab.keywords");

    panel.group(Some(t!("timecode.tab.ltc")));
    let out = this.draft.ltc;
    panel.row(t!("redundancy.tab.output"), keywords(), || {
        let choices = channel_choices(limit, out.channel);
        let name = t!("timecode.tab.output");
        let write = |this: &mut SettingsDialog, channel, _: &mut Context<SettingsDialog>| {
            this.draft.ltc.channel = channel;
        };
        let select = draft_select("timecode-output", choices, &out.channel, false, name, write, cx);
        let crossed = crossed(this, cx).into_iter().map(|said| warning(said).into_any_element());
        let rate = hint(t!("timecode.tab.rate_hint", rate = rate_text(rate))).into_any_element();
        with_hints(select, crossed.chain([rate]).collect::<Vec<_>>())
    });
    panel.row(t!("redundancy.tab.level"), keywords(), || {
        let slider = this.fields.timecode.level.clone();
        level_line(&slider, t!("timecode.tab.level"), out.level_db, out.channel.is_none(), window, cx)
    });
    panel.row_with(t!("timecode.tab.test"), keywords(), Some(Badge::Now), || {
        test_row(this, operated, sends, limit, cx)
    });
}

/// The button for the test signal, and why it cannot be sent.
fn test_row(
    this: &SettingsDialog,
    operated: bool,
    sends: bool,
    limit: Option<usize>,
    cx: &mut Context<SettingsDialog>,
) -> AnyElement {
    let runs = this.tried.timecode.is_some();
    let open = (&this.draft.host, &this.draft.device) == (&this.initial.host, &this.initial.device);
    let there = this.draft.ltc.channel.is_some_and(|channel| limit.is_none_or(|limit| channel <= limit));
    let can = operated && open && there && !sends;
    let label = if runs { t!("timecode.tab.stop_test") } else { t!("timecode.tab.start_test") };
    let button = outline("timecode-test", runs || can)
        .small(label)
        .toggled(runs)
        .on_click(cx.listener(|this, _, _, cx| toggle_test(this, cx)));
    let said = if sends { t!("timecode.tab.cue_sends") } else { t!("timecode.tab.test_hint") };
    let line: SharedString = said.into();
    with_hints(div().flex().gap(space(2.0)).child(button).into_any_element(), [hint(line).into_any_element()])
}
