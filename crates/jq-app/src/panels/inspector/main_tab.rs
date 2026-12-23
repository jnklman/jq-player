//! The first tab: what the cue type itself does. With several cues: what they share of it (all sound cues, all
//! playlists, or several cues of one type).
//!
//! Sound cues ([`super::sound_main`]), playlists ([`super::playlist_main`]), the fades of mixed sound and playlist cues
//! ([`super::fades`]), a group's fields, control cues ([`super::control_main`]), MIDI, OSC and go-to cues, the effect
//! of waits and of several cues of one type ([`super::effect`]); then the bus of sound and playlist cues and, for
//! cues with media, "other cues on start" ([`super::others_group`]).

use gpui_kit::prelude::*;
use gpui_kit::{App, Entity, FontWeight, Window, div};
use jq_show::{BusSend, Cue, CueKind, Show};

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
use crate::dialogs::DialogKind;
use crate::format::db;
use crate::i18n::t;
use crate::options::bus_choices;
use crate::store::Store;
use crate::theme::{StyleExt, radius, space, text};
use crate::widgets::{Choice, outline, outline_content};

/// Where a sound or playlist cue goes; nowhere for another one.
pub(super) fn sends(cue: &Cue) -> Vec<BusSend> {
    cue.kind.busses().unwrap_or_default().to_vec()
}

/// Where a cue can go: to one bus at 0 dB. What it has now beyond that (several busses, another level) is a choice of
/// its own while it is chosen, so nothing but another choice takes it away.
pub(super) fn send_choices(show: &Show, now: Option<&[BusSend]>) -> Vec<Choice<Vec<BusSend>>> {
    let mut choices: Vec<_> = bus_choices(show)
        .into_iter()
        .map(|bus| Choice::new(vec![BusSend::new(bus.value)], bus.label))
        .collect();
    if let Some(now) = now.filter(|now| now.len() > 1 || now.iter().any(|send| send.level_db != 0.0)) {
        let name = |send: &BusSend| match show.bus_name(&send.bus) {
            name if send.level_db == 0.0 => name.to_owned(),
            name => format!("{name} ({})", db(Some(send.level_db))),
        };
        let label = now.iter().map(name).collect::<Vec<_>>().join(", ");
        choices.push(Choice::new(now.to_vec(), label));
    }
    choices
}

/// The tab's groups for the edited cues.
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
        (_, Some(_)) if first.kind.control_kind().is_some() => {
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
        let value = edit.value(sends);
        let now = value.clone().shown();
        let choices = show.map(|show| send_choices(&show.view.show, now.as_deref())).unwrap_or_default();
        let label = t!("field.output");
        let row = select_row(
            rows,
            "output",
            label.clone(),
            choices,
            value,
            rows.setter.write(|cue, sends: &Vec<BusSend>| {
                if let Some(busses) = cue.kind.busses_mut() {
                    busses.clone_from(sends);
                }
            }),
        );
        groups.push(FieldGroup::new(label).row(row));
    }
    if cues.iter().all(plays_media) {
        groups.push(others_group(edit, rows, store, window, cx));
    }
    groups
}

/// A group's start mode and, for a soundboard button's own group, the button that opens its dialog (a group of the
/// cue list, or one inside another group, shows its cues where it is).
fn group_fields(
    edit: &CueEdit,
    rows: &Rows,
    store: &Entity<Store>,
    window: &mut Window,
    cx: &mut App,
) -> FieldGroup {
    let group = FieldGroup::new(t!("inspector.tab.group")).rows(effect_rows(edit, rows, window, cx));
    let Some((id, CueKind::Group(inner))) = edit.single().map(|cue| (cue.id, &cue.kind)) else {
        return group;
    };
    // Only a button's own group: one in the list or inside another group shows its cues where it is.
    let own = store
        .read(cx)
        .show
        .as_ref()
        .is_some_and(|show| show.top_of(id).is_none() && show.view.show.parent(id).is_none());
    if !own {
        return group;
    }
    let label = t!("group_fields.edit", count = inner.cues.len());
    let store = store.clone();
    let edit_group = outline("edit-group", !rows.locked)
        .on_click(move |_, _, cx| store.update(cx, |store, cx| store.open_dialog(DialogKind::Group(id), cx)))
        .accessibility_label(label.clone())
        .min_h(space(7.0))
        .px(space(2.5))
        .rounded(radius::MD)
        .font_weight(FontWeight::NORMAL)
        .child(outline_content().text(text::XS).child(label));
    group.row(FieldRow::new(t!("control_main.cues")).child(div().flex().child(edit_group)))
}
