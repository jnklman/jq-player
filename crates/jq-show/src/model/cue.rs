//! A [`Cue`]: what all types have in common, its type ([`CueKind`]) and what of it depends on the type.

use std::collections::{BTreeMap, HashMap};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::control::{
    ExitLoop, ExitLoopCue, GoToCue, PanCue, PauseAction, PauseCue, PositionCue, PositionTo, PreviousKeyword,
    RateCue, ResetCue, StartStopAction, StartStopCue, StopwatchAction, StopwatchCue, TargetMode, Targets,
    VolumeAction, VolumeCue, default_crossfade_ms,
};
use super::follow::{Follow, FollowKind, FollowWhen, Repeat};
use super::mark::CueStart;
use super::message::{MidiCue, OscCue};
use super::others::OthersEffect;
use super::sound::{PlaylistCue, SoundCue, default_rate};
use super::written::{default_plain_curve, omit_in_file};
use super::{CueId, LinkId};
use crate::curve::{FadeCurve, FadeShape};
use crate::effect::EffectCue;
use crate::input::LiveCue;
use crate::timecode::TimecodeCue;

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
    /// show's [`super::Show::exclusive`].
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub others: Option<OthersEffect>,
    /// What other cues do to the running ones when they start leaves this one alone, with everything in it: they
    /// neither fade it out nor duck it. What is aimed at it (stops, volume cues, FADE ALL) still reaches it.
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub ignore_others: bool,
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

    /// What the numbers of the cues in this group begin with: its own and a point, or nothing if it has none.
    pub fn number_prefix(&self) -> String {
        if self.number.is_empty() { String::new() } else { format!("{}.", self.number) }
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

    /// Whether `id` is this cue or one inside it.
    pub fn holds(&self, id: CueId) -> bool {
        self.id == id
            || matches!(&self.kind, CueKind::Group(group) if group.cues.iter().any(|cue| cue.holds(id)))
    }

    /// A copy with ids of its own ([`Cue::renew_ids`]) and without the hotkey and MIDI trigger, which would start it
    /// along with this one.
    pub fn copy(&self) -> Self {
        let mut copy = self.clone();
        copy.renew_ids();
        (copy.hotkey, copy.midi_trigger) = (None, None);
        copy
    }

    /// [`Cue::copy`] of several cues at once: what one of them refers to among the others is, in its copy, their copy;
    /// other references stay. `listed`: the copies go into the main list. Only its cues can be gone to and started by
    /// triggers, so elsewhere a go-to cue and a trigger keep leading to the original.
    pub fn copies<'a>(cues: impl IntoIterator<Item = &'a Cue>, listed: bool) -> Vec<Self> {
        let mut all = HashMap::new();
        let mut go_to = HashMap::new();
        let none = HashMap::new();
        let copies: Vec<(Self, HashMap<CueId, CueId>)> = cues
            .into_iter()
            .map(|cue| {
                let mut copy = cue.clone();
                (copy.hotkey, copy.midi_trigger) = (None, None);
                let mut own = HashMap::new();
                copy.assign_new_ids(&mut own);
                if listed {
                    go_to.insert(cue.id, copy.id);
                }
                all.extend(&own);
                (copy, own)
            })
            .collect();
        copies
            .into_iter()
            .map(|(mut copy, own)| {
                // Of a cue that was copied both with its group and by itself: the one in the same group.
                let mut map = all.clone();
                map.extend(own);
                copy.remap_references(&map, &go_to, if listed { &map } else { &none });
                copy
            })
            .collect()
    }

    /// The link that makes a copy of this cue an instance of it, once both have it; `None` if it cannot be linked.
    pub fn link_for_copy(&self) -> Option<LinkId> {
        self.can_link().then(|| self.link.unwrap_or_default())
    }

    /// Gives this cue and everything inside it new ids (for duplicates);
    /// references between them follow. Links are dropped: a copy is not
    /// an instance unless made one.
    pub fn renew_ids(&mut self) {
        let mut map = HashMap::new();
        self.assign_new_ids(&mut map);
        self.remap_references(&map, &map, &map);
    }

    /// [`Cue::renew_ids`] but for the references, which are to be changed by `map` (old to new) once all are known. The
    /// own cues of triggers get new ones as well.
    pub(crate) fn assign_new_ids(&mut self, map: &mut HashMap<CueId, CueId>) {
        let new = CueId::new();
        map.insert(self.id, new);
        self.id = new;
        self.link = None;
        if let CueKind::Group(g) = &mut self.kind {
            g.cues.iter_mut().for_each(|k| k.assign_new_ids(map));
        }
        if !self.is_group() {
            self.own_cues_mut().into_iter().for_each(|cue| cue.assign_new_ids(map));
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
            // (Those of a trigger's own cue are kept by `keep_triggers`.)
            if let (CueKind::Group(g), CueKind::Group(of)) = (&mut c.kind, &old.kind) {
                g.cues.iter_mut().zip(&of.cues).for_each(|(c, old)| take(c, old, map));
            }
        }
        let mut map = HashMap::new();
        take(self, old, &mut map);
        self.remap_references(&map, &map, &map);
    }

    /// References of this cue, everything inside it and the own cues of its triggers to the ids in `map`
    /// point at the ids they map to; go-to cues at those in `go_to`, triggers at those in `started`.
    pub(crate) fn remap_references(
        &mut self,
        map: &HashMap<CueId, CueId>,
        go_to: &HashMap<CueId, CueId>,
        started: &HashMap<CueId, CueId>,
    ) {
        if let FollowWhen::LoopExit { of: Some(of) } = &mut self.follow.when {
            *of = *map.get(of).unwrap_or(of);
        }
        if let Some(Targets::Cues(t)) = self.kind.targets_mut() {
            t.iter_mut().for_each(|id| *id = *map.get(id).unwrap_or(id));
        }
        match &mut self.kind {
            CueKind::GoTo(g) => g.target = g.target.map(|t| *go_to.get(&t).unwrap_or(&t)),
            CueKind::Sound(_) | CueKind::Playlist(_) => {
                for trigger in self.kind.triggers_mut() {
                    match &mut trigger.starts {
                        Some(CueStart::Link(id)) => *id = *started.get(id).unwrap_or(id),
                        Some(CueStart::Own(cue)) => cue.remap_references(map, go_to, started),
                        None => {}
                    }
                }
            }
            CueKind::Group(g) => g.cues.iter_mut().for_each(|c| c.remap_references(map, go_to, started)),
            _ => {}
        }
    }

    /// False if the cue may run until stopped: an endless loop or vamps, a
    /// repeating playlist, a live or timecode cue without a duration, a group
    /// with such a cue inside.
    pub fn ends_by_itself(&self) -> bool {
        match &self.kind {
            CueKind::Sound(s) => !s.loops_on(),
            CueKind::Playlist(p) => !p.looping,
            CueKind::Live(l) => l.length().is_some(),
            CueKind::Timecode(t) => t.length().is_some(),
            CueKind::Group(g) => g.cues.iter().all(Cue::ends_by_itself),
            _ => true,
        }
    }

    /// Groups cannot be linked: their cues have identities of their own;
    /// scene markers have nothing to share.
    pub fn can_link(&self) -> bool {
        !matches!(self.kind, CueKind::Group(_) | CueKind::Scene(_))
    }

    /// A group, which holds cues of its own.
    pub fn is_group(&self) -> bool {
        matches!(self.kind, CueKind::Group(_))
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

    /// Whether something in it can sound, which a control cue can act on: a sound, live or playlist cue, a group with
    /// one inside.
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

    /// Whether the engine plays something for it while it runs: it [sounds](Self::is_sounding) or sends timecode. Such
    /// a cue has a second trigger and begins on its exact frame.
    pub fn has_voice(&self) -> bool {
        self.is_sounding() || matches!(self.kind, CueKind::Timecode(_))
    }

    /// Whether starting it makes sound: it plays a file or an input, or one in it does.
    pub fn makes_sound(&self) -> bool {
        match &self.kind {
            CueKind::Live(_) => true,
            CueKind::Group(group) => group.cues.iter().any(Cue::makes_sound),
            _ => !self.media_files().is_empty(),
        }
    }

    /// What `follow.when` means for the cue: a point its type does not have ([`CueKind::follow_points`]), or one at a
    /// fade it has not set, is read as the nearest one it has, so a show edited by hand breaks no chain.
    pub fn effective_follow(&self) -> FollowWhen {
        let (at, points) = (self.follow.when, self.kind.follow_points());
        let there = match at {
            FollowWhen::AfterFadeIn => self.kind.fade_in() > 0.0,
            FollowWhen::BeforeFadeOut => self.kind.end_fade_secs() > 0.0,
            _ => true,
        };
        if there && points.contains(&FollowKind::of(at)) {
            return at;
        }
        // One without an end is over as soon as it fires.
        let ends = points.contains(&FollowKind::End);
        match at {
            FollowWhen::AfterFadeIn => FollowWhen::Start,
            FollowWhen::AfterEnd { secs } if !ends => FollowWhen::After { secs },
            _ if ends => FollowWhen::End,
            _ => FollowWhen::Start,
        }
    }

    /// The point an editor shows as chosen: the stored one, or how the cue's type reads it where it does not offer
    /// that (a new cue's "end", for one that is over as soon as it fires).
    pub fn shown_follow(&self) -> FollowWhen {
        let at = self.follow.when;
        if self.kind.follow_points().contains(&FollowKind::of(at)) { at } else { self.effective_follow() }
    }

    /// The sound cues in this one (itself if it is one) whose loop an exit-loop cue can leave.
    pub fn loop_cues(&self) -> Vec<&Cue> {
        match &self.kind {
            CueKind::Group(group) => group.cues.iter().flat_map(Cue::loop_cues).collect(),
            CueKind::Sound(sound) if sound.loops_on() => vec![self],
            _ => Vec::new(),
        }
    }

    /// Whether the playhead can stand on it: neither a scene marker nor disarmed.
    pub fn is_playable(&self) -> bool {
        !self.is_scene() && !self.disarmed
    }

    /// Takes the part of `from` that linked cues share. Number, title,
    /// script reference, notes, color, flag, being disarmed, hotkey, MIDI trigger, follow, repeat,
    /// second trigger (with its release), being kept loaded, the effect on others and ignoring theirs belong to
    /// the instance (its place in the list); the rest is shared, the own cues of triggers but for their ids.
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
            ignore_others: _,
            link: _,
            preset,
            kind,
        } = from;
        self.pre_wait = *pre_wait;
        self.preset.clone_from(preset);
        if self.own_cues().is_empty() && from.own_cues().is_empty() {
            self.kind.clone_from(kind);
        } else {
            let old = std::mem::replace(&mut self.kind, kind.clone());
            self.keep_own_ids(&old, from.id);
        }
    }

    /// True if it has the shared part of `other`, so [`Cue::copy_shared`] would change nothing.
    pub(crate) fn shares_with(&self, other: &Cue) -> bool {
        if self.pre_wait != other.pre_wait || self.preset != other.preset {
            return false;
        }
        if self.own_cues().is_empty() || other.own_cues().is_empty() {
            return self.kind == other.kind;
        }
        let mut shared = self.clone();
        shared.copy_shared(other);
        shared.kind == self.kind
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
            ignore_others: false,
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

/// Type-specific part of a cue; the `type` field selects the variant.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum CueKind {
    Sound(SoundCue),
    Live(LiveCue),
    Timecode(TimecodeCue),
    Volume(VolumeCue),
    ExitLoop(ExitLoopCue),
    StartStop(StartStopCue),
    Pause(PauseCue),
    Pan(PanCue),
    Rate(RateCue),
    Effect(EffectCue),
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
            CueKind::Timecode(_) => "timecode",
            CueKind::Volume(_) => "volume",
            CueKind::ExitLoop(_) => "exit_loop",
            CueKind::StartStop(_) => "start_stop",
            CueKind::Pause(_) => "pause",
            CueKind::Pan(_) => "pan",
            CueKind::Rate(_) => "rate",
            CueKind::Effect(_) => "effect",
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
            CueKind::Effect(c) => Some(&c.targets),
            CueKind::Position(c) => Some(&c.targets),
            CueKind::Reset(c) => Some(&c.targets),
            _ => None,
        }
    }

    /// Whether it acts on other cues or goes to one.
    pub fn has_targets(&self) -> bool {
        matches!(self, CueKind::GoTo(_)) || self.targets().is_some()
    }

    /// The kinds of point at which a cue like this can start the next one, in the order they are offered: the one list
    /// of them. [`Cue::effective_follow`] says what the others are read as.
    pub fn follow_points(&self) -> &'static [FollowKind] {
        use FollowKind::*;
        match self {
            CueKind::Live(live) if live.length().is_none() => {
                // Its end is not known before.
                &[Start, After, AfterFadeIn, End, AfterEnd]
            }
            CueKind::Sound(_) | CueKind::Live(_) => {
                &[Start, After, AfterFadeIn, BeforeFadeOut, BeforeEnd, End, AfterEnd]
            }
            CueKind::Playlist(_) => &[Start, After, AfterFadeIn, BeforeEnd, End, AfterEnd],
            CueKind::Timecode(timecode) if timecode.length().is_some() => {
                &[Start, After, BeforeEnd, End, AfterEnd]
            }
            CueKind::Group(_) | CueKind::Timecode(_) => &[Start, After, End, AfterEnd],
            CueKind::Wait(_)
            | CueKind::Volume(_)
            | CueKind::Pan(_)
            | CueKind::Rate(_)
            | CueKind::Effect(_)
            | CueKind::Reset(_) => &[Start, After, BeforeEnd, End, AfterEnd],
            CueKind::ExitLoop(_) => &[Start, After, LoopExit],
            // Over as soon as they fire.
            CueKind::StartStop(_)
            | CueKind::Pause(_)
            | CueKind::Position(_)
            | CueKind::Stopwatch(_)
            | CueKind::Osc(_)
            | CueKind::Midi(_)
            | CueKind::GoTo(_)
            | CueKind::Scene(_) => &[Start, After],
        }
    }

    /// Seconds of its fade-in; 0 without one.
    pub fn fade_in(&self) -> f64 {
        match self {
            CueKind::Sound(sound) => sound.fade_in,
            CueKind::Live(live) => live.fade_in,
            CueKind::Playlist(playlist) => playlist.fade_in,
            _ => 0.0,
        }
    }

    /// Seconds of the fade before its end; 0 without one.
    pub fn end_fade_secs(&self) -> f64 {
        match self {
            CueKind::Sound(sound) if sound.end_fade => sound.fade_out.max(0.0),
            CueKind::Live(live) => live.end_fade_secs(),
            _ => 0.0,
        }
    }

    pub fn targets_mut(&mut self) -> Option<&mut Targets> {
        match self {
            CueKind::Volume(c) => Some(&mut c.targets),
            CueKind::ExitLoop(c) => Some(&mut c.targets),
            CueKind::StartStop(c) => Some(&mut c.targets),
            CueKind::Pause(c) => Some(&mut c.targets),
            CueKind::Pan(c) => Some(&mut c.targets),
            CueKind::Rate(c) => Some(&mut c.targets),
            CueKind::Effect(c) => Some(&mut c.targets),
            CueKind::Position(c) => Some(&mut c.targets),
            CueKind::Reset(c) => Some(&mut c.targets),
            _ => None,
        }
    }

    /// Whether it changes its targets by a step from where they are, not to a value.
    pub(crate) fn is_step(&self) -> bool {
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
            ControlKind::Effect => CueKind::Effect(EffectCue::new(targets)),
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
            CueKind::Effect(_) => ControlKind::Effect,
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
    /// fader or the effects of a bus become what the type can change of it.
    pub fn convert(&self, kind: ControlKind) -> Option<CueKind> {
        self.control_kind()?;
        let targets = self.targets().cloned().unwrap_or(Targets::Previous(PreviousKeyword::Previous));
        let duration = match self {
            CueKind::Volume(v) => v.duration,
            CueKind::Pan(p) => Some(p.duration),
            CueKind::Rate(r) => Some(r.duration),
            CueKind::Effect(e) => Some(e.duration),
            CueKind::Reset(r) => Some(r.duration),
            _ => None,
        };
        let curve = match self {
            CueKind::Volume(v) => Some(v.curve.clone()),
            CueKind::Pan(PanCue { curve, .. })
            | CueKind::Rate(RateCue { curve, .. })
            | CueKind::Effect(EffectCue { curve, .. }) => Some(curve.clone()),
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
            | CueKind::Rate(RateCue { duration: d, curve: c, .. })
            | CueKind::Effect(EffectCue { duration: d, curve: c, .. }) => {
                *d = duration.unwrap_or(0.0);
                *c = match curve {
                    // Slow at a level says nothing here.
                    Some(curve) if curve.shape != FadeShape::SlowTop => curve.plain(),
                    _ => default_plain_curve(),
                };
            }
            CueKind::Reset(r) => r.duration = duration.unwrap_or(0.0),
            CueKind::StartStop(s) => s.set_action(StartStopAction::Start),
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

    /// Replaces the fader or the effects of a bus as target by what the cue can change of that bus: a volume cue its
    /// fader, to a level or by a step ([`VolumeCue::fades_bus`]), an effect cue its effects, any other the cues on it.
    /// A volume cue that moves a fader, or that fades out, fades no sends ([`VolumeCue::settle_sends`]).
    pub(crate) fn settle_bus_fader(&mut self) {
        let mode = match self {
            CueKind::Volume(volume) if volume.action != VolumeAction::FadeOut => TargetMode::BusFader,
            CueKind::Effect(_) => TargetMode::BusEffects,
            _ => TargetMode::Bus,
        };
        if let Some(targets) = self.targets_mut() {
            targets.settle_bus(mode);
        }
        if let CueKind::Volume(volume) = self {
            volume.settle_sends();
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
    Effect,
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
            Self::Volume | Self::Pan | Self::Effect | Self::Reset | Self::Stopwatch => cue.is_sounding(),
        }
    }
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

/// `0xrrggbb` of a color, as cues and soundboard buttons have it (`#rrggbb`) or as it is typed (also `rrggbb` and
/// `#rgb`); `None` for anything else.
pub fn color_value(text: &str) -> Option<u32> {
    let text = text.trim();
    let digits = text.strip_prefix('#').unwrap_or(text);
    // `from_str_radix` would take a sign for a digit.
    if !digits.bytes().all(|digit| digit.is_ascii_hexdigit()) {
        return None;
    }
    let value = u32::from_str_radix(digits, 16).ok()?;
    match digits.len() {
        6 => Some(value),
        3 => {
            let spread = |shift: u32| ((value >> shift) & 0xf) * 0x11;
            Some((spread(8) << 16) | (spread(4) << 8) | spread(0))
        }
        _ => None,
    }
}
