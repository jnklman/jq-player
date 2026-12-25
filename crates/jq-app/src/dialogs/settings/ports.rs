//! The MIDI tab (input and output port, MSC device ID; the learned bindings are in the keys tab) and the OSC tab (the
//! port this machine listens on and whom it takes OSC from, the commands it takes, and its own addresses of the show's
//! devices).

use std::collections::HashMap;

use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Context, Entity, Focusable, SharedString, Subscription, Window, div, rgb};

use super::SettingsDialog;
use super::search::{Badge, Panel, SettingsTab};
use super::tabs::{
    SELECT_WIDTH, draft_checkbox, draft_select, live_input, show_live, status_bar, with_hints,
};
use crate::audio_setup::positive_or_none;
use crate::errors::detail_text;
use crate::i18n::t;
use crate::theme::{StyleExt, color, font, space, text};
use crate::widgets::{
    Choice, Status, address_only, hint, kbd, link, show_placeholder, stepping, text_input, with_missing,
};

/// The addresses OSC takes (`jq_core::osc::incoming`; the README says what each does), shown as they are typed, with
/// `|` between alternatives. Other programs' names for the same are left out.
const OSC_COMMANDS: [&str; 42] = [
    "/go",
    "/go/{No.}",
    "/stop",
    "/panic",
    "/fade",
    "/fade/{s}",
    "/pause|resume|pausetoggle",
    "/oops",
    "/reset",
    "/reset/edits",
    "/loadAt|startAt {s}",
    "/playhead/next|previous|{No.}",
    "/playhead/nextscene|previousscene|running",
    "/cue/{No.}/go|start|restart|playhead",
    "/cue/{No.}/stop|pause|resume|pausetoggle",
    "/cue/{No.}/fade",
    "/cue/{No.}/fade/{s}",
    "/cue/{No.}/exitloop|keep|cancelfollow",
    "/cue/{No.}/preview",
    "/cue/{No.}/armed 1|0",
    "/cue/{No.}/armed/toggle",
    "/cue/{No.}/volume {dB} {s}",
    "/cue/{No.}/pan {-1…1} {s}",
    "/cue/{No.}/rate {%} {s}",
    "/cue/{No.}/transpose {±n} {s}",
    "/cue/{No.}/reset {s}",
    "/cue/{No.}/position {s}",
    "/cue/{No.}/mark {n}",
    "/cue/{No.}/volume|pan|rate|…/+|- {n}",
    "/cue/{No.}/loadAt|startAt {s}",
    "/cue/selected|playhead|running/…",
    "/cue/2*/…",
    "/cue_id/{ID}/…",
    "/stopwatch/{Name}/start|stop|reset|restart",
    "/bus/{Name}/volume {dB} {s}",
    "/bus/{Name}/volume/+|- {n}",
    "/bus/{Name}/mute 1|0",
    "/bus/{Name}/mute/toggle",
    "/bus/{Name}/reset",
    "/board/press/{Page}/{Cell}",
    "/board/fade|stop",
    "/board/page/next|previous|{Page}",
];

/// The MIDI and OSC tabs' fields, and the MIDI ports found when the dialog opened.
pub struct PortFields {
    pub(super) msc: Entity<InputState>,
    pub(super) osc_listen: Entity<InputState>,
    pub(super) osc_text_listen: Entity<InputState>,
    /// One per address OSC may come from, and an empty one for the next (made when first shown).
    pub(super) osc_allowed: Vec<AddressField>,
    /// Per device of the show, its address on this machine (made when first shown).
    pub(super) hosts: HashMap<String, Entity<InputState>>,
    inputs: Vec<String>,
    outputs: Vec<String>,
}

/// A whole number from 0 typed into a field, an MSC device ID up to 126; anything else is none (off, as 0 is a device
/// ID).
fn id_or_none(text_: &str) -> Option<u8> {
    let text_ = text_.trim();
    if text_.is_empty() || !text_.chars().all(|character| character.is_ascii_digit()) {
        return None;
    }
    text_.parse().ok().filter(|id| *id <= 126)
}

fn number_text<T: ToString>(number: Option<T>) -> String {
    number.map(|number| number.to_string()).unwrap_or_default()
}

/// One field of the addresses OSC may come from, and what writes it into the draft.
pub(super) struct AddressField {
    pub(super) input: Entity<InputState>,
    _typed: Subscription,
}

impl AddressField {
    fn new(window: &mut Window, cx: &mut Context<SettingsDialog>) -> Self {
        let input = cx.new(|cx| address_only(InputState::new(window, cx)));
        let typed = cx.subscribe(&input, |this, _, event: &InputEvent, cx| match event {
            InputEvent::Change => {
                this.draft.osc_allowed = typed_addresses(&this.fields.ports.osc_allowed, cx);
                cx.notify();
            }
            // One left empty goes.
            InputEvent::Blur => cx.notify(),
            _ => {}
        });
        Self { input, _typed: typed }
    }

    fn text(&self, cx: &App) -> String {
        self.input.read(cx).value().trim().to_owned()
    }
}

/// What the fields hold, the empty ones left out.
fn typed_addresses(fields: &[AddressField], cx: &App) -> Vec<String> {
    fields.iter().map(|field| field.text(cx)).filter(|address| !address.is_empty()).collect()
}

/// Brings the address fields in line: they show `allowed` (unless one is being typed into), the last one is empty, for
/// the next address, and no other is once it is left.
fn arrange_addresses(
    fields: &mut Vec<AddressField>,
    allowed: &[String],
    window: &mut Window,
    cx: &mut Context<SettingsDialog>,
) {
    let focused =
        |field: &AddressField, window: &Window, cx: &App| field.input.focus_handle(cx).is_focused(window);
    if typed_addresses(fields, cx) != allowed && !fields.iter().any(|field| focused(field, window, cx)) {
        fields.clear();
        for address in allowed {
            let field = AddressField::new(window, cx);
            field.input.update(cx, |input, cx| input.set_value(address.clone(), window, cx));
            fields.push(field);
        }
    }
    let mut after = fields.len();
    fields.retain(|field| {
        after -= 1;
        after == 0 || !field.text(cx).is_empty() || focused(field, window, cx)
    });
    if fields.last().is_none_or(|field| !field.text(cx).is_empty()) {
        fields.push(AddressField::new(window, cx));
    }
}

impl PortFields {
    pub fn new(
        subscriptions: &mut Vec<Subscription>,
        window: &mut Window,
        cx: &mut Context<SettingsDialog>,
    ) -> Self {
        let msc = live_input(
            |draft, typed| draft.msc_device = id_or_none(typed),
            |draft| number_text(draft.msc_device),
            subscriptions,
            window,
            cx,
        );
        let osc_listen = live_input(
            |draft, typed| draft.osc_listen = positive_or_none(typed),
            |draft| number_text(draft.osc_listen),
            subscriptions,
            window,
            cx,
        );
        let osc_text_listen = live_input(
            |draft, typed| draft.osc_text_listen = positive_or_none(typed),
            |draft| number_text(draft.osc_text_listen),
            subscriptions,
            window,
            cx,
        );
        Self {
            msc,
            osc_listen,
            osc_text_listen,
            osc_allowed: Vec::new(),
            hosts: HashMap::new(),
            inputs: Vec::new(),
            outputs: Vec::new(),
        }
    }
}

/// Lists the MIDI ports off the UI thread; a failure is an error notice and leaves the lists empty.
pub fn load_ports(cx: &mut Context<SettingsDialog>) {
    let listing = cx.background_executor().spawn(async move {
        let inputs = jq_midi::input_ports()?;
        let outputs = jq_midi::output_ports()?;
        Ok::<_, jq_i18n::Detail>((inputs, outputs))
    });
    cx.spawn(async move |this, cx| {
        let listed = listing.await;
        let _ = this.update(cx, |this, cx| {
            match listed {
                Ok((inputs, outputs)) => {
                    this.fields.ports.inputs = inputs;
                    this.fields.ports.outputs = outputs;
                }
                Err(e) => this.store.update(cx, |store, cx| store.fail(e, cx)),
            }
            cx.notify();
        });
    })
    .detach();
}

/// The ports to choose from ("" is none); a stored one no longer there stays, named as not found.
fn port_choices(ports: &[String], none: String, current: Option<&String>) -> Vec<Choice<String>> {
    let choices = std::iter::once(Choice::new(String::new(), none))
        .chain(ports.iter().map(|port| Choice::new(port.clone(), port.clone())))
        .collect();
    let label = t!("device.not_found", name = current.map(String::as_str).unwrap_or_default());
    with_missing(choices, current.filter(|port| !port.is_empty()), label)
}

/// A short number field over `min..=max`.
fn short_field(input: &Entity<InputState>, label: String, (min, max): (u32, u32)) -> AnyElement {
    div()
        .w(space(24.0))
        .child(stepping(
            input,
            min,
            Some(max),
            text_input(input, false).aria_label(SharedString::from(label)),
        ))
        .into_any_element()
}

/// A text in `stop_soft`.
fn failed(text_: String) -> AnyElement {
    div().text_color(rgb(color::STOP_SOFT)).child(text_).into_any_element()
}

pub fn midi_tab(
    this: &mut SettingsDialog,
    panel: &mut Panel,
    window: &mut Window,
    cx: &mut Context<SettingsDialog>,
) {
    let Some((midi, applied)) = this
        .store
        .read(cx)
        .show
        .as_ref()
        .map(|show| (show.view.midi.clone(), show.view.settings.midi_in.clone()))
    else {
        return;
    };
    let draft = this.draft.clone();

    panel.note(|| {
        let keys = link("settings-midi-keys", SettingsTab::Keys.title(), text::XS, true)
            .on_click(cx.listener(|this, _, window, cx| this.open_tab(SettingsTab::Keys, window, cx)));
        div()
            .flex()
            .flex_wrap()
            .items_baseline()
            .gap_x(space(1.0))
            .text(text::XS)
            .text_color(rgb(color::MUTED_FOREGROUND))
            .child(div().max_w_full().min_w_0().child(t!("midi_tab.bindings_before")))
            .child(div().flex().child(keys).child("."))
            .into_any_element()
    });
    panel.status(|| {
        let status = if midi.error.is_some() || midi.out_error.is_some() {
            Status::Error
        } else if midi.port.is_some() || midi.out.is_some() {
            Status::Running
        } else {
            Status::Off
        };
        let input = match (&midi.error, &midi.port) {
            (Some(error), _) => failed(t!("midi_tab.status_input_error", error = detail_text(error))),
            (None, Some(port)) => t!("midi_tab.status_input", name = port.as_str()).into_any_element(),
            (None, None) => t!("midi_tab.status_no_input").into_any_element(),
        };
        let output = match (&midi.out_error, &midi.out) {
            (Some(error), _) => failed(t!("midi_tab.status_output_error", error = detail_text(error))),
            (None, Some(port)) => t!("midi_tab.status_output", name = port.as_str()).into_any_element(),
            (None, None) => t!("midi_tab.status_no_output").into_any_element(),
        };
        status_bar(
            status,
            div()
                .flex()
                .flex_wrap()
                .gap_x(space(1.0))
                .child(div().max_w_full().min_w_0().child(input))
                .child("·")
                .child(div().max_w_full().min_w_0().child(output)),
        )
    });

    panel.group(Some(t!("midi_tab.input")));
    panel.row(t!("midi_tab.port"), t!("midi_tab.input_keywords"), || {
        let choices = port_choices(&this.fields.ports.inputs, t!("midi_tab.no_midi"), draft.midi_in.as_ref());
        let select = draft_select(
            "settings-midi-input",
            choices,
            &draft.midi_in.clone().unwrap_or_default(),
            false,
            t!("midi_tab.input_label"),
            |this, port, _| this.draft.midi_in = Some(port).filter(|port| !port.is_empty()),
            cx,
        );
        let note = (draft.midi_in != applied).then(|| hint(t!("midi_tab.opens_on_apply")).into_any_element());
        with_hints(select, note)
    });
    panel.row(t!("midi_tab.msc_id"), "MIDI Show Control".into(), || {
        let input = &this.fields.ports.msc;
        show_placeholder(input, t!("common.off"), window, cx);
        show_live(input, number_text(draft.msc_device), window, cx);
        with_hints(
            short_field(input, t!("midi_tab.msc_id"), (0, 126)),
            [hint(t!("midi_tab.msc_hint")).into_any_element()],
        )
    });

    panel.group(Some(t!("midi_tab.output")));
    panel.row(t!("midi_tab.out_port"), t!("midi_tab.output_keywords"), || {
        let choices =
            port_choices(&this.fields.ports.outputs, t!("midi_tab.no_output"), draft.midi_out.as_ref());
        draft_select(
            "settings-midi-output",
            choices,
            &draft.midi_out.clone().unwrap_or_default(),
            false,
            t!("midi_tab.output_label"),
            |this, port, _| this.draft.midi_out = Some(port).filter(|port| !port.is_empty()),
            cx,
        )
    });
}

pub fn osc_tab(
    this: &mut SettingsDialog,
    panel: &mut Panel,
    window: &mut Window,
    cx: &mut Context<SettingsDialog>,
) {
    let Some((osc, devices)) =
        this.store.read(cx).show.as_ref().map(|show| (show.view.osc.clone(), show.view.show.devices.clone()))
    else {
        return;
    };
    let draft = this.draft.clone();

    panel.status(|| {
        if let Some((port, error)) = osc.packets.error.as_ref().or(osc.text.error.as_ref()) {
            let error = t!("notice.osc_listen_failed", port = port, error = detail_text(error));
            return status_bar(Status::Error, failed(t!("osc_tab.error_retry", error = error)));
        }
        match (osc.packets.listening, osc.text.listening) {
            (Some(port), Some(text)) => {
                status_bar(Status::Running, t!("osc_tab.listening_both", port = port, text = text))
            }
            (Some(port), None) => status_bar(Status::Running, t!("osc_tab.listening", port = port)),
            (None, Some(port)) => status_bar(Status::Running, t!("osc_tab.listening_text", port = port)),
            (None, None) => status_bar(Status::Off, t!("osc_tab.not_listening")),
        }
    });

    panel.group(Some(t!("osc_tab.receive")));
    panel.row(t!("midi_tab.port"), t!("osc_tab.port_keywords"), || {
        let input = &this.fields.ports.osc_listen;
        show_placeholder(input, t!("common.off"), window, cx);
        show_live(input, number_text(draft.osc_listen), window, cx);
        short_field(input, t!("osc_tab.port_label"), (1, 65535))
    });
    panel.row(t!("osc_tab.text_port"), t!("osc_tab.text_port_keywords"), || {
        let input = &this.fields.ports.osc_text_listen;
        show_placeholder(input, t!("common.off"), window, cx);
        show_live(input, number_text(draft.osc_text_listen), window, cx);
        short_field(input, t!("osc_tab.text_port_label"), (1, 65535))
    });
    panel.row(t!("osc_tab.senders"), t!("osc_tab.senders_keywords"), || {
        let check = draft_checkbox(
            "settings-osc-allow-only",
            draft.osc_allow_only,
            t!("osc_tab.allow_only"),
            |draft, on| draft.osc_allow_only = on,
            cx,
        );
        if !draft.osc_allow_only {
            return check;
        }
        let fields = &mut this.fields.ports.osc_allowed;
        arrange_addresses(fields, &draft.osc_allowed, window, cx);
        let mut inputs = Vec::new();
        for (index, AddressField { input, .. }) in fields.iter().enumerate() {
            let label = t!("osc_tab.allowed_label", number = index + 1);
            inputs
                .push(text_input(input, false).font_family(font::MONO).aria_label(SharedString::from(label)));
        }
        let list = div()
            .w(space(48.0))
            .max_w_full()
            .flex()
            .flex_col()
            .gap(space(1.5))
            .children(inputs)
            .into_any_element();
        with_hints(check, [list, hint(t!("osc_tab.allowed_hint")).into_any_element()])
    });
    panel.row(t!("osc_tab.commands"), t!("osc_tab.commands_keywords"), || {
        div()
            .flex()
            .flex_wrap()
            .gap(space(1.5))
            .pt(space(1.0))
            .children(OSC_COMMANDS.map(kbd))
            .into_any_element()
    });

    if devices.is_empty() {
        return;
    }
    panel.group_with(Some(t!("osc_tab.device_addresses")), Some(Badge::Show), None);
    for device in &devices {
        panel.row(device.name.clone(), t!("osc_tab.device_keywords"), || {
            let input = match this.fields.ports.hosts.get(&device.id) {
                Some(input) => input.clone(),
                None => {
                    let input = cx.new(|cx| InputState::new(window, cx));
                    let id = device.id.clone();
                    // Written as typed; emptied, the show's address applies again.
                    this.fields.subscriptions.push(cx.subscribe(
                        &input,
                        move |this, input, event: &InputEvent, cx| {
                            if let InputEvent::Change = event {
                                let typed = input.read(cx).value().trim().to_owned();
                                if typed.is_empty() {
                                    this.draft.osc_hosts.remove(&id);
                                } else {
                                    this.draft.osc_hosts.insert(id.clone(), typed);
                                }
                                cx.notify();
                            }
                        },
                    ));
                    this.fields.ports.hosts.insert(device.id.clone(), input.clone());
                    input
                }
            };
            let placeholder =
                t!("osc_tab.from_show", address = format!("{}:{}", device.host, device.port).as_str());
            show_placeholder(&input, placeholder, window, cx);
            show_live(&input, draft.osc_hosts.get(&device.id).cloned().unwrap_or_default(), window, cx);
            let label = t!("osc_tab.address_on_machine", name = device.name.as_str());
            div()
                .w_full()
                .max_w(space(SELECT_WIDTH))
                .child(
                    text_input(&input, false).font_family(font::MONO).aria_label(SharedString::from(label)),
                )
                .into_any_element()
        });
    }
}

#[cfg(test)]
mod tests {
    use jq_core::osc::{Named, decode_text, incoming};
    use jq_show::{BoardAction, BoardButton, BoardPage, Cell, Cue, Show, Stopwatch};

    use super::*;

    /// `text` with each of its alternatives (`a|b`) by itself.
    fn each(text: &str) -> Vec<String> {
        let Some(bar) = text.find('|') else { return vec![text.to_owned()] };
        let start = text[..bar].rfind(['/', ' ']).map_or(0, |at| at + 1);
        let end = text[bar..].find(['/', ' ']).map_or(text.len(), |at| bar + at);
        let rest = each(&text[end..]);
        let one = |word: &str| rest.iter().map(move |rest| format!("{word}{rest}")).collect::<Vec<_>>();
        text[start..end].split('|').flat_map(one).map(|rest| format!("{}{rest}", &text[..start])).collect()
    }

    /// The list says nothing that a sender would find not to work.
    #[test]
    fn every_command_listed_is_understood() {
        let mut show = Show::default();
        let mut cue = Cue::new(jq_show::CueKind::Wait(jq_show::WaitCue { duration: 1.0 }));
        cue.number = "2".into();
        let id = cue.id;
        show.cues = vec![cue];
        show.stopwatches = vec![Stopwatch { id: "w".into(), name: "Act".into(), countdown: None }];
        let mut page = BoardPage::new("Page".into());
        page.buttons = vec![BoardButton::action(Cell::new(0, 0), BoardAction::Go)];
        show.soundboard = vec![page];
        let cues = [id];
        let named = Named { playhead: Some(id), active: &|| cues.to_vec(), selected: Some(&cues) };
        let mut read = 0;
        for command in OSC_COMMANDS.iter().flat_map(|command| each(command)) {
            // `…` for other properties, or for anything done to a cue.
            if command.contains("/…/") {
                continue;
            }
            let typed = command.replace("/…", "/stop").replace("{No.}", "2");
            let typed = typed.replace("{ID}", &id.0.to_string()).replace("{Name}", "Main");
            let typed = typed.replace("/stopwatch/Main", "/stopwatch/Act");
            let typed = typed.replace("{Page}", "1").replace("{Cell}", "1");
            // What is left are numbers.
            let mut typed = typed;
            while let Some((from, to)) = typed.find('{').zip(typed.find('}')) {
                typed.replace_range(from..=to, "1");
            }
            let message = decode_text(typed.as_bytes()).remove(0);
            assert_eq!(incoming(&show, &named, &message.0, &message.1).len(), 1, "{command}: {typed}");
            read += 1;
        }
        assert!(read > 70, "{read}");
    }

    #[test]
    fn an_msc_id_is_a_whole_number_up_to_126() {
        assert_eq!(id_or_none(" 0 "), Some(0));
        assert_eq!(id_or_none("126"), Some(126));
        assert_eq!(id_or_none("127"), None);
        assert_eq!(id_or_none("1.5"), None);
        assert_eq!(id_or_none(""), None);
    }

    #[test]
    fn a_stored_port_that_is_gone_stays_a_choice() {
        let ports = vec!["Launchpad".to_owned()];
        let none = port_choices(&ports, "none".into(), None);
        assert_eq!(none.iter().map(|choice| choice.value.as_str()).collect::<Vec<_>>(), ["", "Launchpad"]);
        let gone = "nanoKONTROL".to_owned();
        let kept = port_choices(&ports, "none".into(), Some(&gone));
        assert_eq!(kept.len(), 3);
        assert_eq!(kept[2].value, gone);
    }
}
