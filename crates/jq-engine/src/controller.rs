//! The control thread's half of the engine.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use jq_i18n::{Detail, RegionProblem};
use rtrb::{Consumer, Producer};

use crate::bus::{MAX_BUSSES, Matrix, Sends, VoiceOut};
use crate::duck::{DuckSettings, MIN_DUCK_HOLD};
use crate::frames_of;
use crate::fx::{
    self, Chain, EffectChange, EffectId, EffectParams, EffectPart, EffectParts, EffectTarget, MAX_EFFECTS,
    NewEffect, TapReader,
};
use crate::input::InputReader;
use crate::messages::{Command, Event, Held};
use crate::mixer::EngineConfig;
use crate::ramp::{Curve, Ramp};
use crate::stream::StreamData;
use crate::timecode::{Ltc, VoiceTimecode};
use crate::voice::{LoopExit, LoopRegion, Track, VoiceId, VoiceParams, plain_curve};

/// Voice ids are unique across all engines (main and preview), so voices of
/// two engines on one streamed buffer never take each other's position slot.
static NEXT_VOICE: AtomicU64 = AtomicU64::new(1);

/// Room after a loop end that stays loaded too, for the crossfade tail and
/// an exit jump.
const PIN_MARGIN: Duration = Duration::from_millis(500);

/// The frames of a loop a streamed buffer must keep loaded: where playback
/// lands (the start, a chunk beyond it, so the wrap never waits for the next
/// chunk) and where an exit lands (the end plus `margin` for the crossfade
/// tail). The body between is only needed while playback is in it, and the
/// reader follows that, so a long loop does not keep the whole file in memory.
/// With passes that overlap, the end from where the next pass starts stays
/// loaded too: the pass before plays it while playback is back at the start.
fn loop_pins(l: &LoopRegion, margin: usize, crossfade: u32) -> impl Iterator<Item = std::ops::Range<usize>> {
    let head_end = l.start.saturating_add(crate::stream::CHUNK_FRAMES + margin);
    let tail_start = l.end - l.overlap(crossfade);
    let (first, second) = if head_end >= tail_start {
        (l.start..l.end + margin, None)
    } else {
        (l.start..head_end, Some(tail_start..l.end + margin))
    };
    std::iter::once(first).chain(second)
}

/// How long live changes of trim, pan and sends, a mute and a new matrix
/// take, so they neither zipper nor click.
pub const PARAM_SMOOTHING: Duration = Duration::from_millis(20);

/// Blend of a pause and a resume, against clicks.
pub const PAUSE_FADE: Duration = Duration::from_millis(10);

#[derive(Debug)]
pub enum EngineError {
    QueueFull,
    SampleRateMismatch { buffer: u32, engine: u32 },
    InvalidRegion(RegionProblem),
    OutputChannel { channel: usize, channels: usize },
}

impl EngineError {
    /// For the UI, which words it.
    pub fn detail(&self) -> Detail {
        match self {
            Self::QueueFull => Detail::EngineQueueFull,
            Self::SampleRateMismatch { buffer, engine } => {
                Detail::EngineSampleRateMismatch { buffer: *buffer, engine: *engine }
            }
            Self::InvalidRegion(problem) => Detail::EngineInvalidRegion { problem: *problem },
            Self::OutputChannel { channel, channels } => {
                Detail::EngineOutputChannel { first: channel + 1, second: channel + 2, channels: *channels }
            }
        }
    }
}

/// Control half: tells the [`crate::Mixer`] in the audio callback what to do, and what it tells comes back here.
pub struct Controller {
    commands: Producer<Command>,
    events: Consumer<Event>,
    config: EngineConfig,
    /// Streams this engine's voices hold a position slot in, until they end.
    claims: Vec<(VoiceId, Arc<StreamData>)>,
    /// The matrix sent last.
    matrix: Matrix,
    /// It is still taking over: the one before is not back yet.
    matrix_sent: bool,
    old_matrices: Consumer<Box<Matrix>>,
    /// The newest matrix set since, sent once that is done.
    next_matrix: Option<Matrix>,
    /// The effects each voice (as long as it is there) and bus was told last.
    effects: HashMap<EffectTarget, Vec<Told>>,
}

/// An effect as the audio thread has it.
#[derive(Clone, Copy)]
struct Told {
    /// Its values, or those they are on their way to.
    params: EffectParams,
    /// Seconds of memory it has.
    memory: f32,
    /// The parts whose move was ended, of which the engine tells where.
    asked: EffectParts,
}

impl Told {
    fn new(params: EffectParams) -> Self {
        Self { params, memory: params.settings.memory(), asked: EffectParts::NONE }
    }

    /// Whether it can be moved to `params`.
    fn is_same(&self, params: &EffectParams) -> bool {
        self.params.id == params.id && self.params.settings.same_kind(&params.settings)
    }

    /// `params` in the place of `before`, and what they have different, but for `moved`, which is on its way anew.
    fn after(before: Option<&Self>, params: EffectParams, moved: EffectParts) -> (Self, EffectParts) {
        let new = Self::new(params);
        let Some(before) = before else { return (new, EffectParts::ALL) };
        let changed = before.params.changes(&params).without(moved);
        let asked = before.asked.without(changed).without(moved);
        (Self { memory: before.memory.max(new.memory), asked, ..new }, changed)
    }
}

/// How some parts of one effect go to their new values (see [`Controller::fade_effects`]).
#[derive(Clone, Copy, Debug)]
pub struct EffectMove {
    pub effect: EffectId,
    pub parts: EffectParts,
    pub time: Duration,
    /// In the plain domain, as for the pan.
    pub curve: Curve,
}

/// The effects a chain has room for, each only once.
fn distinct(effects: &[EffectParams]) -> Vec<EffectParams> {
    let mut distinct: Vec<EffectParams> = Vec::with_capacity(effects.len().min(MAX_EFFECTS));
    for effect in effects {
        if distinct.len() < MAX_EFFECTS && distinct.iter().all(|known| known.id != effect.id) {
            distinct.push(*effect);
        }
    }
    distinct
}

impl Drop for Controller {
    /// Voices whose end is never polled any more give their slots back.
    fn drop(&mut self) {
        for (id, stream) in &self.claims {
            stream.release_slot(id.0);
        }
    }
}

impl Controller {
    pub(crate) fn new(
        config: EngineConfig,
        commands: Producer<Command>,
        events: Consumer<Event>,
        old_matrices: Consumer<Box<Matrix>>,
    ) -> Self {
        Self {
            commands,
            events,
            config,
            claims: Vec::new(),
            matrix: Matrix::default(),
            matrix_sent: false,
            old_matrices,
            next_matrix: None,
            effects: HashMap::new(),
        }
    }

    pub fn config(&self) -> &EngineConfig {
        &self.config
    }

    pub fn frames(&self, d: Duration) -> u32 {
        frames_of(d, self.config.sample_rate)
    }

    pub fn play(&mut self, params: VoiceParams) -> Result<VoiceId, EngineError> {
        let mut params = params.plain_if_live();
        self.validate(&params)?;
        // (Taken out, so that nothing is left in them to free on the audio thread.)
        let effects = distinct(&std::mem::take(&mut params.effects));
        let chain = self.chain_of(&effects);
        let triggers = Track::new(std::mem::take(&mut params.triggers), params.triggers_from);
        let id = VoiceId(NEXT_VOICE.fetch_add(1, Ordering::Relaxed));
        let stream = params.buffer.stream().cloned();
        let slot = stream.as_ref().and_then(|s| s.claim_slot(id.0));
        if let (Some(stream), Some(slot)) = (&stream, slot) {
            // Loops jump back, so their regions stay loaded; the reader
            // starts loading at the start position right away. On an
            // arrangement the voice reports cue frames: the reader follows
            // its route, and its loops are pinned where they read the file.
            let margin = self.frames(PIN_MARGIN) as usize;
            let route = params.buffer.arrangement().map(|a| a.route().clone());
            let pins = params.loops.iter().flat_map(|l| loop_pins(l, margin, params.loop_crossfade_frames));
            let pins = match &route {
                Some(route) => pins.flat_map(|cue| route.file_ranges(cue).collect::<Vec<_>>()).collect(),
                None => pins.collect(),
            };
            stream.set_route(slot, route);
            stream.set_pins(slot, pins);
            stream.report_position(slot, params.start);
        }
        if let Err(e) = self.send(Command::Play { id, params, slot, chain, triggers }) {
            if let Some(stream) = stream {
                stream.release_slot(id.0);
            }
            return Err(e);
        }
        if let (Some(stream), Some(_)) = (stream, slot) {
            self.claims.push((id, stream));
        }
        self.effects.insert(EffectTarget::Voice(id), effects.into_iter().map(Told::new).collect());
        Ok(id)
    }

    fn chain_of(&self, effects: &[EffectParams]) -> Option<Box<Chain>> {
        (!effects.is_empty()).then(|| Box::new(Chain::new(effects.iter().copied(), self.config.sample_rate)))
    }

    /// Gives a voice or bus these effects, in this order (at most [`MAX_EFFECTS`],
    /// each [`crate::EffectId`] once; others are left out). It takes the whole list
    /// and sends only what differs from the last one, so it can be called as often
    /// as anything may have changed: what it leaves as it was goes on moving, or
    /// stays held.
    ///
    /// Everything blends over [`PARAM_SMOOTHING`]: values, turning on and off,
    /// effects that come or go. The others keep what they hold, tail included; one
    /// that changes its place among the rest begins anew, with its values where
    /// they were. On a voice that is paused or not heard yet, and on a silent bus,
    /// it takes effect at once.
    ///
    /// On an error nothing has changed, and another try sends all of it. Without
    /// effect on a voice that is gone and for a bus from [`MAX_BUSSES`] on.
    pub fn set_effects(&mut self, target: EffectTarget, effects: &[EffectParams]) -> Result<(), EngineError> {
        self.fade_effects(target, effects, &[])
    }

    /// As [`Controller::set_effects`], but the parts in `moves` go to their value in
    /// `effects` along a curve and in a time of their own (an effect cue), from where they are
    /// now, also if they were on their way there already or held. A paused voice's are there at
    /// once; those of a bus take their time also while it is silent. Zero jumps, which can
    /// click: a live change takes [`PARAM_SMOOTHING`].
    pub fn fade_effects(
        &mut self,
        target: EffectTarget,
        effects: &[EffectParams],
        moves: &[EffectMove],
    ) -> Result<(), EngineError> {
        let exists = match target {
            EffectTarget::Voice(_) => self.effects.contains_key(&target),
            EffectTarget::Bus(slot) => slot < MAX_BUSSES,
        };
        if !exists {
            return Ok(());
        }
        let effects = distinct(effects);
        let smoothing = self.frames(PARAM_SMOOTHING);
        let told = self.effects.get(&target).map_or(&[][..], Vec::as_slice);
        let find = |id: EffectId| effects.iter().position(|effect| effect.id == id);
        let moves: Vec<(usize, EffectMove)> = moves
            .iter()
            .filter(|step| !step.parts.is_empty())
            .filter_map(|step| Some((find(step.effect)?, *step)))
            .collect();
        let moved = |i: usize| {
            let of_it = moves.iter().filter(|(at, _)| *at == i);
            of_it.fold(EffectParts::NONE, |parts, (_, step)| parts.and(step.parts))
        };
        let next: Vec<(Told, EffectParts)> = effects
            .iter()
            .enumerate()
            .map(|(i, params)| {
                let before = told.iter().find(|told| told.is_same(params));
                Told::after(before, *params, moved(i))
            })
            .collect();

        let stays = told.len() == next.len()
            && told
                .iter()
                .zip(&next)
                .all(|(told, (next, _))| told.is_same(&next.params) && told.memory >= next.memory);
        let mut commands = Vec::new();
        let mut change = |i: usize, parts, frames, curve, fade| {
            let change = EffectChange::Set { params: effects[i], parts, frames, curve, fade };
            commands.push(Command::ChangeEffect { target, effect: effects[i].id, change });
        };
        if stays {
            for (i, (told, (next, changed))) in told.iter().zip(&next).enumerate() {
                if !changed.is_empty() || !told.params.settings.same_choices(&next.params.settings) {
                    change(i, *changed, smoothing, Curve::LINEAR, false);
                }
            }
        }
        for (i, step) in &moves {
            change(*i, step.parts, self.frames(step.time), plain_curve(step.curve), true);
        }
        if !stays {
            let units = next.iter().map(|(told, changed)| NewEffect {
                params: told.params,
                changed: *changed,
                memory: told.memory,
            });
            let chain = Box::new(Chain::new(units, self.config.sample_rate));
            commands.insert(0, Command::SetEffects { target, chain, frames: smoothing });
        }
        // All of them or none.
        if self.room() < commands.len() {
            return Err(EngineError::QueueFull);
        }
        for command in commands {
            self.send(command)?;
        }
        self.effects.insert(target, next.into_iter().map(|(told, _)| told).collect());
        Ok(())
    }

    /// Holds the moves of these parts of an effect where they are (a paused effect
    /// cue), or lets them go on for the time they had left. A new value for a part
    /// releases it. Nothing to hold is no error.
    pub fn hold_effect(
        &mut self,
        target: EffectTarget,
        effect: EffectId,
        parts: EffectParts,
        held: bool,
    ) -> Result<(), EngineError> {
        self.change_effect(target, effect, EffectChange::Hold { parts, held })
    }

    /// Ends the moves of these parts of an effect where they are (a stopped effect
    /// cue), also held ones. They stay at the values reached, which
    /// [`Event::EffectFrozen`] tells of each. Once that is polled, the value counts as
    /// the last one set by [`Controller::set_effects`]; before, the end of the move does.
    /// For [`crate::EffectPart::On`] it always does: a share between stays until
    /// it is turned the other way or moved by [`Controller::fade_effects`].
    pub fn freeze_effect(
        &mut self,
        target: EffectTarget,
        effect: EffectId,
        parts: EffectParts,
    ) -> Result<(), EngineError> {
        self.change_effect(target, effect, EffectChange::Freeze(parts))?;
        if let Some(told) = self.told(target, effect) {
            told.asked = told.asked.and(parts);
        }
        Ok(())
    }

    /// Puts a part of an effect where `ramp` is (a move part-way through goes on
    /// from there, on its own curve), also of a paused voice, where it stands until
    /// that plays on. The ramp counts in [`crate::EffectPart::scaled`] and is to end at the
    /// value set last, or for [`crate::EffectPart::On`] may rest between.
    pub fn set_effect_ramp(
        &mut self,
        target: EffectTarget,
        effect: EffectId,
        part: EffectPart,
        ramp: Ramp,
    ) -> Result<(), EngineError> {
        self.change_effect(target, effect, EffectChange::Put { part, ramp })?;
        if let Some(told) = self.told(target, effect) {
            told.asked = told.asked.without(EffectParts::NONE.with(part));
        }
        Ok(())
    }

    fn change_effect(
        &mut self,
        target: EffectTarget,
        effect: EffectId,
        change: EffectChange,
    ) -> Result<(), EngineError> {
        if self.told(target, effect).is_none() {
            return Ok(());
        }
        self.send(Command::ChangeEffect { target, effect, change })
    }

    /// Lets an effect of a voice or bus be looked at: what goes in and comes out of
    /// it goes to the reader from the next callback on, for as long as it runs (also in a
    /// chain that takes over), and what the reader does not fetch in time is left out.
    /// In place of an earlier tap of it. `None` if there is no such effect.
    pub fn tap_effect(
        &mut self,
        target: EffectTarget,
        effect: EffectId,
    ) -> Result<Option<TapReader>, EngineError> {
        if self.told(target, effect).is_none() {
            return Ok(None);
        }
        let (tap, reader) = fx::tap(self.config.sample_rate);
        self.send(Command::SetTap { target, effect, tap: Some(tap) })?;
        Ok(Some(reader))
    }

    /// Ends [`Controller::tap_effect`], also for an effect taken out meanwhile.
    pub fn untap_effect(&mut self, target: EffectTarget, effect: EffectId) -> Result<(), EngineError> {
        if self.effects.contains_key(&target) {
            self.send(Command::SetTap { target, effect, tap: None })?;
        }
        Ok(())
    }

    fn told(&mut self, target: EffectTarget, effect: EffectId) -> Option<&mut Told> {
        self.effects.get_mut(&target)?.iter_mut().find(|told| told.params.id == effect)
    }

    /// Ramps a voice to `gain`; with `stop` it ends once the ramp is done.
    pub fn ramp(
        &mut self,
        id: VoiceId,
        gain: f32,
        d: Duration,
        curve: Curve,
        stop: bool,
    ) -> Result<(), EngineError> {
        let frames = self.frames(d);
        self.send(Command::Ramp { id, gain, frames, curve, stop })
    }

    /// Puts the fade envelope where `ramp` is (a fade part-way through goes on from there, on its own curve); with `stop`
    /// the voice ends once it is done.
    pub fn set_envelope(&mut self, id: VoiceId, ramp: Ramp, stop: bool) -> Result<(), EngineError> {
        self.send(Command::SetEnvelope { id, ramp, stop })
    }

    pub fn fade_out(&mut self, id: VoiceId, d: Duration, curve: Curve) -> Result<(), EngineError> {
        self.ramp(id, 0.0, d, curve, true)
    }

    /// Sets a voice's live level correction (linear, multiplies the fade
    /// envelope), smoothed over [`PARAM_SMOOTHING`].
    pub fn set_trim(&mut self, id: VoiceId, gain: f32) -> Result<(), EngineError> {
        let frames = self.frames(PARAM_SMOOTHING);
        self.send(Command::SetTrim { id, gain, frames })
    }

    /// Moves a voice's balance (-1 … +1), smoothed over [`PARAM_SMOOTHING`].
    pub fn set_pan(&mut self, id: VoiceId, pan: f32) -> Result<(), EngineError> {
        let frames = self.frames(PARAM_SMOOTHING);
        self.send(Command::SetPan { id, pan, frames, curve: Curve::LINEAR })
    }

    /// Moves a voice's rate and pitch over `d` (a rate cue); with `pitch`
    /// equal to `rate` the voice plays varispeed.
    pub fn speed_to(
        &mut self,
        id: VoiceId,
        rate: f32,
        pitch: f32,
        d: Duration,
        curve: Curve,
    ) -> Result<(), EngineError> {
        let frames = self.frames(d);
        self.send(Command::SetSpeed { id, rate, pitch, frames, curve })
    }

    /// Changes rate and pitch smoothed over [`PARAM_SMOOTHING`] (live edits).
    pub fn set_speed(&mut self, id: VoiceId, rate: f32, pitch: f32) -> Result<(), EngineError> {
        self.speed_to(id, rate, pitch, PARAM_SMOOTHING, Curve::LINEAR)
    }

    /// Holds the voice's move of rate and pitch (a paused rate cue), or lets it go on.
    pub fn hold_speed(&mut self, id: VoiceId, held: bool) -> Result<(), EngineError> {
        self.send(Command::Hold { id, ramp: Held::Speed, held })
    }

    /// Has a voice that plays a file read it by `share` faster than at its rate (0.001: by a thousandth, below 0 slower;
    /// at most [`crate::MAX_CORRECTION`]), for following another clock. The speed glides there over `d`, at once in a voice
    /// that is not heard yet or stands, beside the rate and its moves, and the pitch of a stretched voice stays. Positions
    /// are the real ones; the rate that is told and [`Event::NearEnd`] go by the rate alone, so what depends on a place in
    /// the file comes there.
    ///
    /// At 0 a voice sounds as it does without: one at a rate of 1 then plays the frames of the file as they are, after a
    /// last bit of the way (at most a quarter of a second) to a whole one.
    pub fn set_correction(&mut self, id: VoiceId, share: f32, d: Duration) -> Result<(), EngineError> {
        let frames = self.frames(d);
        self.send(Command::SetCorrection { id, share, frames })
    }

    /// Has a voice play on `by` frames of the file from where it is (below 0: before that), crossfading. Unlike
    /// [`Controller::seek`] nothing else comes of it: loops and their passes, exits waiting for a mark and the effects
    /// stay as they are. For small ways, and only where playback simply runs from one place to the other: nothing is
    /// done across a loop's end or its start on a later pass, at a mark that is waited for, within another crossfade or a
    /// loop's delay, at the end, where a stream is not loaded, or to a voice that is starting, stands or stops. The
    /// next [`Event::Position`]s tell whether it was.
    pub fn shift(&mut self, id: VoiceId, by: i64, crossfade: Duration) -> Result<(), EngineError> {
        let crossfade_frames = self.frames(crossfade);
        self.send(Command::Shift { id, by, crossfade_frames })
    }

    /// Moves a voice's balance to `pan` over `d` (a pan cue).
    pub fn pan_to(&mut self, id: VoiceId, pan: f32, d: Duration, curve: Curve) -> Result<(), EngineError> {
        let frames = self.frames(d);
        self.send(Command::SetPan { id, pan, frames, curve })
    }

    /// Ends a voice after `STOP_FADE` (a paused one at once), with the tail of its
    /// effects; that of a bus's effects rings on.
    pub fn stop(&mut self, id: VoiceId) -> Result<(), EngineError> {
        self.send(Command::Stop(id))
    }

    /// Ends all voices as [`Controller::stop`] does, and with them the tails of
    /// the busses' effects.
    pub fn stop_all(&mut self) -> Result<(), EngineError> {
        self.send(Command::StopAll)
    }

    /// Fades all voices out and ends them; one that ends sooner by a fade-out under way keeps that. The tails of a bus's effects are
    /// silenced after `d` (over `STOP_FADE`), unless a voice started since still
    /// plays into it then.
    pub fn fade_all(&mut self, d: Duration, curve: Curve) -> Result<(), EngineError> {
        let frames = self.frames(d);
        self.send(Command::FadeAll { frames, curve })
    }

    /// Leaves the voice's next loop; with `all` every loop after it as well.
    /// With `stop` the voice ends at the exit after `STOP_FADE`.
    ///
    /// A voice played through a stretcher (pitch apart from the rate) is heard
    /// about 140 ms after the file is read, and an exit acts on what is read:
    /// [`LoopExit::Immediate`] is heard that much later (varispeed: 64 file
    /// frames). [`LoopExit::AtLoopEnd`] and [`LoopExit::AtNextMark`] are heard
    /// at their place, but come too late for it when sent that shortly before.
    pub fn exit_loop(
        &mut self,
        id: VoiceId,
        exit: LoopExit,
        all: bool,
        stop: bool,
    ) -> Result<(), EngineError> {
        self.send(Command::ExitLoop { id, exit, all, stop })
    }

    /// Takes exits ([`Controller::exit_loop`]) back: the voice's loops from index `from` on hold again. One that it has
    /// left by now stays left, as does the last one once the fade at the voice's end is heard.
    pub fn hold_loops(&mut self, id: VoiceId, from: usize) -> Result<(), EngineError> {
        self.send(Command::HoldLoops { id, from })
    }

    /// Blends a voice out over [`PAUSE_FADE`] and holds it there; a stop,
    /// fade or change to a paused voice takes effect at once.
    pub fn pause(&mut self, id: VoiceId) -> Result<(), EngineError> {
        let frames = self.frames(PAUSE_FADE);
        self.send(Command::Pause { id, frames })
    }

    /// Plays a paused voice on, blending in over [`PAUSE_FADE`].
    pub fn resume(&mut self, id: VoiceId) -> Result<(), EngineError> {
        let frames = self.frames(PAUSE_FADE);
        self.send(Command::Resume { id, frames })
    }

    /// Holds the voice's running fade (a paused fade cue), or lets it go on.
    pub fn hold_fade(&mut self, id: VoiceId, held: bool) -> Result<(), EngineError> {
        self.send(Command::Hold { id, ramp: Held::Gain, held })
    }

    /// Holds the voice's running pan move (a paused pan cue), or lets it go on.
    pub fn hold_pan(&mut self, id: VoiceId, held: bool) -> Result<(), EngineError> {
        self.send(Command::Hold { id, ramp: Held::Pan, held })
    }

    /// Ends a move of the voice where it is (a stopped volume, pan or rate
    /// cue); the voice plays on at the value reached, which
    /// [`Event::Frozen`] tells. A send that cannot move (of a voice straight to
    /// the device, or in a slot from [`crate::MAX_BUSSES`] on) gives no answer.
    pub fn freeze(&mut self, id: VoiceId, ramp: Held) -> Result<(), EngineError> {
        self.send(Command::Freeze { id, ramp })
    }

    /// Lowers a voice to `gain` (linear) on top of its fades and trim, over `d`.
    pub fn set_duck(&mut self, id: VoiceId, gain: f32, d: Duration, curve: Curve) -> Result<(), EngineError> {
        let frames = self.frames(d);
        self.send(Command::SetDuck { id, gain, frames, curve })
    }

    /// Takes the duck slot `slot` into use: from now on it listens to the voices
    /// that feed it and lowers those that obey it while they sound (see
    /// [`DuckSettings`], whose values are brought into their range), always the
    /// same 256 frames (5 ms at 48 kHz) after what it hears. Called again it
    /// changes the slot, also while that is down: the gain then moves to the new
    /// one over [`PARAM_SMOOTHING`] (or what is left of the attack), new times and
    /// curves count from the next move on, and one on its way out after
    /// [`Controller::release_duck_slot`] stays in use.
    ///
    /// A slot let go may be set for something else only after its
    /// [`Event::DuckFree`]. One from [`crate::MAX_DUCKS`] on is ignored.
    pub fn set_duck_slot(&mut self, slot: usize, settings: DuckSettings) -> Result<(), EngineError> {
        let settings = settings.sane(self.frames(MIN_DUCK_HOLD));
        let frames = self.frames(PARAM_SMOOTHING);
        self.send(Command::SetDuckSlot { slot, settings, frames })
    }

    /// Lets go of a duck slot: it no longer listens, returns to 0 dB over its
    /// release at once (without the hold) and is free then, which
    /// [`Event::DuckFree`] tells. One that is not in use gives no answer.
    pub fn release_duck_slot(&mut self, slot: usize) -> Result<(), EngineError> {
        self.send(Command::ReleaseDuckSlot { slot })
    }

    /// Changes the duck slots that listen to a voice (`feeds`) and those that
    /// lower it (`obeys`), a bit for each (`1 << slot`). Its level blends over
    /// [`PARAM_SMOOTHING`]; a paused voice's, or one's not heard yet, is there at
    /// once. Of several slots obeyed and the duck of [`Controller::set_duck`] the
    /// strongest counts.
    ///
    /// The slots hear the voice with its fades, trim and pause, before its pan
    /// and before anything ducks it; the voices that feed one slot are heard
    /// summed. Slots not in use are left out, here and in [`VoiceParams`]: set the
    /// slot first.
    pub fn set_duck_links(&mut self, id: VoiceId, feeds: u64, obeys: u64) -> Result<(), EngineError> {
        let frames = self.frames(PARAM_SMOOTHING);
        self.send(Command::SetDuckLinks { id, feeds, obeys, frames })
    }

    /// Connects a live input to the input slot `slot`, in place of the one
    /// before, which is blended out (2 ms) and comes back in
    /// [`Event::InputClosed`]. The slot reads from now on, whether or not a voice
    /// plays it ([`crate::AudioBuffer::live`]), and voices on it go on through the
    /// change. [`Event::InputLive`] tells whether anything comes.
    ///
    /// Connections in quick succession skip those in between, which come back
    /// too. So does one for a slot from [`crate::MAX_INPUTS`] on. On an error
    /// `input` is freed; its writer sees that ([`crate::InputWriter::is_connected`]),
    /// and another try takes a new [`crate::input_queue`].
    pub fn connect_input(&mut self, slot: usize, input: InputReader) -> Result<(), EngineError> {
        self.send(Command::ConnectInput { slot, input: Some(input) })
    }

    /// Takes the live input off the input slot `slot`, as
    /// [`Controller::connect_input`] does for another. Voices on it go on in
    /// silence. An empty slot gives no answer.
    pub fn disconnect_input(&mut self, slot: usize) -> Result<(), EngineError> {
        self.send(Command::ConnectInput { slot, input: None })
    }

    /// Moves the gain (linear) of the input slot `slot`, smoothed over
    /// [`PARAM_SMOOTHING`]; at once while nothing comes from it. It belongs to the
    /// slot, not to the connection, and begins at 0 dB. A slot from
    /// [`crate::MAX_INPUTS`] on is ignored.
    pub fn set_input_gain(&mut self, slot: usize, gain: f32) -> Result<(), EngineError> {
        let frames = self.frames(PARAM_SMOOTHING);
        self.send(Command::SetInputGain { slot, gain, frames })
    }

    /// Changes the timecode a voice sends, or takes it away. It goes on where it is from the next block on; what is less
    /// than half a frame off is evened out, anything else is a jump.
    pub fn set_timecode(&mut self, id: VoiceId, timecode: Option<VoiceTimecode>) -> Result<(), EngineError> {
        self.send(Command::SetTimecode { id, timecode })
    }

    /// Where the timecode of the voices goes out as LTC (`None`, as at first: nowhere). Nothing else is heard on that
    /// channel, also while none is sent. One the device does not have is without effect.
    pub fn set_ltc(&mut self, ltc: Option<Ltc>) -> Result<(), EngineError> {
        self.send(Command::SetLtc(ltc))
    }

    /// Moves a voice's gains for the busses, smoothed over [`PARAM_SMOOTHING`]
    /// (a paused voice's at once). A send whose target is the given gain
    /// already is left alone, also during a [`Controller::send_to`]. Without
    /// effect on a voice that goes straight to the device.
    pub fn set_sends(&mut self, id: VoiceId, sends: Sends) -> Result<(), EngineError> {
        let frames = self.frames(PARAM_SMOOTHING);
        self.send(Command::SetSends { id, sends, frames })
    }

    /// Moves a voice's gain for the bus in `slot` to `gain` (linear) over `d`
    /// (a volume cue), from where it is now, apart from its other sends; a
    /// paused voice's at once. Zero jumps. A bus the voice does not go to is
    /// faded in from silence. Without effect on a voice that goes straight to
    /// the device and for a slot from [`crate::MAX_BUSSES`] on.
    pub fn send_to(
        &mut self,
        id: VoiceId,
        slot: usize,
        gain: f32,
        d: Duration,
        curve: Curve,
    ) -> Result<(), EngineError> {
        let frames = self.frames(d);
        self.send(Command::MoveSend { id, slot, gain, frames, curve })
    }

    /// Puts the voice's send to the bus in `slot` where `ramp` is (a move part-way through goes on from there, on its own
    /// curve), also of a paused voice, where it stands until that plays on.
    pub fn set_send_ramp(&mut self, id: VoiceId, slot: usize, ramp: Ramp) -> Result<(), EngineError> {
        self.send(Command::SetSendRamp { id, slot, ramp })
    }

    /// Holds the voice's running move of its send to the bus in `slot` (a
    /// paused volume cue), or lets it go on for the time it had left.
    pub fn hold_send(&mut self, id: VoiceId, slot: usize, held: bool) -> Result<(), EngineError> {
        self.send(Command::Hold { id, ramp: Held::Send(slot), held })
    }

    /// Moves the fader of the bus in `slot` to `gain` (linear) over `d`, from
    /// where it is now. Zero jumps, which clicks on a bus that sounds: a live
    /// change takes [`PARAM_SMOOTHING`]. A slot from [`crate::MAX_BUSSES`] on is
    /// ignored.
    pub fn set_bus(&mut self, slot: usize, gain: f32, d: Duration, curve: Curve) -> Result<(), EngineError> {
        let frames = self.frames(d);
        self.send(Command::SetBus { slot, gain, frames, curve })
    }

    /// Holds the fader of the bus in `slot` where it is (a paused volume cue),
    /// or lets its move go on for the time it had left; the mute is not
    /// affected. A new [`Controller::set_bus`] releases it, so letting go
    /// afterwards does nothing. Nothing to hold is no error.
    pub fn hold_bus(&mut self, slot: usize, held: bool) -> Result<(), EngineError> {
        self.send(Command::HoldBus { slot, held })
    }

    /// Ends the move of the fader of the bus in `slot` where it is (a stopped
    /// volume cue), also one that is held; it stays at the value reached, which
    /// [`Event::BusFrozen`] tells.
    pub fn freeze_bus(&mut self, slot: usize) -> Result<(), EngineError> {
        self.send(Command::FreezeBus { slot })
    }

    /// Mutes the bus in `slot` or opens it again, smoothed over
    /// [`PARAM_SMOOTHING`]; its fader stays as it is, or goes on moving. A slot
    /// from [`crate::MAX_BUSSES`] on is ignored.
    pub fn mute_bus(&mut self, slot: usize, muted: bool) -> Result<(), EngineError> {
        let frames = self.frames(PARAM_SMOOTHING);
        self.send(Command::MuteBus { slot, muted, frames })
    }

    /// Lays the busses onto the device's channels as `matrix` says, crossfading
    /// over [`PARAM_SMOOTHING`]. Crosspoints it shares with the one before do
    /// not change; those on channels the device lacks are silent.
    ///
    /// One matrix is on its way at a time. While it takes over, only the newest
    /// one set since is kept here; the first [`Controller::poll_events`] after
    /// the crossfade sends it (as one the command queue had no room for), so
    /// this never fails and never holds up another command.
    pub fn set_matrix(&mut self, matrix: Matrix) {
        self.next_matrix = Some(matrix);
        self.send_matrix();
    }

    /// Whether the matrix set last has taken over and the one before is back,
    /// as far as [`Controller::poll_events`] has seen.
    pub fn matrix_settled(&self) -> bool {
        !self.matrix_sent && self.next_matrix.is_none()
    }

    /// Sends the matrix waiting, if none is on its way (any more).
    fn send_matrix(&mut self) {
        if self.old_matrices.pop().is_ok() {
            self.matrix_sent = false;
        }
        if self.matrix_sent {
            return;
        }
        let Some(matrix) = self.next_matrix.take().filter(|m| *m != self.matrix) else { return };
        let taking_over = Box::new(matrix.taking_over(&self.matrix));
        let frames = self.frames(PARAM_SMOOTHING);
        if self.send(Command::SetMatrix { matrix: taking_over, frames }).is_ok() {
            self.matrix = matrix;
            self.matrix_sent = true;
        } else {
            self.next_matrix = Some(matrix);
        }
    }

    /// Moves a voice to `frame` (clamped to its end), crossfading. Heard as
    /// late as an immediate exit (see [`Controller::exit_loop`]) while the voice
    /// plays through a stretcher; on a paused voice at once.
    pub fn seek(&mut self, id: VoiceId, frame: usize, crossfade_frames: u32) -> Result<(), EngineError> {
        self.send(Command::Seek { id, frame, crossfade_frames, rearm: false })
    }

    /// Like [`Controller::seek`], but loops from the target on hold again
    /// (a jump back before a vamp left already holds there again).
    pub fn seek_rearming(
        &mut self,
        id: VoiceId,
        frame: usize,
        crossfade_frames: u32,
    ) -> Result<(), EngineError> {
        self.send(Command::Seek { id, frame, crossfade_frames, rearm: true })
    }

    /// How many commands the queue has room for: what can wait leaves some for what cannot.
    pub fn room(&self) -> usize {
        self.commands.slots()
    }

    /// Drains all pending events, and sends a matrix that had to wait (see
    /// [`Controller::set_matrix`]).
    pub fn poll_events(&mut self) -> impl Iterator<Item = Event> + '_ {
        self.send_matrix();
        let (events, claims, effects) = (&mut self.events, &mut self.claims, &mut self.effects);
        std::iter::from_fn(|| events.pop().ok()).inspect(|e| {
            if let Event::EffectFrozen { target, effect, part, value } = e {
                let told = effects
                    .get_mut(target)
                    .and_then(|told| told.iter_mut().find(|told| told.params.id == *effect));
                if let Some(told) = told.filter(|told| told.asked.contains(*part)) {
                    told.params.settings.set(*part, *value);
                }
            }
            let (Event::Finished { id, buffer, .. } | Event::Rejected { id, buffer, .. }) = e else { return };
            effects.remove(&EffectTarget::Voice(*id));
            // A voice that is gone no longer holds its stream's loops.
            if let Some(stream) = buffer.stream() {
                stream.release_slot(id.0);
                claims.retain(|(claim, _)| claim != id);
            }
        })
    }

    fn send(&mut self, cmd: Command) -> Result<(), EngineError> {
        self.commands.push(cmd).map_err(|_| EngineError::QueueFull)
    }

    /// The error [`Controller::play`] refuses `p` with, if any (a fast-forward that only reckons where voices would
    /// be refuses what the engine would).
    pub fn validate(&self, p: &VoiceParams) -> Result<(), EngineError> {
        let (buffer, engine) = (p.buffer.sample_rate(), self.config.sample_rate);
        if buffer != engine {
            return Err(EngineError::SampleRateMismatch { buffer, engine });
        }
        if let VoiceOut::Direct(channel) = p.out
            && channel.saturating_add(1) >= self.config.channels
        {
            return Err(EngineError::OutputChannel { channel, channels: self.config.channels });
        }
        let end = p.end_frame();
        if p.start > end {
            return Err(EngineError::InvalidRegion(RegionProblem::StartAfterEnd));
        }
        if p.buffer.live_slot().is_some() {
            // Loops and marks are left out (see `AudioBuffer::live`).
            return Ok(());
        }
        for l in p.loops.iter() {
            if l.start >= l.end {
                return Err(EngineError::InvalidRegion(RegionProblem::LoopBackwards));
            }
            if l.end > end {
                return Err(EngineError::InvalidRegion(RegionProblem::LoopPastEnd));
            }
        }
        if p.loops.windows(2).any(|w| w[0].end > w[1].start) {
            return Err(EngineError::InvalidRegion(RegionProblem::LoopsUnordered));
        }
        if !p.marks.is_sorted() || !p.triggers.is_sorted_by_key(|trigger| trigger.at) {
            return Err(EngineError::InvalidRegion(RegionProblem::MarksUnsorted));
        }
        Ok(())
    }
}
