//! The first tab: what the cue type itself does (`tabs/MainTab.svelte`). With several cues: what they share of it
//! (all sound cues, all playlists, or several cues of one type).
//!
//! Sound cues ([`super::sound_main`]), playlists ([`super::playlist_main`]), the fades of mixed sound and playlist cues
//! ([`super::fades`]), a group's fields (`GroupFields.svelte`), control cues ([`super::control_main`]), MIDI, OSC and
//! go-to cues, the effect of waits and of several cues of one type ([`super::effect`]); then the output of sound and
//! playlist cues and, for cues with media, "other cues on start" ([`super::others_group`]).

use gpui_kit::prelude::*;
use gpui_kit::{App, Entity, FontWeight, Window, div, rgb};
use jq_show::{Cue, CueKind};

use super::control_main::control_main;
use super::edit::CueEdit;
use super::effect::effect_rows;
use super::fades::fade_rows;
use super::goto::{goto_fields, target_choices};
use super::midi_fields::midi_fields;
use super::osc_fields::osc_fields;
use super::others_group::others_group;
use super::playlist_main::playlist_main;
use super::rows::{FieldGroup, FieldRow, Rows, select_row};
use super::sound_main::sound_main;
use super::tabs::{has_audio, plays_media};
use crate::control::is_control;
use crate::dialogs::DialogKind;
use crate::i18n::t;
use crate::options::output_choices;
use crate::store::Store;
use crate::theme::{StyleExt, color, font, radius, space, text};
use crate::widgets::{hint, outline, outline_content};

/// The output of a sound or playlist cue.
pub(super) fn output(cue: &Cue) -> Option<String> {
    match &cue.kind {
        CueKind::Sound(sound) => Some(sound.output.clone()),
        CueKind::Playlist(playlist) => Some(playlist.output.clone()),
        _ => None,
    }
}

fn set_output(cue: &mut Cue, output: &str) {
    match &mut cue.kind {
        CueKind::Sound(sound) => sound.output = output.to_owned(),
        CueKind::Playlist(playlist) => playlist.output = output.to_owned(),
        _ => {}
    }
}

/// The tab's groups for the edited cues, arranged as `MainTab.svelte` does.
pub fn main_tab(
    edit: &CueEdit,
    rows: &Rows,
    store: &Entity<Store>,
    window: &mut Window,
    cx: &mut App,
) -> Vec<FieldGroup> {
    let cues = edit.cues();
    let Some(first) = cues.first() else {
        return Vec::new();
    };
    let same_type = cues.iter().all(|cue| cue.kind.type_name() == first.kind.type_name());
    let single = edit.single();
    // What the backend found out about the one cue.
    let info =
        single.and_then(|cue| store.read(cx).show.as_ref().and_then(|show| show.info(cue.id)).cloned());
    let target_missing = info.as_ref().is_some_and(|info| info.target_missing);
    let mut groups = Vec::new();
    match (&first.kind, single.map(|cue| &cue.kind)) {
        (CueKind::Sound(_), _) if same_type => {
            groups.extend(sound_main(edit, rows, store, info.as_ref(), window, cx));
        }
        (CueKind::Playlist(_), _) if same_type => {
            groups.extend(playlist_main(edit, rows, store, info.as_ref(), window, cx));
        }
        _ if cues.iter().all(has_audio) => {
            groups.push(FieldGroup::new(t!("playlist.fades")).rows(fade_rows(edit, rows, None, window, cx)));
        }
        (CueKind::Group(_), _) if same_type => groups.push(group_fields(edit, rows, store, window, cx)),
        (_, Some(_)) if is_control(first) => {
            groups.extend(control_main(edit, rows, store, target_missing, window, cx));
        }
        (_, Some(CueKind::Midi(midi))) => {
            let out = store.read(cx).show.as_ref().and_then(|show| show.view.midi.out.clone());
            groups.push(midi_fields(&midi.messages, out.as_deref(), rows, window, cx));
        }
        (_, Some(CueKind::Osc(osc))) => {
            let devices =
                store.read(cx).show.as_ref().map(|show| show.view.show.devices.clone()).unwrap_or_default();
            groups.extend(osc_fields(
                osc.device.as_deref(),
                &osc.messages,
                &devices,
                store,
                rows,
                window,
                cx,
            ));
        }
        (_, Some(CueKind::GoTo(goto))) => {
            let choices = match (single, store.read(cx).show.as_ref()) {
                (Some(cue), Some(show)) => target_choices(show, cue, goto.target),
                _ => Vec::new(),
            };
            groups.push(goto_fields(goto, choices, rows, target_missing, window, cx));
        }
        (CueKind::Wait(_), _) if same_type => {
            groups.push(FieldGroup::untitled().rows(effect_rows(edit, rows, window, cx)));
        }
        _ if same_type => {
            groups.push(FieldGroup::new(t!("control_main.effect")).rows(effect_rows(edit, rows, window, cx)));
        }
        _ => {}
    }
    if cues.iter().all(has_audio) {
        let show = store.read(cx).show.as_ref();
        let choices = show.map(|show| output_choices(&show.view.show)).unwrap_or_default();
        let value = edit.value(|cue| output(cue).unwrap_or_default());
        let label = t!("field.output");
        let row = select_row(
            rows,
            "output",
            label.clone(),
            choices,
            value,
            rows.setter.write(|cue, output: &String| set_output(cue, output)),
        );
        groups.push(FieldGroup::new(label).row(row));
    }
    if cues.iter().all(plays_media) {
        groups.push(others_group(edit, rows, store, window, cx));
    }
    groups
}

/// A group's start mode and, for one group, its cues (`GroupFields`); the cues are edited in the group dialog.
fn group_fields(
    edit: &CueEdit,
    rows: &Rows,
    store: &Entity<Store>,
    window: &mut Window,
    cx: &mut App,
) -> FieldGroup {
    let group = FieldGroup::new(t!("inspector.tab.group")).rows(effect_rows(edit, rows, window, cx));
    let Some(CueKind::Group(inner)) = edit.single().map(|cue| &cue.kind) else {
        return group;
    };
    // `m-0 flex list-none flex-col gap-0.5 p-0 pt-1.5 text-[13px] text-fg-2`.
    let list = if inner.cues.is_empty() {
        div().pt(space(1.5)).child(hint(t!("group_fields.empty")))
    } else {
        div()
            .flex()
            .flex_col()
            .gap(space(0.5))
            .pt(space(1.5))
            .text(text::arbitrary(13.0))
            .text_color(rgb(color::FG_2))
            .children(inner.cues.iter().map(|child| {
                div()
                    .flex()
                    .min_w_0()
                    .gap(gpui_kit::px(4.0))
                    .child(
                        div()
                            .flex_none()
                            .font_family(font::MONO)
                            .text_color(rgb(color::PRIMARY))
                            .child(child.number.clone()),
                    )
                    .child(div().min_w_0().truncate().child(child.title.clone()))
            }))
    };
    let (store, id) = (store.clone(), edit.single().map(|cue| cue.id));
    let edit_group = outline("edit-group", !rows.locked)
        .on_click(move |_, _, cx| {
            if let Some(id) = id {
                store.update(cx, |store, cx| store.open_dialog(DialogKind::Group(id), cx));
            }
        })
        .accessibility_label(t!("group_fields.edit", count = inner.cues.len()))
        .min_h(space(7.0))
        .px(space(2.5))
        .rounded(radius::MD)
        .font_weight(FontWeight::NORMAL)
        .child(outline_content().text(text::XS).child(t!("group_fields.edit", count = inner.cues.len())));
    group.row(FieldRow::new(t!("control_main.cues")).child(list).child(div().flex().child(edit_group)))
}
