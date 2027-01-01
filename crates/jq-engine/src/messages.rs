//! What the two halves of the engine tell each other.

use std::sync::Arc;

use crate::buffer::AudioBuffer;
use crate::bus::{Matrix, Sends};
use crate::duck::DuckSettings;
use crate::fx::{Chain, ClosedTap, EffectChange, EffectId, EffectPart, EffectTarget, Effects, Tap};
use crate::input::InputReader;
use crate::ramp::{Curve, Ramp};
use crate::timecode::{Ltc, VoiceTimecode};
use crate::voice::{LoopExit, LoopPass, LoopRegion, Track, TriggerCursor, Triggers, VoiceId, VoiceParams};

/// Control thread → audio thread.
// Boxing what a voice starts with, or its sends, would free memory on the audio
// thread.
#[allow(clippy::large_enum_variant)]
#[derive(Debug)]
pub(crate) enum Command {
    Play {
        id: VoiceId,
        params: VoiceParams,
        /// Position slot claimed in a streamed buffer.
        slot: Option<usize>,
        /// Made of the effects in `params`, which are taken out of there.
        chain: Option<Box<Chain>>,
        /// The same of its triggers.
        triggers: Option<Box<Track>>,
    },
    /// Changes over to another chain, which takes over the effects both have.
    /// The one before comes back in [`Event::EffectsReplaced`].
    SetEffects {
        target: EffectTarget,
        chain: Box<Chain>,
        frames: u32,
    },
    /// Changes one effect of a chain; without effect if it is not there.
    ChangeEffect {
        target: EffectTarget,
        effect: EffectId,
        change: EffectChange,
    },
    /// Lets an effect be looked at through a tap, or no longer. The one before,
    /// or this one if there is no such effect, comes back in [`Event::TapClosed`].
    SetTap {
        target: EffectTarget,
        effect: EffectId,
        tap: Option<Box<Tap>>,
    },
    Ramp {
        id: VoiceId,
        gain: f32,
        frames: u32,
        curve: Curve,
        stop: bool,
    },
    Stop(VoiceId),
    StopAll,
    FadeAll {
        frames: u32,
        curve: Curve,
    },
    ExitLoop {
        id: VoiceId,
        exit: LoopExit,
        /// Release every loop after the one left, too.
        all: bool,
        /// End the voice at the exit instead of playing on.
        stop: bool,
    },
    HoldLoops {
        id: VoiceId,
        /// Index of the first loop that is to hold.
        from: usize,
    },
    Pause {
        id: VoiceId,
        frames: u32,
    },
    Resume {
        id: VoiceId,
        frames: u32,
    },
    /// Puts the fade envelope where `ramp` is (a fade part-way through goes
    /// on from there, on its own curve); with `stop` the voice ends once it
    /// is done, as after [`Command::Ramp`] to a stop.
    SetEnvelope {
        id: VoiceId,
        ramp: Ramp,
        stop: bool,
    },
    /// Holds one of a voice's moves where it is (`held`), or lets it go on;
    /// the voice plays on. A new move of the same kind releases it.
    Hold {
        id: VoiceId,
        ramp: Held,
        held: bool,
    },
    /// Ends a move where it is (a stopped volume, pan or rate cue): the value
    /// stays, and a fade to a stop stops nothing any more. A voice's own end
    /// fade goes on. Answered by [`Event::Frozen`].
    Freeze {
        id: VoiceId,
        ramp: Held,
    },
    Seek {
        id: VoiceId,
        frame: usize,
        crossfade_frames: u32,
        /// Loops from the target on hold again, also those released before
        /// (a jump back before a vamp).
        rearm: bool,
    },
    /// Live level correction, independent of fades.
    SetTrim {
        id: VoiceId,
        gain: f32,
        frames: u32,
    },
    SetPan {
        id: VoiceId,
        pan: f32,
        frames: u32,
        curve: Curve,
    },
    /// Lowering by another cue (ducking), independent of fades and trim.
    SetDuck {
        id: VoiceId,
        gain: f32,
        frames: u32,
        curve: Curve,
    },
    /// Changes the duck slots a voice feeds and obeys, a bit for each.
    SetDuckLinks {
        id: VoiceId,
        feeds: u64,
        obeys: u64,
        frames: u32,
    },
    /// Takes a duck slot into use or changes it; `frames` is the time a changed
    /// gain takes while the slot is down.
    SetDuckSlot {
        slot: usize,
        settings: DuckSettings,
        frames: u32,
    },
    /// Lets a duck slot return and then be free. Answered by [`Event::DuckFree`].
    ReleaseDuckSlot {
        slot: usize,
    },
    /// Moves rate (file frames per output frame) and pitch (frequency
    /// factor) together; equal, the voice plays varispeed.
    SetSpeed {
        id: VoiceId,
        rate: f32,
        pitch: f32,
        frames: u32,
        curve: Curve,
    },
    /// Reads a voice's file by `share` faster than at its rate, gliding there.
    SetCorrection {
        id: VoiceId,
        share: f32,
        frames: u32,
    },
    /// Moves on by so many frames of the file, with all else as it was.
    Shift {
        id: VoiceId,
        by: i64,
        crossfade_frames: u32,
    },
    /// Moves a voice's gains for the busses. One whose target is the given gain
    /// already is left alone: its move goes on in its own time, or stays held.
    SetSends {
        id: VoiceId,
        sends: Sends,
        frames: u32,
    },
    /// Moves a voice's gain for one bus along `curve`, apart from its others,
    /// also one that is held.
    MoveSend {
        id: VoiceId,
        slot: usize,
        gain: f32,
        frames: u32,
        curve: Curve,
    },
    /// Puts a voice's gain for one bus where `ramp` is (a move part-way
    /// through goes on from there, on its own curve), also of a paused voice,
    /// where it stands until that plays on.
    SetSendRamp {
        id: VoiceId,
        slot: usize,
        ramp: Ramp,
    },
    /// Moves a bus's fader, also one that is held.
    SetBus {
        slot: usize,
        gain: f32,
        frames: u32,
        curve: Curve,
    },
    /// Holds a bus's fader where it is (`held`), or lets its move go on. A new
    /// move releases it.
    HoldBus {
        slot: usize,
        held: bool,
    },
    /// Ends the move of a bus's fader where it is (a stopped volume cue).
    /// Answered by [`Event::BusFrozen`].
    FreezeBus {
        slot: usize,
    },
    /// Mutes a bus or opens it again, apart from its fader.
    MuteBus {
        slot: usize,
        muted: bool,
        frames: u32,
    },
    /// Crossfades to another matrix, which holds the gains it comes from. The
    /// one before travels back to be freed on the control thread.
    SetMatrix {
        matrix: Box<Matrix>,
        frames: u32,
    },
    /// Changes an input slot over to another connection, or to none. The one
    /// before comes back in [`Event::InputClosed`].
    ConnectInput {
        slot: usize,
        input: Option<InputReader>,
    },
    /// Changes the timecode a voice sends, or takes it away.
    SetTimecode {
        id: VoiceId,
        timecode: Option<VoiceTimecode>,
    },
    /// Where timecode goes out as LTC; `None`: nowhere.
    SetLtc(Option<Ltc>),
    /// Moves the gain of an input slot, which stays with it whatever is connected.
    SetInputGain {
        slot: usize,
        gain: f32,
        frames: u32,
    },
}

/// A kind of move of a voice, to be held where it is or ended there ([`crate::Controller::freeze`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Held {
    /// The fade envelope.
    Gain,
    Pan,
    /// Rate and pitch.
    Speed,
    /// The gain for the bus in this slot.
    Send(usize),
}

/// Audio thread → control thread.
#[derive(Debug)]
pub enum Event {
    Started(VoiceId),
    /// What a voice with effects plays has come to its own end (also at a stop
    /// that a loop exit asked for just there); only their tail is heard from
    /// then on, until [`Event::Finished`]. Sent once, before that and after a
    /// [`Event::NearEnd`]; with the queue full both come later. A voice that
    /// never had effects sends none, nor does one that is stopped or faded out
    /// before its end.
    SourceEnded(VoiceId),
    /// The voice is gone. The buffer (and loops, marks, effects, triggers) travel back so
    /// they are freed outside the audio thread.
    Finished {
        id: VoiceId,
        buffer: Arc<AudioBuffer>,
        loops: Arc<[LoopRegion]>,
        marks: Arc<[usize]>,
        effects: Option<Effects>,
        triggers: Option<Triggers>,
    },
    /// The voice limit was reached, with no tail whose place it could take; the
    /// voice never played.
    Rejected {
        id: VoiceId,
        buffer: Arc<AudioBuffer>,
        loops: Arc<[LoopRegion]>,
        marks: Arc<[usize]>,
        effects: Option<Effects>,
        triggers: Option<Triggers>,
    },
    /// Effects no longer in use after [`crate::Controller::set_effects`], on
    /// their way to be freed.
    EffectsReplaced(Effects),
    /// A tap no longer in use, on its way to be freed.
    TapClosed(ClosedTap),
    /// The most a compressor or limiter took away (in dB, above 0; without the
    /// compressor's own gain) since its last report. Sent as [`Event::BusPeak`],
    /// with a last 0; an effect taken out or of a voice that is gone sends none
    /// any more.
    Reduction {
        target: EffectTarget,
        effect: EffectId,
        db: f32,
    },
    Position {
        id: VoiceId,
        /// Frames the engine had given out by then: `frame` comes with the next one.
        at: u64,
        frame: usize,
        /// How many [`crate::Controller::seek`]s of the voice are behind `frame`. Fewer than were sent: it is still a place
        /// from before the last one.
        seeks: u32,
        gain: f32,
        looping: bool,
        /// The loop played through and the pass, inside one.
        pass: Option<LoopPass>,
        /// In the silence after a pass of a loop with a delay: file frames
        /// left until the next pass starts.
        gap: Option<usize>,
        /// How far the time that runs on through loops is ahead of `frame` (see [`VoiceParams::repeated`]).
        repeated: i64,
        /// Balance as it is now (−1 … +1), also while a pan move runs.
        pan: f32,
        /// Rate and pitch as they are now (1 = original).
        rate: f32,
        pitch: f32,
        /// How far a voice with triggers has told them by then (the [`Event::TriggerAhead`]s before this one).
        triggers: Option<TriggerCursor>,
    },
    /// A move was ended where it was ([`crate::Controller::freeze`]), with the
    /// voice's values from then on: the fade envelope (without trim and
    /// duck), balance, rate and pitch, and the gain of the send that was ended
    /// (without the maximum; 0 for [`Held`] of another kind).
    Frozen {
        id: VoiceId,
        ramp: Held,
        envelope: f32,
        pan: f32,
        rate: f32,
        pitch: f32,
        send: f32,
    },
    /// A bus's fader was ended where it was ([`crate::Controller::freeze_bus`]) and
    /// stands at `gain` (linear, without the mute) from then on. With the
    /// queue full it comes later; not at all if a new move came first.
    BusFrozen {
        slot: usize,
        gain: f32,
    },
    /// A move of an effect was ended where it was ([`crate::Controller::freeze_effect`])
    /// and stands at `value` from then on, in the unit of the setting; for
    /// [`EffectPart::On`] that is how much of the effect is heard, 0 … 1. With the
    /// queue full it comes later; not at all if a new move came first or the
    /// effect is gone.
    EffectFrozen {
        target: EffectTarget,
        effect: EffectId,
        part: EffectPart,
        value: f32,
    },
    /// The loudest sample of each side of a bus (linear, 1 = full scale, can be
    /// above) behind its fader and mute, before the matrix, since the bus's
    /// last report. Sent as often as [`Event::Position`], but only for busses
    /// with a signal; one that falls silent (nothing plays, digital silence,
    /// muted, fader down) reports 0 once and then nothing. What the queue has
    /// no room for is part of the next report.
    BusPeak {
        slot: usize,
        left: f32,
        right: f32,
    },
    /// The loudest sample (linear, 1 = full scale, can be above: before the
    /// output is clipped) on a channel of the device, from 0, since its last
    /// report: the busses through the matrix and the voices past them. Sent
    /// as [`Event::BusPeak`].
    ChannelPeak {
        channel: usize,
        peak: f32,
    },
    /// The loudest sample (linear, 1 = full scale, can be above) a duck slot
    /// heard since its last report, behind its low cut, and whether it lowers
    /// the voices that obey it or is on the way down now. Sent as often as
    /// [`Event::Position`] while it hears something or is down, then once more
    /// at rest (0, not down) and no longer; a slot let go may leave it at
    /// [`Event::DuckFree`]. What the queue has no room for is part of the next
    /// report.
    DuckLevel {
        slot: usize,
        level: f32,
        down: bool,
    },
    /// A duck slot let go ([`crate::Controller::release_duck_slot`]) is back at 0 dB and
    /// free. No voice feeds or obeys it any more. With the queue full it comes
    /// later.
    DuckFree {
        slot: usize,
    },
    /// The loudest sample of each side of an input slot (linear, 1 = full scale,
    /// can be above) behind its gain since the slot's last report, whether or
    /// not a voice plays it. Sent as [`Event::BusPeak`], with a last 0.
    InputPeak {
        slot: usize,
        left: f32,
        right: f32,
    },
    /// Whether an input slot delivers. Told once after each
    /// [`crate::Controller::connect_input`] (live with the first frames, dry if none
    /// came within half a second) and then when that changes: dry at once, live
    /// again only after half a second without a gap, so an input that keeps
    /// breaking off is dry all along. An input that delivers silence is live.
    InputLive {
        slot: usize,
        live: bool,
    },
    /// An input slot has given up a connection, which goes back to be freed on
    /// the control thread; its [`crate::InputWriter`] can see that then. With the
    /// queue full it comes later.
    InputClosed {
        slot: usize,
        input: InputReader,
    },
    /// The voice needed a stretcher (pitch apart from its rate) and none
    /// was free: it plays varispeed, its pitch following the rate.
    NoStretcher(VoiceId),
    /// The voice is within [`VoiceParams::notify_before_end`] of its end
    /// (sent once, before `Finished` of a voice that ends by itself).
    NearEnd(VoiceId),
    /// Playback comes to one of [`VoiceParams::triggers`]. Told once each time it does, two callbacks and
    /// [`crate::TRIGGER_LEAD`] or more before it is heard (much more never), or at once where that is too late: right after
    /// a start, a jump or a pause, or with more than 8 of a voice in a callback, of which the others follow in the next.
    /// It counts as passed then, also if the voice stops or jumps before it is there. Not told is what a seek leaves out
    /// or what a voice on its way to a stop plays; a paused one tells nothing until it plays on.
    TriggerAhead {
        id: VoiceId,
        /// In [`VoiceParams::triggers`].
        index: usize,
        /// The pass through the loop it lies in, from 1; 1 in no loop.
        pass: u32,
        /// The frame of the engine's output, counted as in [`Event::Position`], at which its place is heard: the first one
        /// at or past it. May have gone by. Within a frame or two through a stretcher, and only if the rate is not changed
        /// meanwhile. [`VoiceParams::begin_at`] takes it.
        at: u64,
        /// Frames the engine had given out when this was told, as in [`Event::Position`].
        given_out: u64,
        /// How far the voice has told its triggers with this one.
        told: TriggerCursor,
    },
    /// The voice left a loop released by [`crate::Controller::exit_loop`]; `last`:
    /// no other released loop is still ahead.
    LoopExited {
        id: VoiceId,
        last: bool,
    },
}
