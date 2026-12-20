//! The first tab of sound cues: file, range and fades, loop, vamps and marks. With several sound cues only what they
//! all can share (range, fades, loop).
//!
//! Under the file its waveform ([`crate::waveform::view::Waveform`]), which opens the waveform dialog.

use std::rc::Rc;

use gpui_kit::prelude::*;
use gpui_kit::{App, ElementId, Entity, SharedString, TestSupportExt, Window, div, px, rgb};
use jq_show::{Cue, CueKind, SoundCue, Vamp};

use super::edit::{CueEdit, patch};
use super::fades::fade_rows;
use super::rows::{
    FieldGroup, FieldRow, NumberRow, Rows, count_row, number_field, number_row, small_button, text_field,
    warning,
};
use crate::assets::Icon;
use crate::commands::replace_sound_file;
use crate::cue::is_placeholder;
use crate::dialogs::DialogKind;
use crate::format::time;
use crate::i18n::t;
use crate::input::round_ms;
use crate::model::CueInfo;
use crate::options::{CountKind, loop_count, loop_kind, loop_mode, loop_options};
use crate::problems::timing_text;
use crate::sound_times::{next_mark_at, next_vamp, with_vamp_edge};
use crate::store::Store;
use crate::theme::{StyleExt, color, font, radius, space, text};
use crate::waveform::Times;
use crate::waveform::view::{OnChange, OnExpand, Shown, Waveform};
use crate::widgets::{
    NumberSpec, Tip, TipExt, commit_typing, ghost, hint, icon, mark_list, outline, outline_content,
};

fn sound(cue: &Cue) -> Option<&SoundCue> {
    match &cue.kind {
        CueKind::Sound(sound) => Some(sound),
        _ => None,
    }
}

/// Changes the edited sound cues with `change`.
fn sound_patch(change: impl Fn(&mut SoundCue) + 'static) -> super::edit::Patch {
    patch(move |cue| {
        if let CueKind::Sound(sound) = &mut cue.kind {
            change(sound);
        }
    })
}

/// The tab's groups; `info` is the one cue's (none for several).
pub fn sound_main(
    edit: &CueEdit,
    rows: &Rows,
    store: &Entity<Store>,
    info: Option<&CueInfo>,
    window: &mut Window,
    cx: &mut App,
) -> Vec<FieldGroup> {
    let single = edit.single().and_then(|cue| sound(cue).map(|sound| (cue, sound)));
    let mut groups = Vec::new();
    if let Some((cue, sound)) = single {
        groups.push(file_group(cue, sound, rows, store, info, window, cx));
    }
    groups.push(range_group(edit, rows, info, window, cx));
    groups.push(loop_group(edit, rows, store, single.map(|(_, sound)| sound), info, window, cx));
    groups
}

/// The file: its length beside the title; a placeholder's note and "choose file", else the path (read-only, the
/// whole of it as tooltip) and "Replace", and whether it is missing, being copied or spelt otherwise on disk.
fn file_group(
    cue: &Cue,
    sound: &SoundCue,
    rows: &Rows,
    store: &Entity<Store>,
    info: Option<&CueInfo>,
    window: &mut Window,
    cx: &mut App,
) -> FieldGroup {
    let mut group = FieldGroup::new(t!("sound_main.file"));
    if let Some(duration) = info.and_then(|info| info.file_duration) {
        group = group.aside(div().font_family(font::MONO).child(time(Some(duration))));
    }
    let replace = {
        let (store, cue) = (store.clone(), cue.clone());
        move |_: &gpui_kit::ClickEvent, window: &mut Window, cx: &mut App| {
            replace_sound_file(&store, &cue, window, cx)
        }
    };
    let row = FieldRow::bare().field("file");
    if is_placeholder(cue) {
        let label = t!("cuemenu.choose_file");
        let choose = outline("sound-choose-file", !rows.locked)
            .accessibility_label(label.clone())
            .on_click(replace)
            .child(outline_content().child(label));
        let line = div()
            .flex()
            .items_center()
            .gap(space(2.5))
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .text(text::XS)
                    .text_color(rgb(color::MUTED_FOREGROUND))
                    .child(t!("sound_main.placeholder")),
            )
            .child(choose);
        return group.row(row.child(line));
    }
    let path = text_field("sound-file", t!("sound_main.file").into(), window, cx);
    path.update(cx, |path, cx| {
        path.configure(SharedString::default(), true, window, cx);
        path.read_only_small(cx);
        path.show(&sound.file, false, window, cx);
    });
    let label = t!("sound_main.replace");
    let line = div()
        .flex()
        .gap(space(1.5))
        .child(
            div()
                .id("sound-file-tip")
                .flex_1()
                .min_w_0()
                .child(path)
                .with_tip(Tip::new(sound.file.clone()))
                .test_support(),
        )
        .child(
            outline("sound-replace", !rows.locked)
                .accessibility_label(label.clone())
                .on_click(replace)
                .child(outline_content().child(label)),
        );
    let info = info.cloned().unwrap_or_default();
    let waveform =
        (!info.missing && !info.importing).then(|| waveform(cue, sound, &info, rows, store, window, cx));
    let copying = info.importing.then(|| {
        let progress = store.read(cx).state.import(&sound.file).unwrap_or(0.0);
        hint(format!("{} {} %", t!("sound_main.copying"), (progress * 100.0).round()))
    });
    group.row(
        row.child(line)
            .children(info.missing.then(|| warning(t!("inspector.notice.missing"))))
            .children(copying)
            .children(
                info.case_mismatch.map(|name| warning(t!("inspector.notice.case_mismatch", name = name))),
            )
            .children(waveform),
    )
}

/// The file's waveform; a change made on it goes into the cue as one edit.
fn waveform(
    cue: &Cue,
    sound: &SoundCue,
    info: &CueInfo,
    rows: &Rows,
    store: &Entity<Store>,
    window: &mut Window,
    cx: &mut App,
) -> Entity<Waveform> {
    let view = window.use_keyed_state("sound-waveform", cx, |_, cx| cx.new(Waveform::new));
    let view = view.read(cx).clone();
    let store_entity = store.clone();
    let store = store.read(cx);
    let Some(show) = store.show.as_ref() else {
        return view;
    };
    let shown = Shown {
        media_dir: show.view.media_dir.clone(),
        file: sound.file.clone(),
        version: info.file_version,
        times: Times::of(sound),
        locked: rows.locked,
        floor_db: show.view.show.level_limits.min_db,
        progress: store.state.active(cue.id).map(|active| active.progress.into()),
    };
    let setter = rows.setter.clone();
    let on_change: OnChange = Rc::new(move |times: Times, _: &mut Window, cx: &mut App| {
        setter.set(
            sound_patch(move |sound| {
                sound.start = times.start;
                sound.end = times.end;
                sound.vamps = times.vamps.clone();
                sound.marks = times.marks.clone();
            }),
            false,
            cx,
        )
    });
    let (store, id) = (store_entity, cue.id);
    let on_expand: OnExpand = Rc::new(move |_: &mut Window, cx: &mut App| {
        store.update(cx, |store, cx| store.open_dialog(DialogKind::Waveform(id), cx))
    });
    view.update(cx, |view, cx| view.show(shown, on_change, Some(on_expand), cx));
    view
}

/// Start "to" end (the end empty: the file's end), the timing warnings, and the fades.
fn range_group(
    edit: &CueEdit,
    rows: &Rows,
    info: Option<&CueInfo>,
    window: &mut Window,
    cx: &mut App,
) -> FieldGroup {
    let start = edit.value(|cue| sound(cue).map(|sound| sound.start));
    let end = edit.value(|cue| sound(cue).map(|sound| sound.end));
    // Within the file, once its length is known (one cue: several have no length in common).
    let length = info.and_then(|info| info.file_duration);
    let mixed_start = start.is_mixed();
    let mixed_end = end.is_mixed();
    let mixed: SharedString = t!("field.mixed").into();

    let start_field = number_field("number-range-start", t!("check.field.start").into(), window, cx);
    let setter = rows.setter.clone();
    start_field.update(cx, |field, cx| {
        field.on_change(move |value, _, cx| {
            if let Some(value) = value {
                setter.set(sound_patch(move |sound| sound.start = value), false, cx);
            }
        });
        let spec =
            NumberSpec { min: Some(0.0), max: length, step: 0.1, integer: false, optional: mixed_start };
        let placeholder = if mixed_start { mixed.clone() } else { SharedString::default() };
        field.configure(spec, Some("s".into()), placeholder, window, cx);
        field.show(start.shown().flatten(), rows.locked, window, cx);
    });
    let end_field = number_field("number-range-end", t!("overrides.end").into(), window, cx);
    let setter = rows.setter.clone();
    end_field.update(cx, |field, cx| {
        field.on_change(move |value, _, cx| {
            setter.set(sound_patch(move |sound| sound.end = value), false, cx)
        });
        let spec = NumberSpec { min: Some(0.0), max: length, step: 0.1, integer: false, optional: true };
        let placeholder = if mixed_end { mixed.clone() } else { t!("overrides.file_end").into() };
        field.configure(spec, Some("s".into()), placeholder, window, cx);
        field.step_from(length);
        field.show(end.shown().flatten().flatten(), rows.locked, window, cx);
    });
    let fields = div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(space(2.0))
        .child(div().w(space(28.0)).child(start_field))
        .child(hint(t!("sound_main.to")))
        .child(div().w(space(28.0)).child(end_field));
    let warnings = info.map(|info| info.timing.iter().map(timing_text).map(warning).collect::<Vec<_>>());
    let range = FieldRow::new(t!("sound_main.range"))
        .field("range")
        .child(fields)
        .children(warnings.unwrap_or_default());
    FieldGroup::new(t!("sound_main.range_fades")).row(range).rows(fade_rows(edit, rows, None, window, cx))
}

/// The loop (not while the cue has vamps), the pause between its passes, and for one cue its vamps and marks.
fn loop_group(
    edit: &CueEdit,
    rows: &Rows,
    store: &Entity<Store>,
    single: Option<&SoundCue>,
    info: Option<&CueInfo>,
    window: &mut Window,
    cx: &mut App,
) -> FieldGroup {
    let vamps = edit.cues().iter().any(|cue| sound(cue).is_some_and(|sound| !sound.vamps.is_empty()));
    let looping = !vamps && edit.cues().iter().any(|cue| loop_kind(cue) != CountKind::Off);
    let title = if single.is_some() { t!("sound_main.loop_vamps") } else { t!("sound_main.loop") };
    let mut group = FieldGroup::new(title);
    let count = count_row(
        rows,
        edit,
        "loop",
        t!("sound_main.loop"),
        loop_options(),
        "×",
        vamps,
        (vamps && single.is_none()).then(|| t!("sound_main.vamps_no_loop_tip").into()),
        |cue| sound(cue).map_or(jq_show::Repeat::Off, |sound| loop_count(sound.loop_mode)),
        |cue, count| {
            if let CueKind::Sound(sound) = &mut cue.kind {
                sound.loop_mode = loop_mode(count);
            }
        },
        window,
        cx,
    );
    group =
        group.row(count.children((vamps && single.is_some()).then(|| hint(t!("sound_main.vamps_no_loop")))));
    if looping {
        let delay =
            NumberRow { unit: Some("s".into()), ..NumberRow::new("loop_delay", t!("sound_main.loop_delay")) };
        let value = edit.value(|cue| sound(cue).map(|sound| sound.loop_delay));
        let row = number_row(
            rows,
            delay,
            value,
            |cue, secs| {
                if let (CueKind::Sound(sound), Some(secs)) = (&mut cue.kind, secs) {
                    sound.loop_delay = secs;
                }
            },
            window,
            cx,
        );
        group = group.row(row.child(hint(t!("sound_main.loop_delay_hint"))));
    }
    let Some(sound) = single else {
        return group;
    };
    // The end it plays to, so that "+ Mark" and "+ Vamp" stay within it.
    let play_end = sound.end.or(info.and_then(|info| info.file_duration));
    group
        .row(vamp_rows(sound, play_end, rows, window, cx))
        .row(mark_row(edit, sound, play_end, rows, store, window, cx))
}

/// The vamps, each its start and end and a remove button, then "+ Vamp" and the hint.
fn vamp_rows(
    sound: &SoundCue,
    play_end: Option<f64>,
    rows: &Rows,
    window: &mut Window,
    cx: &mut App,
) -> FieldRow {
    let vamps = sound.vamps.clone();
    let lines: Vec<_> = vamps
        .iter()
        .enumerate()
        .map(|(i, vamp)| {
            let number = i + 1;
            let edge = |start: bool, value: f64, window: &mut Window, cx: &mut App| {
                let (key, name) = if start {
                    (format!("vamp-{i}-start"), t!("sound_main.vamp_start", number = number))
                } else {
                    (format!("vamp-{i}-end"), t!("sound_main.vamp_end", number = number))
                };
                let field = number_field(&key, name.into(), window, cx);
                let setter = rows.setter.clone();
                let list = vamps.clone();
                field.update(cx, |field, cx| {
                    field.on_change(move |secs, _, cx| {
                        if let Some(secs) = secs {
                            let next = with_vamp_edge(&list, i, start, secs);
                            setter.set(sound_patch(move |sound| sound.vamps = next.clone()), false, cx);
                        }
                    });
                    let spec =
                        NumberSpec { min: Some(0.0), max: None, step: 0.1, integer: false, optional: false };
                    field.configure(spec, Some("s".into()), SharedString::default(), window, cx);
                    field.show(Some(value), rows.locked, window, cx);
                });
                div().w(space(24.0)).child(field)
            };
            let start = edge(true, vamp.start, window, cx);
            let end = edge(false, vamp.end, window, cx);
            let setter = rows.setter.clone();
            let vamp = *vamp;
            let rest: Vec<Vamp> =
                vamps.iter().enumerate().filter(|(at, _)| *at != i).map(|(_, vamp)| *vamp).collect();
            let remove = ghost(ElementId::NamedInteger("vamp-remove".into(), i as u64), !rows.locked)
                .size(space(7.0))
                .flex_none()
                .rounded(radius::MD)
                .accessibility_label(t!("sound_main.vamp_remove", number = number))
                .on_click(move |_, window, cx| {
                    // What is typed in another vamp stays, also where it sorts them anew.
                    commit_typing(window, cx);
                    let rest = rest.clone();
                    let remove = sound_patch(move |sound| {
                        match sound.vamps.iter().position(|other| *other == vamp) {
                            Some(at) => _ = sound.vamps.remove(at),
                            // The text was typed in this one.
                            None => sound.vamps.clone_from(&rest),
                        }
                    });
                    setter.set(remove, false, cx)
                })
                .child(div().flex().child(icon(Icon::X, px(19.2))));
            div()
                .flex()
                .items_center()
                .gap(space(1.5))
                .child(
                    div()
                        .w(space(14.0))
                        .flex_none()
                        .text(text::XS)
                        .text_color(rgb(color::VAMP_SOFT))
                        .child(t!("sound_main.vamp", number = number)),
                )
                .child(start)
                .child(div().text_color(rgb(color::MUTED_FOREGROUND)).child("–"))
                .child(end)
                .child(remove)
        })
        .collect();
    let room = next_vamp(&vamps, sound.start, play_end).is_some();
    let setter = rows.setter.clone();
    let add = small_button("vamp-add", t!("sound_main.add_vamp"), !rows.locked && room).on_click(
        move |_, window, cx| {
            // After the last one as it is typed.
            commit_typing(window, cx);
            let add =
                sound_patch(move |sound| sound.vamps.extend(next_vamp(&sound.vamps, sound.start, play_end)));
            setter.set(add, false, cx);
        },
    );
    FieldRow::new(t!("sound_main.vamps"))
        .children(lines)
        .child(div().flex().child(add))
        .child(hint(t!("sound_main.vamp_hint")))
}

/// The marks: "+ Mark" puts one where the preview plays, else 1 s after the last one.
fn mark_row(
    edit: &CueEdit,
    sound: &SoundCue,
    play_end: Option<f64>,
    rows: &Rows,
    store: &Entity<Store>,
    window: &mut Window,
    cx: &mut App,
) -> FieldRow {
    // Previewing never touches the show, so it works in show mode too.
    let id = edit.single().map(|cue| cue.id);
    let preview =
        store.read(cx).state.preview.clone().filter(|preview| Some(preview.cue) == id && preview.playing);
    let next = match preview {
        Some(preview) => Some(round_ms(preview.position)),
        None => next_mark_at(&sound.marks, sound.start, play_end),
    };
    let setter = rows.setter.clone();
    let list = mark_list(
        "sound",
        &sound.marks,
        next,
        Tip::new(t!("sound_main.next_mark_tip")),
        rows.locked,
        move |marks, _, cx| setter.set(sound_patch(move |sound| sound.marks = marks.clone()), false, cx),
        window,
        cx,
    );
    FieldRow::new(t!("sound_main.marks")).child(list).child(hint(t!("sound_main.marks_hint")))
}
