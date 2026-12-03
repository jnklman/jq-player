//! The first tab: what the cue type itself does (`tabs/MainTab.svelte`). With several cues: what they share of it.
//! Ported so far: a group's fields (`GroupFields.svelte`, without its effect rows) and the output of sound and
//! playlist cues; the other kinds' fields (sound, playlist, fades, control, MIDI, OSC, go-to, effect, "other cues on
//! start") come with later steps and show nothing yet.

use gpui_kit::prelude::*;
use gpui_kit::{App, Entity, FontWeight, div, rgb};
use jq_show::{Cue, CueKind};

use super::edit::CueEdit;
use super::rows::{FieldGroup, FieldRow, Rows, select_row};
use super::tabs::has_audio;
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

/// The tab's groups for the edited cues.
pub fn main_tab(edit: &CueEdit, rows: &Rows, store: &Entity<Store>, cx: &App) -> Vec<FieldGroup> {
    let cues = edit.cues();
    let Some(first) = cues.first() else {
        return Vec::new();
    };
    let same_type = cues.iter().all(|cue| cue.kind.type_name() == first.kind.type_name());
    let mut groups = Vec::new();
    if same_type && matches!(first.kind, CueKind::Group(_)) {
        groups.push(group_fields(edit, rows, cx));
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
            cx,
        );
        groups.push(FieldGroup::new(label).row(row));
    }
    groups
}

/// A group's start mode and, for one group, its cues (`GroupFields`); the cues are edited in the group dialog.
fn group_fields(edit: &CueEdit, rows: &Rows, cx: &App) -> FieldGroup {
    let group = FieldGroup::new(t!("inspector.tab.group"));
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
    // The group dialog is not ported yet: the button is there and does nothing.
    let edit_group = outline("edit-group", !rows.locked, cx)
        .accessibility_label(t!("group_fields.edit", count = inner.cues.len()))
        .min_h(space(7.0))
        .px(space(2.5))
        .rounded(radius::MD)
        .font_weight(FontWeight::NORMAL)
        .child(outline_content().text(text::XS).child(t!("group_fields.edit", count = inner.cues.len())));
    group.row(FieldRow::new(t!("control_main.cues")).child(list).child(div().flex().child(edit_group)))
}
