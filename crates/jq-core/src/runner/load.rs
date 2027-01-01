//! Loading a cue at a time: a fast-forward plays it without sound, and what is left running then goes to the engine.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use jq_engine::{AudioBuffer, Curve, EffectId, EngineError, Held, LoopExit, Ramp, VoiceId, VoiceOut};
use jq_i18n::Detail;
use jq_show::{CueId, CueKind, OthersAction, StartStopAction, StopwatchAction};

use super::active::{Active, ChainOf, Fading, GroupFollow, Seeks, Timer, TimerKind, Way};
use super::standby::ready_at;
use super::start::START_WAIT;
use super::triggers::Begin;
use super::ways::{Course, FadeIn, Leaving, Ways};
use super::{Runner, frames_of, secs, time_of};
use crate::ducks::Duck;
use crate::effects;
use crate::faders::{BusLog, Faders};
use crate::forward::{Handover, VirtualEngine, Voices};
use crate::loader::{BufferCache, Hold, MediaLoader};
use crate::notice::{CueName, LoadRefusal, Notice};
use crate::order::Order;
use crate::parts;

/// The longest time a cue can be loaded at (a day).
const MAX_LOAD_AT: f64 = 86_400.0;
/// Steps of a fast-forward at most (a timer, a fade's end or a voice's report each): more and its cues start each
/// other without end.
const MAX_FORWARD_STEPS: usize = 1_000_000;
/// Of those at most without any time passing.
const MAX_STEPS_AT_ONCE: usize = 10_000;

/// What runs, set aside while a fast-forward plays (see [`Runner::load_at`]), or what the fast-forward left running.
struct Aside {
    active: Vec<Active>,
    /// (Nothing rings on in a fast-forward.)
    tails: Vec<Active>,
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
    pending_moves: Vec<(VoiceId, PendingMove)>,
}

impl Aside {
    fn take(r: &mut Runner) -> Self {
        Self {
            active: std::mem::take(&mut r.active),
            tails: std::mem::take(&mut r.tails),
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
            pending_moves: std::mem::take(&mut r.pending_moves),
        }
    }

    /// Back as it was.
    fn put_back(self, r: &mut Runner) {
        (r.active, r.timers, r.fading, r.group_follows, r.orders, r.notices) =
            (self.active, self.timers, self.fading, self.group_follows, self.orders, self.notices);
        r.tails = self.tails;
        r.ducks.put_back(self.ducks);
        r.faders = self.faders;
        (r.playhead, r.last_list_go, r.repeat_done, r.endless) =
            (self.playhead, self.last_list_go, self.repeat_done, self.endless);
        r.pending_moves = self.pending_moves;
    }

    /// All its times later by `by` (see [`RepeatSkip`]).
    fn shift(&mut self, by: Duration) {
        for a in &mut self.active {
            a.begins += by;
            for at in [&mut a.started, &mut a.frame_at, &mut a.seeks.since, &mut a.paused_at] {
                *at = at.map(|at| at + by);
            }
            if let Some(left) = &mut a.fade_left {
                left.since = left.since.map(|at| at + by);
            }
            a.live_effects.shift(by);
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
        for f in self.fading {
            // What the same cue does to those that ran already (see `Runner::replay_on_live`): it runs only once.
            let is_it = |own: &Fading| {
                (own.cue, own.go, own.paused_at.is_some()) == (f.cue, f.go, f.paused_at.is_some())
            };
            let same = r.fading.iter().position(is_it).map(|i| r.fading.remove(i));
            r.fading.push(match same {
                Some(own) => f.with(own, r.now),
                None => f,
            });
        }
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
/// [`crate::order::Order::jump`]). Not one of a playlist whose items have triggers: what those start on the way is part of
/// what the time leaves, and some start something only on a certain pass.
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
    fn send(self, voice: VoiceId, engine: &mut dyn Voices, a_second: u32) {
        let _ = match self {
            Self::Pan(to, frames, curve) => engine.pan_to(voice, to, time_of(frames, a_second), curve),
            Self::Speed(rate, pitch, frames, curve) => {
                engine.speed_to(voice, rate, pitch, time_of(frames, a_second), curve)
            }
        };
    }
}

/// How [`Runner::place`] starts a voice.
pub(super) struct Placing<'a> {
    /// Paused, whatever it was.
    pub(super) paused: bool,
    /// Reverbs of voices started before it that the runner does not count yet.
    pub(super) reverbs: usize,
    /// The same of voices with a stretcher.
    pub(super) stretched: usize,
    /// The reverbs that are off for want of room, whatever room there is; `None`: as there is room.
    pub(super) dry: Option<&'a [EffectId]>,
    /// It comes in with a short blend, as in the middle of something.
    pub(super) blend: bool,
    /// It begins only then, as a trigger has started it.
    pub(super) begin: Option<Begin>,
}

/// Files as a fast-forward needs them: their length only.
struct Lengths(HashMap<PathBuf, f64>);

impl MediaLoader for Lengths {
    fn load(&self, path: &std::path::Path, rate: u32, _: Hold) -> Result<AudioBuffer, Detail> {
        let secs = self.0.get(path).copied().ok_or(Detail::MediaCorrupt)?;
        let frames = frames_of(secs, f64::from(rate));
        Ok(AudioBuffer::streamed(rate, Arc::new(jq_engine::stream::StreamData::new(frames))))
    }
}

/// What the cues a load passed on its way did to what is not theirs alone, stopwatches and busses. It is done once the
/// load plays on: to the stopwatches as long after that as it was before the time it was loaded at, to the busses as
/// if it had just come to where it is by that time.
pub(super) struct HeldEffects {
    /// The load's GO.
    pub(super) go: u64,
    /// The seconds after its GO it was loaded at.
    pub(super) secs: f64,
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
    /// load (`start` false) or playing. OSC and MIDI cues on the way send nothing. Whether it was not refused.
    pub(super) fn load_at(&mut self, id: CueId, secs_ago: f64, start: bool, now: Instant) -> bool {
        let Some(cue) = self.show.cue(id) else {
            self.notices.push(Notice::CueGone);
            return false;
        };
        let name = CueName::of(&self.show, cue);
        let refuse = |r: &mut Self, why| {
            r.notices.push(Notice::LoadRefused { cue: name.clone(), why });
            false
        };
        let Some(index) = self.show.index_of(id) else { return refuse(self, LoadRefusal::NotInList) };
        if cue.disarmed {
            self.notices.push(Notice::Disarmed { cue: name });
            return false;
        }
        // The load before ends first: the cue may be one it holds.
        if self.loaded.is_some() {
            self.mirror.note_load(false);
            self.drop_load();
        }
        if self.is_running_tree(id) {
            if !self.mirror.obeys() {
                return refuse(self, LoadRefusal::Running);
            }
            self.end_as_there(id, now);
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
        // What happens in it depends on nothing that runs. (If it is refused, no playlist has started.)
        self.mirror.count_as_told();
        let call = self.mirror.call.take();
        let (begun, orders) = (self.mirror.begun.clone(), self.mirror.orders.clone());
        self.fired.clear();
        self.bus_log = BusLog::default();
        self.go_on(index, t0, go, true);
        let mut settled = false;
        let mut stands = (0, 0);
        for _ in 0..MAX_FORWARD_STEPS {
            let Some(virtual_engine) = self.forward.as_deref_mut() else { break };
            let clock = virtual_engine.clock();
            stands = if stands.0 == clock { (clock, stands.1 + 1) } else { (clock, 0) };
            if stands.1 > MAX_STEPS_AT_ONCE {
                break;
            }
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
        busses.finish(virtual_engine.clock(), until);
        let mut played = Aside::take(self);
        for f in &mut played.fading {
            if let Some(bus) = &mut f.bus {
                bus.id = bus.id.filter(|id| played.faders.get(&bus.bus).last.id == *id);
                bus.loaded = true;
            }
            for chain in &mut f.chains {
                chain.loaded = matches!(chain.of, ChainOf::Bus(_));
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
        self.mirror.call = call;
        if !settled {
            (self.mirror.begun, self.mirror.orders) = (begun, orders);
            return refuse(self, LoadRefusal::Endless);
        }
        // A cue runs at most once at a time: what the time leaves running must not run already.
        let mut clashing = (played.active.iter().map(|a| a.cue))
            .chain(played.fading.iter().map(|f| f.cue))
            .chain(played.timers.iter().filter(|t| t.runs()).map(|t| t.cue))
            .chain(played.group_follows.iter().map(|f| f.group));
        if self.mirror.obeys() {
            for cue in clashing.collect::<Vec<_>>() {
                if self.is_running_tree(cue) {
                    self.end_as_there(cue, now);
                }
            }
        } else if let Some(cue) = clashing.find(|cue| self.is_running_tree(*cue)) {
            (self.mirror.begun, self.mirror.orders) = (begun, orders);
            if let Some(cue) = self.show.cue(cue).map(|cue| CueName::of(&self.show, cue)) {
                self.notices.push(Notice::LoadRefused { cue, why: LoadRefusal::Running });
            }
            return false;
        }
        self.mirror.note_load(true);
        self.mirror.note_begun(&begun);
        let watches = self.watches_of(&fired);
        let before = start.then(|| self.moment());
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
            self.hold_effects();
            for (watch, action, at) in watches {
                self.stopwatch(&watch, action, at);
            }
            self.last_list_go = Some((go, id));
            if let Some(before) = before {
                self.note_undo(go, before);
            }
        } else {
            self.loaded = Some((go, id));
            self.held_effects = Some(HeldEffects { go, secs: secs_ago, since: now, watches, busses });
            let held = self.cues_of_gos(&[go]);
            self.set_paused(Some(&held), true, now);
            self.set_playhead(index);
        }
        self.arm();
        true
    }

    /// Lets go of the load there is, and ends what it holds, unless that plays by now (resumed some other way).
    pub(super) fn drop_load(&mut self) {
        if let Some((go, _)) = self.loaded.take()
            && !self.go_plays(go)
        {
            self.remove_go(go);
            self.held_effects = None;
        }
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
        // Of the voices handed over so far.
        let (mut reverbs, mut stretched) = (0, 0);
        for h in virtual_engine.hand_over() {
            let id = h.id;
            // A live input is itself, as is the silence of a timecode cue: there is no file.
            let file = match h.file.as_os_str().is_empty() {
                true => None,
                false => match self.cache.get_now(&h.file) {
                    Ok((file, _)) => Some(file),
                    Err(error) => {
                        let of = played.active.iter().find(|a| a.voice == id);
                        if let Some((a, cue)) = of.and_then(|a| Some((a, self.show.cue(a.cue)?))) {
                            let item = a.item.map(|item| item.file + 1);
                            self.notices.push(Notice::CueFailed {
                                cue: CueName::of(&self.show, cue),
                                item,
                                error,
                            });
                        }
                        continue;
                    }
                },
            };
            let Some(a) = played.active.iter_mut().find(|a| a.voice == id) else { continue };
            let how = Placing { paused: !start, reverbs, stretched, dry: None, blend: false, begin: None };
            let Ok(voice) = self.place(h, file, a, how) else { continue };
            reverbs += effects::reverbs(&a.effects);
            stretched += usize::from(a.stretched);
            voices.insert(id, voice);
        }
        played.active.retain(|a| voices.values().any(|v| *v == a.voice));
        let started: Vec<(CueId, VoiceId)> = played.active.iter().map(|a| (a.cue, a.voice)).collect();
        for f in &mut played.fading {
            for m in &mut f.moves {
                if let Some(v) = voices.get(&m.voice) {
                    m.voice = *v;
                }
            }
            for chain in &mut f.chains {
                if let ChainOf::Voice(voice) = &mut chain.of
                    && let Some(v) = voices.get(voice)
                {
                    *voice = *v;
                }
            }
        }
        played.join(self);
        // Part-way where they move.
        self.sync_effects();
        for (id, voice) in started {
            self.tell_dry_reverbs(id, voice);
            self.tell_unheard(id);
            self.tell_dry(id);
        }
    }

    /// Starts the voice `h` on the engine where it is, playing from `file` (none for a live input), and enters it in its
    /// record `a`.
    pub(super) fn place(
        &mut self,
        mut h: Handover,
        file: Option<Arc<AudioBuffer>>,
        a: &mut Active,
        how: Placing,
    ) -> Result<VoiceId, EngineError> {
        let mut p = h.params;
        let needs = p.pitch != p.rate || h.speed.is_some_and(|(rate, pitch, ..)| pitch != rate);
        // (What another runner told has one there.)
        a.stretched = needs && (how.dry.is_some() || self.has_stretcher(a.cue, how.stretched));
        if needs && !a.stretched {
            a.unstretched = true;
            p.pitch = p.rate;
            if let Some((rate, pitch, ..)) = &mut h.speed {
                *pitch = *rate;
            }
            self.tell_unstretched(a.cue);
        }
        if let Some(file) = file {
            // In place of its stand-in, arranged the same way.
            p.buffer = parts::rearranged(&p.buffer, file);
        }
        p.paused |= how.paused;
        p.begin_at = how.begin.map(|begin| begin.frame);
        p.wait_frames = self.engine.frames(START_WAIT) as usize;
        let loading = !ready_at(&p.buffer, p.start);
        let around = p.loops.iter().find(|region| p.gap > 0 && region.end > p.start);
        let (frame, gap) = (around.map_or(p.start, |region| region.end), around.map(|_| p.gap));
        let (paused, repeated) = (p.paused, p.repeated);
        p.effects = effects::params(&a.live_effects.over(&a.chain), |bus| self.slots.slot_of(bus));
        let ducked = self.ducks.wanted(a.cue, a.go, &a.busses, a.ducked);
        (p.duck, p.feeds, p.obeys) = (ducked.gain, ducked.feeds, ducked.obeys);
        let dry = match how.dry {
            None => self.fit_reverbs(a.cue, &mut p.effects, how.reverbs),
            Some(dry) => {
                let others = self.reverbs_running() + how.reverbs;
                // (All others count as there already.)
                let told: Vec<_> = p.effects.iter().filter(|own| !dry.contains(&own.id)).copied().collect();
                self.reverb_budget().fit(&mut p.effects, &told, dry, others)
            }
        };
        let effects = p.effects.clone();
        if let Some(sender) = &mut a.timecode {
            p.timecode = Some(self.first_timecode(sender, a.start_frame, self.now));
        }
        let sends = if let VoiceOut::Busses(sends) = &p.out { *sends } else { a.sends };
        let begins = how.begin.map_or(self.now, |begin| begin.at);
        let (rate, pitch) = (h.speed.map(|(rate, ..)| rate), h.speed.map(|(_, pitch, ..)| pitch));
        let mut ways = Ways::new(h.id, p.gain, p.pan, (p.rate, p.pitch), sends, paused, begins);
        ways.gain = Course { ramp: h.envelope, held: h.envelope_held };
        ways.stop = h.stop;
        ways.fade_in = FadeIn { frames: p.fade_in_frames, at: p.fade_in_at };
        let rest = |from: f32, to: Option<f32>, way: Option<(u32, Curve)>, held: bool| {
            let mut ramp = Ramp::constant(from);
            if let (Some(to), Some((frames, curve))) = (to, way) {
                ramp.start(to, frames, curve);
            }
            Course { ramp, held }
        };
        let speed_way = h.speed.map(|(_, _, frames, curve)| (frames, curve));
        ways.pan = rest(
            p.pan,
            h.pan.map(|((to, _), _)| to),
            h.pan.map(|((_, left), curve)| (left, curve)),
            h.pan_held,
        );
        ways.rate = rest(p.rate, rate, speed_way, h.speed_held);
        ways.pitch = rest(p.pitch, pitch, speed_way, h.speed_held);
        ways.sends =
            h.sends.iter().map(|send| (send.slot, Course { ramp: send.gain, held: send.held })).collect();
        ways.leaving = Leaving {
            at_mark: matches!(h.exits.first(), Some(LoopExit::AtNextMark { .. })),
            stop: h.stop_on_exit,
        };
        a.triggers_told = p.triggers_from;
        // Resumed from a pause it comes in without a click.
        p.paused |= how.blend;
        let voice = self.engine.play(p)?;
        self.ways.begin(ways.of_voice(voice));
        self.follow_from_start(voice, a.stretched);
        let engine = &mut self.engine;
        let _ = engine.set_envelope(voice, h.envelope, h.stop);
        let _ = engine.hold_fade(voice, h.envelope_held);
        let _ = engine.set_trim(voice, h.trim);
        // On their own ways, a paused voice's too: the engine knows where they go, as the runner does, so an edit
        // moves only the send it is about.
        for send in &h.sends {
            let _ = engine.set_send_ramp(voice, send.slot, send.gain);
            let _ = engine.hold_send(voice, send.slot, send.held);
        }
        for exit in &h.exits {
            let _ = engine.exit_loop(voice, *exit, false, h.stop_on_exit);
        }
        if how.blend && !paused {
            let _ = engine.resume(voice);
        }
        // The rest of its other moves; a paused voice would take them at once, so it gets them when it is resumed.
        let moves =
            (h.pan.map(|((pan, frames), curve)| PendingMove::Pan(pan, frames, curve))).into_iter().chain(
                h.speed.map(|(rate, pitch, frames, curve)| PendingMove::Speed(rate, pitch, frames, curve)),
            );
        if paused {
            self.pending_moves.extend(moves.map(|m| (voice, m)));
        } else {
            let a_second = self.engine.config().sample_rate;
            moves.for_each(|m| m.send(voice, &mut self.engine, a_second));
        }
        // (A move of its own would end that.)
        let _ = self.engine.hold_pan(voice, h.pan_held);
        let _ = self.engine.hold_speed(voice, h.speed_held);
        (a.voice, a.frame, a.gap, a.loading, a.pass, a.frame_at) = (voice, frame, gap, loading, h.pass, None);
        (a.seeks, a.repeated) = (Seeks::default(), repeated);
        (a.ducked, a.effects, a.dry) = (ducked, effects, dry);
        a.live_effects.anew(self.now);
        Ok(voice)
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
            let a_second = self.engine.config().sample_rate;
            let moves = |f: &&Fading| f.moves.iter().any(|m| m.voice == voice && m.ramp == ramp && !m.over);
            let Some(stands) = self.fading.iter().find(moves).map(|f| f.paused_at.is_some()) else {
                continue;
            };
            self.send(|e| {
                m.send(voice, e, a_second);
                match ramp {
                    _ if !stands => Ok(()),
                    Held::Pan => e.hold_pan(voice, true),
                    _ => e.hold_speed(voice, true),
                }
            });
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
        self.load_sends(held.go);
        for (watch, action, at) in held.watches {
            self.stopwatch(&watch, action, at + late);
        }
        let mut fading = std::mem::take(&mut self.fading);
        self.play_bus_log(&held.busses, held.go, &mut fading);
        self.fading = fading;
    }

    /// A start at a time: what the cues a fast-forward fired (`fired`, with when) do to the cues that ran already
    /// (fading out the others; volume, pan, rate, effect and reset cues, stops, pauses, jumps and loop exits on
    /// them), done to these now as far as it would have come by now: a fade over by now is done at once, one part-way
    /// takes the rest of its time. As part of the GO `go`; the chains of the cues on the way are the fast-forward's,
    /// as are the ducks, of which [`Runner::hand_over`] brings those that last.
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
                CueKind::Effect(f) if f.fades_bus().is_some() => {}
                // The fast-forward has started them.
                CueKind::StartStop(c) if c.action == StartStopAction::Start => {}
                CueKind::ExitLoop(d) => {
                    let ids = self.hit_cues(&self.hit(id, &d.targets));
                    self.exit_loops(&ids, d.exit);
                }
                _ => {
                    self.act_on_running(&cue, now, go, late);
                }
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
        let list = self.show.cue(cue).filter(|list| list.triggers().next().is_none())?;
        let CueKind::Playlist(p) = &list.kind else { return None };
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

    /// When the next timer runs out, a fade or wait ends, of those that run, or a group is over whose next cue waits for
    /// the next tick (one that is empty, or whose cues take no time).
    fn next_due(&self) -> Option<Instant> {
        let timers = self.timers.iter().filter(|t| t.paused.is_none()).map(|t| t.at);
        let fades = self.fading.iter().filter(|f| f.paused_at.is_none()).map(|f| f.started + f.duration);
        let over = self.group_follows.iter().filter(|f| !self.is_running_inside(f.group)).map(|f| f.last);
        timers.chain(fades).chain(over).min()
    }
}
