//! The show's network devices (`DevicesDialog.svelte`), the targets of OSC cues: edited as a whole in a draft and
//! applied as one undo step (`set_devices`). A row per device: its name, address (mono), port and remove button;
//! "+ Device" adds a lighting desk at 192.168.1.20:8000. Every device needs an address and a whole port from 1 to
//! 65535. In show mode everything is disabled.

use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::*;
use gpui_kit::{
    App, Context, DismissEvent, Entity, EventEmitter, FocusHandle, Render, ScrollHandle, SharedString,
    Subscription, TestSupportExt, WeakEntity, Window, div, px,
};
use jq_backend::backend::Request;
use jq_backend::session::EditOp;
use jq_show::{DeviceTemplateRef, NetDevice};

use super::edit::{Draft, edit_footer, leave};
use crate::assets::Icon;
use crate::i18n::t;
use crate::input::parse_number;
use crate::layout::Mode;
use crate::store::Store;
use crate::theme::{StyleExt, space};
use crate::widgets::{
    DialogHost, DialogView, HoverBar, close_button, dialog_body, dialog_box, dialog_header, field, ghost,
    hint, icon, outline, outline_content, text_input,
};

/// `max-w-140`.
const WIDTH: gpui_kit::Pixels = px(560.0);

/// A new device's address and port.
const NEW_HOST: &str = "192.168.1.20";
const NEW_PORT: u16 = 8000;

/// The port typed: a whole number from 1 to 65535 (`Number.isInteger(port) && 1 <= port <= 65535`).
fn typed_port(text: &str) -> Option<u16> {
    parse_number(text)
        .filter(|port| port.fract() == 0.0 && (1.0..=65535.0).contains(port))
        .map(|port| port as u16)
}

/// A device of the draft.
struct Row {
    id: String,
    name: Entity<InputState>,
    host: Entity<InputState>,
    port: Entity<InputState>,
    /// Kept as it was: the dialog doesn't show it.
    template: Option<DeviceTemplateRef>,
    _subscriptions: [Subscription; 3],
}

pub struct DevicesDialog {
    store: Entity<Store>,
    host: WeakEntity<DialogHost>,
    /// The devices it was opened with.
    initial: Vec<NetDevice>,
    rows: Vec<Row>,
    close: FocusHandle,
    saving: bool,
    scroll: ScrollHandle,
    bar: HoverBar,
    _observe: Subscription,
}

impl EventEmitter<DismissEvent> for DevicesDialog {}

impl DevicesDialog {
    pub fn new(
        store: Entity<Store>,
        host: WeakEntity<DialogHost>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let initial =
            store.read(cx).show.as_ref().map(|show| show.view.show.devices.clone()).unwrap_or_default();
        let rows = initial.iter().map(|device| Self::row(device.clone(), window, cx)).collect();
        let observe = cx.observe(&store, |_, _, cx| cx.notify());
        Self {
            store,
            host,
            initial,
            rows,
            close: cx.focus_handle(),
            saving: false,
            scroll: ScrollHandle::new(),
            bar: HoverBar::default(),
            _observe: observe,
        }
    }

    fn row(device: NetDevice, window: &mut Window, cx: &mut Context<Self>) -> Row {
        let input = |value: String, window: &mut Window, cx: &mut Context<Self>| {
            cx.new(|cx| InputState::new(window, cx).default_value(value))
        };
        let name = input(device.name, window, cx);
        let host = input(device.host, window, cx);
        let port = input(device.port.to_string(), window, cx);
        let changed = |input: &Entity<InputState>, cx: &mut Context<Self>| {
            cx.subscribe(input, |_, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            })
        };
        let subscriptions = [changed(&name, cx), changed(&host, cx), changed(&port, cx)];
        Row { id: device.id, name, host, port, template: device.template, _subscriptions: subscriptions }
    }

    /// The draft as the show keeps it; `None` while a port is not one.
    fn draft_devices(&self, cx: &App) -> Option<Vec<NetDevice>> {
        self.rows
            .iter()
            .map(|row| {
                Some(NetDevice {
                    id: row.id.clone(),
                    name: row.name.read(cx).value().to_string(),
                    host: row.host.read(cx).value().to_string(),
                    port: typed_port(row.port.read(cx).value().as_ref())?,
                    template: row.template.clone(),
                })
            })
            .collect()
    }

    fn draft(&self, cx: &App) -> Draft {
        let devices = self.draft_devices(cx);
        Draft {
            dirty: devices.as_ref() != Some(&self.initial),
            valid: devices.is_some_and(|devices| devices.iter().all(|device| !device.host.trim().is_empty())),
            locked: self.locked(cx),
            saving: self.saving,
            stays: false,
        }
    }

    fn locked(&self, cx: &App) -> bool {
        self.store.read(cx).show.as_ref().is_some_and(|show| show.mode() == Mode::Show)
    }

    fn add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let device = NetDevice {
            id: jq_backend::remote::clients::random_hex(4),
            name: t!("devices.default_name"),
            host: NEW_HOST.into(),
            port: NEW_PORT,
            template: None,
        };
        let row = Self::row(device, window, cx);
        self.rows.push(row);
        cx.notify();
    }

    fn remove(&mut self, id: &str, cx: &mut Context<Self>) {
        self.rows.retain(|row| row.id != id);
        cx.notify();
    }

    fn cancel(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(DismissEvent);
    }

    /// Sends the draft; done, the dialog closes, refused, the refusal shows as a notice and the dialog stays.
    fn apply(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        if !self.draft(cx).can_apply() {
            return;
        }
        let Some(devices) = self.draft_devices(cx) else {
            return;
        };
        self.saving = true;
        let op = EditOp::SetDevices { devices };
        let answer = self.store.read(cx).request(|reply| Request::Edit(Box::new(op), reply), cx);
        cx.spawn(async move |this, cx| {
            let result = answer.await;
            let _ = this.update(cx, |this, cx| {
                this.saving = false;
                match result {
                    Some(Ok(_)) => cx.emit(DismissEvent),
                    Some(Err(e)) => this.store.update(cx, |store, cx| store.fail(&e, cx)),
                    None => {}
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn row_view(&self, i: usize, row: &Row, locked: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let name = row.name.read(cx).value().to_string();
        let id = row.id.clone();
        // `grid-cols-[2fr_2fr_1fr_auto]`: the fields share the row 2 : 2 : 1.
        let column = |element: gpui_kit::Div, grow: f32| {
            let mut element = element.min_w_0().flex_basis(px(0.0));
            element.style().flex_grow = Some(grow);
            element
        };
        div()
            .id(("device-row", i))
            .flex()
            .items_end()
            .gap(space(2.0))
            .child(column(
                field(
                    t!("devices.name"),
                    text_input(&row.name, locked).aria_label(SharedString::from(t!("devices.name"))),
                ),
                2.0,
            ))
            .child(column(
                field(
                    t!("devices.address"),
                    text_input(&row.host, locked)
                        .mono()
                        .aria_label(SharedString::from(t!("devices.address"))),
                ),
                2.0,
            ))
            .child(column(
                field(
                    t!("devices.port"),
                    text_input(&row.port, locked).aria_label(SharedString::from(t!("devices.port"))),
                ),
                1.0,
            ))
            .child(
                ghost(("device-remove", i), !locked)
                    .size(space(7.0))
                    .flex_none()
                    .rounded(crate::theme::radius::MD)
                    .accessibility_label(t!("devices.remove", name = name.as_str()))
                    .on_click(cx.listener(move |this, _, _, cx| this.remove(&id, cx)))
                    .child(div().flex().child(icon(Icon::X, px(19.2)))),
            )
            .test_support()
    }
}

impl DialogView for DevicesDialog {
    fn label(&self, _: &App) -> SharedString {
        t!("devices.title").into()
    }

    fn initial_focus(&self, _: &App) -> FocusHandle {
        self.close.clone()
    }

    fn request_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        leave(self.draft(cx), &self.host, Self::apply, window, cx);
    }
}

impl Render for DevicesDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let draft = self.draft(cx);
        let locked = draft.locked;
        let rows: Vec<_> = self
            .rows
            .iter()
            .enumerate()
            .map(|(i, row)| self.row_view(i, row, locked, cx).into_any_element())
            .collect();
        let content = div()
            .flex()
            .flex_col()
            .gap(space(3.0))
            .p(space(4.0))
            .child(hint(t!("devices.text")))
            .when(rows.is_empty(), |this| {
                this.child(hint(t!("devices.none")).id("devices-none").test_support())
            })
            .children(rows)
            .child(
                div().flex().child(
                    outline("device-add", !locked)
                        .accessibility_label(t!("devices.add"))
                        .on_click(cx.listener(|this, _, window, cx| this.add(window, cx)))
                        .child(outline_content().child(t!("devices.add"))),
                ),
            );
        let body = dialog_body(&self.scroll, |this: &mut Self| &mut this.bar, &self.bar, content, cx);
        dialog_box("devices-dialog", WIDTH, window)
            .child(
                dialog_header(t!("devices.title")).child(
                    close_button(&self.close)
                        .on_click(cx.listener(|this, _, window, cx| this.request_close(window, cx))),
                ),
            )
            .child(body)
            .child(edit_footer(draft, t!("devices.invalid_tip"), Self::cancel, Self::apply, cx))
            .test_support()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::Receiver;

    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{TestAppContext, WindowHandle};
    use jq_backend::channel::Backend;

    use super::*;
    use crate::model::{ShowModel, View};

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
