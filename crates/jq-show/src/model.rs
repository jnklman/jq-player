use std::collections::{BTreeMap, HashMap, HashSet};
use std::ops::RangeInclusive;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::board::BoardPage;
use crate::bus::{Bus, BusSend, default_sends};
use crate::curve::{FadeCurve, FadeCurves, FadeShape};
use crate::input::{Input, LiveCue};
use crate::parts::Part;

pub const FORMAT: &str = "jqshow";
/// Version of the show file, raised when a minor or major release adds
/// something that programs before it would lose on saving; what a patch
/// release writes never changes. A show with a higher version is refused as
/// too new; one below [`BASE_VERSION`] is converted on opening. A show is
/// written with the lowest version that holds all of it (`needed_version`),
/// so older programs still open what they know completely.
pub const VERSION: u32 = 7;
/// The lowest version read as it is and the lowest written. Files of the
/// versions before are converted by [`crate::migrate`], the only place that
/// knows them.
pub const BASE_VERSION: u32 = 7;

/// How deep groups nest: a group in a group in a group, no deeper.
pub const MAX_GROUP_DEPTH: usize = 3;

/// The lowest file version that knows everything `show` uses. Whatever is
/// added to the show file after the release of [`BASE_VERSION`] is a case
/// here, under the version raised for it, with a line saying what it was.
fn needed_version(_show: &Show) -> u32 {
    BASE_VERSION
}

/// An id of its own type: random, stored as a UUID.
macro_rules! new_id {
    ($(#[$doc:meta])* $name:ident) => {
        $(#[$doc])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name(pub Uuid);

        impl $name {
            pub fn new() -> Self {
                Self(Uuid::new_v4())
            }
        }

        impl Default for $name {
            fn default() -> Self {
                Self::new()
            }
        }
    };
}
pub(crate) use new_id;

new_id! {
    /// Stable internal cue identity; references between cues use it, never the number.
    CueId
}

new_id! {
    /// Cues sharing one are instances of each other: the editor keeps
    /// everything but their identity, labels and list position identical (see
    /// [`Cue::copy_shared`]).
    LinkId
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Show {
    pub format: String,
    /// [`VERSION`]; in the file the one needed.
    pub version: u32,
    /// Stable identity; this machine's settings for the show (output and
    /// input routing, OSC addresses) are filed under it.
    pub id: Uuid,
    /// Name shown in the app; independent of the show file and folder names.
    pub name: String,
    /// Media folder, relative to the show file's folder.
    #[serde(default = "default_media_root", skip_serializing_if = "omit_default_media_root")]
    pub media_root: String,
    /// At most [`MAX_BUSSES`](crate::MAX_BUSSES).
    #[serde(default = "default_busses", skip_serializing_if = "omit_default_busses")]
    pub busses: Vec<Bus>,
    /// What live cues can play, at most [`MAX_INPUTS`](crate::MAX_INPUTS). What each is on a machine is up to its
    /// settings.
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub inputs: Vec<Input>,
    /// Whether a cue that sounds fades out the cues already running when it
    /// starts, unless it has a setting of its own ([`Cue::others`]).
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub exclusive: Exclusive,
    /// Keeps the show in show mode until unlocked (against slipping into
    /// edit mode during a performance).
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub show_mode_locked: bool,
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub level_limits: LevelLimits,
    /// Loudness that normalized cues are brought to, LUFS.
    #[serde(default = "default_loudness_target", skip_serializing_if = "omit_default_loudness_target")]
    pub loudness_target: f64,
    /// How cue numbers read, and so which number a new cue gets.
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub numbering: Numbering,
    /// New sound and playlist cues are normalized as soon as their files are
    /// measured.
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub normalize_on_import: bool,
    /// Network targets of OSC cues; a machine can override the address in
    /// its settings.
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub devices: Vec<NetDevice>,
    /// Named stopwatches (performance time, interval length); their time
    /// runs in the show controller, for the session only.
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub stopwatches: Vec<Stopwatch>,
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub cues: Vec<Cue>,
    /// The pages of the soundboard; their buttons' own cues are in no list.
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub soundboard: Vec<BoardPage>,
}

/// Volume that is silence whatever the limits (the bottom of a fader).
pub const SILENCE_DB: f64 = -120.0;

/// `cues` with each group's cues after the group, depth first.
pub fn with_inner<'a>(cues: impl IntoIterator<Item = &'a Cue>) -> Vec<&'a Cue> {
    fn walk<'a>(cues: impl IntoIterator<Item = &'a Cue>, out: &mut Vec<&'a Cue>) {
        for cue in cues {
            out.push(cue);
            if let CueKind::Group(group) = &cue.kind {
                walk(&group.cues, out);
            }
        }
    }
    let mut out = Vec::new();
    walk(cues, &mut out);
    out
}

/// Whether all `cues` are armed, as toggling several makes them alike: disarmed if they are, otherwise armed. `None`
/// without one that can be (scene markers cannot).
pub fn all_armed<'a>(cues: impl IntoIterator<Item = &'a Cue>) -> Option<bool> {
    let mut cues = cues.into_iter().filter(|cue| !cue.is_scene()).peekable();
    cues.peek()?;
    Some(cues.all(|cue| !cue.disarmed))
}

impl Cue {
    /// The volumes this cue and a group's cues set, by cue: a sound's,
    /// live cue's or playlist's volume, a fade's target (without one it fades to silence).
    pub fn levels(&self) -> Vec<(CueId, f64)> {
        let mut cue = self.clone();
        cue.levels_mut().into_iter().map(|(id, _, db)| (id, *db)).collect()
    }

    /// Each with the cue it is of and what it is a level of.
    fn levels_mut(&mut self) -> Vec<(CueId, LevelOf, &mut f64)> {
        let id = self.id;
        match &mut self.kind {
            CueKind::Sound(s) => vec![(id, LevelOf::Cue, &mut s.volume_db)],
            CueKind::Live(l) => vec![(id, LevelOf::Cue, &mut l.volume_db)],
            CueKind::Playlist(p) => vec![(id, LevelOf::Cue, &mut p.volume_db)],
            // A step is no level, and one the cue does not fade to sets nothing.
            CueKind::Volume(f)
                if f.action == VolumeAction::FadeBy || !(f.fades_level() || f.fades_bus().is_some()) =>
            {
                Vec::new()
            }
            CueKind::Volume(f) => {
                let of = if f.fades_bus().is_some() { LevelOf::Bus } else { LevelOf::Cue };
                f.volume_db.as_mut().map(|db| (id, of, db)).into_iter().collect()
            }
            CueKind::Group(g) => g.cues.iter_mut().flat_map(Cue::levels_mut).collect(),
            _ => Vec::new(),
        }
    }

    /// Lowers volumes above the maximum of `limits` (that of
    /// [`LevelLimits::of_busses`] where a bus is faded) to it, those that
    /// differ from `before` (the cue as it was; `None` = all) in the level or
    /// what it is of: a volume read from a show file stays as it is (it plays
    /// at the maximum) until it is changed. The same goes for its sends, or
    /// those it fades, and their range ([`BusSend::RANGE`],
    /// [`VolumeCue::send_range`]).
    pub fn cap_changed_levels(&mut self, before: Option<&Cue>, limits: LevelLimits) {
        let mut before_ = before.cloned();
        let old: HashMap<CueId, (LevelOf, f64)> =
            (before_.iter_mut().flat_map(Cue::levels_mut)).map(|(id, of, db)| (id, (of, *db))).collect();
        for (id, of, db) in self.levels_mut() {
            if old.get(&id) != Some(&(of, *db)) {
                *db = db.min(of.limits(limits).max_db);
            }
        }
        self.cap_changed_sends(before);
    }
}

/// What a level is of, which says the limits it has.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LevelOf {
    Cue,
    /// The fader of a bus.
    Bus,
}

impl LevelOf {
    fn limits(self, limits: LevelLimits) -> LevelLimits {
        match self {
            Self::Cue => limits,
            Self::Bus => limits.of_busses(),
        }
    }
}

/// What [`Show::clamp_levels`] changed (cues inside groups by their own id).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LevelChanges {
    /// Lowered (or raised, if they played capped at a lower maximum before)
    /// to the new maximum.
    pub capped: Vec<CueId>,
    /// Cues that fade a bus, lowered to the maximum of busses.
    pub capped_bus_fades: Vec<CueId>,
    /// Audible before, silent now.
    pub silenced: Vec<CueId>,
    /// The names of busses whose faders were lowered to the maximum of theirs.
    pub capped_busses: Vec<String>,
    /// Those of busses audible before, silent now.
    pub silenced_busses: Vec<String>,
}

impl Show {
    /// Brings every volume (the busses' levels, and those cues fade them to,
    /// into [`LevelLimits::of_busses`]) into new limits after the old ones: above the
    /// maximum to it; at or below either minimum to [`SILENCE_DB`], so what
    /// was silent stays so when the minimum goes down, and what the new one
    /// silences stays so when it goes down again later.
    pub fn clamp_levels(&mut self, old: LevelLimits, new: LevelLimits) -> LevelChanges {
        let mut changes = LevelChanges::default();
        for (id, of, db) in self.roots_mut().flat_map(Cue::levels_mut) {
            match clamp_level(db, of.limits(old), of.limits(new)) {
                Some(Clamped::Capped) if of == LevelOf::Bus => changes.capped_bus_fades.push(id),
                Some(Clamped::Capped) => changes.capped.push(id),
                Some(Clamped::Silenced) => changes.silenced.push(id),
                None => {}
            }
        }
        changes.capped.dedup();
        changes.silenced.dedup();
        for bus in &mut self.busses {
            match clamp_level(&mut bus.level_db, old.of_busses(), new.of_busses()) {
                Some(Clamped::Capped) => changes.capped_busses.push(bus.name.clone()),
                Some(Clamped::Silenced) => changes.silenced_busses.push(bus.name.clone()),
                None => {}
            }
        }
        changes
    }
}

/// What [`Show::clamp_levels`] did to a level that is worth saying.
enum Clamped {
    Capped,
    Silenced,
}

fn clamp_level(db: &mut f64, old: LevelLimits, new: LevelLimits) -> Option<Clamped> {
    if *db > new.max_db {
        *db = new.max_db;
        return Some(Clamped::Capped);
    }
    if *db > SILENCE_DB && (*db <= new.min_db || *db <= old.min_db) {
        let audible = *db > old.min_db;
        *db = SILENCE_DB;
        return audible.then_some(Clamped::Silenced);
    }
    None
}

/// Loudest and quietest level a cue plays at, dB.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LevelLimits {
    /// Nothing plays louder, whatever the cue says.
    pub max_db: f64,
    /// A volume at or below this is silence.
    pub min_db: f64,
}

impl Default for LevelLimits {
    fn default() -> Self {
        Self { max_db: 6.0, min_db: -60.0 }
    }
}

impl LevelLimits {
    /// The range the limits may be set in, dB.
    pub const RANGE: std::ops::RangeInclusive<f64> = -100.0..=24.0;
    /// The minimum is at least this far below the maximum, dB.
    pub const MIN_GAP: f64 = 6.0;

    /// The limits brought into [`Self::RANGE`] and [`Self::MIN_GAP`] apart;
    /// valid ones stay as they are.
    pub fn in_range(self) -> Self {
        let (lowest, highest) = Self::RANGE.into_inner();
        let max_db = self.max_db.clamp(lowest + Self::MIN_GAP, highest);
        Self { max_db, min_db: self.min_db.clamp(lowest, max_db - Self::MIN_GAP) }
    }

    /// True if a volume is below the minimum without being set to silence
    /// ([`SILENCE_DB`]): silent, though it was hardly meant to be.
    pub fn silences(&self, volume_db: f64) -> bool {
        volume_db > SILENCE_DB && volume_db <= self.min_db
    }

    /// True if a volume plus normalization offset plays capped at `max_db`.
    pub fn caps(&self, volume_db: f64, normalize_db: f64) -> bool {
        self.level(volume_db, normalize_db).is_some_and(|db| db < volume_db + normalize_db)
    }

    /// The level played for a cue volume plus its normalization offset:
    /// at most `max_db`; `None` (silence) for a volume at or below
    /// `min_db`, whatever the offset.
    pub fn level(&self, volume_db: f64, normalize_db: f64) -> Option<f64> {
        // NaN is silence too.
        if volume_db.is_nan() || volume_db <= self.min_db {
            return None;
        }
        let db = volume_db + if normalize_db.is_finite() { normalize_db } else { 0.0 };
        Some(db.min(self.max_db))
    }
}

fn default_loudness_target() -> f64 {
    -20.0
}

fn default_media_root() -> String {
    "media".into()
}

fn default_busses() -> Vec<Bus> {
    vec![Bus::new(Bus::MAIN, "Main")]
}

impl Default for Show {
    fn default() -> Self {
        Self {
            format: FORMAT.into(),
            version: VERSION,
            id: Uuid::new_v4(),
            name: String::new(),
            media_root: default_media_root(),
            busses: default_busses(),
            inputs: Vec::new(),
            exclusive: Exclusive::default(),
            show_mode_locked: false,
            level_limits: LevelLimits::default(),
            loudness_target: default_loudness_target(),
            numbering: Numbering::default(),
            normalize_on_import: false,
            devices: Vec::new(),
            stopwatches: Vec::new(),
            cues: Vec::new(),
            soundboard: Vec::new(),
        }
    }
}

/// The settings a new show can start with: how the show behaves, apart from
/// its busses, devices and cues.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ShowPreset {
    pub exclusive: Exclusive,
    pub numbering: Numbering,
    pub level_limits: LevelLimits,
    pub loudness_target: f64,
    pub normalize_on_import: bool,
}

impl Default for ShowPreset {
    fn default() -> Self {
        Self::of(&Show::default())
    }
}

impl ShowPreset {
    /// The settings `show` has.
    pub fn of(show: &Show) -> Self {
        Self {
            exclusive: show.exclusive.clone(),
            numbering: show.numbering,
            level_limits: show.level_limits,
            loudness_target: show.loudness_target,
            normalize_on_import: show.normalize_on_import,
        }
    }

    /// Gives a new `show` these settings (cues in it are left as they are).
    pub fn apply(self, show: &mut Show) {
        show.exclusive = self.exclusive;
        show.numbering = self.numbering;
        show.level_limits = self.level_limits;
        show.loudness_target = self.loudness_target;
        show.normalize_on_import = self.normalize_on_import;
    }
}

impl Show {
    /// Gives a cue whose id an earlier one has (copied by hand in the show
    /// file) and everything inside it new ids: looked up by its id, only the
    /// first would ever be found. References from elsewhere mean the first.
    pub(crate) fn separate_ids(&mut self) {
        fn walk<'a>(cues: impl IntoIterator<Item = &'a mut Cue>, seen: &mut HashSet<CueId>) {
            for c in cues {
                if seen.contains(&c.id) {
                    c.renew_ids();
                }
                seen.insert(c.id);
                if let CueKind::Group(g) = &mut c.kind {
                    walk(&mut g.cues, seen);
                }
            }
        }
        walk(self.roots_mut(), &mut HashSet::new());
    }

    /// The cue with `id`, also inside groups and on the soundboard.
    pub fn cue(&self, id: CueId) -> Option<&Cue> {
        find(self.roots(), id)
    }

    pub fn cue_mut(&mut self, id: CueId) -> Option<&mut Cue> {
        find_mut(self.roots_mut(), id)
    }

    /// Every cue, the soundboard's (after the list's) and groups' cues included (each group before its cues).
    pub fn all(&self) -> Vec<&Cue> {
        with_inner(self.roots())
    }

    /// Index in the top-level list (the playhead's list).
    pub fn index_of(&self, id: CueId) -> Option<usize> {
        self.cues.iter().position(|c| c.id == id)
    }

    /// Whether cue `id` is in the main list or in a group of it, not a button's own.
    pub fn is_in_list(&self, id: CueId) -> bool {
        siblings(&self.cues, id).is_some()
    }

    /// The list holding cue `id`: the show's or a group's; a button's own cue is alone.
    pub fn siblings(&self, id: CueId) -> Option<&[Cue]> {
        siblings(&self.cues, id)
            .or_else(|| self.board_cues().find_map(|cue| siblings(std::slice::from_ref(cue), id)))
    }

    /// The cues of the list `group` holds (`None`: the main list); none if it is no group (any more).
    pub fn list_of(&self, group: Option<CueId>) -> Option<&[Cue]> {
        let Some(group) = group else { return Some(&self.cues) };
        match &self.cue(group)?.kind {
            CueKind::Group(inner) => Some(&inner.cues),
            _ => None,
        }
    }

    /// The group holding cue `id` (`None`: the main list) and where in it the cue is; none for a button's own cue.
    pub fn place_of(&self, id: CueId) -> Option<(Option<CueId>, usize)> {
        let group = self.parent(id).map(|group| group.id);
        let at = self.list_of(group)?.iter().position(|cue| cue.id == id)?;
        Some((group, at))
    }

    /// The list holding cue `id`, to be changed; none for a button's own cue.
    pub(crate) fn siblings_mut(&mut self, id: CueId) -> Option<&mut Vec<Cue>> {
        if self.cues.iter().any(|c| c.id == id) {
            return Some(&mut self.cues);
        }
        self.roots_mut().find_map(|c| match &mut c.kind {
            CueKind::Group(g) => siblings_mut(&mut g.cues, id),
            _ => None,
        })
    }

    /// The cue that `follow` starts after `id`: its next sibling, past
    /// scene markers. Children of a group that starts all at once do not chain.
    pub fn next_after(&self, id: CueId) -> Option<CueId> {
        if let Some(group) = self.parent(id)
            && let CueKind::Group(g) = &group.kind
            && g.mode == GroupMode::All
        {
            return None;
        }
        let list = self.siblings(id)?;
        let i = list.iter().position(|c| c.id == id)?;
        list[i + 1..].iter().find(|c| !c.is_scene()).map(|c| c.id)
    }

    /// Index of the first top-level cue from `index` on that the playhead
    /// can stand on (scene markers and disarmed cues are passed over).
    pub fn playable_from(&self, index: usize) -> Option<usize> {
        self.cues.iter().skip(index).position(Cue::is_playable).map(|i| i + index)
    }

    /// The nearest previous sibling that can receive control-cue changes.
    pub fn previous_control_target_before(&self, id: CueId) -> Option<CueId> {
        let list = self.siblings(id)?;
        let i = list.iter().position(|c| c.id == id)?;
        list[..i].iter().rev().find(|cue| cue.accepts_control_changes()).map(|cue| cue.id)
    }

    /// The cues the targets of control cue `id` name: the chosen ones (also
    /// deleted ones), or the nearest one before it that it can act on (a fade
    /// cue in between is passed over); none for "all", a bus or its fader.
    pub fn chosen_targets(&self, id: CueId, targets: &Targets) -> Vec<CueId> {
        match targets {
            Targets::Cues(ids) => ids.clone(),
            Targets::Previous(_) => self.previous_control_target_before(id).into_iter().collect(),
            Targets::All(_) | Targets::Bus { .. } | Targets::BusFader { .. } => Vec::new(),
        }
    }

    /// The groups holding cue `id`, the outermost first: none in the main list or as a button's own cue.
    pub fn groups_around(&self, id: CueId) -> Vec<CueId> {
        let mut around: Vec<CueId> = std::iter::successors(self.parent(id), |group| self.parent(group.id))
            .map(|group| group.id)
            .collect();
        around.reverse();
        around
    }

    /// Whether the cues `ids` can be put into a group of their own where they are: all of one list, the main list or a
    /// group's, without a scene marker and without groups nesting deeper than [`MAX_GROUP_DEPTH`] then.
    pub fn can_group(&self, ids: &[CueId]) -> bool {
        // Not a button's own cue, which is in no list.
        let place = ids.first().and_then(|&first| self.place_of(first));
        let Some((group, list)) = place.and_then(|(group, _)| Some((group, self.list_of(group)?))) else {
            return false;
        };
        let picked: Vec<&Cue> = list.iter().filter(|cue| ids.contains(&cue.id)).collect();
        let levels = picked.iter().map(|cue| cue.group_levels()).max().unwrap_or(0);
        let around = group.map_or(0, |group| self.groups_around(group).len() + 1);
        ids.iter().all(|id| picked.iter().any(|cue| cue.id == *id))
            && !picked.iter().any(|cue| cue.is_scene())
            && around + 1 + levels <= MAX_GROUP_DEPTH
    }

    /// Whether `cues` fit into the group `group` (the main list for `None`) without groups nesting deeper than
    /// [`MAX_GROUP_DEPTH`].
    pub fn fits_in<'a>(&self, group: Option<CueId>, cues: impl IntoIterator<Item = &'a Cue>) -> bool {
        let around = group.map_or(0, |group| self.groups_around(group).len() + 1);
        cues.into_iter().all(|cue| around + cue.group_levels() <= MAX_GROUP_DEPTH)
    }

    /// The cue in no group that `id` is or is in.
    pub fn root_of(&self, id: CueId) -> CueId {
        self.groups_around(id).first().copied().unwrap_or(id)
    }

    /// `ids` without the cues in a group among them, which go with it.
    pub fn outermost(&self, mut ids: Vec<CueId>) -> Vec<CueId> {
        let inside: HashSet<CueId> =
            ids.iter().filter_map(|id| self.cue(*id)).flat_map(Cue::descendants).collect();
        ids.retain(|id| !inside.contains(id));
        ids
    }

    /// The group directly containing `id`.
    pub fn parent(&self, id: CueId) -> Option<&Cue> {
        fn walk<'a>(cues: impl IntoIterator<Item = &'a Cue>, id: CueId) -> Option<&'a Cue> {
            cues.into_iter().find_map(|c| match &c.kind {
                CueKind::Group(g) if g.cues.iter().any(|k| k.id == id) => Some(c),
                CueKind::Group(g) => walk(&g.cues, id),
                _ => None,
            })
        }
        walk(self.roots(), id)
    }

    /// The other cues linked with `id`, in list order.
    pub fn linked(&self, id: CueId) -> Vec<CueId> {
        let Some(link) = self.cue(id).and_then(|c| c.link) else { return Vec::new() };
        self.all().into_iter().filter(|c| c.link == Some(link) && c.id != id).map(|c| c.id).collect()
    }

    /// Copies the shared part of cue `id` to every cue linked with it.
    pub fn spread_link(&mut self, id: CueId) {
        let Some(source) = self.cue(id).cloned() else { return };
        for other in self.linked(id) {
            if let Some(c) = self.cue_mut(other) {
                c.copy_shared(&source);
            }
        }
    }

    /// Makes linked cues consistent after an edit from `before` (or after
    /// loading, `None`). Per link the source is the first cue, in list
    /// order, whose shared part changed since `before`, else the first one
    /// that existed before, else the first one; the others take its shared
    /// part. Groups, cues of another type than the source and links left
    /// with a single cue lose the link. Returns the cues that were changed.
    pub fn sync_links(&mut self, before: Option<&Show>) -> Vec<CueId> {
        let all = self.all();
        if all.iter().all(|c| c.link.is_none()) {
            return Vec::new();
        }
        let old: HashMap<CueId, &Cue> =
            before.map(|b| b.all().into_iter().map(|c| (c.id, c)).collect()).unwrap_or_default();
        let mut links: Vec<(LinkId, Vec<&Cue>)> = Vec::new();
        for c in all.into_iter().filter(|c| c.link.is_some()) {
            match links.iter_mut().find(|(l, _)| Some(*l) == c.link) {
                Some((_, members)) => members.push(c),
                None => links.push((c.link.unwrap_or_default(), vec![c])),
            }
        }
        // (cue, source to copy from; None = drop the link)
        let mut plan: Vec<(CueId, Option<Cue>)> = Vec::new();
        for (_, members) in links {
            let linkable: Vec<&Cue> = members.iter().copied().filter(|c| c.can_link()).collect();
            let changed = |c: &&Cue| old.get(&c.id).is_some_and(|o| !o.shares_with(c));
            let source = linkable
                .iter()
                .find(|c| changed(c))
                .or_else(|| linkable.iter().find(|c| old.contains_key(&c.id)))
                .or(linkable.first())
                .copied();
            let same_type: Vec<&Cue> = match source {
                Some(s) => {
                    linkable.iter().copied().filter(|c| c.kind.type_name() == s.kind.type_name()).collect()
                }
                None => Vec::new(),
            };
            for c in &members {
                if same_type.len() < 2 || !same_type.iter().any(|k| k.id == c.id) {
                    plan.push((c.id, None));
                } else if let Some(s) = source.filter(|s| !s.shares_with(c)) {
                    plan.push((c.id, Some(s.clone())));
                }
            }
        }
        let mut changed = Vec::new();
        for (id, source) in plan {
            let Some(c) = self.cue_mut(id) else { continue };
            match source {
                Some(s) => {
                    c.copy_shared(&s);
                    changed.push(id);
                }
                None => c.link = None,
            }
        }
        changed
    }
}

/// Where a move by scenes from `at` in `list` lands: the first cue of a scene (the cues before the first marker count
/// as one) of those that `stands` says the move can stand on; a scene with none of them is passed over. Back (`forward`
/// false) to the start of `at`'s scene, or of the one before if `at` is there already; forward to the start of the next
/// scene, past the last one's start to the last cue. Without `at`, forward goes to the first scene and back to the
/// last. `None` if `list` has no cue to stand on.
pub fn scene_start<C: std::borrow::Borrow<Cue>>(
    list: &[C],
    at: Option<usize>,
    forward: bool,
    stands: impl Fn(&Cue) -> bool,
) -> Option<usize> {
    let (mut playable, mut starts) = (Vec::new(), Vec::new());
    let mut begins = true;
    for (i, cue) in list.iter().enumerate() {
        let cue = cue.borrow();
        if cue.is_scene() {
            begins = true;
        } else if stands(cue) {
            playable.push(i);
            if std::mem::take(&mut begins) {
                starts.push(i);
            }
        }
    }
    let first = *starts.first()?;
    Some(if forward {
        let after = |i: usize| at.is_none_or(|at| i > at);
        match starts.iter().copied().find(|&i| after(i)) {
            Some(next) => next,
            None => *playable.last().unwrap_or(&first),
        }
    } else {
        let before = at.unwrap_or(list.len());
        starts.iter().rev().copied().find(|&i| i < before).unwrap_or(first)
    })
}

fn find<'a>(cues: impl IntoIterator<Item = &'a Cue>, id: CueId) -> Option<&'a Cue> {
    cues.into_iter().find_map(|c| match &c.kind {
        _ if c.id == id => Some(c),
        CueKind::Group(g) => find(&g.cues, id),
        _ => None,
    })
}

fn find_mut<'a>(cues: impl IntoIterator<Item = &'a mut Cue>, id: CueId) -> Option<&'a mut Cue> {
    for c in cues {
        if c.id == id {
            return Some(c);
        }
        if let CueKind::Group(g) = &mut c.kind
            && let Some(found) = find_mut(&mut g.cues, id)
        {
            return Some(found);
        }
    }
    None
}

fn siblings(cues: &[Cue], id: CueId) -> Option<&[Cue]> {
    if cues.iter().any(|c| c.id == id) {
        return Some(cues);
    }
    cues.iter().find_map(|c| match &c.kind {
        CueKind::Group(g) => siblings(&g.cues, id),
        _ => None,
    })
}

fn siblings_mut(cues: &mut Vec<Cue>, id: CueId) -> Option<&mut Vec<Cue>> {
    if cues.iter().any(|c| c.id == id) {
        return Some(cues);
    }
    for c in cues.iter_mut() {
        if let CueKind::Group(g) = &mut c.kind
            && let Some(found) = siblings_mut(&mut g.cues, id)
        {
            return Some(found);
        }
    }
    None
}

/// A key with its modifiers, by its physical position: `code` is the
/// browser's `KeyboardEvent.code` ("KeyB", "Digit1", "Numpad1", "F5"), so
/// Shift or another keyboard layout never change which key it is. Cmd on a
/// Mac counts as Ctrl.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Chord {
    pub code: String,
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub ctrl: bool,
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub shift: bool,
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub alt: bool,
    /// Text of the key when it was recorded; only shown where the current
    /// layout cannot be asked.
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub label: String,
}

impl Chord {
    pub fn new(code: &str, label: &str) -> Self {
        Self { code: code.into(), ctrl: false, shift: false, alt: false, label: label.into() }
    }

    pub fn ctrl(mut self) -> Self {
        self.ctrl = true;
        self
    }

    pub fn shift(mut self) -> Self {
        self.shift = true;
        self
    }

    /// The same key with the same modifiers (the label does not count).
    pub fn same(&self, other: &Chord) -> bool {
        (&self.code, self.ctrl, self.shift, self.alt) == (&other.code, other.ctrl, other.shift, other.alt)
    }
}

impl PartialEq for Chord {
    fn eq(&self, other: &Self) -> bool {
        self.same(other) && self.label == other.label
    }
}

/// A control on a MIDI device; channels are 0-based.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum MidiTrigger {
    Note { channel: u8, note: u8 },
    Cc { channel: u8, controller: u8 },
    Program { channel: u8, program: u8 },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Cue {
    pub id: CueId,
    /// Free text such as "12", "12.5" or "P3"; unique is recommended, not enforced.
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub number: String,
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub title: String,
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub script_ref: String,
    /// Multi-line notes for the operator.
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub notes: String,
    /// List background colour, e.g. "#5b4a8a".
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub color: Option<String>,
    /// Flagged to come back to, with a note on why (may be empty).
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub flag: Option<String>,
    /// Taken out of the show without deleting it: the playhead passes over
    /// it, a direct start does nothing and a chain runs on past it. One that
    /// runs already plays on.
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub disarmed: bool,
    /// Whether and when the next cue starts by itself.
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub follow: Follow,
    /// GOs the playhead stays on this cue for (Repeat; top level only).
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub repeat: Repeat,
    /// Seconds between GO and the actual start.
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub pre_wait: f64,
    /// Key that starts this cue regardless of the playhead (not in a group).
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub hotkey: Option<Chord>,
    /// MIDI control that starts this cue like its hotkey (not in a group).
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub midi_trigger: Option<MidiTrigger>,
    /// What a GO (or direct start) does while the cue is already running.
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub second_trigger: SecondTrigger,
    /// Releasing the hotkey or MIDI control fires the second trigger, so
    /// with "stop" the cue plays while the key is held.
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub release_trigger: bool,
    /// Its sound is loaded first of those kept ready for a direct start,
    /// also without a hotkey or MIDI trigger (it is started by OSC, say).
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub keep_loaded: bool,
    /// Effect on the other running cues when this one starts; `None` = the
    /// show's [`Show::exclusive`].
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub others: Option<OthersEffect>,
    /// Cues with the same link share everything [`Cue::copy_shared`] copies.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link: Option<LinkId>,
    /// The library preset the cue was made from. Only a note of its origin:
    /// the cue holds all of its data, and nothing that plays, checks or
    /// edits the show reads a library.
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub preset: Option<PresetRef>,
    #[serde(flatten)]
    pub kind: CueKind,
}

/// The preset of a cue library a cue was made from, with the parameters it
/// was filled in with; lets the cue be reset to the preset or updated from a
/// newer revision of it while the library is installed.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PresetRef {
    /// The library's id.
    pub library: Uuid,
    /// The preset's id within the library.
    pub preset: String,
    /// The preset's revision the cue was made from or last updated to.
    pub revision: u32,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub params: BTreeMap<String, ParamValue>,
}

/// A preset parameter's value.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ParamValue {
    Number(f64),
    Text(String),
}

impl Cue {
    /// Stored paths of the media files this cue plays (a group: all of its
    /// cues').
    pub fn media_files(&self) -> Vec<&String> {
        match &self.kind {
            CueKind::Sound(s) => (!s.is_placeholder()).then_some(&s.file).into_iter().collect(),
            CueKind::Playlist(p) => p.items.iter().map(|i| &i.file).collect(),
            CueKind::Group(g) => g.cues.iter().flat_map(Cue::media_files).collect(),
            _ => Vec::new(),
        }
    }

    pub fn media_files_mut(&mut self) -> Vec<&mut String> {
        match &mut self.kind {
            CueKind::Sound(s) => (!s.is_placeholder()).then_some(&mut s.file).into_iter().collect(),
            CueKind::Playlist(p) => p.items.iter_mut().map(|i| &mut i.file).collect(),
            CueKind::Group(g) => g.cues.iter_mut().flat_map(Cue::media_files_mut).collect(),
            _ => Vec::new(),
        }
    }

    /// How many levels of groups this cue is: none for a cue that is no group, one for a group without groups in it.
    pub fn group_levels(&self) -> usize {
        match &self.kind {
            CueKind::Group(g) => 1 + g.cues.iter().map(Cue::group_levels).max().unwrap_or(0),
            _ => 0,
        }
    }

    /// Ids of all cues inside this one (a group's, recursively).
    pub fn descendants(&self) -> Vec<CueId> {
        match &self.kind {
            CueKind::Group(g) => {
                g.cues.iter().flat_map(|c| std::iter::once(c.id).chain(c.descendants())).collect()
            }
            _ => Vec::new(),
        }
    }

    /// Gives this cue and everything inside it new ids (for duplicates);
    /// references between them follow. Links are dropped: a copy is not
    /// an instance unless made one.
    pub fn renew_ids(&mut self) {
        let mut map = HashMap::new();
        self.assign_new_ids(&mut map);
        self.remap_references(&map);
    }

    /// [`Cue::renew_ids`] but for the references, which are to be changed by `map` (old to new) once all are known.
    pub(crate) fn assign_new_ids(&mut self, map: &mut HashMap<CueId, CueId>) {
        let new = CueId::new();
        map.insert(self.id, new);
        self.id = new;
        self.link = None;
        if let CueKind::Group(g) = &mut self.kind {
            g.cues.iter_mut().for_each(|k| k.assign_new_ids(map));
        }
    }

    /// Puts this cue in the place of `old`: it takes its id, number and link,
    /// and the cues of a group those of the cues at the same places in
    /// `old`'s; references between them follow.
    pub fn take_place_of(&mut self, old: &Cue) {
        fn take(c: &mut Cue, old: &Cue, map: &mut HashMap<CueId, CueId>) {
            map.insert(c.id, old.id);
            c.id = old.id;
            c.number.clone_from(&old.number);
            c.link = old.link;
            if let (CueKind::Group(g), CueKind::Group(of)) = (&mut c.kind, &old.kind) {
                g.cues.iter_mut().zip(&of.cues).for_each(|(c, old)| take(c, old, map));
            }
        }
        let mut map = HashMap::new();
        take(self, old, &mut map);
        self.remap_references(&map);
    }

    /// References of this cue and everything inside it to the ids in `map`
    /// point at the ids they map to.
    pub(crate) fn remap_references(&mut self, map: &HashMap<CueId, CueId>) {
        if let FollowWhen::LoopExit { of: Some(of) } = &mut self.follow.when {
            *of = *map.get(of).unwrap_or(of);
        }
        if let Some(Targets::Cues(t)) = self.kind.targets_mut() {
            t.iter_mut().for_each(|id| *id = *map.get(id).unwrap_or(id));
        }
        match &mut self.kind {
            CueKind::GoTo(g) => g.target = g.target.map(|t| *map.get(&t).unwrap_or(&t)),
            CueKind::Group(g) => g.cues.iter_mut().for_each(|c| c.remap_references(map)),
            _ => {}
        }
    }

    /// False if the cue may run until stopped: an endless loop or vamps, a
    /// repeating playlist, a live cue without a duration, a group with such a
    /// cue inside.
    pub fn ends_by_itself(&self) -> bool {
        match &self.kind {
            CueKind::Sound(s) => s.vamps.is_empty() && s.loop_mode != Repeat::Forever,
            CueKind::Playlist(p) => !p.looping,
            CueKind::Live(l) => l.length().is_some(),
            CueKind::Group(g) => g.cues.iter().all(Cue::ends_by_itself),
            _ => true,
        }
    }

    /// Groups cannot be linked: their cues have identities of their own;
    /// scene markers have nothing to share.
    pub fn can_link(&self) -> bool {
        !matches!(self.kind, CueKind::Group(_) | CueKind::Scene(_))
    }

    /// A scene marker: a heading in the list that playback passes over.
    pub fn is_scene(&self) -> bool {
        matches!(self.kind, CueKind::Scene(_))
    }

    /// It disarmed or armed; `None` where that changes nothing (a scene marker is never disarmed).
    pub fn with_disarmed(&self, disarmed: bool) -> Option<Self> {
        (!self.is_scene() && self.disarmed != disarmed).then(|| Self { disarmed, ..self.clone() })
    }

    /// A sound cue without a file yet ([`SoundCue::is_placeholder`]).
    pub fn is_placeholder(&self) -> bool {
        matches!(&self.kind, CueKind::Sound(sound) if sound.is_placeholder())
    }

    /// Whether a control cue can act on it: a sound, live or playlist cue, a group with one inside.
    pub fn accepts_control_changes(&self) -> bool {
        match &self.kind {
            CueKind::Sound(_) | CueKind::Live(_) | CueKind::Playlist(_) => true,
            CueKind::Group(group) => group.cues.iter().any(Cue::accepts_control_changes),
            _ => false,
        }
    }

    /// Whether it sounds itself or holds cues that can: a sound, live, playlist or group cue.
    pub fn is_sounding(&self) -> bool {
        matches!(self.kind, CueKind::Sound(_) | CueKind::Live(_) | CueKind::Playlist(_) | CueKind::Group(_))
    }

    /// Whether starting it makes sound: it plays a file or an input, or one in it does.
    pub fn makes_sound(&self) -> bool {
        match &self.kind {
            CueKind::Live(_) => true,
            CueKind::Group(group) => group.cues.iter().any(Cue::makes_sound),
            _ => !self.media_files().is_empty(),
        }
    }

    /// What `follow.when` means for the cue's type: a point it does not have is read as the nearest one it has, so a
    /// show edited by hand breaks no chain.
    pub fn effective_follow(&self) -> FollowWhen {
        let at = self.follow.when;
        let instant = self.kind.is_instant();
        match (at, &self.kind) {
            (FollowWhen::Start | FollowWhen::After { .. }, _) => at,
            (FollowWhen::AfterFadeIn, CueKind::Sound(SoundCue { fade_in, .. }))
            | (FollowWhen::AfterFadeIn, CueKind::Live(LiveCue { fade_in, .. }))
            | (FollowWhen::AfterFadeIn, CueKind::Playlist(PlaylistCue { fade_in, .. }))
                if *fade_in > 0.0 =>
            {
                at
            }
            (FollowWhen::AfterFadeIn, _) => FollowWhen::Start,
            (FollowWhen::LoopExit { .. }, CueKind::ExitLoop(_)) => at,
            (FollowWhen::AfterEnd { secs }, _) if instant => FollowWhen::After { secs },
            (FollowWhen::AfterEnd { .. }, _) => at,
            _ if instant => FollowWhen::Start,
            (FollowWhen::BeforeFadeOut, CueKind::Sound(s)) if s.end_fade && s.fade_out > 0.0 => at,
            (FollowWhen::BeforeFadeOut, CueKind::Live(l)) if l.end_fade_secs() > 0.0 => at,
            // Without a duration its end is not known before.
            (FollowWhen::BeforeEnd { .. }, CueKind::Live(l)) if l.length().is_some() => at,
            (
                FollowWhen::BeforeEnd { .. },
                CueKind::Sound(_)
                | CueKind::Playlist(_)
                | CueKind::Wait(_)
                | CueKind::Volume(_)
                | CueKind::Pan(_)
                | CueKind::Rate(_)
                | CueKind::Reset(_),
            ) => at,
            _ => FollowWhen::End,
        }
    }

    /// Whether the playhead can stand on it: neither a scene marker nor disarmed.
    pub fn is_playable(&self) -> bool {
        !self.is_scene() && !self.disarmed
    }

    /// Takes the part of `from` that linked cues share. Number, title,
    /// script reference, notes, color, flag, being disarmed, hotkey, MIDI trigger, follow, repeat,
    /// second trigger (with its release), being kept loaded and the effect on others belong to
    /// the instance (its place in the list); the rest is shared.
    pub fn copy_shared(&mut self, from: &Cue) {
        // Spelled out so a new field has to be sorted in here.
        let Cue {
            id: _,
            number: _,
            title: _,
            script_ref: _,
            notes: _,
            color: _,
            flag: _,
            disarmed: _,
            follow: _,
            repeat: _,
            pre_wait,
            hotkey: _,
            midi_trigger: _,
            second_trigger: _,
            release_trigger: _,
            keep_loaded: _,
            others: _,
            link: _,
            preset,
            kind,
        } = from;
        self.pre_wait = *pre_wait;
        self.preset.clone_from(preset);
        self.kind.clone_from(kind);
    }

    /// True if `other` has the same shared part.
    pub fn shares_with(&self, other: &Cue) -> bool {
        self.pre_wait == other.pre_wait && self.preset == other.preset && self.kind == other.kind
    }

    pub fn new(kind: CueKind) -> Self {
        Self {
            id: CueId::new(),
            number: String::new(),
            title: String::new(),
            script_ref: String::new(),
            notes: String::new(),
            color: None,
            flag: None,
            disarmed: false,
            follow: Follow::default(),
            repeat: Repeat::Off,
            pre_wait: 0.0,
            hotkey: None,
            midi_trigger: None,
            second_trigger: SecondTrigger::Ignore,
            release_trigger: false,
            keep_loaded: false,
            others: None,
            link: None,
            preset: None,
            kind,
        }
    }
}

/// What triggering a cue that is already running does. Only a GO or a direct
/// start (hotkey, OSC, MIDI) counts; a cue before it that would start it by its
/// follow setting passes over it with a warning.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum SecondTrigger {
    /// Nothing happens, without a warning.
    #[default]
    Ignore,
    /// Pauses the cue, or resumes it if it is paused.
    Pause,
    Stop,
    /// Fades out with the cue's own fade-out time (FADE ALL time if 0) and stops.
    FadeOut,
    /// Stops the cue and starts it again from the top.
    Restart,
    /// Leaves its loop, like an exit-loop cue on it.
    ExitLoop {
        exit: ExitLoop,
    },
    /// Playlists only: goes on to the next item, like the running cues'
    /// "next" button.
    NextItem,
}

/// What a cue does to the others (outside its own tree and the cues started by the same GO): fading out hits those that
/// run when it starts, ducking lowers all of them for as long as it runs, also those that start later.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct OthersEffect {
    pub effect: OthersAction,
    /// Lowering while ducking, dB (negative).
    pub duck_db: f64,
    /// Seconds of the fade out, or of the duck and its return (of a duck with a `key`: see there).
    pub fade: f64,
    pub scope: OthersScope,
    /// The curve of the fade out or the duck (its return goes the same way backwards); `None`: the effect's own
    /// ([`OthersEffect::curve`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub curve: Option<FadeCurve>,
    /// Ducks only while the cue sounds; `None`: for its whole run. It has a meaning for a duck only.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub key: Option<DuckKey>,
}

impl OthersEffect {
    /// The curve it moves the others along.
    pub fn curve(&self) -> FadeCurve {
        self.curve.clone().unwrap_or_else(|| self.default_curve())
    }

    /// The curve without one of its own.
    pub fn default_curve(&self) -> FadeCurve {
        match self.effect {
            OthersAction::Duck => FadeCurve::DECIBEL_S,
            _ => FadeCurve::FADE_OUT,
        }
    }
}

impl Default for OthersEffect {
    fn default() -> Self {
        Self {
            effect: OthersAction::None,
            duck_db: -10.0,
            fade: 2.0,
            scope: OthersScope::All,
            curve: None,
            key: None,
        }
    }
}

/// When a cue that ducks only while it sounds counts as sounding, and how fast the others follow. Its level is the peak
/// of all it plays, with its volume and fades, before its pan and busses.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DuckKey {
    /// The others go down once it reaches this, dBFS.
    pub threshold_db: f64,
    /// They stay down until it is this far below the threshold, dB.
    pub hysteresis_db: f64,
    /// Seconds of the way down, in place of the effect's fade.
    pub attack: f64,
    /// Seconds they stay down after it fell silent.
    pub hold: f64,
    /// Seconds of the way back, in place of the effect's fade.
    pub release: f64,
    /// What lies below about 100 Hz (rumble, handling noise) does not count.
    pub low_cut: bool,
}

impl DuckKey {
    /// Of `threshold_db`.
    pub const THRESHOLD_RANGE: RangeInclusive<f64> = -60.0..=0.0;
    /// Of `hysteresis_db`.
    pub const HYSTERESIS_RANGE: RangeInclusive<f64> = 0.0..=24.0;
    /// Of `attack`, `hold` and `release`, seconds.
    pub const TIME_RANGE: RangeInclusive<f64> = 0.0..=60.0;

    /// With values in their ranges (a show file edited by hand may have others); NaN is the default.
    pub fn clamped(self) -> Self {
        let within = |value: f64, range: RangeInclusive<f64>, default: f64| {
            if value.is_nan() { default } else { value.clamp(*range.start(), *range.end()) }
        };
        let default = Self::default();
        Self {
            threshold_db: within(self.threshold_db, Self::THRESHOLD_RANGE, default.threshold_db),
            hysteresis_db: within(self.hysteresis_db, Self::HYSTERESIS_RANGE, default.hysteresis_db),
            attack: within(self.attack, Self::TIME_RANGE, default.attack),
            hold: within(self.hold, Self::TIME_RANGE, default.hold),
            release: within(self.release, Self::TIME_RANGE, default.release),
            low_cut: self.low_cut,
        }
    }
}

impl Default for DuckKey {
    fn default() -> Self {
        Self { threshold_db: -40.0, hysteresis_db: 4.0, attack: 0.1, hold: 0.8, release: 1.0, low_cut: true }
    }
}

/// The show's exclusive mode: while on, a starting cue without a setting of its own fades out and stops the cues
/// already running.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Exclusive {
    pub on: bool,
    /// Seconds of the fade out.
    pub fade: f64,
    pub scope: OthersScope,
    /// The curve of the fade out; `None`: [`FadeCurve::FADE_OUT`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub curve: Option<FadeCurve>,
}

impl Exclusive {
    /// The curve it fades the others out along.
    pub fn curve(&self) -> FadeCurve {
        self.curve.clone().unwrap_or(FadeCurve::FADE_OUT)
    }

    /// The same as a cue's effect on the others: what a cue without one of its own does, and where one of its own
    /// starts from.
    pub fn effect(&self) -> OthersEffect {
        OthersEffect {
            effect: if self.on { OthersAction::FadeOut } else { OthersAction::None },
            fade: self.fade,
            scope: self.scope,
            curve: self.curve.clone(),
            ..OthersEffect::default()
        }
    }
}

impl Default for Exclusive {
    fn default() -> Self {
        Self { on: false, fade: 2.0, scope: OthersScope::All, curve: None }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OthersAction {
    /// Others keep playing.
    #[default]
    None,
    /// Exclusive: others fade out and stop.
    FadeOut,
    /// Others are lowered by `duck_db` while this cue runs (with a key: while it sounds), then come back.
    Duck,
}

/// How cue numbers read (see [`crate::new_numbers`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Numbering {
    /// A decimal number: 1.10 is 1.1, and between 2 and 3 is room for 2.5.
    #[default]
    Decimal,
    /// Whole numbers joined by dots, each counted on its own: 1.10 comes
    /// after 1.9, and between 2 and 3 a cue gets 2.1.
    Parts,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OthersScope {
    #[default]
    All,
    /// Only cues that share a bus with it.
    Bus,
    /// Only what the soundboard's buttons play of their own, so one sound of the board replaces another while the
    /// cue list plays on.
    Board,
}

/// Whether the next cue starts by itself, and when.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Follow {
    pub active: bool,
    /// Kept without `active`, but without effect.
    pub when: FollowWhen,
}

impl Follow {
    pub fn new(when: FollowWhen) -> Self {
        Self { active: true, when }
    }
}

/// The moment the next cue starts. Points that do not suit the cue's type
/// are not refused but read as the nearest that does (see the runner).
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(tag = "at", rename_all = "snake_case")]
pub enum FollowWhen {
    /// Together with this cue.
    Start,
    /// Seconds after this cue started (post-wait).
    After { secs: f64 },
    /// Once this cue's fade-in is done.
    AfterFadeIn,
    /// Once this cue has ended.
    #[default]
    End,
    /// When this cue's end fade begins.
    BeforeFadeOut,
    /// Seconds before this cue's end.
    BeforeEnd { secs: f64 },
    /// Seconds after this cue has ended.
    AfterEnd { secs: f64 },
    /// When the exit-loop cue's target actually leaves its loop: the first
    /// target to do so (`None`) or this sound cue inside the target.
    LoopExit {
        #[serde(default, skip_serializing_if = "omit_in_file")]
        of: Option<CueId>,
    },
}

/// How often a cue repeats or a sound cue's range loops. Stored as the number of passes (0 and 1 = off) or the string
/// `"forever"`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Repeat {
    #[default]
    Off,
    /// At least 2.
    Times(u32),
    Forever,
}

impl Repeat {
    /// The number of passes, 0 for off; `None` = until stopped.
    pub fn passes(self) -> Option<u32> {
        match self {
            Repeat::Off => Some(0),
            Repeat::Times(n) => Some(n),
            Repeat::Forever => None,
        }
    }

    /// As many passes (0 and 1 = off); `None` = until stopped.
    pub fn of_passes(passes: Option<u32>) -> Self {
        match passes {
            Some(0 | 1) => Repeat::Off,
            Some(n) => Repeat::Times(n),
            None => Repeat::Forever,
        }
    }

    /// Jumps back to the start after the first pass; `None` = until stopped.
    pub fn repeats(self) -> Option<u32> {
        self.passes().map(|n| n.saturating_sub(1))
    }
}

impl Serialize for Repeat {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            Repeat::Off => s.serialize_u32(0),
            Repeat::Times(n) => s.serialize_u32(*n),
            Repeat::Forever => s.serialize_str("forever"),
        }
    }
}

impl<'de> Deserialize<'de> for Repeat {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Raw {
            Count(u32),
            Word(String),
        }
        match Raw::deserialize(d)? {
            Raw::Count(n) => Ok(Repeat::of_passes(Some(n))),
            Raw::Word(w) if w == "forever" => Ok(Repeat::Forever),
            Raw::Word(w) => Err(serde::de::Error::custom(format!("unknown repeat \"{w}\""))),
        }
    }
}

/// Type-specific part of a cue; the `type` field selects the variant.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum CueKind {
    Sound(SoundCue),
    Live(LiveCue),
    Volume(VolumeCue),
    ExitLoop(ExitLoopCue),
    StartStop(StartStopCue),
    Pause(PauseCue),
    Pan(PanCue),
    Rate(RateCue),
    Position(PositionCue),
    Reset(ResetCue),
    Stopwatch(StopwatchCue),
    Wait(WaitCue),
    Osc(OscCue),
    Midi(MidiCue),
    Playlist(PlaylistCue),
    Group(GroupCue),
    #[serde(rename = "goto")]
    GoTo(GoToCue),
    Scene(SceneCue),
}

impl CueKind {
    pub fn type_name(&self) -> &'static str {
        match self {
            CueKind::Sound(_) => "sound",
            CueKind::Live(_) => "live",
            CueKind::Volume(_) => "volume",
            CueKind::ExitLoop(_) => "exit_loop",
            CueKind::StartStop(_) => "start_stop",
            CueKind::Pause(_) => "pause",
            CueKind::Pan(_) => "pan",
            CueKind::Rate(_) => "rate",
            CueKind::Position(_) => "position",
            CueKind::Reset(_) => "reset",
            CueKind::Stopwatch(_) => "stopwatch",
            CueKind::Wait(_) => "wait",
            CueKind::Osc(_) => "osc",
            CueKind::Midi(_) => "midi",
            CueKind::Playlist(_) => "playlist",
            CueKind::Group(_) => "group",
            CueKind::GoTo(_) => "goto",
            CueKind::Scene(_) => "scene",
        }
    }

    /// The cues a control cue acts on.
    pub fn targets(&self) -> Option<&Targets> {
        match self {
            CueKind::Volume(c) => Some(&c.targets),
            CueKind::ExitLoop(c) => Some(&c.targets),
            CueKind::StartStop(c) => Some(&c.targets),
            CueKind::Pause(c) => Some(&c.targets),
            CueKind::Pan(c) => Some(&c.targets),
            CueKind::Rate(c) => Some(&c.targets),
            CueKind::Position(c) => Some(&c.targets),
            CueKind::Reset(c) => Some(&c.targets),
            _ => None,
        }
    }

    /// Whether it acts on other cues or goes to one.
    pub fn has_targets(&self) -> bool {
        matches!(self, CueKind::GoTo(_)) || self.targets().is_some()
    }

    /// Whether a cue of this type is over as soon as it fires.
    fn is_instant(&self) -> bool {
        matches!(
            self,
            CueKind::Osc(_)
                | CueKind::Midi(_)
                | CueKind::ExitLoop(_)
                | CueKind::GoTo(_)
                | CueKind::StartStop(_)
                | CueKind::Pause(_)
                | CueKind::Position(_)
                | CueKind::Stopwatch(_)
        )
    }

    pub fn targets_mut(&mut self) -> Option<&mut Targets> {
        match self {
            CueKind::Volume(c) => Some(&mut c.targets),
            CueKind::ExitLoop(c) => Some(&mut c.targets),
            CueKind::StartStop(c) => Some(&mut c.targets),
            CueKind::Pause(c) => Some(&mut c.targets),
            CueKind::Pan(c) => Some(&mut c.targets),
            CueKind::Rate(c) => Some(&mut c.targets),
            CueKind::Position(c) => Some(&mut c.targets),
            CueKind::Reset(c) => Some(&mut c.targets),
            _ => None,
        }
    }

    /// Whether it changes its targets by a step from where they are, not to a value.
    pub fn is_step(&self) -> bool {
        match self {
            CueKind::Volume(c) => c.action == VolumeAction::FadeBy,
            CueKind::Pan(c) => c.relative,
            CueKind::Rate(c) => c.relative,
            _ => false,
        }
    }

    /// A control cue of `kind` with the defaults for a new one.
    pub fn control(kind: ControlKind, targets: Targets) -> Self {
        match kind {
            ControlKind::StartStop => CueKind::StartStop(StartStopCue::new(targets, StartStopAction::Start)),
            ControlKind::Pause => CueKind::Pause(PauseCue { targets, action: PauseAction::Pause }),
            ControlKind::Volume => CueKind::Volume(VolumeCue {
                targets,
                action: VolumeAction::FadeOut,
                volume_db: None,
                duration: None,
                curve: FadeCurve::default(),
                sends: Vec::new(),
                keep_level: false,
            }),
            ControlKind::Pan => CueKind::Pan(PanCue {
                targets,
                pan: 0.0,
                relative: false,
                duration: 0.0,
                curve: default_plain_curve(),
            }),
            ControlKind::Rate => CueKind::Rate(RateCue {
                targets,
                rate: Some(default_rate()),
                transpose: None,
                relative: false,
                duration: 0.0,
                curve: default_plain_curve(),
            }),
            ControlKind::Position => CueKind::Position(PositionCue {
                targets,
                to: PositionTo::Absolute { secs: 0.0 },
                crossfade_ms: default_crossfade_ms(),
            }),
            ControlKind::ExitLoop => CueKind::ExitLoop(ExitLoopCue { targets, exit: ExitLoop::default() }),
            ControlKind::Reset => CueKind::Reset(ResetCue { targets, duration: 0.0 }),
            ControlKind::Stopwatch => {
                CueKind::Stopwatch(StopwatchCue { stopwatch: None, action: StopwatchAction::Start })
            }
        }
    }

    /// Which control type this is, if any.
    pub fn control_kind(&self) -> Option<ControlKind> {
        Some(match self {
            CueKind::StartStop(_) => ControlKind::StartStop,
            CueKind::Pause(_) => ControlKind::Pause,
            CueKind::Volume(_) => ControlKind::Volume,
            CueKind::Pan(_) => ControlKind::Pan,
            CueKind::Rate(_) => ControlKind::Rate,
            CueKind::Position(_) => ControlKind::Position,
            CueKind::ExitLoop(_) => ControlKind::ExitLoop,
            CueKind::Reset(_) => ControlKind::Reset,
            CueKind::Stopwatch(_) => ControlKind::Stopwatch,
            _ => return None,
        })
    }

    /// The same cue as control type `kind`: targets, duration and curve
    /// carry over where both types have them. "All" and a bus become
    /// the previous entry for a start cue, which cannot start those; the
    /// fader of a bus becomes the cues on it for the types that cannot move it.
    pub fn convert(&self, kind: ControlKind) -> Option<CueKind> {
        self.control_kind()?;
        let mut targets = self.targets().cloned().unwrap_or(Targets::Previous(PreviousKeyword::Previous));
        if kind == ControlKind::StartStop && !targets.can_start() {
            targets = Targets::Previous(PreviousKeyword::Previous);
        }
        let duration = match self {
            CueKind::Volume(v) => v.duration,
            CueKind::Pan(p) => Some(p.duration),
            CueKind::Rate(r) => Some(r.duration),
            CueKind::Reset(r) => Some(r.duration),
            _ => None,
        };
        let curve = match self {
            CueKind::Volume(v) => Some(v.curve.clone()),
            CueKind::Pan(PanCue { curve, .. }) | CueKind::Rate(RateCue { curve, .. }) => Some(curve.clone()),
            _ => None,
        };
        let mut out = CueKind::control(kind, targets);
        match &mut out {
            CueKind::Volume(v) => {
                v.duration = duration;
                if let Some(curve) = curve {
                    v.curve = curve;
                }
            }
            CueKind::Pan(PanCue { duration: d, curve: c, .. })
            | CueKind::Rate(RateCue { duration: d, curve: c, .. }) => {
                *d = duration.unwrap_or(0.0);
                *c = match curve {
                    // Slow at a level says nothing here.
                    Some(curve) if curve.shape != FadeShape::SlowTop => curve.plain(),
                    _ => default_plain_curve(),
                };
            }
            CueKind::Reset(r) => r.duration = duration.unwrap_or(0.0),
            CueKind::ExitLoop(e) => {
                if let CueKind::ExitLoop(old) = self {
                    e.exit = old.exit;
                }
            }
            _ => {}
        }
        out.settle_bus_fader();
        Some(out)
    }

    /// Replaces the fader of a bus as target by the cues on that bus where the cue cannot move a fader: only a volume
    /// cue does, to a level or by a step ([`VolumeCue::fades_bus`]). One that does, or that fades out, fades no sends
    /// ([`VolumeCue::settle_sends`]).
    pub(crate) fn settle_bus_fader(&mut self) {
        if let CueKind::Volume(volume) = self {
            volume.settle_sends();
            if volume.action != VolumeAction::FadeOut {
                return;
            }
        }
        if let Some(targets) = self.targets_mut()
            && let Targets::BusFader { bus_fader } = targets
        {
            *targets = Targets::Bus { bus: std::mem::take(bus_fader) };
        }
    }
}

impl Cue {
    /// [`CueKind::settle_bus_fader`], of a group's cues too.
    pub(crate) fn settle_bus_faders(&mut self) {
        self.kind.settle_bus_fader();
        if let CueKind::Group(group) = &mut self.kind {
            group.cues.iter_mut().for_each(Cue::settle_bus_faders);
        }
    }
}

/// The control cue types, for adding one and switching between them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ControlKind {
    StartStop,
    Pause,
    Volume,
    Pan,
    Rate,
    Position,
    ExitLoop,
    Reset,
    Stopwatch,
}

impl ControlKind {
    /// Whether a control cue of this type can act on `cue`: start/stop and pause on any but a scene marker, loop exits
    /// on sound cues and groups, rate and position on sound, playlist and group cues, the others on live cues as well.
    pub fn can_act_on(self, cue: &Cue) -> bool {
        match self {
            Self::StartStop | Self::Pause => !cue.is_scene(),
            Self::ExitLoop => matches!(cue.kind, CueKind::Sound(_) | CueKind::Group(_)),
            // What comes in live has neither a rate nor a position.
            Self::Rate | Self::Position => {
                matches!(cue.kind, CueKind::Sound(_) | CueKind::Playlist(_) | CueKind::Group(_))
            }
            Self::Volume | Self::Pan | Self::Reset | Self::Stopwatch => cue.is_sounding(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SoundCue {
    /// Path relative to the media folder, always with `/` separators; empty
    /// for a placeholder ([`SoundCue::is_placeholder`]).
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub file: String,
    /// Where it goes and how loud: never empty, no bus twice.
    #[serde(default = "default_sends", skip_serializing_if = "omit_default_sends")]
    pub busses: Vec<BusSend>,
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub volume_db: f64,
    /// Added to `volume_db` so the file plays at the show's loudness
    /// target; `None` = not normalized.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub normalize_db: Option<f64>,
    /// -1 (left) … +1 (right).
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub pan: f64,
    /// Start position, seconds in cue time (the file's time without
    /// [`SoundCue::parts`]).
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub start: f64,
    /// End position, seconds in cue time; `None` = the end of the parts (of the file).
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub end: Option<f64>,
    /// Repeats of the start–end range; ignored while the cue has vamps.
    #[serde(default, rename = "loop", skip_serializing_if = "omit_in_file")]
    pub loop_mode: Repeat,
    /// Seconds (cue time) between two passes of the loop: silence after
    /// each pass, or, negative, the next pass starts this long before the
    /// current one ends and both overlap (by at most half the range).
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub loop_gap: f64,
    /// Regions repeated until an exit-loop cue releases them, in cue time, in order.
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub vamps: Vec<Vamp>,
    /// Points in cue time (seconds) where an exit "at next mark" may leave
    /// a vamp, e.g. bar starts.
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub marks: Vec<f64>,
    /// The parts of the file the cue plays, in order;
    /// none: the whole file. See [`crate::parts`].
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub parts: Vec<Part>,
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub fade_in: f64,
    /// Fade time used when this cue is faded without an explicit time, and
    /// for the end fade.
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub fade_out: f64,
    /// Fade out automatically before the end position.
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub end_fade: bool,
    /// Of the fade-in and the fade-out.
    #[serde(flatten)]
    pub curves: FadeCurves,
    /// Rate, pitch preservation and transposition.
    #[serde(flatten)]
    pub speed: Speed,
}

impl SoundCue {
    /// A placeholder: a sound cue without a file yet (`file` empty), set in
    /// the list before the sound exists. It plays nothing.
    pub fn placeholder() -> Self {
        Self::new("")
    }

    pub fn is_placeholder(&self) -> bool {
        self.file.is_empty()
    }

    /// Seconds (file time) each jump back of the loop over a range of
    /// `range` seconds adds: the gap, an overlap of at most half the range.
    pub fn pass_gap(&self, range: f64) -> f64 {
        if self.loop_gap.is_finite() { self.loop_gap.max(-range / 2.0) } else { 0.0 }
    }

    pub fn new(file: impl Into<String>) -> Self {
        Self {
            file: file.into(),
            busses: default_sends(),
            volume_db: 0.0,
            normalize_db: None,
            pan: 0.0,
            start: 0.0,
            end: None,
            loop_mode: Repeat::Off,
            loop_gap: 0.0,
            vamps: Vec::new(),
            marks: Vec::new(),
            parts: Vec::new(),
            fade_in: 0.0,
            fade_out: 0.0,
            end_fade: false,
            curves: FadeCurves::default(),
            speed: Speed::default(),
        }
    }
}

/// A vamp region, seconds in cue time.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Vamp {
    pub start: f64,
    pub end: f64,
}

/// Fades its targets to a level, by a step, or out and stops them; or the
/// fader of a bus ([`Targets::BusFader`]) to a level or by a step. To a level
/// or by a step it can also fade how loud its targets go to single busses,
/// together with their own level or instead of it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct VolumeCue {
    pub targets: Targets,
    pub action: VolumeAction,
    /// Target level for [`VolumeAction::FadeTo`] (`None`: silence), or the step for [`VolumeAction::FadeBy`]
    /// (`None`: 0).
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub volume_db: Option<f64>,
    /// Overrides the target cue's own fade time; `None` uses it. A bus has
    /// none: without a time its fader moves at once.
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub duration: Option<f64>,
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub curve: FadeCurve,
    /// The sends of its targets it fades, one for each bus: to this level for [`VolumeAction::FadeTo`], by this step
    /// for [`VolumeAction::FadeBy`]. A target that does not go to a bus gets no send to it. What it fades is
    /// [`VolumeCue::faded_sends`].
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub sends: Vec<BusSend>,
    /// Leaves the targets' own level as it is, to fade only sends; `volume_db` says nothing then. Whether it fades
    /// that level is [`VolumeCue::fades_level`].
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub keep_level: bool,
}

impl VolumeCue {
    /// The largest step, dB, up or down: from the lowest minimum a show can have to the highest maximum
    /// ([`LevelLimits::RANGE`]).
    pub const STEP_DB: f64 = 124.0;

    /// Changes what it does. A level is no step, so neither is taken for the other; a step is done at once unless it
    /// has a time, so that it can be repeated quickly. A fade to a level starts at 0 dB if there is none yet. The sends
    /// start again like the level: at 0 dB, or a step of 0 dB. A bus's fader cannot be faded out and stopped: the cues on the bus take its place then. Fading out is of
    /// the whole cue, so no sends are left.
    pub fn set_action(&mut self, action: VolumeAction) {
        let by = |action| action == VolumeAction::FadeBy;
        if by(action) != by(self.action) {
            self.volume_db = by(action).then_some(0.0);
            self.sends.iter_mut().for_each(|send| send.level_db = 0.0);
            if by(action) {
                self.duration = self.duration.or(Some(0.0));
            }
        }
        if action == VolumeAction::FadeTo && self.action != action {
            self.volume_db = self.volume_db.or(Some(0.0));
        }
        self.action = action;
        if let Targets::BusFader { bus_fader } = &mut self.targets
            && action == VolumeAction::FadeOut
        {
            self.targets = Targets::Bus { bus: std::mem::take(bus_fader) };
        }
        self.settle_sends();
    }

    /// Whether it can fade sends: to a level or by a step, and of cues, not the fader of a bus.
    pub fn can_fade_sends(&self) -> bool {
        self.action != VolumeAction::FadeOut && self.fades_bus().is_none()
    }

    /// Drops the sends and `keep_level` where it cannot fade sends ([`VolumeCue::can_fade_sends`]). To be called when
    /// it gets the fader of a bus as target.
    pub fn settle_sends(&mut self) {
        if !self.can_fade_sends() {
            self.sends.clear();
            self.keep_level = false;
        }
    }

    /// The sends of its targets that it fades, each to its level or by it as a step; none where it fades out or moves
    /// the fader of a bus.
    pub fn faded_sends(&self) -> &[BusSend] {
        if self.can_fade_sends() { &self.sends } else { &[] }
    }

    /// Whether it fades its targets' own level, also out; not where it fades only sends or the fader of a bus.
    pub fn fades_level(&self) -> bool {
        self.fades_bus().is_none() && !(self.keep_level && self.can_fade_sends())
    }

    /// What the levels of its sends can be: [`BusSend::RANGE`], or a step up to [`VolumeCue::STEP_DB`] either way.
    pub fn send_range(&self) -> RangeInclusive<f64> {
        match self.action {
            VolumeAction::FadeBy => -Self::STEP_DB..=Self::STEP_DB,
            VolumeAction::FadeTo | VolumeAction::FadeOut => BusSend::RANGE,
        }
    }

    /// The bus (its id) whose fader it moves, if it does not act on cues.
    pub fn fades_bus(&self) -> Option<&str> {
        match &self.targets {
            Targets::BusFader { bus_fader } if self.action != VolumeAction::FadeOut => Some(bus_fader),
            _ => None,
        }
    }
}

/// What a control cue acts on: `"previous"`, `"all"`, `["<cue id>", …]`,
/// `{"bus": "<bus id>"}` or `{"bus_fader": "<bus id>"}`. A group as target
/// means everything in it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Targets {
    /// The entry directly before the control cue in its list, so linked
    /// control cues each act on their own predecessor.
    Previous(PreviousKeyword),
    All(AllKeyword),
    Cues(Vec<CueId>),
    /// Every cue that goes to this bus.
    Bus {
        bus: String,
    },
    /// The fader of this bus itself, whatever plays on it: only for a volume
    /// cue that fades to a level or by a step ([`VolumeCue::fades_bus`]).
    BusFader {
        bus_fader: String,
    },
}

impl Targets {
    /// Whether a start cue can have them: it starts only cues that are named.
    pub fn can_start(&self) -> bool {
        matches!(self, Self::Previous(_) | Self::Cues(_))
    }

    /// The bus (its id) they name, for its cues or its fader.
    pub fn bus(&self) -> Option<&str> {
        match self {
            Self::Bus { bus: id } | Self::BusFader { bus_fader: id } => Some(id),
            Self::Previous(_) | Self::All(_) | Self::Cues(_) => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PreviousKeyword {
    Previous,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AllKeyword {
    All,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VolumeAction {
    FadeTo,
    /// By so many dB from the level each target has, within the show's limits.
    FadeBy,
    FadeOut,
}

/// Leaves the current loop or vamp of running cues; with several vamps,
/// each one releases the next. A counted loop with passes left ends after
/// the pass it is on (on its last pass there is nothing to leave). No
/// target running counts as success.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ExitLoopCue {
    pub targets: Targets,
    #[serde(flatten)]
    pub exit: ExitLoop,
}

/// Starts or stops its targets without moving the playhead.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StartStopCue {
    pub targets: Targets,
    pub action: StartStopAction,
    /// Start sound cues from here (seconds in cue time) instead of their
    /// start position.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<f64>,
    /// How a sound cue started `from` fades in.
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub start_fade: StartFade,
    /// Fades a sound cue started `from` in over this time, not its own
    /// fade-in's ([`StartFade::Here`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fade_in: Option<f64>,
}

impl StartStopCue {
    /// One that starts or stops `targets` from their start, as they fade in there.
    pub fn new(targets: Targets, action: StartStopAction) -> Self {
        Self { targets, action, from: None, start_fade: StartFade::Here, fade_in: None }
    }
}

/// How a start cue's target started from a later position fades in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StartFade {
    /// From where it starts, as if it began there: over its own fade-in
    /// time, or the start cue's.
    #[default]
    Here,
    /// As its file has it: its fade-in counts from its own start, so it
    /// starts at the level the fade-in has there, or at full level past it.
    File,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StartStopAction {
    /// Starts targets that do not run, resumes paused ones.
    Start,
    Stop,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PauseCue {
    pub targets: Targets,
    pub action: PauseAction,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PauseAction {
    Pause,
    Resume,
    /// Pauses all targets if anything of them still plays, else resumes them.
    Toggle,
}

/// Moves the balance of its targets over a time.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PanCue {
    pub targets: Targets,
    /// -1 (left) … +1 (right).
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub pan: f64,
    /// `pan` is a step from where each target is.
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub relative: bool,
    /// Seconds; 0 = at once (with a short smoothing).
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub duration: f64,
    #[serde(default = "default_plain_curve", skip_serializing_if = "omit_default_plain_curve")]
    pub curve: FadeCurve,
}

impl PanCue {
    /// Makes it a step or a value; what it was is taken for neither.
    pub fn set_relative(&mut self, relative: bool) {
        if relative != self.relative {
            (self.relative, self.pan) = (relative, 0.0);
        }
    }
}

/// Changes rate and transposition of its targets over a time; whether the
/// pitch follows the rate stays the target's own setting.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RateCue {
    pub targets: Targets,
    /// Percent (100 = original); `None` leaves the rate as it is.
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub rate: Option<f64>,
    /// Semitones; `None` leaves the transposition as it is.
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub transpose: Option<f64>,
    /// `rate` (then in points) and `transpose` are steps from where each target is.
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub relative: bool,
    /// Seconds; 0 = at once (with a short smoothing).
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub duration: f64,
    #[serde(default = "default_plain_curve", skip_serializing_if = "omit_default_plain_curve")]
    pub curve: FadeCurve,
}

impl RateCue {
    /// Makes it a step or a value: what it changes stays, but starts at no change.
    pub fn set_relative(&mut self, relative: bool) {
        if relative != self.relative {
            self.relative = relative;
            self.rate = self.rate.map(|_| if relative { 0.0 } else { default_rate() });
            self.transpose = self.transpose.map(|_| 0.0);
        }
    }
}

/// Jumps within running sound cues (a playlist: within its current item,
/// relative jumps only).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PositionCue {
    pub targets: Targets,
    pub to: PositionTo,
    /// Crossfade from the old position to the new one, ms.
    #[serde(default = "default_crossfade_ms", skip_serializing_if = "omit_default_crossfade_ms")]
    pub crossfade_ms: f64,
}

fn default_crossfade_ms() -> f64 {
    20.0
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PositionTo {
    /// Seconds in cue time (the file's without parts), like marks.
    Absolute {
        secs: f64,
    },
    /// Seconds ahead (negative: back) of the current position.
    Relative {
        secs: f64,
    },
    /// Mark number `index` of the cue, from 1.
    Mark {
        index: usize,
    },
    NextMark,
    PreviousMark,
}

/// Brings the level, pan, rate, transposition and sends of its targets back to their cues' own.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ResetCue {
    pub targets: Targets,
    /// Seconds.
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub duration: f64,
}

/// Longest countdown of a stopwatch, seconds (100 hours).
pub const MAX_COUNTDOWN: f64 = 360_000.0;

/// A named stopwatch of the show; with `countdown` it counts down.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Stopwatch {
    pub id: String,
    pub name: String,
    /// Seconds a countdown starts from (> 0); it runs on past 0 into
    /// overtime. `None` = counts up from 0.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub countdown: Option<f64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StopwatchCue {
    /// [`Stopwatch::id`]; `None` = not set yet.
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub stopwatch: Option<String>,
    pub action: StopwatchAction,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StopwatchAction {
    /// Runs on from the time it shows.
    Start,
    /// Stands still; the time stays.
    Stop,
    /// Back to 0, standing still.
    Reset,
    /// Back to 0 and running.
    Restart,
}

/// How a loop is left: by an exit-loop cue or a second trigger.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ExitLoop {
    pub mode: ExitMode,
    pub level: LoopLevel,
    /// The cue ends at the exit instead of playing on past the loop.
    pub stop: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LoopLevel {
    /// The first loop or vamp not left yet; a further trigger leaves the next.
    #[default]
    Innermost,
    /// Every loop and vamp at once.
    All,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExitMode {
    /// Finish the current pass, then play on (musically clean).
    #[default]
    LoopEnd,
    /// Leave at the next mark inside the vamp (e.g. a bar start).
    NextMark,
    /// Short crossfade to the exit right away (emergency, missed cue); heard
    /// about 140 ms later while the pitch is kept apart from the rate.
    Immediate,
}

/// Moves the playhead to another top-level cue (a group as a whole), and
/// starts it if so set: the only jump in the list.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GoToCue {
    /// Kept when the target is deleted (it then counts as missing).
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub target: Option<CueId>,
    /// Start the target like a GO on it, not only select it.
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub start: bool,
}

/// A scene marker: a heading in the cue list (act, scene) that structures
/// it. Only its title, notes and colour count; playback passes over it (the
/// playhead never stands on it, a chain runs on to the cue after it).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SceneCue {}

/// A timed pause in a chain: the next cue starts when it has elapsed.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WaitCue {
    /// Seconds.
    pub duration: f64,
}

/// A named network target, e.g. "Lighting desk" → 192.168.1.20:8000.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NetDevice {
    pub id: String,
    pub name: String,
    /// IP address (or host name; resolving it may take a moment).
    pub host: String,
    pub port: u16,
    /// The library device template this device was made from; cues from
    /// that library's presets go to it.
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub template: Option<DeviceTemplateRef>,
}

/// A device template of a cue library.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceTemplateRef {
    pub library: Uuid,
    pub device: String,
}

/// Sends OSC messages over UDP to one device.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct OscCue {
    /// [`NetDevice::id`]; `None` = not set yet.
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub device: Option<String>,
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub messages: Vec<OscMessage>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct OscMessage {
    /// e.g. `/pb/1/go`.
    pub address: String,
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub args: Vec<OscArg>,
}

/// Stored tagged, `{"int": 1}`, `{"float": 1.0}`, `{"string": "go"}`, so a
/// float 1.0 stays a float even through JavaScript.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OscArg {
    Int(i32),
    #[serde(deserialize_with = "finite_f32")]
    Float(f32),
    String(String),
}

/// A float beyond what OSC can send becomes the largest one: infinity would
/// be saved as `null`, which no show file can be read with again.
fn finite_f32<'de, D: serde::Deserializer<'de>>(d: D) -> Result<f32, D::Error> {
    Ok((f64::deserialize(d)? as f32).clamp(f32::MIN, f32::MAX))
}

/// Sends MIDI messages to the machine's MIDI output (machine settings).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MidiCue {
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub messages: Vec<MidiMessage>,
}

/// One outgoing message; channels are 0-based (shown as 1–16).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum MidiMessage {
    ProgramChange {
        channel: u8,
        program: u8,
    },
    ControlChange {
        channel: u8,
        controller: u8,
        value: u8,
    },
    NoteOn {
        channel: u8,
        note: u8,
        velocity: u8,
    },
    NoteOff {
        channel: u8,
        note: u8,
    },
    /// MIDI Show Control, e.g. GO on cue 12.5 of a lighting desk.
    Msc {
        /// Device id of the receiver; 127 = all devices.
        device: u8,
        command: MscCommand,
        /// Cue number, digits and `.`; empty = the receiver's next cue.
        #[serde(default, skip_serializing_if = "omit_in_file")]
        cue: String,
        /// Optional cue list.
        #[serde(default, skip_serializing_if = "omit_in_file")]
        list: String,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MscCommand {
    Go,
    Stop,
    Resume,
}

/// Lowest and highest rate a cue plays at, percent.
pub const RATE_MIN: f64 = 50.0;
pub const RATE_MAX: f64 = 150.0;
/// The largest step of a rate, points: from one end of the range to the other.
pub const RATE_STEP_MAX: f64 = RATE_MAX - RATE_MIN;
/// Largest transposition up or down, semitones.
pub const TRANSPOSE_MAX: f64 = 12.0;

/// How fast and at what pitch a sound or playlist cue plays.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Speed {
    /// Percent of the original speed (100 = original), 50–150.
    #[serde(default = "default_rate", skip_serializing_if = "is_default_rate")]
    pub rate: f64,
    /// The pitch stays when the rate changes (like QLab); off, it follows
    /// the rate like a tape (varispeed).
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    pub preserve_pitch: bool,
    /// Semitones up (positive) or down, −12…+12, also fractions.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub transpose: f64,
}

impl Default for Speed {
    fn default() -> Self {
        Self { rate: default_rate(), preserve_pitch: true, transpose: 0.0 }
    }
}

impl Speed {
    /// Within the ranges playback allows (NaN as the default).
    pub fn clamped(self) -> Self {
        let rate = if self.rate.is_nan() { default_rate() } else { self.rate.clamp(RATE_MIN, RATE_MAX) };
        let transpose =
            if self.transpose.is_nan() { 0.0 } else { self.transpose.clamp(-TRANSPOSE_MAX, TRANSPOSE_MAX) };
        Self { rate, transpose, ..self }
    }

    /// Rate (file time per real time) and pitch (frequency factor) for the
    /// engine; equal for varispeed.
    pub fn factors(self) -> (f64, f64) {
        let s = self.clamped();
        let rate = s.rate / 100.0;
        let shift = 2f64.powf(s.transpose / 12.0);
        (rate, if s.preserve_pitch { shift } else { rate * shift })
    }
}

fn default_rate() -> f64 {
    100.0
}

fn is_default_rate(rate: &f64) -> bool {
    *rate == 100.0
}

fn default_true() -> bool {
    true
}

fn is_true(b: &bool) -> bool {
    *b
}

fn is_zero(x: &f64) -> bool {
    *x == 0.0
}

thread_local! {
    /// Set while [`show_file_json`] runs on this thread.
    static WRITING_FILE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// The show as written to its file: fields at the value they get when
/// missing are left out, and the version is the lowest that holds it all.
/// Everywhere else (the UI) every field is sent.
pub(crate) fn show_file_json(show: &Show) -> Vec<u8> {
    let show = Show { version: needed_version(show), ..show.clone() };
    WRITING_FILE.set(true);
    let json = serde_json::to_vec_pretty(&show);
    WRITING_FILE.set(false);
    json.expect("show serializes")
}

/// Whether [`show_file_json`] runs on this thread.
pub(crate) fn writing_file() -> bool {
    WRITING_FILE.get()
}

/// The curve of a pan or rate cue without one in the file.
fn default_plain_curve() -> FadeCurve {
    FadeCurve::S_CURVE
}

fn omit_default_plain_curve(curve: &FadeCurve) -> bool {
    WRITING_FILE.get() && *curve == default_plain_curve()
}

/// For fields with `#[serde(default)]`; each must match what reading a
/// missing field gives, or a saved show would load changed.
pub(crate) fn omit_in_file<T: Default + PartialEq>(value: &T) -> bool {
    WRITING_FILE.get() && *value == T::default()
}

/// For a count that is 1 when missing.
pub(crate) fn omit_one(value: &u32) -> bool {
    WRITING_FILE.get() && *value == 1
}

fn omit_default_media_root(value: &String) -> bool {
    WRITING_FILE.get() && *value == default_media_root()
}

fn omit_default_busses(value: &Vec<Bus>) -> bool {
    WRITING_FILE.get() && *value == default_busses()
}

fn omit_default_loudness_target(value: &f64) -> bool {
    WRITING_FILE.get() && *value == default_loudness_target()
}

pub(crate) fn omit_default_sends(value: &Vec<BusSend>) -> bool {
    WRITING_FILE.get() && *value == default_sends()
}

fn omit_default_crossfade_ms(value: &f64) -> bool {
    WRITING_FILE.get() && *value == default_crossfade_ms()
}

/// Several files played one after the other as one cue (walk-in, interval).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PlaylistCue {
    /// Played in this order.
    pub items: Vec<PlaylistItem>,
    /// Where it goes and how loud: never empty, no bus twice.
    #[serde(default = "default_sends", skip_serializing_if = "omit_default_sends")]
    pub busses: Vec<BusSend>,
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub volume_db: f64,
    /// -1 (left) … +1 (right), for every item.
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub pan: f64,
    /// Fade-in of every item.
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub fade_in: f64,
    /// Fade time when the cue is faded without an explicit time.
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub fade_out: f64,
    /// Silence between items, seconds.
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub gap: f64,
    /// Start over after the last item.
    #[serde(default, rename = "loop", skip_serializing_if = "omit_in_file")]
    pub looping: bool,
    /// Play the items in a random order instead of the list's.
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub shuffle: Shuffle,
    /// Of the fade-in and the fade-out.
    #[serde(flatten)]
    pub curves: FadeCurves,
    /// Rate, pitch preservation and transposition of every item.
    #[serde(flatten)]
    pub speed: Speed,
}

/// One entry of a playlist: its file, the parts of it that play, and what it
/// plays with instead of the playlist's settings.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PlaylistItem {
    /// Path relative to the media folder.
    pub file: String,
    /// Normalization offset of the file, added to the volume; `None` = not
    /// normalized.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub normalize_db: Option<f64>,
    /// The parts of the file the item plays, in order,
    /// as a sound cue's ([`SoundCue::parts`]); none: the whole file. They
    /// make the item's own cue time, in which its start and end count.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parts: Vec<Part>,
    #[serde(flatten)]
    pub overrides: ItemOverrides,
}

impl PlaylistItem {
    pub fn new(file: impl Into<String>) -> Self {
        Self { file: file.into(), normalize_db: None, parts: Vec::new(), overrides: ItemOverrides::default() }
    }
}

/// What one playlist item plays with instead of the playlist's settings;
/// every field left out keeps the playlist's.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ItemOverrides {
    /// Added to the playlist's volume (like a normalization offset), so the
    /// item stays this much louder or quieter when the playlist's volume is
    /// changed or faded.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub gain_db: f64,
    /// Start position, seconds in the item's cue time (the file's time
    /// without [`PlaylistItem::parts`]; a playlist plays its items from their
    /// start).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub start: f64,
    /// End position, seconds in the item's cue time; `None` = the end of the
    /// parts (of the file).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end: Option<f64>,
    /// -1 (left) … +1 (right).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pan: Option<f64>,
    /// Percent, like [`Speed::rate`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rate: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preserve_pitch: Option<bool>,
    /// Semitones, like [`Speed::transpose`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transpose: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fade_in: Option<f64>,
    /// Fade time when the item is faded without an explicit time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fade_out: Option<f64>,
}

impl ItemOverrides {
    /// `speed` with the overridden values instead.
    pub fn speed_over(&self, speed: Speed) -> Speed {
        Speed {
            rate: self.rate.unwrap_or(speed.rate),
            preserve_pitch: self.preserve_pitch.unwrap_or(speed.preserve_pitch),
            transpose: self.transpose.unwrap_or(speed.transpose),
        }
    }
}

impl PlaylistCue {
    pub fn new(files: Vec<String>) -> Self {
        Self {
            items: files.into_iter().map(PlaylistItem::new).collect(),
            busses: default_sends(),
            volume_db: 0.0,
            pan: 0.0,
            fade_in: 0.0,
            fade_out: 0.0,
            gap: 0.0,
            looping: false,
            shuffle: Shuffle::Off,
            curves: FadeCurves::default(),
            speed: Speed::default(),
        }
    }

    /// Item `index` as a sound cue with the playlist's settings and the
    /// item's own (its parts too); the volume includes the item's gain.
    pub fn item(&self, index: usize) -> Option<SoundCue> {
        let item = self.items.get(index)?;
        let o = &item.overrides;
        Some(SoundCue {
            busses: self.busses.clone(),
            volume_db: self.volume_db + o.gain_db,
            normalize_db: item.normalize_db,
            pan: o.pan.unwrap_or(self.pan),
            fade_in: o.fade_in.unwrap_or(self.fade_in),
            fade_out: o.fade_out.unwrap_or(self.fade_out),
            curves: self.curves.clone(),
            speed: o.speed_over(self.speed),
            start: o.start,
            end: o.end,
            parts: item.parts.clone(),
            ..SoundCue::new(item.file.clone())
        })
    }

    /// Takes the parts, start and end of item `index` from `sound`, the item as
    /// [`PlaylistCue::item`] gives it after an edit of its parts (which moves
    /// start and end along with their material). Nothing for an item not there.
    pub fn set_item_parts(&mut self, index: usize, sound: &SoundCue) {
        if let Some(item) = self.items.get_mut(index) {
            item.parts.clone_from(&sound.parts);
            (item.overrides.start, item.overrides.end) = (sound.start, sound.end);
        }
    }
}

/// Random playing order of a playlist.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Shuffle {
    /// In the list's order.
    #[default]
    Off,
    /// Drawn anew at every start; a repeating playlist keeps it for all passes.
    PerStart,
    /// Drawn anew for every pass of a repeating playlist (a pass never
    /// starts with the item just played); without repeat like `PerStart`.
    PerPass,
}

impl Shuffle {
    pub fn is_off(&self) -> bool {
        *self == Shuffle::Off
    }
}

/// Cues that run as one, started by one GO.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GroupCue {
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub mode: GroupMode,
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub cues: Vec<Cue>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GroupMode {
    /// All cues start together; their follow settings do not apply.
    #[default]
    All,
    /// The first cue starts; the others follow by their follow settings.
    Sequence,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_playlist_item_plays_with_its_overrides() {
        let mut p = PlaylistCue { volume_db: -3.0, pan: -1.0, fade_in: 2.0, ..PlaylistCue::new(vec![]) };
        p.speed.rate = 90.0;
        let overrides = ItemOverrides {
            gain_db: -6.0,
            start: 1.5,
            end: Some(20.0),
            pan: Some(0.5),
            rate: Some(110.0),
            ..ItemOverrides::default()
        };
        p.items = vec![
            PlaylistItem::new("a.wav"),
            PlaylistItem { normalize_db: Some(2.0), overrides, ..PlaylistItem::new("b.wav") },
        ];
        let a = p.item(0).unwrap();
        assert_eq!(
            (a.volume_db, a.normalize_db, a.pan, a.fade_in, a.speed.rate),
            (-3.0, None, -1.0, 2.0, 90.0)
        );
        let b = p.item(1).unwrap();
        assert_eq!(
            (b.volume_db, b.normalize_db, b.pan, b.fade_in, b.speed.rate),
            (-9.0, Some(2.0), 0.5, 2.0, 110.0)
        );
        assert_eq!((a.start, a.end, b.start, b.end), (0.0, None, 1.5, Some(20.0)));
        assert!(b.speed.preserve_pitch, "what is not overridden stays the playlist's");
        // Only what is set is stored, next to the file.
        let json = serde_json::to_value(&p).unwrap();
        assert_eq!(
            json["items"],
            serde_json::json!([
                {"file": "a.wav"},
                {
                    "file": "b.wav", "normalize_db": 2.0, "gain_db": -6.0, "start": 1.5, "end": 20.0,
                    "pan": 0.5, "rate": 110.0
                }
            ])
        );
        assert_eq!(serde_json::from_value::<PlaylistCue>(json).unwrap(), p);
    }

    /// An item plays its parts like a sound cue; an edit of them, made on the item as a sound cue, goes back into it
    /// with the start and end it moved.
    #[test]
    fn a_playlist_item_plays_and_takes_back_its_parts() {
        use crate::parts::Part;
        let mut p = PlaylistCue::new(vec!["a.wav".into(), "b.wav".into()]);
        p.items[1].parts = vec![Part::file(0.0, 10.0), Part::file(20.0, 30.0)];
        p.items[1].overrides.start = 12.0;
        let mut b = p.item(1).unwrap();
        assert_eq!(b.parts, p.items[1].parts);
        assert!(p.item(0).unwrap().parts.is_empty());
        // The second part goes first: the start moves with its material.
        b.move_part(1, 0, 40.0);
        p.set_item_parts(1, &b);
        assert_eq!(p.items[1].parts, [Part::file(20.0, 30.0), Part::file(0.0, 10.0)]);
        assert_eq!(p.items[1].overrides.start, 2.0);
        let json = serde_json::to_value(&p).unwrap();
        assert!(json["items"][0].get("parts").is_none(), "only where there are some");
        assert_eq!(json["items"][1]["parts"][0]["from"], 20.0);
        assert_eq!(serde_json::from_value::<PlaylistCue>(json).unwrap(), p);
    }

    #[test]
    fn a_value_is_not_taken_for_a_step() {
        let previous = || Targets::Previous(PreviousKeyword::Previous);
        let CueKind::Volume(mut volume) = CueKind::control(ControlKind::Volume, previous()) else { panic!() };
        volume.set_action(VolumeAction::FadeTo);
        assert_eq!((volume.volume_db, volume.duration), (Some(0.0), None));
        volume.volume_db = Some(-10.0);
        volume.set_action(VolumeAction::FadeBy);
        assert_eq!((volume.volume_db, volume.duration), (Some(0.0), Some(0.0)));
        (volume.volume_db, volume.duration) = (Some(3.0), Some(2.0));
        volume.set_action(VolumeAction::FadeBy);
        assert_eq!(volume.volume_db, Some(3.0), "the same again changes nothing");
        // A step above the maximum level is no level to be lowered.
        let mut cue = Cue::new(CueKind::Volume(VolumeCue { volume_db: Some(9.0), ..volume.clone() }));
        cue.cap_changed_levels(None, LevelLimits::default());
        assert!(cue.kind.is_step() && cue.levels().is_empty());
        assert!(matches!(&cue.kind, CueKind::Volume(v) if v.volume_db == Some(9.0)));
        volume.set_action(VolumeAction::FadeOut);
        assert_eq!((volume.volume_db, volume.duration), (None, Some(2.0)));
        assert_eq!(volume.targets, previous());

        let CueKind::Rate(mut rate) = CueKind::control(ControlKind::Rate, previous()) else { panic!() };
        rate.set_relative(true);
        assert_eq!((rate.rate, rate.transpose), (Some(0.0), None));
        rate.set_relative(false);
        assert_eq!((rate.rate, rate.transpose), (Some(100.0), None));
        let CueKind::Pan(mut pan) = CueKind::control(ControlKind::Pan, previous()) else { panic!() };
        pan.pan = 1.0;
        pan.set_relative(true);
        assert_eq!((pan.relative, pan.pan), (true, 0.0));
    }

    #[test]
    fn converting_a_control_cue_keeps_targets_duration_and_curve() {
        let id = CueId::new();
        let volume = CueKind::Volume(VolumeCue {
            targets: Targets::Cues(vec![id]),
            action: VolumeAction::FadeTo,
            volume_db: Some(-6.0),
            duration: Some(4.0),
            curve: FadeCurve::LINEAR,
            sends: vec![BusSend::new("foyer")],
            keep_level: true,
        });
        // Its sends are its own.
        let back = volume.convert(ControlKind::Pan).unwrap().convert(ControlKind::Volume).unwrap();
        for converted in [back, volume.convert(ControlKind::Volume).unwrap()] {
            let CueKind::Volume(v) = converted else { panic!() };
            assert_eq!((v.sends, v.keep_level, v.duration), (vec![], false, Some(4.0)));
        }
        let Some(CueKind::Pan(p)) = volume.convert(ControlKind::Pan) else { panic!() };
        assert_eq!((p.targets, p.duration, p.curve), (Targets::Cues(vec![id]), 4.0, FadeCurve::LINEAR));
        let Some(CueKind::Reset(r)) = CueKind::Pan(PanCue {
            targets: Targets::All(AllKeyword::All),
            pan: 1.0,
            relative: false,
            duration: 2.0,
            curve: FadeCurve::S_CURVE,
        })
        .convert(ControlKind::Reset) else {
            panic!()
        };
        assert_eq!((r.targets, r.duration), (Targets::All(AllKeyword::All), 2.0));
        let all = CueKind::control(ControlKind::Pause, Targets::Bus { bus: "main".into() });
        let Some(CueKind::StartStop(s)) = all.convert(ControlKind::StartStop) else { panic!() };
        assert_eq!(s.targets, Targets::Previous(PreviousKeyword::Previous), "a start needs cues");
        assert_eq!(CueKind::Wait(WaitCue { duration: 1.0 }).convert(ControlKind::Pan), None);
    }

    fn bus_fade(bus: &str, action: VolumeAction, volume_db: Option<f64>) -> VolumeCue {
        let targets = Targets::BusFader { bus_fader: bus.into() };
        VolumeCue {
            targets,
            action,
            volume_db,
            duration: Some(3.0),
            curve: FadeCurve::default(),
            sends: Vec::new(),
            keep_level: false,
        }
    }

    /// Fades only the send to the foyer.
    fn send_fade(action: VolumeAction, level_db: f64) -> VolumeCue {
        let sends = vec![BusSend { bus: "foyer".into(), level_db }];
        let targets = Targets::All(AllKeyword::All);
        VolumeCue { targets, sends, keep_level: true, ..bus_fade("", action, None) }
    }

    #[test]
    fn a_fade_to_a_level_starts_at_0_db_unless_it_has_one() {
        let mut volume = VolumeCue { volume_db: None, ..send_fade(VolumeAction::FadeOut, 0.0) };
        volume.set_action(VolumeAction::FadeTo);
        assert_eq!(volume.volume_db, Some(0.0));
        volume.volume_db = Some(-12.0);
        volume.set_action(VolumeAction::FadeOut);
        volume.set_action(VolumeAction::FadeTo);
        assert_eq!(volume.volume_db, Some(-12.0), "it keeps the one it had");
        volume.volume_db = None;
        volume.set_action(VolumeAction::FadeTo);
        assert_eq!(volume.volume_db, None, "the same again leaves silence alone");
    }

    #[test]
    fn the_sends_a_volume_cue_fades_start_again_with_its_level() {
        let mut volume = send_fade(VolumeAction::FadeTo, -6.0);
        let foyer = |level_db| [BusSend { bus: "foyer".into(), level_db }];
        volume.set_action(VolumeAction::FadeTo);
        assert_eq!((volume.faded_sends(), volume.fades_level()), (&foyer(-6.0)[..], false));
        volume.set_action(VolumeAction::FadeBy);
        assert_eq!((volume.faded_sends(), volume.fades_level()), (&foyer(0.0)[..], false));
        volume.sends[0].level_db = 3.0;
        volume.set_action(VolumeAction::FadeBy);
        assert_eq!(volume.faded_sends(), foyer(3.0), "the same again changes nothing");
        volume.set_action(VolumeAction::FadeTo);
        assert_eq!((volume.faded_sends(), volume.fades_level()), (&foyer(0.0)[..], false));
        volume.set_action(VolumeAction::FadeOut);
        assert_eq!((&volume.sends[..], volume.keep_level, volume.fades_level()), (&[][..], false, true));
    }

    #[test]
    fn a_cue_that_fades_out_or_a_bus_has_no_sends() {
        let out = send_fade(VolumeAction::FadeOut, -6.0);
        let fader = Targets::BusFader { bus_fader: "main".into() };
        let fader = VolumeCue { targets: fader, ..send_fade(VolumeAction::FadeTo, -6.0) };
        assert!(out.faded_sends().is_empty() && out.fades_level());
        assert!(fader.faded_sends().is_empty() && !fader.fades_level());

        // What a file edited by hand has left over goes, in a group too.
        let kept = send_fade(VolumeAction::FadeBy, -6.0);
        let cue = |volume: &VolumeCue| Cue::new(CueKind::Volume(volume.clone()));
        let inner = vec![cue(&out), cue(&fader), cue(&kept)];
        let group = Cue::new(CueKind::Group(GroupCue { cues: inner, ..GroupCue::default() }));
        let mut show = Show { cues: vec![cue(&fader), group], ..Show::default() };
        show.settle_targets();
        let volumes = show.all().into_iter().filter_map(|cue| match &cue.kind {
            CueKind::Volume(volume) => Some(volume.clone()),
            _ => None,
        });
        let none = |volume: VolumeCue| VolumeCue { sends: vec![], keep_level: false, ..volume };
        let expected = [none(fader.clone()), none(out), none(fader), kept];
        assert_eq!(volumes.collect::<Vec<_>>(), expected);
    }

    #[test]
    fn a_level_that_is_not_faded_is_none() {
        let mut volume = send_fade(VolumeAction::FadeTo, 0.0);
        volume.volume_db = Some(20.0);
        let mut cue = Cue::new(CueKind::Volume(volume));
        let before = cue.clone();
        cue.cap_changed_levels(None, LevelLimits::default());
        assert!(cue == before && cue.levels().is_empty());
        // Once it is, it has to be in the limits.
        let CueKind::Volume(volume) = &mut cue.kind else { unreachable!() };
        volume.keep_level = false;
        cue.cap_changed_levels(Some(&before), LevelLimits::default());
        assert_eq!(cue.levels(), [(cue.id, 6.0)]);
    }

    #[test]
    fn a_bus_fader_gives_way_to_the_cues_on_the_bus_where_it_cannot_be_moved() {
        let on_bus = Some(Targets::Bus { bus: "foyer".into() });
        let mut volume = bus_fade("foyer", VolumeAction::FadeTo, Some(-6.0));
        assert_eq!(volume.fades_bus(), Some("foyer"));
        volume.set_action(VolumeAction::FadeBy);
        assert_eq!((volume.fades_bus(), volume.targets.bus()), (Some("foyer"), Some("foyer")));
        for kind in [
            ControlKind::Pause,
            ControlKind::Volume,
            ControlKind::Pan,
            ControlKind::Rate,
            ControlKind::Position,
            ControlKind::ExitLoop,
            ControlKind::Reset,
        ] {
            // (A volume cue made anew fades out.)
            let converted = CueKind::Volume(volume.clone()).convert(kind).unwrap();
            assert_eq!(converted.targets(), on_bus.as_ref(), "{kind:?}");
        }
        let start = CueKind::Volume(volume.clone()).convert(ControlKind::StartStop).unwrap();
        assert_eq!(start.targets(), Some(&Targets::Previous(PreviousKeyword::Previous)));
        volume.set_action(VolumeAction::FadeOut);
        assert_eq!((volume.fades_bus(), Some(&volume.targets)), (None, on_bus.as_ref()));

        // As only a file edited by hand has it, or a preset: in the list, a group and on a button.
        let targets = Targets::BusFader { bus_fader: "foyer".into() };
        let reset = || Cue::new(CueKind::control(ControlKind::Reset, targets.clone()));
        let group = Cue::new(CueKind::Group(GroupCue { cues: vec![reset()], ..GroupCue::default() }));
        let fade = Cue::new(CueKind::Volume(bus_fade("foyer", VolumeAction::FadeTo, None)));
        let mut page = crate::board::BoardPage::new("Page".into());
        page.buttons.push(crate::board::BoardButton::own(crate::board::Cell::new(0, 0), reset()));
        let mut show =
            Show { cues: vec![reset(), group, fade.clone()], soundboard: vec![page], ..Show::default() };
        show.settle_targets();
        let settled: Vec<Option<Targets>> =
            show.all().iter().map(|cue| cue.kind.targets().cloned()).collect();
        assert_eq!(settled, [on_bus.clone(), None, on_bus.clone(), Some(targets), on_bus]);
        assert_eq!(show.chosen_targets(fade.id, fade.kind.targets().unwrap()), []);
    }

    #[test]
    fn a_level_a_bus_is_faded_to_has_the_limits_of_busses() {
        let limits = LevelLimits { max_db: -10.0, min_db: -40.0 };
        let level = |cue: &Cue| cue.levels()[0].1;
        let mut fade = Cue::new(CueKind::Volume(bus_fade("main", VolumeAction::FadeTo, Some(5.0))));
        fade.cap_changed_levels(None, limits);
        assert_eq!(level(&fade), 0.0);
        // The same number for cues is another level.
        let before = fade.clone();
        *fade.kind.targets_mut().unwrap() = Targets::Bus { bus: "main".into() };
        fade.cap_changed_levels(Some(&before), limits);
        assert_eq!(level(&fade), -10.0);

        let fade = |db| Cue::new(CueKind::Volume(bus_fade("main", VolumeAction::FadeTo, Some(db))));
        let step = Cue::new(CueKind::Volume(bus_fade("main", VolumeAction::FadeBy, Some(20.0))));
        let mut show = Show { cues: vec![fade(4.0), fade(-50.0), fade(-1.0), step], ..Show::default() };
        let changes = show.clamp_levels(LevelLimits::default(), limits);
        let levels: Vec<f64> = show.cues[..3].iter().map(level).collect();
        assert_eq!(levels, [0.0, SILENCE_DB, -1.0]);
        assert_eq!(changes.capped_bus_fades, [show.cues[0].id]);
        assert_eq!((changes.capped, changes.silenced), (vec![], vec![show.cues[1].id]));
        assert!(matches!(&show.cues[3].kind, CueKind::Volume(v) if v.volume_db == Some(20.0)));
    }

    #[test]
    fn previous_control_target_skips_cues_that_cannot_receive_changes() {
        let mut group = Cue::new(CueKind::Group(GroupCue::default()));
        let sound = Cue::new(CueKind::Sound(SoundCue::new("sound.wav")));
        if let CueKind::Group(g) = &mut group.kind {
            g.cues.push(Cue::new(CueKind::Group(GroupCue { mode: GroupMode::All, cues: vec![sound] })));
        }
        let empty_group = Cue::new(CueKind::Group(GroupCue::default()));
        let pause = Cue::new(CueKind::Pause(PauseCue {
            targets: Targets::Previous(PreviousKeyword::Previous),
            action: PauseAction::Pause,
        }));
        let target = Cue::new(CueKind::Pause(PauseCue {
            targets: Targets::Previous(PreviousKeyword::Previous),
            action: PauseAction::Pause,
        }));
        let show = Show { cues: vec![group.clone(), empty_group, pause, target.clone()], ..Show::default() };
        assert_eq!(show.previous_control_target_before(target.id), Some(group.id));

        let playlist = Cue::new(CueKind::Playlist(PlaylistCue::new(vec![])));
        let show = Show { cues: vec![group, playlist.clone(), target.clone()], ..Show::default() };
        assert_eq!(show.previous_control_target_before(target.id), Some(playlist.id));
    }

    #[test]
    fn new_pan_cues_use_the_s_curve() {
        let Some(CueKind::Pan(p)) = Some(CueKind::control(ControlKind::Pan, Targets::All(AllKeyword::All)))
        else {
            panic!()
        };
        assert_eq!(p.curve, FadeCurve::S_CURVE);
    }

    #[test]
    fn speed_defaults_stay_out_of_the_file() {
        let sound = SoundCue::new("a.wav");
        let json = serde_json::to_value(&sound).unwrap();
        for key in ["rate", "preserve_pitch", "transpose", "speed"] {
            assert!(json.get(key).is_none(), "{key} in {json}");
        }
        let read: SoundCue = serde_json::from_value(serde_json::json!({ "file": "a.wav" })).unwrap();
        assert_eq!(read.speed, Speed::default());
        assert!(read.speed.preserve_pitch);
        let set = SoundCue { speed: Speed { rate: 80.0, preserve_pitch: false, transpose: -3.0 }, ..sound };
        let json = serde_json::to_value(&set).unwrap();
        assert_eq!(json["rate"], 80.0);
        assert_eq!(json["preserve_pitch"], false);
        assert_eq!(json["transpose"], -3.0);
        assert_eq!(serde_json::from_value::<SoundCue>(json).unwrap(), set);
    }

    #[test]
    fn speed_factors_for_the_engine() {
        let close = |(a, b): (f64, f64), (c, d): (f64, f64)| (a - c).abs() < 1e-9 && (b - d).abs() < 1e-9;
        let speed = |rate, preserve_pitch, transpose| Speed { rate, preserve_pitch, transpose };
        assert!(close(speed(80.0, false, 0.0).factors(), (0.8, 0.8)));
        assert!(close(speed(80.0, true, 0.0).factors(), (0.8, 1.0)));
        assert!(close(speed(100.0, true, 3.0).factors(), (1.0, 2f64.powf(0.25))));
        assert!(close(speed(50.0, false, 12.0).factors(), (0.5, 1.0)));
        // Out of range: clamped.
        assert!(close(speed(300.0, true, -20.0).factors(), (1.5, 0.5)));
        assert!(close(speed(f64::NAN, true, f64::NAN).factors(), (1.0, 1.0)));
    }

    #[test]
    fn rate_cue_converts_with_targets_duration_and_curve() {
        let pan = CueKind::Pan(PanCue {
            targets: Targets::All(AllKeyword::All),
            pan: 0.5,
            relative: false,
            duration: 3.0,
            curve: FadeCurve::LINEAR,
        });
        let Some(CueKind::Rate(r)) = pan.convert(ControlKind::Rate) else { panic!() };
        assert_eq!(r.targets, Targets::All(AllKeyword::All));
        assert_eq!((r.duration, r.rate, r.transpose), (3.0, Some(100.0), None));
        assert_eq!(r.curve, FadeCurve::LINEAR);
        let Some(CueKind::Volume(v)) = CueKind::Rate(r).convert(ControlKind::Volume) else { panic!() };
        assert_eq!((v.duration, v.curve), (Some(3.0), FadeCurve::LINEAR));
        assert_eq!(
            CueKind::Wait(WaitCue { duration: 1.0 }).convert(ControlKind::Pan),
            None,
            "not a control cue"
        );
    }

    fn sound(volume_db: f64) -> Cue {
        Cue::new(CueKind::Sound(SoundCue { volume_db, ..SoundCue::new("a.wav") }))
    }

    fn wait() -> Cue {
        Cue::new(CueKind::Wait(WaitCue { duration: 1.0 }))
    }

    fn scene() -> Cue {
        Cue::new(CueKind::Scene(SceneCue {}))
    }

    fn group(mode: GroupMode, cues: Vec<Cue>) -> Cue {
        Cue::new(CueKind::Group(GroupCue { mode, cues }))
    }

    #[test]
    fn cues_in_a_group_go_with_it() {
        let inner = wait();
        let deep = group(GroupMode::All, vec![inner.clone()]);
        let outer = group(GroupMode::All, vec![deep.clone()]);
        let other = wait();
        let show = Show { cues: vec![outer.clone(), other.clone()], ..Show::default() };
        assert_eq!(show.root_of(inner.id), outer.id);
        assert_eq!(show.root_of(other.id), other.id);
        assert_eq!(show.outermost(vec![other.id, inner.id, deep.id]), [other.id, deep.id]);
        let all: Vec<CueId> = with_inner(&show.cues).iter().map(|cue| cue.id).collect();
        assert_eq!(all, [outer.id, deep.id, inner.id, other.id]);
    }

    #[test]
    fn a_cue_has_its_place_in_the_list_that_holds_it() {
        let (first, inner, own) = (wait(), wait(), wait());
        let outer = group(GroupMode::All, vec![wait(), inner.clone()]);
        let on_a_button = group(GroupMode::All, vec![own.clone()]);
        let mut page = crate::BoardPage::new("Page".into());
        page.buttons.push(crate::BoardButton::own(crate::Cell::new(0, 0), on_a_button.clone()));
        let cues = vec![first.clone(), outer.clone()];
        let show = Show { cues, soundboard: vec![page], ..Show::default() };
        assert_eq!(show.place_of(outer.id), Some((None, 1)));
        assert_eq!(show.place_of(inner.id), Some((Some(outer.id), 1)));
        assert_eq!(show.place_of(own.id), Some((Some(on_a_button.id), 0)));
        assert_eq!(show.place_of(on_a_button.id), None, "a button's own cue is in no list");
        assert_eq!(show.list_of(None).map(<[Cue]>::len), Some(2));
        assert_eq!(show.list_of(Some(outer.id)).map(<[Cue]>::len), Some(2));
        assert_eq!(show.list_of(Some(first.id)), None, "no group");
        assert!(show.can_group(&[own.id]), "inside a button's group as in the list");
        assert!(!show.can_group(&[on_a_button.id]) && !show.can_group(&[first.id, inner.id]));
    }

    #[test]
    fn arming_several_makes_them_alike() {
        let (armed, marker) = (wait(), Cue::new(CueKind::Scene(SceneCue {})));
        let disarmed = armed.with_disarmed(true).unwrap();
        assert_eq!(all_armed([&armed, &marker]), Some(true));
        assert_eq!(all_armed([&armed, &disarmed]), Some(false));
        assert_eq!(all_armed([&marker]), None, "a scene marker is never disarmed");
        assert!(marker.with_disarmed(true).is_none() && disarmed.with_disarmed(true).is_none());
    }

    #[test]
    fn a_point_the_type_does_not_have_is_read_as_the_nearest() {
        let at = |mut cue: Cue, at: FollowWhen| {
            cue.follow.when = at;
            cue.effective_follow()
        };
        let fading = |fade_out: f64| {
            let sound = SoundCue { fade_out, end_fade: true, ..SoundCue::new("a.wav") };
            Cue::new(CueKind::Sound(sound))
        };
        assert_eq!(at(fading(2.0), FollowWhen::BeforeFadeOut), FollowWhen::BeforeFadeOut);
        assert_eq!(at(fading(0.0), FollowWhen::BeforeFadeOut), FollowWhen::End);
        assert_eq!(at(wait(), FollowWhen::AfterFadeIn), FollowWhen::Start);
        assert_eq!(at(wait(), FollowWhen::LoopExit { of: None }), FollowWhen::End);
        let pause = Cue::new(CueKind::control(ControlKind::Pause, Targets::Cues(Vec::new())));
        assert_eq!(at(pause.clone(), FollowWhen::End), FollowWhen::Start);
        assert_eq!(at(pause, FollowWhen::AfterEnd { secs: 2.0 }), FollowWhen::After { secs: 2.0 });
    }

    #[test]
    fn a_live_cue_has_points_before_its_end_only_with_a_duration() {
        let live = |duration, fade_in| {
            let live = LiveCue { duration, fade_in, end_fade: true, fade_out: 2.0, ..LiveCue::new("mic") };
            Cue::new(CueKind::Live(live))
        };
        let at = |mut cue: Cue, at: FollowWhen| {
            cue.follow.when = at;
            cue.effective_follow()
        };
        let before_end = FollowWhen::BeforeEnd { secs: 3.0 };
        for when in [FollowWhen::BeforeFadeOut, before_end] {
            assert_eq!(at(live(Some(10.0), 0.0), when), when);
            assert_eq!(at(live(None, 0.0), when), FollowWhen::End);
        }
        assert_eq!(at(live(None, 1.0), FollowWhen::AfterFadeIn), FollowWhen::AfterFadeIn);
        assert_eq!(at(live(None, 0.0), FollowWhen::AfterFadeIn), FollowWhen::Start);
        let after = FollowWhen::AfterEnd { secs: 1.0 };
        assert_eq!(at(live(None, 0.0), after), after);
    }

    #[test]
    fn a_live_cue_has_neither_rate_nor_position_nor_loops() {
        let live = Cue::new(CueKind::Live(LiveCue::new("mic")));
        use ControlKind::*;
        for kind in [StartStop, Pause, Volume, Pan, Reset] {
            assert!(kind.can_act_on(&live), "{kind:?}");
        }
        for kind in [Rate, Position, ExitLoop] {
            assert!(!kind.can_act_on(&live), "{kind:?}");
        }
        assert!(live.is_sounding() && live.makes_sound() && live.accepts_control_changes());
        assert!(live.media_files().is_empty());
    }

    fn volume_of(show: &Show, id: CueId) -> f64 {
        match &show.cue(id).unwrap().kind {
            CueKind::Sound(s) => s.volume_db,
            _ => panic!("not a sound cue"),
        }
    }

    #[test]
    fn played_level_respects_the_limits() {
        let limits = LevelLimits::default();
        assert_eq!((limits.max_db, limits.min_db), (6.0, -60.0));
        assert_eq!(limits.level(-10.0, -3.0), Some(-13.0));
        assert_eq!(limits.level(0.0, 10.0), Some(6.0), "capped at the maximum");
        assert_eq!(limits.level(-60.0, 30.0), None, "at the minimum is silence, whatever the offset");
        assert_eq!(limits.level(f64::NAN, 0.0), None);
        assert_eq!(limits.level(-6.0, f64::NAN), Some(-6.0), "a broken offset counts as none");
        assert_eq!(limits.level(-6.0, f64::INFINITY), Some(-6.0));

        assert!(limits.caps(0.0, 10.0));
        assert!(!limits.caps(0.0, 6.0), "exactly the maximum is not capped");
        assert!(!limits.caps(-70.0, 100.0), "silence is not capped");

        assert!(limits.silences(-60.0));
        assert!(!limits.silences(-59.9));
        assert!(!limits.silences(SILENCE_DB), "set to silence on purpose");
    }

    #[test]
    fn new_limits_cap_and_silence_volumes_inside_groups_too() {
        let (loud, quiet_before, silent, quiet_now) =
            (sound(10.0), sound(-65.0), sound(SILENCE_DB), sound(-50.0));
        let inner = sound(8.0);
        let ids = [loud.id, quiet_before.id, silent.id, quiet_now.id, inner.id];
        let mut fade =
            Cue::new(CueKind::control(ControlKind::Volume, Targets::Previous(PreviousKeyword::Previous)));
        if let CueKind::Volume(v) = &mut fade.kind {
            v.volume_db = Some(9.0);
        }
        let fade_id = fade.id;
        let mut show = Show {
            cues: vec![loud, quiet_before, silent, quiet_now, group(GroupMode::All, vec![inner]), fade],
            ..Show::default()
        };
        let new = LevelLimits { max_db: 3.0, min_db: -40.0 };
        let changes = show.clamp_levels(LevelLimits::default(), new);
        assert_eq!(changes.capped, [ids[0], ids[4], fade_id]);
        assert_eq!(changes.silenced, [ids[3]], "only what was audible before is reported");
        let volumes: Vec<f64> = ids.iter().map(|id| volume_of(&show, *id)).collect();
        assert_eq!(volumes, [3.0, SILENCE_DB, SILENCE_DB, SILENCE_DB, 3.0]);

        // Lowering the minimum again brings nothing back.
        let changes = show.clamp_levels(new, LevelLimits::default());
        assert_eq!(changes, LevelChanges::default());
        assert_eq!(volume_of(&show, ids[1]), SILENCE_DB);
    }

    #[test]
    fn new_limits_change_the_busses_too() {
        let bus = |name: &str, level_db| Bus { level_db, ..Bus::new(name, name) };
        let mut show = Show {
            busses: vec![bus("main", 5.0), bus("quiet", -50.0), bus("before", -65.0), bus("off", SILENCE_DB)],
            ..Show::default()
        };
        let levels = |show: &Show| show.busses.iter().map(|bus| bus.level_db).collect::<Vec<_>>();
        let new = LevelLimits { max_db: 3.0, min_db: -40.0 };
        let changes = show.clamp_levels(LevelLimits::default(), new);
        assert_eq!(levels(&show), [3.0, SILENCE_DB, SILENCE_DB, SILENCE_DB]);
        assert_eq!(
            (&changes.capped_busses[..], &changes.silenced_busses[..]),
            (&["main".into()][..], &["quiet".into()][..])
        );
        assert!(changes.capped.is_empty() && changes.silenced.is_empty());

        // At 0 dB a bus changes nothing: there it stays, however low the cues are kept.
        show.busses = vec![bus("main", 0.0), bus("loud", 2.0)];
        let changes = show.clamp_levels(new, LevelLimits { max_db: -10.0, min_db: -40.0 });
        assert_eq!((levels(&show), changes.capped_busses), (vec![0.0, 0.0], vec!["loud".to_owned()]));
        let changes = show.clamp_levels(new, LevelLimits { max_db: 20.0, min_db: 3.0 });
        assert_eq!((levels(&show), changes), (vec![0.0, 0.0], LevelChanges::default()));
    }

    #[test]
    fn only_changed_volumes_are_capped() {
        let before = sound(10.0);
        let mut cue = before.clone();
        cue.cap_changed_levels(Some(&before), LevelLimits::default());
        assert_eq!(cue.levels(), [(cue.id, 10.0)], "read from the file, untouched");
        if let CueKind::Sound(s) = &mut cue.kind {
            s.volume_db = 12.0;
        }
        cue.cap_changed_levels(Some(&before), LevelLimits::default());
        assert_eq!(cue.levels(), [(cue.id, 6.0)]);
        let mut new = sound(10.0);
        new.cap_changed_levels(None, LevelLimits::default());
        assert_eq!(new.levels(), [(new.id, 6.0)], "a new cue is capped");
        let silence_fade =
            Cue::new(CueKind::control(ControlKind::Volume, Targets::Previous(PreviousKeyword::Previous)));
        assert!(silence_fade.levels().is_empty(), "a fade without a target level sets none");
    }

    #[test]
    fn walking_the_list_passes_scene_markers_and_respects_groups() {
        let (first, a, marker, b) = (scene(), wait(), scene(), wait());
        let (c, d) = (wait(), wait());
        let (e, f) = (wait(), wait());
        let sequence = group(GroupMode::Sequence, vec![c.clone(), d.clone()]);
        let together = group(GroupMode::All, vec![e.clone(), f.clone()]);
        let show = Show {
            cues: vec![
                first.clone(),
                a.clone(),
                marker.clone(),
                b.clone(),
                sequence.clone(),
                together.clone(),
            ],
            ..Show::default()
        };

        assert_eq!(show.playable_from(0), Some(1));
        assert_eq!(show.playable_from(2), Some(3));
        assert_eq!(show.playable_from(6), None);

        assert_eq!(show.next_after(a.id), Some(b.id), "past the scene marker");
        assert_eq!(show.next_after(c.id), Some(d.id), "a sequence chains");
        assert_eq!(show.next_after(d.id), None, "the end of the group");
        assert_eq!(show.next_after(e.id), None, "cues starting together do not chain");
        assert_eq!(show.next_after(together.id), None);
        assert_eq!(show.next_after(CueId::new()), None);

        assert_eq!(show.parent(d.id).map(|g| g.id), Some(sequence.id));
        assert_eq!(show.parent(a.id), None);
        assert_eq!(show.index_of(b.id), Some(3));
        assert_eq!(show.index_of(c.id), None, "top level only");
        let all: Vec<CueId> = show.all().iter().map(|c| c.id).collect();
        assert_eq!(
            all[4..],
            [sequence.id, c.id, d.id, together.id, e.id, f.id],
            "each group before its cues"
        );
        assert_eq!(together.descendants(), [e.id, f.id]);
    }

    #[test]
    fn a_renewed_copy_keeps_its_inner_references() {
        let inner = sound(0.0);
        let outside = CueId::new();
        let mut exit =
            Cue::new(CueKind::control(ControlKind::ExitLoop, Targets::Cues(vec![inner.id, outside])));
        exit.follow = Follow::new(FollowWhen::LoopExit { of: Some(inner.id) });
        let goto = Cue::new(CueKind::GoTo(GoToCue { target: Some(inner.id), start: false }));
        let mut copy = group(GroupMode::Sequence, vec![inner.clone(), exit.clone(), goto.clone()]);
        copy.link = Some(LinkId::new());
        let original = copy.clone();
        copy.renew_ids();

        assert_ne!(copy.id, original.id);
        assert_eq!(copy.link, None, "a copy is not an instance");
        let CueKind::Group(g) = &copy.kind else { panic!() };
        let new_inner = g.cues[0].id;
        assert!(![inner.id, exit.id, goto.id].contains(&new_inner));
        assert_eq!(g.cues[1].kind.targets(), Some(&Targets::Cues(vec![new_inner, outside])), "outside stays");
        assert_eq!(g.cues[1].follow.when, FollowWhen::LoopExit { of: Some(new_inner) });
        assert!(matches!(g.cues[2].kind, CueKind::GoTo(GoToCue { target: Some(t), .. }) if t == new_inner));
    }

    #[test]
    fn a_cue_takes_the_place_of_another_with_what_is_inside() {
        let preset = || {
            let inner = sound(0.0);
            let fade = Cue::new(CueKind::control(ControlKind::Volume, Targets::Cues(vec![inner.id])));
            let mut all = group(GroupMode::Sequence, vec![inner, fade]);
            let exit = CueKind::control(ControlKind::ExitLoop, Targets::Cues(vec![all.id]));
            let CueKind::Group(g) = &mut all.kind else { panic!() };
            g.cues.push(Cue::new(exit));
            all
        };
        let (mut old, mut new) = (preset(), preset());
        let CueKind::Group(g) = &mut old.kind else { panic!() };
        g.cues[0].number = "7.1".into();
        g.cues[0].link = Some(LinkId::new());
        new.take_place_of(&old);
        assert_eq!(new, old, "ids, numbers, links and references");

        // Cues without a counterpart keep their ids.
        let CueKind::Group(g) = &mut old.kind else { panic!() };
        g.cues.truncate(1);
        let mut new = preset();
        let before = new.descendants();
        new.take_place_of(&old);
        assert_eq!(new.descendants(), [old.descendants()[0], before[1], before[2]]);
    }

    #[test]
    fn cues_with_the_same_id_are_told_apart() {
        let inner = sound(0.0);
        let fade = Cue::new(CueKind::control(ControlKind::Volume, Targets::Cues(vec![inner.id])));
        let first = group(GroupMode::All, vec![inner, fade]);
        let single = sound(-3.0);
        let mut show =
            Show { cues: vec![first.clone(), single.clone(), first.clone(), single], ..Show::default() };
        let untouched = show.cues[..2].to_vec();
        show.separate_ids();
        assert_eq!(show.cues[..2], untouched);
        let ids: HashSet<CueId> = show.all().iter().map(|c| c.id).collect();
        assert_eq!(ids.len(), 8);
        let CueKind::Group(copy) = &show.cues[2].kind else { panic!() };
        assert_eq!(copy.cues[1].kind.targets(), Some(&Targets::Cues(vec![copy.cues[0].id])), "its own sound");
        let separate = show.clone();
        show.separate_ids();
        assert_eq!(show, separate, "nothing left to do");
    }

    #[test]
    fn an_osc_float_too_big_to_send_can_still_be_saved() {
        let arg: OscArg = serde_json::from_str(r#"{"float": 1e300}"#).unwrap();
        assert_eq!(arg, OscArg::Float(f32::MAX));
        let json = serde_json::to_string(&arg).unwrap();
        assert_eq!(serde_json::from_str::<OscArg>(&json).unwrap(), arg, "{json}");
    }

    #[test]
    fn endless_cues_do_not_end_by_themselves() {
        let with = |f: fn(&mut SoundCue)| {
            let mut s = SoundCue::new("a.wav");
            f(&mut s);
            Cue::new(CueKind::Sound(s))
        };
        assert!(with(|_| {}).ends_by_itself());
        assert!(with(|s| s.loop_mode = Repeat::Times(3)).ends_by_itself());
        assert!(!with(|s| s.loop_mode = Repeat::Forever).ends_by_itself());
        assert!(!with(|s| s.vamps = vec![Vamp { start: 1.0, end: 2.0 }]).ends_by_itself());
        let list = |looping| Cue::new(CueKind::Playlist(PlaylistCue { looping, ..PlaylistCue::new(vec![]) }));
        assert!(list(false).ends_by_itself());
        assert!(!list(true).ends_by_itself());
        let live = |duration| Cue::new(CueKind::Live(LiveCue { duration, ..LiveCue::new("mic") }));
        assert!(live(Some(5.0)).ends_by_itself());
        assert!(!live(None).ends_by_itself());
        assert!(!group(GroupMode::All, vec![wait(), live(None)]).ends_by_itself());
        assert!(wait().ends_by_itself());
        assert!(group(GroupMode::All, vec![wait(), list(false)]).ends_by_itself());
        assert!(!group(GroupMode::All, vec![wait(), list(true)]).ends_by_itself());
    }

    #[test]
    fn linked_cues_follow_the_changed_one() {
        let link = Some(LinkId::new());
        let linked = |volume| Cue { link, title: format!("{volume}"), ..sound(volume) };
        let (a, b, c) = (linked(-3.0), linked(-3.0), linked(-3.0));
        let ids = [a.id, b.id, c.id];
        let before = Show { cues: vec![a, b, c], ..Show::default() };
        assert_eq!(before.linked(ids[1]), [ids[0], ids[2]]);
        assert!(before.linked(CueId::new()).is_empty());

        let mut show = before.clone();
        if let Some(Cue { kind: CueKind::Sound(s), pre_wait, .. }) = show.cue_mut(ids[1]) {
            s.volume_db = -9.0;
            *pre_wait = 2.0;
        }
        assert_eq!(show.sync_links(Some(&before)), [ids[0], ids[2]]);
        for id in ids {
            assert_eq!((volume_of(&show, id), show.cue(id).unwrap().pre_wait), (-9.0, 2.0));
        }
        assert_eq!(show.cue(ids[0]).unwrap().title, "-3", "the title belongs to the instance");
        assert!(show.sync_links(Some(&show.clone())).is_empty(), "consistent already");

        // spread_link copies from a given cue.
        if let Some(Cue { kind: CueKind::Sound(s), .. }) = show.cue_mut(ids[2]) {
            s.volume_db = 0.0;
        }
        show.spread_link(ids[2]);
        assert!(ids.iter().all(|id| volume_of(&show, *id) == 0.0));
    }

    #[test]
    fn links_that_cannot_hold_are_dropped() {
        let link = Some(LinkId::new());
        let a = Cue { link, ..sound(-3.0) };
        let b = Cue { link, ..sound(-6.0) };
        let other_type = Cue { link, ..wait() };
        let grouped = Cue { link, ..group(GroupMode::All, vec![]) };
        let alone = Cue { link: Some(LinkId::new()), ..sound(0.0) };
        let ids = [a.id, b.id, other_type.id, grouped.id, alone.id];
        let mut show = Show { cues: vec![a, b, other_type, grouped, alone], ..Show::default() };

        // After loading: the first cue is the source.
        assert_eq!(show.sync_links(None), [ids[1]]);
        assert_eq!(volume_of(&show, ids[1]), -3.0);
        let links: Vec<bool> = ids.iter().map(|id| show.cue(*id).unwrap().link.is_some()).collect();
        assert_eq!(links, [true, true, false, false, false]);
        assert!(show.sync_links(None).is_empty());
    }

    #[test]
    fn a_chord_is_the_same_key_whatever_its_label() {
        assert!(
            Chord::new("KeyY", "z").same(&Chord::new("KeyY", "y")),
            "the label does not make another key"
        );
        assert_ne!(Chord::new("KeyY", "z"), Chord::new("KeyY", "y"), "but a different value");
        assert!(!Chord::new("KeyY", "z").same(&Chord::new("KeyY", "z").shift()));
    }

    #[test]
    fn type_names_match_the_file() {
        let mut kinds = vec![
            CueKind::Sound(SoundCue::new("a.wav")),
            CueKind::Live(LiveCue::new("mic")),
            CueKind::Wait(WaitCue { duration: 1.0 }),
            CueKind::Osc(OscCue { device: None, messages: vec![] }),
            CueKind::Midi(MidiCue { messages: vec![] }),
            CueKind::Playlist(PlaylistCue::new(vec![])),
            CueKind::Group(GroupCue::default()),
            CueKind::GoTo(GoToCue::default()),
            CueKind::Scene(SceneCue {}),
        ];
        let controls = [
            ControlKind::StartStop,
            ControlKind::Pause,
            ControlKind::Volume,
            ControlKind::Pan,
            ControlKind::Rate,
            ControlKind::Position,
            ControlKind::ExitLoop,
            ControlKind::Reset,
            ControlKind::Stopwatch,
        ];
        for kind in controls {
            let cue = CueKind::control(kind, Targets::Previous(PreviousKeyword::Previous));
            assert_eq!(cue.control_kind(), Some(kind));
            assert!(cue.targets().is_some() || kind == ControlKind::Stopwatch, "{kind:?} has targets");
            kinds.push(cue);
        }
        for mut kind in kinds {
            let json = serde_json::to_value(Cue::new(kind.clone())).unwrap();
            assert_eq!(json["type"], kind.type_name());
            assert_eq!(kind.targets().is_some(), kind.targets_mut().is_some(), "{}", kind.type_name());
        }
        assert_eq!(CueKind::Scene(SceneCue {}).control_kind(), None);
    }

    #[test]
    fn repeat_counts_below_two_are_off() {
        let parse = |json: &str| serde_json::from_str::<Repeat>(json).map_err(|e| e.to_string());
        assert_eq!(parse("0"), Ok(Repeat::Off));
        assert_eq!(parse("1"), Ok(Repeat::Off));
        assert_eq!(parse("3"), Ok(Repeat::Times(3)));
        assert_eq!(parse(r#""forever""#), Ok(Repeat::Forever));
        assert!(parse(r#""sometimes""#).unwrap_err().contains("unknown repeat"));
    }

    #[test]
    fn a_duck_without_a_key_is_one_for_the_whole_run() {
        let others = |json: &str| serde_json::from_str::<OthersEffect>(json).unwrap();
        let always = others(r#"{ "effect": "duck" }"#);
        assert_eq!(always.key, None);
        assert!(!serde_json::to_string(&always).unwrap().contains("key"), "nor is one written");
        assert_eq!(others(r#"{ "effect": "duck", "key": {} }"#).key, Some(DuckKey::default()));
        let key = DuckKey { threshold_db: -25.0, low_cut: false, ..DuckKey::default() };
        let given = others(r#"{ "effect": "duck", "key": { "threshold_db": -25.0, "low_cut": false } }"#);
        assert_eq!(given.key, Some(key));
        assert_eq!(others(&serde_json::to_string(&given).unwrap()), given);
        assert_eq!(Exclusive { on: true, ..Exclusive::default() }.effect().key, None);
    }

    #[test]
    fn a_key_is_brought_into_its_ranges() {
        let wild = DuckKey {
            threshold_db: 6.0,
            hysteresis_db: -1.0,
            attack: 1e9,
            hold: f64::NAN,
            release: f64::NEG_INFINITY,
            low_cut: false,
        };
        let tame = DuckKey {
            threshold_db: 0.0,
            hysteresis_db: 0.0,
            attack: 60.0,
            hold: 0.8,
            release: 0.0,
            low_cut: false,
        };
        assert_eq!((wild.clamped(), DuckKey::default().clamped()), (tame, DuckKey::default()));
    }
}
