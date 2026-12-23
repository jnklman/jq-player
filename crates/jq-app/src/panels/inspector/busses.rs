//! The busses sound and playlist cues go to, each with a level of its own (a send) that is added to the cue's.
//!
//! A cue on one bus at 0 dB is a select and "+ Send"; its level shows once it differs from 0 dB, so nothing makes a cue
//! quieter unseen. From the second bus on each is a line of select, level and remove button, in the cue's order, which
//! says nothing. A select offers the busses not in use yet and keeps the level; "+ Send" adds the show's first bus the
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
//! - "+ Send" adds the show's first bus that not all of them go to, to those that lack it; its tooltip names it.
//!
//! Every change names the bus rather than the line, so one that comes late (a number still being typed as its bus
//! goes) never reaches another bus.
//!
//! The lines ([`SendLines`]) are also those of the sends a volume cue fades ([`super::fade_levels`]).

use std::rc::Rc;

use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, ElementId, Entity, Role, SharedString, TestSupportExt, Window, div, px, rgb,
};
use jq_show::{Bus, BusSend, Cue, CueKind, LevelLimits, SILENCE_DB, VolumeAction, VolumeCue, sends_to};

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

/// Whose sends the lines show and change.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Sends {
    /// Where a sound or playlist cue goes: at least to one bus.
    Own,
    /// Those a volume cue fades, to a level or (`by_step`) by a step; none where it fades only the cue level.
    Faded { by_step: bool },
}

impl Sends {
    /// Those of `cue`; `None` where it has no such sends.
    fn of(self, cue: &Cue) -> Option<&[BusSend]> {
        match (self, &cue.kind) {
            (Self::Own, kind) => kind.busses(),
            (Self::Faded { by_step }, CueKind::Volume(volume)) if fades(volume, by_step) => {
                Some(&volume.sends)
            }
            (Self::Faded { .. }, _) => None,
        }
    }

    fn of_mut(self, cue: &mut Cue) -> Option<&mut Vec<BusSend>> {
        match (self, &mut cue.kind) {
            (Self::Own, kind) => kind.busses_mut(),
            (Self::Faded { by_step }, CueKind::Volume(volume)) if fades(volume, by_step) => {
                Some(&mut volume.sends)
            }
            (Self::Faded { .. }, _) => None,
        }
    }

    /// Whether `cue` can do without any.
    fn spare(self, cue: &Cue) -> bool {
        match &cue.kind {
            CueKind::Volume(volume) => self != Self::Own && volume.fades_level(),
            _ => false,
        }
    }

    fn patch(self, change: impl Fn(&mut Vec<BusSend>) + 'static) -> Patch {
        patch(move |cue: &mut Cue| {
            if let Some(sends) = self.of_mut(cue) {
                change(sends);
            }
        })
    }

    /// What goes to `from` goes to `to` instead, at the same level; not in a cue that goes there already.
    fn change_bus(self, from: Option<String>, to: String) -> Patch {
        self.patch(move |sends| {
            if !sends_to(sends, &to)
                && let Some(send) = send_mut(sends, from.as_deref())
            {
                send.bus.clone_from(&to);
            }
        })
    }

    fn change_level(self, bus: Option<Rc<str>>, level_db: f64) -> Patch {
        self.patch(move |sends| {
            if let Some(send) = send_mut(sends, bus.as_deref()) {
                send.level_db = level_db;
            }
        })
    }

    /// Adds `bus` to the cues that lack it, at the level `start` gives for each.
    pub(super) fn add(self, bus: String, start: impl Fn(&Cue) -> f64 + 'static) -> Patch {
        patch(move |cue: &mut Cue| {
            let level_db = start(cue);
            if let Some(sends) = self.of_mut(cue).filter(|sends| !sends_to(sends, &bus)) {
                sends.push(BusSend { bus: bus.clone(), level_db });
            }
        })
    }

    /// Takes `bus` from a cue that can do without it or has another one.
    fn remove(self, bus: String) -> Patch {
        patch(move |cue: &mut Cue| {
            let spare = self.spare(cue);
            if let Some(sends) = self.of_mut(cue)
                && (spare || sends.iter().any(|send| send.bus != bus))
            {
                sends.retain(|send| send.bus != bus);
            }
        })
    }
}

/// Whether `volume` can fade sends, to a level or (`by_step`) by a step.
fn fades(volume: &VolumeCue, by_step: bool) -> bool {
    volume.can_fade_sends() && (volume.action == VolumeAction::FadeBy) == by_step
}

/// A line of the group.
#[derive(Clone, Debug, PartialEq)]
struct Line {
    /// The bus's id; `None`: the only bus of each cue, which differ.
    bus: Option<String>,
    level: Shared<f64>,
    /// How many of the cues go there.
    cues: usize,
    /// How many of them can do without it.
    removable: usize,
}

impl Line {
    /// The line of `bus` (`None`: of the only bus of each cue) for cues with these sends; `spare` says of each cue, by
    /// its place, whether it can do without any.
    fn new(all: &[&[BusSend]], spare: impl Fn(usize) -> bool, bus: Option<&str>) -> Self {
        let there = |send: &&BusSend| bus.is_none_or(|bus| send.bus == bus);
        let found: Vec<_> = (all.iter().enumerate())
            .filter_map(|(at, sends)| {
                Some((sends.iter().find(there)?.level_db, sends.len() > 1 || spare(at)))
            })
            .collect();
        let first = found.first().map_or(0.0, |(level, _)| *level);
        let same = found.iter().all(|(level, _)| *level == first);
        Self {
            bus: bus.map(str::to_owned),
            level: if same { Shared::Same(first) } else { Shared::Mixed },
            cues: found.len(),
            removable: found.iter().filter(|(_, removable)| *removable).count(),
        }
    }
}

/// The busses any of these sends go to, in their order.
fn busses_of<'a>(all: &[&'a [BusSend]]) -> Vec<&'a str> {
    let mut busses: Vec<&str> = Vec::new();
    for send in all.iter().copied().flatten() {
        if !busses.contains(&send.bus.as_str()) {
            busses.push(&send.bus);
        }
    }
    busses
}

/// The lines for sound and playlist cues with these sends.
fn lines(all: &[&[BusSend]]) -> Vec<Line> {
    let busses = busses_of(all);
    if busses.len() > 1 && all.iter().all(|sends| sends.len() == 1) {
        return vec![Line::new(all, |_| false, None)];
    }
    busses.into_iter().map(|bus| Line::new(all, |_| false, Some(bus))).collect()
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

/// The group; every edited cue is a sound or playlist cue.
pub fn busses_group(
    edit: &CueEdit,
    rows: &Rows,
    store: &Entity<Store>,
    window: &mut Window,
    cx: &mut App,
) -> FieldGroup {
    let group = FieldGroup::new(t!("field.bus"));
    let Some(busses) = store.read(cx).show.as_ref().map(|show| show.view.show.busses.clone()) else {
        return group;
    };
    let lines = SendLines::new(Sends::Own, edit, rows, &busses);
    let drawn = lines.draw(lines.count() > 1, |_| None, window, cx);
    let next = next_bus(&busses, &lines.all);
    let tip = match next {
        Some(bus) => t!("sends.add_tip", bus = bus.name.as_str()),
        None if busses.len() > 1 => t!("sends.all_used"),
        None => t!("sends.only_bus"),
    };
    let add = next.map(|bus| Sends::Own.add(bus.id.clone(), |_| 0.0));
    let row = FieldRow::new(t!("sends.title"))
        .children(drawn)
        .children(lines.unknown())
        .child(div().flex().child(add_button("send-add", t!("sends.add"), tip, add, rows)));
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

/// The lines of the edited cues' sends.
pub(super) struct SendLines<'a> {
    sends: Sends,
    edit: &'a CueEdit,
    rows: &'a Rows,
    /// The show's.
    busses: &'a [Bus],
    /// Each cue's.
    all: Vec<&'a [BusSend]>,
    lines: Vec<Line>,
}

impl<'a> SendLines<'a> {
    pub(super) fn new(sends: Sends, edit: &'a CueEdit, rows: &'a Rows, busses: &'a [Bus]) -> Self {
        let cues = edit.cues();
        let all: Vec<&[BusSend]> = cues.iter().filter_map(|cue| sends.of(cue)).collect();
        let lines = match sends {
            Sends::Own => lines(&all),
            // Always one for each bus: what a cue fades can be removed, which needs a line of its own.
            Sends::Faded { .. } => {
                let spare = |at: usize| cues.get(at).is_some_and(|cue| sends.spare(cue));
                busses_of(&all).into_iter().map(|bus| Line::new(&all, spare, Some(bus))).collect()
            }
        };
        Self { sends, edit, rows, busses, all, lines }
    }

    pub(super) fn count(&self) -> usize {
        self.lines.len()
    }

    /// The lines. `several`: there is another one beside a line, so it shows its level at 0 dB too and can be removed.
    /// `note` gives what is said under the line of a bus (its id).
    pub(super) fn draw(
        &self,
        several: bool,
        note: impl Fn(&str) -> Option<AnyElement>,
        window: &mut Window,
        cx: &mut App,
    ) -> Vec<AnyElement> {
        let mut drawn = Vec::new();
        for (i, line) in self.lines.iter().enumerate() {
            let level = self.level(line, several, window, cx);
            let remove = line.bus.as_deref().filter(|_| several).map(|bus| self.remove_button(line, bus));
            let under = [some_cues(line.cues, self.all.len()), line.bus.as_deref().and_then(&note)];
            let label = bus_label(line, self.busses);
            let head = self.bus_select(line);
            let under = under.into_iter().flatten();
            drawn.push(line_of(("bus-send", i), label, head, level, remove, under));
        }
        drawn
    }

    /// A warning for each bus the show does not have.
    pub(super) fn unknown(&self) -> Vec<AnyElement> {
        let unknown =
            busses_of(&self.all).into_iter().filter(|id| !self.busses.iter().any(|bus| bus.id == *id));
        unknown
            .map(|bus| match self.sends {
                Sends::Own => warning(t!("value.bus_unknown", bus = bus)),
                Sends::Faded { .. } => warning(t!("value.fade_bus_unknown", bus = bus)),
            })
            .map(IntoElement::into_any_element)
            .collect()
    }

    /// The bus of a line: its own and those none of the cues goes to; for the only busses of several cues, all of them.
    fn bus_select(&self, line: &Line) -> impl IntoElement + use<> {
        let free = |bus: &&Bus| {
            line.bus
                .as_ref()
                .is_none_or(|own| *own == bus.id || !self.all.iter().any(|sends| sends_to(sends, &bus.id)))
        };
        let choices = self
            .busses
            .iter()
            .filter(free)
            .map(|bus| Choice::new(bus.id.clone(), bus.name.clone()))
            .collect();
        let choices = with_missing(choices, line.bus.as_ref(), line.bus.clone().unwrap_or_default());
        let (sends, setter, from) = (self.sends, self.rows.setter.clone(), line.bus.clone());
        select_or(
            "select-bus",
            choices,
            line.bus.as_ref(),
            t!("field.mixed").into(),
            self.rows.locked,
            bus_label(line, self.busses),
            move |to, _, cx| setter.set(sends.change_bus(from.clone(), to), false, cx),
        )
    }

    /// The level of a line, or its step. Not shown for the only bus of a sound at 0 dB.
    fn level(&self, line: &Line, several: bool, window: &mut Window, cx: &mut App) -> Option<AnyElement> {
        let by_step = self.sends == Sends::Faded { by_step: true };
        let name = match &line.bus {
            Some(bus) if by_step => t!("fade_levels.send_step", bus = bus_name(self.busses, bus)),
            Some(bus) => t!("sends.level", bus = bus_name(self.busses, bus)),
            None => t!("sends.level_each"),
        };
        let key = if by_step { "send-step" } else { "send-level" };
        let control = LevelControl {
            key: line.bus.as_ref().map_or(key.to_owned(), |bus| format!("{key}-{bus}")),
            name: name.into(),
            level: line.level.clone(),
            scale: if by_step { Scale::Step } else { Scale::Fader(TRAVEL) },
            needed: several || self.sends != Sends::Own || line.level != Shared::Same(0.0),
        };
        // Changes by the bus's id, whatever the line shows by then.
        let (sends, bus) = (self.sends, line.bus.as_deref().map(Rc::from));
        let write = move |level: f64| sends.change_level(bus.clone(), level);
        control.draw(write, self.edit, self.rows, window, cx)
    }

    /// Takes the bus from the cues that can do without it.
    fn remove_button(&self, line: &Line, bus: &str) -> AnyElement {
        let name = bus_name(self.busses, bus);
        let several = self.all.len() > 1;
        let (name, last, rest) = match self.sends {
            Sends::Own => (t!("sends.remove", bus = name), t!("sends.last"), t!("sends.remove_rest")),
            Sends::Faded { .. } => {
                (t!("fade_levels.remove", bus = name), t!("fade_levels.last"), t!("fade_levels.remove_rest"))
            }
        };
        let tip = if line.removable == 0 {
            Some(last)
        } else {
            (line.removable < line.cues && several).then_some(rest)
        };
        let change = (line.removable > 0).then(|| self.sends.remove(bus.to_owned()));
        remove_button(name, tip, change, self.rows)
    }
}

/// A line: `head`, then its level, which goes under the head where there is no room beside it, and the button that
/// removes it; `under` below them.
pub(super) fn line_of(
    id: impl Into<ElementId>,
    label: SharedString,
    head: impl IntoElement,
    level: Option<AnyElement>,
    remove: Option<AnyElement>,
    under: impl IntoIterator<Item = AnyElement>,
) -> AnyElement {
    let fields = div()
        .flex()
        .flex_1()
        .min_w_0()
        .flex_wrap()
        .items_center()
        .gap_x(space(2.0))
        .gap_y(space(1.0))
        .child(div().flex_1().min_w(space(28.0)).child(head))
        .children(level);
    div()
        .id(id)
        .role(Role::Group)
        .aria_label(label)
        .flex()
        .flex_col()
        .gap(space(1.0))
        .child(div().flex().items_center().gap(space(1.5)).child(fields).children(remove))
        .children(under)
        .test_support()
        .into_any_element()
}

/// How many of the edited cues a line is of, where not all are.
pub(super) fn some_cues(count: usize, total: usize) -> Option<AnyElement> {
    (count < total).then(|| {
        let some = SharedString::from(t!("sends.some", count = count, total = total));
        hint(some.clone())
            .id("send-some")
            .role(Role::Label)
            .aria_label(some)
            .test_support()
            .into_any_element()
    })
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

/// What a [`LevelControl`] sets.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Scale {
    /// A level, up to the maximum of these limits; the slider's bottom, their minimum, is silence.
    Fader(LevelLimits),
    /// A step up or down.
    Step,
}

/// The level of a line: for one cue a slider that a running cue follows, with the level beside it, for several, and
/// for a step, a number.
pub(super) struct LevelControl {
    /// Tells it apart; other than by its scale.
    pub key: String,
    pub name: SharedString,
    pub level: Shared<f64>,
    pub scale: Scale,
    /// Without it, it is only shown while the level is just being set: at 0 dB on its way, a slider or field that
    /// went would take the drag or the keys with it.
    pub needed: bool,
}

impl LevelControl {
    pub(super) fn draw(
        self,
        write: impl Fn(f64) -> Patch + Clone + 'static,
        edit: &CueEdit,
        rows: &Rows,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<AnyElement> {
        let Self { key, name, level, scale, needed } = self;
        let mixed = level.is_mixed();
        let (min, max) = match scale {
            Scale::Fader(limits) => (SILENCE_DB, limits.max_db),
            Scale::Step => (-VolumeCue::STEP_DB, VolumeCue::STEP_DB),
        };
        let spec = NumberSpec { min: Some(min), max: Some(max), step: 0.5, integer: false, optional: mixed };
        let one = edit.single().and_then(|_| level.clone().shown());
        let (Some(level), Scale::Fader(limits)) = (one, scale) else {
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
                field.show(level.shown(), rows.locked, window, cx);
            });
            let shown = needed || field.read(cx).has_focus(window, cx);
            return shown.then(|| div().w(space(28.0)).child(field).into_any_element());
        };
        let slider = level_slider(&key, "send-level", name, limits, window, cx);
        let on_travel = move |db: f64| if db <= limits.min_db { SILENCE_DB } else { round_fader_db(db) };
        slider.update(cx, |slider, cx| {
            rows.setter.slide(slider, on_travel, write, cx);
            slider.number(spec, Some("dB".into()), window, cx);
            slider.format(move |value| db(Some(on_travel(value))));
            slider.show(level.clamp(limits.min_db, limits.max_db), level, rows.locked, window, cx);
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
}

/// A button that makes `change` and adds a line by it; disabled without one. `tip` explains it, also disabled.
pub(super) fn add_button(
    id: &'static str,
    label: String,
    tip: String,
    change: Option<Patch>,
    rows: &Rows,
) -> impl IntoElement + use<> {
    let setter = rows.setter.clone();
    let enabled = !rows.locked && change.is_some();
    let button = small_button(id, label, enabled).on_click(move |_, window, cx| {
        commit_typing(window, cx);
        if let Some(change) = change.clone() {
            setter.set(change, false, cx);
        }
    });
    // The tooltip explains the disabled button too, so it sits on a wrapper.
    div().id(ElementId::Name(format!("{id}-wrap").into())).flex().child(button).with_tip(Tip::new(tip))
}

/// The button that removes a line by `change`; disabled without one.
pub(super) fn remove_button(
    name: String,
    tip: Option<String>,
    change: Option<Patch>,
    rows: &Rows,
) -> AnyElement {
    let setter = rows.setter.clone();
    let button = ghost("send-remove", !rows.locked && change.is_some())
        .size(space(7.0))
        .flex_none()
        .rounded(radius::MD)
        .accessibility_label(name)
        .on_click(move |_, window, cx| {
            // What is typed in another line stays.
            commit_typing(window, cx);
            if let Some(change) = change.clone() {
                setter.set(change, false, cx);
            }
        })
        .child(div().flex().child(icon(Icon::X, px(19.2))));
    // The tooltip explains the disabled button too, so it sits on a wrapper.
    div()
        .id("send-remove-wrap")
        .flex()
        .flex_none()
        .when_some(tip, |this, tip| this.with_tip(Tip::new(tip)))
        .child(button)
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use jq_show::{ControlKind, SoundCue, Targets};

    use super::*;

    fn move_send(from: Option<String>, to: String) -> Patch {
        Sends::Own.change_bus(from, to)
    }

    fn set_level(bus: Option<Rc<str>>, level_db: f64) -> Patch {
        Sends::Own.change_level(bus, level_db)
    }

    fn add_send(bus: String) -> Patch {
        Sends::Own.add(bus, |_| 0.0)
    }

    fn remove_send(bus: String) -> Patch {
        Sends::Own.remove(bus)
    }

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

    fn fade(action: VolumeAction, keep_level: bool, sends: &[BusSend]) -> Cue {
        let targets = Targets::All(jq_show::AllKeyword::All);
        let CueKind::Volume(volume) = CueKind::control(ControlKind::Volume, targets) else { panic!() };
        let volume = VolumeCue { action, keep_level, sends: sends.to_vec(), ..volume };
        Cue::new(CueKind::Volume(volume))
    }

    /// A volume cue can lose its last send only while it fades the cue level too.
    #[test]
    fn a_volume_cue_keeps_something_to_fade() {
        let to = Sends::Faded { by_step: false };
        let side = [send("side", -6.0)];
        let left = |keep_level: bool| {
            let mut cue = fade(VolumeAction::FadeTo, keep_level, &side);
            to.remove("side".into())(&mut cue);
            to.of(&cue).unwrap().len()
        };
        assert_eq!((left(false), left(true)), (0, 1));
        let line = |spare: bool| Line::new(&[&side, &[]], |_| spare, Some("side"));
        assert_eq!((line(true).cues, line(true).removable), (1, 1));
        assert_eq!(line(false).removable, 0);
    }

    /// A step that comes late is not taken as a level, nor the other way round.
    #[test]
    fn steps_and_levels_do_not_mix() {
        let sends = [send("side", 0.0)];
        let (to, by) = (Sends::Faded { by_step: false }, Sends::Faded { by_step: true });
        for (action, set, reached) in [
            (VolumeAction::FadeBy, by, true),
            (VolumeAction::FadeBy, to, false),
            (VolumeAction::FadeTo, to, true),
            (VolumeAction::FadeTo, by, false),
            (VolumeAction::FadeOut, to, false),
        ] {
            let mut cue = fade(action, false, &sends);
            set.change_level(Some("side".into()), -3.0)(&mut cue);
            let CueKind::Volume(volume) = &cue.kind else { panic!() };
            assert_eq!(volume.sends[0].level_db == -3.0, reached, "{action:?} {set:?}");
        }
    }
}
