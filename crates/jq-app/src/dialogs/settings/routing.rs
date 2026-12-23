//! The routing tab: on which channels of the audio device the show's busses play, as a matrix (`matrix.rs`) with the
//! channels' faders under it (`outputs.rs`), and where
//! the preview does. The preview's pair is given by its first channel, typed into the draft as it is typed; one the
//! device lacks is named in red.

use gpui_kit::component::input::InputState;
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, Entity, SharedString, Subscription, Window, div, rgb};

use super::SettingsDialog;
use super::crosspoints::Columns;
use super::matrix::{MatrixFields, matrix, missing_text};
use super::outputs::OutputFaders;
use super::search::{Badge, Panel};
use super::tabs::{draft_select, live_input, show_live, with_hints};
use crate::audio_setup::{AudioSetup, PreviewMode, positive_or_none, preview_overlaps};
use crate::errors::detail_text;
use crate::i18n::t;
use crate::store::Store;
use crate::theme::{StyleExt, color, space, text};
use crate::widgets::{Choice, stepping, text_input, with_missing};

/// The routing tab's fields: the preview's first channel, what the matrix keeps, the faders under it.
pub struct RoutingFields {
    pub(super) preview: Entity<InputState>,
    pub(super) matrix: MatrixFields,
    pub(super) outputs: Entity<OutputFaders>,
}

impl RoutingFields {
    pub fn new(
        store: Entity<Store>,
        subscriptions: &mut Vec<Subscription>,
        window: &mut Window,
        cx: &mut Context<SettingsDialog>,
    ) -> Self {
        // An emptied field waits for the next digit instead of writing 1 back.
        let preview = live_input(
            |draft, typed| {
                if let Some(first) = positive_or_none(typed) {
                    draft.preview_channel = Some(usize::from(first));
                }
            },
            |draft| draft.preview_channel.unwrap_or(1).to_string(),
            subscriptions,
            window,
            cx,
        );
        let outputs = cx.new(|cx| OutputFaders::new(store, window, cx));
        Self { preview, matrix: MatrixFields::new(subscriptions, window, cx), outputs }
    }
}

/// The field of the preview's first channel and the pair it makes beside it (`text::XS`, muted, or red where the device
/// lacks a channel of it), wrapping.
fn preview_pair(
    input: &Entity<InputState>,
    first: usize,
    limit: Option<u16>,
    window: &mut Window,
    cx: &mut Context<SettingsDialog>,
) -> AnyElement {
    show_live(input, first.to_string(), window, cx);
    let pair = [first, first.saturating_add(1)];
    let missing: Vec<usize> =
        pair.into_iter().filter(|channel| limit.is_some_and(|limit| *channel > usize::from(limit))).collect();
    let (note, colour) = if missing.is_empty() {
        (t!("routing.pair", first = pair[0], second = pair[1]), color::MUTED_FOREGROUND)
    } else {
        (missing_text(&missing, limit), color::STOP_SOFT)
    };
    let most = limit.map(|limit| u32::from(limit).saturating_sub(1));
    let field = text_input(input, false).aria_label(SharedString::from(t!("routing.preview_first_channel")));
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(space(2.5))
        .child(div().w(space(24.0)).child(stepping(input, 1, most, field)))
        .child(div().text(text::XS).text_color(rgb(colour)).child(note))
        .into_any_element()
}

/// A line in `text::XS`, `stop_soft`.
fn warning(text_: String) -> AnyElement {
    div().text(text::XS).text_color(rgb(color::STOP_SOFT)).child(text_).into_any_element()
}

pub fn routing_tab(
    this: &mut SettingsDialog,
    panel: &mut Panel,
    window: &mut Window,
    cx: &mut Context<SettingsDialog>,
) {
    let store = this.store.read(cx);
    let Some(view) = store.show.as_ref().map(|show| &show.view) else {
        return;
    };
    let draft = this.draft.clone();
    let columns = Columns::new(&draft, view, this.setup.main_limit(&draft, view));
    let preview_limit = this.setup.preview_limit(&draft, view);
    let overlaps = preview_overlaps(&draft, view);
    let busses = view.show.busses.clone();
    let preview_error = view.preview.error.as_ref().map(detail_text);
    let missing = draft.preview_device.as_deref().map(|device| AudioSetup::missing_label(view, device));
    let mode = PreviewMode::of(&draft);

    panel.group_with(Some(t!("busses.title")), Some(Badge::Show), None);
    if busses.is_empty() {
        panel.empty(t!("routing.no_busses"));
    } else {
        // One row for the search, found by every bus.
        let names: Vec<&str> = busses.iter().map(|bus| bus.name.as_str()).collect();
        panel.plain_row(names.join(" "), t!("routing.bus_keywords"), || {
            matrix(this, &busses, &columns, window, cx)
        });
    }

    panel.group(Some(t!("action.preview")));
    panel.row(t!("routing.preview_row"), t!("routing.preview_keywords"), || {
        let choices = vec![
            Choice::new(PreviewMode::Off, t!("common.off")),
            Choice::new(PreviewMode::Main, t!("routing.pair_on_device")),
            Choice::new(PreviewMode::Device, t!("routing.own_device")),
        ];
        let select = draft_select(
            "settings-preview-mode",
            choices,
            &mode,
            false,
            t!("routing.preview_output"),
            |this, mode, _| {
                let setup = this.setup.clone();
                setup.set_preview_mode(&mut this.draft, mode);
            },
            cx,
        );
        with_hints(select, preview_error.map(warning))
    });
    if mode == PreviewMode::Device {
        panel.row(t!("midi_fields.device"), t!("routing.preview_keywords"), || {
            let listed =
                this.setup.devices.as_ref().map(|devices| devices.devices.as_slice()).unwrap_or_default();
            let choices = listed.iter().map(|info| Choice::new(info.id.clone(), info.name.clone())).collect();
            let choices = with_missing(choices, draft.preview_device.as_ref(), missing.unwrap_or_default());
            draft_select(
                "settings-preview-device",
                choices,
                &draft.preview_device.clone().unwrap_or_default(),
                false,
                t!("routing.preview_device"),
                |this, device, _| {
                    this.draft.preview_device = Some(device).filter(|device| !device.is_empty())
                },
                cx,
            )
        });
    }
    if mode != PreviewMode::Off {
        panel.row(t!("routing.first_channel"), t!("routing.preview_keywords"), || {
            let input = this.fields.routing.preview.clone();
            let first = draft.preview_channel.unwrap_or(1);
            let pair = preview_pair(&input, first, preview_limit, window, cx);
            with_hints(pair, overlaps.then(|| warning(t!("routing.overlap"))))
        });
    }
}
