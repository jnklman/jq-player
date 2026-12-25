//! Loading a cue at a time: a fast-forward plays it without sound, and what is left running then goes to the engine.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use jq_engine::{AudioBuffer, Controller, Curve, Held, VoiceId};
use jq_i18n::Detail;
use jq_show::{CueId, CueKind, OthersAction, PositionTo, StartStopAction, StopwatchAction};

use super::active::{Active, Fading, GroupFollow, SpeedSet, Timer, TimerKind, Way};
use super::standby::ready_at;
use super::start::START_WAIT;
use super::{MAX_SECS, Runner, secs};
use crate::ducks::{Duck, Ducked};
use crate::faders::{BusLog, Faders};
use crate::forward::VirtualEngine;
use crate::loader::{BufferCache, Hold, MediaLoader};
use crate::notice::{CueName, LoadRefusal, Notice};
use crate::order::Order;
use crate::parts;

/// The longest time a cue can be loaded at (a day).
const MAX_LOAD_AT: f64 = 86_400.0;
/// Steps of a fast-forward at most (a timer, a fade's end or a voice's report each): more and its cues start each
/// other without end.
const MAX_FORWARD_STEPS: usize = 1_000_000;

/// What runs, set aside while a fast-forward plays (see [`Runner::load_at`]), or what the fast-forward left running.
struct Aside {
    active: Vec<Active>,
    timers: Vec<Timer>,
    fading: Vec<Fading>,
    group_follows: Vec<GroupFollow>,
    ducks: Vec<Duck>,
    /// In a fast-forward they only tell which cue moved a bus last; what it did is in [`Runner::bus_log`].
    faders: Faders,
    orders: HashMap<CueId, Order>,
    notices: Vec<Notice>,
    playhead: Option<usize>,
    last_list_go: Option<(u64, CueId)>,
    repeat_done: u32,
    endless: Option<(u64, Instant)>,
}

impl Aside {
    fn take(r: &mut Runner) -> Self {
        Self {
            active: std::mem::take(&mut r.active),
            timers: std::mem::take(&mut r.timers),
            fading: std::mem::take(&mut r.fading),
            group_follows: std::mem::take(&mut r.group_follows),
            ducks: r.ducks.set_aside(),
            faders: std::mem::take(&mut r.faders),
            orders: std::mem::take(&mut r.orders),
            notices: std::mem::take(&mut r.notices),
            playhead: r.playhead,
            last_list_go: r.last_list_go,
            repeat_done: r.repeat_done,
            endless: r.endless.take(),
        }
    }

    /// Back as it was.
    fn put_back(self, r: &mut Runner) {
        (r.active, r.timers, r.fading, r.group_follows, r.orders, r.notices) =
            (self.active, self.timers, self.fading, self.group_follows, self.orders, self.notices);
        r.ducks.put_back(self.ducks);
        r.faders = self.faders;
        (r.playhead, r.last_list_go, r.repeat_done, r.endless) =
            (self.playhead, self.last_list_go, self.repeat_done, self.endless);
    }

    /// All its times later by `by` (see [`RepeatSkip`]).
    fn shift(&mut self, by: Duration) {
        for a in &mut self.active {
            for at in [&mut a.started, &mut a.frame_at, &mut a.paused_at] {
                *at = at.map(|at| at + by);
            }
            if let Some(left) = &mut a.fade_left {
                left.since = left.since.map(|at| at + by);
            }
            for way in &mut a.send_ways {
                match &mut way.way {
                    Way::Moves(left) => left.since = left.since.map(|at| at + by),
                    Way::Ends(asked) => *asked += by,
                }
            }
        }
        for t in &mut self.timers {
            t.at += by;
        }
        for f in &mut self.fading {
            f.started += by;
            f.paused_at = f.paused_at.map(|at| at + by);
        }
        for f in &mut self.group_follows {
            f.last += by;
        }
        self.ducks.iter_mut().for_each(|duck| duck.shift(by));
    }

    /// Added to what runs (the ducks were before, see [`Runner::hand_over`]); the playhead where the fast-forward left
    /// it (a go-to cue may have moved it).
    fn join(self, r: &mut Runner) {
        r.active.extend(self.active);
        r.timers.extend(self.timers);
        r.fading.extend(self.fading);
        r.group_follows.extend(self.group_follows);
        r.orders.extend(self.orders);
        r.playhead = self.playhead;
        r.repeat_done = 0;
    }
}

/// A repeating playlist, the only thing a fast-forward plays, starting its first item again.
#[derive(Clone, Copy, Debug, PartialEq)]
struct RepeatMark {
    cue: CueId,
    /// See [`super::active::Item::step`].
    step: usize,
    /// Items in the list.
    count: usize,
    /// When the item started.
    at: Instant,
    /// Voices and timers that run then.
    active: usize,
    timers: usize,
}

/// Whole passes of a repeating playlist a fast-forward jumps over: once its last two passes took equally long with
/// nothing else running, the passes that fit before the time it runs to are left out, and what it leaves running is
/// that much later (see [`Runner::load_at`]). A pass with nothing else running takes as long every time, in whatever
/// order it plays; one shuffled anew for each pass plays the pass it was jumped at again where it lands (see
/// [`crate::order::Order::jump`]).
#[derive(Default)]
struct RepeatSkip {
    /// The last starts of the first item, newest last.
    marks: Vec<RepeatMark>,
    /// The time jumped over, from the start it was jumped at, and the passes.
    skipped: Option<(Duration, RepeatMark, usize)>,
}

impl RepeatSkip {
    /// Takes the start `mark`; returns how long to jump over if the passes that fit before `until` can be.
    fn mark(&mut self, mark: RepeatMark, until: Instant) -> Option<Duration> {
        if self.skipped.is_some() || self.marks.last().is_some_and(|m| m.step == mark.step) {
            return None;
        }
        self.marks.push(mark);
        if self.marks.len() > 3 {
            self.marks.remove(0);
        }
        let [a, b, c] = self.marks[..] else { return None };
        let same = |x: RepeatMark, y: RepeatMark| {
            x.cue == y.cue && y.step == x.step + x.count && (x.active, x.timers) == (y.active, y.timers)
        };
        let pass = c.at.saturating_duration_since(b.at);
        let even = pass.abs_diff(b.at.saturating_duration_since(a.at)) <= Duration::from_micros(2);
        if !same(a, b) || !same(b, c) || !even || pass.is_zero() {
            return None;
        }
        let passes = (until.saturating_duration_since(c.at).as_nanos() / pass.as_nanos()) as u32;
        if passes == 0 {
            return None;
        }
        let by = pass * passes;
        self.skipped = Some((by, c, passes as usize));
        Some(by)
    }
}

/// The rest of a move that a voice handed over paused by a load is sent once it is resumed (see
/// [`Runner::hand_over`]): target and output frames (rate also pitch), and the curve.
#[derive(Clone, Copy, Debug)]
pub(super) enum PendingMove {
    Pan(f32, u32, Curve),
    Speed(f32, f32, u32, Curve),
}

impl PendingMove {
    fn send(self, voice: VoiceId, engine: &mut Controller) {
        let _ = match self {
            Self::Pan(to, frames, curve) => engine.pan_to(voice, to, frames_to(frames, engine), curve),
            Self::Speed(rate, pitch, frames, curve) => {
                engine.speed_to(voice, rate, pitch, frames_to(frames, engine), curve)
            }
        };
    }
}

/// Files as a fast-forward needs them: their length only.
struct Lengths(HashMap<PathBuf, f64>);

impl MediaLoader for Lengths {
    fn load(&self, path: &std::path::Path, rate: u32, _: Hold) -> Result<AudioBuffer, Detail> {
        let secs = self.0.get(path).copied().ok_or(Detail::MediaCorrupt)?;
        let frames = (secs.clamp(0.0, MAX_SECS) * f64::from(rate)).round() as usize;
        Ok(AudioBuffer::streamed(rate, Arc::new(jq_engine::stream::StreamData::new(frames))))
    }
}

/// The time `frames` of the engine stand for.
fn frames_to(frames: u32, engine: &Controller) -> Duration {
    Duration::from_secs_f64(f64::from(frames) / f64::from(engine.config().sample_rate.max(1)))
}

/// What the cues a load passed on its way did to what is not theirs alone, stopwatches and busses. It is done once the
/// load plays on: to the stopwatches as long after that as it was before the time it was loaded at, to the busses as
/// if it had just come to where it is by that time.
pub(super) struct HeldEffects {
    /// The load's GO.
    go: u64,
    /// When it was loaded.
    since: Instant,
    /// Each stopwatch, what was done to it, and when.
    watches: Vec<(String, StopwatchAction, Instant)>,
    pub(super) busses: BusLog,
}

impl Runner {
    /// The seconds of the show's files, by path, for a load at a time (see [`super::Control::LoadAt`]).
    pub fn set_file_lengths(&mut self, lengths: HashMap<PathBuf, f64>) {
        self.lengths = lengths;
    }

    /// Plays cue `id` of the list from its GO `secs` ago to now without sound, on a virtual engine (see
    /// [`crate::forward`]), with what runs set aside meanwhile; then starts what plays now where it is, paused for a
    /// load (`start` false) or playing. OSC and MIDI cues on the way send nothing.
    pub(super) fn load_at(&mut self, id: CueId, secs_ago: f64, start: bool, now: Instant) {
        let Some(cue) = self.show.cue(id) else { return self.notices.push(Notice::CueGone) };
        let name = CueName::of(cue);
        let refuse = |r: &mut Self, why| r.notices.push(Notice::LoadRefused { cue: name.clone(), why });
        let Some(index) = self.show.index_of(id) else { return refuse(self, LoadRefusal::NotInList) };
        if cue.disarmed {
            return self.notices.push(Notice::Disarmed { cue: name });
        }
        // The load before ends first, unless it plays by now (resumed some other way): the cue may be one it holds.
        if let Some((go, _)) = self.loaded.take()
            && !self.go_plays(go)
        {
            self.remove_go(go);
            self.held_effects = None;
        }
        if self.is_running_tree(id) {
            return refuse(self, LoadRefusal::Running);
        }
        let ago = secs(secs_ago.clamp(0.0, MAX_LOAD_AT));
        let t0 = now.checked_sub(ago).unwrap_or(now);
        let ago = now.saturating_duration_since(t0);
        let rate = self.engine.config().sample_rate;
        let live = Aside::take(self);
        let lengths: Arc<dyn MediaLoader> = Arc::new(Lengths(self.lengths.clone()));
        let cache = std::mem::replace(&mut self.cache, BufferCache::new(lengths, rate));
        let virtual_engine = VirtualEngine::new(rate, t0);
        let mut end = virtual_engine.frames_in(ago);
        self.forward = Some(Box::new(virtual_engine));
        // The time it runs to: now, less the passes of a playlist jumped over.
        let mut until = now;
        let mut skip = RepeatSkip::default();
        let go = self.new_go(id, true);
        self.fired.clear();
        self.bus_log = BusLog::default();
        self.go_on(index, t0, go, true);
        let mut settled = false;
        for _ in 0..MAX_FORWARD_STEPS {
            let Some(virtual_engine) = self.forward.as_deref_mut() else { break };
            let clock = virtual_engine.clock();
            let due = self.next_due().map(|at| {
                let virtual_engine = self.forward.as_deref().expect("set above");
                virtual_engine.frames_in(at.saturating_duration_since(t0)).max(clock)
            });
            let Some(virtual_engine) = self.forward.as_deref_mut() else { break };
            let reached = virtual_engine.advance_until(due.unwrap_or(end).min(end));
            // A hair later than the frame: what is due at it is due then.
            let at = t0 + virtual_engine.duration_of(reached) + Duration::from_micros(1);
            self.tick(at.min(until));
            // (What the tick's commands made the voices report is taken by the next one.)
            let reported = self.forward.as_deref().is_some_and(VirtualEngine::has_events);
            if reached >= end && !reported && self.next_due().is_none_or(|at| at > until) {
                settled = true;
                break;
            }
            if !reported
                && self.skip_repeats
                && let Some(mark) = self.repeat_mark()
                && let Some(by) = skip.mark(mark, until)
            {
                until -= by;
                let virtual_engine = self.forward.as_deref().expect("set above");
                end = virtual_engine.frames_in(until.saturating_duration_since(t0));
            }
        }
        let virtual_engine = self.forward.take().expect("set above");
        let mut fired = std::mem::take(&mut self.fired);
        let mut busses = std::mem::take(&mut self.bus_log);
        busses.end = virtual_engine.clock();
        let mut played = Aside::take(self);
        for f in &mut played.fading {
            if let Some(bus) = &mut f.bus {
                bus.id = bus.id.filter(|id| played.faders.get(&bus.bus).last.id == *id);
                bus.loaded = true;
            }
        }
        if let Some((by, mark, passes)) = skip.skipped {
            played.shift(by);
            for (_, at) in fired.iter_mut().filter(|(_, at)| *at >= mark.at) {
                *at += by;
            }
            let steps = passes * mark.count;
            for item in played.active.iter_mut().filter(|a| a.cue == mark.cue).filter_map(|a| a.item.as_mut())
            {
                item.step += steps;
            }
            for t in played.timers.iter_mut().filter(|t| t.cue == mark.cue) {
                if let TimerKind::Item { step, .. } = &mut t.kind {
                    *step += steps;
                }
            }
            if let Some(order) = played.orders.get_mut(&mark.cue) {
                order.jump(mark.step, steps, &mut self.rng);
            }
        }
        self.cache = cache;
        live.put_back(self);
        if !settled {
            return refuse(self, LoadRefusal::Endless);
        }
        // A cue runs at most once at a time: what the time leaves running must not run already.
        let clash = (played.active.iter().map(|a| a.cue))
            .chain(played.fading.iter().map(|f| f.cue))
            .chain(played.timers.iter().filter(|t| t.kind != TimerKind::Follow).map(|t| t.cue))
            .chain(played.group_follows.iter().map(|f| f.group))
            .find(|cue| self.is_running_tree(*cue));
        if let Some(cue) = clash.and_then(|cue| self.show.cue(cue)) {
            let cue = CueName::of(cue);
            return self.notices.push(Notice::LoadRefused { cue, why: LoadRefusal::Running });
        }
        let watches = self.watches_of(&fired);
        if start {
            // What the cues on the way did to those that ran already, done now.
            self.replay_on_live(&fired, go, now);
            // Before the voices, which start with the busses as they are by now.
            self.play_bus_log(&busses, go, &mut played.fading);
            self.flush_busses();
        }
        self.hand_over(*virtual_engine, played, start);
        if start {
            // A cue on the way may have paused one that fades a bus.
            self.hold_busses();
            for (watch, action, at) in watches {
                self.stopwatch(&watch, action, at);
            }
            self.last_list_go = Some((go, id));
        } else {
            self.loaded = Some((go, id));
            self.held_effects = Some(HeldEffects { go, since: now, watches, busses });
            let held = self.cues_of_go(go);
            self.set_paused(Some(&held), true, now);
            self.set_playhead(index);
        }
        self.arm();
    }

    /// Starts the voices of a fast-forward on the engine where they are and takes on what the fast-forward left
    /// running (`played`), after what runs already.
    fn hand_over(&mut self, virtual_engine: VirtualEngine, mut played: Aside, start: bool) {
        let mut voices = HashMap::new();
        // Before the voices, which feed the ducks and obey them, those of what runs already too, from the first frame.
        for duck in std::mem::take(&mut played.ducks) {
            let way = self.ducks.join(duck, !start, self.now);
            self.sync_ducks(way);
        }
        for h in virtual_engine.hand_over() {
            let mut p = h.params;
            // A live input is itself; there is no file.
            if p.buffer.live_slot().is_none() {
                let Ok((file, _)) = self.cache.get_now(&h.file) else { continue };
                // The file in place of its stand-in, arranged the same way.
                p.buffer = parts::rearranged(&p.buffer, file);
            }
            p.paused |= !start;
            p.wait_frames = self.engine.frames(START_WAIT) as usize;
            let loading = !ready_at(&p.buffer, p.start);
            let (frame, paused) = (p.start, p.paused);
            let of = played.active.iter().find(|a| a.voice == h.id);
            let ducked =
                of.map_or(Ducked::default(), |a| self.ducks.wanted(a.cue, a.go, &a.busses, a.ducked));
            (p.duck, p.feeds, p.obeys) = (ducked.gain, ducked.feeds, ducked.obeys);
            let Ok(voice) = self.engine.play(p) else { continue };
            let engine = &mut self.engine;
            let _ = engine.set_envelope(voice, h.envelope, h.stop);
            let _ = engine.hold_fade(voice, h.envelope_held);
            let _ = engine.set_trim(voice, h.trim);
            let _ = engine.hold_pan(voice, h.pan_held);
            let _ = engine.hold_speed(voice, h.speed_held);
            // On their own ways, a paused voice's too: the engine knows where they go, as the runner does, so an edit
            // moves only the send it is about.
            for send in &h.sends {
                let _ = engine.set_send_ramp(voice, send.slot, send.gain);
                let _ = engine.hold_send(voice, send.slot, send.held);
            }
            for exit in &h.exits {
                let _ = engine.exit_loop(voice, *exit, false, h.stop_on_exit);
            }
            // The rest of its other moves; a paused voice would take them at once, so it gets them when it is resumed.
            let moves =
                (h.pan.map(|((pan, frames), curve)| PendingMove::Pan(pan, frames, curve))).into_iter().chain(
                    h.speed
                        .map(|(rate, pitch, frames, curve)| PendingMove::Speed(rate, pitch, frames, curve)),
                );
            if paused {
                self.pending_moves.extend(moves.map(|m| (voice, m)));
            } else {
                moves.for_each(|m| m.send(voice, &mut self.engine));
            }
            if let Some(a) = played.active.iter_mut().find(|a| a.voice == h.id) {
                (a.voice, a.frame, a.loading, a.pass, a.frame_at) = (voice, frame, loading, h.pass, None);
                a.ducked = ducked;
            }
            voices.insert(h.id, voice);
        }
        played.active.retain(|a| voices.values().any(|v| *v == a.voice));
        let started: Vec<CueId> = played.active.iter().map(|a| a.cue).collect();
        for f in &mut played.fading {
            for m in &mut f.moves {
                if let Some(v) = voices.get(&m.voice) {
                    m.voice = *v;
                }
            }
        }
        played.join(self);
        for id in started {
            self.tell_unheard(id);
            self.tell_dry(id);
        }
    }

    /// Sends the voices `voices`, just resumed, the rest of the moves a load handed them over with (see
    /// [`PendingMove`]), unless something newer moves them by now.
    pub(super) fn send_pending_moves(&mut self, voices: &[VoiceId]) {
        if self.pending_moves.is_empty() {
            return;
        }
        let (due, kept) =
            std::mem::take(&mut self.pending_moves).into_iter().partition(|(v, _)| voices.contains(v));
        self.pending_moves = kept;
        for (voice, m) in due {
            let ramp = match m {
                PendingMove::Pan(..) => Held::Pan,
                PendingMove::Speed(..) => Held::Speed,
            };
            let moves = self.fading.iter().flat_map(|f| &f.moves);
            if moves.filter(|m| m.voice == voice && m.ramp == ramp).any(|m| !m.over) {
                m.send(voice, &mut self.engine);
            }
        }
    }

    /// What the stopwatch cues among `fired` do to the show's stopwatches, and when.
    fn watches_of(&self, fired: &[(CueId, Instant)]) -> Vec<(String, StopwatchAction, Instant)> {
        (fired.iter())
            .filter_map(|&(id, at)| match &self.show.cue(id)?.kind {
                CueKind::Stopwatch(w) => Some((w.stopwatch.clone()?, w.action, at)),
                _ => None,
            })
            .collect()
    }

    /// The stopwatch and bus cues a load passed act once it plays (whatever played it on: a GO, a resume), see
    /// [`HeldEffects`].
    pub(super) fn release_held_effects(&mut self, now: Instant) {
        if !self.held_effects.as_ref().is_some_and(|held| self.go_plays(held.go)) {
            return;
        }
        let Some(held) = self.held_effects.take() else { return };
        let late = now.saturating_duration_since(held.since);
        for (watch, action, at) in held.watches {
            self.stopwatch(&watch, action, at + late);
        }
        let mut fading = std::mem::take(&mut self.fading);
        self.play_bus_log(&held.busses, held.go, &mut fading);
        self.fading = fading;
    }

    /// A start at a time: what the cues a fast-forward fired (`fired`, with when) do to the cues that ran already
    /// (fading out the others; volume, pan, rate and reset cues, stops, pauses, jumps and loop exits on them), done to
    /// these now as far as it would have come by now: a fade over by now is done at once, one part-way takes the rest
    /// of its time. As part of the GO `go`; the chains of the cues on the way are the fast-forward's, as are the ducks,
    /// of which [`Runner::hand_over`] brings those that last.
    fn replay_on_live(&mut self, fired: &[(CueId, Instant)], go: u64, now: Instant) {
        for &(id, at) in fired {
            let Some(cue) = self.show.cue(id).cloned() else { continue };
            let late = now.saturating_duration_since(at);
            let left = |d: f64| (d - late.as_secs_f64()).max(0.0);
            if let Some(mut effect) = self.effect_on_others(&cue) {
                effect.fade = left(effect.fade);
                if effect.effect == OthersAction::FadeOut {
                    self.fade_others(&cue, &effect, now, go);
                }
            }
            match &cue.kind {
                // See `play_bus_log`.
                CueKind::Volume(f) if f.fades_bus().is_some() => {}
                CueKind::Volume(f) => {
                    let hit = self.hit(id, &f.targets);
                    let (duration, voices) = self.apply_volume(&hit, f, Some(id), now, late);
                    self.fading_for(id, now, go, duration, voices);
                }
                CueKind::Pan(p) => {
                    let hit = self.hit(id, &p.targets);
                    let d = left(p.duration);
                    let voices = self.apply_pan(&hit, p.pan, p.relative, secs(d), &p.curve);
                    let duration = self.moving(&voices, d);
                    self.fading_for(
                        id,
                        now,
                        go,
                        duration,
                        voices.into_iter().map(|v| (v, Held::Pan)).collect(),
                    );
                }
                CueKind::Rate(r) => {
                    let hit = self.hit(id, &r.targets);
                    let d = left(r.duration);
                    let set = SpeedSet { rate: r.rate, transpose: r.transpose };
                    let voices = self.apply_rate(&hit, set, r.relative, secs(d), &r.curve);
                    let duration = self.moving(&voices, d);
                    let voices = voices.into_iter().map(|v| (v, Held::Speed)).collect();
                    self.fading_for(id, now, go, duration, voices);
                }
                CueKind::Reset(r) => {
                    let hit = self.hit(id, &r.targets);
                    let d = left(r.duration);
                    let voices = self.apply_reset(&hit, secs(d));
                    let moved: Vec<VoiceId> = voices.iter().map(|(v, _)| *v).collect();
                    let duration = self.moving(&moved, d);
                    self.fading_for(id, now, go, duration, voices);
                }
                CueKind::StartStop(c) if c.action == StartStopAction::Stop => {
                    let hit = self.hit(id, &c.targets);
                    self.stop_hit(&hit, Some(id));
                }
                CueKind::Pause(c) => {
                    let hit = self.hit(id, &c.targets);
                    self.pause_hit(&hit, c.action, now);
                }
                CueKind::Position(c) => {
                    let hit = self.hit(id, &c.targets);
                    // Where a jump to a time would be by now; one by a time is the same from where the cue is now.
                    let to = match c.to {
                        PositionTo::Absolute { secs } => {
                            PositionTo::Absolute { secs: secs + late.as_secs_f64() }
                        }
                        to => to,
                    };
                    let crossfade =
                        self.engine.frames(Duration::from_secs_f64(c.crossfade_ms.clamp(0.0, 1e4) / 1e3));
                    self.apply_position(&hit, to, crossfade, now);
                }
                CueKind::ExitLoop(d) => {
                    let hit = self.hit(id, &d.targets);
                    let ids = self.hit_cues(&hit);
                    self.exit_loops(&ids, d.exit);
                }
                _ => {}
            }
        }
    }

    /// The first item of a repeating playlist in the list's order starting again, with nothing else running in the
    /// fast-forward (see [`RepeatSkip`]).
    fn repeat_mark(&self) -> Option<RepeatMark> {
        // The newest: the item before may still fade out (of a list of one, it is the first item too).
        let first = (self.active.iter())
            .filter(|a| a.item.is_some_and(|i| i.step > 0 && i.step % i.count.max(1) == 0))
            .max_by_key(|a| a.item.map(|i| i.step))?;
        let (cue, item) = (first.cue, first.item?);
        let CueKind::Playlist(p) = &self.show.cue(cue)?.kind else { return None };
        let only = self.active.iter().all(|a| a.cue == cue && a.paused_at.is_none())
            && self.timers.iter().all(|t| t.cue == cue && t.owner == cue && t.paused.is_none())
            && self.fading.is_empty()
            && self.group_follows.is_empty()
            && self.ducks.iter().all(|d| d.by == cue);
        let voices = self.forward.as_deref()?.voice_count();
        (p.looping && only && voices == self.active.len()).then_some(RepeatMark {
            cue,
            step: item.step,
            count: item.count,
            at: first.started?,
            active: self.active.len(),
            timers: self.timers.len(),
        })
    }

    /// When the next timer runs out or a fade or wait ends, of those that run.
    fn next_due(&self) -> Option<Instant> {
        let timers = self.timers.iter().filter(|t| t.paused.is_none()).map(|t| t.at);
        let fades = self.fading.iter().filter(|f| f.paused_at.is_none()).map(|f| f.started + f.duration);
        timers.chain(fades).min()
    }
}
