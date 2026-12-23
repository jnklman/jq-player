//! The busses sound and playlist cues go to, each with a level of its own (a send) that is added to the cue's.
//!
//! A cue on one bus at 0 dB is a select and "+ Bus"; its level shows once it differs from 0 dB, so nothing makes a cue
//! quieter unseen. From the second bus on each is a line of select, level and remove button, in the cue's order, which
//! says nothing. A select offers the busses not in use yet and keeps the level; "+ Bus" adds the show's first bus the
//! cue does not go to, at 0 dB. A bus the show does not have goes by its id, with a warning. With no bus left, a link in
//! the title leads on to the show's busses.
//!
//! With several cues:
//! - Cues that go to one bus each are one line, "mixed" where the busses differ: a choice there puts every cue on the
//!   chosen bus, each at its own level.
//! - Otherwise there is a line for each bus any of them goes to; one not all go to says how many do. Its select, level
//!   and remove button change only the cues that go there. Its select offers the busses none of the cues goes to, so no
//!   two sends of a cue ever become one.
//! - Removing takes the bus from the cues that have another one; the others stay on it. If that is all of them, the
//!   button is disabled.
//! - "+ Bus" adds the show's first bus that not all of them go to, to those that lack it; its tooltip names it.
//!
//! Every change names the bus rather than the line, so one that comes late (a number still being typed as its bus
//! goes) never reaches another bus.

use std::rc::Rc;

use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Entity, Role, SharedString, TestSupportExt, Window, div, px, rgb};
use jq_show::{Bus, BusSend, Cue, LevelLimits, SILENCE_DB, sends_to};

use super::edit::{CueEdit, Patch, Shared, patch};
use super::rows::{FieldGroup, FieldRow, Rows, number_field, small_button, warning};
use super::sound_tab::level_slider;
use crate::assets::Icon;
use crate::dialogs::DialogKind;
use crate::fader::round_fader_db;
use crate::format::db;
use crate::i18n::t;
use crate::store::Store;
use crate::theme::{StyleExt, color, font, radius, space, text};
use crate::widgets::{
    Choice, NumberSpec, Tip, TipExt, commit_typing, ghost, hint, icon, link, select_or, with_missing,
};

/// The travel of a send's slider, whatever the show's limits: its bottom is silence.
const TRAVEL: LevelLimits = LevelLimits { max_db: BusSend::MAX_DB, min_db: -60.0 };

/// A line of the group.
#[derive(Clone, Debug, PartialEq)]
struct Line {
    /// The bus's id; `None`: the only bus of each cue, which differ.
    bus: Option<String>,
    level: Shared<f64>,
    /// How many of the cues go there.
    cues: usize,
    /// How many of them have another bus.
    removable: usize,
}

/// The lines for cues with these sends.
fn lines(all: &[&[BusSend]]) -> Vec<Line> {
    let mut busses: Vec<&str> = Vec::new();
    for send in all.iter().copied().flatten() {
        if !busses.contains(&send.bus.as_str()) {
            busses.push(&send.bus);
        }
    }
    let line = |bus: Option<&str>| {
        let there = |send: &&BusSend| bus.is_none_or(|bus| send.bus == bus);
        let found: Vec<_> =
            all.iter().filter_map(|sends| Some((sends.iter().find(there)?.level_db, sends.len()))).collect();
        let first = found.first().map_or(0.0, |(level, _)| *level);
        let same = found.iter().all(|(level, _)| *level == first);
        Line {
            bus: bus.map(str::to_owned),
            level: if same { Shared::Same(first) } else { Shared::Mixed },
            cues: found.len(),
            removable: found.iter().filter(|(_, busses)| *busses > 1).count(),
        }
    };
    if busses.len() > 1 && all.iter().all(|sends| sends.len() == 1) {
        return vec![line(None)];
    }
    busses.into_iter().map(|bus| line(Some(bus))).collect()
}

/// The first bus of the show that not all the cues go to.
fn next_bus<'a>(busses: &'a [Bus], all: &[&[BusSend]]) -> Option<&'a Bus> {
    busses.iter().find(|bus| all.iter().any(|sends| !sends_to(sends, &bus.id)))
}

/// The send to `bus`; for `None` the only one.
fn send_mut<'a>(sends: &'a mut [BusSend], bus: Option<&str>) -> Option<&'a mut BusSend> {
    match (bus, sends) {
        (Some(bus), sends) => sends.iter_mut().find(|send| send.bus == bus),
        (None, [send]) => Some(send),
        (None, _) => None,
    }
}

fn sends_patch(change: impl Fn(&mut Vec<BusSend>) + 'static) -> Patch {
    patch(move |cue: &mut Cue| {
        if let Some(sends) = cue.kind.busses_mut() {
            change(sends);
        }
    })
}

/// What goes to `from` goes to `to` instead, at the same level; not in a cue that goes there already.
fn move_send(from: Option<String>, to: String) -> Patch {
    sends_patch(move |sends| {
        if !sends_to(sends, &to)
            && let Some(send) = send_mut(sends, from.as_deref())
        {
            send.bus.clone_from(&to);
        }
    })
}

fn set_level(bus: Option<Rc<str>>, level_db: f64) -> Patch {
    sends_patch(move |sends| {
        if let Some(send) = send_mut(sends, bus.as_deref()) {
            send.level_db = level_db;
        }
    })
}

fn add_send(bus: String) -> Patch {
    sends_patch(move |sends| {
        if !sends_to(sends, &bus) {
            sends.push(BusSend::new(bus.clone()));
        }
    })
}

/// Takes `bus` from a cue that has another one.
fn remove_send(bus: String) -> Patch {
    sends_patch(move |sends| {
        if sends.iter().any(|send| send.bus != bus) {
            sends.retain(|send| send.bus != bus);
        }
    })
}

/// The group; every edited cue is a sound or playlist cue.
pub fn busses_group(
    edit: &CueEdit,
    rows: &Rows,
    store: &Entity<Store>,
    window: &mut Window,
    cx: &mut App,
) -> FieldGroup {
    let label: SharedString = t!("field.bus").into();
    let group = FieldGroup::new(label.clone());
    let Some(busses) = store.read(cx).show.as_ref().map(|show| show.view.show.busses.clone()) else {
        return group;
    };
    let all: Vec<&[BusSend]> = edit.cues().iter().filter_map(|cue| cue.kind.busses()).collect();
    let lines = lines(&all);
    let several = lines.len() > 1;
    let mut drawn: Vec<AnyElement> = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        let level = level_field(line, several, edit, rows, &busses, window, cx);
        let remove = line
            .bus
            .as_deref()
            .filter(|_| several)
            .map(|bus| remove_button(line, bus, all.len(), rows, &busses));
        let fields = div()
            .flex()
            .flex_1()
            .min_w_0()
            .flex_wrap()
            .items_center()
            .gap_x(space(2.0))
            .gap_y(space(1.0))
            .child(div().flex_1().min_w(space(28.0)).child(bus_select(line, &all, rows, &busses)))
            // Under the select where there is no room beside it.
            .children(level);
        let some = (line.cues < all.len()).then(|| {
            let some = SharedString::from(t!("sends.some", count = line.cues, total = all.len()));
            hint(some.clone()).id("send-some").role(Role::Label).aria_label(some).test_support()
        });
        let line = div()
            .id(("bus-send", i))
            .role(Role::Group)
            .aria_label(bus_label(line, &busses))
            .flex()
            .flex_col()
            .gap(space(1.0))
            .child(div().flex().items_center().gap(space(1.5)).child(fields).children(remove))
            .children(some)
            .test_support();
        drawn.push(line.into_any_element());
    }
    let mut unknown: Vec<&str> = Vec::new();
    for send in all.iter().copied().flatten() {
        if !busses.iter().any(|bus| bus.id == send.bus) && !unknown.contains(&send.bus.as_str()) {
            unknown.push(&send.bus);
        }
    }
    let next = next_bus(&busses, &all);
    let tip = match next {
        Some(bus) => t!("sends.add_tip", bus = bus.name.as_str()),
        None if busses.len() > 1 => t!("sends.all_used"),
        None => t!("sends.only_bus"),
    };
    let (setter, bus) = (rows.setter.clone(), next.map(|bus| bus.id.clone()));
    let add = small_button("send-add", t!("busses.add"), !rows.locked && bus.is_some()).on_click(
        move |_, window, cx| {
            commit_typing(window, cx);
            if let Some(bus) = bus.clone() {
                setter.set(add_send(bus), false, cx);
            }
        },
    );
    // The tooltip explains the disabled button too, so it sits on a wrapper.
    let add = div().id("send-add-wrap").flex().child(add).with_tip(Tip::new(tip));
    let row = FieldRow::new(label)
        .children(drawn)
        .children(unknown.into_iter().map(|bus| warning(t!("value.bus_unknown", bus = bus))))
        .child(div().flex().child(add));
    let open = next.is_none().then(|| {
        let store = store.clone();
        link("open-busses", t!("busses.title"), text::XS, !rows.locked)
            .on_click(move |_, _, cx| store.update(cx, |store, cx| store.open_dialog(DialogKind::Busses, cx)))
    });
    match open {
        Some(open) => group.aside(open),
        None => group,
    }
    .row(row)
}

/// The name of the bus `id`; the id of one the show does not have.
fn bus_name<'a>(busses: &'a [Bus], id: &'a str) -> &'a str {
    busses.iter().find(|bus| bus.id == id).map_or(id, |bus| &bus.name)
}

/// What a line's select is called.
fn bus_label(line: &Line, busses: &[Bus]) -> SharedString {
    match &line.bus {
        Some(bus) => t!("sends.bus", bus = bus_name(busses, bus)).into(),
        None => t!("field.bus").into(),
    }
}

/// The bus of a line: its own and those none of the cues goes to; for the only busses of several cues, all of them.
fn bus_select(line: &Line, all: &[&[BusSend]], rows: &Rows, busses: &[Bus]) -> impl IntoElement + use<> {
    let free = |bus: &&Bus| {
        line.bus
            .as_ref()
            .is_none_or(|own| *own == bus.id || !all.iter().any(|sends| sends_to(sends, &bus.id)))
    };
    let choices =
        busses.iter().filter(free).map(|bus| Choice::new(bus.id.clone(), bus.name.clone())).collect();
    let choices = with_missing(choices, line.bus.as_ref(), line.bus.clone().unwrap_or_default());
    let (setter, from) = (rows.setter.clone(), line.bus.clone());
    select_or(
        "select-bus",
        choices,
        line.bus.as_ref(),
        t!("field.mixed").into(),
        rows.locked,
        bus_label(line, busses),
        move |to, _, cx| setter.set(move_send(from.clone(), to), false, cx),
    )
}

/// The level of a line: for one cue a slider that a running cue follows, with the level beside it, for several a
/// number. Not shown for the only bus at 0 dB, unless the level is just being set: at 0 dB on its way, a slider or
/// field that went would take the drag or the keys with it.
fn level_field(
    line: &Line,
    several: bool,
    edit: &CueEdit,
    rows: &Rows,
    busses: &[Bus],
    window: &mut Window,
    cx: &mut App,
) -> Option<AnyElement> {
    let name: SharedString = match &line.bus {
        Some(bus) => t!("sends.level", bus = bus_name(busses, bus)).into(),
        None => t!("sends.level_each").into(),
    };
    let needed = several || line.level != Shared::Same(0.0);
    let key = line.bus.as_ref().map_or("send-level".to_owned(), |bus| format!("send-level-{bus}"));
    let mixed = line.level.is_mixed();
    let spec = NumberSpec {
        min: Some(SILENCE_DB),
        max: Some(BusSend::MAX_DB),
        step: 0.5,
        integer: false,
        optional: mixed,
    };
    // Changes by the bus's id, whatever the line shows by then.
    let bus: Option<Rc<str>> = line.bus.as_deref().map(Rc::from);
    let write = move |level: f64| set_level(bus.clone(), level);
    let Some(level) = edit.single().and_then(|_| line.level.clone().shown()) else {
        let field = number_field(&key, name, window, cx);
        let setter = rows.setter.clone();
        field.update(cx, |field, cx| {
            field.on_change(move |level, _, cx| {
                // Left empty, a mixed one keeps each cue's level.
                if let Some(level) = level {
                    setter.set(write(level), false, cx);
                }
            });
            let placeholder = if mixed { t!("field.mixed").into() } else { SharedString::default() };
            field.configure(spec, Some("dB".into()), placeholder, window, cx);
            field.show(line.level.clone().shown(), rows.locked, window, cx);
        });
        let shown = needed || field.read(cx).has_focus(window, cx);
        return shown.then(|| div().w(space(28.0)).child(field).into_any_element());
    };
    let slider = level_slider(&key, "send-level", name, TRAVEL, window, cx);
    let on_travel = |db: f64| if db <= TRAVEL.min_db { SILENCE_DB } else { round_fader_db(db) };
    slider.update(cx, |slider, cx| {
        rows.setter.slide(slider, on_travel, write, cx);
        slider.number(spec, Some("dB".into()), window, cx);
        slider.format(move |value| db(Some(on_travel(value))));
        slider.show(level.clamp(TRAVEL.min_db, TRAVEL.max_db), level, rows.locked, window, cx);
    });
    let field = slider.read(cx);
    if !needed && !edit.dragging() && !field.has_focus(window, cx) {
        return None;
    }
    let shown = SharedString::from(db(Some(level)));
    let number = (!field.is_typing()).then(|| {
        div()
            .id("send-level-shown")
            .role(Role::Label)
            .aria_label(shown.clone())
            .w(space(14.0))
            .flex_none()
            .text_right()
            .whitespace_nowrap()
            .font_family(font::MONO)
            .text(text::XS)
            .text_color(rgb(color::FG_2))
            .child(shown)
            .test_support()
    });
    let slider = div().flex_1().min_w_0().child(slider);
    let field = div().flex().flex_1().min_w(space(44.0)).items_center().gap(space(2.0));
    Some(field.children(number).child(slider).into_any_element())
}

/// Takes the bus from the cues that have another one.
fn remove_button(
    line: &Line,
    bus: &str,
    total: usize,
    rows: &Rows,
    busses: &[Bus],
) -> impl IntoElement + use<> {
    let tip = if line.removable == 0 {
        Some(t!("sends.last"))
    } else if line.removable < line.cues && total > 1 {
        Some(t!("sends.remove_rest"))
    } else {
        None
    };
    let (setter, id) = (rows.setter.clone(), bus.to_owned());
    let button = ghost("send-remove", !rows.locked && line.removable > 0)
        .size(space(7.0))
        .flex_none()
        .rounded(radius::MD)
        .accessibility_label(t!("sends.remove", bus = bus_name(busses, bus)))
        .on_click(move |_, window, cx| {
            // What is typed in another line stays.
            commit_typing(window, cx);
            setter.set(remove_send(id.clone()), false, cx);
        })
        .child(div().flex().child(icon(Icon::X, px(19.2))));
    // The tooltip explains the disabled button too, so it sits on a wrapper.
    div()
        .id("send-remove-wrap")
        .flex()
        .flex_none()
        .when_some(tip, |this, tip| this.with_tip(Tip::new(tip)))
        .child(button)
}

#[cfg(test)]
mod tests {
    use jq_show::{CueKind, SoundCue};

    use super::*;

    fn send(bus: &str, level_db: f64) -> BusSend {
        BusSend { bus: bus.into(), level_db }
    }

    /// What `change` makes of these sends.
    fn after(change: &Patch, busses: &[BusSend]) -> Vec<BusSend> {
        let sound = SoundCue { busses: busses.to_vec(), ..SoundCue::new("a.wav") };
        let mut cue = Cue::new(CueKind::Sound(sound));
        change(&mut cue);
        cue.kind.busses().unwrap().to_vec()
    }

    fn line(bus: Option<&str>, level: Shared<f64>, cues: usize, removable: usize) -> Line {
        Line { bus: bus.map(str::to_owned), level, cues, removable }
    }

    #[test]
    fn cues_on_one_bus_each_are_one_line_and_others_a_line_per_bus() {
        let (main, side) = ([send("main", 0.0)], [send("side", -6.0)]);
        let both = [send("side", -3.0), send("main", 0.0)];
        assert_eq!(lines(&[&main]), [line(Some("main"), Shared::Same(0.0), 1, 0)]);
        assert_eq!(lines(&[&main, &main]), [line(Some("main"), Shared::Same(0.0), 2, 0)]);
        assert_eq!(lines(&[&main, &side]), [line(None, Shared::Mixed, 2, 0)]);
        assert_eq!(
            lines(&[&both]),
            [line(Some("side"), Shared::Same(-3.0), 1, 1), line(Some("main"), Shared::Same(0.0), 1, 1)],
            "in the cue's order"
        );
        assert_eq!(
            lines(&[&main, &both, &side]),
            [line(Some("main"), Shared::Same(0.0), 2, 1), line(Some("side"), Shared::Mixed, 2, 1)]
        );
    }

    #[test]
    fn the_next_bus_is_the_first_that_a_cue_lacks() {
        let busses = ["main", "side", "foyer"].map(|id| Bus::new(id, id));
        let next = |all: &[&[BusSend]]| next_bus(&busses, all).map(|bus| bus.id.clone());
        let (main, side) = ([send("main", 0.0)], [send("side", 0.0)]);
        assert_eq!(next(&[&main]).as_deref(), Some("side"));
        assert_eq!(next(&[&side]).as_deref(), Some("main"));
        assert_eq!(next(&[&main, &side]).as_deref(), Some("main"));
        let every = busses.each_ref().map(|bus| BusSend::new(bus.id.clone()));
        assert_eq!(next(&[&every]), None);
        assert_eq!(next(&[&every, &main]).as_deref(), Some("side"));
    }

    /// No change leaves a cue without a bus or on one twice, or reaches one that does not go to the bus.
    #[test]
    fn changes_reach_only_the_bus_they_name() {
        let both = [send("main", -1.0), send("side", -6.0)];
        let to = |from: Option<&str>, to: &str| move_send(from.map(str::to_owned), to.to_owned());
        assert_eq!(after(&to(Some("side"), "foyer"), &both), [send("main", -1.0), send("foyer", -6.0)]);
        assert_eq!(after(&to(Some("side"), "main"), &both), both, "there already");
        assert_eq!(after(&to(Some("gone"), "foyer"), &both), both);
        assert_eq!(after(&to(None, "foyer"), &both), both, "not its only bus");
        assert_eq!(after(&to(None, "foyer"), &both[1..]), [send("foyer", -6.0)]);

        assert_eq!(after(&set_level(Some("side".into()), 2.0), &both), [both[0].clone(), send("side", 2.0)]);
        assert_eq!(after(&set_level(Some("gone".into()), 2.0), &both), both);
        assert_eq!(after(&set_level(None, 2.0), &both), both);
        assert_eq!(after(&set_level(None, 2.0), &both[..1]), [send("main", 2.0)]);

        assert_eq!(after(&add_send("side".into()), &both), both);
        assert_eq!(after(&add_send("side".into()), &both[..1]), [both[0].clone(), send("side", 0.0)]);

        assert_eq!(after(&remove_send("side".into()), &both), both[..1]);
        assert_eq!(after(&remove_send("side".into()), &both[1..]), both[1..], "its last one stays");
        assert_eq!(after(&remove_send("gone".into()), &both), both);
    }
}
