//! Telling another runner all that runs here at a moment ([`Snapshot`]). Whatever a voice, timer or move has is taken
//! apart in full, so that something new does not compile before it is decided whether the other one has to know it.

use std::time::{Duration, Instant};

use jq_engine::{Held, LoopRegion, Ramp, db_to_gain};
use jq_show::Repeat;

use super::active::{
    Active, BusMove, Carry, ChainMove, ChainOf, Fading, GroupFollow, Item, Kept, LiveVoice, Move, Next,
    OnExit, SpeedSet, Timer, TimerKind,
};
use super::start::{LOOP_CROSSFADE, StartFrom};
use super::state::carried_on;
use super::ways::Ways;
use super::{Runner, Watch};
use crate::effects::{self, live::ToldEffects};
use crate::faders::LevelOver;
use crate::mirror::{
    Playhead, Snapshot, Spot, ToldBus, ToldCarry, ToldChain, ToldCursor, ToldDuck, ToldExit, ToldFade,
    ToldGroup, ToldItem, ToldKind, ToldLoad, ToldMove, ToldNext, ToldOrder, ToldRamp, ToldRange, ToldSend,
    ToldTimer, ToldTriggers, ToldVoice, ToldWay, VoiceName,
};

/// The loops of a voice, by which a place in it is reckoned on.
pub(super) struct Rounds<'a> {
    pub(super) loops: &'a [LoopRegion],
    pub(super) end: usize,
    /// The engine's crossfade at the loops' ends, in frames.
    pub(super) crossfade: u32,
    /// Frames of the file a second.
    pub(super) rate: f64,
}

/// How often a voice still jumps back at the end of the loop it is in.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Again {
    Forever,
    Times(u32),
}

impl Rounds<'_> {
    /// From one pass to the next, in frames.
    fn period(&self, region: &LoopRegion) -> f64 {
        ((region.end.min(self.end) as i64 - region.start as i64) + region.shift(self.crossfade)).max(1) as f64
    }

    /// How far into its pass, and the silence after it, a place in `region` is.
    fn into(&self, region: &LoopRegion, at: &Spot) -> f64 {
        let end = region.end.min(self.end) as f64;
        match at.gap {
            Some(left) => end + region.gap() as f64 - left * self.rate - region.start as f64,
            None => at.secs * self.rate - region.start as f64,
        }
    }

    /// Where it is `secs` of the file later; `again` says how often the loop it is in goes back.
    pub(super) fn on(&self, at: Spot, secs: f64, again: Again) -> Spot {
        let on = secs.max(0.0) * self.rate;
        let end = self.end as f64;
        let Some((index, pass)) = at.pass else {
            // (Into a loop ahead, if there is one: the first pass of it.)
            let to = at.secs * self.rate + on;
            return Spot { secs: to.min(end) / self.rate, ..at };
        };
        let Some(region) = self.loops.get(index) else { return at };
        let into = self.into(region, &at);
        if into < 0.0 {
            return Spot { secs: at.secs + secs, ..at };
        }
        let period = self.period(region);
        let most = match again {
            Again::Forever => f64::from(u32::MAX - pass),
            Again::Times(times) => f64::from(times.min(u32::MAX - pass)),
        };
        let passes = ((into + on) / period).floor().clamp(0.0, most);
        let into = into + on - passes * period;
        let (start, last) = (region.start as f64, region.end.min(self.end) as f64);
        let (pass, len) = (pass + passes as u32, last - start);
        let silent = into >= len && region.gap() > 0 && passes < most;
        match silent {
            true => {
                let left = (len + region.gap() as f64 - into) / self.rate;
                Spot { pass: Some((index, pass)), secs: last / self.rate, gap: Some(left) }
            }
            false => Spot { pass: Some((index, pass)), secs: (start + into).min(end) / self.rate, gap: None },
        }
    }

    /// Seconds of the file that `one` is ahead of `other`; `None`: that cannot be told, or they are in different loops.
    pub(super) fn ahead(&self, one: &(Spot, Again), other: &(Spot, Again)) -> Option<f64> {
        let looping = |(at, again): &(Spot, Again)| {
            let (index, pass) = at.pass?;
            let region = self.loops.get(index)?;
            (*again == Again::Forever).then_some((index, pass, region))
        };
        if let (Some((index, pass, region)), Some((other_index, other_pass, _))) =
            (looping(one), looping(other))
        {
            let passes = f64::from(pass) - f64::from(other_pass);
            let apart =
                passes * self.period(region) + self.into(region, &one.0) - self.into(region, &other.0);
            return (index == other_index).then_some(apart / self.rate);
        }
        // Counted back from the end of the loop.
        let to_go = |(at, again): &(Spot, Again)| -> Option<f64> {
            let Some((index, _)) = at.pass else { return Some(at.secs * self.rate) };
            let region = self.loops.get(index)?;
            match again {
                Again::Forever => None,
                Again::Times(times) => {
                    let last = region.start as f64 + self.into(region, at);
                    Some(last - f64::from(*times) * self.period(region))
                }
            }
        };
        if let (Some(one), Some(other)) = (to_go(one), to_go(other)) {
            return Some((one - other) / self.rate);
        }
        // One is still before the loop the other one is in.
        let before = |(at, _): &(Spot, Again), (index, pass, region): (usize, u32, &LoopRegion)| {
            let before = at.pass.is_none() && at.secs * self.rate < region.start as f64;
            (before && index < self.loops.len()).then(|| {
                f64::from(pass - pass.min(1)) * self.period(region) + region.start as f64
                    - at.secs * self.rate
            })
        };
        match (looping(one), looping(other)) {
            (Some(of), None) => before(other, of).map(|apart| (apart + self.into(of.2, &one.0)) / self.rate),
            (None, Some(of)) => before(one, of).map(|apart| -(apart + self.into(of.2, &other.0)) / self.rate),
            _ => None,
        }
    }
}

impl Active {
    /// How often it goes back at the end of the loop it is in at `pass`.
    pub(super) fn again(&self, pass: Option<(usize, u32)>, exits: usize, cut_short: bool) -> Again {
        let Some((index, pass)) = pass else { return Again::Times(0) };
        match self.loops.get(index).map(|region| region.repeats) {
            Some(None) if index >= exits => Again::Forever,
            Some(Some(repeats)) if !cut_short => {
                Again::Times(repeats.saturating_add(1).saturating_sub(pass.max(1)))
            }
            _ => Again::Times(0),
        }
    }
}

impl Runner {
    pub(super) fn rounds<'a>(&self, a: &'a Active) -> Rounds<'a> {
        let (loops, end) = (&a.loops[..], a.end_frame);
        let crossfade = self.engine.frames(LOOP_CROSSFADE);
        Rounds { loops, end, crossfade, rate: f64::from(self.engine.config().sample_rate) }
    }

    /// Where voice `a` is at `now`.
    pub(super) fn spot(&self, a: &Active, now: Instant) -> Spot {
        let rounds = self.rounds(a);
        let seconds = |frames: usize| frames as f64 / rounds.rate;
        let pass = a.pass.map(|pass| (pass.index, pass.pass));
        // (Before the first report: a loop over the range begins with it.)
        let pass = pass.or((!a.vamps && !a.loops.is_empty()).then_some((0, 1)));
        let at = Spot { pass, secs: seconds(a.frame), gap: a.gap.map(seconds) };
        let plays = a.paused_at.is_none() && a.started.is_some();
        let on = if plays { carried_on(a.frame_at, now) * f64::from(a.rate_now).max(0.01) } else { 0.0 };
        rounds.on(at, on, a.again(pass, a.exits, a.cut_short))
    }

    /// All that runs now, for a runner on another computer that does the same ([`Runner::compare`],
    /// [`Runner::take_over_state`]).
    pub fn snapshot(&self, now: Instant) -> Snapshot {
        let begun = |cue| self.mirror.begun.get(cue).copied().unwrap_or_default();
        let mut orders: Vec<ToldOrder> = Vec::new();
        for (cue, order) in &self.orders {
            // Those played are over.
            let steps = (self.active.iter().filter(|a| a.cue == *cue).filter_map(|a| Some(a.item?.step)))
                .chain(self.timers.iter().filter(|t| t.cue == *cue).filter_map(|t| match t.kind {
                    TimerKind::Item { step, .. } => Some(step),
                    _ => None,
                }));
            let (from, files) = order.known_from(steps.min().unwrap_or_default());
            let (count, per_pass) = (order.count(), order.is_per_pass());
            orders.push(ToldOrder { cue: *cue, start: begun(cue), count, per_pass, from, files });
        }
        for (cue, order) in &self.drawn {
            let (from, files) = order.known_from(0);
            let (count, per_pass) = (order.count(), order.is_per_pass());
            orders.push(ToldOrder { cue: *cue, start: begun(cue) + 1, count, per_pass, from, files });
        }
        let load = self.loaded.filter(|(go, _)| !self.go_plays(*go));
        let load = load.and_then(|(go, cue)| {
            let held = self.held_effects.as_ref().filter(|held| held.go == go)?;
            Some(ToldLoad { go, cue, secs: held.secs })
        });
        let left = |until: Instant| {
            Some(until.saturating_duration_since(now).as_secs_f64()).filter(|left| *left > 0.0)
        };
        let mut roots = self.roots.clone();
        roots.retain(|(go, ..)| self.names_go(*go));
        Snapshot {
            number: self.mirror.number,
            latency: self.clock.latency(),
            voices: self.active.iter().filter(|a| !a.is_cut_off()).map(|a| self.told_voice(a, now)).collect(),
            timers: self.timers.iter().map(|timer| self.told_timer(timer, now)).collect(),
            fades: self.fading.iter().map(|fading| self.told_fade(fading, now)).collect(),
            groups: (self.group_follows.iter())
                .map(|&GroupFollow { group, next: Next { cue, wait }, go, last }| {
                    let since = now.saturating_duration_since(last).as_secs_f64();
                    ToldGroup { group, next: cue, wait: wait.as_secs_f64(), go, since }
                })
                .collect(),
            ducks: self
                .ducks
                .iter()
                .map(|duck| ToldDuck { by: duck.by, go: duck.go, held: duck.held })
                .collect(),
            busses: self.show.busses.iter().map(|bus| self.told_bus(bus, now)).collect(),
            watches: (self.stopwatches.iter())
                .map(|(id, watch)| {
                    let Watch { since, total: _ } = watch;
                    (id.clone(), watch.elapsed(now).as_secs_f64(), since.is_some())
                })
                .collect(),
            playhead: Some(Playhead {
                cue: self.playhead_cue(),
                repeat_done: self.repeat_done,
                go: self.last_list_go,
            }),
            page: self.page,
            load,
            orders,
            begun: self.mirror.begun.iter().map(|(cue, begun)| (*cue, *begun)).collect(),
            held: self.held.clone(),
            time_of_day: Some(self.time_of_day(now)),
            releases: self.releases.iter().copied().collect(),
            last_go: self.last_go_id,
            roots,
            panic: self.panic_until.and_then(left),
            oops: self.oops_until.and_then(|(go, until)| Some((go, left(until)?))),
            oops_faded: self.oops_faded.clone(),
        }
    }

    /// Something that runs, waits or is to follow belongs to the GO `go`.
    fn names_go(&self, go: u64) -> bool {
        self.active.iter().any(|a| a.go == go)
            || self.timers.iter().any(|timer| timer.go == go)
            || self.fading.iter().any(|fading| fading.go == go)
            || self.group_follows.iter().any(|follow| follow.go == go)
    }

    pub(super) fn told_voice(&self, a: &Active, now: Instant) -> ToldVoice {
        let rate = self.engine.config().sample_rate;
        let known = self.ways.of(a.voice).cloned();
        let mut ways = known.unwrap_or_else(|| {
            let (speed, paused) = ((a.rate_now, a.pitch_now), a.paused_at.is_some());
            Ways::new(a.voice, a.gain, a.pan_now, speed, a.sends, paused, now)
        });
        ways.bring_to(now, rate);
        let spot = self.spot(a, now);
        let Active {
            cue: _,
            voice: _,
            // Where it is heard and how loud by itself is in the show.
            busses,
            live_sends,
            sends: _,
            send_ways: _,
            fade_out,
            start_frame,
            end_frame,
            loop_mode,
            loops,
            open_loops: _,
            vamps,
            exits,
            cut_short,
            started,
            begins,
            waits,
            // Only what is started at once by its triggers goes by it.
            depth: _,
            triggers,
            triggers_told,
            // It counts as not started until then.
            loading: _,
            frame: _,
            gap: _,
            pass: _,
            repeated: _,
            frame_at: _,
            seeks: _,
            // What the engine says of it.
            gain: _,
            looping: _,
            pan_now: _,
            rate_now: _,
            pitch_now: _,
            follow,
            near_end,
            on_exit,
            live,
            // (As its cue says.)
            silent: _,
            timecode: _,
            item,
            // Elsewhere it cannot be started anew, so nobody else needs to know what it was.
            taken_out: _,
            continues,
            continued,
            level,
            pan_set,
            pan_offset,
            speed_set: SpeedSet { rate: rate_set, transpose },
            rate_offset,
            speed: _,
            speed_moved,
            stopping,
            // In the way of its gain.
            fade_left: _,
            // The values the engine is about to tell are where the ways are.
            frozen: _,
            // The trim of an edit is in the gain; a voice started anew has none.
            normalize_db: _,
            part_db: _,
            base_db: _,
            trim_db,
            pan: _,
            go,
            paused_at,
            excluded,
            // By the ducks there are.
            ducked: _,
            chain: _,
            live_effects,
            effects: _,
            dry,
            unstretched,
            // (Those that are not have one if they need it.)
            stretched: _,
            // (Never among what runs.)
            rings: _,
        } = a;
        let seconds = |frames: usize| frames as f64 / f64::from(rate);
        let trim = db_to_gain(*trim_db as f32);
        let mut told_sends = Vec::new();
        for own in busses {
            let live = live_sends.iter().find(|live| live.own.bus == own.bus);
            let slot = self.slots.slot_of(&own.bus);
            let course = slot.and_then(|slot| ways.send(slot));
            let moves = course.is_some_and(|course| !course.ramp.is_done());
            if live.is_none() && !moves {
                continue;
            }
            let own_gain = crate::busses::send_gain(own.level_db);
            let rests = live.map_or(own_gain, |live| live.gain);
            let (ramp, held) = match course.filter(|_| moves) {
                Some(course) => (course.ramp, course.held),
                None => (Ramp::constant(rests), false),
            };
            let level_db = live.map(|live| live.level_db);
            told_sends.push(ToldSend {
                bus: own.bus.clone(),
                level_db,
                way: ToldWay::of(ramp, held, 1.0, rate),
            });
        }
        let which = |id: &jq_engine::EffectId| {
            let id = effects::named(&live_effects.base(&a.chain), *id)?;
            Some(live_effects.which(id))
        };
        let until = a.runs_until(now);
        let range = a.plays_file().then(|| ToldRange {
            start: seconds(*start_frame),
            end: seconds(*end_frame),
            // (With vamps the range does not repeat, also if none of them is reached.)
            repeat: if *vamps && loops.is_empty() { Repeat::Off } else { *loop_mode },
            gap: loops
                .first()
                .filter(|_| !*vamps)
                .map_or(0.0, |region| region.delay as f64 / f64::from(rate)),
            vamps: loops
                .iter()
                .filter(|_| *vamps)
                .map(|region| (seconds(region.start), seconds(region.end)))
                .collect(),
            fade_out: *fade_out,
        });
        ToldVoice {
            range,
            name: a.name(),
            go: *go,
            item: item.map(|Item { step: _, file, count, removed }| ToldItem { file, count, removed }),
            at: spot,
            runs: (!loops.is_empty()).then(|| self.run_secs(a, now)),
            exits: *exits,
            cut_short: *cut_short,
            at_mark: ways.leaving.at_mark,
            stop_on_exit: ways.leaving.stop,
            elapsed: started.map(|started| until.saturating_duration_since(started).as_secs_f64()),
            begins: (*waits && paused_at.is_none() && *begins > now)
                .then(|| begins.saturating_duration_since(now).as_secs_f64()),
            paused: paused_at.is_some(),
            triggers: ToldTriggers { list: triggers.clone(), cursor: triggers_told.map(ToldCursor::of) },
            level: *level,
            gain: ToldWay::of(ways.gain.ramp, ways.gain.held, trim, rate),
            stopping: *stopping,
            ends: ways.stop,
            excluded: *excluded,
            fade_in: (seconds(ways.fade_in.frames as usize), seconds(ways.fade_in.at)),
            pan_set: *pan_set,
            pan_offset: *pan_offset,
            pan: ToldWay::of(ways.pan.ramp, ways.pan.held, 1.0, rate),
            speed_set: (*rate_set, *transpose),
            rate_offset: *rate_offset,
            speed_moved: *speed_moved,
            rate: ToldWay::of(ways.rate.ramp, ways.rate.held, 1.0, rate),
            pitch: ToldWay::of(ways.pitch.ramp, ways.pitch.held, 1.0, rate),
            unstretched: *unstretched,
            sends: told_sends,
            effects: live_effects.told(now),
            dry: dry.iter().filter_map(which).collect(),
            next: ToldNext {
                follow: follow.map(|Next { cue, wait }| (cue, wait.as_secs_f64())),
                near_end: *near_end,
                on_exit: (on_exit.iter())
                    .map(|&OnExit { exit, next, all, go }| ToldExit { exit, next, all, go })
                    .collect(),
                continues: *continues,
                continued: *continued,
            },
            // (Whether there is a slot for it is up to each.)
            timecode: self.told_timecode(a, now),
            input: live.as_ref().map(|LiveVoice { input, lost: _ }| input.clone()),
        }
    }

    fn told_timer(&self, timer: &Timer, now: Instant) -> ToldTimer {
        // (The nesting is of one call only, what it was put off by lies in what is left, and since when it is there each
        // computer knows for itself.)
        let Timer { at: _, nudged: _, since: _, cue, kind, owner, go, paused, depth: _ } = timer;
        let kind = match kind {
            TimerKind::Fire { direct, from, followed } => ToldKind::Fire {
                direct: *direct,
                followed: *followed,
                from: from.map(|StartFrom { secs, fade, fade_in }| (secs, fade, fade_in)),
            },
            TimerKind::Follow => ToldKind::Follow,
            TimerKind::Trigger => ToldKind::Trigger,
            TimerKind::Item { step, carry } => {
                let Carry { level, pan, pan_by, speed, rate_by, kept: Kept { sends, effects } } = carry;
                ToldKind::Item {
                    step: *step,
                    carry: Box::new(ToldCarry {
                        level: *level,
                        pan: *pan,
                        pan_by: *pan_by,
                        speed: (speed.rate, speed.transpose),
                        rate_by: *rate_by,
                        sends: sends.iter().map(|live| (live.own.bus.clone(), live.level_db)).collect(),
                        effects: effects.told(now),
                    }),
                }
            }
        };
        let (left, paused) = (timer.left(now), paused.is_some());
        ToldTimer { cue: *cue, owner: *owner, go: *go, kind, left, paused }
    }

    /// The voice of this id by its name, but not one that is just being cut off.
    fn name_of(&self, voice: jq_engine::VoiceId) -> Option<VoiceName> {
        self.active.iter().find(|a| a.voice == voice && !a.is_cut_off()).map(Active::name)
    }

    fn told_fade(&self, fading: &Fading, now: Instant) -> ToldFade {
        let Fading { cue, started, duration, paused_at, moves, bus, chains, go } = fading;
        let told = |&Move { voice, ramp, over }: &Move| {
            let what = match ramp {
                Held::Gain => ToldRamp::Gain,
                Held::Pan => ToldRamp::Pan,
                Held::Speed => ToldRamp::Speed,
                Held::Send(slot) => ToldRamp::Send(self.slots.bus_in(slot)?.to_owned()),
            };
            Some(ToldMove { voice: self.name_of(voice)?, what, over })
        };
        let mut loaded = false;
        let chains = chains.iter().filter_map(|ChainMove { of, id, loaded: waits }| {
            loaded |= waits;
            let of = match of {
                ChainOf::Voice(voice) => ToldChain::Voice(self.name_of(*voice)?),
                ChainOf::Bus(bus) => ToldChain::Bus(bus.clone()),
            };
            Some((of, *id))
        });
        let chains = chains.collect();
        let bus = bus.as_ref().map(|own| {
            let BusMove { bus, id: _, loaded: waits } = own;
            loaded |= waits;
            (bus.clone(), own.moving(&self.faders).is_some())
        });
        let elapsed = paused_at.unwrap_or(now).saturating_duration_since(*started);
        ToldFade {
            cue: *cue,
            go: *go,
            elapsed: elapsed.as_secs_f64(),
            duration: duration.as_secs_f64(),
            paused: paused_at.is_some(),
            moves: moves.iter().filter_map(told).collect(),
            bus,
            chains,
            loaded,
        }
    }

    fn told_bus(&self, bus: &jq_show::Bus, now: Instant) -> ToldBus {
        let limits = self.show.level_limits.of_busses();
        let fader = self.faders.get(&bus.id);
        let LevelOver { level_db, muted } = fader.over();
        let to = fader.gain(bus.level_db, limits);
        let mut way = ToldWay::of(Ramp::constant(to), false, 1.0, self.engine.config().sample_rate);
        if let Some((_, curve)) = fader.last.time
            && let Some((gain, left)) = self.slots.fade(&bus.id, &fader.last, now)
            && left > Duration::ZERO
        {
            let curve = crate::mirror::ToldCurve::of(curve);
            way =
                ToldWay { from: gain, to, time: left.as_secs_f64(), done: 0.0, curve, held: fader.last.held };
        }
        let effects = self.faders.effects(&bus.id).map_or_else(ToldEffects::default, |live| live.told(now));
        ToldBus { bus: bus.id.clone(), level_db, muted, way, effects }
    }
}
