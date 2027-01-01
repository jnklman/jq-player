//! What the runner keeps of what runs: the voices of cues ([`Active`]), fades ([`Fading`]) and timers ([`Timer`]).

use std::time::{Duration, Instant};

use jq_engine::{
    AudioBuffer, EffectId, EffectParams, Held, LoopPass, LoopRegion, Sends, TriggerCursor, VoiceId,
    db_to_gain,
};
use jq_show::{BusSend, CueId, CueKind, Effect, FollowWhen, PlaylistItem, Repeat, SILENCE_DB, Show, Speed};

use super::playlist::item_offset_pan;
use super::start::StartFrom;
use super::state::ItemState;
use super::timecode::Sender;
use super::triggers::VoiceTrigger;
use super::{MAX_SECS, secs};
use crate::busses::LiveSend;
use crate::ducks::Ducked;
use crate::effects::{self, live::LiveEffects};
use crate::faders::Faders;
use crate::mirror::VoiceName;

pub(super) struct Fading {
    pub(super) cue: CueId,
    pub(super) started: Instant,
    pub(super) duration: Duration,
    pub(super) paused_at: Option<Instant>,
    /// What a volume, pan, rate or reset cue moves; a pause holds those
    /// moves, a stop ends them where they are.
    pub(super) moves: Vec<Move>,
    /// What a cue that fades a bus moves (it has no `moves`).
    pub(super) bus: Option<BusMove>,
    /// The chains in which an effect or reset cue moves effects.
    pub(super) chains: Vec<ChainMove>,
    /// The GO it belongs to.
    pub(super) go: u64,
}

impl Fading {
    /// It and `other`, another part of what the same cue does, as one that runs until both are over.
    pub(super) fn with(mut self, other: Self, now: Instant) -> Self {
        let elapsed = |f: &Self| f.paused_at.unwrap_or(now).saturating_duration_since(f.started);
        let left = other.duration.saturating_sub(elapsed(&other));
        self.duration = self.duration.max(elapsed(&self) + left);
        self.moves.extend(other.moves);
        self.chains.extend(other.chains);
        self
    }

    /// It still has something to move. A cue that waits has nothing, and runs its time. `voice` gives those that count.
    pub(super) fn goes_on<'a>(&self, faders: &Faders, voice: impl Fn(VoiceId) -> Option<&'a Active>) -> bool {
        let moves = |chain: &ChainMove| match &chain.of {
            ChainOf::Voice(id) => voice(*id).is_some_and(|a| a.live_effects.has(chain.id)),
            ChainOf::Bus(bus) => chain.loaded || faders.effects(bus).is_some_and(|live| live.has(chain.id)),
        };
        match &self.bus {
            Some(bus) => !bus.is_over(faders),
            None => {
                (self.moves.is_empty() && self.chains.is_empty())
                    || self.moves.iter().any(|m| !m.over && voice(m.voice).is_some())
                    || self.chains.iter().any(moves)
            }
        }
    }
}

/// Effects of one chain moved by a running cue.
#[derive(Clone, Debug)]
pub(super) struct ChainMove {
    pub(super) of: ChainOf,
    /// The number of the move (see [`crate::effects::live::LiveEffects`]).
    pub(super) id: u64,
    /// As [`BusMove::loaded`].
    pub(super) loaded: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) enum ChainOf {
    Voice(VoiceId),
    Bus(String),
}

/// The fader of a bus moved by a running cue.
#[derive(Clone, Debug)]
pub(super) struct BusMove {
    pub(super) bus: String,
    /// The number of the move (see [`Faders`]), or that of the fast-forward while `loaded`; `None`: it is over.
    pub(super) id: Option<u64>,
    /// Of a load that does not play yet: it moves nothing so far (see [`super::HeldEffects`]).
    pub(super) loaded: bool,
}

impl BusMove {
    /// Something newer moved the fader, or the bus is gone.
    fn is_over(&self, faders: &Faders) -> bool {
        self.id.is_none_or(|id| !self.loaded && faders.get(&self.bus).last.id != id)
    }

    /// The bus, if it moves its fader now.
    pub(super) fn moving(&self, faders: &Faders) -> Option<&str> {
        (!self.loaded && !self.is_over(faders)).then_some(&self.bus)
    }
}

/// A voice's level, balance, speed or one of its sends moved by a running cue.
#[derive(Clone, Copy)]
pub(super) struct Move {
    pub(super) voice: VoiceId,
    pub(super) ramp: Held,
    /// Something newer moves it now (see [`super::Runner::take_over`]).
    pub(super) over: bool,
}

/// The cue that starts at another one's end, or some time after it.
#[derive(Clone, Copy, Debug)]
pub(super) struct Next {
    pub(super) cue: CueId,
    pub(super) wait: Duration,
}

/// The cue after a group "at its end" (or later).
#[derive(Clone, Copy)]
pub(super) struct GroupFollow {
    pub(super) group: CueId,
    pub(super) next: Next,
    pub(super) go: u64,
    /// When the last thing in the group started or ended (as due, see
    /// [`super::CATCH_UP`]): the group's end once nothing in it runs.
    pub(super) last: Instant,
}

pub(super) struct Active {
    pub(super) cue: CueId,
    pub(super) voice: VoiceId,
    /// Where it is heard ([`Show::heard_sends`]), as the cue says now, or said last if it is deleted.
    pub(super) busses: Vec<BusSend>,
    /// Sends a volume cue set, in place of those in `busses`; the next playlist item starts there. A send in a fade is
    /// where that goes.
    pub(super) live_sends: Vec<LiveSend>,
    /// Both together as the engine was told: of a send in a fade, where that goes.
    pub(super) sends: Sends,
    /// The sends that move by themselves, or did.
    pub(super) send_ways: Vec<SendWay>,
    pub(super) fade_out: f64,
    pub(super) start_frame: usize,
    pub(super) end_frame: usize,
    pub(super) loop_mode: Repeat,
    pub(super) loops: Vec<LoopRegion>,
    /// Loops that repeat until left (vamps, or an endless loop). A
    /// counted loop is not one: it can be left early only while it has
    /// passes left (see [`Active::counted_left`]).
    pub(super) open_loops: usize,
    /// Loops this voice was told to leave so far.
    pub(super) exits: usize,
    /// The counted loop over the range was left early: it ends after the
    /// pass it is on, which is now its last.
    pub(super) cut_short: bool,
    pub(super) started: Option<Instant>,
    /// When it was started, or begins if it `waits` for that (what a trigger starts, see [`super::triggers`]).
    pub(super) begins: Instant,
    pub(super) waits: bool,
    /// See [`super::Runner::goto_depth`]: as it was started.
    pub(super) depth: u32,
    /// What it starts on its way, and how far the engine has told of that; `None`: by where it is.
    pub(super) triggers: Vec<VoiceTrigger>,
    pub(super) triggers_told: Option<TriggerCursor>,
    /// The file's part at the start is still being read (see
    /// [`jq_engine::VoiceParams::wait_frames`]); cleared once it plays.
    pub(super) loading: bool,
    pub(super) frame: usize,
    pub(super) gain: f32,
    pub(super) looping: bool,
    /// The loop played through and the pass, as the engine last reported.
    pub(super) pass: Option<LoopPass>,
    /// In the silence after a pass: file frames until the next one.
    pub(super) gap: Option<usize>,
    /// How far the time that runs on through loops is ahead of `frame` (see [`jq_engine::VoiceParams::repeated`]).
    pub(super) repeated: i64,
    /// The loops are the cue's vamps (else one loop over the range).
    pub(super) vamps: bool,
    /// Cue to fire when this one ends by itself.
    pub(super) follow: Option<Next>,
    /// Cue to fire at the engine's `NearEnd`, and the lead in seconds.
    pub(super) near_end: Option<(CueId, f64)>,
    /// Cues to fire when the voice leaves a loop an exit-loop cue released.
    pub(super) on_exit: Vec<OnExit>,
    /// What this voice plays, of a live cue.
    pub(super) live: Option<LiveVoice>,
    /// It is the silence of a timecode cue.
    pub(super) silent: bool,
    /// The timecode it sends, or would if it were its turn.
    pub(super) timecode: Option<Sender>,
    /// Playlist item this voice plays.
    pub(super) item: Option<Item>,
    /// That item as it was when it was taken out of the list: undone, it is there again.
    pub(super) taken_out: Option<Box<PlaylistItem>>,
    /// Start the next playlist item when this one ends by itself.
    pub(super) continues: bool,
    /// It did until a stop or fade-out ended the playlist: kept after all
    /// ([`Active::keep`]), it goes on.
    pub(super) continued: bool,
    /// Volume a "fade to" set (as a cue volume, before normalization and
    /// limits); the next playlist item starts there.
    pub(super) level: Option<f64>,
    /// Pan a pan cue set; the next playlist item starts there.
    pub(super) pan_set: Option<f64>,
    /// `pan_set` came from relative steps only (keys, OSC `…/relative`): the next playlist item starts that far from
    /// its own pan instead of at it.
    pub(super) pan_offset: bool,
    /// Balance as the engine last reported it.
    pub(super) pan_now: f32,
    /// Rate and transposition a rate cue set (each `None` = the cue's own);
    /// the next playlist item starts there.
    pub(super) speed_set: SpeedSet,
    /// The rate of `speed_set` came from relative steps only: the next playlist item starts that far from its own
    /// rate instead of at it.
    pub(super) rate_offset: bool,
    /// The cue's own speed settings as last applied (live edits compare
    /// against it, like `pan`).
    pub(super) speed: Speed,
    /// Rate and pitch as the engine last reported them.
    pub(super) rate_now: f32,
    pub(super) pitch_now: f32,
    /// The rate changed while playing: times are counted from the position
    /// instead of the clock.
    pub(super) speed_moved: bool,
    /// When `frame` was right (see [`super::clock`]).
    pub(super) frame_at: Option<Instant>,
    pub(super) seeks: Seeks,
    /// Fading out to a stop (fade out, FADE ALL, panic, exclusive): a reset
    /// leaves it alone, or it would undo the stop.
    pub(super) stopping: bool,
    /// The time left of that fade; `None` without one (or with the short
    /// blend of a hard stop).
    pub(super) fade_left: Option<FadeLeft>,
    /// What was ended where it was and not moved since; the engine tells the
    /// values ([`jq_engine::Event::Frozen`]).
    pub(super) frozen: Vec<Held>,
    /// Normalization offset of the file played (with the loudest part's
    /// level, see [`super::normalize_of`]).
    pub(super) normalize_db: f64,
    /// The loudest part's level when the voice started: its arrangement
    /// keeps it until the cue starts again, also through live edits.
    pub(super) part_db: f64,
    /// Level the voice was started with (see [`super::Runner::level_db`]); live
    /// edits become a trim relative to it.
    pub(super) base_db: f64,
    pub(super) trim_db: f64,
    pub(super) pan: f64,
    /// The GO (or direct start) this voice goes back to; what one GO starts
    /// is never "others" to itself (see [`super::Runner::affect_others`]).
    pub(super) go: u64,
    pub(super) paused_at: Option<Instant>,
    /// Fading out as one of the others of an exclusive cue, which the next
    /// one leaves alone.
    pub(super) excluded: bool,
    /// What the engine was told of how others duck it, and it them.
    pub(super) ducked: Ducked,
    /// Its chain of effects as the cue has it now, or had it last if it is deleted.
    pub(super) chain: Vec<Effect>,
    /// What effect cues made of it; the next playlist item starts there.
    pub(super) live_effects: LiveEffects,
    /// Both together as the engine was told (see [`super::Runner::sync_effects`]).
    pub(super) effects: Vec<EffectParams>,
    /// The reverbs in it (the engine's ids) that are off as there was no room for them (see [`crate::effects::Budget`]).
    pub(super) dry: Vec<EffectId>,
    /// There was no stretcher left for it, so its pitch follows its rate.
    pub(super) unstretched: bool,
    /// It has one, which it keeps until its end.
    pub(super) stretched: bool,
    /// What it plays is over and only the tail of its effects is left: it is one of the [`super::Runner`]'s `tails`.
    pub(super) rings: bool,
}

/// The jumps of a voice. What was read before one is heard for a while longer (with a stretcher up to 0.2 s), and reports from
/// before it may still come. Until it is heard, the voice stands at the place it jumps to.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Seeks {
    sent: u32,
    /// When the last one was sent, until it is heard.
    pub(super) since: Option<Instant>,
}

/// A jump not heard by then got lost (a full queue): the reports count again.
const SEEK_LOST: Duration = Duration::from_secs(1);

impl Seeks {
    pub(super) fn send(&mut self, at: Instant) {
        (self.sent, self.since) = (self.sent.wrapping_add(1), Some(at));
    }

    /// Takes a report of `at` with `heard` seeks behind it; false if it is of a place from before the last one.
    pub(super) fn arrive(&mut self, heard: u32, at: Instant) -> bool {
        let waits = |since: Instant| heard != self.sent && at.saturating_duration_since(since) < SEEK_LOST;
        if self.since.is_some_and(waits) {
            return false;
        }
        *self = Self { sent: heard, since: None };
        true
    }
}

impl Active {
    /// Until when its times have run by `now`: they stand while it is paused and until a jump is heard.
    pub(super) fn runs_until(&self, now: Instant) -> Instant {
        let until = self.paused_at.unwrap_or(now);
        self.seeks.since.map_or(until, |since| since.min(until))
    }

    /// Its times leave out the `wait` for a jump to be heard.
    pub(super) fn leave_out_wait(&mut self, wait: Duration) {
        self.started = self.started.map(|started| started + wait);
    }
}

/// What a voice leaves to be done once what it plays is over.
pub(super) struct Ended {
    pub(super) cue: CueId,
    pub(super) go: u64,
    /// See [`Active::follow`].
    pub(super) follow: Option<Next>,
    /// See [`Active::near_end`].
    pub(super) near_end: Option<(CueId, f64)>,
    /// See [`Active::on_exit`].
    pub(super) on_exit: Vec<OnExit>,
    /// The step of the playlist's next item, and what that takes over.
    pub(super) next: Option<(usize, Carry)>,
}

/// Time left of a fade-out to a stop, or of the move of a send; it stands
/// while the cue or the fade is paused.
#[derive(Clone, Copy, Debug)]
pub(super) struct FadeLeft {
    /// Left at `since`, or all along while the fade stands (`None`).
    pub(super) left: Duration,
    pub(super) since: Option<Instant>,
}

impl FadeLeft {
    pub(super) fn at(&self, now: Instant) -> Duration {
        self.left.saturating_sub(self.since.map_or(Duration::ZERO, |at| now.saturating_duration_since(at)))
    }

    /// Lets the fade stand or go on.
    pub(super) fn hold(&mut self, held: bool, now: Instant) {
        if held != self.since.is_none() {
            *self = Self { left: self.at(now), since: (!held).then_some(now) };
        }
    }
}

/// How the send of a voice to the bus in `slot` comes to its gain.
#[derive(Clone, Copy, Debug)]
pub(super) struct SendWay {
    pub(super) slot: usize,
    pub(super) way: Way,
}

#[derive(Clone, Copy, Debug)]
pub(super) enum Way {
    /// It moves for this long.
    Moves(FadeLeft),
    /// The engine was told (then) to end the move where it was; [`jq_engine::Event::Frozen`] tells where.
    Ends(Instant),
}

/// What the voice of a live cue plays.
pub(super) struct LiveVoice {
    /// The input's id. The cue may name another one by now, which it plays the next time.
    pub(super) input: String,
    /// The input had no slot in the engine, so nothing will ever be heard: the show has no such input, or too many.
    pub(super) lost: bool,
}

impl Active {
    /// What it is called where another runner plays the same.
    pub(super) fn name(&self) -> VoiceName {
        (self.cue, self.item.map(|item| item.step))
    }

    /// The reverbs of its chain that run, also one that is still fading out.
    pub(super) fn reverbs(&self, now: Instant) -> usize {
        let fades = |effect: &&EffectParams| {
            !effect.on && effects::has_reverb(effect) && self.live_effects.fades_off(effect.id, now)
        };
        effects::reverbs(&self.effects) + self.effects.iter().filter(fades).count()
    }

    /// It plays without this effect, as there was no room for it.
    pub(super) fn lacks(&self, effect: jq_show::EffectId) -> bool {
        self.dry.contains(&effects::id_of(effect))
    }

    /// Lets what moves of its effects stand while it is paused.
    pub(super) fn stand_effects(&mut self, now: Instant) {
        self.live_effects.stand(self.paused_at.is_some(), now);
    }

    /// The input (its id) that is to be heard with this voice.
    pub(super) fn input(&self) -> Option<&str> {
        self.live.as_ref().filter(|live| !live.lost).map(|live| live.input.as_str())
    }

    /// It has a rate, a position and loops to change: what comes in live has none, nor has a timecode cue.
    pub(super) fn plays_file(&self) -> bool {
        self.live.is_none() && !self.silent
    }

    /// It can be heard, so its level, pan and effects can be changed: a timecode cue cannot.
    pub(super) fn sounds(&self) -> bool {
        !self.silent
    }

    /// It lasts until it is stopped: a live or timecode cue without a duration.
    pub(super) fn is_endless(&self) -> bool {
        !self.plays_file() && self.end_frame >= AudioBuffer::ENDLESS
    }

    /// Where it is matters: not in a live input, which is always now, unless it has a duration.
    pub(super) fn has_place(&self) -> bool {
        self.silent || !self.is_endless()
    }

    pub(super) fn live_send(&self, bus: &str) -> Option<&LiveSend> {
        self.live_sends.iter().find(|live| live.own.bus == bus)
    }

    pub(super) fn set_live_send(&mut self, live: LiveSend) {
        self.live_sends.retain(|other| other.own.bus != live.own.bus);
        self.live_sends.push(live);
    }

    /// The time the move of the send to `slot` has left; none if it stands.
    pub(super) fn send_left(&self, slot: usize, now: Instant) -> Duration {
        let left = self.send_ways.iter().find_map(|way| match way.way {
            Way::Moves(left) if way.slot == slot => Some(left.at(now)),
            _ => None,
        });
        left.unwrap_or_default()
    }

    /// The engine has still to tell where it ended the move of the send to `slot`.
    pub(super) fn send_ends(&self, slot: usize) -> bool {
        self.send_ways.iter().any(|way| way.slot == slot && matches!(way.way, Way::Ends(_)))
    }

    /// `None`: the send stands.
    pub(super) fn set_send_way(&mut self, slot: usize, way: Option<Way>) {
        self.send_ways.retain(|way| way.slot != slot);
        self.send_ways.extend(way.map(|way| SendWay { slot, way }));
    }

    /// It is heard on the bus in `slot`, or may be: also on its way to silence there.
    pub(super) fn uses_slot(&self, slot: usize, now: Instant) -> bool {
        self.sends.gain(slot) > 0.0 || self.send_ends(slot) || !self.send_left(slot, now).is_zero()
    }

    /// The voice fades out to a stop over `d` from `now` on. A paused one
    /// ends at once.
    pub(super) fn fade_to_stop(&mut self, d: Duration, now: Instant) {
        self.stopping = true;
        self.fade_left =
            (!d.is_zero() && self.paused_at.is_none()).then_some(FadeLeft { left: d, since: Some(now) });
    }

    /// A fade-out or stop under way ends it within `d`.
    pub(super) fn ends_within(&self, d: Duration, now: Instant) -> bool {
        self.stopping
            && self.paused_at.is_none()
            && self.fade_left.is_none_or(|left| left.since.is_some() && left.at(now) <= d)
    }

    /// Told to end at once: only the short blend of that is still heard.
    pub(super) fn is_cut_off(&self) -> bool {
        self.stopping && self.fade_left.is_none() && !self.continues
    }

    /// It is told to end at once.
    pub(super) fn cut_off(&mut self) {
        (self.stopping, self.fade_left) = (true, None);
    }

    /// What it plays is over: gives what is to be done then, which is left out of it.
    pub(super) fn end(&mut self, now: Instant) -> Ended {
        let step = self.item.filter(|_| self.continues).map(|item| item.next());
        let next = step.map(|step| (step, self.carry(now)));
        (self.continues, self.continued) = (false, false);
        Ended {
            cue: self.cue,
            go: self.go,
            follow: self.follow.take(),
            near_end: self.near_end.take(),
            on_exit: std::mem::take(&mut self.on_exit),
            next,
        }
    }

    /// The fade-out to a stop is broken off: the voice plays on.
    pub(super) fn keep(&mut self) {
        (self.stopping, self.fade_left, self.excluded) = (false, None, false);
        self.continues |= std::mem::take(&mut self.continued);
    }

    /// What `repeated` is after a jump to the frame `to`: a jump within a later pass takes the time along.
    pub(super) fn repeated_at(&self, to: usize) -> i64 {
        let region = self.pass.filter(|pass| pass.pass > 1).and_then(|pass| self.loops.get(pass.index));
        let stays = region.is_some_and(|region| (region.start..region.end).contains(&to));
        if stays { self.repeated } else { 0 }
    }

    /// No next item follows any more.
    pub(super) fn end_items(&mut self) {
        self.continued |= std::mem::take(&mut self.continues);
    }

    /// The pass through the loop over the range, from 1.
    fn range_pass(&self) -> u32 {
        self.pass.map_or(1, |p| p.pass)
    }

    /// The counted loop over the range (vamps leave none) still has passes
    /// to come after the one it is on, so an exit can end it early.
    pub(super) fn counted_left(&self) -> bool {
        !self.vamps
            && !self.cut_short
            && !self.loops.is_empty()
            && matches!(self.loop_mode, Repeat::Times(n) if self.range_pass() < n)
    }

    /// Passes through the loop over the range still to come after this one.
    pub(super) fn passes_left(&self) -> u32 {
        match self.loop_mode {
            Repeat::Times(n) if !self.vamps && !self.cut_short => n.max(1).saturating_sub(self.range_pass()),
            _ => 0,
        }
    }
}

/// A playlist item playing.
#[derive(Clone, Copy, Debug)]
pub(super) struct Item {
    /// Counted from the playlist's start, through all its passes; of one that was taken out the step after it. An edit of
    /// the list gives it another number ([`super::renumber`]).
    pub(super) step: usize,
    /// The file played (index into the list).
    pub(super) file: usize,
    /// Files in the list.
    pub(super) count: usize,
    /// It was taken out of the list while it plays.
    pub(super) removed: bool,
}

impl Item {
    pub(super) fn state(&self) -> ItemState {
        // (One that was taken out counts as the one before it.)
        let step = if self.removed { self.step.saturating_sub(1) } else { self.step };
        ItemState { index: step % self.count.max(1), file: self.file, count: self.count }
    }

    /// The step after it.
    pub(super) fn next(&self) -> usize {
        if self.removed { self.step } else { self.step + 1 }
    }
}

/// An exit-loop cue's next cue, waiting for its target to leave the loop.
#[derive(Clone, Copy, Debug)]
pub(super) struct OnExit {
    pub(super) exit: CueId,
    pub(super) next: CueId,
    /// Waits for the last loop (an exit from all loops).
    pub(super) all: bool,
    pub(super) go: u64,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) enum TimerKind {
    /// Pre-wait elapsed: fire the cue (`direct`: see [`super::Runner::trigger`];
    /// `from`: see [`super::Runner::trigger_from`]; `followed`: the cue that starts with it is there already, waiting for
    /// its frame).
    Fire { direct: bool, from: Option<StartFrom>, followed: bool },
    /// The owner reached its follow point: trigger the cue.
    Follow,
    /// Playback of the owner comes to a trigger of the cue, which is not started ahead (see [`super::triggers`]).
    Trigger,
    /// The gap after a playlist item is over: start step `step` (see
    /// [`Item::step`]).
    Item { step: usize, carry: Carry },
}

/// What a playlist's next item takes over from the one before: what a cue (or a value sent) set, as that value; what
/// relative steps moved, as that far from the item's own value. Its level is always the playlist's, below which each
/// item keeps its own gain.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Carry {
    /// See [`Active::level`].
    pub(super) level: Option<f64>,
    /// See [`Active::pan_set`].
    pub(super) pan: Option<f64>,
    /// Pan steps away from the item's own pan (see [`Active::pan_offset`]).
    pub(super) pan_by: Option<f64>,
    /// See [`Active::speed_set`]; without the rate where `rate_by` has it.
    pub(super) speed: SpeedSet,
    /// Rate steps away from the item's own rate (see [`Active::rate_offset`]).
    pub(super) rate_by: Option<f64>,
    pub(super) kept: Kept,
}

/// What cues made of a voice's sends and effects, for the next playlist item.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Kept {
    /// See [`Active::live_sends`].
    pub(super) sends: Vec<LiveSend>,
    /// See [`Active::live_effects`].
    pub(super) effects: LiveEffects,
}

impl Active {
    /// What the next item of its playlist takes over.
    pub(super) fn carry(&self, now: Instant) -> Carry {
        let (pan, pan_by) = match self.pan_set {
            Some(pan) if self.pan_offset => (None, Some(pan - self.pan)),
            pan => (pan, None),
        };
        let (rate, rate_by) = match self.speed_set.rate {
            Some(rate) if self.rate_offset => (None, Some(rate - self.speed.rate)),
            rate => (rate, None),
        };
        let speed = SpeedSet { rate, ..self.speed_set };
        let kept = Kept { sends: self.live_sends.clone(), effects: self.live_effects.carried(now) };
        Carry { level: self.level, pan, pan_by, speed, rate_by, kept }
    }
}

/// Rate (percent) and transposition (semitones) set by a rate cue; `None`
/// keeps the cue's own.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct SpeedSet {
    pub(super) rate: Option<f64>,
    pub(super) transpose: Option<f64>,
}

impl SpeedSet {
    /// `speed` with what was set instead of its own values.
    pub(super) fn over(self, speed: Speed) -> Speed {
        Speed {
            rate: self.rate.unwrap_or(speed.rate),
            transpose: self.transpose.unwrap_or(speed.transpose),
            ..speed
        }
    }
}

#[derive(Clone, Debug)]
pub(super) struct Timer {
    pub(super) at: Instant,
    /// By how many nanoseconds that was put off ([`Timer::nudge`]).
    pub(super) nudged: i64,
    /// When it was set here; `None` for one told by another computer.
    pub(super) since: Option<Instant>,
    pub(super) cue: CueId,
    pub(super) kind: TimerKind,
    /// The cue the timer belongs to (for a follow: the cue followed), which
    /// a pause holds it with.
    pub(super) owner: CueId,
    pub(super) go: u64,
    /// Time left while paused.
    pub(super) paused: Option<Duration>,
    /// The go-to/start nesting it was set in, if it was due at once: it
    /// fires in the same tick, so a loop of cues with no time between them
    /// runs over the timers instead of recursion and is broken off the same
    /// way (see [`super::start::GOTO_DEPTH`]).
    pub(super) depth: u32,
}

impl Timer {
    pub(super) fn new(at: Instant, cue: CueId, kind: TimerKind, owner: CueId, go: u64) -> Self {
        Self { at, nudged: 0, since: None, cue, kind, owner, go, paused: None, depth: 0 }
    }

    /// Puts it off by `by` seconds (below 0: brings it forward), as another computer has it a little later. It is still what
    /// was set for the moment before ([`Timer::is_set_for`]).
    pub(super) fn nudge(&mut self, by: f64) {
        let by = (by * 1e9).round() as i64;
        self.nudged += by;
        match &mut self.paused {
            Some(left) => {
                let far = Duration::from_nanos(by.unsigned_abs());
                *left = if by >= 0 { *left + far } else { left.saturating_sub(far) };
            }
            None => self.at = put_off(self.at, by),
        }
    }

    /// It was set for just that moment.
    pub(super) fn is_set_for(&self, at: Instant) -> bool {
        put_off(at, self.nudged) == self.at
    }

    /// Its cue counts as running meanwhile.
    pub(super) fn runs(&self) -> bool {
        matches!(self.kind, TimerKind::Fire { .. } | TimerKind::Item { .. })
    }

    /// Seconds until it is due.
    pub(super) fn left(&self, now: Instant) -> f64 {
        self.paused.unwrap_or_else(|| self.at.saturating_duration_since(now)).as_secs_f64()
    }
}

/// `at`, by `by` nanoseconds later, or earlier.
fn put_off(at: Instant, by: i64) -> Instant {
    let far = Duration::from_nanos(by.unsigned_abs());
    if by >= 0 { at + far } else { at.checked_sub(far).unwrap_or(at) }
}

/// The voice, whether what it plays goes on or only rings on.
pub(super) fn find_voice<'a>(
    active: &'a mut [Active],
    tails: &'a mut [Active],
    voice: VoiceId,
) -> Option<&'a mut Active> {
    active.iter_mut().chain(tails).find(|a| a.voice == voice)
}

/// The cue's own volume, without what a volume cue set.
pub(super) fn own_volume(show: &Show, a: &Active) -> f64 {
    match show.cue(a.cue).map(|c| &c.kind) {
        Some(CueKind::Sound(s)) => s.volume_db,
        Some(CueKind::Live(l)) => l.volume_db,
        Some(CueKind::Playlist(p)) => p.volume_db,
        _ => 0.0,
    }
}

/// The cue's (or playlist item's) own pan, without what a pan cue set.
pub(super) fn own_pan(show: &Show, a: &Active) -> f64 {
    match show.cue(a.cue).map(|c| &c.kind) {
        Some(CueKind::Sound(s)) => s.pan,
        Some(CueKind::Live(l)) => l.pan,
        Some(CueKind::Playlist(p)) => item_offset_pan(p, item_file(a)).1,
        _ => 0.0,
    }
}

/// The envelope of the cue's own level (live edits are in the trim).
pub(super) fn own_gain(a: &Active) -> f32 {
    if a.base_db <= SILENCE_DB { 0.0 } else { db_to_gain(a.base_db as f32) }
}

/// The trim the fade envelope makes up for. A cue edited to silence has none
/// (it would take +100 dB): its fade target plays once its volume is raised
/// again, not that much over it.
pub(super) fn envelope_trim_db(a: &Active) -> f64 {
    if a.trim_db == SILENCE_DB - a.base_db { 0.0 } else { a.trim_db }
}

/// The playlist file a voice plays (0 for a sound cue's).
pub(super) fn item_file(a: &Active) -> usize {
    a.item.map_or(0, |item| item.file)
}

/// The next cue of `follow` if it waits for the end: to start then, or
/// some time later.
pub(super) fn at_end(follow: Option<(CueId, FollowWhen)>) -> Option<Next> {
    match follow? {
        (cue, FollowWhen::End) => Some(Next { cue, wait: Duration::ZERO }),
        (cue, FollowWhen::AfterEnd { secs: wait }) => Some(Next { cue, wait: secs(wait) }),
        _ => None,
    }
}

/// The next cue of `follow` if it is to start before the end, and the seconds before it.
pub(super) fn near_end(follow: Option<(CueId, FollowWhen)>) -> Option<(CueId, f64)> {
    match follow? {
        (cue, FollowWhen::BeforeEnd { secs }) => Some((cue, secs.clamp(0.0, MAX_SECS))),
        _ => None,
    }
}

/// Nothing follows the voice any more: neither the next cue nor the next
/// playlist item.
pub(super) fn cancel_follow(a: &mut Active) -> VoiceId {
    a.follow = None;
    a.near_end = None;
    a.on_exit.clear();
    a.end_items();
    a.voice
}
