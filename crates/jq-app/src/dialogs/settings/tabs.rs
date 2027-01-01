//! The tabs of the settings dialog: the audio device, the flow, operation and media files here, inputs (`inputs/`),
//! routing (`routing.rs`), timecode (`timecode_tab.rs`), MIDI and OSC (`ports.rs`); the fields they keep between frames, and the pieces they share.

use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, ElementId, Entity, Focusable, Role, SharedString, Subscription, TestSupportExt,
    Window, div, px, rgb,
};
use jq_core::error::{AppError, Error};
use jq_core::peaks::CACHE_LIMIT;
use jq_core::{EscapeMode, KEEP_ALIVE_RANGE, LocalSettings, OpenLast, PRELOAD_RANGE, WatchMode, WheelMode};
use jq_show::FadeCurve;

use super::SettingsDialog;
use super::inputs::InputsFields;
use super::keys_tab::KeysFields;
use super::ports::PortFields;
use super::redundancy_tab::RedundancyFields;
use super::remote_tab::RemoteFields;
use super::routing::RoutingFields;
use super::search::{Badge, Panel, SettingsTab};
use super::timecode_tab::TimecodeFields;
use crate::audio_setup::{AudioSetup, ListsDevices, MIN_CHANNELS, channels_text, typed_channels};
use crate::curve::button::{CurveHooks, CurveSpec, curve_button};
use crate::curve::{Way, floor_of};
use crate::dialogs::DialogKind;
use crate::errors::detail_text;
use crate::format::{db, default_config, device_detail, megabytes};
use crate::i18n::t;
use crate::model::View;
use crate::theme::{StyleExt, color, radius, space, text};
use crate::waveform::peaks::Peaks;
use crate::widgets::{
    Choice, NumberEvent, NumberField, NumberSpec, Part, SliderField, SliderSpec, Status, Tip, TipExt,
    digits_only, fill_bar, ghost, hint, link, outline, select, show_placeholder, status_dot, stepping,
    switch_field, text_input, warning,
};

/// The languages offered, each named in itself, so it can be found in any.
const LANGUAGES: [(&str, &str); 2] = [("en", "English"), ("de", "Deutsch")];
/// The selects' greatest width, in spacing steps (360 px).
pub(super) const SELECT_WIDTH: f32 = 90.0;

/// A seconds field of the flow tab.
#[derive(Clone, Copy)]
enum Seconds {
    FadeAll,
    PanicFade,
    GoLockout,
    EndWarning,
}

impl Seconds {
    fn of(self, settings: &mut LocalSettings) -> &mut f64 {
        match self {
            Self::FadeAll => &mut settings.fade_all,
            Self::PanicFade => &mut settings.panic_fade,
            Self::GoLockout => &mut settings.go_lockout,
            Self::EndWarning => &mut settings.end_warning,
        }
    }

    /// The field's step (`step` of `seconds`).
    fn step(self) -> f64 {
        match self {
            Self::FadeAll | Self::PanicFade => 0.5,
            Self::GoLockout => 0.1,
            Self::EndWarning => 1.0,
        }
    }

    fn label(self) -> String {
        match self {
            Self::FadeAll => t!("action.fade_all"),
            Self::PanicFade => t!("settings.problem.panic_fade"),
            Self::GoLockout => t!("settings.problem.go_lockout"),
            Self::EndWarning => t!("show_tab.warning_time"),
        }
    }

    /// What 0 does, where it is no time but a choice of its own: the field shows this word instead, and emptying it
    /// chooses it too.
    fn at_zero(self) -> Option<String> {
        match self {
            Self::FadeAll => None,
            Self::PanicFade => Some(t!("control.at_once")),
            Self::GoLockout | Self::EndWarning => Some(t!("common.off")),
        }
    }

    fn spec(self) -> NumberSpec {
        let optional = self.at_zero().is_some();
        NumberSpec { min: Some(0.0), step: self.step(), optional, ..NumberSpec::default() }
    }

    /// The field's accessible name.
    fn name(self) -> String {
        format!("{} (s)", self.label())
    }
}

const SECONDS: [Seconds; 4] = [Seconds::FadeAll, Seconds::PanicFade, Seconds::GoLockout, Seconds::EndWarning];

/// What the tabs keep between frames: their number, text and slider fields, and the peak cache's size.
pub struct Fields {
    pub(super) seconds: Vec<Entity<NumberField>>,
    channels: Entity<InputState>,
    keep_alive: Entity<SliderField>,
    preload: Entity<NumberField>,
    /// Bytes the peak cache takes; `None` until known.
    peak_size: Option<u64>,
    clearing: bool,
    pub(super) inputs: InputsFields,
    pub(super) routing: RoutingFields,
    pub(super) ports: PortFields,
    pub(super) keys: KeysFields,
    pub(super) remote: RemoteFields,
    pub(super) redundancy: RedundancyFields,
    pub(super) timecode: TimecodeFields,
    /// Where the libraries tab's "Add" rows were last drawn ([`super::library_tab::ListAnchor`]).
    pub(super) library_anchor: super::library_tab::ListAnchor,
    /// Of the fields made when first shown (one per device of the show).
    pub(super) subscriptions: Vec<Subscription>,
}

/// A text field for a number typed into the draft as it is typed: `write` takes every change; on Enter and on leaving
/// it the field shows what the draft holds (`shown`), and so does [`show_live`] while it is not focused.
pub(super) fn live_input(
    write: impl Fn(&mut LocalSettings, &str) + 'static,
    shown: impl Fn(&LocalSettings) -> String + 'static,
    subscriptions: &mut Vec<Subscription>,
    window: &mut Window,
    cx: &mut Context<SettingsDialog>,
) -> Entity<InputState> {
    let input = cx.new(|cx| digits_only(InputState::new(window, cx)));
    subscriptions.push(cx.subscribe_in(
        &input,
        window,
        move |this, input, event: &InputEvent, window, cx| match event {
            InputEvent::Change => {
                let typed = input.read(cx).value().to_string();
                write(&mut this.draft, &typed);
                cx.notify();
            }
            InputEvent::PressEnter { .. } | InputEvent::Blur => {
                let text_ = shown(&this.draft);
                if input.read(cx).value().as_ref() != text_ {
                    input.update(cx, |input, cx| input.set_value(text_, window, cx));
                }
            }
            _ => {}
        },
    ));
    input
}

/// Puts `text_` into `input` unless it is focused (where it is being typed into) or shows it already.
pub(super) fn show_live(input: &Entity<InputState>, text_: String, window: &mut Window, cx: &mut App) {
    if !input.focus_handle(cx).is_focused(window) && input.read(cx).value().as_ref() != text_ {
        input.update(cx, |input, cx| input.set_value(text_, window, cx));
    }
}

impl Fields {
    pub fn new(
        subscriptions: &mut Vec<Subscription>,
        window: &mut Window,
        cx: &mut Context<SettingsDialog>,
    ) -> Self {
        let seconds = SECONDS
            .iter()
            .map(|&which| {
                let field = cx.new(|cx| NumberField::new(which.name(), which.spec(), window, cx));
                subscriptions.push(cx.subscribe(&field, move |this, _, event: &NumberEvent, cx| {
                    let NumberEvent::Changed(value) = *event;
                    // Only a field with a word for 0 can be emptied.
                    *which.of(&mut this.draft) = value.unwrap_or(0.0);
                    cx.notify();
                }));
                field
            })
            .collect();
        let channels = live_input(
            |draft, typed| draft.channels = typed_channels(typed),
            |draft| channels_text(draft.channels),
            subscriptions,
            window,
            cx,
        );
        let preload = cx.new(|cx| {
            let (min, max) = PRELOAD_RANGE.into_inner();
            let spec = NumberSpec {
                min: Some(min.into()),
                max: Some(max.into()),
                step: 64.0,
                integer: true,
                optional: false,
            };
            NumberField::new(format!("{} (MB)", t!("media_tab.preload_memory")), spec, window, cx)
        });
        subscriptions.push(cx.subscribe(&preload, |this, _, event: &NumberEvent, cx| {
            if let NumberEvent::Changed(Some(value)) = *event {
                this.draft.preload_memory_mb = value as u32;
                cx.notify();
            }
        }));
        let (min, max) = KEEP_ALIVE_RANGE.into_inner();
        let name = t!("device.keep_alive_level");
        let number =
            NumberSpec { min: Some(min), max: Some(max), step: 1.0, integer: false, optional: false };
        let keep_alive = cx.new(|cx| {
            let spec = SliderSpec { min, max, step: 1.0, reset: Some(-80.0) };
            SliderField::new(name, spec, number, window, cx)
        });
        let dialog = cx.weak_entity();
        keep_alive.update(cx, |slider, cx| {
            let set = move |level: f64, cx: &mut App| {
                let _ = dialog.update(cx, |this, cx| {
                    this.draft.keep_alive_level_db = level.clamp(min, max);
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
        let routing = RoutingFields::new(subscriptions, window, cx);
        let ports = PortFields::new(subscriptions, window, cx);
        let keys = KeysFields::new(subscriptions, window, cx);
        let remote = RemoteFields::new(subscriptions, window, cx);
        let redundancy = RedundancyFields::new(subscriptions, window, cx);
        let timecode = TimecodeFields::new(window, cx);
        Self {
            seconds,
            channels,
            keep_alive,
            preload,
            peak_size: None,
            clearing: false,
            inputs: InputsFields::default(),
            routing,
            ports,
            keys,
            remote,
            redundancy,
            timecode,
            library_anchor: Default::default(),
            subscriptions: Vec::new(),
        }
    }

    /// Reads the peak cache's size off the UI thread.
    pub fn load_peak_size(&mut self, cx: &mut Context<SettingsDialog>) {
        let cache = Peaks::cache(cx);
        let size = cx.background_executor().spawn(async move { cache.size() });
        cx.spawn(async move |this, cx| {
            let size = size.await;
            let _ = this.update(cx, |this, cx| {
                this.fields.peak_size = Some(size);
                cx.notify();
            });
        })
        .detach();
    }
}

/// Empties the peak cache; waveforms are decoded again when next shown. What is left afterwards (peaks built meanwhile
/// are stored) is the new size.
fn clear_peak_cache(this: &mut SettingsDialog, cx: &mut Context<SettingsDialog>) {
    this.fields.clearing = true;
    cx.notify();
    let cache = Peaks::cache(cx);
    let cleared = cx.background_executor().spawn(async move {
        cache
            .clear()
            .map_err(|e| Error::from(AppError::PeakCacheNotCleared { error: e.to_string() }))
            .map(|()| cache.size())
    });
    cx.spawn(async move |this, cx| {
        let cleared = cleared.await;
        let _ = this.update(cx, |this, cx| {
            this.fields.clearing = false;
            match cleared {
                Ok(left) => this.fields.peak_size = Some(left),
                Err(e) => this.store.update(cx, |store, cx| store.fail(e, cx)),
            }
            cx.notify();
        });
    })
    .detach();
}

/// Fills `panel` with its tab.
pub fn fill(
    this: &mut SettingsDialog,
    panel: &mut Panel,
    window: &mut Window,
    cx: &mut Context<SettingsDialog>,
) {
    match panel.tab() {
        SettingsTab::Device => device_tab(this, panel, window, cx),
        SettingsTab::Show => show_tab(this, panel, window, cx),
        SettingsTab::Ui => ui_tab(this, panel, window, cx),
        SettingsTab::Media => media_tab(this, panel, window, cx),
        SettingsTab::Inputs => super::inputs::inputs_tab(this, panel, window, cx),
        SettingsTab::Routing => super::routing::routing_tab(this, panel, window, cx),
        SettingsTab::Timecode => super::timecode_tab::timecode_tab(this, panel, window, cx),
        SettingsTab::Keys => super::keys_tab::keys_tab(this, panel, window, cx),
        SettingsTab::Redundancy => super::redundancy_tab::redundancy_tab(this, panel, window, cx),
        SettingsTab::Midi => super::ports::midi_tab(this, panel, window, cx),
        SettingsTab::Osc => super::ports::osc_tab(this, panel, window, cx),
        SettingsTab::Remote => super::remote_tab::remote_tab(this, panel, window, cx),
        SettingsTab::Library => super::library_tab::library_tab(this, panel, window, cx),
    }
}

/// A select at most [`SELECT_WIDTH`] wide that writes into the draft.
pub(super) fn draft_select<T: Clone + PartialEq + 'static>(
    id: &'static str,
    choices: Vec<Choice<T>>,
    value: &T,
    disabled: bool,
    name: String,
    write: impl Fn(&mut SettingsDialog, T, &mut Context<SettingsDialog>) + 'static,
    cx: &mut Context<SettingsDialog>,
) -> AnyElement {
    let this = cx.weak_entity();
    let select = select(id, choices, value, disabled, name, move |value, _, cx| {
        let _ = this.update(cx, |this, cx| {
            write(this, value, cx);
            cx.notify();
        });
    });
    div().w_full().max_w(space(SELECT_WIDTH)).child(select).into_any_element()
}

/// A switch that writes into the draft.
pub(super) fn draft_switch(
    id: &'static str,
    checked: bool,
    label: String,
    write: impl Fn(&mut LocalSettings, bool) + 'static,
    window: &mut Window,
    cx: &mut Context<SettingsDialog>,
) -> AnyElement {
    draft_switch_with(id, checked, false, label, write, window, cx)
}

/// A [`draft_switch`] that may be `disabled`.
pub(super) fn draft_switch_with(
    id: &'static str,
    checked: bool,
    disabled: bool,
    label: String,
    write: impl Fn(&mut LocalSettings, bool) + 'static,
    window: &mut Window,
    cx: &mut Context<SettingsDialog>,
) -> AnyElement {
    let this = cx.weak_entity();
    let toggle = switch_field(
        id,
        checked,
        disabled,
        label,
        move |checked, _, cx| {
            let _ = this.update(cx, |this, cx| {
                write(&mut this.draft, checked);
                cx.notify();
            });
        },
        window,
        cx,
    );
    div().pt(space(1.5)).flex().child(toggle).into_any_element()
}

/// A short field for a whole number over `min..=max`.
pub(super) fn short_field(
    input: &Entity<InputState>,
    label: String,
    min: u32,
    max: Option<u32>,
) -> gpui_kit::Div {
    short_field_with(input, false, label, min, max)
}

/// A [`short_field`] that may be `disabled`.
pub(super) fn short_field_with(
    input: &Entity<InputState>,
    disabled: bool,
    label: String,
    min: u32,
    max: Option<u32>,
) -> gpui_kit::Div {
    let field = text_input(input, disabled).aria_label(SharedString::from(label));
    div().w(space(24.0)).child(stepping(input, min, max, field))
}

/// A control with hints under it.
pub(super) fn with_hints(control: AnyElement, hints: impl IntoIterator<Item = AnyElement>) -> AnyElement {
    div().flex().flex_col().gap(space(1.5)).child(control).children(hints).into_any_element()
}

/// A hint that ends in a link to another tab: `before` it, its title and a full stop.
pub(super) fn tab_link(
    id: &'static str,
    before: String,
    tab: SettingsTab,
    cx: &mut Context<SettingsDialog>,
) -> AnyElement {
    let link = link(id, tab.title(), text::XS, true)
        .on_click(cx.listener(move |this, _, window, cx| this.open_tab(tab, window, cx)));
    div()
        .flex()
        .flex_wrap()
        .items_baseline()
        .gap_x(space(1.0))
        .text(text::XS)
        .text_color(rgb(color::MUTED_FOREGROUND))
        .child(div().max_w_full().min_w_0().child(before))
        .child(div().flex().child(link).child("."))
        .into_any_element()
}

/// A 7 px dot that says something of a tab or a row: that it was changed, that something is wrong.
pub(super) fn dot(id: ElementId, colour: u32, label: String) -> impl IntoElement {
    div()
        .id(id)
        .role(Role::Image)
        .aria_label(SharedString::from(label))
        .flex_none()
        .size(px(7.0))
        .rounded(radius::FULL)
        .bg(rgb(colour))
        .test_support()
}

/// Starts the group of the show's busses or inputs: a list that belongs to the show and has a dialog of its own (`kind`),
/// which the link `set_up` at the title's right opens over the settings.
pub(super) fn list_group(
    this: &SettingsDialog,
    panel: &mut Panel,
    title: String,
    (id, set_up): (&'static str, String),
    kind: DialogKind,
) {
    panel.group_with(Some(title), Some(Badge::Show), None);
    panel.aside(|| {
        let store = this.store.clone();
        link(id, set_up, text::XS, true)
            .on_click(move |_, _, cx| store.update(cx, |store, cx| store.open_dialog(kind, cx)))
            .into_any_element()
    });
}

/// A status bar: a [`status_dot`] and the text (`text::XS`, `fg_2`) in a box on `panel_2`, bordered in `stop_line` on a
/// failure.
pub(super) fn status_bar(status: Status, content: impl IntoElement) -> AnyElement {
    let failed = status == Status::Error;
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(space(2.5))
        .rounded(radius::LG)
        .border_1()
        .border_color(rgb(if failed { color::STOP_LINE } else { color::LINE }))
        .bg(rgb(color::PANEL_2))
        .px(space(3.0))
        .py(space(2.5))
        .text(text::XS)
        .text_color(rgb(color::FG_2))
        .child(status_dot(status))
        .child(div().flex_1().min_w_0().child(content))
        .into_any_element()
}

/// Host, device, channel count and buffer size; disk underruns and the keep-alive signal.
fn device_tab(
    this: &mut SettingsDialog,
    panel: &mut Panel,
    window: &mut Window,
    cx: &mut Context<SettingsDialog>,
) {
    // What of the view the tab reads (the whole view, with every cue, is not copied).
    let store = this.store.read(cx);
    let is_open = store.show.is_some();
    let of = store.settings_view();
    let view = View {
        settings: of.settings.clone(),
        audio: of.audio.clone(),
        audio_frames: of.audio_frames,
        audio_error: of.audio_error.clone(),
        ..View::default()
    };
    panel.description(t!("device.description"));
    let status = || match &view.audio_error {
        Some(error) => status_bar(
            Status::Error,
            div()
                .text_color(rgb(color::STOP_SOFT))
                .child(t!("device.unavailable", error = detail_text(error))),
        ),
        None => {
            let mut running = format!(
                "{} · {} Hz · {}",
                t!("device.running"),
                view.audio.sample_rate,
                t!("header.channels", count = view.audio.channels)
            );
            let mut requested = None;
            if let Some(frames) = view.audio_frames {
                let latency = AudioSetup::latency(frames, &view);
                running = format!("{running} · {}", t!("device.frames", frames = frames, latency = latency));
                if let Some(wanted) = view.settings.buffer_frames
                    && wanted != frames
                    && view.audio.host != "JACK"
                {
                    requested = Some(
                        div()
                            .text_color(rgb(color::FADE_SOFT))
                            .child(format!("· {}", t!("device.requested", frames = wanted))),
                    );
                }
            }
            status_bar(
                Status::Running,
                div()
                    .flex()
                    .flex_wrap()
                    .gap(space(1.0))
                    .child(div().max_w_full().min_w_0().child(running))
                    .children(requested),
            )
        }
    };
    // (Only a show opens the device.)
    if is_open {
        panel.status(status);
    }
    let draft = this.draft.clone();
    panel.group(None);

    let label = t!("device.host");
    panel.row(label.clone(), t!("device.host_keywords"), || {
        draft_select(
            "settings-host",
            this.setup.host_choices(&draft),
            &draft.host.clone().unwrap_or_default(),
            false,
            label,
            |this, host, cx| {
                AudioSetup::set_host(&mut this.draft, &host);
                this.load_devices(cx);
            },
            cx,
        )
    });

    let label = t!("midi_fields.device");
    panel.row(label.clone(), t!("device.device_keywords"), || {
        let device = draft_select(
            "settings-device",
            this.setup.device_choices(&draft, &view),
            &draft.device.clone().unwrap_or_default(),
            this.setup.loading,
            label,
            |this, device, _| {
                let setup = this.setup.clone();
                setup.set_device(&mut this.draft, &device);
            },
            cx,
        );
        let reload = ghost("settings-reload-devices", !this.setup.loading)
            .with_icon(crate::assets::Icon::ArrowClockwise, 19.2, t!("device.reload"))
            .with_tip(Tip::new(t!("device.reload_tip")))
            .on_click(cx.listener(|this, _, _, cx| this.load_devices(cx)));
        div()
            .flex()
            .w_full()
            .max_w(space(SELECT_WIDTH))
            .items_center()
            .gap(space(1.0))
            // The selected device's full description.
            .child(div().id("settings-device-tip").flex_1().min_w_0().child(device).when_some(
                this.setup.selected_device(&draft).map(|device| device_detail(&device.description)),
                |this, detail| this.with_tip(Tip::new(detail)),
            ))
            .child(reload)
            .into_any_element()
    });

    let label = t!("device.channels");
    panel.row(label.clone(), t!("device.channels_keywords"), || {
        let input = &this.fields.channels;
        show_placeholder(input, t!("device.default"), window, cx);
        show_live(input, channels_text(draft.channels), window, cx);
        let note = if this.setup.too_many_channels(&draft, &view) {
            let count = this.setup.main_max(&draft, &view).unwrap_or(0);
            warning(t!("device.only_channels", count = count))
        } else {
            let known = this
                .setup
                .selected_device(&draft)
                .and_then(|device| device.default_config.as_ref())
                .map(default_config)
                .or_else(|| is_open.then(|| t!("device.currently", count = view.audio.channels)));
            let max = this.setup.main_max(&draft, &view).map(|max| t!("device.up_to", count = max));
            hint(known.into_iter().chain(max).collect::<Vec<_>>().join(" · "))
        };
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(space(2.5))
            .child(short_field(
                input,
                label,
                u32::from(MIN_CHANNELS),
                this.setup.main_max(&draft, &view).map(u32::from),
            ))
            .child(note)
            .into_any_element()
    });

    let label = t!("device.buffer");
    panel.row(label.clone(), t!("device.buffer_keywords"), || {
        let sets = this.setup.host_sets_buffer(&draft);
        let select = draft_select(
            "settings-buffer",
            this.setup.buffer_choices(&draft, &view),
            &this.setup.buffer_value(&draft),
            sets,
            label,
            |this, frames, _| AudioSetup::set_buffer(&mut this.draft, &frames),
            cx,
        );
        with_hints(select, sets.then(|| hint(t!("device.jack_buffer")).into_any_element()))
    });

    panel.row(t!("device.underruns"), t!("device.underruns_keywords"), || {
        let toggle = draft_switch(
            "settings-underruns",
            draft.underrun_warning,
            t!("device.underrun_warning"),
            |draft, on| draft.underrun_warning = on,
            window,
            cx,
        );
        with_hints(toggle, [hint(t!("device.underruns_hint")).into_any_element()])
    });

    panel.row(t!("device.keep_alive"), t!("device.keep_alive_keywords"), || {
        let toggle = draft_switch(
            "settings-keep-alive",
            draft.keep_alive_signal,
            t!("device.keep_alive_signal"),
            |draft, on| draft.keep_alive_signal = on,
            window,
            cx,
        );
        let level = draft.keep_alive_level_db;
        this.fields.keep_alive.update(cx, |slider, cx| {
            slider.set_name(t!("device.keep_alive_level"), cx);
            slider.show(level, level, !draft.keep_alive_signal, window, cx);
        });
        let slider = div().w_full().max_w(space(SELECT_WIDTH)).child(this.fields.keep_alive.clone());
        with_hints(toggle, [slider.into_any_element(), hint(t!("device.keep_alive_hint")).into_any_element()])
    });
}

/// The button of a curve of the draft, for a fade of `secs`.
fn settings_curve(
    this: &SettingsDialog,
    id: &'static str,
    name: String,
    secs: f64,
    of: fn(&mut LocalSettings) -> &mut FadeCurve,
    cx: &Context<SettingsDialog>,
) -> AnyElement {
    let curve = of(&mut this.draft.clone()).clone();
    let spec = CurveSpec {
        way: Way::Out,
        name: name.into(),
        secs: Some(secs),
        floor_db: floor_of(&this.store, cx),
        default: of(&mut LocalSettings::default()).clone(),
        compact: false,
    };
    let (writes, reads) = (cx.entity().downgrade(), cx.entity().downgrade());
    let hooks = CurveHooks::new(
        move |curve, cx| {
            let _ = writes.update(cx, |this, cx| {
                *of(&mut this.draft) = curve;
                cx.notify();
            });
        },
        move |cx| Some(of(&mut reads.upgrade()?.read(cx).draft.clone()).clone()),
    );
    curve_button(id, spec, Some(curve), false, hooks, &this.store).into_any_element()
}

/// Times and safeguards during the performance.
fn show_tab(
    this: &mut SettingsDialog,
    panel: &mut Panel,
    window: &mut Window,
    cx: &mut Context<SettingsDialog>,
) {
    let fade_all = settings_curve(
        this,
        "settings-fade-all-curve",
        t!("curve.fade_all"),
        this.draft.fade_all,
        |settings| &mut settings.fade_all_curve,
        cx,
    );
    let panic = settings_curve(
        this,
        "settings-panic-curve",
        t!("curve.panic"),
        this.draft.panic_fade,
        |settings| &mut settings.panic_curve,
        cx,
    );
    let mut seconds =
        |panel: &mut Panel, at: usize, keywords: String, curve: Option<AnyElement>, note: Option<String>| {
            let which = SECONDS[at];
            let field = this.fields.seconds[at].clone();
            let value = *which.of(&mut this.draft);
            panel.row(which.label(), keywords, || {
                let word = which.at_zero();
                let shown = Some(value).filter(|value| word.is_none() || *value != 0.0);
                field.update(cx, |field, cx| {
                    field.set_name(which.name(), cx);
                    field.configure(which.spec(), None, word.unwrap_or_default().into(), window, cx);
                    field.show(shown, false, window, cx);
                });
                let control = div()
                    .flex()
                    .items_center()
                    .gap(space(2.0))
                    .child(div().w(space(24.0)).child(field))
                    // No unit after a word.
                    .children(shown.map(|_| hint("s")))
                    .children(curve)
                    .into_any_element();
                with_hints(control, note.map(|note| hint(note).into_any_element()))
            });
        };
    panel.group(Some(t!("show_tab.fade_panic")));
    seconds(panel, 0, t!("show_tab.fade_keywords"), Some(fade_all), Some(t!("show_tab.fade_hint")));
    seconds(panel, 1, t!("show_tab.panic_keywords"), Some(panic), Some(t!("show_tab.panic_hint")));
    panel.group(Some(t!("show_tab.protection")));
    seconds(panel, 2, t!("show_tab.lockout_keywords"), None, None);
    seconds(panel, 3, t!("show_tab.warning_keywords"), None, Some(t!("show_tab.warning_hint")));
    let resets = this.draft.go_resets_at_end;
    panel.group(Some(t!("show_tab.end")));
    panel.row(t!("show_tab.go_at_end"), t!("show_tab.go_at_end_keywords"), || {
        let toggle = draft_switch(
            "settings-go-resets",
            resets,
            t!("show_tab.go_resets"),
            |draft, on| draft.go_resets_at_end = on,
            window,
            cx,
        );
        with_hints(toggle, [hint(t!("show_tab.go_resets_hint")).into_any_element()])
    });
}

/// How the program starts, reacts to the mouse and Esc and warns about a lost focus.
fn ui_tab(
    this: &mut SettingsDialog,
    panel: &mut Panel,
    window: &mut Window,
    cx: &mut Context<SettingsDialog>,
) {
    let draft = this.draft.clone();
    panel.group(None);

    let label = t!("ui_tab.language");
    panel.row(label.clone(), t!("ui_tab.language_keywords"), || {
        let choices = std::iter::once(Choice::new(jq_i18n::AUTO.to_owned(), t!("ui_tab.language_auto")))
            .chain(LANGUAGES.iter().map(|(code, name)| Choice::new((*code).to_owned(), *name)))
            .collect();
        draft_select(
            "settings-language",
            choices,
            &draft.language,
            false,
            label,
            |this, language, _| this.draft.language = language,
            cx,
        )
    });

    let label = t!("ui_tab.startup");
    panel.row(label.clone(), t!("ui_tab.startup_keywords"), || {
        let choices = vec![
            Choice::new(OpenLast::Off, t!("ui_tab.open_off")),
            Choice::new(OpenLast::Last, t!("ui_tab.open_last")),
            Choice::new(OpenLast::Ask, t!("ui_tab.open_ask")),
        ];
        draft_select(
            "settings-startup",
            choices,
            &draft.open_last,
            false,
            label,
            |this, open, _| this.draft.open_last = open,
            cx,
        )
    });

    let label = t!("ui_tab.wheel");
    panel.row(label.clone(), t!("ui_tab.wheel_keywords"), || {
        let choices = vec![
            Choice::new(WheelMode::Scroll, t!("ui_tab.wheel_scroll")),
            Choice::new(WheelMode::Selection, t!("ui_tab.wheel_selection")),
            Choice::new(WheelMode::Playhead, t!("ui_tab.wheel_playhead")),
        ];
        draft_select(
            "settings-wheel",
            choices,
            &draft.wheel,
            false,
            label,
            |this, wheel, _| this.draft.wheel = wheel,
            cx,
        )
    });

    let label = t!("ui_tab.escape");
    panel.row(label.clone(), t!("ui_tab.escape_keywords"), || {
        let choices = vec![
            Choice::new(EscapeMode::StopAll, t!("ui_tab.escape_panic")),
            Choice::new(EscapeMode::CloseFirst, t!("ui_tab.escape_close")),
        ];
        let select = draft_select(
            "settings-escape",
            choices,
            &draft.escape,
            false,
            label,
            |this, escape, _| this.draft.escape = escape,
            cx,
        );
        let note = tab_link("settings-open-keys", t!("ui_tab.escape_hint"), SettingsTab::Keys, cx);
        with_hints(select, [note])
    });

    panel.row(t!("ui_tab.focus"), t!("ui_tab.focus_keywords"), || {
        draft_switch(
            "settings-focus-warning",
            draft.focus_warning,
            t!("ui_tab.focus_warning"),
            |draft, on| draft.focus_warning = on,
            window,
            cx,
        )
    });

    panel.row(t!("ui_tab.updates"), t!("ui_tab.updates_keywords"), || {
        let toggle = draft_switch(
            "settings-check-updates",
            draft.check_updates,
            t!("ui_tab.check_updates"),
            |draft, on| draft.check_updates = on,
            window,
            cx,
        );
        with_hints(toggle, [hint(t!("ui_tab.updates_hint")).into_any_element()])
    });
}

/// How the media files are watched for changes, and the waveform peak cache of this machine. The cache applies at
/// once, not on "Apply": nothing of the draft is involved.
fn media_tab(
    this: &mut SettingsDialog,
    panel: &mut Panel,
    window: &mut Window,
    cx: &mut Context<SettingsDialog>,
) {
    let watch = this.draft.media_watch;
    panel.group(Some(t!("media_tab.changes")));
    let label = t!("media_tab.watch");
    panel.row(label.clone(), t!("media_tab.watch_keywords"), || {
        let choices = vec![
            Choice::new(WatchMode::Events, t!("media_tab.events")),
            Choice::new(WatchMode::Poll, t!("media_tab.poll")),
        ];
        let select = draft_select(
            "settings-watch",
            choices,
            &watch,
            false,
            label,
            |this, watch, _| this.draft.media_watch = watch,
            cx,
        );
        with_hints(select, [hint(t!("media_tab.watch_hint")).into_any_element()])
    });

    panel.group(Some(t!("media_tab.preload")));
    panel.row(t!("media_tab.preload_memory"), t!("media_tab.preload_keywords"), || {
        let value = this.draft.preload_memory_mb;
        let field = this.fields.preload.clone();
        field.update(cx, |field, cx| {
            field.set_name(format!("{} (MB)", t!("media_tab.preload_memory")), cx);
            field.show(Some(value.into()), false, window, cx);
        });
        let control = div()
            .flex()
            .items_center()
            .gap(space(2.0))
            .child(div().w(space(24.0)).child(field))
            .child(hint("MB"))
            .into_any_element();
        let preload = this.store.read(cx).state.preload;
        let needed = (preload.needed_mb > 0).then(|| {
            let short = preload.starts + preload.left_out > 0;
            let needed = t!("media_tab.preload_needed", size = preload.needed_mb);
            hint(if short { format!("{needed} {}", t!("media_tab.preload_short")) } else { needed })
                .into_any_element()
        });
        with_hints(control, [hint(t!("media_tab.preload_hint")).into_any_element()].into_iter().chain(needed))
    });

    panel.group(Some(t!("media_tab.waveforms")));
    let (size, clearing) = (this.fields.peak_size, this.fields.clearing);
    panel.row_with(t!("media_tab.peak_cache"), t!("media_tab.peak_keywords"), Some(Badge::Now), || {
        let size_text = size.map_or_else(|| "\u{2026}".to_owned(), megabytes);
        let shown = t!("media_tab.cache_size", size = size_text, max = megabytes(CACHE_LIMIT));
        let fraction = size.unwrap_or(0) as f64 / CACHE_LIMIT as f64;
        let clear = outline("settings-clear-peaks", !clearing && size != Some(0))
            .small(t!("media_tab.clear"))
            .on_click(cx.listener(|this, _, _, cx| clear_peak_cache(this, cx)));
        div()
            .flex()
            .flex_col()
            .gap(space(1.5))
            .child(div().pt(space(1.5)).text(text::XS).text_color(rgb(color::FG_2)).child(shown))
            .child(
                fill_bar(space(1.5), radius::FULL, [Part::standing(fraction, rgb(color::PRIMARY))])
                    .w_full()
                    .max_w(space(SELECT_WIDTH)),
            )
            .child(div().flex().child(clear))
            .into_any_element()
    });
}
