//! The web remote tab (`RemoteTab.svelte`): whether the server runs and on which port (in the draft, applied with
//! the dialog), where devices find it, and the devices themselves; letting them in, their roles and removing them
//! apply at once, also in show mode (it is part of operating).

use std::sync::Arc;
use std::time::Duration;

use gpui_kit::component::input::InputState;
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, ClipboardItem, Context, Entity, Image, ImageFormat, Role, SharedString, Subscription, Window,
    div, img, rgb,
};
use jq_backend::remote::protocol::Role as ClientRole;
use jq_backend::remote::{self, RemoteAddress};
use jq_core::keys::KeyBinding;

use super::SettingsDialog;
use super::search::Panel;
use super::tabs::{Status, live_input, show_live, status_bar, with_hints};
use crate::assets::Icon;
use crate::audio_setup::positive_or_none;
use crate::i18n::t;
use crate::keys::key_text;
use crate::notices::notice_text;
use crate::problems::action_name;
use crate::theme::{StyleExt, color, font, radius, space, text};
use crate::widgets::{
    Choice, Tip, TipExt, checkbox, checkbox_with, destructive, hint, icon_button, outline_content, primary,
    select, text_input,
};

/// What the tab keeps between frames: the port field and where the server is found.
pub struct RemoteFields {
    pub(super) port: Entity<InputState>,
    /// The addresses at the port the server listens on, each with its QR code drawn once.
    pub(super) addresses: Vec<Address>,
    /// The port the addresses were asked for (`None`: the server is off); `None` before the first time.
    pub(super) asked: Option<Option<u16>>,
    /// The URL just copied, shown with a check for a moment ([`COPIED_FOR`]).
    pub(super) copied: Option<String>,
}

/// How long a copied URL shows its check.
const COPIED_FOR: Duration = Duration::from_millis(1500);

impl RemoteFields {
    pub fn new(
        subscriptions: &mut Vec<Subscription>,
        window: &mut Window,
        cx: &mut Context<SettingsDialog>,
    ) -> Self {
        // An entry that is not a port keeps the one before.
        let port = live_input(
            None,
            |draft, typed| draft.remote.port = positive_or_none(typed).unwrap_or(draft.remote.port),
            |draft| draft.remote.port.to_string(),
            subscriptions,
            window,
            cx,
        );
        Self { port, addresses: Vec::new(), asked: None, copied: None }
    }
}

/// Where the server is found: the URL, the network interface and the URL as a QR code.
#[derive(Clone)]
pub(super) struct Address {
    pub(super) url: String,
    pub(super) interface: String,
    pub(super) qr: Arc<Image>,
}

impl From<RemoteAddress> for Address {
    fn from(address: RemoteAddress) -> Self {
        let qr = Arc::new(Image::from_bytes(ImageFormat::Svg, address.qr_svg.into_bytes()));
        Self { url: address.url, interface: address.interface, qr }
    }
}

/// Asks for the addresses where the server listens at `port` (`remoteInfo`), off the UI thread; none while it is
/// off. A failure is an error notice.
fn ask_addresses(this: &mut SettingsDialog, port: Option<u16>, cx: &mut Context<SettingsDialog>) {
    this.fields.remote.asked = Some(port);
    let Some(port) = port else {
        this.fields.remote.addresses.clear();
        return;
    };
    let found = cx.background_executor().spawn(async move { remote::addresses(port) });
    cx.spawn(async move |this, cx| {
        let found = found.await;
        let _ = this.update(cx, |this, cx| {
            if this.fields.remote.asked != Some(Some(port)) {
                return;
            }
            match found {
                Ok(found) => {
                    this.fields.remote.addresses = found.into_iter().map(Address::from).collect();
                }
                Err(e) => this.store.update(cx, |store, cx| store.fail(&e, cx)),
            }
            cx.notify();
        });
    })
    .detach();
}

/// Puts `url` on the clipboard and shows the check on its button for a moment.
fn copy_url(this: &mut SettingsDialog, url: String, cx: &mut Context<SettingsDialog>) {
    cx.write_to_clipboard(ClipboardItem::new_string(url.clone()));
    this.fields.remote.copied = Some(url.clone());
    cx.notify();
    cx.spawn(async move |this, cx| {
        cx.background_executor().timer(COPIED_FOR).await;
        let _ = this.update(cx, |this, cx| {
            if this.fields.remote.copied.as_ref() == Some(&url) {
                this.fields.remote.copied = None;
                cx.notify();
            }
        });
    })
    .detach();
}

/// When a device was last there (`seen`).
fn seen(client: &remote::clients::ClientInfo) -> String {
    if client.connected > 0 {
        t!("remote_tab.connected", count = client.connected)
    } else {
        match client.last_seen {
            Some(at) => t!("remote_tab.last_seen", time = crate::format::date_time(at)),
            None => t!("remote_tab.not_seen"),
        }
    }
}

/// A device's own keys, e.g. "GO F1 · Stop all F2" (`ownKeys`); set on the device, reset here.
fn own_keys(keys: &[KeyBinding]) -> String {
    if keys.is_empty() {
        return t!("remote_tab.own_keys_none");
    }
    let list: Vec<String> = keys
        .iter()
        .map(|binding| format!("{} {}", action_name(binding.action), key_text(&binding.chord)))
        .collect();
    t!("remote_tab.own_keys", keys = list.join(" · "))
}

/// The `sm` buttons (`min-h-7 rounded-md px-2.5 text-xs`): the primary one and the destructive one.
fn small(button: gpui_kit::component::button::Button, label: String) -> gpui_kit::component::button::Button {
    let label: SharedString = label.into();
    button
        .min_h(space(7.0))
        .px(space(2.5))
        .rounded(radius::MD)
        .accessibility_label(label.clone())
        .child(outline_content().text(text::XS).child(label))
}

/// A checkbox (`pt-1.5`) that writes into the draft's remote settings.
fn draft_check(
    id: &'static str,
    checked: bool,
    label: String,
    write: impl Fn(&mut jq_core::RemoteSettings, bool) + 'static,
    cx: &mut Context<SettingsDialog>,
) -> AnyElement {
    let this = cx.weak_entity();
    div()
        .pt(space(1.5))
        .flex()
        .child(checkbox(id, checked, false, label, move |checked, _, cx| {
            let _ = this.update(cx, |this, cx| {
                write(&mut this.draft.remote, checked);
                cx.notify();
            });
        }))
        .into_any_element()
}

pub fn remote_tab(
    this: &mut SettingsDialog,
    panel: &mut Panel,
    window: &mut Window,
    cx: &mut Context<SettingsDialog>,
) {
    let status = this.store.read(cx).remote.clone();
    if this.fields.remote.asked != Some(status.listening) {
        ask_addresses(this, status.listening, cx);
    }
    let draft = this.draft.remote;
    let store = this.store.clone();

    panel.description(t!("remote_tab.description"));
    panel.status(|| match (&status.error, status.listening) {
        (Some(error), _) => {
            let notice = serde_json::to_value(error.sent()).unwrap_or_default();
            status_bar(Status::Error, div().text_color(rgb(color::STOP_SOFT)).child(notice_text(&notice)))
        }
        (None, Some(port)) => status_bar(Status::Running, t!("remote_tab.listening", port = port)),
        (None, None) => status_bar(Status::Off, t!("remote_tab.not_listening")),
    });

    panel.group(Some(t!("remote_tab.server")));
    panel.row(t!("remote_tab.enabled"), t!("remote_tab.enabled_keywords"), || {
        draft_check(
            "remote-enabled",
            draft.enabled,
            t!("remote_tab.enable"),
            |remote, on| remote.enabled = on,
            cx,
        )
    });
    panel.row(t!("midi_tab.port"), t!("remote_tab.port_keywords"), || {
        let input = &this.fields.remote.port;
        show_live(input, draft.port.to_string(), window, cx);
        div()
            .w(space(24.0))
            .child(text_input(input, false).aria_label(SharedString::from(t!("remote_tab.port_label"))))
            .into_any_element()
    });
    if !this.fields.remote.addresses.is_empty() {
        let addresses = this.fields.remote.addresses.clone();
        let copied = this.fields.remote.copied.clone();
        panel.row(t!("remote_tab.address"), t!("remote_tab.address_keywords"), || {
            // `figure`: the QR code `size-40 rounded-md bg-white`, under it the URL in mono and the interface.
            div()
                .flex()
                .flex_wrap()
                .gap(space(4.0))
                .pt(space(1.0))
                .children(addresses.into_iter().map(|address| {
                    let done = copied.as_ref() == Some(&address.url);
                    let copy = {
                        let url = address.url.clone();
                        let label =
                            if done { t!("remote_tab.url_copied") } else { t!("remote_tab.copy_url") };
                        icon_button(
                            gpui_kit::ElementId::Name(format!("remote-copy-{url}").into()),
                            if done { Icon::Check } else { Icon::Copy },
                            14.0,
                            true,
                            cx,
                        )
                        .size(space(5.0))
                        .accessibility_label(t!("remote_tab.copy_url"))
                        .with_tip(Tip::new(label))
                        .on_click(cx.listener(move |this, _, _, cx| copy_url(this, url.clone(), cx)))
                    };
                    div()
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap(space(1.5))
                        .child(
                            div()
                                .id(gpui_kit::ElementId::Name(format!("remote-qr-{}", address.url).into()))
                                .role(Role::Image)
                                .aria_label(SharedString::from(t!(
                                    "remote_tab.qr_of",
                                    url = address.url.as_str()
                                )))
                                .size(space(40.0))
                                .rounded(radius::MD)
                                .overflow_hidden()
                                .bg(rgb(0xffffff))
                                .child(img(address.qr).size_full()),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .items_center()
                                .text(text::XS)
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(space(1.0))
                                        .child(
                                            div()
                                                .font_family(font::MONO)
                                                .text_color(rgb(color::FG))
                                                .child(address.url),
                                        )
                                        .child(copy),
                                )
                                .child(
                                    div().text_color(rgb(color::MUTED_FOREGROUND)).child(address.interface),
                                ),
                        )
                }))
                .into_any_element()
        });
    }
    panel.row(t!("remote_tab.preview"), t!("remote_tab.preview_keywords"), || {
        let check = draft_check(
            "remote-preview-idle",
            draft.preview_idle_only,
            t!("remote_tab.preview_idle_only"),
            |remote, on| remote.preview_idle_only = on,
            cx,
        );
        with_hints(check, [hint(t!("remote_tab.preview_hint")).into_any_element()])
    });
    panel.row(t!("remote_tab.security"), t!("remote_tab.security_keywords"), || {
        hint(t!("remote_tab.security_hint")).pt(space(1.5)).into_any_element()
    });
    panel.row(t!("remote_tab.firewall"), t!("remote_tab.firewall_keywords"), || {
        hint(t!("remote_tab.firewall_hint")).pt(space(1.5)).into_any_element()
    });

    let (requests, known): (Vec<_>, Vec<_>) =
        status.clients.iter().cloned().partition(|client| client.role == ClientRole::Pending);
    if !requests.is_empty() {
        panel.group(Some(t!("remote_tab.requests")));
        for client in requests {
            panel.row(client.name.clone(), t!("remote_tab.device_keywords"), || {
                let id = client.id.clone();
                let button_id = |part: &str| gpui_kit::ElementId::Name(format!("remote-{part}-{id}").into());
                let call = |change: fn(&remote::Registry, &str) -> Result<(), jq_backend::error::Error>| {
                    let (store, id) = (store.clone(), client.id.clone());
                    move |_: &gpui_kit::ClickEvent, _: &mut Window, cx: &mut gpui_kit::App| {
                        store.update(cx, |store, cx| {
                            store.change_remote(|registry| change(registry, &id), cx)
                        });
                    }
                };
                let buttons = div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(space(2.0))
                    .child(
                        small(primary(button_id("view"), cx), t!("remote_tab.let_view"))
                            .on_click(call(|registry, id| registry.set_role(id, ClientRole::View))),
                    )
                    .child(
                        small(primary(button_id("control"), cx), t!("remote_tab.let_control"))
                            .on_click(call(|registry, id| registry.set_role(id, ClientRole::Control))),
                    )
                    .child(
                        small(destructive(button_id("decline"), true, cx), t!("remote_tab.decline"))
                            .on_click(call(|registry, id| registry.remove(id))),
                    )
                    .into_any_element();
                let mut note = client.address.clone().unwrap_or_default();
                if client.known_name {
                    note = format!("{note} · {}", t!("remote_tab.known_name"));
                }
                with_hints(buttons, [hint(note).into_any_element()])
            });
        }
    }

    panel.group_with(Some(t!("remote_tab.devices")), None, Some(t!("remote_tab.devices_hint")));
    if known.is_empty() {
        panel.empty(t!("remote_tab.no_devices"));
    }
    for client in known {
        panel.row(client.name.clone(), t!("remote_tab.device_keywords"), || {
            let id = client.id.clone();
            let element = |part: &str| gpui_kit::ElementId::Name(format!("remote-{part}-{id}").into());
            let role = {
                let (store, id) = (store.clone(), client.id.clone());
                let choices = vec![
                    Choice::new(ClientRole::View, t!("remote.role.view")),
                    Choice::new(ClientRole::Control, t!("remote.role.control")),
                ];
                let name = t!("remote_tab.role_of", name = client.name.as_str());
                let select = select(
                    element("role"),
                    choices,
                    &client.role,
                    false,
                    name,
                    move |role, _, cx| {
                        store.update(cx, |store, cx| {
                            store.change_remote(|registry| registry.set_role(&id, role), cx)
                        });
                    },
                    cx,
                );
                div().w(space(40.0)).child(select)
            };
            let preview = {
                let (store, id) = (store.clone(), client.id.clone());
                checkbox_with(
                    element("preview"),
                    client.preview,
                    false,
                    t!("remote_tab.preview_of", name = client.name.as_str()),
                    div().child(t!("remote_tab.preview_allow")),
                    move |allowed, _, cx| {
                        store.update(cx, |store, cx| {
                            store.change_remote(|registry| registry.set_preview(&id, allowed), cx)
                        });
                    },
                )
            };
            let remove = {
                let (store, id) = (store.clone(), client.id.clone());
                small(destructive(element("remove"), true, cx), t!("remote_tab.remove")).on_click(
                    move |_, _, cx| {
                        store
                            .update(cx, |store, cx| store.change_remote(|registry| registry.remove(&id), cx));
                    },
                )
            };
            let controls = div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(space(2.0))
                .child(role)
                .child(preview)
                .child(remove)
                .into_any_element();
            let seen = hint(seen(&client)).when(client.connected > 0, |this| this.text_color(rgb(color::GO)));
            let keys = client.keys.as_deref().map(|keys| hint(own_keys(keys)).into_any_element());
            with_hints(controls, std::iter::once(seen.into_any_element()).chain(keys))
        });
    }
}
