//! The show's network devices, the targets of OSC cues ([`RowsDialog`], `set_devices`). A row per device: its name,
//! address (mono) and port; "+ Device" adds a lighting desk at 192.168.1.20:8000. Every device needs an address and a
//! whole port from 1 to 65535.

use gpui_kit::component::input::InputState;
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Context, Entity, SharedString, Subscription, Window, div, px};
use jq_backend::session::EditOp;
use jq_show::{DeviceTemplateRef, NetDevice, Show};

use super::rows::{DraftRow, Look, RowsDialog, follow_typing};
use crate::i18n::t;
use crate::input::parse_number;
use crate::theme::StyleExt;
use crate::widgets::{digits_only, field, text_input};

/// A new device's address and port.
const NEW_HOST: &str = "192.168.1.20";
const NEW_PORT: u16 = 8000;

/// The port typed: a whole number from 1 to 65535.
fn typed_port(text: &str) -> Option<u16> {
    parse_number(text)
        .filter(|port| port.fract() == 0.0 && (1.0..=65535.0).contains(port))
        .map(|port| port as u16)
}

pub type DevicesDialog = RowsDialog<DeviceRow>;

/// A device of the draft.
pub struct DeviceRow {
    id: String,
    name: Entity<InputState>,
    host: Entity<InputState>,
    port: Entity<InputState>,
    /// Kept as it was: the dialog doesn't show it.
    template: Option<DeviceTemplateRef>,
    _subscriptions: [Subscription; 3],
}

impl DraftRow for DeviceRow {
    type Item = NetDevice;

    fn look() -> Look {
        Look {
            dialog: "devices-dialog",
            width: px(560.0),
            title: t!("devices.title"),
            text: t!("devices.text"),
            empty: Some(("devices-none", t!("devices.none"))),
            row: "device-row",
            remove: "device-remove",
            add: "device-add",
            add_label: t!("devices.add"),
            invalid_tip: t!("devices.invalid_tip"),
        }
    }

    fn items(show: &Show) -> &[NetDevice] {
        &show.devices
    }

    fn edit(devices: Vec<NetDevice>) -> EditOp {
        EditOp::SetDevices { devices }
    }

    fn new(device: NetDevice, window: &mut Window, cx: &mut Context<DevicesDialog>) -> Self {
        let name = cx.new(|cx| InputState::new(window, cx).default_value(device.name));
        let host = cx.new(|cx| InputState::new(window, cx).default_value(device.host));
        let port =
            cx.new(|cx| digits_only(InputState::new(window, cx).default_value(device.port.to_string())));
        let subscriptions = [&name, &host, &port].map(|input| follow_typing(input, cx));
        Self { id: device.id, name, host, port, template: device.template, _subscriptions: subscriptions }
    }

    fn added(_: &[Self], _: &App) -> NetDevice {
        NetDevice {
            id: jq_backend::random::random_hex(4),
            name: t!("devices.default_name"),
            host: NEW_HOST.into(),
            port: NEW_PORT,
            template: None,
        }
    }

    fn id(&self) -> &str {
        &self.id
    }

    fn name(&self) -> &Entity<InputState> {
        &self.name
    }

    /// `None` while the port is not one.
    fn item(&self, cx: &App) -> Option<NetDevice> {
        Some(NetDevice {
            id: self.id.clone(),
            name: self.name.read(cx).value().to_string(),
            host: self.host.read(cx).value().to_string(),
            port: typed_port(self.port.read(cx).value().as_ref())?,
            template: self.template.clone(),
        })
    }

    fn is_valid(device: &NetDevice) -> bool {
        !device.host.trim().is_empty()
    }

    fn remove_label(name: &str) -> String {
        t!("devices.remove", name = name)
    }

    fn fields(&self, _: usize, locked: bool, _: &mut Context<DevicesDialog>) -> Vec<AnyElement> {
        // The fields share the row 2 : 2 : 1, the button after them.
        let column = |label: String, input: &Entity<InputState>, mono: bool, grow: f32| {
            let input = text_input(input, locked).when(mono, |this| this.mono());
            let mut column = div().min_w_0().flex_basis(px(0.0));
            column.style().flex_grow = Some(grow);
            column.child(field(label.clone(), input.aria_label(SharedString::from(label)))).into_any_element()
        };
        vec![
            column(t!("devices.name"), &self.name, false, 2.0),
            column(t!("devices.address"), &self.host, true, 2.0),
            column(t!("devices.port"), &self.port, false, 1.0),
        ]
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::Receiver;

    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{TestAppContext, WeakEntity, WindowHandle};
    use jq_backend::backend::Request;
    use jq_backend::channel::Backend;

    use super::*;
    use crate::model::{ShowModel, View};
    use crate::store::Store;

    fn desk() -> NetDevice {
        NetDevice {
            id: "desk".into(),
            name: "Desk".into(),
            host: "10.0.0.5".into(),
            port: 7000,
            template: None,
        }
    }

    fn dialog(
        cx: &mut TestAppContext,
        devices: Vec<NetDevice>,
        show_mode: bool,
    ) -> (WindowHandle<DevicesDialog>, Receiver<Request>) {
        crate::theme::init_test(cx);
        let (tx, rx) = std::sync::mpsc::channel();
        let mut view = View::default();
        view.show.devices = devices;
        view.settings.show_mode = show_mode;
        let store = cx.new(|_| Store::new(Backend::new(tx), Some(ShowModel::new(view))));
        let window =
            cx.add_window(|window, cx| DevicesDialog::new(store, WeakEntity::new_invalid(), window, cx));
        (window, rx)
    }

    fn edits(rx: &Receiver<Request>) -> Vec<EditOp> {
        rx.try_iter()
            .filter_map(|request| match request {
                Request::Edit(op, _) => Some(*op),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_port_is_a_whole_number_from_1_to_65535() {
        assert_eq!(typed_port("8000"), Some(8000));
        assert_eq!(typed_port(" 1 "), Some(1));
        assert_eq!(typed_port("65535"), Some(65535));
        for bad in ["", "0", "65536", "80.5", "-1", "port"] {
            assert_eq!(typed_port(bad), None, "{bad}");
        }
    }

    /// Adds, edits and removes devices and applies it all as one edit.
    #[gpui_kit::test]
    fn edits_the_devices_and_applies_them_together(cx: &mut TestAppContext) {
        let (window, rx) = dialog(cx, vec![desk()], false);
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("devices-none").is_none());
            window.click("device-add", cx);
            window.render_frame(cx);
            assert!(window.try_find(("device-row", 1usize)).is_some());
        })
        .unwrap();
        window
            .update(cx, |dialog, window, cx| {
                assert!(dialog.draft(cx).dirty);
                dialog.rows[1].port.update(cx, |port, cx| port.set_value("9000", window, cx));
                dialog.rows[0].host.update(cx, |host, cx| host.set_value("10.0.0.6", window, cx));
            })
            .unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.click(("device-remove", 0usize), cx);
            window.render_frame(cx);
            window.click("dialog-apply", cx);
        })
        .unwrap();
        let ops = edits(&rx);
        cx.run_until_parked();
        let [EditOp::SetDevices { devices }] = &ops[..] else {
            panic!("one edit: {ops:?}");
        };
        let [device] = &devices[..] else {
            panic!("one device: {devices:?}");
        };
        assert_eq!(device.name, t!("devices.default_name"));
        assert_eq!((device.host.as_str(), device.port), (NEW_HOST, 9000));
    }

    /// A device without an address or with a port out of range can't be applied; an empty list says so.
    #[gpui_kit::test]
    fn every_device_needs_an_address_and_a_port(cx: &mut TestAppContext) {
        let (window, rx) = dialog(cx, Vec::new(), false);
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("devices-none").is_some());
            window.click("device-add", cx);
        })
        .unwrap();
        window
            .update(cx, |dialog, window, cx| {
                assert!(dialog.draft(cx).valid);
                dialog.rows[0].port.update(cx, |port, cx| port.set_value("70000", window, cx));
                assert!(!dialog.draft(cx).valid);
                dialog.rows[0].port.update(cx, |port, cx| port.set_value("8000", window, cx));
                dialog.rows[0].host.update(cx, |host, cx| host.set_value("", window, cx));
                assert!(!dialog.draft(cx).valid);
            })
            .unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.click("dialog-apply", cx);
        })
        .unwrap();
        assert!(edits(&rx).is_empty());
    }

    /// Show mode: nothing can be changed or applied.
    #[gpui_kit::test]
    fn show_mode_locks_it(cx: &mut TestAppContext) {
        let (window, rx) = dialog(cx, vec![desk()], true);
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.click("device-add", cx);
            window.click(("device-remove", 0usize), cx);
            window.click("dialog-apply", cx);
            window.render_frame(cx);
            assert!(window.try_find(("device-row", 0usize)).is_some());
            assert!(window.try_find(("device-row", 1usize)).is_none());
        })
        .unwrap();
        assert!(edits(&rx).is_empty());
    }
}
