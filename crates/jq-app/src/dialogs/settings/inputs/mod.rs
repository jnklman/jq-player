//! The inputs tab: what each of the show's inputs is on this computer (audio device, channels, gain, or a program and
//! gain), with a meter behind the gain and how it is doing. The patches are part of the settings draft and in effect as it
//! is there ([`heard`]).
//!
//! The list itself belongs to the show and has a dialog of its own (`dialogs/inputs.rs`), which a link opens over the
//! settings; the rows here follow it.
//!
//! What the lists say of a host's devices and of programs is in `lists.rs`, what can be chosen from them in `patch.rs`.

mod lists;
mod patch;

use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, Entity, FontWeight, SharedString, TestSupportExt, Window, div, px, rgb,
};
use jq_audio::is_same_program;
use jq_backend::session::InputState as LiveInput;
use jq_core::{InputPatch, InputPatches, InputSource, InputStatus, MeterOf};
use jq_show::Input;

pub use self::lists::InputLists;
pub use self::lists::refresh as refresh_lists;
use self::patch::{SourceChoice, as_stereo, is_asio, set_take_over, source_choices, to_device, to_program};
pub use self::patch::{asio_output, channel_choices, usable};
use super::SettingsDialog;
use super::search::{Panel, SettingsTab};
use super::tabs::list_group;
use crate::assets::Icon;
use crate::dialogs::DialogKind;
use crate::format::{db, device_detail};
use crate::i18n::t;
use crate::live_inputs::{TAKES_OVER, direct_line, running_on, state_text};
use crate::meters::{METER_WIDTH, MeterView};
use crate::theme::{StyleExt, color, space, text};
use crate::widgets::{
    Button, Choice, NumberSpec, SliderField, SliderSpec, Tip, TipExt, Toggle, ToggleLook, field, ghost, hint,
    link, select, status_line, toggle_group_with, with_missing,
};

/// The gain moves in steps of this many dB.
const GAIN_STEP: f64 = 0.5;

/// An input of the show, as the tab has it.
pub struct InputRow {
    input: Input,
    gain: Entity<SliderField>,
    meter: Entity<MeterView>,
    /// The audio host to choose from while it is not patched to a device; `None`: the default one.
    host: Option<String>,
    /// The gain it had when it was last patched.
    gain_db: f64,
}

/// Where the system sets what each program plays on and how loud, for [`App::open_url`]; `None` where there is no such
/// address.
const MIXER: Option<&str> = if cfg!(windows) { Some("ms-settings:apps-volume") } else { None };

/// What the tab keeps between frames.
pub struct InputsFields {
    rows: Vec<InputRow>,
    lists: InputLists,
    /// [`TAKES_OVER`]. Without it there is no choice, and what is stored stays.
    takes_over: bool,
}

impl Default for InputsFields {
    fn default() -> Self {
        Self { rows: Vec::new(), lists: InputLists::default(), takes_over: TAKES_OVER }
    }
}

impl InputsFields {
    pub fn lists(&self) -> &InputLists {
        &self.lists
    }
}

/// What the inputs are tried as in place of the settings: the draft's patches, while they differ or the tab is open. Not
/// of inputs the show does not have.
pub fn heard(this: &SettingsDialog, cx: &App) -> Option<InputPatches> {
    let differs = this.draft.input_routing != this.initial.input_routing;
    if !differs && this.tab != SettingsTab::Inputs {
        return None;
    }
    let show = &this.store.read(cx).show.as_ref()?.view.show;
    let patches: InputPatches = (this.draft.input_routing.iter())
        .filter(|(id, _)| show.input(id).is_some())
        .map(|(id, patch)| (id.clone(), patch.clone()))
        .collect();
    (differs || !patches.is_empty()).then_some(patches)
}

/// Looks for the devices and programs the tab shows as soon as it does, and for the devices of the pilot tone's input on
/// that tab. This opens none.
pub fn list_devices(this: &mut SettingsDialog, cx: &mut Context<SettingsDialog>) {
    if this.tab == SettingsTab::Redundancy
        && let Some(host) = super::redundancy_tab::wanted_host(this)
        && let Some(host) = this.fields.inputs.lists.missing([host])
    {
        lists::load(this, host, cx);
    }
    if this.tab != SettingsTab::Inputs || this.store.read(cx).show.is_none() {
        return;
    }
    let fields = &this.fields.inputs;
    let hosts = fields.rows.iter().map(|row| host_of(row, this.draft.input_routing.get(&row.input.id)));
    if let Some(host) = fields.lists.missing(hosts) {
        lists::load(this, host, cx);
    }
    if this.fields.inputs.lists.lacks_programs() {
        lists::load_programs(this, cx);
    }
}

/// The audio host whose devices are offered for an input.
fn host_of<'a>(row: &'a InputRow, patch: Option<&'a InputPatch>) -> Option<&'a str> {
    match patch.map(|patch| &patch.source) {
        Some(InputSource::Device { host, .. }) => host.as_deref(),
        _ => row.host.as_deref(),
    }
}

fn new_row(input: Input, window: &mut Window, cx: &mut Context<SettingsDialog>) -> InputRow {
    let (min, max) = InputPatch::GAIN_RANGE.into_inner();
    let number =
        NumberSpec { min: Some(min), max: Some(max), step: GAIN_STEP, integer: false, optional: false };
    let gain = cx.new(|cx| {
        let spec = SliderSpec { min, max, step: GAIN_STEP, reset: Some(0.0) };
        SliderField::new(t!("inputs.gain_of", input = &input.name), spec, number, window, cx)
    });
    let (dialog, id) = (cx.weak_entity(), input.id.clone());
    gain.update(cx, |slider, cx| {
        let set = move |level: f64, cx: &mut App| {
            let _ = dialog.update(cx, |this, cx| {
                if let Some(patch) = this.draft.input_routing.get_mut(&id) {
                    patch.gain_db = level.clamp(min, max);
                }
                cx.notify();
            });
        };
        let (live, commit, typed) = (set.clone(), set.clone(), set);
        slider.on_change(move |level, _, cx| live(level, cx));
        slider.on_commit(move |level, _, cx| commit(level, cx));
        slider.on_number(move |level, _, cx| typed(level, cx), cx);
        slider.number(number, Some("dB".into()), window, cx);
        slider.format(|level| db(Some(level)));
    });
    let meter = cx.new(|cx| MeterView::new(MeterOf::Input(input.id.clone()), input.name.clone().into(), cx));
    InputRow { input, gain, meter, host: None, gain_db: 0.0 }
}

/// Has the rows be the show's inputs, for whenever they may have changed (not while drawing, where the dialog can't tell
/// itself of a change). The patch of one that is gone goes back to what is stored, which stays: undoing the edit brings
/// the input back with it.
pub fn follow_show(this: &mut SettingsDialog, window: &mut Window, cx: &mut Context<SettingsDialog>) {
    let Some(show) = this.store.read(cx).show.as_ref().map(|show| &show.view.show) else {
        return;
    };
    if this.fields.inputs.rows.iter().map(|row| &row.input).eq(&show.inputs) {
        return;
    }
    let inputs = show.inputs.clone();
    let mut before = std::mem::take(&mut this.fields.inputs.rows);
    for input in inputs {
        let row = match before.iter().position(|row| row.input.id == input.id) {
            Some(at) => InputRow { input, ..before.swap_remove(at) },
            None => new_row(input, window, cx),
        };
        this.fields.inputs.rows.push(row);
    }
    for InputRow { input, .. } in before {
        match this.initial.input_routing.get(&input.id) {
            Some(patch) => this.draft.input_routing.insert(input.id, patch.clone()),
            None => this.draft.input_routing.remove(&input.id),
        };
    }
}

fn set_source(
    this: &mut SettingsDialog,
    index: usize,
    source: SourceChoice,
    cx: &mut Context<SettingsDialog>,
) {
    let Some(row) = this.fields.inputs.rows.get_mut(index) else {
        return;
    };
    let before = this.draft.input_routing.get(&row.input.id);
    let host = host_of(row, before).map(str::to_owned);
    match source {
        SourceChoice::Device(Some(device)) => {
            let lists = &this.fields.inputs.lists;
            let count = lists
                .devices(host.as_deref())
                .and_then(|listed| listed.iter().find(|info| info.id == device)?.channels);
            let host = lists.name_of(host.as_deref()).map(str::to_owned);
            let row = &this.fields.inputs.rows[index];
            let gain_db = before.map_or(row.gain_db, |patch| patch.gain_db);
            let patch = to_device(before, host, device, count, gain_db);
            this.draft.input_routing.insert(row.input.id.clone(), patch);
        }
        SourceChoice::NotPatched => {
            row.gain_db = before.map_or(row.gain_db, |patch| patch.gain_db);
            row.host = host;
            this.draft.input_routing.remove(&row.input.id);
        }
        SourceChoice::Program(name) => {
            let gain_db = before.map_or(row.gain_db, |patch| patch.gain_db);
            // Its devices stay on offer.
            row.host = host;
            let patch = to_program(before, this.draft.input_routing.values(), name, gain_db);
            this.draft.input_routing.insert(row.input.id.clone(), patch);
        }
        // Only a stored one is a choice, which is chosen already.
        SourceChoice::Device(None) => {}
    }
    cx.notify();
}

/// Another host: its devices are to be chosen from, so the one before goes.
fn set_host(this: &mut SettingsDialog, index: usize, host: String, cx: &mut Context<SettingsDialog>) {
    set_source(this, index, SourceChoice::NotPatched, cx);
    if let Some(row) = this.fields.inputs.rows.get_mut(index) {
        row.host = Some(host);
    }
}

fn set_channels(this: &mut SettingsDialog, id: &str, to: Vec<u16>, cx: &mut Context<SettingsDialog>) {
    if let Some(patch) = this.draft.input_routing.get_mut(id)
        && let InputSource::Device { channels, .. } = &mut patch.source
    {
        *channels = to;
    }
    cx.notify();
}

pub fn inputs_tab(
    this: &mut SettingsDialog,
    panel: &mut Panel,
    window: &mut Window,
    cx: &mut Context<SettingsDialog>,
) {
    panel.description(t!("inputs.description"));
    let set_up = ("open-inputs", t!("inputs.set_up"));
    list_group(this, panel, t!("inputs.title"), set_up, DialogKind::Inputs);
    let names: Vec<SharedString> =
        this.fields.inputs.rows.iter().map(|row| row.input.name.clone().into()).collect();
    if names.is_empty() {
        panel.empty(t!("inputs.none"));
    }
    for (index, name) in names.into_iter().enumerate() {
        panel
            .plain_row(name.to_string(), t!("inputs.keywords"), || input_row(this, index, &name, window, cx));
    }
}

/// A small button with an icon, named and explained by `label`.
fn tool(id: (&'static str, usize), glyph: Icon, size: f32, enabled: bool, label: String) -> Button {
    ghost(id, enabled).with_icon(glyph, size, label.clone()).with_tip(Tip::new(label))
}

/// An input: its name, its patch, its state, and at the right its meter.
fn input_row(
    this: &mut SettingsDialog,
    index: usize,
    name: &SharedString,
    window: &mut Window,
    cx: &mut Context<SettingsDialog>,
) -> AnyElement {
    let row = &this.fields.inputs.rows[index];
    let id = row.input.id.clone();
    let head = div()
        .text(text::arbitrary(13.0))
        .font_weight(FontWeight::MEDIUM)
        .text_color(rgb(color::FG))
        .child(name.clone());
    let meter = row.meter.clone();
    meter.update(cx, |meter, _| meter.set_name(name));
    let state = state_lines(this, &id, index, name, cx);
    let source = source_fields(this, index, name, cx);
    let levels = channel_fields(this, index, name, window, cx);
    let patch = div()
        .flex()
        .flex_1()
        .min_w_0()
        .flex_col()
        .gap(space(2.5))
        .child(source)
        .children(levels)
        .children(state);
    div()
        .id(("input-row", index))
        .role(gpui_kit::Role::Group)
        .aria_label(name.clone())
        .flex()
        .flex_col()
        .gap(space(2.5))
        .py(space(3.5))
        .child(head)
        .child(div().flex().gap(space(3.0)).child(patch).child(
            // As high as what is beside it.
            div().relative().flex_none().w(px(METER_WIDTH)).child(div().absolute().inset_0().child(meter)),
        ))
        .test_support()
        .into_any_element()
}

/// The audio host, where there are several, and the source with the button that looks for devices again.
fn source_fields(
    this: &SettingsDialog,
    index: usize,
    name: &SharedString,
    cx: &mut Context<SettingsDialog>,
) -> AnyElement {
    let Some(view) = this.store.read(cx).show.as_ref().map(|show| &show.view) else {
        return div().into_any_element();
    };
    let fields = &this.fields.inputs;
    let row = &fields.rows[index];
    let patch = this.draft.input_routing.get(&row.input.id);
    let current = SourceChoice::of(patch);
    let of_program = matches!(current, SourceChoice::Program(_));
    let host = host_of(row, patch);
    let loading = fields.lists.is_loading(host) || fields.lists.is_loading_programs();
    let shown_host = fields.lists.name_of(host).map(str::to_owned);

    let listed = fields.lists.devices(host);
    let driver = asio_output(&this.draft, view);
    let usable = usable(listed.unwrap_or_default(), shown_host.as_deref(), driver.as_deref());
    let not_running = store_state(this, &row.input.id, cx)
        .is_some_and(|state| of_program && matches!(state.status, InputStatus::NotFound(_)));
    let programs = fields.lists.programs();
    let choices = source_choices(&current, listed, &usable, programs, not_running, loading, view);
    let detail = match &current {
        SourceChoice::Device(Some(device)) => listed
            .and_then(|listed| listed.iter().find(|info| info.id == *device))
            .map(|info| device_detail(&info.description))
            .filter(|detail| !detail.is_empty()),
        SourceChoice::Program(name) => programs
            .iter()
            .find(|program| is_same_program(name, &program.name) && program.title != program.name)
            .map(|program| program.name.clone()),
        _ => None,
    };
    let asio = !of_program && driver.is_some() && shown_host.as_deref().is_some_and(is_asio);

    let several = fields.lists.hosts.len() > 1
        || shown_host
            .as_ref()
            .is_some_and(|host| !fields.lists.hosts.is_empty() && !fields.lists.hosts.contains(host));
    let host = shown_host.filter(|_| several && !of_program).map(|host| {
        let hosts = fields.lists.hosts.iter().map(|host| Choice::new(host.clone(), host.clone())).collect();
        let hosts = with_missing(hosts, Some(&host), t!("device.not_available", name = host));
        let this = cx.weak_entity();
        let select = select(
            ("input-host", index),
            hosts,
            &host,
            loading,
            t!("inputs.host_of", input = name),
            move |host, _, cx| {
                let _ = this.update(cx, |this, cx| set_host(this, index, host, cx));
            },
        );
        field(t!("device.host"), select).flex_none().w(space(32.0))
    });

    let weak = cx.weak_entity();
    let source = select(
        ("input-source", index),
        choices,
        &current,
        loading,
        t!("inputs.source_of", input = name),
        move |source, _, cx| {
            let _ = weak.update(cx, |this, cx| set_source(this, index, source, cx));
        },
    );
    let reload = tool(("input-reload", index), Icon::ArrowClockwise, 16.0, !loading, t!("inputs.reload"))
        .on_click(cx.listener(move |this, _, _, cx| {
            let fields = &this.fields.inputs;
            let Some(row) = fields.rows.get(index) else { return };
            let host = host_of(row, this.draft.input_routing.get(&row.input.id));
            let host = fields.lists.name_of(host).map(str::to_owned);
            lists::load(this, host, cx);
            lists::load_programs(this, cx);
        }));
    let source = div()
        .flex()
        .items_center()
        .gap(space(1.0))
        .child(
            div()
                .id(("input-source-tip", index))
                .flex_1()
                .min_w_0()
                .child(source)
                .when_some(detail, |this, detail| this.with_tip(Tip::new(detail))),
        )
        .child(reload);
    let line = div()
        .flex()
        .flex_wrap()
        .gap(space(3.0))
        .children(host)
        .child(field(t!("inputs.source"), source).flex_1().min_w(space(48.0)));
    div()
        .flex()
        .flex_col()
        .gap(space(1.5))
        .child(line)
        .children(asio.then(|| hint(t!("inputs.asio_hint"))))
        .into_any_element()
}

/// The channels of a device or how a program is captured, and the gain; nothing while the input is not patched.
fn channel_fields(
    this: &SettingsDialog,
    index: usize,
    name: &SharedString,
    window: &mut Window,
    cx: &mut Context<SettingsDialog>,
) -> Option<AnyElement> {
    let fields = &this.fields.inputs;
    let row = &fields.rows[index];
    let patch = this.draft.input_routing.get(&row.input.id)?;
    let gain_db = patch.gain();
    row.gain.update(cx, |slider, cx| {
        slider.set_name(t!("inputs.gain_of", input = name), cx);
        slider.show(gain_db, gain_db, false, window, cx);
    });
    let gain = field(t!("inputs.gain"), row.gain.clone()).flex_1().min_w(space(44.0));
    let mut said = None;
    let own = match &patch.source {
        InputSource::Device { host, device, channels } => {
            // What the list says, else the device as it runs.
            let count = fields
                .lists
                .devices(host.as_deref())
                .and_then(|listed| listed.iter().find(|info| Some(&info.id) == device.as_ref())?.channels)
                .or_else(|| {
                    let state = this.store.read(cx).state.inputs.get(&row.input.id)?;
                    Some(state.device.as_ref()?.channels)
                });
            Some(channel_controls(&row.input.id, index, name, channels.clone(), count, window, cx))
        }
        InputSource::Program { name: program, take_over } if fields.takes_over => {
            let text = if *take_over { t!("inputs.take_over_hint") } else { t!("inputs.copy_hint") };
            said = Some(hint(text));
            Some(mode_control(index, name, program.clone(), *take_over, window, cx))
        }
        InputSource::Program { .. } => None,
    };
    let line = div().flex().flex_wrap().gap(space(3.0)).children(own).child(gain);
    Some(div().flex().flex_col().gap(space(1.5)).child(line).children(said).into_any_element())
}

/// Whether a program is copied or taken over.
fn mode_control(
    index: usize,
    name: &SharedString,
    program: String,
    take_over: bool,
    window: &mut Window,
    cx: &mut Context<SettingsDialog>,
) -> AnyElement {
    let this = cx.weak_entity();
    let items = vec![
        Toggle { value: false, label: t!("inputs.copy").into() },
        Toggle { value: true, label: t!("inputs.take_over").into() },
    ];
    let mode = toggle_group_with(
        format!("input-mode-{index}-group"),
        items,
        Some(take_over),
        ToggleLook::default(),
        move |to, _, cx| {
            let _ = this.update(cx, |this, cx| {
                set_take_over(&mut this.draft.input_routing, &program, to);
                cx.notify();
            });
        },
        window,
        cx,
    )
    .aria_label(SharedString::from(t!("inputs.mode_of", input = name)));
    let mode = div().id(("input-mode", index)).flex().child(mode).test_support();
    field(t!("inputs.mode"), mode).flex_none().max_w_full().into_any_element()
}

/// Mono or stereo, and the channel or, for stereo, that of each side with a button that swaps them.
fn channel_controls(
    id: &str,
    index: usize,
    name: &SharedString,
    channels: Vec<u16>,
    count: Option<u16>,
    window: &mut Window,
    cx: &mut Context<SettingsDialog>,
) -> AnyElement {
    let stereo = channels.len() == 2;
    let (this, of, before) = (cx.weak_entity(), id.to_owned(), channels.clone());
    let items = vec![
        Toggle { value: false, label: t!("routing.mono").into() },
        Toggle { value: true, label: t!("routing.stereo").into() },
    ];
    // Of a single channel there is no pair.
    let look = ToggleLook { disabled: count == Some(1) && !stereo, ..ToggleLook::default() };
    let format = toggle_group_with(
        format!("input-format-{index}"),
        items,
        Some(stereo),
        look,
        move |stereo, _, cx| {
            let channels = as_stereo(&before, stereo, count);
            let _ = this.update(cx, |this, cx| set_channels(this, &of, channels, cx));
        },
        window,
        cx,
    )
    .aria_label(SharedString::from(t!("inputs.format_of", input = name)));
    // A select for the side `side` of the channels.
    let side = |key: &'static str, side: usize, label: String, cx: &mut Context<SettingsDialog>| {
        let channel = channels.get(side).copied().unwrap_or(1);
        let (this, of, before) = (cx.weak_entity(), id.to_owned(), channels.clone());
        let choices = channel_choices(channel, count);
        select((key, index), choices, &channel, false, label, move |channel, _, cx| {
            let mut channels = before.clone();
            if let Some(at) = channels.get_mut(side) {
                *at = channel;
            }
            let _ = this.update(cx, |this, cx| set_channels(this, &of, channels, cx));
        })
    };
    let picks = if stereo {
        let letter = |text: String| {
            div().flex_none().text(text::arbitrary(13.0)).text_color(rgb(color::FG_2)).child(text)
        };
        let left = side("input-left", 0, t!("inputs.left_of", input = name), cx);
        let right = side("input-right", 1, t!("inputs.right_of", input = name), cx);
        let (of, swapped) = (id.to_owned(), channels.iter().rev().copied().collect::<Vec<_>>());
        let swap = tool(("input-swap", index), Icon::ArrowsLeftRight, 16.0, true, t!("inputs.swap"))
            .on_click(cx.listener(move |this, _, _, cx| set_channels(this, &of, swapped.clone(), cx)));
        div()
            .flex()
            .items_center()
            .gap(space(1.5))
            .child(letter(t!("inputs.left")))
            .child(div().flex_1().min_w_0().child(left))
            .child(swap)
            .child(letter(t!("inputs.right")))
            .child(div().flex_1().min_w_0().child(right))
    } else {
        let one = side("input-channels", 0, t!("inputs.channels_of", input = name), cx);
        div().child(one)
    };
    let controls = div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(space(2.0))
        .child(div().flex_none().child(format))
        // As wide for one channel as for two, so nothing moves when that changes.
        .child(picks.w(space(70.0)).max_w_full());
    field(t!("device.channels"), controls).flex_none().max_w_full().into_any_element()
}

fn store_state<'a>(this: &SettingsDialog, id: &str, cx: &'a App) -> Option<&'a LiveInput> {
    this.store.read(cx).state.inputs.get(id)
}

/// The line with the state of an input, and for a program where else it is heard, with the way to the system's volume mixer
/// where that helps; none while the input is not patched or not taken in (the tab is only searched).
fn state_lines(
    this: &SettingsDialog,
    id: &str,
    index: usize,
    name: &SharedString,
    cx: &App,
) -> Option<AnyElement> {
    let patch = this.draft.input_routing.get(id)?;
    let tried = this.tried.inputs.as_ref().is_some_and(|tried| tried.contains_key(id));
    let known = store_state(this, id, cx);
    let state = known.cloned().or_else(|| tried.then(LiveInput::default))?;
    let (status, said) = state_text(patch, &state, running_on(&state));
    let direct = direct_line(("input-direct", index), patch, &state, this.fields.inputs.takes_over);
    let is_of_mixer = direct.is_some() || state.status == InputStatus::Muted;
    let mixer = MIXER.filter(|_| is_of_mixer).map(|address| {
        let open = link(format!("input-mixer-{index}"), t!("inputs.open_mixer"), text::XS, true)
            .accessibility_label(t!("inputs.open_mixer_of", input = name))
            .on_click(move |_, _, cx| cx.open_url(address));
        div().flex().child(open)
    });
    let detail =
        state.device.map(|info| device_detail(&info.device_detail)).filter(|detail| !detail.is_empty());
    // Only as wide as its text, so the tooltip is centred on that and not on the column.
    let line = status_line(("input-state", index), status, said)
        .self_start()
        .max_w_full()
        .when_some(detail, |this, detail| this.with_tip(Tip::new(detail)))
        .test_support();
    let lines = div().flex().flex_col().gap(space(1.5)).child(line).children(direct).children(mixer);
    Some(lines.into_any_element())
}

#[cfg(test)]
mod tests;
