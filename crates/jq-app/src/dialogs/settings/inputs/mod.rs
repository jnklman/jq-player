//! The inputs tab: the show's inputs, each with its patch on this computer (audio device, channels, gain, or
//! a program and gain), a meter behind the gain and how it is doing.
//!
//! The list, with names and order, belongs to the show: its draft are the rows here, and "Apply" sends it as one edit
//! ([`list_edit`]). In show mode it is locked. An input a cue uses is refused to be removed by the backend, as a bus is.
//! The patches are part of the settings draft and in effect as it is there ([`heard`]).
//!
//! What the lists say of a host's devices and of programs is in `lists.rs`, what can be chosen from them in `patch.rs`.

mod lists;
mod patch;

use std::cell::LazyCell;

use gpui_kit::component::input::InputState;
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, Entity, FocusHandle, SharedString, Subscription, TestSupportExt, Window, div,
    px, rgb,
};
use jq_backend::session::InputState as LiveInput;
use jq_core::{InputPatch, InputPatches, InputSource, InputStatus, MeterOf};
use jq_show::{Input, MAX_INPUTS};

use self::lists::InputLists;
use self::patch::{
    SourceChoice, as_stereo, asio_output, channel_choices, is_asio, is_same_program, source_choices,
    to_device, to_program, usable,
};
use super::SettingsDialog;
use super::search::{Badge, Panel, SettingsTab};
use crate::assets::Icon;
use crate::dialogs::rows::follow_typing;
use crate::format::{db, device_detail};
use crate::i18n::t;
use crate::live_inputs::{running_on, state_text};
use crate::meters::{METER_WIDTH, MeterView};
use crate::theme::{StyleExt, color, radius, space, text};
use crate::widgets::{
    Button, Choice, NumberSpec, SliderField, SliderSpec, Tip, TipExt, Toggle, ToggleLook, field, ghost, hint,
    icon, outline, outline_content, select, status_line, text_input, toggle_group_with, with_missing,
};

/// The gain moves in steps of this many dB.
const GAIN_STEP: f64 = 0.5;

/// An input of the draft.
pub struct InputRow {
    id: String,
    name: Entity<InputState>,
    gain: Entity<SliderField>,
    meter: Entity<MeterView>,
    /// The buttons up and down; the focus goes along with the row.
    moves: [FocusHandle; 2],
    /// The audio host to choose from while it is not patched to a device; `None`: the default one.
    host: Option<String>,
    /// The gain it had when it was last patched.
    gain_db: f64,
    _subscription: Subscription,
}

/// What the tab keeps between frames.
#[derive(Default)]
pub struct InputsFields {
    /// The show's inputs as it has them.
    applied: Vec<Input>,
    rows: Vec<InputRow>,
    lists: InputLists,
}

impl InputsFields {
    /// The draft of the list.
    fn list(&self, cx: &App) -> Vec<Input> {
        self.rows.iter().map(|row| Input::new(&row.id, row.name.read(cx).value().as_str())).collect()
    }
}

/// The list to send, if it was changed and can be edited.
pub fn list_edit(this: &SettingsDialog, cx: &App) -> Option<Vec<Input>> {
    let fields = &this.fields.inputs;
    let list = fields.list(cx);
    (list != fields.applied && !this.store.read(cx).locked()).then_some(list)
}

/// What the inputs are tried as in place of the settings: the draft's patches, while they differ or the tab is open. Of
/// inputs the list no longer has only those cues use.
pub fn heard(this: &SettingsDialog, cx: &App) -> Option<InputPatches> {
    let differs = this.draft.inputs != this.initial.inputs;
    if !differs && this.tab != SettingsTab::Inputs {
        return None;
    }
    let show = &this.store.read(cx).show.as_ref()?.view.show;
    let used = LazyCell::new(|| show.used_inputs());
    let patches: InputPatches = (this.draft.inputs.iter())
        .filter(|(id, _)| {
            this.fields.inputs.rows.iter().any(|row| row.id == **id) || used.contains(&id.as_str())
        })
        .map(|(id, patch)| (id.clone(), patch.clone()))
        .collect();
    (differs || !patches.is_empty()).then_some(patches)
}

/// Looks for the devices and programs the tab shows as soon as it does. This opens none.
pub fn list_devices(this: &mut SettingsDialog, cx: &mut Context<SettingsDialog>) {
    if this.tab != SettingsTab::Inputs || this.store.read(cx).show.is_none() {
        return;
    }
    let fields = &this.fields.inputs;
    let hosts = fields.rows.iter().map(|row| host_of(row, this.draft.inputs.get(&row.id)));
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

fn new_row(input: &Input, window: &mut Window, cx: &mut Context<SettingsDialog>) -> InputRow {
    let name = cx.new(|cx| InputState::new(window, cx).default_value(input.name.clone()));
    let subscription = follow_typing(&name, cx);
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
                if let Some(patch) = this.draft.inputs.get_mut(&id) {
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
    InputRow {
        id: input.id.clone(),
        name,
        gain,
        meter,
        moves: [cx.focus_handle(), cx.focus_handle()],
        host: None,
        gain_db: 0.0,
        _subscription: subscription,
    }
}

/// Takes the show's inputs over where the show has others than before, unless the list was edited here.
fn follow_show(this: &mut SettingsDialog, window: &mut Window, cx: &mut Context<SettingsDialog>) {
    let Some(show) = this.store.read(cx).show.as_ref().map(|show| &show.view.show) else {
        return;
    };
    let fields = &this.fields.inputs;
    if show.inputs == fields.applied {
        return;
    }
    let inputs = show.inputs.clone();
    if fields.list(cx) == fields.applied {
        let mut before = std::mem::take(&mut this.fields.inputs.rows);
        for input in &inputs {
            let row = match before.iter().position(|row| row.id == input.id) {
                Some(at) => {
                    let row = before.swap_remove(at);
                    if row.name.read(cx).value().as_ref() != input.name {
                        row.name.update(cx, |name, cx| name.set_value(input.name.clone(), window, cx));
                    }
                    row
                }
                None => new_row(input, window, cx),
            };
            this.fields.inputs.rows.push(row);
        }
    }
    this.fields.inputs.applied = inputs;
    // What is heard and listed goes by the rows.
    cx.notify();
}

fn add(this: &mut SettingsDialog, window: &mut Window, cx: &mut Context<SettingsDialog>) {
    let number = this.fields.inputs.rows.len() + 1;
    if number > MAX_INPUTS || this.store.read(cx).locked() {
        return;
    }
    let input = Input::new(jq_backend::random::random_hex(4), t!("inputs.name_numbered", number = number));
    let row = new_row(&input, window, cx);
    this.fields.inputs.rows.push(row);
    cx.notify();
}

/// Takes an input off the list. Its patch goes back to what is stored, which stays: undoing the edit brings the input
/// back with it.
fn remove(this: &mut SettingsDialog, index: usize, cx: &mut Context<SettingsDialog>) {
    if index >= this.fields.inputs.rows.len() {
        return;
    }
    let row = this.fields.inputs.rows.remove(index);
    match this.initial.inputs.get(&row.id) {
        Some(patch) => this.draft.inputs.insert(row.id, patch.clone()),
        None => this.draft.inputs.remove(&row.id),
    };
    cx.notify();
}

/// Moves an input one place up or down.
fn shift(
    this: &mut SettingsDialog,
    from: usize,
    up: bool,
    window: &mut Window,
    cx: &mut Context<SettingsDialog>,
) {
    let rows = &mut this.fields.inputs.rows;
    let Some(to) = (if up { from.checked_sub(1) } else { Some(from + 1) }).filter(|to| *to < rows.len())
    else {
        return;
    };
    rows.swap(from, to);
    // At the end the button is disabled: the other one goes on.
    let end = if up { 0 } else { rows.len() - 1 };
    let moves = &rows[to].moves;
    if to == end && moves[usize::from(!up)].is_focused(window) {
        window.focus(&moves[usize::from(up)], cx);
    }
    cx.notify();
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
    let before = this.draft.inputs.get(&row.id);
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
            this.draft.inputs.insert(row.id.clone(), patch);
        }
        SourceChoice::NotPatched => {
            row.gain_db = before.map_or(row.gain_db, |patch| patch.gain_db);
            row.host = host;
            this.draft.inputs.remove(&row.id);
        }
        SourceChoice::Program(name) => {
            let gain_db = before.map_or(row.gain_db, |patch| patch.gain_db);
            // Its devices stay on offer.
            row.host = host;
            this.draft.inputs.insert(row.id.clone(), to_program(name, gain_db));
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
    if let Some(patch) = this.draft.inputs.get_mut(id)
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
    follow_show(this, window, cx);
    let locked = this.store.read(cx).locked();
    panel.description(t!("inputs.open_hint"));
    panel.group_with(Some(t!("inputs.title")), Some(Badge::Show), None);
    let names: Vec<SharedString> =
        this.fields.inputs.rows.iter().map(|row| row.name.read(cx).value().clone()).collect();
    if names.is_empty() {
        panel.empty(t!("inputs.none"));
    }
    for (index, name) in names.into_iter().enumerate() {
        panel.plain_row(name.to_string(), t!("inputs.keywords"), || {
            input_row(this, index, &name, locked, window, cx)
        });
    }
    let full = this.fields.inputs.rows.len() >= MAX_INPUTS;
    panel.below(|| {
        let label = t!("inputs.add");
        let add_ = outline("input-add", !locked && !full)
            .accessibility_label(label.clone())
            .on_click(cx.listener(|this, _, window, cx| add(this, window, cx)))
            .child(outline_content().child(label));
        // The tooltip explains the disabled button, so it sits on a wrapper.
        let why = if locked {
            Some(t!("inputs.locked"))
        } else {
            full.then(|| t!("inputs.full", max = MAX_INPUTS))
        };
        let add_ = div()
            .id("input-add-wrap")
            .flex()
            .when_some(why, |this, why| this.with_tip(Tip::new(why)))
            .child(add_);
        div().flex().child(add_).into_any_element()
    });
}

/// A small button with an icon, named and explained by `label`.
fn tool(id: (&'static str, usize), glyph: Icon, size: f32, enabled: bool, label: String) -> Button {
    ghost(id, enabled)
        .size(space(7.0))
        .flex_none()
        .rounded(radius::MD)
        .accessibility_label(label.clone())
        .with_tip(Tip::new(label))
        .child(div().flex().child(icon(glyph, px(size))))
}

/// An input: its name with the buttons that move and remove it, its patch, its state, and at the right its meter.
fn input_row(
    this: &mut SettingsDialog,
    index: usize,
    name: &SharedString,
    locked: bool,
    window: &mut Window,
    cx: &mut Context<SettingsDialog>,
) -> AnyElement {
    let row = &this.fields.inputs.rows[index];
    let (id, last) = (row.id.clone(), this.fields.inputs.rows.len() - 1);
    let head = {
        let [up, down] = &row.moves;
        let up = tool(
            ("input-up", index),
            Icon::CaretUp,
            14.0,
            !locked && index > 0,
            t!("busses.move_up", name = name),
        )
        .track_focus(up)
        .on_click(cx.listener(move |this, _, window, cx| shift(this, index, true, window, cx)));
        let down = tool(
            ("input-down", index),
            Icon::CaretDown,
            14.0,
            !locked && index < last,
            t!("busses.move_down", name = name),
        )
        .track_focus(down)
        .on_click(cx.listener(move |this, _, window, cx| shift(this, index, false, window, cx)));
        let remove_ = tool(("input-remove", index), Icon::X, 19.2, !locked, t!("busses.remove", name = name))
            .on_click(cx.listener(move |this, _, _, cx| remove(this, index, cx)));
        let field_ = text_input(&row.name, locked).aria_label(SharedString::from(t!("busses.name")));
        div()
            .flex()
            .items_center()
            .gap(space(2.0))
            .child(div().flex_1().min_w_0().child(field_))
            .child(up)
            .child(down)
            .child(remove_)
    };
    let meter = row.meter.clone();
    meter.update(cx, |meter, _| meter.set_name(name));
    let state = state_line(this, &id, index, cx);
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
    let patch = this.draft.inputs.get(&row.id);
    let current = SourceChoice::of(patch);
    let of_program = matches!(current, SourceChoice::Program(_));
    let host = host_of(row, patch);
    let loading = fields.lists.is_loading(host) || fields.lists.is_loading_programs();
    let shown_host = fields.lists.name_of(host).map(str::to_owned);

    let listed = fields.lists.devices(host);
    let driver = asio_output(&this.draft, view);
    let usable = usable(listed.unwrap_or_default(), shown_host.as_deref(), driver.as_deref());
    let not_running = store_state(this, &row.id, cx)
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
            let host = host_of(row, this.draft.inputs.get(&row.id));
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

/// The channels of a device and the gain; nothing while the input is not patched.
fn channel_fields(
    this: &SettingsDialog,
    index: usize,
    name: &SharedString,
    window: &mut Window,
    cx: &mut Context<SettingsDialog>,
) -> Option<AnyElement> {
    let fields = &this.fields.inputs;
    let row = &fields.rows[index];
    let patch = this.draft.inputs.get(&row.id)?;
    let gain_db = patch.gain();
    row.gain.update(cx, |slider, cx| {
        slider.set_name(t!("inputs.gain_of", input = name), cx);
        slider.show(gain_db, gain_db, false, window, cx);
    });
    let gain = field(t!("inputs.gain"), row.gain.clone()).flex_1().min_w(space(44.0));
    let channels = match &patch.source {
        InputSource::Device { host, device, channels } => {
            // What the list says, else the device as it runs.
            let count = fields
                .lists
                .devices(host.as_deref())
                .and_then(|listed| listed.iter().find(|info| Some(&info.id) == device.as_ref())?.channels)
                .or_else(|| {
                    let state = this.store.read(cx).state.inputs.get(&row.id)?;
                    Some(state.device.as_ref()?.channels)
                });
            Some(channel_controls(&row.id, index, name, channels.clone(), count, window, cx))
        }
        InputSource::Program { .. } => None,
    };
    Some(div().flex().flex_wrap().gap(space(3.0)).children(channels).child(gain).into_any_element())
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

/// The line with the state of an input; none while it is not patched or not taken in (the tab is only searched).
fn state_line(this: &SettingsDialog, id: &str, index: usize, cx: &App) -> Option<AnyElement> {
    let patched = this.draft.inputs.contains_key(id);
    let tried = this.tried.inputs.as_ref().is_some_and(|tried| tried.contains_key(id));
    let known = store_state(this, id, cx);
    let state = known.cloned().or_else(|| tried.then(LiveInput::default)).filter(|_| patched)?;
    let (status, said) = state_text(&state, running_on(&state));
    let detail =
        state.device.map(|info| device_detail(&info.device_detail)).filter(|detail| !detail.is_empty());
    let line = status_line(("input-state", index), status, said)
        .when_some(detail, |this, detail| this.with_tip(Tip::new(detail)))
        .test_support();
    Some(line.into_any_element())
}

#[cfg(test)]
mod tests;
