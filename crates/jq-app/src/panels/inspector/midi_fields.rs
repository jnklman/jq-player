//! The messages of a MIDI cue (`MidiFields.svelte`), each in a box of its kind and values
//! (`MidiMessageFields.svelte`), and "+ Message".

use gpui_kit::prelude::*;
use gpui_kit::{App, ElementId, SharedString, Window, div, px};
use jq_show::{CueKind, MidiMessage, MscCommand};

use super::edit::patch;
use super::rows::{FieldGroup, FieldRow, Rows, Setter, number_field, small_button, text_field};
use crate::assets::Icon;
use crate::i18n::t;
use crate::midi::{MidiKind, kind_of, midi_kinds, midi_message_of, msc_commands};
use crate::theme::{color, radius, space};
use crate::widgets::{NumberSpec, Tip, TipExt, field, ghost, icon, select};

/// Changes the message `at` of the edited MIDI cue.
fn set_message(setter: &Setter, at: usize, change: impl Fn(&mut MidiMessage) + 'static, cx: &mut App) {
    setter.set(
        patch(move |cue| {
            if let CueKind::Midi(midi) = &mut cue.kind
                && let Some(message) = midi.messages.get_mut(at)
            {
                change(message);
            }
        }),
        false,
        cx,
    );
}

/// The group for one MIDI cue's `messages`; `out` is the open MIDI output's name.
pub fn midi_fields(
    messages: &[MidiMessage],
    out: Option<&str>,
    rows: &Rows,
    window: &mut Window,
    cx: &mut App,
) -> FieldGroup {
    let aside = match out {
        Some(name) => t!("midi_fields.to", name = name),
        None => t!("midi_fields.choose_output"),
    };
    let boxes: Vec<_> =
        messages.iter().enumerate().map(|(i, message)| message_box(i, message, rows, window, cx)).collect();
    let last = messages.last().cloned();
    let setter = rows.setter.clone();
    let add = small_button("midi-add", t!("midi_fields.add"), !rows.locked, cx).on_click(move |_, _, cx| {
        let added = midi_message_of(MidiKind::ProgramChange, last.as_ref());
        setter.set(
            patch(move |cue| {
                if let CueKind::Midi(midi) = &mut cue.kind {
                    midi.messages.push(added.clone());
                }
            }),
            false,
            cx,
        )
    });
    FieldGroup::new(t!("inspector.tab.messages"))
        .aside(aside)
        .row(FieldRow::bare().children(boxes).child(div().flex().child(add)))
}

/// A byte of a message (0 … 127 unless `min`/`max` say otherwise) as a labelled number field `width` wide.
#[allow(clippy::too_many_arguments)]
fn byte_field(
    at: usize,
    key: &str,
    label: SharedString,
    value: u8,
    range: (f64, f64),
    width: f32,
    rows: &Rows,
    write: impl Fn(&mut MidiMessage, u8) + Clone + 'static,
    window: &mut Window,
    cx: &mut App,
) -> gpui_kit::Div {
    let number = number_field(&format!("midi-{at}-{key}"), label.clone(), window, cx);
    let setter = rows.setter.clone();
    number.update(cx, |number, cx| {
        number.on_change(move |byte, _, cx| {
            if let Some(byte) = byte {
                let write = write.clone();
                set_message(&setter, at, move |message| write(message, byte as u8), cx);
            }
        });
        let spec =
            NumberSpec { min: Some(range.0), max: Some(range.1), step: 1.0, integer: true, optional: false };
        number.configure(spec, None, SharedString::default(), window, cx);
        number.show(Some(f64::from(value)), rows.locked, window, cx);
    });
    field(label, number).w(space(width))
}

/// One message in its box (`flex flex-wrap items-end gap-2 rounded-lg border border-line p-2`): the kind, its
/// values, the remove button.
fn message_box(
    at: usize,
    message: &MidiMessage,
    rows: &Rows,
    window: &mut Window,
    cx: &mut App,
) -> gpui_kit::Div {
    let setter = rows.setter.clone();
    let kind_label: SharedString = t!("layout.kind").into();
    let current = message.clone();
    let kind = select(
        ElementId::NamedInteger("midi-kind".into(), at as u64),
        midi_kinds(),
        &kind_of(message),
        rows.locked,
        kind_label.clone(),
        move |kind, _, cx| {
            let next = midi_message_of(kind, Some(&current));
            set_message(&setter, at, move |message| *message = next.clone(), cx);
        },
        cx,
    );
    let mut cells = vec![field(kind_label, kind).min_w(space(40.0)).flex_1()];
    match message {
        MidiMessage::Msc { device, command, cue, list } => {
            let device = byte_field(
                at,
                "device",
                t!("midi_fields.device").into(),
                *device,
                (0.0, 127.0),
                20.0,
                rows,
                |message, byte| {
                    if let MidiMessage::Msc { device, .. } = message {
                        *device = byte;
                    }
                },
                window,
                cx,
            );
            let device = div()
                .id(ElementId::NamedInteger("midi-device-tip".into(), at as u64))
                .child(device)
                .with_tip(Tip::new(t!("midi_fields.all")));
            let setter = rows.setter.clone();
            let command_label: SharedString = t!("midi_fields.command").into();
            let command = select(
                ElementId::NamedInteger("midi-command".into(), at as u64),
                msc_commands(),
                command,
                rows.locked,
                command_label.clone(),
                move |next: MscCommand, _, cx| {
                    set_message(
                        &setter,
                        at,
                        move |message| {
                            if let MidiMessage::Msc { command, .. } = message {
                                *command = next;
                            }
                        },
                        cx,
                    )
                },
                cx,
            );
            let cue_field = msc_text(
                at,
                "cue",
                t!("midi_fields.cue").into(),
                cue,
                t!("midi_fields.next"),
                rows,
                window,
                cx,
            );
            let list_field =
                msc_text(at, "list", t!("midi_fields.list").into(), list, String::new(), rows, window, cx);
            cells.push(div().child(device));
            cells.push(field(command_label, command).w(space(24.0)));
            cells.push(field(t!("midi_fields.cue"), cue_field).w(space(20.0)));
            cells.push(field(t!("midi_fields.list"), list_field).w(space(16.0)));
        }
        MidiMessage::ProgramChange { channel, .. }
        | MidiMessage::ControlChange { channel, .. }
        | MidiMessage::NoteOn { channel, .. }
        | MidiMessage::NoteOff { channel, .. } => {
            // Channels show from 1.
            cells.push(byte_field(
                at,
                "channel",
                t!("midi_fields.channel").into(),
                channel + 1,
                (1.0, 16.0),
                16.0,
                rows,
                |message, shown| {
                    if let MidiMessage::ProgramChange { channel, .. }
                    | MidiMessage::ControlChange { channel, .. }
                    | MidiMessage::NoteOn { channel, .. }
                    | MidiMessage::NoteOff { channel, .. } = message
                    {
                        *channel = shown.saturating_sub(1);
                    }
                },
                window,
                cx,
            ));
            let full = (0.0, 127.0);
            match message {
                // The raw program number 0 … 127, like a learned program trigger.
                MidiMessage::ProgramChange { program, .. } => cells.push(byte_field(
                    at,
                    "program",
                    t!("midi.program").into(),
                    *program,
                    full,
                    20.0,
                    rows,
                    |message, byte| {
                        if let MidiMessage::ProgramChange { program, .. } = message {
                            *program = byte;
                        }
                    },
                    window,
                    cx,
                )),
                MidiMessage::ControlChange { controller, value, .. } => {
                    cells.push(byte_field(
                        at,
                        "controller",
                        t!("midi.what.controller").into(),
                        *controller,
                        full,
                        20.0,
                        rows,
                        |message, byte| {
                            if let MidiMessage::ControlChange { controller, .. } = message {
                                *controller = byte;
                            }
                        },
                        window,
                        cx,
                    ));
                    cells.push(byte_field(
                        at,
                        "value",
                        t!("midi.what.value").into(),
                        *value,
                        full,
                        20.0,
                        rows,
                        |message, byte| {
                            if let MidiMessage::ControlChange { value, .. } = message {
                                *value = byte;
                            }
                        },
                        window,
                        cx,
                    ));
                }
                MidiMessage::NoteOn { note, .. } | MidiMessage::NoteOff { note, .. } => {
                    cells.push(byte_field(
                        at,
                        "note",
                        t!("midi.note").into(),
                        *note,
                        full,
                        20.0,
                        rows,
                        |message, byte| {
                            if let MidiMessage::NoteOn { note, .. } | MidiMessage::NoteOff { note, .. } =
                                message
                            {
                                *note = byte;
                            }
                        },
                        window,
                        cx,
                    ));
                    if let MidiMessage::NoteOn { velocity, .. } = message {
                        cells.push(byte_field(
                            at,
                            "velocity",
                            t!("midi_fields.velocity").into(),
                            *velocity,
                            (1.0, 127.0),
                            20.0,
                            rows,
                            |message, byte| {
                                if let MidiMessage::NoteOn { velocity, .. } = message {
                                    *velocity = byte;
                                }
                            },
                            window,
                            cx,
                        ));
                    }
                }
                MidiMessage::Msc { .. } => {}
            }
        }
    }
    let setter = rows.setter.clone();
    let remove = remove_button(ElementId::NamedInteger("midi-remove".into(), at as u64), at, rows.locked, cx)
        .on_click(move |_, _, cx| {
            setter.set(
                patch(move |cue| {
                    if let CueKind::Midi(midi) = &mut cue.kind
                        && at < midi.messages.len()
                    {
                        midi.messages.remove(at);
                    }
                }),
                false,
                cx,
            )
        });
    div()
        .flex()
        .flex_wrap()
        .items_end()
        .gap(space(2.0))
        .rounded(radius::LG)
        .border_1()
        .border_color(gpui_kit::rgb(color::LINE))
        .p(space(2.0))
        .children(cells)
        .child(remove)
}

/// The cue number or list of an MSC message, trimmed when sent.
#[allow(clippy::too_many_arguments)]
fn msc_text(
    at: usize,
    key: &'static str,
    name: SharedString,
    value: &str,
    placeholder: String,
    rows: &Rows,
    window: &mut Window,
    cx: &mut App,
) -> gpui_kit::Entity<crate::widgets::TextField> {
    let text_field = text_field(&format!("midi-{at}-{key}"), name, window, cx);
    let setter = rows.setter.clone();
    text_field.update(cx, |text_field, cx| {
        text_field.on_change(move |typed, _, cx| {
            let typed = typed.trim().to_owned();
            set_message(
                &setter,
                at,
                move |message| {
                    if let MidiMessage::Msc { cue, list, .. } = message {
                        let target = if key == "cue" { cue } else { list };
                        *target = typed.clone();
                    }
                },
                cx,
            )
        });
        text_field.configure(placeholder, false, window, cx);
        text_field.show(value, rows.locked, window, cx);
    });
    text_field
}

/// The ghost × that removes message `at` (`variant="ghost" size="icon-sm"`: `size-7 rounded-md text-base`).
pub fn remove_button(
    id: impl Into<ElementId>,
    at: usize,
    locked: bool,
    cx: &App,
) -> gpui_kit::component::button::Button {
    ghost(id, !locked, cx)
        .size(space(7.0))
        .flex_none()
        .rounded(radius::MD)
        .accessibility_label(t!("midi_fields.remove", number = at + 1))
        .child(icon(Icon::X, px(16.0 * 1.2)))
}
