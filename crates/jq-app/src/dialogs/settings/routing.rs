//! The routing tab: on which channels of the audio device the show's busses play, as a matrix (`matrix.rs`) with the
//! channels' faders under it (`outputs.rs`), where the preview does and how loud, and where timecode goes out (`timecode.rs`). The preview's pair is any
//! two neighbouring channels of its device; one the device lacks stays chosen, named in red. The matrix with its
//! faders and the preview's level are heard as the draft has them ([`SettingsDialog::hear`]).

use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Context, Entity, Subscription, Window, div};
use jq_show::SILENCE_DB;

use super::SettingsDialog;
use super::crosspoints::Columns;
use super::matrix::{MatrixFields, matrix, missing_text};
use super::outputs::{LIMITS, OutputFaders};
use super::search::Panel;
use super::tabs::{SELECT_WIDTH, draft_select, list_group, with_hints};
use crate::audio_setup::{AudioSetup, PreviewMode, fits, preview_overlaps};
use crate::dialogs::DialogKind;
use crate::errors::detail_text;
use crate::fader::round_fader_db;
use crate::format::db;
use crate::i18n::t;
use crate::theme::space;
use crate::widgets::{Choice, NumberSpec, SliderField, warning, with_missing};

/// As many channels are offered for the preview where it is not known how many its device has.
const UNKNOWN_CHANNELS: u16 = 32;

/// The routing tab's fields: the preview's level, what the matrix keeps, the faders under it.
pub struct RoutingFields {
    pub(super) preview_level: Entity<SliderField>,
    pub(super) matrix: MatrixFields,
    pub(super) outputs: Entity<OutputFaders>,
}

impl RoutingFields {
    pub fn new(
        subscriptions: &mut Vec<Subscription>,
        window: &mut Window,
        cx: &mut Context<SettingsDialog>,
    ) -> Self {
        let preview_level = preview_level(window, cx);
        let dialog = cx.weak_entity();
        let outputs = cx.new(|cx| OutputFaders::new(dialog, window, cx));
        Self { preview_level, matrix: MatrixFields::new(subscriptions, window, cx), outputs }
    }
}

/// The slider of the preview's level: every value goes into the draft, its bottom as silence.
fn preview_level(window: &mut Window, cx: &mut Context<SettingsDialog>) -> Entity<SliderField> {
    let on_slider = |level: f64| if level <= LIMITS.min_db { SILENCE_DB } else { round_fader_db(level) };
    let dialog = cx.weak_entity();
    let set = move |level: f64, cx: &mut App| {
        let _ = dialog.update(cx, |this, cx| {
            this.draft.preview_level_db = level;
            cx.notify();
        });
    };
    cx.new(|cx| {
        let mut slider = SliderField::level(t!("routing.preview_level"), LIMITS, window, cx);
        let (live, commit, typed) = (set.clone(), set.clone(), set);
        slider.on_change(move |level, _, cx| live(on_slider(level), cx));
        slider.on_commit(move |level, _, cx| commit(on_slider(level), cx));
        slider.on_number(move |level, _, cx| typed(level, cx), cx);
        let number = NumberSpec {
            min: Some(SILENCE_DB),
            max: Some(LIMITS.max_db),
            step: 0.5,
            integer: false,
            optional: false,
        };
        slider.number(number, Some("dB".into()), window, cx);
        slider.format(move |level| db(Some(on_slider(level))));
        slider
    })
}

/// The pairs of neighbouring channels to choose from for the preview, by their first channel, of a device with `limit`;
/// the one chosen stays, marked if the device lacks a channel of it.
fn pair_choices(first: usize, limit: Option<u16>) -> Vec<Choice<usize>> {
    let label = |first: usize| t!("routing.pair", first = first, second = first.saturating_add(1));
    let last = usize::from(limit.unwrap_or(UNKNOWN_CHANNELS));
    let choices = (1..last).map(|first| Choice::new(first, label(first))).collect();
    let own = if fits(first, limit) {
        label(first)
    } else {
        format!("{} ({})", label(first), t!("routing.is_missing"))
    };
    with_missing(choices, Some(&first), own)
}

/// Which channels of the preview's pair the device lacks.
fn missing_note(first: usize, limit: Option<u16>) -> Option<AnyElement> {
    let lacks = |channel: &usize| limit.is_some_and(|limit| *channel > usize::from(limit));
    let missing: Vec<usize> = [first, first.saturating_add(1)].into_iter().filter(lacks).collect();
    (!missing.is_empty()).then(|| warning(missing_text(&missing, limit)).into_any_element())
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

    panel.description(t!("routing.description"));
    let set_up = ("open-busses", t!("busses.set_up"));
    list_group(this, panel, t!("busses.title"), set_up, DialogKind::Busses);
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
        with_hints(select, preview_error.map(|error| warning(error).into_any_element()))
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
        panel.row(t!("routing.preview_channels_row"), t!("routing.preview_keywords"), || {
            let first = draft.preview_channel.unwrap_or(1);
            let pair = draft_select(
                "settings-preview-channels",
                pair_choices(first, preview_limit),
                &first,
                false,
                t!("routing.preview_channels"),
                |this, first, _| this.draft.preview_channel = Some(first),
                cx,
            );
            let overlap = overlaps.then(|| warning(t!("routing.overlap")).into_any_element());
            with_hints(pair, missing_note(first, preview_limit).into_iter().chain(overlap))
        });
        panel.row(t!("routing.preview_level_row"), t!("routing.preview_level_keywords"), || {
            let (slider, level) = (this.fields.routing.preview_level.clone(), draft.preview_level_db);
            slider.update(cx, |slider, cx| {
                slider.set_name(t!("routing.preview_level"), cx);
                slider.show(level.clamp(LIMITS.min_db, LIMITS.max_db), level, false, window, cx);
            });
            div().w_full().max_w(space(SELECT_WIDTH)).child(slider).into_any_element()
        });
    }

    super::timecode::timecode_group(this, panel, window, cx);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_preview_is_offered_every_pair_of_neighbours() {
        let firsts = |first, limit| -> Vec<usize> {
            pair_choices(first, limit).iter().map(|choice| choice.value).collect()
        };
        assert_eq!(firsts(1, Some(4)), [1, 2, 3]);
        assert_eq!(firsts(3, Some(2)), [1, 3], "one the device lacks stays");
        assert_eq!(firsts(1, None).len(), 31);
        assert_eq!(firsts(40, None).last(), Some(&40));
        let marked = |first, limit| {
            pair_choices(first, limit).last().unwrap().label.contains(&t!("routing.is_missing"))
        };
        assert!(marked(4, Some(4)) && !marked(3, Some(4)) && !marked(40, None));
    }
}
