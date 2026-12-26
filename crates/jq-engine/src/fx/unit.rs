//! One effect of a chain: its values, on their way from one setting to the next, and what it does to the signal.

use crate::bus::Frame;
use crate::controller::PARAM_SMOOTHING;
use crate::meter::ChannelPeak;
use crate::ramp::{Curve, Ramp};

use super::chain::QUIET;
use super::delay::Delay;
use super::detector::loudest;
use super::dynamics::{Compressor, Limiter};
use super::eq::Eq;
use super::fill::{Fill, Onset};
use super::gate::Gate;
use super::keys::KeyAt;
use super::line::Glide;
use super::lofi::Lofi;
use super::reverb::Reverb;
use super::settings::{
    DRY, EffectId, EffectKind, EffectParams, EffectPart, EffectParts, Key, NewEffect, VALUES, Values, WET,
};
use super::stereo::Stereo;
use super::tap::{Acted, Tap};

/// Frames for which the values of an effect are worked out at a time while they move; in between they go straight. They
/// count from the start of a move, so the length of a block is never heard.
const STEP: usize = 32;

/// After so many seconds of silence what comes is another sound, not the same one after a rest.
const PAUSE: f32 = 0.5;

// It lies in the box of its `Unit`.
#[allow(clippy::large_enum_variant)]
enum Kind {
    Eq(Eq),
    Delay(Delay),
    Reverb(Reverb),
    Compressor(Compressor),
    Limiter(Limiter),
    Gate(Gate),
    Lofi(Lofi),
    Stereo(Stereo),
}

impl Kind {
    fn new(EffectParams { id, settings, .. }: &EffectParams, memory: f32, rate: f32, blend: u32) -> Self {
        match &settings.kind {
            EffectKind::Eq(_) => Self::Eq(Eq::new(rate)),
            EffectKind::Delay { .. } => Self::Delay(Delay::new(rate, memory)),
            EffectKind::Reverb { .. } => Self::Reverb(Reverb::new(rate)),
            EffectKind::Compressor { .. } => Self::Compressor(Compressor::new(rate)),
            EffectKind::Limiter { .. } => Self::Limiter(Limiter::new(rate)),
            EffectKind::Gate { .. } => Self::Gate(Gate::new(rate)),
            EffectKind::Lofi { .. } => Self::Lofi(Lofi::new(rate, id.0, blend)),
            EffectKind::Stereo { .. } => Self::Stereo(Stereo::new()),
        }
    }

    /// `bed`: how loud what it makes by itself is in each frame; `keys`: what can be heard of the busses.
    fn run(&mut self, frames: &mut [Frame], bed: &[f32], keys: KeyAt) {
        match self {
            Self::Eq(eq) => eq.run(frames),
            Self::Delay(delay) => delay.run(frames),
            Self::Reverb(reverb) => reverb.run(frames),
            Self::Compressor(compressor) => compressor.run(frames, keys),
            Self::Limiter(limiter) => limiter.run(frames),
            Self::Gate(gate) => gate.run(frames, keys),
            Self::Lofi(lofi) => lofi.run(frames, bed),
            Self::Stereo(stereo) => stereo.run(frames, true, || 1.0),
        }
    }

    fn clear(&mut self) {
        match self {
            Self::Eq(eq) => eq.clear(),
            Self::Delay(delay) => delay.clear(),
            Self::Reverb(reverb) => reverb.clear(),
            Self::Compressor(compressor) => compressor.clear(),
            Self::Limiter(limiter) => limiter.clear(),
            Self::Gate(gate) => gate.clear(),
            Self::Lofi(lofi) => lofi.clear(),
            Self::Stereo(_) => {}
        }
    }

    /// It goes by something else than the signal it is given.
    fn is_keyed(&self) -> bool {
        match self {
            Self::Compressor(compressor) => compressor.is_keyed(),
            Self::Gate(gate) => gate.is_keyed(),
            _ => false,
        }
    }

    /// What acts by level is as at the start, whatever it goes by.
    fn rest(&mut self) {
        match self {
            Self::Compressor(compressor) => compressor.rest(),
            Self::Gate(gate) => gate.rest(),
            _ => {}
        }
    }

    /// Those with a memory lower what is in it to `level` of that. The others then hear it quieter, and go there at
    /// their own pace.
    fn lower(&mut self, level: f32) {
        match self {
            Self::Eq(eq) => eq.lower(level),
            Self::Delay(delay) => delay.lower(level),
            Self::Reverb(reverb) => reverb.lower(level),
            Self::Lofi(lofi) => lofi.lower(level),
            Self::Compressor(_) | Self::Limiter(_) | Self::Gate(_) | Self::Stereo(_) => {}
        }
    }

    /// Those with a memory take in what they hear from silence up, over `frames`.
    fn begin(&mut self, frames: u32) {
        match self {
            Self::Delay(delay) => delay.begin(frames),
            Self::Reverb(reverb) => reverb.begin(frames),
            Self::Eq(_)
            | Self::Compressor(_)
            | Self::Limiter(_)
            | Self::Gate(_)
            | Self::Lofi(_)
            | Self::Stereo(_) => {}
        }
    }

    /// How the echoes set in of one that makes any, on its way to `kind`.
    fn onset(&self, kind: &EffectKind) -> Option<Onset> {
        match (self, *kind) {
            (Self::Delay(delay), EffectKind::Delay { time, ping_pong, .. }) => {
                Some(delay.onset(time, ping_pong))
            }
            (Self::Reverb(reverb), EffectKind::Reverb { decay, pre_delay, .. }) => {
                Some(reverb.onset(decay, pre_delay))
            }
            _ => None,
        }
    }

    /// What it makes comes later than the signal and not in step with it.
    fn echoes(&self) -> bool {
        matches!(self, Self::Delay(_) | Self::Reverb(_))
    }

    /// The most the last run took away, in dB.
    fn reduction(&self) -> f32 {
        match self {
            Self::Compressor(compressor) => compressor.reduction(),
            Self::Limiter(limiter) => limiter.reduction(),
            Self::Gate(gate) => gate.reduction(),
            Self::Eq(_) | Self::Delay(_) | Self::Reverb(_) | Self::Lofi(_) | Self::Stereo(_) => 0.0,
        }
    }

    /// What it has gone by since the last call, if that was not the signal itself.
    fn take_heard(&mut self) -> Option<Frame> {
        match self {
            Self::Compressor(compressor) => compressor.take_heard(),
            Self::Gate(gate) => gate.take_heard(),
            _ => None,
        }
    }
}

/// Where the values of an effect and the share of it that is heard are, and how they go on.
#[derive(Clone, Copy)]
struct Course {
    values: [Ramp; VALUES],
    /// How much of it is heard in place of the signal without it: whether it is on.
    share: Ramp,
    /// It is on or on its way there, or was as it was ended on it: what could not go halfway goes by this.
    on: bool,
    /// What stands on its way (a paused effect cue) until it is let go or set anew.
    held: EffectParts,
    /// What was ended where it was, and is still to be told (see [`crate::Event::EffectFrozen`]).
    frozen: EffectParts,
}

impl Course {
    fn new(params: &EffectParams) -> Self {
        Self {
            values: params.settings.values().map(Ramp::constant),
            share: Ramp::constant(f32::from(params.on)),
            on: params.on,
            held: EffectParts::NONE,
            frozen: EffectParts::NONE,
        }
    }

    fn ramp(&mut self, index: usize) -> &mut Ramp {
        self.values.get_mut(index).unwrap_or(&mut self.share)
    }

    /// Whether a value will be another one than now.
    fn moves(&self) -> bool {
        self.values.iter().enumerate().any(|(i, value)| !value.is_done() && !self.held.has(i))
    }

    /// The values in `frames` from now.
    fn values_in(&self, frames: usize) -> Values {
        std::array::from_fn(|i| {
            let mut value = self.values[i];
            if !self.held.has(i) {
                value.skip(frames as u64);
            }
            value.value()
        })
    }

    fn skip_values(&mut self, frames: usize) {
        for (i, value) in self.values.iter_mut().enumerate() {
            if !self.held.has(i) {
                value.skip(frames as u64);
            }
        }
    }

    fn share_stands(&self) -> bool {
        self.share.is_done() || self.held.contains(EffectPart::On)
    }

    fn skip_share(&mut self, frames: usize) {
        if !self.share_stands() {
            self.share.skip(frames as u64);
        }
    }
}

/// An effect as it runs.
pub(super) struct Unit {
    /// As it was set last; a move may still be on its way there, or have been ended before.
    pub(super) params: EffectParams,
    /// What differs in `params` from what the chain before was given (of one that is to take over).
    pub(super) changed: EffectParts,
    /// Seconds of memory it was made with.
    memory: f32,
    course: Course,
    moving: bool,
    /// Frames left of the step begun last, to whose end the values glide.
    step_left: usize,
    /// Frames left of the blend of a change that is no move.
    blending: usize,
    /// Its way into and out of the chain, whether or not it is on.
    presence: Ramp,
    /// Frames before `presence` begins to move and it hears anything.
    wait: u32,
    /// Taken out of the chain; it stays until it is blended out.
    leaving: bool,
    /// It holds nothing of what it has heard.
    clean: bool,
    /// What it takes away, in dB.
    reduction: ChannelPeak,
    /// Frames of a short blend, against clicks.
    blend: u32,
    /// Where somebody looks at it.
    pub(super) tap: Option<Box<Tap>>,
    kind: Kind,
    /// Level of the signal itself beside what `kind` makes of it, and of that.
    dry: Glide,
    wet: Glide,
    /// Of one whose echoes come later.
    fill: Fill,
    /// Frames since such a one was given something to hear, up to `pause`; also while it is off.
    quiet: u32,
    pause: u32,
}

/// It lets something through now, or soon.
fn is_open(ramp: &Ramp) -> bool {
    !ramp.is_done() || ramp.value() > 0.0
}

impl Unit {
    pub(super) fn new(NewEffect { params, changed, memory }: NewEffect, rate: f32) -> Self {
        let blend = (PARAM_SMOOTHING.as_secs_f32() * rate) as u32;
        let mut unit = Self {
            params,
            changed,
            memory,
            course: Course::new(&params),
            moving: false,
            step_left: 0,
            blending: 0,
            presence: Ramp::constant(1.0),
            wait: 0,
            leaving: false,
            clean: true,
            reduction: ChannelPeak::default(),
            blend,
            tap: None,
            kind: Kind::new(&params, memory, rate, blend),
            dry: Glide::default(),
            wet: Glide::default(),
            fill: Fill::none(),
            quiet: 0,
            pause: (PAUSE * rate) as u32,
        };
        unit.aim(&unit.course.values_in(0), 0);
        unit
    }

    fn aim(&mut self, values: &Values, frames: u32) {
        self.dry.aim(values[DRY], frames);
        self.wet.aim(values[WET], frames);
        match &mut self.kind {
            Kind::Eq(eq) => eq.aim(values, &self.params.settings.shapes(), frames),
            Kind::Delay(delay) => delay.aim(values, frames),
            Kind::Reverb(reverb) => reverb.aim(values, frames),
            Kind::Compressor(compressor) => compressor.aim(values, self.params.settings.key(), frames),
            Kind::Limiter(limiter) => limiter.aim(values, frames),
            Kind::Gate(gate) => {
                let settings = &self.params.settings;
                gate.aim(values, settings.gate_mode(), settings.key(), frames);
            }
            Kind::Lofi(lofi) => lofi.aim(values, frames),
            Kind::Stereo(stereo) => stereo.aim(values, frames),
        }
        self.choose(frames);
    }

    /// What it does with the sides, as long as it is on: not where it stands before anything of it was heard.
    fn choose(&mut self, frames: u32) {
        let begins = self.course.share.value() > 0.0 || !self.course.share_stands();
        let on = self.course.on && begins;
        if let Kind::Stereo(stereo) = &mut self.kind {
            stereo.choose(self.params.settings.stereo_choices().filter(|_| on), frames);
        }
    }

    /// After a change of its course: from where it is, over `frames`; what moves goes on with the next step.
    fn turn(&mut self, frames: u32) {
        (self.moving, self.step_left, self.blending) = (self.course.moves(), 0, frames as usize);
        self.aim(&self.course.values_in(0), frames);
    }

    /// It is heard, or still on its way out.
    pub(super) fn is_heard(&self) -> bool {
        is_open(&self.presence) && is_open(&self.course.share)
    }

    pub(super) fn is_leaving(&self) -> bool {
        self.leaving
    }

    pub(super) fn is(&self, id: EffectId) -> bool {
        !self.leaving && self.params.id == id
    }

    /// Whether it can go on in the place of `other`, with the settings of that.
    pub(super) fn can_become(&self, other: &Self) -> bool {
        self.is(other.params.id) && self.params.settings.same_kind(&other.params.settings)
    }

    /// Takes the larger memory of `other`, with which it was not made, and keeps what it holds.
    pub(super) fn grow(&mut self, other: &mut Self) {
        if self.memory < other.memory
            && let (Kind::Delay(delay), Kind::Delay(larger)) = (&mut self.kind, &mut other.kind)
        {
            delay.grow(larger);
            std::mem::swap(&mut self.memory, &mut other.memory);
        }
    }

    /// Begins where `other`, which it is to replace, is on its way, and goes on from there.
    pub(super) fn follow(&mut self, other: &Self, frames: u32) {
        let params = std::mem::replace(&mut self.params, other.params);
        self.course = other.course;
        self.set(params, self.changed, (frames, Curve::LINEAR), false);
    }

    /// Takes over `params`, of which only `parts` are moved, over `frames`: what is not heard at once, but for a `fade`,
    /// which takes its time in any case.
    pub(super) fn set(
        &mut self,
        params: EffectParams,
        parts: EffectParts,
        (frames, curve): (u32, Curve),
        fade: bool,
    ) {
        if !self.params.settings.same_kind(&params.settings) {
            return;
        }
        let was = self.params.settings.shapes();
        self.params = params;
        let glide = if fade || self.is_heard() { frames } else { 0 };
        for (i, (value, to)) in self.course.values.iter_mut().zip(params.settings.values()).enumerate() {
            if parts.has(i) {
                // A band that was off has nothing to come from.
                let new = matches!(params.settings.kind, EffectKind::Eq(_))
                    && was.get(i / 3).is_some_and(Option::is_none);
                let at_once = new || (!fade && params.settings.blends_itself(i));
                value.start(to, if at_once { 0 } else { glide }, curve);
            }
        }
        self.course.held = self.course.held.without(parts);
        self.course.frozen = self.course.frozen.without(parts);
        if parts.has(DRY) || parts.has(WET) {
            self.cross();
        }
        // What is there at once although it has sounded, as that is paused, is so within the blend of the resume: a step in
        // what goes into a memory would click each time it comes back.
        let least = if fade || self.clean || self.kind.is_keyed() { 0 } else { self.blend / 2 };
        self.turn(if self.is_heard() { glide.clamp(least, self.blend) } else { 0 });
        if parts.contains(EffectPart::On) {
            if !self.is_heard() {
                self.set_in(frames.min(self.blend));
            }
            self.course.share.start(f32::from(params.on), frames, curve);
            self.course.on = params.on;
            self.choose(frames.min(self.blend));
            if let Kind::Stereo(stereo) = &mut self.kind
                && !params.on
            {
                // (Off already, but over a longer time: nothing of it is heard once the share is gone.)
                stereo.hurry(frames);
            }
            self.rest_if_silent();
        }
    }

    /// It begins to hear a sound in its middle, if there is any, over `frames`.
    fn set_in(&mut self, frames: u32) {
        self.kind.begin(frames);
        if let Kind::Gate(gate) = &mut self.kind
            && frames > 0
        {
            gate.open();
            self.clean = false;
        }
        let sounds = frames > 0 && self.quiet < self.pause;
        match self.kind.onset(&self.params.settings.kind).filter(|_| sounds) {
            Some(onset) => self.fill.begin(onset, frames),
            None => self.fill.end(),
        }
    }

    /// Its levels set off for where they go now.
    fn cross(&mut self) {
        let to = [DRY, WET].map(|i| self.course.values[i].target());
        self.fill.cross(self.dry.now(), self.wet.now(), to, self.blend);
    }

    /// Lets these parts stand where they are, or go on.
    pub(super) fn hold(&mut self, parts: EffectParts, held: bool) {
        let before = self.course.held;
        self.course.held = if held { before.and(parts) } else { before.without(parts) };
        if self.is_heard() {
            self.choose(self.blend);
        }
        self.turn(self.short());
    }

    /// Ends the moves of these parts where they are, which [`Unit::take_frozen`] tells.
    pub(super) fn freeze(&mut self, parts: EffectParts) {
        let mut each = parts;
        while let Some(index) = each.pop() {
            self.course.ramp(index).freeze();
        }
        self.course.held = self.course.held.without(parts);
        self.course.frozen = self.course.frozen.and(parts);
        if parts.has(DRY) || parts.has(WET) {
            self.fill.stay(self.blend);
        }
        self.turn(self.short());
        self.rest_if_silent();
    }

    /// Puts a part where `ramp` is, to go on along that.
    pub(super) fn put(&mut self, part: EffectPart, ramp: Ramp) {
        let one = EffectParts::NONE.with(part);
        let mut each = one;
        let Some(index) = each.pop().filter(|&index| self.params.settings.part_at(index).is_some()) else {
            return;
        };
        *self.course.ramp(index) = ramp;
        if part == EffectPart::On {
            self.course.on = ramp.target() > 0.0;
        }
        self.course.held = self.course.held.without(one);
        self.course.frozen = self.course.frozen.without(one);
        if index == DRY || index == WET {
            self.cross();
        }
        self.turn(self.short());
        self.rest_if_silent();
    }

    /// Frames of a change too small to be heard as one.
    fn short(&self) -> u32 {
        // (The sides are not blended by the share: one that begins only now is on its way as well.)
        let sounds = !self.clean || matches!(self.kind, Kind::Stereo(_));
        if self.is_heard() && sounds { STEP as u32 } else { 0 }
    }

    /// The parts ended where they were, and where that is, in the unit of the setting. Each counts as told once the
    /// iterator gives it.
    pub(super) fn take_frozen(&mut self) -> impl Iterator<Item = (EffectId, EffectPart, f32)> {
        std::iter::from_fn(move || {
            loop {
                let index = self.course.frozen.pop()?;
                if let Some(part) = self.params.settings.part_at(index).filter(|_| !self.leaving) {
                    let value = part.unscaled(self.course.ramp(index).value());
                    return Some((self.params.id, part, value));
                }
            }
        })
    }

    /// Blends in a new effect of a chain that sounds, after `wait` frames.
    pub(super) fn enter(&mut self, frames: u32, wait: u32) {
        self.wait = wait;
        self.set_in(frames);
        self.presence = Ramp::constant(0.0);
        self.presence.start(1.0, frames, Curve::LINEAR);
    }

    pub(super) fn leave(&mut self, frames: u32) {
        if !self.leaving {
            (self.leaving, self.wait) = (true, 0);
            self.presence.start(0.0, frames, Curve::LINEAR);
        }
    }

    /// Off, it keeps nothing of what it heard.
    fn rest_if_silent(&mut self) {
        if !self.is_heard() {
            self.clear();
            if !std::mem::replace(&mut self.clean, true) {
                self.kind.rest();
            }
        }
    }

    /// Forgets what it has heard; one that goes by something else than its signal stays as that has it.
    pub(super) fn clear(&mut self) {
        self.fill.end();
        if !self.clean {
            self.kind.clear();
            self.clean = !self.kind.is_keyed();
        }
    }

    /// As [`Unit::clear`] while nothing sounds for `frames`, but a compressor or limiter lets go over its release.
    /// `room` is for `frames`.
    pub(super) fn recover(&mut self, frames: usize, room: &mut [Frame]) {
        let is_down = match &self.kind {
            Kind::Compressor(compressor) => !compressor.is_keyed() && compressor.is_down(),
            Kind::Limiter(limiter) => limiter.is_down(),
            _ => false,
        };
        if !is_down || !self.is_heard() {
            self.clear();
            return;
        }
        let silence = &mut room[..frames];
        silence.fill([0.0; 2]);
        self.kind.run(silence, &[], KeyAt::NONE);
        self.reduction.take([self.kind.reduction()].iter());
    }

    /// Lowers what it still holds of what it has heard to `level` of that; what comes next is heard as ever.
    pub(super) fn lower(&mut self, level: f32) {
        if !self.clean {
            self.kind.lower(level);
        }
    }

    /// If it holds nothing yet, it takes in what it hears from silence up, over `frames`.
    pub(super) fn begin(&mut self, frames: u32) {
        if self.clean {
            self.kind.begin(frames);
        }
    }

    /// Takes note of silence in what it is given: a sound that begins behind it is heard as the effect is set, however
    /// little of one before had gathered yet.
    fn listen(&mut self, frames: &[Frame]) {
        if !self.kind.echoes() {
            return;
        }
        for frame in frames {
            self.quiet = if loudest(*frame) > QUIET { 0 } else { self.pause.min(self.quiet + 1) };
            if self.quiet == self.pause {
                self.fill.end();
            }
        }
    }

    /// Lets time pass in which nothing sounds, as [`Unit::attend`].
    pub(super) fn skip(&mut self, frames: usize, dry: &mut [Frame], keys: KeyAt) {
        self.quiet = self.pause;
        let waited = self.wait.min(frames as u32);
        self.wait -= waited;
        self.presence.skip((frames as u32 - waited).into());
        self.pass(frames);
        self.fill.end();
        // What comes next begins behind the silence, so there is nothing to blend in.
        self.kind.begin(0);
        self.rest_if_silent();
        self.attend(frames, dry, keys);
    }

    /// While nothing sounds, one that goes by something else goes on with that. `room` is for `frames`. What a gate takes
    /// away is not told: closed on nothing, as it is most of the time, it would never come to an end.
    pub(super) fn attend(&mut self, frames: usize, room: &mut [Frame], keys: KeyAt) {
        if self.kind.is_keyed() && is_open(&self.presence) && is_open(&self.course.share) {
            self.clean = false;
            let silence = &mut room[..frames];
            silence.fill([0.0; 2]);
            self.kind.run(silence, &[], keys);
            if !matches!(self.kind, Kind::Gate(_)) {
                self.reduction.take([self.kind.reduction()].iter());
            }
        }
    }

    /// It may let more through later than it does now, whatever comes in: a gate that a bus opens, or a compressor that a
    /// bus holds down.
    pub(super) fn may_open(&self) -> bool {
        self.kind.is_keyed() && self.is_heard()
    }

    /// The bus it listens to.
    pub(super) fn key(&self) -> Option<usize> {
        if let Key::Bus(slot) = self.params.settings.key() { Some(slot) } else { None }
    }

    /// Lets its values and share go on for `frames` in which it hears nothing.
    fn pass(&mut self, frames: usize) {
        self.course.skip_share(frames);
        if let Kind::Stereo(stereo) = &mut self.kind {
            stereo.skip(frames);
        }
        // (Nor is the rest of a blend left for the next sound.)
        if self.moving || self.blending > 0 {
            self.course.skip_values(frames);
            self.turn(0);
        }
    }

    /// `dry` is room for a copy of `frames`, `bed` how loud what it makes by itself is in each of them, `keys` what can be
    /// heard of the busses from the first of them on.
    pub(super) fn run(&mut self, frames: &mut [Frame], dry: &mut [Frame], bed: &[f32], keys: KeyAt) {
        let Some(mut tap) = self.tap.take() else {
            self.play(frames, dry, bed, keys);
            return;
        };
        tap.around(frames, |frames| self.play(frames, dry, bed, keys));
        self.tap = Some(tap);
    }

    /// [`Unit::run`] without a tap; gives what is to be noted there.
    fn play(&mut self, frames: &mut [Frame], dry: &mut [Frame], bed: &[f32], keys: KeyAt) -> Acted {
        self.listen(frames);
        let waited = (self.wait as usize).min(frames.len());
        self.wait -= waited as u32;
        if waited > 0 {
            self.pass(waited);
        }
        let (frames, bed) = (&mut frames[waited..], &bed[waited..]);
        if !self.is_heard() {
            self.presence.skip(frames.len() as u64);
            self.pass(frames.len());
            return Acted::default();
        }
        self.clean = false;
        let (still, stands) = (self.presence.is_done(), self.course.share_stands());
        // It works its share into what it does.
        let shares = matches!(self.kind, Kind::Stereo(_));
        let all = stands && self.course.share.value() == 1.0;
        let whole = still && self.presence.value() == 1.0 && (shares || all);
        // Its echoes and the signal make room for each other.
        let fills = self.kind.echoes() && !(whole && self.levels_rest());
        // Only what the effect makes of it, now and to the end.
        let pure = !self.moving && self.dry.rests_at(0.0) && self.wet.rests_at(1.0);
        let dry = &mut dry[..frames.len()];
        if fills || !(whole && pure) {
            dry.copy_from_slice(frames);
        }
        let (mut from, mut reduction) = (0, 0f32);
        while from < frames.len() {
            if self.moving && self.step_left == 0 {
                self.aim(&self.course.values_in(STEP), STEP as u32);
                self.step_left = STEP;
            }
            let rest = &mut frames[from..];
            let length = if self.step_left > 0 { self.step_left.min(rest.len()) } else { rest.len() };
            if let Kind::Stereo(stereo) = &mut self.kind {
                let share = &mut self.course.share;
                let stood = share.value();
                stereo.run(&mut rest[..length], all, || if stands { stood } else { share.tick() });
            } else {
                self.kind.run(&mut rest[..length], &bed[from..], keys.from(waited + from));
            }
            if fills {
                let stood = self.course.share.value();
                for (frame, own) in rest[..length].iter_mut().zip(&dry[from..]) {
                    let share = self.presence.tick() * if stands { stood } else { self.course.share.tick() };
                    let (dry, wet) = self.fill.levels(self.dry.next(), self.wet.next(), share);
                    *frame = [own[0] * dry + frame[0] * wet, own[1] * dry + frame[1] * wet];
                }
            } else if !pure {
                for (frame, own) in rest[..length].iter_mut().zip(&dry[from..]) {
                    let (dry, wet) = (self.dry.next(), self.wet.next());
                    *frame = [own[0] * dry + frame[0] * wet, own[1] * dry + frame[1] * wet];
                }
            }
            let down = self.kind.reduction();
            self.reduction.take([down].iter());
            reduction = reduction.max(down);
            if self.moving {
                self.course.skip_values(length);
            }
            self.step_left = self.step_left.saturating_sub(length);
            self.blending = self.blending.saturating_sub(length);
            if self.step_left == 0 {
                self.moving = self.course.moves();
            }
            from += length;
        }
        // Not to happen, but it would stay in the memory of the effect for ever.
        if !frames.as_flattened().iter().sum::<f32>().is_finite() {
            self.clear();
            frames.fill([0.0; 2]);
        }
        if fills {
            self.rest_if_silent();
        } else if !whole {
            let stood = self.course.share.value();
            for (frame, dry) in frames.iter_mut().zip(dry) {
                let own = if shares {
                    1.0
                } else if stands {
                    stood
                } else {
                    self.course.share.tick()
                };
                let share = self.presence.tick() * own;
                *frame = [dry[0] + (frame[0] - dry[0]) * share, dry[1] + (frame[1] - dry[1]) * share];
            }
            self.rest_if_silent();
        } else if shares {
            self.rest_if_silent();
        }
        Acted { reduction_db: reduction, heard: self.kind.take_heard() }
    }

    /// The levels stay as they are, and nothing holds one up.
    fn levels_rest(&self) -> bool {
        let (dry, wet) = (&self.dry, &self.wet);
        !self.moving && dry.is_done() && wet.is_done() && self.fill.is_over(dry.now(), wet.now())
    }

    /// What it has taken away since the last report, in dB (see [`ChannelPeak::report`]); nothing once it is on its way
    /// out.
    pub(super) fn take_reduction(&mut self) -> Option<(EffectId, f32)> {
        if self.leaving { None } else { self.reduction.report().map(|db| (self.params.id, db)) }
    }

    /// Frames for which silence may come out of it before what it still holds does.
    pub(super) fn memory(&self) -> u32 {
        match &self.kind {
            _ if !self.is_heard() => 0,
            Kind::Eq(eq) => eq.memory(),
            Kind::Delay(delay) => delay.memory(),
            Kind::Reverb(reverb) => reverb.memory(),
            Kind::Lofi(lofi) => lofi.memory(),
            Kind::Compressor(_) | Kind::Limiter(_) | Kind::Gate(_) | Kind::Stereo(_) => 0,
        }
    }

    /// It is of a kind that makes something by itself.
    pub(super) fn has_noise(&self) -> bool {
        matches!(self.kind, Kind::Lofi(_))
    }

    /// Something it makes by itself is heard, as long as anything is given to its chain.
    pub(super) fn is_noisy(&self) -> bool {
        matches!(&self.kind, Kind::Lofi(lofi) if lofi.is_noisy()) && self.is_heard()
    }
}
