//! Busses: what the sounds of a show are mixed on, and how loud a cue goes to each of them ([`BusSend`]).

use std::ops::RangeInclusive;

use serde::{Deserialize, Serialize};

use crate::effect::Effect;
use crate::model::{Cue, CueKind, LevelLimits, SILENCE_DB, Show, VolumeAction, omit_in_file};

/// Most busses a show can have. The engine has as many (checked in `jq-core`, which knows both).
pub const MAX_BUSSES: usize = 64;

/// A bus of the show. The device's channels it plays on are machine specific
/// and live in the machine's settings, never in the show.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Bus {
    pub id: String,
    pub name: String,
    /// Where its fader stands, dB: within [`LevelLimits::of_busses`] of the
    /// show's limits, [`SILENCE_DB`] for silence.
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub level_db: f64,
    /// What the sum goes through before the fader, in this order; at most [`MAX_EFFECTS`](crate::MAX_EFFECTS).
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub effects: Vec<Effect>,
}

impl Bus {
    /// The id of the bus every show has, which new cues go to.
    pub const MAIN: &str = "main";

    /// A bus at 0 dB without effects.
    pub fn new(id: impl Into<String>, name: impl Into<String>) -> Self {
        Self { id: id.into(), name: name.into(), level_db: 0.0, effects: Vec::new() }
    }
}

/// How loud a sound, live or playlist cue goes to a bus; of a volume cue, what it fades that to or by
/// ([`crate::VolumeCue::sends`]).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BusSend {
    /// The bus's id.
    pub bus: String,
    /// Added to the cue's level on this bus, dB, within [`BusSend::RANGE`]; [`SILENCE_DB`] is silence.
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub level_db: f64,
}

impl BusSend {
    /// The loudest send, dB.
    pub const MAX_DB: f64 = 12.0;
    /// From silence to the loudest.
    pub const RANGE: RangeInclusive<f64> = SILENCE_DB..=Self::MAX_DB;

    /// To `bus` at 0 dB.
    pub fn new(bus: impl Into<String>) -> Self {
        Self { bus: bus.into(), level_db: 0.0 }
    }
}

/// Whether these sends go to the bus `bus`, at whatever level.
pub fn sends_to(sends: &[BusSend], bus: &str) -> bool {
    sends.iter().any(|send| send.bus == bus)
}

/// Whether two cues with these sends have a bus in common.
pub fn share_bus(one: &[BusSend], other: &[BusSend]) -> bool {
    one.iter().any(|send| sends_to(other, &send.bus))
}

/// Where a cue without sends of its own goes: to the main bus at 0 dB.
pub(crate) fn default_sends() -> Vec<BusSend> {
    vec![BusSend::new(Bus::MAIN)]
}

/// Leaves one send for each bus, the first of several for it.
fn one_for_each_bus(sends: &mut Vec<BusSend>) {
    let mut seen = std::collections::HashSet::new();
    sends.retain(|send| seen.insert(send.bus.clone()));
}

/// Brings sends to what a cue has: at least one, and one for each bus.
fn mend(sends: &mut Vec<BusSend>) {
    one_for_each_bus(sends);
    if sends.is_empty() {
        *sends = default_sends();
    }
}

/// Brings the levels of `sends` into `range`, but for sends that are among `before`.
fn cap(sends: &mut [BusSend], before: Option<&[BusSend]>, range: RangeInclusive<f64>) {
    let before = before.unwrap_or_default();
    for send in sends.iter_mut().filter(|send| !before.contains(send)) {
        send.level_db = send.level_db.clamp(*range.start(), *range.end());
    }
}

impl CueKind {
    /// The busses a sound, live or playlist cue goes to; `None` for one that makes no sound itself, a group too, and a volume
    /// cue, which only fades how loud others go there ([`crate::VolumeCue::faded_sends`]).
    pub fn busses(&self) -> Option<&[BusSend]> {
        match self {
            CueKind::Sound(sound) => Some(&sound.busses),
            CueKind::Live(live) => Some(&live.busses),
            CueKind::Playlist(playlist) => Some(&playlist.busses),
            _ => None,
        }
    }

    /// [`CueKind::busses`], to be changed: never to none, nor to the same bus twice.
    pub fn busses_mut(&mut self) -> Option<&mut Vec<BusSend>> {
        match self {
            CueKind::Sound(sound) => Some(&mut sound.busses),
            CueKind::Live(live) => Some(&mut live.busses),
            CueKind::Playlist(playlist) => Some(&mut playlist.busses),
            _ => None,
        }
    }
}

impl Cue {
    /// Repairs the sends that a file edited by hand can have, of a group's cues too: none at all, which is as if they
    /// were missing, or several for one bus, of which the first counts. A volume cue may fade none.
    pub fn mend_busses(&mut self) {
        if let Some(sends) = self.kind.busses_mut() {
            mend(sends);
        }
        match &mut self.kind {
            CueKind::Volume(volume) => one_for_each_bus(&mut volume.sends),
            CueKind::Group(group) => group.cues.iter_mut().for_each(Cue::mend_busses),
            _ => {}
        }
    }

    /// Brings sends out of [`BusSend::RANGE`] into it, and those a volume cue fades into
    /// [`crate::VolumeCue::send_range`], those that differ from `before` (the cue as it was; `None` = all). The same
    /// number as a step and as a level differs.
    pub(crate) fn cap_changed_sends(&mut self, before: Option<&Cue>) {
        let old = before.map(|before| crate::model::with_inner([before])).unwrap_or_default();
        self.cap_sends(&old);
    }

    fn cap_sends(&mut self, old: &[&Cue]) {
        let before = old.iter().find(|cue| cue.id == self.id).map(|cue| &cue.kind);
        if let Some(sends) = self.kind.busses_mut() {
            cap(sends, before.and_then(CueKind::busses), BusSend::RANGE);
        }
        match &mut self.kind {
            CueKind::Volume(volume) => {
                let is_step = volume.action == VolumeAction::FadeBy;
                let before = match before {
                    Some(kind @ CueKind::Volume(before)) if kind.is_step() == is_step => {
                        Some(&before.sends[..])
                    }
                    _ => None,
                };
                let range = volume.send_range();
                cap(&mut volume.sends, before, range);
            }
            CueKind::Group(group) => group.cues.iter_mut().for_each(|cue| cue.cap_sends(old)),
            _ => {}
        }
    }
}

impl LevelLimits {
    /// The limits of a bus's fader: the show's, but always with room around 0 dB, where a bus changes nothing. A show
    /// may keep its cues below that.
    pub fn of_busses(self) -> Self {
        Self { max_db: self.max_db.max(0.0), min_db: self.min_db.min(-Self::MIN_GAP) }
    }
}

impl Show {
    /// [`Cue::mend_busses`] of every cue.
    pub(crate) fn mend_busses(&mut self) {
        self.roots_mut().for_each(Cue::mend_busses);
    }

    /// The bus with this id.
    pub fn bus(&self, id: &str) -> Option<&Bus> {
        self.busses.iter().find(|bus| bus.id == id)
    }

    pub fn bus_mut(&mut self, id: &str) -> Option<&mut Bus> {
        self.busses.iter_mut().find(|bus| bus.id == id)
    }

    /// The busses that are mixed, by id, with their levels: the show's, each once, up to [`MAX_BUSSES`], the main bus
    /// before all others. That one is mixed even if a file edited by hand lacks it. Cues on busses beyond are silent
    /// there ([`crate::ValueIssue::BusBeyondLimit`]).
    pub fn mixed_busses(&self) -> Vec<(&str, f64)> {
        let main = (Bus::MAIN, self.bus(Bus::MAIN).map_or(0.0, |bus| bus.level_db));
        let mut seen = std::collections::HashSet::from([Bus::MAIN]);
        let others = self.busses.iter().filter(|bus| seen.insert(&bus.id));
        let others = others.map(|bus| (bus.id.as_str(), bus.level_db));
        std::iter::once(main).chain(others).take(MAX_BUSSES).collect()
    }

    /// Where a cue with these sends plays: what goes to a bus the show does not have goes to the main one, unless the
    /// cue goes there anyway; the first of several such sends counts.
    pub fn heard_sends(&self, sends: &[BusSend]) -> Vec<BusSend> {
        let (mut heard, unknown): (Vec<_>, Vec<_>) =
            sends.iter().cloned().partition(|send| self.bus(&send.bus).is_some());
        if let Some(send) = unknown.into_iter().next()
            && !sends_to(&heard, Bus::MAIN)
        {
            heard.push(BusSend { bus: Bus::MAIN.into(), ..send });
        }
        if heard.is_empty() { default_sends() } else { heard }
    }

    /// The name of the bus `id`; the id of one the show does not have.
    pub fn bus_name<'a>(&'a self, id: &'a str) -> &'a str {
        self.bus(id).map_or(id, |bus| &bus.name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{AllKeyword, ControlKind, GroupCue, PlaylistCue, SoundCue, Targets, VolumeCue};

    fn send(bus: &str, level_db: f64) -> BusSend {
        BusSend { bus: bus.into(), level_db }
    }

    fn sound(busses: Vec<BusSend>) -> Cue {
        Cue::new(CueKind::Sound(SoundCue { busses, ..SoundCue::new("a.wav") }))
    }

    fn volume(action: VolumeAction, sends: Vec<BusSend>) -> Cue {
        let mut cue = Cue::new(CueKind::control(ControlKind::Volume, Targets::All(AllKeyword::All)));
        let fade = faded(&mut cue);
        (fade.action, fade.sends) = (action, sends);
        cue
    }

    fn faded(cue: &mut Cue) -> &mut VolumeCue {
        let CueKind::Volume(volume) = &mut cue.kind else { panic!() };
        volume
    }

    fn grouped(cue: Cue) -> Cue {
        Cue::new(CueKind::Group(GroupCue { cues: vec![cue], ..GroupCue::default() }))
    }

    fn inner(group: &mut Cue) -> &mut Cue {
        let CueKind::Group(group) = &mut group.kind else { panic!() };
        &mut group.cues[0]
    }

    #[test]
    fn cues_share_a_bus_if_any_is_the_same() {
        let (main, both) = ([send("main", 0.0)], [send("foyer", 0.0), send("main", SILENCE_DB)]);
        assert!(share_bus(&main, &both) && share_bus(&both, &main), "at whatever level");
        assert!(!share_bus(&main, &[send("foyer", 0.0)]));
        assert!(!share_bus(&main, &[]));
        assert!(sends_to(&both, "foyer") && !sends_to(&main, "foyer"));
    }

    #[test]
    fn a_playlists_item_goes_where_the_playlist_does() {
        let busses = vec![send("foyer", -3.0), send("main", 0.0)];
        let list = PlaylistCue { busses: busses.clone(), ..PlaylistCue::new(vec!["a.wav".into()]) };
        assert_eq!(list.item(0).unwrap().busses, busses);
    }

    #[test]
    fn sends_are_mended_in_groups_too() {
        let twice = vec![send("foyer", -3.0), send("main", 1.0), send("foyer", 2.0)];
        let list = Cue::new(CueKind::Playlist(PlaylistCue { busses: vec![], ..PlaylistCue::new(vec![]) }));
        let group = GroupCue { cues: vec![sound(twice), list], ..GroupCue::default() };
        let mut cue = Cue::new(CueKind::Group(group));
        cue.mend_busses();
        let CueKind::Group(group) = &cue.kind else { unreachable!() };
        assert_eq!(group.cues[0].kind.busses().unwrap(), [send("foyer", -3.0), send("main", 1.0)]);
        assert_eq!(group.cues[1].kind.busses().unwrap(), default_sends());
        assert_eq!(cue.kind.busses(), None);
    }

    #[test]
    fn a_volume_cue_fades_each_bus_once_and_may_fade_none() {
        let twice = vec![send("foyer", -3.0), send("main", 1.0), send("foyer", 2.0)];
        for (sends, mended) in [(twice, vec![send("foyer", -3.0), send("main", 1.0)]), (vec![], vec![])] {
            let mut group = grouped(volume(VolumeAction::FadeTo, sends));
            group.mend_busses();
            assert_eq!(faded(inner(&mut group)).sends, mended);
            assert_eq!(inner(&mut group).kind.busses(), None, "it makes no sound there");
        }
    }

    #[test]
    fn only_changed_sends_of_a_volume_cue_are_brought_into_their_range() {
        let limits = LevelLimits::default();
        let step = VolumeCue::STEP_DB;
        for (action, range) in [(VolumeAction::FadeTo, BusSend::RANGE), (VolumeAction::FadeBy, -step..=step)]
        {
            let (min, max) = range.into_inner();
            let mut before = grouped(volume(action, vec![send("main", 200.0)]));
            let mut group = before.clone();
            group.cap_changed_levels(Some(&before), limits);
            assert_eq!(group, before, "read from the file, untouched");
            faded(inner(&mut group)).sends.extend([send("foyer", 200.0), send("x", -200.0), send("y", 3.0)]);
            group.cap_changed_levels(Some(&before), limits);
            let expected = [send("main", 200.0), send("foyer", max), send("x", min), send("y", 3.0)];
            assert_eq!(faded(inner(&mut group)).sends, expected);
            inner(&mut before).cap_changed_levels(None, limits);
            assert_eq!(faded(inner(&mut before)).sends, [send("main", max)]);
        }
        // A step that is taken for a level is another value.
        let before = volume(VolumeAction::FadeBy, vec![send("main", 20.0)]);
        let mut cue = before.clone();
        faded(&mut cue).action = VolumeAction::FadeTo;
        cue.cap_changed_levels(Some(&before), limits);
        assert_eq!(faded(&mut cue).sends, [send("main", BusSend::MAX_DB)]);
    }

    #[test]
    fn only_changed_sends_are_brought_into_their_range() {
        let before = sound(vec![send("main", 20.0), send("foyer", 0.0)]);
        let mut cue = before.clone();
        cue.cap_changed_levels(Some(&before), LevelLimits::default());
        assert_eq!(cue, before, "read from the file, untouched");
        *cue.kind.busses_mut().unwrap() = vec![send("main", 20.0), send("foyer", 30.0), send("x", -300.0)];
        let mut group = Cue::new(CueKind::Group(GroupCue { cues: vec![cue], ..GroupCue::default() }));
        group.cap_changed_levels(Some(&before), LevelLimits::default());
        let CueKind::Group(inner) = &group.kind else { unreachable!() };
        let expected = [send("main", 20.0), send("foyer", BusSend::MAX_DB), send("x", SILENCE_DB)];
        assert_eq!(inner.cues[0].kind.busses().unwrap(), expected);
    }

    #[test]
    fn what_goes_to_an_unknown_bus_is_heard_on_main_once() {
        let mut show = Show::default();
        show.busses.push(Bus::new("foyer", "Foyer"));
        let heard = |sends: &[BusSend]| show.heard_sends(sends);
        assert_eq!(heard(&[send("foyer", -3.0)]), [send("foyer", -3.0)]);
        assert_eq!(heard(&[send("a", -6.0), send("foyer", 0.0)]), [send("foyer", 0.0), send("main", -6.0)]);
        assert_eq!(heard(&[send("a", -6.0), send("main", 1.0)]), [send("main", 1.0)]);
        assert_eq!(heard(&[send("a", -6.0), send("b", 0.0)]), [send("main", -6.0)]);
        assert_eq!(heard(&[]), default_sends());
        show.busses.clear();
        assert_eq!(show.heard_sends(&[send("main", -2.0)]), [send("main", -2.0)]);
    }

    #[test]
    fn at_most_64_busses_are_mixed_and_main_always() {
        let busses = (0..70).map(|i| Bus::new(format!("b{i}"), "B")).collect();
        let mut show = Show { busses, ..Show::default() };
        show.busses.insert(3, Bus::new("b0", "again"));
        let ids = |show: &Show| -> Vec<String> {
            show.mixed_busses().iter().map(|(id, _)| (*id).to_owned()).collect()
        };
        let mixed = ids(&show);
        assert_eq!((mixed.len(), &mixed[..3]), (MAX_BUSSES, &["main", "b0", "b1"].map(String::from)[..]));
        assert_eq!(mixed[63], "b62");
        show.busses.push(Bus { level_db: -3.0, ..Bus::new("main", "Main") });
        assert_eq!(show.mixed_busses()[0], ("main", -3.0));
        assert_eq!(ids(&show), mixed);
    }

    #[test]
    fn a_bus_can_always_stand_at_0_db() {
        let limits = |min_db, max_db| LevelLimits { min_db, max_db };
        assert_eq!(limits(-60.0, 6.0).of_busses(), limits(-60.0, 6.0));
        assert_eq!(limits(-60.0, -10.0).of_busses(), limits(-60.0, 0.0));
        assert_eq!(limits(3.0, 20.0).of_busses(), limits(-6.0, 20.0));
    }
}
