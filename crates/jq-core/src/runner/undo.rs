//! Taking back the last GO ([`super::Action::Oops`]). What it started ends; what it did to everything else is found by
//! comparing: before and after whatever the GO or its chain does ([`Runner::start_chain`]) all that a cue can change is
//! looked at ([`Moment`]), and what differs is kept as it was ([`Undo`]). So no kind of cue is known here, and a new one is
//! taken back like the others as long as it changes one of these.
//!
//! Values (levels, pans, speeds, sends, effects, the busses' too) fade back to where they were or were going; a fade-out
//! goes back up, with what was to follow; a cue moved elsewhere goes back to where it jumped from; loops hold again as
//! long as playback is in them; pauses are turned round, stopwatches go on as if nothing had been done. What the GO has
//! stopped, or faded out to the end, starts again where it stopped, as it was then ([`Gone`]), and comes up over the same
//! time. What has ended by itself or was sent cannot be taken back: a GO that did nothing else is left alone
//! ([`Oops::TooLate`]).
//!
//! No [`crate::mirror::Snapshot`] has it: a runner that follows another one notes all this itself, and one that only
//! joined after the GO comes to the same by the next reports.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use jq_engine::{Curve, Held, LoopRegion, PARAM_SMOOTHING, VoiceId};
use jq_show::{CueId, CueKind, EffectId, MediaPlace, PlaylistItem, RATE_MAX, RATE_MIN};

use super::active::{
    Active, Carry, Fading, GroupFollow, Next, OnExit, SpeedSet, Timer, TimerKind, find_voice, own_pan,
};
use super::active::{envelope_trim_db, own_gain};
use super::repair::{Can, file_there};
use super::snapshot::Again;
use super::start::level_gain;
use super::targets::JUMP_CROSSFADE;
use super::ways::Leaving;
use super::{Runner, Watch, frames_of, secs};
use crate::busses::send_gain;
use crate::effects;
use crate::effects::live::{Fade, LiveEffects};
use crate::mirror::{ToldVoice, ToldWay};
use crate::notice::{CueName, Notice};
use crate::order::{ListEdit, Order, Renumbering};

/// So near (seconds) to the end of a loop it is too late to hold it again; more for a voice with a stretcher, which
/// reads ahead of what is heard.
const NEAR_LOOP_END: f64 = 0.01;
const NEAR_LOOP_END_STRETCHED: f64 = 0.2;
/// So near (seconds) to its end a voice that has faded out has come to it by itself.
const NEAR_END: f64 = 0.02;

/// What an oops can do now.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Oops {
    /// Takes back this GO on this cue.
    TakesBack(u64, CueId),
    /// All the GO on this cue did is over for good.
    TooLate(CueId),
}

/// What the last GO on the list changed, each thing as it was before.
#[derive(Default)]
pub(super) struct Undo {
    pub(super) go: u64,
    /// The passes of its cue before it (see [`Runner::repeat_done`]).
    pub(super) repeat_done: u32,
    /// It did something, if only what cannot be taken back.
    pub(super) acted: bool,
    /// An oops has taken it back; another one only ends the fade of that.
    taken: bool,
    voices: Vec<WasVoice>,
    /// Cues that were paused, or played on.
    paused: Vec<(CueId, bool)>,
    busses: Vec<WasBus>,
    watches: Vec<(String, Watch)>,
    /// What was still to come and was called off, and when.
    timers: Vec<(Timer, Instant)>,
    groups: Vec<GroupFollow>,
    /// Wait cues it ended, and when.
    waits: Vec<(Waits, Instant)>,
    gone: Vec<Gone>,
    /// Playing orders of the playlists it ended.
    orders: Vec<(CueId, Order)>,
}

/// A voice the GO has ended.
struct Gone {
    /// What it was called in the engine.
    voice: VoiceId,
    cue: CueId,
    go: u64,
    at: Instant,
    /// As it was then; `None`: it was only the tail of its effects.
    told: Option<Box<ToldVoice>>,
    /// The file it played; none of a live cue.
    path: Option<PathBuf>,
    /// `None`: it was fading out already before the GO, and stays away.
    comes: Option<Comes>,
    /// It came to its own end while it faded out: the step of the playlist that would have followed, or nothing.
    over: Option<Option<(usize, Carry)>>,
}

/// A wait cue that runs.
#[derive(Clone, Copy)]
struct Waits {
    cue: CueId,
    go: u64,
    started: Instant,
    duration: Duration,
    paused_at: Option<Instant>,
}

/// What was to come after a voice.
#[derive(Clone)]
struct Comes {
    follow: Option<Next>,
    near_end: Option<(CueId, f64)>,
    on_exit: Vec<OnExit>,
}

/// What of a voice was changed, as it was before (`None`: it was not).
struct WasVoice {
    voice: VoiceId,
    cue: CueId,
    go: u64,
    level: Option<Option<f64>>,
    /// The pan that was set, or how far it was from the cue's own.
    pan: Option<(Option<f64>, Option<f64>)>,
    /// The same of the rate, with the transposition.
    speed: Option<(SpeedSet, Option<f64>)>,
    /// By bus; with the live level, or without for the cue's own.
    sends: Vec<(String, Option<f64>)>,
    effects: Option<(LiveEffects, Vec<EffectId>)>,
    /// It was not on its way to a stop.
    comes: Option<Comes>,
    /// The frame it jumped from.
    place: Option<usize>,
    /// The loops it was told to leave by then, and whether a counted one was.
    exits: Option<(usize, bool)>,
    /// It takes the place of a later run of its cue: its values go back at once.
    at_once: bool,
}

struct WasBus {
    bus: String,
    /// The live level over the saved one.
    level: Option<(Option<f64>, f64)>,
    effects: Option<(LiveEffects, Vec<EffectId>)>,
}

/// All that a cue can change, at one moment.
pub(super) struct Moment {
    voices: Vec<SeenVoice>,
    paused: Vec<(CueId, bool)>,
    /// With the live and the saved level.
    busses: Vec<(String, Option<f64>, f64, LiveEffects)>,
    watches: Vec<(String, Watch)>,
    timers: Vec<Timer>,
    groups: Vec<GroupFollow>,
    waits: Vec<Waits>,
    orders: Vec<(CueId, Order)>,
}

struct SeenVoice {
    told: Option<Box<ToldVoice>>,
    path: Option<PathBuf>,
    voice: VoiceId,
    cue: CueId,
    go: u64,
    stopping: bool,
    cut_off: bool,
    carry: Carry,
    /// Moves that were ended, whose values only the engine knows as yet.
    frozen: Vec<Held>,
    /// The same of sends, by bus.
    ends: Vec<String>,
    frame: usize,
    /// `frame`, but reckoned on to this moment.
    at: usize,
    exits: (usize, bool),
    comes: Comes,
}

fn same_timer(one: &Timer, other: &Timer) -> bool {
    (one.cue, one.owner, one.go, &one.kind) == (other.cue, other.owner, other.go, &other.kind)
}

fn same_group(one: &GroupFollow, other: &GroupFollow) -> bool {
    (one.group, one.next.cue, one.go) == (other.group, other.next.cue, other.go)
}

/// Keeps what was noted first: it was so before anything was done.
fn keep_first<T>(kept: &mut Option<T>, new: Option<T>) {
    if kept.is_none() {
        *kept = new;
    }
}

fn keep_first_effects(
    kept: &mut Option<(LiveEffects, Vec<EffectId>)>,
    new: Option<(LiveEffects, Vec<EffectId>)>,
) {
    match (kept, new) {
        (Some((_, touched)), Some((_, more))) => {
            let more: Vec<_> = more.into_iter().filter(|id| !touched.contains(id)).collect();
            touched.extend(more);
        }
        (kept, new) => keep_first(kept, new),
    }
}

impl WasVoice {
    /// What `now` has otherwise than `was`; `None`: nothing.
    fn between(was: SeenVoice, now: &SeenVoice, chain: &[jq_show::Effect]) -> Option<Self> {
        let ended = |ramp: Held| now.frozen.contains(&ramp) && !was.frozen.contains(&ramp);
        let (before, after) = (&was.carry, &now.carry);
        let level = (before.level != after.level || ended(Held::Gain)).then_some(before.level);
        let pan = ((before.pan, before.pan_by) != (after.pan, after.pan_by) || ended(Held::Pan))
            .then_some((before.pan, before.pan_by));
        let speed = ((before.speed, before.rate_by) != (after.speed, after.rate_by) || ended(Held::Speed))
            .then_some((before.speed, before.rate_by));
        let live = |carry: &Carry, bus: &str| {
            carry.kept.sends.iter().find(|live| live.own.bus == bus).map(|live| live.level_db)
        };
        let all = before.kept.sends.iter().chain(&after.kept.sends).map(|live| &live.own.bus);
        let mut sends: Vec<(String, Option<f64>)> = Vec::new();
        for bus in all.chain(&now.ends) {
            let differs =
                live(before, bus) != live(after, bus) || (now.ends.contains(bus) && !was.ends.contains(bus));
            if differs && !sends.iter().any(|(of, _)| of == bus) {
                sends.push((bus.clone(), live(before, bus)));
            }
        }
        let effects = changed_effects(&before.kept.effects, &after.kept.effects, chain);
        let comes = (now.stopping && !was.stopping).then_some(was.comes);
        let place = (was.frame != now.frame).then_some(was.at);
        let exits = (was.exits != now.exits).then_some(was.exits);
        let same = level.is_none()
            && pan.is_none()
            && speed.is_none()
            && sends.is_empty()
            && effects.is_none()
            && comes.is_none()
            && place.is_none()
            && exits.is_none();
        let (voice, cue, go) = (was.voice, was.cue, was.go);
        (!same).then_some(Self {
            voice,
            cue,
            go,
            level,
            pan,
            speed,
            sends,
            effects,
            comes,
            place,
            exits,
            at_once: false,
        })
    }

    fn then(&mut self, later: Self) {
        keep_first(&mut self.level, later.level);
        keep_first(&mut self.pan, later.pan);
        keep_first(&mut self.speed, later.speed);
        for (bus, level) in later.sends {
            if !self.sends.iter().any(|(of, _)| *of == bus) {
                self.sends.push((bus, level));
            }
        }
        keep_first_effects(&mut self.effects, later.effects);
        keep_first(&mut self.comes, later.comes);
        keep_first(&mut self.place, later.place);
        keep_first(&mut self.exits, later.exits);
    }

    fn has_values(&self) -> bool {
        self.level.is_some()
            || self.pan.is_some()
            || self.speed.is_some()
            || !self.sends.is_empty()
            || self.effects.is_some()
    }
}

fn changed_effects(
    was: &LiveEffects,
    now: &LiveEffects,
    chain: &[jq_show::Effect],
) -> Option<(LiveEffects, Vec<EffectId>)> {
    if was == now {
        return None;
    }
    let touched = was.unlike(now, chain);
    (!touched.is_empty()).then(|| (was.clone(), touched))
}

impl Undo {
    fn of(go: u64) -> Self {
        Self { go, ..Self::default() }
    }

    /// Everything was called off (STOP ALL, FADE ALL, a panic): an oops brings none of it back.
    pub(super) fn call_off(&mut self) {
        self.voices.iter_mut().for_each(|was| was.comes = None);
        self.timers.clear();
        self.groups.clear();
        self.waits.clear();
        self.gone.clear();
        self.orders.clear();
    }

    /// The list of playlist `cue` was edited, its items now being `now`.
    pub(super) fn renumber(&mut self, cue: CueId, edit: &ListEdit, now: &[PlaylistItem], media: &MediaPlace) {
        let mut order = self.orders.iter_mut().find(|(of, _)| *of == cue).map(|(_, order)| order);
        let was = order.as_deref().cloned();
        if let Some(order) = &mut order {
            order.follow(edit, usize::MAX);
        }
        let steps = Renumbering { edit, was: was.as_ref(), now: order.as_deref() };
        for (timer, _) in self.timers.iter_mut().filter(|(timer, _)| timer.cue == cue) {
            timer.renumber(&steps);
        }
        for gone in self.gone.iter_mut().filter(|gone| gone.cue == cue) {
            if let Some(told) = &mut gone.told {
                told.renumber(&steps, |file| {
                    now.get(file).map(|item| media.resolve(&item.file)) == gone.path && gone.path.is_some()
                });
            }
            if let Some(Some((step, _))) = &mut gone.over {
                *step = steps.next(*step);
            }
        }
    }

    /// The playlists it would bring back.
    pub(super) fn lists(&self) -> impl Iterator<Item = CueId> {
        let timers = self.timers.iter().map(|(timer, _)| timer).filter(|timer| timer.is_of_item());
        timers.map(|timer| timer.cue).chain(self.gone.iter().map(|gone| gone.cue))
    }

    fn keep_order(&mut self, cue: CueId, order: &Order) {
        if !self.orders.iter().any(|(of, _)| *of == cue) {
            self.orders.push((cue, order.clone()));
        }
    }
}

impl Runner {
    /// The notes on the last GO on the list, if `go` is that and what is done now is really done.
    pub(super) fn undo_of(&mut self, go: u64) -> Option<&mut Undo> {
        if self.forward.is_some() || self.last_list_go.is_none_or(|(last, _)| last != go) {
            return None;
        }
        if self.undo.go != go {
            self.undo = Undo::of(go);
        }
        Some(&mut self.undo)
    }

    /// The GO `go` did something that cannot be taken back.
    pub(super) fn done_for_good(&mut self, go: u64) {
        if let Some(undo) = self.undo_of(go) {
            undo.acted = true;
        }
    }

    pub(super) fn moment(&self) -> Moment {
        let now = self.now;
        let rate = f64::from(self.engine.config().sample_rate);
        let voices = self.active.iter().chain(&self.tails).map(|a| SeenVoice {
            told: (!a.rings && !a.is_cut_off()).then(|| Box::new(self.told_voice(a, now))),
            path: self.path_of(a),
            voice: a.voice,
            cue: a.cue,
            go: a.go,
            stopping: a.stopping,
            cut_off: a.is_cut_off(),
            carry: a.carry(now),
            frozen: a.frozen.clone(),
            ends: (a.busses.iter())
                .filter(|send| self.slots.slot_of(&send.bus).is_some_and(|slot| a.send_ends(slot)))
                .map(|send| send.bus.clone())
                .collect(),
            frame: a.frame,
            at: frames_of(self.spot(a, now).secs, rate),
            exits: (a.exits, a.cut_short),
            comes: Comes { follow: a.follow, near_end: a.near_end, on_exit: a.on_exit.clone() },
        });
        let busses = self.show.busses.iter().map(|bus| {
            let effects = self.faders.effects(&bus.id).map(|live| live.carried(now)).unwrap_or_default();
            (bus.id.clone(), self.faders.get(&bus.id).over().level_db, bus.level_db, effects)
        });
        Moment {
            voices: voices.collect(),
            paused: self.pauses(),
            busses: busses.collect(),
            watches: self.stopwatches.iter().map(|(id, watch)| (id.clone(), *watch)).collect(),
            timers: self.timers.clone(),
            groups: self.group_follows.clone(),
            waits: self.waits().collect(),
            orders: self.orders.iter().map(|(cue, order)| (*cue, order.clone())).collect(),
        }
    }

    fn waits(&self) -> impl Iterator<Item = Waits> {
        let waits =
            self.fading.iter().filter(|f| f.moves.is_empty() && f.bus.is_none() && f.chains.is_empty());
        waits.map(|f| Waits {
            cue: f.cue,
            go: f.go,
            started: f.started,
            duration: f.duration,
            paused_at: f.paused_at,
        })
    }

    /// The file a voice plays, if it still is in the show.
    fn path_of(&self, a: &Active) -> Option<PathBuf> {
        let file = match &self.show.cue(a.cue)?.kind {
            CueKind::Sound(sound) => &sound.file,
            CueKind::Playlist(list) => &list.items.get(a.item.filter(|item| !item.removed)?.file)?.file,
            _ => return None,
        };
        Some(self.media.resolve(file))
    }

    /// What was to come after a voice that the last GO is fading out.
    fn undone_comes(&self, voice: VoiceId) -> Option<Comes> {
        self.undo.voices.iter().find(|was| was.voice == voice)?.comes.clone()
    }

    /// What `self.active[i]` plays is over: if the last GO has faded it out, that is noted as it is now.
    pub(super) fn note_faded_out(&mut self, i: usize, now: Instant) {
        let a = &self.active[i];
        let comes = self.undone_comes(a.voice);
        let Some(comes) = comes.filter(|_| a.stopping && !a.is_cut_off() && self.forward.is_none()) else {
            return;
        };
        let mut told = self.told_voice(a, now);
        let rate = f64::from(self.engine.config().sample_rate);
        let loops_on = a.again(told.at.pass, a.exits, a.cut_short) != Again::Times(0);
        let over = told.at.gap.is_none() && !loops_on && told.at.secs >= a.end_frame as f64 / rate - NEAR_END;
        let next = a.item.filter(|_| a.continued).map(|item| (item.next(), a.carry(now)));
        told.next.near_end = comes.near_end;
        let gone = Gone {
            voice: a.voice,
            cue: a.cue,
            go: a.go,
            at: now,
            told: Some(Box::new(told)),
            path: self.path_of(a),
            comes: Some(comes),
            over: over.then_some(next),
        };
        if let Some(order) = self.orders.get(&gone.cue) {
            self.undo.keep_order(gone.cue, order);
        }
        self.undo.gone.push(gone);
    }

    /// Files (with the cue, the item and the frame) that an oops would play on.
    pub(super) fn files_to_resume(&self) -> impl Iterator<Item = (PathBuf, CueId, usize, usize)> {
        self.undo.gone.iter().filter_map(|gone| {
            let (told, path) = (gone.told.as_ref()?, gone.path.clone()?);
            let item = told.item.map_or(0, |item| item.file);
            Some((path, gone.cue, item, self.frame_at(told.at.secs.max(0.0))))
        })
    }

    /// The cues that run by themselves, and whether each is paused.
    fn pauses(&self) -> Vec<(CueId, bool)> {
        let mut pauses: Vec<(CueId, bool)> = Vec::new();
        let voices = self.active.iter().map(|a| (a.cue, a.paused_at.is_some()));
        let timers = self.timers.iter().map(|t| (t.owner, t.paused.is_some()));
        let fades = self.fading.iter().map(|f| (f.cue, f.paused_at.is_some()));
        for (cue, paused) in voices.chain(timers).chain(fades) {
            match pauses.iter_mut().find(|(of, _)| *of == cue) {
                Some((_, all)) => *all &= paused,
                None => pauses.push((cue, paused)),
            }
        }
        pauses
    }

    /// Notes what the GO `go` has changed since `before`.
    pub(super) fn note_undo(&mut self, go: u64, before: Moment) {
        let after = self.moment();
        let mut changed = Undo::of(go);
        changed.acted = after
            .voices
            .iter()
            .any(|now| now.go == go && !before.voices.iter().any(|was| was.voice == now.voice));
        for was in before.voices.into_iter().filter(|was| was.go != go) {
            let now = after.voices.iter().find(|now| now.voice == was.voice);
            if !was.cut_off && now.is_none_or(|now| now.cut_off) {
                changed.gone.push(Gone {
                    voice: was.voice,
                    cue: was.cue,
                    go: was.go,
                    at: self.now,
                    told: was.told,
                    path: was.path,
                    comes: if was.stopping { self.undone_comes(was.voice) } else { Some(was.comes) },
                    over: None,
                });
                changed.acted = true;
                continue;
            }
            let Some(now) = now else { continue };
            let a = self.active.iter().chain(&self.tails).find(|a| a.voice == was.voice);
            changed.voices.extend(WasVoice::between(was, now, a.map_or(&[], |a| &a.chain)));
        }
        for (cue, was) in before.paused {
            if after.paused.iter().any(|(of, now)| *of == cue && *now != was) {
                changed.paused.push((cue, was));
            }
        }
        for (bus, live, saved, effects) in before.busses {
            let Some((_, live_now, _, effects_now)) = after.busses.iter().find(|(of, ..)| *of == bus) else {
                continue;
            };
            let chain = self.show.bus(&bus).map_or(&[][..], |bus| &bus.effects);
            let effects = changed_effects(&effects, effects_now, chain);
            let level = (live != *live_now).then_some((live, saved));
            if level.is_some() || effects.is_some() {
                changed.busses.push(WasBus { bus, level, effects });
            }
        }
        for (id, now) in after.watches {
            let was =
                before.watches.iter().find(|(of, _)| *of == id).map(|(_, was)| *was).unwrap_or_default();
            if (was.since, was.total) != (now.since, now.total) {
                changed.watches.push((id, was));
            }
        }
        let gone = |timer: &Timer| timer.go != go && !after.timers.iter().any(|now| same_timer(now, timer));
        let at = self.now;
        changed.timers = before.timers.into_iter().filter(gone).map(|timer| (timer, at)).collect();
        let running: Vec<Waits> = self.waits().collect();
        let gone = |wait: &Waits| {
            wait.go != go && !running.iter().any(|now| (now.cue, now.go) == (wait.cue, wait.go))
        };
        // (One whose time was over has not been ended.)
        let ran = |wait: &Waits| wait.paused_at.is_some() || wait.started + wait.duration > at;
        changed.waits =
            before.waits.into_iter().filter(|wait| gone(wait) && ran(wait)).map(|wait| (wait, at)).collect();
        for (cue, order) in &before.orders {
            let waits = |(timer, _): &(Timer, Instant)| {
                timer.cue == *cue && matches!(timer.kind, TimerKind::Item { .. })
            };
            if changed.gone.iter().any(|gone| gone.cue == *cue) || changed.timers.iter().any(waits) {
                changed.keep_order(*cue, order);
            }
        }
        let gone =
            |group: &GroupFollow| group.go != go && !after.groups.iter().any(|now| same_group(now, group));
        changed.groups = before.groups.into_iter().filter(gone).collect();
        changed.acted |= !(changed.voices.is_empty()
            && changed.paused.is_empty()
            && changed.busses.is_empty()
            && changed.watches.is_empty()
            && changed.timers.is_empty()
            && changed.waits.is_empty()
            && changed.groups.is_empty());

        let Some(undo) = self.undo_of(go) else { return };
        undo.acted |= changed.acted;
        for was in changed.voices {
            match undo.voices.iter_mut().find(|known| known.voice == was.voice) {
                Some(known) => known.then(was),
                None => undo.voices.push(was),
            }
        }
        for was in changed.busses {
            match undo.busses.iter_mut().find(|known| known.bus == was.bus) {
                Some(known) => {
                    keep_first(&mut known.level, was.level);
                    keep_first_effects(&mut known.effects, was.effects);
                }
                None => undo.busses.push(was),
            }
        }
        for was in changed.paused {
            if !undo.paused.iter().any(|(cue, _)| *cue == was.0) {
                undo.paused.push(was);
            }
        }
        for was in changed.watches {
            if !undo.watches.iter().any(|(id, _)| *id == was.0) {
                undo.watches.push(was);
            }
        }
        undo.timers.extend(changed.timers);
        undo.groups.extend(changed.groups);
        undo.waits.extend(changed.waits);
        for (cue, order) in &changed.orders {
            undo.keep_order(*cue, order);
        }
        undo.gone.extend(changed.gone);
    }

    /// What an oops does now; `None`: there is no GO, or it was taken back already.
    pub(super) fn oops(&self, now: Instant) -> Option<Oops> {
        let (go, cue) = self.last_list_go?;
        let undo = Some(&self.undo).filter(|undo| undo.go == go);
        let taken = undo.is_some_and(|undo| undo.taken);
        let fades = self.oops_until.is_some_and(|(of, until)| of == go && now < until);
        let takes = self.has_running(go)
            || match undo {
                Some(_) if taken => fades,
                Some(undo) => !undo.acted || self.is_undoable(undo, now),
                None => true,
            };
        match (takes, taken) {
            (true, _) => Some(Oops::TakesBack(go, cue)),
            (false, true) => None,
            (false, false) => Some(Oops::TooLate(cue)),
        }
    }

    /// Something of the GO `go` runs, rings on, waits or is to follow.
    fn has_running(&self, go: u64) -> bool {
        self.active.iter().chain(&self.tails).any(|a| a.go == go && !a.is_cut_off())
            || self.active.iter().any(|a| a.on_exit.iter().any(|exit| exit.go == go))
            || self.timers.iter().any(|t| t.go == go)
            || self.fading.iter().any(|f| f.go == go)
            || self.group_follows.iter().any(|f| f.go == go)
    }

    /// The voice itself, or what plays of its cue by now (the next item of a playlist).
    fn heir(&self, was: &WasVoice) -> Option<&Active> {
        let mut all = self.active.iter().chain(&self.tails).filter(|a| !a.is_cut_off());
        all.clone()
            .find(|a| a.voice == was.voice)
            .or_else(|| all.rfind(|a| (a.cue, a.go) == (was.cue, was.go)))
    }

    fn is_undoable(&self, undo: &Undo, now: Instant) -> bool {
        let of_voice = |was: &WasVoice| {
            let Some(a) = self.heir(was) else { return false };
            let itself = a.voice == was.voice;
            (was.has_values() && !a.stopping)
                || (itself && a.stopping && was.comes.is_some())
                || (itself && was.place.is_some())
                || (itself && was.exits.is_some_and(|exits| self.loops_to_hold(a, exits, now).is_some()))
        };
        undo.voices.iter().any(of_voice)
            || undo.busses.iter().any(|was| self.show.bus(&was.bus).is_some())
            || undo.watches.iter().any(|(id, _)| self.show.stopwatch(id).is_some())
            || self.pauses().iter().any(|(cue, now)| undo.paused.contains(&(*cue, !now)))
            || undo.gone.iter().any(|gone| self.can_resume(gone))
            || undo.timers.iter().any(|(timer, at)| self.comes_again(undo, timer, *at, now).is_some())
            || undo.waits.iter().any(|(wait, _)| self.show.cue(wait.cue).is_some())
    }

    /// What it played can go on: the cue is there, still has that file, and has not been started by hand since.
    fn can_resume(&self, gone: &Gone) -> bool {
        let Some(told) = gone.told.as_ref().filter(|_| gone.comes.is_some()) else { return false };
        let undone = self.last_list_go.map(|(go, _)| go);
        let again = |a: &Active| a.cue == gone.cue && !a.stopping && a.go != gone.go && Some(a.go) != undone;
        if self.active.iter().any(again) {
            return false;
        }
        let Some(cue) = self.show.cue(gone.cue) else { return false };
        match &gone.over {
            Some(None) => return false,
            Some(Some((step, _))) => {
                return matches!(&cue.kind, CueKind::Playlist(list) if *step < list.items.len() || list.looping);
            }
            None => {}
        }
        let path = file_there(cue, told).map(|file| self.media.resolve(file));
        path == gone.path && !matches!(self.can_start(told), Can::Never)
    }

    /// How long what belongs to `owner` has stood, called off at `at`: since its last voice ended, or not at all while one
    /// still fades out.
    fn stood(&self, undo: &Undo, owner: CueId, at: Instant, now: Instant) -> Duration {
        let tree = self.with_descendants(owner);
        let ended = undo.gone.iter().filter(|gone| tree.contains(&gone.cue)).map(|gone| gone.at).max();
        let fades = |was: &WasVoice| {
            tree.contains(&was.cue) && was.comes.is_some() && self.active.iter().any(|a| a.voice == was.voice)
        };
        match ended {
            None if undo.voices.iter().any(fades) => Duration::ZERO,
            ended => now.saturating_duration_since(ended.unwrap_or(at)),
        }
    }

    /// `timer`, called off at `at`, as it goes on now; `None`: its time was over, or the cue it was to follow is gone for
    /// good.
    fn comes_again(&self, undo: &Undo, timer: &Timer, at: Instant, now: Instant) -> Option<Timer> {
        let owner = self.with_descendants(timer.owner);
        let ended = timer.kind == TimerKind::Follow
            && undo.gone.iter().any(|gone| owner.contains(&gone.cue) && !self.can_resume(gone))
            && !self.is_running(timer.owner);
        let due = timer.at + self.stood(undo, timer.owner, at, now);
        let comes = self.show.cue(timer.cue).is_some()
            && (timer.paused.is_some() || due > now)
            && !ended
            && !self.timers.iter().any(|other| same_timer(other, timer));
        comes.then(|| Timer { at: due, ..timer.clone() })
    }

    /// Starts what the GO has ended, silent as yet, where it stopped; then it is one of the voices to be brought back.
    fn resume_gone(&mut self, undo: &mut Undo, now: Instant) {
        let mut done = Vec::new();
        for gone in std::mem::take(&mut undo.gone) {
            if done.contains(&gone.cue) || !self.can_resume(&gone) {
                continue;
            }
            let Some(mut told) = gone.told else { continue };
            if let Some(Some((step, carry))) = gone.over {
                self.next_item(gone.cue, step, carry, now, gone.go);
                continue;
            }
            done.push(gone.cue);
            // As a jump back: at its level at once.
            let at_once = self.make_room(gone.cue);
            told.gain = ToldWay::resting(0.0);
            (told.stopping, told.ends, told.excluded) = (false, false, false);
            // (It was about to begin.)
            told.begins = None;
            // (The time of day has gone on.)
            if let Some(clock) = told.timecode.as_mut().and_then(|timecode| timecode.clock.as_mut()) {
                clock.time += now.saturating_duration_since(gone.at).as_secs_f64();
                clock.address = None;
            }
            let Some(voice) = self.resume_voice(&told, now) else { continue };
            match undo.voices.iter_mut().find(|was| was.voice == gone.voice) {
                Some(was) => {
                    (was.voice, was.at_once) = (voice, at_once);
                    keep_first(&mut was.comes, gone.comes);
                }
                None => undo.voices.push(WasVoice {
                    voice,
                    cue: gone.cue,
                    go: gone.go,
                    level: None,
                    pan: None,
                    speed: None,
                    sends: Vec::new(),
                    effects: None,
                    comes: gone.comes,
                    place: None,
                    exits: None,
                    at_once,
                }),
            }
        }
    }

    /// An earlier run of `cue` goes on, or an earlier item of it: what has taken its place ends. Whether anything did.
    fn make_room(&mut self, cue: CueId) -> bool {
        self.timers.retain(|t| t.cue != cue || !matches!(t.kind, TimerKind::Item { .. }));
        let later = self.active.iter().filter(|a| a.cue == cue && !a.is_cut_off());
        let later: Vec<VoiceId> = later.map(|a| a.voice).collect();
        self.active.retain(|a| !later.contains(&a.voice));
        for voice in &later {
            self.send(|e| e.stop(*voice));
        }
        !later.is_empty()
    }

    /// From which of its loops on `a` can hold again, having been told to leave more than `was`; `None`: it has left them.
    fn loops_to_hold(&self, a: &Active, was: (usize, bool), now: Instant) -> Option<usize> {
        let rate = f64::from(self.engine.config().sample_rate);
        let speed = f64::from(a.rate_now).max(0.01);
        let near = if a.stretched { NEAR_LOOP_END_STRETCHED } else { NEAR_LOOP_END } * rate * speed;
        let at = self.spot(a, now).secs * rate + if a.paused_at.is_some() { 0.0 } else { near };
        let left = |region: &&LoopRegion| {
            // (The fade at the end is heard on the last pass only: the level would jump.)
            let fade = if region.end >= a.end_frame { a.fade_out * rate * speed } else { 0.0 };
            at >= region.end as f64 - fade
        };
        let passed = a.loops.iter().take_while(left).count();
        let from = was.0.max(passed);
        let again = from < a.exits || (a.cut_short && !was.1 && passed == 0);
        again.then_some(from)
    }

    /// Everything the last GO changed goes back over `fade`, or at once; again while that fades: only that ends at once.
    pub(super) fn undo_changes(&mut self, go: u64, fade: Option<f64>, now: Instant) {
        for a in &mut self.active {
            a.on_exit.retain(|exit| exit.go != go);
        }
        if self.undo.go != go {
            return;
        }
        let mut undo = std::mem::take(&mut self.undo);
        let first = !std::mem::replace(&mut undo.taken, true);
        if first || fade.is_none() {
            let time = secs(fade.unwrap_or(0.0));
            if first {
                self.undo_course(&mut undo, now);
            }
            self.undo_values(&undo, time);
        }
        self.undo = undo;
    }

    /// Takes back what is no value: pauses, stops, jumps, loop exits, and what was called off.
    fn undo_course(&mut self, undo: &mut Undo, now: Instant) {
        for (id, was) in &undo.watches {
            if self.show.stopwatch(id).is_some() {
                self.stopwatches.insert(id.clone(), *was);
            }
        }
        for &(cue, was) in &undo.paused {
            if self.pauses().contains(&(cue, !was)) {
                self.pause(Some(&[cue]), was, now);
            }
        }
        // (By what ended when, so before that plays again.)
        let timers: Vec<Timer> =
            undo.timers.iter().filter_map(|(timer, at)| self.comes_again(undo, timer, *at, now)).collect();
        for (wait, at) in &undo.waits {
            let stood = now.saturating_duration_since(*at);
            let runs = self.fading.iter().any(|f| (f.cue, f.go) == (wait.cue, wait.go));
            if self.show.cue(wait.cue).is_some() && !runs {
                self.fading.push(Fading {
                    cue: wait.cue,
                    started: wait.started + stood,
                    duration: wait.duration,
                    paused_at: wait.paused_at.map(|at| at + stood),
                    moves: Vec::new(),
                    bus: None,
                    chains: Vec::new(),
                    go: wait.go,
                });
            }
        }
        for (cue, order) in std::mem::take(&mut undo.orders) {
            self.orders.insert(cue, order);
        }
        let ended: Vec<CueId> = undo.gone.iter().map(|gone| gone.cue).collect();
        self.flush_busses();
        self.resume_gone(undo, now);
        let undo = &*undo;
        // What was ducking the others does so again.
        let mut resumed: Vec<CueId> = ended.into_iter().filter(|cue| self.is_running(*cue)).collect();
        for was in &undo.voices {
            let Some(comes) = &was.comes else { continue };
            let Some(a) = find_voice(&mut self.active, &mut self.tails, was.voice) else { continue };
            if a.is_cut_off() {
                continue;
            }
            if a.excluded {
                resumed.push(a.cue);
            }
            a.keep();
            if !a.rings {
                (a.follow, a.near_end, a.on_exit) = (comes.follow, comes.near_end, comes.on_exit.clone());
            }
        }
        if undo.voices.iter().any(|was| was.comes.is_some()) {
            // As after a GO: something plays on again, which a panic fades.
            self.panic_until = None;
        }
        for cue in resumed {
            self.resume_duck(cue);
        }
        self.timers.extend(timers);
        self.sync_ducks(crate::ducks::Way::SMOOTH);
        for group in &undo.groups {
            if self.is_running_inside(group.group)
                && !self.group_follows.iter().any(|other| same_group(other, group))
            {
                self.group_follows.push(GroupFollow { last: now, ..*group });
            }
        }
        self.undo_exits(undo, now);
        self.undo_jumps(undo, now);
    }

    fn undo_exits(&mut self, undo: &Undo, now: Instant) {
        for was in undo.voices.iter().filter(|was| was.place.is_none()) {
            let Some(exits) = was.exits else { continue };
            let Some(a) = self.active.iter().find(|a| a.voice == was.voice) else { continue };
            let Some(from) = self.loops_to_hold(a, exits, now) else { continue };
            if let Some(a) = self.active.iter_mut().find(|a| a.voice == was.voice) {
                (a.exits, a.cut_short) = (from.min(a.exits), exits.1);
                a.triggers_told = None;
            }
            self.ways.leave(was.voice, Leaving::default());
            self.send(|e| e.hold_loops(was.voice, from));
        }
    }

    /// Back to where they jumped from, with the loops they were told to leave there.
    fn undo_jumps(&mut self, undo: &Undo, now: Instant) {
        let crossfade = self.engine.frames(JUMP_CROSSFADE);
        if self.mirror.obeys() {
            // (Where the command comes from it is known how far they had come.)
            if let Some(places) = self.mirror.jump() {
                self.jump_as_told(&places, now, crossfade);
            }
        } else {
            let seeks: Vec<_> = (undo.voices.iter())
                .filter(|was| self.active.iter().any(|a| a.voice == was.voice && !a.is_cut_off()))
                .filter_map(|was| Some((was.voice, was.place?, None)))
                .collect();
            if !seeks.is_empty() {
                self.seek_voices(&seeks, now, crossfade);
            }
        }
        for was in undo.voices.iter().filter(|was| was.place.is_some()) {
            let Some((exits, cut_short)) = was.exits else { continue };
            let Some(a) = self.active.iter_mut().find(|a| a.voice == was.voice) else { continue };
            let more = exits.min(a.open_loops).saturating_sub(a.exits);
            a.exits += more;
            let cut = cut_short && a.counted_left();
            a.cut_short |= cut;
            for _ in 0..more + usize::from(cut) {
                self.send_exit(was.voice, jq_show::ExitLoop::default());
            }
        }
    }

    /// Moves all values back over `time`.
    fn undo_values(&mut self, undo: &Undo, time: Duration) {
        let time = time.max(PARAM_SMOOTHING);
        for was in &undo.voices {
            if let Some(voice) = self.heir(was).filter(|a| !a.stopping).map(|a| a.voice) {
                self.undo_voice(voice, was, if was.at_once { PARAM_SMOOTHING } else { time });
            }
        }
        let now = self.now;
        self.last_effect_move += 1;
        let fade = Fade { id: self.last_effect_move, time, curve: Curve::S };
        for was in &undo.busses {
            let Some(bus) = self.show.bus(&was.bus) else { continue };
            if let Some((live, saved)) = was.level {
                // (An edit of the level takes the place of a live one.)
                let live = live.filter(|_| saved == bus.level_db);
                let limits = self.show.level_limits.of_busses();
                let curve = super::curve_from(&jq_show::FadeCurve::default(), limits.min_db);
                self.faders.set_level(&was.bus, live, Some((time, curve)));
            }
            if let Some((effects, touched)) = &was.effects {
                let live = self.faders.effects_mut(&was.bus);
                let refused = live.return_to(effects, touched, &bus.effects, fade, now);
                if !refused.is_empty() {
                    let bus = bus.name.clone();
                    self.notices.push(Notice::BusEffectsNotAdded { bus, effects: refused });
                }
            }
        }
        self.sync_effects();
        self.flush_busses();
    }

    fn undo_voice(&mut self, voice: VoiceId, was: &WasVoice, time: Duration) {
        let limits = self.show.level_limits;
        let smooth = self.smooth();
        let now = self.now;
        // One that was fading out goes up again to where it was.
        if was.level.is_some() || was.comes.is_some() {
            let Some(a) = find_voice(&mut self.active, &mut self.tails, voice) else { return };
            if let Some(level) = was.level {
                a.level = level;
            }
            let gain = a.level.map_or_else(
                || own_gain(a),
                |db| level_gain(&limits, db, a.normalize_db, envelope_trim_db(a)),
            );
            self.take_over(voice, Held::Gain);
            self.send(|e| e.ramp(voice, gain, time, smooth, false));
        }
        if let Some((set, by)) = was.pan {
            let Some(a) = find_voice(&mut self.active, &mut self.tails, voice) else { return };
            a.pan_set = set.or(by.map(|by| (a.pan + by).clamp(-1.0, 1.0)));
            a.pan_offset = by.is_some();
            let pan = a.pan_set.unwrap_or_else(|| own_pan(&self.show, a)).clamp(-1.0, 1.0);
            self.take_over(voice, Held::Pan);
            self.send(|e| e.pan_to(voice, pan as f32, time, Curve::S));
        }
        if let Some((set, by)) = was.speed
            && let Some(a) = self.active.iter_mut().find(|a| a.voice == voice && a.plays_file())
        {
            let stepped = by.map(|by| (a.speed.rate + by).clamp(RATE_MIN, RATE_MAX));
            a.speed_set = SpeedSet { rate: set.rate.or(stepped), ..set };
            (a.rate_offset, a.speed_moved) = (by.is_some(), true);
            let (rate, pitch) = a.speed_set.over(a.speed).factors();
            self.take_over(voice, Held::Speed);
            let pitch = self.pitch_for(voice, rate as f32, pitch as f32);
            self.send(|e| e.speed_to(voice, rate as f32, pitch, time, Curve::S));
        }
        for (bus, level_db) in &was.sends {
            let Some(a) = find_voice(&mut self.active, &mut self.tails, voice) else { return };
            let Some(own) = a.busses.iter().find(|own| own.bus == *bus).cloned() else { continue };
            a.live_sends.retain(|live| live.own.bus != *bus);
            let gain = send_gain(level_db.unwrap_or(own.level_db));
            if let Some(level_db) = *level_db {
                a.set_live_send(crate::busses::LiveSend { own, level_db, gain });
            }
            if let Some(slot) = self.slots.slot_of(bus) {
                self.move_send(voice, slot, gain, time, smooth);
            }
        }
        if let Some((effects, touched)) = &was.effects {
            self.last_effect_move += 1;
            let id = self.last_effect_move;
            let Some(a) = find_voice(&mut self.active, &mut self.tails, voice) else { return };
            let time = if a.paused_at.is_some() { Duration::ZERO } else { time };
            let fade = Fade { id, time, curve: Curve::S };
            let refused = a.live_effects.return_to(effects, touched, &a.chain, fade, now);
            // Tried anew if there was no room for them.
            a.dry.retain(|dry| !touched.iter().any(|id| effects::id_of(*id) == *dry));
            if let Some(cue) = self.show.cue(was.cue).filter(|_| !refused.is_empty()) {
                self.notices
                    .push(Notice::EffectsNotAdded { cue: CueName::of(&self.show, cue), effects: refused });
            }
        }
    }
}
