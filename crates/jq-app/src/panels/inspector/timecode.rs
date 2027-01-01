//! Timecode in the inspector: the group of sound cues (whether they send some, from which address on, and what it does on
//! each pass of a loop) and the first tab of timecode cues (their start, or the time of day, and how long they last). Both
//! have the same field for the address, which takes what is usually typed and shows it as the show's frame rate counts it.

use gpui_kit::prelude::*;
use gpui_kit::{App, Entity, SharedString, Window, div};
use jq_show::{
    Address, Cue, CueKind, FrameRate, OnPass, SoundCue, SoundTimecode, TimecodeCue, TimecodeStart,
};

use super::edit::{CueEdit, Patch, Shared, patch};
use super::rows::{FieldGroup, FieldRow, Rows, duration_control, switch_row, text_field, toggle_row};
use crate::i18n::t;
use crate::store::Store;
use crate::theme::space;
use crate::timecode::rate_text;
use crate::widgets::{Toggle, hint};

fn sound(cue: &Cue) -> Option<&SoundCue> {
    match &cue.kind {
        CueKind::Sound(sound) => Some(sound),
        _ => None,
    }
}

fn timecode(cue: &Cue) -> TimecodeCue {
    match &cue.kind {
        CueKind::Timecode(timecode) => *timecode,
        _ => TimecodeCue::default(),
    }
}

/// Changes the timecode of those of the edited sound cues that send some.
fn of_sound(change: impl Fn(&mut SoundTimecode) + 'static) -> Patch {
    patch(move |cue| {
        if let CueKind::Sound(sound) = &mut cue.kind
            && let Some(timecode) = &mut sound.timecode
        {
            change(timecode);
        }
    })
}

/// Changes the edited timecode cues.
fn of_cue(change: impl Fn(&mut TimecodeCue) + 'static) -> Patch {
    patch(move |cue| {
        if let CueKind::Timecode(timecode) = &mut cue.kind {
            change(timecode);
        }
    })
}

fn rate_of(store: &Entity<Store>, cx: &App) -> FrameRate {
    store.read(cx).show.as_ref().map(|show| show.view.show.timecode_rate).unwrap_or_default()
}

/// The field of an address, `HH:MM:SS:FF`; "mixed" where the cues differ. What is no address is put back.
fn address_field(
    rows: &Rows,
    key: &str,
    rate: FrameRate,
    value: Shared<Address>,
    write: impl Fn(Address) -> Patch + 'static,
    window: &mut Window,
    cx: &mut App,
) -> gpui_kit::Div {
    let field = text_field(key, t!("timecode.start").into(), window, cx);
    let placeholder = if value.is_mixed() { t!("field.mixed") } else { String::new() };
    let shown = value.shown().map(|address| address.to_string()).unwrap_or_default();
    let setter = rows.setter.clone();
    field.update(cx, |field, cx| {
        field.tidy(move |typed| {
            let address = typed.trim().parse().ok()?;
            Some(rate.counted(address).to_string())
        });
        field.on_change(move |typed, _, cx| {
            if let Ok(address) = typed.parse() {
                setter.set(write(address), false, cx);
            }
        });
        field.configure(placeholder, true, window, cx);
        field.show(&shown, rows.locked, window, cx);
    });
    div().w(space(32.0)).child(field)
}

/// The timecode of sound cues; off it is only the switch.
pub fn sound_timecode(
    edit: &CueEdit,
    rows: &Rows,
    store: &Entity<Store>,
    window: &mut Window,
    cx: &mut App,
) -> FieldGroup {
    let of = |cue: &Cue| sound(cue).and_then(|sound| sound.timecode);
    let setter = rows.setter.clone();
    let switch = switch_row(
        rows,
        "timecode",
        t!("timecode.title"),
        t!("timecode.send"),
        edit.value(|cue| of(cue).is_some()),
        move |on, _, cx| {
            let change = move |cue: &mut Cue| {
                if let CueKind::Sound(sound) = &mut cue.kind {
                    // (Of several cues some may send already: theirs stays.)
                    sound.timecode = on.then(|| sound.timecode.unwrap_or_default());
                }
            };
            setter.set(patch(change), false, cx)
        },
        window,
        cx,
    );
    let group = FieldGroup::new(t!("timecode.title")).row(switch.field("timecode"));
    let sending: Vec<&SoundCue> =
        edit.cues().iter().filter_map(sound).filter(|sound| sound.timecode.is_some()).collect();
    if sending.len() < edit.cues().len() {
        return group;
    }
    let rate = rate_of(store, cx);
    let start = edit.value(|cue| of(cue).unwrap_or_default().start);
    let write = |start| of_sound(move |timecode| timecode.start = start);
    let start = address_field(rows, "timecode-start", rate, start, write, window, cx);
    let group = group.row(FieldRow::new(t!("timecode.start")).sub().child(start));
    if !sending.iter().any(|sound| sound.has_passes()) {
        return group;
    }
    let open = sending.iter().any(|sound| sound.timecode_is_open());
    let setter = rows.setter.clone();
    let items = vec![
        Toggle { value: OnPass::JumpBack, label: t!("timecode.jump_back").into() },
        Toggle { value: OnPass::RunOn, label: t!("timecode.run_on").into() },
    ];
    let label: SharedString = t!("timecode.on_pass").into();
    let on_pass = toggle_row(
        rows,
        "timecode-pass",
        label.clone(),
        label,
        items,
        edit.value(|cue| of(cue).unwrap_or_default().on_pass).shown(),
        move |on_pass, _, cx| setter.set(of_sound(move |timecode| timecode.on_pass = on_pass), false, cx),
        window,
        cx,
    );
    group.row(on_pass.sub().children(open.then(|| hint(t!("timecode.open_hint")))))
}

/// The first tab of timecode cues.
pub fn timecode_main(
    edit: &CueEdit,
    rows: &Rows,
    store: &Entity<Store>,
    window: &mut Window,
    cx: &mut App,
) -> Vec<FieldGroup> {
    let rate = rate_of(store, cx);
    let by_clock = edit.value(|cue| timecode(cue).start == TimecodeStart::TimeOfDay).shown();
    let items = vec![
        Toggle { value: false, label: t!("timecode.address").into() },
        Toggle { value: true, label: t!("timecode.time_of_day").into() },
    ];
    let setter = rows.setter.clone();
    let choose = move |by_clock: bool, _: &mut Window, cx: &mut App| {
        let change = move |timecode: &mut TimecodeCue| {
            // Each cue keeps the address it has.
            timecode.start = match timecode.start {
                _ if by_clock => TimecodeStart::TimeOfDay,
                TimecodeStart::TimeOfDay => TimecodeStart::default(),
                at => at,
            };
        };
        setter.set(of_cue(change), false, cx);
    };
    let label: SharedString = t!("timecode.start").into();
    let mut start =
        toggle_row(rows, "timecode-from", label.clone(), label, items, by_clock, choose, window, cx)
            .field("timecode");
    if by_clock == Some(false) {
        let value = edit.value(|cue| match timecode(cue).start {
            TimecodeStart::At(address) => address,
            TimecodeStart::TimeOfDay => Address::ONE,
        });
        let write = |start| of_cue(move |timecode| timecode.start = TimecodeStart::At(start));
        start = start.child(address_field(rows, "timecode-start", rate, value, write, window, cx));
    }
    let drifts = by_clock == Some(true) && !rate.stays_with_the_clock();
    let start = start.children(drifts.then(|| hint(t!("timecode.drifts", rate = rate_text(rate)))));
    let duration = duration_control(
        edit,
        rows,
        "timecode-duration",
        |cue| timecode(cue).duration,
        |cue| match &mut cue.kind {
            CueKind::Timecode(timecode) => Some(&mut timecode.duration),
            _ => None,
        },
        window,
        cx,
    );
    vec![FieldGroup::new(t!("timecode.title")).row(start).row(duration)]
}
