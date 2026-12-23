//! The levels a volume cue fades, to a level or by a step: that of its targets (the cue level) and how loud they go to
//! single busses (their sends).
//!
//! A cue that fades only the cue level has one number for it and "+ Send" ([`FadeLevels::only_cue_level`]). Otherwise
//! there is a line for the cue level, then one for each bus with select, level and remove button, as a sound cue has
//! for its sends ([`super::busses`]), then "+ Send" and, where the cue level was removed, "+ Cue level". Something to
//! fade always stays: the only line has no remove button, and among several cues, those with nothing else keep theirs.
//!
//! "+ Send" takes the first bus of the show that is not listed yet and that a target goes to, else the first not listed
//! yet. What is added starts where the first target that has it is saved, so it changes nothing until it is set, or at a
//! step of 0 dB. For one cue, a line whose bus none of its targets goes to says so.
//!
//! With several cues there is a line for each bus any of them fades the send to; what holds for sound cues then holds
//! here, except that cues with one bus each are not drawn as one line.

use std::collections::HashMap;
use std::rc::Rc;

use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Role, SharedString, TestSupportExt, Window, div, rgb};
use jq_show::{
    Bus, BusSend, Cue, CueId, CueKind, LevelLimits, SILENCE_DB, Targets, VolumeAction, VolumeCue, sends_to,
};

use super::busses::{LevelControl, Scale, SendLines, Sends, add_button, line_of, remove_button, some_cues};
use super::edit::{CueEdit, Patch, Shared, patch, shared};
use super::rows::{FieldRow, Rows, warning};
use crate::control::{Sounding, sounding_targets};
use crate::i18n::t;
use crate::theme::{StyleExt, color, space, text};
use crate::widgets::hint;

/// The volume cue in `cue`.
fn volume(cue: &Cue) -> Option<&VolumeCue> {
    match &cue.kind {
        CueKind::Volume(volume) => Some(volume),
        _ => None,
    }
}

/// Changes a volume cue that can fade sends and goes to a level, or (`by_step`) by a step.
fn fade_patch(by_step: bool, change: impl Fn(&mut VolumeCue, CueId) + 'static) -> Patch {
    patch(move |cue| {
        let id = cue.id;
        if let CueKind::Volume(volume) = &mut cue.kind
            && volume.can_fade_sends()
            && (volume.action == VolumeAction::FadeBy) == by_step
        {
            change(volume, id);
        }
    })
}

/// Sets the cue level, or its step, of the cues that fade it.
fn set_cue_level(by_step: bool, level_db: f64) -> Patch {
    fade_patch(by_step, move |volume, _| {
        if volume.fades_level() {
            volume.volume_db = Some(level_db);
        }
    })
}

/// Leaves the cue level alone in the cues that fade a send.
fn remove_cue_level(by_step: bool) -> Patch {
    fade_patch(by_step, |volume, _| volume.keep_level |= !volume.sends.is_empty())
}

/// Fades the cue level again in the cues that leave it alone, from what `start` has for each, else 0 dB.
fn add_cue_level(by_step: bool, start: HashMap<CueId, f64>) -> Patch {
    fade_patch(by_step, move |volume, id| {
        if !volume.fades_level() {
            (volume.keep_level, volume.volume_db) = (false, Some(start.get(&id).copied().unwrap_or(0.0)));
        }
    })
}

/// The sends a cue fades, and the cues it acts on.
type Fade<'a> = (&'a [BusSend], Rc<Vec<Sounding>>);

/// The bus "+ Send" adds: the first of the show that a target of a cue without it goes to, else the first a cue is
/// without.
fn next_bus<'a>(busses: &'a [Bus], fades: &[Fade]) -> Option<&'a Bus> {
    let lacking = |bus: &Bus, wanted: &dyn Fn(&[Sounding]) -> bool| {
        fades.iter().any(|(sends, targets)| !sends_to(sends, &bus.id) && wanted(targets))
    };
    let heard =
        |bus: &&Bus| lacking(bus, &|targets| targets.iter().any(|target| sends_to(&target.sends, &bus.id)));
    busses.iter().find(heard).or_else(|| busses.iter().find(|bus| lacking(bus, &|_| true)))
}

/// The level the first of `targets` that goes to `bus` has saved for it.
fn saved_send(targets: &[Sounding], bus: &str) -> Option<f64> {
    targets.iter().flat_map(|target| &target.sends).find(|send| send.bus == bus).map(|send| send.level_db)
}

/// Which of a cue's targets go to a bus, where not all do.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Reach {
    None,
    /// Only some of the chosen ones.
    Some,
}

/// How `targets`, found as `sounding`, go to `bus`; `None` if all do, or if there are none to tell by. "All" and the
/// cues of a bus take in whatever goes there, so some is as it should be.
fn reach(targets: &Targets, sounding: &[Sounding], bus: &str) -> Option<Reach> {
    let there = sounding.iter().filter(|target| sends_to(&target.sends, bus)).count();
    match there {
        _ if there == sounding.len() => None,
        0 => Some(Reach::None),
        _ => matches!(targets, Targets::Cues(_)).then_some(Reach::Some),
    }
}

/// The levels the edited cues fade; all of them can fade sends and do the same with them.
pub(super) struct FadeLevels<'a> {
    edit: &'a CueEdit,
    rows: &'a Rows,
    by_step: bool,
    busses: Vec<Bus>,
    limits: LevelLimits,
    /// What each cue acts on.
    targets: Vec<Rc<Vec<Sounding>>>,
}

impl<'a> FadeLevels<'a> {
    pub(super) fn new(edit: &'a CueEdit, rows: &'a Rows, by_step: bool, cx: &App) -> Self {
        let Some(show) = rows.store.read(cx).show.as_ref() else {
            let (busses, limits, targets) = Default::default();
            return Self { edit, rows, by_step, busses, limits, targets };
        };
        // What takes in every cue is found once for all that have the same.
        let mut wide: Vec<(&Targets, Rc<Vec<Sounding>>)> = Vec::new();
        let mut targets = Vec::new();
        for cue in edit.cues() {
            let own = cue.kind.targets();
            let known = own.and_then(|own| wide.iter().find(|(other, _)| *other == own));
            if let Some((_, known)) = known {
                targets.push(known.clone());
                continue;
            }
            let found = Rc::new(sounding_targets(show, cue));
            if let Some(own @ (Targets::All(_) | Targets::Bus { .. })) = own {
                wide.push((own, found.clone()));
            }
            targets.push(found);
        }
        let (busses, limits) = (show.view.show.busses.clone(), show.view.show.level_limits);
        Self { edit, rows, by_step, busses, limits, targets }
    }

    fn volumes(&self) -> impl Iterator<Item = &'a VolumeCue> {
        self.edit.cues().iter().filter_map(volume)
    }

    /// Whether every cue fades the cue level and no send.
    pub(super) fn only_cue_level(&self) -> bool {
        self.volumes().all(|volume| volume.fades_level() && volume.sends.is_empty())
    }

    /// What `level` finds in each cue's targets, by cue; 0 for a step.
    fn start(&self, level: impl Fn(&[Sounding]) -> Option<f64>) -> HashMap<CueId, f64> {
        let cues = self.edit.cues().iter().zip(&self.targets).filter(|_| !self.by_step);
        cues.filter_map(|(cue, targets)| Some((cue.id, level(targets)?))).collect()
    }

    /// The row with a line for each level.
    pub(super) fn row(&self, window: &mut Window, cx: &mut App) -> FieldRow {
        let sends =
            SendLines::new(Sends::Faded { by_step: self.by_step }, self.edit, self.rows, &self.busses);
        let cue_level = self.volumes().any(VolumeCue::fades_level);
        let several = usize::from(cue_level) + sends.count() > 1;
        let cue_level = cue_level.then(|| self.cue_level_line(several, window, cx));
        let title = if self.by_step { t!("fade_levels.steps") } else { t!("fade_levels.levels") };
        FieldRow::new(title)
            .children(cue_level)
            .children(sends.draw(several, |bus| self.note(bus), window, cx))
            .children(sends.unknown())
            .child(self.add_buttons())
    }

    /// The line of the cue level: of the cues that fade it.
    fn cue_level_line(&self, several: bool, window: &mut Window, cx: &mut App) -> AnyElement {
        let by_step = self.by_step;
        let cues: Vec<Cue> = (self.edit.cues().iter())
            .filter(|cue| volume(cue).is_some_and(VolumeCue::fades_level))
            .cloned()
            .collect();
        let none = if by_step { 0.0 } else { SILENCE_DB };
        let level = shared(&cues, |cue| volume(cue).and_then(|volume| volume.volume_db).unwrap_or(none));
        let label = SharedString::from(t!("fade_levels.cue"));
        let control = LevelControl {
            key: if by_step { "fade-cue-step" } else { "fade-cue-level" }.into(),
            name: if by_step { t!("fade_levels.cue_step").into() } else { label.clone() },
            level: level.unwrap_or(Shared::Mixed),
            scale: if by_step { Scale::Step } else { Scale::Fader(self.limits) },
            needed: true,
        };
        let write = move |level| set_cue_level(by_step, level);
        let level = control.draw(write, self.edit, self.rows, window, cx);
        let removable =
            cues.iter().filter_map(volume).filter(|volume| !volume.faded_sends().is_empty()).count();
        let remove = several.then(|| {
            let tip = if removable == 0 {
                Some(t!("fade_levels.last"))
            } else {
                (removable < cues.len()).then(|| t!("fade_levels.remove_rest"))
            };
            let change = (removable > 0).then(|| remove_cue_level(by_step));
            remove_button(t!("fade_levels.remove_cue"), tip, change, self.rows)
        });
        let head = div()
            .flex()
            .min_h(space(8.0))
            .items_center()
            .text(text::arbitrary(13.0))
            .text_color(rgb(color::FG_2))
            .child(label.clone());
        let some = some_cues(cues.len(), self.edit.cues().len());
        line_of("cue-level", label, head, level, remove, some)
    }

    /// What one cue's line of `bus` says about its targets; a bus the show does not have has a warning of its own.
    fn note(&self, bus: &str) -> Option<AnyElement> {
        let targets = self.edit.single()?.kind.targets()?;
        self.busses.iter().find(|known| known.id == bus)?;
        let (note, told) = match reach(targets, self.targets.first()?, bus)? {
            Reach::None => {
                let told = t!("fade_levels.no_target");
                (warning(told.clone()), told)
            }
            Reach::Some => {
                let told = t!("fade_levels.some_targets");
                (hint(told.clone()), told)
            }
        };
        let note = note.id("send-note").role(Role::Label).aria_label(SharedString::from(told));
        Some(note.test_support().into_any_element())
    }

    /// "+ Send" and, where a cue leaves the cue level alone, "+ Cue level".
    pub(super) fn add_buttons(&self) -> impl IntoElement + use<> {
        let fades: Vec<Fade> =
            self.volumes().zip(&self.targets).map(|(cue, on)| (cue.faded_sends(), on.clone())).collect();
        let next = next_bus(&self.busses, &fades);
        let tip = match next {
            Some(bus) => t!("fade_levels.add_tip", bus = bus.name.as_str()),
            None => t!("fade_levels.all_used"),
        };
        let add = next.map(|bus| {
            let start = self.start(|targets| saved_send(targets, &bus.id));
            let start = move |cue: &Cue| start.get(&cue.id).copied().unwrap_or(0.0);
            Sends::Faded { by_step: self.by_step }.add(bus.id.clone(), start)
        });
        let cue_level = self.volumes().any(|volume| !volume.fades_level()).then(|| {
            let max = self.limits.max_db;
            let start = self.start(|targets| targets.first().map(|target| target.volume_db.min(max)));
            let change = Some(add_cue_level(self.by_step, start));
            let label = t!("fade_levels.add_cue");
            add_button("cue-level-add", label, t!("fade_levels.add_cue_tip"), change, self.rows)
        });
        div()
            .flex()
            .flex_wrap()
            .gap(space(1.5))
            .child(add_button("send-add", t!("sends.add"), tip, add, self.rows))
            .children(cue_level)
    }
}

#[cfg(test)]
mod tests {
    use jq_show::{AllKeyword, ControlKind};

    use super::*;

    fn on(volume_db: f64, sends: &[(&str, f64)]) -> Sounding {
        let send = |(bus, level_db): &(&str, f64)| BusSend { bus: (*bus).into(), level_db: *level_db };
        Sounding { volume_db, sends: sends.iter().map(send).collect() }
    }

    #[test]
    fn the_next_bus_is_one_a_target_goes_to() {
        let busses = ["main", "side", "foyer"].map(|id| Bus::new(id, id));
        let next = |fades: &[Fade]| next_bus(&busses, fades).map(|bus| bus.id.clone());
        let (main, foyer) = ([BusSend::new("main")], [BusSend::new("foyer")]);
        let targets = Rc::new(vec![on(0.0, &[("foyer", -3.0)])]);
        assert_eq!(next(&[(&[], targets.clone())]).as_deref(), Some("foyer"));
        assert_eq!(next(&[(&foyer, targets.clone())]).as_deref(), Some("main"), "none is left");
        assert_eq!(next(&[(&main, Rc::default())]).as_deref(), Some("side"));
        // The second cue has it, the first lacks it but acts on nothing there.
        assert_eq!(next(&[(&[], Rc::default()), (&foyer, targets)]).as_deref(), Some("main"));
        let every = busses.each_ref().map(|bus| BusSend::new(bus.id.clone()));
        assert_eq!(next(&[(&every, Rc::default())]), None);
    }

    #[test]
    fn a_line_tells_which_targets_it_reaches() {
        let sounds = [on(0.0, &[("main", 0.0)]), on(0.0, &[("main", -1.0), ("side", -2.0)])];
        let (chosen, all) = (Targets::Cues(Vec::new()), Targets::All(AllKeyword::All));
        assert_eq!(reach(&chosen, &sounds, "main"), None);
        assert_eq!(reach(&chosen, &sounds, "side"), Some(Reach::Some));
        assert_eq!(reach(&all, &sounds, "side"), None);
        assert_eq!(reach(&all, &sounds, "foyer"), Some(Reach::None));
        assert_eq!(reach(&chosen, &[], "foyer"), None, "no target to tell by");
        assert_eq!(saved_send(&sounds, "side"), Some(-2.0));
        assert_eq!(saved_send(&sounds, "foyer"), None);
    }

    /// The cue level goes only where a send stays, and comes back at a level, never as the silence of none.
    #[test]
    fn the_cue_level_goes_and_comes_back() {
        let targets = Targets::All(AllKeyword::All);
        let CueKind::Volume(mut fade) = CueKind::control(ControlKind::Volume, targets) else { panic!() };
        fade.set_action(VolumeAction::FadeTo);
        fade.volume_db = None;
        let mut cue = Cue::new(CueKind::Volume(fade));
        let id = cue.id;
        let state = |cue: &Cue| volume(cue).map(|volume| (volume.keep_level, volume.volume_db)).unwrap();
        remove_cue_level(false)(&mut cue);
        assert_eq!(state(&cue), (false, None), "nothing else to fade");
        Sends::Faded { by_step: false }.add("side".into(), |_| -4.0)(&mut cue);
        remove_cue_level(true)(&mut cue);
        assert!(!state(&cue).0, "no step");
        remove_cue_level(false)(&mut cue);
        assert!(state(&cue).0);
        set_cue_level(false, -9.0)(&mut cue);
        assert_eq!(state(&cue), (true, None), "a late one is not taken");
        let mut other = cue.clone();
        add_cue_level(false, HashMap::from([(id, -7.0)]))(&mut cue);
        assert_eq!(state(&cue), (false, Some(-7.0)));
        add_cue_level(false, HashMap::new())(&mut other);
        assert_eq!(state(&other), (false, Some(0.0)));
        set_cue_level(false, -9.0)(&mut other);
        assert_eq!(state(&other), (false, Some(-9.0)));
    }
}
