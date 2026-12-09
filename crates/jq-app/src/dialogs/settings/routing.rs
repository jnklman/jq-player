//! The routing tab (`RoutingTab.svelte`): on which channels of the audio device the show's outputs and the preview
//! play. A pair is given by its first channel, typed into the draft as it is typed; one the device lacks is named in
//! red.

use std::collections::HashMap;

use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, Entity, SharedString, Subscription, Window, div, rgb};
use jq_core::LocalSettings;

use super::SettingsDialog;
use super::search::{Badge, Panel};
use super::tabs::{draft_select, show_live, with_hints};
use crate::audio_setup::{AudioSetup, PreviewMode, fits, positive_or_none, preview_overlaps};
use crate::errors::detail_text;
use crate::i18n::t;
use crate::theme::{StyleExt, color, space, text};
use crate::widgets::{Choice, digits_only, stepping, text_input, with_missing};

/// The routing tab's fields: the preview's first channel, and one per output of the show (made when first shown).
pub struct RoutingFields {
    pub(super) preview: Entity<InputState>,
    pub(super) outputs: HashMap<String, Entity<InputState>>,
}

impl RoutingFields {
    pub fn new(
        subscriptions: &mut Vec<Subscription>,
        window: &mut Window,
        cx: &mut Context<SettingsDialog>,
    ) -> Self {
        let preview =
            pair_input(|draft, first| draft.preview_channel = Some(first), subscriptions, window, cx);
        Self { preview, outputs: HashMap::new() }
    }
}

/// The first channel of a pair: a whole number above 0 is written as typed, an emptied field waits for the next
/// digit instead of writing 1 back; on leaving it the field shows the pair's first channel again.
fn pair_input(
    write: impl Fn(&mut LocalSettings, usize) + 'static,
    subscriptions: &mut Vec<Subscription>,
    window: &mut Window,
    cx: &mut Context<SettingsDialog>,
) -> Entity<InputState> {
    let input = cx.new(|cx| digits_only(InputState::new(window, cx)));
    subscriptions.push(cx.subscribe(&input, move |this, input, event: &InputEvent, cx| {
        if let InputEvent::Change = event
            && let Some(first) = positive_or_none(&input.read(cx).value())
        {
            write(&mut this.draft, usize::from(first));
            cx.notify();
        }
    }));
    // Shown again by `show_live` once it is left.
    input
}

/// A pair's field and what it names (`pair`): `flex flex-wrap items-center gap-2.5`, the field `w-24`, the channels
/// in `text-xs`, muted, or red with "do not exist" where the device lacks them.
fn pair(
    input: &Entity<InputState>,
    label: String,
    first: usize,
    limit: Option<u16>,
    window: &mut Window,
    cx: &mut Context<SettingsDialog>,
) -> AnyElement {
    show_live(input, first.to_string(), window, cx);
    let fit = fits(first, limit);
    let mut note = t!("routing.pair", first = first, second = first + 1);
    if !fit {
        note = format!("{note} {}", t!("routing.missing", count = limit.unwrap_or(0)));
    }
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(space(2.5))
        .child(div().w(space(24.0)).child(stepping(
            input,
            1,
            limit.map(|limit| u32::from(limit).saturating_sub(1)),
            text_input(input, false).aria_label(SharedString::from(label)),
        )))
        .child(
            div()
                .text(text::XS)
                .text_color(rgb(if fit { color::MUTED_FOREGROUND } else { color::STOP_SOFT }))
                .child(note),
        )
        .into_any_element()
}

/// A line in `text-xs text-stop-soft`.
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
    let main_limit = this.setup.main_limit(&draft, view);
    let preview_limit = this.setup.preview_limit(&draft, view);
    let overlaps = preview_overlaps(&draft, view);
    let outputs = view.show.outputs.clone();
    let preview_error = view.preview.error.as_ref().map(detail_text);
    let missing = draft.preview_device.as_deref().map(|device| AudioSetup::missing_label(view, device));
    let mode = PreviewMode::of(&draft);

    panel.description(t!("routing.description"));
    panel.group_with(Some(t!("outputs.title")), Some(Badge::Show), Some(t!("routing.first_of_pair")));
    for output in outputs.iter() {
        panel.row(output.name.clone(), t!("routing.output_keywords"), || {
            let input = match this.fields.routing.outputs.get(&output.id) {
                Some(input) => input.clone(),
                None => {
                    let id = output.id.clone();
                    let input = pair_input(
                        move |draft, first| {
                            draft.outputs.insert(id.clone(), first);
                        },
                        &mut this.fields.subscriptions,
                        window,
                        cx,
                    );
                    this.fields.routing.outputs.insert(output.id.clone(), input.clone());
                    input
                }
            };
            let first = draft.outputs.get(&output.id).copied().unwrap_or(1);
            let label = t!("routing.first_channel_of", name = output.name.as_str());
            pair(&input, label, first, main_limit, window, cx)
        });
    }
    if outputs.is_empty() {
        panel.empty(t!("routing.no_outputs"));
    }

    panel.group(Some(t!("action.preview")));
    panel.row(t!("field.output"), t!("routing.preview_keywords"), || {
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
            let pair = pair(&input, t!("routing.preview_first_channel"), first, preview_limit, window, cx);
            with_hints(pair, overlaps.then(|| warning(t!("routing.overlap"))))
        });
    }
}
