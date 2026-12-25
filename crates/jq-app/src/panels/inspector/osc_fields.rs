//! The device and messages of an OSC cue.

use gpui_kit::prelude::*;
use gpui_kit::{App, ElementId, Entity, SharedString, Window, div};
use jq_core::osc::{args_text, typed_args};
use jq_show::{CueKind, NetDevice, OscMessage};

use super::edit::patch;
use super::midi_fields::remove_button;
use super::rows::{FieldGroup, FieldRow, Rows, Setter, text_field};
use crate::dialogs::DialogKind;
use crate::i18n::t;
use crate::store::Store;
use crate::theme::{space, text};
use crate::widgets::{Choice, commit_typing, hint, link, outline, select};

/// The devices to send to: none, then each as "name (host:port)".
pub fn device_choices(devices: &[NetDevice]) -> Vec<Choice<String>> {
    [Choice::new(String::new(), t!("osc_fields.no_device"))]
        .into_iter()
        .chain(devices.iter().map(|device| {
            Choice::new(device.id.clone(), format!("{} ({}:{})", device.name, device.host, device.port))
        }))
        .collect()
}

/// Changes the messages of the edited OSC cue.
fn change_messages(setter: &Setter, change: impl Fn(&mut Vec<OscMessage>) + 'static, cx: &mut App) {
    setter.set(
        patch(move |cue| {
            if let CueKind::Osc(osc) = &mut cue.kind {
                change(&mut osc.messages);
            }
        }),
        false,
        cx,
    );
}

/// Changes the message `at` of the edited OSC cue.
fn set_message(setter: &Setter, at: usize, change: impl Fn(&mut OscMessage) + 'static, cx: &mut App) {
    let change = move |messages: &mut Vec<OscMessage>| {
        if let Some(message) = messages.get_mut(at) {
            change(message);
        }
    };
    change_messages(setter, change, cx);
}

/// The device group and the messages group of one OSC cue.
pub fn osc_fields(
    device: Option<&str>,
    messages: &[OscMessage],
    devices: &[NetDevice],
    store: &Entity<Store>,
    rows: &Rows,
    window: &mut Window,
    cx: &mut App,
) -> Vec<FieldGroup> {
    let name: SharedString = t!("midi_fields.device").into();
    let device_select = select(
        "select-osc-device",
        device_choices(devices),
        &device.unwrap_or_default().to_owned(),
        rows.locked,
        name.clone(),
        rows.setter.write(|cue, device: &String| {
            if let CueKind::Osc(osc) = &mut cue.kind {
                osc.device = (!device.is_empty()).then(|| device.clone());
            }
        }),
    );
    let create = devices.is_empty().then(|| {
        let store = store.clone();
        div().flex().child(
            link("osc-create-devices", t!("osc_fields.create_devices"), text::XS, !rows.locked).on_click(
                move |_, _, cx| store.update(cx, |store, cx| store.open_dialog(DialogKind::Devices, cx)),
            ),
        )
    });
    let device_group = FieldGroup::new(name)
        .row(FieldRow::new(t!("osc_fields.send_to")).child(device_select).children(create));

    let lines: Vec<_> = messages
        .iter()
        .enumerate()
        .map(|(i, message)| {
            let address = text_field(
                &format!("osc-{i}-address"),
                t!("osc_fields.address", number = i + 1).into(),
                window,
                cx,
            );
            let args = text_field(
                &format!("osc-{i}-args"),
                t!("osc_fields.args", number = i + 1).into(),
                window,
                cx,
            );
            let setter = rows.setter.clone();
            address.update(cx, |address, cx| {
                address.on_change(move |typed, _, cx| {
                    let typed = typed.trim().to_owned();
                    set_message(&setter, i, move |message| message.address = typed.clone(), cx)
                });
                address.configure(SharedString::default(), true, window, cx);
                address.show(&message.address, rows.locked, window, cx);
            });
            let setter = rows.setter.clone();
            args.update(cx, |args, cx| {
                args.on_change(move |typed, _, cx| {
                    let parsed = typed_args(&typed);
                    set_message(&setter, i, move |message| message.args = parsed.clone(), cx)
                });
                args.configure(t!("osc_fields.no_args"), true, window, cx);
                args.show(&args_text(&message.args), rows.locked, window, cx);
            });
            let setter = rows.setter.clone();
            let remove =
                remove_button(ElementId::NamedInteger("osc-remove".into(), i as u64), i, rows.locked)
                    .on_click(move |_, window, cx| {
                        // What is typed in another message belongs to it, not to the one that takes its place.
                        commit_typing(window, cx);
                        let remove = move |messages: &mut Vec<OscMessage>| {
                            if i < messages.len() {
                                messages.remove(i);
                            }
                        };
                        change_messages(&setter, remove, cx)
                    });
            div()
                .flex()
                .items_center()
                .gap(space(2.0))
                .child(div().flex_1().min_w_0().child(address))
                .child(div().flex_1().min_w_0().child(args))
                .child(remove)
        })
        .collect();
    let setter = rows.setter.clone();
    let add = outline("osc-add", !rows.locked).small(t!("midi_fields.add")).on_click(move |_, _, cx| {
        let add = |messages: &mut Vec<OscMessage>| {
            messages.push(OscMessage { address: "/".into(), args: Vec::new() });
        };
        change_messages(&setter, add, cx)
    });
    let messages_group = FieldGroup::new(t!("inspector.tab.messages")).row(
        FieldRow::bare().child(hint(t!("osc_fields.hint"))).children(lines).child(div().flex().child(add)),
    );
    vec![device_group, messages_group]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn devices_are_named_with_their_address() {
        let desk = NetDevice {
            id: "desk".into(),
            name: "Desk".into(),
            host: "10.0.0.2".into(),
            port: 8000,
            template: None,
        };
        let choices = device_choices(&[desk]);
        assert_eq!(choices.len(), 2);
        assert_eq!(choices[0].value, "");
        assert_eq!(choices[1].label.as_ref(), "Desk (10.0.0.2:8000)");
    }
}
