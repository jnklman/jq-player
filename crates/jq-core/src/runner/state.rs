//! What runs, as the UI is told ([`State`]): positions, times left, what follows.

use std::collections::HashSet;
use std::time::Instant;

use jq_engine::gain_to_db;
use jq_show::{
    BusSend, CueId, CueKind, Effect, EffectId, EffectKind, EffectRef, EffectValue, PageId, Repeat,
    SILENCE_DB, Show,
};
use serde::Serialize;

use super::active::{Active, GroupFollow, Item, Timer, TimerKind};
use super::start::LOOP_CROSSFADE;
use super::timecode::TimecodeState;
use super::{Runner, secs};
use crate::effects::live::LiveEffects;
use crate::order::step_file;

/// Longest a reported position is carried on without a newer one (a stalled
/// device reports none), and how far it may be from the clock for the clock
/// to count (see [`Runner::position`]).
const POSITION_SLACK: f64 = 0.1;
/// A position this far (seconds) behind the expected one is a jump, not one
/// read late (see [`reported_at`]).
const READ_LATE: f64 = 0.04;

/// Snapshot for the UI, sent up to 20 times a second. Bars move on between two by their `progress_per_sec`.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct State {
    pub playhead: Option<CueId>,
    pub active: Vec<ActiveState>,
    /// Cues of which the tail of their effects rings on, whether or not they run again: [`crate::Action::StopCue`] ends it,
    /// [`crate::Action::FadeCue`] fades it out.
    pub tails: Vec<TailState>,
    /// Cues waiting for their pre-wait to elapse.
    pub waiting: Vec<WaitingState>,
    /// Fade cues whose fade, and wait cues whose wait, is still in progress.
    pub fading: Vec<FadingState>,
    /// Playlist cues in the gap between two items (nothing of them plays).
    pub gaps: Vec<GapState>,
    /// The cue playing on the preview output.
    pub preview: Option<PreviewState>,
    /// GOs dropped by the GO lockout so far; the UI flashes GO when it
    /// changes.
    pub go_rejected: u32,
    /// Something is paused (PAUSE ALL then offers to resume).
    pub any_paused: bool,
    /// GOs taken on the playhead cue so far, if it repeats.
    pub repeat: Option<RepeatState>,
    /// Cues waiting to start by a chain, the next one of each.
    pub following: Vec<FollowState>,
    /// The show's stopwatches, in its order.
    pub stopwatches: Vec<StopwatchState>,
    /// The soundboard's open page.
    pub page: Option<PageId>,
    /// The show's busses, in its order. Their meters come apart from the state ([`Runner::take_meters`]).
    pub busses: Vec<BusState>,
    /// The timecode that goes out ([`Runner::timecode`]).
    pub timecode: Option<TimecodeState>,
}

/// What rings on of a cue whose sound is over: the tails of its effects, all of them together.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct TailState {
    pub cue: CueId,
    /// What the cue's fades have brought its level to, dB.
    pub level_db: f32,
    pub paused: bool,
    /// Fading out to a stop: the seconds left.
    pub fading_out: Option<f64>,
}

/// A bus as it is mixed now.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct BusState {
    pub id: String,
    /// Where its fader is, dB, also during a fade; [`SILENCE_DB`] for silence. Whatever the mute.
    pub level_db: f64,
    pub muted: bool,
    /// That is not the saved level, or a fade is under way.
    pub differs: bool,
    /// Its effects, in their order.
    pub effects: Vec<EffectState>,
}

/// An effect of a bus or a running cue as it is heard now.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct EffectState {
    pub id: EffectId,
    /// It is off, or on its way there.
    pub off: bool,
    /// How much of it is heard, 0 … 1: between them while it is faded in or out, or where such a fade was ended.
    pub share: f64,
    /// It is not as saved, or on its way: switched live, or moved by an effect cue.
    pub differs: bool,
    /// The values that are not as saved, or on their way.
    pub values: Vec<EffectValueState>,
    /// An effect cue has added it, under this name; `id` is none of the show then.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub added: Option<EffectRef>,
    /// What it plays, but for `values`: of one that was added, and where something else is chosen in it than is saved
    /// (a band's shape).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<EffectKind>,
}

/// A value of an effect as it is now.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct EffectValueState {
    #[serde(flatten)]
    pub value: EffectValue,
    pub now: f64,
}

/// The effects of the chain `saved`, and those added to it, with what lies over them.
fn effect_states<'a>(
    saved: &[Effect],
    live: Option<&'a LiveEffects>,
    dry: impl Fn(EffectId) -> bool + 'a,
    now: Instant,
) -> impl Iterator<Item = EffectState> + 'a {
    let chain = live.map_or_else(|| saved.to_vec(), |live| live.base(saved));
    chain.into_iter().map(move |effect| effect_state(&effect, live, dry(effect.id), now))
}

/// `effect` with what lies over it. `dry`: there is no room for it.
fn effect_state(effect: &Effect, live: Option<&LiveEffects>, dry: bool, now: Instant) -> EffectState {
    let heard = live.and_then(|live| live.heard(effect.id, now));
    let off = live.and_then(|live| live.is_off(effect.id)).unwrap_or(effect.off);
    let added = live.and_then(|live| live.added(effect.id));
    let chosen = live.and_then(|live| live.chosen(effect));
    let differs = heard.is_some() || added.is_some() || chosen.is_some();
    let heard = heard.unwrap_or_default();
    let share = heard.share.unwrap_or(if off { 0.0 } else { 1.0 });
    EffectState {
        id: effect.id,
        off,
        share: if dry { 0.0 } else { share },
        differs,
        values: heard.values.into_iter().map(|(value, now)| EffectValueState { value, now }).collect(),
        added,
        kind: chosen.or_else(|| added.map(|_| effect.kind.clone())),
    }
}

/// In whole seconds, as shown: the state only changes (and goes out to the
/// windows and remote clients) once a second while a stopwatch runs.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct StopwatchState {
    pub id: String,
    /// Whole seconds it has run since it was last reset (rounded down).
    pub elapsed: i64,
    /// A countdown's time left in whole seconds, rounded up (0 for the
    /// second it runs out): its start time minus the time it has run;
    /// negative once it ran out (overtime). `None` for a stopwatch that
    /// counts up.
    pub remaining: Option<i64>,
    pub running: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub struct RepeatState {
    pub done: u32,
    /// `None` = until the playhead is moved on.
    pub count: Option<u32>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct FollowState {
    /// Starts once `after` reaches its point.
    pub cue: CueId,
    pub after: CueId,
    /// First cue of the chain (the one its GO started).
    pub root: CueId,
    /// `after` is paused, and the time left stands.
    pub paused: bool,
    /// Seconds; `None` while unknown (an open vamp, a loop exit).
    pub remaining: Option<f64>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct PreviewState {
    pub cue: CueId,
    /// `false` while the file is still being loaded.
    pub playing: bool,
    pub elapsed: f64,
    /// 0…1 within start–end (from the position played from to the cue's
    /// end for [`Runner::preview_at`]).
    pub progress: f32,
    /// What `progress` grows by per second; 0 while the file loads.
    pub progress_per_sec: f32,
    /// Seconds in cue time (the file's time without parts; the draft's
    /// for [`Runner::preview_draft`]).
    pub position: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ActiveState {
    pub cue: CueId,
    pub elapsed: f64,
    /// Until the fade-out under way or the cue's own end is over, whichever
    /// comes first; `None` for endless loops.
    pub remaining: Option<f64>,
    /// Position within the start–end range, 0…1; stands at 1 for a live cue without a duration.
    pub progress: f32,
    /// What `progress` grows by per second as it plays now; 0 while it stands.
    pub progress_per_sec: f32,
    /// Level as it plays now, dB; −∞ for silence (`null` in JSON).
    pub level_db: f32,
    /// Balance as it plays now (−1 … +1), also while a pan cue moves it.
    pub pan: f32,
    /// Rate as it plays now, percent (100 = original), also while a rate
    /// cue moves it.
    pub rate: f32,
    /// Transposition as it plays now, semitones.
    pub transpose: f32,
    pub looping: bool,
    /// Position in a playlist cue.
    pub item: Option<ItemState>,
    /// A playlist item another one follows, not fading out to it yet
    /// (unless paused): [`super::Action::NextItem`] goes on.
    pub has_next: bool,
    /// Pass through the loop or vamp playback is in.
    pub pass: Option<PassState>,
    /// In the silence between two passes of a loop with a gap.
    pub loop_gap: Option<LoopGapState>,
    pub paused: bool,
    /// Waits for its file's start to be read; plays once it is (at most
    /// `START_WAIT` later).
    pub loading: bool,
    /// A fade-out to a stop is under way (not the cue's own at its end).
    pub fading_out: Option<FadeOut>,
    /// It is a live cue: its `elapsed` time is all it has of a position, and `remaining` and `progress` only count if
    /// it has a duration.
    pub live: Option<LiveState>,
    /// It is a timecode cue, of which nothing is heard.
    pub silent: bool,
    /// The timecode it sends, or would if it were its turn.
    pub timecode: Option<TimecodeState>,
    /// Those of its effects that are not as saved ([`EffectState::differs`]).
    pub effects: Vec<EffectState>,
}

/// What a running live cue plays.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct LiveState {
    /// Nothing is heard of its input: it is missing, not assigned, has failed, is silent, or nothing comes from it. Not
    /// while it is being opened.
    pub dry: bool,
}

/// What ends with a fade-out to a stop.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FadeOut {
    /// The cue: a volume cue, its fade action, FADE ALL, panic, an exclusive
    /// cue.
    Stop,
    /// The playlist's item; the next one follows.
    NextItem,
}

impl Default for ActiveState {
    /// Silent, at the original rate.
    fn default() -> Self {
        Self {
            cue: CueId::default(),
            elapsed: 0.0,
            remaining: None,
            progress: 0.0,
            progress_per_sec: 0.0,
            level_db: f32::NEG_INFINITY,
            pan: 0.0,
            rate: 100.0,
            transpose: 0.0,
            looping: false,
            item: None,
            has_next: false,
            pass: None,
            loop_gap: None,
            paused: false,
            loading: false,
            fading_out: None,
            live: None,
            silent: false,
            timecode: None,
            effects: Vec::new(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub struct PassState {
    /// From 1.
    pub pass: u32,
    /// Passes in all; `None` = until left or stopped.
    pub count: Option<u32>,
    /// The vamp (from 1) for a cue with vamps; `None` for its loop.
    pub vamp: Option<usize>,
}

/// The silence after a pass of a loop, before the next pass.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub struct LoopGapState {
    /// Seconds (real time, at the rate of now) until the next pass starts.
    pub remaining: f64,
    /// How much of the silence is over, 0…1.
    pub progress: f32,
    /// What `progress` grows by per second; 0 while paused.
    pub progress_per_sec: f32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub struct ItemState {
    /// Position in the playing order (shuffled or not), 0-based.
    pub index: usize,
    /// The item's place in the list, 0-based (shuffled: not `index`).
    pub file: usize,
    pub count: usize,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct WaitingState {
    pub cue: CueId,
    pub remaining: f64,
    pub paused: bool,
    /// First cue of its chain (the cue itself when its GO started it).
    pub root: CueId,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct GapState {
    pub cue: CueId,
    /// Seconds until the next item starts.
    pub remaining: f64,
    /// The item that starts then.
    pub next: ItemState,
    pub paused: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct FadingState {
    pub cue: CueId,
    pub elapsed: f64,
    pub remaining: f64,
    /// 0…1.
    pub progress: f32,
    /// What `progress` grows by per second; 0 while paused.
    pub progress_per_sec: f32,
    pub paused: bool,
}

impl Runner {
    /// The show's busses as they are at `now`.
    fn bus_states(&self, now: Instant) -> Vec<BusState> {
        let limits = self.show.level_limits.of_busses();
        let state = |bus: &jq_show::Bus| {
            let fader = self.faders.get(&bus.id);
            let level = fader.level(bus.level_db, limits);
            let fade = self.slots.fade(&bus.id, &fader.last, now);
            BusState {
                id: bus.id.clone(),
                level_db: fade.map_or(level, |(gain, _)| f64::from(gain_to_db(gain)).max(SILENCE_DB)),
                muted: fader.muted,
                differs: fade.is_some() || level != limits.level(bus.level_db, 0.0).unwrap_or(SILENCE_DB),
                effects: effect_states(&bus.effects, self.faders.effects(&bus.id), |_| false, now).collect(),
            }
        };
        self.show.busses.iter().map(state).collect()
    }

    /// Seconds a voice has played (pauses left out).
    fn elapsed(&self, a: &Active, now: Instant) -> f64 {
        let until = a.runs_until(now);
        a.started.map_or(0.0, |s| until.saturating_duration_since(s).as_secs_f64())
    }

    /// The file frame a voice plays at `now`, and the frames it moves per
    /// second (0 while it stands). The engine reports positions some 30
    /// times a second and they are read a little late, so a bar drawn from
    /// them alone would stutter: a voice playing straight through follows
    /// the clock, as its times do; any other goes on from the last report.
    fn position(&self, a: &Active, now: Instant) -> (f64, f64) {
        let rate = self.engine.config().sample_rate as f64;
        let moves = a.started.is_some() && a.paused_at.is_none() && a.gap.is_none();
        let per_sec = if moves { rate * (a.rate_now as f64).max(0.01) } else { 0.0 };
        let reported = a.frame as f64 + carried_on(a.frame_at, now) * per_sec;
        if a.seeks.since.is_some() {
            return (a.frame as f64, 0.0);
        }
        let straight = a.started.is_some() && a.loops.is_empty() && !a.speed_moved;
        let clock = a.start_frame as f64 + self.elapsed(a, now) * rate * (a.rate_now as f64).max(0.01);
        // Apart after a gap in the sound (a slow disk, a lost device).
        let frame = match straight && (clock - reported).abs() < POSITION_SLACK * rate {
            true => clock,
            false => reported,
        };
        (frame, per_sec)
    }

    /// Seconds until a voice ends: by itself ([`Runner::remaining_in_file`])
    /// or with the fade-out to a stop under way.
    fn remaining(&self, a: &Active, now: Instant) -> Option<f64> {
        let in_file = self.remaining_in_file(a, now);
        match a.fade_left.map(|left| left.at(now).as_secs_f64()) {
            Some(fade) => Some(in_file.map_or(fade, |left| left.min(fade))),
            None => in_file,
        }
    }

    /// Seconds (real time, at the rate of now) until a voice ends by itself; `None`
    /// while a vamp or endless loop is open, and for a live cue without a duration. A counted loop counts all its
    /// passes, or up to the end of the one it is on once it was left early.
    fn remaining_in_file(&self, a: &Active, now: Instant) -> Option<f64> {
        let rate = self.engine.config().sample_rate as f64;
        let speed = (a.rate_now as f64).max(0.01);
        let range_frames = a.end_frame.saturating_sub(a.start_frame).max(1);
        let range = range_frames as f64 / rate / speed;
        // A pass and the gap before the next one (the loop over the range).
        let shift = a.loops.first().map_or(0, |l| l.shift(self.engine.frames(LOOP_CROSSFADE)));
        let period_frames = (range_frames as i64 + shift).max(1) as usize;
        let period = period_frames as f64 / rate / speed;
        let remaining = if a.exits < a.open_loops || a.is_endless() {
            None
        } else if a.open_loops > 0 {
            // Told to leave: the rest of the file from the current position.
            Some(a.end_frame.saturating_sub(a.frame) as f64 / rate / speed)
        } else if a.speed_moved || a.cut_short {
            // The rate changed on the way, or a counted loop was left early
            // (its passes no longer follow from the clock): from the
            // position, the passes still to come, at the rate of now.
            let left =
                a.end_frame.saturating_sub(a.frame) as f64 + a.passes_left() as f64 * period_frames as f64;
            Some(left / rate / speed - since_report(a, now))
        } else {
            match a.loop_mode {
                Repeat::Times(n) => Some(range + period * (n.max(1) - 1) as f64 - self.elapsed(a, now)),
                _ => Some(range - self.elapsed(a, now)),
            }
        };
        remaining.map(|r| r.max(0.0))
    }

    /// The cue GO `go` started first; `or` if it is no longer known.
    fn root(&self, go: u64, or: CueId) -> CueId {
        self.roots.iter().find(|(g, ..)| *g == go).map_or(or, |r| r.1)
    }

    /// The next cue of each running chain, with what it waits for.
    fn following(&self, now: Instant) -> Vec<FollowState> {
        let mut out: Vec<FollowState> = Vec::new();
        for t in self.timers.iter().filter(|t| t.kind == TimerKind::Follow) {
            out.push(FollowState {
                cue: t.cue,
                after: t.owner,
                root: self.root(t.go, t.owner),
                paused: t.paused.is_some(),
                remaining: Some(t.left(now)),
            });
        }
        for a in &self.active {
            let state = |cue: CueId, remaining: Option<f64>| FollowState {
                cue,
                after: a.cue,
                root: self.root(a.go, a.cue),
                paused: a.paused_at.is_some(),
                remaining,
            };
            if let Some(next) = a.follow {
                let wait = next.wait.as_secs_f64();
                out.push(state(next.cue, self.remaining(a, now).map(|r| r + wait)));
            }
            if let Some((next, lead)) = a.near_end {
                out.push(state(next, self.remaining(a, now).map(|r| (r - lead).max(0.0))));
            }
            out.extend(
                a.on_exit
                    .iter()
                    .map(|e| FollowState { root: self.root(e.go, e.exit), ..state(e.next, None) }),
            );
        }
        for &GroupFollow { group, next, go, .. } in &self.group_follows {
            // The group ends with the last of its voices.
            let inside = self.with_descendants(group);
            let voices: Vec<&Active> = self.active.iter().filter(|a| inside.contains(&a.cue)).collect();
            let remaining = voices
                .iter()
                .map(|a| self.remaining(a, now))
                .try_fold(0.0, |most: f64, r| Some(most.max(r?)));
            out.push(FollowState {
                cue: next.cue,
                after: group,
                root: self.root(go, group),
                paused: !voices.is_empty() && voices.iter().all(|a| a.paused_at.is_some()),
                remaining: remaining.map(|r| r + next.wait.as_secs_f64()),
            });
        }
        let mut seen = HashSet::new();
        out.retain(|f| seen.insert(f.cue));
        out
    }

    pub fn state(&self, now: Instant) -> State {
        let rate = self.engine.config().sample_rate as f64;
        let active = self
            .active
            .iter()
            .enumerate()
            .map(|(i, a)| {
                let elapsed = self.elapsed(a, now);
                let range = a.end_frame.saturating_sub(a.start_frame).max(1) as f64;
                let (progress, per_sec) = if a.is_endless() {
                    (1.0, 0.0)
                } else {
                    let (frame, per_sec) = self.position(a, now);
                    ((frame - a.start_frame as f64) / range, per_sec)
                };
                ActiveState {
                    cue: a.cue,
                    elapsed,
                    remaining: self.remaining(a, now),
                    progress: progress.clamp(0.0, 1.0) as f32,
                    progress_per_sec: (per_sec / range) as f32,
                    level_db: gain_to_db(a.gain),
                    pan: a.pan_now,
                    rate: a.rate_now * 100.0,
                    transpose: {
                        // The pitch beyond what the rate does to it.
                        let follows = !a.speed_set.over(a.speed).preserve_pitch;
                        let shift = if follows { a.pitch_now / a.rate_now.max(0.01) } else { a.pitch_now };
                        let semitones = 12.0 * shift.max(0.01).log2();
                        if semitones.abs() < 1e-3 { 0.0 } else { semitones }
                    },
                    looping: a.looping,
                    item: a.item.map(|item| item.state()),
                    has_next: a.item.is_some() && a.continues && (!a.stopping || a.paused_at.is_some()),
                    pass: a.pass.and_then(|p| {
                        let region = a.loops.get(p.index)?;
                        Some(PassState {
                            pass: p.pass,
                            // Left early, the pass it is on is the last.
                            count: if a.cut_short {
                                Some(p.pass)
                            } else {
                                region.repeats.map(|r| r.saturating_add(1))
                            },
                            vamp: a.vamps.then_some(p.index + 1),
                        })
                    }),
                    loop_gap: a.gap.zip(a.pass).and_then(|(left, p)| {
                        let total = a.loops.get(p.index)?.gap().max(1);
                        // Real time since the report, so it counts down smoothly.
                        let speed = (a.rate_now as f64).max(0.01);
                        let remaining = (left as f64 / rate / speed - since_report(a, now)).max(0.0);
                        let done = total as f64 - remaining * rate * speed;
                        Some(LoopGapState {
                            remaining,
                            progress: (done / total as f64).clamp(0.0, 1.0) as f32,
                            progress_per_sec: match a.paused_at {
                                None => (rate * speed / total as f64) as f32,
                                Some(_) => 0.0,
                            },
                        })
                    }),
                    paused: a.paused_at.is_some(),
                    loading: a.loading && a.started.is_none(),
                    fading_out: a.fade_left.map(|_| match a.continues {
                        true => FadeOut::NextItem,
                        false => FadeOut::Stop,
                    }),
                    live: a.live.as_ref().map(|live| LiveState {
                        dry: live.lost
                            || self.inputs.heard_problem(&live.input, &self.settings.input_routing).is_some(),
                    }),
                    silent: !a.sounds(),
                    timecode: self.timecode_state(i, now),
                    effects: effect_states(&a.chain, Some(&a.live_effects), |id| a.lacks(id), now)
                        .filter(|effect| effect.differs)
                        .collect(),
                }
            })
            .collect();
        let waiting = self
            .timers
            .iter()
            .filter(|t| matches!(t.kind, TimerKind::Fire { .. }))
            .map(|t| WaitingState {
                cue: t.cue,
                remaining: t.left(now),
                paused: t.paused.is_some(),
                root: self.root(t.go, t.cue),
            })
            .collect();
        let gaps = self
            .timers
            .iter()
            .filter_map(|t| match (&t.kind, self.show.cue(t.cue).map(|c| &c.kind)) {
                (&TimerKind::Item { step, .. }, Some(CueKind::Playlist(p))) => {
                    let count = p.items.len();
                    Some(GapState {
                        cue: t.cue,
                        remaining: t.left(now),
                        next: Item {
                            step,
                            file: step_file(self.orders.get(&t.cue), step, count)?,
                            count,
                            removed: false,
                        }
                        .state(),
                        paused: t.paused.is_some(),
                    })
                }
                _ => None,
            })
            .collect();
        let fading = self
            .fading
            .iter()
            .map(|f| {
                let elapsed = f.paused_at.unwrap_or(now).saturating_duration_since(f.started).min(f.duration);
                FadingState {
                    cue: f.cue,
                    elapsed: elapsed.as_secs_f64(),
                    remaining: (f.duration - elapsed).as_secs_f64(),
                    progress: (elapsed.as_secs_f64() / f.duration.as_secs_f64().max(f64::MIN_POSITIVE))
                        as f32,
                    progress_per_sec: match f.paused_at {
                        None => f.duration.as_secs_f64().max(f64::MIN_POSITIVE).recip() as f32,
                        Some(_) => 0.0,
                    },
                    paused: f.paused_at.is_some(),
                }
            })
            .collect();
        let preview = self.preview.as_ref().map(|p| {
            // A live input is played at the rate of the engine it is in.
            let rate = match (&p.input, &self.preview_engine) {
                (Some(_), Some(engine)) => f64::from(engine.config().sample_rate),
                _ => rate,
            };
            let range = p.end_frame.saturating_sub(p.start_frame).max(1) as f64;
            let per_sec = if p.started.is_some() && p.seeks.since.is_none() {
                rate * (p.rate as f64).max(0.01)
            } else {
                0.0
            };
            let frame =
                (p.frame as f64 + carried_on(p.frame_at, now) * per_sec).min(p.end_frame.max(p.frame) as f64);
            PreviewState {
                cue: p.cue,
                playing: p.voice.is_some(),
                elapsed: p.started.map_or(0.0, |s| now.saturating_duration_since(s).as_secs_f64()),
                progress: ((frame - p.start_frame as f64) / range).clamp(0.0, 1.0) as f32,
                progress_per_sec: (per_sec / range) as f32,
                position: frame / rate,
            }
        });
        State {
            playhead: self.playhead_cue(),
            active,
            tails: self.tail_states(now),
            waiting,
            fading,
            gaps,
            preview,
            go_rejected: self.go_rejected,
            any_paused: self.is_paused(None) || self.tails.iter().any(|a| a.paused_at.is_some()),
            repeat: self.playhead.and_then(|i| match self.show.cues[i].repeat {
                Repeat::Off => None,
                Repeat::Times(n) => Some(RepeatState { done: self.repeat_done, count: Some(n) }),
                Repeat::Forever => Some(RepeatState { done: self.repeat_done, count: None }),
            }),
            following: self.following(now),
            page: self.page(),
            busses: self.bus_states(now),
            timecode: self.timecode(now),
            stopwatches: self
                .show
                .stopwatches
                .iter()
                .map(|w| {
                    let watch = self.stopwatches.get(&w.id).copied().unwrap_or_default();
                    let elapsed = watch.elapsed(now).as_secs_f64();
                    StopwatchState {
                        id: w.id.clone(),
                        elapsed: elapsed.floor() as i64,
                        // The tolerance keeps a countdown that just started at its start time.
                        remaining: w.countdown.map(|from| (from - elapsed - 1e-6).ceil() as i64),
                        running: watch.since.is_some(),
                    }
                })
                .collect(),
        }
    }
}

/// Seconds a position reported at `at` is carried on to be right at `now`
/// (see [`Runner::position`]).
pub(super) fn carried_on(at: Option<Instant>, now: Instant) -> f64 {
    at.map_or(0.0, |at| now.saturating_duration_since(at).as_secs_f64().min(POSITION_SLACK))
}

/// When a position read at `now` was right. Reports are read up to some 15 ms
/// late (the wait between two ticks), which shows as one a little behind the
/// position `expected` by now: it is as old as it is behind. A little less, so
/// that the expectation, if it was ahead, comes back to the reports.
pub(super) fn reported_at(expected: Option<f64>, frame: usize, per_sec: f64, now: Instant) -> Instant {
    let late = expected.map_or(0.0, |expected| (expected - frame as f64) / per_sec);
    match late > 0.0 && late < READ_LATE {
        true => now.checked_sub(secs(late * 0.95)).unwrap_or(now),
        false => now,
    }
}

/// Real seconds since the engine reported where the voice is; 0 while it stands.
fn since_report(a: &Active, now: Instant) -> f64 {
    match (a.paused_at, a.frame_at) {
        (None, Some(at)) => now.saturating_duration_since(at).as_secs_f64(),
        _ => 0.0,
    }
}

/// Where the cue `id` sounds, by the show.
pub(super) fn cue_busses(show: &Show, id: CueId) -> Vec<BusSend> {
    let busses = show.cue(id).and_then(|cue| cue.kind.busses());
    busses.map(|busses| show.heard_sends(busses)).unwrap_or_default()
}

/// The busses the playlist that waits in the gap `timer` times is heard on; `None` for any other timer.
pub(super) fn gap_busses(show: &Show, timer: &Timer) -> Option<Vec<BusSend>> {
    match show.cue(timer.cue).map(|cue| &cue.kind) {
        Some(CueKind::Playlist(p)) if matches!(timer.kind, TimerKind::Item { .. }) => {
            Some(show.heard_sends(&p.busses))
        }
        _ => None,
    }
}
